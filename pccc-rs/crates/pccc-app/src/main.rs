#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod embedded_assets;
mod logging;
mod mapper;
mod ui;
mod win_input;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use eframe::egui;

use pccc_core::data_paths::{prepare_data_dir, resolve_lexical, seed_user_data};

use crate::embedded_assets::{ensure_runtime_tools, seed_embedded_profiles, ICON_PNG_BYTES};
use crate::logging::AppLogger;
use crate::ui::app::UsbMapperApp;
use crate::win_input::{attach_parent_console_if_needed, enable_dpi_awareness};

#[derive(Debug, Parser)]
#[command(name = "pccv1-rs", about = "USB Mapper Windows controller (Rust)")]
struct CliArgs {
    #[arg(long)]
    profile: Option<PathBuf>,
    /// 只发送映射事件，不拦截本机键鼠
    #[arg(long)]
    passthrough: bool,
    /// 只检查 adb/scrcpy 环境并打印结果
    #[arg(long)]
    diagnose: bool,
    /// 只测试键鼠钩子与 Ctrl+Alt+Q 退出（不拦截输入）
    #[arg(long)]
    hooktest: bool,
    /// 打印钩子收到的每个按键及其映射判定（不拦截）
    #[arg(long)]
    keys: bool,
}

fn detect_app_dir_and_frozen() -> (PathBuf, bool) {
    let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
    let exe_dir = resolve_lexical(exe.parent().unwrap_or_else(|| Path::new(".")));
    // When running via `cargo run` inside `<repo>/pccc-rs/target/{debug,release}`,
    // point APP_DIR to `<repo>` so `tools/` and `profiles/` are found directly.
    if let Some(target_dir) = exe_dir.parent() {
        if target_dir.file_name().and_then(|s| s.to_str()) == Some("target") {
            if let Some(cargo_root) = target_dir.parent() {
                if cargo_root.join("Cargo.toml").is_file() {
                    let repo_root = resolve_lexical(&cargo_root.join(".."));
                    if repo_root.join("profiles").is_dir() {
                        return (repo_root, false);
                    }
                }
            }
        }
    }
    (exe_dir, true)
}

fn load_window_icon(app_dir: &Path) -> Option<egui::IconData> {
    let candidates = [
        app_dir.join("tools").join("scrcpy-win64-v3.3.3").join("icon.png"),
        app_dir.join("tools").join("icon.png"),
    ];
    for path in candidates {
        if path.is_file() {
            if let Ok(img) = image::open(&path) {
                let rgba = img.to_rgba8();
                let (width, height) = rgba.dimensions();
                return Some(egui::IconData {
                    rgba: rgba.into_raw(),
                    width,
                    height,
                });
            }
        }
    }
    if let Ok(img) = image::load_from_memory(ICON_PNG_BYTES) {
        let rgba = img.to_rgba8();
        let (width, height) = rgba.dimensions();
        return Some(egui::IconData {
            rgba: rgba.into_raw(),
            width,
            height,
        });
    }
    None
}

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().collect();
    if raw_args.iter().any(|a| {
        matches!(
            a.as_str(),
            "--diagnose" | "--hooktest" | "--keys" | "-h" | "--help" | "-V" | "--version"
        )
    }) {
        attach_parent_console_if_needed();
    }

    let args = CliArgs::parse();
    let (app_dir, frozen) = detect_app_dir_and_frozen();

    let data_dir = match prepare_data_dir(&app_dir, frozen) {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };

    seed_user_data(&app_dir, &data_dir);
    seed_embedded_profiles(&data_dir);
    if let Err(err) = ensure_runtime_tools(&app_dir, &data_dir) {
        eprintln!("{err}");
    }

    let bundled_default = app_dir.join("profiles").join("default.json");
    let default_profile = if bundled_default.is_file() {
        bundled_default
    } else {
        data_dir.join("profiles").join("default.json")
    };
    let profile_path = args.profile.unwrap_or_else(|| default_profile.clone());

    if args.diagnose {
        let code = cli::run_diagnose(&app_dir, &data_dir, &default_profile);
        return ExitCode::from(code as u8);
    }
    if args.hooktest {
        let code = cli::run_hook_test(&app_dir, &data_dir, &default_profile);
        return ExitCode::from(code as u8);
    }
    if args.keys {
        let code = cli::run_key_trace(&app_dir, &data_dir, &default_profile);
        return ExitCode::from(code as u8);
    }

    enable_dpi_awareness();
    let logger = AppLogger::new(data_dir.join("controller.log"));

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1180.0, 820.0])
        .with_min_inner_size([1080.0, 760.0])
        .with_title("USB Mapper · 键鼠控制台");
    if let Some(icon) = load_window_icon(&app_dir) {
        viewport = viewport.with_icon(icon);
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let app_dir_c = app_dir.clone();
    let data_dir_c = data_dir.clone();
    let logger_c = std::sync::Arc::clone(&logger);
    let res = eframe::run_native(
        "USB Mapper · 键鼠控制台",
        native_options,
        Box::new(move |_cc| {
            let app = UsbMapperApp::new(
                app_dir_c,
                data_dir_c,
                logger_c,
                profile_path,
                args.passthrough,
            )
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
            Ok(Box::new(app))
        }),
    );

    if let Err(err) = res {
        let msg = format!("GUI 启动失败：{err}\n");
        let _ = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(data_dir.join("controller.log"))
            .and_then(|mut f| std::io::Write::write_all(&mut f, msg.as_bytes()));
        eprintln!("{msg}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
