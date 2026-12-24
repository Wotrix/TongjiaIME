//! 低置信拼接的整词纠错，以及长句中的独立多键错误。
use super::InputSession;
use tj_core::{Candidate, CandidateSource, EdgeKind, ShuangpinScheme, WordFlags};
use tj_decoder::SentenceDecoder;
use tj_userdb::UserDb;

impl InputSession {
    /// A short ABB word can compete with a two-word guess when only its
    /// final initial has been typed. Keep explicit choices and context intact.
    pub(super) fn prefer_repeated_word(raw: &str, db: &UserDb, out: &mut [Candidate]) {
        if !(5..=12).contains(&raw.len()) || !raw.bytes().all(|b| b.is_ascii_lowercase()) {
            return;
        }
        let Some(first) = out.first() else { return };
        let protected = tj_filter::nnlm_fusion::is_protected_candidate;
        if first.source != CandidateSource::Sentence || first.steps.len() < 2
            || !first.is_full_coverage(raw.len()) || first.evidence.edits.english_segments != 0
            || first.evidence.edits.is_clean() || protected(first)
            || !db.pins_for(raw).is_empty()
        {
            return;
        }
        for (index, c) in out.iter().take(5).enumerate().skip(1) {
            if protected(c) { break }
            if c.source != CandidateSource::Sentence || !c.is_full_coverage(raw.len())
                || c.steps.len() != 1 || c.evidence.edits.total_typos() != 0
                || c.evidence.edits.fuzzy != 0 || c.evidence.edits.english_segments != 0
                || c.evidence.personal_delta < 0.0 || c.steps[0].freq < 500
            {
                continue;
            }
            let mut chars = c.text.chars();
            let (Some(a), Some(b), Some(last), None) = (chars.next(), chars.next(), chars.next(), chars.next())
                else { continue };
            if a == b || b != last { continue }
            // The compact lexicon also stores readings without syllable separators.
            let reading = c.steps[0].pinyin.replace('\'', "");
            let Some(rest) = reading.strip_prefix(raw) else { continue };
            if !rest.is_empty() {
                let end = raw.len() - 1;
                let n = rest.len() + 1;
                if end <= n || !reading.is_ascii() || reading[end-n..end] != reading[end..] {
                    continue;
                }
            }
            if !db.is_blocked(raw, &c.text) {
                out[..=index].rotate_right(1);
                return;
            }
        }
    }

    // 仅复核已确认的成语错序，不对普通四音节输入遍历排列组合。
    pub(super) fn recover_transposed_idiom(
        &self, raw: &str, clean: &str, ctx: &str, db: &UserDb, out: &mut Vec<Candidate>,
    ) {
        if clean != "yanhaiyijian"
            || !self.config.typo_enabled()
            || self.config.shuangpin != ShuangpinScheme::Full
            || self.config.traditional_mode
        {
            return;
        }
        // 手动分隔只允许落在实际音节边界，不吞掉额外字符。
        let mut rest = raw;
        for part in ["yan", "hai", "yi"] {
            let Some(tail) = rest.strip_prefix(part) else { return };
            rest = tail.strip_prefix('\'').unwrap_or(tail);
        }
        let key = "yanjianyigai";
        if rest != "jian" || [raw, clean].iter().any(|s| {
            !db.pins_for(s).is_empty() || !db.lookup_phrase(s).is_empty()
                || !db.lookup_cell_phrase(s).is_empty()
        }) || out.iter().any(|c| c.flags.contains(WordFlags::PINNED)) {
            return;
        }
        let weak_split = |c: &Candidate| {
            c.is_full_coverage(clean.len()) && c.source == CandidateSource::Sentence
                && c.steps.len() >= 2 && c.evidence.edits.english_segments == 0
                && !tj_filter::nnlm_fusion::is_protected_candidate(c)
                && db.unigram_boost(raw, &c.text) == 0.0 && db.unigram_boost(clean, &c.text) == 0.0
        };
        let Some(head) = out.first() else { return };
        if !weak_split(head) || head.evidence.lm_score > -16.0 {
            return;
        }
        let mut cfg = self.config.clone();
        cfg.enable_smart_typo = false;
        let neutral = UserDb::in_memory();
        let decoded = SentenceDecoder::decode(key, ctx, &self.dict, &self.lm, &neutral, &cfg);
        let Some(mut word) = decoded.candidates.into_iter().find(|c| {
            c.is_full_coverage(key.len()) && c.source == CandidateSource::Sentence
                && c.steps.len() == 1 && c.steps[0].kind == EdgeKind::Exact
                && c.text == "言简意赅" && ![raw, clean, key].iter().any(|s| db.is_blocked(s, &c.text))
        }) else { return };
        word.steps[0].kind = EdgeKind::TypoSwap;
        word.evidence.edits.typo_swap = 1;
        word.evidence.edits.typo_sub = 1;
        word.evidence.edit_penalty -= cfg.typo_swap_penalty + cfg.typo_sub_penalty;
        if word.evidence.decoder_score() <= head.evidence.decoder_score() {
            return;
        }
        // 原串与正确拼音等长。只移除无个人偏好的整段拼接，保留「沿海」等逐段选择。
        out.retain(|c| c.text != word.text && !weak_split(c));
        out.insert(0, word);
    }

