pub mod coordinate;
pub mod event;
pub mod device;
pub mod embedded;
pub mod input;
pub mod panel;
pub mod screen_capture;
pub mod mapping;
pub mod motion;
pub mod profile;
pub mod scheduler;
pub mod sensitivity;
pub mod storage;
pub mod transport;
pub mod video;
pub mod win_input;
pub mod overlay;
pub mod tray;
pub mod usb;
pub mod updater;
pub mod backend;
pub mod editor_model;
pub mod editor_ui;
pub mod dialogs;
pub mod theme;
pub mod ui;

pub const APP_VERSION: &str = env!("APP_VERSION");

pub fn monotonic()->f64 {static START:std::sync::OnceLock<std::time::Instant>=std::sync::OnceLock::new();START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()}

