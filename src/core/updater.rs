//! 轻量级版本检查模块（基于 Windows 原生 WinHTTP + miniserde，零额外依赖）
//! - 查询 GitHub Releases 最新版本，比对本地 `CARGO_PKG_VERSION`
//! - 解析更新说明与下载页链接，供 UI 展示并一键跳转浏览器下载

use miniserde::json::{self, Value};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::core::{PCWSTR, w};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_PAGE_URL: &str = "https://github.com/jamie-fu/PrismLite/releases";

const GITHUB_API_HOST: &str = "api.github.com";
const GITHUB_LATEST_PATH: &str = "/repos/jamie-fu/PrismLite/releases/latest";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub title: String,
    pub notes: String,
    pub download_url: String,
    pub published_date: String,
}

/// 同步请求 GitHub Releases 最新版本（请在后台线程调用）
pub fn check_latest_release() -> Result<ReleaseInfo, String> {
    let bytes = winhttp_get_github_json(GITHUB_API_HOST, GITHUB_LATEST_PATH)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "响应编码不是有效 UTF-8".to_string())?;
    parse_release_json(text, CURRENT_VERSION)
}

pub fn parse_release_json(raw_json: &str, current_version: &str) -> Result<ReleaseInfo, String> {
    let root: Value =
        json::from_str(raw_json).map_err(|_| "解析 GitHub Release JSON 失败".to_string())?;
    let obj = match root {
        Value::Object(m) => m,
        _ => return Err("Release 响应格式异常".to_string()),
    };

    let tag_name = get_str(&obj, "tag_name")
        .ok_or_else(|| "Release 中缺少 tag_name 字段".to_string())?;
    let latest_version = normalize_version(&tag_name);
    if latest_version.is_empty() {
        return Err("无效的版本号格式".to_string());
    }

    let title = get_str(&obj, "name")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| tag_name.clone());

    let raw_body = get_str(&obj, "body").unwrap_or_default();
    let notes = format_release_notes(&raw_body);

    let html_url = get_str(&obj, "html_url")
        .filter(|u| u.starts_with("https://github.com/"))
        .unwrap_or_else(|| RELEASES_PAGE_URL.to_string());

    let published_date = get_str(&obj, "published_at")
        .map(|s| s.chars().take(10).collect::<String>())
        .unwrap_or_default();

    let current_norm = normalize_version(current_version);
    let has_update = is_newer_version(&current_norm, &latest_version);

    Ok(ReleaseInfo {
        current_version: current_norm,
        latest_version,
        has_update,
        title,
        notes,
        download_url: html_url,
        published_date,
    })
}

fn get_str(obj: &miniserde::json::Object, key: &str) -> Option<String> {
    match obj.get(key) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

pub fn normalize_version(v: &str) -> String {
    v.trim().trim_start_matches(['v', 'V']).to_string()
}

/// 比较语义化版本号（如 "0.2.1" vs "0.2.10"）
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let parse = |s: &str| -> Vec<u32> {
        let base = normalize_version(s);
        let core = base.split(['-', '+']).next().unwrap_or("");
        core.split('.')
            .filter_map(|p| p.trim().parse::<u32>().ok())
            .collect()
    };

    let mut cur_parts = parse(current);
    let mut lat_parts = parse(latest);
    if cur_parts.is_empty() || lat_parts.is_empty() {
        return false;
    }

    let len = cur_parts.len().max(lat_parts.len());
    cur_parts.resize(len, 0);
    lat_parts.resize(len, 0);

    lat_parts > cur_parts
}

/// 将 Markdown 格式的 Release Notes 整理为适合桌面纯文本控件展示的摘要
fn format_release_notes(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n");
    let mut lines = Vec::new();
    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches('#')
            .trim()
            .replace("**", "")
            .replace('`', "");
        let cleaned = if let Some(rest) = cleaned.strip_prefix("- ") {
            format!("• {rest}")
        } else if let Some(rest) = cleaned.strip_prefix("* ") {
            format!("• {rest}")
        } else {
            cleaned
        };
        if !cleaned.is_empty() {
            lines.push(cleaned);
        }
        if lines.len() >= 12 {
            break;
        }
    }

    if lines.is_empty() {
        "暂无详细更新说明，可点击右侧按钮前往 Releases 页面查看。".to_string()
    } else {
        lines.join("\n")
    }
}

