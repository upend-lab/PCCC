from __future__ import annotations

import math
import re
import secrets
import socket
import struct
import subprocess
import threading
import time
from pathlib import Path
from typing import Callable, Mapping

from coordinate_mapper import CoordinateMapper


class ScrcpyControlError(RuntimeError):
    pass


class ScrcpyControlTransport:
    """scrcpy v3.3.3 control-only connection.

    The separate video server's encoded size is metadata, never the injection
    extent. With video=false the server consumes raw current-display pixels.
    One controller writer owns send_touch/send_keycode/release_all. close and
    abort may interrupt that writer but never inject events themselves.
    """

    VERSION = "3.3.3"
    SOCKET_PREFIX = "scrcpy_"
    REMOTE_SERVER = "/data/local/tmp/usbmapper-scrcpy-server.jar"
    TYPE_KEYCODE = 0
    TYPE_TOUCH = 2
    ACTION_DOWN = 0
    ACTION_UP = 1
    ACTION_MOVE = 2
    # Android output actions, retained as constants for API compatibility only.
    ACTION_POINTER_DOWN = 5
    ACTION_POINTER_UP = 6
    MAX_POINTERS = 10

    def __init__(self, adb: str, serial: str, server_path: Path, tcp_port: int,
                 log: Callable[[str], None],
                 env: Mapping[str, str] | None = None,
                 cancel_event: threading.Event | None = None,
                 send_timeout: float = 0.5):
        if not math.isfinite(send_timeout) or send_timeout <= 0:
            raise ValueError("send_timeout must be finite and positive")
        self.adb = adb
        self.serial = serial
        self.server_path = server_path
        self.tcp_port = tcp_port
        self.log = log
        self.env = dict(env) if env is not None else None
        self.cancel_event = cancel_event
        self.send_timeout = send_timeout
        self.scid = secrets.randbits(31)
        self.sock: socket.socket | None = None
        self.server_process: subprocess.Popen[bytes] | None = None
        self.video_width: int | None = None
        self.video_height: int | None = None
        self.device_width: int | None = None
        self.device_height: int | None = None
        self.active: list[int] = []
        self.positions: dict[int, tuple[float, float]] = {}
        self.lock = threading.Lock()
        self.forward_created = False
        self.invalid = False

    @property
    def abstract_socket(self) -> str:
        return f"localabstract:{self.SOCKET_PREFIX}{self.scid:08x}"

    @staticmethod
    def _pick_free_port() -> int:
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
            probe.bind(("127.0.0.1", 0))
            return int(probe.getsockname()[1])

    @property
    def ready(self) -> bool:
        """Control readiness; preview/window readiness belongs to controller."""
        return bool(self.sock is not None and not self.invalid
                    and self.device_width and self.device_height)

    def _check_cancelled(self) -> None:
        if self.cancel_event is not None and self.cancel_event.is_set():
            raise ScrcpyControlError("scrcpy control connection cancelled")

    def _adb(self, args: list[str], timeout: float = 15,
             check: bool = True) -> subprocess.CompletedProcess[str]:
        self._check_cancelled()
        command = [self.adb, "-s", self.serial, *args]
        options = dict(stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                       text=True, encoding="utf-8", errors="replace", env=self.env)
        if self.cancel_event is None:
            result = subprocess.run(command, timeout=timeout, **options)
        else:
            process = subprocess.Popen(command, **options)
            deadline = time.monotonic() + timeout
            try:
                while True:
                    self._check_cancelled()
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise subprocess.TimeoutExpired(command, timeout)
                    try:
                        stdout, stderr = process.communicate(timeout=min(0.1, remaining))
                        result = subprocess.CompletedProcess(command, process.returncode, stdout, stderr)
                        break
                    except subprocess.TimeoutExpired:
                        continue
            except BaseException:
                process.kill()
                process.communicate()
                raise
        if check and result.returncode != 0:
            raise ScrcpyControlError(result.stderr.strip() or result.stdout.strip() or "adb command failed")
        return result

    @staticmethod
    def _size(width: int, height: int) -> tuple[int, int]:
        if (isinstance(width, bool) or isinstance(height, bool)
                or not isinstance(width, int) or not isinstance(height, int)
                or not 1 <= width <= 65535 or not 1 <= height <= 65535):
            raise ValueError("display dimensions must be integers in 1..65535")
        return int(width), int(height)

    def set_video_size(self, width: int, height: int) -> None:
        """Store encoded preview extent; call on writer after release barrier."""
        width, height = self._size(width, height)
        with self.lock:
            if self.active and (width, height) != (self.video_width, self.video_height):
                raise ScrcpyControlError("release active touches before changing video geometry")
            self.video_width, self.video_height = width, height

    def set_device_size(self, width: int, height: int) -> None:
        """Set current display injection extent, never an encoded frame size."""
        width, height = self._size(width, height)
        with self.lock:
            if self.active and (width, height) != (self.device_width, self.device_height):
                raise ScrcpyControlError("release active touches before changing device geometry")
            self.device_width, self.device_height = width, height

    @staticmethod
    def parse_device_size(wm_output: str, display_output: str = "",
                          video_width: int | None = None,
                          video_height: int | None = None) -> tuple[int, int]:
        """Prefer wm override, orient using current display or preview hint.

        wm size is in natural orientation. DisplayInfo real is current rotation;
        video dimensions provide only an orientation hint, never a pixel extent.
        """
        sizes = re.findall(r"(?:Physical|Override) size:\s*(\d+)\s*x\s*(\d+)", wm_output, re.I)
        override = re.findall(r"Override size:\s*(\d+)\s*x\s*(\d+)", wm_output, re.I)
        current = re.findall(r"\breal\s+(\d+)\s*x\s*(\d+)", display_output)
        # dumpsys may list non-default displays: select displayId 0 explicitly.
        default_lines = [line for line in display_output.splitlines()
                         if re.search(r"\bdisplayId[ =]+0\b|\bdisplay 0\b", line, re.I)
                         and re.search(r"\breal\s+\d+\s*x\s*\d+", line)]
        if default_lines:
            current = re.findall(r"\breal\s+(\d+)\s*x\s*(\d+)", default_lines[-1])
        base = override[-1] if override else (sizes[-1] if sizes else (current[-1] if current else None))
        if base is None:
            raise ScrcpyControlError("device display size missing from adb output")
        width, height = ScrcpyControlTransport._size(*map(int, base))
        if video_width and video_height and video_width != video_height:
            landscape = video_width > video_height
        elif current:
            landscape = int(current[-1][0]) > int(current[-1][1])
        else:
            rotations = re.findall(r"(?:SurfaceOrientation|mCurrentOrientation|rotation)\s*[:= ]\s*([0-3])\b", display_output)
            if rotations and int(rotations[-1]) % 2:
                return height, width
            return width, height
        if width != height and (width > height) != landscape:
            width, height = height, width
        return width, height

    def refresh_device_size(self, video_width: int | None = None,
                            video_height: int | None = None) -> tuple[int, int]:
        """Query outside input locks; writer must release before applying resize."""
        try:
            wm = self._adb(["shell", "wm", "size"]).stdout
            display = self._adb(["shell", "dumpsys", "display"], check=False).stdout
            if not re.search(r"\breal\s+\d+\s*x\s*\d+", display):
                display += "\n" + self._adb(["shell", "dumpsys", "input"], check=False).stdout
            size = self.parse_device_size(wm, display, video_width, video_height)
            self.set_device_size(*size)
            return size
        except (OSError, subprocess.SubprocessError, ScrcpyControlError, ValueError) as exc:
            self.log(f"scrcpy device geometry query failed: {exc}")
            raise

    def connect(self) -> None:
        self._check_cancelled()
        if not self.server_path.exists():
            raise ScrcpyControlError(f"scrcpy server 不存在：{self.server_path}")
        if self.sock is not None or self.server_process is not None or self.forward_created:
            self.close()
        self.invalid = True
        try:
            self.refresh_device_size()
            if not self.tcp_port:
                self.tcp_port = self._pick_free_port()
            self._adb(["push", str(self.server_path), self.REMOTE_SERVER], timeout=30)
            # --no-rebind protects a forward owned by another session/process.
            self._adb(["forward", "--no-rebind", f"tcp:{self.tcp_port}", self.abstract_socket])
            self.forward_created = True
            self._check_cancelled()
            command = [
                "shell", f"CLASSPATH={self.REMOTE_SERVER}", "app_process", "/",
                "com.genymobile.scrcpy.Server", self.VERSION,
                f"scid={self.scid:08x}",
                "video=false", "audio=false", "control=true",
                "clipboard_autosync=false",
                "tunnel_forward=true", "send_dummy_byte=true",
                "send_device_meta=false", "cleanup=false", "power_on=false",
                "stay_awake=true", "log_level=warn",
            ]
            self.server_process = subprocess.Popen(
                [self.adb, "-s", self.serial, *command],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=self.env,
            )
            deadline = time.monotonic() + 8.0
            last_error = ""
            while time.monotonic() < deadline:
                self._check_cancelled()
                candidate = None
                try:
                    candidate = socket.create_connection(("127.0.0.1", self.tcp_port), timeout=0.5)
                    candidate.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                    candidate.settimeout(min(self.send_timeout, max(0.001, deadline - time.monotonic())))
                    dummy = candidate.recv(1)
                    if dummy != b"\x00":
                        raise ScrcpyControlError(f"scrcpy 握手字节异常：{dummy!r}")
                    self._check_cancelled()
                    candidate.settimeout(self.send_timeout)
                    self.sock = candidate
                    candidate = None
                    self.invalid = False
                    self.log("scrcpy control 已连接（只发触控，不含视频）")
                    return
                except (OSError, ScrcpyControlError) as exc:
                    last_error = str(exc)
                finally:
                    if candidate is not None:
                        candidate.close()
                if self.cancel_event is not None:
                    self.cancel_event.wait(0.1)
                else:
                    time.sleep(0.1)
            raise ScrcpyControlError(f"scrcpy control 连接超时：{last_error}")
        except BaseException:
            self.close()
            raise

    def _send(self, packet: bytes) -> bool:
        # Called with writer lock. sendall's persistent socket timeout bounds the
        # whole packet, including partial writes. Any error poisons the session:
        # its remote outcome is unknown and must never be retried on this stream.
        sock = self.sock
        if sock is None or self.invalid:
            return False
        try:
            sock.settimeout(self.send_timeout)
            sock.sendall(packet)
            if self.invalid or self.sock is not sock:
                raise OSError("control connection interrupted during send")
        except OSError:
            self.abort()
            raise
        return True

    def send_keycode(self, keycode: int, down: bool = True) -> bool:
        packet = struct.pack(">BBIII", self.TYPE_KEYCODE, 0 if down else 1, int(keycode), 0, 0)
        with self.lock:
            return self._send(packet)

    def send_touch(self, action: str, pointer_id: int, x: float, y: float) -> bool:
        """Send normalized *device* position, raw down=0/up=1/move=2.

        Unknown MOVE starts a pointer for compatibility. Duplicate DOWN and
        unknown UP are idempotent only on a valid, ready session.
        """
        if action not in ("down", "up", "move"):
            raise ValueError(f"unknown touch action: {action}")
        if not isinstance(pointer_id, int) or not 0 <= pointer_id < 0xFFFFFFFFFFFFFFFF:
            raise ValueError("pointer_id must be a non-reserved unsigned 64-bit integer")
        with self.lock:
            if not self.ready:
                return False
            known = pointer_id in self.active
            if action == "down" and known or action == "up" and not known:
                return True
            starting = not known and action != "up"
            if starting and len(self.active) >= self.MAX_POINTERS:
                return False
            if action == "up":
                x, y = self.positions[pointer_id]
            x, y = float(x), float(y)
            if not math.isfinite(x) or not math.isfinite(y):
                raise ValueError("touch coordinates must be finite")
            width, height = self.device_width, self.device_height
            px, py = CoordinateMapper.pixel_position(x, y, width, height)
            wire_action = self.ACTION_UP if action == "up" else self.ACTION_DOWN if starting else self.ACTION_MOVE
            packet = struct.pack(
                ">BBQiiHHHII", self.TYPE_TOUCH, wire_action, pointer_id,
                px, py, width, height, 0 if action == "up" else 0xFFFF, 0, 0,
            )
            if not self._send(packet):
                return False
            if action == "up":
                self.active.remove(pointer_id)
                self.positions.pop(pointer_id)
            else:
                if starting:
                    self.active.append(pointer_id)
                self.positions[pointer_id] = (x, y)
            return True

    def send_batch(self, events) -> bool:
        """Validate and encode ordered touch/key events before one socket write.

        Touch lifecycle changes are simulated against private copies. A malformed
        event, pointer overflow or failed write leaves the local registry intact.
        A partial write still poisons the session through _send(); never retry it.
        This is wire batching, not an atomic transaction on the Android side.
        """
        with self.lock:
            if self.sock is None or self.invalid:
                return False
            active = list(self.active)
            positions = dict(self.positions)
            packets = []
            for event in events:
                event = tuple(event)
                if len(event) == 3 and event[0] == "key":
                    _, keycode, down = event
                    packets.append(struct.pack(">BBIII", self.TYPE_KEYCODE,
                                               0 if down else 1, int(keycode), 0, 0))
                    continue
                if len(event) != 5 or event[0] != "touch":
                    raise ValueError(f"invalid batch event: {event!r}")
                _, action, pointer_id, x, y = event
                if action not in ("down", "up", "move"):
                    raise ValueError(f"unknown touch action: {action}")
                if not isinstance(pointer_id, int) or not 0 <= pointer_id < 0xFFFFFFFFFFFFFFFF:
                    raise ValueError("pointer_id must be a non-reserved unsigned 64-bit integer")
                if not self.ready:
                    return False
                known = pointer_id in active
                if action == "down" and known or action == "up" and not known:
                    continue
                starting = not known and action != "up"
                if starting and len(active) >= self.MAX_POINTERS:
                    return False
                if action == "up":
                    x, y = positions[pointer_id]
                x, y = float(x), float(y)
                if not math.isfinite(x) or not math.isfinite(y):
                    raise ValueError("touch coordinates must be finite")
                width, height = self.device_width, self.device_height
                px, py = CoordinateMapper.pixel_position(x, y, width, height)
                wire_action = self.ACTION_UP if action == "up" else self.ACTION_DOWN if starting else self.ACTION_MOVE
                packets.append(struct.pack(
                    ">BBQiiHHHII", self.TYPE_TOUCH, wire_action, pointer_id,
                    px, py, width, height, 0 if action == "up" else 0xFFFF, 0, 0,
                ))
                if action == "up":
                    active.remove(pointer_id)
                    positions.pop(pointer_id)
                else:
                    if starting:
                        active.append(pointer_id)
                    positions[pointer_id] = (x, y)
            if packets and not self._send(b"".join(packets)):
                return False
            self.active[:] = active
            self.positions.clear()
            self.positions.update(positions)
            return True

    def release_all(self) -> bool | None:
        """Writer-only release; False means a release was not sent.

        Successful completion retains the legacy None return. close deliberately
        does not call this: shutdown must never introduce a second writer.
        """
        for pointer_id in list(self.active):
            if not self.send_touch("up", pointer_id, 0.5, 0.5):
                return False

    def abort(self) -> None:
        """Interrupt a blocked writer without acquiring its lock or sending."""
        self.invalid = True
        sock = self.sock
        if sock is not None:
            try:
                sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def close(self) -> None:
        self.abort()
        sock, self.sock = self.sock, None
        if sock is not None:
            try:
                sock.close()
            except OSError:
                pass
        # shutdown above wakes a real blocked sendall before waiting for writer.
        with self.lock:
            self.active.clear()
            self.positions.clear()
        process, self.server_process = self.server_process, None
        if process is not None:
            try:
                process.terminate()
                try:
                    process.wait(timeout=1)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=1)
            except (OSError, subprocess.SubprocessError):
                pass
        if self.forward_created:
            self.forward_created = False
            try:
                # Cleanup remains possible even when GUI cancellation is set.
                subprocess.run([self.adb, "-s", self.serial, "forward", "--remove", f"tcp:{self.tcp_port}"],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                               timeout=2, env=self.env, check=False)
            except (OSError, subprocess.SubprocessError):
                pass
