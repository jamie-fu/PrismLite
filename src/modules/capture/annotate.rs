//! 矢量标注栈（矩形 / 箭头 / 画笔 / 马赛克 / 文字 / 撤销）与 BGRA 像素合成

use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, FONT_CHARSET, FONT_CLIP_PRECISION,
    FONT_OUTPUT_PRECISION, FONT_QUALITY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    TextOutW,
};
use windows::core::w;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Select,
    Rect,
    Ellipse,
    Arrow,
    Brush,
    Mosaic,
    Text,
    Number,
    Eraser,
}

#[derive(Clone, Debug)]
pub struct Stroke {
    pub kind: ToolKind,
    pub color: u32,     // 0xRRGGBB
    pub thickness: i32, // 2(细) | 3(中) | 6(粗)
    pub points: Vec<(i32, i32)>,
    pub text: String,
    pub number: u32,
    pub bold: bool,
    pub italic: bool,
    pub font_size: i32,
}

pub struct AnnotationStack {
    pub strokes: Vec<Stroke>,
    pub active_tool: ToolKind,
    pub active_color: u32,
    pub active_thickness: i32,
    pub active_bold: bool,
    pub active_italic: bool,
    pub active_font_size: i32,
}

impl AnnotationStack {
    pub fn new() -> Self {
        Self {
            strokes: Vec::new(),
            active_tool: ToolKind::Select,
            active_color: 0xEF4444, // 醒目朱红
            active_thickness: 3,
            active_bold: false,
            active_italic: false,
            active_font_size: 20,
        }
    }

    pub fn next_number(&self) -> u32 {
        self.strokes
            .iter()
            .filter(|s| s.kind == ToolKind::Number)
            .map(|s| s.number)
            .max()
            .unwrap_or(0)
            + 1
    }

    pub fn undo(&mut self) {
        self.strokes.pop();
    }

    /// 橡皮擦：删除最顶层与点 (x, y) 相交的标注（线条类按距离判定，其余按包围盒），返回是否有删除
    pub fn erase_at(&mut self, x: i32, y: i32) -> bool {
        let tol = 8.0f32;
        let hit = self.strokes.iter().rposition(|s| stroke_hit(s, x as f32, y as f32, tol));
        if let Some(i) = hit {
            self.strokes.remove(i);
            true
        } else {
            false
        }
    }

