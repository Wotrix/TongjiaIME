//! 语音 AI 润色、语音翻译、选区改写与划词翻译（OpenAI 兼容 `/chat/completions`）。
//!
//! 特点：
//! - 复用 `voice::cloud::winhttp_post`，零新增网络依赖；
//! - 支持 DeepSeek / 阿里云百炼 / 火山方舟豆包 / SiliconFlow / OpenAI / Groq / 本地 Ollama；
//! - 结合当前前台应用名自动匹配润色风格（编程 Prompt / 即时聊天 / 正式书面），并注入个人词典热词；
//! - 任何网络异常都返回明确错误，由上层无损回落到原始 ASR 转写，绝不丢失用户说出的内容。

use crate::voice::cloud::winhttp_post;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct LlmConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub custom_prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VocabEntry {
    pub term: String,
    /// 可选精确纠错源词（格式：`错词=>正词`）
    pub replace_from: Option<String>,
}

/// 解析用户自定义术语词典（每行一词，或 `错词=>正词` / `错词->正词` 替换规则）。
pub fn parse_vocab_lines(raw: &str) -> Vec<VocabEntry> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let s = line.trim();
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        if let Some((from, to)) = s.split_once("=>").or_else(|| s.split_once("->")) {
            let f = from.trim();
            let t = to.trim();
            if !f.is_empty() && !t.is_empty() {
                out.push(VocabEntry {
                    term: t.to_string(),
                    replace_from: Some(f.to_string()),
                });
            }
        } else {
            out.push(VocabEntry {
                term: s.to_string(),
                replace_from: None,
            });
        }
    }
    out
}

/// 对任意 ASR 输出（包括纯离线模式）应用 `错词=>正词` 精确替换规则。
pub fn apply_vocab_replacements(text: &str, entries: &[VocabEntry]) -> String {
    let mut s = text.to_string();
    for e in entries {
        if let Some(ref from) = e.replace_from {
            if !from.is_empty() && from != &e.term {
                s = s.replace(from, &e.term);
            }
        }
    }
    s
}

/// 根据前台进程名判断应用场景（返回 `(场景键, 中文风格说明)`）。
pub fn classify_app_scene(exe_name: Option<&str>) -> (&'static str, &'static str) {
    let lower = exe_name.unwrap_or("").to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    match stem {
        "code" | "code-insiders" | "cursor" | "windsurf" | "trae" | "idea64" | "pycharm64"
        | "clion64" | "rustrover64" | "goland64" | "webstorm64" | "devenv" | "zed"
        | "windowsterminal" | "wt" | "powershell" | "pwsh" | "cmd" | "alacritty" | "wezterm-gui" => {
            ("prompt", "编程 / AI 指令（保留英文大小写与技术术语，多点需求自然分条）")
        }
        "wechat" | "weixin" | "qq" | "tim" | "feishu" | "lark" | "dingtalk" | "wework"
        | "wxwork" | "slack" | "discord" | "telegram" => {
            ("chat", "即时聊天（去除卡顿语气词与改口，保持自然口语，不要过度书面化）")
        }
        "outlook" | "olk" | "foxmail" | "thunderbird" | "winword" | "wps" | "notion"
        | "obsidian" | "typora" | "onenote" | "excel" | "powerpnt" => {
            ("formal", "文档 / 邮件（语言清晰正式、逻辑通顺、长内容合理分段）")
        }
        _ => ("clean", "通用清晰（去语气词、合并改口、补全标点，忠实原意不扩写）"),
    }
}

/// 目标翻译语言显示名
pub fn target_lang_label(code: &str) -> &'static str {
    match code.trim().to_ascii_lowercase().as_str() {
        "en" => "英语",
        "zh" => "简体中文",
        "ja" => "日语",
        "ko" => "韩语",
        "fr" => "法语",
        "de" => "德语",
        "es" => "西班牙语",
        "ru" => "俄语",
        "zh-tw" => "繁体中文",
        _ => "英语",
    }
}

