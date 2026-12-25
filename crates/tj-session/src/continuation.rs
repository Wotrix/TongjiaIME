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

// 从已有的日常用词与通用高频续接词中补查确实和上文共同出现过的词，不生成任意字符组合。
const EXTRA_CONTINUATION_WORDS: &[&str] = &[
    "了吗", "好不好", "怎么样", "没问题", "可以吗", "行不行", "方便吗", "有空吗",
    "一起去", "看一下", "等一下", "聊一下", "试一下", "问一下", "查一下", "改一下",
    "发给你", "发给我", "发你了", "告诉你", "通知你", "联系我", "回复我", "叫我",
    "太好了", "挺好的", "还不错", "真不错", "辛苦了", "没关系", "不客气", "谢谢你",
    "不好意思", "顺便", "赶紧", "尽快", "直接", "马上", "已经", "刚才", "明天见",
    "路上小心", "早点休息", "注意安全", "注意身体", "保重", "开心", "顺利", "加油",
    "吃饭", "回家", "睡觉", "上班", "下班", "开会", "加班", "出差", "旅行", "散步",
    "咖啡", "奶茶", "午饭", "晚饭", "早饭", "夜宵", "周末", "今天", "明天", "晚上",
    "代码", "测试", "上线", "部署", "文档", "需求", "方案", "接口", "日志", "版本",
];

fn common_words(dict: &TjDict) -> &'static [String] {
    static WORDS: OnceLock<Vec<String>> = OnceLock::new();
    WORDS.get_or_init(|| {
        let mut seen = HashSet::with_capacity(1_800);
        let mut words = Vec::with_capacity(1_800);
        let mut push_word = |w: &str| {
            if (2..=4).contains(&w.chars().count())
                && w.chars().all(tj_core::is_common_han)
                && seen.insert(w.to_owned())
            {
                words.push(w.to_owned());
            }
        };
        for &(key, next) in assoc::ASSOC_TABLE {
            push_word(key);
            for &n in next {
                push_word(n);
            }
        }
        for &w in EXTRA_CONTINUATION_WORDS {
            push_word(w);
        }
        // 从主词典动态提取 Top-1,400 高频 2~3 字通用中文词，打破 80 词手工表局限，
        // 全部经 9500 万语料 `.gram` 实证共现与 8×448 PMI 精排双重把关。
        for w in dict.top_common_phrases(1_400) {
            push_word(&w);
        }
        words
    })
}

#[inline]
fn is_continuation_punct(s: &str) -> bool {
    matches!(s, "~" | "？" | "！" | "。")
}

