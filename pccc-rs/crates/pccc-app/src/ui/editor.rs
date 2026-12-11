use std::f32::consts::TAU;
use std::path::PathBuf;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use image::ImageFormat;
use serde_json::{Map, Value};

use pccc_core::profile::{
    compile_profile_value, joystick_keys, joystick_radii, move_binding, normalize_key,
    with_joystick_direction, with_joystick_geometry, with_mouse_geometry, with_new_binding,
    with_peace_joystick, BindingKind, CompiledProfile, Direction, EditHistory,
};
use pccc_core::profile_store::save_profile;

use crate::win_input::is_key_down_async;

use super::theme::{
    danger_button, primary_button, quiet_button, ACCENT, ACCENT_SOFT, BG, BORDER, DANGER, MUTED,
    SURFACE,
};

const MARK_RADIUS: f32 = 11.0;
const COLOR_JOYSTICK: Color32 = Color32::from_rgb(0x22, 0xc5, 0x5e);
const COLOR_HOLD: Color32 = Color32::from_rgb(0xef, 0x44, 0x44);
const COLOR_TAP: Color32 = Color32::from_rgb(0x3b, 0x82, 0xf6);
const COLOR_BOUNDS: Color32 = Color32::from_rgb(0xfa, 0xcc, 0x15);
const COLOR_ORIGIN: Color32 = Color32::from_rgb(0x38, 0xbd, 0xf8);
const KEEP_DIRECTION: &str = "保留当前端点";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditMode {
    Joystick,
    Origin,
    Bounds,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DragTarget {
    Key(String),
    Origin,
    BoundsMove,
    CornerNW,
    CornerNE,
    CornerSW,
    CornerSE,
}

struct AddKeyDialogState {
    kind: BindingKind,
    direction: Option<Direction>,
    captured_name: String,
    error: Option<String>,
    prev_lshift: bool,
    prev_rshift: bool,
    prev_caps: bool,
}

impl Default for AddKeyDialogState {
    fn default() -> Self {
        Self {
            kind: BindingKind::Tap,
            direction: None,
            captured_name: "等待按键…".into(),
            error: None,
            prev_lshift: is_key_down_async(0xA0),
            prev_rshift: is_key_down_async(0xA1),
            prev_caps: is_key_down_async(0x14),
        }
    }
}

#[derive(Clone)]
struct FormField {
    key: String,
    label: String,
    value: String,
    choices: Option<Vec<String>>,
}

#[derive(Clone, Copy)]
enum FormKind {
    JoystickGeom,
    JoystickDirection,
    MouseGeom,
    BindingProps,
    MouseProps,
}

struct PropertyFormState {
    title: String,
    kind: FormKind,
    target_key: Option<String>,
    fields: Vec<FormField>,
    error: Option<String>,
}

pub enum EditorOutcome {
    Saved(CompiledProfile),
    Cancelled,
}

pub struct KeyEditorState {
    pub profile: Value,
    pub profile_path: PathBuf,
    pub session_gen: u64,
    pub session_id: u64,
    texture: egui::TextureHandle,
    img_w: f64,
    img_h: f64,
    history: EditHistory,
    selected_key: Option<String>,
    edit_mode: Option<EditMode>,
    drag_target: Option<DragTarget>,
    drag_before: Option<Value>,
    region_start: Option<[f64; 2]>,
    region_current: Option<[f64; 2]>,
    status: String,
    save_error: Option<String>,
    add_dialog: Option<AddKeyDialogState>,
    form_dialog: Option<PropertyFormState>,
    delete_confirm: Option<String>,
}

impl KeyEditorState {
    pub fn new(
        ctx: &egui::Context,
        profile: CompiledProfile,
        profile_path: PathBuf,
        png_bytes: &[u8],
        session_gen: u64,
        session_id: u64,
    ) -> Result<Self, String> {
        let dyn_img = image::load_from_memory_with_format(png_bytes, ImageFormat::Png)
            .map_err(|e| format!("解析截图失败：{e}"))?;
        let rgba = dyn_img.to_rgba8();
        let (w, h) = rgba.dimensions();
        if w == 0 || h == 0 {
            return Err("截图尺寸为空".into());
        }
        let color_image =
            egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
        let texture = ctx.load_texture(
            "usbmapper_editor_screenshot",
            color_image,
            egui::TextureOptions::LINEAR,
        );
        Ok(Self {
            profile: profile.raw,
            profile_path,
            session_gen,
            session_id,
            texture,
            img_w: w as f64,
            img_h: h as f64,
            history: EditHistory::default(),
            selected_key: None,
            edit_mode: None,
            drag_target: None,
            drag_before: None,
            region_start: None,
            region_current: None,
            status: "拖动绿色摇杆调整位置 · 黄色框控制视角范围 · 蓝色十字为视角起点".into(),
            save_error: None,
            add_dialog: None,
            form_dialog: None,
            delete_confirm: None,
        })
    }

    fn visible_keys(&self) -> Vec<String> {
        let group = joystick_keys(&self.profile);
        let Some(bindings) = self.profile.get("bindings").and_then(|v| v.as_object()) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for key in bindings.keys() {
            if !group.contains(key) || group.first() == Some(key) {
                out.push(key.clone());
            }
        }
        out
    }

    fn to_canvas(rect: Rect, nx: f64, ny: f64) -> Pos2 {
        Pos2::new(
            rect.left() + nx as f32 * rect.width(),
            rect.top() + ny as f32 * rect.height(),
        )
    }

    fn to_norm(rect: Rect, pos: Pos2) -> [f64; 2] {
        let nx = ((pos.x - rect.left()) as f64 / rect.width().max(1.0) as f64).clamp(0.0, 1.0);
        let ny = ((pos.y - rect.top()) as f64 / rect.height().max(1.0) as f64).clamp(0.0, 1.0);
        [nx, ny]
    }

    fn begin_placement(&mut self, mode: EditMode) {
        if mode == EditMode::Joystick && joystick_keys(&self.profile).is_empty() {
            self.status = "请先用 ＋按键 添加 WASD 摇杆方向".into();
            return;
        }
        self.cancel_placement();
        self.edit_mode = Some(mode);
        self.status = match mode {
            EditMode::Joystick => "点击画面设置 WASD 摇杆中心；Esc 取消".into(),
            EditMode::Origin => "点击黄色范围内设置视角起点；Esc 取消".into(),
            EditMode::Bounds => "在画面拖出新的视角范围；Esc 取消".into(),
        };
    }

    fn cancel_placement(&mut self) {
        if let Some(before) = self.drag_before.take() {
            self.profile = before;
        }
        self.edit_mode = None;
        self.region_start = None;
        self.region_current = None;
        self.drag_target = None;
        self.status = "定位已结束 · 可继续拖动或保存".into();
    }

    fn commit_geometry(&mut self, candidate: Value, msg: &str) {
        let before = self.profile.clone();
        self.profile = candidate;
        self.history.record(before, &self.profile);
        self.status = format!("{msg} · 点击保存后生效");
    }

    fn undo(&mut self) {
        self.cancel_placement();
        let current = self.profile.clone();
        self.profile = self.history.undo(current);
    }

    fn redo(&mut self) {
        self.cancel_placement();
        let current = self.profile.clone();
        self.profile = self.history.redo(current);
    }

    fn hit_binding(&self, rect: Rect, pos: Pos2) -> Option<String> {
        let mut best_key: Option<String> = None;
        let mut best_dist = 22.0_f32;
        let visible = self.visible_keys();
        for key in visible.into_iter().rev() {
            let Some(b) = self.profile.get("bindings").and_then(|m| m.get(&key)) else {
                continue;
            };
            let nx = b.get("x").and_then(|v| v.as_f64()).unwrap_or(0.5);
            let ny = b.get("y").and_then(|v| v.as_f64()).unwrap_or(0.5);
            let center = Self::to_canvas(rect, nx, ny);
            let label_center = Pos2::new(center.x, center.y - MARK_RADIUS - 9.0);
            let dist = pos.distance(center).min(pos.distance(label_center));
            if dist < best_dist {
                best_dist = dist;
                best_key = Some(key);
            }
        }
        best_key
    }

    fn hit_look(&self, rect: Rect, pos: Pos2) -> Option<DragTarget> {
        let mouse = self.profile.get("mouse")?;
        let ox = mouse["origin"][0].as_f64().unwrap_or(0.5);
        let oy = mouse["origin"][1].as_f64().unwrap_or(0.5);
        let o_pos = Self::to_canvas(rect, ox, oy);
        if pos.distance(o_pos) <= 18.0 {
            return Some(DragTarget::Origin);
        }
        let b = &mouse["bounds"];
        let tl = Self::to_canvas(rect, b[0].as_f64()?, b[1].as_f64()?);
        let br = Self::to_canvas(rect, b[2].as_f64()?, b[3].as_f64()?);
        let corners = [
            (DragTarget::CornerNW, tl),
            (DragTarget::CornerNE, Pos2::new(br.x, tl.y)),
            (DragTarget::CornerSW, Pos2::new(tl.x, br.y)),
            (DragTarget::CornerSE, br),
        ];
        for (target, c) in corners {
            if (pos.x - c.x).abs() <= 10.0 && (pos.y - c.y).abs() <= 10.0 {
                return Some(target);
            }
        }
        let on_horiz = pos.x >= tl.x
            && pos.x <= br.x
            && (pos.y - tl.y).abs().min((pos.y - br.y).abs()) <= 7.0;
        let on_vert = pos.y >= tl.y
            && pos.y <= br.y
            && (pos.x - tl.x).abs().min((pos.x - br.x).abs()) <= 7.0;
        if on_horiz || on_vert {
            return Some(DragTarget::BoundsMove);
        }
        None
    }

    fn open_joystick_properties(&mut self) {
        self.cancel_placement();
        let keys = joystick_keys(&self.profile);
        if keys.is_empty() {
            self.status = "请先用 ＋按键 添加 WASD 摇杆方向".into();
            return;
        }
        let first = &self.profile["bindings"][&keys[0]];
        let cx = first["x"].as_f64().unwrap_or(0.5);
        let cy = first["y"].as_f64().unwrap_or(0.5);
        let (rx, ry) = joystick_radii(&self.profile);
        let round4 = |v: f64| format!("{}", (v * 10000.0).round() / 10000.0);
        self.form_dialog = Some(PropertyFormState {
            title: format!(
                "摇杆位置 / 大小（画面 {}×{}，左上角为原点）",
                self.img_w as u32, self.img_h as u32
            ),
            kind: FormKind::JoystickGeom,
            target_key: None,
            fields: vec![
                FormField {
                    key: "cx".into(),
                    label: "中心 X（像素）".into(),
                    value: round4(cx * self.img_w),
                    choices: None,
                },
                FormField {
                    key: "cy".into(),
                    label: "中心 Y（像素）".into(),
                    value: round4(cy * self.img_h),
                    choices: None,
                },
                FormField {
                    key: "rx".into(),
                    label: "水平半径（像素）".into(),
                    value: round4(rx * self.img_w),
                    choices: None,
                },
                FormField {
                    key: "ry".into(),
                    label: "垂直半径（像素）".into(),
                    value: round4(ry * self.img_h),
                    choices: None,
                },
            ],
            error: None,
        });
    }

    fn open_joystick_direction_properties(&mut self) {
        self.cancel_placement();
        let keys = joystick_keys(&self.profile);
        if keys.is_empty() {
            self.status = "请先用 ＋按键 选择摇杆类型和方向，再按要绑定的键".into();
            return;
        }
        let key = self
            .selected_key
            .as_ref()
            .filter(|k| keys.contains(k))
            .cloned()
            .unwrap_or_else(|| keys[0].clone());
        let mut dir_choices = vec![KEEP_DIRECTION.to_string()];
        for d in Direction::ALL {
            dir_choices.push(d.label().to_string());
        }
        self.form_dialog = Some(PropertyFormState {
            title: "摇杆方向 / 绑定（选择已有按键后编辑；方向与键名无关）".into(),
            kind: FormKind::JoystickDirection,
            target_key: None,
            fields: vec![
                FormField {
                    key: "old_key".into(),
                    label: "已有方向按键".into(),
                    value: key,
                    choices: Some(keys),
                },
                FormField {
                    key: "new_key".into(),
                    label: "重绑为（留空保留按键）".into(),
                    value: String::new(),
                    choices: None,
                },
                FormField {
                    key: "direction".into(),
                    label: "方向".into(),
                    value: KEEP_DIRECTION.into(),
                    choices: Some(dir_choices),
                },
            ],
            error: None,
        });
    }

    fn open_mouse_position_properties(&mut self) {
        self.cancel_placement();
        let mouse = &self.profile["mouse"];
        let round4 = |v: f64| format!("{}", (v * 10000.0).round() / 10000.0);
        self.form_dialog = Some(PropertyFormState {
            title: format!(
                "视角位置 / 范围（画面 {}×{}，起点须在范围内）",
                self.img_w as u32, self.img_h as u32
            ),
            kind: FormKind::MouseGeom,
            target_key: None,
            fields: vec![
                FormField {
                    key: "ox".into(),
                    label: "起点 X（像素）".into(),
                    value: round4(mouse["origin"][0].as_f64().unwrap_or(0.5) * self.img_w),
                    choices: None,
                },
                FormField {
                    key: "oy".into(),
                    label: "起点 Y（像素）".into(),
                    value: round4(mouse["origin"][1].as_f64().unwrap_or(0.5) * self.img_h),
                    choices: None,
                },
                FormField {
                    key: "left".into(),
                    label: "左边界（像素）".into(),
                    value: round4(mouse["bounds"][0].as_f64().unwrap_or(0.04) * self.img_w),
                    choices: None,
                },
                FormField {
                    key: "top".into(),
                    label: "上边界（像素）".into(),
                    value: round4(mouse["bounds"][1].as_f64().unwrap_or(0.12) * self.img_h),
                    choices: None,
                },
                FormField {
                    key: "right".into(),
                    label: "右边界（像素）".into(),
                    value: round4(mouse["bounds"][2].as_f64().unwrap_or(0.96) * self.img_w),
                    choices: None,
                },
                FormField {
                    key: "bottom".into(),
                    label: "下边界（像素）".into(),
                    value: round4(mouse["bounds"][3].as_f64().unwrap_or(0.88) * self.img_h),
                    choices: None,
                },
            ],
            error: None,
        });
    }

    fn open_selected_properties(&mut self) {
        let Some(key) = self.selected_key.clone() else {
            return;
        };
        let Some(binding) = self
            .profile
            .get("bindings")
            .and_then(|b| b.get(&key))
            .cloned()
        else {
            return;
        };
        let kind_str = binding.get("kind").and_then(|k| k.as_str()).unwrap_or("tap");
        let x = binding.get("x").and_then(|v| v.as_f64()).unwrap_or(0.5);
        let y = binding.get("y").and_then(|v| v.as_f64()).unwrap_or(0.5);
        let mut fields = vec![
            FormField {
                key: "x".into(),
                label: "x".into(),
                value: format!("{x}"),
                choices: None,
            },
            FormField {
                key: "y".into(),
                label: "y".into(),
                value: format!("{y}"),
                choices: None,
            },
        ];

        if kind_str == "joystick" {
            let (rx, ry) = joystick_radii(&self.profile);
            let opts = self.profile.get("joystick_options");
            let opposite = opts
                .and_then(|o| o.get("opposite"))
                .and_then(|v| v.as_str())
                .unwrap_or("cancel");
            let modifier = opts.and_then(|o| o.get("radius_modifier")).and_then(|v| v.as_object());
            let sprint = opts.and_then(|o| o.get("auto_sprint")).and_then(|v| v.as_object());
            let walk = opts.and_then(|o| o.get("walk_modifier")).and_then(|v| v.as_object());
            let str_opt = |obj: Option<&Map<String, Value>>, k: &str, def: &str| -> String {
                obj.and_then(|m| m.get(k))
                    .map(|v| match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .unwrap_or_else(|| def.into())
            };
            fields.extend([
                FormField {
                    key: "radius_x".into(),
                    label: "radius_x".into(),
                    value: format!("{rx}"),
                    choices: None,
                },
                FormField {
                    key: "radius_y".into(),
                    label: "radius_y".into(),
                    value: format!("{ry}"),
                    choices: None,
                },
                FormField {
                    key: "opposite".into(),
                    label: "反向键：last 后按优先 / cancel 抵消".into(),
                    value: opposite.into(),
                    choices: None,
                },
                FormField {
                    key: "radius_modifier".into(),
                    label: "按住变更摇杆半径（true/false）".into(),
                    value: modifier.is_some().to_string(),
                    choices: None,
                },
                FormField {
                    key: "radius_key".into(),
                    label: "半径修饰键（如 LSHIFT）".into(),
                    value: str_opt(modifier, "key", "LSHIFT"),
                    choices: None,
                },
                FormField {
                    key: "radius_scale".into(),
                    label: "按住时半径倍率（如 1.8）".into(),
                    value: str_opt(modifier, "scale", "1.8"),
                    choices: None,
                },
                FormField {
                    key: "auto_sprint".into(),
                    label: "长按自动奔跑（true/false）".into(),
                    value: sprint.is_some().to_string(),
                    choices: None,
                },
                FormField {
                    key: "sprint_key".into(),
                    label: "前进键".into(),
                    value: str_opt(sprint, "key", "W"),
                    choices: None,
                },
                FormField {
                    key: "sprint_delay".into(),
                    label: "长按多久上推（秒）".into(),
                    value: str_opt(sprint, "delay", "2"),
                    choices: None,
                },
                FormField {
                    key: "sprint_extra_y".into(),
                    label: "额外上推（画面高度比例）".into(),
                    value: str_opt(sprint, "extra_y", "0.06"),
                    choices: None,
                },
                FormField {
                    key: "sprint_ramp".into(),
                    label: "上推过渡时间（秒）".into(),
                    value: str_opt(sprint, "ramp", "0.15"),
                    choices: None,
                },
                FormField {
                    key: "sprint_forward_full".into(),
                    label: "斜向奔跑保持前推量（true/false）".into(),
                    value: str_opt(sprint, "forward_full", "false"),
                    choices: None,
                },
                FormField {
                    key: "walk_modifier".into(),
                    label: "启用按住慢走（true/false）".into(),
                    value: walk.is_some().to_string(),
                    choices: None,
                },
                FormField {
                    key: "walk_key".into(),
                    label: "慢走键（如 RSHIFT）".into(),
                    value: str_opt(walk, "key", "RSHIFT"),
                    choices: None,
                },
                FormField {
                    key: "walk_scale".into(),
                    label: "慢走半径倍率（0.1～1）".into(),
                    value: str_opt(walk, "scale", "0.4"),
                    choices: None,
                },
            ]);
        } else {
            let jitter = binding.get("jitter").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let jitter_hz = binding.get("jitter_hz").and_then(|v| v.as_f64()).unwrap_or(8.0);
            fields.extend([
                FormField {
                    key: "kind".into(),
                    label: "kind".into(),
                    value: kind_str.into(),
                    choices: None,
                },
                FormField {
                    key: "jitter".into(),
                    label: "微动幅度（归一化，0 关闭）".into(),
                    value: format!("{jitter}"),
                    choices: None,
                },
                FormField {
                    key: "jitter_hz".into(),
                    label: "微动变化速度（1～60，越高越快）".into(),
                    value: format!("{jitter_hz}"),
                    choices: None,
                },
            ]);
        }

        self.form_dialog = Some(PropertyFormState {
            title: format!("{key} 属性（归一化坐标/半径）"),
            kind: FormKind::BindingProps,
            target_key: Some(key),
            fields,
            error: None,
        });
    }

    fn open_mouse_properties(&mut self) {
        let mouse = &self.profile["mouse"];
        let fallback = mouse.get("sensitivity").and_then(|v| v.as_f64()).unwrap_or(0.0003);
        let sx = mouse.get("sensitivity_x").and_then(|v| v.as_f64()).unwrap_or(fallback);
        let sy = mouse.get("sensitivity_y").and_then(|v| v.as_f64()).unwrap_or(fallback);
        let margin = mouse.get("edge_margin").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let look = mouse.get("look").and_then(|v| v.as_bool()).unwrap_or(true);
        let inv_x = mouse.get("invert_x").and_then(|v| v.as_bool()).unwrap_or(false);
        let inv_y = mouse.get("invert_y").and_then(|v| v.as_bool()).unwrap_or(false);
        self.form_dialog = Some(PropertyFormState {
            title: "视角参数（黄色框为 bounds；布尔值填 true/false）".into(),
            kind: FormKind::MouseProps,
            target_key: None,
            fields: vec![
                FormField {
                    key: "origin_x".into(),
                    label: "origin_x".into(),
                    value: format!("{}", mouse["origin"][0].as_f64().unwrap_or(0.5)),
                    choices: None,
                },
                FormField {
                    key: "origin_y".into(),
                    label: "origin_y".into(),
                    value: format!("{}", mouse["origin"][1].as_f64().unwrap_or(0.45)),
                    choices: None,
                },
                FormField {
                    key: "sensitivity_x".into(),
                    label: "sensitivity_x".into(),
                    value: format!("{sx}"),
                    choices: None,
                },
                FormField {
                    key: "sensitivity_y".into(),
                    label: "sensitivity_y".into(),
                    value: format!("{sy}"),
                    choices: None,
                },
                FormField {
                    key: "left".into(),
                    label: "left".into(),
                    value: format!("{}", mouse["bounds"][0].as_f64().unwrap_or(0.04)),
                    choices: None,
                },
                FormField {
                    key: "top".into(),
                    label: "top".into(),
                    value: format!("{}", mouse["bounds"][1].as_f64().unwrap_or(0.12)),
                    choices: None,
                },
                FormField {
                    key: "right".into(),
                    label: "right".into(),
                    value: format!("{}", mouse["bounds"][2].as_f64().unwrap_or(0.96)),
                    choices: None,
                },
                FormField {
                    key: "bottom".into(),
                    label: "bottom".into(),
                    value: format!("{}", mouse["bounds"][3].as_f64().unwrap_or(0.88)),
                    choices: None,
                },
                FormField {
                    key: "edge_margin".into(),
                    label: "edge_margin".into(),
                    value: format!("{margin}"),
                    choices: None,
                },
                FormField {
                    key: "look".into(),
                    label: "look".into(),
                    value: look.to_string(),
                    choices: None,
                },
                FormField {
                    key: "invert_x".into(),
                    label: "invert_x".into(),
                    value: inv_x.to_string(),
                    choices: None,
                },
                FormField {
                    key: "invert_y".into(),
                    label: "invert_y".into(),
                    value: inv_y.to_string(),
                    choices: None,
                },
            ],
            error: None,
        });
    }

    fn apply_form(&mut self, form: &PropertyFormState) -> Result<(), String> {
        let val = |k: &str| -> &str {
            form.fields
                .iter()
                .find(|f| f.key == k)
                .map(|f| f.value.trim())
                .unwrap_or("")
        };
        let parse_f64 = |k: &str| -> Result<f64, String> {
            val(k)
                .parse::<f64>()
                .map_err(|_| format!("{k} 必须是有效数字"))
        };
        let parse_bool = |k: &str, err_msg: &str| -> Result<bool, String> {
            match val(k).to_ascii_lowercase().as_str() {
                "true" => Ok(true),
                "false" => Ok(false),
                _ => Err(err_msg.into()),
            }
        };

        let before = self.profile.clone();
        let mut candidate = self.profile.clone();
        match form.kind {
            FormKind::JoystickGeom => {
                let x = parse_f64("cx")? / self.img_w;
                let y = parse_f64("cy")? / self.img_h;
                let rx = parse_f64("rx")? / self.img_w;
                let ry = parse_f64("ry")? / self.img_h;
                candidate = with_joystick_geometry(&candidate, x, y, rx, ry).map_err(|e| e.to_string())?;
                self.status = "摇杆位置和大小已更新 · 点击保存后生效".into();
            }
            FormKind::JoystickDirection => {
                let choice = val("direction");
                let direction = if choice == KEEP_DIRECTION {
                    None
                } else {
                    Some(
                        Direction::ALL
                            .into_iter()
                            .find(|d| d.label() == choice)
                            .ok_or_else(|| "请选择上、左、下、右或保留当前端点".to_string())?,
                    )
                };
                let old_key = normalize_key(val("old_key")).map_err(|e| e.to_string())?;
                let new_raw = val("new_key");
                let new_name = if new_raw.is_empty() {
                    old_key.as_str()
                } else {
                    new_raw
                };
                candidate = with_joystick_direction(&candidate, &old_key, direction, Some(new_name))
                    .map_err(|e| e.to_string())?;
                self.selected_key = joystick_keys(&candidate).into_iter().next();
                self.status = "摇杆方向 / 绑定已更新 · 点击保存后生效".into();
            }
            FormKind::MouseGeom => {
                let ox = parse_f64("ox")? / self.img_w;
                let oy = parse_f64("oy")? / self.img_h;
                let left = parse_f64("left")? / self.img_w;
                let top = parse_f64("top")? / self.img_h;
                let right = parse_f64("right")? / self.img_w;
                let bottom = parse_f64("bottom")? / self.img_h;
                candidate =
                    with_mouse_geometry(&candidate, Some([ox, oy]), Some([left, top, right, bottom]))
                        .map_err(|e| e.to_string())?;
                self.status = "视角位置和范围已更新 · 点击保存后生效".into();
            }
            FormKind::BindingProps => {
                let key = form.target_key.as_deref().unwrap_or("");
                let is_joy = candidate["bindings"][key]["kind"].as_str() == Some("joystick");
                if is_joy {
                    candidate = with_joystick_geometry(
                        &candidate,
                        parse_f64("x")?,
                        parse_f64("y")?,
                        parse_f64("radius_x")?,
                        parse_f64("radius_y")?,
                    )
                    .map_err(|e| e.to_string())?;
                    let rad_on = parse_bool("radius_modifier", "半径修饰开关必须填 true 或 false")?;
                    let sprint_on = parse_bool("auto_sprint", "自动奔跑开关必须填 true 或 false")?;
                    let sprint_ff = parse_bool(
                        "sprint_forward_full",
                        "sprint_forward_full 必须填 true 或 false",
                    )?;
                    let walk_on = parse_bool("walk_modifier", "walk_modifier 必须填 true 或 false")?;
                    let opts = candidate["joystick_options"]
                        .as_object_mut()
                        .ok_or_else(|| "joystick_options 无效".to_string())?;
                    opts.insert("opposite".into(), Value::String(val("opposite").into()));
                    if rad_on {
                        let mut m = Map::new();
                        m.insert("key".into(), Value::String(val("radius_key").into()));
                        m.insert("scale".into(), Value::from(parse_f64("radius_scale")?));
                        opts.insert("radius_modifier".into(), Value::Object(m));
                    } else {
                        opts.remove("radius_modifier");
                    }
                    if sprint_on {
                        let mut s = Map::new();
                        s.insert("key".into(), Value::String(val("sprint_key").into()));
                        s.insert("delay".into(), Value::from(parse_f64("sprint_delay")?));
                        s.insert("extra_y".into(), Value::from(parse_f64("sprint_extra_y")?));
                        s.insert("ramp".into(), Value::from(parse_f64("sprint_ramp")?));
                        s.insert("forward_full".into(), Value::Bool(sprint_ff));
                        opts.insert("auto_sprint".into(), Value::Object(s));
                    } else {
                        opts.remove("auto_sprint");
                    }
                    if walk_on {
                        let mut w = Map::new();
                        w.insert("key".into(), Value::String(val("walk_key").into()));
                        w.insert("scale".into(), Value::from(parse_f64("walk_scale")?));
                        opts.insert("walk_modifier".into(), Value::Object(w));
                    } else {
                        opts.remove("walk_modifier");
                    }
                } else {
                    move_binding(&mut candidate, key, parse_f64("x")?, parse_f64("y")?)
                        .map_err(|e| e.to_string())?;
                    if let Some(b) = candidate["bindings"][key].as_object_mut() {
                        b.insert("kind".into(), Value::String(val("kind").into()));
                        b.insert("jitter".into(), Value::from(parse_f64("jitter")?));
                        b.insert("jitter_hz".into(), Value::from(parse_f64("jitter_hz")?));
                    }
                }
            }
            FormKind::MouseProps => {
                let look = parse_bool("look", "look 必须填 true 或 false")?;
                let inv_x = parse_bool("invert_x", "invert_x 必须填 true 或 false")?;
                let inv_y = parse_bool("invert_y", "invert_y 必须填 true 或 false")?;
                let ox = parse_f64("origin_x")?;
                let oy = parse_f64("origin_y")?;
                let left = parse_f64("left")?;
                let top = parse_f64("top")?;
                let right = parse_f64("right")?;
                let bottom = parse_f64("bottom")?;
                let sx = parse_f64("sensitivity_x")?;
                let sy = parse_f64("sensitivity_y")?;
                let margin = parse_f64("edge_margin")?;
                let mouse = candidate["mouse"]
                    .as_object_mut()
                    .ok_or_else(|| "mouse 必须是对象".to_string())?;
                mouse.insert("origin".into(), Value::Array(vec![Value::from(ox), Value::from(oy)]));
                mouse.insert(
                    "bounds".into(),
                    Value::Array(vec![
                        Value::from(left),
                        Value::from(top),
                        Value::from(right),
                        Value::from(bottom),
                    ]),
                );
                mouse.insert("sensitivity_x".into(), Value::from(sx));
                mouse.insert("sensitivity_y".into(), Value::from(sy));
                mouse.insert("edge_margin".into(), Value::from(margin));
                mouse.insert("look".into(), Value::Bool(look));
                mouse.insert("invert_x".into(), Value::Bool(inv_x));
                mouse.insert("invert_y".into(), Value::Bool(inv_y));
            }
        }
        compile_profile_value(&candidate).map_err(|e| e.to_string())?;
        self.profile = candidate;
        self.history.record(before, &self.profile);
        Ok(())
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<EditorOutcome> {
        let mut outcome: Option<EditorOutcome> = None;

        // Global shortcuts when no modal popup is blocking
        if self.add_dialog.is_none() && self.form_dialog.is_none() && self.delete_confirm.is_none() {
            let (undo, redo, esc) = ctx.input(|i| {
                (
                    i.modifiers.ctrl && i.key_pressed(egui::Key::Z),
                    i.modifiers.ctrl && i.key_pressed(egui::Key::Y),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            if undo {
                self.undo();
            } else if redo {
                self.redo();
            } else if esc && self.edit_mode.is_some() {
                self.cancel_placement();
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG).inner_margin(egui::Margin::same(18)))
            .show(ctx, |ui| {
                // Header
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("按键位置编辑器").size(22.0).strong());
                        ui.label(
                            RichText::new("拖动键位定位，双击编辑属性；右键删除。所有修改在保存后生效。")
                                .color(MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let name = self
                            .profile_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("profile.json");
                        egui::Frame::NONE
                            .fill(ACCENT_SOFT)
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(egui::Margin::symmetric(14, 8))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{} × {}\n{name}",
                                        self.img_w as u32, self.img_h as u32
                                    ))
                                    .color(ACCENT),
                                );
                            });
                    });
                });

                ui.add_space(12.0);
                // Bottom footer reserved first via BottomUp layout? Better use TopBottomPanel or compute available height.
                let footer_h = 76.0;
                let body_h = (ui.available_height() - footer_h).max(260.0);

                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), body_h),
                    egui::Layout::left_to_right(egui::Align::Min),
                    |ui| {
                        // Sidebar
                        egui::Frame::NONE
                            .fill(SURFACE)
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(egui::Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(178.0);
                                ui.set_min_height((body_h - 30.0).max(220.0));
                                ui.label(RichText::new("摇杆控制").size(14.0).strong());
                                ui.add_space(4.0);
                                if ui.add_sized([174.0, 28.0], egui::Button::new("移动 WASD 摇杆")).clicked() {
                                    self.begin_placement(EditMode::Joystick);
                                }
                                if ui.add_sized([174.0, 28.0], egui::Button::new("摇杆位置 / 大小")).clicked() {
                                    self.open_joystick_properties();
                                }
                                if ui.add_sized([174.0, 28.0], egui::Button::new("摇杆方向 / 绑定")).clicked() {
                                    self.open_joystick_direction_properties();
                                }
                                if ui.add_sized([174.0, 28.0], egui::Button::new("摇杆手感")).clicked() {
                                    let keys = joystick_keys(&self.profile);
                                    if let Some(first) = keys.into_iter().next() {
                                        self.selected_key = Some(first);
                                        self.open_selected_properties();
                                    } else {
                                        self.status = "请先添加 WASD 摇杆方向".into();
                                    }
                                }
                                if ui.add_sized([174.0, 28.0], egui::Button::new("奔跑摇杆（本地预设）")).clicked() {
                                    self.cancel_placement();
                                    let before = self.profile.clone();
                                    match with_peace_joystick(&self.profile) {
                                        Ok(candidate) => {
                                            let walk_key = candidate["joystick_options"]["walk_modifier"]["key"]
                                                .as_str()
                                                .unwrap_or("RSHIFT")
                                                .to_string();
                                            self.profile = candidate;
                                            self.history.record(before, &self.profile);
                                            self.status = format!(
                                                "奔跑摇杆（本地预设）：W 长按 0.45 秒奔跑 · {walk_key} 按住慢走 · 反向后按优先 · 点击保存生效"
                                            );
                                        }
                                        Err(err) => {
                                            self.save_error = Some(err.to_string());
                                        }
                                    }
                                }

                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(6.0);
                                ui.label(RichText::new("视角控制").size(14.0).strong());
                                ui.add_space(4.0);
                                if ui.add_sized([174.0, 28.0], egui::Button::new("设置视角起点")).clicked() {
                                    self.begin_placement(EditMode::Origin);
                                }
                                if ui.add_sized([174.0, 28.0], egui::Button::new("框选视角范围")).clicked() {
                                    self.begin_placement(EditMode::Bounds);
                                }
                                if ui.add_sized([174.0, 28.0], egui::Button::new("视角位置 / 范围")).clicked() {
                                    self.open_mouse_position_properties();
                                }
                                if ui.add_sized([174.0, 28.0], egui::Button::new("视角参数")).clicked() {
                                    self.open_mouse_properties();
                                }
                            });

                        ui.add_space(12.0);

                        // Preview panel
                        egui::Frame::NONE
                            .fill(SURFACE)
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .corner_radius(CornerRadius::same(8))
                            .show(ui, |ui| {
                                ui.set_min_size(Vec2::new(ui.available_width(), body_h - 4.0));
                                ui.horizontal(|ui| {
                                    ui.add_space(10.0);
                                    ui.label(RichText::new("画面预览").size(14.0).strong());
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.add_space(10.0);
                                        ui.label(RichText::new("● 按住").color(COLOR_HOLD));
                                        ui.label(RichText::new("● 单击").color(COLOR_TAP));
                                        ui.label(RichText::new("● 摇杆").color(COLOR_JOYSTICK));
                                    });
                                });

                                let avail = ui.available_size();
                                let (viewport_rect, _) = ui.allocate_exact_size(
                                    Vec2::new(avail.x.max(200.0), avail.y.max(200.0)),
                                    Sense::hover(),
                                );
                                let painter = ui.painter_at(viewport_rect);
                                painter.rect_filled(
                                    viewport_rect,
                                    CornerRadius::ZERO,
                                    Color32::from_rgb(0x18, 0x23, 0x38),
                                );

                                let scale = (viewport_rect.width() as f64 / self.img_w)
                                    .min(viewport_rect.height() as f64 / self.img_h)
                                    .min(1.0);
                                let disp_w = (self.img_w * scale).max(1.0) as f32;
                                let disp_h = (self.img_h * scale).max(1.0) as f32;
                                let img_rect = Rect::from_center_size(
                                    viewport_rect.center(),
                                    Vec2::new(disp_w, disp_h),
                                );

                                painter.image(
                                    self.texture.id(),
                                    img_rect,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );

                                let response = ui.interact(
                                    img_rect,
                                    ui.id().with("editor_canvas"),
                                    Sense::click_and_drag(),
                                );
                                if self.edit_mode.is_some() && response.hovered() {
                                    ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                                }
                                self.handle_canvas_interactions(&response, img_rect);
                                self.draw_overlays(&painter, img_rect);
                            });
                    },
                );

                ui.add_space(10.0);
                // Footer
                ui.label(RichText::new(&self.status).color(MUTED));
                if let Some(ref err) = self.save_error {
                    ui.label(RichText::new(err).color(DANGER));
                }
                ui.horizontal(|ui| {
                    if ui.button("＋ 添加键位").clicked() {
                        self.add_dialog = Some(AddKeyDialogState::default());
                    }
                    if ui
                        .add_enabled(self.history.can_undo(), egui::Button::new("撤销"))
                        .clicked()
                    {
                        self.undo();
                    }
                    if ui
                        .add_enabled(self.history.can_redo(), egui::Button::new("重做"))
                        .clicked()
                    {
                        self.redo();
                    }
                    if ui
                        .add_enabled(self.selected_key.is_some(), egui::Button::new("键位属性"))
                        .clicked()
                    {
                        self.open_selected_properties();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(primary_button("保存修改")).clicked() {
                            match save_profile(&self.profile_path, &self.profile) {
                                Ok(saved) => {
                                    self.profile = saved.raw.clone();
                                    self.save_error = None;
                                    outcome = Some(EditorOutcome::Saved(saved));
                                }
                                Err(err) => {
                                    self.save_error = Some(format!("保存失败：{err}"));
                                }
                            }
                        }
                        if ui.add(quiet_button("取消")).clicked() {
                            outcome = Some(EditorOutcome::Cancelled);
                        }
                    });
                });
            });

        self.show_modals(ctx);
        outcome
    }

    fn handle_canvas_interactions(&mut self, response: &egui::Response, img_rect: Rect) {
        if response.double_clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                if self.edit_mode.is_none() {
                    if self.selected_key.is_some() && self.hit_binding(img_rect, pos).is_some() {
                        self.open_selected_properties();
                        return;
                    } else if self.hit_look(img_rect, pos).is_some() {
                        self.open_mouse_position_properties();
                        return;
                    }
                }
            }
        }

        if response.secondary_clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                if let Some(key) = self.hit_binding(img_rect, pos) {
                    self.delete_confirm = Some(key);
                    return;
                }
            }
        }

        let primary_down = response.ctx.input(|i| i.pointer.primary_pressed());
        if primary_down {
            if let Some(pos) = response.interact_pointer_pos() {
                if img_rect.contains(pos) {
                    let point = Self::to_norm(img_rect, pos);
                    if let Some(mode) = self.edit_mode {
                        match mode {
                            EditMode::Joystick => {
                                let keys = joystick_keys(&self.profile);
                                if let Some(first) = keys.first().cloned() {
                                    let mut candidate = self.profile.clone();
                                    if move_binding(&mut candidate, &first, point[0], point[1]).is_ok()
                                    {
                                        if let Ok(compiled) = compile_profile_value(&candidate) {
                                            self.selected_key = Some(first);
                                            self.cancel_placement();
                                            self.commit_geometry(
                                                compiled.raw,
                                                "WASD 摇杆位置已更新（边缘自动保留摇杆半径）",
                                            );
                                        }
                                    }
                                }
                            }
                            EditMode::Origin => {
                                match with_mouse_geometry(&self.profile, Some(point), None) {
                                    Ok(candidate) => {
                                        self.cancel_placement();
                                        self.commit_geometry(candidate, "视角起点已更新");
                                    }
                                    Err(err) => {
                                        self.status = format!("{err} · 请重新点击；Esc 取消");
                                    }
                                }
                            }
                            EditMode::Bounds => {
                                self.region_start = Some(point);
                                self.region_current = Some(point);
                            }
                        }
                        return;
                    }

                    if let Some(key) = self.hit_binding(img_rect, pos) {
                        self.selected_key = Some(key.clone());
                        self.drag_target = Some(DragTarget::Key(key));
                        self.drag_before = Some(self.profile.clone());
                        self.region_start = None;
                    } else if let Some(target) = self.hit_look(img_rect, pos) {
                        self.selected_key = None;
                        self.drag_target = Some(target);
                        self.drag_before = Some(self.profile.clone());
                        self.region_start = Some(point);
                    } else {
                        self.selected_key = None;
                        self.drag_target = None;
                        self.drag_before = None;
                    }
                }
            }
        }

        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                let point = Self::to_norm(img_rect, pos);
                if self.edit_mode == Some(EditMode::Bounds) && self.region_start.is_some() {
                    self.region_current = Some(point);
                } else if let Some(ref target) = self.drag_target.clone() {
                    match target {
                        DragTarget::Key(key) => {
                            let _ = move_binding(&mut self.profile, key, point[0], point[1]);
                        }
                        DragTarget::Origin => {
                            if let Some(ref before) = self.drag_before {
                                match with_mouse_geometry(before, Some(point), None) {
                                    Ok(cand) => self.profile = cand,
                                    Err(err) => self.status = err.to_string(),
                                }
                            }
                        }
                        DragTarget::BoundsMove => {
                            if let (Some(ref before), Some(start)) =
                                (&self.drag_before, self.region_start)
                            {
                                let b = &before["mouse"]["bounds"];
                                let o = &before["mouse"]["origin"];
                                let left = b[0].as_f64().unwrap_or(0.04);
                                let top = b[1].as_f64().unwrap_or(0.12);
                                let right = b[2].as_f64().unwrap_or(0.96);
                                let bottom = b[3].as_f64().unwrap_or(0.88);
                                let dx = (point[0] - start[0]).clamp(-left, 1.0 - right);
                                let dy = (point[1] - start[1]).clamp(-top, 1.0 - bottom);
                                let ox = o[0].as_f64().unwrap_or(0.5) + dx;
                                let oy = o[1].as_f64().unwrap_or(0.5) + dy;
                                match with_mouse_geometry(
                                    before,
                                    Some([ox, oy]),
                                    Some([left + dx, top + dy, right + dx, bottom + dy]),
                                ) {
                                    Ok(cand) => self.profile = cand,
                                    Err(err) => self.status = err.to_string(),
                                }
                            }
                        }
                        DragTarget::CornerNW
                        | DragTarget::CornerNE
                        | DragTarget::CornerSW
                        | DragTarget::CornerSE => {
                            if let Some(ref before) = self.drag_before {
                                let b = &before["mouse"]["bounds"];
                                let mut left = b[0].as_f64().unwrap_or(0.04);
                                let mut top = b[1].as_f64().unwrap_or(0.12);
                                let mut right = b[2].as_f64().unwrap_or(0.96);
                                let mut bottom = b[3].as_f64().unwrap_or(0.88);
                                match target {
                                    DragTarget::CornerNW => {
                                        left = point[0];
                                        top = point[1];
                                    }
                                    DragTarget::CornerNE => {
                                        right = point[0];
                                        top = point[1];
                                    }
                                    DragTarget::CornerSW => {
                                        left = point[0];
                                        bottom = point[1];
                                    }
                                    DragTarget::CornerSE => {
                                        right = point[0];
                                        bottom = point[1];
                                    }
                                    _ => {}
                                }
                                match with_mouse_geometry(before, None, Some([left, top, right, bottom]))
                                {
                                    Ok(cand) => self.profile = cand,
                                    Err(err) => self.status = err.to_string(),
                                }
                            }
                        }
                    }
                }
            }
        }

        if response.drag_stopped_by(egui::PointerButton::Primary)
            || response.ctx.input(|i| i.pointer.primary_released())
        {
            if self.edit_mode == Some(EditMode::Bounds) {
                if let (Some(start), Some(cur)) = (self.region_start.take(), self.region_current.take()) {
                    let bounds = [
                        start[0].min(cur[0]),
                        start[1].min(cur[1]),
                        start[0].max(cur[0]),
                        start[1].max(cur[1]),
                    ];
                    match with_mouse_geometry(&self.profile, None, Some(bounds)) {
                        Ok(cand) => {
                            self.cancel_placement();
                            self.commit_geometry(cand, "视角范围已更新；起点在范围外时自动居中");
                        }
                        Err(err) => {
                            self.status = format!("{err} · 请重新框选；Esc 取消");
                        }
                    }
                }
            } else if let Some(before) = self.drag_before.take() {
                self.history.record(before, &self.profile);
                self.status = "位置已更新 · 可撤销 / 重做 · 点击保存后生效".into();
            }
            self.drag_target = None;
            if self.edit_mode != Some(EditMode::Bounds) {
                self.region_start = None;
            }
        }
    }

    fn draw_overlays(&self, painter: &egui::Painter, rect: Rect) {
        if let Some(mouse) = self.profile.get("mouse") {
            let left = mouse["bounds"][0].as_f64().unwrap_or(0.04);
            let top = mouse["bounds"][1].as_f64().unwrap_or(0.12);
            let right = mouse["bounds"][2].as_f64().unwrap_or(0.96);
            let bottom = mouse["bounds"][3].as_f64().unwrap_or(0.88);
            let tl = Self::to_canvas(rect, left, top);
            let br = Self::to_canvas(rect, right, bottom);
            draw_dashed_rect(painter, Rect::from_min_max(tl, br), Stroke::new(2.0_f32, COLOR_BOUNDS));
            painter.text(
                Pos2::new((tl.x + br.x) * 0.5, tl.y + 12.0),
                Align2::CENTER_CENTER,
                "视角范围 · 拖边移动 / 拖角缩放",
                FontId::proportional(12.0),
                COLOR_BOUNDS,
            );
            for c in [tl, Pos2::new(br.x, tl.y), Pos2::new(tl.x, br.y), br] {
                let handle = Rect::from_center_size(c, Vec2::splat(10.0));
                painter.rect_filled(handle, CornerRadius::ZERO, COLOR_BOUNDS);
                painter.rect_stroke(
                    handle,
                    CornerRadius::ZERO,
                    Stroke::new(1.0_f32, Color32::from_rgb(0x71, 0x3f, 0x12)),
                    egui::StrokeKind::Outside,
                );
            }

            let ox = mouse["origin"][0].as_f64().unwrap_or(0.5);
            let oy = mouse["origin"][1].as_f64().unwrap_or(0.45);
            let o = Self::to_canvas(rect, ox, oy);
            painter.circle_stroke(o, 9.0, Stroke::new(2.0_f32, COLOR_ORIGIN));
            painter.line_segment([Pos2::new(o.x - 15.0, o.y), Pos2::new(o.x + 15.0, o.y)], Stroke::new(2.0_f32, COLOR_ORIGIN));
            painter.line_segment([Pos2::new(o.x, o.y - 15.0), Pos2::new(o.x, o.y + 15.0)], Stroke::new(2.0_f32, COLOR_ORIGIN));
            painter.text(
                Pos2::new(o.x, o.y + 25.0),
                Align2::CENTER_CENTER,
                "视角起点",
                FontId::proportional(12.0),
                COLOR_ORIGIN,
            );
        }

        if let (Some(s), Some(c)) = (self.region_start, self.region_current) {
            if self.edit_mode == Some(EditMode::Bounds) {
                let p1 = Self::to_canvas(rect, s[0].min(c[0]), s[1].min(c[1]));
                let p2 = Self::to_canvas(rect, s[0].max(c[0]), s[1].max(c[1]));
                draw_dashed_rect(painter, Rect::from_min_max(p1, p2), Stroke::new(2.0_f32, COLOR_ORIGIN));
            }
        }

        let j_keys = joystick_keys(&self.profile);
        let (rx, ry) = joystick_radii(&self.profile);
        for key in self.visible_keys() {
            let Some(b) = self.profile.get("bindings").and_then(|m| m.get(&key)) else {
                continue;
            };
            let nx = b.get("x").and_then(|v| v.as_f64()).unwrap_or(0.5);
            let ny = b.get("y").and_then(|v| v.as_f64()).unwrap_or(0.5);
            let center = Self::to_canvas(rect, nx, ny);
            let kind = b.get("kind").and_then(|v| v.as_str()).unwrap_or("tap");
            let color = match kind {
                "joystick" => COLOR_JOYSTICK,
                "hold" => COLOR_HOLD,
                _ => COLOR_TAP,
            };
            let label = if kind == "joystick" {
                let px = rx as f32 * rect.width();
                let py = ry as f32 * rect.height();
                draw_dashed_ellipse(painter, center, px, py, Stroke::new(1.5_f32, color));
                j_keys.join("/")
            } else {
                key.clone()
            };
            if self.selected_key.as_deref() == Some(&key) {
                painter.circle_stroke(center, MARK_RADIUS + 5.0, Stroke::new(2.0_f32, COLOR_BOUNDS));
            }
            painter.circle_stroke(center, MARK_RADIUS, Stroke::new(3.0_f32, color));
            painter.text(
                Pos2::new(center.x, center.y - MARK_RADIUS - 11.0),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(13.0),
                color,
            );
        }
    }

    fn show_modals(&mut self, ctx: &egui::Context) {
        // 1. Delete confirm
        if let Some(key) = self.delete_confirm.clone() {
            egui::Window::new("删除")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!("删除 {key}（摇杆将整组删除）？"));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(danger_button("删除")).clicked() {
                            let before = self.profile.clone();
                            let is_joy = self.profile["bindings"][&key]["kind"].as_str() == Some("joystick");
                            let to_remove = if is_joy {
                                joystick_keys(&self.profile)
                            } else {
                                vec![key.clone()]
                            };
                            if let Some(bindings) = self.profile["bindings"].as_object_mut() {
                                for k in &to_remove {
                                    bindings.remove(k);
                                }
                            }
                            let no_joystick_left = joystick_keys(&self.profile).is_empty();
                            if let Some(opts) = self.profile.get_mut("joystick_options").and_then(|o| o.as_object_mut()) {
                                let sprint_hit = opts
                                    .get("auto_sprint")
                                    .and_then(|s| s.get("key"))
                                    .and_then(|k| k.as_str())
                                    .is_some_and(|k| to_remove.iter().any(|r| r == k));
                                if sprint_hit {
                                    opts.remove("auto_sprint");
                                }
                                if no_joystick_left {
                                    opts.remove("radius_modifier");
                                    opts.remove("walk_modifier");
                                }
                            }
                            self.history.record(before, &self.profile);
                            if self.selected_key.as_ref().is_some_and(|s| to_remove.contains(s)) {
                                self.selected_key = None;
                            }
                            self.delete_confirm = None;
                        }
                        if ui.add(quiet_button("取消")).clicked() {
                            self.delete_confirm = None;
                        }
                    });
                });
        }

        // 2. Add key dialog
        if let Some(mut dlg) = self.add_dialog.take() {
            let mut keep_open = true;
            let mut chosen_key: Option<String> = None;

            let (esc, scroll_y, key_pressed) = ctx.input(|i| {
                let mut found: Option<String> = None;
                for ev in &i.events {
                    if let egui::Event::Key {
                        key, pressed: true, ..
                    } = ev
                    {
                        if *key == egui::Key::Escape {
                            return (true, 0.0_f32, None);
                        }
                        if let Some(name) = egui_key_to_name(*key) {
                            found = Some(name);
                            break;
                        }
                    }
                }
                (i.key_pressed(egui::Key::Escape), i.raw_scroll_delta.y, found)
            });

            if esc {
                keep_open = false;
            } else {
                let lshift = is_key_down_async(0xA0);
                let rshift = is_key_down_async(0xA1);
                let caps = is_key_down_async(0x14);
                if lshift && !dlg.prev_lshift {
                    chosen_key = Some("LSHIFT".into());
                } else if rshift && !dlg.prev_rshift {
                    chosen_key = Some("RSHIFT".into());
                } else if caps && !dlg.prev_caps {
                    chosen_key = Some("CAPSLOCK".into());
                } else if scroll_y.abs() > 0.1 {
                    chosen_key = Some(if scroll_y > 0.0 {
                        "MOUSE_WHEEL_UP".into()
                    } else {
                        "MOUSE_WHEEL_DOWN".into()
                    });
                } else if let Some(name) = key_pressed {
                    chosen_key = Some(name);
                }
                dlg.prev_lshift = lshift;
                dlg.prev_rshift = rshift;
                dlg.prev_caps = caps;
            }

            if keep_open {
                egui::Window::new("添加键位")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                    .max_width(470.0)
                    .show(ctx, |ui| {
                        ui.label(RichText::new("添加一个新键位").size(15.0).strong());
                        ui.label(
                            RichText::new("先选择动作类型，再按下键盘按键或滚动鼠标滚轮。").color(MUTED),
                        );
                        ui.add_space(10.0);
                        egui::Frame::NONE
                            .fill(ACCENT_SOFT)
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(egui::Margin::symmetric(14, 14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.centered_and_justified(|ui| {
                                    ui.label(
                                        RichText::new(&dlg.captured_name)
                                            .size(20.0)
                                            .strong()
                                            .color(ACCENT),
                                    );
                                });
                            });
                        ui.add_space(10.0);
                        egui::Grid::new("add_key_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                            ui.label("动作类型");
                            egui::ComboBox::from_id_salt("add_kind_combo")
                                .selected_text(dlg.kind.label())
                                .width(240.0)
                                .show_ui(ui, |ui| {
                                    for k in [BindingKind::Tap, BindingKind::Hold, BindingKind::Joystick] {
                                        ui.selectable_value(&mut dlg.kind, k, k.label());
                                    }
                                });
                            ui.end_row();
                            ui.label("摇杆方向");
                            let dir_text = dlg
                                .direction
                                .map(|d| d.label())
                                .unwrap_or("请选择方向…");
                            egui::ComboBox::from_id_salt("add_dir_combo")
                                .selected_text(dir_text)
                                .width(240.0)
                                .show_ui(ui, |ui| {
                                    for d in Direction::ALL {
                                        ui.selectable_value(&mut dlg.direction, Some(d), d.label());
                                    }
                                });
                            ui.end_row();
                        });
                        ui.label(
                            RichText::new("仅摇杆动作需要先选择上、左、下、右方向。")
                                .size(11.5)
                                .color(MUTED),
                        );
                        ui.separator();
                        ui.label(RichText::new("也可以直接选择鼠标或特殊按键").color(MUTED));
                        ui.horizontal(|ui| {
                            for (name, lbl) in [
                                ("MOUSE_LEFT", "鼠标左"),
                                ("MOUSE_RIGHT", "鼠标右"),
                                ("MOUSE_MIDDLE", "鼠标中"),
                                ("MOUSE_4", "侧键4"),
                                ("MOUSE_5", "侧键5"),
                            ] {
                                if ui.button(lbl).clicked() {
                                    chosen_key = Some(name.into());
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            for (name, lbl) in [
                                ("MOUSE_WHEEL_UP", "滚轮向上 ↑"),
                                ("MOUSE_WHEEL_DOWN", "滚轮向下 ↓"),
                                ("CAPSLOCK", "Caps Lock"),
                                ("TAB", "Tab"),
                            ] {
                                if ui.button(lbl).clicked() {
                                    chosen_key = Some(name.into());
                                }
                            }
                        });
                        if let Some(ref err) = dlg.error {
                            ui.add_space(6.0);
                            ui.label(RichText::new(err).color(DANGER));
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("按下即创建 · Esc 取消").size(11.5).color(MUTED));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add(quiet_button("取消")).clicked() {
                                    keep_open = false;
                                }
                            });
                        });
                    });

                if let Some(raw_key) = chosen_key {
                    dlg.captured_name = raw_key.clone();
                    let attempt = (|| -> Result<Value, String> {
                        let name = normalize_key(&raw_key).map_err(|e| e.to_string())?;
                        if self.profile["bindings"].get(&name).is_some() {
                            return Err(format!("{name} 已存在，请直接拖动已有按键"));
                        }
                        if dlg.kind == BindingKind::Joystick && dlg.direction.is_none() {
                            return Err("请先明确选择摇杆方向，再按要绑定的键".into());
                        }
                        with_new_binding(&self.profile, &name, dlg.kind, dlg.direction)
                            .map_err(|e| e.to_string())
                    })();
                    match attempt {
                        Ok(updated) => {
                            let before = self.profile.clone();
                            self.profile = updated;
                            let name = normalize_key(&raw_key).unwrap_or(raw_key);
                            self.selected_key = if dlg.kind == BindingKind::Joystick {
                                joystick_keys(&self.profile).into_iter().next()
                            } else {
                                Some(name.clone())
                            };
                            self.history.record(before, &self.profile);
                            self.status = format!("{name} 已创建 · 拖动高亮按键到目标位置，再点保存");
                            keep_open = false;
                        }
                        Err(err) => {
                            dlg.error = Some(err);
                        }
                    }
                }
            }
            if keep_open {
                self.add_dialog = Some(dlg);
            }
        }

        // 3. Property form modal
        if let Some(mut form) = self.form_dialog.take() {
            let mut keep_open = true;
            let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            if esc {
                keep_open = false;
            } else {
                egui::Window::new(&form.title)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                    .max_width(820.0)
                    .show(ctx, |ui| {
                        ui.label(
                            RichText::new("调整参数后点击应用；回到编辑器保存后生效。").color(MUTED),
                        );
                        ui.add_space(8.0);
                        egui::ScrollArea::vertical().max_height(430.0).show(ui, |ui| {
                            egui::Grid::new("editor_prop_form")
                                .num_columns(2)
                                .spacing([16.0, 8.0])
                                .show(ui, |ui| {
                                    for field in &mut form.fields {
                                        ui.label(&field.label);
                                        if let Some(ref choices) = field.choices {
                                            egui::ComboBox::from_id_salt(&field.key)
                                                .selected_text(&field.value)
                                                .width(220.0)
                                                .show_ui(ui, |ui| {
                                                    for c in choices {
                                                        ui.selectable_value(&mut field.value, c.clone(), c);
                                                    }
                                                });
                                        } else {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut field.value)
                                                    .desired_width(220.0),
                                            );
                                        }
                                        ui.end_row();
                                    }
                                });
                        });
                        if let Some(ref err) = form.error {
                            ui.add_space(6.0);
                            ui.label(RichText::new(err).color(DANGER));
                        }
                        ui.separator();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(primary_button("应用")).clicked() {
                                match self.apply_form(&form) {
                                    Ok(()) => keep_open = false,
                                    Err(err) => form.error = Some(err),
                                }
                            }
                            if ui.add(quiet_button("取消")).clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
            if keep_open {
                self.form_dialog = Some(form);
            }
        }
    }
}

