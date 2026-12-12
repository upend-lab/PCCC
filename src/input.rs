use std::collections::BTreeSet;
use anyhow::Result;
use crate::{coordinate::CoordinateMapper,device::Logger,event::{Action,Event},mapping::MappingEngine,profile::Profile,scheduler::Scheduler};
pub const ALT_KEYS:&[u32]=&[0x12,0xa4,0xa5];
pub const PROTECTED:&[u32]=&[0x11,0x12,0x5b,0x5c,0x1b,0xa2,0xa3,0xa4,0xa5,0x2c,0x2d,0x2e,0x7b,0x5d];
pub fn vk_name(vk:u32)->String{match vk{0x41..=0x5a|0x30..=0x39=>char::from_u32(vk).unwrap().to_string(),0x70..=0x87=>format!("F{}",vk-0x6f),0x08=>"BACKSPACE".into(),0x09=>"TAB".into(),0x0d=>"ENTER".into(),0x10=>"SHIFT".into(),0x11=>"CTRL".into(),0x12=>"ALT".into(),0x14=>"CAPSLOCK".into(),0x1b=>"ESC".into(),0x20=>"SPACE".into(),0x21=>"PAGEUP".into(),0x22=>"PAGEDOWN".into(),0x23=>"END".into(),0x24=>"HOME".into(),0x25=>"LEFT".into(),0x26=>"UP".into(),0x27=>"RIGHT".into(),0x28=>"DOWN".into(),0x2d=>"INSERT".into(),0x2e=>"DELETE".into(),0xa0=>"LSHIFT".into(),0xa1=>"RSHIFT".into(),0xa2=>"LCTRL".into(),0xa3=>"RCTRL".into(),0xa4=>"LALT".into(),0xa5=>"RALT".into(),_=>format!("VK_{vk:02X}")}}
pub fn vk_for_name(name:&str)->Option<u32>{(0..=255).find(|vk|vk_name(*vk)==name)}
#[derive(Clone,Copy,Default,Debug)]
pub struct InputContext {pub foreground:bool,pub client:Option<[i32;4]>}
#[derive(Clone,Copy,Default,Debug)]
pub struct Routing {pub swallow:bool,pub panic:bool}
pub struct InputState {
    pub mapping:MappingEngine,pub scheduler:Scheduler,pub capturing:bool,pub capture_input:bool,pub connected:bool,pub geometry_pending:bool,pub geometry:Option<CoordinateMapper>,
    pub finger:bool,pub pick:bool,pub suspended:bool,pub trace:bool,pub raw_ready:bool,pub raw_relative:bool,pub mode:String,
    pub physical:BTreeSet<u32>,modifiers:BTreeSet<u32>,captured_keys:BTreeSet<u32>,swallowed_keys:BTreeSet<u32>,captured_mouse:BTreeSet<String>,swallowed_mouse:BTreeSet<String>,
    alt_pending:bool,finger_down:bool,finger_position:[f64;2],last_mouse:Option<[i32;2]>,wheel_remainder:i32,pub log:Logger,
}
impl InputState {
    pub fn new(profile:Profile,scheduler:Scheduler,log:Logger)->Self{let send=scheduler.clone();Self{mapping:MappingEngine::new(profile,std::sync::Arc::new(move|event|send.submit(event))),scheduler,capturing:false,capture_input:true,connected:false,geometry_pending:false,geometry:None,finger:false,pick:false,suspended:true,trace:false,raw_ready:false,raw_relative:true,mode:"DISCONNECTED".into(),physical:BTreeSet::new(),modifiers:BTreeSet::new(),captured_keys:BTreeSet::new(),swallowed_keys:BTreeSet::new(),captured_mouse:BTreeSet::new(),swallowed_mouse:BTreeSet::new(),alt_pending:false,finger_down:false,finger_position:[0.;2],last_mouse:None,wheel_remainder:0,log}}
    pub fn set_profile(&mut self,profile:Profile)->Result<()> {self.stop()?;let send=self.scheduler.clone();self.mapping=MappingEngine::new(profile,std::sync::Arc::new(move|event|send.submit(event)));Ok(())}
    pub fn ctrl(&self)->bool{[0x11,0xa2,0xa3].iter().any(|k|self.modifiers.contains(k))}
    pub fn alt(&self)->bool{ALT_KEYS.iter().any(|k|self.modifiers.contains(k))}
    pub fn seed_modifiers(&mut self,held:&[u32]){self.modifiers=held.iter().copied().collect();self.physical=held.iter().copied().collect();self.alt_pending=false;}
    pub fn release_inputs(&mut self)->Result<()> {
        self.scheduler.discard_moves();let error=self.mapping.release_all().err();let release=self.scheduler.release_all(false);self.finger_down=false;self.captured_keys.clear();self.captured_mouse.clear();self.wheel_remainder=0;self.last_mouse=None;
        if let Some(error)=error{return Err(error)}if self.connected{release?;}Ok(())
    }
    pub fn gate(&mut self,context:InputContext)->Result<bool>{let allowed=self.capturing&&self.connected&&self.geometry.is_some()&&!self.geometry_pending&&!self.ctrl()&&context.foreground;if !allowed{if !self.suspended{self.suspended=true;self.release_inputs()?;}self.mode=if !self.connected{"DISCONNECTED"}else if !self.capturing{"IDLE"}else{"SUSPENDED"}.into();return Ok(false)}if self.suspended{self.suspended=false;self.last_mouse=None;}self.mode=if self.finger{"FINGER"}else{"CAPTURING"}.into();Ok(true)}
    pub fn wants_cursor_capture(&self)->bool{self.capturing&&!self.suspended&&self.capture_input&&self.mapping.profile.mouse.look_lock&&!self.finger&&!self.mapping.profile.mouse.pointer_click&&self.mapping.profile.mouse.look}
    pub fn start(&mut self)->Result<()> {anyhow::ensure!(self.connected&&self.geometry.is_some()&&!self.geometry_pending,"请先连接 Android 并启动镜像，等待尺寸同步");self.capturing=true;self.suspended=true;self.alt_pending=false;self.captured_keys.clear();self.swallowed_keys.clear();self.captured_mouse.clear();self.swallowed_mouse.clear();self.last_mouse=None;self.mode="SUSPENDED".into();Ok(())}
    pub fn stop(&mut self)->Result<()> {self.capturing=false;self.alt_pending=false;self.suspended=true;self.mode=if self.connected{"IDLE"}else{"DISCONNECTED"}.into();self.release_inputs()}
    pub fn toggle_finger(&mut self,context:InputContext)->Result<()> {self.release_inputs()?;self.finger=!self.finger;self.gate(context)?;(self.log)(if self.finger{"手指模式：开（左键拖动，右键 BACK，中键 HOME）"}else{"手指模式：关"}.into());Ok(())}
    fn hotkey(&self,vk:u32)->bool{let target=vk_for_name(&self.mapping.profile.toggle).unwrap_or(0x74);vk==target||(target==0x10&&[0xa0,0xa1].contains(&vk))}
    pub fn keyboard(&mut self,vk:u32,down:bool,context:InputContext,now:f64)->Result<Routing>{
        let first=down&&!self.physical.contains(&vk);
        if down&&!ALT_KEYS.contains(&vk){self.alt_pending=false;}else if first&&ALT_KEYS.contains(&vk){self.alt_pending=!self.alt()&&!self.ctrl()&&![0x10,0xa0,0xa1,0x5b,0x5c].iter().any(|k|self.physical.contains(k))&&self.gate(context)?;}
        if down{self.physical.insert(vk);}else{self.physical.remove(&vk);}if [0x11,0x12,0xa2,0xa3,0xa4,0xa5,0x10,0xa0,0xa1].contains(&vk){if down{self.modifiers.insert(vk);}else{self.modifiers.remove(&vk);}}
        if down&&(vk==0x7b||(vk==0x51&&self.ctrl()&&self.alt())){self.stop()?;(self.log)("⛔ 已释放键鼠，电脑输入恢复正常".into());return Ok(Routing{swallow:false,panic:true})}
        let name=vk_name(vk);if self.trace{(self.log)(format!("按键 vk=0x{vk:02X} name={name} {} 绑定={}",if down{"↓"}else{"↑"},self.mapping.profile.resolve_key(&name).is_some()));}
        let captured=self.captured_keys.contains(&vk);let swallowed=self.swallowed_keys.contains(&vk);if !down{self.swallowed_keys.remove(&vk);if captured{self.mapping.key(&name,false,now)?;self.captured_keys.remove(&vk);}}
        let allowed=self.gate(context)?;
        if !down&&ALT_KEYS.contains(&vk)&&!self.alt(){let pending=self.alt_pending;self.alt_pending=false;if pending&&allowed{self.toggle_finger(context)?;}}
        if PROTECTED.contains(&vk){return Ok(Routing::default())}if self.alt(){return Ok(Routing{swallow:swallowed,panic:false})}
        if self.hotkey(vk){let other=self.physical.iter().any(|k|*k!=vk&&self.hotkey(*k));if first&&allowed{if !other{self.toggle_finger(context)?;}self.captured_keys.insert(vk);}if (allowed||captured)&&self.capture_input{if down{self.swallowed_keys.insert(vk);}return Ok(Routing{swallow:true,panic:false})}}
        if allowed&&!self.finger&&self.mapping.profile.resolve_key(&name).is_some(){if first{self.mapping.key(&name,true,now)?;self.captured_keys.insert(vk);}if self.capture_input&&(self.captured_keys.contains(&vk)||captured){if down{self.swallowed_keys.insert(vk);}return Ok(Routing{swallow:true,panic:false})}}
        Ok(Routing{swallow:swallowed||(captured&&self.capture_input),panic:false})
    }
    pub fn point(&self,point:[i32;2],context:InputContext)->Option<[f64;2]>{let [left,top,w,h]=context.client?;self.geometry.as_ref()?.client_to_device((point[0]-left) as f64,(point[1]-top) as f64,w as f64,h as f64).ok().flatten()}
    pub fn mouse_move(&mut self,point:[i32;2],context:InputContext,now:f64)->Result<()> {
        if !self.gate(context)?{return Ok(())}if self.finger{if self.finger_down{if let Some([x,y])=self.point(point,context){self.finger_position=[x,y];self.mapping.touch(Action::Move,99,x,y)?;}}self.last_mouse=Some(point);return Ok(())}
        if self.mapping.profile.mouse.pointer_click||(self.raw_ready&&self.raw_relative){self.last_mouse=Some(point);return Ok(())}if let Some(last)=self.last_mouse{if self.mapping.profile.mouse.look{self.mapping.mouse((point[0]-last[0]) as f64,(point[1]-last[1]) as f64,now)?;}}self.last_mouse=Some(point);Ok(())
    }
    pub fn raw_mouse(&mut self,dx:i32,dy:i32,context:InputContext,now:f64)->Result<()> {if self.gate(context)?&&!self.finger&&!self.mapping.profile.mouse.pointer_click&&self.mapping.profile.mouse.look{self.mapping.mouse(dx as f64,dy as f64,now)?;}Ok(())}
    pub fn android_key(&self,keycode:u32)->Result<()> {self.scheduler.submit_batch(vec![Event::Key{keycode,down:true},Event::Key{keycode,down:false}])}
    pub fn wheel(&mut self,delta:i32,context:InputContext,now:f64)->Result<bool>{if self.alt(){self.alt_pending=false;}if !self.gate(context)?||delta==0||self.finger{self.wheel_remainder=0;return Ok(false)}let name=if delta>0{"MOUSE_WHEEL_UP"}else{"MOUSE_WHEEL_DOWN"};if self.mapping.profile.resolve_key(name).is_none(){self.wheel_remainder=0;return Ok(false)}if self.wheel_remainder.signum()!=delta.signum(){self.wheel_remainder=0;}let total=self.wheel_remainder+delta;let steps=total.unsigned_abs()/120;self.wheel_remainder=(total.unsigned_abs()%120) as i32*total.signum();for _ in 0..steps{self.mapping.key(name,true,now)?;self.mapping.key(name,false,now)?;}Ok(self.capture_input)}
    pub fn mouse_button(&mut self,name:&str,down:bool,point:[i32;2],context:InputContext,now:f64)->Result<bool>{
        if self.alt(){self.alt_pending=false;}let captured=self.captured_mouse.contains(name);let swallowed=self.swallowed_mouse.contains(name);
        if !down{self.swallowed_mouse.remove(name);if captured{self.mapping.key(name,false,now)?;self.captured_mouse.remove(name);}}
        let allowed=self.gate(context)?;if !down{if swallowed&&name=="MOUSE_LEFT"&&self.finger_down{self.finger_down=false;self.mapping.touch(Action::Up,99,self.finger_position[0],self.finger_position[1])?;}return Ok(swallowed)}if !allowed{return Ok(false)}
        let pointer=self.mapping.profile.mouse.pointer_click;
        if self.finger&&name=="MOUSE_LEFT"{if let Some([x,y])=self.point(point,context){self.finger_down=true;self.finger_position=[x,y];self.mapping.touch(Action::Down,99,x,y)?;self.swallowed_mouse.insert(name.into());return Ok(true)}return Ok(false)}
        if (self.finger||pointer)&&["MOUSE_RIGHT","MOUSE_MIDDLE"].contains(&name){self.android_key(if name=="MOUSE_RIGHT"{4}else{3})?;self.swallowed_mouse.insert(name.into());return Ok(true)}
        if pointer&&name=="MOUSE_LEFT"{if let Some([x,y])=self.point(point,context){if self.pick{(self.log)(format!("拾取坐标 x={x:.3} y={y:.3} （\"x\": {x:.3}, \"y\": {y:.3}）"));}else{self.mapping.tap(x,y,"pointer",None,now)?;}self.swallowed_mouse.insert(name.into());return Ok(true)}return Ok(false)}
        if !self.finger&&self.mapping.profile.resolve_key(name).is_some(){self.mapping.key(name,true,now)?;self.captured_mouse.insert(name.into());if self.capture_input{self.swallowed_mouse.insert(name.into());return Ok(true)}}Ok(false)
    }
    pub fn tick(&mut self,context:InputContext,now:f64)->Result<()> {if self.gate(context)?{self.mapping.tick(now)?;}Ok(())}
}
