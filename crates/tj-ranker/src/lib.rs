mod exact;
mod order;

pub use exact::can_challenge_exact;
pub use order::{CandidateOrder, HEAD_SIZE};

use std::cmp::Ordering;
use tj_core::{Candidate, CandidateSource, EngineConfig};
use tj_userdb::UserDb;

/// 正交二阶段排序器：绝不重复计入词频或同源 LM 分，只叠加独立业务/交互不变量
pub struct CandidateRanker;

impl CandidateRanker {
    pub fn rank(
        candidates: &mut Vec<Candidate>,
        clean_input: &str,
        has_exact_full_cover: bool,
        userdb: &UserDb,
        cfg: &EngineConfig,
    ) {
        Self::rank_with_typo_cap(
            candidates,
            clean_input,
            has_exact_full_cover,
            userdb,
            cfg,
            1,
        );
    }

    /// 仅有规范化拼音的调用方沿用原入口。
    pub fn rank_with_typo_cap(
        candidates: &mut Vec<Candidate>,
        clean_input: &str,
        has_exact_full_cover: bool,
        userdb: &UserDb,
        cfg: &EngineConfig,
        first_page_typo_cap: usize,
    ) {
        Self::rank_for_input(
            candidates,
            clean_input,
            clean_input,
            has_exact_full_cover,
            userdb,
            cfg,
            first_page_typo_cap,
        );
    }

