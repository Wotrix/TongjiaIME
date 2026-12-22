//! 只对入围路径做文本去重和尾串重组。最终整句使用独立的数量和分差限制。
use super::{fnv1a64, last_n_chars, ArenaNode, WordEdge};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cmp::Ordering;

/// 只有剪枝入围的路径才需要语言模型的最近 5 个字符。
/// 沿父指针逆向填充，最坏 5 个四字节字符。不在每个搜索节点保存一份尾串。
pub(super) struct CompactTail {
    buf: [u8; 20],
    start: usize,
}

impl CompactTail {
    fn collect(mut id: u32, arena: &[ArenaNode], graph: &[Vec<WordEdge>], ctx_tail: &str) -> Self {
        let mut out = Self {
            buf: [0; 20],
            start: 20,
        };
        let mut remaining = 5usize;
        while remaining > 0 {
            let node = &arena[id as usize];
            if node.parent == u32::MAX {
                break;
            }
            let edge = &graph[node.pos_start as usize][node.edge_idx as usize];
            let count = edge.word_chars as usize;
            let part = if count > remaining {
                last_n_chars(&edge.word, remaining)
            } else {
                &edge.word
            };
            out.start -= part.len();
            out.buf[out.start..out.start + part.len()].copy_from_slice(part.as_bytes());
            remaining = remaining.saturating_sub(count);
            id = node.parent;
        }
        // 跨提交上下文补足：当当前路径已以虚词/助词开头（如「的阶乘」），不强行把前文拼进静态 .gram 避免碎片偏置，
        // 仅在首步为实义字词且长度不足 5 字时由神经重排 128 字窗口统筹跨句语境。
        let _ = ctx_tail;
        out
    }

    #[inline]
    pub(super) fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[self.start..]).expect("tail contains whole UTF-8 characters")
    }
}

pub(super) struct BeamPruner {
    width: usize,
    ctx_counts: FxHashMap<(u64, u8), usize>,
    seen_text: FxHashSet<u64>,
    kept: Vec<(u32, CompactTail)>,
}

impl BeamPruner {
    pub(super) fn new(width: usize) -> Self {
        Self {
            width,
            ctx_counts: FxHashMap::with_capacity_and_hasher(width * 4, Default::default()),
            seen_text: FxHashSet::with_capacity_and_hasher(width * 4, Default::default()),
            kept: Vec::with_capacity(width),
        }
    }

