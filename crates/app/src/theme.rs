//! Design tokens and shared visual building blocks.
//!
//! One place owns the look: black surfaces, white actions, colour only for
//! status; Saira Condensed for titles and numbers, Saira Semi Condensed for
//! text. Everything else styles itself by calling into here.

use egui::{Color32, CornerRadius, FontFamily, FontId, RichText, Stroke, TextStyle};

pub const BG: Color32 = Color32::BLACK;
pub const PANEL: Color32 = Color32::BLACK;
pub const CARD: Color32 = Color32::from_rgb(0x0C, 0x0C, 0x0D);
pub const HOVER: Color32 = Color32::from_rgb(0x16, 0x16, 0x18);
pub const STROKE: Color32 = Color32::from_rgb(0x24, 0x24, 0x27);
pub const STROKE_2: Color32 = Color32::from_rgb(0x3A, 0x3A, 0x3F);

pub const INK: Color32 = Color32::WHITE;
pub const INK_2: Color32 = Color32::from_rgb(0xA3, 0xA3, 0xAB);
pub const INK_3: Color32 = Color32::from_rgb(0x7A, 0x7A, 0x83);

/// Actions and selection. Status colours never mean "click me".
pub const ACCENT: Color32 = Color32::WHITE;
/// Without the setting, with the setting, and a third series.
pub const CHART_1: Color32 = INK_2;
pub const CHART_2: Color32 = OK;
pub const CHART_3: Color32 = WARN;

pub const OK: Color32 = Color32::from_rgb(0x2B, 0xE3, 0x7C);
pub const WARN: Color32 = Color32::from_rgb(0xFF, 0xB0, 0x20);
pub const ERR: Color32 = Color32::from_rgb(0xFF, 0x4B, 0x4B);

/// The display font family (Saira Condensed), registered by [`apply`].
pub fn display() -> FontFamily {
    FontFamily::Name("display".into())
}

/// Install fonts and the app-wide style. Call once at startup.
pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "saira".into(),
        egui::FontData::from_static(include_bytes!(
            "../assets/fonts/SairaSemiCondensed-Medium.ttf"
        ))
        .into(),
    );
    fonts.font_data.insert(
        "plex-mono".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf"))
            .into(),
    );
    fonts.font_data.insert(
        "saira-bold".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/SairaCondensed-Bold.ttf"))
            .into(),
    );
    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(0, "saira".into());
    fonts
        .families
        .get_mut(&FontFamily::Monospace)
        .unwrap()
        .insert(0, "plex-mono".into());
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    // Titles fall back to the body family, which carries the icons.
    let mut titles = vec!["saira-bold".to_string()];
    titles.extend(fonts.families[&FontFamily::Proportional].iter().cloned());
    fonts.families.insert(display(), titles);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(30.0, display())),
        (TextStyle::Body, FontId::new(16.0, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(16.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(14.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(13.0, FontFamily::Monospace),
        ),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(14.0, 8.0);
    style.spacing.interact_size = egui::vec2(44.0, 34.0);

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = PANEL;
    v.faint_bg_color = HOVER;
    v.override_text_color = Some(INK);
    v.widgets.noninteractive.bg_stroke.color = STROKE;
    v.widgets.noninteractive.fg_stroke.color = INK;
    v.widgets.inactive.weak_bg_fill = HOVER;
    v.widgets.inactive.bg_fill = HOVER;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, STROKE_2);
    v.widgets.inactive.fg_stroke.color = INK;
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x23, 0x23, 0x26);
    v.widgets.hovered.bg_stroke.color = STROKE_2;
    v.widgets.active.weak_bg_fill = STROKE_2;
    v.selection.bg_fill = STROKE_2;
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARN;
    v.error_fg_color = ERR;
    // Hand cursor on every hoverable widget (buttons, nav rows, links) —
    // without this egui leaves the arrow cursor and buttons feel dead.
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(4);
    v.widgets.inactive.corner_radius = CornerRadius::same(4);
    v.widgets.hovered.corner_radius = CornerRadius::same(4);
    v.widgets.active.corner_radius = CornerRadius::same(4);
    ctx.set_style_of(egui::Theme::Dark, style);
}

// ---------------------------------------------------------------------------
// Layout building blocks
// ---------------------------------------------------------------------------

/// Content column: full width up to 1000 px, centered, with breathing room.
pub fn content_column<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let max = ui.max_rect();
    let width = (max.width() - 48.0).clamp(280.0, 1000.0);
    let x0 = max.center().x - width / 2.0;
    let rect = egui::Rect::from_min_max(
        egui::pos2(x0, max.top() + 28.0),
        egui::pos2(x0 + width, max.bottom()),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let r = add(&mut child);
    // Reserve what the child actually used, plus bottom padding, so the
    // enclosing scroll area knows the real content height.
    ui.allocate_rect(
        egui::Rect::from_min_max(
            max.min,
            egui::pos2(max.right(), child.min_rect().bottom() + 48.0),
        ),
        egui::Sense::hover(),
    );
    r
}

/// Title text in the display face.
pub fn title(text: &str, size: f32) -> RichText {
    RichText::new(text)
        .font(FontId::new(size, display()))
        .color(INK)
}

/// An icon-and-word button; white when it is the thing to press.
pub fn action(ui: &mut egui::Ui, icon: &str, text: &str, primary: bool) -> egui::Response {
    let text = RichText::new(format!("{icon}  {text}")).size(17.0);
    button(ui, text, 44.0, primary)
}

