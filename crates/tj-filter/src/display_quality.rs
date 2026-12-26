//! 只判断有额外猜测的中文拼接项能否展示。整词、首选和用户的明确选择不参与分类。
use crate::{
    nnlm_fusion::{
        base_score, is_direct_personal_choice, is_page_protected, is_protected_candidate,
        mark_direct_user_support,
    },
    quality_features::{features, DIM},
    ComposeContext,
};
use tj_core::{Candidate, CandidateSource, EngineConfig, ShuangpinScheme};
use tj_userdb::UserDb;

type Tree = ([(usize, f64); 7], [f64; 8]);
include!("quality_weights.rs");

// 模型输出是二分类原始分，和离线阈值直接比较。无需 DLL、分配或指数运算。
fn score(x: &[f32; DIM]) -> f64 {
    let mut total = 0.0;
    for (nodes, leaves) in TREES {
        let mut i = 0;
        for _ in 0..3 {
            let (feature, cut) = nodes[i];
            i = i * 2 + 1 + usize::from(f64::from(x[feature]) > cut);
        }
        total += leaves[i - 7];
    }
    total
}

fn eligible(c: &Candidate, n: usize) -> bool {
    let e = &c.evidence;
    let edits = e.edits;
    if !c.is_full_coverage(n)
        || c.source != CandidateSource::Sentence
        || c.steps.len() < 2
        || edits.is_clean()
        || edits.english_segments != 0
        || edits.fuzzy != 0
        || is_protected_candidate(c)
        || e.neighbor_alternative
        || e.soft_neighbor_rival
        || e.supported_single_echo
        || e.grouped_homophone
        || e.context_delta > 0.0
        || !c.text.chars().all(tj_core::is_common_han)
    {
        return false;
    }
    true
}

fn risky(head: &Candidate, c: &Candidate) -> bool {
    let e = &c.evidence;
    let edits = e.edits;
    // 一次缩写或末字补全本身很常见。模型还需有独立的拼写或语言证据。
    // 缺失神经分数取 0，不能因此认定候选差。
    let gap = base_score(head) - base_score(c);
    let guesses = edits
        .abbrev
        .saturating_add(edits.zh_ch_sh_abbrev)
        .saturating_add(edits.incomplete_tail);
    let particle = c
        .steps
        .last()
        .is_some_and(|s| tj_lm::EOS_PARTICLES.contains(&s.word.as_str()) || s.word == "么");
    let typo_guess = edits.total_typos() > 0 && guesses > 0 && !particle;
    let poor_lm = e.lm_score + e.context_delta < -5.8 * c.text.chars().count() as f64;
    // 词库可能把同一个词头切成不同的片段。只补一字时也按实际文字核对。
    let one_guess = edits.total_typos() == 0 && guesses == 1;
    let single_tail = one_guess
        && (matches!(c.steps.as_slice(), [a, b] if a.kind == tj_core::EdgeKind::Exact
            && a.word.chars().nth(1).is_some() && b.word.chars().count() == 1)
            || c.text.char_indices().next_back().is_some_and(|(end, _)| {
                end >= 6 && head.text.len() == c.text.len() && head.text.starts_with(&c.text[..end])
            }));
    if single_tail && particle {
        return false;
    }
    // 简拼整词的同一词尾可能在另一条路径中被拆开（如「输入 + 法」）。
    // 只保留高频词头、相同三字以上词尾且语言分不低于首选的候选。
    if head.source == CandidateSource::JianpinDict
        && edits.total_typos() == 0
        && e.lm_score >= head.evidence.lm_score
        && e.neural_raw >= -5.0
    {
        if let [stem, body, last] = c.steps.as_slice() {
            if stem.kind.is_abbrev() && stem.freq >= 100_000 && stem.word.chars().count() >= 2
                && body.kind.is_abbrev() && body.freq >= 10_000 && body.word.chars().count() >= 2
                && last.kind == tj_core::EdgeKind::IncompleteTail && last.word.chars().count() == 1
                && head.text.len() == c.text.len()
                && c.text.strip_prefix(&stem.word).is_some_and(|tail| head.text.ends_with(tail))
            {
                return false;
            }
        }
    }
    let fragmented = guesses >= 2 && c.steps.len() >= 3;
    gap >= 1.0
        && (typo_guess
            || poor_lm
            || (gap >= 4.0 && (fragmented || (!single_tail && e.neural_raw < -6.0))))
}

