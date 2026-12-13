//! WM_CLIPBOARDUPDATE 剪贴板监听器与安全读写封装
//! - OpenClipboard 15 次 × 10ms 退避重试，避免被输入法/其他软件瞬时占锁
//! - GetClipboardSequenceNumber 自写防回环保护
//! - 支持文本 (CF_UNICODETEXT)、位图 (CF_DIB) 与文件列表 (CF_HDROP)

use crate::gfx::wic;
use crate::modules::clipboard::ring5::{ClipEntry, ClipPayload, ClipboardRing5, PushOutcome};
use std::mem::size_of;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RemoveClipboardFormatListener, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::UI::Shell::{DROPFILES, DragQueryFileW, HDROP};

const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;

/// 记录本程序主动写入剪贴板后的序列号，防止触发 WM_CLIPBOARDUPDATE 自写回环
static OWN_WRITE_SEQ: AtomicU32 = AtomicU32::new(0);

pub fn install_listener(hwnd: HWND) {
    unsafe {
        let _ = AddClipboardFormatListener(hwnd);
    }
}

pub fn remove_listener(hwnd: HWND) {
    unsafe {
        let _ = RemoveClipboardFormatListener(hwnd);
    }
}

/// 静默读取当前系统剪贴板纯文本快照（供输入即译前后保护原剪贴板用）
pub fn snapshot_clipboard_text() -> Option<String> {
    if !open_clipboard_with_retry() {
        return None;
    }
    unsafe {
        let res = if IsClipboardFormatAvailable(CF_UNICODETEXT).is_ok() {
            read_unicode_text()
        } else {
            None
        };
        let _ = CloseClipboard();
        res
    }
}

/// 标记当前序列号属于内部主动写入（下一次 WM_CLIPBOARDUPDATE 将被静默忽略）
pub fn mark_own_clipboard_write() {
    let seq = unsafe { GetClipboardSequenceNumber() };
    OWN_WRITE_SEQ.store(seq, Ordering::SeqCst);
}

/// 响应 WM_CLIPBOARDUPDATE，读取最新系统剪贴板并推入 5 条环形队列
pub fn handle_clipboard_update(ring: &mut ClipboardRing5) -> Option<PushOutcome> {
    let seq = unsafe { GetClipboardSequenceNumber() };
    if seq != 0 && seq == OWN_WRITE_SEQ.load(Ordering::SeqCst) {
        return None;
    }

    if !open_clipboard_with_retry() {
        return None;
    }

    let outcome = unsafe {
        let res = if IsClipboardFormatAvailable(CF_HDROP).is_ok() {
            read_hdrop().map(|files| ring.push_files(files))
        } else if IsClipboardFormatAvailable(CF_DIB).is_ok() {
            read_dib().and_then(|raw| {
                wic::cf_dib_to_bgra(&raw).map(|(w, h, bgra)| ring.push_image_bgra(w, h, &bgra))
            })
        } else if IsClipboardFormatAvailable(CF_UNICODETEXT).is_ok() {
            read_unicode_text().map(|txt| ring.push_text(&txt))
        } else {
            None
        };
        let _ = CloseClipboard();
        res
    };

    outcome
}

/// 将指定 ClipEntry 写回系统剪贴板（自动打上防回环标记）
pub fn write_entry_to_clipboard(ring: &ClipboardRing5, entry: &ClipEntry) -> bool {
    match &entry.payload {
        ClipPayload::Text { .. } | ClipPayload::Color { .. } => {
            if let Some(full) = ring.resolve_full_text(entry) {
                write_unicode_text(&full)
            } else {
                false
            }
        }
        ClipPayload::Image { cache_file, .. } => {
            let path = ring.cache_dir().join(cache_file);
            if let Ok((w, h, bgra)) = wic::load_png_to_bgra(&path) {
                let dib = wic::bgra_to_cf_dib(w, h, &bgra);
                write_cf_dib(&dib)
            } else {
                false
            }
        }
        ClipPayload::Files(paths) => write_hdrop(paths),
    }
}

pub fn write_unicode_text(text: &str) -> bool {
    if !open_clipboard_with_retry() {
        return false;
    }
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * 2;
    let ok = unsafe {
        let _ = EmptyClipboard();
        let res = match GlobalAlloc(GMEM_MOVEABLE, byte_len) {
            Ok(hmem) => {
                let ptr = GlobalLock(hmem);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, ptr as *mut u8, byte_len);
                    let _ = GlobalUnlock(hmem);
                    SetClipboardData(CF_UNICODETEXT, Some(HANDLE(hmem.0))).is_ok()
                } else {
                    false
                }
            }
            Err(_) => false,
        };
        let _ = CloseClipboard();
        res
    };
    if ok {
        mark_own_clipboard_write();
    }
    ok
}

