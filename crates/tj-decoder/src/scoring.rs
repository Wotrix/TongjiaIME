//! 先计算与前文无关的词边分数，扩展路径时再加上语言模型、跨词切分和用户搭配。
use super::{compute_edit_penalty, WordEdge};
use tj_core::{EdgeKind, EditVector, EngineConfig, PathEvidence, PositionRole, WordFlags};
use tj_lm::GramLm;
use tj_userdb::UserScoring;

#[inline]
pub(super) fn lexical_prior(freq: u32, cfg: &EngineConfig) -> f64 {
    ((freq as f64 + 1.0).ln() - cfg.lex_log_norm).clamp(-14.0, 0.0)
}

/// 只决定是否值得把低频整词交给解码器，不能把预筛分再次加到路径上。
/// 字数相同的单步路径结构分相等。只看真实的整词共现，不使用长词 OOV 保底。
pub(super) fn supported_substitution(
    lm: &GramLm,
    cfg: &EngineConfig,
    word: &str,
    freq: u32,
) -> bool {
    cfg.supports_word_substitution(
        word.chars().count(),
        cfg.lm_weight * lm.transition_score_with_freq("", word, PositionRole::Single, freq),
        cfg.lex_weight * lexical_prior(freq, cfg),
        -cfg.typo_sub_penalty,
    )
}

/// 搜索树中的每个节点只保存解码分数。首屏调序信息仅在回溯输出时分配。
#[derive(Clone, Copy, Default)]
pub(super) struct BeamEvidence {
    pub lm_score: f64,
    pub context_delta: f64,
    pub lex_score: f64,
    pub structure_score: f64,
    pub edit_penalty: f64,
    pub personal_delta: f64,
    pub edits: EditVector,
}

impl BeamEvidence {
    #[inline]
    pub fn emit(self) -> PathEvidence {
        PathEvidence {
            lm_score: self.lm_score,
            context_delta: self.context_delta,
            lex_score: self.lex_score,
            structure_score: self.structure_score,
            edit_penalty: self.edit_penalty,
            edits: self.edits,
            ranker_delta: self.personal_delta,
            personal_delta: self.personal_delta,
            ..Default::default()
        }
    }

    #[inline]
    pub fn intrinsic_score(self) -> f64 {
        self.lm_score + self.lex_score + self.structure_score + self.edit_penalty + self.personal_delta
    }
}

pub(super) struct EdgeScore {
    pub role: PositionRole,
    pub boundary: super::boundary::Boundary,
    pub lex: f64,
    pub structure: f64,
    pub edit: f64,
    pub personal_phrase: bool,
    pub backoff_weight: f64,
    unigram: f64,
    skip_penalty: f64,
    oov_relief: f64,
    end_particle: bool,
    is_abbrev_single: bool,
}

