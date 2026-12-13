//! 截图放大镜像素采样与 RGB/HEX 取色工具

/// 从全屏 BGRA 缓冲采样指定像素，返回 (R, G, B)
#[inline]
pub fn sample_rgb(bgra: &[u8], width: i32, height: i32, x: i32, y: i32) -> (u8, u8, u8) {
    let cx = x.clamp(0, width - 1);
    let cy = y.clamp(0, height - 1);
    let i = ((cy * width + cx) * 4) as usize;
    if i + 2 < bgra.len() {
        (bgra[i + 2], bgra[i + 1], bgra[i])
    } else {
        (0, 0, 0)
    }
}

/// 格式化标准 #RRGGBB 与 RGB(r, g, b)
pub fn format_hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}
