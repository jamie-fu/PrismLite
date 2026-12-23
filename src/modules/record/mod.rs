//! M5 零 FFmpeg 屏幕录制模块 (F2) —— 图标化可拖拽极简胶囊控制条
//! - 按住左侧手柄/计时区可自由拖拽挪动位置
//! - 矢量图标：MP4/GIF 药丸 · 喇叭系统音开关 · 同心圆点击波纹开关 · 录制红点/停止方块 · 关闭 ×
//! - 后台线程按 10/20 FPS 抓帧并直写 Media Foundation H.264 MP4 或纯 Rust GIF89a
//! - 停止或关闭即 DestroyWindow + Drop 编码器与音频管线

pub mod audio;
pub mod gif_enc;
pub mod mf_mp4;
pub mod overlay;

use crate::core::lifecycle::{WM_APP_RECORD_CLOSED, WM_APP_RECORD_SAVED};
use crate::core::theme::{apply_window_chrome, resolve_palette, rgb};
use crate::gfx::d2d::{ALIGN_CENTER, ALIGN_LEFT, D2dCanvas, VALIGN_CENTER};
use crate::modules::capture::RegionGrabber;
use crate::modules::record::audio::WasapiCaptureGuard;
use crate::modules::record::gif_enc::GifRecorder;
use crate::modules::record::mf_mp4::Mp4SinkWriter;
use crate::modules::record::overlay::RippleTracker;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect, PAINTSTRUCT,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetSystemMetrics, GetWindowLongPtrW, HCURSOR, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_SIZEALL,
    KillTimer, LWA_COLORKEY, LoadCursorW, PostMessageW, RegisterClassExW, SM_CXSCREEN,
    SM_CYSCREEN, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SendMessageW, SetCursor,
    SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_NCLBUTTONDOWN,
    WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

