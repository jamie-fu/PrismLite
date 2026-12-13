//! Alt+Space 仿 Everything 无边框秒搜框
//! - 原生 Win32 EDIT 输入框（100% 完美支持中文 IME 输入法）+ Direct2D 极速结果列表与分类条
//! - Enter 打开文件 / Ctrl+Enter 资源管理器定位 / Ctrl+C 复制路径进 5 条剪切板 / Esc 立即销毁

use crate::core::lifecycle::{WM_APP_SEARCH_CLOSED, WM_APP_SEARCH_COPY_PATH};
use crate::core::theme::{apply_window_chrome, resolve_palette, rgb};
use crate::gfx::d2d::{ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, D2dCanvas, VALIGN_CENTER};
use crate::modules::search::mmap_index::{FileCategory, MmapIndex, SearchHit};
use std::sync::{Arc, RwLock};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, HBRUSH, HFONT, HDC,
    InvalidateRect, PAINTSTRUCT, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_C, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    EN_CHANGE, ES_AUTOHSCROLL, GWLP_USERDATA, GWLP_WNDPROC, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, HWND_TOPMOST, IDC_ARROW, LoadCursorW, PostMessageW,
    RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SendMessageW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE,
    WM_COMMAND, WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_SETFONT, WNDCLASSEXW, WNDPROC, WS_CHILD,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

const SPOTLIGHT_CLASS: PCWSTR = w!("SnowAirLite_Spotlight_v1");
const EDIT_ID: usize = 5001;
const BOX_W_DIP: f32 = 680.0;
const BOX_H_DIP: f32 = 456.0;
const INPUT_H_DIP: f32 = 48.0;
const CAT_H_DIP: f32 = 34.0;
const ROW_H_DIP: f32 = 44.0;
const FOOTER_H_DIP: f32 = 28.0;

const CATS: [(FileCategory, &str); 6] = [
    (FileCategory::All, "全部"),
    (FileCategory::Code, "代码"),
    (FileCategory::Doc, "文档"),
    (FileCategory::Image, "图片"),
    (FileCategory::Video, "视频"),
    (FileCategory::Folder, "文件夹"),
];

struct SpotlightState {
    hwnd: HWND,
    host_hwnd: HWND,
    edit_hwnd: HWND,
    orig_edit_proc: WNDPROC,
    edit_font: HFONT,
    edit_bg_brush: HBRUSH,
    canvas: Option<D2dCanvas>,
    dpi: f32,
    theme_mode: String,
    index: Arc<RwLock<Option<MmapIndex>>>,
    query: String,
    category: FileCategory,
    hits: Vec<SearchHit>,
    selected_idx: usize,
    hover_idx: Option<usize>,
    status_line: String,
}

impl SpotlightState {
    fn px_to_dip(&self, px: i32) -> f32 {
        px as f32 * 96.0 / self.dpi.max(96.0)
    }

