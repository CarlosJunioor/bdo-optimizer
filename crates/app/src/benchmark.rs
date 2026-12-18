//! FPS test: is a setting worth it? The duel on top, then capture controls + state machine, saved-session table, and a
//! grouped-bar comparison chart.

use std::time::{SystemTime, UNIX_EPOCH};

use egui::{Color32, RichText};
use egui_phosphor::regular as icons;
use egui_plot::{Bar, BarChart, Legend, Line, Plot};

use bdo_bench::{
    gain_verdict, GainVerdict, Metrics, SessionRole, SessionStore, MIN_MEANINGFUL_DELTA_FPS,
    MIN_MEANINGFUL_DELTA_PERCENT,
};

use crate::app::{App, CaptureStatus, VerifyOutcome};
use crate::capture::{CaptureParams, CaptureWorker};
use crate::{format, presentmon};

const OK_GREEN: Color32 = crate::theme::OK;
const WARN: Color32 = crate::theme::WARN;
const ERR: Color32 = crate::theme::ERR;

/// Change in average FPS below which two runs say nothing. Two back-to-back runs
/// of the same setup in the same spot already differ by several percent.
const NOISE_PERCENT: f64 = 6.0;

const COL_AVG: Color32 = crate::theme::CHART_1;
const COL_P1: Color32 = crate::theme::CHART_2;
const COL_INTEGRAL: Color32 = crate::theme::CHART_3;

impl App {
    pub(crate) fn benchmark_ui(&mut self, ui: &mut egui::Ui) {
        use crate::theme::{fold, section_card, title};

        ui.label(title("Is it worth it?", 30.0));
        ui.label(RichText::new(format!("{}  CPU cores", icons::CPU)).color(crate::theme::INK_2));
        ui.add_space(10.0);
        self.poll_verification(ui.ctx());
        self.duel_ui(ui);
        ui.add_space(4.0);
        self.numbers_ui(ui);
        self.driver_change_ui(ui);

        // Elevating into a *different* account moves the session store to that
        // account's AppData, so a capture would save where the player never
        // looks. Saved runs stay visible: they are read-only and still useful.
        #[cfg(windows)]
        let wrong_account = crate::relaunch::elevated_into_another_account();
        #[cfg(not(windows))]
        let wrong_account: Option<String> = None;
        if let Some(origin) = wrong_account {
            section_card(ui, icons::WARNING, "Wrong Windows account", |ui| {
                ui.label(
                    RichText::new(format!(
                        "You started this from {origin}. Recording is off here, because the runs \
                         would be saved to the other account."
                    ))
                    .color(WARN),
                );
            });
        } else {
            section_card(ui, icons::RECORD, "Record", |ui| self.capture_section(ui));
        }
        section_card(ui, icons::ROWS, "All runs", |ui| self.sessions_section(ui));
        fold(ui, icons::CHART_BAR, "Compare two runs", |ui| {
            self.comparison_section(ui)
        });
    }

    /// Newest trustworthy run of each kind, as an index into `sessions`.
    fn newest_run(&self, role: SessionRole) -> Option<usize> {
        // `sessions` is newest first.
        self.benchmark
            .sessions
            .iter()
            .position(|session| session.role == role && session.affinity_verified())
    }

