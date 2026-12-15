//! 按需创建的「雪棱轻玻 (Frosted Prism)」两组七项控制面板（纯 Win32 + Software Direct2D）
//! - 100% 还原 SnowAirLite v4 设计蓝图与交互原型：
//!   * 顶部动态棱镜氛围光晕（冰川钴蓝 #1D6FF2 ↔ 防蓝光/日落护眼暖琥珀 #F59E0B）
//!   * 左侧 220 DIP 轻磨砂导航轨：原创折纸棱镜 Logo + 实用「截图/录屏/秒搜」一键三联 + 两组七项导航
//!   * 右侧轻磨砂画布 + 分组纯白/深墨轻卡 + 7 大真实可用功能面板：
//!     常用工具：快捷翻译（真实气泡对话+WinHTTP异步译）、快捷搜索（真实MmapIndex检索）、历史记录（真实剪切板管理）、屏幕护眼（防蓝光滑块+日落式无打扰护眼）
//!     偏好设置：功能设置（大白话日常开关）、快捷键（点击按键框直接录制+冲突检测）、外观主题（4套双栏预览卡+截图工具栏显隐/尺寸/对齐自定义）
//! - 严格遵循「按需创建、关闭即销毁」：关闭即 DestroyWindow + Drop(D2dCanvas + GDI Brush) 并通知主窗延迟回收工作集

use crate::config::{AppConfig, HotkeyConfig};
use crate::core::hotkey::{HotkeyAction, format_vk_combo};
use crate::core::lifecycle::{
    WM_APP_CONFIG_CHANGED, WM_APP_HISTORY_MUTATED, WM_APP_PANEL_TRANSLATE_DONE,
    WM_APP_PREVIEW_EYECARE, WM_APP_SETTINGS_CLOSED, WM_APP_SUSPEND_HOTKEYS, WM_APP_TRIGGER_ACTION,
    WM_APP_UPDATE_CHECK_DONE, current_working_set_mb, load_app_icon,
};
use crate::core::theme::{Palette, apply_window_chrome, resolve_palette, rgb, rgba};
use crate::core::updater::{self, ReleaseInfo};
use crate::gfx::d2d::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, D2dCanvas, VALIGN_CENTER, VALIGN_TOP,
};
use crate::gfx::wic;
use crate::modules::capture::pin;
use crate::modules::clipboard::listener::{write_entry_to_clipboard, write_unicode_text};
use crate::modules::clipboard::ring5::{ClipPayload, ClipboardRing5};
use crate::modules::ocr_translate::{overlay, translator};
use crate::modules::search::mmap_index::{FileCategory, MmapIndex, SearchHit};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, RwLock};
use std::thread;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, ID2D1Bitmap,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, HBRUSH, HDC, HFONT,
    InvalidateRect, PAINTSTRUCT, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_DOWN, VK_ESCAPE,
    VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CallWindowProcW, CreateWindowExW, DefWindowProcW,
    DestroyIcon, GWLP_USERDATA, GWLP_WNDPROC, GetClientRect, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, HCURSOR, HICON, IDC_ARROW, IDC_HAND, LoadCursorW,
    MoveWindow, PostMessageW, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_RESTORE,
    SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetCursor, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SETFONT,
    WM_SIZE, WM_SYSKEYDOWN, WNDCLASSEXW, WNDPROC, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN,
    WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

const SETTINGS_CLASS_NAME: PCWSTR = w!("SnowAirLite_SettingsWnd_v4");
const NAV_WIDTH: f32 = 220.0;
const HEADER_H: f32 = 52.0;
const DEFAULT_W_DIP: f32 = 920.0;
const DEFAULT_H_DIP: f32 = 620.0;

const EDIT_ID_TRANSLATE: usize = 301;
const EDIT_ID_SEARCH: usize = 302;
const EN_CHANGE: u16 = 0x0300;
const EM_SETCUEBANNER: u32 = 0x1501;
const ES_AUTOHSCROLL: u32 = 0x0080;
const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_WANTRETURN: u32 = 0x1000;

/// 控制面板与主消息循环共享的轻量运行态句柄（均在单线程或只读 RwLock 下安全访问）
#[derive(Clone)]
pub struct SettingsShared {
    pub config: Rc<RefCell<AppConfig>>,
    pub clip_ring: Rc<RefCell<ClipboardRing5>>,
    pub search_index: Arc<RwLock<Option<MmapIndex>>>,
    pub eye_remaining_sec: Rc<Cell<u32>>,
    pub eye_paused: Rc<Cell<bool>>,
    pub sunset_offset_k: Rc<Cell<u32>>,
    pub sunset_demo_active: Rc<Cell<bool>>,
    /// (显示名称, 完整文件路径)
    pub recent_recordings: Rc<RefCell<Vec<(String, String)>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Translate,
    Search,
    History,
    EyeCare,
    Features,
    Hotkeys,
    Appearance,
}

impl NavTab {
    const TOOLS_GROUP: [Self; 4] = [
        Self::Translate,
        Self::Search,
        Self::History,
        Self::EyeCare,
    ];
    const PREFS_GROUP: [Self; 3] = [Self::Features, Self::Hotkeys, Self::Appearance];

    fn label(self) -> &'static str {
        match self {
            Self::Translate => "快捷翻译",
            Self::Search => "快捷搜索",
            Self::History => "历史记录",
            Self::EyeCare => "屏幕护眼",
            Self::Features => "功能设置",
            Self::Hotkeys => "快捷键",
            Self::Appearance => "外观主题",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryFilter {
    All,
    Clipboard,
    Screenshot,
    Record,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HotkeySlot {
    Screenshot,
    Record,
    Search,
    Translate,
    InputTranslate,
    Clipboard,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitAction {
    SelectTab(NavTab),
    TriggerAction(HotkeyAction),
    // 快捷翻译页
    CycleSourceLang,
    SwapLangs,
    CycleTargetLang,
    ToggleInputTranslateEnabled,
    CycleTranslateEngine,
    SendTranslate,
    CopyTranslateTurn(usize),
    // 快捷搜索页
    SetSearchCategory(FileCategory),
    CycleSearchIndexMode,
    ClearSearchQuery,
    FillSearchHint(u8),
    OpenSearchHit(usize),
    CopySearchHitPath(usize),
    OpenSearchHitFolder(usize),
    // 历史记录页
    SetHistoryFilter(HistoryFilter),
    CycleClipboardCapacity,
    PreviewHistoryClip(usize),
    CopyHistoryClip(usize),
    TogglePinHistoryClip(usize),
    DeleteHistoryClip(usize),
    OpenRecordingFile(usize),
    OpenRecordingFolder(usize),
    OpenSaveDir,
    ClearAllHistory,
    // 屏幕护眼页
    ToggleSunsetDemo,
    PreviewEyeCareCard,
    PreviewEyeCareMask,
    ToggleBlueLight,
    SetBlueLightPreset(u32),
    ToggleNightSchedule,
    CycleSunsetLeadMin,
    ToggleSunsetCue,
    ToggleEyeCareEnabled,
    CycleWorkInterval,
    CycleRestDuration,
    CycleIdleReset,
    CycleCornerPos,
    ToggleFullscreenDnd,
    // 功能设置页
    SetClipboardCapacityPreset(u32),
    AdjustClipboardCapacity(i32),
    SetRecordFormatMp4,
    SetRecordFormatGif,
    ToggleDoubleClickCopy,
    ToggleRecordSystemAudio,
    ToggleRecordRipple,
    ToggleCtrlVCycle,
    ToggleTripleSpaceTranslate,
    ToggleLaunchAtStartup,
    TogglePortableMode,
    CheckForUpdate,
    OpenUpdateDownload,
    // 快捷键页
    ResetAllHotkeys,
    StartRecordHotkey(HotkeySlot),
    ResetSingleHotkey(HotkeySlot),
    // 外观主题页
    ResetAppearance,
    SetThemeLight,
    SetThemeDark,
    SetThemeSystem,
    SetThemeWarmEye,
    ToggleToolbarTool(usize),
    SetToolbarSize(u8),
    SetToolbarAlign(u8),
    SetToolbarStyle(u8),
}

#[derive(Clone, Copy)]
struct HitZone {
    rect: D2D_RECT_F,
    action: HitAction,
}

struct TranslateTurn {
    source: String,
    translated: String,
}

struct PanelTranslateResult {
    source: String,
    translated: String,
}

const TOOLBAR_CUSTOM_ITEMS: [(&str, &str); 13] = [
    ("rect", "矩形框"),
    ("ellipse", "椭圆"),
    ("arrow", "箭头"),
    ("pen", "画笔"),
    ("mosaic", "马赛克"),
    ("text", "文字"),
    ("number", "序号"),
    ("eraser", "橡皮擦"),
    ("undo", "撤销"),
    ("pin", "贴图"),
    ("scroll", "长截图"),
    ("ocr", "OCR译文"),
    ("save", "保存PNG"),
];

struct SettingsState {
    hwnd: HWND,
    host_hwnd: HWND,
    shared: SettingsShared,
    canvas: Option<D2dCanvas>,
    dpi: f32,
    active_tab: NavTab,
    hover_action: Option<HitAction>,
    hit_zones: Vec<HitZone>,
    slider_rect: Option<D2D_RECT_F>,
    dragging_slider: bool,
    mem_mb: f64,
    status_hint: Option<String>,
    window_icon: Option<HICON>,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    // 快捷翻译页状态
    source_lang: String, // "auto" | "zh" | "en"
    turns: Vec<TranslateTurn>,
    translating: bool,
    translate_edit: HWND,
    translate_orig_proc: WNDPROC,
    translate_draft_len: usize,
    // 快捷搜索页状态
    search_edit: HWND,
    search_orig_proc: WNDPROC,
    search_category: FileCategory,
    search_query: String,
    search_hits: Vec<SearchHit>,
    // 历史记录页状态
    history_filter: HistoryFilter,
    thumb_cache: HashMap<String, Option<ID2D1Bitmap>>,
    // 快捷键实时录制状态
    recording_hotkey: Option<HotkeySlot>,
    // 版本更新检查状态
    update_checking: bool,
    update_result: Option<Result<ReleaseInfo, String>>,
    // 原生子输入框字体与背景画刷
    edit_font: HFONT,
    edit_bg_brush: HBRUSH,
    edit_bg_is_dark: bool,
}

impl SettingsState {
    fn palette(&self) -> Palette {
        resolve_palette(&self.shared.config.borrow().theme)
    }

    fn scale(&self) -> f32 {
        self.dpi.max(96.0) / 96.0
    }

    fn px_to_dip(&self, px: i32) -> f32 {
        px as f32 / self.scale()
    }

    fn dip_to_px(&self, dip: f32) -> i32 {
        (dip * self.scale()).round() as i32
    }

    fn client_size_dip(&self) -> (f32, f32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        (
            self.px_to_dip((rc.right - rc.left).max(1)),
            self.px_to_dip((rc.bottom - rc.top).max(1)),
        )
    }

    fn ensure_canvas(&mut self) -> Option<&D2dCanvas> {
        if self.canvas.is_none() {
            if let Ok(c) = D2dCanvas::new(self.hwnd, self.dpi) {
                self.canvas = Some(c);
            }
        }
        self.canvas.as_ref()
    }

    fn ensure_edit_brush(&mut self, is_dark: bool) -> HBRUSH {
        if self.edit_bg_brush.0.is_null() || self.edit_bg_is_dark != is_dark {
            if !self.edit_bg_brush.0.is_null() {
                unsafe {
                    let _ = DeleteObject(self.edit_bg_brush.into());
                }
            }
            // 与分组白卡/深墨卡背景色 100% 一致 (#FFFFFF / #232730)
            let cr = if is_dark { 0x0030_2723 } else { 0x00FF_FFFF };
            self.edit_bg_brush = unsafe { CreateSolidBrush(COLORREF(cr)) };
            self.edit_bg_is_dark = is_dark;
        }
        self.edit_bg_brush
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn ensure_history_thumbs(&mut self, entries: &[crate::modules::clipboard::ring5::ClipEntry]) {
        if self.ensure_canvas().is_none() {
            return;
        }
        let cache_dir = self.shared.clip_ring.borrow().cache_dir().to_path_buf();
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        const TW: u32 = 38;
        const TH: u32 = 28;
        for e in entries {
            let ClipPayload::Image { cache_file, .. } = &e.payload else {
                continue;
            };
            if self.thumb_cache.contains_key(cache_file) {
                continue;
            }
            let bmp = wic::load_png_to_bgra(&cache_dir.join(cache_file)).ok().and_then(|(w, h, bgra)| {
                if w == 0 || h == 0 || bgra.len() < (w * h * 4) as usize {
                    return None;
                }
                let mut thumb = vec![0u8; (TW * TH * 4) as usize];
                for ty in 0..TH {
                    let sy = ((ty as u64 * h as u64) / TH as u64) as usize;
                    for tx in 0..TW {
                        let sx = ((tx as u64 * w as u64) / TW as u64) as usize;
                        let s_off = (sy * w as usize + sx) * 4;
                        let d_off = (ty as usize * TW as usize + tx as usize) * 4;
                        thumb[d_off..d_off + 4].copy_from_slice(&bgra[s_off..s_off + 4]);
                    }
                }
                let c = self.canvas.as_ref()?;
                unsafe {
                    c.rt.CreateBitmap(
                        D2D_SIZE_U { width: TW, height: TH },
                        Some(thumb.as_ptr() as *const std::ffi::c_void),
                        TW * 4,
                        &props,
                    )
                    .ok()
                }
            });
            self.thumb_cache.insert(cache_file.clone(), bmp);
        }
    }

    /// 统一处理所有页面横向 Tab / 分段控件（←/→ 或搜索框内 Tab）与左侧导航（↑/↓）的键盘切换
    fn handle_nav_keys(&mut self, vk: u16, from_edit: bool) -> bool {
        let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
        let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };

        // 输入框内仅响应 Tab / Ctrl+←→ /（搜索框为空时的 ←→）
        let is_lr = vk == VK_LEFT.0 || vk == VK_RIGHT.0;
        let is_tab = vk == VK_TAB.0;
        let is_ud = vk == VK_UP.0 || vk == VK_DOWN.0;

        if from_edit {
            let allow_lr = (self.active_tab == NavTab::Search
                && (is_tab || (is_lr && (ctrl || self.search_query.is_empty()))))
                || (self.active_tab == NavTab::Translate && is_lr && ctrl);
            let allow_ud = is_ud
                && (self.active_tab == NavTab::Search
                    || (self.active_tab == NavTab::Translate
                        && (ctrl || self.translate_draft_len == 0)));
            if !allow_lr && !allow_ud {
                return false;
            }
        }

        if is_lr || (from_edit && is_tab) {
            let dir: isize = if vk == VK_LEFT.0 || (is_tab && shift) { -1 } else { 1 };
            match self.active_tab {
                NavTab::History => {
                    self.history_filter = cycle_slice(
                        self.history_filter,
                        &[
                            HistoryFilter::All,
                            HistoryFilter::Clipboard,
                            HistoryFilter::Screenshot,
                            HistoryFilter::Record,
                        ],
                        dir,
                    );
                    self.invalidate();
                    return true;
                }
                NavTab::Search => {
                    self.search_category = cycle_slice(
                        self.search_category,
                        &[
                            FileCategory::All,
                            FileCategory::Doc,
                            FileCategory::Image,
                            FileCategory::Code,
                            FileCategory::Video,
                            FileCategory::Folder,
                        ],
                        dir,
                    );
                    self.run_live_search();
                    self.invalidate();
                    return true;
                }
                NavTab::Translate if ctrl => {
                    self.handle_click(HitAction::CycleTargetLang);
                    return true;
                }
                NavTab::EyeCare => {
                    let cur = self.shared.config.borrow().eye_care.color_temp_k;
                    let next = cycle_slice(cur, &[5000, 3800, 2800], dir);
                    self.handle_click(HitAction::SetBlueLightPreset(next));
                    return true;
                }
                NavTab::Features => {
                    let is_gif = self
                        .shared
                        .config
                        .borrow()
                        .features
                        .record_format
                        .eq_ignore_ascii_case("gif");
                    self.handle_click(if is_gif {
                        HitAction::SetRecordFormatMp4
                    } else {
                        HitAction::SetRecordFormatGif
                    });
                    return true;
                }
                NavTab::Appearance => {
                    let cfg = self.shared.config.borrow();
                    let cur = if cfg.eye_care.blue_light_enabled && cfg.theme == "light" {
                        3usize
                    } else {
                        match cfg.theme.as_str() {
                            "light" => 0,
                            "dark" => 1,
                            _ => 2,
                        }
                    };
                    drop(cfg);
                    let next = cycle_slice(cur, &[0, 1, 2, 3], dir);
                    let act = match next {
                        0 => HitAction::SetThemeLight,
                        1 => HitAction::SetThemeDark,
                        2 => HitAction::SetThemeSystem,
                        _ => HitAction::SetThemeWarmEye,
                    };
                    self.handle_click(act);
                    return true;
                }
                _ => {}
            }
        } else if is_ud {
            let dir: isize = if vk == VK_DOWN.0 { 1 } else { -1 };
            let next = cycle_slice(
                self.active_tab,
                &[
                    NavTab::Translate,
                    NavTab::Search,
                    NavTab::History,
                    NavTab::EyeCare,
                    NavTab::Features,
                    NavTab::Hotkeys,
                    NavTab::Appearance,
                ],
                dir,
            );
            self.handle_click(HitAction::SelectTab(next));
            return true;
        }
        false
    }

    fn layout_child_edits(&self) {
        let (w, h) = self.client_size_dip();
        let cx = NAV_WIDTH + 24.0;
        let cw = (w - NAV_WIDTH - 48.0).max(240.0);

        unsafe {
            if self.active_tab == NavTab::Translate {
                let composer_top = translate_composer_top(h);
                let ex = self.dip_to_px(cx + 14.0);
                let ey = self.dip_to_px(composer_top + 10.0);
                let ew = self.dip_to_px((cw - 28.0).max(80.0));
                let eh = self.dip_to_px(56.0);
                let _ = MoveWindow(self.translate_edit, ex, ey, ew, eh, true);
                let _ = ShowWindow(self.translate_edit, SW_SHOW);
            } else {
                let _ = ShowWindow(self.translate_edit, SW_HIDE);
            }

            if self.active_tab == NavTab::Search {
                let sy = HEADER_H + 62.0;
                let ex = self.dip_to_px(cx + 36.0);
                let ey = self.dip_to_px(sy + 9.0);
                let ew = self.dip_to_px((cw - 160.0).max(100.0));
                let eh = self.dip_to_px(22.0);
                let _ = MoveWindow(self.search_edit, ex, ey, ew, eh, true);
                let _ = ShowWindow(self.search_edit, SW_SHOW);
            } else {
                let _ = ShowWindow(self.search_edit, SW_HIDE);
            }
        }
    }

    fn run_live_search(&mut self) {
        let q = read_edit_text(self.search_edit);
        self.search_query = q.clone();
        if let Ok(guard) = self.shared.search_index.read() {
            if let Some(idx) = guard.as_ref() {
                self.search_hits = idx.query(&q, self.search_category, 9);
                return;
            }
        }
        self.search_hits.clear();
    }

    fn trigger_panel_translate(&mut self) {
        if self.translating {
            return;
        }
        let text = read_edit_text(self.translate_edit).trim().to_string();
        if text.is_empty() {
            return;
        }
        set_edit_text(self.translate_edit, "");
        self.translate_draft_len = 0;
        self.translating = true;
        self.status_hint = Some("正在调用免 Key 翻译接口...".to_string());
        self.invalidate();

        let cfg = self.shared.config.borrow().clone();
        let src_lang = self.source_lang.clone();
        let tgt_lang = cfg.input_translate.target_lang.clone();
        let engine = cfg.translate_engine.clone();
        let self_hwnd_raw = self.hwnd.0 as isize;

        thread::spawn(move || {
            let translated = match translator::translate_to_lang(&text, &engine, &src_lang, &tgt_lang) {
                Ok(out) => out,
                Err(e) => format!("翻译失败：{e}"),
            };
            let res = Box::new(PanelTranslateResult {
                source: text,
                translated,
            });
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self_hwnd_raw as *mut std::ffi::c_void)),
                    WM_APP_PANEL_TRANSLATE_DONE,
                    WPARAM(Box::into_raw(res) as usize),
                    LPARAM(0),
                );
            }
        });
    }

