//! 纯 Rust OpenCC 通用简繁转换（s2t：STPhrases 词组最长匹配 + STCharacters 单字映射）
//!
//! - 延迟按需加载（OnceLock）：简体模式下零内存占用、零启动开销；
//! - 零 C++ 依赖，直接读取 Apache-2.0 OpenCC 官方 `STPhrases.txt` 与 `STCharacters.txt`；
//! - 词组前向最长匹配（FMM）正确处理一简多繁（头发→頭髮、发展→發展、干活→幹活、干净→乾淨、皇后→皇后、以后→以後）。

use rustc_hash::{FxHashMap, FxHashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub struct S2tConverter {
    phrases: FxHashMap<String, String>,
    chars: FxHashMap<char, String>,
    max_phrase_chars: usize,
    rev_phrases: FxHashMap<String, String>,
    rev_chars: FxHashMap<char, char>,
    max_rev_phrase_chars: usize,
}

static GLOBAL_S2T: OnceLock<S2tConverter> = OnceLock::new();
static TRADITIONAL_ONLY: OnceLock<FxHashSet<char>> = OnceLock::new();

/// 简体中仍属规范/常用字的「简繁同形」字：STCharacters 会把它们列为某些简化字的繁体备选
/// （如 干→幹 乾 干、了→了 瞭、里→裏 里 哩），但简体文本本身合法，简体模式绝不能误杀。
const SHARED_SIMPLIFIED_CHARS: &str = "彷藉俱待吒座坏覆甯乾徵捱袷榘薰薹像哩瞭祇";

/// STCharacters 以少量异体/日字形为规范输出（爲/裏），真实语料里更常见的 為/裡/説 以及
/// 非规范异体 麽 不在其值表中，单独补入。
const EXTRA_TRADITIONAL_ONLY_CHARS: &str = "為裡説麽";

/// 仅解析 STCharacters（不加载 1MB 的 STPhrases），惰性构建约 4k 字的「繁体专用字」集合。
fn traditional_only_set() -> &'static FxHashSet<char> {
    TRADITIONAL_ONLY.get_or_init(|| {
        let mut set = FxHashSet::default();
        set.extend(EXTRA_TRADITIONAL_ONLY_CHARS.chars());
        if let Some(dir) = find_opencc_dir() {
            if let Ok(content) = fs::read_to_string(dir.join("STCharacters.txt")) {
                for raw_line in content.lines() {
                    let line = raw_line.trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    let Some((k, vals)) = line.split_once('\t') else {
                        continue;
                    };
                    let mut k_chars = k.chars();
                    let Some(key_ch) = k_chars.next() else {
                        continue;
                    };
                    if k_chars.next().is_some() {
                        continue;
                    }
                    for cand in vals.split_whitespace() {
                        let mut t_chars = cand.chars();
                        if let (Some(tch), None) = (t_chars.next(), t_chars.next()) {
                            if tch != key_ch && !SHARED_SIMPLIFIED_CHARS.contains(tch) {
                                set.insert(tch);
                            }
                        }
                    }
                }
            }
        }
        set
    })
}

/// 是否为「简体模式下不应出现的繁体专用字」。
/// 只查轻量字集合，不触发完整 s2t 转换器（STPhrases）加载。
#[inline]
pub fn is_traditional_only(ch: char) -> bool {
    traditional_only_set().contains(&ch)
}

impl S2tConverter {
    pub fn empty() -> Self {
        Self {
            phrases: FxHashMap::default(),
            chars: FxHashMap::default(),
            max_phrase_chars: 0,
            rev_phrases: FxHashMap::default(),
            rev_chars: FxHashMap::default(),
            max_rev_phrase_chars: 0,
        }
    }

    pub fn load_from_dir(dir: &Path) -> Self {
        let mut conv = Self::empty();
        let chars_path = dir.join("STCharacters.txt");
        if let Ok(content) = fs::read_to_string(&chars_path) {
            conv.parse_chars(&content);
        }
        let phrases_path = dir.join("STPhrases.txt");
        if let Ok(content) = fs::read_to_string(&phrases_path) {
            conv.parse_phrases(&content);
        }
        conv
    }

