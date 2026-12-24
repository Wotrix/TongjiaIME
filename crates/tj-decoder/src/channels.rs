//! 前缀词与精确/前缀单字辅助通道。
use crate::{has_ext_bg, WordEdge};
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;
use tj_core::{
    Candidate, CandidateSource, EdgeKind, EngineConfig, PathEvidence, PathStep, PositionRole,
    SyllableTable, WordFlags,
};
use tj_dict::TjDict;
use tj_lattice::{LatticeEdge, SpellingLattice};
use tj_lm::GramLm;
use tj_userdb::UserDb;

pub(super) fn append_prefix_candidates(
    edges_from_zero: &[WordEdge],
    lattice: &SpellingLattice,
    lm: &GramLm,
    cfg: &EngineConfig,
    top_score: f64,
    out: &mut Vec<Candidate>,
) {
    let input_len = lattice.len();
    if input_len <= 1 {
        return;
    }
    // 严格要求前缀词必须零编辑精确匹配完整前端音节（绝不让 zh/ch/sh 简拼假词「之后/才会/生活」污染前缀！），
    // 且终点之后必须是合法音节起点或末尾未完成声母前缀（使 mingtiant/mulandangh 可正常露出「明天/木兰」前缀词）
    let top_text = out.first().map(|c| c.text.as_str()).unwrap_or("");
    let syl_tbl = SyllableTable::global();
    // 若全覆盖中已存在零错 3+ 字单步整词（如 womend->我们的、tamend->他们的、naixind->耐心地、jintiant->今天他）
    // 或非连敲重复尾键的高共现高频 2 步零错 3+ 字短语（如 guanyuw->关于我，但排除 womenn 连敲去重），
    // 保持全覆盖整词/短语优先，前缀词仅按常规锚点紧随其后；否则允许「高频 2+ 字精确词 + 末尾单声母」按真实路径代价与全覆盖公平竞争。
    let clean_bytes = lattice.input.clean.as_bytes();
    let is_dup_tail = input_len >= 2 && clean_bytes[input_len - 1] == clean_bytes[input_len - 2];
    let has_clean_3plus_word = out.iter().any(|c| {
        c.is_full_coverage(input_len)
            && c.text.chars().count() >= 3
            && c.evidence.edits.total_typos() == 0
            && c.evidence.edits.fuzzy == 0
            && c.source != CandidateSource::English
            && (c.steps.len() == 1
                || (!is_dup_tail
                    && c.steps.len() == 2
                    && c.evidence.lm_score > -9.5
                    && c.steps.iter().all(|s| s.freq >= 10_000)))
    });
    let top_is_typo = out
        .first()
        .is_some_and(|c| c.is_full_coverage(input_len) && c.evidence.edits.total_typos() > 0);
    let min_non_top_prefix_freq = if top_is_typo { 2_000 } else { 15_000 };
    let mut prefixes: Vec<&WordEdge> = edges_from_zero
        .iter()
        .filter(|e| {
            let end = e.end as usize;
            if end >= input_len
                || e.edits.total_edits() != 0
                || e.word_chars < 2
            {
                return false;
            }
            let next_is_exact = lattice.edges_from[end]
                .iter()
                .any(|ne| ne.kind == EdgeKind::Exact);
            let rest_is_clean_tail = input_len - end <= 2
                && !syl_tbl
                    .completions_for_prefix(&lattice.input.clean[end..input_len])
                    .is_empty();
            if !next_is_exact && !rest_is_clean_tail {
                return false;
            }
            // 若该前缀把紧随其后的元音或韵尾(a/o/e/n/g)从完整音节里劈开（如 woyao -> 我呀+o、dangh -> 但+g），默认拒绝；
            // 例外：末尾恰好只剩 1 个声母 'g' 且前段 [0..n-1] 为高频 2+ 字精确词（如 women+g/tamen+g/renmen+g/shijian+g/
            // fangjian+g/xihuan+g/wenjian+g），放行其作为打字进行态前缀按真实路径代价参与竞争（正常高频 -ng 词如
            // changjiang/beijing/xiajiang/renxing 凭借零尾代价仍稳居 #1）。
            if !lattice.input.soft_boundaries[end] && end < input_len {
                let next_ch = lattice.input.clean.as_bytes()[end];
                if matches!(next_ch, b'a' | b'o' | b'e' | b'n' | b'g') {
                    let is_tail_g_high_freq = end + 1 == input_len
                        && next_ch == b'g'
                        && e.word_chars >= 2
                        && e.freq >= 20_000;
                    if !is_tail_g_high_freq {
                        if let Some(last_syl) = e.pinyin.rsplit('\'').next() {
                            let plen = last_syl.len();
                            if plen > 0 && plen < 6 {
                                let mut comb = [0u8; 8];
                                comb[..plen].copy_from_slice(last_syl.as_bytes());
                                comb[plen] = next_ch;
                                if let Ok(cs) = std::str::from_utf8(&comb[..plen + 1]) {
                                    if syl_tbl.is_normal_syllable(cs) {
                                        return false;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let is_top_prefix = top_text.starts_with(e.word.as_str());
            if input_len >= 8 && !is_top_prefix && e.freq < min_non_top_prefix_freq {
                return false;
            }
            true
        })
        .collect();
    prefixes.sort_by(|a, b| {
        b.end
            .cmp(&a.end)
            .then_with(|| b.freq.cmp(&a.freq))
            .then_with(|| a.word.cmp(&b.word))
    });

    // 短词（2 音节如 shiyan/nihao）所有全覆盖同音词优先于前缀词；
    // 3+ 音节词/长句（如 nihaoya/chifanle/zaijianla）前缀锚点只参考具备语料共现的精确词（score >= top - 18），
    // 绝不被零共现机械凑字废词（如 吃反了 lm=-45）拖垮，确保「你好/吃饭/再见」稳露首屏方便逐段定稿！
    let min_clean_full = out
        .iter()
        .filter(|c| {
            c.is_full_coverage(input_len)
                && c.evidence.edits.is_clean()
                && (input_len < 7 || c.intrinsic_score() >= top_score - 12.5)
        })
        .map(|c| c.intrinsic_score())
        .reduce(f64::min)
        .or_else(|| {
            // 无精确全拼覆盖时（如 guoyih -> 过一会），优先对齐零错全覆盖候选最低内禀分，
            // 绝不拿尚未被排序器降权的错拼词（如 过瘾）当锚点导致前缀词反超零错整词！
            out.iter()
                .filter(|c| {
                    c.is_full_coverage(input_len)
                        && c.evidence.edits.total_typos() == 0
                        && c.source != CandidateSource::English
                        && c.intrinsic_score() >= top_score - 12.5
                })
                .map(|c| c.intrinsic_score())
                .reduce(f64::min)
        })
        .unwrap_or(top_score);
    let anchor = if input_len >= 10 {
        top_score - 15.0
    } else {
        min_clean_full - 2.0
    };

    let tail_ch = lattice.input.clean.as_bytes()[input_len - 1];
    let tail_is_consonant = !matches!(tail_ch, b'a' | b'e' | b'i' | b'o' | b'u' | b'v');
    let max_prefix = if input_len >= 16 { 6 } else { 10 };
    let mut seen = FxHashSet::default();
    let mut added = 0usize;
    for e in prefixes {
        if added >= max_prefix {
            break;
        }
        if !seen.insert(e.word.as_str()) {
            continue;
        }
        let mut ev = PathEvidence::default();
        let is_high_conf_tail_prefix = !has_clean_3plus_word
            && e.kind != EdgeKind::English
            && tail_is_consonant
            && (e.end as usize) + 1 == input_len
            && e.word_chars >= 2
            && e.freq >= 20_000;
        if is_high_conf_tail_prefix {
            // 与单步全覆盖词完全同标尺计算真实路径分，并施加末尾单声母未完成代价(-1.95)：
            // 路径代价层级：精确全拼(0) < 高频单尾声母前缀(-1.95) < 邻键错拼纠错(-4.60 及加倍)。
            let mut raw_lm = lm.transition_score_with_freq("", &e.word, PositionRole::Single, e.freq);
            if e.flags.contains(WordFlags::USER) {
                raw_lm = raw_lm.max(-2.8 * (e.word_chars.max(1) as f64) - 0.3);
            }
            let log_p_lex = ((e.freq as f64 + 1.0).ln() - cfg.lex_log_norm).clamp(-14.0, 0.0);
            ev.lm_score = cfg.lm_weight * raw_lm;
            ev.lex_score = cfg.lex_weight * log_p_lex;
            ev.structure_score = -cfg.segment_penalty
                - cfg.syllable_penalty * (e.word_chars.max(1) as f64)
                + cfg.multi_char_word_bonus * (e.word_chars.saturating_sub(1) as f64);
            ev.edit_penalty = -2.35;
        } else {
            ev.lex_score = anchor - (input_len - e.end as usize) as f64 * 0.5
                + (e.freq as f64 + 1.0).ln() * 0.15;
        }
        ev.edits = e.edits;
        let mut steps = SmallVec::new();
        steps.push(PathStep {
            start: e.start,
            end: e.end,
            pinyin: e.pinyin.clone(),
            word: e.word.clone(),
            kind: e.kind,
            freq: e.freq,
        });
        out.push(Candidate {
            text: e.word.clone(),
            start: 0,
            end: e.end,
            steps,
            source: CandidateSource::PrefixPhrase,
            flags: e.flags,
            evidence: ev,
            comment: None,
        });
        added += 1;
    }
}

pub(super) fn append_single_char_channel(
    lattice: &SpellingLattice,
    dict: &TjDict,
    userdb: &UserDb,
    top_score: f64,
    out: &mut Vec<Candidate>,
) {
    let n = lattice.len();
    let mut exact_single_edge: Option<&LatticeEdge> = None;
    let mut first_exact_edge: Option<&LatticeEdge> = None;
    for e in &lattice.edges_from[0] {
        if e.kind == EdgeKind::Exact {
            if (e.end as usize) == n {
                exact_single_edge = Some(e);
                break;
            }
            if first_exact_edge.is_none() || e.end > first_exact_edge.unwrap().end {
                first_exact_edge = Some(e);
            }
        }
    }

    let Some(edge) = exact_single_edge.or(first_exact_edge) else {
        // 情况 A：整个输入就是 1~4 字母未完成单音节前缀（如 s/w/d/zh/ch/sh/do/be/we/don/cho/bia）：
        // 补足所有以此为前缀的合法音节高频常用单字（最多 120 个）
        if n <= 4 && !lattice.has_exact_full_cover {
            let syl_tbl = SyllableTable::global();
            if !syl_tbl.completions_for_prefix(&lattice.input.clean).is_empty() {
                append_prefix_syllable_chars(
                    &lattice.input.clean,
                    n,
                    dict,
                    top_score,
                    out,
                    120,
                    false,
                    false,
                );
                return;
            }
        }
        // 情况 B：多拼音且首段为声母简拼（如 hs / nh / wt / bjtq / zhs 等，位置 0 无完整音节）：
        // 参考微信输入法，在全覆盖简拼词组滑完之后，无缝追加首声母的 100 个常用单字（end = 首声母字节长度），
        // 选中任意首字即逐段定稿并自动继续解码剩余拼音！
        if n >= 2 {
            // 优先尊重 Top-1 第一步的切分边界（如 zhs -> zh(2) 或 z(1)，hs -> h(1)）
            let first_len = out
                .first()
                .and_then(|c| c.steps.first())
                .map(|s| s.end as usize)
                .filter(|&e| e >= 1 && e < n && e <= 2)
                .unwrap_or_else(|| {
                    if n > 2
                        && !lattice.input.crosses_soft_boundary(0, 2)
                        && matches!(&lattice.input.clean[..2], "zh" | "ch" | "sh")
                    {
                        2
                    } else {
                        1
                    }
                });
            let first_prefix = &lattice.input.clean[..first_len];
            let abbrev_char_limit = if n >= 16 {
                18
            } else if n >= 9 {
                30
            } else {
                100
            };
            append_prefix_syllable_chars(
                first_prefix,
                first_len,
                dict,
                top_score,
                out,
                abbrev_char_limit,
                true,
                false,
            );
        }
        return;
    };

    let is_full = (edge.end as usize) == n;
    // 短词（<=8 字母）与单音节保持丰富单字流 + 动态分页；中等/长句自动收敛首音节单字数量，保持候选窗清爽聚焦
    let limit = if is_full {
        400
    } else if n >= 16 {
        18
    } else if n >= 9 {
        36
    } else {
        100
    };
    // 完整音节按词典顺序收集两级常用字，词频从高到低。
    // 多音节的首字候选仍以一级字为主，短输入保留深页字。
    let learned_words: FxHashSet<String> = userdb
        .lookup_phrase(&edge.text)
        .into_iter()
        .map(|entry| entry.word.to_string())
        .collect();
    let mut chars = Vec::new();
    let mut learned_rare = Vec::new();
    let mut rare_tail = Vec::new();
    for (ci, ch) in dict.lookup_chars(edge.syllable, limit).into_iter().enumerate() {
        if has_ext_bg(ch.word) {
            continue;
        }
        let eligible = if is_full {
            ch.word.chars().all(tj_core::is_common_han)
        } else {
            ch.word.chars().all(tj_core::is_core_han)
        };
        if eligible && (ci == 0 || ch.freq >= 50) {
            chars.push(ch);
        } else if learned_words.contains(ch.word) {
            learned_rare.push(ch);
        } else if !is_full && !eligible && n <= 8 {
            rare_tail.push(ch);
        }
    }

    let mut existing: FxHashSet<String> = out.iter().map(|c| c.text.clone()).collect();
    let mut append = |out: &mut Vec<Candidate>, ch: tj_dict::CharHit<'_>, score, flags| {
        if !existing.insert(ch.word.to_string()) {
            return;
        }
        out.push(Candidate {
            text: ch.word.to_string(),
            start: 0,
            end: edge.end,
            steps: smallvec::smallvec![PathStep {
                start: 0,
                end: edge.end,
                pinyin: edge.text.clone(),
                word: ch.word.to_string(),
                kind: EdgeKind::Exact,
                freq: ch.freq,
            }],
            source: CandidateSource::SingleChar,
            flags,
            evidence: PathEvidence {
                lex_score: score,
                ..Default::default()
            },
            comment: None,
        });
    };

    // 已参与搜索的单字保留上文和个人学习分，按词频补齐未进入 Beam 的同音字。
    let lowest_single_score = |items: &[Candidate]| {
        items
            .iter()
            .filter(|c| c.is_full_coverage(n) && c.source == CandidateSource::SingleChar)
            .map(|c| c.score())
            .fold(top_score, f64::min)
    };
    let base = if is_full {
        lowest_single_score(out) - 1.5
    } else {
        top_score - 30.0
    };
    for (rank, ch) in chars.into_iter().chain(rare_tail).enumerate() {
        append(out, ch, base - rank as f64 * 0.05, ch.flags);
    }

    // 学过的生僻字（如 㨧）不享受 USER 加权，也不占用触发补全的名额。
    let need_completions = is_full && n <= 3 && out.len() < 36;
    if !learned_rare.is_empty() {
        let base = if is_full {
            lowest_single_score(out) - 18.0
        } else {
            top_score - 55.0
        };
        for (rank, ch) in learned_rare.into_iter().enumerate() {
            append(out, ch, base - rank as f64 * 0.05, WordFlags::COMMON);
        }
    }

    // 生僻字也属于精确读音，补全最后追加并按当前最低分向下排。
    if is_full && n == 1 {
        append_prefix_syllable_chars(&lattice.input.clean, n, dict, top_score, out, 120, false, false);
    } else if need_completions {
        append_prefix_syllable_chars(&lattice.input.clean, n, dict, top_score, out, 60, false, true);
    }
}

/// 收集所有以 `prefix` 为严格前缀的合法音节的高频常用单字（过滤扩展 B-G 不可渲染生僻字、按词频去重排序），
/// 紧随现有候选之后追加；当 `as_partial_first_char == true` 时用于多拼音首声母单字瀑布流（排在所有词组/前缀词之后）。
fn append_prefix_syllable_chars(
    prefix: &str,
    char_end: usize,
    dict: &TjDict,
    top_score: f64,
    out: &mut Vec<Candidate>,
    max_add: usize,
    as_partial_first_char: bool,
    common_only: bool,
) {
    let syl_tbl = SyllableTable::global();
    let comps = syl_tbl.completions_for_prefix(prefix);
    if comps.is_empty() {
        return;
    }
    let mut existing: FxHashSet<String> = out.iter().map(|c| c.text.clone()).collect();
    let min_existing_score = if as_partial_first_char {
        top_score - 28.0
    } else {
        out.iter()
            .filter(|c| c.is_full_coverage(char_end))
            .map(|c| c.score())
            .fold(top_score, f64::min)
    };

    let per_syl = if comps.len() <= 4 { 40 } else { 18 };
    let mut pool: FxHashMap<String, (String, u32, WordFlags, bool)> = FxHashMap::default();
    for &sid in comps {
        for ch in dict.lookup_chars(sid, per_syl) {
            if ch
                .word
                .chars()
                .any(|c| (0x20000..=0x3FFFF).contains(&(c as u32)))
            {
                continue;
            }
            let is_core = ch.word.chars().all(tj_core::is_core_han);
            // 完整音节的扩展补全只用 GB2312 常用字，避免 䒏/鬙/螚 这类生僻字污染 en/sen/nen 候选；
            // 未完成前缀（sh/cho/e 等）保留深页生僻尾巴，满足长列表滚动需求。
            if common_only && !ch.word.chars().all(tj_core::is_common_han) {
                continue;
            }
            // 多音节首声母瀑布流只收 GB2312 一级常用字，杜绝生僻字占首屏；
            // 单音节整串前缀补全（如 a/de/le/guo）仍把一级字排在最前，但保留其余可渲染字作深页滚动候选。
            if as_partial_first_char && !is_core {
                continue;
            }
            if existing.contains(ch.word) {
                continue;
            }
            match pool.get_mut(ch.word) {
                Some(entry) => {
                    if ch.freq > entry.1 {
                        entry.0 = sid.as_str().to_string();
                        entry.1 = ch.freq;
                        entry.2 = ch.flags;
                        entry.3 = is_core;
                    }
                }
                None => {
                    pool.insert(
                        ch.word.to_string(),
                        (sid.as_str().to_string(), ch.freq, ch.flags, is_core),
                    );
                }
            }
        }
    }
    let mut sorted: Vec<(String, String, u32, WordFlags, bool)> = pool
        .into_iter()
        .map(|(w, (py, f, fl, core))| (w, py, f, fl, core))
        .collect();
    sorted.sort_by(|a, b| {
        b.4.cmp(&a.4)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    sorted.truncate(max_add);

    for (rank, (word, py, freq, flags, _)) in sorted.into_iter().enumerate() {
        if !existing.insert(word.clone()) {
            continue;
        }
        let mut ev = PathEvidence::default();
        ev.lex_score = min_existing_score - 2.0 - (rank as f64) * 0.05;
        let mut steps = SmallVec::new();
        steps.push(PathStep {
            start: 0,
            end: char_end as u16,
            pinyin: py,
            word: word.clone(),
            kind: if char_end == 2 && matches!(prefix, "zh" | "ch" | "sh") {
                EdgeKind::ZhChShAbbrev
            } else {
                EdgeKind::Abbrev
            },
            freq,
        });
        out.push(Candidate {
            text: word,
            start: 0,
            end: char_end as u16,
            steps,
            source: CandidateSource::SingleChar,
            flags,
            evidence: ev,
            comment: None,
        });
    }
}
