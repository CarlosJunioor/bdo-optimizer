//! PresentMon executable path resolution.
//!
//! We look for `PresentMon.exe` in two layouts, in priority order:
//!
//! 1. **Installed / release layout** — the hash-pinned bundled copy next to the
//!    running `bdo-optimizer.exe`.
//! 2. **Dev layout** — `vendor/presentmon/PresentMon.exe` at the workspace root,
//!    resolved from the compile-time manifest directory in debug builds.
//!
//! If neither exists, resolution returns `None` and the UI reports the two
//! expected locations.

use std::path::{Path, PathBuf};

/// The bundled PresentMon executable file name.
pub const PRESENTMON_EXE: &str = "PresentMon.exe";

/// Build the ordered list of candidate `PresentMon.exe` paths for the given
/// executable directory and current working directory.
///
/// Pure: performs no filesystem access, so it can be unit-tested with synthetic
/// directories. Candidate order matches the documented priority: the exe-dir
/// copy first, then the compile-time workspace path in debug builds.
pub fn candidate_paths(exe_dir: Option<&Path>, _cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = exe_dir {
        out.push(dir.join(PRESENTMON_EXE));
    }
    #[cfg(debug_assertions)]
    out.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../vendor/presentmon")
            .join(PRESENTMON_EXE),
    );
    out
}
/// Return the first candidate that satisfies `exists`.
///
/// Split from the filesystem so tests can supply a fake predicate.
pub fn first_existing(candidates: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    candidates.iter().find(|p| exists(p)).cloned()
}

fn is_trusted_presentmon(path: &Path) -> bool {
    bdo_bench::is_supported_presentmon(path)
}

/// Resolve the bundled `PresentMon.exe`, or `None` if it cannot be found.
///
/// Uses [`std::env::current_exe`] and [`std::env::current_dir`] to seed the
/// candidate list, then returns the first path that exists on disk.
pub fn resolve() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(Path::parent);
    let candidates = candidate_paths(exe_dir, None);
    first_existing(&candidates, is_trusted_presentmon).and_then(|path| path.canonicalize().ok())
}

/// A copy of the bundled PresentMon staged in a directory this run owns.
///
/// The directory is removed when the guard drops, so the copy is cleaned up on
/// every exit path of a capture — normal end, cancellation, a reported error,
/// or a panic unwinding the worker thread.
#[cfg(windows)]
pub struct StagedPresentMon {
    /// Held, not just remembered: the handle inside it is what keeps the copy
    /// where it was staged for the whole capture — see [`crate::privdir`].
    dir: crate::privdir::PrivDir,
    exe: PathBuf,
}

#[cfg(windows)]
impl StagedPresentMon {
    /// The staged `PresentMon.exe` to spawn.
    pub fn exe(&self) -> &Path {
        &self.exe
    }
}

