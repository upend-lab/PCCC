//! Click-through translucent Win32 keybind HUD & LOL-style click marker overlay over the mirror window.
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, Ordering},
    },
    thread,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{
        ANTIALIASED_QUALITY, BeginPaint, BitBlt, CLIP_DEFAULT_PRECIS, CreateCompatibleBitmap,
        CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DEFAULT_CHARSET,
        DEFAULT_PITCH, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW,
        Ellipse, EndPaint, FF_DONTCARE, FW_BOLD, FillRect, GetStockObject, HDC, InvalidateRect,
        LineTo, MoveToEx, NULL_BRUSH, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, RoundRect,
        SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, UpdateWindow,
    },
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GW_HWNDPREV, GWL_EXSTYLE,
        GetMessageW, GetWindow, GetWindowLongW, HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOP,
        HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, KillTimer, LWA_ALPHA, LWA_COLORKEY,
        MA_NOACTIVATE, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, RegisterClassW, SW_HIDE,
        SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetTimer,
        SetWindowPos, ShowWindow, TranslateMessage, UnregisterClassW, WM_ERASEBKGND,
        WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT, WM_QUIT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    },
};

use crate::{
    coordinate::CoordinateMapper,
    editor_model::joystick_geometry,
    input::{ClickCueKind, OverlayCue},
    profile::{HoldMode, Profile},
    win_input::client_geometry,
};

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

const COLORKEY: COLORREF = rgb(1, 2, 3);
const BADGE_BG: COLORREF = rgb(16, 22, 34);
const TEXT_WHITE: COLORREF = rgb(245, 248, 255);
const COLOR_BLUE: COLORREF = rgb(59, 130, 246);
const COLOR_GREEN: COLORREF = rgb(20, 184, 134);
const COLOR_NEON_GREEN: COLORREF = rgb(45, 245, 155);
const COLOR_RED: COLORREF = rgb(239, 68, 68);
const COLOR_ATTACK: COLORREF = rgb(255, 108, 82);
const COLOR_CYAN: COLORREF = rgb(56, 189, 248);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn display_key(key: &str) -> String {
    match key {
        "MOUSE_LEFT" => "左键".into(),
        "MOUSE_RIGHT" => "右键".into(),
        "MOUSE_MIDDLE" => "中键".into(),
        "MOUSE_4" => "侧4".into(),
        "MOUSE_5" => "侧5".into(),
        "MOUSE_WHEEL_UP" => "滚↑".into(),
        "MOUSE_WHEEL_DOWN" => "滚↓".into(),
        "SPACE" => "空格".into(),
        "LSHIFT" | "RSHIFT" | "SHIFT" => "Shift".into(),
        _ => key.to_owned(),
    }
}

#[derive(Clone, Copy)]
struct ClickPulse {
    pos: [f64; 2],
    kind: ClickCueKind,
    started: Instant,
}

impl ClickPulse {
    fn duration_secs(self) -> f64 {
        match self.kind {
            ClickCueKind::Move => 0.42,
            ClickCueKind::Attack => 0.28,
            ClickCueKind::Touch => 0.26,
        }
    }
}

struct OverlayData {
    profile: Profile,
    geometry: Option<CoordinateMapper>,
    pulses: Vec<ClickPulse>,
    active_joystick: Option<[f64; 2]>,
    radial_finger: Option<[f64; 2]>,
    version: u64,
}

struct OverlayShared {
    enabled: AtomicBool,
    click_markers: AtomicBool,
    opacity: AtomicU8,
    stopping: AtomicBool,
    mirror: AtomicIsize,
    thread_id: AtomicU32,
    data: Mutex<OverlayData>,
}

pub struct KeyOverlay {
    shared: Arc<OverlayShared>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

impl KeyOverlay {
    pub fn new(profile: Profile, enabled: bool, click_markers: bool, opacity: f32) -> Self {
        let alpha = (opacity.clamp(0.3, 1.0) * 255.0).round() as u8;
        let shared = Arc::new(OverlayShared {
            enabled: AtomicBool::new(enabled),
            click_markers: AtomicBool::new(click_markers),
            opacity: AtomicU8::new(alpha),
            stopping: AtomicBool::new(false),
            mirror: AtomicIsize::new(0),
            thread_id: AtomicU32::new(0),
            data: Mutex::new(OverlayData {
                profile,
                geometry: None,
                pulses: Vec::new(),
                active_joystick: None,
                radial_finger: None,
                version: 1,
            }),
        });
        let bg = shared.clone();
        let worker = thread::Builder::new()
            .name("key-overlay".into())
            .spawn(move || overlay_loop(bg))
            .ok();
        Self {
            shared,
            worker: Mutex::new(worker),
        }
    }

