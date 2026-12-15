use std::{
    fs,
    io::{BufRead, BufReader},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::device::{detail, hidden_command, run_command};
use crate::embedded::IS_STANDALONE;

pub const REPO_OWNER: &str = "upend-lab";
pub const REPO_NAME: &str = "PCC";
pub const ASSET_SLUG: &str = "pcc";

#[cfg(target_arch = "aarch64")]
pub const PLATFORM_KEY: &str = "windows-arm64";
#[cfg(not(target_arch = "aarch64"))]
pub const PLATFORM_KEY: &str = "windows-x86_64";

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
    Progress {
        stage: String,
        downloaded: u64,
        total: Option<u64>,
    },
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

fn pick_preferred_asset_name<'a, T>(
    items: &'a [T],
    name_of: impl Fn(&'a T) -> Option<&'a str>,
) -> Option<&'a T> {
    let platform_marker = format!("-{PLATFORM_KEY}");
    let is_setup = |lower: &str| lower.ends_with("-setup.exe");
    let is_new_binary = |lower: &str| {
        lower.starts_with(&format!("{ASSET_SLUG}-"))
            && lower.contains(&platform_marker)
            && lower.ends_with(".exe")
            && !is_setup(lower)
    };
    let is_legacy_standalone = |lower: &str| lower.contains("standalone") && lower.ends_with(".exe");
    let is_new_archive = |lower: &str| {
        lower.starts_with(&format!("{ASSET_SLUG}-"))
            && lower.contains(&platform_marker)
            && lower.ends_with(".zip")
    };
    let is_any_zip = |lower: &str| lower.ends_with(".zip");

    if IS_STANDALONE {
        items
            .iter()
            .find(|a| name_of(a).is_some_and(|n| is_new_binary(&n.to_ascii_lowercase())))
            .or_else(|| {
                items
                    .iter()
                    .find(|a| name_of(a).is_some_and(|n| is_legacy_standalone(&n.to_ascii_lowercase())))
            })
            .or_else(|| {
                items
                    .iter()
                    .find(|a| name_of(a).is_some_and(|n| is_new_archive(&n.to_ascii_lowercase())))
            })
            .or_else(|| {
                items
                    .iter()
                    .find(|a| name_of(a).is_some_and(|n| is_any_zip(&n.to_ascii_lowercase())))
            })
    } else {
        items
            .iter()
            .find(|a| name_of(a).is_some_and(|n| is_new_archive(&n.to_ascii_lowercase())))
            .or_else(|| {
                items
                    .iter()
                    .find(|a| name_of(a).is_some_and(|n| is_any_zip(&n.to_ascii_lowercase())))
            })
            .or_else(|| items.first())
    }
}

