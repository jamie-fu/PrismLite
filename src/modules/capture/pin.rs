//! 置顶贴图窗口 (Pin)
//! - 支持左键拖拽移动、滚轮缩放、Ctrl+滚轮调节透明度
//! - 多种可靠关闭方式：悬停右上角 × 按钮单击 / 左键双击 / 鼠标中键 / Esc / 右键菜单
//! - 使用 Direct2D 渲染：1:1 原尺寸点对点锐利显示，缩放时自动启用 HIGH_QUALITY_CUBIC 双三次高质量插值

use crate::core::lifecycle::{HOST_WINDOW_CLASS, WM_APP_PIN_ACTION};
use crate::core::theme::rgba;
use crate::gfx::d2d::D2dCanvas;
use std::mem::size_of;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{D2D1_BITMAP_PROPERTIES, ID2D1Bitmap};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, DIB_RGB_COLORS, EndPaint, HALFTONE,
    InvalidateRect, PAINTSTRUCT, SRCCOPY, SetBrushOrgEx, SetStretchBltMode, StretchDIBits,
    UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CONTROL, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyMenu, DestroyWindow, EnumWindows, FindWindowW, GWLP_USERDATA,
    GetClassNameW, GetClientRect, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, HCURSOR, HWND_TOPMOST, IDC_HAND, IDC_SIZEALL, IsWindow, LWA_ALPHA,
    LoadCursorW, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassExW, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetCursor, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, TPM_LEFTBUTTON,
    TPM_RETURNCMD, TrackPopupMenuEx, WM_CAPTURECHANGED, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCCREATE, WM_NCDESTROY, WM_NCLBUTTONDBLCLK, WM_NULL, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR,
    WM_SIZE, WNDCLASSEXW, WS_BORDER, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR, w};

const PIN_CLASS: PCWSTR = w!("SnowAirLite_PinWnd_v1");
const PIN_CLASS_STR: &str = "SnowAirLite_PinWnd_v1";

struct PinState {
    hwnd: HWND,
    dpi: f32,
    width: i32,
    height: i32,
    bgra: Vec<u8>,
    scale: f32,
    alpha: u8,
    canvas: Option<D2dCanvas>,
    bmp: Option<ID2D1Bitmap>,
    // 交互态：原生客户端拖拽（不阻断双击）+ 悬停右上角关闭按钮
    dragging: bool,
    drag_cursor_start: POINT,
    drag_wnd_start: POINT,
    hovered: bool,
    hover_close: bool,
    tracking_leave: bool,
    cur_move: HCURSOR,
    cur_hand: HCURSOR,
}

/// 计算右上角关闭按钮（圆形 ×）在当前窗口客户区内的 DIP 矩形
fn close_btn_rect_dip(w_dip: f32, h_dip: f32) -> D2D_RECT_F {
    let size = (h_dip - 8.0).clamp(16.0, 22.0).min((w_dip - 8.0).max(16.0));
    let margin_x = 6.0f32.min(((w_dip - size) * 0.5).max(2.0));
    let margin_y = 6.0f32.min(((h_dip - size) * 0.5).max(2.0));
    let right = (w_dip - margin_x).max(size);
    let top = margin_y;
    D2D_RECT_F {
        left: (right - size).max(0.0),
        top,
        right,
        bottom: top + size,
    }
}

#[inline]
fn pt_in_rect(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left - 2.0 && x <= r.right + 2.0 && y >= r.top - 2.0 && y <= r.bottom + 2.0
}

impl PinState {
    fn dpi_scale(&self) -> f32 {
        self.dpi.max(96.0) / 96.0
    }

