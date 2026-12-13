//! 硬件防蓝光色温引擎（SetDeviceGammaRamp 显卡 256 阶 LUT）+ 日落式无打扰渐暖
//! - 仅占 1.5 KB 栈内存、0% GPU 叠加开销、不遮挡任何窗口与截图
//! - 支持 2700K–6500K 连续色温调节、夜间 (20:00–07:00) 自动切换
//! - 支持「日落式无打扰护眼」：距离 20-20-20 休息最后 1–3 分钟平滑渐暖 -400K（下限 2500K），
//!   休息结束或取消后自动平滑恢复基准色温

use crate::config::EyeCareConfig;
use windows::Win32::Graphics::Gdi::{CreateDCW, DeleteDC, GetDC, ReleaseDC};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::ColorSystem::{GetDeviceGammaRamp, SetDeviceGammaRamp};
use windows::core::{PCWSTR, w};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GammaRamp {
    pub r: [u16; 256],
    pub g: [u16; 256],
    pub b: [u16; 256],
}

impl GammaRamp {
    pub fn identity() -> Self {
        let mut ramp = Self {
            r: [0; 256],
            g: [0; 256],
            b: [0; 256],
        };
        for i in 0..256 {
            let v = (i * 257) as u16;
            ramp.r[i] = v;
            ramp.g[i] = v;
            ramp.b[i] = v;
        }
        ramp
    }

    /// 根据 Kelvin 色温（2500K–6500K）计算硬件 Gamma LUT（黑体辐射近似）
    pub fn from_kelvin(kelvin: u32) -> Self {
        let k = kelvin.clamp(2500, 6500) as f64;
        if k >= 6480.0 {
            return Self::identity();
        }
        let temp = k / 100.0;
        let r_gain = 1.0f64;
        let g_gain = ((99.470_802_586_1 * temp.ln() - 161.119_568_166_1) / 255.0).clamp(0.42, 1.0);
        let b_gain = if temp <= 19.0 {
            0.0
        } else {
            ((138.517_731_223_1 * (temp - 10.0).ln() - 305.044_792_730_7) / 255.0).clamp(0.18, 1.0)
        };

        let mut ramp = Self {
            r: [0; 256],
            g: [0; 256],
            b: [0; 256],
        };
        for i in 0..256 {
            let base = (i as f64) * 257.0;
            ramp.r[i] = (base * r_gain).round().clamp(0.0, 65535.0) as u16;
            ramp.g[i] = (base * g_gain).round().clamp(0.0, 65535.0) as u16;
            ramp.b[i] = (base * b_gain).round().clamp(0.0, 65535.0) as u16;
        }
        ramp
    }
}

pub struct GammaBlueLight {
    original_ramp: Option<GammaRamp>,
    applied_kelvin: u32,
}

impl GammaBlueLight {
    pub fn new() -> Self {
        let mut orig = GammaRamp::identity();
        let captured = unsafe {
            let hdc = GetDC(None);
            if !hdc.is_invalid() {
                let res = GetDeviceGammaRamp(
                    hdc,
                    &mut orig as *mut GammaRamp as *mut std::ffi::c_void,
                )
                .as_bool();
                let _ = ReleaseDC(None, hdc);
                res
            } else {
                false
            }
        };

        Self {
            original_ramp: if captured { Some(orig) } else { None },
            applied_kelvin: 6500,
        }
    }

    /// 按当前配置、本地时间与日落渐暖偏移量（sunset_offset_k）实时同步显卡 Gamma LUT
    /// 当 `bypass` 为 true（如前台为专业修图软件或全屏游戏）时自动平滑恢复 6500K 原色
    pub fn sync_from_config(&mut self, cfg: &EyeCareConfig, sunset_offset_k: u32, bypass: bool) {
        let target_k = if bypass {
            6500
        } else {
            let base_k = effective_base_kelvin(cfg);
            base_k.saturating_sub(sunset_offset_k).max(2500)
        };
        if target_k == self.applied_kelvin {
            return;
        }
        if target_k >= 6500 {
            self.restore();
        } else {
            let ramp = GammaRamp::from_kelvin(target_k);
            apply_gamma_ramp(&ramp);
            self.applied_kelvin = target_k;
        }
    }

    pub fn restore(&mut self) {
        let ramp = self.original_ramp.unwrap_or_else(GammaRamp::identity);
        apply_gamma_ramp(&ramp);
        self.applied_kelvin = 6500;
    }
}

impl Drop for GammaBlueLight {
    fn drop(&mut self) {
        if self.applied_kelvin < 6500 {
            self.restore();
        }
    }
}

/// 计算基准色温（不含日落渐暖偏移）
pub fn effective_base_kelvin(cfg: &EyeCareConfig) -> u32 {
    if cfg.blue_light_enabled {
        return cfg.color_temp_k.clamp(2700, 6500);
    }
    if cfg.night_schedule_enabled && is_night_time() {
        return cfg.color_temp_k.clamp(2700, 6500);
    }
    6500
}

fn is_night_time() -> bool {
    let st = unsafe { GetLocalTime() };
    st.wHour >= 20 || st.wHour < 7
}

fn apply_gamma_ramp(ramp: &GammaRamp) {
    unsafe {
        let hdc = CreateDCW(w!("DISPLAY"), PCWSTR::null(), PCWSTR::null(), None);
        if !hdc.is_invalid() {
            let _ = SetDeviceGammaRamp(hdc, ramp as *const GammaRamp as *const std::ffi::c_void);
            let _ = DeleteDC(hdc);
            return;
        }
        let screen_dc = GetDC(None);
        if !screen_dc.is_invalid() {
            let _ = SetDeviceGammaRamp(
                screen_dc,
                ramp as *const GammaRamp as *const std::ffi::c_void,
            );
            let _ = ReleaseDC(None, screen_dc);
        }
    }
}
