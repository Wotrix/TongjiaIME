//! Linear fusion of normalized N-gram scores and NNLM sequence log-prob.
//!
//! `score = alpha * norm_ngram + (1 - alpha) * norm_nnlm + user_boost`
//! where `norm_nnlm` is the length-normalized `nnlm_score` emitted by the slow path.
//! User words, pinned items, explicit scene words (`Special`) and personal boosts keep
//! absolute priority, and the already rendered top-1 candidate is never swapped by an
//! asynchronous result.

use tj_core::{AppDomain, Candidate, CandidateSource, WordFlags};

pub const NNLM_RANK_FEATURE_NAMES: [&str; 12] = [
    "cand_ngram_score",
    "cand_norm_ngram",
    "cand_nnlm_score",
    "cand_user_freq",
    "cand_len_chars",
    "cand_rank",
    "cand_is_clean",
    "cand_has_neural",
    "context_len_chars",
    "input_len_chars",
    "app_code",
    "app_chat",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NnlmFusionPolicy {
    /// Weight of normalized N-gram score in General/Chat domains.
    pub alpha: f64,
    /// Higher N-gram weight (lower NNLM weight) in Code domain.
    pub code_alpha: f64,
    /// Extra additive boost for protected candidates.
    pub user_boost: f64,
    /// Never swap candidate index 0 from an async slow-path result.
    pub protect_top1: bool,
}

impl Default for NnlmFusionPolicy {
    fn default() -> Self {
        Self {
            alpha: 0.55,
            code_alpha: 0.80,
            user_boost: 2.0,
            protect_top1: true,
        }
    }
}

impl NnlmFusionPolicy {
    pub fn effective_alpha(&self, app_domain: AppDomain) -> f64 {
        let raw = if app_domain == AppDomain::Code {
            self.alpha.max(self.code_alpha)
        } else {
            self.alpha
        };
        raw.clamp(0.0, 1.0)
    }

    pub fn nnlm_weight(&self, app_domain: AppDomain) -> f64 {
        1.0 - self.effective_alpha(app_domain)
    }
}

#[inline]
pub fn char_len(text: &str) -> usize {
    text.chars().count()
}

#[inline]
pub fn is_protected_candidate(c: &Candidate) -> bool {
    c.flags.contains(WordFlags::PINNED)
        || c.flags.contains(WordFlags::USER)
        || c.source == CandidateSource::UserDict
        || c.source == CandidateSource::Special
        || c.evidence.personal_delta > 0.0
}

/// 需要整页跳过展示清理/紧凑收缩的强保护候选（置顶、特殊模式或动作指令）。
/// 普通已学词仅享受个体保护，不再连坐禁用整页垃圾清理与紧凑收缩。
#[inline]
pub fn is_page_protected(c: &Candidate) -> bool {
    c.flags.contains(WordFlags::PINNED)
        || c.source == CandidateSource::Special
        || crate::context::is_action(c)
}

/// 该候选自身属于明确的用户选择或直接学过的整词/词对。
/// 排除「多步垃圾拼接仅因其中某一个孤立片段曾被输入而沾上 personal_delta」的假保护。
#[inline]
pub fn is_direct_personal_choice(c: &Candidate) -> bool {
    c.flags.contains(WordFlags::PINNED)
        || c.flags.contains(WordFlags::USER)
        || c.source == CandidateSource::UserDict
        || c.source == CandidateSource::Special
        || c.evidence.personal_pair
        || (c.steps.len() <= 1 && c.evidence.personal_delta > 0.0)
}

/// 借助 UserDb 核验多步候选是否真的拥有用户整串或连续词对学习记录。
pub(crate) fn has_direct_user_support(c: &Candidate, raw: &str, db: &tj_userdb::UserDb) -> bool {
    if is_direct_personal_choice(c) {
        return true;
    }
    if !db.has_any_learning_signals() {
        return false;
    }
    if db.unigram_boost(raw, &c.text) > 0.0 || db.has_user_word(&c.text) {
        return true;
    }
    c.steps.len() >= 2
        && c.steps
            .windows(2)
            .all(|w| db.bigram_boost(&w[0].word, &w[1].word) > 0.0)
}

/// 标记首屏内真正受 UserDb 直接支持的候选，供无 db 上下文的紧凑窗逻辑准确做个体保护。
pub(crate) fn mark_direct_user_support(candidates: &mut [Candidate], raw: &str, db: &tj_userdb::UserDb) {
    if !db.has_any_learning_signals() {
        return;
    }
    for c in candidates {
        if !c.evidence.personal_pair && has_direct_user_support(c, raw, db) {
            c.evidence.personal_pair = true;
        }
    }
}

/// 扣除个人学习加分后的客观总分，避免高个人分的首选人为放大分差误杀合理未学备选。
#[inline]
pub(crate) fn base_score(c: &Candidate) -> f64 {
    c.score() - c.evidence.personal_delta.max(0.0)
}

/// 扣除个人学习加分后的客观内禀排序分。
#[inline]
pub(crate) fn base_intrinsic_ranked_score(c: &Candidate) -> f64 {
    c.intrinsic_ranked_score() - c.evidence.personal_delta.max(0.0)
}

/// Attach `nnlm_score` and reorder the tail (or all candidates if `protect_top1 == false`).
/// Returns true only when the candidate order actually changed.
pub fn apply_linear_fusion(
    candidates: &mut Vec<Candidate>,
    scores: &[Option<f32>],
    app_domain: AppDomain,
    policy: NnlmFusionPolicy,
) -> bool {
    if candidates.is_empty() || scores.len() != candidates.len() {
        return false;
    }
    for (cand, score) in candidates.iter_mut().zip(scores.iter()) {
        let v = (*score)
            .filter(|s| s.is_finite())
            .unwrap_or(0.0);
        cand.evidence.nnlm_score = v;
    }
    if candidates.len() < 2 {
        return false;
    }

    let alpha = policy.effective_alpha(app_domain);
    let nnlm_w = 1.0 - alpha;
    let rank_of = |cand: &Candidate, score: Option<f32>| -> (u8, f64) {
        let protected = is_protected_candidate(cand);
        let len = char_len(&cand.text).max(1) as f64;
        let norm_ngram = cand.score() / len;
        let fused = match score.filter(|s| s.is_finite()) {
            Some(nnlm) => alpha * norm_ngram + nnlm_w * (nnlm as f64),
            None => norm_ngram,
        } + if protected { policy.user_boost } else { 0.0 };
        let tier = if protected { 0u8 } else { 1u8 };
        (tier, fused)
    };

    let start = if policy.protect_top1 { 1 } else { 0 };
    // 迟到的分数只能重排可移动的文字项，不能挪动菜单入口或用户指定的位置。
    let movable: Vec<usize> = (start..candidates.len())
        .filter(|&i| {
            let c = &candidates[i];
            !c.flags.contains(WordFlags::PINNED)
                && crate::vmode::parse_action_tag(c.comment.as_deref()).is_none()
        })
        .collect();
    let mut keys: Vec<_> = movable.iter().map(|&i| {
        let (tier, fused) = rank_of(&candidates[i], scores[i]);
        (tier, fused, i)
    }).collect();
    keys.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.2.cmp(&b.2))
    });
    if keys.iter().map(|k| k.2).eq(movable.iter().copied()) {
        return false;
    }

    // destination 随候选一起交换，固定项的目标始终是原下标。
    let mut destination: Vec<usize> = (0..candidates.len()).collect();
    for (&(_, _, src), &dst) in keys.iter().zip(&movable) {
        destination[src] = dst;
    }
    for i in movable {
        while destination[i] != i {
            let dst = destination[i];
            candidates.swap(i, dst);
            destination.swap(i, dst);
        }
    }
    true
}

