//! 快捷 OCR / 二维码 / 原位译文结果浮窗
//! - 离线 OCR 完成后毫秒级弹出（不再等待网络翻译），翻译到达后原地无闪烁刷新
//! - 支持左键拖拽标题栏、点击「复制原文 / 复制译文 / 原位贴屏」、Esc 或右上角 × 关闭
//! - 不再因瞬时失焦（WM_ACTIVATE）自毁，彻底解决“截图点 OCR 后没反应/窗口一闪而逝”

use crate::core::lifecycle::{WM_APP_OCR_CLOSED, WM_APP_OCR_COPY_TEXT};
use crate::core::theme::{apply_window_chrome, resolve_palette, rgb};
use crate::gfx::d2d::{ALIGN_CENTER, ALIGN_LEFT, D2dCanvas, VALIGN_CENTER, VALIGN_TOP};
use crate::modules::capture::pin;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetSystemMetrics, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, IsWindow,
    LoadCursorW, PostMessageW, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SendMessageW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_NCCREATE, WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_PAINT, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

const OCR_POPUP_CLASS: PCWSTR = w!("SnowAirLite_OcrPopup_v1");
const POP_W: f32 = 460.0;
const POP_H: f32 = 276.0;

pub struct OcrPopupPayload {
    pub title: String,
    pub source_text: String,
    pub translated_text: String,
    /// 可选：按行局部覆盖的原位译文贴图（点击「原位贴屏」一键贴回原坐标）
    pub overlay: Option<(i32, i32, u32, u32, Vec<u8>)>,
}

struct OcrPopupState {
    hwnd: HWND,
    host_hwnd: HWND,
    canvas: Option<D2dCanvas>,
    dpi: f32,
    theme_mode: String,
    payload: OcrPopupPayload,
}

impl OcrPopupState {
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

        c.stroke_rounded_rect(rect(0.5, 0.5, POP_W - 0.5, POP_H - 0.5), 10.0, 1.0, pal.card_border);

