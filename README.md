# PCC · PC Controller

Windows 10/11 x64 上的 Rust 键鼠映射工具，通过 USB、ADB 和 scrcpy 控制 Android 设备，支持 LOL 风格 MOBA 操作（左键平A、右键移动、QWE 指向施法）、FPS 锁视角、画面键位悬浮显示、息屏投屏、电脑音频转发及应用内免限流更新。

## 使用

便携压缩包解压后运行 `PCC.exe`，保留同目录的 `tools/` 和 `profiles/`；单文件版（`pcc-<version>-windows-x86_64.exe`）可直接运行。

1. 手机开启 USB 调试，连接 USB 数据线，并允许电脑调试。
2. 选择设备、连接并启动镜像，按游戏布局编辑键位。
3. 开始捕获后将镜像窗口置于前台。默认单按 Alt 或 F5 切换手指模式，Tab 打开背包，M 打开地图，Esc 关闭已识别的界面。
4. 按 F12 或 Ctrl+Alt+Q 停止捕获并释放键鼠。

在「按键编辑器 → 按键 → 手指模式切换键」里可为每套方案选择主键和备用键。把主键改为 F5 会自动清除重复的 F5 备用键。然后点「＋ 按键」，选 ALT（左右通用）或分别添加 LALT、RALT，设置动作和位置后点「保存到配置」。

用户方案和设置保存在本地数据目录；发布版优先使用 `%LOCALAPPDATA%\pccv1`，源码运行使用项目内 `user-data/`。可通过 `USBMAPPER_DATA_DIR` 指定目录。默认模板只作为初始方案，游戏布局不同时需要重新标定。

## 开发与构建

需要 Rust 1.100 或更新版本及 Visual Studio C++ Build Tools。运行工具已放在 `tools/scrcpy-win64-v3.3.3/`。

```powershell
# 构建并启动，也可双击 run.bat
cargo run --release --locked

# 离线逻辑、图像识别和历史行为兼容测试
cargo test --release --locked

# 构建 Windows 发布目录、ZIP 和文件校验清单
./build_rust.ps1
```

仅诊断设备与工具：`./run.bat --diagnose`。发布产物按 `<slug>-<version>-<os>-<arch>[-<variant>].<ext>` 规范输出到 `dist/`（含单文件版 `pcc-<version>-windows-x86_64.exe`、便携包 `pcc-<version>-windows-x86_64.zip`、安装器 `pcc-<version>-windows-x86_64-setup.exe`、`latest.json` 和 `SHA256SUMS.txt`），构建缓存保存在 `.build/rust-target/`。

## 项目结构

| 路径 | 内容 |
| --- | --- |
| `src/` | 当前 Rust 应用、控制协议、输入映射和界面 |
| `assets/` | 背包/地图识别所需的图像模板 |
| `profiles/` | 游戏与桌面模式的默认键位模板 |
| `tests/` | Rust 测试及固定测试数据 |
| `tools/` | ADB、scrcpy、服务端和配套运行库 |
| `docs/` | 使用、打包和当前版本说明 |

个人配置、日志、备份和构建产物由 `.gitignore` 排除。旧实现与审查资料可通过 Git 历史查看。

## 文档

- [背包与地图的鼠标模式](docs/panel-assist.md)
- [端游灵敏度对齐](docs/sensitivity.md)
- [Windows 构建与打包](docs/rust-packaging.md)
- [v1.1.1 更新说明](docs/releases/pccv1.1.1.md)
