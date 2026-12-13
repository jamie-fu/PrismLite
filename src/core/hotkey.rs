//! 全局热键解析、注册与热更新调度 (RegisterHotKey)
//! 支持 F1–F12 / 任意 Ctrl/Alt/Shift + 字母数字/Space 组合，自动附带 MOD_NOREPEAT

use crate::config::HotkeyConfig;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_F1, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_F10,
    VK_F11, VK_F12, VK_SPACE,
};

pub const HK_SCREENSHOT: i32 = 1;
pub const HK_RECORD: i32 = 2;
pub const HK_CLIPBOARD: i32 = 3;
pub const HK_TRANSLATE: i32 = 4;
pub const HK_SEARCH: i32 = 5;
pub const HK_INPUT_TRANSLATE: i32 = 6;

const ALL_IDS: [i32; 6] = [
    HK_SCREENSHOT,
    HK_RECORD,
    HK_CLIPBOARD,
    HK_TRANSLATE,
    HK_SEARCH,
    HK_INPUT_TRANSLATE,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    Screenshot,
    Record,
    Clipboard,
    Translate,
    Search,
    InputTranslate,
}

impl HotkeyAction {
    pub fn from_id(id: i32) -> Option<Self> {
        match id {
            HK_SCREENSHOT => Some(Self::Screenshot),
            HK_RECORD => Some(Self::Record),
            HK_CLIPBOARD => Some(Self::Clipboard),
            HK_TRANSLATE => Some(Self::Translate),
            HK_SEARCH => Some(Self::Search),
            HK_INPUT_TRANSLATE => Some(Self::InputTranslate),
            _ => None,
        }
    }
}

/// 将诸如 "F1"、"Alt+Space"、"Alt+T"、"Ctrl+Shift+A" 解析为 Win32 RegisterHotKey 参数；
/// 若是 "Ctrl+V (连按换条)" 或 "双击 Ctrl" 等由低级钩子处理的模式则返回 None（不占全局热键）
pub fn parse_hotkey(spec: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let trimmed = spec.trim();
    if trimmed.is_empty()
        || trimmed.contains("连按")
        || trimmed.contains("双击")
        || trimmed.eq_ignore_ascii_case("none")
    {
        return None;
    }

    let mut mods = MOD_NOREPEAT;
    let mut vk: Option<u32> = None;

    for raw_part in trimmed.split('+') {
        let part = raw_part.trim();
        let upper = part.to_ascii_uppercase();
        match upper.as_str() {
            "CTRL" | "CONTROL" => mods |= MOD_CONTROL,
            "ALT" => mods |= MOD_ALT,
            "SHIFT" => mods |= MOD_SHIFT,
            "WIN" | "SUPER" => mods |= MOD_WIN,
            "SPACE" => vk = Some(VK_SPACE.0 as u32),
            "F1" => vk = Some(VK_F1.0 as u32),
            "F2" => vk = Some(VK_F2.0 as u32),
            "F3" => vk = Some(VK_F3.0 as u32),
            "F4" => vk = Some(VK_F4.0 as u32),
            "F5" => vk = Some(VK_F5.0 as u32),
            "F6" => vk = Some(VK_F6.0 as u32),
            "F7" => vk = Some(VK_F7.0 as u32),
            "F8" => vk = Some(VK_F8.0 as u32),
            "F9" => vk = Some(VK_F9.0 as u32),
            "F10" => vk = Some(VK_F10.0 as u32),
            "F11" => vk = Some(VK_F11.0 as u32),
            "F12" => vk = Some(VK_F12.0 as u32),
            s if s.len() == 1 => {
                let b = s.as_bytes()[0];
                if b.is_ascii_uppercase() || b.is_ascii_digit() {
                    vk = Some(b as u32);
                }
            }
            _ => {}
        }
    }

    vk.map(|code| (mods, code))
}

/// 将 WM_KEYDOWN 中的虚拟键码与当前修饰键状态格式化为可读热键字符串（供快捷键录制按钮使用）
pub fn format_vk_combo(vk: u32, ctrl: bool, alt: bool, shift: bool) -> Option<String> {
    // 忽略纯修饰键自身
    if matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
        return None;
    }

    let key_name = match vk {
        0x20 => "Space".to_string(),
        0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
        0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
        _ => return None,
    };

    // 非功能键 (F1-F12) 要求至少带一个修饰键，避免劫持正常打字
    let is_fn = (0x70..=0x7B).contains(&vk);
    if !is_fn && !ctrl && !alt && !shift {
        return None;
    }

    let mut parts: Vec<&str> = Vec::with_capacity(4);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    let mut res = parts.join("+");
    if !res.is_empty() {
        res.push('+');
    }
    res.push_str(&key_name);
    Some(res)
}

/// 注销所有已注册热键
pub fn unregister_all(hwnd: HWND) {
    unsafe {
        for id in ALL_IDS {
            let _ = UnregisterHotKey(Some(hwnd), id);
        }
    }
}

/// 按当前配置重新绑定全部全局热键，返回注册冲突的项描述列表（供温和提示）
pub fn rebind_all(hwnd: HWND, cfg: &HotkeyConfig, input_translate_enabled: bool) -> Vec<String> {
    unregister_all(hwnd);

    let mut bindings = vec![
        (HK_SCREENSHOT, "截图", cfg.screenshot.as_str()),
        (HK_RECORD, "录屏", cfg.record.as_str()),
        (HK_CLIPBOARD, "剪切板", cfg.clipboard.as_str()),
        (HK_TRANSLATE, "快捷译文", cfg.translate.as_str()),
        (HK_SEARCH, "快捷搜索", cfg.search.as_str()),
    ];
    if input_translate_enabled {
        bindings.push((
            HK_INPUT_TRANSLATE,
            "输入框打字即译",
            cfg.input_translate.as_str(),
        ));
    }

    let mut conflicts = Vec::new();
    unsafe {
        for (id, name, spec) in bindings {
            if let Some((mods, vk)) = parse_hotkey(spec) {
                if RegisterHotKey(Some(hwnd), id, mods, vk).is_err() {
                    conflicts.push(format!("{name} ({spec})"));
                }
            }
        }
    }
    conflicts
}
