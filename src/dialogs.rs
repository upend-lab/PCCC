use anyhow::{Context, Result};
use eframe::egui::{self, CornerRadius, RichText, Stroke};
use serde_json::{Value, json};

use crate::{
    backend::EditKind,
    editor_ui::number,
    motion::TouchMotion,
    profile::Profile,
    sensitivity::DesktopAlignment,
    storage::ProfileSession,
    theme::{ACCENT, ACCENT_SOFT, BG, BORDER, DANGER, MUTED, SURFACE, primary_button, quiet_button},
};

pub struct SettingsDialog {
    pub open: bool,
    pub kind: EditKind,
    pub session: ProfileSession,
    pub source: Profile,
    pub error: String,
    form: Value,
    alignment_fields: [String; 4],
    game: String,
    base: [f64; 2],
}

impl SettingsDialog {
    pub fn new(kind: EditKind, session: ProfileSession, source: Profile) -> Self {
        let active = DesktopAlignment::active(&source.value["mouse"]).ok().flatten();
        let sx = source.mouse.sensitivity_x.unwrap_or(source.mouse.sensitivity);
        let sy = source.mouse.sensitivity_y.unwrap_or(source.mouse.sensitivity);
        let base = active.as_ref().map_or([sx, sy], |a| [a.base_x, a.base_y]);
        let game = active.as_ref().map_or("delta_force".into(), |a| a.game.clone());
        let fields = active.as_ref().map_or_else(
            || std::array::from_fn(|_| String::new()),
            |a| {
                [
                    a.reference_sensitivity.to_string(),
                    a.reference_cm360.to_string(),
                    a.target_sensitivity.to_string(),
                    a.project_cm360.to_string(),
                ]
            },
        );
        let form = match kind {
            EditKind::Motion => source.value["touch_motion"].clone(),
            _ => json!({"sensitivity_x": sx, "sensitivity_y": sy}),
        };
        Self {
            open: true,
            kind,
            session,
            source,
            error: String::new(),
            form,
            alignment_fields: fields,
            game,
            base,
        }
    }

    pub fn title(&self) -> &str {
        match self.kind {
            EditKind::Sensitivity => "鼠标灵敏度",
            EditKind::Motion => "触控手感",
            EditKind::Alignment => "端游灵敏度对齐 · 实测校准",
            _ => "设置",
        }
    }

    fn alignment(&self) -> Result<DesktopAlignment> {
        let parse = |i: usize| {
            self.alignment_fields[i].trim().parse::<f64>().with_context(|| {
                format!(
                    "请填写{}",
                    [
                        "端游测量时的灵敏度",
                        "端游转一圈距离",
                        "目标端游灵敏度",
                        "项目基准转一圈距离"
                    ][i]
                )
            })
        };
        let result = DesktopAlignment {
            game: self.game.clone(),
            reference_sensitivity: parse(0)?,
            reference_cm360: parse(1)?,
            target_sensitivity: parse(2)?,
            project_cm360: parse(3)?,
            base_x: self.base[0],
            base_y: self.base[1],
        };
        result.validate()?;
        Ok(result)
    }

