//! 阶段 4 统一 Listwise Softmax-GBDT 重排器。
//!
//! 在神经模型给出纯净每字原分（`neural_raw`）及零额外开销逐字断崖分布后，综合 32 维完全确定性特征
//! （阶段 1 校准词频、阶段 3 真条件概率 LM、物理键盘编辑代价、8×448 神经均值与逐字断崖、分词结构、语境标志）
//! 对竞争槽位（最多 12 项）执行 Listwise 统一排序。无堆分配，纳秒级推理，特征与
//! `scripts/train_rank_model.py` 逐位一致。
use smallvec::SmallVec;
use tj_core::{Candidate, CandidateSource, WordFlags};
use tj_userdb::UserDb;

/// 固定深度 3 完全二叉树：7 个内节点 `(feature_idx, threshold)` + 8 片叶子值。
type Tree = ([(usize, f64); 7], [f64; 8]);
include!("rank_weights.rs");

const NUM_FEATURES: usize = 32;
const MAX_LIST_SIZE: usize = 12;

#[inline]
fn is_pure_cjk(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
}

#[inline]
fn eligible(c: &Candidate, input: &str) -> bool {
    let e = &c.evidence;
    c.source == CandidateSource::Sentence
        && c.is_full_coverage(input.len())
        && !c.flags.contains(WordFlags::PINNED)
        && !c.flags.contains(WordFlags::USER)
        && !c.flags.contains(WordFlags::EMOJI)
        && e.personal_delta == 0.0
        && e.edits.total_typos() <= 1
        && e.neural_raw < 0.0
        && is_pure_cjk(&c.text)
}

#[inline]
fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

#[inline]
fn eval_trees(f: &[f64; NUM_FEATURES]) -> f64 {
    TREES.iter().fold(0.0, |score, (nodes, leaves)| {
        let mut idx = 0usize;
        for _ in 0..3 {
            let (feat, cut) = nodes[idx];
            let right = usize::from(f[feat] as f32 as f64 > cut);
            idx = 2 * idx + 1 + right;
        }
        score + leaves[idx - 7]
    })
}

