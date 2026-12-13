//! 录屏鼠标点击波纹特效与边录边画轨迹合成
//! - 录制期间收集鼠标点击事件时间戳，在帧缓冲中叠加柔和钴蓝扩散圆环

use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

#[derive(Clone)]
pub struct ClickRipple {
    pub x: i32,
    pub y: i32,
    pub at: Instant,
}

#[derive(Clone, Default)]
pub struct RippleTracker {
    ripples: Arc<Mutex<Vec<ClickRipple>>>,
    prev_down: bool,
}

impl RippleTracker {
    pub fn new() -> Self {
        Self {
            ripples: Arc::new(Mutex::new(Vec::new())),
            prev_down: false,
        }
    }

    /// 每帧采样一次鼠标左键边沿，无需全局低级钩子也能零开销捕获点击波纹
    pub fn poll_and_render(
        &mut self,
        bgra: &mut [u8],
        origin_x: i32,
        origin_y: i32,
        w: i32,
        h: i32,
    ) {
        let is_down = (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
        let now = Instant::now();
        if is_down && !self.prev_down {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                if let Ok(mut list) = self.ripples.lock() {
                    list.push(ClickRipple {
                        x: pt.x - origin_x,
                        y: pt.y - origin_y,
                        at: now,
                    });
                }
            }
        }
        self.prev_down = is_down;

        let Ok(mut list) = self.ripples.lock() else {
            return;
        };
        list.retain(|r| now.duration_since(r.at).as_millis() < 520);

        for r in list.iter() {
            let t = (now.duration_since(r.at).as_millis() as f32 / 520.0).clamp(0.0, 1.0);
            let radius = 8.0 + t * 28.0;
            let alpha = (1.0 - t) * 0.85;
            draw_ring_alpha(bgra, w, h, r.x, r.y, radius, 2.5, 37, 99, 235, alpha);
        }
    }
}

fn draw_ring_alpha(
    bgra: &mut [u8],
    w: i32,
    h: i32,
    cx: i32,
    cy: i32,
    radius: f32,
    thickness: f32,
    r: u8,
    g: u8,
    b: u8,
    alpha: f32,
) {
    let bound = (radius + thickness + 1.0).ceil() as i32;
    let y0 = (cy - bound).max(0);
    let y1 = (cy + bound).min(h - 1);
    let x0 = (cx - bound).max(0);
    let x1 = (cx + bound).min(w - 1);

    for py in y0..=y1 {
        let dy = (py - cy) as f32;
        for px in x0..=x1 {
            let dx = (px - cx) as f32;
            let dist = (dx * dx + dy * dy).sqrt();
            if (dist - radius).abs() <= thickness * 0.5 {
                let i = ((py * w + px) * 4) as usize;
                if i + 3 < bgra.len() {
                    let inv = 1.0 - alpha;
                    bgra[i] = (bgra[i] as f32 * inv + b as f32 * alpha) as u8;
                    bgra[i + 1] = (bgra[i + 1] as f32 * inv + g as f32 * alpha) as u8;
                    bgra[i + 2] = (bgra[i + 2] as f32 * inv + r as f32 * alpha) as u8;
                }
            }
        }
    }
}
