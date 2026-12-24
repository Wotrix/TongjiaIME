//! 神经重排策略表与声明式场景分派。
//!
//! 将原先散落在 `neural.rs` 中 25+ 层隐式 `if/else` 权重分支收敛为：
//! 1. `NeuralRerankPolicy`：全部护栏常数与淘汰阈值的唯一真相源；
//! 2. `RankingScenario`：显式命名的排序场景枚举，便于审计、单测与日志追踪；
//! 3. `classify_scenario` + `BlendProfile::for_scenario`：场景判定与权重查表解耦。

use smallvec::SmallVec;
use tj_core::{Candidate, CandidateKind};

/// 神经重排参数与护栏策略表（集中收口，避免魔法常数散落于流程代码）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NeuralRerankPolicy {
    // --- 学习保护与语境净增量 ---
    /// 个人词频衰减阈值：高于此值的近期/高频已学词默认受保护，需额外前文证据才可翻盘。
    pub learned_protect_threshold: f64,
    /// 同音已学首选被语境翻盘所需的最低当前语境神经分差。
    pub context_override_min_gap: f64,
    /// 同音已学首选被语境翻盘所需的“较无前文净增分差”门槛。
    pub context_override_min_delta_vs_prior: f64,

    // --- 触发与竞争门槛 ---
    pub rare_single_max_freq: u32,
    pub rare_single_override_lead: f64,
    pub oov_top1_min_lm: f64,
    pub oov_rival_max_lm: f64,
    pub oov_rival_lex_slack: f64,
    pub neighbor_alt_min_lead: f64,
    /// 模型对整批长句缺乏把握时的每字平均分下限（低于此值退回温和长句权重，防常用词挤掉专业词）。
    pub low_conf_long_max_ns: f64,

    // --- 同后缀跨词条件去偏 ---
    pub debias_min_pref_advantage: f64,
    pub debias_min_cand_pref_ns: f64,
    pub debias_min_cand_tail_ns: f64,
    pub debias_pref_penalty_coeff: f64,
    pub debias_max_extra: f64,

    // --- 拼凑死句清退与尾分对齐 ---
    pub dead_cn_drop_hard: f64,
    pub dead_cn_ns_drop: f64,
    pub dead_cn_drop_soft: f64,
    /// 任意长度的多步组合候选，若神经模型与总分同时给出足够大的落差则清退。
    pub dead_combo_ns_drop: f64,
    pub dead_combo_drop: f64,
    pub dead_mixed_ns_drop: f64,
    pub dead_mixed_drop: f64,
    pub dead_mixed_rival_ns_drop: f64,
    pub dead_jp_max_freq: u32,
    pub dead_jp_ns_drop: f64,
    pub dead_jp_drop: f64,
    pub dead_jp_tail_max_freq: u32,
    pub dead_jp_tail_max_lm: f64,
    pub dead_typo_drop: f64,
    pub dead_typo_ns_drop: f64,
    pub tail_align_margin: f64,
}

impl Default for NeuralRerankPolicy {
    fn default() -> Self {
        Self {
            learned_protect_threshold: 0.35,
            context_override_min_gap: 0.5,
            context_override_min_delta_vs_prior: 0.6,
            rare_single_max_freq: 2_000,
            rare_single_override_lead: 1.2,
            oov_top1_min_lm: -9.5,
            oov_rival_max_lm: -10.5,
            oov_rival_lex_slack: 1.2,
            neighbor_alt_min_lead: 1.4,
            low_conf_long_max_ns: -7.0,
            debias_min_pref_advantage: 0.5,
            debias_min_cand_pref_ns: -6.5,
            debias_min_cand_tail_ns: -7.0,
            debias_pref_penalty_coeff: 0.25,
            debias_max_extra: 24.0,
            dead_cn_drop_hard: 20.0,
            dead_cn_ns_drop: 1.6,
            dead_cn_drop_soft: 14.0,
            dead_combo_ns_drop: 1.5,
            dead_combo_drop: 8.0,
            dead_mixed_ns_drop: 0.40,
            dead_mixed_drop: 3.5,
            dead_mixed_rival_ns_drop: 1.2,
            dead_jp_max_freq: 3_000,
            dead_jp_ns_drop: 1.5,
            dead_jp_drop: 6.5,
            dead_jp_tail_max_freq: 2_000,
            dead_jp_tail_max_lm: -12.2,
            dead_typo_drop: 9.0,
            dead_typo_ns_drop: 0.8,
            tail_align_margin: 0.05,
        }
    }
}

