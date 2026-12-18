//! Exclusively-owned temporary directories that other processes cannot write
//! into.
//!
//! Two features stage files that are later executed with this app's token: the
//! updater unpacks a release beside the running executable, and the NVIDIA step
//! runs Profile Inspector out of a scratch folder. Both used to build that
//! folder with `create_dir` and call it private. Winning `create_dir` only
//! proves nobody got there *first* — the temp folder belongs to the user, so a
//! medium-integrity process running as that same user can still write into the
//! directory afterwards: replace a staged executable, or plant a DLL the child
//! will resolve from its own directory before System32.
//!
//! A DACL cannot express the difference (same user, same SID). A **mandatory
//! integrity label** can: integrity is checked before the DACL, and a
//! medium-integrity process cannot write up to a high-integrity object. So the
//! directory is created exclusively *and* labelled.
//!
//! Labelling is only possible, and only necessary, when elevated. Raising a
//! label above your own integrity level needs `SeRelabelPrivilege`, so an
//! unelevated attempt fails with `ERROR_PRIVILEGE_NOT_HELD` — and unelevated
//! there is nothing to escalate to, because whatever is staged runs with
//! exactly the privileges the attacker already has. Elevated therefore fails
//! closed; unelevated skips the label.
//!
//! A label protects what is *inside* the directory. It says nothing about the
//! **pathname leading to it**, and that is a separate hole: the root comes from
//! `std::env::temp_dir()`, which is an environment lookup (`TMP`, then `TEMP`,
//! then the profile) that the unelevated user controls, and a directory
//! junction needs no privilege to create or re-point. Aim `TMP` at a junction,
//! let the elevated app create and label a staging directory through it, then
//! swing the junction somewhere else: every consumer here re-resolves the
//! staging area *by name*, so the next write — and the spawn that follows —
//! lands in a directory the attacker owns, whose own DLLs the child then loads
//! from its image directory.
//!
//! Moving the root somewhere the user cannot reach is not the answer. A
//! machine-wide folder hands the staging tree whatever inheritable access the
//! parent carries, and a restrictive access-control list of our own locks out
//! elevated tokens that are not in Administrators at all — Backup Operators, a
//! user holding one filtered privilege, `LOCAL SERVICE` — every one of which
//! reaches this code legitimately, because [`bdo_launch::is_elevated`] reads
//! `TokenElevation` and not group membership. The root therefore stays where
//! the user's temp folder is, and the redirection is closed instead by
//! [`resolve_root`] and [`pin_created`]: resolve the root once up front, and
//! then hold the created directory open by handle for as long as it is used.

use std::path::{Path, PathBuf};

/// A private staging directory, and the open handle that keeps it where it was
/// made.
///
/// The path and the handle travel as one value deliberately. This used to hand
/// back a bare [`PathBuf`], and a bare path is only as trustworthy as the least
/// trustworthy component that can still be swapped underneath it. Keeping the
/// handle inside the same value means no caller can hold on to the path while
/// letting the pin go, which is the one mistake that would quietly reopen the
/// hole — the same slip [`crate::gameconfig::DirGuard`] guards against with
/// `#[must_use]`.
#[must_use = "dropping the staging directory unpins it"]
pub struct PrivDir {
    /// Fully resolved before the directory was created, so no component of it
    /// is a link that could be re-pointed at somewhere else.
    path: PathBuf,
    /// Held, never read. Windows refuses to rename or delete a directory while
    /// a handle is open anywhere beneath it, so this one pins every ancestor of
    /// the staging area for as long as the staging area is in use: no directory
    /// on the resolved path can be moved aside and replaced by a junction.
    #[allow(dead_code)]
    pin: std::fs::File,
}

