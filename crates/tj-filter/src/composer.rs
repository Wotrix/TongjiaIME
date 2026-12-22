//! 普通拼音的候选编排入口。排序器确定分数、纠错资格和基础顺序，
//! 过滤器处理重复候选与展示项。神经重排和个人建议完成后再核对用户固定位。

use crate::neural::NeuralRerankPolicy;
use smallvec::SmallVec;
use tj_core::{
    shuangpin, Candidate, CandidateSource, EdgeKind, EngineConfig, PathEvidence, PathStep,
    WordFlags,
};
use tj_dict::TjDict;
use tj_lm::NeuralReranker;
use tj_ranker::CandidateRanker;
use tj_userdb::UserDb;

/// 首屏槽位配额与规则阈值统一配置表（未来调权只需改配置，无需四处加补丁）
#[derive(Debug, Clone)]
pub struct ComposerPolicy {
    /// R5：常规中文词下符号最早可插入的 0-based 槽位（4 = 第 5 位，完整同音词较少时紧跟中文词之后）
    pub symbol_min_slot: usize,
    /// R6：精确全拼下首屏（前 9 席）纠错候选数量上限
    pub first_page_typo_cap: usize,
    /// R9：多音节长输入首屏（前 9 席）部分覆盖单字数量上限
    pub first_page_partial_single_cap: usize,
    /// R10：首屏批次最大候选数下限
    pub min_batch_cap: usize,
    /// X3：双拼中英混输词竞争 Top-1 时的单步精确中文词频门槛
    pub shuangpin_mixed_exact_cn_guard_freq: u32,
    /// L5：按需神经重排集中策略与护栏表
    pub neural: NeuralRerankPolicy,
}

impl Default for ComposerPolicy {
    fn default() -> Self {
        Self {
            symbol_min_slot: 4,
            first_page_typo_cap: 1,
            first_page_partial_single_cap: 2,
            min_batch_cap: 96,
            shuangpin_mixed_exact_cn_guard_freq: 10_000,
            neural: NeuralRerankPolicy::default(),
        }
    }
}

/// 编排器输入上下文（显式传递双拼原始串与展开后解码串，杜绝跨层隐式状态）
pub struct ComposeContext<'a> {
    pub raw_user_input: &'a str,
    pub decode_input: &'a str,
    pub clean_input: &'a str,
    pub has_exact_full_cover: bool,
    pub shuangpin_expanded: bool,
    /// 与解码完全相同的清洗后上文，模型缺席时跳过重排。
    pub context_before: &'a str,
    pub neural: Option<&'a NeuralReranker>,
}

pub struct CandidateComposer;

