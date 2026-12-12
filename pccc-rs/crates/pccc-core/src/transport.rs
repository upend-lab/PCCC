use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rand::Rng;
use regex::Regex;

use crate::adb::{
    configure_background_command, connect_tcp_with_timeout, pick_free_port, run_adb_checked,
    write_all_stream, CancelToken,
};
use crate::coordinate_mapper::CoordinateMapper;
use crate::event_scheduler::TransportBackend;
use crate::mapping::TouchAction;

pub const SCRCPY_VERSION: &str = "3.3.3";
pub const SOCKET_PREFIX: &str = "scrcpy_";
pub const REMOTE_SERVER: &str = "/data/local/tmp/usbmapper-scrcpy-server.jar";
pub const TYPE_KEYCODE: u8 = 0;
pub const TYPE_TOUCH: u8 = 2;
pub const ACTION_DOWN: u8 = 0;
pub const ACTION_UP: u8 = 1;
pub const ACTION_MOVE: u8 = 2;
pub const MAX_POINTERS: usize = 10;

pub type LogFn = Arc<dyn Fn(&str) + Send + Sync>;

struct InnerState {
    sock: Option<TcpStream>,
    server_process: Option<Child>,
    video_width: Option<u32>,
    video_height: Option<u32>,
    device_width: Option<u32>,
    device_height: Option<u32>,
    active: Vec<u64>,
    positions: HashMap<u64, (f64, f64)>,
    forward_created: bool,
}

pub struct ScrcpyControlTransport {
    pub adb: PathBuf,
    pub serial: String,
    pub server_path: PathBuf,
    tcp_port: Mutex<u16>,
    log: LogFn,
    env: BTreeMap<String, String>,
    cancel: Option<CancelToken>,
    send_timeout: Duration,
    pub scid: u32,
    invalid: AtomicBool,
    abort_sock: Mutex<Option<TcpStream>>,
    inner: Mutex<InnerState>,
}

impl ScrcpyControlTransport {
    pub fn new(
        adb: PathBuf,
        serial: String,
        server_path: PathBuf,
        tcp_port: u16,
        log: LogFn,
        env: BTreeMap<String, String>,
        cancel: Option<CancelToken>,
        send_timeout: Duration,
    ) -> Self {
        let scid: u32 = rand::rng().random_range(0..0x8000_0000);
        Self {
            adb,
            serial,
            server_path,
            tcp_port: Mutex::new(tcp_port),
            log,
            env,
            cancel,
            send_timeout,
            scid,
            invalid: AtomicBool::new(false),
            abort_sock: Mutex::new(None),
            inner: Mutex::new(InnerState {
                sock: None,
                server_process: None,
                video_width: None,
                video_height: None,
                device_width: None,
                device_height: None,
                active: Vec::new(),
                positions: HashMap::new(),
                forward_created: false,
            }),
        }
    }

    pub fn abstract_socket(&self) -> String {
        format!("localabstract:{SOCKET_PREFIX}{:08x}", self.scid)
    }

    pub fn ready(&self) -> bool {
        if self.invalid.load(Ordering::SeqCst) {
            return false;
        }
        let guard = self.inner.lock().unwrap();
        guard.sock.is_some()
            && guard.device_width.is_some_and(|w| w > 0)
            && guard.device_height.is_some_and(|h| h > 0)
    }

    pub fn video_size(&self) -> Option<(u32, u32)> {
        let guard = self.inner.lock().unwrap();
        Some((guard.video_width?, guard.video_height?))
    }

    pub fn device_size(&self) -> Option<(u32, u32)> {
        let guard = self.inner.lock().unwrap();
        Some((guard.device_width?, guard.device_height?))
    }

    pub fn is_invalid(&self) -> bool {
        self.invalid.load(Ordering::SeqCst)
    }

    pub fn has_socket(&self) -> bool {
        self.abort_sock.lock().unwrap().is_some()
    }

    /// Non-blocking check whether the TCP control socket is still connected.
    pub fn is_socket_alive(&self) -> bool {
        if self.invalid.load(Ordering::SeqCst) {
            return false;
        }
        let guard = self.abort_sock.lock().unwrap();
        let Some(ref sock) = *guard else {
            return false;
        };
        socket_peek_alive(sock)
    }

