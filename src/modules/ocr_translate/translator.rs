//! 基于 Windows 原生 WinHTTP 的免 Key 在线翻译（零 OpenSSL / reqwest / tokio 依赖）
//! - 专为国内直连与全球网络优化，四重免 Key 引擎自动回退：
//!   1. 微软必应中国 (cn.bing.com/ttranslatev3，国内免代理直连 + 8 分钟 Token 缓存)
//!   2. 有道翻译 (m.youdao.com/translate，国内毫秒级直连)
//!   3. MyMemory 开放翻译接口 (api.mymemory.translated.net，免代理兜底)
//!   4. 谷歌翻译 (clients5.google.com/translate_a/t，海外/代理可用)

use miniserde::json::{self, Value};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::core::{PCWSTR, w};

const BROWSER_UA: PCWSTR = w!(
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36"
);

#[derive(Clone)]
struct BingToken {
    ig: String,
    key: String,
    token: String,
    fetched_at: Instant,
}

static BING_TOKEN_CACHE: OnceLock<Mutex<Option<BingToken>>> = OnceLock::new();

/// 智能双语互译（含中文译为英文，否则译为简体中文）
pub fn translate_free(text: &str, preferred_engine: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let target = if has_cjk(trimmed) { "en" } else { "zh-CN" };
    translate_to_lang(trimmed, preferred_engine, "auto", target)
}

/// 按指定源语言与目标语言翻译（target: "en" | "ja" | "ko" | "fr" | "de" | "zh-CN"）
/// 对超过 900 字符的超长段落自动按换行/句末标点无损分块翻译并拼接，避免免 Key 节点截断
pub fn translate_to_lang(
    text: &str,
    preferred_engine: &str,
    source_lang: &str,
    target_lang: &str,
) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let chunks = split_long_text_chunks(trimmed, 900);
    if chunks.len() <= 1 {
        return translate_single_chunk(trimmed, preferred_engine, source_lang, target_lang);
    }
    let mut out_parts = Vec::with_capacity(chunks.len());
    for (chunk, sep) in chunks {
        let tr = translate_single_chunk(&chunk, preferred_engine, source_lang, target_lang)?;
        out_parts.push(tr);
        if !sep.is_empty() {
            out_parts.push(sep);
        }
    }
    Ok(out_parts.concat())
}