impl PrivDir {
    /// The resolved path of the staging directory.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// So a `PrivDir` reads as the path it replaced at the call sites that only
/// want to join a file name onto it.
impl std::ops::Deref for PrivDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for PrivDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

/// Create a fresh directory under the temp folder that this process owns and,
/// when elevated, that lower-integrity processes cannot write into.
///
/// `prefix` distinguishes the caller in the directory name; it has no security
/// role (the name is not a secret, exclusivity comes from `create_dir`).
pub fn create(prefix: &str) -> Result<PrivDir, String> {
    create_in(&std::env::temp_dir(), prefix)
}

/// [`create`], with the root spelled out so the tests can aim it at a junction
/// and prove the redirection is actually closed.
fn create_in(base: &Path, prefix: &str) -> Result<PrivDir, String> {
    let base = resolve_root(base)?;
    // Read once and passed down: the label and the check that the label took
    // have to agree about which case they are in, and a second call could in
    // principle answer differently.
    let elevated = bdo_launch::is_elevated();
    let pid = std::process::id();
    for attempt in 0..64u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(attempt);
        let dir = base.join(format!("{prefix}-{pid}-{nanos}-{attempt}"));
        // `CreateDirectoryW` is atomic and fails when the path exists, so the
        // first name that succeeds is one nobody else holds — *and* the label
        // is part of the same call, so the directory is never briefly writable
        // under a name someone else can see.
        match create_labelled(&dir, elevated) {
            Ok(()) => {
                return match pin_created(&dir, elevated) {
                    Ok(pin) => Ok(PrivDir { path: dir, pin }),
                    // The directory failed its own check, so nothing may be
                    // staged in it. Take it back out rather than leave a
                    // suspect one behind for the next run to trip over.
                    Err(e) => {
                        let _ = std::fs::remove_dir(&dir);
                        Err(e)
                    }
                };
            }
            Err(Create::Exists) => continue,
            Err(Create::Failed(e)) => return Err(e),
        }
    }
    Err(format!("could not create a private {prefix} directory"))
}

/// Resolve the staging root *before* anything is created under it.
///
/// Every reparse point on the way in is collapsed here, so the name this
/// returns — and every name built from it — walks real directories all the way
/// down. Re-pointing the junction afterwards then changes nothing, because
/// nothing we hand out goes through it any more. This is the same first half of
/// the discipline [`crate::gameconfig::pin_dir_chain`] applies to the config
/// folder: act on the canonical path, never on the caller's spelling of it.
///
/// Resolution alone leaves one gap — a directory that is real *now* could be
/// renamed away and a junction put in its place a moment later. Closing that is
/// [`pin_created`]'s job.
fn resolve_root(base: &Path) -> Result<PathBuf, String> {
    let resolved = base.canonicalize().map_err(|e| {
        format!(
            "the temporary folder {} could not be resolved ({e}), so this step was not run",
            base.display()
        )
    })?;
    Ok(plain(&resolved))
}

/// Undo the `\\?\` prefix `canonicalize` puts on its answer.
///
/// The prefix is not cosmetic here: the staged path is handed to `curl.exe`,
/// `tar.exe` and the .NET Profile Inspector on a command line, and a verbatim
/// path is not something all of them parse. Dropping it is safe precisely
/// *because* the path is already canonical — there is no `..`, no short name
/// and no link left for the ordinary normalization to resolve differently.
fn plain(path: &Path) -> PathBuf {
    use std::path::{Component, Prefix};

    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return path.to_path_buf();
    };
    let mut out = match prefix.kind() {
        Prefix::VerbatimDisk(letter) => PathBuf::from(format!("{}:\\", letter as char)),
        Prefix::VerbatimUNC(server, share) => {
            let mut unc = std::ffi::OsString::from(r"\\");
            unc.push(server);
            unc.push(r"\");
            unc.push(share);
            PathBuf::from(unc)
        }
        // Already plain, or a device path that must not be rewritten at all.
        _ => return path.to_path_buf(),
    };
    for component in components {
        // The root separator is already part of what was just built.
        if !matches!(component, Component::RootDir) {
            out.push(component);
        }
    }
    out
}