/// 根据上文句末语法语气给出克制的句末标点候选（交由 8×448 与文字续写同台打分）。
fn context_punct_candidates(context: &str) -> &'static [&'static str] {
    let chars_len = context.chars().count();
    if chars_len < 3 {
        return &[];
    }
    let last = context.chars().last();
    let is_question = matches!(last, Some('吗' | '呢' | '嘛'))
        || ["怎么", "什么", "哪里", "哪儿", "几点", "多少", "是否", "能否", "能不能", "有没有", "好不好", "行不行", "可以吗", "方便吗", "有空吗", "了吗"]
            .iter()
            .any(|q| context.contains(q));
    if is_question {
        return &["？", "~"];
    }
    if matches!(last, Some('吧' | '呀' | '啊' | '啦' | '哦' | '哇')) {
        return &["~", "？", "！", "。"];
    }
    if chars_len >= 4 && matches!(last, Some('了' | '好' | '棒' | '赞' | '到' | '完')) {
        return &["！", "。", "~"];
    }
    if chars_len >= 5 {
        return &["。", "！", "？"];
    }
    &[]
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
        let base_static_count = words.len();
        let tail = last_n_chars(context, 2);
        // 静态表未命中时（任意自由中文句），按 4/3/2 字递进窗口用 9500 万语料 `.gram` 实证检索真实共现续写词；
        // 若静态表已有明确短语命中（如「晚上好」「请帮我」），保留其语义边界，不再拆尾凑数。
        if words.is_empty() {
            let mut key = String::with_capacity(28);
            let mut extra: Vec<(&str, f64)> = Vec::new();
            let mut extra_seen: HashSet<&str> = HashSet::new();
            for win in [4usize, 3, 2] {
                let evidence = last_n_chars(context, win);
                if evidence.chars().count() < 2
                    || !evidence.chars().all(tj_core::is_common_han)
                {
                    continue;
                }
                let win_bonus = (win as f64) * 0.6;
                key.clear();
                key.push_str(evidence);
                for word_s in common_words(&self.dict) {
                    let word = word_s.as_str();
                    if extra_seen.contains(word) {
                        continue;
                    }
                    key.truncate(evidence.len());
                    key.push_str(word);
                    if let Some(f) = self.lm.exact_log_count(&key) {
                        let min_f = if win >= 3 { 3.2 } else { 3.8 };
                        if f >= min_f && self.lm.has_collocation(evidence, word) {
                            extra_seen.insert(word);
                            extra.push((word, f + win_bonus));
                        }
                    }
                }
                if extra.len() >= 10 {
                    break;
                }
            }
            extra.sort_by(|a, b| b.1.total_cmp(&a.1));
            words.extend(extra.into_iter().take(10).map(|(word, _)| word.to_owned()));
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
                && (word.chars().any(tj_core::is_common_han) || is_continuation_punct(word))
                && !db.is_blocked("*", word)
                && !db.is_blocked(tail, word)
                && seen.insert(word.clone())
        });
        // 仅当静态短语表未自带完整问候标点时，按句末语法语气补入智能标点候选：
        // - 自由句（base_static_count == 0）只要有续写或明确问句/语气助词就补自然标点；
        // - 静态短语命中时仅在自带标点不足且末尾为语气助词时补齐，避免破坏「晚上好」等礼貌完整回复。
        let puncts = context_punct_candidates(context);
        let static_has_greeting_punct = base_static_count > 0
            && words.iter().all(|w| w.starts_with('，') || is_continuation_punct(w));
        let allow_punct_fill = !static_has_greeting_punct
            && ((base_static_count == 0
                && (!words.is_empty()
                    || matches!(
                        context.chars().last(),
                        Some('吧' | '呀' | '啊' | '啦' | '吗' | '呢' | '嘛')
                    )
                    || puncts.first() == Some(&"？")))
                || (words.len() < 5
                    && matches!(
                        context.chars().last(),
                        Some('吧' | '呀' | '啊' | '啦' | '吗' | '呢' | '嘛')
                    )));
        if allow_punct_fill {
            for &p in puncts {
                if !db.is_blocked("*", p) && seen.insert(p.to_owned()) {
                    words.push(p.to_owned());
                }
            }
        }
        drop(db);
        if !probe && self.config.enable_neural_rerank && words.len() > 1 {
            if let Some(model) = self.neural.as_ref() {
                let texts: Vec<_> = words.iter().map(String::as_str).collect();
                if let Some((scores, priors)) = model
                    .score_with_prior(context, &texts)
                    .filter(|(s, p)| {
                        s.len() == words.len()
                            && p.len() == words.len()
                            && s.iter().all(|v| v.is_finite())
                            && p.iter().all(|v| v.is_finite())
                    })
                {
                    // 条件概率 + 温和 PMI 净增益协同精排：
                    // 保留个人搭配与具体短语的位置先验，同时让 8×448 依据上下文语境自然提拔高契合短语与贴合标点。
                    let mut ranked: Vec<_> = words
                        .into_iter()
                        .enumerate()
                        .map(|(i, w)| {
                            let is_p = is_continuation_punct(&w);
                            let prior_decay = if i < base_static_count {
                                0.30 * i as f64
                            } else if is_p {
                                0.30 * base_static_count.min(4) as f64 + 0.12 * (i - base_static_count) as f64
                            } else {
                                0.30 * i as f64
                            };
                            let pmi = (scores[i] - priors[i]).clamp(-2.0, 3.0);
                            let s = if is_p {
                                scores[i].clamp(-4.5, -1.0)
                            } else {
                                scores[i].clamp(-8.0, -1.0) + 0.18 * pmi
                            };
                            (w, is_p, i >= base_static_count && !is_p && scores[i] < -6.2, s * 0.45 - prior_decay)
                        })
                        .collect();
                    ranked.sort_by(|a, b| b.3.total_cmp(&a.3));
                    // 标点克制护栏：非纯标点池下最多展示 2 个最贴合语气的标点（若静态短语表本就给了多标点如 喝咖啡吧 则放宽至 3 个）；
                    // 动态 .gram 召回词经 8×448 判为低语义连贯（<-6.2）时自动剔除（至少保留最优 2 项防空窗）。
                    let max_puncts = if base_static_count >= 5 { 3 } else { 2 };
                    let has_text = ranked.iter().any(|(_, is_p, low, _)| !*is_p && !*low);
                    let mut kept_puncts = 0usize;
                    let mut kept_total = 0usize;
                    words = ranked
                        .into_iter()
                        .filter(|(_, is_p, low_dynamic, _)| {
                            if *low_dynamic && kept_total >= 2 {
                                return false;
                            }
                            if !*is_p || !has_text {
                                kept_total += 1;
                                return true;
                            }
                            if kept_puncts < max_puncts {
                                kept_puncts += 1;
                                kept_total += 1;
                                true
                            } else {
                                false
                            }
                        })
                        .map(|(w, _, _, _)| w)
                        .collect();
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
