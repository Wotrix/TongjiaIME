//! 原生 Rime `.dict.yaml` 词库解析器（完整兼容雾凇拼音 rime-ice / 万象拼音等标准格式）
//! - 支持标准 3 列格式：`词\t带空格拼音\t权重`（及 2 列无权重默认权重）
//! - 支持 `tencent.dict.yaml` 的 2 列无拼音格式：`词\t权重`，依据 `8105.dict.yaml` 主读音表自动注音

use anyhow::Result;
use rustc_hash::FxHashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use tj_core::{syllable::canonicalize_syllable, SyllableId, SyllableTable};

#[derive(Debug, Clone)]
pub struct RimeEntry {
    pub word: String,
    pub pinyin_key: String,
    pub segmented_pinyin: String,
    pub freq: u32,
    pub syl_count: u8,
}

#[derive(Debug, Clone)]
pub struct RimeCharEntry {
    pub word: String,
    pub syllable: SyllableId,
    pub freq: u32,
}

/// 解析 Rime 单字表（如 `8105.dict.yaml` / `41448.dict.yaml`）
pub fn parse_rime_char_dict(path: &Path, default_weight: u32) -> Result<Vec<RimeCharEntry>> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let syl_tbl = SyllableTable::global();
    let mut in_body = false;
    let mut saw_header = false;
    let mut out = Vec::new();

    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !in_body {
            if trimmed == "---" {
                saw_header = true;
                continue;
            }
            if trimmed == "..." {
                in_body = true;
                continue;
            }
            if saw_header {
                continue;
            }
            in_body = true;
        }

        let mut parts = trimmed.split('\t');
        let Some(word) = parts.next() else {
            continue;
        };
        let Some(py_raw) = parts.next() else {
            continue;
        };
        if word.chars().count() != 1 {
            continue;
        }
        let weight_str = parts.next().unwrap_or("");
        let freq: u32 = weight_str
            .trim()
            .parse::<u64>()
            .map(|v| v.min(u32::MAX as u64) as u32)
            .unwrap_or(default_weight);

        let py = normalize_rime_syllable(py_raw.trim());
        if let Some(sid) = syl_tbl.lookup(&py) {
            out.push(RimeCharEntry {
                word: word.to_string(),
                syllable: sid,
                freq,
            });
        }
    }
    Ok(out)
}

/// 从 `8105.dict.yaml` 构建单字主读音表（遵循 Rime 规则：只保留每个字最高权重的主读音，避免多音字误注）
pub fn build_primary_char_pinyin_map(chars: &[RimeCharEntry]) -> FxHashMap<char, (String, u32)> {
    let mut map: FxHashMap<char, (String, u32)> = FxHashMap::default();
    for c in chars {
        let Some(ch) = c.word.chars().next() else {
            continue;
        };
        let py = c.syllable.as_str().to_string();
        let entry = map.entry(ch).or_insert_with(|| (py.clone(), 0));
        if c.freq > entry.1 {
            entry.0 = py;
            entry.1 = c.freq;
        }
    }
    map
}

