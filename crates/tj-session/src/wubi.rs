//! 通用形码与音形引擎（五笔 86 / 五笔 98 / 新世纪五笔 06 / 仓颉三·五·六代 / 小鹤音形）
//!
//! 特性：
//! - 零外部依赖直接解析标准 Rime `.dict.yaml` 码表（自动识别 `columns: [text, code]` 与 `[code, text]` 顺序，支持多文件按优先级合并）
//! - 支持 1–4 码（五笔 / 小鹤音形）与 1–5 码（仓颉）精确检索、个人调频（复用 `UserDb`）与 `GramLm` 上下文重码智能排序
//! - 二分前缀补全提示（如五笔 `gg` → `~tt`，仓颉 `a` → 字根提示）
//! - `z` 键万能学习通配查码（同时服务于五笔 86/98/06 与仓颉三/五/六代）
//! - 词 → 最短编码反查索引（用于形码拼音混输实时提示编码）
//! - 按需单方案懒加载，未启用形码/音形时零内存占用

use smallvec::SmallVec;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use tj_core::{
    Candidate, CandidateSource, EdgeKind, PathEvidence, PathStep, ShuangpinScheme, WordFlags,
};
use tj_lm::GramLm;
use tj_userdb::UserDb;

#[derive(Debug, Clone)]
struct WubiEntry {
    word: String,
    weight: u32,
    order: u32,
}

#[derive(Debug)]
pub struct WubiTable {
    exact: HashMap<String, Vec<WubiEntry>>,
    sorted_codes: Vec<String>,
    reverse_word_code: HashMap<String, (String, u32)>,
    entry_count: usize,
    max_code_len: usize,
}

#[derive(Debug, Clone, Default)]
pub struct WubiQueryResult {
    pub candidates: Vec<Candidate>,
    /// 严格精确匹配当前编码的候选个数（用于判断满码唯一自动上屏）
    pub exact_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct WubiBundle {
    pub wubi86: Option<Arc<WubiTable>>,
    pub wubi98: Option<Arc<WubiTable>>,
    pub wubi06: Option<Arc<WubiTable>>,
    pub xiaohe_yinxing: Option<Arc<WubiTable>>,
    pub cangjie3: Option<Arc<WubiTable>>,
    pub cangjie5: Option<Arc<WubiTable>>,
    pub cangjie6: Option<Arc<WubiTable>>,
}

impl WubiBundle {
    /// 兼容旧接口：加载五笔 86 与 98 码表
    pub fn load_from_dir(dir: &Path) -> Self {
        Self {
            wubi86: load_single_table(dir, &["wubi86.dict.yaml"], 4),
            wubi98: load_single_table(dir, &["wubi98.dict.yaml"], 4),
            ..Self::default()
        }
    }

    /// 按当前激活方案按需懒加载对应码表（切回全拼/纯双拼立即释放，保持零闲置内存）
    pub fn load_scheme_from_dir(dir: &Path, scheme: ShuangpinScheme) -> Self {
        let mut b = Self::default();
        match scheme {
            ShuangpinScheme::Wubi86 => {
                b.wubi86 = load_single_table(dir, &["wubi86.dict.yaml"], 4);
            }
            ShuangpinScheme::Wubi98 => {
                b.wubi98 = load_single_table(dir, &["wubi98.dict.yaml"], 4);
            }
            ShuangpinScheme::Wubi06 => {
                b.wubi06 = load_single_table(dir, &["wubi06.dict.yaml"], 4);
            }
            ShuangpinScheme::XiaoheYinXing => {
                b.xiaohe_yinxing = load_single_table(
                    dir,
                    &[
                        "flypy.primary.dict.yaml",
                        "flypy.secondary.dict.yaml",
                        "flypy.full.char.dict.yaml",
                    ],
                    4,
                );
            }
            ShuangpinScheme::Cangjie3 => {
                b.cangjie3 = load_single_table(dir, &["cangjie3.dict.yaml"], 5);
            }
            ShuangpinScheme::Cangjie5 => {
                b.cangjie5 = load_single_table(
                    dir,
                    &["cangjie5.base.dict.yaml", "cangjie5.ext.dict.yaml"],
                    5,
                );
            }
            ShuangpinScheme::Cangjie6 => {
                b.cangjie6 = load_single_table(dir, &["cangjie6.dict.yaml"], 5);
            }
            _ => {}
        }
        b
    }

