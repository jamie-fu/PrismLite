//! SnowAirLite 主入口（对齐 v4「雪棱轻玻」设计蓝图与交互原型）
//! - 闲时仅常驻 HWND_MESSAGE 隐藏消息窗口、托盘图标、全局热键、剪贴板监听与 1s 护眼心跳（目标 2–5 MB）
//! - 所有 UI 窗口（控制面板 / 剪切板浮层 / 护眼预告卡 / 护眼毛玻璃遮罩 / 秒搜框 / 截图层 / 录屏条 / 译文浮层）
//!   均按需创建、关闭即 DestroyWindow + Drop COM/GPU 资源，并在闲置 1.5s 后克制回收工作集

#![windows_subsystem = "windows"]

mod config;
mod core;
mod gfx;
mod modules;
mod ui;

use crate::config::AppConfig;
use crate::core::hotkey::{self, HotkeyAction};
use crate::core::lifecycle::{
    HOST_WINDOW_CLASS, SingleInstanceGuard, WM_APP_CAPTURE_CLOSED, WM_APP_CAPTURE_RESULT,
    WM_APP_CLIP_CYCLE_COMMIT, WM_APP_CLIP_CYCLE_STEP, WM_APP_CLIP_POPUP_ACTION,
    WM_APP_CLIP_POPUP_CLOSED, WM_APP_CONFIG_CHANGED, WM_APP_EYECARE_ACTION,
    WM_APP_HISTORY_MUTATED, WM_APP_INPUT_TRANSLATE, WM_APP_OCR_CLOSED, WM_APP_OCR_COPY_TEXT,
    WM_APP_OCR_READY, WM_APP_PIN_ACTION, WM_APP_PREVIEW_EYECARE, WM_APP_RECORD_CLOSED,
    WM_APP_RECORD_SAVED,
    WM_APP_SEARCH_CLOSED, WM_APP_SEARCH_COPY_PATH, WM_APP_SETTINGS_CLOSED, WM_APP_SHOW_SETTINGS,
    WM_APP_SUSPEND_HOTKEYS, WM_APP_TRAY, WM_APP_TRIGGER_ACTION, current_working_set_mb,
    init_dpi_awareness, trim_working_set,
};
use crate::core::tray::{
    CMD_CLIPBOARD, CMD_EXIT, CMD_OPEN_SETTINGS, CMD_RECORD, CMD_SCREENSHOT, CMD_SEARCH,
    CMD_TOGGLE_BLUELIGHT, CMD_TOGGLE_EYECARE_PAUSE, CMD_TRANSLATE, TrayIcon,
};
use crate::gfx::wic;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use crate::modules::capture::{self, CaptureOutcome, CapturePurpose};
use crate::modules::clipboard::listener::{
    handle_clipboard_update, install_listener, remove_listener, write_cf_dib, write_unicode_text,
};
use crate::modules::clipboard::paste::{
    CtrlVCycleHook, paste_entry_directly, replace_inplace_with_entry,
};
use crate::modules::clipboard::popup::{
    self as clip_popup, CLIP_ACT_DELETE, CLIP_ACT_PASTE, CLIP_ACT_PIN, CLIP_ACT_PIN_SCREEN,
};
use crate::modules::clipboard::ring5::{ClipPayload, ClipboardRing5};
use crate::modules::eyecare::gamma_lut::GammaBlueLight;
use crate::modules::eyecare::preview_card::{
    self as eye_preview, EYE_ACT_REST_DONE, EYE_ACT_REST_NOW, EYE_ACT_SKIP, EYE_ACT_SNOOZE_5M,
};
use crate::modules::eyecare::rest_mask as eye_mask;
use crate::modules::eyecare::scheduler::{EyeCareScheduler, SchedulerTick};
use crate::modules::ocr_translate::popup::{self as ocr_popup, OcrPopupPayload};
use crate::modules::ocr_translate::{input_replace, overlay, qr, translator, winrt_ocr};
use crate::modules::record;
use crate::modules::search::mft_usn;
use crate::modules::search::mmap_index::MmapIndex;
use crate::modules::search::spotlight;
use crate::ui::settings::{NavTab, SettingsShared};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, RwLock};
use std::thread;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, HWND_MESSAGE, KillTimer, MSG, PostMessageW, PostQuitMessage,
    RegisterClassExW, SetTimer, SetWindowLongPtrW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_CLIPBOARDUPDATE, WM_DESTROY, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NCCREATE,
    WM_NCDESTROY, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

const TIMER_IDLE_TRIM_ID: usize = 9001;
const TIMER_EYECARE_1S_ID: usize = 9002;
const IDLE_TRIM_DELAY_MS: u32 = 1500;

struct HostState {
    hwnd: HWND,
    config: Rc<RefCell<AppConfig>>,
    tray: Option<TrayIcon>,
    // 按需窗口句柄（闲时全部为 None）
    settings_hwnd: Option<HWND>,
    clip_popup_hwnd: Option<HWND>,
    eye_preview_hwnd: Option<HWND>,
    eye_mask_hwnd: Option<HWND>,
    spotlight_hwnd: Option<HWND>,
    capture_hwnd: Option<HWND>,
    record_hwnd: Option<HWND>,
    ocr_popup_hwnd: Option<HWND>,
    // M2 动态剪切板核心（3..=30 条，共享给控制面板「历史记录」页实时交互）
    clip_ring: Rc<RefCell<ClipboardRing5>>,
    ctrl_v_hook: Option<CtrlVCycleHook>,
    // M3 护眼 & 日落渐暖核心
    gamma: GammaBlueLight,
    eye_scheduler: EyeCareScheduler,
    eye_remaining_shared: Rc<Cell<u32>>,
    eye_paused_shared: Rc<Cell<bool>>,
    sunset_offset_shared: Rc<Cell<u32>>,
    sunset_demo_shared: Rc<Cell<bool>>,
    // M4 极速搜索 mmap 索引（冷页由 OS 自动换出）
    search_index: Arc<RwLock<Option<MmapIndex>>>,
    last_search_mode: String,
    last_search_enabled: bool,
    // 本次会话录屏历史摘要 (显示标题, 文件路径)
    recent_recordings: Rc<RefCell<Vec<(String, String)>>>,
}

