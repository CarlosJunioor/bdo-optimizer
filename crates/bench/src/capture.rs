//! PresentMon capture driver.
//!
//! # Anti-cheat-safe, out-of-process design
//!
//! Black Desert Online's anti-cheat blocks any process that opens a handle into the
//! running game. This crate therefore never touches `BlackDesert64.exe` directly. FPS
//! is captured entirely **out of process** by Intel PresentMon, which reads the
//! Windows ETW present-event stream — the same mechanism the OS itself uses — and
//! writes a CSV. We only ever: spawn PresentMon, wait for it, and read its file. No
//! injection, no game-process handles, nothing the anti-cheat can flag.
//!
//! PresentMon's ETW session requires administrator rights; see [`start_capture`].
//!
//! The argument-building and process-detection helpers are pure and cross-platform so
//! they can be unit-tested anywhere; only the actual [`start_capture`] spawn is gated
//! to Windows (other platforms return [`BenchError::UnsupportedPlatform`]).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::BenchError;

/// Maximum number of stderr characters carried in [`BenchError::PresentMonFailed`].
const STDERR_SNIPPET_LEN: usize = 500;

/// Exact bundled PresentMon 2.5.1 binary identity.
const PRESENTMON_SIZE: u64 = 956_768;
const PRESENTMON_SHA256: [u8; 32] = [
    0x9b, 0xec, 0x30, 0x83, 0x06, 0x9f, 0x58, 0xf9, 0x11, 0xe6, 0xa5, 0x12, 0xf4, 0x80, 0x6d, 0xb5,
    0x1a, 0x27, 0xbd, 0x09, 0x61, 0x03, 0x08, 0x7b, 0xc1, 0xd0, 0x5e, 0xf5, 0x4c, 0x80, 0xa1, 0x91,
];

/// Maximum raw CSV retained for one capture (512 MiB).
const MAX_CAPTURE_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum stderr retained in memory while still draining the child pipe.
const MAX_STDERR_BYTES: u64 = 64 * 1024;

/// Open PresentMon for hashing in a way that blocks tampering while the handle
/// lives.
///
/// On Windows the share mode is `FILE_SHARE_READ` only: other processes may
/// read (and execute) the file but cannot write to, rename, or delete it.
/// Holding this handle across both the hash check *and* the spawn is what makes
/// the pin meaningful — the app runs elevated and ships as a portable folder, so
/// otherwise a same-user, medium-integrity process could swap the executable in
/// between and have its replacement launched with our administrator token. Same
/// contract as the NVIDIA inspector in `crates/app/src/video.rs`.
fn open_locked(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
    }
    #[cfg(not(windows))]
    std::fs::File::open(path)
}

/// Hash an already-open handle against the pinned build identity.
fn handle_is_supported(file: &mut std::fs::File) -> bool {
    let Ok(metadata) = file.metadata() else {
        return false;
    };
    if !metadata.is_file() || metadata.len() != PRESENTMON_SIZE {
        return false;
    }
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hash.update(&buffer[..read]),
            Err(_) => return false,
        }
    }
    <[u8; 32]>::from(hash.finalize()) == PRESENTMON_SHA256
}

/// Verify that `path` is the exact bundled PresentMon build.
///
/// Suitable for *discovery* only — the handle is closed before this returns, so
/// the answer is already stale by the time a caller could act on it. Anything
/// that goes on to execute the file must instead hold the handle from
/// [`open_locked`] across the spawn; see [`start_capture`].
pub fn is_supported_presentmon(path: &Path) -> bool {
    match open_locked(path) {
        Ok(mut file) => handle_is_supported(&mut file),
        Err(_) => false,
    }
}

/// Copy at most `limit` bytes to `writer`, then drain the rest of `reader`.
/// Returns `true` when input exceeded the limit.
fn copy_bounded(
    reader: &mut impl Read,
    writer: &mut impl Write,
    limit: u64,
) -> std::io::Result<bool> {
    std::io::copy(&mut reader.by_ref().take(limit), writer)?;
    let mut extra = [0_u8; 1];
    let overflow = reader.read(&mut extra)? != 0;
    if overflow {
        std::io::copy(reader, &mut std::io::sink())?;
    }
    Ok(overflow)
}