    pub fn table_for(&self, scheme: ShuangpinScheme) -> Option<&Arc<WubiTable>> {
        match scheme {
            ShuangpinScheme::Wubi86 => self.wubi86.as_ref(),
            ShuangpinScheme::Wubi98 => self.wubi98.as_ref(),
            ShuangpinScheme::Wubi06 => self.wubi06.as_ref(),
            ShuangpinScheme::XiaoheYinXing => self.xiaohe_yinxing.as_ref(),
            ShuangpinScheme::Cangjie3 => self.cangjie3.as_ref(),
            ShuangpinScheme::Cangjie5 => self.cangjie5.as_ref(),
            ShuangpinScheme::Cangjie6 => self.cangjie6.as_ref(),
            _ => None,
        }
    }

    pub fn has_any(&self) -> bool {
        self.wubi86.is_some()
            || self.wubi98.is_some()
            || self.wubi06.is_some()
            || self.xiaohe_yinxing.is_some()
            || self.cangjie3.is_some()
            || self.cangjie5.is_some()
            || self.cangjie6.is_some()
    }
}

fn load_single_table(dir: &Path, filenames: &[&str], max_code_len: usize) -> Option<Arc<WubiTable>> {
    let mut owned: Vec<String> = Vec::with_capacity(filenames.len());
    for name in filenames {
        let p = dir.join(name);
        if let Ok(txt) = std::fs::read_to_string(&p) {
            owned.push(txt);
        }
    }
    if owned.is_empty() {
        return None;
    }
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    WubiTable::parse_rime_yaml_files(&refs, max_code_len).map(Arc::new)
}

/// 将仓颉 ASCII 编码转换为经典仓颉字根提示（如 `ab` → `日月`）
pub fn cangjie_radicals_hint(code: &str) -> String {
    let mut out = String::with_capacity(code.len() * 3);
    for b in code.bytes() {
        let ch = match b.to_ascii_lowercase() {
            b'a' => '日',
            b'b' => '月',
            b'c' => '金',
            b'd' => '木',
            b'e' => '水',
            b'f' => '火',
            b'g' => '土',
            b'h' => '竹',
            b'i' => '戈',
            b'j' => '十',
            b'k' => '大',
            b'l' => '中',
            b'm' => '一',
            b'n' => '弓',
            b'o' => '人',
            b'p' => '心',
            b'q' => '手',
            b'r' => '口',
            b's' => '尸',
            b't' => '廿',
            b'u' => '山',
            b'v' => '女',
            b'w' => '田',
            b'x' => '難',
            b'y' => '卜',
            b'z' => '重',
            _ => continue,
        };
        out.push(ch);
    }
    out
}

/// 解析 YAML 头部的 `columns:` 字段，确定 `text` / `code` / `weight` 列索引
fn detect_yaml_columns(header_lines: &[&str]) -> (usize, usize, Option<usize>) {
    let mut cols: Vec<&str> = Vec::new();
    let mut in_cols = false;
    for raw in header_lines {
        let trimmed = raw.trim();
        if trimmed == "columns:" {
            in_cols = true;
            continue;
        }
        if in_cols {
            if let Some(rest) = trimmed.strip_prefix('-') {
                cols.push(rest.trim());
            } else if !trimmed.is_empty() && !trimmed.starts_with('#') {
                break;
            }
        }
    }
    if cols.is_empty() {
        return (0, 1, Some(2));
    }
    let text_idx = cols.iter().position(|&c| c == "text").unwrap_or(0);
    let code_idx = cols
        .iter()
        .position(|&c| c == "code")
        .unwrap_or(if text_idx == 0 { 1 } else { 0 });
    let weight_idx = cols.iter().position(|&c| c == "weight");
    (text_idx, code_idx, weight_idx)
}

impl WubiTable {
    /// 解析单份标准 Rime `.dict.yaml` 码表（最大 4 码，兼容旧调用）
    pub fn parse_rime_yaml(content: &str) -> Option<Self> {
        Self::parse_rime_yaml_files(&[content], 4)
    }