    pub(super) fn select(
        &mut self,
        arena: &[ArenaNode],
        graph: &[Vec<WordEdge>],
        mut ids: Vec<u32>,
        ctx_tail: &str,
    ) -> &[(u32, CompactTail)] {
        let beam_width = self.width;
        let (ctx_counts, seen_text, kept) =
            (&mut self.ctx_counts, &mut self.seen_text, &mut self.kept);
        let has_ctx = !ctx_tail.is_empty();
        // O(K) 部分选择：当候选数远超 beam_width 时，先线性划分前 shortlist 再排序，大幅降低长句每步排序耗时；
        // 有中文上文时先把带显著正向语境搭配的零错路径提前保底，避免在部分选择阶段被纯内禀分截掉。
        let shortlist = (beam_width * 6).max(64);
        let mut ctx_rescue: Vec<u32> = Vec::new();
        if has_ctx {
            for &id in &ids {
                let node = &arena[id as usize];
                if node.evidence.edits.total_typos() == 0 && node.evidence.context_delta > 0.5 {
                    ctx_rescue.push(id);
                }
            }
            if ctx_rescue.len() > 8 {
                ctx_rescue.sort_by(|&a, &b| cmp_arena_node_with_ctx(&arena[a as usize], &arena[b as usize]));
                ctx_rescue.truncate(8);
            }
        }
        if ids.len() > shortlist {
            ids.select_nth_unstable_by(shortlist, |&a, &b| {
                cmp_arena_node(&arena[a as usize], &arena[b as usize])
            });
            ids.truncate(shortlist);
        }
        ids.sort_by(|&a, &b| cmp_arena_node(&arena[a as usize], &arena[b as usize]));
        kept.clear();
        ctx_counts.clear();
        seen_text.clear();

        // 合并窗口升级至 4 字（对齐 5-gram），长句同尾配额放宽至 3 防止前半句同音歧义路径被过早剪死
        let same_tail_cap = if beam_width >= 50 { 3 } else { 2 };
        let best_score = ids
            .first()
            .map(|&id| arena[id as usize].score)
            .unwrap_or(0.0);
        // 经典 Beam Score Threshold Pruning（严格基于纯内禀分，确保空/有上文下内禀候选池一致）：
        // 至少保留前 12 条候选后，落后当前位置主峰超过 22 分的僵尸路径直接截断。
        let min_keep_score = best_score - 22.0;
        for id in ids {
            if kept.len() >= beam_width {
                break;
            }
            let node = &arena[id as usize];
            if kept.len() >= 12 && node.score < min_keep_score {
                break;
            }
            if seen_text.contains(&node.text_hash) {
                continue;
            }
            let edit_tier = node.evidence.edits.total_typos().min(2);
            let tail = CompactTail::collect(id, arena, graph, ctx_tail);
            let tail4_hash = fnv1a64(last_n_chars(tail.as_str(), 4).as_bytes());
            let cnt = ctx_counts.entry((tail4_hash, edit_tier)).or_insert(0);
            if *cnt >= same_tail_cap {
                continue;
            }
            *cnt += 1;
            // 同尾配额截掉的路径还没有入选，不能阻止后面的语境补回。
            seen_text.insert(node.text_hash);
            kept.push((id, tail));
        }
        // 正向语境保底通道：不挤占内禀 beam_width 名额，仅补回被纯内禀截断的强语境零错路径（最多 4 条）。
        if !ctx_rescue.is_empty() {
            ctx_rescue.sort_by(|&a, &b| cmp_arena_node_with_ctx(&arena[a as usize], &arena[b as usize]));
            let mut rescued = 0usize;
            for id in ctx_rescue {
                if rescued >= 4 {
                    break;
                }
                let node = &arena[id as usize];
                if node.score + node.evidence.context_delta < min_keep_score {
                    continue;
                }
                if !seen_text.insert(node.text_hash) {
                    // 同一文本可能有整词和拆分两种读法。语境证据更强时复用原槽位。
                    if let Some((old, _)) = kept.iter_mut().find(|(old, _)| {
                        arena[*old as usize].text_hash == node.text_hash
                    }) {
                        let prev = &arena[*old as usize];
                        if prefer_context_path(node, prev) {
                            *old = id;
                        }
                    }
                    continue;
                }
                let tail = CompactTail::collect(id, arena, graph, ctx_tail);
                kept.push((id, tail));
                rescued += 1;
            }
        }
        kept
    }
}