const REC_BAR_CLASS: PCWSTR = w!("SnowAirLite_RecordBar_v1");
const REC_BORDER_CLASS: PCWSTR = w!("SnowAirLite_RecordBorder_v1");
const BAR_W: f32 = 342.0;
const BAR_H: f32 = 44.0;
const TIMER_TICK_ID: usize = 1;
const BORDER_PAD: i32 = 3;
const TRANSPARENT_KEY: u32 = 0x00FF_00FF; // 品红透明镂空色键

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecFormat {
    Mp4,
    Gif,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BarZone {
    Drag,
    Format,
    Audio,
    Ripple,
    ToggleRec,
    Close,
}

struct RecordBarState {
    hwnd: HWND,
    border_hwnd: Option<HWND>,
    host_hwnd: HWND,
    canvas: Option<D2dCanvas>,
    dpi: f32,
    theme_mode: String,
    save_dir: PathBuf,
    // 选定的录屏屏幕物理像素矩形（偶数宽高对齐）
    rec_x: i32,
    rec_y: i32,
    rec_w: i32,
    rec_h: i32,
    format: RecFormat,
    system_audio: bool,
    ripple: bool,
    recording: bool,
    started_at: Option<Instant>,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    hover: Option<BarZone>,
    cur_arrow: HCURSOR,
    cur_hand: HCURSOR,
    cur_move: HCURSOR,
}

impl RecordBarState {
    fn px_to_dip(&self, px: i32) -> f32 {
        px as f32 * 96.0 / self.dpi.max(96.0)
    }

    fn hit_zone(x: f32) -> BarZone {
        if x < 92.0 {
            BarZone::Drag
        } else if x < 146.0 {
            BarZone::Format
        } else if x < 184.0 {
            BarZone::Audio
        } else if x < 222.0 {
            BarZone::Ripple
        } else if x < 306.0 {
            BarZone::ToggleRec
        } else {
            BarZone::Close
        }
    }

    fn start_recording(&mut self) {
        if self.recording {
            return;
        }
        let rx = self.rec_x;
        let ry = self.rec_y;
        let rw = (self.rec_w & !1).max(32);
        let rh = (self.rec_h & !1).max(32);
        let fmt = self.format;
        let want_audio = self.system_audio;
        let want_ripple = self.ripple;
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let ext = if fmt == RecFormat::Mp4 { "mp4" } else { "gif" };
        let out_path = self.save_dir.join(format!("Record_{ts}.{ext}"));

        self.stop_flag.store(false, Ordering::SeqCst);
        let stop = self.stop_flag.clone();
        let host_raw = self.host_hwnd.0 as isize;

        self.worker = Some(thread::spawn(move || {
            let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
            let _audio_guard = if want_audio && fmt == RecFormat::Mp4 {
                Some(WasapiCaptureGuard::start(true))
            } else {
                None
            };
            let mut tracker = RippleTracker::new();
            let fps: u32 = if fmt == RecFormat::Mp4 { 20 } else { 10 };
            let frame_interval = Duration::from_millis(1000 / fps as u64);

            let result: Result<(PathBuf, u64), String> = match RegionGrabber::new(rx, ry, rw, rh) {
                None => Err("初始化屏幕抓取器失败".to_string()),
                Some(mut grabber) => match fmt {
                    RecFormat::Mp4 => match Mp4SinkWriter::create(&out_path, rw as u32, rh as u32, fps) {
                        Ok(mut mp4) => {
                            let mut write_err: Option<String> = None;
                            let mut frames = 0u64;
                            while !stop.load(Ordering::Relaxed) {
                                let t0 = Instant::now();
                                if let Some(frame) = grabber.grab_mut() {
                                    if want_ripple {
                                        tracker.poll_and_render(frame, rx, ry, rw, rh);
                                    }
                                    if let Err(e) = mp4.write_bgra_frame(rw as u32, rh as u32, frame) {
                                        write_err = Some(e);
                                        break;
                                    }
                                    frames += 1;
                                }
                                let spent = t0.elapsed();
                                if spent < frame_interval {
                                    thread::sleep(frame_interval - spent);
                                }
                            }
                            match write_err {
                                Some(e) => Err(e),
                                None => mp4.finalize().map(|_| (out_path, frames)),
                            }
                        }
                        Err(e) => Err(e),
                    },
                    RecFormat::Gif => match GifRecorder::create(&out_path, rw as u32, rh as u32, fps) {
                        Ok(mut gif) => {
                            let mut frames = 0u64;
                            while !stop.load(Ordering::Relaxed) {
                                let t0 = Instant::now();
                                if let Some(frame) = grabber.grab_mut() {
                                    if want_ripple {
                                        tracker.poll_and_render(frame, rx, ry, rw, rh);
                                    }
                                    let _ = gif.push_bgra_frame(rw as u32, rh as u32, frame);
                                    frames += 1;
                                }
                                let spent = t0.elapsed();
                                if spent < frame_interval {
                                    thread::sleep(frame_interval - spent);
                                }
                            }
                            Ok((out_path, frames))
                        }
                        Err(e) => Err(e),
                    },
                },
            };

            if com_ok {
                unsafe {
                    CoUninitialize();
                }
            }

            let msg = match result {
                Ok((p, _)) => format!("录屏已保存：{}", p.display()),
                Err(e) => format!("录屏失败：{e}"),
            };
            let ptr = Box::into_raw(Box::new(msg));
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(host_raw as *mut std::ffi::c_void)),
                    WM_APP_RECORD_SAVED,
                    WPARAM(ptr as usize),
                    LPARAM(0),
                );
            }
        }));

        self.recording = true;
        self.started_at = Some(Instant::now());
        if let Some(bh) = self.border_hwnd {
            unsafe {
                // 录制开始：边界框切换为醒目红 (#EF4444)
                let _ = SetWindowLongPtrW(bh, GWLP_USERDATA, 1);
                let _ = InvalidateRect(Some(bh), None, false);
            }
        }
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_TICK_ID, 250, None);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn stop_recording(&mut self) {
        if !self.recording {
            return;
        }
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        self.recording = false;
        self.started_at = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TICK_ID);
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

        c.stroke_rounded_rect(rect(0.5, 0.5, BAR_W - 0.5, BAR_H - 0.5), 10.0, 1.0, pal.card_border);

        // 1. 左侧 6 点拖动手柄 + 状态红点 + 计时
        for row in 0..3 {
            let py = 14.0 + row as f32 * 6.0;
            c.fill_rounded_rect(rect(9.0, py, 11.5, py + 2.5), 1.2, pal.text_muted);
            c.fill_rounded_rect(rect(14.0, py, 16.5, py + 2.5), 1.2, pal.text_muted);
        }
        let dot_color = if self.recording { rgb(0xEF4444) } else { pal.accent };
        c.fill_rounded_rect(rect(24.0, 17.5, 33.0, 26.5), 4.5, dot_color);
        let secs = self.started_at.map(|t| t.elapsed().as_secs()).unwrap_or(0);
        let timer_text = format!("{:02}:{:02}", secs / 60, secs % 60);
        c.draw_text(
            &timer_text,
            &c.font_mono,
            rect(39.0, 8.0, 90.0, 36.0),
            pal.text_primary,
            ALIGN_LEFT,
            VALIGN_CENTER,
        );

        // 2. MP4 / GIF 药丸按钮
        let fmt_r = rect(94.0, 8.0, 144.0, 36.0);
        c.fill_rounded_rect(fmt_r, 7.0, pal.control_bg);
        c.stroke_rounded_rect(
            fmt_r,
            7.0,
            1.0,
            if self.hover == Some(BarZone::Format) && !self.recording {
                pal.accent
            } else {
                pal.control_border
            },
        );
        c.draw_text(
            if self.format == RecFormat::Mp4 { "MP4" } else { "GIF" },
            &c.font_mono,
            fmt_r,
            pal.text_primary,
            ALIGN_CENTER,
            VALIGN_CENTER,
        );

        // 3. 系统音矢量喇叭图标按钮
        let aud_r = rect(150.0, 8.0, 182.0, 36.0);
        if self.system_audio {
            c.fill_rounded_rect(aud_r, 7.0, pal.accent_soft_bg);
        } else if self.hover == Some(BarZone::Audio) {
            c.fill_rounded_rect(aud_r, 7.0, pal.rail_item_hover_bg);
        }
        draw_speaker_glyph(
            c,
            aud_r,
            self.system_audio,
            if self.system_audio { pal.accent } else { pal.text_muted },
        );

        // 4. 鼠标点击波纹同心圆矢量图标按钮
        let rip_r = rect(188.0, 8.0, 220.0, 36.0);
        if self.ripple {
            c.fill_rounded_rect(rip_r, 7.0, pal.accent_soft_bg);
        } else if self.hover == Some(BarZone::Ripple) {
            c.fill_rounded_rect(rip_r, 7.0, pal.rail_item_hover_bg);
        }
        draw_ripple_glyph(
            c,
            rip_r,
            if self.ripple { pal.accent } else { pal.text_muted },
        );

        // 5. 开始 / 停止按钮（图标 + 简短字）
        let act_r = rect(228.0, 8.0, 304.0, 36.0);
        c.fill_rounded_rect(
            act_r,
            7.0,
            if self.recording { rgb(0xDC2626) } else { pal.accent },
        );
        if self.recording {
            c.fill_rounded_rect(rect(240.0, 18.0, 248.0, 26.0), 1.5, rgb(0xFFFFFF));
            c.draw_text("停止", &c.font_body_medium, rect(252.0, 8.0, 300.0, 36.0), rgb(0xFFFFFF), ALIGN_LEFT, VALIGN_CENTER);
        } else {
            c.fill_rounded_rect(rect(240.0, 18.0, 248.0, 26.0), 4.0, pal.primary_btn_fg);
            c.draw_text("录制", &c.font_body_medium, rect(252.0, 8.0, 300.0, 36.0), pal.primary_btn_fg, ALIGN_LEFT, VALIGN_CENTER);
        }

        // 6. 关闭 × 图标
        let close_r = rect(310.0, 8.0, 336.0, 36.0);
        if self.hover == Some(BarZone::Close) {
            c.fill_rounded_rect(close_r, 6.0, pal.rail_item_hover_bg);
        }
        let ccx = (close_r.left + close_r.right) * 0.5;
        let ccy = (close_r.top + close_r.bottom) * 0.5;
        let xcol = if self.hover == Some(BarZone::Close) {
            rgb(0xEF4444)
        } else {
            pal.text_muted
        };
        c.draw_line(ccx - 4.5, ccy - 4.5, ccx + 4.5, ccy + 4.5, 1.6, xcol);
        c.draw_line(ccx + 4.5, ccy - 4.5, ccx - 4.5, ccy + 4.5, 1.6, xcol);

        if unsafe { c.rt.EndDraw(None, None) }.is_err() {
            self.canvas = None;
        }
    }
}

