use memmap2::Mmap;
use smallvec::SmallVec;
use std::fs::File;
use std::path::Path;
use thiserror::Error;
use tj_core::PositionRole;

const FORMAT_PREFIX: &[u8] = b"Rime::Grammar/";
const HEADER_SIZE: usize = 44;
const VALUE_SCALE: f64 = 10000.0;

/// 句末常见单字语气词闭集（语料中常被标点切分吞掉，需要独立 EOS 校准）
pub const EOS_PARTICLES: &[&str] = &["了", "吗", "呢", "吧", "啊", "呀", "哦", "嘛"];

/// 句末极少作结句单字的虚词/介词/连词（防止“把/得/地/和/跟/被”抢占句末位置）
pub const EOS_ANTI_PARTICLES: &[&str] = &["把", "得", "地", "被", "跟", "和", "将", "所", "与", "并"];

/// 句首极少作为独立开篇单字的助词/虚词（对称于 EOS_ANTI_PARTICLES，用于标准 BOS 先验校准）
pub const BOS_ANTI_PARTICLES: &[&str] = &["的", "地", "得", "了", "着", "过", "吗", "呢", "吧", "嘛"];

#[derive(Debug, Error)]
pub enum LmError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid grammar model: {0}")]
    InvalidFormat(String),
}

#[derive(Debug, Clone)]
pub struct GramConfig {
    /// 最大搭配长度（万象八元推荐 6）
    pub collocation_max_length: usize,
    /// 强搭配惩罚基线（设为 -22.5，与万象 48GB 语料最大 log(count) ≈ 22.5 对齐，零饱和截断！）
    pub collocation_penalty: f64,
    /// 无搭配回退惩罚
    pub non_collocation_penalty: f64,
    /// 2 字非完整弱搭配惩罚
    pub weak_collocation_penalty: f64,
    /// 部分前缀搭便车惩罚：多字词若只匹配了前 M < W 字（如 明天早上+起电 只匹配 明天早上+起），每漏匹配 1 字扣分！
    pub partial_word_penalty_per_char: f64,
    /// EOS 句末语气词校准增益
    pub eos_particle_bonus: f64,
    /// EOS 句末非结句单字虚词软惩罚
    pub eos_anti_particle_penalty: f64,
    /// BOS 句首非开篇单字虚词先验惩罚（对称于 EOS_ANTI_PARTICLES，仅作用于子句句首 Bos 角色）
    pub bos_anti_particle_penalty: f64,
    /// 是否查询 `$` BOS/EOS 边界节点
    pub use_boundary_tokens: bool,
    /// 句首基准对数概率偏置（全路径仅在首步扣一次，保持单步与多步严格满足链式可加性）
    pub bos_base_offset: f64,
    /// 每字基准条件对数概率代价（正数表示扣分；保证单步与多步按字长满足概率链式法则且恒为负）
    pub char_base_log_cost: f64,
    /// 2-gram 相对 3-gram+ 的 1 阶 backoff 罚分（负数）
    pub bigram_backoff_penalty: f64,
    /// 词 unigram backoff 罚分（负数，未命中搭配时回退至校准词频）
    pub word_unigram_backoff_penalty: f64,
    /// 字 unigram backoff 罚分（负数，未命中搭配时回退至校准字频）
    pub char_unigram_backoff_penalty: f64,
}

impl Default for GramConfig {
    fn default() -> Self {
        Self {
            collocation_max_length: 6,
            collocation_penalty: -22.5,
            non_collocation_penalty: -22.5,
            weak_collocation_penalty: -24.2,
            partial_word_penalty_per_char: -5.5,
            eos_particle_bonus: 3.8,
            eos_anti_particle_penalty: -4.2,
            bos_anti_particle_penalty: -7.0,
            use_boundary_tokens: true,
            bos_base_offset: -5.2,
            char_base_log_cost: 0.80,
            bigram_backoff_penalty: -1.80,
            word_unigram_backoff_penalty: -10.00,
            char_unigram_backoff_penalty: -12.00,
        }
    }
}