    /// 原始按键与规范化拼音分开传递，保留显式分音、英文大小写和双拼边界。
    pub fn rank_for_input(
        candidates: &mut Vec<Candidate>,
        raw_input: &str,
        clean_input: &str,
        has_exact_full_cover: bool,
        userdb: &UserDb,
        cfg: &EngineConfig,
        first_page_typo_cap: usize,
    ) {
        let input_len = clean_input.len();
        // 屏蔽项不能成为原词锚点、抬高纠错门槛或占用首屏配额。
        let blocked = userdb.blocked_for(clean_input);
        if !blocked.is_empty() {
            candidates.retain(|c| !blocked.contains(&c.text));
        }
        let pins = userdb.pins_for(clean_input);
        if candidates.is_empty() && pins.is_empty() {
            return;
        }

        // 1. 若用户显式置顶（Pin）了某些词条，单独提取并在排序后安放到目标槽位
        let mut pinned_items: Vec<(u8, Candidate)> = Vec::new();
        let mut normal_items = std::mem::take(candidates);
        for (word, slot) in pins {
            if userdb.is_blocked(clean_input, word) {
                continue;
            }
            let mut c = if let Some(i) = normal_items
                .iter()
                .position(|c| c.is_full_coverage(input_len) && &c.text == word)
            {
                normal_items.remove(i)
            } else if normal_items.iter().any(|c| &c.text == word) {
                // 保留分段选词的消费边界，不能把局部前缀扩成整句。
                continue;
            } else {
                // 学过的整句可能让另一条路径在解码时提前出局。只恢复显式
                // 固定的结果，不伪造分词读音或向个人词库追加学习记录。
                Candidate {
                    text: word.clone(),
                    start: 0,
                    end: input_len as u16,
                    steps: Default::default(),
                    source: CandidateSource::UserDict,
                    flags: tj_core::WordFlags::USER,
                    evidence: Default::default(),
                    comment: None,
                }
            };
            c.flags = c.flags.with(tj_core::WordFlags::PINNED);
            pinned_items.push((*slot, c));
        }

        if has_exact_full_cover {
            exact::adjust(
                &mut normal_items,
                raw_input,
                clean_input,
                userdb,
                cfg,
                first_page_typo_cap > 0 && pins.is_empty(),
            );
        } else {
            // 两处改键的常用整词容易借词频压过只错一键的分词组合。
            // 只限制相同字数的竞争项，保留用户记录和单键路径本身的分数。
            if normal_items
                .iter()
                .any(|c| c.steps.len() == 1 && c.evidence.edits.total_typos() == 2)
            {
                let mut best = [f64::NEG_INFINITY; 6];
                for c in &normal_items {
                    if c.is_full_coverage(input_len)
                        && c.evidence.edits.total_typos() == 1
                        && c.evidence.edits.total_edits() == 1
                        && c.evidence.edits.english_segments == 0
                        && c.steps.len() <= 2
                        && c.evidence.lm_score >= -20.0 * cfg.lm_weight
                        && c.steps
                            .iter()
                            .any(|s| s.word.chars().count() >= 2 && s.freq >= 1500)
                    {
                        if let Some(score) = best.get_mut(c.text.chars().count()) {
                            *score = score.max(c.intrinsic_ranked_score());
                        }
                    }
                }
                for c in &mut normal_items {
                    if c.steps.len() != 1
                        || c.evidence.edits.total_typos() != 2
                        || c.evidence.personal_delta > 0.0
                    {
                        continue;
                    }
                    if let Some(&score) = best.get(c.text.chars().count()) {
                        let cur = c.intrinsic_ranked_score();
                        if score.is_finite() && cur > score - 0.5 {
                            c.evidence.add_rule(score - 0.5 - cur);
                        }
                    }
                }
            }
            // 2.5 零错简拼句锁位保护：
            // 当输入是合法简拼/混拼且已拼出有真实语料共现的「零错拼全覆盖简拼句」（如 wmqcf -> 我们去吃饭），
            // 禁止 1-Edit 容错长简拼（如 wmycf -> 我们要吃饭）抢占零错简拼句的 Top-1！
            // （若无真实零错简拼句，如 jjsjj，则 1-Edit 容错长简拼 唧唧复唧唧 仍正常出头）
            let best_clean_jp = normal_items
                .iter()
                .filter(|c| {
                    c.is_full_coverage(input_len)
                        && c.evidence.edits.total_typos() == 0
                        && c.evidence.edits.fuzzy == 0
                        && c.source != CandidateSource::English
                        && c.steps.iter().any(|s| s.word.chars().count() >= 2)
                        && {
                            let trans = c.steps.len().saturating_sub(1) as f64;
                            c.evidence.lm_score > -12.0 * trans - 12.0
                        }
                })
                .max_by(|a, b| {
                    a.intrinsic_ranked_score()
                        .partial_cmp(&b.intrinsic_ranked_score())
                        .unwrap_or(Ordering::Equal)
                })
                .map(|c| c.intrinsic_ranked_score());
            if let Some(clean_jp_score) = best_clean_jp {
                let ceiling = clean_jp_score - 0.3;
                for c in &mut normal_items {
                    let cur = c.intrinsic_ranked_score();
                    if c.is_full_coverage(input_len)
                        && c.evidence.edits.abbrev > 0
                        && c.evidence.edits.total_typos() > 0
                        && c.source != CandidateSource::English
                        && cur > ceiling
                    {
                        c.evidence.add_rule(ceiling - cur);
                    }
                }
            }
            // 2.5b 零错完整简拼/混拼词短语保护（防 2 字吞尾错拼词反杀 3~4 字零错完整词，如 zhifb->支付宝 vs 支付、
            // shaqk->啥情况 vs 杀妻、bangwkk->帮我看看 vs 帮我、wosni->我是你 vs 我是、buzhunq->不准确 vs 不准）：
            // 高频单步整词（freq >= 2000）拦截全部缩水错拼；中频/两步零错混拼（freq >= 500）仅拦截
            // 低频缩水错拼（freq < 10_000）或吞尾多打（typo_ins > 0），绝不误伤 weijn -> 文件(65k) 等超高频漏介音纠错！
            let best_clean_strong_jp = if input_len >= 5 {
                normal_items
                    .iter()
                    .filter(|c| {
                        c.is_full_coverage(input_len)
                            && c.steps.len() == 1
                            && c.evidence.edits.total_typos() == 0
                            && c.evidence.edits.fuzzy == 0
                            && c.source != CandidateSource::English
                            && c.text.chars().count() >= 3
                            && c.steps[0].freq >= 2_000
                            && c.evidence.lm_score > -12.0
                    })
                    .max_by(|a, b| {
                        a.intrinsic_ranked_score()
                            .partial_cmp(&b.intrinsic_ranked_score())
                            .unwrap_or(Ordering::Equal)
                    })
                    .map(|c| (c.intrinsic_ranked_score(), c.text.chars().count()))
            } else {
                None
            };
            if let Some((clean_sc, clean_chars)) = best_clean_strong_jp {
                let anchor_sc = best_clean_jp.map_or(clean_sc, |jp_sc| jp_sc.max(clean_sc));
                let ceiling = anchor_sc - 0.25;
                for c in &mut normal_items {
                    let cur = c.intrinsic_ranked_score();
                    if c.is_full_coverage(input_len)
                        && c.evidence.edits.total_typos() > 0
                        && c.text.chars().count() < clean_chars
                        && c.source != CandidateSource::English
                        && c.evidence.personal_delta <= 0.0
                        && cur > ceiling
                    {
                        c.evidence.add_rule(ceiling - cur);
                    }
                }
            }
            let best_clean_mid_jp = normal_items
                .iter()
                .filter(|c| {
                    c.is_full_coverage(input_len)
                        && !c.steps.is_empty()
                        && c.steps.len() <= 2
                        && c.evidence.edits.total_typos() == 0
                        && c.evidence.edits.fuzzy == 0
                        && c.source != CandidateSource::English
                        && c.text.chars().count() >= 3
                        && c.steps.iter().all(|s| s.freq >= 500)
                        && c.evidence.lm_score > -14.5
                })
                .max_by(|a, b| {
                    a.intrinsic_ranked_score()
                        .partial_cmp(&b.intrinsic_ranked_score())
                        .unwrap_or(Ordering::Equal)
                })
                .map(|c| (c.intrinsic_ranked_score(), c.text.chars().count()));
            if let Some((clean_sc, clean_chars)) = best_clean_mid_jp {
                let anchor_sc = best_clean_jp.map_or(clean_sc, |jp_sc| jp_sc.max(clean_sc));
                let ceiling = anchor_sc - 0.25;
                for c in &mut normal_items {
                    let cur = c.intrinsic_ranked_score();
                    let is_strong_same_len_sub = c.evidence.edits.typo_sub == 1
                        && c.evidence.edits.total_edits() == 1
                        && cur >= clean_sc + 3.0;
                    let is_strong_extra_key = c.common_word_with_extra_key(clean_input);
                    let is_shrink_noise = (c.evidence.edits.typo_ins > 0 && !is_strong_extra_key)
                        || (c.evidence.edits.total_typos() > 0
                            && !is_strong_same_len_sub
                            && !is_strong_extra_key
                            && c.steps.iter().all(|s| s.freq < 5_000));
                    if c.is_full_coverage(input_len)
                        && is_shrink_noise
                        && c.text.chars().count() <= 2
                        && c.text.chars().count() < clean_chars
                        && c.source != CandidateSource::English
                        && c.evidence.personal_delta <= 0.0
                        && cur > ceiling
                    {
                        c.evidence.add_rule(ceiling - cur);
                    }
                }
            }
            // 2.5b+ 普通前缀词防越界：错拼词在 2.5b 被降权后，仅基于旧 top_score 定位锚点的
            // 普通 PrefixPhrase（lm_score == 0.0，不含带真实路径分的高置信进行态前缀）绝不能越过零错全覆盖候选
            // （如 guoyih 下 过亿/郭毅/过意/国医 反超全覆盖整词 过一会）。
            let best_zero_typo_full = normal_items
                .iter()
                .filter(|c| {
                    c.is_full_coverage(input_len)
                        && c.evidence.edits.total_typos() == 0
                        && c.source != CandidateSource::English
                })
                .map(|c| c.intrinsic_ranked_score())
                .reduce(f64::max);
            if let Some(full_top) = best_zero_typo_full {
                let max_plain_prefix = normal_items
                    .iter()
                    .filter(|c| {
                        !c.is_full_coverage(input_len)
                            && c.source == CandidateSource::PrefixPhrase
                            && c.evidence.lm_score == 0.0
                    })
                    .map(|c| c.intrinsic_ranked_score())
                    .reduce(f64::max);
                if let Some(pmax) = max_plain_prefix {
                    let shift = (pmax - (full_top - 1.5)).max(0.0);
                    if shift > 0.0 {
                        for c in &mut normal_items {
                            if !c.is_full_coverage(input_len)
                                && c.source == CandidateSource::PrefixPhrase
                                && c.evidence.lm_score == 0.0
                            {
                                c.evidence.add_rule(-shift);
                            }
                        }
                    }
                }
            }

            // 2.5c 零错完整中英混输保护（防吞掉中文尾声母的多打缩水词反杀，如 shuruflogo -> 输入法logo vs 输入logo）：
            let best_clean_mixed_en = normal_items
                .iter()
                .filter(|c| {
                    c.is_full_coverage(input_len)
                        && c.evidence.edits.total_typos() == 0
                        && c.evidence.edits.fuzzy == 0
                        && c.evidence.edits.english_segments > 0
                        && c.steps.len() >= 2
                        && c.steps.iter().all(|s| s.freq >= 1_000)
                })
                .max_by(|a, b| {
                    a.intrinsic_ranked_score()
                        .partial_cmp(&b.intrinsic_ranked_score())
                        .unwrap_or(Ordering::Equal)
                })
                .map(|c| (c.intrinsic_ranked_score(), c.text.chars().count()));
            if let Some((clean_sc, clean_chars)) = best_clean_mixed_en {
                let ceiling = clean_sc - 0.35;
                for c in &mut normal_items {
                    let cur = c.intrinsic_ranked_score();
                    if c.is_full_coverage(input_len)
                        && c.evidence.edits.typo_ins > 0
                        && c.evidence.edits.english_segments > 0
                        && c.text.chars().count() < clean_chars
                        && c.evidence.personal_delta <= 0.0
                        && cur > ceiling
                    {
                        c.evidence.add_rule(ceiling - cur);
                    }
                }
            }
            // 当输入恰为「1 个合法完整音节 + 末尾 1 声母」且没有任何高频 2 字混拼词（最高全覆盖分 < -28.6 且 lex < -5.2，
            // 如 dangh 下的冷门词 当红/当好/党和；而 shangh->上海、beij->北京、xig->习惯、pengy->朋友、zhongg->中国、
            // dangd->当代、dangs->当时、bangw->帮我、zheg->这个 等全在 -23~-26.6 区间，零误伤），
            // 将该精确音节的前 2 个高频单字（如 当/党，绝不含劈韵尾的 但）浮至首位，避免首屏被冷僻硬猜 2 字词占满！
            if input_len >= 3
                && !matches!(
                    clean_input.as_bytes()[input_len - 1],
                    b'a' | b'e' | b'i' | b'o' | b'u' | b'v'
                )
                && tj_core::SyllableTable::global()
                    .is_normal_syllable(&clean_input[..input_len - 1])
            {
                let mut best_full_score = f64::NEG_INFINITY;
                let mut has_common_mixed_word = false;
                for c in &normal_items {
                    if c.is_full_coverage(input_len) && c.source != CandidateSource::English {
                        let s = c.intrinsic_ranked_score();
                        if s > best_full_score {
                            best_full_score = s;
                        }
                        if c.steps.len() == 1
                            && ((c.evidence.edits.total_typos() == 0
                                && (s >= -17.5 || c.evidence.lex_score >= -5.2))
                                || (c.evidence.edits.total_typos() == 1
                                    && c.steps[0].freq >= 50_000
                                    && s >= -15.5))
                        {
                            has_common_mixed_word = true;
                        }
                    }
                }
                if best_full_score.is_finite() && !has_common_mixed_word {
                    let mut exact_char_indices: Vec<(usize, f64)> = normal_items
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| {
                            c.source == CandidateSource::SingleChar
                                && c.start == 0
                                && (c.end as usize) == input_len - 1
                                && c.evidence.edits.is_clean()
                                && c.steps.first().is_some_and(|s| s.freq >= 50_000)
                        })
                        .map(|(i, c)| (i, c.intrinsic_ranked_score()))
                        .collect();
                    exact_char_indices
                        .sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
                    for (rank, (idx, _)) in exact_char_indices.into_iter().take(2).enumerate() {
                        let target = best_full_score + 0.60 - (rank as f64) * 0.05;
                        let cur = normal_items[idx].intrinsic_ranked_score();
                        if cur < target {
                            normal_items[idx].evidence.add_rule(target - cur);
                        }
                    }
                }
            }
        }

