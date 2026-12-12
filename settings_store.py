"""Thread-safe settings persistence with explicit corrupt-file preservation."""
import json
from pathlib import Path
import threading

from profile_store import atomic_write_json
from video_settings import VideoSettings


def validate_settings(value):
    if not isinstance(value, dict):
        raise ValueError("设置必须是 JSON 对象")
    if value.get("serial") is not None and not isinstance(value["serial"], str):
        raise ValueError("设备序列号必须是字符串")
    VideoSettings.from_dict(value.get("video", {}))


class SettingsStore:
    def __init__(self, path: Path):
        self.path = path
        self._values = {}
        self._lock = threading.RLock()

    def load(self) -> dict:
        with self._lock:
            try:
                values = json.loads(self.path.read_text(encoding="utf-8"))
            except FileNotFoundError:
                values = {}
            validate_settings(values)
            self._values = values
            return dict(values)

    def update(self, **changes) -> None:
        with self._lock:
            candidate = {**self._values, **changes}
            saved = atomic_write_json(self.path, candidate, validator=validate_settings,
                                      recover_corrupt=True)
            self._values = saved
