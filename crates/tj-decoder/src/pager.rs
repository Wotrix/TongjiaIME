//! 流式动态分页拉取器（K 路归并大顶堆 + O(1) mmap 游标）。
use crate::has_ext_bg;
use rustc_hash::FxHashSet;
use smallvec::SmallVec;
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use tj_core::{
    Candidate, CandidateSource, EdgeKind, EngineConfig, PathEvidence, PathStep, SyllableId,
    SyllableTable, WordFlags,
};
use tj_dict::TjDict;
use tj_userdb::UserDb;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CharHeapItem {
    /// 阶段：0 优先于 1（如单字母 a 先出本音节精确字，再出 ai/an/ang/ao 前缀字）
    stage: u8,
    freq: u32,
    syl_id: u16,
    offset: u32,
}

impl Ord for CharHeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        // BinaryHeap 为大顶堆：stage 更小的更大（先出），同 stage 按 freq 降序，再按 syl_id/offset 确定性排序
        other
            .stage
            .cmp(&self.stage)
            .then_with(|| self.freq.cmp(&other.freq))
            .then_with(|| other.syl_id.cmp(&self.syl_id))
            .then_with(|| other.offset.cmp(&self.offset))
    }
}

impl PartialOrd for CharHeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// 流式动态分页拉取器（K 路归并大顶堆 + O(1) mmap 游标）：
/// - 初始化仅 O(K) 微秒级（K ≤ 35 个音节队首指针），绝不一次性扫描或分配 2000 个候选！
/// - 用户往下滑接近底部时调用 `next_batch(60)`，每次仅按需 O(batch) 拉取下一批严格按词频降序的候选。
pub struct CandidatePager {
    clean: String,
    input_len: usize,
    /// 已输出文本集合（跨批次严格去重；繁简原词同步记录）
    seen: FxHashSet<String>,
    /// 阶段 1a：精确全拼同音词游标 [cur, end)
    phrase_cur: usize,
    phrase_end: usize,
    /// 阶段 1b：简拼全覆盖词游标 [cur, end)
    jp_cur: usize,
    jp_end: usize,
    /// 阶段 2：K 路归并单字大顶堆（每条记录当前音节桶队首偏移，堆大小 ≤ 35）
    char_heap: BinaryHeap<CharHeapItem>,
    char_end: u16,
    char_kind: EdgeKind,
    next_score: f64,
    emitted_total: usize,
}

impl CandidatePager {
    pub fn empty() -> Self {
        Self {
            clean: String::new(),
            input_len: 0,
            seen: FxHashSet::default(),
            phrase_cur: 0,
            phrase_end: 0,
            jp_cur: 0,
            jp_end: 0,
            char_heap: BinaryHeap::new(),
            char_end: 0,
            char_kind: EdgeKind::Exact,
            next_score: -50.0,
            emitted_total: 0,
        }
    }

    /// 按需构造轻量游标（只读取各音节桶第 0 条记录放入堆中，零全量扫描！）
    pub fn new(
        raw_input: &str,
        existing: &[Candidate],
        dict: &TjDict,
        cfg: &EngineConfig,
    ) -> Self {
        let input = tj_lattice::NormalizedInput::parse(raw_input);
        let clean = input.clean.as_str();
        let n = clean.len();
        if n == 0
            || n >= 48
            || input.has_non_alpha
            || (cfg.enable_v_mode && raw_input.starts_with('v') && raw_input.len() >= 2)
            || input
                .raw_no_apos
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_uppercase())
        {
            return Self::empty();
        }

        let mut seen: FxHashSet<String> = FxHashSet::with_capacity_and_hasher(
            existing.len().max(64),
            Default::default(),
        );
        for c in existing {
            seen.insert(c.text.clone());
            // 繁体模式下 steps 保留原简体，同时加入原简体以防后续批次拉出同一简体词再转繁重复
            if c.steps.len() == 1 {
                seen.insert(c.steps[0].word.clone());
            }
        }

        let syl_tbl = SyllableTable::global();
        let is_exact_single_syl = syl_tbl.is_normal_syllable(clean);
        let next_score = existing
            .last()
            .map(|c| c.score())
            .unwrap_or(-30.0)
            - 1.0;

        let mut phrase_cur = 0usize;
        let mut phrase_end = 0usize;
        let mut jp_cur = 0usize;
        let mut jp_end = 0usize;

