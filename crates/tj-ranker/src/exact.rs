use tj_core::{Candidate, CandidateSource, EngineConfig};
use tj_userdb::UserDb;

/// 仅接受分段边界不变的一次邻键替换。其它近音、简拼和重切分不能借此提前。
fn same_boundary_neighbor(parts: &[&str], corrected: &str) -> bool {
    let mut syllables = corrected.split('\'');
    let mut changed = false;
    for part in parts {
        let Some(other) = syllables.next() else {
            return false;
        };
        if part.len() != other.len() {
            return false;
        }
        for (a, b) in part.bytes().zip(other.bytes()) {
            if a != b {
                if changed || !tj_core::qwerty_neighbors(a).contains(&b) {
                    return false;
                }
                changed = true;
            }
        }
    }
    changed && syllables.next().is_none()
}

/// 在限分前比较原始路径。只为多词拼接保留一个明显更强的整词备选，
/// 不给已计过的语言分、词频或编辑代价二次加权。
fn best_neighbor_alternative(
    candidates: &[Candidate],
    input: &str,
    best: &Candidate,
    cfg: &EngineConfig,
    userdb: &UserDb,
) -> Option<usize> {
    let protected = |c: &Candidate| {
        if !c.is_full_coverage(input.len()) {
            return false;
        }
        // 分词加分已包含在路径总分中。只学过「看了」不能锁住「讨好看了」，
        // 真实的整句学习由下方按完整拼音查库保护。
        let exact_word = c.steps.len() == 1 || c.flags.contains(tj_core::WordFlags::USER);
        c.correction_cost().is_single_del_high_freq || (c.evidence.edits.is_clean() && exact_word)
    };
    if best.steps.len() < 2
        || !(6..=16).contains(&input.len())
        || !cfg.typo_enabled()
        || cfg.lm_weight <= 0.0
        || best.evidence.lm_score > -9.2 * cfg.lm_weight
        || !input.bytes().all(|b| b.is_ascii_lowercase())
        || !userdb.lookup_phrase(input).is_empty()
        || !userdb.lookup_cell_phrase(input).is_empty()
        || candidates.iter().any(protected)
    {
        return None;
    }
    let chars = best.text.chars().count();
    let parts = tj_core::SyllableTable::global().segment_min_syllables(input)?;
    if parts.len() != chars {
        return None;
    }
    let best_base = best.evidence.decoder_score();
    candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            let ev = &c.evidence;
            if c.source != CandidateSource::Sentence
                || !c.is_full_coverage(input.len())
                || ev.edits.typo_sub != 1
                || ev.edits.total_edits() != 1
                || c.text.chars().count() != chars
                || userdb.is_blocked(input, &c.text)
            {
                return false;
            }
            if c.steps.len() == 1 {
                let tail_isolated_single = chars == 3
                    && c.steps[0].freq >= 10_000
                    && best.steps.last().is_some_and(|s| {
                        s.word.chars().count() == 1 && !ends_with_eos_particle(&s.word)
                    });
                let score_ok = if tail_isolated_single {
                    ev.lm_score >= best.evidence.lm_score + 1.2
                        && c.intrinsic_score() >= best_base - 4.0
                } else {
                    c.intrinsic_score() >= best_base + if chars == 4 { -1.0 } else { 1.2 }
                };
                score_ok
                    && cfg.supports_word_substitution(chars, ev.lm_score, ev.lex_score, ev.edit_penalty)
                    && same_boundary_neighbor(&parts, &c.steps[0].pinyin)
            } else if chars == 3
                && c.steps.len() == 2
                && !ends_with_eos_particle(&best.text)
                && ends_with_eos_particle(&c.text)
                && best.evidence.lm_score <= -12.5
                && c.steps[0].freq >= 10_000
                && ev.lm_score >= -10.5
                && ev.lm_score >= best.evidence.lm_score + 3.0
            {
                let joined = format!("{}'{}", c.steps[0].pinyin, c.steps[1].pinyin);
                same_boundary_neighbor(&parts, &joined)
            } else {
                false
            }
        })
        .max_by(|(_, a), (_, b)| {
            a.intrinsic_score()
                .total_cmp(&b.intrinsic_score())
                .then_with(|| b.text.cmp(&a.text))
        })
        .map(|(idx, _)| idx)
}

