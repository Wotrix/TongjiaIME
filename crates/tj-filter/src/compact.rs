//! 紧凑候选窗只展示连续可信的候选。完整列表仍用于展开、翻页和逐段确认。
use crate::guesses::{dangling_conjunction, eligible, unconfirmed};
use crate::nnlm_fusion::{base_intrinsic_ranked_score, is_direct_personal_choice};
use tj_core::{Candidate, CandidateSource, EdgeKind, EngineConfig};

fn speculative(head: &Candidate, c: &Candidate, len: usize, position: usize) -> bool {
    if c.source == CandidateSource::JianpinDict
        && c.steps.len() == 1
        && c.is_full_coverage(len)
        && c.evidence.context_delta <= 0.0
        && head.steps.len() == 2
        && head.steps[0].kind == EdgeKind::Exact
        && head.steps[0].word.chars().count() >= 2
        && head.steps[0].end as usize + 1 == len
        && !c.text.starts_with(&head.steps[0].word)
        && c.steps[0].freq < 1000
    {
        return (c.evidence.neural_raw == 0.0 || c.evidence.neural_min_lp_nf < -9.0)
            && head.steps[0].freq > c.steps[0].freq.saturating_mul(20);
    }
    if head.source == CandidateSource::PrefixPhrase
        && c.source == CandidateSource::Sentence
        && c.steps.len() >= 2
        && c.is_full_coverage(len)
        && head.score() - c.score() > 15.0
        && c.evidence.neural_last_lp < -9.0
    {
        return true;
    }
    if !unconfirmed(c, len) {
        return false;
    }
    let gap = base_intrinsic_ranked_score(head) - base_intrinsic_ranked_score(c);
    let ns = c.evidence.neural_raw;
    let e = c.evidence.edits;
    let first = &c.steps[0];
    let tail = c.steps.last().unwrap();
    let particle = tj_lm::EOS_PARTICLES.contains(&tail.word.as_str()) || tail.word == "么";
    let same_stem = head.text.starts_with(&first.word);
    if c.evidence.context_delta > 0.0
        && head.steps.len() == 1
        && head.is_full_coverage(len)
        && first.word.chars().count() == 1
        && !same_stem
        && c.evidence.neural_min_lp_nf < -9.0
        && ns < -5.5
        && gap > 0.0
        && !e.is_clean()
    {
        return true;
    }
    if e.english_segments > 0 {
        // 英文前缀命中不能给后面连续猜出的中文片段背书。
        return gap > 3.0
            && (head.evidence.edits.english_segments == 0
                || (c.steps.len() >= 3 && (e.abbrev > 0 || e.total_typos() > 0)));
    }
    if e.abbrev > 0
        && first.kind != EdgeKind::Exact
        && gap > 3.0
        && c.evidence.neural_last_lp < -7.0
    {
        return true;
    }
    if c.steps.len() >= 3 && !e.is_clean() && gap >= 3.5 && c.evidence.neural_last_lp < -6.5 {
        return true;
    }
    if e.is_clean() {
        // 跨音节硬拆出比首选更多字的多步拼接（如 国贸教会(4字) 下的 国贸及懊悔(5字)），
        // 在分差和神经分双重落后时视为生硬拼接，不留在紧凑首屏。
        let over_split_clean = head.is_full_coverage(len)
            && c.steps.len() >= 3
            && c.text.chars().count() > head.text.chars().count()
            && c.steps.iter().any(|s| s.word.chars().count() == 1)
            && gap >= 6.0
            && (ns == 0.0 || ns < -5.8);
        if over_split_clean {
            return true;
        }
        // 当首选本身也由多段拼成时，分差不足以否定同音等长完整读法。
        if head.steps.len() > 1 && head.is_full_coverage(len) {
            return false;
        }
        return (gap > 10.0 && (ns == 0.0 || ns < -5.5))
            || (gap > 7.0 && particle && !same_stem && head.steps.len() == 1);
    }
    // 同一个词头接相同简拼时，比较各自的词界和词尾。共同的上文加分无法区分这些备选。
    if c.evidence.context_delta > 0.0
        && gap > 1.5
        && tail.kind == EdgeKind::Abbrev
        && tail.word.chars().count() >= 2
        && matches!(c.steps.as_slice(), [a,_] if a.kind == EdgeKind::Exact)
        && matches!(head.steps.as_slice(), [a,b] if a.word == first.word
            && a.kind == EdgeKind::Exact && b.kind == tail.kind && a.end == first.end)
        && head.evidence.neural_raw < 0.0
        && (ns == 0.0
            || (position >= 2
                && ns < -5.0
                && (c.evidence.neural_min_lp_nf < head.evidence.neural_min_lp_nf - 2.5
                    || c.evidence.neural_last_lp < head.evidence.neural_last_lp - 3.5)))
    {
        return true;
    }
    // 上文可能与第一个词搭配得很好。后半段若依赖重新断词，仍需独立的词界证据。
    if c.evidence.context_delta > 0.0
        && !same_stem
        && tail.word.chars().count() >= 2
        && c.steps.len() == 2
        && first.kind == EdgeKind::Exact
        && (first.word.chars().count() >= 2 && c.evidence.neural_min_lp_nf < -9.0
            || first.word.chars().count() == 1
                && head.source == CandidateSource::PrefixPhrase
                && gap > 8.0
                && c.evidence.neural_min_lp_nf < -7.0
            || first.word.chars().count() == 1
                && tail.word.chars().count() >= 3
                && gap > 3.0
                && c.evidence.neural_min_lp_nf < -9.0)
    {
        return true;
    }
    if position >= 3
        && first.kind == EdgeKind::Exact
        && tail.kind == EdgeKind::Abbrev
        && c.evidence.context_delta > 0.0
        && gap > 1.5
        && c.evidence.neural_last_lp < -4.0
    {
        return true;
    }
    // 高分词干会抬高整句均分。核对最后猜出的单字是否比首选明显更弱。
    if same_stem
        && tail.word.chars().count() == 1
        && !particle
        && head.evidence.neural_last_lp < 0.0
        && c.evidence.neural_last_lp < -8.0
        && head.evidence.neural_last_lp - c.evidence.neural_last_lp > 4.5
        && gap > 2.0
    {
        return true;
    }
    if head.source == CandidateSource::PrefixPhrase
        && c.text.starts_with(&head.text)
        && c.evidence.neural_last_lp < -7.0
        && gap > 6.0
        && (first.word != head.text
            || matches!(
                tail.word.as_str(),
                "一" | "二" | "三" | "四" | "五" | "六" | "七" | "八" | "九" | "十"
            ))
    {
        return true;
    }
    // 有同词头的完整词条时，单个声母偶然补出的代词或虚词不应挤占紧凑窗。
    if same_stem
        && head.steps.len() == 1
        && head.is_full_coverage(len)
        && first.kind == EdgeKind::Exact
        && first.word.chars().count() >= 2
        && tail.kind == EdgeKind::IncompleteTail
        && matches!(tail.word.as_str(), "他" | "她" | "它" | "其")
        && (ns == 0.0 || c.evidence.neural_last_lp < -8.0)
    {
        return true;
    }
    // 同一词头的语气词常是有效备选。跨音节重切、纠错和简拼同时出现时从严。
    if particle && same_stem && first.kind == EdgeKind::Exact {
        return false;
    }
    // 已匹配多字词干时，「首字 + 另一个未完整输入的词」容易碰巧拼成同音字串。
    if first.kind == EdgeKind::Exact
        && first.word.chars().count() == 1
        && tail.word.chars().count() >= 2
        && tail.kind != EdgeKind::Exact
        && !head.text.chars().take(2).eq(c.text.chars().take(2))
        && (ns == 0.0 || c.evidence.neural_min_lp_nf < -7.0)
        && ((gap >= 3.8 && head.text.starts_with(&first.word))
            || (c.steps.len() == 2
                && gap >= 2.0
                && c.evidence.lm_score + c.evidence.context_delta
                    <= head.evidence.lm_score + head.evidence.context_delta - 3.5))
    {
        return true;
    }
    if first.kind == EdgeKind::Exact
        && same_stem
        && tail.word.chars().count() == 1
        && matches!(
            tail.word.as_str(),
            "前" | "后" | "上" | "下" | "里" | "中" | "内" | "外"
        )
        && position < 4
        && gap < 4.0
        && c.evidence.neural_last_lp > -8.0
    {
        return false;
    }
    // 快速模型缺席时，用有完整读音的词替代同一词干后连续猜出的单字。
    if ns == 0.0
        && head.evidence.neural_raw == 0.0
        && same_stem
        && first.kind == EdgeKind::Exact
        && e.total_typos() == 0
        && tail.word.chars().count() == 1
        && !particle
        && !matches!(
            tail.word.as_str(),
            "前" | "后" | "上" | "下" | "里" | "中" | "内" | "外"
        )
        && (position >= 3
            || position >= 2
                && (tail.kind == EdgeKind::Abbrev || gap >= 2.0 && head.steps.len() > 1))
    {
        return true;
    }
    // 未加载模型或单次跳过打分时，0 表示缺失。用基础语言模型比较同词头的近分搭配。
    if ns == 0.0
        && head.evidence.neural_raw == 0.0
        && same_stem
        && position < 4
        && c.steps.len() == 2
        && first.kind == EdgeKind::Exact
        && e.total_typos() == 0
        && gap < 4.0
        && c.evidence.lm_score >= head.evidence.lm_score - 1.5
    {
        return false;
    }
    // 连续拼接逐步提高语言分要求，缺失神经分时只保留靠前的猜测。
    if position >= 3 {
        let floor = match position {
            3 => -5.7,
            4 => -5.0,
            _ => -4.5,
        };
        if ns == 0.0 || ns < floor {
            return true;
        }
    }
    let whole = head.steps.len() == 1 && head.is_full_coverage(len);
    if whole && first.kind.is_typo() && tail.kind == EdgeKind::IncompleteTail {
        return true;
    }
    let fragmented = c.steps.len() >= 3 || first.kind != EdgeKind::Exact;
    let weak = ns == 0.0 || ns < -5.6;
    if e.total_typos() > 0 || fragmented {
        return (weak && (gap > 3.0 || first.kind != EdgeKind::Exact))
            || (e.total_typos() > 0 && !particle)
            || (e.abbrev > 0 && ns < -5.0 && gap > 3.0);
    }
    // 强搭配即使在简拼下与整词有较大的解码分差，也保留给用户选择。
    if ns != 0.0 && ns > -5.0 && same_stem {
        return false;
    }
    let single = tail.word.chars().nth(1).is_none();
    if same_stem && single && tail.kind == EdgeKind::IncompleteTail && !particle {
        return (ns == 0.0 && (head.evidence.neural_raw != 0.0 || gap >= 5.0)) || ns < -7.0;
    }
    (gap >= 7.0 && weak)
        || (gap > 5.0 && whole && tail.kind.is_abbrev() && !single)
        || (gap > 4.0 && !same_stem && !particle && first.word.chars().nth(1).is_some())
        || (whole && ns < -6.5 && tail.kind.is_abbrev())
        || (whole
            && ns == 0.0
            && tail.kind == EdgeKind::Abbrev
            && same_stem
            && (head.evidence.neural_raw != 0.0 || gap >= 2.0))
        || (tail.kind.is_abbrev() && dangling_conjunction(&tail.word) && ns < -5.5)
}

