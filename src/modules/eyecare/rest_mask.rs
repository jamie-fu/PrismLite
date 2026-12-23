//! 20 秒全屏柔和毛玻璃护眼遮罩（原生 DWM Acrylic/Mica + 居中环形倒计时 + Esc 提前结束）
//! - 倒计时结束或按 Esc 立即 DestroyWindow + Drop 释放全部图形资源

use crate::core::lifecycle::WM_APP_EYECARE_ACTION;
use crate::core::theme::{resolve_palette, rgba};
use crate::gfx::d2d::{ALIGN_CENTER, D2dCanvas, VALIGN_CENTER};
use crate::modules::eyecare::preview_card::EYE_ACT_REST_DONE;
use std::f32::consts::PI;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE;
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetSystemMetrics, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, KillTimer, LWA_ALPHA,
    LoadCursorW, PostMessageW, RegisterClassExW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

const MASK_CLASS: PCWSTR = w!("SnowAirLite_EyeRestMask_v1");
const TIMER_ID: usize = 2;
const STEP_MS: u32 = 50;

struct RestMaskState {
    hwnd: HWND,
    host_hwnd: HWND,
    canvas: Option<D2dCanvas>,
    dpi: f32,
    theme_mode: String,
    total_ms: u32,
    remaining_ms: u32,
    w_dip: f32,
    h_dip: f32,
}

impl RestMaskState {
    fn paint(&mut self) {
        let pal = resolve_palette(&self.theme_mode);
        if self.canvas.is_none() {
            if let Ok(c) = D2dCanvas::new(self.hwnd, self.dpi) {
                self.canvas = Some(c);
            }
        }
        let Some(c) = &self.canvas else { return };

        let bg = if pal.is_dark {
            rgba(0x0B111B, 1.0)
        } else {
            rgba(0xF5F7FA, 1.0)
        };

        unsafe {
            c.rt.BeginDraw();
            c.rt.Clear(Some(&bg));
        }

        let cx = self.w_dip * 0.5;
        let cy = self.h_dip * 0.44;
        let radius = 78.0f32;

        // 环形底轨
        unsafe {
            c.brush.SetColor(&pal.divider);
            c.rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: radius,
                    radiusY: radius,
                },
                &c.brush,
                5.0,
                None,
            );
        }

        // 护眼绿进度圆弧（逐段高精度多线段，零额外 Geometry 开销）
        let progress = (self.remaining_ms as f32 / self.total_ms.max(1) as f32).clamp(0.0, 1.0);
        let segs = ((progress * 96.0).ceil() as usize).max(1);
        let start_angle = -PI * 0.5;
        let sweep = progress * 2.0 * PI;
        let mut prev = D2D_POINT_2F {
            x: cx + radius * start_angle.cos(),
            y: cy + radius * start_angle.sin(),
        };
        for i in 1..=segs {
            let a = start_angle + sweep * (i as f32 / segs as f32);
            let cur = D2D_POINT_2F {
                x: cx + radius * a.cos(),
                y: cy + radius * a.sin(),
            };
            c.draw_line(prev.x, prev.y, cur.x, cur.y, 5.5, pal.accent);
            prev = cur;
        }

        let secs = (self.remaining_ms + 999) / 1000;
        c.draw_text(
            &format!("{secs}s"),
            &c.font_title,
            rect(cx - 70.0, cy - 28.0, cx + 70.0, cy + 8.0),
            pal.text_primary,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        c.draw_text(
            "远眺放松中",
            &c.font_small,
            rect(cx - 70.0, cy + 10.0, cx + 70.0, cy + 32.0),
            pal.accent,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );

        c.draw_text(
            "向 6 米外远眺，放松双眼",
            &c.font_title,
            rect(cx - 240.0, cy + radius + 28.0, cx + 240.0, cy + radius + 58.0),
            pal.text_primary,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        c.draw_text(
            "原生 DWM 毛玻璃柔和遮罩 · 倒计时结束自动销毁释放内存",
            &c.font_small,
            rect(cx - 280.0, cy + radius + 62.0, cx + 280.0, cy + radius + 86.0),
            pal.text_muted,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );

        c.draw_text(
            "按 Esc 或双击屏幕提前结束",
            &c.font_small,
            rect(cx - 180.0, self.h_dip - 64.0, cx + 180.0, self.h_dip - 36.0),
            pal.text_secondary,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );

        if unsafe { c.rt.EndDraw(None, None) }.is_err() {
            self.canvas = None;
        }
    }
}

