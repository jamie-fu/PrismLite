//! 系统浅/深色主题监听与「雪棱轻玻 (Frosted Prism)」原创配色 Token
//! 100% 还原 SnowAirLite v4 设计蓝图：冰川钴蓝 #1D6FF2 / 天蓝 #4DA3FF + 轻磨砂双栏质感

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows::core::w;

/// 将 0xRRGGBB 转换为 Direct2D 颜色
#[inline]
pub const fn rgb(hex: u32) -> D2D1_COLOR_F {
    rgba(hex, 1.0)
}

#[inline]
pub const fn rgba(hex: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a,
    }
}

/// 完整浅/深色配色表（直接对齐 v4 Frosted Prism 视觉规范）
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub is_dark: bool,
    // 左侧磨砂导航轨与右侧轻磨砂画布
    pub rail_bg: D2D1_COLOR_F,
    pub rail_border: D2D1_COLOR_F,
    pub rail_item_active_bg: D2D1_COLOR_F,
    pub rail_item_hover_bg: D2D1_COLOR_F,
    pub canvas_bg: D2D1_COLOR_F,
    // 分组白卡 / 暗卡
    pub card_bg: D2D1_COLOR_F,
    pub card_border: D2D1_COLOR_F,
    // 行容器、分段轨道与控件
    pub group_border: D2D1_COLOR_F,
    pub divider: D2D1_COLOR_F,
    pub segment_track: D2D1_COLOR_F,
    pub segment_active: D2D1_COLOR_F,
    pub control_bg: D2D1_COLOR_F,
    pub control_border: D2D1_COLOR_F,
    pub control_hover_border: D2D1_COLOR_F,
    // 文字层级
    pub text_primary: D2D1_COLOR_F,
    pub text_body: D2D1_COLOR_F,
    pub text_secondary: D2D1_COLOR_F,
    pub text_muted: D2D1_COLOR_F,
    // 品牌强调色（冰川钴蓝 #1D6FF2 / 深色 #4DA3FF）
    pub accent: D2D1_COLOR_F,
    pub accent_hover: D2D1_COLOR_F,
    pub accent_blade2: D2D1_COLOR_F,
    pub accent_soft_bg: D2D1_COLOR_F,
    // 功能强调色
    pub sage: D2D1_COLOR_F,
    pub amber: D2D1_COLOR_F,
    pub amber_soft_bg: D2D1_COLOR_F,
    pub danger: D2D1_COLOR_F,
    // 气泡与按钮
    pub switch_off: D2D1_COLOR_F,
    pub primary_btn_bg: D2D1_COLOR_F,
    pub primary_btn_fg: D2D1_COLOR_F,
    pub source_bubble_bg: D2D1_COLOR_F,
}

impl Palette {
    pub const LIGHT: Self = Self {
        is_dark: false,
        rail_bg: rgb(0xECEFF4),
        rail_border: rgba(0x000000, 0.07),
        rail_item_active_bg: rgb(0xFFFFFF),
        rail_item_hover_bg: rgba(0xFFFFFF, 0.58),
        canvas_bg: rgb(0xF6F8FB),
        card_bg: rgb(0xFFFFFF),
        card_border: rgba(0x0F172A, 0.075),
        group_border: rgba(0x0F172A, 0.07),
        divider: rgba(0x0F172A, 0.06),
        segment_track: rgba(0x0F172A, 0.055),
        segment_active: rgb(0xFFFFFF),
        control_bg: rgb(0xF5F5F7),
        control_border: rgba(0x0F172A, 0.095),
        control_hover_border: rgb(0x1D6FF2),
        text_primary: rgb(0x181B22),
        text_body: rgb(0x4B5362),
        text_secondary: rgb(0x57606F),
        text_muted: rgb(0x8C95A4),
        accent: rgb(0x1D6FF2),
        accent_hover: rgb(0x155CD1),
        accent_blade2: rgb(0x60B5FF),
        accent_soft_bg: rgba(0x1D6FF2, 0.10),
        sage: rgb(0x10B981),
        amber: rgb(0xF59E0B),
        amber_soft_bg: rgba(0xF59E0B, 0.13),
        danger: rgb(0xFF3B30),
        switch_off: rgba(0x000000, 0.14),
        primary_btn_bg: rgb(0x1D6FF2),
        primary_btn_fg: rgb(0xFFFFFF),
        source_bubble_bg: rgb(0x1C212B),
    };

    pub const DARK: Self = Self {
        is_dark: true,
        rail_bg: rgb(0x1C2028),
        rail_border: rgba(0xFFFFFF, 0.08),
        rail_item_active_bg: rgb(0x272D38),
        rail_item_hover_bg: rgba(0xFFFFFF, 0.05),
        canvas_bg: rgb(0x171A21),
        card_bg: rgb(0x232730),
        card_border: rgba(0xFFFFFF, 0.085),
        group_border: rgba(0xFFFFFF, 0.085),
        divider: rgba(0xFFFFFF, 0.07),
        segment_track: rgba(0xFFFFFF, 0.08),
        segment_active: rgb(0x3A4150),
        control_bg: rgb(0x2B303C),
        control_border: rgba(0xFFFFFF, 0.12),
        control_hover_border: rgb(0x4DA3FF),
        text_primary: rgb(0xF2F4F8),
        text_body: rgb(0xC8D0DC),
        text_secondary: rgb(0x969FAE),
        text_muted: rgb(0x6E7685),
        accent: rgb(0x4DA3FF),
        accent_hover: rgb(0x1D6FF2),
        accent_blade2: rgb(0x7DC3FF),
        accent_soft_bg: rgba(0x4DA3FF, 0.16),
        sage: rgb(0x10B981),
        amber: rgb(0xF59E0B),
        amber_soft_bg: rgba(0xF59E0B, 0.18),
        danger: rgb(0xFF453A),
        switch_off: rgba(0xFFFFFF, 0.18),
        primary_btn_bg: rgb(0x1D6FF2),
        primary_btn_fg: rgb(0xFFFFFF),
        source_bubble_bg: rgb(0x1D6FF2),
    };
}

/// 查询 Windows 注册表判断是否处于浅色模式 (AppsUseLightTheme == 1)
pub fn system_prefers_dark() -> bool {
    unsafe {
        let mut value: u32 = 1;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut std::ffi::c_void),
            Some(&mut size),
        );
        if status.is_ok() {
            value == 0
        } else {
            false
        }
    }
}

/// 根据配置中的 theme ("system" | "light" | "dark") 解析最终配色表
pub fn resolve_palette(theme_mode: &str) -> Palette {
    let dark = match theme_mode {
        "dark" => true,
        "light" => false,
        _ => system_prefers_dark(),
    };
    if dark {
        Palette::DARK
    } else {
        Palette::LIGHT
    }
}

/// 为原生 Win32 顶层窗口应用 Win10/11 沉浸式深浅色标题栏与 Win11 原生圆角
pub fn apply_window_chrome(hwnd: HWND, dark: bool) {
    unsafe {
        let use_dark: i32 = if dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &use_dark as *const i32 as *const std::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );

        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const DWM_WINDOW_CORNER_PREFERENCE as *const std::ffi::c_void,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
    }
}