/// Open the directory that was just created and prove it is the one we meant.
///
/// Winning `CreateDirectoryW` says a directory now exists under that name. It
/// does not say the name still leads there, and on its own it does nothing to
/// stop the name leading somewhere else a moment later. One open settles all
/// three questions, so there is no second lookup to race:
///
/// 1. `FILE_FLAG_OPEN_REPARSE_POINT` makes the open refuse to follow a link, so
///    a link swapped in at the leaf is opened as itself and rejected instead of
///    silently followed. Classifying from the handle rather than re-inspecting
///    the path is what makes that atomic — [`crate::gameconfig::pin_dir`] takes
///    the same care, and its name-surrogate test is reused here so an OneDrive
///    placeholder is still not mistaken for a redirection.
/// 2. `GetFinalPathNameByHandleW` says where the handle actually landed. If a
///    directory above ours was re-pointed between [`resolve_root`] and the
///    create, the answer differs from the name we built, and the staging area
///    is refused rather than used.
/// 3. The handle is *kept*. Windows will not rename or delete a directory while
///    a handle is open beneath it, so from here on no ancestor can be moved out
///    of the way and a junction dropped in its place. That is what turns a
///    one-off check into a property that holds for the whole staging lifetime.
///
/// The share mode is deliberately permissive. Keeping other processes *out of*
/// the directory is the mandatory label's job, not this handle's; denying
/// delete sharing would only break the callers' own `remove_dir_all` cleanup —
/// the exact bug [`crate::video`] documents against its staged-inspector pin,
/// which left a copy of the inspector in the temp folder after every run — and
/// would buy nothing, because ancestor pinning holds whatever the share mode
/// says.
fn pin_created(dir: &Path, elevated: bool) -> Result<std::fs::File, String> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
    /// Needed to read the label back below; the creator always holds it.
    const READ_CONTROL: u32 = 0x0002_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const FILE_SHARE_DELETE: u32 = 0x0000_0004;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

    let handle = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)
        .map_err(|e| format!("could not hold {} open: {e}", dir.display()))?;

    let surrogate = match crate::gameconfig::is_name_surrogate(&handle) {
        Ok(answer) => answer,
        // The same fallback `pin_dir` takes: a filesystem that does not
        // implement the query still needs an answer, and the path-based check
        // is weaker only in being a second lookup.
        Err(_) => std::fs::symlink_metadata(dir)
            .map_err(|e| format!("could not inspect {}: {e}", dir.display()))?
            .file_type()
            .is_symlink(),
    };
    if surrogate {
        return Err(format!(
            "{} is a link rather than the folder that was just created, so this step was not run",
            dir.display()
        ));
    }

    let landed = final_path(&handle)?;
    if !same_path(&landed, dir) {
        return Err(format!(
            "the private folder meant for {} was created at {} instead — a folder on that path \
             was redirected, so this step was not run",
            dir.display(),
            landed.display()
        ));
    }

    // Fail closed when the label did not take. `CreateDirectoryW` reports
    // success on a filesystem that simply drops the system-access-control list
    // it was handed — FAT and some network redirectors do — and an unlabelled
    // elevated staging area is the very thing this module exists to prevent.
    // Only a *definite* "no label" is refused: an unanswerable query is not
    // evidence of a missing label, so it is treated the way `pin_dir` treats a
    // filesystem that cannot classify a reparse point, and passes.
    if elevated && labelled(&handle) == Some(false) {
        return Err(format!(
            "the folder created at {} could not be protected from lower-privileged programs — \
             its filesystem does not keep integrity labels — so this step was not run",
            dir.display()
        ));
    }
    Ok(handle)
}

/// Where `handle` actually is, as Windows resolves it now.
fn final_path(handle: &std::fs::File) -> Result<PathBuf, String> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED};

    let mut buffer = vec![0u16; 512];
    loop {
        // SAFETY: a live handle, and the callee is handed the buffer together
        // with its length.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                HANDLE(handle.as_raw_handle() as _),
                &mut buffer,
                FILE_NAME_NORMALIZED,
            )
        } as usize;
        if len == 0 {
            return Err(format!(
                "could not confirm where the private folder is: {}",
                windows::core::Error::from_thread()
            ));
        }
        // A length short of the buffer means the whole path fitted; otherwise it
        // is the size needed, so grow once and ask again.
        if len < buffer.len() {
            buffer.truncate(len);
            let text = std::ffi::OsString::from_wide(&buffer);
            return Ok(plain(Path::new(&text)));
        }
        buffer = vec![0u16; len + 1];
    }
}

/// Whether two Windows paths name the same place.
///
/// Compared case-insensitively because the filesystem is. Both sides come from
/// the same `GetFinalPathNameByHandleW` family and should already agree
/// character for character; refusing a staging area over a difference in letter
/// case would be a hard failure for no gain, since a redirection changes which
/// directories a path names, not how they are spelled.
fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(b.as_os_str().to_string_lossy().as_ref())
}