pub fn parse_latest_json(json_text: &str) -> Result<ReleaseInfo> {
    let v: Value = serde_json::from_str(json_text).context("解析 latest.json 失败")?;
    let raw_version = v["version"]
        .as_str()
        .or_else(|| v["tag"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("latest.json 缺少 version")?;
    let version = normalize_version(raw_version);
    ensure!(!version.is_empty(), "latest.json version 无效");
    let tag = v["tag"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("v{version}"));
    let name = v["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("PCC {tag}"));
    let html_url = v["html_url"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/tag/{tag}"));
    let body = v["notes"]
        .as_str()
        .or_else(|| v["body"].as_str())
        .unwrap_or_default()
        .to_owned();
    let published_at = v["published_at"].as_str().unwrap_or_default().to_owned();

    let platform = &v["platforms"][PLATFORM_KEY];
    let preferred = if IS_STANDALONE {
        platform.get("binary").or_else(|| platform.get("archive"))
    } else {
        platform.get("archive").or_else(|| platform.get("binary"))
    };

    let asset_name = preferred
        .and_then(|a| a["name"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let download_url = preferred
        .and_then(|a| a["url"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            asset_name.as_ref().map(|n| {
                format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/download/{tag}/{n}")
            })
        });
    let download_size = preferred.and_then(|a| a["size"].as_u64());
    let download_sha256 = preferred
        .and_then(|a| a["sha256"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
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
        .unwrap_or("https://github.com/upend-lab/PCC/releases")
        .to_owned();
    let body = release["body"].as_str().unwrap_or_default().to_owned();
    let published_at = release["published_at"]
        .as_str()
        .unwrap_or_default()
        .to_owned();

    let asset = release["assets"]
        .as_array()
        .and_then(|assets| pick_preferred_asset_name(assets, |a| a["name"].as_str()));

    let asset_name = asset.and_then(|a| a["name"].as_str()).map(str::to_owned);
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

pub fn parse_web_release_manifest(
    tag: &str,
    manifest_json: Option<&str>,
    body: String,
    published_at: String,
) -> Result<ReleaseInfo> {
    let tag = tag.trim().to_owned();
    ensure!(!tag.is_empty(), "未解析到有效 Release Tag");
    let version = normalize_version(&tag);
    let html_url = format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/tag/{tag}");
    let default_asset = if IS_STANDALONE {
        format!("{ASSET_SLUG}-{version}-{PLATFORM_KEY}.exe")
    } else {
        format!("{ASSET_SLUG}-{version}-{PLATFORM_KEY}.zip")
    };

    let (asset_name, download_size, download_sha256) = if let Some(text) = manifest_json {
        if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) {
            if let Some(chosen) = pick_preferred_asset_name(&items, |i| i["file"].as_str()) {
                (
                    chosen["file"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or(default_asset),
                    chosen["bytes"].as_u64(),
                    chosen["sha256"].as_str().map(str::to_ascii_lowercase),
                )
            } else {
                (default_asset, None, None)
            }
        } else {
            (default_asset, None, None)
        }
    } else {
        (default_asset, None, None)
    };

    let download_url =
        format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/download/{tag}/{asset_name}");
    Ok(ReleaseInfo {
        tag: tag.clone(),
        version: version.clone(),
        name: format!("PCC {tag}"),
        html_url,
        asset_name: Some(asset_name),
        download_url: Some(download_url),
        download_size,
        download_sha256,
        body,
        published_at,
    })
}

fn run_ps(script: &str, timeout: Duration, cancel: &AtomicBool) -> Result<String> {
    let mut cmd = hidden_command("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        script,
    ]);
    let out = run_command(cmd, timeout, cancel)?;
    ensure!(out.status.success(), "{}", detail(&out));
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Check latest GitHub release via Web redirect + CDN sha256 manifest first (ZERO API rate limit!).
/// Falls back to GitHub API only if web redirect is unavailable.
pub fn fetch_latest_release(cancel: &AtomicBool) -> Result<ReleaseInfo> {
    let web_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

function Resolve-LatestTag {{
    $curUrl = 'https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/latest'
    for ($hop = 0; $hop -lt 5; $hop++) {{
        $req = [System.Net.HttpWebRequest]::Create($curUrl)
        $req.UserAgent = 'PCC-Updater'
        $req.Timeout = 15000
        $req.ReadWriteTimeout = 15000
        $req.AllowAutoRedirect = $false
        $loc = $null
        try {{
            $resp = $req.GetResponse()
            $loc = $resp.Headers['Location']
            $finalUri = $resp.ResponseUri.AbsoluteUri
            $resp.Close()
            if ([string]::IsNullOrEmpty($loc)) {{ $loc = $finalUri }}
        }} catch [System.Net.WebException] {{
            $resp = $_.Exception.Response
            if ($null -eq $resp) {{ throw }}
            $loc = $resp.Headers['Location']
            $resp.Close()
        }}
        if ($loc -match '/releases/tag/([^/?#]+)') {{
            return $Matches[1]
        }}
        if ([string]::IsNullOrEmpty($loc)) {{ break }}
        if ($loc.StartsWith('/')) {{ $loc = 'https://github.com' + $loc }}
        $curUrl = $loc
    }}
    throw "Unable to parse latest tag from redirect: $curUrl"
}}

$tag = Resolve-LatestTag
$ver = $tag.TrimStart('v', 'V')
$latestJson = ''
try {{
    $lUrl = "https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/download/$tag/latest.json"
    $lResp = Invoke-WebRequest -UseBasicParsing -Uri $lUrl -Headers @{{ 'User-Agent' = 'PCC-Updater' }} -TimeoutSec 15
    $latestJson = [System.Text.Encoding]::UTF8.GetString($lResp.RawContentStream.ToArray())
}} catch {{
    $latestJson = ''
}}

$manifest = ''
if ([string]::IsNullOrWhiteSpace($latestJson)) {{
    try {{
        $mUrl = "https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/download/$tag/pccv$ver-sha256.json"
        $mResp = Invoke-WebRequest -UseBasicParsing -Uri $mUrl -Headers @{{ 'User-Agent' = 'PCC-Updater' }} -TimeoutSec 15
        $manifest = [System.Text.Encoding]::UTF8.GetString($mResp.RawContentStream.ToArray())
    }} catch {{
        $manifest = ''
    }}
}}

$body = ''
$pub = ''
try {{
    $aUrl = "https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/tags/$tag"
    $aResp = Invoke-WebRequest -UseBasicParsing -Uri $aUrl -Headers @{{ 'User-Agent' = 'PCC-Updater'; 'Accept' = 'application/vnd.github+json' }} -TimeoutSec 5
    $aObj = ([System.Text.Encoding]::UTF8.GetString($aResp.RawContentStream.ToArray())) | ConvertFrom-Json
    if ($aObj.body) {{ $body = [string]$aObj.body }}
    if ($aObj.published_at) {{ $pub = [string]$aObj.published_at }}
}} catch {{
    # Optional notes only; ignore rate limits gracefully.
}}

$out = @{{
    tag = $tag
    latest_json = $latestJson
    manifest = $manifest
    body = $body
    published_at = $pub
}} | ConvertTo-Json -Depth 4 -Compress
Write-Output $out
"#
    );

    if let Ok(raw) = run_ps(&web_script, Duration::from_secs(25), cancel) {
        if let Ok(obj) = serde_json::from_str::<Value>(raw.trim()) {
            let body = obj["body"].as_str().unwrap_or_default().to_owned();
            let pub_at = obj["published_at"].as_str().unwrap_or_default().to_owned();
            if let Some(latest_text) = obj["latest_json"].as_str().filter(|s| !s.trim().is_empty()) {
                if let Ok(mut info) = parse_latest_json(latest_text) {
                    if info.body.trim().is_empty() && !body.is_empty() {
                        info.body = body;
                    }
                    if info.published_at.trim().is_empty() && !pub_at.is_empty() {
                        info.published_at = pub_at;
                    }
                    return Ok(info);
                }
            }
            if let Some(tag) = obj["tag"].as_str().filter(|s| !s.trim().is_empty()) {
                let manifest = obj["manifest"].as_str().filter(|s| !s.trim().is_empty());
                return parse_web_release_manifest(tag, manifest, body, pub_at);
            }
        }
    }

    // Fallback to GitHub REST API if web redirect failed
    let api_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$headers = @{{ 'User-Agent' = 'PCC-Updater'; 'Accept' = 'application/vnd.github+json' }}
$resp = Invoke-WebRequest -UseBasicParsing -Uri 'https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest' -Headers $headers -TimeoutSec 15
Write-Output ([System.Text.Encoding]::UTF8.GetString($resp.RawContentStream.ToArray()))
"#
    );
    let text = run_ps(&api_script, Duration::from_secs(20), cancel)
        .context("获取最新版本失败（请检查网络连接或系统代理）")?;
    parse_release_json(&text)
}

pub fn open_url(url: &str) -> Result<()> {
    let mut cmd = hidden_command("cmd");
    cmd.args(["/C", "start", "", url]);
    cmd.spawn().context("无法打开浏览器")?;
    Ok(())
}

fn stream_download(
    url: &str,
    dest: &Path,
    expected_total: Option<u64>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<()> {
    let escaped_url = url.replace('\'', "''");
    let escaped_dl = dest.to_string_lossy().replace('\'', "''");
    let dl_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$req = [System.Net.HttpWebRequest]::Create('{escaped_url}')
$req.UserAgent = 'PCC-Updater'
$req.Timeout = 30000
$req.ReadWriteTimeout = 60000
$req.AllowAutoRedirect = $true
$resp = $req.GetResponse()
$total = $resp.ContentLength
$inStream = $resp.GetResponseStream()
$outStream = [System.IO.File]::Create('{escaped_dl}')
$buf = New-Object byte[] 65536
[int64]$done = 0
$sw = [System.Diagnostics.Stopwatch]::StartNew()
$lastMs = -1000
try {{
    while (($read = $inStream.Read($buf, 0, $buf.Length)) -gt 0) {{
        $outStream.Write($buf, 0, $read)
        $done += $read
        if ($sw.ElapsedMilliseconds - $lastMs -ge 100) {{
            $lastMs = $sw.ElapsedMilliseconds
            [Console]::Out.WriteLine("PROGRESS:$done`:$total")
            [Console]::Out.Flush()
        }}
    }}
    [Console]::Out.WriteLine("PROGRESS:$done`:$total")
    [Console]::Out.Flush()
}} finally {{
    $outStream.Close()
    $inStream.Close()
    $resp.Close()
}}
"#
    );

    let mut cmd = hidden_command("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &dl_script,
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = cmd.spawn().context("启动下载进程失败")?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut BufReader::new(stderr), &mut s);
        s
    });

    let started = Instant::now();
    let timeout = Duration::from_secs(240);
    let reader = BufReader::new(stdout);
    for line in reader.lines() {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("更新下载已取消");
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            bail!("更新下载超时");
        }
        let Ok(line) = line else { break };
        if let Some(rest) = line.trim().strip_prefix("PROGRESS:") {
            let mut parts = rest.split(':');
            if let Some(done) = parts.next().and_then(|v| v.parse::<u64>().ok()) {
                let total = parts
                    .next()
                    .and_then(|v| v.parse::<i64>().ok())
                    .filter(|&v| v > 0)
                    .map(|v| v as u64)
                    .or(expected_total);
                on_progress(done, total);
            }
        }
    }

    let status = child.wait()?;
    let err_text = err_reader.join().unwrap_or_default();
    ensure!(
        status.success(),
        "下载更新包失败：{}",
        err_text.trim()
    );
    ensure!(dest.is_file(), "下载完成后未找到安装包");
    Ok(())
}

fn write_ps1_utf8_bom(path: &Path, content: &str) -> Result<()> {
    let mut bytes = Vec::with_capacity(3 + content.len());
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(content.as_bytes());
    fs::write(path, bytes)?;
    Ok(())
}

fn build_standalone_apply_script(
    log_path: &Path,
    pid: u32,
    src_exe: &Path,
    dst_exe: &Path,
    work_dir: &Path,
) -> String {
    let log_escaped = log_path.to_string_lossy().replace('\'', "''");
    let src_escaped = src_exe.to_string_lossy().replace('\'', "''");
    let dst_escaped = dst_exe.to_string_lossy().replace('\'', "''");
    let dir_escaped = work_dir.to_string_lossy().replace('\'', "''");
    format!(
        r#"$ErrorActionPreference = 'Stop'
$log = '{log_escaped}'
function Log($msg) {{
    Add-Content -LiteralPath $log -Encoding UTF8 -Value ("[" + (Get-Date -Format 'HH:mm:ss') + "] " + $msg) -ErrorAction SilentlyContinue
}}
try {{
    Log "Start standalone update to {dst_escaped}"
    $targetPid = {pid}
    for ($i = 0; $i -lt 80; $i++) {{
        if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}
        Start-Sleep -Milliseconds 250
    }}
    Start-Sleep -Milliseconds 350
    Unblock-File -LiteralPath '{src_escaped}' -ErrorAction SilentlyContinue
    $copied = $false
    for ($retry = 0; $retry -lt 25; $retry++) {{
        try {{
            Copy-Item -LiteralPath '{src_escaped}' -Destination '{dst_escaped}' -Force
            $copied = $true
            break
        }} catch {{
            Log ("Copy retry " + $retry + ": " + $_.Exception.Message)
            Start-Sleep -Milliseconds 300
        }}
    }}
    if (-not $copied) {{ throw 'Failed to overwrite target executable' }}
    Unblock-File -LiteralPath '{dst_escaped}' -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 250
    Log "Launching updated exe"
    Start-Process -FilePath '{dst_escaped}' -WorkingDirectory '{dir_escaped}'
    Log "Launched successfully"
}} catch {{
    $errText = $_.Exception.Message
    Log ("ERROR: " + $_.Exception.ToString())
    try {{
        Add-Type -AssemblyName System.Windows.Forms
        [System.Windows.Forms.MessageBox]::Show("PCC update failed:`r`n$errText`r`n`r`nLog: $log", 'PCC Update Error', 'OK', 'Error') | Out-Null
    }} catch {{}}
}}
"#
    )
}

fn build_directory_apply_script(
    log_path: &Path,
    pid: u32,
    src_dir: &Path,
    dst_dir: &Path,
    stage_dir: &Path,
    exe_path: &Path,
) -> String {
    let log_escaped = log_path.to_string_lossy().replace('\'', "''");
    let src_escaped = src_dir.to_string_lossy().replace('\'', "''");
    let dst_escaped = dst_dir.to_string_lossy().replace('\'', "''");
    let stage_escaped = stage_dir.to_string_lossy().replace('\'', "''");
    let exe_escaped = exe_path.to_string_lossy().replace('\'', "''");
    format!(
        r#"$ErrorActionPreference = 'Stop'
$log = '{log_escaped}'
function Log($msg) {{
    Add-Content -LiteralPath $log -Encoding UTF8 -Value ("[" + (Get-Date -Format 'HH:mm:ss') + "] " + $msg) -ErrorAction SilentlyContinue
}}
try {{
    Log "Start directory update to {dst_escaped}"
    $targetPid = {pid}
    for ($i = 0; $i -lt 80; $i++) {{
        if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}
        Start-Sleep -Milliseconds 250
    }}
    Start-Sleep -Milliseconds 350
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
        Unblock-File -LiteralPath $_.FullName -ErrorAction SilentlyContinue
        $copied = $false
        for ($retry = 0; $retry -lt 25; $retry++) {{
            try {{
                Copy-Item -LiteralPath $_.FullName -Destination $targetFile -Force
                $copied = $true
                break
            }} catch {{
                Log ("Retry " + $retry + " for " + $rel + ": " + $_.Exception.Message)
                Start-Sleep -Milliseconds 300
            }}
        }}
        if (-not $copied) {{ throw ('Failed to replace file: ' + $rel) }}
    }}
    Unblock-File -LiteralPath '{exe_escaped}' -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 250
    Log "Launching updated exe"
    Start-Process -FilePath '{exe_escaped}' -WorkingDirectory $dst
    Remove-Item -LiteralPath '{stage_escaped}' -Recurse -Force -ErrorAction SilentlyContinue
    Log "Launched successfully"
}} catch {{
    $errText = $_.Exception.Message
    Log ("ERROR: " + $_.Exception.ToString())
    try {{
        Add-Type -AssemblyName System.Windows.Forms
        [System.Windows.Forms.MessageBox]::Show("PCC update failed:`r`n$errText`r`n`r`nLog: $log", 'PCC Update Error', 'OK', 'Error') | Out-Null
    }} catch {{}}
}}
"#
    )
}

