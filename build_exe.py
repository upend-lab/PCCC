"""Build the portable Windows release: python build_exe.py.

Build requirements: PyInstaller 6.17.0 and requirements.txt. The executable
contains Python/Tk/Pillow. External tools and editable profiles stay beside it.
"""
from __future__ import annotations

import hashlib
import importlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import zipfile

ROOT = Path(__file__).resolve().parent
OUTPUT = ROOT / "pccv1"
WORK = ROOT / ".build" / "pyinstaller"
DIST = ROOT / ".build" / "dist"
RUNTIME = ROOT / "tools" / "scrcpy-win64-v3.3.3"
RUNTIME_FILES = (
    "adb.exe", "AdbWinApi.dll", "AdbWinUsbApi.dll", "scrcpy.exe", "scrcpy-server",
    "avcodec-61.dll", "avformat-61.dll", "avutil-59.dll", "swresample-5.dll",
    "SDL2.dll", "libusb-1.0.dll", "icon.png",
)

README = """pccv1 · USB Mapper 键鼠控制台

运行环境：Windows 10/11 64 位，无需另装 Python。
启动方式：双击 pccv1.exe。请保留整个 pccv1 文件夹，勿只复制 EXE。
本版本为目录版 EXE，不需要启动时创建临时解压目录。

1. 手机开启 USB 调试，使用 USB 数据线连接电脑并在手机上确认调试提示。
2. 在控制台中选择设备并连接，再启动画面镜像。
3. 根据手机画面编辑键位、检查坐标，然后开启键鼠捕获。
4. 按 F12 或 Ctrl+Alt+Q 释放键鼠。

目录说明：
- tools：随附的 scrcpy 3.3.3、ADB 及运行库。
- profiles：默认键位模板。
- user-data：随包携带的初始配置；首次启动会复制到用户目录。
- %LOCALAPPDATA%\\pccv1：优先保存键位、画质设置和运行日志。
- 上述目录写入失败时，自动使用 EXE 旁的 user-data；再尝试 %APPDATA%\\pccv1。
- 实际使用的位置会显示在控制台日志中的“数据目录”一行。
- 可用 USBMAPPER_DATA_DIR 环境变量指定数据目录；指定目录须可写。

请将文件夹解压到任意可访问目录后启动。移动时请连同整个 pccv1 文件夹一起移动。
首次启动会自动迁移随包配置；已有用户配置不会被覆盖。
"""


def copy_configuration(source: Path, destination: Path) -> None:
    """Do not overwrite configuration edited in an existing release folder."""
    destination.parent.mkdir(parents=True, exist_ok=True)
    if not destination.exists():
        shutil.copy2(source, destination)


def release_files() -> list[Path]:
    """Only ship release assets, not unrelated/nested extracted releases."""
    files = []
    for name in (
        "pccv1.exe", "_internal", "tools", "profiles", "user-data",
        "使用说明.txt", "文件校验.json", "端游灵敏度对齐说明.md",
    ):
        path = OUTPUT / name
        if path.is_dir():
            files.extend(child for child in path.rglob("*") if child.is_file())
        elif path.is_file():
            files.append(path)
    return sorted(files)


def main() -> None:
    if sys.platform != "win32":
        raise SystemExit("Run this builder on Windows.")
    for module in ("PyInstaller", "_tkinter", "PIL.Image", "PIL.ImageTk"):
        importlib.import_module(module)
    for name in RUNTIME_FILES:
        path = RUNTIME / name
        if not path.is_file():
            raise SystemExit(f"Missing runtime file: {path}")
    for path in (ROOT / "profiles").glob("*.json"):
        json.loads(path.read_text(encoding="utf-8"))
    OUTPUT.mkdir(exist_ok=True)
    if DIST.exists():
        shutil.rmtree(DIST)
    subprocess.run([
        sys.executable, "-m", "PyInstaller", "--noconfirm", "--clean",
        "--distpath", str(DIST), "--workpath", str(WORK),
        str(ROOT / "pccv1.spec"),
    ], cwd=ROOT, check=True)
    built = DIST / "pccv1"
    if not built.is_dir() or not (built / "pccv1.exe").is_file():
        raise SystemExit(f"PyInstaller did not produce an onedir release: {built}")
    for generated in (OUTPUT / "pccv1.exe", OUTPUT / "_internal"):
        if generated.is_dir():
            shutil.rmtree(generated)
        elif generated.exists():
            generated.unlink()
    for source in built.iterdir():
        target = OUTPUT / source.name
        if source.is_dir():
            shutil.copytree(source, target, dirs_exist_ok=True)
        else:
            shutil.copy2(source, target)
    runtime_output = OUTPUT / "tools" / RUNTIME.name
    runtime_output.mkdir(parents=True, exist_ok=True)
    for name in RUNTIME_FILES:
        shutil.copy2(RUNTIME / name, runtime_output / name)
    for path in (ROOT / "profiles").glob("*.json"):
        copy_configuration(path, OUTPUT / "profiles" / path.name)
    user_profiles = ROOT / "user-data" / "profiles"
    if user_profiles.is_dir():
        for path in user_profiles.glob("*.json"):
            if ".before-" not in path.name:
                copy_configuration(path, OUTPUT / "user-data" / "profiles" / path.name)
    settings = ROOT / "user-data" / "settings.json"
    if settings.is_file():
        copy_configuration(settings, OUTPUT / "user-data" / "settings.json")
    (OUTPUT / "使用说明.txt").write_text(README, encoding="utf-8-sig")
    guide = ROOT / "端游灵敏度对齐说明.md"
    if guide.is_file():
        shutil.copy2(guide, OUTPUT / guide.name)
    manifest = []
    for path in release_files():
        if path.is_file() and path.name != "文件校验.json":
            manifest.append({
                "file": path.relative_to(OUTPUT).as_posix(),
                "bytes": path.stat().st_size,
                "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
            })
    (OUTPUT / "文件校验.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8",
    )
    archive = ROOT / "pccv1.zip"
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as bundle:
        for path in release_files():
            if path.is_file():
                bundle.write(path, path.relative_to(ROOT))
    print(f"Release: {OUTPUT}")
    print(f"Archive: {archive} ({archive.stat().st_size / 1024**2:.1f} MiB)")


if __name__ == "__main__":
    main()
