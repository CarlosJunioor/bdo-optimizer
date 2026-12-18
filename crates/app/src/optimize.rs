//! Applying, undoing and fine-tuning each setting. The home screen calls the
//! steps here; the sections behind Options are the same work, one by one.

use egui::{Color32, RichText};

use crate::app::{App, VerifyOutcome};
use crate::format;
#[cfg(windows)]
use crate::status::OptId;

const OK_GREEN: Color32 = crate::theme::OK;
const WARN: Color32 = crate::theme::WARN;
const ERR: Color32 = crate::theme::ERR;

const MASK_PRESETS: &[(&str, &str)] = &[
    ("C", "AMD 4-core without SMT"),
    ("50", "AMD 4-core with SMT"),
    ("540", "AMD 6-core Zen/Zen+"),
    ("5500", "AMD 8-core Zen/Zen+"),
    ("554", "Ryzen 9 7900X3D alternate"),
    ("555", "AMD 6-core / 6-core CCD"),
    ("5550", "AMD 8-core alternate"),
    ("5554", "AMD 8-core single CCD"),
    ("5555", "Ryzen 9 7950X3D V-Cache CCD"),
    ("555000", "Ryzen 9 12-core second CCD"),
    ("5550000", "Ryzen 9 16-core second CCD"),
    ("AA", "Intel 4-core with Hyper-Threading"),
    ("AAA", "Intel 6-core with Hyper-Threading"),
    ("AAA0", "Intel 8+ core with Hyper-Threading"),
    ("FC", "Intel 8-core without Hyper-Threading"),
];

fn available_masks(
    recommendation: &bdo_hw::Recommendation,
    logical_cores: usize,
) -> Vec<(String, String, bool)> {
    let mut rows = Vec::new();
    let mut add = |mask: &str, profile: &str, recommended: bool| {
        let valid = bdo_launch::parse_mask_hex(mask)
            .and_then(|value| bdo_launch::validate_mask(value, Some(logical_cores)))
            .is_ok();
        if valid
            && !rows
                .iter()
                .any(|(known, _, _): &(String, String, bool)| known.eq_ignore_ascii_case(mask))
        {
            rows.push((mask.to_uppercase(), profile.to_string(), recommended));
        }
    };

    if let Some(mask) = &recommendation.mask_hex {
        add(mask, "Best match for this CPU", true);
    }
    for mask in &recommendation.alternates {
        add(mask, "Suggested benchmark alternate", false);
    }
    for &(mask, profile) in MASK_PRESETS {
        add(mask, profile, false);
    }
    rows
}

/// Turn a config-file sweep into one step outcome, refusing to call a partial
/// sweep a success.
///
/// Three things make a sweep incomplete, and none of them is an `Err` on an
/// individual file, so filtering for errors alone reported "everything applied"
/// after doing less than everything:
///
/// * a per-file failure — the obvious case;
/// * [`FileChange::Skipped`], meaning the game started mid-run and the latched
///   guard abandoned the rest of the batch;
/// * a path `discover` could not enumerate or open, which is a file that was
///   never in the batch to begin with.
///
/// `NothingRecognized` is deliberately *not* a failure: a `gamevariable.xml`
/// that holds none of the tweaked keys is the normal shape of a real install,
/// and failing on it would flag healthy machines. It is mentioned in the detail
/// instead so a sweep that recognized nothing anywhere is still visible.
#[cfg(windows)]
fn config_step_result(
    outcomes: &[crate::gameconfig::FileOutcome],
    unreadable: &[String],
    detail: String,
) -> Result<String, String> {
    use crate::gameconfig::FileChange;

    let mut problems: Vec<String> = outcomes
        .iter()
        .filter_map(|o| o.result.as_ref().err().cloned())
        .collect();

    let skipped = outcomes
        .iter()
        .filter(|o| matches!(o.result, Ok(FileChange::Skipped)))
        .count();
    if skipped > 0 {
        problems.push(format!(
            "stopped early — Black Desert started mid-run, so {skipped} file(s) were left \
             untouched; close it and click again"
        ));
    }
    problems.extend(unreadable.iter().cloned());

    if !problems.is_empty() {
        return Err(problems.join("; "));
    }

    let unrecognized = outcomes
        .iter()
        .filter(|o| matches!(o.result, Ok(FileChange::NothingRecognized)))
        .count();
    if unrecognized > 0 && unrecognized == outcomes.len() {
        return Ok(format!(
            "{detail} (no tweakable settings found in any config file)"
        ));
    }
    Ok(detail)
}

#[cfg(windows)]
fn verification_due(last: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    last.map(|last| now.saturating_duration_since(last) >= std::time::Duration::from_secs(3))
        .unwrap_or(true)
}

impl App {
    pub(crate) fn refresh_verification(&mut self) {
        #[cfg(windows)]
        {
            // Read the mask and note which process it came from together. A
            // capture is saved carrying this mask and a trusted role, so it has
            // to be able to prove the frames came from *this* instance.
            let (outcome, pid) = win_actions::verify(&self.optimize.mask_input);
            self.optimize.verify = Some(outcome);
            self.optimize.verified_pid = pid;
            // The processors the running game's group actually offers. Deriving
            // this from the machine-wide core count is wrong past 64 threads:
            // a process in a 32-processor group reports 0xffff_ffff, and a
            // perfectly normal launch would read as restricted.
            self.optimize.system_mask =
                bdo_launch::read_process_affinity_with_pid(bdo_launch::GAME_EXE)
                    .ok()
                    .flatten()
                    .map(|a| a.system_mask);
            self.optimize.last_verify_at = Some(std::time::Instant::now());
        }
    }