/// 阶段 1 产出的槽位竞争计划。
#[derive(Debug, Clone)]
pub(crate) struct CompetitionPlan {
    pub(crate) has_ctx: bool,
    pub(crate) has_explicit_en_cue: bool,
    pub(crate) anchor_idx: usize,
    pub(crate) top1_chars: usize,
    pub(crate) top1_is_clean: bool,
    pub(crate) top1_is_single_clean: bool,
    pub(crate) rare_single_vs_del: bool,
    pub(crate) single_oov_homophone: bool,
    pub(crate) top1_is_clean_mixed: bool,
    pub(crate) mixed_has_pure_cn_rival: bool,
    pub(crate) top1_not_clean_has_mixed_rival: bool,
    pub(crate) top1_is_exact_plus_abbrev: bool,
    pub(crate) has_long_exact_rival: bool,
    pub(crate) learned: bool,
    pub(crate) top1_is_shrink_ins: bool,
    pub(crate) slots: SmallVec<[usize; 20]>,
}

/// 声明式排序场景枚举：把输入形态、上下文与竞争对手结构归入有限正交类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RankingScenario {
    /// 无上文冷门单步词 vs 少键纠错词
    RareSingleVsDel,
    /// .gram 漏收/地板分专名或现代词同音竞争
    SingleOovHomophone,
    /// 干净中英混输锚点
    CleanMixed,
    /// 非干净锚点但池中存在干净中英混输对手
    UncleanWithMixedRival,
    /// 有上文单字消歧（她跑得 / 我给她 / 慢慢地）
    CtxSingleChar,
    /// 有上文 5+ 字全拼长句（含长句伪精确终审）
    CtxCleanLongSentence { chars: usize },
    /// 有上文半拼（全拼词头 + 2+ 简拼尾）
    CtxExactPlusAbbrev,
    /// 有上文 ≤4 字同首字短语（保留词典后半词区分）
    CtxShortSameFirstChar,
    /// 有上文 ≤4 字常规短语
    CtxShortPhrase,
    /// 有上文吞字缩水纠错词 vs 更完整零错拼词
    CtxShrinkIns,
    /// 有上文 2 字母简拼
    CtxJianpin2,
    /// 有上文 3 字母简拼
    CtxJianpin3,
    /// 有上文其余兜底场景
    CtxFallback,
    /// 无上文吞字缩水纠错词 vs 更完整零错拼词
    ShrinkIns { is_long: bool },
    /// 无上文半拼（全拼词头 + 2+ 简拼尾，如 quanbusc / chakanrz）
    ExactPlusAbbrev,
    /// 无上文等长纯净全拼 3+ 字句（含长句伪精确终审）
    CleanFullSameLen { chars: usize },
    /// 无上文 3 字多步纯净全拼（Top-2 等长）
    CleanFullTriHeadSameLen,
    /// 无上文 5+ 字纯净全拼（含非等长候选）
    CleanFullLongFallback,
    /// 5+ 字等长纠错长句（有/无上文统一，不衰减静态 .gram）
    LongTypoSameLen { chars: usize },
    /// 5+ 字非等长纠错长句
    LongTypoMixedLen,
    /// 3~4 字多步纠错且静态 LM 存在 >=10 分断崖
    MultiStepTypoHugeLmGap,
    /// 3 字零错残尾补全
    IncompleteTailTri,
    /// 无上文 3 字母高频单步词典整词简拼（大模型/输入法/为什么）
    StrongJianpin3,
    /// 4+ 字母纯简拼整词
    Jianpin4Plus,
    /// 2 字两步零错组合
    CleanTwoStepTwoChar,
    /// 默认温和重排
    Default,
}

/// 神经融合参数档案。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BlendProfile {
    pub(crate) alpha: f64,
    pub(crate) lm_damp: f64,
    pub(crate) ctx_damp: f64,
    pub(crate) max_neg_diff: f64,
    pub(crate) local_rescore: bool,
}

impl BlendProfile {
    const fn new(
        alpha: f64,
        lm_damp: f64,
        ctx_damp: f64,
        max_neg_diff: f64,
        local_rescore: bool,
    ) -> Self {
        Self {
            alpha,
            lm_damp,
            ctx_damp,
            max_neg_diff,
            local_rescore,
        }
    }

