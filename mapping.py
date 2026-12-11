from __future__ import annotations

import math
import random
import threading
import time
from collections.abc import Mapping
from pathlib import Path
from types import MappingProxyType
from typing import Any, Callable

from touch_jitter import SmoothJitter
from touch_motion import TouchMotion, TouchTransition

EMIT_ACTIONS = {"down", "move", "up"}
BINDING_KINDS = {"tap", "hold", "joystick"}
SCHEMA = "pc-controller.profile"
SCHEMA_VERSION = 1
KEY_NAMES = set("ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789") | {
    "BACKSPACE", "TAB", "ENTER", "SHIFT", "CTRL", "ALT", "ESC", "SPACE",
    "PAGEUP", "PAGEDOWN", "END", "HOME", "LEFT", "UP", "RIGHT", "DOWN",
    "INSERT", "DELETE", "LSHIFT", "RSHIFT", "LCTRL", "RCTRL", "LALT", "RALT",
    "MOUSE_LEFT", "MOUSE_RIGHT", "MOUSE_MIDDLE", "MOUSE_4", "MOUSE_5",
    "CAPSLOCK", "MOUSE_WHEEL_UP", "MOUSE_WHEEL_DOWN",
} | {f"F{i}" for i in range(1, 25)}
RESERVED_KEYS = {"ESC", "F12", "INSERT", "DELETE", "CTRL", "ALT", "LCTRL", "RCTRL", "LALT", "RALT"}
KEY_ALIASES = {"RETURN": "ENTER", "ESCAPE": "ESC", "CONTROL": "CTRL", "SHIFT_L": "LSHIFT", "SHIFT_R": "RSHIFT", "CONTROL_L": "LCTRL", "CONTROL_R": "RCTRL", "ALT_L": "LALT", "ALT_R": "RALT", "PRIOR": "PAGEUP", "NEXT": "PAGEDOWN", "CAPS_LOCK": "CAPSLOCK", "CAPITAL": "CAPSLOCK"}
SIDE_GENERIC = {"LSHIFT": "SHIFT", "RSHIFT": "SHIFT", "LCTRL": "CTRL", "RCTRL": "CTRL", "LALT": "ALT", "RALT": "ALT"}


class ProfileError(ValueError):
    pass


def normalize_key(name: str) -> str:
    if not isinstance(name, str):
        raise ProfileError("键名必须是字符串")
    key = name.strip().upper()
    key = KEY_ALIASES.get(key, key)
    if key not in KEY_NAMES:
        raise ProfileError(f"未知键名：{name}")
    return key


def profile_to_dict(value: Any) -> Any:
    """Make an editable JSON-compatible copy, including a compiled snapshot."""
    if isinstance(value, Mapping):
        return {key: profile_to_dict(item) for key, item in value.items()}
    if isinstance(value, (tuple, list)):
        return [profile_to_dict(item) for item in value]
    return value


def _freeze(value: Any) -> Any:
    if isinstance(value, dict):
        return MappingProxyType({key: _freeze(item) for key, item in value.items()})
    if isinstance(value, list):
        return tuple(_freeze(item) for item in value)
    return value


def _number(value: Any, name: str, minimum: float = 0.0, maximum: float = 1.0) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(float(value)):
        raise ProfileError(f"{name} 必须是有限数字")
    value = float(value)
    if not minimum <= value <= maximum:
        raise ProfileError(f"{name} 必须位于 {minimum}..{maximum}")
    return value


def _pair(value: Any, name: str) -> tuple[float, float]:
    if not isinstance(value, (tuple, list)) or len(value) != 2:
        raise ProfileError(f"{name} 必须是 [x,y]")
    return _number(value[0], name + ".x"), _number(value[1], name + ".y")


def _key_conflicts(a: str, b: str) -> bool:
    return a == b or SIDE_GENERIC.get(a) == b or SIDE_GENERIC.get(b) == a


