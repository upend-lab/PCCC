use std::collections::BTreeSet;
use anyhow::Result;
use crate::{coordinate::CoordinateMapper,device::Logger,event::Action,mapping::MappingEngine,profile::Profile,scheduler::Scheduler};
use crate::panel::{Detection,PanelKind,PanelTracker,Transition};
pub const ALT_KEYS:&[u32]=&[0x12,0xa4,0xa5];
pub fn vk_name(vk:u32)->String{match vk{0x01=>"MOUSE_LEFT".into(),0x02=>"MOUSE_RIGHT".into(),0x04=>"MOUSE_MIDDLE".into(),0x05=>"MOUSE_4".into(),0x06=>"MOUSE_5".into(),0x41..=0x5a|0x30..=0x39=>char::from_u32(vk).unwrap().to_string(),0x70..=0x87=>format!("F{}",vk-0x6f),0x08=>"BACKSPACE".into(),0x09=>"TAB".into(),0x0d=>"ENTER".into(),0x10=>"SHIFT".into(),0x11=>"CTRL".into(),0x12=>"ALT".into(),0x13=>"PAUSE".into(),0x14=>"CAPSLOCK".into(),0x1b=>"ESCAPE".into(),0x20=>"SPACE".into(),0x21=>"PAGEUP".into(),0x22=>"PAGEDOWN".into(),0x23=>"END".into(),0x24=>"HOME".into(),0x25=>"LEFT".into(),0x26=>"UP".into(),0x27=>"RIGHT".into(),0x28=>"DOWN".into(),0x2c=>"PRINTSCREEN".into(),0x2d=>"INSERT".into(),0x2e=>"DELETE".into(),0x5b=>"LWIN".into(),0x5c=>"RWIN".into(),0x5d=>"APPS".into(),0x60..=0x69=>format!("NUMPAD{}",vk-0x60),0x6a=>"MULTIPLY".into(),0x6b=>"ADD".into(),0x6c=>"SEPARATOR".into(),0x6d=>"SUBTRACT".into(),0x6e=>"DECIMAL".into(),0x6f=>"DIVIDE".into(),0x90=>"NUMLOCK".into(),0x91=>"SCROLLLOCK".into(),0xa0=>"LSHIFT".into(),0xa1=>"RSHIFT".into(),0xa2=>"LCTRL".into(),0xa3=>"RCTRL".into(),0xa4=>"LALT".into(),0xa5=>"RALT".into(),0xba=>"OEM_1".into(),0xbb=>"OEM_PLUS".into(),0xbc=>"OEM_COMMA".into(),0xbd=>"OEM_MINUS".into(),0xbe=>"OEM_PERIOD".into(),0xbf=>"OEM_2".into(),0xc0=>"OEM_3".into(),0xdb=>"OEM_4".into(),0xdc=>"OEM_5".into(),0xdd=>"OEM_6".into(),0xde=>"OEM_7".into(),0xdf=>"OEM_8".into(),0xe2=>"OEM_102".into(),_=>format!("VK_{vk:02X}")}}
pub fn vk_for_name(name:&str)->Option<u32>{(0..=255).find(|vk|vk_name(*vk)==name)}
#[derive(Clone,Copy,Default,Debug)]
pub struct InputContext {pub foreground:bool,pub client:Option<[i32;4]>}
#[derive(Clone,Copy,Default,Debug)]
pub struct Routing {pub swallow:bool,pub panic:bool}
#[derive(Clone,Copy,Default,Debug,PartialEq,Eq)]
pub enum CursorCaptureMode {#[default]None,HideAndClip,ClipOnly}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ClickCueKind {Move,Attack,Touch}
#[derive(Clone,Copy,Debug,PartialEq)]
pub enum OverlayCue {
    Click { pos: [f64; 2], kind: ClickCueKind },
    Joystick(Option<[f64; 2]>),
    RadialFinger(Option<[f64; 2]>),
}
pub type OverlaySink=std::sync::Arc<dyn Fn(OverlayCue)+Send+Sync>;
pub struct InputState {
    pub mapping:MappingEngine,pub scheduler:Scheduler,pub capturing:bool,pub capture_input:bool,pub connected:bool,pub geometry_pending:bool,pub geometry:Option<CoordinateMapper>,
    pub finger:bool,pub pick:bool,pub suspended:bool,pub trace:bool,pub raw_ready:bool,pub raw_relative:bool,pub mode:String,manual_finger:bool,
    pub physical:BTreeSet<u32>,modifiers:BTreeSet<u32>,captured_keys:BTreeSet<u32>,swallowed_keys:BTreeSet<u32>,captured_mouse:BTreeSet<String>,swallowed_mouse:BTreeSet<String>,
    alt_pending:bool,finger_down:bool,finger_position:[f64;2],moba_right_down:bool,last_mouse:Option<[i32;2]>,wheel_remainder:i32,pub log:Logger,
    pub on_overlay:Option<OverlaySink>,last_joystick_cue:Option<[f64;2]>,
    radial_finger: Option<[f64; 2]>,
    pub panel:PanelTracker,panel_restore:Option<bool>,panel_manual:bool,panel_epoch:u64,panel_opening:Option<(PanelKind,f64)>,panel_close_pending:bool,
}
impl InputState {
    pub fn new(profile:Profile,scheduler:Scheduler,log:Logger)->Self{let send=scheduler.clone();Self{mapping:MappingEngine::new(profile,std::sync::Arc::new(move|event|send.submit(event))),scheduler,capturing:false,capture_input:true,connected:false,geometry_pending:false,geometry:None,finger:false,pick:false,suspended:true,trace:false,raw_ready:false,raw_relative:true,mode:"DISCONNECTED".into(),manual_finger:false,physical:BTreeSet::new(),modifiers:BTreeSet::new(),captured_keys:BTreeSet::new(),swallowed_keys:BTreeSet::new(),captured_mouse:BTreeSet::new(),swallowed_mouse:BTreeSet::new(),alt_pending:false,finger_down:false,finger_position:[0.;2],moba_right_down:false,last_mouse:None,wheel_remainder:0,log,on_overlay:None,last_joystick_cue:None,radial_finger:None,panel:PanelTracker::default(),panel_restore:None,panel_manual:false,panel_epoch:0,panel_opening:None,panel_close_pending:false}}
    fn emit_cue(&self,cue:OverlayCue){if let Some(sink)=&self.on_overlay{sink(cue);}}
    fn sync_joystick_cue(&mut self){let current=self.mapping.touches.get(&0).copied();if current!=self.last_joystick_cue{self.last_joystick_cue=current;self.emit_cue(OverlayCue::Joystick(current));}}
    fn base_finger_mode(&self) -> bool {
        self.manual_finger || (self.panel_restore.is_some() && !self.panel_manual)
    }
    // Keep the button and any held movement keys down while the temporary finger drags.
    fn sync_radial_finger(&mut self) {
        let point = self.mapping.radial_pointer();
        if point == self.radial_finger {
            return;
        }
        if point.is_some() != self.radial_finger.is_some() {
            self.finger = point.is_some() || self.base_finger_mode();
            // Keep the last absolute sample when entering so the first drag delta is retained.
            if point.is_none() {
                self.last_mouse = None;
            }
            self.wheel_remainder = 0;
            if self.capturing && !self.suspended {
                self.mode = self.active_mode().into();
            }
        }
        self.radial_finger = point;
        self.emit_cue(OverlayCue::RadialFinger(point));
    }

