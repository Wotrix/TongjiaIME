//! 对已经排好序的完整候选检查输入证据。分段定稿、置顶和个人词另行保留。
use crate::ComposeContext;
use tj_core::{Candidate, CandidateSource, EdgeKind, EngineConfig, ShuangpinScheme};
use tj_userdb::UserDb;

// 连续扫过一排按键，或重复的少数字母。只有在缺少可信的中文路径时使用。
fn keyboard_run(raw: &str) -> bool {
    if raw.len() < 6 || !raw.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    let keys = raw.as_bytes();
    let adjacent = keys
        .windows(2)
        .filter(|pair| {
            let neighbors = tj_core::qwerty_neighbors(pair[0]);
            pair[0] == pair[1] || neighbors.contains(&pair[1])
        })
        .count();
    if adjacent + 2 >= keys.len() {
        return true;
    }
    // 相邻两列自上而下滑过键盘时，换列处有一次长跳。
    let rows: [&[u8]; 3] = [b"qwertyuiop", b"asdfghjkl", b"zxcvbnm"];
    keys.len() == 6
        && rows.iter().enumerate().all(|(i, row)| {
            row.windows(2).any(|w| {
                (w[0] == keys[i] && w[1] == keys[i + 3]) || (w[1] == keys[i] && w[0] == keys[i + 3])
            })
        })
}

fn inferred_tail(c: &Candidate, boundary: u16) -> bool {
    c.steps
        .iter()
        .any(|s| s.end > boundary && !s.kind.is_exact_like())
}

// 区分整词、拆词与猜测，风险分只用于比较完整中文路径。
fn splice_risk(head: &Candidate, c: &Candidate, gap: f64) -> u8 {
    if c.source != CandidateSource::Sentence
        || c.steps.len() < 2
        || c.evidence.edits.english_segments > 0
    {
        return 0;
    }
    let e = c.evidence.edits;
    let exact = head.evidence.edits.is_clean() && head.evidence.edits.english_segments == 0;
    let length = c.text.chars().count();
    let mut risk = u8::from(gap >= 4.0) + u8::from(gap >= 6.0);
    if exact
        && head.steps.len() == 1
        && length >= 3
        && head.text.chars().count() == length
        && head.steps[0].kind == EdgeKind::Exact
        && e.is_clean()
        && head
            .text
            .chars()
            .zip(c.text.chars())
            .filter(|(a, b)| a != b)
            .count()
            == 1
    {
        // 整词只换了一个字，且被拆成了低频片段。
        risk += 2 + u8::from(
            c.steps.iter().any(|s| s.freq < 5000)
                || gap >= 7.0
                    && head.steps[0].freq >= 10_000
                    && c.steps.last().is_some_and(|s| s.word.chars().count() == 1),
        );
    }
    if e.total_typos() > 0 {
        risk += u8::from(exact) + u8::from(e.total_typos() > head.evidence.edits.total_typos());
        if exact
            && c.steps.last().is_some_and(|s| s.word.chars().count() == 1)
            && head
                .steps
                .last()
                .is_some_and(|s| s.word.chars().count() >= 2)
            && head.text.chars().take(2).eq(c.text.chars().take(2))
        {
            risk += 2;
        }
        if length > head.text.chars().count()
            && c.text.starts_with(&head.text)
            && (e.abbrev > 0
                || e.zh_ch_sh_abbrev > 0
                || e.incomplete_tail > 0
                || e.typo_del > 0 && head.evidence.edits.typo_ins > e.typo_ins)
        {
            risk += 4;
        }
        if e.total_typos() > 1 && gap > 9.0 {
            risk += 3;
        }
    }
    let a = head.evidence;
    let b = c.evidence;
    if a.neural_raw < 0.0 && b.neural_raw < a.neural_raw - 1.2 {
        risk += 1;
    }
    risk
}

// 当所有完整解都由低置信的碎片组成时，恢复真实的分段选择，不硬凑整句。
fn unreliable(c: &Candidate) -> bool {
    if c.source != CandidateSource::Sentence
        || c.steps.len() < 3
        || c.evidence.edits.english_segments != 0
    {
        return false;
    }
    let e = c.evidence;
    let len = c.text.chars().count();
    let singles = c
        .steps
        .iter()
        .filter(|s| s.word.chars().count() == 1)
        .count();
    let fractured = singles >= 2 && singles * 2 >= c.steps.len();
    let weak_lm = e.lm_score < -5.6 * len as f64;
    let weak_neural = e.neural_raw < -5.8 || e.neural_raw == 0.0 && e.edits.total_typos() > 0;
    fractured && weak_lm && weak_neural && len >= 4
}