pub fn download_and_prepare_update(
    release: &ReleaseInfo,
    app_dir: &Path,
    data_dir: &Path,
    packaged: bool,
    cancel: &AtomicBool,
    mut emit_progress: impl FnMut(&str, u64, Option<u64>),
) -> Result<UpdateOutcome> {
    let url = release
        .download_url
        .as_deref()
        .context("该 Release 未提供可用安装包")?;
    let asset_name = release
        .asset_name
        .as_deref()
        .unwrap_or("pcc-update.zip");

    let updates_dir = data_dir.join("updates");
    fs::create_dir_all(&updates_dir)?;
    let dl_path = updates_dir.join(asset_name);

    emit_progress("正在连接并下载安装包…", 0, release.download_size);
    stream_download(url, &dl_path, release.download_size, cancel, &mut |done, total| {
        emit_progress("正在下载安装包…", done, total);
    })?;

    let final_size = fs::metadata(&dl_path).map(|m| m.len()).ok();
    emit_progress("正在校验安装包 SHA-256…", final_size.unwrap_or(0), final_size);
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
    let log_path = updates_dir.join("apply_update.log");

    if is_exe {
        if !packaged {
            return Ok(UpdateOutcome::DownloadedDevArchive {
                version: release.version.clone(),
                archive_dir: updates_dir,
            });
        }
        emit_progress("正在准备替换并重启 PCC…", final_size.unwrap_or(0), final_size);
        let target_exe = std::env::current_exe().unwrap_or_else(|_| app_dir.join("PCC.exe"));
        let work_dir = target_exe.parent().unwrap_or(app_dir);
        let apply_script =
            build_standalone_apply_script(&log_path, pid, &dl_path, &target_exe, work_dir);
        write_ps1_utf8_bom(&script_path, &apply_script)?;
        return Ok(UpdateOutcome::PreparedRestart {
            version: release.version.clone(),
            script_path,
        });
    }

    emit_progress("正在解压安装包…", final_size.unwrap_or(0), final_size);
    let staging_dir = updates_dir.join(format!("staging-{}", release.version));
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    fs::create_dir_all(&staging_dir)?;
    let escaped_dl = dl_path.to_string_lossy().replace('\'', "''");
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

    let (payload_root, exe_name) = find_extracted_app_dir(&staging_dir)
        .context("更新包结构异常：未找到 PCC.exe")?;

    let has_local_exe = app_dir.join("PCC.exe").is_file() || app_dir.join("pccv1.exe").is_file();
    if !packaged || !has_local_exe {
        return Ok(UpdateOutcome::DownloadedDevArchive {
            version: release.version.clone(),
            archive_dir: payload_root,
        });
    }

    emit_progress("正在准备替换并重启 PCC…", final_size.unwrap_or(0), final_size);
    let exe_path = app_dir.join(exe_name);
    let apply_script = build_directory_apply_script(
        &log_path,
        pid,
        &payload_root,
        app_dir,
        &staging_dir,
        &exe_path,
    );
    write_ps1_utf8_bom(&script_path, &apply_script)?;

    Ok(UpdateOutcome::PreparedRestart {
        version: release.version.clone(),
        script_path,
    })
}

