//! 快捷 OCR / 二维码 / 原位译文结果浮窗（类微信/PixPin 可自由划选 + 滚动体验）
//! - 离线 OCR 完成后毫秒级弹出，后台异步翻译到达后原地无闪烁更新
//! - 内置两个原生 Win32 只读可滚动 EDIT 文本框：支持鼠标自由划选局部文字/数字 Ctrl+C，超长多行文本自动滚动不截断
//! - 支持左键拖拽标题栏、一键「复制原文 / 原位贴屏译文 / 复制译文」、Esc 或右上角 × 关闭

use crate::core::lifecycle::{WM_APP_OCR_CLOSED, WM_APP_OCR_COPY_TEXT};
use crate::core::theme::{apply_window_chrome, resolve_palette, rgb};
use crate::gfx::d2d::{ALIGN_CENTER, ALIGN_LEFT, D2dCanvas, VALIGN_CENTER};
use crate::modules::capture::pin;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FONT_CHARSET,
    FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY, HBRUSH, HDC, HFONT, InvalidateRect,
    PAINTSTRUCT, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, ES_AUTOVSCROLL,
    ES_MULTILINE, ES_READONLY, GWLP_USERDATA, GetCursorPos, GetSystemMetrics, GetWindowLongPtrW,
    HWND_TOPMOST, IDC_ARROW, IsWindow, LoadCursorW, MoveWindow, PostMessageW, RegisterClassExW,
    SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CTLCOLORSTATIC,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_NCCREATE, WM_NCDESTROY, WM_NCLBUTTONDOWN,
    WM_PAINT, WM_SETFONT, WNDCLASSEXW, WS_CHILD, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

const OCR_POPUP_CLASS: PCWSTR = w!("SnowAirLite_OcrPopup_v1");
const POP_W: f32 = 480.0;
const POP_H: f32 = 344.0;

pub struct OcrPopupPayload {
    pub title: String,
    pub source_text: String,
    pub translated_text: String,
    /// 可选：按行局部覆盖的原位译文贴图（点击「原位贴屏译文」一键贴回原坐标）
    pub overlay: Option<(i32, i32, u32, u32, Vec<u8>)>,
}

struct OcrPopupState {
    hwnd: HWND,
    host_hwnd: HWND,
    canvas: Option<D2dCanvas>,
    dpi: f32,
    theme_mode: String,
    payload: OcrPopupPayload,
    src_edit: HWND,
    dst_edit: HWND,
    edit_font: HFONT,
    src_brush: HBRUSH,
    dst_brush: HBRUSH,
    brush_is_dark: bool,
}

impl OcrPopupState {
    fn px_to_dip(&self, px: i32) -> f32 {
        px as f32 * 96.0 / self.dpi.max(96.0)
    }

    fn dip_to_px(&self, dip: f32) -> i32 {
        (dip * self.dpi.max(96.0) / 96.0).round() as i32
    }

    fn ensure_brushes(&mut self, is_dark: bool) {
        if !self.src_brush.0.is_null() && self.brush_is_dark == is_dark {
            return;
        }
        unsafe {
            if !self.src_brush.0.is_null() {
                let _ = DeleteObject(self.src_brush.into());
            }
            if !self.dst_brush.0.is_null() {
                let _ = DeleteObject(self.dst_brush.into());
            }
            // COLORREF = 0x00BBGGRR
            let src_col = if is_dark { COLORREF(0x002B_211B) } else { COLORREF(0x00F6_F3F1) };
            let dst_col = if is_dark { COLORREF(0x003B_281D) } else { COLORREF(0x00FF_F4EB) };
            self.src_brush = CreateSolidBrush(src_col);
            self.dst_brush = CreateSolidBrush(dst_col);
            self.brush_is_dark = is_dark;
        }
    }

    fn sync_edit_texts(&self) {
        let to_crlf = |s: &str| -> Vec<u16> {
            s.replace("\r\n", "\n")
                .replace('\n', "\r\n")
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect()
        };
        unsafe {
            if !self.src_edit.is_invalid() {
                let w1 = to_crlf(&self.payload.source_text);
                let _ = SetWindowTextW(self.src_edit, PCWSTR(w1.as_ptr()));
            }
            if !self.dst_edit.is_invalid() {
                let w2 = to_crlf(&self.payload.translated_text);
                let _ = SetWindowTextW(self.dst_edit, PCWSTR(w2.as_ptr()));
            }
        }
    }

    fn layout_edits(&self) {
        unsafe {
            if !self.src_edit.is_invalid() {
                let _ = MoveWindow(
                    self.src_edit,
                    self.dip_to_px(22.0),
                    self.dip_to_px(70.0),
                    self.dip_to_px(POP_W - 44.0),
                    self.dip_to_px(96.0),
                    true,
                );
            }
            if !self.dst_edit.is_invalid() {
                let _ = MoveWindow(
                    self.dst_edit,
                    self.dip_to_px(22.0),
                    self.dip_to_px(196.0),
                    self.dip_to_px(POP_W - 44.0),
                    self.dip_to_px(92.0),
                    true,
                );
            }
        }
    }

