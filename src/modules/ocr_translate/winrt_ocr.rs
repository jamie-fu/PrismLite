//! Windows 原生 WinRT 离线 OCR（Windows.Media.Ocr）
//! - 零外部模型下载、零安装包体积增量
//! - 使用 BitmapAlphaMode::Ignore 避免 BitBlt 抓帧 alpha=0 导致识别为空
//! - 小选区自动 2× 放大并补白边，显著提升单行小字识别率
//! - 识别结束后立刻 Drop OcrEngine 与 SoftwareBitmap，绝不常驻内存

use super::overlay::LineBox;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::core::Result;

#[derive(Clone, Debug)]
pub struct OcrResult {
    pub full_text: String,
    #[allow(dead_code)]
    pub lines: Vec<String>,
    /// 每行文字的像素包围盒（已映射回原选区坐标，用于原位译文覆盖）
    pub boxes: Vec<LineBox>,
}

/// 对 Top-Down 32bpp BGRA 位图执行系统离线 OCR（同步阻塞，建议在后台线程调用）
pub fn recognize_bgra(width: u32, height: u32, bgra: &[u8]) -> Result<OcrResult> {
    if width == 0 || height == 0 || bgra.len() < (width * height * 4) as usize {
        return Ok(OcrResult {
            full_text: String::new(),
            lines: Vec::new(),
            boxes: Vec::new(),
        });
    }

    // 极小选区（如单行标题/按钮）自动 2× 放大 + 16px 白边，WinRT OCR 识别率大幅提升
    let (scale, pad) = if width < 220 || height < 64 {
        (2u32, 16u32)
    } else {
        (1u32, 0u32)
    };
    let src_len = (width * height * 4) as usize;
    let (eff_w, eff_h, owned_buf);
    let feed: &[u8] = if scale == 1 && pad == 0 {
        eff_w = width;
        eff_h = height;
        &bgra[..src_len]
    } else {
        eff_w = width * scale + pad * 2;
        eff_h = height * scale + pad * 2;
        let mut out = vec![255u8; (eff_w * eff_h * 4) as usize];
        let sw = width as usize;
        let sh = height as usize;
        let dw = eff_w as usize;
        let sc = scale as usize;
        let pd = pad as usize;
        for sy in 0..sh {
            for sx in 0..sw {
                let si = (sy * sw + sx) * 4;
                let px = [bgra[si], bgra[si + 1], bgra[si + 2], 255];
                for oy in 0..sc {
                    let dy = pd + sy * sc + oy;
                    for ox in 0..sc {
                        let dx = pd + sx * sc + ox;
                        let di = (dy * dw + dx) * 4;
                        out[di..di + 4].copy_from_slice(&px);
                    }
                }
            }
        }
        owned_buf = out;
        &owned_buf
    };

    let writer = DataWriter::new()?;
    writer.WriteBytes(feed)?;
    let ibuf = writer.DetachBuffer()?;

    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &ibuf,
        BitmapPixelFormat::Bgra8,
        eff_w as i32,
        eff_h as i32,
        BitmapAlphaMode::Ignore,
    )?;

    let engine = create_best_ocr_engine()?;
    let res = engine.RecognizeAsync(&bitmap)?.get()?;

    let mut lines = Vec::new();
    let mut boxes: Vec<LineBox> = Vec::new();
    let inv_scale = 1.0 / scale as f32;
    let pad_f = pad as f32;
    if let Ok(winrt_lines) = res.Lines() {
        let n = winrt_lines.Size().unwrap_or(0);
        for i in 0..n {
            if let Ok(line) = winrt_lines.GetAt(i) {
                if let Ok(t) = line.Text() {
                    let s = clean_cjk_spaces(&t.to_string());
                    if !s.trim().is_empty() {
                        let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, 0f32, 0f32);
                        if let Ok(words) = line.Words() {
                            for k in 0..words.Size().unwrap_or(0) {
                                if let Ok(rc) = words.GetAt(k).and_then(|w| w.BoundingRect()) {
                                    l = l.min(rc.X);
                                    t = t.min(rc.Y);
                                    r = r.max(rc.X + rc.Width);
                                    b = b.max(rc.Y + rc.Height);
                                }
                            }
                        }
                        if r > l && b > t {
                            let ol = ((l - pad_f) * inv_scale).floor().max(0.0) as i32;
                            let ot = ((t - pad_f) * inv_scale).floor().max(0.0) as i32;
                            let or = ((r - pad_f) * inv_scale).ceil().min(width as f32) as i32;
                            let ob = ((b - pad_f) * inv_scale).ceil().min(height as f32) as i32;
                            if or > ol && ob > ot {
                                boxes.push(LineBox {
                                    text: s.clone(),
                                    left: ol,
                                    top: ot,
                                    right: or,
                                    bottom: ob,
                                });
                            }
                        }
                        lines.push(s);
                    }
                }
            }
        }
    }
    let full_text = if !lines.is_empty() {
        lines.join("\n")
    } else {
        clean_cjk_spaces(&res.Text().map(|h| h.to_string()).unwrap_or_default())
    };

    drop(res);
    drop(engine);
    drop(bitmap);
    drop(ibuf);
    drop(writer);

    Ok(OcrResult {
        full_text,
        lines,
        boxes,
    })
}

fn create_best_ocr_engine() -> Result<OcrEngine> {
    if let Ok(e) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(e);
    }
    let langs = OcrEngine::AvailableRecognizerLanguages()?;
    let count = langs.Size().unwrap_or(0);
    for i in 0..count {
        if let Ok(lang) = langs.GetAt(i) {
            if let Ok(e) = OcrEngine::TryCreateFromLanguage(&lang) {
                return Ok(e);
            }
        }
    }
    OcrEngine::TryCreateFromUserProfileLanguages()
}

/// 去除 WinRT 中文 OCR 自动在汉字之间插入的多余空格（保留英文单词间空格）
fn clean_cjk_spaces(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let is_cjk = |c: char| {
        ('\u{4E00}'..='\u{9FFF}').contains(&c)
            || ('\u{3000}'..='\u{303F}').contains(&c)
            || ('\u{FF00}'..='\u{FFEF}').contains(&c)
    };
    for (i, &c) in chars.iter().enumerate() {
        if c == ' '
            && i > 0
            && i + 1 < chars.len()
            && (is_cjk(chars[i - 1]) || is_cjk(chars[i + 1]))
        {
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::recognize_bgra;
    use crate::modules::ocr_translate::overlay::render_text_card;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

    #[test]
    fn ocr_recognizes_rendered_text_card() {
        let ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
        let (w, h, mut bgra) = render_text_card("Hello PrismLite\n你好世界 2026").expect("card");
        // 模拟 BitBlt 常见 alpha=0 场景，验证 Ignore alpha 仍能精准识别
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 0;
        }
        let res = recognize_bgra(w, h, &bgra).expect("winrt ocr");
        if ok {
            unsafe { CoUninitialize(); }
        }
        assert!(
            res.full_text.contains("PrismLite") || res.full_text.contains("你好"),
            "unexpected OCR output: {:?}",
            res.full_text
        );
    }
}