    fn check_cancelled(&self) -> Result<(), String> {
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            Err("scrcpy control connection cancelled".into())
        } else {
            Ok(())
        }
    }

    fn adb(&self, args: &[&str], timeout: Duration, check: bool) -> Result<String, String> {
        self.check_cancelled()?;
        let out = run_adb_checked(
            &self.adb,
            Some(&self.serial),
            args,
            &self.env,
            timeout,
            self.cancel.as_ref(),
        )?;
        if check && out.exit_code != 0 {
            let err = out.stderr().trim().to_string();
            let stdout = out.stdout().trim().to_string();
            return Err(if !err.is_empty() {
                err
            } else if !stdout.is_empty() {
                stdout
            } else {
                "adb command failed".into()
            });
        }
        Ok(out.stdout())
    }

    fn check_size(width: u32, height: u32) -> Result<(u32, u32), String> {
        if !(1..=65535).contains(&width) || !(1..=65535).contains(&height) {
            return Err("display dimensions must be integers in 1..65535".into());
        }
        Ok((width, height))
    }

    pub fn set_device_size(&self, width: u32, height: u32) -> Result<(), String> {
        let (width, height) = Self::check_size(width, height)?;
        let mut guard = self.inner.lock().unwrap();
        if !guard.active.is_empty()
            && (Some(width), Some(height)) != (guard.device_width, guard.device_height)
        {
            return Err("release active touches before changing device geometry".into());
        }
        guard.device_width = Some(width);
        guard.device_height = Some(height);
        Ok(())
    }

    pub fn parse_device_size(
        wm_output: &str,
        display_output: &str,
        video_width: Option<u32>,
        video_height: Option<u32>,
    ) -> Result<(u32, u32), String> {
        let re_sizes = Regex::new(r"(?i)(?:Physical|Override) size:\s*(\d+)\s*x\s*(\d+)").unwrap();
        let re_override = Regex::new(r"(?i)Override size:\s*(\d+)\s*x\s*(\d+)").unwrap();
        let re_real = Regex::new(r"\breal\s+(\d+)\s*x\s*(\d+)").unwrap();
        let re_disp0 = Regex::new(r"(?i)\bdisplayId[ =]+0\b|\bdisplay 0\b").unwrap();
        let re_rot =
            Regex::new(r"(?:SurfaceOrientation|mCurrentOrientation|rotation)\s*[:= ]\s*([0-3])\b")
                .unwrap();

        let sizes: Vec<(u32, u32)> = re_sizes
            .captures_iter(wm_output)
            .filter_map(|c| Some((c[1].parse().ok()?, c[2].parse().ok()?)))
            .collect();
        let overrides: Vec<(u32, u32)> = re_override
            .captures_iter(wm_output)
            .filter_map(|c| Some((c[1].parse().ok()?, c[2].parse().ok()?)))
            .collect();
        let mut current: Vec<(u32, u32)> = re_real
            .captures_iter(display_output)
            .filter_map(|c| Some((c[1].parse().ok()?, c[2].parse().ok()?)))
            .collect();

        let default_lines: Vec<&str> = display_output
            .lines()
            .filter(|line| re_disp0.is_match(line) && re_real.is_match(line))
            .collect();
        if let Some(last_default) = default_lines.last() {
            current = re_real
                .captures_iter(last_default)
                .filter_map(|c| Some((c[1].parse().ok()?, c[2].parse().ok()?)))
                .collect();
        }

        let base = overrides
            .last()
            .copied()
            .or_else(|| sizes.last().copied())
            .or_else(|| current.last().copied())
            .ok_or_else(|| "device display size missing from adb output".to_string())?;

        let (mut width, mut height) = Self::check_size(base.0, base.1)?;
        let landscape = match (video_width, video_height) {
            (Some(vw), Some(vh)) if vw > 0 && vh > 0 && vw != vh => vw > vh,
            _ => {
                if let Some(&(cw, ch)) = current.last() {
                    cw > ch
                } else {
                    if let Some(cap) = re_rot.captures_iter(display_output).last() {
                        if cap[1].parse::<u32>().unwrap_or(0) % 2 == 1 {
                            return Ok((height, width));
                        }
                    }
                    return Ok((width, height));
                }
            }
        };
        if width != height && (width > height) != landscape {
            std::mem::swap(&mut width, &mut height);
        }
        Ok((width, height))
    }

    pub fn refresh_device_size(
        &self,
        video_width: Option<u32>,
        video_height: Option<u32>,
    ) -> Result<(u32, u32), String> {
        let res = (|| {
            let wm = self.adb(&["shell", "wm", "size"], Duration::from_secs(15), true)?;
            let mut display = self
                .adb(&["shell", "dumpsys", "display"], Duration::from_secs(15), false)
                .unwrap_or_default();
            let re_real = Regex::new(r"\breal\s+\d+\s*x\s*\d+").unwrap();
            if !re_real.is_match(&display) {
                if let Ok(extra) = self.adb(&["shell", "dumpsys", "input"], Duration::from_secs(15), false) {
                    display.push('\n');
                    display.push_str(&extra);
                }
            }
            let size = Self::parse_device_size(&wm, &display, video_width, video_height)?;
            self.set_device_size(size.0, size.1)?;
            Ok(size)
        })();
        if let Err(ref err) = res {
            (self.log)(&format!("scrcpy device geometry query failed: {err}"));
        }
        res
    }

    pub fn connect(&self) -> Result<(), String> {
        self.check_cancelled()?;
        if !self.server_path.exists() {
            return Err(format!("scrcpy server 不存在：{}", self.server_path.display()));
        }
        self.close();
        self.invalid.store(true, Ordering::SeqCst);

        let res = (|| -> Result<(), String> {
            self.refresh_device_size(None, None)?;
            let port = {
                let mut p = self.tcp_port.lock().unwrap();
                if *p == 0 {
                    *p = pick_free_port().map_err(|e| e.to_string())?;
                }
                *p
            };
            let server_str = self.server_path.to_string_lossy().into_owned();
            self.adb(&["push", &server_str, REMOTE_SERVER], Duration::from_secs(30), true)?;
            let tcp_arg = format!("tcp:{port}");
            let abs_sock = self.abstract_socket();
            self.adb(
                &["forward", "--no-rebind", &tcp_arg, &abs_sock],
                Duration::from_secs(15),
                true,
            )?;
            self.inner.lock().unwrap().forward_created = true;
            self.check_cancelled()?;

            let mut cmd = Command::new(&self.adb);
            cmd.args([
                "-s",
                &self.serial,
                "shell",
                &format!("CLASSPATH={REMOTE_SERVER}"),
                "app_process",
                "/",
                "com.genymobile.scrcpy.Server",
                SCRCPY_VERSION,
                &format!("scid={:08x}", self.scid),
                "video=false",
                "audio=false",
                "control=true",
                "clipboard_autosync=false",
                "tunnel_forward=true",
                "send_dummy_byte=true",
                "send_device_meta=false",
                "cleanup=false",
                "power_on=false",
                "stay_awake=true",
                "log_level=warn",
            ])
            .env_clear()
            .envs(&self.env)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
            configure_background_command(&mut cmd);

            let child = cmd.spawn().map_err(|e| format!("启动 scrcpy server 失败：{e}"))?;
            self.inner.lock().unwrap().server_process = Some(child);

            let deadline = Instant::now() + Duration::from_secs(8);
            let mut last_error = String::new();
            while Instant::now() < deadline {
                self.check_cancelled()?;
                match connect_tcp_with_timeout(port, Duration::from_millis(500)) {
                    Ok(mut candidate) => {
                        let _ = candidate.set_nodelay(true);
                        let rem = deadline
                            .saturating_duration_since(Instant::now())
                            .min(self.send_timeout)
                            .max(Duration::from_millis(1));
                        let _ = candidate.set_read_timeout(Some(rem));
                        let mut dummy = [0u8; 1];
                        match candidate.read(&mut dummy) {
                            Ok(1) if dummy[0] == 0 => {
                                self.check_cancelled()?;
                                let _ = candidate.set_read_timeout(Some(self.send_timeout));
                                let _ = candidate.set_write_timeout(Some(self.send_timeout));
                                let clone = candidate.try_clone().map_err(|e| e.to_string())?;
                                *self.abort_sock.lock().unwrap() = Some(clone);
                                self.inner.lock().unwrap().sock = Some(candidate);
                                self.invalid.store(false, Ordering::SeqCst);
                                (self.log)("scrcpy control 已连接（只发触控，不含视频）");
                                return Ok(());
                            }
                            Ok(n) => {
                                last_error = format!("scrcpy 握手字节异常：{:?}", &dummy[..n]);
                            }
                            Err(e) => {
                                last_error = e.to_string();
                            }
                        }
                    }
                    Err(e) => {
                        last_error = e.to_string();
                    }
                }
                thread::sleep(Duration::from_millis(100));
            }
            Err(format!("scrcpy control 连接超时：{last_error}"))
        })();

        if res.is_err() {
            self.close();
        }
        res
    }

    pub fn encode_keycode_packet(keycode: i32, down: bool) -> [u8; 14] {
        let mut buf = [0u8; 14];
        buf[0] = TYPE_KEYCODE;
        buf[1] = if down { 0 } else { 1 };
        buf[2..6].copy_from_slice(&(keycode as u32).to_be_bytes());
        buf
    }

    pub fn encode_touch_packet(
        wire_action: u8,
        pointer_id: u64,
        px: i32,
        py: i32,
        width: u16,
        height: u16,
        pressure: u16,
    ) -> [u8; 32] {
        let mut buf = [0u8; 32];
        buf[0] = TYPE_TOUCH;
        buf[1] = wire_action;
        buf[2..10].copy_from_slice(&pointer_id.to_be_bytes());
        buf[10..14].copy_from_slice(&px.to_be_bytes());
        buf[14..18].copy_from_slice(&py.to_be_bytes());
        buf[18..20].copy_from_slice(&width.to_be_bytes());
        buf[20..22].copy_from_slice(&height.to_be_bytes());
        buf[22..24].copy_from_slice(&pressure.to_be_bytes());
        buf
    }

    fn send_locked(&self, guard: &mut InnerState, packet: &[u8]) -> Result<bool, String> {
        if self.invalid.load(Ordering::SeqCst) {
            return Ok(false);
        }
        let Some(ref mut sock) = guard.sock else {
            return Ok(false);
        };
        let _ = sock.set_write_timeout(Some(self.send_timeout));
        if let Err(err) = write_all_stream(sock, packet) {
            self.abort();
            return Err(err.to_string());
        }
        if self.invalid.load(Ordering::SeqCst) || guard.sock.is_none() {
            self.abort();
            return Err("control connection interrupted during send".into());
        }
        Ok(true)
    }

    pub fn close(&self) {
        self.abort();
        *self.abort_sock.lock().unwrap() = None;
        let (sock, mut process, forward_created) = {
            let mut guard = self.inner.lock().unwrap();
            let s = guard.sock.take();
            let p = guard.server_process.take();
            let f = guard.forward_created;
            guard.forward_created = false;
            guard.active.clear();
            guard.positions.clear();
            (s, p, f)
        };
        if let Some(s) = sock {
            let _ = s.shutdown(Shutdown::Both);
        }
        if let Some(ref mut proc) = process {
            let _ = proc.kill();
            let _ = proc.wait();
        }
        if forward_created {
            let port = *self.tcp_port.lock().unwrap();
            let tcp_arg = format!("tcp:{port}");
            let _ = run_adb_checked(
                &self.adb,
                Some(&self.serial),
                &["forward", "--remove", &tcp_arg],
                &self.env,
                Duration::from_secs(2),
                None,
            );
        }
    }
}