    fn start_update_check(&mut self) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        self.status_hint = Some("正在从 GitHub Releases 检查最新版本...".to_string());
        self.invalidate();

        let self_hwnd_raw = self.hwnd.0 as isize;
        thread::spawn(move || {
            let res = Box::new(updater::check_latest_release());
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self_hwnd_raw as *mut std::ffi::c_void)),
                    WM_APP_UPDATE_CHECK_DONE,
                    WPARAM(Box::into_raw(res) as usize),
                    LPARAM(0),
                );
            }
        });
    }

    fn save_and_notify(&mut self, hint: impl Into<String>) {
        let result = self.shared.config.borrow().save();
        match result {
            Ok(_) => self.status_hint = Some(hint.into()),
            Err(e) => self.status_hint = Some(format!("保存失败：{e}")),
        }
        let dark = self.palette().is_dark;
        apply_window_chrome(self.hwnd, dark);
        unsafe {
            let _ = PostMessageW(
                Some(self.host_hwnd),
                WM_APP_CONFIG_CHANGED,
                WPARAM(0),
                LPARAM(0),
            );
        }
        self.invalidate();
    }

    fn apply_slider_at(&mut self, x_dip: f32) {
        let Some(sr) = self.slider_rect else {
            return;
        };
        let ratio = ((x_dip - sr.left) / (sr.right - sr.left).max(1.0)).clamp(0.0, 1.0);
        let raw_k = 2700.0 + ratio * (6500.0 - 2700.0);
        let stepped = ((raw_k / 100.0).round() as u32 * 100).clamp(2700, 6500);
        {
            let mut cfg = self.shared.config.borrow_mut();
            if cfg.eye_care.color_temp_k == stepped && cfg.eye_care.blue_light_enabled {
                return;
            }
            cfg.eye_care.blue_light_enabled = true;
            cfg.eye_care.color_temp_k = stepped;
        }
        self.status_hint = Some(format!("防蓝光色温已实时应用：{stepped}K（硬件 Gamma LUT）"));
        unsafe {
            let _ = PostMessageW(
                Some(self.host_hwnd),
                WM_APP_CONFIG_CHANGED,
                WPARAM(0),
                LPARAM(0),
            );
        }
        self.invalidate();
    }

    fn suspend_global_hotkeys(&self, suspend: bool) {
        unsafe {
            let _ = PostMessageW(
                Some(self.host_hwnd),
                WM_APP_SUSPEND_HOTKEYS,
                WPARAM(if suspend { 1 } else { 0 }),
                LPARAM(0),
            );
        }
    }

    fn apply_recorded_hotkey(&mut self, vk: u32) -> bool {
        let Some(slot) = self.recording_hotkey else {
            return false;
        };
        if vk == VK_ESCAPE.0 as u32 {
            self.recording_hotkey = None;
            self.suspend_global_hotkeys(false);
            self.status_hint = Some("已取消快捷键录制".to_string());
            self.invalidate();
            return true;
        }
        let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
        let alt = unsafe { (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 };
        let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };

        let Some(formatted) = format_vk_combo(vk, ctrl, alt, shift) else {
            return true;
        };

        // 检测与其他槽位是否冲突
        let conflict = {
            let hk = &self.shared.config.borrow().hotkeys;
            let pairs = [
                (HotkeySlot::Screenshot, hk.screenshot.as_str()),
                (HotkeySlot::Record, hk.record.as_str()),
                (HotkeySlot::Search, hk.search.as_str()),
                (HotkeySlot::Translate, hk.translate.as_str()),
                (HotkeySlot::InputTranslate, hk.input_translate.as_str()),
                (HotkeySlot::Clipboard, hk.clipboard.as_str()),
            ];
            pairs
                .iter()
                .any(|(s, v)| *s != slot && v.eq_ignore_ascii_case(&formatted))
        };
        if conflict {
            self.status_hint = Some(format!("快捷键 {formatted} 已被其他功能占用，请换一个组合键"));
            self.invalidate();
            return true;
        }

        {
            let mut cfg = self.shared.config.borrow_mut();
            match slot {
                HotkeySlot::Screenshot => cfg.hotkeys.screenshot = formatted.clone(),
                HotkeySlot::Record => cfg.hotkeys.record = formatted.clone(),
                HotkeySlot::Search => cfg.hotkeys.search = formatted.clone(),
                HotkeySlot::Translate => cfg.hotkeys.translate = formatted.clone(),
                HotkeySlot::InputTranslate => cfg.hotkeys.input_translate = formatted.clone(),
                HotkeySlot::Clipboard => cfg.hotkeys.clipboard = formatted.clone(),
            }
        }
        self.recording_hotkey = None;
        self.save_and_notify(format!("快捷键已更新为 {formatted} 并立即生效"));
        true
    }

    fn handle_click(&mut self, action: HitAction) {
        if !matches!(action, HitAction::StartRecordHotkey(_)) && self.recording_hotkey.is_some() {
            self.recording_hotkey = None;
            self.suspend_global_hotkeys(false);
        }
        match action {
            HitAction::SelectTab(tab) => {
                self.active_tab = tab;
                self.mem_mb = current_working_set_mb();
                self.layout_child_edits();
                if tab == NavTab::Search {
                    self.run_live_search();
                    unsafe {
                        let _ = SetFocus(Some(self.search_edit));
                    }
                } else if tab == NavTab::Translate {
                    unsafe {
                        let _ = SetFocus(Some(self.translate_edit));
                    }
                } else {
                    unsafe {
                        let _ = SetFocus(Some(self.hwnd));
                    }
                }
                self.invalidate();
            }
            HitAction::TriggerAction(act) => {
                let code = match act {
                    HotkeyAction::Screenshot => 1usize,
                    HotkeyAction::Record => 2,
                    HotkeyAction::Clipboard => 3,
                    HotkeyAction::Translate => 4,
                    HotkeyAction::Search => 5,
                    HotkeyAction::InputTranslate => 6,
                };
                unsafe {
                    let _ = PostMessageW(
                        Some(self.host_hwnd),
                        WM_APP_TRIGGER_ACTION,
                        WPARAM(code),
                        LPARAM(0),
                    );
                }
            }
            // === 快捷翻译页 ===
            HitAction::CycleSourceLang => {
                cycle_str(&mut self.source_lang, &["auto", "zh", "en"]);
                self.invalidate();
            }
            HitAction::SwapLangs => {
                self.source_lang = if self.source_lang == "zh" {
                    "en".to_string()
                } else {
                    "zh".to_string()
                };
                self.invalidate();
            }
            HitAction::CycleTargetLang => {
                cycle_str(
                    &mut self.shared.config.borrow_mut().input_translate.target_lang,
                    &["en", "ja", "ko", "fr", "de"],
                );
                self.save_and_notify("已切换翻译目标语言");
            }
            HitAction::ToggleInputTranslateEnabled => {
                let on = {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.input_translate.enabled = !cfg.input_translate.enabled;
                    cfg.input_translate.enabled
                };
                self.save_and_notify(if on {
                    "已开启任意框打字即译（按热键或连按3次空格）"
                } else {
                    "已关闭任意框打字即译"
                });
            }
            HitAction::CycleTranslateEngine => {
                cycle_str(
                    &mut self.shared.config.borrow_mut().translate_engine,
                    &["microsoft", "google", "youdao", "index"],
                );
                self.save_and_notify("已切换免 Key 翻译引擎");
            }
            HitAction::SendTranslate => self.trigger_panel_translate(),
            HitAction::CopyTranslateTurn(idx) => {
                if let Some(t) = self.turns.get(idx) {
                    let txt = t.translated.clone();
                    let _ = write_unicode_text(&txt);
                    self.shared.clip_ring.borrow_mut().push_text(&txt);
                    self.status_hint = Some("译文已复制并存入第 1 条剪切板".to_string());
                    self.invalidate();
                }
            }
            // === 快捷搜索页 ===
            HitAction::SetSearchCategory(cat) => {
                self.search_category = cat;
                self.run_live_search();
                self.invalidate();
            }
            HitAction::CycleSearchIndexMode => {
                let next_hint = {
                    let mut cfg = self.shared.config.borrow_mut();
                    cycle_str(
                        &mut cfg.quick_search.index_mode,
                        &["full_ntfs_mft", "smart_folders"],
                    );
                    if cfg.quick_search.index_mode == "full_ntfs_mft" {
                        "已切换为全盘极速搜索（后台构建索引中）"
                    } else {
                        "已切换为仅搜索常用目录"
                    }
                };
                self.save_and_notify(next_hint);
            }
            HitAction::ClearSearchQuery => {
                set_edit_text(self.search_edit, "");
                self.run_live_search();
                self.invalidate();
            }
            HitAction::FillSearchHint(idx) => {
                let kw = if idx == 0 { "ext:pdf" } else { "ext:png" };
                set_edit_text(self.search_edit, kw);
                self.run_live_search();
                self.invalidate();
            }
            HitAction::OpenSearchHit(idx) => {
                if let Some(hit) = self.search_hits.get(idx) {
                    open_path_shell(&hit.path, false);
                    self.status_hint = Some(format!("已打开：{}", hit.name));
                    self.invalidate();
                }
            }
            HitAction::CopySearchHitPath(idx) => {
                if let Some(hit) = self.search_hits.get(idx) {
                    let p = hit.path.clone();
                    let name = hit.name.clone();
                    let _ = write_unicode_text(&p);
                    self.shared.clip_ring.borrow_mut().push_text(&p);
                    self.status_hint = Some(format!("已复制路径并写入剪切板：{name}"));
                    self.invalidate();
                }
            }
            HitAction::OpenSearchHitFolder(idx) => {
                if let Some(hit) = self.search_hits.get(idx) {
                    open_path_shell(&hit.path, true);
                    self.status_hint = Some(format!("已定位所在目录：{}", hit.name));
                    self.invalidate();
                }
            }
            // === 历史记录页 ===
            HitAction::SetHistoryFilter(f) => {
                self.history_filter = f;
                self.invalidate();
            }
            HitAction::CycleClipboardCapacity => {
                let cap = {
                    let mut cfg = self.shared.config.borrow_mut();
                    cycle_u32(&mut cfg.clipboard_capacity, &[5, 10, 15, 20, 30]);
                    cfg.clipboard_capacity
                };
                self.shared
                    .clip_ring
                    .borrow_mut()
                    .set_capacity(cap as usize);
                self.save_and_notify(format!("剪切板最多保留最近 {cap} 条"));
            }
            HitAction::PreviewHistoryClip(idx) => {
                let entry_opt = self.shared.clip_ring.borrow().entries().get(idx).cloned();
                if let Some(entry) = entry_opt {
                    let ring = self.shared.clip_ring.borrow();
                    let (sw, sh) = unsafe {
                        (
                            GetSystemMetrics(SM_CXSCREEN).max(800),
                            GetSystemMetrics(SM_CYSCREEN).max(600),
                        )
                    };
                    match &entry.payload {
                        ClipPayload::Image { cache_file, .. } => {
                            let path = ring.cache_dir().join(cache_file);
                            if let Ok((w, h, bgra)) = wic::load_png_to_bgra(&path) {
                                let px = ((sw - w as i32) / 2).max(20);
                                let py = ((sh - h as i32) / 2).max(20);
                                pin::create_pin_window(px, py, w as i32, h as i32, bgra);
                            }
                        }
                        _ => {
                            if let Some(txt) = ring.resolve_full_text(&entry) {
                                if let Some((w, h, bgra)) = overlay::render_text_card(&txt) {
                                    let px = ((sw - w as i32) / 2).max(20);
                                    let py = ((sh - h as i32) / 2).max(20);
                                    pin::create_pin_window(px, py, w as i32, h as i32, bgra);
                                }
                            }
                        }
                    }
                }
            }
            HitAction::CopyHistoryClip(idx) => {
                let entry_opt = self.shared.clip_ring.borrow().entries().get(idx).cloned();
                if let Some(entry) = entry_opt {
                    let _ = write_entry_to_clipboard(&self.shared.clip_ring.borrow(), &entry);
                    self.status_hint = Some("已复制该条记录到系统剪贴板".to_string());
                    self.invalidate();
                }
            }
            HitAction::TogglePinHistoryClip(idx) => {
                let pinned = self.shared.clip_ring.borrow_mut().toggle_pin(idx);
                self.status_hint = Some(if pinned {
                    "已置顶保护该条记录（不会被新复制挤出）".to_string()
                } else {
                    "已取消置顶".to_string()
                });
                unsafe {
                    let _ = PostMessageW(
                        Some(self.host_hwnd),
                        WM_APP_HISTORY_MUTATED,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
                self.invalidate();
            }
            HitAction::DeleteHistoryClip(idx) => {
                self.shared.clip_ring.borrow_mut().remove_at(idx);
                self.status_hint = Some("已删除该条剪切板记录".to_string());
                unsafe {
                    let _ = PostMessageW(
                        Some(self.host_hwnd),
                        WM_APP_HISTORY_MUTATED,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
                self.invalidate();
            }
            HitAction::OpenRecordingFile(idx) => {
                if let Some((name, path)) = self.shared.recent_recordings.borrow().get(idx).cloned() {
                    open_path_shell(&path, false);
                    self.status_hint = Some(format!("已打开录屏：{name}"));
                    self.invalidate();
                }
            }
            HitAction::OpenRecordingFolder(idx) => {
                if let Some((name, path)) = self.shared.recent_recordings.borrow().get(idx).cloned() {
                    open_path_shell(&path, true);
                    self.status_hint = Some(format!("已定位录屏所在目录：{name}"));
                    self.invalidate();
                }
            }
            HitAction::OpenSaveDir => {
                let dir = self.shared.config.borrow().save_dir.clone();
                let _ = std::fs::create_dir_all(&dir);
                open_path_shell(&dir, false);
                self.status_hint = Some(format!("已打开历史目录：{dir}"));
                self.invalidate();
            }
            HitAction::ClearAllHistory => {
                self.shared.clip_ring.borrow_mut().clear_unpinned();
                self.shared.recent_recordings.borrow_mut().clear();
                self.status_hint = Some("已清空所有非置顶历史记录".to_string());
                self.invalidate();
            }
            // === 屏幕护眼页 ===
            HitAction::ToggleSunsetDemo => unsafe {
                let _ = PostMessageW(
                    Some(self.host_hwnd),
                    WM_APP_PREVIEW_EYECARE,
                    WPARAM(3),
                    LPARAM(0),
                );
            },
            HitAction::PreviewEyeCareCard => unsafe {
                let _ = PostMessageW(
                    Some(self.host_hwnd),
                    WM_APP_PREVIEW_EYECARE,
                    WPARAM(1),
                    LPARAM(0),
                );
            },
            HitAction::PreviewEyeCareMask => unsafe {
                let _ = PostMessageW(
                    Some(self.host_hwnd),
                    WM_APP_PREVIEW_EYECARE,
                    WPARAM(2),
                    LPARAM(0),
                );
            },
            HitAction::ToggleBlueLight => {
                let msg = {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.eye_care.blue_light_enabled = !cfg.eye_care.blue_light_enabled;
                    if cfg.eye_care.blue_light_enabled {
                        format!(
                            "已开启硬件防蓝光（{}K · 显卡 Gamma LUT）",
                            cfg.eye_care.color_temp_k
                        )
                    } else {
                        "已还原标准日间色温 (6500K)".to_string()
                    }
                };
                self.save_and_notify(msg);
            }
            HitAction::SetBlueLightPreset(k) => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.eye_care.blue_light_enabled = true;
                    cfg.eye_care.color_temp_k = k;
                }
                self.save_and_notify(format!("防蓝光色温已设为 {k}K"));
            }
            HitAction::ToggleNightSchedule => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.eye_care.night_schedule_enabled = !cfg.eye_care.night_schedule_enabled;
                }
                self.save_and_notify("已更新夜间自动防蓝光计划");
            }
            HitAction::CycleSunsetLeadMin => {
                let m = {
                    let mut cfg = self.shared.config.borrow_mut();
                    cycle_u32(&mut cfg.eye_care.sunset_lead_min, &[1, 2, 3]);
                    cfg.eye_care.sunset_lead_min
                };
                self.save_and_notify(format!("日落渐暖将在休息前 {m} 分钟启动"));
            }
            HitAction::ToggleSunsetCue => {
                let on = {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.eye_care.sunset_cue_enabled = !cfg.eye_care.sunset_cue_enabled;
                    cfg.eye_care.sunset_cue_enabled
                };
                self.save_and_notify(if on {
                    "已开启日落式无打扰护眼"
                } else {
                    "已关闭日落式渐暖提醒"
                });
            }
            HitAction::ToggleEyeCareEnabled => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.eye_care.enabled = !cfg.eye_care.enabled;
                }
                self.save_and_notify("已更新 20-20-20 远眺提醒状态");
            }
            HitAction::CycleWorkInterval => {
                cycle_u32(
                    &mut self.shared.config.borrow_mut().eye_care.work_interval_min,
                    &[15, 20, 30, 45],
                );
                self.save_and_notify("已更新连续用眼时长");
            }
            HitAction::CycleRestDuration => {
                cycle_u32(
                    &mut self.shared.config.borrow_mut().eye_care.rest_duration_sec,
                    &[10, 20, 30, 60],
                );
                self.save_and_notify("已更新远眺休息时长");
            }
            HitAction::CycleIdleReset => {
                cycle_u32(
                    &mut self.shared.config.borrow_mut().eye_care.idle_reset_min,
                    &[3, 5, 10, 15],
                );
                self.save_and_notify("已更新离开自动重置阈值");
            }
            HitAction::CycleCornerPos => {
                cycle_str(
                    &mut self.shared.config.borrow_mut().eye_care.corner_position,
                    &["bottom-right", "top-right"],
                );
                self.save_and_notify("已切换预告卡角落位置");
            }
            HitAction::ToggleFullscreenDnd => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.eye_care.fullscreen_dnd = !cfg.eye_care.fullscreen_dnd;
                }
                self.save_and_notify("已更新全屏免打扰设置");
            }
            // === 功能设置页 ===
            HitAction::SetClipboardCapacityPreset(n) => {
                let c = n.clamp(3, 30);
                self.shared.config.borrow_mut().clipboard_capacity = c;
                self.shared.clip_ring.borrow_mut().set_capacity(c as usize);
                self.save_and_notify(format!("剪切板最多保留最近 {c} 条"));
            }
            HitAction::AdjustClipboardCapacity(delta) => {
                let c = {
                    let mut cfg = self.shared.config.borrow_mut();
                    let next = (cfg.clipboard_capacity as i32 + delta).clamp(3, 30) as u32;
                    cfg.clipboard_capacity = next;
                    next
                };
                self.shared.clip_ring.borrow_mut().set_capacity(c as usize);
                self.save_and_notify(format!("剪切板最多保留最近 {c} 条"));
            }
            HitAction::SetRecordFormatMp4 => {
                self.shared.config.borrow_mut().features.record_format = "MP4".to_string();
                self.save_and_notify("录屏默认格式已设为 MP4（硬件 H.264）");
            }
            HitAction::SetRecordFormatGif => {
                self.shared.config.borrow_mut().features.record_format = "GIF".to_string();
                self.save_and_notify("录屏默认格式已设为 GIF（聊天直发）");
            }
            HitAction::ToggleDoubleClickCopy => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.features.double_click_copy = !cfg.features.double_click_copy;
                }
                self.save_and_notify("已更新截图双击选区动作");
            }
            HitAction::ToggleRecordSystemAudio => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.features.record_system_audio = !cfg.features.record_system_audio;
                }
                self.save_and_notify("已更新录屏系统声音开关");
            }
            HitAction::ToggleRecordRipple => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.features.record_ripple = !cfg.features.record_ripple;
                }
                self.save_and_notify("已更新录屏鼠标点击波纹开关");
            }
            HitAction::ToggleCtrlVCycle => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.features.ctrl_v_cycle_enabled = !cfg.features.ctrl_v_cycle_enabled;
                }
                self.save_and_notify("已更新 Ctrl+V 连按换条开关");
            }
            HitAction::ToggleTripleSpaceTranslate => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.input_translate.triple_space_trigger =
                        !cfg.input_translate.triple_space_trigger;
                }
                self.save_and_notify("已更新连按 3 次空格即译开关");
            }
            HitAction::ToggleLaunchAtStartup => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.launch_at_startup = !cfg.launch_at_startup;
                }
                self.save_and_notify("已同步开机静默自启注册表项");
            }
            HitAction::TogglePortableMode => {
                let hint = {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.portable_mode = !cfg.portable_mode;
                    if cfg.portable_mode {
                        "已开启单目录便携模式：同目录读写 config.json"
                    } else {
                        "已切回标准模式：%APPDATA%\\SnowAirLite\\config.json"
                    }
                };
                self.save_and_notify(hint);
            }
            HitAction::CheckForUpdate => {
                if self.active_tab != NavTab::Features {
                    self.handle_click(HitAction::SelectTab(NavTab::Features));
                }
                self.start_update_check();
            }
            HitAction::OpenUpdateDownload => {
                let url = match &self.update_result {
                    Some(Ok(info)) => info.download_url.clone(),
                    _ => updater::RELEASES_PAGE_URL.to_string(),
                };
                open_path_shell(&url, false);
                self.status_hint = Some("已在默认浏览器打开 GitHub Releases 下载页面".to_string());
                self.invalidate();
            }
            // === 快捷键页 ===
            HitAction::ResetAllHotkeys => {
                self.shared.config.borrow_mut().hotkeys = HotkeyConfig::default();
                self.recording_hotkey = None;
                self.save_and_notify("所有快捷键已恢复默认并立即生效");
            }
            HitAction::StartRecordHotkey(slot) => {
                if self.recording_hotkey == Some(slot) {
                    self.recording_hotkey = None;
                    self.suspend_global_hotkeys(false);
                } else {
                    self.recording_hotkey = Some(slot);
                    self.suspend_global_hotkeys(true);
                    self.status_hint =
                        Some("请直接按下键盘组合键（支持 F1–F12 或 Ctrl/Alt/Shift + 键），按 Esc 取消".to_string());
                }
                self.invalidate();
            }
            HitAction::ResetSingleHotkey(slot) => {
                let def = HotkeyConfig::default();
                let val = {
                    let mut cfg = self.shared.config.borrow_mut();
                    match slot {
                        HotkeySlot::Screenshot => {
                            cfg.hotkeys.screenshot = def.screenshot.clone();
                            def.screenshot
                        }
                        HotkeySlot::Record => {
                            cfg.hotkeys.record = def.record.clone();
                            def.record
                        }
                        HotkeySlot::Search => {
                            cfg.hotkeys.search = def.search.clone();
                            def.search
                        }
                        HotkeySlot::Translate => {
                            cfg.hotkeys.translate = def.translate.clone();
                            def.translate
                        }
                        HotkeySlot::InputTranslate => {
                            cfg.hotkeys.input_translate = def.input_translate.clone();
                            def.input_translate
                        }
                        HotkeySlot::Clipboard => {
                            cfg.hotkeys.clipboard = def.clipboard.clone();
                            def.clipboard
                        }
                    }
                };
                self.save_and_notify(format!("已重置快捷键为 {val}"));
            }
            // === 外观主题页 ===
            HitAction::ResetAppearance => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.theme = "system".to_string();
                    cfg.toolbar = Default::default();
                }
                self.save_and_notify("外观主题与截图工具栏已恢复默认");
            }
            HitAction::SetThemeLight => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.theme = "light".to_string();
                    cfg.eye_care.blue_light_enabled = false;
                }
                self.save_and_notify("已切换为雪棱浅色主题");
            }
            HitAction::SetThemeDark => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.theme = "dark".to_string();
                    cfg.eye_care.blue_light_enabled = false;
                }
                self.save_and_notify("已切换为深墨暗色主题");
            }
            HitAction::SetThemeSystem => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.theme = "system".to_string();
                    cfg.eye_care.blue_light_enabled = false;
                }
                self.save_and_notify("已切换为自动跟随 Windows 系统主题");
            }
            HitAction::SetThemeWarmEye => {
                {
                    let mut cfg = self.shared.config.borrow_mut();
                    cfg.eye_care.blue_light_enabled = true;
                    cfg.eye_care.color_temp_k = 4200;
                }
                self.save_and_notify("已开启暖光护眼模式 (4200K · 硬件防蓝光)");
            }
            HitAction::ToggleToolbarTool(idx) => {
                if let Some(&(id, label)) = TOOLBAR_CUSTOM_ITEMS.get(idx) {
                    let hidden_now = {
                        let mut cfg = self.shared.config.borrow_mut();
                        if let Some(pos) = cfg.toolbar.hidden_ids.iter().position(|x| x == id) {
                            cfg.toolbar.hidden_ids.remove(pos);
                            false
                        } else {
                            cfg.toolbar.hidden_ids.push(id.to_string());
                            true
                        }
                    };
                    self.save_and_notify(if hidden_now {
                        format!("已隐藏截图工具「{label}」")
                    } else {
                        format!("已恢复截图工具「{label}」")
                    });
                }
            }
            HitAction::SetToolbarSize(s) => {
                self.shared.config.borrow_mut().toolbar.size = match s {
                    0 => "sm",
                    2 => "lg",
                    _ => "md",
                }
                .to_string();
                self.save_and_notify("已更新截图工具栏按钮尺寸");
            }
            HitAction::SetToolbarAlign(a) => {
                self.shared.config.borrow_mut().toolbar.align = match a {
                    1 => "center",
                    2 => "right",
                    _ => "left",
                }
                .to_string();
                self.save_and_notify("已更新截图工具栏对齐方式");
            }
            HitAction::SetToolbarStyle(st) => {
                let s = if st == 1 { "prism" } else { "wechat" };
                self.shared.config.borrow_mut().toolbar.style = s.to_string();
                self.save_and_notify(if st == 1 {
                    "截图选框已切换为棱光科技蓝"
                } else {
                    "截图选框已切换为微信经典翠绿"
                });
            }
        }
    }

    fn paint(&mut self) {
        let pal = self.palette();
        let (w, h) = self.client_size_dip();
        let cfg = self.shared.config.borrow().clone();
        let active_tab = self.active_tab;
        let hover = self.hover_action;
        let mem_mb = self.mem_mb;
        let status_hint = self.status_hint.clone();
        let eye_rem = self.shared.eye_remaining_sec.get();
        let eye_paused = self.shared.eye_paused.get();
        let sunset_offset = self.shared.sunset_offset_k.get();
        let sunset_demo = self.shared.sunset_demo_active.get();
        let is_warm_aura = cfg.eye_care.blue_light_enabled || sunset_offset > 0 || sunset_demo;

        let mut zones = Vec::<HitZone>::with_capacity(64);
        let mut slider_box: Option<D2D_RECT_F> = None;

        // 拷贝需要渲染的快照，避免在持有 canvas 借用期间产生借用冲突
        let clip_entries = self.shared.clip_ring.borrow().entries().to_vec();
        let recordings = self.shared.recent_recordings.borrow().clone();
        let search_hits = self.search_hits.clone();
        let search_query = self.search_query.clone();
        let search_cat = self.search_category;
        let hist_filter = self.history_filter;
        let rec_hk = self.recording_hotkey;
        let update_checking = self.update_checking;
        let update_result = self.update_result.clone();
        let source_lang = self.source_lang.clone();
        let translating = self.translating;
        let draft_len = self.translate_draft_len;
        let turns_snap: Vec<(String, String)> = self
            .turns
            .iter()
            .map(|t| (t.source.clone(), t.translated.clone()))
            .collect();

        if active_tab == NavTab::History {
            self.ensure_history_thumbs(&clip_entries);
        }
        let thumbs = self.thumb_cache.clone();

        let Some(c) = self.ensure_canvas() else {
            return;
        };

        unsafe {
            c.rt.BeginDraw();
            c.rt.Clear(Some(&pal.canvas_bg));
        }

        // ============================================================
        // 0. 左侧轻磨砂导航轨背景 + 顶部标志性动态棱镜氛围光晕
        // ============================================================
        c.fill_rect(rect(0.0, 0.0, NAV_WIDTH, h), pal.rail_bg);

        if is_warm_aura {
            c.fill_radial_aura(
                rect(0.0, 0.0, w, 100.0),
                w * 0.24,
                0.0,
                w * 0.44,
                96.0,
                rgba(0xD97706, if pal.is_dark { 0.14 } else { 0.09 }),
                rgba(0xD97706, 0.0),
            );
        }
        c.draw_line(NAV_WIDTH, 0.0, NAV_WIDTH, h, 1.0, pal.rail_border);

        // ============================================================
        // 1. 左侧导航轨：品牌卡 + 快捷三联 + 两组七项 + 底部状态
        // ============================================================
        let logo_box = rect(16.0, 16.0, 48.0, 48.0);
        c.fill_rounded_rect(logo_box, 10.0, pal.rail_item_active_bg);
        c.stroke_rounded_rect(logo_box, 10.0, 1.0, pal.card_border);
        c.draw_prism_logo(22.0, 22.0, 20.0, &pal);

        c.draw_text(
            "棱光 PrismLite",
            &c.font_brand,
            rect(58.0, 15.0, NAV_WIDTH - 12.0, 34.0),
            pal.text_primary,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
        c.draw_text(
            "极轻原生效率套件",
            &c.font_small,
            rect(58.0, 32.0, NAV_WIDTH - 12.0, 48.0),
            pal.text_muted,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );

        // 一键快捷三联胶囊（截图 / 录屏 / 秒搜）
        let trio_bg = rect(16.0, 62.0, NAV_WIDTH - 16.0, 106.0);
        c.fill_rounded_rect(trio_bg, 12.0, pal.segment_track);
        let trio_w = (trio_bg.right - trio_bg.left - 12.0) / 3.0;
        let trios = [
            ("截图", HotkeyAction::Screenshot),
            ("录屏", HotkeyAction::Record),
            ("秒搜", HotkeyAction::Search),
        ];
        for (i, (lbl, act)) in trios.iter().enumerate() {
            let bx = trio_bg.left + 4.0 + i as f32 * (trio_w + 2.0);
            let br = rect(bx, trio_bg.top + 4.0, bx + trio_w, trio_bg.bottom - 4.0);
            let is_h = hover == Some(HitAction::TriggerAction(*act));
            if is_h {
                c.fill_rounded_rect(br, 9.0, pal.rail_item_active_bg);
                c.stroke_rounded_rect(br, 9.0, 1.0, pal.card_border);
            }
            let col = if is_h { pal.accent } else { pal.text_body };
            draw_trio_glyph(c, i, (br.left + br.right) * 0.5, br.top + 12.0, col);
            c.draw_text(
                lbl,
                &c.font_small,
                rect(br.left, br.top + 18.0, br.right, br.bottom - 1.0),
                col,
                ALIGN_CENTER,
                VALIGN_CENTER,
            );
            zones.push(HitZone {
                rect: br,
                action: HitAction::TriggerAction(*act),
            });
        }

        // 两组七项导航
        let mut ny = 122.0;
        let groups: [(&str, &[NavTab]); 2] = [
            ("常用工具", &NavTab::TOOLS_GROUP),
            ("偏好设置", &NavTab::PREFS_GROUP),
        ];
        for (g_title, tabs) in groups {
            c.draw_text(
                g_title,
                &c.font_small,
                rect(24.0, ny, NAV_WIDTH - 16.0, ny + 18.0),
                pal.text_muted,
                ALIGN_LEFT,
                VALIGN_CENTER,
            );
            ny += 22.0;

            for &tab in tabs {
                let ir = rect(16.0, ny, NAV_WIDTH - 16.0, ny + 35.0);
                let is_active = tab == active_tab;
                let is_h = hover == Some(HitAction::SelectTab(tab));
                if is_active {
                    c.fill_rounded_rect(
                        rect(ir.left, ir.top + 1.5, ir.right, ir.bottom + 2.0),
                        10.0,
                        rgba(0x18181B, if pal.is_dark { 0.28 } else { 0.045 }),
                    );
                    c.fill_rounded_rect(ir, 10.0, pal.rail_item_active_bg);
                    c.stroke_rounded_rect(ir, 10.0, 1.0, pal.card_border);
                } else if is_h {
                    c.fill_rounded_rect(ir, 10.0, pal.rail_item_hover_bg);
                }

                let gcol = if is_active { pal.accent } else { pal.text_muted };
                draw_nav_glyph(c, tab, ir.left + 12.0, ir.top + 9.5, gcol);

                let tcol = if is_active || is_h {
                    pal.text_primary
                } else {
                    pal.text_secondary
                };
                c.draw_text(
                    tab.label(),
                    &c.font_nav,
                    rect(ir.left + 36.0, ir.top, ir.right - 8.0, ir.bottom),
                    tcol,
                    ALIGN_LEFT,
                    VALIGN_CENTER,
                );
                zones.push(HitZone {
                    rect: ir,
                    action: HitAction::SelectTab(tab),
                });
                ny += 39.0;
            }
            ny += 12.0;
        }

        // 左下角版本与实时工作集（点击版本号可跳转并检查更新）
        let has_new_ver = matches!(&update_result, Some(Ok(info)) if info.has_update);
        let ver_r = rect(16.0, h - 32.0, 142.0, h - 10.0);
        let ver_hover = hover == Some(HitAction::CheckForUpdate);
        let ver_label = if has_new_ver {
            format!("v{} · 有新版", updater::CURRENT_VERSION)
        } else {
            format!("v{} · 检查更新", updater::CURRENT_VERSION)
        };
        c.draw_text(
            &ver_label,
            &c.font_mono,
            rect(20.0, h - 30.0, 142.0, h - 12.0),
            if has_new_ver || ver_hover {
                pal.accent
            } else {
                pal.text_muted
            },
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
        zones.push(HitZone {
            rect: ver_r,
            action: HitAction::CheckForUpdate,
        });
        c.draw_text(
            &format!("{mem_mb:.1} MB"),
            &c.font_mono,
            rect(142.0, h - 30.0, NAV_WIDTH - 18.0, h - 12.0),
            pal.text_muted,
            ALIGN_RIGHT,
            VALIGN_CENTER,
        );

        // ============================================================
        // 2. 右侧统一标题栏 + 上下文快捷操作
        // ============================================================
        let rx = NAV_WIDTH;
        c.draw_line(rx, HEADER_H, w, HEADER_H, 1.0, pal.divider);
        c.draw_text(
            active_tab.label(),
            &c.font_title,
            rect(rx + 24.0, 0.0, rx + 200.0, HEADER_H),
            pal.text_primary,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );

        match active_tab {
            NavTab::EyeCare => {
                // 右侧：20s远眺遮罩 | 预告小卡 | 体验日落提醒 | 剩余 MM:SS
                let mut right_x = w - 24.0;
                let mask_r = rect(right_x - 94.0, 12.0, right_x, 40.0);
                c.fill_rounded_rect(mask_r, 8.0, pal.sage);
                c.draw_text(
                    "20s 远眺遮罩",
                    &c.font_small,
                    mask_r,
                    rgb(0xFFFFFF),
                    ALIGN_CENTER,
                    VALIGN_CENTER,
                );
                zones.push(HitZone {
                    rect: mask_r,
                    action: HitAction::PreviewEyeCareMask,
                });
                right_x -= 102.0;

                let card_r = rect(right_x - 72.0, 12.0, right_x, 40.0);
                draw_outline_btn(
                    c,
                    &pal,
                    card_r,
                    "预告小卡",
                    hover == Some(HitAction::PreviewEyeCareCard),
                    false,
                );
                zones.push(HitZone {
                    rect: card_r,
                    action: HitAction::PreviewEyeCareCard,
                });
                right_x -= 80.0;

                let sun_r = rect(right_x - 102.0, 12.0, right_x, 40.0);
                if sunset_demo {
                    c.fill_rounded_rect(sun_r, 8.0, pal.amber_soft_bg);
                    c.stroke_rounded_rect(sun_r, 8.0, 1.0, pal.amber);
                    c.draw_text(
                        "日落变暖中...",
                        &c.font_small,
                        sun_r,
                        pal.amber,
                        ALIGN_CENTER,
                        VALIGN_CENTER,
                    );
                } else {
                    draw_outline_btn(
                        c,
                        &pal,
                        sun_r,
                        "体验日落提醒",
                        hover == Some(HitAction::ToggleSunsetDemo),
                        false,
                    );
                }
                zones.push(HitZone {
                    rect: sun_r,
                    action: HitAction::ToggleSunsetDemo,
                });
                right_x -= 110.0;

                let cd_txt = if !cfg.eye_care.enabled {
                    "提醒关".to_string()
                } else if eye_paused {
                    "已暂停".to_string()
                } else {
                    format!("剩余 {:02}:{:02}", eye_rem / 60, eye_rem % 60)
                };
                c.draw_text(
                    &cd_txt,
                    &c.font_mono,
                    rect(right_x - 96.0, 12.0, right_x, 40.0),
                    pal.sage,
                    ALIGN_RIGHT,
                    VALIGN_CENTER,
                );
            }
            NavTab::Hotkeys => {
                let rst_r = rect(w - 100.0, 12.0, w - 24.0, 40.0);
                draw_outline_btn(
                    c,
                    &pal,
                    rst_r,
                    "恢复默认",
                    hover == Some(HitAction::ResetAllHotkeys),
                    false,
                );
                zones.push(HitZone {
                    rect: rst_r,
                    action: HitAction::ResetAllHotkeys,
                });
            }
            NavTab::Appearance => {
                let prev_r = rect(w - 104.0, 12.0, w - 24.0, 40.0);
                c.fill_rounded_rect(prev_r, 8.0, pal.accent);
                c.draw_text(
                    "预览工具栏",
                    &c.font_small,
                    prev_r,
                    rgb(0xFFFFFF),
                    ALIGN_CENTER,
                    VALIGN_CENTER,
                );
                zones.push(HitZone {
                    rect: prev_r,
                    action: HitAction::TriggerAction(HotkeyAction::Screenshot),
                });

                let rst_r = rect(w - 186.0, 12.0, w - 112.0, 40.0);
                draw_outline_btn(
                    c,
                    &pal,
                    rst_r,
                    "恢复默认",
                    hover == Some(HitAction::ResetAppearance),
                    false,
                );
                zones.push(HitZone {
                    rect: rst_r,
                    action: HitAction::ResetAppearance,
                });
            }
            _ => {}
        }

        // ============================================================
        // 3. 右侧主内容区域（7 大独立功能页面）
        // ============================================================
        let cx = rx + 24.0;
        let cy = HEADER_H + 18.0;
        let cw = (w - rx - 48.0).max(240.0);
        let ch = (h - cy - 32.0).max(220.0);

        match active_tab {
            NavTab::Translate => {
                draw_tab_translate(
                    c,
                    &pal,
                    &cfg,
                    cx,
                    cy,
                    cw,
                    ch,
                    &source_lang,
                    &turns_snap,
                    translating,
                    draft_len,
                    hover,
                    &mut zones,
                );
            }
            NavTab::Search => {
                draw_tab_search(
                    c,
                    &pal,
                    &cfg,
                    cx,
                    cy,
                    cw,
                    ch,
                    search_cat,
                    &search_query,
                    &search_hits,
                    hover,
                    &mut zones,
                );
            }
            NavTab::History => {
                draw_tab_history(
                    c,
                    &pal,
                    &cfg,
                    cx,
                    cy,
                    cw,
                    ch,
                    hist_filter,
                    &clip_entries,
                    &thumbs,
                    &recordings,
                    hover,
                    &mut zones,
                );
            }
            NavTab::EyeCare => {
                slider_box = draw_tab_eyecare(
                    c,
                    &pal,
                    &cfg,
                    cx,
                    cy,
                    cw,
                    sunset_offset,
                    hover,
                    &mut zones,
                );
            }
            NavTab::Features => {
                draw_tab_features(
                    c,
                    &pal,
                    &cfg,
                    cx,
                    cy,
                    cw,
                    update_checking,
                    update_result.as_ref(),
                    hover,
                    &mut zones,
                );
            }
            NavTab::Hotkeys => {
                draw_tab_hotkeys(c, &pal, &cfg, cx, cy, cw, rec_hk, hover, &mut zones);
            }
            NavTab::Appearance => {
                draw_tab_appearance(c, &pal, &cfg, cx, cy, cw, hover, &mut zones);
            }
        }

        // 底部温和状态条
        let hint_text = status_hint
            .as_deref()
            .unwrap_or("关闭窗口即彻底释放 Direct2D 图形内存，仅常驻系统托盘图标（2–5 MB）");
        let hint_col = if status_hint.is_some() {
            pal.accent
        } else {
            pal.text_muted
        };
        c.draw_text(
            hint_text,
            &c.font_small,
            rect(cx, h - 26.0, cx + cw, h - 8.0),
            hint_col,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );

        let end_res = unsafe { c.rt.EndDraw(None, None) };
        if end_res.is_err() {
            self.thumb_cache.clear();
            self.canvas = None;
        }

        self.hit_zones = zones;
        self.slider_rect = slider_box;
    }
}

impl Drop for SettingsState {
    fn drop(&mut self) {
        self.thumb_cache.clear();
        self.canvas = None;
        unsafe {
            if !self.edit_font.0.is_null() {
                let _ = DeleteObject(self.edit_font.into());
            }
            if !self.edit_bg_brush.0.is_null() {
                let _ = DeleteObject(self.edit_bg_brush.into());
            }
            if let Some(icon) = self.window_icon.take() {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

/// 按需打开或前置激活「雪棱轻玻」控制面板（可指定默认打开的 Tab）
pub fn open_or_focus(
    host_hwnd: HWND,
    current_hwnd: &mut Option<HWND>,
    shared: SettingsShared,
    initial_tab: Option<NavTab>,
) {
    if let Some(hwnd) = *current_hwnd {
        unsafe {
            if let Some(tab) = initial_tab {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if !ptr.is_null() {
                    (*ptr).active_tab = tab;
                    (*ptr).layout_child_edits();
                    if tab == NavTab::Search {
                        (*ptr).run_live_search();
                    }
                    (*ptr).invalidate();
                }
            }
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
        return;
    }

    unsafe {
        let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };

        let icon = load_app_icon(32);
        let cursor_arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let cursor_hand = LoadCursorW(None, IDC_HAND).unwrap_or(cursor_arrow);

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(settings_wnd_proc),
            hInstance: hinst.into(),
            hIcon: icon.unwrap_or_default(),
            hCursor: cursor_arrow,
            lpszClassName: SETTINGS_CLASS_NAME,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let win_w = DEFAULT_W_DIP as i32;
        let win_h = DEFAULT_H_DIP as i32;
        let x = ((screen_w - win_w) / 2).max(40);
        let y = ((screen_h - win_h) / 2).max(40);

        let start_tab = initial_tab.unwrap_or(NavTab::Translate);
        let state = Box::new(SettingsState {
            hwnd: HWND::default(),
            host_hwnd,
            shared: shared.clone(),
            canvas: None,
            dpi: 96.0,
            active_tab: start_tab,
            hover_action: None,
            hit_zones: Vec::new(),
            slider_rect: None,
            dragging_slider: false,
            mem_mb: current_working_set_mb(),
            status_hint: None,
            window_icon: icon,
            cursor_arrow,
            cursor_hand,
            source_lang: "auto".to_string(),
            turns: Vec::new(),
            translating: false,
            translate_edit: HWND::default(),
            translate_orig_proc: None,
            translate_draft_len: 0,
            search_edit: HWND::default(),
            search_orig_proc: None,
            search_category: FileCategory::All,
            search_query: String::new(),
            search_hits: Vec::new(),
            history_filter: HistoryFilter::All,
            thumb_cache: HashMap::new(),
            recording_hotkey: None,
            update_checking: false,
            update_result: None,
            edit_font: HFONT::default(),
            edit_bg_brush: HBRUSH::default(),
            edit_bg_is_dark: false,
        });
        let state_ptr = Box::into_raw(state);

        let style = WS_OVERLAPPED
            | WS_CAPTION
            | WS_SYSMENU
            | WS_MINIMIZEBOX
            | WS_THICKFRAME
            | WS_CLIPCHILDREN;

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            SETTINGS_CLASS_NAME,
            w!("棱光 PrismLite · 极轻原生效率套件"),
            style,
            if screen_w > 0 { x } else { CW_USEDEFAULT },
            if screen_h > 0 { y } else { CW_USEDEFAULT },
            win_w,
            win_h,
            None,
            None,
            Some(hinst.into()),
            Some(state_ptr as *const std::ffi::c_void),
        ) else {
            drop(Box::from_raw(state_ptr));
            return;
        };

        (*state_ptr).hwnd = hwnd;
        let dpi = GetDpiForWindow(hwnd).max(96) as f32;
        (*state_ptr).dpi = dpi;

        // 创建共享的原生编辑框字体（随 DPI 缩放）
        let font_h = -(14.0 * dpi / 96.0).round() as i32;
        let hfont = CreateFontW(
            font_h,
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
        (*state_ptr).edit_font = hfont;

        // 创建「快捷翻译」原生多行输入框（完美支持中文 IME 输入法）
        if let Ok(te) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN),
            0,
            0,
            100,
            48,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                EDIT_ID_TRANSLATE as *mut std::ffi::c_void,
            )),
            Some(hinst.into()),
            None,
        ) {
            (*state_ptr).translate_edit = te;
            let _ = SendMessageW(te, WM_SETFONT, Some(WPARAM(hfont.0 as usize)), Some(LPARAM(1)));
            let prev = SetWindowLongPtrW(te, GWLP_WNDPROC, translate_edit_proc as *const () as isize);
            (*state_ptr).translate_orig_proc = std::mem::transmute(prev);
        }

        // 创建「快捷搜索」原生单行输入框 + 原生 Cue Banner 占位提示
        if let Ok(se) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL),
            0,
            0,
            100,
            24,
            Some(hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                EDIT_ID_SEARCH as *mut std::ffi::c_void,
            )),
            Some(hinst.into()),
            None,
        ) {
            (*state_ptr).search_edit = se;
            let _ = SendMessageW(se, WM_SETFONT, Some(WPARAM(hfont.0 as usize)), Some(LPARAM(1)));
            let cue: Vec<u16> = "搜索文件名或后缀（如：简历、Capture、ext:pdf）..."
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let _ = SendMessageW(
                se,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(cue.as_ptr() as isize)),
            );
            let prev = SetWindowLongPtrW(se, GWLP_WNDPROC, search_edit_proc as *const () as isize);
            (*state_ptr).search_orig_proc = std::mem::transmute(prev);
        }

        // 按真实 DPI 居中
        let scaled_w = (DEFAULT_W_DIP * dpi / 96.0).round() as i32;
        let scaled_h = (DEFAULT_H_DIP * dpi / 96.0).round() as i32;
        let cx = ((screen_w - scaled_w) / 2).max(20);
        let cy = ((screen_h - scaled_h) / 2).max(20);
        let _ = SetWindowPos(hwnd, None, cx, cy, scaled_w, scaled_h, SWP_NOZORDER);

        let dark = resolve_palette(&shared.config.borrow().theme).is_dark;
        apply_window_chrome(hwnd, dark);

        (*state_ptr).layout_child_edits();
        if start_tab == NavTab::Search {
            (*state_ptr).run_live_search();
        }

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        *current_hwnd = Some(hwnd);
    }
}