#[cfg(windows)]
impl Drop for StagedPresentMon {
    fn drop(&mut self) {
        // Best effort: by now the capture has stopped PresentMon, so nothing of
        // ours holds the copy open. A directory left behind by a failed delete
        // is inert — it was created exclusively and carries a High integrity
        // label, so no lower-integrity process can put anything in it.
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Copy the bundled PresentMon into a private, exclusively-created,
/// integrity-labelled directory and hand back the staged copy.
///
/// Capture runs elevated — PresentMon's ETW session requires it — and the
/// bundled copy lives in the portable folder the user unzipped, which a
/// same-user, medium-integrity process can write into. Hash-pinning the
/// executable proves *that file* is ours, but Windows searches a process's own
/// image directory before System32 for ordinary (non-KnownDLL) imports, and the
/// bundled PresentMon imports `tdh.dll`. Spawned from the app folder, a planted
/// `tdh.dll` beside the pinned executable is loaded into a child holding our
/// administrator token without the executable being touched at all. A directory
/// created for this run alone has nothing to find. This is the same treatment
/// the NVIDIA inspector already gets in [`crate::video`].
///
/// The bytes are read through a `FILE_SHARE_READ` handle that is held across the
/// verification, so the file checked is the file copied — nothing can be swapped
/// in between. [`bdo_bench::start_capture`] then re-opens the staged copy under
/// its own pin, re-checks the hash and holds that handle across the spawn, so
/// what actually runs is verified at the moment it is executed.
#[cfg(windows)]
pub fn stage(source: &Path) -> Result<StagedPresentMon, String> {
    use std::io::{Read, Write};
    use std::os::windows::fs::OpenOptionsExt;

    /// Others may read (and execute) the file, but not write, rename or delete
    /// it, for as long as this handle lives.
    const FILE_SHARE_READ: u32 = 0x0000_0001;

    let mut pinned = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(source)
        .map_err(|e| format!("could not open {}: {e}", source.display()))?;
    // Opening the path a second time to hash it is sound here, unlike at
    // discovery time: the pin above denies write, rename and delete, so no
    // other file can take this path between the check and the copy below.
    if !is_trusted_presentmon(source) {
        return Err(format!(
            "{} does not match the bundled PresentMon build, so no capture was started",
            source.display()
        ));
    }
    let mut bytes = Vec::new();
    pinned
        .read_to_end(&mut bytes)
        .map_err(|e| format!("could not read {}: {e}", source.display()))?;

    let dir = crate::privdir::create("bdo-optimizer-presentmon-run")?;
    // Built before the copy is written so that every failure below still takes
    // the directory with it on the way out.
    let staged = StagedPresentMon {
        exe: dir.join(PRESENTMON_EXE),
        dir,
    };
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(&staged.exe)
        .map_err(|e| format!("could not create {}: {e}", staged.exe.display()))?;
    out.write_all(&bytes)
        .and_then(|()| out.sync_all())
        .map_err(|e| format!("could not write {}: {e}", staged.exe.display()))?;
    drop(out);
    Ok(staged)
}

/// The two human-readable locations shown to the user when resolution fails.
pub fn expected_locations() -> [String; 2] {
    [
        format!("next to the app executable ({PRESENTMON_EXE})"),
        format!("vendor/presentmon/{PRESENTMON_EXE} under the project root"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_dir_copy_is_first_candidate() {
        let exe_dir = Path::new("/opt/bdo");
        let cands = candidate_paths(Some(exe_dir), None);
        assert_eq!(cands[0], PathBuf::from("/opt/bdo").join(PRESENTMON_EXE));
    }

    #[test]
    fn untrusted_ancestor_is_not_a_candidate() {
        let cands = candidate_paths(
            Some(Path::new("/untrusted/target/debug")),
            Some(Path::new("/untrusted")),
        );
        assert!(
            !cands.contains(&PathBuf::from("/untrusted/vendor/presentmon").join(PRESENTMON_EXE))
        );
    }
    #[test]
    fn first_existing_prefers_earlier_candidate() {
        let a = PathBuf::from("/a/PresentMon.exe");
        let b = PathBuf::from("/repo/vendor/presentmon/PresentMon.exe");
        let cands = vec![a.clone(), b.clone()];
        // Both "exist": the earlier one (exe-dir copy) must win.
        let got = first_existing(&cands, |_| true).unwrap();
        assert_eq!(got, a);
    }

    #[test]
    fn first_existing_skips_missing() {
        let a = PathBuf::from("/a/PresentMon.exe");
        let b = PathBuf::from("/repo/vendor/presentmon/PresentMon.exe");
        let cands = vec![a.clone(), b.clone()];
        // Only the vendor copy exists.
        let got = first_existing(&cands, |p| p == b).unwrap();
        assert_eq!(got, b);
    }

    #[test]
    fn none_when_nothing_exists() {
        let cands = candidate_paths(Some(Path::new("/x/bin")), None);
        assert!(first_existing(&cands, |_| false).is_none());
    }

    fn bundled() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../vendor/presentmon")
            .join(PRESENTMON_EXE)
    }

    #[test]
    fn bundled_presentmon_hash_rejects_modified_copy() {
        let bundled = bundled();
        assert!(is_trusted_presentmon(&bundled));

        let copy = std::env::temp_dir().join(format!(
            "bdo-presentmon-hash-test-{}.exe",
            std::process::id()
        ));
        let mut bytes = std::fs::read(&bundled).unwrap();
        bytes[0] ^= 1;
        std::fs::write(&copy, bytes).unwrap();
        assert!(!is_trusted_presentmon(&copy));
        std::fs::remove_file(copy).unwrap();
    }

    /// The point of staging is not only that the copy is the bundled build —
    /// the hash pin already proves that — but that the directory it runs from
    /// holds nothing else, because Windows searches it before System32 for
    /// PresentMon's ordinary (non-KnownDLL) imports such as `tdh.dll`.
    #[cfg(windows)]
    #[test]
    fn staging_puts_a_verified_copy_alone_in_a_private_directory() {
        let staged = stage(&bundled()).expect("the bundled build must stage");
        let exe = staged.exe().to_path_buf();
        let dir = exe
            .parent()
            .expect("the staged copy has a parent")
            .to_path_buf();

        assert!(
            is_trusted_presentmon(&exe),
            "the copy must be byte-identical"
        );
        let beside: Vec<_> = std::fs::read_dir(&dir)
            .expect("the staged directory must be readable")
            .map(|entry| entry.expect("a staged entry").file_name())
            .collect();
        assert_eq!(beside, vec![std::ffi::OsString::from(PRESENTMON_EXE)]);

        drop(staged);
        assert!(!dir.exists(), "the staged directory must go on drop");
    }

    #[cfg(windows)]
    #[test]
    fn staging_refuses_an_executable_that_is_not_the_bundled_build() {
        let path = std::env::temp_dir().join(format!(
            "bdo-presentmon-stage-test-{}.exe",
            std::process::id()
        ));
        std::fs::write(&path, b"not PresentMon").unwrap();
        assert!(stage(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn no_duplicate_candidates() {
        // When exe_dir and cwd share ancestors, candidates must not repeat.
        let cands = candidate_paths(
            Some(Path::new("/repo/target/debug")),
            Some(Path::new("/repo")),
        );
        let mut sorted = cands.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            cands.len(),
            "duplicate candidate paths: {cands:?}"
        );
    }
}
