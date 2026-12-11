$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RsRoot = Split-Path -Parent $ScriptDir
$RepoRoot = Split-Path -Parent $RsRoot
$DistRoot = Join-Path $RsRoot "dist"
$ReleaseDir = Join-Path $DistRoot "pccv1-rs"
$SingleExePath = Join-Path $DistRoot "pccv1-rs.exe"
$ArchivePath = Join-Path $DistRoot "pccv1-rs.zip"

$RuntimeSource = Join-Path $RepoRoot "tools\scrcpy-win64-v3.3.3"
$RuntimeFiles = @(
    "adb.exe", "AdbWinApi.dll", "AdbWinUsbApi.dll", "scrcpy.exe", "scrcpy-server",
    "avcodec-61.dll", "avformat-61.dll", "avutil-59.dll", "swresample-5.dll",
    "SDL2.dll", "libusb-1.0.dll", "icon.png"
)

foreach ($f in $RuntimeFiles) {
    $p = Join-Path $RuntimeSource $f
    if (-not (Test-Path $p)) {
        throw "Missing runtime file: $p"
    }
}

Write-Host "Building single-file pccv1-rs.exe (release)..."
cargo build --manifest-path (Join-Path $RsRoot "Cargo.toml") --release -p pccc-app
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$BuiltExe = Join-Path $RsRoot "target\release\pccv1-rs.exe"
if (-not (Test-Path $BuiltExe)) {
    throw "Built EXE not found: $BuiltExe"
}

if (Test-Path $ReleaseDir) {
    Remove-Item -Recurse -Force $ReleaseDir
}
New-Item -ItemType Directory -Force -Path $ReleaseDir | Out-Null
Copy-Item -Force $BuiltExe $SingleExePath
Copy-Item -Force $BuiltExe (Join-Path $ReleaseDir "pccv1-rs.exe")

$GuideSrc = Join-Path $RepoRoot "端游灵敏度对齐说明.md"
if (Test-Path $GuideSrc) {
    Copy-Item -Force $GuideSrc (Join-Path $ReleaseDir "端游灵敏度对齐说明.md")
}

$ReadmeText = @"
pccv1-rs · USB Mapper 键鼠控制台（纯 Rust 单文件版）

运行环境：Windows 10/11 64 位。
启动方式：直接双击 pccv1-rs.exe（可单独复制该 EXE 到任意目录运行，已内置默认模板与 scrcpy 3.3.3 / ADB）。

1. 手机开启 USB 调试，使用 USB 数据线连接电脑并在手机上确认调试提示。
2. 首次启动会自动释放内置默认键位与运行时至 %LOCALAPPDATA%\pccv1（若目录不可写则依次回退至 EXE 旁的 user-data 或 %APPDATA%\pccv1）。
3. 在控制台中选择设备并连接，再启动画面镜像。
4. 根据手机画面编辑键位、检查坐标，然后开启键鼠捕获。
5. 按 F12 或 Ctrl+Alt+Q 释放键鼠。

命令行工具：
- pccv1-rs.exe --diagnose   检查 adb / scrcpy / 设备接口状态
- pccv1-rs.exe --hooktest   测试键鼠钩子与 Ctrl+Alt+Q 热键
- pccv1-rs.exe --keys       实时打印按键映射判定
"@
[System.IO.File]::WriteAllText((Join-Path $ReleaseDir "使用说明.txt"), $ReadmeText, [System.Text.UTF8Encoding]::new($true))

$Manifest = @()
$Files = Get-ChildItem -Path $ReleaseDir -Recurse -File | Where-Object {
    $_.Name -ne "文件校验.json"
} | Sort-Object FullName

foreach ($f in $Files) {
    $rel = $f.FullName.Substring($ReleaseDir.Length + 1).Replace('\', '/')
    $hash = (Get-FileHash -Path $f.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $Manifest += [ordered]@{
        file   = $rel
        bytes  = $f.Length
        sha256 = $hash
    }
}
$ManifestJson = ($Manifest | ConvertTo-Json -Depth 3) + "`n"
[System.IO.File]::WriteAllText((Join-Path $ReleaseDir "文件校验.json"), $ManifestJson, [System.Text.UTF8Encoding]::new($false))

if (Test-Path $ArchivePath) { Remove-Item -Force $ArchivePath }
Compress-Archive -Path $ReleaseDir -DestinationPath $ArchivePath -CompressionLevel Optimal

$ExeSizeMb = [math]::Round((Get-Item $SingleExePath).Length / 1MB, 2)
$ZipSizeMb = [math]::Round((Get-Item $ArchivePath).Length / 1MB, 2)
Write-Host "Single EXE : $SingleExePath ($ExeSizeMb MiB)"
Write-Host "Bundle Dir : $ReleaseDir"
Write-Host "Archive    : $ArchivePath ($ZipSizeMb MiB)"