fn create_capture_file(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

/// Classify why a PresentMon process that exited **nonzero** failed, from its
/// exit code and captured stderr (pure — no IO, so it is unit-testable).
///
/// PresentMon 2.5.x, run without administrator rights, prints
/// `error: failed to start trace session: access denied.` and exits before
/// writing any CSV. When the stderr text names an access-denied / trace-session
/// failure (matched case-insensitively) this returns
/// [`BenchError::NeedsElevation`] so the UI can explain the UAC requirement.
///
/// Any other nonzero exit maps to [`BenchError::PresentMonFailed`], carrying the
/// exit code and the first [`STDERR_SNIPPET_LEN`] characters of stderr so the UI
/// can surface PresentMon's real message.
///
/// This must only be called for a genuinely nonzero exit: on a normal capture
/// (ended by `--terminate_on_proc_exit`) PresentMon exits `0`, and it may print
/// harmless warnings to stderr even on success — those must not be classified as
/// failures.
pub fn classify_presentmon_failure(exit_code: Option<i32>, stderr: &str) -> BenchError {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("access denied") || lower.contains("failed to start trace session") {
        return BenchError::NeedsElevation;
    }
    let snippet: String = stderr.trim().chars().take(STDERR_SNIPPET_LEN).collect();
    BenchError::PresentMonFailed {
        code: exit_code,
        stderr: snippet,
    }
}

/// Configuration for one PresentMon capture session.
#[derive(Debug, Clone)]
pub struct CaptureConfig {
    /// Path to the bundled `PresentMon.exe`.
    ///
    /// An elevated caller must pass a copy staged in a directory only it can
    /// write to, rather than the executable sitting in the portable app folder:
    /// a child's own image directory is searched before System32 for ordinary
    /// (non-KnownDLL) imports, and PresentMon imports `tdh.dll`. `bdo-optimizer`
    /// stages that copy in `crates/app/src/presentmon.rs`; [`start_capture`]
    /// makes the same directory the child's working directory.
    pub presentmon_path: PathBuf,
    /// Target process image name, e.g. `"BlackDesert64.exe"`.
    pub process_name: String,
    /// Destination CSV path PresentMon writes per-frame data to.
    pub output_csv: PathBuf,
}

/// Build the PresentMon CLI argument vector for `cfg` (pure — no IO).
///
/// Produces:
/// `--process_name <name> --output_stdout --no_console_stats --terminate_on_proc_exit --stop_existing_session`
///
/// * `--output_stdout` (instead of `--output_file`) because PresentMon opens its
///   output file **exclusively** — no other process can read it while the capture
///   runs, which breaks live tailing. We receive the CSV over the stdout pipe and
///   write [`CaptureConfig::output_csv`] ourselves, so the file stays readable.
/// * `--no_console_stats` suppresses the interactive stats display so stdout
///   carries only CSV.
/// * `--terminate_on_proc_exit` makes PresentMon exit when the game closes, so the
///   capture bounds the game's lifetime automatically.
/// * `--stop_existing_session` clears any orphaned ETW session left by a prior crash.
pub fn build_presentmon_args(cfg: &CaptureConfig) -> Vec<String> {
    vec![
        "--process_name".to_string(),
        cfg.process_name.clone(),
        "--output_stdout".to_string(),
        "--no_console_stats".to_string(),
        "--terminate_on_proc_exit".to_string(),
        "--stop_existing_session".to_string(),
    ]
}

/// The working directory to give the PresentMon child: the directory its own
/// image sits in.
///
/// The caller stages PresentMon into a directory it exclusively created (see
/// `crates/app/src/presentmon.rs`), so pointing the child's current directory
/// there keeps *both* places the Windows loader looks before System32 for an
/// ordinary (non-KnownDLL) import — the image directory and the current
/// directory — free of anything the app did not put there. Inheriting our own
/// working directory instead would leave the portable, user-writable app folder
/// on that search path.
///
/// A relative executable path is left alone: Windows resolves a relative
/// *program* path against the parent's working directory, so moving the child's
/// would make which executable runs depend on the two agreeing.
#[cfg(windows)]
fn child_working_dir(exe: &Path) -> Option<&Path> {
    exe.parent().filter(|dir| dir.is_absolute())
}

/// A handle to a running PresentMon capture child process.
///
/// PresentMon is spawned with stdout and stderr piped; a background thread drains
/// stderr into a shared buffer so the pipe never blocks the child, and the text is
/// available after exit for [`classify_presentmon_failure`].
///
/// Dropping the handle does **not** kill PresentMon; call [`CaptureHandle::finish`]
/// to end it explicitly, or rely on
/// `--terminate_on_proc_exit` when the game quits.
pub struct CaptureHandle {
    #[cfg(windows)]
    child: std::process::Child,
    /// The image `child` runs, reused to stop its trace session cleanly.
    #[cfg(windows)]
    exe: PathBuf,
    #[cfg(windows)]
    stderr_buf: std::sync::Arc<std::sync::Mutex<String>>,
    #[cfg(windows)]
    stderr_reader: Option<std::thread::JoinHandle<()>>,
    /// Thread copying PresentMon's stdout (the CSV stream) into `output_csv`.
    #[cfg(windows)]
    stdout_writer: Option<std::thread::JoinHandle<Result<(), String>>>,
}

impl CaptureHandle {
    /// Join the stderr-draining thread (if not already joined) and return the text
    /// it captured.
    #[cfg(windows)]
    fn take_stderr(&mut self) -> String {
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
        self.stderr_buf
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    #[cfg(windows)]
    fn take_stdout_error(&mut self) -> Option<String> {
        match self.stdout_writer.take().map(|writer| writer.join()) {
            None | Some(Ok(Ok(()))) => None,
            Some(Ok(Err(error))) => Some(error),
            Some(Err(_)) => Some("PresentMon output writer thread panicked".to_string()),
        }
    }

    /// Terminate the capture (if still running) and report why it ended.
    ///
    /// This is the counterpart the capture worker uses after its poll loop:
    ///
    /// * If PresentMon is **still running** — i.e. we are deliberately stopping it
    ///   (user pressed Stop, or the game exited) — its trace session is ended and `Ok(())` is
    ///   returned; that can produce a nonzero status that must **not** be treated as
    ///   a PresentMon failure, so the CSV written so far can still be parsed.
    /// * If PresentMon **already exited on its own** with status `0` (the normal
    ///   `--terminate_on_proc_exit` ending), `Ok(())` is returned.
    /// * If PresentMon **already exited on its own nonzero**, its captured stderr is
    ///   classified via [`classify_presentmon_failure`] and returned as the error —
    ///   [`BenchError::NeedsElevation`] for an access-denied / trace-session failure,
    ///   otherwise [`BenchError::PresentMonFailed`].
    ///
    /// `try_wait` distinguishes the "still running" case (`Ok(None)` → we kill) from
    /// the "already exited" case (`Ok(Some(status))` → inspect it); `std` caches the
    /// reaped status, so an earlier [`is_running`](Self::is_running) call that
    /// observed the exit does not perturb this.
    ///
    /// # Errors
    /// The classified PresentMon failure, or [`BenchError::Spawn`] if waiting fails.
    pub fn finish(mut self) -> Result<(), BenchError> {
        #[cfg(windows)]
        {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        let output_error = self.take_stdout_error();
                        let _ = self.take_stderr();
                        output_error.map_or(Ok(()), |error| Err(BenchError::Spawn(error)))
                    } else {
                        let _ = self.take_stdout_error();
                        let stderr = self.take_stderr();
                        Err(classify_presentmon_failure(status.code(), &stderr))
                    }
                }
                Ok(None) => {
                    // Still running — we are stopping it deliberately. Ask for
                    // the trace session to end first: that lets PresentMon write
                    // out its last rows and exit by itself. Killing it outright
                    // leaves the system-wide ETW session running, because those
                    // outlive the process that started them.
                    self.stop_trace_session();
                    if !exits_within(&mut self.child, std::time::Duration::from_secs(3)) {
                        let _ = self.child.kill();
                    }
                    let _ = self.child.wait();
                    let output_error = self.take_stdout_error();
                    let _ = self.take_stderr();
                    output_error.map_or(Ok(()), |error| Err(BenchError::Spawn(error)))
                }
                Err(e) => Err(BenchError::Spawn(e.to_string())),
            }
        }
        #[cfg(not(windows))]
        {
            Err(BenchError::UnsupportedPlatform)
        }
    }

    /// Run the same verified PresentMon build with `--terminate_existing_session`.
    /// Best effort: if it cannot run, the caller still kills the capture.
    #[cfg(windows)]
    fn stop_trace_session(&self) {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        // Same pin-then-spawn contract as `start_capture`.
        let Ok(mut locked) = open_locked(&self.exe) else {
            return;
        };
        if !handle_is_supported(&mut locked) {
            return;
        }
        let mut command = Command::new(&self.exe);
        command
            .arg("--terminate_existing_session")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(dir) = child_working_dir(&self.exe) {
            command.current_dir(dir);
        }
        if let Ok(mut stopper) = command.spawn() {
            if !exits_within(&mut stopper, std::time::Duration::from_secs(3)) {
                let _ = stopper.kill();
                let _ = stopper.wait();
            }
        }
    }

    /// Returns `true` while the PresentMon process is still running.
    pub fn is_running(&mut self) -> bool {
        #[cfg(windows)]
        {
            matches!(self.child.try_wait(), Ok(None))
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

/// Wait up to `limit` for `child` to exit; `false` if it is still running.
#[cfg(windows)]
fn exits_within(child: &mut std::process::Child, limit: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            _ => return false,
        }
    }
}