    fn run_query(&mut self) {
        self.hits.clear();
        if let Some(val_str) = eval_calc_query(&self.query) {
            self.hits.push(SearchHit {
                name: format!("= {val_str}"),
                path: format!("calc:{val_str}"),
                category: FileCategory::Other,
                is_dir: false,
            });
        }
        if let Ok(guard) = self.index.read() {
            if let Some(idx) = guard.as_ref() {
                let mut file_hits = idx.query(&self.query, self.category, 8);
                self.hits.append(&mut file_hits);
                self.hits.truncate(8);
                self.status_line = format!("{} · 命中 {} 项", idx.source_label, self.hits.len());
            } else {
                self.status_line = "正在后台建立极速索引，请稍候片刻...".to_string();
            }
        }
        self.selected_idx = 0;
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn open_selected(&self, reveal_folder: bool) {
        let Some(hit) = self.hits.get(self.selected_idx) else {
            return;
        };
        if let Some(calc_val) = hit.path.strip_prefix("calc:") {
            let boxed = Box::new(calc_val.to_string());
            let ptr = Box::into_raw(boxed);
            unsafe {
                let _ = PostMessageW(
                    Some(self.host_hwnd),
                    WM_APP_SEARCH_COPY_PATH,
                    WPARAM(ptr as usize),
                    LPARAM(0),
                );
                let _ = DestroyWindow(self.hwnd);
            }
            return;
        }
        if reveal_folder {
            let arg = format!("/select,\"{}\"", hit.path);
            let wide_arg: Vec<u16> = arg.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                let _ = ShellExecuteW(
                    None,
                    w!("open"),
                    w!("explorer.exe"),
                    PCWSTR(wide_arg.as_ptr()),
                    PCWSTR::null(),
                    SW_SHOW,
                );
            }
        } else {
            let wide_path: Vec<u16> = hit.path.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                let _ = ShellExecuteW(
                    None,
                    w!("open"),
                    PCWSTR(wide_path.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOW,
                );
            }
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn copy_selected_path(&self) {
        let Some(hit) = self.hits.get(self.selected_idx) else {
            return;
        };
        let boxed = Box::new(hit.path.clone());
        let ptr = Box::into_raw(boxed);
        unsafe {
            let _ = PostMessageW(
                Some(self.host_hwnd),
                WM_APP_SEARCH_COPY_PATH,
                WPARAM(ptr as usize),
                LPARAM(0),
            );
            let _ = DestroyWindow(self.hwnd);
        }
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

        // 外边框
        c.stroke_rounded_rect(rect(0.5, 0.5, BOX_W_DIP - 0.5, BOX_H_DIP - 0.5), 12.0, 1.0, pal.card_border);

        // 搜索图标 + Esc 标签
        c.stroke_rounded_rect(rect(16.0, 15.0, 28.0, 27.0), 6.0, 1.8, pal.accent);
        c.draw_line(26.5, 25.5, 31.5, 30.5, 1.8, pal.accent);
        let esc_r = rect(BOX_W_DIP - 50.0, 14.0, BOX_W_DIP - 14.0, 34.0);
        c.fill_rounded_rect(esc_r, 5.0, pal.control_bg);
        c.draw_text("Esc", &c.font_mono, esc_r, pal.text_muted, ALIGN_CENTER, VALIGN_CENTER);

        c.draw_line(0.0, INPUT_H_DIP, BOX_W_DIP, INPUT_H_DIP, 1.0, pal.divider);

        // 分类筛选条
        let cat_top = INPUT_H_DIP;
        c.fill_rect(rect(1.0, cat_top, BOX_W_DIP - 1.0, cat_top + CAT_H_DIP), pal.rail_bg);
        let mut cx = 14.0;
        for (cat, label) in CATS {
            let pill = rect(cx, cat_top + 5.0, cx + 52.0, cat_top + CAT_H_DIP - 5.0);
            let active = self.category == cat;
            if active {
                c.fill_rounded_rect(pill, 6.0, pal.accent);
            }
            c.draw_text(
                label,
                &c.font_small,
                pill,
                if active { rgb(0xFFFFFF) } else { pal.text_secondary },
                ALIGN_CENTER,
                VALIGN_CENTER,
            );
            cx += 58.0;
        }
        c.draw_text(
            "拼音首字母 / 模糊匹配 / =算式 / ext:rs",
            &c.font_mono,
            rect(BOX_W_DIP - 285.0, cat_top, BOX_W_DIP - 14.0, cat_top + CAT_H_DIP),
            pal.text_muted,
            ALIGN_RIGHT,
            VALIGN_CENTER,
        );
        c.draw_line(0.0, cat_top + CAT_H_DIP, BOX_W_DIP, cat_top + CAT_H_DIP, 1.0, pal.divider);

        // 结果列表
        let list_top = cat_top + CAT_H_DIP;
        let list_bottom = BOX_H_DIP - FOOTER_H_DIP;
        if self.hits.is_empty() {
            c.draw_text(
                "未找到匹配文件，试试输入 ext:rs、ext:md 或文件夹关键字",
                &c.font_body,
                rect(24.0, list_top, BOX_W_DIP - 24.0, list_bottom),
                pal.text_muted,
                ALIGN_CENTER,
                VALIGN_CENTER,
            );
        } else {
            for (idx, hit) in self.hits.iter().enumerate() {
                let ry = list_top + idx as f32 * ROW_H_DIP;
                if ry + ROW_H_DIP > list_bottom + 2.0 {
                    break;
                }
                let row_r = rect(8.0, ry + 2.0, BOX_W_DIP - 8.0, ry + ROW_H_DIP - 2.0);
                if idx == self.selected_idx {
                    c.fill_rounded_rect(row_r, 8.0, pal.accent_soft_bg);
                } else if self.hover_idx == Some(idx) {
                    c.fill_rounded_rect(row_r, 8.0, pal.rail_item_hover_bg);
                }

                let tag_col = match hit.category {
                    FileCategory::Code => pal.accent,
                    FileCategory::Doc => pal.amber,
                    FileCategory::Image => pal.sage,
                    FileCategory::Video => rgb(0xF43F5E),
                    FileCategory::Folder => rgb(0x0284C7),
                    _ => pal.text_muted,
                };
                let dot = rect(row_r.left + 10.0, row_r.top + 14.0, row_r.left + 18.0, row_r.top + 22.0);
                c.fill_rounded_rect(dot, 4.0, tag_col);

                c.draw_text(
                    &hit.name,
                    &c.font_body_medium,
                    rect(row_r.left + 28.0, row_r.top + 2.0, row_r.right - 90.0, row_r.top + 21.0),
                    pal.text_primary,
                    ALIGN_LEFT,
                    VALIGN_CENTER,
                );
                let is_calc = hit.path.starts_with("calc:");
                let is_app = !hit.is_dir
                    && (hit.name.to_ascii_lowercase().ends_with(".lnk")
                        || hit.name.to_ascii_lowercase().ends_with(".exe"));
                c.draw_text(
                    if is_calc {
                        "算式结果 (Enter复制)"
                    } else {
                        &hit.path
                    },
                    &c.font_mono,
                    rect(row_r.left + 28.0, row_r.top + 21.0, row_r.right - 90.0, row_r.bottom - 2.0),
                    pal.text_muted,
                    ALIGN_LEFT,
                    VALIGN_CENTER,
                );
                let kind_label = if is_calc {
                    "计算"
                } else if hit.is_dir {
                    "文件夹"
                } else if is_app {
                    "应用"
                } else {
                    "文件"
                };
                c.draw_text(
                    kind_label,
                    &c.font_small,
                    rect(row_r.right - 84.0, row_r.top, row_r.right - 12.0, row_r.bottom),
                    if is_app || is_calc { pal.accent } else { pal.text_secondary },
                    ALIGN_RIGHT,
                    VALIGN_CENTER,
                );
            }
        }

        // 底部快捷键提示条
        c.draw_line(0.0, list_bottom, BOX_W_DIP, list_bottom, 1.0, pal.divider);
        c.draw_text(
            &self.status_line,
            &c.font_mono,
            rect(14.0, list_bottom, BOX_W_DIP * 0.55, BOX_H_DIP),
            pal.text_muted,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
        c.draw_text(
            "Enter 打开 · Ctrl+Enter 定位 · Ctrl+C 存剪切板",
            &c.font_small,
            rect(BOX_W_DIP * 0.5, list_bottom, BOX_W_DIP - 14.0, BOX_H_DIP),
            pal.text_muted,
            ALIGN_RIGHT,
            VALIGN_CENTER,
        );

        if unsafe { c.rt.EndDraw(None, None) }.is_err() {
            self.canvas = None;
        }
    }
}

impl Drop for SpotlightState {
    fn drop(&mut self) {
        self.canvas = None;
        unsafe {
            if !self.edit_font.0.is_null() {
                let _ = DeleteObject(self.edit_font.into());
            }
            if !self.edit_bg_brush.0.is_null() {
                let _ = DeleteObject(self.edit_bg_brush.into());
            }
        }
    }
}

pub fn toggle_open(
    host_hwnd: HWND,
    current: &mut Option<HWND>,
    index: Arc<RwLock<Option<MmapIndex>>>,
    theme_mode: &str,
) {
    if let Some(hwnd) = current.take() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    }

    unsafe {
        let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(spotlight_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: SPOTLIGHT_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let pal = resolve_palette(theme_mode);
        let bg_colorref = if pal.is_dark {
            COLORREF(0x0022_1C19)
        } else {
            COLORREF(0x00FF_FFFF)
        };
        let edit_bg_brush = CreateSolidBrush(bg_colorref);

        let state = Box::new(SpotlightState {
            hwnd: HWND::default(),
            host_hwnd,
            edit_hwnd: HWND::default(),
            orig_edit_proc: None,
            edit_font: HFONT::default(),
            edit_bg_brush,
            canvas: None,
            dpi: 96.0,
            theme_mode: theme_mode.to_string(),
            index,
            query: String::new(),
            category: FileCategory::All,
            hits: Vec::new(),
            selected_idx: 0,
            hover_idx: None,
            status_line: String::new(),
        });
        let ptr = Box::into_raw(state);

        let sw = GetSystemMetrics(SM_CXSCREEN).max(800);
        let sh = GetSystemMetrics(SM_CYSCREEN).max(600);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            SPOTLIGHT_CLASS,
            w!("棱光 PrismLite · 秒搜"),
            WS_POPUP,
            (sw - BOX_W_DIP as i32) / 2,
            sh / 7,
            BOX_W_DIP as i32,
            BOX_H_DIP as i32,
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
        let scale = dpi / 96.0;
        let w_px = (BOX_W_DIP * scale).round() as i32;
        let h_px = (BOX_H_DIP * scale).round() as i32;
        let x = ((sw - w_px) / 2).max(20);
        let y = (sh / 7).max(40);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, Default::default());
        apply_window_chrome(hwnd, pal.is_dark);

        // 原生 EDIT 控件承接完整中文输入法与光标编辑
        if let Ok(edit) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            (44.0 * scale).round() as i32,
            (13.0 * scale).round() as i32,
            ((BOX_W_DIP - 108.0) * scale).round() as i32,
            (24.0 * scale).round() as i32,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(EDIT_ID as *mut std::ffi::c_void)),
            Some(hinst.into()),
            None,
        ) {
            let font = CreateFontW(
                -(15.0 * scale).round() as i32,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                windows::Win32::Graphics::Gdi::FONT_CHARSET(1),
                windows::Win32::Graphics::Gdi::FONT_OUTPUT_PRECISION(0),
                windows::Win32::Graphics::Gdi::FONT_CLIP_PRECISION(0),
                windows::Win32::Graphics::Gdi::FONT_QUALITY(5),
                0,
                w!("Microsoft YaHei UI"),
            );
            (*ptr).edit_font = font;
            let _ = SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            SetWindowLongPtrW(edit, GWLP_USERDATA, ptr as isize);
            let old = SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_subclass_proc as *const () as isize);
            (*ptr).orig_edit_proc = std::mem::transmute::<isize, WNDPROC>(old);
            (*ptr).edit_hwnd = edit;
        }