/// 解析带拼音的 Rime 词组表（如 `base.dict.yaml` / `ext.dict.yaml` / `others.dict.yaml`）
pub fn parse_rime_phrase_dict(path: &Path, default_weight: u32) -> Result<Vec<RimeEntry>> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let syl_tbl = SyllableTable::global();
    let mut in_body = false;
    let mut saw_header = false;
    let mut out = Vec::new();

    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !in_body {
            if trimmed == "---" {
                saw_header = true;
                continue;
            }
            if trimmed == "..." {
                in_body = true;
                continue;
            }
            if saw_header {
                continue;
            }
            in_body = true;
        }

        let mut parts = trimmed.split('\t');
        let Some(word) = parts.next() else {
            continue;
        };
        let Some(py_raw) = parts.next() else {
            continue;
        };
        let char_count = word.chars().count();
        if char_count < 2 || char_count > 12 {
            continue;
        }
        // 只保留纯汉字词条（跳过含标点/数字/奇怪符号的杂项）
        if !word.chars().all(is_cjk_char) {
            continue;
        }

        let mut segs: Vec<String> = Vec::with_capacity(char_count);
        let mut ok = true;
        for raw_syl in py_raw.split_whitespace() {
            let norm = normalize_rime_syllable(raw_syl);
            if syl_tbl.lookup(&norm).is_none() {
                ok = false;
                break;
            }
            segs.push(norm);
        }
        if !ok || segs.len() != char_count {
            continue;
        }

        let weight_str = parts.next().unwrap_or("");
        let freq: u32 = weight_str
            .trim()
            .parse::<u64>()
            .map(|v| v.min(u32::MAX as u64) as u32)
            .unwrap_or(default_weight);

        let pinyin_key: String = segs.iter().map(|s| s.as_str()).collect();
        let segmented_pinyin = segs.join("'");
        out.push(RimeEntry {
            word: word.to_string(),
            pinyin_key,
            segmented_pinyin,
            freq,
            syl_count: char_count as u8,
        });
    }
    Ok(out)
}

/// 解析无拼音列的 Rime 大词库（如 `tencent.dict.yaml`: `词\t权重`），自动按主读音表注音
pub fn parse_rime_word_only_dict(
    path: &Path,
    char_map: &FxHashMap<char, (String, u32)>,
    default_weight: u32,
) -> Result<Vec<RimeEntry>> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut in_body = false;
    let mut saw_header = false;
    let mut out = Vec::new();

    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !in_body {
            if trimmed == "---" {
                saw_header = true;
                continue;
            }
            if trimmed == "..." {
                in_body = true;
                continue;
            }
            if saw_header {
                continue;
            }
            in_body = true;
        }

        let mut parts = trimmed.split('\t');
        let Some(word) = parts.next() else {
            continue;
        };
        let char_count = word.chars().count();
        if char_count < 3 || char_count > 10 {
            continue;
        }
        if !word.chars().all(is_cjk_char) {
            continue;
        }
        let mut segs: Vec<&str> = Vec::with_capacity(char_count);
        let mut ok = true;
        for ch in word.chars() {
            if let Some((py, _)) = char_map.get(&ch) {
                segs.push(py.as_str());
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let weight_str = parts.next().unwrap_or("");
        let freq: u32 = weight_str
            .trim()
            .parse::<u64>()
            .map(|v| v.min(u32::MAX as u64) as u32)
            .unwrap_or(default_weight);

        let pinyin_key: String = segs.iter().copied().collect();
        let segmented_pinyin = segs.join("'");
        out.push(RimeEntry {
            word: word.to_string(),
            pinyin_key,
            segmented_pinyin,
            freq,
            syl_count: char_count as u8,
        });
    }
    Ok(out)
}

/// 解析 Rime 英文词库（如 `en.dict.yaml` / `en_ext.dict.yaml`）
pub fn parse_rime_english_dict(path: &Path) -> Result<Vec<(String, String, u32)>> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut in_body = false;
    let mut saw_header = false;
    let mut out = Vec::new();

    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !in_body {
            if trimmed == "---" {
                saw_header = true;
                continue;
            }
            if trimmed == "..." {
                in_body = true;
                continue;
            }
            if saw_header {
                continue;
            }
            in_body = true;
        }
        let mut parts = trimmed.split('\t');
        let Some(display) = parts.next() else {
            continue;
        };
        let key_raw = parts.next().unwrap_or(display);
        let lower = key_raw.trim().to_ascii_lowercase();
        if lower.len() < 2
            || !lower.bytes().all(|b| b.is_ascii_lowercase())
            || !display.chars().all(|c| {
                c.is_ascii_alphanumeric()
                    || matches!(c, '.' | '-' | '+' | '#' | '/' | ' ')
                    || is_cjk_char(c)
            })
        {
            continue;
        }
        let weight: u32 = parts
            .next()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|v| v.clamp(100, 500_000) as u32)
            .unwrap_or(500);
        out.push((lower, display.to_string(), weight));
    }
    Ok(out)
}