    /// 将所有标注矢量合成到裁剪后的 Top-Down BGRA 像素缓冲（坐标相对选区左上角 ox, oy）
    pub fn composite_onto_bgra(
        &self,
        bgra: &mut [u8],
        w: i32,
        h: i32,
        ox: i32,
        oy: i32,
    ) {
        for s in &self.strokes {
            if s.points.is_empty() {
                continue;
            }
            let r = ((s.color >> 16) & 0xFF) as u8;
            let g = ((s.color >> 8) & 0xFF) as u8;
            let b = (s.color & 0xFF) as u8;
            let thick = s.thickness.clamp(1, 10);

            match s.kind {
                ToolKind::Rect if s.points.len() >= 2 => {
                    let (x0, y0) = s.points[0];
                    let (x1, y1) = *s.points.last().unwrap();
                    let lx = (x0.min(x1) - ox).clamp(0, w - 1);
                    let rx = (x0.max(x1) - ox).clamp(0, w - 1);
                    let ty = (y0.min(y1) - oy).clamp(0, h - 1);
                    let by = (y0.max(y1) - oy).clamp(0, h - 1);
                    draw_rect_border(bgra, w, h, lx, ty, rx, by, thick, b, g, r);
                }
                ToolKind::Ellipse if s.points.len() >= 2 => {
                    let (x0, y0) = s.points[0];
                    let (x1, y1) = *s.points.last().unwrap();
                    let lx = x0.min(x1) - ox;
                    let rx = x0.max(x1) - ox;
                    let ty = y0.min(y1) - oy;
                    let by = y0.max(y1) - oy;
                    draw_ellipse_border(bgra, w, h, lx, ty, rx, by, thick, b, g, r);
                }
                ToolKind::Arrow if s.points.len() >= 2 => {
                    let (x0, y0) = s.points[0];
                    let (x1, y1) = *s.points.last().unwrap();
                    let ax = x0 - ox;
                    let ay = y0 - oy;
                    let bx = x1 - ox;
                    let by = y1 - oy;
                    draw_thick_line(bgra, w, h, ax, ay, bx, by, thick, b, g, r);
                    let dx = (bx - ax) as f32;
                    let dy = (by - ay) as f32;
                    let len = (dx * dx + dy * dy).sqrt().max(1.0);
                    let ux = dx / len;
                    let uy = dy / len;
                    let head = 14.0f32;
                    let wing = 7.0f32;
                    let p1x = (bx as f32 - ux * head + uy * wing) as i32;
                    let p1y = (by as f32 - uy * head - ux * wing) as i32;
                    let p2x = (bx as f32 - ux * head - uy * wing) as i32;
                    let p2y = (by as f32 - uy * head + ux * wing) as i32;
                    draw_thick_line(bgra, w, h, bx, by, p1x, p1y, 3, b, g, r);
                    draw_thick_line(bgra, w, h, bx, by, p2x, p2y, 3, b, g, r);
                    draw_thick_line(bgra, w, h, p1x, p1y, p2x, p2y, 2, b, g, r);
                }
                ToolKind::Brush => {
                    for seg in s.points.windows(2) {
                        draw_thick_line(
                            bgra,
                            w,
                            h,
                            seg[0].0 - ox,
                            seg[0].1 - oy,
                            seg[1].0 - ox,
                            seg[1].1 - oy,
                            thick,
                            b,
                            g,
                            r,
                        );
                    }
                }
                ToolKind::Mosaic if s.points.len() >= 2 => {
                    let (x0, y0) = s.points[0];
                    let (x1, y1) = *s.points.last().unwrap();
                    let lx = (x0.min(x1) - ox).clamp(0, w - 1);
                    let rx = (x0.max(x1) - ox).clamp(0, w - 1);
                    let ty = (y0.min(y1) - oy).clamp(0, h - 1);
                    let by = (y0.max(y1) - oy).clamp(0, h - 1);
                    let blk = match thick {
                        1..=2 => 6,
                        3..=4 => 10,
                        _ => 16,
                    };
                    apply_mosaic(bgra, w, h, lx, ty, rx, by, blk);
                }
                ToolKind::Text if !s.text.is_empty() => {
                    let (tx, ty) = s.points[0];
                    render_text_onto_bgra(
                        bgra,
                        w,
                        h,
                        tx - ox,
                        ty - oy,
                        &s.text,
                        s.color,
                        s.font_size,
                        s.bold,
                        s.italic,
                    );
                }
                ToolKind::Number => {
                    let (nx, ny) = s.points[0];
                    let cx = nx - ox;
                    let cy = ny - oy;
                    fill_circle_bgra(bgra, w, h, cx, cy, 13, b, g, r);
                    let num_s = s.number.to_string();
                    let tx = cx - (num_s.len() as i32 * 5);
                    let ty = cy - 9;
                    render_text_onto_bgra(bgra, w, h, tx, ty, &num_s, 0xFFFFFF, 20, true, false);
                }
                _ => {}
            }
        }
    }
}