/// Spawn PresentMon for the given configuration.
///
/// PresentMon's ETW session requires the process to be **elevated (administrator)**.
/// The GUI is expected to request elevation up front. Run without it, PresentMon 2.5.x
/// does not fail the *spawn* — it starts, prints `failed to start trace session: access
/// denied.` to stderr, and exits nonzero without writing a CSV. That case is detected
/// after the fact via [`CaptureHandle::finish`], which classifies the captured stderr;
/// this function only maps an OS-level access-denied *spawn* refusal to
/// [`BenchError::NeedsElevation`].
///
/// PresentMon is spawned with stdout and stderr piped so [`CaptureHandle::finish`] can
/// inspect stderr; a background thread drains each pipe to keep the child unblocked.
///
/// # Errors
/// * [`BenchError::PresentMonNotFound`] if the executable path does not exist.
/// * [`BenchError::NeedsElevation`] on an access-denied spawn.
/// * [`BenchError::Spawn`] on any other spawn failure.
/// * [`BenchError::UnsupportedPlatform`] on non-Windows targets.
pub fn start_capture(cfg: &CaptureConfig) -> Result<CaptureHandle, BenchError> {
    if !cfg.presentmon_path.exists() {
        return Err(BenchError::PresentMonNotFound(cfg.presentmon_path.clone()));
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        use std::sync::{Arc, Mutex};

        // Spawn PresentMon without a console window. PresentMon is a console
        // program; without this flag Windows allocates a visible black console
        // for it that pops up over the game the moment a capture starts. stdout
        // and stderr are still piped below, so suppressing the window costs us
        // nothing — we already read its output through the pipes.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        // Hold this handle across the spawn below. It denies other processes
        // write / rename / delete access, so the binary we hashed is provably
        // the binary Windows loads — no swap window between check and use.
        let mut locked = open_locked(&cfg.presentmon_path)
            .map_err(|_| BenchError::UntrustedPresentMon(cfg.presentmon_path.clone()))?;
        if !handle_is_supported(&mut locked) {
            return Err(BenchError::UntrustedPresentMon(cfg.presentmon_path.clone()));
        }

        let output_path = cfg.output_csv.clone();
        let output_file = create_capture_file(&output_path).map_err(|error| {
            BenchError::Spawn(format!(
                "could not exclusively create capture CSV {}: {error}",
                output_path.display()
            ))
        })?;

        let args = build_presentmon_args(cfg);
        let mut command = Command::new(&cfg.presentmon_path);
        command
            .args(&args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Give the child the staged directory as its working directory instead
        // of inheriting ours, which for a portable build is a folder any
        // same-user process can drop a DLL into.
        if let Some(dir) = child_working_dir(&cfg.presentmon_path) {
            command.current_dir(dir);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                drop(output_file);
                let _ = std::fs::remove_file(&output_path);
                return Err(BenchError::NeedsElevation);
            }
            Err(e) => {
                drop(output_file);
                let _ = std::fs::remove_file(&output_path);
                return Err(BenchError::Spawn(e.to_string()));
            }
        };
        // Windows has loaded the image by now, so the pin has done its job.
        // Dropping explicitly keeps that guarantee from silently depending on
        // where this binding happens to fall out of scope.
        drop(locked);

        // PresentMon streams the CSV over stdout (--output_stdout); copy it into
        // output_csv ourselves. Unlike PresentMon's own --output_file (opened
        // exclusively), our file is share-readable, so the live tailer can poll
        // it mid-capture. Copying also keeps the pipe drained. If the file can't
        // be written the pipe is still drained and the error is reported.
        let stdout_writer = child.stdout.take().map(|mut out| {
            std::thread::spawn(move || {
                let mut file = output_file;
                match copy_bounded(&mut out, &mut file, MAX_CAPTURE_BYTES) {
                    Ok(false) => Ok(()),
                    Ok(true) => Err(format!(
                        "capture output exceeded {} MiB and was stopped",
                        MAX_CAPTURE_BYTES / 1024 / 1024
                    )),
                    Err(error) => Err(format!("could not write capture CSV: {error}")),
                }
            })
        });

        // Drain stderr into a shared buffer for post-exit classification.
        let stderr_buf = Arc::new(Mutex::new(String::new()));
        let stderr_reader = child.stderr.take().map(|mut err| {
            let buf = stderr_buf.clone();
            std::thread::spawn(move || {
                let mut bytes = Vec::with_capacity(MAX_STDERR_BYTES as usize);
                let truncated =
                    copy_bounded(&mut err, &mut bytes, MAX_STDERR_BYTES).unwrap_or(false);
                let mut s = String::from_utf8_lossy(&bytes).into_owned();
                if truncated {
                    s.push_str("\n[stderr truncated]");
                }
                if let Ok(mut guard) = buf.lock() {
                    guard.push_str(&s);
                }
            })
        });

        Ok(CaptureHandle {
            child,
            exe: cfg.presentmon_path.clone(),
            stderr_buf,
            stderr_reader,
            stdout_writer,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = cfg;
        Err(BenchError::UnsupportedPlatform)
    }
}

/// PID of the first running process whose image name matches `name`
/// (case-insensitive), or `None` if it is not currently running. Lists names
/// only; no process is opened.
pub fn is_process_running(name: &str) -> Option<u32> {
    bdo_launch::find_process_id(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> CaptureConfig {
        CaptureConfig {
            presentmon_path: PathBuf::from("vendor/presentmon/PresentMon.exe"),
            process_name: "BlackDesert64.exe".to_string(),
            output_csv: PathBuf::from("out.csv"),
        }
    }

    #[test]
    fn args_contain_all_flags_in_order() {
        let args = build_presentmon_args(&cfg());
        assert_eq!(
            args,
            vec![
                "--process_name",
                "BlackDesert64.exe",
                "--output_stdout",
                "--no_console_stats",
                "--terminate_on_proc_exit",
                "--stop_existing_session",
            ]
        );
    }

    #[test]
    fn args_reflect_custom_process_and_never_leak_csv_path() {
        let mut c = cfg();
        c.process_name = "Game.exe".to_string();
        c.output_csv = PathBuf::from("C:/tmp/frames.csv");
        let args = build_presentmon_args(&c);
        let joined = args.join(" ");
        assert!(joined.contains("Game.exe"));
        // The CSV is written by us from PresentMon's stdout, never by PresentMon.
        assert!(!joined.contains("frames.csv"));
    }

    #[test]
    fn start_capture_missing_exe_reports_not_found() {
        let mut c = cfg();
        c.presentmon_path = PathBuf::from("definitely/not/here/PresentMon.exe");
        assert!(matches!(
            start_capture(&c),
            Err(BenchError::PresentMonNotFound(_))
        ));
    }

    #[cfg(windows)]
    #[test]
    fn start_capture_refuses_an_existing_untrusted_executable() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"not PresentMon").unwrap();
        let mut c = cfg();
        c.presentmon_path = file.path().to_path_buf();
        assert!(matches!(
            start_capture(&c),
            Err(BenchError::UntrustedPresentMon(_))
        ));
    }

    #[cfg(windows)]
    #[test]
    fn child_runs_from_the_directory_its_image_was_staged_in() {
        let dir = std::env::temp_dir().join("bdo-optimizer-presentmon-run-1-2-3");
        let exe = dir.join("PresentMon.exe");
        assert_eq!(child_working_dir(&exe), Some(dir.as_path()));
    }

    #[cfg(windows)]
    #[test]
    fn child_working_dir_declines_a_relative_executable() {
        // Windows resolves a relative program path against *our* working
        // directory, so it must not be moved out from under the spawn.
        assert_eq!(
            child_working_dir(Path::new("vendor/presentmon/PresentMon.exe")),
            None
        );
        assert_eq!(child_working_dir(Path::new("PresentMon.exe")), None);
    }

    #[test]
    fn nonexistent_process_not_running() {
        assert!(is_process_running("this_process_should_not_exist_zzz.exe").is_none());
    }

    #[test]
    fn classify_access_denied_is_needs_elevation() {
        let stderr = "error: failed to start trace session: access denied.\n";
        assert!(matches!(
            classify_presentmon_failure(Some(6), stderr),
            BenchError::NeedsElevation
        ));
    }

    #[test]
    fn classify_trace_session_phrase_is_needs_elevation() {
        // The trace-session phrase alone (any casing) is enough.
        let stderr = "ERROR: Failed To Start Trace Session";
        assert!(matches!(
            classify_presentmon_failure(Some(6), stderr),
            BenchError::NeedsElevation
        ));
    }

    #[test]
    fn classify_other_failure_carries_code_and_stderr() {
        let stderr = "error: could not open output file\n";
        match classify_presentmon_failure(Some(2), stderr) {
            BenchError::PresentMonFailed { code, stderr: s } => {
                assert_eq!(code, Some(2));
                assert_eq!(s, "error: could not open output file");
            }
            other => panic!("expected PresentMonFailed, got {other:?}"),
        }
    }

    #[test]
    fn classify_truncates_long_stderr_to_snippet_len() {
        let stderr = "x".repeat(2000);
        match classify_presentmon_failure(None, &stderr) {
            BenchError::PresentMonFailed { code, stderr: s } => {
                assert_eq!(code, None);
                assert_eq!(s.chars().count(), STDERR_SNIPPET_LEN);
            }
            other => panic!("expected PresentMonFailed, got {other:?}"),
        }
    }

    #[test]
    fn bounded_copy_caps_output_and_drains_the_source() {
        let input = vec![b'x'; 32];
        let mut reader = std::io::Cursor::new(input);
        let mut output = Vec::new();

        assert!(copy_bounded(&mut reader, &mut output, 8).unwrap());
        assert_eq!(output.len(), 8);
        assert_eq!(reader.position(), 32);
    }

    #[test]
    fn output_file_creation_never_overwrites_an_existing_path() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"sentinel").unwrap();

        assert!(create_capture_file(file.path()).is_err());
        assert_eq!(std::fs::read(file.path()).unwrap(), b"sentinel");
    }

    /// The whole PresentMon pin rests on one Windows behaviour: a handle opened
    /// with `FILE_SHARE_READ` alone still lets the loader execute the image
    /// while blocking any writer. If that were wrong the pin would either be
    /// useless (writer gets in) or would break capture outright (spawn fails),
    /// and neither shows up without an elevated PresentMon run — so prove it
    /// here against a stand-in executable instead.
    #[cfg(windows)]
    #[test]
    fn a_locked_executable_still_runs_but_cannot_be_written() {
        let dir = std::env::temp_dir().join(format!("bdo-lock-exec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("stand-in.exe");
        let system_cmd = PathBuf::from(std::env::var("ComSpec").unwrap_or_default());
        std::fs::copy(&system_cmd, &exe).unwrap();

        let held = open_locked(&exe).expect("the pinned handle must open");

        // The loader must still be able to start it.
        let status = std::process::Command::new(&exe)
            .args(["/c", "exit 0"])
            .status()
            .expect("a locked executable must still be spawnable");
        assert!(status.success());

        // …and a tamperer must be locked out for as long as we hold it.
        assert!(
            std::fs::OpenOptions::new().write(true).open(&exe).is_err(),
            "a pinned executable must not be writable"
        );
        assert!(
            std::fs::remove_file(&exe).is_err(),
            "a pinned executable must not be deletable"
        );

        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