/// 判断一段文本是否主要为中文（供划词翻译自动双向互译）。
pub fn is_mostly_chinese(text: &str) -> bool {
    let mut cjk = 0usize;
    let mut latin = 0usize;
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
            cjk += 1;
        } else if ch.is_ascii_alphabetic() {
            latin += 1;
        }
    }
    cjk > 0 && cjk * 2 >= latin
}

/// 拼出 `/chat/completions` 端点地址。
pub fn resolve_chat_url(base_url: &str) -> Result<String, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("请先填写 AI 模型接口地址（Base URL）".into());
    }
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return Err("AI 接口地址必须以 https:// 或 http:// 开头".into());
    }
    if trimmed.ends_with("/chat/completions") {
        Ok(trimmed.to_string())
    } else {
        Ok(format!("{trimmed}/chat/completions"))
    }
}

fn is_local_url(url: &str) -> bool {
    let low = url.to_ascii_lowercase();
    low.starts_with("http://127.0.0.1")
        || low.starts_with("http://localhost")
        || low.starts_with("http://[::1]")
}

fn format_vocab_hint(terms: &[String]) -> String {
    if terms.is_empty() {
        return String::new();
    }
    let joined: Vec<&str> = terms.iter().take(60).map(|s| s.as_str()).collect();
    format!("\n常用专有名词与术语（请严格按此拼写）：{}", joined.join("、"))
}

/// 1. 语音口述智能润色（去语气词/改口/重复/自动分条 + 应用场景风格 + 热词保护）
pub fn polish_dictation(
    cfg: &LlmConfig,
    raw_text: &str,
    style: &str,
    app_exe: Option<&str>,
    vocab_terms: &[String],
) -> Result<String, String> {
    let effective_style = if style == "auto" || style.is_empty() {
        classify_app_scene(app_exe).0
    } else {
        style
    };
    let style_rule = match effective_style {
        "chat" => "语气保持自然轻松的日常聊天风格，保留必要的口语感，不要过度书面或官腔，短句结尾不必强加句号。",
        "formal" => "整理为清晰、得体的书面表达，长内容按逻辑自然分段。",
        "prompt" => "面向编程或 AI 对话场景：准确保留英文大小写、代码标识符与技术术语；若包含多个要求或步骤，整理为简洁的编号或条目列表。",
        _ => "忠实原意，输出干净、自然、可直接发送的文字。",
    };
    let custom = cfg.custom_prompt.trim();
    let custom_block = if custom.is_empty() {
        String::new()
    } else {
        format!("\n用户补充要求：{custom}")
    };
    let vocab_block = format_vocab_hint(vocab_terms);

    let system = format!(
        "你是桐家输入法的语音文字整理助手。请将用户的语音转写草稿整理为最终可直接上屏的文本：\n\
         1. 删除口癖、语气词（如嗯、啊、那个、就是说）、无意义重复与卡顿。\n\
         2. 识别中途改口（如「明天三点，不对四点」只保留「明天4点」）。\n\
         3. 合理补全标点与阿拉伯数字（时间/金额/数量），修正明显同音错字。\n\
         4. 严禁回答、解释、扩写或添加任何前后缀说明，只输出整理后的最终文本。\n\
         风格要求：{style_rule}{vocab_block}{custom_block}"
    );
    call_chat_completion(cfg, "polish", &system, raw_text, 0.2, 10_000)
}

/// 2. 语音翻译（先去口癖与改口，再直接输出地道目标语言）
pub fn translate_speech(
    cfg: &LlmConfig,
    raw_text: &str,
    target_lang: &str,
    vocab_terms: &[String],
) -> Result<String, String> {
    let lang_name = target_lang_label(target_lang);
    let vocab_block = format_vocab_hint(vocab_terms);
    let system = format!(
        "你是桐家输入法的实时语音翻译助手。请先清理语音草稿中的语气词、重复与中途改口，再将其直接翻译为自然、地道的{lang_name}。\n\
         要求：只输出最终译文，不要包含原文、解释、引号或任何额外说明。{vocab_block}"
    );
    call_chat_completion(cfg, "voice_translate", &system, raw_text, 0.2, 12_000)
}