    pub fn opacity(&self) -> f32 {
        self.shared.opacity.load(Ordering::Acquire) as f32 / 255.0
    }

    pub fn set_opacity(&self, opacity: f32) {
        let alpha = (opacity.clamp(0.3, 1.0) * 255.0).round() as u8;
        self.shared.opacity.store(alpha, Ordering::Release);
    }

    pub fn is_enabled(&self) -> bool {
        self.shared.enabled.load(Ordering::Acquire)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.shared.enabled.store(enabled, Ordering::Release);
        if let Ok(mut data) = self.shared.data.lock() {
            data.version = data.version.wrapping_add(1);
        }
    }

    pub fn click_markers_enabled(&self) -> bool {
        self.shared.click_markers.load(Ordering::Acquire)
    }

    pub fn set_click_markers(&self, enabled: bool) {
        self.shared.click_markers.store(enabled, Ordering::Release);
        if let Ok(mut data) = self.shared.data.lock() {
            if !enabled {
                data.pulses.clear();
            }
            data.version = data.version.wrapping_add(1);
        }
    }

    pub fn push_cue(&self, cue: OverlayCue) {
        if let Ok(mut data) = self.shared.data.lock() {
            match cue {
                OverlayCue::Click { pos, kind } => {
                    if !self.shared.click_markers.load(Ordering::Acquire) {
                        return;
                    }
                    let now = Instant::now();
                    data.pulses
                        .retain(|p| now.duration_since(p.started).as_secs_f64() < p.duration_secs());
                    if data.pulses.len() >= 12 {
                        data.pulses.remove(0);
                    }
                    data.pulses.push(ClickPulse {
                        pos,
                        kind,
                        started: now,
                    });
                    data.version = data.version.wrapping_add(1);
                }
                OverlayCue::Joystick(pos) => {
                    if data.active_joystick != pos {
                        data.active_joystick = pos;
                        data.version = data.version.wrapping_add(1);
                    }
                }
                OverlayCue::RadialFinger(pos) => {
                    data.radial_finger = pos;
                    data.version = data.version.wrapping_add(1);
                }
            }
        }
    }

    pub fn set_mirror(&self, hwnd: isize) {
        self.shared.mirror.store(hwnd, Ordering::Release);
    }

    pub fn set_profile(&self, profile: Profile) {
        if let Ok(mut data) = self.shared.data.lock() {
            data.profile = profile;
            data.active_joystick = None;
            data.radial_finger = None;
            data.pulses.clear();
            data.version = data.version.wrapping_add(1);
        }
    }