/// 只有已通过内禀筛选入围首屏且原始路径明显领先的邻键整词，才能交给神经模型挑战原句。
/// 内禀结构裁决与是否有前文无关：有中文上文时同样放行，由神经模型结合真实上文消歧；
/// 共享首字时保留用户正在续写的前缀，如「快递蛋糕」与「快递单号」。
pub fn can_challenge_exact(best: &Candidate, alternate: &Candidate, _has_context: bool) -> bool {
    let ev = &alternate.evidence;
    if !ev.neighbor_alternative || best.steps.len() < 2 {
        return false;
    }
    let best_chars = best.text.chars().count();
    let alt_chars = alternate.text.chars().count();
    if best_chars != alt_chars {
        return false;
    }
    let same_first = alternate.text.chars().next() == best.text.chars().next();
    // 4 字共享首字保留用户正在续写的前缀（如「快递蛋糕」vs「快递单号」）；
    // 3 字时若原首选以非语气孤立单字结尾（如「影响+扫」「可以+无」），放行高频单步整词参与公平竞争。
    let tail_isolated_single_3 = best_chars == 3
        && alternate.steps.len() == 1
        && alternate.steps[0].freq >= 10_000
        && best.steps.last().is_some_and(|s| {
            s.word.chars().count() == 1 && !ends_with_eos_particle(&s.word)
        });
    if same_first && !tail_isolated_single_3 {
        return false;
    }
    if best_chars == 4 {
        ev.decoder_score() + ev.personal_delta >= best.evidence.decoder_score() - 1.0
    } else if best_chars == 3 {
        if tail_isolated_single_3 {
            ev.lm_score >= best.evidence.lm_score + 1.2
                && ev.decoder_score() + ev.personal_delta >= best.evidence.decoder_score() - 4.5
        } else {
            best.evidence.lm_score <= -12.5
                && ev.lm_score >= -10.5
                && ev.lm_score >= best.evidence.lm_score + 3.0
        }
    } else {
        false
    }
}

/// 原拼音首选及分数边界，比较时只读解码结果，避免读到一半已经限分的候选。
struct ExactAnchor {
    score: f64,
    lm: f64,
    chars: usize,
    steps_len: usize,
    anchor_freq: u32,
    strong_word: bool,
    single_syllable: bool,
    ends_with_particle: bool,
    eos_single_non_particle: bool,
    has_frag_singles: bool,
    /// 全拼下用户显式输入了撇号边界（如 fan'an），禁止单键漏字/MDL 错拼词反杀显式精确词。
    explicit_boundary: bool,
}

fn ends_with_eos_particle(text: &str) -> bool {
    text.chars().last().is_some_and(|ch| {
        matches!(ch, '了' | '吗' | '呢' | '吧' | '啊' | '呀' | '哦' | '嘛' | '啦')
    })
}

fn credible(c: &Candidate, len: usize, single_syllable: bool) -> bool {
    if !c.is_full_coverage(len)
        || !c.evidence.edits.is_clean()
        || c.evidence.edits.english_segments > 0
        || c.source == CandidateSource::English
        || c.evidence.edit_penalty <= -6.0
    {
        return false;
    }
    if single_syllable || c.flags.contains(tj_core::WordFlags::USER) {
        return true;
    }
    if let [word] = c.steps.as_slice() {
        return word.freq
            >= if c.text.chars().count() == 2 {
                450
            } else {
                1_000
            };
    }
    let chars = c.text.chars().count().max(1);
    if c.steps.iter().all(|s| s.word.chars().count() == 1) {
        return c.evidence.lm_score > -7.2 * (chars as f64);
    }
    let transitions = c.steps.len().saturating_sub(1) as f64;
    c.evidence.lm_score > -14.5 - 4.0 * transitions && c.steps.iter().all(|s| s.freq >= 300)
}

