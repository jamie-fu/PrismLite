//! 纯 Rust 轻量二维码定位与解码（基于 rqrr，无 OpenCV / ZBar 依赖）
//! 多策略兜底：原图 → 反色（深色模式二维码）→ 放大 2× → 缩小 2× → 对比度拉伸；可一次识别多个二维码。

fn decode_gray(w: usize, h: usize, gray: &[u8], out: &mut Vec<String>) {
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| gray[y * w + x]);
    for grid in prepared.detect_grids() {
        if let Ok((_meta, content)) = grid.decode() {
            if !content.is_empty() && !out.contains(&content) {
                out.push(content);
            }
        }
    }
}

fn upscale2(w: usize, h: usize, g: &[u8]) -> Vec<u8> {
    let (nw, nh) = (w * 2, h * 2);
    let mut o = vec![0u8; nw * nh];
    for y in 0..nh {
        for x in 0..nw {
            o[y * nw + x] = g[(y / 2) * w + x / 2];
        }
    }
    o
}

fn downscale2(w: usize, h: usize, g: &[u8]) -> Vec<u8> {
    let (nw, nh) = (w / 2, h / 2);
    let mut o = vec![0u8; nw * nh];
    for y in 0..nh {
        for x in 0..nw {
            let s = g[2 * y * w + 2 * x] as u32
                + g[2 * y * w + 2 * x + 1] as u32
                + g[(2 * y + 1) * w + 2 * x] as u32
                + g[(2 * y + 1) * w + 2 * x + 1] as u32;
            o[y * nw + x] = (s / 4) as u8;
        }
    }
    o
}

fn stretch(g: &[u8]) -> Vec<u8> {
    let (mut lo, mut hi) = (255u8, 0u8);
    for &v in g {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    if hi <= lo + 20 {
        return g.to_vec();
    }
    let span = (hi - lo) as u32;
    g.iter()
        .map(|&v| (((v - lo) as u32 * 255) / span) as u8)
        .collect()
}

pub fn decode_qr_from_bgra(width: u32, height: u32, bgra: &[u8]) -> Option<String> {
    if width < 16 || height < 16 || bgra.len() < (width * height * 4) as usize {
        return None;
    }
    let w = width as usize;
    let h = height as usize;
    let mut gray = vec![0u8; w * h];
    for i in 0..(w * h) {
        let b = bgra[i * 4] as u32;
        let g = bgra[i * 4 + 1] as u32;
        let r = bgra[i * 4 + 2] as u32;
        gray[i] = ((r * 77 + g * 150 + b * 29) >> 8) as u8;
    }

    let mut found: Vec<String> = Vec::new();
    decode_gray(w, h, &gray, &mut found);

    if found.is_empty() {
        let inv: Vec<u8> = gray.iter().map(|v| 255 - v).collect();
        decode_gray(w, h, &inv, &mut found);
    }
    if found.is_empty() && w.max(h) <= 900 {
        let up = upscale2(w, h, &gray);
        decode_gray(w * 2, h * 2, &up, &mut found);
    }
    if found.is_empty() && w.min(h) >= 600 {
        let down = downscale2(w, h, &gray);
        decode_gray(w / 2, h / 2, &down, &mut found);
    }
    if found.is_empty() {
        let st = stretch(&gray);
        decode_gray(w, h, &st, &mut found);
    }

    if found.is_empty() {
        None
    } else {
        Some(found.join("\n"))
    }
}