    pub fn set_geometry(&self, geometry: Option<CoordinateMapper>) {
        if let Ok(mut data) = self.shared.data.lock() {
            data.geometry = geometry;
            data.version = data.version.wrapping_add(1);
        }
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

impl Drop for KeyOverlay {
    fn drop(&mut self) {
        self.stop();
    }
}

struct OverlayCtx {
    shared: Arc<OverlayShared>,
    visible: bool,
    was_topmost: bool,
    last_rect: [i32; 4],
    last_version: u64,
    last_opacity: u8,
    had_pulses: bool,
}

thread_local! {
    static CTX: RefCell<Option<OverlayCtx>> = const { RefCell::new(None) };
}

fn target_rect(mirror: isize, geometry: Option<&CoordinateMapper>) -> Option<[i32; 4]> {
    if mirror == 0 {
        return None;
    }
    unsafe {
        let hwnd = mirror as HWND;
        if IsWindow(hwnd) == 0 || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return None;
        }
    }
    let [cx, cy, cw, ch] = client_geometry(mirror)?;
    if cw < 40 || ch < 40 {
        return None;
    }
    if let Some(mapper) = geometry {
        if let Ok([l, t, w, h]) = mapper.content_rect(cw as f64, ch as f64) {
            let sw = w.round() as i32;
            let sh = h.round() as i32;
            if sw >= 40 && sh >= 40 {
                return Some([cx + l.round() as i32, cy + t.round() as i32, sw, sh]);
            }
        }
    }
    Some([cx, cy, cw, ch])
}

unsafe fn draw_pill(
    hdc: HDC,
    cx: i32,
    cy: i32,
    label: &str,
    border: COLORREF,
    scale: f64,
    circle_if_short: bool,
) {
    let chars = label.chars().count();
    let has_cjk = label.chars().any(|c| c as u32 > 0x7f);
    let (half_w, half_h) = if circle_if_short && !has_cjk && chars <= 1 {
        let r = (13.0 * scale).round() as i32;
        (r, r)
    } else {
        let unit = if has_cjk { 11.5 } else { 7.5 };
        let w = ((chars as f64 * unit + 12.0) * scale).round() as i32;
        let h = (23.0 * scale).round() as i32;
        ((w / 2).max((13.0 * scale).round() as i32), h / 2)
    };

    unsafe {
        let pen = CreatePen(PS_SOLID as i32, (2.0 * scale).round().max(1.0) as i32, border);
        let brush = CreateSolidBrush(BADGE_BG);
        let old_pen = SelectObject(hdc, pen);
        let old_brush = SelectObject(hdc, brush);

        if circle_if_short && !has_cjk && chars <= 1 {
            Ellipse(hdc, cx - half_w, cy - half_h, cx + half_w, cy + half_h);
        } else {
            let corner = (half_h * 2).min((22.0 * scale).round() as i32);
            RoundRect(
                hdc,
                cx - half_w,
                cy - half_h,
                cx + half_w,
                cy + half_h,
                corner,
                corner,
            );
        }

        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(pen);
        DeleteObject(brush);

        let mut text_rect = RECT {
            left: cx - half_w,
            top: cy - half_h,
            right: cx + half_w,
            bottom: cy + half_h,
        };
        let mut wide_text: Vec<u16> = label.encode_utf16().collect();
        DrawTextW(
            hdc,
            wide_text.as_mut_ptr(),
            wide_text.len() as i32,
            &mut text_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }
}

unsafe fn draw_ring(hdc: HDC, cx: i32, cy: i32, rx: i32, ry: i32, color: COLORREF, width: i32) {
    unsafe {
        let pen = CreatePen(PS_SOLID as i32, width.max(1), color);
        let old_pen = SelectObject(hdc, pen);
        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH as i32));
        Ellipse(hdc, cx - rx, cy - ry, cx + rx, cy + ry);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(pen);
    }
}

unsafe fn draw_dot(hdc: HDC, cx: i32, cy: i32, r: i32, fill: COLORREF, border: COLORREF, bw: i32) {
    unsafe {
        let pen = CreatePen(PS_SOLID as i32, bw.max(1), border);
        let brush = CreateSolidBrush(fill);
        let old_pen = SelectObject(hdc, pen);
        let old_brush = SelectObject(hdc, brush);
        Ellipse(hdc, cx - r, cy - r, cx + r, cy + r);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(pen);
        DeleteObject(brush);
    }
}

unsafe fn draw_click_pulse(hdc: HDC, cx: i32, cy: i32, pulse: ClickPulse, now: Instant, scale: f64) {
    let elapsed = now.duration_since(pulse.started).as_secs_f64();
    let dur = pulse.duration_secs();
    if elapsed >= dur {
        return;
    }
    let t = (elapsed / dur).clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - t) * (1.0 - t);
    let stroke = if t < 0.65 {
        (2.2 * scale).round().max(2.0) as i32
    } else {
        (1.2 * scale).round().max(1.0) as i32
    };