impl ExactAnchor {
    /// 返回 (可信路径的分数上限, 是否命中软邻键竞争资格)。None 表示弱纠错。
    fn ceiling(&self, c: &Candidate) -> (Option<f64>, bool) {
        let cost = c.correction_cost();
        let deletion = cost.is_single_del_high_freq;
        if self.single_syllable && cost.total_typos > 0 {
            return (None, false);
        }
        // 只有超高频单步漏字词可越过模型未见的弱原词，例如 gongzu 下的「工作」。
        if deletion
            && !self.explicit_boundary
            && c.steps[0].freq >= 50_000
            && c.evidence.lm_score > -12.0
            && (self.lm <= -15.5 || (self.lm <= -10.8 && self.anchor_freq < 5_000))
            && !self.strong_word
        {
            return (Some(f64::INFINITY), false);
        }
        let cand_intrinsic = c.intrinsic_score();
        // 只在句尾原本被拆为单字、补全一个韵母后有充分证据时放行。
        if !self.explicit_boundary && !self.strong_word && self.has_frag_singles
            && c.evidence.edits.incomplete_tail == 1 && c.evidence.edits.total_edits() == 1
            && c.steps.len() + 1 == self.steps_len && c.text.chars().count() == self.chars
            && c.steps.last().is_some_and(|s| s.kind == tj_core::EdgeKind::IncompleteTail
                && s.freq >= 100_000 && s.pinyin.ends_with("uo"))
            && c.evidence.lm_score > self.lm + 1.5 && cand_intrinsic > self.score + 2.0
        {
            return (Some(f64::INFINITY), false);
        }
        // 最小描述长度（MDL）纠错：当高频单步 1-edit 换位/替换整词比多步拆字锚点字数更少且原始内禀分大幅领先
        // （如 xiazia -> 下载 vs 瞎子啊、suijian -> 时间 vs 随即按），允许直接越过非成词锚点，不误伤任何等长或高频成词原句。
        if !self.explicit_boundary
            && c.steps.len() == 1
            && cost.total_typos == 1
            && ((c.evidence.edits.typo_swap == 1 && c.steps[0].freq >= 50_000)
                || (c.evidence.edits.typo_sub == 1 && c.steps[0].freq >= 100_000))
            && c.text.chars().count() < self.chars
            && !self.strong_word
            && cand_intrinsic >= self.score + 4.5
        {
            return (Some(f64::INFINITY), false);
        }
        // 高置信局部纠错恢复（Two-Pass 精确覆盖异常点，如 jintianbucu->今天不错、jintantianqibucuo->今天天气不错、
        // woyaohekaifei->我要喝咖啡、kaifei->咖啡、xieixie->谢谢）：
        // 严格要求精确锚点自身存在明显低频词/连续单字碎片或极差 LM，且单错纠错句在扣除全额编辑惩罚后
        // 仍同时大幅领先 LM 与总内禀分，绝不误伤任何流畅正常精确句。
        if !self.explicit_boundary
            && !self.strong_word
            && !self.single_syllable
            && cost.total_typos == 1
            && c.evidence.edits.total_edits() == 1
        {
            let same_chars_recovery = c.text.chars().count() == self.chars
                && (self.anchor_freq < 2_500
                    || self.has_frag_singles
                    || self.lm <= -4.5 * (self.chars as f64))
                && ((c.evidence.lm_score >= self.lm + 4.5 && cand_intrinsic >= self.score + 2.0)
                    || (c.steps.len() < self.steps_len
                        && self.has_frag_singles
                        && c.steps.iter().all(|s| s.freq >= 10_000)
                        && c.evidence.lm_score >= self.lm + 1.5
                        && cand_intrinsic >= self.score + 0.5));
            // 高证据长句尾漏/中段漏键/多按/碎片邻键放行（如 地铁闸->地铁站、一系->一下、怎么把->怎么办、汇集->回家、山屋->上午、发开->打开）：
            // 对邻键替换（TypoSub）严格要求原句存在连续单字碎片，绝不误纠合法新词/表达（如 豆包->都好、伟大高吗->伟大好吗）。
            let allow_high_ev_kind = c.evidence.edits.typo_sub == 0 || self.has_frag_singles;
            let high_evidence_long = self.chars >= 5
                && allow_high_ev_kind
                && c.text.chars().count() == self.chars
                && c.steps.len() <= self.steps_len
                && (self.eos_single_non_particle
                    || self.anchor_freq < 8_000
                    || c.steps.len() < self.steps_len)
                && c.steps.iter().all(|s| s.freq >= 3_000)
                && c.evidence.lm_score >= self.lm + 4.8
                && cand_intrinsic >= self.score + 1.5;
            // 减 1 字合并恢复（如 zhejuahua 删孤立元音 -> 这句话、ti+na 换位 -> tian、ti+a 补韵尾 -> tian）：
            // 仅放行 Ins/Swap/Del（排除 Sub），按词长分档校验词频（3+ 字整词天然在 1500+），需步数减少、LM 与内禀分大幅领先。
            let shrink_merged_recovery = self.chars >= 5
                && c.evidence.edits.typo_sub == 0
                && c.text.chars().count() + 1 == self.chars
                && c.steps.len() < self.steps_len
                && c.steps.iter().all(|s| {
                    s.freq >= if s.word.chars().count() >= 3 { 1_500 } else { 5_000 }
                })
                && c.evidence.lm_score >= self.lm + 5.0
                && cand_intrinsic >= self.score + 2.0;
            // 跨音节借韵母漏声母恢复（如 今天天求撮 5字 -> 今天天气不错 6字）：需原句有连续单字碎片且纠错句压倒性领先。
            let split_omission_recovery = self.chars >= 5
                && self.has_frag_singles
                && c.text.chars().count() == self.chars + 1
                && c.steps.iter().all(|s| s.freq >= 5_000)
                && c.evidence.lm_score >= self.lm + 8.0
                && cand_intrinsic >= self.score + 3.0;
            let long_sentence_recovery = self.chars >= 4
                && c.steps.len() >= 2
                && (same_chars_recovery
                    || high_evidence_long
                    || shrink_merged_recovery
                    || split_omission_recovery);
            let short_gibberish_recovery = self.chars <= 3
                && self.lm <= -18.0
                && c.steps.len() == 1
                && c.steps[0].freq >= 10_000
                && c.evidence.lm_score >= self.lm + 10.0
                && cand_intrinsic >= self.score + 6.0;
            // 已启用 8×448 神经终审的长句局部恢复（long_exact_rival）：
            // 除非静态内禀分呈现压倒性优势（>= +12.0，原句确系彻底死拼），
            // 否则统一控顶在精确锚点 -0.35 之下交由 8×448 全句语义终审，
            // 彻底杜绝静态 .gram 偏好误纠正常精确句（如 晴朗 -> 清凉）。
            if self.chars >= 5 && c.evidence.long_exact_rival && !c.steps.is_empty() {
                if long_sentence_recovery && cand_intrinsic >= self.score + 12.0 {
                    return (Some(f64::INFINITY), false);
                }
                return (Some(self.score - 0.35), false);
            }
            if long_sentence_recovery || short_gibberish_recovery {
                return (Some(f64::INFINITY), false);
            }
        }
        // 软邻键竞争窗口（#2–#5）：
        // 当零错锚点是多步普通拼句（非强单步整词、非单音节、非句末语气词自然句）且为 3–4 字时，
        // 允许同排物理紧邻（edit_penalty >= -4.75，如 o↔i / g↔h）且高频自然的 1-edit 邻键短语
        // （如 你还小 / 你搞笑 / 你还笑）保留真实内禀分差，在不超过 #1 零错锚点的前提下进入竞争池；
        // 跨排斜键误触（如 h↔y 的 你要小）及高置信语气词句（你好呀 / 吃饭了 / 想你呀）严禁渗入首屏。
        let soft_neighbor_rival = !self.single_syllable
            && !self.strong_word
            && !self.ends_with_particle
            && (3..=4).contains(&self.chars)
            && c.text.chars().count() == self.chars
            && c.evidence.edits.typo_sub == 1
            && c.evidence.edits.total_edits() == 1
            && c.evidence.edit_penalty >= -4.75
            && c.steps.len() <= 2
            && ((c.evidence.lm_score > -14.5 && cand_intrinsic >= self.score - 9.0)
                || (c.steps.iter().all(|s| s.freq >= 5_000)
                    && c.evidence.lm_score > -24.5
                    && cand_intrinsic >= self.score - 19.0));
        if soft_neighbor_rival {
            return (Some(self.score - 0.35), true);
        }
        let trusted = cost.is_fuzzy
            || cost.total_typos == 0
            || c.evidence.neighbor_alternative
            || (deletion && cand_intrinsic >= self.score - 10.0)
            || (cost.total_typos == 1
                && c.steps.len() == 1
                && c.steps[0].freq >= 100_000
                && cand_intrinsic >= self.score - 6.0
                && !self.strong_word
                && self.lm <= -14.5);
        (trusted.then_some(self.score - 0.25), false)
    }
}