    /// 显式场景到融合权重的单一声明式映射表。
    pub(crate) fn for_scenario(scenario: RankingScenario) -> Self {
        match scenario {
            RankingScenario::RareSingleVsDel => Self::new(4.5, 0.0, 0.0, -6.0, false),
            RankingScenario::SingleOovHomophone => Self::new(5.5, 0.55, 0.0, -10.0, false),
            RankingScenario::CleanMixed => Self::new(12.0, 0.55, 0.0, -12.0, false),
            RankingScenario::UncleanWithMixedRival => Self::new(12.0, 0.58, 0.0, -12.0, false),
            // 神经模型已用 128 字上文打分，适度衰减静态 .gram 短窗口单字回退断崖，保留 28% 静态搭配与回声保护。
            RankingScenario::CtxSingleChar => Self::new(5.0, 0.0, 0.72, -6.0, false),
            // 按字平均的神经分随句长稀释，等长全拼候选按句长还原总对数概率量纲。
            RankingScenario::CtxCleanLongSentence { chars } => {
                Self::new((2.0 * chars as f64).min(20.0), 0.0, 0.0, -10.0, false)
            }
            RankingScenario::CtxExactPlusAbbrev => Self::new(7.5, 0.0, 0.0, -10.0, false),
            RankingScenario::CtxShortSameFirstChar => Self::new(2.4, 0.0, 0.0, -3.0, false),
            RankingScenario::CtxShortPhrase => Self::new(8.5, 0.0, 0.0, -7.5, false),
            RankingScenario::CtxShrinkIns => Self::new(6.0, 0.0, 0.0, -8.0, false),
            // 有上文 2/3 字母简拼：温和提高神经权重并轻度衰减静态无条件词频。
            RankingScenario::CtxJianpin2 => Self::new(5.4, 0.22, 0.0, -7.0, false),
            RankingScenario::CtxJianpin3 => Self::new(4.8, 0.20, 0.0, -6.5, false),
            RankingScenario::CtxFallback => Self::new(3.6, 0.0, 0.0, -5.0, false),
            RankingScenario::ShrinkIns { is_long } => {
                Self::new(if is_long { 10.0 } else { 6.0 }, 0.0, 0.0, -10.0, false)
            }
            // 全拼词头 + 连续简拼尾：与 4 字全拼 / 4 字母简拼对齐语义权重，避免后段高歧义简拼被单体词频垄断。
            RankingScenario::ExactPlusAbbrev => Self::new(7.5, 0.0, 0.0, -10.0, false),
            RankingScenario::CleanFullSameLen { chars } => {
                let local_rescore = chars >= 4;
                let (alpha, lm_damp) = if chars >= 5 {
                    ((2.0 * chars as f64).clamp(10.5, 20.0), 0.0)
                } else if chars == 4 {
                    (8.8, 0.0)
                } else {
                    (9.0, 0.35)
                };
                Self::new(alpha, lm_damp, 0.0, -12.0, local_rescore)
            }
            RankingScenario::CleanFullTriHeadSameLen => Self::new(9.0, 0.35, 0.0, -12.0, false),
            RankingScenario::CleanFullLongFallback => Self::new(10.0, 0.0, 0.0, -12.0, false),
            // 5+ 字等长纠错长句：按句长温和还原总对数概率量纲，严禁衰减静态 .gram（保护专业词搭配）。
            RankingScenario::LongTypoSameLen { chars } => {
                Self::new((1.6 * chars as f64).clamp(9.0, 14.5), 0.0, 0.0, -12.0, false)
            }
            RankingScenario::LongTypoMixedLen => Self::new(8.0, 0.0, 0.0, -12.0, false),
            RankingScenario::MultiStepTypoHugeLmGap => Self::new(7.5, 0.45, 0.0, -10.0, false),
            RankingScenario::IncompleteTailTri => Self::new(9.0, 0.72, 0.0, -10.0, false),
            // 无上文 3 字母高频单步整词简拼：收紧神经权重防止旧语料模型误伤现代新词。
            RankingScenario::StrongJianpin3 => Self::new(1.2, 0.0, 0.0, -6.0, false),
            RankingScenario::Jianpin4Plus => Self::new(6.0, 0.0, 0.0, -8.0, false),
            RankingScenario::CleanTwoStepTwoChar => Self::new(4.5, 0.0, 0.0, -6.0, false),
            RankingScenario::Default => Self::new(2.5, 0.0, 0.0, -6.0, false),
        }
    }
}