impl HostState {
    fn data_dir(&self) -> PathBuf {
        self.config
            .borrow()
            .active_config_path()
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn settings_shared(&self) -> SettingsShared {
        SettingsShared {
            config: self.config.clone(),
            clip_ring: self.clip_ring.clone(),
            search_index: self.search_index.clone(),
            eye_remaining_sec: self.eye_remaining_shared.clone(),
            eye_paused: self.eye_paused_shared.clone(),
            sunset_offset_k: self.sunset_offset_shared.clone(),
            sunset_demo_active: self.sunset_demo_shared.clone(),
            recent_recordings: self.recent_recordings.clone(),
        }
    }

    fn any_ui_open(&self) -> bool {
        self.settings_hwnd.is_some()
            || self.clip_popup_hwnd.is_some()
            || self.eye_preview_hwnd.is_some()
            || self.eye_mask_hwnd.is_some()
            || self.spotlight_hwnd.is_some()
            || self.capture_hwnd.is_some()
            || self.record_hwnd.is_some()
            || self.ocr_popup_hwnd.is_some()
    }

    fn schedule_idle_trim_if_quiet(&self) {
        if !self.any_ui_open() {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_IDLE_TRIM_ID, IDLE_TRIM_DELAY_MS, None);
            }
        }
    }

    fn open_settings(&mut self, initial_tab: Option<NavTab>) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_IDLE_TRIM_ID);
        }
        self.sync_eyecare_shared_cells();
        let shared = self.settings_shared();
        ui::settings::open_or_focus(self.hwnd, &mut self.settings_hwnd, shared, initial_tab);
    }

    fn sync_eyecare_shared_cells(&mut self) {
        let cfg = self.config.borrow();
        let offset = self.eye_scheduler.sunset_warm_offset_k(&cfg.eye_care);
        let bypass = !self.eye_scheduler.is_sunset_demo()
            && crate::modules::eyecare::scheduler::should_bypass_blue_light(&cfg.eye_care);
        self.eye_remaining_shared
            .set(self.eye_scheduler.remaining_sec());
        self.eye_paused_shared.set(self.eye_scheduler.is_paused());
        self.sunset_offset_shared.set(offset);
        self.sunset_demo_shared
            .set(self.eye_scheduler.is_sunset_demo());
        self.gamma.sync_from_config(&cfg.eye_care, offset, bypass);
    }

    fn rebuild_search_index_async(&mut self) {
        let cfg = self.config.borrow().clone();
        self.last_search_enabled = cfg.quick_search.enabled;
        self.last_search_mode = cfg.quick_search.index_mode.clone();

        if !cfg.quick_search.enabled {
            if let Ok(mut w) = self.search_index.write() {
                *w = None;
            }
            return;
        }

        let base_dir = self.data_dir();
        let mode = cfg.quick_search.index_mode;
        let slot = self.search_index.clone();
        thread::spawn(move || {
            let built = mft_usn::build_and_open_index(&base_dir, &mode);
            if let Ok(mut w) = slot.write() {
                *w = built;
            }
        });
    }

    fn apply_config_update(&mut self) {
        let cfg = self.config.borrow().clone();
        let conflicts = hotkey::rebind_all(self.hwnd, &cfg.hotkeys, cfg.input_translate.enabled);

        // 同步动态剪切板容量 (3..=30)
        self.clip_ring
            .borrow_mut()
            .set_capacity(cfg.clipboard_capacity as usize);

        // 同步低级键盘钩子：Ctrl+V 连按换条 + 连按 3 次空格即译
        let use_ctrl_v_cycle =
            cfg.features.ctrl_v_cycle_enabled && cfg.hotkeys.clipboard.contains("连按");
        let use_triple_space =
            cfg.input_translate.enabled && cfg.input_translate.triple_space_trigger;
        let use_dbl_ctrl = cfg.quick_search.enabled && cfg.hotkeys.search.contains("双击");
        if let Some(hook) = &self.ctrl_v_hook {
            hook.set_enabled(use_ctrl_v_cycle, use_triple_space, use_dbl_ctrl);
        }

        // 同步硬件防蓝光与日落渐暖 LUT
        self.sync_eyecare_shared_cells();

        // 搜索档位变化时重建 mmap 索引
        if cfg.quick_search.enabled != self.last_search_enabled
            || cfg.quick_search.index_mode != self.last_search_mode
        {
            self.rebuild_search_index_async();
        }

        if let Some(tray) = &self.tray {
            tray.update_tooltip(&cfg);
            if !conflicts.is_empty() {
                tray.show_balloon(
                    "部分热键已被其他软件占用",
                    &format!("冲突项：{}", conflicts.join("、")),
                );
            }
        }
    }

    fn dispatch_action(&mut self, action: HotkeyAction) {
        let cfg = self.config.borrow().clone();
        match action {
            HotkeyAction::Clipboard => {
                if self.clip_popup_hwnd.is_some() {
                    clip_popup::close(&mut self.clip_popup_hwnd);
                } else {
                    let ring = self.clip_ring.borrow();
                    clip_popup::show_or_update(
                        self.hwnd,
                        &mut self.clip_popup_hwnd,
                        ring.entries(),
                        ring.capacity(),
                        0,
                        &cfg.theme,
                        true,
                    );
                }
            }
            HotkeyAction::Search => {
                if !cfg.quick_search.enabled {
                    if let Some(t) = &self.tray {
                        t.show_balloon("快捷搜索已关闭", "请在雪棱效率中心中重新启用。");
                    }
                    return;
                }
                spotlight::toggle_open(
                    self.hwnd,
                    &mut self.spotlight_hwnd,
                    self.search_index.clone(),
                    &cfg.theme,
                );
            }
            HotkeyAction::Screenshot => {
                // 若控制面板正开着，先自动销毁避让 160ms 避免把自己拍进截图
                if let Some(sw) = self.settings_hwnd.take() {
                    unsafe {
                        let _ = DestroyWindow(sw);
                    }
                    thread::sleep(std::time::Duration::from_millis(160));
                }
                capture::start_session(
                    self.hwnd,
                    &mut self.capture_hwnd,
                    CapturePurpose::Screenshot,
                    PathBuf::from(&cfg.save_dir),
                    &cfg.theme,
                    cfg.features.double_click_copy,
                    cfg.toolbar.clone(),
                );
            }
            HotkeyAction::Record => {
                // 若正在录制或已打开录屏胶囊，再次按 F2 直接停止/关闭；否则先像原版一样框选录制区域！
                if let Some(rh) = self.record_hwnd {
                    let _ = rh;
                    record::open_recorder_for_region(
                        self.hwnd,
                        &mut self.record_hwnd,
                        PathBuf::from(&cfg.save_dir),
                        &cfg.theme,
                        &cfg.features.record_format,
                        cfg.features.record_system_audio,
                        cfg.features.record_ripple,
                        0,
                        0,
                        800,
                        600,
                    );
                    return;
                }
                if let Some(sw) = self.settings_hwnd.take() {
                    unsafe {
                        let _ = DestroyWindow(sw);
                    }
                    thread::sleep(std::time::Duration::from_millis(160));
                }
                capture::start_session(
                    self.hwnd,
                    &mut self.capture_hwnd,
                    CapturePurpose::RecordPick,
                    PathBuf::from(&cfg.save_dir),
                    &cfg.theme,
                    cfg.features.double_click_copy,
                    cfg.toolbar.clone(),
                );
            }
            HotkeyAction::Translate => {
                let first_opt = self.clip_ring.borrow().entries().first().cloned();
                if let Some(first) = first_opt {
                    match &first.payload {
                        ClipPayload::Image { cache_file, .. } => {
                            let path = self.clip_ring.borrow().cache_dir().join(cache_file);
                            if let Ok((w, h, bgra)) = wic::load_png_to_bgra(&path) {
                                self.run_ocr_and_translate_async(w, h, bgra, None);
                                return;
                            }
                        }
                        ClipPayload::Text { .. } | ClipPayload::Color { .. } => {
                            if let Some(txt) = self.clip_ring.borrow().resolve_full_text(&first) {
                                self.run_text_translate_async(txt);
                                return;
                            }
                        }
                        ClipPayload::Files(_) => {}
                    }
                }
                // 无剪贴板内容时打开「快捷翻译」面板
                self.open_settings(Some(NavTab::Translate));
            }
            HotkeyAction::InputTranslate => {
                if cfg.input_translate.enabled {
                    input_replace::trigger_inplace_translate_async(
                        cfg.translate_engine.clone(),
                        cfg.input_translate.target_lang.clone(),
                        false,
                    );
                }
            }
        }
    }

    fn run_text_translate_async(&self, source_text: String) {
        let host_raw = self.hwnd.0 as isize;
        let engine = self.config.borrow().translate_engine.clone();
        thread::spawn(move || {
            let translated = match translator::translate_free(&source_text, &engine) {
                Ok(t) => t,
                Err(e) => format!("翻译失败：{e}"),
            };
            let payload = Box::new(OcrPopupPayload {
                title: format!("快捷译文（{engine}）"),
                source_text,
                translated_text: translated,
                overlay: None,
            });
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(host_raw as *mut std::ffi::c_void)),
                    WM_APP_OCR_READY,
                    WPARAM(Box::into_raw(payload) as usize),
                    LPARAM(0),
                );
            }
        });
    }

    fn run_ocr_and_translate_async(
        &self,
        width: u32,
        height: u32,
        bgra: Vec<u8>,
        origin: Option<(i32, i32)>,
    ) {
        let host_raw = self.hwnd.0 as isize;
        let engine = self.config.borrow().translate_engine.clone();
        thread::spawn(move || {
            let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };

            let qr_hit = qr::decode_qr_from_bgra(width, height, &bgra);
            let ocr_res = winrt_ocr::recognize_bgra(width, height, &bgra).ok();
            let ocr_text = ocr_res
                .as_ref()
                .map(|r| r.full_text.clone())
                .unwrap_or_default();
            let boxes = ocr_res.map(|r| r.boxes).unwrap_or_default();

            let payload = if let Some(qr_val) = qr_hit {
                OcrPopupPayload {
                    title: "离线二维码解码成功".to_string(),
                    source_text: if ocr_text.is_empty() {
                        format!("识别尺寸 {width}×{height}")
                    } else {
                        ocr_text
                    },
                    translated_text: qr_val,
                    overlay: None,
                }
            } else if !ocr_text.trim().is_empty() {
                // 逐行翻译：整体翻译后按行拆分，行数不一致则逐行兜底（最多 40 行）
                let (translated, line_tr) = {
                    let joined = boxes
                        .iter()
                        .map(|b| b.text.replace('\n', " "))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let whole = translator::translate_free(&ocr_text, &engine);
                    let mut per_line: Option<Vec<String>> = None;
                    if origin.is_some() && !boxes.is_empty() && boxes.len() <= 40 {
                        if let Ok(t) = translator::translate_free(&joined, &engine) {
                            let v: Vec<String> = t.lines().map(|s| s.to_string()).collect();
                            if v.len() == boxes.len() {
                                per_line = Some(v);
                            }
                        }
                        if per_line.is_none() {
                            let v: Vec<String> = boxes
                                .iter()
                                .map(|b| {
                                    translator::translate_free(&b.text, &engine)
                                        .unwrap_or_default()
                                })
                                .collect();
                            if v.iter().any(|s| !s.trim().is_empty()) {
                                per_line = Some(v);
                            }
                        }
                    }
                    let text = match whole {
                        Ok(t) => t,
                        Err(e) => match &per_line {
                            Some(v) => v.join("\n"),
                            None => format!("离线 OCR 完成（在线翻译不可达：{e}）"),
                        },
                    };
                    (text, per_line)
                };
                let overlay_img = match (origin, line_tr) {
                    (Some((ox, oy)), Some(v)) => {
                        overlay::compose_translation(width, height, &bgra, &boxes, &v)
                            .map(|px| (ox, oy, width, height, px))
                    }
                    _ => None,
                };
                OcrPopupPayload {
                    title: format!("WinRT 离线 OCR + 译文（{engine}）"),
                    source_text: ocr_text,
                    translated_text: translated,
                    overlay: overlay_img,
                }
            } else {
                OcrPopupPayload {
                    title: "离线 OCR / 二维码".to_string(),
                    source_text: format!("区域 {width}×{height}"),
                    translated_text: "未在选区中检测到可识别的文字或二维码。".to_string(),
                    overlay: None,
                }
            };

            if com_ok {
                unsafe {
                    CoUninitialize();
                }
            }

            unsafe {
                let _ = PostMessageW(
                    Some(HWND(host_raw as *mut std::ffi::c_void)),
                    WM_APP_OCR_READY,
                    WPARAM(Box::into_raw(Box::new(payload)) as usize),
                    LPARAM(0),
                );
            }
        });
    }

    fn handle_tray_command(&mut self, cmd: u32) {
        match cmd {
            CMD_OPEN_SETTINGS => self.open_settings(None),
            CMD_SCREENSHOT => self.dispatch_action(HotkeyAction::Screenshot),
            CMD_RECORD => self.dispatch_action(HotkeyAction::Record),
            CMD_SEARCH => self.dispatch_action(HotkeyAction::Search),
            CMD_CLIPBOARD => self.open_settings(Some(NavTab::History)),
            CMD_TRANSLATE => self.open_settings(Some(NavTab::Translate)),
            CMD_TOGGLE_BLUELIGHT => {
                let msg = {
                    let mut cfg = self.config.borrow_mut();
                    cfg.eye_care.blue_light_enabled = !cfg.eye_care.blue_light_enabled;
                    let _ = cfg.save();
                    if cfg.eye_care.blue_light_enabled {
                        format!(
                            "防蓝光已实时开启（{}K · 硬件 Gamma LUT）",
                            cfg.eye_care.color_temp_k
                        )
                    } else {
                        "已恢复 6500K 标准日间色温".to_string()
                    }
                };
                self.sync_eyecare_shared_cells();
                if let Some(sw) = self.settings_hwnd {
                    ui::settings::refresh_live(sw, &self.config.borrow().theme);
                }
                if let Some(tray) = &self.tray {
                    tray.update_tooltip(&self.config.borrow());
                    tray.show_balloon("硬件防蓝光", &msg);
                }
            }
            CMD_TOGGLE_EYECARE_PAUSE => {
                let paused = self.eye_scheduler.toggle_pause();
                self.sync_eyecare_shared_cells();
                if let Some(sw) = self.settings_hwnd {
                    ui::settings::refresh_live(sw, &self.config.borrow().theme);
                }
                if let Some(tray) = &self.tray {
                    tray.show_balloon(
                        "护眼远眺提醒",
                        if paused {
                            "已暂停 20-20-20 护眼提醒"
                        } else {
                            "已恢复 20-20-20 护眼计时"
                        },
                    );
                }
            }
            CMD_EXIT => unsafe {
                if let Some(w) = self.settings_hwnd.take() {
                    let _ = DestroyWindow(w);
                }
                clip_popup::close(&mut self.clip_popup_hwnd);
                eye_preview::close(&mut self.eye_preview_hwnd);
                eye_mask::close(&mut self.eye_mask_hwnd);
                if let Some(w) = self.spotlight_hwnd.take() {
                    let _ = DestroyWindow(w);
                }
                if let Some(w) = self.capture_hwnd.take() {
                    let _ = DestroyWindow(w);
                }
                if let Some(w) = self.record_hwnd.take() {
                    let _ = DestroyWindow(w);
                }
                if let Some(w) = self.ocr_popup_hwnd.take() {
                    let _ = DestroyWindow(w);
                }
                self.gamma.restore();
                let _ = DestroyWindow(self.hwnd);
            },
            _ => {}
        }
    }
}

