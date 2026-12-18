//! Windows implementation — the real one. BDO runs only on Windows.
//!
//! See the crate-level docs for the anti-cheat-safety rationale. In short:
//! affinity is applied to `BlackDesertLauncher.exe` (which the game inherits),
//! and verification opens the game read-only.

use crate::common::{
    build_cmd_arguments, build_launch_command_line, mask_to_hex, shortcut_description,
    ElevationConsent, LaunchMethod, ProcessAffinity, ShortcutOptions, DEFAULT_SHORTCUT_NAME,
    LAUNCHER_EXE,
};
use crate::error::LaunchError;
use std::ffi::c_void;
use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows::core::{Interface, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_ELEVATION_REQUIRED, HANDLE, WAIT_EVENT, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows::Win32::Security::{
    GetAce, GetKernelObjectSecurity, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    GetSidIdentifierAuthority, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
    IsValidSid, TokenElevation, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION,
    INHERIT_ONLY_ACE, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_ELEVATION,
    TOKEN_QUERY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, GetExitCodeProcess, GetProcessAffinityMask, OpenProcess,
    OpenProcessToken, ResumeThread, SetProcessAffinityMask, TerminateProcess, WaitForSingleObject,
    CREATE_SUSPENDED, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::{
    IShellLinkDataList, IShellLinkW, ShellExecuteExW, ShellLink, SEE_MASK_NOCLOSEPROCESS,
    SHELLEXECUTEINFOW, SLDF_RUNAS_USER,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// `RPC_E_CHANGED_MODE` (0x80010106) — returned by `CoInitializeEx` when COM is
/// already initialized on this thread with a different apartment model. Not a
/// real failure for our purposes.
const RPC_E_CHANGED_MODE: i32 = -2_147_417_850;
const ELEVATED_SHELL_TIMEOUT_MS: u32 = 30_000;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn system_cmd() -> Result<PathBuf, LaunchError> {
    let mut buffer = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(LaunchError::Os("GetSystemDirectoryW failed".to_string()));
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..len])).join("cmd.exe"))
}

fn pin_launcher(path: &Path) -> Result<std::fs::File, LaunchError> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x0000_0001;

    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|e| {
            LaunchError::Os(format!(
                "could not lock {} against modification before elevation: {e}",
                path.display()
            ))
        })
}

/// Launch `BlackDesertLauncher.exe` with `mask` applied so the game inherits it.
///
/// # Two paths, and why
///
/// `BlackDesertLauncher.exe` ships an embedded manifest marked
/// `requireAdministrator`, so Windows will only start it elevated. `CreateProcess`
/// **cannot** perform UAC elevation — from a non-elevated caller it fails with
/// `ERROR_ELEVATION_REQUIRED` (740) and the game never opens (the user's
/// "nothing happens"). We therefore choose the path by our own elevation state:
///
/// - **Elevated caller** → the superior direct path: `CreateProcessW` with
///   `CREATE_SUSPENDED`, `SetProcessAffinityMask` on the *launcher's* handle,
///   then `ResumeThread`. The mask is in effect before the launcher runs a single
///   instruction. Returns [`LaunchMethod::Direct`] with the launcher PID. If this
///   path still somehow reports `ERROR_ELEVATION_REQUIRED`, we fall back
///   (handled reactively as well as proactively).
/// - **Non-elevated caller** → `ShellExecuteExW` with verb `runas` on `cmd.exe`,
///   running
///   `/d /c cd /d "<launcher dir>" && start "" /affinity <mask> "BlackDesertLauncher.exe"`
///   (+ `-steam`). The command `cd`s into the launcher folder itself — Windows
///   does not carry the requested working directory across the UAC elevation
///   boundary, so the elevated shell starts in `system32` and a relative
///   launcher name would not resolve. This raises **one** UAC prompt; the
///   elevated shell's `start /affinity` applies the mask and the game inherits
///   it — the same technique the community guide's `.bat` shortcut uses. Returns
///   [`LaunchMethod::ElevatedShell`] (no launcher PID is available here). If the
///   user dismisses the UAC prompt, this returns [`LaunchError::Cancelled`].
///
/// Both paths elevate `launcher_path`, so both are gated on
/// [`require_trusted_launcher`] first: the direct branch runs it under this
/// process's administrator token with no prompt at all, and the `runas` branch
/// raises a prompt that names Microsoft's `cmd.exe` rather than the binary that
/// ends up running. Neither is a consent the user could give on the strength of
/// what they were shown, so the check has to happen here.
///
/// Either way we never open a write handle to the running game — the mask
/// propagates purely by parent→child inheritance, the only anti-cheat-safe path.
pub fn launch_with_affinity(
    launcher_path: &Path,
    mask: u64,
    steam: bool,
    consent: ElevationConsent,
) -> Result<LaunchMethod, LaunchError> {
    if mask == 0 {
        return Err(LaunchError::InvalidMask("0".to_string()));
    }
    if !launcher_path.exists() {
        return Err(LaunchError::PathNotFound(launcher_path.to_path_buf()));
    }
    // The elevated shell reopens this path after the UAC prompt. Denying write,
    // rename and delete until cmd exits prevents a same-user swap in that gap.
    // Taken before the trust check so the check reads the same bytes that will
    // run, not a file that could be swapped between the two.
    let _pinned_launcher = pin_launcher(launcher_path)?;
    require_trusted_launcher(launcher_path, consent)?;
    let workdir = launcher_path
        .parent()
        .ok_or_else(|| LaunchError::NoParentDir(launcher_path.to_path_buf()))?;

    // Proactive: only attempt the direct CreateProcess path when we are already
    // elevated (otherwise it is guaranteed to fail with ERROR_ELEVATION_REQUIRED).
    if is_elevated() {
        match launch_direct(launcher_path, workdir, mask, steam)? {
            DirectOutcome::Launched(pid) => return Ok(LaunchMethod::Direct { pid }),
            // Reactive: the manifest still demanded elevation despite our token
            // check — fall through to the elevated-shell path.
            DirectOutcome::NeedsElevation => {}
        }
    }

    launch_via_elevated_shell(launcher_path, workdir, mask, steam)
}

/// Result of the direct `CreateProcessW` path.
enum DirectOutcome {
    /// The launcher started; carries its PID.
    Launched(u32),
    /// `CreateProcessW` returned `ERROR_ELEVATION_REQUIRED`; the caller should
    /// fall back to the elevated-shell path.
    NeedsElevation,
}

/// Direct launch: `CreateProcessW` + `CREATE_SUSPENDED` +
/// `SetProcessAffinityMask` on the launcher handle + `ResumeThread`. Applies the
/// mask before the first instruction. Only valid when already elevated.
fn launch_direct(
    launcher_path: &Path,
    workdir: &Path,
    mask: u64,
    steam: bool,
) -> Result<DirectOutcome, LaunchError> {
    let cmdline = build_launch_command_line(&launcher_path.to_string_lossy(), steam);
    let mut cmdline_w = to_wide(&cmdline);
    let workdir_w = to_wide(&workdir.to_string_lossy());

    let si = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();

    unsafe {
        if let Err(e) = CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmdline_w.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_SUSPENDED,
            None,
            PCWSTR(workdir_w.as_ptr()),
            &si,
            &mut pi,
        ) {
            if e.code() == HRESULT::from_win32(ERROR_ELEVATION_REQUIRED.0) {
                return Ok(DirectOutcome::NeedsElevation);
            }
            return Err(LaunchError::Os(format!("CreateProcessW failed: {e}")));
        }

        // Apply affinity to the launcher; the game will inherit it.
        let set_res = SetProcessAffinityMask(pi.hProcess, mask as usize);
        if let Err(e) = set_res {
            // Kill it rather than resume it. Resuming would start Black Desert
            // with *no* affinity applied while the UI reports the launch as
            // failed — the user then plays a whole session unoptimized,
            // believing nothing started. The process is still suspended and has
            // executed no instruction, so terminating is clean.
            let _ = TerminateProcess(pi.hProcess, 1);
            let _ = WaitForSingleObject(pi.hProcess, 5_000);
            let _ = CloseHandle(pi.hThread);
            let _ = CloseHandle(pi.hProcess);
            return Err(LaunchError::Os(format!(
                "SetProcessAffinityMask failed: {e} — the launcher was stopped rather than \
                 started without the mask"
            )));
        }

        // ResumeThread returns the previous suspend count, or u32::MAX on error.
        // Same reasoning as the affinity failure above: closing the handles and
        // returning would strand a launcher that is suspended forever, holding
        // the game's single-instance state and blocking every later attempt.
        if ResumeThread(pi.hThread) == u32::MAX {
            let _ = TerminateProcess(pi.hProcess, 1);
            let _ = WaitForSingleObject(pi.hProcess, 5_000);
            let _ = CloseHandle(pi.hThread);
            let _ = CloseHandle(pi.hProcess);
            return Err(LaunchError::Os(
                "ResumeThread failed — the suspended launcher was stopped".to_string(),
            ));
        }

        let _ = CloseHandle(pi.hThread);
        let _ = CloseHandle(pi.hProcess);
    }

    // Keep the STARTUPINFOW `si` alive across the unsafe block.
    let _ = &si;
    Ok(DirectOutcome::Launched(pi.dwProcessId))
}

/// Build the `cmd.exe` parameter string for the elevated-shell launch path.
///
/// Pure so it can be unit-tested. Delegates to [`build_cmd_arguments`] with the
/// mask rendered as lowercase hex, yielding e.g.
/// `/d /c cd /d "<launcher dir>" && start "" /affinity 555 "BlackDesertLauncher.exe"`
/// (+ ` -steam`). The `cd /d` prefix is essential here: this path runs the
/// command through `ShellExecuteExW`/`runas`, and the elevated `cmd.exe` starts
/// in `system32` — a bare launcher file name would not resolve.
fn elevated_shell_params(
    mask: u64,
    steam: bool,
    launcher_dir: &str,
    launcher_filename: &str,
) -> Result<String, LaunchError> {
    build_cmd_arguments(&mask_to_hex(mask), steam, launcher_dir, launcher_filename)
}

