use std::{collections::{BTreeMap,BTreeSet},sync::Arc};
use anyhow::{Result,ensure};
use crate::{event::{Action,Event},motion::{SmoothJitter,Transition,triangular},profile::{Profile,Binding,normalize_key}};
pub type Emitter=Arc<dyn Fn(Event)->Result<()>+Send+Sync>;
struct Hold {id:u64,origin:[f64;2],motion:Option<SmoothJitter>,last_emit:f64}
struct Tap {token:String,id:u64,deadline:f64}
struct AimingSkill {id:u64,binding:Binding}
struct PendingSkill {token:Option<String>,id:u64,deadline:f64,pos:[f64;2]}
pub struct MappingEngine {
    pub profile:Profile,pub touches:BTreeMap<u64,[f64;2]>,pub pressed:BTreeSet<String>,
    emit:Emitter,physical:BTreeMap<String,String>,order:BTreeMap<String,u64>,next_order:u64,next_id:u64,
    holds:BTreeMap<String,Hold>,taps:Vec<Tap>,joystick_keys:Vec<String>,joystick_motion:Option<Transition>,
    sprint_started:Option<f64>,sprint_amount:f64,pub look_position:[f64;2],look_pending:[f64;2],look_ready_at:f64,look_last_input:f64,
    aspect:f64,moba_cursor:Option<[f64;2]>,moba_right_held:bool,moba_right_started:f64,moba_walk_deadline:Option<f64>,moba_move_target:Option<[f64;2]>,
    aiming_skills:BTreeMap<String,AimingSkill>,pending_skills:Vec<PendingSkill>,
}
impl MappingEngine {
    pub fn new(profile:Profile,emit:Emitter)->Self {let joystick_keys=profile.bindings.iter().filter(|(_,b)|b.kind=="joystick").map(|(k,_)|k.clone()).collect();let origin=profile.mouse.origin;Self{profile,emit,touches:BTreeMap::new(),pressed:BTreeSet::new(),physical:BTreeMap::new(),order:BTreeMap::new(),next_order:0,next_id:2,holds:BTreeMap::new(),taps:vec![],joystick_keys,joystick_motion:None,sprint_started:None,sprint_amount:0.,look_position:origin,look_pending:[0.;2],look_ready_at:0.,look_last_input:0.,aspect:16./9.,moba_cursor:None,moba_right_held:false,moba_right_started:0.,moba_walk_deadline:None,moba_move_target:None,aiming_skills:BTreeMap::new(),pending_skills:vec![]}}
    pub fn set_aspect(&mut self,aspect:f64){if aspect.is_finite()&&aspect>0.05&&aspect<20.{self.aspect=aspect;}}
    pub fn has_aiming_skill(&self)->bool{!self.aiming_skills.is_empty()}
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
    fn jittered(binding:&Binding)->[f64;2]{binding.position().map(|v|v+triangular(binding.jitter.min(v).min(1.-v)))}
    pub fn key(&mut self,name:&str,down:bool,now:f64)->Result<()> {
        let Ok(physical)=normalize_key(name)else{return Ok(())};let Some(name)=self.profile.resolve_key(&physical)else{return Ok(())};
        if down {if self.physical.contains_key(&physical){return Ok(())}self.physical.insert(physical,name.clone());if !self.pressed.insert(name.clone()){return Ok(())}self.next_order+=1;self.order.insert(name.clone(),self.next_order);}else{if self.physical.remove(&physical).is_none(){return Ok(())}if self.physical.values().any(|n|n==&name){return Ok(())}self.pressed.remove(&name);self.order.remove(&name);}
        if [&self.profile.options.radius_modifier,&self.profile.options.walk_modifier].iter().any(|m|m.as_ref().is_some_and(|m|m.key==name)){return self.update_joystick(now,false)}
        if self.profile.moba.as_ref().filter(|m|m.enabled&&!m.stop_key.is_empty()).is_some_and(|m|m.stop_key==name){if down{self.moba_stop_move()?;}return Ok(())}
        let binding=self.profile.bindings[&name].clone();
        match binding.kind.as_str(){
            "tap" if down=>{let [x,y]=Self::jittered(&binding);self.tap(x,y,&name,binding.tap_ms,now)?;}
            "hold"=>if down{let id=self.allocate()?;let [x,y]=Self::jittered(&binding);self.touch(Action::Down,id,x,y)?;self.holds.insert(name,Hold{id,origin:[x,y],motion:(binding.jitter>0.).then(||SmoothJitter::new(x,y,binding.jitter,binding.jitter_hz,now)),last_emit:now});}else if let Some(state)=self.holds.remove(&name){self.up(state.id,binding.position())?;},
            "joystick"=>{if self.profile.options.auto_sprint.as_ref().is_some_and(|s|s.key==name){self.sprint_started=down.then_some(now);self.sprint_amount=0.;}self.update_joystick(now,false)?;}
            "skill"=>if down{
                if binding.quick_cast{
                    if let Some(index)=self.pending_skills.iter().position(|p|p.token.as_deref()==Some(name.as_str())){let prev=self.pending_skills.remove(index);self.up(prev.id,prev.pos)?;}
                    let id=self.allocate()?;let start=binding.position();let target=self.moba_skill_target(&binding);
                    self.touch(Action::Down,id,start[0],start[1])?;
                    if (target[0]-start[0]).abs().max((target[1]-start[1]).abs())>1e-6{self.touch(Action::Move,id,target[0],target[1])?;}
                    if binding.drag_ms>0.{self.pending_skills.push(PendingSkill{token:Some(name),id,deadline:now+binding.drag_ms/1000.,pos:target});}else{self.touch(Action::Up,id,target[0],target[1])?;}
                }else{
                    if let Some(prev)=self.aiming_skills.remove(&name){self.up(prev.id,prev.binding.position())?;}
                    let id=self.allocate()?;let start=binding.position();let target=self.moba_skill_target(&binding);
                    self.touch(Action::Down,id,start[0],start[1])?;
                    if (target[0]-start[0]).abs().max((target[1]-start[1]).abs())>1e-6{self.touch(Action::Move,id,target[0],target[1])?;}
                    self.aiming_skills.insert(name,AimingSkill{id,binding});
                }
            }else if let Some(skill)=self.aiming_skills.remove(&name){self.up(skill.id,skill.binding.position())?;},
            _=>{}
        }Ok(())
    }
    pub fn tap(&mut self,x:f64,y:f64,token:&str,duration:Option<f64>,now:f64)->Result<()> {
        let duration=duration.unwrap_or(self.profile.motion.tap_ms);ensure!(duration.is_finite()&&(0. ..=250.).contains(&duration),"tap_ms 必须为 0..250");
        if let Some(index)=self.taps.iter().position(|t|t.token==token){self.up(self.taps[index].id,[x,y])?;self.taps.remove(index);}
        let id=self.allocate()?;self.touch(Action::Down,id,x,y)?;
        if duration>0.{self.taps.push(Tap{token:token.into(),id,deadline:now+duration/1000.});}else{self.touch(Action::Up,id,x,y)?;}Ok(())
    }
    fn update_joystick(&mut self,now:f64,only_changed:bool)->Result<()> {
        let Some(first)=self.joystick_keys.first()else{return Ok(())};let center=self.profile.bindings[first].position();
        let active:Vec<_>=self.joystick_keys.iter().filter(|k|self.pressed.contains(*k)).cloned().collect();
        if active.is_empty(){self.sprint_started=None;self.sprint_amount=0.;self.up(0,center)?;self.joystick_motion=None;return Ok(())}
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
        let target=[(center[0]+rx*vx/length*scale).clamp(0.,1.),(center[1]+ry*vy/length*scale-self.sprint_amount).clamp(0.,1.)];
        if !self.touches.contains_key(&0){self.touch(Action::Down,0,center[0],center[1])?;}
        let target=self.joystick_motion.get_or_insert_with(||Transition::new(center,now)).move_to(target,now,self.profile.motion.joystick_ms/1000.);
        if !only_changed||self.touches.get(&0)!=Some(&target){self.touch(Action::Move,0,target[0],target[1])?;}Ok(())
    }
    pub fn reset_look(&mut self)->Result<()> {self.up(1,self.look_position)?;self.look_position=self.profile.mouse.origin;self.look_pending=[0.;2];self.look_ready_at=0.;Ok(())}
    pub fn mouse(&mut self,dx:f64,dy:f64,now:f64)->Result<()> {
        ensure!(dx.is_finite()&&dy.is_finite(),"鼠标位移必须为有限数字");let m=&self.profile.mouse;if !m.look{return Ok(())}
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
    fn moba_skill_target(&self,binding:&Binding)->[f64;2]{
        let Some(cursor)=self.moba_cursor else{return binding.position()};
        let ([ux,uy],dist)=self.moba_vector(cursor);if dist<=1e-9{return binding.position()}
        let ratio=if binding.skill_range<=0.{1.}else{(dist/binding.skill_range).clamp(0.,1.)};
        if ratio<=1e-9{return binding.position()}
        let rx=binding.skill_radius/self.aspect;let ry=binding.skill_radius;
        let (ox,oy)=(ux*ratio*rx,uy*ratio*ry);
        let mut scale=1_f64;
        if ox>0.&&binding.x+ox>1.{scale=scale.min((1.-binding.x)/ox);}else if ox<0.&&binding.x+ox<0.{scale=scale.min(-binding.x/ox);}
        if oy>0.&&binding.y+oy>1.{scale=scale.min((1.-binding.y)/oy);}else if oy<0.&&binding.y+oy<0.{scale=scale.min(-binding.y/oy);}
        scale=scale.clamp(0.,1.);
        [(binding.x+ox*scale).clamp(0.,1.),(binding.y+oy*scale).clamp(0.,1.)]
    }
    pub fn cancel_aiming_skills(&mut self,now:f64)->Result<()>{
        let cancel=self.profile.moba.as_ref().map_or([0.895,0.165],|m|m.cancel_point);
        let skills:Vec<_>=std::mem::take(&mut self.aiming_skills).into_values().collect();
        for skill in skills{
            self.touch(Action::Move,skill.id,cancel[0],cancel[1])?;
            self.pending_skills.push(PendingSkill{token:None,id:skill.id,deadline:now+0.035,pos:cancel});
        }
        Ok(())
    }
    pub fn moba_stop_move(&mut self)->Result<()>{
        self.moba_walk_deadline=None;self.moba_move_target=None;self.moba_right_held=false;
        if self.joystick_keys.iter().any(|k|self.pressed.contains(k)){return Ok(())}
        let center=self.profile.moba.as_ref().map_or([0.135,0.785],|m|m.joystick_center);
        self.up(0,center)?;self.joystick_motion=None;Ok(())
    }
    fn moba_update_move(&mut self,now:f64,only_changed:bool)->Result<()>{
        let Some(moba)=self.profile.moba.as_ref().filter(|m|m.enabled)else{return Ok(())};
        let Some(target)=self.moba_move_target else{return Ok(())};
        let center=moba.joystick_center;
        if !self.touches.contains_key(&0){self.touch(Action::Down,0,center[0],center[1])?;}
        let point=self.joystick_motion.get_or_insert_with(||Transition::new(center,now)).move_to(target,now,self.profile.motion.joystick_ms/1000.);
        if !only_changed||self.touches.get(&0)!=Some(&point){self.touch(Action::Move,0,point[0],point[1])?;}
        Ok(())
    }
    pub fn moba_move_down(&mut self,cursor:[f64;2],now:f64)->Result<()>{
        ensure!(cursor[0].is_finite()&&cursor[1].is_finite(),"鼠标坐标必须为有限数字");
        let cursor=[cursor[0].clamp(0.,1.),cursor[1].clamp(0.,1.)];self.moba_cursor=Some(cursor);
        let Some(moba)=self.profile.moba.as_ref().filter(|m|m.enabled).cloned()else{return Ok(())};
        if moba.right_click_cancel_skill&&!self.aiming_skills.is_empty(){self.cancel_aiming_skills(now)?;}
        self.moba_right_held=true;self.moba_right_started=now;
        let ([ux,uy],dist)=self.moba_vector(cursor);
        if dist<=moba.deadzone{self.moba_walk_deadline=None;self.moba_move_target=None;self.up(0,moba.joystick_center)?;self.joystick_motion=None;return Ok(())}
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
        let cursor=[cursor[0].clamp(0.,1.),cursor[1].clamp(0.,1.)];self.moba_cursor=Some(cursor);
        if !self.aiming_skills.is_empty(){
            let active:Vec<_>=self.aiming_skills.values().map(|s|(s.id,s.binding.clone())).collect();
            for (id,binding) in active{
                let target=self.moba_skill_target(&binding);
                if self.touches.get(&id).is_none_or(|p|(p[0]-target[0]).abs().max((p[1]-target[1]).abs())>1e-6){
                    self.touch(Action::Move,id,target[0],target[1])?;
                }
            }
        }
        if self.moba_right_held{
            if let Some(moba)=self.profile.moba.as_ref().filter(|m|m.enabled).cloned(){
                let ([ux,uy],dist)=self.moba_vector(cursor);
                if dist<=moba.deadzone{self.moba_move_target=None;self.moba_walk_deadline=None;self.up(0,moba.joystick_center)?;self.joystick_motion=None;}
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
        ensure!(now.is_finite(),"tick 时间必须为有限数字");let mut index=0;while index<self.taps.len(){if now>=self.taps[index].deadline{self.up(self.taps[index].id,[0.;2])?;self.taps.remove(index);}else{index+=1;}}
        let mut p_idx=0;while p_idx<self.pending_skills.len(){if now>=self.pending_skills[p_idx].deadline{let done=self.pending_skills.remove(p_idx);self.up(done.id,done.pos)?;}else{p_idx+=1;}}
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
        let touches:Vec<_>=self.touches.iter().map(|(id,p)|(*id,*p)).collect();let mut error=None;
        for (id,[x,y]) in touches{if let Err(e)=self.touch(Action::Up,id,x,y){if error.is_none(){error=Some(e);}}}
        self.pressed.clear();self.physical.clear();self.order.clear();self.holds.clear();self.taps.clear();self.aiming_skills.clear();self.pending_skills.clear();self.moba_right_held=false;self.moba_walk_deadline=None;self.moba_move_target=None;self.sprint_started=None;self.sprint_amount=0.;self.joystick_motion=None;self.look_ready_at=0.;self.look_pending=[0.;2];if !self.touches.contains_key(&1){self.look_position=self.profile.mouse.origin;}if let Some(e)=error{Err(e)}else{Ok(())}
    }
}