// 把短语重新切成「单字 + 未输完的多字词」时，防止一批同音碎片依次补进前五。
// 只在单字后方还需要猜拼写、且语言证据明显偏弱时生效。
fn weak_split(head: &Candidate, c: &Candidate, refill: bool) -> bool {
    let [a, b] = c.steps.as_slice() else {
        return false;
    };
    if a.kind != tj_core::EdgeKind::Exact
        || a.word.chars().count() != 1
        || b.word.chars().count() < 2
        || !(b.kind.is_abbrev() || b.kind == tj_core::EdgeKind::IncompleteTail)
        || c.evidence.edits.total_typos() != 0
    {
        return false;
    }
    let gap = base_score(head) - base_score(c);
    let lm = c.evidence.lm_score + c.evidence.context_delta;
    let head_is_multi = head
        .steps
        .first()
        .is_some_and(|s| s.word.chars().count() >= 2);
    let harsh_split_abbrev = head_is_multi
        && b.kind.is_abbrev()
        && lm <= -12.0
        && lm <= head.evidence.lm_score + head.evidence.context_delta - 4.0;
    harsh_split_abbrev
        || (gap >= 8.0 && lm < -6.5 * c.text.chars().count() as f64)
        || (refill && gap >= 4.0 && c.evidence.neural_raw < -5.5)
}

// 已有相同词头的完整读法时，避免再吞一个键、猜一个字。
// 同词头的普通单字补全只在总分与语言分同时极低时清退，语气词保留。
fn weak_completion(head: &Candidate, c: &Candidate) -> bool {
    let [a, b] = c.steps.as_slice() else {
        return false;
    };
    if b.kind != tj_core::EdgeKind::IncompleteTail
        || b.word.chars().count() != 1
        || tj_lm::EOS_PARTICLES.contains(&b.word.as_str())
        || b.word == "么"
        || a.word.chars().count() < 2
        || !head.text.starts_with(&a.word)
    {
        return false;
    }
    if a.kind == tj_core::EdgeKind::TypoIns {
        return matches!(head.steps.as_slice(), [stem, tail]
            if stem.kind == tj_core::EdgeKind::Exact && stem.word == a.word
            && stem.end + 1 == a.end && tail.kind.is_abbrev() && tail.word.chars().count() >= 2);
    }
    a.kind == tj_core::EdgeKind::Exact
        && base_score(head) - base_score(c) >= 10.0
        && c.evidence.lm_score + c.evidence.context_delta < -7.0 * c.text.chars().count() as f64
        && (c.evidence.neural_raw == 0.0 || c.evidence.neural_raw < -6.0)
}

