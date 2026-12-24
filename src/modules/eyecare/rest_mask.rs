//! 20 秒全屏柔和毛玻璃护眼遮罩（原生 DWM Acrylic/Mica + 居中环形倒计时 + Esc 提前结束）
//! - 倒计时结束或按 Esc 立即 DestroyWindow + Drop 释放全部图形资源

use crate::core::lifecycle::WM_APP_EYECARE_ACTION;
use crate::core::theme::{resolve_palette, rgba};
use crate::gfx::d2d::{ALIGN_CENTER, D2dCanvas, VALIGN_CENTER};
use crate::modules::eyecare::preview_card::EYE_ACT_REST_DONE;
use std::f32::consts::PI;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE;
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, InvalidateRect,
    MONITORINFO, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GWLP_USERDATA, GetSystemMetrics, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, KillTimer,
    LWA_ALPHA, LoadCursorW, PostMessageW, RegisterClassExW, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};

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
    /// 各块显示器相对于虚拟桌面左上角的物理像素矩形（每块屏独立居中显示完整倒计时，杜绝双屏接缝劈半）
    monitors_px: Vec<RECT>,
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

        let inv_scale = 96.0 / self.dpi.max(96.0);
        let progress = (self.remaining_ms as f32 / self.total_ms.max(1) as f32).clamp(0.0, 1.0);
        let segs = ((progress * 96.0).ceil() as usize).max(1);
        let start_angle = -PI * 0.5;
        let sweep = progress * 2.0 * PI;
        let secs = (self.remaining_ms + 999) / 1000;
        let secs_text = format!("{secs}s");
        let mut arc_pts = Vec::with_capacity(segs + 1);

        // 在每块显示器各自的正中央分别绘制完整倒计时，彻底解决双屏/多屏在接缝处显示不全
        for mon in &self.monitors_px {
            let ml = mon.left as f32 * inv_scale;
            let mt = mon.top as f32 * inv_scale;
            let mr = mon.right as f32 * inv_scale;
            let mb = mon.bottom as f32 * inv_scale;
            let mw = (mr - ml).max(1.0);
            let mh = (mb - mt).max(1.0);

            let cx = ml + mw * 0.5;
            let cy = mt + mh * 0.44;
            let radius = 78.0f32.min(mw * 0.18).min(mh * 0.22).max(48.0);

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

            // 主题色圆滑进度圆弧
            arc_pts.clear();
            for i in 0..=segs {
                let a = start_angle + sweep * (i as f32 / segs as f32);
                arc_pts.push(D2D_POINT_2F {
                    x: cx + radius * a.cos(),
                    y: cy + radius * a.sin(),
                });
            }
            c.draw_polyline(&arc_pts, 5.5, pal.accent);

            let text_half_w = (mw * 0.44).min(280.0);
            c.draw_text(
                &secs_text,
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
                rect(cx - text_half_w, cy + radius + 28.0, cx + text_half_w, cy + radius + 58.0),
                pal.text_primary,
                ALIGN_CENTER,
                VALIGN_CENTER,
            );
            c.draw_text(
                "原生 DWM 毛玻璃柔和遮罩 · 倒计时结束自动销毁释放内存",
                &c.font_small,
                rect(cx - text_half_w, cy + radius + 62.0, cx + text_half_w, cy + radius + 86.0),
                pal.text_muted,
                ALIGN_CENTER,
                VALIGN_CENTER,
            );

            c.draw_text(
                "按 Esc 或双击屏幕提前结束",
                &c.font_small,
                rect(cx - 180.0, mb - 64.0, cx + 180.0, mb - 36.0),
                pal.text_secondary,
                ALIGN_CENTER,
                VALIGN_CENTER,
            );
        }

        if unsafe { c.rt.EndDraw(None, None) }.is_err() {
            self.canvas = None;
        }
    }
}

fn collect_monitor_rects_rel(vx: i32, vy: i32, vw: i32, vh: i32) -> Vec<RECT> {
    struct MonCtx {
        vx: i32,
        vy: i32,
        vw: i32,
        vh: i32,
        out: Vec<RECT>,
    }
    unsafe extern "system" fn cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        unsafe {
            let ctx = &mut *(lparam.0 as *mut MonCtx);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                if let Some(rel) = normalize_monitor_rect(mi.rcMonitor, ctx.vx, ctx.vy, ctx.vw, ctx.vh) {
                    ctx.out.push(rel);
                }
            }
            BOOL(1)
        }
    }
    let mut ctx = MonCtx {
        vx,
        vy,
        vw,
        vh,
        out: Vec::with_capacity(4),
    };
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(cb),
            LPARAM(&mut ctx as *mut MonCtx as isize),
        );
    }
    if ctx.out.is_empty() {
        ctx.out.push(RECT {
            left: 0,
            top: 0,
            right: vw,
            bottom: vh,
        });
    }
    ctx.out
}

#[inline]
fn normalize_monitor_rect(rc: RECT, vx: i32, vy: i32, vw: i32, vh: i32) -> Option<RECT> {
    let rel = RECT {
        left: (rc.left - vx).clamp(0, vw),
        top: (rc.top - vy).clamp(0, vh),
        right: (rc.right - vx).clamp(0, vw),
        bottom: (rc.bottom - vy).clamp(0, vh),
    };
    if rel.right - rel.left >= 200 && rel.bottom - rel.top >= 200 {
        Some(rel)
    } else {
        None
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
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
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
        let monitors_px = collect_monitor_rects_rel(vx, vy, vw, vh);

        let total_ms = rest_duration_sec.max(3) * 1000;
        let state = Box::new(RestMaskState {
            hwnd: HWND::default(),
            host_hwnd,
            canvas: None,
            dpi: 96.0,
            theme_mode: theme_mode.to_string(),
            total_ms,
            remaining_ms: total_ms,
            monitors_px,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_monitor_centers_stay_inside_each_screen_with_negative_origin() {
        // 副屏在主屏左侧（vx = -2560, vw = 5120）
        let left_mon = normalize_monitor_rect(
            RECT { left: -2560, top: 0, right: 0, bottom: 1440 },
            -2560,
            0,
            5120,
            1440,
        )
        .unwrap();
        let right_mon = normalize_monitor_rect(
            RECT { left: 0, top: 0, right: 2560, bottom: 1440 },
            -2560,
            0,
            5120,
            1440,
        )
        .unwrap();
        assert_eq!((left_mon.left + left_mon.right) / 2, 1280);
        assert_eq!((right_mon.left + right_mon.right) / 2, 3840);
    }
}