        (*ptr).run_query();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        if !(*ptr).edit_hwnd.0.is_null() {
            let _ = SetFocus(Some((*ptr).edit_hwnd));
        }
        *current = Some(hwnd);
    }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SpotlightState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;
        if msg == WM_KEYDOWN {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                let _ = DestroyWindow(state.hwnd);
                return LRESULT(0);
            } else if vk == VK_DOWN.0 {
                if !state.hits.is_empty() {
                    state.selected_idx = (state.selected_idx + 1) % state.hits.len();
                    let _ = InvalidateRect(Some(state.hwnd), None, false);
                }
                return LRESULT(0);
            } else if vk == VK_UP.0 {
                if !state.hits.is_empty() {
                    state.selected_idx = (state.selected_idx + state.hits.len() - 1) % state.hits.len();
                    let _ = InvalidateRect(Some(state.hwnd), None, false);
                }
                return LRESULT(0);
            } else if vk == VK_TAB.0
                || ((vk == VK_LEFT.0 || vk == VK_RIGHT.0)
                    && (state.query.is_empty()
                        || (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0))
            {
                let dir: isize = if vk == VK_LEFT.0
                    || (vk == VK_TAB.0 && (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0)
                {
                    -1
                } else {
                    1
                };
                let cur = CATS.iter().position(|&(c, _)| c == state.category).unwrap_or(0) as isize;
                let next = (cur + dir).rem_euclid(CATS.len() as isize) as usize;
                state.category = CATS[next].0;
                state.run_query();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
                return LRESULT(0);
            } else if vk == VK_RETURN.0 {
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                state.open_selected(ctrl);
                return LRESULT(0);
            } else if vk == VK_C.0 {
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                if ctrl && !state.hits.is_empty() {
                    // 检查输入框是否无选中文本
                    let sel = SendMessageW(hwnd, 0x00B0 /* EM_GETSEL */, None, None).0 as u32;
                    let start = sel & 0xFFFF;
                    let end = (sel >> 16) & 0xFFFF;
                    if start == end {
                        state.copy_selected_path();
                        return LRESULT(0);
                    }
                }
            }
        }
        CallWindowProcW(state.orig_edit_proc, hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn spotlight_wnd_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SpotlightState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_ACTIVATE => {
                // 失焦立即关闭销毁，保持零后台残留
                if (wparam.0 & 0xFFFF) == 0 {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wparam.0 as *mut std::ffi::c_void);
                let pal = resolve_palette(&state.theme_mode);
                if pal.is_dark {
                    SetTextColor(hdc, COLORREF(0x00F5_F3F2));
                    SetBkColor(hdc, COLORREF(0x0022_1C19));
                } else {
                    SetTextColor(hdc, COLORREF(0x0019_1615));
                    SetBkColor(hdc, COLORREF(0x00FF_FFFF));
                }
                LRESULT(state.edit_bg_brush.0 as isize)
            }
            WM_COMMAND => {
                let id = wparam.0 & 0xFFFF;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if id == EDIT_ID && code == EN_CHANGE {
                    let len = GetWindowTextLengthW(state.edit_hwnd);
                    if len > 0 {
                        let mut buf = vec![0u16; len as usize + 1];
                        let n = GetWindowTextW(state.edit_hwnd, &mut buf);
                        state.query = String::from_utf16_lossy(&buf[..n as usize]);
                    } else {
                        state.query.clear();
                    }
                    state.run_query();
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let y = state.px_to_dip(((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                let list_top = INPUT_H_DIP + CAT_H_DIP;
                let next = if y >= list_top && y < BOX_H_DIP - FOOTER_H_DIP {
                    let idx = ((y - list_top) / ROW_H_DIP) as usize;
                    if idx < state.hits.len() { Some(idx) } else { None }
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
                if y >= INPUT_H_DIP && y < INPUT_H_DIP + CAT_H_DIP {
                    let idx = ((x - 14.0) / 58.0) as isize;
                    if idx >= 0 && (idx as usize) < CATS.len() {
                        state.category = CATS[idx as usize].0;
                        state.run_query();
                    }
                } else if y >= INPUT_H_DIP + CAT_H_DIP && y < BOX_H_DIP - FOOTER_H_DIP {
                    let idx = ((y - INPUT_H_DIP - CAT_H_DIP) / ROW_H_DIP) as usize;
                    if idx < state.hits.len() {
                        state.selected_idx = idx;
                        state.open_selected(false);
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
                let _ = PostMessageW(Some(host), WM_APP_SEARCH_CLOSED, WPARAM(0), LPARAM(0));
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

/// 轻量四则算式求值（支持 =12*34+5 或直接输入含运算符的数学表达式）
fn eval_calc_query(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let expr = if let Some(rest) = trimmed.strip_prefix('=') {
        rest.trim()
    } else if trimmed.chars().any(|c| matches!(c, '+' | '-' | '*' | '/'))
        && trimmed
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '*' | '/' | '(' | ')' | '.' | ' '))
    {
        trimmed
    } else {
        return None;
    };
    if expr.is_empty() {
        return None;
    }
    let bytes: Vec<u8> = expr.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut pos = 0usize;
    let val = parse_expr(&bytes, &mut pos)?;
    if pos != bytes.len() || !val.is_finite() {
        return None;
    }
    if (val - val.round()).abs() < 1e-9 && val.abs() < 1e15 {
        Some(format!("{}", val.round() as i64))
    } else {
        let s = format!("{val:.6}");
        Some(s.trim_end_matches('0').trim_end_matches('.').to_string())
    }
}

fn parse_expr(b: &[u8], p: &mut usize) -> Option<f64> {
    let mut v = parse_term(b, p)?;
    while *p < b.len() {
        match b[*p] {
            b'+' => {
                *p += 1;
                v += parse_term(b, p)?;
            }
            b'-' => {
                *p += 1;
                v -= parse_term(b, p)?;
            }
            _ => break,
        }
    }
    Some(v)
}

fn parse_term(b: &[u8], p: &mut usize) -> Option<f64> {
    let mut v = parse_factor(b, p)?;
    while *p < b.len() {
        match b[*p] {
            b'*' => {
                *p += 1;
                v *= parse_factor(b, p)?;
            }
            b'/' => {
                *p += 1;
                let d = parse_factor(b, p)?;
                if d.abs() < 1e-12 {
                    return None;
                }
                v /= d;
            }
            _ => break,
        }
    }
    Some(v)
}

fn parse_factor(b: &[u8], p: &mut usize) -> Option<f64> {
    if *p >= b.len() {
        return None;
    }
    if b[*p] == b'-' {
        *p += 1;
        return Some(-parse_factor(b, p)?);
    }
    if b[*p] == b'(' {
        *p += 1;
        let v = parse_expr(b, p)?;
        if *p >= b.len() || b[*p] != b')' {
            return None;
        }
        *p += 1;
        return Some(v);
    }
    let start = *p;
    while *p < b.len() && (b[*p].is_ascii_digit() || b[*p] == b'.') {
        *p += 1;
    }
    if *p == start {
        return None;
    }
    std::str::from_utf8(&b[start..*p]).ok()?.parse::<f64>().ok()
}
