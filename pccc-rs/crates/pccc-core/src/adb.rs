use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn configure_background_command(cmd: &mut Command) {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
}

pub fn pick_free_port() -> io::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

pub fn adb_env(data_dir: Option<&Path>) -> BTreeMap<String, String> {
    let mut env_map: BTreeMap<String, String> = env::vars().collect();
    if let Some(dir) = data_dir {
        let tmp = dir.join("adb-tmp");
        if fs::create_dir_all(&tmp).is_ok() {
            let val = tmp.to_string_lossy().into_owned();
            env_map.insert("TMP".into(), val.clone());
            env_map.insert("TEMP".into(), val.clone());
            env_map.insert("TMPDIR".into(), val);
        }
    }
    env_map
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let direct = dir.join(name);
        if direct.is_file() {
            return Some(direct);
        }
        #[cfg(windows)]
        if !name.to_ascii_lowercase().ends_with(".exe") {
            let exe = dir.join(format!("{name}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

fn find_first_matching(root: &Path, target_names: &[&str], max_depth: usize) -> Option<PathBuf> {
    if !root.is_dir() || max_depth == 0 {
        return None;
    }
    let mut dirs = Vec::new();
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                if target_names.iter().any(|t| name.eq_ignore_ascii_case(t)) {
                    return Some(path);
                }
            }
        } else if path.is_dir() {
            dirs.push(path);
        }
    }
    for sub in dirs {
        if let Some(found) = find_first_matching(&sub, target_names, max_depth - 1) {
            return Some(found);
        }
    }
    None
}

pub fn discover_adb(app_dir: &Path, data_dir: Option<&Path>) -> Option<PathBuf> {
    if let Ok(explicit) = env::var("ADB_PATH") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    let local = env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
    let user_profile = env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let tools = app_dir.join("tools");
    let mut candidates = vec![
        tools.join("adb.exe"),
        tools.join("platform-tools").join("adb.exe"),
    ];
    if let Some(dd) = data_dir {
        let dt = dd.join("tools");
        candidates.push(dt.join("adb.exe"));
        candidates.push(dt.join("platform-tools").join("adb.exe"));
        if let Some(found) = find_first_matching(&dt, &["adb.exe"], 4) {
            candidates.push(found);
        }
    }
    if let Some(found) = find_first_matching(&tools, &["adb.exe"], 4) {
        return Some(found);
    }
    for c in &candidates {
        if c.is_file() {
            return Some(c.clone());
        }
    }
    for c in [
        local.join("Android").join("Sdk").join("platform-tools").join("adb.exe"),
        user_profile
            .join("AppData")
            .join("Local")
            .join("Android")
            .join("Sdk")
            .join("platform-tools")
            .join("adb.exe"),
    ] {
        if c.is_file() {
            return Some(c);
        }
    }
    find_in_path("adb")
}

pub fn discover_scrcpy(app_dir: &Path, data_dir: Option<&Path>) -> Option<PathBuf> {
    if let Ok(explicit) = env::var("SCRCPY_PATH") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    let tools = app_dir.join("tools");
    for c in [tools.join("scrcpy.exe"), app_dir.join("scrcpy.exe")] {
        if c.is_file() {
            return Some(c);
        }
    }
    if let Some(found) = find_first_matching(&tools, &["scrcpy.exe"], 4) {
        return Some(found);
    }
    if let Some(dd) = data_dir {
        let dt = dd.join("tools");
        if let Some(found) = find_first_matching(&dt, &["scrcpy.exe"], 4) {
            return Some(found);
        }
    }
    find_in_path("scrcpy")
}

pub fn discover_scrcpy_server(
    app_dir: &Path,
    data_dir: Option<&Path>,
    scrcpy_path: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(scrcpy) = scrcpy_path {
        if let Some(parent) = scrcpy.parent() {
            for name in ["scrcpy-server", "scrcpy-server.jar"] {
                let candidate = parent.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    if let Some(found) =
        find_first_matching(&app_dir.join("tools"), &["scrcpy-server", "scrcpy-server.jar"], 4)
    {
        return Some(found);
    }
    if let Some(dd) = data_dir {
        return find_first_matching(&dd.join("tools"), &["scrcpy-server", "scrcpy-server.jar"], 4);
    }
    None
}

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub exit_code: i32,
    pub stdout_bytes: Vec<u8>,
    pub stderr_bytes: Vec<u8>,
}

impl CommandOutput {
    pub fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.stdout_bytes).into_owned()
    }

    pub fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.stderr_bytes).into_owned()
    }

    pub fn detail(&self) -> String {
        let out = self.stdout().trim().to_string();
        let err = self.stderr().trim().to_string();
        match (out.is_empty(), err.is_empty()) {
            (false, false) => format!("{out} / {err}"),
            (false, true) => out,
            (true, false) => err,
            (true, true) => format!("无输出（exit={}）", self.exit_code),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    pub fn clear(&self) {
        self.flag.store(false, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

pub fn run_cancellable(
    program: &Path,
    args: &[String],
    env_map: &BTreeMap<String, String>,
    timeout: Duration,
    cancel: Option<&CancelToken>,
) -> Result<CommandOutput, String> {
    if cancel.is_some_and(CancelToken::is_cancelled) {
        return Err("操作已取消".into());
    }
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_clear()
        .envs(env_map)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_background_command(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("执行失败（{}）：{e}", program.display()))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out_handle.join();
            let _ = err_handle.join();
            return Err("操作已取消".into());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(format!("命令超时（{}s）：{}", timeout.as_secs(), args.join(" ")));
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待进程失败：{e}"));
            }
        }
    };

    let stdout_bytes = out_handle.join().unwrap_or_default();
    let stderr_bytes = err_handle.join().unwrap_or_default();
    Ok(CommandOutput {
        exit_code: status.code().unwrap_or(-1),
        stdout_bytes,
        stderr_bytes,
    })
}

pub fn run_adb_checked(
    adb: &Path,
    serial: Option<&str>,
    args: &[&str],
    env_map: &BTreeMap<String, String>,
    timeout: Duration,
    cancel: Option<&CancelToken>,
) -> Result<CommandOutput, String> {
    let mut full_args = Vec::with_capacity(args.len() + 2);
    if let Some(s) = serial {
        full_args.push("-s".to_string());
        full_args.push(s.to_string());
    }
    full_args.extend(args.iter().map(|s| (*s).to_string()));
    run_cancellable(adb, &full_args, env_map, timeout, cancel)
}

#[derive(Debug, Clone, Default)]
pub struct AdbDevicesReport {
    pub online: Vec<String>,
    pub unauthorized: Vec<String>,
    pub other: Vec<String>,
}

pub fn parse_adb_devices(stdout: &str) -> AdbDevicesReport {
    let mut report = AdbDevicesReport::default();
    for line in stdout.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let Some(serial) = fields.next() else {
            continue;
        };
        let Some(state) = fields.next() else {
            continue;
        };
        match state {
            "device" => report.online.push(serial.to_string()),
            "unauthorized" => report.unauthorized.push(serial.to_string()),
            other => report.other.push(format!("{serial}({other})")),
        }
    }
    report.online.sort();
    report
}

pub fn detect_mtp_phones() -> Vec<String> {
    #[cfg(not(windows))]
    {
        Vec::new()
    }
    #[cfg(windows)]
    {
        let script = "Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.Class -eq 'WPD' -and $_.Status -eq 'OK' } | Select-Object -ExpandProperty FriendlyName";
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        configure_background_command(&mut cmd);
        let Ok(out) = cmd.output() else {
            return Vec::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    }
}

pub fn detect_adb_interfaces() -> Vec<String> {
    #[cfg(not(windows))]
    {
        Vec::new()
    }
    #[cfg(windows)]
    {
        let script = "Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.FriendlyName -match 'ADB|Android' } | Select-Object -ExpandProperty FriendlyName";
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        configure_background_command(&mut cmd);
        let Ok(out) = cmd.output() else {
            return Vec::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    }
}

pub fn connect_tcp_with_timeout(port: u16, timeout: Duration) -> io::Result<TcpStream> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, timeout)
}

pub fn shutdown_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub fn write_all_stream(stream: &mut TcpStream, bytes: &[u8]) -> io::Result<()> {
    stream.write_all(bytes)
}

pub fn shutdown_stream(stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Both);
}
