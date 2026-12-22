//! 云端语音识别（OpenAI 兼容 `/v1/audio/transcriptions`）+ Windows DPAPI 密钥加密存储。
//!
//! 特点：
//! - 仅用 Windows 系统自带 WinHTTP，零新增第三方网络库依赖；
//! - 一个兼容协议覆盖 OpenAI、硅基流动（SiliconFlow）、Groq、阿里百炼兼容接口、自建服务等；
//! - API Key 使用 DPAPI (`CryptProtectData` / `CryptUnprotectData`) 仅限当前 Windows 用户解密，
//!   独立存于 `voice_api_key.bin`，绝不写入 `prefs.ini`、日志或诊断报告。

use std::ffi::c_void;
use std::path::Path;
use std::ptr::null_mut;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::LocalFree;
use windows::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts, URL_COMPONENTS,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_FLAG_SECURE,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

/// 云端请求参数
#[derive(Debug, Clone)]
pub struct CloudConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub language: String,
}

const DPAPI_ENTROPY: &[u8] = b"TongjiaIME.VoiceApiKey.v1";

/// 用当前 Windows 用户凭据加密保存 API Key；空串表示删除已保存的 Key。
pub fn save_encrypted_api_key(path: &Path, key: &str) -> Result<(), String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
        return Ok(());
    }
    let encrypted = dpapi_protect(trimmed.as_bytes())?;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(path, encrypted).map_err(|e| format!("保存加密密钥失败：{e}"))
}

/// 读取并解密已保存的 API Key（不存在时返回空字符串）。
pub fn load_encrypted_api_key(path: &Path) -> String {
    let Ok(raw) = std::fs::read(path) else {
        return String::new();
    };
    if raw.is_empty() {
        return String::new();
    }
    dpapi_unprotect(&raw)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_default()
}

/// 判断是否已配置非空 API Key（供设置页展示「已保存」，绝不回传明文 Key）。
pub fn has_saved_api_key(path: &Path) -> bool {
    !load_encrypted_api_key(path).is_empty()
}

fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let mut data_in = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut entropy = CRYPT_INTEGER_BLOB {
            cbData: DPAPI_ENTROPY.len() as u32,
            pbData: DPAPI_ENTROPY.as_ptr() as *mut u8,
        };
        let mut data_out = CRYPT_INTEGER_BLOB::default();
        CryptProtectData(
            &mut data_in,
            PCWSTR::null(),
            Some(&mut entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut data_out,
        )
        .map_err(|e| format!("DPAPI 加密失败：{e}"))?;
        let out = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize).to_vec();
        let _ = LocalFree(Some(windows::Win32::Foundation::HLOCAL(
            data_out.pbData as *mut c_void,
        )));
        Ok(out)
    }
}

fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let mut data_in = CRYPT_INTEGER_BLOB {
            cbData: cipher.len() as u32,
            pbData: cipher.as_ptr() as *mut u8,
        };
        let mut entropy = CRYPT_INTEGER_BLOB {
            cbData: DPAPI_ENTROPY.len() as u32,
            pbData: DPAPI_ENTROPY.as_ptr() as *mut u8,
        };
        let mut data_out = CRYPT_INTEGER_BLOB::default();
        CryptUnprotectData(
            &mut data_in,
            None,
            Some(&mut entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut data_out,
        )
        .map_err(|e| format!("DPAPI 解密失败：{e}"))?;
        let out = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize).to_vec();
        let _ = LocalFree(Some(windows::Win32::Foundation::HLOCAL(
            data_out.pbData as *mut c_void,
        )));
        Ok(out)
    }
}

/// 拼出完整的 `/audio/transcriptions` 端点地址。
pub fn resolve_transcriptions_url(base_url: &str) -> Result<String, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("请先填写云端 API 地址（Base URL）".into());
    }
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return Err("API 地址必须以 https:// 或 http:// 开头".into());
    }
    if trimmed.ends_with("/audio/transcriptions") {
        Ok(trimmed.to_string())
    } else if trimmed.ends_with("/v1") || trimmed.ends_with("/compatible-mode/v1") {
        Ok(format!("{trimmed}/audio/transcriptions"))
    } else {
        Ok(format!("{trimmed}/audio/transcriptions"))
    }
}

/// 构造 `multipart/form-data` 请求体（上传 WAV 音频 + model + 可选 language + 可选热词 prompt）。
pub fn build_multipart_body(
    boundary: &str,
    wav_bytes: &[u8],
    model: &str,
    language: &str,
    prompt: Option<&str>,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav_bytes.len() + 640);
    let push_field = |buf: &mut Vec<u8>, name: &str, value: &str| {
        buf.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        buf.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        buf.extend_from_slice(value.as_bytes());
        buf.extend_from_slice(b"\r\n");
    };

    push_field(&mut body, "model", model.trim());
    let lang = language.trim();
    if !lang.is_empty() && lang != "auto" {
        // OpenAI / Whisper 兼容接口期望 ISO-639-1（如 zh / en / ja / ko）
        let iso = if lang == "yue" { "zh" } else { lang };
        push_field(&mut body, "language", iso);
    }
    if let Some(p) = prompt.map(str::trim).filter(|s| !s.is_empty()) {
        push_field(&mut body, "prompt", p);
    }
    push_field(&mut body, "response_format", "json");

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\n",
    );
    body.extend_from_slice(b"Content-Type: audio/wav\r\n\r\n");
    body.extend_from_slice(wav_bytes);
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