        // 2.7 尾部未完成高频前缀态下的编辑距离纠错加倍惩罚（如 tameng->他们 vs 他能、renmeng->人们 vs 人能）：
        // 用户仍在继续打字（[0..n-1] 是高频精确 2+ 字词且末尾仅余 1 个未完成声母）时，
        // 优先尊重进行态前缀词，对非救命漏字类的编辑距离替换/换位/插入纠错加倍代价，杜绝过度猜错反超前缀词！
        let has_high_conf_tail_prefix = input_len >= 4
            && normal_items.iter().any(|c| {
                c.source == CandidateSource::PrefixPhrase
                    && (c.end as usize) + 1 == input_len
                    && c.evidence.lm_score < 0.0
                    && c.evidence.lm_score > -20.0
            });
        if has_high_conf_tail_prefix {
            for c in &mut normal_items {
                if c.is_full_coverage(input_len)
                    && c.source != CandidateSource::English
                    && c.evidence.edits.total_typos() > 0
                    && !c.correction_cost().is_single_del_high_freq
                {
                    let extra_pen = c.evidence.edit_penalty.abs().max(4.0);
                    c.evidence.add_rule(-extra_pen);
                }
            }
        }

        // 已有完整的“首声母 + 全拼”词典词时，同分附近优先保留原按键。
        // 只调整替换纠错和英文猜词。允许高置信纠错、用户词和前文消歧继续胜出。
        if !has_exact_full_cover
            && (3..=8).contains(&input_len)
            && normal_items
                .iter()
                .any(|c| c.matches_initial_and_syllable(clean_input) && c.steps[0].freq >= 500)
        {
            for c in &mut normal_items {
                if c.is_full_coverage(input_len)
                    && c.evidence.edits.typo_sub > 0
                    && !c.flags.contains(tj_core::WordFlags::USER)
                {
                    let penalty = if c.source == CandidateSource::English {
                        5.0
                    } else {
                        1.0
                    };
                    c.evidence.add_rule(-penalty);
                }
            }
        }

        // 内禀结构裁决完成后，在上下文消歧层入口执行结构边界护栏：
        // 静态 context_delta 只允许在结构合法的候选之间消歧，严禁让内禀不可信的拆字乱句
        // 或弱纠错借首字 2-gram 搭便车反超内禀胜出的合法词/高置信纠错整词。
        exact::apply_context_guard(&mut normal_items, clean_input, has_exact_full_cover);

        order::sort_and_select(
            &mut normal_items,
            input_len,
            has_exact_full_cover,
            first_page_typo_cap,
        );

        Self::place_pins(&mut normal_items, pinned_items);
        *candidates = normal_items;
    }

    /// 基础排序和展示层共用同位冲突处理。稳定排序后按原顺序插入，同位时新置顶优先。
    pub fn place_pins(items: &mut Vec<Candidate>, mut pins: Vec<(u8, Candidate)>) {
        pins.sort_by_key(|(slot, _)| *slot);
        for (slot, item) in pins {
            items.insert((slot as usize).min(items.len()), item);
        }
    }
}
