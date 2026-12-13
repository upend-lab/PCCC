use std::{collections::BTreeMap,io::{Read,Write},net::{Shutdown,TcpStream},sync::{Arc,atomic::{AtomicBool,Ordering}},thread,time::{Duration,Instant}};
use anyhow::{Result,ensure,bail};
use crate::{coordinate::CoordinateMapper,event::{Action,Event}};

#[derive(Clone,Debug,Default)]
pub struct WireState {pub device_size:Option<[u32;2]>,pub video_size:Option<[u32;2]>,pub active:Vec<u64>,pub positions:BTreeMap<u64,[f64;2]>}
impl WireState {
    pub fn set_geometry(&mut self,device:[u32;2],video:[u32;2])->Result<()> {ensure!(device.iter().chain(&video).all(|n|(1..=65535).contains(n)),"显示尺寸须为 1..65535");ensure!(self.active.is_empty()||(self.device_size==Some(device)&&self.video_size==Some(video)),"改变坐标前须释放触点");self.device_size=Some(device);self.video_size=Some(video);Ok(())}
    pub fn encode(&self,events:&[Event])->Result<(Vec<u8>,Self)> {
        let mut next=self.clone();let mut bytes=Vec::with_capacity(events.len()*32);
        for event in events {match *event {
            Event::Key{keycode,down}=>{bytes.extend_from_slice(&[0,if down{0}else{1}]);bytes.extend_from_slice(&keycode.to_be_bytes());bytes.extend_from_slice(&[0;8]);}
            Event::DisplayPower{on}=>{bytes.extend_from_slice(&[10,if on{1}else{0}]);}
            Event::Touch{action,pointer_id,x,y}=>{
                ensure!(pointer_id!=u64::MAX,"pointer_id 不得使用保留值");let size=next.device_size.ok_or_else(||anyhow::anyhow!("设备坐标尚未就绪"))?;let known=next.active.contains(&pointer_id);
                if (action==Action::Down&&known)||(action==Action::Up&&!known){continue}
                let starting=!known&&action!=Action::Up;ensure!(!starting||next.active.len()<10,"同时活动触点超过 10 个");
                let [x,y]=if action==Action::Up{next.positions[&pointer_id]}else{[x,y]};ensure!(x.is_finite()&&y.is_finite(),"触控坐标必须为有限数字");
                let [px,py]=CoordinateMapper::new(size,next.video_size.unwrap_or(size))?.device_pixels(x,y)?;
                bytes.extend_from_slice(&[2,if action==Action::Up{1}else if starting{0}else{2}]);bytes.extend_from_slice(&pointer_id.to_be_bytes());bytes.extend_from_slice(&(px as i32).to_be_bytes());bytes.extend_from_slice(&(py as i32).to_be_bytes());bytes.extend_from_slice(&(size[0] as u16).to_be_bytes());bytes.extend_from_slice(&(size[1] as u16).to_be_bytes());bytes.extend_from_slice(&(if action==Action::Up{0u16}else{u16::MAX}).to_be_bytes());bytes.extend_from_slice(&[0;8]);
                if action==Action::Up{next.active.retain(|id|*id!=pointer_id);next.positions.remove(&pointer_id);}else{if starting{next.active.push(pointer_id);}next.positions.insert(pointer_id,[x,y]);}
            }
        }}Ok((bytes,next))
    }
    pub fn releases(&self)->Vec<Event>{self.active.iter().map(|id|{let [x,y]=self.positions[id];Event::Touch{action:Action::Up,pointer_id:*id,x,y}}).collect()}
}

