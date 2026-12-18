//! CPU-affinity launch, optimized shortcut creation, and read-only affinity
//! verification for Black Desert Online.
//!
//! # Anti-cheat–safe design
//!
//! BDO's anti-cheat **blocks write access to the running game process**:
//! calling `SetProcessAffinityMask` (or setting priority) on the live
//! `BlackDesert64.exe` fails with access-denied and, even where it appears to
//! work, is reverted by the protection layer. This crate is built around that
//! constraint:
//!
//! 1. **Affinity is applied by inheritance, never to the game.** We start
//!    `BlackDesertLauncher.exe` with the mask already set. The launcher spawns
//!    `BlackDesert64.exe` as a child, and a child **inherits its parent's
//!    affinity mask**. We never open a write handle to the game. Three surfaces
//!    apply the mask this way:
//!    - [`launch_with_affinity`] when the app is **elevated**: create the process
//!      `CREATE_SUSPENDED`, call `SetProcessAffinityMask` on the *launcher's*
//!      handle, then `ResumeThread` (mask set before the first instruction).
//!    - [`launch_with_affinity`] when the app is **not elevated**: because the
//!      launcher's manifest is marked `requireAdministrator` and `CreateProcess`
//!      cannot raise UAC, we fall back to `ShellExecuteExW` verb `runas` running
//!      `cmd /c start /affinity <hex> …` — one UAC prompt, and the elevated
//!      shell applies the mask.
//!    - [`create_shortcut`] writes a `.lnk` that runs the same
//!      `cmd /c start /affinity <hex> …`, flagged run-as-administrator.
//!
//! 2. **Verification is strictly read-only.** [`read_process_affinity`] opens
//!    the game with `PROCESS_QUERY_LIMITED_INFORMATION` only and calls
//!    `GetProcessAffinityMask`. It never requests `PROCESS_SET_INFORMATION` or
//!    any write right, so it cannot trip the anti-cheat.
//!
//! 3. **Nothing auto-detected is elevated unasked.** Both surfaces that
//!    elevate — the run-as-administrator `.lnk` and the `runas`/direct launch —
//!    aim at a path that came from install detection, and none of detection's
//!    sources is authenticated. Before either acts, [`launcher_trust`] reads the
//!    launcher's and its folder's permissions from open handles and refuses a
//!    path that a non-administrator could replace, unless the caller passes an
//!    [`ElevationConsent::Given`] that the user gave after being shown that
//!    exact path.
//!
//! No injection, no write handles into the protected process — the entire
//! surface here is "launch with the right mask" plus "read back what stuck".
//!
//! # Platform support
//!
//! - **Windows** — the real implementation (this is the only OS BDO runs on).
//! - **Linux** — BDO's anti-cheat blocks Proton, so BDO does not run here. The
//!   Linux functions are honest *generic-game* helpers: `taskset` command
//!   generation and `.desktop` writing. See [`generate_taskset_command`].
//! - **macOS** — has no external-process affinity API, so the apply functions
//!   return [`LaunchError::UnsupportedPlatform`].
//!
//! The crate compiles on all three targets; only the Windows build carries the
//! `windows` dependency.

mod common;
mod error;

pub use common::{
    build_cmd_arguments, build_launch_command_line, desktop_file_content, generate_taskset_command,
    mask_to_cores, mask_to_hex, parse_mask_hex, shortcut_description, validate_mask,
    ElevationConsent, LaunchMethod, ProcessAffinity, ShortcutOptions, DEFAULT_SHORTCUT_NAME,
    GAME_EXE, LAUNCHER_EXE,
};
pub use error::LaunchError;

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{
    create_shortcut, default_desktop_path, find_bdo_install, find_process_id, is_elevated,
    launch_with_affinity, launcher_trust, read_process_affinity, read_process_affinity_with_pid,
    shortcut_matches, LauncherTrust,
};

/// BDO only runs on Windows, so elsewhere it is never running.
#[cfg(not(windows))]
pub fn find_process_id(_name: &str) -> Option<u32> {
    None
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{
    create_shortcut, find_bdo_install, launch_with_affinity, read_process_affinity,
    read_process_affinity_with_pid, write_desktop_file,
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{create_shortcut, find_bdo_install, launch_with_affinity, read_process_affinity};
