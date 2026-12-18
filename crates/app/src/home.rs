//! The shell around every screen (rail, status bar) plus Home, History and
//! Options. Home answers one question: what is on, what went off, fix it.

use std::time::Duration;

use egui::{Align, Align2, FontId, Layout, RichText, Sense};
use egui_phosphor::regular as icons;

use crate::app::{App, Tab};
use crate::status::{self, Board, OptId, State};
use crate::theme::{self, action, big_action, card, fold, title};

fn icon(id: OptId) -> &'static str {
    match id {
        OptId::Cpu => icons::CPU,
        OptId::Game => icons::GAME_CONTROLLER,
        OptId::Windowed => icons::APP_WINDOW,
        OptId::Gpu => icons::GRAPHICS_CARD,
    }
}

/// `AMD Ryzen 7 9800X3D 8-Core Processor` → `9800X3D`.
fn short_cpu(model: &str) -> &str {
    model
        .split_whitespace()
        .find(|word| word.chars().filter(char::is_ascii_digit).count() >= 3)
        .unwrap_or(model)
}

fn short_gpu(name: &str) -> &str {
    ["NVIDIA GeForce ", "NVIDIA ", "AMD Radeon ", "AMD "]
        .iter()
        .find_map(|brand| name.strip_prefix(brand))
        .unwrap_or(name)
}

/// What a button on Home does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Act {
    FixAll,
    Fix(OptId),
    Undo(OptId),
    Admin,
    Play,
}

/// The line under a tile's ON/OFF, and its button if a click could help.
fn tile_text(
    id: OptId,
    state: State,
    running: bool,
    history: &status::History,
    elevated: bool,
    now: i64,
) -> (String, Option<Act>) {
    let last_on = || match history.last_on(id) {
        Some(at) => format!("Last on {}", status::day(at, now)),
        None => "Never on".into(),
    };
    match state {
        State::On => {
            let since = history.on_since(id).unwrap_or(now);
            // Affinity belongs to the running game; it ends with it.
            let undo = (id != OptId::Cpu).then_some(Act::Undo(id));
            (format!("Since {}", status::day(since, now)), undo)
        }
        State::Ready => ("Press Play to use it".into(), Some(Act::Play)),
        State::Unknown if id == OptId::Game => ("Start the game once".into(), None),
        State::Unknown => ("Can't read it".into(), None),
        State::Off if id == OptId::Gpu && !elevated => (last_on(), Some(Act::Admin)),
        State::Off if id == OptId::Game && running => ("Close the game to fix".into(), None),
        State::Off if id == OptId::Cpu && running => ("Set when the game starts".into(), None),
        State::Off => (last_on(), Some(Act::Fix(id))),
    }
}

