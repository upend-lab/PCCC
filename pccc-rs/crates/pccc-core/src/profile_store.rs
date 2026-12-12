use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use serde_json::Value;
use thiserror::Error;

use crate::profile::{compile_profile_value, CompiledProfile, ProfileError};

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Profile(#[from] ProfileError),
}

pub fn load_profile(path: &Path) -> Result<CompiledProfile, StoreError> {
    let text = fs::read_to_string(path)?;
    let value: Value = serde_json::from_str(&text)?;
    Ok(compile_profile_value(&value)?)
}

fn stage_bytes(target: &Path, payload: &[u8]) -> Result<tempfile::NamedTempFile, StoreError> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let prefix = format!(
        ".{}.",
        target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("tmp")
    );
    let mut temp = tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(".tmp")
        .tempfile_in(parent)?;
    {
        let file = temp.as_file_mut();
        file.write_all(payload)?;
        file.flush()?;
        file.sync_all()?;
    }
    Ok(temp)
}

pub fn atomic_write_json<F>(
    path: &Path,
    data: &Value,
    validator: Option<F>,
) -> Result<Value, StoreError>
where
    F: Fn(&Value) -> Result<(), ProfileError>,
{
    let mut payload = serde_json::to_string_pretty(data)?;
    payload.push('\n');
    if let Some(ref check) = validator {
        check(data)?;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let stage = stage_bytes(path, payload.as_bytes())?;
    let staged_text = fs::read_to_string(stage.path())?;
    let staged_data: Value = serde_json::from_str(&staged_text)?;
    if let Some(ref check) = validator {
        check(&staged_data)?;
    }

    if path.exists() {
        let old_payload = fs::read(path)?;
        let old_text = String::from_utf8(old_payload.clone())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let old_data: Value = serde_json::from_str(&old_text)?;
        if let Some(ref check) = validator {
            check(&old_data)?;
        }
        let backup_name = format!(
            "{}.bak",
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("data.json")
        );
        let backup = path.with_file_name(backup_name);
        let backup_stage = stage_bytes(&backup, &old_payload)?;
        backup_stage
            .persist(&backup)
            .map_err(|e| StoreError::Io(e.error))?;
    }

    stage
        .persist(path)
        .map_err(|e| StoreError::Io(e.error))?;

    #[cfg(not(windows))]
    {
        if let Ok(dir) = OpenOptions::new().read(true).open(parent) {
            let _ = dir.sync_all();
        }
    }
    let _ = OpenOptions::new();

    Ok(staged_data)
}

pub fn save_profile(path: &Path, profile: &Value) -> Result<CompiledProfile, StoreError> {
    let compiled = compile_profile_value(profile)?;
    let saved = atomic_write_json(path, &compiled.raw, Some(|v: &Value| {
        compile_profile_value(v).map(|_| ())
    }))?;
    Ok(compile_profile_value(&saved)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_atomic_save_creates_bak_and_preserves_on_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.json");
        let p1 = json!({
            "schema": "pc-controller.profile",
            "version": 1,
            "bindings": {"W": {"kind": "tap", "x": 0.5, "y": 0.5}}
        });
        save_profile(&path, &p1).unwrap();
        assert!(path.is_file());

        let p2 = json!({
            "schema": "pc-controller.profile",
            "version": 1,
            "bindings": {"W": {"kind": "tap", "x": 0.2, "y": 0.3}}
        });
        save_profile(&path, &p2).unwrap();
        let bak = tmp.path().join("test.json.bak");
        assert!(bak.is_file());
        let loaded_bak = load_profile(&bak).unwrap();
        assert!((loaded_bak.bindings["W"].x - 0.5).abs() < 1e-12);

        let invalid = json!({"bindings": {}});
        assert!(save_profile(&path, &invalid).is_err());
        let current = load_profile(&path).unwrap();
        assert!((current.bindings["W"].x - 0.2).abs() < 1e-12);
    }
}
