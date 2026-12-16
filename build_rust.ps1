param(
    [switch]$SkipBuild,
    [switch]$SkipStandalone,
    [switch]$SkipInstaller,
    [switch]$RequireInstaller,
    [switch]$NoZip,
    [switch]$RefreshProfiles,
    [switch]$SkipUserData,
    [string]$TargetDir = '.build/rust-target',
    [string]$Version = '',
    [string]$Os = 'windows',
    [string]$Arch = 'x86_64',
    [string]$PublishedAt = ''
)

$ErrorActionPreference = 'Stop'
$ProjectRoot = $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($Version)) {
    $CargoToml = Get-Content -LiteralPath (Join-Path $ProjectRoot 'Cargo.toml') -Raw
    if ($CargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        $Version = '1.2.4'
    }
}
$Slug = 'pcc'
$Version = $Version.Trim().TrimStart('v', 'V')
$Tag = "v$Version"
$Os = $Os.Trim().ToLowerInvariant()
$Arch = $Arch.Trim().ToLowerInvariant()
$PlatformKey = "$Os-$Arch"
$BaseName = "$Slug-$Version-$PlatformKey"
$BuildRoot = Join-Path $ProjectRoot '.build'
$CargoTarget = if ([System.IO.Path]::IsPathRooted($TargetDir)) { $TargetDir } else { Join-Path $ProjectRoot $TargetDir }
$DistRoot = Join-Path $ProjectRoot 'dist'
$Output = Join-Path $DistRoot $BaseName
$Archive = Join-Path $DistRoot "$BaseName.zip"
$StandaloneExe = Join-Path $DistRoot "$BaseName.exe"
$SetupBaseName = "$BaseName-setup"
$SetupExe = Join-Path $DistRoot "$SetupBaseName.exe"
$LatestJsonPath = Join-Path $DistRoot 'latest.json'
$ChecksumsPath = Join-Path $DistRoot 'SHA256SUMS.txt'
$RepoOwner = 'upend-lab'
$RepoName = 'PCC'
$Runtime = Join-Path $ProjectRoot 'tools/scrcpy-win64-v3.3.3'
$RuntimeFiles = @(
    'adb.exe', 'AdbWinApi.dll', 'AdbWinUsbApi.dll', 'scrcpy.exe', 'scrcpy-server',
    'avcodec-61.dll', 'avformat-61.dll', 'avutil-59.dll', 'swresample-5.dll',
    'SDL2.dll', 'libusb-1.0.dll', 'icon.png'
)

foreach ($Name in $RuntimeFiles) {
    if (-not (Test-Path -LiteralPath (Join-Path $Runtime $Name) -PathType Leaf)) {
        throw "Missing runtime file: $Name"
    }
}

$Cargo = Get-Command cargo -ErrorAction SilentlyContinue
$CargoPath = if ($Cargo) { $Cargo.Source } else { Join-Path $env:USERPROFILE '.cargo/bin/cargo.exe' }

function Invoke-DiagnoseSmoke([string]$ExePath, [string]$WorkingDir, [string]$Label) {
    $SmokeData = Join-Path $BuildRoot ('rust-package-smoke/' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $SmokeData -Force | Out-Null
    $OriginalData = [Environment]::GetEnvironmentVariable('USBMAPPER_DATA_DIR', 'Process')
    try {
        $env:USBMAPPER_DATA_DIR = $SmokeData
        $Process = Start-Process -FilePath $ExePath -ArgumentList '--diagnose' -WorkingDirectory $WorkingDir -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $SmokeData 'diagnose.stdout.txt') -RedirectStandardError (Join-Path $SmokeData 'diagnose.stderr.txt')
        $null = $Process.Handle
        if (-not $Process.WaitForExit(30000)) { $Process.Kill(); throw "$Label diagnosis timed out." }
        $Process.WaitForExit()
        if ($Process.ExitCode -ne 0) {
            $ErrOut = Get-Content -LiteralPath (Join-Path $SmokeData 'diagnose.stderr.txt') -Raw -ErrorAction SilentlyContinue
            throw "$Label diagnosis failed: $($Process.ExitCode)`n$ErrOut"
        }
    } finally {
        [Environment]::SetEnvironmentVariable('USBMAPPER_DATA_DIR', $OriginalData, 'Process')
    }
}