/// 3. 选区语音改写（选中任意文本 + 语音指令 → 原地改写/润色/翻译/摘要）
pub fn rewrite_selection(
    cfg: &LlmConfig,
    selected_text: &str,
    voice_instruction: &str,
    vocab_terms: &[String],
) -> Result<String, String> {
    let vocab_block = format_vocab_hint(vocab_terms);
    let system = format!(
        "你是桐家输入法的选区文本改写助手。用户选中了一段原文，并用语音给出了修改指令。\n\
         请严格按指令处理原文，只输出最终可直接替换原文的文本，不要输出任何解释、标题或代码块围栏。{vocab_block}"
    );
    let user = format!("【选中原文】\n{selected_text}\n\n【语音指令】\n{voice_instruction}");
    call_chat_completion(cfg, "rewrite", &system, &user, 0.25, 14_000)
}

/// 4. 划词翻译（自动双向互译：原文已是目标语时自动互译中/英），返回 `(译文, 实际目标语言标签)`。
pub fn lookup_translate(
    cfg: &LlmConfig,
    selected_text: &str,
    preferred_target: &str,
) -> Result<(String, &'static str), String> {
    let pref = preferred_target.trim().to_ascii_lowercase();
    let src_is_zh = is_mostly_chinese(selected_text);
    let actual_code = if pref == "zh" || pref.is_empty() {
        if src_is_zh { "en" } else { "zh" }
    } else if pref == "en" {
        if src_is_zh { "en" } else { "zh" }
    } else {
        pref.as_str()
    };
    let lang_name = target_lang_label(actual_code);
    let system = format!(
        "你是精准简洁的划词翻译助手。请将用户选中的内容准确、自然地翻译为{lang_name}。\n\
         若是单个词或短语，给出核心释义即可；若是句子或段落，保留原有格式与术语。只输出译文，不加任何前缀。"
    );
    let translated = call_chat_completion(cfg, "lookup", &system, selected_text, 0.15, 12_000)?;
    Ok((translated, lang_name))
}

/// 目标翻译语言短标签（供紧凑候选条/语种胶囊显示）
pub fn short_lang_label(code: &str) -> &'static str {
    match code.trim().to_ascii_lowercase().as_str() {
        "auto" | "" => "自动",
        "en" => "英",
        "zh" => "中",
        "ja" => "日",
        "ko" => "韩",
        "fr" => "法",
        "de" => "德",
        "es" => "西",
        "ru" => "俄",
        "zh-tw" => "繁",
        _ => "英",
    }
}

/// 根据原文与用户选择的目标语解析实际目标语代码（`auto` 时自动中↔英双向互译）
pub fn resolve_inline_target_code<'a>(text: &str, preferred_target: &'a str) -> &'a str {
    let pref = preferred_target.trim();
    if pref.is_empty() || pref.eq_ignore_ascii_case("auto") {
        if is_mostly_chinese(text) {
            "en"
        } else {
            "zh"
        }
    } else {
        pref
    }
}

/// 5. 输入法内「边打边译」（单句/多语种轻量直译，仅返回可直接上屏的译文与目标语短标签）。
pub fn inline_translate(
    cfg: &LlmConfig,
    text: &str,
    preferred_target: &str,
) -> Result<(String, &'static str), String> {
    let actual_code = resolve_inline_target_code(text, preferred_target);
    let lang_name = target_lang_label(actual_code);
    let system = format!(
        "你是输入法实时边打边译助手。请将用户输入准确、自然地翻译为{lang_name}。\n\
         要求：只输出最终可直接发送的译文，不要包含原文、解释、引号或任何前后缀；保持原句口语或书面语气与末尾标点风格。"
    );
    let translated = call_chat_completion(cfg, "inline_translate", &system, text, 0.15, 10_000)?;
    Ok((translated, short_lang_label(actual_code)))
}

