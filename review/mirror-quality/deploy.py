"""Deploy the already-built controller, preserving editable profiles."""
import hashlib
import json
from pathlib import Path
import shutil
import zipfile
import build_exe as build

built = build.DIST / 'pccv1'
assert (built / 'pccv1.exe').is_file()
for source in built.iterdir():
    target = build.OUTPUT / source.name
    if source.is_dir():
        shutil.copytree(source, target, dirs_exist_ok=True)
    else:
        shutil.copy2(source, target)
(build.OUTPUT / '使用说明.txt').write_text(build.README, encoding='utf-8-sig')
manifest = []
for path in build.release_files():
    if path.name != '文件校验.json':
        manifest.append(dict(file=path.relative_to(build.OUTPUT).as_posix(), bytes=path.stat().st_size,
                             sha256=hashlib.sha256(path.read_bytes()).hexdigest()))
(build.OUTPUT / '文件校验.json').write_text(json.dumps(manifest, ensure_ascii=False, indent=2)+'\n', encoding='utf-8')
archive = build.ROOT / 'pccv1.zip'
with zipfile.ZipFile(archive, 'w', compression=zipfile.ZIP_DEFLATED, compresslevel=6) as bundle:
    for path in build.release_files():
        bundle.write(path, path.relative_to(build.ROOT))
with zipfile.ZipFile(archive) as bundle:
    assert bundle.testzip() is None
for entry in manifest:
    path = build.OUTPUT / entry['file']
    assert hashlib.sha256(path.read_bytes()).hexdigest() == entry['sha256'], entry['file']
print(f'Deployed and verified {len(manifest)} files; archive {archive.stat().st_size} bytes')
