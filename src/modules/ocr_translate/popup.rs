//! 仿微信 PC 版「提取文字」左右分栏对照式 OCR / 翻译浮窗
//! - 截图 OCR 模式（780×480 DIP 左右分栏）：
//!   * 左栏：暗色画布等比居中展示截图原图，方便边看原图边核对识别结果
//!   * 右栏：顶部「提取文字 | 翻译」标签切换（支持 ←/→ 切 Tab）+ 超大可划选/可滚动只读文本框 + 底部「复制全部 / 原位贴屏译文」
//! - 纯文本翻译模式（460×340 DIP 单栏）：无多余空白，直出译文
//! - 支持标题栏拖拽、文本框内按 Esc 直接关闭、关闭即销毁所有位图与 GDI 资源

use crate::core::lifecycle::{WM_APP_OCR_CLOSED, WM_APP_OCR_COPY_TEXT};
use crate::core::theme::{apply_window_chrome, resolve_palette, rgb, rgba};
use crate::gfx::d2d::{ALIGN_CENTER, ALIGN_LEFT, D2dCanvas, VALIGN_CENTER};
use crate::modules::capture::pin;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, ID2D1Bitmap,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FONT_CHARSET,
    FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY, HBRUSH, HDC, HFONT, InvalidateRect,
    PAINTSTRUCT, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CONTROL, VK_ESCAPE, VK_LEFT, VK_RIGHT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, GWLP_USERDATA, GWLP_WNDPROC, GetParent,
    GetSystemMetrics, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, IsWindow, KillTimer,
    LoadCursorW, MoveWindow, PostMessageW, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW,
    ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CTLCOLORSTATIC, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_NCCREATE, WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_PAINT, WM_SETFONT, WM_TIMER,
    WNDCLASSEXW, WNDPROC, WS_CHILD, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

const OCR_POPUP_CLASS: PCWSTR = w!("SnowAirLite_OcrPopup_v1");
const TIMER_COPIED_FLASH: usize = 9;
const EM_SETSEL: u32 = 0x00B1;
const SPLIT_W: f32 = 780.0;
const SPLIT_H: f32 = 480.0;
const LEFT_PANE_W: f32 = 396.0;
const SOLO_W: f32 = 460.0;
const SOLO_H: f32 = 340.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum OcrTab {
    Source,
    Translate,
}

pub struct OcrPopupPayload {
    pub title: String,
    pub source_text: String,
    pub translated_text: String,
    /// 可选：按行局部覆盖的原位译文贴图（点击「原位贴屏译文」一键贴回原坐标）
    pub overlay: Option<(i32, i32, u32, u32, Vec<u8>)>,
    /// 可选：截图原图 (w, h, bgra)，有值时自动启用微信同款左右分栏对照布局
    pub preview_img: Option<(u32, u32, Vec<u8>)>,
    /// 首次打开时默认停留在「翻译」页（如纯文本翻译 / 二维码结果）还是「提取文字」页
    pub default_translate_tab: bool,
    /// 若为 true（阶段 2 异步译文刷新）且用户已手动关闭弹窗，则静默忽略不再重新弹出
    pub is_update_only: bool,
}

struct OcrPopupState {
    hwnd: HWND,
    host_hwnd: HWND,
    canvas: Option<D2dCanvas>,
    bmp_preview: Option<ID2D1Bitmap>,
    dpi: f32,
    theme_mode: String,
    payload: OcrPopupPayload,
    active_tab: OcrTab,
    is_split: bool,
    copied_flash: bool,
    text_edit: HWND,
    orig_edit_proc: WNDPROC,
    edit_font: HFONT,
    edit_brush: HBRUSH,
    brush_is_dark: bool,
}

impl OcrPopupState {
    fn win_w(&self) -> f32 {
        if self.is_split { SPLIT_W } else { SOLO_W }
    }

    fn win_h(&self) -> f32 {
        if self.is_split { SPLIT_H } else { SOLO_H }
    }

    fn right_x(&self) -> f32 {
        if self.is_split { LEFT_PANE_W } else { 0.0 }
    }

    fn px_to_dip(&self, px: i32) -> f32 {
        px as f32 * 96.0 / self.dpi.max(96.0)
    }

    fn dip_to_px(&self, dip: f32) -> i32 {
        (dip * self.dpi.max(96.0) / 96.0).round() as i32
    }

