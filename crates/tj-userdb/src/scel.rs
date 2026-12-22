//! 纯 Rust 跨平台第三方词库解析器（零外部依赖，Windows / Android / iOS 全平台共享）：
//! - 搜狗细胞词库二进制格式（`.scel`）
//! - Rime YAML 词库（`.dict.yaml` / `.yaml`）
//! - 通用文本/TSV 词表（`.txt` / `.tsv`，支持 `词\t拼音\t词频`、`拼音\t词`、`词 拼音`）

use rustc_hash::FxHashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct ImportedEntry {
    pub word: String,
    pub segmented_pinyin: String,
    pub clean_pinyin: String,
    pub count: u32,
}

const SCEL_MAGIC: &[u8; 4] = b"\x40\x15\x00\x00";
const SCEL_PY_OFFSET: usize = 0x1540;
const SCEL_PY_MAGIC: &[u8; 4] = b"\x9D\x01\x00\x00";
const SCEL_WORDS_OFFSET: usize = 0x2628;

/// 按魔数或扩展名自动识别并解析 `.scel` / `.dict.yaml` / `.txt` / `.tsv`
pub fn parse_external_dict_file(path: &Path) -> Result<Vec<ImportedEntry>, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取文件失败: {}", e))?;
    if bytes.len() >= 4 && &bytes[..4] == SCEL_MAGIC {
        return parse_scel_bytes(&bytes);
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "scel" {
        return parse_scel_bytes(&bytes);
    }
    let text = String::from_utf8(bytes)
        .or_else(|e| Ok::<String, ()>(String::from_utf8_lossy(e.as_bytes()).into_owned()))
        .unwrap();
    Ok(parse_text_or_rime_dict(&text))
}

#[inline]
fn read_u16_le(data: &[u8], off: usize) -> Option<u16> {
    let slice = data.get(off..off + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn decode_utf16le(data: &[u8]) -> String {
    let mut u16s = Vec::with_capacity(data.len() / 2);
    for chunk in data.chunks_exact(2) {
        let code = u16::from_le_bytes([chunk[0], chunk[1]]);
        if code == 0 {
            break;
        }
        u16s.push(code);
    }
    String::from_utf16_lossy(&u16s)
}

/// 纯安全 Rust 解析搜狗 `.scel` 细胞词库二进制字节流（带全边界检查，永不 panic）
pub fn parse_scel_bytes(data: &[u8]) -> Result<Vec<ImportedEntry>, String> {
    if data.len() < SCEL_WORDS_OFFSET || &data[..4] != SCEL_MAGIC {
        return Err("不是有效的搜狗 .scel 词库文件".to_string());
    }
    if data.get(SCEL_PY_OFFSET..SCEL_PY_OFFSET + 4) != Some(SCEL_PY_MAGIC.as_slice()) {
        return Err("搜狗 .scel 拼音表标记缺失或文件已损坏".to_string());
    }

    // 1. 读取拼音索引表（0x1544 .. 0x2628）
    let mut py_table: FxHashMap<u16, String> = FxHashMap::default();
    let mut pos = SCEL_PY_OFFSET + 4;
    while pos + 4 <= SCEL_WORDS_OFFSET.min(data.len()) {
        let Some(idx) = read_u16_le(data, pos) else {
            break;
        };
        let Some(byte_len) = read_u16_le(data, pos + 2).map(|v| v as usize) else {
            break;
        };
        pos += 4;
        if byte_len == 0 || pos + byte_len > SCEL_WORDS_OFFSET.min(data.len()) {
            break;
        }
        let py_raw = decode_utf16le(&data[pos..pos + byte_len]);
        let py_clean: String = py_raw
            .bytes()
            .filter(|b| b.is_ascii_alphabetic())
            .map(|b| b.to_ascii_lowercase() as char)
            .collect();
        if !py_clean.is_empty() {
            py_table.insert(idx, py_clean);
        }
        pos += byte_len;
    }

    // 2. 读取词条块（0x2628 .. EOF）
    let mut out = Vec::new();
    let mut cur = SCEL_WORDS_OFFSET;
    while cur + 4 <= data.len() {
        let Some(same_count) = read_u16_le(data, cur).map(|v| v as usize) else {
            break;
        };
        let Some(py_index_bytes) = read_u16_le(data, cur + 2).map(|v| v as usize) else {
            break;
        };
        cur += 4;
        if same_count == 0
            || py_index_bytes == 0
            || py_index_bytes % 2 != 0
            || cur + py_index_bytes > data.len()
        {
            break;
        }

        let mut syls: Vec<&str> = Vec::with_capacity(py_index_bytes / 2);
        let mut all_valid = true;
        for k in (0..py_index_bytes).step_by(2) {
            if let Some(pid) = read_u16_le(data, cur + k) {
                if let Some(s) = py_table.get(&pid) {
                    syls.push(s.as_str());
                } else {
                    all_valid = false;
                }
            }
        }
        cur += py_index_bytes;

        let seg_py = syls.join("'");
        let clean_py: String = syls.concat();

        for _ in 0..same_count {
            let Some(word_bytes) = read_u16_le(data, cur).map(|v| v as usize) else {
                cur = data.len();
                break;
            };
            cur += 2;
            if word_bytes == 0 || cur + word_bytes > data.len() {
                cur = data.len();
                break;
            }
            let word = decode_utf16le(&data[cur..cur + word_bytes]).trim().to_string();
            cur += word_bytes;

            let Some(ext_len) = read_u16_le(data, cur).map(|v| v as usize) else {
                cur = data.len();
                break;
            };
            cur += 2;
            if cur + ext_len > data.len() {
                cur = data.len();
                break;
            }
            let freq = if ext_len >= 2 {
                read_u16_le(data, cur).unwrap_or(1) as u32
            } else {
                1
            };
            cur += ext_len;

            if all_valid && !word.is_empty() && !clean_py.is_empty() && word.chars().count() <= 14 {
                out.push(ImportedEntry {
                    word,
                    segmented_pinyin: seg_py.clone(),
                    clean_pinyin: clean_py.clone(),
                    count: (freq / 100).clamp(2, 50),
                });
            }
        }
    }

    Ok(out)
}

/// 解析 Rime `.dict.yaml` 与通用 TXT / TSV 词表
pub fn parse_text_or_rime_dict(text: &str) -> Vec<ImportedEntry> {
    let mut out = Vec::new();
    let mut in_yaml_header = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "---" {
            in_yaml_header = true;
            continue;
        }
        if line == "..." {
            in_yaml_header = false;
            continue;
        }
        if in_yaml_header {
            continue;
        }

        // 优先 Tab 分列，其次兼容两段空格分隔（如 `你好 ni'hao` 或 `ni'hao 你好`）
        let cols: Vec<&str> = if line.contains('\t') {
            line.split('\t').map(str::trim).filter(|s| !s.is_empty()).collect()
        } else {
            line.split_whitespace().collect()
        };
        if cols.len() < 2 {
            continue;
        }

        // 自动识别「词 在前」或「拼音 在前」
        let (word, py_raw, freq_opt) = if is_pinyin_column(cols[1]) && !is_pinyin_column(cols[0]) {
            (cols[0], cols[1], cols.get(2).and_then(|s| s.parse::<u32>().ok()))
        } else if is_pinyin_column(cols[0]) && !is_pinyin_column(cols[1]) {
            (cols[1], cols[0], cols.get(2).and_then(|s| s.parse::<u32>().ok()))
        } else {
            continue;
        };

        let char_len = word.chars().count();
        if char_len == 0 || char_len > 14 {
            continue;
        }
        let seg_py = normalize_seg_pinyin(py_raw);
        let clean_py: String = seg_py
            .bytes()
            .filter(|b| b.is_ascii_lowercase())
            .map(|b| b as char)
            .collect();
        if clean_py.is_empty() {
            continue;
        }
        let count = freq_opt.map(|f| (f / 500).clamp(2, 50)).unwrap_or(5);
        out.push(ImportedEntry {
            word: word.to_string(),
            segmented_pinyin: seg_py,
            clean_pinyin: clean_py,
            count,
        });
    }
    out
}

#[inline]
fn is_pinyin_column(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphabetic() || b == b' ' || b == b'\'' || b == b'-')
        && s.bytes().any(|b| b.is_ascii_alphabetic())
}

