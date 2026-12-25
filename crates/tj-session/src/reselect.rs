//! 上屏重选。候选只在会话内保留，预览阶段不改宿主文字、不学习。
use super::*;
use std::time::{Duration, Instant};

pub(super) struct LastChoice {
    created: Instant,
    expected: String,
    raw: String,
    before: String,
    options: Vec<Candidate>,
    deferred: bool,
    append: bool,
    // 仅直通拼音按 Tab 时，原范围还是字母，选中后需要连同译出的前半句写入。
    converted: Option<String>,
    preview: bool,
    pending: Option<usize>,
}

impl InputSession {
    pub(super) fn remember_choices(&mut self, expected: &str, len: usize) -> Option<LastChoice> {
        if self.raw_input.is_empty()
            || self.raw_input.len() > 64
            || expected.encode_utf16().count() > 64
            || !expected
                .chars()
                .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
        {
            return None;
        }
        let mut options = std::mem::take(&mut self.candidates);
        options.retain(|c| {
            c.is_full_coverage(len)
                && !c.steps.is_empty()
                && c.text
                    .chars()
                    .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
                && !matches!(
                    c.source,
                    CandidateSource::Special | CandidateSource::EmojiOrSymbol
                )
        });
        if options.len() < 2 || !options.iter().any(|c| c.text == expected) {
            return None;
        }
        options.truncate(16);
        Some(LastChoice {
            created: Instant::now(),
            expected: expected.to_owned(),
            raw: std::mem::take(&mut self.raw_input),
            before: self.context_before.clone(),
            options,
            deferred: false,
            append: false,
            converted: None,
            preview: false,
            pending: None,
        })
    }

    pub fn pending_reselect_original(&self) -> Option<String> {
        let r = self.last_choice.as_ref()?;
        r.pending.map(|_| r.expected.clone())
    }

    pub fn is_reselecting(&self) -> bool {
        self.last_choice.as_ref().is_some_and(|r| r.preview)
    }

    // 复用重选的范围校验和写入确认。后缀不参与原词的撤销、学习与编码。
    pub fn continue_after_commit(&mut self, expected: &str, probe: bool) -> bool {
        if self.is_composing() || self.app_domain == AppDomain::Code || expected.is_empty()
            || expected.encode_utf16().count() > 64 || self.context_before.is_empty()
        { return false }
        let logical = if self.config.traditional_mode {
            tj_filter::s2t::global().to_simplified(expected)
        } else { expected.to_owned() };
        if !self.context_before.ends_with(&logical)
            && !self.context_before.ends_with(expected)
            && !logical.ends_with(&self.context_before)
        { return false }
        self.open_suffix_preview(expected, self.context_before.clone(), None, probe)
    }

    /// 无候选高亮、无刚提交标记时，直接依据光标前已有中文触发纯追加续词/标点预览。
    pub fn continue_at_cursor(&mut self, context_before: &str, force_in_code: bool, probe: bool) -> bool {
        if !self.chinese_mode
            || self.is_composing()
            || (!force_in_code && self.app_domain == AppDomain::Code)
        {
            return false;
        }
        // 微信/QQ/Electron/终端等不支持 TSF GetText 回读的宿主中，显式 Alt+/（force_in_code）
        // 传入空串时自动回退使用本会话最近上屏维护的 `self.context_before`。
        let source_ctx = if context_before.is_empty() && force_in_code {
            self.context_before.as_str()
        } else {
            context_before
        };
        let cleaned = Self::sanitize_context_before(source_ctx);
        if !cleaned.chars().last().is_some_and(tj_core::is_common_han) {
            return false;
        }
        self.open_suffix_preview("", cleaned, None, probe)
    }

    // 仅对完整、无错拼的中文词串开放。网址、英文原词、路径和编辑器 Tab 均不参与。
    pub fn continue_typed(&mut self, raw: &str, before: &str, probe: bool) -> bool {
        if self.is_composing() || self.app_domain == AppDomain::Code
            || self.config.shuangpin != tj_core::ShuangpinScheme::Full
            || !(4..=40).contains(&raw.len()) || !raw.bytes().all(|b| b.is_ascii_lowercase())
            || self.has_exact_english_word(raw)
            || before.ends_with(|c: char| c.is_ascii_alphanumeric()
                || matches!(c,'.'|'/'|'\\'|'@'|'_'|'-'|':'))
        { return false }
        let mut context = Self::sanitize_context_before(before);
        let list = self.query_once(raw, &context);
        let Some(top) = list.first() else { return false };
        if !top.is_full_coverage(raw.len()) || top.steps.is_empty()
            || !top.steps.iter().all(|s| s.kind == tj_core::EdgeKind::Exact)
            || !top.text.chars().all(tj_core::is_common_han) || top.text.chars().count() < 2
            || top.source == CandidateSource::Special
        { return false }
        context.push_str(&top.text);
        self.open_suffix_preview(raw, context, Some(top.text.clone()), probe)
    }