    /// 合并解析多份 Rime `.dict.yaml` 码表（按文件先后顺序作为默认优先级，自动适配列序与最大码长）
    pub fn parse_rime_yaml_files(contents: &[&str], max_code_len: usize) -> Option<Self> {
        let max_code_len = max_code_len.clamp(1, 6);
        let mut exact: HashMap<String, Vec<WubiEntry>> = HashMap::with_capacity(65_536);
        let mut reverse_word_code: HashMap<String, (String, u32)> = HashMap::with_capacity(65_536);
        let mut order: u32 = 0;
        let mut entry_count: usize = 0;

        for &content in contents {
            let mut header_lines: Vec<&str> = Vec::new();
            let mut in_body = false;
            let mut text_col = 0usize;
            let mut code_col = 1usize;
            let mut weight_col: Option<usize> = Some(2);

            for raw_line in content.lines() {
                let line = raw_line.trim_end_matches('\r');
                if !in_body {
                    if line.trim() == "..." {
                        let (tc, cc, wc) = detect_yaml_columns(&header_lines);
                        text_col = tc;
                        code_col = cc;
                        weight_col = wc;
                        in_body = true;
                    } else {
                        header_lines.push(line);
                    }
                    continue;
                }
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let cols: SmallVec<[&str; 4]> = trimmed.split('\t').collect();
                let Some(&word) = cols.get(text_col) else {
                    continue;
                };
                let Some(&raw_code) = cols.get(code_col) else {
                    continue;
                };
                let word = word.trim();
                if word.is_empty() || raw_code.is_empty() {
                    continue;
                }
                let code = raw_code.trim().to_ascii_lowercase();
                if code.is_empty()
                    || code.len() > max_code_len
                    || !code.bytes().all(|b| b.is_ascii_lowercase())
                {
                    continue;
                }
                let weight: u32 = weight_col
                    .and_then(|wi| cols.get(wi))
                    .and_then(|w| w.trim().parse::<u32>().ok())
                    .unwrap_or(0);

                order = order.saturating_add(1);
                entry_count += 1;

                exact.entry(code.clone()).or_default().push(WubiEntry {
                    word: word.to_string(),
                    weight,
                    order,
                });

                // 维护词 -> 最短编码反查（同长度时保留权重更高者，供拼音混输编码提示）
                match reverse_word_code.get(word) {
                    Some((prev_code, prev_w)) => {
                        let better = code.len() < prev_code.len()
                            || (code.len() == prev_code.len() && weight > *prev_w);
                        if better {
                            reverse_word_code.insert(word.to_string(), (code, weight));
                        }
                    }
                    None => {
                        reverse_word_code.insert(word.to_string(), (code, weight));
                    }
                }
            }
        }

        if entry_count == 0 {
            return None;
        }

        for list in exact.values_mut() {
            list.sort_by(|a, b| b.weight.cmp(&a.weight).then_with(|| a.order.cmp(&b.order)));
            let mut seen: HashSet<&str> = HashSet::with_capacity(list.len());
            let mut deduped: Vec<WubiEntry> = Vec::with_capacity(list.len());
            for item in list.iter() {
                if seen.insert(item.word.as_str()) {
                    deduped.push(item.clone());
                }
            }
            *list = deduped;
        }

        let mut sorted_codes: Vec<String> = exact.keys().cloned().collect();
        sorted_codes.sort();

        Some(Self {
            exact,
            sorted_codes,
            reverse_word_code,
            entry_count,
            max_code_len,
        })
    }

    pub fn entry_count(&self) -> usize {
        self.entry_count
    }

    pub fn max_code_len(&self) -> usize {
        self.max_code_len
    }

    /// 反查汉字/词组的最短编码（如五笔 `五笔` -> `ggtt`、仓颉 `日` -> `a`）
    pub fn reverse_code(&self, word: &str) -> Option<&str> {
        self.reverse_word_code.get(word).map(|(c, _)| c.as_str())
    }

