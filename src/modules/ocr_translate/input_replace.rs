//! 任意文本框输入即译引擎（0 额外常驻内存）
//! 工作流（对齐 SnowAirLite-Rust-Design v4）：
//! 1. 静默快照当前系统剪贴板文本（并打上内部写入标记避免污染历史队列）
//! 2. 等待 Alt 等修饰键松开 -> 先尝试读取选区（Ctrl+C），若无选区则自动全选（Ctrl+A + Ctrl+C）
//! 3. 后台线程通过 WinHTTP 调用免 Key 翻译引擎译为目标外语（en / ja / ko / fr / de）
//! 4. 写译文进剪贴板（防污染标记）-> SendInput(Ctrl+V) 原位替换
//! 5. 100ms 后自动无感还原用户原有剪贴板文本

use crate::modules::clipboard::listener::{
    mark_own_clipboard_write, snapshot_clipboard_text, write_unicode_text,
};
use crate::modules::ocr_translate::translator;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_A, VK_C, VK_CONTROL, VK_LMENU, VK_RMENU, VK_V,
};

static BUSY: AtomicBool = AtomicBool::new(false);

/// 异步执行「任意输入框原位翻译替换」
/// `strip_trailing_spaces`: 由连按 3 次空格触发时为 true，会自动裁剪末尾多余空格
pub fn trigger_inplace_translate_async(
    engine: String,
    target_lang: String,
    strip_trailing_spaces: bool,
) {
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }

    thread::spawn(move || {
        run_pipeline(&engine, &target_lang, strip_trailing_spaces);
        BUSY.store(false, Ordering::SeqCst);
    });
}

fn run_pipeline(engine: &str, target_lang: &str, strip_trailing_spaces: bool) {
    // 1. 静默快照原有剪贴板纯文本
    let original_clip = snapshot_clipboard_text();

    // 2. 确保修饰键（如 Alt+T 的 Alt）已释放
    release_alt_if_pressed();
    thread::sleep(Duration::from_millis(35));

    // 3. 放入一个哨兵值以判断当前输入框是否已有选中文本
    let sentinel = "__SAL_SENTINEL_7F3A__";
    let _ = write_unicode_text(sentinel);

    // 优先复制选区；如未选中则自动全选当前输入框
    send_ctrl_combo(VK_C);
    mark_own_clipboard_write();
    thread::sleep(Duration::from_millis(55));

    let mut captured = snapshot_clipboard_text().unwrap_or_default();
    if captured == sentinel || captured.trim().is_empty() {
        send_ctrl_combo(VK_A);
        thread::sleep(Duration::from_millis(25));
        send_ctrl_combo(VK_C);
        mark_own_clipboard_write();
        thread::sleep(Duration::from_millis(65));
        captured = snapshot_clipboard_text().unwrap_or_default();
    }

    if strip_trailing_spaces {
        captured = captured.trim_end().to_string();
    } else {
        captured = captured.trim().to_string();
    }

    // 未捕获到有效文本则立即还原剪贴板并退出
    if captured.is_empty() || captured == sentinel {
        restore_clipboard(original_clip);
        return;
    }

    // 4. 免 Key WinHTTP 实时翻译为目标语言
    let Ok(translated) = translator::translate_to_lang(&captured, engine, "auto", target_lang)
    else {
        restore_clipboard(original_clip);
        return;
    };

    if translated.trim().is_empty() {
        restore_clipboard(original_clip);
        return;
    }

    // 5. 原位粘贴替换（打上防回环标记，绝不污染历史队列）
    if write_unicode_text(&translated) {
        thread::sleep(Duration::from_millis(20));
        send_ctrl_combo(VK_V);
        thread::sleep(Duration::from_millis(110));
    }

    // 6. 自动无感还原用户原有剪贴板
    restore_clipboard(original_clip);
}

fn restore_clipboard(orig: Option<String>) {
    if let Some(prev) = orig {
        let _ = write_unicode_text(&prev);
    }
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
