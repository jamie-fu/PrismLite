//! Ctrl+V 原地连按换条钩子 + 安全修饰键释放粘贴引擎
//! - 沿用传统 Ctrl+C / Ctrl+V：
//!   第 1 次按 Ctrl+V 正常粘贴第 1 条，并在光标旁浮现极简 5 条胶囊条；
//!   按住 Ctrl 不放再次敲 V，自动发送 Ctrl+Z 撤销 -> 写入下一槽位 -> 发送 Ctrl+V 原地替换！
//!   松开 Ctrl 立即落定并销毁浮层。
//! - 同时也支持点击浮层卡片或按 Alt+V + 1~5 极速回填（自动等待/释放 Alt 键防误触发 Ctrl+Alt+V）。

use crate::core::lifecycle::{
    WM_APP_CLIP_CYCLE_COMMIT, WM_APP_CLIP_CYCLE_STEP, WM_APP_INPUT_TRANSLATE,
    WM_APP_TRIGGER_ACTION,
};
use crate::modules::clipboard::listener::write_entry_to_clipboard;
use crate::modules::clipboard::ring5::{ClipEntry, ClipboardRing5};
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_MENU, VK_RCONTROL, VK_RMENU,
    VK_SHIFT, VK_SPACE, VK_V, VK_Z,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

static HOOK_HOST_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_ENABLED: AtomicBool = AtomicBool::new(false);
static TRIPLE_SPACE_ENABLED: AtomicBool = AtomicBool::new(false);
static DOUBLE_CTRL_SEARCH_ENABLED: AtomicBool = AtomicBool::new(false);
static INJECTING_INPUT: AtomicBool = AtomicBool::new(false);
static CYCLE_ACTIVE: AtomicBool = AtomicBool::new(false);
static CYCLE_PRESS_COUNT: AtomicUsize = AtomicUsize::new(0);
static SPACE_T1: AtomicU64 = AtomicU64::new(0);
static SPACE_T2: AtomicU64 = AtomicU64::new(0);
static CTRL_CLEAN_DOWN: AtomicBool = AtomicBool::new(false);
static CTRL_LAST_UP: AtomicU64 = AtomicU64::new(0);

pub struct CtrlVCycleHook {
    hhook: Option<HHOOK>,
}

impl CtrlVCycleHook {
    pub fn install(
        host_hwnd: HWND,
        enabled: bool,
        triple_space: bool,
        double_ctrl_search: bool,
    ) -> Self {
        HOOK_HOST_HWND.store(host_hwnd.0 as isize, Ordering::SeqCst);
        HOOK_ENABLED.store(enabled, Ordering::SeqCst);
        TRIPLE_SPACE_ENABLED.store(triple_space, Ordering::SeqCst);
        DOUBLE_CTRL_SEARCH_ENABLED.store(double_ctrl_search, Ordering::SeqCst);
        let hhook = unsafe {
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0).ok()
        };
        Self { hhook }
    }

    pub fn set_enabled(&self, enabled: bool, triple_space: bool, double_ctrl_search: bool) {
        HOOK_ENABLED.store(enabled, Ordering::SeqCst);
        TRIPLE_SPACE_ENABLED.store(triple_space, Ordering::SeqCst);
        DOUBLE_CTRL_SEARCH_ENABLED.store(double_ctrl_search, Ordering::SeqCst);
        if !enabled {
            CYCLE_ACTIVE.store(false, Ordering::SeqCst);
            CYCLE_PRESS_COUNT.store(0, Ordering::SeqCst);
        }
        if !triple_space {
            SPACE_T1.store(0, Ordering::Relaxed);
            SPACE_T2.store(0, Ordering::Relaxed);
        }
        if !double_ctrl_search {
            CTRL_CLEAN_DOWN.store(false, Ordering::Relaxed);
            CTRL_LAST_UP.store(0, Ordering::Relaxed);
        }
    }
}

