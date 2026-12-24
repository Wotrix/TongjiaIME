//! 在常用全拼中找一到两处编辑的整词。只读索引随程序映射，命中后由运行时词典确认。
use super::{make_word_edge, WordEdge};
use tj_core::{EdgeKind, EditVector, SyllableTable};
use tj_dict::TjDict;
use tj_userdb::UserDb;

const KEYS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/correction.keys"));
const OFFSETS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/correction.offsets"));

fn bucket(first: u8, len: usize) -> &'static [u8] {
    let offset = |idx: usize| {
        let start = idx * 4;
        u32::from_le_bytes(OFFSETS[start..start + 4].try_into().unwrap()) as usize
    };
    let i = (first - b'a') as usize * 17 + len;
    &KEYS[offset(i)..offset(i + 1)]
}

fn split(bytes: &[u8], len: usize, before: impl Fn(&[u8]) -> bool) -> usize {
    let (mut lo, mut hi) = (0, bytes.len() / len);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if before(&bytes[mid * len..(mid + 1) * len]) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo * len
}

fn prefix(first: u8, second: u8, len: usize) -> std::slice::ChunksExact<'static, u8> {
    let bytes = bucket(first, len);
    let start = split(bytes, len, |k| k[1] < second);
    let end = split(bytes, len, |k| k[1] <= second);
    bytes[start..end].chunks_exact(len)
}

#[derive(Clone, Copy, Default, Debug)]
struct Match {
    edits: EditVector,
    repeated: u8,
}

impl Match {
    fn kind(self) -> EdgeKind {
        if self.edits.typo_sub > 0 {
            EdgeKind::TypoSub
        } else if self.edits.typo_swap > 0 {
            EdgeKind::TypoSwap
        } else if self.edits.typo_ins > 0 {
            EdgeKind::TypoIns
        } else {
            EdgeKind::TypoDel
        }
    }
}

// 首次不同时才分支。剩余一次编辑时长度差可以直接确定操作，最多递归两层。
fn align(mut raw: &[u8], mut key: &[u8], budget: u8) -> Option<Match> {
    if raw.len().abs_diff(key.len()) > budget as usize {
        return None;
    }
    let mut last = None;
    while !raw.is_empty() && !key.is_empty() && raw[0] == key[0] {
        last = Some(raw[0]);
        raw = &raw[1..];
        key = &key[1..];
    }
    if raw.is_empty() && key.is_empty() {
        return Some(Match::default());
    }
    if budget == 0 {
        return None;
    }
    let step = |r: usize, k: usize, kind| {
        let mut found = align(&raw[r..], &key[k..], budget - 1)?;
        found.edits.add_kind(kind);
        if kind == EdgeKind::TypoIns && (last == Some(raw[0]) || raw.get(1) == raw.first()) {
            found.repeated += 1;
        }
        Some(found)
    };
    if raw.len() >= 2 && key.len() >= 2 && raw[0] == key[1] && raw[1] == key[0] {
        if let Some(found) = step(2, 2, EdgeKind::TypoSwap) {
            return Some(found);
        }
    }
    let is_dup_ins = !raw.is_empty() && (last == Some(raw[0]) || raw.get(1) == raw.first());
    if raw.len() > key.len() || (budget >= 2 && raw.len() == key.len() && is_dup_ins) {
        if let Some(found) = step(1, 0, EdgeKind::TypoIns) {
            return Some(found);
        }
    }
    if key.len() > raw.len() || (budget >= 2 && raw.len() == key.len() && is_dup_ins) {
        if let Some(found) = step(0, 1, EdgeKind::TypoDel) {
            return Some(found);
        }
    }
    if !raw.is_empty() && !key.is_empty() && tj_core::qwerty_neighbors(raw[0]).contains(&key[0]) {
        return step(1, 1, EdgeKind::TypoSub);
    }
    None
}