/// 对 `slots` 内的竞争候选计算 24 维特征与 Listwise GBDT 标量分。
fn score_group(
    out: &[Candidate],
    slots: &[usize],
    input_len: usize,
    has_ctx: bool,
) -> SmallVec<[f64; MAX_LIST_SIZE]> {
    let m = slots.len();
    let mut ns_arr = [0.0f64; MAX_LIST_SIZE];
    let mut n_arr = [1.0f64; MAX_LIST_SIZE];
    let mut lm_pc = [0.0f64; MAX_LIST_SIZE];
    let mut lex_pc = [0.0f64; MAX_LIST_SIZE];
    let mut base_arr = [0.0f64; MAX_LIST_SIZE];
    let mut tot_arr = [0.0f64; MAX_LIST_SIZE];
    let mut min_lp_arr = [0.0f64; MAX_LIST_SIZE];
    let mut min_nf_arr = [0.0f64; MAX_LIST_SIZE];
    let mut last_lp_arr = [0.0f64; MAX_LIST_SIZE];
    let mut max_drop_arr = [0.0f64; MAX_LIST_SIZE];

    let mut max_ns = f64::NEG_INFINITY;
    let mut sum_ns = 0.0f64;
    let mut max_lm_pc = f64::NEG_INFINITY;
    let mut max_lex_pc = f64::NEG_INFINITY;
    let mut max_base = f64::NEG_INFINITY;
    let mut max_tot = f64::NEG_INFINITY;
    let mut max_min_lp = f64::NEG_INFINITY;
    let mut max_min_nf = f64::NEG_INFINITY;
    let mut max_last_lp = f64::NEG_INFINITY;
    let mut max_max_drop = f64::NEG_INFINITY;

    for (i, &idx) in slots.iter().enumerate() {
        let c = &out[idx];
        let e = &c.evidence;
        let n = c.text.chars().count().max(1) as f64;
        let ns = round4(e.neural_raw as f64);
        let lm = round4(e.lm_score + e.context_delta);
        let lex = round4(e.lex_score);
        let st = round4(e.structure_score);
        let ed = round4(e.edit_penalty);
        let tot = round4(c.score());
        let min_lp = if e.neural_min_lp < 0.0 {
            round4(e.neural_min_lp as f64)
        } else {
            ns
        };
        let min_nf = if e.neural_min_lp_nf < 0.0 {
            round4(e.neural_min_lp_nf as f64)
        } else {
            ns
        };
        let last_lp = if e.neural_last_lp < 0.0 {
            round4(e.neural_last_lp as f64)
        } else {
            ns
        };
        let max_drop = round4(e.neural_max_drop as f64);

        ns_arr[i] = ns;
        n_arr[i] = n;
        lm_pc[i] = lm / n;
        lex_pc[i] = lex / n;
        base_arr[i] = lm + lex + st + ed;
        tot_arr[i] = tot;
        min_lp_arr[i] = min_lp;
        min_nf_arr[i] = min_nf;
        last_lp_arr[i] = last_lp;
        max_drop_arr[i] = max_drop;

        max_ns = max_ns.max(ns);
        sum_ns += ns;
        max_lm_pc = max_lm_pc.max(lm_pc[i]);
        max_lex_pc = max_lex_pc.max(lex_pc[i]);
        max_base = max_base.max(base_arr[i]);
        max_tot = max_tot.max(tot);
        max_min_lp = max_min_lp.max(min_lp);
        max_min_nf = max_min_nf.max(min_nf);
        max_last_lp = max_last_lp.max(last_lp);
        max_max_drop = max_max_drop.max(max_drop);
    }

    let mean_ns = sum_ns / (m as f64);
    let denom = (m.saturating_sub(1).max(1)) as f64;
    let ctx_flag = f64::from(has_ctx);

    let mut scores: SmallVec<[f64; MAX_LIST_SIZE]> = SmallVec::with_capacity(m);
    for (i, &idx) in slots.iter().enumerate() {
        let c = &out[idx];
        let e = &c.evidence;
        let n = n_arr[i];
        let ns = ns_arr[i];
        let higher_ns = ns_arr[..m].iter().filter(|&&other| other > ns).count();
        let ns_rank = (higher_ns as f64) / denom;
        let steps = c.steps.len().max(1) as f64;
        let min_freq = c.steps.iter().map(|s| s.freq).min().unwrap_or(0) as f64;

        let f = [
            base_arr[i] - max_base,
            tot_arr[i] - max_tot,
            lm_pc[i],
            lm_pc[i] - max_lm_pc,
            f64::from(lm_pc[i] < -5.8),
            lex_pc[i],
            lex_pc[i] - max_lex_pc,
            (min_freq + 1.0).ln(),
            round4(e.structure_score) / n,
            round4(e.edit_penalty),
            ns,
            ns - max_ns,
            ns - mean_ns,
            (ns - max_ns) * n.min(10.0),
            ns_rank,
            steps,
            f64::from(c.steps.len() <= 1),
            n / steps,
            n,
            (input_len as f64) / n,
            f64::from(e.edits.is_clean()),
            e.edits.typo_sub as f64,
            e.edits.total_typos() as f64,
            ctx_flag,
            min_lp_arr[i],
            min_lp_arr[i] - max_min_lp,
            min_nf_arr[i],
            min_nf_arr[i] - max_min_nf,
            last_lp_arr[i],
            last_lp_arr[i] - max_last_lp,
            max_drop_arr[i],
            max_drop_arr[i] - max_max_drop,
        ];
        scores.push(eval_trees(&f));
    }
    scores
}

