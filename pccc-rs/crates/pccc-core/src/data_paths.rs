use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
#[error("应用数据目录写入失败。请将整个程序文件夹解压到可写目录，或用 USBMAPPER_DATA_DIR 指定可写目录。\n{details}")]
pub struct DataDirError {
    pub details: String,
}

/// Strip Windows verbatim `\\?\` prefix while preserving UNC paths cleanly.
pub fn normalize_windows_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let raw = path.to_string_lossy();
        if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = raw.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

/// Resolve `.` and `..` without requiring the target path to exist yet.
pub fn resolve_lexical(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(path)
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.pop();
                }
            }
            Component::Normal(s) => out.push(s),
        }
    }
    if let Ok(canon) = fs::canonicalize(&out) {
        normalize_windows_path(canon)
    } else {
        normalize_windows_path(out)
    }
}

pub fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix(r"~\")) {
        if let Some(home) = home_dir_from_env(None) {
            return home.join(rest);
        }
    } else if path == "~" {
        if let Some(home) = home_dir_from_env(None) {
            return home;
        }
    }
    PathBuf::from(path)
}

fn home_dir_from_env(environ: Option<&BTreeMap<String, String>>) -> Option<PathBuf> {
    let get = |key: &str| -> Option<String> {
        match environ {
            Some(map) => map.get(key).filter(|v| !v.is_empty()).cloned(),
            None => env::var(key).ok().filter(|v| !v.is_empty()),
        }
    };
    get("USERPROFILE")
        .or_else(|| get("HOME"))
        .map(PathBuf::from)
}

pub fn check_writable(directory: &Path) -> std::io::Result<()> {
    fs::create_dir_all(directory)?;
    let probe = tempfile::Builder::new()
        .prefix(".pccv1-write-")
        .tempfile_in(directory)?;
    let mut file = OpenOptions::new().write(true).open(probe.path())?;
    file.write_all(b"pccv1")?;
    file.flush()?;
    drop(file);
    drop(probe);
    Ok(())
}

pub fn prepare_data_dir_with_env<F>(
    app_dir: &Path,
    frozen: bool,
    environ: &BTreeMap<String, String>,
    mut probe_writable: F,
) -> Result<PathBuf, DataDirError>
where
    F: FnMut(&Path) -> std::io::Result<()>,
{
    let candidates: Vec<PathBuf> = if let Some(configured) = environ.get("USBMAPPER_DATA_DIR").filter(|s| !s.is_empty()) {
        vec![expand_tilde(configured)]
    } else if frozen {
        let local = environ
            .get("LOCALAPPDATA")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                home_dir_from_env(Some(environ))
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("AppData")
                    .join("Local")
            });
        let mut list = vec![local.join("pccv1"), app_dir.join("user-data")];
        if let Some(roaming) = environ.get("APPDATA").filter(|s| !s.is_empty()) {
            list.push(PathBuf::from(roaming).join("pccv1"));
        }
        list
    } else {
        vec![app_dir.join("user-data")]
    };

    let mut failures = Vec::new();
    let mut seen = HashSet::new();
    for candidate in candidates {
        let directory = resolve_lexical(&candidate);
        if !seen.insert(directory.clone()) {
            continue;
        }
        let subdirs = [
            directory.clone(),
            directory.join("profiles"),
            directory.join("adb-tmp"),
        ];
        let mut failed: Option<std::io::Error> = None;
        for path in &subdirs {
            if let Err(err) = probe_writable(path) {
                failed = Some(err);
                break;
            }
        }
        if let Some(err) = failed {
            failures.push(format!("{}: {err}", candidate.display()));
        } else {
            return Ok(directory);
        }
    }

    Err(DataDirError {
        details: failures.join("\n"),
    })
}

pub fn prepare_data_dir(app_dir: &Path, frozen: bool) -> Result<PathBuf, DataDirError> {
    let environ: BTreeMap<String, String> = env::vars().collect();
    prepare_data_dir_with_env(app_dir, frozen, &environ, check_writable)
}