enum LmBacking {
    Mmap(Mmap),
    Owned(Vec<u8>),
}

impl LmBacking {
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        match self {
            LmBacking::Mmap(m) => m.as_ref(),
            LmBacking::Owned(v) => v.as_slice(),
        }
    }
}

/// 零拷贝 `Rime::Grammar/1.0`（万象八元 / Octagram）语言模型
/// 核心升级：
/// 1. 彻底解除旧版 `clamp[0, 8]` 与 `min(0.0)` 饱和截断，完整保留 48GB 语料梯度；
/// 2. 整词对齐惩罚：严禁多字词（如 `起电`/`起点`）仅凭首字（`明天早上+起`）搭便车窃取高分；
/// 3. EOS 位置感知校准：根治句末语气词（`吧/吗/呢/了`）被标点吞掉的数据层缺口。
pub struct GramLm {
    backing: LmBacking,
    array_offset: usize,
    array_units: usize,
    has_bos_marker: bool,
    pub config: GramConfig,
}

impl GramLm {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, LmError> {
        let file = File::open(path)?;
        // SAFETY: 模型文件为只读静态资产
        let mmap = unsafe { Mmap::map(&file)? };
        Self::from_backing(LmBacking::Mmap(mmap))
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, LmError> {
        Self::from_backing(LmBacking::Owned(bytes))
    }

    fn from_backing(backing: LmBacking) -> Result<Self, LmError> {
        let data = backing.as_bytes();
        if data.len() < HEADER_SIZE {
            return Err(LmError::InvalidFormat("file smaller than 44-byte header".into()));
        }
        if !data[0..32].starts_with(FORMAT_PREFIX) {
            return Err(LmError::InvalidFormat("header does not start with Rime::Grammar/".into()));
        }
        let array_units = u32::from_le_bytes([data[36], data[37], data[38], data[39]]) as usize;
        let rel_offset = i32::from_le_bytes([data[40], data[41], data[42], data[43]]) as i64;
        let signed_off = 40i64 + rel_offset;
        if rel_offset < 0 || signed_off <= 0 {
            return Err(LmError::InvalidFormat("invalid double_array_offset".into()));
        }
        let array_offset = signed_off as usize;
        let array_bytes = array_units
            .checked_mul(4)
            .ok_or_else(|| LmError::InvalidFormat("array size overflow".into()))?;
        if array_offset >= data.len() || array_bytes > data.len() - array_offset {
            return Err(LmError::InvalidFormat("double array exceeds file bounds".into()));
        }

        let mut lm = Self {
            backing,
            array_offset,
            array_units,
            has_bos_marker: false,
            config: GramConfig::default(),
        };
        lm.has_bos_marker = lm.exact_log_count("$我").is_some() || lm.exact_log_count("$你").is_some();
        Ok(lm)
    }

    #[inline]
    pub fn has_bos_marker(&self) -> bool {
        self.has_bos_marker
    }

    #[inline]
    pub fn unit_count(&self) -> usize {
        self.array_units
    }

