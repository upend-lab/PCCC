use std::{env,fs,io::{BufRead,BufReader,Read},net::{TcpListener,TcpStream},path::{Path,PathBuf},process::{Child,Command,Output,Stdio},sync::{Arc,atomic::{AtomicBool,Ordering}},thread,time::{Duration,Instant}};
use std::os::windows::process::CommandExt;
use anyhow::{Result,Context,ensure,bail};
use crate::{transport::{ControlTransport,HealthHandle,handshake,parse_device_size,parse_max_refresh_hz},video::VideoSettings};
pub const VERSION:&str="3.3.3";
const REMOTE_SERVER:&str="/data/local/tmp/usbmapper-scrcpy-server.jar";
pub type Logger=Arc<dyn Fn(String)+Send+Sync>;
#[derive(Clone,Debug)]
pub struct Tools {pub adb:Option<PathBuf>,pub scrcpy:Option<PathBuf>,pub server:Option<PathBuf>}
fn executable(name:&str,override_name:&str,candidates:Vec<PathBuf>)->Option<PathBuf>{env::var_os(override_name).map(PathBuf::from).into_iter().chain(candidates).chain(env::split_paths(&env::var_os("PATH").unwrap_or_default()).map(|p|p.join(name))).find(|p|p.is_file())}
impl Tools {pub fn discover(app:&Path,data:&Path)->Self {let runtime=app.join("tools/scrcpy-win64-v3.3.3");let data_runtime=data.join("tools/scrcpy-win64-v3.3.3");let mut adb_candidates=vec![app.join("tools/platform-tools/adb.exe"),runtime.join("adb.exe"),app.join("tools/adb.exe"),data_runtime.join("adb.exe")];if let Some(local)=env::var_os("LOCALAPPDATA"){adb_candidates.push(PathBuf::from(local).join("Android/Sdk/platform-tools/adb.exe"));}let adb=executable("adb.exe","ADB_PATH",adb_candidates);let scrcpy=executable("scrcpy.exe","SCRCPY_PATH",vec![runtime.join("scrcpy.exe"),app.join("tools/scrcpy.exe"),data_runtime.join("scrcpy.exe")]);let server=env::var_os("SCRCPY_SERVER_PATH").map(PathBuf::from).into_iter().chain(scrcpy.as_ref().and_then(|p|p.parent()).map(|p|p.join("scrcpy-server"))).chain([runtime.join("scrcpy-server"),data_runtime.join("scrcpy-server")]).find(|p|p.is_file());Self{adb,scrcpy,server}}}
#[derive(Clone)]
pub struct Adb {pub executable:PathBuf,pub serial:Option<String>,pub data_dir:PathBuf,pub cancel:Arc<AtomicBool>}
pub fn hidden_command(program:impl AsRef<std::ffi::OsStr>)->Command {let mut command=Command::new(program);command.creation_flags(0x08000000);command}
impl Adb {
    pub fn command(&self,args:&[&str])->Command {let mut c=hidden_command(&self.executable);if let Some(serial)=&self.serial{c.args(["-s",serial]);}c.args(args);let temp=self.data_dir.join("adb-tmp");let _=fs::create_dir_all(&temp);for name in ["TMP","TEMP","TMPDIR"]{c.env(name,&temp);}c}
    pub fn run(&self,args:&[&str],timeout:Duration)->Result<Output>{run_command(self.command(args),timeout,&self.cancel)}
    pub fn checked(&self,args:&[&str],timeout:Duration)->Result<Output>{let output=self.run(args,timeout)?;ensure!(output.status.success(),"{}",detail(&output));Ok(output)}
    pub fn without_serial(&self)->Self{let mut result=self.clone();result.serial=None;result}
    pub fn cleanup(&self)->Self{let mut result=self.clone();result.cancel=Arc::new(AtomicBool::new(false));result}
    pub fn device_display_info(&self,video:Option<[u32;2]>)->Result<([u32;2],Option<u32>)>{let wm=self.checked(&["shell","wm","size"],Duration::from_secs(15))?;let display=self.run(&["shell","dumpsys","display"],Duration::from_secs(15))?;let mut display=String::from_utf8_lossy(&display.stdout).into_owned();let max_hz=parse_max_refresh_hz(&display);if !regex::Regex::new(r"\breal\s+\d+\s*x\s*\d+")?.is_match(&display){if let Ok(input)=self.run(&["shell","dumpsys","input"],Duration::from_secs(15)){display.push_str(&String::from_utf8_lossy(&input.stdout));}}Ok((parse_device_size(&String::from_utf8_lossy(&wm.stdout),&display,video)?,max_hz))}
    pub fn device_size(&self,video:Option<[u32;2]>)->Result<[u32;2]>{Ok(self.device_display_info(video)?.0)}
    pub fn screenshot(&self)->Result<Vec<u8>>{let output=self.checked(&["exec-out","screencap","-p"],Duration::from_secs(15))?;ensure!(output.stdout.starts_with(b"\x89PNG\r\n\x1a\n"),"截图未返回 PNG 数据");Ok(output.stdout)}
    pub fn device_wifi_ip(&self)->Result<String>{
        if let Ok(out)=self.run(&["shell","ip","-f","inet","addr","show","wlan0"],Duration::from_secs(8)){
            if let Some(ip)=parse_wifi_ipv4(&String::from_utf8_lossy(&out.stdout)){return Ok(ip)}
        }
        if let Ok(out)=self.run(&["shell","ip","route"],Duration::from_secs(8)){
            if let Some(ip)=parse_wifi_ipv4(&String::from_utf8_lossy(&out.stdout)){return Ok(ip)}
        }
        bail!("未检测到手机 Wi-Fi 局域网 IP，请先确保手机与电脑连在同一个 Wi-Fi 下")
    }
    pub fn enable_tcpip(&self,port:u16)->Result<String>{
        let ip=self.device_wifi_ip()?;
        let port_str=port.to_string();
        self.checked(&["tcpip",&port_str],Duration::from_secs(15)).context("开启手机无线 ADB 端口失败")?;
        let addr=format!("{ip}:{port}");
        let plain=self.without_serial();
        let mut last=String::new();
        for attempt in 0..4{
            thread::sleep(Duration::from_millis(if attempt==0{900}else{600}));
            let out=plain.run(&["connect",&addr],Duration::from_secs(10))?;
            let text=detail(&out);
            let lower=text.to_ascii_lowercase();
            if out.status.success()&&(lower.contains("connected to")||lower.contains("already connected")){return Ok(addr)}
            last=text;
        }
        bail!("无线连接 {addr} 失败：{last}")
    }
    pub fn wireless_pair(&self,addr:&str,code:&str)->Result<String>{
        let addr=addr.trim();let code=code.trim();
        ensure!(!addr.is_empty()&&addr.contains(':'),"请输入手机「无线调试配对」显示的 IP:端口（如 192.168.1.25:37123）");
        ensure!(!code.is_empty(),"请输入 6 位配对码");
        let out=self.without_serial().run(&["pair",addr,code],Duration::from_secs(20))?;
        let text=detail(&out);
        ensure!(out.status.success()&&text.to_ascii_lowercase().contains("successfully paired"),"无线配对失败：{text}");
        Ok(text)
    }
    pub fn wireless_connect(&self,raw_addr:&str)->Result<String>{
        let addr=normalize_wireless_addr(raw_addr)?;
        let out=self.without_serial().run(&["connect",&addr],Duration::from_secs(15))?;
        let text=detail(&out);
        let lower=text.to_ascii_lowercase();
        ensure!(out.status.success()&&(lower.contains("connected to")||lower.contains("already connected")),"无线连接 {addr} 失败：{text}");
        Ok(addr)
    }
}
pub fn is_wireless_serial(serial:&str)->bool{serial.contains(':')}
pub fn normalize_wireless_addr(raw:&str)->Result<String>{
    let trimmed=raw.trim();
    ensure!(!trimmed.is_empty(),"请输入手机 IP 地址或 IP:端口");
    if trimmed.contains(':'){Ok(trimmed.to_owned())}else{Ok(format!("{trimmed}:5555"))}
}
pub fn parse_wifi_ipv4(text:&str)->Option<String>{
    let re=regex::Regex::new(r"\b(?:inet\s+|src\s+)(\d{1,3}(?:\.\d{1,3}){3})\b").ok()?;
    for cap in re.captures_iter(text){
        let ip=&cap[1];
        if ip!="127.0.0.1"&&!ip.starts_with("169.254.")&&ip!="0.0.0.0"{return Some(ip.to_owned())}
    }
    None
}
pub fn run_command(mut command:Command,timeout:Duration,cancel:&AtomicBool)->Result<Output>{
    ensure!(!cancel.load(Ordering::Acquire),"操作已取消");command.stdout(Stdio::piped()).stderr(Stdio::piped());let mut child=command.spawn().context("启动外部工具失败")?;
    let stdout=child.stdout.take().unwrap();let stderr=child.stderr.take().unwrap();
    let reader=|pipe:Box<dyn Read+Send>|thread::spawn(move||{let mut bytes=vec![];pipe.take(64*1024*1024).read_to_end(&mut bytes).map(|_|bytes)});
    let out=reader(Box::new(stdout));let err=reader(Box::new(stderr));let deadline=Instant::now()+timeout;let mut failure=None;
    let status=loop{if cancel.load(Ordering::Acquire)||Instant::now()>=deadline{failure=Some(if cancel.load(Ordering::Acquire){"操作已取消"}else{"外部工具执行超时"});let _=child.kill();break child.wait()?}if let Some(status)=child.try_wait()?{break status}thread::sleep(Duration::from_millis(10));};
    let stdout=out.join().map_err(|_|anyhow::anyhow!("读取工具输出失败"))??;let stderr=err.join().map_err(|_|anyhow::anyhow!("读取工具错误输出失败"))??;if let Some(failure)=failure{bail!("{failure}")}Ok(Output{status,stdout,stderr})
}
pub fn detail(output:&Output)->String{let a=String::from_utf8_lossy(&output.stdout).trim().to_owned();let b=String::from_utf8_lossy(&output.stderr).trim().to_owned();[a,b].into_iter().filter(|s|!s.is_empty()).collect::<Vec<_>>().join(" / ")}
#[derive(Clone,Debug,serde::Serialize)]
pub struct Device {pub serial:String,pub state:String}
pub fn list_devices(adb:&Adb)->Result<Vec<Device>>{let output=adb.without_serial().checked(&["devices"],Duration::from_secs(15))?;let mut result=String::from_utf8_lossy(&output.stdout).lines().skip(1).filter_map(|line|{let mut f=line.split_whitespace();Some(Device{serial:f.next()?.into(),state:f.next()?.into()})}).collect::<Vec<_>>();result.sort_by(|a,b|a.serial.cmp(&b.serial));Ok(result)}
pub fn pick_device(adb:&Adb,preferred:Option<&str>,log:&Logger)->Result<String>{
    let devices=match list_devices(adb){Ok(devices)=>devices,Err(error)=>{log(format!("adb 列表失败：{error:#}；尝试重启 adb server"));let plain=adb.without_serial();let _=plain.run(&["kill-server"],Duration::from_secs(5));plain.checked(&["start-server"],Duration::from_secs(20))?;list_devices(adb)?}};
    for d in &devices{if d.state=="unauthorized"{log(format!("{} 未授权，请在手机屏幕上允许 USB 调试",d.serial));}else if d.state!="device"{log(format!("{} 状态 {}，可重新插拔数据线",d.serial,d.state));}}
    let online:Vec<_>=devices.iter().filter(|d|d.state=="device").collect();ensure!(!online.is_empty(),"没有在线 ADB 设备：请检查数据线、USB 调试授权、文件传输模式和厂商驱动");
    if let Some(preferred)=preferred.filter(|s|!s.is_empty()){ensure!(online.iter().any(|d|d.serial==preferred),"已选设备 {preferred} 未在线，请刷新后重新选择");return Ok(preferred.into())}ensure!(online.len()==1,"发现多台设备，请先在列表中选择");Ok(online[0].serial.clone())
}
pub fn free_port()->Result<u16>{Ok(TcpListener::bind(("127.0.0.1",0))?.local_addr()?.port())}
pub struct ControlSession {pub adb:Adb,server:Option<Child>,port:u16,forward:bool,pub health:Option<HealthHandle>}
impl ControlSession {
    pub fn connect(adb:Adb,server_path:&Path,log:&Logger)->Result<(Self,ControlTransport,[u32;2],Option<u32>)>{
        ensure!(server_path.is_file(),"scrcpy-server 不存在：{}",server_path.display());let (size,max_hz)=adb.device_display_info(None)?;let port=free_port()?;let scid=rand::random::<u32>()&0x7fffffff;let abstract_socket=format!("localabstract:scrcpy_{scid:08x}");
        let mut session=Self{adb,server:None,port,forward:false,health:None};
        session.adb.checked(&["push",&server_path.to_string_lossy(),REMOTE_SERVER],Duration::from_secs(30))?;
        session.adb.checked(&["forward","--no-rebind",&format!("tcp:{port}"),&abstract_socket],Duration::from_secs(15))?;session.forward=true;
        ensure!(!session.adb.cancel.load(Ordering::Acquire),"操作已取消");
        let mut command=session.adb.command(&["shell",&format!("CLASSPATH={REMOTE_SERVER}"),"app_process","/","com.genymobile.scrcpy.Server",VERSION,&format!("scid={scid:08x}"),"video=false","audio=false","control=true","clipboard_autosync=false","tunnel_forward=true","send_dummy_byte=true","send_device_meta=false","cleanup=false","power_on=false","stay_awake=true","log_level=warn"]);command.stdout(Stdio::null()).stderr(Stdio::null());session.server=Some(command.spawn()?);
        let deadline=Instant::now()+Duration::from_secs(8);let mut last_error=String::new();while Instant::now()<deadline{ensure!(!session.adb.cancel.load(Ordering::Acquire),"操作已取消");match TcpStream::connect_timeout(&std::net::SocketAddr::from(([127,0,0,1],port)),Duration::from_millis(500)).and_then(|mut stream|{handshake(&mut stream,Duration::from_millis(500)).map_err(std::io::Error::other)?;Ok(stream)}){Ok(stream)=>{let transport=ControlTransport::new(stream,size,Duration::from_millis(500))?;session.health=Some(transport.health_handle()?);log("scrcpy control 已连接（独立触控通道）".into());return Ok((session,transport,size,max_hz))},Err(e)=>last_error=e.to_string()}thread::sleep(Duration::from_millis(100));}bail!("scrcpy control 连接超时：{last_error}")
    }
    pub fn alive(&mut self)->bool{self.health.as_ref().is_some_and(HealthHandle::alive)&&self.server.as_mut().is_some_and(|p|p.try_wait().ok().flatten().is_none())}
}
impl Drop for ControlSession {fn drop(&mut self){if let Some(mut server)=self.server.take(){let _=server.kill();let _=server.wait();}if self.forward{let _=self.adb.cleanup().run(&["forward","--remove",&format!("tcp:{}",self.port)],Duration::from_secs(2));self.forward=false;}}}
pub struct MirrorProcess {pub child:Child,pub title:String,pub settings:VideoSettings,pub generation:u64}
impl MirrorProcess {
    pub fn start(adb:&Adb,scrcpy:&Path,settings:VideoSettings,generation:u64,lines:crossbeam_channel::Sender<(u64,String)>)->Result<Self>{settings.validate()?;ensure!(!adb.cancel.load(Ordering::Acquire),"操作已取消");let serial=adb.serial.as_deref().context("尚未选择设备")?;let title=format!("PCC Preview [{serial}:{:08x}]",rand::random::<u32>());let mut command=hidden_command(scrcpy);command.args(["-s",serial,"--window-title",&title,"--no-control"]);if let Ok(port)=free_port(){command.arg(format!("--port={port}:{}",port.saturating_add(15)));}command.args(settings.cli_args()).current_dir(scrcpy.parent().unwrap_or(Path::new("."))).env("ADB",&adb.executable);let temp=adb.data_dir.join("adb-tmp");command.env("TMP",&temp).env("TEMP",&temp).env("TMPDIR",&temp).stdout(Stdio::piped()).stderr(Stdio::piped());let mut child=command.spawn()?;
        let spawn_reader=|pipe:Box<dyn Read+Send>,lines:crossbeam_channel::Sender<(u64,String)>|thread::spawn(move||{for line in BufReader::new(pipe).lines().map_while(std::result::Result::ok){if lines.send((generation,line)).is_err(){break}}});spawn_reader(Box::new(child.stdout.take().unwrap()),lines.clone());spawn_reader(Box::new(child.stderr.take().unwrap()),lines);Ok(Self{child,title,settings,generation})}
    pub fn alive(&mut self)->bool{self.child.try_wait().ok().flatten().is_none()}
}
impl Drop for MirrorProcess {fn drop(&mut self){let _=self.child.kill();let _=self.child.wait();}}