fn limit(c: &mut Candidate, ceiling: f64) {
    let score = c.intrinsic_ranked_score();
    if score > ceiling {
        c.evidence.add_rule(ceiling - score);
    }
}

pub(super) fn adjust(
    items: &mut [Candidate],
    raw: &str,
    input: &str,
    userdb: &UserDb,
    cfg: &EngineConfig,
    allow_neighbor: bool,
) {
    let len = input.len();
    let single_syllable = tj_core::SyllableTable::global().is_normal_syllable(input);
    let Some(best) = items
        .iter()
        .filter(|c| credible(c, len, single_syllable))
        .max_by(|a, b| {
            a.intrinsic_score()
                .partial_cmp(&b.intrinsic_score())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    else {
        return;
    };
    let anchor = ExactAnchor {
        score: best.intrinsic_score(),
        lm: best.evidence.lm_score,
        chars: best.text.chars().count(),
        steps_len: best.steps.len(),
        anchor_freq: best.steps.iter().map(|s| s.freq).min().unwrap_or(0),
        single_syllable,
        ends_with_particle: ends_with_eos_particle(&best.text),
        eos_single_non_particle: best.steps.last().is_some_and(|s| {
            s.word.chars().count() == 1 && !ends_with_eos_particle(&s.word)
        }),
        has_frag_singles: best
            .steps
            .windows(2)
            .any(|w| w[0].word.chars().count() == 1 && w[1].word.chars().count() == 1),
        strong_word: best.steps.len() == 1
            && best.steps[0].freq >= 10_000
            && best.text.chars().count() >= 2,
        explicit_boundary: raw.contains('\'')
            && !cfg.shuangpin.is_shuangpin()
            && !cfg.shuangpin.is_yinxing(),
    };
    if allow_neighbor && raw == input && !cfg.shuangpin.is_shuangpin() {
        if let Some(idx) = best_neighbor_alternative(items, input, best, cfg, userdb) {
            items[idx].evidence.neighbor_alternative = true;
        }
    }

    // 每条完整路径只分类一次。前缀、单字和弱纠错共用本轮内禀统计值。
    let mut min_clean = anchor.score;
    let mut min_trusted = anchor.score;
    let mut max_single = f64::NEG_INFINITY;
    let mut max_prefix = f64::NEG_INFINITY;
    let mut weak = Vec::new();
    for (idx, c) in items.iter_mut().enumerate() {
        if !c.is_full_coverage(len) {
            if c.source == CandidateSource::SingleChar {
                max_single = max_single.max(c.intrinsic_ranked_score());
            } else if c.source == CandidateSource::PrefixPhrase {
                min_clean = min_clean.min(c.intrinsic_ranked_score());
                if c.evidence.lm_score == 0.0 {
                    max_prefix = max_prefix.max(c.intrinsic_ranked_score());
                }
            }
        } else if c.evidence.edits.is_clean() {
            min_clean = min_clean.min(c.intrinsic_ranked_score());
            min_trusted = min_trusted.min(c.intrinsic_ranked_score());
        } else if c.source != CandidateSource::English {
            match anchor.ceiling(c) {
                (Some(ceiling), is_soft_neighbor) => {
                    if is_soft_neighbor {
                        c.evidence.soft_neighbor_rival = true;
                    }
                    limit(c, ceiling);
                    if c.evidence.edits.fuzzy > 0 || c.evidence.edits.total_typos() > 0 {
                        min_trusted = min_trusted.min(c.intrinsic_ranked_score());
                    }
                }
                (None, _) => weak.push(idx),
            }
        }
    }
    let mut max_weak = f64::NEG_INFINITY;
    for &idx in &weak {
        max_weak = max_weak.max(items[idx].intrinsic_ranked_score());
    }
    let single_ceiling = (min_trusted - 2.0).min(anchor.score - 15.0);
    let effective_single_top = if max_single.is_finite() {
        max_single.min(single_ceiling)
    } else {
        single_ceiling
    };
    let weak_ceiling = (effective_single_top - 4.0).min(min_clean - 2.0);
    // 整组平移弱纠错候选，保证全部低于 weak_ceiling 的同时保留内部真实强弱分差，避免截成同分。
    let weak_shift = (max_weak - weak_ceiling).max(0.0);
    if weak_shift > 0.0 {
        for idx in weak {
            items[idx].evidence.add_rule(-weak_shift);
        }
    }

    // 整组平移保留原有字频顺序，避免逐字截断造成同分。
    let single_shift = (max_single - single_ceiling).max(0.0);
    let prefix_shift = (max_prefix - (anchor.score - 1.5)).max(0.0);
    if single_shift == 0.0 && prefix_shift == 0.0 {
        return;
    }
    for c in items.iter_mut().filter(|c| !c.is_full_coverage(len)) {
        if c.source == CandidateSource::SingleChar && single_shift > 0.0 {
            c.evidence.add_rule(-single_shift);
        } else if c.source == CandidateSource::PrefixPhrase
            && c.evidence.lm_score == 0.0
            && prefix_shift > 0.0
        {
            c.evidence.add_rule(-prefix_shift);
        }
    }
}

/// 内禀结构层到上下文消歧层的结构边界护栏：
/// 静态 `context_delta` 只允许在结构合法的同层候选间消歧，严禁颠覆内禀层确立的合法性裁决：
/// 1. 若内禀胜出者是单步整词（含获准越过锚点的高置信单步纠错词，如「工作」「言简意赅」「马太效应」），
///    禁止内禀不可信（`!credible`）的多步拆字乱句或极低频原词靠首字 2-gram 搭便车反超；
/// 2. 在精确全拼覆盖下，禁止普通/弱纠错借正向 `context_delta` 越过可信精确锚点；
/// 3. 避免负 `context_delta` 让全覆盖候选跌到无 LM 普通前缀词/部分单字之下。
pub(super) fn apply_context_guard(
    items: &mut [Candidate],
    input: &str,
    has_exact_full_cover: bool,
) {
    if !items.iter().any(|c| c.evidence.context_delta != 0.0) {
        return;
    }
    let len = input.len();
    let single_syllable = tj_core::SyllableTable::global().is_normal_syllable(input);

    // 1. 精确全拼覆盖下定位内禀胜出者（排除英文与特殊直出项）：
    //    `credible()` 要求 `edits.is_clean()`，仅适用于精确全拼场景；
    //    非精确简拼/混拼场景（如 `比如我 + dalhenduo -> 打了很多`）的零错多步混拼短语受规则 2 保护，不按 `credible()` 封杀。
    let best_intrinsic = items
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.is_full_coverage(len)
                && !matches!(
                    c.source,
                    CandidateSource::English | CandidateSource::Special | CandidateSource::EmojiOrSymbol
                )
        })
        .max_by(|(_, a), (_, b)| {
            a.intrinsic_ranked_score()
                .partial_cmp(&b.intrinsic_ranked_score())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, c)| {
            (
                i,
                c.steps.len() == 1,
                c.evidence.edits.total_typos() > 0,
                c.score(),
                c.intrinsic_ranked_score(),
            )
        });

    if has_exact_full_cover {
        if let Some((top_idx, top_is_single, top_is_typo, top_final, _)) = best_intrinsic {
            if top_is_single {
                let cap = top_final - 0.25;
                for (idx, c) in items.iter_mut().enumerate() {
                    if idx == top_idx
                        || !c.is_full_coverage(len)
                        || matches!(
                            c.source,
                            CandidateSource::English
                                | CandidateSource::Special
                                | CandidateSource::EmojiOrSymbol
                        )
                        || c.flags.contains(tj_core::WordFlags::USER)
                    {
                        continue;
                    }
                    let is_cred = credible(c, len, single_syllable);
                    let is_clean_cross_commit =
                        c.evidence.edits.is_clean() && c.evidence.context_delta >= 2.5;
                    let blocked_by_structure = if top_is_typo {
                        // 单步纠错整词在内禀层胜出（说明精确原拼无强锚点或被高置信纠错越过）：
                        // 任何内禀不可信候选（拆字乱句、极低频冷词）不可靠静态首字搭配反超它。
                        !is_cred && !(c.steps.len() == 1 && c.evidence.edits.total_typos() > 0)
                    } else {
                        // 单步零错词在内禀层胜出：禁止内禀不可信的多步拆字乱句借首字搭配反超，
                        // 但放行跨提交强搭配的零错多步断词（如「在我的电 + 脑上」）。
                        c.steps.len() >= 2 && !is_cred && !is_clean_cross_commit
                    };
                    if blocked_by_structure && c.score() > cap {
                        let excess = c.score() - cap;
                        c.evidence.context_delta -= excess;
                    }
                }
            }
        }
    }

    // 2. 保护零错锚点不被已降权或非允许越界的错拼候选借正向 context_delta 推翻 L4 结构裁决
    //    - 精确覆盖下：锚点为最高可信精确候选；
    //    - 非精确覆盖下（如简拼/混拼 yuytiao）：锚点为最高零错全覆盖中文候选（保护 2.5/2.5b/2.5c 降权结果不被「还有+一条」反杀）。
    let zero_typo_anchor = if has_exact_full_cover {
        items
            .iter()
            .filter(|c| credible(c, len, single_syllable))
            .max_by(|a, b| {
                a.intrinsic_ranked_score()
                    .partial_cmp(&b.intrinsic_ranked_score())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|c| (c.score(), c.intrinsic_ranked_score()))
    } else {
        items
            .iter()
            .filter(|c| {
                c.is_full_coverage(len)
                    && c.evidence.edits.total_typos() == 0
                    && !matches!(
                        c.source,
                        CandidateSource::English
                            | CandidateSource::Special
                            | CandidateSource::EmojiOrSymbol
                    )
            })
            .max_by(|a, b| {
                a.intrinsic_ranked_score()
                    .partial_cmp(&b.intrinsic_ranked_score())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|c| (c.score(), c.intrinsic_ranked_score()))
    };
    if let Some((anchor_final, anchor_intrinsic)) = zero_typo_anchor {
        let cap = anchor_final - 0.25;
        for c in items.iter_mut() {
            if !c.is_full_coverage(len)
                || c.evidence.edits.total_typos() == 0
                || c.source == CandidateSource::English
                || c.flags.contains(tj_core::WordFlags::USER)
            {
                continue;
            }
            let allowed_cross = if has_exact_full_cover {
                c.intrinsic_ranked_score() > anchor_intrinsic
                    || (c.correction_cost().is_single_del_high_freq
                        && (c.evidence.rule_delta() >= -1e-6
                            || c.steps.first().is_some_and(|s| s.freq >= 30_000)))
                    || c.evidence.neighbor_alternative
            } else {
                // 非精确覆盖下，未被 L4 规则降权（rule_delta >= 0）的合法纠错仍可参与正常语境消歧；
                // 已被 L4 2.5/2.5b/2.5c 明确压低的错拼词（rule_delta < 0，如缩水词 一条）禁止借 context_delta 翻盘。
                c.evidence.rule_delta() >= -1e-6
            };
            if !allowed_cross && c.evidence.context_delta > 0.0 && c.score() > cap {
                let excess = (c.score() - cap).min(c.evidence.context_delta);
                c.evidence.context_delta -= excess;
            }
        }
    }

    // 3. 避免全覆盖中文胜出者因无跨句搭配拿负 context_delta 后，被不参与中文 LM 的
    //    普通前缀词、部分单字或内禀更低的兜底英文项（如 `woyongRust` 反杀 `我用Rust`）反超。
    let best_full_pair = items
        .iter()
        .filter(|c| {
            c.is_full_coverage(len)
                && !matches!(
                    c.source,
                    CandidateSource::English | CandidateSource::Special | CandidateSource::EmojiOrSymbol
                )
        })
        .max_by(|a, b| {
            a.score()
                .partial_cmp(&b.score())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|c| (c.score(), c.intrinsic_ranked_score()));
    if let Some((full_top, full_top_intrinsic)) = best_full_pair {
        let max_plain_prefix = items
            .iter()
            .filter(|c| {
                !c.is_full_coverage(len)
                    && c.source == CandidateSource::PrefixPhrase
                    && c.evidence.lm_score == 0.0
            })
            .map(|c| c.score())
            .reduce(f64::max);
        if let Some(pmax) = max_plain_prefix {
            let shift = (pmax - (full_top - 1.5)).max(0.0);
            if shift > 0.0 {
                for c in items.iter_mut() {
                    if !c.is_full_coverage(len)
                        && c.source == CandidateSource::PrefixPhrase
                        && c.evidence.lm_score == 0.0
                    {
                        c.evidence.add_rule(-shift);
                    }
                }
            }
        }
        let max_partial_single = items
            .iter()
            .filter(|c| {
                !c.is_full_coverage(len)
                    && c.source == CandidateSource::SingleChar
                    && c.evidence.rule_delta() <= 5.0
            })
            .map(|c| c.score())
            .reduce(f64::max);
        if let Some(smax) = max_partial_single {
            let shift = (smax - (full_top - 15.0)).max(0.0);
            if shift > 0.0 {
                for c in items.iter_mut() {
                    if !c.is_full_coverage(len)
                        && c.source == CandidateSource::SingleChar
                        && c.evidence.rule_delta() <= 5.0
                    {
                        c.evidence.add_rule(-shift);
                    }
                }
            }
        }
        let en_cap = full_top - 0.5;
        for c in items.iter_mut() {
            if c.is_full_coverage(len)
                && c.source == CandidateSource::English
                && c.evidence.lm_score == 0.0
                && c.evidence.context_delta == 0.0
                && c.intrinsic_ranked_score() < full_top_intrinsic
                && c.score() > en_cap
            {
                c.evidence.add_rule(en_cap - c.score());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::same_boundary_neighbor;

    #[test]
    fn neighbor_requires_one_adjacent_key_and_identical_boundaries() {
        let parts = ["tao", "hao", "chi", "le"];
        assert!(same_boundary_neighbor(&parts, "tai'hao'chi'le"));
        for other in [
            "tao'hao'chi'le",
            "tan'hao'chi'le",
            "tai'gao'chi'le",
            "tai'hao'chi",
            "tai'hao'chi'le'a",
            "ta'ihao'chi'le",
        ] {
            assert!(!same_boundary_neighbor(&parts, other), "{other}");
        }
    }
}
