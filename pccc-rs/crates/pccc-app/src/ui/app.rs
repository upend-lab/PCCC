use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use eframe::egui::{self, Color32, CornerRadius, Pos2, RichText, Stroke, Vec2};
use serde_json::{Map, Value};

use pccc_core::data_paths::resolve_lexical;
use pccc_core::profile::{compile_profile_value, CompiledProfile};
use pccc_core::profile_store::{atomic_write_json, load_profile, save_profile};
use pccc_core::sensitivity::DesktopAlignment;
use pccc_core::video_settings::{
    VideoSettings, VIDEO_BITRATES, VIDEO_FPS, VIDEO_PRESETS, VIDEO_SIZES,
};

use crate::logging::AppLogger;
use crate::mapper::Mapper;

use super::editor::{EditorOutcome, KeyEditorState};
use super::sensitivity_dialog::DesktopSensitivityState;
use super::theme::{
    card_frame, primary_button, quiet_button, setup_fonts_and_style, ACCENT, ACCENT_SOFT,
    BADGE_IDLE_BG, BG, DANGER, DANGER_SOFT, MUTED, SIDEBAR, SIDEBAR_ACTIVE, SIDEBAR_MUTED,
    SIDEBAR_TEXT, SUCCESS, SUCCESS_SOFT, SURFACE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Dashboard,
    Logs,
    Guide,
}

type IoTask = Box<dyn FnOnce() -> Result<IoPayload, String> + Send>;

enum IoPayload {
    Devices(Vec<String>),
    Connected {
        ok: bool,
        devices: Vec<String>,
        serial: Option<String>,
    },
    Unit,
    EditorPng {
        session: (PathBuf, u64, u64),
        source: CompiledProfile,
        png: Vec<u8>,
    },
    ProfileLoaded {
        profile: CompiledProfile,
        path: PathBuf,
    },
    MouseSensitivitySaved {
        session: (PathBuf, u64, u64),
        saved: CompiledProfile,
        sx: f64,
        sy: f64,
    },
    DesktopSensitivitySaved {
        session: (PathBuf, u64, u64),
        saved: CompiledProfile,
        target_sens: f64,
        target_cm360: f64,
    },
}

struct MouseSensitivityModal {
    session: (PathBuf, u64, u64),
    source: Value,
    sx_text: String,
    sy_text: String,
    error: Option<String>,
}

pub struct UsbMapperApp {
    data_dir: PathBuf,
    logger: Arc<AppLogger>,
    mapper: Arc<Mapper>,
    profile: CompiledProfile,
    profile_path: PathBuf,
    profile_generation: u64,
    profile_session: u64,
    settings_path: PathBuf,
    settings: Arc<Mutex<Map<String, Value>>>,
    page: Page,
    status_override: Option<String>,
    selected_device: String,
    device_list: Vec<String>,
    video_size_str: String,
    video_fps_str: String,
    video_bitrate_str: String,
    video_low_latency: bool,
    video_hint: String,
    pick_checked: bool,
    busy: bool,
    job_cancelled: Arc<AtomicBool>,
    io_tx: Sender<Option<IoTask>>,
    io_rx: Receiver<Result<IoPayload, String>>,
    io_thread: Option<JoinHandle<()>>,
    mouse_modal: Option<MouseSensitivityModal>,
    desktop_modal: Option<DesktopSensitivityState>,
    editor: Option<KeyEditorState>,
    fonts_applied: bool,
    cleaned_up: bool,
}