    // ------------------------------------------------------------------ Duel
    /// Without against with, and one word on whether it matters.
    fn duel_ui(&self, ui: &mut egui::Ui) {
        use crate::theme::{self, title};

        let recording = self.benchmark.worker.is_some();
        let sides = [
            (
                SessionRole::Baseline,
                "Without",
                icons::X,
                recording && self.benchmark.baseline_capture,
            ),
            (
                SessionRole::Optimized,
                "With",
                icons::CHECK,
                recording && !self.benchmark.baseline_capture,
            ),
        ]
        .map(|(role, label, icon, live)| {
            let run = self.newest_run(role).and_then(|index| {
                let at = crate::status::parse_time(&self.benchmark.sessions[index].timestamp);
                Some((self.benchmark.metrics.get(index)?.as_ref()?, at))
            });
            (label, icon, live, run)
        });
        let verdict = match (
            self.newest_run(SessionRole::Baseline),
            self.newest_run(SessionRole::Optimized),
        ) {
            (Some(a), Some(b)) if !recording => self.duel_verdict(a, b),
            _ => None,
        };

        egui::Frame::new()
            .fill(theme::CARD)
            .stroke(egui::Stroke::new(1.0, theme::STROKE))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(16, 22))
            .show(ui, |ui| {
                ui.columns(3, |columns| {
                    for (column, (label, icon, live, run)) in [0, 2].into_iter().zip(sides) {
                        columns[column].vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            let (head, color) = if live {
                                (format!("{}  Recording", icons::RECORD), ERR)
                            } else {
                                (format!("{icon}  {label}"), theme::INK_2)
                            };
                            ui.label(RichText::new(head).color(color));
                            let live_stats = self.benchmark.live.as_ref().filter(|_| live);
                            let numbers = live_stats.map(|l| (l.avg_fps, l.p1_low_fps)).or(run
                                .filter(|_| !live)
                                .map(|(m, _)| (m.avg_fps, m.p1_low_fps)));
                            match numbers {
                                Some((avg, low)) => {
                                    ui.label(title(&format!("{avg:.0}"), 104.0));
                                    ui.label(
                                        RichText::new(format!("FPS     1% low {low:.0}"))
                                            .color(theme::INK_2),
                                    );
                                    if let Some((_, Some(at))) = run.filter(|_| !live) {
                                        let day = crate::status::day(at, crate::status::now());
                                        ui.label(RichText::new(day).size(14.0).color(theme::INK_3));
                                    }
                                }
                                None => {
                                    ui.label(title("--", 104.0).color(theme::STROKE_2));
                                    ui.label(RichText::new("Not tested").color(theme::INK_2));
                                }
                            }
                        });
                    }
                    columns[1].vertical_centered(|ui| {
                        ui.add_space(48.0);
                        match verdict {
                            Some((percent, word, color)) => {
                                if let Some(percent) = percent {
                                    ui.label(title(&format!("{percent:+.0}%"), 52.0).color(color));
                                }
                                ui.label(title(word, 24.0).color(color));
                            }
                            None => {
                                ui.label(RichText::new(icons::CPU).size(48.0).color(theme::INK_3));
                            }
                        }
                    });
                });
            });
    }

    /// What the last driver update did to FPS, from runs on either side of it.
    fn driver_change_ui(&self, ui: &mut egui::Ui) {
        use crate::theme::{self, title};

        let Some((a, b)) = driver_pair(&self.benchmark.sessions) else {
            return;
        };
        let runs = &self.benchmark.sessions;
        let metrics = |i: usize| self.benchmark.metrics.get(i).and_then(Option::as_ref);
        let (Some(before), Some(after)) = (metrics(a), metrics(b)) else {
            return;
        };
        let Some(percent) = comparison_delta(before.avg_fps, after.avg_fps).1 else {
            return;
        };
        let (word, color) = if before.low_confidence || after.low_confidence {
            ("Too short to tell", WARN)
        } else if percent.abs() < NOISE_PERCENT {
            ("No clear difference", theme::INK_2)
        } else if percent > 0.0 {
            ("Better", OK_GREEN)
        } else {
            ("Worse", ERR)
        };
        theme::section_card(ui, icons::GRAPHICS_CARD, "Driver update", |ui| {
            let version = |i: usize| runs[i].gpu_driver.as_deref().unwrap_or("?");
            ui.horizontal(|ui| {
                ui.label(title(&format!("{percent:+.0}%  {word}"), 24.0).color(color));
                ui.label(
                    RichText::new(format!(
                        "{} at {:.0} FPS, {} at {:.0} FPS",
                        version(a),
                        before.avg_fps,
                        version(b),
                        after.avg_fps
                    ))
                    .color(theme::INK_2),
                )
                .on_hover_text("A game update between the two runs counts here too");
            });
        });
    }

    /// Every number of the two newest runs side by side, and FPS over time.
    fn numbers_ui(&self, ui: &mut egui::Ui) {
        use crate::theme::{self, title};

        let runs = [SessionRole::Baseline, SessionRole::Optimized].map(|role| {
            let index = self.newest_run(role)?;
            let metrics = self.benchmark.metrics.get(index)?.as_ref()?;
            Some((&self.benchmark.sessions[index], metrics))
        });
        if self.benchmark.worker.is_some() || runs.iter().all(Option::is_none) {
            return;
        }
        theme::section_card(ui, icons::CHART_LINE, "All numbers", |ui| {
            let sides = [("Without", COL_AVG), ("With", COL_P1)];
            ui.spacing_mut().interact_size.y = 24.0;
            ui.columns(4, |columns| {
                let cell = |ui: &mut egui::Ui, text: String, color| {
                    ui.label(RichText::new(text).size(17.0).color(color));
                };
                columns[0].label(" ");
                for (column, (name, color)) in [1, 2].into_iter().zip(sides) {
                    columns[column].label(title(name, 17.0).color(color));
                }
                columns[3].label(title("Change", 17.0));
                type Stat = fn(&Metrics) -> f64;
                type Text = fn(&Metrics) -> String;
                let fps: [(&str, Stat); 6] = [
                    ("Average FPS", |m| m.avg_fps),
                    ("1% low", |m| m.p1_low_fps),
                    ("0.1% low", |m| m.p0_1_low_fps),
                    ("Highest FPS", |m| m.max_fps),
                    ("Lowest FPS", |m| m.min_fps),
                    ("Longest freeze", |m| 1000.0 / m.min_fps),
                ];
                for (name, stat) in fps {
                    let ms = name == "Longest freeze";
                    cell(&mut columns[0], name.into(), theme::INK_2);
                    let values = runs.map(|run| run.map(|(_, metrics)| stat(metrics)));
                    for (column, value) in [1, 2].into_iter().zip(values) {
                        let text = match value {
                            Some(value) if ms => format!("{value:.0} ms"),
                            Some(value) => format!("{value:.1}"),
                            None => "--".into(),
                        };
                        cell(&mut columns[column], text, theme::INK);
                    }
                    // One single frame decides the last three, so a percentage
                    // of them would look like a finding and be chance.
                    let steady = matches!(name, "Average FPS" | "1% low" | "0.1% low");
                    let change = match values {
                        [Some(a), Some(b)] if steady => comparison_delta(a, b).1,
                        _ => None,
                    };
                    match change {
                        Some(p) if p.abs() < NOISE_PERCENT => {
                            cell(&mut columns[3], format!("{p:+.0}%"), theme::INK_2)
                        }
                        Some(p) => {
                            let color = if p > 0.0 { OK_GREEN } else { ERR };
                            cell(&mut columns[3], format!("{p:+.0}%"), color)
                        }
                        None => cell(&mut columns[3], " ".into(), theme::INK_2),
                    }
                }
                let counts: [(&str, Text); 2] = [
                    ("Length", |m| format::duration_secs(m.duration_seconds)),
                    ("Frames", |m| m.frame_count.to_string()),
                ];
                for (name, text) in counts {
                    cell(&mut columns[0], name.into(), theme::INK_2);
                    for (column, run) in [1, 2].into_iter().zip(runs) {
                        let text = run.map_or("--".into(), |(_, metrics)| text(metrics));
                        cell(&mut columns[column], text, theme::INK);
                    }
                }
            });
            ui.add_space(10.0);
            ui.label(RichText::new("FPS over time, in minutes").color(theme::INK_2));
            Plot::new("fps_over_time")
                .height(200.0)
                .include_y(0.0)
                .allow_scroll(false)
                .allow_drag(false)
                .allow_zoom(false)
                .show(ui, |plot| {
                    for (run, (name, color)) in runs.iter().zip(sides) {
                        if let Some((session, _)) = run {
                            let points = fps_over_time(&session.frames_ms);
                            plot.line(Line::new(name, points).color(color).width(2.0));
                        }
                    }
                });
        });
    }

    /// The change in average FPS and what it means, or why the two newest runs
    /// cannot be compared.
    fn duel_verdict(&self, a: usize, b: usize) -> Option<(Option<f64>, &'static str, Color32)> {
        let dim = crate::theme::INK_2;
        let (run_a, run_b) = (&self.benchmark.sessions[a], &self.benchmark.sessions[b]);
        let a = self.benchmark.metrics.get(a)?.as_ref()?;
        let b = self.benchmark.metrics.get(b)?.as_ref()?;
        if run_a.cpu != run_b.cpu || run_a.gpu != run_b.gpu {
            return Some((None, "Different PC parts", WARN));
        }
        if run_a.gpu_driver.is_some()
            && run_b.gpu_driver.is_some()
            && run_a.gpu_driver != run_b.gpu_driver
        {
            return Some((None, "Different drivers", WARN));
        }
        if run_a.observed_affinity_mask == run_b.observed_affinity_mask {
            return Some((None, "Same setting twice", WARN));
        }
        // A game patch, a driver or another zone moves FPS more than this does.
        let at = |run: &bdo_bench::Session| crate::status::parse_time(&run.timestamp);
        if at(run_a)?.abs_diff(at(run_b)?) > 24 * 3600 {
            return Some((None, "Different days", WARN));
        }
        if a.low_confidence || b.low_confidence {
            return Some((None, "Too short", WARN));
        }
        if durations_mismatched(a.duration_seconds, b.duration_seconds) {
            return Some((None, "Different lengths", WARN));
        }
        let percent = comparison_delta(a.avg_fps, b.avg_fps).1?;
        let noise = percent.abs() < NOISE_PERCENT;
        Some(match gain_verdict(a.avg_fps, b.avg_fps, noise) {
            GainVerdict::Improvement => (Some(percent), "Worth it", OK_GREEN),
            GainVerdict::Regression => (Some(percent), "Worse", ERR),
            GainVerdict::Inconclusive => (Some(percent), "No clear difference", dim),
        })
    }

    // ----------------------------------------------------------- Capture panel
    fn capture_section(&mut self, ui: &mut egui::Ui) {
        use crate::theme::{action, big_action, INK_2};

        if !cfg!(windows) {
            ui.label(RichText::new("Windows only").color(WARN));
            return;
        }
        if !self.benchmark.elevated {
            ui.label(RichText::new("Recording FPS needs admin").color(INK_2));
            ui.add_space(4.0);
            #[cfg(windows)]
            self.relaunch_admin_button(ui);
            return;
        }
        // Resolve PresentMon once and cache the outcome.
        if !self.benchmark.presentmon_resolved {
            self.benchmark.presentmon = presentmon::resolve();
            self.benchmark.presentmon_resolved = true;
        }
        if self.benchmark.presentmon.is_none() {
            let [a, b] = presentmon::expected_locations();
            ui.label(RichText::new("PresentMon.exe is missing").color(ERR))
                .on_hover_text(format!("Expected at {a} or {b}"));
        }

        let capturing = self.benchmark.worker.is_some();
        let previous_mode = self.benchmark.baseline_capture;
        ui.add_enabled_ui(!capturing, |ui| {
            ui.horizontal(|ui| {
                for (baseline, icon, text) in
                    [(true, icons::X, "Without"), (false, icons::CHECK, "With")]
                {
                    let selected = self.benchmark.baseline_capture == baseline;
                    let response = action(ui, icon, text, selected);
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::RadioButton,
                            true,
                            selected,
                            text,
                        )
                    });
                    if response.clicked() {
                        self.benchmark.baseline_capture = baseline;
                    }
                }
            });
        });
        if previous_mode != self.benchmark.baseline_capture {
            self.benchmark.label_edited = false;
        }

        // Keep the label auto-synced to the capture mode until the user edits it.
        if !self.benchmark.label_edited {
            let mask = self.optimize.mask_input.trim();
            self.benchmark.label = if self.benchmark.baseline_capture {
                "baseline".to_string()
            } else if mask.is_empty() {
                "capture".to_string()
            } else {
                format!("mask {mask}")
            };
        }

        let logical_cores = self
            .detection
            .as_ref()
            .map(|detection| detection.cpu.logical_cores)
            .unwrap_or(0);
        let running = running_mask(self.optimize.verify.as_ref());
        let baseline = self.benchmark.baseline_capture;
        let ready = if baseline {
            is_full_affinity(running, self.optimize.system_mask, logical_cores)
        } else {
            matches!(&self.optimize.verify, Some(VerifyOutcome::Match { .. }))
        };
        let (hint, color) = match (ready, running, baseline) {
            (true, ..) => ("Game is ready. Same spot, about 10 minutes", OK_GREEN),
            (false, None, true) => ("Start the game the normal way", INK_2),
            (false, None, false) => ("Start the game with Play on Home", INK_2),
            (false, Some(_), true) => ("CPU cores is on. Restart the game the normal way", WARN),
            (false, Some(_), false) => {
                ("CPU cores is off. Restart the game with Play on Home", WARN)
            }
        };
        if !capturing {
            ui.label(RichText::new(hint).color(color))
                .on_hover_text(format!(
                    "Running on cores {}",
                    mask_text(running.map(|mask| format!("{mask:x}")).as_deref())
                ));
        }

        ui.horizontal(|ui| {
            if capturing {
                if big_action(ui, icons::STOP, "Stop and save", true).clicked() {
                    if let Some(worker) = &self.benchmark.worker {
                        worker.request_stop();
                    }
                }
            } else {
                ui.add_enabled_ui(ready && self.benchmark.presentmon.is_some(), |ui| {
                    if big_action(ui, icons::RECORD, "Record", true).clicked() {
                        self.start_capture(ui.ctx().clone());
                    }
                });
            }
            let name = ui
                .add_enabled(
                    !capturing,
                    egui::TextEdit::singleline(&mut self.benchmark.label).desired_width(160.0),
                )
                .on_hover_text("Name of this run");
            if name.changed() {
                self.benchmark.label_edited = true;
            }
        });

        self.status_line(ui);
        self.overlay_controls(ui);
        self.live_panel(ui);
    }

    // ----------------------------------------------------------- Overlay toggle
    /// "Show overlay" / "Auto-show" checkboxes for the always-on-top FPS window.
    fn overlay_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.benchmark.overlay_enabled, "Show overlay")
                .on_hover_text(
                    "Floats a small always-on-top FPS window over the game. It works in \
                     windowed / borderless-windowed mode (BDO's usual mode); it cannot appear \
                     over exclusive fullscreen. It is NOT injected into the game — it is a \
                     separate window this app draws, so it stays anti-cheat safe.",
                );
            ui.checkbox(&mut self.benchmark.overlay_auto, "Auto-show on capture")
                .on_hover_text("Automatically show the overlay when a capture starts.");
        });
    }

    // ------------------------------------------------------------- Live panel
    /// Live-updating stats + frame-time sparkline shown while a capture runs.
    fn live_panel(&self, ui: &mut egui::Ui) {
        let Some(live) = &self.benchmark.live else {
            return;
        };

        ui.add_space(8.0);
        let frame = egui::Frame::new()
            .fill(crate::theme::BG)
            .stroke(egui::Stroke::new(1.0, crate::theme::STROKE))
            .corner_radius(6)
            .inner_margin(egui::Margin::same(10));

        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Live").strong().size(15.0).color(OK_GREEN));
                ui.label(
                    RichText::new(format!(
                        "{} · {} frames",
                        format::duration(live.elapsed),
                        live.frames
                    ))
                    .size(12.0)
                    .weak(),
                );
            });
            ui.add_space(4.0);

            egui::Grid::new("live_stats")
                .num_columns(4)
                .spacing([22.0, 2.0])
                .show(ui, |ui| {
                    for h in ["Current", "Avg", "P1 low", "1% integral"] {
                        ui.label(RichText::new(h).size(12.0).weak());
                    }
                    ui.end_row();
                    ui.label(
                        RichText::new(format::fps(live.current_fps))
                            .size(20.0)
                            .strong()
                            .color(OK_GREEN),
                    );
                    ui.label(RichText::new(format::fps(live.avg_fps)).size(20.0));
                    ui.label(
                        RichText::new(format::fps(live.p1_low_fps))
                            .size(20.0)
                            .color(COL_P1),
                    );
                    ui.label(
                        RichText::new(format::fps(live.one_percent_low_integral_fps))
                            .size(20.0)
                            .color(COL_INTEGRAL),
                    );
                    ui.end_row();
                });

            ui.add_space(6.0);
            if live.sparkline.len() >= 2 {
                let points: Vec<[f64; 2]> = live
                    .sparkline
                    .iter()
                    .enumerate()
                    .map(|(i, &ms)| [i as f64, ms])
                    .collect();
                Plot::new("live_sparkline")
                    .height(90.0)
                    .allow_scroll(false)
                    .allow_drag(false)
                    .allow_zoom(false)
                    .show_x(false)
                    .show_axes([false, true])
                    .show(ui, |plot_ui| {
                        plot_ui.line(Line::new("frame ms", points).color(COL_AVG));
                    });
                ui.label(
                    RichText::new(
                        "Frame time (ms), last ~10 s — lower is better; spikes = stutter.",
                    )
                    .size(11.0)
                    .weak(),
                );
            } else {
                ui.label(RichText::new("Collecting frames…").size(12.0).weak());
            }
        });
    }

    fn status_line(&self, ui: &mut egui::Ui) {
        match &self.benchmark.status {
            CaptureStatus::Idle => {
                ui.label(RichText::new("State: Idle").weak());
            }
            CaptureStatus::Waiting => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Waiting for the game to start…");
                });
            }
            CaptureStatus::Capturing { elapsed } => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(format!("Capturing — {}", format::duration(*elapsed)))
                            .color(OK_GREEN),
                    );
                });
            }
            CaptureStatus::Saving => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Saving session…");
                });
            }
            CaptureStatus::Done { frames } => {
                ui.label(
                    RichText::new(format!("✔ Saved session ({frames} frames).")).color(OK_GREEN),
                );
            }
            CaptureStatus::NeedsElevation => {
                ui.label(
                    RichText::new(
                        "Benchmarking needs administrator rights for Windows event tracing — \
                         use Restart as administrator above.",
                    )
                    .color(ERR),
                )
                .on_hover_text(
                    "PresentMon captures frames through Windows ETW, which only an elevated \
                     (administrator) process may open. Use the 'Restart as administrator' \
                     button above, then try again.",
                );
            }
            CaptureStatus::Error(e) => {
                ui.label(RichText::new(format!("Error: {e}")).color(ERR));
            }
        }
    }

    fn start_capture(&mut self, ctx: egui::Context) {
        let Some(presentmon) = self.benchmark.presentmon.clone() else {
            return;
        };
        self.refresh_verification();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let output_csv = std::env::temp_dir().join(format!("bdo_capture_{stamp}.csv"));

        let logical_cores = self
            .detection
            .as_ref()
            .map(|detection| detection.cpu.logical_cores)
            .unwrap_or(0);
        let observed_mask = running_mask(self.optimize.verify.as_ref());
        let expected_mask = if self.benchmark.baseline_capture {
            // The same yardstick the button used. Deriving it from the
            // machine-wide count instead would reject the very mask the UI just
            // called ready on a multi-group machine, so baseline capture could
            // be enabled and then refuse to start.
            self.optimize
                .system_mask
                .or_else(|| full_affinity_mask(logical_cores))
        } else {
            bdo_launch::parse_mask_hex(&self.optimize.mask_input).ok()
        };
        let Ok(affinity) = capture_affinity(
            self.benchmark.baseline_capture,
            expected_mask,
            observed_mask,
        ) else {
            self.benchmark.status = CaptureStatus::Error(
                "Verify a normal full-affinity baseline or the selected optimized mask before capturing."
                    .into(),
            );
            return;
        };

        let params = CaptureParams {
            presentmon_path: presentmon,
            output_csv,
            label: self.benchmark.label.clone(),
            role: affinity.role,
            expected_affinity_mask: affinity.expected,
            observed_affinity_mask: affinity.observed,
            cpu: self.cpu_label(),
            gpu: self.gpu_label(),
            gpu_driver: self.gpu_driver(),
            store_dir: self.benchmark.store_dir.clone(),
            // Recorded by `refresh_verification` in the same step that read the
            // mask, rather than by a second scan here — between the two the
            // verified instance could exit and a different one appear, and the
            // capture would then be saved under the wrong provenance.
            verified_pid: self.optimize.verified_pid,
        };

        // Fresh run: clear any stale live stats and reset the overlay snapshot.
        self.benchmark.live = None;
        if let Ok(mut g) = self.benchmark.overlay.snapshot.lock() {
            *g = Default::default();
        }
        if self.benchmark.overlay_auto {
            self.benchmark.overlay_enabled = true;
        }

        self.benchmark.status = CaptureStatus::Waiting;
        self.benchmark.worker = Some(CaptureWorker::start(params, ctx));
    }

    // ------------------------------------------------------------ Session table
    fn sessions_section(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} / 2 selected",
                    self.benchmark
                        .selected
                        .iter()
                        .filter(|selected| **selected)
                        .count()
                ))
                .monospace()
                .color(COL_AVG),
            );
            if ui.button("Refresh").clicked() {
                self.benchmark.reload();
            }
            if ui.button("Clear").clicked() {
                self.benchmark.selected.fill(false);
            }
        });
        ui.label(
            RichText::new("Pick one Off run and one On run to compare them.")
                .size(12.0)
                .weak(),
        );

        if let Some(error) = &self.benchmark.store_error {
            ui.label(RichText::new(format!("Session storage error: {error}")).color(ERR));
        }

        if self.benchmark.sessions.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new("No runs yet").italics().weak());
            return;
        }

        let mut delete_stem: Option<String> = None;

        egui::ScrollArea::horizontal().show(ui, |ui| {
            egui::Grid::new("sessions_grid")
                .num_columns(12)
                .striped(true)
                .spacing([18.0, 8.0])
                .show(ui, |ui| {
                    for heading in [
                        "Compare", "Run", "CPU cores", "Average", "1% low", "0.1% low", "Highest",
                        "Lowest", "Length", "Frames", "Driver",
                        "",
                    ] {
                        ui.label(RichText::new(heading).strong());
                    }
                    ui.end_row();

                    let picked = self
                        .benchmark
                        .selected
                        .iter()
                        .filter(|selected| **selected)
                        .count();
                    for (i, session) in self.benchmark.sessions.iter().enumerate() {
                        // Precomputed on load — recomputing here would re-sort the
                        // whole frame series for every session, every repaint.
                        let metrics = self.benchmark.metrics.get(i).cloned().flatten();
                        let trusted = session.role != SessionRole::Unknown
                            && session.affinity_verified();
                        if let Some(selected) = self.benchmark.selected.get_mut(i) {
                            ui.add_enabled(
                                metrics.is_some() && trusted && (*selected || picked < 2),
                                egui::Checkbox::new(selected, "Pick"),
                            )
                            .on_disabled_hover_text(
                                "Legacy or unverified sessions cannot be used for a trusted comparison.",
                            );
                        } else {
                            ui.label("");
                        }
                        ui.vertical(|ui| { ui.set_min_width(130.0);
                            ui.label(RichText::new(&session.label).strong());
                            {
                                let day = crate::status::parse_time(&session.timestamp)
                                    .map(|at| crate::status::day(at, crate::status::now()));
                                ui.label(
                                    RichText::new(day.as_deref().unwrap_or(&session.timestamp))
                                        .size(14.0)
                                        .weak(),
                                )
                                .on_hover_text(&session.timestamp);
                            }
                        });
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(match session.role {
                                    SessionRole::Baseline => "Off",
                                    SessionRole::Optimized => "On",
                                    SessionRole::Unknown => "Unknown",
                                })
                                .strong()
                                .color(if trusted { COL_AVG } else { WARN }),
                            );
                        });

                        if let Some(metrics) = metrics {
                            for fps in [
                                metrics.avg_fps,
                                metrics.p1_low_fps,
                                metrics.p0_1_low_fps,
                                metrics.max_fps,
                                metrics.min_fps,
                            ] {
                                ui.label(format::fps(fps));
                            }
                            ui.label(format::duration_secs(metrics.duration_seconds));
                            ui.label(
                                RichText::new(if metrics.low_confidence {
                                    format!("{} ⚠", metrics.frame_count)
                                } else {
                                    metrics.frame_count.to_string()
                                })
                                .color(
                                    if metrics.low_confidence {
                                        WARN
                                    } else {
                                        ui.visuals().text_color()
                                    },
                                ),
                            )
                            .on_hover_text(format!(
                                "{} · {}",
                                format::duration_secs(metrics.duration_seconds),
                                if metrics.low_confidence {
                                    "short sample; low metrics may be noisy"
                                } else {
                                    "good sample size"
                                }
                            ));
                            ui.label(session.gpu_driver.as_deref().unwrap_or("—"));
                        } else {
                            for _ in 0..8 {
                                ui.label("—");
                            }
                        }

                        if ui.button("Delete").clicked() {
                            delete_stem = Some(session.file_stem());
                        }
                        ui.end_row();
                    }
                });
        });

        ui.label(
            RichText::new(format!("Stored in {}", self.benchmark.store_dir.display()))
                .size(11.0)
                .weak(),
        );

        if let Some(stem) = delete_stem {
            match SessionStore::new(&self.benchmark.store_dir).delete(&stem) {
                Ok(()) => self.benchmark.reload(),
                Err(error) => self.benchmark.store_error = Some(error.to_string()),
            }
        }
    }

    // -------------------------------------------------------- Comparison chart
    fn comparison_section(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("The delta is B minus A. Higher FPS is better.")
                .size(12.0)
                .weak(),
        );

        // Same precomputed metrics as the table above — never recomputed per frame.
        let picked: Vec<(_, Metrics)> = self
            .benchmark
            .sessions
            .iter()
            .zip(self.benchmark.selected.iter())
            .zip(self.benchmark.metrics.iter())
            .filter(|((_, sel), _)| **sel)
            .filter_map(|((session, _), metrics)| metrics.clone().map(|metrics| (session, metrics)))
            .collect();

        if picked.len() < 2 {
            ui.label(
                RichText::new(format!(
                    "Choose {} more run{} above to compare.",
                    2 - picked.len(),
                    if picked.is_empty() { "s" } else { "" }
                ))
                .italics()
                .weak(),
            );
            return;
        }

        let Some((baseline_index, optimized_index)) =
            comparison_order(picked[0].0.role, picked[1].0.role)
        else {
            ui.label(
                RichText::new(
                    "Choose one Baseline and one optimized mask run to calculate a valid gain.",
                )
                .italics()
                .color(WARN),
            );
            return;
        };
        let (session_a, metrics_a) = &picked[baseline_index];
        let (session_b, metrics_b) = &picked[optimized_index];
        if !session_a.affinity_verified() || !session_b.affinity_verified() {
            ui.label(
                RichText::new(
                    "Both runs need matching expected and observed affinity before comparison.",
                )
                .italics()
                .color(WARN),
            );
            return;
        }
        let mask =
            |session: &bdo_bench::Session| mask_text(session.observed_affinity_mask.as_deref());

        ui.add_space(10.0);
        ui.columns(2, |columns| {
            for (column, (marker, session, color)) in columns
                .iter_mut()
                .zip([("A", *session_a, COL_AVG), ("B", *session_b, COL_P1)])
            {
                egui::Frame::new()
                    .fill(crate::theme::BG)
                    .stroke(egui::Stroke::new(1.0, color))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::same(14))
                    .show(column, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(marker).monospace().strong().color(color));
                            ui.label(RichText::new(mask(session)).monospace().strong().size(20.0));
                        });
                        ui.label(RichText::new(&session.label).strong());
                        {
                            let day = crate::status::parse_time(&session.timestamp)
                                .map(|at| crate::status::day(at, crate::status::now()));
                            ui.label(
                                RichText::new(day.as_deref().unwrap_or(&session.timestamp))
                                    .size(14.0)
                                    .weak(),
                            )
                            .on_hover_text(&session.timestamp);
                        }
                    });
            }
        });

        let different_hardware = session_a.cpu != session_b.cpu || session_a.gpu != session_b.gpu;
        if different_hardware {
            ui.label(
                RichText::new("⚠ These runs were recorded on different hardware; the result is not a controlled mask comparison.")
                    .color(WARN),
            );
        }
        // Compare parsed masks, not raw text: "0xFFF" and "fff" are the same mask.
        let parsed_mask = |session: &bdo_bench::Session| {
            session
                .observed_affinity_mask
                .as_deref()
                .and_then(|mask| bdo_launch::parse_mask_hex(mask).ok())
        };
        let same_affinity = match (parsed_mask(session_a), parsed_mask(session_b)) {
            (Some(a), Some(b)) => a == b,
            _ => session_a.observed_affinity_mask == session_b.observed_affinity_mask,
        };
        if same_affinity {
            ui.label(
                RichText::new("⚠ These runs use the same affinity mask; choose two different masks for an affinity A/B test.")
                    .color(WARN),
            );
        }
        let duration_mismatch =
            durations_mismatched(metrics_a.duration_seconds, metrics_b.duration_seconds);
        if duration_mismatch {
            ui.label(
                RichText::new(format!(
                    "⚠ These runs are {:.0}s and {:.0}s long — more than {MAX_DURATION_RATIO:.0}× apart. \
                     Re-run the shorter one over the same route and duration; this delta reflects \
                     different workloads, not the mask.",
                    metrics_a.duration_seconds, metrics_b.duration_seconds
                ))
                .color(WARN),
            );
        }
        if metrics_a.low_confidence || metrics_b.low_confidence {
            ui.label(
                RichText::new(
                    "⚠ At least one run has fewer than 1,000 frames; low-FPS deltas may be noisy.",
                )
                .color(WARN),
            );
        }
        ui.label(
            RichText::new(format!(
                "A delta must be at least {MIN_MEANINGFUL_DELTA_FPS:.0} FPS and {MIN_MEANINGFUL_DELTA_PERCENT:.0}% to be treated as conclusive."
            ))
            .size(12.0)
            .weak(),
        );

        ui.add_space(10.0);
        egui::Frame::new()
            .fill(crate::theme::BG)
            .stroke(egui::Stroke::new(1.0, crate::theme::STROKE))
            .corner_radius(8)
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                egui::Grid::new("comparison_delta_grid")
                    .num_columns(4)
                    .striped(true)
                    .spacing([30.0, 10.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Metric").strong());
                        ui.label(RichText::new("A").monospace().strong().color(COL_AVG));
                        ui.label(RichText::new("B").monospace().strong().color(COL_P1));
                        ui.label(RichText::new("Delta (B − A)").strong());
                        ui.end_row();

                        for (label, a, b) in [
                            ("Average FPS", metrics_a.avg_fps, metrics_b.avg_fps),
                            ("P1 low", metrics_a.p1_low_fps, metrics_b.p1_low_fps),
                            (
                                "1% low · time weighted",
                                metrics_a.one_percent_low_integral_fps,
                                metrics_b.one_percent_low_integral_fps,
                            ),
                            (
                                "0.1% low · time weighted",
                                metrics_a.zero_1_percent_low_integral_fps,
                                metrics_b.zero_1_percent_low_integral_fps,
                            ),
                        ] {
                            let (delta, percent) = comparison_delta(a, b);
                            let verdict = gain_verdict(
                                a,
                                b,
                                comparison_is_inconclusive(
                                    metrics_a.low_confidence || metrics_b.low_confidence,
                                    different_hardware,
                                    same_affinity,
                                    duration_mismatch,
                                ),
                            );
                            let percent = percent
                                .map(|value| format!(" · {value:+.1}%"))
                                .unwrap_or_default();
                            let (color, qualifier) = match verdict {
                                GainVerdict::Improvement => (OK_GREEN, ""),
                                GainVerdict::Regression => (ERR, ""),
                                GainVerdict::Inconclusive => {
                                    (ui.visuals().weak_text_color(), " · inconclusive")
                                }
                            };
                            ui.label(label);
                            ui.label(RichText::new(format::fps(a)).monospace().size(16.0));
                            ui.label(RichText::new(format::fps(b)).monospace().size(16.0));
                            ui.label(
                                RichText::new(format!("{delta:+.1}{percent}{qualifier}"))
                                    .monospace()
                                    .strong()
                                    .color(color),
                            );
                            ui.end_row();
                        }
                    });
            });

        let values_a = [
            metrics_a.avg_fps,
            metrics_a.p1_low_fps,
            metrics_a.one_percent_low_integral_fps,
        ];
        let values_b = [
            metrics_b.avg_fps,
            metrics_b.p1_low_fps,
            metrics_b.one_percent_low_integral_fps,
        ];
        let bars = |values: [f64; 3], offset: f64, prefix: &str| {
            values
                .into_iter()
                .enumerate()
                .map(|(index, value)| {
                    Bar::new(index as f64 * 3.0 + offset, value)
                        .width(0.85)
                        .name(format!("{prefix}: {value:.1}"))
                })
                .collect()
        };

        Plot::new("cmp_plot")
            .legend(Legend::default())
            .height(220.0)
            .allow_scroll(false)
            .allow_drag(false)
            .allow_zoom(false)
            .show_x(false)
            .show(ui, |plot_ui| {
                plot_ui.bar_chart(BarChart::new("A", bars(values_a, 0.0, "A")).color(COL_AVG));
                plot_ui.bar_chart(BarChart::new("B", bars(values_b, 1.0, "B")).color(COL_P1));
            });

        ui.horizontal_wrapped(|ui| {
            for label in ["1  Average FPS", "2  P1 low", "3  1% low · time weighted"] {
                ui.label(RichText::new(label).monospace().size(12.0));
            }
        });

        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "Use equal-length runs in the same scene. Repeat each mask, then compare representative runs before trusting a small delta.",
            )
            .size(12.0)
            .weak(),
        );
    }
}

