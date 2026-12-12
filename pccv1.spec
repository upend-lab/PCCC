# -*- mode: python ; coding: utf-8 -*-
from pathlib import Path

root = Path(SPECPATH)
build_dir = root / '.build'
icon_path = build_dir / 'pccv1.ico'
version_path = build_dir / 'version_info.txt'

EXCLUDES = [
    # Third-party data-science / test / win32 packages that may exist in the build env
    'pytest', 'numpy', 'scipy', 'pandas', 'matplotlib', 'IPython',
    'win32api', 'win32con', 'win32gui', 'win32com', 'win32process', 'win32event',
    'pywintypes', 'pythoncom',
    # Unused Pillow extensions & image plugins (editor only needs PNG/JPEG/BMP + ImageTk)
    'PIL._avif', 'PIL.AvifImagePlugin',
    'PIL._imagingft', 'PIL.ImageFont', 'PIL.ImageDraw',
    'PIL._webp', 'PIL.WebPImagePlugin',
    'PIL._imagingcms', 'PIL.ImageCms',
    'PIL._imagingmath', 'PIL.ImageMath',
    'PIL._imagingmorph', 'PIL.ImageMorph',
    'PIL.ImageQt', 'PIL.ImageShow', 'PIL.ImageGrab', 'PIL.ImageWin',
    'PIL.PdfParser', 'PIL.PSDraw',
    # OpenSSL / network / XML / compression / dev stdlib unused at runtime
    # (hashlib/secrets fall back to built-in _sha2/_md5/_blake2 inside python3xx.dll)
    'ssl', '_ssl', '_hashlib',
    'lzma', '_lzma', 'bz2', '_bz2', 'gzip', 'tarfile',
    'xml', 'xmlrpc', 'pyexpat', '_elementtree',
    'sqlite3', '_sqlite3', 'dbm',
    'email', 'http', 'urllib', 'ftplib', 'smtplib', 'imaplib', 'poplib', 'html', 'wsgiref',
    'unittest', 'doctest', 'pydoc', 'pdb', 'bdb', 'cProfile', 'profile', 'pstats', 'trace',
    'idlelib', 'turtle', 'turtledemo', 'tkinter.test',
    'distutils', 'setuptools', 'pkg_resources', 'pip', 'ensurepip', 'venv',
    'multiprocessing', 'asyncio', 'concurrent',
]

a = Analysis(
    [str(root / 'controller.py')],
    pathex=[str(root)],
    binaries=[],
    datas=[],
    hiddenimports=[
        'editor',
        'PIL.ImageTk',
        'PIL.PngImagePlugin',
        'PIL.JpegImagePlugin',
        'PIL.BmpImagePlugin',
    ],
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=EXCLUDES,
    optimize=2,
    noarchive=False,
)

# Drop unused DLLs/extensions and Windows 7/8 UCRT forwarders (Windows 10/11 ships UCRT natively).
_DROP_BINARY_PREFIXES = (
    'libcrypto', 'libssl', 'libexpat', 'liblzma', 'libbz2',
    'api-ms-win-', 'ucrtbase.dll',
)
_DROP_PIL_PREFIXES = (
    '_avif', '_webp', '_imagingcms', '_imagingmath', '_imagingmorph', '_imagingft',
)


def _keep_binary(entry) -> bool:
    dest = entry[0].replace('\\', '/').lower()
    name = dest.rsplit('/', 1)[-1]
    if name.startswith(_DROP_BINARY_PREFIXES):
        return False
    if dest.startswith('pil/') and name.startswith(_DROP_PIL_PREFIXES):
        return False
    return True


def _keep_data(entry) -> bool:
    dest = entry[0].replace('\\', '/').lower()
    if dest.startswith(('_tcl_data/tzdata/', '_tcl_data/http1.0/', '_tk_data/images/', '_tk_data/demos/')):
        return False
    if dest.startswith(('_tcl_data/msgs/', '_tk_data/msgs/')):
        name = dest.rsplit('/', 1)[-1]
        return name == 'root.msg' or name.startswith(('en', 'zh'))
    return True


a.binaries = [entry for entry in a.binaries if _keep_binary(entry)]
a.datas = [entry for entry in a.datas if _keep_data(entry)]

pyz = PYZ(a.pure)
exe = EXE(
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name='pccv1',
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=False,
    console=False,
    disable_windowed_traceback=False,
    icon=str(icon_path) if icon_path.is_file() else None,
    version=str(version_path) if version_path.is_file() else None,
)
coll = COLLECT(
    exe,
    a.binaries,
    a.datas,
    strip=False,
    upx=False,
    name='pccv1',
)
