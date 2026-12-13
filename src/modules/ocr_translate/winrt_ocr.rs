//! Windows 原生 WinRT 离线 OCR（Windows.Media.Ocr）
//! - 零外部模型下载、零安装包体积增量
//! - 识别结束后立刻 Drop OcrEngine 与 SoftwareBitmap，绝不常驻内存

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use super::overlay::LineBox;
use windows::core::Result;

#[derive(Clone, Debug)]
pub struct OcrResult {
    pub full_text: String,
    #[allow(dead_code)]
    pub lines: Vec<String>,
    /// 每行文字的像素包围盒（用于原位译文覆盖）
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

    let writer = DataWriter::new()?;
    writer.WriteBytes(&bgra[..(width * height * 4) as usize])?;
    let ibuf = writer.DetachBuffer()?;

    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &ibuf,
        BitmapPixelFormat::Bgra8,
        width as i32,
        height as i32,
    )?;

    let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
    let res = engine.RecognizeAsync(&bitmap)?.get()?;

    let mut lines = Vec::new();
    let mut boxes: Vec<LineBox> = Vec::new();
    if let Ok(winrt_lines) = res.Lines() {
        let n = winrt_lines.Size().unwrap_or(0);
        for i in 0..n {
            if let Ok(line) = winrt_lines.GetAt(i) {
                if let Ok(t) = line.Text() {
                    let s = t.to_string();
                    if !s.trim().is_empty() {
                        // 以所有单词包围盒的并集作为整行矩形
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
                            boxes.push(LineBox {
                                text: s.clone(),
                                left: l.floor() as i32,
                                top: t.floor() as i32,
                                right: r.ceil() as i32,
                                bottom: b.ceil() as i32,
                            });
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
        res.Text().map(|h| h.to_string()).unwrap_or_default()
    };

    // 显式立即释放全部 WinRT 引擎与位图对象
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