    fn mapped_key(&mut self, name: &str, down: bool, now: f64) -> Result<()> {
        self.mapping.key(name, down, now)?;
        self.sync_radial_finger();
        self.sync_joystick_cue();
        Ok(())
    }
    pub fn set_profile(&mut self,profile:Profile)->Result<()> {self.stop()?;let send=self.scheduler.clone();self.mapping=MappingEngine::new(profile,std::sync::Arc::new(move|event|send.submit(event)));self.sync_joystick_cue();Ok(())}
    pub fn ctrl(&self)->bool{[0x11,0xa2,0xa3].iter().any(|k|self.modifiers.contains(k))}
    pub fn alt(&self)->bool{ALT_KEYS.iter().any(|k|self.modifiers.contains(k))}
    // Only an Alt press actually routed to a binding can be held alongside game keys.
    // Physical Alt still counts for the emergency chord, even when captured.
    fn system_alt(&self) -> bool {
        ALT_KEYS.iter().any(|k| self.modifiers.contains(k) && !self.captured_keys.contains(k))
    }
    pub fn shift(&self)->bool{[0x10,0xa0,0xa1].iter().any(|k|self.modifiers.contains(k))}
    pub fn seed_modifiers(&mut self,held:&[u32]){self.modifiers=held.iter().copied().collect();self.physical=held.iter().copied().collect();self.alt_pending=false;}
    pub fn release_inputs(&mut self)->Result<()> {
        self.scheduler.discard_moves();let error=self.mapping.release_all().err();let release=self.scheduler.release_all(false);self.finger_down=false;self.moba_right_down=false;self.captured_keys.clear();self.captured_mouse.clear();self.wheel_remainder=0;self.last_mouse=None;self.sync_joystick_cue();self.sync_radial_finger();
        if !self.mapping.has_radial(){self.finger=self.base_finger_mode();}
        if let Some(error)=error{return Err(error)}if self.connected{release?;}Ok(())
    }
    fn active_mode(&self) -> &'static str {
        if self.finger { "FINGER" } else if self.mapping.profile.is_moba() { "MOBA" } else { "CAPTURING" }
    }
    pub fn gate(&mut self,context:InputContext)->Result<bool>{let allowed=self.capturing&&self.connected&&self.geometry.is_some()&&!self.geometry_pending&&context.foreground;if !allowed{self.alt_pending=false;if !self.suspended{self.suspended=true;if self.panel_opening.is_some(){self.reset_panel();}self.panel.suspend();self.panel_epoch=self.panel_epoch.wrapping_add(1);self.release_inputs()?;}self.mode=if !self.connected{"DISCONNECTED"}else if !self.capturing{"IDLE"}else{"SUSPENDED"}.into();return Ok(false)}if self.suspended{self.suspended=false;self.last_mouse=None;}if let Some(g)=&self.geometry{self.mapping.set_aspect(g.device_size[0] as f64/g.device_size[1] as f64);}self.mode=self.active_mode().into();Ok(true)}
    pub fn cursor_capture_mode(&self)->CursorCaptureMode{
        if !self.capturing || self.suspended || !self.capture_input { return CursorCaptureMode::None; }
        // The visible pointer for a radial drag is drawn at the actual Android touch.
        if self.radial_finger.is_some() { return CursorCaptureMode::HideAndClip; }
        if self.finger { return CursorCaptureMode::None; }
        if self.mapping.profile.is_moba(){return if self.mapping.profile.moba.as_ref().is_some_and(|m|m.clip_cursor){CursorCaptureMode::ClipOnly}else{CursorCaptureMode::None}}
        if self.mapping.profile.mouse.look_lock&&!self.mapping.profile.mouse.pointer_click&&self.mapping.profile.mouse.look{CursorCaptureMode::HideAndClip}else{CursorCaptureMode::None}
    }
    pub fn wants_cursor_capture(&self)->bool{self.cursor_capture_mode()!=CursorCaptureMode::None}
    pub fn start(&mut self)->Result<()> {anyhow::ensure!(self.connected&&self.geometry.is_some()&&!self.geometry_pending,"请先连接 Android 并启动镜像，等待尺寸同步");self.capturing=true;self.suspended=true;self.alt_pending=false;self.moba_right_down=false;self.captured_keys.clear();self.swallowed_keys.clear();self.captured_mouse.clear();self.swallowed_mouse.clear();self.last_mouse=None;self.mode="SUSPENDED".into();Ok(())}
    pub fn stop(&mut self)->Result<()> {self.capturing=false;self.alt_pending=false;self.suspended=true;self.reset_panel();self.mode=if self.connected{"IDLE"}else{"DISCONNECTED"}.into();self.release_inputs()}
    pub fn toggle_finger(&mut self,context:InputContext)->Result<()> {let enable=!self.finger;self.manual_finger=enable;if self.panel.active.is_some()||self.panel_opening.is_some(){self.panel_manual=true;}self.release_inputs()?;self.finger=enable;self.gate(context)?;(self.log)(if self.finger{"自由触控：开（左键拖动，其他键保持自定义映射）"}else{"自由触控：关"}.into());Ok(())}
    pub fn reset_panel(&mut self){if !self.panel_manual{if let Some(previous)=self.panel_restore.take(){self.finger=previous;}}self.panel=PanelTracker::default();self.panel_restore=None;self.panel_manual=false;self.panel_opening=None;self.panel_close_pending=false;self.panel_epoch=self.panel_epoch.wrapping_add(1);}
    pub fn panel_enabled(&self)->bool{self.mapping.profile.panels.enabled&&self.mapping.profile.mouse.look&&!self.mapping.profile.mouse.pointer_click&&!self.mapping.profile.is_moba()}
    pub fn panel_sample(&self,context:InputContext)->Option<u64>{(self.panel_enabled()&&self.capturing&&self.connected&&!self.suspended&&!self.geometry_pending&&!self.ctrl()&&!self.system_alt()&&context.foreground).then_some(self.panel_epoch)}
    pub fn observe_panel(&mut self,detection:Detection,context:InputContext,epoch:u64,now:f64)->Result<()> {
        if self.panel_sample(context)!=Some(epoch){return Ok(())}
        let close_started=self.panel.close_started();
        match self.panel.observe(detection,now){
            Some(Transition::Open(kind))=>{let opening=self.panel_opening.take();if opening.is_none(){if !self.finger||self.mapping.has_radial(){self.release_inputs()?;}self.panel_restore=Some(self.finger);self.panel_manual=false;self.finger=self.base_finger_mode();self.last_mouse=None;}self.gate(context)?;let timing=opening.map_or(String::new(),|(_,started)|format!("（画面确认 {:.0}ms）",(now-started)*1000.));(self.log)(format!("{}已打开{timing}；Esc 或对应快捷键关闭",if kind==PanelKind::Backpack{"背包"}else{"地图"}));}
            Some(Transition::Closed)=>{self.release_inputs()?;self.finger=if self.panel_manual{self.manual_finger}else{self.panel_restore.take().unwrap_or(false)};self.panel_restore=None;self.panel_manual=false;self.panel_opening=None;self.panel_close_pending=false;self.last_mouse=None;self.gate(context)?;let timing=close_started.map_or(String::new(),|started|format!("（关闭确认 {:.0}ms）",(now-started)*1000.));(self.log)(format!("界面已关闭{timing}：恢复原来的控制模式"));}
            None=>{}
        }
        if self.panel_close_pending&&self.panel.active.is_some(){self.close_panel(context,now)?;}
        Ok(())
    }
    fn close_panel(&mut self,context:InputContext,now:f64)->Result<bool>{
        let Some([x,y])=self.panel.close_target(now)else{return Ok(false)};
        let [x,y]=self.geometry.as_ref().unwrap().video_to_device(x,y)?;
        self.release_inputs()?;
        self.mapping.tap(x,y,"panel-close",Some(40.),now)?;
        self.panel.closing(now);self.panel_close_pending=false;self.panel_epoch=self.panel_epoch.wrapping_add(1);self.gate(context)?;
        (self.log)("界面关闭点击已发送，等待画面确认".into());
        Ok(true)
    }
    fn panel_kind_for_key(&self,name:&str)->Option<PanelKind>{
        if name==self.mapping.profile.panels.backpack_key{Some(PanelKind::Backpack)}
        else if name==self.mapping.profile.panels.map_key{Some(PanelKind::Map)}
        else{None}
    }
    fn panel_shortcut_plain(&self)->bool{
        !self.ctrl()&&!self.alt()&&!self.shift()&&!self.physical.iter().any(|key|[0x5b,0x5c].contains(key))
    }
    fn open_panel(&mut self,kind:PanelKind,name:&str,context:InputContext,now:f64)->Result<bool>{
        let Some(key)=self.mapping.profile.resolve_key(name)else{
            (self.log)(format!("{name} 尚未设置点击点位，请在按键编辑器中设置{}按钮",if kind==PanelKind::Map{"地图"}else{"背包"}));
            return Ok(false)
        };
        if !self.mapping.profile.bindings.get(&key).is_some_and(|binding|binding.kind=="tap"){
            (self.log)(format!("{name} 必须配置为点击类型，才能打开{}",if kind==PanelKind::Map{"地图"}else{"背包"}));
            return Ok(false)
        }
        self.release_inputs()?;
        self.mapped_key(name,true,now)?;
        self.panel.request_open(kind,now);
        self.panel_opening=Some((kind,now));
        self.panel_close_pending=false;
        self.panel_restore=Some(self.finger);
        self.panel_manual=false;
        self.finger=true;
        self.last_mouse=None;
        self.panel_epoch=self.panel_epoch.wrapping_add(1);
        self.gate(context)?;
        (self.log)(format!("已点击{}按钮，进入手指模式等待画面确认",if kind==PanelKind::Map{"地图"}else{"背包"}));
        Ok(true)
    }
    pub fn keyboard(&mut self,vk:u32,down:bool,context:InputContext,now:f64)->Result<Routing>{
        let first=down&&!self.physical.contains(&vk);
        let name = vk_name(vk);
        if down{self.physical.insert(vk);}else{self.physical.remove(&vk);}if [0x11,0x12,0xa2,0xa3,0xa4,0xa5,0x10,0xa0,0xa1].contains(&vk){if down{self.modifiers.insert(vk);}else{self.modifiers.remove(&vk);}}
        if down&&vk==0x51&&self.ctrl()&&self.alt(){self.stop()?;(self.log)("⛔ 已释放键鼠，电脑输入恢复正常".into());return Ok(Routing{swallow:false,panic:true})}
        if self.trace{(self.log)(format!("按键 vk=0x{vk:02X} name={name} {} 绑定={}",if down{"↓"}else{"↑"},self.mapping.profile.resolve_key(&name).is_some()));}
        // Gate before handling releases so a focus change cancels the drag at its center.
        let allowed = self.gate(context)?;
        let captured = self.captured_keys.contains(&vk);
        let swallowed = self.swallowed_keys.contains(&vk);
        if !down {
            self.swallowed_keys.remove(&vk);
            if self.captured_keys.remove(&vk) {
                if self.mapping.radial_key().is_some_and(|key|self.mapping.profile.resolve_key(&name).as_deref()==Some(key))&&self.mapping.radial_selecting(){self.end_radial_selection();}
                self.mapped_key(&name, false, now)?;
            }
        }
        if allowed && self.mapping.profile.is_finger_toggle_key(&name) {
            if down && first {
                self.toggle_finger(context)?;
                self.captured_keys.insert(vk);
            }
            if self.capture_input && (self.captured_keys.contains(&vk) || captured || swallowed) {
                if down { self.swallowed_keys.insert(vk); }
                return Ok(Routing { swallow: true, panic: false });
            }
        }
        if allowed&&self.panel_enabled()&&self.panel_shortcut_plain(){
            let shortcut_kind=self.panel_kind_for_key(&name);
            let current_panel=self.panel.active.or(self.panel_opening.map(|(kind,_)|kind));
            let close_requested=current_panel.is_some_and(|kind|{
                name=="ESCAPE"||match kind{
                    PanelKind::Backpack=>name==self.mapping.profile.panels.backpack_key,
                    PanelKind::Map=>name==self.mapping.profile.panels.map_key,
                }
            });
            if down&&close_requested{
                if first{
                    self.panel_close_pending=true;
                    self.close_panel(context,now)?;
                }
                if self.capture_input{self.swallowed_keys.insert(vk);}
                return Ok(Routing{swallow:self.capture_input||swallowed,panic:false});
            }
            if down&&first&&self.panel.active.is_none()&&self.panel_opening.is_none(){
                if let Some(kind)=shortcut_kind{
                    if self.open_panel(kind,&name,context,now)?{
                        self.captured_keys.insert(vk);
                        if self.capture_input{self.swallowed_keys.insert(vk);}
                        return Ok(Routing{swallow:self.capture_input||swallowed,panic:false});
                    }
                }
            }
        }
        if allowed && self.mapping.profile.resolve_key(&name).is_some() {
            if first {
                self.mapped_key(&name, true, now)?;
                self.captured_keys.insert(vk);
            }
            if self.capture_input && (self.captured_keys.contains(&vk) || captured) {
                if down { self.swallowed_keys.insert(vk); }
                return Ok(Routing { swallow: true, panic: false });
            }
        }
        Ok(Routing{swallow:swallowed||(captured&&self.capture_input),panic:false})
    }
    fn sync_radial(&mut self,now:f64){if self.mapping.update_radial(now)&&!self.finger{self.finger=true;self.mode=self.active_mode().into();self.last_mouse=None;(self.log)("选药轮盘已开启：移动鼠标拖动原触点，松开打药键完成选择".into());}}
    fn end_radial_selection(&mut self){if self.finger_down{self.finger_down=false;let _=self.mapping.touch(Action::Up,99,self.finger_position[0],self.finger_position[1]);}self.finger=self.base_finger_mode();self.last_mouse=None;self.mode=self.active_mode().into();(self.log)("已结束选药，恢复原来的控制模式".into());}
    pub fn point(&self,point:[i32;2],context:InputContext)->Option<[f64;2]>{let [left,top,w,h]=context.client?;self.geometry.as_ref()?.client_to_device((point[0]-left) as f64,(point[1]-top) as f64,w as f64,h as f64).ok().flatten()}
    pub fn mouse_move(&mut self,point:[i32;2],context:InputContext,now:f64)->Result<()> {
        if !self.gate(context)?{return Ok(())}
        if self.mapping.radial_selecting() {
            if !(self.raw_ready && self.raw_relative) {
              if let Some(last) = self.last_mouse {
                if let (Some(previous), Some(current)) = (self.point(last, context), self.point(point, context)) {
                    let dx = current[0] - previous[0];
                    let dy = current[1] - previous[1];
                    if dx != 0. || dy != 0. {
                        self.mapping.move_radial_by(dx, dy, now)?;
                        self.sync_radial_finger();
                    }
                }
              }
            }
            self.last_mouse = Some(point);
            return Ok(());
        }
        if self.mapping.has_radial() {self.last_mouse=Some(point);return Ok(())}
        if self.finger{if self.finger_down{if let Some([x,y])=self.point(point,context){self.finger_position=[x,y];self.mapping.touch(Action::Move,99,x,y)?;}}self.last_mouse=Some(point);return Ok(())}
        if self.mapping.profile.is_moba(){
            if let Some([x,y])=self.point(point,context){
                if self.finger_down{self.finger_position=[x,y];self.mapping.touch(Action::Move,99,x,y)?;}
                self.mapping.moba_cursor_move([x,y],now)?;
                self.sync_joystick_cue();
            }
            self.last_mouse=Some(point);return Ok(())
        }
        if self.mapping.profile.mouse.pointer_click||(self.raw_ready&&self.raw_relative){self.last_mouse=Some(point);return Ok(())}if let Some(last)=self.last_mouse{if self.mapping.profile.mouse.look{self.mapping.mouse((point[0]-last[0]) as f64,(point[1]-last[1]) as f64,now)?;}}self.last_mouse=Some(point);Ok(())
    }
    pub fn raw_mouse(&mut self, dx: i32, dy: i32, context: InputContext, now: f64) -> Result<()> {
        if !self.gate(context)? { return Ok(()); }
        if self.mapping.radial_selecting() {
            self.mapping.move_radial_by_mouse(dx as f64, dy as f64, now)?;
            self.sync_radial_finger();
        } else if !self.mapping.has_radial() && (!self.finger && !self.mapping.profile.mouse.pointer_click && !self.mapping.profile.is_moba() && self.mapping.profile.mouse.look) {
            self.mapping.mouse(dx as f64, dy as f64, now)?;
            self.sync_radial_finger();
        }
        Ok(())
    }
    pub fn wheel(&mut self,delta:i32,horizontal:bool,context:InputContext,now:f64)->Result<bool>{if self.alt(){self.alt_pending=false;}if !self.gate(context)?||delta==0{self.wheel_remainder=0;return Ok(false)}let name=match (horizontal,delta>0){(false,true)=>"MOUSE_WHEEL_UP",(false,false)=>"MOUSE_WHEEL_DOWN",(true,true)=>"MOUSE_WHEEL_RIGHT",(true,false)=>"MOUSE_WHEEL_LEFT"};if self.mapping.profile.resolve_key(name).is_none(){self.wheel_remainder=0;return Ok(false)}if self.wheel_remainder.signum()!=delta.signum(){self.wheel_remainder=0;}let total=self.wheel_remainder+delta;let steps=total.unsigned_abs()/120;self.wheel_remainder=(total.unsigned_abs()%120) as i32*total.signum();for _ in 0..steps{self.mapped_key(name,true,now)?;self.mapped_key(name,false,now)?;}Ok(self.capture_input)}
    pub fn mouse_button(&mut self,name:&str,down:bool,point:[i32;2],context:InputContext,now:f64)->Result<bool>{
        if self.alt() { self.alt_pending = false; }
        let allowed = self.gate(context)?;
        if !down{
            let swallowed = self.swallowed_mouse.remove(name);
            if self.captured_mouse.remove(name) {
                if self.mapping.radial_key()==Some(name)&&self.mapping.radial_selecting(){self.end_radial_selection();}
                self.mapped_key(name, false, now)?;
            }
            if swallowed&&name=="MOUSE_LEFT"&&self.finger_down{self.finger_down=false;self.mapping.touch(Action::Up,99,self.finger_position[0],self.finger_position[1])?;}
            if name=="MOUSE_RIGHT"&&self.moba_right_down{self.moba_right_down=false;self.mapping.moba_move_up(now)?;self.sync_joystick_cue();}
            return Ok(swallowed)
        }
        if !allowed{return Ok(false)}
        if self.mapping.radial_selecting() {
            if name!="MOUSE_LEFT"&&self.mapping.radial_key()==Some(name){self.mapped_key(name,true,now)?;self.captured_mouse.insert(name.into());if self.capture_input{self.swallowed_mouse.insert(name.into());return Ok(true)}return Ok(false)}
            if name=="MOUSE_LEFT"{if self.capture_input{self.swallowed_mouse.insert(name.into());}return Ok(self.capture_input)}
            if self.capture_input { self.swallowed_mouse.insert(name.into()); }
            return Ok(self.capture_input);
        }
        if self.mapping.has_radial(){if self.capture_input{self.swallowed_mouse.insert(name.into());return Ok(true)}return Ok(false)}
        if self.mapping.profile.is_finger_toggle_key(name) {
            self.toggle_finger(context)?;
            self.captured_mouse.insert(name.into());
            if self.capture_input {
                self.swallowed_mouse.insert(name.into());
                return Ok(true);
            }
            return Ok(false);
        }
        if self.finger&&name=="MOUSE_LEFT"{if let Some([x,y])=self.point(point,context){self.finger_down=true;self.finger_position=[x,y];self.mapping.touch(Action::Down,99,x,y)?;self.emit_cue(OverlayCue::Click{pos:[x,y],kind:ClickCueKind::Touch});self.swallowed_mouse.insert(name.into());return Ok(true)}return Ok(false)}
        if self.mapping.profile.resolve_key(name).is_some() {
            self.mapped_key(name,true,now)?;
            self.captured_mouse.insert(name.into());
            if self.capture_input{self.swallowed_mouse.insert(name.into());return Ok(true)}
            return Ok(false)
        }
        if self.finger{return Ok(false)}
        if !self.finger&&self.mapping.profile.is_moba(){
            if name=="MOUSE_RIGHT"{
                if let Some(pos)=self.point(point,context){
                    self.moba_right_down=true;self.mapping.moba_move_down(pos,now)?;self.sync_joystick_cue();
                    self.emit_cue(OverlayCue::Click{pos,kind:ClickCueKind::Move});
                    if self.capture_input{self.swallowed_mouse.insert(name.into());return Ok(true)}
                }
                return Ok(false)
            }
            if name=="MOUSE_LEFT"{
                let cursor=self.point(point,context);
                if !self.shift()&&!self.pick&&self.mapping.profile.resolve_key(name).is_some(){
                    self.mapping.key(name,true,now)?;self.captured_mouse.insert(name.into());
                    if let Some(pos)=cursor{self.emit_cue(OverlayCue::Click{pos,kind:ClickCueKind::Attack});}
                    if self.capture_input{self.swallowed_mouse.insert(name.into());return Ok(true)}
                    return Ok(false)
                }
                if let Some([x,y])=cursor{
                    if self.pick{(self.log)(format!("拾取坐标 x={x:.3} y={y:.3} （\"x\": {x:.3}, \"y\": {y:.3}）"));}
                    else{self.finger_down=true;self.finger_position=[x,y];self.mapping.touch(Action::Down,99,x,y)?;self.emit_cue(OverlayCue::Click{pos:[x,y],kind:ClickCueKind::Touch});}
                    self.swallowed_mouse.insert(name.into());return Ok(true)
                }
                return Ok(false)
            }
            if self.mapping.profile.resolve_key(name).is_some(){
                self.mapping.key(name,true,now)?;self.captured_mouse.insert(name.into());
                if self.capture_input{self.swallowed_mouse.insert(name.into());return Ok(true)}
            }
            return Ok(false)
        }
        let pointer=self.mapping.profile.mouse.pointer_click;
        if pointer&&name=="MOUSE_LEFT"&&self.mapping.profile.resolve_key(name).is_none(){if let Some([x,y])=self.point(point,context){if self.pick{(self.log)(format!("拾取坐标 x={x:.3} y={y:.3} （\"x\": {x:.3}, \"y\": {y:.3}）"));}else{self.mapping.tap(x,y,"pointer",None,now)?;self.emit_cue(OverlayCue::Click{pos:[x,y],kind:ClickCueKind::Touch});}self.swallowed_mouse.insert(name.into());return Ok(true)}return Ok(false)}
        if !self.finger&&self.mapping.profile.resolve_key(name).is_some(){self.mapping.key(name,true,now)?;self.captured_mouse.insert(name.into());if self.capture_input{self.swallowed_mouse.insert(name.into());return Ok(true)}}Ok(false)
    }
    pub fn tick(&mut self,context:InputContext,now:f64)->Result<()> {if self.gate(context)?{if self.panel_opening.is_some_and(|(_,started)|now-started>2.5){self.release_inputs()?;self.reset_panel();self.gate(context)?;(self.log)("界面打开未确认：结束等待，恢复原来的鼠标模式（保留手动选择）".into());}self.mapping.tick(now)?;self.sync_radial(now);self.sync_radial_finger();self.sync_joystick_cue();}Ok(())}
}