    fn ensure_brush(&mut self, is_dark: bool) {
        if !self.edit_brush.0.is_null() && self.brush_is_dark == is_dark {
            return;
        }
        unsafe {
            if !self.edit_brush.0.is_null() {
                let _ = DeleteObject(self.edit_brush.into());
            }
            // 与右侧卡片背景完全融为一体（COLORREF = 0x00BBGGRR）
            let col = if is_dark { COLORREF(0x0022_1E1E) } else { COLORREF(0x00FF_FFFF) };
            self.edit_brush = CreateSolidBrush(col);
            self.brush_is_dark = is_dark;
        }
    }

    fn ensure_preview_bitmap(&mut self) {
        if self.bmp_preview.is_some() {
            return;
        }
        let Some((w, h, ref bgra)) = self.payload.preview_img else {
            return;
        };
        if w == 0 || h == 0 || bgra.len() < (w * h * 4) as usize {
            return;
        }
        let Some(c) = &self.canvas else { return };
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            self.bmp_preview = c
                .rt
                .CreateBitmap(
                    D2D_SIZE_U { width: w, height: h },
                    Some(bgra.as_ptr() as *const std::ffi::c_void),
                    w * 4,
                    &props,
                )
                .ok();
        }
    }

    fn current_text(&self) -> &str {
        match self.active_tab {
            OcrTab::Source => &self.payload.source_text,
            OcrTab::Translate => &self.payload.translated_text,
        }
    }

    fn sync_edit_text(&self) {
        if self.text_edit.is_invalid() {
            return;
        }
        let wide: Vec<u16> = self
            .current_text()
            .replace("\r\n", "\n")
            .replace('\n', "\r\n")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let _ = SetWindowTextW(self.text_edit, PCWSTR(wide.as_ptr()));
        }
    }

    fn layout_edit(&self) {
        if self.text_edit.is_invalid() {
            return;
        }
        let rx = self.right_x();
        let rw = self.win_w() - rx;
        let wh = self.win_h();
        unsafe {
            let _ = MoveWindow(
                self.text_edit,
                self.dip_to_px(rx + 18.0),
                self.dip_to_px(56.0),
                self.dip_to_px(rw - 36.0),
                self.dip_to_px(wh - 122.0),
                true,
            );
        }
    }

    fn switch_tab(&mut self, next: OcrTab) {
        if self.active_tab != next {
            self.active_tab = next;
            self.copied_flash = false;
            self.sync_edit_text();
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_COPIED_FLASH);
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn paint(&mut self) {
        let pal = resolve_palette(&self.theme_mode);
        self.ensure_brush(pal.is_dark);
        if self.canvas.is_none() {
            if let Ok(c) = D2dCanvas::new(self.hwnd, self.dpi) {
                self.canvas = Some(c);
            }
        }
        self.ensure_preview_bitmap();

        let ww = self.win_w();
        let wh = self.win_h();
        let rx = self.right_x();
        let is_split = self.is_split;
        let active_tab = self.active_tab;
        let has_overlay = self.payload.overlay.is_some();
        let img_dim = self.payload.preview_img.as_ref().map(|(w, h, _)| (*w, *h));
        let title_hint = self.payload.title.clone();

        let Some(c) = &self.canvas else { return };

        unsafe {
            c.rt.BeginDraw();
            c.rt.Clear(Some(&pal.card_bg));
        }

        // ============================================================
        // 左栏：微信同款原图对照画布（仅截图 OCR 模式）
        // ============================================================
        if is_split {
            let left_bg = if pal.is_dark { rgb(0x141417) } else { rgb(0xF3F3F5) };
            c.fill_rect(rect(0.0, 0.0, LEFT_PANE_W, wh), left_bg);

            // 左栏顶部轻量标识（同时支持拖拽）
            c.draw_text(
                "截图原图对照",
                &c.font_small,
                rect(16.0, 10.0, LEFT_PANE_W - 16.0, 36.0),
                pal.text_muted,
                ALIGN_LEFT,
                VALIGN_CENTER,
            );
            if let Some((iw, ih)) = img_dim {
                c.draw_text(
                    &format!("{iw} × {ih}"),
                    &c.font_mono,
                    rect(16.0, wh - 34.0, LEFT_PANE_W - 16.0, wh - 10.0),
                    pal.text_muted,
                    ALIGN_CENTER,
                    VALIGN_CENTER,
                );
                if let Some(bmp) = &self.bmp_preview {
                    let area_w = LEFT_PANE_W - 36.0;
                    let area_h = wh - 88.0;
                    let scale = (area_w / iw.max(1) as f32).min(area_h / ih.max(1) as f32).min(1.5);
                    let dw = iw as f32 * scale;
                    let dh = ih as f32 * scale;
                    let dx = (LEFT_PANE_W - dw) * 0.5;
                    let dy = 44.0 + (area_h - dh) * 0.5;
                    let dst = rect(dx, dy, dx + dw, dy + dh);
                    c.fill_rounded_rect(
                        rect(dx - 2.0, dy + 2.0, dx + dw + 2.0, dy + dh + 5.0),
                        6.0,
                        rgba(0x000000, 0.16),
                    );
                    unsafe {
                        c.rt.DrawBitmap(
                            bmp,
                            Some(&dst),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                    c.stroke_rounded_rect(dst, 2.0, 1.0, pal.card_border);
                }
            }
            c.draw_line(LEFT_PANE_W, 0.0, LEFT_PANE_W, wh, 1.0, pal.divider);
        }

        // ============================================================
        // 右栏：微信风顶部「提取文字 | 翻译」标签 + 超大划选文本区 + 底部按钮
        // ============================================================
        let tab1_r = rect(rx + 16.0, 8.0, rx + 98.0, 40.0);
        let tab2_r = rect(rx + 104.0, 8.0, rx + 178.0, 40.0);
        let tab_accent = pal.accent; // 与全站统一使用棱光主题蓝

        let is_src = active_tab == OcrTab::Source;
        c.draw_text(
            "提取文字",
            if is_src { &c.font_body_medium } else { &c.font_body },
            tab1_r,
            if is_src { pal.text_primary } else { pal.text_muted },
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        c.draw_text(
            "翻译",
            if !is_src { &c.font_body_medium } else { &c.font_body },
            tab2_r,
            if !is_src { pal.text_primary } else { pal.text_muted },
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        let ind = if is_src { tab1_r } else { tab2_r };
        c.fill_rounded_rect(rect(ind.left + 14.0, 41.0, ind.right - 14.0, 44.0), 1.5, tab_accent);

        // 右上角关闭按钮
        c.draw_text(
            "Esc  ×",
            &c.font_mono,
            rect(ww - 74.0, 8.0, ww - 12.0, 40.0),
            pal.text_muted,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        c.draw_line(rx, 45.0, ww, 45.0, 1.0, pal.divider);

        // 底部操作栏（固定高度 56 DIP）
        let foot_top = wh - 56.0;
        c.draw_line(rx, foot_top, ww, foot_top, 1.0, pal.divider);

        let by0 = foot_top + 12.0;
        let by1 = foot_top + 42.0;

        if has_overlay {
            let pin_r = rect(rx + 16.0, by0, rx + 124.0, by1);
            c.fill_rounded_rect(pin_r, 7.0, pal.control_bg);
            c.stroke_rounded_rect(pin_r, 7.0, 1.0, pal.accent);
            c.draw_text("原位贴屏译文", &c.font_small, pin_r, pal.accent, ALIGN_CENTER, VALIGN_CENTER);
        } else if !super::paddle_ocr::is_installed() && !self.payload.title.contains("翻译") {
            // 未安装高精度插件时，在左下角提供极轻的升级入口
            c.draw_text(
                "升级高精度 OCR ↗",
                &c.font_small,
                rect(rx + 16.0, by0, rx + 150.0, by1),
                pal.text_muted,
                ALIGN_LEFT,
                VALIGN_CENTER,
            );
        } else {
            // 左侧显示轻状态（如 正在翻译... / 微软翻译）
            c.draw_text(
                &title_hint,
                &c.font_small,
                rect(rx + 16.0, by0, ww - 140.0, by1),
                pal.text_muted,
                ALIGN_LEFT,
                VALIGN_CENTER,
            );
        }

        let copy_r = rect(ww - 124.0, by0, ww - 16.0, by1);
        let copy_bg = if self.copied_flash { pal.accent_hover } else { pal.primary_btn_bg };
        let copy_label = if self.copied_flash {
            "已复制"
        } else if is_src {
            "复制全部"
        } else {
            "复制译文"
        };
        c.fill_rounded_rect(copy_r, 7.0, copy_bg);
        c.draw_text(
            copy_label,
            &c.font_small,
            copy_r,
            pal.primary_btn_fg,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );

        // 整体精致外框
        c.stroke_rounded_rect(rect(0.5, 0.5, ww - 0.5, wh - 0.5), 10.0, 1.0, pal.card_border);

        if unsafe { c.rt.EndDraw(None, None) }.is_err() {
            self.bmp_preview = None;
            self.canvas = None;
        }
    }
}

impl Drop for OcrPopupState {
    fn drop(&mut self) {
        self.bmp_preview = None;
        self.canvas = None;
        unsafe {
            if !self.edit_font.0.is_null() {
                let _ = DeleteObject(self.edit_font.into());
            }
            if !self.edit_brush.0.is_null() {
                let _ = DeleteObject(self.edit_brush.into());
            }
        }
    }
}

/// 打开或原地无闪烁更新微信风 OCR / 翻译浮窗
pub fn show(
    host_hwnd: HWND,
    current: &mut Option<HWND>,
    mut payload: OcrPopupPayload,
    theme_mode: &str,
) {
    if let Some(existing) = *current {
        unsafe {
            if IsWindow(Some(existing)).as_bool() {
                let ptr = GetWindowLongPtrW(existing, GWLP_USERDATA) as *mut OcrPopupState;
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    // 若新 payload 没带图但旧窗口本来有图，保留原图避免闪烁与重绘开销
                    if payload.preview_img.is_none() && st.payload.preview_img.is_some() {
                        payload.preview_img = st.payload.preview_img.take();
                    } else if payload.preview_img.is_some() {
                        st.bmp_preview = None;
                    }
                    let need_sync = match st.active_tab {
                        OcrTab::Source => st.payload.source_text != payload.source_text,
                        OcrTab::Translate => st.payload.translated_text != payload.translated_text,
                    };
                    st.payload = payload;
                    st.theme_mode = theme_mode.to_string();
                    if need_sync {
                        st.sync_edit_text();
                    }
                    let _ = InvalidateRect(Some(existing), None, false);
                    return;
                }
            }
        }
        *current = None;
    }

    // 阶段 2 后台翻译到达时用户已手动关窗，则静默忽略不再重新打扰
    if payload.is_update_only {
        return;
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

        let is_split = payload.preview_img.is_some();
        let active_tab = if payload.default_translate_tab {
            OcrTab::Translate
        } else {
            OcrTab::Source
        };
        let ww = if is_split { SPLIT_W } else { SOLO_W };
        let wh = if is_split { SPLIT_H } else { SOLO_H };

        let state = Box::new(OcrPopupState {
            hwnd: HWND::default(),
            host_hwnd,
            canvas: None,
            bmp_preview: None,
            dpi: 96.0,
            theme_mode: theme_mode.to_string(),
            payload,
            active_tab,
            is_split,
            copied_flash: false,
            text_edit: HWND::default(),
            orig_edit_proc: None,
            edit_font: HFONT::default(),
            edit_brush: HBRUSH::default(),
            brush_is_dark: false,
        });
        let ptr = Box::into_raw(state);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            OCR_POPUP_CLASS,
            w!("PrismLite 提取文字与翻译"),
            WS_POPUP,
            0,
            0,
            ww as i32,
            wh as i32,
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
        let w_px = (ww * dpi / 96.0).round() as i32;
        let h_px = (wh * dpi / 96.0).round() as i32;

        let font_h = -((15.0 * dpi / 96.0).round() as i32);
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
        if let Ok(ed) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR::null(),
            edit_style,
            0,
            0,
            200,
            200,
            Some(hwnd),
            None,
            Some(hinst.into()),
            None,
        ) {
            let _ = SendMessageW(ed, WM_SETFONT, Some(WPARAM(hfont.0 as usize)), Some(LPARAM(1)));
            let prev = SetWindowLongPtrW(ed, GWLP_WNDPROC, edit_sub_proc as *const () as isize);
            (*ptr).orig_edit_proc = std::mem::transmute::<isize, WNDPROC>(prev);
            (*ptr).text_edit = ed;
        }

        (*ptr).layout_edit();
        (*ptr).sync_edit_text();

        // 居中弹出，阅读与核对最舒适
        let sw = GetSystemMetrics(SM_CXSCREEN).max(800);
        let sh = GetSystemMetrics(SM_CYSCREEN).max(600);
        let x = ((sw - w_px) / 2).max(16);
        let y = ((sh - h_px) / 2).max(16);

        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, Default::default());
        apply_window_chrome(hwnd, resolve_palette(theme_mode).is_dark);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        *current = Some(hwnd);
    }
}

/// 子类化文本框：支持 Esc 一键关闭与 Ctrl+A 全选（与微信 PC 版体验一致）
unsafe extern "system" fn edit_sub_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let parent = GetParent(hwnd).unwrap_or_default();
        let ptr = GetWindowLongPtrW(parent, GWLP_USERDATA) as *mut OcrPopupState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;
        if msg == WM_KEYDOWN {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                let _ = DestroyWindow(parent);
                return LRESULT(0);
            }
            if vk == b'A' as u16 && GetKeyState(VK_CONTROL.0 as i32) < 0 {
                let _ = SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                return LRESULT(0);
            }
        }
        CallWindowProcW(state.orig_edit_proc, hwnd, msg, wparam, lparam)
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
                let is_dark = resolve_palette(&state.theme_mode).is_dark;
                state.ensure_brush(is_dark);
                if is_dark {
                    SetTextColor(hdc, COLORREF(0x00F5_F3F2));
                    SetBkColor(hdc, COLORREF(0x0022_1C19));
                } else {
                    SetTextColor(hdc, COLORREF(0x001F_1A16));
                    SetBkColor(hdc, COLORREF(0x00FF_FFFF));
                }
                LRESULT(state.edit_brush.0 as isize)
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    let _ = DestroyWindow(hwnd);
                } else if vk == VK_LEFT.0 {
                    state.switch_tab(OcrTab::Source);
                } else if vk == VK_RIGHT.0 {
                    state.switch_tab(OcrTab::Translate);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = state.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32);
                let y = state.px_to_dip(((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                let ww = state.win_w();
                let wh = state.win_h();
                let rx = state.right_x();

                // 顶部栏：切换「提取文字 / 翻译」、点击关闭，其余区域拖拽窗口
                if y <= 45.0 {
                    if x >= ww - 74.0 {
                        let _ = DestroyWindow(hwnd);
                    } else if x >= rx + 16.0 && x <= rx + 98.0 {
                        state.switch_tab(OcrTab::Source);
                    } else if x >= rx + 104.0 && x <= rx + 178.0 {
                        state.switch_tab(OcrTab::Translate);
                    } else {
                        let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(2)), Some(LPARAM(0)));
                    }
                    return LRESULT(0);
                }

                // 左栏原图区支持直接拖动整个窗口
                if state.is_split && x < LEFT_PANE_W {
                    let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(2)), Some(LPARAM(0)));
                    return LRESULT(0);
                }

                // 底部按钮区
                let foot_top = wh - 56.0;
                if y >= foot_top + 8.0 && y <= wh - 8.0 {
                    if x >= rx + 16.0 && x <= rx + 148.0 {
                        if let Some((ox, oy, ow, oh, px)) = state.payload.overlay.take() {
                            pin::create_pin_window(ox, oy, ow as i32, oh as i32, px);
                            let _ = DestroyWindow(hwnd);
                            return LRESULT(0);
                        } else if !super::paddle_ocr::is_installed()
                            && !state.payload.title.contains("翻译")
                        {
                            let url: Vec<u16> = "https://github.com/jamie-fu/PrismLite/releases/latest"
                                .encode_utf16()
                                .chain(std::iter::once(0))
                                .collect();
                            let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
                            let _ = windows::Win32::UI::Shell::ShellExecuteW(
                                None,
                                PCWSTR(op.as_ptr()),
                                PCWSTR(url.as_ptr()),
                                PCWSTR::null(),
                                PCWSTR::null(),
                                windows::Win32::UI::WindowsAndMessaging::SW_SHOW,
                            );
                            return LRESULT(0);
                        }
                    }
                    if x >= ww - 128.0 && x <= ww - 12.0 {
                        let txt = state.current_text().to_string();
                        let boxed = Box::into_raw(Box::new(txt));
                        let _ = PostMessageW(
                            Some(state.host_hwnd),
                            WM_APP_OCR_COPY_TEXT,
                            WPARAM(boxed as usize),
                            LPARAM(0),
                        );
                        state.copied_flash = true;
                        let _ = SetTimer(Some(hwnd), TIMER_COPIED_FLASH, 1500, None);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == TIMER_COPIED_FLASH {
                    let _ = KillTimer(Some(hwnd), TIMER_COPIED_FLASH);
                    state.copied_flash = false;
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
