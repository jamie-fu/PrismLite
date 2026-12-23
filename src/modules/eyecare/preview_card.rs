//! 护眼温和角落预告小卡（右下角 / 右上角，WS_EX_NOACTIVATE 不打断输入）
//! - 10 秒细进度条倒计时，结束后自动进入 20 秒全屏远眺毛玻璃遮罩
//! - 提供「立即休息」「推迟 5 分钟」「跳过」三按钮，关闭即 DestroyWindow + Drop

use crate::core::lifecycle::WM_APP_EYECARE_ACTION;
use crate::core::theme::{Palette, apply_window_chrome, resolve_palette};
use crate::gfx::d2d::{ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, D2dCanvas, VALIGN_CENTER};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW, MA_NOACTIVATE,
    PostMessageW, RegisterClassExW, SPI_GETWORKAREA, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_TIMER, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

const PREVIEW_CLASS: PCWSTR = w!("SnowAirLite_EyePreview_v1");
const CARD_W: f32 = 316.0;
const CARD_H: f32 = 122.0;
const TIMER_ID: usize = 1;
const TOTAL_MS: u32 = 10_000;
const STEP_MS: u32 = 50;

pub const EYE_ACT_REST_NOW: usize = 1;
pub const EYE_ACT_SNOOZE_5M: usize = 2;
pub const EYE_ACT_SKIP: usize = 3;
pub const EYE_ACT_REST_DONE: usize = 4;

struct PreviewState {
    hwnd: HWND,
    host_hwnd: HWND,
    canvas: Option<D2dCanvas>,
    dpi: f32,
    theme_mode: String,
    work_min: u32,
    remaining_ms: u32,
}

impl PreviewState {
    fn px_to_dip(&self, px: i32) -> f32 {
        px as f32 * 96.0 / self.dpi.max(96.0)
    }