fn translate_single_chunk(
    trimmed: &str,
    preferred_engine: &str,
    source_lang: &str,
    target_lang: &str,
) -> Result<String, String> {
    // 优先保证国内免代理直连：必应中国 + 有道排在最前，不让国内用户在被墙节点上干等
    let order: [&str; 4] = match preferred_engine {
        "youdao" => ["youdao", "microsoft", "mymemory", "google"],
        "google" => ["google", "microsoft", "youdao", "mymemory"],
        _ => ["microsoft", "youdao", "mymemory", "google"],
    };

    let mut last_err = String::from("所有免 Key 翻译节点均不可达");
    for engine in order {
        let res = match engine {
            "microsoft" => translate_bing_cn(trimmed, source_lang, target_lang),
            "youdao" => translate_youdao_mobile(trimmed, source_lang, target_lang),
            "mymemory" => translate_mymemory(trimmed, source_lang, target_lang),
            "google" => translate_google_clients5(trimmed, source_lang, target_lang),
            _ => continue,
        };
        match res {
            Ok(out) if !out.trim().is_empty() => return Ok(out),
            Ok(_) => {}
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// 1. 微软必应中国 (cn.bing.com/translator -> ttranslatev3)，国内免代理直连、支持全部常用语种
fn translate_bing_cn(
    text: &str,
    source_lang: &str,
    target_lang: &str,
) -> Result<String, String> {
    let tok = get_or_fetch_bing_token(false)?;
    match call_bing_ttranslatev3(&tok, text, source_lang, target_lang) {
        Ok(res) => Ok(res),
        Err(_) => {
            // Token 过期时自动刷新重试 1 次
            let fresh = get_or_fetch_bing_token(true)?;
            call_bing_ttranslatev3(&fresh, text, source_lang, target_lang)
        }
    }
}

fn get_or_fetch_bing_token(force_refresh: bool) -> Result<BingToken, String> {
    let lock = BING_TOKEN_CACHE.get_or_init(|| Mutex::new(None));
    if !force_refresh {
        if let Ok(guard) = lock.lock() {
            if let Some(tok) = guard.as_ref() {
                if tok.fetched_at.elapsed() < Duration::from_secs(480) {
                    return Ok(tok.clone());
                }
            }
        }
    }

    let html_bytes = winhttp_request("cn.bing.com", 443, "GET", "/translator", None, None)?;
    let html = String::from_utf8_lossy(&html_bytes);

    let ig = extract_between(&html, "IG:\"", "\"")
        .ok_or_else(|| "必应中国页面未解析到 IG".to_string())?;
    let helper = extract_between(&html, "params_AbusePreventionHelper = [", "]")
        .or_else(|| extract_between(&html, "params_AbusePreventionHelper=[", "]"))
        .ok_or_else(|| "必应中国页面未解析到 Token".to_string())?;

    let mut parts = helper.split(',');
    let key = parts
        .next()
        .map(|s| s.trim().trim_matches('"').to_string())
        .unwrap_or_default();
    let token = parts
        .next()
        .map(|s| s.trim().trim_matches('"').to_string())
        .unwrap_or_default();
    if key.is_empty() || token.is_empty() {
        return Err("必应中国 Token 参数为空".to_string());
    }

    let fresh = BingToken {
        ig: ig.to_string(),
        key,
        token,
        fetched_at: Instant::now(),
    };
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(fresh.clone());
    }
    Ok(fresh)
}

fn call_bing_ttranslatev3(
    tok: &BingToken,
    text: &str,
    source_lang: &str,
    target_lang: &str,
) -> Result<String, String> {
    let from = match source_lang {
        "zh" | "zh-CN" | "zh-Hans" => "zh-Hans",
        "en" => "en",
        _ => "auto-detect",
    };
    let to = match target_lang {
        "zh" | "zh-CN" | "zh-Hans" => "zh-Hans",
        "ja" => "ja",
        "ko" => "ko",
        "fr" => "fr",
        "de" => "de",
        _ => "en",
    };
    let path = format!("/ttranslatev3?isVertical=1&&IG={}&IID=translator.5028.1", tok.ig);
    let form = format!(
        "fromLang={from}&to={to}&text={}&token={}&key={}",
        url_encode(text),
        url_encode(&tok.token),
        url_encode(&tok.key)
    );
    let headers = "Content-Type: application/x-www-form-urlencoded\r\nReferer: https://cn.bing.com/translator\r\n";
    let resp = winhttp_request(
        "cn.bing.com",
        443,
        "POST",
        &path,
        Some(headers),
        Some(form.as_bytes()),
    )?;
    let resp_str = String::from_utf8(resp).map_err(|e| e.to_string())?;
    let Value::Array(arr) =
        json::from_str::<Value>(&resp_str).map_err(|_| "解析必应中国翻译 JSON 失败")?
    else {
        return Err("必应中国翻译返回异常格式".to_string());
    };
    if let Some(Value::Object(first)) = arr.first() {
        if let Some(Value::Array(trs)) = first.get("translations") {
            if let Some(Value::Object(t0)) = trs.first() {
                if let Some(Value::String(out)) = t0.get("text") {
                    return Ok(out.clone());
                }
            }
        }
    }
    Err("必应中国未返回译文".to_string())
}

/// 将超长文本按换行或中英文句末标点切分为不超过 `max_chars` 的语义块，返回 `(块文本, 衔接分隔符)`
fn split_long_text_chunks(text: &str, max_chars: usize) -> Vec<(String, String)> {
    if text.chars().count() <= max_chars {
        return vec![(text.to_string(), String::new())];
    }
    let mut chunks: Vec<(String, String)> = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0usize;

    for ch in text.chars() {
        cur.push(ch);
        cur_len += 1;
        let is_newline = ch == '\n';
        let is_punct = matches!(ch, '。' | '！' | '？' | '.' | '!' | '?' | '；' | ';');
        if (is_newline && cur_len >= max_chars / 2)
            || (is_punct && cur_len >= (max_chars * 3) / 4)
            || cur_len >= max_chars
        {
            let sep = if is_newline {
                cur.pop();
                "\n".to_string()
            } else if is_punct && matches!(ch, '.' | '!' | '?' | ';') {
                " ".to_string()
            } else {
                String::new()
            };
            let trimmed = cur.trim_matches(|c: char| c == '\r');
            if !trimmed.trim().is_empty() {
                chunks.push((trimmed.to_string(), sep));
            }
            cur.clear();
            cur_len = 0;
        }
    }
    let tail = cur.trim_matches(|c: char| c == '\r');
    if !tail.trim().is_empty() {
        chunks.push((tail.to_string(), String::new()));
    } else if let Some(last) = chunks.last_mut() {
        last.1.clear();
    }
    chunks
}

/// 2. 有道翻译移动极速接口 (m.youdao.com/translate)，国内 ~250ms 直连免代理
fn translate_youdao_mobile(
    text: &str,
    source_lang: &str,
    target_lang: &str,
) -> Result<String, String> {
    let src_is_zh = matches!(source_lang, "zh" | "zh-CN" | "zh-Hans")
        || (source_lang == "auto" && has_cjk(text));
    let ty = match (src_is_zh, target_lang) {
        (true, "en") => "ZH_CN2EN",
        (true, "ja") => "ZH_CN2JA",
        (true, "ko") => "ZH_CN2KR",
        (true, "fr") => "ZH_CN2FR",
        (false, "zh" | "zh-CN" | "zh-Hans") => "AUTO",
        _ => "AUTO",
    };
    let form = format!("inputtext={}&type={ty}", url_encode(text));
    let headers = "Content-Type: application/x-www-form-urlencoded\r\nReferer: https://m.youdao.com/translate\r\n";
    let resp = winhttp_request(
        "m.youdao.com",
        443,
        "POST",
        "/translate",
        Some(headers),
        Some(form.as_bytes()),
    )?;
    let html = String::from_utf8_lossy(&resp);
    let ul = extract_between(&html, "<ul id=\"translateResult\">", "</ul>")
        .ok_or_else(|| "有道翻译未找到结果区块".to_string())?;

    let mut lines = Vec::new();
    let mut rest = ul;
    while let Some(i) = rest.find("<li>") {
        let after = &rest[i + 4..];
        let Some(end) = after.find("</li>") else {
            break;
        };
        let item = decode_html_entities(after[..end].trim());
        if !item.is_empty() {
            lines.push(item);
        }
        rest = &after[end + 5..];
    }
    if lines.is_empty() {
        Err("有道翻译未返回译文".to_string())
    } else {
        Ok(lines.join("\n"))
    }
}

/// 3. MyMemory 开放翻译 API（国内免代理可直连兜底）
fn translate_mymemory(
    text: &str,
    source_lang: &str,
    target_lang: &str,
) -> Result<String, String> {
    let sl = match source_lang {
        "zh" | "zh-CN" | "zh-Hans" => "zh-CN",
        "en" => "en",
        _ => if has_cjk(text) { "zh-CN" } else { "en" },
    };
    let tl = match target_lang {
        "zh" | "zh-CN" | "zh-Hans" => "zh-CN",
        "ja" => "ja",
        "ko" => "ko",
        "fr" => "fr",
        "de" => "de",
        _ => "en",
    };
    let clipped: String = text.chars().take(480).collect();
    let path = format!(
        "/get?q={}&langpair={}%7C{}",
        url_encode(&clipped),
        sl,
        tl
    );
    let resp = winhttp_request("api.mymemory.translated.net", 443, "GET", &path, None, None)?;
    let resp_str = String::from_utf8(resp).map_err(|e| e.to_string())?;
    let Value::Object(root) =
        json::from_str::<Value>(&resp_str).map_err(|_| "解析 MyMemory JSON 失败")?
    else {
        return Err("MyMemory 响应格式异常".to_string());
    };
    if let Some(Value::Object(rd)) = root.get("responseData") {
        if let Some(Value::String(out)) = rd.get("translatedText") {
            let clean = out.trim();
            if !clean.is_empty() && !clean.starts_with("MYMEMORY WARNING") {
                return Ok(clean.to_string());
            }
        }
    }
    Err("MyMemory 未返回译文".to_string())
}

/// 4. 谷歌翻译 clients5 接口（Chrome 扩展端点，POST 传输避免长文 URL 超限）
fn translate_google_clients5(
    text: &str,
    source_lang: &str,
    target_lang: &str,
) -> Result<String, String> {
    let sl = match source_lang {
        "zh" | "zh-CN" | "zh-Hans" => "zh-CN",
        "en" => "en",
        _ => "auto",
    };
    let tl = match target_lang {
        "zh" | "zh-CN" | "zh-Hans" => "zh-CN",
        "ja" => "ja",
        "ko" => "ko",
        "fr" => "fr",
        "de" => "de",
        _ => "en",
    };
    let path = format!("/translate_a/t?client=dict-chrome-ex&sl={sl}&tl={tl}");
    let form = format!("q={}", url_encode(text));
    let headers = "Content-Type: application/x-www-form-urlencoded\r\n";
    let resp = winhttp_request(
        "clients5.google.com",
        443,
        "POST",
        &path,
        Some(headers),
        Some(form.as_bytes()),
    )?;
    let resp_str = String::from_utf8(resp).map_err(|e| e.to_string())?;
    let Value::Array(root) =
        json::from_str::<Value>(&resp_str).map_err(|_| "解析谷歌翻译 JSON 失败")?
    else {
        return Err("谷歌翻译响应格式异常".to_string());
    };
    // 兼容 [["translated", "src_lang"], ...] 与 ["translated", ...] 两种多段响应形态
    let mut joined = String::new();
    for item in &root {
        match item {
            Value::Array(pair) => {
                if let Some(Value::String(s)) = pair.first() {
                    joined.push_str(s);
                }
            }
            Value::String(s) => joined.push_str(s),
            _ => {}
        }
    }
    if !joined.trim().is_empty() {
        return Ok(joined);
    }
    Err("谷歌翻译未返回译文".to_string())
}

fn winhttp_request(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    extra_headers: Option<&str>,
    body: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let host_w: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
    let method_w: Vec<u16> = method.encode_utf16().chain(std::iter::once(0)).collect();
    let path_w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let headers_w: Option<Vec<u16>> = extra_headers.map(|h| h.encode_utf16().collect());

    unsafe {
        let h_session = WinHttpOpen(
            BROWSER_UA,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            return Err("WinHttpOpen 失败".to_string());
        }
        // 严格限制超时（DNS 2.5s / 连接 3s / 发送 3s / 接收 4.5s）
        let _ = WinHttpSetTimeouts(h_session, 2500, 3000, 3000, 4500);

        let h_connect = WinHttpConnect(h_session, PCWSTR(host_w.as_ptr()), port, 0);
        if h_connect.is_null() {
            let _ = WinHttpCloseHandle(h_session);
            return Err("WinHttpConnect 失败".to_string());
        }

        let h_req = WinHttpOpenRequest(
            h_connect,
            PCWSTR(method_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if h_req.is_null() {
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("WinHttpOpenRequest 失败".to_string());
        }

        let body_ptr = body.map(|b| b.as_ptr() as *const std::ffi::c_void);
        let body_len = body.map(|b| b.len() as u32).unwrap_or(0);
        let ok = WinHttpSendRequest(
            h_req,
            headers_w.as_deref(),
            body_ptr,
            body_len,
            body_len,
            0,
        )
        .is_ok()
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
                if out.len() > 2 * 1024 * 1024 {
                    break;
                }
            }
        }

        let _ = WinHttpCloseHandle(h_req);
        let _ = WinHttpCloseHandle(h_connect);
        let _ = WinHttpCloseHandle(h_session);

        if ok && (200..300).contains(&status_code) && !out.is_empty() {
            Ok(out)
        } else if ok && status_code != 0 {
            Err(format!("HTTP {status_code}"))
        } else {
            Err("网络请求超时或无响应".to_string())
        }
    }
}

fn extract_between<'a>(hay: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = hay.find(start)?;
    let rest = &hay[i + start.len()..];
    let j = rest.find(end)?;
    Some(&rest[..j])
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
}

pub fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_long_text_chunks_preserves_all_content() {
        let short = "短句不拆分";
        assert_eq!(split_long_text_chunks(short, 900).len(), 1);

        let para = "第一段测试句子，用于验证超长文本按标点和换行安全切块。\n".repeat(45);
        let chunks = split_long_text_chunks(&para, 300);
        assert!(chunks.len() >= 3);
        for (c, _) in &chunks {
            assert!(c.chars().count() <= 300);
        }
        let rebuilt: String = chunks.into_iter().map(|(c, sep)| format!("{c}{sep}")).collect();
        assert_eq!(rebuilt.trim(), para.trim());
    }

    #[test]
    #[ignore] // 需联网运行：cargo test live_china_translators_work -- --ignored --nocapture
    fn live_china_translators_work() {
        let bing_en = translate_bing_cn("今天下午三点开会评审方案", "auto", "en");
        println!("BingCN zh->en: {bing_en:?}");
        assert!(bing_en.is_ok(), "BingCN zh->en failed: {bing_en:?}");

        let bing_zh = translate_bing_cn("Hello world, PrismLite is super fast.", "auto", "zh-CN");
        println!("BingCN en->zh: {bing_zh:?}");
        assert!(bing_zh.is_ok(), "BingCN en->zh failed: {bing_zh:?}");

        let yd_en = translate_youdao_mobile("今天下午三点开会评审方案", "auto", "en");
        println!("Youdao zh->en: {yd_en:?}");
        assert!(yd_en.is_ok(), "Youdao zh->en failed: {yd_en:?}");

        let yd_zh = translate_youdao_mobile("Hello world", "auto", "zh-CN");
        println!("Youdao en->zh: {yd_zh:?}");
        assert!(yd_zh.is_ok(), "Youdao en->zh failed: {yd_zh:?}");
    }
}
