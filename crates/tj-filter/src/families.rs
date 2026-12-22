//! 在同一份顺序表中依次筛选语气词、同音尾字与相同读法，保留翻页顺序。
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use tj_core::{Candidate, CandidateSource};
use tj_lm::EOS_PARTICLES;
use tj_ranker::CandidateOrder;

fn reading(c: &Candidate) -> Cow<'_, str> {
    match c.steps.as_slice() {
        [step] => Cow::Borrowed(&step.pinyin),
        _ => Cow::Owned(c.reading_signature()),
    }
}

pub(super) fn group(items: &mut [Candidate], len: usize) {
    if items.len() <= 3 || len < 3 {
        return;
    }
    let mut order = CandidateOrder::new(items.len());
    let top = &items[0];
    if let Some((end, _)) = top.text.char_indices().next_back() {
        let (stem, particle) = top.text.split_at(end);
        if top.is_full_coverage(len) && EOS_PARTICLES.contains(&particle) {
            let target = reading(top);
            order.defer(|_, idx| {
                let c = &items[idx];
                idx != 0
                    && c.is_full_coverage(len)
                    && top.score() - c.score() >= 0.8
                    && c.text
                        .strip_prefix(stem)
                        .is_some_and(|tail| tail.chars().count() == 1)
                    && reading(c) == target
            });
        }
    }

    // 例如「背离呀 / 背离亚 / 背离压」只让前两项占据靠前位置。
    let mut tails = FxHashMap::default();
    order.defer(|_, idx| {
        let c = &items[idx];
        if !c.is_full_coverage(len) || c.source != CandidateSource::Sentence || c.steps.len() < 2 {
            return false;
        }
        let last = c.steps.last().unwrap();
        if last.word.chars().count() != 1 {
            return false;
        }
        let Some((end, _)) = c.text.char_indices().next_back() else {
            return false;
        };
        let stem = &c.text[..end];
        if stem.chars().nth(1).is_none() {
            return false;
        }
        let tail_key = if last.kind.is_abbrev() && !last.pinyin.is_empty() {
            &last.pinyin[..1]
        } else {
            last.pinyin.as_str()
        };
        let count = tails.entry((stem, tail_key)).or_insert(0usize);
        *count += 1;
        *count > 2
    });

    if items.len() > 4 && len >= 8 {
        let mut readings = FxHashMap::default();
        order.defer(|_, idx| {
            let c = &items[idx];
            if !c.is_full_coverage(len) || c.source != CandidateSource::Sentence {
                return false;
            }
            let count = readings.entry(reading(c)).or_insert(0usize);
            *count += 1;
            *count > 3
        });
    }
    order.apply(items);
}
