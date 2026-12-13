//! 光标旁极简 5 条剪切板浮层（WS_EX_NOACTIVATE 不抢焦点）
//! - 支持按住 Ctrl 连按 V 时实时高亮当前槽位，也支持 Alt+V 弹出后单击 / 置顶 / 删除
//! - 按需创建，关闭/松开 Ctrl 即 DestroyWindow + Drop Direct2D 上下文

use crate::core::lifecycle::{WM_APP_CLIP_POPUP_ACTION, WM_APP_CLIP_POPUP_CLOSED};
use crate::core::theme::{Palette, apply_window_chrome, resolve_palette, rgb};
use crate::gfx::d2d::{ALIGN_CENTER, ALIGN_LEFT, D2dCanvas, VALIGN_CENTER};
use crate::modules::clipboard::ring5::{ClipEntry, ClipPayload, ClipboardRing5};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_NUMPAD1, VK_NUMPAD5, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW, HCURSOR, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, LoadCursorW, MA_NOACTIVATE, PostMessageW, RegisterClassExW, SM_CXSCREEN,
    SM_CYSCREEN, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetCursor, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY,
    WM_PAINT, WM_SETCURSOR, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

const POPUP_CLASS: PCWSTR = w!("SnowAirLite_ClipPopup5_v1");
const POPUP_W_DIP: f32 = 344.0;
const ROW_H_DIP: f32 = 44.0;
const HEADER_H_DIP: f32 = 32.0;

// WM_APP_CLIP_POPUP_ACTION WPARAM 编码：高 8 位动作(1=粘贴, 2=置顶, 3=删除), 低 8 位索引
pub const CLIP_ACT_PASTE: usize = 1;
pub const CLIP_ACT_PIN: usize = 2;
pub const CLIP_ACT_DELETE: usize = 3;
pub const CLIP_ACT_PIN_SCREEN: usize = 4;

#[derive(Clone)]
struct DisplayRow {
    title: String,
    tag: &'static str,
    color_swatch: Option<u32>,
    pinned: bool,
}

struct ClipPopupState {
    hwnd: HWND,
    host_hwnd: HWND,
    prev_fg: HWND,
    activate_mode: bool,
    canvas: Option<D2dCanvas>,
    dpi: f32,
    theme_mode: String,
    capacity: usize,
    rows: Vec<DisplayRow>,
    active_idx: usize,
    hover_idx: Option<usize>,
    cur_arrow: HCURSOR,
    cur_hand: HCURSOR,
}

impl ClipPopupState {
    fn palette(&self) -> Palette {
        resolve_palette(&self.theme_mode)
    }

    fn px_to_dip(&self, px: i32) -> f32 {
        px as f32 * 96.0 / self.dpi.max(96.0)
    }