fn elevated_shell_completion(wait: WAIT_EVENT, exit_code: u32) -> Result<(), LaunchError> {
    if wait == WAIT_TIMEOUT {
        return Err(LaunchError::Os(
            "elevated launch command did not finish within 30 seconds".to_string(),
        ));
    }
    if wait != WAIT_OBJECT_0 {
        return Err(LaunchError::Os(format!(
            "waiting for elevated launch command failed with status {:#x}",
            wait.0
        )));
    }
    if exit_code != 0 {
        return Err(LaunchError::Os(format!(
            "elevated launch command exited with status {exit_code}"
        )));
    }
    Ok(())
}

/// Elevated-shell fallback: `ShellExecuteExW` verb `runas` on `cmd.exe` running
/// `cd /d "<launcher dir>" && start /affinity <mask> "<launcher>"`. Triggers one
/// UAC prompt.
///
/// The command `cd`s into the launcher's own folder first because Windows does
/// not honor `lpDirectory` across the elevation boundary — the elevated shell
/// otherwise starts in `system32` and cannot find the launcher. The `cmd` window
/// is hidden (`SW_HIDE`) since it exits immediately after `start`. A cancelled
/// UAC prompt surfaces as [`LaunchError::Cancelled`].
fn launch_via_elevated_shell(
    launcher_path: &Path,
    workdir: &Path,
    mask: u64,
    steam: bool,
) -> Result<LaunchMethod, LaunchError> {
    let filename = launcher_path
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or(LAUNCHER_EXE);
    let params = elevated_shell_params(mask, steam, &workdir.to_string_lossy(), filename)?;
    let comspec = system_cmd()?;

    let verb_w = to_wide("runas");
    let file_w = to_wide(&comspec.to_string_lossy());
    let params_w = to_wide(&params);
    let dir_w = to_wide(&workdir.to_string_lossy());

    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb_w.as_ptr()),
        lpFile: PCWSTR(file_w.as_ptr()),
        lpParameters: PCWSTR(params_w.as_ptr()),
        lpDirectory: PCWSTR(dir_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    unsafe {
        match ShellExecuteExW(&mut info) {
            Ok(()) => {
                if info.hProcess.is_invalid() {
                    return Err(LaunchError::Os(
                        "ShellExecuteExW returned no process handle".to_string(),
                    ));
                }
                let wait = WaitForSingleObject(info.hProcess, ELEVATED_SHELL_TIMEOUT_MS);
                let completion = if wait == WAIT_OBJECT_0 {
                    let mut exit_code = 0;
                    GetExitCodeProcess(info.hProcess, &mut exit_code)
                        .map_err(|e| {
                            LaunchError::Os(format!(
                                "GetExitCodeProcess for elevated launch failed: {e}"
                            ))
                        })
                        .and_then(|()| elevated_shell_completion(wait, exit_code))
                } else {
                    // Do not leave a hidden elevated shell running after the UI
                    // reports that launch failed or timed out.
                    let _ = TerminateProcess(info.hProcess, 1);
                    let _ = WaitForSingleObject(info.hProcess, 5_000);
                    elevated_shell_completion(wait, 0)
                };
                let _ = CloseHandle(info.hProcess);
                completion?;
                Ok(LaunchMethod::ElevatedShell)
            }
            Err(e) => {
                if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                    Err(LaunchError::Cancelled)
                } else {
                    Err(LaunchError::Os(format!(
                        "ShellExecuteExW(runas) failed: {e}"
                    )))
                }
            }
        }
    }
}

/// Whether the current process is running elevated (administrator).
///
/// Opens the process token (`OpenProcessToken` + `TOKEN_QUERY`) and reads
/// `TokenElevation`. Any failure is treated as "not elevated" so callers fall
/// back to a UAC path rather than attempting an operation that would fail.
///
/// Exposed so the GUI can check elevation once at startup and warn the user that
/// benchmarking (PresentMon's ETW trace session) requires administrator rights
/// before they attempt a capture. Windows-only.
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

// ---------------------------------------------------------------------------
// Launcher trust
// ---------------------------------------------------------------------------
//
// Every path that ends in an elevation starts with an *auto-detected*
// directory: hardcoded Program Files guesses, Steam library roots read out of a
// text file the user can edit, uninstall-registry entries. The only filter on
// them is that a file with the launcher's name is present, which proves nothing
// about who put it there. This section answers the question that does matter
// before either elevating surface acts: can anything short of an administrator
// put a *different* binary at this exact path?
//
// The answer is not a signature check. It deliberately reads permissions
// instead: a folder no non-administrator can write is one where a replacement
// already needs the rights the elevation would grant, so elevating what is
// there adds nothing. That is a weaker guarantee than a publisher check and it
// is stated as such — but it needs no certificate, no network, and no trust
// root this app would have to ship.

/// The access-mask bits that let a principal put a different binary at a path:
/// add or overwrite a file in the folder (`FILE_ADD_FILE`,
/// `FILE_ADD_SUBDIRECTORY` — the same two bits mean write/append on the file
/// itself), remove what is there (`FILE_DELETE_CHILD`, `DELETE`), or rewrite
/// the security descriptor and grant itself the rest (`WRITE_DAC`,
/// `WRITE_OWNER`), plus the two generic forms that subsume them.
///
/// Spelled out as a bare `u32` because that is what an ACE mask is; the
/// `windows` crate's equivalents are typed newtypes spread across three
/// modules, and mixing them here would obscure the one set that matters.
const REPLACE_RIGHTS: u32 = 0x0000_0002      // FILE_WRITE_DATA / FILE_ADD_FILE
    | 0x0000_0004                            // FILE_APPEND_DATA / FILE_ADD_SUBDIRECTORY
    | 0x0000_0040                            // FILE_DELETE_CHILD
    | 0x0001_0000                            // DELETE
    | 0x0004_0000                            // WRITE_DAC
    | 0x0008_0000                            // WRITE_OWNER
    | 0x1000_0000                            // GENERIC_ALL
    | 0x4000_0000; // GENERIC_WRITE

/// ACE types from `winnt.h`. Only these four can appear in the DACL of a file
/// or folder: the `…_OBJECT_ACE` variants exist for directory-service objects
/// and carry their SID at a different offset, and audit/label ACEs live in the
/// SACL. Anything else is refused rather than guessed at — see
/// [`non_admin_writers`].
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_DENIED_ACE_TYPE: u8 = 1;
const ACCESS_ALLOWED_CALLBACK_ACE_TYPE: u8 = 9;
const ACCESS_DENIED_CALLBACK_ACE_TYPE: u8 = 10;

/// What a launcher's own permissions say about who can replace it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherTrust {
    /// Neither the launcher nor its folder can be written by a principal that
    /// is not already an administrator. Elevating what is there hands over no
    /// rights an attacker would not have needed to put it there.
    AdminOnly,
    /// Something that is not an administrator can create, overwrite or delete
    /// the launcher. Carries a description of each such principal, in the order
    /// found, for the warning the user is shown.
    UserWritable { principals: Vec<String> },
    /// The check could not be completed — the handle would not open, the
    /// descriptor would not read, an ACE shape we do not parse. Treated exactly
    /// like [`UserWritable`](LauncherTrust::UserWritable) everywhere: nothing
    /// can vouch for a folder whose protection it failed to read.
    Unknown(String),
}

impl LauncherTrust {
    /// Why this launcher must not be elevated without the user confirming it,
    /// or `None` when it needs no confirmation.
    pub fn refusal_reason(&self) -> Option<String> {
        match self {
            LauncherTrust::AdminOnly => None,
            LauncherTrust::UserWritable { principals } => Some(format!(
                "it can be replaced without administrator rights by {}",
                principals.join(", ")
            )),
            LauncherTrust::Unknown(why) => Some(format!(
                "its permissions could not be read, so nothing here can vouch for it ({why})"
            )),
        }
    }
}

/// Can anything short of an administrator put a different binary at
/// `launcher_path`?
///
/// Both the containing folder and the launcher file are inspected. The folder
/// because create-and-delete rights there are enough to swap the file
/// wholesale; the file because an explicit ACE on it grants a rewrite in place
/// even when the folder is locked down.
///
/// Each descriptor is read from an **open handle** (`GetKernelObjectSecurity`),
/// never from the path text. A path is re-resolved by every call that takes
/// one, so a by-name check and the later by-name launch can land on two
/// different objects — and it is the second one that gets elevated. A handle
/// names one kernel object for as long as it is held.
///
/// Read-only and non-panicking; every failure becomes
/// [`LauncherTrust::Unknown`].
pub fn launcher_trust(launcher_path: &Path) -> LauncherTrust {
    let Some(dir) = launcher_path.parent() else {
        return LauncherTrust::Unknown(format!(
            "{} has no containing folder",
            launcher_path.display()
        ));
    };
    let mut principals: Vec<String> = Vec::new();
    for (path, is_dir) in [(dir, true), (launcher_path, false)] {
        match non_admin_writers(path, is_dir) {
            Ok(found) => {
                for who in found {
                    if !principals.contains(&who) {
                        principals.push(who);
                    }
                }
            }
            Err(why) => return LauncherTrust::Unknown(why),
        }
    }
    if principals.is_empty() {
        LauncherTrust::AdminOnly
    } else {
        LauncherTrust::UserWritable { principals }
    }
}

/// Gate in front of every elevation: refuse `launcher_path` unless its
/// permissions clear [`launcher_trust`], or the user has already been shown
/// this exact path and said to go ahead.
///
/// A given consent skips the check rather than overriding its verdict — the
/// GUI has already run it, shown the path and the reason, and taken a
/// deliberate click. Re-reading two ACLs to reach the same answer would only
/// add a window in which the answer could change between the click and here.
fn require_trusted_launcher(
    launcher_path: &Path,
    consent: ElevationConsent,
) -> Result<(), LaunchError> {
    if consent == ElevationConsent::Given {
        return Ok(());
    }
    match launcher_trust(launcher_path).refusal_reason() {
        None => Ok(()),
        Some(reason) => Err(LaunchError::UntrustedLauncher {
            path: launcher_path.to_path_buf(),
            reason,
        }),
    }
}

