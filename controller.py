from __future__ import annotations

import argparse
import ctypes
from ctypes import wintypes
import os
import secrets
import logging
from logging.handlers import RotatingFileHandler
from pathlib import Path
import queue
import re
import select
import shutil
import socket
import subprocess
import sys
import threading
import time
import tkinter as tk
from tkinter import filedialog, messagebox, ttk
from typing import Any, Callable

from mapping import MappingEngine, load_profile, compile_profile, profile_to_dict
from transport import ScrcpyControlError, ScrcpyControlTransport
from event_scheduler import EventScheduler
from coordinate_mapper import CoordinateMapper
from data_paths import prepare_data_dir
from profile_sessions import ProfileSessions
from settings_store import SettingsStore
from touch_motion import TouchMotion, MOTION_PRESETS
from mirror_metrics import MirrorMetrics
from native_mouse import NativeMouse, WM_CAPTURE_UPDATE
from video_settings import VideoSettings
import sensitivity_dialog
from ui_theme import C, FONT, setup_theme, style_window


# 0 = let the OS pick a free local port for the control tunnel. scrcpy's own
# client claims 27183..27200, so a fixed port here breaks the mirror start.
PORT = 0
# A frozen executable keeps portable tools beside itself, while user data lives
# in a normal per-user writable location instead of the release directory.
APP_DIR = Path(sys.executable if getattr(sys, "frozen", False) else __file__).resolve().parent
DEFAULT_PROFILE = APP_DIR / "profiles" / "default.json"

def _default_data_dir() -> Path:
    configured = os.environ.get("USBMAPPER_DATA_DIR")
    if configured:
        return Path(configured)
    if getattr(sys, "frozen", False):
        local_app_data = os.environ.get("LOCALAPPDATA")
        if local_app_data:
            return Path(local_app_data) / "pccv1"
        return Path.home() / "AppData" / "Local" / "pccv1"
    return APP_DIR / "user-data"


DATA_DIR = _default_data_dir()
VIDEO_PRESETS = {
    "原生清晰 · 60帧": (0, 60, 32),
    "极速响应 · 降分辨率": (1280, 60, 12),
    "流畅优先": (1280, 60, 8),
    "清晰均衡": (1920, 60, 16),
    "高刷优先": (1920, 120, 20),
    "原生画质": (0, 120, 32),
}
VIDEO_SIZES = ("原生", "720", "1024", "1280", "1600", "1920", "2560", "3840")
VIDEO_FPS = ("30", "60", "90", "120", "144", "165", "240", "不限")
VIDEO_BITRATES = ("4", "8", "12", "16", "20", "24", "32", "50")
# adb writes its server log to %TEMP%\adb.log. If that file exists from another
# security context (sandbox, admin shell), the daemon cannot start at all with
# "cannot open ...adb.log: Permission denied". Point TMP/TEMP at a private
# directory so the daemon always has a writable log location.
ADB_TMP = DATA_DIR / "adb-tmp"
_DATA_DIR_READY = False


def _prepare_data_dir() -> None:
    global DATA_DIR, ADB_TMP, _DATA_DIR_READY
    if not _DATA_DIR_READY:
        DATA_DIR = prepare_data_dir(APP_DIR, frozen=bool(getattr(sys, "frozen", False)))
        ADB_TMP = DATA_DIR / "adb-tmp"
        _DATA_DIR_READY = True


def adb_env() -> dict[str, str]:
    env = dict(os.environ)
    try:
        _prepare_data_dir()
        ADB_TMP.mkdir(parents=True, exist_ok=True)
    except OSError:
        return env
    for name in ("TMP", "TEMP", "TMPDIR"):
        env[name] = str(ADB_TMP)
    return env

def _seed_user_data() -> None:
    bundled_data = APP_DIR / "user-data"
    try:
        if bundled_data.resolve() == DATA_DIR.resolve():
            return
    except OSError:
        return
    for relative in (Path("settings.json"),):
        source = bundled_data / relative
        target = DATA_DIR / relative
        if source.is_file() and not target.exists():
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, target)
    source_profiles = bundled_data / "profiles"
    if source_profiles.is_dir():
        for source in source_profiles.glob("*.json"):
            if ".before-" in source.name:
                continue
            target = DATA_DIR / "profiles" / source.name
            if not target.exists():
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(source, target)


# Low-level Windows hook constants.
WH_KEYBOARD_LL = 13
WH_MOUSE_LL = 14
WM_KEYDOWN = 0x0100
WM_KEYUP = 0x0101
WM_SYSKEYDOWN = 0x0104
WM_SYSKEYUP = 0x0105
WM_MOUSEMOVE = 0x0200
WM_LBUTTONDOWN = 0x0201
WM_LBUTTONUP = 0x0202
WM_RBUTTONDOWN = 0x0204
WM_RBUTTONUP = 0x0205
WM_MBUTTONDOWN = 0x0207
WM_MBUTTONUP = 0x0208
WM_MOUSEWHEEL = 0x020A
WHEEL_DELTA = 120
WM_XBUTTONDOWN = 0x020B
WM_XBUTTONUP = 0x020C
WM_QUIT = 0x0012
VK_CONTROL = 0x11
VK_MENU = 0x12
PANIC_VK = 0x51  # Q: Ctrl+Alt+Q always releases the input hooks
PANIC_VK_ALT = 0x7B  # F12: single-key escape hatch
ALT_KEYS = {0x12, 0xA4, 0xA5}
# Always pass system escape keys through. Tab and Shift can be mapped;
# Ctrl/focus loss suspend capture; Alt chords are forwarded without unlocking.
PROTECTED_VK = {
    0x11, 0x12,                             # CONTROL / MENU(Alt)
    0x5B, 0x5C,                             # LWIN / RWIN
    0x1B,                                   # ESCAPE
    0xA2, 0xA3, 0xA4, 0xA5,                 # L/R CTRL, L/R ALT
    0x2C, 0x2D, 0x2E,                       # PRINTSCREEN / INSERT / DELETE
    0x7B,                                   # F12 (escape hatch)
    0x5D,                                   # APPS
}

VK_NAMES = {
    0x08: "BACKSPACE", 0x09: "TAB", 0x0D: "ENTER", 0x10: "SHIFT",
    0x11: "CTRL", 0x12: "ALT", 0x14: "CAPSLOCK", 0x1B: "ESC", 0x20: "SPACE",
    0x21: "PAGEUP", 0x22: "PAGEDOWN", 0x23: "END", 0x24: "HOME",
    0x25: "LEFT", 0x26: "UP", 0x27: "RIGHT", 0x28: "DOWN",
    0x2D: "INSERT", 0x2E: "DELETE", 0x70: "F1", 0x71: "F2",
    0x72: "F3", 0x73: "F4", 0x74: "F5", 0x75: "F6", 0x76: "F7",
    0x77: "F8", 0x78: "F9", 0x79: "F10", 0x7A: "F11", 0x7B: "F12",
    0x7C: "F13", 0x7D: "F14", 0x7E: "F15", 0x7F: "F16",
    0x80: "F17", 0x81: "F18", 0x82: "F19", 0x83: "F20",
    0x84: "F21", 0x85: "F22", 0x86: "F23", 0x87: "F24",
    0xA0: "LSHIFT", 0xA1: "RSHIFT", 0xA2: "LCTRL", 0xA3: "RCTRL",
    0xA4: "LALT", 0xA5: "RALT",
}
for _vk in range(ord("A"), ord("Z") + 1):
    VK_NAMES[_vk] = chr(_vk)
for _vk in range(0x30, 0x3A):
    VK_NAMES[_vk] = chr(_vk)

ULONG_PTR = getattr(wintypes, "ULONG_PTR", ctypes.c_void_p)


def mouse_button_name(w_param: int, mouse_data: int) -> str | None:
    """Map a WM_*BUTTON message to a profile binding name."""
    simple = {
        WM_LBUTTONDOWN: "MOUSE_LEFT", WM_LBUTTONUP: "MOUSE_LEFT",
        WM_RBUTTONDOWN: "MOUSE_RIGHT", WM_RBUTTONUP: "MOUSE_RIGHT",
        WM_MBUTTONDOWN: "MOUSE_MIDDLE", WM_MBUTTONUP: "MOUSE_MIDDLE",
    }
    if w_param in simple:
        return simple[w_param]
    if w_param in (WM_XBUTTONDOWN, WM_XBUTTONUP):
        # mouseData high word: 1 = XBUTTON1 (side button 4), 2 = XBUTTON2 (5)
        return "MOUSE_4" if ((mouse_data >> 16) & 0xFFFF) == 1 else "MOUSE_5"
    return None


def wheel_delta(mouse_data: int) -> int:
    """WM_MOUSEWHEEL stores a signed 16-bit delta in the high word."""
    value = (mouse_data >> 16) & 0xFFFF
    return value - 0x10000 if value & 0x8000 else value


def is_mouse_down(w_param: int) -> bool:
    return w_param in (
        WM_LBUTTONDOWN, WM_RBUTTONDOWN, WM_MBUTTONDOWN, WM_XBUTTONDOWN,
    )


VK_BY_NAME: dict[str, int] = {}
for _vk, _name in VK_NAMES.items():
    VK_BY_NAME.setdefault(_name, _vk)


def vk_for_name(name: str) -> int | None:
    return VK_BY_NAME.get(name.strip().upper())


class KBDLLHOOKSTRUCT(ctypes.Structure):
    _fields_ = [
        ("vkCode", wintypes.DWORD),
        ("scanCode", wintypes.DWORD),
        ("flags", wintypes.DWORD),
        ("time", wintypes.DWORD),
        ("dwExtraInfo", ULONG_PTR),
    ]


class POINT(ctypes.Structure):
    _fields_ = [("x", wintypes.LONG), ("y", wintypes.LONG)]


class MSLLHOOKSTRUCT(ctypes.Structure):
    _fields_ = [
        ("pt", POINT),
        ("mouseData", wintypes.DWORD),
        ("flags", wintypes.DWORD),
        ("time", wintypes.DWORD),
        ("dwExtraInfo", ULONG_PTR),
    ]


KeyboardProc = ctypes.WINFUNCTYPE(ctypes.c_long, ctypes.c_int, wintypes.WPARAM, wintypes.LPARAM)
MouseProc = ctypes.WINFUNCTYPE(ctypes.c_long, ctypes.c_int, wintypes.WPARAM, wintypes.LPARAM)

# One WinDLL instance with complete prototypes. Using ctypes.windll.* without
# argtypes makes ctypes pass every argument as a 32-bit int, which raises
# "OverflowError: int too long to convert" for LPARAM/HWND values on x64.
USER32 = ctypes.WinDLL("user32", use_last_error=True)
KERNEL32 = ctypes.WinDLL("kernel32", use_last_error=True)

LRESULT = ctypes.c_ssize_t
WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, ctypes.c_void_p, wintypes.LPARAM)

USER32.SetWindowsHookExW.restype = ctypes.c_void_p
USER32.SetWindowsHookExW.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint]
USER32.UnhookWindowsHookEx.restype = wintypes.BOOL
USER32.UnhookWindowsHookEx.argtypes = [ctypes.c_void_p]
USER32.CallNextHookEx.restype = LRESULT
USER32.CallNextHookEx.argtypes = [
    ctypes.c_void_p, ctypes.c_int, ctypes.c_size_t, ctypes.c_ssize_t,
]
USER32.GetAsyncKeyState.restype = ctypes.c_short
USER32.GetAsyncKeyState.argtypes = [ctypes.c_int]
USER32.GetForegroundWindow.restype = ctypes.c_void_p
USER32.GetForegroundWindow.argtypes = []
USER32.GetWindowThreadProcessId.restype = wintypes.DWORD
USER32.GetWindowThreadProcessId.argtypes = [ctypes.c_void_p, ctypes.POINTER(wintypes.DWORD)]
USER32.IsWindow.restype = wintypes.BOOL
USER32.IsWindow.argtypes = [ctypes.c_void_p]
USER32.IsWindowVisible.restype = wintypes.BOOL
USER32.IsWindowVisible.argtypes = [ctypes.c_void_p]
USER32.GetClientRect.restype = wintypes.BOOL
USER32.GetClientRect.argtypes = [ctypes.c_void_p, ctypes.POINTER(wintypes.RECT)]
USER32.ClientToScreen.restype = wintypes.BOOL
USER32.ClientToScreen.argtypes = [ctypes.c_void_p, ctypes.POINTER(wintypes.POINT)]
USER32.SetCursorPos.restype = wintypes.BOOL
USER32.SetCursorPos.argtypes = [ctypes.c_int, ctypes.c_int]
USER32.GetWindowTextLengthW.restype = ctypes.c_int
USER32.GetWindowTextLengthW.argtypes = [ctypes.c_void_p]
USER32.GetWindowTextW.restype = ctypes.c_int
USER32.GetWindowTextW.argtypes = [ctypes.c_void_p, ctypes.c_wchar_p, ctypes.c_int]
USER32.EnumWindows.restype = wintypes.BOOL
USER32.EnumWindows.argtypes = [WNDENUMPROC, ctypes.c_ssize_t]
USER32.PostThreadMessageW.restype = wintypes.BOOL
USER32.PostThreadMessageW.argtypes = [
    wintypes.DWORD, wintypes.UINT, ctypes.c_size_t, ctypes.c_ssize_t,
]
USER32.GetMessageW.restype = wintypes.BOOL
USER32.GetMessageW.argtypes = [
    ctypes.POINTER(wintypes.MSG), ctypes.c_void_p, wintypes.UINT, wintypes.UINT,
]
USER32.TranslateMessage.restype = wintypes.BOOL
USER32.TranslateMessage.argtypes = [ctypes.POINTER(wintypes.MSG)]
USER32.DispatchMessageW.restype = LRESULT
USER32.DispatchMessageW.argtypes = [ctypes.POINTER(wintypes.MSG)]

KERNEL32.GetModuleHandleW.restype = ctypes.c_void_p
KERNEL32.GetModuleHandleW.argtypes = [ctypes.c_wchar_p]
KERNEL32.GetCurrentThreadId.restype = wintypes.DWORD
KERNEL32.GetCurrentThreadId.argtypes = []


def _candidate_paths(env_name: str, extras: list[Path]) -> list[Path]:
    env_path = os.environ.get(env_name)
    return ([Path(env_path)] if env_path else []) + extras


def find_executable(name: str, env_name: str, extra: list[Path]) -> str | None:
    for candidate in _candidate_paths(env_name, extra):
        if candidate.is_file():
            return str(candidate)
    return shutil.which(name)