pub(super) fn recover(
    input: &str,
    dict: &TjDict,
    db: &UserDb,
    strong: bool,
    out: &mut Vec<WordEdge>,
) {
    let raw = input.as_bytes();
    let n = raw.len();
    let mut found = Vec::new();
    for len in n.saturating_sub(2).max(5)..=(n + 2).min(16) {
        let direct = bucket(raw[0], len).chunks_exact(len);
        // 换位与首键多按分别要求第二键匹配 raw[0] 和 raw[2]。
        let shifted = raw[1] != raw[0];
        let swaps = (shifted && len.abs_diff(n) <= 1)
            .then(|| prefix(raw[1], raw[0], len))
            .into_iter()
            .flatten();
        let extra = (shifted && n > len && raw[2] != raw[0])
            .then(|| prefix(raw[1], raw[2], len))
            .into_iter()
            .flatten();
        let adjacent = tj_core::qwerty_neighbors(raw[0]).iter().flat_map(|&first| {
            let single = prefix(first, raw[1], len);
            // 连续两处邻键错误已经用完预算，后缀必须完全相同。
            let double = (n == len)
                .then(|| tj_core::qwerty_neighbors(raw[1]))
                .into_iter()
                .flatten()
                .filter_map(move |&second| {
                    let bytes = bucket(first, len);
                    let target = (second, &raw[2..]);
                    let at = split(bytes, len, |k| (k[1], &k[2..]) < target);
                    bytes
                        .get(at..at + len)
                        .filter(|k| (k[1], &k[2..]) == target)
                });
            single.chain(double)
        });
        for key in direct.chain(swaps).chain(extra).chain(adjacent) {
            let Some(m) = align(raw, key, 2) else {
                continue;
            };
            let errors = m.edits.total_typos();
            // 任意两键都能删掉会吞掉简拼和英文。两处多打至少一处应为重复键；
            // 短目标词（<=6 字节）也禁止用“删非重键 + 另一错拼”强行吞掉简拼声母（如 shezye -> 这也）。
            if errors == 0
                || (m.edits.typo_ins == 2 && m.repeated == 0)
                || (errors == 2 && m.edits.typo_ins > 0 && m.repeated == 0 && len <= 6)
            {
                continue;
            }
            let Ok(key) = std::str::from_utf8(key) else {
                continue;
            };
            let Some((first, count)) = dict.phrase_span(key) else {
                continue;
            };
            let min_freq = if errors == 2 && !strong && (len < 8 || n < 7) {
                10_000
            } else if len >= 8 {
                1300
            } else {
                2000
            };
            let Some(parts) = SyllableTable::global().segment_min_syllables(key) else {
                continue;
            };
            for idx in first..first + count.min(3) {
                let Some(h) = dict.phrase_entry_at(idx) else {
                    continue;
                };
                if h.freq < min_freq
                    || h.syl_count as usize != parts.len()
                    || !(2..=5).contains(&parts.len())
                    || h.word.chars().count() != parts.len()
                    || db.is_blocked(input, h.word)
                    || out.iter().any(|e| e.end as usize == n && e.word == h.word)
                {
                    continue;
                }
                found.push(make_word_edge(
                    0,
                    n as u16,
                    h.word.to_owned(),
                    parts.join("'"),
                    h.freq,
                    m.kind(),
                    m.edits,
                    -0.5 * m.repeated as f64,
                    h.flags,
                ));
            }
        }
    }
    // 先比较所有长度，再分配名额，避免短拼音挤占长拼音的纠错机会。
    // 已有零错整词补全或常用一次纠错整词时，不再用两处改键（如 haiyingg -> 还挺）与它争位。
    if out.iter().chain(&found).any(|e| {
        e.end as usize == n
            && !db.is_blocked(input, &e.word)
            && ((e.edits.total_edits() == 1 && e.edits.total_typos() == 1 && e.freq >= 8000)
                || (e.edits.total_typos() == 0 && e.freq >= 1000))
    }) {
        found.retain(|e| e.edits.total_typos() == 1);
    }
    found.sort_by_key(|e| (e.edits.total_typos(), std::cmp::Reverse(e.freq)));
    out.extend(found.into_iter().take(8));
}

/// 精确切分也可能只得到几个互不相干的字。只对调用方已判定为低置信的
/// 全拼重查一次整词索引，沿用拼音边的编辑代价，保留原始按键坐标。
pub fn single_edit_word(
    raw: &str,
    dict: &TjDict,
    db: &UserDb,
    lm: &tj_lm::GramLm,
    cfg: &tj_core::EngineConfig,
) -> Option<tj_core::Candidate> {
    verified_edit(raw, dict, db, lm, cfg, false)
}

/// 在首键和尾键之间补一个字母。只读比原串长一键的桶。
pub fn missing_key_word(
    raw: &str,
    dict: &TjDict,
    db: &UserDb,
    lm: &tj_lm::GramLm,
    cfg: &tj_core::EngineConfig,
) -> Option<tj_core::Candidate> {
    verified_edit(raw, dict, db, lm, cfg, true)
}

