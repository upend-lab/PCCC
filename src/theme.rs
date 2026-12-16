/* ------------------------------------------------------------------ *
 * PCC design language: dark cockpit console
 * - deep ink canvas, cyan-blue accent, glass cards, flat chrome
 * ------------------------------------------------------------------ */
use std::{fs, path::Path};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Pos2, RichText, Sense,
    Rect, Stroke, Vec2,
};

pub const ACCENT: Color32 = Color32::from_rgb(0x2e, 0xd3, 0xff);
pub const ACCENT_DEEP: Color32 = Color32::from_rgb(0x1c, 0x8f, 0xd6);
pub const ACCENT_DARK_TEXT: Color32 = Color32::from_rgb(0x04, 0x1a, 0x28);
pub const CANVAS: Color32 = Color32::from_rgb(0x0a, 0x0e, 0x14);
pub const CANVAS_TOP: Color32 = Color32::from_rgb(0x12, 0x1a, 0x24);
pub const PANEL: Color32 = Color32::from_rgb(0x0f, 0x14, 0x1c);
pub const RAIL: Color32 = Color32::from_rgb(0x0b, 0x10, 0x17);
pub const CARD: Color32 = Color32::from_rgb(0x15, 0x1c, 0x26);
pub const CARD_HI: Color32 = Color32::from_rgb(0x1a, 0x23, 0x2f);
pub const INPUT: Color32 = Color32::from_rgb(0x0d, 0x13, 0x1c);
pub const BORDER: Color32 = Color32::from_rgb(0x1e, 0x2a, 0x38);
pub const BORDER_HI: Color32 = Color32::from_rgb(0x2f, 0x45, 0x5c);
pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xf2, 0xff);
pub const TEXT_SOFT: Color32 = Color32::from_rgb(0xa3, 0xb3, 0xc6);
pub const MUTED: Color32 = Color32::from_rgb(0x74, 0x85, 0x99);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0x10, 0x30, 0x45);
pub const SUCCESS: Color32 = Color32::from_rgb(0x3d, 0xd9, 0x97);
pub const SUCCESS_SOFT: Color32 = Color32::from_rgb(0x0c, 0x2a, 0x21);
pub const WARN: Color32 = Color32::from_rgb(0xff, 0xc4, 0x4d);
pub const WARN_SOFT: Color32 = Color32::from_rgb(0x2e, 0x22, 0x0c);
pub const DANGER: Color32 = Color32::from_rgb(0xff, 0x6b, 0x6b);
pub const DANGER_SOFT: Color32 = Color32::from_rgb(0x2a, 0x11, 0x15);
pub const LOG_BG: Color32 = Color32::from_rgb(0x07, 0x0b, 0x10);
pub const KEYCAP: Color32 = Color32::from_rgb(0x14, 0x1e, 0x29);
pub const BADGE_IDLE_BG: Color32 = Color32::from_rgb(0x14, 0x1f, 0x2b);

/* aliases kept so existing call sites compile */
pub const BG: Color32 = CANVAS;
pub const SURFACE: Color32 = CARD;
pub const SURFACE_ELEVATED: Color32 = CARD_HI;
pub const CONTROL_BORDER: Color32 = BORDER_HI;
pub const SIDEBAR: Color32 = RAIL;
pub const SIDEBAR_ACTIVE: Color32 = CARD;
pub const SIDEBAR_MUTED: Color32 = MUTED;
pub const SIDEBAR_TEXT: Color32 = TEXT_SOFT;
pub const ACCENT_TEXT: Color32 = ACCENT_DARK_TEXT;
pub const QUIET_BG: Color32 = Color32::from_rgb(0x17, 0x21, 0x2c);
pub const QUIET_FG: Color32 = Color32::from_rgb(0xd3, 0xe2, 0xf2);

pub const SPACE: f32 = 16.0;
pub const RADIUS: u8 = 14;