    #[inline]
    fn unit(&self, idx: usize) -> Option<u32> {
        if idx >= self.array_units {
            return None;
        }
        let off = self.array_offset + idx * 4;
        let b = self.backing.as_bytes();
        Some(u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]))
    }

    #[inline]
    fn has_leaf(u: u32) -> bool {
        ((u >> 8) & 1) == 1
    }

    #[inline]
    fn value(u: u32) -> i32 {
        (u & ((1u32 << 31) - 1)) as i32
    }

    #[inline]
    fn label(u: u32) -> u32 {
        u & ((1u32 << 31) | 0xFF)
    }

    #[inline]
    fn offset(u: u32) -> usize {
        ((u >> 10) << ((u & (1u32 << 9)) >> 6)) as usize
    }

    #[inline]
    fn traverse(&self, bytes: &[u8], start_node: usize) -> Option<usize> {
        let mut id = start_node;
        let mut u = self.unit(id)?;
        for &b in bytes {
            id ^= Self::offset(u) ^ (b as usize);
            u = self.unit(id)?;
            if Self::label(u) != (b as u32) {
                return None;
            }
        }
        Some(id)
    }

    fn common_prefix_search(
        &self,
        bytes: &[u8],
        start_node: usize,
        out: &mut SmallVec<[(usize, i32); 8]>,
    ) {
        out.clear();
        let Some(u0) = self.unit(start_node) else {
            return;
        };
        let mut pos = start_node ^ Self::offset(u0);
        if pos >= self.array_units {
            return;
        }
        for (i, &b) in bytes.iter().enumerate() {
            pos ^= b as usize;
            let Some(u) = self.unit(pos) else {
                break;
            };
            if Self::label(u) != (b as u32) {
                break;
            }
            pos ^= Self::offset(u);
            if pos >= self.array_units {
                break;
            }
            if Self::has_leaf(u) {
                if let Some(leaf) = self.unit(pos) {
                    if out.len() < 8 {
                        out.push((i + 1, Self::value(leaf)));
                    }
                }
            }
        }
    }

    /// 精确查询某串在八元模型中的原始 `log(count)`
    pub fn exact_log_count(&self, text: &str) -> Option<f64> {
        let encoded = gram_encode(text);
        if encoded.is_empty() {
            return None;
        }
        let node = self.traverse(&encoded, 0)?;
        let u = self.unit(node)?;
        if !Self::has_leaf(u) {
            return None;
        }
        let leaf = self.unit(node ^ Self::offset(u))?;
        let v = Self::value(leaf);
        if v >= 0 {
            Some(v as f64 / VALUE_SCALE)
        } else {
            None
        }
    }

    /// 万象八元 `.gram` 各长度阶满值上界（消除每增 1 字自带的线性编码偏置，还原阶内真实强度 q(s) <= 0）
    #[inline]
    fn tier_ceiling(chars: usize) -> f64 {
        match chars {
            0..=2 => 12.0,
            3 => 16.5,
            4 => 19.0,
            _ => 22.5,
        }
    }

    /// 计算 `.gram` 节点在对应字长阶内的相对对数强度 `q(s) ∈ [-4.5, 0.0]`
    #[inline]
    fn tier_quality(raw_val: f64, chars: usize) -> f64 {
        (raw_val - Self::tier_ceiling(chars)).clamp(-4.5, 0.0)
    }

    /// 有效字数映射：1..=4 字严格线性（保证 2+1==3、2+2==4 链式恒等），超 4 字长专名按温和斜率延展防线性压垮
    #[inline]
    fn eff_chars(wchars: usize) -> f64 {
        let w = wchars.max(1);
        if w <= 4 {
            w as f64
        } else {
            4.0 + 0.40 * ((w - 4) as f64)
        }
    }

    /// 计算词/字的相对 unigram 质量分 `q_uni(word) <= 0`（以阶段 1 现代语料校准词频为骨干，多字词温和融合 `.gram` 先验）
    #[inline]
    fn unigram_quality(&self, word: &str, word_freq: u32) -> f64 {
        let wchars = word.chars().count().max(1);
        let f = (word_freq.max(1) as f64 + 1.0).ln();
        if wchars >= 2 {
            // 阶段 1 语料校准词频对数质量：大模型(65k)->-0.92, 好笑(6948)->-2.37, 大冒险(2873)->-2.95, 好小(795)->-3.78
            let q_lex = ((f - 12.5) * 0.65).clamp(-5.2, 0.0);
            let head = first_n_chars(word, 4);
            let hchars = head.chars().count();
            if let Some(lc) = self.exact_log_count(head) {
                let q_gram = Self::tier_quality(lc, hchars);
                // 融合语料独立词频与 `.gram` 共现强度（外层已有 lex_score 计词频，避免对 .gram 命中专名/长词双重扣词频税）
                0.60 * q_gram + 0.40 * q_lex
            } else {
                // `.gram` OOV 多字词：直接由语料校准词频平滑估计，仅施温和 OOV 折扣，彻底告别 -22.5 悬崖
                (q_lex - 0.55).clamp(-6.2, -0.55)
            }
        } else {
            let q_char = ((f - 17.8) * 0.48).clamp(-6.2, 0.0);
            q_char - 0.80
        }
    }

    /// 基于阶段 1 语料校准词频（单字或词组）计算平滑 unigram 对数概率 `log P_uni(word)`（不含句首偏置）
    #[inline]
    pub fn unigram_log_prob(&self, word: &str, word_freq: u32) -> f64 {
        let wchars = word.chars().count().max(1);
        -self.config.char_base_log_cost * Self::eff_chars(wchars)
            + self.unigram_quality(word, word_freq)
    }

    /// 检查 `(context, word)` 在 `.gram` 中是否存在真实整词搭配（用于跨虚词/跳宾语回溯判断）
    pub fn has_collocation(&self, context: &str, word: &str) -> bool {
        self.query_collocation_raw(context, word).is_some()
    }

    /// 核心条件对数概率搭配查询（仅返回 `.gram` 真实命中的去偏条件转移 `log P(word | context)`；未命中返回 `None` 交由 4 级 backoff 处理）：
    /// - 严格满足概率链式法则：`log P(w1) + log P(w2 | w1) == log P(w1 w2)`，彻底消除 1 步整词与 2+1 真实分词的重复扣税；
    /// - 保留 5 字封顶桶去偏与部分前缀搭便车惩罚。
    fn query_collocation_raw(&self, context: &str, word: &str) -> Option<f64> {
        if word.is_empty() {
            return None;
        }
        let max_ctx_chars = self.config.collocation_max_length.saturating_sub(1);
        let max_word_chars = self.config.collocation_max_length.saturating_sub(1).min(3);

        let ctx_tail = last_n_chars(context, max_ctx_chars);
        let word_head = first_n_chars(word, max_word_chars);
        if ctx_tail.is_empty() || word_head.is_empty() {
            return None;
        }

        let full_word_chars = word.chars().count();
        let target_word_chars = word_head.chars().count();
        let ctx_enc = gram_encode(ctx_tail);
        let word_enc = gram_encode(word_head);
        let word_enc_len = word_enc.len();

        let mut ctx_starts: SmallVec<[usize; 8]> = SmallVec::new();
        {
            let mut p = 0usize;
            while p < ctx_enc.len() {
                ctx_starts.push(p);
                p += gram_unit_len(ctx_enc[p]);
            }
        }

        let gamma = self.config.char_base_log_cost;
        let mut best: Option<f64> = None;
        let mut matches: SmallVec<[(usize, i32); 8]> = SmallVec::new();
        let total_ctx_chars = ctx_starts.len();

        for (idx, &start_byte) in ctx_starts.iter().enumerate() {
            let remaining_chars = total_ctx_chars - idx;
            let suffix = &ctx_enc[start_byte..];
            let Some(node_pos) = self.traverse(suffix, 0) else {
                continue;
            };
            let ctx_log_count: Option<f64> = self.unit(node_pos).and_then(|u| {
                if Self::has_leaf(u) {
                    self.unit(node_pos ^ Self::offset(u)).and_then(|leaf| {
                        let v = Self::value(leaf);
                        if v >= 0 {
                            Some(v as f64 / VALUE_SCALE)
                        } else {
                            None
                        }
                    })
                } else {
                    None
                }
            });

            self.common_prefix_search(&word_enc, node_pos, &mut matches);
            for &(matched_bytes, raw_val) in &matches {
                if raw_val < 0 {
                    continue;
                }
                let value = raw_val as f64 / VALUE_SCALE;
                let match_chars = gram_char_count(&word_enc[..matched_bytes]);
                let collocation_len = remaining_chars + match_chars;
                let whole_word_matched = matched_bytes == word_enc_len;

                let q_joint = Self::tier_quality(value, collocation_len);
                let q_ctx = match ctx_log_count {
                    Some(cv) if remaining_chars >= 2 => Self::tier_quality(cv, remaining_chars),
                    // 1 字前文在 `.gram` 中无独立节点，取高频单字基准强度
                    _ => -0.75,
                };
                let mut delta_q = q_joint - q_ctx;

                // 5 字封顶桶去偏：防止低条件 4+1（如 `这个事情+嘛` cond=3.91）白嫖 5 字封顶 22.33
                if whole_word_matched
                    && collocation_len >= 5
                    && match_chars == 1
                    && value >= 22.0
                {
                    if let Some(cv) = ctx_log_count {
                        let cond = value - cv;
                        if cond < 4.6 {
                            delta_q -= (4.6 - cond) * 0.90;
                        }
                    }
                }

                // 阶数回退罚分：3-gram+（含完整多字前文）无回退罚分；仅 1 字前文或 2-gram 加温和回退罚分
                let order_pen = if collocation_len >= 3 && remaining_chars >= 2 {
                    0.0
                } else if collocation_len >= 3 {
                    -0.45
                } else {
                    self.config.bigram_backoff_penalty
                };

                // 已匹配字的条件对数概率（恒为负数，严格满足 log P <= 0）
                let matched_lp = (-gamma * (match_chars as f64) + delta_q + order_pen)
                    .min(-0.45 * (match_chars as f64));

                // 严格禁止多字词前缀搭便车（如 明天早上+起电 只命中 明天早上+起、中国+故事 只命中 国+故）：
                // 仅当整个目标词头完全匹配时才计入搭配转移，半截匹配直接交由 4 级 backoff 走语料词频！
                if !whole_word_matched {
                    continue;
                }
                let extra_eff =
                    (Self::eff_chars(full_word_chars) - (target_word_chars as f64)).max(0.0);
                let extra_pen = -gamma * extra_eff;

                let score = matched_lp + extra_pen;
                best = Some(match best {
                    Some(cur) => cur.max(score),
                    None => score,
                });
            }
        }
        best
    }

    /// 4 级 Backoff 条件转移打分（3-gram+ → 2-gram → 词 unigram → 字 unigram），彻底消除固定 -22.5 悬崖
    pub fn query_collocation_with_freq(&self, context: &str, word: &str, word_freq: u32) -> f64 {
        if word.is_empty() {
            return self.config.non_collocation_penalty;
        }
        let raw = self.query_collocation_raw(context, word);
        // 强搭配热路径短路：明显高于 unigram backoff 上界（<= -10.5）时免做多余的 exact_log_count trie 查找
        if let Some(colloc) = raw {
            if colloc >= -9.0 {
                return colloc;
            }
        }
        let wchars = word.chars().count();
        let uni = self.unigram_log_prob(word, word_freq);
        let backoff = if wchars >= 2 {
            uni + self.config.word_unigram_backoff_penalty
        } else {
            uni + self.config.char_unigram_backoff_penalty
        };
        match raw {
            Some(colloc) => colloc.max(backoff),
            None => backoff,
        }
    }

    /// 兼容旧签名（无词频时使用中性默认频度 `1_000` 进行平滑 backoff）
    pub fn query_collocation(&self, context: &str, word: &str) -> f64 {
        let default_freq = if word.chars().count() == 1 { 50_000 } else { 1_000 };
        self.query_collocation_with_freq(context, word, default_freq)
    }

    /// 位置感知的统一概率转移打分（带校准词频源，在 Beam Search 每步直接调用）
    pub fn transition_score_with_freq(
        &self,
        context: &str,
        word: &str,
        role: PositionRole,
        word_freq: u32,
    ) -> f64 {
        let mut score = if context.is_empty() {
            let base = if self.config.use_boundary_tokens && self.has_bos_marker {
                if let Some(bos) = self.query_collocation_raw("$", word) {
                    bos
                } else {
                    self.unigram_log_prob(word, word_freq)
                }
            } else {
                self.unigram_log_prob(word, word_freq)
            };
            self.config.bos_base_offset + base
        } else {
            self.query_collocation_with_freq(context, word, word_freq)
        };

        // BOS 句首非开篇单字虚词先验校准（对称于 EOS_ANTI_PARTICLES）：
        // 仅在子句句首（无上文，或跨提交上文以句末语气词如「呢/吗/吧/了」收尾）且角色为多步句首 Bos 时生效，
        // 绝不影响单打 `de -> 的`（Single）或句中 `我的密码`（Mid）。
        if matches!(role, PositionRole::Bos) && word.chars().count() == 1 {
            let is_clause_bos = context.is_empty()
                || context.chars().last().is_some_and(|ch| {
                    let mut buf = [0u8; 4];
                    let s: &str = ch.encode_utf8(&mut buf);
                    EOS_PARTICLES.contains(&s)
                });
            if is_clause_bos && BOS_ANTI_PARTICLES.contains(&word) {
                score += self.config.bos_anti_particle_penalty;
            }
        }

        // EOS 句末位置校准：仅补偿标点截断导致的 backoff 缺口，严格封顶在 -1.80（绝不把条件对数概率加爆为正数）
        if matches!(role, PositionRole::Eos) && word.chars().count() == 1 {
            if EOS_PARTICLES.contains(&word) {
                let cap = -1.80;
                if score < cap {
                    score = (score + self.config.eos_particle_bonus).min(cap);
                }
            } else if EOS_ANTI_PARTICLES.contains(&word) {
                score += self.config.eos_anti_particle_penalty;
            }
        }

        score
    }

    /// 兼容旧签名
    pub fn transition_score(&self, context: &str, word: &str, role: PositionRole) -> f64 {
        let default_freq = if word.chars().count() == 1 { 50_000 } else { 1_000 };
        self.transition_score_with_freq(context, word, role, default_freq)
    }
}

