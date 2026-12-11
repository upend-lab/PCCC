use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use serde_json::{Map, Value};

use pccc_core::sensitivity::{
    active_alignment, parse_positive_str, DesktopAlignment, GAMES,
};

use super::theme::{primary_button, quiet_button, ACCENT, ACCENT_SOFT, BG, BORDER, MUTED, SURFACE};

pub struct DesktopSensitivityState {
    pub mouse: Map<String, Value>,
    pub game: String,
    pub base_x: f64,
    pub base_y: f64,
    pub reference_sensitivity: String,
    pub reference_cm360: String,
    pub target_sensitivity: String,
    pub project_cm360: String,
    pub error_banner: Option<String>,
    pub session_path: std::path::PathBuf,
    pub session_gen: u64,
    pub session_id: u64,
}

impl DesktopSensitivityState {
    pub fn new(
        mouse: Map<String, Value>,
        session_path: std::path::PathBuf,
        session_gen: u64,
        session_id: u64,
    ) -> Self {
        let fallback = mouse
            .get("sensitivity")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0003);
        let mut base_x = mouse
            .get("sensitivity_x")
            .and_then(|v| v.as_f64())
            .unwrap_or(fallback);
        let mut base_y = mouse
            .get("sensitivity_y")
            .and_then(|v| v.as_f64())
            .unwrap_or(fallback);

        let alignment = active_alignment(&mouse).ok().flatten();
        let mut game = "delta_force".to_string();
        let mut reference_sensitivity = String::new();
        let mut reference_cm360 = String::new();
        let mut target_sensitivity = String::new();
        let mut project_cm360 = String::new();

        if let Some(align) = alignment {
            game = align.game;
            base_x = align.base_x;
            base_y = align.base_y;
            reference_sensitivity = format!("{}", align.reference_sensitivity);
            reference_cm360 = format!("{}", align.reference_cm360);
            target_sensitivity = format!("{}", align.target_sensitivity);
            project_cm360 = format!("{}", align.project_cm360);
        }