pub(super) fn rerank(out: &mut [Candidate], input: &str, context: &str, db: &UserDb) {
    if out.len() < 2 || input.is_empty() {
        return;
    }
    let mut slots: SmallVec<[usize; MAX_LIST_SIZE]> = SmallVec::new();
    for (i, c) in out.iter().enumerate().take(16) {
        if eligible(c, input) {
            slots.push(i);
            if slots.len() >= MAX_LIST_SIZE {
                break;
            }
        }
    }
    if slots.len() < 2 {
        return;
    }

    // 有上下文且 2~4 字短词在神经模型整体高困惑度（max_ns < -5.8）且缺乏压倒性区分度（< 1.8）时，
    // 尊重 neural.rs 已执行的低置信温和收敛结果，避免离线 GBDT 放大噪声将高频静态首选翻成冷门词
    // （如 样式->央视/仰视、优化->有何），同时保留「诗人+苏轼」等强判别专名语境切换。
    let has_ctx = context
        .chars()
        .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch));
    let top1_chars = out[slots[0]].text.chars().count();
    if has_ctx && (2..=4).contains(&top1_chars) {
        let anchor_ns = out[slots[0]].evidence.neural_raw as f64;
        let max_ns = slots
            .iter()
            .map(|&idx| out[idx].evidence.neural_raw as f64)
            .fold(f64::NEG_INFINITY, f64::max);
        if max_ns < -5.8 && (max_ns - anchor_ns) < 1.8 {
            return;
        }
    }

    let mut scores = score_group(out, &slots, input.len(), has_ctx);

    // 零错 #1 锚点铁律：
    // - 原 #1 完全零错零简拼（is_clean）时，非显式 neighbor_alternative 的任何非 clean 候选不能越过 #1；
    // - 原 #1 为零错简拼/混拼（total_typos == 0，如 wosni->我是你）时，带错拼（如 吞字 我是）的候选也不能越过 #1！
    let anchor_is_clean = out[slots[0]].evidence.edits.is_clean();
    let anchor_zero_typo = out[slots[0]].evidence.edits.total_typos() == 0;
    if anchor_is_clean || anchor_zero_typo {
        let cap = scores[0] - 0.01;
        for j in 1..slots.len() {
            let c = &out[slots[j]];
            let blocked = if anchor_is_clean {
                !c.evidence.edits.is_clean()
            } else {
                c.evidence.edits.total_typos() > 0
            };
            if blocked && !c.evidence.neighbor_alternative && scores[j] > cap {
                scores[j] = cap;
            }
        }
    }

    // 按 Listwise 分数稳定降序排列组内位置 0..m
    let mut perm: SmallVec<[usize; MAX_LIST_SIZE]> = (0..slots.len()).collect();
    perm.sort_by(|&a, &b| {
        scores[b]
            .partial_cmp(&scores[a])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.cmp(&b))
    });

    // Top1 换位护栏：
    // 1. 保护个人已学词及已翻盘的高频单键漏字词；
    // 2. 保护 48GB .gram 强搭配专业词（如「计算给定数字+的阶乘」lm=-8.96 vs backoff「的结成」lm=-18.22）不被小神经模型专名盲区误翻；
    // 3. 要求新 #1 具有超过 TOP1_SWITCH_MARGIN 的置信领先。
    // 4. 保护经条件去偏（debias）明确胜出的空前文纯净首选：
    //    在无 debias 时 neural_delta 随 neural_raw 单调递增；唯有 debias 会使全句 neural_raw 更低的纯净首选
    //    获得显著高于对手的 neural_delta（即便同池存在高 ns 软邻键错拼词将绝对 delta 整体下移，如 woshiguizi），
    //    防未建模去偏项的 GBDT 将其反向翻回高频伪首词（如 卧室柜子/卧室柜子上 -> 我是柜子/我是柜子上）。
    let debias_promoted_clean = !has_ctx
        && out[slots[0]].evidence.edits.is_clean()
        && (out[slots[0]].evidence.neural_delta > 0.5
            || slots.iter().skip(1).any(|&idx| {
                out[idx].evidence.edits.is_clean()
                    && out[slots[0]].evidence.neural_raw < out[idx].evidence.neural_raw - 0.05
                    && out[slots[0]].evidence.neural_delta > out[idx].evidence.neural_delta + 0.5
            }));
    let lock_first = db.unigram_boost(input, &out[slots[0]].text) > 0.35
        || out[slots[0]].correction_cost().is_single_del_high_freq
        || debias_promoted_clean;
    if perm[0] != 0 {
        let best_local = perm[0];
        let margin_ok = (scores[best_local] - scores[0]) >= TOP1_SWITCH_MARGIN;
        let anchor_lm = out[slots[0]].evidence.lm_score + out[slots[0]].evidence.context_delta;
        let best_lm = out[slots[best_local]].evidence.lm_score
            + out[slots[best_local]].evidence.context_delta;
        let strong_colloc_guard = anchor_lm > -10.5 && best_lm <= -15.0 && (anchor_lm - best_lm) >= 6.0;
        if lock_first || strong_colloc_guard || !margin_ok {
            perm.retain(|&mut x| x != 0);
            perm.insert(0, 0);
        }
    }

    // 复核等长完整句。逐字模型明显更认可第二项，且它不需要更多分词时，
    // 给冷门搭配一次机会。保留强搭配、去偏、置顶及用户学习的决定。
    if slots[0] == 0 && slots[1] == 1 && perm[0] == 0 && !lock_first && top1_chars >= 4 {
        let (a, b) = (&out[0], &out[1]);
        let semantic_gain = b.evidence.neural_raw - a.evidence.neural_raw;
        let lm_gap = (a.evidence.lm_score + a.evidence.context_delta)
            - (b.evidence.lm_score + b.evidence.context_delta);
        if a.evidence.edits.is_clean() && b.evidence.edits.is_clean()
            && a.steps.len() > 1 && b.steps.len() <= a.steps.len()
            && b.text.chars().count() == top1_chars
            && a.evidence.neural_raw < 0.0 && b.evidence.neural_raw < 0.0
            && semantic_gain >= 0.25 && b.evidence.neural_raw >= -6.5
            && lm_gap < 6.0 && a.score() - b.score() <= 10.0
            && db.unigram_boost(input, &b.text) == 0.0
        {
            perm.retain(|&mut i| i != 1);
            perm.insert(0, 1);
        }
    }

    // 若顺序完全未变，无需改写任何分数或移动内存。
    if perm.iter().enumerate().all(|(pos, &src)| pos == src) {
        return;
    }

    // 记录置换前各槽位的原始单调分数包络，写回后保持分数与展示顺序严格单调一致且不破坏外层边界。
    let mut target_scores: SmallVec<[f64; MAX_LIST_SIZE]> =
        slots.iter().map(|&idx| out[idx].score()).collect();
    for i in 1..target_scores.len() {
        if target_scores[i] > target_scores[i - 1] - 0.01 {
            target_scores[i] = target_scores[i - 1] - 0.01;
        }
    }

    // 通过就地置换把 slots[perm[pos]] 放到 slots[pos]
    let mut cur_at: SmallVec<[usize; MAX_LIST_SIZE]> = slots.clone();
    for pos in 0..slots.len() {
        let want_src = slots[perm[pos]];
        let cur_pos = cur_at
            .iter()
            .position(|&x| x == want_src)
            .expect("listwise permutation invariant");
        if cur_pos != pos {
            out.swap(slots[pos], slots[cur_pos]);
            cur_at.swap(pos, cur_pos);
        }
        let c = &mut out[slots[pos]];
        let desired = target_scores[pos];
        let delta = desired - c.score();
        if delta.abs() > 1e-6 {
            c.evidence.add_neural(delta);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smallvec::smallvec;
    use tj_core::{EdgeKind, PathEvidence, PathStep};

    fn make_cand(text: &str, lm: f64, lex: f64, ed: f64, ns: f32, freq: u32, typo_sub: u8) -> Candidate {
        let mut ev = PathEvidence {
            lm_score: lm,
            lex_score: lex,
            structure_score: -3.75,
            edit_penalty: ed,
            neural_raw: ns,
            ..Default::default()
        };
        ev.edits.typo_sub = typo_sub;
        Candidate {
            text: text.into(),
            start: 0,
            end: 9,
            steps: smallvec![PathStep {
                start: 0,
                end: 9,
                pinyin: "ni'hao'xiao".into(),
                word: text.into(),
                kind: if typo_sub > 0 { EdgeKind::TypoSub } else { EdgeKind::Exact },
                freq,
            }],
            source: CandidateSource::Sentence,
            flags: WordFlags::COMMON,
            comment: None,
            evidence: ev,
        }
    }

    #[test]
    fn listwise_rerank_respects_protected_flags_and_clean_anchor() {
        let db = UserDb::in_memory();
        // 零错 #1 锚点绝不能被普通 1-edit 候选翻盘，即使 1-edit 神经分更高
        let mut items = vec![
            make_cand("你好小", -10.2, -4.2, 0.0, -2.1, 159057, 0),
            make_cand("拟好小", -14.2, -7.3, 0.0, -4.5, 576, 0),
            make_cand("你还小", -10.4, -4.7, -4.6, -1.6, 60983, 1),
        ];
        rerank(&mut items, "nihaoxiao", "", &db);
        assert_eq!(items[0].text, "你好小");
        // 分数必须保持单调递减
        assert!(items[0].score() >= items[1].score());
        assert!(items[1].score() >= items[2].score());

        // PINNED / USER / personal_delta 不参与换位
        let mut pinned = vec![
            make_cand("拟好小", -14.2, -7.3, 0.0, -4.5, 576, 0),
            make_cand("你好笑", -10.0, -4.0, 0.0, -1.5, 6948, 0),
        ];
        pinned[0].flags = WordFlags::PINNED;
        rerank(&mut pinned, "nihaoxiao", "", &db);
        assert_eq!(pinned[0].text, "拟好小");
    }
}
