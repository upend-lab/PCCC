use anyhow::{Result,ensure};
use serde::{Deserialize,Serialize};

#[derive(Clone,Debug,Deserialize,Serialize,PartialEq)]
#[serde(default)]
pub struct VideoSettings {pub max_size:u32,pub max_fps:u32,pub bitrate_mbps:u32,pub low_latency:bool,pub forward_audio:bool,pub turn_screen_off:bool,pub fullscreen:bool}
impl Default for VideoSettings {fn default()->Self{Self{max_size:0,max_fps:60,bitrate_mbps:32,low_latency:true,forward_audio:true,turn_screen_off:true,fullscreen:false}}}
impl VideoSettings {
    pub fn validate(&self)->Result<()> {ensure!(self.max_size==0 || (320..=8192).contains(&self.max_size),"max_size 必须为 0 或 320..8192");ensure!(self.max_fps<=240,"max_fps 必须为 0..240");ensure!((1..=200).contains(&self.bitrate_mbps),"bitrate_mbps 必须为 1..200");Ok(())}
    pub fn cli_args(&self)->Vec<String>{let mut args=vec!["--video-codec=h264".into(),format!("--video-bit-rate={}M",self.bitrate_mbps),"--video-buffer=0".into(),"--print-fps".into(),"--verbosity=debug".into()];if self.max_size>0{args.push(format!("--max-size={}",self.max_size));}if self.max_fps>0{args.push(format!("--max-fps={}",self.max_fps));}if self.low_latency{args.push("--video-codec-options=max-bframes=0,latency=0,priority=0".into());}if self.forward_audio{args.push("--audio-source=output".into());args.push("--audio-buffer=30".into());}else{args.push("--no-audio".into());}args}
    pub fn summary(&self)->String {let mut s=format!("{} / {} / {}Mbps",if self.max_size==0 {"原生".into()}else{format!("长边{}px",self.max_size)},if self.max_fps==0 {"不限帧".into()}else{format!("{}FPS上限",self.max_fps)},self.bitrate_mbps);if self.fullscreen{s.push_str(" / 全屏");}if self.forward_audio{s.push_str(" / 电脑音频");}if self.turn_screen_off{s.push_str(" / 息屏");}s}
    pub fn presets()->[(&'static str,[u32;3]);6]{[("原生清晰 · 60帧",[0,60,32]),("极速响应 · 降分辨率",[1280,60,12]),("流畅优先",[1280,60,8]),("清晰均衡",[1920,60,16]),("高刷优先",[1920,120,20]),("原生画质",[0,120,32])]}
}
#[derive(Default,Clone,Debug)]
pub struct MirrorMetrics {pub rendered_fps:Option<f64>,pub skipped_frames:Option<u32>,pub texture:Option<[u32;2]>,pub renderer:String,pub encoder:String,pub sampled_at:f64}
impl MirrorMetrics {
    pub fn update(&mut self,line:&str){
        static FPS:std::sync::OnceLock<regex::Regex>=std::sync::OnceLock::new();
        static SIZE:std::sync::OnceLock<regex::Regex>=std::sync::OnceLock::new();
        let fps=FPS.get_or_init(||regex::Regex::new(r"\b(\d+(?:\.\d+)?) fps(?:\s*\(\+(\d+) frames skipped\))?").unwrap());
        if let Some(c)=fps.captures(line){self.rendered_fps=c[1].parse().ok();self.skipped_frames=c.get(2).and_then(|n|n.as_str().parse().ok()).or(Some(0));self.sampled_at=crate::monotonic();}
        let size=SIZE.get_or_init(||regex::Regex::new(r"Texture:\s*(\d+)x(\d+)").unwrap());
        if let Some(c)=size.captures(line){if let(Ok(w),Ok(h))=(c[1].parse(),c[2].parse()){self.texture=Some([w,h]);}}
        if let Some((_,value))=line.split_once("Renderer:"){self.renderer=value.trim().split_whitespace().next().unwrap_or_default().into();}
        if let Some((_,value))=line.split_once("Using video encoder:"){self.encoder=value.trim().trim_matches('\'').into();}
    }
    pub fn summary(&self)->String{let mut text=match self.rendered_fps {None=>"投屏帧率待采样".into(),Some(_)if crate::monotonic()-self.sampled_at>3.=>"投屏帧率暂无新样本".into(),Some(fps)=>format!("实测 {fps} FPS · 跳过 {} 帧/采样",self.skipped_frames.unwrap_or(0))};if let Some([w,h])=self.texture{text=format!("{w}×{h} · {text}");}if !self.renderer.is_empty(){text.push_str(&format!(" · {}",self.renderer));}text}
}
