//! 本地剪贴板图片捕获、缩略图缓存与写回引擎（零第三方库，纯 Win32 GDI + GDI+）。
//!
//! 协议格式：`__TJ_IMG__:<16位十六进制哈希>_<宽>x<高>.png`
//! - 原图保存在 `%APPDATA%\Tongjia\clipboard_images\<文件名>`（最大边长 1920px，无损 PNG）
//! - 缩略图保存在 `%APPDATA%\Tongjia\clipboard_images\thumb_<文件名>`（最大 380×200，供输入板秒开预览）
//! - 与现有字符串型剪贴板置顶、删除、自定义分类存储 100% 兼容。

use crate::to_wide;
use std::collections::HashSet;
use std::ffi::c_void;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::core::GUID;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject,
    SetStretchBltMode, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    HALFTONE, SRCCOPY,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    BitmapData, GdipBitmapLockBits, GdipBitmapUnlockBits, GdipCreateBitmapFromFile,
    GdipCreateBitmapFromScan0, GdipDisposeImage, GdipGetImageHeight, GdipGetImageWidth,
    GdipSaveImageToFile, GpBitmap, ImageLockModeRead, Rect as GpRect,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::UI::Shell::DragQueryFileW;

pub(crate) const CLIP_IMAGE_PREFIX: &str = "__TJ_IMG__:";
const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;
const MAX_SOURCE_DIM: i32 = 8192;
const MAX_SAVE_DIM: i32 = 1920;
const MAX_THUMB_W: i32 = 380;
const MAX_THUMB_H: i32 = 200;
const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;

/// GDI+ 内置 PNG 编码器 CLSID：{557CF406-1A04-11D3-9A73-0000F81EF32E}
const CLSID_ENCODER_PNG: GUID = GUID {
    data1: 0x557C_F406,
    data2: 0x1A04,
    data3: 0x11D3,
    data4: [0x9A, 0x73, 0x00, 0x00, 0xF8, 0x1E, 0xF3, 0x2E],
};

#[inline]
pub(crate) fn is_image_entry(key: &str) -> bool {
    key.starts_with(CLIP_IMAGE_PREFIX)
}

/// 解析图片条目标识，返回 `(安全文件名, 宽, 高)`
pub(crate) fn parse_image_meta(key: &str) -> Option<(&str, u32, u32)> {
    let fname = key.strip_prefix(CLIP_IMAGE_PREFIX)?;
    if fname.is_empty()
        || fname.contains(['/', '\\', ':', '\0'])
        || fname.contains("..")
        || !fname.ends_with(".png")
    {
        return None;
    }
    let stem = fname.strip_suffix(".png")?;
    let (_, dims) = stem.rsplit_once('_')?;
    let (w_s, h_s) = dims.split_once('x')?;
    let w = w_s.parse::<u32>().ok()?;
    let h = h_s.parse::<u32>().ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some((fname, w, h))
}

#[inline]
fn fnv1a_64(w: u32, h: u32, pixels: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in &w.to_le_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for &b in &h.to_le_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    // 大图按步长采样 + 全量中小图，确保 1920x1080 仅 < 0.5ms 且碰撞率极低
    let step = (pixels.len() / 65536).max(1);
    let mut i = 0usize;
    while i < pixels.len() {
        hash ^= pixels[i] as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        i += step;
    }
    hash ^= pixels.len() as u64;
    hash.wrapping_mul(0x0000_0100_0000_01b3)
}

#[inline]
fn fit_dimensions(src_w: i32, src_h: i32, max_w: i32, max_h: i32) -> (i32, i32) {
    if src_w <= max_w && src_h <= max_h {
        return (src_w.max(1), src_h.max(1));
    }
    let sx = max_w as f64 / src_w as f64;
    let sy = max_h as f64 / src_h as f64;
    let scale = sx.min(sy);
    (
        ((src_w as f64 * scale).round() as i32).clamp(1, max_w),
        ((src_h as f64 * scale).round() as i32).clamp(1, max_h),
    )
}

/// 修正 24bpp/桌面截图写出的全 0 Alpha 通道（若所有采样像素 Alpha 均为 0 则统一置 255 不透明）
fn fix_opaque_alpha(bgra: &mut [u8]) {
    if bgra.len() < 4 {
        return;
    }
    let has_nonzero_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);
    if !has_nonzero_alpha {
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 0xFF;
        }
    }
}

