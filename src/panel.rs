//! Visual panel recognition runs outside the Windows input callbacks.
use anyhow::{Result, ensure};
use image::{
    GrayImage, RgbImage,
    imageops::{self, FilterType},
};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PanelSettings {
    pub enabled: bool,
    pub map_key: String,
    pub backpack_key: String,
}

impl Default for PanelSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            map_key: "M".into(),
            backpack_key: "TAB".into(),
        }
    }
}

impl PanelSettings {
    pub fn validate(mut self, toggle: &str) -> Result<Self> {
        for key in [&mut self.map_key, &mut self.backpack_key] {
            *key = crate::profile::normalize_key(key)?;
            ensure!(
                !crate::profile::RESERVED.contains(&key.as_str())
                    && !key.starts_with("MOUSE_")
                    && !crate::profile::conflicts(key, toggle),
                "界面切换键必须使用非保留键，且不能与手指模式切换键冲突"
            );
        }
        ensure!(
            !crate::profile::conflicts(&self.map_key, &self.backpack_key),
            "地图与背包切换键不能相同"
        );
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelKind {
    Backpack,
    Map,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Detection {
    /// Normalized video coordinates, excluding the window border and letterboxing.
    pub close: Option<[f64; 2]>,
    pub backpack: bool,
}

struct Template {
    image: GrayImage,
    width: u32,
}

fn templates() -> &'static [Template; 2] {
    static TEMPLATES: OnceLock<[Template; 2]> = OnceLock::new();
    TEMPLATES.get_or_init(|| {
        [
            Template {
                image: image::load_from_memory(include_bytes!("../assets/panel-assist/close.png"))
                    .unwrap()
                    .into_luma8(),
                width: 39,
            },
            Template {
                image: image::load_from_memory(include_bytes!(
                    "../assets/panel-assist/backpack-tabs.png"
                ))
                .unwrap()
                .into_luma8(),
                width: 233,
            },
        ]
    })
}

/// Zero-mean correlation tolerates changes to brightness without treating a
/// uniformly dark corner as a close button. Search only the relevant HUD areas.
fn locate(
    frame: &GrayImage,
    template: &Template,
    region: [f64; 4],
    threshold: f64,
) -> Option<[f64; 2]> {
    let (fw, fh) = frame.dimensions();
    let mut best = (threshold, None);
    for factor in [0.85, 1.0, 1.15] {
        let width = (template.width as f64 * fw as f64 / 1278. * factor)
            .round()
            .max(8.) as u32;
        let height = (width as f64 * template.image.height() as f64 / template.image.width() as f64)
            .round()
            .max(8.) as u32;
        if width >= fw || height >= fh {
            continue;
        }
        let target = imageops::resize(&template.image, width, height, FilterType::Triangle);
        let nx = width.min(28);
        let ny = height.min(16);
        let samples: Vec<_> = (0..ny)
            .flat_map(|j| {
                (0..nx).map(move |i| (i * (width - 1) / (nx - 1), j * (height - 1) / (ny - 1)))
            })
            .map(|(x, y)| (x, y, target.get_pixel(x, y)[0] as f64))
            .collect();
        let n = samples.len() as f64;
        let mean = samples.iter().map(|s| s.2).sum::<f64>() / n;
        let variance = samples.iter().map(|s| (s.2 - mean).powi(2)).sum::<f64>();
        let left = (region[0] * fw as f64) as u32;
        let top = (region[1] * fh as f64) as u32;
        let right = ((region[2] * fw as f64) as u32).min(fw - width);
        let bottom = ((region[3] * fh as f64) as u32).min(fh - height);
        let step = if template.width < 50 { 1 } else { 2 };
        for y in (top..=bottom).step_by(step) {
            for x in (left..=right).step_by(step) {
                let (mut sum, mut squares, mut product) = (0., 0., 0.);
                for &(dx, dy, value) in &samples {
                    let pixel = frame.get_pixel(x + dx, y + dy)[0] as f64;
                    sum += pixel;
                    squares += pixel * pixel;
                    product += pixel * (value - mean);
                }
                let frame_variance = squares - sum * sum / n;
                if frame_variance < n * 25. || variance < n * 25. {
                    continue;
                }
                let score = product / (frame_variance * variance).sqrt();
                if score > best.0 {
                    best = (
                        score,
                        Some([
                            (x as f64 + width as f64 / 2.) / fw as f64,
                            (y as f64 + height as f64 / 2.) / fh as f64,
                        ]),
                    );
                }
            }
        }
    }
    best.1
}

pub fn detect(frame: &RgbImage) -> Detection {
    if frame.width() < 320 || frame.height() < 150 {
        return Detection::default();
    }
    let gray = imageops::grayscale(frame);
    let width = frame.width().min(960);
    let gray = imageops::resize(
        &gray,
        width,
        frame.height() * width / frame.width(),
        FilterType::Triangle,
    );
    let close = locate(&gray, &templates()[0], [0.89, 0., 0.99, 0.12], 0.82);
    let backpack =
        close.is_some() && locate(&gray, &templates()[1], [0.015, 0., 0.09, 0.08], 0.85).is_some();
    Detection { close, backpack }
}

#[derive(Default, Debug)]
pub struct PanelTracker {
    pub active: Option<PanelKind>,
    close: Option<[f64; 2]>,
    last_seen: Option<f64>,
    map_requested: Option<f64>,
    candidate: Option<PanelKind>,
    confirmations: u8,
    missing: u8,
    closing: Option<f64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Transition {
    Open(PanelKind),
    Closed,
}

impl PanelTracker {
    pub fn request_map(&mut self, now: f64) {
        self.map_requested = Some(now);
    }
    pub fn suspend(&mut self) {
        self.candidate = None;
        self.confirmations = 0;
        self.missing = 0;
        self.map_requested = None;
        self.last_seen = None;
    }
    pub fn close_target(&self, now: f64) -> Option<[f64; 2]> {
        if self.active.is_none()
            || self.last_seen.is_none_or(|last| now - last > 0.4)
            || self.closing.is_some_and(|last| now - last < 0.6)
        {
            return None;
        }
        self.close
    }
    pub fn closing(&mut self, now: f64) {
        self.closing = Some(now);
    }
    pub fn observe(&mut self, detection: Detection, now: f64) -> Option<Transition> {
        if self.map_requested.is_some_and(|last| now - last > 2.5) {
            self.map_requested = None;
        }
        if let Some(close) = detection.close {
            let kind = if detection.backpack {
                Some(PanelKind::Backpack)
            } else {
                self.active.or(self.map_requested.map(|_| PanelKind::Map))
            };
            if let Some(kind) = kind {
                self.close = Some(close);
                self.last_seen = Some(now);
                self.missing = 0;
                if self.active.is_some() {
                    return None;
                }
                if self.candidate != Some(kind) {
                    self.candidate = Some(kind);
                    self.confirmations = 0;
                }
                self.confirmations += 1;
                if self.confirmations >= 2 {
                    self.active = Some(kind);
                    self.map_requested = None;
                    return Some(Transition::Open(kind));
                }
                return None;
            }
        }
        self.candidate = None;
        self.confirmations = 0;
        if self.active.is_some() {
            self.missing += 1;
            if self.missing >= 3 {
                *self = Self::default();
                return Some(Transition::Closed);
            }
        }
        None
    }
}
