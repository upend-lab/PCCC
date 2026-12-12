use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use chrono::Local;

const MAX_UI_LINES: usize = 1500;
const TRIM_UI_LINES: usize = 200;
const MAX_LOG_BYTES: u64 = 2_000_000;
const BACKUP_COUNT: usize = 3;

#[derive(Default)]
struct UiLogState {
    lines: VecDeque<String>,
    last_line: String,
}

pub struct AppLogger {
    ui: Mutex<UiLogState>,
    disk_tx: SyncSender<Option<String>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl AppLogger {
    pub fn new(log_path: PathBuf) -> Arc<Self> {
        let (tx, rx) = mpsc::sync_channel::<Option<String>>(4000);
        let worker = thread::Builder::new()
            .name("usbmapper-log".into())
            .spawn(move || Self::disk_loop(&log_path, rx))
            .expect("spawn usbmapper-log");
        Arc::new(Self {
            ui: Mutex::new(UiLogState {
                lines: VecDeque::with_capacity(MAX_UI_LINES),
                last_line: "准备就绪，连接 Android 设备开始使用。".into(),
            }),
            disk_tx: tx,
            worker: Mutex::new(Some(worker)),
        })
    }

    pub fn log(&self, text: &str) {
        let now = Local::now();
        let ui_line = format!("[{}] {text}", now.format("%H:%M:%S"));
        let disk_line = format!("{} {text}", now.format("%Y-%m-%d %H:%M:%S"));
        {
            let mut ui = self.ui.lock().unwrap();
            if ui.lines.len() >= MAX_UI_LINES {
                for _ in 0..TRIM_UI_LINES {
                    ui.lines.pop_front();
                }
            }
            ui.lines.push_back(ui_line);
            ui.last_line = text.replace('\n', " ");
        }
        let _ = self.disk_tx.try_send(Some(disk_line));
    }

    pub fn clear_ui(&self) {
        let mut ui = self.ui.lock().unwrap();
        ui.lines.clear();
    }

    pub fn set_last_line(&self, text: impl Into<String>) {
        self.ui.lock().unwrap().last_line = text.into();
    }

    pub fn snapshot(&self) -> (Vec<String>, String) {
        let ui = self.ui.lock().unwrap();
        (ui.lines.iter().cloned().collect(), ui.last_line.clone())
    }

    pub fn full_text(&self) -> String {
        let ui = self.ui.lock().unwrap();
        let mut out = String::new();
        for (i, line) in ui.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(line);
        }
        out
    }

    pub fn shutdown(&self) {
        let _ = self.disk_tx.try_send(None);
        if let Some(handle) = self.worker.lock().unwrap().take() {
            let _ = handle.join();
        }
    }

    fn rotate(path: &Path) {
        for i in (1..=BACKUP_COUNT).rev() {
            let dst = PathBuf::from(format!("{}.{i}", path.display()));
            let src = if i == 1 {
                path.to_path_buf()
            } else {
                PathBuf::from(format!("{}.{}", path.display(), i - 1))
            };
            if src.exists() {
                let _ = fs::remove_file(&dst);
                let _ = fs::rename(&src, &dst);
            }
        }
    }

    fn open_writer(path: &Path) -> Option<(BufWriter<File>, u64)> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()?;
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        Some((BufWriter::new(file), len))
    }

    fn disk_loop(path: &Path, rx: mpsc::Receiver<Option<String>>) {
        let mut state = Self::open_writer(path);
        while let Ok(Some(line)) = rx.recv() {
            let bytes_len = line.len() as u64 + 1;
            let need_rotate = matches!(state, Some((_, size)) if size + bytes_len > MAX_LOG_BYTES);
            if need_rotate {
                if let Some((mut writer, _)) = state.take() {
                    let _ = writer.flush();
                }
                Self::rotate(path);
                state = Self::open_writer(path);
            } else if state.is_none() {
                state = Self::open_writer(path);
            }
            if let Some((ref mut writer, ref mut size)) = state {
                if writeln!(writer, "{line}").is_ok() {
                    let _ = writer.flush();
                    *size += bytes_len;
                }
            }
        }
        if let Some((mut writer, _)) = state {
            let _ = writer.flush();
        }
    }
}