/// Whether the directory behind `handle` carries a mandatory label at all, or
/// `None` when the platform could not say.
///
/// Read back as SDDL rather than by walking the access-control list, because
/// SDDL is what the label was built from in [`create_labelled`] — one notation,
/// not two.
///
/// It asks whether *a* mandatory-label entry is there, not whether it reads
/// exactly `(ML;;NW;;;HI)`. The only label ever requested here is that one, and
/// `CreateDirectoryW` either takes the descriptor it was handed or drops the
/// system-access-control list wholesale — there is no path that leaves a
/// *different* label behind. Testing for presence therefore answers the real
/// question ("did the filesystem keep it?") while making it impossible for a
/// difference in how Windows spells the entry back to turn a perfectly
/// protected directory into a refusal.
fn labelled(handle: &std::fs::File) -> Option<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
        SE_FILE_OBJECT,
    };
    use windows::Win32::Security::{LABEL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};

    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: a live handle, and `descriptor` is a valid out-parameter the
    // callee allocates; every other out-parameter is declined.
    let queried = unsafe {
        GetSecurityInfo(
            HANDLE(handle.as_raw_handle() as _),
            SE_FILE_OBJECT,
            LABEL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            Some(&mut descriptor),
        )
    };
    if queried != ERROR_SUCCESS {
        return None;
    }

    let mut text = windows::core::PWSTR::null();
    // SAFETY: `descriptor` was allocated above and outlives the call; `text` is
    // a valid out-parameter the callee allocates.
    let converted = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            LABEL_SECURITY_INFORMATION,
            &mut text,
            None,
        )
    };
    let sddl = converted.ok().map(|()| {
        // SAFETY: NUL-terminated and allocated by the call above.
        let owned = unsafe { text.to_string() }.unwrap_or_default();
        // SAFETY: allocated by the conversion, not used after this point.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(text.as_ptr().cast())));
        }
        owned
    });
    // SAFETY: allocated by the query above, not used after this point.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
    }
    // `(ML;` opens a mandatory-label entry; an empty string is what a
    // filesystem that kept nothing comes back with.
    Some(sddl?.contains("(ML;"))
}

/// A named mutex that spans Windows sessions where possible.
///
/// The state these locks protect — a portable install folder, the driver
/// profile — is machine-wide, but a `Local\` mutex is per logon session, so
/// under Fast User Switching or RDP two copies would each hold "the" lock and
/// race anyway. `Global\` fixes that, at the cost of needing
/// `SeCreateGlobalPrivilege`, which standard users do not hold. Falling back
/// keeps an unelevated app working, while the elevated case — the one that can
/// corrupt a shared install — always gets the cross-session object.
pub fn cross_session_mutex(name: &str) -> Result<windows::Win32::Foundation::HANDLE, String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Threading::CreateMutexW;

    for scope in [r"Global\", r"Local\"] {
        let wide: Vec<u16> = format!("{scope}{name}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `wide` is a NUL-terminated string alive across the call.
        if let Ok(handle) = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) } {
            return Ok(handle);
        }
    }
    Err("could not create the lock".to_string())
}

/// A held named mutex, released on drop.
pub struct MutexGuard(windows::Win32::Foundation::HANDLE);

impl Drop for MutexGuard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::ReleaseMutex;
        // SAFETY: owned by this guard and released exactly once.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// Take `name` cross-session, waiting up to 30 seconds for another instance.
pub fn lock(name: &str) -> Result<MutexGuard, String> {
    use windows::Win32::Foundation::WAIT_TIMEOUT;
    use windows::Win32::System::Threading::WaitForSingleObject;

    let handle = cross_session_mutex(name)?;
    // SAFETY: a live mutex handle from the call above.
    if unsafe { WaitForSingleObject(handle, 30_000) } == WAIT_TIMEOUT {
        // SAFETY: closing a handle we own and do not use again.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
        }
        return Err(
            "another copy of BDO Optimizer is changing the same setting — wait for it to finish"
                .to_string(),
        );
    }
    Ok(MutexGuard(handle))
}

enum Create {
    /// The name was taken; try the next one.
    Exists,
    Failed(String),
}

/// Create `dir` carrying a `High` mandatory label from the moment it exists.
///
/// Applying the label as a second step would publish the path first, and a
/// medium-integrity process watching the temp folder could plant a file — or
/// take a writable handle, which relabelling does not revoke — in between.
/// `CreateDirectoryW` takes the security descriptor up front, so there is no
/// such moment.
///
/// Unelevated the label is skipped: raising one above your own integrity level
/// needs `SeRelabelPrivilege`, and unelevated there is nothing to escalate to
/// because whatever is staged runs with the privileges an attacker at that
/// level already has.
fn create_labelled(dir: &Path, elevated: bool) -> Result<(), Create> {
    create_with_label(dir, elevated.then_some(HIGH_LABEL))
}