impl TransportBackend for ScrcpyControlTransport {
    fn send_touch(&self, action: TouchAction, pointer_id: u64, x: f64, y: f64) -> Result<bool, String> {
        if pointer_id == u64::MAX {
            return Err("pointer_id must be a non-reserved unsigned 64-bit integer".into());
        }
        let mut guard = self.inner.lock().unwrap();
        if self.invalid.load(Ordering::SeqCst)
            || guard.sock.is_none()
            || guard.device_width.is_none()
            || guard.device_height.is_none()
        {
            return Ok(false);
        }
        let known = guard.active.contains(&pointer_id);
        if (action == TouchAction::Down && known) || (action == TouchAction::Up && !known) {
            return Ok(true);
        }
        let starting = !known && action != TouchAction::Up;
        if starting && guard.active.len() >= MAX_POINTERS {
            return Ok(false);
        }
        let (x, y) = if action == TouchAction::Up {
            guard.positions.get(&pointer_id).copied().unwrap_or((x, y))
        } else {
            (x, y)
        };
        if !x.is_finite() || !y.is_finite() {
            return Err("touch coordinates must be finite".into());
        }
        let width = guard.device_width.unwrap();
        let height = guard.device_height.unwrap();
        let (px, py) = CoordinateMapper::pixel_position(x, y, width, height)
            .map_err(|e| e.to_string())?;
        let wire_action = match action {
            TouchAction::Up => ACTION_UP,
            _ if starting => ACTION_DOWN,
            _ => ACTION_MOVE,
        };
        let pressure = if action == TouchAction::Up { 0 } else { 0xFFFF };
        let packet = Self::encode_touch_packet(
            wire_action,
            pointer_id,
            px,
            py,
            width as u16,
            height as u16,
            pressure,
        );
        if !self.send_locked(&mut guard, &packet)? {
            return Ok(false);
        }
        if action == TouchAction::Up {
            guard.active.retain(|&id| id != pointer_id);
            guard.positions.remove(&pointer_id);
        } else {
            if starting {
                guard.active.push(pointer_id);
            }
            guard.positions.insert(pointer_id, (x, y));
        }
        Ok(true)
    }

