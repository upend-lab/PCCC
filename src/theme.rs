use std::{fs, path::Path};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Pos2, Sense, Stroke, Vec2,
};

// Windows 11 Fluent / Argus Dark Palette
pub const BG: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x20);
pub const SURFACE: Color32 = Color32::from_rgb(0x27, 0x27, 0x2a);
pub const SURFACE_ELEVATED: Color32 = Color32::from_rgb(0x31, 0x31, 0x36);
pub const BORDER: Color32 = Color32::from_rgb(0x33, 0x33, 0x38);
pub const CONTROL_BORDER: Color32 = Color32::from_rgb(0x43, 0x43, 0x4a);
pub const TEXT: Color32 = Color32::from_rgb(0xf3, 0xf3, 0xf5);
pub const MUTED: Color32 = Color32::from_rgb(0x9d, 0x9d, 0xa6);
pub const ACCENT: Color32 = Color32::from_rgb(0x4c, 0xc2, 0xff);
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(0x0b, 0x19, 0x24);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0x1e, 0x2d, 0x3a);
pub const SIDEBAR: Color32 = Color32::from_rgb(0x18, 0x18, 0x1a);
pub const SIDEBAR_ACTIVE: Color32 = Color32::from_rgb(0x2b, 0x2b, 0x30);
pub const SIDEBAR_MUTED: Color32 = Color32::from_rgb(0x8c, 0x8c, 0x96);
pub const SIDEBAR_TEXT: Color32 = Color32::from_rgb(0xd2, 0xd2, 0xd8);
pub const SUCCESS: Color32 = Color32::from_rgb(0x4a, 0xde, 0x80);
pub const SUCCESS_SOFT: Color32 = Color32::from_rgb(0x1a, 0x2f, 0x24);
pub const DANGER: Color32 = Color32::from_rgb(0xf8, 0x71, 0x71);
pub const DANGER_SOFT: Color32 = Color32::from_rgb(0x3a, 0x20, 0x25);
pub const QUIET_BG: Color32 = Color32::from_rgb(0x32, 0x32, 0x37);
pub const QUIET_FG: Color32 = Color32::from_rgb(0xec, 0xec, 0xf0);
pub const BADGE_IDLE_BG: Color32 = Color32::from_rgb(0x2c, 0x2c, 0x31);
pub const LOG_BG: Color32 = Color32::from_rgb(0x14, 0x14, 0x16);

pub fn setup_fonts_and_style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, path) in [
        ("yahei", r"C:\Windows\Fonts\msyh.ttc"),
        ("segoe", r"C:\Windows\Fonts\segoeui.ttf"),
    ] {
        if let Ok(bytes) = fs::read(path) {
            fonts
                .font_data
                .insert(name.into(), FontData::from_owned(bytes).into());
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts.families.entry(family).or_default().insert(0, name.into());
            }
        }
    }
    if let Ok(bytes) = fs::read(Path::new(r"C:\Windows\Fonts\consola.ttf")) {
        fonts
            .font_data
            .insert("consolas".into(), FontData::from_owned(bytes).into());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "consolas".into());
    }
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = Color32::from_rgb(0x23, 0x23, 0x26);
    visuals.extreme_bg_color = LOG_BG;
    visuals.faint_bg_color = SURFACE;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT_SOFT;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.window_stroke = Stroke::new(1.0_f32, CONTROL_BORDER);

    visuals.widgets.noninteractive.bg_fill = SURFACE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);

    visuals.widgets.inactive.bg_fill = SURFACE_ELEVATED;
    visuals.widgets.inactive.weak_bg_fill = QUIET_BG;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, CONTROL_BORDER);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, QUIET_FG);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x3a, 0x3a, 0x41);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x3d, 0x3d, 0x44);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x58, 0x58, 0x62));
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.widgets.active.bg_fill = Color32::from_rgb(0x2c, 0x2c, 0x32);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);

    style.visuals = visuals;
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.5));
    style.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.5));
    style.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(20.0));
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style_of(egui::Theme::Dark, style);
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(18, 14))
}

pub fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).color(ACCENT_TEXT).strong())
        .fill(ACCENT)
        .stroke(Stroke::new(1.0_f32, ACCENT))
        .corner_radius(CornerRadius::same(6))
}

pub fn quiet_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).color(QUIET_FG))
        .fill(QUIET_BG)
        .stroke(Stroke::new(1.0_f32, CONTROL_BORDER))
        .corner_radius(CornerRadius::same(6))
}

pub fn danger_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).color(DANGER))
        .fill(DANGER_SOFT)
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x6e, 0x33, 0x3b)))
        .corner_radius(CornerRadius::same(6))
}

pub fn keycap_badge(ui: &mut egui::Ui, label: &str) {
    egui::Frame::NONE
        .fill(Color32::from_rgb(0x2e, 0x2e, 0x34))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x4a, 0x4a, 0x52)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(label).size(11.5).color(QUIET_FG));
        });
}

pub fn status_pill(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x3a, 0x3a, 0x42)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(12, 4))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(12.0).color(fg));
        });
}

/// Windows 11 Fluent-style pill toggle switch with "开" / "关" label.
pub fn fluent_toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let desired_size = Vec2::new(64.0, 20.0);
    let (total_rect, mut response) = ui.allocate_exact_size(desired_size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(total_rect) {
        let how_on = ui.ctx().animate_bool_responsive(response.id, *on);
        let painter = ui.painter();
        painter.text(
            Pos2::new(total_rect.left(), total_rect.center().y),
            egui::Align2::LEFT_CENTER,
            if *on { "开" } else { "关" },
            egui::FontId::proportional(12.5),
            if *on { TEXT } else { MUTED },
        );

        let rect = egui::Rect::from_min_size(
            Pos2::new(total_rect.right() - 40.0, total_rect.top()),
            Vec2::new(40.0, 20.0),
        );
        let radius = rect.height() * 0.5;
        let track_fill = if *on {
            if response.hovered() {
                Color32::from_rgb(0x63, 0xcc, 0xff)
            } else {
                ACCENT
            }
        } else if response.hovered() {
            Color32::from_rgb(0x35, 0x35, 0x3b)
        } else {
            Color32::from_rgb(0x27, 0x27, 0x2c)
        };
        let track_stroke = if *on {
            Stroke::NONE
        } else {
            Stroke::new(1.2_f32, Color32::from_rgb(0x88, 0x88, 0x92))
        };
        painter.rect(
            rect,
            CornerRadius::same(radius as u8),
            track_fill,
            track_stroke,
            egui::StrokeKind::Inside,
        );

        let thumb_r = radius - 3.5;
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
        let thumb_color = if *on {
            ACCENT_TEXT
        } else {
            Color32::from_rgb(0xc8, 0xc8, 0xd0)
        };
        painter.circle_filled(Pos2::new(x, rect.center().y), thumb_r, thumb_color);
    }
    response
}