pub fn big_action(ui: &mut egui::Ui, icon: &str, text: &str, primary: bool) -> egui::Response {
    ui.spacing_mut().button_padding.x = 30.0;
    button(ui, title(&format!("{icon}  {text}"), 24.0), 60.0, primary)
}

fn button(ui: &mut egui::Ui, text: RichText, height: f32, primary: bool) -> egui::Response {
    let (fill, stroke, ink) = if primary {
        (INK, INK, BG)
    } else {
        (HOVER, STROKE_2, INK)
    };
    ui.add(
        egui::Button::new(text.color(ink))
            .fill(fill)
            .stroke(Stroke::new(1.0, stroke))
            .min_size(egui::vec2(0.0, height)),
    )
}

/// A card that opens on click, so a screen starts as a short list of names.
pub fn fold(ui: &mut egui::Ui, icon: &str, name: &str, add: impl FnOnce(&mut egui::Ui)) {
    card_with(ui, 6, |ui| {
        egui::CollapsingHeader::new(title(&format!("{icon}  {name}"), 20.0))
            .id_salt(name)
            .show_unindented(ui, |ui| {
                ui.add_space(8.0);
                add(ui);
            });
    });
}

/// A section card: icon, title, body.
pub fn section_card<R>(
    ui: &mut egui::Ui,
    icon: &str,
    name: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    card(ui, |ui| {
        ui.label(title(&format!("{icon}  {name}"), 20.0));
        ui.add_space(4.0);
        add(ui)
    })
}

/// A bare card frame with the standard fill, stroke, radius and padding.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card_with(ui, 16, add)
}

fn card_with<R>(ui: &mut egui::Ui, pad_y: i8, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let r = egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, STROKE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(16, pad_y))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner;
    ui.add_space(4.0);
    r
}

// ---------------------------------------------------------------------------
// Core map — an affinity mask drawn as physical core chips, grouped by CCD.
// ---------------------------------------------------------------------------

/// Draw the CPU as physical-core chips; a chip is green when any of its logical
/// processors is in `lit`, and each of its thread dots lights individually.
/// Groups follow L3 domains (CCDs) when there are several; the V-Cache die is
/// tagged. Falls back to one untitled group and even/odd siblings when
/// topology is missing.
pub fn core_map(ui: &mut egui::Ui, cpu: &bdo_hw::CpuInfo, lit: &[usize]) {
    let cores: Vec<Vec<usize>> = if cpu.cores.is_empty() {
        let smt = cpu.physical_cores > 0 && cpu.logical_cores == cpu.physical_cores * 2;
        (0..cpu.physical_cores.max(1))
            .map(|c| if smt { vec![c * 2, c * 2 + 1] } else { vec![c] })
            .collect()
    } else {
        cpu.cores.iter().map(|c| c.logical_cores.clone()).collect()
    };

    // Partition physical cores into L3 groups (a core belongs where its first
    // thread lives); one group when the topology reports fewer than two.
    let vcache_first = bdo_hw::vcache_ccd_for_cpu(cpu).map(|d| d.logical_cores.clone());
    let groups: Vec<(String, bool, Vec<&Vec<usize>>)> = if cpu.l3_domains.len() >= 2 {
        let mut domains: Vec<_> = cpu.l3_domains.iter().collect();
        domains.sort_by_key(|d| d.logical_cores.first().copied());
        domains
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let vcache = vcache_first.as_deref() == Some(&d.logical_cores);
                let label = format!("CCD {i} · {} MB", d.size_bytes / (1024 * 1024));
                let members = cores
                    .iter()
                    .filter(|c| c.iter().any(|l| d.logical_cores.contains(l)))
                    .collect();
                (label, vcache, members)
            })
            .collect()
    } else {
        vec![(String::new(), false, cores.iter().collect())]
    };

    ui.horizontal_wrapped(|ui| {
        for (label, vcache, members) in &groups {
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0, STROKE))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    if !label.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(label).small().color(INK_2));
                            if *vcache {
                                ui.label(RichText::new("V-CACHE").small().color(ACCENT));
                            }
                        });
                        ui.add_space(6.0);
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                        for (index, threads) in cores.iter().enumerate() {
                            if !members.iter().any(|m| std::ptr::eq(*m, threads)) {
                                continue;
                            }
                            chip(ui, index, threads, lit);
                        }
                    });
                });
        }
    });
}

fn chip(ui: &mut egui::Ui, index: usize, threads: &[usize], lit: &[usize]) {
    let on = threads.iter().any(|t| lit.contains(t));
    let (rect, _) = ui.allocate_exact_size(egui::vec2(30.0, 34.0), egui::Sense::hover());
    let painter = ui.painter();
    let (fill, border, ink) = if on {
        (Color32::from_rgb(0x08, 0x2A, 0x18), OK, OK)
    } else {
        (CARD, STROKE, INK_3)
    };
    painter.rect(
        rect,
        CornerRadius::same(6),
        fill,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center() - egui::vec2(0.0, 5.0),
        egui::Align2::CENTER_CENTER,
        index.to_string(),
        FontId::new(10.0, FontFamily::Monospace),
        ink,
    );
    // One dot per hardware thread, lit individually.
    let n = threads.len().max(1) as f32;
    let dot = 5.0;
    let gap = 3.0;
    let total = n * dot + (n - 1.0) * gap;
    let mut x = rect.center().x - total / 2.0;
    for t in threads {
        let dot_rect =
            egui::Rect::from_min_size(egui::pos2(x, rect.bottom() - 11.0), egui::vec2(dot, dot));
        painter.rect_filled(
            dot_rect,
            CornerRadius::same(2),
            if lit.contains(t) { OK } else { STROKE_2 },
        );
        x += dot + gap;
    }
}
