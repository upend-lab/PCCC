pub mod hooks;
pub mod native_mouse;

use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, SetCursorPos, SetProcessDPIAware,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_XBUTTONDOWN, WM_XBUTTONUP,
};

pub const PANIC_VK: u32 = 0x51; // Q
pub const PANIC_VK_ALT: u32 = 0x7B; // F12
pub const VK_CONTROL: u32 = 0x11;
pub const VK_MENU: u32 = 0x12;
pub const WHEEL_DELTA: i32 = 120;

pub const PROTECTED_VKS: &[u32] = &[
    0x11, 0x12, // CONTROL / MENU(Alt)
    0x5B, 0x5C, // LWIN / RWIN
    0x1B,       // ESCAPE
    0xA2, 0xA3, 0xA4, 0xA5, // L/R CTRL, L/R ALT
    0x2C, 0x2D, 0x2E, // PRINTSCREEN / INSERT / DELETE
    0x7B,       // F12
    0x5D,       // APPS
];

pub fn vk_to_name(vk: u32) -> String {
    match vk {
        0x08 => "BACKSPACE".into(),
        0x09 => "TAB".into(),
        0x0D => "ENTER".into(),
        0x10 => "SHIFT".into(),
        0x11 => "CTRL".into(),
        0x12 => "ALT".into(),
        0x14 => "CAPSLOCK".into(),
        0x1B => "ESC".into(),
        0x20 => "SPACE".into(),
        0x21 => "PAGEUP".into(),
        0x22 => "PAGEDOWN".into(),
        0x23 => "END".into(),
        0x24 => "HOME".into(),
        0x25 => "LEFT".into(),
        0x26 => "UP".into(),
        0x27 => "RIGHT".into(),
        0x28 => "DOWN".into(),
        0x2D => "INSERT".into(),
        0x2E => "DELETE".into(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0xA0 => "LSHIFT".into(),
        0xA1 => "RSHIFT".into(),
        0xA2 => "LCTRL".into(),
        0xA3 => "RCTRL".into(),
        0xA4 => "LALT".into(),
        0xA5 => "RALT".into(),
        0x41..=0x5A => String::from((vk as u8) as char),
        0x30..=0x39 => String::from((vk as u8) as char),
        _ => format!("VK_{vk:02X}"),
    }
}

pub fn vk_for_name(name: &str) -> Option<u32> {
    let up = name.trim().to_ascii_uppercase();
    if up.len() == 1 {
        let b = up.as_bytes()[0];
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            return Some(b as u32);
        }
    }
    if let Some(rest) = up.strip_prefix('F') {
        if let Ok(n) = rest.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + n - 1);
            }
        }
    }
    match up.as_str() {
        "BACKSPACE" => Some(0x08),
        "TAB" => Some(0x09),
        "ENTER" | "RETURN" => Some(0x0D),
        "SHIFT" => Some(0x10),
        "CTRL" | "CONTROL" => Some(0x11),
        "ALT" => Some(0x12),
        "CAPSLOCK" | "CAPS_LOCK" | "CAPITAL" => Some(0x14),
        "ESC" | "ESCAPE" => Some(0x1B),
        "SPACE" => Some(0x20),
        "PAGEUP" | "PRIOR" => Some(0x21),
        "PAGEDOWN" | "NEXT" => Some(0x22),
        "END" => Some(0x23),
        "HOME" => Some(0x24),
        "LEFT" => Some(0x25),
        "UP" => Some(0x26),
        "RIGHT" => Some(0x27),
        "DOWN" => Some(0x28),
        "INSERT" => Some(0x2D),
        "DELETE" => Some(0x2E),
        "LSHIFT" | "SHIFT_L" => Some(0xA0),
        "RSHIFT" | "SHIFT_R" => Some(0xA1),
        "LCTRL" | "CONTROL_L" => Some(0xA2),
        "RCTRL" | "CONTROL_R" => Some(0xA3),
        "LALT" | "ALT_L" => Some(0xA4),
        "RALT" | "ALT_R" => Some(0xA5),
        _ => None,
    }
}

pub fn mouse_button_name(w_param: u32, mouse_data: u32) -> Option<&'static str> {
    match w_param {
        WM_LBUTTONDOWN | WM_LBUTTONUP => Some("MOUSE_LEFT"),
        WM_RBUTTONDOWN | WM_RBUTTONUP => Some("MOUSE_RIGHT"),
        WM_MBUTTONDOWN | WM_MBUTTONUP => Some("MOUSE_MIDDLE"),
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            if ((mouse_data >> 16) & 0xFFFF) == 1 {
                Some("MOUSE_4")
            } else {
                Some("MOUSE_5")
            }
        }
        _ => None,
    }
}

pub fn wheel_delta(mouse_data: u32) -> i32 {
    ((mouse_data >> 16) & 0xFFFF) as i16 as i32
}

pub fn is_mouse_down(w_param: u32) -> bool {
    matches!(
        w_param,
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
    )
}

pub fn enable_dpi_awareness() {
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok() {
            return;
        }
        let _ = SetProcessDPIAware();
    }
}

pub fn attach_parent_console_if_needed() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

pub fn is_key_down_async(vk: u32) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

pub fn panic_modifiers_down() -> bool {
    let ctrl = [VK_CONTROL, 0xA2, 0xA3].into_iter().any(is_key_down_async);
    let alt = [VK_MENU, 0xA4, 0xA5].into_iter().any(is_key_down_async);
    ctrl && alt
}

pub fn is_window_valid(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    unsafe { IsWindow(Some(HWND(hwnd_raw as *mut _))).as_bool() }
}

pub fn is_foreground_hwnd(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    unsafe { GetForegroundWindow().0 as isize == hwnd_raw }
}

pub fn set_cursor_pos(x: i32, y: i32) -> bool {
    unsafe { SetCursorPos(x, y).is_ok() }
}

pub fn mirror_client_geometry(hwnd_raw: isize) -> Option<(i32, i32, i32, i32)> {
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        if GetClientRect(hwnd, &mut rect).is_err() {
            return None;
        }
        let mut origin = POINT { x: 0, y: 0 };
        if !ClientToScreen(hwnd, &mut origin).as_bool() {
            return None;
        }
        Some((origin.x, origin.y, rect.right, rect.bottom))
    }
}

pub fn find_mirror_hwnd(title: &str, expected_pid: u32) -> Option<isize> {
    if title.is_empty() || expected_pid == 0 {
        return None;
    }
    struct Search<'a> {
        title: &'a str,
        pid: u32,
        found: Option<isize>,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam.0 as *mut Search<'_>);
        let len = GetWindowTextLengthW(hwnd);
        if len > 0 {
            let mut buf = vec![0u16; len as usize + 1];
            let copied = GetWindowTextW(hwnd, &mut buf);
            if copied > 0 {
                let text = String::from_utf16_lossy(&buf[..copied as usize]);
                if text == search.title && IsWindowVisible(hwnd).as_bool() {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    if pid == search.pid {
                        search.found = Some(hwnd.0 as isize);
                        return BOOL(0);
                    }
                }
            }
        }
        BOOL(1)
    }

    let mut search = Search {
        title,
        pid: expected_pid,
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut search as *mut _ as isize));
    }
    search.found
}
