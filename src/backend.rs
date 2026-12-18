use std::{fs,io::Write,path::{Path,PathBuf},sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},thread,time::{Duration,Instant}};
use anyhow::{Result,Context,ensure};
use crossbeam_channel::{Sender,Receiver};
use serde_json::json;
use crate::{coordinate::CoordinateMapper,device::{Adb,Tools,Logger,ControlSession,MirrorProcess,is_wireless_serial,list_devices,pick_device},event::Event,input::InputState,monotonic,overlay::KeyOverlay,profile::Profile,scheduler::Scheduler,storage::{ProfileSession,ProfileSessions,SettingsStore,profile_setting_value,save_profile},tray::{SystemTray,TrayAction},usb,video::{VideoSettings,MirrorMetrics},win_input::HookManager};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum EditKind {Editor,Sensitivity,Motion,Alignment}
#[derive(Clone,Copy,Debug)]
pub struct StartupOptions {pub overlay:bool,pub click_markers:bool,pub overlay_opacity:f32,pub close_to_tray:bool}
impl Default for StartupOptions {fn default()->Self{Self{overlay:true,click_markers:true,overlay_opacity:0.80,close_to_tray:true}}}
pub enum Command {Refresh,Connect(Option<String>),SwitchToWireless,WirelessPair{addr:String,code:String},WirelessConnect(String),Mirror(VideoSettings),StopMirror,Video(VideoSettings,bool),Disconnect,OpenProfile(PathBuf),CreateProfile{path:PathBuf,profile:Profile},DeleteProfile{target:PathBuf,fallback:PathBuf},Edit(EditKind),Save(ProfileSession,Profile),TestTap,Shutdown}
pub enum Reply {Devices(Vec<String>),Connected(String,String),MirrorStopped,Disconnected,Profile(Profile,PathBuf),Editing{kind:EditKind,session:ProfileSession,profile:Profile,png:Option<Vec<u8>>},Done(String),Error(String)}
#[derive(Clone,Default)]
pub struct Status {pub serial:Option<String>,pub usb:String,pub mirror:bool,pub metrics:MirrorMetrics,pub device_size:Option<[u32;2]>,pub max_fps:Option<u32>}
pub type WakeCallback=Arc<dyn Fn()+Send+Sync>;
pub struct Backend {
    pub input:Arc<Mutex<InputState>>,pub scheduler:Scheduler,pub hooks:Arc<HookManager>,pub overlay:Arc<KeyOverlay>,pub tray:Arc<SystemTray>,pub close_to_tray:Arc<AtomicBool>,
    pub replies:Receiver<Reply>,pub logs:Receiver<String>,pub ui_tray_events:Receiver<TrayAction>,pub status:Arc<Mutex<Status>>,pub busy:Arc<AtomicBool>,pub cancel:Arc<AtomicBool>,pub log:Logger,
    wake:Arc<Mutex<Option<WakeCallback>>>,ui_visible:Arc<AtomicBool>,last_toggle:Arc<Mutex<Option<Instant>>>,
    settings:Arc<SettingsStore>,commands:Sender<Command>,stopping:Arc<AtomicBool>,worker:Option<thread::JoinHandle<()>>,panel_worker:Option<thread::JoinHandle<()>>,tray_worker:Option<thread::JoinHandle<()>>,
}
fn logger(path:&Path,wake:Arc<Mutex<Option<WakeCallback>>>,ui_visible:Arc<AtomicBool>)->(Logger,Receiver<String>){
    let (ui_tx,ui_rx)=crossbeam_channel::bounded(2048);let (file_tx,file_rx)=crossbeam_channel::bounded::<String>(2048);
    let path=path.join("controller.log");
    thread::spawn(move||{
        let _=fs::create_dir_all(path.parent().unwrap());
        let mut written=fs::metadata(&path).map(|m|m.len()).unwrap_or(0);
        let mut file=fs::OpenOptions::new().create(true).append(true).open(&path).ok();
        for line in file_rx{
            if written>2*1024*1024{
                file.take();
                let _=fs::rename(&path,path.with_extension("log.1"));
                file=fs::OpenOptions::new().create(true).append(true).open(&path).ok();
                written=0;
            }
            if let Some(file)=&mut file{
                if writeln!(file,"{line}").is_ok(){
                    written+=line.len() as u64+1;
                    let _=file.flush();
                }
            }
        }
    });
    let log:Logger=Arc::new(move|message|{
        let mut local=windows_sys::Win32::Foundation::SYSTEMTIME::default();
        unsafe{windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut local);}
        let line=format!("[{:02}:{:02}:{:02}] {message}",local.wHour,local.wMinute,local.wSecond);
        let _=ui_tx.try_send(line.clone());let _=file_tx.try_send(line);
        if ui_visible.load(Ordering::Acquire){
            if let Ok(guard)=wake.lock(){if let Some(cb)=guard.as_ref(){cb();}}
        }
    });
    (log,ui_rx)
}
pub fn user_profile_path(app:&Path,data:&Path,path:&Path)->Result<PathBuf>{let path=if path.is_absolute(){path.to_path_buf()}else{std::env::current_dir()?.join(path)};let template=app.join("profiles");if path.parent().is_some_and(|p|p==template){let target=data.join("profiles").join(path.file_name().context("配置文件名无效")?);if !target.exists(){fs::copy(&path,&target)?;}Ok(target)}else{Ok(path)}}
impl Backend {
    pub fn new(profile:Profile,path:PathBuf,tools:Tools,data:PathBuf,app:PathBuf,settings:Arc<SettingsStore>,opts:StartupOptions)->Result<Self>{
        let wake:Arc<Mutex<Option<WakeCallback>>>=Arc::new(Mutex::new(None));
        let ui_visible=Arc::new(AtomicBool::new(true));
        let wake_trigger:WakeCallback={let w=wake.clone();Arc::new(move||{if let Ok(guard)=w.lock(){if let Some(cb)=guard.as_ref(){cb();}}})};
        let (log,logs)=logger(&data,wake.clone(),ui_visible.clone());let (commands,receiver)=crossbeam_channel::unbounded();let (replies_tx,replies)=crossbeam_channel::unbounded();let (ui_tray_tx,ui_tray_events)=crossbeam_channel::unbounded();let (failure_tx,failure_rx)=crossbeam_channel::bounded(16);let error_log=log.clone();
        let scheduler=Scheduler::new(2048,250,Arc::new(move|error|{error_log(format!("发送失败：{error}"));let _=failure_tx.try_send(error);}))?;
        let overlay=Arc::new(KeyOverlay::new(profile.clone(),opts.overlay,opts.click_markers,opts.overlay_opacity));
        let tray=Arc::new(SystemTray::new(opts.overlay,wake_trigger.clone()));
        let close_to_tray=Arc::new(AtomicBool::new(opts.close_to_tray));
        let mut input_state=InputState::new(profile,scheduler.clone(),log.clone());
        let cue_overlay=overlay.clone();
        input_state.on_overlay=Some(Arc::new(move|cue|cue_overlay.push_cue(cue)));
        let input=Arc::new(Mutex::new(input_state));let hooks=Arc::new(HookManager::new(input.clone(),log.clone()));let status=Arc::new(Mutex::new(Status::default()));let busy=Arc::new(AtomicBool::new(false));let cancel=Arc::new(AtomicBool::new(false));let stopping=Arc::new(AtomicBool::new(false));
        let last_toggle:Arc<Mutex<Option<Instant>>>=Arc::new(Mutex::new(None));
        let data_label=data.display().to_string();
        let mut worker=Worker{input:input.clone(),scheduler:scheduler.clone(),hooks:hooks.clone(),overlay:overlay.clone(),status:status.clone(),busy:busy.clone(),cancel:cancel.clone(),stopping:stopping.clone(),log:log.clone(),replies:replies_tx,wake:wake_trigger.clone(),tools,data,app,settings:settings.clone(),sessions:ProfileSessions::new(&path)?,profile_path:path,control:None,mirror:None,fullscreen:false,fullscreen_saved:None,generation:0,screen_off_applied:false,mirror_lines:crossbeam_channel::bounded(512),failure_rx};
        let handle=thread::Builder::new().name("device-io".into()).spawn(move||worker.run(receiver))?;
        log(format!("数据目录：{data_label}"));
        let panel_input=input.clone();let panel_hooks=hooks.clone();let panel_stop=stopping.clone();let panel_log=log.clone();
        let panel_worker=thread::Builder::new().name("panel-recognition".into()).spawn(move||panel_monitor(panel_input,panel_hooks,panel_stop,panel_log))?;
        // Background tray dispatcher: works even when the main window is hidden.
        let tray_rx=tray.actions.clone();let tray_ref=tray.clone();let t_input=input.clone();let t_hooks=hooks.clone();let t_overlay=overlay.clone();let t_settings=settings.clone();let t_log=log.clone();let t_stop=stopping.clone();let t_toggle=last_toggle.clone();let t_wake=wake_trigger.clone();
        let tray_worker=thread::Builder::new().name("tray-dispatch".into()).spawn(move||{
            while !t_stop.load(Ordering::Acquire){
                match tray_rx.recv_timeout(Duration::from_millis(100)){
                    Ok(TrayAction::ToggleCapture)=>{
                        let mut guard=t_toggle.lock().unwrap();
                        if guard.is_some_and(|t|t.elapsed()<Duration::from_millis(350)){continue}
                        *guard=Some(Instant::now());drop(guard);
                        if t_hooks.active()||t_input.lock().unwrap().capturing{
                            t_hooks.stop();
                            (t_log)("⏸ 已暂停键鼠捕获".into());
                        }else{
                            match t_input.lock().unwrap().start(){
                                Ok(())=>{
                                    if let Err(err)=t_hooks.start(){let _=t_input.lock().unwrap().stop();(t_log)(format!("开启捕获失败：{err:#}"));}
                                    else{(t_log)("▶ 已开启键鼠捕获".into());}
                                }
                                Err(err)=>(t_log)(format!("无法开启捕获：{err:#}")),
                            }
                        }
                        tray_ref.sync_state(t_input.lock().unwrap().capturing,t_overlay.is_enabled());
                        t_wake();
                    }
                    Ok(TrayAction::ToggleOverlay)=>{
                        let next=!t_overlay.is_enabled();
                        t_overlay.set_enabled(next);
                        let _=t_settings.update(json!({"overlay":next}));
                        tray_ref.sync_state(t_input.lock().unwrap().capturing,next);
                        (t_log)(if next{"已开启画面键位显示".into()}else{"已关闭画面键位显示".into()});
                        t_wake();
                    }
                    Ok(action @ (TrayAction::ShowWindow|TrayAction::Exit))=>{
                        let _=ui_tray_tx.send(action);
                        t_wake();
                    }
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected)=>break,
                    Err(_)=>{
                        let cap=t_input.lock().map(|i|i.capturing).unwrap_or(false);
                        tray_ref.sync_state(cap,t_overlay.is_enabled());
                    }
                }
            }
        })?;
        Ok(Self{input,scheduler,hooks,overlay,tray,close_to_tray,replies,logs,ui_tray_events,status,busy,cancel,stopping,log,wake,ui_visible,last_toggle,settings,commands,worker:Some(handle),panel_worker:Some(panel_worker),tray_worker:Some(tray_worker)})
    }
    pub fn set_ui_visible(&self,visible:bool){self.ui_visible.store(visible,Ordering::Release);}
    pub fn set_wake(&self,cb:WakeCallback){*self.wake.lock().unwrap()=Some(cb);}
    pub fn wake_fn(&self)->WakeCallback{let w=self.wake.clone();Arc::new(move||{if let Ok(guard)=w.lock(){if let Some(cb)=guard.as_ref(){cb();}}})}
    pub fn set_overlay(&self,enabled:bool)->Result<()>{self.overlay.set_enabled(enabled);self.tray.sync_state(self.input.lock().unwrap().capturing,enabled);self.settings.update(json!({"overlay":enabled}))}
    pub fn set_overlay_opacity(&self,opacity:f32)->Result<()>{self.overlay.set_opacity(opacity);self.settings.update(json!({"overlay_opacity":(opacity.clamp(0.3,1.0) as f64*100.0).round()/100.0}))}
    pub fn set_click_markers(&self,enabled:bool)->Result<()>{self.overlay.set_click_markers(enabled);self.settings.update(json!({"click_markers":enabled}))}
    pub fn set_close_to_tray(&self,enabled:bool)->Result<()>{self.close_to_tray.store(enabled,Ordering::Release);self.settings.update(json!({"close_to_tray":enabled}))}
    pub fn request(&self,command:Command)->bool{if self.stopping.load(Ordering::Acquire)||self.busy.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err(){return false}self.cancel.store(false,Ordering::Release);if self.commands.send(command).is_err(){self.busy.store(false,Ordering::Release);return false}true}
    pub fn cancel_operation(&self){self.cancel.store(true,Ordering::Release);(self.log)("正在取消操作…".into());}
    pub fn start_capture(&self)->Result<()> {*self.last_toggle.lock().unwrap()=Some(Instant::now());self.input.lock().unwrap().start()?;if let Err(error)=self.hooks.start(){let _=self.input.lock().unwrap().stop();return Err(error)}self.tray.sync_state(true,self.overlay.is_enabled());Ok(())}
    pub fn stop_capture(&self){*self.last_toggle.lock().unwrap()=Some(Instant::now());self.hooks.stop();self.tray.sync_state(false,self.overlay.is_enabled());}
    pub fn toggle_capture(&self)->Result<bool>{if self.hooks.active()||self.input.lock().unwrap().capturing{self.stop_capture();(self.log)("⏸ 已暂停键鼠捕获".into());Ok(false)}else{self.start_capture()?;(self.log)("▶ 已开启键鼠捕获".into());Ok(true)}}
    pub fn emergency(&self){self.stop_capture();(self.log)("⛔ 已释放键鼠，电脑输入恢复正常".into());}
    pub fn toggle_finger(&self)->Result<()> {self.input.lock().unwrap().toggle_finger(self.hooks.context())}
    pub fn shutdown(&mut self){if self.stopping.swap(true,Ordering::AcqRel){return}self.cancel.store(true,Ordering::Release);self.hooks.stop();self.overlay.stop();self.tray.stop();let _=self.commands.send(Command::Shutdown);if let Some(worker)=self.worker.take(){let _=worker.join();}if let Some(worker)=self.panel_worker.take(){let _=worker.join();}if let Some(worker)=self.tray_worker.take(){let _=worker.join();}self.scheduler.close(Duration::from_secs(1));}
}
fn panel_monitor(input:Arc<Mutex<InputState>>,hooks:Arc<HookManager>,stop:Arc<AtomicBool>,log:Logger){
    let mut reported=false;
    let mut next_sample=Instant::now();
    while !stop.load(Ordering::Acquire){
        thread::sleep(next_sample.saturating_duration_since(Instant::now()));
        next_sample=Instant::now()+Duration::from_millis(40);
        if !hooks.active(){continue}
        let context=hooks.context();
        let snapshot={let input=input.lock().unwrap();input.panel_sample(context).zip(input.geometry.clone())};
        let Some((epoch,geometry))=snapshot else{continue};
        let Some([x,y,w,h])=context.client else{continue};
        let Ok([left,top,width,height])=geometry.content_rect(w as f64,h as f64)else{continue};
        let started=Instant::now();
        let full_height=height.round() as u32;
        // A preview too small to recognize is unavailable, not a closed panel.
        if width.round()<320. || full_height<150 {continue}
        let header_height=crate::panel::header_height(width.round() as u32,full_height);
        let frame=match crate::screen_capture::capture([x+left.round() as i32,y+top.round() as i32,width.round() as i32,header_height as i32]){
            Ok(frame)=>{reported=false;frame},Err(error)=>{if !reported{log(format!("界面识别暂不可用：{error}；仍可使用手指模式切换键"));reported=true;}continue}
        };
        let detection=crate::panel::detect_header(&frame,full_height);
        // Never publish results from a moved, resized, unfocused or replaced preview.
        let current=hooks.context();
        if !current.foreground||current.client!=context.client||started.elapsed()>Duration::from_millis(350){continue}
        let result={let mut input=input.lock().unwrap();if input.geometry.as_ref()!=Some(&geometry){continue}input.observe_panel(detection,current,epoch,monotonic())};
        if let Err(error)=result{log(format!("界面模式切换失败：{error}"));hooks.stop();}
    }
}
impl Drop for Backend{fn drop(&mut self){self.shutdown();}}
struct Worker {input:Arc<Mutex<InputState>>,scheduler:Scheduler,hooks:Arc<HookManager>,overlay:Arc<KeyOverlay>,status:Arc<Mutex<Status>>,busy:Arc<AtomicBool>,cancel:Arc<AtomicBool>,stopping:Arc<AtomicBool>,log:Logger,replies:Sender<Reply>,wake:WakeCallback,tools:Tools,data:PathBuf,app:PathBuf,settings:Arc<SettingsStore>,sessions:ProfileSessions,profile_path:PathBuf,control:Option<ControlSession>,mirror:Option<MirrorProcess>,fullscreen:bool,fullscreen_saved:Option<crate::win_input::WindowPlacement>,generation:u64,screen_off_applied:bool,mirror_lines:(Sender<(u64,String)>,Receiver<(u64,String)>),failure_rx:Receiver<String>}
impl Worker {
    fn set_display_power(&mut self,on:bool){
        if self.control.is_none(){self.screen_off_applied=false;return}
        if self.scheduler.submit(Event::DisplayPower{on}).is_ok(){
            self.screen_off_applied=!on;
            (self.log)(if on{"已恢复手机屏幕亮屏".into()}else{"已关闭手机屏幕（息屏投屏中，停止镜像自动亮屏）".into()});
        }
    }
    fn adb(&self)->Result<Adb>{Ok(Adb{executable:self.tools.adb.clone().context("找不到 adb，请检查 tools 或 ADB_PATH")?,serial:self.status.lock().unwrap().serial.clone(),data_dir:self.data.clone(),cancel:self.cancel.clone()})}
    fn run(&mut self,commands:Receiver<Command>){let mut last_monitor=Instant::now();loop{
        match commands.recv_timeout(Duration::from_millis(16)){Ok(Command::Shutdown)=>break,Ok(command)=>{let result=self.execute(command);if let Err(error)=result{let message=format!("{error:#}");(self.log)(message.clone());let _=self.replies.send(Reply::Error(message));}self.busy.store(false,Ordering::Release);(self.wake)();},Err(crossbeam_channel::RecvTimeoutError::Disconnected)=>break,Err(_)=>{}}
        if self.stopping.load(Ordering::Acquire){break}
        while let Ok((generation,line))=self.mirror_lines.1.try_recv(){if self.mirror.as_ref().is_some_and(|m|m.generation==generation){if let Err(error)=self.mirror_line(&line){(self.log)(format!("投屏尺寸同步失败：{error:#}"));if self.control.as_mut().is_some_and(|c|c.alive()){self.stop_mirror_only("投屏尺寸同步失败，已停止镜像（USB 控制连接仍保持）");}else{self.disconnect();}break}}}
        if self.failure_rx.try_recv().is_ok(){self.disconnect();}
        {let mut input=self.input.lock().unwrap();if !input.capturing&&input.connected&&!input.mapping.touches.is_empty(){if let Err(error)=input.mapping.tick(monotonic()){(self.log)(format!("触控更新失败：{error:#}"));}}}
        if last_monitor.elapsed()>=Duration::from_millis(250){last_monitor=Instant::now();let control_lost=self.control.as_mut().is_some_and(|c|!c.alive());let mirror_lost=self.mirror.as_mut().is_some_and(|m|!m.alive());if control_lost{(self.log)("USB 控制连接已断开，已释放输入；请重新连接".into());self.disconnect();}else if mirror_lost{self.stop_mirror_only("画面镜像已关闭，USB 控制连接仍保持（可重新启动镜像）");}else if !self.fullscreen||self.fullscreen_saved.is_none(){let title=self.mirror.as_ref().map(|m|m.title.clone());let pid=self.mirror.as_ref().map(|m|m.child.id());let fullscreen=self.fullscreen;if let(Some(title),Some(pid))=(title,pid){if let Some(hwnd)=crate::win_input::find_window(&title,pid){if fullscreen{if let Err(error)=crate::win_input::set_fullscreen(hwnd,true,&mut self.fullscreen_saved){(self.log)(format!("全屏切换失败：{error:#}"));}}self.hooks.mirror(hwnd);self.overlay.set_mirror(hwnd);}}}}
    }self.disconnect();}
    fn stop_mirror_only(&mut self,message:&str){
        self.fullscreen_saved=None;
        self.hooks.stop();
        {let mut input=self.input.lock().unwrap();let _=input.release_inputs();input.geometry=None;input.geometry_pending=false;input.reset_panel();if input.connected{input.mode="IDLE".into();}}
        if self.screen_off_applied{self.set_display_power(true);}
        let _=self.scheduler.flush(Duration::from_secs(1));
        self.hooks.mirror(0);
        self.overlay.set_mirror(0);
        self.overlay.set_geometry(None);
        self.generation+=1;
        self.mirror.take();
        {let mut status=self.status.lock().unwrap();status.mirror=false;status.metrics=MirrorMetrics::default();}
        if !message.is_empty(){(self.log)(message.into());}
        let _=self.replies.send(Reply::MirrorStopped);(self.wake)();
    }
    fn disconnect(&mut self){self.hooks.stop();{let mut input=self.input.lock().unwrap();let _=input.release_inputs();input.connected=false;input.geometry=None;input.geometry_pending=false;input.mode="DISCONNECTED".into();}if self.screen_off_applied{self.set_display_power(true);}let _=self.scheduler.flush(Duration::from_secs(1));let _=self.scheduler.bind(None);self.hooks.mirror(0);self.overlay.set_mirror(0);self.overlay.set_geometry(None);self.generation+=1;self.screen_off_applied=false;self.mirror.take();self.control.take();*self.status.lock().unwrap()=Status::default();let _=self.replies.send(Reply::Disconnected);(self.wake)();}
    fn connect_device(&mut self,preferred:Option<&str>)->Result<()>{
        self.disconnect();
        let mut adb=self.adb()?;
        let serial=pick_device(&adb,preferred,&self.log)?;
        adb.serial=Some(serial.clone());
        let (control,transport,size,max_fps)=ControlSession::connect(adb,self.tools.server.as_deref().context("找不到 scrcpy-server")?,&self.log)?;
        self.scheduler.bind(Some(Box::new(transport)))?;
        let mut link_label=if is_wireless_serial(&serial){"无线局域网 (Wi-Fi)".to_owned()}else{"USB 速率待核实".to_owned()};
        if !is_wireless_serial(&serial)&&serial.chars().all(|c|c.is_ascii_alphanumeric()){
            if let Some(library)=self.tools.scrcpy.as_ref().and_then(|p|p.parent()).map(|p|p.join("libusb-1.0.dll")){
                if let Some(link)=usb::find_link(&library,&serial){link_label=format!("实际连接：{}",link.speed_label());}
            }
        }
        self.control=Some(control);
        {let mut input=self.input.lock().unwrap();input.connected=true;input.mode="IDLE".into();}
        *self.status.lock().unwrap()=Status{serial:Some(serial.clone()),usb:link_label.clone(),device_size:Some(size),max_fps,..Default::default()};
        if let Err(error)=self.settings.update(json!({"serial":serial})){(self.log)(format!("连接成功，但设备选择未能保存：{error:#}"));}
        let spec=max_fps.map_or(format!("{}×{}",size[0],size[1]),|hz|format!("{}×{} · 最高 {}Hz",size[0],size[1],hz));
        (self.log)(format!("已连接 {serial}（{spec}）；纯 MOVE 最高 250 Hz，按下/松开即时；{link_label}"));
        self.replies.send(Reply::Connected(serial,link_label))?;
        Ok(())
    }
    fn execute(&mut self,command:Command)->Result<()> {match command {
        Command::Refresh=>{let devices=list_devices(&self.adb()?)?;for device in &devices{if device.state!="device"{(self.log)(format!("设备 {}：{}",device.serial,device.state));}}self.replies.send(Reply::Devices(devices.into_iter().filter(|d|d.state=="device").map(|d|d.serial).collect()))?;}
        Command::Connect(preferred)=>{if self.control.as_mut().is_some_and(ControlSession::alive){self.replies.send(Reply::Done("设备已连接".into()))?;return Ok(())}self.connect_device(preferred.as_deref())?;}
        Command::SwitchToWireless=>{
            let current=self.status.lock().unwrap().serial.clone().context("请先通过 USB 连接手机")?;
            ensure!(!is_wireless_serial(&current),"当前已是无线连接（{current}）");
            let adb=self.adb()?;
            let prev_mirror=self.mirror.as_ref().map(|m|m.settings.clone());
            (self.log)("正在开启手机无线 ADB (端口 5555)…".into());
            let wifi_serial=adb.enable_tcpip(5555)?;
            self.connect_device(Some(&wifi_serial))?;
            if let Some(video)=prev_mirror{let _=self.start_mirror(video);}
            (self.log)(format!("✅ 已切换无线连接 {wifi_serial}！现在可以拔掉 USB 数据线（推荐 5GHz Wi-Fi，码率 10~14 Mbps）"));
            self.replies.send(Reply::Done(format!("已切换无线 {wifi_serial}，可拔掉数据线")))?;
        }
        Command::WirelessPair{addr,code}=>{
            let adb=self.adb()?;
            let msg=adb.wireless_pair(&addr,&code)?;
            (self.log)(format!("无线调试配对成功：{msg}"));
            self.replies.send(Reply::Done("无线配对成功！请输入无线调试主界面的 IP:端口 点击「无线连接」".into()))?;
        }
        Command::WirelessConnect(addr)=>{
            let adb=self.adb()?;
            let connected_addr=adb.wireless_connect(&addr)?;
            self.connect_device(Some(&connected_addr))?;
            self.replies.send(Reply::Done(format!("已无线连接 {connected_addr}")))?;
        }
        Command::Mirror(video)=>{self.start_mirror(video)?;self.replies.send(Reply::Done("画面镜像已启动".into()))?;}
        Command::StopMirror=>{self.stop_mirror_only("已停止画面镜像，USB 控制连接仍保持");self.replies.send(Reply::Done("画面镜像已停止，控制连接保持".into()))?;}
        Command::Video(video,restart)=>{video.validate()?;self.settings.update(json!({"video":video}))?;if restart&&self.control.is_some(){self.stop_mirror_only("");self.start_mirror(video)?;self.replies.send(Reply::Done("已应用新画质并重启镜像".into()))?;}else{let fullscreen_changed=self.fullscreen!=video.fullscreen;if fullscreen_changed&&video.fullscreen{self.fullscreen_saved=None;}self.fullscreen=video.fullscreen;let power_changed=self.mirror.as_ref().is_some_and(|m|m.settings.turn_screen_off!=video.turn_screen_off);if power_changed{self.set_display_power(!video.turn_screen_off);}if let Some(mirror)=&mut self.mirror{mirror.settings.turn_screen_off=video.turn_screen_off;mirror.settings.fullscreen=video.fullscreen;if fullscreen_changed{let hwnd=crate::win_input::find_window(&mirror.title,mirror.child.id()).context("投屏窗口尚未就绪，请稍后重试")?;crate::win_input::set_fullscreen(hwnd,video.fullscreen,&mut self.fullscreen_saved)?;self.hooks.mirror(hwnd);self.overlay.set_mirror(hwnd);}}self.replies.send(Reply::Done(if fullscreen_changed{if video.fullscreen{"已立即切换无边框全屏"}else{"已退出全屏并恢复窗口"}}else{"投屏设置已保存"}.into()))?;}}
        Command::Disconnect=>{self.disconnect();self.replies.send(Reply::Done("已断开连接".into()))?;}
        Command::OpenProfile(path)=>{let path=user_profile_path(&self.app,&self.data,&path)?;let profile=Profile::load(&path)?;self.hooks.stop();self.input.lock().unwrap().set_profile(profile.clone())?;self.overlay.set_profile(profile.clone());self.sessions.activate(&path)?;self.profile_path=path.clone();let _=self.settings.update(json!({"profile":profile_setting_value(&self.data,&path)}));self.replies.send(Reply::Profile(profile,path))?;}
        Command::CreateProfile{path,profile}=>{self.hooks.stop();save_profile(&path,&profile,None)?;let saved=Profile::load(&path)?;self.input.lock().unwrap().set_profile(saved.clone())?;self.overlay.set_profile(saved.clone());self.sessions.activate(&path)?;self.profile_path=path.clone();let _=self.settings.update(json!({"profile":profile_setting_value(&self.data,&path)}));self.replies.send(Reply::Profile(saved,path))?;}
        Command::DeleteProfile{target,fallback}=>{self.hooks.stop();let next=Profile::load(&fallback)?;fs::remove_file(&target)?;if let Some(fname)=target.file_name().and_then(|s|s.to_str()){let bak=target.with_file_name(format!("{fname}.bak"));if bak.is_file(){let _=fs::remove_file(bak);}}self.input.lock().unwrap().set_profile(next.clone())?;self.overlay.set_profile(next.clone());self.sessions.activate(&fallback)?;self.profile_path=fallback.clone();let _=self.settings.update(json!({"profile":profile_setting_value(&self.data,&fallback)}));self.replies.send(Reply::Profile(next,fallback))?;}
        Command::Edit(kind)=>{self.hooks.stop();let session=self.sessions.begin()?;let profile=self.input.lock().unwrap().mapping.profile.clone();let png=if kind==EditKind::Editor{self.input.lock().unwrap().mode="EDITING".into();Some(self.adb()?.screenshot()?)}else{None};self.replies.send(Reply::Editing{kind,session,profile,png})?;}
        Command::Save(session,profile)=>{ensure!(self.sessions.current(&session),"方案或编辑窗口已变化，请重新打开后保存");self.hooks.stop();self.sessions.save(&session,&profile)?;self.input.lock().unwrap().set_profile(profile.clone())?;self.overlay.set_profile(profile.clone());self.sessions.activate(&session.path)?;self.profile_path=session.path.clone();self.replies.send(Reply::Profile(profile,session.path))?;}
        Command::TestTap=>{ensure!(self.control.is_some(),"请先连接 Android");self.input.lock().unwrap().mapping.tap(0.5,0.5,"test",None,monotonic())?;self.replies.send(Reply::Done("已发送中心测试点击".into()))?;}
        Command::Shutdown=>{}
    }Ok(())}
    fn start_mirror(&mut self,video:VideoSettings)->Result<()> {ensure!(self.control.is_some(),"请先连接 Android");if self.mirror.as_mut().is_some_and(MirrorProcess::alive){(self.log)("画面镜像已经运行；点击重启镜像可应用新画质".into());return Ok(())}self.fullscreen=video.fullscreen;self.fullscreen_saved=None;self.generation+=1;self.hooks.mirror(0);self.overlay.set_mirror(0);self.overlay.set_geometry(None);let mirror=MirrorProcess::start(&self.adb()?,self.tools.scrcpy.as_deref().context("找不到 scrcpy.exe")?,video.clone(),self.generation,self.mirror_lines.0.clone())?;{let mut input=self.input.lock().unwrap();input.geometry=None;input.geometry_pending=true;}self.mirror=Some(mirror);let mut status=self.status.lock().unwrap();status.mirror=true;status.metrics=MirrorMetrics::default();(self.log)(format!("画面镜像已启动：{}；等待视频尺寸同步",video.summary()));Ok(())}
    fn mirror_line(&mut self,line:&str)->Result<()> {self.status.lock().unwrap().metrics.update(line);if line.contains("Texture:"){let video=self.status.lock().unwrap().metrics.texture.context("视频尺寸缺失")?;{let mut input=self.input.lock().unwrap();input.geometry_pending=true;input.suspended=true;input.reset_panel();input.release_inputs()?;}ensure!(self.scheduler.flush(Duration::from_secs(1)),"尺寸同步等待发送器超时");let device=self.adb()?.device_size(Some(video))?;self.scheduler.geometry(device,video)?;ensure!(self.scheduler.flush(Duration::from_secs(1)),"尺寸更新发送超时");let geometry=CoordinateMapper::new(device,video)?;{let mut input=self.input.lock().unwrap();input.geometry=Some(geometry.clone());input.geometry_pending=false;input.suspended=true;}self.overlay.set_geometry(Some(geometry));self.status.lock().unwrap().device_size=Some(device);(self.log)(format!("视频 {}x{}，设备坐标 {}x{} 已同步",video[0],video[1],device[0],device[1]));if self.mirror.as_ref().is_some_and(|m|m.settings.turn_screen_off){self.set_display_power(false);}}else if ["ERROR","WARN","Renderer:","Using video encoder:","Using audio encoder:","Video codec option set:","Audio","OpenGL"].iter().any(|m|line.contains(m)){(self.log)(line.into());}Ok(())}
}