/// 将竞争计划归类为显式 `RankingScenario`；返回 `None` 表示本轮应跳过神经重排（保持原序）。
pub(crate) fn classify_scenario(
    out: &[Candidate],
    clean_len: usize,
    plan: &CompetitionPlan,
) -> Option<RankingScenario> {
    let top1 = &out[plan.anchor_idx];

    if plan.rare_single_vs_del && !plan.has_ctx {
        return Some(RankingScenario::RareSingleVsDel);
    }
    if plan.single_oov_homophone {
        return Some(RankingScenario::SingleOovHomophone);
    }
    if plan.top1_is_clean_mixed {
        return Some(RankingScenario::CleanMixed);
    }
    if plan.top1_not_clean_has_mixed_rival {
        return Some(RankingScenario::UncleanWithMixedRival);
    }

    if plan.has_ctx {
        return Some(classify_with_context(out, clean_len, plan, top1));
    }

    if plan.top1_is_shrink_ins {
        return Some(RankingScenario::ShrinkIns {
            is_long: plan.top1_chars >= 5,
        });
    }
    if plan.top1_is_exact_plus_abbrev {
        return Some(RankingScenario::ExactPlusAbbrev);
    }

    if plan.top1_chars >= 3 && (plan.top1_chars >= 5 || top1.steps.len() >= 2) {
        return Some(classify_no_ctx_sentence(out, clean_len, plan, top1));
    }

    if top1.steps.len() == 1
        && plan.top1_chars <= 3
        && top1.kind(clean_len) == CandidateKind::CorrectedCandidate
        && top1.evidence.edits.total_typos() > 0
    {
        // ≤3字单步拼音错拼纠错词由编辑距离主导，跳过保护（仅残尾补全放行神经消歧）。
        return None;
    }

    if plan.top1_chars == 3
        && top1.evidence.edits.total_typos() == 0
        && top1.evidence.edits.incomplete_tail > 0
    {
        return Some(RankingScenario::IncompleteTailTri);
    }

    if clean_len == 3
        && top1.steps.len() == 1
        && top1.kind(clean_len) == CandidateKind::JianpinWord
        && top1.steps[0].freq >= 20_000
    {
        return Some(RankingScenario::StrongJianpin3);
    }

    if clean_len >= 4 && top1.kind(clean_len) == CandidateKind::JianpinWord {
        return Some(RankingScenario::Jianpin4Plus);
    }

    if plan.top1_chars == 2 && top1.steps.len() >= 2 && plan.top1_is_clean {
        return Some(RankingScenario::CleanTwoStepTwoChar);
    }

    Some(RankingScenario::Default)
}

fn classify_with_context(
    out: &[Candidate],
    clean_len: usize,
    plan: &CompetitionPlan,
    top1: &Candidate,
) -> RankingScenario {
    if plan.top1_chars == 1 {
        return RankingScenario::CtxSingleChar;
    }
    if plan.top1_is_clean && plan.top1_chars >= 5 {
        return RankingScenario::CtxCleanLongSentence {
            chars: plan.top1_chars,
        };
    }
    if plan.top1_is_exact_plus_abbrev {
        return RankingScenario::CtxExactPlusAbbrev;
    }
    if plan.top1_is_clean && plan.top1_chars <= 4 {
        // 所有具竞争力的短语同首字时，保留词典对低频后半词的区分（如“的阶乘”和“的结成”），
        // 不因断崖落后的异首字噪声项（落后 >12 分）破坏同首字温和权重。
        let first = top1.text.chars().next();
        let top1_score = top1.score();
        let all_competitive_same_first = !plan.top1_is_single_clean
            && plan.slots.len() >= 2
            && out[plan.slots[1]].text.chars().next() == first
            && plan
                .slots
                .iter()
                .skip(1)
                .filter(|&&i| out[i].score() >= top1_score - 12.0)
                .all(|&i| out[i].text.chars().next() == first);
        return if all_competitive_same_first {
            RankingScenario::CtxShortSameFirstChar
        } else {
            RankingScenario::CtxShortPhrase
        };
    }
    if plan.top1_is_shrink_ins {
        return RankingScenario::CtxShrinkIns;
    }
    if plan.top1_chars >= 5 {
        return classify_long_typo(out, plan, top1);
    }
    match clean_len {
        2 => RankingScenario::CtxJianpin2,
        3 => RankingScenario::CtxJianpin3,
        _ => RankingScenario::CtxFallback,
    }
}

