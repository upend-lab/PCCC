use std::collections::{BTreeMap, BTreeSet};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use crate::{motion::TouchMotion, sensitivity::DesktopAlignment};

pub const SCHEMA:&str="pc-controller.profile";
pub const RESERVED:&[&str]=&["ESC","F12","INSERT","DELETE","CTRL","LCTRL","RCTRL"];
pub fn normalize_key(name:&str)->Result<String>{
    let key=name.trim().to_uppercase();
    let key=match key.as_str(){"RETURN"=>"ENTER","ESCAPE"=>"ESC","CONTROL"=>"CTRL","SHIFT_L"=>"LSHIFT","SHIFT_R"=>"RSHIFT","CONTROL_L"=>"LCTRL","CONTROL_R"=>"RCTRL","ALT_L"=>"LALT","ALT_R"=>"RALT","PRIOR"=>"PAGEUP","NEXT"=>"PAGEDOWN","CAPS_LOCK"|"CAPITAL"=>"CAPSLOCK",_=>&key}.to_owned();
    let single=key.len()==1&&key.bytes().all(|c|c.is_ascii_uppercase()||c.is_ascii_digit());
    let function=key.strip_prefix('F').and_then(|n|n.parse::<u8>().ok()).is_some_and(|n|(1..=24).contains(&n)&&key==format!("F{n}"));
    ensure!(single||function||["BACKSPACE","TAB","ENTER","SHIFT","CTRL","ALT","ESC","SPACE","PAGEUP","PAGEDOWN","END","HOME","LEFT","UP","RIGHT","DOWN","INSERT","DELETE","LSHIFT","RSHIFT","LCTRL","RCTRL","LALT","RALT","MOUSE_LEFT","MOUSE_RIGHT","MOUSE_MIDDLE","MOUSE_4","MOUSE_5","CAPSLOCK","MOUSE_WHEEL_UP","MOUSE_WHEEL_DOWN"].contains(&key.as_str()),"未知键名：{name}");
    Ok(key)
}
pub fn generic_key(key:&str)->Option<&'static str>{match key{"LSHIFT"|"RSHIFT"=>Some("SHIFT"),"LCTRL"|"RCTRL"=>Some("CTRL"),"LALT"|"RALT"=>Some("ALT"),_=>None}}
pub fn conflicts(a:&str,b:&str)->bool{a==b||generic_key(a)==Some(b)||generic_key(b)==Some(a)}
fn number(value:Option<&Value>,name:&str,min:f64,max:f64)->Result<f64>{let value=value.and_then(Value::as_f64).with_context(||format!("{name} 必须是有限数字"))?;ensure!(value.is_finite()&&(min..=max).contains(&value),"{name} 必须位于 {min}..{max}");Ok(value)}
fn pair(value:&Value,name:&str)->Result<[f64;2]>{let values=value.as_array().filter(|v|v.len()==2).with_context(||format!("{name} 必须是 [x,y]"))?;Ok([number(values.first(),name,0.,1.)?,number(values.get(1),name,0.,1.)?])}
fn object(value:&Value,name:&str)->Result<Map<String,Value>>{value.as_object().cloned().with_context(||format!("{name} 必须是对象"))}
fn value_key(value:Option<&Value>,default:&str)->Result<String>{match value{Some(v)=>normalize_key(v.as_str().context("键名必须是字符串")?),None=>normalize_key(default)}}
fn default_kind()->String{"tap".into()}
fn default_hz()->f64{8.}
fn default_skill_radius()->f64{0.15}
fn default_skill_range()->f64{0.45}
fn default_drag_ms()->f64{45.}
#[derive(Clone,Debug,Deserialize,Serialize)]
pub struct Binding {
    #[serde(default="default_kind")] pub kind:String,
    pub x:f64,pub y:f64,
    #[serde(default)]pub to_x:f64,#[serde(default)]pub to_y:f64,
    #[serde(default)]pub jitter:f64,#[serde(default="default_hz")]pub jitter_hz:f64,
    #[serde(default)]pub tap_ms:Option<f64>,
    #[serde(default="default_skill_radius")]pub skill_radius:f64,
    #[serde(default="default_skill_range")]pub skill_range:f64,
    #[serde(default)]pub quick_cast:bool,
    #[serde(default="default_drag_ms")]pub drag_ms:f64,
}
impl Binding {pub fn position(&self)->[f64;2]{[self.x,self.y]}}
#[derive(Clone,Debug,Deserialize,Serialize,PartialEq)]
#[serde(default)]
pub struct MobaSettings {
    pub enabled:bool,
    pub hero_center:[f64;2],
    pub joystick_center:[f64;2],
    pub joystick_radius:[f64;2],
    pub move_sec_per_unit:f64,
    pub deadzone:f64,
    pub stop_key:String,
    pub cancel_point:[f64;2],
    pub clip_cursor:bool,
    pub right_click_cancel_skill:bool,
}
impl Default for MobaSettings {
    fn default()->Self {
        Self {
            enabled:false,
            hero_center:[0.5,0.52],
            joystick_center:[0.135,0.785],
            joystick_radius:[0.065,0.145],
            move_sec_per_unit:1.65,
            deadzone:0.025,
            stop_key:"S".into(),
            cancel_point:[0.895,0.165],
            clip_cursor:true,
            right_click_cancel_skill:true,
        }
    }
}
impl MobaSettings {
    pub fn validate(mut self,hotkeys:[&str;2],bindings:&Map<String,Value>,modifier_keys:&[String])->Result<Self> {
        for (name,point) in [("moba.hero_center",self.hero_center),("moba.joystick_center",self.joystick_center),("moba.cancel_point",self.cancel_point)] {
            ensure!(point.iter().all(|v|v.is_finite()&&(0. ..=1.).contains(v)),"{name} 必须位于 0..1");
        }
        ensure!(self.joystick_radius.iter().all(|v|v.is_finite()&&*v>0.&&*v<=0.5),"moba.joystick_radius 必须为 (0, 0.5] 的正数");
        ensure!(self.move_sec_per_unit.is_finite()&&(0. ..=10.).contains(&self.move_sec_per_unit),"moba.move_sec_per_unit 必须位于 0..10");
        ensure!(self.deadzone.is_finite()&&(0. ..=0.25).contains(&self.deadzone),"moba.deadzone 必须位于 0..0.25");
        let trimmed=self.stop_key.trim();
        if trimmed.is_empty() {
            self.stop_key.clear();
        } else {
            let key=normalize_key(trimmed)?;
            ensure!(!RESERVED.contains(&key.as_str())&&!key.starts_with("MOUSE_")&&!hotkeys.iter().any(|k|conflicts(&key,k)),"MOBA 停止键 {key} 不能使用保留键、鼠标键或与手指模式热键冲突");
            if self.enabled {
                ensure!(!bindings.keys().chain(modifier_keys).any(|other|conflicts(&key,other)),"MOBA 停止键 {key} 与已有按键冲突");
            }
            self.stop_key=key;
        }
        Ok(self)
    }
}
#[derive(Clone,Debug,Deserialize)]
#[serde(default)]
pub struct Mouse {
    pub origin:[f64;2],pub bounds:[f64;4],pub sensitivity:f64,
    pub sensitivity_x:Option<f64>,pub sensitivity_y:Option<f64>,
    pub look:bool,pub look_lock:bool,pub pointer_click:bool,pub invert_x:bool,pub invert_y:bool,pub edge_margin:f64,
}
impl Default for Mouse {fn default()->Self{Self{origin:[0.5,0.45],bounds:[0.04,0.12,0.96,0.88],sensitivity:0.0003,sensitivity_x:None,sensitivity_y:None,look:true,look_lock:true,pointer_click:false,invert_x:false,invert_y:false,edge_margin:0.}}}
#[derive(Clone,Debug,Deserialize)]
pub struct Sprint {pub key:String,pub delay:f64,pub extra_y:f64,pub ramp:f64,pub forward_full:bool}
#[derive(Clone,Debug,Deserialize)]
pub struct Modifier {pub key:String,pub scale:f64}
#[derive(Clone,Debug,Default,Deserialize)]
pub struct JoystickOptions {pub opposite:String, pub auto_sprint:Option<Sprint>,pub radius_modifier:Option<Modifier>,pub walk_modifier:Option<Modifier>}
#[derive(Clone,Debug)]
pub struct Profile {pub value:Value,pub bindings:BTreeMap<String,Binding>,pub mouse:Mouse,pub options:JoystickOptions,pub motion:TouchMotion,pub primary:String,pub toggle:String,pub panels:crate::panel::PanelSettings,pub moba:Option<MobaSettings>}
impl Profile {
    pub fn finger_hotkey(&self, name: &str) -> bool {
        [self.primary.as_str(), self.toggle.as_str()].into_iter()
            .any(|key| !key.is_empty() && (name == key || generic_key(name) == Some(key)))
    }
    pub fn compile(value:Value)->Result<Self>{
        let mut result=object(&value,"profile")?;
        let version=result.get("version").cloned().unwrap_or(json!(0));
        ensure!(version.as_u64().is_some_and(|n|n<=1),"不支持的配置 version：{version}");
        ensure!(result.get("schema").is_none_or(|s|s==SCHEMA),"配置 schema 不匹配");
        result.insert("schema".into(),SCHEMA.into());result.insert("version".into(),1.into());
        let raw_motion=result.get("touch_motion").cloned().unwrap_or(json!({}));ensure!(raw_motion.is_object(),"touch_motion 参数须为对象");
        let motion:TouchMotion=serde_json::from_value(raw_motion)?;let motion=motion.validate()?;
        result.insert("touch_motion".into(),serde_json::to_value(motion)?);
        ensure!(result.get("name").is_none_or(Value::is_string),"name 必须是字符串");
        ensure!(result.get("screen").is_none_or(Value::is_object),"screen 必须是对象");
        let mut bindings=Map::new();
        for (key,binding) in object(result.get("bindings").unwrap_or(&json!({})),"bindings")? {let key=normalize_key(&key)?;ensure!(!bindings.contains_key(&key),"重复键名：{key}");bindings.insert(key,binding);}
        if let Some(group)=result.remove("joystick").filter(|g|!g.is_null()) {
            let group=object(&group,"joystick")?;let keys=object(group.get("keys").context("joystick 缺少 keys")?,"joystick.keys")?;
            let [cx,cy]=pair(group.get("center").context("joystick 缺少 center")?,"joystick.center")?;
            let [rx,ry]=pair(group.get("radius").context("joystick 缺少 radius")?,"joystick.radius")?;ensure!(rx>0.&&ry>0.,"joystick.radius 必须是正数");
            let mut directions=BTreeSet::new();
            for (direction,vx,vy) in [("up",0.,-1.),("left",-1.,0.),("down",0.,1.),("right",1.,0.)] {
                let key=normalize_key(keys.get(direction).and_then(Value::as_str).with_context(||format!("joystick.keys 缺少 {direction}"))?)?;
                ensure!(directions.insert(key.clone())&&!bindings.contains_key(&key),"joystick 与 bindings 键名冲突：{key}");
                bindings.insert(key,json!({"kind":"joystick","x":cx,"y":cy,"to_x":cx+vx*rx,"to_y":cy+vy*ry}));
            }
            let mut options=object(result.get("joystick_options").unwrap_or(&json!({})),"joystick_options")?;
            options.insert("opposite".into(),group.get("opposite").cloned().unwrap_or(json!("cancel")));result.insert("joystick_options".into(),options.into());
        }
        let moba_enabled_hint=result.get("moba").and_then(Value::as_object).and_then(|m|m.get("enabled")).and_then(Value::as_bool).unwrap_or(false);
        ensure!(!bindings.is_empty()||moba_enabled_hint,"profile 必须包含非空 bindings 或 joystick 对象");
        let hotkeys=object(result.get("hotkeys").unwrap_or(&json!({})),"hotkeys")?;
        ensure!(hotkeys.keys().all(|k|matches!(k.as_str(),"finger_primary"|"finger_toggle")),"未知的手指模式热键设置");
        // Old profiles store only the backup. Keep their serialized shape until edited.
        let primary = value_key(hotkeys.get("finger_primary"), "ALT")?;
        let toggle = match hotkeys.get("finger_toggle") {
            Some(Value::String(s)) if s.trim().is_empty() => String::new(),
            None if primary == "F5" => String::new(),
            other => value_key(other, "F5")?,
        };
        let finger_keys = [primary.as_str(), toggle.as_str()];
        for key in finger_keys {
            ensure!(!RESERVED.contains(&key) && !key.starts_with("MOUSE_"), "手指模式切换键不能使用 {key}");
        }
        ensure!(!conflicts(&primary, &toggle), "手指模式主键和备用键不能重复");
        let is_finger_key = |key: &str| finger_keys.iter().any(|k| conflicts(key, k));
        let mut normalized = json!({"finger_toggle":toggle});
        if hotkeys.contains_key("finger_primary") { normalized["finger_primary"] = json!(primary); }
        result.insert("hotkeys".into(), normalized);
        ensure!(!bindings.contains_key("ALT") || !(bindings.contains_key("LALT") || bindings.contains_key("RALT")),
            "ALT 已包含左右两侧，不能再单独绑定 LALT 或 RALT");
        let mut center:Option<[f64;2]>=None;
        for (key,binding) in &mut bindings {
            ensure!(!RESERVED.contains(&key.as_str()),"{key} 是系统保留键；请使用 F4 等普通键");
            ensure!(!is_finger_key(key),"{key} 与手指模式切换键冲突，请先改绑其中一项");
            let b=binding.as_object_mut().with_context(||format!("{key} 的绑定必须是对象"))?;
            let kind=b.get("kind").and_then(Value::as_str).unwrap_or(if b.contains_key("kind"){""}else{"tap"}).to_owned();
            ensure!(["tap","hold","joystick","skill"].contains(&kind.as_str()),"{key} 的 kind 不支持");b.insert("kind".into(),kind.clone().into());
            let x=number(b.get("x"),&format!("{key}.x"),0.,1.)?;let y=number(b.get("y"),&format!("{key}.y"),0.,1.)?;
            if kind=="joystick" {let tx=number(b.get("to_x"),"to_x",0.,1.)?;let ty=number(b.get("to_y"),"to_y",0.,1.)?;ensure!([x,y]!=[tx,ty],"{key} 摇杆方向位移必须大于零");ensure!(center.is_none_or(|c|c==[x,y]),"摇杆方向中心不一致");center=Some([x,y]);}
            if kind=="skill" {
                let sr=number(b.get("skill_radius").or(Some(&json!(default_skill_radius()))),&format!("{key}.skill_radius"),0.01,0.5)?;
                let rng=number(b.get("skill_range").or(Some(&json!(default_skill_range()))),&format!("{key}.skill_range"),0.,2.)?;
                let qc=b.get("quick_cast").cloned().unwrap_or(json!(false));ensure!(qc.is_boolean(),"{key}.quick_cast 必须是布尔值");
                let dm=number(b.get("drag_ms").or(Some(&json!(default_drag_ms()))),&format!("{key}.drag_ms"),0.,250.)?;
                b.insert("skill_radius".into(),json!(sr));b.insert("skill_range".into(),json!(rng));b.insert("quick_cast".into(),qc);b.insert("drag_ms".into(),json!(dm));
            }
            for (field,min,max) in [("jitter",0.,0.2),("jitter_hz",1.,60.),("tap_ms",0.,250.)]{if b.contains_key(field){number(b.get(field),field,min,max)?;}}
        }
        let raw_options=object(result.get("joystick_options").unwrap_or(&json!({})),"joystick_options")?;
        let opposite=raw_options.get("opposite").cloned().unwrap_or(json!("cancel"));ensure!(opposite=="cancel"||opposite=="last","joystick_options.opposite 必须是 cancel 或 last");
        let mut options=json!({"opposite":opposite});
        if let Some(sprint)=raw_options.get("auto_sprint").filter(|s|!s.is_null()) {
            let sprint=object(sprint,"auto_sprint")?;let key=value_key(sprint.get("key"),"W")?;
            let b=bindings.get(&key).context("自动奔跑键必须绑定向前的摇杆方向")?;
            ensure!(b["kind"]=="joystick"&&b["to_y"].as_f64().unwrap_or(1.)<b["y"].as_f64().unwrap_or(0.),"自动奔跑键必须绑定向前的摇杆方向");
            let full=sprint.get("forward_full").cloned().unwrap_or(json!(false));ensure!(full.is_boolean(),"auto_sprint.forward_full 必须是布尔值");
            options["auto_sprint"]=json!({"key":key,"delay":number(sprint.get("delay").or(Some(&json!(2.))),"auto_sprint.delay",0.,30.)?,"extra_y":number(sprint.get("extra_y").or(Some(&json!(0.06))),"auto_sprint.extra_y",0.,0.5)?,"ramp":number(sprint.get("ramp").or(Some(&json!(0.15))),"auto_sprint.ramp",0.01,2.)?,"forward_full":full});
        }
        let mut modifier_keys:Vec<String>=vec![];
        for (option,default,scale,max) in [("radius_modifier","LSHIFT",1.8,5.),("walk_modifier","RSHIFT",0.4,1.)] {
            let Some(modifier)=raw_options.get(option).filter(|m|!m.is_null())else{continue};
            let modifier=object(modifier,option)?;ensure!(center.is_some(),"{option} 配置中须有摇杆");let key=value_key(modifier.get("key"),default)?;
            ensure!(!RESERVED.contains(&key.as_str())&&!key.starts_with("MOUSE_")&&!is_finger_key(&key),"摇杆修饰键 {key} 不能使用保留键、鼠标键或与手指模式切换键冲突");
            ensure!(!bindings.keys().chain(&modifier_keys).any(|other|conflicts(&key,other)),"半径修饰键与已有按键冲突");
            options[option]=json!({"key":key,"scale":number(modifier.get("scale").or(Some(&json!(scale))),option,0.1,max)?});modifier_keys.push(key);
        }
        let mut mouse=object(result.get("mouse").unwrap_or(&json!({})),"mouse")?;
        let [ox,oy]=pair(mouse.get("origin").unwrap_or(&json!([0.5,0.45])),"mouse.origin")?;
        let bounds=mouse.get("bounds").cloned().unwrap_or(json!([0.04,0.12,0.96,0.88]));let bounds=bounds.as_array().filter(|b|b.len()==4).context("mouse.bounds 必须是 [left,top,right,bottom]")?;
        let bounds:Vec<f64>=bounds.iter().map(|b|number(Some(b),"mouse.bounds",0.,1.)).collect::<Result<_>>()?;
        let margin=number(mouse.get("edge_margin").or(Some(&json!(0.))),"mouse.edge_margin",0.,0.49)?;
        ensure!(bounds[0]+margin<ox&&ox<bounds[2]-margin&&bounds[1]+margin<oy&&oy<bounds[3]-margin,"mouse.origin 必须严格位于有效 bounds 内部");
        for name in ["sensitivity","sensitivity_x","sensitivity_y"]{if name=="sensitivity"||mouse.contains_key(name){number(mouse.get(name).or(Some(&json!(0.0003))),name,1e-12,1.)?;}}
        for name in ["look","look_lock","pointer_click","invert_x","invert_y"]{ensure!(mouse.get(name).is_none_or(Value::is_boolean),"mouse.{name} 必须是布尔值");}
        if mouse.contains_key("desktop_alignment") {match DesktopAlignment::active(&Value::Object(mouse.clone()))? {Some(a)=>{mouse.insert("desktop_alignment".into(),serde_json::to_value(a)?);},None=>{mouse.remove("desktop_alignment");}}}
        mouse.insert("origin".into(),json!([ox,oy]));mouse.insert("bounds".into(),json!(bounds));
        let moba=if let Some(raw_moba)=result.get("moba").cloned() {
            if raw_moba.is_null() {
                result.remove("moba");
                None
            } else {
                ensure!(raw_moba.is_object(),"moba 参数须为对象");
                let parsed:MobaSettings=serde_json::from_value(raw_moba)?;
                let validated=parsed.validate(finger_keys,&bindings,&modifier_keys)?;
                result.insert("moba".into(),serde_json::to_value(&validated)?);
                Some(validated)
            }
        } else {
            None
        };
        result.insert("bindings".into(),Value::Object(bindings));result.insert("joystick_options".into(),options);result.insert("mouse".into(),Value::Object(mouse));
        let value=Value::Object(result);
        let bindings:BTreeMap<String,Binding>=value["bindings"].as_object().unwrap().iter().map(|(key,binding)|{let mut typed=binding.clone();if typed["kind"]!="joystick" {let typed=typed.as_object_mut().unwrap();typed.remove("to_x");typed.remove("to_y");}Ok((key.clone(),serde_json::from_value(typed)?))}).collect::<Result<_>>()?;
        let panels=if let Some(settings)=value.get("panel_assist"){serde_json::from_value::<crate::panel::PanelSettings>(settings.clone())?.validate(finger_keys)?}else{let mut panels=crate::panel::PanelSettings::default();panels.enabled=!is_finger_key(&panels.map_key)&&!is_finger_key(&panels.backpack_key);panels};
        Ok(Self{bindings,mouse:serde_json::from_value(value["mouse"].clone())?,options:serde_json::from_value(value["joystick_options"].clone())?,motion,primary,toggle,value,panels,moba})
    }
    pub fn load(path:&std::path::Path)->Result<Self>{Self::compile(serde_json::from_slice(&std::fs::read(path).with_context(||format!("无法读取配置 {}",path.display()))?)?)}
    pub fn is_moba(&self)->bool{self.moba.as_ref().is_some_and(|m|m.enabled)}
    pub fn resolve_key(&self,name:&str)->Option<String>{let name=normalize_key(name).ok()?;let found=|n:&str|self.bindings.contains_key(n)||self.options.radius_modifier.as_ref().is_some_and(|m|m.key==n)||self.options.walk_modifier.as_ref().is_some_and(|m|m.key==n)||self.moba.as_ref().filter(|m|m.enabled&&!m.stop_key.is_empty()).is_some_and(|m|m.stop_key==n);if found(&name){Some(name)}else{generic_key(&name).filter(|g|found(g)).map(str::to_owned)}}
    pub fn name(&self)->&str{self.value["name"].as_str().unwrap_or("未命名方案")}
    pub fn with_value(&self,operation:impl FnOnce(&mut Value))->Result<Self>{let mut value=self.value.clone();operation(&mut value);Self::compile(value)}
    pub fn set_binding(&self,key:&str,binding:Value)->Result<Self>{let key=normalize_key(key)?;self.with_value(|v|{v["bindings"][&key]=binding;})}
    pub fn remove_binding(&self,key:&str)->Result<Self>{let remove_group=self.bindings.get(key).is_some_and(|b|b.kind=="joystick");self.with_value(|v|{if let Some(bindings)=v["bindings"].as_object_mut(){if remove_group{bindings.retain(|_,b|b["kind"]!="joystick");v["joystick_options"]=json!({"opposite":self.options.opposite});}else{bindings.remove(key);}}})}
    pub fn assert_finite(value:&Value)->Result<()> {match value{Value::Array(a)=>for v in a{Self::assert_finite(v)?},Value::Object(o)=>for v in o.values(){Self::assert_finite(v)?},Value::Number(n)=>if n.as_f64().is_none_or(|n|!n.is_finite()){bail!("配置包含无效数字")},_=>{}}Ok(())}
}

