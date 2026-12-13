use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::device::{detail, hidden_command, run_command};
use crate::embedded::IS_STANDALONE;

pub const REPO_OWNER: &str = "upend-lab";
pub const REPO_NAME: &str = "PCCC";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub name: String,
    pub html_url: String,
    pub asset_name: Option<String>,
    pub download_url: Option<String>,
    pub download_size: Option<u64>,
    pub download_sha256: Option<String>,
    pub body: String,
    pub published_at: String,
}

#[derive(Clone, Debug)]
pub enum UpdateOutcome {
    Checked {
        latest: ReleaseInfo,
        has_update: bool,
    },
    CheckFailed(String),
    PreparedRestart {
        version: String,
        script_path: PathBuf,
    },
    DownloadedDevArchive {
        version: String,
        archive_dir: PathBuf,
    },
    InstallFailed(String),
}

pub fn normalize_version(raw: &str) -> String {
    raw.trim().trim_start_matches(['v', 'V']).to_owned()
}

fn parse_semver(raw: &str) -> Option<([u64; 3], bool)> {
    let cleaned = normalize_version(raw);
    let (core, pre) = match cleaned.split_once('-') {
        Some((c, p)) => (c, !p.trim().is_empty()),
        None => (cleaned.as_str(), false),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some(([major, minor, patch], pre))
}

pub fn is_newer_version(current: &str, remote: &str) -> bool {
    match (parse_semver(current), parse_semver(remote)) {
        (Some((cur_nums, cur_pre)), Some((rem_nums, rem_pre))) => {
            if rem_nums != cur_nums {
                rem_nums > cur_nums
            } else {
                cur_pre && !rem_pre
            }
        }
        _ => normalize_version(remote) != normalize_version(current),
    }
}

pub fn parse_release_json(json_text: &str) -> Result<ReleaseInfo> {
    let parsed: Value = serde_json::from_str(json_text).context("解析 GitHub Release JSON 失败")?;
    let release = if let Some(arr) = parsed.as_array() {
        arr.iter()
            .find(|item| !item["draft"].as_bool().unwrap_or(false))
            .context("仓库暂无已发布的 Release")?
    } else {
        &parsed
    };
    let tag = release["tag_name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Release 缺少 tag_name")?
        .to_owned();
    let version = normalize_version(&tag);
    let name = release["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&tag)
        .to_owned();
    let html_url = release["html_url"]
        .as_str()
        .unwrap_or("https://github.com/upend-lab/PCCC/releases")
        .to_owned();
    let body = release["body"].as_str().unwrap_or_default().to_owned();
    let published_at = release["published_at"]
        .as_str()
        .unwrap_or_default()
        .to_owned();

    let asset = release["assets"].as_array().and_then(|assets| {
        if IS_STANDALONE {
            assets
                .iter()
                .find(|a| {
                    a["name"].as_str().is_some_and(|n| {
                        let lower = n.to_ascii_lowercase();
                        lower.contains("standalone") && lower.ends_with(".exe")
                    })
                })
                .or_else(|| {
                    assets.iter().find(|a| {
                        a["name"]
                            .as_str()
                            .is_some_and(|n| n.to_ascii_lowercase().ends_with(".zip"))
                    })
                })
        } else {
            assets
                .iter()
                .find(|a| {
                    a["name"]
                        .as_str()
                        .is_some_and(|n| n.to_ascii_lowercase().ends_with(".zip"))
                })
                .or_else(|| assets.first())
        }
    });

    let asset_name = asset
        .and_then(|a| a["name"].as_str())
        .map(str::to_owned);
    let download_url = asset
        .and_then(|a| a["browser_download_url"].as_str())
        .map(str::to_owned);
    let download_size = asset.and_then(|a| a["size"].as_u64());
    let download_sha256 = asset
        .and_then(|a| a["digest"].as_str())
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(str::to_ascii_lowercase);

    Ok(ReleaseInfo {
        tag,
        version,
        name,
        html_url,
        asset_name,
        download_url,
        download_size,
        download_sha256,
        body,
        published_at,
    })
}

fn run_ps(script: &str, timeout: Duration, cancel: &AtomicBool) -> Result<String> {
    let mut cmd = hidden_command("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]);
    let out = run_command(cmd, timeout, cancel)?;
    ensure!(out.status.success(), "{}", detail(&out));
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn fetch_latest_release(cancel: &AtomicBool) -> Result<ReleaseInfo> {
    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$headers = @{{ 'User-Agent' = 'pccv1-updater'; 'Accept' = 'application/vnd.github+json' }}
try {{
    $resp = Invoke-WebRequest -UseBasicParsing -Uri 'https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest' -Headers $headers -TimeoutSec 15
}} catch {{
    $resp = Invoke-WebRequest -UseBasicParsing -Uri 'https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases?per_page=5' -Headers $headers -TimeoutSec 15
}}
Write-Output ([System.Text.Encoding]::UTF8.GetString($resp.RawContentStream.ToArray()))
"#
    );
    let text = run_ps(&script, Duration::from_secs(25), cancel)
        .context("获取 GitHub 最新版本失败（请检查网络连接或系统代理）")?;
    parse_release_json(&text)
}

pub fn open_url(url: &str) -> Result<()> {
    let mut cmd = hidden_command("cmd");
    cmd.args(["/C", "start", "", url]);
    cmd.spawn().context("无法打开浏览器")?;
    Ok(())
}

pub fn download_and_prepare_update(
    release: &ReleaseInfo,
    app_dir: &Path,
    data_dir: &Path,
    packaged: bool,
    cancel: &AtomicBool,
) -> Result<UpdateOutcome> {
    let url = release
        .download_url
        .as_deref()
        .context("该 Release 未提供可用安装包")?;
    let asset_name = release
        .asset_name
        .as_deref()
        .unwrap_or("pccv-update.zip");

    let updates_dir = data_dir.join("updates");
    fs::create_dir_all(&updates_dir)?;
    let dl_path = updates_dir.join(asset_name);

    let escaped_url = url.replace('\'', "''");
    let escaped_dl = dl_path.to_string_lossy().replace('\'', "''");
    let dl_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$headers = @{{ 'User-Agent' = 'pccv1-updater' }}
Invoke-WebRequest -UseBasicParsing -Uri '{escaped_url}' -Headers $headers -OutFile '{escaped_dl}' -TimeoutSec 180
"#
    );
    run_ps(&dl_script, Duration::from_secs(210), cancel).context("下载更新包失败")?;
    ensure!(dl_path.is_file(), "下载完成后未找到安装包");

    if let Some(expected_hash) = &release.download_sha256 {
        let bytes = fs::read(&dl_path)?;
        let actual_hash = format!("{:x}", Sha256::digest(&bytes));
        ensure!(
            actual_hash.eq_ignore_ascii_case(expected_hash),
            "安装包 SHA-256 校验失败（期望 {expected_hash}，实际 {actual_hash}）"
        );
    }

    let is_exe = asset_name.to_ascii_lowercase().ends_with(".exe");
    let pid = std::process::id();
    let script_path = updates_dir.join("apply_update.ps1");

    if is_exe {
        if !packaged {
            return Ok(UpdateOutcome::DownloadedDevArchive {
                version: release.version.clone(),
                archive_dir: updates_dir,
            });
        }
        let target_exe = std::env::current_exe().unwrap_or_else(|_| app_dir.join("pccv1.exe"));
        let src_escaped = dl_path.to_string_lossy().replace('\'', "''");
        let dst_escaped = target_exe.to_string_lossy().replace('\'', "''");
        let dir_escaped = target_exe
            .parent()
            .unwrap_or(app_dir)
            .to_string_lossy()
            .replace('\'', "''");
        let apply_script = format!(
            r#"
$ErrorActionPreference = 'Stop'
$targetPid = {pid}
for ($i = 0; $i -lt 60; $i++) {{
    if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 250
}}
Copy-Item -LiteralPath '{src_escaped}' -Destination '{dst_escaped}' -Force
Start-Process -FilePath '{dst_escaped}' -WorkingDirectory '{dir_escaped}'
"#
        );
        fs::write(&script_path, apply_script.as_bytes())?;
        return Ok(UpdateOutcome::PreparedRestart {
            version: release.version.clone(),
            script_path,
        });
    }

    let staging_dir = updates_dir.join(format!("staging-{}", release.version));
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    fs::create_dir_all(&staging_dir)?;
    let escaped_stage = staging_dir.to_string_lossy().replace('\'', "''");
    let unzip_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::ExtractToDirectory('{escaped_dl}', '{escaped_stage}')
"#
    );
    run_ps(&unzip_script, Duration::from_secs(60), cancel).context("解压更新包失败")?;

    let payload_root = find_extracted_app_dir(&staging_dir)
        .context("更新包结构异常：未找到 pccv1.exe")?;

    if !packaged || !app_dir.join("pccv1.exe").is_file() {
        return Ok(UpdateOutcome::DownloadedDevArchive {
            version: release.version.clone(),
            archive_dir: payload_root,
        });
    }

    let src_escaped = payload_root.to_string_lossy().replace('\'', "''");
    let dst_escaped = app_dir.to_string_lossy().replace('\'', "''");
    let stage_escaped = staging_dir.to_string_lossy().replace('\'', "''");
    let exe_escaped = app_dir.join("pccv1.exe").to_string_lossy().replace('\'', "''");
    let apply_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$targetPid = {pid}
for ($i = 0; $i -lt 60; $i++) {{
    if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 250
}}
$src = '{src_escaped}'
$dst = '{dst_escaped}'
Get-ChildItem -LiteralPath $src -Recurse -File | ForEach-Object {{
    $rel = $_.FullName.Substring($src.Length).TrimStart('\', '/')
    if ($rel -like 'user-data*' -and (Test-Path -LiteralPath (Join-Path $dst $rel))) {{
        return
    }}
    $targetFile = Join-Path $dst $rel
    $parent = Split-Path -Parent $targetFile
    if (-not (Test-Path -LiteralPath $parent)) {{
        New-Item -ItemType Directory -Path $parent -Force | Out-Null
    }}
    Copy-Item -LiteralPath $_.FullName -Destination $targetFile -Force
}}
Start-Process -FilePath '{exe_escaped}' -WorkingDirectory $dst
Remove-Item -LiteralPath '{stage_escaped}' -Recurse -Force -ErrorAction SilentlyContinue
"#
    );
    fs::write(&script_path, apply_script.as_bytes())?;

    Ok(UpdateOutcome::PreparedRestart {
        version: release.version.clone(),
        script_path,
    })
}

pub fn launch_update_script(script_path: &Path) -> Result<()> {
    let mut cmd = hidden_command("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        &script_path.to_string_lossy(),
    ]);
    cmd.spawn().context("启动更新替换脚本失败")?;
    Ok(())
}

