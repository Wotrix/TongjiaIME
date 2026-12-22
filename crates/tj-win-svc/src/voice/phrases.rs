//! 语音快捷短语 / 口令展开（直接复用桐家常用语 `snippets.txt`）：
//! - 当用户在常用语中配置了 `触发词\t正文`（如 `我的邮箱\twotrix@example.com`），
//!   语音说出该触发词时自动展开为完整正文并跳过 AI 润色，防止邮箱、地址、模板被改写；
//! - 支持去标点/大小写归一精确匹配，以及基于桐家 `TjDict` 的中文同音容错匹配；
//! - 支持 `{{date}}` / `{{time}}` / `{{datetime}}` / `{{weekday}}` / `{{clipboard}}` 动态变量展开。

use rustc_hash::FxHashMap;
use std::sync::OnceLock;
use tj_dict::TjDict;

#[derive(Debug, Clone)]
pub struct PhraseRule {
    pub trigger: String,
    pub body: String,
}

/// 解析 `snippets.txt` 原始行列表，仅提取带有显式触发词（`触发词\t正文`）的短语规则。
pub fn parse_snippet_phrases(lines: &[String]) -> Vec<PhraseRule> {
    let mut out = Vec::new();
    for raw in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((trig, body)) = trimmed.split_once('\t') else {
            continue;
        };
        let trigger = trig.trim();
        let body = body.trim().replace("\\n", "\n");
        if trigger.is_empty() || body.is_empty() {
            continue;
        }
        out.push(PhraseRule {
            trigger: trigger.to_string(),
            body,
        });
    }
    out
}

/// 剥离中英文标点与空白并转小写，消除语音断句标点（如「我的邮箱。」→「我的邮箱」）对口令命中的干扰。
pub fn normalize_spoken_key(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_whitespace()
                && !c.is_ascii_punctuation()
                && !matches!(
                    c,
                    '，' | '。' | '！' | '？' | '、' | '；' | '：' | '（' | '）'
                        | '“' | '”' | '‘' | '’' | '《' | '》' | '【' | '】' | '…' | '—'
                )
        })
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 从 `TjDict` 懒构建一次常用单字 → 主音节 ID 映射表（供中文同音口令容错匹配，零字符串分配）。
fn char_syllable_table(dict: &TjDict) -> &'static FxHashMap<char, u16> {
    static MAP: OnceLock<FxHashMap<char, u16>> = OnceLock::new();
    MAP.get_or_init(|| {
        let tbl = tj_core::SyllableTable::global();
        let mut best: FxHashMap<char, (u16, u32)> = FxHashMap::default();
        for b in b'a'..=b'z' {
            let prefix = [b];
            let p_str = std::str::from_utf8(&prefix).unwrap_or("");
            for &sid in tbl.completions_for_prefix(p_str) {
                for hit in dict.lookup_chars(sid, 256) {
                    let mut chars = hit.word.chars();
                    if let (Some(c), None) = (chars.next(), chars.next()) {
                        let entry = best.entry(c).or_insert((sid.0, 0));
                        if hit.freq > entry.1 {
                            *entry = (sid.0, hit.freq);
                        }
                    }
                }
            }
        }
        best.into_iter().map(|(c, (sid, _))| (c, sid)).collect()
    })
}

#[derive(PartialEq, Eq)]
enum SigAtom {
    Syllable(u16),
    Ascii(char),
}

fn pinyin_signature(s: &str, py_map: &FxHashMap<char, u16>) -> Option<Vec<SigAtom>> {
    let norm = normalize_spoken_key(s);
    if norm.is_empty() {
        return None;
    }
    let mut has_han = false;
    let mut parts: Vec<SigAtom> = Vec::new();
    for ch in norm.chars() {
        if let Some(&sid) = py_map.get(&ch) {
            has_han = true;
            parts.push(SigAtom::Syllable(sid));
        } else if ch.is_ascii_alphanumeric() {
            parts.push(SigAtom::Ascii(ch));
        } else {
            return None;
        }
    }
    if !has_han || parts.len() < 2 {
        return None;
    }
    Some(parts)
}