pub const DEFAULT_PROFILE_JSON: &str = include_str!("../profiles/default.json");
pub const DESKTOP_PROFILE_JSON: &str = include_str!("../profiles/desktop.json");
pub const MOBA_HOK_PROFILE_JSON: &str = include_str!("../profiles/moba_hok.json");
pub const BLANK_LANDSCAPE_PROFILE_JSON: &str = r#"{
  "schema": "pc-controller.profile",
  "version": 1,
  "name": "精简横屏模板",
  "screen": {
    "orientation": "landscape",
    "notes": "精简横屏模板：仅包含基础视角控制与 WASD 摇杆，请打开按键编辑器调整或添加键位。"
  },
  "mouse": {
    "origin": [0.6, 0.5],
    "sensitivity": 0.0003,
    "bounds": [0.3, 0.15, 0.95, 0.88],
    "look": true
  },
  "hotkeys": {"finger_primary": "ALT", "finger_toggle": "F5"},
  "bindings": {
    "W": {"kind": "joystick", "x": 0.164, "y": 0.735, "to_x": 0.164, "to_y": 0.615},
    "A": {"kind": "joystick", "x": 0.164, "y": 0.735, "to_x": 0.104, "to_y": 0.735},
    "S": {"kind": "joystick", "x": 0.164, "y": 0.735, "to_x": 0.164, "to_y": 0.855},
    "D": {"kind": "joystick", "x": 0.164, "y": 0.735, "to_x": 0.224, "to_y": 0.735}
  }
}
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileTemplate {
    FpsDefault,
    MobaLol,
    DesktopPointer,
    BlankLandscape,
    CloneCurrent,
}