impl EdgeScore {
    pub fn prepare(
        edge: &WordEdge,
        lattice: &tj_lattice::SpellingLattice,
        cfg: &EngineConfig,
        learning: Option<&mut UserScoring<'_>>,
    ) -> Self {
        let input_len = lattice.len();
        // 跳过惩罚按“用户实际敲的编码”记账（observe_selection_feedback 的 clean_active）：
        // 简拼/残尾候选的 clean_pinyin 是补全后的整词拼音（如 shib→识别 的 shibie），
        // 若用 clean_pinyin 查表会永远查不到，短码被跳过的高频词将得不到任何降权。
        let typed_key = lattice.input.clean.as_str();
        let role = match (edge.start == 0, edge.end as usize == input_len) {
            (true, true) => PositionRole::Single,
            (true, false) => PositionRole::Bos,
            (false, true) => PositionRole::Eos,
            (false, false) => PositionRole::Mid,
        };
        let (uni, skip_penalty, oov_relief, typo_scale) = match learning {
            Some(db) => {
                let u = db.unigram_boost(&edge.clean_pinyin, &edge.word);
                if cfg.enable_auto_adapt {
                    let skip_key = if typed_key.is_empty() { edge.clean_pinyin.as_str() } else { typed_key };
                    let sp = if edge.flags.contains(WordFlags::PINNED)
                        || edge.flags.contains(WordFlags::USER)
                    {
                        0.0
                    } else {
                        db.skip_penalty_for(skip_key, &edge.clean_pinyin, &edge.word)
                    };
                    let relief = if (2..=6).contains(&edge.word_chars) {
                        db.fresh_vocab_oov_relief(&edge.word)
                    } else {
                        0.0
                    };
                    (u, sp, relief, db.typo_penalty_scale())
                } else {
                    (u, 0.0, 0.0, 1.0)
                }
            }
            None => (0.0, 0.0, 0.0, 1.0),
        };
        let (uni, backoff_weight) = preference(edge, uni);
        let log_p_lex = lexical_prior(edge.freq, cfg);
        // 只给四字以上纯简拼整词增加温和词频梯度（unigram_quality 已纳入校准词频，避免双倍扣税压垮四字整词）。
        let extra_jp4_lex = if edge.word_chars >= 4
            && edge.kind == EdgeKind::Abbrev
            && edge.edits.total_typos() == 0
        {
            0.15 * log_p_lex
        } else {
            0.0
        };
        let lex_delta = cfg.lex_weight * log_p_lex + extra_jp4_lex;

        // 词数和音节数分开计算，英文片段按一个音节计。
        let syl_units = if edge.kind == EdgeKind::English {
            1.0
        } else {
            edge.word_chars.max(1) as f64
        };
        let struct_delta = -cfg.segment_penalty - cfg.syllable_penalty * syl_units
            + cfg.multi_char_word_bonus * (edge.word_chars.saturating_sub(1) as f64);

        let base_edit_pen = compute_edit_penalty(&edge.edits, cfg);
        let scaled_edit_pen = if edge.edits.total_typos() > 0 {
            base_edit_pen * typo_scale
        } else {
            base_edit_pen
        };

        // 多步路径内的个人学习按「输入完整度」单调衰减（独立查词 role==Single 与句中精确全拼多字词仍享 100% 全额权重）：
        // 1) 句中单字简拼/残尾（h→好、l→了、m→么）：封顶 0.8，防 4 步拆单字累加 +30~40 分碾压多字整词；
        // 2) 句中纯首字母简拼多字词（如句尾 lm→里面）：25% 封顶 1.2，防高频全拼词白嫖简拼劫持「完成了吗/搞定了吗」；
        // 3) 句中半拼多字词（如 zuo'h→做好、hao'd→好的）：50% 封顶 2.2，保留温和习惯又不失衡；
        // 4) 句中精确全拼单字（如 ni+hao→你+好）：25% 封顶 0.90，防两步常用单字合砍 +4.0 反杀词典单步整词（你好）并绕过整词降权。
        let in_multi = role != PositionRole::Single;
        let abbrev_cnt = edge.edits.abbrev + edge.edits.zh_ch_sh_abbrev;
        let has_abbrev_or_tail = abbrev_cnt > 0 || edge.edits.incomplete_tail > 0;
        let is_abbrev_single = in_multi && edge.word_chars == 1 && has_abbrev_or_tail;
        let raw_uni = cfg.user_unigram_weight * uni;
        let bounded_uni = if !in_multi {
            raw_uni
        } else if edge.word_chars == 1 {
            if has_abbrev_or_tail {
                raw_uni.min(0.8)
            } else {
                (raw_uni * 0.25).min(0.90)
            }
        } else if has_abbrev_or_tail {
            if abbrev_cnt >= edge.word_chars {
                (raw_uni * 0.25).min(1.2)
            } else {
                (raw_uni * 0.50).min(2.2)
            }
        } else {
            raw_uni
        };

        Self {
            role,
            boundary: super::boundary::Boundary::prepare(
                edge, &lattice.input.clean, lattice.input.soft_boundaries[edge.start as usize],
            ),
            lex: lex_delta,
            structure: struct_delta,
            edit: -(scaled_edit_pen + edge.extra_penalty),
            // 生僻单字只参与渐进学习，不能再拿自造词的模型保底分。
            personal_phrase: edge.word_chars > 1 && edge.flags.contains(WordFlags::USER),
            backoff_weight,
            unigram: bounded_uni,
            skip_penalty,
            oov_relief,
            end_particle: uni > 0.0
                && role == PositionRole::Eos
                && edge.word_chars == 1
                && tj_lm::EOS_PARTICLES.contains(&edge.word.as_str()),
            is_abbrev_single,
        }
    }

    #[inline]
    pub fn personal_delta(
        &self,
        learning: Option<&mut UserScoring<'_>>,
        cfg: &EngineConfig,
        prev: &str,
        word: &str,
        corrected_prefix: bool,
        step_lm: f64,
    ) -> f64 {
        let Some(db) = learning else { return 0.0 };
        // 单独选过“了/吗/呢”等不能证明前文纠错合理，且在多步句末封顶于温和提权，
        // 防止高频单字语气词（如反复输入“了”）放大冷门拆词（逃归+了）反杀单步整词（太贵了）。
        let mut score = if corrected_prefix && self.end_particle {
            0.0
        } else if self.end_particle {
            self.unigram.min(1.2)
        } else {
            self.unigram
        };
        if !prev.is_empty() {
            let bi_scale = if self.is_abbrev_single { 0.35 } else { 1.0 };
            score += bi_scale * cfg.user_bigram_weight * db.bigram_boost(prev, word);
        }
        if cfg.enable_auto_adapt {
            score += self.skip_penalty;
            // 当静态 `.gram` 对本地高频新词（如「大模型」）给出低分/OOV（<= -8.0）时，平滑补偿老语料欠曝鸿沟
            if self.oov_relief > 0.0 && step_lm <= -8.0 {
                score += self.oov_relief;
            }
        }
        score
    }
}

/// 低频单字逐渐增加学习权重，超过满权重的一半才开始补语言模型缺失分。
fn preference(edge: &WordEdge, uni: f64) -> (f64, f64) {
    if edge.freq >= 30_000 {
        (uni, 1.0)
    } else if edge.word_chars == 1 && uni > 0.0 && edge.edits.is_clean() {
        let adjusted = uni * (uni / 3.0).min(1.0);
        (adjusted, (adjusted / 1.5 - 1.0).clamp(0.0, 1.0))
    } else {
        (uni, 0.0)
    }
}
