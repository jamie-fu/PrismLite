//! 滚动长截图引擎（自动模拟滚轮 + 行特征重叠匹配拼接）

use std::mem::size_of;
use std::thread;
use std::time::Duration;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
    VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

/// 执行自动滚动长截图（最多 16 屏或触底 / 按 Esc 停止），返回拼接后的 (width, height, bgra)
pub fn capture_scrolling_region<F>(
    screen_x: i32,
    screen_y: i32,
    width: i32,
    height: i32,
    mut grab_region: F,
) -> Option<(u32, u32, Vec<u8>)>
where
    F: FnMut(i32, i32, i32, i32) -> Option<Vec<u8>>,
{
    if width < 32 || height < 32 {
        return None;
    }
    let first = grab_region(screen_x, screen_y, width, height)?;
    let row_bytes = (width * 4) as usize;
    let mut stitched = first.clone();
    let mut prev_frame = first;
    let mut total_h = height as usize;

    unsafe {
        let _ = SetCursorPos(screen_x + width / 2, screen_y + height / 2);
    }

    for _step in 0..15 {
        if (unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16 & 0x8000) != 0 {
            break;
        }
        send_wheel_down(360);
        thread::sleep(Duration::from_millis(240));

        let Some(curr) = grab_region(screen_x, screen_y, width, height) else {
            break;
        };

        // 计算 prev 底部与 curr 顶部的最佳重叠行数
        let overlap = find_overlap_rows(&prev_frame, &curr, width as usize, height as usize);
        if overlap >= (height as usize).saturating_sub(6) {
            // 画面几乎未滚动（触底），结束拼接
            break;
        }
        let append_rows = (height as usize).saturating_sub(overlap);
        let start_byte = overlap * row_bytes;
        if start_byte < curr.len() {
            stitched.extend_from_slice(&curr[start_byte..]);
            total_h += append_rows;
        }
        prev_frame = curr;
        if total_h > 18_000 {
            break;
        }
    }

    Some((width as u32, total_h as u32, stitched))
}

fn send_wheel_down(amount: i32) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: (-amount) as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[input], size_of::<INPUT>() as i32);
    }
}

/// 通过多行采样 SAD（绝对差和）寻找两帧垂直重叠行数
fn find_overlap_rows(prev: &[u8], curr: &[u8], w: usize, h: usize) -> usize {
    let row_bytes = w * 4;
    let band = 20usize.min(h / 4).max(4);
    let mut best_overlap = 0usize;
    let mut best_score = u64::MAX;

    // 跳过两侧 10%（忽略滚动条变化）
    let x_start = (w / 10) * 4;
    let x_end = (w - w / 10) * 4;

    for overlap in (band..h).step_by(2) {
        let mut diff: u64 = 0;
        let prev_top = h - overlap;
        for r in (0..band).step_by(2) {
            let p_off = (prev_top + r) * row_bytes;
            let c_off = r * row_bytes;
            let mut x = x_start;
            while x + 2 < x_end {
                diff += (prev[p_off + x] as i32 - curr[c_off + x] as i32).unsigned_abs() as u64;
                diff += (prev[p_off + x + 1] as i32 - curr[c_off + x + 1] as i32).unsigned_abs() as u64;
                diff += (prev[p_off + x + 2] as i32 - curr[c_off + x + 2] as i32).unsigned_abs() as u64;
                x += 16; // 步进 4 像素，毫秒级匹配
            }
            if diff >= best_score {
                break;
            }
        }
        if diff < best_score {
            best_score = diff;
            best_overlap = overlap;
        }
    }

    // 检查是否真正匹配（平均通道差 < 12）
    let samples = ((band / 2).max(1) * ((x_end - x_start) / 16).max(1) * 3) as u64;
    if best_score / samples.max(1) < 12 {
        best_overlap
    } else {
        0
    }
}