/// 在前五内稳定后移风险拼接，保留首选和完整候选集。不能让一个弱项挡住后面的整词。
pub(super) fn prioritize(out: &mut [Candidate], raw: &str, cfg: &EngineConfig) {
    let len = out.len().min(5);
    let page = &mut out[..len];
    if len < 3 || !eligible(page, raw, cfg) {
        return;
    }
    let mut next = 1;
    for i in 1..len {
        if is_direct_personal_choice(&page[i]) || !speculative(&page[0], &page[i], raw.len(), next) {
            if i != next {
                page[next..=i].rotate_right(1);
            }
            next += 1;
        }
    }
}

/// 返回紧凑窗每页的上限。只读候选，数字键和鼠标沿用同一套索引。
pub fn compact_page_size(
    candidates: &[Candidate],
    raw: &str,
    cfg: &EngineConfig,
    limit: usize,
) -> usize {
    let limit = limit.max(1);
    let page = &candidates[..limit.min(candidates.len())];
    if !eligible(page, raw, cfg) {
        return limit;
    }
    let head = &page[0];
    let uncertain = !head.evidence.edits.is_clean()
        || head.source != CandidateSource::Sentence
        || head.steps.len() >= 2;
    let full_multi_head = raw.len() >= 6
        && head.is_full_coverage(raw.len())
        && head.text.chars().count() >= 3;
    let mut prefixes = 0usize;
    let mut partial_singles = 0usize;
    for (i, c) in page.iter().enumerate().skip(1) {
        if is_direct_personal_choice(c) {
            continue;
        }
        if c.source == CandidateSource::PrefixPhrase {
            prefixes += 1;
            if uncertain && prefixes > 3 && !head.text.starts_with(&c.text) {
                return i;
            }
            continue;
        }
        if c.source == CandidateSource::SingleChar && !c.is_full_coverage(raw.len()) {
            if uncertain && i >= 2 {
                return i;
            }
            if full_multi_head {
                // 多音节整词后不拿一排首音节单字填满紧凑窗：
                // 已有 4+ 个整词/前缀时直接截停，否则最多留 1 个首音节高频单字，展开/翻页保留完整单字。
                if i >= 4 || partial_singles >= 1 {
                    return i;
                }
                partial_singles += 1;
            }
            continue;
        }
        if speculative(head, c, raw.len(), i) {
            return i;
        }
    }
    limit
}