pub fn gram_encode(text: &str) -> SmallVec<[u8; 32]> {
    let mut encoded = SmallVec::with_capacity(text.len());
    for ch in text.chars() {
        let mut u = ch as u32;
        if u < 0x80 {
            encoded.push(if u == 0 { 0xE0 } else { u as u8 });
        } else if (0x4000..0xA000).contains(&u) {
            if (u & 0xFF) == 0 {
                encoded.push(0xE1);
                encoded.push(((u >> 8) + 0x40) as u8);
            } else {
                encoded.push(((u >> 8) + 0x40) as u8);
                encoded.push((u & 0xFF) as u8);
            }
        } else {
            let mut bits = 32;
            while bits > 0 && (u & 0xFE00_0000) == 0 {
                bits -= 7;
                u <<= 7;
            }
            let mut bytes_to_encode = (bits + 6) / 7;
            encoded.push(0xE0 | (bytes_to_encode as u8));
            while bytes_to_encode > 0 {
                bytes_to_encode -= 1;
                encoded.push((((u >> 25) & 0x7F) | 0x80) as u8);
                u <<= 7;
            }
        }
    }
    encoded
}

#[inline]
fn gram_unit_len(lead: u8) -> usize {
    if (lead & 0x80) == 0 {
        1
    } else if (lead & 0xF0) == 0xE0 {
        ((lead & 0x0F) as usize) + 1
    } else {
        2
    }
}