def discover_adb() -> str | None:
    local = os.environ.get("LOCALAPPDATA", "")
    user_profile = os.environ.get("USERPROFILE", "")
    craft_root = Path.home() / ".dsh" / "plugins-data" / "craft-anything"
    tools = APP_DIR / "tools"
    candidates = [
        tools / "adb.exe",
        tools / "platform-tools" / "adb.exe",
        Path(local) / "Android" / "Sdk" / "platform-tools" / "adb.exe",
        Path(user_profile) / "AppData" / "Local" / "Android" / "Sdk" / "platform-tools" / "adb.exe",
    ]
    if tools.is_dir():
        candidates.extend(tools.glob("**/adb.exe"))
    for candidate in craft_root.glob("*/CraftAnythingData/engines/adb/adb.exe"):
        candidates.append(candidate)
    return find_executable("adb", "ADB_PATH", candidates)


def discover_scrcpy() -> str | None:
    candidates = [APP_DIR / "tools" / "scrcpy.exe", APP_DIR / "scrcpy.exe"]
    tools = APP_DIR / "tools"
    if tools.is_dir():
        candidates.extend(tools.glob("**/scrcpy.exe"))
    return find_executable("scrcpy", "SCRCPY_PATH", candidates)


def discover_scrcpy_server(scrcpy_path: str | None) -> Path | None:
    candidates: list[Path] = []
    if scrcpy_path:
        base = Path(scrcpy_path).parent
        candidates.extend([base / "scrcpy-server", base / "scrcpy-server.jar"])
    tools = APP_DIR / "tools"
    if tools.is_dir():
        candidates.extend(tools.glob("**/scrcpy-server"))
        candidates.extend(tools.glob("**/scrcpy-server.jar"))
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    return None


def detect_mtp_phones() -> list[str]:
    """Windows PnP names of phones currently attached as MTP only.

    A phone that shows up as a Portable Device (WPD) is physically connected
    with a working data cable, but it exposes no ADB interface — which almost
    always means USB debugging is off rather than a missing driver.
    """
    if os.name != "nt":
        return []
    script = (
        "Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | "
        "Where-Object { $_.Class -eq 'WPD' -and $_.Status -eq 'OK' } | "
        "Select-Object -ExpandProperty FriendlyName"
    )
    try:
        result = subprocess.run(
            ["powershell", "-NoProfile", "-NonInteractive", "-Command", script],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            timeout=12,
        )
    except (OSError, subprocess.SubprocessError):
        return []
    return [line.strip() for line in result.stdout.splitlines() if line.strip()]


def detect_adb_interfaces() -> list[str]:
    script = (
        "Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | "
        "Where-Object { $_.FriendlyName -match 'ADB|Android' } | "
        "Select-Object -ExpandProperty FriendlyName"
    )
    try:
        result = subprocess.run(
            ["powershell", "-NoProfile", "-NonInteractive", "-Command", script],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            timeout=12,
        )
    except (OSError, subprocess.SubprocessError):
        return []
    return [line.strip() for line in result.stdout.splitlines() if line.strip()]


