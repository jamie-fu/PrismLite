//! 紧凑二进制文件索引 + Windows CreateFileMappingW 只读内存映射 (mmap)
//! - 索引文件按需映射：闲时 OS 自动将冷页换出物理内存，常驻工作集极低
//! - 支持多关键词、ext:xxx、folder:/dir: 与分类过滤，毫秒级返回 Top N 匹配

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::mem::size_of;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY,
    UnmapViewOfFile,
};
use windows::core::PCWSTR;

const MAGIC: &[u8; 8] = b"SALIDX01";

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileCategory {
    All = 0,
    Code = 1,
    Doc = 2,
    Image = 3,
    Video = 4,
    Folder = 5,
    Other = 6,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DiskHeader {
    magic: [u8; 8],
    count: u32,
    reserved: u32,
    strings_offset: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DiskRecord {
    path_off: u32,
    path_len: u16,
    name_rel_off: u16,
    category: u8,
    is_dir: u8,
    ext_len: u8,
    _pad: u8,
}

#[derive(Clone, Debug)]
pub struct SearchHit {
    pub name: String,
    pub path: String,
    pub category: FileCategory,
    pub is_dir: bool,
}

/// 用于写入紧凑索引文件的流式构造器（构建结束后立即 Drop，释放所有临时内存）
pub struct IndexBuilder {
    records: Vec<DiskRecord>,
    string_pool: Vec<u8>,
}

impl IndexBuilder {
    pub fn new() -> Self {
        Self {
            records: Vec::with_capacity(16_384),
            string_pool: Vec::with_capacity(512 * 1024),
        }
    }

    pub fn push(&mut self, full_path: &str, is_dir: bool) {
        let bytes = full_path.as_bytes();
        if bytes.is_empty() || bytes.len() > u16::MAX as usize {
            return;
        }
        let path_off = match u32::try_from(self.string_pool.len()) {
            Ok(v) => v,
            Err(_) => return,
        };
        let name_rel = full_path
            .rfind(['\\', '/'])
            .map(|i| i + 1)
            .unwrap_or(0)
            .min(bytes.len());
        let name_str = &full_path[name_rel..];
        let ext = if is_dir {
            ""
        } else {
            name_str
                .rfind('.')
                .map(|dot| &name_str[dot + 1..])
                .unwrap_or("")
        };
        let category = classify(ext, is_dir);

        self.string_pool.extend_from_slice(bytes);
        self.records.push(DiskRecord {
            path_off,
            path_len: bytes.len() as u16,
            name_rel_off: name_rel as u16,
            category: category as u8,
            is_dir: if is_dir { 1 } else { 0 },
            ext_len: ext.len().min(255) as u8,
            _pad: 0,
        });
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn write_to_file(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("bin.tmp");
        let file = File::create(&tmp).map_err(|e| e.to_string())?;
        let mut w = BufWriter::with_capacity(64 * 1024, file);

        let strings_offset =
            (size_of::<DiskHeader>() + self.records.len() * size_of::<DiskRecord>()) as u64;
        let hdr = DiskHeader {
            magic: *MAGIC,
            count: self.records.len() as u32,
            reserved: 0,
            strings_offset,
        };

        unsafe {
            let hdr_bytes =
                std::slice::from_raw_parts(&hdr as *const DiskHeader as *const u8, size_of::<DiskHeader>());
            w.write_all(hdr_bytes).map_err(|e| e.to_string())?;

            let rec_bytes = std::slice::from_raw_parts(
                self.records.as_ptr() as *const u8,
                self.records.len() * size_of::<DiskRecord>(),
            );
            w.write_all(rec_bytes).map_err(|e| e.to_string())?;
        }
        w.write_all(&self.string_pool).map_err(|e| e.to_string())?;
        w.flush().map_err(|e| e.to_string())?;
        drop(w);

        let _ = fs::remove_file(path);
        fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// 只读 mmap 文件索引视图（不把海量文件名拷贝到堆内存）
pub struct MmapIndex {
    file_handle: HANDLE,
    mapping_handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    file_len: usize,
    count: usize,
    strings_offset: usize,
    pub source_label: String,
}

unsafe impl Send for MmapIndex {}
unsafe impl Sync for MmapIndex {}

impl MmapIndex {
    pub fn open(path: &Path, source_label: String) -> Option<Self> {
        let meta_len = fs::metadata(path).ok()?.len() as usize;
        if meta_len < size_of::<DiskHeader>() {
            return None;
        }
        let wide: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            let file_handle = CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .ok()?;
            if file_handle == INVALID_HANDLE_VALUE {
                return None;
            }

            let mapping_handle = match CreateFileMappingW(
                file_handle,
                None,
                PAGE_READONLY,
                0,
                0,
                PCWSTR::null(),
            ) {
                Ok(h) if !h.is_invalid() => h,
                _ => {
                    let _ = CloseHandle(file_handle);
                    return None;
                }
            };

            let view = MapViewOfFile(mapping_handle, FILE_MAP_READ, 0, 0, 0);
            if view.Value.is_null() {
                let _ = CloseHandle(mapping_handle);
                let _ = CloseHandle(file_handle);
                return None;
            }

            let hdr = std::ptr::read_unaligned(view.Value as *const DiskHeader);
            if &hdr.magic != MAGIC {
                let _ = UnmapViewOfFile(view);
                let _ = CloseHandle(mapping_handle);
                let _ = CloseHandle(file_handle);
                return None;
            }

            let count = hdr.count as usize;
            let strings_offset = hdr.strings_offset as usize;
            let expected_rec_end = size_of::<DiskHeader>() + count * size_of::<DiskRecord>();
            if strings_offset < expected_rec_end || strings_offset > meta_len {
                let _ = UnmapViewOfFile(view);
                let _ = CloseHandle(mapping_handle);
                let _ = CloseHandle(file_handle);
                return None;
            }

            Some(Self {
                file_handle,
                mapping_handle,
                view,
                file_len: meta_len,
                count,
                strings_offset,
                source_label,
            })
        }
    }

    #[allow(dead_code)]
    pub fn count(&self) -> usize {
        self.count
    }

    /// 毫秒级查询（直接遍历只读 mmap 视图，零全量分配）
    pub fn query(&self, raw_query: &str, category: FileCategory, limit: usize) -> Vec<SearchHit> {
        let trimmed = raw_query.trim().to_ascii_lowercase();
        let tokens: Vec<&str> = if trimmed.is_empty() {
            Vec::new()
        } else {
            trimmed.split_whitespace().collect()
        };

        let mut ext_filter: Option<&str> = None;
        let mut only_folder = false;
        let mut terms: Vec<&str> = Vec::new();
        for tok in tokens {
            if let Some(ext) = tok.strip_prefix("ext:") {
                if !ext.is_empty() {
                    ext_filter = Some(ext);
                }
            } else if tok == "folder:" || tok == "dir:" {
                only_folder = true;
            } else {
                terms.push(tok);
            }
        }

        let base = self.view.Value as *const u8;
        let recs_ptr = unsafe { base.add(size_of::<DiskHeader>()) as *const DiskRecord };
        let pool_ptr = unsafe { base.add(self.strings_offset) };
        let pool_len = self.file_len - self.strings_offset;

        let mut scored: Vec<(i32, usize, &str, &str, u8, bool)> = Vec::with_capacity(limit * 4);

        for i in 0..self.count {
            let rec = unsafe { std::ptr::read_unaligned(recs_ptr.add(i)) };
            if only_folder && rec.is_dir == 0 {
                continue;
            }
            if category != FileCategory::All && rec.category != category as u8 {
                continue;
            }

            let start = rec.path_off as usize;
            let end = start + rec.path_len as usize;
            if end > pool_len {
                continue;
            }
            let slice = unsafe { std::slice::from_raw_parts(pool_ptr.add(start), rec.path_len as usize) };
            let Ok(path_str) = std::str::from_utf8(slice) else {
                continue;
            };
            let name_start = (rec.name_rel_off as usize).min(path_str.len());
            let name_str = &path_str[name_start..];

            if let Some(wanted_ext) = ext_filter {
                if rec.is_dir != 0 || rec.ext_len == 0 {
                    continue;
                }
                let ext_start = path_str.len().saturating_sub(rec.ext_len as usize);
                if !path_str[ext_start..].eq_ignore_ascii_case(wanted_ext) {
                    continue;
                }
            }

            let score = if terms.is_empty() {
                // 空查询优先展示开始菜单与桌面应用
                let mut s = 100 - (path_str.len() as i32).min(90);
                if is_app_shortcut(path_str, name_str) {
                    s += 450;
                }
                s
            } else {
                let mut total = 0i32;
                let mut ok = true;
                for &term in &terms {
                    if let Some(ts) = score_term(name_str, path_str, term) {
                        total += ts;
                    } else {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    continue;
                }
                if is_app_shortcut(path_str, name_str) {
                    total += 450;
                }
                if is_noisy_path(path_str) {
                    total -= 350;
                }
                // 文件名越短越精准
                total -= (name_str.len() as i32).min(60);
                total
            };

            // 维持小规模高分列表，避免百万文件全排序堆分配
            if scored.len() < limit * 8 {
                scored.push((score, i, name_str, path_str, rec.category, rec.is_dir != 0));
            } else if let Some((min_pos, &(min_s, ..))) =
                scored.iter().enumerate().min_by_key(|(_, it)| it.0)
            {
                if score > min_s {
                    scored[min_pos] = (score, i, name_str, path_str, rec.category, rec.is_dir != 0);
                }
            }
        }

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.len().cmp(&b.2.len())));
        scored
            .into_iter()
            .take(limit)
            .map(|(_, _, name, path, cat, is_dir)| SearchHit {
                name: name.to_string(),
                path: path.to_string(),
                category: cat_from_u8(cat),
                is_dir,
            })
            .collect()
    }
}

fn is_app_shortcut(path: &str, name: &str) -> bool {
    let lower_name = name.to_ascii_lowercase();
    (lower_name.ends_with(".lnk") && path.contains("Start Menu"))
        || lower_name.ends_with(".lnk")
        || (lower_name.ends_with(".exe") && !path.contains("WinSxS"))
}

fn is_noisy_path(path: &str) -> bool {
    path.contains("\\AppData\\Local\\Temp")
        || path.contains("\\WinSxS\\")
        || path.contains("\\node_modules\\")
        || path.contains("\\$Recycle.Bin")
}

/// Listary 风格多维度打分：前缀 > 文件名包含 > 拼音首字母 > 模糊子序列 > 路径包含
fn score_term(name: &str, path: &str, term: &str) -> Option<i32> {
    let name_lower = name.to_lowercase();
    if name_lower.starts_with(term) {
        return Some(1000);
    }
    if name_lower.contains(term) {
        return Some(560);
    }
    // ASCII 模糊子序列匹配（如 "vsc" -> "Visual Studio Code", "prl" -> "PrismLite"）
    if term.is_ascii() && term.len() >= 2 && fuzzy_subseq(&name_lower, term) {
        return Some(320);
    }
    // 中文拼音首字母匹配（如 "wx" -> "微信", "jsq" -> "计算器"）
    if term.is_ascii() {
        let py = chinese_pinyin_initials(name);
        if !py.is_empty() {
            if py.starts_with(term) {
                return Some(480);
            }
            if py.contains(term) {
                return Some(360);
            }
        }
    }
    let path_lower = path.to_lowercase();
    if path_lower.contains(term) {
        return Some(160);
    }
    None
}

fn fuzzy_subseq(haystack: &str, needle: &str) -> bool {
    let mut n_it = needle.chars();
    let Some(mut cur) = n_it.next() else {
        return true;
    };
    for hc in haystack.chars() {
        if hc == cur {
            if let Some(next) = n_it.next() {
                cur = next;
            } else {
                return true;
            }
        }
    }
    false
}

/// 轻量高频汉字拼音首字母提取（零外部字典开销）
fn chinese_pinyin_initials(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if let Some(py) = common_hanzi_initial(ch) {
            out.push(py);
        }
    }
    out
}

fn common_hanzi_initial(ch: char) -> Option<char> {
    match ch {
        '微' | '文' | '网' | '我' | '万' | '无' | '完' | '位' | '维' | '为' | '外' => Some('w'),
        '信' | '新' | '小' | '心' | '下' | '写' | '系' | '项' | '显' | '修' | '学' | '校' | '迅' | '行' => Some('x'),
        '飞' | '发' | '放' | '方' | '分' | '封' | '服' | '福' | '复' | '附' => Some('f'),
        '书' | '数' | '设' | '声' | '生' | '手' | '首' | '搜' | '速' | '算' | '视' | '实' | '市' | '使' | '说' | '刷' => Some('s'),
        '钉' | '电' | '东' | '动' | '端' | '对' | '多' | '度' | '档' | '单' | '导' | '打' | '大' => Some('d'),
        '企' | '启' | '前' | '清' | '全' | '去' | '区' | '确' | '取' | '轻' => Some('q'),
        '业' | '一' | '已' | '以' | '医' | '音' | '影' | '应' | '用' | '邮' | '右' | '游' | '云' | '运' | '月' => Some('y'),
        '计' | '记' | '剪' | '简' | '件' | '建' | '截' | '界' | '金' | '进' | '精' | '镜' | '局' | '具' | '绝' | '聚' => Some('j'),
        '本' | '备' | '笔' | '编' | '变' | '表' | '标' | '版' | '办' | '包' | '保' | '报' | '北' | '倍' | '百' => Some('b'),
        '器' | '气' => Some('q'),
        '画' | '话' | '化' | '欢' | '环' | '换' | '回' | '会' | '汇' | '活' | '火' | '核' | '合' | '和' | '黑' | '红' | '后' | '护' | '互' => Some('h'),
        '图' | '推' | '退' | '通' | '同' | '统' | '头' | '提' | '题' | '体' | '天' | '条' | '调' | '贴' | '听' => Some('t'),
        '桌' | '中' | '重' | '终' | '周' | '主' | '注' | '助' | '专' | '转' | '装' | '准' | '资' | '自' | '字' | '总' | '走' | '组' | '作' | '做' => Some('z'),
        '面' | '名' | '明' | '模' | '默' | '目' | '密' | '秒' | '码' | '买' | '卖' | '满' | '慢' | '每' | '美' | '门' => Some('m'),
        '控' | '快' | '宽' | '款' | '框' | '看' | '开' | '可' | '客' | '课' | '刻' | '空' => Some('k'),
        '制' | '置' | '智' | '纸' | '指' | '只' | '直' | '值' | '执' | '知' | '正' | '证' | '政' | '整' | '支' => Some('z'),
        '板' | '帮' | '棒' => Some('b'),
        '管' | '光' | '广' | '规' | '归' | '国' | '果' | '过' | '工' | '公' | '功' | '共' | '沟' | '构' | '购' | '关' | '观' | '高' | '告' | '个' | '各' | '根' | '跟' | '更' => Some('g'),
        '理' | '里' | '力' | '历' | '立' | '利' | '例' | '连' | '联' | '练' | '两' | '量' | '聊' | '料' | '列' | '流' | '留' | '六' | '龙' | '路' | '录' | '绿' | '率' | '论' | '落' | '览' => Some('l'),
        '程' | '成' | '城' | '承' | '乘' | '吃' | '持' | '尺' | '充' | '出' | '初' | '除' | '处' | '传' | '窗' | '创' | '词' | '此' | '次' | '从' | '存' | '错' => Some('c'),
        '序' | '需' | '选' | '旋' | '续' => Some('x'),
        '脑' | '内' | '能' | '年' | '念' | '您' | '牛' | '农' | '女' | '暖' => Some('n'),
        '软' | '人' | '认' | '任' | '日' | '容' | '如' | '入' => Some('r'),
        '安' | '按' | '案' | '暗' => Some('a'),
        '二' | '而' | '耳' => Some('e'),
        '平' | '屏' | '评' | '凭' | '品' | '频' | '片' | '篇' | '配' | '朋' | '批' | '皮' | '排' | '盘' | '判' => Some('p'),
        '腾' => Some('t'),
        '棱' => Some('l'),
        _ => None,
    }
}

impl Drop for MmapIndex {
    fn drop(&mut self) {
        unsafe {
            if !self.view.Value.is_null() {
                let _ = UnmapViewOfFile(self.view);
            }
            if !self.mapping_handle.is_invalid() {
                let _ = CloseHandle(self.mapping_handle);
            }
            if !self.file_handle.is_invalid() {
                let _ = CloseHandle(self.file_handle);
            }
        }
    }
}

pub fn index_file_path(base_dir: &Path) -> PathBuf {
    base_dir.join(".cache").join("search_index.bin")
}

fn classify(ext: &str, is_dir: bool) -> FileCategory {
    if is_dir {
        return FileCategory::Folder;
    }
    match ext.to_ascii_lowercase().as_str() {
        "rs" | "toml" | "ts" | "tsx" | "js" | "jsx" | "py" | "c" | "cpp" | "h" | "hpp" | "go"
        | "java" | "cs" | "json" | "yaml" | "yml" | "sql" | "sh" | "ps1" | "html" | "css" => {
            FileCategory::Code
        }
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "md" | "txt" | "csv" => {
            FileCategory::Doc
        }
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "svg" | "ico" | "psd" => FileCategory::Image,
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "gif" => FileCategory::Video,
        _ => FileCategory::Other,
    }
}

fn cat_from_u8(v: u8) -> FileCategory {
    match v {
        1 => FileCategory::Code,
        2 => FileCategory::Doc,
        3 => FileCategory::Image,
        4 => FileCategory::Video,
        5 => FileCategory::Folder,
        _ => FileCategory::Other,
    }
}