    fn paint(&mut self) {
        let pal = resolve_palette(&self.theme_mode);
        self.ensure_brushes(pal.is_dark);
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

        // 原文区块（可自由鼠标划选局部复制 + 上下滚动）
        c.draw_text(
            "识别原文（支持鼠标划选任意片段 Ctrl+C，长文本可滚轮滚动）",
            &c.font_small,
            rect(16.0, 44.0, POP_W - 16.0, 62.0),
            pal.text_muted,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
        let src_box = rect(14.0, 64.0, POP_W - 14.0, 172.0);
        c.fill_rounded_rect(src_box, 8.0, pal.control_bg);
        c.stroke_rounded_rect(src_box, 8.0, 1.0, pal.control_border);

        // 译文 / 解码结果区块
        c.draw_text(
            "译文 / 解码结果",
            &c.font_small,
            rect(16.0, 174.0, POP_W - 16.0, 190.0),
            pal.accent,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
        let dst_box = rect(14.0, 191.0, POP_W - 14.0, 294.0);
        c.fill_rounded_rect(dst_box, 8.0, pal.accent_soft_bg);
        c.stroke_rounded_rect(dst_box, 8.0, 1.0, pal.accent);

        // 底部按钮区：复制原文 | （原位贴屏译文） | 复制译文
        let by0 = 304.0;
        let by1 = 334.0;

        let btn_src = rect(14.0, by0, 118.0, by1);
        c.fill_rounded_rect(btn_src, 7.0, pal.control_bg);
        c.stroke_rounded_rect(btn_src, 7.0, 1.0, pal.control_border);
        c.draw_text("复制全文", &c.font_small, btn_src, pal.text_primary, ALIGN_CENTER, VALIGN_CENTER);

        if self.payload.overlay.is_some() {
            let btn_pin = rect(128.0, by0, 240.0, by1);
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

impl Drop for OcrPopupState {
    fn drop(&mut self) {
        self.canvas = None;
        unsafe {
            if !self.edit_font.0.is_null() {
                let _ = DeleteObject(self.edit_font.into());
            }
            if !self.src_brush.0.is_null() {
                let _ = DeleteObject(self.src_brush.into());
            }
            if !self.dst_brush.0.is_null() {
                let _ = DeleteObject(self.dst_brush.into());
            }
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
                    (*ptr).sync_edit_texts();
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
            src_edit: HWND::default(),
            dst_edit: HWND::default(),
            edit_font: HFONT::default(),
            src_brush: HBRUSH::default(),
            dst_brush: HBRUSH::default(),
            brush_is_dark: false,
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

        // 创建两个原生只读可滚动 EDIT 控件（支持鼠标划选任意文字 Ctrl+C 与滚轮滚动）
        let font_h = -((14.0 * dpi / 96.0).round() as i32);
        let hfont = CreateFontW(
            font_h,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            FONT_CHARSET(1),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(5),
            0,
            w!("Microsoft YaHei UI"),
        );
        (*ptr).edit_font = hfont;

        let edit_style = WINDOW_STYLE(
            WS_CHILD.0
                | WS_VISIBLE.0
                | WS_VSCROLL.0
                | (ES_MULTILINE as u32)
                | (ES_AUTOVSCROLL as u32)
                | (ES_READONLY as u32),
        );
        if let Ok(e1) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR::null(),
            edit_style,
            0,
            0,
            100,
            60,
            Some(hwnd),
            None,
            Some(hinst.into()),
            None,
        ) {
            let _ = SendMessageW(e1, WM_SETFONT, Some(WPARAM(hfont.0 as usize)), Some(LPARAM(1)));
            (*ptr).src_edit = e1;
        }
        if let Ok(e2) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR::null(),
            edit_style,
            0,
            0,
            100,
            60,
            Some(hwnd),
            None,
            Some(hinst.into()),
            None,
        ) {
            let _ = SendMessageW(e2, WM_SETFONT, Some(WPARAM(hfont.0 as usize)), Some(LPARAM(1)));
            (*ptr).dst_edit = e2;
        }

        (*ptr).layout_edits();
        (*ptr).sync_edit_texts();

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
            WM_CTLCOLORSTATIC => {
                let hdc = HDC(wparam.0 as *mut std::ffi::c_void);
                let ctrl = HWND(lparam.0 as *mut std::ffi::c_void);
                let is_dark = resolve_palette(&state.theme_mode).is_dark;
                state.ensure_brushes(is_dark);
                let is_dst = ctrl == state.dst_edit;
                if is_dark {
                    SetTextColor(hdc, COLORREF(0x00F5_F3F2));
                    SetBkColor(
                        hdc,
                        if is_dst { COLORREF(0x003B_281D) } else { COLORREF(0x002B_211B) },
                    );
                } else {
                    SetTextColor(hdc, COLORREF(0x001F_1A16));
                    SetBkColor(
                        hdc,
                        if is_dst { COLORREF(0x00FF_F4EB) } else { COLORREF(0x00F6_F3F1) },
                    );
                }
                let br = if is_dst { state.dst_brush } else { state.src_brush };
                LRESULT(br.0 as isize)
            }
            WM_KEYDOWN => {
                if wparam.0 == VK_ESCAPE.0 as usize {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = state.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32);
                let y = state.px_to_dip(((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                if y <= 40.0 {
                    if x >= POP_W - 72.0 {
                        let _ = DestroyWindow(hwnd);
                    } else {
                        let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(2)), Some(LPARAM(0)));
                    }
                    return LRESULT(0);
                }
                if (300.0..=338.0).contains(&y) {
                    if x >= 128.0 && x <= 240.0 {
                        if let Some((ox, oy, ow, oh, px)) = state.payload.overlay.take() {
                            pin::create_pin_window(ox, oy, ow as i32, oh as i32, px);
                            let _ = DestroyWindow(hwnd);
                            return LRESULT(0);
                        }
                    }
                    let copy_text = if x >= POP_W - 138.0 {
                        Some(state.payload.translated_text.clone())
                    } else if x <= 122.0 {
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