class Mapper:
    def __init__(self, log: Callable[[str], None], profile: dict[str, Any]):
        self.log = log
        self.profile = profile
        self._input_lock = threading.RLock()
        self._session_lock = threading.RLock()
        self._shutdown = threading.Event()
        self._cancel_io = threading.Event()
        self._physical_keys: set[int] = set()
        self._captured_keys: set[int] = set()
        self._swallowed_keys: set[int] = set()
        self._captured_mouse: set[str] = set()
        # Desktop UP ownership survives touch release on focus/mode changes.
        self._swallowed_mouse: set[str] = set()
        self._input_initializing = False
        self._key_events_during_init: set[int] = set()
        self._wheel_remainder = 0
        self._modifiers: set[int] = set()
        self._alt_toggle_pending = False
        self._suspended = True
        self._geometry_pending = False
        self.mode = "IDLE"
        self.preferred_serial: str | None = None
        self.devices: list[str] = []
        self.adb = discover_adb()
        self.scrcpy = discover_scrcpy()
        self.scrcpy_server = discover_scrcpy_server(self.scrcpy)
        self.serial: str | None = None
        self.transport: ScrcpyControlTransport | None = None
        self._pending_touch_batch: list | None = None
        self.mapping = MappingEngine(profile, self._emit_touch)
        self.profile = self.mapping.profile
        profile = self.profile
        self.stop_event = threading.Event()
        self.hook_thread: threading.Thread | None = None
        self.hook_thread_id: int | None = None
        self.keyboard_hook = None
        self.mouse_hook = None
        self.keyboard_proc = None
        self.mouse_proc = None
        self.last_mouse: tuple[int, int] | None = None
        self._native_mouse: NativeMouse | None = None
        self._raw_mouse_ready = False
        self._mouse_capture_requested = False
        self._mouse_capture_update_at = 0.0
        self._mouse_capture_error_reported = False
        self.capture_input = True
        self.mirror_process: subprocess.Popen[Any] | None = None
        self._transport_error_reported = False
        self.scheduler = EventScheduler(on_failure=self._sender_failed)
        self.pick_mode = False
        self.finger_mode = False
        self._finger_down = False
        self._finger_pos = (0.5, 0.5)
        self._finger_hotkey = vk_for_name(
            profile.get("hotkeys", {}).get("finger_toggle", "F5")
        ) or 0x74  # F5
        self.hooks_failed = False
        self._key_log_at: dict[str, float] = {}
        self.pointer_click = bool(profile.get("mouse", {}).get("pointer_click", False))
        self.look_lock = bool(profile.get("mouse", {}).get("look_lock", True))
        self._pointer_down_hit = False
        self._mirror_hwnd: int | None = None
        self._mirror_title = ""
        self._panic_thread: threading.Thread | None = None
        self._mod_ctrl = False
        self._mod_alt = False
        self._mod_shift = False
        self._link_lost = False
        self.mirror_started = False
        self.video_settings = VideoSettings()
        self.mirror_video_settings: VideoSettings | None = None
        self.mirror_metrics = MirrorMetrics()
        self.usb_link_label = ""
        self.trace_keys = False
        self._last_key_at = 0.0
        self._no_key_warned = False
        self._monitor_stop = threading.Event()
        self._monitor: threading.Thread | None = None
        self.ticker_thread = threading.Thread(target=self._ticker_loop, name="usbmapper-tick", daemon=True)
        self.ticker_thread.start()

    def _ticker_loop(self) -> None:
        """Drive held-button micro movement (jitter) at ~60 Hz."""
        ticks = 0
        while not self._shutdown.wait(1.0 / 60.0):
            try:
                with self._input_lock:
                    if self.hook_thread and self.hook_thread.is_alive() and self._sync_input_gate():
                        self._mapping_call(self.mapping.tick)
                    elif self.mapping.tap_state:
                        # Test/pointer taps also need their UP without hooks.
                        self._mapping_call(self.mapping.tick)
            except Exception as exc:
                self.panic_release(f"输入状态更新失败：{exc}")
            ticks += 1
            if ticks % 60:
                continue
            # Once a second: warn if capture is on but no key ever arrives.
            if self.hook_thread and self.hook_thread.is_alive() and not self._no_key_warned:
                if time.monotonic() - self._last_key_at > 8:
                    self._no_key_warned = True
                    self.log("捕获已开启，但 8 秒内没收到任何按键/鼠标事件")
                    self.log("  请按一下 W 或鼠标左键；若这里仍无「捕获 …」日志，运行：")
                    self.log("  python controller.py --keys")

    def run_adb(self, args: list[str], *, serial: bool = True, timeout: float = 15) -> subprocess.CompletedProcess[str] | None:
        if not self.adb:
            self.log("找不到 adb：请设置 ADB_PATH，或把 adb.exe 放入 pc-controller/tools/")
            return None
        command = [self.adb]
        if serial and self.serial:
            command.extend(["-s", self.serial])
        command.extend(args)
        try:
            process = subprocess.Popen(
                command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                text=True, encoding="utf-8", errors="replace", env=adb_env(),
            )
            deadline = time.monotonic() + timeout
            while True:
                if self._cancel_io.is_set() or self._shutdown.is_set():
                    process.kill()
                    process.communicate()
                    return None
                try:
                    stdout, stderr = process.communicate(timeout=min(0.1, max(0.001, deadline - time.monotonic())))
                    return subprocess.CompletedProcess(command, process.returncode, stdout, stderr)
                except subprocess.TimeoutExpired:
                    if time.monotonic() >= deadline:
                        process.kill()
                        process.communicate()
                        raise
        except subprocess.TimeoutExpired:
            self.log(f"adb 超时（{timeout:.0f}s）：{' '.join(args)}；可能有别的 adb 占着 5037 端口")
            return None
        except (OSError, subprocess.SubprocessError) as exc:
            self.log(f"adb 执行失败：{exc}")
            return None

    @staticmethod
    def adb_detail(result: subprocess.CompletedProcess[str]) -> str:
        parts = [part.strip() for part in (result.stdout, result.stderr) if part and part.strip()]
        return " / ".join(parts) if parts else f"无输出（exit={result.returncode}）"

    def list_devices(self) -> list[str]:
        result = self.run_adb(["devices"], serial=False)
        if not result or result.returncode:
            return []
        self.devices = sorted(line.split()[0] for line in result.stdout.splitlines()[1:]
                              if len(line.split()) >= 2 and line.split()[1] == "device")
        return list(self.devices)

    def _restart_adb_server(self) -> subprocess.CompletedProcess[str] | None:
        self.run_adb(["kill-server"], serial=False)
        time.sleep(0.4)
        started = self.run_adb(["start-server"], serial=False, timeout=20)
        if started is None:
            return None
        if started.returncode != 0:
            self.log(f"adb start-server 失败（exit={started.returncode}）：{self.adb_detail(started)}")
        return self.run_adb(["devices"], serial=False)

    def connect(self) -> bool:
        with self._session_lock:
            if self._cancel_io.is_set() or self._shutdown.is_set():
                return False
            return self._connect_session()

    def _connect_session(self) -> bool:
        if self.transport and self._transport_alive() and not self._link_lost:
            return True
        if self.transport or self.mirror_process:
            self.disconnect()
        if self._cancel_io.is_set() or self._shutdown.is_set():
            return False
        result = self.run_adb(["devices"], serial=False)
        if result is None:
            self.log("adb 无法执行：请确认 tools/platform-tools/adb.exe 存在，或设置 ADB_PATH")
            return False
        if result.returncode != 0:
            self.log(f"adb devices 失败（exit={result.returncode}）：{self.adb_detail(result)}")
            self.log("尝试重启 adb server 后重试…")
            result = self._restart_adb_server()
            if result is None or result.returncode != 0:
                self.log("重启 adb server 后仍然失败；请在 PowerShell 里手动执行：")
                self.log(f'  "{self.adb}" kill-server')
                self.log(f'  "{self.adb}" devices')
                return False
            self.log("adb server 已重启")

        devices: list[str] = []
        unauthorized: list[str] = []
        other: list[str] = []
        for line in result.stdout.splitlines()[1:]:
            fields = line.strip().split()
            if len(fields) < 2:
                continue
            serial, state = fields[0], fields[1]
            if state == "device":
                devices.append(serial)
            elif state == "unauthorized":
                unauthorized.append(serial)
            else:
                other.append(f"{serial}({state})")

        if unauthorized:
            self.log(f"手机未授权调试：{', '.join(unauthorized)}")
            self.log("请在手机屏幕上点「允许 USB 调试」（可勾选「一律允许」），然后重新点连接")
        if other:
            self.log(f"设备状态异常：{', '.join(other)}；可尝试重新插拔数据线")
        if not devices:
            if not unauthorized and not other:
                phones = detect_mtp_phones()
                interfaces = detect_adb_interfaces()
                if phones and not interfaces:
                    self.log(f"检测到手机已用数据线连上（MTP 模式）：{', '.join(phones)}")
                    self.log("但系统里没有 ADB 接口 —— 这不是驱动问题，是 USB 调试没开：")
                    self.log("  1) 设置 → 我的设备 → 全部参数 → 连点「MIUI 版本」7 次进开发者模式")
                    self.log("  2) 设置 → 更多设置 → 开发者选项 → 打开「USB 调试」")
                    self.log("  3) 下拉通知栏，把「USB 用途」改成「传输文件(MTP)」")
                    self.log("  4) 手机会弹「允许 USB 调试吗」，勾「一律允许」并确定")
                    self.log("  5) 再点一次「连接 Android」")
                elif phones and interfaces:
                    self.log(f"检测到 ADB 接口（{', '.join(interfaces)}）但 adb 列表为空：")
                    self.log("  多半是授权没勾「一律允许」，或旧授权失效；可在开发者选项里")
                    self.log("  点「撤销 USB 调试授权」后重新插线授权")
                else:
                    self.log("adb 没看到任何设备，常见原因：")
                    self.log("  1) 数据线是「只充电线」，换一根能传数据的")
                    self.log("  2) 手机没开「开发者选项 → USB 调试」")
                    self.log("  3) 手机 USB 模式选成了「仅充电」，改成「文件传输/MTP」")
                    self.log("  4) 缺厂商驱动（小米/华为/OPPO 等需要装自己的 USB 驱动）")
                    self.log("  5) 另一个 adb（Android Studio / 手机助手）占着 5037 端口")
            return False
        self.devices = devices
        if self.preferred_serial and self.preferred_serial not in devices:
            self.log(f"已选设备 {self.preferred_serial} 未在线；请刷新后重新选择")
            return False
        if len(devices) > 1 and not self.preferred_serial:
            self.log("发现多台设备，请在设备列表中选择后连接：" + ", ".join(devices))
            return False
        self.serial = self.preferred_serial or devices[0]
        self.preferred_serial = self.serial
        if not self.scrcpy_server:
            self.log("找不到 scrcpy-server；请解压 scrcpy-win64-v3.3.3.zip 到 pc-controller/tools/")
            self.serial = None
            return False
        try:
            self.transport = ScrcpyControlTransport(
                self.adb, self.serial, self.scrcpy_server, PORT, self.log,
                env=adb_env(), cancel_event=self._cancel_io,
            )
            self.transport.connect()
            if self._cancel_io.is_set() or self._shutdown.is_set():
                self.transport.close()
                self.transport = None
                return False
            self.scheduler.bind_transport(self.transport)
            self._link_lost = False
            self._geometry_pending = False
            self.mode = "IDLE"
            self._start_monitor()
            self._transport_error_reported = False
            self.log(f"已连接 {self.serial}，scrcpy control 通道已建立")
            self.usb_link_label = "USB 速率待核实"
            # Windows ADB may omit usb: and return 'unknown' for get-devpath.
            # A simple online hardware serial plus an exact registry key and a
            # unique live VID/PID match identifies USB conservatively. Network
            # endpoints, mDNS names and emulators remain unclassified.
            if re.fullmatch(r"[A-Za-z0-9]+", self.serial):
                from usb_link import find_usb_link
                library = Path(self.scrcpy).parent / "libusb-1.0.dll" if self.scrcpy else APP_DIR / "missing-libusb.dll"
                link = find_usb_link(library.resolve(), self.serial)
                if link:
                    self.usb_link_label = f"实际连接：{link.speed_label}"
                    self.log(self.usb_link_label)
            self.log(f"输入发送：纯 MOVE 最高 {self.scheduler.move_rate_hz} Hz；DOWN/UP/按键即时；批次单写")
            return True
        except (OSError, ScrcpyControlError, subprocess.SubprocessError) as exc:
            self.log(f"建立 scrcpy control 失败：{exc}")
            if self.transport:
                self.transport.close()
            self.transport = None
            self.serial = None
            return False

    def _report_focus(self, label: str, delay: float = 1.0) -> None:
        """Read the phone's focused window a moment later, so the log proves
        whether an injected action actually changed anything."""
        def worker() -> None:
            time.sleep(delay)
            result = self.run_adb(["shell", "dumpsys", "window"])
            if not result or result.returncode != 0:
                return
            for line in result.stdout.splitlines():
                if "mCurrentFocus" in line:
                    self.log(f"{label} 之后的界面：{line.strip()}")
                    return
        threading.Thread(target=worker, name="usbmapper-focus", daemon=True).start()

    def send_test_tap(self, x: float = 0.5, y: float = 0.5) -> bool:
        if not self.transport or not self.transport.ready:
            self.log("还没就绪：请先连接 Android")
            return False
        if not self.send_pointer_click(x, y):
            self.log("当前几何正在更新或控制会话已失效，点击未排队")
            return False
        self.log(f"已排队一次点击（{x:.2f},{y:.2f}）")
        return True

    def send_test_key(self, keycode: int = 4, name: str = "BACK") -> bool:
        if not self.transport or not self.transport.sock or self.transport.invalid:
            self.log("还没就绪：请先连接 Android")
            return False
        accepted = self.scheduler.submit_batch([("key", keycode, True), ("key", keycode, False)])
        if accepted:
            self.log(f"已排队 {name} 键")
        return accepted

    def screenshot_png(self) -> bytes | None:
        """Grab one frame over adb (works without the mirror window)."""
        if not self.adb or not self.serial:
            self.log("请先连接 Android")
            return None
        try:
            process = subprocess.Popen(
                [self.adb, "-s", self.serial, "exec-out", "screencap", "-p"],
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=adb_env(),
            )
            deadline = time.monotonic() + 20
            while True:
                if self._cancel_io.is_set() or self._shutdown.is_set():
                    process.kill()
                    process.communicate()
                    return None
                try:
                    stdout, stderr = process.communicate(timeout=0.1)
                    result = subprocess.CompletedProcess(process.args, process.returncode, stdout, stderr)
                    break
                except subprocess.TimeoutExpired:
                    if time.monotonic() >= deadline:
                        process.kill()
                        process.communicate()
                        raise
        except (OSError, subprocess.SubprocessError) as exc:
            self.log(f"截图失败：{exc}")
            return None
        if result.returncode != 0 or not result.stdout:
            self.log("截图失败：adb screencap 无输出")
            return None
        data = result.stdout
        if not data.startswith(b"\x89PNG"):
            self.log("截图失败：返回的不是 PNG")
            return None
        return data

    @staticmethod
    def _pick_mirror_port() -> int | None:
        """Pick an OS-assigned localhost port outside Windows excluded ranges."""
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
                probe.bind(("127.0.0.1", 0))
                return int(probe.getsockname()[1])
        except OSError:
            return None

    def start_mirror(self) -> bool:
        if not self.serial:
            self.log("请先点击“连接 Android”")
            return False
        if not self.scrcpy:
            self.log("找不到 scrcpy.exe；请运行 python fetch_tools.py 下载运行包")
            return False
        if self.mirror_process and self.mirror_process.poll() is None:
            self.log("画面镜像已经运行；画质修改将在关闭投屏窗口并重新启动镜像后生效")
            return True
        self._mirror_hwnd = None
        self.mirror_metrics = MirrorMetrics()
        self._mirror_title = f"USB Mapper Preview [{self.serial}:{secrets.token_hex(4)}]"
        video = self.video_settings
        mirror_port = self._pick_mirror_port()
        command = [
            self.scrcpy, "-s", self.serial,
            "--window-title", self._mirror_title,
            # --stay-awake needs the control channel, which --no-control
            # disables; screen-on is requested by our control server
            # instead (stay_awake=true), so do not pass it here.
            "--no-audio", "--no-control",
        ]
        if mirror_port is not None:
            command.append(f"--port={mirror_port}:{min(65535, mirror_port + 15)}")
        command.extend(video.cli_args())
        mirror_env = adb_env()
        if self.adb:
            mirror_env["ADB"] = self.adb
        try:
            self.mirror_process = subprocess.Popen(
                command,
                cwd=str(Path(self.scrcpy).parent),
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                text=True, encoding="utf-8", errors="replace", bufsize=1,
                env=mirror_env,
            )
        except (OSError, subprocess.SubprocessError) as exc:
            self.log(f"启动画面镜像失败：{exc}")
            return False
        self.mirror_video_settings = video
        threading.Thread(
            target=self._read_mirror_log, args=(self.mirror_process,),
            name="usbmapper-mirror-log", daemon=True,
        ).start()
        self.mirror_started = True
        self._link_lost = False
        self._start_monitor()
        size = "原生分辨率" if video.max_size == 0 else f"长边 {video.max_size}px"
        fps = "帧率不限" if video.max_fps == 0 else f"上限 {video.max_fps} FPS"
        self.log(f"画面镜像已启动：{size} / {fps} / {video.bitrate_mbps} Mbps；键鼠由本控制器发送")
        return True

    def restart_mirror(self) -> bool:
        """Release capture, stop only our preview, then apply current settings."""
        self.stop_hooks()
        with self._session_lock:
            process, self.mirror_process = self.mirror_process, None
            self.mirror_started = False
            self._mirror_hwnd = None
        # Detach before waiting: the old log reader/monitor must not mark a
        # replacement preview as disconnected while this process is exiting.
        if process is not None and process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=2)
        if self._cancel_io.is_set() or self._shutdown.is_set():
            return False
        return self.start_mirror()

    def _read_mirror_log(self, process: subprocess.Popen[Any]) -> None:
        if not process.stdout:
            return
        for line in process.stdout:
            if process is not self.mirror_process or self._shutdown.is_set():
                return
            text = line.strip()
            self.mirror_metrics = self.mirror_metrics.update(text)
            if "Texture:" in text:
                match = re.search(r"Texture:\s*(\d+)x(\d+)", text)
                if match:
                    width, height = map(int, match.groups())
                    transport = self.transport
                    if transport:
                        # Freeze capture while releasing the old coordinate space.
                        with self._input_lock:
                            if process is not self.mirror_process or transport is not self.transport:
                                return
                            self._geometry_pending = True
                            self._suspended = True
                            self._release_inputs()
                            self.mode = "SUSPENDED"
                        if not self.scheduler.flush(1.0):
                            self._geometry_failed(process, transport, ScrcpyControlError("几何更新等待发送完成超时"))
                            continue
                        try:
                            transport.refresh_device_size(width, height)
                            if process is not self.mirror_process or transport is not self.transport:
                                return
                            with self._input_lock:
                                if process is not self.mirror_process or transport is not self.transport:
                                    return
                                transport.set_video_size(width, height)
                                self._mirror_hwnd = None
                                self._geometry_pending = False
                                self._suspended = True
                                self.last_mouse = None
                            self.log(f"视频 {width}x{height}，设备坐标 {transport.device_width}x{transport.device_height} 已同步")
                        except (OSError, ScrcpyControlError, subprocess.SubprocessError) as exc:
                            self._geometry_failed(process, transport, exc)
                    continue
            if any(marker in text for marker in (
                    "ERROR", "WARN", " fps", "Renderer:", "Using video encoder:",
                    "Video codec option set:", "Video codec", "OpenGL")):
                self.log(text)
        with self._session_lock:
            if process is self.mirror_process:
                self.mirror_started = False
                self._mirror_hwnd = None
                self._link_lost = True
                self.panic_release("画面镜像已退出")

    def _geometry_failed(self, process, transport, error: Exception) -> None:
        with self._session_lock:
            if process is not self.mirror_process or transport is not self.transport:
                return
            transport.abort()
            self._sender_failed(error)

    def set_profile(self, profile: dict[str, Any]) -> None:
        candidate = MappingEngine(profile, self._emit_touch)
        self.stop_hooks()
        with self._input_lock:
            self.mapping = candidate
            self.profile = candidate.profile
            mouse = self.profile.get("mouse", {})
            self.pointer_click = bool(mouse.get("pointer_click", False))
            self.look_lock = bool(mouse.get("look_lock", True))
            self._finger_hotkey = vk_for_name(self.profile.get("hotkeys", {}).get("finger_toggle", "F5")) or 0x74
            self.finger_mode = False
        self.log("配置已切换，鼠标模式和全部热键已刷新")

    @property
    def sent_events(self) -> int:
        return self.scheduler.sent_events

    @property
    def dropped_events(self) -> int:
        return self.scheduler.dropped_events

    def _emit_touch(self, action: str, pointer_id: int, x: float, y: float) -> bool:
        if self._pending_touch_batch is not None:
            self._pending_touch_batch.append((action, pointer_id, x, y))
            return True
        return self.scheduler.submit_touch(action, pointer_id, x, y)

    def _mapping_call(self, operation, *args) -> bool:
        with self._input_lock:
            events = []
            self._pending_touch_batch = events
            try:
                operation(*args)
            finally:
                self._pending_touch_batch = None
            if not events:
                return True
            accepted = self.scheduler.submit_batch(events)
            # A saturated MOVE may be dropped while the touch lifecycle remains
            # valid. Keep routing its physical key so its later UP is processed.
            return accepted or (not self.scheduler.failed and all(event[0] == "move" for event in events))

    def _map_key(self, name: str, down: bool) -> bool:
        return self._mapping_call(self.mapping.key, name, down)

    def _sender_failed(self, error: Exception) -> None:
        self._link_lost = True
        if not self._transport_error_reported:
            self._transport_error_reported = True
            self.log(f"控制会话失效，请重新连接：{error}")
        # A writer failure must release desktop input without joining the writer.
        self.panic_release("控制通道失效")

    def _flush_sender(self, timeout: float = 1.0) -> bool:
        return self.scheduler.flush(timeout)

    def _release_inputs(self) -> None:
        with self._input_lock:
            self._request_mouse_capture(False)
            self.scheduler.discard_moves()
            self._mapping_call(self.mapping.release_all)
            self.scheduler.release_all(discard_moves=False)
            self._finger_down = False
            self._pointer_down_hit = False
            self._captured_keys.clear()
            self._captured_mouse.clear()
            self._wheel_remainder = 0
            self.last_mouse = None

    def _sync_input_gate(self) -> bool:
        allowed = (not self.stop_event.is_set() and not self._input_initializing
                   and not self._link_lost and not self._geometry_pending
                   and not self._mod_ctrl
                   and self._mirror_is_foreground())
        if not allowed:
            self._request_mouse_capture(False)
            if not self._suspended:
                self._suspended = True
                self._release_inputs()
            self.mode = "DISCONNECTED" if self._link_lost else "SUSPENDED"
            return False
        if self._suspended:
            self._suspended = False
            self.last_mouse = None
        self.mode = "FINGER" if self.finger_mode else "CAPTURING"
        self._request_mouse_capture(
            self.capture_input and self.look_lock and not self.finger_mode
            and not self.pointer_click and self.profile["mouse"].get("look", True)
        )
        return True

    def _request_mouse_capture(self, capture: bool) -> None:
        """Only the message-loop thread changes the preview's cursor counter."""
        changed = self._mouse_capture_requested != capture
        self._mouse_capture_requested = capture
        native = self._native_mouse
        mismatch = native is not None and (native.captured != capture or
                                          (not capture and native.clip_rect is not None))
        now = time.monotonic()
        refresh = capture and now - self._mouse_capture_update_at >= .25
        if self.hook_thread_id and (changed or refresh or
                                   (mismatch and now - self._mouse_capture_update_at >= .25)):
            if USER32.PostThreadMessageW(self.hook_thread_id, WM_CAPTURE_UPDATE, 0, 0):
                self._mouse_capture_update_at = now

    def _apply_mouse_capture(self) -> None:
        native = self._native_mouse
        if native is None:
            return
        # Recheck focus/state when the posted message is handled, not when queued.
        with self._input_lock:
            if self._sync_input_gate() and self._mouse_capture_requested:
                if native.capture(self._mirror_hwnd, self._mirror_client_geometry()):
                    self._mouse_capture_error_reported = False
                elif not self._mouse_capture_error_reported:
                    self._mouse_capture_error_reported = True
                    self.log("指针捕获暂未就绪，正在重试；可按 Alt 或 F12 退出")
            else:
                native.release()

    def _handle_raw_mouse(self, dx: int, dy: int) -> None:
        with self._input_lock:
            if (self._sync_input_gate() and not self.finger_mode
                    and not self.pointer_click and self.profile["mouse"].get("look", True)):
                self._mapping_call(self.mapping.mouse, dx, dy)

    def start_hooks(self) -> bool:
        if not self.transport or not self.transport.sock:
            self.log("请先连接 Android")
            return False
        if not self.transport.ready or not self.transport.video_width or not self.transport.video_height:
            self.log("视频尺寸尚未就绪：请先启动画面镜像，等日志出现“视频尺寸已同步”")
            return False
        if not self._transport_alive():
            self.log("USB 控制通道已经断开，请重新点「连接 Android」")
            return False
        if (not self.mirror_started or not self.mirror_process
                or self.mirror_process.poll() is not None or self._geometry_pending):
            self.log("画面尚未就绪，请启动镜像并等待几何同步后再捕获")
            return False
        if self.hook_thread and self.hook_thread.is_alive():
            if self.stop_event.is_set():
                self.log("上一轮钩子仍在退出，请稍后再开始")
                return False
            return True
        self._link_lost = False
        if self._shutdown.is_set():
            return False
        self.stop_event = threading.Event()
        with self._input_lock:
            self._physical_keys.clear()
            self._modifiers.clear()
            self._alt_toggle_pending = False
            self._swallowed_mouse.clear()
            self._swallowed_keys.clear()
            self._key_events_during_init.clear()
            self._input_initializing = True
            self._suspended = True
            self._mod_ctrl = self._mod_alt = self._mod_shift = False
        self.last_mouse = None
        self._transport_error_reported = False
        self.hooks_failed = False
        self._last_key_at = time.monotonic()
        self._no_key_warned = False
        self.hook_thread = threading.Thread(target=self._hook_loop, name="usbmapper-hooks", daemon=True)
        self.hook_thread.start()
        for _ in range(50):
            if self.keyboard_hook or self.hooks_failed:
                break
            time.sleep(0.02)
        if self.hooks_failed or not self.keyboard_hook or not self.mouse_hook:
            self.stop_hooks()
            return False
        self._initialize_modifier_state()
        bindings = self.profile.get("bindings", {})
        listing = ", ".join(sorted(bindings))
        self.log(f"当前配置绑定 {len(bindings)} 个键：{listing}")
        if not any(b.get("kind") == "joystick" for b in bindings.values()):
            self.log("注意：这个配置里没有摇杆(WASD)绑定，移动键不会有反应")
        self._start_panic_watchdog()
        self._start_monitor()
        self.log("键鼠捕获已启动；按映射键会发送到 Android")
        self.log("退出捕获：F12 或 Ctrl+Alt+Q；单独按下并松开 Alt 切换手指模式")
        return True

    def _unhook_all(self) -> None:
        """Unhook unconditionally; never rely on the hook thread to do it.

        If the message loop is blocked or the thread already died, the hooks
        would otherwise stay installed and keep swallowing input — that is the
        "fake capture" the user sees after pressing stop.
        """
        if self.keyboard_hook:
            USER32.UnhookWindowsHookEx(self.keyboard_hook)
            self.keyboard_hook = None
        if self.mouse_hook:
            USER32.UnhookWindowsHookEx(self.mouse_hook)
            self.mouse_hook = None

    def stop_hooks(self) -> None:
        self.stop_event.set()
        self._unhook_all()
        self._release_inputs()
        if not self._flush_sender(timeout=0.6):
            if self.transport:
                self.transport.abort()
            self._link_lost = True
        with self._input_lock:
            self._modifiers.clear()
            self._alt_toggle_pending = False
            self._physical_keys.clear()
            self._swallowed_mouse.clear()
            self._swallowed_keys.clear()
            self._input_initializing = False
            self._key_events_during_init.clear()
            self._mod_ctrl = self._mod_alt = self._mod_shift = False
            self._suspended = True
            self.mode = "DISCONNECTED" if self._link_lost else "IDLE"
        thread, thread_id = self.hook_thread, self.hook_thread_id
        if thread_id:
            USER32.PostThreadMessageW(thread_id, WM_QUIT, 0, 0)
        if thread and thread.is_alive() and thread is not threading.current_thread():
            thread.join(timeout=1.0)
        # A live old thread keeps its ownership; start_hooks must not replace it.
        if not thread or not thread.is_alive():
            self.hook_thread = None
            self.hook_thread_id = None

    def disconnect(self) -> None:
        with self._session_lock:
            self.stop_hooks()
            self._monitor_stop.set()
            monitor = self._monitor
            if monitor and monitor is not threading.current_thread():
                monitor.join(timeout=0.3)
            self._monitor = None
            self.scheduler.bind_transport(None)
            transport, self.transport = self.transport, None
            if transport:
                transport.close()
            process, self.mirror_process = self.mirror_process, None
            self.mirror_started = False
            self._mirror_hwnd = None
            if process and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=1)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=1)
            self.serial = None
            self.mode = "DISCONNECTED"
            self.log("已断开")

    def shutdown(self) -> None:
        self._cancel_io.set()
        self._shutdown.set()
        self.disconnect()
        self.scheduler.close(timeout=1.0)
        self.ticker_thread.join(timeout=0.3)

    def _hook_loop(self) -> None:
        user32 = USER32
        owner = threading.current_thread()
        stop = self.stop_event
        thread_id = KERNEL32.GetCurrentThreadId()
        self.hook_thread_id = thread_id
        native = NativeMouse(self._handle_raw_mouse,
                             lambda exc: self.panic_release(f"原始鼠标输入异常：{exc}"))
        try:
            native.open()
            self._native_mouse = native
            self._raw_mouse_ready = True
            self.log("原始鼠标输入已开启：独立相对位移，无逐次回中")
        except OSError as exc:
            native.close()
            self.log(f"原始鼠标输入初始化失败，使用兼容模式：{exc}")
        keyboard_proc = KeyboardProc(self._keyboard_callback)
        mouse_proc = MouseProc(self._mouse_callback)
        module = KERNEL32.GetModuleHandleW(None)
        keyboard_hook = user32.SetWindowsHookExW(
            WH_KEYBOARD_LL, ctypes.cast(keyboard_proc, ctypes.c_void_p), module, 0)
        mouse_hook = user32.SetWindowsHookExW(
            WH_MOUSE_LL, ctypes.cast(mouse_proc, ctypes.c_void_p), module, 0)
        self.keyboard_hook, self.mouse_hook = keyboard_hook, mouse_hook
        self.keyboard_proc, self.mouse_proc = keyboard_proc, mouse_proc
        if not keyboard_hook or not mouse_hook:
            self.hooks_failed = True
            self.log(f"安装 Windows 输入钩子失败（WinError {ctypes.get_last_error()}）")
            stop.set()
        else:
            self.log("Windows 输入钩子已安装（键盘 + 鼠标）")
        try:
            msg = wintypes.MSG()
            while not stop.is_set():
                result = user32.GetMessageW(ctypes.byref(msg), None, 0, 0)
                if result <= 0:
                    break
                if msg.message == WM_CAPTURE_UPDATE:
                    self._apply_mouse_capture()
                    continue
                user32.TranslateMessage(ctypes.byref(msg))
                user32.DispatchMessageW(ctypes.byref(msg))
        finally:
            try:
                native.close()
            except Exception as exc:
                self.log(f"鼠标捕获清理异常：{exc}")
            # _unhook_all may already have removed these handles. Never touch
            # a replacement session's resources from an old thread's finally.
            if self.hook_thread is owner:
                self._native_mouse = None
                self._raw_mouse_ready = False
                self._mouse_capture_requested = False
                if self.keyboard_hook == keyboard_hook and keyboard_hook:
                    user32.UnhookWindowsHookEx(keyboard_hook)
                    self.keyboard_hook = None
                if self.mouse_hook == mouse_hook and mouse_hook:
                    user32.UnhookWindowsHookEx(mouse_hook)
                    self.mouse_hook = None
                self.hook_thread_id = None

    def _call_next(self, hook, n_code: int, w_param: int, l_param: int) -> int:
        if not hook:
            return 0
        return USER32.CallNextHookEx(hook, n_code, w_param, l_param)

    def trigger_panic(self) -> None:
        """Release every hook from inside the hook thread (Ctrl+Alt+Q)."""
        self.panic_release("Ctrl+Alt+Q")

    def _start_panic_watchdog(self) -> None:
        if (self._panic_thread and self._panic_thread.is_alive()
                and getattr(self, "_panic_stop", None) is self.stop_event):
            return
        self._panic_stop = self.stop_event
        self._panic_thread = threading.Thread(
            target=self._panic_watchdog, args=(self.stop_event,), name="usbmapper-panic", daemon=True,
        )
        self._panic_thread.start()

    def _panic_watchdog(self, stop: threading.Event) -> None:
        """Poll the physical keys instead of trusting the hook callback.

        A slow low-level callback can be dropped by Windows, so the escape
        hatch must not depend on the hook still being called.
        """
        user32 = USER32
        while not stop.wait(0.04):
            if stop is not self.stop_event:
                return
            if user32.GetAsyncKeyState(PANIC_VK_ALT) & 0x8000:
                self.panic_release("F12")
                return
            if self._panic_pressed() and user32.GetAsyncKeyState(PANIC_VK) & 0x8000:
                self.panic_release("Ctrl+Alt+Q")
                return

    def panic_release(self, reason: str) -> None:
        self.stop_event.set()
        self._unhook_all()
        self._release_inputs()
        self._suspended = True
        self.mode = "DISCONNECTED" if self._link_lost else "IDLE"
        if self.hook_thread_id:
            USER32.PostThreadMessageW(self.hook_thread_id, WM_QUIT, 0, 0)
        self.log(f"⛔ 已释放键鼠（{reason}），电脑输入恢复正常")

    def _initialize_modifier_state(self) -> None:
        """Seed held modifiers without replaying DOWN or losing startup events."""
        with self._input_lock:
            try:
                held = {vk for vk in (0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5)
                        if USER32.GetAsyncKeyState(vk) & 0x8000}
                for vk in (0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5):
                    # An event delivered since hook installation owns its state.
                    if vk in self._key_events_during_init:
                        continue
                    if vk in held:
                        self._modifiers.add(vk)
                        self._physical_keys.add(vk)
                    else:
                        self._modifiers.discard(vk)
                        self._physical_keys.discard(vk)
                self._update_modifier_flags()
            finally:
                self._input_initializing = False
                self._key_events_during_init.clear()

    def _update_modifier_flags(self) -> None:
        self._mod_ctrl = bool(self._modifiers & {0x11, 0xA2, 0xA3})
        self._mod_alt = bool(self._modifiers & {0x12, 0xA4, 0xA5})
        self._mod_shift = bool(self._modifiers & {0x10, 0xA0, 0xA1})

    def _key_down(self, *virtual_keys: int) -> bool:
        """Check a key plus its left/right variants.

        GetAsyncKeyState(VK_MENU) is not reliable on every keyboard/driver;
        the L/R specific codes usually are, so test all of them.
        """
        user32 = USER32
        return any(user32.GetAsyncKeyState(vk) & 0x8000 for vk in virtual_keys)

    def _panic_pressed(self) -> bool:
        return self._key_down(VK_CONTROL, 0xA2, 0xA3) and self._key_down(VK_MENU, 0xA4, 0xA5)

    def _alt_down(self) -> bool:
        return self._key_down(VK_MENU, 0xA4, 0xA5)

    def find_mirror_hwnd(self) -> int | None:
        user32 = USER32
        found: list[int] = []

        @WNDENUMPROC
        def enum_proc(hwnd, _lparam):
            length = user32.GetWindowTextLengthW(hwnd)
            if length:
                buffer = ctypes.create_unicode_buffer(length + 1)
                user32.GetWindowTextW(hwnd, buffer, length + 1)
                if buffer.value == self._mirror_title and user32.IsWindowVisible(hwnd):
                    pid = wintypes.DWORD()
                    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
                    process = self.mirror_process
                    if process and process.poll() is None and pid.value == process.pid:
                        found.append(int(hwnd))
                        return False
            return True

        user32.EnumWindows(enum_proc, 0)
        return found[0] if found else None

    def _mirror_is_foreground(self) -> bool:
        if not self._mirror_hwnd:
            self._mirror_hwnd = self.find_mirror_hwnd()
        if not self._mirror_hwnd:
            return False
        user32 = USER32
        if not user32.IsWindow(self._mirror_hwnd):
            self._mirror_hwnd = None
            return False
        return user32.GetForegroundWindow() == self._mirror_hwnd

    def _is_finger_hotkey(self, vk: int) -> bool:
        return vk == self._finger_hotkey or (self._finger_hotkey == 0x10 and vk in (0xA0, 0xA1))

    def _keyboard_callback(self, n_code: int, w_param: int, l_param: int) -> int:
        try:
            with self._input_lock:
                return self._keyboard_event(n_code, w_param, l_param)
        except Exception as exc:
            self.panic_release(f"键盘输入处理异常：{exc}")
            return self._call_next(self.keyboard_hook, n_code, w_param, l_param)

    def _keyboard_event(self, n_code: int, w_param: int, l_param: int) -> int:
        if n_code < 0:
            return self._call_next(self.keyboard_hook, n_code, w_param, l_param)
        data = ctypes.cast(l_param, ctypes.POINTER(KBDLLHOOKSTRUCT)).contents
        vk = int(data.vkCode)
        down = w_param in (WM_KEYDOWN, WM_SYSKEYDOWN)
        up = w_param in (WM_KEYUP, WM_SYSKEYUP)
        if not (down or up):
            return self._call_next(self.keyboard_hook, n_code, w_param, l_param)
        self._last_key_at = time.monotonic()
        if self._input_initializing:
            self._key_events_during_init.add(vk)
        first_down = down and vk not in self._physical_keys
        if down and vk not in ALT_KEYS:
            # Alt+Tab, Alt+F4 and every other chord must stay system shortcuts.
            self._alt_toggle_pending = False
        elif first_down and vk in ALT_KEYS:
            if (not self._mod_alt and not self._mod_ctrl
                    and not self._physical_keys.intersection({0x10, 0xA0, 0xA1, 0x5B, 0x5C})
                    and self._sync_input_gate()):
                self._alt_toggle_pending = True
            else:
                self._alt_toggle_pending = False
        if down:
            self._physical_keys.add(vk)
        else:
            self._physical_keys.discard(vk)
        if vk in (0x11, 0x12, 0xA2, 0xA3, 0xA4, 0xA5, 0x10, 0xA0, 0xA1):
            if down:
                self._modifiers.add(vk)
            else:
                self._modifiers.discard(vk)
            self._update_modifier_flags()
        if down and (vk == PANIC_VK_ALT or (vk == PANIC_VK and self._mod_ctrl and self._mod_alt)):
            self.panic_release("F12" if vk == PANIC_VK_ALT else "Ctrl+Alt+Q")
            return 0
        name = VK_NAMES.get(vk, f"VK_{vk:02X}")
        if self.trace_keys:
            self.log(f"按键 vk=0x{vk:02X} name={name} {'↓' if down else '↑'} 绑定={bool(self.mapping.resolve_key(name))}")
        was_captured = vk in self._captured_keys
        # Desktop event ownership survives Android release on focus changes.
        was_swallowed = vk in self._swallowed_keys
        if up:
            self._swallowed_keys.discard(vk)
        # A captured UP is handled even if focus/mode changed before this event.
        if up and was_captured:
            self._map_key(name, False)
            self._captured_keys.discard(vk)
        allowed = self._sync_input_gate()
        if up and vk in ALT_KEYS and not self._mod_alt:
            pending, self._alt_toggle_pending = self._alt_toggle_pending, False
            if pending and allowed:
                self.toggle_finger_mode()
        if vk in PROTECTED_VK:
            return self._call_next(self.keyboard_hook, n_code, w_param, l_param)
        if self._mod_alt:
            # Let Windows handle Alt combinations, but do not release cursor
            # capture just because Alt is held. Focus loss still releases it.
            if was_swallowed:
                return 1
            return self._call_next(self.keyboard_hook, n_code, w_param, l_param)
        if self._is_finger_hotkey(vk):
            other_hotkey_down = any(key != vk and self._is_finger_hotkey(key) for key in self._physical_keys)
            if first_down and allowed:
                if not other_hotkey_down:
                    self.toggle_finger_mode()
                self._captured_keys.add(vk)
            if allowed or was_captured:
                if self.capture_input:
                    if down:
                        self._swallowed_keys.add(vk)
                    return 1
                return self._call_next(self.keyboard_hook, n_code, w_param, l_param)
        if allowed and not self.finger_mode and self.mapping.resolve_key(name):
            if first_down:
                if not self._map_key(name, True):
                    return self._call_next(self.keyboard_hook, n_code, w_param, l_param)
                self._captured_keys.add(vk)
                self._log_key_event(name, True)
            if self.capture_input and (vk in self._captured_keys or was_captured):
                if down:
                    self._swallowed_keys.add(vk)
                return 1
        if was_swallowed or (was_captured and self.capture_input):
            return 1
        return self._call_next(self.keyboard_hook, n_code, w_param, l_param)

    def _log_key_event(self, name: str, down: bool) -> None:
        """Report captured keys, rate-limited so held keys do not flood the log."""
        now = time.monotonic()
        last = self._key_log_at.get(name, 0.0)
        if now - last < 0.8:
            return
        self._key_log_at[name] = now
        self.log(f"捕获 {name} {'↓' if down else '↑'} → 发送到手机")

    def _mirror_client_geometry(self) -> tuple[int, int, int, int] | None:
        """Screen position and client size of the mirror window, if present."""
        user32 = USER32
        hwnd = self._mirror_hwnd or self.find_mirror_hwnd()
        if not hwnd:
            return None
        self._mirror_hwnd = hwnd
        if not user32.IsWindow(hwnd):
            self._mirror_hwnd = None
            return None
        rect = wintypes.RECT()
        if not user32.GetClientRect(hwnd, ctypes.byref(rect)):
            return None
        origin = wintypes.POINT(0, 0)
        if not user32.ClientToScreen(hwnd, ctypes.byref(origin)):
            return None
        return origin.x, origin.y, rect.right, rect.bottom

    def pointer_to_normalized(self, screen_x: int, screen_y: int) -> tuple[float, float] | None:
        geometry = self._mirror_client_geometry()
        transport = self.transport
        if not geometry or not transport or not transport.video_width or not transport.video_height:
            return None
        origin_x, origin_y, client_w, client_h = geometry
        return CoordinateMapper(
            device_size=(transport.device_width, transport.device_height),
            video_size=(transport.video_width, transport.video_height),
        ).client_to_device(screen_x - origin_x, screen_y - origin_y, client_w, client_h)

    def send_pointer_click(self, x: float, y: float) -> bool:
        with self._input_lock:
            if self._geometry_pending or self._link_lost or not self.transport or not self.transport.ready:
                return False
            def click():
                self.mapping.tap(x, y)
            return self._mapping_call(click)

    def _transport_alive(self) -> bool:
        """True when the control socket is still open (peek, never consume)."""
        transport = self.transport
        if not transport or not transport.sock or transport.invalid or self.scheduler.failed:
            return False
        try:
            readable, _, _ = select.select([transport.sock], [], [], 0)
            if not readable:
                return True
            return bool(transport.sock.recv(1, socket.MSG_PEEK))
        except (OSError, ValueError):
            return False

    def link_ok(self) -> bool:
        if not self._transport_alive():
            return False
        if self.mirror_started:
            return bool(self.mirror_process and self.mirror_process.poll() is None)
        return False

    def _start_monitor(self) -> None:
        if self._monitor and self._monitor.is_alive():
            return
        self._monitor_stop = threading.Event()
        self._monitor = threading.Thread(
            target=self._monitor_loop, args=(self._monitor_stop,), name="usbmapper-monitor", daemon=True,
        )
        self._monitor.start()

    def _monitor_loop(self, stop: threading.Event) -> None:
        last_check = 0.0
        while not stop.wait(0.05) and not self._shutdown.is_set():
            if self.hook_thread and self.hook_thread.is_alive():
                with self._input_lock:
                    if stop.is_set():
                        return
                    self._sync_input_gate()
            if time.monotonic() - last_check < 0.5:
                continue
            last_check = time.monotonic()
            transport, process = self.transport, self.mirror_process
            dead_control = transport is not None and not self._transport_alive()
            dead_mirror = self.mirror_started and (not process or process.poll() is not None)
            if dead_control or dead_mirror:
                with self._session_lock:
                    if stop.is_set() or transport is not self.transport or process is not self.mirror_process:
                        continue
                    if not self._link_lost:
                        self._link_lost = True
                        if dead_mirror:
                            self.mirror_started = False
                            self._mirror_hwnd = None
                        self.panic_release("USB 连接已断开" if dead_control else "画面镜像已关闭")

    def _need_mouse_hook(self) -> bool:
        """The mouse hook is always installed; it never swallows movement.

        Keeping it on means finger mode (Alt tap or configured hotkey) can be toggled at any time
        without reloading the profile.
        """
        return True

    def toggle_finger_mode(self, on: bool | None = None) -> bool:
        with self._input_lock:
            self._release_inputs()
            self.finger_mode = (not self.finger_mode) if on is None else bool(on)
            self.mode = "FINGER" if self.finger_mode else "CAPTURING"
            self._sync_input_gate()
        self.log("手指模式：开（左键拖动，右键 BACK，中键 HOME）" if self.finger_mode else "手指模式：关")
        return self.finger_mode

    def _queue_touch(self, action: str, pointer_id: int, x: float, y: float) -> None:
        self._mapping_call(self.mapping.touch, action, pointer_id, x, y)

    def _handle_mouse_move(self, point: tuple[int, int], *, gated: bool = False) -> None:
        """Absolute positions are used for dragging and as a raw-input fallback."""
        if not gated and not self._sync_input_gate():
            return
        if self.finger_mode:
            if self._finger_down:
                normalized = self.pointer_to_normalized(*point)
                if normalized:
                    self._finger_pos = normalized
                    self._queue_touch("move", 99, *normalized)
            self.last_mouse = point
            return
        raw_relative = self._raw_mouse_ready and self._native_mouse is not None and self._native_mouse.relative_mode
        if self.pointer_click or raw_relative:
            self.last_mouse = point
            return
        user32 = USER32
        if self.last_mouse is None:
            self.last_mouse = point
            return
        dx, dy = point[0] - self.last_mouse[0], point[1] - self.last_mouse[1]
        self.last_mouse = point
        if abs(dx) + abs(dy) < 1:
            return
        if not self.profile.get("mouse", {}).get("look", True):
            return
        self._mapping_call(self.mapping.mouse, dx, dy)
        if self.look_lock and self.mapping.look_active:
            geometry = self._mirror_client_geometry()
            if geometry:
                origin_x, origin_y, width, height = geometry
                center = (origin_x + width // 2, origin_y + height // 2)
                if user32.SetCursorPos(center[0], center[1]):
                    self.last_mouse = center

    def _handle_mouse_wheel(self, delta: int) -> bool:
        if not delta or self.finger_mode:
            self._wheel_remainder = 0
            return False
        name = "MOUSE_WHEEL_UP" if delta > 0 else "MOUSE_WHEEL_DOWN"
        if not self.mapping.resolve_key(name):
            self._wheel_remainder = 0
            return False
        if self._wheel_remainder * delta < 0:
            self._wheel_remainder = 0
        total = self._wheel_remainder + delta
        steps, remainder = divmod(abs(total), WHEEL_DELTA)
        self._wheel_remainder = remainder if total > 0 else -remainder

        def pulse():
            self.mapping.key(name, True)
            self.mapping.key(name, False)

        for _ in range(steps):
            if not self._mapping_call(pulse):
                return False
        if steps:
            self._log_key_event(name, True)
        return True

    def _mouse_callback(self, n_code: int, w_param: int, l_param: int) -> int:
        try:
            with self._input_lock:
                return self._mouse_event(n_code, w_param, l_param)
        except Exception as exc:
            self.panic_release(f"鼠标输入处理异常：{exc}")
            return self._call_next(self.mouse_hook, n_code, w_param, l_param)

    def _mouse_event(self, n_code: int, w_param: int, l_param: int) -> int:
        if n_code >= 0:
            if self._mod_alt and w_param != WM_MOUSEMOVE:
                self._alt_toggle_pending = False
            data = ctypes.cast(l_param, ctypes.POINTER(MSLLHOOKSTRUCT)).contents
            point = (int(data.pt.x), int(data.pt.y))
            if (w_param == WM_MOUSEMOVE and self._raw_mouse_ready
                    and self._native_mouse is not None and self._native_mouse.relative_mode
                    and not self.finger_mode and not self.pointer_click):
                # WM_INPUT owns relative look. Keep a position for absolute-device
                # fallback, but avoid a second focus/capture check per mouse report.
                # Raw input and the ticker still check focus and release on loss.
                self.last_mouse = point
                return self._call_next(self.mouse_hook, n_code, w_param, l_param)
            mouse_name = mouse_button_name(w_param, int(data.mouseData))
            was_captured = bool(mouse_name and mouse_name in self._captured_mouse)
            button_up = bool(mouse_name and not is_mouse_down(w_param))
            swallowed_up = button_up and mouse_name in self._swallowed_mouse
            if button_up:
                self._swallowed_mouse.discard(mouse_name)
                if was_captured:
                    self._map_key(mouse_name, False)
                    self._captured_mouse.discard(mouse_name)
            allowed = self._sync_input_gate()
            if button_up:
                if swallowed_up and mouse_name == "MOUSE_LEFT":
                    if self._finger_down:
                        self._finger_down = False
                        self._queue_touch("up", 99, *self._finger_pos)
                    self._pointer_down_hit = False
                return 1 if swallowed_up else self._call_next(self.mouse_hook, n_code, w_param, l_param)
            if not allowed:
                return self._call_next(self.mouse_hook, n_code, w_param, l_param)
            if w_param == WM_MOUSEMOVE:
                self._handle_mouse_move(point, gated=True)
                return self._call_next(self.mouse_hook, n_code, w_param, l_param)
            if w_param == WM_MOUSEWHEEL:
                mapped = self._handle_mouse_wheel(wheel_delta(int(data.mouseData)))
                if mapped and self.capture_input:
                    return 1
                return self._call_next(self.mouse_hook, n_code, w_param, l_param)

            if self.finger_mode and w_param == WM_LBUTTONDOWN:
                normalized = self.pointer_to_normalized(*point)
                if normalized:
                    self._finger_down = True
                    self._finger_pos = normalized
                    self._queue_touch("down", 99, *normalized)
                    self._swallowed_mouse.add("MOUSE_LEFT")
                    return 1
                return self._call_next(self.mouse_hook, n_code, w_param, l_param)

            if self.finger_mode and w_param in (WM_RBUTTONDOWN, WM_MBUTTONDOWN):
                self.send_test_key(4 if w_param == WM_RBUTTONDOWN else 3,
                                   "BACK" if w_param == WM_RBUTTONDOWN else "HOME")
                self._swallowed_mouse.add(mouse_name)
                return 1

            if self.pointer_click and w_param == WM_LBUTTONDOWN:
                normalized = self.pointer_to_normalized(*point)
                if normalized:
                    if self.pick_mode:
                        self.log(
                            f"拾取坐标 x={normalized[0]:.3f} y={normalized[1]:.3f}"
                            f"  （\"x\": {normalized[0]:.3f}, \"y\": {normalized[1]:.3f}）"
                        )
                    else:
                        self.send_pointer_click(*normalized)
                    self._pointer_down_hit = True
                    self._swallowed_mouse.add("MOUSE_LEFT")
                    return 1
                self._pointer_down_hit = False
                return self._call_next(self.mouse_hook, n_code, w_param, l_param)

            if self.pointer_click and w_param in (WM_RBUTTONDOWN, WM_MBUTTONDOWN):
                self.send_test_key(4 if w_param == WM_RBUTTONDOWN else 3,
                                   "BACK" if w_param == WM_RBUTTONDOWN else "HOME")
                self._swallowed_mouse.add(mouse_name)
                return 1

            mouse_name = mouse_button_name(w_param, int(data.mouseData))
            if mouse_name and not self.finger_mode and self.mapping.resolve_key(mouse_name):
                if is_mouse_down(w_param):
                    if not self._map_key(mouse_name, True):
                        return self._call_next(self.mouse_hook, n_code, w_param, l_param)
                    self._captured_mouse.add(mouse_name)
                if self.capture_input:
                    self._swallowed_mouse.add(mouse_name)
                    return 1
        return self._call_next(self.mouse_hook, n_code, w_param, l_param)


class App:
    def __init__(self, root: tk.Tk, profile_path: Path, passthrough: bool = False):
        self.root = root
        self.root.title("USB Mapper · 键鼠控制台")
        self.root.geometry("1180x820")
        self.root.minsize(1080, 760)
        setup_theme(self.root)
        _prepare_data_dir()
        _seed_user_data()
        self._closing = False
        self._busy = False
        self._job_cancelled = False
        self._io_queue: queue.Queue = queue.Queue()
        self._results: queue.Queue = queue.Queue()
        self.log_queue: queue.Queue[str] = queue.Queue(maxsize=4000)
        self.log_path = DATA_DIR / "controller.log"
        self._logger = logging.getLogger(f"usbmapper.{id(self)}")
        self._logger.setLevel(logging.INFO)
        self._logger.propagate = False
        handler = RotatingFileHandler(self.log_path, maxBytes=2_000_000, backupCount=3, encoding="utf-8")
        handler.setFormatter(logging.Formatter("%(asctime)s %(message)s", "%Y-%m-%d %H:%M:%S"))
        self._logger.addHandler(handler)
        self._disk_logs: queue.Queue[str | None] = queue.Queue(maxsize=4000)
        self._log_thread = threading.Thread(target=self._write_logs, name="usbmapper-log", daemon=True)
        self._log_thread.start()
        self.log(f"数据目录：{DATA_DIR}")
        # Keep bundled templates pristine; first use creates a writable user copy.
        if profile_path.resolve().parent == (APP_DIR / "profiles").resolve():
            user_profile = DATA_DIR / "profiles" / profile_path.name
            user_profile.parent.mkdir(parents=True, exist_ok=True)
            if not user_profile.exists():
                shutil.copy2(profile_path, user_profile)
            profile_path = user_profile
        self.profile_path = profile_path.resolve()
        self.profile = load_profile(self.profile_path)
        self._profile_sessions = ProfileSessions(self.profile_path)
        self.mapper = Mapper(self.log, self.profile)
        self.profile = self.mapper.profile
        self.mapper.capture_input = not passthrough
        self.settings_path = DATA_DIR / "settings.json"
        self._settings_store = SettingsStore(self.settings_path)
        try:
            settings = self._settings_store.load()
            self.mapper.preferred_serial = settings.get("serial")
            self.mapper.video_settings = VideoSettings.from_dict(settings.get("video", {}))
        except (OSError, ValueError) as exc:
            if self.settings_path.exists():
                self.log(f"设置读取异常，投屏使用默认参数：{exc}")
        self._io_thread = threading.Thread(target=self._io_worker, name="usbmapper-io", daemon=False)
        self.status = tk.StringVar(value="未连接")
        self._build_ui()
        self._io_thread.start()
        self._log_after = self.root.after(100, self._drain_log)
        self._results_after = self.root.after(50, self._drain_results)
        self._state_after = self.root.after(300, self._poll_state)
        self.root.protocol("WM_DELETE_WINDOW", self.close)

    def _poll_state(self) -> None:
        """Keep the status line honest: unplugging USB must change it."""
        mapper = self.mapper
        video_status = mapper.mirror_metrics.summary()
        if mapper.mirror_started and mapper.mirror_video_settings is not None:
            video_status = f"运行中：{mapper.mirror_video_settings.summary()}\n{video_status}"
            if mapper.mirror_video_settings != mapper.video_settings:
                video_status += "\n画质已修改，等待应用。"
        else:
            video_status = "镜像未运行 · " + video_status
        self.video_runtime_var.set(video_status)
        self.link_runtime_var.set(mapper.usb_link_label or "连接后读取 USB 实际速率")
        capturing = bool(mapper.hook_thread and mapper.hook_thread.is_alive())
        if self._closing:
            return
        if self._busy:
            self.status.set("后台处理中，界面可继续操作；可取消当前操作")
        elif mapper._link_lost and not capturing:
            self.status.set("连接已断开（USB/镜像掉了），请重新连接")
        elif capturing:
            latency = mapper.scheduler.latency_snapshot()
            timing = (f"排队P95 {latency['queue_p95_ms']:.1f}ms · 写入P95 {latency['send_p95_ms']:.1f}ms"
                      if latency['samples'] else "等待输入耗时样本")
            self.status.set(f"{mapper.mode} · {timing} · 当前积压 {mapper.scheduler.oldest_age * 1000:.1f}ms · F12 退出")
        elif (mapper.transport and mapper.transport.ready and mapper.mirror_started
              and mapper.transport.video_width and mapper.transport.video_height
              and not mapper._geometry_pending):
            self.status.set("已连接 + 画面就绪，可以开始捕获")
        elif mapper.transport:
            self.status.set(f"已连接：{mapper.serial}，等待画面镜像")
        else:
            self.status.set("未连接")
        self._refresh_ui_state(capturing)
        self._state_after = self.root.after(300, self._poll_state)

    def _refresh_ui_state(self, capturing=False):
        mapper = self.mapper
        connected = bool(mapper.transport and mapper.transport.ready and not mapper._link_lost)
        mirrored = bool(connected and mapper.mirror_started and mapper.transport.video_width
                        and mapper.transport.video_height and not mapper._geometry_pending)
        if self._busy:
            label, bg, fg = "●  处理中", C["accent_soft"], C["accent"]
        elif capturing:
            label, bg, fg = "●  捕获中", C["success_soft"], C["success"]
        elif connected:
            label, bg, fg = "●  设备在线", C["success_soft"], C["success"]
        elif mapper._link_lost:
            label, bg, fg = "●  连接断开", C["danger_soft"], C["danger"]
        else:
            label, bg, fg = "●  等待连接", "#e7ebf2", C["muted"]
        self.connection_badge.configure(text=label, bg=bg, fg=fg)
        for index, (widget, complete) in enumerate(zip(self._step_labels, (connected, mirrored, capturing))):
            widget.configure(text=f"0{index+1}  {'已就绪' if complete else '待就绪'}",
                             foreground=C["success"] if complete else C["muted"])

    def _build_ui(self) -> None:
        shell = tk.Frame(self.root, bg=C["bg"])
        shell.pack(fill=tk.BOTH, expand=True)
        sidebar = tk.Frame(shell, bg=C["sidebar"], width=184)
        sidebar.pack(side=tk.LEFT, fill=tk.Y)
        sidebar.pack_propagate(False)
        brand = tk.Frame(sidebar, bg=C["sidebar"])
        brand.pack(fill=tk.X, padx=20, pady=(30, 28))
        mark = tk.Canvas(brand, width=38, height=38, bg=C["sidebar"], highlightthickness=0)
        mark.pack(anchor=tk.W, pady=(0, 12))
        mark.create_rectangle(1, 1, 37, 37, fill=C["accent"], outline="")
        mark.create_line(11, 11, 11, 24, 18, 29, 26, 24, 26, 11, fill="white", width=3)
        mark.create_line(18, 8, 18, 19, fill="white", width=3)
        tk.Label(brand, text="USB Mapper", bg=C["sidebar"], fg="white",
                 font=("Segoe UI", 17, "bold")).pack(anchor=tk.W)
        tk.Label(brand, text="键鼠连接，自由掌控", bg=C["sidebar"], fg="#8292b0",
                 font=(FONT, 9)).pack(anchor=tk.W, pady=(5, 0))
        tk.Label(sidebar, text="工作空间", bg=C["sidebar"], fg="#6f819f",
                 font=(FONT, 9), anchor=tk.W).pack(fill=tk.X, padx=22, pady=(8, 10))
        self._nav_buttons = {}
        for key, symbol, label in (("dashboard", "◈", "设备控制"), ("logs", "≡", "运行日志"), ("guide", "?", "使用指南")):
            button = tk.Button(sidebar, text=f"{symbol}   {label}", anchor=tk.W,
                               command=lambda page=key: self._show_page(page),
                               bg=C["sidebar"], fg="#a6b4cc", activebackground="#22314c",
                               activeforeground="white", relief=tk.FLAT, borderwidth=0,
                               font=(FONT, 11), padx=16, pady=12, cursor="hand2",
                               highlightthickness=0, takefocus=True)
            button.pack(fill=tk.X, padx=12, pady=3)
            self._nav_buttons[key] = button
        bottom = tk.Frame(sidebar, bg=C["sidebar"])
        bottom.pack(side=tk.BOTTOM, fill=tk.X, padx=20, pady=22)
        tk.Button(bottom, text="紧急停止  ·  F12", command=self.emergency,
                  bg="#35263a", fg="#ffa9b6", activebackground="#4a2c40",
                  activeforeground="white", relief=tk.FLAT, borderwidth=0,
                  font=(FONT, 10), pady=10, cursor="hand2").pack(fill=tk.X)
        tk.Label(bottom, text="USB 直连  /  本地控制", bg=C["sidebar"], fg="#8292b0",
                 font=(FONT, 9)).pack(anchor=tk.W, pady=(16, 0))

        main = ttk.Frame(shell, style="App.TFrame", padding=(26, 24, 26, 14))
        main.pack(side=tk.LEFT, fill=tk.BOTH, expand=True)
        header = ttk.Frame(main, style="App.TFrame")
        header.pack(fill=tk.X, pady=(0, 18))
        titles = ttk.Frame(header, style="App.TFrame")
        titles.pack(side=tk.LEFT)
        self.page_title = tk.StringVar(value="设备控制")
        self.page_subtitle = tk.StringVar(value="一根数据线，让熟悉的键鼠接管手机。")
        ttk.Label(titles, textvariable=self.page_title, style="Title.TLabel", background=C["bg"]).pack(anchor=tk.W)
        ttk.Label(titles, textvariable=self.page_subtitle, style="App.TLabel").pack(anchor=tk.W, pady=(5, 0))
        self.connection_badge = tk.Label(header, text="●  等待连接", bg="#e7ebf2", fg=C["muted"],
                                         font=(FONT, 10), padx=14, pady=8)
        self.connection_badge.pack(side=tk.RIGHT, anchor=tk.CENTER)

        self.status_strip = tk.Frame(main, bg=C["accent_soft"], padx=14, pady=10)
        self.status_strip.pack(fill=tk.X, pady=(0, 18))
        ttk.Label(self.status_strip, textvariable=self.status, background=C["accent_soft"],
                  foreground="#42609a", wraplength=790).pack(anchor=tk.W)
        container = ttk.Frame(main, style="App.TFrame")
        container.pack(fill=tk.BOTH, expand=True)
        container.rowconfigure(0, weight=1)
        container.columnconfigure(0, weight=1)
        self._pages = {key: ttk.Frame(container, style="App.TFrame") for key in self._nav_buttons}
        for page in self._pages.values():
            page.grid(row=0, column=0, sticky="nsew")
        dashboard = self._pages["dashboard"]
        dashboard.columnconfigure(0, weight=5, uniform="dashboard")
        dashboard.columnconfigure(1, weight=4, uniform="dashboard")
        dashboard.rowconfigure(0, weight=1)
        left = ttk.Frame(dashboard, style="App.TFrame")
        left.grid(row=0, column=0, sticky="nsew", padx=(0, 9))
        right = ttk.Frame(dashboard, style="App.TFrame")
        right.grid(row=0, column=1, sticky="nsew", padx=(9, 0))

        connection = self._card(left, "连接设备", "从连接到控制，只需三步。")
        devices = ttk.Frame(connection)
        devices.pack(fill=tk.X, pady=(16, 12))
        devices.columnconfigure(0, weight=1)
        self.device_var = tk.StringVar(value=self.mapper.preferred_serial or "")
        self.device_combo = ttk.Combobox(devices, textvariable=self.device_var, state="readonly", width=20)
        self.device_combo.grid(row=0, column=0, sticky="ew")
        ttk.Button(devices, text="刷新", style="Quiet.TButton", command=self.refresh_devices).grid(row=0, column=1, padx=(8, 0))
        steps = ttk.Frame(connection)
        steps.pack(fill=tk.X)
        self._step_labels = []
        for index, (title, command) in enumerate((("连接设备", self.connect), ("启动镜像", self.start_mirror), ("开始捕获", self.start_hooks))):
            steps.columnconfigure(index, weight=1, uniform="step")
            cell = ttk.Frame(steps)
            cell.grid(row=0, column=index, sticky="ew", padx=(0 if index == 0 else 5, 0 if index == 2 else 5))
            label = ttk.Label(cell, text=f"0{index+1}  待就绪", style="Caption.TLabel")
            label.pack(anchor=tk.W, pady=(0, 7))
            self._step_labels.append(label)
            ttk.Button(cell, text=title, command=command,
                       style="Primary.TButton" if index == 2 else "TButton", padding=(5, 10)).pack(fill=tk.X)
        actions = ttk.Frame(connection)
        actions.pack(fill=tk.X, pady=(12, 0))
        ttk.Button(actions, text="停止捕获", style="Quiet.TButton", command=self.stop).pack(side=tk.LEFT)
        ttk.Button(actions, text="取消后台操作", style="Quiet.TButton", command=self.cancel_io).pack(side=tk.RIGHT)

        mapping = self._card(left, "键位与手感", "按自己的习惯，调整每一个操作。", pady=(14, 0))
        profile_row = ttk.Frame(mapping)
        profile_row.pack(fill=tk.X, pady=(12, 12))
        self.profile_name_var = tk.StringVar()
        ttk.Label(profile_row, textvariable=self.profile_name_var, foreground=C["accent"],
                  wraplength=230).pack(side=tk.LEFT, fill=tk.X, expand=True)
        ttk.Button(profile_row, text="切换配置", style="Quiet.TButton", command=self.open_profile).pack(side=tk.RIGHT)
        shortcuts = ttk.Frame(mapping)
        shortcuts.pack(fill=tk.X)
        for i, (label, command) in enumerate((("按键编辑器", self.open_editor), ("手指模式 · Alt", self.toggle_finger),
                                             ("鼠标灵敏度", self.mouse_sensitivity), ("端游灵敏度对齐", self.desktop_sensitivity),
                                             ("触控手感", self.touch_feel))):
            shortcuts.columnconfigure(i % 2, weight=1, uniform="mapping")
            ttk.Button(shortcuts, text=label, command=command).grid(row=i // 2, column=i % 2,
                sticky="ew", padx=(0, 5) if i % 2 == 0 else (5, 0), pady=(0, 8))
        diagnostic = ttk.Frame(mapping)
        diagnostic.pack(fill=tk.X, pady=(8, 0))
        ttk.Label(diagnostic, text="连接测试", style="Caption.TLabel").pack(side=tk.LEFT, padx=(0, 10))
        for text, command in (("点击", self.test_tap), ("HOME", self.test_home), ("BACK", self.test_back)):
            ttk.Button(diagnostic, text=text, command=command, style="Quiet.TButton", padding=(8, 5)).pack(side=tk.LEFT, padx=(0, 5))
        self.pick_var = tk.BooleanVar(value=False)
        ttk.Checkbutton(mapping, text="拾取坐标  ·  点击画面记录位置", variable=self.pick_var,
                        command=self._toggle_pick).pack(anchor=tk.W, pady=(10, 0))
        self._build_video_controls(right)
        tips = self._card(right, "随时切回电脑", pady=(14, 0))
        for key, description in (("F12", "立即退出键鼠捕获"), ("Alt", "按一次切换手指模式"), ("Ctrl + Alt + Q", "紧急停止并释放输入")):
            row = ttk.Frame(tips)
            row.pack(fill=tk.X, pady=(9, 0))
            ttk.Label(row, text=key, foreground=C["accent"], font=("Segoe UI", 10, "bold"), width=17).pack(side=tk.LEFT)
            ttk.Label(row, text=description, style="Caption.TLabel").pack(side=tk.LEFT)
        self._build_log_page(self._pages["logs"])
        self._build_guide_page(self._pages["guide"])
        footer = ttk.Frame(main, style="App.TFrame")
        footer.pack(fill=tk.X, pady=(14, 0))
        self.last_log_var = tk.StringVar(value="准备就绪，连接 Android 设备开始使用。")
        ttk.Label(footer, textvariable=self.last_log_var, style="App.TLabel", width=1).pack(side=tk.LEFT, fill=tk.X, expand=True)
        ttk.Button(footer, text="查看日志 →", style="Quiet.TButton", padding=(10, 5),
                   command=lambda: self._show_page("logs")).pack(side=tk.RIGHT, padx=(12, 0))
        self._refresh_profile_label()
        self._show_page("dashboard")
        self.log("当前配置：" + str(self.profile_path))
        self.log("ADB：" + (self.mapper.adb or "未找到"))
        self.log("scrcpy：" + (self.mapper.scrcpy or "未找到"))
        self.log("server：" + (str(self.mapper.scrcpy_server) if self.mapper.scrcpy_server else "未找到"))

    def _card(self, parent, title, subtitle=None, pady=(0, 0)):
        border = tk.Frame(parent, background=C["border"], padx=1, pady=1)
        border.pack(fill=tk.X, pady=pady)
        body = ttk.Frame(border, padding=18)
        body.pack(fill=tk.BOTH, expand=True)
        ttk.Label(body, text=title, style="Heading.TLabel").pack(anchor=tk.W)
        if subtitle:
            ttk.Label(body, text=subtitle, style="Caption.TLabel").pack(anchor=tk.W, pady=(5, 0))
        return body

    def _show_page(self, name):
        self._pages[name].tkraise()
        titles = {"dashboard": ("设备控制", "一根数据线，让熟悉的键鼠接管手机。"),
                  "logs": ("运行日志", "连接、投屏与输入事件，在这里追踪。"),
                  "guide": ("使用指南", "连接设备，调好手感，然后开始。")}
        title, subtitle = titles[name]
        self.page_title.set(title)
        self.page_subtitle.set(subtitle)
        for key, button in self._nav_buttons.items():
            button.configure(bg="#273b65" if key == name else C["sidebar"],
                             fg="white" if key == name else "#a6b4cc")

    def _refresh_profile_label(self):
        if hasattr(self, "profile_name_var"):
            name = self.profile.get("name") or self.profile_path.stem
            self.profile_name_var.set(f"当前方案  /  {name}")

    def _build_log_page(self, page):
        border = tk.Frame(page, bg=C["border"], padx=1, pady=1)
        border.pack(fill=tk.BOTH, expand=True)
        body = ttk.Frame(border, padding=20)
        body.pack(fill=tk.BOTH, expand=True)
        toolbar = ttk.Frame(body)
        toolbar.pack(fill=tk.X, pady=(0, 14))
        ttk.Label(toolbar, text="事件记录", style="Heading.TLabel").pack(side=tk.LEFT)
        ttk.Button(toolbar, text="清空显示", command=self._clear_log, style="Quiet.TButton").pack(side=tk.RIGHT)
        ttk.Button(toolbar, text="复制日志", command=self._copy_log).pack(side=tk.RIGHT, padx=8)
        console = tk.Frame(body, bg="#111c31")
        console.pack(fill=tk.BOTH, expand=True)
        scrollbar = ttk.Scrollbar(console, orient=tk.VERTICAL)
        scrollbar.pack(side=tk.RIGHT, fill=tk.Y)
        self.log_text = tk.Text(console, height=12, width=1, state=tk.DISABLED, bg="#111c31", fg="#c2cee2",
                                font=("Consolas", 10), wrap=tk.WORD, relief=tk.FLAT, borderwidth=0,
                                padx=16, pady=14, spacing1=3, spacing3=4, selectbackground="#304c7d",
                                yscrollcommand=scrollbar.set, highlightthickness=0)
        self.log_text.pack(fill=tk.BOTH, expand=True)
        scrollbar.configure(command=self.log_text.yview)
        ttk.Label(body, text="清空仅影响本页显示，运行记录仍会保存到本地。", style="Caption.TLabel").pack(anchor=tk.W, pady=(12, 0))

    def _clear_log(self):
        self.log_text.configure(state=tk.NORMAL)
        self.log_text.delete("1.0", tk.END)
        self.log_text.configure(state=tk.DISABLED)

    def _copy_log(self):
        self.root.clipboard_clear()
        self.root.clipboard_append(self.log_text.get("1.0", "end-1c"))
        self.last_log_var.set("日志已复制到剪贴板。")

    def _build_guide_page(self, page):
        for number, title, description in (
            ("01", "连接 Android", "用 USB 数据线连接手机，打开开发者选项中的 USB 调试，并在手机上允许调试。\n在「设备控制」中刷新设备，然后点击「连接设备」。"),
            ("02", "启动镜像，调整键位", "选择适合设备的投屏画质，点击「启动镜像」。\n打开按键编辑器，拖动键位、摇杆与视角范围；保存后应用到当前方案。"),
            ("03", "开始捕获，自由切换", "点击「开始捕获」，将投屏窗口置于前台。打开背包后按下并松开 Alt 进入手指模式；再按一次恢复视角控制。F5 仍可切换。\nAlt+Tab 用于切换窗口；F12 或 Ctrl + Alt + Q 退出捕获。"),
        ):
            card = self._card(page, f"{number}   {title}", pady=(0, 14))
            ttk.Label(card, text=description, style="Muted.TLabel", justify=tk.LEFT,
                      wraplength=730).pack(anchor=tk.W, pady=(12, 0))
        ttk.Button(page, text="返回设备控制", style="Primary.TButton",
                   command=lambda: self._show_page("dashboard")).pack(anchor=tk.W)

    def _build_video_controls(self, frame) -> None:
        video = self._card(frame, "投屏画质", "流畅度与清晰度，由你决定。")
        settings = self.mapper.video_settings
        self.video_preset_var = tk.StringVar()
        self.video_size_var = tk.StringVar(value="原生" if settings.max_size == 0 else str(settings.max_size))
        self.video_fps_var = tk.StringVar(value="不限" if settings.max_fps == 0 else str(settings.max_fps))
        self.video_bitrate_var = tk.StringVar(value=str(settings.bitrate_mbps))
        self.low_latency_var = tk.BooleanVar(value=settings.low_latency)
        presets = ttk.Frame(video)
        presets.pack(fill=tk.X, pady=(16, 0))
        presets.columnconfigure(1, weight=1)
        ttk.Label(presets, text="画质预设", style="Muted.TLabel").grid(row=0, column=0, sticky="w", padx=(0, 16))
        self.video_preset_combo = ttk.Combobox(presets, textvariable=self.video_preset_var,
                                             state="readonly", values=(*VIDEO_PRESETS, "自定义"), width=12)
        self.video_preset_combo.grid(row=0, column=1, sticky="ew")
        self.video_preset_combo.bind("<<ComboboxSelected>>", self._select_video_preset)
        ttk.Checkbutton(presets, text="实时编码（零帧等待提示）", variable=self.low_latency_var,
                        command=self._on_video_change).grid(row=1, column=0, columnspan=2, sticky="w", pady=(10, 0))
        options = ttk.Frame(video)
        options.pack(fill=tk.X, pady=(10, 0))
        options.columnconfigure(1, weight=1)
        self.video_combos = []
        for row, (label, variable, values, width) in enumerate((
            ("分辨率长边", self.video_size_var, VIDEO_SIZES, 9),
            ("帧率上限 · FPS", self.video_fps_var, VIDEO_FPS, 7),
            ("码率 · Mbps", self.video_bitrate_var, VIDEO_BITRATES, 6),
        )):
            ttk.Label(options, text=label, style="Muted.TLabel").grid(row=row, column=0, sticky="w", padx=(0, 16), pady=(0, 9))
            combo = ttk.Combobox(options, textvariable=variable, values=values, state="readonly", width=width)
            combo.grid(row=row, column=1, sticky="ew", pady=(0, 9))
            combo.bind("<<ComboboxSelected>>", self._on_video_change)
            self.video_combos.append(combo)
        self.video_hint_var = tk.StringVar(value="自动保存，下次启动镜像生效。实际帧率取决于设备与游戏。")
        hint = ttk.Label(video, textvariable=self.video_hint_var, style="Caption.TLabel", wraplength=290)
        hint.pack(anchor=tk.W, fill=tk.X, pady=(5, 0))
        hint.bind("<Configure>", lambda event: hint.configure(wraplength=max(100, event.width)))
        ttk.Button(video, text="应用所选画质 · 重启镜像", style="Primary.TButton",
                   command=self.apply_video).pack(anchor=tk.W, fill=tk.X, pady=(12, 8))
        self.video_runtime_var = tk.StringVar(value="投屏帧率待采样")
        self.link_runtime_var = tk.StringVar(value="连接后读取 USB 实际速率")
        ttk.Label(video, textvariable=self.video_runtime_var, style="Caption.TLabel",
                  wraplength=290).pack(anchor=tk.W)
        ttk.Label(video, textvariable=self.link_runtime_var, style="Caption.TLabel",
                  wraplength=290).pack(anchor=tk.W, pady=(4, 0))
        self._sync_video_preset()

    def apply_video(self) -> None:
        if self._busy or self._closing:
            return
        if not self._on_video_change():
            return
        if self.mapper.transport and self.mapper.transport.ready:
            self.log("正在应用所选画质并重启镜像；完成后点击「开始捕获」")
            self._run_io(self.mapper.restart_mirror)
        else:
            self.log("所选画质已保存，连接设备并启动镜像后生效")

    def _video_from_controls(self) -> VideoSettings:
        size, fps = self.video_size_var.get(), self.video_fps_var.get()
        return VideoSettings(max_size=0 if size == "原生" else int(size),
                             max_fps=0 if fps == "不限" else int(fps),
                             bitrate_mbps=int(self.video_bitrate_var.get()),
                             low_latency=self.low_latency_var.get())

    def _sync_video_preset(self) -> None:
        settings = self._video_from_controls()
        values = settings.max_size, settings.max_fps, settings.bitrate_mbps
        self.video_preset_var.set(next((name for name, preset in VIDEO_PRESETS.items() if preset == values), "自定义"))

    def _select_video_preset(self, _event=None) -> None:
        preset = VIDEO_PRESETS.get(self.video_preset_var.get())
        if preset is None:
            return
        size, fps, bitrate = preset
        self.video_size_var.set("原生" if size == 0 else str(size))
        self.video_fps_var.set("不限" if fps == 0 else str(fps))
        self.video_bitrate_var.set(str(bitrate))
        self._on_video_change()

    def _save_settings(self, **changes) -> None:
        self._settings_store.update(**changes)

    def _on_video_change(self, _event=None) -> bool:
        try:
            settings = self._video_from_controls()
            self._sync_video_preset()
            self._save_settings(video=settings.to_dict())
        except (OSError, ValueError) as exc:
            self.video_hint_var.set(f"画质设置未保存：{exc}")
            self.log(f"画质设置未保存：{exc}")
            return False
        self.mapper.video_settings = settings
        hint = "已保存；点击「应用所选画质 · 重启镜像」立即生效。"
        if (settings.max_size == 0 or settings.max_size >= 1920) and settings.bitrate_mbps < 12:
            hint += " 当前高分辨率配低码率，运动画面易糊；可选「原生清晰 · 60帧」。"
        self.video_hint_var.set(hint)
        return True

    def log(self, text: str) -> None:
        for target in (self.log_queue, self._disk_logs):
            try:
                target.put_nowait(text)
            except queue.Full:
                pass

    def _write_logs(self) -> None:
        while True:
            text = self._disk_logs.get()
            if text is None:
                break
            self._logger.info(text)
        for handler in list(self._logger.handlers):
            handler.close()
            self._logger.removeHandler(handler)

    def _io_worker(self) -> None:
        while True:
            task = self._io_queue.get()
            if task is None:
                self.mapper.shutdown()
                self._disk_logs.put(None)
                return
            operation, done = task
            try:
                result, error = operation(), None
            except Exception as exc:
                result, error = None, exc
            self._results.put((done, result, error))

    def _run_io(self, operation, done=None) -> None:
        if self._busy or self._closing:
            self.log("已有后台操作正在执行，请等待或取消")
            return
        self._busy = True
        self._job_cancelled = False
        self.mapper._cancel_io.clear()
        self._io_queue.put((operation, done))

    def _drain_results(self) -> None:
        if self._closing:
            return
        try:
            while True:
                done, result, error = self._results.get_nowait()
                self._busy = False
                if error:
                    self.log(f"后台操作失败：{error}")
                elif done and not self._job_cancelled:
                    try:
                        done(result)
                    except Exception as exc:
                        self.log(f"后台操作结果处理失败：{exc}")
        except queue.Empty:
            pass
        self._results_after = self.root.after(50, self._drain_results)

    def cancel_io(self) -> None:
        if self._busy:
            self._job_cancelled = True
            self.mapper._cancel_io.set()
            self.mapper.panic_release("已取消后台操作")
            self.log("已发出取消请求，正在回收当前操作")

    def refresh_devices(self) -> None:
        def completed(devices):
            self.device_combo.configure(values=devices)
            selected = self.device_var.get()
            if selected not in devices:
                self.device_var.set(devices[0] if len(devices) == 1 else "")
            self.log("在线设备：" + (", ".join(devices) or "无"))
        self._run_io(self.mapper.list_devices, completed)

    def _drain_log(self) -> None:
        try:
            for _ in range(200):
                line = self.log_queue.get_nowait()
                self.log_text.configure(state=tk.NORMAL)
                self.log_text.insert(tk.END, time.strftime("[%H:%M:%S] ") + line + "\n")
                if int(self.log_text.index("end-1c").split(".")[0]) > 1500:
                    self.log_text.delete("1.0", "200.0")
                self.log_text.see(tk.END)
                self.log_text.configure(state=tk.DISABLED)
                self.last_log_var.set(line.replace("\n", " "))
        except queue.Empty:
            pass
        self._log_after = self.root.after(100, self._drain_log)

    def connect(self) -> None:
        if self._busy:
            return
        self.mapper.preferred_serial = self.device_var.get() or None
        def operation():
            ok = self.mapper.connect()
            if ok:
                try:
                    self._save_settings(serial=self.mapper.serial)
                except (OSError, ValueError) as exc:
                    self.log(f"设备已连接，但设备选择未保存：{exc}")
            return ok
        def completed(ok):
            self.device_combo.configure(values=self.mapper.devices)
            if ok:
                self.device_var.set(self.mapper.serial)
                self.status.set(f"已连接：{self.mapper.serial}")
        self._run_io(operation, completed)

    def start_mirror(self) -> None:
        if self._busy or self._closing:
            return
        if self._on_video_change():
            self._run_io(self.mapper.start_mirror)

    def start_hooks(self) -> None:
        self._run_io(self.mapper.start_hooks)

    def test_tap(self) -> None:
        self.mapper.send_test_tap()
    def test_home(self) -> None:
        self.mapper.send_test_key(3, "HOME")

    def test_back(self) -> None:
        self.mapper.send_test_key(4, "BACK")

    def emergency(self) -> None:
        self.mapper.panic_release("界面紧急停止")
        self.status.set("已紧急停止：键鼠已交还电脑")

    def stop(self) -> None:
        self.mapper.panic_release("停止捕获")
        if not self._busy:
            self._run_io(self.mapper.stop_hooks)
        self.status.set("已暂停键鼠捕获")

    def toggle_finger(self) -> None:
        on = self.mapper.toggle_finger_mode()
        self.status.set(
            "手指模式：开（左键=手指按下，按住拖动=滑动）" if on else "手指模式：关"
        )

    def _new_profile_session(self):
        """Bind a window to one activation and supersede older edit windows."""
        return self._profile_sessions.new()

    def _profile_session_current(self, session) -> bool:
        return self._profile_sessions.current(session)

    def _activate_profile(self, profile, path: Path) -> None:
        self.mapper.set_profile(profile)
        self.profile = self.mapper.profile
        self.profile_path = path.resolve()
        # Reloading the same path must also invalidate old window snapshots.
        self._profile_sessions.activate(self.profile_path)
        self._refresh_profile_label()

    def _apply_profile_session(self, session, profile, message: str) -> None:
        if self._closing:
            return
        if not self._profile_session_current(session):
            self.log(f"旧编辑会话已保存，当前方案保持不变：{session[0]}")
            return
        if self._busy:
            # A profile load may be in flight. Recheck identity after its result
            # has been committed, rather than changing the worker's runtime.
            self.root.after(50, lambda: self._apply_profile_session(session, profile, message))
            return
        self._activate_profile(profile, session[0])
        self.log(message)

    def mouse_sensitivity(self) -> None:
        if self._busy or self._closing:
            return
        session = self._new_profile_session()
        source = profile_to_dict(self.profile)
        dialog = tk.Toplevel(self.root)
        dialog.title("鼠标灵敏度")
        dialog.transient(self.root)
        dialog.resizable(False, False)
        style_window(dialog)
        dialog.configure(bg=C["surface"])
        dialog.grab_set()
        ttk.Label(dialog, text="调到顺手的速度", style="Heading.TLabel").grid(
            row=0, column=0, columnspan=2, sticky="w", padx=24, pady=(24, 6))
        ttk.Label(dialog, text="分别调整水平与垂直视角灵敏度。", style="Muted.TLabel").grid(
            row=1, column=0, columnspan=2, sticky="w", padx=24, pady=(0, 18))
        mouse = source["mouse"]
        values = []
        for row, (key, label) in enumerate((("sensitivity_x", "水平速度 · X"), ("sensitivity_y", "垂直速度 · Y")), 2):
            ttk.Label(dialog, text=label).grid(row=row, column=0, padx=(24, 18), pady=8, sticky="w")
            value = tk.StringVar(value=f'{mouse.get(key, mouse.get("sensitivity", .0003)):.12g}')
            values.append(value)
            ttk.Spinbox(dialog, from_=.00001, to=.02, increment=.00005,
                        textvariable=value, width=20).grid(row=row, column=1, padx=(0, 24), pady=8)
        ttk.Label(dialog, text="数值越小，视角移动越慢。推荐从 0.000300 开始。\n保存会暂停捕获，重新点击「开始捕获」体验。",
                  style="Caption.TLabel", justify=tk.LEFT).grid(row=4, column=0, columnspan=2,
                  sticky="w", padx=24, pady=(12, 16))

        def commit():
            if self._busy or self._closing:
                return
            if not self._profile_session_current(session):
                self.log("方案或编辑会话已变化，请重新打开灵敏度设置")
                dialog.destroy()
                return
            try:
                sx, sy = (float(value.get()) for value in values)
                candidate = profile_to_dict(source)
                candidate["mouse"].update(sensitivity=sx, sensitivity_x=sx, sensitivity_y=sy)
                compile_profile(candidate)
            except (ValueError, TypeError) as exc:
                messagebox.showerror("灵敏度无效", str(exc), parent=dialog)
                return
            def operation():
                self.mapper.stop_hooks()
                return self._profile_sessions.save(session, candidate)
            def completed(saved):
                self._apply_profile_session(
                    session, saved,
                    f"鼠标灵敏度已保存：水平 {sx:.6f} / 垂直 {sy:.6f}，请重新开始捕获",
                )
            dialog.destroy()
            self._run_io(operation, completed)
        ttk.Button(dialog, text="取消", command=dialog.destroy, style="Quiet.TButton").grid(
            row=5, column=0, sticky="w", padx=24, pady=(0, 24))
        ttk.Button(dialog, text="保存并应用", command=commit, style="Primary.TButton").grid(
            row=5, column=1, sticky="e", padx=(0, 24), pady=(0, 24))

    def touch_feel(self) -> None:
        if self._busy or self._closing:
            return
        session = self._new_profile_session()
        source = profile_to_dict(self.profile)
        dialog = tk.Toplevel(self.root)
        dialog.title("触控手感")
        dialog.transient(self.root)
        dialog.resizable(False, False)
        dialog.grab_set()
        style_window(dialog)
        ttk.Label(dialog, text="触控手感", style="Heading.TLabel").grid(
            row=0, column=0, columnspan=2, padx=24, pady=18, sticky="w")
        selected = tk.StringVar(value=next((name for name, preset in MOTION_PRESETS.items()
                                           if preset.to_dict() == source['touch_motion']), "自定义"))
        combo = ttk.Combobox(dialog, textvariable=selected,
                             values=(*MOTION_PRESETS, "自定义"), state="readonly")
        combo.grid(row=1, column=0, columnspan=2, padx=24, pady=8, sticky="ew")
        fields = {}
        labels = {'tap_ms': '点按持续时间（毫秒）', 'joystick_ms': '摇杆过渡（毫秒）',
                  'look_lift_ms': '视角碰边抬指间隔（毫秒）', 'look_idle_ms': '视角静止抬指等待（毫秒）'}
        for row, (name, value) in enumerate(source['touch_motion'].items(), 2):
            ttk.Label(dialog, text=labels[name]).grid(row=row, column=0, padx=24, pady=7, sticky="w")
            fields[name] = tk.StringVar(value=f'{value:g}')
            ttk.Entry(dialog, textvariable=fields[name], width=16).grid(row=row, column=1, padx=24, pady=7)
        def preset(_event):
            if selected.get() in MOTION_PRESETS:
                for name, value in MOTION_PRESETS[selected.get()].to_dict().items():
                    fields[name].set(f'{value:g}')
        combo.bind('<<ComboboxSelected>>', preset)
        ttk.Label(dialog, text="0 关闭对应效果。平滑会增加过渡时间，优先响应可选「响应优先」。\n"
                  "不改变鼠标灵敏度；按住类按键仍由你实际松开。保存后需重新开始捕获。",
                  style="Caption.TLabel").grid(row=6, column=0, columnspan=2, padx=24, pady=16)
        def commit():
            if self._busy or self._closing:
                return
            try:
                motion = TouchMotion.from_dict({name: float(value.get()) for name, value in fields.items()})
                candidate = profile_to_dict(source)
                candidate['touch_motion'] = motion.to_dict()
                compile_profile(candidate)
            except (ValueError, TypeError) as exc:
                messagebox.showerror("参数无效", str(exc), parent=dialog)
                return
            if not self._profile_session_current(session):
                messagebox.showerror("方案已变化", "请重新打开触控手感后保存", parent=dialog)
                return
            def operation():
                self.mapper.stop_hooks()
                return self._profile_sessions.save(session, candidate)
            def completed(saved):
                self._apply_profile_session(session, saved, "触控手感已保存，请重新开始捕获")
            dialog.destroy()
            self._run_io(operation, completed)
        ttk.Button(dialog, text="取消", command=dialog.destroy).grid(row=7, column=0, padx=24, pady=18)
        ttk.Button(dialog, text="保存并应用", command=commit, style="Primary.TButton").grid(
            row=7, column=1, padx=24, pady=18)

    def desktop_sensitivity(self) -> None:
        if self._busy or self._closing:
            return
        source = profile_to_dict(self.profile)
        if source["mouse"].get("look", True) is False or source["mouse"].get("pointer_click", False):
            self.log("当前方案为指针模式，请先切换到鼠标控制视角的游戏方案再校准")
            return
        session = self._new_profile_session()

        def apply(alignment):
            if self._busy or self._closing:
                return False
            if not self._profile_session_current(session):
                self.log("方案或编辑会话已变化，请重新打开端游灵敏度对齐")
                return True
            candidate = profile_to_dict(source)
            candidate["mouse"] = alignment.apply_to(candidate["mouse"])
            compile_profile(candidate)
            def operation():
                self.mapper.stop_hooks()
                return self._profile_sessions.save(session, candidate)
            def completed(saved):
                self._apply_profile_session(
                    session, saved,
                    f"端游灵敏度对齐已保存：目标 {alignment.target_sensitivity:g} / "
                    f"{alignment.target_cm360:.4g} cm/360°，请重新开始捕获",
                )
            self._run_io(operation, completed)
            return True
        sensitivity_dialog.DesktopSensitivityDialog(self.root, source["mouse"], apply)

    def open_editor(self) -> None:
        if self._busy or self._closing:
            return
        session = self._new_profile_session()
        source = profile_to_dict(self.profile)
        def capture():
            self.mapper.stop_hooks()
            self.mapper.mode = "EDITING"
            return self.mapper.screenshot_png()
        def completed(png):
            if not png or not self._profile_session_current(session):
                return
            from editor import KeyEditor
            def saved(profile):
                self._apply_profile_session(
                    session, profile,
                    f"键位已保存并重新加载：{session[0]}",
                )
            def persist(candidate):
                if self._closing or self._busy:
                    raise ValueError("正在处理其他操作，请稍后保存")
                return self._profile_sessions.save(session, candidate)
            KeyEditor(self.root, source, session[0], png, on_save=saved, persist=persist)
        self._run_io(capture, completed)

    def _toggle_pick(self) -> None:
        self.mapper.pick_mode = self.pick_var.get()
        self.log("拾取坐标已开启：左键只打印坐标" if self.mapper.pick_mode else "拾取坐标已关闭")

    def open_profile(self) -> None:
        if self._busy or self._closing:
            return
        path = filedialog.askopenfilename(
            filetypes=[("JSON profile", "*.json"), ("All files", "*.*")],
        )
        if not path:
            return
        target = Path(path).resolve()
        def operation():
            profile = load_profile(target)
            self.mapper.stop_hooks()
            return profile
        def completed(profile):
            self._activate_profile(profile, target)
            self.log("已加载配置：" + str(target))
        self._run_io(operation, completed)

    def close(self) -> None:
        if self._closing:
            return
        self._closing = True
        for name in ("_log_after", "_results_after", "_state_after"):
            callback = getattr(self, name, None)
            if callback:
                self.root.after_cancel(callback)
        self.mapper._cancel_io.set()
        self.mapper.panic_release("退出控制器")
        self._io_queue.put(None)
        self.root.destroy()


def run_diagnose() -> int:
    """Print tool availability and device diagnostics."""
    def out(text: str) -> None:
        print(text, flush=True)

    adb = discover_adb()
    scrcpy = discover_scrcpy()
    server = discover_scrcpy_server(scrcpy)
    out(f"adb    : {adb or '未找到'}")
    out(f"scrcpy : {scrcpy or '未找到'}")
    out(f"server : {server or '未找到'}")
    out(f"profile: {DEFAULT_PROFILE}")

    def run(command: list[str]) -> None:
        try:
            result = subprocess.run(
                command, capture_output=True, text=True,
                encoding="utf-8", errors="replace", timeout=30,
                env=adb_env(),
            )
            out(f"\n$ {' '.join(command)}\n(exit={result.returncode})")
            text = (result.stdout or "") + (result.stderr or "")
            out(text.strip() or "(无输出)")
        except (OSError, subprocess.SubprocessError) as exc:
            out(f"\n$ {' '.join(command)}\n执行失败: {exc}")

    if adb:
        run([adb, "version"])
        run([adb, "devices", "-l"])
    phones = detect_mtp_phones()
    interfaces = detect_adb_interfaces()
    out(f"\nMTP 便携设备 : {', '.join(phones) if phones else '(无)'}")
    out(f"ADB 接口     : {', '.join(interfaces) if interfaces else '(无)'}")
    if phones and not interfaces:
        out("→ 手机物理连接正常，但没有 ADB 接口：USB 调试没开（不是驱动问题）")
    return 0 if (adb and scrcpy and server) else 1


def run_hook_test() -> int:
    """Safe hook test: installs the hooks without swallowing input.

    Nothing is intercepted (capture_input=False), so the desktop stays fully
    usable; the only thing under test is whether Ctrl+Alt+Q releases the hooks.
    Exits by itself after 30 seconds.
    """
    mapper = Mapper(lambda text: print(text, flush=True), load_profile(DEFAULT_PROFILE))
    mapper.capture_input = False
    mapper.hook_thread = threading.Thread(target=mapper._hook_loop, name="hooktest", daemon=True)
    mapper.hook_thread.start()
    for _ in range(50):
        if mapper.keyboard_hook or mapper.hooks_failed:
            break
        time.sleep(0.02)
    if mapper.hooks_failed:
        print("钩子安装失败，见上面的 WinError")
        return 1
    mapper._start_panic_watchdog()
    print("钩子已装载（不拦截任何按键）")
    print("请按一次 Ctrl+Alt+Q —— 看到“已释放键鼠”就说明热键有效")
    print("30 秒后自动结束")
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if not mapper.keyboard_hook and not mapper.mouse_hook:
            print("✅ Ctrl+Alt+Q 生效，钩子已卸载，输入未受影响")
            return 0
        time.sleep(0.1)
    mapper.panic_release("测试超时")
    print("⚠️ 30 秒内没检测到 Ctrl+Alt+Q；热键未生效，请用任务管理器结束本进程")
    return 1


def run_key_trace() -> int:
    """Print every key the hook sees, with its mapping verdict. Never captures.

    Press Alt, Alt+Tab, WASD in here and you will see exactly which key reaches
    the hook, whether it is protected, and whether the profile binds it.
    """
    mapper = Mapper(lambda text: print(text, flush=True), load_profile(DEFAULT_PROFILE))
    mapper.capture_input = False
    mapper.trace_keys = True
    mapper.hook_thread = threading.Thread(target=mapper._hook_loop, name="keytrace", daemon=True)
    mapper.hook_thread.start()
    for _ in range(50):
        if mapper.keyboard_hook or mapper.hooks_failed:
            break
        time.sleep(0.02)
    if mapper.hooks_failed:
        print("钩子安装失败")
        return 1
    print("开始记录按键（不拦截任何键），40 秒后自动结束")
    print("请依次按：Alt、Alt+Tab、W、空格、F12")
    mapper._start_panic_watchdog()
    deadline = time.monotonic() + 40
    while time.monotonic() < deadline:
        if not mapper.keyboard_hook and not mapper.mouse_hook:
            print("钩子已被 F12/Ctrl+Alt+Q 卸载")
            return 0
        time.sleep(0.1)
    mapper.panic_release("trace 结束")
    print("记录结束")
    return 0


def enable_dpi_awareness() -> None:
    try:
        setter = USER32.SetProcessDpiAwarenessContext
        setter.argtypes = [ctypes.c_void_p]
        setter.restype = wintypes.BOOL
        if setter(ctypes.c_void_p(-4)):  # PER_MONITOR_AWARE_V2
            return
    except (AttributeError, OSError):
        pass
    try:
        USER32.SetProcessDPIAware()
    except (AttributeError, OSError):
        pass


def main() -> None:
    parser = argparse.ArgumentParser(description="USB Mapper Windows controller")
    parser.add_argument("--profile", type=Path, default=DEFAULT_PROFILE)
    parser.add_argument("--passthrough", action="store_true", help="只发送映射事件，不拦截本机键鼠")
    parser.add_argument("--diagnose", action="store_true", help="只检查 adb/scrcpy 环境并打印结果")
    parser.add_argument("--hooktest", action="store_true", help="只测试键鼠钩子与 Ctrl+Alt+Q 退出（不拦截输入）")
    parser.add_argument("--keys", action="store_true", help="打印钩子收到的每个按键及其映射判定（不拦截）")
    args = parser.parse_args()
    if args.diagnose:
        raise SystemExit(run_diagnose())
    if args.hooktest:
        raise SystemExit(run_hook_test())
    if args.keys:
        raise SystemExit(run_key_trace())
    try:
        enable_dpi_awareness()
        root = tk.Tk()
        App(root, args.profile, passthrough=args.passthrough)
        root.mainloop()
    except Exception:
        import traceback
        try:
            DATA_DIR.mkdir(parents=True, exist_ok=True)
            with (DATA_DIR / "controller.log").open("a", encoding="utf-8") as stream:
                stream.write(traceback.format_exc())
        except OSError:
            pass
        raise


if __name__ == "__main__":
    main()

