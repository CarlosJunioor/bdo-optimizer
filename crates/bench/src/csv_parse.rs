//! Parsing of Intel PresentMon capture CSVs into a raw frame-time series.
//!
//! PresentMon's column layout has changed across versions, so we resolve columns **by
//! header name**, never by index:
//!
//! * PresentMon 2.x: `MsBetweenPresents` (milliseconds between successive presents).
//! * A `FrameTime` column is also accepted (some 2.x builds / exports use it).
//! * PresentMon 1.x: `msBetweenPresents` (lower camel case).
//!
//! Matching is case-insensitive. Rows that are malformed (missing/blank/non-numeric
//! frame time) are skipped rather than aborting the parse. If a process-name column
//! is present and a filter is supplied, only rows for that process are kept.

use std::io::Read;

use crate::error::BenchError;

/// Candidate header names for the per-frame time column, in priority order.
pub(crate) const FRAME_TIME_HEADERS: &[&str] =
    &["MsBetweenPresents", "FrameTime", "msBetweenPresents"];

/// Candidate header names for the process-name column.
pub(crate) const PROCESS_HEADERS: &[&str] = &["Application", "ProcessName", "process"];

/// Candidate header names for the swap-chain column.
const SWAP_CHAIN_HEADERS: &[&str] = &["SwapChainAddress"];

/// Frame times kept apart per swap chain.
///
/// A game can present through more than one swap chain (an embedded browser or a
/// hidden helper window). Interleaving a chain that presents once a second with
/// the real one inserts 1000 ms "frames" that wreck every low-percentile metric,
/// so only the busiest chain counts.
///
/// ponytail: a resolution change mid-capture can recreate the swap chain, and
/// then only the longer part is kept. Join consecutive chains if that matters.
#[derive(Debug, Default)]
pub(crate) struct ChainFrames(Vec<(String, Vec<f64>)>);

impl ChainFrames {
    pub(crate) fn push(&mut self, chain: &str, frame_ms: f64) {
        match self.0.iter_mut().find(|(name, _)| name == chain) {
            Some((_, frames)) => frames.push(frame_ms),
            None => self.0.push((chain.to_string(), vec![frame_ms])),
        }
    }

    /// Frames of the chain that presented most (the earliest one on a tie).
    pub(crate) fn busiest(&self) -> &[f64] {
        self.0
            .iter()
            .rev()
            .max_by_key(|(_, frames)| frames.len())
            .map_or(&[], |(_, frames)| frames.as_slice())
    }

    /// Frames across all chains.
    pub(crate) fn total(&self) -> usize {
        self.0.iter().map(|(_, frames)| frames.len()).sum()
    }
}

/// Resolved column positions for a PresentMon CSV, found by header **name**.
///
/// This is the single source of truth for "which column holds the frame time and
/// which (if any) holds the process name", shared by the batch
/// [`parse_presentmon_csv`] parser and the incremental
/// [`LiveReader`](crate::live::LiveReader) so the two can never drift apart.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeaderLayout {
    /// Column index of the frame-time field.
    pub(crate) frame_time: usize,
    /// Column index of the process-name field, when present.
    pub(crate) process: Option<usize>,
    /// Column index of the swap-chain field, when present.
    pub(crate) swap_chain: Option<usize>,
}

impl HeaderLayout {
    /// Resolve a header row (already split into trimmed-or-not fields) into a layout.
    ///
    /// Returns `None` when no recognised frame-time header is present — the caller
    /// decides whether that is an error (batch parse) or simply "header not written
    /// yet, keep waiting" (live parse).
    pub(crate) fn resolve<S: AsRef<str>>(fields: &[S]) -> Option<HeaderLayout> {
        let frame_time = find_header_idx(fields, FRAME_TIME_HEADERS)?;
        let process = find_header_idx(fields, PROCESS_HEADERS);
        Some(HeaderLayout {
            frame_time,
            process,
            swap_chain: find_header_idx(fields, SWAP_CHAIN_HEADERS),
        })
    }
}

/// Case-insensitive lookup of the first matching header, returning its column index.
pub(crate) fn find_header_idx<S: AsRef<str>>(fields: &[S], candidates: &[&str]) -> Option<usize> {
    for cand in candidates {
        for (i, h) in fields.iter().enumerate() {
            if h.as_ref().trim().eq_ignore_ascii_case(cand) {
                return Some(i);
            }
        }
    }
    None
}