fn winhttp_get_github_json(host: &str, path: &str) -> Result<Vec<u8>, String> {
    unsafe {
        let h_session = WinHttpOpen(
            w!("PrismLite-Updater/1.0"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            return Err("WinHttpOpen 初始化失败".to_string());
        }

        let host_w: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
        let h_connect = WinHttpConnect(h_session, PCWSTR(host_w.as_ptr()), 443, 0);
        if h_connect.is_null() {
            let _ = WinHttpCloseHandle(h_session);
            return Err("连接 GitHub 服务器失败".to_string());
        }

        let path_w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let h_req = WinHttpOpenRequest(
            h_connect,
            w!("GET"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if h_req.is_null() {
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("创建 HTTPS 请求失败".to_string());
        }

        let _ = WinHttpSetTimeouts(h_req, 5000, 5000, 5000, 8000);
        let headers = w!("Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n");

        let ok = WinHttpSendRequest(h_req, Some(headers.as_wide()), None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(h_req, std::ptr::null_mut()).is_ok();

        let mut status_code: u32 = 0;
        if ok {
            let mut sz = std::mem::size_of::<u32>() as u32;
            let _ = WinHttpQueryHeaders(
                h_req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status_code as *mut u32 as *mut std::ffi::c_void),
                &mut sz,
                std::ptr::null_mut(),
            );
        }

        let mut out = Vec::new();
        if ok && (200..300).contains(&status_code) {
            loop {
                let mut avail = 0u32;
                if WinHttpQueryDataAvailable(h_req, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let mut chunk = vec![0u8; avail as usize];
                let mut read = 0u32;
                if WinHttpReadData(
                    h_req,
                    chunk.as_mut_ptr() as *mut std::ffi::c_void,
                    avail,
                    &mut read,
                )
                .is_err()
                    || read == 0
                {
                    break;
                }
                out.extend_from_slice(&chunk[..read as usize]);
                if out.len() > 512 * 1024 {
                    break;
                }
            }
        }

        let _ = WinHttpCloseHandle(h_req);
        let _ = WinHttpCloseHandle(h_connect);
        let _ = WinHttpCloseHandle(h_session);

        if ok && (200..300).contains(&status_code) && !out.is_empty() {
            Ok(out)
        } else if status_code == 404 {
            Err("暂未找到已发布的 Release".to_string())
        } else if status_code == 403 || status_code == 429 {
            Err("GitHub API 访问受限，请稍后再试或直接前往下载页".to_string())
        } else if ok && status_code != 0 {
            Err(format!("GitHub 返回 HTTP {status_code}"))
        } else {
            Err("无法连接 GitHub，请检查网络或代理设置".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_works() {
        assert!(is_newer_version("0.2.1", "0.2.2"));
        assert!(is_newer_version("0.2.1", "v0.2.10"));
        assert!(is_newer_version("0.2.1", "0.3.0"));
        assert!(is_newer_version("0.2.1", "1.0.0"));
        assert!(!is_newer_version("0.2.1", "0.2.1"));
        assert!(!is_newer_version("0.2.1", "v0.2.0"));
        assert!(!is_newer_version("0.3.0", "0.2.9"));
    }

    #[test]
    fn parse_release_json_extracts_fields() {
        let sample = r####"{
            "tag_name": "v0.3.0",
            "name": "PrismLite v0.3.0",
            "html_url": "https://github.com/jamie-fu/PrismLite/releases/tag/v0.3.0",
            "published_at": "2026-12-15T08:00:00Z",
            "body": "### 更新内容\r\n- 新增 **检查更新** 入口\r\n* 优化内存占用"
        }"####;
        let info = parse_release_json(sample, "0.2.1").unwrap();
        assert_eq!(info.latest_version, "0.3.0");
        assert!(info.has_update);
        assert_eq!(info.published_date, "2026-12-15");
        assert_eq!(
            info.download_url,
            "https://github.com/jamie-fu/PrismLite/releases/tag/v0.3.0"
        );
        assert!(info.notes.contains("• 新增 检查更新 入口"));
        assert!(info.notes.contains("• 优化内存占用"));
    }
}