if (-not $SkipBuild) {
    $OriginalAppVersion = [Environment]::GetEnvironmentVariable('PCCV_APP_VERSION', 'Process')
    $OriginalRustFlags = [Environment]::GetEnvironmentVariable('RUSTFLAGS', 'Process')
    Push-Location $ProjectRoot
    try {
        $env:PCCV_APP_VERSION = $Version
        $env:RUSTFLAGS = if ([string]::IsNullOrWhiteSpace($OriginalRustFlags)) { '-C target-feature=+crt-static' } else { "$OriginalRustFlags -C target-feature=+crt-static" }
        & $CargoPath clean -p pccv1 --release --target-dir $CargoTarget
        if ($LASTEXITCODE -ne 0) { throw "Cargo clean failed: $LASTEXITCODE" }
        & $CargoPath build --release --locked --target-dir $CargoTarget
        if ($LASTEXITCODE -ne 0) { throw "Cargo build failed: $LASTEXITCODE" }
    } finally {
        [Environment]::SetEnvironmentVariable('PCCV_APP_VERSION', $OriginalAppVersion, 'Process')
        [Environment]::SetEnvironmentVariable('RUSTFLAGS', $OriginalRustFlags, 'Process')
        Pop-Location
    }
}

$BuiltExe = Join-Path $CargoTarget 'release/PCC.exe'
if (-not (Test-Path -LiteralPath $BuiltExe -PathType Leaf)) { throw "Missing Rust release: $BuiltExe" }
New-Item -ItemType Directory -Path $Output -Force | Out-Null
Remove-Item -LiteralPath (Join-Path $Output 'pccv1.exe') -Force -ErrorAction SilentlyContinue
$Files = [System.Collections.Generic.List[string]]::new()

