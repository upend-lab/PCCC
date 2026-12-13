use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::write::ZlibEncoder;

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

fn bundle_runtime_tools(manifest_dir: &Path, out_dir: &Path) {
    let runtime_dir = manifest_dir.join("tools").join("scrcpy-win64-v3.3.3");
    let zlib_out = out_dir.join("bundled_tools.zlib");
    let stamp_out = out_dir.join("bundled_tools.stamp");

    for name in RUNTIME_FILES {
        let p = runtime_dir.join(name);
        println!("cargo:rerun-if-changed={}", p.display());
        if !p.is_file() {
            panic!("standalone build missing runtime file: {}", p.display());
        }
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
    println!("cargo:rerun-if-env-changed=PCCV_APP_VERSION");
    let raw = env::var("PCCV_APP_VERSION").unwrap_or_default();
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let version = if trimmed.is_empty() {
        env!("CARGO_PKG_VERSION")
    } else {
        trimmed
    };
    println!("cargo:rustc-env=APP_VERSION={version}");

    if env::var_os("CARGO_FEATURE_STANDALONE").is_some() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let out_dir_str = env::var("OUT_DIR").expect("OUT_DIR");
        bundle_runtime_tools(manifest_dir, Path::new(&out_dir_str));
    }
}
