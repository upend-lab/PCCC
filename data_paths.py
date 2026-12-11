"""Select persistent application storage by testing actual filesystem writes."""
from __future__ import annotations

import os
from pathlib import Path
import tempfile
from typing import Mapping


def _check_writable(directory: Path) -> None:
    directory.mkdir(parents=True, exist_ok=True)
    # Existence/access flags do not prove that Windows ACLs allow file writes.
    with tempfile.TemporaryFile(prefix=".pccv1-write-", dir=directory) as stream:
        stream.write(b"pccv1")
        stream.flush()


def prepare_data_dir(app_dir: Path, *, frozen: bool,
                     environ: Mapping[str, str] | None = None) -> Path:
    """Prefer existing per-user storage; fall back to portable persistent data.

    An explicit override is strict so a typo does not silently load a different
    profile. Temporary directories are deliberately excluded from persistence.
    """
    env = os.environ if environ is None else environ
    configured = env.get("USBMAPPER_DATA_DIR")
    if configured:
        candidates = [Path(configured).expanduser()]
    elif frozen:
        local = Path(env["LOCALAPPDATA"]) if env.get("LOCALAPPDATA") else Path.home() / "AppData" / "Local"
        candidates = [local / "pccv1", app_dir / "user-data"]
        if env.get("APPDATA"):
            candidates.append(Path(env["APPDATA"]) / "pccv1")
    else:
        candidates = [app_dir / "user-data"]

    failures = []
    seen = set()
    for candidate in candidates:
        try:
            directory = candidate.resolve()
            if directory in seen:
                continue
            seen.add(directory)
            for path in (directory, directory / "profiles", directory / "adb-tmp"):
                _check_writable(path)
            return directory
        except OSError as exc:
            failures.append(f"{candidate}: {exc}")
    details = "\n".join(failures)
    raise OSError(
        "应用数据目录写入失败。请将整个程序文件夹解压到可写目录，"
        "或用 USBMAPPER_DATA_DIR 指定可写目录。\n" + details
    )