/// Copy initial bundled settings/profiles once without overwriting user edits.
pub fn seed_user_data(app_dir: &Path, data_dir: &Path) {
    let bundled = app_dir.join("user-data");
    if resolve_lexical(&bundled) == resolve_lexical(data_dir) {
        return;
    }
    let settings_src = bundled.join("settings.json");
    let settings_dst = data_dir.join("settings.json");
    if settings_src.is_file() && !settings_dst.exists() {
        if let Some(parent) = settings_dst.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::copy(&settings_src, &settings_dst);
    }
    let profiles_src = bundled.join("profiles");
    if profiles_src.is_dir() {
        if let Ok(entries) = fs::read_dir(&profiles_src) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !name.ends_with(".json") || name.contains(".before-") {
                    continue;
                }
                let target = data_dir.join("profiles").join(name);
                if !target.exists() {
                    if let Some(parent) = target.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let _ = fs::copy(&path, &target);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    fn make_env(local: &Path, roaming: &Path) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("LOCALAPPDATA".into(), local.to_string_lossy().into_owned()),
            ("APPDATA".into(), roaming.to_string_lossy().into_owned()),
        ])
    }

    #[test]
    fn test_prefer_local_and_preserve_existing_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lexical(tmp.path());
        let app = root.join("release");
        let local = root.join("Local");
        let roaming = root.join("Roaming");
        let env = make_env(&local, &roaming);

        let expected = local.join("pccv1");
        fs::create_dir_all(&expected).unwrap();
        let settings = expected.join("settings.json");
        fs::write(&settings, r#"{"serial":"keep"}"#).unwrap();

        let got = prepare_data_dir_with_env(&app, true, &env, check_writable).unwrap();
        assert_eq!(got, expected);
        assert_eq!(fs::read_to_string(&settings).unwrap(), r#"{"serial":"keep"}"#);
        assert!(expected.join("profiles").is_dir());
        assert!(expected.join("adb-tmp").is_dir());
    }

    #[test]
    fn test_access_denied_during_mkdir_uses_portable() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lexical(tmp.path());
        let app = root.join("release");
        let local = root.join("Local");
        let roaming = root.join("Roaming");
        let env = make_env(&local, &roaming);
        let blocked = local.join("pccv1");

        let got = prepare_data_dir_with_env(&app, true, &env, |dir| {
            if dir == blocked {
                Err(std::io::Error::new(ErrorKind::PermissionDenied, "Access is denied"))
            } else {
                check_writable(dir)
            }
        })
        .unwrap();
        assert_eq!(got, app.join("user-data"));
    }

    #[test]
    fn test_existing_directory_without_file_write_access_uses_portable() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lexical(tmp.path());
        let app = root.join("release");
        let local = root.join("Local");
        let roaming = root.join("Roaming");
        let env = make_env(&local, &roaming);
        let blocked = local.join("pccv1");
        fs::create_dir_all(&blocked).unwrap();

        let got = prepare_data_dir_with_env(&app, true, &env, |dir| {
            if dir == blocked {
                Err(std::io::Error::new(ErrorKind::PermissionDenied, "Access is denied"))
            } else {
                check_writable(dir)
            }
        })
        .unwrap();
        assert_eq!(got, app.join("user-data"));
    }

    #[test]
    fn test_blocked_profiles_directory_uses_portable() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lexical(tmp.path());
        let app = root.join("release");
        let local = root.join("Local");
        let roaming = root.join("Roaming");
        let env = make_env(&local, &roaming);
        let data = local.join("pccv1");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("profiles"), "not a directory").unwrap();

        let got = prepare_data_dir_with_env(&app, true, &env, check_writable).unwrap();
        assert_eq!(got, app.join("user-data"));
    }

    #[test]
    fn test_read_only_release_falls_back_to_roaming() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lexical(tmp.path());
        let app = root.join("release");
        let local = root.join("Local");
        let roaming = root.join("Roaming");
        let env = make_env(&local, &roaming);
        fs::write(&local, "blocked").unwrap();
        fs::write(&app, "blocked").unwrap();

        let got = prepare_data_dir_with_env(&app, true, &env, check_writable).unwrap();
        assert_eq!(got, roaming.join("pccv1"));
    }

    #[test]
    fn test_explicit_directory_is_used() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lexical(tmp.path());
        let app = root.join("release");
        let local = root.join("Local");
        let roaming = root.join("Roaming");
        let mut env = make_env(&local, &roaming);
        let expected = root.join("custom");
        env.insert("USBMAPPER_DATA_DIR".into(), expected.to_string_lossy().into_owned());

        let got = prepare_data_dir_with_env(&app, true, &env, check_writable).unwrap();
        assert_eq!(got, expected);
    }

    #[test]
    fn test_explicit_directory_errors_do_not_silently_switch_profiles() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lexical(tmp.path());
        let app = root.join("release");
        let local = root.join("Local");
        let roaming = root.join("Roaming");
        let mut env = make_env(&local, &roaming);
        let configured = root.join("blocked");
        fs::write(&configured, "blocked").unwrap();
        env.insert("USBMAPPER_DATA_DIR".into(), configured.to_string_lossy().into_owned());

        let err = prepare_data_dir_with_env(&app, true, &env, check_writable).unwrap_err();
        assert!(err.to_string().contains("USBMAPPER_DATA_DIR"));
        assert!(!app.join("user-data").exists());
    }

    #[test]
    fn test_all_candidates_fail_with_actionable_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lexical(tmp.path());
        let app = root.join("release");
        let local = root.join("Local");
        let roaming = root.join("Roaming");
        let env = make_env(&local, &roaming);
        fs::write(&local, "blocked").unwrap();
        fs::write(&app, "blocked").unwrap();
        fs::write(&roaming, "blocked").unwrap();

        let err = prepare_data_dir_with_env(&app, true, &env, check_writable).unwrap_err();
        let msg = err.to_string();
        for path in [local.join("pccv1"), app.join("user-data"), roaming.join("pccv1")] {
            assert!(msg.contains(&path.to_string_lossy().into_owned()), "missing {path:?} in {msg}");
        }
    }

    #[test]
    fn test_source_run_keeps_project_data() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lexical(tmp.path());
        let app = root.join("release");
        let local = root.join("Local");
        let roaming = root.join("Roaming");
        let env = make_env(&local, &roaming);

        let got = prepare_data_dir_with_env(&app, false, &env, check_writable).unwrap();
        assert_eq!(got, app.join("user-data"));
    }
}