impl UsbMapperApp {
    pub fn new(
        app_dir: PathBuf,
        data_dir: PathBuf,
        logger: Arc<AppLogger>,
        initial_profile_path: PathBuf,
        passthrough: bool,
    ) -> Result<Self, String> {
        logger.log(&format!("数据目录：{}", data_dir.display()));

        let mut profile_path = initial_profile_path;
        let bundled_profiles = resolve_lexical(&app_dir.join("profiles"));
        if profile_path
            .parent()
            .map(resolve_lexical)
            .as_ref()
            == Some(&bundled_profiles)
        {
            let file_name = profile_path
                .file_name()
                .ok_or_else(|| "无效的方案路径".to_string())?;
            let user_profile = data_dir.join("profiles").join(file_name);
            if let Some(parent) = user_profile.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if !user_profile.exists() && profile_path.is_file() {
                let _ = fs::copy(&profile_path, &user_profile);
            }
            profile_path = user_profile;
        }
        profile_path = resolve_lexical(&profile_path);
        let profile = load_profile(&profile_path).map_err(|e| format!("加载配置失败：{e}"))?;

        let mapper = Mapper::new(
            app_dir.clone(),
            data_dir.clone(),
            {
                let l = Arc::clone(&logger);
                Arc::new(move |msg| l.log(msg))
            },
            profile.clone(),
        );
        mapper.set_capture_input(!passthrough);

        let settings_path = data_dir.join("settings.json");
        let mut settings_map = Map::new();
        let mut preferred_serial: Option<String> = None;
        let mut video_settings = VideoSettings::default();
        match fs::read_to_string(&settings_path) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(obj)) => {
                    if let Some(s) = obj.get("serial").and_then(|v| v.as_str()) {
                        preferred_serial = Some(s.to_string());
                    }
                    if let Some(v) = obj.get("video") {
                        match VideoSettings::from_json_value(v) {
                            Ok(vs) => video_settings = vs,
                            Err(err) => logger.log(&format!("设置读取异常，投屏使用默认参数：{err}")),
                        }
                    }
                    settings_map = obj;
                }
                Ok(_) => logger.log("设置读取异常，投屏使用默认参数：根对象不是 JSON 对象"),
                Err(err) => logger.log(&format!("设置读取异常，投屏使用默认参数：{err}")),
            },
            Err(err) => {
                if settings_path.exists() {
                    logger.log(&format!("设置读取异常，投屏使用默认参数：{err}"));
                }
            }
        }
        mapper.set_preferred_serial(preferred_serial.clone());
        mapper.set_video_settings(video_settings);

        let (io_tx, job_rx) = mpsc::channel::<Option<IoTask>>();
        let (res_tx, io_rx) = mpsc::channel::<Result<IoPayload, String>>();
        let mapper_io = Arc::clone(&mapper);
        let logger_io = Arc::clone(&logger);
        let io_thread = thread::Builder::new()
            .name("usbmapper-io".into())
            .spawn(move || {
                while let Ok(Some(task)) = job_rx.recv() {
                    let res = task();
                    let _ = res_tx.send(res);
                }
                mapper_io.shutdown();
                logger_io.shutdown();
            })
            .expect("spawn usbmapper-io");

        logger.log(&format!("当前配置：{}", profile_path.display()));
        logger.log(&format!(
            "ADB：{}",
            mapper
                .adb
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "未找到".into())
        ));
        logger.log(&format!(
            "scrcpy：{}",
            mapper
                .scrcpy
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "未找到".into())
        ));
        logger.log(&format!(
            "server：{}",
            mapper
                .scrcpy_server
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "未找到".into())
        ));

        Ok(Self {
            data_dir,
            logger,
            mapper,
            profile,
            profile_path,
            profile_generation: 0,
            profile_session: 0,
            settings_path,
            settings: Arc::new(Mutex::new(settings_map)),
            page: Page::Dashboard,
            status_override: None,
            selected_device: preferred_serial.unwrap_or_default(),
            device_list: Vec::new(),
            video_size_str: if video_settings.max_size == 0 {
                "原生".into()
            } else {
                video_settings.max_size.to_string()
            },
            video_fps_str: if video_settings.max_fps == 0 {
                "不限".into()
            } else {
                video_settings.max_fps.to_string()
            },
            video_bitrate_str: video_settings.bitrate_mbps.to_string(),
            video_low_latency: video_settings.low_latency,
            video_hint: "自动保存，下次启动镜像生效。实际帧率取决于设备与游戏。".into(),
            pick_checked: false,
            busy: false,
            job_cancelled: Arc::new(AtomicBool::new(false)),
            io_tx,
            io_rx,
            io_thread: Some(io_thread),
            mouse_modal: None,
            desktop_modal: None,
            editor: None,
            fonts_applied: false,
            cleaned_up: false,
        })
    }

    fn run_io(&mut self, task: IoTask) {
        if self.busy {
            self.logger.log("已有后台操作正在执行，请等待或取消");
            return;
        }
        self.busy = true;
        self.job_cancelled.store(false, Ordering::SeqCst);
        self.mapper.cancel_io.clear();
        let _ = self.io_tx.send(Some(task));
    }

    fn cancel_io(&mut self) {
        if self.busy {
            self.job_cancelled.store(true, Ordering::SeqCst);
            self.mapper.cancel_io.cancel();
            self.mapper.panic_release("已取消后台操作");
            self.logger.log("已发出取消请求，正在回收当前操作");
        }
    }

    fn new_profile_session(&mut self) -> (PathBuf, u64, u64) {
        self.profile_session += 1;
        (
            self.profile_path.clone(),
            self.profile_generation,
            self.profile_session,
        )
    }

    fn is_session_current(&self, session: &(PathBuf, u64, u64)) -> bool {
        session
            == &(
                self.profile_path.clone(),
                self.profile_generation,
                self.profile_session,
            )
    }

    fn activate_profile(&mut self, profile: CompiledProfile, path: PathBuf) {
        self.mapper.set_profile(profile.clone());
        self.profile = profile;
        self.profile_path = resolve_lexical(&path);
        self.profile_generation += 1;
        self.profile_session += 1;
    }

    fn apply_profile_session(
        &mut self,
        session: (PathBuf, u64, u64),
        profile: CompiledProfile,
        msg: &str,
    ) {
        if !self.is_session_current(&session) {
            self.logger
                .log(&format!("旧编辑会话已保存，当前方案保持不变：{}", session.0.display()));
            return;
        }
        self.activate_profile(profile, session.0);
        self.logger.log(msg);
    }

    fn save_settings(
        settings_path: &Path,
        settings_lock: &Mutex<Map<String, Value>>,
        changes: BTreeMap<&str, Value>,
    ) -> Result<(), String> {
        let mut guard = settings_lock.lock().unwrap();
        let mut candidate = guard.clone();
        for (k, v) in changes {
            candidate.insert(k.to_string(), v);
        }
        let val = Value::Object(candidate.clone());
        atomic_write_json::<fn(&Value) -> Result<(), pccc_core::profile::ProfileError>>(
            settings_path,
            &val,
            None,
        )
        .map_err(|e| e.to_string())?;
        *guard = candidate;
        Ok(())
    }

    fn video_from_controls(&self) -> Result<VideoSettings, String> {
        let max_size = if self.video_size_str == "原生" {
            0
        } else {
            self.video_size_str
                .parse::<u32>()
                .map_err(|_| "分辨率无效".to_string())?
        };
        let max_fps = if self.video_fps_str == "不限" {
            0
        } else {
            self.video_fps_str
                .parse::<u32>()
                .map_err(|_| "帧率无效".to_string())?
        };
        let bitrate_mbps = self
            .video_bitrate_str
            .parse::<u32>()
            .map_err(|_| "码率无效".to_string())?;
        VideoSettings::new(max_size, max_fps, bitrate_mbps, self.video_low_latency)
            .map_err(|e| e.to_string())
    }

    fn on_video_change(&mut self) -> bool {
        let settings = match self.video_from_controls() {
            Ok(s) => s,
            Err(err) => {
                self.video_hint = format!("画质设置未保存：{err}");
                self.logger.log(&format!("画质设置未保存：{err}"));
                return false;
            }
        };
        let video_val = serde_json::to_value(settings).unwrap_or(Value::Null);
        let mut changes = BTreeMap::new();
        changes.insert("video", video_val);
        if let Err(err) = Self::save_settings(&self.settings_path, &self.settings, changes) {
            self.video_hint = format!("画质设置未保存：{err}");
            self.logger.log(&format!("画质设置未保存：{err}"));
            return false;
        }
        self.mapper.set_video_settings(settings);
        self.video_hint =
            "已保存，下次启动镜像生效。镜像运行中请先关闭投屏窗口，再启动镜像。".into();
        true
    }

    fn drain_io_results(&mut self, ctx: &egui::Context) {
        while let Ok(res) = self.io_rx.try_recv() {
            self.busy = false;
            let cancelled = self.job_cancelled.load(Ordering::SeqCst);
            match res {
                Err(err) => {
                    self.logger.log(&format!("后台操作失败：{err}"));
                }
                Ok(_) if cancelled => {}
                Ok(IoPayload::Devices(devices)) => {
                    self.device_list = devices.clone();
                    if !devices.contains(&self.selected_device) {
                        self.selected_device = if devices.len() == 1 {
                            devices[0].clone()
                        } else {
                            String::new()
                        };
                    }
                    let msg = if devices.is_empty() {
                        "无".into()
                    } else {
                        devices.join(", ")
                    };
                    self.logger.log(&format!("在线设备：{msg}"));
                }
                Ok(IoPayload::Connected {
                    ok,
                    devices,
                    serial,
                }) => {
                    self.device_list = devices;
                    if ok {
                        if let Some(s) = serial {
                            self.selected_device = s.clone();
                            self.status_override = Some(format!("已连接：{s}"));
                        }
                    }
                }
                Ok(IoPayload::Unit) => {}
                Ok(IoPayload::EditorPng {
                    session,
                    source,
                    png,
                }) => {
                    if self.is_session_current(&session) {
                        match KeyEditorState::new(
                            ctx,
                            source,
                            session.0.clone(),
                            &png,
                            session.1,
                            session.2,
                        ) {
                            Ok(ed) => self.editor = Some(ed),
                            Err(err) => self.logger.log(&format!("打开编辑器失败：{err}")),
                        }
                    }
                }
                Ok(IoPayload::ProfileLoaded { profile, path }) => {
                    self.activate_profile(profile, path.clone());
                    self.logger.log(&format!("已加载配置：{}", path.display()));
                }
                Ok(IoPayload::MouseSensitivitySaved {
                    session,
                    saved,
                    sx,
                    sy,
                }) => {
                    self.apply_profile_session(
                        session,
                        saved,
                        &format!("鼠标灵敏度已保存：水平 {sx:.6} / 垂直 {sy:.6}，请重新开始捕获"),
                    );
                }
                Ok(IoPayload::DesktopSensitivitySaved {
                    session,
                    saved,
                    target_sens,
                    target_cm360,
                }) => {
                    self.apply_profile_session(
                        session,
                        saved,
                        &format!(
                            "端游灵敏度对齐已保存：目标 {target_sens} / {target_cm360:.4} cm/360°，请重新开始捕获"
                        ),
                    );
                }
            }
        }
    }

    fn trigger_refresh_devices(&mut self) {
        let m = Arc::clone(&self.mapper);
        self.run_io(Box::new(move || Ok(IoPayload::Devices(m.list_devices()))));
    }

    fn trigger_connect(&mut self) {
        if self.busy {
            return;
        }
        let pref = if self.selected_device.is_empty() {
            None
        } else {
            Some(self.selected_device.clone())
        };
        self.mapper.set_preferred_serial(pref);
        let m = Arc::clone(&self.mapper);
        let sp = self.settings_path.clone();
        let st = Arc::clone(&self.settings);
        self.run_io(Box::new(move || {
            let ok = m.connect();
            let snap = m.ui_snapshot();
            if ok {
                if let Some(ref serial) = snap.serial {
                    let mut ch = BTreeMap::new();
                    ch.insert("serial", Value::String(serial.clone()));
                    let _ = Self::save_settings(&sp, &st, ch);
                }
            }
            Ok(IoPayload::Connected {
                ok,
                devices: m.devices(),
                serial: snap.serial,
            })
        }));
    }

    fn trigger_start_mirror(&mut self) {
        if self.busy {
            return;
        }
        if self.on_video_change() {
            let m = Arc::clone(&self.mapper);
            self.run_io(Box::new(move || {
                let _ = m.start_mirror();
                Ok(IoPayload::Unit)
            }));
        }
    }

    fn trigger_start_hooks(&mut self) {
        let m = Arc::clone(&self.mapper);
        self.run_io(Box::new(move || {
            let _ = m.start_hooks();
            Ok(IoPayload::Unit)
        }));
    }

    fn trigger_stop(&mut self) {
        self.mapper.panic_release("停止捕获");
        if !self.busy {
            let m = Arc::clone(&self.mapper);
            self.run_io(Box::new(move || {
                m.stop_hooks();
                Ok(IoPayload::Unit)
            }));
        }
        self.status_override = Some("已暂停键鼠捕获".into());
    }

    fn trigger_emergency(&mut self) {
        self.mapper.panic_release("界面紧急停止");
        self.status_override = Some("已紧急停止：键鼠已交还电脑".into());
    }

    fn trigger_open_profile(&mut self) {
        if self.busy {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON profile", &["json"])
            .add_filter("All files", &["*"])
            .set_directory(self.data_dir.join("profiles"))
            .pick_file()
        else {
            return;
        };
        let target = resolve_lexical(&path);
        let m = Arc::clone(&self.mapper);
        self.run_io(Box::new(move || {
            let profile = load_profile(&target).map_err(|e| e.to_string())?;
            m.stop_hooks();
            Ok(IoPayload::ProfileLoaded {
                profile,
                path: target,
            })
        }));
    }

    fn trigger_open_editor(&mut self) {
        if self.busy {
            return;
        }
        let session = self.new_profile_session();
        let source = self.profile.clone();
        let m = Arc::clone(&self.mapper);
        self.run_io(Box::new(move || {
            m.stop_hooks();
            m.set_mode_editing();
            let png = m
                .screenshot_png()
                .ok_or_else(|| "未能获取手机截图，请确认 USB 已连接".to_string())?;
            Ok(IoPayload::EditorPng {
                session,
                source,
                png,
            })
        }));
    }

    fn trigger_mouse_sensitivity(&mut self) {
        if self.busy {
            return;
        }
        let session = self.new_profile_session();
        let source = self.profile.raw.clone();
        let sx = self.profile.mouse.sensitivity_x;
        let sy = self.profile.mouse.sensitivity_y;
        self.mouse_modal = Some(MouseSensitivityModal {
            session,
            source,
            sx_text: format!("{sx}"),
            sy_text: format!("{sy}"),
            error: None,
        });
    }

    fn trigger_desktop_sensitivity(&mut self) {
        if self.busy {
            return;
        }
        if !self.profile.mouse.look || self.profile.mouse.pointer_click {
            self.logger
                .log("当前方案为指针模式，请先切换到鼠标控制视角的游戏方案再校准");
            return;
        }
        let session = self.new_profile_session();
        let mouse_map = self
            .profile
            .raw
            .get("mouse")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        self.desktop_modal = Some(DesktopSensitivityState::new(
            mouse_map,
            session.0,
            session.1,
            session.2,
        ));
    }

    fn commit_desktop_alignment(&mut self, alignment: DesktopAlignment, session: (PathBuf, u64, u64)) {
        if self.busy {
            return;
        }
        if !self.is_session_current(&session) {
            self.logger.log("方案或编辑会话已变化，请重新打开端游灵敏度对齐");
            return;
        }
        let mut candidate = self.profile.raw.clone();
        let mouse_map = candidate
            .get("mouse")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        let updated_mouse = alignment.apply_to_map(&mouse_map);
        if let Some(obj) = candidate.as_object_mut() {
            obj.insert("mouse".into(), Value::Object(updated_mouse));
        }
        if let Err(err) = compile_profile_value(&candidate) {
            self.logger.log(&format!("灵敏度应用失败：{err}"));
            return;
        }
        let m = Arc::clone(&self.mapper);
        let target_sens = alignment.target_sensitivity;
        let target_cm360 = alignment.target_cm360();
        self.run_io(Box::new(move || {
            m.stop_hooks();
            let saved = save_profile(&session.0, &candidate).map_err(|e| e.to_string())?;
            Ok(IoPayload::DesktopSensitivitySaved {
                session,
                saved,
                target_sens,
                target_cm360,
            })
        }));
    }

    fn shutdown_once(&mut self) {
        if self.cleaned_up {
            return;
        }
        self.cleaned_up = true;
        self.mapper.cancel_io.cancel();
        self.mapper.panic_release("退出控制器");
        let _ = self.io_tx.send(None);
        if let Some(handle) = self.io_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for UsbMapperApp {
    fn drop(&mut self) {
        self.shutdown_once();
    }
}

impl eframe::App for UsbMapperApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_once();
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.fonts_applied {
            setup_fonts_and_style(ctx);
            self.fonts_applied = true;
        }

        self.drain_io_results(ctx);
        ctx.request_repaint_after(Duration::from_millis(100));

        // If screenshot editor is open, render it full-window and return early
        if let Some(mut editor) = self.editor.take() {
            match editor.show(ctx) {
                Some(EditorOutcome::Saved(saved)) => {
                    let session = (editor.profile_path.clone(), editor.session_gen, editor.session_id);
                    let msg = format!("键位已保存并重新加载：{}", session.0.display());
                    self.apply_profile_session(session, saved, &msg);
                }
                Some(EditorOutcome::Cancelled) => {}
                None => {
                    self.editor = Some(editor);
                }
            }
            return;
        }

        let snap = self.mapper.ui_snapshot();
        if self.busy || snap.capturing {
            self.status_override = None;
        }

        // Left dark sidebar
        egui::SidePanel::left("sidebar")
            .resizable(false)
            .exact_width(184.0)
            .frame(egui::Frame::NONE.fill(SIDEBAR).inner_margin(egui::Margin::symmetric(14, 24)))
            .show(ctx, |ui| {
                // Brand icon + title
                let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), egui::Sense::hover());
                let p = ui.painter_at(icon_rect);
                p.rect_filled(icon_rect, CornerRadius::same(6), ACCENT);
                let ox = icon_rect.left();
                let oy = icon_rect.top();
                p.line_segment([Pos2::new(ox + 11.0, oy + 11.0), Pos2::new(ox + 11.0, oy + 24.0)], Stroke::new(3.0_f32, Color32::WHITE));
                p.line_segment([Pos2::new(ox + 11.0, oy + 24.0), Pos2::new(ox + 18.0, oy + 29.0)], Stroke::new(3.0_f32, Color32::WHITE));
                p.line_segment([Pos2::new(ox + 18.0, oy + 29.0), Pos2::new(ox + 26.0, oy + 24.0)], Stroke::new(3.0_f32, Color32::WHITE));
                p.line_segment([Pos2::new(ox + 26.0, oy + 24.0), Pos2::new(ox + 26.0, oy + 11.0)], Stroke::new(3.0_f32, Color32::WHITE));
                p.line_segment([Pos2::new(ox + 18.0, oy + 8.0), Pos2::new(ox + 18.0, oy + 19.0)], Stroke::new(3.0_f32, Color32::WHITE));

                ui.add_space(10.0);
                ui.label(RichText::new("USB Mapper").size(19.0).strong().color(Color32::WHITE));
                ui.label(RichText::new("键鼠连接，自由掌控").size(11.5).color(SIDEBAR_MUTED));
                ui.add_space(20.0);
                ui.label(
                    RichText::new("工作空间")
                        .size(11.5)
                        .color(Color32::from_rgb(0x6f, 0x81, 0x9f)),
                );
                ui.add_space(6.0);

                for (page, symbol, label) in [
                    (Page::Dashboard, "◈", "设备控制"),
                    (Page::Logs, "≡", "运行日志"),
                    (Page::Guide, "?", "使用指南"),
                ] {
                    let active = self.page == page;
                    let fill = if active { SIDEBAR_ACTIVE } else { SIDEBAR };
                    let fg = if active { Color32::WHITE } else { SIDEBAR_TEXT };
                    let btn = egui::Button::new(
                        RichText::new(format!("{symbol}   {label}")).size(14.0).color(fg),
                    )
                    .fill(fill)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(6));
                    if ui.add_sized([ui.available_width(), 40.0], btn).clicked() {
                        self.page = page;
                    }
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.label(RichText::new("USB 直连  /  本地控制").size(11.5).color(SIDEBAR_MUTED));
                    ui.add_space(8.0);
                    let panic_btn = egui::Button::new(
                        RichText::new("紧急停止  ·  F12")
                            .size(13.0)
                            .color(Color32::from_rgb(0xff, 0xa9, 0xb6)),
                    )
                    .fill(Color32::from_rgb(0x35, 0x26, 0x3a))
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(6));
                    if ui.add_sized([ui.available_width(), 38.0], panic_btn).clicked() {
                        self.trigger_emergency();
                    }
                });
            });

        // Main content area
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG).inner_margin(egui::Margin::symmetric(24, 20)))
            .show(ctx, |ui| {
                // Header
                let (title, subtitle) = match self.page {
                    Page::Dashboard => ("设备控制", "一根数据线，让熟悉的键鼠接管手机。"),
                    Page::Logs => ("运行日志", "连接、投屏与输入事件，在这里追踪。"),
                    Page::Guide => ("使用指南", "连接设备，调好手感，然后开始。"),
                };
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(title).size(24.0).strong());
                        ui.label(RichText::new(subtitle).color(MUTED));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (badge_text, badge_bg, badge_fg) = if self.busy {
                            ("●  处理中", ACCENT_SOFT, ACCENT)
                        } else if snap.capturing {
                            ("●  捕获中", SUCCESS_SOFT, SUCCESS)
                        } else if snap.connected {
                            ("●  设备在线", SUCCESS_SOFT, SUCCESS)
                        } else if snap.link_lost {
                            ("●  连接断开", DANGER_SOFT, DANGER)
                        } else {
                            ("●  等待连接", BADGE_IDLE_BG, MUTED)
                        };
                        egui::Frame::NONE
                            .fill(badge_bg)
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(egui::Margin::symmetric(14, 8))
                            .show(ui, |ui| {
                                ui.label(RichText::new(badge_text).color(badge_fg));
                            });
                    });
                });

                ui.add_space(14.0);

                // Status strip
                let status_text = if self.busy {
                    "后台处理中，界面可继续操作；可取消当前操作".to_string()
                } else if snap.link_lost && !snap.capturing {
                    "连接已断开（USB/镜像掉了），请重新连接".to_string()
                } else if snap.capturing {
                    let timing = if snap.latency.samples > 0 {
                        format!(
                            "排队P95 {:.1}ms · 写入P95 {:.1}ms",
                            snap.latency.queue_p95_ms, snap.latency.send_p95_ms
                        )
                    } else {
                        "等待输入耗时样本".to_string()
                    };
                    format!(
                        "{} · {} · 当前积压 {:.1}ms · F12 退出",
                        snap.mode, timing, snap.oldest_age_ms
                    )
                } else if let Some(ref ovr) = self.status_override {
                    ovr.clone()
                } else if snap.mirrored {
                    "已连接 + 画面就绪，可以开始捕获".to_string()
                } else if snap.connected {
                    format!(
                        "已连接：{}，等待画面镜像",
                        snap.serial.as_deref().unwrap_or("")
                    )
                } else {
                    "未连接".to_string()
                };

                egui::Frame::NONE
                    .fill(ACCENT_SOFT)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(status_text)
                                .color(Color32::from_rgb(0x42, 0x60, 0x9a)),
                        );
                    });

                ui.add_space(14.0);

                let footer_h = 34.0;
                let content_h = (ui.available_height() - footer_h).max(200.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), content_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| match self.page {
                        Page::Dashboard => self.show_dashboard(ui, &snap),
                        Page::Logs => self.show_logs(ui),
                        Page::Guide => self.show_guide(ui),
                    },
                );

                // Footer
                let (_, last_line) = self.logger.snapshot();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(last_line).size(12.0).color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(quiet_button("查看日志 →")).clicked() {
                            self.page = Page::Logs;
                        }
                    });
                });
            });

        self.show_modals(ctx);
    }
}