pub fn show(
    host_hwnd: HWND,
    current: &mut Option<HWND>,
    rest_duration_sec: u32,
    theme_mode: &str,
) {
    close(current);
    unsafe {
        let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(mask_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: MASK_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(800);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(600);

        let total_ms = rest_duration_sec.max(3) * 1000;
        let state = Box::new(RestMaskState {
            hwnd: HWND::default(),
            host_hwnd,
            canvas: None,
            dpi: 96.0,
            theme_mode: theme_mode.to_string(),
            total_ms,
            remaining_ms: total_ms,
            w_dip: vw as f32,
            h_dip: vh as f32,
        });
        let ptr = Box::into_raw(state);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            MASK_CLASS,
            w!("SnowAirLite 护眼远眺遮罩"),
            WS_POPUP,
            vx,
            vy,
            vw,
            vh,
            None,
            None,
            Some(hinst.into()),
            Some(ptr as *const std::ffi::c_void),
        ) else {
            drop(Box::from_raw(ptr));
            return;
        };

        (*ptr).hwnd = hwnd;
        let dpi = GetDpiForWindow(hwnd).max(96) as f32;
        (*ptr).dpi = dpi;
        (*ptr).w_dip = vw as f32 * 96.0 / dpi;
        (*ptr).h_dip = vh as f32 * 96.0 / dpi;

        // 柔和半透明 + Win11 DWM Acrylic 尝试
        let _ = SetLayeredWindowAttributes(hwnd, Default::default(), 228, LWA_ALPHA);
        let dark: i32 = if resolve_palette(theme_mode).is_dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const std::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const DWM_SYSTEMBACKDROP_TYPE as *const std::ffi::c_void,
            std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        );

        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), vx, vy, vw, vh, Default::default());
        let _ = SetTimer(Some(hwnd), TIMER_ID, STEP_MS, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        *current = Some(hwnd);
    }
}

pub fn close(current: &mut Option<HWND>) {
    if let Some(hwnd) = current.take() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn mask_wnd_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RestMaskState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                if state.remaining_ms <= STEP_MS {
                    let _ = KillTimer(Some(hwnd), TIMER_ID);
                    let host = state.host_hwnd;
                    let _ = DestroyWindow(hwnd);
                    let _ = PostMessageW(
                        Some(host),
                        WM_APP_EYECARE_ACTION,
                        WPARAM(EYE_ACT_REST_DONE),
                        LPARAM(0),
                    );
                } else {
                    state.remaining_ms -= STEP_MS;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wparam.0 == VK_ESCAPE.0 as usize {
                    let host = state.host_hwnd;
                    let _ = DestroyWindow(hwnd);
                    let _ = PostMessageW(
                        Some(host),
                        WM_APP_EYECARE_ACTION,
                        WPARAM(EYE_ACT_REST_DONE),
                        LPARAM(1),
                    );
                }
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let host = state.host_hwnd;
                let _ = DestroyWindow(hwnd);
                let _ = PostMessageW(
                    Some(host),
                    WM_APP_EYECARE_ACTION,
                    WPARAM(EYE_ACT_REST_DONE),
                    LPARAM(1),
                );
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                state.paint();
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_NCDESTROY => {
                let _ = KillTimer(Some(hwnd), TIMER_ID);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[inline]
fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}
