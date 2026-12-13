//! Native Win32 system tray icon, global F12 hotkey toggle, single-instance guard, and memory trim.
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering},
    },
    thread,
};

use crossbeam_channel::{Receiver, Sender};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW,
        Memory::SetProcessWorkingSetSizeEx,
        Threading::{GetCurrentProcess, GetCurrentThreadId},
    },
    UI::{
        Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey},
        Shell::{
            NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
            NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
            DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
            HICON, HWND_BROADCAST, IDI_APPLICATION, LoadIconW, MF_CHECKED, MF_SEPARATOR, MF_STRING,
            MF_UNCHECKED, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW, PostThreadMessageW,
            RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TPM_BOTTOMALIGN,
            TPM_LEFTALIGN, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, UnregisterClassW,
            WM_APP, WM_COMMAND, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_QUIT,
            WM_RBUTTONUP, WNDCLASSW,
        },
    },
};

use crate::embedded::APP_LOGO_ICO;

const WM_TRAY: u32 = WM_APP + 11;
const WM_BALLOON: u32 = WM_APP + 12;
const HOTKEY_F12: i32 = 1;
const VK_F12: u32 = 0x7b;
const MENU_SHOW: usize = 1001;
const MENU_TOGGLE_CAPTURE: usize = 1002;
const MENU_TOGGLE_OVERLAY: usize = 1003;
const MENU_EXIT: usize = 1004;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(
        lp_mutex_attributes: *const core::ffi::c_void,
        b_initial_owner: i32,
        lp_name: *const u16,
    ) -> HANDLE;
}

pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, 0);
    }
}

/// Ensures only one PCC instance runs at a time. When a second instance starts,
/// it broadcasts a wakeup message so the tray-minimized instance restores itself.
pub struct SingleInstanceGuard(HANDLE);

unsafe impl Send for SingleInstanceGuard {}