fn draw_dashed_segment(painter: &egui::Painter, a: Pos2, b: Pos2, stroke: Stroke, dash: f32, gap: f32) {
    let delta = b - a;
    let len = delta.length();
    if len <= 0.5 {
        return;
    }
    let dir = delta / len;
    let mut dist = 0.0;
    while dist < len {
        let end = (dist + dash).min(len);
        painter.line_segment([a + dir * dist, a + dir * end], stroke);
        dist += dash + gap;
    }
}

fn draw_dashed_rect(painter: &egui::Painter, rect: Rect, stroke: Stroke) {
    let tl = rect.left_top();
    let tr = rect.right_top();
    let br = rect.right_bottom();
    let bl = rect.left_bottom();
    for (a, b) in [(tl, tr), (tr, br), (br, bl), (bl, tl)] {
        draw_dashed_segment(painter, a, b, stroke, 6.0, 4.0);
    }
}

fn draw_dashed_ellipse(painter: &egui::Painter, center: Pos2, rx: f32, ry: f32, stroke: Stroke) {
    let segments = 48;
    for i in (0..segments).step_by(2) {
        let a0 = (i as f32 / segments as f32) * TAU;
        let a1 = ((i + 1) as f32 / segments as f32) * TAU;
        let p0 = Pos2::new(center.x + rx * a0.cos(), center.y + ry * a0.sin());
        let p1 = Pos2::new(center.x + rx * a1.cos(), center.y + ry * a1.sin());
        painter.line_segment([p0, p1], stroke);
    }
}

