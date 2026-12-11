"""Download the pinned scrcpy Windows runtime into pc-controller/tools/.

Usage:
    python fetch_tools.py
    python fetch_tools.py --version 3.3.3

The control protocol in transport.py is pinned to the server version, so the
version here must match ScrcpyControlTransport.VERSION.
"""
from __future__ import annotations

import argparse
import hashlib
import shutil
import ssl
import sys
import urllib.request
import zipfile
from pathlib import Path

TOOLS = Path(__file__).resolve().parent / "tools"


def make_ssl_context() -> ssl.SSLContext:
    """Prefer the certifi bundle, which works on Windows without system CA import."""
    try:
        import certifi
    except ImportError:
        return ssl.create_default_context()
    return ssl.create_default_context(cafile=certifi.where())

RELEASES = {
    "3.3.3": {
        "url": "https://github.com/Genymobile/scrcpy/releases/download/v3.3.3/scrcpy-win64-v3.3.3.zip",
        "zip": "scrcpy-win64-v3.3.3.zip",
        "sha256": "4b458d33d0436688c69875cd267cae6fa8be08aa3c17772edf3a940a3dc4b17e",
    },
}


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def download(url: str, target: Path) -> None:
    request = urllib.request.Request(url, headers={"User-Agent": "usb-mapper/0.1"})
    context = make_ssl_context()
    with urllib.request.urlopen(request, timeout=60, context=context) as response, target.open("wb") as out:
        shutil.copyfileobj(response, out)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--version", default="3.3.3", choices=sorted(RELEASES))
    args = parser.parse_args()
    release = RELEASES[args.version]
    TOOLS.mkdir(parents=True, exist_ok=True)
    archive = TOOLS / release["zip"]

    if archive.exists() and sha256(archive) == release["sha256"]:
        print(f"已存在并校验通过：{archive}")
    else:
        print(f"下载 {release['url']}")
        download(release["url"], archive)
        actual = sha256(archive)
        if actual != release["sha256"]:
            archive.unlink(missing_ok=True)
            print(f"SHA256 不匹配：{actual}", file=sys.stderr)
            return 1
        print(f"SHA256 校验通过：{actual}")

    with zipfile.ZipFile(archive) as bundle:
        bundle.extractall(TOOLS)
    exe = next(TOOLS.glob("**/scrcpy.exe"), None)
    server = next(TOOLS.glob("**/scrcpy-server"), None)
    print(f"scrcpy.exe    : {exe}")
    print(f"scrcpy-server : {server}")
    if not exe or not server:
        print("解压后没有找到 scrcpy.exe 或 scrcpy-server", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
