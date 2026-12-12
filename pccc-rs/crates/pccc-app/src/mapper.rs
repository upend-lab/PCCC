use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rand::Rng;
use regex::Regex;

use pccc_core::adb::{
    adb_env, configure_background_command, detect_adb_interfaces, detect_mtp_phones,
    discover_adb, discover_scrcpy, discover_scrcpy_server, parse_adb_devices, pick_free_port,
    run_adb_checked, run_cancellable, CancelToken,
};
use pccc_core::coordinate_mapper::CoordinateMapper;
use pccc_core::event_scheduler::{EventScheduler, LatencySnapshot, SchedEvent, TransportBackend};
use pccc_core::mapping::{MappingEngine, TouchAction};
use pccc_core::profile::CompiledProfile;
use pccc_core::transport::{LogFn, ScrcpyControlTransport};
use pccc_core::video_settings::VideoSettings;

use crate::win_input::hooks::{HookController, HookHandler};
use crate::win_input::native_mouse::NativeMouse;
use crate::win_input::{
    find_mirror_hwnd, is_foreground_hwnd, is_key_down_async, is_mouse_down, is_window_valid,
    mirror_client_geometry, mouse_button_name, panic_modifiers_down, set_cursor_pos, vk_for_name,
    vk_to_name, wheel_delta, PANIC_VK, PANIC_VK_ALT, PROTECTED_VKS, WHEEL_DELTA,
};

#[derive(Debug, Clone)]
pub struct MapperUiSnapshot {
    pub mode: String,
    pub serial: Option<String>,
    pub connected: bool,
    pub mirrored: bool,
    pub capturing: bool,
    pub link_lost: bool,
    pub latency: LatencySnapshot,
    pub oldest_age_ms: f64,
}

#[derive(Default)]
struct DrainAction {
    events: Vec<SchedEvent>,
    discard_moves: bool,
    scheduler_release: bool,
}

struct InputState {
    mapping: MappingEngine,
    pending_batch: Arc<Mutex<Vec<SchedEvent>>>,
    profile: CompiledProfile,
    physical_keys: HashSet<u32>,
    captured_keys: HashSet<u32>,
    captured_mouse: HashSet<String>,
    swallowed_mouse: HashSet<String>,
    input_initializing: bool,
    key_events_during_init: HashSet<u32>,
    wheel_remainder: i32,
    modifiers: HashSet<u32>,
    suspended: bool,
    geometry_pending: bool,
    mode: String,
    last_mouse: Option<(i32, i32)>,
    raw_mouse_ready: bool,
    mouse_capture_requested: bool,
    mouse_capture_update_at: Option<Instant>,
    mouse_capture_error_reported: bool,
    capture_input: bool,
    pick_mode: bool,
    finger_mode: bool,
    finger_down: bool,
    finger_pos: (f64, f64),
    finger_hotkey: u32,
    key_log_at: HashMap<String, Instant>,
    pointer_click: bool,
    look_lock: bool,
    pointer_down_hit: bool,
    mirror_hwnd: Option<isize>,
    mirror_title: String,
    mirror_pid: Option<u32>,
    mod_ctrl: bool,
    mod_alt: bool,
    mod_shift: bool,
    last_key_at: Instant,
    no_key_warned: bool,
    trace_keys: bool,
    transport_ref: Option<Arc<ScrcpyControlTransport>>,
}

struct SessionState {
    preferred_serial: Option<String>,
    devices: Vec<String>,
    serial: Option<String>,
    transport: Option<Arc<ScrcpyControlTransport>>,
    mirror_process: Option<Child>,
    video_settings: VideoSettings,
    mirror_started: bool,
}

pub struct Mapper {
    pub app_dir: PathBuf,
    pub data_dir: PathBuf,
    pub adb: Option<PathBuf>,
    pub scrcpy: Option<PathBuf>,
    pub scrcpy_server: Option<PathBuf>,
    log_fn: LogFn,
    shutdown: Arc<AtomicBool>,
    pub cancel_io: CancelToken,
    submit_lock: Mutex<()>,
    input: Mutex<InputState>,
    session_lock: Mutex<()>,
    session: Mutex<SessionState>,
    pub link_lost: AtomicBool,
    transport_error_reported: AtomicBool,
    capture_active: AtomicBool,
    stop_event: Mutex<Arc<AtomicBool>>,
    hook_ctrl: Arc<HookController>,
    hook_thread: Mutex<Option<JoinHandle<()>>>,
    panic_thread: Mutex<Option<JoinHandle<()>>>,
    monitor_stop: Mutex<Option<Arc<AtomicBool>>>,
    monitor_thread: Mutex<Option<JoinHandle<()>>>,
    ticker_thread: Mutex<Option<JoinHandle<()>>>,
    pub scheduler: Arc<EventScheduler>,
}

impl Mapper {
    pub fn new(
        app_dir: PathBuf,
        data_dir: PathBuf,
        log_fn: LogFn,
        profile: CompiledProfile,
    ) -> Arc<Self> {
        let adb = discover_adb(&app_dir, Some(&data_dir));
        let scrcpy = discover_scrcpy(&app_dir, Some(&data_dir));
        let scrcpy_server = discover_scrcpy_server(&app_dir, Some(&data_dir), scrcpy.as_deref());

        let pending_batch = Arc::new(Mutex::new(Vec::new()));
        let emit_batch = Arc::clone(&pending_batch);
        let mapping = MappingEngine::new(profile.clone(), move |action, pointer_id, x, y| {
            emit_batch.lock().unwrap().push(SchedEvent::Touch {
                action,
                pointer_id,
                x,
                y,
            });
            true
        });
        let finger_hotkey = vk_for_name(&profile.finger_toggle).unwrap_or(0x74);
        let pointer_click = profile.mouse.pointer_click;
        let look_lock = profile.mouse.look_lock;

        let weak_slot: Arc<Mutex<Option<std::sync::Weak<Self>>>> = Arc::new(Mutex::new(None));
        let weak_for_sched = Arc::clone(&weak_slot);
        let scheduler = Arc::new(EventScheduler::new(
            None,
            8192,
            Some(Arc::new(move |err| {
                if let Some(mapper) = weak_for_sched.lock().unwrap().as_ref().and_then(|w| w.upgrade()) {
                    mapper.sender_failed(err);
                }
            })),
        ));

        let mapper = Arc::new(Self {
            app_dir,
            data_dir,
            adb,
            scrcpy,
            scrcpy_server,
            log_fn,
            shutdown: Arc::new(AtomicBool::new(false)),
            cancel_io: CancelToken::new(),
            submit_lock: Mutex::new(()),
            input: Mutex::new(InputState {
                mapping,
                pending_batch,
                profile,
                physical_keys: HashSet::new(),
                captured_keys: HashSet::new(),
                captured_mouse: HashSet::new(),
                swallowed_mouse: HashSet::new(),
                input_initializing: false,
                key_events_during_init: HashSet::new(),
                wheel_remainder: 0,
                modifiers: HashSet::new(),
                suspended: true,
                geometry_pending: false,
                mode: "IDLE".into(),
                last_mouse: None,
                raw_mouse_ready: false,
                mouse_capture_requested: false,
                mouse_capture_update_at: None,
                mouse_capture_error_reported: false,
                capture_input: true,
                pick_mode: false,
                finger_mode: false,
                finger_down: false,
                finger_pos: (0.5, 0.5),
                finger_hotkey,
                key_log_at: HashMap::new(),
                pointer_click,
                look_lock,
                pointer_down_hit: false,
                mirror_hwnd: None,
                mirror_title: String::new(),
                mirror_pid: None,
                mod_ctrl: false,
                mod_alt: false,
                mod_shift: false,
                last_key_at: Instant::now(),
                no_key_warned: false,
                trace_keys: false,
                transport_ref: None,
            }),
            session_lock: Mutex::new(()),
            session: Mutex::new(SessionState {
                preferred_serial: None,
                devices: Vec::new(),
                serial: None,
                transport: None,
                mirror_process: None,
                video_settings: VideoSettings::default(),
                mirror_started: false,
            }),
            link_lost: AtomicBool::new(false),
            transport_error_reported: AtomicBool::new(false),
            capture_active: AtomicBool::new(false),
            stop_event: Mutex::new(Arc::new(AtomicBool::new(true))),
            hook_ctrl: Arc::new(HookController::new()),
            hook_thread: Mutex::new(None),
            panic_thread: Mutex::new(None),
            monitor_stop: Mutex::new(None),
            monitor_thread: Mutex::new(None),
            ticker_thread: Mutex::new(None),
            scheduler,
        });

        *weak_slot.lock().unwrap() = Some(Arc::downgrade(&mapper));

        let weak_tick = Arc::downgrade(&mapper);
        let ticker = thread::Builder::new()
            .name("usbmapper-tick".into())
            .spawn(move || {
                let mut ticks = 0u64;
                loop {
                    thread::sleep(Duration::from_micros(16_666));
                    let Some(m) = weak_tick.upgrade() else {
                        return;
                    };
                    if m.shutdown.load(Ordering::SeqCst) {
                        return;
                    }
                    if m.is_hook_alive() {
                        let _sub = m.submit_lock.lock().unwrap();
                        let action = {
                            let mut st = m.input.lock().unwrap();
                            if m.sync_input_gate_locked(&mut st) {
                                let _ = st.mapping.tick(None);
                                Some(m.take_drain_locked(&mut st, false, false))
                            } else {
                                Some(m.take_drain_locked(&mut st, false, false))
                            }
                        };
                        if let Some(act) = action {
                            m.flush_drain(act);
                        }
                    }
                    ticks += 1;
                    if ticks % 60 == 0 && m.is_hook_alive() {
                        let should_warn = {
                            let mut st = m.input.lock().unwrap();
                            if !st.no_key_warned && st.last_key_at.elapsed() > Duration::from_secs(8) {
                                st.no_key_warned = true;
                                true
                            } else {
                                false
                            }
                        };
                        if should_warn {
                            m.log("捕获已开启，但 8 秒内没收到任何按键/鼠标事件");
                            m.log("  请按一下 W 或鼠标左键；若这里仍无「捕获 …」日志，运行：");
                            m.log("  pccv1-rs.exe --keys");
                        }
                    }
                }
            })
            .expect("spawn usbmapper-tick");
        *mapper.ticker_thread.lock().unwrap() = Some(ticker);
        mapper
    }