/// Every principal in one object's DACL that is not an administrator and holds
/// a [`REPLACE_RIGHTS`] bit, plus the object's owner when that owner is not an
/// administrator either.
///
/// The owner counts because ownership carries `WRITE_DAC` implicitly, whatever
/// the DACL says: an owner who is not in the DACL at all can still rewrite it
/// and grant itself the rest.
///
/// Deny ACEs are skipped rather than evaluated. Evaluating them properly means
/// reproducing the kernel's ordered walk per principal, and getting that subtly
/// wrong in the permissive direction is the failure that matters here — so a
/// grant that a later deny would cancel is reported as a grant. The cost is a
/// warning the user can wave through; the alternative cost is a silent pass.
fn non_admin_writers(path: &Path, directory: bool) -> Result<Vec<String>, String> {
    let file = open_for_security(path, directory)?;
    let handle = HANDLE(file.as_raw_handle().cast());
    unsafe {
        let mut descriptor = read_security_descriptor(handle, path)?;
        let psd = PSECURITY_DESCRIPTOR(descriptor.as_mut_ptr().cast());
        let mut writers: Vec<String> = Vec::new();

        let mut owner = PSID::default();
        let mut defaulted = windows::core::BOOL::default();
        if GetSecurityDescriptorOwner(psd, &mut owner, &mut defaulted).is_err() {
            return Err(format!("could not read the owner of {}", path.display()));
        }
        if !sid_is_administrative(owner) {
            writers.push(format!("{} (which owns it)", describe_sid(owner)));
        }

        let mut present = windows::core::BOOL::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        if GetSecurityDescriptorDacl(psd, &mut present, &mut dacl, &mut defaulted).is_err() {
            return Err(format!(
                "could not read the permissions of {}",
                path.display()
            ));
        }
        // A missing DACL is not an empty one: the kernel grants everyone full
        // access to an object that has none.
        if !present.as_bool() || dacl.is_null() {
            writers.push("everyone (it carries no permissions at all)".to_string());
            return Ok(writers);
        }

        for index in 0..u32::from((*dacl).AceCount) {
            let mut ace: *mut c_void = std::ptr::null_mut();
            if GetAce(dacl, index, &mut ace).is_err() || ace.is_null() {
                return Err(format!(
                    "permission entry {index} of {} could not be read",
                    path.display()
                ));
            }
            let header = ace.cast::<ACE_HEADER>();
            // Inherit-only entries describe what new children get, not this
            // object. Every folder under Program Files carries a CREATOR OWNER
            // full-control entry of exactly this kind, and counting it would
            // flag every legitimate install.
            if u32::from((*header).AceFlags) & INHERIT_ONLY_ACE.0 != 0 {
                continue;
            }
            match (*header).AceType {
                ACCESS_ALLOWED_ACE_TYPE | ACCESS_ALLOWED_CALLBACK_ACE_TYPE => {
                    let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
                    if (*allowed).Mask & REPLACE_RIGHTS == 0 {
                        continue;
                    }
                    let sid = PSID(std::ptr::addr_of!((*allowed).SidStart).cast_mut().cast());
                    if sid_is_administrative(sid) {
                        continue;
                    }
                    let who = describe_sid(sid);
                    if !writers.contains(&who) {
                        writers.push(who);
                    }
                }
                ACCESS_DENIED_ACE_TYPE | ACCESS_DENIED_CALLBACK_ACE_TYPE => {}
                other => {
                    return Err(format!(
                        "{} carries a permission entry of an unrecognized kind ({other})",
                        path.display()
                    ))
                }
            }
        }
        Ok(writers)
    }
}

/// Open `path` for `READ_CONTROL` only — enough to read its security
/// descriptor, and nothing that could disturb whatever else holds it open.
///
/// `FILE_FLAG_BACKUP_SEMANTICS` is what makes a *directory* openable at all;
/// the full share mode is what keeps this from colliding with the launcher pin
/// [`launch_with_affinity`] already holds.
fn open_for_security(path: &Path, directory: bool) -> Result<std::fs::File, String> {
    use std::os::windows::fs::OpenOptionsExt;
    const READ_CONTROL: u32 = 0x0002_0000;
    const FILE_SHARE_ALL: u32 = 0x0000_0007; // read | write | delete
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

    let mut options = std::fs::OpenOptions::new();
    options.access_mode(READ_CONTROL).share_mode(FILE_SHARE_ALL);
    if directory {
        options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    options
        .open(path)
        .map_err(|e| format!("{} could not be opened to check it: {e}", path.display()))
}

/// Read the owner and DACL of an already-open kernel object.
///
/// Returns the descriptor in a `u64`-element buffer: a `SECURITY_DESCRIPTOR` is
/// a structure of pointers and `DWORD`s and the API reads it back as one, so it
/// has to be aligned like one — a `Vec<u8>` promises only byte alignment.
unsafe fn read_security_descriptor(handle: HANDLE, path: &Path) -> Result<Vec<u64>, String> {
    const INFO: u32 = OWNER_SECURITY_INFORMATION.0 | DACL_SECURITY_INFORMATION.0;

    let mut needed = 0u32;
    // Sizing call: this is expected to fail with ERROR_INSUFFICIENT_BUFFER and
    // report the byte count through `needed`.
    let _ = GetKernelObjectSecurity(handle, INFO, None, 0, &mut needed);
    if needed == 0 {
        return Err(format!(
            "the permissions of {} reported no size",
            path.display()
        ));
    }
    let mut buffer = vec![0u64; needed.div_ceil(8) as usize];
    let length = needed;
    GetKernelObjectSecurity(
        handle,
        INFO,
        Some(PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast())),
        length,
        &mut needed,
    )
    .map_err(|e| {
        format!(
            "the permissions of {} could not be read: {e}",
            path.display()
        )
    })?;
    Ok(buffer)
}

/// The `(identifier authority, sub-authorities)` pair a SID is made of, or
/// `None` when the pointer does not describe a valid one.
unsafe fn sid_parts(sid: PSID) -> Option<([u8; 6], Vec<u32>)> {
    if sid.0.is_null() || !IsValidSid(sid).as_bool() {
        return None;
    }
    let authority = (*GetSidIdentifierAuthority(sid)).Value;
    let count = *GetSidSubAuthorityCount(sid);
    let subs = (0..u32::from(count))
        .map(|i| *GetSidSubAuthority(sid, i))
        .collect();
    Some((authority, subs))
}

/// Does this SID name a principal that already holds administrator-equivalent
/// power, so that its write access to the launcher tells us nothing new?
///
/// An unreadable SID is *not* administrative — the failure has to land on the
/// side that warns.
unsafe fn sid_is_administrative(sid: PSID) -> bool {
    match sid_parts(sid) {
        Some((authority, subs)) => sid_parts_are_administrative(&authority, &subs),
        None => false,
    }
}

/// The decision behind [`sid_is_administrative`], over the parts of a SID so it
/// can be tested without one.
fn sid_parts_are_administrative(authority: &[u8; 6], subs: &[u32]) -> bool {
    // Everything below is under the NT authority, S-1-5-…
    if authority != &[0, 0, 0, 0, 0, 5] {
        return false;
    }
    matches!(
        subs,
        // S-1-5-18 — NT AUTHORITY\SYSTEM.
        [18]
        // S-1-5-32-544 — BUILTIN\Administrators.
        | [32, 544]
        // S-1-5-80-956008885-… — NT SERVICE\TrustedInstaller, which holds full
        // control of everything under Program Files and would otherwise flag
        // every install there. It is the servicing stack's own identity, issued
        // by the SCM to a SYSTEM-level service, so no same-user process can act
        // as it. Matched exactly rather than as "any S-1-5-80-… service": other
        // service identities are not all administrative.
        | [80, 956_008_885, 3_418_522_649, 1_831_038_044, 1_853_292_631, 2_271_478_464]
    )
}

/// A human description of a SID for the warning the user reads.
///
/// Resolved from the SID's own numbers, never through `LookupAccountSid`: that
/// call can reach out to a domain controller, and this runs on the UI thread of
/// a screen that repaints every frame. The well-known values below cover every
/// principal that realistically appears on a game folder; anything else falls
/// back to its textual SID, which is at least unambiguous.
unsafe fn describe_sid(sid: PSID) -> String {
    match sid_parts(sid) {
        Some((authority, subs)) => describe_sid_parts(&authority, &subs),
        None => "an account this app could not read".to_string(),
    }
}

/// The text behind [`describe_sid`], over the parts of a SID so it can be
/// tested without one.
fn describe_sid_parts(authority: &[u8; 6], subs: &[u32]) -> String {
    let known = match (authority, subs) {
        ([0, 0, 0, 0, 0, 1], [0]) => Some("Everyone"),
        ([0, 0, 0, 0, 0, 5], [4]) => Some("everyone logged on locally"),
        ([0, 0, 0, 0, 0, 5], [11]) => Some("every authenticated user"),
        ([0, 0, 0, 0, 0, 5], [113]) => Some("every local account"),
        ([0, 0, 0, 0, 0, 5], [32, 545]) => Some("Users (any account on this PC)"),
        ([0, 0, 0, 0, 0, 5], [32, 546]) => Some("Guests"),
        ([0, 0, 0, 0, 0, 5], [32, 547]) => Some("Power Users"),
        ([0, 0, 0, 0, 0, 5], [21, ..]) => Some("a user account on this PC"),
        ([0, 0, 0, 0, 0, 15], ..) => Some("an app package"),
        _ => None,
    };
    known
        .map(str::to_string)
        .unwrap_or_else(|| format_sid(authority, subs))
}