pub(super) fn prune_final_ids(
    arena: &[ArenaNode],
    mut ids: Vec<u32>,
    limit: usize,
    score_margin: Option<(usize, f64)>,
    protect_context: bool,
) -> Vec<u32> {
    ids.sort_by(|&a, &b| cmp_arena_node(&arena[a as usize], &arena[b as usize]));
    let top_score = ids
        .first()
        .map(|&id| arena[id as usize].score)
        .unwrap_or(-20.0);
    // 例如前文「气」接 houbianhua，新增的「有变化」不能缩窄「候变化」
    // 的搜索窗口。单独保留有限条原拼音路径供后续上下文消歧，仍服从总上限。
    let keep_exact = protect_context
        && score_margin.is_some()
        && ids
            .first()
            .is_some_and(|&id| arena[id as usize].evidence.edits.total_typos() == 1);
    let is_clean_mixed = |node: &ArenaNode| {
        let e = &node.evidence.edits;
        e.english_segments > 0
            && e.total_typos() == 0
            && e.abbrev == 0
            && e.zh_ch_sh_abbrev == 0
    };
    let top_not_clean = ids
        .first()
        .is_some_and(|&id| !arena[id as usize].evidence.edits.is_clean());
    let mut exact_top = None;
    let mut seen: FxHashMap<u64, usize> = FxHashMap::default();
    let mut out = Vec::with_capacity(limit.min(ids.len()) + 6);
    let mut has_clean_mixed = false;
    let mut extra_mixed = 0usize;
    let mut replaced_path = false;
    let mixed_max_drop = score_margin.map_or(12.0, |(_, d)| d);
    let mut ctx_candidates: Vec<u32> = Vec::new();
    for &id in &ids {
        let node = &arena[id as usize];
        if protect_context
            && node.evidence.edits.total_typos() == 0
            && node.evidence.context_delta > 0.5
        {
            ctx_candidates.push(id);
        }
        // 同文本去重时，若先入围的是多步拆字路径（如「你+好」靠单字词频或绕过整词 skip_penalty 略高），
        // 而终态中存在同一文本的零编辑词典单步整词（「你好」，parent==0），用单步整词替换它，
        // 避免拆字路径篡位破坏 steps 结构、表情注入、神经特征与整词学习。
        if let Some(&slot) = seen.get(&node.text_hash) {
            let prev = &arena[out[slot] as usize];
            if protect_context && prefer_context_path(node, prev) {
                out[slot] = id;
                replaced_path = true;
                continue;
            }
            if node.parent == 0
                && node.evidence.edits.is_clean()
                && prev.parent != 0
                && prev.evidence.edits.is_clean()
                && node.score >= prev.score - 4.0
            {
                out[slot] = id;
                replaced_path = true;
            }
            continue;
        }
        if out.len() >= limit {
            if !top_not_clean || has_clean_mixed || extra_mixed >= 2 {
                if !protect_context {
                    break;
                }
                continue;
            }
            if node.score < top_score - mixed_max_drop {
                if !protect_context {
                    break;
                }
                continue;
            }
            if is_clean_mixed(node) {
                seen.insert(node.text_hash, out.len());
                out.push(id);
                extra_mixed += 1;
            }
            continue;
        }
        let exact = keep_exact && node.evidence.edits.is_clean();
        if let Some((keep_min, max_drop)) = score_margin {
            if out.len() >= keep_min && node.score < top_score - max_drop {
                if node.score < exact_top.unwrap_or(top_score) - max_drop {
                    if !protect_context {
                        break;
                    }
                    continue;
                }
                if !exact {
                    continue;
                }
            }
        }
        if exact {
            exact_top.get_or_insert(node.score);
        }
        if is_clean_mixed(node) {
            has_clean_mixed = true;
        }
        seen.insert(node.text_hash, out.len());
        out.push(id);
    }
    // 正向语境保底：为被内禀 limit/margin 截断的强语境零错路径保留最多 4 个额外槽位，
    // 绝不挤占空上文原本就能存活的内禀候选。
    if protect_context && !ctx_candidates.is_empty() {
        ctx_candidates.sort_by(|&a, &b| cmp_arena_node_with_ctx(&arena[a as usize], &arena[b as usize]));
        let mut rescued = 0usize;
        for id in ctx_candidates {
            if rescued >= 4 {
                break;
            }
            let node = &arena[id as usize];
            if node.score + node.evidence.context_delta < top_score - mixed_max_drop {
                break;
            }
            if seen.contains_key(&node.text_hash) {
                continue;
            }
            seen.insert(node.text_hash, out.len());
            out.push(id);
            rescued += 1;
        }
    }
    if replaced_path {
        out.sort_by(|&a, &b| cmp_arena_node(&arena[a as usize], &arena[b as usize]));
    }
    out
}

#[inline]
fn cmp_arena_node(a: &ArenaNode, b: &ArenaNode) -> Ordering {
    b.score
        .partial_cmp(&a.score)
        .unwrap_or(Ordering::Equal)
        .then_with(|| {
            a.evidence
                .edits
                .total_edits()
                .cmp(&b.evidence.edits.total_edits())
        })
        .then_with(|| a.text_hash.cmp(&b.text_hash))
}

