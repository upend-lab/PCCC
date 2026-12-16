# PCC · PC Controller

Windows 10/11 x64 上的 Rust 键鼠映射工具，通过 USB、ADB 和 scrcpy 控制 Android 设备，支持 LOL 风格 MOBA 操作（左键平A、右键移动、QWE 指向施法）、FPS 锁视角、画面键位悬浮显示、息屏投屏、电脑音频转发及应用内免限流更新。

## 使用

便携压缩包解压后运行 `PCC.exe`，保留同目录的 `tools/` 和 `profiles/`；单文件版（`pcc-<version>-windows-x86_64.exe`）可直接运行。

1. 手机开启 USB 调试，连接 USB 数据线，并允许电脑调试。
2. 选择设备、连接并启动镜像，按游戏布局编辑键位。
3. 镜像启动后，点击控制台主页的「全屏显示」，镜像立即以无边框覆盖当前显示器；点击「退出全屏」恢复原窗口位置和边框。开始捕获后将镜像窗口置于前台。
4. 打开「按键编辑器 → ＋ 按键 → 捕获按键」，按下键盘、鼠标按钮或滚动滚轮，选择点击、长按、长按轮盘、摇杆四种类型之一。已有按键可点「重新捕获按键」。
5. F12、Esc、Insert、Delete、Ctrl、Alt、Windows 键等均可自由映射，不再占用特殊快捷键。Ctrl+Alt+Q 仅作为独立急停；主界面按钮或托盘菜单可暂停捕获。

滚轮只支持点击；摇杆按键需选择上、左、下、右方向。旧版手指热键及背包/地图快捷键在载入时自动清除，其他坐标和绑定保留。

用户方案和设置保存在本地数据目录；发布版优先使用 `%LOCALAPPDATA%\pccv1`，源码运行使用项目内 `user-data/`。可通过 `USBMAPPER_DATA_DIR` 指定目录。默认模板只作为初始方案，游戏布局不同时需要重新标定。

### 打药轮盘

1. 打开「按键编辑器」，选择已有按键并把「按键功能」设为「打药轮盘」。也可以用「＋ 按键」捕获一个按钮，选择「打药轮盘」，再拖到游戏里的用药按钮上。支持键盘键和鼠标按钮，滚轮无法长按。
2. 点击「应用按键属性」，再点「保存到配置」。短按使用当前药品。长按至选择界面出现后，移动鼠标，将药品按钮上按住的同一个触点拖到目标药品；松开打药键完成选择并恢复视角。无需新增第二个触点，也不必移动键盘映射位置。若轮盘较大或较小，可在按键属性里调「轮盘半径」和「鼠标满程」。
3. 按下时会立即触屏，游戏决定何时弹出选择界面。「轮盘弹出延迟」默认 300 毫秒，可按游戏响应调整。选药期间鼠标位移控制原触点，不触发原来的攻击绑定。

失焦、停止捕获或切换方案会释放选药触点并退出轮盘状态，避免卡在持续触屏状态。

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

- [旧界面快捷键迁移](docs/panel-assist.md)
- [端游灵敏度对齐](docs/sensitivity.md)
- [Windows 构建与打包](docs/rust-packaging.md)
- [v1.1.1 更新说明](docs/releases/pccv1.1.1.md)
