use std::collections::{BTreeMap, HashSet};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::sensitivity::{active_alignment, ALIGNMENT_KEY};

pub const SCHEMA: &str = "pc-controller.profile";
pub const SCHEMA_VERSION: i64 = 1;

pub const RESERVED_KEYS: [&str; 10] = [
    "ESC", "F12", "INSERT", "DELETE", "CTRL", "ALT", "LCTRL", "RCTRL", "LALT", "RALT",
];

#[derive(Debug, Error)]
#[error("{0}")]
pub struct ProfileError(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingKind {
    Tap,
    Hold,
    Joystick,
}

impl BindingKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tap => "tap",
            Self::Hold => "hold",
            Self::Joystick => "joystick",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Tap => "单击（tap）",
            Self::Hold => "按住（hold）",
            Self::Joystick => "摇杆方向（joystick）",
        }
    }

    pub fn from_str_checked(s: &str) -> Result<Self, ProfileError> {
        match s {
            "tap" => Ok(Self::Tap),
            "hold" => Ok(Self::Hold),
            "joystick" => Ok(Self::Joystick),
            _ => Err(ProfileError(format!("kind 不支持：{s}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Left,
    Down,
    Right,
}

impl Direction {
    pub const ALL: [Self; 4] = [Self::Up, Self::Left, Self::Down, Self::Right];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Left => "left",
            Self::Down => "down",
            Self::Right => "right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Up => "上（up）",
            Self::Left => "左（left）",
            Self::Down => "下（down）",
            Self::Right => "右（right）",
        }
    }

    pub fn vector(self) -> (f64, f64) {
        match self {
            Self::Up => (0.0, -1.0),
            Self::Left => (-1.0, 0.0),
            Self::Down => (0.0, 1.0),
            Self::Right => (1.0, 0.0),
        }
    }

    pub fn from_str_checked(s: &str) -> Option<Self> {
        match s {
            "up" => Some(Self::Up),
            "left" => Some(Self::Left),
            "down" => Some(Self::Down),
            "right" => Some(Self::Right),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub kind: BindingKind,
    pub x: f64,
    pub y: f64,
    pub to_x: Option<f64>,
    pub to_y: Option<f64>,
    pub jitter: f64,
    pub jitter_hz: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OppositeMode {
    Cancel,
    Last,
}

impl OppositeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cancel => "cancel",
            Self::Last => "last",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AutoSprint {
    pub key: String,
    pub delay: f64,
    pub extra_y: f64,
    pub ramp: f64,
    pub forward_full: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RadiusModifier {
    pub key: String,
    pub scale: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JoystickOptions {
    pub opposite: OppositeMode,
    pub auto_sprint: Option<AutoSprint>,
    pub radius_modifier: Option<RadiusModifier>,
    pub walk_modifier: Option<RadiusModifier>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MouseConfig {
    pub origin: [f64; 2],
    pub bounds: [f64; 4],
    pub edge_margin: f64,
    pub sensitivity: f64,
    pub sensitivity_x: f64,
    pub sensitivity_y: f64,
    pub look: bool,
    pub look_lock: bool,
    pub pointer_click: bool,
    pub invert_x: bool,
    pub invert_y: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompiledProfile {
    pub name: Option<String>,
    pub finger_toggle: String,
    pub bindings: BTreeMap<String, Binding>,
    pub joystick_keys: Vec<String>,
    pub joystick_options: JoystickOptions,
    pub mouse: MouseConfig,
    pub raw: Value,
}

pub fn is_valid_key_name(key: &str) -> bool {
    if key.len() == 1 {
        let b = key.as_bytes()[0];
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            return true;
        }
    }
    if let Some(rest) = key.strip_prefix('F') {
        if let Ok(n) = rest.parse::<u32>() {
            if (1..=24).contains(&n) && n.to_string() == rest {
                return true;
            }
        }
    }
    matches!(
        key,
        "BACKSPACE"
            | "TAB"
            | "ENTER"
            | "SHIFT"
            | "CTRL"
            | "ALT"
            | "ESC"
            | "SPACE"
            | "PAGEUP"
            | "PAGEDOWN"
            | "END"
            | "HOME"
            | "LEFT"
            | "UP"
            | "RIGHT"
            | "DOWN"
            | "INSERT"
            | "DELETE"
            | "LSHIFT"
            | "RSHIFT"
            | "LCTRL"
            | "RCTRL"
            | "LALT"
            | "RALT"
            | "MOUSE_LEFT"
            | "MOUSE_RIGHT"
            | "MOUSE_MIDDLE"
            | "MOUSE_4"
            | "MOUSE_5"
            | "CAPSLOCK"
            | "MOUSE_WHEEL_UP"
            | "MOUSE_WHEEL_DOWN"
    )
}

pub fn key_alias(key: &str) -> &str {
    match key {
        "RETURN" => "ENTER",
        "ESCAPE" => "ESC",
        "CONTROL" => "CTRL",
        "SHIFT_L" => "LSHIFT",
        "SHIFT_R" => "RSHIFT",
        "CONTROL_L" => "LCTRL",
        "CONTROL_R" => "RCTRL",
        "ALT_L" => "LALT",
        "ALT_R" => "RALT",
        "PRIOR" => "PAGEUP",
        "NEXT" => "PAGEDOWN",
        "CAPS_LOCK" | "CAPITAL" => "CAPSLOCK",
        other => other,
    }
}

pub fn side_generic(key: &str) -> Option<&'static str> {
    match key {
        "LSHIFT" | "RSHIFT" => Some("SHIFT"),
        "LCTRL" | "RCTRL" => Some("CTRL"),
        "LALT" | "RALT" => Some("ALT"),
        _ => None,
    }
}

pub fn normalize_key(name: &str) -> Result<String, ProfileError> {
    let upper = name.trim().to_ascii_uppercase();
    let aliased = key_alias(&upper).to_string();
    if !is_valid_key_name(&aliased) {
        return Err(ProfileError(format!("未知键名：{name}")));
    }
    Ok(aliased)
}

pub fn is_reserved_key(key: &str) -> bool {
    RESERVED_KEYS.contains(&key)
}

pub fn key_conflicts(a: &str, b: &str) -> bool {
    a == b || side_generic(a) == Some(b) || side_generic(b) == Some(a)
}

fn json_number(value: Option<&Value>, name: &str, minimum: f64, maximum: f64) -> Result<f64, ProfileError> {
    let Some(v) = value else {
        return Err(ProfileError(format!("{name} 必须是有限数字")));
    };
    if v.is_boolean() {
        return Err(ProfileError(format!("{name} 必须是有限数字")));
    }
    let Some(num) = v.as_f64() else {
        return Err(ProfileError(format!("{name} 必须是有限数字")));
    };
    if !num.is_finite() {
        return Err(ProfileError(format!("{name} 必须是有限数字")));
    }
    if num < minimum || num > maximum {
        return Err(ProfileError(format!("{name} 必须位于 {minimum}..{maximum}")));
    }
    Ok(num)
}

fn json_pair(value: Option<&Value>, name: &str) -> Result<[f64; 2], ProfileError> {
    let Some(arr) = value.and_then(|v| v.as_array()) else {
        return Err(ProfileError(format!("{name} 必须是 [x,y]")));
    };
    if arr.len() != 2 {
        return Err(ProfileError(format!("{name} 必须是 [x,y]")));
    }
    let x = json_number(Some(&arr[0]), &format!("{name}.x"), 0.0, 1.0)?;
    let y = json_number(Some(&arr[1]), &format!("{name}.y"), 0.0, 1.0)?;
    Ok([x, y])
}

pub fn compile_profile_value(profile: &Value) -> Result<CompiledProfile, ProfileError> {
    let Some(orig_obj) = profile.as_object() else {
        return Err(ProfileError("profile 必须是 JSON 对象".into()));
    };
    let mut result = orig_obj.clone();

    let version_val = result.get("version").cloned().unwrap_or(Value::from(0));
    let Some(version) = version_val.as_i64() else {
        return Err(ProfileError(format!("不支持的配置 version：{version_val}")));
    };
    if version_val.is_f64() || (version != 0 && version != SCHEMA_VERSION) {
        return Err(ProfileError(format!("不支持的配置 version：{version_val}")));
    }
    let schema = result.get("schema").and_then(|v| v.as_str()).unwrap_or(SCHEMA);
    if schema != SCHEMA || result.get("schema").map(|v| !v.is_string()).unwrap_or(false) {
        return Err(ProfileError("配置 schema 不匹配".into()));
    }
    result.insert("schema".into(), Value::String(SCHEMA.into()));
    result.insert("version".into(), Value::from(SCHEMA_VERSION));

    let name = match result.get("name") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .ok_or_else(|| ProfileError("name 必须是字符串".into()))?
                .to_string(),
        ),
    };
    if let Some(screen) = result.get("screen") {
        if !screen.is_object() {
            return Err(ProfileError("screen 必须是对象".into()));
        }
    }

    let bindings_val = result
        .get("bindings")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let bindings_obj = bindings_val
        .as_object()
        .ok_or_else(|| ProfileError("bindings 必须是对象".into()))?;
    let mut normalized = Map::new();
    for (raw_key, binding) in bindings_obj {
        let key = normalize_key(raw_key)?;
        if normalized.contains_key(&key) {
            return Err(ProfileError(format!("重复键名：{key}")));
        }
        normalized.insert(key, binding.clone());
    }

    if let Some(group_val) = result.remove("joystick") {
        let group = group_val
            .as_object()
            .ok_or_else(|| ProfileError("joystick 必须包含 keys 对象".into()))?;
        let keys_obj = group
            .get("keys")
            .and_then(|v| v.as_object())
            .ok_or_else(|| ProfileError("joystick 必须包含 keys 对象".into()))?;
        let [cx, cy] = json_pair(group.get("center"), "joystick.center")?;
        let [rx, ry] = json_pair(group.get("radius"), "joystick.radius")?;
        if rx <= 0.0 || ry <= 0.0 {
            return Err(ProfileError("joystick.radius 必须是正数".into()));
        }
        let mut raw_values = HashSet::new();
        for dir in Direction::ALL {
            let dir_name = dir.as_str();
            let raw_dir_key = keys_obj
                .get(dir_name)
                .and_then(|v| v.as_str())
                .ok_or_else(|| ProfileError(format!("joystick.keys 缺少 {dir_name}")))?;
            raw_values.insert(raw_dir_key.to_string());
            let key = normalize_key(raw_dir_key)?;
            if normalized.contains_key(&key) {
                return Err(ProfileError(format!("joystick 与 bindings 键名冲突：{key}")));
            }
            let (vx, vy) = dir.vector();
            let mut b = Map::new();
            b.insert("kind".into(), Value::String("joystick".into()));
            b.insert("x".into(), Value::from(cx));
            b.insert("y".into(), Value::from(cy));
            b.insert("to_x".into(), Value::from(cx + vx * rx));
            b.insert("to_y".into(), Value::from(cy + vy * ry));
            normalized.insert(key, Value::Object(b));
        }
        if raw_values.len() != 4 {
            return Err(ProfileError("joystick 方向键必须各不相同".into()));
        }
        let mut jo = result
            .get("joystick_options")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        jo.insert(
            "opposite".into(),
            group
                .get("opposite")
                .cloned()
                .unwrap_or_else(|| Value::String("cancel".into())),
        );
        result.insert("joystick_options".into(), Value::Object(jo));
    }

    if normalized.is_empty() {
        return Err(ProfileError("profile 必须包含非空 bindings 或 joystick 对象".into()));
    }

    let hotkeys_val = result
        .get("hotkeys")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let hotkeys_obj = hotkeys_val
        .as_object()
        .ok_or_else(|| ProfileError("hotkeys 仅支持 finger_toggle".into()))?;
    if hotkeys_obj.keys().any(|k| k != "finger_toggle") {
        return Err(ProfileError("hotkeys 仅支持 finger_toggle".into()));
    }
    let toggle_raw = match hotkeys_obj.get("finger_toggle") {
        None => "F5",
        Some(v) => v
            .as_str()
            .ok_or_else(|| ProfileError("键名必须是字符串".into()))?,
    };
    let toggle = normalize_key(toggle_raw)?;
    if is_reserved_key(&toggle) || toggle.starts_with("MOUSE_") {
        return Err(ProfileError("finger_toggle 必须使用非保留键盘按键".into()));
    }
    let mut compiled_hotkeys = Map::new();
    compiled_hotkeys.insert("finger_toggle".into(), Value::String(toggle.clone()));
    result.insert("hotkeys".into(), Value::Object(compiled_hotkeys));

    let mut compiled_bindings = BTreeMap::new();
    let mut normalized_out = Map::new();
    let mut centers: Vec<(f64, f64)> = Vec::new();
    for (key, binding_val) in normalized {
        if is_reserved_key(&key) {
            return Err(ProfileError(format!(
                "{key} 是系统保留键；返回/菜单映射请使用 F4 等普通键"
            )));
        }
        if key_conflicts(&key, &toggle) {
            return Err(ProfileError(format!("{key} 与 finger_toggle 热键冲突")));
        }
        let mut binding_obj = binding_val
            .as_object()
            .cloned()
            .ok_or_else(|| ProfileError(format!("{key} 的绑定必须是对象")))?;
        let kind_str = match binding_obj.get("kind") {
            None => "tap",
            Some(v) => v
                .as_str()
                .ok_or_else(|| ProfileError(format!("{key} 的 kind 不支持：{v}")))?,
        };
        let kind = BindingKind::from_str_checked(kind_str).map_err(|_| {
            ProfileError(format!("{key} 的 kind 不支持：{kind_str}"))
        })?;
        binding_obj.insert("kind".into(), Value::String(kind.as_str().into()));
        let x = json_number(binding_obj.get("x"), &format!("{key}.x"), 0.0, 1.0)?;
        let y = json_number(binding_obj.get("y"), &format!("{key}.y"), 0.0, 1.0)?;
        let mut to_x = None;
        let mut to_y = None;
        if kind == BindingKind::Joystick {
            let tx = json_number(binding_obj.get("to_x"), &format!("{key}.to_x"), 0.0, 1.0)?;
            let ty = json_number(binding_obj.get("to_y"), &format!("{key}.to_y"), 0.0, 1.0)?;
            if x == tx && y == ty {
                return Err(ProfileError(format!("{key} 摇杆方向位移必须大于零")));
            }
            if !centers.iter().any(|&(cx, cy)| cx == x && cy == y) {
                centers.push((x, y));
            }
            to_x = Some(tx);
            to_y = Some(ty);
        }
        let jitter = if let Some(v) = binding_obj.get("jitter") {
            json_number(Some(v), &format!("{key}.jitter"), 0.0, 0.2)?
        } else {
            0.0
        };
        let jitter_hz = if let Some(v) = binding_obj.get("jitter_hz") {
            json_number(Some(v), &format!("{key}.jitter_hz"), 1.0, 60.0)?
        } else {
            8.0
        };
        compiled_bindings.insert(
            key.clone(),
            Binding {
                kind,
                x,
                y,
                to_x,
                to_y,
                jitter,
                jitter_hz,
            },
        );
        normalized_out.insert(key, Value::Object(binding_obj));
    }
    if centers.len() > 1 {
        return Err(ProfileError("旧格式摇杆方向中心不一致，请先统一四方向中心".into()));
    }
    result.insert("bindings".into(), Value::Object(normalized_out));

    let opts_val = result
        .get("joystick_options")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let opts_obj = opts_val
        .as_object()
        .ok_or_else(|| ProfileError("joystick_options.opposite 必须是 cancel 或 last".into()))?;
    let opposite = match opts_obj.get("opposite") {
        None => OppositeMode::Cancel,
        Some(v) => match v.as_str() {
            Some("cancel") => OppositeMode::Cancel,
            Some("last") => OppositeMode::Last,
            _ => return Err(ProfileError("joystick_options.opposite 必须是 cancel 或 last".into())),
        },
    };
    let mut compiled_opts_json = Map::new();
    compiled_opts_json.insert("opposite".into(), Value::String(opposite.as_str().into()));

    let auto_sprint = if let Some(sprint_val) = opts_obj.get("auto_sprint").filter(|v| !v.is_null()) {
        let sprint_obj = sprint_val
            .as_object()
            .ok_or_else(|| ProfileError("joystick_options.auto_sprint 必须是对象".into()))?;
        let key_raw = match sprint_obj.get("key") {
            None => "W",
            Some(v) => v
                .as_str()
                .ok_or_else(|| ProfileError("键名必须是字符串".into()))?,
        };
        let key = normalize_key(key_raw)?;
        let Some(binding) = compiled_bindings.get(&key) else {
            return Err(ProfileError("自动奔跑键必须绑定向前的摇杆方向".into()));
        };
        if binding.kind != BindingKind::Joystick || binding.to_y.unwrap_or(binding.y) >= binding.y {
            return Err(ProfileError("自动奔跑键必须绑定向前的摇杆方向".into()));
        }
        let forward_full = match sprint_obj.get("forward_full") {
            None => false,
            Some(v) => v
                .as_bool()
                .ok_or_else(|| ProfileError("auto_sprint.forward_full 必须是布尔值".into()))?,
        };
        let delay = match sprint_obj.get("delay") {
            None => 2.0,
            Some(v) => json_number(Some(v), "auto_sprint.delay", 0.0, 30.0)?,
        };
        let extra_y = match sprint_obj.get("extra_y") {
            None => 0.06,
            Some(v) => json_number(Some(v), "auto_sprint.extra_y", 0.0, 0.5)?,
        };
        let ramp = match sprint_obj.get("ramp") {
            None => 0.15,
            Some(v) => json_number(Some(v), "auto_sprint.ramp", 0.01, 2.0)?,
        };
        let mut obj = Map::new();
        obj.insert("key".into(), Value::String(key.clone()));
        obj.insert("delay".into(), Value::from(delay));
        obj.insert("extra_y".into(), Value::from(extra_y));
        obj.insert("ramp".into(), Value::from(ramp));
        obj.insert("forward_full".into(), Value::Bool(forward_full));
        compiled_opts_json.insert("auto_sprint".into(), Value::Object(obj));
        Some(AutoSprint {
            key,
            delay,
            extra_y,
            ramp,
            forward_full,
        })
    } else {
        None
    };

    let mut modifier_keys: Vec<String> = Vec::new();
    let mut parse_modifier = |option: &str, default_key: &str, default_scale: f64, maximum: f64| -> Result<Option<RadiusModifier>, ProfileError> {
        let Some(mod_val) = opts_obj.get(option).filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let mod_obj = mod_val
            .as_object()
            .filter(|_| !centers.is_empty())
            .ok_or_else(|| ProfileError(format!("{option} 必须是对象且配置中须有摇杆")))?;
        let raw_key = match mod_obj.get("key") {
            None => default_key,
            Some(v) => v
                .as_str()
                .ok_or_else(|| ProfileError("键名必须是字符串".into()))?,
        };
        let key = normalize_key(raw_key)?;
        if is_reserved_key(&key) || key.starts_with("MOUSE_") || key_conflicts(&key, &toggle) {
            return Err(ProfileError("半径修饰键必须使用非保留键盘按键".into()));
        }
        if compiled_bindings.keys().any(|other| key_conflicts(&key, other))
            || modifier_keys.iter().any(|other| key_conflicts(&key, other))
        {
            return Err(ProfileError("半径修饰键与已有按键冲突，请选择空闲按键".into()));
        }
        let scale = match mod_obj.get("scale") {
            None => default_scale,
            Some(v) => json_number(Some(v), &format!("{option}.scale"), 0.1, maximum)?,
        };
        modifier_keys.push(key.clone());
        let mut obj = Map::new();
        obj.insert("key".into(), Value::String(key.clone()));
        obj.insert("scale".into(), Value::from(scale));
        compiled_opts_json.insert(option.into(), Value::Object(obj));
        Ok(Some(RadiusModifier { key, scale }))
    };

    let radius_modifier = parse_modifier("radius_modifier", "LSHIFT", 1.8, 5.0)?;
    let walk_modifier = parse_modifier("walk_modifier", "RSHIFT", 0.4, 1.0)?;
    result.insert("joystick_options".into(), Value::Object(compiled_opts_json));

    let mouse_val = result
        .get("mouse")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let mut mouse_obj = mouse_val
        .as_object()
        .cloned()
        .ok_or_else(|| ProfileError("mouse 必须是对象".into()))?;
    let origin = if let Some(v) = mouse_obj.get("origin") {
        json_pair(Some(v), "mouse.origin")?
    } else {
        [0.50, 0.45]
    };
    let bounds = if let Some(v) = mouse_obj.get("bounds") {
        let arr = v
            .as_array()
            .ok_or_else(|| ProfileError("mouse.bounds 必须是 [left,top,right,bottom]".into()))?;
        if arr.len() != 4 {
            return Err(ProfileError("mouse.bounds 必须是 [left,top,right,bottom]".into()));
        }
        [
            json_number(Some(&arr[0]), "mouse.bounds[0]", 0.0, 1.0)?,
            json_number(Some(&arr[1]), "mouse.bounds[1]", 0.0, 1.0)?,
            json_number(Some(&arr[2]), "mouse.bounds[2]", 0.0, 1.0)?,
            json_number(Some(&arr[3]), "mouse.bounds[3]", 0.0, 1.0)?,
        ]
    } else {
        [0.04, 0.12, 0.96, 0.88]
    };
    let edge_margin = if let Some(v) = mouse_obj.get("edge_margin") {
        json_number(Some(v), "mouse.edge_margin", 0.0, 0.49)?
    } else {
        0.0
    };
    if !(bounds[0] + edge_margin < origin[0]
        && origin[0] < bounds[2] - edge_margin
        && bounds[1] + edge_margin < origin[1]
        && origin[1] < bounds[3] - edge_margin)
    {
        return Err(ProfileError(
            "mouse.origin 必须严格位于有效 bounds（含 edge_margin）内部".into(),
        ));
    }
    let sensitivity = match mouse_obj.get("sensitivity") {
        None => 0.0003,
        Some(v) => json_number(Some(v), "mouse.sensitivity", 1e-12, 1.0)?,
    };
    let sensitivity_x = match mouse_obj.get("sensitivity_x") {
        None => sensitivity,
        Some(v) => json_number(Some(v), "mouse.sensitivity_x", 1e-12, 1.0)?,
    };
    let sensitivity_y = match mouse_obj.get("sensitivity_y") {
        None => sensitivity,
        Some(v) => json_number(Some(v), "mouse.sensitivity_y", 1e-12, 1.0)?,
    };
    let get_bool = |field: &str, default: bool| -> Result<bool, ProfileError> {
        match mouse_obj.get(field) {
            None => Ok(default),
            Some(v) => v
                .as_bool()
                .ok_or_else(|| ProfileError(format!("mouse.{field} 必须是布尔值"))),
        }
    };
    let look = get_bool("look", true)?;
    let look_lock = get_bool("look_lock", true)?;
    let pointer_click = get_bool("pointer_click", false)?;
    let invert_x = get_bool("invert_x", false)?;
    let invert_y = get_bool("invert_y", false)?;

    if mouse_obj.contains_key(ALIGNMENT_KEY) {
        let alignment = active_alignment(&mouse_obj).map_err(|e| ProfileError(e.to_string()))?;
        match alignment {
            None => {
                mouse_obj.remove(ALIGNMENT_KEY);
            }
            Some(a) => {
                mouse_obj.insert(
                    ALIGNMENT_KEY.into(),
                    serde_json::to_value(a).map_err(|e| ProfileError(e.to_string()))?,
                );
            }
        }
    }
    mouse_obj.insert(
        "origin".into(),
        Value::Array(vec![Value::from(origin[0]), Value::from(origin[1])]),
    );
    mouse_obj.insert(
        "bounds".into(),
        Value::Array(bounds.iter().copied().map(Value::from).collect()),
    );
    result.insert("mouse".into(), Value::Object(mouse_obj));

    let joystick_keys: Vec<String> = compiled_bindings
        .iter()
        .filter(|(_, b)| b.kind == BindingKind::Joystick)
        .map(|(k, _)| k.clone())
        .collect();

    Ok(CompiledProfile {
        name,
        finger_toggle: toggle,
        bindings: compiled_bindings,
        joystick_keys,
        joystick_options: JoystickOptions {
            opposite,
            auto_sprint,
            radius_modifier,
            walk_modifier,
        },
        mouse: MouseConfig {
            origin,
            bounds,
            edge_margin,
            sensitivity,
            sensitivity_x,
            sensitivity_y,
            look,
            look_lock,
            pointer_click,
            invert_x,
            invert_y,
        },
        raw: Value::Object(result),
    })
}

pub fn validate_profile_value(profile: &Value) -> Result<(), ProfileError> {
    compile_profile_value(profile).map(|_| ())
}

pub fn joystick_keys(profile: &Value) -> Vec<String> {
    let mut keys: Vec<String> = profile
        .get("bindings")
        .and_then(|v| v.as_object())
        .map(|bindings| {
            bindings
                .iter()
                .filter(|(_, b)| b.get("kind").and_then(|k| k.as_str()) == Some("joystick"))
                .map(|(k, _)| k.clone())
                .collect()
        })
        .unwrap_or_default();
    keys.sort();
    keys
}

pub fn joystick_radii(profile: &Value) -> (f64, f64) {
    let keys = joystick_keys(profile);
    let Some(bindings) = profile.get("bindings").and_then(|v| v.as_object()) else {
        return (0.1, 0.1);
    };
    let Some(first) = keys.first().and_then(|k| bindings.get(k)) else {
        return (0.1, 0.1);
    };
    let cx = first.get("x").and_then(|v| v.as_f64()).unwrap_or(0.5);
    let cy = first.get("y").and_then(|v| v.as_f64()).unwrap_or(0.5);
    let rx = keys
        .iter()
        .filter_map(|k| bindings.get(k))
        .filter_map(|b| b.get("to_x").and_then(|v| v.as_f64()))
        .map(|tx| (tx - cx).abs())
        .fold(0.0_f64, f64::max);
    let ry = keys
        .iter()
        .filter_map(|k| bindings.get(k))
        .filter_map(|b| b.get("to_y").and_then(|v| v.as_f64()))
        .map(|ty| (ty - cy).abs())
        .fold(0.0_f64, f64::max);
    (if rx > 0.0 { rx } else { 0.1 }, if ry > 0.0 { ry } else { 0.1 })
}

fn set_joystick_direction(
    profile: &Value,
    binding: &mut Map<String, Value>,
    direction: Direction,
) {
    let keys = joystick_keys(profile);
    let bx = binding.get("x").and_then(|v| v.as_f64()).unwrap_or(0.5);
    let by = binding.get("y").and_then(|v| v.as_f64()).unwrap_or(0.5);
    let bindings_obj = profile.get("bindings").and_then(|v| v.as_object());
    let rx = bindings_obj
        .map(|b| {
            keys.iter()
                .filter_map(|k| b.get(k))
                .filter_map(|item| item.get("to_x").and_then(|v| v.as_f64()))
                .map(|tx| (tx - bx).abs())
                .fold(0.0_f64, f64::max)
        })
        .unwrap_or(0.0);
    let ry = bindings_obj
        .map(|b| {
            keys.iter()
                .filter_map(|k| b.get(k))
                .filter_map(|item| item.get("to_y").and_then(|v| v.as_f64()))
                .map(|ty| (ty - by).abs())
                .fold(0.0_f64, f64::max)
        })
        .unwrap_or(0.0);
    let rx = if rx > 0.0 { rx } else { 0.1 };
    let ry = if ry > 0.0 { ry } else { 0.1 };
    let (vx, vy) = direction.vector();
    binding.insert("to_x".into(), Value::from(bx + vx * rx));
    binding.insert("to_y".into(), Value::from(by + vy * ry));
}

pub fn move_binding(profile: &mut Value, key: &str, x: f64, y: f64) -> Result<(), ProfileError> {
    if !x.is_finite() || !y.is_finite() {
        return Err(ProfileError("坐标必须是有限数字".into()));
    }
    let kind = profile
        .get("bindings")
        .and_then(|b| b.get(key))
        .and_then(|b| b.get("kind"))
        .and_then(|k| k.as_str())
        .unwrap_or("tap")
        .to_string();
    if kind != "joystick" {
        if let Some(binding) = profile
            .get_mut("bindings")
            .and_then(|b| b.as_object_mut())
            .and_then(|b| b.get_mut(key))
            .and_then(|b| b.as_object_mut())
        {
            binding.insert("x".into(), Value::from(x.clamp(0.0, 1.0)));
            binding.insert("y".into(), Value::from(y.clamp(0.0, 1.0)));
        }
        return Ok(());
    }
    let keys = joystick_keys(profile);
    let Some(bindings) = profile.get_mut("bindings").and_then(|b| b.as_object_mut()) else {
        return Ok(());
    };
    let bx = bindings
        .get(key)
        .and_then(|b| b.get("x"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.5);
    let by = bindings
        .get(key)
        .and_then(|b| b.get("y"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.5);
    let mut dx = x - bx;
    let mut dy = y - by;
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (1.0_f64, 0.0_f64, 1.0_f64, 0.0_f64);
    for k in &keys {
        if let Some(item) = bindings.get(k) {
            for px_field in ["x", "to_x"] {
                if let Some(v) = item.get(px_field).and_then(|v| v.as_f64()) {
                    min_x = min_x.min(v);
                    max_x = max_x.max(v);
                }
            }
            for py_field in ["y", "to_y"] {
                if let Some(v) = item.get(py_field).and_then(|v| v.as_f64()) {
                    min_y = min_y.min(v);
                    max_y = max_y.max(v);
                }
            }
        }
    }
    dx = dx.clamp(-min_x, 1.0 - max_x);
    dy = dy.clamp(-min_y, 1.0 - max_y);
    for k in &keys {
        if let Some(item) = bindings.get_mut(k).and_then(|v| v.as_object_mut()) {
            let ix = item.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) + dx;
            let iy = item.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) + dy;
            let itx = item.get("to_x").and_then(|v| v.as_f64()).unwrap_or(0.0) + dx;
            let ity = item.get("to_y").and_then(|v| v.as_f64()).unwrap_or(0.0) + dy;
            item.insert("x".into(), Value::from(ix));
            item.insert("y".into(), Value::from(iy));
            item.insert("to_x".into(), Value::from(itx));
            item.insert("to_y".into(), Value::from(ity));
        }
    }
    Ok(())
}

pub fn resize_joystick(profile: &mut Value, rx: f64, ry: f64) -> Result<(), ProfileError> {
    let keys = joystick_keys(profile);
    if keys.is_empty() || !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
        return Err(ProfileError("摇杆半径必须是正数".into()));
    }
    let Some(bindings) = profile.get_mut("bindings").and_then(|b| b.as_object_mut()) else {
        return Err(ProfileError("摇杆半径必须是正数".into()));
    };
    let cx = bindings[&keys[0]].get("x").and_then(|v| v.as_f64()).unwrap_or(0.5);
    let cy = bindings[&keys[0]].get("y").and_then(|v| v.as_f64()).unwrap_or(0.5);
    let old_rx = keys
        .iter()
        .filter_map(|k| bindings[k].get("to_x").and_then(|v| v.as_f64()))
        .map(|tx| (tx - cx).abs())
        .fold(0.0_f64, f64::max);
    let old_ry = keys
        .iter()
        .filter_map(|k| bindings[k].get("to_y").and_then(|v| v.as_f64()))
        .map(|ty| (ty - cy).abs())
        .fold(0.0_f64, f64::max);
    let old_rx = if old_rx > 0.0 { old_rx } else { rx };
    let old_ry = if old_ry > 0.0 { old_ry } else { ry };
    for k in &keys {
        if let Some(item) = bindings.get_mut(k).and_then(|v| v.as_object_mut()) {
            let tx = item.get("to_x").and_then(|v| v.as_f64()).unwrap_or(cx);
            let ty = item.get("to_y").and_then(|v| v.as_f64()).unwrap_or(cy);
            item.insert("to_x".into(), Value::from(cx + (tx - cx) * rx / old_rx));
            item.insert("to_y".into(), Value::from(cy + (ty - cy) * ry / old_ry));
        }
    }
    Ok(())
}

pub fn with_joystick_geometry(
    profile: &Value,
    x: f64,
    y: f64,
    rx: f64,
    ry: f64,
) -> Result<Value, ProfileError> {
    if ![x, y, rx, ry].into_iter().all(f64::is_finite) {
        return Err(ProfileError("摇杆位置和半径必须是有限数字".into()));
    }
    if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) || rx <= 0.0 || ry <= 0.0 {
        return Err(ProfileError("摇杆中心必须在画面内，半径必须大于零".into()));
    }
    let mut candidate = compile_profile_value(profile)?.raw;
    let keys = joystick_keys(&candidate);
    if keys.is_empty() {
        return Err(ProfileError("请先添加 WASD 摇杆方向".into()));
    }
    let (old_x, old_y) = {
        let b = &candidate["bindings"][&keys[0]];
        (
            b["x"].as_f64().unwrap_or(0.5),
            b["y"].as_f64().unwrap_or(0.5),
        )
    };
    let (dx, dy) = (x - old_x, y - old_y);
    if let Some(bindings) = candidate.get_mut("bindings").and_then(|b| b.as_object_mut()) {
        for k in &keys {
            if let Some(item) = bindings.get_mut(k).and_then(|v| v.as_object_mut()) {
                let tx = item.get("to_x").and_then(|v| v.as_f64()).unwrap_or(x) + dx;
                let ty = item.get("to_y").and_then(|v| v.as_f64()).unwrap_or(y) + dy;
                item.insert("x".into(), Value::from(x));
                item.insert("y".into(), Value::from(y));
                item.insert("to_x".into(), Value::from(tx));
                item.insert("to_y".into(), Value::from(ty));
            }
        }
    }
    resize_joystick(&mut candidate, rx, ry)?;
    Ok(compile_profile_value(&candidate)?.raw)
}

pub fn with_joystick_direction(
    profile: &Value,
    key: &str,
    direction: Option<Direction>,
    new_name: Option<&str>,
) -> Result<Value, ProfileError> {
    let mut candidate = compile_profile_value(profile)?.raw;
    let key = normalize_key(key)?;
    let is_joystick = candidate
        .get("bindings")
        .and_then(|b| b.get(&key))
        .and_then(|b| b.get("kind"))
        .and_then(|k| k.as_str())
        == Some("joystick");
    if !is_joystick {
        return Err(ProfileError("请选择已有的摇杆方向".into()));
    }
    let target_name = match new_name {
        Some(n) => normalize_key(n)?,
        None => key.clone(),
    };
    if target_name != key && candidate["bindings"].get(&target_name).is_some() {
        return Err(ProfileError(format!("{target_name} 已存在，请选择其他按键")));
    }
    if let Some(dir) = direction {
        let snapshot = candidate.clone();
        if let Some(binding_obj) = candidate
            .get_mut("bindings")
            .and_then(|b| b.as_object_mut())
            .and_then(|b| b.get_mut(&key))
            .and_then(|v| v.as_object_mut())
        {
            set_joystick_direction(&snapshot, binding_obj, dir);
        }
    }
    if target_name != key {
        if let Some(bindings) = candidate.get_mut("bindings").and_then(|b| b.as_object_mut()) {
            if let Some(val) = bindings.remove(&key) {
                bindings.insert(target_name.clone(), val);
            }
        }
        if let Some(sprint) = candidate
            .get_mut("joystick_options")
            .and_then(|o| o.get_mut("auto_sprint"))
            .and_then(|s| s.as_object_mut())
        {
            if sprint.get("key").and_then(|v| v.as_str()) == Some(key.as_str()) {
                sprint.insert("key".into(), Value::String(target_name));
            }
        }
    }
    Ok(compile_profile_value(&candidate)?.raw)
}

pub fn with_mouse_geometry(
    profile: &Value,
    origin: Option<[f64; 2]>,
    bounds: Option<[f64; 4]>,
) -> Result<Value, ProfileError> {
    let mut candidate = compile_profile_value(profile)?.raw;
    let mouse = candidate
        .get_mut("mouse")
        .and_then(|m| m.as_object_mut())
        .ok_or_else(|| ProfileError("mouse 必须是对象".into()))?;
    if let Some(b) = bounds {
        if b.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v)) {
            return Err(ProfileError("视角范围必须是画面内的四个有限坐标".into()));
        }
        let [left, top, right, bottom] = b;
        let margin = mouse.get("edge_margin").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if left + margin >= right - margin || top + margin >= bottom - margin {
            return Err(ProfileError("视角范围过小，请留出边缘间距".into()));
        }
        mouse.insert(
            "bounds".into(),
            Value::Array(b.iter().copied().map(Value::from).collect()),
        );
        let ox = mouse["origin"][0].as_f64().unwrap_or(0.5);
        let oy = mouse["origin"][1].as_f64().unwrap_or(0.5);
        if origin.is_none()
            && !(left + margin < ox
                && ox < right - margin
                && top + margin < oy
                && oy < bottom - margin)
        {
            mouse.insert(
                "origin".into(),
                Value::Array(vec![Value::from((left + right) / 2.0), Value::from((top + bottom) / 2.0)]),
            );
        }
    }
    if let Some(orig) = origin {
        mouse.insert(
            "origin".into(),
            Value::Array(vec![Value::from(orig[0]), Value::from(orig[1])]),
        );
    }
    Ok(compile_profile_value(&candidate)?.raw)
}

pub fn with_peace_joystick(profile: &Value) -> Result<Value, ProfileError> {
    let mut candidate = compile_profile_value(profile)?.raw;
    for k in ["W", "A", "S", "D"] {
        let ok = candidate
            .get("bindings")
            .and_then(|b| b.get(k))
            .and_then(|b| b.get("kind"))
            .and_then(|kind| kind.as_str())
            == Some("joystick");
        if !ok {
            return Err(ProfileError("请先配置完整的 WASD 摇杆".into()));
        }
    }
    let has_walk = candidate
        .get("joystick_options")
        .and_then(|o| o.get("walk_modifier"))
        .is_some();
    if let Some(opts) = candidate
        .get_mut("joystick_options")
        .and_then(|o| o.as_object_mut())
    {
        opts.insert("opposite".into(), Value::String("last".into()));
        let mut sprint = Map::new();
        sprint.insert("key".into(), Value::String("W".into()));
        sprint.insert("delay".into(), Value::from(0.45));
        sprint.insert("extra_y".into(), Value::from(0.06));
        sprint.insert("ramp".into(), Value::from(0.12));
        sprint.insert("forward_full".into(), Value::Bool(true));
        opts.insert("auto_sprint".into(), Value::Object(sprint));
    }
    if !has_walk {
        for key in ["RSHIFT", "F6", "F7", "F8", "F9", "F10"] {
            let mut trial = candidate.clone();
            if let Some(opts) = trial.get_mut("joystick_options").and_then(|o| o.as_object_mut()) {
                let mut walk = Map::new();
                walk.insert("key".into(), Value::String(key.into()));
                walk.insert("scale".into(), Value::from(0.4));
                opts.insert("walk_modifier".into(), Value::Object(walk));
            }
            if let Ok(compiled) = compile_profile_value(&trial) {
                return Ok(compiled.raw);
            }
        }
        return Err(ProfileError("请先为慢走腾出 RSHIFT 或 F6～F10 中的一个按键".into()));
    }
    Ok(compile_profile_value(&candidate)?.raw)
}

pub fn with_new_binding(
    profile: &Value,
    name: &str,
    kind: BindingKind,
    direction: Option<Direction>,
) -> Result<Value, ProfileError> {
    let name = normalize_key(name)?;
    let mut candidate = if profile.get("joystick").is_some() {
        compile_profile_value(profile)?.raw
    } else {
        profile.clone()
    };
    if candidate
        .get("bindings")
        .and_then(|b| b.get(&name))
        .is_some()
    {
        return Err(ProfileError(format!("{name} 已存在，请直接编辑已有按键")));
    }
    let mut binding = Map::new();
    binding.insert("kind".into(), Value::String(kind.as_str().into()));
    binding.insert("x".into(), Value::from(0.5));
    binding.insert("y".into(), Value::from(0.5));
    if kind == BindingKind::Joystick {
        let dir = direction.ok_or_else(|| ProfileError("请明确选择摇杆方向：上、左、下或右".into()))?;
        let keys = joystick_keys(&candidate);
        if let Some(first_key) = keys.first() {
            let cx = candidate["bindings"][first_key]["x"].as_f64().unwrap_or(0.5);
            let cy = candidate["bindings"][first_key]["y"].as_f64().unwrap_or(0.5);
            binding.insert("x".into(), Value::from(cx));
            binding.insert("y".into(), Value::from(cy));
        }
        set_joystick_direction(&candidate, &mut binding, dir);
    }
    candidate
        .get_mut("bindings")
        .and_then(|b| b.as_object_mut())
        .ok_or_else(|| ProfileError("bindings 必须是对象".into()))?
        .insert(name, Value::Object(binding));
    compile_profile_value(&candidate)?;
    Ok(candidate)
}

#[derive(Debug, Clone)]
pub struct EditHistory {
    undo_stack: Vec<Value>,
    redo_stack: Vec<Value>,
    limit: usize,
}

impl Default for EditHistory {
    fn default() -> Self {
        Self::new(100)
    }
}

impl EditHistory {
    pub fn new(limit: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            limit: limit.max(1),
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn record(&mut self, before: Value, after: &Value) {
        if &before != after {
            self.undo_stack.push(before);
            if self.undo_stack.len() > self.limit {
                let drop_n = self.undo_stack.len() - self.limit;
                self.undo_stack.drain(0..drop_n);
            }
            self.redo_stack.clear();
        }
    }

    pub fn undo(&mut self, current: Value) -> Value {
        let Some(prev) = self.undo_stack.pop() else {
            return current;
        };
        self.redo_stack.push(current);
        prev
    }

    pub fn redo(&mut self, current: Value) -> Value {
        let Some(next) = self.redo_stack.pop() else {
            return current;
        };
        self.undo_stack.push(current);
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_compile_existing_repo_profiles() {
        for rel in ["../../../profiles/default.json", "../../../profiles/desktop.json"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
            let text = std::fs::read_to_string(&path).unwrap();
            let val: Value = serde_json::from_str(&text).unwrap();
            let compiled = compile_profile_value(&val).unwrap();
            assert!(!compiled.bindings.is_empty());
        }
    }

    #[test]
    fn test_v0_joystick_migration_and_conflicts() {
        let raw = json!({
            "joystick": {
                "center": [0.2, 0.7],
                "radius": [0.06, 0.10],
                "keys": {"up": "w", "left": "a", "down": "s", "right": "d"},
                "opposite": "last"
            }
        });
        let compiled = compile_profile_value(&raw).unwrap();
        assert_eq!(compiled.joystick_keys, vec!["A", "D", "S", "W"]);
        assert_eq!(compiled.joystick_options.opposite, OppositeMode::Last);

        let bad = json!({
            "bindings": {"ESC": {"kind": "tap", "x": 0.5, "y": 0.5}}
        });
        assert!(compile_profile_value(&bad).is_err());
    }
}