pub fn write_cf_dib(dib: &[u8]) -> bool {
    if dib.is_empty() || !open_clipboard_with_retry() {
        return false;
    }
    let ok = unsafe {
        let _ = EmptyClipboard();
        let res = match GlobalAlloc(GMEM_MOVEABLE, dib.len()) {
            Ok(hmem) => {
                let ptr = GlobalLock(hmem);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(dib.as_ptr(), ptr as *mut u8, dib.len());
                    let _ = GlobalUnlock(hmem);
                    SetClipboardData(CF_DIB, Some(HANDLE(hmem.0))).is_ok()
                } else {
                    false
                }
            }
            Err(_) => false,
        };
        let _ = CloseClipboard();
        res
    };
    if ok {
        mark_own_clipboard_write();
    }
    ok
}

pub fn write_hdrop(paths: &[String]) -> bool {
    if paths.is_empty() || !open_clipboard_with_retry() {
        return false;
    }
    let mut wide_list: Vec<u16> = Vec::new();
    for p in paths {
        wide_list.extend(p.encode_utf16());
        wide_list.push(0);
    }
    wide_list.push(0); // 双零结尾

    let total_bytes = size_of::<DROPFILES>() + wide_list.len() * 2;
    let ok = unsafe {
        let _ = EmptyClipboard();
        let res = match GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes) {
            Ok(hmem) => {
                let ptr = GlobalLock(hmem) as *mut u8;
                if !ptr.is_null() {
                    let df = DROPFILES {
                        pFiles: size_of::<DROPFILES>() as u32,
                        pt: Default::default(),
                        fNC: false.into(),
                        fWide: true.into(),
                    };
                    std::ptr::write_unaligned(ptr as *mut DROPFILES, df);
                    std::ptr::copy_nonoverlapping(
                        wide_list.as_ptr() as *const u8,
                        ptr.add(size_of::<DROPFILES>()),
                        wide_list.len() * 2,
                    );
                    let _ = GlobalUnlock(hmem);
                    SetClipboardData(CF_HDROP, Some(HANDLE(hmem.0))).is_ok()
                } else {
                    false
                }
            }
            Err(_) => false,
        };
        let _ = CloseClipboard();
        res
    };
    if ok {
        mark_own_clipboard_write();
    }
    ok
}

fn open_clipboard_with_retry() -> bool {
    for _ in 0..15 {
        if unsafe { OpenClipboard(None).is_ok() } {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

unsafe fn read_unicode_text() -> Option<String> {
    unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
        let hmem = HGLOBAL(handle.0);
        let ptr = GlobalLock(hmem) as *const u16;
        if ptr.is_null() {
            return None;
        }
        let max_u16 = GlobalSize(hmem) / 2;
        let slice = std::slice::from_raw_parts(ptr, max_u16);
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let text = String::from_utf16_lossy(&slice[..end]);
        let _ = GlobalUnlock(hmem);
        Some(text)
    }
}

unsafe fn read_dib() -> Option<Vec<u8>> {
    unsafe {
        let handle = GetClipboardData(CF_DIB).ok()?;
        let hmem = HGLOBAL(handle.0);
        let size = GlobalSize(hmem);
        if size < 40 {
            return None;
        }
        let ptr = GlobalLock(hmem) as *const u8;
        if ptr.is_null() {
            return None;
        }
        let data = std::slice::from_raw_parts(ptr, size).to_vec();
        let _ = GlobalUnlock(hmem);
        Some(data)
    }
}

unsafe fn read_hdrop() -> Option<Vec<String>> {
    unsafe {
        let handle = GetClipboardData(CF_HDROP).ok()?;
        let hdrop = HDROP(handle.0);
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        if count == 0 {
            return None;
        }
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, None);
            if len == 0 {
                continue;
            }
            let mut buf = vec![0u16; len as usize + 1];
            let written = DragQueryFileW(hdrop, i, Some(&mut buf));
            if written > 0 {
                out.push(String::from_utf16_lossy(&buf[..written as usize]));
            }
        }
        if out.is_empty() { None } else { Some(out) }
    }
}
