use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Arc;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostThreadMessageW, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_QUIT,
};

use super::native_mouse::{NativeMouse, NativeMouseShared, WM_CAPTURE_UPDATE};

pub trait HookHandler: Send + Sync + 'static {
    fn on_keyboard(&self, n_code: i32, w_param: u32, vk: u32) -> isize;
    fn on_mouse(&self, n_code: i32, w_param: u32, pt: (i32, i32), mouse_data: u32) -> isize;
    fn on_raw_mouse(&self, dx: i32, dy: i32);
    fn apply_mouse_capture(&self, native: &mut NativeMouse);
    fn on_hook_installed(&self, raw_ready: bool);
    fn on_hook_failed(&self, err_msg: &str);
    fn on_hook_cleanup(&self);
    fn log(&self, msg: &str);
}

thread_local! {
    static HOOK_HANDLER: RefCell<Option<Arc<dyn HookHandler>>> = const { RefCell::new(None) };
    static HOOK_HANDLES: RefCell<(isize, isize)> = const { RefCell::new((0, 0)) };
}

pub struct HookController {
    pub keyboard_hook: AtomicIsize,
    pub mouse_hook: AtomicIsize,
    pub hook_thread_id: AtomicU32,
    pub hooks_failed: AtomicBool,
    pub native_shared: Arc<NativeMouseShared>,
}

impl Default for HookController {
    fn default() -> Self {
        Self::new()
    }
}

impl HookController {
    pub fn new() -> Self {
        Self {
            keyboard_hook: AtomicIsize::new(0),
            mouse_hook: AtomicIsize::new(0),
            hook_thread_id: AtomicU32::new(0),
            hooks_failed: AtomicBool::new(false),
            native_shared: Arc::new(NativeMouseShared::default()),
        }
    }

    pub fn unhook_all(&self) {
        let kh = self.keyboard_hook.swap(0, Ordering::SeqCst);
        if kh != 0 {
            unsafe {
                let _ = UnhookWindowsHookEx(HHOOK(kh as *mut _));
            }
        }
        let mh = self.mouse_hook.swap(0, Ordering::SeqCst);
        if mh != 0 {
            unsafe {
                let _ = UnhookWindowsHookEx(HHOOK(mh as *mut _));
            }
        }
    }

    pub fn post_capture_update(&self) -> bool {
        let tid = self.hook_thread_id.load(Ordering::SeqCst);
        if tid == 0 {
            return false;
        }
        unsafe { PostThreadMessageW(tid, WM_CAPTURE_UPDATE, WPARAM(0), LPARAM(0)).is_ok() }
    }