    fn client_size_dip(&self) -> (f32, f32) {
        let mut crc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut crc);
        }
        let s = self.dpi_scale();
        (
            (crc.right - crc.left).max(1) as f32 / s,
            (crc.bottom - crc.top).max(1) as f32 / s,
        )
    }

    fn hit_close_px(&self, x_px: i32, y_px: i32) -> bool {
        let s = self.dpi_scale();
        let (w_dip, h_dip) = self.client_size_dip();
        let btn = close_btn_rect_dip(w_dip, h_dip);
        pt_in_rect(x_px as f32 / s, y_px as f32 / s, btn)
    }

    fn ensure_gpu_bitmap(&mut self) {
        if self.canvas.is_none() {
            if let Ok(c) = D2dCanvas::new(self.hwnd, self.dpi) {
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: self.dpi,
                    dpiY: self.dpi,
                };
                let size = D2D_SIZE_U {
                    width: self.width as u32,
                    height: self.height as u32,
                };
                let pitch = (self.width * 4) as u32;
                unsafe {
                    self.bmp = c
                        .rt
                        .CreateBitmap(size, Some(self.bgra.as_ptr() as *const _), pitch, &props)
                        .ok();
                }
                self.canvas = Some(c);
            }
        }
    }
}

impl Drop for PinState {
    fn drop(&mut self) {
        self.bmp = None;
        self.canvas = None;
    }
}

/// 关闭指定置顶贴图窗口（若仍存活）
pub fn close_pin_window(hwnd: HWND) {
    unsafe {
        if !hwnd.is_invalid() && IsWindow(Some(hwnd)).as_bool() {
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// 销毁当前进程创建的所有置顶贴图窗口（主程序退出时兜底清理）
pub fn close_all_pins() {
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let my_pid = lparam.0 as u32;
            let mut pid = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == my_pid {
                let mut buf = [0u16; 64];
                let len = GetClassNameW(hwnd, &mut buf);
                if len > 0 && String::from_utf16_lossy(&buf[..len as usize]) == PIN_CLASS_STR {
                    let _ = DestroyWindow(hwnd);
                }
            }
            BOOL(1)
        }
    }
    unsafe {
        let pid = GetCurrentProcessId();
        let _ = EnumWindows(Some(enum_cb), LPARAM(pid as isize));
    }
}

/// 创建独立置顶贴图窗口（拥有自己的像素拷贝，关闭即彻底 Drop 释放），返回窗口句柄
pub fn create_pin_window(x: i32, y: i32, width: i32, height: i32, bgra: Vec<u8>) -> Option<HWND> {
    if width <= 0 || height <= 0 || bgra.len() < (width * height * 4) as usize {
        return None;
    }
    unsafe {
        let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) else {
            return None;
        };
        let cur_move = LoadCursorW(None, IDC_SIZEALL).unwrap_or_default();
        let cur_hand = LoadCursorW(None, IDC_HAND).unwrap_or(cur_move);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(pin_wnd_proc),
            hInstance: hinst.into(),
            hCursor: cur_move,
            lpszClassName: PIN_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let state = Box::new(PinState {
            hwnd: HWND::default(),
            dpi: 96.0,
            width,
            height,
            bgra,
            scale: 1.0,
            alpha: 255,
            canvas: None,
            bmp: None,
            dragging: false,
            drag_cursor_start: POINT::default(),
            drag_wnd_start: POINT::default(),
            hovered: false,
            hover_close: false,
            tracking_leave: false,
            cur_move,
            cur_hand,
        });
        let ptr = Box::into_raw(state);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            PIN_CLASS,
            w!("SnowAirLite 置顶贴图"),
            WS_POPUP | WS_BORDER | WS_VISIBLE,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(hinst.into()),
            Some(ptr as *const std::ffi::c_void),
        ) else {
            drop(Box::from_raw(ptr));
            return None;
        };

        (*ptr).hwnd = hwnd;
        (*ptr).dpi = GetDpiForWindow(hwnd).max(96) as f32;
        let _ = SetLayeredWindowAttributes(hwnd, Default::default(), 255, LWA_ALPHA);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_SHOWWINDOW);
        let _ = ShowWindow(hwnd, SW_SHOW);
        // 主动赋予焦点，保证刚弹出的贴图直接按 Esc 就能立即关闭
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(Some(hwnd), None, false);
        let _ = UpdateWindow(hwnd);
        Some(hwnd)
    }
}