/// The newest run, and the newest before it that differs only in its driver, as
/// `(older, newer)` indexes. `sessions` is newest first.
fn driver_pair(sessions: &[bdo_bench::Session]) -> Option<(usize, usize)> {
    let usable = |s: &bdo_bench::Session| s.gpu_driver.is_some() && s.affinity_verified();
    let newest = sessions.iter().position(usable)?;
    let new = &sessions[newest];
    let older = sessions.iter().position(|old| {
        usable(old)
            && old.gpu_driver != new.gpu_driver
            && old.role == new.role
            && old.observed_affinity_mask == new.observed_affinity_mask
            && (&old.cpu, &old.gpu) == (&new.cpu, &new.gpu)
    })?;
    Some((older, newest))
}

/// Average FPS of every ten seconds, as `[minute, fps]`.
fn fps_over_time(frames_ms: &[f64]) -> Vec<[f64; 2]> {
    const WINDOW_MS: f64 = 10_000.0;
    let (mut points, mut total, mut window, mut frames) = (Vec::new(), 0.0, 0.0, 0.0);
    for ms in frames_ms {
        window += ms;
        frames += 1.0;
        if window >= WINDOW_MS {
            total += window;
            points.push([total / 60_000.0, frames * 1000.0 / window]);
            (window, frames) = (0.0, 0.0);
        }
    }
    points
}