/// Parse one frame-time field, keeping only finite, strictly-positive values.
///
/// Blank, non-numeric, zero, negative and non-finite samples yield `None` and are
/// skipped by callers rather than aborting the parse. Shared so batch and live
/// parsing apply identical acceptance rules.
pub(crate) fn parse_frame_time(field: &str) -> Option<f64> {
    let s = field.trim();
    if s.is_empty() {
        return None;
    }
    match s.parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 && v <= crate::metrics::MAX_FRAME_TIME_MS => Some(v),
        _ => None,
    }
}

/// Parse a PresentMon CSV, returning per-frame times in milliseconds.
///
/// `process_filter`, when `Some`, keeps only rows whose process-name column matches
/// (case-insensitive) — useful to isolate `BlackDesert64.exe` from any other presenting
/// process captured in the same session. When the CSV has no process column the filter
/// is ignored.
///
/// # Errors
/// * [`BenchError::NoFrameTimeColumn`] if no recognised frame-time header exists.
/// * [`BenchError::NoFrameData`] if the header was found but no usable rows remained.
/// * [`BenchError::Csv`] on an underlying reader failure.
pub fn parse_presentmon_csv(
    mut reader: impl Read,
    process_filter: Option<&str>,
) -> Result<Vec<f64>, BenchError> {
    // A recorder stopped mid-write leaves a cut-off last row, and "16.61" cut to
    // "1" still parses, as a bogus 1000 FPS frame. Only complete lines count,
    // the same rule the live reader follows.
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|e| BenchError::Csv(e.to_string()))?;
    let complete = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);

    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true) // tolerate rows with differing field counts
        .from_reader(&bytes[..complete]);

    let headers = rdr.headers()?.clone();

    let header_fields: Vec<&str> = headers.iter().collect();
    let layout = HeaderLayout::resolve(&header_fields).ok_or(BenchError::NoFrameTimeColumn)?;
    let ft_idx = layout.frame_time;
    let proc_idx = layout.process;

    let mut frames = ChainFrames::default();
    let mut record = csv::StringRecord::new();
    loop {
        match rdr.read_record(&mut record) {
            Ok(true) => {}
            Ok(false) => break,
            // A parse-level error consumed the bad record, so skipping it makes
            // progress. An IO error does *not* advance the reader, so
            // `continue` would spin forever — and returning what was read so
            // far would hand back a silently truncated capture that then gets
            // saved and compared as if it were complete. Fail instead.
            Err(e) if matches!(e.kind(), csv::ErrorKind::Io(_)) => {
                return Err(BenchError::Csv(e.to_string()))
            }
            Err(_) => continue,
        }

        // Process filter (only when both a column and a filter exist).
        if let (Some(pi), Some(want)) = (proc_idx, process_filter) {
            match record.get(pi) {
                Some(name) if name.trim().eq_ignore_ascii_case(want.trim()) => {}
                _ => continue,
            }
        }

        // Frame time: skip blanks / non-numeric / non-positive silently.
        if let Some(v) = record.get(ft_idx).and_then(parse_frame_time) {
            let chain = layout.swap_chain.and_then(|i| record.get(i));
            frames.push(chain.unwrap_or_default().trim(), v);
        }
    }

    let frames = frames.busiest();
    if frames.is_empty() {
        return Err(BenchError::NoFrameData);
    }
    Ok(frames.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Yields one valid header + row, then fails every subsequent read. A csv
    /// IO error does not consume a record, so a `continue` here would spin.
    struct HeaderThenIoError {
        sent: bool,
    }

    impl std::io::Read for HeaderThenIoError {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.sent {
                return Err(std::io::Error::other("read failure mid-capture"));
            }
            self.sent = true;
            let head = b"MsBetweenPresents\n16.6\n";
            let n = head.len().min(buf.len());
            buf[..n].copy_from_slice(&head[..n]);
            Ok(n)
        }
    }

    #[test]
    fn io_error_terminates_and_is_reported_not_swallowed() {
        // Two things at once: reaching the assert at all proves it terminates
        // (an IO error does not advance the reader, so `continue` spun forever),
        // and the error must surface rather than the partial series being
        // handed back as a complete capture and saved for comparison.
        let result = parse_presentmon_csv(HeaderThenIoError { sent: false }, None);
        assert!(
            matches!(result, Err(BenchError::Csv(_))),
            "a truncated read must fail, got {result:?}"
        );
    }

    #[test]
    fn absurd_frame_time_is_rejected() {
        // A corrupt row would otherwise overflow the session duration and panic
        // the UI's Duration::from_secs_f64.
        assert_eq!(parse_frame_time("1e+308"), None);
        assert_eq!(parse_frame_time("60001"), None);
        assert_eq!(parse_frame_time("60000"), Some(60_000.0));
        assert_eq!(parse_frame_time("16.6"), Some(16.6));
    }

    #[test]
    fn a_second_swap_chain_does_not_pollute_the_frame_times() {
        let csv = "Application,SwapChainAddress,MsBetweenPresents\n\
                   Game.exe,0xA,1000.0\n\
                   Game.exe,0xB,16.6\n\
                   Game.exe,0xA,1000.0\n\
                   Game.exe,0xB,16.7\n\
                   Game.exe,0xB,16.8\n";
        let frames = parse_presentmon_csv(csv.as_bytes(), None).unwrap();
        assert_eq!(frames, vec![16.6, 16.7, 16.8]);
    }

    #[test]
    fn a_cut_off_last_row_is_not_a_frame() {
        let csv = "MsBetweenPresents\n16.6\n16.7\n1";
        let frames = parse_presentmon_csv(csv.as_bytes(), None).unwrap();
        assert_eq!(frames, vec![16.6, 16.7]);
    }

    #[test]
    fn parses_2x_msbetweenpresents() {
        let csv = "Application,ProcessID,MsBetweenPresents,MsGPUActive\n\
                   BlackDesert64.exe,1234,16.6,10.0\n\
                   BlackDesert64.exe,1234,16.9,10.1\n\
                   BlackDesert64.exe,1234,17.0,10.2\n";
        let frames = parse_presentmon_csv(csv.as_bytes(), None).unwrap();
        assert_eq!(frames, vec![16.6, 16.9, 17.0]);
    }

    #[test]
    fn parses_frametime_header() {
        let csv = "FrameTime,Other\n16.6,x\n33.3,y\n";
        let frames = parse_presentmon_csv(csv.as_bytes(), None).unwrap();
        assert_eq!(frames, vec![16.6, 33.3]);
    }

    #[test]
    fn parses_1x_lowercase_header() {
        let csv = "Application,msBetweenPresents\nGame.exe,16.6\nGame.exe,16.7\n";
        let frames = parse_presentmon_csv(csv.as_bytes(), None).unwrap();
        assert_eq!(frames, vec![16.6, 16.7]);
    }

    #[test]
    fn case_insensitive_header_match() {
        let csv = "MSBETWEENPRESENTS\n16.6\n16.7\n";
        let frames = parse_presentmon_csv(csv.as_bytes(), None).unwrap();
        assert_eq!(frames, vec![16.6, 16.7]);
    }

    #[test]
    fn missing_frame_time_column_errors() {
        let csv = "Application,ProcessID\nGame.exe,1\n";
        assert!(matches!(
            parse_presentmon_csv(csv.as_bytes(), None),
            Err(BenchError::NoFrameTimeColumn)
        ));
    }

    #[test]
    fn skips_malformed_and_blank_rows() {
        let csv = "MsBetweenPresents\n16.6\n\nNaNish\n-4.0\n0\n17.0\n";
        let frames = parse_presentmon_csv(csv.as_bytes(), None).unwrap();
        assert_eq!(frames, vec![16.6, 17.0]);
    }

    #[test]
    fn all_rows_bad_yields_no_frame_data() {
        let csv = "MsBetweenPresents\n\nabc\n-1\n";
        assert!(matches!(
            parse_presentmon_csv(csv.as_bytes(), None),
            Err(BenchError::NoFrameData)
        ));
    }

    #[test]
    fn process_filter_selects_target() {
        let csv = "Application,MsBetweenPresents\n\
                   BlackDesert64.exe,16.6\n\
                   chrome.exe,8.0\n\
                   BlackDesert64.exe,17.0\n";
        let frames = parse_presentmon_csv(csv.as_bytes(), Some("BlackDesert64.exe")).unwrap();
        assert_eq!(frames, vec![16.6, 17.0]);
    }

    #[test]
    fn process_filter_case_insensitive() {
        let csv = "Application,MsBetweenPresents\nBLACKDESERT64.EXE,16.6\n";
        let frames = parse_presentmon_csv(csv.as_bytes(), Some("blackdesert64.exe")).unwrap();
        assert_eq!(frames, vec![16.6]);
    }

    #[test]
    fn filter_ignored_when_no_process_column() {
        let csv = "MsBetweenPresents\n16.6\n17.0\n";
        let frames = parse_presentmon_csv(csv.as_bytes(), Some("anything")).unwrap();
        assert_eq!(frames, vec![16.6, 17.0]);
    }
}