pub type Abort=Arc<dyn Fn()+Send+Sync>;
pub trait Transport:Send {
    fn send_batch(&mut self,events:&[Event])->Result<()>;
    fn release_all(&mut self)->Result<()>;
    fn geometry(&mut self,device:[u32;2],video:[u32;2])->Result<()>;
    fn abort_handle(&self)->Abort;
}
pub struct ControlTransport {stream:TcpStream,pub state:WireState,valid:Arc<AtomicBool>,timeout:Duration}
impl ControlTransport {
    pub fn new(stream:TcpStream,size:[u32;2],timeout:Duration)->Result<Self>{ensure!(!timeout.is_zero(),"发送时限必须大于零");stream.set_nodelay(true)?;stream.set_nonblocking(true)?;let mut state=WireState::default();state.set_geometry(size,size)?;Ok(Self{stream,state,valid:Arc::new(AtomicBool::new(true)),timeout})}
    pub fn abort(&self){self.valid.store(false,Ordering::Release);let _=self.stream.shutdown(Shutdown::Both);}
    fn send(&mut self,bytes:&[u8])->Result<()> {
        ensure!(self.valid.load(Ordering::Acquire),"控制会话已失效");let deadline=Instant::now()+self.timeout;let mut offset=0;
        while offset<bytes.len(){if !self.valid.load(Ordering::Acquire){bail!("控制连接已中断")}if Instant::now()>=deadline{self.abort();bail!("控制发送超时")}
            match self.stream.write(&bytes[offset..]){Ok(0)=>{self.abort();bail!("控制连接已关闭")},Ok(n)=>offset+=n,Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>thread::sleep(Duration::from_millis(1)),Err(e)if e.kind()==std::io::ErrorKind::Interrupted=>continue,Err(e)=>{self.abort();return Err(e.into())}}
        }ensure!(self.valid.load(Ordering::Acquire),"发送期间控制会话已中断");Ok(())
    }
    pub fn health_handle(&self)->Result<HealthHandle>{Ok(HealthHandle{stream:self.stream.try_clone()?,valid:self.valid.clone()})}
}
pub struct HealthHandle {stream:TcpStream,valid:Arc<AtomicBool>}
impl HealthHandle {pub fn alive(&self)->bool{if !self.valid.load(Ordering::Acquire){return false}let mut byte=[0u8;1];match self.stream.peek(&mut byte){Ok(0)=>false,Ok(_)=>true,Err(e)=>matches!(e.kind(),std::io::ErrorKind::WouldBlock|std::io::ErrorKind::TimedOut|std::io::ErrorKind::Interrupted)}}}
impl Transport for ControlTransport {
    fn send_batch(&mut self,events:&[Event])->Result<()>{ensure!(self.valid.load(Ordering::Acquire),"控制连接已失效");let (bytes,next)=self.state.encode(events)?;if !bytes.is_empty(){self.send(&bytes)?;}self.state=next;Ok(())}
    fn release_all(&mut self)->Result<()>{self.send_batch(&self.state.releases())}
    fn geometry(&mut self,device:[u32;2],video:[u32;2])->Result<()>{self.state.set_geometry(device,video)}
    fn abort_handle(&self)->Abort{let stream=self.stream.try_clone().expect("cloning an open control socket");let valid=self.valid.clone();Arc::new(move||{valid.store(false,Ordering::Release);let _=stream.shutdown(Shutdown::Both);})}
}
impl Drop for ControlTransport {fn drop(&mut self){self.abort();}}
pub fn handshake(stream:&mut TcpStream,timeout:Duration)->Result<()> {stream.set_read_timeout(Some(timeout))?;let mut byte=[1];stream.read_exact(&mut byte)?;ensure!(byte==[0],"scrcpy 握手字节异常");stream.set_read_timeout(None)?;Ok(())}

pub fn parse_device_size(wm:&str,display:&str,video:Option<[u32;2]>)->Result<[u32;2]>{
    let physical=regex::Regex::new(r"Physical size:\s*(\d+)x(\d+)")?;let overridden=regex::Regex::new(r"Override size:\s*(\d+)x(\d+)")?;let real=regex::Regex::new(r"\breal\s+(\d+)\s*x\s*(\d+)")?;
    let current=display.lines().filter(|line|line.contains("DisplayInfo")&&line.contains("displayId 0")).filter_map(|line|real.captures(line)).last().or_else(||real.captures_iter(display).last());
    let base=overridden.captures_iter(wm).last().or_else(||physical.captures_iter(wm).last());
    let base=base.as_ref().or(current.as_ref()).ok_or_else(||anyhow::anyhow!("adb 输出缺少设备尺寸"))?;
    let mut size=[base[1].parse::<u32>()?,base[2].parse::<u32>()?];ensure!(size.iter().all(|n|(1..=65535).contains(n)),"设备尺寸无效");
    let landscape=video.filter(|v|v[0]!=v[1]).map(|v|v[0]>v[1]).or_else(||current.as_ref().map(|c|c[1].parse::<u32>().unwrap_or(0)>c[2].parse::<u32>().unwrap_or(0)));
    if let Some(landscape)=landscape{if size[0]!=size[1]&&(size[0]>size[1])!=landscape{size.swap(0,1);}}else{let rotation=regex::Regex::new(r"(?:SurfaceOrientation|mCurrentOrientation|rotation)\s*[:= ]\s*([0-3])\b")?.captures_iter(display).last().and_then(|c|c[1].parse::<u8>().ok());if rotation.is_some_and(|r|r%2==1){size.swap(0,1);}}
    Ok(size)
}
pub fn parse_max_refresh_hz(display:&str)->Option<u32>{
    let re=regex::Regex::new(r"(?i)\b(?:fps|vsyncRate|refreshRate)\s*[=:]\s*(\d+(?:\.\d+)?)").ok()?;
    let mut best:Option<u32>=None;
    for cap in re.captures_iter(display){
        if let Ok(v)=cap[1].parse::<f64>(){
            if (30.0..=240.0).contains(&v){
                let hz=v.round() as u32;
                best=Some(best.map_or(hz,|prev|prev.max(hz)));
            }
        }
    }
    best
}