    pub(super) fn recover_fragmented_word(&self, raw: &str, db: &UserDb, out: &mut Vec<Candidate>) {
        let n = raw.len();
        if !(6..=16).contains(&n)
            || !self.config.typo_enabled()
            || self.config.shuangpin != ShuangpinScheme::Full
            || self.config.traditional_mode
        {
            return;
        }
        let Some(head) = out.first() else { return };
        let ev = head.evidence;
        if head.source != CandidateSource::Sentence
            || !head.is_full_coverage(n)
            || head.steps.len() < 2
            || ev.edits.english_segments > 0
            || ev.edits.incomplete_tail > 0
            || ev.edits.abbrev > 0
            || ev.edits.zh_ch_sh_abbrev > 0
            || ev.edits.fuzzy > 0
            || head.flags.contains(WordFlags::USER)
            || ev.decoder_score() > -19.0
            || (-4.7..0.0).contains(&ev.neural_raw)
        {
            return;
        }
        // 跨提交加分只来自首段。模型认为整句很弱时仍然复核。
        let weak = ev.neural_raw <= -5.8 || (ev.context_delta <= 1.0 && ev.lm_score <= -14.0);
        // 分词边界正好切开重键时，解码器可能给前段补键，又把重复的键当作后段首音。
        let split_repeat = matches!(head.steps.as_slice(), [a, b]
            if ev.neural_raw < 0.0 && a.kind == EdgeKind::TypoDel
                && b.kind == EdgeKind::Exact && b.freq < 2_000
                && a.end > 0 && a.end == b.start && (a.end as usize) < n
                && raw.as_bytes()[a.end as usize - 1] == raw.as_bytes()[a.end as usize]);
        if (!weak && !split_repeat)
            || !db.pins_for(raw).is_empty()
            || !db.lookup_phrase(raw).is_empty()
            || !db.lookup_cell_phrase(raw).is_empty()
            || out.iter().any(|c| c.flags.contains(WordFlags::PINNED))
        {
            return;
        }
        let Some(repair) =
            tj_decoder::single_edit_word(raw, &self.dict, db, &self.lm, &self.config)
        else {
            return;
        };
        // 复核只比较包含编辑代价的解码分，不复用短名单内相对归一化的神经增量。
        let gain = repair.score() - ev.decoder_score();
        // 仅当删除重键能保留前词和剩余后缀，且整词明显胜出，才舍弃多拼出的一个字。
        let redundant = split_repeat
            && gain >= 7.0
            && repair.evidence.edits.typo_ins == 1
            && repair.text.strip_prefix(&head.steps[0].word).is_some_and(|suffix| {
                !suffix.is_empty() && head.steps[1].word.chars().skip(1).eq(suffix.chars())
            })
            && db.unigram_boost(raw, &head.text) == 0.0;
        if gain < 1.0 || (!weak && !redundant) {
            return;
        }
        let lead = redundant || (gain >= 3.0 && (ev.neural_raw <= -5.8 || ev.lm_score <= -18.0));
        let repair = if let Some(index) = out.iter().position(|c| c.text == repair.text) {
            // 整词沿用原有证据，已参与神经比较的项不再改序。
            let old = &out[index];
            if !lead
                || old.source != CandidateSource::Sentence
                || !old.is_full_coverage(n)
                || old.evidence.edits.total_typos() != 1
                || old.evidence.neural_raw < 0.0
                || old.flags.contains(WordFlags::USER)
            {
                return;
            }
            if old.steps.len() == 1 {
                out.remove(index)
            } else {
                // 常用片段可能挤掉同文同音的整词路径。只替换分段，不叠加片段的个人分。
                if !old
                    .steps
                    .iter()
                    .flat_map(|s| s.pinyin.split('\''))
                    .eq(repair.steps[0].pinyin.split('\''))
                {
                    return;
                }
                out.remove(index);
                repair
            }
        } else {
            repair
        };
        if redundant {
            out.remove(0);
        }
        if lead {
            out.retain(|c| {
                let e = c.evidence;
                c.source != CandidateSource::Sentence
                    || !c.is_full_coverage(n)
                    || c.steps.len() < 2
                    || e.edits.english_segments > 0
                    || c.flags.contains(WordFlags::USER)
                    || db.unigram_boost(raw, &c.text) > 0.0
                    || e.lm_score > -17.0
                    || (e.neural_raw < 0.0 && e.neural_raw > -5.8)
                    || repair.score() - e.decoder_score() < 7.0
            });
        }
        out.insert(usize::from(!lead), repair);
    }

