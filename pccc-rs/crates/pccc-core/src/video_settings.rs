use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

#[derive(Debug, Error)]
#[error("{0}")]
pub struct VideoSettingsError(pub String);

pub const VIDEO_PRESETS: [(&str, (u32, u32, u32)); 4] = [
    ("流畅优先", (1280, 60, 8)),
    ("清晰均衡", (1920, 60, 16)),
    ("高刷优先", (1920, 120, 20)),
    ("原生画质", (0, 120, 32)),
];

pub const VIDEO_SIZES: [&str; 8] = ["原生", "720", "1024", "1280", "1600", "1920", "2560", "3840"];
pub const VIDEO_FPS: [&str; 8] = ["30", "60", "90", "120", "144", "165", "240", "不限"];
pub const VIDEO_BITRATES: [&str; 8] = ["4", "8", "12", "16", "20", "24", "32", "50"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoSettings {
    pub max_size: u32,
    pub max_fps: u32,
    pub bitrate_mbps: u32,
    pub low_latency: bool,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            max_size: 1280,
            max_fps: 60,
            bitrate_mbps: 8,
            low_latency: true,
        }
    }
}

impl VideoSettings {
    pub fn new(
        max_size: u32,
        max_fps: u32,
        bitrate_mbps: u32,
        low_latency: bool,
    ) -> Result<Self, VideoSettingsError> {
        let candidate = Self {
            max_size,
            max_fps,
            bitrate_mbps,
            low_latency,
        };
        candidate.validate()?;
        Ok(candidate)
    }

    pub fn validate(&self) -> Result<(), VideoSettingsError> {
        if self.max_size != 0 && !(320..=8192).contains(&self.max_size) {
            return Err(VideoSettingsError(
                "max_size 必须为 0 或 320..8192（长边像素）".into(),
            ));
        }
        if self.max_fps > 240 {
            return Err(VideoSettingsError(
                "max_fps 必须在 0..240 范围内（0 表示不限帧率）".into(),
            ));
        }
        if !(1..=200).contains(&self.bitrate_mbps) {
            return Err(VideoSettingsError(
                "bitrate_mbps 必须在 1..200 范围内（Mbps）".into(),
            ));
        }
        Ok(())
    }

    pub fn from_json_value(value: &Value) -> Result<Self, VideoSettingsError> {
        let obj = value
            .as_object()
            .ok_or_else(|| VideoSettingsError("投屏配置 value 必须是字典（dict）".into()))?;
        Self::from_json_map(obj)
    }

    pub fn from_json_map(obj: &Map<String, Value>) -> Result<Self, VideoSettingsError> {
        let mut settings = Self::default();
        if let Some(v) = obj.get("max_size") {
            let n = v
                .as_i64()
                .filter(|n| *n >= 0 && *n <= u32::MAX as i64)
                .ok_or_else(|| VideoSettingsError("max_size 必须是整数（长边像素，0 表示原生分辨率）".into()))?;
            settings.max_size = n as u32;
        }
        if let Some(v) = obj.get("max_fps") {
            let n = v
                .as_i64()
                .filter(|n| *n >= 0 && *n <= u32::MAX as i64)
                .ok_or_else(|| VideoSettingsError("max_fps 必须是整数（0 表示不限帧率）".into()))?;
            settings.max_fps = n as u32;
        }
        if let Some(v) = obj.get("bitrate_mbps") {
            let n = v
                .as_i64()
                .filter(|n| *n >= 0 && *n <= u32::MAX as i64)
                .ok_or_else(|| VideoSettingsError("bitrate_mbps 必须是整数（Mbps）".into()))?;
            settings.bitrate_mbps = n as u32;
        }
        if let Some(v) = obj.get("low_latency") {
            settings.low_latency = v
                .as_bool()
                .ok_or_else(|| VideoSettingsError("low_latency 必须是布尔值".into()))?;
        }
        settings.validate()?;
        Ok(settings)
    }

    pub fn cli_args(&self) -> Vec<String> {
        let mut args = vec![
            "--video-codec=h264".to_string(),
            format!("--video-bit-rate={}M", self.bitrate_mbps),
        ];
        if self.max_size > 0 {
            args.push(format!("--max-size={}", self.max_size));
        }
        if self.max_fps > 0 {
            args.push(format!("--max-fps={}", self.max_fps));
        }
        if self.low_latency {
            args.push("--video-buffer=0".to_string());
        }
        args
    }

    pub fn preset_name(&self) -> &'static str {
        let tuple = (self.max_size, self.max_fps, self.bitrate_mbps);
        VIDEO_PRESETS
            .iter()
            .find(|(_, preset)| *preset == tuple)
            .map(|(name, _)| *name)
            .unwrap_or("自定义")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_video_settings_cli() {
        let vs = VideoSettings::new(0, 0, 32, true).unwrap();
        assert_eq!(
            vs.cli_args(),
            vec!["--video-codec=h264", "--video-bit-rate=32M", "--video-buffer=0"]
        );
        assert!(VideoSettings::new(100, 60, 8, true).is_err());
    }
}