fn normalize_seg_pinyin(raw: &str) -> String {
    raw.split(|c: char| c == ' ' || c == '\'' || c == '-')
        .filter(|p| !p.is_empty())
        .map(|p| {
            p.bytes()
                .filter(|b| b.is_ascii_alphabetic())
                .map(|b| b.to_ascii_lowercase() as char)
                .collect::<String>()
        })
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("'")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_utf16le(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    }

    #[test]
    fn test_parse_synthetic_scel_and_rime_yaml() {
        // 构造合法最小搜狗 .scel 二进制样本：ni'hao -> 你好
        let mut buf = vec![0u8; SCEL_WORDS_OFFSET];
        buf[..4].copy_from_slice(SCEL_MAGIC);
        buf[SCEL_PY_OFFSET..SCEL_PY_OFFSET + 4].copy_from_slice(SCEL_PY_MAGIC);

        let mut p = SCEL_PY_OFFSET + 4;
        for (idx, py) in [(0u16, "ni"), (1u16, "hao")] {
            let py_b = encode_utf16le(py);
            buf[p..p + 2].copy_from_slice(&idx.to_le_bytes());
            buf[p + 2..p + 4].copy_from_slice(&(py_b.len() as u16).to_le_bytes());
            p += 4;
            buf[p..p + py_b.len()].copy_from_slice(&py_b);
            p += py_b.len();
        }

        // 词条块：1 个词，2 个拼音索引 (0, 1) -> "你好"
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&4u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        let w_b = encode_utf16le("你好");
        buf.extend_from_slice(&(w_b.len() as u16).to_le_bytes());
        buf.extend_from_slice(&w_b);
        buf.extend_from_slice(&10u16.to_le_bytes());
        buf.extend_from_slice(&500u16.to_le_bytes());
        buf.extend_from_slice(&[0u8; 8]);

        let parsed = parse_scel_bytes(&buf).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].word, "你好");
        assert_eq!(parsed[0].clean_pinyin, "nihao");
        assert_eq!(parsed[0].segmented_pinyin, "ni'hao");

        // Rime YAML + 反向 TXT 词表
        let yaml = "---\nname: demo\nversion: 1\n...\n桐家输入法\ttong jia shu ru fa\t8000\ncheng'xu'yuan\t程序员\n";
        let rime = parse_text_or_rime_dict(yaml);
        assert_eq!(rime.len(), 2);
        assert_eq!(rime[0].word, "桐家输入法");
        assert_eq!(rime[0].clean_pinyin, "tongjiashurufa");
        assert_eq!(rime[1].word, "程序员");
        assert_eq!(rime[1].clean_pinyin, "chengxuyuan");
    }
}