    pub fn log(&self, text: &str) {
        (self.log_fn)(text);
    }

    pub fn set_capture_input(&self, capture: bool) {
        self.input.lock().unwrap().capture_input = capture;
    }

    pub fn set_preferred_serial(&self, serial: Option<String>) {
        self.session.lock().unwrap().preferred_serial = serial;
    }

    pub fn set_video_settings(&self, settings: VideoSettings) {
        self.session.lock().unwrap().video_settings = settings;
    }

    pub fn set_pick_mode(&self, pick: bool) {
        self.input.lock().unwrap().pick_mode = pick;
        self.log(if pick {
            "拾取坐标已开启：左键只打印坐标"
        } else {
            "拾取坐标已关闭"
        });
    }

    pub fn devices(&self) -> Vec<String> {
        self.session.lock().unwrap().devices.clone()
    }

    pub fn set_mode_editing(&self) {
        self.input.lock().unwrap().mode = "EDITING".into();
    }

    pub fn ui_snapshot(&self) -> MapperUiSnapshot {
        let capturing = self.is_hook_alive();
        let link_lost = self.link_lost.load(Ordering::SeqCst);
        let (serial, connected, mirrored) = {
            let sess = self.session.lock().unwrap();
            let conn = sess
                .transport
                .as_ref()
                .is_some_and(|t| t.ready() && !link_lost);
            let mir = conn
                && sess.mirror_started
                && sess
                    .transport
                    .as_ref()
                    .and_then(|t| t.video_size())
                    .is_some();
            (sess.serial.clone(), conn, mir)
        };
        let (mode, geometry_pending) = {
            let st = self.input.lock().unwrap();
            (st.mode.clone(), st.geometry_pending)
        };
        MapperUiSnapshot {
            mode,
            serial,
            connected,
            mirrored: mirrored && !geometry_pending,
            capturing,
            link_lost,
            latency: self.scheduler.latency_snapshot(),
            oldest_age_ms: self.scheduler.oldest_age() * 1000.0,
        }
    }