    pub(crate) fn poll_verification(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        {
            let now = std::time::Instant::now();
            if verification_due(self.optimize.last_verify_at, now) {
                self.refresh_verification();
            }
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        #[cfg(not(windows))]
        let _ = ctx;
    }

    pub(crate) fn show_nvidia_section(&self) -> bool {
        cfg!(windows)
            && self
                .detection
                .as_ref()
                .is_some_and(|d| d.gpus.iter().any(|g| g.vendor == bdo_hw::GpuVendor::Nvidia))
    }

    pub(crate) fn show_amd_section(&self) -> bool {
        cfg!(windows)
            && self.detection.as_ref().is_some_and(|d| {
                d.gpus.iter().any(|g| g.vendor == bdo_hw::GpuVendor::Amd)
                    && !d.gpus.iter().any(|g| g.vendor == bdo_hw::GpuVendor::Nvidia)
            })
    }

    /// Re-read what the current launcher's permissions say about who could
    /// replace it, when — and only when — the launcher path has changed.
    ///
    /// Changing the path drops any previous confirmation with it: consent is
    /// about one exact binary, and the whole point of the warning is that a
    /// different path may be a different program.
    #[cfg(windows)]
    fn refresh_launcher_trust(&mut self) {
        let Some(path) = self.optimize.launcher_path() else {
            self.optimize.launcher_trust = None;
            self.optimize.trust_ack = false;
            self.optimize.ask_trust = false;
            self.optimize.trust_for_play = false;
            return;
        };
        if self
            .optimize
            .launcher_trust
            .as_ref()
            .is_some_and(|(known, _)| *known == path)
        {
            return;
        }
        let trust = bdo_launch::launcher_trust(&path);
        self.optimize.launcher_trust = Some((path, trust));
        // A question about the old path, and what was waiting on it, go too.
        self.optimize.trust_ack = false;
        self.optimize.ask_trust = false;
        self.optimize.trust_for_play = false;
    }

    /// What the elevating actions are allowed to assume the user has agreed to.
    #[cfg(windows)]
    fn elevation_consent(&self) -> bdo_launch::ElevationConsent {
        if self.optimize.trust_ack {
            bdo_launch::ElevationConsent::Given
        } else {
            bdo_launch::ElevationConsent::Withheld
        }
    }

    /// The exact binary this screen would run as administrator, shown *above*
    /// the checklist so it is visible before the click that consents to it —
    /// plus, when that binary sits where a program running as this user could
    /// replace it, the warning and the confirmation that unlock the two
    /// elevating steps.
    ///
    /// A Steam install lands here every time: Steam's installer grants
    /// `BUILTIN\Users` full control of its own tree, so the folder really is
    /// writable by anything running as the player. That is worth saying out
    /// loud, and it is not a reason to lock them out of the app — everything
    /// except the shortcut and Launch Now applies regardless, and those two
    /// proceed on a deliberate confirmation.
    #[cfg(windows)]
    pub(crate) fn launcher_target_ui(&mut self, ui: &mut egui::Ui) {
        use egui_phosphor::regular as icons;

        self.refresh_launcher_trust();
        let Some((path, trust)) = self.optimize.launcher_trust.clone() else {
            return;
        };
        // Nothing to warn about when there is no launcher there: the preflight
        // blocker below already says so, and a permissions verdict on a file
        // that does not exist would only read as alarming noise.
        if !path.exists() {
            return;
        }
        ui.add_space(14.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("The shortcut and Launch Now will run this as administrator:")
                    .size(12.0)
                    .weak(),
            );
            ui.label(
                RichText::new(path.display().to_string())
                    .monospace()
                    .size(12.0),
            );
        });