    fn paint(&mut self) {
        let pal = self.palette();
        if self.canvas.is_none() {
            if let Ok(c) = D2dCanvas::new(self.hwnd, self.dpi) {
                self.canvas = Some(c);
            }
        }
        let Some(c) = &self.canvas else { return };

        let h = HEADER_H_DIP + (self.rows.len().max(1) as f32) * ROW_H_DIP + 10.0;
        let w = POPUP_W_DIP;

        unsafe {
            c.rt.BeginDraw();
            c.rt.Clear(Some(&pal.card_bg));
        }

        c.stroke_rounded_rect(rect(0.5, 0.5, w - 0.5, h - 0.5), 10.0, 1.0, pal.card_border);

        // 顶部提示行
        let header_title = if self.activate_mode {
            format!("最近 {} 条 · ↑↓ 选择 · Enter 粘贴 · 1-{} 直达", self.capacity, self.rows.len().max(1))
        } else {
            format!("最近 {} 条剪切板 · 按住 Ctrl 连按 V 换条", self.capacity)
        };
        c.draw_text(
            &header_title,
            &c.font_small,
            rect(12.0, 0.0, w - 12.0, HEADER_H_DIP),
            pal.text_muted,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
        c.draw_line(0.0, HEADER_H_DIP, w, HEADER_H_DIP, 1.0, pal.divider);

        if self.rows.is_empty() {
            c.draw_text(
                "暂无复制记录，按 Ctrl+C 复制任意内容即可自动收录",
                &c.font_small,
                rect(12.0, HEADER_H_DIP, w - 12.0, h - 8.0),
                pal.text_muted,
                ALIGN_CENTER,
                VALIGN_CENTER,
            );
        } else {
            for (idx, row) in self.rows.iter().enumerate() {
                let ry = HEADER_H_DIP + 4.0 + idx as f32 * ROW_H_DIP;
                let row_r = rect(6.0, ry, w - 6.0, ry + ROW_H_DIP - 4.0);
                let is_active = idx == self.active_idx;
                let is_hover = self.hover_idx == Some(idx);

                if is_active {
                    c.fill_rounded_rect(row_r, 8.0, pal.accent_soft_bg);
                    c.stroke_rounded_rect(row_r, 8.0, 1.0, pal.accent);
                } else if is_hover {
                    c.fill_rounded_rect(row_r, 8.0, pal.rail_item_hover_bg);
                }

                // 编号 1..5 徽章
                let badge = rect(row_r.left + 8.0, row_r.top + 9.0, row_r.left + 28.0, row_r.top + 29.0);
                c.fill_rounded_rect(
                    badge,
                    5.0,
                    if is_active { pal.accent } else { pal.control_bg },
                );
                c.draw_text(
                    &format!("{}", idx + 1),
                    &c.font_mono,
                    badge,
                    if is_active {
                        rgb(0xFFFFFF)
                    } else {
                        pal.text_secondary
                    },
                    ALIGN_CENTER,
                    VALIGN_CENTER,
                );

                // 色块或类型标签
                let mut text_left = badge.right + 8.0;
                if let Some(argb) = row.color_swatch {
                    let sw = rect(text_left, row_r.top + 12.0, text_left + 14.0, row_r.top + 26.0);
                    c.fill_rounded_rect(sw, 3.0, rgb(argb & 0x00FF_FFFF));
                    c.stroke_rounded_rect(sw, 3.0, 1.0, pal.control_border);
                    text_left += 20.0;
                }

                c.draw_text(
                    &row.title,
                    &c.font_body,
                    rect(text_left, row_r.top + 2.0, row_r.right - 104.0, row_r.bottom - 2.0),
                    pal.text_primary,
                    ALIGN_LEFT,
                    VALIGN_CENTER,
                );

                // 右侧置顶 + 删除按钮 + 类型小标签
                let tag_r = rect(row_r.right - 96.0, row_r.top + 10.0, row_r.right - 62.0, row_r.top + 28.0);
                c.fill_rounded_rect(tag_r, 4.0, pal.control_bg);
                c.draw_text(row.tag, &c.font_small, tag_r, pal.text_muted, ALIGN_CENTER, VALIGN_CENTER);

                let pin_r = rect(row_r.right - 56.0, row_r.top + 8.0, row_r.right - 32.0, row_r.top + 30.0);
                c.draw_text(
                    if row.pinned { "★" } else { "☆" },
                    &c.font_body,
                    pin_r,
                    if row.pinned { pal.amber } else { pal.text_muted },
                    ALIGN_CENTER,
                    VALIGN_CENTER,
                );

                let del_r = rect(row_r.right - 28.0, row_r.top + 8.0, row_r.right - 6.0, row_r.top + 30.0);
                c.draw_text(
                    "×",
                    &c.font_body,
                    del_r,
                    pal.text_muted,
                    ALIGN_CENTER,
                    VALIGN_CENTER,
                );
            }
        }

        if unsafe { c.rt.EndDraw(None, None) }.is_err() {
            self.canvas = None;
        }
    }
}

/// 打开或原地更新光标旁剪切板浮层（`activate=true` 支持 ↑↓/Enter/1-5/Esc 键盘操作，`false` 保持不抢焦点用于 Ctrl+V 连按）
pub fn show_or_update(
    host_hwnd: HWND,
    current: &mut Option<HWND>,
    entries: &[ClipEntry],
    capacity: usize,
    active_idx: usize,
    theme_mode: &str,
    activate: bool,
) {
    let rows: Vec<DisplayRow> = entries
        .iter()
        .take(8)
        .map(|e| DisplayRow {
            title: ClipboardRing5::display_title(e),
            tag: match e.payload {
                ClipPayload::Text { .. } => "文本",
                ClipPayload::Color { .. } => "色值",
                ClipPayload::Image { .. } => "图片",
                ClipPayload::Files(_) => "文件",
            },
            color_swatch: match e.payload {
                ClipPayload::Color { argb, .. } => Some(argb),
                _ => None,
            },
            pinned: e.pinned,
        })
        .collect();

    if let Some(hwnd) = *current {
        unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ClipPopupState;
            if !ptr.is_null() {
                let st = &mut *ptr;
                st.rows = rows;
                st.capacity = capacity;
                st.active_idx = active_idx.min(st.rows.len().saturating_sub(1));
                st.theme_mode = theme_mode.to_string();
                let _ = InvalidateRect(Some(hwnd), None, false);
                return;
            }
        }
    }