impl SingleInstanceGuard {
    pub fn acquire() -> Option<Self> {
        unsafe {
            let name = wide("Local\\PCC_SingleInstance_v1");
            let handle = CreateMutexW(null(), 0, name.as_ptr());
            if handle.is_null() {
                return None;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                let msg = RegisterWindowMessageW(wide("PCC_WAKE_MAIN_WINDOW").as_ptr());
                if msg != 0 {
                    PostMessageW(HWND_BROADCAST, msg, 0, 0);
                }
                return None;
            }
            Some(Self(handle))
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
            self.0 = null_mut();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    ToggleCapture,
    ToggleOverlay,
    Exit,
}

struct TrayShared {
    stopping: AtomicBool,
    capturing: AtomicBool,
    overlay_enabled: AtomicBool,
    thread_id: AtomicU32,
    hwnd: AtomicIsize,
    pending_balloon: Mutex<Option<(String, String)>>,
    tx: Sender<TrayAction>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

pub struct SystemTray {
    shared: Arc<TrayShared>,
    pub actions: Receiver<TrayAction>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

impl SystemTray {
    pub fn new(overlay_enabled: bool, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (tx, actions) = crossbeam_channel::unbounded();
        let shared = Arc::new(TrayShared {
            stopping: AtomicBool::new(false),
            capturing: AtomicBool::new(false),
            overlay_enabled: AtomicBool::new(overlay_enabled),
            thread_id: AtomicU32::new(0),
            hwnd: AtomicIsize::new(0),
            pending_balloon: Mutex::new(None),
            tx,
            wake,
        });
        let bg = shared.clone();
        let worker = thread::Builder::new()
            .name("pcc-tray".into())
            .spawn(move || tray_loop(bg))
            .ok();
        Self {
            shared,
            actions,
            worker: Mutex::new(worker),
        }
    }

    pub fn notify(&self, title: &str, body: &str) {
        if let Ok(mut slot) = self.shared.pending_balloon.lock() {
            *slot = Some((title.to_owned(), body.to_owned()));
        }
        let hwnd = self.shared.hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            unsafe {
                PostMessageW(hwnd as HWND, WM_BALLOON, 0, 0);
            }
        }
    }

    pub fn sync_state(&self, capturing: bool, overlay_enabled: bool) {
        self.shared.capturing.store(capturing, Ordering::Release);
        self.shared
            .overlay_enabled
            .store(overlay_enabled, Ordering::Release);
    }

    pub fn stop(&self) {
        self.shared.stopping.store(true, Ordering::Release);
        let tid = self.shared.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
        if let Some(handle) = self.worker.lock().unwrap().take() {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for SystemTray {
    fn drop(&mut self) {
        self.stop();
    }
}

struct TrayCtx {
    shared: Arc<TrayShared>,
    icon: HICON,
    owns_icon: bool,
    wake_msg: u32,
    taskbar_msg: u32,
}

thread_local! {
    static CTX: RefCell<Option<TrayCtx>> = const { RefCell::new(None) };
}

fn load_tray_icon() -> (HICON, bool) {
    // Parse ICO directory and pick the 32x32 (or largest <= 48) PNG frame for crisp tray rendering.
    if APP_LOGO_ICO.len() >= 6 {
        let count = u16::from_le_bytes([APP_LOGO_ICO[4], APP_LOGO_ICO[5]]) as usize;
        let mut best: Option<(usize, usize, usize)> = None;
        for i in 0..count {
            let base = 6 + i * 16;
            if base + 16 > APP_LOGO_ICO.len() {
                break;
            }
            let w = if APP_LOGO_ICO[base] == 0 {
                256
            } else {
                APP_LOGO_ICO[base] as usize
            };
            let size = u32::from_le_bytes([
                APP_LOGO_ICO[base + 8],
                APP_LOGO_ICO[base + 9],
                APP_LOGO_ICO[base + 10],
                APP_LOGO_ICO[base + 11],
            ]) as usize;
            let off = u32::from_le_bytes([
                APP_LOGO_ICO[base + 12],
                APP_LOGO_ICO[base + 13],
                APP_LOGO_ICO[base + 14],
                APP_LOGO_ICO[base + 15],
            ]) as usize;
            if off + size <= APP_LOGO_ICO.len() && (best.is_none() || (w <= 48 && w >= 24)) {
                best = Some((off, size, w));
                if w == 32 {
                    break;
                }
            }
        }
        if let Some((off, size, _)) = best {
            let icon = unsafe {
                CreateIconFromResourceEx(
                    APP_LOGO_ICO[off..off + size].as_ptr(),
                    size as u32,
                    1,
                    0x0003_0000,
                    32,
                    32,
                    0,
                )
            };
            if !icon.is_null() {
                return (icon, true);
            }
        }
    }
    let fallback = unsafe { LoadIconW(null_mut(), IDI_APPLICATION) };
    (fallback, false)
}

unsafe fn add_tray_icon(hwnd: HWND, icon: HICON) {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = icon;
    let tip = wide("PCC · PC Controller（右键菜单 / 左键显示）");
    let len = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..len].copy_from_slice(&tip[..len]);
    unsafe {
        Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

unsafe fn show_tray_balloon(hwnd: HWND, title: &str, body: &str) {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    let wt = wide(title);
    let tlen = wt.len().min(nid.szInfoTitle.len() - 1);
    nid.szInfoTitle[..tlen].copy_from_slice(&wt[..tlen]);
    let wb = wide(body);
    let blen = wb.len().min(nid.szInfo.len() - 1);
    nid.szInfo[..blen].copy_from_slice(&wb[..blen]);
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn emit_action(action: TrayAction) {
    CTX.with(|cell| {
        if let Ok(borrow) = cell.try_borrow() {
            if let Some(ctx) = borrow.as_ref() {
                let _ = ctx.shared.tx.send(action);
                (ctx.shared.wake)();
            }
        }
    });
}

unsafe fn show_context_menu(hwnd: HWND) {
    let (capturing, overlay) = CTX.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|b| {
                b.as_ref().map(|c| {
                    (
                        c.shared.capturing.load(Ordering::Acquire),
                        c.shared.overlay_enabled.load(Ordering::Acquire),
                    )
                })
            })
            .unwrap_or((false, false))
    });
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(menu, MF_STRING, MENU_SHOW, wide("显示 PCC 主窗口").as_ptr());
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_TOGGLE_CAPTURE,
            wide(if capturing {
                "暂停键鼠捕获 (F12)"
            } else {
                "开启键鼠捕获 (F12)"
            })
            .as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING | if overlay { MF_CHECKED } else { MF_UNCHECKED },
            MENU_TOGGLE_OVERLAY,
            wide("画面键位显示").as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, MENU_EXIT, wide("退出 PCC").as_ptr());

        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }
}

unsafe extern "system" fn tray_proc(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    let (wake_msg, taskbar_msg, icon) = CTX.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|b| b.as_ref().map(|c| (c.wake_msg, c.taskbar_msg, c.icon)))
            .unwrap_or((0, 0, null_mut()))
    });

