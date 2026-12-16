use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use eframe::egui::{self, Color32, CornerRadius, Pos2, RichText, Stroke, Vec2};
use serde_json::Value;

use crate::{
    APP_VERSION,
    backend::{Backend, Command, EditKind, Reply},
    device::is_wireless_serial,
    dialogs::SettingsDialog,
    editor_ui::EditorWindow,
    embedded::{IS_STANDALONE, app_icon_rgba},
    profile::{HoldMode, Profile, ProfileTemplate},
    storage::{
        ProfileEntry, ProfileSession, sanitize_profile_stem, save_profile, scan_profiles,
    },
    theme::{
        ACCENT, ACCENT_SOFT, BADGE_IDLE_BG, BORDER, CARD, DANGER, DANGER_SOFT, MUTED, PANEL, RAIL,
        SIDEBAR_TEXT, SPACE, SUCCESS, SUCCESS_SOFT, TEXT_SOFT, WARN, IconKind, card_frame,
        danger_button, divider, fluent_toggle, icon, inner_frame, keycap_badge, metric_tile,
        primary_button, quiet_button, setup_fonts_and_style, status_pill,
    },
    tray::{TrayAction, trim_working_set},
    updater::{
        REPO_NAME, REPO_OWNER, ReleaseInfo, UpdateOutcome, launch_update_script, open_url,
        spawn_check_update, spawn_install_update,
    },
    video::VideoSettings,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum NavPage {
    Home,
    Profiles,
    Video,
    Logs,
    Update,
}

enum ProfileModal {
    Create {
        name: String,
        template: ProfileTemplate,
        error: String,
    },
    Rename {
        session: ProfileSession,
        source: Profile,
        name: String,
        error: String,
    },
    Delete {
        target: PathBuf,
        display_name: String,
        error: String,
    },
}

pub struct App {
    pub backend: Backend,
    pub profile: Profile,
    pub path: PathBuf,
    pub data_dir: PathBuf,
    pub app_dir: PathBuf,
    pub packaged: bool,
    pub video: VideoSettings,
    logo_texture: Option<egui::TextureHandle>,
    selected_device: String,
    devices: Vec<String>,
    profile_list: Vec<ProfileEntry>,
    profile_modal: Option<ProfileModal>,
    wireless_modal: bool,
    wireless_connect_addr: String,
    wireless_pair_addr: String,
    wireless_pair_code: String,
    video_dirty: bool,
    overlay_opacity: f32,
    update_checking: bool,
    update_installing: bool,
    update_latest: Option<(ReleaseInfo, bool)>,
    update_status: String,
    update_error: String,
    update_progress: Option<(String, u64, Option<u64>)>,
    downloaded_dir: Option<PathBuf>,
    update_tx: crossbeam_channel::Sender<UpdateOutcome>,
    update_rx: crossbeam_channel::Receiver<UpdateOutcome>,
    update_cancel: Arc<AtomicBool>,
    page: NavPage,
    status: String,
    error: String,
    log_lines: VecDeque<String>,
    log_text: String,
    log_dirty: bool,
    last_log: String,
    editors: Vec<EditorWindow>,
    dialogs: Vec<SettingsDialog>,
    pending_save: Option<u64>,
    hidden_in_tray: bool,
    force_exit: bool,
    started: Instant,
    smoke_exit: Option<Duration>,
    smoke_screenshot: Option<PathBuf>,
    smoke_requested: bool,
    profile_pending: Option<PathBuf>,
}

impl App {
    pub fn new(
        ctx: &egui::Context,
        backend: Backend,
        profile: Profile,
        path: PathBuf,
        data_dir: PathBuf,
        app_dir: PathBuf,
        packaged: bool,
        video: VideoSettings,
        selected_device: String,
    ) -> Self {
        setup_fonts_and_style(ctx);
        let wake_ctx = ctx.clone();
        backend.set_wake(Arc::new(move || wake_ctx.request_repaint()));

        let logo_texture = app_icon_rgba().map(|(rgba, w, h)| {
            ctx.load_texture(
                "pcc-brand-logo",
                egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba),
                egui::TextureOptions::LINEAR,
            )
        });
        let overlay_opacity = backend.overlay.opacity();
        let profile_list = scan_profiles(&data_dir, &path, &profile);
        let (update_tx, update_rx) = crossbeam_channel::unbounded();

        let mut app = Self {
            backend,
            profile,
            path,
            data_dir,
            app_dir,
            packaged,
            video,
            logo_texture,
            selected_device,
            devices: vec![],
            profile_list,
            profile_modal: None,
            wireless_modal: false,
            wireless_connect_addr: String::new(),
            wireless_pair_addr: String::new(),
            wireless_pair_code: String::new(),
            video_dirty: false,
            overlay_opacity,
            update_checking: false,
            update_installing: false,
            update_latest: None,
            update_status: "点击右侧按钮或启动后自动检查最新版本".into(),
            update_error: String::new(),
            update_progress: None,
            downloaded_dir: None,
            update_tx,
            update_rx,
            update_cancel: Arc::new(AtomicBool::new(false)),
            page: NavPage::Home,
            status: "连接设备 → 启动镜像 → F12 开启捕获".into(),
            error: String::new(),
            log_lines: VecDeque::new(),
            log_text: String::new(),
            log_dirty: false,
            last_log: "就绪，连接 Android 设备即可开始。".into(),
            editors: vec![],
            dialogs: vec![],
            pending_save: None,
            hidden_in_tray: false,
            force_exit: false,
            started: Instant::now(),
            smoke_exit: None,
            smoke_screenshot: None,
            smoke_requested: false,
            profile_pending: None,
        };
        app.backend.request(Command::Refresh);
        app.start_check_update();
        app
    }

    fn start_check_update(&mut self) {
        if self.update_checking || self.update_installing {
            return;
        }
        self.update_checking = true;
        self.update_error.clear();
        self.update_status = "正在检查 GitHub 最新版本…".into();
        self.update_cancel.store(false, Ordering::Release);
        spawn_check_update(
            APP_VERSION.to_owned(),
            self.update_cancel.clone(),
            self.update_tx.clone(),
            self.backend.wake_fn(),
        );
    }

    fn start_install_update(&mut self, release: ReleaseInfo) {
        if self.update_installing {
            return;
        }
        self.update_installing = true;
        self.update_error.clear();
        self.downloaded_dir = None;
        self.update_progress = Some(("正在连接下载服务器…".into(), 0, release.download_size));
        self.update_status = format!("正在下载 {}…", release.tag);
        self.update_cancel.store(false, Ordering::Release);
        spawn_install_update(
            release,
            self.app_dir.clone(),
            self.data_dir.clone(),
            self.packaged,
            self.update_cancel.clone(),
            self.update_tx.clone(),
            self.backend.wake_fn(),
        );
    }

    pub fn set_smoke(&mut self, exit: Option<Duration>, screenshot: Option<PathBuf>) {
        self.smoke_exit = exit;
        self.smoke_screenshot = screenshot;
    }

    pub fn open_test_editor(&mut self, ctx: &egui::Context, png: &[u8]) -> anyhow::Result<()> {
        let session = ProfileSession {
            path: self.path.clone(),
            generation: 0,
            sequence: 1,
            revision: None,
        };
        self.editors
            .push(EditorWindow::new(ctx, session, self.profile.clone(), png)?);
        Ok(())
    }

    pub fn open_test_dialog(&mut self, kind: EditKind) {
        let session = ProfileSession {
            path: self.path.clone(),
            generation: 0,
            sequence: 2,
            revision: None,
        };
        self.dialogs
            .push(SettingsDialog::new(kind, session, self.profile.clone()));
    }

    fn refresh_profiles(&mut self) {
        self.profile_list = scan_profiles(&self.data_dir, &self.path, &self.profile);
    }

    fn report(&mut self, result: anyhow::Result<()>) {
        if let Err(error) = result {
            self.error = format!("{error:#}");
        } else {
            self.error.clear();
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(action) = self.backend.ui_tray_events.try_recv() {
            match action {
                TrayAction::ShowWindow => {
                    self.hidden_in_tray = false;
                    self.backend.set_ui_visible(true);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                TrayAction::Exit => {
                    self.force_exit = true;
                    self.hidden_in_tray = false;
                    self.backend.set_ui_visible(true);
                    self.update_cancel.store(true, Ordering::Release);
                    self.backend.shutdown();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                _ => {}
            }
        }

        while let Ok(reply) = self.backend.replies.try_recv() {
            match reply {
                Reply::Devices(devices) => {
                    if self.selected_device.is_empty() && devices.len() == 1 {
                        self.selected_device = devices[0].clone();
                    }
                    self.devices = devices;
                }
                Reply::Connected(serial, _) => {
                    self.selected_device = serial;
                    self.status = "已连接，启动镜像后按 F12 开始捕获".into();
                    self.error.clear();
                }
                Reply::MirrorStopped => {
                    self.status = "镜像已关闭，USB 控制保持在线".into();
                }
                Reply::Disconnected => {
                    self.status = "设备已断开".into();
                }
                Reply::Done(message) => {
                    self.status = message;
                    self.error.clear();
                }
                Reply::Error(error) => {
                    self.error = error.clone();
                    if let Some(sequence) = self.pending_save.take() {
                        for e in &mut self.editors {
                            if e.session.sequence == sequence {
                                e.status = error.clone();
                            }
                        }
                        for d in &mut self.dialogs {
                            if d.session.sequence == sequence {
                                d.error = error.clone();
                            }
                        }
                    }
                }
                Reply::Profile(profile, path) => {
                    self.profile = profile;
                    self.path = path;
                    self.refresh_profiles();
                    self.status = "方案已切换".into();
                    self.error.clear();
                    if let Some(sequence) = self.pending_save.take() {
                        for e in &mut self.editors {
                            if e.session.sequence == sequence {
                                e.open = false;
                            }
                        }
                        for d in &mut self.dialogs {
                            if d.session.sequence == sequence {
                                d.open = false;
                            }
                        }
                    }
                }
                Reply::Editing {
                    kind,
                    session,
                    profile,
                    png,
                } => {
                    if kind == EditKind::Editor {
                        match png
                            .as_deref()
                            .ok_or_else(|| anyhow::anyhow!("未取得截图"))
                            .and_then(|png| EditorWindow::new(ctx, session, profile, png))
                        {
                            Ok(editor) => self.editors.push(editor),
                            Err(error) => self.error = format!("{error:#}"),
                        }
                    } else if kind == EditKind::Alignment
                        && (!profile.mouse.look || profile.mouse.pointer_click || profile.is_moba())
                    {
                        self.error = "端游灵敏度对齐仅适用于 FPS 锁视角方案".into();
                    } else {
                        self.dialogs.push(SettingsDialog::new(kind, session, profile));
                    }
                }
            }
        }

        while let Ok(line) = self.backend.logs.try_recv() {
            self.last_log = line.clone();
            self.log_lines.push_back(line);
            if self.log_lines.len() > 500 {
                self.log_lines.pop_front();
            }
            self.log_dirty = true;
        }

        while let Ok(outcome) = self.update_rx.try_recv() {
            match outcome {
                UpdateOutcome::Checked { latest, has_update } => {
                    self.update_checking = false;
                    self.update_error.clear();
                    self.update_status = if has_update {
                        format!("发现新版本 {}（当前 v{}）", latest.tag, APP_VERSION)
                    } else {
                        format!("当前已是最新版本（{}）", latest.tag)
                    };
                    (self.backend.log)(self.update_status.clone());
                    self.update_latest = Some((latest, has_update));
                }
                UpdateOutcome::CheckFailed(err) => {
                    self.update_checking = false;
                    self.update_error = err;
                    self.update_status = "检查更新失败".into();
                }
                UpdateOutcome::Progress {
                    stage,
                    downloaded,
                    total,
                } => {
                    self.update_status = stage.clone();
                    self.update_progress = Some((stage, downloaded, total));
                }
                UpdateOutcome::PreparedRestart {
                    version,
                    script_path,
                } => {
                    self.update_installing = false;
                    self.update_progress = Some(("正在重启并启动新版本…".into(), 1, Some(1)));
                    self.force_exit = true;
                    self.hidden_in_tray = false;
                    self.backend.shutdown();
                    match launch_update_script(&script_path) {
                        Ok(()) => {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(err) => {
                            self.force_exit = false;
                            self.update_error = format!("{err:#}");
                            self.update_status = format!("v{version} 启动更新脚本失败");
                        }
                    }
                }
                UpdateOutcome::DownloadedDevArchive {
                    version,
                    archive_dir,
                } => {
                    self.update_installing = false;
                    self.update_progress = None;
                    self.update_status =
                        format!("源码开发模式下不覆盖目录；已下载并校验 v{version} 至更新目录。");
                    self.downloaded_dir = Some(archive_dir);
                }
                UpdateOutcome::InstallFailed(err) => {
                    self.update_installing = false;
                    self.update_progress = None;
                    self.update_error = err;
                    self.update_status = "下载或安装更新失败".into();
                }
            }
        }
    }

    fn home_page(&mut self, ui: &mut egui::Ui) {
        let busy = self.backend.busy.load(Ordering::Acquire);
        let (connected, serial_opt, mirror_active, usb_label, dev_size, max_fps, metrics_summary) = {
            let s = self.backend.status.lock().unwrap();
            (
                s.serial.is_some(),
                s.serial.clone(),
                s.mirror,
                s.usb.clone(),
                s.device_size,
                s.max_fps,
                s.metrics.summary(),
            )
        };
        let is_wireless = serial_opt.as_deref().is_some_and(is_wireless_serial);
        let (mirror_ready, capturing, finger) = {
            let i = self.backend.input.lock().unwrap();
            (
                mirror_active && i.geometry.is_some() && !i.geometry_pending,
                i.capturing,
                i.finger,
            )
        };

        ui.add_space(4.);

        /* --- KPI strip --- */
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 14.;
            let (fps_text, skipped) = {
                let m = self.backend.status.lock().unwrap().metrics.clone();
                (
                    m.rendered_fps
                        .map(|f| format!("{f:.0}"))
                        .unwrap_or_else(|| "--".into()),
                    m.skipped_frames.unwrap_or(0),
                )
            };
            metric_tile(
                ui,
                "实时帧率",
                &format!("{fps_text} FPS"),
                if skipped == 0 { "流畅" } else { "丢帧" },
                if skipped == 0 { SUCCESS } else { WARN },
            );
            let res_text = dev_size
                .map(|[w, h]| format!("{w}×{h}"))
                .unwrap_or_else(|| "--".into());
            metric_tile(ui, "设备分辨率", &res_text, "手机屏幕", TEXT_SOFT);
            let fps_cap = max_fps
                .map(|f| format!("{f} Hz"))
                .unwrap_or_else(|| "未采样".into());
            metric_tile(ui, "刷新上限", &fps_cap, "硬件支持", TEXT_SOFT);
            let stats = self.backend.scheduler.stats();
            metric_tile(
                ui,
                "Touch 发送",
                &format!("{}", stats.sent),
                &format!("P95 {:.2}ms", stats.send_p95_ms),
                if stats.send_p95_ms < 4.0 { SUCCESS } else { WARN },
            );
        });
        ui.add_space(SPACE);

        /* --- device card --- */
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        icon(ui, IconKind::Phone, 18., if connected { ACCENT } else { MUTED });
                        ui.add_space(8.);
                        ui.label(RichText::new("设备与连接").size(15.5).strong());
                    });
                    ui.add_space(6.);
                    let sub = if connected {
                        let spec = match (dev_size, max_fps) {
                            (Some([w, h]), Some(hz)) => format!("{w}×{h} · {hz}Hz"),
                            (Some([w, h]), None) => format!("{w}×{h}"),
                            _ => String::new(),
                        };
                        if spec.is_empty() {
                            usb_label.clone()
                        } else {
                            format!("{spec} · {usb_label}")
                        }
                    } else {
                        "插入 USB 并允许调试，然后点击右侧连接".into()
                    };
                    ui.label(RichText::new(sub).size(12.0).color(MUTED));
                    ui.add_space(6.);
                    if let Some(serial) = serial_opt.as_ref() {
                        ui.label(
                            RichText::new(format!("序列号 {serial}"))
                                .size(11.0)
                                .color(MUTED)
                                .family(egui::FontFamily::Monospace),
                        );
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let select_width = 170.;
                    egui::ComboBox::from_id_salt("home_device_combo")
                        .selected_text(
                            RichText::new(if self.selected_device.is_empty() {
                                "自动选择设备".to_owned()
                            } else {
                                self.selected_device.clone()
                            })
                            .color(ACCENT),
                        )
                        .width(select_width)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.selected_device,
                                String::new(),
                                "自动选择",
                            );
                            for d in &self.devices {
                                ui.selectable_value(
                                    &mut self.selected_device,
                                    d.clone(),
                                    d.clone(),
                                );
                            }
                        });
                    ui.add_space(8.);
                    if connected {
                        if !is_wireless && ui.add_enabled(!busy, quiet_button("切无线")).clicked() {
                            self.backend.stop_capture();
                            self.backend.request(Command::SwitchToWireless);
                        }
                        if ui.add_enabled(!busy, quiet_button("断开")).clicked() {
                            self.backend.stop_capture();
                            self.backend.request(Command::Disconnect);
                        }
                    } else if ui.add_enabled(!busy, primary_button("连接设备")).clicked() {
                        let preferred =
                            (!self.selected_device.is_empty()).then(|| self.selected_device.clone());
                        self.backend.request(Command::Connect(preferred));
                    }
                    if ui.add_enabled(!busy, quiet_button("无线连接")).clicked() {
                        self.wireless_modal = true;
                    }
                    if ui.add_enabled(!busy, quiet_button("刷新")).clicked() {
                        self.backend.request(Command::Refresh);
                    }
                });
            });

            ui.add_space(14.);
            divider(ui);

            /* pipeline */
            ui.columns(5, |cols| {
                let stage = |col: &mut egui::Ui, label: &str, desc: &str, tone: Color32| {
                    col.vertical(|ui| {
                        ui.horizontal(|ui| {
                            icon(ui, IconKind::Dot, 8., tone);
                            ui.add_space(6.);
                            ui.label(RichText::new(label).size(12.5).strong());
                        });
                        ui.add_space(3.);
                        ui.label(RichText::new(desc).size(11.0).color(MUTED));
                    });
                };
                let mirror_desc = if mirror_active { "运行中" } else { "未启动" };
                let capture_desc = if capturing { "锁定键鼠" } else { "已释放" };
                let full_desc = if self.video.fullscreen { "全屏显示中" } else { "窗口模式" };
                let radial_keys: Vec<String> = self
                    .profile
                    .bindings
                    .iter()
                    .filter(|(_, b)| b.kind == "hold" && b.hold_mode == HoldMode::Radial)
                    .map(|(key, _)| key.clone())
                    .collect();
                let (pill_desc, pill_tone) = if let Some(key) = radial_keys.first() {
                    if radial_keys.len() > 1 {
                        (format!("{} 等 {} 个键", key, radial_keys.len()), ACCENT)
                    } else {
                        (format!("{} 已配置", key), ACCENT)
                    }
                } else {
                    ("未配置打药键".into(), MUTED)
                };

                if mirror_active {
                    if cols[0].add_enabled(!busy, quiet_button("重启镜像")).clicked() {
                        self.video_dirty = false;
                        self.backend.stop_capture();
                        self.backend.request(Command::Mirror(self.video.clone()));
                    }
                } else if cols[0]
                    .add_enabled(!busy && connected, primary_button("启动画面镜像"))
                    .clicked()
                {
                    self.video_dirty = false;
                    self.backend.request(Command::Mirror(self.video.clone()));
                }
                stage(
                    &mut cols[0],
                    "画面镜像",
                    mirror_desc,
                    if mirror_active { SUCCESS } else { MUTED },
                );

                if capturing {
                    if cols[1].add(danger_button("暂停捕获")).clicked() {
                        let res = self.backend.toggle_capture().map(|_| ());
                        self.report(res);
                    }
                } else if cols[1]
                    .add_enabled(mirror_ready, primary_button("开启捕获"))
                    .clicked()
                {
                    let res = self.backend.toggle_capture().map(|_| ());
                    self.report(res);
                }
                stage(
                    &mut cols[1],
                    "键鼠捕获",
                    capture_desc,
                    if capturing { SUCCESS } else { MUTED },
                );

                let finger_lbl = format!("自由触控 {}", if finger { "开" } else { "关" });
                if cols[2]
                    .add_enabled(mirror_ready, quiet_button(&finger_lbl))
                    .clicked()
                {
                    let res = self.backend.toggle_finger();
                    self.report(res);
                }
                if cols[2].add_enabled(mirror_ready && !busy, egui::Button::new("设置自由触控开关键").small()).clicked() {
                    self.backend.request(Command::Edit(EditKind::Editor));
                }
                let finger_key_desc=self.profile.finger_toggle_key.as_deref().map_or("开关键未设置".to_owned(),|key|format!("开关键：{key}"));
                stage(&mut cols[2], "自由触控", &finger_key_desc, TEXT_SOFT);

                if cols[3]
                    .add_enabled(mirror_ready && !radial_keys.is_empty(), quiet_button("打药键"))
                    .clicked()
                {
                    self.backend.request(Command::Edit(EditKind::Editor));
                }
                stage(&mut cols[3], "打药轮盘", pill_desc.as_str(), pill_tone);

                let fullscreen_label = if self.video.fullscreen { "退出全屏" } else { "全屏显示" };
                if cols[4]
                    .add_enabled(mirror_ready && !busy, quiet_button(fullscreen_label))
                    .clicked()
                {
                    self.video.fullscreen = !self.video.fullscreen;
                    self.backend.request(Command::Video(self.video.clone(), false));
                }
                stage(
                    &mut cols[4],
                    "全屏窗口",
                    full_desc,
                    if self.video.fullscreen { ACCENT } else { MUTED },
                );
            });

            if mirror_active {
                ui.add_space(12.);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} · {}", self.video.summary(), metrics_summary))
                            .size(11.5)
                            .color(MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.video_dirty
                            && ui
                                .add_enabled(!busy, primary_button("重启镜像以应用改动"))
                                .clicked()
                        {
                            self.video_dirty = false;
                            self.backend.stop_capture();
                            self.backend.request(Command::Video(self.video.clone(), true));
                        }
                    });
                });
            }
        });
        ui.add_space(SPACE);

        /* --- profile card --- */
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        icon(ui, IconKind::Keyboard, 18., ACCENT);
                        ui.add_space(8.);
                        ui.label(RichText::new("当前键位方案").size(15.5).strong());
                    });
                    ui.add_space(6.);
                    let mode_tip = if self.profile.is_moba() {
                        "MOBA 模式：指向施法 · 右键移动 · 左键攻击"
                    } else if self.profile.mouse.pointer_click {
                        "桌面指针模式：左键直点 · WASD 摇杆"
                    } else {
                        "FPS 视角模式：鼠标锁视角 · WASD 摇杆"
                    };
                    ui.label(RichText::new(mode_tip).size(12.0).color(MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let combo_w = 200.;
                    egui::ComboBox::from_id_salt("home_profile_combo")
                        .selected_text(RichText::new(self.profile.name()).color(ACCENT))
                        .width(combo_w)
                        .show_ui(ui, |ui| {
                            for entry in &self.profile_list {
                                let selected = entry.path == self.path;
                                if ui
                                    .selectable_label(selected, &entry.display_name)
                                    .clicked()
                                    && !selected
                                {
                                    self.profile_pending = Some(entry.path.clone());
                                }
                            }
                        });
                    ui.add_space(8.);
                    if ui.add_enabled(!busy, primary_button("按键编辑器")).clicked() {
                        self.backend.request(Command::Edit(EditKind::Editor));
                    }
                });
            });
        });
        ui.add_space(SPACE);

        /* --- experience toggles --- */
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("体验开关").size(15.5).strong());
            ui.add_space(10.);

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("画面键位叠加").size(13.0).strong());
                    ui.label(
                        RichText::new("在投屏画面上显示键位提示，熟悉后可关闭")
                            .size(11.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut show = self.backend.overlay.is_enabled();
                    if fluent_toggle(ui, &mut show).changed() {
                        let res = self.backend.set_overlay(show);
                        self.report(res);
                    }
                    ui.add_space(10.);
                    let slider = ui.add(
                        egui::Slider::new(&mut self.overlay_opacity, 0.30..=1.0)
                            .fixed_decimals(0)
                            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                            .text("透明度"),
                    );
                    if slider.changed() {
                        self.backend.overlay.set_opacity(self.overlay_opacity);
                    }
                    if slider.drag_stopped() {
                        let res = self.backend.set_overlay_opacity(self.overlay_opacity);
                        self.report(res);
                    }
                });
            });
            divider(ui);

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("点击特效").size(13.0).strong());
                    ui.label(
                        RichText::new("右键收缩箭头、左键红圈与摇杆落点，用于排查断触")
                            .size(11.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut show = self.backend.overlay.click_markers_enabled();
                    if fluent_toggle(ui, &mut show).changed() {
                        let res = self.backend.set_click_markers(show);
                        self.report(res);
                    }
                });
            });
            divider(ui);

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("投屏时息屏").size(13.0).strong());
                    ui.label(
                        RichText::new("镜像就绪自动关闭手机屏幕，防发热烧屏")
                            .size(11.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if fluent_toggle(ui, &mut self.video.turn_screen_off).changed() && !busy {
                        self.backend.request(Command::Video(self.video.clone(), false));
                    }
                });
            });
            divider(ui);

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("手机音频转发").size(13.0).strong());
                    ui.label(
                        RichText::new("手机声音走电脑播放（Android 11+，需重启镜像）")
                            .size(11.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if fluent_toggle(ui, &mut self.video.forward_audio).changed() {
                        self.video_dirty = true;
                        self.backend.request(Command::Video(self.video.clone(), false));
                    }
                });
            });

            if is_wireless && self.video.bitrate_mbps > 16 {
                divider(ui);
                ui.horizontal(|ui| {
                    icon(ui, IconKind::Dot, 8., WARN);
                    ui.add_space(8.);
                    ui.label(
                        RichText::new("当前为无线连接，建议降低码率以获得更稳的 5GHz 低延迟。")
                            .size(11.5)
                            .color(WARN),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(!busy, quiet_button("应用推荐画质")).clicked() {
                            self.video.max_size = 1920;
                            self.video.max_fps = 60;
                            self.video.bitrate_mbps = 12;
                            self.video_dirty = false;
                            self.backend.stop_capture();
                            self.backend
                                .request(Command::Video(self.video.clone(), mirror_active));
                        }
                    });
                });
            }
        });
    }

    fn profiles_page(&mut self, ui: &mut egui::Ui) {
        let busy = self.backend.busy.load(Ordering::Acquire);
        ui.add_space(4.);

        /* --- active profile --- */
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let prof_file = self
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("default.json")
                .to_owned();
            let selected_label = format!("{} ({prof_file})", self.profile.name());
            let mut chosen_path: Option<PathBuf> = None;

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        icon(ui, IconKind::Profiles, 18., ACCENT);
                        ui.add_space(8.);
                        ui.label(RichText::new("方案管理").size(15.5).strong());
                    });
                    ui.add_space(6.);
                    ui.label(
                        RichText::new("支持多游戏独立方案切换、模板新建与导入。")
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(quiet_button("刷新")).clicked() {
                        self.refresh_profiles();
                    }
                    ui.add_space(8.);
                    egui::ComboBox::from_id_salt("profile_selector")
                        .selected_text(RichText::new(selected_label).color(ACCENT))
                        .width(240.)
                        .show_ui(ui, |ui| {
                            for entry in &self.profile_list {
                                let label = format!("{} ({})", entry.display_name, entry.file_name);
                                let selected = entry.path == self.path;
                                if ui.selectable_label(selected, label).clicked() && !selected {
                                    chosen_path = Some(entry.path.clone());
                                }
                            }
                        });
                });
            });
            if let Some(path) = chosen_path {
                if !busy {
                    self.backend.stop_capture();
                    self.backend.request(Command::OpenProfile(path));
                }
            }

            ui.add_space(12.);
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(!busy, primary_button("新建(模板)")).clicked() {
                    let mut idx = self.profile_list.len() + 1;
                    let dir = self.data_dir.join("profiles");
                    while dir.join(format!("方案{idx}.json")).exists() {
                        idx += 1;
                    }
                    self.profile_modal = Some(ProfileModal::Create {
                        name: format!("方案{idx}"),
                        template: ProfileTemplate::MobaLol,
                        error: String::new(),
                    });
                }
                if ui.add_enabled(!busy, quiet_button("重命名")).clicked() {
                    let session = ProfileSession {
                        path: self.path.clone(),
                        generation: 0,
                        sequence: 0,
                        revision: None,
                    };
                    self.profile_modal = Some(ProfileModal::Rename {
                        session,
                        source: self.profile.clone(),
                        name: self.profile.name().to_owned(),
                        error: String::new(),
                    });
                }
                if ui
                    .add_enabled(!busy && self.profile_list.len() > 1, quiet_button("删除"))
                    .clicked()
                {
                    self.profile_modal = Some(ProfileModal::Delete {
                        target: self.path.clone(),
                        display_name: self.profile.name().to_owned(),
                        error: String::new(),
                    });
                }
                let reset_tpl = match prof_file.as_str() {
                    "moba_hok.json" => Some(ProfileTemplate::MobaLol),
                    "default.json" => Some(ProfileTemplate::FpsDefault),
                    "desktop.json" => Some(ProfileTemplate::DesktopPointer),
                    _ => None,
                };
                if let Some(tpl) = reset_tpl {
                    if ui.add_enabled(!busy, quiet_button("恢复最新内置模板")).clicked() {
                        match tpl.build_value(&self.profile.value).and_then(Profile::compile) {
                            Ok(fresh) => {
                                self.backend.stop_capture();
                                self.backend.request(Command::CreateProfile {
                                    path: self.path.clone(),
                                    profile: fresh,
                                });
                            }
                            Err(err) => self.error = format!("{err:#}"),
                        }
                    }
                }
                if ui.add_enabled(!busy, quiet_button("导入 JSON")).clicked() {
                    if let Some(picked) = rfd::FileDialog::new()
                        .add_filter("键位配置", &["json"])
                        .set_directory(self.data_dir.join("profiles"))
                        .pick_file()
                    {
                        self.backend.stop_capture();
                        let profiles_dir = self.data_dir.join("profiles");
                        if picked.parent() == Some(profiles_dir.as_path()) {
                            self.backend.request(Command::OpenProfile(picked));
                        } else if let Ok(loaded) = Profile::load(&picked) {
                            let stem = picked
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("imported");
                            let base = sanitize_profile_stem(stem);
                            let mut cand = profiles_dir.join(format!("{base}.json"));
                            let mut idx = 2usize;
                            while cand.exists() {
                                cand = profiles_dir.join(format!("{base}_{idx}.json"));
                                idx += 1;
                            }
                            self.backend.request(Command::CreateProfile {
                                path: cand,
                                profile: loaded,
                            });
                        } else {
                            self.error = format!("导入失败：{} 格式无效", picked.display());
                        }
                    }
                }
            });
        });
        ui.add_space(SPACE);

        /* --- editors --- */
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("配置工具").size(15.5).strong());
            ui.add_space(10.);
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(!busy, primary_button("按键编辑器")).clicked() {
                    self.backend.request(Command::Edit(EditKind::Editor));
                }
                if ui.add_enabled(!busy, quiet_button("鼠标灵敏度")).clicked() {
                    self.backend.request(Command::Edit(EditKind::Sensitivity));
                }
                if ui.add_enabled(!busy, quiet_button("端游灵敏度对齐")).clicked() {
                    self.backend.request(Command::Edit(EditKind::Alignment));
                }
                if ui.add_enabled(!busy, quiet_button("触控手感")).clicked() {
                    self.backend.request(Command::Edit(EditKind::Motion));
                }
            });
        });
        ui.add_space(SPACE);

        /* --- coordinate picker --- */
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        icon(ui, IconKind::Dot, 8., ACCENT);
                        ui.add_space(8.);
                        ui.label(RichText::new("拾取坐标").size(14.0).strong());
                    });
                    ui.add_space(6.);
                    ui.label(
                        RichText::new("开启后在指针或 MOBA 模式下左键点击画面仅记录归一化坐标，不发送点击。")
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut pick = self.backend.input.lock().unwrap().pick;
                    if fluent_toggle(ui, &mut pick).changed() {
                        self.backend.input.lock().unwrap().pick = pick;
                    }
                });
            });
        });
    }

    fn video_page(&mut self, ui: &mut egui::Ui) {
        let busy = self.backend.busy.load(Ordering::Acquire);
        let (connected, mirror_active, dev_size, max_hz, metrics_summary) = {
            let s = self.backend.status.lock().unwrap();
            (
                s.serial.is_some(),
                s.mirror,
                s.device_size,
                s.max_fps,
                s.metrics.summary(),
            )
        };
        let max_edge = dev_size.map(|[w, h]| w.max(h));

        ui.add_space(4.);

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut changed = false;
            let preset = VideoSettings::presets()
                .iter()
                .find(|(_, v)| {
                    *v == [
                        self.video.max_size,
                        self.video.max_fps,
                        self.video.bitrate_mbps,
                    ]
                })
                .map(|(label, _)| *label)
                .unwrap_or("自定义");

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        icon(ui, IconKind::Video, 18., ACCENT);
                        ui.add_space(8.);
                        ui.label(RichText::new("投屏画质与设备上限").size(15.5).strong());
                    });
                    ui.add_space(6.);
                    let spec_txt = match (dev_size, max_hz) {
                        (Some([w, h]), Some(hz)) => {
                            format!("当前设备屏幕：{w} × {h} · 最高刷新率 {hz} Hz")
                        }
                        (Some([w, h]), None) => format!("当前设备屏幕：{w} × {h}"),
                        _ => "连接设备后将自动标注手机最大分辨率与最高刷新率".into(),
                    };
                    ui.label(
                        RichText::new(spec_txt).size(12.0).color(if connected { ACCENT } else { MUTED }),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if fluent_toggle(ui, &mut self.video.low_latency).changed() {
                        changed = true;
                    }
                    ui.label(RichText::new("低延迟编码").size(12.0).color(MUTED));
                    ui.add_space(6.);
                    egui::ComboBox::from_id_salt("video_preset")
                        .selected_text(preset)
                        .width(150.)
                        .show_ui(ui, |ui| {
                            for (label, [size, fps, bitrate]) in VideoSettings::presets() {
                                if ui.selectable_label(preset == label, label).clicked() {
                                    self.video.max_size = size;
                                    self.video.max_fps = fps;
                                    self.video.bitrate_mbps = bitrate;
                                    changed = true;
                                }
                            }
                        });
                });
            });

            ui.add_space(12.);
            ui.columns(3, |cols| {
                cols[0].label(RichText::new("长边分辨率").size(12.0).color(MUTED));
                let size_label = |size: u32| -> String {
                    if size == 0 {
                        match max_edge {
                            Some(edge) => format!("原生（设备 {edge} px）"),
                            None => "原生".into(),
                        }
                    } else if max_edge.is_some_and(|edge| size > edge) {
                        format!("{size} px（超设备原生）")
                    } else if max_edge == Some(size) {
                        format!("{size} px（设备原生）")
                    } else {
                        format!("{size} px")
                    }
                };
                egui::ComboBox::from_id_salt("video_size")
                    .selected_text(size_label(self.video.max_size))
                    .width(cols[0].available_width() - 8.0)
                    .show_ui(&mut cols[0], |ui| {
                        for size in [0, 720, 1024, 1280, 1600, 1920, 2560, 3840] {
                            changed |= ui
                                .selectable_value(&mut self.video.max_size, size, size_label(size))
                                .changed();
                        }
                    });

                cols[1].label(RichText::new("帧率上限").size(12.0).color(MUTED));
                let fps_label = |fps: u32| -> String {
                    if fps == 0 {
                        match max_hz {
                            Some(hz) => format!("不限（设备最高 {hz} Hz）"),
                            None => "不限".into(),
                        }
                    } else if max_hz == Some(fps) {
                        format!("{fps} FPS（设备最高）")
                    } else if max_hz.is_some_and(|hz| fps > hz) {
                        format!("{fps} FPS（超设备上限）")
                    } else {
                        format!("{fps} FPS")
                    }
                };
                egui::ComboBox::from_id_salt("video_fps")
                    .selected_text(fps_label(self.video.max_fps))
                    .width(cols[1].available_width() - 8.0)
                    .show_ui(&mut cols[1], |ui| {
                        for fps in [30, 60, 90, 120, 144, 165, 240, 0] {
                            changed |= ui
                                .selectable_value(&mut self.video.max_fps, fps, fps_label(fps))
                                .changed();
                        }
                    });

                cols[2].label(RichText::new("视频码率 Mbps").size(12.0).color(MUTED));
                changed |= cols[2]
                    .add(egui::DragValue::new(&mut self.video.bitrate_mbps).range(1..=200))
                    .changed();
            });

            if changed && !busy {
                self.video_dirty = true;
                self.backend.request(Command::Video(self.video.clone(), false));
            }

            if self.video_dirty {
                ui.add_space(12.);
                ui.horizontal(|ui| {
                    icon(ui, IconKind::Dot, 8., ACCENT);
                    ui.add_space(8.);
                    ui.label(
                        RichText::new("配置已保存，重启镜像后生效。").size(12.0).color(ACCENT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!busy && connected, primary_button(
                                if mirror_active { "立即重启镜像" } else { "启动镜像" },
                            ))
                            .clicked()
                        {
                            self.video_dirty = false;
                            self.backend.stop_capture();
                            self.backend.request(Command::Video(self.video.clone(), true));
                        }
                    });
                });
            }

            ui.add_space(14.);
            divider(ui);
            let stats = self.backend.scheduler.stats();
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(metrics_summary).size(11.5).color(MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!(
                            "已发 {} · 合并 {} · 排队 {} · P95 {:.2}ms",
                            stats.sent, stats.coalesced, stats.pending, stats.send_p95_ms
                        ))
                        .size(11.5)
                        .color(MUTED),
                    );
                });
            });
        });
        ui.add_space(SPACE);

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("关闭窗口时最小化到系统托盘").size(14.0).strong());
                    ui.label(
                        RichText::new("点击右上角 × 收进任务栏托盘低内存后台运行，右键托盘图标可彻底退出。")
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut tray = self.backend.close_to_tray.load(Ordering::Acquire);
                    if fluent_toggle(ui, &mut tray).changed() {
                        let res = self.backend.set_close_to_tray(tray);
                        self.report(res);
                    }
                });
            });
        });
    }

    fn logs_page(&mut self, ui: &mut egui::Ui) {
        if self.log_dirty {
            self.log_text = self.log_lines.iter().cloned().collect::<Vec<_>>().join("\n");
            self.log_dirty = false;
        }
        ui.add_space(4.);

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("快捷键").size(15.5).strong());
            ui.add_space(10.);
            for (title, desc, keys) in [
                ("紧急停止捕获", "任意场景强制释放键鼠控制权。", vec!["Ctrl", "Alt", "Q"]),
                ("自定义键位", "捕获一个按键，再选择它要执行的功能。", vec!["点击", "长按", "打药轮盘", "摇杆"]),
                ("全屏显示", "镜像运行中即时切换无边框全屏或窗口。", vec!["控制台"]),
            ] {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(title).size(13.0).strong());
                        ui.label(RichText::new(desc).size(11.5).color(MUTED));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        for k in keys.into_iter().rev() {
                            keycap_badge(ui, k);
                        }
                    });
                });
                ui.add_space(6.);
            }
        });
        ui.add_space(SPACE);

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("运行日志").size(15.5).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(quiet_button("清空")).clicked() {
                        self.log_lines.clear();
                        self.log_text.clear();
                        self.log_dirty = false;
                    }
                    if ui.add(quiet_button("复制")).clicked() {
                        ui.ctx().copy_text(self.log_text.clone());
                    }
                });
            });
            ui.add_space(10.);
            let avail_h = (ui.available_height() - 90.).max(220.);
            inner_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(avail_h);
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        let mut view = self.log_text.as_str();
                        ui.add(
                            egui::TextEdit::multiline(&mut view)
                                .desired_width(f32::INFINITY)
                                .font(egui::TextStyle::Monospace),
                        );
                    });
            });
        });
    }

    fn update_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.);

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!("PCC v{}", APP_VERSION))
                            .size(15.5)
                            .strong(),
                    );
                    let can_self_update = self.packaged
                        && (IS_STANDALONE
                            || self.app_dir.join("PCC.exe").is_file()
                            || self.app_dir.join("pccv1.exe").is_file());
                    let mode_txt = if can_self_update && IS_STANDALONE {
                        "单文件版（校验后自动替换并重新打开）"
                    } else if can_self_update {
                        "发布版（校验后自动替换并重新打开）"
                    } else {
                        "源码开发版（仅下载至更新目录）"
                    };
                    ui.label(
                        RichText::new(format!("{REPO_OWNER}/{REPO_NAME} · {mode_txt} · 免限流直连"))
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !self.update_checking && !self.update_installing,
                            quiet_button(if self.update_checking { "检查中…" } else { "立即检查更新" }),
                        )
                        .clicked()
                    {
                        self.start_check_update();
                    }
                });
            });

            ui.add_space(10.);
            let has_new = self
                .update_latest
                .as_ref()
                .is_some_and(|(_, has_update)| *has_update);
            let status_col = if !self.update_error.is_empty() {
                DANGER
            } else if has_new {
                ACCENT
            } else if self.update_latest.is_some() {
                SUCCESS
            } else {
                MUTED
            };
            ui.label(RichText::new(&self.update_status).color(status_col));

            if let Some((ref stage, downloaded, total)) = self.update_progress {
                ui.add_space(10.);
                let frac = match total {
                    Some(t) if t > 0 => (downloaded as f32 / t as f32).clamp(0.0, 1.0),
                    _ => 0.0,
                };
                let bar_text = match total {
                    Some(t) if t > 1 => format!(
                        "{stage}  {:.0}%  ({:.2} / {:.2} MB)",
                        frac * 100.0,
                        downloaded as f64 / (1024.0 * 1024.0),
                        t as f64 / (1024.0 * 1024.0)
                    ),
                    Some(_) => stage.clone(),
                    None => format!("{stage}  ({:.2} MB)", downloaded as f64 / (1024.0 * 1024.0)),
                };
                ui.add(
                    egui::ProgressBar::new(frac)
                        .desired_width(ui.available_width())
                        .text(bar_text)
                        .animate(self.update_installing),
                );
            }

            if !self.update_error.is_empty() {
                ui.add_space(6.);
                ui.label(RichText::new(&self.update_error).size(12.0).color(DANGER));
            }

            if let Some((latest, has_update)) = self.update_latest.clone() {
                ui.add_space(12.);
                ui.horizontal_wrapped(|ui| {
                    if has_update && latest.download_url.is_some() {
                        let btn_text = if self.update_installing {
                            "正在更新…"
                        } else if self.packaged
                            && (IS_STANDALONE
                                || self.app_dir.join("PCC.exe").is_file()
                                || self.app_dir.join("pccv1.exe").is_file())
                        {
                            "下载并自动更新"
                        } else {
                            "下载最新版本包"
                        };
                        if ui
                            .add_enabled(!self.update_installing, primary_button(btn_text))
                            .clicked()
                        {
                            self.start_install_update(latest.clone());
                        }
                    }
                    if ui.add(quiet_button("查看 Release")).clicked() {
                        if let Err(err) = open_url(&latest.html_url) {
                            self.update_error = format!("{err:#}");
                        }
                    }
                    if let Some(ref dir) = self.downloaded_dir {
                        if ui.add(quiet_button("打开更新目录")).clicked() {
                            if let Err(err) = open_url(&dir.to_string_lossy()) {
                                self.update_error = format!("{err:#}");
                            }
                        }
                    }
                });
            }
        });

        if let Some((latest, _)) = &self.update_latest {
            ui.add_space(SPACE);
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&latest.name).size(15.5).strong());
                    status_pill(ui, &latest.tag, ACCENT_SOFT, ACCENT);
                    if !latest.published_at.is_empty() {
                        ui.label(
                            RichText::new(format!("发布于 {}", latest.published_at))
                                .size(12.0)
                                .color(MUTED),
                        );
                    }
                });
                if let Some(ref asset) = latest.asset_name {
                    let size_txt = latest
                        .download_size
                        .map(|b| format!("{:.2} MB", b as f64 / (1024.0 * 1024.0)))
                        .unwrap_or_else(|| "自动检测大小".into());
                    let hash_txt = latest
                        .download_sha256
                        .as_deref()
                        .map(|h| format!(" · SHA-256 {}…", &h[..h.len().min(12)]))
                        .unwrap_or_default();
                    ui.add_space(6.);
                    ui.label(
                        RichText::new(format!("安装包：{asset}（{size_txt}{hash_txt}）"))
                            .size(12.0)
                            .color(MUTED),
                    );
                }
                if !latest.body.trim().is_empty() {
                    ui.add_space(10.);
                    inner_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical()
                            .max_height(320.)
                            .show(ui, |ui| {
                                ui.label(RichText::new(&latest.body).size(12.5).color(SIDEBAR_TEXT));
                            });
                    });
                }
            });
        }
    }

    fn show_wireless_modal(&mut self, ctx: &egui::Context, busy: bool) {
        if !self.wireless_modal {
            return;
        }
        let mut open = true;
        egui::Window::new("无线连接与配对（Wi-Fi ADB）")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
            .show(ctx, |ui| {
                ui.set_min_width(380.);
                ui.label(
                    RichText::new("建议手机与电脑连接同一 5GHz Wi-Fi（功能与有线完全一致，码率推荐 10~14 Mbps）。")
                        .size(12.0)
                        .color(MUTED),
                );
                ui.add_space(10.);

                ui.label(RichText::new("方式一：直接无线连接").size(13.5).strong());
                ui.label(
                    RichText::new("输入手机「无线调试」主界面的 IP:端口，或已开 5555 端口的局域网 IP。")
                        .size(11.5)
                        .color(MUTED),
                );
                ui.add_space(4.);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.wireless_connect_addr)
                            .hint_text("例如 192.168.1.25:5555 或 192.168.1.25")
                            .desired_width(260.),
                    );
                    if ui
                        .add_enabled(!busy, primary_button("无线连接"))
                        .clicked()
                    {
                        self.backend.stop_capture();
                        self.backend
                            .request(Command::WirelessConnect(self.wireless_connect_addr.clone()));
                        self.wireless_modal = false;
                    }
                });

                ui.add_space(12.);
                ui.separator();
                ui.add_space(10.);

                ui.label(RichText::new("方式二：Android 11+ 免数据线首次配对").size(13.5).strong());
                ui.label(
                    RichText::new("在手机「开发者选项 → 无线调试 → 使用配对码配对」查看以下两项，配对成功后再用方式一连接。")
                        .size(11.5)
                        .color(MUTED),
                );
                ui.add_space(6.);
                egui::Grid::new("wireless_pair_grid")
                    .spacing([10., 8.])
                    .show(ui, |ui| {
                        ui.label("配对 IP:端口");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.wireless_pair_addr)
                                .hint_text("例如 192.168.1.25:37123")
                                .desired_width(220.),
                        );
                        ui.end_row();
                        ui.label("6 位配对码");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.wireless_pair_code)
                                .hint_text("例如 482910")
                                .desired_width(220.),
                        );
                        ui.end_row();
                    });
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("提示：若已插 USB，可直接在控制台点「切无线(拔线玩)」一步到位。")
                            .size(11.5)
                            .color(MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(!busy, quiet_button("执行配对")).clicked() {
                            self.backend.request(Command::WirelessPair {
                                addr: self.wireless_pair_addr.clone(),
                                code: self.wireless_pair_code.clone(),
                            });
                        }
                    });
                });
            });
        if !open {
            self.wireless_modal = false;
        }
    }

    fn show_profile_modals(&mut self, ctx: &egui::Context, busy: bool) {
        let Some(mut modal) = self.profile_modal.take() else {
            return;
        };
        let mut keep = true;
        match &mut modal {
            ProfileModal::Create {
                name,
                template,
                error,
            } => {
                egui::Window::new("从模板新建配置")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
                    .show(ctx, |ui| {
                        ui.label(RichText::new("新建一套独立配置方案").size(15.0).strong());
                        ui.add_space(10.);
                        egui::Grid::new("create_profile_grid")
                            .spacing([12., 10.])
                            .show(ui, |ui| {
                                ui.label("方案名称");
                                ui.add(egui::TextEdit::singleline(name).desired_width(240.));
                                ui.end_row();
                                ui.label("基础模板");
                                egui::ComboBox::from_id_salt("create_profile_tpl")
                                    .selected_text(template.label())
                                    .width(240.)
                                    .show_ui(ui, |ui| {
                                        for tpl in ProfileTemplate::ALL {
                                            ui.selectable_value(template, tpl, tpl.label());
                                        }
                                    });
                                ui.end_row();
                            });
                        if !error.is_empty() {
                            ui.add_space(6.);
                            ui.label(RichText::new(&*error).color(DANGER));
                        }
                        ui.add_space(12.);
                        ui.horizontal(|ui| {
                            if ui.add(quiet_button("取消")).clicked() {
                                keep = false;
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled(!busy, primary_button("创建并切换"))
                                        .clicked()
                                    {
                                        let trimmed = name.trim();
                                        if trimmed.is_empty() {
                                            *error = "请输入方案名称".into();
                                            return;
                                        }
                                        let stem = sanitize_profile_stem(trimmed);
                                        let target =
                                            self.data_dir.join("profiles").join(format!("{stem}.json"));
                                        if target.exists() {
                                            *error = format!(
                                                "已存在同名配置文件（{stem}.json），请换一个名称"
                                            );
                                            return;
                                        }
                                        match template.build_value(&self.profile.value).and_then(
                                            |mut v| {
                                                if let Some(obj) = v.as_object_mut() {
                                                    obj.insert(
                                                        "name".into(),
                                                        Value::String(trimmed.to_owned()),
                                                    );
                                                }
                                                Profile::compile(v)
                                            },
                                        ) {
                                            Ok(profile) => {
                                                self.backend.stop_capture();
                                                self.backend.request(Command::CreateProfile {
                                                    path: target,
                                                    profile,
                                                });
                                                keep = false;
                                            }
                                            Err(err) => *error = format!("{err:#}"),
                                        }
                                    }
                                },
                            );
                        });
                    });
            }
            ProfileModal::Rename {
                session,
                source,
                name,
                error,
            } => {
                egui::Window::new("重命名当前方案")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
                    .show(ctx, |ui| {
                        ui.label(RichText::new("修改方案显示名称").size(15.0).strong());
                        ui.add_space(8.);
                        ui.add(egui::TextEdit::singleline(name).desired_width(300.));
                        if !error.is_empty() {
                            ui.add_space(6.);
                            ui.label(RichText::new(&*error).color(DANGER));
                        }
                        ui.add_space(12.);
                        ui.horizontal(|ui| {
                            if ui.add(quiet_button("取消")).clicked() {
                                keep = false;
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.add_enabled(!busy, primary_button("保存")).clicked() {
                                        let trimmed = name.trim();
                                        if trimmed.is_empty() {
                                            *error = "方案名称不能为空".into();
                                            return;
                                        }
                                        match source.with_value(|v| {
                                            v["name"] = Value::String(trimmed.to_owned());
                                        }) {
                                            Ok(profile) => {
                                                self.backend.stop_capture();
                                                let path = session.path.clone();
                                                match save_profile(&path, &profile, None) {
                                                    Ok(()) => {
                                                        self.backend
                                                            .request(Command::OpenProfile(path));
                                                        keep = false;
                                                    }
                                                    Err(err) => *error = format!("{err:#}"),
                                                }
                                            }
                                            Err(err) => *error = format!("{err:#}"),
                                        }
                                    }
                                },
                            );
                        });
                    });
            }
            ProfileModal::Delete {
                target,
                display_name,
                error,
            } => {
                let fallback = self
                    .profile_list
                    .iter()
                    .find(|e| e.path != *target)
                    .map(|e| e.path.clone());
                egui::Window::new("删除配置方案")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
                    .show(ctx, |ui| {
                        ui.label(RichText::new("确认删除当前配置？").size(15.0).strong());
                        ui.add_space(6.);
                        ui.label(format!("将删除方案「{display_name}」及其备份文件，无法恢复。"));
                        if !error.is_empty() {
                            ui.add_space(6.);
                            ui.label(RichText::new(&*error).color(DANGER));
                        }
                        ui.add_space(12.);
                        ui.horizontal(|ui| {
                            if ui.add(quiet_button("取消")).clicked() {
                                keep = false;
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.add_enabled(!busy, danger_button("确认删除")).clicked() {
                                        let Some(fb) = fallback.clone() else {
                                            *error = "至少保留一套配置方案".into();
                                            return;
                                        };
                                        self.backend.request(Command::DeleteProfile {
                                            target: target.clone(),
                                            fallback: fb,
                                        });
                                        keep = false;
                                    }
                                },
                            );
                        });
                    });
            }
        }
        if keep {
            self.profile_modal = Some(modal);
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);

        // Close button minimizes to Windows system tray instead of exiting when enabled.
        if ctx.input(|i| i.viewport().close_requested())
            && !self.force_exit
            && self.smoke_exit.is_none()
            && self.backend.close_to_tray.load(Ordering::Acquire)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.hidden_in_tray = true;
            self.backend.set_ui_visible(false);
            trim_working_set();
            self.backend.tray.notify(
                "PCC 已在后台运行",
                "已收至右侧任务栏并释放内存。点击托盘图标可恢复主窗口，按 F12 随时开关捕获。",
            );
            (self.backend.log)(
                "PCC 已最小化到任务栏托盘后台运行（点击托盘图标恢复，F12 可随时开关捕获）".into(),
            );
            return;
        }

        // True on-demand rendering:
        // - Hidden in tray: 0 periodic repaints (woken purely by tray Show/Exit).
        // - Visible & live metrics/busy: gentle 500ms refresh (2Hz instead of 10Hz).
        // - Visible & idle: 0 periodic repaints (event-driven via Backend wake callback).
        if !self.hidden_in_tray {
            let mirror_active = self.backend.status.lock().unwrap().mirror;
            let busy = self.backend.busy.load(Ordering::Acquire);
            if mirror_active || busy || self.update_installing || self.smoke_exit.is_some() {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.hidden_in_tray {
            return;
        }
        if let Some(path) = self.profile_pending.take() {
            if !self.backend.busy.load(Ordering::Acquire) {
                self.backend.stop_capture();
                self.backend.request(Command::OpenProfile(path));
            }
        }

        let ctx = ui.ctx().clone();
        let busy = self.backend.busy.load(Ordering::Acquire);
        let (mode, finger, capturing) = {
            let input = self.backend.input.lock().unwrap();
            (input.mode.clone(), input.finger, input.capturing)
        };
        let connected = self.backend.status.lock().unwrap().serial.is_some();
        let (mirror_active, metrics_summary, is_wireless) = {
            let s = self.backend.status.lock().unwrap();
            (
                s.mirror,
                s.metrics.summary(),
                s.serial.as_deref().is_some_and(is_wireless_serial),
            )
        };

        /* -------------------- rail -------------------- */
        egui::Panel::left("pcc_rail")
            .exact_size(236.)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(RAIL)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(egui::Margin::symmetric(14, 16)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(ref tex) = self.logo_texture {
                        ui.add(egui::Image::new(tex).fit_to_exact_size(Vec2::new(38., 38.)));
                    }
                    ui.add_space(10.);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("PCC").size(18.).strong());
                        ui.label(
                            RichText::new(format!("v{APP_VERSION} · PC Controller"))
                                .size(10.5)
                                .color(MUTED),
                        );
                    });
                });
                ui.add_space(14.);

                let (badge_text, badge_bg, badge_fg) = if busy {
                    ("处理中", ACCENT_SOFT, ACCENT)
                } else if capturing {
                    ("捕获中", SUCCESS_SOFT, SUCCESS)
                } else if connected {
                    ("已连接", SUCCESS_SOFT, SUCCESS)
                } else {
                    ("未连接", BADGE_IDLE_BG, MUTED)
                };
                ui.horizontal(|ui| {
                    let dot = if capturing || connected { SUCCESS } else { MUTED };
                    icon(ui, IconKind::Dot, 8., dot);
                    ui.add_space(8.);
                    status_pill(ui, badge_text, badge_bg, badge_fg);
                });
                ui.add_space(16.);
                ui.separator();
                ui.add_space(12.);

                let has_new = self
                    .update_latest
                    .as_ref()
                    .is_some_and(|(_, has_update)| *has_update);

                for (kind, target, label) in [
                    (IconKind::Console, NavPage::Home, "控制台"),
                    (IconKind::Profiles, NavPage::Profiles, "键位方案"),
                    (IconKind::Video, NavPage::Video, "投屏画质"),
                    (IconKind::Logs, NavPage::Logs, "日志与热键"),
                    (IconKind::Update, NavPage::Update, "版本更新"),
                ] {
                    let active = self.page == target;
                    let (item_rect, item_resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 40.),
                        egui::Sense::click(),
                    );
                    let hovered = item_resp.hovered();
                    let item_fill = if active {
                        ACCENT_SOFT
                    } else if hovered {
                        CARD
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter().rect_filled(
                        item_rect,
                        CornerRadius::same(10),
                        item_fill,
                    );
                    if active {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(
                                Pos2::new(item_rect.left(), item_rect.top() + 10.),
                                Vec2::new(3., item_rect.height() - 20.),
                            ),
                            CornerRadius::same(0),
                            ACCENT,
                        );
                    }
                    icon(
                        ui,
                        kind,
                        17.,
                        if active {
                            ACCENT
                        } else if hovered {
                            TEXT_SOFT
                        } else {
                            SIDEBAR_TEXT
                        },
                    );
                    ui.painter().text(
                        Pos2::new(item_rect.left() + 36., item_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        egui::FontId::proportional(13.5),
                        if active { ACCENT } else if hovered { TEXT_SOFT } else { SIDEBAR_TEXT },
                    );
                    if target == NavPage::Update && has_new {
                        ui.painter().circle_filled(
                            Pos2::new(item_rect.right() - 14., item_rect.center().y),
                            3.5,
                            ACCENT,
                        );
                    }
                    if item_resp.clicked() {
                        self.page = target;
                    }
                    ui.add_space(3.);
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    ui.add_sized(
                        Vec2::new(ui.available_width(), 40.),
                        danger_button("紧急停止 · Ctrl+Alt+Q"),
                    );
                });
            });

        /* -------------------- topbar -------------------- */
        egui::Panel::top("pcc_top")
            .exact_size(58.)
            .frame(
                egui::Frame::NONE
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(egui::Margin::symmetric(24, 0)),
            )
            .show(ui, |ui| {
                let (title, subtitle) = match self.page {
                    NavPage::Home => ("控制台", "连接设备，启动镜像，开始键鼠捕获"),
                    NavPage::Profiles => ("键位方案", "切换模板、自定义按键与触控手感"),
                    NavPage::Video => ("投屏画质", "分辨率、帧率、码率与音频"),
                    NavPage::Logs => ("日志与热键", "运行状态、快捷键与问题排查"),
                    NavPage::Update => ("版本更新", "检查并安装最新版本"),
                };
                ui.horizontal_centered(|ui| {
                    ui.label(RichText::new(title).size(15.).strong());
                    ui.add_space(10.);
                    ui.label(RichText::new(subtitle).size(11.5).color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if mirror_active {
                            ui.label(
                                RichText::new(metrics_summary).size(11.5).color(MUTED),
                            );
                            ui.add_space(10.);
                        }
                        if connected {
                            let link = if is_wireless { "无线调试" } else { "USB 调试" };
                            status_pill(ui, link, BADGE_IDLE_BG, TEXT_SOFT);
                        }
                    });
                });
            });

        /* -------------------- status strip -------------------- */
        egui::Panel::bottom("pcc_status")
            .frame(
                egui::Frame::NONE
                    .fill(RAIL)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(egui::Margin::symmetric(20, 7)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} · {}{}",
                            self.status,
                            mode,
                            if finger { " · 手指模式" } else { "" }
                        ))
                        .size(11.5)
                        .color(TEXT_SOFT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(&self.last_log).size(11.5).color(MUTED));
                    });
                });
            });
        /* -------------------- content -------------------- */
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(24, 20)),
            )
            .show(ui, |ui| {
                let rect = ui.available_rect_before_wrap();
                crate::theme::canvas_wash(ui, rect);
                egui::ScrollArea::vertical()
                    .id_salt(("pcc-page", self.page as u8))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if !self.error.is_empty() {
                            egui::Frame::NONE
                                .fill(DANGER_SOFT)
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x59, 0x24, 0x2c)))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(egui::Margin::symmetric(16, 10))
                                .show(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new(&self.error).color(DANGER));
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.add(quiet_button("关闭")).clicked() {
                                                    self.error.clear();
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(12.);
                        }

                        ui.set_width(ui.available_width());
                        match self.page {
                            NavPage::Home => self.home_page(ui),
                            NavPage::Profiles => self.profiles_page(ui),
                            NavPage::Video => self.video_page(ui),
                            NavPage::Logs => self.logs_page(ui),
                            NavPage::Update => self.update_page(ui),
                        }
                    });
            });
        self.show_profile_modals(&ctx, busy);
        self.show_wireless_modal(&ctx, busy);

        let mut saves = vec![];
        for editor in &mut self.editors {
            if editor.open {
                if let Some(profile) = editor.show(&ctx, busy) {
                    saves.push((editor.session.clone(), profile));
                }
            }
        }
        for dialog in &mut self.dialogs {
            if dialog.open {
                if let Some(profile) = dialog.show(&ctx, busy) {
                    saves.push((dialog.session.clone(), profile));
                }
            }
        }
        for (session, profile) in saves {
            let sequence = session.sequence;
            if self.backend.request(Command::Save(session, profile)) {
                self.pending_save = Some(sequence);
            }
        }
        self.editors.retain(|e| e.open);
        self.dialogs.retain(|d| d.open);

        if let Some(duration) = self.smoke_exit {
            if self.started.elapsed() > duration {
                self.force_exit = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if self.smoke_screenshot.is_some()
            && !self.smoke_requested
            && self.started.elapsed() > Duration::from_secs(2)
        {
            let path = self.smoke_screenshot.clone().unwrap();
            let log = self.backend.log.clone();
            ctx.request_screenshot(move |image| {
                std::thread::spawn(move || {
                    let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
                    let [w, h] = image.resolution();
                    if let Err(error) =
                        image::save_buffer(&path, &bytes, w as u32, h as u32, image::ColorType::Rgba8)
                    {
                        log(format!("界面截图失败：{error}"));
                    }
                });
            });
            self.smoke_requested = true;
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.update_cancel.store(true, Ordering::Release);
        self.backend.shutdown();
    }
}
