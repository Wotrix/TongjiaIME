//! 显式续词。保留原组词和候选，直到用户确认一个后缀。
use super::*;
use std::collections::HashSet;
use std::sync::OnceLock;

pub(super) struct Preview {
    original: Vec<Candidate>,
    index: usize,
}

impl Preview {
    pub(super) fn base_text(&self) -> &str {
        &self.original[self.index].text
    }
}

pub(super) fn options(words: Vec<String>, len: usize) -> Vec<Candidate> {
    words
        .into_iter()
        .map(|text| Candidate {
            text,
            start: 0,
            end: len as u16,
            source: CandidateSource::Special,
            flags: WordFlags::COMMON,
            steps: SmallVec::new(),
            evidence: PathEvidence::default(),
            comment: None,
        })
        .collect()
}

// 从已有的日常用词中补查确实和上文共同出现过的词，不生成任意字符组合。
fn common_words() -> &'static [&'static str] {
    static WORDS: OnceLock<Vec<&'static str>> = OnceLock::new();
    WORDS.get_or_init(|| {
        let mut words = Vec::new();
        for &(key, next) in assoc::ASSOC_TABLE {
            words.push(key);
            words.extend_from_slice(next);
        }
        words.retain(|w| {
            (2..=3).contains(&w.chars().count()) && w.chars().all(tj_core::is_common_han)
        });
        words.sort_unstable();
        words.dedup();
        words
    })
}

impl InputSession {
    pub fn is_continuing(&self) -> bool {
        self.continuation.is_some()
    }

    pub(super) fn continuation_words(&self, context: &str, probe: bool) -> Vec<String> {
        let text = context
            .rsplit(['。', '！', '？', '，', ',', '\n', '\r', '\t', ';', '；', '!', '?'])
            .next()
            .unwrap_or("");
        let context = last_n_chars(text, 24);
        if !context.chars().last().is_some_and(tj_core::is_common_han) {
            return vec![];
        }
        let simplified = if self.config.traditional_mode {
            tj_filter::s2t::global().to_simplified(context)
        } else {
            context.to_owned()
        };
        let context = simplified.as_str();
        let db = self.userdb();
        let mut words = assoc::continuation_candidates(context, &self.lm, &db, 16);
        let tail = last_n_chars(context, 2);
        // 只有缺少明确搭配时才回退。不能为凑数把「晚上好」切成「上好」。
        let evidence = last_n_chars(context, 4);
        if words.is_empty() && evidence.chars().count() >= 2
            && evidence.chars().all(tj_core::is_common_han)
        {
            let mut key = String::with_capacity(24);
            key.push_str(evidence);
            let mut extra = Vec::new();
            for &word in common_words() {
                key.truncate(evidence.len());
                key.push_str(word);
                if let Some(f) = self.lm.exact_log_count(&key) {
                    if f >= 4.0 && self.lm.has_collocation(evidence, word) {
                        extra.push((word, f));
                    }
                }
            }
            extra.sort_by(|a, b| b.1.total_cmp(&a.1));
            words.extend(extra.into_iter().take(8).map(|(word, _)| word.to_owned()));
        }
        // 独立的「上午」可以问好。带日期或其他前文时，优先补全日程。
        let in_schedule = context != tail && matches!(tail, "上午" | "下午" | "早上" | "晚上");
        let mut seen = HashSet::new();
        words.retain(|word| {
            !word.is_empty()
                && word.chars().count() <= 12
                && !(in_schedule && word == "好")
                && !context.ends_with(word)
                && !word.chars().any(|c| c.is_control() || c.is_whitespace())
                && (word.chars().any(tj_core::is_common_han)
                    || matches!(word.as_str(), "？" | "！"))
                && !db.is_blocked("*", word)
                && !db.is_blocked(tail, word)
                && seen.insert(word.clone())
        });
        drop(db);
        if !probe && self.config.enable_neural_rerank && words.len() > 1 {
            if let Some(model) = self.neural.as_ref() {
                let texts: Vec<_> = words.iter().map(String::as_str).collect();
                if let Some(scores) = model
                    .score_candidates(context, &texts)
                    .filter(|s| s.len() == words.len() && s.iter().all(|v| v.is_finite()))
                {
                    // 只在用户按 Tab 时打分，保留个人搭配和具体短语的先验顺序。
                    let mut ranked: Vec<_> = words
                        .into_iter()
                        .enumerate()
                        .map(|(i, w)| {
                            let prior = 0.32 * i as f64;
                            (w, scores[i].clamp(-8.0, -1.0) * 0.45 - prior)
                        })
                        .collect();
                    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
                    words = ranked.into_iter().map(|(w, _)| w).collect();
                }
            }
        }
        if self.config.traditional_mode {
            seen.clear();
            words = words
                .into_iter()
                .map(|w| tj_filter::s2t::to_traditional(&w))
                .filter(|w| seen.insert(w.clone()) && !self.userdb().is_blocked("*", w))
                .collect();
        }
        words.truncate(7);
        words
    }

    pub fn begin_continuation(&mut self, index: usize) -> bool {
        if !self.chinese_mode
            || self.is_reselecting()
            || self.is_continuing()
            || self.raw_input.is_empty()
            || self.cursor != self.raw_input.len()
        {
            return false;
        }
        let Some(base) = self.candidates.get(index) else {
            return false;
        };
        let len = self.raw_input.bytes().filter(|&b| b != b'\'').count();
        if !base.is_full_coverage(len)
            || matches!(
                base.source,
                CandidateSource::Special
                    | CandidateSource::EmojiOrSymbol
                    | CandidateSource::English
            )
            || tj_filter::vmode::parse_action_tag(base.comment.as_deref()).is_some()
            || !base.text.chars().last().is_some_and(tj_core::is_common_han)
        {
            return false;
        }
        let mut context = self.effective_context();
        context.push_str(&base.text);
        let words = self.continuation_words(&context, false);
        if words.is_empty() {
            return false;
        }
        let original = std::mem::replace(&mut self.candidates, options(words, len));
        self.continuation = Some(Preview { original, index });
        self.highlighted = 0;
        true
    }

    pub fn cancel_continuation(&mut self) -> Option<usize> {
        let preview = self.continuation.take()?;
        self.candidates = preview.original;
        self.highlighted = preview.index;
        Some(preview.index)
    }

    pub(super) fn choose_continuation(&mut self, idx: usize) -> KeyOutcome {
        let Some(suffix) = self.candidates.get(idx).map(|c| c.text.clone()) else {
            return KeyOutcome::Consumed;
        };
        let Some(base) = self.cancel_continuation() else {
            return KeyOutcome::Consumed;
        };
        // 仅原候选按输入编码学习，永远不将后缀混入原词的拼音。
        match self.select_candidate(base) {
            KeyOutcome::Commit(mut text) => {
                text.push_str(&suffix);
                self.record_and_reset_commit(&suffix);
                KeyOutcome::Commit(text)
            }
            other => other,
        }
    }
}
