//! 只在允许竞争的首屏槽位间重排，模型的加载和生命周期由会话管理。
//!
//! 内部严格划分为 4 个职责单一阶段：
//! 1. `select_competition_slots`：只读准入、保护位跳过与竞争槽位挑选；
//! 2. `resolve_blend_profile`：按场景声明式分派融合权重；
//! 3. `score_and_rank`：共享前缀树推理、换键独立检验、同后缀条件去偏与前文净增量护栏；
//! 4. `commit_order_and_prune_tail`：置换写回、受保护死句清退与未重排区尾分单调对齐。

use smallvec::SmallVec;
use tj_core::{
    is_context_echo_stop_char, Candidate, CandidateKind, CandidateSource, EdgeKind, WordFlags,
};
use tj_dict::TjDict;
use tj_lm::{NeuralReranker, NeuralScoreDetail};
use tj_userdb::UserDb;

use crate::neural_policy::{resolve_blend_profile, BlendProfile, CompetitionPlan};
pub use crate::neural_policy::NeuralRerankPolicy;

struct RankedOutcome {
    ranked: SmallVec<[(usize, f64, f64, NeuralScoreDetail); 12]>,
    max_ns: f64,
}

#[inline]
fn is_pure_cjk(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))
}

#[inline]
fn is_mixed_cjk_en(c: &Candidate) -> bool {
    c.steps.len() >= 2
        && c.steps.iter().any(|s| s.kind == EdgeKind::English)
        && c.text
            .chars()
            .any(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))
}

#[inline]
fn is_rerankable_base(c: &Candidate, clean_len: usize) -> bool {
    c.is_full_coverage(clean_len)
        && !c.flags.contains(WordFlags::PINNED)
        && !c.flags.contains(WordFlags::USER)
        && !c.flags.contains(WordFlags::EMOJI)
        && c.source != CandidateSource::English
        && c.source != CandidateSource::EmojiOrSymbol
        // 菜单标签可以和汉字候选同名，但选中后执行动作，不能参与文字重排。
        && crate::vmode::parse_action_tag(c.comment.as_deref()).is_none()
        // 乱拼兜底候选只是无解乱码的保底上屏，不参与神经重排与锚点竞争
        && c.source != CandidateSource::RandMash
}

