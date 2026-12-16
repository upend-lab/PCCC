use std::{collections::{BTreeMap,BTreeSet},sync::Arc};
use anyhow::{Result,ensure};
use crate::{event::{Action,Event},motion::{SmoothJitter,Transition,triangular},profile::{Profile,Binding,normalize_key}};
pub type Emitter=Arc<dyn Fn(Event)->Result<()>+Send+Sync>;
const DEFAULT_INPUT_JITTER:f64=0.0025;
fn random_jitter_hz()->f64{rand::random_range(1.0..=14.0)}
struct Hold {id:u64,origin:[f64;2],motion:Option<SmoothJitter>,last_emit:f64}
struct Tap {token:String,id:u64,deadline:f64,origin:[f64;2],motion:Option<SmoothJitter>,last_emit:f64}

struct RadialDrag {
    key: String,
    id: u64,
    ready_at: f64,
    selecting: bool,
    center: [f64; 2],
    position: [f64; 2],
    motion: SmoothJitter,
    radius: f64,
    mouse_distance: f64,
}

impl RadialDrag {
}

pub struct MappingEngine {
    pub profile:Profile,pub touches:BTreeMap<u64,[f64;2]>,pub pressed:BTreeSet<String>,
    emit:Emitter,physical:BTreeMap<String,String>,order:BTreeMap<String,u64>,next_order:u64,next_id:u64,
    holds:BTreeMap<String,Hold>,taps:Vec<Tap>,joystick_keys:Vec<String>,joystick_motion:Option<Transition>,joystick_jitter:Option<SmoothJitter>,
    sprint_started:Option<f64>,sprint_amount:f64,pub look_position:[f64;2],look_pending:[f64;2],look_ready_at:f64,look_last_input:f64,
    aspect:f64,moba_right_held:bool,moba_right_started:f64,moba_walk_deadline:Option<f64>,moba_move_target:Option<[f64;2]>,
    radial: Option<RadialDrag>,
}
impl MappingEngine {
    pub fn new(profile:Profile,emit:Emitter)->Self {let joystick_keys=profile.bindings.iter().filter(|(_,b)|b.kind=="joystick").map(|(k,_)|k.clone()).collect();let origin=profile.mouse.origin;Self{profile,emit,touches:BTreeMap::new(),pressed:BTreeSet::new(),physical:BTreeMap::new(),order:BTreeMap::new(),next_order:0,next_id:2,holds:BTreeMap::new(),taps:vec![],joystick_keys,joystick_motion:None,joystick_jitter:None,sprint_started:None,sprint_amount:0.,look_position:origin,look_pending:[0.;2],look_ready_at:0.,look_last_input:0.,aspect:16./9.,moba_right_held:false,moba_right_started:0.,moba_walk_deadline:None,moba_move_target:None,radial:None}}
    pub fn set_aspect(&mut self,aspect:f64){if aspect.is_finite()&&aspect>0.05&&aspect<20.{self.aspect=aspect;}}
    pub fn has_radial(&self)->bool{self.radial.is_some()}
    pub fn radial_selecting(&self)->bool{self.radial.as_ref().is_some_and(|r|r.selecting)}
    pub fn radial_key(&self)->Option<&str>{self.radial.as_ref().map(|r|r.key.as_str())}
    pub fn touch(&mut self,action:Action,id:u64,x:f64,y:f64)->Result<()> {
        ensure!(x.is_finite()&&y.is_finite(),"触控坐标必须为有限数字");
        let active=self.touches.contains_key(&id);if (action==Action::Down&&active)||(action!=Action::Down&&!active){return Ok(())}
        let point=[x.clamp(0.,1.),y.clamp(0.,1.)];(self.emit)(Event::Touch{action,pointer_id:id,x:point[0],y:point[1]})?;
        if action==Action::Up{self.touches.remove(&id);}else{self.touches.insert(id,point);}
        if id==1{self.look_position=point;}Ok(())
    }
    fn point(&self,id:u64,fallback:[f64;2])->[f64;2]{self.touches.get(&id).copied().unwrap_or(fallback)}
    fn up(&mut self,id:u64,fallback:[f64;2])->Result<()> {let [x,y]=self.point(id,fallback);self.touch(Action::Up,id,x,y)}
    fn allocate(&mut self)->Result<u64>{
        if self.touches.len()>=8&&!self.taps.is_empty(){let index=self.taps.iter().enumerate().min_by(|(_,a),(_,b)|a.deadline.total_cmp(&b.deadline)).unwrap().0;let id=self.taps[index].id;self.up(id,[0.;2])?;self.taps.remove(index);}
        for _ in 0..62{let id=self.next_id;self.next_id=2+(self.next_id-1)%62;if !self.touches.contains_key(&id){return Ok(id)}}anyhow::bail!("映射同时按下的按钮超过 62 个")
    }
    fn jitter_amount(binding:&Binding)->f64{binding.jitter.max(DEFAULT_INPUT_JITTER)}
    fn jitter_point(point:[f64;2],amount:f64)->[f64;2]{point.map(|v|(v+triangular(amount.min(v).min(1.-v))).clamp(0.,1.))}
    fn jittered(binding:&Binding)->[f64;2]{Self::jitter_point(binding.position(),Self::jitter_amount(binding))}
    pub fn key(&mut self,name:&str,down:bool,now:f64)->Result<()> {
        let Ok(physical)=normalize_key(name)else{return Ok(())};let Some(name)=self.profile.resolve_key(&physical)else{return Ok(())};
        if down {if self.physical.contains_key(&physical){return Ok(())}self.physical.insert(physical.clone(),name.clone());if !self.pressed.insert(name.clone()){return Ok(())}self.next_order+=1;self.order.insert(name.clone(),self.next_order);}else{if self.physical.remove(&physical).is_none(){return Ok(())}if self.physical.values().any(|n|n==&name){return Ok(())}self.pressed.remove(&name);self.order.remove(&name);}
        if [&self.profile.options.radius_modifier,&self.profile.options.walk_modifier].iter().any(|m|m.as_ref().is_some_and(|m|m.key==name)){return self.update_joystick(now,false)}
        if self.profile.moba.as_ref().filter(|m|m.enabled&&!m.stop_key.is_empty()).is_some_and(|m|m.stop_key==name){if down{self.moba_stop_move()?;}return Ok(())}
        let binding=self.profile.bindings[&name].clone();
        match if binding.kind=="hold"&&binding.hold_mode==crate::profile::HoldMode::Radial{"radial"}else{binding.kind.as_str()}{
            "radial" => {
                if down && self.radial.is_none() {
                    // The game times the physical press. Never synthesize a second tap.
                    self.reset_look()?;
                    let id = self.allocate()?;
                    let amount=Self::jitter_amount(&binding);
                    let [x,y]=Self::jittered(&binding);
                    self.touch(Action::Down, id, x, y)?;
                    let settings = binding.radial.unwrap_or_default();
                    self.radial = Some(RadialDrag {
                        key: name, id, ready_at: now + settings.delay_ms / 1000., selecting: false,
                        center: settings.center.unwrap_or(binding.position()), position:[x,y],
                        motion:SmoothJitter::new(x,y,amount,random_jitter_hz(),now),
                        radius: settings.radius, mouse_distance: settings.mouse_distance,
                    });
                } else if !down && self.radial.as_ref().is_some_and(|r| r.key == name) {
                    let drag = self.radial.take().unwrap();
                    self.up(drag.id, binding.position())?;
                }
            }
            "tap"|"hold" if physical.starts_with("MOUSE_WHEEL_")=>{if down{self.tap_with_jitter(binding.x,binding.y,&name,binding.tap_ms,Self::jitter_amount(&binding),now)?;}}
            "tap" if down=>{self.tap_with_jitter(binding.x,binding.y,&name,binding.tap_ms,Self::jitter_amount(&binding),now)?;}
            "hold"=>if down{let id=self.allocate()?;let [x,y]=Self::jittered(&binding);let amount=Self::jitter_amount(&binding);self.touch(Action::Down,id,x,y)?;self.holds.insert(name,Hold{id,origin:[x,y],motion:Some(SmoothJitter::new(x,y,amount,random_jitter_hz(),now)),last_emit:now});}else if let Some(state)=self.holds.remove(&name){self.up(state.id,binding.position())?;},
            "joystick"=>{if down{self.joystick_jitter=None;}if self.profile.options.auto_sprint.as_ref().is_some_and(|s|s.key==name){self.sprint_started=down.then_some(now);self.sprint_amount=0.;}self.update_joystick(now,false)?;}
            _=>{}
        }Ok(())
    }
    pub fn tap(&mut self,x:f64,y:f64,token:&str,duration:Option<f64>,now:f64)->Result<()> {
        self.tap_with_jitter(x,y,token,duration,DEFAULT_INPUT_JITTER,now)
    }
    fn tap_with_jitter(&mut self,x:f64,y:f64,token:&str,duration:Option<f64>,amount:f64,now:f64)->Result<()> {
        let duration=duration.unwrap_or(self.profile.motion.tap_ms);ensure!(duration.is_finite()&&(0. ..=250.).contains(&duration),"tap_ms 必须为 0..250");
        if let Some(index)=self.taps.iter().position(|t|t.token==token){self.up(self.taps[index].id,[x,y])?;self.taps.remove(index);}
        let [x,y]=Self::jitter_point([x,y],amount);let id=self.allocate()?;self.touch(Action::Down,id,x,y)?;
        let hz=random_jitter_hz();
        if duration>0.{let motion=(duration/1000.>=1./hz).then(||SmoothJitter::new(x,y,amount,hz,now));self.taps.push(Tap{token:token.into(),id,deadline:now+duration/1000.,origin:[x,y],motion,last_emit:now});}else{self.touch(Action::Up,id,x,y)?;}Ok(())
    }
    fn update_joystick(&mut self,now:f64,only_changed:bool)->Result<()> {
        let Some(first)=self.joystick_keys.first()else{return Ok(())};let center=self.profile.bindings[first].position();
        let active:Vec<_>=self.joystick_keys.iter().filter(|k|self.pressed.contains(*k)).cloned().collect();
        if active.is_empty(){self.sprint_started=None;self.sprint_amount=0.;self.up(0,center)?;self.joystick_motion=None;self.joystick_jitter=None;return Ok(())}
        let mut rx=self.joystick_keys.iter().map(|k|(self.profile.bindings[k].to_x-center[0]).abs()).fold(0.,f64::max);
        let vertical=self.joystick_keys.iter().map(|k|(self.profile.bindings[k].to_y-center[1]).abs()).fold(0.,f64::max);if rx==0.{rx=vertical;}let ry=if vertical==0.{rx}else{vertical};
        let vectors:Vec<_>=active.iter().map(|k|(k,(self.profile.bindings[k].to_x-center[0])/rx,(self.profile.bindings[k].to_y-center[1])/ry)).collect();
        let (vx,vy)=if self.profile.options.opposite=="last"{let axis=|vertical:bool|vectors.iter().filter(|v|if vertical {v.2.abs()>1e-12}else{v.1.abs()>1e-12}).max_by_key(|v|self.order.get(v.0).copied().unwrap_or(0)).map_or(0.,|v|if vertical {v.2}else{v.1});(axis(false),axis(true))}else{(vectors.iter().map(|v|v.1).sum::<f64>(),vectors.iter().map(|v|v.2).sum::<f64>())};
        let length=vx.hypot(vy).max(1.);let options=&self.profile.options;
        let walking=options.walk_modifier.as_ref().is_some_and(|m|self.pressed.contains(&m.key));
        let scale=if walking{options.walk_modifier.as_ref().unwrap().scale}else{options.radius_modifier.as_ref().filter(|m|self.pressed.contains(&m.key)).map_or(1.,|m|m.scale)};
        if let Some(sprint)=&options.auto_sprint {
            if !self.pressed.contains(&sprint.key)||vy>=-1e-12||walking||scale<1.{self.sprint_started=None;self.sprint_amount=0.;}else{let start=*self.sprint_started.get_or_insert(now);let p=((now-start-sprint.delay)/sprint.ramp).clamp(0.,1.);let boost=sprint.extra_y+if sprint.forward_full{(ry*scale*(1.-vy.abs()/length)).max(0.)}else{0.};self.sprint_amount=boost*p*p*(3.-2.*p);}
        }
        let base_target=[(center[0]+rx*vx/length*scale).clamp(0.,1.),(center[1]+ry*vy/length*scale-self.sprint_amount).clamp(0.,1.)];
        if !self.touches.contains_key(&0){self.touch(Action::Down,0,center[0],center[1])?;}
        let base_target=self.joystick_motion.get_or_insert_with(||Transition::new(center,now)).move_to(base_target,now,self.profile.motion.joystick_ms/1000.);
        let amount=self.joystick_keys.iter().map(|key|Self::jitter_amount(&self.profile.bindings[key])).fold(DEFAULT_INPUT_JITTER,f64::max);
        let [jx,jy]=self.joystick_jitter.get_or_insert_with(||SmoothJitter::new(base_target[0],base_target[1],amount,random_jitter_hz(),now)).sample(now);
        let target=[(base_target[0]+jx).clamp(0.,1.),(base_target[1]+jy).clamp(0.,1.)];
        if !only_changed||self.touches.get(&0)!=Some(&target){self.touch(Action::Move,0,target[0],target[1])?;}Ok(())
    }
    pub fn reset_look(&mut self)->Result<()> {self.up(1,self.look_position)?;self.look_position=self.profile.mouse.origin;self.look_pending=[0.;2];self.look_ready_at=0.;Ok(())}