function Add-ReleaseFile([string]$Source, [string]$Relative, [switch]$Preserve) {
    $Destination = Join-Path $Output $Relative
    New-Item -ItemType Directory -Path (Split-Path $Destination -Parent) -Force | Out-Null
    if (-not $Preserve -or -not (Test-Path -LiteralPath $Destination)) {
        Copy-Item -LiteralPath $Source -Destination $Destination -Force
    }
    $Files.Add($Relative.Replace('\', '/'))
}

Add-ReleaseFile $BuiltExe 'PCC.exe'
$VsWhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$Crt = $null
if (Test-Path -LiteralPath $VsWhere) {
    $VsInstall = & $VsWhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if ($VsInstall) {
        $Crt = Get-ChildItem -LiteralPath (Join-Path $VsInstall 'VC/Redist/MSVC') -Filter 'vcruntime140.dll' -Recurse -File |
            Where-Object { $_.FullName -match '\\x64\\Microsoft\.VC\d+\.CRT\\vcruntime140\.dll$' } |
            Sort-Object FullName -Descending | Select-Object -First 1
    }
}
if (-not $Crt) { throw 'Missing x64 Microsoft Visual C++ redistributable vcruntime140.dll.' }
Add-ReleaseFile $Crt.FullName 'vcruntime140.dll'
foreach ($Name in $RuntimeFiles) {
    Add-ReleaseFile (Join-Path $Runtime $Name) "tools/scrcpy-win64-v3.3.3/$Name"
}
foreach ($Profile in Get-ChildItem -LiteralPath (Join-Path $ProjectRoot 'profiles') -Filter '*.json' -File) {
    Add-ReleaseFile $Profile.FullName "profiles/$($Profile.Name)" -Preserve:(-not $RefreshProfiles)
}
$UserProfiles = Join-Path $ProjectRoot 'user-data/profiles'
if (-not $SkipUserData -and (Test-Path -LiteralPath $UserProfiles)) {
    foreach ($Profile in Get-ChildItem -LiteralPath $UserProfiles -Filter '*.json' -File) {
        if ($Profile.Name -notlike '*.before-*') {
            Add-ReleaseFile $Profile.FullName "user-data/profiles/$($Profile.Name)" -Preserve:(-not $RefreshProfiles)
        }
    }
}
$Settings = Join-Path $ProjectRoot 'user-data/settings.json'
if (-not $SkipUserData -and (Test-Path -LiteralPath $Settings)) {
    $ReleaseSettings = Get-Content -LiteralPath $Settings -Raw | ConvertFrom-Json
    $ReleaseSettings.PSObject.Properties.Remove('serial')
    $ReleaseSettingsPath = Join-Path $BuildRoot 'rust-release-settings.json'
    New-Item -ItemType Directory -Path $BuildRoot -Force | Out-Null
    $ReleaseSettings | ConvertTo-Json -Depth 20 | Set-Content -LiteralPath $ReleaseSettingsPath -Encoding UTF8
    Add-ReleaseFile $ReleaseSettingsPath 'user-data/settings.json'
}
Add-ReleaseFile (Join-Path $ProjectRoot 'docs/sensitivity.md') '端游灵敏度对齐说明.md'
$VersionReleaseNote = @(
    (Join-Path $ProjectRoot "docs/releases/$Tag.md"),
    (Join-Path $ProjectRoot "docs/releases/pccv$Version.md"),
    (Join-Path $ProjectRoot "docs/releases/$BaseName.md")
) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
$ReleaseNote = $VersionReleaseNote
if (-not $ReleaseNote) {
    $ReleaseNote = Get-ChildItem -LiteralPath (Join-Path $ProjectRoot 'docs/releases') -Filter '*.md' -File -ErrorAction SilentlyContinue |
        Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty FullName
}
if ($ReleaseNote -and (Test-Path -LiteralPath $ReleaseNote -PathType Leaf)) {
    Add-ReleaseFile $ReleaseNote '更新说明.md'
}
Add-ReleaseFile (Join-Path $ProjectRoot 'docs/panel-assist.md') '背包地图操作说明.md'

$Readme = @"
$BaseName · PCC 键鼠控制台（Rust $Version）

运行环境：Windows 10/11 64 位，无需安装 Python 或 Rust。
启动方式：解压后双击 PCC.exe。请保留整个文件夹，tools 和 profiles 必须与 EXE 一起移动。

1. 手机开启 USB 调试，通过 USB 数据线连接电脑，在手机上允许调试。
2. 在控制台中选择设备并连接，启动画面镜像。
3. 编辑键位、检查坐标，然后开启键鼠捕获。
4. 按 Ctrl+Alt+Q 释放键鼠。

全屏：镜像启动后，点击控制台主页的「全屏显示」；点击「退出全屏」恢复原窗口，无需重启镜像。
自定义按键：所有动作均通过捕获设置，支持点击、长按、长按选药和摇杆，可捕获全部键盘按键。
打药：短按绑定的打药键使用药品；长按显示系统鼠标，用左键选择药品，松开后恢复视角控制。
摇杆：按住绑定键后移动鼠标控制方向，松开停止移动。

tools：ADB、scrcpy 3.3.3、服务端和配套 DLL。
profiles：默认键位模板。
已有用户配置会保留。若包内包含 user-data，首次启动时会迁移初始键位和设置。
用户数据优先保存到 %LOCALAPPDATA%\pccv1，失败时依次尝试程序旁 user-data、%APPDATA%\pccv1。
可通过 USBMAPPER_DATA_DIR 指定可写的数据目录。
文件校验.json：发布文件的 SHA-256 校验值。

此版本使用 Rust 原生界面和控制逻辑，不包含 Python/Tk 运行时。
"@
Set-Content -LiteralPath (Join-Path $Output '使用说明.txt') -Value $Readme -Encoding UTF8
$Files.Add('使用说明.txt')

Invoke-DiagnoseSmoke (Join-Path $Output 'PCC.exe') $Output 'Portable release'

$Manifest = @(foreach ($Relative in $Files | Sort-Object) {
    $Path = Join-Path $Output $Relative
    [ordered]@{ file = $Relative; bytes = (Get-Item -LiteralPath $Path).Length; sha256 = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }
})
ConvertTo-Json -InputObject $Manifest -Depth 4 | Set-Content -LiteralPath (Join-Path $Output '文件校验.json') -Encoding UTF8
$Files.Add('文件校验.json')

if (-not $NoZip) {
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $ArchiveStream = [System.IO.File]::Open($Archive, [System.IO.FileMode]::Create)
    $Zip = [System.IO.Compression.ZipArchive]::new($ArchiveStream, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($Relative in $Files | Sort-Object) {
            [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($Zip, (Join-Path $Output $Relative), "$BaseName/$Relative", [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
        }
    } finally { $Zip.Dispose() }
    Write-Output "Archive: $Archive"
}

if (-not $SkipStandalone) {
    $OriginalAppVersion = [Environment]::GetEnvironmentVariable('PCCV_APP_VERSION', 'Process')
    $OriginalRustFlags = [Environment]::GetEnvironmentVariable('RUSTFLAGS', 'Process')
    Push-Location $ProjectRoot
    try {
        $env:PCCV_APP_VERSION = $Version
        $env:RUSTFLAGS = if ([string]::IsNullOrWhiteSpace($OriginalRustFlags)) { '-C target-feature=+crt-static' } else { "$OriginalRustFlags -C target-feature=+crt-static" }
        # Standalone uses its own target dir so the portable build output is never overwritten.
        $StandaloneTarget = Join-Path $BuildRoot 'rust-target-standalone'
        & $CargoPath clean -p pccv1 --release --target-dir $StandaloneTarget
        if ($LASTEXITCODE -ne 0) { throw "Standalone clean failed: $LASTEXITCODE" }
        & $CargoPath build --release --locked --features standalone --target-dir $StandaloneTarget
        if ($LASTEXITCODE -ne 0) { throw "Standalone build failed: $LASTEXITCODE" }
    } finally {
        [Environment]::SetEnvironmentVariable('PCCV_APP_VERSION', $OriginalAppVersion, 'Process')
        [Environment]::SetEnvironmentVariable('RUSTFLAGS', $OriginalRustFlags, 'Process')
        Pop-Location
    }
    $BuiltStandalone = Join-Path $StandaloneTarget 'release/PCC.exe'
    if (-not (Test-Path -LiteralPath $BuiltStandalone -PathType Leaf)) { throw "Missing standalone binary: $BuiltStandalone" }
    Copy-Item -LiteralPath $BuiltStandalone -Destination $StandaloneExe -Force
    $IsolatedDir = Join-Path $BuildRoot ('standalone-smoke/' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $IsolatedDir -Force | Out-Null
    $IsolatedExe = Join-Path $IsolatedDir "$BaseName.exe"
    Copy-Item -LiteralPath $StandaloneExe -Destination $IsolatedExe -Force
    Invoke-DiagnoseSmoke $IsolatedExe $IsolatedDir 'Standalone EXE'
    Write-Output "Standalone: $StandaloneExe"
}

if (-not $SkipInstaller) {
    $IsccCmd = Get-Command iscc -ErrorAction SilentlyContinue
    $IsccPath = if ($IsccCmd) {
        $IsccCmd.Source
    } elseif (Test-Path -LiteralPath "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" -PathType Leaf) {
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
    } elseif (Test-Path -LiteralPath "${env:ProgramFiles}\Inno Setup 6\ISCC.exe" -PathType Leaf) {
        "${env:ProgramFiles}\Inno Setup 6\ISCC.exe"
    } else {
        $null
    }
    $IssFile = Join-Path $ProjectRoot 'installer/pccv1.iss'
    if ($IsccPath -and (Test-Path -LiteralPath $IssFile -PathType Leaf)) {
        $HasUserData = [bool](Get-ChildItem -LiteralPath (Join-Path $Output 'user-data') -Recurse -File -ErrorAction SilentlyContinue | Select-Object -First 1)
        $IncludeUserData = if ($HasUserData) { '1' } else { '0' }
        & $IsccPath "/DAppVersion=$Version" "/DSourceDir=$Output" "/DOutputDir=$DistRoot" "/DOutputBaseFilename=$SetupBaseName" "/DIncludeUserData=$IncludeUserData" $IssFile
        if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed: $LASTEXITCODE" }
        Write-Output "Installer: $SetupExe"
    } elseif ($RequireInstaller) {
        throw 'Inno Setup (ISCC.exe) not found; cannot build Setup.exe installer.'
    } else {
        Write-Output 'Installer: skipped (Inno Setup not installed locally)'
    }
}

$Utf8NoBom = [System.Text.UTF8Encoding]::new($false)
$DistArtifacts = [ordered]@{}
if (-not $SkipStandalone -and (Test-Path -LiteralPath $StandaloneExe -PathType Leaf)) {
    $DistArtifacts['binary'] = $StandaloneExe
}
if (-not $NoZip -and (Test-Path -LiteralPath $Archive -PathType Leaf)) {
    $DistArtifacts['archive'] = $Archive
}
if (-not $SkipInstaller -and (Test-Path -LiteralPath $SetupExe -PathType Leaf)) {
    $DistArtifacts['installer'] = $SetupExe
}

$SumEntries = [System.Collections.Generic.List[object]]::new()
$PlatformAssets = [ordered]@{}
foreach ($Kind in $DistArtifacts.Keys) {
    $ArtifactPath = $DistArtifacts[$Kind]
    $FileName = Split-Path -Leaf $ArtifactPath
    $Size = (Get-Item -LiteralPath $ArtifactPath).Length
    $Sha256 = (Get-FileHash -LiteralPath $ArtifactPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $PlatformAssets[$Kind] = [ordered]@{
        name   = $FileName
        url    = "https://github.com/$RepoOwner/$RepoName/releases/download/$Tag/$FileName"
        size   = $Size
        sha256 = $Sha256
    }
    $SumEntries.Add([PSCustomObject]@{ Name = $FileName; Sha256 = $Sha256 })
}

$SumLines = @($SumEntries | Sort-Object Name | ForEach-Object { "$($_.Sha256)  $($_.Name)" })
$SumText = if ($SumLines.Count -gt 0) { ($SumLines -join "`n") + "`n" } else { '' }
[System.IO.File]::WriteAllText($ChecksumsPath, $SumText, $Utf8NoBom)
Write-Output "Checksums: $ChecksumsPath"

$ResolvedPublishedAt = if ([string]::IsNullOrWhiteSpace($PublishedAt)) {
    (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
} else {
    $PublishedAt.Trim()
}
$ReleaseNotesBody = if ($VersionReleaseNote -and (Test-Path -LiteralPath $VersionReleaseNote -PathType Leaf)) {
    (Get-Content -LiteralPath $VersionReleaseNote -Raw -Encoding UTF8).Trim()
} else {
    ''
}
$LatestManifest = [ordered]@{
    slug         = $Slug
    version      = $Version
    tag          = $Tag
    name         = "PCC $Tag"
    published_at = $ResolvedPublishedAt
    notes        = $ReleaseNotesBody
    html_url     = "https://github.com/$RepoOwner/$RepoName/releases/tag/$Tag"
    platforms    = [ordered]@{
        $PlatformKey = $PlatformAssets
    }
}
$LatestJsonText = (ConvertTo-Json -InputObject $LatestManifest -Depth 6) + "`n"
[System.IO.File]::WriteAllText($LatestJsonPath, $LatestJsonText, $Utf8NoBom)
Write-Output "Manifest: $LatestJsonPath"

Write-Output "Release: $Output"
Write-Output "Verified: --diagnose (exit 0); $($Files.Count) portable files"

# Guard: refuse to ship a portable exe built from stale UI binaries.
function Assert-FreshUi([string]$ExePath, [string]$Label) {
    $bytes = [System.IO.File]::ReadAllBytes($ExePath)
    foreach ($marker in @('实时帧率', 'Touch 发送', '刷新上限')) {
        $needle = [System.Text.Encoding]::UTF8.GetBytes($marker)
        $found = $false
        for ($i = 0; $i -le ($bytes.Length - $needle.Length); $i++) {
            $match = $true
            for ($j = 0; $j -lt $needle.Length; $j++) {
                if ($bytes[$i + $j] -ne $needle[$j]) { $match = $false; break }
            }
            if ($match) { $found = $true; break }
        }
        if (-not $found) { throw "$Label 缺少新版界面标记 $marker；构建可能复用了旧产物。" }
    }
    Write-Output "UI check: $Label 含新版界面标记。"
}
Assert-FreshUi (Join-Path $Output 'PCC.exe') 'Portable release'
if (Test-Path -LiteralPath $StandaloneExe -PathType Leaf) { Assert-FreshUi $StandaloneExe 'Standalone EXE' }