/// Render a SID in the standard `S-1-5-32-545` text form.
///
/// The identifier authority is a 48-bit big-endian field; the convention is to
/// print it in decimal while it fits in 32 bits and in hex above that.
fn format_sid(authority: &[u8; 6], subs: &[u32]) -> String {
    let value = authority
        .iter()
        .fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
    let mut out = if value > u64::from(u32::MAX) {
        format!("S-1-{value:#014x}")
    } else {
        format!("S-1-{value}")
    };
    for sub in subs {
        out.push_str(&format!("-{sub}"));
    }
    out
}

/// Create an optimized `.lnk` desktop shortcut.
///
/// The shortcut runs
/// `cmd.exe /d /c cd /d "<launcher dir>" && start "" /affinity <mask> "<launcher>"`,
/// so `start` applies the affinity and the game inherits it. The link is flagged
/// **run-as-administrator** (elevation is needed for the affinity/priority
/// context the guide expects).
///
/// The command `cd`s into the launcher folder itself rather than relying on the
/// shortcut's working directory: because the link is run-as-admin, it crosses a
/// UAC elevation boundary, and Windows does not carry the shortcut's working
/// directory across that boundary — the elevated `cmd.exe` would start in
/// `system32` and fail to find a relative launcher name. The `WorkingDirectory`
/// is still set below (harmless, and correct for any non-elevated context), but
/// the command no longer depends on it.
///
/// # What the elevation does and does not add
///
/// The link runs `cmd.exe` elevated and `start`s the launcher, which therefore
/// inherits elevation without a second prompt — so an attacker who can replace
/// `BlackDesertLauncher.exe` in a user-writable install folder gets their
/// replacement run as administrator when the user clicks this shortcut.
///
/// That is worth stating plainly. The old argument here was that it grants
/// nothing, because `BlackDesertLauncher.exe` ships a `requireAdministrator`
/// manifest and Windows elevates it whichever way the user starts it — but that
/// only holds for the *genuine* launcher. A planted binary carries no such
/// manifest and would run at medium integrity on an ordinary double-click; this
/// link is what would raise it. So the link is written only for a launcher that
/// clears [`require_trusted_launcher`], or one the user has explicitly
/// confirmed through `opts.consent` after being shown the path.
///
/// Returns the path of the written `.lnk`. Defaults to
/// `<Desktop>/Black Desert Online (Optimized).lnk` when
/// `opts.destination` is `None`.
///
/// COM is initialized per call (`CoInitializeEx`, apartment-threaded) and
/// uninitialized before returning.
pub fn create_shortcut(opts: ShortcutOptions) -> Result<PathBuf, LaunchError> {
    // Parse *and* canonicalise: `parse_mask_hex` accepts "0x555" and "  555 ",
    // but `start /affinity` wants bare hex. Feeding it the raw text produced a
    // shortcut whose hidden cmd window died silently.
    let mask_hex = mask_to_hex(crate::common::parse_mask_hex(&opts.mask_hex)?);
    if !opts.launcher_path.exists() {
        return Err(LaunchError::PathNotFound(opts.launcher_path.clone()));
    }
    require_trusted_launcher(&opts.launcher_path, opts.consent)?;
    let workdir = opts
        .launcher_path
        .parent()
        .ok_or_else(|| LaunchError::NoParentDir(opts.launcher_path.clone()))?
        .to_path_buf();

    let filename = opts
        .launcher_path
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or(LAUNCHER_EXE)
        .to_string();

    let dest = match &opts.destination {
        Some(p) => p.clone(),
        None => default_desktop_path()?,
    };

    let comspec = system_cmd()?;
    let args = build_cmd_arguments(&mask_hex, opts.steam, &workdir.to_string_lossy(), &filename)?;
    let description = shortcut_description(&mask_hex);
    let icon = opts.launcher_path.to_string_lossy().to_string();

    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = hr.is_ok();
        if hr.is_err() && hr.0 != RPC_E_CHANGED_MODE {
            return Err(LaunchError::Os(format!("CoInitializeEx failed: {hr:?}")));
        }

        let result = write_lnk(
            &comspec.to_string_lossy(),
            &args,
            &workdir.to_string_lossy(),
            &description,
            &icon,
            &dest,
        );

        if need_uninit {
            CoUninitialize();
        }
        result?;
    }

    Ok(dest)
}

/// Inner COM work, kept in its own scope so the COM interface objects are
/// dropped before `CoUninitialize` runs in the caller.
///
/// # Run-as-admin approach
///
/// We use the **`IShellLinkDataList::SetFlags(SLDF_RUNAS_USER)`** COM approach:
/// cast the `IShellLinkW` to `IShellLinkDataList`, OR the `SLDF_RUNAS_USER` bit
/// into its flags before saving. This is the documented, non-fragile method and
/// avoids hand-patching byte 0x15 of the serialized `.lnk`.
unsafe fn write_lnk(
    target: &str,
    args: &str,
    workdir: &str,
    description: &str,
    icon: &str,
    dest: &Path,
) -> Result<(), LaunchError> {
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
        .map_err(|e| LaunchError::Os(format!("CoCreateInstance(ShellLink) failed: {e}")))?;

    let target_w = to_wide(target);
    let args_w = to_wide(args);
    let workdir_w = to_wide(workdir);
    let desc_w = to_wide(description);
    let icon_w = to_wide(icon);

    link.SetPath(PCWSTR(target_w.as_ptr()))
        .map_err(|e| LaunchError::Os(format!("SetPath failed: {e}")))?;
    link.SetArguments(PCWSTR(args_w.as_ptr()))
        .map_err(|e| LaunchError::Os(format!("SetArguments failed: {e}")))?;
    link.SetWorkingDirectory(PCWSTR(workdir_w.as_ptr()))
        .map_err(|e| LaunchError::Os(format!("SetWorkingDirectory failed: {e}")))?;
    link.SetDescription(PCWSTR(desc_w.as_ptr()))
        .map_err(|e| LaunchError::Os(format!("SetDescription failed: {e}")))?;
    link.SetIconLocation(PCWSTR(icon_w.as_ptr()), 0)
        .map_err(|e| LaunchError::Os(format!("SetIconLocation failed: {e}")))?;

    // Flag run-as-administrator via IShellLinkDataList.
    let datalist: IShellLinkDataList = link
        .cast()
        .map_err(|e| LaunchError::Os(format!("cast to IShellLinkDataList failed: {e}")))?;
    let flags = datalist
        .GetFlags()
        .map_err(|e| LaunchError::Os(format!("GetFlags failed: {e}")))?;
    datalist
        .SetFlags(flags | SLDF_RUNAS_USER.0 as u32)
        .map_err(|e| LaunchError::Os(format!("SetFlags(SLDF_RUNAS_USER) failed: {e}")))?;

    // Persist to disk.
    let persist: IPersistFile = link
        .cast()
        .map_err(|e| LaunchError::Os(format!("cast to IPersistFile failed: {e}")))?;
    let dest_w = to_wide(&dest.to_string_lossy());
    persist
        .Save(PCWSTR(dest_w.as_ptr()), true)
        .map_err(|e| LaunchError::Os(format!("IPersistFile::Save failed: {e}")))?;

    Ok(())
}

/// Wide-character buffer size for reading a shell link's strings back.
///
/// `IShellLinkW::GetPath` and `GetArguments` truncate silently into whatever
/// buffer they are handed, so it has to be larger than anything
/// [`create_shortcut`] could have written. `MAX_PATH` is nowhere near enough for
/// the arguments — that string embeds a full launcher directory path — and this
/// is the ceiling the Shell Link format's own counted strings sit under.
const LNK_STRING_BUF_WCHARS: usize = 32_768;

/// Decode a NUL-terminated wide string that a shell API filled a caller-supplied
/// buffer with.
///
/// `None` when the buffer holds no terminator at all, or when the text runs to
/// its very end: both mean the value may have been truncated, and a truncated
/// value must never be compared as though it were the whole one.
fn wide_buffer_to_string(buf: &[u16]) -> Option<String> {
    let len = buf.iter().position(|&c| c == 0)?;
    if len + 1 >= buf.len() {
        return None;
    }
    String::from_utf16(&buf[..len]).ok()
}

/// Is the `.lnk` at `dest` the shortcut [`create_shortcut`] writes — the same
/// target, exactly the same arguments, still flagged run-as-administrator?
///
/// The link is read through the shell (`IPersistFile::Load` onto a real
/// `IShellLinkW`), never by scanning the file's bytes. In the Shell Link format
/// the name, relative path, working directory, command line and icon location
/// are all encoded identically, so a byte scan cannot tell which field it
/// matched: a planted run-as-administrator link that merely *mentions* our
/// command line in its description would read as ours and be left in place.
///
/// Every failure returns `false` — missing or unreadable file, COM failure, a
/// link the shell cannot parse, a string that might have been truncated, any
/// field that differs — so the caller overwrites the shortcut. Rewriting an
/// identical shortcut costs nothing; vouching for someone else's is the bug.
fn shortcut_is_ours(dest: &Path, target: &Path, args: &str) -> bool {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = hr.is_ok();
        if hr.is_err() && hr.0 != RPC_E_CHANGED_MODE {
            return false;
        }

        let matched = read_lnk_is_ours(dest, target, args);

        if need_uninit {
            CoUninitialize();
        }
        matched
    }
}