fn egui_key_to_name(key: egui::Key) -> Option<String> {
    use egui::Key;
    Some(
        match key {
            Key::A => "A",
            Key::B => "B",
            Key::C => "C",
            Key::D => "D",
            Key::E => "E",
            Key::F => "F",
            Key::G => "G",
            Key::H => "H",
            Key::I => "I",
            Key::J => "J",
            Key::K => "K",
            Key::L => "L",
            Key::M => "M",
            Key::N => "N",
            Key::O => "O",
            Key::P => "P",
            Key::Q => "Q",
            Key::R => "R",
            Key::S => "S",
            Key::T => "T",
            Key::U => "U",
            Key::V => "V",
            Key::W => "W",
            Key::X => "X",
            Key::Y => "Y",
            Key::Z => "Z",
            Key::Num0 => "0",
            Key::Num1 => "1",
            Key::Num2 => "2",
            Key::Num3 => "3",
            Key::Num4 => "4",
            Key::Num5 => "5",
            Key::Num6 => "6",
            Key::Num7 => "7",
            Key::Num8 => "8",
            Key::Num9 => "9",
            Key::Space => "SPACE",
            Key::Tab => "TAB",
            Key::Enter => "ENTER",
            Key::Backspace => "BACKSPACE",
            Key::Escape => "ESC",
            Key::Insert => "INSERT",
            Key::Delete => "DELETE",
            Key::Home => "HOME",
            Key::End => "END",
            Key::PageUp => "PAGEUP",
            Key::PageDown => "PAGEDOWN",
            Key::ArrowUp => "UP",
            Key::ArrowDown => "DOWN",
            Key::ArrowLeft => "LEFT",
            Key::ArrowRight => "RIGHT",
            Key::F1 => "F1",
            Key::F2 => "F2",
            Key::F3 => "F3",
            Key::F4 => "F4",
            Key::F5 => "F5",
            Key::F6 => "F6",
            Key::F7 => "F7",
            Key::F8 => "F8",
            Key::F9 => "F9",
            Key::F10 => "F10",
            Key::F11 => "F11",
            Key::F12 => "F12",
            Key::F13 => "F13",
            Key::F14 => "F14",
            Key::F15 => "F15",
            Key::F16 => "F16",
            Key::F17 => "F17",
            Key::F18 => "F18",
            Key::F19 => "F19",
            Key::F20 => "F20",
            _ => return None,
        }
        .into(),
    )
}