/// 设置页「测试 AI 连接」
pub fn test_llm_connection(cfg: &LlmConfig) -> Result<String, String> {
    let out = call_chat_completion(
        cfg,
        "test",
        "Reply with OK only.",
        "ping",
        0.0,
        12_000,
    )?;
    let preview: String = out.chars().take(24).collect();
    Ok(format!("连接成功，模型 {} 响应正常（{}）", cfg.model.trim(), preview))
}

#[derive(Serialize)]
struct ChatMsg<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Serialize)]
struct ChatReq<'a> {
    model: &'a str,
    messages: [ChatMsg<'a>; 2],
    temperature: f32,
    stream: bool,
}

#[derive(Deserialize)]
struct ChatResp {
    choices: Option<Vec<ChatChoice>>,
    error: Option<ChatErr>,
    usage: Option<ChatUsage>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct ChatUsage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: Option<ChatRespMsg>,
}

#[derive(Deserialize)]
struct ChatRespMsg {
    content: Option<String>,
}

#[derive(Deserialize)]
struct ChatErr {
    message: Option<String>,
}

fn estimate_tokens(text: &str) -> u64 {
    let mut cjk = 0u64;
    let mut other = 0u64;
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch) || ('\u{3000}'..='\u{30FF}').contains(&ch) {
            cjk += 1;
        } else if !ch.is_whitespace() {
            other += 1;
        }
    }
    ((cjk * 3).div_ceil(2) + other.div_ceil(4)).max(1)
}

fn call_chat_completion(
    cfg: &LlmConfig,
    scene: &'static str,
    system_prompt: &str,
    user_text: &str,
    temperature: f32,
    timeout_ms: i32,
) -> Result<String, String> {
    let url = resolve_chat_url(&cfg.base_url)?;
    let model = cfg.model.trim();
    if model.is_empty() {
        return Err("请先填写 AI 模型名称".into());
    }
    let key = cfg.api_key.trim();
    if key.is_empty() && !is_local_url(&url) {
        return Err("请先配置 AI 模型 API Key".into());
    }

    let payload = ChatReq {
        model,
        messages: [
            ChatMsg {
                role: "system",
                content: system_prompt,
            },
            ChatMsg {
                role: "user",
                content: user_text,
            },
        ],
        temperature,
        stream: false,
    };
    let body = serde_json::to_vec(&payload).map_err(|e| format!("构造 AI 请求失败：{e}"))?;
    let mut headers = String::from("Content-Type: application/json\r\nAccept: application/json\r\n");
    if !key.is_empty() {
        headers.push_str(&format!("Authorization: Bearer {key}\r\n"));
    }

    let started = std::time::Instant::now();
    let (status, resp_bytes) = winhttp_post(&url, &headers, &body, timeout_ms)?;
    let (text, usage_opt) = parse_chat_response_with_usage(status, &resp_bytes)?;
    if scene != "test" {
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let (prompt_tok, comp_tok, estimated) = match usage_opt {
            Some(u) if u.prompt_tokens > 0 || u.completion_tokens > 0 || u.total_tokens > 0 => {
                let p = u.prompt_tokens;
                let c = if u.completion_tokens > 0 {
                    u.completion_tokens
                } else {
                    u.total_tokens.saturating_sub(p)
                };
                (p, c, false)
            }
            _ => (
                estimate_tokens(system_prompt) + estimate_tokens(user_text),
                estimate_tokens(&text),
                true,
            ),
        };
        crate::record_text_ai_usage(scene, prompt_tok, comp_tok, estimated, elapsed_ms);
    }
    Ok(text)
}

/// 解析 OpenAI 兼容响应并剥离推理模型可能附带的 `<think>...</think>` 思考块。
#[cfg(test)]
pub fn parse_chat_response(status: u32, body: &[u8]) -> Result<String, String> {
    parse_chat_response_with_usage(status, body).map(|(text, _)| text)
}