fn draw_speaker_glyph(c: &D2dCanvas, r: D2D_RECT_F, enabled: bool, col: D2D1_COLOR_F) {
    let cx = (r.left + r.right) * 0.5;
    let cy = (r.top + r.bottom) * 0.5;
    let body = [
        D2D_POINT_2F { x: cx - 6.0, y: cy - 2.5 },
        D2D_POINT_2F { x: cx - 2.5, y: cy - 2.5 },
        D2D_POINT_2F { x: cx + 1.5, y: cy - 6.0 },
        D2D_POINT_2F { x: cx + 1.5, y: cy + 6.0 },
        D2D_POINT_2F { x: cx - 2.5, y: cy + 2.5 },
        D2D_POINT_2F { x: cx - 6.0, y: cy + 2.5 },
    ];
    c.fill_polygon(&body, col);
    if enabled {
        c.draw_line(cx + 4.0, cy - 3.0, cx + 5.5, cy, 1.4, col);
        c.draw_line(cx + 5.5, cy, cx + 4.0, cy + 3.0, 1.4, col);
    } else {
        c.draw_line(cx - 6.0, cy - 6.0, cx + 6.5, cy + 6.5, 1.5, rgb(0xEF4444));
    }
}

fn draw_ripple_glyph(c: &D2dCanvas, r: D2D_RECT_F, col: D2D1_COLOR_F) {
    let cx = (r.left + r.right) * 0.5;
    let cy = (r.top + r.bottom) * 0.5;
    c.stroke_rounded_rect(rect(cx - 6.5, cy - 6.5, cx + 6.5, cy + 6.5), 6.5, 1.3, col);
    c.stroke_rounded_rect(rect(cx - 3.5, cy - 3.5, cx + 3.5, cy + 3.5), 3.5, 1.3, col);
    c.fill_rounded_rect(rect(cx - 1.3, cy - 1.3, cx + 1.3, cy + 1.3), 1.3, col);
}

