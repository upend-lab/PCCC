use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

pub const GAMES: [(&str, &str); 2] = [
    ("delta_force", "三角洲行动 / Delta Force（实测校准）"),
    ("custom", "自定义端游（实测校准）"),
];
pub const ALIGNMENT_KEY: &str = "desktop_alignment";

#[derive(Debug, Error)]
#[error("{0}")]
pub struct SensitivityError(pub String);

pub fn parse_positive_str(raw: &str, label: &str, maximum: f64) -> Result<f64, SensitivityError> {
    let trimmed = raw.trim();
    let value: f64 = trimmed
        .parse()
        .map_err(|_| SensitivityError(format!("{label}须为有限正数")))?;
    validate_positive(value, label, maximum)
}

pub fn validate_positive(value: f64, label: &str, maximum: f64) -> Result<f64, SensitivityError> {
    if !value.is_finite() || value <= 0.0 || value > maximum {
        return Err(SensitivityError(format!(
            "{label}须大于 0 且不超过 {maximum}"
        )));
    }
    Ok(value)
}

pub fn parse_positive_json(value: &Value, label: &str, maximum: f64) -> Result<f64, SensitivityError> {
    if value.is_boolean() {
        return Err(SensitivityError(format!("{label}须为有限正数")));
    }
    let number = match value {
        Value::Number(n) => n
            .as_f64()
            .ok_or_else(|| SensitivityError(format!("{label}须为有限正数")))?,
        Value::String(s) => return parse_positive_str(s, label, maximum),
        _ => return Err(SensitivityError(format!("{label}须为有限正数"))),
    };
    validate_positive(number, label, maximum)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesktopAlignment {
    pub game: String,
    pub reference_sensitivity: f64,
    pub reference_cm360: f64,
    pub target_sensitivity: f64,
    pub project_cm360: f64,
    pub base_x: f64,
    pub base_y: f64,
}

impl DesktopAlignment {
    pub fn new(
        game: impl Into<String>,
        reference_sensitivity: f64,
        reference_cm360: f64,
        target_sensitivity: f64,
        project_cm360: f64,
        base_x: f64,
        base_y: f64,
    ) -> Result<Self, SensitivityError> {
        let game = game.into();
        if !GAMES.iter().any(|(key, _)| *key == game) {
            return Err(SensitivityError("请选择三角洲行动或自定义端游".into()));
        }
        let reference_sensitivity = validate_positive(reference_sensitivity, "端游测量时的灵敏度", 1e9)?;
        let reference_cm360 = validate_positive(reference_cm360, "端游转一圈距离", 1e9)?;
        let target_sensitivity = validate_positive(target_sensitivity, "目标端游灵敏度", 1e9)?;
        let project_cm360 = validate_positive(project_cm360, "项目转一圈距离", 1e9)?;
        let base_x = validate_positive(base_x, "基准水平系数", 1.0)?;
        let base_y = validate_positive(base_y, "基准垂直系数", 1.0)?;
        if base_x < 1e-12 {
            return Err(SensitivityError("基准水平系数须至少为 1e-12".into()));
        }
        if base_y < 1e-12 {
            return Err(SensitivityError("基准垂直系数须至少为 1e-12".into()));
        }
        let alignment = Self {
            game,
            reference_sensitivity,
            reference_cm360,
            target_sensitivity,
            project_cm360,
            base_x,
            base_y,
        };
        let target_cm360 = alignment.target_cm360();
        let (sx, sy) = alignment.gains();
        for v in [target_cm360, sx, sy] {
            if !v.is_finite() || v <= 0.0 {
                return Err(SensitivityError("换算结果超出范围，请检查测量值".into()));
            }
        }
        if !(1e-12..=1.0).contains(&sx) || !(1e-12..=1.0).contains(&sy) {
            return Err(SensitivityError("换算后的滑动系数须位于 1e-12..1，请检查测量值".into()));
        }
        Ok(alignment)
    }

    pub fn from_json_value(value: &Value) -> Result<Self, SensitivityError> {
        let obj = value
            .as_object()
            .ok_or_else(|| SensitivityError("端游校准参数须为对象".into()))?;
        let game = obj
            .get("game")
            .and_then(|v| v.as_str())
            .ok_or_else(|| SensitivityError("端游校准参数缺失或格式无效".into()))?;
        let get_num = |key: &str, label: &str, max: f64| -> Result<f64, SensitivityError> {
            let v = obj
                .get(key)
                .ok_or_else(|| SensitivityError("端游校准参数缺失或格式无效".into()))?;
            parse_positive_json(v, label, max)
        };
        Self::new(
            game,
            get_num("reference_sensitivity", "端游测量时的灵敏度", 1e9)?,
            get_num("reference_cm360", "端游转一圈距离", 1e9)?,
            get_num("target_sensitivity", "目标端游灵敏度", 1e9)?,
            get_num("project_cm360", "项目转一圈距离", 1e9)?,
            get_num("base_x", "基准水平系数", 1.0)?,
            get_num("base_y", "基准垂直系数", 1.0)?,
        )
    }

    pub fn target_cm360(&self) -> f64 {
        self.reference_cm360 * (self.reference_sensitivity / self.target_sensitivity)
    }

    pub fn gains(&self) -> (f64, f64) {
        let factor = self.project_cm360 / self.target_cm360();
        (self.base_x * factor, self.base_y * factor)
    }

    pub fn apply_to_map(&self, mouse: &Map<String, Value>) -> Map<String, Value> {
        let mut result = mouse.clone();
        let (sx, sy) = self.gains();
        result.insert("sensitivity".into(), Value::from(sx));
        result.insert("sensitivity_x".into(), Value::from(sx));
        result.insert("sensitivity_y".into(), Value::from(sy));
        result.insert(
            ALIGNMENT_KEY.into(),
            serde_json::to_value(self).expect("DesktopAlignment serializes"),
        );
        result
    }
}

fn is_close(a: f64, b: f64, rel_tol: f64, abs_tol: f64) -> bool {
    if a == b {
        return true;
    }
    if !a.is_finite() || !b.is_finite() {
        return false;
    }
    (a - b).abs() <= (rel_tol * a.abs().max(b.abs())).max(abs_tol)
}

pub fn active_alignment(mouse: &Map<String, Value>) -> Result<Option<DesktopAlignment>, SensitivityError> {
    let Some(data) = mouse.get(ALIGNMENT_KEY) else {
        return Ok(None);
    };
    if data.is_null() {
        return Ok(None);
    }
    let alignment = DesktopAlignment::from_json_value(data)?;
    let (expected_x, expected_y) = alignment.gains();
    let fallback = mouse
        .get("sensitivity")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0003);
    for (key, expected) in [("sensitivity_x", expected_x), ("sensitivity_y", expected_y)] {
        let actual = mouse.get(key).and_then(|v| v.as_f64()).unwrap_or(fallback);
        if !is_close(actual, expected, 1e-9, 1e-15) {
            return Ok(None);
        }
    }
    Ok(Some(alignment))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_alignment_math_and_staleness() {
        let align = DesktopAlignment::new("delta_force", 3.0, 40.0, 6.0, 20.0, 0.0004, 0.0002).unwrap();
        assert!((align.target_cm360() - 20.0).abs() < 1e-12);
        let (sx, sy) = align.gains();
        assert!((sx - 0.0004).abs() < 1e-12);
        assert!((sy - 0.0002).abs() < 1e-12);

        let mut mouse = Map::new();
        mouse = align.apply_to_map(&mouse);
        assert_eq!(active_alignment(&mouse).unwrap(), Some(align));

        mouse.insert("sensitivity_x".into(), Value::from(0.0005));
        assert_eq!(active_alignment(&mouse).unwrap(), None);
    }
}