fn find_extracted_app_dir(root: &Path) -> Option<PathBuf> {
    if root.join("pccv1.exe").is_file() {
        return Some(root.to_path_buf());
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.join("pccv1.exe").is_file() {
            return Some(path);
        }
    }
    None
}

pub fn spawn_check_update(
    current_version: String,
    cancel: Arc<AtomicBool>,
    tx: crossbeam_channel::Sender<UpdateOutcome>,
) {
    std::thread::spawn(move || {
        let outcome = match fetch_latest_release(&cancel) {
            Ok(latest) => {
                let has_update = is_newer_version(&current_version, &latest.version);
                UpdateOutcome::Checked { latest, has_update }
            }
            Err(err) => UpdateOutcome::CheckFailed(format!("{err:#}")),
        };
        let _ = tx.send(outcome);
    });
}

pub fn spawn_install_update(
    release: ReleaseInfo,
    app_dir: PathBuf,
    data_dir: PathBuf,
    packaged: bool,
    cancel: Arc<AtomicBool>,
    tx: crossbeam_channel::Sender<UpdateOutcome>,
) {
    std::thread::spawn(move || {
        let outcome = match download_and_prepare_update(
            &release,
            &app_dir,
            &data_dir,
            packaged,
            &cancel,
        ) {
            Ok(ok) => ok,
            Err(err) => UpdateOutcome::InstallFailed(format!("{err:#}")),
        };
        let _ = tx.send(outcome);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_tags_and_prereleases() {
        assert!(is_newer_version("1.1.1", "1.1.2"));
        assert!(is_newer_version("v1.1.1", "v1.2.0"));
        assert!(is_newer_version("1.1.1-rc1", "1.1.1"));
        assert!(!is_newer_version("1.1.1", "v1.1.1"));
        assert!(!is_newer_version("1.2.0", "1.1.9"));
        assert!(!is_newer_version("1.1.1", "1.1.1-rc1"));
    }

    #[test]
    fn parse_release_json_extracts_zip_and_sha256() {
        let sample = r###"{
            "tag_name": "v1.1.2",
            "name": "USB Mapper v1.1.2",
            "html_url": "https://github.com/upend-lab/PCCC/releases/tag/v1.1.2",
            "published_at": "2026-12-13T12:00:00Z",
            "body": "## 更新内容\n- 测试",
            "assets": [
                {
                    "name": "pccv1.1.2-sha256.json",
                    "size": 1024,
                    "browser_download_url": "https://example.com/pccv1.1.2-sha256.json"
                },
                {
                    "name": "pccv1.1.2.zip",
                    "size": 12000000,
                    "digest": "sha256:AABBCCDD",
                    "browser_download_url": "https://example.com/pccv1.1.2.zip"
                }
            ]
        }"###;
        let info = parse_release_json(sample).unwrap();
        assert_eq!(info.tag, "v1.1.2");
        assert_eq!(info.version, "1.1.2");
        assert_eq!(info.asset_name.as_deref(), Some("pccv1.1.2.zip"));
        assert_eq!(info.download_size, Some(12000000));
        assert_eq!(info.download_sha256.as_deref(), Some("aabbccdd"));
    }
}