        let Some(reason) = trust.refusal_reason() else {
            return;
        };
        let ack = &mut self.optimize.trust_ack;
        crate::theme::section_card(ui, icons::WARNING, "Check this path first", |ui| {
            ui.label(
                RichText::new(format!(
                    "{} — {reason}. Any program running as you can put a different file there, \
                     and both the desktop shortcut and Launch Now start whatever is at that path \
                     as administrator, so a replacement would run with full rights. A Steam \
                     install always looks like this: Steam's installer gives every account on \
                     the PC full control of its own folders.",
                    path.display()
                ))
                .color(WARN)
                .size(13.0),
            );
            ui.label(
                RichText::new(
                    "If that is where you installed Black Desert, this is expected. Confirm to \
                     let the shortcut and Launch Now use it — every other step applies either \
                     way.",
                )
                .size(12.0)
                .weak(),
            );
            ui.checkbox(ack, "I checked the path above — use it anyway");
        });
    }

    /// Open an elevated copy of the app and close this one. `fix` names what the
    /// copy should switch on when it starts. Returns whether it is starting.
    #[cfg(windows)]
    pub(crate) fn relaunch_admin(&mut self, ctx: &egui::Context, fix: Option<&str>) -> bool {
        use crate::relaunch::RelaunchOutcome;
        self.benchmark.relaunch_error = None;
        let args = fix.map(|what| format!("--fix={what}")).unwrap_or_default();
        match crate::relaunch::relaunch_as_admin(&args) {
            RelaunchOutcome::Launched => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return true;
            }
            RelaunchOutcome::Cancelled => {}
            RelaunchOutcome::Failed(e) => self.benchmark.relaunch_error = Some(e),
        }
        false
    }

    /// The "Restart as admin" button plus its error line.
    #[cfg(windows)]
    pub(crate) fn relaunch_admin_button(&mut self, ui: &mut egui::Ui) {
        use egui_phosphor::regular as icons;
        if crate::theme::action(ui, icons::SHIELD, "Restart as admin", true).clicked() {
            self.relaunch_admin(ui.ctx(), None);
        }
        if let Some(err) = &self.benchmark.relaunch_error {
            ui.label(RichText::new(format!("Could not relaunch: {err}")).color(ERR));
        }
    }

    /// Start the game through its launcher with the selected cores.
    #[cfg(windows)]
    pub(crate) fn play(&mut self) {
        if self.needs_trust() {
            self.optimize.trust_for_play = true;
            return;
        }
        self.optimize.launch_result = Some(win_actions::launch(
            self.optimize.launcher_path(),
            &self.optimize.mask_input,
            self.optimize.steam,
            self.elevation_consent(),
        ));
        self.monitor.user_changed();
    }

    /// The launcher sits where another program could replace it, and the user
    /// has not confirmed that exact path yet. Puts the question on Home.
    #[cfg(windows)]
    fn needs_trust(&mut self) -> bool {
        self.refresh_launcher_trust();
        self.optimize.ask_trust = !self.optimize.trust_ack
            && self
                .optimize
                .launcher_trust
                .as_ref()
                .is_some_and(|(path, trust)| path.exists() && trust.refusal_reason().is_some());
        self.optimize.ask_trust
    }

    /// Drain the driver-profile worker's result into `video.last`.
    ///
    /// Called from the app update loop every frame, not from a section UI: the
    /// NVIDIA section is usually folded away, and draining there would leave a
    /// finished job's result unread.
    #[cfg(windows)]
    pub fn poll_driver_worker(&mut self) {
        use std::sync::mpsc::TryRecvError;

        let label = self.video.worker.as_ref().map(|w| w.label);
        let finished = match self
            .video
            .worker
            .as_ref()
            .map(|worker| worker.rx.try_recv())
        {
            Some(Ok(result)) => Some(result),
            // The worker thread ended without sending — a panic inside the job.
            // Treating that as "still running" leaves the one-click screen
            // waiting forever on a result that can never arrive, with the
            // Advanced section hidden and no way out but restarting the app.
            Some(Err(TryRecvError::Disconnected)) => Some(crate::video::worker::DriverOutcome {
                result: Err(
                    "the driver-profile job stopped unexpectedly — try again, and run \
                             the app as administrator if it keeps failing"
                        .to_string(),
                ),
            }),
            Some(Err(TryRecvError::Empty)) | None => None,
        };
        if let Some(mut outcome) = finished {
            // Only a *verified* restore may forget which settings were
            // applied. Clearing it when the job merely started would leave
            // a failed restore with nothing to retry from, and the settings
            // it did not reach would stay applied with no record of it.
            if matches!((label, outcome.result.is_ok()), (Some("restore"), true)) {
                if let Err(error) = crate::video::clear_applied_record() {
                    outcome.result = Err(format!(
                        "The profile was restored, but its undo record could not be cleared: \
                         {error}. Retry Restore before applying again."
                    ));
                }
            }
            self.video.last = Some(outcome.result);
            self.video.worker = None;
            // Bookkeeping is done; release the machine-wide lock so another
            // instance can take its turn.
            self.video.driver_lock = None;
            self.collect_driver_step();
            self.monitor.user_changed();
        }
    }

    /// Fold the finished driver job into the step list. The driver pipeline is the only asynchronous step, so
    /// its result arrives a frame or two after the rest.
    #[cfg(windows)]
    fn collect_driver_step(&mut self) {
        let Some(step) = self.oneclick.driver_step.take() else {
            return;
        };
        // A worker gone without a result must still be reported.
        let result = self.video.last.clone().unwrap_or_else(|| {
            Err("the driver-profile job ended without reporting a result".to_string())
        });
        self.oneclick.steps.push((step, result));
    }

    /// Switch settings on, recording each outcome separately so a failure in one
    /// never reads as a failure of the whole thing.
    #[cfg(windows)]
    pub(crate) fn fix(&mut self, ids: &[OptId]) {
        self.oneclick = Default::default();
        for id in ids {
            match id {
                OptId::Cpu => self.one_click_affinity_shortcut(),
                OptId::Game => self.one_click_config_files(),
                OptId::Windowed => self.one_click_windowed_optimizations(),
                OptId::Gpu => {
                    let cores = self.detection.as_ref().map_or(0, |d| d.cpu.physical_cores);
                    let settings = crate::video::guide_settings(cores, self.video.ull);
                    self.one_click_driver_profile(settings, "apply");
                }
            }
        }
        self.monitor.user_changed();
    }

    /// Start the driver-profile job as part of a one-click run.
    ///
    /// Skipped silently on non-NVIDIA hosts (nothing to apply). Everything else
    /// that stops it — no elevation, missing inspector — is reported as a failed
    /// step rather than swallowed, because the user asked for it.
    #[cfg(windows)]
    fn one_click_driver_profile(&mut self, settings: Vec<(u32, u32)>, label: &'static str) {
        const STEP: &str = "NVIDIA driver profile";
        let has_nvidia = self
            .detection
            .as_ref()
            .is_some_and(|d| d.gpus.iter().any(|g| g.vendor == bdo_hw::GpuVendor::Nvidia));
        if !has_nvidia {
            // A restore path may already hold the lock; nothing will start, so
            // release it here rather than leaving it held for the session.
            self.video.driver_lock = None;
            return;
        }
        // Ask the driver, not the undo record: a driver update resets the
        // profile and leaves the record behind.
        if label == "apply" && crate::nvprofile::profile_holds(&settings) == Ok(true) {
            self.oneclick
                .steps
                .push((STEP.into(), Ok("already applied".into())));
            self.video.driver_lock = None;
            return;
        }
        if !self.benchmark.elevated {
            self.oneclick.steps.push((
                STEP.into(),
                Err("needs admin: use Restart as admin in Options, NVIDIA profile".into()),
            ));
            self.video.driver_lock = None;
            return;
        }
        if !self.video.inspector_resolved {
            self.video.inspector_resolved = true;
            self.video.inspector = crate::video::resolve();
        }
        let Some(exe) = self.video.inspector.clone() else {
            self.oneclick.steps.push((
                STEP.into(),
                Err(format!(
                    "{} not found next to the app",
                    crate::video::INSPECTOR_EXE
                )),
            ));
            self.video.driver_lock = None;
            return;
        };
        if self.video.worker.is_some() {
            self.oneclick.steps.push((
                STEP.into(),
                Err("a driver-profile job is already running".into()),
            ));
            return;
        }
        if label == "apply" {
            // Keep the lock while the worker snapshots the old values, imports,
            // verifies, and records them for an exact restore.
            match crate::video::DriverLock::acquire() {
                Ok(lock) => self.video.driver_lock = Some(lock),
                Err(e) => {
                    self.oneclick.steps.push((STEP.into(), Err(e)));
                    return;
                }
            }
        }
        self.video.last = None;
        self.video.worker = Some(crate::video::worker::start(exe, settings, label));
        self.oneclick.driver_step = Some(STEP.to_string());
    }

    /// Put settings back to what they were before this app changed them.
    #[cfg(windows)]
    pub(crate) fn undo(&mut self, ids: &[OptId]) {
        self.oneclick = Default::default();
        for id in ids {
            match id {
                // Affinity ends with the game; there is nothing stored to undo.
                OptId::Cpu => {}
                OptId::Game => self.undo_config_files(),
                OptId::Windowed => self.undo_windowed_optimizations(),
                OptId::Gpu => self.undo_driver_profile(),
            }
        }
        self.monitor.user_changed();
    }

    #[cfg(windows)]
    fn undo_config_files(&mut self) {
        const STEP: &str = "Game config files";
        let game_absent = || bdo_bench::is_process_running(bdo_launch::GAME_EXE).is_none();
        match crate::gameconfig::config_root() {
            Some(root) if !game_absent() => {
                let _ = root;
                self.oneclick.steps.push((
                    STEP.into(),
                    Err("Black Desert is running — close it and click again".into()),
                ));
            }
            Some(root) => {
                let found = crate::gameconfig::discover(&root);
                let outcomes = crate::gameconfig::restore_files(&root, &found.files, &game_absent);
                let restored = outcomes
                    .iter()
                    .filter(|o| matches!(o.result, Ok(crate::gameconfig::FileChange::Restored)))
                    .count();
                let result = config_step_result(
                    &outcomes,
                    &found.unreadable,
                    format!("{restored} file(s) restored"),
                );
                self.oneclick.steps.push((STEP.into(), result));
                self.gameconfig.outcomes = outcomes;
                self.gameconfig.last_action = Some("restore");
            }
            None => self
                .oneclick
                .steps
                .push((STEP.into(), Err("Documents folder not found".into()))),
        }
    }

    #[cfg(windows)]
    fn undo_windowed_optimizations(&mut self) {
        let step = crate::winsettings::WINDOWED_OPT_LABEL.to_string();
        match crate::winsettings::restore_windowed_optimizations() {
            Ok(true) => self.oneclick.steps.push((step, Ok("put back".into()))),
            Ok(false) => self.oneclick.steps.push((
                step,
                Err("this app did not turn it on, so there is nothing to put back".into()),
            )),
            Err(e) => self.oneclick.steps.push((step, Err(e))),
        }
    }

    #[cfg(windows)]
    fn undo_driver_profile(&mut self) {
        // Reset only what an apply actually wrote — see
        // [`crate::video::restore_settings`]. With no record there is
        // nothing this app can claim to have changed, so the profile is
        // left alone rather than reset on a guess.
        match crate::video::DriverLock::acquire() {
            Ok(lock) => self.video.driver_lock = Some(lock),
            Err(e) => {
                self.oneclick
                    .steps
                    .push(("NVIDIA driver profile".into(), Err(e)));
                return;
            }
        }
        let applied = crate::video::recorded_applied();
        let settings = crate::video::restore_settings(&applied);
        if !crate::video::has_restore_record() {
            self.oneclick.steps.push((
                "NVIDIA driver profile".into(),
                Err("no record of this app changing it, so it was left alone".into()),
            ));
            self.video.driver_lock = None;
        } else {
            self.one_click_driver_profile(settings, "restore");
        }
    }

    /// Create the optimized run-with-affinity desktop shortcut, mirroring the
    /// result into the manual "Apply for this launch" section below.
    ///
    /// The only step of the run that writes a run-as-administrator link, so the
    /// only one that carries the user's elevation consent. When that consent is
    /// missing for a launcher anything could replace, this step fails with the
    /// reason and the other three still apply — the alternative, blocking the
    /// whole button, would leave a perfectly ordinary Steam player unable to
    /// use the app at all.
    #[cfg(windows)]
    pub(crate) fn one_click_affinity_shortcut(&mut self) {
        const STEP: &str = "CPU affinity";
        // Recreating an identical shortcut is harmless but reads as repeated
        // work — recognize our own shortcut and leave it alone.
        if win_actions::shortcut_up_to_date(
            self.optimize.launcher_path(),
            &self.optimize.mask_input,
            self.optimize.steam,
        ) {
            self.oneclick.steps.push((
                STEP.into(),
                Ok("optimized shortcut already on the desktop".into()),
            ));
            return;
        }
        // A confirmation belongs to one path, so this re-reads the verdict first.
        // Whatever Play was waiting for, this click asked for the shortcut.
        self.optimize.trust_for_play = false;
        if self.needs_trust() {
            return;
        }
        let result = win_actions::create_shortcut(
            self.optimize.launcher_path(),
            &self.optimize.mask_input,
            self.optimize.steam,
            self.elevation_consent(),
        );
        self.optimize.shortcut_result = Some(result.clone());
        self.oneclick.steps.push((
            STEP.into(),
            result.map(|path| format!("optimized shortcut created at {}", path.display())),
        ));
    }

    #[cfg(windows)]
    fn one_click_config_files(&mut self) {
        const STEP: &str = "Game config files";
        let Some(root) = crate::gameconfig::config_root() else {
            self.oneclick
                .steps
                .push((STEP.into(), Err("Documents folder not found".into())));
            return;
        };
        let game_absent = || bdo_bench::is_process_running(bdo_launch::GAME_EXE).is_none();
        if !game_absent() {
            self.oneclick.steps.push((
                STEP.into(),
                Err("Black Desert is running — close it and click again".into()),
            ));
            return;
        }
        let found = crate::gameconfig::discover(&root);
        if found.files.is_empty() {
            self.oneclick.steps.push((
                STEP.into(),
                Err("no config files found — start the game once so it creates them".into()),
            ));
            return;
        }
        let outcomes = crate::gameconfig::apply_files(&root, &found.files, &game_absent);
        let changed: usize = outcomes
            .iter()
            .filter_map(|o| match o.result {
                Ok(crate::gameconfig::FileChange::Patched(n)) => Some(n),
                _ => None,
            })
            .sum();
        let detail = if changed == 0 {
            "already applied".to_string()
        } else {
            format!("{changed} value(s) set across {} file(s)", outcomes.len())
        };
        let result = config_step_result(&outcomes, &found.unreadable, detail);
        self.oneclick.steps.push((STEP.into(), result));
        // Keep the detailed per-file view below in sync with what just ran.
        self.gameconfig.outcomes = outcomes;
        self.gameconfig.last_action = Some("apply");
    }

    #[cfg(windows)]
    fn one_click_windowed_optimizations(&mut self) {
        let step = crate::winsettings::WINDOWED_OPT_LABEL.to_string();
        match crate::winsettings::enable_windowed_optimizations_recording_undo() {
            Ok(true) => self.oneclick.steps.push((step, Ok("enabled".into()))),
            Ok(false) => self
                .oneclick
                .steps
                .push((step, Ok("already enabled".into()))),
            Err(e) => self.oneclick.steps.push((step, Err(e))),
        }
    }

    // --------------------------------------------------------------- Game path
    pub(crate) fn game_path_section(&mut self, ui: &mut egui::Ui) {
        if !cfg!(windows) {
            ui.label(
                RichText::new(
                    "Automatic BDO detection is only available on Windows. Use Browse… to point at the launcher.",
                )
                .weak()
                .size(12.0),
            );
        }

        let install_labels: Vec<String> = self
            .optimize
            .installs
            .iter()
            .map(|p| p.display().to_string())
            .collect();

        if install_labels.is_empty() {
            ui.label(RichText::new("No install auto-detected.").italics().weak());
        } else if install_labels.len() == 1 {
            ui.label(&install_labels[0]);
        } else {
            let mut sel = self.optimize.selected_install.min(install_labels.len() - 1);
            egui::ComboBox::from_label("Detected installs")
                .selected_text(install_labels[sel].clone())
                .show_ui(ui, |ui| {
                    for (i, label) in install_labels.iter().enumerate() {
                        ui.selectable_value(&mut sel, i, label);
                    }
                });
            self.optimize.selected_install = sel;
        }

        ui.horizontal(|ui| {
            if ui.button("Browse…").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Select BlackDesertLauncher.exe")
                    .add_filter("Executable", &["exe"])
                    .pick_file()
                {
                    self.optimize.manual_launcher = Some(path);
                }
            }
            #[cfg(windows)]
            if ui
                .button("Re-detect")
                .on_hover_text("Re-scan common paths, Steam libraries, and the uninstall registry.")
                .clicked()
            {
                self.optimize.installs = bdo_launch::find_bdo_install();
                self.optimize.selected_install = 0;
            }
            if let Some(m) = &self.optimize.manual_launcher {
                ui.label(
                    RichText::new(format!("Manual: {}", m.display()))
                        .monospace()
                        .size(12.0),
                );
            }
        });

        match self.optimize.launcher_path() {
            Some(p) => {
                ui.label(
                    RichText::new(format!("Launcher: {}", p.display()))
                        .monospace()
                        .size(12.0),
                );
            }
            None => {
                ui.label(
                    RichText::new(
                        "No launcher selected — pick BlackDesertLauncher.exe with Browse….",
                    )
                    .color(WARN)
                    .size(12.0),
                );
            }
        }
    }

    // --------------------------------------------------------------- Mask entry
    pub(crate) fn mask_section(&mut self, ui: &mut egui::Ui) {
        let Some(detection) = &self.detection else {
            return;
        };
        let recommendation = &detection.recommendation;
        ui.horizontal(|ui| {
            if let Some(mask) = &recommendation.mask_hex {
                if ui
                    .button("Use recommended mask")
                    .on_hover_text(format!("Set the affinity mask to 0x{mask}"))
                    .clicked()
                {
                    self.optimize.mask_input = mask.clone();
                    self.optimize.last_verify_at = None;
                }
                ui.label(
                    RichText::new(format!("0x{mask} for {}", detection.cpu.model))
                        .color(OK_GREEN)
                        .strong(),
                );
            } else {
                ui.add_enabled(false, egui::Button::new("No exact recommendation"));
            }
        });
        ui.label(RichText::new(&recommendation.explanation).size(12.0).weak());

        // The mask the user is about to apply, drawn on the actual CPU.
        if let Ok(cores) = bdo_hw::mask_to_cores(&self.optimize.mask_input) {
            if !cores.is_empty() && cores.iter().all(|c| *c < detection.cpu.logical_cores) {
                ui.add_space(6.0);
                crate::theme::core_map(ui, &detection.cpu, &cores);
                ui.add_space(6.0);
            }
        }

        ui.horizontal(|ui| {
            ui.label("Current mask:");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.optimize.mask_input)
                        .desired_width(120.0)
                        .font(egui::TextStyle::Monospace),
                )
                .changed()
            {
                self.optimize.last_verify_at = None;
            }
            ui.checkbox(&mut self.optimize.steam, "Steam version (-steam)");
        });

        let logical = detection.cpu.logical_cores;
        let rows = available_masks(recommendation, logical);
        egui::CollapsingHeader::new("Advanced: choose a different supported mask").show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "{} supported BDO masks fit this CPU's {logical} logical processors.",
                    rows.len()
                ))
                .size(12.0)
                .weak(),
            );
            egui::ScrollArea::vertical()
                .id_salt("affinity_mask_table_scroll")
                .max_height(260.0)
                .show(ui, |ui| {
                    egui::Grid::new("affinity_mask_table")
                        .num_columns(5)
                        .striped(true)
                        .spacing([16.0, 5.0])
                        .show(ui, |ui| {
                            for heading in ["", "Mask", "Logical cores", "CPU profile", ""] {
                                ui.label(RichText::new(heading).strong());
                            }
                            ui.end_row();

                            for (mask, profile, recommended) in rows {
                                if recommended {
                                    ui.label(RichText::new("Recommended").color(OK_GREEN).strong());
                                } else {
                                    ui.label("");
                                }
                                ui.monospace(format!("0x{mask}"));
                                let cores = bdo_launch::parse_mask_hex(&mask)
                                    .map(bdo_launch::mask_to_cores)
                                    .unwrap_or_default();
                                ui.label(format::cores(&cores));
                                ui.label(profile);

                                let selected = self.optimize.mask_input.eq_ignore_ascii_case(&mask);
                                if ui
                                    .add_enabled(
                                        !selected,
                                        egui::Button::new(if selected {
                                            "Selected"
                                        } else {
                                            "Use"
                                        }),
                                    )
                                    .clicked()
                                {
                                    self.optimize.mask_input = mask;
                                    self.optimize.last_verify_at = None;
                                }
                                ui.end_row();
                            }
                        });
                });
        });

        match bdo_launch::parse_mask_hex(&self.optimize.mask_input) {
            Ok(mask) => {
                let cores = bdo_launch::mask_to_cores(mask);
                match bdo_launch::validate_mask(mask, Some(logical)) {
                    Ok(()) => {
                        ui.label(
                            RichText::new(format!("Selected cores: {}", format::cores(&cores)))
                                .color(OK_GREEN),
                        );
                    }
                    Err(e) => {
                        ui.label(
                            RichText::new(format!(
                                "Selected cores: {} - but {}",
                                format::cores(&cores),
                                e
                            ))
                            .color(WARN),
                        );
                    }
                }
            }
            Err(e) => {
                ui.label(RichText::new(format!("Invalid mask: {e}")).color(ERR));
            }
        }
    }

    // ----------------------------------------------------------------- Actions
    pub(crate) fn actions_section(&mut self, ui: &mut egui::Ui) {
        if !cfg!(windows) {
            ui.label(
                RichText::new(
                    "Creating the optimized shortcut and launching with affinity are Windows-only \
                     (Black Desert Online runs only on Windows).",
                )
                .color(WARN),
            );
            return;
        }

        #[cfg(windows)]
        {
            let launcher = self.optimize.launcher_path();
            let mask_hex = self.optimize.mask_input.clone();
            let steam = self.optimize.steam;
            // A mask the CPU cannot satisfy must gate these too, not just the
            // launcher path: otherwise the shortcut is written with an affinity
            // `start` will refuse, and Launch Now walks into the failing Windows
            // call. The section above already says the mask is out of range —
            // the buttons should not disagree with it.
            let logical = self.detection.as_ref().map(|d| d.cpu.logical_cores);
            let mask_ok = bdo_launch::parse_mask_hex(&mask_hex)
                .and_then(|mask| bdo_launch::validate_mask(mask, logical))
                .is_ok();
            let has_launcher = launcher.as_ref().map(|p| p.exists()).unwrap_or(false);
            let ready = has_launcher && mask_ok;
            // Both buttons elevate, so both carry the same consent the Apply
            // screen above collected. Neither is disabled on its account: the
            // refusal comes back as a message naming the path, which is more
            // use than a greyed-out button with nothing to read.
            let consent = self.elevation_consent();

            ui.horizontal(|ui| {
                if ui
                    .add_enabled(ready, egui::Button::new("Create Optimized Shortcut"))
                    .clicked()
                {
                    self.optimize.shortcut_result = Some(win_actions::create_shortcut(
                        launcher.clone(),
                        &mask_hex,
                        steam,
                        consent,
                    ));
                }
                if ui
                    .add_enabled(ready, egui::Button::new("Launch Now with Affinity"))
                    .clicked()
                {
                    self.optimize.launch_result = Some(win_actions::launch(
                        launcher.clone(),
                        &mask_hex,
                        steam,
                        consent,
                    ));
                    self.optimize.last_verify_at = None;
                }
            });

            if !has_launcher {
                ui.label(
                    RichText::new("Select a valid launcher path above to enable these actions.")
                        .size(12.0)
                        .weak(),
                );
            } else if !mask_ok {
                ui.label(
                    RichText::new(
                        "Fix the affinity mask above to enable these actions — this one does \
                         not fit this CPU.",
                    )
                    .size(12.0)
                    .color(WARN),
                );
            }

            if let Some(res) = &self.optimize.shortcut_result {
                match res {
                    Ok(path) => ui.label(
                        RichText::new(format!("✔ Shortcut created: {}", path.display()))
                            .color(OK_GREEN),
                    ),
                    Err(e) => ui.label(RichText::new(format!("Shortcut failed: {e}")).color(ERR)),
                };
            }
            if let Some(res) = &self.optimize.launch_result {
                use bdo_launch::{LaunchError, LaunchMethod};
                match res {
                    Ok(LaunchMethod::Direct { pid }) => ui.label(
                        RichText::new(format!(
                            "✔ Launched directly (launcher PID {pid}). The game inherits the mask."
                        ))
                        .color(OK_GREEN)
                        .strong(),
                    ),
                    Ok(LaunchMethod::ElevatedShell) => ui.label(
                        RichText::new(
                            "✔ Launch requested via elevated shell (UAC). Once the launcher \
                             starts, the game inherits the mask.",
                        )
                        .color(OK_GREEN)
                        .strong(),
                    ),
                    Err(LaunchError::Cancelled) => ui.label(
                        RichText::new("Launch cancelled at the UAC prompt.")
                            .color(WARN)
                            .strong(),
                    ),
                    Err(e) => ui.label(
                        RichText::new(format!("Launch failed: {e}"))
                            .color(ERR)
                            .strong()
                            .size(14.0),
                    ),
                };
            }
        }
    }

    // ------------------------------------------------------ AMD driver settings
    /// The guide's Radeon advice as manual steps. Shown only on Windows hosts
    /// with an AMD GPU.
    ///
    /// Manual on purpose: AMD's per-game profiles live in a proprietary blob
    /// that Adrenalin overwrites at will, and AMD's supported SDK (ADLX) can
    /// only change *global* GPU settings — every game, not just BDO. There is
    /// no safe per-game write path for an external app, so unlike the NVIDIA
    /// side this stays a walkthrough instead of a button.
    pub(crate) fn amd_section(&mut self, ui: &mut egui::Ui) {
        if !cfg!(windows) {
            return;
        }
        // Only when Radeon is what BDO will run on: an NVIDIA card alongside an
        // AMD iGPU (the common Ryzen APU + GeForce build) gets the automated
        // NVIDIA profile instead, and this walkthrough would be noise.
        let amd_only = self.detection.as_ref().is_some_and(|d| {
            d.gpus.iter().any(|g| g.vendor == bdo_hw::GpuVendor::Amd)
                && !d.gpus.iter().any(|g| g.vendor == bdo_hw::GpuVendor::Nvidia)
        });
        if !amd_only {
            return;
        }

        ui.label(
            RichText::new(
                "The guide's driver tweak for Radeon is two switches in one screen. AMD \
                 offers no safe way for an app to write a per-game profile (Adrenalin owns \
                 and overwrites them), so these two are set by hand:",
            )
            .size(12.0)
            .weak(),
        );
        for step in [
            "1.  Open AMD Software: Adrenalin Edition (right-click the desktop).",
            "2.  Gaming → Games → Black Desert. If it is not listed, add \
             BlackDesert64.exe via the ⋯ menu → Add A Game.",
            "3.  Enhanced Sync: On.",
            "4.  Wait for Vertical Refresh: Always Off.",
        ] {
            ui.label(RichText::new(step).size(12.0));
        }
        ui.label(
            RichText::new(
                "Leave injection-based extras (e.g. the retired Anti-Lag+) alone — BDO runs \
                 an anti-cheat. The original driver-level Anti-Lag is safe if you want to \
                 try it.",
            )
            .size(12.0)
            .weak(),
        );
    }

    // ---------------------------------------------------- NVIDIA driver profile
    /// The guide's NVIDIA per-game profile tweaks, applied through the bundled
    /// Profile Inspector. Hidden entirely on non-Windows and non-NVIDIA hosts.
    pub(crate) fn nvidia_section(&mut self, ui: &mut egui::Ui) {
        if !cfg!(windows) {
            return;
        }
        let (has_nvidia, physical_cores) = match &self.detection {
            Some(d) => (
                d.gpus.iter().any(|g| g.vendor == bdo_hw::GpuVendor::Nvidia),
                d.cpu.physical_cores,
            ),
            None => return,
        };
        if !has_nvidia {
            // A restore path may already hold the lock; nothing will start, so
            // release it here rather than leaving it held for the session.
            self.video.driver_lock = None;
            return;
        }

        ui.label(
            RichText::new(
                "Writes only the driver's per-game \"Black Desert\" profile using the bundled \
                 NVIDIA Profile Inspector (merge import). Other profile settings — G-Sync \
                 included — and all global driver settings stay untouched. Every apply is \
                 verified against the driver database afterwards.",
            )
            .size(12.0)
            .weak(),
        );

        if !self.video.inspector_resolved {
            self.video.inspector_resolved = true;
            self.video.inspector = crate::video::resolve();
        }

        let threaded = if physical_cores >= 6 {
            "On (6+ cores)"
        } else {
            "Off (guide rule for older quad-cores)"
        };
        ui.label(
            RichText::new(format!(
                "Applies: Threaded optimization {threaded} · Ansel Off · Power management Adaptive{}",
                if self.video.ull {
                    " · Ultra Low Latency On"
                } else {
                    ""
                }
            ))
            .size(12.0),
        );
        // The running job captured this value at start; letting it change
        // mid-run would make the result message describe a different profile
        // than the one actually imported.
        #[cfg(windows)]
        let ull_locked = self.video.worker.is_some();
        #[cfg(not(windows))]
        let ull_locked = false;
        ui.add_enabled_ui(!ull_locked, |ui| {
            ui.checkbox(
                &mut self.video.ull,
                "Also enable Ultra Low Latency (guide: test whether your CPU handles the overhead)",
            );
        });

        #[cfg(windows)]
        {
            // Profile Inspector's manifest is requireAdministrator, so spawning
            // it silently only works from an elevated app (same relaunch flow
            // the Benchmark tab uses).
            if !self.benchmark.elevated {
                ui.label(
                    RichText::new(
                        "Driver-profile changes need administrator rights. Restart the app as \
                         administrator to enable these actions.",
                    )
                    .color(WARN)
                    .size(12.0),
                );
                self.relaunch_admin_button(ui);
                return;
            }

            // The worker is drained centrally by `poll_driver_worker`; this
            // section only displays the in-flight state.
            if let Some(worker) = &self.video.worker {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(if worker.label == "apply" {
                        "Applying and verifying the driver profile…"
                    } else {
                        "Restoring previous driver settings…"
                    });
                });
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }

            let busy = self.video.worker.is_some();
            match self.video.inspector.clone() {
                Some(exe) => {
                    let restorable = crate::video::has_restore_record();
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!busy, egui::Button::new("Apply guide profile"))
                            .clicked()
                        {
                            let settings =
                                crate::video::guide_settings(physical_cores, self.video.ull);
                            match crate::video::DriverLock::acquire() {
                                Ok(lock) => self.video.driver_lock = Some(lock),
                                Err(e) => {
                                    self.video.last = Some(Err(e));
                                    return;
                                }
                            }
                            self.video.last = None;
                            self.video.worker =
                                Some(crate::video::worker::start(exe.clone(), settings, "apply"));
                        }
                        // Nothing recorded means this app has no evidence it
                        // ever wrote the profile, and "restore" would then be a
                        // guess at someone else's settings — so there is
                        // nothing to offer.
                        if ui
                            .add_enabled(
                                !busy && restorable,
                                egui::Button::new("Restore previous settings"),
                            )
                            .on_hover_text(if restorable {
                                "Restores the exact values present before this app changed the \
                                 profile."
                            } else {
                                "Nothing to restore — this app has no record of changing the \
                                 driver profile on this machine."
                            })
                            .clicked()
                        {
                            // Take the machine-wide lock *before* deciding what
                            // to restore, and re-read the record under it: the
                            // `applied` list above was read unlocked to size
                            // the button, and another instance could have
                            // changed the profile since. The lock is released
                            // by `poll_driver_worker`, which also clears the
                            // record — but only once the restore verifies, so a
                            // failed one stays retryable.
                            match crate::video::DriverLock::acquire() {
                                Ok(lock) => self.video.driver_lock = Some(lock),
                                Err(e) => {
                                    self.video.last = Some(Err(e));
                                    return;
                                }
                            }
                            let applied = crate::video::recorded_applied();
                            let settings = crate::video::restore_settings(&applied);
                            if !crate::video::has_restore_record() {
                                self.video.last = Some(Ok(
                                    "nothing to restore — no record of this app changing the \
                                     profile"
                                        .to_string(),
                                ));
                                self.video.driver_lock = None;
                                return;
                            }
                            self.video.last = None;
                            self.video.worker =
                                Some(crate::video::worker::start(exe, settings, "restore"));
                        }
                    });
                }
                None => {
                    let locations = crate::video::expected_locations();
                    ui.label(
                        RichText::new(format!(
                            "{} not found — expected {} or {}.",
                            crate::video::INSPECTOR_EXE,
                            locations[0],
                            locations[1]
                        ))
                        .color(WARN),
                    );
                }
            }

            if let Some(result) = &self.video.last {
                match result {
                    Ok(msg) => ui.label(RichText::new(format!("✔ {msg}")).color(OK_GREEN)),
                    Err(e) => ui.label(
                        RichText::new(format!("Driver profile action failed: {e}")).color(ERR),
                    ),
                };
            }
        }
    }

    // ------------------------------------------------------- Game config files
    /// The guide's `GameOption.txt` / `gamevariable.xml` edits (PostFilter and
    /// Tessellation off), with one-time backups and a restore button.
    pub(crate) fn gameconfig_section(&mut self, ui: &mut egui::Ui) {
        if !cfg!(windows) {
            return;
        }
        ui.label(
            RichText::new(
                "Applies the guide's settings in GameOption.txt and every UserCache \
                 gamevariable.xml. The original of each file is backed up next to it the first \
                 time it is changed.",
            )
            .size(12.0)
            .weak(),
        );
        // Spell out every setting that gets written. Naming only the two most
        // famous ones while quietly changing four more is not consent, and a
        // couple of these (low-power mode, far-effect culling) are visible
        // changes someone might not want.
        ui.add_space(2.0);
        for (setting, effect) in [
            (
                "PostFilter",
                "off — removes the forced post-process sharpening",
            ),
            (
                "Tessellation",
                "off — the FPS gain the guide notes on High and above",
            ),
            (
                "Auto Frame Optimization",
                "off — the guide says it cancels out the settings below it",
            ),
            (
                "Low power mode",
                "off — the guide calls this one a big deal",
            ),
            (
                "Remove faraway effects",
                "on — culls distant particle effects",
            ),
        ] {
            ui.label(
                RichText::new(format!("• {setting}: {effect}"))
                    .size(12.0)
                    .weak(),
            );
        }
        // The guide calls this out explicitly, and it is the one way these edits
        // silently revert — worth saying where the button is, not just in a
        // readme the user will not have open while playing.
        ui.label(
            RichText::new(
                "Note: switching on the in-game Display Filter setting undoes these edits.",
            )
            .size(12.0)
            .color(WARN),
        );

        let Some(root) = crate::gameconfig::config_root() else {
            ui.label(RichText::new("Documents folder not found.").color(WARN));
            return;
        };
        let found = crate::gameconfig::discover(&root);
        // Anything the scan could not account for means the sweep is
        // incomplete — say so rather than letting a reduced file count read as
        // "all done". Each entry already describes itself; wrapping them in a
        // "directory" sentence would mislabel per-file problems.
        if !found.unreadable.is_empty() {
            ui.label(
                RichText::new("Some paths were skipped, so this sweep is incomplete:")
                    .color(WARN)
                    .size(12.0),
            );
            for problem in &found.unreadable {
                ui.label(RichText::new(format!("• {problem}")).color(WARN).size(12.0));
            }
        }
        if found.files.is_empty() {
            ui.label(
                RichText::new(format!(
                    "No BDO config files found under {}. Start the game once so it creates them.",
                    root.display()
                ))
                .weak()
                .size(12.0),
            );
            return;
        }
        ui.label(
            RichText::new(format!(
                "{} file(s) found under {}",
                found.files.len(),
                root.display()
            ))
            .size(12.0)
            .weak(),
        );

        let files = found.files.clone();
        ui.horizontal(|ui| {
            if ui.button("Set PostFilter & Tessellation to 0").clicked() {
                self.run_gameconfig(&root, &files, "apply");
            }
            if ui.button("Restore from backup").clicked() {
                self.run_gameconfig(&root, &files, "restore");
            }
        });

        if let Some(msg) = &self.gameconfig.blocked {
            ui.label(RichText::new(msg.as_str()).color(WARN).strong());
        }
        for outcome in &self.gameconfig.outcomes {
            use crate::gameconfig::FileChange;
            let name = outcome
                .path
                .strip_prefix(&root)
                .unwrap_or(&outcome.path)
                .display();
            match &outcome.result {
                Ok(FileChange::Patched(n)) => ui.label(
                    RichText::new(format!("✔ {name}: {n} value(s) set to guide defaults"))
                        .color(OK_GREEN)
                        .size(12.0),
                ),
                Ok(FileChange::AlreadyOptimized) => {
                    ui.label(RichText::new(format!("• {name}: already optimized")).size(12.0))
                }
                Ok(FileChange::NothingRecognized) => ui.label(
                    RichText::new(format!(
                        "! {name}: no PostFilter/Tessellation settings recognized — left unchanged"
                    ))
                    .color(WARN)
                    .size(12.0),
                ),
                Ok(FileChange::Restored) => ui.label(
                    RichText::new(format!("✔ {name}: restored original"))
                        .color(OK_GREEN)
                        .size(12.0),
                ),
                Ok(FileChange::NoBackup) => {
                    ui.label(RichText::new(format!("• {name}: no backup to restore")).size(12.0))
                }
                Ok(FileChange::Skipped) => ui.label(
                    RichText::new(format!("! {name}: skipped — BDO started mid-run"))
                        .color(WARN)
                        .size(12.0),
                ),
                Err(e) => ui.label(
                    RichText::new(format!("✘ {name}: {e}"))
                        .color(ERR)
                        .size(12.0),
                ),
            };
        }
    }

    /// Run a config-file action, refusing while BDO is running (the game
    /// rewrites these files on exit, so an edit would be lost or race).
    fn run_gameconfig(
        &mut self,
        root: &std::path::Path,
        files: &[std::path::PathBuf],
        action: &'static str,
    ) {
        self.gameconfig.blocked = None;
        // Stale results from an earlier click must not survive next to a fresh
        // warning — they would read as if this click had succeeded.
        self.gameconfig.outcomes.clear();
        self.gameconfig.last_action = None;

        let game_absent = || bdo_bench::is_process_running(bdo_launch::GAME_EXE).is_none();
        if !game_absent() {
            self.gameconfig.blocked = Some(
                "BDO is running — close the game first. It rewrites these files on exit, \
                 which would undo the change."
                    .to_string(),
            );
            return;
        }
        // The guard is re-checked before each file, so a launch mid-batch stops
        // the run instead of writing behind the game's back.
        self.gameconfig.outcomes = if action == "apply" {
            crate::gameconfig::apply_files(root, files, &game_absent)
        } else {
            crate::gameconfig::restore_files(root, files, &game_absent)
        };
        if self
            .gameconfig
            .outcomes
            .iter()
            .any(|o| matches!(o.result, Ok(crate::gameconfig::FileChange::Skipped)))
        {
            self.gameconfig.blocked = Some(
                "BDO launched while files were being processed — the run stopped early. \
                 Close the game and click again."
                    .to_string(),
            );
        }
        self.gameconfig.last_action = Some(action);
    }

    // ------------------------------------------------------------------ Verify
    pub(crate) fn verify_section(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "The app checks the running game every second. This is read-only; the game inherits the mask at launch.",
            )
            .size(12.0)
            .weak(),
        );

        if !cfg!(windows) {
            ui.label(RichText::new("Verification is Windows-only.").color(WARN));
            return;
        }

        #[cfg(windows)]
        {
            self.poll_verification(ui.ctx());

            if let Some(outcome) = &self.optimize.verify {
                match outcome {
                    VerifyOutcome::NotRunning => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Watching for BlackDesert64.exe...");
                        });
                    }
                    VerifyOutcome::Match { mask } => {
                        ui.label(
                            RichText::new(format!(
                                "Verified: running mask 0x{mask:x} matches the selected mask.",
                            ))
                            .color(OK_GREEN)
                            .strong(),
                        );
                    }
                    VerifyOutcome::Mismatch { actual, expected } => {
                        ui.label(
                            RichText::new(format!(
                                "Mismatch: running mask 0x{actual:x}, selected mask 0x{expected:x}.",
                            ))
                            .color(WARN)
                            .strong(),
                        );
                    }
                    VerifyOutcome::BadExpected(e) => {
                        ui.label(
                            RichText::new(format!("Selected mask is invalid: {e}")).color(ERR),
                        );
                    }
                    VerifyOutcome::Error(e) => {
                        ui.label(RichText::new(format!("Verification error: {e}")).color(ERR));
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
mod win_actions {
    use std::path::PathBuf;

    use bdo_launch::{parse_mask_hex, ElevationConsent, ShortcutOptions, GAME_EXE};

    use crate::app::VerifyOutcome;

    pub fn create_shortcut(
        launcher: Option<PathBuf>,
        mask_hex: &str,
        steam: bool,
        consent: ElevationConsent,
    ) -> Result<PathBuf, String> {
        let launcher = launcher.ok_or_else(|| "no launcher path selected".to_string())?;
        let mut opts = ShortcutOptions::new(launcher, mask_hex.to_string());
        opts.steam = steam;
        opts.consent = consent;
        bdo_launch::create_shortcut(opts).map_err(|e| e.to_string())
    }

    /// Read-only: the default desktop shortcut already carries exactly this
    /// launcher, mask and Steam flag.
    pub fn shortcut_up_to_date(launcher: Option<PathBuf>, mask_hex: &str, steam: bool) -> bool {
        let Some(launcher) = launcher else {
            return false;
        };
        let mut opts = ShortcutOptions::new(launcher, mask_hex.to_string());
        opts.steam = steam;
        // Only the file about to be written: a look-alike elsewhere on the
        // desktop must not stop this one from being checked and replaced.
        opts.destination = bdo_launch::default_desktop_path().ok();
        opts.destination.is_some() && bdo_launch::shortcut_matches(&opts)
    }

    pub fn launch(
        launcher: Option<PathBuf>,
        mask_hex: &str,
        steam: bool,
        consent: ElevationConsent,
    ) -> Result<bdo_launch::LaunchMethod, bdo_launch::LaunchError> {
        let launcher = launcher
            .ok_or_else(|| bdo_launch::LaunchError::Os("no launcher path selected".into()))?;
        let mask = parse_mask_hex(mask_hex)?;
        bdo_launch::launch_with_affinity(&launcher, mask, steam, consent)
    }

    /// Verify the running game's mask and report which process it came from.
    ///
    /// Both come out of one lookup: scanning for the mask and then scanning
    /// again for the pid leaves a gap in which the game can exit and restart,
    /// after which a capture would bind to the new instance while carrying the
    /// old one's mask as trusted provenance.
    pub fn verify(expected_hex: &str) -> (VerifyOutcome, Option<u32>) {
        let expected = match parse_mask_hex(expected_hex) {
            Ok(m) => m,
            Err(e) => return (VerifyOutcome::BadExpected(e.to_string()), None),
        };
        match bdo_launch::read_process_affinity_with_pid(GAME_EXE) {
            Ok(None) => (VerifyOutcome::NotRunning, None),
            Ok(Some(affinity)) => {
                let actual = affinity.process_mask;
                let outcome = if actual == expected {
                    VerifyOutcome::Match { mask: actual }
                } else {
                    VerifyOutcome::Mismatch { actual, expected }
                };
                (outcome, Some(affinity.pid))
            }
            Err(e) => (VerifyOutcome::Error(e.to_string()), None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_table_keeps_recommendation_first_and_filters_for_cpu() {
        let recommendation = bdo_hw::Recommendation {
            mask_hex: Some("555".to_string()),
            cores: vec![0, 2, 4, 6, 8, 10],
            alternates: vec!["554".to_string()],
            explanation: String::new(),
            topology_confirmed: None,
        };

        let rows = available_masks(&recommendation, 12);

        assert_eq!(rows.first().map(|row| row.0.as_str()), Some("555"));
        assert!(rows.first().is_some_and(|row| row.2));
        assert!(rows.iter().any(|row| row.0 == "554"));
        assert!(!rows.iter().any(|row| row.0 == "AAA0"));
        assert_eq!(rows.iter().filter(|row| row.0 == "555").count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn automatic_verification_runs_every_three_seconds() {
        let now = std::time::Instant::now();

        assert!(verification_due(None, now));
        assert!(!verification_due(
            Some(now),
            now + std::time::Duration::from_millis(2_999)
        ));
        assert!(verification_due(
            Some(now),
            now + std::time::Duration::from_secs(3)
        ));
    }
}
