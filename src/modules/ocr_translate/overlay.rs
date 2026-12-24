//! 用 GDI 在内存位图上合成「局部译文覆盖」与「文本卡片」，产物为 Top-Down BGRA，可直接交给贴图窗口。
//! - 译文只覆盖每行文字所在区域，背景取自该行边缘像素，保留原图其余图标与留白
//! - 全程临时 GDI 对象，函数返回前全部释放

use std::ffi::c_void;
use windows::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    CreateSolidBrush, DIB_RGB_COLORS, DT_CALCRECT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK, DeleteDC, FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY, DeleteObject, DrawTextW, FillRect, GdiFlush, GetTextExtentPoint32W,
    HDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::core::w;

/// 一行识别结果：原文 + 像素矩形（相对选区左上角）
#[derive(Clone, Debug)]
pub struct LineBox {
    pub text: String,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

struct Dib {
    dc: HDC,
    bits: *mut u8,
    w: i32,
    h: i32,
    hbm: windows::Win32::Graphics::Gdi::HBITMAP,
    old: windows::Win32::Graphics::Gdi::HGDIOBJ,
}

impl Dib {
    unsafe fn new(w: i32, h: i32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(hbm) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return None;
            };
            if bits.is_null() {
                let _ = DeleteObject(hbm.into());
                let _ = DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, hbm.into());
            Some(Self {
                dc,
                bits: bits as *mut u8,
                w,
                h,
                hbm,
                old,
            })
        }
    }

    fn bytes(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.hbm.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

#[inline]
fn colorref(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | ((g as u32) << 8) | ((b as u32) << 16))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// 取矩形外围 2px 环带的平均色作为行背景
fn sample_bg(px: &[u8], w: i32, h: i32, l: i32, t: i32, r: i32, b: i32) -> (u8, u8, u8) {
    let (mut sr, mut sg, mut sb, mut n) = (0u64, 0u64, 0u64, 0u64);
    let mut add = |x: i32, y: i32| {
        if x >= 0 && y >= 0 && x < w && y < h {
            let i = ((y * w + x) * 4) as usize;
            sb += px[i] as u64;
            sg += px[i + 1] as u64;
            sr += px[i + 2] as u64;
            n += 1;
        }
    };
    for x in (l - 2)..=(r + 2) {
        add(x, t - 2);
        add(x, t - 1);
        add(x, b);
        add(x, b + 1);
    }
    for y in t..b {
        add(l - 2, y);
        add(l - 1, y);
        add(r, y);
        add(r + 1, y);
    }
    if n == 0 {
        return (255, 255, 255);
    }
    ((sr / n) as u8, (sg / n) as u8, (sb / n) as u8)
}

/// 将译文逐行覆盖到原图上；`translated` 与 `lines` 一一对应
pub fn compose_translation(
    width: u32,
    height: u32,
    bgra: &[u8],
    lines: &[LineBox],
    translated: &[String],
) -> Option<Vec<u8>> {
    let (w, h) = (width as i32, height as i32);
    if w <= 0 || h <= 0 || bgra.len() < (w * h * 4) as usize || lines.len() != translated.len() {
        return None;
    }
    unsafe {
        let mut dib = Dib::new(w, h)?;
        dib.bytes().copy_from_slice(&bgra[..(w * h * 4) as usize]);
        SetBkMode(dib.dc, TRANSPARENT);

        for (ln, tr) in lines.iter().zip(translated.iter()) {
            let tr = tr.trim();
            if tr.is_empty() {
                continue;
            }
            let (l, t) = (ln.left.max(0), ln.top.max(0));
            let (r, b) = (ln.right.min(w), ln.bottom.min(h));
            if r - l < 4 || b - t < 6 {
                continue;
            }
            let (br, bg, bb) = sample_bg(bgra, w, h, l, t, r, b);
            let lum = (br as u32 * 299 + bg as u32 * 587 + bb as u32 * 114) / 1000;
            let (fr, fg, fb) = if lum > 140 { (24, 24, 24) } else { (250, 250, 250) };

            let txt = wide(tr);
            // 字号由行高决定，过宽则逐步缩小，直到放得下或达到下限
            let mut fh = ((b - t) as f32 * 0.84) as i32;
            fh = fh.clamp(10, 64);
            let mut need_w;
            let mut font;
            loop {
                font = CreateFontW(
                    -fh,
                    0,
                    0,
                    0,
                    500,
                    0,
                    0,
                    0,
                    FONT_CHARSET(1),
                    FONT_OUTPUT_PRECISION(0),
                    FONT_CLIP_PRECISION(0),
                    FONT_QUALITY(5),
                     0,
                    w!("Microsoft YaHei UI"),
                );
                let old = SelectObject(dib.dc, font.into());
                let mut sz = SIZE::default();
                let _ = GetTextExtentPoint32W(dib.dc, &txt, &mut sz);
                need_w = sz.cx;
                if need_w <= (r - l) + 8 || fh <= 10 {
                    let _ = SelectObject(dib.dc, old);
                    break;
                }
                let _ = SelectObject(dib.dc, old);
                let _ = DeleteObject(font.into());
                fh -= 1;
            }
            // 译文仍比原文宽时，向右侧延伸覆盖（不越出图像）
            let cover_r = (l + need_w + 6).max(r).min(w);
            let rc = RECT {
                left: l - 1,
                top: t - 1,
                right: cover_r + 1,
                bottom: b + 1,
            };
            let brush = CreateSolidBrush(colorref(br, bg, bb));
            FillRect(dib.dc, &rc, brush);
            let _ = DeleteObject(brush.into());

            let old = SelectObject(dib.dc, font.into());
            SetTextColor(dib.dc, colorref(fr, fg, fb));
            let mut trc = RECT {
                left: l,
                top: t,
                right: cover_r,
                bottom: b,
            };
            let mut buf = txt.clone();
            DrawTextW(
                dib.dc,
                &mut buf,
                &mut trc,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
            let _ = SelectObject(dib.dc, old);
            let _ = DeleteObject(font.into());
        }
        let _ = GdiFlush();
        let out = dib.bytes().to_vec();
        Some(out)
    }
}

/// 把一段文本渲染成白底卡片（用于「文本贴图」），返回 (w, h, bgra)
pub fn render_text_card(text: &str) -> Option<(u32, u32, Vec<u8>)> {
    let cleaned: String = text
        .chars()
        .filter(|&ch| !matches!(ch, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'))
        .collect();
    if cleaned.trim().is_empty() {
        return None;
    }
    let mut s: String = cleaned.chars().take(1500).collect();
    if cleaned.chars().count() > 1500 {
        s.push('…');
    }
    unsafe {
        let measure = CreateCompatibleDC(None);
        if measure.is_invalid() {
            return None;
        }
        let font = CreateFontW(
            -18,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            FONT_CHARSET(1),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(5),
             0,
            w!("Microsoft YaHei UI"),
        );
        let old = SelectObject(measure, font.into());
        let mut buf = wide(&s);
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 460,
            bottom: 0,
        };
        DrawTextW(measure, &mut buf, &mut rc, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        let _ = SelectObject(measure, old);
        let _ = DeleteDC(measure);

        let pad_l = 16;
        let pad_r = 36; // 右侧留出悬停 × 关闭按钮空间，避免遮挡文字
        let pad_v = 14;
        let cw = (rc.right - rc.left).clamp(140, 460) + pad_l + pad_r;
        let ch = (rc.bottom - rc.top).clamp(24, 900) + pad_v * 2;

        let Some(mut dib) = Dib::new(cw, ch) else {
            let _ = DeleteObject(font.into());
            return None;
        };
        let full = RECT {
            left: 0,
            top: 0,
            right: cw,
            bottom: ch,
        };
        let brush = CreateSolidBrush(colorref(255, 255, 255));
        FillRect(dib.dc, &full, brush);
        let _ = DeleteObject(brush.into());
        SetBkMode(dib.dc, TRANSPARENT);
        SetTextColor(dib.dc, colorref(31, 41, 55));
        let old = SelectObject(dib.dc, font.into());
        let mut trc = RECT {
            left: pad_l,
            top: pad_v,
            right: cw - pad_r,
            bottom: ch - pad_v,
        };
        let mut buf = wide(&s);
        DrawTextW(dib.dc, &mut buf, &mut trc, DT_WORDBREAK | DT_NOPREFIX);
        let _ = SelectObject(dib.dc, old);
        let _ = DeleteObject(font.into());
        let _ = GdiFlush();
        let out = dib.bytes().to_vec();
        Some((cw as u32, ch as u32, out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_text_card_skips_zero_width_blank() {
        assert!(render_text_card("   \u{200B}\u{FEFF}\r\n  ").is_none());
        let card = render_text_card("Wechat-PM(WECPM)");
        assert!(card.is_some());
    }
}