/// Feature vector for phase-2 LightGBM LambdaRank, aligned with
/// `experiments/nnlm/train_lambdarank.py::FEATURE_NAMES`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NnlmRankFeatures {
    pub cand_ngram_score: f64,
    pub cand_norm_ngram: f64,
    pub cand_nnlm_score: f64,
    pub cand_user_freq: f64,
    pub cand_len_chars: f64,
    pub cand_rank: f64,
    pub cand_is_clean: f64,
    pub cand_has_neural: f64,
    pub context_len_chars: f64,
    pub input_len_chars: f64,
    pub app_code: f64,
    pub app_chat: f64,
}

impl NnlmRankFeatures {
    pub const NAMES: [&'static str; 12] = NNLM_RANK_FEATURE_NAMES;

    pub fn from_candidate(
        cand: &Candidate,
        rank: usize,
        input_len_chars: usize,
        context_len_chars: usize,
        app_domain: AppDomain,
    ) -> Self {
        let ngram = cand.score();
        let len_chars = char_len(&cand.text).max(1) as f64;
        let nnlm = cand.evidence.nnlm_score as f64;
        let is_clean = if cand.evidence.edits.typo_sub > 0 || cand.evidence.neighbor_alternative {
            0.0
        } else {
            1.0
        };
        Self {
            cand_ngram_score: ngram,
            cand_norm_ngram: ngram / len_chars,
            cand_nnlm_score: nnlm,
            cand_user_freq: cand.evidence.personal_delta.max(0.0),
            cand_len_chars: len_chars,
            cand_rank: rank as f64,
            cand_is_clean: is_clean,
            cand_has_neural: if nnlm != 0.0 { 1.0 } else { 0.0 },
            context_len_chars: context_len_chars as f64,
            input_len_chars: input_len_chars as f64,
            app_code: if app_domain == AppDomain::Code { 1.0 } else { 0.0 },
            app_chat: if app_domain == AppDomain::Chat { 1.0 } else { 0.0 },
        }
    }

    pub fn to_vec(&self) -> [f64; 12] {
        [
            self.cand_ngram_score,
            self.cand_norm_ngram,
            self.cand_nnlm_score,
            self.cand_user_freq,
            self.cand_len_chars,
            self.cand_rank,
            self.cand_is_clean,
            self.cand_has_neural,
            self.context_len_chars,
            self.input_len_chars,
            self.app_code,
            self.app_chat,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smallvec::SmallVec;
    use tj_core::{PathEvidence, PathStep};

    fn make_candidate(text: &str, score: f64, source: CandidateSource, flags: WordFlags) -> Candidate {
        let candidate = Candidate {
            text: text.to_string(),
            start: 0,
            end: 1,
            steps: SmallVec::<[PathStep; 6]>::new(),
            source,
            flags,
            evidence: PathEvidence::default(),
            comment: None,
        };
        let mut c = candidate;
        c.evidence.lm_score = score;
        c
    }

    #[test]
    fn attaches_scores_and_never_swaps_top1() {
        let mut cands = vec![
            make_candidate("甲", -10.0, CandidateSource::Sentence, WordFlags::COMMON),
            make_candidate("乙", -1.0, CandidateSource::Sentence, WordFlags::COMMON),
            make_candidate("丙", -4.0, CandidateSource::Sentence, WordFlags::COMMON),
        ];
        let scores = vec![Some(-8.0), Some(-1.0), Some(-9.0)];
        let changed = apply_linear_fusion(
            &mut cands,
            &scores,
            AppDomain::General,
            NnlmFusionPolicy::default(),
        );
        assert!(!changed);
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, vec!["甲", "乙", "丙"]);
        assert_eq!(cands[0].evidence.nnlm_score, -8.0);
        assert_eq!(cands[1].evidence.nnlm_score, -1.0);
        assert_eq!(cands[2].evidence.nnlm_score, -9.0);
    }

    #[test]
    fn delayed_scores_keep_menu_and_pinned_positions() {
        let menu = crate::vmode::eval_datetime_shortcuts("sj", 2).pop().unwrap();
        let mut cands = vec![
            make_candidate("时间", -1.0, CandidateSource::JianpinDict, WordFlags::COMMON),
            menu,
            make_candidate("世界", -7.0, CandidateSource::JianpinDict, WordFlags::COMMON),
            make_candidate("事件", -2.0, CandidateSource::JianpinDict, WordFlags::PINNED),
            make_candidate("手机", -1.0, CandidateSource::JianpinDict, WordFlags::COMMON),
        ];
        let scores = [Some(-9.0), Some(-20.0), Some(-7.0), Some(-1.0), Some(-1.0)];
        assert!(apply_linear_fusion(
            &mut cands, &scores, AppDomain::General, NnlmFusionPolicy::default(),
        ));
        assert!(crate::vmode::parse_action_tag(cands[1].comment.as_deref()).is_some());
        assert_eq!(cands[2].text, "手机");
        assert_eq!(cands[3].text, "事件");
        assert_eq!(cands[4].text, "世界");
    }

    #[test]
    fn protected_user_word_jumps_to_front_of_tail() {
        let mut cands = vec![
            make_candidate("首", -1.0, CandidateSource::Sentence, WordFlags::COMMON),
            make_candidate("普通甲", -1.0, CandidateSource::Sentence, WordFlags::COMMON),
            make_candidate("自造词", -20.0, CandidateSource::UserDict, WordFlags::USER),
        ];
        let scores = vec![Some(-1.0), Some(-1.0), Some(-15.0)];
        let changed = apply_linear_fusion(
            &mut cands,
            &scores,
            AppDomain::General,
            NnlmFusionPolicy::default(),
        );
        assert!(changed);
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, vec!["首", "自造词", "普通甲"]);
    }

    #[test]
    fn code_domain_downweights_nnlm() {
        let build = || {
            vec![
                make_candidate("首", -1.0, CandidateSource::Sentence, WordFlags::COMMON),
                make_candidate("甲", -2.0, CandidateSource::Sentence, WordFlags::COMMON),
                make_candidate("乙", -4.0, CandidateSource::Sentence, WordFlags::COMMON),
            ]
        };
        let scores = vec![Some(-1.0), Some(-6.0), Some(-1.0)];
        let policy = NnlmFusionPolicy::default();

        let mut general = build();
        let changed_general = apply_linear_fusion(&mut general, &scores, AppDomain::General, policy);
        assert!(changed_general);
        let texts: Vec<&str> = general.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, vec!["首", "乙", "甲"]);

        let mut code = build();
        let changed_code = apply_linear_fusion(&mut code, &scores, AppDomain::Code, policy);
        assert!(!changed_code);
        let texts: Vec<&str> = code.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, vec!["首", "甲", "乙"]);
    }

    #[test]
    fn missing_scores_do_not_boost_candidates() {
        let mut cands = vec![
            make_candidate("首", -1.0, CandidateSource::Sentence, WordFlags::COMMON),
            make_candidate("甲", -2.0, CandidateSource::Sentence, WordFlags::COMMON),
            make_candidate("乙", -8.0, CandidateSource::Sentence, WordFlags::COMMON),
        ];
        let scores = vec![None, Some(-1.0), None];
        let changed = apply_linear_fusion(
            &mut cands,
            &scores,
            AppDomain::General,
            NnlmFusionPolicy::default(),
        );
        assert!(!changed);
        assert_eq!(cands[0].evidence.nnlm_score, 0.0);
        assert_eq!(cands[1].evidence.nnlm_score, -1.0);
        assert_eq!(cands[2].evidence.nnlm_score, 0.0);
    }

    #[test]
    fn score_len_mismatch_is_rejected() {
        let mut cands = vec![
            make_candidate("甲", -1.0, CandidateSource::Sentence, WordFlags::COMMON),
            make_candidate("乙", -2.0, CandidateSource::Sentence, WordFlags::COMMON),
        ];
        let changed = apply_linear_fusion(
            &mut cands,
            &[Some(-1.0)],
            AppDomain::General,
            NnlmFusionPolicy::default(),
        );
        assert!(!changed);
        assert_eq!(cands[0].evidence.nnlm_score, 0.0);
    }

    #[test]
    fn rank_feature_vector_matches_python_feature_order() {
        assert_eq!(NnlmRankFeatures::NAMES.len(), 12);
        let mut cand = make_candidate("测试", -4.0, CandidateSource::Sentence, WordFlags::COMMON);
        cand.evidence.nnlm_score = -2.5;
        cand.evidence.personal_delta = 0.3;
        cand.evidence.neural_raw = -1.0;
        let f = NnlmRankFeatures::from_candidate(&cand, 1, 3, 5, AppDomain::Chat);
        let v = f.to_vec();
        assert_eq!(v.len(), 12);
        assert_eq!(v[0], -4.0);
        assert_eq!(v[1], -2.0);
        assert_eq!(v[2], -2.5);
        assert_eq!(v[3], 0.3);
        assert_eq!(v[4], 2.0);
        assert_eq!(v[5], 1.0);
        assert_eq!(v[6], 1.0);
        assert_eq!(v[7], 1.0);
        assert_eq!(v[8], 5.0);
        assert_eq!(v[9], 3.0);
        assert_eq!(v[10], 0.0);
        assert_eq!(v[11], 1.0);
    }
}