fn comparison_delta(a: f64, b: f64) -> (f64, Option<f64>) {
    let delta = b - a;
    (delta, (a.abs() > f64::EPSILON).then_some(delta / a * 100.0))
}

fn comparison_order(first: SessionRole, second: SessionRole) -> Option<(usize, usize)> {
    match (first, second) {
        (SessionRole::Baseline, SessionRole::Optimized) => Some((0, 1)),
        (SessionRole::Optimized, SessionRole::Baseline) => Some((1, 0)),
        _ => None,
    }
}

/// Largest ratio between two runs' durations still treated as a fair comparison.
///
/// Frame-pacing metrics are only comparable across runs of similar length: a
/// short run samples one scene, a long one averages over many. Two runs whose
/// durations differ by more than this factor are compared on different workloads,
/// not on different affinity masks.
const MAX_DURATION_RATIO: f64 = 2.0;

/// Whether two run durations are too far apart to compare (see
/// [`MAX_DURATION_RATIO`]). Non-finite or non-positive durations count as
/// mismatched, since nothing meaningful can be said about them.
fn durations_mismatched(a_seconds: f64, b_seconds: f64) -> bool {
    if !a_seconds.is_finite() || !b_seconds.is_finite() || a_seconds <= 0.0 || b_seconds <= 0.0 {
        return true;
    }
    let (short, long) = if a_seconds < b_seconds {
        (a_seconds, b_seconds)
    } else {
        (b_seconds, a_seconds)
    };
    long / short > MAX_DURATION_RATIO
}