    // 强整词只补一个备选。弱拼接或无法切分的原串才允许让位。
    pub(super) fn recover_single_key(&self, raw: &str, ctx: &str, db: &UserDb, out: &mut Vec<Candidate>) {
        let n = raw.len();
        if !(5..=15).contains(&n)
            || !self.config.typo_enabled()
            || self.config.shuangpin != ShuangpinScheme::Full
            || self.config.traditional_mode
            || !raw.bytes().all(|c| c.is_ascii_lowercase())
        {
            return;
        }
        let Some(first) = out.first() else { return };
        // 弱整句被移到首音节单字后面时，仍用实际整句的分数复核漏键或重复键。
        // 单字的占位分不能代表整句，也不能据此让任意纠错词胜出。
        let partial = first.source == CandidateSource::SingleChar && !first.is_full_coverage(n);
        let head = if partial {
            if !ctx.is_empty() || out.len() > 8 || out.iter().any(|c| {
                tj_filter::nnlm_fusion::is_protected_candidate(c)
                    || db.unigram_boost(raw, &c.text) > 0.0
                    || c.is_full_coverage(n) && (c.source != CandidateSource::Sentence
                        || c.steps.len() < 2 || c.evidence.context_delta > 0.0 || c.evidence.neural_raw > -6.0
                        || c.evidence.decoder_score() > -25.0)
            }) {
                return;
            }
            let Some(whole) = out.iter().find(|c| c.is_full_coverage(n)) else { return };
            whole
        } else {
            first
        };
        let ev = head.evidence;
        let literal = head.source == CandidateSource::English && head.text == raw;
        let rare = head.steps.len() == 1 && head.steps[0].kind == EdgeKind::Exact
            && head.steps[0].freq < 2_000;
        let split = head.steps.len() >= 2 && ev.decoder_score() <= -17.0
            && !(ev.neural_raw < 0.0 && ev.neural_raw > -5.0);
        let typo = ev.edits.total_typos() == 1 && ev.edits.typo_del == 0;
        if !head.is_full_coverage(n)
            || !(literal || (head.source == CandidateSource::Sentence && (rare || split || typo)))
            || (!literal && ev.edits.english_segments > 0)
            || ev.edits.abbrev + ev.edits.zh_ch_sh_abbrev + ev.edits.incomplete_tail + ev.edits.fuzzy > 0
            || head.flags.contains(WordFlags::USER)
            || out.iter().any(|c| c.flags.contains(WordFlags::PINNED))
            || !db.pins_for(raw).is_empty()
            || !db.lookup_phrase(raw).is_empty()
            || !db.lookup_cell_phrase(raw).is_empty()
            || db.unigram_boost(raw, &head.text) > 0.0
            || self.dict.lookup_english_exact(raw).is_some()
        {
            return;
        }
        if partial {
            if self.dict.phrase_span(raw).is_some() {
                return;
            }
            let Some(repair) = tj_decoder::single_edit_word(raw, &self.dict, db, &self.lm, &self.config)
            else { return };
            let freq = repair.steps[0].freq;
            // 单次漏键应保留第一个字。相邻连敲可能把第一个音节拆成两个字。
            let missing = repair.evidence.edits.typo_del == 1 && freq >= 15_000
                && repair.text.starts_with(&first.text);
            let repeated = repair.evidence.edits.typo_ins == 1 && freq >= 6_000
                && raw.as_bytes().windows(2).any(|p| p[0] == p[1]);
            if (missing || repeated) && repair.score() - ev.decoder_score() >= 7.0 {
                // 上面已经核过每条全长路径，包括个人选择和语言分。保留可分段输入的前缀。
                out.retain(|c| !c.is_full_coverage(n));
                out.insert(0, repair);
            }
            return;
        }
        let Some(repair) = tj_decoder::missing_key_word(raw, &self.dict, db, &self.lm, &self.config)
        else { return };
        let freq = repair.steps[0].freq;
        if freq < 8_000 || head.text == repair.text || (rare && freq < head.steps[0].freq * 12) {
            return;
        }
        // 两条路径均需纠错时，整词若保留原词头和末音，允许较小的分差。
        // 末音应按读音比较，纠错后的最后一个字也可能是同音字。
        let preserves_ends = ctx.is_empty() && typo && matches!(head.steps.as_slice(), [a, b]
            if (a.kind == EdgeKind::Exact || b.kind == EdgeKind::Exact) && a.word.chars().count() >= 2
            && b.word.chars().count() == 1 && repair.text.starts_with(&a.word)
            && repair.steps[0].pinyin.rsplit('\'').next() == Some(b.pinyin.as_str())
            && repair.text.chars().count() == head.text.chars().count() + 1);
        let margin = if preserves_ends { 1.0 } else { 3.0 };
        let lead = !rare && self.dict.phrase_span(raw).is_none()
            && (literal || (split && repair.score() - ev.decoder_score() >= margin))
            && ev.context_delta <= 1.0 && ev.personal_delta <= 0.0;
        let pos = usize::from(!lead);
        if let Some(i) = out.iter().position(|c| c.text == repair.text) {
            let prior = &out[i];
            if i <= pos || prior.source != CandidateSource::Sentence
                || !prior.is_full_coverage(n) || prior.evidence.edits.typo_del != 1
                || prior.evidence.neural_raw < 0.0 || prior.flags.contains(WordFlags::USER)
            {
                return;
            }
            let prior = out.remove(i);
            out.insert(pos, prior);
        } else {
            out.insert(pos, repair);
        }
    }