    fn parse_chars(&mut self, content: &str) {
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, vals)) = line.split_once('\t') else {
                continue;
            };
            let mut k_chars = k.chars();
            let Some(ch) = k_chars.next() else {
                continue;
            };
            if k_chars.next().is_some() {
                continue;
            }
            let Some(first_val) = vals.split_whitespace().next() else {
                continue;
            };
            if !first_val.is_empty() {
                self.chars.insert(ch, first_val.to_string());
            }
            for cand in vals.split_whitespace() {
                let mut t_chars = cand.chars();
                if let (Some(tch), None) = (t_chars.next(), t_chars.next()) {
                    if tch != ch {
                        self.rev_chars.entry(tch).or_insert(ch);
                    }
                }
            }
        }
    }

    fn parse_phrases(&mut self, content: &str) {
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, vals)) = line.split_once('\t') else {
                continue;
            };
            let char_len = k.chars().count();
            if char_len < 2 {
                continue;
            }
            let Some(first_val) = vals.split_whitespace().next() else {
                continue;
            };
            if !first_val.is_empty() {
                if char_len > self.max_phrase_chars {
                    self.max_phrase_chars = char_len;
                }
                self.phrases.insert(k.to_string(), first_val.to_string());
                let t_len = first_val.chars().count();
                if t_len >= 2 && first_val != k {
                    if t_len > self.max_rev_phrase_chars {
                        self.max_rev_phrase_chars = t_len;
                    }
                    self.rev_phrases
                        .entry(first_val.to_string())
                        .or_insert_with(|| k.to_string());
                }
            }
        }
    }

    pub fn is_loaded(&self) -> bool {
        !self.chars.is_empty() || !self.phrases.is_empty()
    }

    /// 将简体字符串按 OpenCC s2t 词组最长匹配转为通用繁体；纯 ASCII 零拷贝快速返回
    pub fn convert(&self, input: &str) -> String {
        if input.is_empty() || input.is_ascii() || !self.is_loaded() {
            return input.to_string();
        }
        // 记录每个字符的字节起始位置（末尾附总字节长），实现零分配切片查表
        let mut boundaries: Vec<usize> = input.char_indices().map(|(i, _)| i).collect();
        boundaries.push(input.len());
        let total_chars = boundaries.len() - 1;

        let mut out = String::with_capacity(input.len());
        let mut i = 0usize;
        while i < total_chars {
            let mut matched = false;
            if self.max_phrase_chars >= 2 {
                let max_len = self.max_phrase_chars.min(total_chars - i);
                for len in (2..=max_len).rev() {
                    let slice = &input[boundaries[i]..boundaries[i + len]];
                    if let Some(trad) = self.phrases.get(slice) {
                        out.push_str(trad);
                        i += len;
                        matched = true;
                        break;
                    }
                }
            }
            if !matched {
                let ch_slice = &input[boundaries[i]..boundaries[i + 1]];
                let ch = ch_slice.chars().next().unwrap();
                if let Some(trad) = self.chars.get(&ch) {
                    out.push_str(trad);
                } else {
                    out.push(ch);
                }
                i += 1;
            }
        }
        out
    }

    /// 轻量逆向转换：繁体 → 简体（供繁体模式下联想/Bigram 上文归一化查表）
    pub fn to_simplified(&self, input: &str) -> String {
        if input.is_empty() || input.is_ascii() || !self.is_loaded() {
            return input.to_string();
        }
        let mut boundaries: Vec<usize> = input.char_indices().map(|(i, _)| i).collect();
        boundaries.push(input.len());
        let total_chars = boundaries.len() - 1;

        let mut out = String::with_capacity(input.len());
        let mut i = 0usize;
        while i < total_chars {
            let mut matched = false;
            if self.max_rev_phrase_chars >= 2 {
                let max_len = self.max_rev_phrase_chars.min(total_chars - i);
                for len in (2..=max_len).rev() {
                    let slice = &input[boundaries[i]..boundaries[i + len]];
                    if let Some(simp) = self.rev_phrases.get(slice) {
                        out.push_str(simp);
                        i += len;
                        matched = true;
                        break;
                    }
                }
            }
            if !matched {
                let ch = input[boundaries[i]..boundaries[i + 1]]
                    .chars()
                    .next()
                    .unwrap();
                if let Some(&simp) = self.rev_chars.get(&ch) {
                    out.push(simp);
                } else {
                    out.push(ch);
                }
                i += 1;
            }
        }
        out
    }
}

fn find_opencc_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("data").join("opencc"));
            candidates.push(dir.join("opencc"));
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join("data").join("opencc"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("data").join("opencc"));
        candidates.push(cwd.join("dist").join("data").join("opencc"));
    }
    // Cargo test 仅在运行时提供工作区位置，发行程序不嵌入开发机路径。
    if let Some(repo_root) = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .and_then(|p| p.ancestors().nth(2).map(PathBuf::from))
    {
        candidates.push(repo_root.join("data").join("opencc"));
    }
    candidates
        .into_iter()
        .find(|p| p.join("STCharacters.txt").exists() && p.join("STPhrases.txt").exists())
}

pub fn global() -> &'static S2tConverter {
    GLOBAL_S2T.get_or_init(|| {
        if let Some(dir) = find_opencc_dir() {
            S2tConverter::load_from_dir(&dir)
        } else {
            S2tConverter::empty()
        }
    })
}

/// 快捷转换：简体 → 通用繁体（OpenCC s2t）
pub fn to_traditional(input: &str) -> String {
    global().convert(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencc_s2t_phrase_disambiguation() {
        let conv = global();
        assert!(conv.is_loaded(), "OpenCC data/opencc dictionaries must be found");
        // 经典一简多繁词组校验
        assert_eq!(conv.convert("头发"), "頭髮");
        assert_eq!(conv.convert("发展"), "發展");
        assert_eq!(conv.convert("干活"), "幹活");
        assert_eq!(conv.convert("干净"), "乾淨");
        assert_eq!(conv.convert("皇后"), "皇后");
        assert_eq!(conv.convert("以后"), "以後");
        assert_eq!(conv.convert("计算机"), "計算機");
        // 中英混输与 Emoji 原样保留
        assert_eq!(conv.convert("OpenAI很好用🍉"), "OpenAI很好用🍉");
        assert_eq!(conv.convert("Windows11"), "Windows11");
        // 逆向繁体转简体归一化
        assert_eq!(conv.to_simplified("頭髮"), "头发");
        assert_eq!(conv.to_simplified("計算機"), "计算机");
        assert_eq!(conv.to_simplified("以後"), "以后");
    }

    #[test]
    fn traditional_only_chars_filter_simplified_mode_without_false_positives() {
        for ch in ['麼', '麽', '說', '國', '學', '為', '裡', '這', '後', '臺', '灣'] {
            assert!(is_traditional_only(ch), "{ch} should be traditional-only");
        }
        for ch in ['么', '说', '国', '学', '干', '乾', '像', '瞭', '藉', '只', '后', '里', '台', '著'] {
            assert!(!is_traditional_only(ch), "{ch} is valid in simplified text");
        }
    }
}
