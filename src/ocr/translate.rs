// SPDX-License-Identifier: GPL-3.0-only
//! 轻量翻译客户端（纯 WinHTTP，零额外依赖）：
//! - 微软翻译（免 Key，Edge 公共翻译令牌，国内直连稳定，默认）；
//! - Google 翻译（免 Key，GTX 公共接口）；
//! - 自定义 OpenAI 兼容 API（DeepSeek / 通义 / 智谱 / OpenAI / 本机 Ollama）。

use windows::Win32::Networking::WinHttp::*;
use windows::core::{PCWSTR, w};

use super::engine::is_cjk;
use super::{OcrConfig, TranslateProvider};

/// 根据文本语种自动建议目标语言：中文占比 ≥ 20% 译为英文，否则译为简体中文。
pub fn suggest_target(text: &str) -> &'static str {
    let mut cjk = 0usize;
    let mut total = 0usize;
    for c in text.chars() {
        if !c.is_whitespace() {
            total += 1;
            if is_cjk(c) {
                cjk += 1;
            }
        }
    }
    if total > 0 && cjk * 5 >= total { "en" } else { "zh-Hans" }
}

/// 按所选提供方执行翻译。
pub fn translate(text: &str, target_lang: &str, cfg: &OcrConfig) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    match cfg.provider {
        TranslateProvider::Google => translate_google(trimmed, target_lang),
        TranslateProvider::MyMemory => translate_mymemory(trimmed, target_lang),
        TranslateProvider::OpenAi => translate_openai(trimmed, target_lang, cfg),
    }
}

/// Google 免 Key 翻译（使用 `clients5.google.com` 词典接口，配额更宽松，返回 `["译文", "源语言"]`）。
fn translate_google(text: &str, target_lang: &str) -> Result<String, String> {
    let tl = match target_lang {
        "zh-Hans" | "zh-CN" => "zh-CN",
        "ja" => "ja",
        _ => "en",
    };
    let q = url_encode(text);
    let path = format!("/translate_a/t?client=dict-chrome-ex&sl=auto&tl={tl}&q={q}");
    let body = http_request("GET", "clients5.google.com", 443, true, &path, None, None)?;
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|_| format!("Google 翻译响应非 JSON：{}", preview_err(&body)))?;
    let out = extract_google_t(&v).ok_or_else(|| format!("Google 翻译返回格式异常：{}", preview_err(&body)))?;
    Ok(out.replace("\r\n", "\n").replace('\n', "\r\n"))
}

fn extract_google_t(v: &serde_json::Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        return Some(s.to_string());
    }
    let arr = v.as_array()?;
    if let Some(s) = arr.first().and_then(|x| x.as_str()) {
        return Some(s.to_string());
    }
    let mut out = String::new();
    for item in arr {
        if let Some(s) = item.as_str() {
            out.push_str(s);
        } else if let Some(s) = item.get(0).and_then(|x| x.as_str()) {
            out.push_str(s);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// MyMemory 免费免 Key 翻译接口（全球/国内直连，无需令牌）。
fn translate_mymemory(text: &str, target_lang: &str) -> Result<String, String> {
    let to = match target_lang {
        "zh-Hans" | "zh-CN" => "zh-CN",
        "ja" => "ja",
        _ => "en",
    };
    let from = if suggest_target(text) == "en" { "zh-CN" } else { "en" };
    let from = if from == to { "autodetect" } else { from };
    let q = url_encode(text);
    let path = format!("/get?q={q}&langpair={from}|{to}");
    let body = http_request("GET", "api.mymemory.translated.net", 443, true, &path, None, None)?;
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|_| format!("MyMemory 翻译响应非 JSON：{}", preview_err(&body)))?;
    let translated = v
        .pointer("/responseData/translatedText")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("MyMemory 翻译返回为空：{}", preview_err(&body)))?;
    Ok(translated.replace("\r\n", "\n").replace('\n', "\r\n"))
}

