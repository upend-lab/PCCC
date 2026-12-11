use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use pccc_core::adb::{
    adb_env, detect_adb_interfaces, detect_mtp_phones, discover_adb, discover_scrcpy,
    discover_scrcpy_server,
};
use pccc_core::profile_store::load_profile;

use crate::mapper::Mapper;

pub fn run_diagnose(app_dir: &Path, data_dir: &Path, default_profile: &Path) -> i32 {
    let adb = discover_adb(app_dir, Some(data_dir));
    let scrcpy = discover_scrcpy(app_dir, Some(data_dir));
    let server = discover_scrcpy_server(app_dir, Some(data_dir), scrcpy.as_deref());
    println!(
        "adb    : {}",
        adb.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "未找到".into())
    );
    println!(
        "scrcpy : {}",
        scrcpy.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "未找到".into())
    );
    println!(
        "server : {}",
        server.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "未找到".into())
    );
    println!("profile: {}", default_profile.display());

    let env = adb_env(Some(data_dir));
    if let Some(ref adb_path) = adb {
        for args in [vec!["version"], vec!["devices", "-l"]] {
            println!("\n$ {} {}", adb_path.display(), args.join(" "));
            match Command::new(adb_path)
                .args(&args)
                .env_clear()
                .envs(&env)
                .output()
            {
                Ok(out) => {
                    println!("(exit={})", out.status.code().unwrap_or(-1));
                    let text = format!(
                        "{}{}",
                        String::from_utf8_lossy(&out.stdout),
                        String::from_utf8_lossy(&out.stderr)
                    );
                    let trimmed = text.trim();
                    println!("{}", if trimmed.is_empty() { "(无输出)" } else { trimmed });
                }
                Err(err) => {
                    println!("执行失败: {err}");
                }
            }
        }
    }

    let phones = detect_mtp_phones();
    let interfaces = detect_adb_interfaces();
    println!(
        "\nMTP 便携设备 : {}",
        if phones.is_empty() { "(无)".into() } else { phones.join(", ") }
    );
    println!(
        "ADB 接口     : {}",
        if interfaces.is_empty() { "(无)".into() } else { interfaces.join(", ") }
    );
    if !phones.is_empty() && interfaces.is_empty() {
        println!("→ 手机物理连接正常，但没有 ADB 接口：USB 调试没开（不是驱动问题）");
    }

    if adb.is_some() && scrcpy.is_some() && server.is_some() {
        0
    } else {
        1
    }
}

pub fn run_hook_test(app_dir: &Path, data_dir: &Path, default_profile: &Path) -> i32 {
    let Ok(profile) = load_profile(default_profile) else {
        eprintln!("无法加载默认配置：{}", default_profile.display());
        return 1;
    };
    let mapper = Mapper::new(
        app_dir.to_path_buf(),
        data_dir.to_path_buf(),
        Arc::new(|msg| println!("{msg}")),
        profile,
    );
    mapper.set_capture_input(false);
    if !mapper.start_hooks_for_cli(false) {
        println!("钩子安装失败");
        return 1;
    }
    println!("钩子已装载（不拦截任何按键）");
    println!("请按一次 Ctrl+Alt+Q —— 看到“已释放键鼠”就说明热键有效");
    println!("30 秒后自动结束");

    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if !mapper.is_hook_alive() {
            println!("✅ Ctrl+Alt+Q 生效，钩子已卸载，输入未受影响");
            return 0;
        }
        thread::sleep(Duration::from_millis(100));
    }
    mapper.panic_release("测试超时");
    println!("⚠️ 30 秒内没检测到 Ctrl+Alt+Q；热键未生效，请用任务管理器结束本进程");
    1
}

pub fn run_key_trace(app_dir: &Path, data_dir: &Path, default_profile: &Path) -> i32 {
    let Ok(profile) = load_profile(default_profile) else {
        eprintln!("无法加载默认配置：{}", default_profile.display());
        return 1;
    };
    let mapper = Mapper::new(
        app_dir.to_path_buf(),
        data_dir.to_path_buf(),
        Arc::new(|msg| println!("{msg}")),
        profile,
    );
    mapper.set_capture_input(false);
    if !mapper.start_hooks_for_cli(true) {
        println!("钩子安装失败");
        return 1;
    }
    println!("开始记录按键（不拦截任何键），40 秒后自动结束");
    println!("请依次按：Alt、Alt+Tab、W、空格、F12");

    let deadline = Instant::now() + Duration::from_secs(40);
    while Instant::now() < deadline {
        if !mapper.is_hook_alive() {
            println!("钩子已被 F12/Ctrl+Alt+Q 卸载");
            return 0;
        }
        thread::sleep(Duration::from_millis(100));
    }
    mapper.panic_release("trace 结束");
    println!("记录结束");
    0
}