pub fn setup_fonts_and_style(ctx: &egui::Context) {
    // store a canvas gradient so panels can paint a subtle vertical wash
    let mut fonts = FontDefinitions::default();
    for (name, path) in [
        ("yahei", r"C:\Windows\Fonts\msyh.ttc"),
        ("yaheiui", r"C:\Windows\Fonts\msyh.ttc"),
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

    let style = (*ctx.style_of(egui::Theme::Dark)).clone();
    let mut visuals = egui::Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = CANVAS;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = LOG_BG;
    visuals.faint_bg_color = CARD;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = ACCENT_SOFT;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.window_corner_radius = CornerRadius::same(RADIUS);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(10);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.inactive.bg_fill = CARD_HI;
    visuals.widgets.inactive.weak_bg_fill = QUIET_BG;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_HI);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(10);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, QUIET_FG);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x21, 0x2e, 0x3d);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x24, 0x33, 0x44);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.2_f32, Color32::from_rgb(0x3d, 0x5b, 0x77));
    visuals.widgets.hovered.corner_radius = CornerRadius::same(10);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.active.bg_fill = ACCENT_SOFT;
    visuals.widgets.active.weak_bg_fill = ACCENT_SOFT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, ACCENT);
    visuals.widgets.active.corner_radius = CornerRadius::same(10);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.open.bg_fill = ACCENT_SOFT;
    visuals.widgets.open.weak_bg_fill = ACCENT_SOFT;
    visuals.widgets.open.bg_stroke = Stroke::new(1.2_f32, ACCENT);
    visuals.widgets.open.corner_radius = CornerRadius::same(10);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT);

    let mut s = style;
    s.visuals = visuals;
    s.spacing.item_spacing = Vec2::new(10.0, 10.0);
    s.spacing.button_padding = Vec2::new(14.0, 7.0);
    s.spacing.window_margin = egui::Margin::symmetric(18, 18);
    s.spacing.menu_margin = egui::Margin::symmetric(10, 6);
    s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.5));
    s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
    s.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(11.5));
    s.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(18.0));
    s.text_styles.insert(egui::TextStyle::Monospace, egui::FontId::monospace(12.0));
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style_of(egui::Theme::Dark, s);
}

/* ---------------- layout primitives ---------------- */

pub fn card_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(egui::Margin::symmetric(20, 18))
}

/// Paint a soft vertical gradient background behind the given rect.
pub fn canvas_wash(ui: &egui::Ui, rect: Rect) {
    let painter = ui.painter();
    let steps = 24;
    let h = rect.height() / steps as f32;
    for i in 0..steps {
        let t = i as f32 / steps as f32;
        let top = CANVAS_TOP;
        let bottom = CANVAS;
        let c = Color32::from_rgb(
            lerp_u8(top.r(), bottom.r(), t),
            lerp_u8(top.g(), bottom.g(), t),
            lerp_u8(top.b(), bottom.b(), t),
        );
        let y0 = rect.top() + h * i as f32;
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.left(), y0),
                Pos2::new(rect.right(), y0 + h + 0.6),
            ),
            CornerRadius::same(0),
            c,
        );
    }
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8
}

pub fn inner_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(INPUT)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(14, 12))
}

pub fn page_header(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(20.0).strong());
            ui.add_space(2.);
            ui.label(RichText::new(subtitle).size(12.5).color(MUTED));
        });
    });
}

pub fn section_title(ui: &mut egui::Ui, title: &str, hint: &str) {
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(14.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(hint).size(11.5).color(MUTED));
            });
        });
    });
}

pub fn divider(ui: &mut egui::Ui) {
    ui.add_space(4.);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(0),
        Color32::from_rgb(0x1a, 0x25, 0x32),
    );
    ui.add_space(6.);
}

/* ---------------- controls ---------------- */

pub fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).color(ACCENT_DARK_TEXT).strong())
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(10))
        .min_size(Vec2::new(0.0, 32.0))
}

pub fn quiet_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).color(QUIET_FG))
        .fill(QUIET_BG)
        .stroke(Stroke::new(1.0_f32, BORDER_HI))
        .corner_radius(CornerRadius::same(10))
        .min_size(Vec2::new(0.0, 32.0))
}

pub fn danger_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).color(DANGER).strong())
        .fill(DANGER_SOFT)
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x59, 0x24, 0x2c)))
        .corner_radius(CornerRadius::same(10))
        .min_size(Vec2::new(0.0, 32.0))
}

