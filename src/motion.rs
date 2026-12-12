use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone,Copy,Debug,Deserialize,Serialize,PartialEq)]
#[serde(default,deny_unknown_fields)]
pub struct TouchMotion {pub tap_ms:f64,pub joystick_ms:f64,pub look_lift_ms:f64,pub look_idle_ms:f64}
impl Default for TouchMotion {fn default()->Self {Self{tap_ms:32.,joystick_ms:45.,look_lift_ms:12.,look_idle_ms:140.}}}
impl TouchMotion {
    pub fn validate(self)->Result<Self>{
        for (name,value,max) in [("tap_ms",self.tap_ms,250.),("joystick_ms",self.joystick_ms,200.),("look_lift_ms",self.look_lift_ms,80.),("look_idle_ms",self.look_idle_ms,2000.)] {ensure!(value.is_finite() && (0. ..=max).contains(&value),"{name} 必须为 0..{max} 毫秒的有限数字");}
        Ok(self)
    }
    pub fn presets()->[(&'static str,Self);3] {[("响应优先",Self{tap_ms:0.,joystick_ms:0.,look_lift_ms:0.,look_idle_ms:0.}),("自然均衡",Self::default()),("柔和平滑",Self{tap_ms:48.,joystick_ms:80.,look_lift_ms:20.,look_idle_ms:180.})]}
}
#[derive(Clone,Debug)]
pub struct Transition {start:[f64;2],target:[f64;2],started:f64,duration:f64}
impl Transition {
    pub fn new(position:[f64;2],now:f64)->Self {Self{start:position,target:position,started:now,duration:0.}}
    pub fn sample(&self,now:f64)->[f64;2] {let t=if self.duration<=0. {1.}else{((now-self.started)/self.duration).clamp(0.,1.)};let w=t*t*(3.-2.*t);std::array::from_fn(|i|self.start[i]+(self.target[i]-self.start[i])*w)}
    pub fn move_to(&mut self,target:[f64;2],now:f64,duration:f64)->[f64;2] {if self.target!=target {self.start=self.sample(now);self.target=target;self.started=now;self.duration=duration;}self.sample(now)}
}
#[derive(Clone,Debug)]
pub struct SmoothJitter {radius:[f64;2],interval:f64,tau:f64,last:f64,filtered:[f64;2],offset:[f64;2],target:[f64;2],remaining:f64}
pub fn triangular(radius:f64)->f64 {let u=rand::random::<f64>(); if u<0.5 {radius*((2.*u).sqrt()-1.)}else{radius*(1.-(2.*(1.-u)).sqrt())}}
impl SmoothJitter {
    pub fn new(x:f64,y:f64,amount:f64,hz:f64,now:f64)->Self {let mut result=Self{radius:[amount.min(x).min(1.-x),amount.min(y).min(1.-y)],interval:1./hz,tau:0.03_f64.max(0.45/hz),last:now,filtered:[0.;2],offset:[0.;2],target:[0.;2],remaining:0.};result.retarget();result}
    fn retarget(&mut self) {self.target=self.radius.map(triangular);self.remaining=self.interval*(0.75+rand::random::<f64>()*0.5);}
    pub fn sample(&mut self,now:f64)->[f64;2] {if now<=self.last{return self.offset}let mut elapsed=(now-self.last).min(0.05);self.last=now;while elapsed>0. {let dt=elapsed.min(self.remaining);let a=dt/self.tau;let decay=(-a).exp();for i in 0..2 {let target=self.target[i];let filtered=self.filtered[i];self.filtered[i]=target+(filtered-target)*decay;self.offset[i]=target+((self.offset[i]-target)+(filtered-target)*a)*decay;}elapsed-=dt;self.remaining-=dt;if self.remaining<=1e-12{self.retarget();}}self.offset}
}