    /// 兼容旧查询接口（无上下文语言模型）
    pub fn query(
        &self,
        raw_code: &str,
        udb: &UserDb,
        traditional: bool,
        limit: usize,
    ) -> WubiQueryResult {
        self.query_with_context(raw_code, udb, None, "", traditional, limit, false)
    }

    /// 完整查询：支持 1–N 码精确匹配、UserDb 动态调频、GramLm 上下文重码排序、前缀提示与 `z` 万能查码
    #[allow(clippy::too_many_arguments)]
    pub fn query_with_context(
        &self,
        raw_code: &str,
        udb: &UserDb,
        lm: Option<&GramLm>,
        context_before: &str,
        traditional: bool,
        limit: usize,
        cangjie_radicals: bool,
    ) -> WubiQueryResult {
        if raw_code.is_empty()
            || raw_code.len() > self.max_code_len
            || !raw_code.bytes().all(|b| b.is_ascii_lowercase())
        {
            return WubiQueryResult::default();
        }

        if raw_code.contains('z') {
            return self.query_wildcard(raw_code, traditional, limit, cangjie_radicals);
        }

        let mut out: Vec<Candidate> = Vec::with_capacity(limit.min(32));
        let mut seen: HashSet<String> = HashSet::with_capacity(limit.min(32));
        let mut exact_count = 0usize;

        if let Some(entries) = self.exact.get(raw_code) {
            let use_lm = lm.is_some() && !context_before.is_empty() && entries.len() > 1;
            let mut ranked: Vec<(f64, f64, usize, &WubiEntry)> = entries
                .iter()
                .enumerate()
                .map(|(idx, e)| {
                    let user_boost = udb.unigram_boost(raw_code, &e.word);
                    // 仅对前 24 个高频重码做轻量上下文搭配加分，绝不盖过个人显式学习词与单码简码首位
                    let ctx_bonus = if use_lm && idx < 24 && raw_code.len() >= 2 {
                        let coll = lm.unwrap().query_collocation(context_before, &e.word);
                        if coll > 0.0 {
                            (coll * 0.45).min(3.5)
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    };
                    (user_boost, ctx_bonus, idx, e)
                })
                .collect();
            ranked.sort_by(|a, b| {
                b.0.partial_cmp(&a.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        let sa = a.1 - (a.2 as f64) * 0.32;
                        let sb = b.1 - (b.2 as f64) * 0.32;
                        sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| a.2.cmp(&b.2))
            });

            exact_count = ranked.len();
            for (rank_i, (_, _, _, entry)) in ranked.into_iter().enumerate() {
                if out.len() >= limit {
                    break;
                }
                let display = maybe_s2t(&entry.word, traditional);
                if seen.insert(display.clone()) {
                    out.push(make_wubi_candidate(
                        display,
                        &entry.word,
                        raw_code,
                        entry.weight,
                        1000.0 - rank_i as f64,
                        None,
                    ));
                }
            }
        }

        // 未满最大码长且候选数较少时，二分前缀联想补充更长编码词条（并在右侧展示补全尾码 `~xx`）
        if out.len() < limit && raw_code.len() < self.max_code_len {
            let start_idx = self.sorted_codes.partition_point(|c| c.as_str() < raw_code);
            let mut prefix_hits: Vec<(usize, u32, &str, &WubiEntry)> = Vec::new();
            let scan_cap = 260usize;
            for code in self.sorted_codes[start_idx..].iter().take(scan_cap) {
                if !code.starts_with(raw_code) {
                    break;
                }
                if code.len() == raw_code.len() {
                    continue;
                }
                if let Some(entries) = self.exact.get(code) {
                    for e in entries.iter().take(2) {
                        prefix_hits.push((code.len(), e.weight, code.as_str(), e));
                    }
                }
            }
            prefix_hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));

            for (i, (_, _, full_code, entry)) in prefix_hits.into_iter().enumerate() {
                if out.len() >= limit {
                    break;
                }
                let display = maybe_s2t(&entry.word, traditional);
                if seen.insert(display.clone()) {
                    let suffix = &full_code[raw_code.len()..];
                    let hint = if cangjie_radicals {
                        format!("~{}", cangjie_radicals_hint(suffix))
                    } else {
                        format!("~{suffix}")
                    };
                    out.push(make_wubi_candidate(
                        display,
                        &entry.word,
                        raw_code,
                        entry.weight,
                        200.0 - i as f64 * 0.5,
                        Some(hint),
                    ));
                }
            }
        }