        // 标题栏（可拖拽） + 右上角 × 关闭
        c.draw_text(
            &self.payload.title,
            &c.font_body_medium,
            rect(14.0, 8.0, POP_W - 76.0, 36.0),
            pal.accent,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
        c.draw_text(
            "Esc  ×",
            &c.font_mono,
            rect(POP_W - 72.0, 8.0, POP_W - 12.0, 36.0),
            pal.text_muted,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        c.draw_line(0.0, 40.0, POP_W, 40.0, 1.0, pal.divider);

        // 原文区块
        let src_box = rect(14.0, 48.0, POP_W - 14.0, 128.0);
        c.fill_rounded_rect(src_box, 8.0, pal.control_bg);
        c.draw_text(
            &self.payload.source_text,
            &c.font_small,
            rect(src_box.left + 10.0, src_box.top + 8.0, src_box.right - 10.0, src_box.bottom - 8.0),
            pal.text_primary,
            ALIGN_LEFT,
            VALIGN_TOP,
        );

        // 译文 / 解码结果区块
        let dst_box = rect(14.0, 136.0, POP_W - 14.0, 220.0);
        c.fill_rounded_rect(dst_box, 8.0, pal.accent_soft_bg);
        c.stroke_rounded_rect(dst_box, 8.0, 1.0, pal.accent);
        c.draw_text(
            &self.payload.translated_text,
            &c.font_body,
            rect(dst_box.left + 10.0, dst_box.top + 8.0, dst_box.right - 10.0, dst_box.bottom - 8.0),
            pal.text_primary,
            ALIGN_LEFT,
            VALIGN_TOP,
        );

        // 底部按钮区：复制原文 | （原位贴屏） | 复制译文
        let by0 = 232.0;
        let by1 = 262.0;

        let btn_src = rect(14.0, by0, 114.0, by1);
        c.fill_rounded_rect(btn_src, 7.0, pal.control_bg);
        c.stroke_rounded_rect(btn_src, 7.0, 1.0, pal.control_border);
        c.draw_text("复制原文", &c.font_small, btn_src, pal.text_primary, ALIGN_CENTER, VALIGN_CENTER);

        if self.payload.overlay.is_some() {
            let btn_pin = rect(124.0, by0, 232.0, by1);
            c.fill_rounded_rect(btn_pin, 7.0, pal.control_bg);
            c.stroke_rounded_rect(btn_pin, 7.0, 1.0, pal.accent);
            c.draw_text("原位贴屏译文", &c.font_small, btn_pin, pal.accent, ALIGN_CENTER, VALIGN_CENTER);
        }

        let btn_copy = rect(POP_W - 134.0, by0, POP_W - 14.0, by1);
        c.fill_rounded_rect(btn_copy, 7.0, pal.accent);
        c.draw_text(
            "复制译文",
            &c.font_small,
            btn_copy,
            rgb(0xFFFFFF),
            ALIGN_CENTER,
            VALIGN_CENTER,
        );

        if unsafe { c.rt.EndDraw(None, None) }.is_err() {
            self.canvas = None;
        }
    }
}

/// 若弹窗已打开则原地无闪烁更新内容（如离线 OCR 先出结果，异步译文到达后再刷新）
pub fn show(
    host_hwnd: HWND,
    current: &mut Option<HWND>,
    payload: OcrPopupPayload,
    theme_mode: &str,
) {
    if let Some(existing) = *current {
        unsafe {
            if IsWindow(Some(existing)).as_bool() {
                let ptr = GetWindowLongPtrW(existing, GWLP_USERDATA) as *mut OcrPopupState;
                if !ptr.is_null() {
                    (*ptr).payload = payload;
                    (*ptr).theme_mode = theme_mode.to_string();
                    let _ = InvalidateRect(Some(existing), None, false);
                    return;
                }
            }
        }
        *current = None;
    }

    unsafe {
        let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(ocr_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: OCR_POPUP_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let state = Box::new(OcrPopupState {
            hwnd: HWND::default(),
            host_hwnd,
            canvas: None,
            dpi: 96.0,
            theme_mode: theme_mode.to_string(),
            payload,
        });
        let ptr = Box::into_raw(state);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            OCR_POPUP_CLASS,
            w!("PrismLite OCR 识字与译文"),
            WS_POPUP,
            0,
            0,
            POP_W as i32,
            POP_H as i32,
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
        let w_px = (POP_W * dpi / 96.0).round() as i32;
        let h_px = (POP_H * dpi / 96.0).round() as i32;

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let sw = GetSystemMetrics(SM_CXSCREEN).max(800);
        let sh = GetSystemMetrics(SM_CYSCREEN).max(600);
        let x = (pt.x + 12).min(sw - w_px - 16).max(16);
        let y = (pt.y + 12).min(sh - h_px - 48).max(16);

        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, Default::default());
        apply_window_chrome(hwnd, resolve_palette(theme_mode).is_dark);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        *current = Some(hwnd);
    }
}

unsafe extern "system" fn ocr_wnd_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OcrPopupState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_KEYDOWN => {
                if wparam.0 == VK_ESCAPE.0 as usize {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = state.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32);
                let y = state.px_to_dip(((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                // 标题栏：右侧点击关闭，其余区域支持拖动
                if y <= 40.0 {
                    if x >= POP_W - 72.0 {
                        let _ = DestroyWindow(hwnd);
                    } else {
                        let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(2)), Some(LPARAM(0)));
                    }
                    return LRESULT(0);
                }
                if (228.0..=266.0).contains(&y) {
                    if x >= 124.0 && x <= 232.0 {
                        if let Some((ox, oy, ow, oh, px)) = state.payload.overlay.take() {
                            pin::create_pin_window(ox, oy, ow as i32, oh as i32, px);
                            let _ = DestroyWindow(hwnd);
                            return LRESULT(0);
                        }
                    }
                    let copy_text = if x >= POP_W - 138.0 {
                        Some(state.payload.translated_text.clone())
                    } else if x <= 118.0 {
                        Some(state.payload.source_text.clone())
                    } else {
                        None
                    };
                    if let Some(txt) = copy_text {
                        let boxed = Box::into_raw(Box::new(txt));
                        let _ = PostMessageW(
                            Some(state.host_hwnd),
                            WM_APP_OCR_COPY_TEXT,
                            WPARAM(boxed as usize),
                            LPARAM(0),
                        );
                        let _ = DestroyWindow(hwnd);
                    }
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
            WM_NCDESTROY => {
                let host = state.host_hwnd;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                let _ = PostMessageW(Some(host), WM_APP_OCR_CLOSED, WPARAM(0), LPARAM(0));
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