impl Drop for CtrlVCycleHook {
    fn drop(&mut self) {
        if let Some(h) = self.hhook.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(h);
            }
        }
    }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let cycle_on = HOOK_ENABLED.load(Ordering::Relaxed);
        let triple_on = TRIPLE_SPACE_ENABLED.load(Ordering::Relaxed);
        let dbl_ctrl_on = DOUBLE_CTRL_SEARCH_ENABLED.load(Ordering::Relaxed);
        if code < 0
            || (!cycle_on && !triple_on && !dbl_ctrl_on)
            || INJECTING_INPUT.load(Ordering::Relaxed)
        {
            return CallNextHookEx(None, code, wparam, lparam);
        }

        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        let vk = VIRTUAL_KEY(kb.vkCode as u16);

        // 忽略合成键事件（LLKHF_INJECTED = 0x10）
        if (kb.flags.0 & 0x10) != 0 {
            return CallNextHookEx(None, code, wparam, lparam);
        }

        let host = HWND(HOOK_HOST_HWND.load(Ordering::Relaxed) as *mut std::ffi::c_void);

        let is_ctrl_vk = vk == VK_LCONTROL || vk == VK_RCONTROL || vk == VK_CONTROL;

        if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
            if dbl_ctrl_on {
                if is_ctrl_vk {
                    let alt_down = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                    let shift_down = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                    if !alt_down && !shift_down {
                        CTRL_CLEAN_DOWN.store(true, Ordering::Relaxed);
                    } else {
                        CTRL_CLEAN_DOWN.store(false, Ordering::Relaxed);
                        CTRL_LAST_UP.store(0, Ordering::Relaxed);
                    }
                } else {
                    // 按了任意其他键（如 Ctrl+C/V）即作废，防止误触双击 Ctrl
                    CTRL_CLEAN_DOWN.store(false, Ordering::Relaxed);
                    CTRL_LAST_UP.store(0, Ordering::Relaxed);
                }
            }
            if triple_on && vk == VK_SPACE {
                let ctrl_down = (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let alt_down = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                if !ctrl_down && !alt_down {
                    let now = GetTickCount64();
                    let t1 = SPACE_T1.load(Ordering::Relaxed);
                    let t2 = SPACE_T2.load(Ordering::Relaxed);
                    if t1 > 0 && t2 > 0 && now.saturating_sub(t1) < 680 {
                        SPACE_T1.store(0, Ordering::Relaxed);
                        SPACE_T2.store(0, Ordering::Relaxed);
                        // WPARAM(1) 表示由连按 3 次空格触发，需要自动清理尾部多余空格
                        let _ = PostMessageW(
                            Some(host),
                            WM_APP_INPUT_TRANSLATE,
                            WPARAM(1),
                            LPARAM(0),
                        );
                        return LRESULT(1);
                    } else {
                        SPACE_T1.store(t2, Ordering::Relaxed);
                        SPACE_T2.store(now, Ordering::Relaxed);
                    }
                }
            } else if triple_on {
                SPACE_T1.store(0, Ordering::Relaxed);
                SPACE_T2.store(0, Ordering::Relaxed);
            }

            if cycle_on && vk == VK_V {
                let ctrl_down = (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let alt_down = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                let shift_down = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                if ctrl_down && !alt_down && !shift_down {
                    let count = CYCLE_PRESS_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
                    CYCLE_ACTIVE.store(true, Ordering::SeqCst);
                    if count == 1 {
                        // 第 1 次按 Ctrl+V：完全放行原生粘贴，仅通知主循环准备并显示极简 5 条胶囊条
                        let _ = PostMessageW(
                            Some(host),
                            WM_APP_CLIP_CYCLE_STEP,
                            WPARAM(0),
                            LPARAM(0),
                        );
                        return CallNextHookEx(None, code, wparam, lparam);
                    } else {
                        // 按住 Ctrl 连按第 2+ 次 V：吞掉本次原始 V，通知主循环执行原地 Ctrl+Z + 换条 + Ctrl+V
                        let _ = PostMessageW(
                            Some(host),
                            WM_APP_CLIP_CYCLE_STEP,
                            WPARAM(count - 1),
                            LPARAM(1),
                        );
                        return LRESULT(1);
                    }
                }
            } else if cycle_on && vk == VK_ESCAPE && CYCLE_ACTIVE.swap(false, Ordering::SeqCst) {
                CYCLE_PRESS_COUNT.store(0, Ordering::SeqCst);
                let _ = PostMessageW(Some(host), WM_APP_CLIP_CYCLE_COMMIT, WPARAM(1), LPARAM(0));
            }
        } else if msg == WM_KEYUP || msg == WM_SYSKEYUP {
            if is_ctrl_vk && CYCLE_ACTIVE.swap(false, Ordering::SeqCst) {
                CYCLE_PRESS_COUNT.store(0, Ordering::SeqCst);
                let _ = PostMessageW(Some(host), WM_APP_CLIP_CYCLE_COMMIT, WPARAM(0), LPARAM(0));
            } else if dbl_ctrl_on && is_ctrl_vk && CTRL_CLEAN_DOWN.swap(false, Ordering::Relaxed) {
                let now = GetTickCount64();
                let prev = CTRL_LAST_UP.load(Ordering::Relaxed);
                if prev > 0 && now.saturating_sub(prev) <= 380 {
                    CTRL_LAST_UP.store(0, Ordering::Relaxed);
                    // WPARAM(5) = HotkeyAction::Search (HK_SEARCH)
                    let _ = PostMessageW(Some(host), WM_APP_TRIGGER_ACTION, WPARAM(5), LPARAM(0));
                } else {
                    CTRL_LAST_UP.store(now, Ordering::Relaxed);
                }
            }
        }

        CallNextHookEx(None, code, wparam, lparam)
    }
}