    pub fn is_hook_alive(&self) -> bool {
        self.capture_active.load(Ordering::SeqCst)
            || self
                .hook_thread
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|h| !h.is_finished())
    }

    fn take_drain_locked(
        &self,
        st: &mut InputState,
        discard_moves: bool,
        scheduler_release: bool,
    ) -> DrainAction {
        let events = std::mem::take(&mut *st.pending_batch.lock().unwrap());
        DrainAction {
            events,
            discard_moves,
            scheduler_release,
        }
    }

    fn flush_drain(&self, action: DrainAction) -> bool {
        if action.discard_moves {
            self.scheduler.discard_moves();
        }
        let mut accepted = true;
        if !action.events.is_empty() {
            let all_moves = action
                .events
                .iter()
                .all(|e| matches!(e, SchedEvent::Touch { action: TouchAction::Move, .. }));
            let ok = self.scheduler.submit_batch(action.events);
            accepted = ok || (!self.scheduler.failed() && all_moves);
        }
        if action.scheduler_release {
            self.scheduler.release_all(false);
        }
        accepted
    }

    fn run_adb(&self, args: &[&str], use_serial: bool, timeout: Duration) -> Option<pccc_core::adb::CommandOutput> {
        let Some(ref adb) = self.adb else {
            self.log("找不到 adb：请设置 ADB_PATH，或把 adb.exe 放入 tools/");
            return None;
        };
        let serial = if use_serial {
            self.session.lock().unwrap().serial.clone()
        } else {
            None
        };
        let env = adb_env(Some(&self.data_dir));
        match run_adb_checked(
            adb,
            serial.as_deref(),
            args,
            &env,
            timeout,
            Some(&self.cancel_io),
        ) {
            Ok(out) => Some(out),
            Err(err) => {
                if !self.cancel_io.is_cancelled() && !self.shutdown.load(Ordering::SeqCst) {
                    self.log(&format!("adb 执行失败：{err}"));
                }
                None
            }
        }
    }

    pub fn list_devices(&self) -> Vec<String> {
        let Some(out) = self.run_adb(&["devices"], false, Duration::from_secs(15)) else {
            return Vec::new();
        };
        if out.exit_code != 0 {
            return Vec::new();
        }
        let report = parse_adb_devices(&out.stdout());
        self.session.lock().unwrap().devices = report.online.clone();
        report.online
    }

    fn restart_adb_server(&self) -> Option<pccc_core::adb::CommandOutput> {
        self.run_adb(&["kill-server"], false, Duration::from_secs(15));
        thread::sleep(Duration::from_millis(400));
        let started = self.run_adb(&["start-server"], false, Duration::from_secs(20))?;
        if started.exit_code != 0 {
            self.log(&format!(
                "adb start-server 失败（exit={}）：{}",
                started.exit_code,
                started.detail()
            ));
        }
        self.run_adb(&["devices"], false, Duration::from_secs(15))
    }

    pub fn connect(self: &Arc<Self>) -> bool {
        let _guard = self.session_lock.lock().unwrap();
        if self.cancel_io.is_cancelled() || self.shutdown.load(Ordering::SeqCst) {
            return false;
        }
        self.connect_session_locked()
    }

    fn connect_session_locked(self: &Arc<Self>) -> bool {
        let already_alive = {
            let sess = self.session.lock().unwrap();
            sess.transport
                .as_ref()
                .is_some_and(|t| t.is_socket_alive())
                && !self.link_lost.load(Ordering::SeqCst)
        };
        if already_alive {
            return true;
        }
        {
            let sess = self.session.lock().unwrap();
            if sess.transport.is_some() || sess.mirror_process.is_some() {
                drop(sess);
                self.disconnect_locked();
            }
        }
        if self.cancel_io.is_cancelled() || self.shutdown.load(Ordering::SeqCst) {
            return false;
        }

        let Some(mut result) = self.run_adb(&["devices"], false, Duration::from_secs(15)) else {
            self.log("adb 无法执行：请确认 tools/platform-tools/adb.exe 存在，或设置 ADB_PATH");
            return false;
        };
        if result.exit_code != 0 {
            self.log(&format!(
                "adb devices 失败（exit={}）：{}",
                result.exit_code,
                result.detail()
            ));
            self.log("尝试重启 adb server 后重试…");
            let Some(retried) = self.restart_adb_server() else {
                self.log("重启 adb server 后仍然失败；请在 PowerShell 里手动执行：");
                if let Some(ref adb) = self.adb {
                    self.log(&format!("  \"{}\" kill-server", adb.display()));
                    self.log(&format!("  \"{}\" devices", adb.display()));
                }
                return false;
            };
            if retried.exit_code != 0 {
                self.log("重启 adb server 后仍然失败");
                return false;
            }
            self.log("adb server 已重启");
            result = retried;
        }

        let report = parse_adb_devices(&result.stdout());
        if !report.unauthorized.is_empty() {
            self.log(&format!("手机未授权调试：{}", report.unauthorized.join(", ")));
            self.log("请在手机屏幕上点「允许 USB 调试」（可勾选「一律允许」），然后重新点连接");
        }
        if !report.other.is_empty() {
            self.log(&format!(
                "设备状态异常：{}；可尝试重新插拔数据线",
                report.other.join(", ")
            ));
        }
        if report.online.is_empty() {
            if report.unauthorized.is_empty() && report.other.is_empty() {
                let phones = detect_mtp_phones();
                let interfaces = detect_adb_interfaces();
                if !phones.is_empty() && interfaces.is_empty() {
                    self.log(&format!(
                        "检测到手机已用数据线连上（MTP 模式）：{}",
                        phones.join(", ")
                    ));
                    self.log("但系统里没有 ADB 接口 —— 这不是驱动问题，是 USB 调试没开：");
                    self.log("  1) 设置 → 我的设备 → 全部参数 → 连点「MIUI 版本」7 次进开发者模式");
                    self.log("  2) 设置 → 更多设置 → 开发者选项 → 打开「USB 调试」");
                    self.log("  3) 下拉通知栏，把「USB 用途」改成「传输文件(MTP)」");
                    self.log("  4) 手机会弹「允许 USB 调试吗」，勾「一律允许」并确定");
                    self.log("  5) 再点一次「连接 Android」");
                } else if !phones.is_empty() && !interfaces.is_empty() {
                    self.log(&format!(
                        "检测到 ADB 接口（{}）但 adb 列表为空：",
                        interfaces.join(", ")
                    ));
                    self.log("  多半是授权没勾「一律允许」，或旧授权失效；可在开发者选项里");
                    self.log("  点「撤销 USB 调试授权」后重新插线授权");
                } else {
                    self.log("adb 没看到任何设备，常见原因：");
                    self.log("  1) 数据线是「只充电线」，换一根能传数据的");
                    self.log("  2) 手机没开「开发者选项 → USB 调试」");
                    self.log("  3) 手机 USB 模式选成了「仅充电」，改成「文件传输/MTP」");
                    self.log("  4) 缺厂商驱动（小米/华为/OPPO 等需要装自己的 USB 驱动）");
                    self.log("  5) 另一个 adb（Android Studio / 手机助手）占着 5037 端口");
                }
            }
            return false;
        }

        let serial = {
            let mut sess = self.session.lock().unwrap();
            sess.devices = report.online.clone();
            if let Some(ref pref) = sess.preferred_serial {
                if !report.online.contains(pref) {
                    self.log(&format!("已选设备 {pref} 未在线；请刷新后重新选择"));
                    return false;
                }
            } else if report.online.len() > 1 {
                self.log(&format!(
                    "发现多台设备，请在设备列表中选择后连接：{}",
                    report.online.join(", ")
                ));
                return false;
            }
            let chosen = sess
                .preferred_serial
                .clone()
                .unwrap_or_else(|| report.online[0].clone());
            sess.serial = Some(chosen.clone());
            sess.preferred_serial = Some(chosen.clone());
            chosen
        };

        let Some(ref adb) = self.adb else {
            return false;
        };
        let Some(ref server_path) = self.scrcpy_server else {
            self.log("找不到 scrcpy-server；请解压 scrcpy-win64-v3.3.3.zip 到 tools/");
            self.session.lock().unwrap().serial = None;
            return false;
        };

        let transport = Arc::new(ScrcpyControlTransport::new(
            adb.clone(),
            serial.clone(),
            server_path.clone(),
            0,
            Arc::clone(&self.log_fn),
            adb_env(Some(&self.data_dir)),
            Some(self.cancel_io.clone()),
            Duration::from_millis(500),
        ));

        if let Err(err) = transport.connect() {
            self.log(&format!("建立 scrcpy control 失败：{err}"));
            transport.close();
            self.session.lock().unwrap().serial = None;
            return false;
        }
        if self.cancel_io.is_cancelled() || self.shutdown.load(Ordering::SeqCst) {
            transport.close();
            self.session.lock().unwrap().serial = None;
            return false;
        }

        let backend: Arc<dyn TransportBackend> = transport.clone();
        if let Err(err) = self.scheduler.bind_transport(Some(backend)) {
            self.log(&format!("绑定调度器失败：{err}"));
            transport.close();
            self.session.lock().unwrap().serial = None;
            return false;
        }

        self.session.lock().unwrap().transport = Some(Arc::clone(&transport));
        {
            let mut st = self.input.lock().unwrap();
            st.transport_ref = Some(Arc::clone(&transport));
            st.geometry_pending = false;
            st.mode = "IDLE".into();
        }
        self.link_lost.store(false, Ordering::SeqCst);
        self.transport_error_reported.store(false, Ordering::SeqCst);
        self.start_monitor();
        self.log(&format!("已连接 {serial}，USB scrcpy control 通道已建立"));
        true
    }

    pub fn send_test_tap(&self, x: f64, y: f64) -> bool {
        let ready = self
            .session
            .lock()
            .unwrap()
            .transport
            .as_ref()
            .is_some_and(|t| t.ready());
        if !ready {
            self.log("还没就绪：请先连接 Android");
            return false;
        }
        if !self.send_pointer_click(x, y) {
            self.log("当前几何正在更新或控制会话已失效，点击未排队");
            return false;
        }
        self.log(&format!("已排队一次点击（{x:.2},{y:.2}）"));
        true
    }

    pub fn send_test_key(&self, keycode: i32, name: &str) -> bool {
        let ok = self
            .session
            .lock()
            .unwrap()
            .transport
            .as_ref()
            .is_some_and(|t| t.has_socket() && !t.is_invalid());
        if !ok {
            self.log("还没就绪：请先连接 Android");
            return false;
        }
        let accepted = self.scheduler.submit_batch(vec![
            SchedEvent::Key { keycode, down: true },
            SchedEvent::Key {
                keycode,
                down: false,
            },
        ]);
        if accepted {
            self.log(&format!("已排队 {name} 键"));
        }
        accepted
    }

    pub fn send_pointer_click(&self, x: f64, y: f64) -> bool {
        let _sub = self.submit_lock.lock().unwrap();
        let action = {
            let mut st = self.input.lock().unwrap();
            let ready = st.transport_ref.as_ref().is_some_and(|t| t.ready());
            if st.geometry_pending || self.link_lost.load(Ordering::SeqCst) || !ready {
                return false;
            }
            let _ = st.mapping.touch(TouchAction::Down, 99, x, y);
            let _ = st.mapping.touch(TouchAction::Up, 99, x, y);
            self.take_drain_locked(&mut st, false, false)
        };
        self.flush_drain(action)
    }

    pub fn screenshot_png(&self) -> Option<Vec<u8>> {
        let (adb, serial) = {
            let sess = self.session.lock().unwrap();
            (self.adb.clone(), sess.serial.clone())
        };
        let (Some(adb), Some(serial)) = (adb, serial) else {
            self.log("请先连接 Android");
            return None;
        };
        let env = adb_env(Some(&self.data_dir));
        let args = vec![
            "-s".to_string(),
            serial,
            "exec-out".to_string(),
            "screencap".to_string(),
            "-p".to_string(),
        ];
        match run_cancellable(&adb, &args, &env, Duration::from_secs(20), Some(&self.cancel_io)) {
            Ok(out) if out.exit_code == 0 && !out.stdout_bytes.is_empty() => {
                if !out.stdout_bytes.starts_with(b"\x89PNG") {
                    self.log("截图失败：返回的不是 PNG");
                    return None;
                }
                Some(out.stdout_bytes)
            }
            Ok(_) => {
                self.log("截图失败：adb screencap 无输出");
                None
            }
            Err(err) => {
                self.log(&format!("截图失败：{err}"));
                None
            }
        }
    }

    pub fn start_mirror(self: &Arc<Self>) -> bool {
        let (serial, scrcpy, adb, video) = {
            let mut sess = self.session.lock().unwrap();
            let Some(serial) = sess.serial.clone() else {
                self.log("请先点击“连接 Android”");
                return false;
            };
            let Some(ref scrcpy) = self.scrcpy else {
                self.log("找不到 scrcpy.exe；请下载 scrcpy 运行包到 tools/");
                return false;
            };
            if let Some(ref mut proc) = sess.mirror_process {
                if proc.try_wait().ok().flatten().is_none() {
                    self.log("画面镜像已经运行；画质修改将在关闭投屏窗口并重新启动镜像后生效");
                    return true;
                }
            }
            (serial, scrcpy.clone(), self.adb.clone(), sess.video_settings)
        };

        let token: u32 = rand::rng().random();
        let title = format!("USB Mapper Preview [{serial}:{token:08x}]");
        let mirror_port = pick_free_port().ok();
        let mut args = vec![
            "-s".to_string(),
            serial,
            "--window-title".to_string(),
            title.clone(),
            "--no-audio".to_string(),
            "--no-control".to_string(),
        ];
        if let Some(p) = mirror_port {
            let end_p = p.saturating_add(15);
            args.push(format!("--port={p}:{end_p}"));
        }
        args.extend(video.cli_args());

        let mut env = adb_env(Some(&self.data_dir));
        if let Some(ref adb_path) = adb {
            env.insert("ADB".into(), adb_path.to_string_lossy().into_owned());
        }

        let mut cmd = Command::new(&scrcpy);
        cmd.args(&args)
            .current_dir(scrcpy.parent().unwrap_or(&self.app_dir))
            .env_clear()
            .envs(&env)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure_background_command(&mut cmd);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                self.log(&format!("启动画面镜像失败：{err}"));
                return false;
            }
        };
        let pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        {
            let mut st = self.input.lock().unwrap();
            st.mirror_hwnd = None;
            st.mirror_title = title;
            st.mirror_pid = Some(pid);
        }
        {
            let mut sess = self.session.lock().unwrap();
            sess.mirror_process = Some(child);
            sess.mirror_started = true;
        }
        self.link_lost.store(false, Ordering::SeqCst);
        self.start_monitor();

        if let Some(err_pipe) = stderr {
            let m_err = Arc::clone(self);
            thread::Builder::new()
                .name("usbmapper-mirror-err".into())
                .spawn(move || {
                    let reader = BufReader::new(err_pipe);
                    for line in reader.lines().map_while(Result::ok) {
                        if m_err.shutdown.load(Ordering::SeqCst) {
                            return;
                        }
                        let text = line.trim().to_string();
                        if text.contains("ERROR") || text.contains("WARN") {
                            m_err.log(&text);
                        }
                    }
                })
                .ok();
        }
        if let Some(out_pipe) = stdout {
            let m_out = Arc::clone(self);
            thread::Builder::new()
                .name("usbmapper-mirror-log".into())
                .spawn(move || m_out.read_mirror_log(out_pipe, pid))
                .ok();
        }

        let size = if video.max_size == 0 {
            "原生分辨率".into()
        } else {
            format!("长边 {}px", video.max_size)
        };
        let fps = if video.max_fps == 0 {
            "帧率不限".into()
        } else {
            format!("上限 {} FPS", video.max_fps)
        };
        self.log(&format!(
            "画面镜像已启动：{size} / {fps} / {} Mbps；键鼠由本控制器发送",
            video.bitrate_mbps
        ));
        true
    }

    fn read_mirror_log(&self, stdout: std::process::ChildStdout, pid: u32) {
        let re_tex = Regex::new(r"Texture:\s*(\d+)x(\d+)").unwrap();
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let is_current = self
                .input
                .lock()
                .unwrap()
                .mirror_pid
                .is_some_and(|p| p == pid);
            if !is_current || self.shutdown.load(Ordering::SeqCst) {
                return;
            }
            let text = line.trim().to_string();
            if let Some(cap) = re_tex.captures(&text) {
                let width: u32 = cap[1].parse().unwrap_or(0);
                let height: u32 = cap[2].parse().unwrap_or(0);
                let transport = self.session.lock().unwrap().transport.clone();
                if let Some(transport) = transport {
                    if width > 0 && height > 0 {
                        let action = {
                            let mut st = self.input.lock().unwrap();
                            if st.mirror_pid != Some(pid) {
                                return;
                            }
                            st.geometry_pending = true;
                            st.suspended = true;
                            let act = self.release_inputs_locked(&mut st);
                            st.mode = "SUSPENDED".into();
                            act
                        };
                        self.flush_drain(action);
                        if !self.scheduler.flush(Some(Duration::from_secs(1))) {
                            self.geometry_failed(pid, &transport, "几何更新等待发送完成超时");
                            continue;
                        }
                        match transport.refresh_device_size(Some(width), Some(height)) {
                            Ok((dw, dh)) => {
                                if let Err(err) = transport.set_video_size(width, height) {
                                    self.geometry_failed(pid, &transport, &err);
                                    continue;
                                }
                                let mut st = self.input.lock().unwrap();
                                if st.mirror_pid != Some(pid) {
                                    return;
                                }
                                st.mirror_hwnd = None;
                                st.geometry_pending = false;
                                st.suspended = true;
                                st.last_mouse = None;
                                self.log(&format!(
                                    "视频 {width}x{height}，设备坐标 {dw}x{dh} 已同步"
                                ));
                            }
                            Err(err) => {
                                self.geometry_failed(pid, &transport, &err);
                            }
                        }
                    }
                    continue;
                }
            }
            if text.contains("ERROR") || text.contains("WARN") {
                self.log(&text);
            }
        }

        let _guard = self.session_lock.lock().unwrap();
        let should_panic = {
            let mut sess = self.session.lock().unwrap();
            let mut st = self.input.lock().unwrap();
            if st.mirror_pid == Some(pid) {
                sess.mirror_started = false;
                st.mirror_hwnd = None;
                st.mirror_pid = None;
                self.link_lost.store(true, Ordering::SeqCst);
                true
            } else {
                false
            }
        };
        if should_panic {
            self.panic_release("画面镜像已退出");
        }
    }

    fn geometry_failed(&self, pid: u32, transport: &Arc<ScrcpyControlTransport>, err: &str) {
        let _guard = self.session_lock.lock().unwrap();
        let matches = {
            let st = self.input.lock().unwrap();
            let sess = self.session.lock().unwrap();
            st.mirror_pid == Some(pid)
                && sess
                    .transport
                    .as_ref()
                    .is_some_and(|t| Arc::ptr_eq(t, transport))
        };
        if !matches {
            return;
        }
        transport.abort();
        self.sender_failed(err);
    }

    pub fn set_profile(&self, profile: CompiledProfile) {
        self.stop_hooks();
        let mut st = self.input.lock().unwrap();
        let emit_batch = Arc::clone(&st.pending_batch);
        st.mapping = MappingEngine::new(profile.clone(), move |action, pointer_id, x, y| {
            emit_batch.lock().unwrap().push(SchedEvent::Touch {
                action,
                pointer_id,
                x,
                y,
            });
            true
        });
        st.pointer_click = profile.mouse.pointer_click;
        st.look_lock = profile.mouse.look_lock;
        st.finger_hotkey = vk_for_name(&profile.finger_toggle).unwrap_or(0x74);
        st.finger_mode = false;
        st.profile = profile;
        self.log("配置已切换，鼠标模式和全部热键已刷新");
    }

    fn sender_failed(&self, err: &str) {
        self.link_lost.store(true, Ordering::SeqCst);
        if !self.transport_error_reported.swap(true, Ordering::SeqCst) {
            self.log(&format!("控制会话失效，请重新连接：{err}"));
        }
        self.panic_release("控制通道失效");
    }

    fn request_mouse_capture_locked(&self, st: &mut InputState, capture: bool) {
        let changed = st.mouse_capture_requested != capture;
        st.mouse_capture_requested = capture;
        let native_captured = self.hook_ctrl.native_shared.captured.load(Ordering::SeqCst);
        let native_clip = self.hook_ctrl.native_shared.has_clip.load(Ordering::SeqCst);
        let mismatch = native_captured != capture || (!capture && native_clip);
        let now = Instant::now();
        let elapsed_ok = st
            .mouse_capture_update_at
            .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(250));
        if self.hook_ctrl.hook_thread_id.load(Ordering::SeqCst) != 0
            && (changed || ((capture || mismatch) && elapsed_ok))
        {
            if self.hook_ctrl.post_capture_update() {
                st.mouse_capture_update_at = Some(now);
            }
        }
    }

    fn release_inputs_locked(&self, st: &mut InputState) -> DrainAction {
        self.request_mouse_capture_locked(st, false);
        let _ = st.mapping.release_all();
        st.finger_down = false;
        st.pointer_down_hit = false;
        st.captured_keys.clear();
        st.captured_mouse.clear();
        st.wheel_remainder = 0;
        st.last_mouse = None;
        self.take_drain_locked(st, true, true)
    }

    fn release_inputs(&self) {
        let _sub = self.submit_lock.lock().unwrap();
        let action = {
            let mut st = self.input.lock().unwrap();
            self.release_inputs_locked(&mut st)
        };
        self.flush_drain(action);
    }

    fn mirror_is_foreground_locked(&self, st: &mut InputState) -> bool {
        if st.mirror_hwnd.is_none() {
            if let Some(pid) = st.mirror_pid {
                st.mirror_hwnd = find_mirror_hwnd(&st.mirror_title, pid);
            }
        }
        let Some(hwnd) = st.mirror_hwnd else {
            return false;
        };
        if !is_window_valid(hwnd) {
            st.mirror_hwnd = None;
            return false;
        }
        is_foreground_hwnd(hwnd)
    }

    fn mirror_client_geometry_locked(&self, st: &mut InputState) -> Option<(i32, i32, i32, i32)> {
        if st.mirror_hwnd.is_none() {
            if let Some(pid) = st.mirror_pid {
                st.mirror_hwnd = find_mirror_hwnd(&st.mirror_title, pid);
            }
        }
        let hwnd = st.mirror_hwnd?;
        if !is_window_valid(hwnd) {
            st.mirror_hwnd = None;
            return None;
        }
        mirror_client_geometry(hwnd)
    }

    fn sync_input_gate_locked(&self, st: &mut InputState) -> bool {
        let stop_set = self.stop_event.lock().unwrap().load(Ordering::SeqCst);
        let link_lost = self.link_lost.load(Ordering::SeqCst);
        let fg = self.mirror_is_foreground_locked(st);
        let allowed = !stop_set
            && !st.input_initializing
            && !link_lost
            && !st.geometry_pending
            && !st.mod_ctrl
            && !st.mod_alt
            && fg;
        if !allowed {
            self.request_mouse_capture_locked(st, false);
            if !st.suspended {
                st.suspended = true;
                let _ = st.mapping.release_all();
                st.finger_down = false;
                st.pointer_down_hit = false;
                st.captured_keys.clear();
                st.captured_mouse.clear();
                st.wheel_remainder = 0;
                st.last_mouse = None;
            }
            st.mode = if link_lost {
                "DISCONNECTED".into()
            } else {
                "SUSPENDED".into()
            };
            return false;
        }
        if st.suspended {
            st.suspended = false;
            st.last_mouse = None;
        }
        st.mode = if st.finger_mode {
            "FINGER".into()
        } else {
            "CAPTURING".into()
        };
        let want_capture = st.capture_input
            && st.look_lock
            && !st.finger_mode
            && !st.pointer_click
            && st.profile.mouse.look;
        self.request_mouse_capture_locked(st, want_capture);
        true
    }

    pub fn start_hooks(self: &Arc<Self>) -> bool {
        {
            let sess = self.session.lock().unwrap();
            let Some(ref transport) = sess.transport else {
                self.log("请先连接 Android");
                return false;
            };
            if !transport.ready() || transport.video_size().is_none() {
                self.log("视频尺寸尚未就绪：请先启动画面镜像，等日志出现“视频尺寸已同步”");
                return false;
            }
            if !transport.is_socket_alive() || self.scheduler.failed() {
                self.log("USB 控制通道已经断开，请重新点「连接 Android」");
                return false;
            }
            let alive_mirror = sess.mirror_started
                && sess.mirror_process.is_some();
            if !alive_mirror || self.input.lock().unwrap().geometry_pending {
                self.log("画面尚未就绪，请启动镜像并等待几何同步后再捕获");
                return false;
            }
        }
        if self.is_hook_alive() {
            if self.stop_event.lock().unwrap().load(Ordering::SeqCst) {
                self.log("上一轮钩子仍在退出，请稍后再开始");
                return false;
            }
            return true;
        }
        self.link_lost.store(false, Ordering::SeqCst);
        if self.shutdown.load(Ordering::SeqCst) {
            return false;
        }
        self.start_hooks_internal(false)
    }

    pub fn start_hooks_for_cli(self: &Arc<Self>, trace_keys: bool) -> bool {
        self.start_hooks_internal(trace_keys)
    }

    fn start_hooks_internal(self: &Arc<Self>, trace_keys: bool) -> bool {
        let stop = Arc::new(AtomicBool::new(false));
        *self.stop_event.lock().unwrap() = Arc::clone(&stop);
        self.hook_ctrl.hooks_failed.store(false, Ordering::SeqCst);
        self.capture_active.store(true, Ordering::SeqCst);

        let binding_summary = {
            let mut st = self.input.lock().unwrap();
            st.physical_keys.clear();
            st.modifiers.clear();
            st.swallowed_mouse.clear();
            st.key_events_during_init.clear();
            st.input_initializing = true;
            st.suspended = true;
            st.mod_ctrl = false;
            st.mod_alt = false;
            st.mod_shift = false;
            st.last_mouse = None;
            st.last_key_at = Instant::now();
            st.no_key_warned = false;
            st.trace_keys = trace_keys;
            let keys: Vec<String> = st.profile.bindings.keys().cloned().collect();
            let has_joystick = !st.profile.joystick_keys.is_empty();
            (keys, has_joystick)
        };
        self.transport_error_reported.store(false, Ordering::SeqCst);

        let ctrl = Arc::clone(&self.hook_ctrl);
        let handler: Arc<dyn HookHandler> = Arc::clone(self) as Arc<dyn HookHandler>;
        let stop_loop = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("usbmapper-hooks".into())
            .spawn(move || ctrl.run_loop(stop_loop, handler))
            .expect("spawn usbmapper-hooks");
        *self.hook_thread.lock().unwrap() = Some(handle);

        for _ in 0..50 {
            if self.hook_ctrl.keyboard_hook.load(Ordering::SeqCst) != 0
                || self.hook_ctrl.hooks_failed.load(Ordering::SeqCst)
            {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }

        if self.hook_ctrl.hooks_failed.load(Ordering::SeqCst)
            || self.hook_ctrl.keyboard_hook.load(Ordering::SeqCst) == 0
            || self.hook_ctrl.mouse_hook.load(Ordering::SeqCst) == 0
        {
            self.stop_hooks();
            return false;
        }

        self.initialize_modifier_state();
        if !trace_keys {
            self.log(&format!(
                "当前配置绑定 {} 个键：{}",
                binding_summary.0.len(),
                binding_summary.0.join(", ")
            ));
            if !binding_summary.1 {
                self.log("注意：这个配置里没有摇杆(WASD)绑定，移动键不会有反应");
            }
        }
        self.start_panic_watchdog(Arc::clone(&stop));
        if !trace_keys && self.session.lock().unwrap().transport.is_some() {
            self.start_monitor();
        }
        if !trace_keys {
            self.log("键鼠捕获已启动；按映射键会发送到 Android");
            self.log("退出捕获：F12 或 Ctrl+Alt+Q（随时可用，鼠标按住 Alt 也能临时脱出）");
        }
        true
    }

    fn initialize_modifier_state(&self) {
        let mut st = self.input.lock().unwrap();
        let mod_vks = [0xA0u32, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5];
        let held: HashSet<u32> = mod_vks
            .into_iter()
            .filter(|&vk| is_key_down_async(vk))
            .collect();
        for vk in mod_vks {
            if st.key_events_during_init.contains(&vk) {
                continue;
            }
            if held.contains(&vk) {
                st.modifiers.insert(vk);
                st.physical_keys.insert(vk);
            } else {
                st.modifiers.remove(&vk);
                st.physical_keys.remove(&vk);
            }
        }
        Self::update_modifier_flags_locked(&mut st);
        st.input_initializing = false;
        st.key_events_during_init.clear();
    }

    fn update_modifier_flags_locked(st: &mut InputState) {
        st.mod_ctrl = [0x11, 0xA2, 0xA3].iter().any(|k| st.modifiers.contains(k));
        st.mod_alt = [0x12, 0xA4, 0xA5].iter().any(|k| st.modifiers.contains(k));
        st.mod_shift = [0x10, 0xA0, 0xA1].iter().any(|k| st.modifiers.contains(k));
    }

    fn start_panic_watchdog(self: &Arc<Self>, stop: Arc<AtomicBool>) {
        let weak = Arc::downgrade(self);
        let handle = thread::Builder::new()
            .name("usbmapper-panic".into())
            .spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(40));
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let Some(m) = weak.upgrade() else {
                        return;
                    };
                    if is_key_down_async(PANIC_VK_ALT) {
                        m.panic_release("F12");
                        return;
                    }
                    if panic_modifiers_down() && is_key_down_async(PANIC_VK) {
                        m.panic_release("Ctrl+Alt+Q");
                        return;
                    }
                }
            })
            .expect("spawn usbmapper-panic");
        *self.panic_thread.lock().unwrap() = Some(handle);
    }

    pub fn panic_release(&self, reason: &str) {
        self.stop_event.lock().unwrap().store(true, Ordering::SeqCst);
        self.hook_ctrl.unhook_all();
        self.release_inputs();
        {
            let mut st = self.input.lock().unwrap();
            st.suspended = true;
            st.mode = if self.link_lost.load(Ordering::SeqCst) {
                "DISCONNECTED".into()
            } else {
                "IDLE".into()
            };
        }
        self.capture_active.store(false, Ordering::SeqCst);
        self.hook_ctrl.post_quit();
        self.log(&format!("⛔ 已释放键鼠（{reason}），电脑输入恢复正常"));
    }

    pub fn stop_hooks(&self) {
        self.stop_event.lock().unwrap().store(true, Ordering::SeqCst);
        self.hook_ctrl.unhook_all();
        self.release_inputs();
        if !self.scheduler.flush(Some(Duration::from_millis(600))) {
            if let Some(ref t) = self.session.lock().unwrap().transport.clone() {
                t.abort();
            }
            self.link_lost.store(true, Ordering::SeqCst);
        }
        {
            let mut st = self.input.lock().unwrap();
            st.modifiers.clear();
            st.physical_keys.clear();
            st.swallowed_mouse.clear();
            st.input_initializing = false;
            st.key_events_during_init.clear();
            st.mod_ctrl = false;
            st.mod_alt = false;
            st.mod_shift = false;
            st.suspended = true;
            st.mode = if self.link_lost.load(Ordering::SeqCst) {
                "DISCONNECTED".into()
            } else {
                "IDLE".into()
            };
        }
        self.capture_active.store(false, Ordering::SeqCst);
        self.hook_ctrl.post_quit();
        let current_id = thread::current().id();
        let handle = self.hook_thread.lock().unwrap().take();
        if let Some(h) = handle {
            if h.thread().id() != current_id {
                let deadline = Instant::now() + Duration::from_secs(1);
                while !h.is_finished() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                if h.is_finished() {
                    let _ = h.join();
                } else {
                    *self.hook_thread.lock().unwrap() = Some(h);
                }
            } else {
                *self.hook_thread.lock().unwrap() = Some(h);
            }
        }
    }

    fn disconnect_locked(&self) {
        self.stop_hooks();
        if let Some(stop) = self.monitor_stop.lock().unwrap().take() {
            stop.store(true, Ordering::SeqCst);
        }
        if let Some(mon) = self.monitor_thread.lock().unwrap().take() {
            if mon.thread().id() != thread::current().id() {
                let _ = mon.join();
            }
        }
        let _ = self.scheduler.bind_transport(None);
        let (transport, mut mirror_proc) = {
            let mut sess = self.session.lock().unwrap();
            sess.mirror_started = false;
            sess.serial = None;
            (sess.transport.take(), sess.mirror_process.take())
        };
        {
            let mut st = self.input.lock().unwrap();
            st.transport_ref = None;
            st.mirror_hwnd = None;
            st.mirror_pid = None;
            st.mode = "DISCONNECTED".into();
        }
        if let Some(t) = transport {
            t.close();
        }
        if let Some(ref mut proc) = mirror_proc {
            let _ = proc.kill();
            let _ = proc.wait();
        }
        self.log("已断开");
    }

    pub fn disconnect(&self) {
        let _guard = self.session_lock.lock().unwrap();
        self.disconnect_locked();
    }

    pub fn shutdown(&self) {
        self.cancel_io.cancel();
        self.shutdown.store(true, Ordering::SeqCst);
        self.disconnect();
        self.log("控制器退出清理完成");
    }

    fn start_monitor(self: &Arc<Self>) {
        let already_alive = self
            .monitor_thread
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|h| !h.is_finished());
        if already_alive {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        *self.monitor_stop.lock().unwrap() = Some(Arc::clone(&stop));
        let weak = Arc::downgrade(self);
        let handle = thread::Builder::new()
            .name("usbmapper-monitor".into())
            .spawn(move || {
                let mut last_check = Instant::now();
                while !stop.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(50));
                    let Some(m) = weak.upgrade() else {
                        return;
                    };
                    if stop.load(Ordering::SeqCst) || m.shutdown.load(Ordering::SeqCst) {
                        return;
                    }
                    if m.is_hook_alive() {
                        let _sub = m.submit_lock.lock().unwrap();
                        let action = {
                            let mut st = m.input.lock().unwrap();
                            if stop.load(Ordering::SeqCst) {
                                return;
                            }
                            let was_suspended = st.suspended;
                            let _ = m.sync_input_gate_locked(&mut st);
                            let became_suspended = !was_suspended && st.suspended;
                            m.take_drain_locked(&mut st, became_suspended, became_suspended)
                        };
                        m.flush_drain(action);
                    }
                    if last_check.elapsed() < Duration::from_millis(500) {
                        continue;
                    }
                    last_check = Instant::now();

                    let (transport, dead_control, dead_mirror) = {
                        let mut sess = m.session.lock().unwrap();
                        let dead_c = sess
                            .transport
                            .as_ref()
                            .is_some_and(|t| !t.is_socket_alive() || m.scheduler.failed());
                        let dead_m = if sess.mirror_started {
                            match sess.mirror_process.as_mut() {
                                Some(proc) => proc.try_wait().ok().flatten().is_some(),
                                None => true,
                            }
                        } else {
                            false
                        };
                        (sess.transport.clone(), dead_c, dead_m)
                    };
                    if dead_control || dead_mirror {
                        let _guard = m.session_lock.lock().unwrap();
                        if stop.load(Ordering::SeqCst) {
                            return;
                        }
                        let still_same = {
                            let sess = m.session.lock().unwrap();
                            match (&sess.transport, &transport) {
                                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                                (None, None) => true,
                                _ => false,
                            }
                        };
                        if !still_same {
                            continue;
                        }
                        if !m.link_lost.swap(true, Ordering::SeqCst) {
                            if dead_mirror {
                                m.session.lock().unwrap().mirror_started = false;
                                m.input.lock().unwrap().mirror_hwnd = None;
                            }
                            m.panic_release(if dead_control {
                                "USB 连接已断开"
                            } else {
                                "画面镜像已关闭"
                            });
                        }
                    }
                }
            })
            .expect("spawn usbmapper-monitor");
        *self.monitor_thread.lock().unwrap() = Some(handle);
    }

    pub fn toggle_finger_mode(&self, on: Option<bool>) -> bool {
        let _sub = self.submit_lock.lock().unwrap();
        let (mode_on, action) = {
            let mut st = self.input.lock().unwrap();
            let act = self.release_inputs_locked(&mut st);
            st.finger_mode = on.unwrap_or(!st.finger_mode);
            st.mode = if st.finger_mode {
                "FINGER".into()
            } else {
                "CAPTURING".into()
            };
            (st.finger_mode, act)
        };
        self.flush_drain(action);
        self.log(if mode_on {
            "手指模式：开（左键拖动，右键 BACK，中键 HOME）"
        } else {
            "手指模式：关"
        });
        mode_on
    }

    fn log_key_event_locked(&self, st: &mut InputState, name: &str, down: bool) {
        let now = Instant::now();
        if st
            .key_log_at
            .get(name)
            .is_some_and(|t| now.saturating_duration_since(*t) < Duration::from_millis(800))
        {
            return;
        }
        st.key_log_at.insert(name.to_string(), now);
        self.log(&format!("捕获 {name} {} → 发送到手机", if down { "↓" } else { "↑" }));
    }

    fn pointer_to_normalized_locked(&self, st: &mut InputState, sx: i32, sy: i32) -> Option<(f64, f64)> {
        let (ox, oy, cw, ch) = self.mirror_client_geometry_locked(st)?;
        if cw <= 0 || ch <= 0 {
            return None;
        }
        let transport = st.transport_ref.as_ref()?;
        let (dw, dh) = transport.device_size()?;
        let (vw, vh) = transport.video_size()?;
        let cm = CoordinateMapper::new((dw, dh), (vw, vh), 0, None).ok()?;
        cm.client_to_device((sx - ox) as f64, (sy - oy) as f64, cw as f64, ch as f64)
            .ok()
            .flatten()
    }

    fn is_finger_hotkey_locked(st: &InputState, vk: u32) -> bool {
        vk == st.finger_hotkey || (st.finger_hotkey == 0x10 && matches!(vk, 0xA0 | 0xA1))
    }

    fn handle_mouse_move_locked(&self, st: &mut InputState, pt: (i32, i32)) {
        if st.finger_mode {
            if st.finger_down {
                if let Some(norm) = self.pointer_to_normalized_locked(st, pt.0, pt.1) {
                    st.finger_pos = norm;
                    let _ = st.mapping.touch(TouchAction::Move, 99, norm.0, norm.1);
                }
            }
            st.last_mouse = Some(pt);
            return;
        }
        let raw_relative = st.raw_mouse_ready
            && self.hook_ctrl.native_shared.relative_mode.load(Ordering::SeqCst);
        if st.pointer_click || raw_relative {
            st.last_mouse = Some(pt);
            return;
        }
        let Some(prev) = st.last_mouse else {
            st.last_mouse = Some(pt);
            return;
        };
        let (dx, dy) = (pt.0 - prev.0, pt.1 - prev.1);
        st.last_mouse = Some(pt);
        if dx.abs() + dy.abs() < 1 || !st.profile.mouse.look {
            return;
        }
        let _ = st.mapping.mouse(dx as f64, dy as f64);
        if st.look_lock && st.mapping.look_active {
            if let Some((ox, oy, w, h)) = self.mirror_client_geometry_locked(st) {
                let cx = ox + w / 2;
                let cy = oy + h / 2;
                if set_cursor_pos(cx, cy) {
                    st.last_mouse = Some((cx, cy));
                }
            }
        }
    }

    fn handle_mouse_wheel_locked(&self, st: &mut InputState, delta: i32) -> bool {
        if delta == 0 || st.finger_mode {
            st.wheel_remainder = 0;
            return false;
        }
        let name = if delta > 0 {
            "MOUSE_WHEEL_UP"
        } else {
            "MOUSE_WHEEL_DOWN"
        };
        if st.mapping.resolve_key(name).is_none() {
            st.wheel_remainder = 0;
            return false;
        }
        if st.wheel_remainder * delta < 0 {
            st.wheel_remainder = 0;
        }
        let total = st.wheel_remainder + delta;
        let steps = total.abs() / WHEEL_DELTA;
        let rem = total.abs() % WHEEL_DELTA;
        st.wheel_remainder = if total > 0 { rem } else { -rem };
        for _ in 0..steps {
            let _ = st.mapping.key(name, true);
            let _ = st.mapping.key(name, false);
        }
        if steps > 0 {
            self.log_key_event_locked(st, name, true);
        }
        true
    }
}

