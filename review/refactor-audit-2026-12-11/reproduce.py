"""Offline audit reproductions. No GUI, hooks, ADB or real user-data writes."""
from pathlib import Path
from types import SimpleNamespace
import ctypes
import json
import sys
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from controller import App, KBDLLHOOKSTRUCT, Mapper, WM_KEYDOWN, WM_KEYUP
from editor import KeyEditor
from mapping import load_profile, profile_to_dict
from profile_store import atomic_write_json


def stale_editor(directory):
    path = directory / "profile.json"
    source = load_profile(ROOT / "profiles" / "default.json")
    old = profile_to_dict(source)
    new = profile_to_dict(source)
    old["name"], new["name"] = "old-editor", "new-editor"
    app = SimpleNamespace(
        _closing=False, _busy=False, profile_path=path,
        _profile_generation=0, _profile_session=2, log=print,
    )
    app._profile_session_current = lambda session: App._profile_session_current(app, session)
    old_session = (path.resolve(), 0, 1)
    applied = []
    app._activate_profile = lambda profile, path: applied.append(profile["name"])
    newer = SimpleNamespace(profile_path=path, profile=new, on_save=None, destroy=lambda: None)
    older = SimpleNamespace(
        profile_path=path, profile=old, destroy=lambda: None,
        on_save=lambda saved: App._apply_profile_session(app, old_session, saved, "saved"),
    )
    KeyEditor.save(newer)
    KeyEditor.save(older)
    assert json.loads(path.read_text(encoding="utf-8"))["name"] == "old-editor"
    assert not applied
    print("CONFIRMED: superseded editor overwrites newer disk content before session rejection")


def keyboard_pairing():
    mapper = Mapper.__new__(Mapper)
    mapper._input_lock = threading.RLock()
    mapper._input_initializing = False
    mapper._physical_keys = set()
    mapper._captured_keys = set()
    mapper._captured_mouse = set()
    mapper._mod_ctrl = mapper._mod_alt = False
    mapper.trace_keys = False
    mapper.capture_input = True
    mapper.finger_mode = False
    mapper._call_next = lambda *args: 77
    mapper.keyboard_hook = None
    mapper._is_finger_hotkey = lambda vk: False
    mapper._map_key = lambda *args: True
    mapper._log_key_event = lambda *args: None
    mapper.mapping = SimpleNamespace(resolve_key=lambda name: name, release_all=lambda: None)
    mapper._sync_input_gate = lambda: True
    event = KBDLLHOOKSTRUCT(vkCode=ord("W"))
    down = mapper._keyboard_event(0, WM_KEYDOWN, ctypes.addressof(event))
    mapper._request_mouse_capture = lambda capture: None
    mapper._mapping_call = lambda operation: operation()
    mapper.scheduler = SimpleNamespace(discard_moves=lambda: None, release_all=lambda **kw: None)
    mapper._release_inputs()  # same release used by focus loss / Ctrl / Alt
    mapper._sync_input_gate = lambda: False
    up = mapper._keyboard_event(0, WM_KEYUP, ctypes.addressof(event))
    assert (down, up) == (1, 77)
    print("CONFIRMED: captured keyboard DOWN swallowed, UP forwarded after focus release")


def corrupt_settings(directory):
    path = directory / "settings.json"
    path.write_text('{"video":', encoding="utf-8")
    try:
        atomic_write_json(path, {"video": {"max_fps": 60}})
    except json.JSONDecodeError:
        assert path.read_text(encoding="utf-8") == '{"video":'
        print("CONFIRMED: corrupt settings prevent saving valid replacement settings")
    else:
        raise AssertionError("expected existing-file decoding failure")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="pccv1-audit-") as temporary:
        directory = Path(temporary)
        stale_editor(directory)
        keyboard_pairing()
        corrupt_settings(directory)
