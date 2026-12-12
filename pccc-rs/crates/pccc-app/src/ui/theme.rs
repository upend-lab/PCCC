use std::fs;
use std::path::Path;

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke};

pub const BG: Color32 = Color32::from_rgb(0xf3, 0xf5, 0xf9);
pub const SURFACE: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
pub const BORDER: Color32 = Color32::from_rgb(0xe2, 0xe8, 0xf0);
pub const TEXT: Color32 = Color32::from_rgb(0x17, 0x24, 0x3b);
pub const MUTED: Color32 = Color32::from_rgb(0x6b, 0x78, 0x90);
pub const ACCENT: Color32 = Color32::from_rgb(0x32, 0x64, 0xef);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0xed, 0xf2, 0xff);
pub const SIDEBAR: Color32 = Color32::from_rgb(0x11, 0x1c, 0x31);
pub const SIDEBAR_ACTIVE: Color32 = Color32::from_rgb(0x27, 0x3b, 0x65);
pub const SIDEBAR_MUTED: Color32 = Color32::from_rgb(0x82, 0x92, 0xb0);
pub const SIDEBAR_TEXT: Color32 = Color32::from_rgb(0xa6, 0xb4, 0xcc);
pub const SUCCESS: Color32 = Color32::from_rgb(0x14, 0x85, 0x68);
pub const SUCCESS_SOFT: Color32 = Color32::from_rgb(0xea, 0xf6, 0xf1);
pub const DANGER: Color32 = Color32::from_rgb(0xd6, 0x4f, 0x5f);
pub const DANGER_SOFT: Color32 = Color32::from_rgb(0xff, 0xf0, 0xf1);
pub const QUIET_BG: Color32 = Color32::from_rgb(0xf2, 0xf5, 0xfa);
pub const QUIET_FG: Color32 = Color32::from_rgb(0x4d, 0x60, 0x7e);
pub const BADGE_IDLE_BG: Color32 = Color32::from_rgb(0xe7, 0xeb, 0xf2);

pub fn setup_fonts_and_style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let cjk_candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
    ];
    for candidate in cjk_candidates {
        let p = Path::new(candidate);
        if p.is_file() {
            if let Ok(bytes) = fs::read(p) {
                fonts
                    .font_data
                    .insert("win_cjk".to_owned(), FontData::from_owned(bytes).into());
                if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
                    list.insert(0, "win_cjk".to_owned());
                }
                if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
                    list.push("win_cjk".to_owned());
                }
                break;
            }
        }
    }
    let mono_path = Path::new(r"C:\Windows\Fonts\consola.ttf");
    if mono_path.is_file() {
        if let Ok(bytes) = fs::read(mono_path) {
            fonts
                .font_data
                .insert("win_consolas".to_owned(), FontData::from_owned(bytes).into());
            if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
                list.insert(0, "win_consolas".to_owned());
            }
        }
    }
    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = SURFACE;
    visuals.faint_bg_color = QUIET_BG;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT_SOFT;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.noninteractive.bg_fill = SURFACE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);
    visuals.widgets.inactive.bg_fill = SURFACE;
    visuals.widgets.inactive.weak_bg_fill = QUIET_BG;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0xf1, 0xf4, 0xfa);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0xe7, 0xed, 0xf7);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0xbc, 0xc8, 0xdd));
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.bg_fill = Color32::from_rgb(0xe5, 0xeb, 0xf7);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    ctx.set_style(style);
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(18))
}

pub fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).color(Color32::WHITE).strong())
        .fill(ACCENT)
        .stroke(Stroke::new(1.0_f32, ACCENT))
        .corner_radius(CornerRadius::same(6))
}

pub fn quiet_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).color(QUIET_FG))
        .fill(QUIET_BG)
        .stroke(Stroke::new(1.0_f32, QUIET_BG))
        .corner_radius(CornerRadius::same(6))
}

pub fn danger_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).color(DANGER))
        .fill(DANGER_SOFT)
        .stroke(Stroke::new(1.0_f32, DANGER_SOFT))
        .corner_radius(CornerRadius::same(6))
}