fn classify_no_ctx_sentence(
    out: &[Candidate],
    clean_len: usize,
    plan: &CompetitionPlan,
    top1: &Candidate,
) -> RankingScenario {
    let all_clean_full = plan.slots.iter().all(|&i| {
        let e = &out[i].evidence.edits;
        let clean_or_soft_neighbor = e.is_clean()
            || (plan.top1_is_clean && out[i].evidence.long_exact_rival)
            || (plan.top1_is_clean
                && !plan.top1_is_single_clean
                && (3..=4).contains(&plan.top1_chars)
                && e.typo_sub == 1
                && e.total_edits() == 1);
        clean_or_soft_neighbor && out[i].kind(clean_len) != CandidateKind::JianpinWord
    });

    if all_clean_full {
        let same_len = plan
            .slots
            .iter()
            .all(|&i| out[i].text.chars().count() == plan.top1_chars);
        let head_same_len = plan.slots.len() >= 2
            && out[plan.slots[1]].text.chars().count() == plan.top1_chars;
        if same_len {
            RankingScenario::CleanFullSameLen {
                chars: plan.top1_chars,
            }
        } else if plan.top1_chars == 3 && top1.steps.len() >= 2 && head_same_len {
            RankingScenario::CleanFullTriHeadSameLen
        } else if plan.top1_chars >= 5 {
            RankingScenario::CleanFullLongFallback
        } else {
            RankingScenario::Default
        }
    } else if plan.top1_chars >= 5 {
        classify_long_typo(out, plan, top1)
    } else if top1.steps.len() >= 2
        && top1.evidence.edits.total_typos() > 0
        && plan
            .slots
            .iter()
            .skip(1)
            .any(|&i| (top1.evidence.lm_score - out[i].evidence.lm_score) >= 10.0)
    {
        RankingScenario::MultiStepTypoHugeLmGap
    } else {
        RankingScenario::Default
    }
}

fn classify_long_typo(
    out: &[Candidate],
    plan: &CompetitionPlan,
    top1: &Candidate,
) -> RankingScenario {
    let all_same_len = top1.steps.len() >= 2
        && top1.evidence.edits.total_typos() > 0
        && plan
            .slots
            .iter()
            .all(|&i| out[i].text.chars().count() == plan.top1_chars);
    if all_same_len {
        RankingScenario::LongTypoSameLen {
            chars: plan.top1_chars,
        }
    } else {
        RankingScenario::LongTypoMixedLen
    }
}