/// 将文字标注通过离屏 GDI DIBSection 锐利渲染并合成进 BGRA 缓冲（支持中英文）
fn render_text_onto_bgra(
    bgra: &mut [u8],
    w: i32,
    h: i32,
    x: i32,
    y: i32,
    text: &str,
    color_rgb: u32,
    font_size: i32,
    bold: bool,
    italic: bool,
) {
    if w <= 0 || h <= 0 || text.is_empty() {
        return;
    }
    unsafe {
        let mem_dc = CreateCompatibleDC(None);
        if mem_dc.is_invalid() {
            return;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // Top-Down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits_ptr = std::ptr::null_mut();
        let Ok(hbm) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) else {
            let _ = DeleteDC(mem_dc);
            return;
        };
        if bits_ptr.is_null() {
            let _ = DeleteObject(hbm.into());
            let _ = DeleteDC(mem_dc);
            return;
        }

        let byte_len = (w * h * 4) as usize;
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits_ptr as *mut u8, byte_len);

        let old_bm = SelectObject(mem_dc, hbm.into());
        let font = CreateFontW(
            -(font_size.clamp(10, 72)),
            0,
            0,
            0,
            if bold { 700 } else { 400 },
            if italic { 1 } else { 0 },
            0,
            0,
            FONT_CHARSET(1),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(5),
            0,
            w!("Microsoft YaHei UI"),
        );
        let old_font = SelectObject(mem_dc, font.into());
        SetBkMode(mem_dc, TRANSPARENT);
        let r = (color_rgb >> 16) & 0xFF;
        let g = (color_rgb >> 8) & 0xFF;
        let b = color_rgb & 0xFF;
        SetTextColor(mem_dc, COLORREF((b << 16) | (g << 8) | r));

        let wide: Vec<u16> = text.encode_utf16().collect();
        let _ = TextOutW(mem_dc, x, y, &wide);

        std::ptr::copy_nonoverlapping(bits_ptr as *const u8, bgra.as_mut_ptr(), byte_len);
        // 确保 Alpha 通道保持不透明
        for chunk in bgra.chunks_exact_mut(4) {
            chunk[3] = 255;
        }

        let _ = SelectObject(mem_dc, old_font);
        let _ = SelectObject(mem_dc, old_bm);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(hbm.into());
        let _ = DeleteDC(mem_dc);
        let _ = RECT::default();
    }
}

fn set_px(bgra: &mut [u8], w: i32, h: i32, x: i32, y: i32, b: u8, g: u8, r: u8) {
    if x < 0 || y < 0 || x >= w || y >= h {
        return;
    }
    let i = ((y * w + x) * 4) as usize;
    if i + 3 < bgra.len() {
        bgra[i] = b;
        bgra[i + 1] = g;
        bgra[i + 2] = r;
        bgra[i + 3] = 255;
    }
}

fn draw_rect_border(
    bgra: &mut [u8],
    w: i32,
    h: i32,
    lx: i32,
    ty: i32,
    rx: i32,
    by: i32,
    t: i32,
    b: u8,
    g: u8,
    r: u8,
) {
    for k in 0..t {
        for x in lx..=rx {
            set_px(bgra, w, h, x, ty + k, b, g, r);
            set_px(bgra, w, h, x, by - k, b, g, r);
        }
        for y in ty..=by {
            set_px(bgra, w, h, lx + k, y, b, g, r);
            set_px(bgra, w, h, rx - k, y, b, g, r);
        }
    }
}

fn draw_ellipse_border(
    bgra: &mut [u8],
    w: i32,
    h: i32,
    lx: i32,
    ty: i32,
    rx: i32,
    by: i32,
    t: i32,
    b: u8,
    g: u8,
    r: u8,
) {
    let rx_f = ((rx - lx) as f32 * 0.5).max(1.0);
    let ry_f = ((by - ty) as f32 * 0.5).max(1.0);
    let cx = (lx + rx) as f32 * 0.5;
    let cy = (ty + by) as f32 * 0.5;
    let steps = ((rx_f + ry_f) * 4.0).clamp(64.0, 2000.0) as i32;
    let rad = (t / 2).max(0);
    for i in 0..=steps {
        let ang = (i as f32 / steps as f32) * std::f32::consts::TAU;
        let px = (cx + rx_f * ang.cos()).round() as i32;
        let py = (cy + ry_f * ang.sin()).round() as i32;
        for dy in -rad..=rad {
            for dx in -rad..=rad {
                set_px(bgra, w, h, px + dx, py + dy, b, g, r);
            }
        }
    }
}

fn draw_thick_line(
    bgra: &mut [u8],
    w: i32,
    h: i32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    radius: i32,
    b: u8,
    g: u8,
    r: u8,
) {
    let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
    for i in 0..=steps {
        let px = x0 + (x1 - x0) * i / steps;
        let py = y0 + (y1 - y0) * i / steps;
        for dy in -radius / 2..=radius / 2 {
            for dx in -radius / 2..=radius / 2 {
                set_px(bgra, w, h, px + dx, py + dy, b, g, r);
            }
        }
    }
}