impl HookHandler for Mapper {
    fn on_keyboard(&self, _n_code: i32, w_param: u32, vk: u32) -> isize {
        const WM_KEYDOWN: u32 = 0x0100;
        const WM_KEYUP: u32 = 0x0101;
        const WM_SYSKEYDOWN: u32 = 0x0104;
        const WM_SYSKEYUP: u32 = 0x0105;

        let down = matches!(w_param, WM_KEYDOWN | WM_SYSKEYDOWN);
        let up = matches!(w_param, WM_KEYUP | WM_SYSKEYUP);
        if !down && !up {
            return -1;
        }

        let _sub = self.submit_lock.lock().unwrap();
        let mut panic_reason: Option<&'static str> = None;
        let mut toggle_finger = false;
        let (decision, action) = {
            let mut st = self.input.lock().unwrap();
            st.last_key_at = Instant::now();
            if st.input_initializing {
                st.key_events_during_init.insert(vk);
            }
            let first_down = down && !st.physical_keys.contains(&vk);
            if down {
                st.physical_keys.insert(vk);
            } else {
                st.physical_keys.remove(&vk);
            }
            if matches!(vk, 0x11 | 0x12 | 0xA2 | 0xA3 | 0xA4 | 0xA5 | 0x10 | 0xA0 | 0xA1) {
                if down {
                    st.modifiers.insert(vk);
                } else {
                    st.modifiers.remove(&vk);
                }
                Self::update_modifier_flags_locked(&mut st);
            }
            if down && (vk == PANIC_VK_ALT || (vk == PANIC_VK && st.mod_ctrl && st.mod_alt)) {
                panic_reason = Some(if vk == PANIC_VK_ALT {
                    "F12"
                } else {
                    "Ctrl+Alt+Q"
                });
                (0isize, DrainAction::default())
            } else {
                let name = vk_to_name(vk);
                if st.trace_keys {
                    let bound = st.mapping.resolve_key(&name).is_some();
                    self.log(&format!(
                        "按键 vk=0x{vk:02X} name={name} {} 绑定={bound}",
                        if down { "↓" } else { "↑" }
                    ));
                }
                let was_captured = st.captured_keys.contains(&vk);
                if up && was_captured {
                    let _ = st.mapping.key(&name, false);
                    st.captured_keys.remove(&vk);
                }
                let was_suspended = st.suspended;
                let allowed = self.sync_input_gate_locked(&mut st);
                let became_suspended = !was_suspended && st.suspended;

                let ret = if PROTECTED_VKS.contains(&vk) {
                    -1
                } else if Self::is_finger_hotkey_locked(&st, vk) {
                    let other_down = st
                        .physical_keys
                        .iter()
                        .any(|&k| k != vk && Self::is_finger_hotkey_locked(&st, k));
                    if first_down && allowed {
                        if !other_down {
                            toggle_finger = true;
                        }
                        st.captured_keys.insert(vk);
                    }
                    if allowed || was_captured {
                        if st.capture_input {
                            1
                        } else {
                            -1
                        }
                    } else {
                        -1
                    }
                } else if allowed && !st.finger_mode && st.mapping.resolve_key(&name).is_some() {
                    if first_down {
                        let ok = st.mapping.key(&name, true).is_ok();
                        if ok {
                            st.captured_keys.insert(vk);
                            self.log_key_event_locked(&mut st, &name, true);
                        }
                    }
                    if st.capture_input && (st.captured_keys.contains(&vk) || was_captured) {
                        1
                    } else {
                        -1
                    }
                } else if was_captured && st.capture_input {
                    1
                } else {
                    -1
                };
                (
                    ret,
                    self.take_drain_locked(&mut st, became_suspended, became_suspended),
                )
            }
        };

        if let Some(reason) = panic_reason {
            drop(_sub);
            self.panic_release(reason);
            return decision;
        }
        self.flush_drain(action);
        if toggle_finger {
            drop(_sub);
            self.toggle_finger_mode(None);
        }
        decision
    }