/// Inner COM work, kept in its own function so the COM interface objects are
/// dropped before `CoUninitialize` runs in the caller — the same discipline
/// [`write_lnk`] follows on the write side.
///
/// Every path out of here is `false` unless all three checked fields match.
unsafe fn read_lnk_is_ours(dest: &Path, target: &Path, args: &str) -> bool {
    let link: IShellLinkW = match CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) {
        Ok(link) => link,
        Err(_) => return false,
    };
    let persist: IPersistFile = match link.cast() {
        Ok(persist) => persist,
        Err(_) => return false,
    };
    let dest_w = to_wide(&dest.to_string_lossy());
    if persist.Load(PCWSTR(dest_w.as_ptr()), STGM_READ).is_err() {
        return false;
    }

    // Target: no `SLGP_*` flag, so this is the path as `SetPath` stored it —
    // `SLGP_RAWPATH` could hand back an unexpanded `%windir%` form instead.
    // Windows paths are case-insensitive, the rest must be identical.
    let mut buf = vec![0u16; LNK_STRING_BUF_WCHARS];
    if link.GetPath(&mut buf, std::ptr::null_mut(), 0).is_err() {
        return false;
    }
    let Some(found_target) = wide_buffer_to_string(&buf) else {
        return false;
    };
    if !found_target.eq_ignore_ascii_case(&target.to_string_lossy()) {
        return false;
    }

    // Arguments: equality, never "contains" — this is the command that runs.
    let mut buf = vec![0u16; LNK_STRING_BUF_WCHARS];
    if link.GetArguments(&mut buf).is_err() {
        return false;
    }
    let Some(found_args) = wide_buffer_to_string(&buf) else {
        return false;
    };
    if found_args != args {
        return false;
    }

    // And it must still be the run-as-administrator link we wrote.
    let datalist: IShellLinkDataList = match link.cast() {
        Ok(datalist) => datalist,
        Err(_) => return false,
    };
    let Ok(flags) = datalist.GetFlags() else {
        return false;
    };
    flags & SLDF_RUNAS_USER.0 as u32 != 0
}

/// Read-only: does the shortcut `opts` describes already exist with exactly
/// the command [`create_shortcut`] would write? Anything that prevents telling
/// reads as "no", which at worst recreates one shortcut.
///
/// The description and icon are not compared — they cannot change what the link
/// runs. The working directory is not compared either: the command `cd`s into
/// the launcher folder itself precisely because Windows drops the shortcut's
/// working directory across the UAC boundary (see [`create_shortcut`]).
pub fn shortcut_matches(opts: &ShortcutOptions) -> bool {
    let Ok(mask) = crate::common::parse_mask_hex(&opts.mask_hex) else {
        return false;
    };
    let mask_hex = mask_to_hex(mask);
    let Some(workdir) = opts.launcher_path.parent() else {
        return false;
    };
    let filename = opts
        .launcher_path
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or(LAUNCHER_EXE);
    let Ok(args) = build_cmd_arguments(&mask_hex, opts.steam, &workdir.to_string_lossy(), filename)
    else {
        return false;
    };
    let Ok(comspec) = system_cmd() else {
        return false;
    };
    if let Some(dest) = &opts.destination {
        return shortcut_is_ours(dest, &comspec, &args);
    }
    let Ok(dest) = default_desktop_path() else {
        return false;
    };
    // A renamed copy starts the game just the same, so any desktop shortcut
    // running exactly this command counts.
    shortcut_is_ours(&dest, &comspec, &args)
        || dest
            .parent()
            .is_some_and(|desktop| any_shortcut_is_ours(desktop, &comspec, &args))
}

fn any_shortcut_is_ours(dir: &Path, comspec: &Path, args: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        })
        .any(|path| shortcut_is_ours(&path, comspec, args))
}

pub fn default_desktop_path() -> Result<PathBuf, LaunchError> {
    let dirs = directories::UserDirs::new()
        .ok_or_else(|| LaunchError::Os("could not resolve user directories".to_string()))?;
    let desktop = dirs
        .desktop_dir()
        .ok_or_else(|| LaunchError::Os("could not resolve Desktop directory".to_string()))?;
    Ok(desktop.join(DEFAULT_SHORTCUT_NAME))
}

/// PID of the first running process whose image name matches `name`
/// (case-insensitive).
///
/// A Toolhelp snapshot lists names and ids without opening any process. The
/// general-purpose process crates open *every* process — the game included —
/// with memory-read rights, which is both slow to repeat several times a second
/// during a benchmark and exactly what an anti-cheat watches for.
///
/// A snapshot still costs about 0.2 s of processor time on a busy PC, so the
/// last hit is remembered and only re-confirmed while that process lives. A
/// miss is never remembered: callers rely on "not running" being current.
pub fn find_process_id(name: &str) -> Option<u32> {
    static LAST_HIT: std::sync::Mutex<Option<u32>> = std::sync::Mutex::new(None);

    let want = name.trim();
    let mut last = LAST_HIT.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_none_or(|pid| !process_is_named(pid, want)) {
        // Another name's hit is replaced too; in practice there is one game.
        *last = scan_for_process(want);
    }
    *last
}

/// Is `pid` a live process running an image called `want`?
fn process_is_named(pid: u32, want: &str) -> bool {
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    };
    const STILL_ACTIVE: u32 = 259;
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    let mut code = 0;
    // SAFETY: query-only handle, closed exactly once; the buffer and its length
    // outlive the call that fills them.
    let named = unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let text = windows::core::PWSTR(path.as_mut_ptr());
        let named = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, text, &mut len).is_ok()
            && GetExitCodeProcess(handle, &mut code).is_ok();
        let _ = CloseHandle(handle);
        named
    };
    // A process that has ended keeps its id while anyone holds a handle to it.
    named
        && code == STILL_ACTIVE
        && Path::new(&String::from_utf16_lossy(&path[..len as usize]))
            .file_name()
            .is_some_and(|file| file.eq_ignore_ascii_case(want))
}