/// 原地替换：先模拟 Ctrl+Z 撤销上一条刚粘贴的内容，再写入目标槽位并发送 Ctrl+V
pub fn replace_inplace_with_entry(ring: &ClipboardRing5, entry: &ClipEntry) {
    if !write_entry_to_clipboard(ring, entry) {
        return;
    }
    INJECTING_INPUT.store(true, Ordering::SeqCst);
    // 此时用户仍按住 Ctrl，直接轻敲 Z 再轻敲 V 即可完成原地替换
    send_key_tap(VK_Z);
    thread::sleep(Duration::from_millis(28));
    send_key_tap(VK_V);
    thread::sleep(Duration::from_millis(12));
    INJECTING_INPUT.store(false, Ordering::SeqCst);
}

/// 点击浮层条目或按 Alt+V + 1~5 直接粘贴：等待 Alt 释放后再发送干净的 Ctrl+V
pub fn paste_entry_directly(ring: &ClipboardRing5, entry: &ClipEntry) {
    if !write_entry_to_clipboard(ring, entry) {
        return;
    }
    INJECTING_INPUT.store(true, Ordering::SeqCst);
    release_alt_if_pressed();
    thread::sleep(Duration::from_millis(25));
    send_ctrl_combo(VK_V);
    thread::sleep(Duration::from_millis(15));
    INJECTING_INPUT.store(false, Ordering::SeqCst);
}

fn release_alt_if_pressed() {
    let mut inputs = Vec::new();
    unsafe {
        if (GetAsyncKeyState(VK_LMENU.0 as i32) as u16 & 0x8000) != 0 {
            inputs.push(make_key_input(VK_LMENU, true));
        }
        if (GetAsyncKeyState(VK_RMENU.0 as i32) as u16 & 0x8000) != 0 {
            inputs.push(make_key_input(VK_RMENU, true));
        }
        if !inputs.is_empty() {
            let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
        }
    }
}

fn send_key_tap(vk: VIRTUAL_KEY) {
    let inputs = [make_key_input(vk, false), make_key_input(vk, true)];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn send_ctrl_combo(vk: VIRTUAL_KEY) {
    let inputs = [
        make_key_input(VK_CONTROL, false),
        make_key_input(vk, false),
        make_key_input(vk, true),
        make_key_input(VK_CONTROL, true),
    ];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn make_key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
