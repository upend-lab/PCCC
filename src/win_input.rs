//! Win32 callbacks only route input and enqueue events. The writer owns all socket I/O.
use std::{cell::RefCell,ptr::{null,null_mut},sync::{Arc,Mutex,OnceLock,atomic::{AtomicBool,AtomicIsize,AtomicU32,Ordering}},thread,time::Duration};
use anyhow::{Result,anyhow,ensure};
use windows_sys::Win32::{Foundation::{HWND,LPARAM,LRESULT,WPARAM,POINT,RECT},Graphics::Gdi::{ClientToScreen,GetMonitorInfoW,MONITORINFO,MONITOR_DEFAULTTONEAREST,MonitorFromWindow},System::{LibraryLoader::GetModuleHandleW,Threading::{AttachThreadInput,GetCurrentThreadId}},UI::{HiDpi::{SetProcessDpiAwarenessContext,DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},Input::{GetRawInputData,RegisterRawInputDevices,RAWINPUT,RAWINPUTDEVICE,RAWINPUTHEADER,RID_INPUT,RIDEV_INPUTSINK,RIDEV_REMOVE,MOUSE_MOVE_ABSOLUTE},Input::KeyboardAndMouse::GetAsyncKeyState,WindowsAndMessaging::*}};
use crate::{device::Logger,input::{CursorCaptureMode,InputContext,InputState},monotonic};
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain(Some(0)).collect()}
pub fn enable_dpi(){unsafe{SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);}}
pub fn foreground(hwnd:isize)->bool{hwnd!=0&&unsafe{IsWindow(hwnd as HWND)!=0&&GetForegroundWindow()==hwnd as HWND}}
pub fn client_geometry(hwnd:isize)->Option<[i32;4]>{if hwnd==0{return None}unsafe{let mut rect=RECT::default();let mut origin=POINT::default();if GetClientRect(hwnd as HWND,&mut rect)==0||ClientToScreen(hwnd as HWND,&mut origin)==0{return None}Some([origin.x,origin.y,rect.right-rect.left,rect.bottom-rect.top])}}
pub fn context(hwnd:isize)->InputContext{InputContext{foreground:foreground(hwnd),client:client_geometry(hwnd)}}
pub fn find_window(title:&str,pid:u32)->Option<isize>{struct Search{title:Vec<u16>,pid:u32,found:isize}unsafe extern "system" fn callback(hwnd:HWND,param:LPARAM)->i32{unsafe{let search=&mut*(param as *mut Search);if IsWindowVisible(hwnd)==0{return 1}let mut pid=0;GetWindowThreadProcessId(hwnd,&mut pid);if pid!=search.pid{return 1}let n=GetWindowTextLengthW(hwnd);if n>0{let mut text=vec![0u16;n as usize+1];GetWindowTextW(hwnd,text.as_mut_ptr(),n+1);if text==search.title{search.found=hwnd as isize;return 0}}1}}let mut search=Search{title:wide(title),pid,found:0};unsafe{EnumWindows(Some(callback),&mut search as *mut _ as isize);}if search.found==0{None}else{Some(search.found)}}
#[derive(Clone)]
pub struct WindowPlacement {style:i32,ex_style:i32,position:WINDOWPLACEMENT}
pub fn set_fullscreen(hwnd:isize,enabled:bool,saved:&mut Option<WindowPlacement>)->Result<()> {
    ensure!(hwnd!=0&&unsafe{IsWindow(hwnd as HWND)}!=0,"投屏窗口尚未就绪，请稍后重试");
    unsafe {
        let hwnd=hwnd as HWND;
        if enabled {
            if saved.is_none() {
                let mut position=WINDOWPLACEMENT::default();position.length=std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                ensure!(GetWindowPlacement(hwnd,&mut position)!=0,"无法保存投屏窗口位置：{}",std::io::Error::last_os_error());
                *saved=Some(WindowPlacement{style:GetWindowLongW(hwnd,GWL_STYLE),ex_style:GetWindowLongW(hwnd,GWL_EXSTYLE),position});
            }
            let previous=saved.as_ref().unwrap();
            let monitor=MonitorFromWindow(hwnd,MONITOR_DEFAULTTONEAREST);let mut info=MONITORINFO{cbSize:std::mem::size_of::<MONITORINFO>() as u32,..Default::default()};
            ensure!(GetMonitorInfoW(monitor,&mut info)!=0,"无法读取全屏显示器尺寸");
            SetWindowLongW(hwnd,GWL_STYLE,previous.style&!(WS_CAPTION as i32|WS_THICKFRAME as i32|WS_MINIMIZEBOX as i32|WS_MAXIMIZEBOX as i32));
            SetWindowLongW(hwnd,GWL_EXSTYLE,previous.ex_style&!(WS_EX_DLGMODALFRAME as i32|WS_EX_WINDOWEDGE as i32|WS_EX_CLIENTEDGE as i32|WS_EX_STATICEDGE as i32));
            let rect=info.rcMonitor;
            ShowWindow(hwnd,SW_RESTORE);
            ensure!(SetWindowPos(hwnd,HWND_TOP,rect.left,rect.top,rect.right-rect.left,rect.bottom-rect.top,SWP_NOOWNERZORDER|SWP_FRAMECHANGED|SWP_SHOWWINDOW)!=0,"无法切换无边框全屏：{}",std::io::Error::last_os_error());
            SetForegroundWindow(hwnd);
        } else if let Some(previous)=saved.take() {
            SetWindowLongW(hwnd,GWL_STYLE,previous.style);SetWindowLongW(hwnd,GWL_EXSTYLE,previous.ex_style);
            ensure!(SetWindowPlacement(hwnd,&previous.position)!=0,"无法恢复投屏窗口位置：{}",std::io::Error::last_os_error());
            ensure!(SetWindowPos(hwnd,std::ptr::null_mut(),0,0,0,0,SWP_NOMOVE|SWP_NOSIZE|SWP_NOZORDER|SWP_NOACTIVATE|SWP_FRAMECHANGED)!=0,"无法恢复投屏窗口边框：{}",std::io::Error::last_os_error());
        }
    }
    Ok(())
}
pub fn held_modifiers()->Vec<u32>{[0xa0,0xa1,0xa2,0xa3,0xa4,0xa5].into_iter().filter(|k|unsafe{GetAsyncKeyState(*k as i32)<0}).collect()}
fn pressed_keys()->std::collections::BTreeSet<u32>{
    let down=|vk:u32|unsafe{GetAsyncKeyState(vk as i32)<0};
    (1..=0xfe).filter(|vk|down(*vk)).collect()
}
pub fn prime_capture(previous:&mut std::collections::BTreeSet<u32>){*previous=pressed_keys();}
pub fn capture_key(previous:&mut std::collections::BTreeSet<u32>)->Option<String>{
    let current=pressed_keys();
    let pressed=current.difference(previous).copied().collect::<Vec<_>>();
    *previous=current;
    pressed.into_iter().rev().map(crate::input::vk_name).next()
}
struct Shared {input:Arc<Mutex<InputState>>,mirror:AtomicIsize,keyboard:AtomicIsize,mouse:AtomicIsize,thread:AtomicU32,window:AtomicIsize,stopped:AtomicBool,log:Logger}
static ACTIVE:OnceLock<Mutex<Option<Arc<Shared>>>>=OnceLock::new();
fn active()->Option<Arc<Shared>>{ACTIVE.get_or_init(||Mutex::new(None)).lock().ok()?.clone()}
impl Shared {
    fn unhook(&self){unsafe{let keyboard=self.keyboard.swap(0,Ordering::AcqRel);if keyboard!=0{UnhookWindowsHookEx(keyboard as HHOOK);}let mouse=self.mouse.swap(0,Ordering::AcqRel);if mouse!=0{UnhookWindowsHookEx(mouse as HHOOK);}}}
    fn request_stop(&self){self.stopped.store(true,Ordering::Release);self.unhook();let thread=self.thread.load(Ordering::Acquire);if thread!=0{unsafe{PostThreadMessageW(thread,WM_QUIT,0,0);}}}
    fn fail(&self,error:impl std::fmt::Display){(self.log)(format!("输入处理异常，已停止捕获：{error}"));self.request_stop();if let Ok(mut input)=self.input.lock(){let _=input.stop();}}
    fn context(&self)->InputContext{context(self.mirror.load(Ordering::Acquire))}
}
pub struct HookManager {shared:Arc<Shared>,worker:Mutex<Option<thread::JoinHandle<()>>>}
impl HookManager {
    pub fn new(input:Arc<Mutex<InputState>>,log:Logger)->Self{Self{shared:Arc::new(Shared{input,mirror:AtomicIsize::new(0),keyboard:AtomicIsize::new(0),mouse:AtomicIsize::new(0),thread:AtomicU32::new(0),window:AtomicIsize::new(0),stopped:AtomicBool::new(true),log}),worker:Mutex::new(None)}}
    pub fn mirror(&self,hwnd:isize){self.shared.mirror.store(hwnd,Ordering::Release);}
    pub fn context(&self)->InputContext{self.shared.context()}
    pub fn active(&self)->bool{!self.shared.stopped.load(Ordering::Acquire)}
    pub fn start(&self)->Result<()> {
        if self.active(){return Ok(())}if let Some(worker)=self.worker.lock().unwrap().take(){let _=worker.join();}
        self.shared.stopped.store(false,Ordering::Release);let shared=self.shared.clone();let (ready,wait)=crossbeam_channel::bounded(1);
        let worker=thread::Builder::new().name("windows-input".into()).spawn(move||{let result=hook_loop(shared.clone(),ready);if let Err(error)=result{shared.fail(format!("{error:#}"));}shared.stopped.store(true,Ordering::Release);shared.unhook();shared.thread.store(0,Ordering::Release);if let Ok(mut input)=shared.input.lock(){input.raw_ready=false;let _=input.stop();}let mut active=ACTIVE.get_or_init(||Mutex::new(None)).lock().unwrap();if active.as_ref().is_some_and(|a|Arc::ptr_eq(a,&shared)){*active=None;}})?;
        *self.worker.lock().unwrap()=Some(worker);match wait.recv_timeout(Duration::from_secs(3)){Ok(result)=>result.map_err(|e|anyhow!(e)),Err(e)=>{self.shared.request_stop();Err(e.into())}}
    }
    pub fn stop(&self){self.shared.request_stop();if let Ok(mut input)=self.shared.input.lock(){let _=input.stop();}if let Some(worker)=self.worker.lock().unwrap().take(){if worker.thread().id()!=thread::current().id(){let _=worker.join();}}}
}
impl Drop for HookManager{fn drop(&mut self){self.stop();}}
unsafe extern "system" fn keyboard_proc(code:i32,wp:WPARAM,lp:LPARAM)->LRESULT {
    let outcome=std::panic::catch_unwind(||{if code<0{return None}let shared=active()?;if shared.stopped.load(Ordering::Acquire){return None}let message=wp as u32;if ![WM_KEYDOWN,WM_KEYUP,WM_SYSKEYDOWN,WM_SYSKEYUP].contains(&message){return None}let data=unsafe{&*(lp as *const KBDLLHOOKSTRUCT)};let route={let mut input=shared.input.lock().ok()?;input.keyboard(data.vkCode,[WM_KEYDOWN,WM_SYSKEYDOWN].contains(&message),shared.context(),monotonic())};match route{Ok(route)=>{if route.panic{shared.request_stop();}Some(route.swallow)},Err(e)=>{shared.fail(e);None}}});
    match outcome{Ok(Some(true))=>1,Err(_)=>{if let Some(shared)=active(){shared.fail("键盘回调异常");}unsafe{CallNextHookEx(null_mut(),code,wp,lp)}},_=>unsafe{CallNextHookEx(null_mut(),code,wp,lp)}}
}
fn mouse_name(message:u32,data:u32)->Option<(&'static str,bool)>{let down=matches!(message,WM_LBUTTONDOWN|WM_RBUTTONDOWN|WM_MBUTTONDOWN|WM_XBUTTONDOWN);let name=match message{WM_LBUTTONDOWN|WM_LBUTTONUP=>"MOUSE_LEFT",WM_RBUTTONDOWN|WM_RBUTTONUP=>"MOUSE_RIGHT",WM_MBUTTONDOWN|WM_MBUTTONUP=>"MOUSE_MIDDLE",WM_XBUTTONDOWN|WM_XBUTTONUP=>if data>>16==1{"MOUSE_4"}else{"MOUSE_5"},_=>return None};Some((name,down))}
unsafe extern "system" fn mouse_proc(code:i32,wp:WPARAM,lp:LPARAM)->LRESULT {
    let outcome=std::panic::catch_unwind(||{if code<0{return None}let shared=active()?;if shared.stopped.load(Ordering::Acquire){return None}let data=unsafe{&*(lp as *const MSLLHOOKSTRUCT)};let context=shared.context();let mut input=shared.input.lock().ok()?;let result=if wp as u32==WM_MOUSEMOVE {if input.raw_ready&&input.raw_relative&&(input.mapping.radial_selecting()||(!input.finger&&!input.mapping.profile.mouse.pointer_click&&!input.mapping.profile.is_moba())){Ok(false)}else{input.mouse_move([data.pt.x,data.pt.y],context,monotonic()).map(|_|false)}}else if [WM_MOUSEWHEEL,WM_MOUSEHWHEEL].contains(&(wp as u32)){input.wheel((data.mouseData>>16) as u16 as i16 as i32,wp as u32==WM_MOUSEHWHEEL,context,monotonic())}else if let Some((name,down))=mouse_name(wp as u32,data.mouseData){input.mouse_button(name,down,[data.pt.x,data.pt.y],context,monotonic())}else{Ok(false)};drop(input);match result{Ok(swallow)=>Some(swallow),Err(e)=>{shared.fail(e);None}}});
    match outcome{Ok(Some(true))=>1,Err(_)=>{if let Some(shared)=active(){shared.fail("鼠标回调异常");}unsafe{CallNextHookEx(null_mut(),code,wp,lp)}},_=>unsafe{CallNextHookEx(null_mut(),code,wp,lp)}}
}
#[derive(Default)]
struct CursorCapture {owner:u32,target:u32,hide_count:u32,clip:Option<RECT>,old_clip:Option<RECT>,mode:CursorCaptureMode}
fn same_rect(a:&RECT,b:&RECT)->bool{a.left==b.left&&a.top==b.top&&a.right==b.right&&a.bottom==b.bottom}
impl CursorCapture {
    fn release(&mut self){unsafe{if let Some(clip)=&self.clip{let mut current=RECT::default();if GetClipCursor(&mut current)!=0&&(!same_rect(&current,clip)||ClipCursor(self.old_clip.as_ref().map_or(null(),|r|r))!=0){self.clip=None;self.old_clip=None;}}for _ in 0..self.hide_count{ShowCursor(1);}self.hide_count=0;if self.target!=0&&self.target!=self.owner{AttachThreadInput(self.owner,self.target,0);}self.target=0;self.mode=CursorCaptureMode::None;}}
    fn apply(&mut self,mode:CursorCaptureMode,hwnd:isize,geometry:Option<[i32;4]>)->bool{
        if mode==CursorCaptureMode::None{self.release();return false}
        let Some([x,y,w,h])=geometry else{self.release();return false};
        let rect=RECT{left:x,top:y,right:x+w,bottom:y+h};
        unsafe{
            if self.mode==mode{
                if self.clip.as_ref().is_some_and(|c|same_rect(c,&rect)){return true}
                if ClipCursor(&rect)!=0{self.clip=Some(rect);return true}
                return false
            }
            if self.mode!=CursorCaptureMode::None||self.clip.is_some(){self.release();if self.clip.is_some(){return false}}
            if !foreground(hwnd){return false}
            if mode==CursorCaptureMode::HideAndClip{
                let target=GetWindowThreadProcessId(hwnd as HWND,null_mut());
                if target==0||(target!=self.owner&&AttachThreadInput(self.owner,target,1)==0){return false}
                self.target=target;
                let mut hidden=false;
                for _ in 0..32{self.hide_count+=1;if ShowCursor(0)<0{hidden=true;break}}
                if !hidden{self.release();return false}
            }
            let mut old=RECT::default();
            if GetClipCursor(&mut old)==0{self.release();return false}
            self.old_clip=Some(old);self.clip=Some(rect);
            if ClipCursor(&rect)==0{self.release();return false}
            self.mode=mode;true
        }
    }
}
thread_local!{static CURSOR:RefCell<CursorCapture>=RefCell::new(CursorCapture::default());}
unsafe extern "system" fn raw_window(hwnd:HWND,message:u32,wp:WPARAM,lp:LPARAM)->LRESULT {
    let outcome=std::panic::catch_unwind(||{let Some(shared)=active()else{return};if message==WM_INPUT{let mut raw=RAWINPUT::default();let mut size=std::mem::size_of::<RAWINPUT>() as u32;let read=unsafe{GetRawInputData(lp as _,RID_INPUT,&mut raw as *mut _ as _,&mut size,std::mem::size_of::<RAWINPUTHEADER>() as u32)};if read==std::mem::size_of::<RAWINPUT>() as u32&&raw.header.dwSize==read&&raw.header.dwType==0{let mouse=unsafe{raw.data.mouse};let relative=mouse.usFlags&MOUSE_MOVE_ABSOLUTE==0;let result={let mut input=shared.input.lock().unwrap();input.raw_relative=relative;if relative&&(mouse.lLastX!=0||mouse.lLastY!=0){input.raw_mouse(mouse.lLastX,mouse.lLastY,shared.context(),monotonic())}else{Ok(())}};if let Err(e)=result{shared.fail(e);}}}
        if message==WM_TIMER {let context=shared.context();let mode={let mut input=shared.input.lock().unwrap();if let Err(e)=input.tick(context,monotonic()){drop(input);shared.fail(e);return}input.cursor_capture_mode()};CURSOR.with(|cursor|{if let Ok(mut cursor)=cursor.try_borrow_mut(){if !shared.stopped.load(Ordering::Acquire){cursor.apply(mode,shared.mirror.load(Ordering::Acquire),context.client);}else{cursor.release();}}});}
    });if outcome.is_err(){if let Some(shared)=active(){shared.fail("Raw Input 回调异常");}}
    unsafe{DefWindowProcW(hwnd,message,wp,lp)}
}
fn hook_loop(shared:Arc<Shared>,ready:crossbeam_channel::Sender<std::result::Result<(),String>>)->Result<()> {
    unsafe{
        let thread_id=GetCurrentThreadId();shared.thread.store(thread_id,Ordering::Release);let mut msg=MSG::default();PeekMessageW(&mut msg,null_mut(),0,0,PM_NOREMOVE);
        *ACTIVE.get_or_init(||Mutex::new(None)).lock().unwrap()=Some(shared.clone());let instance=GetModuleHandleW(null());let class=wide(&format!("USBMapperRawMouse_{thread_id}"));let wc=WNDCLASSW{lpfnWndProc:Some(raw_window),hInstance:instance,lpszClassName:class.as_ptr(),..Default::default()};ensure!(RegisterClassW(&wc)!=0,"注册 Raw Input 窗口失败：{}",std::io::Error::last_os_error());let hwnd=CreateWindowExW(0,class.as_ptr(),wide("").as_ptr(),0,0,0,0,0,HWND_MESSAGE,null_mut(),instance,null());if hwnd.is_null(){UnregisterClassW(class.as_ptr(),instance);bail_win("创建 Raw Input 窗口失败")?;}
        shared.window.store(hwnd as isize,Ordering::Release);CURSOR.with(|cursor|cursor.borrow_mut().owner=thread_id);
        let device=RAWINPUTDEVICE{usUsagePage:1,usUsage:2,dwFlags:RIDEV_INPUTSINK,hwndTarget:hwnd};let raw_ready=RegisterRawInputDevices(&device,1,std::mem::size_of::<RAWINPUTDEVICE>() as u32)!=0;
        let keyboard=SetWindowsHookExW(WH_KEYBOARD_LL,Some(keyboard_proc),instance,0);shared.keyboard.store(keyboard as isize,Ordering::Release);let mouse=SetWindowsHookExW(WH_MOUSE_LL,Some(mouse_proc),instance,0);shared.mouse.store(mouse as isize,Ordering::Release);
        if keyboard.is_null()||mouse.is_null(){let error=format!("安装 Windows 键鼠钩子失败：{}",std::io::Error::last_os_error());let _=ready.send(Err(error.clone()));shared.unhook();DestroyWindow(hwnd);UnregisterClassW(class.as_ptr(),instance);return Err(anyhow!(error))}
        {let mut input=shared.input.lock().unwrap();input.raw_ready=raw_ready;input.seed_modifiers(&held_modifiers());}
        SetTimer(hwnd,1,16,None);let watchdog=shared.clone();thread::spawn(move||{while !watchdog.stopped.load(Ordering::Acquire){let down=|keys:&[i32]|keys.iter().any(|k|GetAsyncKeyState(*k)<0);if down(&[0x11,0xa2,0xa3])&&down(&[0x12,0xa4,0xa5])&&down(&[0x51]){watchdog.request_stop();if let Ok(mut input)=watchdog.input.lock(){let _=input.stop();}(watchdog.log)("⛔ 已通过急停释放键鼠".into());break}thread::sleep(Duration::from_millis(12));}});
        let _=ready.send(Ok(()));(shared.log)(format!("Windows 键鼠钩子已安装；Raw Input {}；Ctrl+Alt+Q 急停",if raw_ready{"就绪"}else{"不可用，采用位置差分"}));
        while !shared.stopped.load(Ordering::Acquire)&&GetMessageW(&mut msg,null_mut(),0,0)>0{TranslateMessage(&msg);DispatchMessageW(&msg);}
        shared.unhook();KillTimer(hwnd,1);CURSOR.with(|cursor|{let mut cursor=cursor.borrow_mut();for _ in 0..3{cursor.release();if cursor.clip.is_none(){break}}});if raw_ready{let remove=RAWINPUTDEVICE{usUsagePage:1,usUsage:2,dwFlags:RIDEV_REMOVE,hwndTarget:null_mut()};RegisterRawInputDevices(&remove,1,std::mem::size_of::<RAWINPUTDEVICE>() as u32);}DestroyWindow(hwnd);UnregisterClassW(class.as_ptr(),instance);shared.window.store(0,Ordering::Release);
    }Ok(())
}
fn bail_win(message:&str)->Result<()>{Err(anyhow!("{message}：{}",std::io::Error::last_os_error()))}