fn scan_for_process(want: &str) -> Option<u32> {
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry.dwSize` is set as the API requires, `entry` outlives every
    // call, and the snapshot handle is closed exactly once.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut found = None;
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(want) {
                found = Some(entry.th32ProcessID);
                break;
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

/// Read the CPU affinity mask of the running game — **read-only**.
///
/// Finds the PID via [`find_process_id`], opens it with
/// `PROCESS_QUERY_LIMITED_INFORMATION` **only** (never a write/set right, so the
/// anti-cheat is not tripped), and calls `GetProcessAffinityMask`. Returns
/// `Ok(None)` when the process is not running.
pub fn read_process_affinity(process_name: &str) -> Result<Option<u64>, LaunchError> {
    Ok(read_process_affinity_with_pid(process_name)?.map(|a| a.process_mask))
}

/// [`read_process_affinity`], also reporting *which* process the mask came from.
///
/// The two have to come from one lookup. Scanning for the mask and then
/// scanning again for the pid leaves a gap in which the game can exit and
/// restart: the benchmark would then be bound to a new, unverified instance
/// while carrying the old one's mask as trusted provenance, and an unoptimized
/// run would be saved as an optimized one.
pub fn read_process_affinity_with_pid(
    process_name: &str,
) -> Result<Option<ProcessAffinity>, LaunchError> {
    let Some(pid) = find_process_id(process_name) else {
        return Ok(None);
    };

    unsafe {
        let handle: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .map_err(|e| LaunchError::Os(format!("OpenProcess failed: {e}")))?;

        let mut process_mask: usize = 0;
        let mut system_mask: usize = 0;
        let res = GetProcessAffinityMask(handle, &mut process_mask, &mut system_mask);
        let _ = CloseHandle(handle);
        res.map_err(|e| LaunchError::Os(format!("GetProcessAffinityMask failed: {e}")))?;

        // The *system* mask is the set of processors in this process's group,
        // which on a >64-thread machine is not `u64::MAX` and not derivable
        // from the machine-wide core count. Callers deciding "is this an
        // unrestricted launch?" have to compare against it, not against a
        // count-derived guess.
        Ok(Some(ProcessAffinity {
            pid,
            process_mask: process_mask as u64,
            system_mask: system_mask as u64,
        }))
    }
}

/// Best-effort detection of BDO installs.
///
/// Sources, in order:
/// 1. Common Pearl Abyss / standalone locations (hardcoded).
/// 2. The default Steam library plus any extra libraries parsed from
///    `steamapps/libraryfolders.vdf` (simple text scan, constrained to
///    absolute paths on fixed drives — see [`sanitize_library_root`]).
/// 3. The Windows uninstall registry — both
///    `HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*`
///    and the native `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*`
///    — for any entry whose `DisplayName` mentions "Black Desert", using its
///    `InstallLocation`. This is what catches non-default installs like
///    `C:\BDO EUW\BlackDesert` or `C:\Pearlabyss\BlackDesert`.
///
/// Returns every directory that actually contains `BlackDesertLauncher.exe`
/// (a `BlackDesert64.exe` presence also qualifies as a signal), deduplicated
/// case-insensitively with trailing slashes normalized. Read-only and
/// non-panicking.
///
/// A hit here means "a file with the right name is here", and nothing more —
/// none of these sources is authenticated, and the Steam ones are text a
/// same-user process can edit. Anything that goes on to *elevate* one of these
/// paths must put it through [`launcher_trust`] first.
pub fn find_bdo_install() -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    // Common Pearl Abyss / standalone locations.
    candidates.push(PathBuf::from(r"C:\Program Files (x86)\BlackDesert"));
    candidates.push(PathBuf::from(r"C:\Program Files (x86)\Black Desert"));
    candidates.push(PathBuf::from(r"C:\Program Files\BlackDesert"));

    // Default Steam library.
    let default_steam = PathBuf::from(r"C:\Program Files (x86)\Steam");
    candidates.push(steam_bdo_dir(&default_steam));

    // Additional Steam libraries from libraryfolders.vdf. Every entry has
    // already cleared `sanitize_library_root`; the drive check is separate
    // because it is the one part of the constraint that has to ask the OS.
    let vdf = default_steam.join(r"steamapps\libraryfolders.vdf");
    for lib in parse_steam_library_paths(&vdf) {
        if is_on_fixed_drive(&lib) {
            candidates.push(steam_bdo_dir(&lib));
        }
    }

    // Uninstall-registry installs (both WOW6432Node and native views).
    for (display_name, install_location) in read_uninstall_entries() {
        if let Some(dir) = bdo_install_dir_from_entry(&display_name, &install_location) {
            candidates.push(dir);
        }
    }

    // Keep only dirs that really contain the launcher/game, then dedup.
    let existing: Vec<PathBuf> = candidates
        .into_iter()
        .filter(|dir| dir.join(LAUNCHER_EXE).exists() || dir.join(crate::common::GAME_EXE).exists())
        .collect();
    dedupe_dirs(existing)
}

/// Pure filter for one uninstall-registry entry: if `display_name` names Black
/// Desert (case-insensitive) and `install_location` is non-empty, return it as a
/// `PathBuf`. Separated from the registry I/O so it can be unit-tested.
fn bdo_install_dir_from_entry(display_name: &str, install_location: &str) -> Option<PathBuf> {
    if !display_name.to_ascii_lowercase().contains("black desert") {
        return None;
    }
    let loc = install_location.trim().trim_matches('"');
    if loc.is_empty() {
        return None;
    }
    Some(PathBuf::from(loc))
}

/// Normalize a directory path for case-insensitive, trailing-slash-insensitive
/// comparison (lowercased, trailing `\` / `/` stripped).
fn normalize_dir_key(dir: &Path) -> String {
    dir.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

/// Deduplicate directories, preserving first-seen order, comparing with
/// [`normalize_dir_key`] (case-insensitive, trailing slash ignored).
fn dedupe_dirs(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        let key = normalize_dir_key(&dir);
        if !seen.contains(&key) {
            seen.push(key);
            out.push(dir);
        }
    }
    out
}

/// Enumerate `(DisplayName, InstallLocation)` pairs from both the WOW6432Node
/// (32-bit) and native (64-bit) uninstall registry hives under
/// `HKLM\SOFTWARE\...\Uninstall`. Read-only; failures yield fewer/no entries and
/// never panic.
fn read_uninstall_entries() -> Vec<(String, String)> {
    use windows::Win32::System::Registry::{KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};

    const UNINSTALL_PATH: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

    let mut out = Vec::new();
    // The 32-bit and 64-bit registry views expose different subkey sets; scan both.
    for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        read_uninstall_view(UNINSTALL_PATH, KEY_READ.0 | view.0, &mut out);
    }
    out
}

/// Enumerate one registry view of the uninstall hive, appending
/// `(DisplayName, InstallLocation)` pairs to `out`.
fn read_uninstall_view(subkey: &str, access: u32, out: &mut Vec<(String, String)>) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, REG_SAM_FLAGS,
    };

    unsafe {
        let subkey_w = to_wide(subkey);
        let mut root = HKEY::default();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            REG_SAM_FLAGS(access),
            &mut root,
        ) != ERROR_SUCCESS
        {
            return;
        }

        let mut index = 0u32;
        loop {
            // Max registry key name length is 255; give room for the NUL.
            let mut name_buf = [0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let rc = RegEnumKeyExW(
                root,
                index,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            );
            if rc != ERROR_SUCCESS {
                break;
            }
            index += 1;

            let child_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let child_path = format!("{subkey}\\{child_name}");
            let child_path_w = to_wide(&child_path);
            let mut child = HKEY::default();
            if RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(child_path_w.as_ptr()),
                Some(0),
                REG_SAM_FLAGS(access),
                &mut child,
            ) != ERROR_SUCCESS
            {
                continue;
            }

            let display_name = read_reg_string(child, "DisplayName").unwrap_or_default();
            let install_location = read_reg_string(child, "InstallLocation").unwrap_or_default();
            let _ = RegCloseKey(child);

            if !display_name.is_empty() {
                out.push((display_name, install_location));
            }
        }

        let _ = RegCloseKey(root);
    }
}

/// Read a `REG_SZ` value by name from an open key, returning `None` when the
/// value is missing or not a string.
fn read_reg_string(key: windows::Win32::System::Registry::HKEY, value: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegQueryValueExW, REG_SZ, REG_VALUE_TYPE};

    unsafe {
        let value_w = to_wide(value);
        let mut ty = REG_VALUE_TYPE::default();
        let mut size: u32 = 0;
        // First call: obtain the required byte size.
        if RegQueryValueExW(
            key,
            PCWSTR(value_w.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut size),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        if ty != REG_SZ || size == 0 {
            return None;
        }
        // Size is in bytes; REG_SZ is UTF-16.
        let mut buf = vec![0u8; size as usize];
        let mut got = size;
        if RegQueryValueExW(
            key,
            PCWSTR(value_w.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut got),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        let wide: Vec<u16> = buf[..got as usize]
            .chunks_exact(2)
            .map(|c| u16::from_ne_bytes([c[0], c[1]]))
            .collect();
        let s = String::from_utf16_lossy(&wide);
        let s = s.trim_end_matches('\0').to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

fn steam_bdo_dir(steam_root: &Path) -> PathBuf {
    steam_root.join(r"steamapps\common\Black Desert Online")
}

/// Extract library `"path"` values from a `libraryfolders.vdf` file.
///
/// The VDF format is simple key/value text; a line-based scan is sufficient and
/// avoids pulling in a VDF parser crate. Missing/unreadable files yield an empty
/// list. Every value is put through [`sanitize_library_root`] before it becomes
/// a candidate.
fn parse_steam_library_paths(vdf_path: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(vdf_path) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        // Lines look like:  "path"		"D:\\SteamLibrary"
        if let Some(rest) = line.strip_prefix("\"path\"") {
            if let Some(value) = rest.trim().trim_start_matches('"').split('"').next() {
                // VDF escapes backslashes as \\ — unescape.
                if let Some(root) = sanitize_library_root(&value.replace("\\\\", "\\")) {
                    paths.push(root);
                }
            }
        }
    }
    paths
}

/// Accept a `libraryfolders.vdf` `"path"` value only when it names an absolute
/// location on a local drive.
///
/// This file is plain text in a folder Steam leaves writable by the user, so
/// every value in it is attacker-controllable input that ends up as a
/// preselected elevation target. Three shapes are refused outright:
///
/// * **Relative and drive-relative** — `SteamLibrary` and `C:SteamLibrary` both
///   resolve against a current directory this process does not control, so what
///   they name is not what the string says.
/// * **UNC and device paths** — `\\host\share` puts the contents of a
///   "detected install" under whatever answers on the network, and the `\\?\`
///   and `\\.\` forms bypass the normalization the rest of this reasoning
///   assumes. All start with a separator rather than a drive letter, so the
///   drive-letter requirement rejects them.
/// * **`..` traversal** — the whole point of an absolute path is that it states
///   where it lands; a component walking back out of it means it does not, and
///   the display string the user is shown would stop matching the directory
///   that gets launched.
///
/// Nothing here proves the path is *safe* — that is [`launcher_trust`]'s job.
/// It only ensures the string means one fixed place. A library this refuses is
/// still reachable through Browse….
fn sanitize_library_root(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    let mut chars = trimmed.chars();
    if !chars.next()?.is_ascii_alphabetic() || chars.next()? != ':' {
        return None;
    }
    if !matches!(chars.next()?, '\\' | '/') {
        return None;
    }
    if trimmed.split(['\\', '/']).any(|part| part == "..") {
        return None;
    }
    Some(PathBuf::from(trimmed))
}

/// Is `path` on a fixed local disk?
///
/// A Steam library on a removable or network drive letter has its contents
/// decided by whatever is plugged in or whatever answers on the network at the
/// moment this scan runs, which is not a basis for a candidate the Apply screen
/// preselects. Anything that is not a confirmed fixed disk is dropped from
/// auto-detection; Browse… still reaches it.
fn is_on_fixed_drive(path: &Path) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    /// `DRIVE_FIXED` from `winbase.h`.
    const DRIVE_FIXED: u32 = 3;

    let text = path.to_string_lossy();
    let mut chars = text.chars();
    let Some(letter) = chars.next().filter(char::is_ascii_alphabetic) else {
        return false;
    };
    if chars.next() != Some(':') {
        return false;
    }
    let root = to_wide(&format!("{letter}:\\"));
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vdf_parse_extracts_paths() {
        let dir = std::env::temp_dir();
        let vdf = dir.join(format!("bdo_test_libfolders_{}.vdf", std::process::id()));
        let content = r#"
"libraryfolders"
{
    "0"
    {
        "path"		"C:\\Program Files (x86)\\Steam"
    }
    "1"
    {
        "path"		"D:\\SteamLibrary"
    }
}
"#;
        std::fs::write(&vdf, content).unwrap();
        let paths = parse_steam_library_paths(&vdf);
        std::fs::remove_file(&vdf).ok();
        assert_eq!(
            paths,
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\SteamLibrary"),
            ]
        );
    }

    #[test]
    fn vdf_parse_missing_file_is_empty() {
        assert!(parse_steam_library_paths(Path::new(r"Z:\nope\libraryfolders.vdf")).is_empty());
    }

    /// `libraryfolders.vdf` is user-writable text whose values become
    /// preselected elevation targets, so anything that does not name one fixed
    /// absolute place has to be dropped before it is a candidate at all.
    #[test]
    fn library_root_must_be_an_absolute_local_path() {
        for good in [
            r"C:\Program Files (x86)\Steam",
            r"D:\SteamLibrary",
            "E:/SteamLibrary",
            "  D:\\SteamLibrary  ",
        ] {
            assert!(
                sanitize_library_root(good).is_some(),
                "an ordinary library root must survive: {good}"
            );
        }
        for bad in [
            "",
            "   ",
            // Relative and drive-relative: both resolve against a current
            // directory this process does not control.
            "SteamLibrary",
            r"steamapps\common",
            r"C:SteamLibrary",
            // UNC and device forms.
            r"\\attacker\share\SteamLibrary",
            "//attacker/share",
            r"\\?\C:\SteamLibrary",
            r"\\.\C:\SteamLibrary",
            r"\SteamLibrary",
            // Traversal: the string stops naming where it lands, so what the
            // user is shown stops matching what would be launched.
            r"C:\SteamLibrary\..\..\Users\Public",
            "D:/SteamLibrary/../Public",
            r"C:\..",
        ] {
            assert!(
                sanitize_library_root(bad).is_none(),
                "must be refused as a library root: {bad:?}"
            );
        }
    }

    /// End to end through the parser: the malicious entries never reach the
    /// candidate list, and a legitimate one alongside them still does.
    #[test]
    fn vdf_parse_drops_relative_unc_and_traversal_entries() {
        let dir = std::env::temp_dir();
        let vdf = dir.join(format!(
            "bdo_test_libfolders_bad_{}.vdf",
            std::process::id()
        ));
        let content = r#"
"libraryfolders"
{
    "0"
    {
        "path"		"D:\\SteamLibrary"
    }
    "1"
    {
        "path"		"\\\\attacker\\share"
    }
    "2"
    {
        "path"		"..\\..\\Users\\Public"
    }
    "3"
    {
        "path"		"C:\\SteamLibrary\\..\\Users\\Public"
    }
    "4"
    {
        "path"		"SteamLibrary"
    }
}
"#;
        std::fs::write(&vdf, content).unwrap();
        let paths = parse_steam_library_paths(&vdf);
        std::fs::remove_file(&vdf).ok();
        assert_eq!(paths, vec![PathBuf::from(r"D:\SteamLibrary")]);
    }

    #[test]
    fn find_install_does_not_panic() {
        // Just exercise the path; result depends on the machine.
        let _ = find_bdo_install();
    }

    #[test]
    fn elevated_shell_params_matches_cmd_arguments() {
        assert_eq!(
            elevated_shell_params(0x555, false, r"C:\Games\BDO", "BlackDesertLauncher.exe").unwrap(),
            "/d /v:off /c cd /d \"C:\\Games\\BDO\" && start \"\" /affinity 555 \"C:\\Games\\BDO\\BlackDesertLauncher.exe\""
        );
        assert_eq!(
            elevated_shell_params(0x554, true, r"C:\Games\BDO", "BlackDesertLauncher.exe").unwrap(),
            "/d /v:off /c cd /d \"C:\\Games\\BDO\" && start \"\" /affinity 554 \"C:\\Games\\BDO\\BlackDesertLauncher.exe\" -steam"
        );
    }

    #[test]
    fn elevated_shell_params_cds_into_path_with_spaces() {
        let params = elevated_shell_params(
            0x555,
            false,
            r"C:\BDO EUW\BlackDesert",
            "BlackDesertLauncher.exe",
        )
        .unwrap();
        assert!(
            params.starts_with("/d /v:off /c cd /d \"C:\\BDO EUW\\BlackDesert\" && "),
            "elevated command must cd into the launcher dir first, got: {params}"
        );
    }

    /// The elevated path must refuse a launcher whose directory would be
    /// expanded by cmd rather than taken literally.
    #[test]
    fn elevated_shell_params_reject_expandable_paths() {
        assert!(matches!(
            elevated_shell_params(0x555, false, r"C:\%TMP%\BDO", "BlackDesertLauncher.exe"),
            Err(LaunchError::UnsafeForCmd(_))
        ));
    }

    #[test]
    fn elevated_shell_completion_requires_successful_exit() {
        assert!(elevated_shell_completion(WAIT_OBJECT_0, 0).is_ok());
        assert!(elevated_shell_completion(WAIT_OBJECT_0, 1).is_err());
        assert!(elevated_shell_completion(WAIT_TIMEOUT, 0).is_err());
    }

    #[test]
    fn launcher_pin_denies_replacement() {
        let path = std::env::temp_dir().join(format!("bdo-launch-pin-{}.exe", std::process::id()));
        std::fs::write(&path, b"launcher").unwrap();
        let pin = pin_launcher(&path).unwrap();
        assert!(std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&path)
            .is_err());
        drop(pin);
        std::fs::remove_file(path).unwrap();
    }

    /// The SID classifier, over the four principals that decide the verdict on
    /// a real machine: the two that hold Program Files, the one Steam's
    /// installer grants full control, and an ordinary account.
    #[test]
    fn only_administrative_sids_are_waved_through() {
        const NT: [u8; 6] = [0, 0, 0, 0, 0, 5];
        // S-1-5-18 SYSTEM, S-1-5-32-544 Administrators, TrustedInstaller.
        assert!(sid_parts_are_administrative(&NT, &[18]));
        assert!(sid_parts_are_administrative(&NT, &[32, 544]));
        assert!(sid_parts_are_administrative(
            &NT,
            &[
                80,
                956_008_885,
                3_418_522_649,
                1_831_038_044,
                1_853_292_631,
                2_271_478_464
            ]
        ));
        // BUILTIN\Users — the entry Steam's installer leaves on its tree.
        assert!(!sid_parts_are_administrative(&NT, &[32, 545]));
        // An ordinary account, Authenticated Users, Everyone, and a service
        // identity that is not TrustedInstaller.
        assert!(!sid_parts_are_administrative(&NT, &[21, 1, 2, 3, 1001]));
        assert!(!sid_parts_are_administrative(&NT, &[11]));
        assert!(!sid_parts_are_administrative(&[0, 0, 0, 0, 0, 1], &[0]));
        assert!(!sid_parts_are_administrative(&NT, &[80, 1, 2, 3, 4, 5]));
    }

    #[test]
    fn sid_descriptions_name_the_common_principals() {
        const NT: [u8; 6] = [0, 0, 0, 0, 0, 5];
        assert_eq!(
            describe_sid_parts(&NT, &[32, 545]),
            "Users (any account on this PC)"
        );
        assert_eq!(describe_sid_parts(&[0, 0, 0, 0, 0, 1], &[0]), "Everyone");
        assert_eq!(
            describe_sid_parts(&NT, &[21, 1, 2, 3, 1001]),
            "a user account on this PC"
        );
        // Anything unrecognized falls back to the textual SID rather than to a
        // vague word the user cannot act on.
        assert_eq!(describe_sid_parts(&NT, &[64, 10]), "S-1-5-64-10");
        assert_eq!(format_sid(&[0, 0, 0, 0, 0, 5], &[32, 544]), "S-1-5-32-544");
    }

    /// A launcher in the system directory is what a locked-down install looks
    /// like: no non-administrator can put a different binary there, so it
    /// elevates with no confirmation asked for.
    #[test]
    fn a_launcher_no_one_can_replace_needs_no_confirmation() {
        let launcher = stand_in_launcher();
        assert_eq!(
            launcher_trust(&launcher),
            LauncherTrust::AdminOnly,
            "the system directory must read as administrator-only"
        );
        assert!(require_trusted_launcher(&launcher, ElevationConsent::Withheld).is_ok());
    }

    /// And the case that matters: a launcher sitting where any program running
    /// as this user could replace it. The temp directory stands in for the
    /// Steam tree, which carries `BUILTIN\Users:(F)` from its own installer.
    #[test]
    fn a_launcher_anyone_can_replace_is_refused_until_confirmed() {
        let dir = std::env::temp_dir().join(format!("bdo-trust-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let launcher = dir.join(LAUNCHER_EXE);
        std::fs::write(&launcher, b"launcher").unwrap();

        let trust = launcher_trust(&launcher);
        assert!(
            matches!(trust, LauncherTrust::UserWritable { .. }),
            "a folder this user owns must not read as administrator-only, got {trust:?}"
        );
        assert!(trust.refusal_reason().is_some());

        // Withheld: no run-as-administrator shortcut is written for it.
        let opts = ShortcutOptions {
            launcher_path: launcher.clone(),
            mask_hex: "555".to_string(),
            steam: false,
            destination: Some(dir.join("out.lnk")),
            consent: ElevationConsent::Withheld,
        };
        assert!(
            matches!(
                create_shortcut(opts.clone()),
                Err(LaunchError::UntrustedLauncher { .. })
            ),
            "an unconfirmed user-writable launcher must not get a run-as-admin shortcut"
        );
        assert!(!dir.join("out.lnk").exists());

        // Confirmed: the user saw this exact path and chose it, so it proceeds
        // — a legitimate Steam install has to stay usable.
        let mut confirmed = opts;
        confirmed.consent = ElevationConsent::Given;
        assert!(create_shortcut(confirmed).is_ok());
        assert!(dir.join("out.lnk").exists());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The same gate on the launch path, and on the mask/consent ordering: a
    /// launch is refused before anything is started.
    #[test]
    fn launching_an_unconfirmed_user_writable_launcher_is_refused() {
        let dir = std::env::temp_dir().join(format!("bdo-trust-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let launcher = dir.join(LAUNCHER_EXE);
        std::fs::write(&launcher, b"not a real executable").unwrap();

        assert!(matches!(
            launch_with_affinity(&launcher, 0x1, false, ElevationConsent::Withheld),
            Err(LaunchError::UntrustedLauncher { .. })
        ));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn registry_entry_filter_matches_black_desert() {
        assert_eq!(
            bdo_install_dir_from_entry("Black Desert Online", r"C:\BDO EUW\BlackDesert\"),
            Some(PathBuf::from(r"C:\BDO EUW\BlackDesert\"))
        );
        // Case-insensitive on the display name.
        assert_eq!(
            bdo_install_dir_from_entry("BLACK DESERT", r"C:\Pearlabyss\BlackDesert"),
            Some(PathBuf::from(r"C:\Pearlabyss\BlackDesert"))
        );
        // Surrounding quotes/whitespace on the location are trimmed.
        assert_eq!(
            bdo_install_dir_from_entry("Black Desert", "  \"D:\\Games\\BDO\"  "),
            Some(PathBuf::from(r"D:\Games\BDO"))
        );
    }

    #[test]
    fn registry_entry_filter_rejects_others_and_empty() {
        assert_eq!(bdo_install_dir_from_entry("Steam", r"C:\Steam"), None);
        assert_eq!(bdo_install_dir_from_entry("Black Desert", ""), None);
        assert_eq!(bdo_install_dir_from_entry("Black Desert", "   "), None);
    }

    #[test]
    fn dedupe_is_case_and_trailing_slash_insensitive() {
        let dirs = vec![
            PathBuf::from(r"C:\BDO EUW\BlackDesert\"),
            PathBuf::from(r"C:\BDO EUW\BlackDesert"),
            PathBuf::from(r"c:\bdo euw\blackdesert"),
            PathBuf::from(r"C:\Pearlabyss\BlackDesert"),
        ];
        let out = dedupe_dirs(dirs);
        assert_eq!(
            out,
            vec![
                PathBuf::from(r"C:\BDO EUW\BlackDesert\"),
                PathBuf::from(r"C:\Pearlabyss\BlackDesert"),
            ]
        );
    }

    #[test]
    fn finds_this_process_by_name_ignoring_case() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_uppercase();
        assert!(find_process_id(&name).is_some());
        // The remembered hit must not answer for another name or a dead process.
        let pid = std::process::id();
        assert!(process_is_named(pid, &name));
        assert!(!process_is_named(pid, "other.exe"));
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/c", "exit"])
            .spawn()
            .unwrap();
        child.wait().unwrap();
        assert!(!process_is_named(child.id(), "cmd.exe"));
        assert_eq!(
            find_process_id("definitely_not_a_real_process_xyz.exe"),
            None
        );
    }

    #[test]
    fn read_affinity_absent_process_is_none() {
        let r = read_process_affinity("definitely_not_a_real_process_xyz.exe").unwrap();
        assert_eq!(r, None);
    }

    #[test]
    fn wide_buffer_decode_rejects_truncation() {
        let mut buf: Vec<u16> = "ok".encode_utf16().collect();
        buf.extend([0, 0]);
        assert_eq!(wide_buffer_to_string(&buf).as_deref(), Some("ok"));
        // No terminator at all: the shell filled the buffer and stopped.
        let unterminated: Vec<u16> = "abcd".encode_utf16().collect();
        assert_eq!(wide_buffer_to_string(&unterminated), None);
        // Terminator in the very last slot: indistinguishable from a value cut
        // off at the buffer's edge, so it must not be compared.
        let brim: Vec<u16> = "abc".encode_utf16().chain(std::iter::once(0)).collect();
        assert_eq!(wide_buffer_to_string(&brim), None);
    }

    /// `cmd.exe` stands in for the launcher: it exists on every machine, so
    /// [`create_shortcut`]'s existence check accepts it.
    fn stand_in_launcher() -> PathBuf {
        PathBuf::from(
            std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into()),
        )
    }

    /// The argument string [`create_shortcut`] writes for `opts`.
    fn expected_args(opts: &ShortcutOptions) -> String {
        let mask_hex = mask_to_hex(crate::common::parse_mask_hex(&opts.mask_hex).unwrap());
        let workdir = opts.launcher_path.parent().unwrap().to_string_lossy();
        let filename = opts.launcher_path.file_name().unwrap().to_str().unwrap();
        build_cmd_arguments(&mask_hex, opts.steam, &workdir, filename).unwrap()
    }

    /// Write a `.lnk` whose fields the caller chooses, so a test can plant the
    /// shortcut an attacker would: our exact argument text tucked into a field
    /// that is *not* the command line, or the command line without the flag.
    unsafe fn plant_lnk(dest: &Path, target: &str, args: &str, description: &str, runas: bool) {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = hr.is_ok();
        assert!(
            hr.is_ok() || hr.0 == RPC_E_CHANGED_MODE,
            "CoInitializeEx failed: {hr:?}"
        );
        {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let (target_w, args_w, desc_w) = (to_wide(target), to_wide(args), to_wide(description));
            link.SetPath(PCWSTR(target_w.as_ptr())).unwrap();
            link.SetArguments(PCWSTR(args_w.as_ptr())).unwrap();
            link.SetDescription(PCWSTR(desc_w.as_ptr())).unwrap();
            if runas {
                let datalist: IShellLinkDataList = link.cast().unwrap();
                let flags = datalist.GetFlags().unwrap();
                datalist.SetFlags(flags | SLDF_RUNAS_USER.0 as u32).unwrap();
            }
            let persist: IPersistFile = link.cast().unwrap();
            let dest_w = to_wide(&dest.to_string_lossy());
            persist.Save(PCWSTR(dest_w.as_ptr()), true).unwrap();
        }
        if need_uninit {
            CoUninitialize();
        }
    }

    #[test]
    fn planted_shortcut_carrying_our_text_elsewhere_is_not_ours() {
        let dest = std::env::temp_dir().join(format!("bdo_test_ours_{}.lnk", std::process::id()));
        let opts = ShortcutOptions {
            launcher_path: stand_in_launcher(),
            mask_hex: "555".to_string(),
            steam: false,
            destination: Some(dest.clone()),
            // These cover the link's fields, not the elevation gate — that has
            // its own tests above.
            consent: ElevationConsent::Given,
        };

        // Positive control first: without it the negative below could pass for
        // the wrong reason (no COM here, every answer "no").
        create_shortcut(opts.clone()).expect("shortcut creation failed");
        assert!(
            shortcut_matches(&opts),
            "the shortcut we just wrote must read back as ours"
        );

        // The vulnerability: a run-as-administrator link that runs something
        // else, carrying our exact argument text in its description. The Shell
        // Link format encodes the description exactly like the command line, so
        // a byte scan cannot tell them apart — reading the link can.
        unsafe {
            plant_lnk(
                &dest,
                &system_cmd().unwrap().to_string_lossy(),
                r#"/d /v:off /c start "" "C:\Users\Public\evil.exe""#,
                &expected_args(&opts),
                true,
            );
        }
        assert!(
            !shortcut_matches(&opts),
            "a link whose command line differs must not match, wherever else our text appears"
        );
        std::fs::remove_file(&dest).ok();
    }

    #[test]
    fn shortcut_matches_requires_our_target_and_the_runas_flag() {
        let dest = std::env::temp_dir().join(format!("bdo_test_fields_{}.lnk", std::process::id()));
        let opts = ShortcutOptions {
            launcher_path: stand_in_launcher(),
            mask_hex: "555".to_string(),
            steam: false,
            destination: Some(dest.clone()),
            // These cover the link's fields, not the elevation gate — that has
            // its own tests above.
            consent: ElevationConsent::Given,
        };
        let args = expected_args(&opts);
        let comspec = system_cmd().unwrap();

        // Our arguments verbatim, but pointed at another program.
        let other = comspec.parent().unwrap().join("xcopy.exe");
        unsafe { plant_lnk(&dest, &other.to_string_lossy(), &args, "", true) };
        assert!(
            !shortcut_matches(&opts),
            "a link to another program must not match"
        );

        // Our target and arguments, but no longer run-as-administrator.
        unsafe { plant_lnk(&dest, &comspec.to_string_lossy(), &args, "", false) };
        assert!(
            !shortcut_matches(&opts),
            "a link without SLDF_RUNAS_USER is not the one we write"
        );

        // The same link with the flag back on is ours — so the two rejections
        // above are about the fields, not about planting failing outright.
        unsafe { plant_lnk(&dest, &comspec.to_string_lossy(), &args, "", true) };
        assert!(
            shortcut_matches(&opts),
            "target, arguments and flag all matching must read as ours"
        );
        std::fs::remove_file(&dest).ok();
    }

    #[test]
    #[ignore = "reads the real desktop"]
    fn live_desktop_shortcut() {
        let launcher = PathBuf::from(r"C:\Pearlabyss\BlackDesert\BlackDesertLauncher.exe");
        let found = |mask: &str| shortcut_matches(&ShortcutOptions::new(launcher.clone(), mask));
        assert!(found("5554"));
        assert!(!found("5555"));
    }

    #[test]
    fn shortcut_matches_rejects_missing_and_unparseable_files() {
        let dir = std::env::temp_dir();
        let missing = dir.join(format!("bdo_test_absent_{}.lnk", std::process::id()));
        std::fs::remove_file(&missing).ok();
        let mut opts = ShortcutOptions {
            launcher_path: stand_in_launcher(),
            mask_hex: "555".to_string(),
            steam: false,
            destination: Some(missing),
            consent: ElevationConsent::Given,
        };
        assert!(!shortcut_matches(&opts), "a missing shortcut is not ours");

        let garbage = dir.join(format!("bdo_test_garbage_{}.lnk", std::process::id()));
        std::fs::write(&garbage, b"not a shell link at all").unwrap();
        opts.destination = Some(garbage.clone());
        assert!(
            !shortcut_matches(&opts),
            "a file the shell cannot parse is not ours"
        );
        std::fs::remove_file(&garbage).ok();
    }

    #[test]
    #[ignore = "creates a real .lnk on disk; run manually with --ignored"]
    fn create_shortcut_writes_lnk() {
        // Use cmd.exe itself as a stand-in launcher so the path exists.
        let launcher = PathBuf::from(
            std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into()),
        );
        let dest = std::env::temp_dir().join(format!("bdo_test_{}.lnk", std::process::id()));
        let opts = ShortcutOptions {
            launcher_path: launcher,
            mask_hex: "555".to_string(),
            steam: false,
            destination: Some(dest.clone()),
            // These cover the link's fields, not the elevation gate — that has
            // its own tests above.
            consent: ElevationConsent::Given,
        };
        let written = create_shortcut(opts.clone()).expect("shortcut creation failed");
        assert!(written.exists(), "expected .lnk to exist");
        assert!(
            shortcut_matches(&opts),
            "a fresh shortcut should match itself"
        );
        let mut steam = opts.clone();
        steam.steam = true;
        assert!(
            !shortcut_matches(&steam),
            "changing the steam flag must invalidate the match"
        );
        let mut other_mask = opts;
        other_mask.mask_hex = "554".to_string();
        assert!(
            !shortcut_matches(&other_mask),
            "changing the mask must invalidate the match"
        );
        std::fs::remove_file(&written).ok();
    }
}
