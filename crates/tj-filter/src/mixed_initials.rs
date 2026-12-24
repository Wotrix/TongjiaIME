// 全拼词头 + 连续简拼。先确认词典给出的读音边界，不能按字母长度猜分词。
// 只在整词有竞争力时收敛派生句，纯简拼、普通句子和明确的英文不走这里。
use crate::nnlm_fusion::is_protected_candidate;
use tj_core::{Candidate, CandidateSource, EdgeKind, PathStep, ShuangpinScheme};
use tj_dict::TjDict;
use tj_userdb::UserDb;

fn term_prefix(c: &Candidate, key: &str) -> Option<(usize, usize)> {
    let edits = &c.evidence.edits;
    if !c.is_full_coverage(key.len())
        || edits.total_typos() != 0
        || edits.fuzzy != 0
        || edits.abbrev.saturating_add(edits.zh_ch_sh_abbrev) < 2
        || edits.incomplete_tail != 0
        || !c.text.chars().all(tj_core::is_common_han)
    {
        return None;
    }
    match c.steps.as_slice() {
        [word] if c.source == CandidateSource::JianpinDict && word.kind.is_abbrev() => {
            let mut end = 0;
            let mut count = 0;
            for syl in word.pinyin.split('\'') {
                if syl.is_empty() || !key[end..].starts_with(syl) {
                    break;
                }
                end += syl.len();
                count += 1;
            }
            (count >= 2 && end + 2 <= key.len()).then_some((end, count))
        }
        [head, tail]
            if c.source == CandidateSource::Sentence
                && head.kind == EdgeKind::Exact
                && head.freq >= 1000
                && tail.kind.is_abbrev()
                && tail.freq >= 3000
                && tail.word.chars().count() >= 3
                && head.word.chars().count() >= 2 =>
        {
            Some((head.end as usize, head.word.chars().count()))
        }
        _ => None,
    }
}

pub(super) fn refine(
    out: &mut Vec<Candidate>,
    ctx: &crate::ComposeContext<'_>,
    dict: &TjDict,
    db: &UserDb,
    cfg: &tj_core::EngineConfig,
) {
    let key = ctx.clean_input;
    if cfg.shuangpin != ShuangpinScheme::Full
        || ctx.shuangpin_expanded
        || ctx.has_exact_full_cover
        || key.len() < 6
        || out.len() < 2
        || !key.bytes().all(|b| b.is_ascii_lowercase())
        || !ctx
            .raw_user_input
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'\'')
    {
        return;
    }

    // 未收录的原始字母串会触发英文清理。须在清理之前保留两个完整词，
    // 且仅在没有更强的英文、全拼、用户选择时才让其领先。
    let literal = out[0].source == CandidateSource::English && out[0].text == key;
    let fragmented = out[0].source == CandidateSource::Sentence
        && out[0].steps.len() >= 3
        && out[0].evidence.edits.abbrev >= 2
        && out[0].steps.iter().any(|s| s.word.chars().count() == 1);
    if (literal || fragmented)
        && (is_protected_candidate(&out[0]) || db.unigram_boost(key, &out[0].text) > 0.0)
    {
        return;
    }
    let idx = if literal {
        if dict.lookup_english_exact(key).is_some() {
            return;
        }
        let Some(i) = out.iter().position(|c| {
            term_prefix(c, key).is_some()
                && c.steps.iter().all(|s| s.freq >= 5000)
                && c.steps.last().is_some_and(|s| s.freq >= 10000)
        }) else {
            return;
        };
        i
    } else if fragmented {
        // 不同词库的单字频率差别很大。只让近分、无需纠错的词典整词替代碎片。
        let Some(i) = out.iter().take(3).position(|c| {
            c.score() >= out[0].score() - 3.0
                && c.source == CandidateSource::JianpinDict
                && term_prefix(c, key).is_some()
        }) else {
            return;
        };
        i
    } else {
        0
    };
    let Some((end, chars)) = term_prefix(&out[idx], key) else {
        return;
    };
    let Some(stem) = key.get(..end) else { return };
    let Some(byte) = out[idx].text.char_indices().nth(chars).map(|(i, _)| i) else {
        return;
    };
    let hit = dict.phrase_span(stem).and_then(|(start, len)| {
        (start..start + len.min(16))
            .filter_map(|i| dict.phrase_entry_at(i))
            .find(|h| h.word == &out[idx].text[..byte])
    });
    if hit.is_none() && idx != 0 {
        return;
    }
    if idx != 0 {
        out[..=idx].rotate_right(1);
    }
    let n = key.len();
    let score = out[0].score();
    crate::quality::retain_alternatives(out, |out_head, c| {
        if !c.is_full_coverage(n) || is_protected_candidate(c) {
            return true;
        }
        if literal && c.source == CandidateSource::English && c.text == key {
            return false;
        }
        if c.source != CandidateSource::Sentence
            || c.steps.len() < 2
            || c.evidence.edits.is_clean()
            || c.evidence.edits.english_segments > 0
        {
            return true;
        }
        // 对同一串首字母，多个高频短词和单字不等于一个可信搭配。
        let supported = !literal
            && c.steps.len() == 2
            && c.evidence.edits.total_typos() == 0
            && c.steps[0].kind == EdgeKind::Exact
            && c.steps[0].end as usize == end
            && c.steps[1].word.chars().count() >= (n - end).max(2)
            && c.score() >= score - 3.0
            && c.evidence.lm_score >= -11.5
            && c.evidence.lm_score >= out_head.evidence.lm_score;
        supported || db.unigram_boost(key, &c.text) > 0.0 || db.pin_slot(key, &c.text).is_some()
    });

    // 让逐段选择只消费实际输入的全拼前缀，余下的声母继续解码。
    if let Some(hit) = hit {
        offer_prefix(out, key, stem, hit, db);
    }
}

pub(super) fn offer_prefix(
    out: &mut Vec<Candidate>,
    key: &str,
    stem: &str,
    hit: tj_dict::PhraseHit<'_>,
    db: &UserDb,
) {
    let score = out[0].score();
    let end = stem.len();
    let chars = hit.word.chars().count();
    let slot = out
        .iter()
        .position(|c| {
            matches!(
                c.source,
                CandidateSource::SingleChar | CandidateSource::PrefixPhrase
            )
        })
        .unwrap_or(out.len());
    if let Some(i) = out.iter().position(|c| c.text == hit.word) {
        if i > slot && !is_protected_candidate(&out[i]) {
            crate::context::move_word(out, i, slot);
        }
    } else if !db.is_blocked(stem, hit.word) && !db.is_blocked(key, hit.word) {
        let pinyin = out[0].steps[0]
            .pinyin
            .split('\'')
            .take(chars)
            .collect::<Vec<_>>()
            .join("'");
        let prefix = PathStep {
            start: 0,
            end: end as u16,
            word: hit.word.into(),
            pinyin,
            kind: EdgeKind::Exact,
            freq: hit.freq,
        };
        let evidence = tj_core::PathEvidence {
            lex_score: score - 9.0,
            ..Default::default()
        };
        out.insert(
            slot,
            Candidate {
                text: hit.word.into(),
                start: 0,
                end: prefix.end,
                steps: smallvec::smallvec![prefix],
                source: CandidateSource::PrefixPhrase,
                flags: hit.flags,
                evidence,
                comment: None,
            },
        );
    }
}