    unsafe {
        match pulse.kind {
            ClickCueKind::Move => {
                // LOL-style expanding emerald ring + 4 inward-converging chevrons
                let ring_r = ((6.0 + 20.0 * ease) * scale).round() as i32;
                draw_ring(hdc, cx, cy, ring_r, ring_r, COLOR_NEON_GREEN, stroke);

                if t < 0.72 {
                    let dot_r = (3.5 * scale).round().max(2.0) as i32;
                    draw_dot(hdc, cx, cy, dot_r, COLOR_NEON_GREEN, TEXT_WHITE, 1);
                }

                if t < 0.85 {
                    let ct = (t / 0.85).clamp(0.0, 1.0);
                    let dist = ((23.0 - 16.5 * (1.0 - (1.0 - ct) * (1.0 - ct))) * scale).round() as i32;
                    let wing = (5.0 * scale).round().max(3.0) as i32;
                    let pen = CreatePen(PS_SOLID as i32, stroke, COLOR_NEON_GREEN);
                    let old_pen = SelectObject(hdc, pen);
                    // Top arrow pointing down
                    MoveToEx(hdc, cx - wing, cy - dist - wing, null_mut());
                    LineTo(hdc, cx, cy - dist);
                    LineTo(hdc, cx + wing, cy - dist - wing);
                    // Bottom arrow pointing up
                    MoveToEx(hdc, cx - wing, cy + dist + wing, null_mut());
                    LineTo(hdc, cx, cy + dist);
                    LineTo(hdc, cx + wing, cy + dist + wing);
                    // Left arrow pointing right
                    MoveToEx(hdc, cx - dist - wing, cy - wing, null_mut());
                    LineTo(hdc, cx - dist, cy);
                    LineTo(hdc, cx - dist - wing, cy + wing);
                    // Right arrow pointing left
                    MoveToEx(hdc, cx + dist + wing, cy - wing, null_mut());
                    LineTo(hdc, cx + dist, cy);
                    LineTo(hdc, cx + dist + wing, cy + wing);
                    SelectObject(hdc, old_pen);
                    DeleteObject(pen);
                }
            }
            ClickCueKind::Attack => {
                // Crimson-orange basic attack ripple + crisp cross ticks
                let ring_r = ((5.0 + 15.0 * ease) * scale).round() as i32;
                draw_ring(hdc, cx, cy, ring_r, ring_r, COLOR_ATTACK, stroke);
                if t < 0.70 {
                    let inner = (3.5 * scale).round().max(2.0) as i32;
                    let outer = (9.5 * scale).round().max(5.0) as i32;
                    let pen = CreatePen(PS_SOLID as i32, stroke, COLOR_ATTACK);
                    let old_pen = SelectObject(hdc, pen);
                    MoveToEx(hdc, cx - outer, cy, null_mut());
                    LineTo(hdc, cx - inner, cy);
                    MoveToEx(hdc, cx + inner, cy, null_mut());
                    LineTo(hdc, cx + outer, cy);
                    MoveToEx(hdc, cx, cy - outer, null_mut());
                    LineTo(hdc, cx, cy - inner);
                    MoveToEx(hdc, cx, cy + inner, null_mut());
                    LineTo(hdc, cx, cy + outer);
                    SelectObject(hdc, old_pen);
                    DeleteObject(pen);
                }
            }
            ClickCueKind::Touch => {
                // Direct UI finger touch cyan ripple
                let ring_r = ((5.0 + 13.0 * ease) * scale).round() as i32;
                draw_ring(hdc, cx, cy, ring_r, ring_r, COLOR_CYAN, stroke);
                if t < 0.65 {
                    let dot_r = (3.0 * scale).round().max(2.0) as i32;
                    draw_dot(hdc, cx, cy, dot_r, COLOR_CYAN, TEXT_WHITE, 1);
                }
            }
        }
    }
}