impl Drop for RecordBarState {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        if let Some(bh) = self.border_hwnd.take() {
            unsafe {
                let _ = DestroyWindow(bh);
            }
        }
        self.canvas = None;
    }
}

/// 启动指定区域的悬浮录屏工具条 + 外侧高亮边界框（对标原版 CapVideo + ToolVideo）
pub fn open_recorder_for_region(
    host_hwnd: HWND,
    current: &mut Option<HWND>,
    save_dir: PathBuf,
    theme_mode: &str,
    default_format: &str,
    default_system_audio: bool,
    default_ripple: bool,
    rec_x: i32,
    rec_y: i32,
    rec_w: i32,
    rec_h: i32,
) {
    if let Some(hwnd) = *current {
        unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RecordBarState;
            if !ptr.is_null() && (*ptr).recording {
                (*ptr).stop_recording();
            } else {
                let _ = DestroyWindow(hwnd);
            }
        }
        return;
    }

    unsafe {
        let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };
        let cur_arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let cur_hand = LoadCursorW(None, IDC_HAND).unwrap_or(cur_arrow);
        let cur_move = LoadCursorW(None, IDC_SIZEALL).unwrap_or(cur_arrow);

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(rec_wnd_proc),
            hInstance: hinst.into(),
            hCursor: cur_arrow,
            lpszClassName: REC_BAR_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let wc_border = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(border_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: REC_BORDER_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc_border);

        let rw = (rec_w & !1).max(32);
        let rh = (rec_h & !1).max(32);

        // 1. 创建选区外侧 3px 透明穿透高亮边界框（永不入镜）
        let border_hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            REC_BORDER_CLASS,
            PCWSTR::null(),
            WS_POPUP,
            rec_x - BORDER_PAD,
            rec_y - BORDER_PAD,
            rw + BORDER_PAD * 2,
            rh + BORDER_PAD * 2,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .ok();
        if let Some(bh) = border_hwnd {
            let _ = SetLayeredWindowAttributes(bh, COLORREF(TRANSPARENT_KEY), 255, LWA_COLORKEY);
            let _ = ShowWindow(bh, SW_SHOWNOACTIVATE);
        }

        let init_fmt = if default_format.eq_ignore_ascii_case("GIF") {
            RecFormat::Gif
        } else {
            RecFormat::Mp4
        };
        let state = Box::new(RecordBarState {
            hwnd: HWND::default(),
            border_hwnd,
            host_hwnd,
            canvas: None,
            dpi: 96.0,
            theme_mode: theme_mode.to_string(),
            save_dir,
            rec_x,
            rec_y,
            rec_w: rw,
            rec_h: rh,
            format: init_fmt,
            system_audio: default_system_audio,
            ripple: default_ripple,
            recording: false,
            started_at: None,
            stop_flag: Arc::new(AtomicBool::new(false)),
            worker: None,
            hover: None,
            cur_arrow,
            cur_hand,
            cur_move,
        });
        let ptr = Box::into_raw(state);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            REC_BAR_CLASS,
            w!("SnowAirLite 录屏"),
            WS_POPUP,
            0,
            0,
            BAR_W as i32,
            BAR_H as i32,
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
        let w_px = (BAR_W * dpi / 96.0).round() as i32;
        let h_px = (BAR_H * dpi / 96.0).round() as i32;
        let sw = GetSystemMetrics(SM_CXSCREEN).max(800);
        let sh = GetSystemMetrics(SM_CYSCREEN).max(600);

        // 智能摆放：优先放在选区正下方外侧，空间不足放上方外侧，全屏则顶部居中
        let x = (rec_x + rw - w_px).max(rec_x).clamp(12, (sw - w_px - 12).max(12));
        let y = if rec_y + rh + h_px + 14 <= sh {
            rec_y + rh + 10
        } else if rec_y - h_px - 14 >= 0 {
            rec_y - h_px - 10
        } else {
            18
        };

        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, SWP_NOACTIVATE);
        apply_window_chrome(hwnd, resolve_palette(theme_mode).is_dark);
        let _ = ShowWindow(hwnd, SW_SHOW);
        *current = Some(hwnd);
    }
}