#[cfg(test)]
mod tests {
    use super::*;
    use tj_core::{PathStep, ShuangpinScheme, WordFlags};

    fn word(text: &str) -> Candidate {
        let mut c = Candidate {
            text: text.into(),
            start: 0,
            end: 7,
            steps: Default::default(),
            source: CandidateSource::Sentence,
            flags: WordFlags::COMMON,
            evidence: Default::default(),
            comment: None,
        };
        c.steps.push(PathStep {
            start: 0,
            end: 7,
            pinyin: "ce'shi".into(),
            word: text.into(),
            kind: EdgeKind::Exact,
            freq: 1000,
        });
        c
    }

    fn guess() -> Candidate {
        let mut c = word("测试");
        c.steps[0].end = 5;
        c.text.push_str("世界");
        c.steps.push(PathStep {
            start: 5,
            end: 7,
            pinyin: "shi'jie".into(),
            word: "世界".into(),
            kind: EdgeKind::Abbrev,
            freq: 1000,
        });
        c.evidence.edits.add_kind(EdgeKind::Abbrev);
        c.evidence.lm_score = -14.0;
        c
    }

    #[test]
    fn stable_head_and_three_visible_without_removing_the_tail() {
        let cfg = EngineConfig::default();
        let mut items = vec![
            word("测试数据"),
            guess(),
            word("测试时间"),
            guess(),
            word("测试设计"),
            guess(),
            guess(),
        ];
        prioritize(&mut items, "ceshisj", &cfg);
        assert_eq!(items.len(), 7);
        assert_eq!(compact_page_size(&items, "ceshisj", &cfg, 7), 3);
        assert_eq!(
            items[..3]
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            ["测试数据", "测试时间", "测试设计"]
        );
        assert_eq!(compact_page_size(&items, "ceshisj", &cfg, 2), 2);
        assert_eq!(compact_page_size(&items, "ce'shisj", &cfg, 7), 7);
        let mut other = cfg.clone();
        other.shuangpin = ShuangpinScheme::Xiaohe;
        assert_eq!(compact_page_size(&items, "ceshisj", &other, 7), 7);
        other.shuangpin = ShuangpinScheme::Full;
        other.traditional_mode = true;
        assert_eq!(compact_page_size(&items, "ceshisj", &other, 7), 7);
    }

    #[test]
    fn absent_neural_score_keeps_a_close_same_stem_alternative() {
        let cfg = EngineConfig::default();
        let mut near = guess();
        near.steps[1].word = "时间".into();
        near.text = "测试时间".into();
        near.evidence.lm_score = -1.0;
        let items = vec![word("测试数据"), near, guess()];
        assert_eq!(compact_page_size(&items, "ceshisj", &cfg, 7), 2);
    }

    #[test]
    fn personal_and_dictionary_candidates_are_not_capped_at_three() {
        let cfg = EngineConfig::default();
        let mut items = vec![word("测试"); 7];
        assert_eq!(compact_page_size(&items, "ceshisj", &cfg, 7), 7);
        items[1] = guess();
        items[1].flags = WordFlags::PINNED;
        prioritize(&mut items, "ceshisj", &cfg);
        assert_eq!(items[1].text, "测试世界");
        assert_eq!(compact_page_size(&items, "ceshisj", &cfg, 7), 7);
    }
}
