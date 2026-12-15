# Rust Windows 发布包

在 Windows 10/11 x64 上执行 `./build_rust.ps1`。构建需要 Rust 1.100 或更新版本及 Visual Studio C++ Build Tools；依赖版本使用 `Cargo.lock` 锁定。

源码目录中的 `run.bat` 使用 `cargo run --release --locked` 构建并启动 Rust 版，支持转发命令行参数。运行离线测试使用 `cargo test --release --locked`。兼容性测试直接读取 `tests/fixtures/python_compatibility.json` 中的历史基准数据，无需 Python。

## 产物命名规范

统一采用 `<slug>-<version>-<os>-<arch>[-<variant>].<ext>`（如 `1.2.4` Windows x86_64 构建）：

- `dist/pcc-<version>-windows-x86_64.exe`：单文件可执行程序（`binary`，启用 `standalone` feature）
- `dist/pcc-<version>-windows-x86_64.zip`：绿色便携压缩包（`archive`，解压即用，内含 `PCC.exe`、`tools/`、`profiles/` 与说明文档）
- `dist/pcc-<version>-windows-x86_64-setup.exe`：系统安装器（`installer`，Inno Setup 安装包，需本机安装 Inno Setup 6）
- `dist/latest.json`：无版本号自动更新清单，供应用内更新器优先读取
- `dist/SHA256SUMS.txt`：标准 `sha256sum` 格式校验文件

脚本执行原生 Rust Release 构建，将 `PCC.exe`、scrcpy 3.3.3、ADB、运行库、键位模板、当前 `user-data` 中的初始键位及设置写入 `dist/pcc-<version>-windows-x86_64/`，运行 `--diagnose` 检查，并生成上述压缩包、单文件版、安装器、`latest.json` 与 `SHA256SUMS.txt`。不打包日志、备份、Python 或 Tk 运行时。

`tools/scrcpy-win64-v3.3.3/` 提供唯一一套随项目分发的 ADB、scrcpy 和 DLL。发布包还包含背包/地图操作说明、灵敏度校准说明和当前版本更新说明。

解压便携包后双击 `pcc-<version>-windows-x86_64/PCC.exe`。请移动整个文件夹，EXE 依赖同目录的 `tools` 和 `profiles`。用户电脑不需要安装 Rust 或 Python。

`./build_rust.ps1 -SkipBuild` 复用 `.build/rust-target/release/PCC.exe`；`-TargetDir <目录>` 可指定独立 Cargo 构建目录，避免覆盖正在运行的开发版 EXE；`-NoZip` 只生成目录版；`-SkipStandalone` / `-SkipInstaller` 可跳过对应形态构建。重复打包默认保留发布目录里已经修改的键位和设置；`-RefreshProfiles` 明确用源码目录的模板和当前 `user-data/profiles` 刷新发布目录里的同名方案，设置仍保留。更新前可将原发布包留作备份。

默认模板包含 Tab 背包键和 M 地图键。`user-data/` 是本地数据，不提交到 Git；存在本地方案时会作为发布包初始方案打包，没有时使用 `profiles/` 模板。程序已有数据目录中的方案不会被发布包覆盖。
