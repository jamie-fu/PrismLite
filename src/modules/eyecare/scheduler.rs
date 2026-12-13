//! 20-20-20 护眼调度器
//! - GetLastInputInfo 监听用户空闲时长：离开电脑超过阈值自动重置倒计时
//! - SHQueryUserNotificationState 全屏免打扰探测：全屏视频/游戏/演示/录屏时自动静默顺延

use crate::config::EyeCareConfig;
use std::mem::size_of;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
    SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::PWSTR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchedulerTick {
    Idle,
    TriggerPreview,
}

pub struct EyeCareScheduler {
    remaining_sec: u32,
    paused: bool,
    overlay_active: bool,
    /// 手动「体验日落提醒」演示剩余秒数（0 表示非演示态）
    sunset_demo_sec: u32,
}

impl EyeCareScheduler {
    pub fn new(cfg: &EyeCareConfig) -> Self {
        Self {
            remaining_sec: cfg.work_interval_min.max(1) * 60,
            paused: false,
            overlay_active: false,
            sunset_demo_sec: 0,
        }
    }

    /// 启动/取消 5 秒真实显卡日落渐暖演示
    pub fn toggle_sunset_demo(&mut self) -> bool {
        if self.sunset_demo_sec > 0 {
            self.sunset_demo_sec = 0;
            false
        } else {
            self.sunset_demo_sec = 5;
            true
        }
    }

    pub fn is_sunset_demo(&self) -> bool {
        self.sunset_demo_sec > 0
    }

    /// 计算当前应叠加的日落渐暖偏移量（单位：K，0 表示未进入日落期）
    pub fn sunset_warm_offset_k(&self, cfg: &EyeCareConfig) -> u32 {
        if self.sunset_demo_sec > 0 {
            return 1400;
        }
        if !cfg.enabled || !cfg.sunset_cue_enabled || self.paused || self.overlay_active {
            return 0;
        }
        let lead_sec = cfg.sunset_lead_min.max(1) * 60;
        if self.remaining_sec <= lead_sec {
            let progress = (1.0 - self.remaining_sec as f32 / lead_sec as f32).clamp(0.0, 1.0);
            (progress * cfg.sunset_warm_shift_k as f32).round() as u32
        } else {
            0
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn toggle_pause(&mut self) -> bool {
        self.paused = !self.paused;
        self.paused
    }

    pub fn remaining_sec(&self) -> u32 {
        self.remaining_sec
    }

    pub fn set_overlay_active(&mut self, active: bool) {
        self.overlay_active = active;
    }

    pub fn reset(&mut self, cfg: &EyeCareConfig) {
        self.remaining_sec = cfg.work_interval_min.max(1) * 60;
        self.overlay_active = false;
    }

    pub fn snooze_5min(&mut self) {
        self.remaining_sec = 5 * 60;
        self.overlay_active = false;
    }

    /// 每秒由主消息循环的 1s 定时器驱动一次（纯整数计算，零额外线程）
    pub fn tick_1s(&mut self, cfg: &EyeCareConfig, is_recording: bool) -> SchedulerTick {
        if self.sunset_demo_sec > 0 {
            self.sunset_demo_sec -= 1;
        }

        if !cfg.enabled || self.paused || self.overlay_active {
            return SchedulerTick::Idle;
        }

        // 1. 检测离开电脑空闲时间：超过 idle_reset_min 自动重置计时
        let idle_sec = system_idle_seconds();
        if idle_sec >= cfg.idle_reset_min.max(1) * 60 {
            self.remaining_sec = cfg.work_interval_min.max(1) * 60;
            return SchedulerTick::Idle;
        }

        // 2. 全屏免打扰或录屏期间自动静默顺延（保留至少 60 秒缓冲，避免一退出全屏瞬间突袭）
        if is_recording || (cfg.fullscreen_dnd && is_fullscreen_busy()) {
            if self.remaining_sec <= 60 {
                self.remaining_sec = 60;
            }
            return SchedulerTick::Idle;
        }

        if self.remaining_sec <= 1 {
            self.overlay_active = true;
            self.remaining_sec = cfg.work_interval_min.max(1) * 60;
            return SchedulerTick::TriggerPreview;
        }

        self.remaining_sec -= 1;
        SchedulerTick::Idle
    }
}

/// 通过 Win32 GetLastInputInfo 获取距离上次键鼠操作的秒数
fn system_idle_seconds() -> u32 {
    unsafe {
        let mut info = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut info).as_bool() {
            let now = GetTickCount();
            let diff_ms = now.wrapping_sub(info.dwTime);
            diff_ms / 1000
        } else {
            0
        }
    }
}

/// 专业修图 / 剪辑 / 设计软件或全屏游戏时自动临时恢复 6500K 原色，切出后自动恢复暖光
pub fn should_bypass_blue_light(cfg: &EyeCareConfig) -> bool {
    if cfg.fullscreen_dnd && is_fullscreen_busy() {
        return true;
    }
    is_color_critical_foreground()
}

fn is_color_critical_foreground() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return false;
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == 0 {
            return false;
        }
        let Ok(proc) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            proc,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(proc);
        if !ok || len == 0 {
            return false;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let exe = path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        const COLOR_APPS: &[&str] = &[
            "photoshop.exe",
            "lightroom.exe",
            "lightroomcc.exe",
            "illustrator.exe",
            "adobe premiere pro.exe",
            "afterfx.exe",
            "resolve.exe",
            "jianyingpro.exe",
            "capcut.exe",
            "figma.exe",
            "blender.exe",
            "krita.exe",
            "gimp-2.10.exe",
            "gimp-3.exe",
            "affinityphoto2.exe",
            "affinitydesigner2.exe",
        ];
        COLOR_APPS.iter().any(|&a| exe == a)
    }
}

/// 通过 SHQueryUserNotificationState 检测 D3D 全屏游戏、演示模式或全屏播放器
fn is_fullscreen_busy() -> bool {
    unsafe {
        match SHQueryUserNotificationState() {
            Ok(state) => {
                state == QUNS_RUNNING_D3D_FULL_SCREEN
                    || state == QUNS_BUSY
                    || state == QUNS_PRESENTATION_MODE
            }
            Err(_) => false,
        }
    }
}