/// 当系统浅/深色切换、护眼倒计时变化或历史更新时刷新已打开的设置窗
pub fn refresh_live(hwnd: HWND, theme_mode: &str) {
    let dark = resolve_palette(theme_mode).is_dark;
    apply_window_chrome(hwnd, dark);
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// 仅当设置窗当前处于「屏幕护眼」页时刷新倒计时，避免其他页面每秒无意义全窗重绘
pub fn refresh_eyecare_tick(hwnd: HWND) {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SettingsState;
        if !ptr.is_null() && (*ptr).active_tab == NavTab::EyeCare {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

unsafe extern "system" fn translate_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let parent = windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd).unwrap_or_default();
        let ptr = GetWindowLongPtrW(parent, GWLP_USERDATA) as *mut SettingsState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;
        if msg == WM_KEYDOWN {
            let vk = wparam.0 as u16;
            if vk == VK_RETURN.0 {
                let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                if !shift {
                    state.trigger_panel_translate();
                    return LRESULT(0);
                }
            } else if state.handle_nav_keys(vk, true) {
                return LRESULT(0);
            }
        }
        CallWindowProcW(state.translate_orig_proc, hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn search_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let parent = windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd).unwrap_or_default();
        let ptr = GetWindowLongPtrW(parent, GWLP_USERDATA) as *mut SettingsState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;
        if msg == WM_KEYDOWN {
            let vk = wparam.0 as u16;
            if vk == VK_RETURN.0 {
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                if !state.search_hits.is_empty() {
                    if ctrl {
                        state.handle_click(HitAction::OpenSearchHitFolder(0));
                    } else {
                        state.handle_click(HitAction::OpenSearchHit(0));
                    }
                }
                return LRESULT(0);
            } else if state.handle_nav_keys(vk, true) {
                return LRESULT(0);
            }
        }
        CallWindowProcW(state.search_orig_proc, hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == windows::Win32::UI::WindowsAndMessaging::WM_NCCREATE {
            let cs = &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wparam.0 as *mut std::ffi::c_void);
                let dark = state.palette().is_dark;
                let bg = if dark { 0x0030_2723 } else { 0x00FF_FFFF };
                let fg = if dark { 0x00F8_F4F2 } else { 0x0022_1B18 };
                let _ = SetBkColor(hdc, COLORREF(bg));
                let _ = SetTextColor(hdc, COLORREF(fg));
                let brush = state.ensure_edit_brush(dark);
                LRESULT(brush.0 as isize)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as usize;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u16;
                if code == EN_CHANGE {
                    if id == EDIT_ID_SEARCH {
                        state.run_live_search();
                        state.invalidate();
                    } else if id == EDIT_ID_TRANSLATE {
                        state.translate_draft_len =
                            read_edit_text(state.translate_edit).chars().count();
                        state.invalidate();
                    }
                }
                LRESULT(0)
            }
            WM_APP_PANEL_TRANSLATE_DONE => {
                if wparam.0 != 0 {
                    let res = Box::from_raw(wparam.0 as *mut PanelTranslateResult);
                    state.translating = false;
                    state.turns.push(TranslateTurn {
                        source: res.source,
                        translated: res.translated,
                    });
                    if state.turns.len() > 8 {
                        state.turns.remove(0);
                    }
                    state.status_hint = Some("翻译完成，点击右侧复制图标可写入剪切板".to_string());
                    state.invalidate();
                }
                LRESULT(0)
            }
            WM_APP_UPDATE_CHECK_DONE => {
                if wparam.0 != 0 {
                    let res = *Box::from_raw(wparam.0 as *mut Result<ReleaseInfo, String>);
                    state.update_checking = false;
                    match &res {
                        Ok(info) if info.has_update => {
                            state.status_hint = Some(format!(
                                "发现新版本 v{}，可点击「前往下载」在浏览器中更新",
                                info.latest_version
                            ));
                        }
                        Ok(info) => {
                            state.status_hint = Some(format!(
                                "当前 v{} 已是最新版本",
                                info.current_version
                            ));
                        }
                        Err(e) => {
                            state.status_hint = Some(format!("检查更新失败：{e}"));
                        }
                    }
                    state.update_result = Some(res);
                    state.invalidate();
                }
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                if state.recording_hotkey.is_some() {
                    if state.apply_recorded_hotkey(wparam.0 as u32) {
                        return LRESULT(0);
                    }
                }
                let vk = wparam.0 as u16;
                let focus = GetFocus();
                let in_edit = (!state.translate_edit.is_invalid() && focus == state.translate_edit)
                    || (!state.search_edit.is_invalid() && focus == state.search_edit);
                if state.handle_nav_keys(vk, in_edit) {
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_SIZE => {
                let width = (lparam.0 & 0xFFFF) as u32;
                let height = ((lparam.0 >> 16) & 0xFFFF) as u32;
                if let Some(c) = &state.canvas {
                    c.resize(width, height);
                }
                state.layout_child_edits();
                state.invalidate();
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let new_dpi = (wparam.0 & 0xFFFF) as f32;
                if new_dpi >= 96.0 {
                    state.dpi = new_dpi;
                    if let Some(c) = &state.canvas {
                        c.set_dpi(new_dpi);
                    }
                }
                let suggested = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                state.layout_child_edits();
                state.invalidate();
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                state.paint();
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = state.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32);
                let y = state.px_to_dip(((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                if state.dragging_slider {
                    state.apply_slider_at(x);
                    return LRESULT(0);
                }
                let next_hover = state
                    .hit_zones
                    .iter()
                    .rev()
                    .find(|z| pt_in_rect(x, y, z.rect))
                    .map(|z| z.action);
                if next_hover != state.hover_action {
                    state.hover_action = next_hover;
                    state.invalidate();
                }
                LRESULT(0)
            }
            WM_SETCURSOR => {
                // 让原生子编辑框自行显示 I-Beam 光标
                if (lparam.0 & 0xFFFF) as u16 == 1 && wparam.0 == hwnd.0 as usize {
                    let on_interactive = state.hover_action.is_some() || state.dragging_slider;
                    SetCursor(Some(if on_interactive {
                        state.cursor_hand
                    } else {
                        state.cursor_arrow
                    }));
                    return LRESULT(1);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_LBUTTONDOWN => {
                let x = state.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32);
                let y = state.px_to_dip(((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                if let Some(sr) = state.slider_rect {
                    let expanded = rect(sr.left - 8.0, sr.top - 10.0, sr.right + 8.0, sr.bottom + 10.0);
                    if pt_in_rect(x, y, expanded) {
                        state.dragging_slider = true;
                        SetCapture(hwnd);
                        state.apply_slider_at(x);
                        return LRESULT(0);
                    }
                }
                if let Some(act) = state
                    .hit_zones
                    .iter()
                    .rev()
                    .find(|z| pt_in_rect(x, y, z.rect))
                    .map(|z| z.action)
                {
                    state.handle_click(act);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if state.dragging_slider {
                    state.dragging_slider = false;
                    let _ = ReleaseCapture();
                    let k = state.shared.config.borrow().eye_care.color_temp_k;
                    state.save_and_notify(format!("已保存防蓝光色温：{k}K"));
                }
                LRESULT(0)
            }
            WM_DESTROY => LRESULT(0),
            WM_NCDESTROY => {
                let host = state.host_hwnd;
                if state.recording_hotkey.is_some() {
                    state.suspend_global_hotkeys(false);
                }
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                let _ = PostMessageW(Some(host), WM_APP_SETTINGS_CLOSED, WPARAM(0), LPARAM(0));
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// ============================================================================
// 7 大功能页面绘制实现（严格还原雪棱轻玻原型布局）
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn draw_tab_translate(
    c: &D2dCanvas,
    pal: &Palette,
    cfg: &AppConfig,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    source_lang: &str,
    turns: &[(String, String)],
    translating: bool,
    draft_len: usize,
    hover: Option<HitAction>,
    zones: &mut Vec<HitZone>,
) {
    // 1. 顶部语言对 + 任意框打字即译开关白卡
    let top_card = rect(x, y, x + w, y + 46.0);
    draw_card(c, pal, top_card, 12.0);

    let src_lbl = match source_lang {
        "zh" => "简体中文 ▾",
        "en" => "英语 ▾",
        _ => "自动检测 ▾",
    };
    let src_r = rect(x + 14.0, y + 9.0, x + 98.0, y + 37.0);
    draw_subtle_pill(c, pal, src_r, src_lbl, hover == Some(HitAction::CycleSourceLang), pal.text_primary);
    zones.push(HitZone { rect: src_r, action: HitAction::CycleSourceLang });

    let swap_r = rect(x + 104.0, y + 9.0, x + 132.0, y + 37.0);
    draw_subtle_pill(c, pal, swap_r, "⇄", hover == Some(HitAction::SwapLangs), pal.text_muted);
    zones.push(HitZone { rect: swap_r, action: HitAction::SwapLangs });

    let tgt_lbl = format!("{} ▾", lang_label(&cfg.input_translate.target_lang));
    let tgt_r = rect(x + 138.0, y + 9.0, x + 206.0, y + 37.0);
    draw_subtle_pill(c, pal, tgt_r, &tgt_lbl, hover == Some(HitAction::CycleTargetLang), pal.accent);
    zones.push(HitZone { rect: tgt_r, action: HitAction::CycleTargetLang });

    // 右侧：任意框打字即译开关
    let sw_r = rect(x + w - 50.0, y + 13.0, x + w - 14.0, y + 33.0);
    c.draw_switch(sw_r, cfg.input_translate.enabled, pal.accent, pal);
    zones.push(HitZone { rect: sw_r, action: HitAction::ToggleInputTranslateEnabled });
    let label_txt = format!("任意框打字即译 ({})", cfg.hotkeys.input_translate);
    c.draw_text(
        &label_txt,
        &c.font_small,
        rect(x + 218.0, y, sw_r.left - 10.0, y + 46.0),
        pal.text_secondary,
        ALIGN_RIGHT,
        VALIGN_CENTER,
    );

    // 2. 中部气泡对话区（最近 3 轮清晰呈现）
    let composer_h = 114.0;
    let composer_top = translate_composer_top(y + h + 32.0);
    let thread_top = y + 58.0;
    let thread_bottom = composer_top - 12.0;

    let mut ty = thread_top + 4.0;
    if turns.is_empty() {
        c.draw_text(
            "在下方输入文本按 Enter 翻译，或外部复制/截图后按 Alt+C 识别翻译",
            &c.font_small,
            rect(x, thread_top, x + w, thread_bottom),
            pal.text_muted,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
    }
    let visible_start = turns.len().saturating_sub(3);
    for (offset, (src, tgt)) in turns[visible_start..].iter().enumerate() {
        let real_idx = visible_start + offset;
        if ty + 84.0 > thread_bottom {
            break;
        }
        // 右侧：深墨原文气泡
        let src_w = (src.chars().count() as f32 * 13.5 + 32.0).clamp(80.0, w * 0.72);
        let src_b = rect(x + w - src_w, ty, x + w, ty + 36.0);
        c.fill_rounded_rect(src_b, 14.0, pal.source_bubble_bg);
        c.draw_text(
            src,
            &c.font_body,
            rect(src_b.left + 14.0, src_b.top, src_b.right - 14.0, src_b.bottom),
            rgb(0xFFFFFF),
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
        ty += 44.0;

        // 左侧：雪白译文气泡 + 一键复制按钮
        let tgt_w = (tgt.chars().count() as f32 * 9.5 + 36.0).clamp(110.0, w * 0.76);
        let tgt_b = rect(x, ty, x + tgt_w, ty + 38.0);
        draw_card(c, pal, tgt_b, 14.0);
        c.draw_text(
            tgt,
            &c.font_body,
            rect(tgt_b.left + 14.0, tgt_b.top, tgt_b.right - 14.0, tgt_b.bottom),
            pal.text_primary,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );

        let copy_r = rect(tgt_b.right + 8.0, ty + 5.0, tgt_b.right + 56.0, ty + 33.0);
        draw_outline_btn(
            c,
            pal,
            copy_r,
            "复制",
            hover == Some(HitAction::CopyTranslateTurn(real_idx)),
            false,
        );
        zones.push(HitZone {
            rect: copy_r,
            action: HitAction::CopyTranslateTurn(real_idx),
        });
        ty += 48.0;
    }

    if translating {
        c.draw_text(
            "正在翻译中...",
            &c.font_small,
            rect(x + 4.0, ty, x + 160.0, ty + 20.0),
            pal.accent,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
    }

    // 3. 底部悬浮输入卡片（内置原生多行 EDIT 控件 + 引擎切换 + 字数 + 发送圆钮）
    let comp_r = rect(x, composer_top, x + w, composer_top + composer_h);
    draw_card(c, pal, comp_r, 16.0);
    c.draw_line(
        x + 14.0,
        composer_top + 72.0,
        x + w - 14.0,
        composer_top + 72.0,
        1.0,
        pal.divider,
    );

    let eng_r = rect(x + 14.0, composer_top + 80.0, x + 132.0, composer_top + 106.0);
    let eng_txt = format!("{} ▾", engine_label(&cfg.translate_engine));
    draw_subtle_pill(
        c,
        pal,
        eng_r,
        &eng_txt,
        hover == Some(HitAction::CycleTranslateEngine),
        pal.text_secondary,
    );
    zones.push(HitZone {
        rect: eng_r,
        action: HitAction::CycleTranslateEngine,
    });
    if draft_len == 0 {
        c.draw_text(
            "上方输入文本，Enter 发送 · Shift+Enter 换行",
            &c.font_small,
            rect(eng_r.right + 8.0, composer_top + 80.0, x + w - 146.0, composer_top + 106.0),
            pal.text_muted,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
    }

    let send_r = rect(x + w - 42.0, composer_top + 79.0, x + w - 14.0, composer_top + 107.0);
    let can_send = draft_len > 0 && !translating;
    c.fill_rounded_rect(
        send_r,
        14.0,
        if can_send { pal.accent } else { pal.segment_track },
    );
    c.draw_text(
        "↑",
        &c.font_body_medium,
        send_r,
        if can_send { rgb(0xFFFFFF) } else { pal.text_muted },
        ALIGN_CENTER,
        VALIGN_CENTER,
    );
    zones.push(HitZone {
        rect: send_r,
        action: HitAction::SendTranslate,
    });

    c.draw_text(
        &format!("{draft_len} / 5000"),
        &c.font_mono,
        rect(x + w - 140.0, composer_top + 79.0, send_r.left - 12.0, composer_top + 107.0),
        pal.text_muted,
        ALIGN_RIGHT,
        VALIGN_CENTER,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_tab_search(
    c: &D2dCanvas,
    pal: &Palette,
    cfg: &AppConfig,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    cat: FileCategory,
    query: &str,
    hits: &[SearchHit],
    hover: Option<HitAction>,
    zones: &mut Vec<HitZone>,
) {
    // 1. 分类分段控制器 + 范围切换 + 聚焦浮窗按钮
    let cats = [
        (FileCategory::All, "全部"),
        (FileCategory::Doc, "文档"),
        (FileCategory::Image, "图片"),
        (FileCategory::Code, "代码"),
        (FileCategory::Video, "视频"),
        (FileCategory::Folder, "文件夹"),
    ];
    let seg_r = rect(x, y, x + 312.0, y + 32.0);
    c.fill_rounded_rect(seg_r, 9.0, pal.segment_track);
    let item_w = (seg_r.right - seg_r.left - 6.0) / cats.len() as f32;
    for (i, (fc, lbl)) in cats.iter().enumerate() {
        let r = rect(
            seg_r.left + 3.0 + i as f32 * item_w,
            seg_r.top + 3.0,
            seg_r.left + 3.0 + (i + 1) as f32 * item_w,
            seg_r.bottom - 3.0,
        );
        let active = cat == *fc;
        if active {
            c.fill_rounded_rect(r, 7.0, pal.segment_active);
        }
        c.draw_text(
            lbl,
            &c.font_small,
            r,
            if active { pal.text_primary } else { pal.text_secondary },
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        zones.push(HitZone {
            rect: r,
            action: HitAction::SetSearchCategory(*fc),
        });
    }

    let spot_r = rect(x + w - 134.0, y, x + w, y + 32.0);
    let spot_lbl = format!("聚焦浮窗 ({})", cfg.hotkeys.search);
    draw_outline_btn(
        c,
        pal,
        spot_r,
        &spot_lbl,
        hover == Some(HitAction::TriggerAction(HotkeyAction::Search)),
        false,
    );
    zones.push(HitZone {
        rect: spot_r,
        action: HitAction::TriggerAction(HotkeyAction::Search),
    });

    let mode_r = rect(spot_r.left - 118.0, y, spot_r.left - 8.0, y + 32.0);
    let mode_lbl = if cfg.quick_search.index_mode == "full_ntfs_mft" {
        "全盘极速搜索 ▾"
    } else {
        "仅常用目录 ▾"
    };
    draw_outline_btn(
        c,
        pal,
        mode_r,
        mode_lbl,
        hover == Some(HitAction::CycleSearchIndexMode),
        false,
    );
    zones.push(HitZone {
        rect: mode_r,
        action: HitAction::CycleSearchIndexMode,
    });

    // 2. 搜索输入框白卡（内置原生单行 EDIT 控件）
    let box_y = y + 44.0;
    let search_r = rect(x, box_y, x + w, box_y + 40.0);
    draw_card(c, pal, search_r, 10.0);
    draw_search_magnifier(c, x + 13.0, box_y + 13.0, pal.text_muted);

    if query.is_empty() {
        let h1 = rect(x + w - 114.0, box_y + 8.0, x + w - 62.0, box_y + 32.0);
        c.draw_text(
            "ext:pdf",
            &c.font_mono,
            h1,
            if hover == Some(HitAction::FillSearchHint(0)) {
                pal.accent
            } else {
                pal.text_muted
            },
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        zones.push(HitZone { rect: h1, action: HitAction::FillSearchHint(0) });

        let h2 = rect(x + w - 58.0, box_y + 8.0, x + w - 10.0, box_y + 32.0);
        c.draw_text(
            "ext:png",
            &c.font_mono,
            h2,
            if hover == Some(HitAction::FillSearchHint(1)) {
                pal.accent
            } else {
                pal.text_muted
            },
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        zones.push(HitZone { rect: h2, action: HitAction::FillSearchHint(1) });
    } else {
        let clr_r = rect(x + w - 34.0, box_y + 8.0, x + w - 10.0, box_y + 32.0);
        c.fill_rounded_rect(clr_r, 12.0, pal.segment_track);
        c.draw_text("×", &c.font_body, clr_r, pal.text_secondary, ALIGN_CENTER, VALIGN_CENTER);
        zones.push(HitZone { rect: clr_r, action: HitAction::ClearSearchQuery });
    }

    // 3. 分组白卡搜索结果列表
    let list_top = box_y + 52.0;
    let list_bottom = (y + h - 26.0).max(list_top + 120.0);
    let list_r = rect(x, list_top, x + w, list_bottom);
    draw_card(c, pal, list_r, 12.0);

    if hits.is_empty() {
        c.draw_text(
            "输入关键词或后缀（如 ext:pdf / ext:rs / folder:）实时检索本地文件索引",
            &c.font_small,
            list_r,
            pal.text_muted,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
    } else {
        let row_h = 44.0;
        let max_rows = ((list_bottom - list_top - 8.0) / row_h).floor() as usize;
        for (i, hit) in hits.iter().take(max_rows.max(1)).enumerate() {
            let ry = list_top + 4.0 + i as f32 * row_h;
            let rr = rect(x + 4.0, ry, x + w - 4.0, ry + row_h - 2.0);
            if i > 0 {
                c.draw_line(x + 14.0, ry, x + w - 14.0, ry, 1.0, pal.divider);
            }
            if hover == Some(HitAction::OpenSearchHit(i)) {
                c.fill_rounded_rect(rr, 8.0, pal.accent_soft_bg);
            }

            let tag_col = match hit.category {
                FileCategory::Code => pal.accent,
                FileCategory::Doc => pal.amber,
                FileCategory::Image => pal.sage,
                FileCategory::Video => pal.danger,
                FileCategory::Folder => rgb(0x32ADE6),
                _ => pal.text_muted,
            };
            let dot = rect(x + 16.0, ry + 16.0, x + 26.0, ry + 26.0);
            c.fill_rounded_rect(dot, 3.0, tag_col);

            c.draw_text(
                &hit.name,
                &c.font_body_medium,
                rect(x + 36.0, ry + 3.0, x + w - 128.0, ry + 22.0),
                pal.text_primary,
                ALIGN_LEFT,
                VALIGN_CENTER,
            );
            c.draw_text(
                &hit.path,
                &c.font_mono,
                rect(x + 36.0, ry + 22.0, x + w - 128.0, ry + 39.0),
                pal.text_muted,
                ALIGN_LEFT,
                VALIGN_CENTER,
            );

            // 点击行打开文件
            zones.push(HitZone {
                rect: rect(rr.left, rr.top, x + w - 122.0, rr.bottom),
                action: HitAction::OpenSearchHit(i),
            });

            // 右侧复制路径 & 打开目录
            let cp_r = rect(x + w - 114.0, ry + 8.0, x + w - 62.0, ry + 34.0);
            draw_outline_btn(c, pal, cp_r, "复制", hover == Some(HitAction::CopySearchHitPath(i)), false);
            zones.push(HitZone { rect: cp_r, action: HitAction::CopySearchHitPath(i) });

            let dir_r = rect(x + w - 56.0, ry + 8.0, x + w - 10.0, ry + 34.0);
            draw_outline_btn(c, pal, dir_r, "目录", hover == Some(HitAction::OpenSearchHitFolder(i)), false);
            zones.push(HitZone { rect: dir_r, action: HitAction::OpenSearchHitFolder(i) });
        }
    }

    c.draw_text(
        &format!(
            "点击直接打开 · 按 {} 随时在桌面呼出聚焦浮窗 · 共 {} 项",
            cfg.hotkeys.search,
            hits.len()
        ),
        &c.font_small,
        rect(x + 2.0, list_bottom + 6.0, x + w, list_bottom + 24.0),
        pal.text_muted,
        ALIGN_LEFT,
        VALIGN_CENTER,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_tab_history(
    c: &D2dCanvas,
    pal: &Palette,
    cfg: &AppConfig,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    filter: HistoryFilter,
    clips: &[crate::modules::clipboard::ring5::ClipEntry],
    thumbs: &HashMap<String, Option<ID2D1Bitmap>>,
    recordings: &[(String, String)],
    hover: Option<HitAction>,
    zones: &mut Vec<HitZone>,
) {
    // 1. 顶部分段过滤栏 + 剪切板保留条数选择
    let tabs = [
        (HistoryFilter::All, "全部"),
        (HistoryFilter::Clipboard, "剪切板"),
        (HistoryFilter::Screenshot, "截图"),
        (HistoryFilter::Record, "录屏"),
    ];
    let seg_r = rect(x, y, x + 260.0, y + 32.0);
    c.fill_rounded_rect(seg_r, 9.0, pal.segment_track);
    let tw = (seg_r.right - seg_r.left - 6.0) / tabs.len() as f32;
    for (i, (hf, lbl)) in tabs.iter().enumerate() {
        let r = rect(
            seg_r.left + 3.0 + i as f32 * tw,
            seg_r.top + 3.0,
            seg_r.left + 3.0 + (i + 1) as f32 * tw,
            seg_r.bottom - 3.0,
        );
        let active = filter == *hf;
        if active {
            c.fill_rounded_rect(r, 7.0, pal.segment_active);
        }
        c.draw_text(
            lbl,
            &c.font_small,
            r,
            if active { pal.text_primary } else { pal.text_secondary },
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        zones.push(HitZone { rect: r, action: HitAction::SetHistoryFilter(*hf) });
    }

    let cap_r = rect(x + w - 110.0, y, x + w, y + 32.0);
    draw_outline_btn(
        c,
        pal,
        cap_r,
        &format!("最近 {} 条 ▾", cfg.clipboard_capacity),
        hover == Some(HitAction::CycleClipboardCapacity),
        true,
    );
    zones.push(HitZone { rect: cap_r, action: HitAction::CycleClipboardCapacity });
    c.draw_text(
        "剪切板保留",
        &c.font_small,
        rect(cap_r.left - 82.0, y, cap_r.left - 8.0, y + 32.0),
        pal.text_secondary,
        ALIGN_RIGHT,
        VALIGN_CENTER,
    );

    // 2. 分组白卡历史列表
    let list_top = y + 44.0;
    let list_bottom = (y + h - 44.0).max(list_top + 140.0);
    let list_r = rect(x, list_top, x + w, list_bottom);
    draw_card(c, pal, list_r, 12.0);

    let filtered_clips: Vec<(usize, &crate::modules::clipboard::ring5::ClipEntry)> = clips
        .iter()
        .enumerate()
        .filter(|(_, e)| match filter {
            HistoryFilter::All | HistoryFilter::Clipboard => true,
            HistoryFilter::Screenshot => matches!(e.payload, ClipPayload::Image { .. }),
            HistoryFilter::Record => false,
        })
        .collect();
    let show_recs = matches!(filter, HistoryFilter::All | HistoryFilter::Record);
    let total_count = filtered_clips.len() + if show_recs { recordings.len() } else { 0 };

    if total_count == 0 {
        c.draw_text(
            "暂无历史记录 · 复制任意文本/截图或完成录屏后将自动收纳于此",
            &c.font_small,
            list_r,
            pal.text_muted,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
    } else {
        let row_h = 44.0;
        let max_rows = ((list_bottom - list_top - 8.0) / row_h).floor() as usize;
        let mut drawn = 0usize;

        for (real_idx, entry) in filtered_clips.iter().take(max_rows.max(1)) {
            let ry = list_top + 4.0 + drawn as f32 * row_h;
            if drawn > 0 {
                c.draw_line(x + 14.0, ry, x + w - 14.0, ry, 1.0, pal.divider);
            }
            let row_click_r = rect(x + 8.0, ry + 2.0, x + w - 156.0, ry + row_h - 2.0);
            if hover == Some(HitAction::PreviewHistoryClip(*real_idx)) {
                c.fill_rounded_rect(row_click_r, 8.0, pal.rail_item_hover_bg);
            }
            zones.push(HitZone {
                rect: row_click_r,
                action: HitAction::PreviewHistoryClip(*real_idx),
            });
            c.draw_text(
                &format!("{}", drawn + 1),
                &c.font_mono,
                rect(x + 12.0, ry, x + 34.0, ry + row_h),
                pal.text_muted,
                ALIGN_CENTER,
                VALIGN_CENTER,
            );

            let mut text_l = x + 40.0;
            if let ClipPayload::Color { argb, .. } = entry.payload {
                let sw = rect(text_l, ry + 14.0, text_l + 16.0, ry + 30.0);
                c.fill_rounded_rect(sw, 8.0, rgb(argb & 0x00FF_FFFF));
                c.stroke_rounded_rect(sw, 8.0, 1.0, pal.control_border);
                text_l += 24.0;
            } else if let ClipPayload::Image { cache_file, .. } = &entry.payload {
                let th_r = rect(text_l, ry + 8.0, text_l + 38.0, ry + 36.0);
                if let Some(Some(bmp)) = thumbs.get(cache_file) {
                    unsafe {
                        c.rt.DrawBitmap(
                            bmp,
                            Some(&th_r),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                } else {
                    c.fill_rounded_rect(th_r, 4.0, pal.control_bg);
                }
                c.stroke_rounded_rect(th_r, 4.0, 1.0, pal.control_border);
                text_l += 46.0;
            }
            let title = ClipboardRing5::display_title(entry);
            c.draw_text(
                &title,
                &c.font_body,
                rect(text_l, ry, x + w - 160.0, ry + row_h),
                pal.text_primary,
                ALIGN_LEFT,
                VALIGN_CENTER,
            );

            let cp_r = rect(x + w - 150.0, ry + 9.0, x + w - 102.0, ry + 35.0);
            draw_outline_btn(c, pal, cp_r, "复制", hover == Some(HitAction::CopyHistoryClip(*real_idx)), false);
            zones.push(HitZone { rect: cp_r, action: HitAction::CopyHistoryClip(*real_idx) });

            let pin_r = rect(x + w - 96.0, ry + 9.0, x + w - 52.0, ry + 35.0);
            let pin_lbl = if entry.pinned { "已顶" } else { "置顶" };
            if entry.pinned {
                c.fill_rounded_rect(pin_r, 7.0, pal.accent_soft_bg);
                c.draw_text(pin_lbl, &c.font_small, pin_r, pal.accent, ALIGN_CENTER, VALIGN_CENTER);
            } else {
                draw_outline_btn(c, pal, pin_r, pin_lbl, hover == Some(HitAction::TogglePinHistoryClip(*real_idx)), false);
            }
            zones.push(HitZone { rect: pin_r, action: HitAction::TogglePinHistoryClip(*real_idx) });

            let del_r = rect(x + w - 46.0, ry + 9.0, x + w - 12.0, ry + 35.0);
            let is_dh = hover == Some(HitAction::DeleteHistoryClip(*real_idx));
            c.draw_text(
                "删",
                &c.font_small,
                del_r,
                if is_dh { pal.danger } else { pal.text_muted },
                ALIGN_CENTER,
                VALIGN_CENTER,
            );
            zones.push(HitZone { rect: del_r, action: HitAction::DeleteHistoryClip(*real_idx) });

            drawn += 1;
        }

        if show_recs {
            for (ridx, (rec_title, _)) in recordings.iter().enumerate() {
                if drawn >= max_rows.max(1) {
                    break;
                }
                let ry = list_top + 4.0 + drawn as f32 * row_h;
                if drawn > 0 {
                    c.draw_line(x + 14.0, ry, x + w - 14.0, ry, 1.0, pal.divider);
                }
                c.draw_text(
                    rec_title,
                    &c.font_body,
                    rect(x + 20.0, ry, x + w - 130.0, ry + row_h),
                    pal.text_primary,
                    ALIGN_LEFT,
                    VALIGN_CENTER,
                );
                let op_r = rect(x + w - 120.0, ry + 9.0, x + w - 68.0, ry + 35.0);
                draw_outline_btn(c, pal, op_r, "打开", hover == Some(HitAction::OpenRecordingFile(ridx)), false);
                zones.push(HitZone { rect: op_r, action: HitAction::OpenRecordingFile(ridx) });
                let dir_r = rect(x + w - 62.0, ry + 9.0, x + w - 12.0, ry + 35.0);
                draw_outline_btn(c, pal, dir_r, "目录", hover == Some(HitAction::OpenRecordingFolder(ridx)), false);
                zones.push(HitZone { rect: dir_r, action: HitAction::OpenRecordingFolder(ridx) });
                drawn += 1;
            }
        }
    }

    // 3. 底部操作栏：打开历史目录 + 红色清空全部 + 计数
    let foot_y = list_bottom + 10.0;
    let open_r = rect(x, foot_y, x + 108.0, foot_y + 30.0);
    draw_outline_btn(c, pal, open_r, "打开历史目录", hover == Some(HitAction::OpenSaveDir), false);
    zones.push(HitZone { rect: open_r, action: HitAction::OpenSaveDir });

    let clr_r = rect(x + 116.0, foot_y, x + 196.0, foot_y + 30.0);
    c.fill_rounded_rect(clr_r, 8.0, pal.danger);
    c.draw_text("清空全部", &c.font_small, clr_r, rgb(0xFFFFFF), ALIGN_CENTER, VALIGN_CENTER);
    zones.push(HitZone { rect: clr_r, action: HitAction::ClearAllHistory });

    c.draw_text(
        "点击条目可预览（右键另存 / OCR）· ←→ 切分类",
        &c.font_small,
        rect(x + 206.0, foot_y, x + w - 90.0, foot_y + 30.0),
        pal.text_muted,
        ALIGN_LEFT,
        VALIGN_CENTER,
    );

    c.draw_text(
        &format!("共 {total_count} 条"),
        &c.font_mono,
        rect(x + w - 85.0, foot_y, x + w, foot_y + 30.0),
        pal.text_muted,
        ALIGN_RIGHT,
        VALIGN_CENTER,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_tab_eyecare(
    c: &D2dCanvas,
    pal: &Palette,
    cfg: &AppConfig,
    x: f32,
    y: f32,
    w: f32,
    sunset_offset: u32,
    hover: Option<HitAction>,
    zones: &mut Vec<HitZone>,
) -> Option<D2D_RECT_F> {
    // 卡片 1：防蓝光暖色滤镜 + 连续色温滑块 + 预设 + 夜间自动开启
    let card1 = rect(x, y, x + w, y + 158.0);
    draw_card(c, pal, card1, 12.0);

    let icon_bg = rect(x + 16.0, y + 16.0, x + 44.0, y + 44.0);
    c.fill_rounded_rect(icon_bg, 8.0, pal.amber_soft_bg);
    c.draw_text("☀", &c.font_body_medium, icon_bg, pal.amber, ALIGN_CENTER, VALIGN_CENTER);

    let base_k = if cfg.eye_care.blue_light_enabled {
        cfg.eye_care.color_temp_k
    } else {
        6500
    };
    let eff_k = base_k.saturating_sub(sunset_offset).max(2500);
    let badge_txt = if sunset_offset > 0 {
        format!("{eff_k}K 日落渐暖")
    } else if cfg.eye_care.blue_light_enabled {
        format!("{base_k}K")
    } else {
        "6500K 日间".to_string()
    };

    c.draw_text(
        "防蓝光暖色滤镜",
        &c.font_body_medium,
        rect(x + 54.0, y + 14.0, x + 168.0, y + 32.0),
        pal.text_primary,
        ALIGN_LEFT,
        VALIGN_CENTER,
    );
    c.draw_text(
        &badge_txt,
        &c.font_mono,
        rect(x + 172.0, y + 14.0, x + 310.0, y + 32.0),
        pal.amber,
        ALIGN_LEFT,
        VALIGN_CENTER,
    );
    c.draw_text(
        "拖动滑块实时调节硬件色温，修图软件/全屏游戏自动恢复原色",
        &c.font_small,
        rect(x + 54.0, y + 32.0, x + w - 70.0, y + 48.0),
        pal.text_muted,
        ALIGN_LEFT,
        VALIGN_CENTER,
    );

    let sw1 = rect(x + w - 54.0, y + 20.0, x + w - 16.0, y + 42.0);
    c.draw_switch(sw1, cfg.eye_care.blue_light_enabled, pal.amber, pal);
    zones.push(HitZone { rect: sw1, action: HitAction::ToggleBlueLight });

    // 连续色温滑块 (2700K - 6500K)
    let sy = y + 76.0;
    c.draw_text("更暖 2700K", &c.font_mono, rect(x + 16.0, sy - 9.0, x + 94.0, sy + 9.0), pal.text_muted, ALIGN_LEFT, VALIGN_CENTER);
    c.draw_text("标准 6500K", &c.font_mono, rect(x + w - 94.0, sy - 9.0, x + w - 16.0, sy + 9.0), pal.text_muted, ALIGN_RIGHT, VALIGN_CENTER);
    let track = rect(x + 100.0, sy - 2.5, x + w - 100.0, sy + 2.5);
    c.fill_rounded_rect(track, 2.5, pal.segment_track);
    let ratio = ((cfg.eye_care.color_temp_k.clamp(2700, 6500) - 2700) as f32) / (6500.0 - 2700.0);
    let kx = track.left + ratio * (track.right - track.left);
    c.fill_rounded_rect(rect(track.left, track.top, kx, track.bottom), 2.5, pal.amber);
    let knob = rect(kx - 8.5, sy - 8.5, kx + 8.5, sy + 8.5);
    c.fill_rounded_rect(knob, 8.5, rgb(0xFFFFFF));
    c.stroke_rounded_rect(knob, 8.5, 1.5, pal.amber);

    c.draw_line(x + 16.0, y + 106.0, x + w - 16.0, y + 106.0, 1.0, pal.divider);

    // 分段预设 + 夜间自动开启
    let presets = [(5000u32, "阅读 5000K"), (3800, "夜间 3800K"), (2800, "极暖 2800K")];
    let p_track = rect(x + 16.0, y + 116.0, x + 286.0, y + 146.0);
    c.fill_rounded_rect(p_track, 8.0, pal.segment_track);
    let pw = (p_track.right - p_track.left - 6.0) / 3.0;
    for (i, (k, lbl)) in presets.iter().enumerate() {
        let r = rect(p_track.left + 3.0 + i as f32 * pw, p_track.top + 3.0, p_track.left + 3.0 + (i + 1) as f32 * pw, p_track.bottom - 3.0);
        let active = cfg.eye_care.blue_light_enabled && cfg.eye_care.color_temp_k == *k;
        if active {
            c.fill_rounded_rect(r, 6.0, pal.segment_active);
        }
        c.draw_text(lbl, &c.font_small, r, if active { pal.text_primary } else { pal.text_secondary }, ALIGN_CENTER, VALIGN_CENTER);
        zones.push(HitZone { rect: r, action: HitAction::SetBlueLightPreset(*k) });
    }

    let sw_night = rect(x + w - 54.0, y + 120.0, x + w - 16.0, y + 142.0);
    c.draw_switch(sw_night, cfg.eye_care.night_schedule_enabled, pal.amber, pal);
    zones.push(HitZone { rect: sw_night, action: HitAction::ToggleNightSchedule });
    c.draw_text("夜间自动开启", &c.font_small, rect(sw_night.left - 92.0, y + 116.0, sw_night.left - 8.0, y + 146.0), pal.text_secondary, ALIGN_RIGHT, VALIGN_CENTER);

    // 卡片 2：日落式无打扰护眼 + 20-20-20 规则分组白卡
    let c2_top = y + 172.0;
    let card2 = rect(x, c2_top, x + w, c2_top + 228.0);
    draw_card(c, pal, card2, 12.0);

    // 行 1：日落式无打扰护眼 (66 DIP)
    let r1_y = c2_top;
    let sun_ico = rect(x + 16.0, r1_y + 16.0, x + 44.0, r1_y + 44.0);
    c.fill_rounded_rect(sun_ico, 8.0, pal.amber_soft_bg);
    c.draw_text("◐", &c.font_body_medium, sun_ico, pal.amber, ALIGN_CENTER, VALIGN_CENTER);
    c.draw_text("日落式无打扰护眼", &c.font_body_medium, rect(x + 54.0, r1_y + 12.0, x + 280.0, r1_y + 30.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    c.draw_text(
        &format!("休息前最后 {} 分钟悄悄把屏幕调暖，不突然弹窗打断思路", cfg.eye_care.sunset_lead_min),
        &c.font_small,
        rect(x + 54.0, r1_y + 32.0, x + w - 160.0, r1_y + 52.0),
        pal.text_muted,
        ALIGN_LEFT,
        VALIGN_CENTER,
    );
    let sw_sun = rect(x + w - 54.0, r1_y + 22.0, x + w - 16.0, r1_y + 44.0);
    c.draw_switch(sw_sun, cfg.eye_care.sunset_cue_enabled, pal.amber, pal);
    zones.push(HitZone { rect: sw_sun, action: HitAction::ToggleSunsetCue });
    let lead_r = rect(sw_sun.left - 96.0, r1_y + 19.0, sw_sun.left - 10.0, r1_y + 47.0);
    draw_outline_btn(c, pal, lead_r, &format!("提前 {} 分 ▾", cfg.eye_care.sunset_lead_min), hover == Some(HitAction::CycleSunsetLeadMin), true);
    zones.push(HitZone { rect: lead_r, action: HitAction::CycleSunsetLeadMin });

    // 行 2：启用 20-20-20 远眺提醒 (54 DIP)
    let r2_y = r1_y + 66.0;
    c.draw_line(x + 16.0, r2_y, x + w - 16.0, r2_y, 1.0, pal.divider);
    c.draw_text("启用 20-20-20 远眺休息提醒", &c.font_body, rect(x + 16.0, r2_y, x + 320.0, r2_y + 54.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    let sw_eye = rect(x + w - 54.0, r2_y + 16.0, x + w - 16.0, r2_y + 38.0);
    c.draw_switch(sw_eye, cfg.eye_care.enabled, pal.sage, pal);
    zones.push(HitZone { rect: sw_eye, action: HitAction::ToggleEyeCareEnabled });

    // 行 3：用眼 / 休息 / 离开自动重置 (54 DIP)
    let r3_y = r2_y + 54.0;
    c.draw_line(x + 16.0, r3_y, x + w - 16.0, r3_y, 1.0, pal.divider);
    c.draw_text("休息节奏（点击可切换）", &c.font_body, rect(x + 16.0, r3_y, x + 230.0, r3_y + 54.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);

    let b3 = rect(x + w - 112.0, r3_y + 13.0, x + w - 16.0, r3_y + 41.0);
    draw_outline_btn(c, pal, b3, &format!("空闲{}分 ▾", cfg.eye_care.idle_reset_min), hover == Some(HitAction::CycleIdleReset), true);
    zones.push(HitZone { rect: b3, action: HitAction::CycleIdleReset });

    let b2 = rect(b3.left - 84.0, r3_y + 13.0, b3.left - 8.0, r3_y + 41.0);
    draw_outline_btn(c, pal, b2, &format!("休{}秒 ▾", cfg.eye_care.rest_duration_sec), hover == Some(HitAction::CycleRestDuration), true);
    zones.push(HitZone { rect: b2, action: HitAction::CycleRestDuration });

    let b1 = rect(b2.left - 86.0, r3_y + 13.0, b2.left - 8.0, r3_y + 41.0);
    draw_outline_btn(c, pal, b1, &format!("每{}分 ▾", cfg.eye_care.work_interval_min), hover == Some(HitAction::CycleWorkInterval), true);
    zones.push(HitZone { rect: b1, action: HitAction::CycleWorkInterval });

    // 行 4：预告卡位置与全屏免打扰 (54 DIP)
    let r4_y = r3_y + 54.0;
    c.draw_line(x + 16.0, r4_y, x + w - 16.0, r4_y, 1.0, pal.divider);
    c.draw_text("预告卡位置", &c.font_body, rect(x + 16.0, r4_y, x + 180.0, r4_y + 54.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    let sw_dnd = rect(x + w - 54.0, r4_y + 16.0, x + w - 16.0, r4_y + 38.0);
    c.draw_switch(sw_dnd, cfg.eye_care.fullscreen_dnd, pal.sage, pal);
    zones.push(HitZone { rect: sw_dnd, action: HitAction::ToggleFullscreenDnd });
    c.draw_text(
        "全屏/游戏免打扰",
        &c.font_small,
        rect(sw_dnd.left - 112.0, r4_y, sw_dnd.left - 8.0, r4_y + 54.0),
        pal.text_secondary,
        ALIGN_RIGHT,
        VALIGN_CENTER,
    );
    let pos_r = rect(sw_dnd.left - 198.0, r4_y + 13.0, sw_dnd.left - 120.0, r4_y + 41.0);
    let pos_lbl = if cfg.eye_care.corner_position == "top-right" { "右上角 ▾" } else { "右下角 ▾" };
    draw_outline_btn(c, pal, pos_r, pos_lbl, hover == Some(HitAction::CycleCornerPos), false);
    zones.push(HitZone { rect: pos_r, action: HitAction::CycleCornerPos });

    Some(track)
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn draw_tab_features(
    c: &D2dCanvas,
    pal: &Palette,
    cfg: &AppConfig,
    x: f32,
    y: f32,
    w: f32,
    update_checking: bool,
    update_result: Option<&Result<ReleaseInfo, String>>,
    hover: Option<HitAction>,
    zones: &mut Vec<HitZone>,
) {
    let card = rect(x, y, x + w, y + 368.0);
    draw_card(c, pal, card, 12.0);

    // 行 1：剪切板保留条数 (68 DIP)
    c.draw_text("剪切板保留条数", &c.font_body_medium, rect(x + 16.0, y + 12.0, x + 240.0, y + 30.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    c.draw_text("按住 Ctrl 连按 V 切换最近记录，置顶记录不会被挤掉", &c.font_small, rect(x + 16.0, y + 32.0, x + w - 310.0, y + 52.0), pal.text_muted, ALIGN_LEFT, VALIGN_CENTER);

    let plus_r = rect(x + w - 40.0, y + 19.0, x + w - 16.0, y + 47.0);
    let val_r = rect(plus_r.left - 36.0, y + 19.0, plus_r.left - 2.0, y + 47.0);
    let minus_r = rect(val_r.left - 26.0, y + 19.0, val_r.left - 2.0, y + 47.0);
    draw_outline_btn(c, pal, minus_r, "-", hover == Some(HitAction::AdjustClipboardCapacity(-1)), true);
    c.draw_text(&cfg.clipboard_capacity.to_string(), &c.font_mono, val_r, pal.text_primary, ALIGN_CENTER, VALIGN_CENTER);
    draw_outline_btn(c, pal, plus_r, "+", hover == Some(HitAction::AdjustClipboardCapacity(1)), true);
    zones.push(HitZone { rect: minus_r, action: HitAction::AdjustClipboardCapacity(-1) });
    zones.push(HitZone { rect: plus_r, action: HitAction::AdjustClipboardCapacity(1) });

    let seg = rect(minus_r.left - 196.0, y + 19.0, minus_r.left - 10.0, y + 47.0);
    c.fill_rounded_rect(seg, 8.0, pal.segment_track);
    let presets = [5u32, 10, 15, 20];
    let pw = (seg.right - seg.left - 6.0) / 4.0;
    for (i, &p) in presets.iter().enumerate() {
        let r = rect(seg.left + 3.0 + i as f32 * pw, seg.top + 3.0, seg.left + 3.0 + (i + 1) as f32 * pw, seg.bottom - 3.0);
        if cfg.clipboard_capacity == p {
            c.fill_rounded_rect(r, 6.0, pal.segment_active);
        }
        c.draw_text(&format!("{p}条"), &c.font_mono, r, if cfg.clipboard_capacity == p { pal.text_primary } else { pal.text_secondary }, ALIGN_CENTER, VALIGN_CENTER);
        zones.push(HitZone { rect: r, action: HitAction::SetClipboardCapacityPreset(p) });
    }

    // 行 2：录屏保存格式 (64 DIP)
    let r2 = y + 68.0;
    c.draw_line(x + 16.0, r2, x + w - 16.0, r2, 1.0, pal.divider);
    c.draw_text("录屏保存格式", &c.font_body_medium, rect(x + 16.0, r2 + 12.0, x + 220.0, r2 + 30.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    c.draw_text("MP4 适合高清录制，GIF 适合聊天直接发送", &c.font_small, rect(x + 16.0, r2 + 32.0, x + 360.0, r2 + 50.0), pal.text_muted, ALIGN_LEFT, VALIGN_CENTER);
    let fmt_seg = rect(x + w - 124.0, r2 + 18.0, x + w - 16.0, r2 + 46.0);
    c.fill_rounded_rect(fmt_seg, 8.0, pal.segment_track);
    let mp4_r = rect(fmt_seg.left + 3.0, fmt_seg.top + 3.0, fmt_seg.left + 53.0, fmt_seg.bottom - 3.0);
    let gif_r = rect(fmt_seg.left + 55.0, fmt_seg.top + 3.0, fmt_seg.right - 3.0, fmt_seg.bottom - 3.0);
    let is_mp4 = cfg.features.record_format != "GIF";
    if is_mp4 { c.fill_rounded_rect(mp4_r, 6.0, pal.segment_active); } else { c.fill_rounded_rect(gif_r, 6.0, pal.segment_active); }
    c.draw_text("MP4", &c.font_mono, mp4_r, if is_mp4 { pal.text_primary } else { pal.text_secondary }, ALIGN_CENTER, VALIGN_CENTER);
    c.draw_text("GIF", &c.font_mono, gif_r, if !is_mp4 { pal.text_primary } else { pal.text_secondary }, ALIGN_CENTER, VALIGN_CENTER);
    zones.push(HitZone { rect: mp4_r, action: HitAction::SetRecordFormatMp4 });
    zones.push(HitZone { rect: gif_r, action: HitAction::SetRecordFormatGif });

    // 行 3：双击选区直接复制 (58 DIP)
    let r3 = r2 + 64.0;
    c.draw_line(x + 16.0, r3, x + w - 16.0, r3, 1.0, pal.divider);
    c.draw_text("截图后双击选区直接复制并退出", &c.font_body, rect(x + 16.0, r3, x + 380.0, r3 + 58.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    let sw3 = rect(x + w - 54.0, r3 + 18.0, x + w - 16.0, r3 + 40.0);
    c.draw_switch(sw3, cfg.features.double_click_copy, pal.sage, pal);
    zones.push(HitZone { rect: sw3, action: HitAction::ToggleDoubleClickCopy });

    // 行 4：录屏辅助（每个开关紧贴清晰短标签，绝不盲猜）
    let r4 = r3 + 58.0;
    c.draw_line(x + 16.0, r4, x + w - 16.0, r4, 1.0, pal.divider);
    c.draw_text("录屏辅助", &c.font_body, rect(x + 16.0, r4, x + 160.0, r4 + 58.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    let sw4b = rect(x + w - 54.0, r4 + 18.0, x + w - 16.0, r4 + 40.0);
    c.draw_text("点击波纹", &c.font_small, rect(sw4b.left - 66.0, r4, sw4b.left - 8.0, r4 + 58.0), pal.text_secondary, ALIGN_RIGHT, VALIGN_CENTER);
    let sw4a = rect(sw4b.left - 118.0, r4 + 18.0, sw4b.left - 80.0, r4 + 40.0);
    c.draw_text("录制电脑声音", &c.font_small, rect(sw4a.left - 96.0, r4, sw4a.left - 8.0, r4 + 58.0), pal.text_secondary, ALIGN_RIGHT, VALIGN_CENTER);
    c.draw_switch(sw4a, cfg.features.record_system_audio, pal.sage, pal);
    c.draw_switch(sw4b, cfg.features.record_ripple, pal.sage, pal);
    zones.push(HitZone { rect: sw4a, action: HitAction::ToggleRecordSystemAudio });
    zones.push(HitZone { rect: sw4b, action: HitAction::ToggleRecordRipple });

    // 行 5：快捷手势（明确区分两个开关）
    let r5 = r4 + 58.0;
    c.draw_line(x + 16.0, r5, x + w - 16.0, r5, 1.0, pal.divider);
    c.draw_text("快捷手势", &c.font_body, rect(x + 16.0, r5, x + 150.0, r5 + 58.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    let sw5b = rect(x + w - 54.0, r5 + 18.0, x + w - 16.0, r5 + 40.0);
    c.draw_text("连按3次空格翻译", &c.font_small, rect(sw5b.left - 112.0, r5, sw5b.left - 8.0, r5 + 58.0), pal.text_secondary, ALIGN_RIGHT, VALIGN_CENTER);
    let sw5a = rect(sw5b.left - 164.0, r5 + 18.0, sw5b.left - 126.0, r5 + 40.0);
    c.draw_text("Ctrl+V 连按换条", &c.font_small, rect(sw5a.left - 118.0, r5, sw5a.left - 8.0, r5 + 58.0), pal.text_secondary, ALIGN_RIGHT, VALIGN_CENTER);
    c.draw_switch(sw5a, cfg.features.ctrl_v_cycle_enabled, pal.sage, pal);
    c.draw_switch(sw5b, cfg.input_translate.triple_space_trigger, pal.sage, pal);
    zones.push(HitZone { rect: sw5a, action: HitAction::ToggleCtrlVCycle });
    zones.push(HitZone { rect: sw5b, action: HitAction::ToggleTripleSpaceTranslate });

    // 行 6：启动与便携（明确区分两个开关）
    let r6 = r5 + 58.0;
    c.draw_line(x + 16.0, r6, x + w - 16.0, r6, 1.0, pal.divider);
    c.draw_text("启动与存储", &c.font_body, rect(x + 16.0, r6, x + 150.0, r6 + 62.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    let sw6b = rect(x + w - 54.0, r6 + 20.0, x + w - 16.0, r6 + 42.0);
    c.draw_text("单目录便携", &c.font_small, rect(sw6b.left - 80.0, r6, sw6b.left - 8.0, r6 + 62.0), pal.text_secondary, ALIGN_RIGHT, VALIGN_CENTER);
    let sw6a = rect(sw6b.left - 132.0, r6 + 20.0, sw6b.left - 94.0, r6 + 42.0);
    c.draw_text("开机静默自启", &c.font_small, rect(sw6a.left - 96.0, r6, sw6a.left - 8.0, r6 + 62.0), pal.text_secondary, ALIGN_RIGHT, VALIGN_CENTER);
    c.draw_switch(sw6a, cfg.launch_at_startup, pal.sage, pal);
    c.draw_switch(sw6b, cfg.portable_mode, pal.sage, pal);
    zones.push(HitZone { rect: sw6a, action: HitAction::ToggleLaunchAtStartup });
    zones.push(HitZone { rect: sw6b, action: HitAction::TogglePortableMode });

    // 卡片 2：软件版本与在线检查更新（展示 Release Notes + 一键跳转浏览器下载）
    let u_y = y + 382.0;
    let u_h = 146.0;
    let u_card = rect(x, u_y, x + w, u_y + u_h);
    draw_card(c, pal, u_card, 12.0);

    c.draw_text(
        &format!("软件版本与更新 · v{}", updater::CURRENT_VERSION),
        &c.font_body_medium,
        rect(x + 16.0, u_y + 12.0, x + 290.0, u_y + 32.0),
        pal.text_primary,
        ALIGN_LEFT,
        VALIGN_CENTER,
    );

    // 状态摘要与更新说明
    let (status_txt, status_col, notes_txt, has_update) = if update_checking {
        (
            "正在连接 GitHub Releases...".to_string(),
            pal.accent,
            "正在获取最新版本与更新说明，请稍候...".to_string(),
            false,
        )
    } else {
        match update_result {
            None => (
                "点击右侧按钮检查 GitHub 最新版本".to_string(),
                pal.text_muted,
                "支持查看最新 Release 更新说明，并一键跳转浏览器下载便携版安装包。".to_string(),
                false,
            ),
            Some(Ok(info)) if info.has_update => {
                let date_part = if info.published_date.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", info.published_date)
                };
                (
                    format!("发现新版本 v{}{}", info.latest_version, date_part),
                    pal.accent,
                    info.notes.clone(),
                    true,
                )
            }
            Some(Ok(info)) => {
                let date_part = if info.published_date.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", info.published_date)
                };
                (
                    format!("已是最新版本 (v{}{})", info.latest_version, date_part),
                    pal.sage,
                    info.notes.clone(),
                    false,
                )
            }
            Some(Err(err)) => (
                format!("检查失败：{err}"),
                rgb(0xDC2626),
                "若当前网络无法直连 GitHub，可直接点击「前往下载」在浏览器中打开 Releases 页面。".to_string(),
                false,
            ),
        }
    };

    c.draw_text(
        &status_txt,
        &c.font_small,
        rect(x + 16.0, u_y + 32.0, x + w - 220.0, u_y + 50.0),
        status_col,
        ALIGN_LEFT,
        VALIGN_CENTER,
    );

    // 右上角两个操作按钮：前往下载 + 检查更新
    let dl_btn = rect(x + w - 104.0, u_y + 14.0, x + w - 16.0, u_y + 44.0);
    let dl_hover = hover == Some(HitAction::OpenUpdateDownload);
    if has_update {
        c.fill_rounded_rect(
            dl_btn,
            8.0,
            if dl_hover { pal.accent_hover } else { pal.accent },
        );
        c.draw_text(
            "前往下载",
            &c.font_small,
            dl_btn,
            rgb(0xFFFFFF),
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
    } else {
        draw_outline_btn(c, pal, dl_btn, "前往下载", dl_hover, false);
    }
    zones.push(HitZone {
        rect: dl_btn,
        action: HitAction::OpenUpdateDownload,
    });

    let chk_btn = rect(dl_btn.left - 96.0, u_y + 14.0, dl_btn.left - 8.0, u_y + 44.0);
    let chk_hover = hover == Some(HitAction::CheckForUpdate);
    let chk_lbl = if update_checking { "检查中..." } else { "检查更新" };
    draw_outline_btn(c, pal, chk_btn, chk_lbl, chk_hover && !update_checking, false);
    zones.push(HitZone {
        rect: chk_btn,
        action: HitAction::CheckForUpdate,
    });

    // 下方更新说明展示盒
    let notes_box = rect(x + 16.0, u_y + 56.0, x + w - 16.0, u_y + u_h - 14.0);
    c.fill_rounded_rect(notes_box, 8.0, pal.segment_track);
    c.draw_text(
        &notes_txt,
        &c.font_small,
        rect(
            notes_box.left + 12.0,
            notes_box.top + 8.0,
            notes_box.right - 12.0,
            notes_box.bottom - 8.0,
        ),
        pal.text_secondary,
        ALIGN_LEFT,
        VALIGN_TOP,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_tab_hotkeys(
    c: &D2dCanvas,
    pal: &Palette,
    cfg: &AppConfig,
    x: f32,
    y: f32,
    w: f32,
    recording: Option<HotkeySlot>,
    hover: Option<HitAction>,
    zones: &mut Vec<HitZone>,
) {
    let rows = [
        (HotkeySlot::Screenshot, "区域截图 / 贴图", "支持 F1–F12 或任意组合键", cfg.hotkeys.screenshot.as_str()),
        (HotkeySlot::Record, "屏幕录制 (MP4 / GIF)", "启动录屏胶囊与点击波纹特效", cfg.hotkeys.record.as_str()),
        (HotkeySlot::Search, "快速找文件", "呼出桌面居中搜索浮窗", cfg.hotkeys.search.as_str()),
        (HotkeySlot::Translate, "快捷翻译 / OCR", "呼出翻译或划屏离线 OCR 识别", cfg.hotkeys.translate.as_str()),
        (HotkeySlot::InputTranslate, "输入框打中文直接译", "微信/浏览器打完中文按热键原地变外语", cfg.hotkeys.input_translate.as_str()),
        (HotkeySlot::Clipboard, "剪切板队列", "默认保留 Ctrl+V 习惯连按原地换条", cfg.hotkeys.clipboard.as_str()),
    ];

    let row_h = 60.0;
    let card = rect(x, y, x + w, y + row_h * rows.len() as f32);
    draw_card(c, pal, card, 12.0);

    for (i, (slot, title, hint, val)) in rows.iter().enumerate() {
        let ry = y + i as f32 * row_h;
        if i > 0 {
            c.draw_line(x + 16.0, ry, x + w - 16.0, ry, 1.0, pal.divider);
        }
        c.draw_text(title, &c.font_body_medium, rect(x + 16.0, ry + 11.0, x + 320.0, ry + 29.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
        c.draw_text(hint, &c.font_small, rect(x + 16.0, ry + 31.0, x + 360.0, ry + 49.0), pal.text_muted, ALIGN_LEFT, VALIGN_CENTER);

        let is_rec = recording == Some(*slot);
        let rst_r = rect(x + w - 42.0, ry + 16.0, x + w - 14.0, ry + 44.0);
        let is_rh = hover == Some(HitAction::ResetSingleHotkey(*slot));
        c.draw_text(
            "↺",
            &c.font_body_medium,
            rst_r,
            if is_rh { pal.accent } else { pal.text_muted },
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        zones.push(HitZone { rect: rst_r, action: HitAction::ResetSingleHotkey(*slot) });

        let key_r = rect(rst_r.left - 168.0, ry + 15.0, rst_r.left - 8.0, ry + 45.0);
        let is_kh = hover == Some(HitAction::StartRecordHotkey(*slot));
        if is_rec {
            c.fill_rounded_rect(key_r, 8.0, pal.accent_soft_bg);
            c.stroke_rounded_rect(key_r, 8.0, 1.5, pal.accent);
            c.draw_text("请按下新快捷键...", &c.font_mono, key_r, pal.accent, ALIGN_CENTER, VALIGN_CENTER);
        } else {
            c.fill_rounded_rect(key_r, 8.0, pal.control_bg);
            c.stroke_rounded_rect(key_r, 8.0, 1.0, if is_kh { pal.accent } else { pal.control_border });
            c.draw_text(val, &c.font_mono, key_r, pal.text_primary, ALIGN_CENTER, VALIGN_CENTER);
        }
        zones.push(HitZone { rect: key_r, action: HitAction::StartRecordHotkey(*slot) });
    }

    c.draw_text(
        "点击任意按键框后直接按下键盘组合键即可修改，自动检测冲突，按 Esc 取消。",
        &c.font_small,
        rect(x + 4.0, card.bottom + 12.0, x + w, card.bottom + 32.0),
        pal.text_muted,
        ALIGN_LEFT,
        VALIGN_CENTER,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_tab_appearance(
    c: &D2dCanvas,
    pal: &Palette,
    cfg: &AppConfig,
    x: f32,
    y: f32,
    w: f32,
    hover: Option<HitAction>,
    zones: &mut Vec<HitZone>,
) {
    // 卡片 1：4 套迷你两栏主题可视化预览卡（浅色 / 深色 / 自动 / 暖光护眼）
    let card1 = rect(x, y, x + w, y + 132.0);
    draw_card(c, pal, card1, 12.0);
    c.draw_text("外观模式", &c.font_body_medium, rect(x + 16.0, y + 12.0, x + 160.0, y + 32.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);

    let gap = 12.0;
    let cw4 = (w - 32.0 - gap * 3.0) / 4.0;
    let modes = [
        ("浅色", HitAction::SetThemeLight, cfg.theme == "light" && !cfg.eye_care.blue_light_enabled, rgb(0xF2F2F4), rgb(0xFFFFFF), rgb(0x2558B8)),
        ("深色", HitAction::SetThemeDark, cfg.theme == "dark" && !cfg.eye_care.blue_light_enabled, rgb(0x18181B), rgb(0x25252A), rgb(0x689BF2)),
        ("自动", HitAction::SetThemeSystem, cfg.theme == "system" && !cfg.eye_care.blue_light_enabled, rgb(0xE8E8EC), rgb(0x1E1E22), rgb(0x2558B8)),
        ("暖光护眼", HitAction::SetThemeWarmEye, cfg.eye_care.blue_light_enabled, rgb(0xFFF3DB), rgb(0xFFFBF2), rgb(0xF59E0B)),
    ];
    for (i, (lbl, act, sel, left_bg, right_bg, dot_col)) in modes.iter().enumerate() {
        let bx = x + 16.0 + i as f32 * (cw4 + gap);
        let pr = rect(bx, y + 40.0, bx + cw4, y + 98.0);
        let is_h = hover == Some(*act);
        // 迷你两栏窗体预览
        c.fill_rounded_rect(pr, 10.0, *left_bg);
        let r_pane = rect(pr.left + cw4 * 0.34, pr.top + 5.0, pr.right - 5.0, pr.bottom - 5.0);
        c.fill_rounded_rect(r_pane, 6.0, *right_bg);
        // 左侧迷你标识点（非 Mac 红黄绿）
        c.fill_rounded_rect(rect(pr.left + 8.0, pr.top + 10.0, pr.left + 18.0, pr.top + 20.0), 3.0, *dot_col);
        c.fill_rounded_rect(rect(r_pane.left + 8.0, r_pane.top + 10.0, r_pane.right - 14.0, r_pane.top + 15.0), 2.5, rgba(0x8C95A4, 0.35));
        c.fill_rounded_rect(rect(r_pane.left + 8.0, r_pane.top + 20.0, r_pane.right - 26.0, r_pane.top + 25.0), 2.5, rgba(0x8C95A4, 0.22));
        c.stroke_rounded_rect(pr, 10.0, if *sel { 2.2 } else { 1.0 }, if *sel || is_h { pal.accent } else { pal.card_border });

        c.draw_text(
            lbl,
            &c.font_small,
            rect(bx, y + 102.0, bx + cw4, y + 122.0),
            if *sel { pal.accent } else { pal.text_secondary },
            ALIGN_CENTER,
            VALIGN_CENTER,
        );
        zones.push(HitZone { rect: rect(bx, y + 40.0, bx + cw4, y + 122.0), action: *act });
    }

    // 卡片 2：截图工具栏矢量图标按钮自定义（100% 还原纯图标排布 + 悬停名称提示）
    let c2_y = y + 146.0;
    let has_hidden = !cfg.toolbar.hidden_ids.is_empty();
    let c2_h = if has_hidden { 134.0 } else { 96.0 };
    let card2 = rect(x, c2_y, x + w, c2_y + c2_h);
    draw_card(c, pal, card2, 12.0);
    c.draw_text(
        "截图工具栏按钮（点击图标可隐藏或恢复）",
        &c.font_body_medium,
        rect(x + 16.0, c2_y + 12.0, x + w - 180.0, c2_y + 30.0),
        pal.text_primary,
        ALIGN_LEFT,
        VALIGN_CENTER,
    );

    if let Some(HitAction::ToggleToolbarTool(hidx)) = hover {
        if let Some(&(id, lbl)) = TOOLBAR_CUSTOM_ITEMS.get(hidx) {
            let is_hid = cfg.toolbar.hidden_ids.iter().any(|h| h == id);
            let tip = if is_hid {
                format!("点击恢复「{lbl}」")
            } else {
                format!("{lbl} · 点击隐藏")
            };
            c.draw_text(
                &tip,
                &c.font_small,
                rect(x + w - 175.0, c2_y + 12.0, x + w - 16.0, c2_y + 30.0),
                pal.accent,
                ALIGN_RIGHT,
                VALIGN_CENTER,
            );
        }
    }

    let btn_sz = match cfg.toolbar.size.as_str() {
        "sm" => 26.0,
        "lg" => 31.0,
        _ => 28.0,
    };
    let mut tx = x + 16.0;
    let ty = c2_y + 44.0;

    // 绘制可见自定义工具图标（带分组竖线：0..=6 标注 | 7 撤销 | 8..=11 导出）
    let mut last_group = 0u8;
    let mut any_drawn = false;
    for (idx, &(id, _)) in TOOLBAR_CUSTOM_ITEMS.iter().enumerate() {
        if cfg.toolbar.hidden_ids.iter().any(|h| h == id) {
            continue;
        }
        let grp = if idx <= 6 { 0 } else if idx == 7 { 1 } else { 2 };
        if any_drawn && grp != last_group {
            c.draw_line(tx + 2.0, ty + 6.0, tx + 2.0, ty + btn_sz - 6.0, 1.0, pal.divider);
            tx += 9.0;
        }
        last_group = grp;
        any_drawn = true;

        let br = rect(tx, ty, tx + btn_sz, ty + btn_sz);
        let is_h = hover == Some(HitAction::ToggleToolbarTool(idx));
        c.fill_rounded_rect(br, 9.0, pal.control_bg);
        c.stroke_rounded_rect(
            br,
            9.0,
            1.0,
            if is_h { pal.accent } else { pal.control_border },
        );
        crate::modules::capture::draw_capture_tool_icon(
            c,
            id,
            br,
            if is_h { pal.accent } else { pal.text_primary },
        );
        zones.push(HitZone {
            rect: br,
            action: HitAction::ToggleToolbarTool(idx),
        });
        tx = br.right + 4.0;
    }

    // 末尾锁定核心项：取消 × (红) & 确认复制 ✓ (翠绿/蓝)
    if any_drawn {
        c.draw_line(tx + 2.0, ty + 6.0, tx + 2.0, ty + btn_sz - 6.0, 1.0, pal.divider);
        tx += 7.0;
    }
    let cancel_r = rect(tx, ty, tx + btn_sz, ty + btn_sz);
    c.fill_rounded_rect(cancel_r, 9.0, rgba(0xEF4444, 0.10));
    c.stroke_rounded_rect(cancel_r, 9.0, 1.0, rgba(0xEF4444, 0.30));
    crate::modules::capture::draw_capture_tool_icon(c, "cancel", cancel_r, rgb(0xEF4444));
    tx = cancel_r.right + 4.0;

    let ok_col = if cfg.toolbar.style != "prism" { rgb(0x07C160) } else { pal.accent };
    let ok_r = rect(tx, ty, tx + btn_sz, ty + btn_sz);
    c.fill_rounded_rect(ok_r, 9.0, ok_col);
    crate::modules::capture::draw_capture_tool_icon(c, "confirm", ok_r, rgb(0xFFFFFF));

    if has_hidden {
        let hy = c2_y + c2_h - 38.0;
        c.draw_line(x + 16.0, hy - 6.0, x + w - 16.0, hy - 6.0, 1.0, pal.divider);
        c.draw_text(
            "已隐藏：",
            &c.font_small,
            rect(x + 16.0, hy, x + 68.0, hy + 28.0),
            pal.text_muted,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );
        let mut hx = x + 70.0;
        for (idx, &(id, lbl)) in TOOLBAR_CUSTOM_ITEMS.iter().enumerate() {
            if !cfg.toolbar.hidden_ids.iter().any(|h| h == id) {
                continue;
            }
            let hr = rect(hx, hy, hx + 68.0, hy + 28.0);
            if hr.right > x + w - 14.0 {
                break;
            }
            let is_h = hover == Some(HitAction::ToggleToolbarTool(idx));
            c.stroke_rounded_rect(
                hr,
                7.0,
                1.0,
                if is_h { pal.accent } else { pal.control_border },
            );
            crate::modules::capture::draw_capture_tool_icon(
                c,
                id,
                rect(hr.left + 4.0, hr.top + 3.0, hr.left + 24.0, hr.bottom - 3.0),
                if is_h { pal.accent } else { pal.text_secondary },
            );
            c.draw_text(
                lbl,
                &c.font_small,
                rect(hr.left + 24.0, hr.top, hr.right - 4.0, hr.bottom),
                if is_h { pal.accent } else { pal.text_secondary },
                ALIGN_LEFT,
                VALIGN_CENTER,
            );
            zones.push(HitZone {
                rect: hr,
                action: HitAction::ToggleToolbarTool(idx),
            });
            hx = hr.right + 6.0;
        }
    }

    // 卡片 3：工具栏尺寸 & 对齐方式 & 选框风格
    let c3_y = c2_y + c2_h + 14.0;
    let card3 = rect(x, c3_y, x + w, c3_y + 162.0);
    draw_card(c, pal, card3, 12.0);

    c.draw_text("工具栏尺寸", &c.font_body, rect(x + 16.0, c3_y, x + 200.0, c3_y + 54.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    let sz_seg = rect(x + w - 186.0, c3_y + 13.0, x + w - 16.0, c3_y + 41.0);
    c.fill_rounded_rect(sz_seg, 8.0, pal.segment_track);
    let sz_opts = [(0u8, "sm", "小"), (1, "md", "中"), (2, "lg", "大")];
    let sw3 = (sz_seg.right - sz_seg.left - 6.0) / 3.0;
    for (i, (code, key, lbl)) in sz_opts.iter().enumerate() {
        let r = rect(sz_seg.left + 3.0 + i as f32 * sw3, sz_seg.top + 3.0, sz_seg.left + 3.0 + (i + 1) as f32 * sw3, sz_seg.bottom - 3.0);
        let active = cfg.toolbar.size == *key;
        if active { c.fill_rounded_rect(r, 6.0, pal.segment_active); }
        c.draw_text(lbl, &c.font_small, r, if active { pal.text_primary } else { pal.text_secondary }, ALIGN_CENTER, VALIGN_CENTER);
        zones.push(HitZone { rect: r, action: HitAction::SetToolbarSize(*code) });
    }

    let r2 = c3_y + 54.0;
    c.draw_line(x + 16.0, r2, x + w - 16.0, r2, 1.0, pal.divider);
    c.draw_text("工具栏对齐", &c.font_body, rect(x + 16.0, r2, x + 200.0, r2 + 54.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    let al_seg = rect(x + w - 216.0, r2 + 13.0, x + w - 16.0, r2 + 41.0);
    c.fill_rounded_rect(al_seg, 8.0, pal.segment_track);
    let al_opts = [(0u8, "left", "左对齐"), (1, "center", "居中"), (2, "right", "右对齐")];
    let aw3 = (al_seg.right - al_seg.left - 6.0) / 3.0;
    for (i, (code, key, lbl)) in al_opts.iter().enumerate() {
        let r = rect(al_seg.left + 3.0 + i as f32 * aw3, al_seg.top + 3.0, al_seg.left + 3.0 + (i + 1) as f32 * aw3, al_seg.bottom - 3.0);
        let active = cfg.toolbar.align == *key;
        if active { c.fill_rounded_rect(r, 6.0, pal.segment_active); }
        c.draw_text(lbl, &c.font_small, r, if active { pal.text_primary } else { pal.text_secondary }, ALIGN_CENTER, VALIGN_CENTER);
        zones.push(HitZone { rect: r, action: HitAction::SetToolbarAlign(*code) });
    }

    let r3 = c3_y + 108.0;
    c.draw_line(x + 16.0, r3, x + w - 16.0, r3, 1.0, pal.divider);
    c.draw_text("选框与完成风格", &c.font_body, rect(x + 16.0, r3, x + 200.0, r3 + 54.0), pal.text_primary, ALIGN_LEFT, VALIGN_CENTER);
    let st_seg = rect(x + w - 186.0, r3 + 13.0, x + w - 16.0, r3 + 41.0);
    c.fill_rounded_rect(st_seg, 8.0, pal.segment_track);
    let st_opts = [(1u8, "prism", "科技蓝"), (0, "wechat", "微信翠绿")];
    let sw2 = (st_seg.right - st_seg.left - 6.0) / 2.0;
    for (i, (code, key, lbl)) in st_opts.iter().enumerate() {
        let r = rect(st_seg.left + 3.0 + i as f32 * sw2, st_seg.top + 3.0, st_seg.left + 3.0 + (i + 1) as f32 * sw2, st_seg.bottom - 3.0);
        let active = if *key == "wechat" { cfg.toolbar.style != "prism" } else { cfg.toolbar.style == "prism" };
        if active { c.fill_rounded_rect(r, 6.0, pal.segment_active); }
        c.draw_text(lbl, &c.font_small, r, if active { pal.text_primary } else { pal.text_secondary }, ALIGN_CENTER, VALIGN_CENTER);
        zones.push(HitZone { rect: r, action: HitAction::SetToolbarStyle(*code) });
    }
}

// ============================================================================
// 基础绘制与辅助函数
// ============================================================================

fn draw_card(c: &D2dCanvas, pal: &Palette, r: D2D_RECT_F, radius: f32) {
    c.fill_rounded_rect(
        rect(r.left, r.top + 1.0, r.right, r.bottom + 1.5),
        radius,
        rgba(0x18181B, if pal.is_dark { 0.22 } else { 0.035 }),
    );
    c.fill_rounded_rect(r, radius, pal.card_bg);
    c.stroke_rounded_rect(r, radius, 1.0, pal.card_border);
}

fn draw_outline_btn(
    c: &D2dCanvas,
    pal: &Palette,
    r: D2D_RECT_F,
    label: &str,
    hovered: bool,
    mono: bool,
) {
    c.fill_rounded_rect(r, 8.0, pal.card_bg);
    c.stroke_rounded_rect(
        r,
        8.0,
        1.0,
        if hovered { pal.accent } else { pal.control_border },
    );
    c.draw_text(
        label,
        if mono { &c.font_mono } else { &c.font_small },
        r,
        if hovered { pal.accent } else { pal.text_primary },
        ALIGN_CENTER,
        VALIGN_CENTER,
    );
}

fn draw_subtle_pill(
    c: &D2dCanvas,
    pal: &Palette,
    r: D2D_RECT_F,
    label: &str,
    hovered: bool,
    color: D2D1_COLOR_F,
) {
    if hovered {
        c.fill_rounded_rect(r, 7.0, pal.segment_track);
    }
    c.draw_text(label, &c.font_body_medium, r, color, ALIGN_CENTER, VALIGN_CENTER);
}

fn draw_trio_glyph(c: &D2dCanvas, idx: usize, cx: f32, cy: f32, col: D2D1_COLOR_F) {
    match idx {
        0 => {
            // 相机/截图
            c.stroke_rounded_rect(rect(cx - 6.0, cy - 4.0, cx + 6.0, cy + 4.5), 2.0, 1.4, col);
            c.stroke_rounded_rect(rect(cx - 2.2, cy - 1.8, cx + 2.2, cy + 2.6), 2.2, 1.3, col);
        }
        1 => {
            // 录屏摄像机
            c.stroke_rounded_rect(rect(cx - 6.5, cy - 4.0, cx + 2.5, cy + 4.0), 1.8, 1.4, col);
            c.draw_line(cx + 2.5, cy - 1.5, cx + 6.5, cy - 3.5, 1.4, col);
            c.draw_line(cx + 6.5, cy - 3.5, cx + 6.5, cy + 3.5, 1.4, col);
            c.draw_line(cx + 6.5, cy + 3.5, cx + 2.5, cy + 1.5, 1.4, col);
        }
        _ => {
            // 秒搜放大镜
            draw_search_magnifier(c, cx - 5.5, cy - 5.5, col);
        }
    }
}

fn draw_search_magnifier(c: &D2dCanvas, x: f32, y: f32, col: D2D1_COLOR_F) {
    c.stroke_rounded_rect(rect(x, y, x + 9.0, y + 9.0), 4.5, 1.5, col);
    c.draw_line(x + 7.8, y + 7.8, x + 12.0, y + 12.0, 1.6, col);
}

fn draw_nav_glyph(c: &D2dCanvas, tab: NavTab, x: f32, y: f32, col: D2D1_COLOR_F) {
    match tab {
        NavTab::Translate => {
            // 星光/译文
            c.draw_line(x + 8.0, y + 1.5, x + 8.0, y + 14.5, 1.5, col);
            c.draw_line(x + 1.5, y + 8.0, x + 14.5, y + 8.0, 1.5, col);
            c.stroke_rounded_rect(rect(x + 5.0, y + 5.0, x + 11.0, y + 11.0), 3.0, 1.3, col);
        }
        NavTab::Search => draw_search_magnifier(c, x + 1.5, y + 1.5, col),
        NavTab::History => {
            c.stroke_rounded_rect(rect(x + 1.5, y + 3.5, x + 14.5, y + 13.5), 2.5, 1.5, col);
            c.draw_line(x + 1.5, y + 6.5, x + 7.5, y + 6.5, 1.4, col);
        }
        NavTab::EyeCare => {
            c.stroke_rounded_rect(rect(x + 1.0, y + 4.0, x + 15.0, y + 12.0), 5.0, 1.5, col);
            c.fill_rounded_rect(rect(x + 6.0, y + 6.0, x + 10.0, y + 10.0), 2.0, col);
        }
        NavTab::Features => {
            c.draw_line(x + 2.0, y + 4.5, x + 14.0, y + 4.5, 1.5, col);
            c.fill_rounded_rect(rect(x + 4.5, y + 2.5, x + 8.5, y + 6.5), 2.0, col);
            c.draw_line(x + 2.0, y + 11.5, x + 14.0, y + 11.5, 1.5, col);
            c.fill_rounded_rect(rect(x + 8.5, y + 9.5, x + 12.5, y + 13.5), 2.0, col);
        }
        NavTab::Hotkeys => {
            c.stroke_rounded_rect(rect(x + 1.5, y + 3.0, x + 14.5, y + 13.0), 2.5, 1.5, col);
            c.draw_line(x + 4.5, y + 7.0, x + 6.5, y + 7.0, 1.5, col);
            c.draw_line(x + 8.5, y + 7.0, x + 11.5, y + 7.0, 1.5, col);
            c.draw_line(x + 5.0, y + 10.0, x + 11.0, y + 10.0, 1.5, col);
        }
        NavTab::Appearance => {
            c.stroke_rounded_rect(rect(x + 2.0, y + 2.0, x + 14.0, y + 14.0), 6.0, 1.5, col);
            c.fill_rounded_rect(rect(x + 5.0, y + 5.0, x + 7.5, y + 7.5), 1.2, col);
            c.fill_rounded_rect(rect(x + 9.0, y + 5.5, x + 11.5, y + 8.0), 1.2, col);
            c.fill_rounded_rect(rect(x + 6.0, y + 9.2, x + 8.5, y + 11.7), 1.2, col);
        }
    }
}

fn lang_label(code: &str) -> &'static str {
    match code {
        "ja" => "日语",
        "ko" => "韩语",
        "fr" => "法语",
        "de" => "德语",
        _ => "英语",
    }
}

fn engine_label(code: &str) -> &'static str {
    match code {
        "google" => "谷歌翻译",
        "youdao" => "有道翻译",
        "index" => "Index-Translate",
        _ => "微软翻译",
    }
}

fn read_edit_text(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

fn set_edit_text(hwnd: HWND, text: &str) {
    if hwnd.0.is_null() {
        return;
    }
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
    }
}

fn open_path_shell(path: &str, select_in_explorer: bool) {
    unsafe {
        if select_in_explorer {
            let p = Path::new(path);
            let args = if p.is_file() {
                format!("/select,\"{path}\"")
            } else {
                format!("\"{path}\"")
            };
            let args_w: Vec<u16> = args.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = ShellExecuteW(
                None,
                w!("open"),
                w!("explorer.exe"),
                PCWSTR(args_w.as_ptr()),
                PCWSTR::null(),
                SW_SHOW,
            );
        } else {
            let pw: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(pw.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOW,
            );
        }
    }
}

#[inline]
fn translate_composer_top(win_h_dip: f32) -> f32 {
    (win_h_dip - 32.0 - 114.0).max(HEADER_H + 180.0)
}

#[inline]
fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

#[inline]
fn pt_in_rect(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn cycle_str(cur: &mut String, options: &[&str]) {
    let idx = options.iter().position(|o| *o == cur.as_str()).unwrap_or(0);
    *cur = options[(idx + 1) % options.len()].to_string();
}

fn cycle_u32(cur: &mut u32, options: &[u32]) {
    let idx = options.iter().position(|o| *o == *cur).unwrap_or(0);
    *cur = options[(idx + 1) % options.len()];
}

fn cycle_slice<T: PartialEq + Copy>(cur: T, list: &[T], dir: isize) -> T {
    let idx = list.iter().position(|&v| v == cur).unwrap_or(0) as isize;
    let next = (idx + dir).rem_euclid(list.len() as isize) as usize;
    list[next]
}