unsafe fn paint_overlay(
    hwnd: HWND,
    profile: &Profile,
    show_keys: bool,
    show_clicks: bool,
    active_joystick: Option<[f64; 2]>,
    radial_finger: Option<[f64; 2]>,
    pulses: &[ClickPulse],
    width: i32,
    height: i32,
) {
    if width <= 0 || height <= 0 {
        return;
    }
    let scale = (height as f64 / 540.0).clamp(0.75, 1.75);
    let to_px = |p: [f64; 2]| -> (i32, i32) {
        (
            (p[0].clamp(0.0, 1.0) * width as f64).round() as i32,
            (p[1].clamp(0.0, 1.0) * height as f64).round() as i32,
        )
    };

    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }
        let mem_dc = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, width, height);
        let old_bmp = SelectObject(mem_dc, bmp);

        // Fill with colorkey so background is 100% transparent.
        let bg_brush = CreateSolidBrush(COLORKEY);
        let full = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        FillRect(mem_dc, &full, bg_brush);
        DeleteObject(bg_brush);

        SetBkMode(mem_dc, TRANSPARENT as i32);
        SetTextColor(mem_dc, TEXT_WHITE);

        let ring_w = (2.0 * scale).round().max(1.0) as i32;

        if show_keys {
            let font_height = -((13.5 * scale).round() as i32);
            let font_face = wide("Microsoft YaHei UI");
            let font = CreateFontW(
                font_height,
                0,
                0,
                0,
                FW_BOLD as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                ANTIALIASED_QUALITY as u32,
                (DEFAULT_PITCH | FF_DONTCARE) as u32,
                font_face.as_ptr(),
            );
            let old_font = SelectObject(mem_dc, font);

            // MOBA static markers
            if let Some(moba) = profile.moba.as_ref().filter(|m| m.enabled) {
                let (jx, jy) = to_px(moba.joystick_center);
                let rx = (moba.joystick_radius[0] * width as f64).round() as i32;
                let ry = (moba.joystick_radius[1] * height as f64).round() as i32;
                draw_ring(mem_dc, jx, jy, rx, ry, COLOR_GREEN, ring_w);
                draw_pill(mem_dc, jx, jy, "右键移动", COLOR_GREEN, scale * 0.9, false);

                // Subtle non-blocking hero crosshair
                let (hx, hy) = to_px(moba.hero_center);
                let cr = (10.0 * scale).round() as i32;
                let arm = (15.0 * scale).round() as i32;
                draw_ring(mem_dc, hx, hy, cr, cr, COLOR_CYAN, ring_w);
                let pen = CreatePen(PS_SOLID as i32, ring_w, COLOR_CYAN);
                let old_pen = SelectObject(mem_dc, pen);
                MoveToEx(mem_dc, hx - arm, hy, null_mut());
                LineTo(mem_dc, hx - cr / 2, hy);
                MoveToEx(mem_dc, hx + cr / 2, hy, null_mut());
                LineTo(mem_dc, hx + arm, hy);
                MoveToEx(mem_dc, hx, hy - arm, null_mut());
                LineTo(mem_dc, hx, hy - cr / 2);
                MoveToEx(mem_dc, hx, hy + cr / 2, null_mut());
                LineTo(mem_dc, hx, hy + arm);
                SelectObject(mem_dc, old_pen);
                DeleteObject(pen);

                // Cancel cast zone
                let (cx, cy) = to_px(moba.cancel_point);
                draw_pill(mem_dc, cx, cy, "取消", COLOR_RED, scale * 0.85, false);
            }

            // Standard WASD joystick ring
            if let Some([x, y, rx, ry]) = joystick_geometry(profile) {
                let (jx, jy) = to_px([x, y]);
                let prx = (rx * width as f64).round() as i32;
                let pry = (ry * height as f64).round() as i32;
                draw_ring(mem_dc, jx, jy, prx, pry, COLOR_GREEN, ring_w);
                draw_pill(mem_dc, jx, jy, "WASD", COLOR_GREEN, scale * 0.85, false);
            }

            // Key bindings
            for (key, b) in &profile.bindings {
                let (px, py) = if b.kind == "joystick" {
                    to_px([b.to_x, b.to_y])
                } else {
                    to_px(b.position())
                };
                let border = if b.kind == "joystick" {
                    COLOR_GREEN
                } else if b.kind == "radial" {
                    COLOR_CYAN
                } else if b.kind == "hold" {
                    if b.hold_mode == HoldMode::Radial {
                        COLOR_CYAN
                    } else {
                        COLOR_RED
                    }
                } else {
                    COLOR_BLUE
                };
                let label = display_key(key);
                let badge_scale = if b.kind == "joystick" {
                    scale * 0.82
                } else {
                    scale
                };
                draw_pill(mem_dc, px, py, &label, border, badge_scale, true);
            }

            SelectObject(mem_dc, old_font);
            DeleteObject(font);
        }

        // Live virtual joystick thumb position indicator (instant touch-drop diagnostic!)
        if show_clicks {
            if let Some(joy_pos) = active_joystick {
                let center = profile
                    .moba
                    .as_ref()
                    .filter(|m| m.enabled)
                    .map(|m| m.joystick_center)
                    .or_else(|| joystick_geometry(profile).map(|[x, y, _, _]| [x, y]));
                let (tx, ty) = to_px(joy_pos);
                if let Some(c) = center {
                    let (cx, cy) = to_px(c);
                    let pen = CreatePen(PS_SOLID as i32, (2.5 * scale).round().max(2.0) as i32, COLOR_NEON_GREEN);
                    let old_pen = SelectObject(mem_dc, pen);
                    MoveToEx(mem_dc, cx, cy, null_mut());
                    LineTo(mem_dc, tx, ty);
                    SelectObject(mem_dc, old_pen);
                    DeleteObject(pen);
                }
                let thumb_r = (6.5 * scale).round().max(4.0) as i32;
                draw_dot(mem_dc, tx, ty, thumb_r, COLOR_NEON_GREEN, TEXT_WHITE, 2);
            }

            // LOL-style click markers
            let now = Instant::now();
            for pulse in pulses {
                let (px, py) = to_px(pulse.pos);
                draw_click_pulse(mem_dc, px, py, *pulse, now, scale);
            }
        }

        // This is the cursor itself, so it remains visible with key labels and pulses off.
        if let Some(pos) = radial_finger {
            let (x, y) = to_px(pos);
            let radius = (9.0 * scale).round() as i32;
            draw_ring(mem_dc, x, y, radius, radius, BADGE_BG, ring_w + 2);
            draw_ring(mem_dc, x, y, radius, radius, COLOR_CYAN, ring_w);
            draw_dot(mem_dc, x, y, (3.0 * scale).round() as i32, TEXT_WHITE, BADGE_BG, 1);
        }

        BitBlt(hdc, 0, 0, width, height, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(bmp);
        DeleteDC(mem_dc);
        EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match message {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        WM_TIMER => {
            enum TimerAction {
                None,
                Hide,
                Update {
                    mirror: isize,
                    rect: [i32; 4],
                    was_visible: bool,
                    was_topmost: bool,
                    rect_changed: bool,
                    repaint: bool,
                    new_opacity: Option<u8>,
                },
            }
            // Compute state and RELEASE the RefCell borrow completely before any Win32 call
            // that can synchronously dispatch WM_PAINT / WM_WINDOWPOSCHANGED!
            let action = CTX.with(|cell| {
                let Ok(mut borrow) = cell.try_borrow_mut() else {
                    return TimerAction::None;
                };
                let Some(ctx) = borrow.as_mut() else {
                    return TimerAction::None;
                };
                if ctx.shared.stopping.load(Ordering::Acquire) {
                    return TimerAction::None;
                }
                let show_keys = ctx.shared.enabled.load(Ordering::Acquire);
                let show_clicks = ctx.shared.click_markers.load(Ordering::Acquire);
                let active = show_keys || show_clicks;
                let mirror = ctx.shared.mirror.load(Ordering::Acquire);
                let opacity = ctx.shared.opacity.load(Ordering::Acquire);
                let (version, has_pulses, rect) = {
                    let mut data = ctx.shared.data.lock().unwrap();
                    let now = Instant::now();
                    data.pulses
                        .retain(|p| now.duration_since(p.started).as_secs_f64() < p.duration_secs());
                    let has_pulses = show_clicks && !data.pulses.is_empty();
                    let rect = if active || data.radial_finger.is_some() {
                        target_rect(mirror, data.geometry.as_ref())
                    } else {
                        None
                    };
                    (data.version, has_pulses, rect)
                };
                let Some(rect) = rect else {
                    let need_hide = ctx.visible;
                    ctx.visible = false;
                    ctx.had_pulses = false;
                    return if need_hide {
                        TimerAction::Hide
                    } else {
                        TimerAction::None
                    };
                };
                let size_changed = ctx.last_rect[2] != rect[2] || ctx.last_rect[3] != rect[3];
                let rect_changed = ctx.last_rect != rect;
                let was_visible = ctx.visible;
                let was_topmost = ctx.was_topmost;
                let repaint = !was_visible
                    || size_changed
                    || ctx.last_version != version
                    || has_pulses
                    || ctx.had_pulses;
                let new_opacity = (ctx.last_opacity != opacity).then_some(opacity);
                ctx.visible = true;
                ctx.last_rect = rect;
                ctx.last_version = version;
                ctx.last_opacity = opacity;
                ctx.had_pulses = has_pulses;
                TimerAction::Update {
                    mirror,
                    rect,
                    was_visible,
                    was_topmost,
                    rect_changed,
                    repaint,
                    new_opacity,
                }
            });

            match action {
                TimerAction::None => {}
                TimerAction::Hide => unsafe {
                    ShowWindow(hwnd, SW_HIDE);
                },
                TimerAction::Update {
                    mirror,
                    rect: [x, y, w, h],
                    was_visible,
                    was_topmost,
                    rect_changed,
                    repaint,
                    new_opacity,
                } => unsafe {
                    if let Some(alpha) = new_opacity {
                        SetLayeredWindowAttributes(hwnd, COLORKEY, alpha, LWA_COLORKEY | LWA_ALPHA);
                    }
                    let mirror_hwnd = mirror as HWND;
                    let mirror_topmost =
                        (GetWindowLongW(mirror_hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST) != 0;
                    if was_topmost && !mirror_topmost {
                        SetWindowPos(
                            hwnd,
                            HWND_NOTOPMOST,
                            x,
                            y,
                            w,
                            h,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                    }
                    let prev = GetWindow(mirror_hwnd, GW_HWNDPREV);
                    let already_above = !mirror_topmost && prev == hwnd;
                    if !was_visible || rect_changed || !already_above || was_topmost != mirror_topmost {
                        let (insert_after, mut flags) = if mirror_topmost {
                            (HWND_TOPMOST, SWP_NOACTIVATE | SWP_SHOWWINDOW)
                        } else if already_above {
                            (
                                null_mut(),
                                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            )
                        } else if prev.is_null() {
                            (HWND_TOP, SWP_NOACTIVATE | SWP_SHOWWINDOW)
                        } else {
                            (prev, SWP_NOACTIVATE | SWP_SHOWWINDOW)
                        };
                        if !was_visible {
                            flags |= SWP_SHOWWINDOW;
                        }
                        SetWindowPos(hwnd, insert_after, x, y, w, h, flags);
                    }
                    CTX.with(|cell| {
                        if let Ok(mut b) = cell.try_borrow_mut() {
                            if let Some(ctx) = b.as_mut() {
                                ctx.was_topmost = mirror_topmost;
                            }
                        }
                    });
                    if repaint {
                        InvalidateRect(hwnd, null(), 0);
                        UpdateWindow(hwnd);
                    }
                },
            }
            0
        }
        WM_PAINT => {
            let snapshot = CTX.with(|cell| {
                let borrow = cell.try_borrow().ok()?;
                let ctx = borrow.as_ref()?;
                let show_keys = ctx.shared.enabled.load(Ordering::Acquire);
                let show_clicks = ctx.shared.click_markers.load(Ordering::Acquire);
                let data = ctx.shared.data.lock().ok()?;
                Some((
                    data.profile.clone(),
                    show_keys,
                    show_clicks,
                    data.active_joystick,
                    data.radial_finger,
                    data.pulses.clone(),
                    ctx.last_rect[2],
                    ctx.last_rect[3],
                ))
            });
            if let Some((profile, show_keys, show_clicks, active_joystick, radial_finger, pulses, w, h)) = snapshot
            {
                unsafe {
                    paint_overlay(
                        hwnd,
                        &profile,
                        show_keys,
                        show_clicks,
                        active_joystick,
                        radial_finger,
                        &pulses,
                        w,
                        h,
                    );
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wp, lp) },
    }
}

fn overlay_loop(shared: Arc<OverlayShared>) {
    unsafe {
        let tid = GetCurrentThreadId();
        shared.thread_id.store(tid, Ordering::Release);
        let mut msg = MSG::default();
        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);

        let instance = GetModuleHandleW(null());
        let class = wide(&format!("USBMapperKeyOverlay_{tid}"));
        let wc = WNDCLASSW {
            lpfnWndProc: Some(overlay_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            shared.thread_id.store(0, Ordering::Release);
            return;
        }
        let ex_style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(
            ex_style,
            class.as_ptr(),
            wide("").as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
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
        let init_opacity = shared.opacity.load(Ordering::Acquire);
        SetLayeredWindowAttributes(hwnd, COLORKEY, init_opacity, LWA_COLORKEY | LWA_ALPHA);

        CTX.with(|cell| {
            *cell.borrow_mut() = Some(OverlayCtx {
                shared: shared.clone(),
                visible: false,
                was_topmost: false,
                last_rect: [0; 4],
                last_version: 0,
                last_opacity: init_opacity,
                had_pulses: false,
            });
        });

        // 16ms (~60 FPS) when click animations play; 0% paint work when idle.
        SetTimer(hwnd, 1, 16, None);
        while !shared.stopping.load(Ordering::Acquire) && GetMessageW(&mut msg, null_mut(), 0, 0) > 0
        {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        KillTimer(hwnd, 1);
        DestroyWindow(hwnd);
        UnregisterClassW(class.as_ptr(), instance);
        CTX.with(|cell| {
            *cell.borrow_mut() = None;
        });
        shared.thread_id.store(0, Ordering::Release);
    }
}