    fn paint(&mut self) {
        let pal = resolve_palette(&self.theme_mode);
        if self.canvas.is_none() {
            if let Ok(c) = D2dCanvas::new(self.hwnd, self.dpi) {
                self.canvas = Some(c);
            }
        }
        let Some(c) = &self.canvas else { return };

        unsafe {
            c.rt.BeginDraw();
            c.rt.Clear(Some(&pal.card_bg));
        }

        c.stroke_rounded_rect(rect(0.5, 0.5, CARD_W - 0.5, CARD_H - 0.5), 10.0, 1.0, pal.accent);

        // 主题色徽标
        let badge = rect(14.0, 14.0, 48.0, 48.0);
        c.fill_rounded_rect(badge, 8.0, pal.accent_soft_bg);
        c.draw_text("🌿", &c.font_title, badge, pal.accent, ALIGN_CENTER, VALIGN_CENTER);

        // 标题与倒计时
        c.draw_text(
            &format!("已连续用眼 {} 分钟", self.work_min),
            &c.font_body_medium,
            rect(58.0, 13.0, CARD_W - 84.0, 32.0),
            pal.text_primary,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
        let secs = (self.remaining_ms + 999) / 1000;
        c.draw_text(
            &format!("{secs}s 后休息"),
            &c.font_mono,
            rect(CARD_W - 88.0, 13.0, CARD_W - 14.0, 32.0),
            pal.accent,
            ALIGN_RIGHT,
            VALIGN_CENTER,
        );
        c.draw_text(
            "即将进入短暂远眺放松，让睫状肌舒缓片刻。",
            &c.font_small,
            rect(58.0, 33.0, CARD_W - 14.0, 56.0),
            pal.text_muted,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );

        // 三个紧凑按钮
        let btn_y = 70.0;
        let btn_h = 30.0;
        let b1 = rect(14.0, btn_y, 132.0, btn_y + btn_h);
        let b2 = rect(140.0, btn_y, 236.0, btn_y + btn_h);
        let b3 = rect(244.0, btn_y, CARD_W - 14.0, btn_y + btn_h);

        c.fill_rounded_rect(b1, 7.0, pal.accent);
        c.draw_text("立即休息", &c.font_body_medium, b1, pal.primary_btn_fg, ALIGN_CENTER, VALIGN_CENTER);

        c.fill_rounded_rect(b2, 7.0, pal.control_bg);
        c.stroke_rounded_rect(b2, 7.0, 1.0, pal.control_border);
        c.draw_text("推迟 5 分钟", &c.font_small, b2, pal.text_primary, ALIGN_CENTER, VALIGN_CENTER);

        c.fill_rounded_rect(b3, 7.0, pal.control_bg);
        c.draw_text("跳过", &c.font_small, b3, pal.text_secondary, ALIGN_CENTER, VALIGN_CENTER);

        // 底部 3px 细倒计时进度条
        let bar_bg = rect(0.0, CARD_H - 3.0, CARD_W, CARD_H);
        c.fill_rect(bar_bg, pal.divider);
        let ratio = (self.remaining_ms as f32 / TOTAL_MS as f32).clamp(0.0, 1.0);
        c.fill_rect(rect(0.0, CARD_H - 3.0, CARD_W * ratio, CARD_H), pal.accent);

        if unsafe { c.rt.EndDraw(None, None) }.is_err() {
            self.canvas = None;
        }
    }
}

pub fn show(
    host_hwnd: HWND,
    current: &mut Option<HWND>,
    work_min: u32,
    corner_position: &str,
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
            lpfnWndProc: Some(preview_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PREVIEW_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let state = Box::new(PreviewState {
            hwnd: HWND::default(),
            host_hwnd,
            canvas: None,
            dpi: 96.0,
            theme_mode: theme_mode.to_string(),
            work_min,
            remaining_ms: TOTAL_MS,
        });
        let ptr = Box::into_raw(state);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PREVIEW_CLASS,
            w!("SnowAirLite 护眼预告"),
            WS_POPUP,
            0,
            0,
            CARD_W as i32,
            CARD_H as i32,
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

        let w_px = (CARD_W * dpi / 96.0).round() as i32;
        let h_px = (CARD_H * dpi / 96.0).round() as i32;
        let margin = (18.0 * dpi / 96.0).round() as i32;

        let mut wa = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut wa as *mut RECT as *mut std::ffi::c_void),
            Default::default(),
        );
        let x = (wa.right - w_px - margin).max(wa.left + 8);
        let y = if corner_position == "top-right" {
            wa.top + margin
        } else {
            (wa.bottom - h_px - margin).max(wa.top + 8)
        };

        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, SWP_NOACTIVATE);
        apply_window_chrome(hwnd, resolve_palette(theme_mode).is_dark);
        let _ = SetTimer(Some(hwnd), TIMER_ID, STEP_MS, None);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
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

unsafe extern "system" fn preview_wnd_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PreviewState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                if state.remaining_ms <= STEP_MS {
                    let _ = KillTimer(Some(hwnd), TIMER_ID);
                    let host = state.host_hwnd;
                    let _ = DestroyWindow(hwnd);
                    let _ = PostMessageW(
                        Some(host),
                        WM_APP_EYECARE_ACTION,
                        WPARAM(EYE_ACT_REST_NOW),
                        LPARAM(0),
                    );
                } else {
                    state.remaining_ms -= STEP_MS;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                state.paint();
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = state.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32);
                let y = state.px_to_dip(((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                if (68.0..=104.0).contains(&y) {
                    let act = if x <= 136.0 {
                        EYE_ACT_REST_NOW
                    } else if x <= 240.0 {
                        EYE_ACT_SNOOZE_5M
                    } else {
                        EYE_ACT_SKIP
                    };
                    let host = state.host_hwnd;
                    let _ = DestroyWindow(hwnd);
                    let _ = PostMessageW(Some(host), WM_APP_EYECARE_ACTION, WPARAM(act), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                let _ = KillTimer(Some(hwnd), TIMER_ID);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                let _ = Palette::LIGHT;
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