/// 尝试将口述文本匹配为快捷短语正文（优先精确匹配，其次中文同音容错匹配）。
/// 若命中则同时展开日期/时间/剪贴板动态变量并返回展开后的最终文本。
pub fn match_and_expand(
    spoken: &str,
    snippet_lines: &[String],
    dict: Option<&TjDict>,
    clipboard_text: Option<&str>,
) -> Option<String> {
    let rules = parse_snippet_phrases(snippet_lines);
    if rules.is_empty() {
        return None;
    }
    let spoken_norm = normalize_spoken_key(spoken);
    if spoken_norm.is_empty() {
        return None;
    }

    // 1. 精确归一匹配（去标点、去空格、大小写无关）
    for r in &rules {
        if normalize_spoken_key(&r.trigger) == spoken_norm {
            return Some(expand_voice_variables(&r.body, clipboard_text));
        }
    }

    // 2. 中文同音容错匹配（例如口述识别成「我的游箱」仍可命中「我的邮箱」）
    if let Some(d) = dict {
        let py_map = char_syllable_table(d);
        if let Some(spoken_sig) = pinyin_signature(&spoken_norm, py_map) {
            for r in &rules {
                if let Some(rule_sig) = pinyin_signature(&r.trigger, py_map) {
                    if rule_sig == spoken_sig {
                        return Some(expand_voice_variables(&r.body, clipboard_text));
                    }
                }
            }
        }
    }

    None
}

/// 展开动态模板变量：支持 `{{date}}` / `{{time}}` / `{{datetime}}` / `{{weekday}}` / `{{clipboard}}`
/// 以及桐家 `vmode::expand_macro_vars` 既有的宏变量。
pub fn expand_voice_variables(template: &str, clipboard_text: Option<&str>) -> String {
    let mut out = tj_filter::vmode::expand_macro_vars(template);
    if !out.contains("{{") {
        return out;
    }
    let (date, time, datetime, weekday) = current_local_datetime_parts();
    out = out
        .replace("{{date}}", &date)
        .replace("{{time}}", &time)
        .replace("{{datetime}}", &datetime)
        .replace("{{weekday}}", &weekday)
        .replace("{{clipboard}}", clipboard_text.unwrap_or(""));
    out
}

#[repr(C)]
struct WinSystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(lp_system_time: *mut WinSystemTime);
}

fn current_local_datetime_parts() -> (String, String, String, String) {
    unsafe {
        let mut st: WinSystemTime = std::mem::zeroed();
        GetLocalTime(&mut st);
        let date = format!("{:04}-{:02}-{:02}", st.year, st.month, st.day);
        let time = format!("{:02}:{:02}", st.hour, st.minute);
        let datetime = format!("{date} {time}");
        let weekday = match st.day_of_week {
            0 => "星期日",
            1 => "星期一",
            2 => "星期二",
            3 => "星期三",
            4 => "星期四",
            5 => "星期五",
            6 => "星期六",
            _ => "",
        }
        .to_string();
        (date, time, datetime, weekday)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_exact_and_strips_punctuation() {
        let lines = vec![
            "# 注释行".to_string(),
            "无触发词普通常用语".to_string(),
            "我的邮箱\twotrix@example.com".to_string(),
            "今日进度\t【{{date}}】已完成联调，剪贴板：{{clipboard}}".to_string(),
        ];
        assert_eq!(
            match_and_expand("我的邮箱。", &lines, None, None).as_deref(),
            Some("wotrix@example.com")
        );
        let expanded = match_and_expand("今日进度！", &lines, None, Some("OK")).unwrap();
        assert!(expanded.starts_with("【20"));
        assert!(expanded.ends_with("剪贴板：OK"));
        assert!(match_and_expand("随便说句话", &lines, None, None).is_none());
    }

    #[test]
    fn matches_homophone_with_syllable_map() {
        let mut py_map: FxHashMap<char, u16> = FxHashMap::default();
        py_map.insert('我', 1);
        py_map.insert('的', 2);
        py_map.insert('邮', 3);
        py_map.insert('游', 3);
        py_map.insert('箱', 4);
        let a = pinyin_signature("我的邮箱", &py_map);
        let b = pinyin_signature("我的游箱。", &py_map);
        assert!(a.is_some() && a == b);
    }
}