    fn on_mouse(&self, _n_code: i32, w_param: u32, pt: (i32, i32), mouse_data: u32) -> isize {
        const WM_MOUSEMOVE: u32 = 0x0200;
        const WM_LBUTTONDOWN: u32 = 0x0201;
        const WM_RBUTTONDOWN: u32 = 0x0204;
        const WM_MBUTTONDOWN: u32 = 0x0207;
        const WM_MOUSEWHEEL: u32 = 0x020A;

        let _sub = self.submit_lock.lock().unwrap();
        let mut test_key: Option<(i32, &'static str)> = None;
        let (decision, action) = {
            let mut st = self.input.lock().unwrap();
            if w_param == WM_MOUSEMOVE
                && st.raw_mouse_ready
                && self.hook_ctrl.native_shared.relative_mode.load(Ordering::SeqCst)
                && !st.finger_mode
                && !st.pointer_click
            {
                st.last_mouse = Some(pt);
                (-1isize, DrainAction::default())
            } else {
                let mouse_name = mouse_button_name(w_param, mouse_data);
                let was_captured = mouse_name.is_some_and(|n| st.captured_mouse.contains(n));
                let button_up = mouse_name.is_some() && !is_mouse_down(w_param);
                let swallowed_up = button_up
                    && mouse_name.is_some_and(|n| st.swallowed_mouse.contains(n));
                if button_up {
                    if let Some(n) = mouse_name {
                        st.swallowed_mouse.remove(n);
                        if was_captured {
                            let _ = st.mapping.key(n, false);
                            st.captured_mouse.remove(n);
                        }
                    }
                }

                let was_suspended = st.suspended;
                let allowed = self.sync_input_gate_locked(&mut st);
                let became_suspended = !was_suspended && st.suspended;

                let ret = if button_up {
                    if swallowed_up && mouse_name == Some("MOUSE_LEFT") {
                        if st.finger_down {
                            st.finger_down = false;
                            let pos = st.finger_pos;
                            let _ = st.mapping.touch(TouchAction::Up, 99, pos.0, pos.1);
                        }
                        st.pointer_down_hit = false;
                    }
                    if swallowed_up {
                        1
                    } else {
                        -1
                    }
                } else if !allowed {
                    -1
                } else if w_param == WM_MOUSEMOVE {
                    self.handle_mouse_move_locked(&mut st, pt);
                    -1
                } else if w_param == WM_MOUSEWHEEL {
                    let mapped = self.handle_mouse_wheel_locked(&mut st, wheel_delta(mouse_data));
                    if mapped && st.capture_input {
                        1
                    } else {
                        -1
                    }
                } else if st.finger_mode && w_param == WM_LBUTTONDOWN {
                    if let Some(norm) = self.pointer_to_normalized_locked(&mut st, pt.0, pt.1) {
                        st.finger_down = true;
                        st.finger_pos = norm;
                        let _ = st.mapping.touch(TouchAction::Down, 99, norm.0, norm.1);
                        st.swallowed_mouse.insert("MOUSE_LEFT".into());
                        1
                    } else {
                        -1
                    }
                } else if st.finger_mode && matches!(w_param, WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
                    test_key = Some(if w_param == WM_RBUTTONDOWN {
                        (4, "BACK")
                    } else {
                        (3, "HOME")
                    });
                    if let Some(n) = mouse_name {
                        st.swallowed_mouse.insert(n.into());
                    }
                    1
                } else if st.pointer_click && w_param == WM_LBUTTONDOWN {
                    if let Some(norm) = self.pointer_to_normalized_locked(&mut st, pt.0, pt.1) {
                        if st.pick_mode {
                            self.log(&format!(
                                "拾取坐标 x={:.3} y={:.3}  （\"x\": {:.3}, \"y\": {:.3}）",
                                norm.0, norm.1, norm.0, norm.1
                            ));
                        } else {
                            let _ = st.mapping.touch(TouchAction::Down, 99, norm.0, norm.1);
                            let _ = st.mapping.touch(TouchAction::Up, 99, norm.0, norm.1);
                        }
                        st.pointer_down_hit = true;
                        st.swallowed_mouse.insert("MOUSE_LEFT".into());
                        1
                    } else {
                        st.pointer_down_hit = false;
                        -1
                    }
                } else if st.pointer_click && matches!(w_param, WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
                    test_key = Some(if w_param == WM_RBUTTONDOWN {
                        (4, "BACK")
                    } else {
                        (3, "HOME")
                    });
                    if let Some(n) = mouse_name {
                        st.swallowed_mouse.insert(n.into());
                    }
                    1
                } else if let Some(n) = mouse_name {
                    if !st.finger_mode && st.mapping.resolve_key(n).is_some() {
                        if is_mouse_down(w_param) {
                            let _ = st.mapping.key(n, true);
                            st.captured_mouse.insert(n.into());
                        }
                        if st.capture_input {
                            st.swallowed_mouse.insert(n.into());
                            1
                        } else {
                            -1
                        }
                    } else {
                        -1
                    }
                } else {
                    -1
                };

                (
                    ret,
                    self.take_drain_locked(&mut st, became_suspended, became_suspended),
                )
            }
        };

        self.flush_drain(action);
        if let Some((code, name)) = test_key {
            drop(_sub);
            self.send_test_key(code, name);
        }
        decision
    }

    fn on_raw_mouse(&self, dx: i32, dy: i32) {
        let _sub = self.submit_lock.lock().unwrap();
        let action = {
            let mut st = self.input.lock().unwrap();
            let was_suspended = st.suspended;
            let allowed = self.sync_input_gate_locked(&mut st);
            let became_suspended = !was_suspended && st.suspended;
            if allowed && !st.finger_mode && !st.pointer_click && st.profile.mouse.look {
                let _ = st.mapping.mouse(dx as f64, dy as f64);
            }
            self.take_drain_locked(&mut st, became_suspended, became_suspended)
        };
        self.flush_drain(action);
    }

    fn apply_mouse_capture(&self, native: &mut NativeMouse) {
        let mut st = self.input.lock().unwrap();
        let gate_ok = self.sync_input_gate_locked(&mut st);
        if gate_ok && st.mouse_capture_requested {
            let hwnd = st.mirror_hwnd.unwrap_or(0);
            let geom = self.mirror_client_geometry_locked(&mut st);
            if native.capture(hwnd, geom) {
                st.mouse_capture_error_reported = false;
            } else if !st.mouse_capture_error_reported {
                st.mouse_capture_error_reported = true;
                self.log("指针捕获暂未就绪，正在重试；可按 Alt 或 F12 退出");
            }
        } else {
            native.release();
        }
    }

    fn on_hook_installed(&self, raw_ready: bool) {
        self.input.lock().unwrap().raw_mouse_ready = raw_ready;
    }

    fn on_hook_failed(&self, err_msg: &str) {
        self.log(err_msg);
        self.capture_active.store(false, Ordering::SeqCst);
    }

    fn on_hook_cleanup(&self) {
        let mut st = self.input.lock().unwrap();
        st.raw_mouse_ready = false;
        st.mouse_capture_requested = false;
        self.capture_active.store(false, Ordering::SeqCst);
    }

    fn log(&self, msg: &str) {
        Mapper::log(self, msg);
    }
}