fn verified_edit(
    raw: &str,
    dict: &TjDict,
    db: &UserDb,
    lm: &tj_lm::GramLm,
    cfg: &tj_core::EngineConfig,
    missing_only: bool,
) -> Option<tj_core::Candidate> {
    use tj_core::{Candidate, CandidateSource, PathEvidence, PathStep, PositionRole};
    let n = raw.len();
    let lengths = if missing_only { 5..=15 } else { 6..=16 };
    if !lengths.contains(&n)
        || !cfg.typo_enabled()
        || cfg.lm_weight <= 0.0
        || !raw.bytes().all(|b| b.is_ascii_lowercase())
        || (!missing_only && dict.phrase_span(raw).is_some())
        || dict.lookup_english_exact(raw).is_some()
    {
        return None;
    }
    let mut best: Option<Candidate> = None;
    // 复核的是词中错误，首键已知。保留正常输入末尾尚未打完的音节。
    let shortest = if missing_only { n + 1 } else { n - 1 };
    for len in shortest..=(n + 1).min(16) {
        for key in bucket(raw.as_bytes()[0], len).chunks_exact(len) {
            if missing_only && key.last() != raw.as_bytes().last() {
                continue;
            }
            if key.starts_with(raw.as_bytes()) || raw.as_bytes().starts_with(key) {
                continue;
            }
            let Some(m) = align(raw.as_bytes(), key, 1) else {
                continue;
            };
            if m.edits.typo_ins > 0 && m.repeated == 0 {
                continue;
            }
            let Ok(key) = std::str::from_utf8(key) else {
                continue;
            };
            let Some((start, count)) = dict.phrase_span(key) else {
                continue;
            };
            let Some(parts) = SyllableTable::global().segment_min_syllables(key) else {
                continue;
            };
            if !(2..=5).contains(&parts.len()) {
                continue;
            }
            for i in start..start + count.min(3) {
                let Some(h) = dict.phrase_entry_at(i) else {
                    continue;
                };
                if h.freq < 4_000
                    || h.syl_count as usize != parts.len()
                    || !h.word.chars().all(tj_core::is_common_han)
                    || !dict.word_matches_syllables(h.word, &parts)
                    || db.is_blocked(raw, h.word)
                    || db.is_blocked(key, h.word)
                {
                    continue;
                }
                let score = lm.transition_score_with_freq("", h.word, PositionRole::Single, h.freq);
                if score < -12.0 || !score.is_finite() {
                    continue;
                }
                let syllables = parts.len() as f64;
                let evidence = PathEvidence {
                    lm_score: cfg.lm_weight * score,
                    lex_score: cfg.lex_weight * super::scoring::lexical_prior(h.freq, cfg),
                    structure_score: -cfg.segment_penalty - cfg.syllable_penalty * syllables
                        + cfg.multi_char_word_bonus * (syllables - 1.0),
                    edit_penalty: -super::compute_edit_penalty(&m.edits, cfg)
                        + 0.5 * m.repeated as f64,
                    edits: m.edits,
                    ..Default::default()
                };
                if best
                    .as_ref()
                    .is_some_and(|b| b.score() >= evidence.decoder_score())
                {
                    continue;
                }
                best = Some(Candidate {
                    text: h.word.to_owned(),
                    start: 0,
                    end: n as u16,
                    flags: h.flags,
                    steps: smallvec::smallvec![PathStep {
                        word: h.word.to_owned(),
                        start: 0,
                        end: n as u16,
                        freq: h.freq,
                        pinyin: parts.join("'"),
                        kind: m.kind(),
                    }],
                    source: CandidateSource::Sentence,
                    evidence,
                    comment: None,
                });
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_independent_typos_and_requires_nearby_keys() {
        let check = |s: &str| align(s.as_bytes(), b"shurufa", 2);
        assert_eq!(check("xshurufa").unwrap().edits.typo_ins, 1);
        assert_eq!(check("djurufa").unwrap().edits.typo_sub, 2);
        assert_eq!(check("shurufa").unwrap().edits.total_typos(), 0);
        assert_eq!(check("shieufa").unwrap().edits.typo_sub, 2);
        assert_eq!(check("shhuruufa").unwrap().repeated, 2);
        assert_eq!(check("shuufa").unwrap().edits.typo_del, 1);
        let pair = check("shuurda").unwrap().edits;
        assert_eq!((pair.typo_swap, pair.typo_sub), (1, 1));
        assert!(check("shzpufa").is_none());
        assert!(check("shuuurufaa").is_none());
    }
}