        if n >= 2 && !is_exact_single_syl {
            if syl_tbl.segment_min_syllables(clean).is_some() {
                if let Some((begin, count)) = dict.phrase_span(clean) {
                    phrase_cur = begin;
                    phrase_end = begin + count.min(360);
                }
            }
            if (2..=5).contains(&n) {
                if let Some((begin, count)) = dict.jianpin_span(clean) {
                    jp_cur = begin;
                    jp_end = begin + count.min(400);
                }
            }
        }

        let mut char_heap: BinaryHeap<CharHeapItem> = BinaryHeap::new();
        let mut char_end = n as u16;
        let mut char_kind = EdgeKind::Exact;

        let push_syl_heads = |sids: &[SyllableId], stage: u8, heap: &mut BinaryHeap<CharHeapItem>| {
            for &sid in sids {
                if let Some(hit) = dict.lookup_char_at(sid, 0) {
                    heap.push(CharHeapItem {
                        stage,
                        freq: hit.freq,
                        syl_id: sid.0,
                        offset: 0,
                    });
                }
            }
        };

        if is_exact_single_syl {
            if let Some(sid) = syl_tbl.lookup(clean) {
                push_syl_heads(&[sid], 0, &mut char_heap);
            }
            if n == 1 || existing.len() < 90 {
                let comps = syl_tbl.completions_for_prefix(clean);
                if !comps.is_empty() {
                    push_syl_heads(comps, 1, &mut char_heap);
                }
            }
            char_end = n as u16;
            char_kind = EdgeKind::Exact;
        } else if n <= 4 && !syl_tbl.completions_for_prefix(clean).is_empty() {
            let comps = syl_tbl.completions_for_prefix(clean);
            push_syl_heads(comps, 0, &mut char_heap);
            char_end = n as u16;
            char_kind = if n == 2 && matches!(clean, "zh" | "ch" | "sh") {
                EdgeKind::ZhChShAbbrev
            } else {
                EdgeKind::Abbrev
            };
        } else if n >= 2 {
            // 多拼音：优先取位置 0 最长合法首音节；无则取首声母（1 或 2 字节）
            let mut best_first: Option<(usize, SyllableId)> = None;
            let max_end = n.min(6);
            for end in (1..=max_end).rev() {
                if input.crosses_soft_boundary(0, end) {
                    continue;
                }
                let piece = &clean[..end];
                if syl_tbl.is_normal_syllable(piece) {
                    if let Some(sid) =
                        syl_tbl.lookup(tj_core::syllable::canonicalize_syllable(piece))
                    {
                        best_first = Some((end, sid));
                        break;
                    }
                }
            }
            if let Some((end, sid)) = best_first {
                push_syl_heads(&[sid], 0, &mut char_heap);
                char_end = end as u16;
                char_kind = EdgeKind::Exact;
            } else {
                let first_len = existing
                    .first()
                    .and_then(|c| c.steps.first())
                    .map(|s| s.end as usize)
                    .filter(|&e| e >= 1 && e < n && e <= 2)
                    .unwrap_or_else(|| {
                        if n > 2
                            && !input.crosses_soft_boundary(0, 2)
                            && matches!(&clean[..2], "zh" | "ch" | "sh")
                        {
                            2
                        } else {
                            1
                        }
                    });
                let first_prefix = &clean[..first_len];
                let comps = syl_tbl.completions_for_prefix(first_prefix);
                push_syl_heads(comps, 0, &mut char_heap);
                char_end = first_len as u16;
                char_kind = if first_len == 2 {
                    EdgeKind::ZhChShAbbrev
                } else {
                    EdgeKind::Abbrev
                };
            }
        }

