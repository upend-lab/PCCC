# Rust Windows 发布包

在 Windows 10/11 x64 上执行 `./build_rust.ps1`。构建需要 Rust 1.100 或更新版本及 Visual Studio C++ Build Tools；依赖版本使用 `Cargo.lock` 锁定。

脚本执行原生 Rust Release 构建，将 EXE、scrcpy 3.3.3、ADB、运行库、键位模板、当前 `user-data` 中的初始键位及设置写入 `dist/pccv1-rust/`，运行 `--diagnose` 检查，并生成 `dist/pccv1-rust.zip` 和文件 SHA-256 清单。不打包日志、备份、Python 或 Tk 运行时。

解压后双击 `pccv1-rust/pccv1.exe`。请移动整个文件夹，EXE 依赖同目录的 `tools` 和 `profiles`。用户电脑不需要安装 Rust 或 Python。

`./build_rust.ps1 -SkipBuild` 复用 `.build/rust-target/release/pccv1.exe`；`-NoZip` 只生成目录版。重复打包保留发布目录里已经修改的键位和设置；要重新取用源码目录中的初始配置，可先将现有发布目录移到备份位置。