        WubiQueryResult {
            candidates: out,
            exact_count,
        }
    }

    /// `z` 键万能学习通配查码（如五笔 `ggzt`、仓颉 `az`）
    fn query_wildcard(
        &self,
        pattern: &str,
        traditional: bool,
        limit: usize,
        cangjie_radicals: bool,
    ) -> WubiQueryResult {
        let pat_bytes = pattern.as_bytes();
        if pat_bytes.iter().all(|&b| b == b'z') {
            return WubiQueryResult::default();
        }

        let fixed_prefix_len = pat_bytes.iter().take_while(|&&b| b != b'z').count();
        let fixed_prefix = &pattern[..fixed_prefix_len];
        let start_idx = if fixed_prefix.is_empty() {
            0
        } else {
            self.sorted_codes
                .partition_point(|c| c.as_str() < fixed_prefix)
        };

        let mut matches: Vec<(u32, &str, &WubiEntry)> = Vec::new();
        for code in &self.sorted_codes[start_idx..] {
            if !fixed_prefix.is_empty() && !code.starts_with(fixed_prefix) {
                break;
            }
            if code.len() != pat_bytes.len() {
                continue;
            }
            let cb = code.as_bytes();
            let ok = pat_bytes
                .iter()
                .zip(cb.iter())
                .all(|(&p, &c)| p == b'z' || p == c);
            if ok {
                if let Some(entries) = self.exact.get(code) {
                    for e in entries.iter().take(2) {
                        matches.push((e.weight, code.as_str(), e));
                    }
                }
                if matches.len() >= 180 {
                    break;
                }
            }
        }

        matches.sort_by(|a, b| b.0.cmp(&a.0));

        let mut out: Vec<Candidate> = Vec::with_capacity(limit.min(32));
        let mut seen: HashSet<String> = HashSet::with_capacity(limit.min(32));
        for (i, (_, full_code, entry)) in matches.into_iter().enumerate() {
            if out.len() >= limit {
                break;
            }
            let display = maybe_s2t(&entry.word, traditional);
            if seen.insert(display.clone()) {
                let comment = if cangjie_radicals {
                    format!("{} · {}", cangjie_radicals_hint(full_code), full_code)
                } else {
                    full_code.to_string()
                };
                out.push(make_wubi_candidate(
                    display,
                    &entry.word,
                    pattern,
                    entry.weight,
                    500.0 - i as f64,
                    Some(comment),
                ));
            }
        }

        WubiQueryResult {
            candidates: out,
            exact_count: 0, // 通配学习模式绝不触发自动上屏
        }
    }
}

#[inline]
fn maybe_s2t(word: &str, traditional: bool) -> String {
    if traditional {
        tj_filter::s2t::to_traditional(word)
    } else {
        word.to_string()
    }
}