/// 两个中英混输候选共享完全一致的英文步骤骨架（起止字节与词文本完全相同），仅在汉字部分同音竞争。
fn same_english_skeleton(a: &Candidate, b: &Candidate) -> bool {
    let mut ea = a.steps.iter().filter(|s| s.kind == EdgeKind::English);
    let mut eb = b.steps.iter().filter(|s| s.kind == EdgeKind::English);
    loop {
        match (ea.next(), eb.next()) {
            (Some(sa), Some(sb)) => {
                if sa.start != sb.start || sa.end != sb.end || sa.word != sb.word {
                    return false;
                }
            }
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// 限定为主词典中的全拼整词。词图会合并用户词和普通词，不能仅凭 USER 标记判断自造词；
/// 同时兼容已被解码器按多步路径生成的词典合法整词（如「已经+过+期」的「过期」）。
pub(super) fn known_exact(dict: &TjDict, input: &str, c: &Candidate) -> bool {
    if !c.is_full_coverage(input.len())
        || !c.evidence.edits.is_clean()
        || c.steps.is_empty()
        || !c.steps.iter().all(|s| s.kind == EdgeKind::Exact)
    {
        return false;
    }
    if c.text.chars().count() == 1 {
        // 仅由学习记录补回的单字频率为 1。
        return c.steps.len() == 1 && c.steps[0].word == c.text && c.steps[0].freq > 1;
    }
    dict.phrase_span(input).is_some_and(|(start, count)| {
        (start..start + count.min(64)).any(|i| {
            dict.phrase_entry_at(i)
                .is_some_and(|entry| entry.word == c.text)
        })
    })
}

fn clean_candidate_pinyin(c: &Candidate) -> String {
    c.steps
        .iter()
        .flat_map(|s| s.pinyin.bytes())
        .filter(|b| b.is_ascii_alphabetic())
        .map(|b| b.to_ascii_lowercase() as char)
        .collect()
}

/// 沿用会话上屏学习的前文键。跨标点、重复搭配和自造词均保留原有偏好。
fn can_compare_learned(
    dict: &TjDict,
    db: &UserDb,
    input: &str,
    context: &str,
    top: &Candidate,
) -> bool {
    top.text.chars().count() <= 3
        && !crate::context::keep_choice(context, db, top)
        && known_exact(dict, input, top)
}

/// 比较同音词的每字对数概率差。既要当前语境支持，也要较无上文时有明显改善。
/// 避免把模型本身偏爱的通用词当成前文证据。
fn context_supports(gap: f64, prior_gap: f64, policy: &NeuralRerankPolicy) -> bool {
    gap >= policy.context_override_min_gap
        && gap - prior_gap >= policy.context_override_min_delta_vs_prior
}

/// 阶段 1：只读判定是否触发神经重排，定位锚点并挑选允许参与竞争的槽位。
fn select_competition_slots(
    out: &[Candidate],
    raw_input: &str,
    clean_input: &str,
    context_before: &str,
    userdb: &UserDb,
    dict: &TjDict,
    policy: &NeuralRerankPolicy,
) -> Option<CompetitionPlan> {
    if out.len() < 2 {
        return None;
    }
    let clean_len = clean_input.len();
    let has_explicit_apos = raw_input.contains('\'');
    let has_explicit_en_cue =
        has_explicit_apos || raw_input.bytes().any(|b| b.is_ascii_uppercase());
    // 仅当清洗后的上文真正包含汉字时才算有效中文上文（排除 BOM / 纯数字 / 纯 ASCII / 纯标点伪上文）
    let has_ctx = context_before
        .chars()
        .any(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch));
    // 当 #0 被置顶词、用户自造词、自定义短语、常用语或英文占住时，允许从后续首个可重排全覆盖纯中文项起
    // 对 #anchor..#K 执行常规神经重排，绝不动 #0..#anchor-1 保护项。
    let anchor_idx = if is_rerankable_base(&out[0], clean_len)
        && (is_pure_cjk(&out[0].text) || is_mixed_cjk_en(&out[0]))
    {
        0usize
    } else {
        out.iter()
            .enumerate()
            .skip(1)
            .take(5)
            .find_map(|(i, c)| {
                (is_rerankable_base(c, clean_len) && is_pure_cjk(&c.text)).then_some(i)
            })?
    };

    // 2 字母纯简拼（如 wz/hs/kk/gj/hy/rh/bj/zg）静态词频前 8 席常漏掉极高频口语词（如 还是 #17 / 我这 #9），
    // 扩大重排池至 Top-20，让前缀树一次同台评分，
    // 同时避免第 9 位以后未参与重排的候选出现“分数更高却排在后面”的矛盾！
    let is_two_char_jianpin = clean_len == 2
        && out[anchor_idx].is_full_coverage(clean_len)
        && out[anchor_idx].evidence.edits.abbrev > 0
        && out[anchor_idx].evidence.edits.total_typos() == 0;
    // 通用半拼模式（全拼高频多字词头 + 2~3 字母连续纯简拼尾，如 quanbusc / xuanzehxc / chakanrz / shezhixx）：
    // 严格要求后段全为纯简拼且累计至少 2 个简拼字母（排除仅末尾 1 个声母的正常打字进行态如 qunliaos），
    // 扩大竞争槽位并越过穿插的前缀词/单字，让共享前缀树下的 8×448 做公平条件语义精排。
    let top1_is_exact_plus_abbrev = !out[anchor_idx].evidence.edits.is_clean()
        && out[anchor_idx].evidence.edits.total_typos() == 0
        && out[anchor_idx].evidence.edits.incomplete_tail == 0
        && (out[anchor_idx].evidence.edits.abbrev
            + out[anchor_idx].evidence.edits.zh_ch_sh_abbrev)
            >= 2
        && out[anchor_idx].steps.len() >= 2
        && out[anchor_idx].steps[0].kind == EdgeKind::Exact
        && out[anchor_idx].steps[0].word.chars().count() >= 2
        && out[anchor_idx].steps[1..]
            .iter()
            .all(|s| s.kind.is_abbrev())
        && out[anchor_idx].text.chars().count() >= 4;
    let top_k = if clean_len == 2 && (has_ctx || is_two_char_jianpin) {
        out.len().min(20)
    } else if top1_is_exact_plus_abbrev {
        out.len().min(24)
    } else {
        out.len().min(8)
    };

    let top1_is_clean = out[anchor_idx].evidence.edits.is_clean();
    let top1_is_single_clean = top1_is_clean && out[anchor_idx].steps.len() == 1;
    // 空前文下，单步「声母+全拼」且语料校准词频已达 2000 的词典首选（如 nbang→那帮、wshui→温水）
    // 已有可靠词频先验，不允许神经模型在无上下文时用轻微语义偏好把它翻到同形单步简拼词后面；
    // 低频首选（如 bgang→别杠 freq=1080）及多步简拼（如 wosni→我说你）仍正常参与神经复核。
    let top1_is_strong_jp_single = !has_ctx
        && anchor_idx == 0
        && clean_len >= 4
        && out[0].matches_initial_and_syllable(clean_input)
        && out[0].steps[0].freq >= 2_000;
    if top1_is_strong_jp_single {
        return None;
    }
    let protect_mixed = !has_ctx && out[anchor_idx].matches_initial_and_syllable(clean_input);
    // .gram OOV/专名地板分复核（第一性原理：校准词频倒挂判定）：
    // 当同音零错单步词的阶段 1 语料校准词频不低于 Top-1（如 社死 952 > 射死 495、眉山 1269 >= 没删 1263），
    // 却因 .gram 漏收/低估导致静态 LM 明显落后（>=1.2 分且 <= oov_rival_max_lm）时，放行神经复核；
    // 真实词频更低的普通同音词（如 道长 < 到账、问津 < 文金）绝不误触发，零额外延迟。
    let has_oov_exact_homophone = !has_ctx
        && top1_is_single_clean
        && out[anchor_idx].text.chars().count() >= 2
        && out[anchor_idx].evidence.lm_score >= policy.oov_top1_min_lm
        && out.iter().skip(anchor_idx + 1).take(5).any(|c| {
            c.is_full_coverage(clean_len)
                && is_pure_cjk(&c.text)
                && c.steps.len() == 1
                && c.steps[0].freq >= 800
                && c.steps[0].freq >= out[anchor_idx].steps[0].freq
                && c.evidence.edits.is_clean()
                && c.evidence.lm_score <= policy.oov_rival_max_lm
                && c.evidence.lm_score <= out[anchor_idx].evidence.lm_score - 1.2
                && c.evidence.lex_score
                    >= out[anchor_idx].evidence.lex_score - policy.oov_rival_lex_slack
        });
    // 冷门 2~3 字单步整词（如 wenjin -> 文金）遇到紧随的超高频单键漏字词（如 文件 f>=30000）时，
    // 无论有无中文上文均放行神经模型复核（由带真实上文的 8×448 模型裁决）；
    // 若精确全拼已有强 OOV 同音词（如 shesi -> 社死）或漏字词非超高频词（如 设施 f=11119），绝不让错拼反杀精确全拼！
    let rare_single_vs_del = !has_explicit_apos
        && top1_is_single_clean
        && !has_oov_exact_homophone
        && out[anchor_idx].steps[0].freq < policy.rare_single_max_freq
        && out[anchor_idx].text.chars().count() >= 2
        && out.iter().skip(anchor_idx + 1).take(5).any(|c| {
            c.is_full_coverage(clean_len)
                && is_pure_cjk(&c.text)
                && c.correction_cost().is_single_del_high_freq
                && c.steps[0].freq >= 30_000
        });
    let single_oov_homophone = has_oov_exact_homophone && !rare_single_vs_del;
    if !has_ctx && top1_is_single_clean && !rare_single_vs_del && !single_oov_homophone {
        return None;
    }

    let top1_chars = out[anchor_idx].text.chars().count();
    let top1_is_clean_mixed = anchor_idx == 0 && top1_is_clean && is_mixed_cjk_en(&out[0]);
    // 纯小写无显式撇号/大写的自动混输（如 zanamd -> 咱AMD）若存在纯中文零错多字整词竞争（如 咋那么多），
    // 允许纯中文整词与自动混输同台接受 8x448 神经评分，防止低连贯度伪混输靠 lm_damp 补贴碾压纯中文真词。
    let mixed_has_pure_cn_rival = top1_is_clean_mixed
        && !has_explicit_en_cue
        && out[0].steps.len() == 2
        && out[0]
            .steps
            .iter()
            .any(|s| s.kind != EdgeKind::English && s.word.chars().count() == 1)
        && out.iter().skip(1).take(12).any(|c| {
            c.is_full_coverage(clean_len)
                && is_pure_cjk(&c.text)
                && c.steps.len() == 1
                && c.evidence.edits.total_typos() == 0
                && c.text.chars().count() >= 3
        });
    // 当 Top-1 含简拼/错拼且后排存在零错零简拼的高频中英混输时，放行双方同台 PK。
    // 长句需扫完全部候选，避免干净混输项被 families::group 推至单字区之后而漏检。
    let mixed_probe_limit = if clean_len >= 10 { out.len() } else { 16 };
    let top1_not_clean_has_mixed_rival = anchor_idx == 0
        && !top1_is_clean
        && !top1_is_clean_mixed
        && out.iter().skip(1).take(mixed_probe_limit).any(|c| {
            c.is_full_coverage(clean_len)
                && c.evidence.edits.total_typos() == 0
                && c.evidence.edits.abbrev == 0
                && c.evidence.edits.zh_ch_sh_abbrev == 0
                && is_mixed_cjk_en(c)
                && c.steps.iter().any(|s| {
                    s.kind == EdgeKind::English
                        && ((s.word.len() >= 4 && s.freq >= 5_000)
                            || (s.word.len() == 3 && s.freq >= 100_000))
                })
        });

    let top1_ends_with_particle = out[anchor_idx].text.chars().last().is_some_and(|ch| {
        matches!(ch, '了' | '吗' | '呢' | '吧' | '啊' | '呀' | '哦' | '嘛' | '啦')
    });
    let allow_soft_neighbor_pool = top1_is_clean
        && !top1_is_single_clean
        && !top1_ends_with_particle
        && !rare_single_vs_del
        && (3..=4).contains(&top1_chars);
    let allow_long_exact_rival_pool = top1_is_clean && !top1_is_single_clean && top1_chars >= 5;
    let effective_top_k = if allow_soft_neighbor_pool {
        top_k.max(12)
    } else if allow_long_exact_rival_pool {
        top_k.max(10)
    } else if top1_not_clean_has_mixed_rival {
        top_k.max(10)
    } else {
        top_k
    };
    let mut slots: SmallVec<[usize; 20]> = SmallVec::new();
    // 长句（>=10 字母且 >=4 字）或简拼 vs 混输 PK 扫完全部候选以找回被 families::group 顺延至单字区后的全覆盖整句
    // （仍受 effective_top_k 槽位封顶，仅多遍历十余个内存条目，零推理膨胀）；
    // 半拼模式（全拼+简拼）越过中间穿插的前缀/单字扫描前 48 项；短多步软邻键竞争保持原有扫描窗口。
    let scan_limit = if (clean_len >= 10 && top1_chars >= 4)
        || top1_not_clean_has_mixed_rival
        || top1_is_exact_plus_abbrev
    {
        out.len()
    } else if top1_is_clean_mixed {
        out.len().min(24)
    } else if allow_soft_neighbor_pool {
        out.len().min(28)
    } else {
        out.len().min(effective_top_k + anchor_idx)
    };
    let mut soft_neighbor_deferred: SmallVec<[usize; 12]> = SmallVec::new();
    let mut long_exact_deferred: SmallVec<[usize; 4]> = SmallVec::new();
    let mut two_step_hp_deferred: SmallVec<[usize; 12]> = SmallVec::new();
    for (i, c) in out.iter().enumerate().take(scan_limit).skip(anchor_idx) {
        let text_ok = if rare_single_vs_del && !has_ctx {
            is_pure_cjk(&c.text) && (i == anchor_idx || c.correction_cost().is_single_del_high_freq)
        } else if single_oov_homophone {
            is_pure_cjk(&c.text)
                && c.steps.len() == 1
                && c.evidence.edits.is_clean()
                && c.text.chars().count() == top1_chars
                && (i == anchor_idx
                    || c.evidence.lex_score
                        >= out[anchor_idx].evidence.lex_score - policy.oov_rival_lex_slack)
        } else if top1_is_clean_mixed {
            (is_mixed_cjk_en(c)
                && c.evidence.edits.is_clean()
                && c.text.chars().count() == top1_chars
                && same_english_skeleton(&out[anchor_idx], c))
                || (mixed_has_pure_cn_rival
                    && is_pure_cjk(&c.text)
                    && c.steps.len() == 1
                    && c.evidence.edits.total_typos() == 0
                    && c.text.chars().count() >= 3)
        } else if top1_not_clean_has_mixed_rival {
            is_pure_cjk(&c.text)
                || (is_mixed_cjk_en(c)
                    && (i == anchor_idx
                        || (c.evidence.edits.total_typos() == 0
                            && c.evidence.edits.abbrev == 0
                            && c.evidence.edits.zh_ch_sh_abbrev == 0)))
        } else {
            is_pure_cjk(&c.text)
        };
        if is_rerankable_base(c, clean_len) && text_ok {
            if i > anchor_idx {
                // 三字以内沿用短纠错词的单键优先策略，较长组合保留语义复核机会。
                if top1_chars <= 3
                    && out[anchor_idx].evidence.edits.total_typos() == 1
                    && c.steps.len() == 1
                    && c.evidence.edits.total_typos() == 2
                    && c.evidence.rule_delta() < 0.0
                    && c.text.chars().count() == top1_chars
                {
                    continue;
                }
                // 空前文下不要把“你追/拿准/那帮”这类单步「声母+全拼」词典词重排到改过键或两步拆字碎片（你+准/你+帮）之后。
                if protect_mixed
                    && (c.evidence.edits.typo_sub > 0
                        || (out[anchor_idx].steps.len() == 1 && c.steps.len() >= 2))
                {
                    continue;
                }
                let is_soft_neighbor = allow_soft_neighbor_pool
                    && c.evidence.soft_neighbor_rival
                    && c.text.chars().count() == top1_chars;
                let is_long_exact_rival = allow_long_exact_rival_pool
                    && c.evidence.long_exact_rival
                    && c.evidence.edits.total_typos() == 1
                    && c.evidence.edits.total_edits() == 1
                    && c.steps.len() >= 2;
                let allow_rare_del_rival = rare_single_vs_del
                    && c.correction_cost().is_single_del_high_freq
                    && c.steps.first().is_some_and(|s| s.freq >= 30_000);
                if top1_is_clean
                    && !allow_rare_del_rival
                    && !mixed_has_pure_cn_rival
                    && !c.evidence.edits.is_clean()
                    && !is_soft_neighbor
                    && !is_long_exact_rival
                    && !tj_ranker::can_challenge_exact(&out[anchor_idx], c, has_ctx)
                {
                    continue;
                }
                // 软竞争池中，零错候选优先占槽，1-edit 候选暂存，避免挤出零错精确候选。
                if is_soft_neighbor && !c.evidence.neighbor_alternative {
                    if soft_neighbor_deferred.len() < 8 {
                        soft_neighbor_deferred.push(i);
                    }
                    continue;
                }
                if is_long_exact_rival {
                    if long_exact_deferred.len() < 2 {
                        long_exact_deferred.push(i);
                    }
                    continue;
                }
                // 半拼扩池时跳过错拼候选、缩水短词及单字残尾拼凑，把槽位留给同等完整字数的合法半拼搭配；
                // 当锚点本身为 2 步（如 全部+市场）时，跳过 3+ 步纯单字拆拼碎片（如 全部+是+处）。
                if top1_is_exact_plus_abbrev
                    && (c.evidence.edits.total_typos() > 0
                        || c.evidence.edits.incomplete_tail > 0
                        || c.text.chars().count() < top1_chars
                        || (out[anchor_idx].steps.len() == 2
                            && c.steps.len() >= 3
                            && c.steps[1..].iter().all(|s| s.word.chars().count() == 1)))
                {
                    continue;
                }
                // 跨上屏边界的词常被拆开（如「放」+「假了」）。有中文上文时
                // 允许等长无错分词参与消歧，仍排除多字硬拆（如 动效 → 东西奥）。
                if top1_is_single_clean
                    && !rare_single_vs_del
                    && c.steps.len() != 1
                    && c.text.chars().count() != top1_chars
                {
                    continue;
                }
            }
            let top1_hp_is_two_step =
                top1_is_exact_plus_abbrev && out[anchor_idx].steps.len() == 2;
            let clean_cap = if allow_soft_neighbor_pool {
                6
            } else if allow_long_exact_rival_pool {
                8
            } else if top1_is_exact_plus_abbrev {
                if top1_hp_is_two_step {
                    effective_top_k
                } else {
                    12
                }
            } else {
                effective_top_k
            };
            if slots.len() < clean_cap {
                slots.push(i);
            } else if top1_is_exact_plus_abbrev
                && !top1_hp_is_two_step
                && c.steps.len() == 2
                && c.steps[0].kind == EdgeKind::Exact
                && c.steps[1].kind.is_abbrev()
                && two_step_hp_deferred.len() < 12
            {
                // 3 步半拼锚点（如 选择+和+消除）时，保留 12 个专属席位给 2 步整词搭配（Exact词 + 整词简拼），
                // 避免全部席位被 3 步高频虚词笛卡尔积占满。
                two_step_hp_deferred.push(i);
            }
            if slots.len() >= clean_cap {
                if !allow_soft_neighbor_pool
                    && !allow_long_exact_rival_pool
                    && !(top1_is_exact_plus_abbrev && !top1_hp_is_two_step)
                {
                    break;
                }
                if allow_soft_neighbor_pool && soft_neighbor_deferred.len() >= 8 {
                    break;
                }
                if allow_long_exact_rival_pool && long_exact_deferred.len() >= 2 {
                    break;
                }
                if top1_is_exact_plus_abbrev && !top1_hp_is_two_step && two_step_hp_deferred.len() >= 12 {
                    break;
                }
            }
        }
    }
    if top1_is_exact_plus_abbrev && !two_step_hp_deferred.is_empty() {
        for idx in two_step_hp_deferred {
            if slots.len() >= effective_top_k {
                break;
            }
            slots.push(idx);
        }
        slots.sort_unstable();
    }
    if allow_soft_neighbor_pool && !soft_neighbor_deferred.is_empty() {
        for idx in soft_neighbor_deferred {
            if slots.len() >= effective_top_k {
                break;
            }
            slots.push(idx);
        }
        // 保持 slots 下标单调递增（anchor_idx 仍在 slots[0]），确保写回重排槽位不越界不乱序。
        slots.sort_unstable();
    }
    let mut has_long_exact_rival = false;
    if allow_long_exact_rival_pool && !long_exact_deferred.is_empty() {
        for idx in long_exact_deferred {
            if slots.len() >= effective_top_k {
                break;
            }
            slots.push(idx);
            has_long_exact_rival = true;
        }
        slots.sort_unstable();
    }
    if slots.len() < 2 || slots[0] != anchor_idx {
        return None;
    }

    // 同步检查原始输入与候选实际全拼的个人习惯保护：
    // 近期学习词与多次高频词受保护，长期衰减殆尽的单次偶发旧词不再永久阻断语境重排。
    let top1_full_py: String = out[anchor_idx]
        .steps
        .iter()
        .flat_map(|s| s.pinyin.bytes())
        .filter(|b| b.is_ascii_alphabetic())
        .map(|b| b.to_ascii_lowercase() as char)
        .collect();
    let learned = userdb.unigram_boost(clean_input, &out[anchor_idx].text)
        >= policy.learned_protect_threshold
        || (!top1_full_py.is_empty()
            && top1_full_py != clean_input
            && userdb.unigram_boost(&top1_full_py, &out[anchor_idx].text)
                >= policy.learned_protect_threshold);
    if learned {
        // 简拼按完整读音学习过的普通词也可以比较。复用同一轮有/无上文的
        // 评分，只有语境带来的净优势足够大才允许换首选（允许 2+ 字及跨逗号中文上文，
        // 防止日常已学高频词锁死「放下+sj / 下雨了，带把+ys」等明确语境）。
        let short_initials = (2..=3).contains(&clean_len)
            && raw_input == clean_input
            && crate::context::has_han_context(context_before, 2, 2)
            && crate::context::is_initials_word(&out[anchor_idx], clean_input)
            && !crate::context::keep_choice(context_before, userdb, &out[anchor_idx])
            && userdb.pins_for(clean_input).is_empty();
        if short_initials {
            slots.retain(|&mut i| crate::context::is_initials_word(&out[i], clean_input));
        } else {
            if !has_ctx
                || top1_full_py != clean_input
                || !can_compare_learned(dict, userdb, clean_input, context_before, &out[anchor_idx])
            {
                return None;
            }
            slots.retain(|&mut i| {
                i == anchor_idx
                    || (out[i].text.chars().count() == top1_chars
                        && known_exact(dict, clean_input, &out[i])
                        && clean_candidate_pinyin(&out[i]) == top1_full_py)
            });
        }
        if slots.len() < 2 {
            return None;
        }
    }

    // 检测 Top-1 是否为吞字缩水纠错词（如 dalhenduo -> 大很多），而后续存在字数更完整的零错拼混拼词
    let top1_is_shrink_ins = out[anchor_idx].evidence.edits.typo_ins > 0
        && slots.iter().skip(1).any(|&i| {
            out[i].evidence.edits.total_typos() == 0 && out[i].text.chars().count() > top1_chars
        });

    Some(CompetitionPlan {
        has_ctx,
        has_explicit_en_cue,
        anchor_idx,
        top1_chars,
        top1_is_clean,
        top1_is_single_clean,
        rare_single_vs_del,
        single_oov_homophone,
        top1_is_clean_mixed,
        mixed_has_pure_cn_rival,
        top1_not_clean_has_mixed_rival,
        top1_is_exact_plus_abbrev,
        has_long_exact_rival,
        learned,
        top1_is_shrink_ins,
        slots,
    })
}

/// 只有竞争项都以同一硬件缩写开头时，才向中文模型提供其中文含义。
/// 替换仅用于比较中文后缀，显示、分词、上屏和用户学习仍使用原文。
fn hardware_context(top: &Candidate) -> Option<(&str, &'static str)> {
    let first = top.steps.first()?;
    if first.kind != EdgeKind::English || top.steps.len() < 2 {
        return None;
    }
    let term = first.word.as_str();
    let noun = match term {
        "GPU" => "显卡",
        "CPU" => "处理器",
        "RAM" => "内存",
        "SSD" => "固态硬盘",
        "HDD" => "硬盘",
        _ => return None,
    };
    Some((term, noun))
}

/// 阶段 3：执行共享前缀树推理、独立换键校验、条件衔接去偏与前文净增益护栏，返回排好序的槽位结果。
fn score_and_rank(
    clean_input: &str,
    neural: &NeuralReranker,
    out: &[Candidate],
    context_before: &str,
    plan: &mut CompetitionPlan,
    profile: BlendProfile,
    policy: &NeuralRerankPolicy,
) -> Option<RankedOutcome> {
    let top1 = &out[plan.anchor_idx];

    // 同后缀首词先验去偏准备：并入同一次共享前缀树前向，零额外推理调用、不破坏 KV Cache。
    let mut debias_prefix_chars: usize = 0;
    let mut debias_prefix_slots: SmallVec<[(usize, usize); 8]> = SmallVec::new();
    let (mut details, texts_len, prior) = {
        let hardware = hardware_context(top1).filter(|(term, _)| {
            !plan.learned && plan.slots.iter().all(|&i| {
                out[i].text.starts_with(term) && same_english_skeleton(top1, &out[i])
            })
        });
        let translated: SmallVec<[String; 8]>;
        let mut texts: SmallVec<[&str; 20]> = if let Some((term, noun)) = hardware {
            translated = plan.slots.iter().map(|&i| {
                format!("{noun}{}", &out[i].text[term.len()..])
            }).collect();
            translated.iter().map(String::as_str).collect()
        } else {
            plan.slots.iter().map(|&i| out[i].text.as_str()).collect()
        };
        if hardware.is_none() && !plan.has_ctx && profile.local_rescore && top1.steps.len() >= 2 {
            let p_chars = top1.steps[0].word.chars().count();
            if (2..=3).contains(&p_chars) && plan.top1_chars >= p_chars + 2 {
                if let Some((top1_split, _)) = top1.text.char_indices().nth(p_chars) {
                    let top1_pref = &top1.text[..top1_split];
                    let top1_tail = &top1.text[top1_split..];
                    let mut rivals: SmallVec<[(usize, &str); 8]> = SmallVec::new();
                    for (slot_pos, &cand_idx) in plan.slots.iter().enumerate().skip(1) {
                        let c = &out[cand_idx];
                        if c.text.chars().count() == plan.top1_chars {
                            if let Some((c_split, _)) = c.text.char_indices().nth(p_chars) {
                                let c_pref = &c.text[..c_split];
                                let c_tail = &c.text[c_split..];
                                // 三字首词比较时避免切开更短的词组，否则人为截断
                                // “我也想”会把“我也 + 像”的低前缀分当成语义优势。
                                if (p_chars == 2 || c.steps.first().is_some_and(|step| step.word.starts_with(c_pref)))
                                    && c_tail == top1_tail
                                    && c_pref != top1_pref
                                    && c_pref.chars().last() != top1_pref.chars().last()
                                {
                                    rivals.push((slot_pos, c_pref));
                                }
                            }
                        }
                    }
                    if !rivals.is_empty() {
                        debias_prefix_chars = p_chars;
                        let top1_pref_score_idx = texts.len();
                        texts.push(top1_pref);
                        debias_prefix_slots.push((0, top1_pref_score_idx));
                        for (slot_pos, c_pref) in rivals {
                            let idx_in_texts = texts.len();
                            texts.push(c_pref);
                            debias_prefix_slots.push((slot_pos, idx_in_texts));
                        }
                    }
                }
            }
        }

        let texts_len = texts.len();
        if plan.learned {
            let (det, prior) = neural.score_with_prior_detailed(context_before, &texts)?;
            let prior_means: Vec<f64> = prior.into_iter().map(|d| d.mean).collect();
            (det, texts_len, Some(prior_means))
        } else {
            let det = neural.score_candidates_detailed(
                if plan.has_ctx { context_before } else { "" },
                &texts,
            )?;
            (det, texts_len, None)
        }
    };
    if details.len() != texts_len {
        return None;
    }

    // 跨子句复制头回声去偏（Copy-Head Echo Debiasing）：
    // 当上文包含已完结的前序子句（如「放下手机，给自己留点时间，去看更大的」）且候选池中存在
    // 已在前序子句出现、未在当前子句出现的 2+ 字词（如 手机/时间）时，用当前子句局部评分封顶其跨句复制红利，
    // 防止 Transformer 复读偏置反杀当前子句的新语义词（世界），同时完整保留正常共指复现（局部本就高分）。
    if plan.has_ctx && (2..=3).contains(&plan.top1_chars) {
        if let Some((prev_clauses, cur_clause)) =
            crate::context::split_prev_and_current_clause(context_before)
        {
            let mut echo_pos: SmallVec<[usize; 6]> = SmallVec::new();
            let mut echo_words: SmallVec<[&str; 6]> = SmallVec::new();
            for (pos, &cand_idx) in plan.slots.iter().enumerate() {
                let w = out[cand_idx].text.as_str();
                if w.chars().count() >= 2 && prev_clauses.contains(w) && !cur_clause.contains(w) {
                    echo_pos.push(pos);
                    echo_words.push(w);
                }
            }
            if !echo_words.is_empty() {
                if let Some(local_scores) = neural.score_candidates(cur_clause, &echo_words) {
                    if local_scores.len() == echo_pos.len() {
                        for (&pos, &local_ns) in echo_pos.iter().zip(local_scores.iter()) {
                            if local_ns.is_finite() {
                                let capped = details[pos].mean.min(local_ns + 0.25);
                                details[pos].mean = capped;
                            }
                        }
                    }
                }
            }
        }
    }

    // 神经模型必须独立支持换键备选；证据不足时移除备选分数，避免影响其余项归一化。
    if plan.top1_is_clean {
        if let Some(pos) = plan
            .slots
            .iter()
            .position(|&i| out[i].evidence.neighbor_alternative)
        {
            let clean_max = details[..plan.slots.len()]
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != pos)
                .map(|(_, d)| d.mean)
                .fold(f64::NEG_INFINITY, f64::max);
            let best_clean_idx = details[..plan.slots.len()]
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != pos)
                .max_by(|a, b| {
                    a.1.mean
                        .partial_cmp(&b.1.mean)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(i, _)| i);
            let beats_anchor_and_noncredible_rival = details[pos].mean
                >= details[0].mean + policy.neighbor_alt_min_lead
                && details[pos].mean >= clean_max + 0.7
                && best_clean_idx.is_some_and(|bi| {
                    bi != 0
                        && out[plan.slots[bi]].evidence.lm_score <= -18.5
                        && out[plan.slots[pos]].intrinsic_score() >= out[plan.slots[bi]].intrinsic_score() + 3.0
                });
            if details[pos].mean < clean_max + policy.neighbor_alt_min_lead
                && !beats_anchor_and_noncredible_rival
            {
                if plan.slots.len() == 2 {
                    return None;
                }
                plan.slots.remove(pos);
                details.remove(pos);
                // 同步修正 debias_prefix_slots 中的槽位下标与尾部前向分数下标，防止越界。
                debias_prefix_slots.retain(|&mut (sp, _)| sp != pos);
                for (sp, psi) in debias_prefix_slots.iter_mut() {
                    if *sp > pos {
                        *sp -= 1;
                    }
                    if *psi > pos {
                        *psi -= 1;
                    }
                }
            }
        }
    }
    // 冷门整词 vs 高频单键漏字词：必须由神经模型给出压倒性语义领先才允许漏字词翻盘。
    // 有上文时若漏字词证据不足，只将漏字词移出竞争池，仍保留精确同音词之间的正常上下文重排。
    if plan.rare_single_vs_del {
        let best_clean_ns = details[..plan.slots.len()]
            .iter()
            .enumerate()
            .filter(|(i, _)| out[plan.slots[*i]].evidence.edits.is_clean())
            .map(|(_, d)| d.mean)
            .fold(f64::NEG_INFINITY, f64::max);
        let mut remove_positions: SmallVec<[usize; 4]> = SmallVec::new();
        for (pos, &cand_idx) in plan.slots.iter().enumerate().skip(1) {
            if !out[cand_idx].evidence.edits.is_clean()
                && details[pos].mean - best_clean_ns < policy.rare_single_override_lead
            {
                remove_positions.push(pos);
            }
        }
        if !remove_positions.is_empty() {
            if !plan.has_ctx && remove_positions.len() + 1 >= plan.slots.len() {
                return None;
            }
            for &pos in remove_positions.iter().rev() {
                plan.slots.remove(pos);
                details.remove(pos);
                debias_prefix_slots.retain(|&mut (sp, _)| sp != pos);
                for (sp, psi) in debias_prefix_slots.iter_mut() {
                    if *sp > pos {
                        *sp -= 1;
                    }
                    if *psi > pos {
                        *psi -= 1;
                    }
                }
            }
            if plan.slots.len() < 2 {
                return None;
            }
        }
    }
    // 长句伪精确 8×448 语义终审门禁（核心护城河）：
    // A 档（强静态证据恢复句，如连敲重键多按/句首 o->wo/大幅静态 LM 领先）：
    //   仅需 8×448 投赞成票（ns >= -4.8 且 lead >= 0.25，对 TypoSub 需 >= 1.0），
    //   一举否决静态偏置误纠（如 晴朗 -3.21 vs 清凉 -3.36，lead = -0.15），同时零损耗保留全部强恢复；
    // B 档（软静态提议恢复句，静态未独自翻盘）：
    //   严格要求原精确句存在明显语义瑕疵（best_clean_ns <= -3.6）且恢复句呈现显著语义领先（>= 0.78，TypoSub >= 1.35）。
    if plan.top1_is_clean && plan.has_long_exact_rival {
        let best_clean_ns = details[..plan.slots.len()]
            .iter()
            .enumerate()
            .filter(|(i, _)| out[plan.slots[*i]].evidence.edits.is_clean())
            .map(|(_, d)| d.mean)
            .fold(f64::NEG_INFINITY, f64::max);
        let anchor = &out[plan.anchor_idx];
        let anchor_chars = anchor.text.chars().count();
        let mut remove_positions: SmallVec<[usize; 4]> = SmallVec::new();
        for (pos, &cand_idx) in plan.slots.iter().enumerate().skip(1) {
            let c = &out[cand_idx];
            if !c.evidence.long_exact_rival {
                continue;
            }
            let ns = details[pos].mean;
            let lead = ns - best_clean_ns;
            let strong_static = (c.evidence.lm_score >= anchor.evidence.lm_score + 4.5
                && c.intrinsic_score() >= anchor.intrinsic_score() + 0.5)
                || (c.text.chars().count() < anchor_chars
                    && c.steps.len() < anchor.steps.len()
                    && c.evidence.lm_score >= anchor.evidence.lm_score + 5.0)
                || (anchor.text.starts_with('哦')
                    && c.text.starts_with('我')
                    && c.evidence.lm_score >= anchor.evidence.lm_score + 2.5);
            let passes = ns >= -4.8
                && if strong_static {
                    if c.evidence.edits.typo_sub > 0 {
                        best_clean_ns <= -3.6 && lead >= 1.0
                    } else {
                        lead >= 0.25
                    }
                } else {
                    best_clean_ns <= -3.6
                        && if c.evidence.edits.typo_sub > 0 {
                            lead >= 1.35
                        } else {
                            lead >= 0.78 || (best_clean_ns <= -4.5 && lead >= 0.65)
                        }
                };
            if !passes {
                remove_positions.push(pos);
            }
        }
        if !remove_positions.is_empty() {
            for &pos in remove_positions.iter().rev() {
                plan.slots.remove(pos);
                details.remove(pos);
                debias_prefix_slots.retain(|&mut (sp, _)| sp != pos);
                for (sp, psi) in debias_prefix_slots.iter_mut() {
                    if *sp > pos {
                        *sp -= 1;
                    }
                    if *psi > pos {
                        *psi -= 1;
                    }
                }
            }
            if plan.slots.len() < 2 {
                return None;
            }
        }
    }
    let cand_details = &details[..plan.slots.len()];
    let cand_scores: SmallVec<[f64; 20]> = cand_details.iter().map(|d| d.mean).collect();

    // 以本轮参与重排槽位的最高神经分为 0 基准，避免拉低绝对分与未重排项倒挂。
    let max_ns = cand_scores
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    // 模型对所有候选都缺乏把握时，收紧神经权重：
    // - 长句（>=5 字）收紧至 7.0，防常用词挤掉专业词（如“房颤”变“房产”）；
    // - 有上下文的 2~4 字短词在模型高困惑度（max_ns < -5.8）时收敛至 <= 2.0，
    //   防小神经模型按语料偏置把静态高频首选翻成冷门词（如 样式->央视/仰视、优化->有何）。
    let (alpha, lm_damp) =
        if plan.single_oov_homophone && max_ns < -7.5 {
            // 现代高频新词同时处于 .gram 地板分与 8×448 低置信盲区（max_ns < -7.5，如 社死 vs 射死）时，
            // 不让旧语料神经模型反压现代词典，回归现代词典词频先验（lex_score）。
            (0.0, 1.0)
        } else if plan.has_ctx && plan.top1_chars >= 5 && max_ns < policy.low_conf_long_max_ns {
            (7.0, 0.0)
        } else if !plan.has_ctx && !plan.learned && top1.steps.len() >= 2
            && !plan.top1_is_clean_mixed && !plan.top1_not_clean_has_mixed_rival
            && max_ns < -5.8 && (2..=5).contains(&plan.top1_chars)
        {
            // 全部候选都不自然时，不能把相对领先当作绝对可信。
            // 保留静态语料对跨词拼接的惩罚，所有候选的最高分越低，改序越克制。
            let trust = ((max_ns + 7.0) / 1.2).clamp(0.0, 1.0);
            let floor = profile.alpha.min(2.0);
            (floor + (profile.alpha - floor) * trust, profile.lm_damp * trust)
        } else if plan.has_ctx
            && !plan.learned
            && !plan.top1_is_clean_mixed
            && !plan.top1_not_clean_has_mixed_rival
            && (2..=4).contains(&plan.top1_chars)
            && !(clean_input.len() <= 3 && !plan.top1_is_clean)
            && max_ns < -5.8
            && (max_ns - cand_scores[0]) < 1.8
        {
            (profile.alpha.min(2.0), profile.lm_damp)
        } else {
            (profile.alpha, profile.lm_damp)
        };
    let mut best_prior_ns = cand_scores[0];
    // 已学多义简拼进入异语境竞争时，user_jp_hits 边仅计 1 步简拼惩罚（-3.2），而词典同长简拼边计 n 步（-6.4），
    // 对齐同桶最小 edit_penalty 以消除同长度简拼间的人为 3.2 分不对称（无上文、同上文及未过 context_supports 门禁时仍 100% 保持个人偏好）。
    let min_learned_jp_edit_pen = if plan.learned && !plan.top1_is_clean && plan.has_ctx {
        plan.slots
            .iter()
            .map(|&i| out[i].evidence.edit_penalty)
            .fold(f64::INFINITY, f64::min)
    } else {
        0.0
    };
    // 有上文 2 字母短简拼及全拼+连续简拼（半拼）轻度衰减静态 lex_score（零额外推理开销），
    // 缓解后段简拼的单体词频垄断，让 8×448 条件语义概率主导搭配排序（如 全部删除 / 选择候选词 / 查看日志）。
    let hp_has_fragmented_rival = plan.top1_is_exact_plus_abbrev
        && plan.slots.iter().any(|&i| {
            out[i].steps.len() >= 3
                && out[i].steps.iter().any(|s| s.word.chars().count() == 1)
        });
    let lex_damp = if !plan.learned
        && !plan.top1_is_clean
        && !plan.top1_is_clean_mixed
        && !plan.top1_not_clean_has_mixed_rival
        && ((plan.has_ctx && clean_input.len() == 2) || plan.top1_is_exact_plus_abbrev)
    {
        if hp_has_fragmented_rival { 0.45 } else { 0.28 }
    } else {
        0.0
    };
    let mut ranked: SmallVec<[(usize, f64, f64, NeuralScoreDetail); 12]> = plan
        .slots
        .iter()
        .zip(cand_details.iter())
        .map(|(&idx, &det)| {
            let ns = det.mean;
            // 纯小写自动混输（如 咱AMD ns=-7.12）在神经语义极不通顺且存在纯中文整词竞争时，
            // 取消 lm_damp 补贴，避免虚高补贴碾压高语义纯中文整词（咋那么多）。
            let effective_lm_damp = if plan.mixed_has_pure_cn_rival
                && is_mixed_cjk_en(&out[idx])
                && !plan.has_explicit_en_cue
                && ns <= -6.2
            {
                0.0
            } else {
                lm_damp
            };
            let lm_adj = -effective_lm_damp * out[idx].evidence.lm_score;
            let lex_adj = if lex_damp > 0.0 && out[idx].evidence.lex_score < 0.0 {
                -lex_damp * out[idx].evidence.lex_score
            } else {
                0.0
            };
            let ctx_adj = if profile.ctx_damp > 0.0 && !out[idx].evidence.supported_single_echo {
                -profile.ctx_damp * out[idx].evidence.context_delta
            } else {
                0.0
            };
            // 已学多义简拼处于异语境（已过 keep_choice 校验，且最终仍受 context_supports 净增益门禁把关）时，
            // 温和衰减与当前语境无关的历史全局 personal_delta 并对齐同长简拼 edit_penalty 偏差，
            // 避免历史选词的叠加红利把清晰语境词死死按在底下。
            let personal_adj = if plan.learned && !plan.top1_is_clean && plan.has_ctx {
                let pd = if out[idx].evidence.personal_delta > 0.0 {
                    -0.75 * out[idx].evidence.personal_delta
                } else {
                    0.0
                };
                let ed_skew = if min_learned_jp_edit_pen.is_finite()
                    && out[idx].evidence.edit_penalty > min_learned_jp_edit_pen
                {
                    min_learned_jp_edit_pen - out[idx].evidence.edit_penalty
                } else {
                    0.0
                };
                pd + ed_skew
            } else {
                0.0
            };
            let diff = (ns - max_ns).max(profile.max_neg_diff);
            let mut delta = alpha * diff + lm_adj + lex_adj + ctx_adj + personal_adj;
            // 全拼词头 + 3 字整词简拼（2 步，如 选择+候选词）对抗 3+ 步含单字虚词拼凑（如 选择+和+消除）：
            // 当竞争池存在 3+ 步含单字拼凑且 2 步 3+ 字整词神经分接近上限时，补偿长词结构完整度优势。
            if hp_has_fragmented_rival
                && out[idx].steps.len() == 2
                && out[idx].steps[0].kind == EdgeKind::Exact
                && out[idx].steps[1].kind.is_abbrev()
                && out[idx].steps[1].word.chars().count() >= 3
                && out[idx].evidence.lm_score >= -10.5
                && ns >= max_ns - 0.70
            {
                delta += 3.8;
            }
            // 有上文单步双字精确同音词强 .gram 搭配保护（如「经度和 + weidu -> 纬度 vs 维度」）：
            // 当 373MB 静态语料上下文搭配显著领先（>= 4.2 且领先 >= 1.2）且 8×448 神经分接近时，
            // 补偿真实语料上下文证据，避免通用词先验盖过专业配对。
            if plan.has_ctx
                && !plan.learned
                && plan.top1_is_single_clean
                && plan.top1_chars == 2
                && idx != plan.anchor_idx
                && out[idx].steps.len() == 1
                && out[idx].evidence.edits.is_clean()
                && out[idx].evidence.context_delta >= 4.2
                && out[idx].evidence.context_delta >= top1.evidence.context_delta + 1.2
                && ns >= cand_scores[0] - 0.38
            {
                delta += ((out[idx].evidence.context_delta - top1.evidence.context_delta) * 3.2)
                    .min(5.0);
            }
            // 只加强分词步数相同、句中仅一字不同且两侧都有语境的候选；
            // 若原首选已具压倒性静态搭配领先（>=9.0），要求神经模型确有明显语义优势（>=0.55）才叠加额外爆发奖励，
            // 避免高频日常词靠微弱词频先验反杀专业搭配（如「网络连接超时了」变「网络连接超市了」）。
            if profile.local_rescore
                && ns > best_prior_ns
                && out[idx].steps.len() == top1.steps.len()
                && differs_at_one_inner_char(&top1.text, &out[idx].text)
                && !(top1.evidence.lm_score - out[idx].evidence.lm_score >= 9.0
                    && ns - cand_scores[0] < 0.55)
            {
                delta += (plan.top1_chars.min(8) as f64 * (ns - cand_scores[0])).clamp(0.0, 5.0);
            }
            best_prior_ns = best_prior_ns.max(ns);
            (idx, out[idx].score() + delta, delta, det)
        })
        .collect();

    // 应用同后缀跨词衔接条件概率去偏。
    if debias_prefix_chars >= 2 && debias_prefix_slots.len() >= 2 {
        let total_c = plan.top1_chars as f64;
        let pref_c = debias_prefix_chars as f64;
        let tail_c = (plan.top1_chars - debias_prefix_chars) as f64;
        let top1_full_ns = cand_scores[0];
        let top1_pref_ns = details[debias_prefix_slots[0].1].mean;
        let top1_tail_ns = (top1_full_ns * total_c - top1_pref_ns * pref_c) / tail_c;
        let top1_pre_final = ranked[0].1;

        for &(slot_pos, pref_score_idx) in debias_prefix_slots.iter().skip(1) {
            let cand_full_ns = cand_scores[slot_pos];
            let cand_pref_ns = details[pref_score_idx].mean;
            let cand_tail_ns = (cand_full_ns * total_c - cand_pref_ns * pref_c) / tail_c;
            let pref_advantage = top1_pref_ns - cand_pref_ns;
            let tail_diff = cand_tail_ns - top1_tail_ns;

            let min_tail_diff = if plan.top1_chars >= 5 { 0.10 } else { 0.15 };
            if pref_advantage >= policy.debias_min_pref_advantage
                && cand_pref_ns >= policy.debias_min_cand_pref_ns
                && cand_tail_ns >= policy.debias_min_cand_tail_ns
                && tail_diff >= min_tail_diff
            {
                let target_lead =
                    alpha * tail_diff - policy.debias_pref_penalty_coeff * pref_advantage;
                if target_lead > 0.0 {
                    let desired_final = top1_pre_final + target_lead;
                    if desired_final > ranked[slot_pos].1 {
                        let extra =
                            (desired_final - ranked[slot_pos].1).min(policy.debias_max_extra);
                        ranked[slot_pos].1 += extra;
                        ranked[slot_pos].2 += extra;
                    }
                }
            }
        }
    }

    // 软竞争窗口不变量：保住 #1 零错锚点不因普通 1-edit 邻键候选乱跳，
    // 仅允许它们在 #2.. 与低质零错凑词公平竞争（显式 neighbor_alternative / 已通过压倒性神经检验的 rare_single_vs_del 除外）。
    if plan.top1_is_clean && !plan.mixed_has_pure_cn_rival {
        let anchor_final = ranked[0].1;
        let anchor_ns = ranked[0].3.mean;
        let anchor_first = out[ranked[0].0].text.chars().next();
        let cap = anchor_final - 0.15;
        for entry in ranked.iter_mut().skip(1) {
            let c = &out[entry.0];
            let allow_del_override =
                plan.rare_single_vs_del && c.correction_cost().is_single_del_high_freq;
            let allow_neighbor = c.evidence.neighbor_alternative
                && (c.text.chars().next() != anchor_first || entry.3.mean >= anchor_ns + 0.8);
            // 已通过上方 8×448 高置信语义终审门禁的长句 1-edit 恢复候选，解除精确锚点锁帽。
            let allow_long_exact = plan.has_long_exact_rival && c.evidence.long_exact_rival;
            if !c.evidence.edits.is_clean()
                && !allow_neighbor
                && !allow_del_override
                && !allow_long_exact
                && entry.1 > cap
            {
                let excess = entry.1 - cap;
                entry.1 = cap;
                entry.2 -= excess;
            }
        }
    }
    // 零错多字简拼/混拼锚点不变量（与 tj-ranker 2.5b 对齐）：
    // 当 #1 锚点为零错 3+ 字简拼/混拼（如 yuytiao->语音条、shezye->设置页）时，
    // 禁止被排序器压下的 2 字缩水错拼词（如 一条/这也）凭短词 ns 虚高在神经重排中反杀越过 #1，
    // 但放行相邻连敲重复键去重的高频单步整词（如 womenn->我们、zhonggguo->中国）。
    let top1_zero_typo = out[plan.anchor_idx].evidence.edits.total_typos() == 0;
    if !plan.top1_is_clean && top1_zero_typo && plan.top1_chars >= 3 {
        let anchor_final = ranked[0].1;
        let cap = anchor_final - 0.15;
        for entry in ranked.iter_mut().skip(1) {
            let c = &out[entry.0];
            let is_strong_extra_key = c.common_word_with_extra_key(clean_input);
            if c.evidence.edits.total_typos() > 0
                && !is_strong_extra_key
                && c.text.chars().count() < plan.top1_chars
                && entry.1 > cap
            {
                let excess = entry.1 - cap;
                entry.1 = cap;
                entry.2 -= excess;
            }
        }
    }

    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    // 同分附近优先能解释全部按键的整词，避免吞掉简拼或将词尾拆成虚词。
    if !plan.has_ctx && !plan.learned && !plan.top1_is_clean && ranked.len() >= 2 {
        let short = &out[ranked[0].0];
        for i in 1..ranked.len().min(3) {
            let gap = ranked[0].1 - ranked[i].1;
            if gap > 1.0 {
                break;
            }
            let long = &out[ranked[i].0];
            let ns_gap = ranked[0].3.mean - ranked[i].3.mean;
            if prefer_whole_word(short, long, gap, ns_gap) {
                ranked[i].1 += gap + 0.01;
                ranked[i].2 += gap + 0.01;
                ranked[..=i].rotate_right(1);
                break;
            }
        }
    }

    // 仅保护已有搭配证据的静态首选。模型明确支持新首选时照常重排，
    // 不再从整个候选池捞取前文出现过的同音字强行提到第一。
    if plan.has_ctx
        && !plan.learned
        && plan.anchor_idx == 0
        && top1.evidence.supported_single_echo
        && top1.evidence.edits.is_clean()
        && ranked[0].0 != 0
        && ranked[0].3.mean < -4.0
        && ranked[0].3.mean - cand_scores[0] <= 4.0
    {
        let mut chars = out[ranked[0].0].text.chars();
        if matches!((chars.next(), chars.next()), (Some(ch), None) if is_context_echo_stop_char(ch)) {
            return None;
        }
    }

    // 普通调分已保留个人词频；学过的首选还要求胜者确有额外的语境净证据。
    // 仅 2~3 字短上文（无跨逗号长句背景）使用更严的净增益门槛，防弱短词误翻个人习惯。
    if let Some(prior) = prior {
        let winner = plan.slots.iter().position(|&idx| idx == ranked[0].0)?;
        let gap = cand_scores[winner] - cand_scores[0];
        let prior_gap = prior[winner] - prior[0];
        let supported = if !plan.top1_is_clean
            && !crate::context::has_han_context(context_before, 2, 4)
        {
            gap >= policy.context_override_min_gap.max(0.75)
                && gap - prior_gap >= policy.context_override_min_delta_vs_prior.max(0.90)
        } else {
            context_supports(gap, prior_gap, policy)
        };
        if !supported {
            return None;
        }
    }

    Some(RankedOutcome {
        ranked,
        max_ns,
    })
}

fn prefer_whole_word(short: &Candidate, long: &Candidate, gap: f64, ns_gap: f64) -> bool {
    let [word] = long.steps.as_slice() else {
        return false;
    };
    let edits = long.evidence.edits;
    if edits.total_typos() != 0
        || edits.fuzzy != 0
        || edits.english_segments != 0
        || !(word.kind.is_abbrev() || word.kind == EdgeKind::IncompleteTail)
    {
        return false;
    }
    match short.steps.as_slice() {
        [s] if s.kind == EdgeKind::TypoIns => {
            gap <= 0.25
                && ns_gap <= 0.15
                && word.freq >= 5_000
                && edits.incomplete_tail == 0
                && long
                    .text
                    .strip_prefix(&short.text)
                    .is_some_and(|tail| tail.chars().count() == 1)
        }
        [stem, tail]
            if tail.kind == EdgeKind::IncompleteTail
                && tail.word.chars().count() == 1
                && stem.word.chars().count() >= 2
                && long.text.starts_with(&stem.word) =>
        {
            // 近分时「时间表」优于「时间不」。吞键的「模型是」也不应压过「模型参数」。
            if stem.kind == EdgeKind::TypoIns {
                return word.freq >= 400
                    && ns_gap < 0.0
                    && word.kind.is_abbrev()
                    && long.text.chars().count() == short.text.chars().count() + 1;
            }
            stem.kind == EdgeKind::Exact
                && word.freq >= 600
                && short.text.chars().count() == long.text.chars().count()
                && (ns_gap <= 0.0 || (word.freq >= 5_000 && gap < 0.5 && ns_gap <= 0.4))
        }
        _ => false,
    }
}

/// 判定重排区内非首位候选是否属于被神经模型与总分双重否定的拼凑垃圾。
/// 护栏：绝不淘汰首位、置顶词或用户词。
fn classify_dead_junk(
    c: &Candidate,
    pos: usize,
    clean_len: usize,
    top_is_long_clean: bool,
    winner_is_clean_mixed: bool,
    drop: f64,
    ns_drop: f64,
    policy: &NeuralRerankPolicy,
) -> (bool, bool) {
    if pos == 0 || c.flags.contains(WordFlags::PINNED) || c.flags.contains(WordFlags::USER) {
        return (false, false);
    }
    let is_multi_step = c.steps.len() >= 2;
    let is_dead_cn_junk = is_multi_step
        && top_is_long_clean
        && (drop >= policy.dead_cn_drop_hard
            || (ns_drop >= policy.dead_cn_ns_drop && drop >= policy.dead_cn_drop_soft));
    let is_dead_combo_junk = is_multi_step
        && ns_drop >= policy.dead_combo_ns_drop
        && drop >= policy.dead_combo_drop;
    let is_dead_mixed_junk = is_multi_step
        && winner_is_clean_mixed
        && ((is_mixed_cjk_en(c)
            && ns_drop >= policy.dead_mixed_ns_drop
            && drop >= policy.dead_mixed_drop)
            || (!is_mixed_cjk_en(c)
                && (c.evidence.edits.abbrev > 0
                    || c.evidence.edits.zh_ch_sh_abbrev > 0
                    || c.evidence.edits.total_typos() > 0)
                && ns_drop >= policy.dead_mixed_rival_ns_drop));
    let is_dead_jianpin_obscure = pos >= 2
        && clean_len >= 3
        && c.steps.len() == 1
        && c.kind(clean_len) == CandidateKind::JianpinWord
        && c.steps[0].freq < policy.dead_jp_max_freq
        && ns_drop >= policy.dead_jp_ns_drop
        && drop >= policy.dead_jp_drop;
    let is_dead_typo_junk = is_multi_step
        && c.evidence.edits.total_typos() > 0
        && clean_len >= 6
        && pos >= 2
        && drop >= policy.dead_typo_drop
        && ns_drop >= policy.dead_typo_ns_drop;

    let is_dead = is_dead_cn_junk
        || is_dead_combo_junk
        || is_dead_mixed_junk
        || is_dead_jianpin_obscure
        || is_dead_typo_junk;
    (is_dead, is_dead_jianpin_obscure)
}

/// 保持重排区末尾与后续未参与神经重排的全覆盖纯中文候选分数单调一致，
/// 消除“重排区内被扣分后排在未重排更高分项前面”的展示倒挂，且绝不动置顶与用户词。
fn align_unscored_tail(
    out: &mut [Candidate],
    clean_len: usize,
    last_slot_after: usize,
    tail_ceiling: f64,
) {
    let max_unscored = out
        .iter()
        .skip(last_slot_after + 1)
        .filter(|c| {
            c.is_full_coverage(clean_len)
                && is_pure_cjk(&c.text)
                && !c.flags.contains(WordFlags::PINNED)
                && !c.flags.contains(WordFlags::USER)
        })
        .map(|c| c.score())
        .fold(f64::NEG_INFINITY, f64::max);
    if max_unscored.is_finite() && max_unscored > tail_ceiling {
        let shift = max_unscored - tail_ceiling;
        for c in out.iter_mut().skip(last_slot_after + 1) {
            if c.is_full_coverage(clean_len)
                && is_pure_cjk(&c.text)
                && !c.flags.contains(WordFlags::PINNED)
                && !c.flags.contains(WordFlags::USER)
            {
                c.evidence.add_neural(-shift);
            }
        }
    }
}

/// 阶段 4：写回重排置换与神经增量分，清理双重否定的拼凑死句并保持尾分单调一致。
fn commit_order_and_prune_tail(
    out: &mut Vec<Candidate>,
    clean_len: usize,
    plan: &CompetitionPlan,
    outcome: RankedOutcome,
    policy: &NeuralRerankPolicy,
) {
    let RankedOutcome {
        mut ranked,
        max_ns,
    } = outcome;
    let top_final_score = ranked[0].1;
    let winner = &out[ranked[0].0];
    let winner_edits = &winner.evidence.edits;
    let winner_zero_typo = winner_edits.total_typos() == 0;
    let winner_steps_len = winner.steps.len();
    let winner_chars = winner.text.chars().count();
    let winner_is_clean_mixed = winner_edits.total_typos() == 0
        && winner_edits.abbrev == 0
        && winner_edits.zh_ch_sh_abbrev == 0
        && is_mixed_cjk_en(winner);
    let winner_clean_mixed_with_en_word = winner_is_clean_mixed
        && winner.steps.iter().any(|s| {
            s.kind == EdgeKind::English
                && s.word
                    .chars()
                    .filter(|ch| ch.is_ascii_alphanumeric())
                    .count()
                    >= 2
        });
    let top_is_long_clean = clean_len >= 8
        && winner_chars >= 4
        && winner_edits.total_typos() == 0;
    let mut dead_positions: SmallVec<[usize; 12]> = SmallVec::new();
    let mut pruned_obscure_jianpin = false;

    // 每个允许重排的槽位只和另一允许槽位交换，跳过的置顶、英文和符号保持原位。
    for pos in 0..ranked.len() {
        let (src, final_sc, delta, det) = ranked[pos];
        let ns = det.mean;
        let dst = plan.slots[pos];
        if src != dst {
            out.swap(src, dst);
            let displaced = ranked[pos + 1..]
                .iter_mut()
                .find(|e| e.0 == dst)
                .expect("neural slots form a permutation");
            displaced.0 = src;
        }
        let c = &mut out[dst];
        c.evidence.neural_raw = ns as f32;
        c.evidence.neural_min_lp = det.min_lp as f32;
        c.evidence.neural_min_lp_nf = det.min_lp_nf as f32;
        c.evidence.neural_last_lp = det.last_lp as f32;
        c.evidence.neural_max_drop = det.max_drop as f32;
        c.evidence.add_neural(delta);
        let (is_dead, is_jp_obscure) = classify_dead_junk(
            c,
            pos,
            clean_len,
            top_is_long_clean,
            winner_is_clean_mixed,
            top_final_score - final_sc,
            max_ns - ns,
            policy,
        );
        if is_jp_obscure {
            pruned_obscure_jianpin = true;
        }
        if is_dead {
            dead_positions.push(dst);
        }
    }
    for &idx in dead_positions.iter().rev() {
        out.remove(idx);
    }

    // 3+ 字母简拼已淘汰低频生僻词时，同步过滤重排窗口之后同样低频且静态 LM 极低的冷门简拼词。
    if pruned_obscure_jianpin && clean_len >= 3 {
        let max_scored_pos = plan
            .slots
            .last()
            .copied()
            .unwrap_or(0)
            .saturating_sub(dead_positions.len());
        let mut idx = 0usize;
        out.retain(|c| {
            let cur = idx;
            idx += 1;
            if cur <= max_scored_pos
                || c.flags.contains(WordFlags::PINNED)
                || c.flags.contains(WordFlags::USER)
            {
                return true;
            }
            !(c.is_full_coverage(clean_len)
                && c.steps.len() == 1
                && c.kind(clean_len) == CandidateKind::JianpinWord
                && c.steps[0].freq < policy.dead_jp_tail_max_freq
                && c.evidence.lm_score <= policy.dead_jp_tail_max_lm)
        });
    }

    if !ranked.is_empty() {
        let last_slot_after = plan
            .slots
            .last()
            .copied()
            .unwrap_or(0)
            .saturating_sub(dead_positions.len());
        let tail_ceiling = plan
            .slots
            .iter()
            .zip(ranked.iter())
            .rev()
            .find(|(slot_idx, _)| !dead_positions.contains(slot_idx))
            .map(|(_, r)| r.1)
            .unwrap_or(top_final_score)
            - policy.tail_align_margin;
        align_unscored_tail(out, clean_len, last_slot_after, tail_ceiling);
    }

    // 半拼（全拼 + 连续纯简拼，如 quanbusc -> 全部删除 / xuanzehxc -> 选择候选词）由零错完整字数候选胜出时，
    // 清退窗口内被排除在神经竞争槽外却因未重排残留前排的吞键缩水错拼（全部出）与纯单字尾拆拼碎片（全部+是+处）。
    if plan.top1_is_exact_plus_abbrev && winner_zero_typo && winner_chars >= 4 {
        let mut idx = 0usize;
        out.retain(|c| {
            let cur = idx;
            idx += 1;
            if cur <= plan.anchor_idx
                || c.flags.contains(WordFlags::PINNED)
                || c.flags.contains(WordFlags::USER)
            {
                return true;
            }
            let shrink_typo = c.is_full_coverage(clean_len)
                && c.evidence.edits.typo_ins > 0
                && c.text.chars().count() < winner_chars;
            let single_char_tail_junk = winner_steps_len <= 2
                && c.is_full_coverage(clean_len)
                && c.evidence.neural_raw == 0.0
                && c.steps.len() >= 3
                && c.steps[1..].iter().all(|s| {
                    (s.kind.is_abbrev() || s.kind == EdgeKind::IncompleteTail)
                        && s.word.chars().count() == 1
                });
            !(shrink_typo || single_char_tail_junk)
        });
    }

    // 若干净中英混输胜出且神经模型已淘汰了前排低分同骨架同音混输，一并清理窗口外冷门单字同骨架混输。
    if winner_is_clean_mixed && !dead_positions.is_empty() && plan.anchor_idx < out.len() {
        let winner_snap = out[plan.anchor_idx].clone();
        let winner_has_single_han_step = winner_snap
            .steps
            .iter()
            .any(|s| s.kind != EdgeKind::English && s.word.chars().count() == 1);
        if winner_has_single_han_step {
            let max_scored_pos = plan
                .slots
                .last()
                .copied()
                .unwrap_or(0)
                .saturating_sub(dead_positions.len());
            let mut idx = 0usize;
            out.retain(|c| {
                let cur = idx;
                idx += 1;
                if cur <= max_scored_pos
                    || c.flags.contains(WordFlags::PINNED)
                    || c.flags.contains(WordFlags::USER)
                {
                    return true;
                }
                !(c.is_full_coverage(clean_len)
                    && is_mixed_cjk_en(c)
                    && c.steps.len() == winner_snap.steps.len()
                    && same_english_skeleton(&winner_snap, c))
            });
        }
    }

    // 显式英文分隔/大写提示下，干净混输胜出后清退未参与神经重排的残缺拼写纯中文多步对手，
    // 避免「这个bug」首屏被「这个不敢/这个不过」等噪声挤满；不动置顶、用户词与零错候选。
    if plan.has_explicit_en_cue && winner_clean_mixed_with_en_word {
        let live_slots: SmallVec<[usize; 20]> = plan
            .slots
            .iter()
            .copied()
            .filter(|p| !dead_positions.contains(p))
            .map(|p| p - dead_positions.iter().filter(|&&d| d < p).count())
            .collect();
        let mut idx = 0usize;
        out.retain(|c| {
            let cur = idx;
            idx += 1;
            if live_slots.contains(&cur)
                || c.flags.contains(WordFlags::PINNED)
                || c.flags.contains(WordFlags::USER)
            {
                return true;
            }
            !(c.is_full_coverage(clean_len)
                && c.steps.len() >= 2
                && is_pure_cjk(&c.text)
                && !c.evidence.edits.is_clean())
        });
    }
}

/// 带护栏的按需神经重排入口（使用默认策略表）。
#[allow(dead_code)]
pub(super) fn rerank(
    neural: &NeuralReranker,
    out: &mut Vec<Candidate>,
    clean_input: &str,
    context_before: &str,
    userdb: &UserDb,
    dict: &TjDict,
) {
    rerank_with_policy(
        neural,
        out,
        clean_input,
        context_before,
        userdb,
        dict,
        &NeuralRerankPolicy::default(),
    );
}

/// 带可配置策略表的按需神经重排：
/// 1. 保护置顶词、个人自造词、英文/中英混输、颜文字/符号与部分覆盖项；
/// 2. 首选全拼无错时，额外纠错竞争资格由排序器决定；中文前文用于等长跨词消歧；
/// 3. 无上文时的单步纯净整词 0ms 跳过；
/// 4. 模型熔断或推理失败返回 `None` 时，零改动保留基础顺序。
pub(super) fn rerank_with_policy(
    neural: &NeuralReranker,
    out: &mut Vec<Candidate>,
    clean_input: &str,
    context_before: &str,
    userdb: &UserDb,
    dict: &TjDict,
    policy: &NeuralRerankPolicy,
) {
    rerank_with_policy_and_raw(
        neural,
        out,
        clean_input,
        clean_input,
        context_before,
        userdb,
        dict,
        policy,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn rerank_with_policy_and_raw(
    neural: &NeuralReranker,
    out: &mut Vec<Candidate>,
    raw_input: &str,
    clean_input: &str,
    context_before: &str,
    userdb: &UserDb,
    dict: &TjDict,
    policy: &NeuralRerankPolicy,
) {
    let Some(mut plan) = select_competition_slots(
        out,
        raw_input,
        clean_input,
        context_before,
        userdb,
        dict,
        policy,
    ) else {
        return;
    };
    let clean_len = clean_input.len();
    let Some(profile) = resolve_blend_profile(out, clean_len, &plan) else {
        return;
    };
    let Some(outcome) = score_and_rank(clean_input, neural, out, context_before, &mut plan, profile, policy)
    else {
        return;
    };
    commit_order_and_prune_tail(out, clean_len, &plan, outcome, policy);
    recover_nonsense_to_literal(out, clean_input, context_before, userdb);
}

/// 阶段 5：基于 8x448 整句神经语义困惑度的胡话净场。
/// 当非合法拼音纯小写输入在神经重排后仍只得到「极低语义连贯度（高困惑度）」的多步散装简拼天书
/// （如 6 字母随机乱敲 `hjklmn/plmokn/lkjhgf/fghjkl/dfghjk/ghjklz`，ns <= -4.85）
/// 或「高频技术英文词 + 零共现单汉字」（如词典外复合标识 `rustlang -> Rust浪`，ns <= -5.10）时，
/// 将原样字面 ASCII 串提升为 #1 并清理强凑多步伪中文垃圾，而对真正通顺的多步简拼人话
/// （如 `wmqcf -> 我们去吃饭 ns=-3.59`、`mtyqcf -> 明天一起吃饭 ns=-3.01`）100% 免疫。
fn recover_nonsense_to_literal(
    out: &mut Vec<Candidate>,
    clean_input: &str,
    context_before: &str,
    userdb: &UserDb,
) {
    let clean_len = clean_input.len();
    if !context_before.is_empty()
        || clean_len < 5
        || !clean_input.bytes().all(|b| b.is_ascii_lowercase())
        || tj_core::SyllableTable::global()
            .segment_min_syllables(clean_input)
            .is_some()
    {
        return;
    }
    let Some(top) = out.first() else {
        return;
    };
    if !top.is_full_coverage(clean_len)
        || top.flags.contains(WordFlags::PINNED)
        || top.flags.contains(WordFlags::USER)
        || matches!(top.source, CandidateSource::English | CandidateSource::Special)
        || top.evidence.neural_raw >= -0.1
        || userdb.unigram_boost(clean_input, &top.text) > 0.0
    {
        return;
    }

    let abbrevs = top.evidence.edits.abbrev
        + top.evidence.edits.zh_ch_sh_abbrev
        + top.evidence.edits.incomplete_tail;
    let has_coherent_short_cn = out.iter().take(6).any(|c| {
        c.is_full_coverage(clean_len)
            && c.steps.len() <= 2
            && c.evidence.edits.total_typos() == 0
            && c.evidence.neural_raw < -0.1
            && c.evidence.neural_raw > -4.60
    });
    let is_multi_abbrev_nonsense = top.steps.len() >= 3
        && abbrevs >= 4
        && top.evidence.edits.total_typos() == 0
        && top.evidence.neural_raw <= -4.85
        && !has_coherent_short_cn;
    let is_en_single_han_nonsense = top.steps.len() == 2
        && top.steps[0].kind == EdgeKind::English
        && top.steps[0].freq >= 100_000
        && top.steps[1].kind != EdgeKind::English
        && top.steps[1].word.chars().count() == 1
        && top.evidence.neural_raw <= -5.10
        && top.evidence.lm_score <= -8.0;

    if !is_multi_abbrev_nonsense && !is_en_single_han_nonsense {
        return;
    }

    // 清理强凑多步伪中文与碎片混搭，仅保留置顶/用户词/英文与高频首字备选
    out.retain(|c| {
        c.flags.contains(WordFlags::PINNED)
            || c.flags.contains(WordFlags::USER)
            || c.source == CandidateSource::English
            || !(c.source == CandidateSource::Sentence
                && c.steps.len() >= 2
                && (!c.evidence.edits.is_clean()
                    || c.steps.iter().any(|s| s.kind == EdgeKind::English)))
    });

    prefer_literal(out, clean_input);
}

pub(super) fn prefer_literal(out: &mut Vec<Candidate>, clean_input: &str) {
    let clean_len = clean_input.len();
    if let Some(pos) = out
        .iter()
        .position(|c| c.source == CandidateSource::English && c.text.eq_ignore_ascii_case(clean_input))
    {
        if pos > 0 {
            let lit = out.remove(pos);
            out.insert(0, lit);
        }
    } else {
        let mut steps = SmallVec::new();
        steps.push(tj_core::PathStep {
            start: 0,
            end: clean_len as u16,
            pinyin: clean_input.to_string(),
            word: clean_input.to_string(),
            kind: EdgeKind::English,
            freq: 100,
        });
        let mut ev = tj_core::PathEvidence::default();
        ev.lex_score = out.first().map_or(0.0, |c| c.score() + 4.0);
        out.insert(
            0,
            Candidate {
                text: clean_input.to_string(),
                start: 0,
                end: clean_len as u16,
                steps,
                source: CandidateSource::English,
                flags: WordFlags::ENGLISH,
                evidence: ev,
                comment: None,
            },
        );
    }
}

// 调用方已经确认两个候选字数相同。
fn differs_at_one_inner_char(a: &str, b: &str) -> bool {
    let (mut a, mut b) = (a.chars(), b.chars());
    if a.next() != b.next() || a.next_back() != b.next_back() {
        return false;
    }
    a.zip(b).filter(|(x, y)| x != y).take(2).count() == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use tj_core::{PathEvidence, PathStep};
    use tj_dict::{DictBuildInput, DictBuilder};

    fn empty_dict() -> TjDict {
        let bytes = DictBuilder::build_bytes(DictBuildInput::default()).unwrap();
        TjDict::from_bytes(bytes, false).unwrap()
    }

    fn make_cand(
        text: &str,
        pinyin: &str,
        end: u16,
        freq: u32,
        lm: f64,
        lex: f64,
        flags: WordFlags,
        steps_count: usize,
    ) -> Candidate {
        let mut steps = SmallVec::new();
        for _ in 0..steps_count {
            steps.push(PathStep {
                start: 0,
                end,
                pinyin: pinyin.to_string(),
                word: text.to_string(),
                kind: EdgeKind::Exact,
                freq,
            });
        }
        Candidate {
            text: text.to_string(),
            start: 0,
            end,
            steps,
            source: CandidateSource::Sentence,
            flags,
            evidence: PathEvidence {
                lm_score: lm,
                lex_score: lex,
                ..Default::default()
            },
            comment: None,
        }
    }

    #[test]
    fn common_prior_or_small_gap_cannot_override_learning() {
        let policy = NeuralRerankPolicy::default();
        assert!(!context_supports(2.1, 2.0, &policy));
        assert!(!context_supports(0.1, -3.0, &policy));
        assert!(!context_supports(-0.1, -1.5, &policy));
        assert!(context_supports(1.2, 0.1, &policy));
    }

    #[test]
    fn select_competition_slots_skips_clean_single_word_without_context() {
        let dict = empty_dict();
        let db = UserDb::in_memory();
        let policy = NeuralRerankPolicy::default();
        let cands = vec![
            make_cand("你好", "ni'hao", 5, 50_000, -4.0, -1.0, WordFlags::COMMON, 1),
            make_cand("拟好", "ni'hao", 5, 10_000, -8.0, -3.0, WordFlags::COMMON, 1),
        ];
        assert!(
            select_competition_slots(&cands, "nihao", "nihao", "", &db, &dict, &policy).is_none(),
            "无上文常规高频单步精确词必须 0ms 跳过神经重排"
        );
    }

    #[test]
    fn select_competition_slots_protects_pinned_and_user_anchors() {
        let dict = empty_dict();
        let db = UserDb::in_memory();
        let policy = NeuralRerankPolicy::default();
        let cands = vec![
            make_cand("语言", "yu'yan", 5, 10_000, -5.0, -1.0, WordFlags::PINNED, 1),
            make_cand("寓言", "yu'yan", 5, 10_000, -5.5, -1.2, WordFlags::USER, 1),
            make_cand("预言", "yu'yan", 5, 10_000, -6.0, -1.3, WordFlags::COMMON, 1),
            make_cand("域眼", "yu'yan", 5, 5_000, -7.0, -2.0, WordFlags::COMMON, 1),
        ];
        let plan =
            select_competition_slots(&cands, "yuyan", "yuyan", "编程", &db, &dict, &policy)
                .expect("should rerank unprotected tail slots");
        assert_eq!(plan.anchor_idx, 2);
        assert_eq!(plan.slots.as_slice(), &[2, 3]);
    }

    #[test]
    fn dead_junk_prune_never_deletes_pinned_or_user_or_anchor() {
        let policy = NeuralRerankPolicy::default();
        let pinned = make_cand("拼凑句", "pin'cou'ju", 8, 10, -30.0, -10.0, WordFlags::PINNED, 2);
        let user = make_cand("拼凑句", "pin'cou'ju", 8, 10, -30.0, -10.0, WordFlags::USER, 2);
        let common = make_cand("拼凑句", "pin'cou'ju", 8, 10, -30.0, -10.0, WordFlags::COMMON, 2);
        assert!(!classify_dead_junk(&pinned, 1, 8, true, false, 30.0, 4.0, &policy).0);
        assert!(!classify_dead_junk(&user, 1, 8, true, false, 30.0, 4.0, &policy).0);
        assert!(!classify_dead_junk(&common, 0, 8, true, false, 30.0, 4.0, &policy).0);
        assert!(classify_dead_junk(&common, 1, 8, true, false, 30.0, 4.0, &policy).0);
        assert!(!classify_dead_junk(&common, 2, 6, false, false, 9.0, 1.0, &policy).0);
        let mut typo = common.clone();
        typo.evidence.edits.typo_del = 1;
        assert!(classify_dead_junk(&typo, 2, 6, false, false, 9.0, 1.0, &policy).0);
        // 任意长度的多步组合在神经分与总分双重落后时清退，但分差不足时保留。
        assert!(classify_dead_junk(&common, 1, 4, false, false, 8.0, 1.5, &policy).0);
        assert!(!classify_dead_junk(&common, 1, 4, false, false, 7.9, 1.5, &policy).0);
        assert!(!classify_dead_junk(&common, 1, 4, false, false, 8.0, 1.49, &policy).0);
    }

    #[test]
    fn align_unscored_tail_eliminates_inversion_without_touching_protected() {
        let mut cands = vec![
            make_cand("我是好人", "wo'shi'hao'ren", 11, 50_000, -15.0, -2.0, WordFlags::COMMON, 2),
            make_cand("卧室好人", "wo'shi'hao'ren", 11, 20_000, -20.0, -3.0, WordFlags::COMMON, 2),
            // 未参与重排但原始分高于 tail_ceiling (-23.05) 的普通项与置顶项
            make_cand("我试好人", "wo'shi'hao'ren", 11, 10_000, -18.0, -1.0, WordFlags::COMMON, 2),
            make_cand("自定义句", "wo'shi'hao'ren", 11, 10_000, -10.0, -1.0, WordFlags::PINNED, 2),
        ];
        align_unscored_tail(&mut cands, 11, 1, -23.05);
        assert!(cands[2].score() <= -23.04);
        assert_eq!(cands[3].score(), -11.0, "置顶候选分数绝不能被尾分对齐改动");
    }
}