pub fn keycap_badge(ui: &mut egui::Ui, label: &str) {
    egui::Frame::NONE
        .fill(KEYCAP)
        .stroke(Stroke::new(1.0_f32, BORDER_HI))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(label).size(11.5).color(QUIET_FG));
        });
}

pub fn status_pill(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, BORDER_HI))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(egui::Margin::symmetric(12, 4))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(12.0).color(fg).strong());
        });
}

pub fn metric_tile(ui: &mut egui::Ui, label: &str, value: &str, hint: &str, tone: Color32) {
    egui::Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(14, 13))
        .show(ui, |ui| {
            ui.set_width(176.0);
            ui.set_height(64.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).size(11.0).color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(hint).size(10.5).color(tone));
                    });
                });
                ui.add_space(2.);
                ui.label(RichText::new(value).size(19.0).strong());
            });
        });
}

/* ---------------- fluent toggle (refined) ---------------- */

pub fn fluent_toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let desired_size = Vec2::new(66.0, 22.0);
    let (total_rect, mut response) = ui.allocate_exact_size(desired_size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(total_rect) {
        let anim = ui.ctx().animate_bool_responsive(response.id, *on);
        let painter = ui.painter();
        painter.text(
            Pos2::new(total_rect.left(), total_rect.center().y),
            egui::Align2::LEFT_CENTER,
            if *on { "开" } else { "关" },
            egui::FontId::proportional(12.0),
            if *on { TEXT } else { MUTED },
        );
        let rect = egui::Rect::from_min_size(
            Pos2::new(total_rect.right() - 42.0, total_rect.top()),
            Vec2::new(42.0, 22.0),
        );
        let radius = rect.height() * 0.5;
        let track = if *on {
            if response.hovered() {
                Color32::from_rgb(0x63, 0xdf, 0xff)
            } else {
                ACCENT
            }
        } else if response.hovered() {
            Color32::from_rgb(0x25, 0x31, 0x3e)
        } else {
            Color32::from_rgb(0x16, 0x1f, 0x28)
        };
        painter.rect(
            rect,
            CornerRadius::same(radius as u8),
            track,
            if *on {
                Stroke::NONE
            } else {
                Stroke::new(1.2_f32, Color32::from_rgb(0x6c, 0x7d, 0x8f))
            },
            egui::StrokeKind::Inside,
        );
        let thumb = radius - 3.0;
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), anim);
        painter.circle_filled(
            Pos2::new(x, rect.center().y),
            thumb,
            if *on {
                ACCENT_DARK_TEXT
            } else {
                Color32::from_rgb(0xba, 0xc6, 0xd2)
            },
        );
    }
    response
}

/* ---------------- vector icons ---------------- */

