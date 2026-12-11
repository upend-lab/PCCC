"""Small versioned JSON store: validate, fsync, backup, atomic replace.

The original file remains intact until the final same-directory os.replace.
A .bak is the previous validated configuration; load never silently hides corruption.
"""
from __future__ import annotations

import json
import hashlib
import os
import tempfile
import threading
import time
from pathlib import Path
from typing import Any
from collections.abc import Mapping

from mapping import compile_profile, profile_to_dict


_WRITE_LOCK = threading.RLock()
_ANY_REVISION = object()


class ProfileConflictError(ValueError):
    """An edit no longer owns the active session or the file it opened."""


def profile_revision(path: Path | str) -> str | None:
    try:
        return hashlib.sha256(Path(path).read_bytes()).hexdigest()
    except FileNotFoundError:
        return None


def load_profile(path: Path | str) -> dict[str, Any]:
    with Path(path).open("r", encoding="utf-8") as stream:
        return profile_to_dict(compile_profile(json.load(stream)))


def _stage(path: Path, payload: bytes) -> Path:
    fd, temporary = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".tmp", dir=path.parent)
    stage = Path(temporary)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(payload)
            stream.flush()
            os.fsync(stream.fileno())
        return stage
    except BaseException:
        stage.unlink(missing_ok=True)
        raise


def atomic_write_json(path: Path | str, data: Any, *, validator=None,
                      recover_corrupt: bool = False) -> Any:
    """Replace validated JSON atomically; optionally archive corrupt old bytes."""
    # Serialize revision checks and writes made by this process.
    with _WRITE_LOCK:
        return _atomic_write_json(path, data, validator=validator,
                                  recover_corrupt=recover_corrupt)


def _atomic_write_json(path: Path | str, data: Any, *, validator=None,
                       recover_corrupt: bool = False) -> Any:
    """Atomically save JSON with a previous-valid-file backup.

    Corrupt-file recovery is opt-in; strict profile saves keep the original.
    """
    path = Path(path)
    payload = (json.dumps(data, ensure_ascii=False, indent=2, allow_nan=False) + "\n").encode("utf-8")
    if validator:
        validator(data)
    path.parent.mkdir(parents=True, exist_ok=True)
    stage = backup_stage = None
    try:
        stage = _stage(path, payload)
        # Re-read the exact staged bytes, rather than trusting the in-memory object.
        staged_data = json.loads(stage.read_text(encoding="utf-8"))
        if validator:
            validator(staged_data)
        if path.exists():
            old_payload = path.read_bytes()
            try:
                old_data = json.loads(old_payload.decode("utf-8"))
                if validator:
                    validator(old_data)
            except ValueError:
                if not recover_corrupt:
                    raise
                # Preserve the exact broken bytes without overwriting the last
                # valid .bak. Failure to archive must prevent replacement.
                backup = path.with_name(f"{path.name}.corrupt-{time.time_ns()}")
            else:
                backup = path.with_name(path.name + ".bak")
            backup_stage = _stage(backup, old_payload)
            os.replace(backup_stage, backup)
            backup_stage = None
        os.replace(stage, path)
        stage = None
        # POSIX directory fsync makes the rename durable; Windows atomic replace
        # is used without opening a directory descriptor (unsupported there).
        if os.name != "nt":
            directory = os.open(path.parent, os.O_RDONLY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        return staged_data
    finally:
        for temporary in (stage, backup_stage):
            if temporary is not None:
                temporary.unlink(missing_ok=True)


def save_profile(path: Path | str, profile: Mapping[str, Any], *,
                 expected_revision=_ANY_REVISION) -> dict[str, Any]:
    """Validate/migrate first; preserve the target through any pre-replace error."""
    compiled = profile_to_dict(compile_profile(profile))
    with _WRITE_LOCK:
        if expected_revision is not _ANY_REVISION and profile_revision(path) != expected_revision:
            raise ProfileConflictError("配置文件已被其他编辑修改，请重新打开后编辑，避免覆盖新内容")
        return atomic_write_json(path, compiled, validator=compile_profile)