    unsafe {
        let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(popup_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: POPUP_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let cur_arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let cur_hand = LoadCursorW(None, IDC_HAND).unwrap_or(cur_arrow);
        let h_dip = HEADER_H_DIP + (rows.len().max(1) as f32) * ROW_H_DIP + 10.0;
        let prev_fg = GetForegroundWindow();
        let state = Box::new(ClipPopupState {
            hwnd: HWND::default(),
            host_hwnd,
            prev_fg,
            activate_mode: activate,
            canvas: None,
            dpi: 96.0,
            theme_mode: theme_mode.to_string(),
            capacity,
            active_idx: active_idx.min(rows.len().saturating_sub(1)),
            rows,
            hover_idx: None,
            cur_arrow,
            cur_hand,
        });
        let ptr = Box::into_raw(state);

        let ex_style = if activate {
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW
        } else {
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE
        };
        let Ok(hwnd) = CreateWindowExW(
            ex_style,
            POPUP_CLASS,
            w!("SnowAirLite 5条剪切板"),
            WS_POPUP,
            0,
            0,
            POPUP_W_DIP as i32,
            h_dip as i32,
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

        let w_px = (POPUP_W_DIP * dpi / 96.0).round() as i32;
        let h_px = (h_dip * dpi / 96.0).round() as i32;

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let sw = GetSystemMetrics(SM_CXSCREEN).max(800);
        let sh = GetSystemMetrics(SM_CYSCREEN).max(600);
        let x = (pt.x + 14).min(sw - w_px - 12).max(12);
        let y = (pt.y + 18).min(sh - h_px - 48).max(12);

        let swp_flags = if activate { Default::default() } else { SWP_NOACTIVATE };
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, swp_flags);
        apply_window_chrome(hwnd, resolve_palette(theme_mode).is_dark);
        if activate {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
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

unsafe extern "system" fn popup_wnd_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ClipPopupState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_MOUSEACTIVATE => {
                if state.activate_mode {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                } else {
                    LRESULT(MA_NOACTIVATE as isize)
                }
            }
            WM_ACTIVATE => {
                if state.activate_mode && (wparam.0 & 0xFFFF) == WA_INACTIVE as usize {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    if !state.prev_fg.is_invalid() {
                        let _ = SetForegroundWindow(state.prev_fg);
                    }
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                if !state.rows.is_empty() {
                    let len = state.rows.len();
                    if vk == VK_UP.0 {
                        state.active_idx = if state.active_idx == 0 {
                            len - 1
                        } else {
                            state.active_idx - 1
                        };
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    } else if vk == VK_DOWN.0 {
                        state.active_idx = (state.active_idx + 1) % len;
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    } else if vk == 0x50 {
                        // P：把选中的这一条贴到屏幕最上层
                        let idx = state.active_idx.min(len - 1);
                        let packed = (CLIP_ACT_PIN_SCREEN << 8) | (idx & 0xFF);
                        let _ = PostMessageW(
                            Some(state.host_hwnd),
                            WM_APP_CLIP_POPUP_ACTION,
                            WPARAM(packed),
                            LPARAM(0),
                        );
                    } else if vk == VK_RETURN.0 {
                        let idx = state.active_idx.min(len - 1);
                        if !state.prev_fg.is_invalid() {
                            let _ = SetForegroundWindow(state.prev_fg);
                        }
                        let packed = (CLIP_ACT_PASTE << 8) | (idx & 0xFF);
                        let _ = PostMessageW(
                            Some(state.host_hwnd),
                            WM_APP_CLIP_POPUP_ACTION,
                            WPARAM(packed),
                            LPARAM(0),
                        );
                    } else {
                        let num_idx = if (0x31..=0x35).contains(&vk) {
                            Some((vk - 0x31) as usize)
                        } else if (VK_NUMPAD1.0..=VK_NUMPAD5.0).contains(&vk) {
                            Some((vk - VK_NUMPAD1.0) as usize)
                        } else {
                            None
                        };
                        if let Some(idx) = num_idx.filter(|&i| i < len) {
                            if !state.prev_fg.is_invalid() {
                                let _ = SetForegroundWindow(state.prev_fg);
                            }
                            let packed = (CLIP_ACT_PASTE << 8) | (idx & 0xFF);
                            let _ = PostMessageW(
                                Some(state.host_hwnd),
                                WM_APP_CLIP_POPUP_ACTION,
                                WPARAM(packed),
                                LPARAM(0),
                            );
                        }
                    }
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                state.paint();
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_SETCURSOR => {
                SetCursor(Some(if state.hover_idx.is_some() {
                    state.cur_hand
                } else {
                    state.cur_arrow
                }));
                LRESULT(1)
            }
            WM_MOUSEMOVE => {
                let y = state.px_to_dip(((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                let next = if y >= HEADER_H_DIP + 4.0 {
                    let idx = ((y - HEADER_H_DIP - 4.0) / ROW_H_DIP) as usize;
                    if idx < state.rows.len() {
                        Some(idx)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if next != state.hover_idx {
                    state.hover_idx = next;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = state.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32);
                let y = state.px_to_dip(((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                if y >= HEADER_H_DIP + 4.0 {
                    let idx = ((y - HEADER_H_DIP - 4.0) / ROW_H_DIP) as usize;
                    if idx < state.rows.len() {
                        let act = if x >= POPUP_W_DIP - 34.0 {
                            CLIP_ACT_DELETE
                        } else if x >= POPUP_W_DIP - 64.0 {
                            CLIP_ACT_PIN
                        } else {
                            if state.activate_mode && !state.prev_fg.is_invalid() {
                                let _ = SetForegroundWindow(state.prev_fg);
                            }
                            CLIP_ACT_PASTE
                        };
                        let packed = (act << 8) | (idx & 0xFF);
                        let _ = PostMessageW(
                            Some(state.host_hwnd),
                            WM_APP_CLIP_POPUP_ACTION,
                            WPARAM(packed),
                            LPARAM(0),
                        );
                    }
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                let host = state.host_hwnd;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                let _ = PostMessageW(Some(host), WM_APP_CLIP_POPUP_CLOSED, WPARAM(0), LPARAM(0));
                let _ = RECT::default();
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
