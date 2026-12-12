//! Capture the foreground preview's displayed pixels; no ADB or hook-thread I/O.
use anyhow::{Result, ensure};
use image::RgbImage;
use windows_sys::Win32::Graphics::Gdi::*;

pub fn capture([x, y, width, height]: [i32; 4]) -> Result<RgbImage> {
    ensure!(
        width > 0 && height > 0 && i64::from(width) * i64::from(height) <= 20_000_000,
        "投屏画面尺寸不可采样"
    );
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        ensure!(!screen.is_null(), "无法读取投屏画面");
        let memory = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        if memory.is_null() || bitmap.is_null() {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            if !memory.is_null() {
                DeleteDC(memory);
            }
            ReleaseDC(std::ptr::null_mut(), screen);
            anyhow::bail!("无法创建画面采样缓冲区");
        }
        let old = SelectObject(memory, bitmap);
        let copied = BitBlt(memory, 0, 0, width, height, screen, x, y, SRCCOPY);
        SelectObject(memory, old);
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        };
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let rows = if copied != 0 {
            GetDIBits(
                memory,
                bitmap,
                0,
                height as u32,
                pixels.as_mut_ptr().cast(),
                &mut info,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };
        DeleteObject(bitmap);
        DeleteDC(memory);
        ReleaseDC(std::ptr::null_mut(), screen);
        ensure!(rows == height, "投屏画面采样失败");
        let rgb = pixels
            .chunks_exact(4)
            .flat_map(|p| [p[2], p[1], p[0]])
            .collect();
        Ok(RgbImage::from_raw(width as u32, height as u32, rgb).unwrap())
    }
}