// 稳定地原地过滤，首选只借用一次，不在每个按键时复制整条路径。
pub(super) fn retain_alternatives(out: &mut Vec<Candidate>, mut keep: impl FnMut(&Candidate, &Candidate) -> bool) {
    let mut write = 1;
    for i in 1..out.len() {
        if keep(&out[0], &out[i]) {
            if i != write {
                out.swap(i, write);
            }
            write += 1;
        }
    }
    out.truncate(write);
}

pub(super) fn prune(
    out: &mut Vec<Candidate>,
    ctx: &ComposeContext<'_>,
    cfg: &EngineConfig,
    db: &UserDb,
) {
    let key = ctx.clean_input;
    let n = key.len();
    if cfg.shuangpin != ShuangpinScheme::Full || n < 3 || out.is_empty() {
        return;
    }
    let keep = |c: &Candidate| {
        // 多个熟悉的小词组成的新句子没有整句选择记录，仍须通过质量检查。
        c.flags.contains(tj_core::WordFlags::PINNED)
            || c.flags.contains(tj_core::WordFlags::USER)
            || matches!(
                c.source,
                CandidateSource::UserDict | CandidateSource::Special
            )
            || c.steps.len() == 1 && c.evidence.personal_delta > 0.0
            || db.pin_slot(key, &c.text).is_some()
            || db.unigram_boost(key, &c.text) > 0.0
    };
    let top = &out[0];
    if n >= 6
        && !ctx.has_exact_full_cover
        && key == ctx.raw_user_input
        && top.source == CandidateSource::Sentence
        && top.steps.len() >= 3
        && top.evidence.edits.abbrev >= 3
        && !keep(top)
        && keyboard_run(key)
        && !out.iter().take(8).any(|c| {
            c.is_full_coverage(n)
                && (c.steps.len() == 1 && c.source != CandidateSource::English
                    || c.evidence.neural_raw < -0.1 && c.evidence.neural_raw > -4.6)
        })
        && !db.is_blocked(key, key)
    {
        out.retain(|c| c.source != CandidateSource::Sentence || c.steps.len() < 2 || keep(c));
        crate::neural::prefer_literal(out, key);
    }

    let top = &out[0];
    if !top.is_full_coverage(n) {
        return;
    }
    if unreliable(top)
        && !keep(top)
        && out.iter().any(|c| {
            !c.is_full_coverage(n)
                && c.source == CandidateSource::PrefixPhrase
                && c.steps.iter().all(|s| s.kind == EdgeKind::Exact)
        })
    {
        out.retain(|c| !c.is_full_coverage(n) || !unreliable(c) || keep(c));
    }
    let top = &out[0];
    if !top.is_full_coverage(n) {
        return;
    }
    let raw_literal = top.text.eq_ignore_ascii_case(key)
        && top.source == CandidateSource::English
        && n >= 4
        && key.eq_ignore_ascii_case(ctx.raw_user_input)
        && !out.iter().any(|c| {
            c.source == CandidateSource::Sentence
                && c.is_full_coverage(n)
                && c.evidence.edits.is_clean()
        });
    let sentence = top.source == CandidateSource::Sentence && !top.steps.is_empty();
    let exact_word = sentence
        && top.steps.len() == 1
        && top.steps[0].kind == EdgeKind::Exact
        && top.text.chars().count() >= 3;
    let term = sentence
        && top.evidence.edits.total_typos() == 0
        && top
            .steps
            .iter()
            .any(|s| s.kind == EdgeKind::English && s.word.len() >= 2);
    let terminal = top
        .steps
        .last()
        .filter(|s| term && s.kind == EdgeKind::English)
        .map(|s| s.start);
    let exact_mixed = term && top.evidence.edits.is_clean() && top.steps.len() >= 3;
    let corrected = sentence
        && top.evidence.edits.total_typos() == 1
        && top.evidence.edits.incomplete_tail == 0
        && top.steps.len() >= 2;
    let corrected_stem = corrected
        && top.steps[0].kind == EdgeKind::TypoSub
        && top.steps[0].freq >= 1000
        && top.steps[0].word.chars().count() == 4;
    let initials = top.steps.len() == 1
        && top.evidence.edits.abbrev >= 3
        && top.steps[0].freq >= 5000
        && top.evidence.neural_raw < -0.1;
    let assess = sentence && n >= 6 && top.text.chars().count() >= 3;
    // 只在可信整词之后治理无大小写提示的短英文碎片。完整英文候选照常保留。
    let whole = sentence
        && top.steps.len() == 1
        && top.steps[0].freq >= 5_000
        && top.text.chars().count() >= 2
        && top.text.chars().all(tj_core::is_common_han)
        && (top.steps[0].kind == EdgeKind::Exact || top.evidence.edits.total_typos() == 1)
        && ctx.raw_user_input == key
        && key.bytes().all(|b| b.is_ascii_lowercase());
    if !(raw_literal || exact_word || term || corrected || initials || assess || whole) {
        return;
    }

    let stem_end = top.steps.first().map_or(0, |s| s.end);
    // 输入以 io 结尾而整词从 iao 漏键恢复时，避免把孤立的 o 当作额外的语气词。
    // 只处理词典已验证的多字纠错；显式分音、其他中文读法和个人选择照常保留。
    let restored = (corrected
        && key == ctx.raw_user_input
        && key.ends_with("io")
        && top.steps.len() == 2
        && top.steps[1].kind == EdgeKind::TypoDel
        && top.steps[1].word.chars().count() >= 2
        && top.steps[1].pinyin.ends_with("iao"))
    .then(|| (top.steps[0].freq, top.steps[1].word.clone()));
    let best = top.score();
    let initial_len = out.len();
    retain_alternatives(out, |head, c| {
        if raw_literal
            && (c.source == CandidateSource::SingleChar && c.end == 1
                || c.source == CandidateSource::Sentence
                    && c.is_full_coverage(n)
                    && c.evidence.edits.total_typos() > 0
                    && best - c.score() >= 7.0)
        {
            return keep(c);
        }
        if c.source != CandidateSource::Sentence || !c.is_full_coverage(n) || c.steps.len() < 2 {
            return true;
        }
        let edits = c.evidence.edits;
        let gap = best - c.score()
            + (c.evidence.personal_delta - head.evidence.personal_delta).clamp(0.0, 5.0);
        // 可信整词后，淘汰还要改键才能拼成的低分碎片。未打分时要求静态模型也不支持。
        if whole
            && edits.english_segments == 0
            && edits.total_typos() > 0
            && gap > 12.0
            && (c.evidence.neural_raw < -6.0
                || c.evidence.neural_raw == 0.0 && c.evidence.lm_score < -17.0)
        {
            return keep(c);
        }
        // 单键连敲重键已恢复出高置信单步整词（如 zaaiyouxizhong -> 在游戏中）时，
        // 清理远远落后的多步零错乱码死拼（如 杂癌游戏中 gap=34, lm=-39），保留分段前缀与单字。
        if whole
            && head.evidence.edits.typo_ins == 1
            && key.as_bytes().windows(2).any(|w| w[0] == w[1])
            && edits.english_segments == 0
            && edits.total_typos() == 0
            && c.steps.len() >= 3
            && gap >= 20.0
            && c.evidence.lm_score <= -25.0
            && (c.evidence.neural_raw == 0.0 || c.evidence.neural_raw < -6.0)
        {
            return keep(c);
        }
        if whole
            && edits.english_segments > 0
            && gap >= 6.0
            && c.steps
                .iter()
                .any(|s| s.kind == EdgeKind::English && s.word.len() <= 4)
            && (c.steps.len() >= 3
                || c.steps.iter().any(|s| {
                    s.kind != EdgeKind::English && (s.freq < 5_000 || s.word.chars().count() == 1)
                }))
            && (c.evidence.neural_raw == 0.0 || c.evidence.neural_raw < -5.5)
        {
            return keep(c);
        }
        if assess && gap >= 4.0 && splice_risk(head, c, gap) >= 5 {
            return keep(c);
        }
        if let Some((freq, suffix)) = &restored {
            let orphan = gap >= 4.0
                && c.steps.len() >= 3
                && c.steps
                    .last()
                    .is_some_and(|s| s.pinyin == "o" && s.start as usize + 1 == n);
            let homophone = gap >= 2.0
                && c.steps.len() == 2
                && c.evidence.lm_score <= -20.0
                && c.steps[0].word.chars().count() == 1
                && c.steps[0].freq < *freq / 5
                && c.steps[1].kind == EdgeKind::TypoDel
                && c.steps[1].word == *suffix;
            if orphan || homophone {
                return keep(c);
            }
        }
        // 完整的尾部术语不应被同位置的简拼、纠错或补全反复拆解。
        let split_term = terminal.is_some_and(|start| inferred_tail(c, start))
            || exact_mixed
                && head.steps.iter().any(|t| {
                    t.kind == EdgeKind::English
                        && t.word.len() >= 3
                        && t.start != 0
                        && c.steps
                            .iter()
                            .any(|s| s.end > t.start && s.start < t.end && !s.kind.is_exact_like())
                });
        // 相同的英文后缀不能为简拼拆出的低频词组背书。保留同级词、精确词和用户选择。
        let weak_term_stem = head.steps.len() == 2
            && terminal.is_some()
            && head.steps[0].kind.is_abbrev()
            && head.steps[0].word.chars().count() >= 3
            && head.steps[0].freq >= 5000
            && gap >= 3.0
            && c.steps.last() == head.steps.last()
            && c.steps.iter().any(|s| s.kind.is_abbrev())
            && (c.steps.len() > 2 && c.steps.iter().any(|s| s.word.chars().count() == 1)
                || c.steps.len() == 2 && c.steps[0].freq < head.steps[0].freq / 8);
        let guessed_suffix = exact_mixed && edits.incomplete_tail > 0 && gap > 1.0;
        // 精确整词之后的多步弱拼接，按语言模型和词段结构共同判断。
        let weak_compound = exact_word
            && gap >= 6.0
            && (c.evidence.lm_score <= -17.0
                || c.steps.len() >= 3 && c.steps.iter().any(|s| s.word.chars().count() == 1)
                || c.steps[0].freq < 1000 && c.evidence.lm_score <= -12.0);
        // 已用纠错恢复完整句子，再用漏键+补全多猜一个字的候选很少有用。
        let double_guess =
            corrected && gap >= 6.0 && edits.total_typos() > 0 && edits.incomplete_tail > 0;
        let weak_initials =
            initials && edits.abbrev >= 3 && c.evidence.neural_raw < -5.0 && gap > 5.0;
        let fragmented = corrected_stem
            && c.steps[0].end < stem_end
            && gap >= 4.0
            && c.evidence.lm_score <= -18.0
            && c.steps.len() >= 3;
        let weak_mixed = exact_mixed
            && gap >= 7.0
            && c.steps[0].freq < 3000
            && c.evidence.lm_score < -20.0
            && c.steps.len() >= 4;
        !(fragmented
            || weak_mixed
            || weak_term_stem
            || split_term
            || guessed_suffix
            || weak_compound
            || double_guess
            || weak_initials)
            || keep(c)
    });
    if term && out.len() < initial_len && !cfg.traditional_mode {
        offer_prefixes(out, key, db, false);
    }
}

