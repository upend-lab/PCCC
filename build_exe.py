"""Build the portable Windows release: python build_exe.py.

Build requirements: PyInstaller >= 6.17 and Pillow (see requirements.txt).
The executable bundles Python/Tk/Pillow (pruned for size); external tools and
editable profiles stay beside it.

Examples:
    python build_exe.py           # Clean full release + pccv1.zip + smoke test
    python build_exe.py --fast    # Incremental build, skip zip (fast iteration)
    python build_exe.py --no-zip  # Clean release folder without creating zip
"""
from __future__ import annotations

import argparse
import hashlib
import importlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile

ROOT = Path(__file__).resolve().parent
OUTPUT = ROOT / "pccv1"
BUILD_ROOT = ROOT / ".build"
WORK = BUILD_ROOT / "pyinstaller"
DIST = BUILD_ROOT / "dist"
ICON_FILE = BUILD_ROOT / "pccv1.ico"
VERSION_FILE = BUILD_ROOT / "version_info.txt"
APP_VERSION = (1, 0, 0, 0)
APP_VERSION_STR = ".".join(str(part) for part in APP_VERSION)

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

VERSION_INFO_TEMPLATE = """VSVersionInfo(
  ffi=FixedFileInfo(
    filevers={version_tuple},
    prodvers={version_tuple},
    mask=0x3f,
    flags=0x0,
    OS=0x40004,
    fileType=0x1,
    subtype=0x0,
    date=(0, 0)
  ),
  kids=[
    StringFileInfo([
      StringTable(
        '080404B0',
        [
          StringStruct('CompanyName', 'USB Mapper'),
          StringStruct('FileDescription', 'pccv1 · USB Mapper 键鼠控制台'),
          StringStruct('FileVersion', '{version_str}'),
          StringStruct('InternalName', 'pccv1'),
          StringStruct('OriginalFilename', 'pccv1.exe'),
          StringStruct('ProductName', 'pccv1 · USB Mapper'),
          StringStruct('ProductVersion', '{version_str}'),
        ]
      )
    ]),
    VarFileInfo([VarStruct('Translation', [2052, 1200])])
  ]
)
"""


def copy_configuration(source: Path, destination: Path) -> None:
    """Do not overwrite configuration edited in an existing release folder."""
    destination.parent.mkdir(parents=True, exist_ok=True)
    if not destination.exists():
        shutil.copy2(source, destination)


def _is_runtime_junk(path: Path) -> bool:
    rel_parts = path.relative_to(OUTPUT).parts
    if any(part == "adb-tmp" for part in rel_parts):
        return True
    name = path.name.lower()
    return name.endswith((".log", ".bak")) or ".before-" in name


def release_files() -> list[Path]:
    """Only ship release assets, excluding runtime logs/backups/temp dirs."""
    files = []
    for name in (
        "pccv1.exe", "_internal", "tools", "profiles", "user-data",
        "使用说明.txt", "文件校验.json", "端游灵敏度对齐说明.md",
    ):
        path = OUTPUT / name
        if path.is_dir():
            files.extend(
                child for child in path.rglob("*")
                if child.is_file() and not _is_runtime_junk(child)
            )
        elif path.is_file():
            files.append(path)
    return sorted(files)


def prepare_build_metadata() -> None:
    """Generate Windows icon (.ico) and PE version metadata in .build/."""
    BUILD_ROOT.mkdir(parents=True, exist_ok=True)
    source_icon = RUNTIME / "icon.png"
    if source_icon.is_file():
        from PIL import Image

        if not ICON_FILE.is_file() or ICON_FILE.stat().st_mtime < source_icon.stat().st_mtime:
            with Image.open(source_icon) as img:
                img.convert("RGBA").save(
                    ICON_FILE,
                    format="ICO",
                    sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
                )
    VERSION_FILE.write_text(
        VERSION_INFO_TEMPLATE.format(version_tuple=APP_VERSION, version_str=APP_VERSION_STR),
        encoding="utf-8",
    )


def verify_release(exe: Path) -> None:
    """Run a non-interactive smoke check against the built executable."""
    with tempfile.TemporaryDirectory(prefix="pccv1-smoke-") as temp_dir:
        env = dict(os.environ)
        env["USBMAPPER_DATA_DIR"] = temp_dir
        result = subprocess.run(
            [str(exe), "--diagnose"],
            cwd=OUTPUT,
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=30,
        )
    if result.returncode != 0:
        details = (result.stdout or "") + (result.stderr or "")
        raise SystemExit(f"Smoke test failed (exit={result.returncode}):\n{details.strip()}")


def _dir_stats(path: Path) -> tuple[int, int]:
    if path.is_file():
        return 1, path.stat().st_size
    if not path.is_dir():
        return 0, 0
    files = [child for child in path.rglob("*") if child.is_file() and not _is_runtime_junk(child)]
    return len(files), sum(child.stat().st_size for child in files)


def _fmt_mib(num_bytes: int) -> str:
    return f"{num_bytes / 1024**2:.2f} MiB"


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Build the portable Windows release for pccv1.")
    parser.add_argument("--fast", action="store_true", help="Incremental build (skip --clean and zip archive)")
    parser.add_argument("--no-zip", action="store_true", help="Skip creating pccv1.zip")
    parser.add_argument("--no-verify", action="store_true", help="Skip post-build --diagnose smoke test")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> None:
    args = parse_args(argv)
    started = time.perf_counter()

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

    prepare_build_metadata()
    OUTPUT.mkdir(exist_ok=True)
    if DIST.exists():
        shutil.rmtree(DIST)

    cmd = [
        sys.executable, "-m", "PyInstaller", "--noconfirm",
        "--distpath", str(DIST), "--workpath", str(WORK),
    ]
    if not args.fast:
        cmd.append("--clean")
    cmd.append(str(ROOT / "pccv1.spec"))
    subprocess.run(cmd, cwd=ROOT, check=True)

    built = DIST / "pccv1"
    if not built.is_dir() or not (built / "pccv1.exe").is_file():
        raise SystemExit(f"PyInstaller did not produce an onedir release: {built}")

    for generated in (OUTPUT / "pccv1.exe", OUTPUT / "_internal", OUTPUT / "tools"):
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

    if not args.no_verify:
        verify_release(OUTPUT / "pccv1.exe")

    archive = ROOT / "pccv1.zip"
    create_zip = not args.fast and not args.no_zip
    if create_zip:
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as bundle:
            for path in release_files():
                if path.is_file():
                    bundle.write(path, path.relative_to(ROOT))

    elapsed = time.perf_counter() - started
    exe_n, exe_b = _dir_stats(OUTPUT / "pccv1.exe")
    int_n, int_b = _dir_stats(OUTPUT / "_internal")
    tls_n, tls_b = _dir_stats(OUTPUT / "tools")
    tot_files = release_files()
    tot_b = sum(p.stat().st_size for p in tot_files)

    print(f"Release  : {OUTPUT} ({len(tot_files)} files, {_fmt_mib(tot_b)})")
    print(f"  exe    : {_fmt_mib(exe_b)} ({exe_n} file)")
    print(f"  runtime: {_fmt_mib(int_b)} ({int_n} files in _internal)")
    print(f"  tools  : {_fmt_mib(tls_b)} ({tls_n} files)")
    if create_zip:
        print(f"Archive  : {archive} ({_fmt_mib(archive.stat().st_size)})")
    print(f"Verified : {'skipped' if args.no_verify else 'OK (--diagnose)'} | Elapsed: {elapsed:.1f}s")


if __name__ == "__main__":
    main()