fn translate_openai(text: &str, target_lang: &str, cfg: &OcrConfig) -> Result<String, String> {
    if cfg.api_url.trim().is_empty() {
        return Err("尚未配置自定义 API 地址，请点击「API 设置」填写或切换微软/Google 翻译".into());
    }
    let (https, host, port, path) = parse_url(cfg.api_url.trim())?;
    let lang_name = match target_lang {
        "en" => "English",
        "ja" => "Japanese",
        _ => "Simplified Chinese",
    };
    let model = if cfg.model.trim().is_empty() {
        "gpt-4o-mini"
    } else {
        cfg.model.trim()
    };
    let payload = serde_json::json!({
        "model": model,
        "temperature": 0.2,
        "messages": [
            { "role": "system", "content": format!("Translate the user text accurately into {lang_name}. Output only the translation without explanation.") },
            { "role": "user", "content": text }
        ]
    });
    let body_str = payload.to_string();
    let mut headers = String::from("Content-Type: application/json\r\n");
    if !cfg.api_key.trim().is_empty() {
        headers.push_str(&format!("Authorization: Bearer {}\r\n", cfg.api_key.trim()));
    }
    let resp = http_request(
        "POST",
        &host,
        port,
        https,
        &path,
        Some(&headers),
        Some(body_str.as_bytes()),
    )?;
    let v: serde_json::Value =
        serde_json::from_str(&resp).map_err(|_| format!("API 响应非 JSON：{}", preview_err(&resp)))?;
    if let Some(err) = v.pointer("/error/message").and_then(|x| x.as_str()) {
        return Err(format!("API 错误: {err}"));
    }
    let content = v
        .pointer("/choices/0/message/content")
        .and_then(|x| x.as_str())
        .ok_or_else(|| "API 响应缺少 choices[0].message.content".to_string())?;
    Ok(content.trim().replace("\r\n", "\n").replace('\n', "\r\n"))
}

pub fn parse_url(url: &str) -> Result<(bool, String, u16, String), String> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("接口地址需以 http:// 或 https:// 开头".into());
    };
    let (host_port, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().map_err(|_| "无效端口号")?),
        None => (host_port.to_string(), if https { 443 } else { 80 }),
    };
    if host.is_empty() {
        return Err("无效主机名".into());
    }
    Ok((https, host, port, path))
}

fn http_request(
    method: &str,
    host: &str,
    port: u16,
    https: bool,
    path: &str,
    headers: Option<&str>,
    body: Option<&[u8]>,
) -> Result<String, String> {
    unsafe {
        let session = WinHttpOpen(
            w!("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen 失败".into());
        }
        let _ = WinHttpSetTimeouts(session, 8000, 8000, 15000, 20000);
        let host_w = wide(host);
        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("连接服务器失败".into());
        }
        let method_w = wide(method);
        let path_w = wide(path);
        let flags = if https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let req = WinHttpOpenRequest(
            conn,
            PCWSTR(method_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("创建 HTTP 请求失败".into());
        }
        if let Some(h) = headers {
            let hw = wide(h);
            let _ = WinHttpAddRequestHeaders(req, &hw[..hw.len() - 1], WINHTTP_ADDREQ_FLAG_ADD);
        }
        let (ptr, len) = match body {
            Some(b) => (Some(b.as_ptr() as *const _), b.len() as u32),
            None => (None, 0),
        };
        let ok = WinHttpSendRequest(req, None, ptr, len, len, 0).is_ok()
            && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();
        if !ok {
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("网络请求失败（请检查网络或切换翻译引擎）".into());
        }
        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut status_len,
            std::ptr::null_mut(),
        );
        let mut out = Vec::new();
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read = 0u32;
            if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err() || read == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..read as usize]);
        }
        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);
        let text = String::from_utf8(out).map_err(|_| "响应非 UTF-8 文本".to_string())?;
        if status >= 400 {
            return Err(format!("HTTP {status}：{}", preview_err(&text)));
        }
        Ok(text)
    }
}

fn preview_err(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        return "空响应".into();
    }
    t.chars().take(80).collect()
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggest_target_flips_cjk_and_latin() {
        assert_eq!(suggest_target("这是一段中文测试文本"), "en");
        assert_eq!(suggest_target("Hello world from AirPick"), "zh-Hans");
    }

    #[test]
    fn parse_url_extracts_scheme_host_port_path() {
        assert_eq!(
            parse_url("https://api.deepseek.com/v1/chat/completions").unwrap(),
            (true, "api.deepseek.com".into(), 443, "/v1/chat/completions".into())
        );
        assert_eq!(
            parse_url("http://localhost:11434/v1/chat/completions").unwrap(),
            (false, "localhost".into(), 11434, "/v1/chat/completions".into())
        );
    }
}