        Self {
            mouse,
            game,
            base_x,
            base_y,
            reference_sensitivity,
            reference_cm360,
            target_sensitivity,
            project_cm360,
            error_banner: None,
            session_path,
            session_gen,
            session_id,
        }
    }

    fn candidate(&self) -> Result<DesktopAlignment, String> {
        let ref_sens = parse_positive_str(&self.reference_sensitivity, "端游测量时的灵敏度", 1e9)
            .map_err(|e| e.to_string())?;
        let ref_cm = parse_positive_str(&self.reference_cm360, "端游转一圈距离", 1e9)
            .map_err(|e| e.to_string())?;
        let tgt_sens = parse_positive_str(&self.target_sensitivity, "目标端游灵敏度", 1e9)
            .map_err(|e| e.to_string())?;
        let proj_cm = parse_positive_str(&self.project_cm360, "项目转一圈距离", 1e9)
            .map_err(|e| e.to_string())?;
        DesktopAlignment::new(
            self.game.clone(),
            ref_sens,
            ref_cm,
            tgt_sens,
            proj_cm,
            self.base_x,
            self.base_y,
        )
        .map_err(|e| e.to_string())
    }

    fn recalibrate(&mut self) {
        let fallback = self
            .mouse
            .get("sensitivity")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0003);
        self.base_x = self
            .mouse
            .get("sensitivity_x")
            .and_then(|v| v.as_f64())
            .unwrap_or(fallback);
        self.base_y = self
            .mouse
            .get("sensitivity_y")
            .and_then(|v| v.as_f64())
            .unwrap_or(fallback);
        self.project_cm360.clear();
        self.error_banner = None;
    }

    /// Returns `Some(Ok(alignment))` on save, `Some(Err(()))` on cancel, `None` while open.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Result<DesktopAlignment, ()>> {
        let mut outcome: Option<Result<DesktopAlignment, ()>> = None;
        egui::Window::new("端游灵敏度对齐 · 实测校准")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fixed_size([740.0, 560.0])
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(BG)
                    .inner_margin(egui::Margin::same(22)),
            )
            .show(ctx, |ui| {
                ui.label(RichText::new("端游灵敏度校准").size(20.0).strong());
                ui.label(
                    RichText::new("用两次实测距离对齐水平转向，垂直方向保持当前比例。").color(MUTED),
                );
                ui.add_space(10.0);

                egui::Frame::NONE
                    .fill(ACCENT_SOFT)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.columns(3, |cols| {
                            for (i, (title, detail)) in [
                                ("01  统一测量条件", "固定 DPI、关闭转向加速\n保持相同腰射 / 开镜状态"),
                                ("02  测量转向距离", "分别在端游与当前项目中\n测量水平转一整圈的距离"),
                                ("03  填写并预览", "首次目标灵敏度与测量值相同\n确认结果后保存并应用"),
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                cols[i].label(RichText::new(title).color(ACCENT).strong());
                                cols[i].label(RichText::new(detail).size(12.0).color(MUTED));
                            }
                        });
                    });

                ui.add_space(12.0);
                egui::Frame::NONE
                    .fill(SURFACE)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("校准配置").size(14.0).strong());
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let current_label = GAMES
                                    .iter()
                                    .find(|(k, _)| *k == self.game)
                                    .map(|(_, l)| *l)
                                    .unwrap_or(GAMES[0].1);
                                let prev_game = self.game.clone();
                                egui::ComboBox::from_id_salt("desktop_game_combo")
                                    .selected_text(current_label)
                                    .width(260.0)
                                    .show_ui(ui, |ui| {
                                        for (key, label) in GAMES {
                                            ui.selectable_value(
                                                &mut self.game,
                                                key.to_string(),
                                                label,
                                            );
                                        }
                                    });
                                if self.game != prev_game {
                                    self.reference_sensitivity.clear();
                                    self.reference_cm360.clear();
                                    self.target_sensitivity.clear();
                                }
                            });
                        });
                        ui.separator();

                        ui.columns(2, |cols| {
                            cols[0].label(RichText::new("端游测量").color(ACCENT).strong());
                            cols[0].add_space(4.0);
                            cols[0].label("端游测量时的灵敏度");
                            cols[0].horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.reference_sensitivity)
                                        .desired_width(120.0),
                                );
                                ui.label(RichText::new("游戏设置中的数值").size(12.0).color(MUTED));
                            });
                            cols[0].add_space(6.0);
                            cols[0].label("端游转一圈距离");
                            cols[0].horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.reference_cm360)
                                        .desired_width(120.0),
                                );
                                ui.label(RichText::new("cm / 360°").size(12.0).color(MUTED));
                            });

                            cols[1].label(RichText::new("目标与项目").color(ACCENT).strong());
                            cols[1].add_space(4.0);
                            cols[1].label("想使用的端游灵敏度");
                            cols[1].horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.target_sensitivity)
                                        .desired_width(120.0),
                                );
                                ui.label(
                                    RichText::new("与测量值相同 = 实测对齐")
                                        .size(12.0)
                                        .color(MUTED),
                                );
                            });
                            cols[1].add_space(6.0);
                            cols[1].label("项目基准转一圈距离");
                            cols[1].horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.project_cm360)
                                        .desired_width(120.0),
                                );
                                ui.label(
                                    RichText::new("cm / 360°，使用下方基准系数")
                                        .size(12.0)
                                        .color(MUTED),
                                );
                            });
                        });

                        ui.add_space(10.0);
                        egui::Frame::NONE
                            .fill(BG)
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(egui::Margin::same(10))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "项目测量基准：水平 {:.6} / 垂直 {:.6}",
                                            self.base_x, self.base_y
                                        ))
                                        .size(12.0)
                                        .color(MUTED),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("以当前项目速度重新校准").clicked() {
                                                self.recalibrate();
                                            }
                                        },
                                    );
                                });
                            });
                    });

                ui.add_space(10.0);
                let cand = self.candidate();
                egui::Frame::NONE
                    .fill(ACCENT_SOFT)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.label(RichText::new("校准结果预览").color(ACCENT).strong());
                        let text = match &cand {
                            Ok(a) => {
                                let (sx, sy) = a.gains();
                                format!(
                                    "目标转一圈：{:.4} cm / 360°（测量时 DPI）\n应用系数：水平 {:.8} / 垂直 {:.8}",
                                    a.target_cm360(),
                                    sx,
                                    sy
                                )
                            }
                            Err(err) => format!("待完成校准：{err}"),
                        };
                        ui.label(RichText::new(text).color(ACCENT));
                    });

                if let Some(ref err) = self.error_banner {
                    ui.add_space(6.0);
                    ui.label(RichText::new(err).color(Color32::from_rgb(0xd6, 0x4f, 0x5f)));
                }

                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "实测换算：未内置游戏官方系数；目标数值变化按线性比例换算。\n\
                        FOV、镜头倍率与手游触屏灵敏度需另行校准；更换配置、触屏设置或画面方向后请重新测量。\n\
                        保存会暂停捕获。关闭此窗口后，点击「开始捕获」体验。",
                    )
                    .size(11.5)
                    .color(MUTED),
                );
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save_btn = ui.add_enabled(cand.is_ok(), primary_button("保存并应用"));
                    if save_btn.clicked() {
                        match cand {
                            Ok(a) => outcome = Some(Ok(a)),
                            Err(err) => self.error_banner = Some(err),
                        }
                    }
                    if ui.add(quiet_button("取消")).clicked() {
                        outcome = Some(Err(()));
                    }
                });
            });
        outcome
    }
}