fn main() {
    init_dpi_awareness();

    let _single_instance = match SingleInstanceGuard::acquire_or_notify_existing() {
        Some(guard) => guard,
        None => return,
    };

    let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };

    let config = Rc::new(RefCell::new(AppConfig::load()));
    let silent_start = std::env::args().any(|a| a.eq_ignore_ascii_case("--silent"));

    let base_dir = config
        .borrow()
        .active_config_path()
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    let init_cap = config.borrow().clipboard_capacity as usize;
    let clip_ring = Rc::new(RefCell::new(ClipboardRing5::load(base_dir, init_cap)));
    let eye_scheduler = EyeCareScheduler::new(&config.borrow().eye_care);
    let init_rem = eye_scheduler.remaining_sec();
    let gamma = GammaBlueLight::new();

    unsafe {
        let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) else {
            if com_ok {
                CoUninitialize();
            }
            return;
        };

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: HOST_WINDOW_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let initial_search_mode = config.borrow().quick_search.index_mode.clone();
        let initial_search_enabled = config.borrow().quick_search.enabled;

        let state = Box::new(HostState {
            hwnd: HWND::default(),
            config: config.clone(),
            tray: None,
            settings_hwnd: None,
            clip_popup_hwnd: None,
            eye_preview_hwnd: None,
            eye_mask_hwnd: None,
            spotlight_hwnd: None,
            capture_hwnd: None,
            record_hwnd: None,
            ocr_popup_hwnd: None,
            clip_ring,
            ctrl_v_hook: None,
            gamma,
            eye_scheduler,
            eye_remaining_shared: Rc::new(Cell::new(init_rem)),
            eye_paused_shared: Rc::new(Cell::new(false)),
            sunset_offset_shared: Rc::new(Cell::new(0)),
            sunset_demo_shared: Rc::new(Cell::new(false)),
            search_index: Arc::new(RwLock::new(None)),
            last_search_mode: initial_search_mode,
            last_search_enabled: initial_search_enabled,
            recent_recordings: Rc::new(RefCell::new(Vec::new())),
        });
        let state_ptr = Box::into_raw(state);

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            HOST_WINDOW_CLASS,
            w!("SnowAirLite Host"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            Some(state_ptr as *const std::ffi::c_void),
        ) else {
            drop(Box::from_raw(state_ptr));
            if com_ok {
                CoUninitialize();
            }
            return;
        };

        (*state_ptr).hwnd = hwnd;
        (*state_ptr).tray = Some(TrayIcon::new(hwnd, &config.borrow()));

        // M2: 安装剪贴板监听 + 低级键盘钩子（Ctrl+V 连按换条 & 连按 3 次空格即译）
        install_listener(hwnd);
        let cfg_snap = config.borrow().clone();
        let use_cycle =
            cfg_snap.features.ctrl_v_cycle_enabled && cfg_snap.hotkeys.clipboard.contains("连按");
        let use_triple =
            cfg_snap.input_translate.enabled && cfg_snap.input_translate.triple_space_trigger;
        let use_dbl_ctrl =
            cfg_snap.quick_search.enabled && cfg_snap.hotkeys.search.contains("双击");
        (*state_ptr).ctrl_v_hook =
            Some(CtrlVCycleHook::install(hwnd, use_cycle, use_triple, use_dbl_ctrl));

        // 绑定热键、同步防蓝光并启动 1 秒极轻护眼心跳
        (*state_ptr).apply_config_update();
        let _ = SetTimer(Some(hwnd), TIMER_EYECARE_1S_ID, 1000, None);

        // 后台构建紧凑 mmap 文件索引
        (*state_ptr).rebuild_search_index_async();

        if !silent_start {
            (*state_ptr).open_settings(None);
        } else {
            trim_working_set();
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    if com_ok {
        unsafe {
            CoUninitialize();
        }
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
            SetWindowLongPtrW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                cs.lpCreateParams as isize,
            );
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        let ptr = GetWindowLongPtrW(
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
        ) as *mut HostState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        if let Some(tray) = &state.tray {
            if msg != 0 && msg == tray.taskbar_created_msg() {
                tray.add(&state.config.borrow());
                return LRESULT(0);
            }
        }

        match msg {
            WM_CLIPBOARDUPDATE => {
                let _ = handle_clipboard_update(&mut state.clip_ring.borrow_mut());
                if state.clip_popup_hwnd.is_some() {
                    let theme = state.config.borrow().theme.clone();
                    let ring = state.clip_ring.borrow();
                    clip_popup::show_or_update(
                        hwnd,
                        &mut state.clip_popup_hwnd,
                        ring.entries(),
                        ring.capacity(),
                        0,
                        &theme,
                        false,
                    );
                }
                if let Some(sw) = state.settings_hwnd {
                    ui::settings::refresh_live(sw, &state.config.borrow().theme);
                }
                LRESULT(0)
            }
            WM_APP_INPUT_TRANSLATE => {
                let cfg = state.config.borrow().clone();
                if cfg.input_translate.enabled {
                    let strip_spaces = wparam.0 != 0;
                    input_replace::trigger_inplace_translate_async(
                        cfg.translate_engine,
                        cfg.input_translate.target_lang,
                        strip_spaces,
                    );
                }
                LRESULT(0)
            }
            WM_APP_HISTORY_MUTATED => {
                if state.clip_popup_hwnd.is_some() {
                    let theme = state.config.borrow().theme.clone();
                    let ring = state.clip_ring.borrow();
                    clip_popup::show_or_update(
                        hwnd,
                        &mut state.clip_popup_hwnd,
                        ring.entries(),
                        ring.capacity(),
                        0,
                        &theme,
                        false,
                    );
                }
                LRESULT(0)
            }
            WM_APP_CLIP_CYCLE_STEP => {
                let (len, cap) = {
                    let r = state.clip_ring.borrow();
                    (r.len(), r.capacity())
                };
                if len > 0 {
                    let slot_idx = wparam.0 % len;
                    let is_replace = lparam.0 != 0;
                    if is_replace {
                        let entry_opt = state.clip_ring.borrow().entries().get(slot_idx).cloned();
                        if let Some(entry) = entry_opt {
                            replace_inplace_with_entry(&state.clip_ring.borrow(), &entry);
                        }
                    }
                    let theme = state.config.borrow().theme.clone();
                    let ring = state.clip_ring.borrow();
                    clip_popup::show_or_update(
                        hwnd,
                        &mut state.clip_popup_hwnd,
                        ring.entries(),
                        cap,
                        slot_idx,
                        &theme,
                        false,
                    );
                }
                LRESULT(0)
            }
            WM_APP_CLIP_CYCLE_COMMIT => {
                clip_popup::close(&mut state.clip_popup_hwnd);
                LRESULT(0)
            }
            WM_APP_CLIP_POPUP_ACTION => {
                let act = (wparam.0 >> 8) & 0xFF;
                let idx = wparam.0 & 0xFF;
                match act {
                    CLIP_ACT_PASTE => {
                        clip_popup::close(&mut state.clip_popup_hwnd);
                        std::thread::sleep(std::time::Duration::from_millis(25));
                        let entry_opt = state.clip_ring.borrow().entries().get(idx).cloned();
                        if let Some(entry) = entry_opt {
                            paste_entry_directly(&state.clip_ring.borrow(), &entry);
                        }
                    }
                    CLIP_ACT_PIN => {
                        state.clip_ring.borrow_mut().toggle_pin(idx);
                        let theme = state.config.borrow().theme.clone();
                        let ring = state.clip_ring.borrow();
                        clip_popup::show_or_update(
                            hwnd,
                            &mut state.clip_popup_hwnd,
                            ring.entries(),
                            ring.capacity(),
                            idx.min(ring.len().saturating_sub(1)),
                            &theme,
                            true,
                        );
                    }
                    CLIP_ACT_PIN_SCREEN => {
                        clip_popup::close(&mut state.clip_popup_hwnd);
                        let entry_opt = state.clip_ring.borrow().entries().get(idx).cloned();
                        if let Some(entry) = entry_opt {
                            let mut pt = POINT::default();
                            let _ = GetCursorPos(&mut pt);
                            let ring = state.clip_ring.borrow();
                            match &entry.payload {
                                ClipPayload::Image { cache_file, .. } => {
                                    let path = ring.cache_dir().join(cache_file);
                                    if let Ok((w, h, bgra)) = wic::load_png_to_bgra(&path) {
                                        capture::pin::create_pin_window(pt.x + 20, pt.y + 20, w as i32, h as i32, bgra);
                                    }
                                }
                                _ => {
                                    if let Some(txt) = ring.resolve_full_text(&entry) {
                                        if let Some((w, h, bgra)) = overlay::render_text_card(&txt) {
                                            capture::pin::create_pin_window(pt.x + 20, pt.y + 20, w as i32, h as i32, bgra);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    CLIP_ACT_DELETE => {
                        state.clip_ring.borrow_mut().remove_at(idx);
                        let empty = state.clip_ring.borrow().is_empty();
                        if empty {
                            clip_popup::close(&mut state.clip_popup_hwnd);
                        } else {
                            let theme = state.config.borrow().theme.clone();
                            let ring = state.clip_ring.borrow();
                            clip_popup::show_or_update(
                                hwnd,
                                &mut state.clip_popup_hwnd,
                                ring.entries(),
                                ring.capacity(),
                                0,
                                &theme,
                                true,
                            );
                        }
                    }
                    _ => {}
                }
                if let Some(sw) = state.settings_hwnd {
                    ui::settings::refresh_live(sw, &state.config.borrow().theme);
                }
                LRESULT(0)
            }
            WM_APP_CLIP_POPUP_CLOSED => {
                state.clip_popup_hwnd = None;
                state.schedule_idle_trim_if_quiet();
                LRESULT(0)
            }
            WM_APP_EYECARE_ACTION => {
                let cfg = state.config.borrow().clone();
                match wparam.0 {
                    EYE_ACT_REST_NOW => {
                        state.eye_preview_hwnd = None;
                        state.eye_scheduler.set_overlay_active(true);
                        state.sync_eyecare_shared_cells();
                        eye_mask::show(
                            hwnd,
                            &mut state.eye_mask_hwnd,
                            cfg.eye_care.rest_duration_sec,
                            &cfg.theme,
                        );
                    }
                    EYE_ACT_SNOOZE_5M => {
                        state.eye_preview_hwnd = None;
                        state.eye_scheduler.snooze_5min();
                        state.sync_eyecare_shared_cells();
                        state.schedule_idle_trim_if_quiet();
                    }
                    EYE_ACT_SKIP => {
                        state.eye_preview_hwnd = None;
                        state.eye_scheduler.reset(&cfg.eye_care);
                        state.sync_eyecare_shared_cells();
                        state.schedule_idle_trim_if_quiet();
                    }
                    EYE_ACT_REST_DONE => {
                        state.eye_mask_hwnd = None;
                        state.eye_scheduler.reset(&cfg.eye_care);
                        state.sync_eyecare_shared_cells();
                        state.schedule_idle_trim_if_quiet();
                    }
                    _ => {}
                }
                if let Some(sw) = state.settings_hwnd {
                    ui::settings::refresh_live(sw, &cfg.theme);
                }
                LRESULT(0)
            }
            WM_APP_PREVIEW_EYECARE => {
                let cfg = state.config.borrow().clone();
                if wparam.0 == 1 {
                    eye_preview::show(
                        hwnd,
                        &mut state.eye_preview_hwnd,
                        cfg.eye_care.work_interval_min,
                        &cfg.eye_care.corner_position,
                        &cfg.theme,
                    );
                } else if wparam.0 == 2 {
                    eye_preview::close(&mut state.eye_preview_hwnd);
                    state.eye_scheduler.set_overlay_active(true);
                    state.sync_eyecare_shared_cells();
                    eye_mask::show(
                        hwnd,
                        &mut state.eye_mask_hwnd,
                        cfg.eye_care.rest_duration_sec,
                        &cfg.theme,
                    );
                } else if wparam.0 == 3 {
                    let active = state.eye_scheduler.toggle_sunset_demo();
                    state.sync_eyecare_shared_cells();
                    if let Some(sw) = state.settings_hwnd {
                        ui::settings::refresh_live(sw, &cfg.theme);
                    }
                    if let Some(t) = &state.tray {
                        t.show_balloon(
                            "日落式无打扰护眼",
                            if active {
                                "屏幕已柔和变暖 5 秒，无打扰提醒即将休息"
                            } else {
                                "已恢复正常色温"
                            },
                        );
                    }
                }
                LRESULT(0)
            }
            WM_APP_SEARCH_CLOSED => {
                state.spotlight_hwnd = None;
                state.schedule_idle_trim_if_quiet();
                LRESULT(0)
            }
            WM_APP_SEARCH_COPY_PATH => {
                if wparam.0 != 0 {
                    let path = Box::from_raw(wparam.0 as *mut String);
                    let _ = write_unicode_text(&path);
                    state.clip_ring.borrow_mut().push_text(&path);
                    if let Some(sw) = state.settings_hwnd {
                        ui::settings::refresh_live(sw, &state.config.borrow().theme);
                    }
                    if let Some(t) = &state.tray {
                        t.show_balloon("路径已复制并进入第 1 条剪切板", &path);
                    }
                }
                LRESULT(0)
            }
            WM_APP_PIN_ACTION => {
                if lparam.0 != 0 {
                    let payload =
                        Box::from_raw(lparam.0 as *mut (i32, i32, u32, u32, Vec<u8>));
                    let (x, y, width, height, bgra) = *payload;
                    match wparam.0 {
                        1 => {
                            let dib = wic::bgra_to_cf_dib(width, height, &bgra);
                            let _ = write_cf_dib(&dib);
                            state.clip_ring.borrow_mut().push_image_bgra(width, height, &bgra);
                            if let Some(sw) = state.settings_hwnd {
                                ui::settings::refresh_live(sw, &state.config.borrow().theme);
                            }
                            if let Some(t) = &state.tray {
                                t.show_balloon("贴图已复制", &format!("已写入剪切板 ({width}×{height})"));
                            }
                        }
                        2 => {
                            let dir = PathBuf::from(&state.config.borrow().save_dir);
                            let _ = std::fs::create_dir_all(&dir);
                            let ts = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs())
                                .unwrap_or(0);
                            let path = dir.join(format!("Pin_{ts}.png"));
                            if wic::save_bgra_to_png(&path, width, height, &bgra).is_ok() {
                                if let Some(t) = &state.tray {
                                    t.show_balloon("贴图已保存", &path.display().to_string());
                                }
                            }
                        }
                        3 => {
                            state.run_ocr_and_translate_async(width, height, bgra, Some((x, y)));
                        }
                        _ => {}
                    }
                }
                LRESULT(0)
            }
            WM_APP_CAPTURE_CLOSED => {
                state.capture_hwnd = None;
                state.schedule_idle_trim_if_quiet();
                LRESULT(0)
            }
            WM_APP_CAPTURE_RESULT => {
                if wparam.0 != 0 {
                    let outcome = Box::from_raw(wparam.0 as *mut CaptureOutcome);
                    match *outcome {
                        CaptureOutcome::CopyImage { width, height, bgra } => {
                            let dib = wic::bgra_to_cf_dib(width, height, &bgra);
                            let _ = write_cf_dib(&dib);
                            state.clip_ring.borrow_mut().push_image_bgra(width, height, &bgra);
                            if let Some(sw) = state.settings_hwnd {
                                ui::settings::refresh_live(sw, &state.config.borrow().theme);
                            }
                            if let Some(t) = &state.tray {
                                t.show_balloon(
                                    "截图已复制",
                                    &format!("已写入剪贴板并缓存至历史队列 ({width}×{height})"),
                                );
                            }
                        }
                        CaptureOutcome::PickColor(hex) => {
                            let _ = write_unicode_text(&hex);
                            state.clip_ring.borrow_mut().push_text(&hex);
                            if let Some(sw) = state.settings_hwnd {
                                ui::settings::refresh_live(sw, &state.config.borrow().theme);
                            }
                            if let Some(t) = &state.tray {
                                t.show_balloon(
                                    "放大镜取色",
                                    &format!("已复制色值 {hex} 并存入第 1 条剪切板"),
                                );
                            }
                        }
                        CaptureOutcome::SavedFile(path) => {
                            if let Some(t) = &state.tray {
                                t.show_balloon("截图已保存", &path.display().to_string());
                            }
                        }
                        CaptureOutcome::SendToOcr { x, y, width, height, bgra } => {
                            state.run_ocr_and_translate_async(width, height, bgra, Some((x, y)));
                        }
                        CaptureOutcome::StartRecordRegion { x, y, w, h } => {
                            let cfg = state.config.borrow().clone();
                            record::open_recorder_for_region(
                                hwnd,
                                &mut state.record_hwnd,
                                PathBuf::from(&cfg.save_dir),
                                &cfg.theme,
                                &cfg.features.record_format,
                                cfg.features.record_system_audio,
                                cfg.features.record_ripple,
                                x,
                                y,
                                w,
                                h,
                            );
                        }
                    }
                }
                LRESULT(0)
            }
            WM_APP_OCR_READY => {
                if wparam.0 != 0 {
                    let mut payload = Box::from_raw(wparam.0 as *mut OcrPopupPayload);
                    if let Some((ox, oy, ow, oh, px)) = payload.overlay.take() {
                        capture::pin::create_pin_window(ox, oy, ow as i32, oh as i32, px);
                        if let Some(t) = &state.tray {
                            t.show_balloon("原位译文", "译文已覆盖在原位置，双击或 Esc 关闭");
                        }
                    } else {
                        let theme = state.config.borrow().theme.clone();
                        ocr_popup::show(hwnd, &mut state.ocr_popup_hwnd, *payload, &theme);
                    }
                }
                LRESULT(0)
            }
            WM_APP_OCR_COPY_TEXT => {
                if wparam.0 != 0 {
                    let txt = Box::from_raw(wparam.0 as *mut String);
                    let _ = write_unicode_text(&txt);
                    state.clip_ring.borrow_mut().push_text(&txt);
                    if let Some(sw) = state.settings_hwnd {
                        ui::settings::refresh_live(sw, &state.config.borrow().theme);
                    }
                    if let Some(t) = &state.tray {
                        t.show_balloon("已复制到第 1 条剪切板", &txt);
                    }
                }
                LRESULT(0)
            }
            WM_APP_OCR_CLOSED => {
                state.ocr_popup_hwnd = None;
                state.schedule_idle_trim_if_quiet();
                LRESULT(0)
            }
            WM_APP_RECORD_CLOSED => {
                state.record_hwnd = None;
                state.schedule_idle_trim_if_quiet();
                LRESULT(0)
            }
            WM_APP_RECORD_SAVED => {
                if wparam.0 != 0 {
                    let msg_str = Box::from_raw(wparam.0 as *mut String);
                    if let Some(path) = msg_str.strip_prefix("录屏已保存：") {
                        let name = std::path::Path::new(path)
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.to_string());
                        state
                            .recent_recordings
                            .borrow_mut()
                            .insert(0, (format!("录屏：{name}"), path.to_string()));
                    }
                    if let Some(sw) = state.settings_hwnd {
                        ui::settings::refresh_live(sw, &state.config.borrow().theme);
                    }
                    if let Some(t) = &state.tray {
                        t.show_balloon("屏幕录制", &msg_str);
                    }
                }
                LRESULT(0)
            }
            WM_APP_SHOW_SETTINGS => {
                state.open_settings(None);
                LRESULT(0)
            }
            WM_APP_SUSPEND_HOTKEYS => {
                if wparam.0 != 0 {
                    hotkey::unregister_all(hwnd);
                } else {
                    let cfg = state.config.borrow().clone();
                    let _ = hotkey::rebind_all(hwnd, &cfg.hotkeys, cfg.input_translate.enabled);
                }
                LRESULT(0)
            }
            WM_APP_SETTINGS_CLOSED => {
                state.settings_hwnd = None;
                state.schedule_idle_trim_if_quiet();
                LRESULT(0)
            }
            WM_APP_CONFIG_CHANGED => {
                state.apply_config_update();
                LRESULT(0)
            }
            WM_APP_TRIGGER_ACTION => {
                if let Some(act) = HotkeyAction::from_id(wparam.0 as i32) {
                    state.dispatch_action(act);
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == TIMER_IDLE_TRIM_ID {
                    let _ = KillTimer(Some(hwnd), TIMER_IDLE_TRIM_ID);
                    if !state.any_ui_open() {
                        trim_working_set();
                    }
                } else if wparam.0 == TIMER_EYECARE_1S_ID {
                    let is_rec = state.record_hwnd.is_some();
                    let tick = {
                        let cfg = state.config.borrow();
                        state.eye_scheduler.tick_1s(&cfg.eye_care, is_rec)
                    };
                    state.sync_eyecare_shared_cells();
                    if let Some(sw) = state.settings_hwnd {
                        ui::settings::refresh_eyecare_tick(sw);
                    }
                    if tick == SchedulerTick::TriggerPreview {
                        let cfg = state.config.borrow();
                        eye_preview::show(
                            hwnd,
                            &mut state.eye_preview_hwnd,
                            cfg.eye_care.work_interval_min,
                            &cfg.eye_care.corner_position,
                            &cfg.theme,
                        );
                    }
                }
                LRESULT(0)
            }
            WM_HOTKEY => {
                if let Some(act) = HotkeyAction::from_id(wparam.0 as i32) {
                    state.dispatch_action(act);
                }
                LRESULT(0)
            }
            WM_APP_TRAY => {
                let mouse_msg = (lparam.0 & 0xFFFF) as u32;
                match mouse_msg {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        state.open_settings(None);
                    }
                    WM_RBUTTONUP => {
                        let cmd = if let Some(tray) = &state.tray {
                            tray.show_context_menu(
                                &state.config.borrow(),
                                state.eye_scheduler.is_paused(),
                                state.eye_scheduler.remaining_sec(),
                                current_working_set_mb(),
                            )
                        } else {
                            0
                        };
                        if cmd != 0 {
                            state.handle_tray_command(cmd);
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                if let Some(sw) = state.settings_hwnd {
                    ui::settings::refresh_live(sw, &state.config.borrow().theme);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = KillTimer(Some(hwnd), TIMER_EYECARE_1S_ID);
                let _ = KillTimer(Some(hwnd), TIMER_IDLE_TRIM_ID);
                remove_listener(hwnd);
                state.ctrl_v_hook = None;
                hotkey::unregister_all(hwnd);
                state.gamma.restore();
                state.tray = None;
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                    0,
                );
                drop(Box::from_raw(ptr));
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