/// 简单的双线性/面积下采样生成清晰缩略图（top-down 32bpp BGRA）
fn downscale_bgra(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let sw = src_w as f64;
    let sh = src_h as f64;
    let dw = dst_w as f64;
    let dh = dst_h as f64;
    for y in 0..dst_h {
        let sy = (((y as f64) + 0.5) * sh / dh - 0.5).clamp(0.0, (src_h - 1) as f64);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = sy - y0 as f64;
        for x in 0..dst_w {
            let sx = (((x as f64) + 0.5) * sw / dw - 0.5).clamp(0.0, (src_w - 1) as f64);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = sx - x0 as f64;

            let i00 = ((y0 * src_w + x0) * 4) as usize;
            let i10 = ((y0 * src_w + x1) * 4) as usize;
            let i01 = ((y1 * src_w + x0) * 4) as usize;
            let i11 = ((y1 * src_w + x1) * 4) as usize;
            let di = ((y * dst_w + x) * 4) as usize;

            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;
            for c in 0..4 {
                let v = src[i00 + c] as f64 * w00
                    + src[i10 + c] as f64 * w10
                    + src[i01 + c] as f64 * w01
                    + src[i11 + c] as f64 * w11;
                out[di + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

unsafe fn save_bgra_png(path: &Path, w: i32, h: i32, bgra: &mut [u8]) -> bool {
    let stride = w * 4;
    let mut bmp: *mut GpBitmap = null_mut();
    let st = GdipCreateBitmapFromScan0(
        w,
        h,
        stride,
        PIXEL_FORMAT_32BPP_ARGB,
        bgra.as_mut_ptr(),
        &mut bmp,
    );
    if st != 0 || bmp.is_null() {
        return false;
    }
    let wide = to_wide(&path.to_string_lossy());
    let save_st = GdipSaveImageToFile(bmp as *mut _, wide.as_ptr(), &CLSID_ENCODER_PNG, null());
    GdipDisposeImage(bmp as *mut _);
    save_st == 0
}

fn persist_image_and_thumb(dir: &Path, w: u32, h: u32, mut bgra: Vec<u8>) -> Option<String> {
    if w == 0 || h == 0 || bgra.len() != (w as usize) * (h as usize) * 4 {
        return None;
    }
    fix_opaque_alpha(&mut bgra);
    let hash = fnv1a_64(w, h, &bgra);
    let fname = format!("{hash:016x}_{w}x{h}.png");
    let key = format!("{CLIP_IMAGE_PREFIX}{fname}");

    let _ = std::fs::create_dir_all(dir);
    let full_path = dir.join(&fname);
    let thumb_path = dir.join(format!("thumb_{fname}"));

    if !full_path.exists() {
        let ok = unsafe { save_bgra_png(&full_path, w as i32, h as i32, &mut bgra) };
        if !ok {
            return None;
        }
    }
    if !thumb_path.exists() {
        let (tw, th) = fit_dimensions(w as i32, h as i32, MAX_THUMB_W, MAX_THUMB_H);
        let mut thumb = if tw as u32 == w && th as u32 == h {
            bgra
        } else {
            downscale_bgra(&bgra, w, h, tw as u32, th as u32)
        };
        let _ = unsafe { save_bgra_png(&thumb_path, tw, th, &mut thumb) };
    }
    Some(key)
}

/// 从打开中的剪贴板 CF_DIB 解码为 top-down 32bpp BGRA 像素数组
unsafe fn decode_dib_from_open_clipboard() -> Option<(u32, u32, Vec<u8>)> {
    let handle = GetClipboardData(CF_DIB);
    if handle.is_null() {
        return None;
    }
    let total_bytes = GlobalSize(handle);
    if total_bytes < std::mem::size_of::<BITMAPINFOHEADER>() {
        return None;
    }
    let raw_ptr = GlobalLock(handle) as *const u8;
    if raw_ptr.is_null() {
        return None;
    }

    let result = (|| -> Option<(u32, u32, Vec<u8>)> {
        let hdr = std::ptr::read_unaligned(raw_ptr as *const BITMAPINFOHEADER);
        let bi_size = hdr.biSize as usize;
        if bi_size < std::mem::size_of::<BITMAPINFOHEADER>() || bi_size >= total_bytes {
            return None;
        }
        let src_w = hdr.biWidth;
        let src_h = hdr.biHeight.unsigned_abs() as i32;
        if src_w <= 0 || src_h <= 0 || src_w > MAX_SOURCE_DIM || src_h > MAX_SOURCE_DIM {
            return None;
        }
        // 计算像素数据偏移（处理调色板与 BI_BITFIELDS 掩码）
        let mut palette_bytes = 0usize;
        if hdr.biBitCount <= 8 {
            let colors = if hdr.biClrUsed > 0 {
                hdr.biClrUsed as usize
            } else {
                1usize << (hdr.biBitCount as usize)
            };
            palette_bytes = colors.saturating_mul(4);
        } else if hdr.biCompression == 3 && bi_size == std::mem::size_of::<BITMAPINFOHEADER>() {
            // BI_BITFIELDS 紧跟 3 个 DWORD 通道掩码
            palette_bytes = 12;
        } else if hdr.biClrUsed > 0 {
            palette_bytes = (hdr.biClrUsed as usize).saturating_mul(4);
        }
        let bits_offset = bi_size.checked_add(palette_bytes)?;
        if bits_offset >= total_bytes {
            return None;
        }

        let (dst_w, dst_h) = fit_dimensions(src_w, src_h, MAX_SAVE_DIM, MAX_SAVE_DIM);
        let mem_dc = CreateCompatibleDC(null_mut());
        if mem_dc.is_null() {
            return None;
        }
        let mut dst_bmi: BITMAPINFO = std::mem::zeroed();
        dst_bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        dst_bmi.bmiHeader.biWidth = dst_w;
        dst_bmi.bmiHeader.biHeight = -dst_h; // top-down
        dst_bmi.bmiHeader.biPlanes = 1;
        dst_bmi.bmiHeader.biBitCount = 32;
        dst_bmi.bmiHeader.biCompression = BI_RGB;

        let mut dst_bits: *mut c_void = null_mut();
        let hbm = CreateDIBSection(
            mem_dc,
            &dst_bmi,
            DIB_RGB_COLORS,
            &mut dst_bits,
            null_mut(),
            0,
        );
        if hbm.is_null() || dst_bits.is_null() {
            DeleteDC(mem_dc);
            return None;
        }
        let old = SelectObject(mem_dc, hbm as *mut _);
        SetStretchBltMode(mem_dc, HALFTONE as i32);
        let copied = StretchDIBits(
            mem_dc,
            0,
            0,
            dst_w,
            dst_h,
            0,
            0,
            src_w,
            src_h,
            raw_ptr.add(bits_offset) as *const c_void,
            raw_ptr as *const BITMAPINFO,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        GdiFlush();
        let mut pixels = Vec::new();
        if copied > 0 {
            let byte_len = (dst_w as usize) * (dst_h as usize) * 4;
            pixels.resize(byte_len, 0);
            std::ptr::copy_nonoverlapping(dst_bits as *const u8, pixels.as_mut_ptr(), byte_len);
        }
        SelectObject(mem_dc, old);
        DeleteObject(hbm as *mut _);
        DeleteDC(mem_dc);

        if pixels.is_empty() {
            None
        } else {
            Some((dst_w as u32, dst_h as u32, pixels))
        }
    })();

    GlobalUnlock(handle);
    result
}

/// 若剪贴板里是资源管理器复制的单张图片文件（CF_HDROP），返回其路径
unsafe fn single_image_file_from_open_clipboard() -> Option<String> {
    if IsClipboardFormatAvailable(CF_HDROP) == 0 {
        return None;
    }
    let handle = GetClipboardData(CF_HDROP);
    if handle.is_null() {
        return None;
    }
    let count = DragQueryFileW(handle as _, 0xFFFF_FFFF, null_mut(), 0);
    if count != 1 {
        return None;
    }
    let mut buf = [0u16; 520];
    let len = DragQueryFileW(handle as _, 0, buf.as_mut_ptr(), buf.len() as u32) as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..len]);
    let ext = Path::new(&path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp") {
        Some(path)
    } else {
        None
    }
}

/// 用 GDI+ 读取本地图片文件为 top-down 32bpp BGRA（自动限制最大边长 1920）
unsafe fn load_image_file_as_bgra(path: &str) -> Option<(u32, u32, Vec<u8>)> {
    let wide = to_wide(path);
    let mut bmp: *mut GpBitmap = null_mut();
    if GdipCreateBitmapFromFile(wide.as_ptr(), &mut bmp) != 0 || bmp.is_null() {
        return None;
    }
    let mut w: u32 = 0;
    let mut h: u32 = 0;
    GdipGetImageWidth(bmp as *mut _, &mut w);
    GdipGetImageHeight(bmp as *mut _, &mut h);
    if w == 0 || h == 0 || w > MAX_SOURCE_DIM as u32 || h > MAX_SOURCE_DIM as u32 {
        GdipDisposeImage(bmp as *mut _);
        return None;
    }
    let rect = GpRect {
        X: 0,
        Y: 0,
        Width: w as i32,
        Height: h as i32,
    };
    let mut data: BitmapData = std::mem::zeroed();
    let lock_st = GdipBitmapLockBits(
        bmp,
        &rect,
        ImageLockModeRead as u32,
        PIXEL_FORMAT_32BPP_ARGB,
        &mut data,
    );
    if lock_st != 0 || data.Scan0.is_null() {
        GdipDisposeImage(bmp as *mut _);
        return None;
    }
    let row_bytes = (w as usize) * 4;
    let mut raw = vec![0u8; row_bytes * (h as usize)];
    let stride = data.Stride as isize;
    let base = data.Scan0 as *const u8;
    for y in 0..(h as usize) {
        let src_row = if stride >= 0 {
            base.offset((y as isize) * stride)
        } else {
            base.offset(((h as usize - 1 - y) as isize) * (-stride))
        };
        std::ptr::copy_nonoverlapping(src_row, raw.as_mut_ptr().add(y * row_bytes), row_bytes);
    }
    GdipBitmapUnlockBits(bmp, &mut data);
    GdipDisposeImage(bmp as *mut _);

    let (dw, dh) = fit_dimensions(w as i32, h as i32, MAX_SAVE_DIM, MAX_SAVE_DIM);
    if dw as u32 == w && dh as u32 == h {
        Some((w, h, raw))
    } else {
        let scaled = downscale_bgra(&raw, w, h, dw as u32, dh as u32);
        Some((dw as u32, dh as u32, scaled))
    }
}

/// 捕获系统剪贴板中的图片（支持截图/网页复制图片 CF_DIB，以及资源管理器单张图片文件 CF_HDROP）
pub(crate) fn capture_clipboard_image(
    dir: &Path,
    is_sensitive: impl FnOnce() -> bool,
) -> Option<String> {
    let (dib_opt, file_opt) = unsafe {
        if IsClipboardFormatAvailable(CF_DIB) == 0 && IsClipboardFormatAvailable(CF_HDROP) == 0 {
            return None;
        }
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        if is_sensitive() {
            CloseClipboard();
            return None;
        }
        let dib = if IsClipboardFormatAvailable(CF_DIB) != 0 {
            decode_dib_from_open_clipboard()
        } else {
            None
        };
        let file = if dib.is_none() {
            single_image_file_from_open_clipboard()
        } else {
            None
        };
        CloseClipboard();
        (dib, file)
    };

    if let Some((w, h, pixels)) = dib_opt {
        return persist_image_and_thumb(dir, w, h, pixels);
    }
    if let Some(path) = file_opt {
        if let Some((w, h, pixels)) = unsafe { load_image_file_as_bgra(&path) } {
            return persist_image_and_thumb(dir, w, h, pixels);
        }
    }
    None
}

/// 将已保存的原图 PNG 以标准 32bpp CF_DIB 写回系统剪贴板，供 Ctrl+V 直接粘贴到任意应用
pub(crate) fn write_image_to_clipboard(dir: &Path, key: &str) -> bool {
    let Some((fname, _, _)) = parse_image_meta(key) else {
        return false;
    };
    let path = dir.join(fname);
    if !path.exists() {
        return false;
    }
    let Some((w, h, bgra)) = (unsafe { load_image_file_as_bgra(&path.to_string_lossy()) }) else {
        return false;
    };

    unsafe {
        let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
        let row_bytes = (w as usize) * 4;
        let img_bytes = row_bytes * (h as usize);
        let total = hdr_size + img_bytes;

        let hmem = GlobalAlloc(GMEM_MOVEABLE, total);
        if hmem.is_null() {
            return false;
        }
        let dst = GlobalLock(hmem) as *mut u8;
        if dst.is_null() {
            return false;
        }
        let hdr = BITMAPINFOHEADER {
            biSize: hdr_size as u32,
            biWidth: w as i32,
            biHeight: h as i32, // bottom-up DIB，兼容性最高（微信/QQ/Office/浏览器全通）
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: img_bytes as u32,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        std::ptr::write_unaligned(dst as *mut BITMAPINFOHEADER, hdr);
        let dst_pixels = dst.add(hdr_size);
        for y in 0..(h as usize) {
            let src_y = (h as usize) - 1 - y;
            std::ptr::copy_nonoverlapping(
                bgra.as_ptr().add(src_y * row_bytes),
                dst_pixels.add(y * row_bytes),
                row_bytes,
            );
        }
        GlobalUnlock(hmem);

        if OpenClipboard(null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let ok = !SetClipboardData(CF_DIB, hmem).is_null();
        CloseClipboard();
        ok
    }
}

pub(crate) fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0usize;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        let n = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

/// 读取缩略图 PNG 并编码为 `data:image/png;base64,...` 供输入板极速预览
pub(crate) fn load_thumbnail_data_url(dir: &Path, key: &str) -> Option<String> {
    let (fname, _, _) = parse_image_meta(key)?;
    let thumb_path = dir.join(format!("thumb_{fname}"));
    let target = if thumb_path.exists() {
        thumb_path
    } else {
        dir.join(fname)
    };
    let meta = std::fs::metadata(&target).ok()?;
    if meta.len() == 0 || meta.len() > 2 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&target).ok()?;
    Some(format!("data:image/png;base64,{}", encode_base64(&bytes)))
}

/// 清理已不在活跃列表（置顶 + 历史）中的旧图片与缩略图文件
pub(crate) fn cleanup_unused_images(dir: &Path, active_keys: &[String]) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut keep: HashSet<String> = HashSet::new();
    for key in active_keys {
        if let Some((fname, _, _)) = parse_image_meta(key) {
            keep.insert(fname.to_string());
            keep.insert(format!("thumb_{fname}"));
        }
    }
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".png") && !keep.contains(&name) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_image_meta_validates_and_blocks_traversal() {
        assert_eq!(
            parse_image_meta("__TJ_IMG__:0123456789abcdef_1280x720.png"),
            Some(("0123456789abcdef_1280x720.png", 1280, 720))
        );
        assert!(parse_image_meta("hello world").is_none());
        assert!(parse_image_meta("__TJ_IMG__:../secret_10x10.png").is_none());
        assert!(parse_image_meta("__TJ_IMG__:a/b_10x10.png").is_none());
        assert!(parse_image_meta("__TJ_IMG__:bad_0x10.png").is_none());
    }

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn fit_dimensions_preserves_aspect_ratio() {
        assert_eq!(fit_dimensions(800, 600, 1920, 1920), (800, 600));
        assert_eq!(fit_dimensions(3840, 2160, 1920, 1920), (1920, 1080));
        assert_eq!(fit_dimensions(1000, 2000, 380, 200), (100, 200));
    }

    #[test]
    fn cleanup_unused_images_keeps_active_and_removes_stale() {
        let tmp = std::env::temp_dir().join(format!("tj_clip_img_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let keep_name = "aaaaaaaaaaaaaaaa_640x480.png";
        let stale_name = "bbbbbbbbbbbbbbbb_320x240.png";
        std::fs::write(tmp.join(keep_name), b"keep").unwrap();
        std::fs::write(tmp.join(format!("thumb_{keep_name}")), b"keep_t").unwrap();
        std::fs::write(tmp.join(stale_name), b"stale").unwrap();
        std::fs::write(tmp.join(format!("thumb_{stale_name}")), b"stale_t").unwrap();

        cleanup_unused_images(&tmp, &[format!("{CLIP_IMAGE_PREFIX}{keep_name}")]);
        assert!(tmp.join(keep_name).exists());
        assert!(tmp.join(format!("thumb_{keep_name}")).exists());
        assert!(!tmp.join(stale_name).exists());
        assert!(!tmp.join(format!("thumb_{stale_name}")).exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
