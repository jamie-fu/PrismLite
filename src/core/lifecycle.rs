//! 生命周期与极致低内存管理：
//! - 单实例互斥锁（重复启动时自动唤起已有实例的控制面板）
//! - 实时查询进程工作集（MB）
//! - 会话关闭后克制回收进程冷页工作集
//! - 零外部依赖加载编译期生成的折纸棱镜图标（支持 .res 资源与内存 ICO 双路径）

use std::mem::size_of;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HMODULE, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::SetProcessWorkingSetSizeEx;
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, FindWindowExW, HICON, HWND_MESSAGE, IMAGE_ICON, LR_DEFAULTCOLOR,
    LoadImageW, LookupIconIdFromDirectoryEx, PostMessageW, WM_APP,
};
use windows::core::{PCWSTR, w};

/// 隐藏消息窗口类名（用于单实例二次启动通信）
pub const HOST_WINDOW_CLASS: PCWSTR = w!("SnowAirLite_HostMsgWnd_v1");

/// 自定义消息：唤起设置主窗
pub const WM_APP_SHOW_SETTINGS: u32 = WM_APP + 1;
/// 自定义消息：系统托盘回调
pub const WM_APP_TRAY: u32 = WM_APP + 2;
/// 自定义消息：设置窗已彻底关闭并销毁，通知主控端清理句柄并安排轻度内存回收
pub const WM_APP_SETTINGS_CLOSED: u32 = WM_APP + 3;
/// 自定义消息：设置窗内修改了配置，通知主控端刷新热键/托盘状态
pub const WM_APP_CONFIG_CHANGED: u32 = WM_APP + 4;
/// 自定义消息：暂停/恢复全局热键（WPARAM=1 暂停以录制新热键，WPARAM=0 恢复）
pub const WM_APP_SUSPEND_HOTKEYS: u32 = WM_APP + 6;
/// 自定义消息：设置窗内点击触发功能演示或入口
pub const WM_APP_TRIGGER_ACTION: u32 = WM_APP + 5;
/// 自定义消息：M2 Ctrl+V 连按换条步骤与落定
pub const WM_APP_CLIP_CYCLE_STEP: u32 = WM_APP + 10;
pub const WM_APP_CLIP_CYCLE_COMMIT: u32 = WM_APP + 11;
pub const WM_APP_CLIP_POPUP_ACTION: u32 = WM_APP + 12;
pub const WM_APP_CLIP_POPUP_CLOSED: u32 = WM_APP + 13;
/// 自定义消息：M3 护眼预告卡与全屏遮罩回调
pub const WM_APP_EYECARE_ACTION: u32 = WM_APP + 20;
/// 自定义消息：设置窗手动预览护眼预告卡(1)、20s遮罩(2)、日落渐暖体验(3)
pub const WM_APP_PREVIEW_EYECARE: u32 = WM_APP + 21;
/// 自定义消息：M4 极速找文件关闭与路径联动剪切板
pub const WM_APP_SEARCH_CLOSED: u32 = WM_APP + 30;
pub const WM_APP_SEARCH_COPY_PATH: u32 = WM_APP + 31;
/// 自定义消息：M5 截图结果与关闭
pub const WM_APP_CAPTURE_CLOSED: u32 = WM_APP + 40;
pub const WM_APP_CAPTURE_RESULT: u32 = WM_APP + 41;
pub const WM_APP_PIN_ACTION: u32 = WM_APP + 42;
/// 自定义消息：M5 离线 OCR / 原位译文回调
pub const WM_APP_OCR_CLOSED: u32 = WM_APP + 50;
pub const WM_APP_OCR_COPY_TEXT: u32 = WM_APP + 51;
pub const WM_APP_OCR_READY: u32 = WM_APP + 52;
/// 自定义消息：后台检查更新完成
pub const WM_APP_UPDATE_CHECK_DONE: u32 = WM_APP + 60;
/// 自定义消息：任意文本框输入即译（Alt+T 或连按 3 次空格）
pub const WM_APP_INPUT_TRANSLATE: u32 = WM_APP + 53;
/// 自定义消息：控制面板「快捷翻译」页面内异步翻译结果回传
pub const WM_APP_PANEL_TRANSLATE_DONE: u32 = WM_APP + 54;
/// 自定义消息：控制面板内历史记录操作（置顶/删除/清空/复制）
pub const WM_APP_HISTORY_MUTATED: u32 = WM_APP + 55;
/// 自定义消息：M5 录屏保存与关闭
pub const WM_APP_RECORD_CLOSED: u32 = WM_APP + 60;
pub const WM_APP_RECORD_SAVED: u32 = WM_APP + 61;

