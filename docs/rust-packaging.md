# Rust Windows 发布包

在 Windows 10/11 x64 上执行 `./build_rust.ps1`。构建需要 Rust 1.100 或更新版本及 Visual Studio C++ Build Tools；依赖版本使用 `Cargo.lock` 锁定。

源码目录中的 `run.bat` 使用 `cargo run --release --locked` 构建并启动 Rust 版，支持转发命令行参数。运行离线测试使用 `cargo test --release --locked`。旧 Python 源码、测试和 PyInstaller 打包配置已移除；Rust 对照测试继续使用已保存的 JSON 基准数据，无需 Python。

脚本执行原生 Rust Release 构建，将 EXE、scrcpy 3.3.3、ADB、运行库、键位模板、当前 `user-data` 中的初始键位及设置写入 `dist/pccv1.1.1/`，运行 `--diagnose` 检查，并生成 `dist/pccv1.1.1.zip` 和文件 SHA-256 清单。不打包日志、备份、Python 或 Tk 运行时。

解压后双击 `pccv1.1.1/pccv1.exe`。请移动整个文件夹，EXE 依赖同目录的 `tools` 和 `profiles`。用户电脑不需要安装 Rust 或 Python。

`./build_rust.ps1 -SkipBuild` 复用 `.build/rust-target/release/pccv1.exe`；`-TargetDir <目录>` 可指定独立 Cargo 构建目录，避免覆盖正在运行的开发版 EXE；`-NoZip` 只生成目录版。重复打包默认保留发布目录里已经修改的键位和设置；`-RefreshProfiles` 明确用源码目录的模板和当前 `user-data/profiles` 刷新发布目录里的同名方案，设置仍保留。更新前可将原发布包留作备份。

默认模板包含 Tab 背包键和 M 地图键；发布包中的 `user-data/profiles/default.json` 使用本次打包时的用户方案。程序已有数据目录中的方案不会被发布包覆盖。