fn comparison_is_inconclusive(
    low_confidence: bool,
    different_hardware: bool,
    same_affinity: bool,
    duration_mismatch: bool,
) -> bool {
    low_confidence || different_hardware || same_affinity || duration_mismatch
}

fn mask_text(mask: Option<&str>) -> String {
    mask.map(|mask| format!("0x{mask}"))
        .unwrap_or_else(|| "unknown".to_string())
}

fn running_mask(outcome: Option<&VerifyOutcome>) -> Option<u64> {
    match outcome {
        Some(VerifyOutcome::Match { mask }) => Some(*mask),
        Some(VerifyOutcome::Mismatch { actual, .. }) => Some(*actual),
        _ => None,
    }
}

/// Whether the running game may use every processor available to it.
///
/// `system` is what `GetProcessAffinityMask` reported as that process's group,
/// which is the only correct comparison: on a machine with more than 64 threads
/// a process in a 32-processor group has a full mask of `0xffff_ffff`, and
/// deriving one from the machine-wide count would mark an ordinary launch as
/// restricted and disable baseline capture for good. `logical_cores` is the
/// fallback for the ordinary single-group case where no process is running.
///
/// Both sides must be known: comparing the `Option`s directly made
/// `is_full_affinity(None, None, 0)` true — no running game and no detected CPU
/// reading as "full affinity detected", the opposite of the truth.
fn is_full_affinity(mask: Option<u64>, system: Option<u64>, logical_cores: usize) -> bool {
    let full = system.or_else(|| full_affinity_mask(logical_cores));
    match (mask, full) {
        (Some(mask), Some(full)) => mask == full,
        _ => false,
    }
}

