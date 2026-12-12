use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;

pub const DEFAULT_PROFILE_JSON: &str = include_str!("../../../../profiles/default.json");
pub const DESKTOP_PROFILE_JSON: &str = include_str!("../../../../profiles/desktop.json");
pub const ICON_PNG_BYTES: &[u8] =
    include_bytes!("../../../../tools/scrcpy-win64-v3.3.3/icon.png");

const BUNDLED_TOOLS_ZLIB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bundled_tools.zlib"));
const BUNDLED_TOOLS_STAMP: &str = include_str!(concat!(env!("OUT_DIR"), "/bundled_tools.stamp"));

pub fn seed_embedded_profiles(data_dir: &Path) {
    let profiles_dir = data_dir.join("profiles");
    let _ = fs::create_dir_all(&profiles_dir);
    for (name, content) in [
        ("default.json", DEFAULT_PROFILE_JSON),
        ("desktop.json", DESKTOP_PROFILE_JSON),
    ] {
        let target = profiles_dir.join(name);
        if !target.exists() {
            let _ = fs::write(&target, content);
        }
    }
}

pub fn ensure_runtime_tools(app_dir: &Path, data_dir: &Path) -> Result<Option<PathBuf>, String> {
    let external_tools = app_dir.join("tools");
    if external_tools
        .join("scrcpy-win64-v3.3.3")
        .join("scrcpy.exe")
        .is_file()
        || external_tools.join("scrcpy.exe").is_file()
        || app_dir.join("scrcpy.exe").is_file()
    {
        return Ok(None);
    }

    let stamp = BUNDLED_TOOLS_STAMP.trim();
    if BUNDLED_TOOLS_ZLIB.is_empty() || stamp.is_empty() {
        return Ok(None);
    }

    let target_dir = data_dir.join("tools").join("scrcpy-win64-v3.3.3");
    let stamp_path = target_dir.join(".stamp");
    if stamp_path.is_file() {
        if let Ok(existing) = fs::read_to_string(&stamp_path) {
            if existing.trim() == stamp
                && target_dir.join("scrcpy.exe").is_file()
                && target_dir.join("adb.exe").is_file()
                && target_dir.join("scrcpy-server").is_file()
            {
                return Ok(Some(target_dir));
            }
        }
    }

    fs::create_dir_all(&target_dir)
        .map_err(|e| format!("创建内置工具目录失败（{}）：{e}", target_dir.display()))?;

    let mut decoder = ZlibDecoder::new(BUNDLED_TOOLS_ZLIB);
    loop {
        let mut len_buf = [0u8; 2];
        match decoder.read_exact(&mut len_buf) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("读取内置工具头失败：{e}")),
        }
        let name_len = u16::from_le_bytes(len_buf) as usize;
        let mut name_buf = vec![0u8; name_len];
        decoder
            .read_exact(&mut name_buf)
            .map_err(|e| format!("读取内置工具文件名失败：{e}"))?;
        let name = String::from_utf8(name_buf)
            .map_err(|e| format!("内置工具文件名编码无效：{e}"))?;
        if name.is_empty() || name.contains(['/', '\\']) || name == ".." || name == "." {
            return Err(format!("非法内置工具文件名：{name}"));
        }

        let mut size_buf = [0u8; 4];
        decoder
            .read_exact(&mut size_buf)
            .map_err(|e| format!("读取内置工具大小失败：{e}"))?;
        let data_len = u32::from_le_bytes(size_buf) as usize;
        let mut data = vec![0u8; data_len];
        decoder
            .read_exact(&mut data)
            .map_err(|e| format!("解压内置工具 {name} 失败：{e}"))?;

        let dest = target_dir.join(&name);
        fs::write(&dest, &data)
            .map_err(|e| format!("写入内置工具 {} 失败：{e}", dest.display()))?;
    }

    fs::write(&stamp_path, stamp)
        .map_err(|e| format!("写入内置工具校验标记失败：{e}"))?;
    Ok(Some(target_dir))
}