def compile_profile(profile: Mapping[str, Any]) -> Mapping[str, Any]:
    """Validate/migrate version 0 or 1 and return a detached, deeply frozen snapshot.

    A top-level joystick {center, radius: [rx,ry], keys: {up,left,down,right},
    opposite: cancel|last} is accepted and expanded to backwards-compatible bindings.
    Runtime keeps exact side bindings ahead of generic modifier aliases.
    """
    if not isinstance(profile, Mapping):
        raise ProfileError("profile 必须是 JSON 对象")
    result = profile_to_dict(profile)
    version = result.get("version", 0)
    if type(version) is not int or version not in (0, SCHEMA_VERSION):
        raise ProfileError(f"不支持的配置 version：{version}")
    if result.get("schema", SCHEMA) != SCHEMA:
        raise ProfileError("配置 schema 不匹配")
    result.update(schema=SCHEMA, version=SCHEMA_VERSION)
    try:
        result['touch_motion'] = TouchMotion.from_dict(result.get('touch_motion', {})).to_dict()
    except ValueError as exc:
        raise ProfileError(str(exc)) from exc
    if "name" in result and not isinstance(result["name"], str):
        raise ProfileError("name 必须是字符串")
    if "screen" in result and not isinstance(result["screen"], dict):
        raise ProfileError("screen 必须是对象")
    bindings = result.get("bindings", {})
    if not isinstance(bindings, dict):
        raise ProfileError("bindings 必须是对象")
    normalized = {}
    for key, binding in bindings.items():
        key = normalize_key(key)
        if key in normalized:
            raise ProfileError(f"重复键名：{key}")
        normalized[key] = binding
    group = result.pop("joystick", None)
    if group is not None:
        if not isinstance(group, dict) or not isinstance(group.get("keys"), dict):
            raise ProfileError("joystick 必须包含 keys 对象")
        cx, cy = _pair(group.get("center"), "joystick.center")
        rx, ry = _pair(group.get("radius"), "joystick.radius")
        if not rx > 0 or not ry > 0:
            raise ProfileError("joystick.radius 必须是正数")
        for direction, (vx, vy) in {"up": (0, -1), "left": (-1, 0), "down": (0, 1), "right": (1, 0)}.items():
            if direction not in group["keys"]:
                raise ProfileError(f"joystick.keys 缺少 {direction}")
            key = normalize_key(group["keys"][direction])
            if key in normalized:
                raise ProfileError(f"joystick 与 bindings 键名冲突：{key}")
            normalized[key] = {"kind": "joystick", "x": cx, "y": cy, "to_x": cx + vx * rx, "to_y": cy + vy * ry}
        if len(set(group["keys"].values())) != 4:
            raise ProfileError("joystick 方向键必须各不相同")
        result["joystick_options"] = dict(result.get("joystick_options", {}))
        result["joystick_options"]["opposite"] = group.get("opposite", "cancel")
    if not normalized:
        raise ProfileError("profile 必须包含非空 bindings 或 joystick 对象")
    result["bindings"] = normalized
    hotkeys = result.get("hotkeys", {})
    if not isinstance(hotkeys, dict) or set(hotkeys) - {"finger_toggle"}:
        raise ProfileError("hotkeys 仅支持 finger_toggle")
    toggle = normalize_key(hotkeys.get("finger_toggle", "F5"))
    if toggle in RESERVED_KEYS or toggle.startswith("MOUSE_"):
        raise ProfileError("finger_toggle 必须使用非保留键盘按键")
    result["hotkeys"] = {"finger_toggle": toggle}
    centers = set()
    for key, binding in normalized.items():
        if key in RESERVED_KEYS:
            raise ProfileError(f"{key} 是系统保留键；返回/菜单映射请使用 F4 等普通键")
        if _key_conflicts(key, toggle):
            raise ProfileError(f"{key} 与 finger_toggle 热键冲突")
        if not isinstance(binding, dict):
            raise ProfileError(f"{key} 的绑定必须是对象")
        kind = binding.get("kind", "tap")
        if not isinstance(kind, str) or kind not in BINDING_KINDS:
            raise ProfileError(f"{key} 的 kind 不支持：{kind}")
        binding["kind"] = kind
        _number(binding.get("x"), f"{key}.x")
        _number(binding.get("y"), f"{key}.y")
        if kind == "joystick":
            _number(binding.get("to_x"), f"{key}.to_x")
            _number(binding.get("to_y"), f"{key}.to_y")
            if binding["x"] == binding["to_x"] and binding["y"] == binding["to_y"]:
                raise ProfileError(f"{key} 摇杆方向位移必须大于零")
            centers.add((binding["x"], binding["y"]))
        for field, low, high in (("jitter", 0, 0.2), ("jitter_hz", 1, 60)):
            if field in binding:
                _number(binding[field], f"{key}.{field}", low, high)
        if 'tap_ms' in binding:
            _number(binding['tap_ms'], f'{key}.tap_ms', 0, 250)
    if len(centers) > 1:
        raise ProfileError("旧格式摇杆方向中心不一致，请先统一四方向中心")
    options = result.get("joystick_options", {})
    if not isinstance(options, dict) or options.get("opposite", "cancel") not in ("cancel", "last"):
        raise ProfileError("joystick_options.opposite 必须是 cancel 或 last")
    compiled_options = {"opposite": options.get("opposite", "cancel")}
    sprint = options.get("auto_sprint")
    if sprint is not None:
        if not isinstance(sprint, dict):
            raise ProfileError("joystick_options.auto_sprint 必须是对象")
        key = normalize_key(sprint.get("key", "W"))
        binding = normalized.get(key)
        if not binding or binding["kind"] != "joystick" or binding["to_y"] >= binding["y"]:
            raise ProfileError("自动奔跑键必须绑定向前的摇杆方向")
        forward_full = sprint.get("forward_full", False)
        if type(forward_full) is not bool:
            raise ProfileError("auto_sprint.forward_full 必须是布尔值")
        compiled_options["auto_sprint"] = {
            "key": key,
            "delay": _number(sprint.get("delay", 2.), "auto_sprint.delay", 0, 30),
            "extra_y": _number(sprint.get("extra_y", .06), "auto_sprint.extra_y", 0, .5),
            "ramp": _number(sprint.get("ramp", .15), "auto_sprint.ramp", .01, 2),
            "forward_full": forward_full,
        }
    modifier_keys = []
    for option, default_key, default_scale, maximum in (
        ("radius_modifier", "LSHIFT", 1.8, 5),
        ("walk_modifier", "RSHIFT", .4, 1),
    ):
        modifier = options.get(option)
        if modifier is None:
            continue
        if not isinstance(modifier, dict) or not centers:
            raise ProfileError(f"{option} 必须是对象且配置中须有摇杆")
        key = normalize_key(modifier.get("key", default_key))
        if key in RESERVED_KEYS or key.startswith("MOUSE_") or _key_conflicts(key, toggle):
            raise ProfileError("半径修饰键必须使用非保留键盘按键")
        if any(_key_conflicts(key, other) for other in (*normalized, *modifier_keys)):
            raise ProfileError("半径修饰键与已有按键冲突，请选择空闲按键")
        compiled_options[option] = {
            "key": key,
            "scale": _number(modifier.get("scale", default_scale), option + ".scale", .1, maximum),
        }
        modifier_keys.append(key)
    result["joystick_options"] = compiled_options
    mouse = result.get("mouse", {})
    if not isinstance(mouse, dict):
        raise ProfileError("mouse 必须是对象")
    ox, oy = _pair(mouse.get("origin", [0.50, 0.45]), "mouse.origin")
    bounds = mouse.get("bounds", [0.04, 0.12, 0.96, 0.88])
    if not isinstance(bounds, (list, tuple)) or len(bounds) != 4:
        raise ProfileError("mouse.bounds 必须是 [left,top,right,bottom]")
    left, top, right, bottom = [_number(v, f"mouse.bounds[{i}]") for i, v in enumerate(bounds)]
    margin = _number(mouse.get("edge_margin", 0), "mouse.edge_margin", 0, 0.49)
    if not left + margin < ox < right - margin or not top + margin < oy < bottom - margin:
        raise ProfileError("mouse.origin 必须严格位于有效 bounds（含 edge_margin）内部")
    for name in ("sensitivity", "sensitivity_x", "sensitivity_y"):
        if name in mouse or name == "sensitivity":
            _number(mouse.get(name, 0.0003), f"mouse.{name}", 1e-12, 1)
    for name in ("look", "look_lock", "pointer_click", "invert_x", "invert_y"):
        if name in mouse and type(mouse[name]) is not bool:
            raise ProfileError(f"mouse.{name} 必须是布尔值")
    from sensitivity import ALIGNMENT_KEY, active_alignment
    if ALIGNMENT_KEY in mouse:
        try:
            alignment = active_alignment(mouse)
        except ValueError as exc:
            raise ProfileError(str(exc)) from exc
        if alignment is None:
            mouse.pop(ALIGNMENT_KEY)
        else:
            mouse[ALIGNMENT_KEY] = alignment.to_dict()
    mouse.update(origin=[ox, oy], bounds=[left, top, right, bottom])
    result["mouse"] = mouse
    return _freeze(result)