    fn open_suffix_preview(&mut self, expected: &str, before: String, converted: Option<String>, probe: bool) -> bool {
        let words = self.continuation_words(&before, probe);
        if words.is_empty() || probe { return !words.is_empty() }
        // 已上屏的中文不进入原始拼音字段，避免按字节拆分多字节汉字。
        self.raw_input = if converted.is_some() { expected.to_owned() } else { String::new() };
        self.cursor = self.raw_input.len();
        self.candidates = continuation::options(words, self.cursor);
        self.highlighted = 0;
        self.last_choice = Some(LastChoice {
            created: Instant::now(), expected: expected.to_owned(), raw: String::new(),
            before, options: self.candidates.clone(), deferred: false, append: true, converted,
            preview: true, pending: None,
        });
        true
    }

    pub fn is_typed_continuation(&self) -> bool {
        self.last_choice.as_ref().is_some_and(|r| r.preview && r.converted.is_some())
    }

    pub(super) fn suffix_base(&self) -> Option<&str> {
        let r = self.last_choice.as_ref().filter(|r| r.preview && r.append)?;
        let base = r.converted.as_deref().unwrap_or(&r.expected);
        if base.is_empty() {
            Some(last_n_chars(&r.before, 8))
        } else {
            Some(base)
        }
    }

    pub fn begin_reselect(&mut self, deferred: bool) -> Option<String> {
        if self.is_composing() {
            return None;
        }
        if deferred {
            let d = &self.deferred;
            if !d.is_active() || d.candidates.len() < 2 {
                return None;
            }
            let expected = d.candidates.get(d.current_idx)?.clone();
            let options = d
                .candidates
                .iter()
                .take(16)
                .map(|text| Candidate {
                    text: text.clone(),
                    start: 0,
                    end: d.original.len() as u16,
                    source: CandidateSource::Sentence,
                    flags: WordFlags::COMMON,
                    steps: SmallVec::new(),
                    evidence: PathEvidence::default(),
                    comment: None,
                })
                .collect();
            self.last_choice = Some(LastChoice {
                created: Instant::now(),
                expected,
                raw: d.original.clone(),
                before: d.previous_context.clone(),
                options,
                deferred: true,
                append: false,
                converted: None,
                preview: false,
                pending: None,
            });
        }
        let r = self.last_choice.as_mut()?;
        if r.created.elapsed() >= Duration::from_secs(10)
            || r.deferred != deferred
            || r.pending.is_some()
        {
            self.last_choice = None;
            return None;
        }
        r.preview = true;
        self.raw_input = r.raw.clone();
        self.cursor = self.raw_input.len();
        self.candidates = r.options.clone();
        self.highlighted = 0;
        Some(r.expected.clone())
    }

    pub(super) fn stage_reselect(&mut self, idx: usize) -> KeyOutcome {
        let Some(r) = self.last_choice.as_mut() else {
            return KeyOutcome::Consumed;
        };
        let Some(c) = r.options.get(idx) else {
            return KeyOutcome::Consumed;
        };
        let text = if r.append {
            format!("{}{}", r.converted.as_ref().unwrap_or(&r.expected), c.text)
        } else { c.text.clone() };
        r.preview = false;
        r.pending = Some(idx);
        self.clear_composition();
        KeyOutcome::Commit(text)
    }

    pub fn discard_reselect(&mut self) {
        if self.is_reselecting() {
            self.clear_composition();
        }
        self.last_choice = None;
    }

    /// 只在 TSF 已同步核对、写入后调用。原选择未改变时不重复学习。
    pub fn confirm_reselect(&mut self) -> bool {
        if self.is_composing() {
            return false;
        }
        let Some(r) = self.last_choice.take() else {
            return false;
        };
        let Some(idx) = r.pending else { return false };
        let text = &r.options[idx].text;
        if r.append {
            self.deferred.clear();
            self.context_before = r.before;
            self.record_and_reset_commit(text);
            return false;
        }
        if text == &r.expected {
            return false;
        }
        if r.deferred {
            self.deferred.current_idx = idx;
            self.context_before = last_n_chars(&format!("{}{text}", r.before), 16).to_owned();
            self.last_committed_char = text.chars().last();
            return false;
        }
        // 通过提交 ID 验证共享词库没有被另一窗口更新。
        if let Some(id) = self.undo_commit_id.take() {
            let mut db = self.write_userdb();
            if db.last_commit_id() == Some(id) {
                db.revert_last_commit();
            }
        }
        self.pair_commit_id = None;
        self.context_before = r.before;
        self.last_committed_char = self.context_before.chars().last();
        self.raw_input = r.raw;
        self.candidates = r.options;
        self.cursor = self.raw_input.len();
        let _ = self.select_candidate(idx);
        true
    }
}
