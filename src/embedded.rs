use std::path::Path;

use anyhow::Result;

pub const IS_STANDALONE: bool = cfg!(feature = "standalone");
pub const APP_LOGO_PNG: &[u8] = include_bytes!("../assets/pccc-logo.png");
pub const APP_LOGO_ICO: &[u8] = include_bytes!("../assets/pccc-logo.ico");

pub fn app_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(APP_LOGO_PNG).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

#[cfg(feature = "standalone")]
mod inner {
    use std::fs;
    use std::io::Read;
    use std::path::Path;

    use anyhow::{Context, Result, ensure};
    use flate2::read::ZlibDecoder;

    const BUNDLED_TOOLS_ZLIB: &[u8] =
        include_bytes!(concat!(env!("OUT_DIR"), "/bundled_tools.zlib"));
    const BUNDLED_TOOLS_STAMP: &str =
        include_str!(concat!(env!("OUT_DIR"), "/bundled_tools.stamp"));

    pub fn ensure_standalone_tools(app: &Path, data: &Path) -> Result<()> {
        let external = app.join("tools/scrcpy-win64-v3.3.3/scrcpy.exe").is_file()
            || app.join("tools/scrcpy.exe").is_file()
            || app.join("scrcpy.exe").is_file();
        if external {
            return Ok(());
        }

        let stamp = BUNDLED_TOOLS_STAMP.trim();
        let target_dir = data.join("tools/scrcpy-win64-v3.3.3");
        let stamp_path = target_dir.join(".stamp");
        if stamp_path.is_file()
            && fs::read_to_string(&stamp_path).is_ok_and(|s| s.trim() == stamp)
            && target_dir.join("scrcpy.exe").is_file()
            && target_dir.join("adb.exe").is_file()
            && target_dir.join("scrcpy-server").is_file()
        {
            return Ok(());
        }

        fs::create_dir_all(&target_dir)
            .with_context(|| format!("创建内置运行目录失败（{}）", target_dir.display()))?;

        let mut decoder = ZlibDecoder::new(BUNDLED_TOOLS_ZLIB);
        loop {
            let mut len_buf = [0u8; 2];
            match decoder.read_exact(&mut len_buf) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e).context("读取内置运行工具头失败"),
            }
            let name_len = u16::from_le_bytes(len_buf) as usize;
            let mut name_buf = vec![0u8; name_len];
            decoder.read_exact(&mut name_buf)?;
            let name = String::from_utf8(name_buf).context("内置运行工具文件名无效")?;
            ensure!(
                !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != "..",
                "非法内置工具文件名：{name}"
            );

            let mut size_buf = [0u8; 4];
            decoder.read_exact(&mut size_buf)?;
            let data_len = u32::from_le_bytes(size_buf) as usize;
            let mut payload = vec![0u8; data_len];
            decoder.read_exact(&mut payload)?;

            fs::write(target_dir.join(&name), &payload)
                .with_context(|| format!("解压内置工具 {name} 失败"))?;
        }
        fs::write(&stamp_path, stamp)?;
        Ok(())
    }

    pub fn embedded_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
        super::app_icon_rgba()
    }
}

#[cfg(not(feature = "standalone"))]
mod inner {
    use std::path::Path;

    use anyhow::Result;

    pub fn ensure_standalone_tools(_app: &Path, _data: &Path) -> Result<()> {
        Ok(())
    }

    pub fn embedded_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
        super::app_icon_rgba()
    }
}

pub fn ensure_standalone_tools(app: &Path, data: &Path) -> Result<()> {
    inner::ensure_standalone_tools(app, data)
}

pub fn embedded_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    inner::embedded_icon_rgba()
}
