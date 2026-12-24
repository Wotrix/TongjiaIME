//! 排序和同族限流先调整候选下标，最后一次性搬动包含分词路径的候选。
use tj_core::{Candidate, CandidateSource, EdgeKind};

/// 排序窗口按最大九个数字键计算，与用户选择的实际每页展示数量分开。
pub const HEAD_SIZE: usize = 9;

pub struct CandidateOrder {
    indices: Vec<usize>,
    deferred: Vec<usize>,
}

impl CandidateOrder {
    pub fn new(len: usize) -> Self {
        Self {
            indices: (0..len).collect(),
            deferred: Vec::new(),
        }
    }

    /// 稳定分组，回调中的位置只计算已保留的候选。多次调用复用暂存区。
    pub fn defer(&mut self, mut should_defer: impl FnMut(usize, usize) -> bool) {
        let mut kept = 0;
        self.indices.retain(|&idx| {
            if should_defer(kept, idx) {
                self.deferred.push(idx);
                false
            } else {
                kept += 1;
                true
            }
        });
        self.indices.append(&mut self.deferred);
    }

    pub fn apply(mut self, candidates: &mut [Candidate]) {
        assert_eq!(candidates.len(), self.indices.len());
        // indices[目标位置] = 原位置。逐环置换，已经归位的候选不会再移动。
        for start in 0..self.indices.len() {
            let mut dst = start;
            loop {
                let src = std::mem::replace(&mut self.indices[dst], dst);
                if src == start {
                    break;
                }
                candidates.swap(dst, src);
                dst = src;
            }
        }
    }

    /// 有精确首选时，先确定最值得保留的漏字候选，再与邻键候选共用同一配额。
    /// 当首选为多步 3–4 字短语（非强单步整词）时，允许高自然度等字数 1-edit 邻键短语
    /// 进入首屏 #2–#9 软竞争窗口，交由神经/统一排序模型与低质零错凑词公平比较。
    /// 候选不足一页时，未入选的词仍按原序留在末尾，供继续选词。
    fn exact_head(&mut self, items: &[Candidate], cap: usize, allow_soft_neighbor: bool, first_chars: usize) {
        let mut used = 0;
        let mut soft_used = 0;
        let mut long_rival_used = 0;
        let soft_cap = if allow_soft_neighbor && cap > 0 { 5 } else { 0 };
        let long_rival_cap = if cap > 0 && first_chars >= 5 { 2 } else { 0 };
        self.defer(|pos, i| {
            let c = &items[i];
            if pos >= HEAD_SIZE || c.evidence.edits.total_typos() == 0 {
                return false;
            }
            if used < cap
                && (c.correction_cost().is_single_del_high_freq || c.evidence.neighbor_alternative)
            {
                used += 1;
                return false;
            }
            if long_rival_used < long_rival_cap && c.evidence.long_exact_rival {
                long_rival_used += 1;
                return false;
            }
            if soft_used < soft_cap
                && c.evidence.soft_neighbor_rival
                && c.text.chars().count() == first_chars
            {
                soft_used += 1;
                return false;
            }
            true
        });
    }

    fn typing_head(&mut self, items: &[Candidate], len: usize) {
        let mut counts = std::collections::HashMap::new();
        self.defer(|pos, i| {
            let c = &items[i];
            if pos >= HEAD_SIZE
                || !c.is_full_coverage(len)
                || c.steps.len() < 2
                || !c.steps.last().is_some_and(|s| {
                    matches!(s.kind, EdgeKind::Abbrev | EdgeKind::IncompleteTail)
                        && s.word.chars().count() == 1
                })
            {
                return false;
            }
            let Some((end, _)) = c.text.char_indices().next_back() else {
                return false;
            };
            let prefix = &c.text[..end];
            if prefix.chars().nth(1).is_none() {
                return false;
            }
            let n = counts.entry(prefix).or_insert(0usize);
            *n += 1;
            *n > 3
        });
    }
}