// 整句候选收窄时，只提供首选中确有分词边界的中文前缀。不能跨过英文或纠错边界。
pub(super) fn offer_prefixes(out: &mut Vec<Candidate>, key: &str, db: &UserDb, allow_shorter: bool) {
    if out
        .iter()
        .skip(1)
        .take(4)
        .any(|c| c.source != CandidateSource::SingleChar
            && !(allow_shorter && c.source == CandidateSource::PrefixPhrase
                && c.end < out[0].steps[0].end && out[0].steps[0].word.starts_with(&c.text)))
    {
        return;
    }
    let mut at = 1;
    for len in (1..=2.min(out[0].steps.len().saturating_sub(1))).rev() {
        let steps = &out[0].steps[..len];
        if steps
            .iter()
            .any(|s| s.freq < 1000 || !(s.kind == EdgeKind::Exact || s.kind.is_abbrev()))
        {
            continue;
        }
        let end = steps[len - 1].end;
        let Some(py) = key.get(..end as usize) else {
            continue;
        };
        let text: String = steps.iter().map(|s| s.word.as_str()).collect();
        if !(2..=5).contains(&text.chars().count())
            || !text.chars().all(tj_core::is_common_han)
            || out.iter().any(|c| c.text == text)
            || db.is_blocked(py, &text)
            || db.is_blocked(key, &text)
        {
            continue;
        }
        let full_py: String = steps
            .iter()
            .flat_map(|s| s.pinyin.chars())
            .filter(|c| *c != '\'')
            .collect();
        if db.is_blocked(&full_py, &text) {
            continue;
        }
        let mut evidence = tj_core::PathEvidence::default();
        for s in steps {
            evidence.edits.add_kind(s.kind);
        }
        evidence.lex_score = out[0].score() - 8.0 - at as f64;
        let candidate = Candidate {
            text,
            start: 0,
            end,
            steps: steps.iter().cloned().collect(),
            source: CandidateSource::PrefixPhrase,
            flags: tj_core::WordFlags::COMMON,
            evidence,
            comment: None,
        };
        out.insert(at, candidate);
        at += 1;
    }
}