/// 解析雾凇中英混输词表（`en_dicts/cn_en.txt`: `显示词\t编码`，如 `B站\tbzhan`、`U盘\tupan`、`T恤\ttxu`）
pub fn parse_rime_cn_en_dict(path: &Path) -> Result<Vec<(String, String, u32)>> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut seen: FxHashMap<String, String> = FxHashMap::default();

    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split('\t');
        let Some(display) = parts.next() else {
            continue;
        };
        let Some(code_raw) = parts.next() else {
            continue;
        };
        let lower = code_raw.trim().to_ascii_lowercase();
        if lower.len() < 2 || !lower.bytes().all(|b| b.is_ascii_lowercase()) {
            continue;
        }
        let disp = display.trim();
        if disp.is_empty() {
            continue;
        }
        // 只收含非 ASCII 汉字的中英混合词（纯英文由 en_dicts 处理）
        if !disp.chars().any(is_cjk_char) {
            continue;
        }
        seen.entry(lower).or_insert_with(|| disp.to_string());
    }

    Ok(seen
        .into_iter()
        .map(|(lower, display)| (lower, display, 60_000u32))
        .collect())
}

/// 解析雾凇 OpenCC 全量 Emoji 映射表（`opencc/emoji.txt`: `触发词\t触发词 Emoji1 Emoji2...`）
/// 仅收录 2+ 字词且过滤掉 Win11 Segoe UI Emoji 尚未普及的 Unicode 16/17 极新码位，杜绝方框豆腐块
pub fn parse_rime_emoji_dict(path: &Path) -> Result<Vec<(String, String, u32)>> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut out = Vec::new();

    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split('\t');
        let Some(trigger_raw) = parts.next() else {
            continue;
        };
        let Some(vals_raw) = parts.next() else {
            continue;
        };
        let trigger = trigger_raw.trim();
        let char_cnt = trigger.chars().count();
        if char_cnt < 2 || char_cnt > 6 || !trigger.chars().all(is_cjk_char) {
            continue;
        }
        let mut added = 0u32;
        for token in vals_raw.split_whitespace() {
            if token == trigger || token.chars().all(is_cjk_char) {
                continue;
            }
            if !is_safe_win11_emoji(token) {
                continue;
            }
            out.push((trigger.to_string(), token.to_string(), 800u32.saturating_sub(added * 50)));
            added += 1;
            if added >= 2 {
                break;
            }
        }
    }
    Ok(out)
}

#[inline]
fn is_safe_win11_emoji(s: &str) -> bool {
    let mut has_emoji = false;
    for ch in s.chars() {
        let cp = ch as u32;
        // 拒绝 Unicode 16/17 极新 Emoji（避免旧版 Segoe UI Emoji 显示豆腐块 □）
        if (0x1FA89..=0x1FA8F).contains(&cp)
            || (0x1FAD7..=0x1FADF).contains(&cp)
            || (0x1FAE9..=0x1FAFF).contains(&cp)
        {
            return false;
        }
        if (0x2600..=0x27BF).contains(&cp)
            || (0x1F300..=0x1F9FF).contains(&cp)
            || (0x1FA70..=0x1FAE8).contains(&cp)
        {
            has_emoji = true;
        }
    }
    has_emoji
}

#[inline]
fn normalize_rime_syllable(raw: &str) -> String {
    let s = raw.to_ascii_lowercase();
    let mapped = match s.as_str() {
        "nve" => "nve",
        "lve" => "lve",
        "nue" => "nve",
        "lue" => "lve",
        "nv" => "nv",
        "lv" => "lv",
        "nu:" => "nv",
        "lu:" => "lv",
        "ng" => "en",
        other => other,
    };
    canonicalize_syllable(mapped).to_string()
}

#[inline]
fn is_cjk_char(c: char) -> bool {
    let cp = c as u32;
    (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x20000..=0x2A6DF).contains(&cp)
}
