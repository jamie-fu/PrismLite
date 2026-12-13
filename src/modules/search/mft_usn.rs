//! NTFS $MFT + USN Journal 全盘索引器 & 常用目录免管理员模式
//! - full_ntfs_mft 模式：直读本机 NTFS 卷 FSCTL_ENUM_USN_DATA 秒建全盘索引并写入 mmap 文件
//! - smart_folders 模式（或无管理员权限自动降级）：遍历用户常用目录（桌面/文档/下载/图片/视频），闲时 < 1 MB

use crate::modules::search::mmap_index::{IndexBuilder, MmapIndex, index_file_path};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    FSCTL_ENUM_USN_DATA, FSCTL_QUERY_USN_JOURNAL, MFT_ENUM_DATA_V0, USN_JOURNAL_DATA_V0,
    USN_RECORD_V2,
};
use windows::core::PCWSTR;

const DRIVE_FIXED: u32 = 3;

/// 构建索引文件并打开只读 mmap 视图（设计在后台线程调用，临时结构写盘后立刻 Drop）
pub fn build_and_open_index(base_dir: &Path, index_mode: &str) -> Option<MmapIndex> {
    let idx_path = index_file_path(base_dir);
    let mut builder = IndexBuilder::new();
    let label = if index_mode == "full_ntfs_mft" {
        let mft_ok = scan_all_ntfs_mft(&mut builder);
        if mft_ok && builder.len() > 0 {
            format!("{} 全盘 NTFS MFT (mmap)", builder.len())
        } else {
            // 无管理员权限打开 \\.\X: 时平滑降级到常用目录模式，确保零报错可用
            scan_smart_folders(&mut builder);
            format!("{} 常用目录索引（需管理员开启全盘 MFT）", builder.len())
        }
    } else {
        scan_smart_folders(&mut builder);
        format!("{} 常用目录索引 (< 1 MB)", builder.len())
    };

    if builder.write_to_file(&idx_path).is_err() {
        return None;
    }
    let count_label = label;
    drop(builder); // 立即释放全部临时堆内存
    MmapIndex::open(&idx_path, count_label)
}

/// 枚举所有固定 NTFS 分区，通过 FSCTL_ENUM_USN_DATA 直接扫描 $MFT
fn scan_all_ntfs_mft(builder: &mut IndexBuilder) -> bool {
    let mask = unsafe { GetLogicalDrives() };
    let mut any_volume = false;

    for bit in 0..26u32 {
        if (mask & (1 << bit)) == 0 {
            continue;
        }
        let letter = (b'A' + bit as u8) as char;
        let root = format!("{letter}:\\");
        if !is_fixed_ntfs_volume(&root) {
            continue;
        }
        if scan_single_ntfs_volume(letter, builder) {
            any_volume = true;
        }
    }
    any_volume
}

fn is_fixed_ntfs_volume(root: &str) -> bool {
    let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if GetDriveTypeW(PCWSTR(wide.as_ptr())) != DRIVE_FIXED {
            return false;
        }
        let mut fs_name = [0u16; 32];
        let ok = GetVolumeInformationW(
            PCWSTR(wide.as_ptr()),
            None,
            None,
            None,
            None,
            Some(&mut fs_name),
        )
        .is_ok();
        if !ok {
            return false;
        }
        let end = fs_name.iter().position(|&c| c == 0).unwrap_or(fs_name.len());
        let name = String::from_utf16_lossy(&fs_name[..end]);
        name.eq_ignore_ascii_case("NTFS")
    }
}

struct MftNode {
    parent_frn: u64,
    name: String,
    is_dir: bool,
}