pub(super) fn prune(
    out: &mut Vec<Candidate>,
    ctx: &ComposeContext<'_>,
    cfg: &EngineConfig,
    db: &UserDb,
) {
    let key = ctx.clean_input;
    let n = key.len();
    if cfg.disable_display_quality
        || cfg.shuangpin != ShuangpinScheme::Full
        || cfg.traditional_mode
        || ctx.shuangpin_expanded
        || !(5..=22).contains(&n)
        || out.len() < 2
        || ctx.raw_user_input != key
        || !key.bytes().all(|b| b.is_ascii_lowercase())
        || out[0].evidence.edits.total_typos() > 1
        || !out[0].is_full_coverage(n)
        || !matches!(
            out[0].source,
            CandidateSource::Sentence | CandidateSource::JianpinDict
        )
        || is_page_protected(&out[0])
        || !out[0].text.chars().all(tj_core::is_common_han)
        || !db.pins_for(key).is_empty()
        || !out
            .iter()
            .take(tj_ranker::HEAD_SIZE)
            .skip(1)
            .any(|c| c.steps.len() > 1 && !c.evidence.edits.is_clean())
    {
        return;
    }
    let mark_n = out.len().min(tj_ranker::HEAD_SIZE + 4);
    mark_direct_user_support(&mut out[..mark_n], key, db);
    // 只评会递补到首屏的项。首选不变，未被筛掉的候选保持原顺序。
    let mut kept = 1;
    let mut seen = 0;
    let before = out.len();
    let has_learning = db.has_any_learning_signals();
    crate::quality::retain_alternatives(out, |head, c| {
        if kept >= tj_ranker::HEAD_SIZE {
            return true;
        }
        seen += 1;
        let can_check = if has_learning {
            // 有真实个人词库时，多步拼接仅靠单步熟词沾上的 personal_delta 不构成免检，
            // 只有真正学过的整句/连续词对才免检。
            let e = &c.evidence;
            let edits = e.edits;
            c.is_full_coverage(n)
                && c.source == CandidateSource::Sentence
                && c.steps.len() >= 2
                && !edits.is_clean()
                && edits.english_segments == 0
                && edits.fuzzy == 0
                && !is_direct_personal_choice(c)
                && !e.neighbor_alternative
                && !e.soft_neighbor_rival
                && !e.supported_single_echo
                && !e.grouped_homophone
                && e.context_delta <= 0.0
                && c.text.chars().all(tj_core::is_common_han)
        } else {
            eligible(c, n)
        };
        if can_check {
            // 不用更靠后的弱拼接填满刚腾出的前五位置。仍允许有语境或词典支持的备选。
            let refill = seen >= 5 && kept < 5;
            let weak_refill = refill
                && base_score(head) - base_score(c) > 6.0
                && (c.evidence.neural_raw == 0.0 || c.evidence.neural_raw < -4.6);
            if (weak_refill
                || weak_split(head, c, refill)
                || weak_completion(head, c)
                || (risky(head, c) && score(&features(c, head, n)) > CUTOFF))
                && db.unigram_boost(key, &c.text) <= 0.0
            {
                return false;
            }
        }
        kept += 1;
        true
    });
    if out.len() < before && out[0].steps.len() >= 2 {
        crate::quality::offer_prefixes(out, key, db, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smallvec::smallvec;
    use tj_core::{EdgeKind, PathEvidence, PathStep, WordFlags};

    fn item() -> Candidate {
        let mut evidence = PathEvidence {
            lm_score: -22.0,
            lex_score: -11.0,
            structure_score: -4.0,
            edit_penalty: -2.0,
            ..Default::default()
        };
        evidence.edits.incomplete_tail = 1;
        Candidate {
            text: "队不起".into(),
            start: 0,
            end: 6,
            steps: smallvec![
                PathStep {
                    start: 0,
                    end: 3,
                    word: "队".into(),
                    pinyin: "dui".into(),
                    freq: 100000,
                    kind: EdgeKind::Exact
                },
                PathStep {
                    start: 3,
                    end: 6,
                    word: "不起".into(),
                    pinyin: "bu'qi".into(),
                    freq: 27603,
                    kind: EdgeKind::IncompleteTail
                },
            ],
            source: CandidateSource::Sentence,
            flags: WordFlags::COMMON,
            evidence,
            comment: None,
        }
    }

    #[test]
    fn user_choices_and_non_splices_are_not_classified() {
        let c = item();
        assert!(eligible(&c, 6));
        assert!(!eligible(&c, 7));
        for flags in [WordFlags::USER, WordFlags::PINNED] {
            let mut saved = c.clone();
            saved.flags = flags;
            assert!(!eligible(&saved, 6));
        }
        let mut learned = c.clone();
        learned.evidence.personal_delta = 1.0;
        assert!(!eligible(&learned, 6));
        let mut english = c.clone();
        english.evidence.edits.english_segments = 1;
        assert!(!eligible(&english, 6));
        let mut full = c.clone();
        full.evidence.edits = Default::default();
        assert!(!eligible(&full, 6));
        let mut word = c;
        word.steps.truncate(1);
        assert!(!eligible(&word, 6));
    }

    #[test]
    fn neural_score_alone_cannot_remove_a_single_suffix() {
        let mut head = item();
        head.evidence = Default::default();
        let mut c = item();
        c.text = "功能机".into();
        c.steps[0].word = "功能".into();
        c.steps[1].word = "机".into();
        c.evidence.lm_score = -10.0;
        c.evidence.neural_raw = -7.0;
        assert!(!risky(&head, &c));
        c.steps[1].word = "么".into();
        c.text = "功能么".into();
        c.evidence.lm_score = -24.0;
        assert!(!risky(&head, &c));
    }

    #[test]
    fn weak_tail_needs_both_spelling_and_language_evidence() {
        let mut head = item();
        head.text = "规范件".into();
        head.evidence = Default::default();
        let mut c = item();
        c.text = "规范据".into();
        c.steps[0].word = "规范".into();
        c.steps[1].word = "据".into();
        c.evidence.lm_score = -24.0;
        assert!(weak_completion(&head, &c));
        c.evidence.neural_raw = -3.0;
        assert!(!weak_completion(&head, &c));
        c.evidence.neural_raw = -7.0;
        c.evidence.lm_score = -10.0;
        assert!(!weak_completion(&head, &c));
        c.evidence.lm_score = -24.0;
        c.steps[1].word = "么".into();
        c.text = "规范么".into();
        assert!(!weak_completion(&head, &c));
    }

    #[test]
    fn head_and_pin_slots_do_not_move() {
        let ctx = ComposeContext {
            raw_user_input: "duibuq",
            decode_input: "duibuq",
            clean_input: "duibuq",
            has_exact_full_cover: false,
            shuangpin_expanded: false,
            context_before: "",
            neural: None,
        };
        let mut db = UserDb::in_memory();
        let mut head = item();
        head.text = "对不起".into();
        head.steps.truncate(1);
        head.steps[0].word = head.text.clone();
        head.steps[0].pinyin = "dui'bu'qi".into();
        head.steps[0].end = 6;
        head.evidence = PathEvidence {
            lm_score: -8.0,
            lex_score: -6.0,
            ..Default::default()
        };
        let cfg = EngineConfig::default();
        assert!(!cfg.disable_display_quality);
        let mut out = vec![head.clone(), item()];
        prune(&mut out, &ctx, &cfg, &db);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "对不起");
        db.pin_word("duibuq", "队不起", 1);
        let mut pinned = vec![head, item()];
        prune(&mut pinned, &ctx, &cfg, &db);
        assert_eq!(pinned[1].text, "队不起");
    }
}
