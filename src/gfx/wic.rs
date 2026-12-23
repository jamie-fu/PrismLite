//! Windows Imaging Component (WIC) 原生 PNG 编解码与 DIB 像素互转
//! - 零外部 png/image crate 依赖，按需创建 IWICImagingFactory 用完即 Drop
//! - 供 M2 剪切板图片磁盘缓存 与 M5 截图/长截图保存及贴图复用

use std::fs;
use std::mem::size_of;
use std::path::Path;
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    IWICImagingFactory, WICBitmapCacheOnLoad, WICBitmapDitherTypeNone,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{PCWSTR, Result};

/// 将 Top-Down 32bpp BGRA 像素数组保存为标准 PNG 文件（WIC 硬加速，用完即 Drop）
pub fn save_bgra_to_png(path: &Path, width: u32, height: u32, bgra: &[u8]) -> Result<()> {
    if width == 0 || height == 0 || bgra.len() < (width * height * 4) as usize {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(PCWSTR(wide.as_ptr()), GENERIC_WRITE.0)?;

        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, windows::Win32::Graphics::Imaging::WICBitmapEncoderNoCache)?;

        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(|| {
            windows::core::Error::from(windows::Win32::Foundation::E_FAIL)
        })?;
        frame.Initialize(None)?;
        frame.SetSize(width, height)?;

        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut fmt)?;

        let stride = width * 4;
        frame.WritePixels(height, stride, bgra)?;
        frame.Commit()?;
        encoder.Commit()?;
        Ok(())
    }
}

/// 从 PNG 文件解码为 Top-Down 32bpp BGRA 像素数组
pub fn load_png_to_bgra(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(
            PCWSTR(wide.as_ptr()),
            None,
            windows::Win32::Foundation::GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let mut w = 0u32;
        let mut h = 0u32;
        frame.GetSize(&mut w, &mut h)?;

        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;

        let bitmap = factory.CreateBitmapFromSource(&converter, WICBitmapCacheOnLoad)?;
        let stride = w * 4;
        let mut buf = vec![0u8; (stride * h) as usize];
        bitmap.CopyPixels(std::ptr::null(), stride, &mut buf)?;
        Ok((w, h, buf))
    }
}

/// 将 Top-Down 32bpp BGRA 打包为标准 CF_DIB 内存字节流（用于写回系统剪贴板）
pub fn bgra_to_cf_dib(width: u32, height: u32, bgra: &[u8]) -> Vec<u8> {
    let header_size = size_of::<BITMAPINFOHEADER>();
    let row_bytes = (width * 4) as usize;
    let img_bytes = row_bytes * height as usize;
    let mut out = Vec::with_capacity(header_size + img_bytes);

    let bmi = BITMAPINFOHEADER {
        biSize: header_size as u32,
        biWidth: width as i32,
        biHeight: height as i32, // Bottom-Up DIB 兼容性最好
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: img_bytes as u32,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };

    unsafe {
        let hdr = std::slice::from_raw_parts(&bmi as *const BITMAPINFOHEADER as *const u8, header_size);
        out.extend_from_slice(hdr);
    }

    for y in (0..height as usize).rev() {
        let start = y * row_bytes;
        let end = (start + row_bytes).min(bgra.len());
        if end > start {
            out.extend_from_slice(&bgra[start..end]);
            if end - start < row_bytes {
                out.resize(out.len() + row_bytes - (end - start), 0);
            }
        }
    }
    out
}

/// 从剪贴板 CF_DIB 原始字节解析为 Top-Down 32bpp BGRA（支持 24bpp / 32bpp，正/负高度）
pub fn cf_dib_to_bgra(dib: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if dib.len() < size_of::<BITMAPINFOHEADER>() {
        return None;
    }
    let hdr = unsafe { std::ptr::read_unaligned(dib.as_ptr() as *const BITMAPINFOHEADER) };
    if hdr.biSize < 40 || hdr.biWidth <= 0 || hdr.biHeight == 0 {
        return None;
    }
    let width = hdr.biWidth as u32;
    let top_down = hdr.biHeight < 0;
    let height = hdr.biHeight.unsigned_abs();
    if width > 16384 || height > 16384 {
        return None;
    }

    let bpp = hdr.biBitCount;
    if bpp != 24 && bpp != 32 {
        return None;
    }

    // BI_BITFIELDS (3) 时紧跟 12 字节颜色掩码
    let mask_extra = if hdr.biCompression == 3 && hdr.biSize == 40 {
        12usize
    } else {
        0usize
    };
    let pixel_offset = hdr.biSize as usize + mask_extra + (hdr.biClrUsed as usize) * 4;
    if pixel_offset >= dib.len() {
        return None;
    }

    let src = &dib[pixel_offset..];
    let src_stride = (((width * bpp as u32) + 31) / 32 * 4) as usize;
    if src.len() < src_stride * height as usize {
        return None;
    }

    let mut out = vec![0u8; (width * height * 4) as usize];
    for dst_y in 0..height as usize {
        let src_y = if top_down {
            dst_y
        } else {
            height as usize - 1 - dst_y
        };
        let srow = &src[src_y * src_stride..src_y * src_stride + src_stride];
        let drow = &mut out[dst_y * (width as usize * 4)..(dst_y + 1) * (width as usize * 4)];

        if bpp == 32 {
            for x in 0..width as usize {
                drow[x * 4] = srow[x * 4];
                drow[x * 4 + 1] = srow[x * 4 + 1];
                drow[x * 4 + 2] = srow[x * 4 + 2];
                drow[x * 4 + 3] = 255;
            }
        } else {
            for x in 0..width as usize {
                drow[x * 4] = srow[x * 3];
                drow[x * 4 + 1] = srow[x * 3 + 1];
                drow[x * 4 + 2] = srow[x * 3 + 2];
                drow[x * 4 + 3] = 255;
            }
        }
    }

    Some((width, height, out))
}
