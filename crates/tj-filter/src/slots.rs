//! 处理会在基础排序之后出现的候选。用户指定的位置优先于自动插入的位置。
use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use tj_core::{Candidate, CandidateSource, EdgeKind, PathEvidence, PathStep, WordFlags};
use tj_userdb::UserDb;

use crate::{s2t, vmode};

/// 用借用的文字去重。先完成索引比较，再原地压缩，保留置顶项及其真实消费边界。
pub(super) fn deduplicate(items: &mut Vec<Candidate>) {
    if items.len() < 2 {
        return;
    }
    let mut first = FxHashMap::default();
    first.reserve(items.len());
    let mut duplicates = Vec::new();
    for (idx, c) in items.iter().enumerate() {
        let previous = first.entry(c.text.as_str()).or_insert(idx);
        if *previous != idx {
            if c.flags.contains(WordFlags::PINNED)
                && !items[*previous].flags.contains(WordFlags::PINNED)
            {
                duplicates.push(*previous);
                *previous = idx;
            } else {
                duplicates.push(idx);
            }
        }
    }
    if !duplicates.is_empty() {
        duplicates.sort_unstable();
        let mut remove = duplicates.into_iter().peekable();
        let mut index = 0;
        items.retain(|_| {
            let keep = remove.next_if_eq(&index).is_none();
            index += 1;
            keep
        });
    }
}

/// 仅移动已通过筛选的置顶候选。按原有置顶次序处理同一位置，后固定的词在前。
pub(super) fn restore_pins(
    items: &mut Vec<Candidate>,
    db: &UserDb,
    input: &str,
    traditional: bool,
) {
    let pins = db.pins_for(input);
    if pins.is_empty() {
        return;
    }
    if pins.iter().all(|(word, slot)| {
        items
            .get(*slot as usize)
            .is_some_and(|c| c.text == *word && c.flags.contains(WordFlags::PINNED))
    }) {
        return;
    }
    let mut selected = Vec::new();
    for (word, slot) in pins {
        let converted = if traditional && s2t::global().is_loaded() {
            Some(s2t::global().convert(word))
        } else {
            None
        };
        if let Some(idx) = items.iter().position(|c| {
            c.flags.contains(WordFlags::PINNED)
                && (c.text == *word || converted.as_ref() == Some(&c.text))
        }) {
            selected.push((*slot, items.remove(idx)));
        }
    }
    tj_ranker::CandidateRanker::place_pins(items, selected);
}

/// 自定义短语和常用语共用准入条件，屏蔽检查以变量展开后的实际文字为准。
pub(super) fn add_shortcuts(items: &mut Vec<Candidate>, db: &UserDb, input: &str) {
    let blocked = db.blocked_for(input);
    let insert = |items: &mut Vec<Candidate>, template: &str, slot: usize, label: &str| {
        let text = vmode::expand_macro_vars(template);
        if text.is_empty() || blocked.contains(&text) || items.iter().any(|c| c.text == text) {
            return false;
        }
        let end = input.len() as u16;
        let mut steps = SmallVec::new();
        steps.push(PathStep {
            start: 0,
            end,
            pinyin: input.to_owned(),
            word: text.clone(),
            kind: EdgeKind::Literal,
            freq: 1,
        });
        items.insert(
            slot.min(items.len()),
            Candidate {
                text,
                start: 0,
                end,
                steps,
                source: CandidateSource::Special,
                flags: WordFlags::USER,
                evidence: PathEvidence::default(),
                comment: Some(label.to_owned()),
            },
        );
        true
    };
    for (template, rank) in db.lookup_custom_macros(input) {
        let slot = if *rank >= 100 {
            0
        } else {
            rank.saturating_sub(1) as usize
        };
        insert(items, template, slot, "自定义");
    }
    // 中文触发词要取插入常用语之前的首选，不能让一个常用语触发另一个。
    let by_word = items
        .first()
        .filter(|c| !c.text.is_ascii())
        .map_or(&[][..], |c| db.lookup_snippet_triggers(&c.text));
    let by_input = if input.is_empty() {
        &[][..]
    } else {
        db.lookup_snippet_triggers(input)
    };
    for (mut slot, hits) in [(0, by_input), (1, by_word)] {
        for template in hits {
            if insert(items, template, slot, "常用语") {
                slot += 1;
            }
        }
    }
}