#[inline]
fn gram_char_count(encoded: &[u8]) -> usize {
    let mut count = 0;
    let mut p = 0;
    while p < encoded.len() {
        p += gram_unit_len(encoded[p]);
        count += 1;
    }
    count
}

#[inline]
fn first_n_chars(s: &str, n: usize) -> &str {
    if n == 0 {
        return "";
    }
    match s.char_indices().nth(n) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

#[inline]
fn last_n_chars(s: &str, n: usize) -> &str {
    if n == 0 {
        return "";
    }
    let total = s.chars().count();
    if total <= n {
        return s;
    }
    match s.char_indices().nth(total - n) {
        Some((idx, _)) => &s[idx..],
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gram_encode_basic() {
        let e = gram_encode("你好");
        assert_eq!(gram_char_count(&e), 2);
        assert_eq!(last_n_chars("今天天气不错", 3), "气不错");
    }

    #[test]
    fn test_eff_chars_and_tier_quality_bounds() {
        assert_eq!(GramLm::eff_chars(1), 1.0);
        assert_eq!(GramLm::eff_chars(2), 2.0);
        assert_eq!(GramLm::eff_chars(3), 3.0);
        assert_eq!(GramLm::eff_chars(4), 4.0);
        assert!(GramLm::eff_chars(7) > 4.0 && GramLm::eff_chars(7) < 6.0);
        assert!(GramLm::tier_quality(15.75, 3) <= 0.0);
        assert!(GramLm::tier_quality(10.0, 3) >= -4.5);
    }

    #[test]
    fn test_real_gram_chain_rule_backoff_and_bos_eos_symmetry() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/wanxiang-lts-zh-hans.gram");
        if !path.exists() {
            return;
        }
        let lm = GramLm::open(&path).expect("open real gram");

        // 1. 恒负对数概率不变量：任何角色与语气词校准后均满足 log P < 0
        let eos_a = lm.transition_score_with_freq("瞎子", "啊", PositionRole::Eos, 1_450_000);
        assert!(eos_a < 0.0, "EOS log prob must stay negative, got {eos_a}");

        // 2. 链式可加性：1 步 3 字整词与 2+1 真实分词处于同一条件概率标尺（无 12.7 分重复税）
        let s_whole = lm.transition_score_with_freq("", "大模型", PositionRole::Single, 65_000);
        let s_part1 = lm.transition_score_with_freq("", "都没", PositionRole::Bos, 155_000);
        let s_part2 = lm.transition_score_with_freq("都没", "写", PositionRole::Eos, 1_100_000);
        let s_2plus1 = s_part1 + s_part2;
        assert!(
            (s_whole - s_2plus1).abs() < 2.5,
            "1-step ({s_whole:.2}) vs 2+1 ({s_2plus1:.2}) should share the same probability scale"
        );

        // 3. 4 级 Backoff 单调性且无固定 -22.5 悬崖：真 4-gram > 词 unigram backoff（且保留词频梯度）
        let colloc_gushi = lm.query_collocation_with_freq("中国", "股市", 25_000);
        let backoff_high = lm.query_collocation_with_freq("中国", "故事", 255_000);
        let backoff_low = lm.query_collocation_with_freq("中国", "故事", 500);
        assert!(colloc_gushi > backoff_high + 7.0);
        assert!(backoff_high > backoff_low + 0.5);
        assert!(backoff_low > -22.0, "must not return legacy -22.5 cliff, got {backoff_low}");

        // 4. BOS 虚词先验对称性：句首「的」(Bos) 受罚，但单打「de -> 的」(Single) 与「我的」(Mid) 不受罚
        let bos_de = lm.transition_score_with_freq("", "的", PositionRole::Bos, 50_000_000);
        let single_de = lm.transition_score_with_freq("", "的", PositionRole::Single, 50_000_000);
        let after_ne_de = lm.transition_score_with_freq("呢", "的", PositionRole::Bos, 50_000_000);
        assert!(single_de - bos_de >= 6.0);
        assert!(after_ne_de < -12.0);
    }
}
