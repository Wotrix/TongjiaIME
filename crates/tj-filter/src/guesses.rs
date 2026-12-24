//! 复核简拼和未完成词尾，保留有明确读音、上下文或用户选择支持的路径。
use crate::{
    nnlm_fusion::{
        base_intrinsic_ranked_score, is_direct_personal_choice, is_page_protected,
        is_protected_candidate, mark_direct_user_support,
    },
    ComposeContext,
};
use tj_core::{Candidate, CandidateSource, EdgeKind, EngineConfig, ShuangpinScheme};
use tj_lm::GramLm;
use tj_userdb::UserDb;

pub(super) fn eligible(page: &[Candidate], raw: &str, cfg: &EngineConfig) -> bool {
    let Some(head) = page.first() else {
        return false;
    };
    cfg.shuangpin == ShuangpinScheme::Full
        && !cfg.traditional_mode
        && (5..=48).contains(&raw.len())
        && raw.bytes().all(|b| b.is_ascii_lowercase())
        && raw
            .bytes()
            .any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'v'))
        && matches!(
            head.source,
            CandidateSource::JianpinDict
                | CandidateSource::Sentence
                | CandidateSource::PrefixPhrase
        )
        && !head.steps.is_empty()
        && head.text.chars().nth(1).is_some()
        && head.text.chars().any(tj_core::is_common_han)
        && !page.iter().any(is_page_protected)
}

pub(super) fn unconfirmed(c: &Candidate, len: usize) -> bool {
    c.source == CandidateSource::Sentence
        && c.is_full_coverage(len)
        && c.steps.len() >= 2
        // 上文只改变第一步的转移分，不能替后面的猜测担保。
        && (c.evidence.context_delta <= 0.0
            || !c.evidence.edits.is_clean()
            || c.evidence.edits.english_segments > 0)
        && !c.evidence.grouped_homophone
        && !c.evidence.neighbor_alternative
        && !c.evidence.soft_neighbor_rival
        && !c.evidence.supported_single_echo
}

pub(super) fn dangling_conjunction(word: &str) -> bool {
    matches!(
        word,
        "虽然" | "但是" | "因为" | "所以" | "如果" | "无论" | "尽管" | "即使" | "否则" | "除非"
    )
}