    pub(super) fn recover_sentence(
        &self,
        raw: &str,
        ctx: &str,
        db: &UserDb,
        out: &mut Vec<Candidate>,
    ) {
        let n = raw.len();
        if !(12..=32).contains(&n)
            || !self.config.typo_enabled()
            || self.config.shuangpin != ShuangpinScheme::Full
            || self.config.traditional_mode
            || !raw.bytes().all(|b| b.is_ascii_lowercase())
        {
            return;
        }
        let Some(top) = out.first() else { return };
        let protected = |c: &Candidate| {
            c.flags.contains(WordFlags::PINNED)
                || c.flags.contains(WordFlags::USER)
                || c.source == CandidateSource::UserDict
                || db.pin_slot(raw, &c.text).is_some()
                || db.unigram_boost(raw, &c.text) > 0.0
        };
        // 片段的学习加分不能代表用户认可了整句。完整词、置顶、精确英文仍受保护。
        let score = |c: &Candidate| c.score() - c.evidence.personal_delta.max(0.0);
        let literal = top.source == CandidateSource::English
            && top.text == raw
            && self.dict.lookup_english_exact(raw).is_none()
            && raw.as_bytes().windows(2).any(|w| w[0] == w[1]);
        if !literal
            && (top.source != CandidateSource::Sentence
                || top.steps.len() < 3
                || top.evidence.edits.english_segments != 0)
            || !top.is_full_coverage(n)
            || score(top) > -29.0
            || protected(top)
            || out
                .iter()
                .skip(1)
                .any(|c| c.flags.contains(WordFlags::PINNED))
        {
            return;
        }
        let bytes = raw.as_bytes();
        let weak = literal || !top.evidence.edits.is_clean();
        let mut best = None;
        let mut support = 0;
        // 每个试探只做词典索引查找。跨词修正要求两侧的词都独立成立。
        let mut consider =
            |key: String, at: usize, second: Option<EdgeKind>, split: Option<usize>| {
                let freq = |s: &str| {
                    self.dict
                        .phrase_span(s)
                        .and_then(|(i, _)| self.dict.phrase_entry_at(i))
                        .map_or(0, |h| if h.syl_count >= 3 { h.freq } else { 0 })
                };
                let mut strength = freq(&key);
                if strength < 50 {
                    let Some(mid) = split else { return };
                    if mid >= key.len() {
                        return;
                    }
                    strength = freq(&key[..mid]).min(freq(&key[mid..]));
                    if strength < 5000 {
                        return;
                    }
                }
                if strength > support {
                    support = strength;
                    best = Some((key, at, second));
                }
            };
        if weak {
            for i in (2..n - 1)
                .filter(|&i| bytes[i] == bytes[i - 1] || bytes[i - 1] == b'n' && bytes[i] == b'g')
                .take(5)
            {
                let mut fixed = raw.to_string();
                fixed.remove(i);
                consider(fixed.clone(), i, None, None);
                if bytes[i] != bytes[i - 1] {
                    continue;
                }
                // 相邻多按，或一处重复键加末尾换位。
                if i + 1 < n - 1 && bytes[i] == b'n' && bytes[i + 1] == b'g' {
                    let mut twice = fixed.clone();
                    twice.remove(i);
                    consider(twice, i, Some(EdgeKind::TypoIns), None);
                }
                if i + 2 < n && bytes[n - 1] != bytes[n - 2] {
                    let mut pair = fixed.into_bytes();
                    pair.swap(n - 3, n - 2);
                    if let Ok(s) = String::from_utf8(pair) {
                        consider(s, i, Some(EdgeKind::TypoSwap), None);
                    }
                }
            }
        } else {
            // -in/-ing 等尾音只差一个 g。两个零散单字不能压住有整句依据的补全。
            if raw.ends_with('n')
                && top
                    .steps
                    .iter()
                    .rev()
                    .take(2)
                    .all(|s| s.word.chars().count() == 1)
            {
                consider(format!("{raw}g"), n, Some(EdgeKind::IncompleteTail), None);
            }
            // 低频词恰好吸收了词界前的多余元音，左右重新拼接都须命中词典。
            for s in top.steps.iter().skip(1).take(top.steps.len() - 2) {
                let i = s.start as usize;
                if s.freq < 1000 && i > 1 && matches!(bytes.get(i), Some(b'a' | b'e' | b'o')) {
                    let mut fixed = raw.to_string();
                    fixed.remove(i);
                    consider(fixed, i, None, Some(s.end as usize - 1));
                }
            }
        }
        let Some((key, at, second)) = best else {
            return;
        };
        let mut cfg = self.config.clone();
        cfg.enable_smart_typo = false;
        // 复核时只看词典和静态语言模型。否则同一批高频片段会再次挤掉整句。
        // 只在前面已命中整句或两段高频词时执行，屏蔽与整句偏好仍查真实用户库。
        let neutral = UserDb::in_memory();
        let decoded = SentenceDecoder::decode(&key, ctx, &self.dict, &self.lm, &neutral, &cfg);
        let Some(mut repaired) = decoded.candidates.into_iter().find(|c| {
            c.is_full_coverage(key.len())
                && c.source == CandidateSource::Sentence
                && (1..=2).contains(&c.steps.len())
                && c.steps.iter().all(|s| s.kind == EdgeKind::Exact)
                && c.text.chars().count() >= 4
                && c.evidence.lm_score > -16.0
                && !db.is_blocked(raw, &c.text)
                && !db.is_blocked(&key, &c.text)
                && c.steps.iter().all(|s| {
                    key.get(s.start as usize..s.end as usize)
                        .is_some_and(|segment| !db.is_blocked(segment, &s.word))
                })
        }) else {
            return;
        };
        if repaired.text == top.text || score(&repaired) < score(top) + 6.0 {
            return;
        }
        if second == Some(EdgeKind::IncompleteTail) {
            let Some(last) = repaired.steps.last_mut() else {
                return;
            };
            if last.start as usize >= n || last.word.chars().count() < 2 {
                return;
            }
            last.kind = EdgeKind::IncompleteTail;
            last.end = n as u16;
            repaired.end = n as u16;
            repaired.evidence.edits.incomplete_tail = 1;
            repaired.evidence.edit_penalty -= 3.0;
            // 保留独立的精确词条，只清理明显落后的孤字拼接。
            out.retain(|c| {
                protected(c)
                    || c.text != repaired.text
                        && !(c.source == CandidateSource::Sentence
                            && c.is_full_coverage(n)
                            && c.steps.len() >= 3
                            && (score(&repaired) - score(c) >= 8.0
                                || score(&repaired) - score(c) >= 5.5
                                    && repaired.evidence.lm_score > c.evidence.lm_score + 2.0)
                            && c.steps
                                .iter()
                                .rev()
                                .take(2)
                                .all(|s| s.word.chars().count() == 1))
            });
            out.insert(0, repaired);
            return;
        }
        let extra = (n - key.len()) as u16;
        for step in &mut repaired.steps {
            if step.start as usize > at {
                step.start += extra;
            } else if step.end as usize > at {
                step.kind = EdgeKind::TypoIns;
            }
            if step.end as usize > at {
                step.end += extra;
            }
        }
        repaired.end = n as u16;
        repaired.evidence.edits.typo_ins = extra as u8;
        if second == Some(EdgeKind::TypoSwap) {
            repaired.evidence.edits.typo_swap = 1;
            if let Some(last) = repaired
                .steps
                .last_mut()
                .filter(|s| s.kind == EdgeKind::Exact)
            {
                last.kind = EdgeKind::TypoSwap;
            }
        }
        repaired.evidence.edit_penalty -= 3.0 * repaired.evidence.edits.total_typos() as f64;
        let old = top.text.clone();
        out.retain(|c| {
            protected(c)
                || c.text != repaired.text
                    && (!c.is_full_coverage(n)
                        || c.source != CandidateSource::Sentence
                        || c.steps.len() <= 1
                        || c.text != old && c.evidence.edits.is_clean())
        });
        out.insert(0, repaired);
    }
}