/// 透明镂空录制边界框窗口过程（0=冰川蓝准备态, 1=醒目红录制态）
unsafe extern "system" fn border_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
                let is_rec = GetWindowLongPtrW(hwnd, GWLP_USERDATA) != 0;
                // BGR 字节序：克制钴蓝 #2558B8 -> 0x00B8_5825；录制红 #EF4444 -> 0x0044_44EF
                let border_cr = if is_rec { 0x0044_44EF } else { 0x00B8_5825 };
                let b_brush = CreateSolidBrush(COLORREF(border_cr));
                let t_brush = CreateSolidBrush(COLORREF(TRANSPARENT_KEY));
                let _ = FillRect(hdc, &rc, b_brush);
                let inner = RECT {
                    left: rc.left + BORDER_PAD,
                    top: rc.top + BORDER_PAD,
                    right: (rc.right - BORDER_PAD).max(rc.left),
                    bottom: (rc.bottom - BORDER_PAD).max(rc.top),
                };
                let _ = FillRect(hdc, &inner, t_brush);
                let _ = DeleteObject(b_brush.into());
                let _ = DeleteObject(t_brush.into());
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe extern "system" fn rec_wnd_proc(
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RecordBarState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = state.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32);
                let next = Some(RecordBarState::hit_zone(x));
                if next != state.hover {
                    state.hover = next;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let cur = match state.hover {
                    Some(BarZone::Drag) => state.cur_move,
                    Some(_) => state.cur_hand,
                    None => state.cur_arrow,
                };
                SetCursor(Some(cur));
                LRESULT(1)
            }
            WM_LBUTTONDOWN => {
                let x = state.px_to_dip((lparam.0 & 0xFFFF) as i16 as i32);
                match RecordBarState::hit_zone(x) {
                    BarZone::Drag => {
                        let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(2)), Some(LPARAM(0)));
                    }
                    BarZone::Format if !state.recording => {
                        state.format = if state.format == RecFormat::Mp4 {
                            RecFormat::Gif
                        } else {
                            RecFormat::Mp4
                        };
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    BarZone::Audio if !state.recording => {
                        state.system_audio = !state.system_audio;
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    BarZone::Ripple if !state.recording => {
                        state.ripple = !state.ripple;
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    BarZone::ToggleRec => {
                        if state.recording {
                            state.stop_recording();
                        } else {
                            state.start_recording();
                        }
                    }
                    BarZone::Close => {
                        if state.recording {
                            state.stop_recording();
                        } else {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    _ => {}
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
                let _ = KillTimer(Some(hwnd), TIMER_TICK_ID);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                let _ = PostMessageW(Some(host), WM_APP_RECORD_CLOSED, WPARAM(0), LPARAM(0));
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