fn full_affinity_mask(logical_cores: usize) -> Option<u64> {
    match logical_cores {
        0 => None,
        1..=63 => Some((1_u64 << logical_cores) - 1),
        _ => Some(u64::MAX),
    }
}

struct CaptureAffinity {
    role: SessionRole,
    expected: String,
    observed: String,
}

fn capture_affinity(
    baseline: bool,
    expected: Option<u64>,
    observed: Option<u64>,
) -> Result<CaptureAffinity, ()> {
    let (Some(expected), Some(observed)) = (expected, observed) else {
        return Err(());
    };
    if expected != observed {
        return Err(());
    }
    Ok(CaptureAffinity {
        role: if baseline {
            SessionRole::Baseline
        } else {
            SessionRole::Optimized
        },
        expected: format!("{expected:x}"),
        observed: format!("{observed:x}"),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_driver_is_judged_only_against_a_run_like_it() {
        let run = |driver: Option<&str>, role, mask: &str| {
            let mut s = bdo_bench::Session::new("x", "cpu", "gpu", vec![10.0]);
            s.role = role;
            s.gpu_driver = driver.map(Into::into);
            s.expected_affinity_mask = Some(mask.into());
            s.observed_affinity_mask = Some(mask.into());
            s
        };
        use bdo_bench::SessionRole::{Baseline, Optimized};
        let mut runs = vec![
            run(Some("622.10"), Optimized, "5554"),
            run(Some("621.47"), Baseline, "ffff"),
            run(None, Optimized, "5554"),
        ];
        assert_eq!(super::driver_pair(&runs), None);
        runs.push(run(Some("621.47"), Optimized, "5554"));
        assert_eq!(super::driver_pair(&runs), Some((3, 0)));
    }

    #[test]
    fn fps_over_time_averages_ten_second_windows() {
        // 20 s at 100 FPS, then 5 s that do not fill a window.
        let points = super::fps_over_time(&[10.0; 2500]);
        assert_eq!(points.len(), 2);
        assert!((points[1][1] - 100.0).abs() < 1e-9 && (points[1][0] - 1.0 / 3.0).abs() < 1e-9);
    }

    use super::{
        capture_affinity, comparison_delta, comparison_is_inconclusive, comparison_order,
        durations_mismatched, is_full_affinity,
    };
    use bdo_bench::SessionRole;

    #[test]
    fn comparison_delta_is_b_minus_a_and_handles_zero_baseline() {
        assert_eq!(comparison_delta(100.0, 110.0), (10.0, Some(10.0)));
        assert_eq!(comparison_delta(0.0, 10.0), (10.0, None));
    }

    #[test]
    fn comparison_always_orders_baseline_before_optimized() {
        assert_eq!(
            comparison_order(SessionRole::Baseline, SessionRole::Optimized),
            Some((0, 1))
        );
        assert_eq!(
            comparison_order(SessionRole::Optimized, SessionRole::Baseline),
            Some((1, 0))
        );
        assert_eq!(
            comparison_order(SessionRole::Baseline, SessionRole::Baseline),
            None
        );
    }

    #[test]
    fn same_affinity_comparison_is_inconclusive() {
        assert!(comparison_is_inconclusive(false, false, true, false));
        assert!(!comparison_is_inconclusive(false, false, false, false));
    }

    /// On a >64-thread machine the group's full mask is not derivable from the
    /// machine-wide count, so a normal launch would read as restricted and
    /// baseline capture would be disabled for good.
    #[test]
    fn a_full_group_mask_counts_as_unrestricted() {
        // 96 threads, game in a 32-processor group: full is 0xffff_ffff.
        assert!(is_full_affinity(Some(0xffff_ffff), Some(0xffff_ffff), 96));
        // A genuinely restricted mask in that same group is still restricted.
        assert!(!is_full_affinity(Some(0x5555_5555), Some(0xffff_ffff), 96));
        // The reported mask wins over the count-derived guess.
        assert!(!is_full_affinity(Some(0xffff), Some(0xffff_ffff), 96));
    }

    #[test]
    fn full_affinity_needs_both_sides_known() {
        // Nothing running and no CPU detected yet must not read as "full affinity".
        assert!(!is_full_affinity(None, None, 0));
        assert!(!is_full_affinity(None, None, 16));
        assert!(!is_full_affinity(Some(0xffff), None, 0));
        // The real case still works.
        assert!(is_full_affinity(Some(0xffff), None, 16));
        assert!(!is_full_affinity(Some(0x5554), None, 16));
    }

    #[test]
    fn mismatched_run_lengths_are_inconclusive() {
        // A 25s baseline against a 30min run is a workload difference, not a
        // mask difference — every other gate passes, so this one must not.
        assert!(durations_mismatched(25.0, 1800.0));
        assert!(comparison_is_inconclusive(false, false, false, true));
        // Equal-ish runs stay comparable, in both orderings.
        assert!(!durations_mismatched(300.0, 320.0));
        assert!(!durations_mismatched(320.0, 300.0));
        // Exactly at the ratio is still allowed; past it is not.
        assert!(!durations_mismatched(100.0, 200.0));
        assert!(durations_mismatched(100.0, 201.0));
        // Degenerate durations cannot be compared.
        assert!(durations_mismatched(0.0, 100.0));
        assert!(durations_mismatched(f64::NAN, 100.0));
    }

    #[test]
    fn capture_affinity_requires_matching_role_provenance() {
        let baseline = capture_affinity(true, Some(0xfff), Some(0xfff)).unwrap();
        assert_eq!(baseline.role, SessionRole::Baseline);
        assert_eq!(baseline.expected, "fff");
        assert_eq!(baseline.observed, "fff");

        let optimized = capture_affinity(false, Some(0x555), Some(0x555)).unwrap();
        assert_eq!(optimized.role, SessionRole::Optimized);
        assert_eq!(optimized.expected, "555");
        assert_eq!(optimized.observed, "555");

        assert!(capture_affinity(false, Some(0x555), Some(0x554)).is_err());
        assert!(capture_affinity(true, Some(0xfff), None).is_err());
        assert!(is_full_affinity(Some(0xfff), None, 12));
        assert!(!is_full_affinity(Some(0x555), None, 12));
    }
}