/// One mandatory label: no-write-up (NW) at the High integrity level (HI).
/// `OICI` hands the label down to everything created inside. Without it only
/// the folder is protected: a file made in it gets no label, Windows treats
/// that as Medium, and an ordinary program could rewrite the staged tool's
/// `.config` before the tool starts as administrator.
const HIGH_LABEL: &str = "S:(ML;OICI;NW;;;HI)";

fn create_with_label(dir: &Path, label: Option<&str>) -> Result<(), Create> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::CreateDirectoryW;

    let path: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let Some(label) = label else {
        // SAFETY: NUL-terminated path alive across the call; no attributes.
        let made = unsafe { CreateDirectoryW(PCWSTR(path.as_ptr()), None) };
        return finish(made, dir);
    };

    let sddl: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sddl` is NUL-terminated and alive across the call; `descriptor`
    // is a valid out-parameter the callee allocates.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .map_err(|e| Create::Failed(format!("could not build the integrity label: {e}")))?;
    }

    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: both the path and the descriptor outlive the call, and
    // `attributes` describes the descriptor built above.
    let made = unsafe { CreateDirectoryW(PCWSTR(path.as_ptr()), Some(&attributes)) };
    // SAFETY: allocated by the conversion above, not used after this point.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
    }
    finish(made, dir)
}

/// Classify a `CreateDirectoryW` result, keeping "the name is taken" separate
/// from a real failure so the caller can try the next name.
fn finish(made: windows::core::Result<()>, dir: &Path) -> Result<(), Create> {
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    match made {
        Ok(()) => Ok(()),
        Err(e) => {
            // SAFETY: reading the calling thread's last-error value.
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                Err(Create::Exists)
            } else {
                Err(Create::Failed(format!(
                    "a folder protected from other programs could not be created at {} ({e}), \
                     so this step was not run",
                    dir.display()
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same label one level down, which needs no admin rights: files made
    /// inside inherit it, and a program at that level can still write, replace,
    /// run and delete them. That is what the elevated app does at High.
    #[test]
    fn a_label_reaches_the_files_inside_and_keeps_them_usable() {
        let dir = temp_root("label-inherit").join("staging");
        let medium = HIGH_LABEL.replace("HI", "ME");
        assert!(create_with_label(&dir, Some(&medium)).is_ok());
        assert_eq!(
            labelled(&std::fs::File::open(&dir).unwrap_or_else(|_| {
                use std::os::windows::fs::OpenOptionsExt;
                std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
                    .open(&dir)
                    .unwrap()
            })),
            Some(true)
        );

        let file = dir.join("tool.exe.config");
        std::fs::write(&file, b"first").unwrap();
        assert_eq!(labelled(&std::fs::File::open(&file).unwrap()), Some(true));
        std::fs::write(&file, b"second").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"second");

        // A program copied in still runs from there.
        let system = std::env::var_os("SystemRoot").unwrap();
        let tool = dir.join("where.exe");
        std::fs::copy(Path::new(&system).join("System32").join("where.exe"), &tool).unwrap();
        let ran = std::process::Command::new(&tool)
            .arg("/?")
            .output()
            .unwrap();
        assert!(ran.status.success());

        // A folder made inside inherits it too, and it all deletes cleanly.
        let inner = dir.join("extracted");
        std::fs::create_dir(&inner).unwrap();
        std::fs::write(inner.join("a.txt"), b"x").unwrap();
        assert_eq!(
            labelled(&std::fs::File::open(inner.join("a.txt")).unwrap()),
            Some(true)
        );
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    /// Run as administrator. A file made inside the folder must carry the
    /// folder's protection, or an ordinary program could rewrite it.
    #[test]
    #[ignore = "needs an elevated run"]
    fn files_inside_inherit_the_protection() {
        assert!(bdo_launch::is_elevated(), "run this one as administrator");
        let dir = create("bdo-optimizer-label-test").unwrap();
        let file = dir.path().join("tool.exe.config");
        std::fs::write(&file, b"first").unwrap();
        assert_eq!(labelled(&std::fs::File::open(&file).unwrap()), Some(true));
        // The elevated app itself can still rewrite and remove it.
        std::fs::write(&file, b"second").unwrap();
        std::fs::remove_file(&file).unwrap();
        let path = dir.path().to_path_buf();
        drop(dir);
        let _ = std::fs::remove_dir_all(path);
    }

    /// A junction needs no privilege to create, which is exactly why it is the
    /// threat here. Returns false where the harness cannot make one, so a
    /// restricted environment skips rather than fails.
    fn junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    /// Remove a junction without following it into the target.
    fn drop_junction(link: &Path) {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "rmdir"])
            .arg(link)
            .output();
    }

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bdo-privdir-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn each_call_owns_a_distinct_directory() {
        let a = create("bdo-privdir-test").expect("a");
        let b = create("bdo-privdir-test").expect("b");
        assert_ne!(a.path(), b.path());
        assert!(a.is_dir() && b.is_dir());
        // Exclusive creation: the same path must not be creatable again.
        assert!(std::fs::create_dir(&a).is_err());
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    /// The returned path must be the resolved one, never the caller's spelling
    /// of it — that is what stops a later step re-walking a name that can be
    /// redirected between now and then.
    #[test]
    fn the_staged_path_comes_back_resolved() {
        let root = temp_root("canon");
        let inner = root.join("inner");
        std::fs::create_dir_all(&inner).unwrap();

        // A redundant traversal is the cheap, privilege-free stand-in for any
        // pathname that does not name its own target directly.
        let noisy = inner.join("..").join("inner");
        let staged = create_in(&noisy, "bdo-privdir-test").expect("staged");
        assert_eq!(staged.path(), plain(&staged.canonicalize().unwrap()));
        assert!(staged.starts_with(plain(&inner.canonicalize().unwrap())));

        drop(staged);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The finding: `TMP` points at a junction, the elevated app stages through
    /// it, and the attacker swings the junction somewhere else. Everything
    /// afterwards must still land where it was created.
    #[test]
    fn a_junction_on_the_root_cannot_redirect_the_staged_directory() {
        let root = temp_root("junction");
        let real = root.join("real");
        let decoy = root.join("decoy");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::create_dir_all(&decoy).unwrap();
        let link = root.join("link");
        if !junction(&link, &real) {
            let _ = std::fs::remove_dir_all(&root);
            return; // junctions unavailable here; nothing to assert
        }

        let staged = create_in(&link, "bdo-privdir-test").expect("staged");
        // Resolved at creation time, so the link is not part of the name the
        // consumers will re-walk.
        assert!(
            staged.starts_with(plain(&real.canonicalize().unwrap())),
            "staged at {} — the junction is still on the path",
            staged.path().display()
        );

        // Swing the junction at the attacker's directory, exactly as the
        // exploit does once it has read the leaf name.
        drop_junction(&link);
        assert!(junction(&link, &decoy), "could not re-point the junction");

        let planted = staged.join("payload.txt");
        std::fs::write(&planted, "x").unwrap();
        assert!(
            real.join(staged.file_name().unwrap())
                .join("payload.txt")
                .is_file(),
            "the write followed the re-pointed junction"
        );
        assert!(
            std::fs::read_dir(&decoy).unwrap().next().is_none(),
            "the attacker's directory received the staged file"
        );

        drop(staged);
        drop_junction(&link);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The pin is the half that resolution cannot do: a directory that is real
    /// today can be renamed away and a junction dropped in its place tomorrow.
    /// Holding the staging directory open must stop that for the whole
    /// lifetime, and must stop it for *ancestors*, not just the leaf.
    #[test]
    fn an_ancestor_cannot_be_moved_while_the_directory_is_staged() {
        let root = temp_root("pin");
        let inner = root.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let moved = root.join("moved");

        let staged = create_in(&inner, "bdo-privdir-test").expect("staged");
        assert!(
            std::fs::rename(&inner, &moved).is_err(),
            "an ancestor was renamed out from under a live staging directory"
        );

        // And the pin is released with the value, so nothing is left wedged.
        drop(staged);
        assert!(std::fs::rename(&inner, &moved).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The pin must not deny delete sharing. Every caller cleans up with
    /// `remove_dir_all` while still holding the directory, and a share mode
    /// that blocked it would leave a staged copy of PresentMon, the update or
    /// the NVIDIA inspector behind after every single run.
    #[test]
    fn cleanup_still_works_while_the_directory_is_pinned() {
        let staged = create("bdo-privdir-test").expect("staged");
        let path = staged.path().to_path_buf();
        std::fs::write(path.join("staged.txt"), "x").unwrap();
        std::fs::remove_dir_all(&staged).expect("a pinned directory must still be removable");
        drop(staged);
        assert!(!path.exists());
    }
}
