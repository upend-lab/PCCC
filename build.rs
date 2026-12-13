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

fn write_res_entry(out: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&0xffffu16.to_le_bytes()); // Type ordinal marker
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xffffu16.to_le_bytes()); // Name ordinal marker
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&0x1030u16.to_le_bytes()); // MemoryFlags (MOVEABLE | PURE | DISCARDABLE)
    out.extend_from_slice(&0x0409u16.to_le_bytes()); // LanguageId (en-US)
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn embed_windows_icon(manifest_dir: &Path, out_dir: &Path) {
    let ico_path = manifest_dir.join("assets").join("pcc-logo.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());
    if !ico_path.is_file() {
        return;
    }
    let ico = fs::read(&ico_path).expect("read assets/pcc-logo.ico");
    if ico.len() < 6 {
        return;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if count == 0 || ico.len() < 6 + count * 16 {
        return;
    }

    let mut res = Vec::with_capacity(ico.len() + 512);
    // Standard 32-byte Win32 .res empty header
    res.extend_from_slice(&0u32.to_le_bytes());
    res.extend_from_slice(&32u32.to_le_bytes());
    res.extend_from_slice(&0xffffu16.to_le_bytes());
    res.extend_from_slice(&0u16.to_le_bytes());
    res.extend_from_slice(&0xffffu16.to_le_bytes());
    res.extend_from_slice(&0u16.to_le_bytes());
    res.extend_from_slice(&0u32.to_le_bytes());
    res.extend_from_slice(&0u16.to_le_bytes());
    res.extend_from_slice(&0u16.to_le_bytes());
    res.extend_from_slice(&0u32.to_le_bytes());
    res.extend_from_slice(&0u32.to_le_bytes());

    let mut grp = Vec::with_capacity(6 + count * 14);
    grp.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    grp.extend_from_slice(&1u16.to_le_bytes()); // idType (icon)
    grp.extend_from_slice(&(count as u16).to_le_bytes());

    for i in 0..count {
        let base = 6 + i * 16;
        let bytes_in_res = u32::from_le_bytes([
            ico[base + 8],
            ico[base + 9],
            ico[base + 10],
            ico[base + 11],
        ]) as usize;
        let offset = u32::from_le_bytes([
            ico[base + 12],
            ico[base + 13],
            ico[base + 14],
            ico[base + 15],
        ]) as usize;
        if offset + bytes_in_res > ico.len() {
            return;
        }
        let icon_id = (i + 1) as u16;
        // RT_ICON = 3
        write_res_entry(&mut res, 3, icon_id, &ico[offset..offset + bytes_in_res]);
        // GRPICONDIRENTRY: first 12 bytes of ICONDIRENTRY + 2-byte resource ID
        grp.extend_from_slice(&ico[base..base + 12]);
        grp.extend_from_slice(&icon_id.to_le_bytes());
    }
    // RT_GROUP_ICON = 14, ID = 1
    write_res_entry(&mut res, 14, 1, &grp);

    let res_path = out_dir.join("pcc_icon.res");
    fs::write(&res_path, &res).expect("write pcc_icon.res");
    println!("cargo:rustc-link-arg-bin=pccv1={}", res_path.display());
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

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out_dir_str = env::var("OUT_DIR").expect("OUT_DIR");
    let out_dir = Path::new(&out_dir_str);

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        embed_windows_icon(manifest_dir, out_dir);
    }

    if env::var_os("CARGO_FEATURE_STANDALONE").is_some() {
        bundle_runtime_tools(manifest_dir, out_dir);
    }
}
