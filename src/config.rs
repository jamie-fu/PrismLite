//! 配置管理模块（对齐 SnowAirLite-Rust-Design v4 蓝图）：
//! - 便携模式自动探测（优先读写可执行文件同目录 config.json）
//! - 标准模式落盘于 %APPDATA%\SnowAirLite\config.json
//! - 使用 miniserde 解析 JSON，缺省字段自动回退默认值，零泛型膨胀
//! - 支持一键同步开机静默自启注册表项 (HKCU\...\Run)

use miniserde::json::{self, Number, Object, Value};
use std::env;
use std::fs;
use std::path::PathBuf;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    RegSetValueExW,
};
use windows::core::{PCWSTR, w};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyConfig {
    pub screenshot: String,
    pub record: String,
    pub clipboard: String,
    pub translate: String,
    pub input_translate: String,
    pub search: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            screenshot: "F1".to_string(),
            record: "F2".to_string(),
            clipboard: "Ctrl+V (连按换条)".to_string(),
            translate: "Alt+C".to_string(),
            input_translate: "Alt+T".to_string(),
            search: "Alt+Space".to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EyeCareConfig {
    pub enabled: bool,
    pub work_interval_min: u32,
    pub rest_duration_sec: u32,
    pub idle_reset_min: u32,
    pub fullscreen_dnd: bool,
    pub corner_position: String, // "bottom-right" | "top-right"
    pub blue_light_enabled: bool,
    pub color_temp_k: u32, // 2700..=6500
    pub night_schedule_enabled: bool,
    /// 日落式无打扰护眼：休息前渐进暖屏提醒
    pub sunset_cue_enabled: bool,
    /// 提前几分钟开始柔和变暖（1..=3，默认 2）
    pub sunset_lead_min: u32,
    /// 渐进变暖幅度（默认 400K）
    pub sunset_warm_shift_k: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickSearchConfig {
    pub enabled: bool,
    pub index_mode: String, // "full_ntfs_mft" | "smart_folders"
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputTranslateConfig {
    pub enabled: bool,
    pub target_lang: String, // "en" | "ja" | "ko" | "fr" | "de"
    pub triple_space_trigger: bool,
    pub direct_replace: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeaturePrefs {
    pub double_click_copy: bool,
    pub record_format: String, // "MP4" | "GIF"
    pub record_system_audio: bool,
    pub record_ripple: bool,
    pub ctrl_v_cycle_enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolbarConfig {
    pub size: String,   // "sm" | "md" | "lg"
    pub align: String,  // "left" | "center" | "right"
    pub style: String,  // "wechat" | "prism"
    pub hidden_ids: Vec<String>,
}

impl Default for ToolbarConfig {
    fn default() -> Self {
        Self {
            size: "md".to_string(),
            align: "left".to_string(),
            style: "wechat".to_string(),
            hidden_ids: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppConfig {
    pub hotkeys: HotkeyConfig,
    pub save_dir: String,
    pub launch_at_startup: bool,
    pub translate_engine: String, // "microsoft" | "google" | "youdao" | "index"
    pub theme: String,            // "system" | "light" | "dark"
    pub portable_mode: bool,
    pub clipboard_capacity: u32, // 3..=30，默认 5
    pub eye_care: EyeCareConfig,
    pub quick_search: QuickSearchConfig,
    pub input_translate: InputTranslateConfig,
    pub features: FeaturePrefs,
    pub toolbar: ToolbarConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkeys: HotkeyConfig::default(),
            save_dir: default_save_dir(),
            launch_at_startup: false,
            translate_engine: "microsoft".to_string(),
            theme: "system".to_string(),
            portable_mode: false,
            clipboard_capacity: 5,
            eye_care: EyeCareConfig {
                enabled: true,
                work_interval_min: 20,
                rest_duration_sec: 20,
                idle_reset_min: 5,
                fullscreen_dnd: true,
                corner_position: "bottom-right".to_string(),
                blue_light_enabled: false,
                color_temp_k: 4200,
                night_schedule_enabled: true,
                sunset_cue_enabled: true,
                sunset_lead_min: 2,
                sunset_warm_shift_k: 400,
            },
            quick_search: QuickSearchConfig {
                enabled: true,
                index_mode: "full_ntfs_mft".to_string(),
            },
            input_translate: InputTranslateConfig {
                enabled: true,
                target_lang: "en".to_string(),
                triple_space_trigger: true,
                direct_replace: true,
            },
            features: FeaturePrefs {
                double_click_copy: true,
                record_format: "MP4".to_string(),
                record_system_audio: true,
                record_ripple: true,
                ctrl_v_cycle_enabled: true,
            },
            toolbar: ToolbarConfig::default(),
        }
    }
}

fn default_save_dir() -> String {
    if let Ok(profile) = env::var("USERPROFILE") {
        let p = PathBuf::from(profile).join("Pictures").join("SnowAirLite");
        return p.to_string_lossy().into_owned();
    }
    r"C:\Pictures\SnowAirLite".to_string()
}

/// 可执行文件同目录便携配置路径
pub fn portable_config_path() -> Option<PathBuf> {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("config.json")))
}

/// 标准用户目录配置路径 (%APPDATA%\SnowAirLite\config.json)
pub fn appdata_config_path() -> PathBuf {
    if let Ok(appdata) = env::var("APPDATA") {
        PathBuf::from(appdata).join("SnowAirLite").join("config.json")
    } else {
        portable_config_path().unwrap_or_else(|| PathBuf::from("config.json"))
    }
}

impl AppConfig {
    /// 加载配置：优先探测同目录 config.json（便携模式），否则读取 %APPDATA%\SnowAirLite\config.json
    pub fn load() -> Self {
        if let Some(portable_path) = portable_config_path() {
            if portable_path.is_file() {
                if let Ok(text) = fs::read_to_string(&portable_path) {
                    let mut cfg = Self::from_json_str(&text);
                    cfg.portable_mode = true;
                    return cfg;
                }
            }
        }

        let standard_path = appdata_config_path();
        if standard_path.is_file() {
            if let Ok(text) = fs::read_to_string(&standard_path) {
                let mut cfg = Self::from_json_str(&text);
                cfg.portable_mode = false;
                return cfg;
            }
        }

        Self::default()
    }

    /// 获取当前生效的配置保存路径
    pub fn active_config_path(&self) -> PathBuf {
        if self.portable_mode {
            if let Some(p) = portable_config_path() {
                return p;
            }
        }
        appdata_config_path()
    }

    /// 将配置持久化到 config.json，并同步开机自启注册表
    pub fn save(&self) -> Result<PathBuf, String> {
        let target = self.active_config_path();
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
        }
        let content = self.to_pretty_json();
        fs::write(&target, content).map_err(|e| format!("写入 config.json 失败: {e}"))?;

        if !self.portable_mode {
            if let Some(portable_path) = portable_config_path() {
                if portable_path != target && portable_path.is_file() {
                    let _ = fs::remove_file(portable_path);
                }
            }
        }

        let _ = sync_launch_at_startup(self.launch_at_startup);
        Ok(target)
    }

    /// 容错解析 JSON，任意缺失字段回退到默认值
    pub fn from_json_str(raw: &str) -> Self {
        let mut cfg = Self::default();
        let Ok(Value::Object(root)) = json::from_str::<Value>(raw) else {
            return cfg;
        };

        if let Some(Value::Object(hk)) = root.get("hotkeys") {
            if let Some(v) = get_str(hk, "screenshot") {
                cfg.hotkeys.screenshot = v;
            }
            if let Some(v) = get_str(hk, "record") {
                cfg.hotkeys.record = v;
            }
            if let Some(v) = get_str(hk, "clipboard") {
                cfg.hotkeys.clipboard = v;
            }
            if let Some(v) = get_str(hk, "translate") {
                cfg.hotkeys.translate = v;
            }
            if let Some(v) = get_str(hk, "inputTranslate") {
                cfg.hotkeys.input_translate = v;
            }
            if let Some(v) = get_str(hk, "search") {
                cfg.hotkeys.search = v;
            }
        }

        if let Some(v) = get_str(&root, "saveDir") {
            cfg.save_dir = v;
        }
        if let Some(v) = get_bool(&root, "launchAtStartup") {
            cfg.launch_at_startup = v;
        }
        if let Some(v) = get_str(&root, "translateEngine") {
            if matches!(v.as_str(), "microsoft" | "google" | "youdao" | "index") {
                cfg.translate_engine = v;
            }
        }
        if let Some(v) = get_str(&root, "theme") {
            if matches!(v.as_str(), "system" | "light" | "dark") {
                cfg.theme = v;
            }
        }
        if let Some(v) = get_bool(&root, "portableMode") {
            cfg.portable_mode = v;
        }
        if let Some(v) = get_u32(&root, "clipboardCapacity") {
            cfg.clipboard_capacity = v.clamp(3, 30);
        }

        if let Some(Value::Object(ec)) = root.get("eyeCare") {
            if let Some(v) = get_bool(ec, "enabled") {
                cfg.eye_care.enabled = v;
            }
            if let Some(v) = get_u32(ec, "workIntervalMin") {
                cfg.eye_care.work_interval_min = v.clamp(5, 180);
            }
            if let Some(v) = get_u32(ec, "restDurationSec") {
                cfg.eye_care.rest_duration_sec = v.clamp(5, 300);
            }
            if let Some(v) = get_u32(ec, "idleResetMin") {
                cfg.eye_care.idle_reset_min = v.clamp(1, 60);
            }
            if let Some(v) = get_bool(ec, "fullscreenDnd") {
                cfg.eye_care.fullscreen_dnd = v;
            }
            if let Some(v) = get_str(ec, "cornerPosition") {
                if matches!(v.as_str(), "bottom-right" | "top-right") {
                    cfg.eye_care.corner_position = v;
                }
            }
            if let Some(v) = get_bool(ec, "blueLightEnabled") {
                cfg.eye_care.blue_light_enabled = v;
            }
            if let Some(v) = get_u32(ec, "colorTempK") {
                cfg.eye_care.color_temp_k = v.clamp(2700, 6500);
            }
            if let Some(v) = get_bool(ec, "nightScheduleEnabled") {
                cfg.eye_care.night_schedule_enabled = v;
            }
            if let Some(v) = get_bool(ec, "sunsetCueEnabled") {
                cfg.eye_care.sunset_cue_enabled = v;
            }
            if let Some(v) = get_u32(ec, "sunsetLeadMin") {
                cfg.eye_care.sunset_lead_min = v.clamp(1, 5);
            }
            if let Some(v) = get_u32(ec, "sunsetWarmShiftK") {
                cfg.eye_care.sunset_warm_shift_k = v.clamp(100, 1500);
            }
        }

        if let Some(Value::Object(qs)) = root.get("quickSearch") {
            if let Some(v) = get_bool(qs, "enabled") {
                cfg.quick_search.enabled = v;
            }
            if let Some(v) = get_str(qs, "indexMode") {
                if matches!(v.as_str(), "full_ntfs_mft" | "smart_folders") {
                    cfg.quick_search.index_mode = v;
                }
            }
        }

        if let Some(Value::Object(it)) = root.get("inputTranslate") {
            if let Some(v) = get_bool(it, "enabled") {
                cfg.input_translate.enabled = v;
            }
            if let Some(v) = get_str(it, "targetLang") {
                if matches!(v.as_str(), "en" | "ja" | "ko" | "fr" | "de") {
                    cfg.input_translate.target_lang = v;
                }
            }
            if let Some(v) = get_bool(it, "tripleSpaceTrigger") {
                cfg.input_translate.triple_space_trigger = v;
            }
            if let Some(v) = get_bool(it, "directReplace") {
                cfg.input_translate.direct_replace = v;
            }
        }

        if let Some(Value::Object(ft)) = root.get("features") {
            if let Some(v) = get_bool(ft, "doubleClickCopy") {
                cfg.features.double_click_copy = v;
            }
            if let Some(v) = get_str(ft, "recordFormat") {
                if matches!(v.as_str(), "MP4" | "GIF") {
                    cfg.features.record_format = v;
                }
            }
            if let Some(v) = get_bool(ft, "recordSystemAudio") {
                cfg.features.record_system_audio = v;
            }
            if let Some(v) = get_bool(ft, "recordRipple") {
                cfg.features.record_ripple = v;
            }
            if let Some(v) = get_bool(ft, "ctrlVCycleEnabled") {
                cfg.features.ctrl_v_cycle_enabled = v;
            }
        }

        if let Some(Value::Object(tb)) = root.get("toolbar") {
            if let Some(v) = get_str(tb, "size") {
                if matches!(v.as_str(), "sm" | "md" | "lg") {
                    cfg.toolbar.size = v;
                }
            }
            if let Some(v) = get_str(tb, "align") {
                if matches!(v.as_str(), "left" | "center" | "right") {
                    cfg.toolbar.align = v;
                }
            }
            if let Some(v) = get_str(tb, "style") {
                if matches!(v.as_str(), "wechat" | "prism") {
                    cfg.toolbar.style = v;
                }
            }
            if let Some(Value::Array(arr)) = tb.get("hiddenIds") {
                let mut ids = Vec::new();
                for v in arr {
                    if let Value::String(s) = v {
                        ids.push(s.clone());
                    }
                }
                cfg.toolbar.hidden_ids = ids;
            }
        }

        cfg
    }

    /// 输出干净、可读的缩进 JSON（完全对齐 SnowAirLite-Rust-Design v4）
    pub fn to_pretty_json(&self) -> String {
        let hidden_arr: Vec<String> = self
            .toolbar
            .hidden_ids
            .iter()
            .map(|s| json::to_string(s))
            .collect();
        format!(
            concat!(
                "{{\n",
                "  \"hotkeys\": {{\n",
                "    \"screenshot\": {},\n",
                "    \"record\": {},\n",
                "    \"clipboard\": {},\n",
                "    \"translate\": {},\n",
                "    \"inputTranslate\": {},\n",
                "    \"search\": {}\n",
                "  }},\n",
                "  \"saveDir\": {},\n",
                "  \"launchAtStartup\": {},\n",
                "  \"translateEngine\": {},\n",
                "  \"theme\": {},\n",
                "  \"portableMode\": {},\n",
                "  \"clipboardCapacity\": {},\n",
                "  \"eyeCare\": {{\n",
                "    \"enabled\": {},\n",
                "    \"workIntervalMin\": {},\n",
                "    \"restDurationSec\": {},\n",
                "    \"idleResetMin\": {},\n",
                "    \"fullscreenDnd\": {},\n",
                "    \"cornerPosition\": {},\n",
                "    \"blueLightEnabled\": {},\n",
                "    \"colorTempK\": {},\n",
                "    \"nightScheduleEnabled\": {},\n",
                "    \"sunsetCueEnabled\": {},\n",
                "    \"sunsetLeadMin\": {},\n",
                "    \"sunsetWarmShiftK\": {}\n",
                "  }},\n",
                "  \"quickSearch\": {{\n",
                "    \"enabled\": {},\n",
                "    \"indexMode\": {}\n",
                "  }},\n",
                "  \"inputTranslate\": {{\n",
                "    \"enabled\": {},\n",
                "    \"targetLang\": {},\n",
                "    \"tripleSpaceTrigger\": {},\n",
                "    \"directReplace\": {}\n",
                "  }},\n",
                "  \"features\": {{\n",
                "    \"doubleClickCopy\": {},\n",
                "    \"recordFormat\": {},\n",
                "    \"recordSystemAudio\": {},\n",
                "    \"recordRipple\": {},\n",
                "    \"ctrlVCycleEnabled\": {}\n",
                "  }},\n",
                "  \"toolbar\": {{\n",
                "    \"size\": {},\n",
                "    \"align\": {},\n",
                "    \"style\": {},\n",
                "    \"hiddenIds\": [{}]\n",
                "  }}\n",
                "}}\n"
            ),
            json::to_string(&self.hotkeys.screenshot),
            json::to_string(&self.hotkeys.record),
            json::to_string(&self.hotkeys.clipboard),
            json::to_string(&self.hotkeys.translate),
            json::to_string(&self.hotkeys.input_translate),
            json::to_string(&self.hotkeys.search),
            json::to_string(&self.save_dir),
            self.launch_at_startup,
            json::to_string(&self.translate_engine),
            json::to_string(&self.theme),
            self.portable_mode,
            self.clipboard_capacity,
            self.eye_care.enabled,
            self.eye_care.work_interval_min,
            self.eye_care.rest_duration_sec,
            self.eye_care.idle_reset_min,
            self.eye_care.fullscreen_dnd,
            json::to_string(&self.eye_care.corner_position),
            self.eye_care.blue_light_enabled,
            self.eye_care.color_temp_k,
            self.eye_care.night_schedule_enabled,
            self.eye_care.sunset_cue_enabled,
            self.eye_care.sunset_lead_min,
            self.eye_care.sunset_warm_shift_k,
            self.quick_search.enabled,
            json::to_string(&self.quick_search.index_mode),
            self.input_translate.enabled,
            json::to_string(&self.input_translate.target_lang),
            self.input_translate.triple_space_trigger,
            self.input_translate.direct_replace,
            self.features.double_click_copy,
            json::to_string(&self.features.record_format),
            self.features.record_system_audio,
            self.features.record_ripple,
            self.features.ctrl_v_cycle_enabled,
            json::to_string(&self.toolbar.size),
            json::to_string(&self.toolbar.align),
            json::to_string(&self.toolbar.style),
            hidden_arr.join(", "),
        )
    }
}

fn get_str(obj: &Object, key: &str) -> Option<String> {
    match obj.get(key) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn get_bool(obj: &Object, key: &str) -> Option<bool> {
    match obj.get(key) {
        Some(Value::Bool(b)) => Some(*b),
        _ => None,
    }
}

fn get_u32(obj: &Object, key: &str) -> Option<u32> {
    match obj.get(key) {
        Some(Value::Number(Number::U64(n))) => u32::try_from(*n).ok(),
        Some(Value::Number(Number::I64(n))) if *n >= 0 => u32::try_from(*n).ok(),
        Some(Value::Number(Number::F64(f))) if *f >= 0.0 => Some(*f as u32),
        _ => None,
    }
}

/// 写入或删除 HKCU\Software\Microsoft\Windows\CurrentVersion\Run\SnowAirLite
pub fn sync_launch_at_startup(enable: bool) -> Result<(), String> {
    unsafe {
        let mut hkey = Default::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        );
        if status.is_err() {
            return Err("无法打开开机自启注册表项".to_string());
        }

        let value_name = w!("SnowAirLite");
        let result = if enable {
            let exe = env::current_exe().map_err(|e| e.to_string())?;
            let cmd = format!("\"{}\" --silent", exe.display());
            let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes =
                std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, value_name, Some(0), REG_SZ, Some(bytes))
        } else {
            RegDeleteValueW(hkey, value_name)
        };

        let _ = RegCloseKey(hkey);
        if result.is_err() && enable {
            return Err("写入开机自启注册表失败".to_string());
        }
        let _ = PCWSTR::null();
        Ok(())
    }
}