// 只有在中文词干可信、没有用户或上下文证据时，才用原始词典搭配复核短句。
fn reject_guess(head: &Candidate, c: &Candidate, raw: &str, lm: &GramLm) -> bool {
    if !unconfirmed(c, raw.len()) || c.evidence.edits.fuzzy != 0 {
        return false;
    }
    let e = &c.evidence;
    let gap = base_intrinsic_ranked_score(head) - base_intrinsic_ranked_score(c);
    // 单键连敲重键已恢复出可信单步整词（如 zaaiyouxizhong -> 在游戏中）时，
    // 剔除远远落后的多步零错乱码死拼（如 杂癌游戏中 gap=34, lm=-39），保留分段前缀与单字。
    if head.source == CandidateSource::Sentence
        && head.steps.len() == 1
        && head.is_full_coverage(raw.len())
        && head.evidence.edits.typo_ins == 1
        && head.steps[0].freq >= 5_000
        && raw.as_bytes().windows(2).any(|w| w[0] == w[1])
        && e.edits.english_segments == 0
        && e.edits.total_typos() == 0
        && c.steps.len() >= 3
        && gap >= 20.0
        && e.lm_score <= -25.0
        && (e.neural_raw == 0.0 || e.neural_raw < -6.0)
    {
        return true;
    }
    if e.edits.english_segments > 0 {
        // 英文后半句单独核对。共同英文前缀不能使多次猜测出的中文搭配通过。
        let first = &c.steps[0];
        // 单字后偶然命中英文词尾时，同时要求切分和语言证据可信。
        if let [a, b] = c.steps.as_slice() {
            return b.kind == EdgeKind::English
                && head.evidence.edits.english_segments == 0
                && gap > 7.0
                && ((a.word.chars().count() == 1 && e.neural_min_lp_nf < -9.0)
                    || a.kind.is_abbrev() && gap > 12.0);
        }
        if first.kind != EdgeKind::English
            || c.steps.len() < 3
            || gap < 3.0
            || !head.text.starts_with(&first.word)
            || !head.is_full_coverage(raw.len())
            || e.edits.english_segments != 1
            || e.edits.total_edits() < 2
        {
            return false;
        }
        return c.text.strip_prefix(&first.word).is_some_and(|tail| {
            (3..=6).contains(&tail.chars().count())
                && tail.chars().all(tj_core::is_common_han)
                && lm.exact_log_count(tail).is_none()
        });
    }
    // 上文可能只命中了首字，超低的词界分不能靠首字加分掩盖。
    if let [first, tail] = c.steps.as_slice() {
        if first.kind == EdgeKind::Exact
            && tail.kind.is_abbrev()
            && tail.word.chars().count() > 1
            && e.context_delta > 0.0
            && e.neural_min_lp_nf < -11.0
            && e.neural_raw < -6.0
            && head.steps.len() == 1
            && head.is_full_coverage(raw.len())
            && gap > 2.0
            && !head.text.starts_with(&first.word)
        {
            return true;
        }
    }
    let [a, b] = c.steps.as_slice() else {
        return false;
    };
    if !c.text.chars().all(tj_core::is_common_han) || c.text.chars().count() > 5 {
        return false;
    }
    if e.edits.is_clean() {
        // 只剩一个未完成声母时，不能把高频词干的韵尾拆给一个极低分的同音片段。
        return head.source == CandidateSource::PrefixPhrase
            && gap > 16.0
            && !head.text.starts_with(&a.word)
            && e.neural_raw < -7.5
            && lm.exact_log_count(&c.text).is_none();
    }
    if !b.kind.is_abbrev() && b.kind != EdgeKind::IncompleteTail {
        return false;
    }
    if b.kind.is_abbrev() && dangling_conjunction(&b.word) && !head.text.ends_with(&b.word) {
        return true;
    }
    // 一个重复词已完整命中时，再把后半段拆成同音简拼通常只会制造重复片段。
    if b.kind.is_abbrev()
        && head.is_full_coverage(raw.len())
        && head.text.strip_prefix(&a.word) == Some(a.word.as_str())
        && a.word.chars().count() >= 2
        && gap >= 1.0
        && b.word.chars().next() == a.word.chars().next()
    {
        return true;
    }
    if a.kind.is_typo()
        && (head.steps.len() == 1
            || matches!(head.steps.as_slice(), [u,v] if u.kind == EdgeKind::Exact && v.kind.is_abbrev()))
        && head.text.starts_with(&a.word)
        && b.kind == EdgeKind::IncompleteTail
        && e.edits.total_typos() > 0
        && lm.exact_log_count(&c.text).is_none()
    {
        return true;
    }
    if tj_lm::EOS_PARTICLES.contains(&b.word.as_str()) || b.word == "么" {
        return false;
    }
    let single = a.word.chars().count() == 1;
    // 词干被重切成「单字 + 以同一字收尾的猜词」，例如已匹配的两个字又回到第一个字。
    if single
        && head.source == CandidateSource::PrefixPhrase
        && gap > 7.0
        && b.kind.is_abbrev()
        && c.text.starts_with(&head.text)
        && b.word.ends_with(&a.word)
    {
        return true;
    }
    if (head.source == CandidateSource::JianpinDict
        || (head.is_full_coverage(raw.len()) && head.steps.len() == 1 && e.context_delta > 0.0))
        && head.text.starts_with(&a.word)
        && b.kind == EdgeKind::Abbrev
        && b.word.chars().count() >= 2
        && e.neural_raw == 0.0
        && (head.evidence.neural_raw < 0.0 || e.context_delta > 0.0 && gap > 1.5)
        && gap > 1.0
        && lm.exact_log_count(&c.text).is_none()
    {
        return true;
    }
    // 多个低频同音词头后接猜测的尾字，缺少整句共现时不保留。
    if a.freq < 2000
        && gap >= 8.0
        && e.neural_raw == 0.0
        && !head.text.starts_with(&a.word)
        && lm.exact_log_count(&c.text).is_none()
    {
        return true;
    }
    // 短缩写在词界或末字出现明显概率落差，不能只看整句均分。
    if b.kind == EdgeKind::Abbrev
        && (e.neural_last_lp < -8.0 && gap > 0.0
            || e.neural_min_lp_nf < -10.0 && gap > 5.0 && head.steps.len() == 1)
    {
        return true;
    }
    let weak_boundary = single
        && (e.neural_raw == 0.0 || e.neural_min_lp_nf < -7.0)
        && (gap >= 4.0
            || (b.word.chars().count() >= 2
                && gap >= 2.0
                && !head.text.chars().take(2).eq(c.text.chars().take(2))
                && e.lm_score + e.context_delta
                    <= head.evidence.lm_score + head.evidence.context_delta - 3.5));
    let weak_tail = gap > 3.0
        && e.neural_last_lp < -6.0
        && (head.text.starts_with(&a.word) || e.neural_min_lp_nf < -9.0);
    (weak_boundary || weak_tail) && lm.exact_log_count(&c.text).is_none()
}