    fn send_keycode(&self, keycode: i32, down: bool) -> Result<bool, String> {
        let packet = Self::encode_keycode_packet(keycode, down);
        let mut guard = self.inner.lock().unwrap();
        self.send_locked(&mut guard, &packet)
    }

    fn release_all(&self) -> Result<bool, String> {
        let active: Vec<u64> = self.inner.lock().unwrap().active.clone();
        for pid in active {
            if !self.send_touch(TouchAction::Up, pid, 0.5, 0.5)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn set_video_size(&self, width: u32, height: u32) -> Result<(), String> {
        let (width, height) = Self::check_size(width, height)?;
        let mut guard = self.inner.lock().unwrap();
        if !guard.active.is_empty()
            && (Some(width), Some(height)) != (guard.video_width, guard.video_height)
        {
            return Err("release active touches before changing video geometry".into());
        }
        guard.video_width = Some(width);
        guard.video_height = Some(height);
        Ok(())
    }

    fn abort(&self) {
        self.invalid.store(true, Ordering::SeqCst);
        if let Some(ref sock) = *self.abort_sock.lock().unwrap() {
            let _ = sock.shutdown(Shutdown::Both);
        }
    }
}

#[cfg(windows)]
fn socket_peek_alive(sock: &TcpStream) -> bool {
    use std::os::windows::io::AsRawSocket;

    #[repr(C)]
    struct FdSet {
        fd_count: u32,
        fd_array: [usize; 64],
    }
    #[repr(C)]
    struct Timeval {
        tv_sec: i32,
        tv_usec: i32,
    }
    #[link(name = "ws2_32")]
    extern "system" {
        fn select(
            nfds: i32,
            readfds: *mut FdSet,
            writefds: *mut FdSet,
            exceptfds: *mut FdSet,
            timeout: *const Timeval,
        ) -> i32;
        fn recv(s: usize, buf: *mut u8, len: i32, flags: i32) -> i32;
    }

    let raw = sock.as_raw_socket() as usize;
    let mut readfds = FdSet {
        fd_count: 1,
        fd_array: [0; 64],
    };
    readfds.fd_array[0] = raw;
    let tv = Timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    let ready = unsafe { select(0, &mut readfds, std::ptr::null_mut(), std::ptr::null_mut(), &tv) };
    if ready < 0 {
        return false;
    }
    if ready == 0 {
        return true;
    }
    let mut byte = 0u8;
    const MSG_PEEK: i32 = 0x2;
    let n = unsafe { recv(raw, &mut byte, 1, MSG_PEEK) };
    n > 0
}

#[cfg(not(windows))]
fn socket_peek_alive(sock: &TcpStream) -> bool {
    let _ = sock.set_nonblocking(true);
    let mut buf = [0u8; 1];
    let alive = match sock.peek(&mut buf) {
        Ok(n) => n > 0,
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => true,
        Err(_) => false,
    };
    let _ = sock.set_nonblocking(false);
    alive
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_packet_encoding_matches_python_struct() {
        let key_pkt = ScrcpyControlTransport::encode_keycode_packet(4, true);
        assert_eq!(key_pkt.len(), 14);
        assert_eq!(key_pkt, [0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0]);

        let touch_pkt = ScrcpyControlTransport::encode_touch_packet(0, 1, 540, 1200, 1080, 2400, 0xFFFF);
        assert_eq!(touch_pkt.len(), 32);
        assert_eq!(touch_pkt[0], 2);
        assert_eq!(touch_pkt[1], 0);
        assert_eq!(u64::from_be_bytes(touch_pkt[2..10].try_into().unwrap()), 1);
        assert_eq!(i32::from_be_bytes(touch_pkt[10..14].try_into().unwrap()), 540);
        assert_eq!(i32::from_be_bytes(touch_pkt[14..18].try_into().unwrap()), 1200);
        assert_eq!(u16::from_be_bytes(touch_pkt[18..20].try_into().unwrap()), 1080);
        assert_eq!(u16::from_be_bytes(touch_pkt[20..22].try_into().unwrap()), 2400);
        assert_eq!(u16::from_be_bytes(touch_pkt[22..24].try_into().unwrap()), 0xFFFF);
    }

    #[test]
    fn test_parse_device_size() {
        let wm = "Physical size: 1080x2400\nOverride size: 1080x2400";
        let disp = "Display 0: real 2400 x 1080";
        assert_eq!(
            ScrcpyControlTransport::parse_device_size(wm, disp, None, None).unwrap(),
            (2400, 1080)
        );
        assert_eq!(
            ScrcpyControlTransport::parse_device_size(wm, "", Some(720), Some(1600)).unwrap(),
            (1080, 2400)
        );
    }
}