    pub fn update_radial(&mut self,now:f64)->bool{let selecting=self.radial.as_ref().is_some_and(|r|now>=r.ready_at);if selecting{if let Some(drag)=&mut self.radial{drag.selecting=true;}}selecting}
    pub fn radial_pointer(&self) -> Option<[f64; 2]> {
        let drag = self.radial.as_ref().filter(|drag| drag.selecting)?;
        self.touches.get(&drag.id).copied()
    }

    pub fn move_radial_by(&mut self, dx: f64, dy: f64, now:f64) -> Result<()> {
        ensure!(dx.is_finite() && dy.is_finite(), "轮盘触点位移必须是有限数字");
        let Some(drag)=self.radial.as_mut().filter(|drag|drag.selecting) else{return Ok(())};
        drag.position=[(drag.position[0]+dx).clamp(0.,1.),(drag.position[1]+dy).clamp(0.,1.)];
        let [jx,jy]=drag.motion.sample(now);
        let (id,x,y)=(drag.id,drag.position[0]+jx,drag.position[1]+jy);
        self.touch(Action::Move,id,x,y)
    }

    pub fn move_radial_by_mouse(&mut self, dx: f64, dy: f64, now:f64) -> Result<()> {
        ensure!(dx.is_finite() && dy.is_finite(), "鼠标位移必须是有限数字");
        let Some(drag)=self.radial.as_mut().filter(|drag|drag.selecting) else{return Ok(())};
        let (id,radius,mouse_distance)=(drag.id,drag.radius,drag.mouse_distance);
        let distance = mouse_distance.max(1.);
        let dx = dx * radius / (distance * self.aspect);
        let dy = dy * radius / distance;
        drag.position=[(drag.position[0]+dx).clamp(0.,1.),(drag.position[1]+dy).clamp(0.,1.)];
        let [jx,jy]=drag.motion.sample(now);
        let (x,y)=(drag.position[0]+jx,drag.position[1]+jy);
        self.touch(Action::Move,id,x,y)
    }