pub fn icon(ui: &mut egui::Ui, kind: IconKind, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let s = size;
    let c = rect.center();
    let stroke = Stroke::new((s * 0.1).max(1.2), color);
    let thin = Stroke::new((s * 0.075).max(1.0), color);
    match kind {
        IconKind::Console => {
            p.circle_stroke(c, s * 0.42, thin);
            let a = rect.center() + Vec2::new(s * 0.18, -s * 0.18);
            p.circle_filled(a, s * 0.11, color);
        }
        IconKind::Profiles => {
            for (i, dy) in [-s * 0.2, 0.0, s * 0.2].into_iter().enumerate() {
                p.rect_filled(
                    egui::Rect::from_center_size(
                        Pos2::new(c.x, c.y + dy),
                        Vec2::new(s * (0.66 - i as f32 * 0.1), s * 0.1),
                    ),
                    CornerRadius::same(2),
                    color,
                );
            }
        }
        IconKind::Video => {
            p.rect_filled(
                egui::Rect::from_center_size(c, Vec2::new(s * 0.62, s * 0.42)),
                CornerRadius::same(3),
                color,
            );
            p.line_segment(
                [
                    Pos2::new(c.x + s * 0.3, c.y + s * 0.14),
                    Pos2::new(c.x + s * 0.3, c.y - s * 0.26),
                ],
                stroke,
            );
        }
        IconKind::Logs => {
            for dy in [-s * 0.24, 0.0, s * 0.24] {
                p.line_segment(
                    [
                        Pos2::new(c.x - s * 0.3, c.y + dy),
                        Pos2::new(c.x + s * 0.3, c.y + dy),
                    ],
                    Stroke::new((s * 0.09).max(1.4), color),
                );
            }
        }
        IconKind::Update => {
            p.circle_stroke(c, s * 0.36, thin);
            p.line_segment(
                [Pos2::new(c.x, c.y - s * 0.36), Pos2::new(c.x, c.y + s * 0.1)],
                Stroke::new((s * 0.12).max(1.6), color),
            );
        }
        IconKind::Power => {
            p.circle_stroke(c, s * 0.4, thin);
            p.line_segment(
                [Pos2::new(c.x, c.y - s * 0.4), Pos2::new(c.x, c.y + s * 0.12)],
                Stroke::new((s * 0.12).max(1.6), color),
            );
        }
        IconKind::Phone => {
            p.rect_filled(
                egui::Rect::from_center_size(c, Vec2::new(s * 0.36, s * 0.62)),
                CornerRadius::same(4),
                color,
            );
        }
        IconKind::Fullscreen => {
            let corners = [
                ([-0.42, -0.42], [0.1, -0.3]),
                ([-0.3, -0.42], [-0.42, 0.1]),
                ([0.42, 0.42], [-0.1, 0.3]),
                ([0.3, 0.42], [0.42, -0.1]),
            ];
            for ([bx, by], [ex, ey]) in corners {
                p.line_segment(
                    [
                        Pos2::new(c.x + s * bx, c.y + s * by),
                        Pos2::new(c.x + s * ex, c.y + s * ey),
                    ],
                    Stroke::new((s * 0.11).max(1.4), color),
                );
            }
        }
        IconKind::Keyboard => {
            p.rect_filled(
                egui::Rect::from_center_size(c, Vec2::new(s * 0.72, s * 0.46)),
                CornerRadius::same(3),
                Color32::TRANSPARENT,
            );
            p.rect_stroke(
                egui::Rect::from_center_size(c, Vec2::new(s * 0.72, s * 0.46)),
                CornerRadius::same(3),
                thin,
                egui::StrokeKind::Inside,
            );
            for dx in [-s * 0.2, 0.0, s * 0.2] {
                p.rect_filled(
                    egui::Rect::from_center_size(Pos2::new(c.x + dx, c.y - s * 0.1), Vec2::new(s * 0.09, s * 0.09)),
                    CornerRadius::same(1),
                    color,
                );
            }
            p.rect_filled(
                egui::Rect::from_center_size(Pos2::new(c.x, c.y + s * 0.12), Vec2::new(s * 0.3, s * 0.08)),
                CornerRadius::same(1),
                color,
            );
        }
        IconKind::Hand => {
            p.rect_filled(
                egui::Rect::from_center_size(c, Vec2::new(s * 0.16, s * 0.34)),
                CornerRadius::same(3),
                color,
            );
            for dx in [-s * 0.16, s * 0.16] {
                p.rect_filled(
                    egui::Rect::from_min_size(Pos2::new(c.x + dx - s * 0.05, c.y - s * 0.3), Vec2::new(s * 0.1, s * 0.2)),
                    CornerRadius::same(3),
                    color,
                );
            }
        }
        IconKind::Pill => {
            p.rect_filled(
                egui::Rect::from_center_size(c, Vec2::new(s * 0.16, s * 0.52)),
                CornerRadius::same((s * 0.08) as u8),
                color,
            );
        }
        IconKind::Dot => {
            p.circle_filled(c, s * 0.3, color);
        }
        IconKind::Link => {
            p.rect_filled(
                egui::Rect::from_center_size(c, Vec2::new(s * 0.5, s * 0.3)),
                CornerRadius::same(4),
                color,
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Console,
    Profiles,
    Video,
    Logs,
    Update,
    Power,
    Phone,
    Fullscreen,
    Keyboard,
    Hand,
    Pill,
    Dot,
    Link,
}