impl App {
    /// Collect a finished check and start the next one when it is due.
    pub(crate) fn monitor_tick(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        {
            if self.monitor.collect() {
                // Something switched itself off: flash the taskbar button.
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                    egui::UserAttentionType::Informational,
                ));
            }
            // Quick while someone is looking, quiet while they play.
            let watching = ctx.input(|i| i.focused) && self.benchmark.worker.is_none();
            let every = Duration::from_secs(if watching { 10 } else { 30 });
            ctx.request_repaint_after(every);
            let Some(detection) = &self.detection else {
                return;
            };
            if !self.monitor.due(every)
                || crate::relaunch::elevated_into_another_account().is_some()
            {
                return;
            }
            let input = status::ProbeInput {
                launcher: self.optimize.launcher_path(),
                mask_hex: self.optimize.mask_input.clone(),
                steam: self.optimize.steam,
                nvidia: self.show_nvidia_section(),
                physical_cores: detection.cpu.physical_cores,
            };
            self.monitor.start(input, ctx.clone());
        }
        #[cfg(not(windows))]
        let _ = ctx;
    }

    fn settings_off(&self) -> Vec<OptId> {
        let Some(board) = &self.monitor.board else {
            return Vec::new();
        };
        board
            .states
            .iter()
            .filter(|(_, state)| *state == State::Off)
            .map(|(id, _)| *id)
            .collect()
    }

    // ----------------------------------------------------------------- Shell
    pub(crate) fn rail(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.vertical_centered(|ui| {
            ui.add_space(12.0);
            ui.label(title("BDO", 26.0));
            ui.add_space(10.0);
        });
        let alert = !self.settings_off().is_empty();
        for (tab, icon, label) in [
            (Tab::Home, icons::SQUARES_FOUR, "Home"),
            (Tab::Benchmark, icons::GAUGE, "FPS test"),
            (Tab::History, icons::CLOCK_COUNTER_CLOCKWISE, "History"),
            (Tab::Options, icons::SLIDERS_HORIZONTAL, "Options"),
        ] {
            let active = self.tab == tab;
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 66.0), Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, label)
            });
            let lit = active || response.hovered() || response.has_focus();
            let ink = if lit { theme::INK } else { theme::INK_2 };
            let painter = ui.painter();
            if lit {
                painter.rect_filled(rect, 4, if active { theme::HOVER } else { theme::CARD });
            }
            painter.text(
                rect.center() - egui::vec2(0.0, 11.0),
                Align2::CENTER_CENTER,
                icon,
                FontId::proportional(26.0),
                ink,
            );
            painter.text(
                rect.center() + egui::vec2(0.0, 18.0),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(13.0),
                ink,
            );
            if tab == Tab::Home && alert {
                painter.circle_filled(rect.center() + egui::vec2(16.0, -22.0), 4.0, theme::ERR);
            }
            if response.clicked() {
                self.tab = tab;
            }
        }
        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
            ui.add_space(8.0);
            ui.label(
                RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                    .size(14.0)
                    .color(theme::INK),
            )
            .on_hover_text("The version you are running");
            #[cfg(windows)]
            if self.update_available() {
                ui.spacing_mut().button_padding.x = 8.0;
                if ui
                    .button(RichText::new("Update").size(14.0).color(theme::OK))
                    .on_hover_text("A newer version is out")
                    .clicked()
                {
                    self.tab = Tab::Options;
                }
            }
        });
    }

    pub(crate) fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            let chip = |ui: &mut egui::Ui, icon: &str, text: &str, color| {
                ui.label(
                    RichText::new(format!("{icon}  {text}"))
                        .size(15.0)
                        .color(color),
                );
            };
            if let Some(board) = &self.monitor.board {
                let (text, color) = if board.running {
                    ("Playing", theme::OK)
                } else {
                    ("Game closed", theme::INK_2)
                };
                chip(ui, icons::GAME_CONTROLLER, text, color);
                if let Some(version) = board.directx {
                    chip(ui, icons::LIGHTNING, &format!("DX{version}"), theme::INK_2);
                }
            }
            if let Some(detection) = &self.detection {
                chip(
                    ui,
                    icons::CPU,
                    short_cpu(&detection.cpu.model),
                    theme::INK_2,
                );
                // The card the game uses, not a Ryzen's built-in graphics.
                let gpu = detection
                    .gpus
                    .iter()
                    .find(|g| g.vendor == bdo_hw::GpuVendor::Nvidia)
                    .or(detection.gpus.first());
                if let Some(gpu) = gpu {
                    chip(ui, icons::GRAPHICS_CARD, short_gpu(&gpu.name), theme::INK_2);
                }
            }
            #[cfg(windows)]
            if let Some(installed) = self.gpu_driver() {
                use crate::driver::Verdict;
                let (icon, color, hint) = match self.driver.verdict(&installed) {
                    Some(Verdict::Latest) => (icons::CHECK, theme::OK, "Latest NVIDIA driver"),
                    Some(_) => (icons::ARROW_UP, theme::WARN, "A newer NVIDIA driver is out"),
                    None => (
                        icons::WRENCH,
                        theme::INK_2,
                        "Could not check for a newer driver",
                    ),
                };
                let text = RichText::new(format!("{icon}  Driver {installed}")).size(15.0);
                ui.label(text.color(color)).on_hover_text(hint);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = match self.monitor.checked_at.map(|at| status::now() - at) {
                    None => "Checking".to_string(),
                    Some(age) if age < 60 => "Checked now".into(),
                    Some(age) => format!("Checked {} min ago", age / 60),
                };
                let text = RichText::new(format!("{}  {text}", icons::CLOCK)).size(15.0);
                if ui
                    .add(egui::Button::new(text.color(theme::INK_2)).frame(false))
                    .on_hover_text("Check again")
                    .clicked()
                {
                    self.monitor.recheck();
                }
            });
        });
    }

    /// Elevating with a *different* administrator's credentials moves every
    /// per-user target (HKCU, Documents, AppData) to that account, so changes
    /// would all succeed and never reach the player. Returns true when blocked.
    fn wrong_account_ui(&self, ui: &mut egui::Ui) -> bool {
        #[cfg(windows)]
        if let Some(origin) = crate::relaunch::elevated_into_another_account() {
            theme::section_card(ui, icons::WARNING, "Wrong Windows account", |ui| {
                ui.label(
                    RichText::new(format!(
                        "This window runs as {}, but you started it from {origin}. Open the app \
                         normally instead: only the NVIDIA profile needs admin.",
                        crate::relaunch::current_account()
                    ))
                    .color(theme::WARN),
                );
            });
            return true;
        }
        let _ = ui;
        false
    }

    // ------------------------------------------------------------------ Home
    pub(crate) fn home_ui(&mut self, ui: &mut egui::Ui) {
        if !cfg!(windows) {
            ui.label(title("Windows only", 30.0));
            return;
        }
        if self.wrong_account_ui(ui) {
            return;
        }
        let Some(board) = self.monitor.board.clone() else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(title("Checking your settings", 24.0));
            });
            return;
        };

        let off = self.settings_off();
        #[cfg(windows)]
        if let Some(what) = self.fix_on_start.take() {
            let ids: Vec<_> = off
                .iter()
                .copied()
                .filter(|id| what == "all" || what == id.key())
                .filter(|id| fixable(*id, board.running, self.benchmark.elevated))
                .collect();
            self.fix(&ids);
        }
        let busy = self.job_running();
        let from_score = self.score_ui(ui, &board, &off, busy);
        ui.add_space(18.0);
        let act = self.tiles_ui(ui, &board, busy).or(from_score);
        ui.add_space(12.0);
        self.outcome_ui(ui, busy);

        #[cfg(windows)]
        self.driver_ui(ui);

        #[cfg(windows)]
        if self.optimize.ask_trust {
            let before = self.optimize.trust_ack;
            self.launcher_target_ui(ui);
            // Confirming the path here, just now, is the go-ahead it was
            // waiting for. A tick made earlier on another screen is not.
            if self.optimize.trust_ack && before {
                self.optimize.ask_trust = false;
                self.optimize.trust_for_play = false;
            } else if self.optimize.trust_ack {
                self.optimize.ask_trust = false;
                if std::mem::take(&mut self.optimize.trust_for_play) {
                    self.play();
                } else {
                    self.one_click_affinity_shortcut();
                }
                self.monitor.user_changed();
            }
        }

        #[cfg(windows)]
        if let Some(act) = act {
            match act {
                // One click means everything, so it asks for admin when the
                // NVIDIA profile needs it and carries on in the elevated copy.
                Act::FixAll if off.contains(&OptId::Gpu) && !self.benchmark.elevated => {
                    if !self.relaunch_admin(ui.ctx(), Some("all")) {
                        let rest: Vec<_> = off.into_iter().filter(|id| *id != OptId::Gpu).collect();
                        self.fix(&rest);
                    }
                }
                Act::FixAll => self.fix(&off),
                Act::Fix(id) => self.fix(&[id]),
                Act::Undo(id) => self.undo(&[id]),
                Act::Admin => {
                    self.relaunch_admin(ui.ctx(), Some("gpu"));
                }
                Act::Play => self.play(),
            }
        }
        #[cfg(not(windows))]
        let _ = act;
    }

    /// Shown only when a newer driver is out: is it worth installing?
    #[cfg(windows)]
    fn driver_ui(&self, ui: &mut egui::Ui) {
        use crate::driver::Verdict;
        let Some(installed) = self.gpu_driver() else {
            return;
        };
        let Some(Verdict::Newer { release, for_bdo }) = self.driver.verdict(&installed) else {
            return;
        };
        let (sub, color) = if for_bdo {
            ("Worth it: NVIDIA lists Black Desert changes", theme::OK)
        } else {
            ("Optional: nothing listed for Black Desert", theme::INK_2)
        };
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(icons::GRAPHICS_CARD).size(28.0).color(color));
                ui.vertical(|ui| {
                    ui.label(title(
                        &format!("NVIDIA driver {} is out", release.version),
                        20.0,
                    ));
                    ui.label(RichText::new(sub).color(color));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // An admin app would open the browser as admin too.
                    if self.benchmark.elevated {
                        ui.label(RichText::new("Get it at nvidia.com").color(theme::INK_2));
                    } else if action(ui, icons::ARROW_SQUARE_OUT, "See it", false)
                        .on_hover_text("Opens NVIDIA's page")
                        .clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&release.url));
                    }
                });
            });
        });
    }

    fn job_running(&self) -> bool {
        #[cfg(windows)]
        return self.video.worker.is_some();
        #[cfg(not(windows))]
        false
    }

    /// The big `1/4` and the one button that deals with it.
    fn score_ui(&self, ui: &mut egui::Ui, board: &Board, off: &[OptId], busy: bool) -> Option<Act> {
        let count = |wanted| board.states.iter().filter(|(_, s)| *s == wanted).count();
        let (unknown, ready) = (count(State::Unknown), count(State::Ready));
        let plural = |n: usize| if n == 1 { "setting" } else { "settings" };
        let can_fix = off.iter().all(|id| fixable(*id, board.running, true));
        let (headline, sub, color) = if !off.is_empty() {
            let sub = if can_fix {
                "One click turns them on"
            } else {
                "Close the game to fix"
            };
            let n = off.len();
            (format!("{n} {} off", plural(n)), sub, theme::ERR)
        } else if unknown > 0 {
            let headline = format!("{unknown} {} not readable", plural(unknown));
            (headline, "The rest is fine", theme::WARN)
        } else if ready > 0 {
            ("Ready".to_string(), "Press Play to finish", theme::WARN)
        } else {
            ("All on".to_string(), "Nothing to do", theme::OK)
        };

        let mut clicked = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 20.0;
            let mut score = egui::text::LayoutJob::default();
            for (text, color) in [
                (count(State::On).to_string(), color),
                (format!("/{}", board.states.len()), theme::INK_3),
            ] {
                let font = FontId::new(92.0, theme::display());
                score.append(&text, 0.0, egui::TextFormat::simple(font, color));
            }
            ui.label(score);
            ui.vertical(|ui| {
                ui.add_space(38.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(title(&headline, 30.0));
                ui.label(RichText::new(sub).color(theme::INK_2));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    let button = if !off.is_empty() {
                        Some((icons::LIGHTNING, "Fix all", Act::FixAll, can_fix))
                    } else {
                        // Play starts the game on the chosen cores; without any,
                        // the normal launcher does the same job.
                        let cores = board.states.iter().any(|(id, _)| *id == OptId::Cpu);
                        (!board.running && cores).then_some((icons::PLAY, "Play", Act::Play, true))
                    };
                    if let Some((glyph, text, act, enabled)) = button {
                        ui.add_enabled_ui(enabled, |ui| {
                            if big_action(ui, glyph, text, true)
                                .on_disabled_hover_text("Close the game first")
                                .clicked()
                            {
                                clicked = Some(act);
                            }
                        });
                    }
                });
            });
        });
        clicked
    }

    fn tiles_ui(&self, ui: &mut egui::Ui, board: &Board, busy: bool) -> Option<Act> {
        let mut clicked = None;
        let now = status::now();
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.columns(board.states.len(), |columns| {
            for (ui, (id, state)) in columns.iter_mut().zip(&board.states) {
                let (id, state) = (*id, *state);
                let (word, color) = match state {
                    State::On => ("ON", theme::OK),
                    State::Ready => ("READY", theme::WARN),
                    State::Off => ("OFF", theme::ERR),
                    State::Unknown => ("?", theme::WARN),
                };
                let (sub, act) = tile_text(
                    id,
                    state,
                    board.running,
                    &self.monitor.history,
                    self.benchmark.elevated,
                    now,
                );
                let frame = egui::Frame::new()
                    .fill(theme::CARD)
                    .stroke(egui::Stroke::new(1.0, theme::STROKE))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::symmetric(14, 18))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.set_width(ui.available_width());
                        ui.set_height(252.0);
                        ui.vertical_centered(|ui| {
                            let dim = matches!(state, State::Off | State::Unknown);
                            let ink = if dim { theme::INK_3 } else { theme::INK };
                            ui.label(RichText::new(icon(id)).size(60.0).color(ink));
                            ui.label(title(id.name(), 20.0));
                            ui.label(title(word, 40.0).color(color));
                            ui.label(RichText::new(sub).size(14.0).color(theme::INK_2));
                            ui.add_space(6.0);
                            let Some(act) = act else {
                                // Keep every tile the same height.
                                ui.allocate_space(egui::vec2(1.0, 44.0));
                                return;
                            };
                            let (glyph, text) = match act {
                                Act::Undo(_) => (icons::ARROW_COUNTER_CLOCKWISE, "Undo"),
                                Act::Admin => (icons::SHIELD, "Fix as admin"),
                                Act::Play => (icons::PLAY, "Play"),
                                Act::Fix(_) | Act::FixAll => (icons::LIGHTNING, "Fix"),
                            };
                            ui.add_enabled_ui(!busy, |ui| {
                                ui.spacing_mut().button_padding.x = 4.0;
                                let text = RichText::new(format!("{glyph}  {text}")).size(17.0);
                                let button = egui::Button::new(text)
                                    .stroke(egui::Stroke::new(1.0, theme::STROKE_2));
                                let response = ui.add_sized([ui.available_width(), 44.0], button);
                                if response.clicked() {
                                    clicked = Some(act);
                                }
                            });
                        });
                    })
                    .response
                    .rect;
                let edge = egui::Rect::from_min_size(frame.min, egui::vec2(frame.width(), 4.0));
                let round = egui::CornerRadius {
                    nw: 6,
                    ne: 6,
                    sw: 0,
                    se: 0,
                };
                ui.painter().rect_filled(edge, round, color);
            }
        });
        clicked
    }

    /// Only what went wrong, or what is still running. Success shows on the tile.
    fn outcome_ui(&mut self, ui: &mut egui::Ui, busy: bool) {
        if busy {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(title("Updating the NVIDIA profile", 20.0));
                });
            });
        }
        let mut problems: Vec<(String, String)> = self
            .oneclick
            .steps
            .iter()
            .filter_map(|(step, result)| Some((step.clone(), result.as_ref().err()?.clone())))
            .collect();
        if let Some(Err(error)) = &self.optimize.launch_result {
            problems.push(("Play".into(), error.to_string()));
        }
        if let Some(error) = &self.benchmark.relaunch_error {
            problems.push(("Admin".into(), error.clone()));
        }
        if problems.is_empty() {
            return;
        }
        card(ui, |ui| {
            for (step, error) in &problems {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(icons::WARNING).size(22.0).color(theme::ERR));
                    ui.vertical(|ui| {
                        ui.label(title(step, 18.0));
                        ui.label(RichText::new(error).color(theme::INK_2));
                    });
                });
            }
            if action(ui, icons::X, "Close", false).clicked() {
                self.oneclick.steps.clear();
                self.optimize.launch_result = None;
                self.benchmark.relaunch_error = None;
            }
        });
    }

    // --------------------------------------------------------------- History
    pub(crate) fn history_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(title("History", 30.0));
        ui.add_space(10.0);
        let now = status::now();
        let events = &self.monitor.history.events;
        card(ui, |ui| {
            if events.is_empty() {
                ui.label(
                    RichText::new("Nothing has changed yet")
                        .size(18.0)
                        .color(theme::INK_2),
                );
            }
            for (index, event) in events.iter().rev().enumerate() {
                if index > 0 {
                    ui.separator();
                }
                let (glyph, color) = match (event.on, event.by_user) {
                    (true, _) => (icons::CHECK, theme::OK),
                    (false, true) => (icons::ARROW_COUNTER_CLOCKWISE, theme::INK_2),
                    (false, false) => (icons::X, theme::ERR),
                };
                let text = match (event.id, event.on) {
                    (OptId::Cpu, true) => "Game started with CPU cores".to_string(),
                    (OptId::Cpu, false) => "Game started without CPU cores".to_string(),
                    (id, true) => format!("{} turned on", id.name()),
                    (id, false) if event.by_user => format!("{} undone", id.name()),
                    (id, false) => format!("{} went off", id.name()),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(glyph).size(24.0).color(color));
                    ui.label(RichText::new(text).size(18.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(status::day(event.at, now)).color(theme::INK_2));
                    });
                });
            }
        });
    }

    // --------------------------------------------------------------- Options
    pub(crate) fn options_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(title("Options", 30.0));
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(title(
                    concat!("BDO Optimizer v", env!("CARGO_PKG_VERSION")),
                    20.0,
                ));
                #[cfg(windows)]
                self.update_row(ui);
            });
        });
        if self.wrong_account_ui(ui) {
            return;
        }
        fold(ui, icons::DESKTOP_TOWER, "This PC", |ui| {
            self.hardware_ui(ui)
        });
        if self.detection.is_none() {
            return;
        }
        self.poll_verification(ui.ctx());
        fold(ui, icons::FOLDER_OPEN, "Game folder", |ui| {
            self.game_path_section(ui)
        });
        fold(ui, icons::CPU, "CPU cores", |ui| {
            self.mask_section(ui);
            ui.add_space(10.0);
            self.actions_section(ui);
            #[cfg(windows)]
            self.launcher_target_ui(ui);
            ui.add_space(10.0);
            self.verify_section(ui);
        });
        if self.show_nvidia_section() {
            fold(ui, icons::GRAPHICS_CARD, "NVIDIA profile", |ui| {
                self.nvidia_section(ui)
            });
        }
        if self.show_amd_section() {
            fold(ui, icons::GRAPHICS_CARD, "AMD Radeon", |ui| {
                self.amd_section(ui)
            });
        }
        #[cfg(windows)]
        {
            fold(ui, icons::GAME_CONTROLLER, "Game graphics", |ui| {
                self.gameconfig_section(ui)
            });
            let busy = self.job_running();
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(title(
                        &format!("{}  Undo everything", icons::ARROW_COUNTER_CLOCKWISE),
                        20.0,
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            if action(ui, icons::ARROW_COUNTER_CLOCKWISE, "Undo", false)
                                .on_hover_text(
                                    "Puts back the values from before this app changed them",
                                )
                                .clicked()
                            {
                                self.undo(&[OptId::Game, OptId::Windowed, OptId::Gpu]);
                                self.tab = Tab::Home;
                            }
                        });
                    });
                });
            });
        }
    }
}

/// Whether a click could switch this setting on right now.
fn fixable(id: OptId, running: bool, admin: bool) -> bool {
    match id {
        // The game rewrites its files on exit, and takes its cores at launch.
        OptId::Game | OptId::Cpu => !running,
        OptId::Gpu => admin,
        OptId::Windowed => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short() {
        assert_eq!(short_cpu("AMD Ryzen 7 9800X3D 8-Core Processor"), "9800X3D");
        assert_eq!(short_cpu("Intel(R) Core(TM) i7-12700K"), "i7-12700K");
        assert_eq!(short_gpu("NVIDIA GeForce RTX 5080"), "RTX 5080");
    }

    /// A tile offers a fix button exactly when Fix all would handle it.
    #[test]
    fn tiles_and_fix_all_agree() {
        let history = status::History::default();
        for id in OptId::ALL {
            for running in [false, true] {
                for admin in [false, true] {
                    let (_, act) = tile_text(id, State::Off, running, &history, admin, 0);
                    assert_eq!(
                        act == Some(Act::Fix(id)),
                        fixable(id, running, admin),
                        "{id:?} running={running} admin={admin}"
                    );
                }
            }
        }
    }
}