impl ProfileTemplate {
    pub const ALL: [Self; 5] = [
        Self::FpsDefault,
        Self::MobaLol,
        Self::DesktopPointer,
        Self::BlankLandscape,
        Self::CloneCurrent,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::FpsDefault => "横屏 FPS 标准模板（含摇杆与常用键）",
            Self::MobaLol => "王者荣耀 · LOL 模式（右键移动 + QWE 指向施法）",
            Self::DesktopPointer => "桌面指针模板（鼠标当手指 + WASD）",
            Self::BlankLandscape => "精简横屏模板（仅基础视角与 WASD 摇杆）",
            Self::CloneCurrent => "复制当前方案（保留现有键位微调）",
        }
    }

    pub fn build_value(self, current: &Value) -> Result<Value> {
        let raw = match self {
            Self::FpsDefault => DEFAULT_PROFILE_JSON,
            Self::MobaLol => MOBA_HOK_PROFILE_JSON,
            Self::DesktopPointer => DESKTOP_PROFILE_JSON,
            Self::BlankLandscape => BLANK_LANDSCAPE_PROFILE_JSON,
            Self::CloneCurrent => return Ok(current.clone()),
        };
        Ok(serde_json::from_str(raw)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_compile_cleanly() {
        let base: Value = serde_json::from_str(DEFAULT_PROFILE_JSON).unwrap();
        for tpl in ProfileTemplate::ALL {
            let val = tpl.build_value(&base).unwrap();
            Profile::compile(val).unwrap();
        }
    }
}