        Self {
            clean: input.clean,
            input_len: n,
            seen,
            phrase_cur,
            phrase_end,
            jp_cur,
            jp_end,
            char_heap,
            char_end,
            char_kind,
            next_score,
            emitted_total: existing.len(),
        }
    }

    #[inline]
    pub fn has_more(&self) -> bool {
        self.emitted_total < 2400
            && (self.phrase_cur < self.phrase_end
                || self.jp_cur < self.jp_end
                || !self.char_heap.is_empty())
    }

    /// 动态按需拉取下一批 `batch_size` 个候选（O(batch_size * log K)，微秒级）
    pub fn next_batch(
        &mut self,
        dict: &TjDict,
        userdb: &UserDb,
        batch_size: usize,
    ) -> Vec<Candidate> {
        if batch_size == 0 || !self.has_more() {
            return Vec::new();
        }
        let mut batch = Vec::with_capacity(batch_size);

        // 1a) 剩余精确全拼同音词
        while batch.len() < batch_size && self.phrase_cur < self.phrase_end {
            let idx = self.phrase_cur;
            self.phrase_cur += 1;
            let Some(h) = dict.phrase_entry_at(idx) else {
                self.phrase_cur = self.phrase_end;
                break;
            };
            if has_ext_bg(h.word) || userdb.is_blocked(&self.clean, h.word) {
                continue;
            }
            if !self.seen.insert(h.word.to_string()) {
                continue;
            }
            let mut ev = PathEvidence::default();
            ev.lex_score = self.next_score;
            self.next_score -= 0.01;
            let mut steps = SmallVec::new();
            steps.push(PathStep {
                start: 0,
                end: self.input_len as u16,
                pinyin: self.clean.clone(),
                word: h.word.to_string(),
                kind: EdgeKind::Exact,
                freq: h.freq,
            });
            batch.push(Candidate {
                text: h.word.to_string(),
                start: 0,
                end: self.input_len as u16,
                steps,
                source: CandidateSource::Sentence,
                flags: h.flags,
                evidence: ev,
                comment: None,
            });
            self.emitted_total += 1;
        }

        // 1b) 剩余简拼词组
        while batch.len() < batch_size && self.jp_cur < self.jp_end {
            let idx = self.jp_cur;
            self.jp_cur += 1;
            let Some(h) = dict.jianpin_entry_at(idx) else {
                self.jp_cur = self.jp_end;
                break;
            };
            if has_ext_bg(h.word) || userdb.is_blocked(&self.clean, h.word) {
                continue;
            }
            if !self.seen.insert(h.word.to_string()) {
                continue;
            }
            let mut ev = PathEvidence::default();
            ev.lex_score = self.next_score;
            self.next_score -= 0.01;
            let mut steps = SmallVec::new();
            steps.push(PathStep {
                start: 0,
                end: self.input_len as u16,
                pinyin: h.pinyin.to_string(),
                word: h.word.to_string(),
                kind: EdgeKind::Abbrev,
                freq: h.freq,
            });
            batch.push(Candidate {
                text: h.word.to_string(),
                start: 0,
                end: self.input_len as u16,
                steps,
                source: CandidateSource::JianpinDict,
                flags: WordFlags::COMMON,
                evidence: ev,
                comment: None,
            });
            self.emitted_total += 1;
        }

        // 2) K 路归并流式单字拉取（严格按词频全局降序，每次只推进被弹出的那一路音节指针！）
        while batch.len() < batch_size && self.emitted_total < 2400 {
            let Some(item) = self.char_heap.pop() else {
                break;
            };
            let sid = SyllableId(item.syl_id);
            let next_off = item.offset as usize + 1;
            if let Some(next_hit) = dict.lookup_char_at(sid, next_off) {
                self.char_heap.push(CharHeapItem {
                    stage: item.stage,
                    freq: next_hit.freq,
                    syl_id: item.syl_id,
                    offset: next_off as u32,
                });
            }
            let Some(cur) = dict.lookup_char_at(sid, item.offset as usize) else {
                continue;
            };
            if has_ext_bg(cur.word) || userdb.is_blocked(&self.clean, cur.word) {
                continue;
            }
            if !self.seen.insert(cur.word.to_string()) {
                continue;
            }
            let mut ev = PathEvidence::default();
            ev.lex_score = self.next_score;
            self.next_score -= 0.01;
            let mut steps = SmallVec::new();
            let kind = if item.stage > 0 {
                EdgeKind::Abbrev
            } else {
                self.char_kind
            };
            steps.push(PathStep {
                start: 0,
                end: self.char_end,
                pinyin: sid.as_str().to_string(),
                word: cur.word.to_string(),
                kind,
                freq: cur.freq,
            });
            batch.push(Candidate {
                text: cur.word.to_string(),
                start: 0,
                end: self.char_end,
                steps,
                source: CandidateSource::SingleChar,
                flags: cur.flags,
                evidence: ev,
                comment: None,
            });
            self.emitted_total += 1;
        }

        batch
    }
}