/// 从 JSON（或纯文本）响应中提取识别文本；非 2xx 时尽量提取服务端错误摘要。
pub fn parse_transcription_response(status: u32, raw_body: &[u8]) -> Result<String, String> {
    let text_body = String::from_utf8_lossy(raw_body);
    if !(200..300).contains(&status) {
        let detail = serde_json::from_str::<serde_json::Value>(&text_body)
            .ok()
            .and_then(|v| {
                v.get("error")
                    .and_then(|e| e.get("message").or(Some(e)))
                    .or_else(|| v.get("message"))
                    .and_then(|m| m.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| text_body.chars().take(120).collect());
        let hint = match status {
            401 | 403 => "API Key 无效或无权限",
            404 => "接口地址不存在（请检查 Base URL 与模型名）",
            429 => "请求频率受限或额度不足",
            500..=599 => "云端服务端异常",
            _ => "云端返回错误",
        };
        return Err(if detail.trim().is_empty() {
            format!("{hint}（HTTP {status}）")
        } else {
            format!("{hint}（HTTP {status}）：{}", detail.trim())
        });
    }

    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text_body) {
        if let Some(t) = v.get("text").and_then(|x| x.as_str()) {
            return Ok(t.trim().to_string());
        }
    }
    Ok(text_body.trim().to_string())
}

/// 调用云端接口识别 16 kHz 单声道音频（可选传入热词 `prompt` 提升专有名词识别率）。
pub fn transcribe_cloud_with_prompt(
    cfg: &CloudConfig,
    pcm_16k: &[f32],
    prompt: Option<&str>,
) -> Result<String, String> {
    let url = resolve_transcriptions_url(&cfg.base_url)?;
    if cfg.api_key.trim().is_empty() {
        return Err("请先填写云端 API Key".into());
    }
    if cfg.model.trim().is_empty() {
        return Err("请先填写云端语音模型名".into());
    }
    let wav = tj_asr::wav::encode_wav_16k_mono(pcm_16k);
    let boundary = "----TongjiaVoiceBoundary7MA4YWxkTrZu0gW";
    let body = build_multipart_body(boundary, &wav, &cfg.model, &cfg.language, prompt);
    let headers = format!(
        "Authorization: Bearer {}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nAccept: application/json\r\n",
        cfg.api_key.trim()
    );
    let (status, resp_bytes) = winhttp_post(&url, &headers, &body, 30_000)?;
    parse_transcription_response(status, &resp_bytes)
}

/// 调用云端接口识别 16 kHz 单声道音频。
#[allow(dead_code)]
pub fn transcribe_cloud(cfg: &CloudConfig, pcm_16k: &[f32]) -> Result<String, String> {
    transcribe_cloud_with_prompt(cfg, pcm_16k, None)
}

/// 设置页「测试连接」：发送一段 0.4 秒静音 WAV，验证地址、Key 与模型名是否可用。
pub fn test_connection(cfg: &CloudConfig) -> Result<String, String> {
    let url = resolve_transcriptions_url(&cfg.base_url)?;
    if cfg.api_key.trim().is_empty() {
        return Err("请先输入或保存 API Key".into());
    }
    if cfg.model.trim().is_empty() {
        return Err("请先填写模型名称".into());
    }
    // 0.4 秒极低底噪测试音频（避免部分服务端拒绝纯全 0 或过短音频）
    let probe: Vec<f32> = (0..6400)
        .map(|i| if i % 2 == 0 { 0.0005 } else { -0.0005 })
        .collect();
    let wav = tj_asr::wav::encode_wav_16k_mono(&probe);
    let boundary = "----TongjiaVoiceProbeBoundary9K2P";
    let body = build_multipart_body(boundary, &wav, &cfg.model, &cfg.language, None);
    let headers = format!(
        "Authorization: Bearer {}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nAccept: application/json\r\n",
        cfg.api_key.trim()
    );
    let (status, resp_bytes) = winhttp_post(&url, &headers, &body, 15_000)?;
    let _ = parse_transcription_response(status, &resp_bytes)?;
    Ok(format!("连接成功（HTTP {status}），模型 {} 可用", cfg.model.trim()))
}

struct WinHttpGuard(*mut c_void);
impl Drop for WinHttpGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn winhttp_post(
    url: &str,
    headers: &str,
    body: &[u8],
    timeout_ms: i32,
) -> Result<(u32, Vec<u8>), String> {
    unsafe {
        let url_w = to_wide_null(url);
        let mut host_buf = vec![0u16; 256];
        let mut path_buf = vec![0u16; 1024];
        let mut comps = URL_COMPONENTS {
            dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
            lpszHostName: PWSTR(host_buf.as_mut_ptr()),
            dwHostNameLength: host_buf.len() as u32,
            lpszUrlPath: PWSTR(path_buf.as_mut_ptr()),
            dwUrlPathLength: path_buf.len() as u32,
            ..Default::default()
        };
        WinHttpCrackUrl(&url_w[..url_w.len() - 1], 0, &mut comps)
            .map_err(|e| format!("无法解析 API 地址：{e}"))?;

        let host_len = comps.dwHostNameLength as usize;
        let path_len = comps.dwUrlPathLength as usize;
        let mut host_w = host_buf[..host_len].to_vec();
        host_w.push(0);
        let mut path_w = if path_len == 0 {
            to_wide_null("/")
        } else {
            let mut v = path_buf[..path_len].to_vec();
            v.push(0);
            v
        };
        let is_https = url.trim_start().to_ascii_lowercase().starts_with("https://");
        let port = comps.nPort;

        let agent = to_wide_null("TongjiaIME/1.0");
        let h_session = WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            return Err("初始化网络会话失败".into());
        }
        let _g_session = WinHttpGuard(h_session);
        let _ = WinHttpSetTimeouts(h_session, 8_000, 8_000, timeout_ms, timeout_ms);

        let h_conn = WinHttpConnect(h_session, PCWSTR(host_w.as_ptr()), port, 0);
        if h_conn.is_null() {
            return Err("无法连接到云端服务器".into());
        }
        let _g_conn = WinHttpGuard(h_conn);

        let verb = to_wide_null("POST");
        let flags = if is_https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let h_req = WinHttpOpenRequest(
            h_conn,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path_w.as_mut_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if h_req.is_null() {
            return Err("创建网络请求失败".into());
        }
        let _g_req = WinHttpGuard(h_req);

        let headers_w = to_wide_null(headers);
        let _ = WinHttpAddRequestHeaders(
            h_req,
            &headers_w[..headers_w.len() - 1],
            WINHTTP_ADDREQ_FLAG_ADD,
        );

        let body_len = body.len() as u32;
        WinHttpSendRequest(
            h_req,
            None,
            Some(body.as_ptr() as *const c_void),
            body_len,
            body_len,
            0,
        )
        .map_err(|e| format!("发送请求失败（请检查网络或代理）：{e}"))?;

        WinHttpReceiveResponse(h_req, null_mut())
            .map_err(|e| format!("等待云端响应超时或失败：{e}"))?;

        let mut status: u32 = 0;
        let mut status_size = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            h_req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut status_size,
            null_mut(),
        );

        let mut resp = Vec::new();
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(h_req, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read: u32 = 0;
            if WinHttpReadData(h_req, chunk.as_mut_ptr() as *mut c_void, avail, &mut read).is_err()
                || read == 0
            {
                break;
            }
            resp.extend_from_slice(&chunk[..read as usize]);
        }
        Ok((status, resp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_openai_compatible_endpoints() {
        assert_eq!(
            resolve_transcriptions_url("https://api.openai.com/v1").unwrap(),
            "https://api.openai.com/v1/audio/transcriptions"
        );
        assert_eq!(
            resolve_transcriptions_url("https://api.siliconflow.cn/v1/").unwrap(),
            "https://api.siliconflow.cn/v1/audio/transcriptions"
        );
        assert_eq!(
            resolve_transcriptions_url("https://example.com/v1/audio/transcriptions").unwrap(),
            "https://example.com/v1/audio/transcriptions"
        );
        assert!(resolve_transcriptions_url("not-a-url").is_err());
    }

    #[test]
    fn multipart_body_contains_model_language_and_wav() {
        let wav = tj_asr::wav::encode_wav_16k_mono(&[0.0; 160]);
        let body = build_multipart_body(
            "BND123",
            &wav,
            "FunAudioLLM/SenseVoiceSmall",
            "zh",
            Some("常用专有名词：桐家、Rust"),
        );
        let s = String::from_utf8_lossy(&body);
        assert!(s.contains("--BND123\r\n"));
        assert!(s.contains("name=\"model\"\r\n\r\nFunAudioLLM/SenseVoiceSmall"));
        assert!(s.contains("name=\"language\"\r\n\r\nzh"));
        assert!(s.contains("name=\"prompt\"\r\n\r\n常用专有名词：桐家、Rust"));
        assert!(s.contains("filename=\"speech.wav\""));
        assert!(s.ends_with("--BND123--\r\n"));
    }

    #[test]
    fn parses_success_and_error_json() {
        assert_eq!(
            parse_transcription_response(200, "{\"text\": \"  你好世界  \"}".as_bytes()).unwrap(),
            "你好世界"
        );
        let err = parse_transcription_response(
            401,
            br#"{"error":{"message":"Incorrect API key provided"}}"#,
        )
        .unwrap_err();
        assert!(err.contains("API Key 无效"));
        assert!(err.contains("Incorrect API key"));
    }

    #[test]
    fn dpapi_roundtrip_protects_key() {
        let secret = "Tongjia DPAPI round trip test";
        let enc = dpapi_protect(secret.as_bytes()).unwrap();
        assert_ne!(enc, secret.as_bytes());
        let dec = dpapi_unprotect(&enc).unwrap();
        assert_eq!(dec, secret.as_bytes());
    }
}
