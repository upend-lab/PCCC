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
    dialogs::SettingsDialog,
    editor_ui::EditorWindow,
    embedded::IS_STANDALONE,
    profile::{Profile, ProfileTemplate},
    storage::{
        ProfileEntry, ProfileSession, sanitize_profile_stem, save_profile, scan_profiles,
    },
    theme::{
        ACCENT, ACCENT_SOFT, ACCENT_TEXT, BADGE_IDLE_BG, BG, BORDER, DANGER, DANGER_SOFT, LOG_BG,
        MUTED, SIDEBAR, SIDEBAR_ACTIVE, SIDEBAR_MUTED, SIDEBAR_TEXT, SUCCESS, SUCCESS_SOFT, TEXT,
        card_frame, danger_button, fluent_toggle, keycap_badge, primary_button, quiet_button,
        setup_fonts_and_style, status_pill,
    },
    updater::{
        REPO_NAME, REPO_OWNER, ReleaseInfo, UpdateOutcome, launch_update_script, open_url,
        spawn_check_update, spawn_install_update,
    },
    video::VideoSettings,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    All,
    Device,
    Profile,
    Video,
    Hotkeys,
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
    selected_device: String,
    devices: Vec<String>,
    profile_list: Vec<ProfileEntry>,
    profile_modal: Option<ProfileModal>,
    video_dirty: bool,
    update_checking: bool,
    update_installing: bool,
    update_latest: Option<(ReleaseInfo, bool)>,
    update_status: String,
    update_error: String,
    downloaded_dir: Option<PathBuf>,
    update_tx: crossbeam_channel::Sender<UpdateOutcome>,
    update_rx: crossbeam_channel::Receiver<UpdateOutcome>,
    update_cancel: Arc<AtomicBool>,
    page: usize,
    section: Section,
    status: String,
    error: String,
    log_lines: VecDeque<String>,
    log_text: String,
    last_log: String,
    editors: Vec<EditorWindow>,
    dialogs: Vec<SettingsDialog>,
    pending_save: Option<u64>,
    started: Instant,
    smoke_exit: Option<Duration>,
    smoke_screenshot: Option<PathBuf>,
    smoke_requested: bool,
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
            selected_device,
            devices: vec![],
            profile_list,
            profile_modal: None,
            video_dirty: false,
            update_checking: false,
            update_installing: false,
            update_latest: None,
            update_status: "正在检查 GitHub 最新版本…".into(),
            update_error: String::new(),
            downloaded_dir: None,
            update_tx,
            update_rx,
            update_cancel: Arc::new(AtomicBool::new(false)),
            page: 0,
            section: Section::All,
            status: "连接 Android → 启动镜像 → 开始捕获".into(),
            error: String::new(),
            log_lines: VecDeque::new(),
            log_text: String::new(),
            last_log: "准备就绪，连接 Android 设备开始使用。".into(),
            editors: vec![],
            dialogs: vec![],
            pending_save: None,
            started: Instant::now(),
            smoke_exit: None,
            smoke_screenshot: None,
            smoke_requested: false,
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
        self.update_status = "正在连接 GitHub 获取最新版本…".into();
        self.update_cancel.store(false, Ordering::Release);
        spawn_check_update(
            APP_VERSION.into(),
            Arc::clone(&self.update_cancel),
            self.update_tx.clone(),
        );
    }

    fn start_install_update(&mut self, release: ReleaseInfo) {
        if self.update_installing {
            return;
        }
        self.update_installing = true;
        self.update_error.clear();
        self.downloaded_dir = None;
        self.update_status = format!("正在下载并校验 {}…", release.tag);
        self.update_cancel.store(false, Ordering::Release);
        spawn_install_update(
            release,
            self.app_dir.clone(),
            self.data_dir.clone(),
            self.packaged,
            Arc::clone(&self.update_cancel),
            self.update_tx.clone(),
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
            sequence: 9999,
            revision: crate::storage::revision(&self.path)?,
        };
        self.editors
            .push(EditorWindow::new(ctx, session, self.profile.clone(), png)?);
        Ok(())
    }

    pub fn open_test_dialog(&mut self, kind: EditKind) {
        let session = ProfileSession {
            path: self.path.clone(),
            generation: 0,
            sequence: 10000 + self.dialogs.len() as u64,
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
            (self.backend.log)(self.error.clone());
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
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
                    self.status = "已连接，启动画面镜像后即可捕获".into();
                    self.error.clear();
                }
                Reply::MirrorStopped => {
                    self.status = "画面镜像已关闭，USB 控制连接仍保持".into();
                }
                Reply::Disconnected => {
                    self.status = "设备已断开，连接后可继续使用".into();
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
                    self.status = "配置已加载，重新开始捕获后生效".into();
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
                        && (!profile.mouse.look || profile.mouse.pointer_click)
                    {
                        self.error =
                            "当前为指针模式，请切换到鼠标控制视角的游戏方案再校准".into();
                    } else {
                        self.dialogs.push(SettingsDialog::new(kind, session, profile));
                    }
                }
            }
        }
        let mut changed = false;
        while let Ok(line) = self.backend.logs.try_recv() {
            self.last_log = line.clone();
            self.log_lines.push_back(line);
            if self.log_lines.len() > 1200 {
                self.log_lines.pop_front();
            }
            changed = true;
        }
        if changed {
            self.log_text = self.log_lines.iter().cloned().collect::<Vec<_>>().join("\n");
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
                    self.update_error = err.clone();
                    self.update_status = "检查更新失败".into();
                }
                UpdateOutcome::PreparedRestart {
                    version,
                    script_path,
                } => {
                    self.update_installing = false;
                    self.backend.stop_capture();
                    match launch_update_script(&script_path) {
                        Ok(()) => {
                            (self.backend.log)(format!(
                                "v{version} 更新已就绪，正在退出并重启应用…"
                            ));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(err) => {
                            self.update_error = format!("{err:#}");
                            self.update_status = "启动更新脚本失败".into();
                        }
                    }
                }
                UpdateOutcome::DownloadedDevArchive {
                    version,
                    archive_dir,
                } => {
                    self.update_installing = false;
                    self.update_status = format!(
                        "源码开发模式下不覆盖代码目录；已下载并解压 v{version} 至更新目录。"
                    );
                    (self.backend.log)(format!(
                        "更新包 v{version} 已解压到：{}",
                        archive_dir.display()
                    ));
                    self.downloaded_dir = Some(archive_dir);
                }
                UpdateOutcome::InstallFailed(err) => {
                    self.update_installing = false;
                    self.update_error = err;
                    self.update_status = "下载或应用更新失败".into();
                }
            }
        }
    }

    fn dashboard(&mut self, ui: &mut egui::Ui) {
        let show_device = matches!(self.section, Section::All | Section::Device);
        let show_profile = matches!(self.section, Section::All | Section::Profile);
        let show_video = matches!(self.section, Section::All | Section::Video);
        let show_hotkeys = matches!(self.section, Section::All | Section::Hotkeys);

        if show_device {
            self.connection(ui);
        }
        if show_profile {
            self.mapping(ui);
        }
        if show_video {
            self.video_controls(ui);
        }
        if show_hotkeys {
            self.escape_help(ui);
        }
    }

    fn connection(&mut self, ui: &mut egui::Ui) {
        let busy = self.backend.busy.load(Ordering::Acquire);
        let (connected, mirror_active, usb_label) = {
            let s = self.backend.status.lock().unwrap();
            (s.serial.is_some(), s.mirror, s.usb.clone())
        };
        let (mirror_ready, capturing) = {
            let i = self.backend.input.lock().unwrap();
            (
                mirror_active && i.geometry.is_some() && !i.geometry_pending,
                i.capturing,
            )
        };

        ui.label(RichText::new("设备与镜像").size(15.5).strong().color(TEXT));
        ui.add_space(6.);

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Android 设备").size(14.0).strong());
                    ui.label(
                        RichText::new("选择已开启 USB 调试的手机，完成连接、镜像与键鼠捕获。")
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!busy, quiet_button("刷新")).clicked() {
                        self.backend.request(Command::Refresh);
                    }
                    egui::ComboBox::from_id_salt("device")
                        .selected_text(if self.selected_device.is_empty() {
                            "选择 Android 设备"
                        } else {
                            &self.selected_device
                        })
                        .width(210.)
                        .show_ui(ui, |ui| {
                            for device in &self.devices {
                                ui.selectable_value(&mut self.selected_device, device.clone(), device);
                            }
                        });
                });
            });

            ui.add_space(12.);
            ui.columns(3, |cols| {
                let mirror_status = if mirror_ready {
                    ("已就绪", SUCCESS)
                } else if mirror_active {
                    ("启动中", ACCENT)
                } else {
                    ("待就绪", MUTED)
                };
                let steps = [
                    (
                        "01",
                        if connected { "已连接" } else { "待就绪" },
                        if connected { SUCCESS } else { MUTED },
                        if connected { "断开连接" } else { "连接设备" },
                        false,
                        !busy,
                    ),
                    (
                        "02",
                        mirror_status.0,
                        mirror_status.1,
                        if mirror_active { "停止镜像" } else { "启动镜像" },
                        false,
                        !busy && connected,
                    ),
                    (
                        "03",
                        if capturing { "捕获中" } else { "待就绪" },
                        if capturing { SUCCESS } else { MUTED },
                        if capturing { "停止捕获" } else { "开始捕获" },
                        true,
                        capturing || (!busy && mirror_ready),
                    ),
                ];
                for (i, (num, st_txt, st_col, btn_txt, is_primary, enabled)) in
                    steps.into_iter().enumerate()
                {
                    cols[i].label(RichText::new(format!("{num}  {st_txt}")).size(11.5).color(st_col));
                    cols[i].add_space(4.);
                    let btn = if is_primary {
                        primary_button(btn_txt)
                    } else {
                        quiet_button(btn_txt)
                    };
                    if cols[i]
                        .add_enabled(enabled, btn)
                        .clicked()
                    {
                        match i {
                            0 => {
                                if connected {
                                    self.video_dirty = false;
                                    self.backend.request(Command::Disconnect);
                                } else {
                                    self.backend.request(Command::Connect(
                                        (!self.selected_device.is_empty())
                                            .then(|| self.selected_device.clone()),
                                    ));
                                }
                            }
                            1 => {
                                if mirror_active {
                                    self.backend.request(Command::StopMirror);
                                } else {
                                    self.video_dirty = false;
                                    self.backend.request(Command::Mirror(self.video.clone()));
                                }
                            }
                            2 => {
                                if capturing {
                                    self.backend.stop_capture();
                                    self.status = "已停止捕获，电脑输入恢复正常".into();
                                } else {
                                    let result = self.backend.start_capture();
                                    self.report(result);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            });

            ui.add_space(10.);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("连接测试").size(12.0).color(MUTED));
                for (label, command) in [
                    ("点击", Command::TestTap),
                    ("HOME", Command::AndroidKey(3)),
                    ("BACK", Command::AndroidKey(4)),
                ] {
                    if ui.add_enabled(!busy && connected, quiet_button(label)).clicked() {
                        self.backend.request(command);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(busy, quiet_button("取消后台操作")).clicked() {
                        self.backend.cancel_operation();
                    }
                    if !usb_label.is_empty() {
                        ui.label(RichText::new(&usb_label).size(12.0).color(MUTED));
                    }
                });
            });
        });
        ui.add_space(14.);
    }

    fn mapping(&mut self, ui: &mut egui::Ui) {
        let busy = self.backend.busy.load(Ordering::Acquire);
        ui.label(RichText::new("键位与方案").size(15.5).strong().color(TEXT));
        ui.add_space(6.);

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let prof_file = self
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("default.json");
            let selected_label = format!("{} ({prof_file})", self.profile.name());
            let mut chosen_path: Option<PathBuf> = None;

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("当前配置方案").size(14.0).strong());
                    ui.label(
                        RichText::new("支持下拉直接切换多套方案，或从内置模板新建独立配置。")
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(quiet_button("刷新")).clicked() {
                        self.refresh_profiles();
                    }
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

            ui.add_space(8.);
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, quiet_button("新建(模板)")).clicked() {
                    let mut idx = self.profile_list.len() + 1;
                    let dir = self.data_dir.join("profiles");
                    while dir.join(format!("方案{idx}.json")).exists() {
                        idx += 1;
                    }
                    self.profile_modal = Some(ProfileModal::Create {
                        name: format!("方案{idx}"),
                        template: ProfileTemplate::FpsDefault,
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
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!busy, quiet_button("导入")).clicked() {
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

            ui.add_space(10.);
            ui.columns(5, |cols| {
                if cols[0]
                    .add_enabled(!busy, quiet_button("按键编辑器"))
                    .clicked()
                {
                    self.backend.request(Command::Edit(EditKind::Editor));
                }
                if cols[1]
                    .add_enabled(!busy, quiet_button("鼠标灵敏度"))
                    .clicked()
                {
                    self.backend.request(Command::Edit(EditKind::Sensitivity));
                }
                if cols[2]
                    .add_enabled(!busy, quiet_button("端游灵敏度对齐"))
                    .clicked()
                {
                    self.backend.request(Command::Edit(EditKind::Alignment));
                }
                if cols[3]
                    .add_enabled(!busy, quiet_button("触控手感"))
                    .clicked()
                {
                    self.backend.request(Command::Edit(EditKind::Motion));
                }
                if cols[4].add(quiet_button("手指模式 · Alt")).clicked() {
                    let result = self.backend.toggle_finger();
                    self.report(result);
                }
            });

            ui.add_space(10.);
            if self.profile.is_moba() {
                ui.label(
                    RichText::new("LOL / MOBA 模式：左键平A（按住连A），右键移动（按住跟手 / 单点行走），S 急停，Q/W/E 指向施法（右键或 Esc 取消），F 方向闪现；按住 Shift+左键临时直点界面/小地图，Alt 切换完整手指模式。")
                        .size(12.0)
                        .color(MUTED),
                );
            } else {
                ui.label(
                    RichText::new("背包自动释放鼠标，Esc 关闭已识别的背包 / 地图；Alt 手动接管。")
                        .size(12.0)
                        .color(MUTED),
                );
                if !self.profile.bindings.contains_key(&self.profile.panels.map_key) {
                    ui.add_space(4.);
                    ui.label(
                        RichText::new(
                            "地图 M 尚未标定：打开按键编辑器 → 设置地图按钮 · M → 点击游戏地图按钮 → 保存。",
                        )
                        .size(12.0)
                        .color(DANGER),
                    );
                }
            }
        });

        ui.add_space(6.);
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("画面键位显示").size(14.0).strong());
                    ui.label(
                        RichText::new("在投屏画面上叠加半透明键位提示（鼠标穿透，不拦截点击），熟悉键位后可随时关闭。")
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut show = self.backend.overlay.is_enabled();
                    if fluent_toggle(ui, &mut show).changed() {
                        let result = self.backend.set_overlay(show);
                        self.report(result);
                    }
                });
            });
            ui.add_space(8.);
            ui.separator();
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("鼠标点击标识（LOL 定位动画）").size(14.0).strong());
                    ui.label(
                        RichText::new("右键移动显示绿色收缩箭头、左键平A显示红色光圈，并在摇杆上实时标出虚拟手指落点以排查断触。")
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut show = self.backend.overlay.click_markers_enabled();
                    if fluent_toggle(ui, &mut show).changed() {
                        let result = self.backend.set_click_markers(show);
                        self.report(result);
                    }
                });
            });
        });

        ui.add_space(6.);
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("拾取坐标").size(14.0).strong());
                    ui.label(
                        RichText::new("拾取坐标需使用指针点击方案；开启后点击画面只记录位置，不发送点击。")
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
        ui.add_space(14.);
    }

    fn video_controls(&mut self, ui: &mut egui::Ui) {
        let busy = self.backend.busy.load(Ordering::Acquire);
        let (connected, mirror_active) = {
            let s = self.backend.status.lock().unwrap();
            (s.serial.is_some(), s.mirror)
        };
        ui.label(RichText::new("投屏画质").size(15.5).strong().color(TEXT));
        ui.add_space(6.);

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut changed = false;
            let preset = VideoSettings::presets()
                .iter()
                .find(|(_, v)| *v == [self.video.max_size, self.video.max_fps, self.video.bitrate_mbps])
                .map(|(label, _)| *label)
                .unwrap_or("自定义");

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("画质预设与低延迟编码").size(14.0).strong());
                    ui.label(
                        RichText::new("画面与输入通道独立设置；修改后可点击下方按钮重启镜像生效。")
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if fluent_toggle(ui, &mut self.video.low_latency).changed() {
                        changed = true;
                    }
                    ui.add_space(8.);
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

            ui.add_space(10.);
            ui.columns(3, |cols| {
                cols[0].label(RichText::new("长边分辨率").size(12.0).color(MUTED));
                egui::ComboBox::from_id_salt("video_size")
                    .selected_text(if self.video.max_size == 0 {
                        "原生".into()
                    } else {
                        format!("{} px", self.video.max_size)
                    })
                    .width(cols[0].available_width() - 8.0)
                    .show_ui(&mut cols[0], |ui| {
                        for size in [0, 720, 1024, 1280, 1600, 1920, 2560, 3840] {
                            changed |= ui
                                .selectable_value(
                                    &mut self.video.max_size,
                                    size,
                                    if size == 0 {
                                        "原生".into()
                                    } else {
                                        size.to_string()
                                    },
                                )
                                .changed();
                        }
                    });

                cols[1].label(RichText::new("帧率上限").size(12.0).color(MUTED));
                egui::ComboBox::from_id_salt("video_fps")
                    .selected_text(if self.video.max_fps == 0 {
                        "不限".into()
                    } else {
                        format!("{} FPS", self.video.max_fps)
                    })
                    .width(cols[1].available_width() - 8.0)
                    .show_ui(&mut cols[1], |ui| {
                        for fps in [30, 60, 90, 120, 144, 165, 240, 0] {
                            changed |= ui
                                .selectable_value(
                                    &mut self.video.max_fps,
                                    fps,
                                    if fps == 0 {
                                        "不限".into()
                                    } else {
                                        fps.to_string()
                                    },
                                )
                                .changed();
                        }
                    });

                cols[2].label(RichText::new("视频码率 Mbps").size(12.0).color(MUTED));
                changed |= cols[2]
                    .add(egui::DragValue::new(&mut self.video.bitrate_mbps).range(1..=200))
                    .changed();
            });

            ui.add_space(10.);
            ui.separator();
            ui.add_space(8.);
            let mut screen_power_changed = false;
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("投屏时关闭手机屏幕（息屏省电）").size(13.5).strong());
                    ui.label(
                        RichText::new("镜像就绪后自动关闭手机物理屏幕以减少发热和烧屏，停止镜像或关闭软件时自动亮屏；支持投屏中实时切换。")
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if fluent_toggle(ui, &mut self.video.turn_screen_off).changed() {
                        screen_power_changed = true;
                    }
                });
            });

            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("转发手机音频到电脑播放").size(13.5).strong());
                    ui.label(
                        RichText::new("将手机游戏声音通过 USB 转发到电脑耳机/音箱并静音手机（需 Android 11+，切换后点重启镜像生效）。")
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if fluent_toggle(ui, &mut self.video.forward_audio).changed() {
                        changed = true;
                    }
                });
            });

            if (changed || screen_power_changed) && !busy {
                if changed {
                    self.video_dirty = true;
                }
                self.backend.request(Command::Video(self.video.clone(), false));
            }

            if self.video_dirty {
                ui.add_space(10.);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("画质配置已保存，点击右侧按钮立即应用。")
                            .size(12.0)
                            .color(ACCENT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (label, enabled) = if !connected {
                            ("重启镜像（需先连接设备）", false)
                        } else if mirror_active {
                            ("重启镜像（应用新画质）", !busy)
                        } else {
                            ("启动镜像（应用新画质）", !busy)
                        };
                        if ui.add_enabled(enabled, primary_button(label)).clicked() {
                            self.video_dirty = false;
                            self.backend.request(Command::Video(self.video.clone(), true));
                        }
                    });
                });
            }

            ui.add_space(10.);
            let status = self.backend.status.lock().unwrap().clone();
            let stats = self.backend.scheduler.stats();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(status.metrics.summary()).size(12.0).color(TEXT));
                if let Some([w, h]) = status.device_size {
                    ui.label(RichText::new(format!("· 坐标 {w}×{h}")).size(12.0).color(MUTED));
                }
                if !status.metrics.encoder.is_empty() {
                    ui.label(
                        RichText::new(format!("· 编码器 {}", status.metrics.encoder))
                            .size(12.0)
                            .color(MUTED),
                    );
                }
            });
            ui.label(
                RichText::new(format!(
                    "已发 {} · 合并 {} · 队列 {} · 丢弃 {} · 队列P95 {:.2} ms · 发送P95 {:.2} ms",
                    stats.sent,
                    stats.coalesced,
                    stats.pending,
                    stats.dropped,
                    stats.queue_p95_ms,
                    stats.send_p95_ms
                ))
                .size(11.5)
                .color(MUTED),
            );
        });
        ui.add_space(14.);
    }

    fn escape_help(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("快捷键").size(15.5).strong().color(TEXT));
        ui.add_space(6.);

        for (title, desc, keys) in [
            ("退出键鼠捕获", "立即释放键鼠控制权并恢复电脑输入。", vec!["F12"]),
            ("关闭背包 / 地图", "点击已识别界面关闭按钮并恢复视角控制。", vec!["Esc"]),
            ("切换手指模式", "单独按下松开切换触控模式；Alt+Tab 照常转发。", vec!["Alt"]),
            ("紧急停止热键", "任何情况下按下均可强制停止并释放输入。", vec!["Ctrl", "Alt", "Q"]),
        ] {
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(title).size(14.0).strong());
                        ui.label(RichText::new(desc).size(12.0).color(MUTED));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        for k in keys.into_iter().rev() {
                            keycap_badge(ui, k);
                        }
                    });
                });
            });
            ui.add_space(6.);
        }
    }

    fn log_page(&mut self, ui: &mut egui::Ui) {
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("事件记录").size(15.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(quiet_button("清空显示")).clicked() {
                        self.log_lines.clear();
                        self.log_text.clear();
                    }
                    if ui.add(quiet_button("复制日志")).clicked() {
                        ui.ctx().copy_text(self.log_text.clone());
                    }
                });
            });
            ui.add_space(10.);
            let avail_h = (ui.available_height() - 120.).max(260.);
            egui::Frame::NONE
                .fill(LOG_BG)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(14)
                .show(ui, |ui| {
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

    fn guide(&mut self, ui: &mut egui::Ui) {
        for (title, body) in [
            (
                "01  连接与授权",
                "手机开启开发者选项和 USB 调试，使用能传数据的 USB 线连接电脑，在手机上允许调试。刷新列表，选择设备后连接。",
            ),
            (
                "02  镜像与捕获",
                "启动镜像，等日志显示视频与设备坐标已同步，再开始捕获。只有镜像在前台时键鼠映射生效。F12 或 Ctrl+Alt+Q 可随时释放；关闭镜像不会断开 USB 控制连接。",
            ),
            (
                "03  多套配置与模板",
                "在「键位与方案」点击「新建(模板)」，选择基础模板并命名即可创建独立方案；平时直接在下拉框切换不同游戏方案，无需手动找文件夹。",
            ),
            (
                "04  手指模式与背包",
                "Tab / M 按下时立即进入手指模式，随后识别画面确认；2.5 秒内未确认会回退。Esc 或界面键点击 × 关闭。Alt 可随时手动接管。",
            ),
            (
                "05  键位与灵敏度",
                "打开按键编辑器调整按键与摇杆位置；「鼠标灵敏度」「端游灵敏度对齐」「触控手感」可分别精调。修改投屏画质后点「重启镜像」即可立即生效。",
            ),
            (
                "06  王者荣耀 · LOL 模式",
                "在方案下拉框选择「王者荣耀 · LOL 模式」或用模板新建：左键平A（单点走A / 按住连A），右键按住/单点移动，S 急停，Q/W/E 按住瞄准松手释放（右键或 Esc 取消施法），F 鼠标方向瞬发闪现，D 恢复，B 回城，A 补刀，C 推塔；按住 Shift+左键可临时直接点商店与拖动小地图，Alt 切换完整手指模式。可在「画面键位显示」随时开关投屏上的键位提示。",
            ),
        ] {
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(title).size(14.5).strong());
                ui.add_space(4.);
                ui.label(RichText::new(body).color(MUTED));
            });
            ui.add_space(8.);
        }
    }

    fn update_page(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("应用内更新").size(15.5).strong().color(TEXT));
        ui.add_space(6.);

        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!("当前版本  v{}", APP_VERSION))
                            .size(14.5)
                            .strong(),
                    );
                    let can_self_update =
                        self.packaged && (IS_STANDALONE || self.app_dir.join("pccv1.exe").is_file());
                    let mode_txt = if can_self_update && IS_STANDALONE {
                        "运行模式：单文件版（下载校验通过后自动替换并重启）"
                    } else if can_self_update {
                        "运行模式：发布版（下载校验通过后自动替换并重启）"
                    } else {
                        "运行模式：源码开发版（下载并校验至更新目录，不覆盖源码）"
                    };
                    ui.label(
                        RichText::new(format!("GitHub 仓库：{REPO_OWNER}/{REPO_NAME} · {mode_txt}"))
                            .size(12.0)
                            .color(MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !self.update_checking && !self.update_installing,
                            quiet_button(if self.update_checking {
                                "正在检查…"
                            } else {
                                "立即检查更新"
                            }),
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

            if !self.update_error.is_empty() {
                ui.add_space(4.);
                ui.label(RichText::new(&self.update_error).size(12.0).color(DANGER));
            }

            if let Some((latest, has_update)) = self.update_latest.clone() {
                ui.add_space(10.);
                ui.horizontal_wrapped(|ui| {
                    if has_update && latest.download_url.is_some() {
                        let btn_text = if self.update_installing {
                            "正在下载并更新…"
                        } else if self.packaged
                            && (IS_STANDALONE || self.app_dir.join("pccv1.exe").is_file())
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
                    if ui.add(quiet_button("打开 GitHub Release")).clicked() {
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
            ui.add_space(12.);
            ui.label(RichText::new("Release 详情").size(15.5).strong().color(TEXT));
            ui.add_space(6.);
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&latest.name).size(14.5).strong());
                    status_pill(ui, &latest.tag, ACCENT_SOFT, ACCENT);
                    if !latest.published_at.is_empty() {
                        ui.label(
                            RichText::new(format!("发布时间：{}", latest.published_at))
                                .size(12.0)
                                .color(MUTED),
                        );
                    }
                });
                if let Some(ref asset) = latest.asset_name {
                    let size_txt = latest
                        .download_size
                        .map(|b| format!("{:.2} MB", b as f64 / (1024.0 * 1024.0)))
                        .unwrap_or_else(|| "未知大小".into());
                    let hash_txt = latest
                        .download_sha256
                        .as_deref()
                        .map(|h| format!(" · SHA-256 {}…", &h[..h.len().min(12)]))
                        .unwrap_or_default();
                    ui.add_space(4.);
                    ui.label(
                        RichText::new(format!("安装包：{asset}（{size_txt}{hash_txt}）"))
                            .size(12.0)
                            .color(MUTED),
                    );
                }
                if !latest.body.trim().is_empty() {
                    ui.add_space(10.);
                    egui::Frame::NONE
                        .fill(LOG_BG)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(12)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(&latest.body).size(12.5).color(SIDEBAR_TEXT));
                        });
                }
            });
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
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let busy = self.backend.busy.load(Ordering::Acquire);
        let (mode, finger, capturing) = {
            let input = self.backend.input.lock().unwrap();
            (input.mode.clone(), input.finger, input.capturing)
        };
        let connected = self.backend.status.lock().unwrap().serial.is_some();

        let (badge_text, badge_bg, badge_fg) = if busy {
            ("●  处理中", ACCENT_SOFT, ACCENT)
        } else if capturing && self.profile.is_moba() && !finger {
            ("●  MOBA 捕获中", SUCCESS_SOFT, SUCCESS)
        } else if capturing {
            ("●  捕获中", SUCCESS_SOFT, SUCCESS)
        } else if connected {
            ("●  设备在线", SUCCESS_SOFT, SUCCESS)
        } else {
            ("●  等待连接", BADGE_IDLE_BG, MUTED)
        };

        // Top navigation bar (Argus / Win11 Fluent style)
        egui::Panel::top("top_nav")
            .frame(
                egui::Frame::NONE
                    .fill(SIDEBAR)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(egui::Margin::symmetric(18, 10)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (icon_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(24.), egui::Sense::hover());
                    let p = ui.painter_at(icon_rect);
                    p.rect_filled(icon_rect, CornerRadius::same(5), ACCENT);
                    let ox = icon_rect.left();
                    let oy = icon_rect.top();
                    for seg in [
                        [Pos2::new(ox + 7., oy + 7.), Pos2::new(ox + 7., oy + 15.)],
                        [Pos2::new(ox + 7., oy + 15.), Pos2::new(ox + 12., oy + 18.)],
                        [Pos2::new(ox + 12., oy + 18.), Pos2::new(ox + 17., oy + 15.)],
                        [Pos2::new(ox + 17., oy + 15.), Pos2::new(ox + 17., oy + 7.)],
                        [Pos2::new(ox + 12., oy + 5.), Pos2::new(ox + 12., oy + 12.)],
                    ] {
                        p.line_segment(seg, Stroke::new(2.0_f32, ACCENT_TEXT));
                    }
                    ui.add_space(4.);
                    ui.label(RichText::new("USB Mapper").size(15.5).strong().color(TEXT));
                    ui.label(RichText::new("键鼠控制台").size(12.0).color(SIDEBAR_MUTED));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(danger_button("紧急停止 · F12")).clicked() {
                            self.backend.emergency();
                        }
                        status_pill(ui, badge_text, badge_bg, badge_fg);
                        if let Some((ref latest, true)) = self.update_latest {
                            if ui
                                .add(primary_button(&format!("发现新版本 {}", latest.tag)))
                                .clicked()
                            {
                                self.page = 3;
                            }
                        }
                    });
                });

                ui.add_space(8.);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 18.;
                    for (i, label) in ["控制台", "运行日志", "使用指南", "版本更新"].iter().enumerate() {
                        let active = self.page == i;
                        let fg = if active { TEXT } else { MUTED };
                        let resp = ui.add(
                            egui::Button::new(RichText::new(*label).size(13.5).color(fg))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(4)),
                        );
                        if active {
                            let r = resp.rect;
                            ui.painter().rect_filled(
                                egui::Rect::from_min_max(
                                    Pos2::new(r.left() + 6., r.bottom() - 2.),
                                    Pos2::new(r.right() - 6., r.bottom()),
                                ),
                                CornerRadius::same(1),
                                ACCENT,
                            );
                        }
                        if resp.clicked() {
                            self.page = i;
                        }
                    }
                });
            });

        // Bottom status bar
        egui::Panel::bottom("status_bar")
            .frame(
                egui::Frame::NONE
                    .fill(SIDEBAR)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(egui::Margin::symmetric(16, 7)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("v{}", APP_VERSION))
                            .size(11.5)
                            .color(MUTED),
                    );
                    ui.label(RichText::new("|").size(11.5).color(BORDER));
                    ui.label(
                        RichText::new(format!(
                            "{} · {}{}",
                            self.status,
                            mode,
                            if finger { " · 手指模式" } else { "" }
                        ))
                        .size(11.5)
                        .color(SIDEBAR_TEXT),
                    );
                    ui.label(RichText::new("|").size(11.5).color(BORDER));
                    ui.label(RichText::new(&self.last_log).size(11.5).color(MUTED));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(quiet_button("查看日志")).clicked() {
                            self.page = 1;
                        }
                    });
                });
            });

        // Left sub-navigation rail
        egui::Panel::left("left_rail")
            .exact_size(184.)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(SIDEBAR)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(egui::Margin::symmetric(10, 14)),
            )
            .show(ui, |ui| {
                let draw_nav = |ui: &mut egui::Ui, active: bool, tag: &str, label: &str| {
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 36.),
                        egui::Sense::click(),
                    );
                    let bg = if active {
                        SIDEBAR_ACTIVE
                    } else if resp.hovered() {
                        Color32::from_rgb(0x23, 0x23, 0x27)
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
                    if active {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(
                                Pos2::new(rect.left() + 3., rect.top() + 8.),
                                Vec2::new(3., rect.height() - 16.),
                            ),
                            CornerRadius::same(2),
                            ACCENT,
                        );
                    }
                    ui.painter().text(
                        Pos2::new(rect.left() + 14., rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        tag,
                        egui::FontId::monospace(11.0),
                        if active { ACCENT } else { SIDEBAR_MUTED },
                    );
                    ui.painter().text(
                        Pos2::new(rect.left() + 38., rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        egui::FontId::proportional(13.5),
                        if active { TEXT } else { SIDEBAR_TEXT },
                    );
                    resp
                };

                match self.page {
                    0 => {
                        for (sec, tag, label) in [
                            (Section::All, "00", "全部总览"),
                            (Section::Device, "01", "设备与镜像"),
                            (Section::Profile, "02", "键位与方案"),
                            (Section::Video, "03", "投屏画质"),
                            (Section::Hotkeys, "04", "快捷键说明"),
                        ] {
                            let active = self.section == sec;
                            if draw_nav(ui, active, tag, label).clicked() {
                                self.section = sec;
                            }
                            ui.add_space(2.);
                        }
                    }
                    1 => {
                        let _ = draw_nav(ui, true, "01", "事件记录");
                    }
                    2 => {
                        let _ = draw_nav(ui, true, "01", "快速上手");
                    }
                    _ => {
                        let _ = draw_nav(ui, true, "01", "GitHub 更新");
                    }
                }
            });

        // Main content area
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG).inner_margin(egui::Margin::symmetric(24, 18)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("main-page", self.page))
                    .show(ui, |ui| {
                        if !self.error.is_empty() {
                            egui::Frame::NONE
                                .fill(DANGER_SOFT)
                                .stroke(Stroke::new(1.0_f32, BORDER))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::symmetric(14, 9))
                                .show(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new(&self.error).color(DANGER));
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.add(quiet_button("关闭提示")).clicked() {
                                                    self.error.clear();
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(12.);
                        }

                        match self.page {
                            0 => self.dashboard(ui),
                            1 => self.log_page(ui),
                            2 => self.guide(ui),
                            _ => self.update_page(ui),
                        }
                    });
            });

        self.show_profile_modals(&ctx, busy);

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