fn scan_single_ntfs_volume(letter: char, builder: &mut IndexBuilder) -> bool {
    let vol_path = format!(r"\\.\{letter}:");
    let wide: Vec<u16> = vol_path.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let Ok(handle) = CreateFileW(
            PCWSTR(wide.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        ) else {
            return false;
        };
        if handle == INVALID_HANDLE_VALUE {
            return false;
        }

        let mut journal = USN_JOURNAL_DATA_V0::default();
        let mut bytes_ret = 0u32;
        let _ = DeviceIoControl(
            handle,
            FSCTL_QUERY_USN_JOURNAL,
            None,
            0,
            Some(&mut journal as *mut USN_JOURNAL_DATA_V0 as *mut std::ffi::c_void),
            size_of::<USN_JOURNAL_DATA_V0>() as u32,
            Some(&mut bytes_ret),
            None,
        );

        let mut med = MFT_ENUM_DATA_V0 {
            StartFileReferenceNumber: 0,
            LowUsn: 0,
            HighUsn: if journal.NextUsn > 0 {
                journal.NextUsn
            } else {
                i64::MAX
            },
        };

        let mut buf = vec![0u8; 64 * 1024];
        let mut dirs: HashMap<u64, (u64, String)> = HashMap::with_capacity(16_384);
        let mut nodes: Vec<MftNode> = Vec::with_capacity(65_536);

        loop {
            bytes_ret = 0;
            let ok = DeviceIoControl(
                handle,
                FSCTL_ENUM_USN_DATA,
                Some(&med as *const MFT_ENUM_DATA_V0 as *const std::ffi::c_void),
                size_of::<MFT_ENUM_DATA_V0>() as u32,
                Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
                buf.len() as u32,
                Some(&mut bytes_ret),
                None,
            )
            .is_ok();

            if !ok || bytes_ret <= 8 {
                break;
            }

            let next_frn = u64::from_le_bytes(buf[0..8].try_into().unwrap_or([0; 8]));
            let mut offset = 8usize;
            while offset + size_of::<USN_RECORD_V2>() <= bytes_ret as usize {
                let rec = std::ptr::read_unaligned(buf.as_ptr().add(offset) as *const USN_RECORD_V2);
                if rec.RecordLength == 0 {
                    break;
                }
                let name_off = offset + rec.FileNameOffset as usize;
                let name_bytes = rec.FileNameLength as usize;
                if name_off + name_bytes <= bytes_ret as usize && name_bytes >= 2 {
                    let u16_slice = std::slice::from_raw_parts(
                        buf.as_ptr().add(name_off) as *const u16,
                        name_bytes / 2,
                    );
                    let name = String::from_utf16_lossy(u16_slice);
                    if !name.starts_with('$') {
                        let is_dir = (rec.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                        let frn = rec.FileReferenceNumber & 0x0000_FFFF_FFFF_FFFF;
                        let parent = rec.ParentFileReferenceNumber & 0x0000_FFFF_FFFF_FFFF;
                        if is_dir {
                            dirs.insert(frn, (parent, name.clone()));
                        }
                        nodes.push(MftNode {
                            parent_frn: parent,
                            name,
                            is_dir,
                        });
                    }
                }
                offset += rec.RecordLength as usize;
            }

            if next_frn == med.StartFileReferenceNumber {
                break;
            }
            med.StartFileReferenceNumber = next_frn;
            // 安全上限防极端盘符占用过多构建时间
            if nodes.len() >= 450_000 {
                break;
            }
        }

        let _ = CloseHandle(handle);

        // 重建完整路径并写入紧凑 IndexBuilder
        let root_prefix = format!("{letter}:\\");
        let mut parts: Vec<&str> = Vec::with_capacity(16);
        for node in &nodes {
            parts.clear();
            parts.push(&node.name);
            let mut cur_parent = node.parent_frn;
            let mut depth = 0u8;
            let mut valid = true;
            while cur_parent != 5 && cur_parent != 0 && depth < 32 {
                if let Some((pp, pname)) = dirs.get(&cur_parent) {
                    parts.push(pname.as_str());
                    cur_parent = *pp;
                    depth += 1;
                } else {
                    valid = false;
                    break;
                }
            }
            if !valid {
                continue;
            }
            let mut full = String::with_capacity(root_prefix.len() + 64);
            full.push_str(&root_prefix);
            for (i, seg) in parts.iter().rev().enumerate() {
                if i > 0 {
                    full.push('\\');
                }
                full.push_str(seg);
            }
            builder.push(&full, node.is_dir);
        }

        !nodes.is_empty()
    }
}

/// 常用目录轻量遍历（无需管理员权限，优先索引开始菜单应用 + 用户常用目录）
fn scan_smart_folders(builder: &mut IndexBuilder) {
    let mut roots: Vec<PathBuf> = Vec::new();
    // 1. 优先扫描开始菜单应用程序（Listary 核心体验：搜软件永远秒出）
    if let Ok(appdata) = env::var("APPDATA") {
        let p = PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs");
        if p.is_dir() {
            roots.push(p);
        }
    }
    if let Ok(progdata) = env::var("PROGRAMDATA") {
        let p = PathBuf::from(progdata).join("Microsoft\\Windows\\Start Menu\\Programs");
        if p.is_dir() {
            roots.push(p);
        }
    }
    // 2. 用户常用目录
    if let Ok(profile) = env::var("USERPROFILE") {
        let base = PathBuf::from(profile);
        for sub in ["Desktop", "Documents", "Downloads", "Pictures", "Videos"] {
            let p = base.join(sub);
            if p.is_dir() {
                roots.push(p);
            }
        }
    }
    if let Ok(cwd) = env::current_dir() {
        if !roots.contains(&cwd) {
            roots.push(cwd);
        }
    }

    let max_entries = 60_000usize;
    let mut stack: Vec<(PathBuf, u8)> = roots.into_iter().map(|p| (p, 0)).collect();

    while let Some((dir, depth)) = stack.pop() {
        if builder.len() >= max_entries || depth > 7 {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            let is_dir = ft.is_dir();
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if is_dir && should_skip_dir(name) {
                    continue;
                }
            }
            if let Some(s) = path.to_str() {
                builder.push(s, is_dir);
            }
            if is_dir && builder.len() < max_entries {
                stack.push((path, depth + 1));
            }
        }
    }
}

fn should_skip_dir(name: &str) -> bool {
    matches!(
        name,
        ".git" | "node_modules" | "target" | ".cache" | "$RECYCLE.BIN" | "System Volume Information" | "__pycache__" | ".venv"
    )
}
