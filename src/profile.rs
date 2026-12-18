use std::collections::{BTreeMap, BTreeSet};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use crate::{motion::TouchMotion, sensitivity::DesktopAlignment};

pub const SCHEMA:&str="pc-controller.profile";
pub fn normalize_key(name:&str)->Result<String>{
    let key=name.trim().to_uppercase();
    let key=match key.as_str(){"RETURN"=>"ENTER","ESC"=>"ESCAPE","CONTROL"=>"CTRL","SHIFT_L"=>"LSHIFT","SHIFT_R"=>"RSHIFT","CONTROL_L"=>"LCTRL","CONTROL_R"=>"RCTRL","ALT_L"=>"LALT","ALT_R"=>"RALT","PRIOR"=>"PAGEUP","NEXT"=>"PAGEDOWN","CAPS_LOCK"|"CAPITAL"=>"CAPSLOCK",_=>&key}.to_owned();
    let single=key.len()==1&&key.bytes().all(|c|c.is_ascii_uppercase()||c.is_ascii_digit());
    let function=key.strip_prefix('F').and_then(|n|n.parse::<u8>().ok()).is_some_and(|n|(1..=24).contains(&n)&&key==format!("F{n}"));
    let extended=key.strip_prefix("VK_").is_some_and(|hex|hex.len()==2&&hex.bytes().all(|b|b.is_ascii_hexdigit()));
    ensure!(single||function||extended||["BACKSPACE","TAB","ENTER","SHIFT","CTRL","ALT","ESCAPE","SPACE","PAGEUP","PAGEDOWN","END","HOME","LEFT","UP","RIGHT","DOWN","INSERT","DELETE","LSHIFT","RSHIFT","LCTRL","RCTRL","LALT","RALT","LWIN","RWIN","APPS","PRINTSCREEN","SCROLLLOCK","PAUSE","NUMLOCK","NUMPAD0","NUMPAD1","NUMPAD2","NUMPAD3","NUMPAD4","NUMPAD5","NUMPAD6","NUMPAD7","NUMPAD8","NUMPAD9","MULTIPLY","ADD","SEPARATOR","SUBTRACT","DECIMAL","DIVIDE","OEM_1","OEM_PLUS","OEM_COMMA","OEM_MINUS","OEM_PERIOD","OEM_2","OEM_3","OEM_4","OEM_5","OEM_6","OEM_7","OEM_8","OEM_102","MOUSE_LEFT","MOUSE_RIGHT","MOUSE_MIDDLE","MOUSE_4","MOUSE_5","CAPSLOCK","MOUSE_WHEEL_UP","MOUSE_WHEEL_DOWN","MOUSE_WHEEL_LEFT","MOUSE_WHEEL_RIGHT"].contains(&key.as_str()),"未知键名：{name}");
    Ok(key)
}
pub fn generic_key(key:&str)->Option<&'static str>{match key{"LSHIFT"|"RSHIFT"=>Some("SHIFT"),"LCTRL"|"RCTRL"=>Some("CTRL"),"LALT"|"RALT"=>Some("ALT"),_=>None}}
/// Two names collide when they are the same key, or when one is the generic
/// alias of the other (SHIFT and LSHIFT). Two aliases of the same modifier are
/// different physical keys, so LSHIFT and RSHIFT stay independently bindable
/// and rebinding SHIFT to LSHIFT is a rename rather than a conflict.
pub fn conflicts(a:&str,b:&str)->bool{a==b||generic_key(a)==Some(b)||generic_key(b)==Some(a)}
/// Slot identity for duplicate detection: the generic name absorbs its aliases
/// (SHIFT plus LSHIFT collide) while two aliases of the same modifier stay
/// separate physical keys, so LSHIFT and RSHIFT can be bound independently.
pub fn binding_slot(key:&str)->String{match generic_key(key){Some(group)=>group.to_owned(),None=>key.to_owned()}}
fn number(value:Option<&Value>,name:&str,min:f64,max:f64)->Result<f64>{let value=value.and_then(Value::as_f64).with_context(||format!("{name} 必须是有限数字"))?;ensure!(value.is_finite()&&(min..=max).contains(&value),"{name} 必须位于 {min}..{max}");Ok(value)}
fn pair(value:&Value,name:&str)->Result<[f64;2]>{let values=value.as_array().filter(|v|v.len()==2).with_context(||format!("{name} 必须是 [x,y]"))?;Ok([number(values.first(),name,0.,1.)?,number(values.get(1),name,0.,1.)?])}
fn object(value:&Value,name:&str)->Result<Map<String,Value>>{value.as_object().cloned().with_context(||format!("{name} 必须是对象"))}
fn value_key(value:Option<&Value>,default:&str)->Result<String>{match value{Some(v)=>normalize_key(v.as_str().context("键名必须是字符串")?),None=>normalize_key(default)}}
fn default_kind()->String{"tap".into()}
fn default_hz()->f64{8.}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum BindingKind {#[default]Tap,Hold,HoldRadial,Joystick}
impl BindingKind {
    pub const ALL:[BindingKind;4]=[BindingKind::Tap,BindingKind::Hold,BindingKind::HoldRadial,BindingKind::Joystick];
    pub fn as_str(self)->&'static str{match self{Self::Tap=>"tap",Self::Hold=>"hold",Self::HoldRadial=>"hold_radial",Self::Joystick=>"joystick"}}
    pub fn label(self)->&'static str{match self{Self::Tap=>"点击",Self::Hold=>"长按",Self::HoldRadial=>"打药轮盘",Self::Joystick=>"摇杆"}}
    pub fn from_str(value:&str)->Option<Self>{match value{"tap"=>Some(Self::Tap),"hold"=>Some(Self::Hold),"hold_radial"=>Some(Self::HoldRadial),"joystick"=>Some(Self::Joystick),_=>None}}
}
#[derive(Clone,Copy,Debug,Default,Deserialize,Serialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub enum HoldMode {#[default]Hold,Radial}
impl HoldMode {
    pub const ALL:[HoldMode;2]=[HoldMode::Hold,HoldMode::Radial];
    pub fn as_str(self)->&'static str{match self{HoldMode::Hold=>"hold",HoldMode::Radial=>"radial"}}
    pub fn from_str(value:&str)->HoldMode{match value{"radial"=>HoldMode::Radial,_=>HoldMode::Hold}}
    pub fn label(self)->&'static str{match self{HoldMode::Hold=>"长按",HoldMode::Radial=>"打药轮盘"}}
    pub fn hint(self)->&'static str{match self{HoldMode::Hold=>"按住期间持续触屏，松开即抬起。适合开火、瞄准、持续位移。",HoldMode::Radial=>"短按使用当前药品；长按后移动鼠标，拖动按钮处的同一个触点到药品，再松开原键完成选择。"}}
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct RadialSettings {
    pub delay_ms: f64,
    /// Radius in screen heights, independent of device aspect ratio.
    pub radius: f64,
    /// Relative mouse counts needed to reach the outside of the wheel.
    pub mouse_distance: f64,
    /// Omit for wheels that open directly over the button.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub center: Option<[f64; 2]>,
}

impl Default for RadialSettings {
    fn default() -> Self {
        Self { delay_ms: 300., radius: 0.15, mouse_distance: 80., center: None }
    }
}

impl RadialSettings {
    fn validate(&self, key: &str) -> Result<()> {
        ensure!(!key.starts_with("MOUSE_WHEEL_"), "滚轮无法长按，请改用键盘或鼠标按钮");
        ensure!((0. ..=2000.).contains(&self.delay_ms), "{key} 轮盘等待时间须在 0 到 2000 毫秒之间");
        ensure!((0.01..=0.5).contains(&self.radius), "{key} 轮盘半径须为屏高的 1% 到 50%");
        ensure!((5. ..=2000.).contains(&self.mouse_distance), "{key} 鼠标满程距离须在 5 到 2000 之间");
        if let Some(center) = self.center {
            ensure!(center.iter().all(|v| (0. ..=1.).contains(v)), "{key} 轮盘中心须在画面内");
        }
        Ok(())
    }
}

#[derive(Clone,Debug,Deserialize,Serialize)]
pub struct Binding {
    #[serde(default="default_kind")] pub kind:String,
    pub x:f64,pub y:f64,
    #[serde(default)]pub to_x:f64,#[serde(default)]pub to_y:f64,
    #[serde(default)]pub jitter:f64,#[serde(default="default_hz")]pub jitter_hz:f64,
    #[serde(default)]pub tap_ms:Option<f64>,
    #[serde(default)]pub hold_mode:HoldMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radial: Option<RadialSettings>,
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
        }
    }
}
impl MobaSettings {
    pub fn validate(mut self,bindings:&Map<String,Value>,modifier_keys:&[String])->Result<Self> {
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
            ensure!(!key.starts_with("MOUSE_"),"MOBA 停止键 {key} 不能使用鼠标键");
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
pub struct Profile {pub value:Value,pub bindings:BTreeMap<String,Binding>,pub mouse:Mouse,pub options:JoystickOptions,pub motion:TouchMotion,pub panels:crate::panel::PanelSettings,pub moba:Option<MobaSettings>,pub finger_toggle_key:Option<String>}
impl Profile {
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
        let finger_toggle_key=match result.get("finger_toggle_key") {
            Some(Value::String(key)) if !key.trim().is_empty()=>Some(normalize_key(key)?),
            Some(Value::String(_))|None=>None,
            Some(_)=>bail!("finger_toggle_key 必须是按键名字符串"),
        };
        if let Some(key)=&finger_toggle_key {
            ensure!(!key.starts_with("MOUSE_WHEEL_"),"自由触控开关不能使用滚轮，请选择键盘键或鼠标按键");
            ensure!(!bindings.keys().any(|bound|conflicts(key,bound)),"自由触控开关键 {key} 已用于其他映射，请先为它腾出按键");
            result.insert("finger_toggle_key".into(),key.clone().into());
        }else{
            result.remove("finger_toggle_key");
        }
        result.remove("hotkeys");
        let explicit_panel_settings = result.contains_key("panel_assist");
        let mut panels = (if let Some(settings) = result.get("panel_assist") {
            serde_json::from_value::<crate::panel::PanelSettings>(settings.clone())?
        } else {
            crate::panel::PanelSettings::default()
        }).validate(None)?;
        let was_disabled_by_legacy_migration = !panels.enabled
            && result.get("metadata").and_then(|metadata| metadata.get("migration_note")).and_then(Value::as_str)
                .is_some_and(|note| note.contains("已清除特殊系统快捷键"));
        if was_disabled_by_legacy_migration {
            panels.enabled = true;
        }
        // Automatic restoration must not steal a key used for manual finger control.
        // Explicitly enabled settings still report conflicts so the user can fix them.
        if (!explicit_panel_settings || was_disabled_by_legacy_migration)
            && finger_toggle_key.as_deref().is_some_and(|toggle| {
                conflicts(&panels.map_key, toggle) || conflicts(&panels.backpack_key, toggle)
        }) {
            panels.enabled = false;
        }
        if was_disabled_by_legacy_migration {
            result["metadata"]["migration_note"] = if panels.enabled {
                "已恢复背包与地图识别辅助；按对应快捷键或 Esc 关闭。"
            } else {
                "已保留原自由触控开关键；背包与地图识别辅助保持关闭，可在按键编辑器中重新配置。"
            }.into();
        }
        let panels = panels.validate(finger_toggle_key.as_deref())?;
        // SHIFT and LSHIFT share one physical slot, so only one of them may own a binding.
        let mut slots:BTreeMap<String,String>=BTreeMap::new();
        for key in bindings.keys() {
            let slot=binding_slot(key);
            if let Some(previous)=slots.insert(slot,key.clone()) {
                ensure!(false,"{key} 与 {previous} 是同一个按键（如 SHIFT 与 LSHIFT），只能绑定其中一个");
            }
        }
        let mut center:Option<[f64;2]>=None;
        for (key,binding) in &mut bindings {
            let b=binding.as_object_mut().with_context(||format!("{key} 的绑定必须是对象"))?;
            let raw_kind=b.get("kind").and_then(Value::as_str).unwrap_or(if b.contains_key("kind"){""}else{"tap"}).to_owned();
            // Legacy profiles used a dedicated "radial" kind; "skill" was removed entirely.
            let migrated=raw_kind=="radial"||raw_kind=="hold_radial";
            let kind=if migrated{"hold".to_owned()}else{raw_kind};
            ensure!(["tap","hold","joystick"].contains(&kind.as_str()),"{key} 的 kind 不支持");b.insert("kind".into(),kind.clone().into());
            if kind=="hold"&&migrated { if !b.contains_key("hold_mode") {b.insert("hold_mode".into(),"radial".into());} if !b.contains_key("radial") {b.insert("radial".into(),json!(serde_json::to_value(RadialSettings::default()).unwrap()));} }
            let x=number(b.get("x"),&format!("{key}.x"),0.,1.)?;let y=number(b.get("y"),&format!("{key}.y"),0.,1.)?;
            if kind=="joystick" {let tx=number(b.get("to_x"),"to_x",0.,1.)?;let ty=number(b.get("to_y"),"to_y",0.,1.)?;ensure!([x,y]!=[tx,ty],"{key} 摇杆方向位移必须大于零");ensure!(center.is_none_or(|c|c==[x,y]),"摇杆方向中心不一致");center=Some([x,y]);}
            if kind=="hold" {
                let mode=b.get("hold_mode").and_then(Value::as_str).unwrap_or(if b.get("radial").is_some(){"radial"}else{"hold"});
                ensure!(["hold","radial"].contains(&mode),"{key}.hold_mode 必须是 hold 或 radial");
                let mode=HoldMode::from_str(mode);b.insert("hold_mode".into(),mode.as_str().into());
                let settings: RadialSettings = serde_json::from_value(b.get("radial").cloned().unwrap_or(json!({}))).with_context(|| format!("{key} 的轮盘参数格式有误"))?;
                if mode==HoldMode::Radial {settings.validate(key)?;b.insert("radial".into(), serde_json::to_value(settings)?);}
                else {b.remove("radial");}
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
            ensure!(!key.starts_with("MOUSE_"),"摇杆修饰键 {key} 不能使用鼠标键");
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
                let validated=parsed.validate(&bindings,&modifier_keys)?;
                result.insert("moba".into(),serde_json::to_value(&validated)?);
                Some(validated)
            }
        } else {
            None
        };
        if let Some(key)=&finger_toggle_key {
            ensure!(!modifier_keys.iter().any(|other|conflicts(key,other)),"自由触控开关键 {key} 已用作摇杆修饰键");
            ensure!(!moba.as_ref().filter(|m|m.enabled).is_some_and(|m|conflicts(key,&m.stop_key)),"自由触控开关键 {key} 已用作 MOBA 停止键");
        }
        result.insert("bindings".into(),Value::Object(bindings));result.insert("joystick_options".into(),options);result.insert("mouse".into(),Value::Object(mouse));result.insert("panel_assist".into(),serde_json::to_value(&panels)?);
        let value=Value::Object(result);
        let bindings:BTreeMap<String,Binding>=value["bindings"].as_object().unwrap().iter().map(|(key,binding)|{let mut typed=binding.clone();if typed["kind"]!="joystick" {let typed=typed.as_object_mut().unwrap();typed.remove("to_x");typed.remove("to_y");}Ok((key.clone(),serde_json::from_value(typed)?))}).collect::<Result<_>>()?;
        Ok(Self{bindings,mouse:serde_json::from_value(value["mouse"].clone())?,options:serde_json::from_value(value["joystick_options"].clone())?,motion,value,panels,moba,finger_toggle_key})
    }
    pub fn load(path:&std::path::Path)->Result<Self>{Self::compile(serde_json::from_slice(&std::fs::read(path).with_context(||format!("无法读取配置 {}",path.display()))?)?)}
    pub fn is_moba(&self)->bool{self.moba.as_ref().is_some_and(|m|m.enabled)}
    pub fn is_finger_toggle_key(&self,name:&str)->bool{self.finger_toggle_key.as_deref().is_some_and(|key|conflicts(key,name))}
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

    fn panel_profile() -> Value {
        json!({"bindings": {"F": {"kind": "tap", "x": 0.5, "y": 0.5}}})
    }

    #[test]
    fn panel_assist_defaults_on_and_preserves_explicit_disable() {
        assert!(Profile::compile(panel_profile()).unwrap().panels.enabled);
        let mut value = panel_profile();
        value["panel_assist"] = json!({"enabled": false});
        let profile = Profile::compile(value).unwrap();
        assert!(!profile.panels.enabled);
        assert!(!Profile::compile(profile.value).unwrap().panels.enabled);
    }

    #[test]
    fn panel_assist_restores_130_migration_once_and_keeps_later_disable() {
        let mut value = panel_profile();
        value["panel_assist"] = json!({"enabled": false});
        value["metadata"] = json!({"migration_note": "已清除特殊系统快捷键；请在按键编辑器中捕获并配置点击、长按、长按轮盘或摇杆。"});
        let profile = Profile::compile(value).unwrap();
        assert!(profile.panels.enabled);
        assert!(Profile::compile(profile.value.clone()).unwrap().panels.enabled);
        let disabled = profile.with_value(|value| value["panel_assist"]["enabled"] = false.into()).unwrap();
        assert!(!disabled.panels.enabled);
        assert!(!Profile::compile(disabled.value).unwrap().panels.enabled);
    }

    #[test]
    fn automatic_panel_enable_preserves_existing_finger_toggle_key() {
        for key in ["M", "TAB"] {
            for migrated in [false, true] {
                let mut value = panel_profile();
                value["finger_toggle_key"] = key.into();
                if migrated {
                    value["panel_assist"] = json!({"enabled": false, "map_key": " m ", "backpack_key": " tab "});
                    value["metadata"] = json!({"migration_note": "已清除特殊系统快捷键；请在按键编辑器中捕获并配置点击、长按、长按轮盘或摇杆。"});
                }
                let profile = Profile::compile(value).unwrap();
                assert_eq!(profile.finger_toggle_key.as_deref(), Some(key));
                assert!(!profile.panels.enabled);
                assert!(!Profile::compile(profile.value).unwrap().panels.enabled);
            }
        }
    }

    #[test]
    fn explicit_panel_enable_reports_finger_toggle_conflict() {
        let mut value = panel_profile();
        value["finger_toggle_key"] = "M".into();
        value["panel_assist"] = json!({"enabled": true, "map_key": "m"});
        assert!(Profile::compile(value).unwrap_err().to_string().contains("自由触控开关键冲突"));
    }

    #[test]
    fn panel_open_keys_reject_escape_and_standalone_modifiers() {
        for key in ["esc", "CTRL", "LCTRL", "RCTRL", "SHIFT", "LSHIFT", "RSHIFT", "ALT", "LALT", "RALT", "LWIN", "RWIN"] {
            for field in ["map_key", "backpack_key"] {
                let mut value = panel_profile();
                value["panel_assist"] = json!({"enabled": true});
                value["panel_assist"][field] = key.into();
                assert!(Profile::compile(value).unwrap_err().to_string().contains("Esc 或单独的修饰键"));
            }
        }
    }
}
