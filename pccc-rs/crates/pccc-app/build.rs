use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::write::ZlibEncoder;
use flate2::Compression;

const RUNTIME_FILES: &[&str] = &[
    "adb.exe",
    "AdbWinApi.dll",
    "AdbWinUsbApi.dll",
    "scrcpy.exe",
    "scrcpy-server",
    "avcodec-61.dll",
    "avformat-61.dll",
    "avutil-59.dll",
    "swresample-5.dll",
    "SDL2.dll",
    "libusb-1.0.dll",
    "icon.png",
];

fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= b as u64;
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn bundle_runtime_tools(repo_root: &Path, out_dir: &Path) {
    let runtime_dir = repo_root.join("tools").join("scrcpy-win64-v3.3.3");
    let zlib_out = out_dir.join("bundled_tools.zlib");
    let stamp_out = out_dir.join("bundled_tools.stamp");

    let mut all_present = true;
    for name in RUNTIME_FILES {
        let p = runtime_dir.join(name);
        println!("cargo:rerun-if-changed={}", p.display());
        if !p.is_file() {
            all_present = false;
        }
    }

    if !all_present {
        println!("cargo:warning=runtime tools incomplete under {}; single-file bundle skipped", runtime_dir.display());
        let _ = fs::write(&zlib_out, []);
        let _ = fs::write(&stamp_out, "");
        return;
    }

    let mut hash: u64 = 0xcbf29ce484222325;
    let file = File::create(&zlib_out).expect("create bundled_tools.zlib");
    let mut encoder = ZlibEncoder::new(file, Compression::best());

    for name in RUNTIME_FILES {
        let path = runtime_dir.join(name);
        let data = fs::read(&path).expect("read runtime tool file");
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len() as u16;
        let data_len = data.len() as u32;

        fnv1a_update(&mut hash, name_bytes);
        fnv1a_update(&mut hash, &data);

        encoder.write_all(&name_len.to_le_bytes()).unwrap();
        encoder.write_all(name_bytes).unwrap();
        encoder.write_all(&data_len.to_le_bytes()).unwrap();
        encoder.write_all(&data).unwrap();
    }
    encoder.finish().expect("finish bundled_tools.zlib");
    fs::write(&stamp_out, format!("scrcpy-3.3.3-{hash:016x}")).expect("write bundled_tools.stamp");
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let repo_root = manifest_dir.join("..").join("..").join("..");

    bundle_runtime_tools(&repo_root, &out_dir);

    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }

    let icon_png = repo_root.join("tools").join("scrcpy-win64-v3.3.3").join("icon.png");

    let mut res = winresource::WindowsResource::new();
    res.set("FileDescription", "pccv1-rs · USB Mapper 键鼠控制台")
        .set("ProductName", "pccv1-rs · USB Mapper")
        .set("CompanyName", "USB Mapper")
        .set("OriginalFilename", "pccv1-rs.exe")
        .set("InternalName", "pccv1-rs");

    if icon_png.is_file() {
        println!("cargo:rerun-if-changed={}", icon_png.display());
        if let Ok(img) = image::open(&icon_png) {
            let ico_path = out_dir.join("pccv1.ico");
            if img.save_with_format(&ico_path, image::ImageFormat::Ico).is_ok() {
                res.set_icon(ico_path.to_str().unwrap());
            }
        }
    }

    if let Err(err) = res.compile() {
        println!("cargo:warning=winresource skipped: {err}");
    }
}
