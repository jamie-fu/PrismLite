//! 系统浅/深色主题监听与全局唯一主题强调色（accent_theme）引擎
//! - 提供 4 套独立于浅/深色模式的克制配色：石墨曜黑（默认）/ 青釉松石 / 烟靛灰紫 / 经典钴蓝
//! - 除语义危险红（danger）外，常规控件/开关/滑块/选框统一跟随当前强调色

use std::sync::atomic::{AtomicU8, Ordering};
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
        rail_bg: rgb(0xF3F3F5),
        rail_border: rgba(0x18181B, 0.08),
        rail_item_active_bg: rgb(0xFFFFFF),
        rail_item_hover_bg: rgba(0xFFFFFF, 0.68),
        canvas_bg: rgb(0xF9F9FB),
        card_bg: rgb(0xFFFFFF),
        card_border: rgba(0x18181B, 0.08),
        group_border: rgba(0x18181B, 0.08),
        divider: rgba(0x18181B, 0.065),
        segment_track: rgba(0x18181B, 0.06),
        segment_active: rgb(0xFFFFFF),
        control_bg: rgb(0xF4F4F6),
        control_border: rgba(0x18181B, 0.11),
        control_hover_border: rgb(0x18181B),
        text_primary: rgb(0x18181B),
        text_body: rgb(0x3F3F46),
        text_secondary: rgb(0x52525B),
        text_muted: rgb(0x71717A),
        accent: rgb(0x18181B),
        accent_hover: rgb(0x27272A),
        accent_blade2: rgb(0x63636B),
        accent_soft_bg: rgba(0x18181B, 0.07),
        sage: rgb(0x15803D),
        amber: rgb(0xC87D20),
        amber_soft_bg: rgba(0xC87D20, 0.11),
        danger: rgb(0xDC2626),
        switch_off: rgba(0x18181B, 0.16),
        primary_btn_bg: rgb(0x18181B),
        primary_btn_fg: rgb(0xFFFFFF),
        source_bubble_bg: rgb(0x18181B),
    };

    pub const DARK: Self = Self {
        is_dark: true,
        rail_bg: rgb(0x141416),
        rail_border: rgba(0xFFFFFF, 0.075),
        rail_item_active_bg: rgb(0x202024),
        rail_item_hover_bg: rgba(0xFFFFFF, 0.05),
        canvas_bg: rgb(0x0E0E10),
        card_bg: rgb(0x1A1A1D),
        card_border: rgba(0xFFFFFF, 0.085),
        group_border: rgba(0xFFFFFF, 0.085),
        divider: rgba(0xFFFFFF, 0.065),
        segment_track: rgba(0xFFFFFF, 0.07),
        segment_active: rgb(0x2C2C32),
        control_bg: rgb(0x232327),
        control_border: rgba(0xFFFFFF, 0.12),
        control_hover_border: rgb(0xE4E4E7),
        text_primary: rgb(0xF4F4F5),
        text_body: rgb(0xD4D4D8),
        text_secondary: rgb(0xA1A1AA),
        text_muted: rgb(0x71717A),
        accent: rgb(0xF4F4F5),
        accent_hover: rgb(0xE4E4E7),
        accent_blade2: rgb(0x8E8E98),
        accent_soft_bg: rgba(0xFFFFFF, 0.09),
        sage: rgb(0x22C55E),
        amber: rgb(0xE2A14B),
        amber_soft_bg: rgba(0xE2A14B, 0.16),
        danger: rgb(0xEF4444),
        switch_off: rgba(0xFFFFFF, 0.16),
        primary_btn_bg: rgb(0xE4E4E7),
        primary_btn_fg: rgb(0x18181B),
        source_bubble_bg: rgb(0x27272A),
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

/// 当前全局激活的主题配色编码：0=ink（石墨曜黑）, 1=teal（青釉松石）, 2=indigo（烟靛灰紫）, 3=blue（经典钴蓝）
static ACTIVE_ACCENT: AtomicU8 = AtomicU8::new(0);

/// 将配置名称转换为内部编码
pub fn accent_code_from_name(name: &str) -> u8 {
    match name {
        "teal" => 1,
        "indigo" => 2,
        "blue" => 3,
        _ => 0,
    }
}

/// 更新全局激活的主题强调色（实时生效，无需重启）
pub fn set_active_accent(name: &str) {
    ACTIVE_ACCENT.store(accent_code_from_name(name), Ordering::Relaxed);
}

/// 按主题编码与浅/深色模式计算强调色组
/// 返回：(accent, accent_hover, accent_blade2, accent_soft_bg, primary_btn_bg, primary_btn_fg)
pub fn accent_colors(
    code: u8,
    dark: bool,
) -> (
    D2D1_COLOR_F,
    D2D1_COLOR_F,
    D2D1_COLOR_F,
    D2D1_COLOR_F,
    D2D1_COLOR_F,
    D2D1_COLOR_F,
) {
    match (code, dark) {
        // 1: 青釉松石（护眼）
        (1, false) => (
            rgb(0x0F766E),
            rgb(0x115E59),
            rgb(0x3E9C94),
            rgba(0x0F766E, 0.09),
            rgb(0x0F766E),
            rgb(0xFFFFFF),
        ),
        (1, true) => (
            rgb(0x2FA8A0),
            rgb(0x4CC2BA),
            rgb(0x6BC4BC),
            rgba(0x2FA8A0, 0.14),
            rgb(0x2FA8A0),
            rgb(0x0B1514),
        ),
        // 2: 烟靛灰紫（独特）
        (2, false) => (
            rgb(0x534A8C),
            rgb(0x433B74),
            rgb(0x887FC4),
            rgba(0x534A8C, 0.09),
            rgb(0x534A8C),
            rgb(0xFFFFFF),
        ),
        (2, true) => (
            rgb(0x9188CF),
            rgb(0xA79FE0),
            rgb(0xB9B2E8),
            rgba(0x9188CF, 0.15),
            rgb(0x9188CF),
            rgb(0x141220),
        ),
        // 3: 经典钴蓝
        (3, false) => (
            rgb(0x2558B8),
            rgb(0x1E4799),
            rgb(0x5E8BE0),
            rgba(0x2558B8, 0.09),
            rgb(0x2558B8),
            rgb(0xFFFFFF),
        ),
        (3, true) => (
            rgb(0x689BF2),
            rgb(0x82AEF5),
            rgb(0x93B8F7),
            rgba(0x689BF2, 0.15),
            rgb(0x689BF2),
            rgb(0x101624),
        ),
        // 0: 石墨曜黑（默认推荐）
        (_, false) => (
            rgb(0x18181B),
            rgb(0x27272A),
            rgb(0x63636B),
            rgba(0x18181B, 0.07),
            rgb(0x18181B),
            rgb(0xFFFFFF),
        ),
        (_, true) => (
            rgb(0xF4F4F5),
            rgb(0xE4E4E7),
            rgb(0x8E8E98),
            rgba(0xFFFFFF, 0.09),
            rgb(0xE4E4E7),
            rgb(0x18181B),
        ),
    }
}

/// 根据配置中的 theme ("system" | "light" | "dark") 与全局 accent_theme 解析最终配色表
pub fn resolve_palette(theme_mode: &str) -> Palette {
    let dark = match theme_mode {
        "dark" => true,
        "light" => false,
        _ => system_prefers_dark(),
    };
    let mut pal = if dark { Palette::DARK } else { Palette::LIGHT };
    let code = ACTIVE_ACCENT.load(Ordering::Relaxed);
    let (accent, accent_hover, accent_blade2, accent_soft_bg, primary_btn_bg, primary_btn_fg) =
        accent_colors(code, dark);
    pal.accent = accent;
    pal.accent_hover = accent_hover;
    pal.accent_blade2 = accent_blade2;
    pal.accent_soft_bg = accent_soft_bg;
    pal.primary_btn_bg = primary_btn_bg;
    pal.primary_btn_fg = primary_btn_fg;
    pal.control_hover_border = accent;
    pal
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
