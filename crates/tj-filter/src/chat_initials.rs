//! 高频会话用语的简拼索引。只补自然的完整搭配，不扩展任意声母组合。
use crate::{context, nnlm_fusion::is_protected_candidate, ComposeContext};
use rustc_hash::FxHashMap;
use std::sync::OnceLock;
use tj_core::{
    Candidate, CandidateSource, EdgeKind, EngineConfig, PathEvidence, PathStep, ShuangpinScheme,
    WordFlags,
};
use tj_dict::TjDict;
use tj_userdb::UserDb;

const DIALOG: &str = include_str!("../../../data/dicts/chat_initials.tsv");

struct Phrase {
    text: String,
    pinyin: String,
    full: String,
}

fn phrases() -> &'static FxHashMap<String, Option<Phrase>> {
    static INDEX: OnceLock<FxHashMap<String, Option<Phrase>>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut index = FxHashMap::default();
        for line in DIALOG
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let (left, right) = line.split_once('\t').expect("chat phrase groups");
            for a in left.split('/') {
                let (stem, py) = a.split_once(' ').unwrap_or(("", ""));
                for b in right.split('/') {
                    let (word, reading) = b.split_once(' ').expect("chat phrase reading");
                    let parts: Vec<_> = py
                        .split_whitespace()
                        .chain(reading.split_whitespace())
                        .collect();
                    let key: String = parts.iter().map(|s| s.as_bytes()[0] as char).collect();
                    let text = format!("{stem}{word}");
                    // 同码的不同口语短句不抢占候选，交回正常解码。
                    index
                        .entry(key)
                        .and_modify(|prior: &mut Option<Phrase>| {
                            if prior.as_ref().is_some_and(|p| p.text != text) {
                                *prior = None;
                            }
                        })
                        .or_insert_with(|| {
                            Some(Phrase {
                                text,
                                pinyin: parts.join("'"),
                                full: parts.concat(),
                            })
                        });
                }
            }
        }
        index
    })
}

pub(super) fn recall(
    out: &mut Vec<Candidate>,
    ctx: &ComposeContext<'_>,
    dict: &TjDict,
    db: &UserDb,
    cfg: &EngineConfig,
) {
    let key = ctx.clean_input;
    let n = key.len();
    if !(3..=8).contains(&n)
        || cfg.shuangpin != ShuangpinScheme::Full
        || ctx.shuangpin_expanded
        || ctx.has_exact_full_cover
        || cfg.traditional_mode
        || !key.bytes().all(|b| b.is_ascii_lowercase())
        || !ctx
            .raw_user_input
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'\'')
        || key.bytes().filter(|b| b"aeiouv".contains(b)).count() > 1
    {
        return;
    }
    let Some(Some(p)) = phrases().get(key) else {
        return;
    };
    let Some(top) = out.first() else { return };
    let literal = top.source == CandidateSource::English && top.text == key;
    if is_protected_candidate(top)
        || context::is_action(top)
        || top.source == CandidateSource::English && !literal
        || dict.lookup_english_exact(key).is_some()
        || top.evidence.edits.english_segments != 0 && !literal
        || !db.pins_for(key).is_empty()
        || db.unigram_boost(key, &top.text) > 0.0
        || db.is_blocked(key, &p.text)
        || db.is_blocked(&p.full, &p.text)
        || db.is_blocked(ctx.raw_user_input, &p.text)
        || !ctx.context_before.is_empty() && context::keep_choice(ctx.context_before, db, top)
    {
        return;
    }
    let existing = out.iter().position(|c| c.text == p.text);
    if existing
        .is_some_and(|i| i == 0 || is_protected_candidate(&out[i]) || context::is_action(&out[i]))
    {
        return;
    }
    // 不挤掉已有的强整词或有上文的首选。三字重码只在明显的虚词拼接前提升。
    let guesses = top
        .evidence
        .edits
        .abbrev
        .saturating_add(top.evidence.edits.zh_ch_sh_abbrev);
    let conversational = (n >= 4 || top.text.ends_with('的'))
        && guesses as usize == n
        && top.evidence.edits.total_typos() == 0
        && top.evidence.context_delta <= 0.0
        && ctx.context_before.is_empty()
        && !top.text.starts_with(['我', '你', '他', '她', '咱'])
        && top.evidence.neural_raw < -3.5
        && top
            .steps
            .iter()
            .all(|s| s.freq < 10_000 || s.word.chars().count() < n);
    let slot = usize::from(!(literal || conversational || !top.is_full_coverage(n)));
    if existing.is_some_and(|i| i <= slot) {
        return;
    }
    let score = top.score() - slot as f64;
    if let Some(i) = existing {
        let delta = (score - out[i].score()).max(0.0);
        out[i].evidence.add_rule(delta);
        context::move_word(out, i, slot);
    } else {
        let end = n as u16;
        let mut evidence = PathEvidence::default();
        evidence.edits.abbrev = n as u8;
        evidence.add_rule(score);
        out.insert(
            slot,
            Candidate {
                text: p.text.clone(),
                start: 0,
                end,
                source: CandidateSource::JianpinDict,
                flags: WordFlags::COMMON,
                evidence,
                comment: None,
                steps: smallvec::smallvec![PathStep {
                    start: 0,
                    end,
                    word: p.text.clone(),
                    pinyin: p.pinyin.clone(),
                    kind: EdgeKind::Abbrev,
                    freq: 1
                }],
            },
        );
    }
    if literal {
        out.retain(|c| c.source != CandidateSource::English || c.text != key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dialog_phrases_have_complete_readings() {
        let table = tj_core::SyllableTable::global();
        for row in DIALOG
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            assert_eq!(row.split('\t').count(), 2);
            for item in row.split(['\t', '/']).filter(|s| !s.is_empty()) {
                let (text, py) = item.split_once(' ').unwrap();
                assert_eq!(
                    text.chars().count(),
                    py.split_whitespace().count(),
                    "{text}"
                );
                assert!(
                    py.split_whitespace().all(|s| table.is_normal_syllable(s)),
                    "{py}"
                );
            }
        }
        for (k, p) in phrases() {
            if let Some(p) = p {
                assert_eq!(table.initials_of(&p.pinyin), *k);
                assert!((3..=8).contains(&k.len()));
            }
        }
    }
}