impl CandidateComposer {
    /// 与离线探针共用真实的模型输入，避免对照实验遗漏简拼附表。
    pub fn initials_pool<'a>(raw: &'a str, dict: &'a TjDict, model: &'a NeuralReranker)
        -> Vec<tj_dict::JianpinHit<'a>>
    {
        let mut hits = dict.lookup_jianpin(raw, tj_dict::CONTEXT_JIANPIN_LIMIT);
        // 双声母的重码桶只拿尾部配额补充常用名词，保留至少 72 个原词。
        let indexed = hits.len();
        if raw.len() == 2 && indexed == tj_dict::CONTEXT_JIANPIN_LIMIT {
            let mut seen: rustc_hash::FxHashSet<_> = hits.iter().map(|h| h.word).collect();
            for (word, pinyin) in model.initials_nouns(raw) {
                if seen.insert(word) {
                    hits.push(tj_dict::JianpinHit { word, pinyin, freq: 0 });
                    if hits.len() == indexed + 56 { break; }
                }
            }
            let extra = hits.len() - indexed;
            hits.drain(indexed - extra..indexed);
        }
        hits
    }

    /// 只做一次有上文的简拼补查。通常只补第三位，强上下文才调整首选。
    fn context_initials(
        out: &mut Vec<Candidate>,
        ctx: &ComposeContext<'_>,
        dict: &TjDict,
        userdb: &UserDb,
        model: &NeuralReranker,
    ) {
        let raw = ctx.clean_input;
        let n = raw.len();
        if !(2..=3).contains(&n) || !raw.bytes().all(|b| b.is_ascii_lowercase())
            || raw.starts_with(['v', 'u']) || out.len() < 3
            || ctx.context_before.chars().rev().take(6).filter(|&c| tj_core::is_common_han(c)).nth(1).is_none()
            || out[0].source == CandidateSource::Special || out[0].text.is_ascii()
            || !userdb.pins_for(raw).is_empty() || crate::context::is_action(&out[0])
        {
            return;
        }
        let hits = Self::initials_pool(raw, dict, model);
        if hits.len() < 2 { return; }
        // 先查唯一的明确搭配，命中时不必让小模型再评整个简拼桶。
        let mut matches = hits.iter().enumerate()
            .filter(|(_, h)| crate::context::collocation(ctx.context_before, h.word));
        let paired = matches.next().map(|(i, _)| i).filter(|_| matches.next().is_none());
        let (best, confident) = if let Some(i) = paired {
            (i, true)
        } else {
            let words: Vec<_> = hits.iter().map(|h| h.word).collect();
            let Some(scores) = model.score_candidates(ctx.context_before, &words) else { return };
            if scores.len() != hits.len() { return; }
            let mut best = 0;
            let mut runner_up = f64::NEG_INFINITY;
            for (i, &score) in scores.iter().enumerate() {
                if !score.is_finite() { return; }
                if i == 0 { continue; }
                if score > scores[best] {
                    runner_up = scores[best];
                    best = i;
                } else {
                    runner_up = runner_up.max(score);
                }
            }
            let score = scores[best];
            let gap = score - runner_up;
            let margin = if hits[best].freq == 0 || (n == 3 && score >= -4.5) { 0.5 } else { 0.8 };
            if gap <= 0.0 || (score < -3.0 && gap < margin)
                || (hits[best].word.ends_with('的') && score < -4.0)
            {
                return;
            }
            let beats_current = score >= -3.0 && gap >= 0.1
                && hits.iter().position(|x| x.word == out[0].text)
                    .is_some_and(|i| score - scores[i] >= 1.8);
            (best, beats_current || (score >= -6.0 && gap >= 1.8))
        };
        let mut h = hits[best];
        if h.freq == 0 {
            // 附表只做检索，词形、读音和频次须以当前完整词库为准。
            let py = h.pinyin.replace('\'', "");
            let Some(actual) = dict.lookup_phrase(&py, 128).into_iter().find(|x| x.word == h.word)
                else { return };
            h.freq = actual.freq;
        }
        if h.word.chars().count() != n || !h.word.chars().all(tj_core::is_common_han)
            || h.word.chars().any(crate::s2t::is_traditional_only)
            || userdb.is_blocked(raw, h.word) || userdb.is_blocked(&h.pinyin.replace("'", ""), h.word)
        {
            return;
        }
        // 仅当上文足够长、最佳词本身可信且明显领先时，允许本轮同步改首选。
        // 不覆盖完整读音、个人选择和固定位置，不在 UI 已显示后替换。
        let promote = confident
            && !ctx.has_exact_full_cover
            && crate::context::has_han_tail(ctx.context_before, 4)
            && !crate::context::keep_choice(ctx.context_before, userdb, &out[0])
            && out[0].is_full_coverage(n)
            && !out[0].flags.contains(WordFlags::USER)
            && out[0].source != CandidateSource::UserDict
            && (out[0].source == CandidateSource::JianpinDict
                || !crate::nnlm_fusion::is_protected_candidate(&out[0]));
        let slot = if promote { 0 } else { 2 };
        if crate::context::is_action(&out[slot]) || out[slot].source == CandidateSource::Special {
            return;
        }
        if let Some(i) = out.iter().position(|c| c.text == h.word && !crate::context::is_action(c)) {
            if (i >= 8 || (promote && i > 0)) && out[i].is_full_coverage(n)
                && out[i].source != CandidateSource::Special
                && !out[i].flags.contains(WordFlags::PINNED)
            {
                let delta = out[slot].score() - out[i].score();
                out[i].evidence.add_rule(delta.max(0.0));
                crate::context::move_word(out, i, slot);
            }
            return;
        }
        let end = n as u16;
        let mut evidence = PathEvidence::default();
        evidence.edits.abbrev = n as u8;
        evidence.lex_score = f64::from(h.freq).ln_1p();
        evidence.ranker_delta = out[slot].score() - evidence.lex_score;
        out.push(Candidate {
            text: h.word.to_owned(), start: 0, end,
            steps: smallvec::smallvec![PathStep {
                start: 0, end, pinyin: h.pinyin.to_owned(), word: h.word.to_owned(),
                kind: EdgeKind::Abbrev, freq: h.freq,
            }],
            source: CandidateSource::JianpinDict, flags: WordFlags::COMMON, evidence, comment: None,
        });
        let last = out.len() - 1;
        crate::context::move_word(out, last, slot);
    }

    /// 统一候选编排入口：接管 `rank -> shuangpin_mixed -> filter/slot_compose` 全链路
    pub fn compose(
        mut candidates: Vec<Candidate>,
        ctx: &ComposeContext<'_>,
        dict: &TjDict,
        userdb: &UserDb,
        cfg: &EngineConfig,
        policy: &ComposerPolicy,
    ) -> Vec<Candidate> {
        // Phase A：基础排序、锁位、首屏 Typo/尾字簇限流与用户置顶槽位（X1, X2, R6, X6, R7, R1）
        CandidateRanker::rank_for_input(
            &mut candidates,
            ctx.raw_user_input,
            ctx.clean_input,
            ctx.has_exact_full_cover,
            userdb,
            cfg,
            policy.first_page_typo_cap,
        );

        // Phase B：双拼中英混合词统一并入（X3：如小鹤 bvj->B站、upj->U盘，原散落于 tj-session）
        if (cfg.shuangpin.is_shuangpin() || cfg.shuangpin.is_yinxing()) && cfg.enable_mixed_english {
            Self::merge_shuangpin_mixed_english(
                &mut candidates,
                ctx.raw_user_input,
                ctx.clean_input,
                dict,
                cfg,
                policy,
            );
        }

        // Phase C & D：准入去垃圾、首屏槽位配额（R2–R10, X4–X8）与展示修饰
        // 当神经重排即将运行时，先延迟展示层同族限流（families::group）至 Phase E 之后，
        // 避免同前缀同尾音节的第 3~5 名真语义候选（如 你好笑）在神经模型打分前被提前流放！
        let filter_raw = if ctx.shuangpin_expanded {
            ctx.decode_input
        } else {
            ctx.raw_user_input
        };
        // 仅对短输入（<= 9 字节）且非句末语气词锚点时延迟展示层同族限流至神经重排之后
        // （防止 nihaoxiao 等被提前流放，同时保护 nihaoya 前缀「你好」稳留 Top-5）；
        // 长句（>= 10 字节）保留在神经重排前收束同尾/同读法，防止共享前缀树膨胀拖慢逐键打字延迟。
        let top_ends_with_eos_particle = candidates.first().is_some_and(|c| {
            c.text.chars().last().is_some_and(|ch| {
                let mut buf = [0u8; 4];
                let s: &str = ch.encode_utf8(&mut buf);
                tj_lm::EOS_PARTICLES.contains(&s)
            })
        });
        let defer_family_grouping = cfg.enable_neural_rerank
            && ctx.neural.is_some()
            && ctx.clean_input.len() <= 9
            && !top_ends_with_eos_particle;
        let mut out = crate::CandidateFilter::apply_with_policy_inner(
            candidates,
            filter_raw,
            ctx.clean_input,
            dict,
            userdb,
            cfg,
            policy,
            !defer_family_grouping,
        );

        // Phase E：模型只能重排允许竞争的槽位，不重新引入已过滤的候选。
        if cfg.enable_neural_rerank {
            if let Some(model) = ctx.neural {
                let raw_for_neural = if ctx.shuangpin_expanded {
                    ctx.clean_input
                } else {
                    ctx.raw_user_input
                };
                crate::neural::rerank_with_policy_and_raw(
                    model,
                    &mut out,
                    raw_for_neural,
                    ctx.clean_input,
                    ctx.context_before,
                    userdb,
                    dict,
                    &policy.neural,
                );
                if !cfg.disable_rank_calibration
                    && !ctx.shuangpin_expanded && ctx.raw_user_input == ctx.clean_input
                    && !cfg.shuangpin.is_shuangpin()
                    && !cfg.shuangpin.is_yinxing()
                    && !cfg.shuangpin.is_shape_code()
                {
                    crate::calibration::rerank(&mut out, ctx.clean_input, ctx.context_before, userdb);
                }
            }
        }
        // 展示层收尾：神经重排与校准之后，清理单字硬拆同音变体，并按长度与后验分差收敛低置信凑句。
        if !ctx.shuangpin_expanded && ctx.raw_user_input == ctx.clean_input {
            crate::prune_split_acronym_tails(&mut out, ctx.raw_user_input, userdb);
        }
        crate::prune_single_char_spliced_sentences(&mut out, ctx.clean_input.len());
        crate::prune_post_neural_confidence(&mut out, ctx.clean_input.len(), policy);
        crate::prune_clean_sentence_tail(&mut out, ctx.clean_input.len());
        if defer_family_grouping {
            crate::families::group(&mut out, ctx.clean_input.len());
        }
        if cfg.enable_neural_rerank && !cfg.traditional_mode && !ctx.shuangpin_expanded
            && !cfg.shuangpin.is_shuangpin() && !cfg.shuangpin.is_yinxing()
            && !cfg.shuangpin.is_shape_code() && ctx.raw_user_input == ctx.clean_input
        {
            if let Some(model) = ctx.neural.and_then(NeuralReranker::initials_model) {
                Self::context_initials(&mut out, ctx, dict, userdb, model);
            }
        }
        // 无上文再次输入完整读音时，让刚翻页选过的单字回到首屏。
        // 只移动已通过过滤的一个精确候选，保留前四位，随后再核对置顶位置。
        if cfg.enable_auto_adapt
            && ctx.context_before.is_empty()
            && ctx.has_exact_full_cover
            && ctx.clean_input.len() <= 6
            && out.len() > 5
        {
            if let Some(word) = userdb.recent_deep_single(ctx.clean_input) {
                if let Some(idx) = out.iter().position(|c| {
                    c.steps.len() == 1
                        && c.steps[0].word == word
                        && c.steps[0].kind == EdgeKind::Exact
                        && c.is_full_coverage(ctx.clean_input.len())
                }) {
                    if idx > 4 {
                        out[4..=idx].rotate_right(1);
                    }
                }
            }
        }
        if !cfg.traditional_mode && !ctx.shuangpin_expanded && ctx.raw_user_input == ctx.clean_input
            && cfg.shuangpin == tj_core::ShuangpinScheme::Full
        {
            if ctx.context_before.is_empty() {
                crate::context::prefer_short_english(&mut out, ctx.clean_input, userdb);
            } else {
                crate::context::prefer_existing(&mut out, ctx.clean_input, ctx.context_before, userdb, dict);
            }
        }
        crate::quality::prune(&mut out, ctx, cfg, userdb);
        // 个人建议不参与模型评分。双拼在会话层还会映射回原始键位。
        if !cfg.shuangpin.is_shape_code() {
            let end = if ctx.shuangpin_expanded {
                ctx.clean_input.len()
            } else {
                ctx.raw_user_input.len()
            };
            crate::slots::add_personal(&mut out, userdb, ctx.raw_user_input, ctx.clean_input, end as u16);
        }
        // 神经重排可能删除低分拼接词，个人建议也可能占用固定位。
        crate::slots::restore_pins(&mut out, userdb, ctx.clean_input, cfg.traditional_mode);
        // 神经重排会删掉整句候选却不重跑首屏单字配额，短词（如 zenmeyang/nezha）里被压后的部分单字会左移挤进首屏；
        // 因此在全部展示层重排/分组/置顶完成后，按同一配额规则再治理一次（覆盖 input_len >= 4）。
        if out.len() > 4 && ctx.clean_input.len() >= 4 {
            let single_cap = crate::adaptive_first_page_single_cap(
                &out,
                ctx.clean_input.len(),
                policy.first_page_partial_single_cap,
            );
            crate::cap_first_page_partial_single_chars(
                &mut out,
                ctx.clean_input.len(),
                tj_ranker::HEAD_SIZE,
                single_cap,
            );
        }
        out
    }

    fn merge_shuangpin_mixed_english(
        candidates: &mut Vec<Candidate>,
        raw_user_input: &str,
        clean_input: &str,
        dict: &TjDict,
        cfg: &EngineConfig,
        policy: &ComposerPolicy,
    ) {
        let mixed_keys = shuangpin::expand_shuangpin_mixed_keys(cfg.shuangpin, raw_user_input);
        if mixed_keys.is_empty() {
            return;
        }
        let mut best_mix: Option<(String, u32)> = None;
        for mk in &mixed_keys {
            if let Some(hit) = dict.lookup_english_exact(mk) {
                if hit.display.chars().any(|c| !c.is_ascii()) {
                    let take = match &best_mix {
                        None => true,
                        Some((_, f)) => hit.freq > *f,
                    };
                    if take {
                        best_mix = Some((hit.display.to_string(), hit.freq));
                    }
                }
            }
        }
        let Some((display, freq)) = best_mix else {
            return;
        };

        if candidates.iter().any(|c| c.text == display && c.flags.contains(WordFlags::PINNED)) {
            return;
        }
        let clean_len = clean_input.len() as u16;
        let top_is_pinned = candidates
            .first()
            .is_some_and(|c| c.flags.contains(WordFlags::PINNED));
        let top_is_clean_exact_cn = candidates.first().is_some_and(|c| {
            c.is_full_coverage(clean_input.len())
                && c.evidence.edits.is_clean()
                && c.source != CandidateSource::English
                && c.steps.len() == 1
                && c.steps[0].freq >= policy.shuangpin_mixed_exact_cn_guard_freq
        });
        candidates.retain(|c| c.text != display);
        let top_score = candidates.first().map(|c| c.score()).unwrap_or(-20.0);
        let mut ev = PathEvidence::default();
        ev.lex_score = if !top_is_pinned && !top_is_clean_exact_cn {
            top_score + 5.0
        } else {
            top_score - 0.15
        };
        let mut steps = SmallVec::new();
        steps.push(PathStep {
            start: 0,
            end: clean_len,
            pinyin: display.clone(),
            word: display.clone(),
            kind: EdgeKind::English,
            freq,
        });
        let mix_cand = Candidate {
            text: display,
            start: 0,
            end: clean_len,
            steps,
            source: CandidateSource::English,
            flags: WordFlags::ENGLISH,
            evidence: ev,
            comment: None,
        };
        let insert_at = if !top_is_pinned && !top_is_clean_exact_cn {
            0
        } else {
            1.min(candidates.len())
        };
        candidates.insert(insert_at, mix_cand);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tj_dict::{DictBuildInput, DictBuilder};

    fn empty_dict() -> TjDict {
        let bytes = DictBuilder::build_bytes(DictBuildInput::default()).unwrap();
        TjDict::from_bytes(bytes, false).unwrap()
    }

    fn exact_cand(text: &str, pinyin: &str, end: u16, lm: f64, lex: f64) -> Candidate {
        let mut steps = SmallVec::new();
        steps.push(PathStep {
            start: 0,
            end,
            pinyin: pinyin.to_string(),
            word: text.to_string(),
            kind: EdgeKind::Exact,
            freq: 20_000,
        });
        Candidate {
            text: text.to_string(),
            start: 0,
            end,
            steps,
            source: CandidateSource::Sentence,
            flags: WordFlags::COMMON,
            evidence: PathEvidence {
                lm_score: lm,
                lex_score: lex,
                ..Default::default()
            },
            comment: None,
        }
    }

    #[test]
    fn blocked_words_never_leak_through_decode_snippets_or_personal_entities() {
        let dict = empty_dict();
        let mut db = UserDb::in_memory();
        db.set_snippet_triggers(vec![("ceshi".to_string(), "测试黑名单".to_string())]);
        db.add_personal_entity(tj_userdb::PersonalEntityKind::Email, "ceshi@example.com");
        db.block_word("ceshi", "测试黑名单");
        db.block_word("ceshi", "ceshi@example.com");

        let cands = vec![
            exact_cand("测试黑名单", "ce'shi", 5, -2.0, -0.5),
            exact_cand("测试", "ce'shi", 5, -4.0, -1.0),
        ];
        let ctx = ComposeContext {
            raw_user_input: "ceshi",
            decode_input: "ceshi",
            clean_input: "ceshi",
            has_exact_full_cover: true,
            shuangpin_expanded: false,
            context_before: "",
            neural: None,
        };
        let out = CandidateComposer::compose(
            cands,
            &ctx,
            &dict,
            &db,
            &EngineConfig::default(),
            &ComposerPolicy::default(),
        );
        assert!(
            !out.iter()
                .any(|c| c.text == "测试黑名单" || c.text == "ceshi@example.com"),
            "已屏蔽词绝不能从解码/常用语/个人建议中漏出: {:?}",
            out.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
        assert_eq!(out.first().map(|c| c.text.as_str()), Some("测试"));
    }

    #[test]
    fn pinned_slot_sovereignty_survives_snippets_personal_and_absent_neural() {
        let dict = empty_dict();
        let mut db = UserDb::in_memory();
        db.pin_word("ceshi", "测时", 0);
        db.set_snippet_triggers(vec![("ceshi".to_string(), "快捷常用语".to_string())]);
        db.add_personal_entity(tj_userdb::PersonalEntityKind::Email, "ceshi@example.com");

        let cands = vec![
            exact_cand("测试", "ce'shi", 5, -2.0, -0.5),
            exact_cand("测时", "ce'shi", 5, -9.0, -3.0),
        ];
        let ctx = ComposeContext {
            raw_user_input: "ceshi",
            decode_input: "ceshi",
            clean_input: "ceshi",
            has_exact_full_cover: true,
            shuangpin_expanded: false,
            context_before: "写个",
            neural: None,
        };
        let out = CandidateComposer::compose(
            cands,
            &ctx,
            &dict,
            &db,
            &EngineConfig::default(),
            &ComposerPolicy::default(),
        );
        assert_eq!(
            out.first().map(|c| c.text.as_str()),
            Some("测时"),
            "置顶词必须严格保住目标槽位 0，不受常用语/个人建议或神经缺席影响"
        );
        assert!(out[0].flags.contains(WordFlags::PINNED));
        assert!(out.iter().any(|c| c.text == "测试"));
    }
}