    pub fn post_quit(&self) {
        let tid = self.hook_thread_id.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn run_loop(&self, stop: Arc<AtomicBool>, handler: Arc<dyn HookHandler>) {
        let tid = unsafe { GetCurrentThreadId() };
        self.hook_thread_id.store(tid, Ordering::SeqCst);

        let h_raw = Arc::clone(&handler);
        let mut native = match NativeMouse::open(Arc::clone(&self.native_shared), move |dx, dy| {
            h_raw.on_raw_mouse(dx, dy);
        }) {
            Ok(nm) => {
                handler.log("原始鼠标输入已开启：独立相对位移，无逐次回中");
                handler.on_hook_installed(true);
                Some(nm)
            }
            Err(err) => {
                handler.log(&format!("原始鼠标输入初始化失败，使用兼容模式：{err}"));
                handler.on_hook_installed(false);
                None
            }
        };

        HOOK_HANDLER.with(|cell| {
            *cell.borrow_mut() = Some(Arc::clone(&handler));
        });

        let module = unsafe { GetModuleHandleW(None) }.ok();
        let hinst = module.map(|m| HINSTANCE(m.0));
        let k_hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hinst, 0) };
        let m_hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hinst, 0) };

        let (k_raw, m_raw) = match (k_hook, m_hook) {
            (Ok(kh), Ok(mh)) => {
                let kh_raw = kh.0 as isize;
                let mh_raw = mh.0 as isize;
                self.keyboard_hook.store(kh_raw, Ordering::SeqCst);
                self.mouse_hook.store(mh_raw, Ordering::SeqCst);
                HOOK_HANDLES.with(|cell| {
                    *cell.borrow_mut() = (kh_raw, mh_raw);
                });
                handler.log("Windows 输入钩子已安装（键盘 + 鼠标）");
                (kh_raw, mh_raw)
            }
            (k_res, m_res) => {
                if let Ok(kh) = k_res {
                    unsafe {
                        let _ = UnhookWindowsHookEx(kh);
                    }
                }
                if let Ok(mh) = m_res {
                    unsafe {
                        let _ = UnhookWindowsHookEx(mh);
                    }
                }
                let err = windows::core::Error::from_win32();
                self.hooks_failed.store(true, Ordering::SeqCst);
                stop.store(true, Ordering::SeqCst);
                handler.on_hook_failed(&format!("安装 Windows 输入钩子失败（{err}）"));
                (0, 0)
            }
        };

        let mut msg = MSG::default();
        while !stop.load(Ordering::SeqCst) {
            let res = unsafe { GetMessageW(&mut msg, Some(HWND::default()), 0, 0) };
            if res.0 <= 0 {
                break;
            }
            if msg.message == WM_CAPTURE_UPDATE {
                if let Some(ref mut nm) = native {
                    handler.apply_mouse_capture(nm);
                }
                continue;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        if let Some(nm) = native.take() {
            nm.close();
        }
        if k_raw != 0 {
            let _ = self.keyboard_hook.compare_exchange(
                k_raw,
                0,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
            unsafe {
                let _ = UnhookWindowsHookEx(HHOOK(k_raw as *mut _));
            }
        }
        if m_raw != 0 {
            let _ = self.mouse_hook.compare_exchange(
                m_raw,
                0,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
            unsafe {
                let _ = UnhookWindowsHookEx(HHOOK(m_raw as *mut _));
            }
        }
        let _ = self
            .hook_thread_id
            .compare_exchange(tid, 0, Ordering::SeqCst, Ordering::SeqCst);

        HOOK_HANDLES.with(|cell| {
            *cell.borrow_mut() = (0, 0);
        });
        HOOK_HANDLER.with(|cell| {
            *cell.borrow_mut() = None;
        });
        handler.on_hook_cleanup();
    }
}

unsafe extern "system" fn keyboard_proc(n_code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    let kh = HOOK_HANDLES.with(|cell| cell.borrow().0);
    if n_code < 0 {
        return CallNextHookEx(Some(HHOOK(kh as *mut _)), n_code, w_param, l_param);
    }
    let kbd = &*(l_param.0 as *const KBDLLHOOKSTRUCT);
    let decision = HOOK_HANDLER.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|h| h.on_keyboard(n_code, w_param.0 as u32, kbd.vkCode))
    });
    match decision {
        Some(val) if val >= 0 => LRESULT(val),
        _ => CallNextHookEx(Some(HHOOK(kh as *mut _)), n_code, w_param, l_param),
    }
}

unsafe extern "system" fn mouse_proc(n_code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    let mh = HOOK_HANDLES.with(|cell| cell.borrow().1);
    if n_code < 0 {
        return CallNextHookEx(Some(HHOOK(mh as *mut _)), n_code, w_param, l_param);
    }
    let ms = &*(l_param.0 as *const MSLLHOOKSTRUCT);
    let decision = HOOK_HANDLER.with(|cell| {
        cell.borrow().as_ref().map(|h| {
            h.on_mouse(
                n_code,
                w_param.0 as u32,
                (ms.pt.x, ms.pt.y),
                ms.mouseData,
            )
        })
    });
    match decision {
        Some(val) if val >= 0 => LRESULT(val),
        _ => CallNextHookEx(Some(HHOOK(mh as *mut _)), n_code, w_param, l_param),
    }
}