    fn candidate(&self) -> Result<Profile> {
        match self.kind {
            EditKind::Motion => {
                let motion: TouchMotion = serde_json::from_value(self.form.clone())?;
                motion.validate()?;
                self.source
                    .with_value(|v| v["touch_motion"] = self.form.clone())
            }
            EditKind::Alignment => {
                let alignment = self.alignment()?;
                let mut value = self.source.value.clone();
                alignment.apply(&mut value["mouse"])?;
                Profile::compile(value)
            }
            _ => self.source.with_value(|v| {
                for key in ["sensitivity_x", "sensitivity_y"] {
                    v["mouse"][key] = self.form[key].clone();
                }
                v["mouse"]["sensitivity"] = self.form["sensitivity_x"].clone();
            }),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, busy: bool) -> Option<Profile> {
        let mut saved = None;
        let id = egui::ViewportId::from_hash_of(("settings", self.session.sequence));
        ctx.show_viewport_immediate(
            id,
            egui::ViewportBuilder::default()
                .with_title(self.title())
                .with_inner_size(if self.kind == EditKind::Alignment {
                    [760., 650.]
                } else {
                    [540., 440.]
                })
                .with_min_inner_size([460., 360.]),
            |ui, _| {
                if ui.input(|i| i.viewport().close_requested()) {
                    self.open = false;
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(BG).inner_margin(24))
                    .show(ui, |ui| {
                        ui.heading(self.title());
                        ui.add_space(12.);
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            match self.kind {
                                EditKind::Sensitivity => {
                                    ui.label(
                                        RichText::new("分别调整水平和垂直视角速度。数值越大，转向越快。")
                                            .color(MUTED),
                                    );
                                    ui.add_space(12.);
                                    number(ui, "水平系数", &mut self.form, "sensitivity_x", 0.0003, 0.000001);
                                    number(ui, "垂直系数", &mut self.form, "sensitivity_y", 0.0003, 0.000001);
                                    ui.add_space(10.);
                                    ui.label(
                                        RichText::new("保存后暂停捕获，重新开始捕获即可体验。")
                                            .color(MUTED),
                                    );
                                }
                                EditKind::Motion => {
                                    ui.label(
                                        RichText::new("调整点击、摇杆及视角抬指的节奏。").color(MUTED),
                                    );
                                    ui.add_space(8.);
                                    ui.horizontal_wrapped(|ui| {
                                        for (name, preset) in TouchMotion::presets() {
                                            if ui.add(quiet_button(name)).clicked() {
                                                self.form = serde_json::to_value(preset).unwrap();
                                            }
                                        }
                                    });
                                    ui.separator();
                                    for (key, label, default) in [
                                        ("tap_ms", "点按持续时间 ms", 32.),
                                        ("joystick_ms", "摇杆过渡 ms", 45.),
                                        ("look_lift_ms", "视角碰边抬指间隔 ms", 12.),
                                        ("look_idle_ms", "视角静止抬指等待 ms", 140.),
                                    ] {
                                        number(ui, label, &mut self.form, key, default, 1.);
                                    }
                                    ui.label(
                                        RichText::new(
                                            "0 关闭对应效果。平滑会增加过渡时间；按住类按键仍由实际松开决定。",
                                        )
                                        .size(12.0)
                                        .color(MUTED),
                                    );
                                }
                                EditKind::Alignment => {
                                    ui.label(
                                        RichText::new("用两次实测距离对齐水平转向，垂直方向保持当前比例。")
                                            .color(MUTED),
                                    );
                                    ui.add_space(10.);
                                    egui::Frame::NONE
                                        .fill(SURFACE)
                                        .stroke(Stroke::new(1.0_f32, BORDER))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(12)
                                        .show(ui, |ui| {
                                            ui.label("① 固定鼠标 DPI，并关闭转向加速");
                                            ui.label("② 分别测量端游与项目水平转一整圈的距离");
                                            ui.label("③ 填写测量值，预览后保存应用");
                                        });
                                    ui.add_space(10.);
                                    egui::ComboBox::from_label("校准游戏")
                                        .selected_text(if self.game == "delta_force" {
                                            "三角洲行动 / Delta Force"
                                        } else {
                                            "自定义端游"
                                        })
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.game,
                                                "delta_force".into(),
                                                "三角洲行动 / Delta Force",
                                            );
                                            ui.selectable_value(
                                                &mut self.game,
                                                "custom".into(),
                                                "自定义端游",
                                            );
                                        });
                                    ui.add_space(10.);
                                    egui::Grid::new(("alignment", self.session.sequence))
                                        .spacing([18., 14.])
                                        .show(ui, |ui| {
                                            for (i, label) in [
                                                "端游测量时的灵敏度",
                                                "端游转一圈距离（cm / 360°）",
                                                "目标端游灵敏度",
                                                "项目基准转一圈距离（cm / 360°）",
                                            ]
                                            .iter()
                                            .enumerate()
                                            {
                                                ui.label(*label);
                                                ui.text_edit_singleline(&mut self.alignment_fields[i]);
                                                ui.end_row();
                                            }
                                        });
                                    ui.add_space(12.);
                                    ui.label(
                                        RichText::new(format!(
                                            "基准水平系数 {:.9} / 垂直系数 {:.9}",
                                            self.base[0], self.base[1]
                                        ))
                                        .color(MUTED),
                                    );
                                    if ui.add(quiet_button("以当前项目速度重新校准")).clicked() {
                                        self.base = [
                                            self.source
                                                .mouse
                                                .sensitivity_x
                                                .unwrap_or(self.source.mouse.sensitivity),
                                            self.source
                                                .mouse
                                                .sensitivity_y
                                                .unwrap_or(self.source.mouse.sensitivity),
                                        ];
                                        self.alignment_fields[3].clear();
                                    }
                                    ui.add_space(12.);
                                    egui::Frame::NONE
                                        .fill(ACCENT_SOFT)
                                        .stroke(Stroke::new(1.0_f32, BORDER))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(12)
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            match self.alignment() {
                                                Ok(a) => {
                                                    let [x, y] = a.gains();
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "目标 {:.4} cm / 360°\n水平系数 {x:.9} / 垂直系数 {y:.9}",
                                                            a.target_cm360()
                                                        ))
                                                        .color(ACCENT),
                                                    );
                                                }
                                                Err(_) => {
                                                    ui.label(
                                                        RichText::new("填写完整测量值后显示换算预览。")
                                                            .color(MUTED),
                                                    );
                                                }
                                            }
                                        });
                                    ui.add_space(10.);
                                    ui.label(
                                        RichText::new(
                                            "未内置游戏官方转向系数；目标灵敏度按线性比例换算。FOV、镜头倍率与手游触屏灵敏度需另行校准。更改配置或测量条件后请重新测量。",
                                        )
                                        .size(12.0)
                                        .color(MUTED),
                                    );
                                }
                                _ => {}
                            }
                            if !self.error.is_empty() {
                                ui.add_space(8.);
                                ui.label(RichText::new(&self.error).color(DANGER));
                            }
                            ui.add_space(18.);
                            ui.horizontal(|ui| {
                                if ui.add(quiet_button("取消")).clicked() {
                                    self.open = false;
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add_enabled(!busy, primary_button("保存并应用"))
                                            .clicked()
                                        {
                                            match self.candidate() {
                                                Ok(profile) => saved = Some(profile),
                                                Err(error) => self.error = format!("{error:#}"),
                                            }
                                        }
                                    },
                                );
                            });
                        });
                    });
            },
        );
        saved
    }
}