pub fn launch_update_script(script_path: &Path) -> Result<()> {
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;
    let mut cmd = Command::new("powershell");
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        &script_path.to_string_lossy(),
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    cmd.spawn().context("启动更新替换脚本失败")?;
    Ok(())
}

fn find_extracted_app_dir(root: &Path) -> Option<(PathBuf, &'static str)> {
    for exe in ["PCC.exe", "pccv1.exe"] {
        if root.join(exe).is_file() {
            return Some((root.to_path_buf(), exe));
        }
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            for exe in ["PCC.exe", "pccv1.exe"] {
                if path.join(exe).is_file() {
                    return Some((path, exe));
                }
            }
        }
    }
    None
}

pub fn spawn_check_update(
    current_version: String,
    cancel: Arc<AtomicBool>,
    tx: crossbeam_channel::Sender<UpdateOutcome>,
    wake: Arc<dyn Fn() + Send + Sync>,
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
        wake();
    });
}

pub fn spawn_install_update(
    release: ReleaseInfo,
    app_dir: PathBuf,
    data_dir: PathBuf,
    packaged: bool,
    cancel: Arc<AtomicBool>,
    tx: crossbeam_channel::Sender<UpdateOutcome>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    std::thread::spawn(move || {
        let progress_tx = tx.clone();
        let progress_wake = wake.clone();
        let outcome = match download_and_prepare_update(
            &release,
            &app_dir,
            &data_dir,
            packaged,
            &cancel,
            move |stage, downloaded, total| {
                let _ = progress_tx.send(UpdateOutcome::Progress {
                    stage: stage.to_owned(),
                    downloaded,
                    total,
                });
                progress_wake();
            },
        ) {
            Ok(ok) => ok,
            Err(err) => UpdateOutcome::InstallFailed(format!("{err:#}")),
        };
        let _ = tx.send(outcome);
        wake();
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
            "name": "PCC v1.1.2",
            "html_url": "https://github.com/upend-lab/PCC/releases/tag/v1.1.2",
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

    #[test]
    fn parse_web_release_manifest_builds_direct_cdn_url_without_api() {
        let manifest = r#"[
            {"file":"pccv1.2.0.zip","bytes":14000000,"sha256":"deadbeef"},
            {"file":"pccv1.2.0-standalone.exe","bytes":13000000,"sha256":"cafebabe"}
        ]"#;
        let info = parse_web_release_manifest("v1.2.0", Some(manifest), String::new(), String::new()).unwrap();
        assert_eq!(info.tag, "v1.2.0");
        assert_eq!(info.version, "1.2.0");
        if IS_STANDALONE {
            assert_eq!(info.asset_name.as_deref(), Some("pccv1.2.0-standalone.exe"));
            assert_eq!(
                info.download_url.as_deref(),
                Some("https://github.com/upend-lab/PCC/releases/download/v1.2.0/pccv1.2.0-standalone.exe")
            );
            assert_eq!(info.download_size, Some(13000000));
            assert_eq!(info.download_sha256.as_deref(), Some("cafebabe"));
        } else {
            assert_eq!(info.asset_name.as_deref(), Some("pccv1.2.0.zip"));
            assert_eq!(
                info.download_url.as_deref(),
                Some("https://github.com/upend-lab/PCC/releases/download/v1.2.0/pccv1.2.0.zip")
            );
            assert_eq!(info.download_size, Some(14000000));
            assert_eq!(info.download_sha256.as_deref(), Some("deadbeef"));
        }
    }

    #[test]
    fn parse_latest_json_selects_platform_artifact_and_sha256() {
        let sample = r###"{
            "slug": "pcc",
            "version": "1.2.5",
            "tag": "v1.2.5",
            "name": "PCC v1.2.5",
            "published_at": "2026-12-15T10:00:00Z",
            "notes": "发布说明",
            "html_url": "https://github.com/upend-lab/PCC/releases/tag/v1.2.5",
            "platforms": {
                "windows-x86_64": {
                    "binary": {
                        "name": "pcc-1.2.5-windows-x86_64.exe",
                        "url": "https://github.com/upend-lab/PCC/releases/download/v1.2.5/pcc-1.2.5-windows-x86_64.exe",
                        "size": 11000000,
                        "sha256": "1111AAAA"
                    },
                    "archive": {
                        "name": "pcc-1.2.5-windows-x86_64.zip",
                        "url": "https://github.com/upend-lab/PCC/releases/download/v1.2.5/pcc-1.2.5-windows-x86_64.zip",
                        "size": 12000000,
                        "sha256": "2222BBBB"
                    },
                    "installer": {
                        "name": "pcc-1.2.5-windows-x86_64-setup.exe",
                        "url": "https://github.com/upend-lab/PCC/releases/download/v1.2.5/pcc-1.2.5-windows-x86_64-setup.exe",
                        "size": 13000000,
                        "sha256": "3333CCCC"
                    }
                }
            }
        }"###;
        let info = parse_latest_json(sample).unwrap();
        assert_eq!(info.tag, "v1.2.5");
        assert_eq!(info.version, "1.2.5");
        assert_eq!(info.body, "发布说明");
        if IS_STANDALONE {
            assert_eq!(info.asset_name.as_deref(), Some("pcc-1.2.5-windows-x86_64.exe"));
            assert_eq!(info.download_size, Some(11000000));
            assert_eq!(info.download_sha256.as_deref(), Some("1111aaaa"));
        } else {
            assert_eq!(info.asset_name.as_deref(), Some("pcc-1.2.5-windows-x86_64.zip"));
            assert_eq!(info.download_size, Some(12000000));
            assert_eq!(info.download_sha256.as_deref(), Some("2222bbbb"));
        }
    }

    #[test]
    fn parse_release_json_prefers_new_naming_and_ignores_setup_exe() {
        let sample = r###"{
            "tag_name": "v1.2.5",
            "name": "PCC v1.2.5",
            "html_url": "https://github.com/upend-lab/PCC/releases/tag/v1.2.5",
            "published_at": "2026-12-15T12:00:00Z",
            "body": "## 更新内容",
            "assets": [
                {
                    "name": "SHA256SUMS.txt",
                    "size": 512,
                    "browser_download_url": "https://example.com/SHA256SUMS.txt"
                },
                {
                    "name": "pcc-1.2.5-windows-x86_64-setup.exe",
                    "size": 14000000,
                    "digest": "sha256:9999",
                    "browser_download_url": "https://example.com/pcc-1.2.5-windows-x86_64-setup.exe"
                },
                {
                    "name": "pcc-1.2.5-windows-x86_64.exe",
                    "size": 11500000,
                    "digest": "sha256:AAAA",
                    "browser_download_url": "https://example.com/pcc-1.2.5-windows-x86_64.exe"
                },
                {
                    "name": "pcc-1.2.5-windows-x86_64.zip",
                    "size": 12500000,
                    "digest": "sha256:BBBB",
                    "browser_download_url": "https://example.com/pcc-1.2.5-windows-x86_64.zip"
                }
            ]
        }"###;
        let info = parse_release_json(sample).unwrap();
        if IS_STANDALONE {
            assert_eq!(info.asset_name.as_deref(), Some("pcc-1.2.5-windows-x86_64.exe"));
            assert_eq!(info.download_sha256.as_deref(), Some("aaaa"));
        } else {
            assert_eq!(info.asset_name.as_deref(), Some("pcc-1.2.5-windows-x86_64.zip"));
            assert_eq!(info.download_sha256.as_deref(), Some("bbbb"));
        }
    }

    #[test]
    fn generated_apply_scripts_have_utf8_bom_and_parse_cleanly_in_powershell() {
        let dir = tempfile::tempdir().unwrap();
        let cn_dst = dir.path().join("中文路径_PCC");
        let log = dir.path().join("apply_update.log");
        let exe = cn_dst.join("PCC.exe");

        let s1 = build_standalone_apply_script(&log, 99999, &dir.path().join("dl.exe"), &exe, &cn_dst);
        let p1 = dir.path().join("standalone.ps1");
        write_ps1_utf8_bom(&p1, &s1).unwrap();

        let s2 = build_directory_apply_script(&log, 99999, &dir.path().join("stage"), &cn_dst, &dir.path().join("stage"), &exe);
        let p2 = dir.path().join("dir.ps1");
        write_ps1_utf8_bom(&p2, &s2).unwrap();

        for p in [&p1, &p2] {
            let raw = fs::read(p).unwrap();
            assert!(raw.starts_with(&[0xEF, 0xBB, 0xBF]), "missing UTF-8 BOM");
            let escaped = p.to_string_lossy().replace('\'', "''");
            let check = format!(
                "$tokens=$null; $errors=$null; [void][System.Management.Automation.Language.Parser]::ParseFile('{escaped}', [ref]$tokens, [ref]$errors); if ($errors.Count -gt 0) {{ throw ($errors | Out-String) }}"
            );
            run_ps(&check, Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
        }
    }
}