/// 解析 OpenAI 兼容响应正文及可选 Token 用量（`usage`）。
pub fn parse_chat_response_with_usage(
    status: u32,
    body: &[u8],
) -> Result<(String, Option<ChatUsage>), String> {
    let raw = String::from_utf8_lossy(body);
    let parsed: Result<ChatResp, _> = serde_json::from_slice(body);
    if !(200..300).contains(&status) {
        if let Ok(resp) = parsed {
            if let Some(msg) = resp.error.and_then(|e| e.message) {
                return Err(format!("AI 接口错误（HTTP {status}）：{msg}"));
            }
        }
        let snippet: String = raw.chars().take(120).collect();
        return Err(format!("AI 接口返回 HTTP {status}：{snippet}"));
    }
    let resp = parsed.map_err(|e| format!("解析 AI 返回失败：{e}"))?;
    let usage = resp.usage;
    let content = resp
        .choices
        .and_then(|mut c| c.drain(..).next())
        .and_then(|c| c.message)
        .and_then(|m| m.content)
        .unwrap_or_default();
    Ok((strip_think_tags(&content).trim().to_string(), usage))
}

fn strip_think_tags(s: &str) -> String {
    let mut rest = s;
    let mut out = String::with_capacity(s.len());
    while let Some(start) = rest.find("<think>") {
        out.push_str(&rest[..start]);
        let after = &rest[start + "<think>".len()..];
        if let Some(end) = after.find("</think>") {
            rest = &after[end + "</think>".len()..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vocab_and_applies_replacements() {
        let entries = parse_vocab_lines(
            "# comment\n通家=>桐家\n库尔索 -> Cursor\nTypeScript\n",
        );
        assert_eq!(entries.len(), 3);
        let out = apply_vocab_replacements("我用通家输入法在库尔索里写代码", &entries);
        assert_eq!(out, "我用桐家输入法在Cursor里写代码");
    }

    #[test]
    fn classifies_app_scenes_accurately() {
        assert_eq!(classify_app_scene(Some("Cursor.exe")).0, "prompt");
        assert_eq!(classify_app_scene(Some("WeChat.exe")).0, "chat");
        assert_eq!(classify_app_scene(Some("WINWORD.EXE")).0, "formal");
        assert_eq!(classify_app_scene(Some("notepad.exe")).0, "clean");
    }

    #[test]
    fn strips_think_tags_from_chat_response() {
        let json = r#"{"choices":[{"message":{"content":"<think>reasoning</think>\n明天下午4点开会。"}}]}"#.as_bytes();
        let out = parse_chat_response(200, json).unwrap();
        assert_eq!(out, "明天下午4点开会。");
    }

    #[test]
    fn detects_chinese_majority_for_bidirectional_lookup() {
        assert!(is_mostly_chinese("这是一个测试句子"));
        assert!(!is_mostly_chinese("This is an English paragraph with API"));
    }

    #[test]
    fn resolves_inline_target_lang_and_short_labels() {
        assert_eq!(resolve_inline_target_code("明天下午开会", "auto"), "en");
        assert_eq!(resolve_inline_target_code("see you tomorrow", "auto"), "zh");
        assert_eq!(resolve_inline_target_code("明天见", "ja"), "ja");
        assert_eq!(short_lang_label("auto"), "自动");
        assert_eq!(short_lang_label("en"), "英");
        assert_eq!(short_lang_label("zh"), "中");
        assert_eq!(short_lang_label("ja"), "日");
        assert_eq!(short_lang_label("zh-tw"), "繁");
    }

    #[test]
    fn parses_usage_tokens_from_chat_response() {
        let json = r#"{"choices":[{"message":{"content":"Hello"}}],"usage":{"prompt_tokens":42,"completion_tokens":8,"total_tokens":50}}"#.as_bytes();
        let (text, usage) = parse_chat_response_with_usage(200, json).unwrap();
        assert_eq!(text, "Hello");
        let u = usage.unwrap();
        assert_eq!(u.prompt_tokens, 42);
        assert_eq!(u.completion_tokens, 8);
        assert_eq!(u.total_tokens, 50);
    }
}