pub(super) fn add_personal(
    items: &mut Vec<Candidate>,
    db: &UserDb,
    raw: &str,
    clean: &str,
    end: u16,
) {
    let blocked = db.blocked_for(clean);
    let mut sem_inserted = 0usize;
    let mut pref_inserted = 0usize;
    let insert_entity = |items: &mut Vec<Candidate>,
                         count: &mut usize,
                         value: &str,
                         label: &str,
                         base_slot: usize,
                         limit: usize| {
        if *count >= limit || blocked.contains(value) || items.iter().any(|c| c.text == value) {
            return;
        }
        let pos = (base_slot + *count).min(items.len());
        items.insert(
            pos,
            Candidate {
                text: value.to_owned(),
                start: 0,
                end,
                steps: SmallVec::new(),
                source: CandidateSource::UserDict,
                flags: WordFlags::USER,
                evidence: PathEvidence::default(),
                comment: Some(label.to_owned()),
            },
        );
        *count += 1;
    };
    // 2 字母高频日常简拼克制治理：
    // - wz（网站/文章/我在/位置/文字）冲突极高，不自动弹出个人网址，保留全拼 wangzhi 召回；
    // - 其余 2 字母简拼（yx/dz/dh/kh/qq/ip）最多仅补 1 条且退至 #4（下标 3），不抢 #1~#3 核心中文词；
    // - 3 字母及以上明确语义词（sjh/sfz/wangzhi/youxiang/dizhi 等）与前缀匹配维持 #2 起最多 2 条。
    if clean != "wz" {
        let is_short_abbr = clean.len() <= 2;
        let sem_limit = if is_short_abbr { 1 } else { 2 };
        let base_slot = if is_short_abbr { 3 } else { 1 };
        for ent in db.lookup_personal_semantic(clean, sem_limit) {
            insert_entity(items, &mut sem_inserted, &ent.value, ent.kind.label(), base_slot, sem_limit);
        }
    }
    if raw.len() >= 3 && raw.bytes().any(|b| b.is_ascii_alphabetic()) {
        // 若输入本身是合法纯小写拼音音节/词（如 wang/zhang/chen/liu），不让邮箱前缀抢占 #2 核心中文位，
        // 温和退让至 #4（下标 3，最多 1 条）；非完整拼音（如 wot/138/wotrix@）保持 #2 快速直出。
        let is_valid_pinyin_word = raw.bytes().all(|b| b.is_ascii_lowercase())
            && tj_core::SyllableTable::global()
                .segment_min_syllables(raw)
                .is_some();
        let (raw_base, limit) = if is_valid_pinyin_word { (3, 1) } else { (1, 2) };
        let base_slot = if raw_base == 1 {
            raw_base + sem_inserted
        } else {
            raw_base
        };
        for ent in db.lookup_personal_prefix(raw, limit) {
            insert_entity(items, &mut pref_inserted, &ent.value, ent.kind.label(), base_slot, limit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tj_userdb::PersonalEntityKind;

    #[test]
    fn semantic_personal_entries_do_not_starve_prefix_entries() {
        let mut db = UserDb::in_memory();
        db.add_personal_entity(PersonalEntityKind::Email, "work@example.com");
        db.add_personal_entity(PersonalEntityKind::Email, "alt@example.com");
        db.add_personal_entity(PersonalEntityKind::Email, "youxiang_prefix@example.com");

        let mut items: Vec<Candidate> = ["优秀", "游戏", "有效", "邮箱"]
            .into_iter()
            .map(|w| Candidate {
                text: w.into(),
                start: 0,
                end: 8,
                steps: SmallVec::new(),
                source: CandidateSource::Sentence,
                flags: WordFlags::COMMON,
                evidence: PathEvidence::default(),
                comment: None,
            })
            .collect();

        add_personal(&mut items, &db, "youxiang", "youxiang", 8);
        let texts: Vec<&str> = items.iter().map(|c| c.text.as_str()).collect();
        assert!(
            texts.contains(&"work@example.com") && texts.contains(&"alt@example.com"),
            "semantic 个人实体应正常插入: {texts:?}"
        );
        assert!(
            texts.contains(&"youxiang_prefix@example.com"),
            "semantic 插满 2 条后不得饿死 prefix 个人实体: {texts:?}"
        );
    }
}
