//! Windows 原生 WinRT 离线 OCR（Windows.Media.Ocr）
//! - 零外部模型下载、零安装包体积增量
//! - 针对暗色主题/代码截图自动执行「灰度化 + 暗底反相 + 自适应对比度拉伸 + 双线性放大 + 补白边」
//! - 基于 Word BoundingRect 重新做水平行聚类与间距判空，修复 WinRT 乱拆行和误插空格问题
//! - 识别结束后立刻 Drop OcrEngine 与 SoftwareBitmap，绝不常驻内存

use super::overlay::LineBox;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::core::Result;

const MAX_OCR_SIDE: u32 = 3600;
const OCR_PAD_PX: u32 = 32;

#[derive(Clone, Debug)]
pub struct OcrResult {
    pub full_text: String,
    #[allow(dead_code)]
    pub lines: Vec<String>,
    /// 每行文字的像素包围盒（已映射回原选区坐标，用于原位译文覆盖）
    pub boxes: Vec<LineBox>,
}

struct OcrWord {
    text: String,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

/// 对 Top-Down 32bpp BGRA 位图执行系统离线 OCR（优先调度本地 PP-OCRv6，缺失时自动回退 WinRT OCR）
pub fn recognize_bgra(width: u32, height: u32, bgra: &[u8]) -> Result<OcrResult> {
    if width == 0 || height == 0 || bgra.len() < (width * height * 4) as usize {
        return Ok(OcrResult {
            full_text: String::new(),
            lines: Vec::new(),
            boxes: Vec::new(),
        });
    }

    // 优先使用可选高精度独立插件 prism-ocr.exe（PP-OCRv6），未安装时无缝回退 WinRT OCR
    if super::paddle_ocr::find_helper_and_models().is_some() {
        if let Ok(res) = super::paddle_ocr::recognize_bgra(width, height, bgra) {
            if !res.full_text.trim().is_empty() {
                return Ok(res);
            }
        }
    }

    recognize_bgra_winrt(width, height, bgra)
}

/// 仅调用 Windows 原生 WinRT OCR（作为未放置 PP-OCR 模型时的无依赖兜底）
pub fn recognize_bgra_winrt(width: u32, height: u32, bgra: &[u8]) -> Result<OcrResult> {
    let engine = create_best_ocr_engine()?;
    let is_dark = estimate_is_dark(width, height, bgra);

    let mut res = if is_dark {
        // 暗色主题/代码图：优先用反相 + 对比度拉伸 + 放大增强图（白底黑字最稳）
        let (scale, pad, eff_w, eff_h, pre_buf) = preprocess_for_ocr(width, height, bgra);
        let enhanced = run_engine_once(&engine, width, height, eff_w, eff_h, scale, pad, &pre_buf)?;
        if enhanced.full_text.trim().is_empty() {
            let src_len = (width * height * 4) as usize;
            run_engine_once(&engine, width, height, width, height, 1.0, 0.0, &bgra[..src_len])?
        } else {
            enhanced
        }
    } else {
        // 亮底图（网页/聊天/文档中文截图）：先用「零插值、零拉伸、仅补白边」的清晰原图，
        // 避免对比度拉伸与双线性放大把汉字笔画拉软误识为日文假名或异体字
        let (pad, eff_w, eff_h, padded) = pad_original_bgra(width, height, bgra, 16);
        let direct = run_engine_once(&engine, width, height, eff_w, eff_h, 1.0, pad, &padded)?;
        let direct_bad = direct.full_text.trim().is_empty() || has_suspicious_kana(&direct.full_text);
        if direct_bad {
            let (scale, epad, ew, eh, pre_buf) = preprocess_for_ocr(width, height, bgra);
            let enhanced = run_engine_once(&engine, width, height, ew, eh, scale, epad, &pre_buf)?;
            if direct.full_text.trim().is_empty()
                || (!enhanced.full_text.trim().is_empty()
                    && !has_suspicious_kana(&enhanced.full_text)
                    && has_suspicious_kana(&direct.full_text))
            {
                enhanced
            } else {
                direct
            }
        } else {
            direct
        }
    };

    // 最终兜底：防止极小图补边后反而空结果
    if res.full_text.trim().is_empty() {
        let src_len = (width * height * 4) as usize;
        res = run_engine_once(&engine, width, height, width, height, 1.0, 0.0, &bgra[..src_len])?;
    }

    drop(engine);
    Ok(res)
}

fn estimate_is_dark(width: u32, height: u32, bgra: &[u8]) -> bool {
    let sw = width as usize;
    let sh = height as usize;
    let mut border_sum = 0u64;
    let mut border_cnt = 0u64;
    for y in 0..sh {
        let on_y_edge = y < 4 || y + 4 >= sh;
        for x in 0..sw {
            if !on_y_edge && x >= 4 && x + 4 < sw {
                continue;
            }
            let si = (y * sw + x) * 4;
            let b = bgra[si] as u32;
            let g = bgra[si + 1] as u32;
            let r = bgra[si + 2] as u32;
            let lum = ((r * 299 + g * 587 + b * 114 + 500) / 1000).min(255) as u64;
            border_sum += lum;
            border_cnt += 1;
        }
    }
    border_cnt > 0 && (border_sum / border_cnt) < 128
}

/// 仅给亮底原图四周补一圈浅白边距并规范 Alpha=255，完全保留原始清晰汉字笔画
fn pad_original_bgra(width: u32, height: u32, bgra: &[u8], pad: u32) -> (f32, u32, u32, Vec<u8>) {
    let sw = width as usize;
    let sh = height as usize;
    let pd = pad as usize;
    let eff_w = width + pad * 2;
    let eff_h = height + pad * 2;
    let dw = eff_w as usize;
    let mut out = vec![255u8; (eff_w * eff_h * 4) as usize];
    for sy in 0..sh {
        let s_row = sy * sw * 4;
        let d_row = (pd + sy) * dw * 4 + pd * 4;
        out[d_row..d_row + sw * 4].copy_from_slice(&bgra[s_row..s_row + sw * 4]);
        for x in 0..sw {
            out[d_row + x * 4 + 3] = 255;
        }
    }
    (pad as f32, eff_w, eff_h, out)
}

/// 判断识别结果中是否混入了异常的日文假名（简体中文图被误判成日文时常见）
fn has_suspicious_kana(s: &str) -> bool {
    s.chars()
        .any(|c| ('\u{3040}'..='\u{309F}').contains(&c) || ('\u{30A0}'..='\u{30FF}').contains(&c))
}

fn run_engine_once(
    engine: &OcrEngine,
    orig_w: u32,
    orig_h: u32,
    eff_w: u32,
    eff_h: u32,
    scale: f32,
    pad: f32,
    bgra: &[u8],
) -> Result<OcrResult> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(bgra)?;
    let ibuf = writer.DetachBuffer()?;

    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &ibuf,
        BitmapPixelFormat::Bgra8,
        eff_w as i32,
        eff_h as i32,
        BitmapAlphaMode::Ignore,
    )?;

    let res = engine.RecognizeAsync(&bitmap)?.get()?;

    // 收集全部 Word 及其 BoundingRect，按垂直位置重新聚成水平行（修复 WinRT 把长代码行拆成多行的问题）
    let mut all_words: Vec<OcrWord> = Vec::new();
    if let Ok(winrt_lines) = res.Lines() {
        let n = winrt_lines.Size().unwrap_or(0);
        for i in 0..n {
            if let Ok(line) = winrt_lines.GetAt(i) {
                if let Ok(words) = line.Words() {
                    let wn = words.Size().unwrap_or(0);
                    for k in 0..wn {
                        if let Ok(w) = words.GetAt(k) {
                            let text = w.Text().map(|h| h.to_string()).unwrap_or_default();
                            if text.trim().is_empty() {
                                continue;
                            }
                            if let Ok(rc) = w.BoundingRect() {
                                all_words.push(OcrWord {
                                    text,
                                    l: rc.X,
                                    t: rc.Y,
                                    r: rc.X + rc.Width,
                                    b: rc.Y + rc.Height,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    let (lines, boxes) = if !all_words.is_empty() {
        merge_words_into_lines(all_words, orig_w, orig_h, scale, pad)
    } else {
        let fallback = clean_cjk_spaces(&res.Text().map(|h| h.to_string()).unwrap_or_default());
        if fallback.trim().is_empty() {
            (Vec::new(), Vec::new())
        } else {
            let ls: Vec<String> = fallback
                .lines()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            (ls, Vec::new())
        }
    };

    let full_text = lines.join("\n");

    drop(res);
    drop(bitmap);
    drop(ibuf);
    drop(writer);

    Ok(OcrResult {
        full_text,
        lines,
        boxes,
    })
}

/// 预处理流水线：
/// - 基于边界与采样亮度自动识别暗色背景（IDE 深色主题/终端），反相成白底黑字
/// - 使用温和分位对比度拉伸突出彩色语法高亮与细小符号（如 `=`、`:`、`}`）
/// - 对中小尺寸截图使用双线性插值 2×/3× 放大并补 24px 纯白留边
fn preprocess_for_ocr(width: u32, height: u32, bgra: &[u8]) -> (f32, f32, u32, u32, Vec<u8>) {
    let sw = width as usize;
    let sh = height as usize;

    // 1. 计算灰度并估算背景亮度（偏重图像四周边缘像素，对代码/弹窗截图更稳）
    let mut gray = vec![0u8; sw * sh];
    let mut border_sum = 0u64;
    let mut border_cnt = 0u64;
    let mut hist = [0u32; 256];

    for y in 0..sh {
        let row = y * sw;
        let on_y_edge = y < 4 || y + 4 >= sh;
        for x in 0..sw {
            let si = (row + x) * 4;
            let b = bgra[si] as u32;
            let g = bgra[si + 1] as u32;
            let r = bgra[si + 2] as u32;
            // 感知亮度（BT.601），同时给暗底彩色字保留足够信号强度
            let lum = ((r * 299 + g * 587 + b * 114 + 500) / 1000).min(255) as u8;
            gray[row + x] = lum;
            hist[lum as usize] += 1;
            if on_y_edge || x < 4 || x + 4 >= sw {
                border_sum += lum as u64;
                border_cnt += 1;
            }
        }
    }

    let bg_avg = if border_cnt > 0 {
        (border_sum / border_cnt) as u8
    } else {
        255
    };
    let is_dark = bg_avg < 128;

    // 2. 暗底图反相，统一转换为 WinRT 最擅长的「白底深字」
    if is_dark {
        for v in &mut gray {
            *v = 255 - *v;
        }
        hist.reverse();
    }

    // 3. 温和线性色阶拉伸：增强暗底彩色语法高亮（蓝/紫/绿/灰）转换为黑字后的对比度
    let total = (sw * sh) as u32;
    let lo_target = (total / 200).max(1); // 0.5% 黑场
    let hi_target = total.saturating_sub((total / 50).max(1)); // 98% 白场
    let mut acc = 0u32;
    let mut lo = 0u8;
    let mut hi = 255u8;
    let mut got_lo = false;
    for i in 0..256usize {
        acc += hist[i];
        if !got_lo && acc >= lo_target {
            lo = i as u8;
            got_lo = true;
        }
        if acc >= hi_target {
            hi = i as u8;
            break;
        }
    }

    // 避免纯白/纯色图除零或把微弱背景噪点拉爆
    if hi > lo.saturating_add(24) {
        let span = (hi - lo) as f32;
        for v in &mut gray {
            let norm = ((*v as f32 - lo as f32) / span).clamp(0.0, 1.0);
            *v = (norm * 255.0).round() as u8;
        }
    }

    // 4. 计算双线性放大倍数（上限保护 3600px，避免 4K 全屏图爆内存）
    // 中小尺寸截图（尤其 100% 缩放的 IDE/网页代码图）3× 放大可显著减少 WinRT 漏掉细标点和误判 o/0、l/1
    let max_side = width.max(height);
    let want_scale = if max_side <= 1800 { 2u32 } else { 1u32 };
    let mut scale = want_scale;
    while scale > 1 && (width * scale + OCR_PAD_PX * 2 > MAX_OCR_SIDE || height * scale + OCR_PAD_PX * 2 > MAX_OCR_SIDE) {
        scale -= 1;
    }

    let pad = OCR_PAD_PX;
    let eff_w = width * scale + pad * 2;
    let eff_h = height * scale + pad * 2;
    let dw = eff_w as usize;
    let pd = pad as usize;
    let mut out = vec![255u8; (eff_w * eff_h * 4) as usize];

    if scale == 1 {
        for sy in 0..sh {
            for sx in 0..sw {
                let v = gray[sy * sw + sx];
                let di = ((pd + sy) * dw + (pd + sx)) * 4;
                out[di] = v;
                out[di + 1] = v;
                out[di + 2] = v;
                out[di + 3] = 255;
            }
        }
    } else {
        let out_w = width * scale;
        let out_h = height * scale;
        let inv_s = 1.0 / scale as f32;
        for oy in 0..out_h as usize {
            let fy = ((oy as f32 + 0.5) * inv_s - 0.5).clamp(0.0, (sh - 1) as f32);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let wy = fy - y0 as f32;
            let wy0 = 1.0 - wy;
            for ox in 0..out_w as usize {
                let fx = ((ox as f32 + 0.5) * inv_s - 0.5).clamp(0.0, (sw - 1) as f32);
                let x0 = fx.floor() as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let wx = fx - x0 as f32;
                let wx0 = 1.0 - wx;

                let p00 = gray[y0 * sw + x0] as f32;
                let p10 = gray[y0 * sw + x1] as f32;
                let p01 = gray[y1 * sw + x0] as f32;
                let p11 = gray[y1 * sw + x1] as f32;
                let top = p00 * wx0 + p10 * wx;
                let bot = p01 * wx0 + p11 * wx;
                let v = (top * wy0 + bot * wy).round().clamp(0.0, 255.0) as u8;

                let di = ((pd + oy) * dw + (pd + ox)) * 4;
                out[di] = v;
                out[di + 1] = v;
                out[di + 2] = v;
                out[di + 3] = 255;
            }
        }
    }

    (scale as f32, pad as f32, eff_w, eff_h, out)
}

/// 按 Word 垂直中心聚类成水平行，并按 X 坐标升序及物理间隙智能拼接空格
fn merge_words_into_lines(
    mut words: Vec<OcrWord>,
    orig_w: u32,
    orig_h: u32,
    scale: f32,
    pad: f32,
) -> (Vec<String>, Vec<LineBox>) {
    words.sort_by(|a, b| {
        let ca = (a.t + a.b) * 0.5;
        let cb = (b.t + b.b) * 0.5;
        ca.partial_cmp(&cb)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.l.partial_cmp(&b.l).unwrap_or(std::cmp::Ordering::Equal))
    });

    let mut groups: Vec<Vec<OcrWord>> = Vec::new();
    for w in words {
        let cy = (w.t + w.b) * 0.5;
        let wh = (w.b - w.t).max(1.0);
        let mut matched: Option<usize> = None;
        for (gi, g) in groups.iter().enumerate().rev() {
            let avg_cy: f32 = g.iter().map(|x| (x.t + x.b) * 0.5).sum::<f32>() / g.len() as f32;
            let avg_h: f32 = g.iter().map(|x| (x.b - x.t).max(1.0)).sum::<f32>() / g.len() as f32;
            if (cy - avg_cy).abs() <= avg_h.max(wh) * 0.55 {
                matched = Some(gi);
                break;
            }
        }
        if let Some(gi) = matched {
            groups[gi].push(w);
        } else {
            groups.push(vec![w]);
        }
    }

    // 行按顶部 Y 坐标从上到下排序
    groups.sort_by(|ga, gb| {
        let ya: f32 = ga.iter().map(|x| x.t).sum::<f32>() / ga.len() as f32;
        let yb: f32 = gb.iter().map(|x| x.t).sum::<f32>() / gb.len() as f32;
        ya.partial_cmp(&yb).unwrap_or(std::cmp::Ordering::Equal)
    });

    let inv_scale = 1.0 / scale.max(1.0);
    let mut lines = Vec::with_capacity(groups.len());
    let mut boxes = Vec::with_capacity(groups.len());

    for mut g in groups {
        g.sort_by(|a, b| a.l.partial_cmp(&b.l).unwrap_or(std::cmp::Ordering::Equal));

        let mut line_text = String::new();
        let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, 0f32, 0f32);
        let mut prev: Option<&OcrWord> = None;

        for w in &g {
            l = l.min(w.l);
            t = t.min(w.t);
            r = r.max(w.r);
            b = b.max(w.b);

            if let Some(p) = prev {
                let prev_last = p.text.chars().last().unwrap_or(' ');
                let curr_first = w.text.chars().next().unwrap_or(' ');
                let gap = w.l - p.r;
                let ref_h = (p.b - p.t).min(w.b - w.t).max(1.0);
                // 紧挨着的标点/拆分英文（如 `con` + `st`、`E` + `rror`、`.` + `data`）不插空格；中文相邻不插空格
                let no_space_pair = is_cjk(prev_last) || is_cjk(curr_first);
                let tight_gap = gap < ref_h * 0.24;
                let punct_attach = matches!(curr_first, '.' | ',' | ';' | ':' | ')' | ']' | '}')
                    || matches!(prev_last, '(' | '[' | '{' | '.');
                if !no_space_pair && !tight_gap && !punct_attach {
                    line_text.push(' ');
                }
            }
            line_text.push_str(&w.text);
            prev = Some(w);
        }

        let cleaned = normalize_mixed_text(&line_text);
        if !cleaned.trim().is_empty() {
            if r > l && b > t {
                let ol = ((l - pad) * inv_scale).floor().max(0.0) as i32;
                let ot = ((t - pad) * inv_scale).floor().max(0.0) as i32;
                let or = ((r - pad) * inv_scale).ceil().min(orig_w as f32) as i32;
                let ob = ((b - pad) * inv_scale).ceil().min(orig_h as f32) as i32;
                if or > ol && ob > ot {
                    boxes.push(LineBox {
                        text: cleaned.clone(),
                        left: ol,
                        top: ot,
                        right: or,
                        bottom: ob,
                    });
                }
            }
            lines.push(cleaned);
        }
    }

    (lines, boxes)
}

fn create_best_ocr_engine() -> Result<OcrEngine> {
    // 优先明确选择简体中文引擎，避免系统装有多语种包（如 ja-JP）时被错选成日文识别
    if let Ok(langs) = OcrEngine::AvailableRecognizerLanguages() {
        let count = langs.Size().unwrap_or(0);
        for target in ["zh-Hans-CN", "zh-Hans", "zh-CN", "zh"] {
            for i in 0..count {
                if let Ok(lang) = langs.GetAt(i) {
                    let tag = lang.LanguageTag().map(|h| h.to_string()).unwrap_or_default();
                    if tag.eq_ignore_ascii_case(target)
                        || (target == "zh" && tag.to_ascii_lowercase().starts_with("zh"))
                    {
                        if let Ok(e) = OcrEngine::TryCreateFromLanguage(&lang) {
                            return Ok(e);
                        }
                    }
                }
            }
        }
    }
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

fn is_cjk(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
        || ('\u{3000}'..='\u{303F}').contains(&c)
        || ('\u{FF00}'..='\u{FFEF}').contains(&c)
}

fn is_han(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

/// 针对 WinRT 中文 OCR 包的通用后处理：
/// 1) 去掉汉字之间被硬插的多余空格；
/// 2) 恢复英文单词内部被误识为 `。` 的 `o`（如 `Err。r` -> `Error`）；
/// 3) 仅在左右都不是汉字的英文/代码语境下，将全角标点 `？：（）！；，` 还原为半角标点
fn normalize_mixed_text(s: &str) -> String {
    let base = clean_cjk_spaces(s);
    let chars: Vec<char> = base.chars().collect();
    let mut out = String::with_capacity(base.len());
    for (i, &c) in chars.iter().enumerate() {
        let prev = if i > 0 { chars[i - 1] } else { ' ' };
        let next = if i + 1 < chars.len() { chars[i + 1] } else { ' ' };
        let near_han = is_han(prev) || is_han(next);

        if c == '。' && prev.is_ascii_alphabetic() && next.is_ascii_alphabetic() {
            out.push('o');
            continue;
        }
        let mapped = if !near_han {
            match c {
                '？' => '?',
                '：' => ':',
                '（' => '(',
                '）' => ')',
                '！' => '!',
                '；' => ';',
                '，' => ',',
                _ => c,
            }
        } else {
            c
        };
        out.push(mapped);
    }
    out
}

/// 去除 WinRT 中文 OCR 自动在汉字之间插入的多余空格（保留英文单词间空格）
fn clean_cjk_spaces(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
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
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        TextOutW,
    };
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

    #[test]
    fn ocr_recognizes_dark_code_screenshot() {
        let w = 841i32;
        let h = 141i32;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let hbm = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let old = SelectObject(dc, hbm.into());
            // 暗色背景 #1E1E1E
            let slice = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
            for px in slice.chunks_exact_mut(4) {
                px[0] = 0x1E;
                px[1] = 0x1E;
                px[2] = 0x1E;
                px[3] = 255;
            }
            let font = windows::Win32::Graphics::Gdi::CreateFontW(
                -15,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                windows::Win32::Graphics::Gdi::FONT_CHARSET(1),
                windows::Win32::Graphics::Gdi::FONT_OUTPUT_PRECISION(0),
                windows::Win32::Graphics::Gdi::FONT_CLIP_PRECISION(0),
                windows::Win32::Graphics::Gdi::FONT_QUALITY(5),
                0,
                windows::core::w!("Consolas"),
            );
            let old_f = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00D4_D4D4));

            let lines = [
                "function getResponseBlob(response) {",
                "  const blob = response?.data instanceof Blob ? response.data : response",
                "  if (!(blob instanceof Blob)) throw new Error('附件接口未返回有效文件。')",
                "  return blob",
                "}",
            ];
            for (i, line) in lines.iter().enumerate() {
                let wide: Vec<u16> = line.encode_utf16().collect();
                let _ = TextOutW(dc, 12, 16 + i as i32 * 22, &wide);
            }
            bgra.copy_from_slice(slice);
            let _ = SelectObject(dc, old_f);
            let _ = SelectObject(dc, old);
            let _ = DeleteObject(font.into());
            let _ = DeleteObject(hbm.into());
            let _ = DeleteDC(dc);
        }

        let ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
        let res = recognize_bgra(w as u32, h as u32, &bgra).expect("winrt ocr");
        if ok {
            unsafe { CoUninitialize(); }
        }
        println!("DARK CODE OCR:\n{}", res.full_text);
        assert!(res.full_text.contains("getResponse"), "got: {}", res.full_text);
        assert!(res.full_text.contains("const blob ="), "got: {}", res.full_text);
        assert!(res.full_text.contains("instanceof"), "got: {}", res.full_text);
        assert!(res.full_text.contains("Error("), "got: {}", res.full_text);
        assert!(res.full_text.contains("附件接口未返回有效文件"), "got: {}", res.full_text);
        assert!(res.full_text.contains("return blob"), "got: {}", res.full_text);
        assert!(res.lines.len() <= 5, "should not shatter lines, got {} lines:\n{}", res.lines.len(), res.full_text);
    }
}