unsafe extern "system" fn pin_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PinState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_SETCURSOR => {
                SetCursor(Some(if state.hover_close {
                    state.cur_hand
                } else {
                    state.cur_move
                }));
                LRESULT(1)
            }
            WM_LBUTTONDOWN => {
                let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
                let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                if state.hit_close_px(x_px, y_px) {
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                let _ = SetForegroundWindow(hwnd);
                let mut cur = POINT::default();
                let _ = GetCursorPos(&mut cur);
                let mut rc = RECT::default();
                let _ = GetWindowRect(hwnd, &mut rc);
                state.dragging = true;
                state.drag_cursor_start = cur;
                state.drag_wnd_start = POINT {
                    x: rc.left,
                    y: rc.top,
                };
                SetCapture(hwnd);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if state.dragging {
                    let mut cur = POINT::default();
                    let _ = GetCursorPos(&mut cur);
                    let dx = cur.x - state.drag_cursor_start.x;
                    let dy = cur.y - state.drag_cursor_start.y;
                    if dx != 0 || dy != 0 {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            state.drag_wnd_start.x + dx,
                            state.drag_wnd_start.y + dy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    return LRESULT(0);
                }

                if !state.tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut tme).is_ok() {
                        state.tracking_leave = true;
                    }
                }
                let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
                let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let next_close = state.hit_close_px(x_px, y_px);
                if !state.hovered || state.hover_close != next_close {
                    state.hovered = true;
                    state.hover_close = next_close;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                state.tracking_leave = false;
                if state.hovered || state.hover_close {
                    state.hovered = false;
                    state.hover_close = false;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if state.dragging {
                    state.dragging = false;
                    let _ = ReleaseCapture();
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                state.dragging = false;
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK | WM_NCLBUTTONDBLCLK => {
                if state.dragging {
                    state.dragging = false;
                    let _ = ReleaseCapture();
                }
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_MBUTTONUP => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                if let Ok(hmenu) = CreatePopupMenu() {
                    let _ = AppendMenuW(hmenu, MF_STRING, 1, w!("复制到剪切板"));
                    let _ = AppendMenuW(hmenu, MF_STRING, 2, w!("另存为 PNG"));
                    let _ = AppendMenuW(hmenu, MF_STRING, 3, w!("OCR 识字 / 译文"));
                    let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(hmenu, MF_STRING, 4, w!("关闭贴图 (双击 / 中键 / Esc)"));
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = SetForegroundWindow(hwnd);
                    let cmd = TrackPopupMenuEx(
                        hmenu,
                        (TPM_RETURNCMD | TPM_LEFTBUTTON).0,
                        pt.x,
                        pt.y,
                        hwnd,
                        None,
                    );
                    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                    let _ = DestroyMenu(hmenu);

                    if (1..=3).contains(&cmd.0) {
                        if let Ok(host) = FindWindowW(HOST_WINDOW_CLASS, PCWSTR::null()) {
                            let mut rc = RECT::default();
                            let _ = GetWindowRect(hwnd, &mut rc);
                            let payload = Box::new((
                                rc.left,
                                rc.top,
                                state.width as u32,
                                state.height as u32,
                                state.bgra.clone(),
                            ));
                            let _ = PostMessageW(
                                Some(host),
                                WM_APP_PIN_ACTION,
                                WPARAM(cmd.0 as usize),
                                LPARAM(Box::into_raw(payload) as isize),
                            );
                        }
                    } else if cmd.0 == 4 {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wparam.0 == VK_ESCAPE.0 as usize {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as u16) as i16;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                if ctrl {
                    let next = if delta > 0 {
                        state.alpha.saturating_add(18)
                    } else {
                        state.alpha.saturating_sub(18).max(60)
                    };
                    state.alpha = next;
                    let _ = SetLayeredWindowAttributes(hwnd, Default::default(), next, LWA_ALPHA);
                } else {
                    let factor = if delta > 0 { 1.08 } else { 0.92 };
                    state.scale = (state.scale * factor).clamp(0.25, 4.0);
                    let nw = (state.width as f32 * state.scale).round().max(48.0) as i32;
                    let nh = (state.height as f32 * state.scale).round().max(48.0) as i32;
                    let _ = SetWindowPos(hwnd, None, 0, 0, nw, nh, SWP_NOMOVE | SWP_NOZORDER);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_SIZE => {
                let cw = (lparam.0 & 0xFFFF) as u32;
                let ch = ((lparam.0 >> 16) & 0xFFFF) as u32;
                if let Some(c) = &state.canvas {
                    c.resize(cw, ch);
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let new_dpi = (wparam.0 & 0xFFFF) as f32;
                if new_dpi >= 96.0 {
                    state.dpi = new_dpi;
                    // 重新以新 DPI 绑定位图，保证 DIP 尺寸一致
                    state.bmp = None;
                    state.canvas = None;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut crc = RECT::default();
                let _ = GetClientRect(hwnd, &mut crc);
                let dst_w = (crc.right - crc.left).max(1);
                let dst_h = (crc.bottom - crc.top).max(1);

                state.ensure_gpu_bitmap();
                let mut d2d_ok = false;
                if let (Some(c), Some(bmp)) = (&state.canvas, &state.bmp) {
                    let dpi_scale = state.dpi_scale();
                    let w_dip = dst_w as f32 / dpi_scale;
                    let h_dip = dst_h as f32 / dpi_scale;
                    let dst = D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: w_dip,
                        bottom: h_dip,
                    };
                    let src = D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: state.width as f32 / dpi_scale,
                        bottom: state.height as f32 / dpi_scale,
                    };
                    let is_exact = dst_w == state.width && dst_h == state.height;
                    c.rt.BeginDraw();
                    c.draw_bitmap_scaled(bmp, dst, src, is_exact);

                    // 鼠标悬停时在右上角浮现精致圆形 × 关闭按钮，一点即关
                    if state.hovered {
                        let btn = close_btn_rect_dip(w_dip, h_dip);
                        let radius = (btn.right - btn.left) * 0.5;
                        let bg = if state.hover_close {
                            rgba(0xE5484D, 0.94)
                        } else {
                            rgba(0x18181C, 0.72)
                        };
                        c.fill_rounded_rect(btn, radius, bg);
                        c.stroke_rounded_rect(btn, radius, 1.0, rgba(0xFFFFFF, 0.38));
                        let cx = (btn.left + btn.right) * 0.5;
                        let cy = (btn.top + btn.bottom) * 0.5;
                        let arm = (radius * 0.42).max(3.2);
                        let fg = rgba(0xFFFFFF, 0.96);
                        c.draw_line(cx - arm, cy - arm, cx + arm, cy + arm, 1.6, fg);
                        c.draw_line(cx + arm, cy - arm, cx - arm, cy + arm, 1.6, fg);
                    }

                    if c.rt.EndDraw(None, None).is_ok() {
                        d2d_ok = true;
                    } else {
                        state.bmp = None;
                        state.canvas = None;
                    }
                }

                if !d2d_ok {
                    let _ = SetStretchBltMode(hdc, HALFTONE);
                    let _ = SetBrushOrgEx(hdc, 0, 0, None);
                    let bmi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: state.width,
                            biHeight: -state.height, // Top-Down
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    let _ = StretchDIBits(
                        hdc,
                        0,
                        0,
                        dst_w,
                        dst_h,
                        0,
                        0,
                        state.width,
                        state.height,
                        Some(state.bgra.as_ptr() as *const std::ffi::c_void),
                        &bmi,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_button_stays_inside_normal_and_compact_pins() {
        let r1 = close_btn_rect_dip(240.0, 56.0);
        assert!(r1.left >= 0.0 && r1.top >= 0.0);
        assert!(r1.right <= 240.0 && r1.bottom <= 56.0);
        assert!(pt_in_rect((r1.left + r1.right) * 0.5, (r1.top + r1.bottom) * 0.5, r1));
        assert!(!pt_in_rect(10.0, 10.0, r1));

        let r2 = close_btn_rect_dip(80.0, 24.0);
        assert!(r2.left >= 0.0 && r2.top >= 0.0);
        assert!(r2.right <= 80.0 && r2.bottom <= 24.0);
    }
}