def validate_profile(profile: Mapping[str, Any]) -> Mapping[str, Any]:
    compile_profile(profile)
    return profile


def load_profile(path: Path) -> dict[str, Any]:
    from profile_store import load_profile as load
    return load(path)


class MappingEngine:
    """All input touches share one registry; callbacks enqueue synchronously.

    pressed contains resolved logical binding names; _physical_keys tracks side keys.
    A callback returning False or raising is a failed enqueue, not a committed touch.
    """
    JOYSTICK_ID = 0
    LOOK_ID = 1
    MAX_LOOK_SEGMENTS = 32

    def __init__(self, profile: Mapping[str, Any], emit: Callable[[str, int, float, float], Any], *, clock=None):
        self.profile = compile_profile(profile)
        self.emit = emit
        self.clock = clock if clock is not None else time.monotonic
        self.motion = TouchMotion.from_dict(self.profile['touch_motion'])
        self.tap_state: dict[Any, tuple[int, float]] = {}
        self._joystick_motion = None
        self._look_ready_at = 0.
        self._look_last_input = 0.
        self.lock = threading.RLock()
        self.pressed: set[str] = set()
        self._physical_keys: dict[str, str] = {}
        self._press_order: dict[str, int] = {}
        self._order = 0
        self._sprint_started: float | None = None
        self._sprint_amount = 0.
        self.hold_ids: dict[str, int] = {}
        self.hold_state: dict[str, dict[str, Any]] = {}
        self.active_ids: set[int] = set()
        self.touches: dict[int, tuple[float, float]] = {}
        self.next_id = 2
        self.joystick_keys = tuple(sorted(key for key, value in self.profile["bindings"].items() if value["kind"] == "joystick"))
        self.look_active = False
        self.look_x, self.look_y = self._look_origin()
        self._look_pending = (0.0, 0.0)

    def _look_origin(self) -> tuple[float, float]:
        return tuple(self.profile["mouse"]["origin"])

    def resolve_key(self, name: str) -> str | None:
        try:
            name = normalize_key(name)
        except ProfileError:
            return None
        bindings = self.profile["bindings"]
        options = self.profile["joystick_options"]
        modifier_keys = {options[name]["key"] for name in ("radius_modifier", "walk_modifier") if name in options}
        if name in bindings or name in modifier_keys:
            return name
        generic = SIDE_GENERIC.get(name)
        return generic if generic in bindings or generic in modifier_keys else None

    def touch(self, action: str, pointer_id: int, x: float, y: float) -> None:
        """Public lifecycle entry for mapped, click and controller finger (99) input."""
        if action not in EMIT_ACTIONS:
            raise ValueError(action)
        if type(pointer_id) is not int or pointer_id < 0:
            raise ValueError("pointer_id must be a non-negative integer")
        if not math.isfinite(x) or not math.isfinite(y):
            raise ValueError("touch coordinates must be finite")
        with self.lock:
            if action == "down" and pointer_id in self.active_ids:
                return
            if action != "down" and pointer_id not in self.active_ids:
                return
            x, y = max(0., min(1., x)), max(0., min(1., y))
            if self.emit(action, pointer_id, x, y) is False:
                raise RuntimeError("touch enqueue failed")
            if action == "up":
                self.active_ids.discard(pointer_id)
                self.touches.pop(pointer_id, None)
            else:
                self.active_ids.add(pointer_id)
                self.touches[pointer_id] = (x, y)
            if pointer_id == self.LOOK_ID:
                self.look_active = action != "up"
                self.look_x, self.look_y = x, y

    _emit = touch

    def _alloc_id(self) -> int:
        # Keep room for look/joystick within Android's ten contacts. Retire an
        # older short tap before admitting another mapped button.
        if len(self.active_ids) >= 8 and self.tap_state:
            token = min(self.tap_state, key=lambda key: self.tap_state[key][1])
            pointer_id, _ = self.tap_state[token]
            self.touch('up', pointer_id, *self.touches[pointer_id])
            self.tap_state.pop(token)
        for _ in range(62):
            candidate = self.next_id
            self.next_id = 2 + ((self.next_id - 1) % 62)
            if candidate not in self.active_ids:
                return candidate
        raise RuntimeError("映射同时按下的按钮超过 62 个")

    def key(self, name: str, down: bool) -> None:
        try:
            physical = normalize_key(name)
        except ProfileError:
            return
        with self.lock:
            name = self.resolve_key(physical)
            if name is None:
                return
            if down:
                if physical in self._physical_keys:
                    return
                self._physical_keys[physical] = name
                if name in self.pressed:
                    return
                self.pressed.add(name)
                self._order += 1
                self._press_order[name] = self._order
            else:
                if physical not in self._physical_keys:
                    return
                self._physical_keys.pop(physical)
                if name in self._physical_keys.values():
                    return
                self.pressed.discard(name)
                self._press_order.pop(name, None)
            options = self.profile["joystick_options"]
            if any(options.get(option, {}).get("key") == name for option in ("radius_modifier", "walk_modifier")):
                self._update_joystick()
                return
            binding = self.profile["bindings"][name]
            kind = binding["kind"]
            if kind == "tap" and down:
                tx, ty = self._jittered(binding)
                self.tap(tx, ty, token=name, duration_ms=binding.get('tap_ms', self.motion.tap_ms))
            elif kind == "hold":
                if down:
                    pointer_id = self._alloc_id()
                    tx, ty = self._jittered(binding)
                    self.touch("down", pointer_id, tx, ty)
                    self.hold_ids[name] = pointer_id
                    amount = binding.get("jitter", 0.)
                    now = self.clock()
                    self.hold_state[name] = {
                        "id": pointer_id, "x": tx, "y": ty,
                        "motion": SmoothJitter(tx, ty, amount,
                                               binding.get("jitter_hz", 8.), now) if amount > 0 else None,
                        "last_emit": now,
                    }
                else:
                    pointer_id = self.hold_ids.pop(name, None)
                    self.hold_state.pop(name, None)
                    if pointer_id is not None:
                        self.touch("up", pointer_id, *self.touches.get(pointer_id, (binding["x"], binding["y"])))
            elif kind == "joystick":
                sprint = self.profile["joystick_options"].get("auto_sprint")
                if sprint and name == sprint["key"]:
                    self._sprint_started = self.clock() if down else None
                    self._sprint_amount = 0.
                self._update_joystick()

    def _jittered(self, binding: Mapping[str, Any]) -> tuple[float, float]:
        amount = binding.get("jitter", 0.)
        # Reduce spread at edges rather than clipping many samples onto an edge.
        return tuple(value + random.triangular(-min(amount, value, 1-value),
                                                min(amount, value, 1-value), 0.)
                     for value in (binding['x'], binding['y']))

    def tap(self, x, y, *, token='pointer', duration_ms=None):
        """Immediate DOWN and tick-driven UP; no sleeping on input threads."""
        duration = self.motion.tap_ms if duration_ms is None else _number(duration_ms, 'tap_ms', 0, 250)
        with self.lock:
            previous = self.tap_state.get(token)
            if previous:
                pointer_id, _ = previous
                self.touch('up', pointer_id, *self.touches.get(pointer_id, (x, y)))
                self.tap_state.pop(token)
            pointer_id = self._alloc_id()
            self.touch('down', pointer_id, x, y)
            if duration:
                self.tap_state[token] = (pointer_id, self.clock() + duration / 1000.)
            else:
                self.touch('up', pointer_id, x, y)

    def _update_joystick(self, now: float | None = None, *, only_changed: bool = False) -> None:
        now = self.clock() if now is None else now
        if not self.joystick_keys:
            return
        bindings = self.profile["bindings"]
        center = bindings[self.joystick_keys[0]]
        cx, cy = center["x"], center["y"]
        active = [key for key in self.joystick_keys if key in self.pressed]
        if not active:
            self._sprint_started = None
            self._sprint_amount = 0.
            self.touch("up", self.JOYSTICK_ID, *self.touches.get(self.JOYSTICK_ID, (cx, cy)))
            self._joystick_motion = None
            return
        rx = max(abs(bindings[k]["to_x"] - cx) for k in self.joystick_keys) or max(abs(bindings[k]["to_y"] - cy) for k in self.joystick_keys)
        ry = max(abs(bindings[k]["to_y"] - cy) for k in self.joystick_keys) or rx
        vectors = [(key, (bindings[key]["to_x"] - cx) / rx, (bindings[key]["to_y"] - cy) / ry) for key in active]
        if self.profile["joystick_options"]["opposite"] == "last":
            def axis(index):
                candidates = [v for v in vectors if abs(v[index]) > 1e-12]
                return max(candidates, key=lambda v: self._press_order[v[0]])[index] if candidates else 0.
            vx, vy = axis(1), axis(2)
        else:
            vx, vy = sum(v[1] for v in vectors), sum(v[2] for v in vectors)
        length = max(1., math.hypot(vx, vy))
        options = self.profile["joystick_options"]
        modifier = options.get("radius_modifier")
        walk = options.get("walk_modifier")
        walking = bool(walk and walk["key"] in self.pressed)
        scale = walk["scale"] if walking else modifier["scale"] if modifier and modifier["key"] in self.pressed else 1.
        sprint = options.get("auto_sprint")
        if sprint:
            eligible = sprint["key"] in self.pressed and vy < -1e-12 and not walking and scale >= 1.
            if not eligible:
                # A cancelled/backward or slow-walk direction must earn a fresh delay.
                self._sprint_started = None
                self._sprint_amount = 0.
            else:
                current = now
                if self._sprint_started is None:
                    self._sprint_started = current
                progress = max(0., min(1., (current - self._sprint_started - sprint["delay"]) / sprint["ramp"]))
                boost = sprint["extra_y"]
                if sprint["forward_full"]:
                    # Keep the same forward reach as W even after adding A/D.
                    boost += max(0., ry * scale * (1. - abs(vy) / length))
                self._sprint_amount = boost * progress * progress * (3. - 2. * progress)
        target = (max(0., min(1., cx + rx * vx / length * scale)),
                  max(0., min(1., cy + ry * vy / length * scale - self._sprint_amount)))
        if self.JOYSTICK_ID not in self.active_ids:
            self.touch("down", self.JOYSTICK_ID, cx, cy)
        if self._joystick_motion is None:
            self._joystick_motion = TouchTransition((cx, cy), now)
        target = self._joystick_motion.move_to(target, now, self.motion.joystick_ms / 1000.)
        if not only_changed or self.touches.get(self.JOYSTICK_ID) != target:
            self.touch("move", self.JOYSTICK_ID, *target)

    def reset_look(self) -> None:
        with self.lock:
            self.touch("up", self.LOOK_ID, *self.touches.get(self.LOOK_ID, (self.look_x, self.look_y)))
            self.look_active = False
            self.look_x, self.look_y = self._look_origin()
            self._look_pending = (0., 0.)
            self._look_ready_at = 0.

    def mouse(self, dx: float, dy: float) -> None:
        if not math.isfinite(dx) or not math.isfinite(dy):
            raise ValueError("mouse delta must be finite")
        with self.lock:
            mouse = self.profile["mouse"]
            if mouse.get("look", True) is False:
                return
            sx = mouse.get("sensitivity_x", mouse.get("sensitivity", .0003))
            sy = mouse.get("sensitivity_y", mouse.get("sensitivity", .0003))
            vx = dx * sx * (-1 if mouse.get("invert_x", False) else 1)
            vy = dy * sy * (-1 if mouse.get("invert_y", False) else 1)
            self._look_pending = self._look_pending[0] + vx, self._look_pending[1] + vy
            self._look_last_input = self.clock()
            self._drain_look()

    def _drain_look(self, now=None) -> None:
        now = self.clock() if now is None else now
        if now < self._look_ready_at:
            return
        vx, vy = self._look_pending
        mouse = self.profile["mouse"]
        left, top, right, bottom = mouse["bounds"]
        margin = mouse.get("edge_margin", 0.)
        left, top, right, bottom = left + margin, top + margin, right - margin, bottom - margin
        ox, oy = self._look_origin()
        for _ in range(self.MAX_LOOK_SEGMENTS):
            if max(abs(vx), abs(vy)) < 1e-14:
                vx = vy = 0.
                break
            if not self.look_active:
                # Initialize before computing a target, including the first input after pause.
                self.touch("down", self.LOOK_ID, ox, oy)
            x, y = self.look_x, self.look_y
            fraction = 1.
            if vx > 0:
                fraction = min(fraction, (right - x) / vx)
            elif vx < 0:
                fraction = min(fraction, (left - x) / vx)
            if vy > 0:
                fraction = min(fraction, (bottom - y) / vy)
            elif vy < 0:
                fraction = min(fraction, (top - y) / vy)
            fraction = max(0., min(1., fraction))
            self.touch("move", self.LOOK_ID, x + vx * fraction, y + vy * fraction)
            vx, vy = vx * (1. - fraction), vy * (1. - fraction)
            if fraction < 1.:
                self.touch("up", self.LOOK_ID, self.look_x, self.look_y)
                if self.motion.look_lift_ms:
                    self._look_ready_at = now + self.motion.look_lift_ms / 1000.
                    break
            else:
                break
        self._look_pending = vx, vy

    def tick(self, now: float | None = None) -> None:
        current = self.clock() if now is None else now
        if not math.isfinite(current):
            raise ValueError("tick time must be finite")
        with self.lock:
            for token, (pointer_id, deadline) in list(self.tap_state.items()):
                if current >= deadline:
                    self.touch('up', pointer_id, *self.touches[pointer_id])
                    self.tap_state.pop(token)
            if self._look_pending != (0., 0.):
                self._drain_look(current)
            if (self.look_active and self._look_pending == (0., 0.) and self.motion.look_idle_ms
                    and current - self._look_last_input >= self.motion.look_idle_ms / 1000.):
                self.reset_look()
            if self.pressed.intersection(self.joystick_keys) or self.JOYSTICK_ID in self.active_ids:
                self._update_joystick(current, only_changed=True)
            for state in list(self.hold_state.values()):
                motion = state["motion"]
                if motion is None:
                    continue
                dx, dy = motion.sample(current)
                if current - state["last_emit"] < 1. / 60. - 1e-9:
                    continue
                position = (state["x"] + dx, state["y"] + dy)
                previous = self.touches.get(state["id"])
                if previous is None or max(abs(a - b) for a, b in zip(position, previous)) < 1e-12:
                    continue
                self.touch("move", state["id"], *position)
                state["last_emit"] = current

    def release_all(self) -> None:
        with self.lock:
            error = None
            for pointer_id, position in list(sorted(self.touches.items())):
                try:
                    self.touch("up", pointer_id, *position)
                except Exception as exc:
                    error = error or exc
            self.pressed.clear()
            self._physical_keys.clear()
            self._press_order.clear()
            self._sprint_started = None
            self._sprint_amount = 0.
            self.hold_ids.clear()
            self.hold_state.clear()
            self.tap_state.clear()
            self._joystick_motion = None
            self._look_ready_at = 0.
            self.look_active = self.LOOK_ID in self.active_ids
            if not self.look_active:
                self.look_x, self.look_y = self._look_origin()
            self._look_pending = (0., 0.)
            if error is not None:
                raise error