// 一个词头反复猜末字时，给不同的整词或可分段确认的词头留一个位置。
// 只在前五中较弱的备选和紧邻的三项之间交换，不改首选、不删除候选。
pub(super) fn diversify(
    out: &mut [Candidate],
    ctx: &ComposeContext<'_>,
    cfg: &EngineConfig,
    db: &UserDb,
) {
    let key = ctx.clean_input;
    if out.len() < 6
        || !(5..=15).contains(&key.len())
        || cfg.traditional_mode
        || cfg.shuangpin != ShuangpinScheme::Full
        || ctx.shuangpin_expanded
        || ctx.has_exact_full_cover
        || !ctx.context_before.is_empty()
        || key != ctx.raw_user_input
        || !key.bytes().all(|b| b.is_ascii_lowercase())
    {
        return;
    }
    let weak = (1..5).rev().find(|&i| {
        let c = &out[i];
        let [a, b] = c.steps.as_slice() else {
            return false;
        };
        c.evidence.neural_raw < -5.8
            && a.kind == EdgeKind::Exact
            && a.word.chars().count() >= 2
            && b.word.chars().count() == 1
            && (b.kind.is_abbrev() || b.kind == EdgeKind::IncompleteTail)
            && !tj_lm::EOS_PARTICLES.contains(&b.word.as_str())
            && b.word != "么"
            && out[..5]
                .iter()
                .filter(|w| w.text.starts_with(&a.word))
                .count()
                >= 3
    });
    let Some(i) = weak else { return };
    let weak_candidate = &out[i];
    let stem = &weak_candidate.steps[0];
    let Some((j, _)) = out.iter().enumerate().take(8).skip(5).find(|(_, c)| {
        if !c.text.chars().all(tj_core::is_common_han) || c.score() < weak_candidate.score() - 5.0 {
            return false;
        }
        match c.steps.as_slice() {
            [s] if s.kind == EdgeKind::Exact && c.source == CandidateSource::PrefixPhrase => {
                s.end == stem.end && s.freq >= 5_000 && s.word != stem.word
            }
            [s] if c.source == CandidateSource::Sentence && s.kind == EdgeKind::TypoSub => {
                s.freq >= 5_000
                    && c.evidence.decoder_score() >= weak_candidate.evidence.decoder_score() - 1.0
                    && c.evidence.neural_raw < 0.0
                    && c.evidence.neural_raw > weak_candidate.evidence.neural_raw
            }
            [a, b] if a.kind == EdgeKind::Exact && b.kind == EdgeKind::IncompleteTail => {
                (a.word != stem.word && a.end == stem.end && b.word == "的")
                    || (c.text.starts_with(&stem.word)
                        && c.text.chars().count() > weak_candidate.text.chars().count()
                        && c.evidence.neural_raw < 0.0
                        && c.evidence.neural_raw >= weak_candidate.evidence.neural_raw + 1.0)
            }
            _ => false,
        }
    }) else {
        return;
    };
    if !db.pins_for(key).is_empty()
        || out[..=j].iter().any(|c| {
            crate::nnlm_fusion::is_protected_candidate(c)
                || crate::context::is_action(c)
                || c.source == CandidateSource::English
                || db.unigram_boost(key, &c.text) > 0.0
        })
    {
        return;
    }
    out.swap(i, j);
}