/// 阶段 2：按声明式场景表决定本轮神经融合参数 `(alpha, lm_damp, ctx_damp, max_neg_diff, local_rescore)`。
pub(crate) fn resolve_blend_profile(
    out: &[Candidate],
    clean_len: usize,
    plan: &CompetitionPlan,
) -> Option<BlendProfile> {
    classify_scenario(out, clean_len, plan).map(BlendProfile::for_scenario)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smallvec::smallvec;
    use tj_core::{CandidateSource, EdgeKind, PathEvidence, PathStep, WordFlags};

    fn dummy_cand(text: &str, end: u16, kind: EdgeKind, steps_count: usize, freq: u32) -> Candidate {
        let mut steps = SmallVec::new();
        for _ in 0..steps_count {
            steps.push(PathStep {
                start: 0,
                end,
                pinyin: "py".to_string(),
                word: text.to_string(),
                kind,
                freq,
            });
        }
        Candidate {
            text: text.to_string(),
            start: 0,
            end,
            steps,
            source: CandidateSource::Sentence,
            flags: WordFlags::COMMON,
            evidence: PathEvidence::default(),
            comment: None,
        }
    }

    fn base_plan(top1_chars: usize) -> CompetitionPlan {
        CompetitionPlan {
            has_ctx: false,
            has_explicit_en_cue: false,
            anchor_idx: 0,
            top1_chars,
            top1_is_clean: true,
            top1_is_single_clean: false,
            rare_single_vs_del: false,
            single_oov_homophone: false,
            top1_is_clean_mixed: false,
            mixed_has_pure_cn_rival: false,
            top1_not_clean_has_mixed_rival: false,
            top1_is_exact_plus_abbrev: false,
            has_long_exact_rival: false,
            learned: false,
            top1_is_shrink_ins: false,
            slots: smallvec![0, 1],
        }
    }

    #[test]
    fn scenario_table_preserves_long_typo_zero_lm_damp_invariant() {
        // 铁律：5+ 字纠错长句绝不衰减静态 .gram（lm_damp == 0.0）。
        let p_same = BlendProfile::for_scenario(RankingScenario::LongTypoSameLen { chars: 7 });
        assert_eq!(p_same.lm_damp, 0.0);
        assert!((p_same.alpha - 11.2).abs() < 1e-9);
        let p_mixed = BlendProfile::for_scenario(RankingScenario::LongTypoMixedLen);
        assert_eq!(p_mixed.lm_damp, 0.0);
        assert_eq!(p_mixed.alpha, 8.0);
    }

    #[test]
    fn scenario_table_classifies_exact_plus_abbrev_and_long_exact_rival() {
        let mut a = dummy_cand("全部删除", 8, EdgeKind::Exact, 2, 10_000);
        let b = dummy_cand("全部市场", 8, EdgeKind::Exact, 2, 10_000);
        let mut plan = base_plan(4);
        plan.top1_is_clean = false;
        plan.top1_is_exact_plus_abbrev = true;
        assert_eq!(
            classify_scenario(&[a.clone(), b.clone()], 8, &plan),
            Some(RankingScenario::ExactPlusAbbrev)
        );
        assert_eq!(
            resolve_blend_profile(&[a.clone(), b.clone()], 8, &plan).unwrap().alpha,
            7.5
        );

        // 长句伪精确终审：竞争对手带 long_exact_rival=true 时，仍归入 CleanFullSameLen。
        a = dummy_cand("你已经汇集了吗", 18, EdgeKind::Exact, 3, 10_000);
        let mut rival = dummy_cand("你已经回家了吗", 18, EdgeKind::Exact, 3, 10_000);
        rival.evidence.edits.typo_del = 1;
        rival.evidence.long_exact_rival = true;
        let mut long_plan = base_plan(7);
        long_plan.has_long_exact_rival = true;
        assert_eq!(
            classify_scenario(&[a, rival], 18, &long_plan),
            Some(RankingScenario::CleanFullSameLen { chars: 7 })
        );
    }

    #[test]
    fn scenario_table_skips_short_single_step_typo_correction() {
        let mut typo = dummy_cand("测试", 4, EdgeKind::TypoSub, 1, 5_000);
        typo.evidence.edits.typo_sub = 1;
        let alt = dummy_cand("侧视", 4, EdgeKind::TypoSub, 1, 1_000);
        let mut plan = base_plan(2);
        plan.top1_is_clean = false;
        assert_eq!(classify_scenario(&[typo, alt], 4, &plan), None);
    }

    #[test]
    fn scenario_table_classifies_context_single_char_and_jianpin() {
        let c1 = dummy_cand("地", 2, EdgeKind::Exact, 1, 50_000);
        let c2 = dummy_cand("的", 2, EdgeKind::Exact, 1, 90_000);
        let mut plan = base_plan(1);
        plan.has_ctx = true;
        assert_eq!(
            classify_scenario(&[c1, c2], 2, &plan),
            Some(RankingScenario::CtxSingleChar)
        );
        let prof = BlendProfile::for_scenario(RankingScenario::CtxSingleChar);
        assert_eq!(prof.ctx_damp, 0.72);
        assert_eq!(prof.alpha, 5.0);

        let jp1 = dummy_cand("鼠标", 2, EdgeKind::Abbrev, 1, 10_000);
        let jp2 = dummy_cand("设备", 2, EdgeKind::Abbrev, 1, 30_000);
        let mut jp_plan = base_plan(2);
        jp_plan.has_ctx = true;
        jp_plan.top1_is_clean = false;
        assert_eq!(
            classify_scenario(&[jp1, jp2], 2, &jp_plan),
            Some(RankingScenario::CtxJianpin2)
        );
    }
}
