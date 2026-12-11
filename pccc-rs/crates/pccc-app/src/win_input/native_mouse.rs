use std::cell::RefCell;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTHEADER, RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ClipCursor, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClipCursor, GetForegroundWindow,
    GetWindowThreadProcessId, RegisterClassW, ShowCursor, UnregisterClassW, HWND_MESSAGE,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_INPUT, WNDCLASSW,
};

const MOUSE_MOVE_ABSOLUTE: u16 = 0x01;

pub const WM_CAPTURE_UPDATE: u32 = 0x8000 + 23;

pub struct NativeMouseShared {
    pub relative_mode: AtomicBool,
    pub captured: AtomicBool,
    pub has_clip: AtomicBool,
}

impl Default for NativeMouseShared {
    fn default() -> Self {
        Self {
            relative_mode: AtomicBool::new(true),
            captured: AtomicBool::new(false),
            has_clip: AtomicBool::new(false),
        }
    }
}

thread_local! {
    static RAW_CALLBACK: RefCell<Option<Box<dyn FnMut(i32, i32)>>> = const { RefCell::new(None) };
    static RAW_SHARED: RefCell<Option<Arc<NativeMouseShared>>> = const { RefCell::new(None) };
}

fn rect_tuple(r: &RECT) -> (i32, i32, i32, i32) {
    (r.left, r.top, r.right, r.bottom)
}

pub struct NativeMouse {
    hwnd: HWND,
    registered: bool,
    target_thread: u32,
    hide_count: i32,
    old_clip: Option<RECT>,
    clip_rect: Option<RECT>,
    owner_thread: u32,
    instance: HINSTANCE,
    class_name: Vec<u16>,
    atom: u16,
    shared: Arc<NativeMouseShared>,
}

impl NativeMouse {
    pub fn open(
        shared: Arc<NativeMouseShared>,
        on_move: impl FnMut(i32, i32) + 'static,
    ) -> Result<Self, String> {
        let owner_thread = unsafe { GetCurrentThreadId() };
        let module = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("{e}"))?;
        let instance = HINSTANCE(module.0);
        let class_str = format!("USBMapperRawMouse_{owner_thread}_{:?}", Arc::as_ptr(&shared));
        let class_name: Vec<u16> = class_str.encode_utf16().chain(std::iter::once(0)).collect();