// 同一文本的不同分词只占一个名额。保持候选内禀分与语境分分离。
#[inline]
fn prefer_context_path(next: &ArenaNode, prev: &ArenaNode) -> bool {
    next.evidence.edits.total_edits() <= prev.evidence.edits.total_edits()
        && next.evidence.context_delta > prev.evidence.context_delta
        && next.score + next.evidence.context_delta > prev.score + prev.evidence.context_delta
}

#[inline]
fn cmp_arena_node_with_ctx(a: &ArenaNode, b: &ArenaNode) -> Ordering {
    let sa = a.score + a.evidence.context_delta;
    let sb = b.score + b.evidence.context_delta;
    sb.partial_cmp(&sa)
        .unwrap_or(Ordering::Equal)
        .then_with(|| cmp_arena_node(a, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::make_word_edge;
    use tj_core::{EdgeKind, WordFlags};

    #[test]
    fn exact_context_window_does_not_reopen_weak_typo_paths_or_exceed_limit() {
        let mut arena = Vec::new();
        for (i, score) in [0.0, -10.0, -16.0, -20.0, -25.0].into_iter().enumerate() {
            let mut node = ArenaNode {
                parent: 0,
                pos_start: 0,
                edge_idx: 0,
                end_pos: 1,
                text_hash: i as u64,
                score,
                evidence: Default::default(),
            };
            if i == 0 || i == 2 {
                node.evidence.edits.typo_sub = 1;
            }
            arena.push(node);
        }
        let prune = |limit, context| {
            prune_final_ids(&arena, vec![4, 3, 2, 1, 0], limit, Some((2, 14.0)), context)
        };
        assert_eq!(prune(5, false), [0, 1]);
        assert_eq!(prune(5, true), [0, 1, 3]);
        assert_eq!(prune(2, true), [0, 1]);
    }

    #[test]
    fn same_text_can_use_a_better_segmentation_with_context() {
        let mut arena = Vec::new();
        for (score, ctx) in [(0.0, 0.0), (-2.0, 4.0), (-3.0, 7.0)] {
            let mut node = ArenaNode {
                parent: 1, pos_start: 1, edge_idx: 0, end_pos: 2,
                text_hash: 42, score, evidence: Default::default(),
            };
            node.evidence.context_delta = ctx;
            arena.push(node);
        }
        arena[2].evidence.edits.typo_sub = 1;
        assert_eq!(prune_final_ids(&arena, vec![0, 1, 2], 1, None, false), [0]);
        assert_eq!(prune_final_ids(&arena, vec![0, 1, 2], 1, None, true), [1]);
    }

    #[test]
    fn tail_keeps_five_complete_characters_across_word_boundaries() {
        let mut arena = vec![ArenaNode {
            parent: u32::MAX,
            pos_start: 0,
            edge_idx: 0,
            end_pos: 0,
            text_hash: 0,
            score: 0.0,
            evidence: Default::default(),
        }];
        let mut graph = Vec::new();
        let mut full = String::new();
        for word in ["汉字", "AI", "𠮷", "好", "甲乙丙丁戊己庚辛", "🌏🌍🌎🌐💫"]
        {
            let pos = graph.len() as u16;
            graph.push(vec![make_word_edge(
                pos,
                pos + 1,
                word.into(),
                String::new(),
                1,
                EdgeKind::Exact,
                Default::default(),
                0.0,
                WordFlags::COMMON,
            )]);
            arena.push(ArenaNode {
                parent: pos as u32,
                pos_start: pos,
                end_pos: pos + 1,
                ..arena[0]
            });
            full.push_str(word);
            let expected: String = full
                .chars()
                .skip(full.chars().count().saturating_sub(5))
                .collect();
            let tail = CompactTail::collect(pos as u32 + 1, &arena, &graph, "");
            assert_eq!(tail.as_str(), expected);
        }
    }
}
