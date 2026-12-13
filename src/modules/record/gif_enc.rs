//! 零 FFmpeg 纯 Rust GIF89a 轻量编码器（基于 gif = "0.13"）
//! - 自动限制最大宽度避免 GIF 体积爆炸，退出立即 Drop 编码器与调色板

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;

pub struct GifRecorder {
    encoder: gif::Encoder<BufWriter<File>>,
    out_w: u16,
    out_h: u16,
    delay_cs: u16,
    rgba_buf: Vec<u8>,
}

impl GifRecorder {
    pub fn create(path: &Path, src_w: u32, src_h: u32, fps: u32) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        // 超过 960px 宽时等比缩放到 960px 以兼顾清晰度与极小体积
        let (out_w, out_h) = if src_w > 960 {
            let nh = ((src_h as u64 * 960) / src_w.max(1) as u64).max(16) as u16;
            (960u16, nh)
        } else {
            (src_w.max(16) as u16, src_h.max(16) as u16)
        };

        let file = File::create(path).map_err(|e| format!("创建 GIF 文件失败: {e}"))?;
        let mut encoder = gif::Encoder::new(BufWriter::new(file), out_w, out_h, &[])
            .map_err(|e| format!("初始化 GIF 编码器失败: {e}"))?;
        encoder
            .set_repeat(gif::Repeat::Infinite)
            .map_err(|e| e.to_string())?;

        let delay_cs = (100 / fps.clamp(5, 30)) as u16;
        Ok(Self {
            encoder,
            out_w,
            out_h,
            delay_cs,
            rgba_buf: vec![0u8; out_w as usize * out_h as usize * 4],
        })
    }

    /// 写入一帧 Top-Down 32bpp BGRA 画面（复用 rgba_buf 避免每帧堆分配）
    pub fn push_bgra_frame(&mut self, src_w: u32, src_h: u32, bgra: &[u8]) -> Result<(), String> {
        let ow = self.out_w as usize;
        let oh = self.out_h as usize;
        let rgba = &mut self.rgba_buf;

        for dy in 0..oh {
            let sy = (dy * src_h as usize) / oh.max(1);
            for dx in 0..ow {
                let sx = (dx * src_w as usize) / ow.max(1);
                let si = (sy * src_w as usize + sx) * 4;
                let di = (dy * ow + dx) * 4;
                if si + 3 < bgra.len() {
                    rgba[di] = bgra[si + 2];
                    rgba[di + 1] = bgra[si + 1];
                    rgba[di + 2] = bgra[si];
                    rgba[di + 3] = 255;
                }
            }
        }

        let mut frame = gif::Frame::from_rgba_speed(self.out_w, self.out_h, rgba, 15);
        frame.delay = self.delay_cs;
        self.encoder
            .write_frame(&frame)
            .map_err(|e| format!("写入 GIF 帧失败: {e}"))
    }
}