        RAW_CALLBACK.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(on_move));
        });
        RAW_SHARED.with(|cell| {
            *cell.borrow_mut() = Some(Arc::clone(&shared));
        });

        let wc = WNDCLASSW {
            lpfnWndProc: Some(raw_wnd_proc),
            hInstance: instance,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let atom = unsafe { RegisterClassW(&wc) };
        if atom == 0 {
            let err = windows::core::Error::from_win32();
            Self::clear_tls();
            return Err(format!("RegisterClassW failed: {err}"));
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|e| {
            unsafe {
                let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), Some(instance));
            }
            Self::clear_tls();
            format!("CreateWindowExW failed: {e}")
        })?;

        let device = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        };
        if let Err(err) =
            unsafe { RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) }
        {
            unsafe {
                let _ = DestroyWindow(hwnd);
                let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), Some(instance));
            }
            Self::clear_tls();
            return Err(format!("RegisterRawInputDevices failed: {err}"));
        }

        Ok(Self {
            hwnd,
            registered: true,
            target_thread: 0,
            hide_count: 0,
            old_clip: None,
            clip_rect: None,
            owner_thread,
            instance,
            class_name,
            atom,
            shared,
        })
    }

    fn clear_tls() {
        RAW_CALLBACK.with(|cell| {
            *cell.borrow_mut() = None;
        });
        RAW_SHARED.with(|cell| {
            *cell.borrow_mut() = None;
        });
    }

    pub fn capture(&mut self, hwnd_raw: isize, geometry: Option<(i32, i32, i32, i32)>) -> bool {
        if self.shared.captured.load(Ordering::SeqCst) {
            let Some((x, y, w, h)) = geometry else {
                return false;
            };
            let updated = RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            };
            if self
                .clip_rect
                .as_ref()
                .is_some_and(|c| rect_tuple(c) == rect_tuple(&updated))
            {
                return true;
            }
            if unsafe { ClipCursor(Some(&updated)) }.is_err() {
                return false;
            }
            self.clip_rect = Some(updated);
            self.shared.has_clip.store(true, Ordering::SeqCst);
            return true;
        }

        if self.clip_rect.is_some() {
            self.release();
            if self.clip_rect.is_some() {
                return false;
            }
        }

        let Some((x, y, w, h)) = geometry else {
            return false;
        };
        if hwnd_raw == 0 {
            return false;
        }
        let hwnd = HWND(hwnd_raw as *mut _);
        unsafe {
            if GetForegroundWindow() != hwnd {
                return false;
            }
            let thread = GetWindowThreadProcessId(hwnd, None);
            if thread == 0
                || (thread != self.owner_thread
                    && !AttachThreadInput(self.owner_thread, thread, true).as_bool())
            {
                return false;
            }
            self.target_thread = thread;

            let mut hid = false;
            for _ in 0..32 {
                self.hide_count += 1;
                if ShowCursor(false) < 0 {
                    hid = true;
                    break;
                }
            }
            if !hid {
                self.release();
                return false;
            }

            let mut old = RECT::default();
            if GetClipCursor(&mut old).is_err() {
                self.release();
                return false;
            }
            self.old_clip = Some(old);
            let clip = RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            };
            if ClipCursor(Some(&clip)).is_err() {
                self.release();
                return false;
            }
            self.clip_rect = Some(clip);
            self.shared.has_clip.store(true, Ordering::SeqCst);
            self.shared.captured.store(true, Ordering::SeqCst);
            true
        }
    }

    pub fn release(&mut self) {
        unsafe {
            if let Some(owned) = self.clip_rect {
                let mut current = RECT::default();
                if GetClipCursor(&mut current).is_ok() {
                    let changed = rect_tuple(&current) != rect_tuple(&owned);
                    let restored = changed
                        || ClipCursor(self.old_clip.as_ref().map(|r| r as *const RECT)).is_ok();
                    if restored {
                        self.clip_rect = None;
                        self.old_clip = None;
                        self.shared.has_clip.store(false, Ordering::SeqCst);
                    }
                }
            }
            for _ in 0..self.hide_count {
                ShowCursor(true);
            }
            self.hide_count = 0;
            if self.target_thread != 0 && self.target_thread != self.owner_thread {
                let _ = AttachThreadInput(self.owner_thread, self.target_thread, false);
            }
            self.target_thread = 0;
            self.shared.captured.store(false, Ordering::SeqCst);
        }
    }

    pub fn close(mut self) {
        for _ in 0..3 {
            self.release();
            if self.clip_rect.is_none() {
                break;
            }
        }
        unsafe {
            if self.registered {
                let device = RAWINPUTDEVICE {
                    usUsagePage: 1,
                    usUsage: 2,
                    dwFlags: RIDEV_REMOVE,
                    hwndTarget: HWND::default(),
                };
                let _ = RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32);
                self.registered = false;
            }
            if !self.hwnd.is_invalid() && !self.hwnd.0.is_null() {
                let _ = DestroyWindow(self.hwnd);
                self.hwnd = HWND::default();
            }
            if self.atom != 0 {
                let _ = UnregisterClassW(PCWSTR(self.class_name.as_ptr()), Some(self.instance));
                self.atom = 0;
            }
        }
        Self::clear_tls();
    }
}

unsafe extern "system" fn raw_wnd_proc(
    hwnd: HWND,
    msg: u32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if msg == WM_INPUT {
        let raw_size = size_of::<RAWINPUT>() as u32;
        let header_size = size_of::<RAWINPUTHEADER>() as u32;
        let mut read_size = raw_size;
        let mut raw = RAWINPUT::default();
        let read = GetRawInputData(
            HRAWINPUT(l_param.0 as *mut _),
            RID_INPUT,
            Some(&mut raw as *mut RAWINPUT as *mut _),
            &mut read_size,
            header_size,
        );
        if read == raw_size && raw.header.dwSize == read && raw.header.dwType == RIM_TYPEMOUSE.0 {
            let relative = (raw.data.mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE as u16) == 0;
            RAW_SHARED.with(|cell| {
                if let Some(ref shared) = *cell.borrow() {
                    shared.relative_mode.store(relative, Ordering::SeqCst);
                }
            });
            let dx = raw.data.mouse.lLastX;
            let dy = raw.data.mouse.lLastY;
            if relative && (dx != 0 || dy != 0) {
                RAW_CALLBACK.with(|cell| {
                    if let Some(ref mut cb) = *cell.borrow_mut() {
                        cb(dx, dy);
                    }
                });
            }
        }
    }
    DefWindowProcW(hwnd, msg, w_param, l_param)
}