impl UsbMapperApp {
    fn show_dashboard(&mut self, ui: &mut egui::Ui, snap: &crate::mapper::MapperUiSnapshot) {
        let total_w = ui.available_width();
        let left_w = (total_w - 16.0) * (5.0 / 9.0);
        let right_w = total_w - 16.0 - left_w;

        ui.horizontal_top(|ui| {
            // Left column
            ui.vertical(|ui| {
                ui.set_width(left_w);

                // Card 1: 连接设备
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("连接设备").size(15.0).strong());
                    ui.label(RichText::new("从连接到控制，只需三步。").size(12.0).color(MUTED));
                    ui.add_space(10.0);

                    ui.horizontal(|ui| {
                        let combo_w = (ui.available_width() - 78.0).max(120.0);
                        let selected_label = if self.selected_device.is_empty() {
                            "选择或刷新设备…".to_string()
                        } else {
                            self.selected_device.clone()
                        };
                        egui::ComboBox::from_id_salt("device_combo")
                            .selected_text(selected_label)
                            .width(combo_w)
                            .show_ui(ui, |ui| {
                                for dev in &self.device_list {
                                    ui.selectable_value(&mut self.selected_device, dev.clone(), dev);
                                }
                            });
                        if ui.add(quiet_button("刷新")).clicked() {
                            self.trigger_refresh_devices();
                        }
                    });

                    ui.add_space(10.0);
                    ui.columns(3, |cols| {
                        let steps = [
                            ("01", snap.connected, "连接设备", false),
                            ("02", snap.mirrored, "启动镜像", false),
                            ("03", snap.capturing, "开始捕获", true),
                        ];
                        for (i, (num, ready, label, is_primary)) in steps.into_iter().enumerate() {
                            let state_txt = format!("{num}  {}", if ready { "已就绪" } else { "待就绪" });
                            let state_col = if ready { SUCCESS } else { MUTED };
                            cols[i].label(RichText::new(state_txt).size(11.5).color(state_col));
                            cols[i].add_space(4.0);
                            let btn = if is_primary {
                                primary_button(label)
                            } else {
                                egui::Button::new(label)
                            };
                            if cols[i]
                                .add_sized([cols[i].available_width(), 34.0], btn)
                                .clicked()
                            {
                                match i {
                                    0 => self.trigger_connect(),
                                    1 => self.trigger_start_mirror(),
                                    2 => self.trigger_start_hooks(),
                                    _ => {}
                                }
                            }
                        }
                    });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(quiet_button("停止捕获")).clicked() {
                            self.trigger_stop();
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(quiet_button("取消后台操作")).clicked() {
                                self.cancel_io();
                            }
                        });
                    });
                });

                ui.add_space(14.0);

                // Card 2: 键位与手感
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("键位与手感").size(15.0).strong());
                    ui.label(RichText::new("按自己的习惯，调整每一个操作。").size(12.0).color(MUTED));
                    ui.add_space(10.0);

                    let prof_name = self
                        .profile
                        .name
                        .clone()
                        .unwrap_or_else(|| {
                            self.profile_path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("default")
                                .to_string()
                        });
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("当前方案  /  {prof_name}")).color(ACCENT),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(quiet_button("切换配置")).clicked() {
                                self.trigger_open_profile();
                            }
                        });
                    });

                    ui.add_space(8.0);
                    ui.columns(2, |cols| {
                        if cols[0]
                            .add_sized([cols[0].available_width(), 34.0], egui::Button::new("按键编辑器"))
                            .clicked()
                        {
                            self.trigger_open_editor();
                        }
                        cols[0].add_space(6.0);
                        if cols[0]
                            .add_sized([cols[0].available_width(), 34.0], egui::Button::new("鼠标灵敏度"))
                            .clicked()
                        {
                            self.trigger_mouse_sensitivity();
                        }

                        if cols[1]
                            .add_sized([cols[1].available_width(), 34.0], egui::Button::new("手指模式 · F5"))
                            .clicked()
                        {
                            let on = self.mapper.toggle_finger_mode(None);
                            self.status_override = Some(if on {
                                "手指模式：开（左键=手指按下，按住拖动=滑动）".into()
                            } else {
                                "手指模式：关".into()
                            });
                        }
                        cols[1].add_space(6.0);
                        if cols[1]
                            .add_sized([cols[1].available_width(), 34.0], egui::Button::new("端游灵敏度对齐"))
                            .clicked()
                        {
                            self.trigger_desktop_sensitivity();
                        }
                    });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("连接测试").size(12.0).color(MUTED));
                        if ui.add(quiet_button("点击")).clicked() {
                            self.mapper.send_test_tap(0.5, 0.5);
                        }
                        if ui.add(quiet_button("HOME")).clicked() {
                            self.mapper.send_test_key(3, "HOME");
                        }
                        if ui.add(quiet_button("BACK")).clicked() {
                            self.mapper.send_test_key(4, "BACK");
                        }
                    });

                    ui.add_space(6.0);
                    if ui
                        .checkbox(&mut self.pick_checked, "拾取坐标  ·  点击画面记录位置")
                        .changed()
                    {
                        self.mapper.set_pick_mode(self.pick_checked);
                    }
                });
            });

            ui.add_space(16.0);

            // Right column
            ui.vertical(|ui| {
                ui.set_width(right_w);

                // Card 3: 投屏画质
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("投屏画质").size(15.0).strong());
                    ui.label(RichText::new("流畅度与清晰度，由你决定。").size(12.0).color(MUTED));
                    ui.add_space(10.0);

                    let current_preset = self
                        .video_from_controls()
                        .map(|s| s.preset_name())
                        .unwrap_or("自定义")
                        .to_string();
                    let mut chosen_preset = current_preset.clone();
                    let mut changed = false;

                    egui::Grid::new("video_grid_1")
                        .num_columns(2)
                        .spacing([14.0, 8.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("画质预设").color(MUTED));
                            egui::ComboBox::from_id_salt("video_preset")
                                .selected_text(&chosen_preset)
                                .width(170.0)
                                .show_ui(ui, |ui| {
                                    for (name, _) in VIDEO_PRESETS {
                                        ui.selectable_value(&mut chosen_preset, name.to_string(), name);
                                    }
                                    ui.selectable_value(&mut chosen_preset, "自定义".into(), "自定义");
                                });
                            ui.end_row();
                        });

                    if chosen_preset != current_preset {
                        if let Some((_, (sz, fps, br))) =
                            VIDEO_PRESETS.iter().find(|(n, _)| *n == chosen_preset)
                        {
                            self.video_size_str = if *sz == 0 {
                                "原生".into()
                            } else {
                                sz.to_string()
                            };
                            self.video_fps_str = if *fps == 0 {
                                "不限".into()
                            } else {
                                fps.to_string()
                            };
                            self.video_bitrate_str = br.to_string();
                            changed = true;
                        }
                    }

                    if ui.checkbox(&mut self.video_low_latency, "低延迟镜像").changed() {
                        changed = true;
                    }

                    ui.add_space(4.0);
                    egui::Grid::new("video_grid_2")
                        .num_columns(2)
                        .spacing([14.0, 8.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("分辨率长边").color(MUTED));
                            let prev_sz = self.video_size_str.clone();
                            egui::ComboBox::from_id_salt("video_size")
                                .selected_text(&self.video_size_str)
                                .width(170.0)
                                .show_ui(ui, |ui| {
                                    for s in VIDEO_SIZES {
                                        ui.selectable_value(&mut self.video_size_str, s.into(), s);
                                    }
                                });
                            if self.video_size_str != prev_sz {
                                changed = true;
                            }
                            ui.end_row();

                            ui.label(RichText::new("帧率上限 · FPS").color(MUTED));
                            let prev_fps = self.video_fps_str.clone();
                            egui::ComboBox::from_id_salt("video_fps")
                                .selected_text(&self.video_fps_str)
                                .width(170.0)
                                .show_ui(ui, |ui| {
                                    for f in VIDEO_FPS {
                                        ui.selectable_value(&mut self.video_fps_str, f.into(), f);
                                    }
                                });
                            if self.video_fps_str != prev_fps {
                                changed = true;
                            }
                            ui.end_row();

                            ui.label(RichText::new("码率 · Mbps").color(MUTED));
                            let prev_br = self.video_bitrate_str.clone();
                            egui::ComboBox::from_id_salt("video_bitrate")
                                .selected_text(&self.video_bitrate_str)
                                .width(170.0)
                                .show_ui(ui, |ui| {
                                    for b in VIDEO_BITRATES {
                                        ui.selectable_value(&mut self.video_bitrate_str, b.into(), b);
                                    }
                                });
                            if self.video_bitrate_str != prev_br {
                                changed = true;
                            }
                            ui.end_row();
                        });

                    if changed {
                        self.on_video_change();
                    }

                    ui.add_space(6.0);
                    ui.label(RichText::new(&self.video_hint).size(11.5).color(MUTED));
                });

                ui.add_space(14.0);

                // Card 4: 随时切回电脑
                card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("随时切回电脑").size(15.0).strong());
                    ui.add_space(8.0);
                    egui::Grid::new("hotkey_tips_grid")
                        .num_columns(2)
                        .spacing([18.0, 8.0])
                        .show(ui, |ui| {
                            for (key, desc) in [
                                ("F12", "立即退出键鼠捕获"),
                                ("Alt", "按住，临时释放鼠标"),
                                ("Ctrl + Alt + Q", "紧急停止并释放输入"),
                            ] {
                                ui.label(RichText::new(key).color(ACCENT).strong());
                                ui.label(RichText::new(desc).size(12.0).color(MUTED));
                                ui.end_row();
                            }
                        });
                });
            });
        });
    }

    fn show_logs(&mut self, ui: &mut egui::Ui) {
        card_frame().show(ui, |ui| {
            ui.set_min_size(ui.available_size() - Vec2::splat(36.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new("事件记录").size(15.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(quiet_button("清空显示")).clicked() {
                        self.logger.clear_ui();
                    }
                    if ui.button("复制日志").clicked() {
                        ui.ctx().copy_text(self.logger.full_text());
                        self.logger.set_last_line("日志已复制到剪贴板。");
                    }
                });
            });
            ui.add_space(10.0);

            let (lines, _) = self.logger.snapshot();
            let avail_h = (ui.available_height() - 28.0).max(160.0);
            egui::Frame::NONE
                .fill(SIDEBAR)
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_height(avail_h);
                    egui::ScrollArea::vertical()
                        .stick_to_bottom(true)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for line in lines {
                                ui.label(
                                    RichText::new(line)
                                        .monospace()
                                        .size(12.5)
                                        .color(Color32::from_rgb(0xc2, 0xce, 0xe2)),
                                );
                            }
                        });
                });

            ui.add_space(6.0);
            ui.label(
                RichText::new("清空仅影响本页显示，运行记录仍会保存到本地。")
                    .size(11.5)
                    .color(MUTED),
            );
        });
    }

    fn show_guide(&mut self, ui: &mut egui::Ui) {
        for (num, title, desc) in [
            (
                "01",
                "连接 Android",
                "用 USB 数据线连接手机，打开开发者选项中的 USB 调试，并在手机上允许调试。\n在「设备控制」中刷新设备，然后点击「连接设备」。",
            ),
            (
                "02",
                "启动镜像，调整键位",
                "选择适合设备的投屏画质，点击「启动镜像」。\n打开按键编辑器，拖动键位、摇杆与视角范围；保存后应用到当前方案。",
            ),
            (
                "03",
                "开始捕获，自由切换",
                "点击「开始捕获」，将投屏窗口置于前台。F5 切换手指模式，按住 Alt 临时释放鼠标。\nF12 或 Ctrl + Alt + Q 立即退出捕获；拔线或关闭投屏也会停止捕获。",
            ),
        ] {
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("{num}   {title}")).size(15.0).strong());
                ui.add_space(6.0);
                ui.label(RichText::new(desc).color(MUTED));
            });
            ui.add_space(12.0);
        }
        if ui.add(primary_button("返回设备控制")).clicked() {
            self.page = Page::Dashboard;
        }
    }

    fn show_modals(&mut self, ctx: &egui::Context) {
        // 1. 鼠标灵敏度弹窗
        if let Some(mut modal) = self.mouse_modal.take() {
            let mut keep = true;
            egui::Window::new("鼠标灵敏度")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .max_width(420.0)
                .frame(
                    egui::Frame::window(&ctx.style())
                        .fill(SURFACE)
                        .inner_margin(egui::Margin::same(22)),
                )
                .show(ctx, |ui| {
                    ui.label(RichText::new("调到顺手的速度").size(16.0).strong());
                    ui.label(RichText::new("分别调整水平与垂直视角灵敏度。").color(MUTED));
                    ui.add_space(12.0);
                    egui::Grid::new("mouse_sens_grid")
                        .num_columns(2)
                        .spacing([18.0, 10.0])
                        .show(ui, |ui| {
                            ui.label("水平速度 · X");
                            ui.add(
                                egui::TextEdit::singleline(&mut modal.sx_text).desired_width(170.0),
                            );
                            ui.end_row();

                            ui.label("垂直速度 · Y");
                            ui.add(
                                egui::TextEdit::singleline(&mut modal.sy_text).desired_width(170.0),
                            );
                            ui.end_row();
                        });
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(
                            "数值越小，视角移动越慢。推荐从 0.000300 开始。\n保存会暂停捕获，重新点击「开始捕获」体验。",
                        )
                        .size(11.5)
                        .color(MUTED),
                    );
                    if let Some(ref err) = modal.error {
                        ui.add_space(6.0);
                        ui.label(RichText::new(err).color(DANGER));
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.add(quiet_button("取消")).clicked() {
                            keep = false;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(primary_button("保存并应用")).clicked() {
                                if self.busy {
                                    return;
                                }
                                if !self.is_session_current(&modal.session) {
                                    self.logger.log("方案或编辑会话已变化，请重新打开灵敏度设置");
                                    keep = false;
                                    return;
                                }
                                let attempt = (|| -> Result<(f64, f64, Value), String> {
                                    let sx: f64 = modal
                                        .sx_text
                                        .trim()
                                        .parse()
                                        .map_err(|_| "水平速度须为有效数字".to_string())?;
                                    let sy: f64 = modal
                                        .sy_text
                                        .trim()
                                        .parse()
                                        .map_err(|_| "垂直速度须为有效数字".to_string())?;
                                    let mut cand = modal.source.clone();
                                    let m_obj = cand["mouse"]
                                        .as_object_mut()
                                        .ok_or_else(|| "mouse 必须是对象".to_string())?;
                                    m_obj.insert("sensitivity".into(), Value::from(sx));
                                    m_obj.insert("sensitivity_x".into(), Value::from(sx));
                                    m_obj.insert("sensitivity_y".into(), Value::from(sy));
                                    compile_profile_value(&cand).map_err(|e| e.to_string())?;
                                    Ok((sx, sy, cand))
                                })();
                                match attempt {
                                    Ok((sx, sy, cand)) => {
                                        let m = Arc::clone(&self.mapper);
                                        let session = modal.session.clone();
                                        keep = false;
                                        self.run_io(Box::new(move || {
                                            m.stop_hooks();
                                            let saved = save_profile(&session.0, &cand)
                                                .map_err(|e| e.to_string())?;
                                            Ok(IoPayload::MouseSensitivitySaved {
                                                session,
                                                saved,
                                                sx,
                                                sy,
                                            })
                                        }));
                                    }
                                    Err(err) => {
                                        modal.error = Some(err);
                                    }
                                }
                            }
                        });
                    });
                });
            if keep {
                self.mouse_modal = Some(modal);
            }
        }

        // 2. 端游灵敏度对齐弹窗
        if let Some(mut dlg) = self.desktop_modal.take() {
            match dlg.show(ctx) {
                Some(Ok(alignment)) => {
                    let session = (dlg.session_path, dlg.session_gen, dlg.session_id);
                    self.commit_desktop_alignment(alignment, session);
                }
                Some(Err(())) => {}
                None => {
                    self.desktop_modal = Some(dlg);
                }
            }
        }
    }
}