fn fill_circle_bgra(
    bgra: &mut [u8],
    w: i32,
    h: i32,
    cx: i32,
    cy: i32,
    radius: i32,
    b: u8,
    g: u8,
    r: u8,
) {
    let rr = radius * radius;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx * dx + dy * dy <= rr {
                set_px(bgra, w, h, cx + dx, cy + dy, b, g, r);
            }
        }
    }
}

fn apply_mosaic(bgra: &mut [u8], w: i32, h: i32, lx: i32, ty: i32, rx: i32, by: i32, block: i32) {
    let mut y = ty;
    while y <= by {
        let mut x = lx;
        while x <= rx {
            let cx = (x + block / 2).min(rx).clamp(0, w - 1);
            let cy = (y + block / 2).min(by).clamp(0, h - 1);
            let ci = ((cy * w + cx) * 4) as usize;
            if ci + 3 < bgra.len() {
                let (b, g, r) = (bgra[ci], bgra[ci + 1], bgra[ci + 2]);
                for py in y..(y + block).min(by + 1) {
                    for px in x..(x + block).min(rx + 1) {
                        set_px(bgra, w, h, px, py, b, g, r);
                    }
                }
            }
            x += block;
        }
        y += block;
    }
}

fn dist_seg(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let l2 = dx * dx + dy * dy;
    let t = if l2 <= 0.0 { 0.0 } else { (((px - ax) * dx + (py - ay) * dy) / l2).clamp(0.0, 1.0) };
    let (cx, cy) = (ax + t * dx, ay + t * dy);
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

/// 橡皮擦命中测试
fn stroke_hit(s: &Stroke, x: f32, y: f32, tol: f32) -> bool {
    let tol = tol + s.thickness as f32 * 0.5;
    let pts: Vec<(f32, f32)> = s.points.iter().map(|&(a, b)| (a as f32, b as f32)).collect();
    if pts.is_empty() {
        return false;
    }
    let first = pts[0];
    let last = *pts.last().unwrap();
    match s.kind {
        ToolKind::Brush => pts.windows(2).any(|w| dist_seg(x, y, w[0].0, w[0].1, w[1].0, w[1].1) <= tol)
            || (pts.len() == 1 && (x - first.0).hypot(y - first.1) <= tol),
        ToolKind::Arrow => dist_seg(x, y, first.0, first.1, last.0, last.1) <= tol,
        ToolKind::Rect => {
            let (l, r, t, b) = (first.0.min(last.0), first.0.max(last.0), first.1.min(last.1), first.1.max(last.1));
            dist_seg(x, y, l, t, r, t) <= tol
                || dist_seg(x, y, r, t, r, b) <= tol
                || dist_seg(x, y, r, b, l, b) <= tol
                || dist_seg(x, y, l, b, l, t) <= tol
        }
        ToolKind::Ellipse => {
            let (l, r, t, b) = (first.0.min(last.0), first.0.max(last.0), first.1.min(last.1), first.1.max(last.1));
            let (cx, cy) = ((l + r) * 0.5, (t + b) * 0.5);
            let (rx, ry) = (((r - l) * 0.5).max(1.0), ((b - t) * 0.5).max(1.0));
            let k = (((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2)).sqrt();
            (k - 1.0).abs() * rx.min(ry) <= tol
        }
        ToolKind::Number => (x - first.0).hypot(y - first.1) <= 14.0 + tol,
        _ => {
            // 马赛克 / 文字：按包围盒
            let (l, r, t, b) = if s.kind == ToolKind::Text {
                (first.0, first.0 + (s.text.chars().count() as f32 * 16.0).max(16.0), first.1, first.1 + 24.0)
            } else {
                (first.0.min(last.0), first.0.max(last.0), first.1.min(last.1), first.1.max(last.1))
            };
            x >= l - 2.0 && x <= r + 2.0 && y >= t - 2.0 && y <= b + 2.0
        }
    }
}
