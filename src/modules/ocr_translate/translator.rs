//! 基于 Windows 原生 WinHTTP 的免 Key 在线翻译（零 OpenSSL / reqwest / tokio 依赖）
//! - 支持微软 Edge 免费翻译 / 谷歌公开接口 / 有道公开接口 / 自动回退
//! - 支持自动检测语言与指定目标语言（en / ja / ko / fr / de / zh-CN）

use miniserde::json::{self, Value};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::core::{PCWSTR, w};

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

    let order: [&str; 3] = match preferred_engine {
        "google" => ["google", "microsoft", "youdao"],
        "youdao" => ["youdao", "google", "microsoft"],
        _ => ["microsoft", "google", "youdao"],
    };

    let mut last_err = String::from("所有免 Key 翻译节点均不可达");
    for engine in order {
        let res = match engine {
            "microsoft" => translate_microsoft_edge(trimmed, source_lang, target_lang),
            "google" => translate_google_gtx(trimmed, source_lang, target_lang),
            "youdao" => {
                // 有道免费老接口仅对中英互译友好；若目标是日/韩/法/德则优先走谷歌或微软
                if matches!(target_lang, "en" | "zh" | "zh-CN" | "zh-Hans") {
                    translate_youdao_free(trimmed)
                } else {
                    continue;
                }
            }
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

fn translate_microsoft_edge(
    text: &str,
    source_lang: &str,
    target_lang: &str,
) -> Result<String, String> {
    let token_bytes = winhttp_request(
        "edge.microsoft.com",
        443,
        "GET",
        "/translate/auth",
        None,
        None,
    )?;
    let token = String::from_utf8(token_bytes).map_err(|e| e.to_string())?;
    let to_lang = match target_lang {
        "zh" | "zh-CN" | "zh-Hans" => "zh-Hans",
        "ja" => "ja",
        "ko" => "ko",
        "fr" => "fr",
        "de" => "de",
        _ => "en",
    };
    let from_part = match source_lang {
        "zh" | "zh-CN" => "&from=zh-Hans",
        "en" => "&from=en",
        _ => "",
    };
    let path = format!("/translate?api-version=3.0{from_part}&to={to_lang}");
    let body = format!("[{{\"Text\":{}}}]", json::to_string(text));
    let headers = format!(
        "Authorization: Bearer {}\r\nContent-Type: application/json; charset=utf-8\r\n",
        token.trim()
    );
    let resp = winhttp_request(
        "api-edge.cognitive.microsofttranslator.com",
        443,
        "POST",
        &path,
        Some(&headers),
        Some(body.as_bytes()),
    )?;
    let resp_str = String::from_utf8(resp).map_err(|e| e.to_string())?;
    let Value::Array(arr) =
        json::from_str::<Value>(&resp_str).map_err(|_| "解析微软翻译 JSON 失败")?
    else {
        return Err("微软翻译响应格式异常".to_string());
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
    Err("微软翻译未返回译文".to_string())
}

fn translate_google_gtx(
    text: &str,
    source_lang: &str,
    target_lang: &str,
) -> Result<String, String> {
    let sl = match source_lang {
        "zh" | "zh-CN" => "zh-CN",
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
    let path = format!(
        "/translate_a/single?client=gtx&sl={sl}&tl={tl}&dt=t&q={}",
        url_encode(text)
    );
    let resp = winhttp_request("translate.googleapis.com", 443, "GET", &path, None, None)?;
    let resp_str = String::from_utf8(resp).map_err(|e| e.to_string())?;
    let Value::Array(root) =
        json::from_str::<Value>(&resp_str).map_err(|_| "解析谷歌翻译 JSON 失败")?
    else {
        return Err("谷歌翻译响应格式异常".to_string());
    };
    let mut out = String::new();
    if let Some(Value::Array(segments)) = root.first() {
        for seg in segments {
            if let Value::Array(pair) = seg {
                if let Some(Value::String(s)) = pair.first() {
                    out.push_str(s);
                }
            }
        }
    }
    if out.is_empty() {
        Err("谷歌翻译未返回译文".to_string())
    } else {
        Ok(out)
    }
}

fn translate_youdao_free(text: &str) -> Result<String, String> {
    let path = format!("/translate?&doctype=json&type=AUTO&i={}", url_encode(text));
    let resp = winhttp_request("fanyi.youdao.com", 443, "GET", &path, None, None)?;
    let resp_str = String::from_utf8(resp).map_err(|e| e.to_string())?;
    let Value::Object(root) =
        json::from_str::<Value>(&resp_str).map_err(|_| "解析有道翻译 JSON 失败")?
    else {
        return Err("有道翻译响应格式异常".to_string());
    };
    let mut out = String::new();
    if let Some(Value::Array(lines)) = root.get("translateResult") {
        for line in lines {
            if let Value::Array(items) = line {
                for item in items {
                    if let Value::Object(o) = item {
                        if let Some(Value::String(tgt)) = o.get("tgt") {
                            out.push_str(tgt);
                        }
                    }
                }
                out.push('\n');
            }
        }
    }
    let out = out.trim().to_string();
    if out.is_empty() {
        Err("有道翻译未返回译文".to_string())
    } else {
        Ok(out)
    }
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
            w!("SnowAirLite/0.1"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            return Err("WinHttpOpen 失败".to_string());
        }
        // 严格限制超时（DNS 2.5s / 连接 3s / 发送 3s / 接收 4.5s），避免不可达节点卡死几十秒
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

        let mut out = Vec::new();
        if ok {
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

        if ok && !out.is_empty() {
            Ok(out)
        } else {
            Err("网络请求超时或无响应".to_string())
        }
    }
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