pub(super) fn sort_and_select(
    items: &mut [Candidate],
    input_len: usize,
    has_exact_full_cover: bool,
    cap: usize,
) {
    if items.len() < 2 {
        return;
    }
    let mut order = CandidateOrder::new(items.len());
    order.indices.sort_unstable_by(|&i, &j| {
        let (a, b) = (&items[i], &items[j]);
        b.score()
            .partial_cmp(&a.score())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                b.is_full_coverage(input_len)
                    .cmp(&a.is_full_coverage(input_len))
            })
            .then_with(|| {
                a.evidence
                    .edits
                    .total_edits()
                    .cmp(&b.evidence.edits.total_edits())
            })
            .then_with(|| {
                let freq = |c: &Candidate| c.steps.first().map_or(0, |s| s.freq);
                freq(b).cmp(&freq(a))
            })
            .then_with(|| a.text.cmp(&b.text))
            .then_with(|| i.cmp(&j))
    });
    let first = &items[order.indices[0]];
    let first_is_clean_mixed = first.is_full_coverage(input_len)
        && first.evidence.edits.total_typos() == 0
        && first.evidence.edits.abbrev == 0
        && first.evidence.edits.zh_ch_sh_abbrev == 0
        && first.source != CandidateSource::English
        && first.steps.iter().any(|s| s.kind == EdgeKind::English);
    let exact_head = has_exact_full_cover
        && first.is_full_coverage(input_len)
        && first.evidence.edits.total_typos() == 0
        && first.source != CandidateSource::English;

    if cap > 0 && items.len() > 3 && input_len >= 3 {
        let best = order
            .indices
            .iter()
            .enumerate()
            .filter(|&(_, &idx)| {
                let c = &items[idx];
                c.is_full_coverage(input_len) && c.correction_cost().is_single_del_high_freq
            })
            .max_by(|&(_, &i), &(_, &j)| {
                let (a, b) = (&items[i], &items[j]);
                a.steps[0]
                    .freq
                    .cmp(&b.steps[0].freq)
                    .then_with(|| a.score().total_cmp(&b.score()))
            })
            .map(|(idx, _)| idx);
        if let Some(pos) = best.filter(|&pos| pos >= 3) {
            order.indices[2..=pos].rotate_right(1);
        }
    }

    let first_chars = first.text.chars().count();
    let first_is_strong_word = first.steps.len() == 1
        && first.steps[0].freq >= 10_000
        && first_chars >= 2;
    let first_ends_with_particle = first.text.chars().last().is_some_and(|ch| {
        matches!(ch, '了' | '吗' | '呢' | '吧' | '啊' | '呀' | '哦' | '嘛' | '啦')
    });
    let allow_soft_neighbor = exact_head
        && !first_is_strong_word
        && !first_ends_with_particle
        && (3..=4).contains(&first_chars);

    if exact_head {
        order.exact_head(items, cap, allow_soft_neighbor, first_chars);
    } else if first_is_clean_mixed {
        // 零错中英混输（如 App下载 / 打开PDF / 发个PPT / 写个code）已占首位时，
        // 清理紧随其后的 typos>=1 假纠错垃圾（App狭窄 / 大爱PDF / 大哥PPT / 歇业code）。
        order.exact_head(items, 0, false, first_chars);
    } else if !has_exact_full_cover {
        // 存在零错无简拼的大写英文缩写混输（如 shejiui -> 设计UI、lianvpn -> 连VPN、tiaocss -> 调CSS、yonggpu -> 用GPU）时：
        // - 不允许 typos>=2 的多键强改写词（社会/用户/拥有）把零错缩写混输挤出首屏；
        // - 不允许 typos>=1 的假混输纠错词（里昂VPN / 替我CSS）靠双字句首分差反杀零错单字混输！
        let has_clean_acronym_mix = order.indices.iter().any(|&idx| {
            let c = &items[idx];
            c.is_full_coverage(input_len)
                && c.evidence.edits.total_typos() == 0
                && c.evidence.edits.abbrev == 0
                && c.evidence.edits.zh_ch_sh_abbrev == 0
                && c.steps.len() >= 2
                && c.steps.iter().any(|s| {
                    s.kind == EdgeKind::English
                        && s.word.len() >= 2
                        && s.word.bytes().all(|b| b.is_ascii_uppercase())
                })
        });
        if has_clean_acronym_mix {
            order.defer(|pos, i| {
                let c = &items[i];
                pos < HEAD_SIZE
                    && (c.evidence.edits.total_typos() >= 2
                        || (c.evidence.edits.total_typos() >= 1
                            && c.steps.iter().any(|s| s.kind == EdgeKind::English)))
            });
        }
        if items.len() > 4 {
            order.typing_head(items, input_len);
        }
    }
    order.apply(items);
}