fn make_wubi_candidate(
    display_text: String,
    learn_word: &str,
    code: &str,
    freq: u32,
    score: f64,
    comment: Option<String>,
) -> Candidate {
    let end_u16 = code.len().min(u16::MAX as usize) as u16;
    let mut ev = PathEvidence::default();
    ev.lex_score = score;
    let mut steps: SmallVec<[PathStep; 6]> = SmallVec::new();
    steps.push(PathStep {
        start: 0,
        end: end_u16,
        pinyin: code.to_string(),
        word: learn_word.to_string(),
        kind: EdgeKind::Exact,
        freq,
    });
    Candidate {
        text: display_text,
        start: 0,
        end: end_u16,
        steps,
        source: CandidateSource::Sentence,
        flags: WordFlags::COMMON,
        evidence: ev,
        comment,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_parse_minimal_yaml_and_wildcard() {
        let sample = "\
---
name: wubi86
version: '0.1'
...
工\ta\t900
五笔\tggtt\t800
五\tgg\t500
王\tgggg\t600
";
        let tbl = WubiTable::parse_rime_yaml(sample).expect("parse sample");
        let udb = UserDb::default();

        let r_a = tbl.query("a", &udb, false, 8);
        assert_eq!(r_a.exact_count, 1);
        assert_eq!(r_a.candidates[0].text, "工");

        let r_gg = tbl.query("gg", &udb, false, 8);
        assert_eq!(r_gg.exact_count, 1);
        assert_eq!(r_gg.candidates[0].text, "五");
        assert!(r_gg
            .candidates
            .iter()
            .any(|c| c.text == "五笔" && c.comment.as_deref() == Some("~tt")));

        let r_ggtt = tbl.query("ggtt", &udb, false, 8);
        assert_eq!(r_ggtt.exact_count, 1);
        assert_eq!(r_ggtt.candidates[0].text, "五笔");

        let r_wild = tbl.query("ggzt", &udb, false, 8);
        assert_eq!(r_wild.exact_count, 0);
        assert_eq!(r_wild.candidates[0].text, "五笔");
        assert_eq!(r_wild.candidates[0].comment.as_deref(), Some("ggtt"));

        assert_eq!(tbl.reverse_code("五笔"), Some("ggtt"));
    }

    #[test]
    fn test_parse_code_first_cangjie_and_radicals() {
        let sample = "\
---
name: cangjie.3-base
columns:
  - code
  - text
  - notes
...
a\t日
ab\t明
aaaaa\t測試五碼
";
        let tbl = WubiTable::parse_rime_yaml_files(&[sample], 5).expect("parse cangjie3");
        let udb = UserDb::default();
        assert_eq!(tbl.query("a", &udb, false, 5).candidates[0].text, "日");
        assert_eq!(tbl.query("ab", &udb, false, 5).candidates[0].text, "明");
        assert_eq!(
            tbl.query("aaaaa", &udb, false, 5).candidates[0].text,
            "測試五碼"
        );
        assert_eq!(cangjie_radicals_hint("ab"), "日月");
    }

    #[test]
    fn test_real_all_tables_load() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
            .join("wubi");
        if !dir.join("wubi86.dict.yaml").exists() {
            return;
        }
        let udb = UserDb::default();

        // 五笔 86 / 98 / 新世纪 06
        for scheme in [
            ShuangpinScheme::Wubi86,
            ShuangpinScheme::Wubi98,
            ShuangpinScheme::Wubi06,
        ] {
            let b = WubiBundle::load_scheme_from_dir(&dir, scheme);
            let tbl = b.table_for(scheme).expect("wubi table should load");
            assert!(tbl.entry_count() > 40_000, "{scheme:?} entries={}", tbl.entry_count());
            assert_eq!(tbl.query("a", &udb, false, 5).candidates[0].text, "工");
        }

        // 小鹤音形
        if dir.join("flypy.primary.dict.yaml").exists() {
            let b = WubiBundle::load_scheme_from_dir(&dir, ShuangpinScheme::XiaoheYinXing);
            let tbl = b
                .table_for(ShuangpinScheme::XiaoheYinXing)
                .expect("flypy table should load");
            assert!(tbl.entry_count() > 50_000, "flypy entries={}", tbl.entry_count());
            assert_eq!(tbl.query("w", &udb, false, 5).candidates[0].text, "我");
            assert!(tbl
                .query("pmrg", &udb, false, 5)
                .candidates
                .iter()
                .any(|c| c.text == "便"));
        }

        // 仓颉三 / 五 / 六代
        for scheme in [
            ShuangpinScheme::Cangjie3,
            ShuangpinScheme::Cangjie5,
            ShuangpinScheme::Cangjie6,
        ] {
            let b = WubiBundle::load_scheme_from_dir(&dir, scheme);
            let tbl = b.table_for(scheme).expect("cangjie table should load");
            assert!(tbl.entry_count() > 15_000, "{scheme:?} entries={}", tbl.entry_count());
            assert_eq!(tbl.query("a", &udb, false, 5).candidates[0].text, "日");
        }
    }
}