/// 编译期由 build.rs 生成的原创蓝白折纸棱镜 ICO 字节流（兜底与托盘复用）
const EMBEDDED_APP_ICO: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/app_icon.ico"));

/// 单实例守卫，Drop 时释放系统 Mutex 句柄
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    /// 尝试占用单实例互斥锁；若已有实例运行，则向其发送唤起设置窗消息并返回 None
    pub fn acquire_or_notify_existing() -> Option<Self> {
        unsafe {
            let Ok(handle) =
                CreateMutexW(None, false, w!("Local\\SnowAirLite_SingleInstance_v1"))
            else {
                return None;
            };
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                // HWND_MESSAGE 隐藏消息窗口必须用 FindWindowExW(Some(HWND_MESSAGE), ...) 查找
                if let Ok(existing) = FindWindowExW(
                    Some(HWND_MESSAGE),
                    None,
                    HOST_WINDOW_CLASS,
                    PCWSTR::null(),
                ) {
                    if !existing.0.is_null() {
                        let _ = PostMessageW(
                            Some(existing),
                            WM_APP_SHOW_SETTINGS,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                return None;
            }
            Some(Self { handle })
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// 尽早在程序入口启用 PerMonitorV2 DPI 感知（即使未链接 .res 清单也能高清锐利渲染）
pub fn init_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// 查询当前进程 WorkingSet（单位：MB），用于侧栏与托盘实时监控低内存指标
pub fn current_working_set_mb() -> f64 {
    unsafe {
        let mut pmc = PROCESS_MEMORY_COUNTERS::default();
        pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb).is_ok() {
            pmc.WorkingSetSize as f64 / (1024.0 * 1024.0)
        } else {
            0.0
        }
    }
}

/// 克制地提示系统回收不再使用的冷内存页（仅在所有 UI 窗口关闭并 Drop COM/D2D 后延迟调用一次）
pub fn trim_working_set() {
    unsafe {
        let proc = GetCurrentProcess();
        let _ = SetProcessWorkingSetSizeEx(proc, usize::MAX, usize::MAX, Default::default());
        let _ = EmptyWorkingSet(proc);
    }
}

/// 加载指定像素尺寸的原创折纸棱镜 HICON（优先从 PE 资源加载，失败时从内嵌 ICO 字节流构造）
pub fn load_app_icon(desired_px: i32) -> Option<HICON> {
    unsafe {
        if let Ok(hmodule) = GetModuleHandleW(PCWSTR::null()) {
            let res_id = PCWSTR(1usize as *const u16);
            if let Ok(handle) = LoadImageW(
                Some(hmodule.into()),
                res_id,
                IMAGE_ICON,
                desired_px,
                desired_px,
                LR_DEFAULTCOLOR,
            ) {
                if !handle.0.is_null() {
                    return Some(HICON(handle.0));
                }
            }
        }
        create_icon_from_ico_bytes(EMBEDDED_APP_ICO, desired_px)
    }
}

/// 从标准 .ico 内存缓冲创建 HICON（完全不依赖磁盘文件或外部库）
unsafe fn create_icon_from_ico_bytes(ico: &[u8], desired_px: i32) -> Option<HICON> {
    if ico.len() < 22 {
        return None;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if count == 0 {
        return None;
    }

    // 遍历 ICONDIRENTRY 寻找最接近 desired_px 的条目
    let mut best_entry: Option<(usize, usize)> = None;
    let mut best_diff = i32::MAX;
    for i in 0..count {
        let base = 6 + i * 16;
        if base + 16 > ico.len() {
            break;
        }
        let w = if ico[base] == 0 { 256 } else { ico[base] as i32 };
        let bytes_in_res = u32::from_le_bytes([
            ico[base + 8],
            ico[base + 9],
            ico[base + 10],
            ico[base + 11],
        ]) as usize;
        let image_offset = u32::from_le_bytes([
            ico[base + 12],
            ico[base + 13],
            ico[base + 14],
            ico[base + 15],
        ]) as usize;
        if image_offset + bytes_in_res <= ico.len() {
            let diff = (w - desired_px).abs();
            if diff < best_diff {
                best_diff = diff;
                best_entry = Some((image_offset, bytes_in_res));
            }
        }
    }

    let (offset, len) = best_entry?;
    let slice = &ico[offset..offset + len];
    let _ = (HMODULE::default(), HWND::default(), LookupIconIdFromDirectoryEx);
    unsafe {
        CreateIconFromResourceEx(
            slice,
            true,
            0x0003_0000,
            desired_px,
            desired_px,
            LR_DEFAULTCOLOR,
        )
        .ok()
    }
}
