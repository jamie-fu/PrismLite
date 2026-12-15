//! 系统托盘图标与原生 Win32 右键菜单 (Shell_NotifyIconW)
//! - 使用原创蓝白折纸棱镜图标
//! - 自动监听 TaskbarCreated 消息，Explorer 重启后无感恢复托盘图标
//! - 零重型 UI 依赖，右键菜单使用系统原生菜单，打开即用、关闭即销毁

use crate::config::AppConfig;
use crate::core::lifecycle::{WM_APP_TRAY, load_app_icon};
use std::mem::size_of;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, HICON, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterWindowMessageW,
    SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTBUTTON, TPM_RETURNCMD, TPM_RIGHTALIGN,
    TrackPopupMenuEx, WM_NULL,
};
use windows::core::{PCWSTR, w};

const TRAY_ICON_ID: u32 = 1;

// 托盘菜单命令 ID
pub const CMD_OPEN_SETTINGS: u32 = 1001;
pub const CMD_SCREENSHOT: u32 = 1002;
pub const CMD_RECORD: u32 = 1003;
pub const CMD_SEARCH: u32 = 1004;
pub const CMD_CLIPBOARD: u32 = 1005;
pub const CMD_TRANSLATE: u32 = 1006;
pub const CMD_TOGGLE_BLUELIGHT: u32 = 1007;
pub const CMD_TOGGLE_EYECARE_PAUSE: u32 = 1008;
pub const CMD_CHECK_UPDATE: u32 = 1009;
pub const CMD_EXIT: u32 = 1099;

pub struct TrayIcon {
    hwnd: HWND,
    hicon: Option<HICON>,
    taskbar_created_msg: u32,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, cfg: &AppConfig) -> Self {
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let hicon = load_app_icon(16);
        let tray = Self {
            hwnd,
            hicon,
            taskbar_created_msg,
        };
        tray.add(cfg);
        tray
    }

    pub fn taskbar_created_msg(&self) -> u32 {
        self.taskbar_created_msg
    }

    pub fn add(&self, cfg: &AppConfig) {
        let mut nid = self.base_nid();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        if let Some(icon) = self.hicon {
            nid.hIcon = icon;
        }
        write_wide_buf(&mut nid.szTip, &Self::build_tooltip(cfg));
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
    }

    pub fn update_tooltip(&self, cfg: &AppConfig) {
        let mut nid = self.base_nid();
        nid.uFlags = NIF_TIP;
        write_wide_buf(&mut nid.szTip, &Self::build_tooltip(cfg));
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    /// 弹出轻量系统气泡提示（供热键冲突或里程碑占位反馈）
    pub fn show_balloon(&self, title: &str, body: &str) {
        let mut nid = self.base_nid();
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = NIIF_INFO;
        write_wide_buf(&mut nid.szInfoTitle, title);
        write_wide_buf(&mut nid.szInfo, body);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    /// 弹出原生 Win32 右键菜单并返回用户选中的命令 ID（0 表示取消）
    pub fn show_context_menu(
        &self,
        cfg: &AppConfig,
        eye_paused: bool,
        eye_remaining_sec: u32,
        mem_mb: f64,
    ) -> u32 {
        unsafe {
            let Ok(hmenu) = CreatePopupMenu() else {
                return 0;
            };

            let mode_text = if cfg.portable_mode {
                "便携模式"
            } else {
                "标准模式"
            };
            let header = format!("棱光 PrismLite · {:.1} MB ({})", mem_mb, mode_text);
            append_item(hmenu, MF_STRING | MF_GRAYED, 0, &header);
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

            append_item(hmenu, MF_STRING, CMD_OPEN_SETTINGS as usize, "打开控制面板");
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

            append_item(
                hmenu,
                MF_STRING,
                CMD_SCREENSHOT as usize,
                &format!("截图与标注\t{}", cfg.hotkeys.screenshot),
            );
            append_item(
                hmenu,
                MF_STRING,
                CMD_RECORD as usize,
                &format!("屏幕录制\t{}", cfg.hotkeys.record),
            );
            append_item(
                hmenu,
                MF_STRING,
                CMD_SEARCH as usize,
                &format!("快捷搜索\t{}", cfg.hotkeys.search),
            );
            append_item(
                hmenu,
                MF_STRING,
                CMD_TRANSLATE as usize,
                &format!("快捷翻译 / OCR\t{}", cfg.hotkeys.translate),
            );
            append_item(
                hmenu,
                MF_STRING,
                CMD_CLIPBOARD as usize,
                &format!("历史与剪切板 ({}条)\t{}", cfg.clipboard_capacity, cfg.hotkeys.clipboard),
            );

            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

            let blue_flags = if cfg.eye_care.blue_light_enabled {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            append_item(
                hmenu,
                blue_flags,
                CMD_TOGGLE_BLUELIGHT as usize,
                &format!(
                    "硬件防蓝光 ({}K)",
                    if cfg.eye_care.blue_light_enabled {
                        cfg.eye_care.color_temp_k
                    } else {
                        6500
                    }
                ),
            );

            let pause_label = if !cfg.eye_care.enabled {
                "护眼远眺提醒（已关闭）".to_string()
            } else if eye_paused {
                "恢复 20-20-20 护眼提醒（已暂停）".to_string()
            } else {
                format!(
                    "暂停护眼提醒（剩余 {:02}:{:02}）",
                    eye_remaining_sec / 60,
                    eye_remaining_sec % 60
                )
            };
            let pause_flags = if !cfg.eye_care.enabled {
                MF_STRING | MF_GRAYED
            } else {
                MF_STRING
            };
            append_item(
                hmenu,
                pause_flags,
                CMD_TOGGLE_EYECARE_PAUSE as usize,
                &pause_label,
            );

            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(
                hmenu,
                MF_STRING,
                CMD_CHECK_UPDATE as usize,
                concat!("检查更新 (v", env!("CARGO_PKG_VERSION"), ")"),
            );
            append_item(hmenu, MF_STRING, CMD_EXIT as usize, "退出 棱光 PrismLite");

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);

            let cmd = TrackPopupMenuEx(
                hmenu,
                (TPM_RETURNCMD | TPM_LEFTBUTTON | TPM_RIGHTALIGN | TPM_BOTTOMALIGN).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            );

            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(hmenu);

            if cmd.as_bool() {
                cmd.0 as u32
            } else {
                0
            }
        }
    }

    fn base_nid(&self) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW::default();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_ID;
        nid
    }

    fn build_tooltip(cfg: &AppConfig) -> String {
        let mode = if cfg.portable_mode { "便携" } else { "标准" };
        let blue = if cfg.eye_care.blue_light_enabled {
            format!(" · 防蓝光{}K", cfg.eye_care.color_temp_k)
        } else {
            String::new()
        };
        format!("棱光 PrismLite ({mode}){blue}\n左键打开控制面板 · 右键快捷菜单")
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            let nid = self.base_nid();
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            if let Some(icon) = self.hicon.take() {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

unsafe fn append_item(
    hmenu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS,
    id: usize,
    text: &str,
) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = AppendMenuW(hmenu, flags, id, PCWSTR(wide.as_ptr()));
    }
}

fn write_wide_buf(dst: &mut [u16], text: &str) {
    dst.fill(0);
    if dst.len() <= 1 {
        return;
    }
    let max_chars = dst.len() - 1;
    for (slot, ch) in dst.iter_mut().take(max_chars).zip(text.encode_utf16()) {
        *slot = ch;
    }
}
