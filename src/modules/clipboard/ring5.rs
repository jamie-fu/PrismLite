//! 固定 5 条剪切板核心数据结构与磁盘缓存持久化
//! - 常驻堆内存 < 4 KB（图片落盘 .cache/clip_<hash>.png；超长文本 > 16 KB 落盘不破坏原文）
//! - FNV-1a 64-bit 零依赖内容指纹去重提首
//! - 置顶受淘汰保护：满 5 条时优先淘汰最旧的非置顶条，全置顶时拒绝覆盖

use miniserde::json::{self, Number, Object, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[allow(dead_code)]
pub const DEFAULT_RING_CAPACITY: usize = 5;
const INLINE_TEXT_LIMIT: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipPayload {
    /// 短文本直接内联；超长文本落盘缓存，preview 仅留前 200 字符供浮层显示
    Text {
        preview: String,
        full_cache_file: Option<String>,
        byte_len: usize,
    },
    /// 自动识别的 #HEX / rgb() 色值，用于在浮层渲染色块预览
    Color { raw: String, argb: u32 },
    /// 图片/截图：绝不常驻堆，仅保留磁盘 PNG 路径与宽高元信息
    Image {
        cache_file: String,
        width: u32,
        height: u32,
        byte_len: u64,
    },
    /// CF_HDROP 文件路径列表
    Files(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct ClipEntry {
    pub hash: u64,
    pub payload: ClipPayload,
    pub pinned: bool,
    pub updated_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    Inserted,
    Deduplicated,
    AllSlotsPinned,
}

pub struct ClipboardRing5 {
    entries: Vec<ClipEntry>,
    capacity: usize,
    data_dir: PathBuf,
    cache_dir: PathBuf,
}

impl ClipboardRing5 {
    pub fn load(base_dir: PathBuf, capacity: usize) -> Self {
        let cap = capacity.clamp(3, 30);
        let cache_dir = base_dir.join(".cache");
        let mut ring = Self {
            entries: Vec::with_capacity(cap),
            capacity: cap,
            data_dir: base_dir,
            cache_dir,
        };
        ring.load_from_disk();
        ring
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// 动态调整保留上限（3..=30），调小时优先淘汰最旧的非置顶记录并清理缓存
    pub fn set_capacity(&mut self, next_cap: usize) {
        self.capacity = next_cap.clamp(3, 30);
        let mut changed = false;
        while self.entries.len() > self.capacity {
            match self.entries.iter().rposition(|e| !e.pinned) {
                Some(idx) => {
                    let evicted = self.entries.remove(idx);
                    self.cleanup_cache_if_unused(&evicted);
                    changed = true;
                }
                None => break,
            }
        }
        if changed {
            self.save_to_disk();
        }
    }

    /// 清空全部非置顶记录（保护已置顶内容）
    pub fn clear_unpinned(&mut self) {
        let mut kept = Vec::with_capacity(self.entries.len());
        let mut removed = Vec::new();
        for e in self.entries.drain(..) {
            if e.pinned {
                kept.push(e);
            } else {
                removed.push(e);
            }
        }
        self.entries = kept;
        for r in &removed {
            self.cleanup_cache_if_unused(r);
        }
        self.save_to_disk();
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub fn entries(&self) -> &[ClipEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 获取条目单行可读摘要（用于浮层卡片与控制面板展示）
    pub fn display_title(entry: &ClipEntry) -> String {
        match &entry.payload {
            ClipPayload::Text { preview, .. } => {
                let single: String = preview
                    .chars()
                    .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
                    .take(128)
                    .collect();
                let trimmed = single.trim();
                if is_path_or_url(trimmed) {
                    middle_ellipsis(trimmed, 18, 20)
                } else {
                    trimmed.chars().take(64).collect()
                }
            }
            ClipPayload::Color { raw, argb } => {
                let r = (argb >> 16) & 0xFF;
                let g = (argb >> 8) & 0xFF;
                let b = argb & 0xFF;
                format!("{raw}  ·  RGB({r}, {g}, {b})")
            }
            ClipPayload::Image {
                width,
                height,
                byte_len,
                ..
            } => {
                let kb = (*byte_len as f64 / 1024.0).max(1.0);
                format!("图片 {width}×{height}  ({kb:.0} KB)")
            }
            ClipPayload::Files(paths) => {
                if paths.len() == 1 {
                    let full = paths[0].trim();
                    format!("文件：{}", middle_ellipsis(full, 15, 19))
                } else {
                    format!("{} 个文件", paths.len())
                }
            }
        }
    }

    /// 读取文本条目完整正文（支持从超长文本磁盘缓存回读）
    pub fn resolve_full_text(&self, entry: &ClipEntry) -> Option<String> {
        match &entry.payload {
            ClipPayload::Text {
                preview,
                full_cache_file,
                ..
            } => {
                if let Some(rel) = full_cache_file {
                    let p = self.cache_dir.join(rel);
                    if let Ok(full) = fs::read_to_string(p) {
                        return Some(full);
                    }
                }
                Some(preview.clone())
            }
            ClipPayload::Color { raw, .. } => Some(raw.clone()),
            _ => None,
        }
    }

    /// 推入文本（自动识别色值 & 自动处理超长文本落盘）
    pub fn push_text(&mut self, text: &str) -> PushOutcome {
        if text.is_empty() {
            return PushOutcome::Deduplicated;
        }
        let hash = fnv1a_64(text.as_bytes());
        let trimmed = text.trim();
        let payload = if let Some(argb) = parse_color_literal(trimmed) {
            ClipPayload::Color {
                raw: trimmed.to_string(),
                argb,
            }
        } else if text.len() > INLINE_TEXT_LIMIT {
            let _ = fs::create_dir_all(&self.cache_dir);
            let fname = format!("clip_{hash:016x}.txt");
            let _ = fs::write(self.cache_dir.join(&fname), text);
            let preview: String = text.chars().take(240).collect();
            ClipPayload::Text {
                preview,
                full_cache_file: Some(fname),
                byte_len: text.len(),
            }
        } else {
            ClipPayload::Text {
                preview: text.to_string(),
                full_cache_file: None,
                byte_len: text.len(),
            }
        };
        self.push_raw(hash, payload)
    }

    /// 推入图片（直接落盘为 .cache/clip_<hash>.png，不保留像素数组在内存）
    pub fn push_image_bgra(&mut self, width: u32, height: u32, bgra: &[u8]) -> PushOutcome {
        let mut h = fnv1a_64(bgra);
        h ^= ((width as u64) << 32) | (height as u64);
        let _ = fs::create_dir_all(&self.cache_dir);
        let fname = format!("clip_{h:016x}.png");
        let full_path = self.cache_dir.join(&fname);
        if !full_path.is_file() {
            if crate::gfx::wic::save_bgra_to_png(&full_path, width, height, bgra).is_err() {
                return PushOutcome::Deduplicated;
            }
        }
        let byte_len = fs::metadata(&full_path).map(|m| m.len()).unwrap_or(0);
        self.push_raw(
            h,
            ClipPayload::Image {
                cache_file: fname,
                width,
                height,
                byte_len,
            },
        )
    }

    /// 推入文件路径列表
    pub fn push_files(&mut self, files: Vec<String>) -> PushOutcome {
        if files.is_empty() {
            return PushOutcome::Deduplicated;
        }
        let joined = files.join("\n");
        let hash = fnv1a_64(joined.as_bytes()) ^ 0xF11E_5E70_0000_0001;
        self.push_raw(hash, ClipPayload::Files(files))
    }

    pub fn push_raw(&mut self, hash: u64, payload: ClipPayload) -> PushOutcome {
        let now = now_unix_secs();

        // 1. 智能去重：命中相同指纹直接提至第 1 条，并保留置顶状态
        if let Some(pos) = self.entries.iter().position(|e| e.hash == hash) {
            let mut item = self.entries.remove(pos);
            item.updated_at = now;
            self.entries.insert(0, item);
            self.save_to_disk();
            return PushOutcome::Deduplicated;
        }

        // 2. 容量满上限时：从末尾（最旧）向前寻找第一条非置顶记录淘汰
        if self.entries.len() >= self.capacity {
            match self.entries.iter().rposition(|e| !e.pinned) {
                Some(evict_idx) => {
                    let evicted = self.entries.remove(evict_idx);
                    self.cleanup_cache_if_unused(&evicted);
                }
                None => return PushOutcome::AllSlotsPinned,
            }
        }

        self.entries.insert(
            0,
            ClipEntry {
                hash,
                payload,
                pinned: false,
                updated_at: now,
            },
        );
        self.save_to_disk();
        PushOutcome::Inserted
    }

    pub fn toggle_pin(&mut self, idx: usize) -> bool {
        if let Some(item) = self.entries.get_mut(idx) {
            item.pinned = !item.pinned;
            let pinned = item.pinned;
            self.save_to_disk();
            return pinned;
        }
        false
    }

    pub fn remove_at(&mut self, idx: usize) {
        if idx < self.entries.len() {
            let removed = self.entries.remove(idx);
            self.cleanup_cache_if_unused(&removed);
            self.save_to_disk();
        }
    }

    fn cleanup_cache_if_unused(&self, entry: &ClipEntry) {
        let cache_name = match &entry.payload {
            ClipPayload::Image { cache_file, .. } => Some(cache_file.as_str()),
            ClipPayload::Text {
                full_cache_file: Some(f),
                ..
            } => Some(f.as_str()),
            _ => None,
        };
        if let Some(name) = cache_name {
            let still_used = self.entries.iter().any(|e| match &e.payload {
                ClipPayload::Image { cache_file, .. } => cache_file == name,
                ClipPayload::Text {
                    full_cache_file: Some(f),
                    ..
                } => f == name,
                _ => false,
            });
            if !still_used {
                let _ = fs::remove_file(self.cache_dir.join(name));
            }
        }
    }

    fn meta_path(&self) -> PathBuf {
        self.data_dir.join("clipboard_ring5.json")
    }

    fn save_to_disk(&self) {
        let _ = fs::create_dir_all(&self.data_dir);
        let mut items_json = Vec::with_capacity(self.entries.len());
        for e in &self.entries {
            let payload_fields = match &e.payload {
                ClipPayload::Text {
                    preview,
                    full_cache_file,
                    byte_len,
                } => format!(
                    "\"kind\":\"text\",\"preview\":{},\"cacheFile\":{},\"byteLen\":{}",
                    json::to_string(preview),
                    match full_cache_file {
                        Some(f) => json::to_string(f),
                        None => "null".to_string(),
                    },
                    byte_len
                ),
                ClipPayload::Color { raw, argb } => format!(
                    "\"kind\":\"color\",\"raw\":{},\"argb\":{}",
                    json::to_string(raw),
                    argb
                ),
                ClipPayload::Image {
                    cache_file,
                    width,
                    height,
                    byte_len,
                } => format!(
                    "\"kind\":\"image\",\"cacheFile\":{},\"width\":{},\"height\":{},\"byteLen\":{}",
                    json::to_string(cache_file),
                    width,
                    height,
                    byte_len
                ),
                ClipPayload::Files(list) => {
                    let arr: Vec<String> = list.iter().map(|s| json::to_string(s)).collect();
                    format!("\"kind\":\"files\",\"files\":[{}]", arr.join(","))
                }
            };
            items_json.push(format!(
                "{{\"hash\":\"{:016x}\",\"pinned\":{},\"updatedAt\":{},{}}}",
                e.hash, e.pinned, e.updated_at, payload_fields
            ));
        }
        let body = format!("[\n  {}\n]\n", items_json.join(",\n  "));
        let _ = fs::write(self.meta_path(), body);
    }

    fn load_from_disk(&mut self) {
        let Ok(raw) = fs::read_to_string(self.meta_path()) else {
            return;
        };
        let Ok(Value::Array(arr)) = json::from_str::<Value>(&raw) else {
            return;
        };

        self.entries.clear();
        for v in arr.into_iter().take(self.capacity) {
            let Value::Object(obj) = v else { continue };
            let hash = get_str(&obj, "hash")
                .and_then(|s| u64::from_str_radix(&s, 16).ok())
                .unwrap_or(0);
            let pinned = get_bool(&obj, "pinned").unwrap_or(false);
            let updated_at = get_u64(&obj, "updatedAt").unwrap_or(0);
            let kind = get_str(&obj, "kind").unwrap_or_default();

            let payload = match kind.as_str() {
                "text" => ClipPayload::Text {
                    preview: get_str(&obj, "preview").unwrap_or_default(),
                    full_cache_file: get_str(&obj, "cacheFile"),
                    byte_len: get_u64(&obj, "byteLen").unwrap_or(0) as usize,
                },
                "color" => ClipPayload::Color {
                    raw: get_str(&obj, "raw").unwrap_or_default(),
                    argb: get_u64(&obj, "argb").unwrap_or(0xFF2563EB) as u32,
                },
                "image" => {
                    let cache_file = get_str(&obj, "cacheFile").unwrap_or_default();
                    if !self.cache_dir.join(&cache_file).is_file() {
                        continue;
                    }
                    ClipPayload::Image {
                        cache_file,
                        width: get_u64(&obj, "width").unwrap_or(0) as u32,
                        height: get_u64(&obj, "height").unwrap_or(0) as u32,
                        byte_len: get_u64(&obj, "byteLen").unwrap_or(0),
                    }
                }
                "files" => {
                    let mut files = Vec::new();
                    if let Some(Value::Array(fa)) = obj.get("files") {
                        for fv in fa {
                            if let Value::String(s) = fv {
                                files.push(s.clone());
                            }
                        }
                    }
                    if files.is_empty() {
                        continue;
                    }
                    ClipPayload::Files(files)
                }
                _ => continue,
            };

            self.entries.push(ClipEntry {
                hash,
                payload,
                pinned,
                updated_at,
            });
        }
    }
}

/// 零依赖 FNV-1a 64-bit 哈希
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// 自动识别 #RGB / #RRGGBB / rgb(r, g, b) 色值，返回 0xFFRRGGBB
pub fn parse_color_literal(s: &str) -> Option<u32> {
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let rgb = u32::from_str_radix(hex, 16).ok()?;
            return Some(0xFF00_0000 | rgb);
        }
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let r = u32::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u32::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u32::from_str_radix(&hex[2..3], 16).ok()? * 17;
            return Some(0xFF00_0000 | (r << 16) | (g << 8) | b);
        }
    }
    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("rgb(").and_then(|x| x.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() == 3 {
            let r: u32 = parts[0].trim().parse().ok()?;
            let g: u32 = parts[1].trim().parse().ok()?;
            let b: u32 = parts[2].trim().parse().ok()?;
            if r <= 255 && g <= 255 && b <= 255 {
                return Some(0xFF00_0000 | (r << 16) | (g << 8) | b);
            }
        }
    }
    None
}

/// 判断单行文本是否像本地路径或 HTTP/HTTPS 网址（适合做「中间省略」保留头尾）
fn is_path_or_url(s: &str) -> bool {
    if s.contains(' ') {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return true;
    }
    let bytes = s.as_bytes();
    let is_win_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    if is_win_drive || s.starts_with(r"\\") {
        return s.matches(['\\', '/']).count() >= 2;
    }
    false
}

/// 按字符数执行中间省略，保留头尾关键信息（如 `C:\Users\…\report.pdf`）
fn middle_ellipsis(s: &str, head_chars: usize, tail_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= head_chars + tail_chars + 1 {
        return s.to_string();
    }
    let mut out = String::with_capacity(head_chars + tail_chars + 4);
    for &ch in &chars[..head_chars] {
        out.push(ch);
    }
    out.push('…');
    for &ch in &chars[chars.len() - tail_chars..] {
        out.push(ch);
    }
    out
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_middle_ellipsis_and_paths() {
        assert_eq!(middle_ellipsis("short.txt", 15, 19), "short.txt");
        let p = r"C:\Users\Administrator\Documents\Projects\SnowAirLite\dist\PrismLite-v0.2.3-win64.exe";
        let out = middle_ellipsis(p, 15, 19);
        assert!(out.starts_with(r"C:\Users\Admini"));
        assert!(out.contains('…'));
        assert!(out.ends_with("te-v0.2.3-win64.exe"));
        assert!(is_path_or_url(p));
        assert!(is_path_or_url("https://github.com/jamie-fu/PrismLite/releases/tag/v0.2.3"));
        assert!(!is_path_or_url("这是一段普通的中文测试文本，不包含路径或网址"));
        assert!(!is_path_or_url("hello world https://example.com"));
    }

    #[test]
    fn test_parse_color_literal_safety() {
        assert_eq!(parse_color_literal("#FFF"), Some(0xFFFF_FFFF));
        assert_eq!(parse_color_literal("#1D6FF2"), Some(0xFF1D_6FF2));
        assert_eq!(parse_color_literal("rgb(7, 193, 96)"), Some(0xFF07_C160));
        assert_eq!(parse_color_literal("#中文"), None);
        assert_eq!(parse_color_literal("rgb(999,0,0)"), None);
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

fn get_u64(obj: &Object, key: &str) -> Option<u64> {
    match obj.get(key) {
        Some(Value::Number(Number::U64(n))) => Some(*n),
        Some(Value::Number(Number::I64(n))) if *n >= 0 => Some(*n as u64),
        Some(Value::Number(Number::F64(f))) if *f >= 0.0 => Some(*f as u64),
        _ => None,
    }
}