// 只有当词典整词在脱离上文时也胜过拆句，才纠正“单字碰巧接上前文”的假命中。
// 同词头发生删键后又猜单字时，优先用不删键的读法。个人搭配与置顶保持原位。
pub(super) fn prefer_supported_reading(
    out: &mut [Candidate],
    ctx: &ComposeContext<'_>,
    cfg: &EngineConfig,
    db: &UserDb,
) {
    let raw = ctx.raw_user_input;
    let Some(head) = out.first() else {
        return;
    };
    let [stem, tail] = head.steps.as_slice() else {
        return;
    };
    if !unconfirmed(head, raw.len())
        || ctx.shuangpin_expanded
        || head.evidence.edits.english_segments != 0
        || (!tail.kind.is_abbrev() && tail.kind != EdgeKind::IncompleteTail)
    {
        return;
    }
    let context = crate::context::has_han_tail(ctx.context_before, 1);
    let broken = context
        && head.evidence.context_delta > 0.0
        && tail.word.chars().count() >= 2
        && (head.evidence.neural_min_lp_nf < -9.0 || dangling_conjunction(&tail.word));
    let missing = head.evidence.neural_raw == 0.0;
    let single_guess = stem.word.chars().count() >= 2 && tail.kind == EdgeKind::IncompleteTail;
    let repaired = single_guess && stem.kind.is_typo() && (missing || context);
    let pronoun = single_guess && missing && matches!(tail.word.as_str(), "他" | "她" | "它");
    // 末键既能猜成虚词，也能补成一个常用的界面或物品名。整词必须真实命中词库。
    let object = !context
        && stem.word.chars().count() >= 2
        && stem.kind == EdgeKind::Exact
        && matches!(tail.word.as_str(), "了" | "就" | "去" | "他" | "她" | "它");
    if !(broken || repaired || pronoun || object)
        || !eligible(&out[..out.len().min(8)], raw, cfg)
        || out.iter().take(8).any(is_protected_candidate)
        || !db.pins_for(raw).is_empty()
    {
        return;
    }
    let mut fallback = None;
    for (i, c) in out.iter().take(8).enumerate().skip(1) {
        if !c.is_full_coverage(raw.len())
            || c.evidence.edits.english_segments != 0
            || c.evidence.edits.fuzzy != 0
        {
            continue;
        }
        let whole = matches!(c.steps.as_slice(), [s] if s.kind.is_abbrev() || s.kind==EdgeKind::IncompleteTail);
        let same = c.text.starts_with(&stem.word);
        let gap = head.intrinsic_ranked_score() - c.intrinsic_ranked_score();
        // 同样需要删去一个多余按键时，优先采用同一键位的疑问语气词。
        if repaired
            && same
            && matches!(tail.word.as_str(), "你" | "我" | "他" | "她" | "它")
            && gap < 2.0
            && matches!(c.steps.as_slice(),[a,b] if a.kind==stem.kind && a.word==stem.word
                && b.kind==tail.kind && matches!(b.word.as_str(), "吗" | "呢" | "么"))
        {
            fallback.get_or_insert(i);
        }
        if c.evidence.edits.total_typos() != 0 {
            continue;
        }
        if object
            && same
            && whole
            && gap < 4.0
            && c.steps[0].freq >= 250
            && matches!(
                c.text.strip_prefix(&stem.word),
                Some("栏" | "键" | "墙" | "夹" | "框" | "套")
            )
        {
            fallback = Some(i);
            break;
        }
        if broken
            && gap < 1.0
            && head.evidence.neural_min_lp_nf < -11.0
            && matches!(c.steps.as_slice(),[a,b,t] if a.kind==EdgeKind::Exact && b.kind==EdgeKind::Exact
                && t.kind==EdgeKind::IncompleteTail && t.word.chars().count()==1)
            && c.evidence.neural_min_lp_nf > head.evidence.neural_min_lp_nf + 3.0
        {
            fallback.get_or_insert(i);
        }
        if broken && gap < 0.0 {
            if whole && c.steps[0].freq >= 100 {
                fallback = Some(i);
                break;
            }
            if matches!(c.steps.as_slice(),[a,_] if a.kind==EdgeKind::Exact && a.word.chars().count()>=2)
                && gap < -2.0
            {
                fallback.get_or_insert(i);
            }
        } else if same && (repaired || pronoun) {
            if whole
                && c.steps[0].kind.is_abbrev()
                && gap < 4.0
                && (!pronoun || c.steps[0].freq >= 400)
            {
                fallback = Some(i);
                break;
            }
            if repaired
                && context
                && gap < 6.0
                && matches!(c.steps.as_slice(),[a,b] if a.kind==EdgeKind::Exact && a.word==stem.word && b.kind.is_abbrev())
                && c.evidence.neural_last_lp < 0.0
                && (c.evidence.neural_last_lp > -0.6
                    || gap < 1.0 && c.evidence.neural_raw > head.evidence.neural_raw)
            {
                fallback.get_or_insert(i);
            }
        }
    }
    if let Some(i) = fallback {
        if out[..=i].iter().all(|c| {
            db.unigram_boost(raw, &c.text) <= 0.0
                && !(context && crate::context::keep_choice(ctx.context_before, db, c))
        }) {
            out[..=i].rotate_right(1);
        }
    }
}

/// 最后一次短句检查放在会话补词之后，保证展开、翻页和紧凑窗共用同一候选集。
pub fn finalize_pinyin(
    out: &mut Vec<Candidate>,
    ctx: &ComposeContext<'_>,
    cfg: &EngineConfig,
    lm: &GramLm,
    db: &UserDb,
) {
    let raw = ctx.raw_user_input;
    if out.len() < 2 || ctx.shuangpin_expanded || !eligible(&out[..out.len().min(7)], raw, cfg) {
        return;
    }
    let mark_n = out.len().min(9);
    mark_direct_user_support(&mut out[..mark_n], raw, db);
    if !cfg.disable_display_quality && raw.len() <= 22 && db.pins_for(raw).is_empty() {
        crate::quality::retain_alternatives(out, |head, c| {
            is_direct_personal_choice(c)
                || !reject_guess(head, c, raw, lm)
                || db.unigram_boost(raw, &c.text) > 0.0
                || (crate::context::has_han_tail(ctx.context_before, 1)
                    && db.has_any_learning_signals()
                    && crate::context::keep_choice(ctx.context_before, db, c))
        });
    }
    crate::compact::prioritize(out, raw, cfg);
}