    if wake_msg != 0 && message == wake_msg {
        emit_action(TrayAction::ShowWindow);
        return 0;
    }
    if taskbar_msg != 0 && message == taskbar_msg {
        unsafe {
            add_tray_icon(hwnd, icon);
        }
        return 0;
    }

    match message {
        WM_BALLOON => {
            let msg = CTX.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|b| b.as_ref().and_then(|c| c.shared.pending_balloon.lock().ok()?.take()))
            });
            if let Some((title, body)) = msg {
                unsafe {
                    show_tray_balloon(hwnd, &title, &body);
                }
            }
            0
        }
        WM_HOTKEY => {
            if wp as i32 == HOTKEY_F12 {
                emit_action(TrayAction::ToggleCapture);
            }
            0
        }
        WM_TRAY => {
            let ev = (lp & 0xffff) as u32;
            match ev {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => emit_action(TrayAction::ShowWindow),
                WM_RBUTTONUP => unsafe { show_context_menu(hwnd) },
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            match wp & 0xffff {
                MENU_SHOW => emit_action(TrayAction::ShowWindow),
                MENU_TOGGLE_CAPTURE => emit_action(TrayAction::ToggleCapture),
                MENU_TOGGLE_OVERLAY => emit_action(TrayAction::ToggleOverlay),
                MENU_EXIT => emit_action(TrayAction::Exit),
                _ => {}
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wp, lp) },
    }
}

fn tray_loop(shared: Arc<TrayShared>) {
    unsafe {
        let tid = GetCurrentThreadId();
        shared.thread_id.store(tid, Ordering::Release);
        let mut msg = MSG::default();
        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);

        let instance = GetModuleHandleW(null());
        let class = wide(&format!("PCC_TrayWindow_{tid}"));
        let wc = WNDCLASSW {
            lpfnWndProc: Some(tray_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            shared.thread_id.store(0, Ordering::Release);
            return;
        }
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            wide("PCC Tray").as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            UnregisterClassW(class.as_ptr(), instance);
            shared.thread_id.store(0, Ordering::Release);
            return;
        }

        shared.hwnd.store(hwnd as isize, Ordering::Release);
        let (icon, owns_icon) = load_tray_icon();
        let wake_msg = RegisterWindowMessageW(wide("PCC_WAKE_MAIN_WINDOW").as_ptr());
        let taskbar_msg = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());

        CTX.with(|cell| {
            *cell.borrow_mut() = Some(TrayCtx {
                shared: shared.clone(),
                icon,
                owns_icon,
                wake_msg,
                taskbar_msg,
            });
        });

        add_tray_icon(hwnd, icon);
        let _ = RegisterHotKey(hwnd, HOTKEY_F12, 0, VK_F12);

        while !shared.stopping.load(Ordering::Acquire) && GetMessageW(&mut msg, null_mut(), 0, 0) > 0
        {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = UnregisterHotKey(hwnd, HOTKEY_F12);
        shared.hwnd.store(0, Ordering::Release);
        remove_tray_icon(hwnd);
        DestroyWindow(hwnd);
        UnregisterClassW(class.as_ptr(), instance);
        CTX.with(|cell| {
            if let Some(ctx) = cell.borrow_mut().take() {
                if ctx.owns_icon && !ctx.icon.is_null() {
                    DestroyIcon(ctx.icon);
                }
            }
        });
        shared.thread_id.store(0, Ordering::Release);
    }
}
