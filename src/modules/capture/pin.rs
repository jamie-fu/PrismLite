//! 置顶贴图窗口 (Pin)
//! - 支持左键拖拽移动、滚轮缩放、Ctrl+滚轮调节透明度、双击或 Esc 立即销毁释放内存
//! - 使用 Direct2D 渲染：1:1 原尺寸点对点锐利显示，缩放时自动启用 HIGH_QUALITY_CUBIC 双三次高质量插值

use crate::core::lifecycle::{HOST_WINDOW_CLASS, WM_APP_PIN_ACTION};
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
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyMenu, DestroyWindow, FindWindowW, GWLP_USERDATA, GetClientRect,
    GetCursorPos, GetWindowLongPtrW, GetWindowRect, HTCLIENT, HWND_TOPMOST, IDC_SIZEALL,
    LWA_ALPHA, LoadCursorW, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassExW, SW_SHOW,
    SW_SHOWNOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, TPM_LEFTBUTTON,
    TPM_RETURNCMD, TrackPopupMenuEx, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_NULL, WM_PAINT,
    WM_RBUTTONUP, WM_SIZE, WNDCLASSEXW, WS_BORDER, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

const PIN_CLASS: PCWSTR = w!("SnowAirLite_PinWnd_v1");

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
}

impl PinState {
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

/// 创建独立置顶贴图窗口（拥有自己的像素拷贝，关闭即彻底 Drop 释放）
pub fn create_pin_window(x: i32, y: i32, width: i32, height: i32, bgra: Vec<u8>) {
    if width <= 0 || height <= 0 || bgra.len() < (width * height * 4) as usize {
        return;
    }
    unsafe {
        let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(pin_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_SIZEALL).unwrap_or_default(),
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
            return;
        };

        (*ptr).hwnd = hwnd;
        (*ptr).dpi = GetDpiForWindow(hwnd).max(96) as f32;
        let _ = SetLayeredWindowAttributes(hwnd, Default::default(), 255, LWA_ALPHA);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_SHOWWINDOW);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = InvalidateRect(Some(hwnd), None, false);
        let _ = UpdateWindow(hwnd);
        let _ = (POINT::default(), HTCLIENT);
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
            WM_LBUTTONDOWN => {
                // HTCAPTION = 2，无边框丝滑拖拽
                let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(2)), Some(LPARAM(0)));
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                if let Ok(hmenu) = CreatePopupMenu() {
                    let _ = AppendMenuW(hmenu, MF_STRING, 1, w!("复制到剪切板"));
                    let _ = AppendMenuW(hmenu, MF_STRING, 2, w!("另存为 PNG"));
                    let _ = AppendMenuW(hmenu, MF_STRING, 3, w!("OCR 识字 / 译文"));
                    let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(hmenu, MF_STRING, 4, w!("关闭贴图 (Esc / 双击)"));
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
                    let dpi_scale = state.dpi.max(96.0) / 96.0;
                    let dst = D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: dst_w as f32 / dpi_scale,
                        bottom: dst_h as f32 / dpi_scale,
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