    pub fn cancel_radial(&mut self) -> Result<()> {
        if let Some(drag) = self.radial.take() {
            self.up(drag.id, drag.center)?;
        }
        Ok(())
    }

    pub fn mouse(&mut self,dx:f64,dy:f64,now:f64)->Result<()> {
        ensure!(dx.is_finite()&&dy.is_finite(),"鼠标位移必须为有限数字");
        let m=&self.profile.mouse;if !m.look{return Ok(())}
        self.look_pending[0]+=dx*m.sensitivity_x.unwrap_or(m.sensitivity)*if m.invert_x{-1.}else{1.};
        self.look_pending[1]+=dy*m.sensitivity_y.unwrap_or(m.sensitivity)*if m.invert_y{-1.}else{1.};self.look_last_input=now;self.drain_look(now)
    }
    fn drain_look(&mut self,now:f64)->Result<()> {
        if now<self.look_ready_at{return Ok(())}let [mut vx,mut vy]=self.look_pending;let m=&self.profile.mouse;let margin=m.edge_margin;let [left,top,right,bottom]=[m.bounds[0]+margin,m.bounds[1]+margin,m.bounds[2]-margin,m.bounds[3]-margin];let origin=m.origin;
        for _ in 0..32 {
            if vx.abs().max(vy.abs())<1e-14{vx=0.;vy=0.;break}
            if !self.touches.contains_key(&1){self.touch(Action::Down,1,origin[0],origin[1])?;}
            let [x,y]=self.look_position;let mut fraction=1_f64;
            if vx>0.{fraction=fraction.min((right-x)/vx);}else if vx<0.{fraction=fraction.min((left-x)/vx);}
            if vy>0.{fraction=fraction.min((bottom-y)/vy);}else if vy<0.{fraction=fraction.min((top-y)/vy);}
            fraction=fraction.clamp(0.,1.);self.touch(Action::Move,1,x+vx*fraction,y+vy*fraction)?;vx*=1.-fraction;vy*=1.-fraction;
            if fraction<1.{self.up(1,self.look_position)?;if self.profile.motion.look_lift_ms>0.{self.look_ready_at=now+self.profile.motion.look_lift_ms/1000.;break}}else{break}
        }self.look_pending=[vx,vy];Ok(())
    }
    fn moba_vector(&self,cursor:[f64;2])->([f64;2],f64){
        let hero=self.profile.moba.as_ref().map_or([0.5,0.52],|m|m.hero_center);
        let dx=(cursor[0]-hero[0])*self.aspect;let dy=cursor[1]-hero[1];let dist=dx.hypot(dy);
        if dist>1e-9{([dx/dist,dy/dist],dist)}else{([0.,0.],0.)}
    }
    pub fn moba_stop_move(&mut self)->Result<()>{
        self.moba_walk_deadline=None;self.moba_move_target=None;self.moba_right_held=false;
        if self.joystick_keys.iter().any(|k|self.pressed.contains(k)){return Ok(())}
        let center=self.profile.moba.as_ref().map_or([0.135,0.785],|m|m.joystick_center);
        self.up(0,center)?;self.joystick_motion=None;self.joystick_jitter=None;Ok(())
    }
    fn moba_update_move(&mut self,now:f64,only_changed:bool)->Result<()>{
        let Some(moba)=self.profile.moba.as_ref().filter(|m|m.enabled)else{return Ok(())};
        let Some(target)=self.moba_move_target else{return Ok(())};
        let center=moba.joystick_center;
        if !self.touches.contains_key(&0){self.touch(Action::Down,0,center[0],center[1])?;}
        self.joystick_motion=None;
        let amount=self.profile.bindings.get("MOUSE_RIGHT").map(Self::jitter_amount).unwrap_or(DEFAULT_INPUT_JITTER);
        let [jx,jy]=self.joystick_jitter.get_or_insert_with(||SmoothJitter::new(target[0],target[1],amount,random_jitter_hz(),now)).sample(now);
        let target=[(target[0]+jx).clamp(0.,1.),(target[1]+jy).clamp(0.,1.)];
        if !only_changed||self.touches.get(&0)!=Some(&target){self.touch(Action::Move,0,target[0],target[1])?;}
        Ok(())
    }
    pub fn moba_move_down(&mut self,cursor:[f64;2],now:f64)->Result<()>{
        ensure!(cursor[0].is_finite()&&cursor[1].is_finite(),"鼠标坐标必须为有限数字");
        let cursor=[cursor[0].clamp(0.,1.),cursor[1].clamp(0.,1.)];
        let Some(moba)=self.profile.moba.as_ref().filter(|m|m.enabled).cloned()else{return Ok(())};
        self.joystick_jitter=None;self.moba_right_held=true;self.moba_right_started=now;
        let ([ux,uy],dist)=self.moba_vector(cursor);
        if dist<=moba.deadzone{self.moba_walk_deadline=None;self.moba_move_target=None;self.up(0,moba.joystick_center)?;self.joystick_motion=None;self.joystick_jitter=None;return Ok(())}
        let target=[(moba.joystick_center[0]+ux*moba.joystick_radius[0]).clamp(0.,1.),(moba.joystick_center[1]+uy*moba.joystick_radius[1]).clamp(0.,1.)];
        self.moba_move_target=Some(target);
        self.moba_walk_deadline=(moba.move_sec_per_unit>0.).then_some(now+dist*moba.move_sec_per_unit);
        self.moba_update_move(now,false)
    }
    pub fn moba_move_up(&mut self,now:f64)->Result<()>{
        if !self.moba_right_held{return Ok(())}
        self.moba_right_held=false;
        let Some(moba)=self.profile.moba.as_ref().filter(|m|m.enabled)else{return Ok(())};
        if moba.move_sec_per_unit>0.&&now-self.moba_right_started<=0.25&&self.moba_walk_deadline.is_some_and(|d|d>now){return Ok(())}
        self.moba_stop_move()
    }
    pub fn moba_cursor_move(&mut self,cursor:[f64;2],now:f64)->Result<()>{
        ensure!(cursor[0].is_finite()&&cursor[1].is_finite(),"鼠标坐标必须为有限数字");
        let cursor=[cursor[0].clamp(0.,1.),cursor[1].clamp(0.,1.)];
        if self.moba_right_held{
            if let Some(moba)=self.profile.moba.as_ref().filter(|m|m.enabled).cloned(){
                let ([ux,uy],dist)=self.moba_vector(cursor);
                if dist<=moba.deadzone{self.moba_move_target=None;self.moba_walk_deadline=None;self.up(0,moba.joystick_center)?;self.joystick_motion=None;self.joystick_jitter=None;}
                else{
                    let target=[(moba.joystick_center[0]+ux*moba.joystick_radius[0]).clamp(0.,1.),(moba.joystick_center[1]+uy*moba.joystick_radius[1]).clamp(0.,1.)];
                    self.moba_move_target=Some(target);
                    self.moba_walk_deadline=(moba.move_sec_per_unit>0.).then_some(now+dist*moba.move_sec_per_unit);
                    self.moba_update_move(now,true)?;
                }
            }
        }
        Ok(())
    }
    pub fn tick(&mut self,now:f64)->Result<()> {
        ensure!(now.is_finite(),"tick 时间必须为有限数字");
        let mut index=0;
        while index<self.taps.len(){if now>=self.taps[index].deadline{self.up(self.taps[index].id,self.taps[index].origin)?;self.taps.remove(index);}else{index+=1;}}
        let tap_moves=self.taps.iter_mut().filter_map(|tap|{
            let [dx,dy]=tap.motion.as_mut()?.sample(now);
            if now-tap.last_emit<1./60.-1e-9{return None}
            tap.last_emit=now;
            Some((tap.id,[tap.origin[0]+dx,tap.origin[1]+dy]))
        }).collect::<Vec<_>>();
        for (id,[x,y]) in tap_moves{if self.touches.get(&id).is_none_or(|p|(p[0]-x).abs().max((p[1]-y).abs())>=1e-12){self.touch(Action::Move,id,x,y)?;}}
        self.update_radial(now);
        let radial_move=self.radial.as_mut().map(|drag|{let [dx,dy]=drag.motion.sample(now);(drag.id,[drag.position[0]+dx,drag.position[1]+dy])});
        if let Some((id,[x,y]))=radial_move{if self.touches.get(&id).is_none_or(|p|(p[0]-x).abs().max((p[1]-y).abs())>=1e-12){self.touch(Action::Move,id,x,y)?;}}
        if self.look_pending!=[0.;2]{self.drain_look(now)?;}
        if self.touches.contains_key(&1)&&self.look_pending==[0.;2]&&self.profile.motion.look_idle_ms>0.&&now-self.look_last_input>=self.profile.motion.look_idle_ms/1000.{self.reset_look()?;}
        if !self.joystick_keys.is_empty()&&(self.joystick_keys.iter().any(|k|self.pressed.contains(k))||(!self.profile.is_moba()&&self.touches.contains_key(&0))){self.update_joystick(now,true)?;}
        if self.profile.is_moba()&&!self.joystick_keys.iter().any(|k|self.pressed.contains(k)){
            if !self.moba_right_held&&self.moba_walk_deadline.is_some_and(|d|now>=d){self.moba_stop_move()?;}
            else if self.moba_move_target.is_some(){self.moba_update_move(now,true)?;}
        }
        let keys:Vec<_>=self.holds.keys().cloned().collect();for key in keys {
            let state=self.holds.get_mut(&key).unwrap();let Some(motion)=&mut state.motion else{continue};let [dx,dy]=motion.sample(now);if now-state.last_emit<1./60.-1e-9{continue}
            let position=[state.origin[0]+dx,state.origin[1]+dy];let id=state.id;
            if self.touches.get(&id).is_none_or(|p|(p[0]-position[0]).abs().max((p[1]-position[1]).abs())<1e-12){continue}
            self.touch(Action::Move,id,position[0],position[1])?;self.holds.get_mut(&key).unwrap().last_emit=now;
        }Ok(())
    }
    pub fn release_all(&mut self)->Result<()> {
        let mut error = self.cancel_radial().err();
        let touches:Vec<_>=self.touches.iter().map(|(id,p)|(*id,*p)).collect();
        for (id,[x,y]) in touches{if let Err(e)=self.touch(Action::Up,id,x,y){if error.is_none(){error=Some(e);}}}
        self.pressed.clear();self.physical.clear();self.order.clear();self.holds.clear();self.taps.clear();self.moba_right_held=false;self.moba_walk_deadline=None;self.moba_move_target=None;self.sprint_started=None;self.sprint_amount=0.;self.joystick_motion=None;self.joystick_jitter=None;self.look_ready_at=0.;self.look_pending=[0.;2];if !self.touches.contains_key(&1){self.look_position=self.profile.mouse.origin;}if let Some(e)=error{Err(e)}else{Ok(())}
    }
}
