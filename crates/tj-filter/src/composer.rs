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

    /// 只做一次有上文的简拼补查：6×256 极速粗筛 128 词简拼池，再由 8×448 主模型对 Top-K 精准复核。
    /// 强上下文且主模型明确领先时同步升首选，否则补入前排，不覆盖用户选择或固定槽位。
    fn context_initials(
        out: &mut Vec<Candidate>,
        ctx: &ComposeContext<'_>,
        dict: &TjDict,
        userdb: &UserDb,
        model: &NeuralReranker,
        main_model: &NeuralReranker,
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
        // 先查唯一的明确搭配，命中时不必让模型再评整个简拼桶。
        let mut matches = hits.iter().enumerate()
            .filter(|(_, h)| crate::context::collocation(ctx.context_before, h.word));
        let paired = matches.next().map(|(i, _)| i).filter(|_| matches.next().is_none());
        // 轻度过载分级降级：主机繁忙且主 8×448 已给出可信首选时，跳过耗时的二级 128 词池，保主模型永不熔断。
        if paired.is_none()
            && main_model.is_under_load()
            && crate::context::is_initials_word(&out[0], raw)
            && out[0].evidence.neural_raw >= -4.8
            && out[0].evidence.neural_raw < 0.0
        {
            return;
        }
        // 主模型（8x448）已经对当前简拼整词首选给出极高置信且显著领先时，跳过 128 词二次推理省下 ~8ms。
        if paired.is_none()
            && crate::context::is_initials_word(&out[0], raw)
            && out[0].evidence.neural_raw >= -2.2
            && out[0].evidence.neural_raw < 0.0
        {
            let second_ns = out.iter().skip(1).take(7)
                .filter(|c| c.evidence.neural_raw < 0.0)
                .map(|c| c.evidence.neural_raw)
                .fold(f32::NEG_INFINITY, f32::max);
            if second_ns.is_finite() && out[0].evidence.neural_raw - second_ns >= 1.2 {
                return;
            }
        }
        // 2 字母合法单字音节（如 da->答、an->按）在 4+ 字强中文上文下，允许同一个 8x448 模型
        // 比较高频双字简拼整词（如 答案/按钮）与当前单字；3 字母精确全拼仍严格保护不覆盖。
        let single_char_exact_override = ctx.has_exact_full_cover
            && n == 2
            && out[0].text.chars().count() == 1
            && crate::context::has_han_tail(ctx.context_before, 4);
        let (best, confident) = if let Some(i) = paired {
            (i, true)
        } else {
            let clause_split = crate::context::split_prev_and_current_clause(ctx.context_before);
            let words: Vec<_> = hits.iter().map(|h| h.word).collect();
            let Some(mut fast_scores) = model.score_candidates(ctx.context_before, &words) else { return };
            if fast_scores.len() != hits.len() || fast_scores.iter().any(|s| !s.is_finite()) {
                return;
            }
            // 跨子句复制头回声去偏（6×256 通道）：防止前序已完结子句中的旧词凭复读偏置在简拼池锁首。
            if let Some((prev_clauses, cur_clause)) = clause_split {
                let mut echo_idx: SmallVec<[usize; 6]> = SmallVec::new();
                let mut echo_w: SmallVec<[&str; 6]> = SmallVec::new();
                for (i, &w) in words.iter().enumerate() {
                    if w.chars().count() >= 2 && prev_clauses.contains(w) && !cur_clause.contains(w) {
                        echo_idx.push(i);
                        echo_w.push(w);
                    }
                }
                if !echo_w.is_empty() {
                    if let Some(local_fs) = model.score_candidates(cur_clause, &echo_w) {
                        if local_fs.len() == echo_idx.len() {
                            for (&i, &lfs) in echo_idx.iter().zip(local_fs.iter()) {
                                if lfs.is_finite() {
                                    fast_scores[i] = fast_scores[i].min(lfs + 0.25);
                                }
                            }
                        }
                    }
                }
            }
            let mut fast_best = 0usize;
            let mut fast_runner = f64::NEG_INFINITY;
            for (i, &s) in fast_scores.iter().enumerate().skip(1) {
                if s > fast_scores[fast_best] {
                    fast_runner = fast_scores[fast_best];
                    fast_best = i;
                } else {
                    fast_runner = fast_runner.max(s);
                }
            }
            let f_score = fast_scores[fast_best];
            let f_gap = f_score - fast_runner;
            let f_top0_lead = hits
                .iter()
                .position(|x| x.word == out[0].text)
                .map(|i| f_score - fast_scores[i]);

            // 第一通道：沿用 6×256 简拼专用模型高置信直通（保住 100% 原有准确率与极低延迟）。
            let fast_decision: Option<(usize, bool)> = if single_char_exact_override {
                let single_ns = out[0].evidence.neural_raw as f64;
                let beats_single = f_score >= -3.5
                    && f_gap >= 0.45
                    && (single_ns == 0.0 || f_score >= single_ns + 0.85);
                beats_single.then_some((fast_best, true))
            } else {
                let margin = if hits[fast_best].freq == 0 || (n == 3 && f_score >= -4.5) {
                    0.4
                } else {
                    0.65
                };
                let clearly_beats_top0 = f_score >= -5.6
                    && f_gap >= 0.10
                    && f_top0_lead.is_some_and(|lead| lead >= 1.4);
                if f_gap <= 0.0
                    || (f_score < -3.0 && f_gap < margin && !clearly_beats_top0)
                    || (hits[fast_best].word.ends_with('的') && f_score < -4.0)
                {
                    None
                } else {
                    let top0_main_weak =
                        out[0].evidence.neural_raw == 0.0 || out[0].evidence.neural_raw < -4.2;
                    let beats_current = (f_score >= -3.0 && f_gap >= 0.10
                        || top0_main_weak && f_score >= -5.6 && f_gap >= 0.20)
                        && f_top0_lead.is_some_and(|lead| lead >= 1.8);
                    let beats_weak_unpooled = f_top0_lead.is_none()
                        && f_score >= -4.8
                        && f_gap >= 0.45
                        && (out[0].evidence.neural_raw == 0.0 || out[0].evidence.neural_raw < -5.5);
                    Some((
                        fast_best,
                        beats_current || beats_weak_unpooled || (f_score >= -6.0 && f_gap >= 1.8),
                    ))
                }
            };

            if let Some((b, true)) = fast_decision {
                (b, true)
            } else if !single_char_exact_override
                && hits[fast_best].word == out[0].text
                && f_score >= -3.2
            {
                // 6×256 简拼专家已高置信锁定当前首选（如 进站请出示 + cp -> 车票 -1.72），
                // 直接信任并结束，避免进入第二通道被通用模型的先验去偏误翻。
                return;
            } else {
                // 第二通道：仅当 6×256 未能直接锁胜时，把 Top-12 + out[0..2] 送交 8×448 主模型精准复核，
                // 结合条件概率与贝叶斯先验去偏（PMI）救出被高频泛词压制的语境实词。
                let mut order: Vec<usize> = (0..hits.len()).collect();
                let keep = order.len().min(12);
                order.select_nth_unstable_by(keep - 1, |&a, &b| {
                    fast_scores[b]
                        .partial_cmp(&fast_scores[a])
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                order.truncate(keep);
                order.sort_unstable_by(|&a, &b| {
                    fast_scores[b]
                        .partial_cmp(&fast_scores[a])
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                for cand in out.iter().take(3) {
                    if cand.text.chars().count() == n {
                        if let Some(idx) = hits.iter().position(|h| h.word == cand.text) {
                            if !order.contains(&idx) {
                                order.push(idx);
                            }
                        }
                    }
                }
                let mut shortlist: Vec<&str> = order.iter().map(|&i| hits[i].word).collect();
                let top0_in_order = order.iter().position(|&i| hits[i].word == out[0].text);
                let top0_extra = if top0_in_order.is_none() {
                    shortlist.push(out[0].text.as_str());
                    Some(shortlist.len() - 1)
                } else {
                    None
                };

                let rescued = main_model
                    .score_with_prior(ctx.context_before, &shortlist)
                    .filter(|(ms, ps)| {
                        ms.len() == shortlist.len()
                            && ps.len() == shortlist.len()
                            && ms.iter().all(|v| v.is_finite())
                            && ps.iter().all(|v| v.is_finite())
                    })
                    .and_then(|(mut ms, ps)| {
                        // 跨子句复制头回声去偏（8×448 第二通道）：与 neural.rs 保持唯一一致的去偏语义。
                        if let Some((prev_clauses, cur_clause)) = clause_split {
                            let mut echo_idx: SmallVec<[usize; 6]> = SmallVec::new();
                            let mut echo_w: SmallVec<[&str; 6]> = SmallVec::new();
                            for (i, &w) in shortlist.iter().enumerate() {
                                if w.chars().count() >= 2
                                    && prev_clauses.contains(w)
                                    && !cur_clause.contains(w)
                                {
                                    echo_idx.push(i);
                                    echo_w.push(w);
                                }
                            }
                            if !echo_w.is_empty() {
                                if let Some(local_ms) = main_model.score_candidates(cur_clause, &echo_w) {
                                    if local_ms.len() == echo_idx.len() {
                                        for (&i, &lms) in echo_idx.iter().zip(local_ms.iter()) {
                                            if lms.is_finite() {
                                                ms[i] = ms[i].min(lms + 0.25);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        const PMI_LAMBDA: f64 = 0.45;
                        let mut mb = 0usize;
                        let mut mr = f64::NEG_INFINITY;
                        for i in 1..order.len() {
                            if ms[i] > ms[mb] {
                                mr = ms[mb];
                                mb = i;
                            } else {
                                mr = mr.max(ms[i]);
                            }
                        }
                        let m_idx = order[mb];
                        let m_score = ms[mb];
                        let m_gap = m_score - mr;
                        let top0_pos = top0_in_order.or(top0_extra);
                        let m_top0 = top0_pos.map(|p| ms[p]);
                        let p_top0 = top0_pos.map(|p| ps[p]);
                        let m_lead = m_top0.map(|t0| m_score - t0);
                        let f_top0 = hits
                            .iter()
                            .position(|x| x.word == out[0].text)
                            .map(|i| fast_scores[i]);
                        let f_lead_for_m = f_top0.map(|t0| fast_scores[m_idx] - t0);
                        let top0_has_strong_gram_ctx = out[0].evidence.context_delta >= 3.5;

                        if single_char_exact_override {
                            let ok = (m_score >= -4.8 && m_gap >= 0.45 && m_lead.is_some_and(|l| l >= 1.8))
                                || (m_score >= -3.8 && m_gap >= 0.30 && m_lead.is_some_and(|l| l >= 0.90));
                            return ok.then_some((m_idx, true));
                        }

                        // 常规通道 1~3：基于主模型条件概率与双模型共识（保持高置信精度）
                        if hits[m_idx].word != out[0].text
                            && !(hits[m_idx].word.ends_with('的') && m_score < -3.2)
                        {
                            let m_pmi = m_score - ps[mb];
                            let top0_pmi = m_top0.zip(p_top0).map(|(m0, p0)| m0 - p0);
                            let pmi_lead_m = top0_pmi.map(|p0| m_pmi - p0);

                            // 1) 8×448 压倒性发现 6×256 漏估的高契合语义词（猫粮/电灯/记录等）
                            let main_clear = m_score >= -4.2
                                && (m_gap >= 0.50
                                    || (m_score >= -3.8
                                        && m_gap >= 0.20
                                        && m_lead.is_some_and(|l| l >= 1.50)))
                                && m_lead.is_some_and(|l| l >= 1.35)
                                && f_lead_for_m.is_none_or(|fl| fl >= -0.15);
                            // 2) 双模型达成共识且共同领先 out[0]（如 钥匙：f_lead=+1.91, m_lead=+0.20）
                            let consensus = m_score >= -4.8
                                && (m_gap >= 0.20 || (m_idx == fast_best && m_gap >= 0.14))
                                && ((f_lead_for_m.is_some_and(|fl| fl >= 0.80)
                                    && m_lead.is_some_and(|ml| ml >= 0.15))
                                    || (f_lead_for_m.is_some_and(|fl| fl >= 0.25)
                                        && m_lead.is_some_and(|ml| ml >= 0.65)));
                            // 3) 双模型独立投票一致选中同一个高置信 Top-1（m_idx == fast_best）且语境互信息显著占优
                            let dual_top1_consensus = m_idx == fast_best
                                && m_score >= -4.60
                                && fast_scores[m_idx] >= -5.60
                                && m_pmi >= 1.20
                                && f_lead_for_m.is_some_and(|fl| fl >= 0.08)
                                && m_lead.is_some_and(|ml| ml >= 0.04)
                                && pmi_lead_m.is_some_and(|pl| pl >= 0.45);
                            if main_clear || consensus || dual_top1_consensus {
                                return Some((m_idx, true));
                            }
                        }

                        // 通道 3b：三方证据融合（373MB .gram 强搭配 + 6×256 简拼专家 + 8×448 长上下文主模型）
                        // 1) 6×256 断层 #1 且 .gram 上下文显著高于 out[0]，同时 8×448 打平（如「交给部门+jl -> 经理 vs 记录」）；
                        // 2) .gram 给出碾压性真实语料搭配（ctx >= 4.5 且领先 out[0] >= 2.2）且 8×448 PMI 强正向（如「收拾+wk -> 碗筷」「收拾好+sb -> 书包」）；
                        // 3) 3 字母简拼首项为 2+1 拼凑的「XX+的」助词尾，同池存在共享前 2 字的 3 字整词且 .gram 与 8×448 均具强支撑（如「系好+aqd -> 安全带」）。
                        if let (Some(m0), Some(p0)) = (m_top0, p_top0) {
                            let pmi0 = m0 - p0;
                            let top0_ctx = out[0].evidence.context_delta;
                            let top0_split_de =
                                n == 3 && out[0].steps.len() >= 2 && out[0].text.ends_with('的');
                            let top0_prefix2: String = out[0].text.chars().take(2).collect();

                            // (1) 6×256 断层 #1 + .gram 显著领先 + 8×448 打平
                            if hits[fast_best].word != out[0].text
                                && !(hits[fast_best].word.ends_with('的') && f_score < -4.0)
                                && f_gap >= 0.85
                                && f_top0_lead.is_some_and(|fl| fl >= 0.85)
                            {
                                if let Some(fb_pos) = order.iter().position(|&idx| idx == fast_best) {
                                    let fb_m = ms[fb_pos];
                                    let fb_ctx = out
                                        .iter()
                                        .find(|c| c.text == hits[fast_best].word && c.is_full_coverage(n))
                                        .map_or(0.0, |c| c.evidence.context_delta);
                                    if fb_m >= -5.50
                                        && fb_m >= m0 - 0.25
                                        && fb_ctx >= 3.80
                                        && fb_ctx >= top0_ctx + 0.60
                                    {
                                        return Some((fast_best, true));
                                    }
                                }
                            }

                            // (2) 373MB .gram 碾压搭配 + 8×448 高 PMI 认证，或 (3) 3 字母「XX+的」让位同前缀 3 字整词
                            let mut best_tri: Option<(usize, f64)> = None;
                            for (pos, &idx) in order.iter().enumerate() {
                                let w = hits[idx].word;
                                if w == out[0].text || (w.ends_with('的') && ms[pos] < -3.2) {
                                    continue;
                                }
                                let Some(existing) = out
                                    .iter()
                                    .find(|c| c.text == w && c.is_full_coverage(n) && c.steps.len() == 1)
                                else {
                                    continue;
                                };
                                let c_ctx = existing.evidence.context_delta;
                                let c_m = ms[pos];
                                let c_pmi = c_m - ps[pos];
                                let gram_pmi_win = c_ctx >= 4.50
                                    && c_ctx >= top0_ctx + 2.20
                                    && c_m >= -7.20
                                    && c_m >= m0 - 1.30
                                    && c_pmi >= 0.45
                                    && c_pmi - pmi0 >= 0.35;
                                let split_de_win = top0_split_de
                                    && w.starts_with(top0_prefix2.as_str())
                                    && !w.ends_with('的')
                                    && c_ctx >= top0_ctx
                                    && c_m >= -5.50
                                    && c_m >= m0 - 1.00;
                                if gram_pmi_win || split_de_win {
                                    let rank_score = c_m + 0.45 * c_pmi + 0.25 * c_ctx;
                                    if best_tri.is_none_or(|(_, s)| rank_score > s) {
                                        best_tri = Some((idx, rank_score));
                                    }
                                }
                            }
                            if let Some((idx, _)) = best_tri {
                                return Some((idx, true));
                            }
                        }

                        // 通道 4：贝叶斯先验去偏（d = logP(w|c) + λ·PMI(w;c)）
                        // 消除 128 词简拼池中高频泛词/虚词凭借静态先验垄断首位；
                        // 若 out[0] 有强 .gram 短窗口搭配，则要求长句模型明确证伪 out[0]（pmi0<=-0.50）
                        // 或对新候选给出强长句语义召唤（cand_m>=-4.50 && cand_pmi>=1.20）。
                        if let (Some(m0), Some(p0)) = (m_top0, p_top0) {
                            let pmi0 = m0 - p0;
                            if pmi0 <= 1.15 {
                                let d0 = m0 + PMI_LAMBDA * pmi0;
                                let mut db: Option<usize> = None;
                                let mut db_score = f64::NEG_INFINITY;
                                let mut db_runner = f64::NEG_INFINITY;
                                for i in 0..order.len() {
                                    let w = hits[order[i]].word;
                                    let d = ms[i] + PMI_LAMBDA * (ms[i] - ps[i]);
                                    let eligible = w != out[0].text
                                        && !(w.ends_with('的') && ms[i] < -3.2)
                                        && ms[i] >= -5.80
                                        && (ms[i] - ps[i]) >= 0.30;
                                    if eligible && d > db_score {
                                        if db.is_some() {
                                            db_runner = db_runner.max(db_score);
                                        }
                                        db = Some(i);
                                        db_score = d;
                                    } else if w != out[0].text {
                                        db_runner = db_runner.max(d);
                                    }
                                }
                                if let Some(i) = db {
                                    let cand_idx = order[i];
                                    let cand_m = ms[i];
                                    let cand_pmi = cand_m - ps[i];
                                    let d_lead = db_score - d0;
                                    let d_gap = db_score - db_runner;
                                    let pmi_lead = cand_pmi - pmi0;
                                    let m_diff = cand_m - m0;
                                    let f_cand = fast_scores[cand_idx];
                                    let f_lead = f_top0.map(|t0| f_cand - t0);
                                    let gram_override_ok = !top0_has_strong_gram_ctx
                                        || (p0 >= -4.85 && pmi0 <= -0.50)
                                        || (cand_m >= -4.50 && cand_pmi >= 1.20);
                                    let fast_ok = if m_diff >= 0.50 {
                                        f_cand >= -7.50 && f_lead.is_none_or(|fl| fl >= -2.0)
                                    } else if pmi0 < 0.0 {
                                        // out[0] 被上文明确反对（PMI<0，如 公司/未来）时，放宽 6x256 绝对分下限
                                        f_lead.is_none_or(|fl| fl >= -0.30)
                                    } else {
                                        f_cand >= -7.50 && f_lead.is_none_or(|fl| fl >= -1.25)
                                    };
                                    if gram_override_ok
                                        && d_lead >= 0.25
                                        && d_gap >= 0.12
                                        && pmi_lead >= 0.85
                                        && m_diff >= -0.50
                                        && fast_ok
                                    {
                                        return Some((cand_idx, true));
                                    }
                                }
                            }
                        }

                        if hits[m_idx].word != out[0].text
                            && !(hits[m_idx].word.ends_with('的') && m_score < -3.2)
                            && m_score >= -4.8
                            && m_gap >= 0.35
                            && m_lead.is_some_and(|l| l >= 0.60)
                        {
                            Some((m_idx, false))
                        } else {
                            None
                        }
                    });

                if let Some(res) = rescued {
                    res
                } else if let Some(fd) = fast_decision {
                    fd
                } else {
                    return;
                }
            }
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
        // 仅当上文足够长（连续 3 字或跨逗号累计 4+ 字且尾段 >= 2 字，如「下雨了，带把」）、
        // 最佳词本身可信且明显领先时，允许本轮同步改首选。
        // 不覆盖多字完整读音、个人选择和固定位置，不在 UI 已显示后替换。
        let promote = confident
            && (!ctx.has_exact_full_cover || single_char_exact_override)
            && (crate::context::has_han_tail(ctx.context_before, 3)
                || crate::context::has_han_context(ctx.context_before, 2, 4))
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

        crate::mixed_initials::refine(&mut candidates, ctx, dict, userdb, cfg);

        // Phase B：双拼中英混合词与高频纯英文词统一并入（X3：如小鹤 bvj->B站、upj->U盘，以及 code/node/demo/vite 防展开蒸发）
        if (cfg.shuangpin.is_shuangpin() || cfg.shuangpin.is_yinxing()) && cfg.enable_mixed_english {
            Self::merge_shuangpin_mixed_english(
                &mut candidates,
                ctx.raw_user_input,
                ctx.clean_input,
                ctx.shuangpin_expanded,
                dict,
                userdb,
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
            }
        }
        // 展示层收尾：神经重排之后，清理单字硬拆同音变体，并按长度与后验分差收敛低置信凑句。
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
            if let Some(main_model) = ctx.neural {
                if let Some(model) = main_model.initials_model() {
                    Self::context_initials(&mut out, ctx, dict, userdb, model, main_model);
                }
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
        crate::compound::recover(&mut out, ctx, dict, userdb, cfg);
        crate::chat_initials::recall(&mut out, ctx, dict, userdb, cfg);
        crate::quality::diversify(&mut out, ctx, cfg, userdb);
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
        // 单字配额可能把后排候选移到前面，最后再检查实际可见的候选。
        crate::guesses::prefer_supported_reading(&mut out, ctx, cfg, userdb);
        crate::display_quality::prune(&mut out, ctx, cfg, userdb);
        out
    }

    fn merge_shuangpin_mixed_english(
        candidates: &mut Vec<Candidate>,
        raw_user_input: &str,
        clean_input: &str,
        shuangpin_expanded: bool,
        dict: &TjDict,
        userdb: &UserDb,
        cfg: &EngineConfig,
        policy: &ComposerPolicy,
    ) {
        let mixed_keys = shuangpin::expand_shuangpin_mixed_keys(cfg.shuangpin, raw_user_input);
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

        if let Some((display, freq)) = best_mix {
            if !userdb.is_blocked(raw_user_input, &display)
                && !candidates
                    .iter()
                    .any(|c| c.text == display && c.flags.contains(WordFlags::PINNED))
            {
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
                return;
            }
        }

        // 双拼展开后，若原始纯小写串恰好命中高频纯英文词（如小鹤 code->cuo'de、node->nuo'de、
        // demo->de'mo、vite->zhi'te、make->ma'ke、time->ti'me、data->da'ta），解码器看不到原始英文串；
        // 在此统一补回纯英文备选：高频中文整词稳居 #1，英文克制补入 #2；仅当展开后中文为彻底低连贯拼凑
        // （多步且 lm <= -15.5）且英文极高频（>= 30_000 或品牌大写 >= 5_000）时允许升至 #1。
        if shuangpin_expanded
            && raw_user_input.len() >= 3
            && raw_user_input.len() <= 24
            && raw_user_input.bytes().all(|b| b.is_ascii_lowercase())
        {
            if let Some(hit) = dict.lookup_english_exact(raw_user_input) {
                let has_upper = hit.display.bytes().any(|b| b.is_ascii_uppercase());
                let min_freq = if raw_user_input.len() >= 4 { 500 } else { 3_000 };
                if hit.display.is_ascii()
                    && (hit.freq >= min_freq || (has_upper && hit.freq >= 500))
                    && !userdb.is_blocked(raw_user_input, hit.display)
                    && !candidates
                        .iter()
                        .any(|c| c.text.eq_ignore_ascii_case(hit.display))
                {
                    let top_is_broken_cn = candidates.first().is_some_and(|c| {
                        c.is_full_coverage(clean_input.len())
                            && c.source != CandidateSource::English
                            && !c.flags.contains(WordFlags::USER)
                            && c.steps.len() >= 2
                            && c.evidence.lm_score <= -15.5
                    });
                    let promote_en = !top_is_pinned
                        && top_is_broken_cn
                        && raw_user_input.len() >= 4
                        && (hit.freq >= 3_000 || (has_upper && hit.freq >= 500));
                    let top_score = candidates.first().map(|c| c.score()).unwrap_or(-20.0);
                    let mut ev = PathEvidence::default();
                    ev.lex_score = if promote_en {
                        top_score + 2.0
                    } else {
                        top_score - 0.15
                    };
                    let display = hit.display.to_string();
                    let mut steps = SmallVec::new();
                    steps.push(PathStep {
                        start: 0,
                        end: clean_len,
                        pinyin: display.clone(),
                        word: display.clone(),
                        kind: EdgeKind::English,
                        freq: hit.freq,
                    });
                    let en_cand = Candidate {
                        text: display,
                        start: 0,
                        end: clean_len,
                        steps,
                        source: CandidateSource::English,
                        flags: WordFlags::ENGLISH,
                        evidence: ev,
                        comment: None,
                    };
                    let insert_at = if promote_en {
                        0
                    } else {
                        1.min(candidates.len())
                    };
                    candidates.insert(insert_at, en_cand);
                }
            }
        }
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
