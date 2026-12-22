use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use tj_core::{
    has_salient_context_echo, Candidate, CandidateSource, EdgeKind, EditVector, EngineConfig,
    PathEvidence, PathStep, PositionRole, SyllableId, SyllableTable, WordFlags,
};
use tj_dict::TjDict;
use tj_lattice::{LatticeEdge, SpellingLattice};
use tj_lm::GramLm;
use tj_userdb::UserDb;

mod beam;
mod boundary;
mod correction;
pub use correction::{missing_key_word, single_edit_word};
mod omission;
mod terms;
mod scoring;
use beam::{prune_final_ids, BeamPruner};
use scoring::{BeamEvidence, EdgeScore};

/// 当精确音节没有可用的一级字时，允许该读音下最高频的二级常用字进入搜索。
/// 与整句单字共用 500 的词频下限，不放宽简拼、极低频字或扩展区字。
fn recover_common_reading(syllable: SyllableId, hits: &[tj_dict::CharHit<'_>]) -> bool {
    let Some(first) = hits.first() else {
        return false;
    };
    first.freq >= 500
        && first.word.chars().all(tj_core::is_common_han)
        && SyllableTable::global().is_normal_syllable(syllable.as_str())
        && !hits.iter().skip(1).any(|h| h.freq >= 50 && h.word.chars().all(tj_core::is_core_han))
}

/// WordGraph 中的一条词级边（覆盖输入串 [start, end)）
#[derive(Debug, Clone)]
struct WordEdge {
    start: u16,
    end: u16,
    word: String,
    pinyin: String,
    clean_pinyin: String,
    word_chars: u8,
    freq: u32,
    kind: EdgeKind,
    edits: EditVector,
    extra_penalty: f64,
    flags: WordFlags,
    cue: Option<terms::Cue>,
}

/// Arena 回溯节点：热循环扩展零 String / SmallVec 克隆，仅最终提取 Top-K 时回溯重建路径！
#[derive(Clone, Copy)]
struct ArenaNode {
    parent: u32,     // u32::MAX 表示起点
    pos_start: u16,  // 指向 graph[pos_start][edge_idx]
    edge_idx: u16,
    end_pos: u16,    // 该边落点（用于增量 Viterbi 快速重建前段 beams）
    score: f64,       // 只计算一次，剪枝比较时不重复加总
    text_hash: u64,
    evidence: BeamEvidence,
}

#[inline]
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// 上下文和指纹成对构造，同一父路径下所有转移共享指纹。
#[derive(Clone, Copy)]
struct LmContext<'a> {
    text: &'a str,
    hash: u64,
}

impl<'a> LmContext<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, hash: fnv1a64(text.as_bytes()) }
    }
}

#[inline]
fn hash_lm_key(mut h: u64, word: &str, role_id: u8) -> u64 {
    h ^= 0xFF;
    h = h.wrapping_mul(0x0100_0000_01b3);
    for &b in word.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h ^= role_id as u64;
    h.wrapping_mul(0x0100_0000_01b3)
}

#[derive(Debug, Clone)]
pub struct DecodeOutput {
    pub candidates: Vec<Candidate>,
    pub clean_input: String,
    pub has_exact_full_cover: bool,
}

#[derive(Default, Clone)]
struct ViterbiSnapshot {
    context: String,
    beam_width: usize,
    has_exact: bool,
    allow_en_boost: bool,
    user_sig: u64,
    n: usize,
    /// `edge_prefix_hashes[p]`：仅对 `end < n` 的前段稳定边计算哈希与最大落点
    edge_prefix_hashes: Vec<u64>,
    edge_prefix_max_end: Vec<usize>,
    /// `edge_has_tail[p]`：该位置是否存在 `end >= n` 的串尾边（存在则曾按 EOS 角色计算，不可复用于非尾帧）
    edge_has_tail: Vec<bool>,
    arena: Vec<ArenaNode>,
    arena_len_before: Vec<usize>,
}

/// 会话级增量解码缓存。只复用与本次输入及配置一致的前缀。
/// 1. 持久跨键 `lm_cache`（静态不可变 `GramLm` 查询结果 100% 安全复用）；
/// 2. 通道 A 精确词组与通道 B 精确单字按起始字节槽位复用；
/// 3. Viterbi 双槽（`exact=true` / `exact=false`）前向增量快照复用：
///    每次从发生变化或曾触及串尾的第一个位置开始续算。
#[derive(Default)]
pub struct DecodeCache {
    lm_cache: FxHashMap<u64, f64>,
    /// 双代 LM 缓存前一代：主表满 16384 时轮转，消除单次暴力全清导致的延迟尖峰
    lm_cache_prev: FxHashMap<u64, f64>,
    last_raw: String,
    last_clean: String,
    last_soft_boundaries: Vec<bool>,
    last_char_cap: usize,
    last_user_sig: u64,
    last_config: Option<EngineConfig>,
    exact_by_start: Vec<Vec<WordEdge>>,
    char_by_start: Vec<Vec<WordEdge>>,
    // 双槽 Viterbi 快照：[0] 为 exact=false 态，[1] 为 exact=true 态，避免敲声母翻转时互相冲毁！
    vit_slots: [ViterbiSnapshot; 2],
}

impl DecodeCache {
    pub fn new() -> Self {
        Self {
            lm_cache: FxHashMap::with_capacity_and_hasher(1024, Default::default()),
            ..Self::default()
        }
    }

    // 边和搜索分数必须同时失效。按值比较自动覆盖后续新增配置，
    // 切回旧设置时也不能复用另一个 exact 槽里的历史结果。
    fn prepare(&mut self, cfg: &EngineConfig) {
        if self.last_config.as_ref() != Some(cfg) {
            self.clear_prefix();
            self.last_config = Some(cfg.clone());
        }
    }

    pub fn clear_prefix(&mut self) {
        self.last_raw.clear();
        self.last_clean.clear();
        self.last_soft_boundaries.clear();
        self.exact_by_start.clear();
        self.char_by_start.clear();
        self.vit_slots = [ViterbiSnapshot::default(), ViterbiSnapshot::default()];
    }
}

/// 前缀复用必须保留词边的次序、读音、纠错来源以及跨词切分信息。
/// 触及串尾的边使用不同的位置先验，不能复用到下一帧中间位置。
fn hash_word_edge_bucket_prefix(
    edges: &[WordEdge],
    pos: usize,
    lattice: &SpellingLattice,
) -> (u64, usize, bool) {
    use std::hash::{Hash, Hasher};
    let mut hash = rustc_hash::FxHasher::default();
    let mut max_end = 0usize;
    let mut has_tail = false;
    let n = lattice.len();
    for (idx, e) in edges.iter().enumerate() {
        if e.end as usize >= n {
            has_tail = true;
            continue;
        }
        max_end = max_end.max(e.end as usize);
        (idx, e.start, e.end, e.freq, e.kind, e.flags, e.edits).hash(&mut hash);
        e.word.hash(&mut hash);
        e.pinyin.hash(&mut hash);
        e.extra_penalty.to_bits().hash(&mut hash);
        e.cue.hash(&mut hash);
    }
    if max_end > pos {
        lattice.input.soft_boundaries[pos].hash(&mut hash);
        // 跨词的 zh/ch/sh 保护还会查看当前位置的下一个字母。
        let stop = max_end.max(pos + 2).min(n);
        lattice.input.clean.as_bytes()[pos..stop].hash(&mut hash);
    }
    (hash.finish(), max_end, has_tail)
}

#[inline]
fn userdb_cache_signature(userdb: &UserDb) -> u64 {
    let rev = userdb.revision();
    let dom = userdb.active_domain() as u64;
    // 修订号覆盖同一编码下的词条更新。按键时不能扫描所有编码的同音词。
    let w = userdb.pinyin_key_count() as u64;
    let c = userdb.enabled_cell_dicts().len() as u64;
    rev.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (dom << 40) ^ (w << 16) ^ c
}

#[inline]
fn common_prefix_bytes(a: &str, b: &str) -> usize {
    a.bytes()
        .zip(b.bytes())
        .take_while(|(x, y)| x == y)
        .count()
}

pub struct SentenceDecoder;

impl SentenceDecoder {
    pub fn decode(
        raw_input: &str,
        context_before: &str,
        dict: &TjDict,
        lm: &GramLm,
        userdb: &UserDb,
        cfg: &EngineConfig,
    ) -> DecodeOutput {
        Self::decode_internal(raw_input, context_before, dict, lm, userdb, cfg, None)
    }

    /// 带会话级前缀增量缓存的解码入口（逐键连续输入时复用前序词边与 LM 查表，结果与冷解码 100% 一致）
    pub fn decode_with_cache(
        raw_input: &str,
        context_before: &str,
        dict: &TjDict,
        lm: &GramLm,
        userdb: &UserDb,
        cfg: &EngineConfig,
        cache: &mut DecodeCache,
    ) -> DecodeOutput {
        Self::decode_internal(raw_input, context_before, dict, lm, userdb, cfg, Some(cache))
    }

    fn decode_internal(
        raw_input: &str,
        context_before: &str,
        dict: &TjDict,
        lm: &GramLm,
        userdb: &UserDb,
        cfg: &EngineConfig,
        mut cache: Option<&mut DecodeCache>,
    ) -> DecodeOutput {
        static PROF_ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let prof = *PROF_ENABLED.get_or_init(|| std::env::var_os("TJ_PROFILE").is_some());
        let tp0 = prof.then(std::time::Instant::now);
        let lattice = SpellingLattice::build(raw_input, dict, cfg);
        let t_lat = tp0.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
        let n = lattice.len();
        if n == 0 {
            if let Some(c) = cache.as_deref_mut() {
                c.clear_prefix();
            }
            return DecodeOutput {
                candidates: Vec::new(),
                clean_input: String::new(),
                has_exact_full_cover: true,
            };
        }

        if lattice.input.has_non_alpha {
            // 仅当包含邮箱/URL/路径符号或纯数字时直接字面短路；
            // 若为纯英数混合串（如 gpt4zenmeyong / iphone16jiage / vue3kaifa），放行进入图解码！
            let raw_na = &lattice.input.raw_no_apos;
            let is_alnum_mixed = raw_na.bytes().all(|b| b.is_ascii_alphanumeric())
                && raw_na.bytes().any(|b| b.is_ascii_alphabetic())
                && raw_na.bytes().any(|b| b.is_ascii_digit());
            if !is_alnum_mixed {
                return DecodeOutput {
                    candidates: vec![make_literal_candidate(raw_na, n)],
                    clean_input: lattice.input.clean,
                    has_exact_full_cover: false,
                };
            }
        }

        // 中文模式下按 Shift+单大写字母（如 A / B / C）：直接返回该大写字母作为首选英文候选，
        // 支持单字母空格直出或继续拼写 AI / OpenAI / B站！
        if n == 1
            && lattice
                .input
                .raw_no_apos
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_uppercase())
        {
            return DecodeOutput {
                candidates: vec![make_literal_candidate(&lattice.input.raw_no_apos, 1)],
                clean_input: lattice.input.clean,
                has_exact_full_cover: false,
            };
        }

        if let Some(c) = cache.as_deref_mut() {
            c.prepare(cfg);
        }
        // 1. 分层分桶构建 WordGraph（支持前缀稳定区增量复用）
        let tp1 = prof.then(std::time::Instant::now);
        let user_sig = userdb_cache_signature(userdb);
        let cjk_ctx = trailing_cjk_clause(context_before);
        let word_edges = build_word_graph(
            &lattice,
            raw_input,
            cjk_ctx,
            dict,
            lm,
            userdb,
            cfg,
            cache.as_deref_mut(),
            user_sig,
        );
        let t_wg = tp1.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
        let tp2 = prof.then(std::time::Instant::now);

        // 2. Beam Viterbi 搜索，按需构建上下文并缓存语言模型转移分。
        let beam_width = if n >= 16 {
            cfg.long_input_beam_width
        } else {
            cfg.beam_width
        };

        let ctx_tail = last_n_chars(cjk_ctx, 4);
        let continuations = single_char_continuations(dict, cjk_ctx, &lattice);
        let prev_ctx_word = last_n_chars(cjk_ctx, 2);
        // 单字只看紧邻的双字词组。先检查位置和拼法，命中时才查两次语料。
        let mut supported_echo = None;
        let ctx_window_8 = last_n_chars(cjk_ctx, 8);
        // 跨虚词剥离前文（如「山盟海誓的」->「山盟海誓」），解决助词阻断 N-gram 搭配的问题
        let ctx_stripped_func = ctx_window_8.trim_end_matches(|c| {
            matches!(
                c,
                '的' | '地' | '得' | '之' | '了' | '着' | '过' | '很' | '太' | '真' | '也' | '都'
            )
        });
        // 短主语的完整搭配可能缺失，借「这个/那个」给谓语提供弱后备。
        let subject_head = demonstrative_subject(cjk_ctx).map(LmContext::new);
        // 短距跳过末尾 2 字宾语的前导实词段（如「距离超市」->「距离」），捕获动宾跨词约束
        let ctx_skip2: &str = {
            if ctx_window_8.chars().count() >= 4 {
                let cut = ctx_window_8.len() - last_n_chars(ctx_window_8, 2).len();
                &ctx_window_8[..cut]
            } else {
                ""
            }
        };

        let allow_en_boost = !lattice.has_exact_full_cover
            || lattice.input.raw_no_apos.bytes().any(|b| b.is_ascii_uppercase());
        let has_cache = cache.is_some();
        let slot_idx = usize::from(lattice.has_exact_full_cover);

        // 计算每位置前段边（end < n）指纹（供双槽 Viterbi 前缀安全复用）
        let mut cur_edge_hashes: Vec<u64> = Vec::new();
        let mut cur_edge_max_end: Vec<usize> = Vec::new();
        let mut cur_edge_has_tail: Vec<bool> = Vec::new();
        let mut resume_pos = 0usize;
        if let Some(ref c) = cache {
            cur_edge_hashes.reserve(n);
            cur_edge_max_end.reserve(n);
            cur_edge_has_tail.reserve(n);
            for (pos, edges) in word_edges.iter().enumerate() {
                let (h, me, ht) = hash_word_edge_bucket_prefix(edges, pos, &lattice);
                cur_edge_hashes.push(h);
                cur_edge_max_end.push(me);
                cur_edge_has_tail.push(ht);
            }
            let snap = &c.vit_slots[slot_idx];
            let prev_long_exact_rule = snap.has_exact && snap.n >= 10;
            let cur_long_exact_rule = lattice.has_exact_full_cover && n >= 10;
            if snap.n > 0
                && snap.context == context_before
                && snap.beam_width == beam_width
                && snap.allow_en_boost == allow_en_boost
                && snap.user_sig == user_sig
                && prev_long_exact_rule == cur_long_exact_rule
                && snap.arena_len_before.len() == snap.n + 1
                && snap.edge_has_tail.len() == snap.n
            {
                let max_check = n.min(snap.n);
                let mut p = 0usize;
                while p < max_check {
                    if cur_edge_hashes[p] == snap.edge_prefix_hashes[p]
                        && !snap.edge_has_tail[p]
                        && !cur_edge_has_tail[p]
                        && snap.edge_prefix_max_end[p] < snap.n
                        && cur_edge_max_end[p] < n
                    {
                        p += 1;
                    } else {
                        break;
                    }
                }
                resume_pos = p;
            }
        }

        let mut arena: Vec<ArenaNode>;
        let mut beams: Vec<Vec<u32>> = vec![Vec::new(); n + 1];
        let mut arena_len_before: Vec<usize> = if has_cache {
            vec![0; n + 1]
        } else {
            Vec::new()
        };

        if resume_pos > 0 {
            let snap = &mut cache.as_deref_mut().unwrap().vit_slots[slot_idx];
            let keep_len = snap.arena_len_before[resume_pos];
            arena = std::mem::take(&mut snap.arena);
            arena.truncate(keep_len);
            if !arena_len_before.is_empty() {
                arena_len_before[..=resume_pos]
                    .copy_from_slice(&snap.arena_len_before[..=resume_pos]);
            }
            // 将前段 arena[1..keep_len] 中落点 >= resume_pos 且未触及旧串尾的活跃节点填回 beams[end]
            for (nid, node) in arena.iter().enumerate().skip(1) {
                let ep = node.end_pos as usize;
                if ep >= resume_pos && ep < snap.n && ep <= n {
                    beams[ep].push(nid as u32);
                }
            }
        } else {
            arena = Vec::with_capacity(n * beam_width * 4);
            arena.push(ArenaNode {
                parent: u32::MAX,
                pos_start: 0,
                edge_idx: 0,
                end_pos: 0,
                score: 0.0,
                text_hash: 0xcbf2_9ce4_8422_2325,
                evidence: BeamEvidence::default(),
            });
            beams[0].push(0);
        }

        let mut local_lm_cache: FxHashMap<u64, f64> = if has_cache {
            FxHashMap::default()
        } else {
            FxHashMap::with_capacity_and_hasher(512, Default::default())
        };
        let mut local_lm_prev: FxHashMap<u64, f64> = FxHashMap::default();
        let (lm_cache_ref, lm_prev_ref): (&mut FxHashMap<u64, f64>, &mut FxHashMap<u64, f64>) =
            match cache.as_deref_mut() {
                Some(c) => {
                    if c.lm_cache.len() > 16_384 {
                        c.lm_cache_prev.clear();
                        std::mem::swap(&mut c.lm_cache, &mut c.lm_cache_prev);
                    }
                    (&mut c.lm_cache, &mut c.lm_cache_prev)
                }
                None => (&mut local_lm_cache, &mut local_lm_prev),
            };
        let mut query_lm = |ctx: LmContext<'_>, word: &str, role: PositionRole, freq: u32| -> f64 {
            let role_id: u8 = match role {
                PositionRole::Bos => 0,
                PositionRole::Mid => 1,
                PositionRole::Eos => 2,
                PositionRole::Single => 3,
            };
            let freq_bucket = ((freq.saturating_add(1)).ilog2() as u8).min(31);
            let key = hash_lm_key(ctx.hash, word, role_id | (freq_bucket << 2));
            if let Some(&v) = lm_cache_ref.get(&key) {
                return v;
            }
            if let Some(&v) = lm_prev_ref.get(&key) {
                lm_cache_ref.insert(key, v);
                return v;
            }
            let v = lm.transition_score_with_freq(ctx.text, word, role, freq);
            lm_cache_ref.insert(key, v);
            v
        };

        let empty_ctx = LmContext::new("");
        let initial_ctx = LmContext::new(ctx_tail);
        let stripped_ctx = LmContext::new(last_n_chars(ctx_stripped_func, 4));
        let skip_ctx = LmContext::new(last_n_chars(ctx_skip2, 4));
        let has_user_words = userdb.pinyin_key_count() > 0;
        let mut learning = userdb.has_any_learning_signals().then(|| userdb.scoring());
        let mut edge_scores = Vec::new();
        let mut pruner = BeamPruner::new(beam_width);
        let max_typos = if lattice.has_exact_full_cover && n >= 10 { 1 } else { 2 };

        for pos in resume_pos..n {
            if !arena_len_before.is_empty() {
                arena_len_before[pos] = arena.len();
            }
            if beams[pos].is_empty() || word_edges[pos].is_empty() {
                continue;
            }
            let raw_ids = std::mem::take(&mut beams[pos]);
            let pruned = pruner.select(&arena, &word_edges, raw_ids, ctx_tail);

            // 同一个位置可能有几十条前文路径，共享不依赖前文的局部打分。
            edge_scores.clear();
            edge_scores.extend(word_edges[pos].iter().map(|edge| {
                EdgeScore::prepare(edge, &lattice, cfg, learning.as_mut())
            }));

            let best_pos_score = pruned
                .first()
                .map(|&(nid, _)| arena[nid as usize].score)
                .unwrap_or(0.0);
            let long_exact_prune = lattice.has_exact_full_cover && n >= 16;

            for &(node_id, ref tail) in pruned {
                let parent_ev = arena[node_id as usize].evidence;
                let parent_ctx = LmContext::new(tail.as_str());
                let parent_text_hash = arena[node_id as usize].text_hash;
                let parent = &arena[node_id as usize];
                let parent_far_behind = long_exact_prune && parent.score < best_pos_score - 12.0;
                let prev = (parent.parent != u32::MAX).then(|| {
                    &word_edges[parent.pos_start as usize][parent.edge_idx as usize]
                });
                let parent_edge_word = prev.map_or(prev_ctx_word, |e| e.word.as_str());
                let boundary = boundary::Previous::from_edge(prev);
                let cur_typos = parent_ev.edits.total_typos();
                let cur_abbrevs = parent_ev
                    .edits
                    .abbrev
                    .saturating_add(parent_ev.edits.zh_ch_sh_abbrev);
                let prev_is_low_freq_abbrev = prev.is_some_and(|pe| {
                    pe.edits.abbrev.saturating_add(pe.edits.zh_ch_sh_abbrev) > 0
                        && pe.freq < 5_000
                        && !pe.flags.contains(WordFlags::USER)
                });

                for (eidx, edge) in word_edges[pos].iter().enumerate() {
                    let edge_typos = edge.edits.total_typos();
                    let new_typos = cur_typos.saturating_add(edge_typos);
                    if new_typos > max_typos {
                        continue;
                    }
                    let edge_abbrevs = edge
                        .edits
                        .abbrev
                        .saturating_add(edge.edits.zh_ch_sh_abbrev);
                    // 精确长句剪枝：已大幅落后同位置主峰（>12 分）的路径不再扩展非用户错拼/简拼边，
                    // 节省无效 .gram Trie 随机访存（与 beam_width >= 16 槽位及 has_exact 槽位严格对齐，增量 0 差异）
                    if pos > 0
                        && parent_far_behind
                        && (edge_typos > 0 || edge_abbrevs > 0)
                        && !edge.flags.contains(WordFlags::USER)
                    {
                        continue;
                    }
                    let new_abbrevs = cur_abbrevs.saturating_add(edge_abbrevs);
                    // 源头剪枝 A：多步散装简拼预算（不拦截 pos==0 的单步 2~12 字词典简拼整词）。
                    // 多步拼接累积 >=4 个单字母简拼时，禁止纳入低频冷门词块（如 阿萨德f=530 / 茅台镇f=877 / 水溶肥f=260 / 啊不f=1144），
                    // 保留高频自然搭配（如 我们+去吃饭、中国+输入法）。
                    if pos > 0
                        && new_abbrevs >= 4
                        && !edge.flags.contains(WordFlags::USER)
                        && (prev_is_low_freq_abbrev || (edge_abbrevs > 0 && edge.freq < 5_000))
                    {
                        continue;
                    }
                    let end = edge.end as usize;
                    let prior = &edge_scores[eidx];
                    let Some(cross_split_pen) = prior.boundary.penalty(&boundary) else {
                        continue;
                    };
                    let role = prior.role;
                    let personal_phrase = prior.personal_phrase;
                    let backoff_weight = prior.backoff_weight;
                    let mut term_bonus = 0.0;
                    let (lm_delta, ctx_delta) = if edge.kind == EdgeKind::English || edge.kind == EdgeKind::Literal {
                        // 仅在非纯合法拼音全覆盖（如 这个bug怎么修 / 打开pdf文件）或用户显式输入大写字母时，
                        // 对高频英文词（freq >= 15_000）给予温和句中转移代价 -4.2；纯小写合法全拼（如 hunyuandamoxing->混元大模型）绝不误抬英文！
                        if let Some(cue) = edge.cue {
                            // 左侧搭配明确时补偿跨语言转移。句中还须有独立的完整拼音后缀。
                            if matches!(cue, terms::Cue::DevPrefix)
                                && parent_ev.edits.english_segments == 0
                            {
                                continue;
                            }
                            let Some(bonus) = cue.bonus(tail.as_str(), cur_typos, cur_abbrevs, n - end) else {
                                continue;
                            };
                            term_bonus = bonus;
                        }
                        let en_lm = if term_bonus > 0.0 || (edge.kind == EdgeKind::English
                            && allow_en_boost
                            && (pos > 0 || end < n)
                            && edge.freq >= 15_000)
                        {
                            -4.2
                        } else {
                            -10.5
                        };
                        (cfg.lm_weight * en_lm, 0.0)
                    } else if pos == 0 {
                        // 纯内禀首步 LM（永远按空上文计算，保证有无前文时 lm_score 100% 严格等价）
                        let mut no_ctx = query_lm(empty_ctx, &edge.word, role, edge.freq);
                        if personal_phrase {
                            let p_floor = -3.4 - 1.8 * (edge.word_chars.max(1).min(4) as f64);
                            no_ctx = no_ctx.max(p_floor);
                        } else if role == PositionRole::Single && backoff_weight > 0.0 {
                            let target = -4.5 - 2.0 * (edge.word_chars.max(1).min(4) as f64);
                            if no_ctx < target {
                                no_ctx += backoff_weight * (target - no_ctx);
                            }
                        }
                        let intrinsic_lm = cfg.lm_weight * no_ctx;
                        if !ctx_tail.is_empty() {
                            let mut with_ctx = query_lm(initial_ctx, &edge.word, role, edge.freq);
                            // 只有完整的精确单字可借用二字词频。强语料搭配仍用原分。
                            if !continuations.is_empty() && end == n && edge.word_chars == 1
                                && edge.kind == EdgeKind::Exact && edge.edits.is_clean()
                            {
                                for &(word, freq) in &continuations {
                                    if word == edge.word.as_str() {
                                        let floor = -7.0 + (freq as f64 / 5_000.0).ln().min(1.5);
                                        with_ctx = with_ctx.max(floor);
                                    }
                                }
                            }
                            // 跨虚词前文回溯（如「山盟海誓的」剥离「的」再查「山盟海誓 + 誓言」）
                            if !ctx_stripped_func.is_empty()
                                && ctx_stripped_func != ctx_tail
                                && lm.has_collocation(stripped_ctx.text, &edge.word)
                            {
                                let sc = query_lm(stripped_ctx, &edge.word, role, edge.freq);
                                with_ctx = with_ctx.max(sc - 1.2);
                            }
                            // 跳过末尾 2 字宾语的跨词搭配回溯（如「距离超市」->「距离 + 离」）
                            if !ctx_skip2.is_empty()
                                && lm.has_collocation(skip_ctx.text, &edge.word)
                            {
                                let sc = query_lm(skip_ctx, &edge.word, role, edge.freq);
                                with_ctx = with_ctx.max(sc - 1.8);
                            }
                            if let Some(head) = subject_head {
                                if role == PositionRole::Single
                                    && edge.kind == EdgeKind::Exact
                                    && matches!(edge.word.as_str(), "是" | "在" | "有" | "很")
                                {
                                    let sc = query_lm(head, &edge.word, role, edge.freq);
                                    with_ctx = with_ctx.max(sc - 1.2);
                                }
                            }
                            // 多字词可借前文消歧。单字不能因为前文出现过就覆盖实际搭配。
                            let echo_single = edge.word_chars == 1
                                && end == n
                                && edge.kind == EdgeKind::Exact
                                && edge.edits.is_clean()
                                && supports_single_echo(lm, ctx_tail, &edge.word);
                            if echo_single {
                                supported_echo = Some(edge.word.as_str());
                            } else if edge.word_chars > 1
                                && has_salient_context_echo(ctx_window_8, &edge.word)
                            {
                                let cap = -1.8 * edge.word_chars as f64;
                                with_ctx = (with_ctx + 5.5).min(cap);
                            }
                            // 跨虚词长词保护：前文以万能助词（的/地/得/了）结尾时，3+ 字单步词（如「也删了」）在 .gram 中
                            // 难以命中 4 字整串（如「的也删了」），避免其被 -10.0 阶梯回退压死在 2 字「的+冷门词」之下。
                            if role == PositionRole::Single
                                && edge.word_chars >= 3
                                && !ctx_stripped_func.is_empty()
                                && ctx_stripped_func != ctx_tail
                                && with_ctx < no_ctx
                            {
                                with_ctx = no_ctx;
                            }
                            if personal_phrase {
                                let p_floor = -3.4 - 1.8 * (edge.word_chars.max(1).min(4) as f64);
                                with_ctx = with_ctx.max(p_floor);
                            } else if role == PositionRole::Single && backoff_weight > 0.0 {
                                // 跨提交上文场景：仅兜底极低 OOV，绝不抹平无搭配 backoff（如 中国+故事 vs 中国+股市）
                                let ctx_floor = -13.5;
                                if with_ctx < ctx_floor {
                                    with_ctx += backoff_weight * (ctx_floor - with_ctx);
                                }
                            }
                            let blended = no_ctx * (1.0 - cfg.cross_commit_context_weight)
                                + with_ctx * cfg.cross_commit_context_weight;
                            let effective = if echo_single { blended.max(-1.8) } else { blended };
                            (intrinsic_lm, cfg.lm_weight * (effective - no_ctx))
                        } else {
                            (intrinsic_lm, 0.0)
                        }
                    } else {
                        // 若前一步是纯 ASCII 英文词（如 AI / OpenAI / Rust / bug / pdf），中文静态 N-gram 无英中转移记录，
                        // 仅当该英文词为高频混输词时抵消重复句首惩罚，普通低频词退避到标准句首基准！
                        let parent_en_high_freq = allow_en_boost
                            && arena[node_id as usize].parent != u32::MAX
                            && word_edges
                                .get(arena[node_id as usize].pos_start as usize)
                                .and_then(|v| v.get(arena[node_id as usize].edge_idx as usize))
                                .is_some_and(|pe| pe.kind == EdgeKind::English && pe.freq >= 15_000);
                        let mut raw = if !parent_edge_word.is_empty() && parent_edge_word.is_ascii() {
                            // 仅对允许混输的高频英文词（如 GitHub了/PR吗）保留句中/句末角色，避免误吃 bos_anti_particle_penalty(-7.0)；
                            // 纯小写全拼中偶然撞车的伪英文（如 taoguile -> 套GUI了）保持 Bos 基准不误抬。
                            if parent_en_high_freq {
                                if edge.kind == EdgeKind::Exact
                                    && cur_typos == 0
                                    && terms::follows_term(parent_edge_word, &edge.word)
                                {
                                    term_bonus = 5.2;
                                }
                                let post_en_role = match role {
                                    PositionRole::Eos => PositionRole::Eos,
                                    _ => PositionRole::Mid,
                                };
                                let base = query_lm(empty_ctx, &edge.word, post_en_role, edge.freq);
                                // 对齐新 gram.rs 的 bos_base_offset(-5.2)，抵消高频英文词后接中文时的重复句首扣税
                                (base + 4.8).min(-1.2 * (edge.word_chars.max(1) as f64))
                            } else {
                                query_lm(empty_ctx, &edge.word, PositionRole::Bos, edge.freq)
                            }
                        } else {
                            query_lm(parent_ctx, &edge.word, role, edge.freq)
                        };
                        if personal_phrase {
                            raw = raw.max(-2.2 * (edge.word_chars.max(1).min(4) as f64));
                        } else if edge.word_chars >= 7 {
                            // 7+ 字完整词典长专名/译名（如 克瓦拉茨赫利亚、哪吒之魔童闹海）保持温和专名转移基准
                            raw = raw.max(-10.5);
                        }
                        (cfg.lm_weight * raw, 0.0)
                    };

                    // 源头剪枝 B：多步路径同时混用“错拼 + 简拼”且已陷入严重零共现时（如 foobarbaz 下的 佛+哦+爸爸(TypoIns)+在(Abbrev)），
                    // 在 Beam 扩展阶段直接剪断，避免零共现混合编辑垃圾一路繁衍至终点。
                    if pos > 0
                        && new_typos >= 1
                        && new_abbrevs >= 1
                        && !edge.flags.contains(WordFlags::USER)
                        && (lm_delta <= -15.0 * cfg.lm_weight
                            || parent_ev.lm_score + lm_delta <= -38.0 * cfg.lm_weight)
                    {
                        continue;
                    }

                    let user_delta = prior.personal_delta(
                        learning.as_mut(),
                        cfg,
                        parent_edge_word,
                        &edge.word,
                        cur_typos > 0,
                        lm_delta,
                    );
                    let mut new_ev = parent_ev;
                    new_ev.lm_score += lm_delta;
                    new_ev.context_delta += ctx_delta;
                    new_ev.lex_score += prior.lex;
                    new_ev.structure_score += prior.structure + term_bonus;
                    // 固定四字词已通过语料和邻键双重验证。接虚词时保留这个词的路径，
                    // 防止后两音节另组高频词，让词干消失。
                    if pos == 0 && edge.kind == EdgeKind::TypoSub && edge.word_chars == 4
                        && edge.freq >= 1_000 && end < n && lattice.has_exact_full_cover
                        && matches!(&lattice.input.clean[end..], "de" | "le" | "shi" | "ma" | "ba" | "ne")
                    {
                        new_ev.structure_score += cfg.typo_sub_penalty;
                    }
                    new_ev.edit_penalty += prior.edit + cross_split_pen;
                    new_ev.personal_delta += user_delta;
                    new_ev.edits.merge(&edge.edits);

                    let mut new_text_hash = parent_text_hash;
                    for &b in edge.word.as_bytes() {
                        new_text_hash ^= b as u64;
                        new_text_hash = new_text_hash.wrapping_mul(0x0100_0000_01b3);
                    }

                    let new_id = arena.len() as u32;
                    arena.push(ArenaNode {
                        parent: node_id,
                        pos_start: pos as u16,
                        edge_idx: eidx as u16,
                        end_pos: end as u16,
                        score: new_ev.intrinsic_score(),
                        text_hash: new_text_hash,
                        evidence: new_ev,
                    });
                    beams[end].push(new_id);
                }
            }
        }
        if !arena_len_before.is_empty() {
            arena_len_before[n] = arena.len();
        }
        // 3. 回溯提取终态 Top-K 整句候选（按输入长度自适应收敛 + 相对分数差剪枝，越打长句越精准清爽）
        let t_vit = tp2.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
        let tp3 = prof.then(std::time::Instant::now);
        let (sentence_limit, score_margin) = if n >= 16 && lattice.has_exact_full_cover {
            // 全拼句的局部词频分可能偏低，保留若干不同路径供上下文模型复核。
            (cfg.max_candidates.min(10), Some((6usize, 17.0f64)))
        } else if n >= 16 {
            (cfg.max_candidates.min(8), Some((3usize, 10.5f64)))
        } else if n >= 10 {
            (cfg.max_candidates.min(12), Some((4usize, 14.0f64)))
        } else {
            (cfg.max_candidates, None)
        };
        let final_ids = prune_final_ids(
            &arena,
            std::mem::take(&mut beams[n]),
            sentence_limit,
            score_margin,
            !cjk_ctx.is_empty(),
        );
        let mut candidates: Vec<Candidate> = Vec::with_capacity(sentence_limit + 48);

        for id in final_ids {
            let (text, steps, mut evidence) = reconstruct_path(&arena, &word_edges, id);
            evidence.supported_single_echo = supported_echo == Some(text.as_str())
                && steps.len() == 1
                && steps[0].kind == EdgeKind::Exact
                && evidence.edits.is_clean();
            let source = if steps.len() == 1 {
                let k = steps[0].kind;
                if k == EdgeKind::English {
                    CandidateSource::English
                } else if k.is_abbrev() {
                    CandidateSource::JianpinDict
                } else if text.chars().count() == 1 {
                    CandidateSource::SingleChar
                } else {
                    CandidateSource::Sentence
                }
            } else {
                CandidateSource::Sentence
            };
            candidates.push(Candidate {
                text,
                start: 0,
                end: n as u16,
                steps,
                source,
                flags: WordFlags::COMMON,
                evidence,
                comment: None,
            });
        }

        if let Some(c) = cache.as_deref_mut() {
            let snap = &mut c.vit_slots[slot_idx];
            snap.context.clear();
            snap.context.push_str(context_before);
            snap.beam_width = beam_width;
            snap.has_exact = lattice.has_exact_full_cover;
            snap.user_sig = user_sig;
            snap.n = n;
            snap.edge_prefix_hashes = cur_edge_hashes;
            snap.edge_prefix_max_end = cur_edge_max_end;
            snap.edge_has_tail = cur_edge_has_tail;
            // 续算总会在第一条触及串尾的边前停止。回溯完成后仅保留
            // 可复用前缀，转移缓冲区所有权，避免每键复制整棵搜索树。
            let reusable = snap.edge_has_tail.iter().position(|&tail| tail).unwrap_or(n);
            arena.truncate(if reusable == 0 { 0 } else { arena_len_before[reusable] });
            if arena.capacity() > arena.len().saturating_mul(2).max(1024) {
                arena.shrink_to(arena.len() + beam_width * 4);
            }
            snap.allow_en_boost = allow_en_boost;
            snap.arena = arena;
            snap.arena_len_before = arena_len_before;
        }

        // 有完整的“声母 + 音节”两字路径时，避免把韵尾又拿去补下一个字
        // （n+zhen → 你真好）或拆成多组简拼（w+ding → 无敌那个）。
        // 保留词典原词、普通整词纠错以及用户已经选择或置顶的组合。
        if lattice.has_initial_then_syllable()
            && candidates.iter().any(|c| {
                let edits = c.evidence.edits;
                edits.total_edits() == 1
                    && (edits.abbrev == 1 || edits.zh_ch_sh_abbrev == 1)
                    && edits.english_segments == 0
                    && c.text.chars().count() == 2
                    && !userdb.is_blocked(&lattice.input.clean, &c.text)
            })
        {
            candidates.retain(|c| {
                let edits = c.evidence.edits;
                let guessed_tail = edits.incomplete_tail > 0
                    && (edits.total_typos() > 0 || edits.abbrev > 0 || edits.zh_ch_sh_abbrev > 0)
                    && c.text.chars().count() >= 3;
                let split_initials = c.steps.len() > 1
                    && (edits.abbrev > 0 || edits.zh_ch_sh_abbrev > 0)
                    && edits.total_edits() >= 2
                    && c.text.chars().count() >= 4;
                if !(guessed_tail || split_initials)
                    || userdb.pin_slot(&lattice.input.clean, &c.text).is_some()
                {
                    return true;
                }
                has_user_words && {
                    let py: String = c.steps.iter().flat_map(|s| s.pinyin.chars())
                        .filter(char::is_ascii_lowercase).collect();
                    userdb.lookup_phrase(&py).iter().any(|entry| entry.word == c.text)
                }
            });
        }

        let top_score = candidates.first().map(|c| c.intrinsic_score()).unwrap_or(-20.0);
        append_prefix_candidates(&word_edges[0], &lattice, lm, cfg, top_score, &mut candidates);
        append_single_char_channel(&lattice, dict, userdb, top_score, &mut candidates);

        if cfg.enable_mixed_english && n >= 2 && n <= 24 {
            append_english_candidates(
                &lattice.input.clean,
                &lattice.input.raw_no_apos,
                dict,
                top_score,
                &mut candidates,
            );
        }

        let complete_english = cfg.enable_mixed_english
            && cfg.shuangpin == tj_core::ShuangpinScheme::Full
            && terms::whole(raw_input, cjk_ctx, dict, userdb, &mut candidates);

        // M3: 精确覆盖下的 LM 异常点局部纠错（Two-Pass，不改动主 cache 以保增量等价）
        if !complete_english
            && cfg.typo_enabled()
            && lattice.has_exact_full_cover
            && n >= 5
            && n <= 36
            && !raw_input.contains('\'')
            && !lattice.input.has_non_alpha
        {
            recover_long_exact_lm_anomalies(
                &lattice.input.clean,
                dict,
                lm,
                userdb,
                cfg,
                context_before,
                &mut candidates,
            );
        }

        // 没有任何解码路径时仍允许提交原串，避免未识别的缩写让候选栏空白。
        if candidates.is_empty() {
            candidates.push(make_literal_candidate(&lattice.input.raw_no_apos, n));
        }

        if prof && n >= 16 {
            let t_post = tp3.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
            eprintln!(
                "[prof n={:>2} exact={:<5}] lat={:.2}ms  wg={:.2}ms  vit={:.2}ms  post={:.2}ms  tot={:.2}ms  input={}",
                n,
                lattice.has_exact_full_cover,
                t_lat,
                t_wg,
                t_vit,
                t_post,
                t_lat + t_wg + t_vit + t_post,
                raw_input
            );
        }

        DecodeOutput {
            candidates,
            clean_input: lattice.input.clean,
            has_exact_full_cover: lattice.has_exact_full_cover,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CharHeapItem {
    /// 阶段：0 优先于 1（如单字母 a 先出本音节精确字，再出 ai/an/ang/ao 前缀字）
    stage: u8,
    freq: u32,
    syl_id: u16,
    offset: u32,
}

impl Ord for CharHeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        // BinaryHeap 为大顶堆：stage 更小的更大（先出），同 stage 按 freq 降序，再按 syl_id/offset 确定性排序
        other
            .stage
            .cmp(&self.stage)
            .then_with(|| self.freq.cmp(&other.freq))
            .then_with(|| other.syl_id.cmp(&self.syl_id))
            .then_with(|| other.offset.cmp(&self.offset))
    }
}

impl PartialOrd for CharHeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// 流式动态分页拉取器（K 路归并大顶堆 + O(1) mmap 游标）：
/// - 初始化仅 O(K) 微秒级（K ≤ 35 个音节队首指针），绝不一次性扫描或分配 2000 个候选！
/// - 用户往下滑接近底部时调用 `next_batch(60)`，每次仅按需 O(batch) 拉取下一批严格按词频降序的候选。
pub struct CandidatePager {
    clean: String,
    input_len: usize,
    /// 已输出文本集合（跨批次严格去重；繁简原词同步记录）
    seen: FxHashSet<String>,
    /// 阶段 1a：精确全拼同音词游标 [cur, end)
    phrase_cur: usize,
    phrase_end: usize,
    /// 阶段 1b：简拼全覆盖词游标 [cur, end)
    jp_cur: usize,
    jp_end: usize,
    /// 阶段 2：K 路归并单字大顶堆（每条记录当前音节桶队首偏移，堆大小 ≤ 35）
    char_heap: BinaryHeap<CharHeapItem>,
    char_end: u16,
    char_kind: EdgeKind,
    next_score: f64,
    emitted_total: usize,
}

impl CandidatePager {
    pub fn empty() -> Self {
        Self {
            clean: String::new(),
            input_len: 0,
            seen: FxHashSet::default(),
            phrase_cur: 0,
            phrase_end: 0,
            jp_cur: 0,
            jp_end: 0,
            char_heap: BinaryHeap::new(),
            char_end: 0,
            char_kind: EdgeKind::Exact,
            next_score: -50.0,
            emitted_total: 0,
        }
    }

    /// 按需构造轻量游标（只读取各音节桶第 0 条记录放入堆中，零全量扫描！）
    pub fn new(
        raw_input: &str,
        existing: &[Candidate],
        dict: &TjDict,
        cfg: &EngineConfig,
    ) -> Self {
        let input = tj_lattice::NormalizedInput::parse(raw_input);
        let clean = input.clean.as_str();
        let n = clean.len();
        if n == 0
            || n >= 48
            || input.has_non_alpha
            || (cfg.enable_v_mode && raw_input.starts_with('v') && raw_input.len() >= 2)
            || input
                .raw_no_apos
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_uppercase())
        {
            return Self::empty();
        }

        let mut seen: FxHashSet<String> = FxHashSet::with_capacity_and_hasher(
            existing.len().max(64),
            Default::default(),
        );
        for c in existing {
            seen.insert(c.text.clone());
            // 繁体模式下 steps 保留原简体，同时加入原简体以防后续批次拉出同一简体词再转繁重复
            if c.steps.len() == 1 {
                seen.insert(c.steps[0].word.clone());
            }
        }

        let syl_tbl = SyllableTable::global();
        let is_exact_single_syl = syl_tbl.is_normal_syllable(clean);
        let next_score = existing
            .last()
            .map(|c| c.score())
            .unwrap_or(-30.0)
            - 1.0;

        let mut phrase_cur = 0usize;
        let mut phrase_end = 0usize;
        let mut jp_cur = 0usize;
        let mut jp_end = 0usize;

        if n >= 2 && !is_exact_single_syl {
            if syl_tbl.segment_min_syllables(clean).is_some() {
                if let Some((begin, count)) = dict.phrase_span(clean) {
                    phrase_cur = begin;
                    phrase_end = begin + count.min(360);
                }
            }
            if (2..=5).contains(&n) {
                if let Some((begin, count)) = dict.jianpin_span(clean) {
                    jp_cur = begin;
                    jp_end = begin + count.min(400);
                }
            }
        }

        let mut char_heap: BinaryHeap<CharHeapItem> = BinaryHeap::new();
        let mut char_end = n as u16;
        let mut char_kind = EdgeKind::Exact;

        let push_syl_heads = |sids: &[SyllableId], stage: u8, heap: &mut BinaryHeap<CharHeapItem>| {
            for &sid in sids {
                if let Some(hit) = dict.lookup_char_at(sid, 0) {
                    heap.push(CharHeapItem {
                        stage,
                        freq: hit.freq,
                        syl_id: sid.0,
                        offset: 0,
                    });
                }
            }
        };

        if is_exact_single_syl {
            if let Some(sid) = syl_tbl.lookup(clean) {
                push_syl_heads(&[sid], 0, &mut char_heap);
            }
            if n == 1 || existing.len() < 90 {
                let comps = syl_tbl.completions_for_prefix(clean);
                if !comps.is_empty() {
                    push_syl_heads(comps, 1, &mut char_heap);
                }
            }
            char_end = n as u16;
            char_kind = EdgeKind::Exact;
        } else if n <= 4 && !syl_tbl.completions_for_prefix(clean).is_empty() {
            let comps = syl_tbl.completions_for_prefix(clean);
            push_syl_heads(comps, 0, &mut char_heap);
            char_end = n as u16;
            char_kind = if n == 2 && matches!(clean, "zh" | "ch" | "sh") {
                EdgeKind::ZhChShAbbrev
            } else {
                EdgeKind::Abbrev
            };
        } else if n >= 2 {
            // 多拼音：优先取位置 0 最长合法首音节；无则取首声母（1 或 2 字节）
            let mut best_first: Option<(usize, SyllableId)> = None;
            let max_end = n.min(6);
            for end in (1..=max_end).rev() {
                if input.crosses_soft_boundary(0, end) {
                    continue;
                }
                let piece = &clean[..end];
                if syl_tbl.is_normal_syllable(piece) {
                    if let Some(sid) =
                        syl_tbl.lookup(tj_core::syllable::canonicalize_syllable(piece))
                    {
                        best_first = Some((end, sid));
                        break;
                    }
                }
            }
            if let Some((end, sid)) = best_first {
                push_syl_heads(&[sid], 0, &mut char_heap);
                char_end = end as u16;
                char_kind = EdgeKind::Exact;
            } else {
                let first_len = existing
                    .first()
                    .and_then(|c| c.steps.first())
                    .map(|s| s.end as usize)
                    .filter(|&e| e >= 1 && e < n && e <= 2)
                    .unwrap_or_else(|| {
                        if n > 2
                            && !input.crosses_soft_boundary(0, 2)
                            && matches!(&clean[..2], "zh" | "ch" | "sh")
                        {
                            2
                        } else {
                            1
                        }
                    });
                let first_prefix = &clean[..first_len];
                let comps = syl_tbl.completions_for_prefix(first_prefix);
                push_syl_heads(comps, 0, &mut char_heap);
                char_end = first_len as u16;
                char_kind = if first_len == 2 {
                    EdgeKind::ZhChShAbbrev
                } else {
                    EdgeKind::Abbrev
                };
            }
        }

        Self {
            clean: input.clean,
            input_len: n,
            seen,
            phrase_cur,
            phrase_end,
            jp_cur,
            jp_end,
            char_heap,
            char_end,
            char_kind,
            next_score,
            emitted_total: existing.len(),
        }
    }

    #[inline]
    pub fn has_more(&self) -> bool {
        self.emitted_total < 2400
            && (self.phrase_cur < self.phrase_end
                || self.jp_cur < self.jp_end
                || !self.char_heap.is_empty())
    }

    /// 动态按需拉取下一批 `batch_size` 个候选（O(batch_size * log K)，微秒级）
    pub fn next_batch(
        &mut self,
        dict: &TjDict,
        userdb: &UserDb,
        batch_size: usize,
    ) -> Vec<Candidate> {
        if batch_size == 0 || !self.has_more() {
            return Vec::new();
        }
        let mut batch = Vec::with_capacity(batch_size);

        // 1a) 剩余精确全拼同音词
        while batch.len() < batch_size && self.phrase_cur < self.phrase_end {
            let idx = self.phrase_cur;
            self.phrase_cur += 1;
            let Some(h) = dict.phrase_entry_at(idx) else {
                self.phrase_cur = self.phrase_end;
                break;
            };
            if has_ext_bg(h.word) || userdb.is_blocked(&self.clean, h.word) {
                continue;
            }
            if !self.seen.insert(h.word.to_string()) {
                continue;
            }
            let mut ev = PathEvidence::default();
            ev.lex_score = self.next_score;
            self.next_score -= 0.01;
            let mut steps = SmallVec::new();
            steps.push(PathStep {
                start: 0,
                end: self.input_len as u16,
                pinyin: self.clean.clone(),
                word: h.word.to_string(),
                kind: EdgeKind::Exact,
                freq: h.freq,
            });
            batch.push(Candidate {
                text: h.word.to_string(),
                start: 0,
                end: self.input_len as u16,
                steps,
                source: CandidateSource::Sentence,
                flags: h.flags,
                evidence: ev,
                comment: None,
            });
            self.emitted_total += 1;
        }

        // 1b) 剩余简拼词组
        while batch.len() < batch_size && self.jp_cur < self.jp_end {
            let idx = self.jp_cur;
            self.jp_cur += 1;
            let Some(h) = dict.jianpin_entry_at(idx) else {
                self.jp_cur = self.jp_end;
                break;
            };
            if has_ext_bg(h.word) || userdb.is_blocked(&self.clean, h.word) {
                continue;
            }
            if !self.seen.insert(h.word.to_string()) {
                continue;
            }
            let mut ev = PathEvidence::default();
            ev.lex_score = self.next_score;
            self.next_score -= 0.01;
            let mut steps = SmallVec::new();
            steps.push(PathStep {
                start: 0,
                end: self.input_len as u16,
                pinyin: h.pinyin.to_string(),
                word: h.word.to_string(),
                kind: EdgeKind::Abbrev,
                freq: h.freq,
            });
            batch.push(Candidate {
                text: h.word.to_string(),
                start: 0,
                end: self.input_len as u16,
                steps,
                source: CandidateSource::JianpinDict,
                flags: WordFlags::COMMON,
                evidence: ev,
                comment: None,
            });
            self.emitted_total += 1;
        }

        // 2) K 路归并流式单字拉取（严格按词频全局降序，每次只推进被弹出的那一路音节指针！）
        while batch.len() < batch_size && self.emitted_total < 2400 {
            let Some(item) = self.char_heap.pop() else {
                break;
            };
            let sid = SyllableId(item.syl_id);
            let next_off = item.offset as usize + 1;
            if let Some(next_hit) = dict.lookup_char_at(sid, next_off) {
                self.char_heap.push(CharHeapItem {
                    stage: item.stage,
                    freq: next_hit.freq,
                    syl_id: item.syl_id,
                    offset: next_off as u32,
                });
            }
            let Some(cur) = dict.lookup_char_at(sid, item.offset as usize) else {
                continue;
            };
            if has_ext_bg(cur.word) || userdb.is_blocked(&self.clean, cur.word) {
                continue;
            }
            if !self.seen.insert(cur.word.to_string()) {
                continue;
            }
            let mut ev = PathEvidence::default();
            ev.lex_score = self.next_score;
            self.next_score -= 0.01;
            let mut steps = SmallVec::new();
            let kind = if item.stage > 0 {
                EdgeKind::Abbrev
            } else {
                self.char_kind
            };
            steps.push(PathStep {
                start: 0,
                end: self.char_end,
                pinyin: sid.as_str().to_string(),
                word: cur.word.to_string(),
                kind,
                freq: cur.freq,
            });
            batch.push(Candidate {
                text: cur.word.to_string(),
                start: 0,
                end: self.char_end,
                steps,
                source: CandidateSource::SingleChar,
                flags: cur.flags,
                evidence: ev,
                comment: None,
            });
            self.emitted_total += 1;
        }

        batch
    }
}

#[inline]
fn is_ordered_subseq(needle: &[u8], haystack: &[u8]) -> bool {
    let mut ni = 0usize;
    for &hb in haystack {
        if ni < needle.len() && needle[ni] == hb {
            ni += 1;
        }
    }
    ni == needle.len()
}

fn is_subseq_after_one_swap(needle: &[u8], haystack: &[u8]) -> bool {
    if needle.len() < 3 || needle.len() > 10 {
        return false;
    }
    let mut buf = [0u8; 10];
    let n = needle.len();
    buf[..n].copy_from_slice(needle);
    for i in 1..(n - 1) {
        if buf[i] == buf[i + 1] {
            continue;
        }
        buf.swap(i, i + 1);
        let ok = is_ordered_subseq(&buf[..n], haystack);
        buf.swap(i, i + 1);
        if ok {
            return true;
        }
    }
    false
}

#[inline]
fn has_ext_bg(s: &str) -> bool {
    s.chars().any(|c| (0x20000..=0x3FFFF).contains(&(c as u32)))
}

fn reconstruct_path(
    arena: &[ArenaNode],
    graph: &[Vec<WordEdge>],
    mut id: u32,
) -> (String, SmallVec<[PathStep; 6]>, PathEvidence) {
    let evidence = arena[id as usize].evidence.emit();
    let mut rev: SmallVec<[(usize, usize); 8]> = SmallVec::new();
    while id != u32::MAX {
        let node = &arena[id as usize];
        if node.parent == u32::MAX {
            break;
        }
        rev.push((node.pos_start as usize, node.edge_idx as usize));
        id = node.parent;
    }
    rev.reverse();
    let mut text = String::new();
    let mut steps = SmallVec::with_capacity(rev.len());
    for (ps, ei) in rev {
        let e = &graph[ps][ei];
        text.push_str(&e.word);
        steps.push(PathStep {
            start: e.start,
            end: e.end,
            pinyin: e.pinyin.clone(),
            word: e.word.clone(),
            kind: e.kind,
            freq: e.freq,
        });
    }
    (text, steps, evidence)
}

#[inline]
fn make_word_edge(
    start: u16,
    end: u16,
    word: String,
    pinyin: String,
    freq: u32,
    kind: EdgeKind,
    edits: EditVector,
    extra_penalty: f64,
    flags: WordFlags,
) -> WordEdge {
    let clean_pinyin: String = pinyin
        .bytes()
        .filter(|b| b.is_ascii_lowercase())
        .map(|b| b as char)
        .collect();
    let word_chars = word.chars().count().min(255) as u8;
    WordEdge {
        start,
        end,
        word,
        pinyin,
        clean_pinyin,
        word_chars,
        freq,
        kind,
        edits,
        extra_penalty,
        flags,
        cue: None,
    }
}

/// 分层分桶构建 WordGraph（支持前缀增量缓存复用通道 A 精确词组与通道 B 精确单字）
fn build_word_graph(
    lattice: &SpellingLattice,
    raw_input: &str,
    cjk_ctx: &str,
    dict: &TjDict,
    lm: &GramLm,
    userdb: &UserDb,
    cfg: &EngineConfig,
    mut cache: Option<&mut DecodeCache>,
    cur_user_sig: u64,
) -> Vec<Vec<WordEdge>> {
    let n = lattice.len();
    let mut graph: Vec<Vec<WordEdge>> = vec![Vec::new(); n];
    let syl_tbl = SyllableTable::global();

    let allow_abbrev_expansion = !lattice.has_exact_full_cover || n <= 2;
    let initial_then_syllable = lattice.has_initial_then_syllable();
    let char_cap = if n <= 6 {
        cfg.chars_per_span_for_sentence.max(48)
    } else {
        cfg.chars_per_span_for_sentence
    };

    // 校验前缀缓存是否可用于本次查询：
    // 按 clean 与 soft_boundaries 共同前缀计算安全 LCP，使双拼（含自动撇号）与手打撇号同样享受前缀缓存！
    let (can_reuse_exact, can_reuse_char, clean_lcp) = if let Some(ref c) = cache {
        if c.last_user_sig == cur_user_sig {
            let mut lcp = common_prefix_bytes(&lattice.input.clean, &c.last_clean);
            let sb_min = lattice
                .input
                .soft_boundaries
                .len()
                .min(c.last_soft_boundaries.len())
                .min(lcp + 1);
            let mut sb_lcp = 0usize;
            while sb_lcp < sb_min
                && lattice.input.soft_boundaries[sb_lcp] == c.last_soft_boundaries[sb_lcp]
            {
                sb_lcp += 1;
            }
            lcp = lcp.min(sb_lcp.saturating_sub(1));
            (lcp >= 8, lcp >= 10 && c.last_char_cap == char_cap, lcp)
        } else {
            (false, false, 0)
        }
    } else {
        (false, false, 0)
    };
    // 下次查询的共同前缀不会超过本次长度 n。只有 start + window <= n 的
    // 起点才可能复用，尾部不做深拷贝。窗口和命中条件共用同一组常量。
    const EXACT_WINDOW: usize = 28;
    const CHAR_WINDOW: usize = 12;
    if let Some(c) = cache.as_deref_mut() {
        c.exact_by_start.resize_with(n.saturating_sub(EXACT_WINDOW - 1), Vec::new);
        c.char_by_start.resize_with(n.saturating_sub(CHAR_WINDOW - 1), Vec::new);
    }

    // 判定「合法打字进行态」：0..cut 可零错由完整全拼覆盖，cut..n 仅为末尾 1~2 字节的合法未完成声母/音节前缀
    // （如 mulandangh = mu'lan'dang + h、beijingt = bei'jing + t、shuruf = shu'ru + f）。
    // 在合法打字进行态下，严禁 SmartTypo 篡改前面已经完全打对的合法音节（防 mulandangh -> 米兰当户/合/河/哈/湖）！
    let mut exact_reachable = vec![false; n + 1];
    exact_reachable[0] = true;
    for i in 0..n {
        if !exact_reachable[i] {
            continue;
        }
        for e in &lattice.edges_from[i] {
            if e.kind == EdgeKind::Exact {
                let end = e.end as usize;
                if end <= n {
                    exact_reachable[end] = true;
                }
            }
        }
    }
    let clean_typing_tail_cut: Option<usize> = if !lattice.has_exact_full_cover && n >= 4 {
        let mut found = None;
        // 严格限定末尾仅为真正的「未完成纯声母」（单声母或 zh/ch/sh），
        // 绝不把含元音的漏字错拼（如 niho 的 ho、zhido 的 do）误判为正常打字进行态！
        if n > 2 && exact_reachable[n - 2] {
            let tail2 = &lattice.input.clean[n - 2..n];
            if matches!(tail2, "zh" | "ch" | "sh") {
                found = Some(n - 2);
            }
        }
        if found.is_none() && n > 1 && exact_reachable[n - 1] {
            let b = lattice.input.clean.as_bytes()[n - 1];
            let prev_b = lattice.input.clean.as_bytes()[n - 2];
            // 仅排除末尾合法韵尾双连重复键（如 beijingg / womenn / xihuann 的 gg/nn），
            // 允许 TypoIns 消重边参与竞争，同时绝不破坏 hellooww 等非法英文重复尾键的拦截！
            let is_valid_final_dup = b == prev_b && matches!(b, b'n' | b'g');
            if b.is_ascii_lowercase()
                && !is_valid_final_dup
                && !matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'v')
            {
                found = Some(n - 1);
            }
        }
        found
    } else {
        None
    };

    for start in 0..n {
        let mut bucket_exact: Vec<WordEdge> = Vec::new();
        let mut bucket_char: Vec<WordEdge> = Vec::new();
        let mut bucket_abbrev: Vec<WordEdge> = Vec::new();
        let mut bucket_typo: Vec<WordEdge> = Vec::new();
        let mut bucket_other: Vec<WordEdge> = Vec::new();

        // --- 通道 A：Exact 精确词组（2..=6 音节递归展开；start + 28 <= lcp 时复用前缀） ---
        if let Some(c) = cache.as_deref().filter(|_| can_reuse_exact && start + EXACT_WINDOW <= clean_lcp) {
            bucket_exact.clone_from(&c.exact_by_start[start]);
        } else {
            let mut key_buf = String::with_capacity(32);
            let mut seg_buf: SmallVec<[&str; 6]> = SmallVec::new();
            expand_exact_phrases(
                lattice,
                dict,
                userdb,
                cfg,
                start,
                start,
                0,
                false,
                &mut key_buf,
                &mut seg_buf,
                &mut bucket_exact,
            );
            if let Some(slot) = cache.as_deref_mut().and_then(|c| c.exact_by_start.get_mut(start)) {
                slot.clone_from(&bucket_exact);
            }
        }

        // --- 通道 A2：7..=14 音节长专名/长译名/诗词精确全拼直查（线性 O(1) 贪心链，零分支爆炸） ---
        // 彻底解锁词典中 3.1 万+ 条 7~14 字长词（如 克瓦拉茨赫利亚、陀思妥耶夫斯基、哪吒之魔童闹海、阿莫西林克拉维酸钾），
        // 同时支持单打与句中混打（如 我喜欢克瓦拉茨赫利亚）。
        if n.saturating_sub(start) >= 8 {
            let mut cur = start;
            let mut key_buf = String::with_capacity(64);
            let mut seg_buf: SmallVec<[&str; 14]> = SmallVec::new();
            for step in 1..=14usize {
                let Some(edge) = lattice.edges_from[cur]
                    .iter()
                    .find(|e| e.kind == EdgeKind::Exact)
                else {
                    break;
                };
                key_buf.push_str(&edge.text);
                seg_buf.push(&edge.text);
                cur = edge.end as usize;

                if step >= 7 {
                    let hits = dict.lookup_phrase(&key_buf, 8);
                    if !hits.is_empty() {
                        let seg_py = seg_buf.join("'");
                        for h in hits {
                            if h.word.chars().count() == step {
                                bucket_exact.push(make_word_edge(
                                    start as u16,
                                    cur as u16,
                                    h.word.to_string(),
                                    seg_py.clone(),
                                    h.freq,
                                    EdgeKind::Exact,
                                    EditVector::default(),
                                    0.0,
                                    h.flags,
                                ));
                            }
                        }
                    }
                    let uhits = userdb.lookup_phrase(&key_buf);
                    let chits = userdb.lookup_cell_phrase(&key_buf);
                    if !uhits.is_empty() || !chits.is_empty() {
                        let seg_py = seg_buf.join("'");
                        for u in uhits {
                            if u.word.chars().count() == step {
                                bucket_exact.push(make_word_edge(
                                    start as u16,
                                    cur as u16,
                                    u.word.clone(),
                                    seg_py.clone(),
                                    15_000 + u.count.saturating_mul(5_000),
                                    EdgeKind::Exact,
                                    EditVector::default(),
                                    0.0,
                                    WordFlags::USER,
                                ));
                            }
                        }
                        for c in chits {
                            if c.word.chars().count() == step {
                                bucket_exact.push(make_word_edge(
                                    start as u16,
                                    cur as u16,
                                    c.word.clone(),
                                    seg_py.clone(),
                                    8_000 + c.count.saturating_mul(1_500),
                                    EdgeKind::Exact,
                                    EditVector::default(),
                                    0.0,
                                    WordFlags::COMMON,
                                ));
                            }
                        }
                    }
                }
                if cur >= n {
                    break;
                }
            }
            // 若整串精确可覆盖但中间存在元音/音节边界歧义（如 chu'a vs chua、si'ai vs sai），
            // 在 start == 0 时再做一次整串 O(1) 直查兜底：
            // - 7+ 字长专名/译名全量召回（无频次门槛）
            // - 4~6 字完整高置信专名（freq >= 5000，如 楚阿梅尼）一并召回，无需手工输入撇号
            if start == 0 && lattice.has_exact_full_cover {
                let clean_full = &lattice.input.clean;
                for h in dict.lookup_phrase(clean_full, 8) {
                    let clen = h.word.chars().count();
                    let pass = clen >= 7 || (clen >= 4 && h.freq >= 5_000);
                    if pass
                        && !bucket_exact
                            .iter()
                            .any(|e| e.start == 0 && e.end as usize == n && e.word == h.word)
                    {
                        bucket_exact.push(make_word_edge(
                            0,
                            n as u16,
                            h.word.to_string(),
                            clean_full.clone(),
                            h.freq,
                            EdgeKind::Exact,
                            EditVector::default(),
                            0.0,
                            h.flags,
                        ));
                    }
                }
            }
        }

        // --- 通道 B：单字独立通道 + 英文 + 尾部单音节补全 ---
        let reused_char = can_reuse_char && start + CHAR_WINDOW <= clean_lcp;
        if let Some(c) = cache.as_deref().filter(|_| reused_char) {
            bucket_char.clone_from(&c.char_by_start[start]);
        }
        for edge in &lattice.edges_from[start] {
            match edge.kind {
                EdgeKind::Exact => {
                    if reused_char {
                        continue;
                    }
                    let is_multi_syl_input = n > (edge.end - edge.start) as usize;
                    let hits = dict.lookup_chars(edge.syllable, char_cap);
                    let min_freq = if is_multi_syl_input { 500 } else { 100 };
                    for (ci, ch) in hits.iter().enumerate() {
                        if ci > 0 && ch.freq < min_freq {
                            continue;
                        }
                        // 完整单音节让两级常用字一起打分，否则 Beam 里的低频一级字
                        // 会排在 append_single_char_channel 补入的高频二级字之前。
                        let eligible = if is_multi_syl_input {
                            ch.word.chars().all(tj_core::is_core_han)
                                || (ci == 0 && recover_common_reading(edge.syllable, &hits))
                        } else {
                            ch.word.chars().all(tj_core::is_common_han)
                        };
                        if !eligible {
                            continue;
                        }
                        // 「的」作为多音字在 `di` 音节下仅在整词（目的/的确）常用，单独作为 `di` 单字时
                        // 压低其异常虚高词频，避免 `manmandizou`（慢慢地走）里「的」挤掉助词「地」！
                        let adj_freq = if edge.text == "di" && ch.word == "的" {
                            ch.freq.min(2_000)
                        } else {
                            ch.freq
                        };
                        bucket_char.push(make_word_edge(
                            edge.start,
                            edge.end,
                            ch.word.to_string(),
                            edge.text.clone(),
                            adj_freq,
                            EdgeKind::Exact,
                            EditVector::default(),
                            edge.extra_penalty,
                            ch.flags,
                        ));
                    }
                    for uw in userdb.lookup_phrase(&edge.text) {
                        if uw.word.chars().count() == 1 {
                            // 二级常用字走词典边，生僻字由单字通道追加，避免额外的 USER 边抢占首屏。
                            if !uw.word.chars().all(tj_core::is_core_han) {
                                continue;
                            }
                            bucket_char.push(make_word_edge(
                                edge.start,
                                edge.end,
                                uw.word.clone(),
                                edge.text.clone(),
                                // 只召回字表截断之外的单字。去重时保留字表中的原始
                                // 词频，选字次数统一经过时间衰减和场景调频。
                                1,
                                EdgeKind::Exact,
                                EditVector::default(),
                                edge.extra_penalty,
                                WordFlags::USER,
                            ));
                        }
                    }
                }
                EdgeKind::IncompleteTail => {
                    for ch in dict.lookup_chars(edge.syllable, 5) {
                        if ch.freq < 5000 {
                            continue;
                        }
                        let mut edits = EditVector::default();
                        edits.add_kind(EdgeKind::IncompleteTail);
                        bucket_typo.push(make_word_edge(
                            edge.start,
                            edge.end,
                            ch.word.to_string(),
                            edge.text.clone(),
                            ch.freq,
                            EdgeKind::IncompleteTail,
                            edits,
                            edge.extra_penalty,
                            ch.flags,
                        ));
                    }
                }
                EdgeKind::English => {
                    // 保护全拼音节，避免 ta + zh + UI 或 Bun + a 这样的误拆。
                    if lattice.has_exact_full_cover
                        && lattice.input.raw_no_apos.bytes().all(|b| b.is_ascii_lowercase())
                        && ((start > 0 && edge.end as usize == n
                            && !lattice.input.soft_boundaries[start]
                            && syl_tbl.segment_min_syllables(&lattice.input.clean[..start]).is_none())
                            || (start == 0 && edge.end as usize + 1 == n
                                && !lattice.input.soft_boundaries[n - 1]))
                    {
                        continue;
                    }
                    // w + shui 不能让 ws + UI 占满整束。保留整词英文和
                    // 用户明确标出的英文段，例如 ws'ui、wsh'ui。
                    if initial_then_syllable
                        && (start != 0 || edge.end as usize != n)
                        && !lattice.input.soft_boundaries[start]
                        && !lattice.input.soft_boundaries[edge.end as usize]
                    {
                        continue;
                    }
                    let has_explicit_upper = edge.text.bytes().any(|b| b.is_ascii_uppercase());
                    let has_explicit_apos_en = cfg.shuangpin == tj_core::ShuangpinScheme::Full
                        && start > 0
                        && lattice.input.soft_boundaries[start];
                    let base_freq = dict
                        .lookup_english_exact(&edge.text.to_ascii_lowercase())
                        .map(|h| h.freq)
                        .unwrap_or(50_000);
                    let freq = if has_explicit_upper || has_explicit_apos_en {
                        base_freq.max(220_000)
                    } else if (edge.text == "bug" && (edge.end as usize) < n)
                        || (edge.text == "code" && (start > 0 || (edge.end as usize) < n))
                    {
                        // 句中/句首后接中文长句的常用开发词 bug（如 这个bug怎么修 / bug怎么修）与混输位置的 code
                        // （如 写个code）放行至高频混输基准；串尾 zhegebug 保持原频不抢占「这个不过」。
                        base_freq.max(120_000)
                    } else if edge.text == "app" && (start > 0 || (edge.end as usize) < n) {
                        // 混输位置的常用小写 app（如 开app / 输入法app）放行至混输转移基准。
                        base_freq.max(20_000)
                    } else {
                        base_freq
                    };
                    let mut edits = EditVector::default();
                    edits.add_kind(EdgeKind::English);
                    bucket_other.push(make_word_edge(
                        edge.start,
                        edge.end,
                        edge.text.clone(),
                        edge.text.clone(),
                        freq,
                        EdgeKind::English,
                        edits,
                        edge.extra_penalty,
                        WordFlags::ENGLISH,
                    ));
                }
                EdgeKind::Abbrev | EdgeKind::ZhChShAbbrev if n <= 2 && !lattice.has_exact_full_cover => {
                    if edge.start == 0 && (edge.end as usize) == n {
                        // 全字符字典缓存的「声母 -> Top-44 校准高频单字」O(1) 直取
                        for ch in dict.lookup_initial_chars(&edge.text, 44) {
                            let mut edits = EditVector::default();
                            edits.add_kind(edge.kind);
                            bucket_abbrev.push(make_word_edge(
                                edge.start,
                                edge.end,
                                ch.word.clone(),
                                ch.pinyin.to_string(),
                                ch.freq,
                                edge.kind,
                                edits,
                                0.0,
                                WordFlags::COMMON,
                            ));
                        }
                    }
                }
                // 数据驱动的声母单字召回（彻底移除手写白名单，直接由全字符字典按校准频次生成 Top-N）：
                // - 3~4 字母纯辅音简拼串尾（如 dmx 的 x）：取 Top-20（自然覆盖 写/选/想/下/行/新 等全部常用动词）
                // - 其余串中/长句漏韵母位置（如 dalhenjiu 的 l、wodmima 的 d）：取 Top-4 保持微秒级边数
                EdgeKind::Abbrev
                    if n > 2
                        && !lattice.has_exact_full_cover
                        && edge.end - edge.start == 1
                        && !lattice.input.crosses_soft_boundary(edge.start as usize, edge.end as usize) =>
                {
                    let init_b = edge.text.as_bytes().first().copied().unwrap_or(0);
                    let is_consonant = init_b.is_ascii_lowercase()
                        && !matches!(init_b, b'a' | b'e' | b'i' | b'o' | b'u' | b'v');
                    let next_is_vowel = (edge.end as usize) < n
                        && matches!(
                            lattice.input.clean.as_bytes()[edge.end as usize],
                            b'a' | b'e' | b'i' | b'o' | b'u' | b'v'
                        );
                    let after_sh_zh_ch_g = init_b == b'g'
                        && (edge.start as usize) >= 2
                        && matches!(
                            &lattice.input.clean[(edge.start as usize) - 2..edge.start as usize],
                            "sh" | "zh" | "ch"
                        );
                    if is_consonant && !next_is_vowel && !after_sh_zh_ch_g {
                        let is_pure_short_jp_tail = n <= 4
                            && (edge.end as usize) == n
                            && !lattice
                                .input
                                .clean
                                .bytes()
                                .any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'v'));
                        let top_k = if is_pure_short_jp_tail { 20 } else { 4 };
                        for ch in dict.lookup_initial_chars(&edge.text, top_k) {
                            let mut edits = EditVector::default();
                            edits.add_kind(EdgeKind::Abbrev);
                            bucket_abbrev.push(make_word_edge(
                                edge.start,
                                edge.end,
                                ch.word.clone(),
                                ch.pinyin.to_string(),
                                ch.freq,
                                EdgeKind::Abbrev,
                                edits,
                                0.0,
                                WordFlags::COMMON,
                            ));
                        }
                    }
                }
                EdgeKind::ZhChShAbbrev
                    if n > 2
                        && !lattice.has_exact_full_cover
                        && !(cfg.enable_u_mode && lattice.input.clean.starts_with('u'))
                        && edge.end - edge.start == 2
                        && !lattice.input.crosses_soft_boundary(edge.start as usize, edge.end as usize) =>
                {
                    let next_is_vowel = (edge.end as usize) < n
                        && matches!(
                            lattice.input.clean.as_bytes()[edge.end as usize],
                            b'a' | b'e' | b'i' | b'o' | b'u' | b'v'
                        );
                    if !next_is_vowel {
                        let is_pure_short_jp_tail = n <= 4
                            && (edge.end as usize) == n
                            && !lattice
                                .input
                                .clean
                                .bytes()
                                .any(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'v'));
                        let top_k = if is_pure_short_jp_tail { 12 } else { 4 };
                        for ch in dict.lookup_initial_chars(&edge.text, top_k) {
                            let mut edits = EditVector::default();
                            edits.add_kind(EdgeKind::ZhChShAbbrev);
                            bucket_abbrev.push(make_word_edge(
                                edge.start,
                                edge.end,
                                ch.word.clone(),
                                ch.pinyin.to_string(),
                                ch.freq,
                                EdgeKind::ZhChShAbbrev,
                                edits,
                                0.0,
                                WordFlags::COMMON,
                            ));
                        }
                    }
                }
                // 单字模糊音通道（修复单打 zi/si/ci/li 等开启模糊音时无法召回单字的问题）
                EdgeKind::Fuzzy if edge.syllable != SyllableId::INVALID => {
                    let chars = dict.lookup_chars(edge.syllable, 8);
                    for ch in chars {
                        if ch.freq < 2_000 {
                            continue;
                        }
                        let mut edits = EditVector::default();
                        edits.add_kind(EdgeKind::Fuzzy);
                        bucket_typo.push(make_word_edge(
                            edge.start,
                            edge.end,
                            ch.word.to_string(),
                            edge.text.clone(),
                            ch.freq,
                            EdgeKind::Fuzzy,
                            edits,
                            edge.extra_penalty,
                            ch.flags,
                        ));
                    }
                }
                // 非精确覆盖下仅在长句（n >= 10，排除 U 模式 u 开头）放开受控高频单字纠错边（打通长句独立单字打错如 tasuhomingtianlai 断链），
                // 排除短混拼（wding/nbang/quxiamg/ui）被单字纠错误吞；不放行 TypoIns 删首声母单字。
                EdgeKind::TypoSwap | EdgeKind::TypoDel | EdgeKind::TypoSub
                    if !lattice.has_exact_full_cover
                        && clean_typing_tail_cut.is_none()
                        && n >= 10
                        && !(cfg.enable_u_mode && lattice.input.clean.starts_with('u'))
                        && edge.syllable != SyllableId::INVALID =>
                {
                    let chars = dict.lookup_chars(edge.syllable, 4);
                    for ch in chars {
                        if ch.freq < 15_000 {
                            continue;
                        }
                        let mut edits = EditVector::default();
                        edits.add_kind(edge.kind);
                        bucket_typo.push(make_word_edge(
                            edge.start,
                            edge.end,
                            ch.word.to_string(),
                            edge.text.clone(),
                            ch.freq,
                            edge.kind,
                            edits,
                            edge.extra_penalty + 2.4,
                            ch.flags,
                        ));
                    }
                }
                EdgeKind::Literal => {
                    let mut edits = EditVector::default();
                    edits.add_kind(EdgeKind::English);
                    bucket_other.push(make_word_edge(
                        edge.start,
                        edge.end,
                        edge.text.clone(),
                        edge.text.to_ascii_lowercase(),
                        220_000,
                        EdgeKind::English,
                        edits,
                        edge.extra_penalty,
                        WordFlags::ENGLISH,
                    ));
                }
                _ => {}
            }
        }

        if !reused_char {
            if let Some(slot) = cache.as_deref_mut().and_then(|c| c.char_by_start.get_mut(start)) {
                slot.clone_from(&bucket_char);
            }
        }
        // --- 通道 C：简拼 + 混拼 ---
        // 合法打字进行态（0..cut 已全部合法全拼，末尾仅剩 1~2 字母未完成声母）下，
        // 仅在靠近串尾（start + 12 >= cut）允许混拼衔接，严禁把前段已完整打对的全拼拆成海量垃圾简拼边拖爆 Viterbi！
        let allow_abbrev_here = allow_abbrev_expansion
            && match clean_typing_tail_cut {
                Some(cut) => start + 12 >= cut,
                None => true,
            };
        if allow_abbrev_here {
            let mut chosen: SmallVec<[&LatticeEdge; 5]> = SmallVec::new();
            // 只有完整的两字母简拼可以用上文补充候选，避免影响裸简拼、全拼和长句内部的简拼边。
            let jp_context = (start == 0 && n == 2 && !lattice.has_exact_full_cover
                && raw_input == lattice.input.clean && cjk_ctx.chars().nth(1).is_some())
                .then(|| (lm, last_n_chars(cjk_ctx, 3)));
            expand_abbrev_and_mixed(
                lattice,
                dict,
                jp_context,
                userdb,
                cfg,
                start,
                start,
                false,
                &mut chosen,
                &mut bucket_abbrev,
            );
        }

        // --- 通道 C2-User：用户亲手打过的自造词 / 常用短句强简拼直查（2~16 字，打过就能简拼上屏！）---
        // 离线基线使用空 UserDb，对 277 条基准零影响；真机使用中只要用户打过一次（如 wutong->吴桐、
        // shoudaowomashangkanxia->收到我马上看下），下次直接敲 wt / sdwmskx 即稳进前排直接上屏！
        if start == 0
            && (2..=16).contains(&n)
            && !lattice.input.has_non_alpha
            && !lattice.input.crosses_soft_boundary(0, n)
        {
            let clean_jp = &lattice.input.clean;
            let user_jp_hits = userdb.lookup_jianpin_scored(clean_jp, 6);
            if !user_jp_hits.is_empty() {
                for (uw, upy, ucnt, uts) in user_jp_hits {
                    let mut edits = EditVector::default();
                    edits.add_kind(EdgeKind::Abbrev);
                    let decay = UserDb::recency_decay(uts);
                    let base_uf = 380_000.0 + (ucnt as f64) * 260_000.0;
                    let uf =
                        (base_uf * (0.45 + 0.55 * decay)).clamp(45_000.0, 2_800_000.0) as u32;
                    // 长用户词（>=4 字）再降一点简拼惩罚，确保打过的短句敲简拼首字母稳居 #1
                    let bonus_pen = if n >= 4 { -1.2 } else { 0.0 };
                    bucket_abbrev.push(make_word_edge(
                        0,
                        n as u16,
                        uw.to_string(),
                        upy.to_string(),
                        uf,
                        EdgeKind::Abbrev,
                        edits,
                        bonus_pen,
                        WordFlags::USER,
                    ));
                }
            }
        }

        // --- 通道 C2：4~12 字整词长简拼直查（突破 max_depth=5 限制）+ 5~8 字母 1-Edit 容错简拼 ---
        // 例如：jjfjj -> 唧唧复唧唧、kwlchly -> 克瓦拉茨赫利亚、bzdwsm -> 不知道为什么、brysj -> 白日依山尽；
        // 注意：在合法打字进行态(clean_typing_tail_cut.is_some()，如 pengy/shangh/mulandangh)下，
        // 严禁把完整全拼音节硬拆成单字母简拼做 1-Edit 纠错（防 pengy -> 伯尔尼公约）！
        if start == 0
            && !lattice.has_exact_full_cover
            && clean_typing_tail_cut.is_none()
            && (4..=12).contains(&n)
            && !lattice.input.has_non_alpha
            && !lattice.input.crosses_soft_boundary(0, n)
            && dict.lookup_english_exact(&lattice.input.clean).is_none()
        {
            let clean_jp = &lattice.input.clean;
            let mut direct_hits = 0usize;
            let mut max_direct_freq = 0u32;
            for h in dict.lookup_jianpin(clean_jp, 10) {
                let mut edits = EditVector::default();
                edits.add_kind(EdgeKind::Abbrev);
                max_direct_freq = max_direct_freq.max(h.freq);
                bucket_abbrev.push(make_word_edge(
                    0,
                    n as u16,
                    h.word.to_string(),
                    h.pinyin.to_string(),
                    h.freq,
                    EdgeKind::Abbrev,
                    edits,
                    0.0,
                    WordFlags::COMMON,
                ));
                direct_hits += 1;
            }
            for (cw, cpy, ccnt, _) in userdb.lookup_cell_jianpin(clean_jp) {
                let mut edits = EditVector::default();
                edits.add_kind(EdgeKind::Abbrev);
                let cf = (25_000 + ccnt.saturating_mul(1_200)).min(120_000);
                max_direct_freq = max_direct_freq.max(cf);
                bucket_abbrev.push(make_word_edge(
                    0,
                    n as u16,
                    cw.clone(),
                    cpy.clone(),
                    cf,
                    EdgeKind::Abbrev,
                    edits,
                    0.0,
                    WordFlags::COMMON,
                ));
                direct_hits += 1;
            }
            // 5~8 字母长简拼若精确未命中高置信整词，尝试单字符 1-Edit 容错（例如 jjsjj -> jjfjj 唧唧复唧唧）
            // 仅召回核心/常用长词（freq >= 180），并按 ln(freq) - extra_pen 综合排序，防止无权生僻词挤占名额
            if (direct_hits == 0 || max_direct_freq < 150)
                && (5..=8).contains(&n)
                // 不把 w + bang 猜成五个声母再强行替换一键。
                && !initial_then_syllable
                && cfg.typo_enabled()
            {
                let orig = clean_jp.as_bytes();
                let mut probe = orig.to_vec();
                let mut fuzzy_found: Vec<(String, String, u32, f64, f64)> = Vec::new();
                for pos in 0..n {
                    let saved = probe[pos];
                    for cand_b in b'a'..=b'z' {
                        if cand_b == saved || matches!(cand_b, b'i' | b'u' | b'v') {
                            continue;
                        }
                        probe[pos] = cand_b;
                        if let Ok(pstr) = std::str::from_utf8(&probe) {
                            let hits = dict.lookup_jianpin(pstr, 3);
                            if !hits.is_empty() {
                                let dist = tj_core::keyboard::key_distance(saved, cand_b);
                                // 拼写心理学先验：长简拼首字母(pos==0)极少按错，显著高于中间字母替换代价
                                let pos_pen = if pos == 0 { 2.5 } else { 0.0 };
                                let extra_pen = (if dist <= 1.45 {
                                    1.4
                                } else if dist <= 2.3 {
                                    2.1
                                } else {
                                    3.0
                                }) + pos_pen;
                                for h in hits {
                                    if h.freq < 180 {
                                        continue;
                                    }
                                    let rank_score = (h.freq as f64).ln() - extra_pen;
                                    fuzzy_found.push((
                                        h.word.to_string(),
                                        h.pinyin.to_string(),
                                        h.freq,
                                        extra_pen,
                                        rank_score,
                                    ));
                                }
                            }
                        }
                    }
                    probe[pos] = saved;
                }
                fuzzy_found.sort_by(|a, b| {
                    b.4.partial_cmp(&a.4)
                        .unwrap_or(Ordering::Equal)
                        .then_with(|| b.2.cmp(&a.2))
                });
                for (w, py, freq, extra_pen, _) in fuzzy_found.into_iter().take(10) {
                    let mut edits = EditVector::default();
                    edits.add_kind(EdgeKind::Abbrev);
                    edits.add_kind(EdgeKind::TypoSub);
                    bucket_typo.push(make_word_edge(
                        0,
                        n as u16,
                        w,
                        py,
                        freq,
                        EdgeKind::TypoSub,
                        edits,
                        extra_pen,
                        WordFlags::COMMON,
                    ));
                }
            }
        }

        // 估算合法打字进行态的已有音节数（如 xig/laosh/shangh/zhongg=2、mulandangh=4）
        // 重复韵尾仍保留消重纠错机会。仅在估算补全长度时，把最后一次
        // 按键也视为下一音节的声母，避免 zhongg 被当成不限字数的长前缀。
        let completion_cut = clean_typing_tail_cut.or_else(|| {
            let raw = &lattice.input.clean;
            (n >= 2 && (raw.ends_with("gg") || raw.ends_with("nn"))
                && exact_reachable[n - 1] && !lattice.input.soft_boundaries[n - 1])
                .then(|| n - 1)
        });
        let clean_tail_syl_est: usize = if let Some(cut) = completion_cut {
            if cut <= n {
                syl_tbl
                    .segment_min_syllables(&lattice.input.clean[..cut])
                    .map(|v| v.len() + 1)
                    .unwrap_or(0)
            } else {
                0
            }
        } else {
            0
        };

        // --- 通道 C3：「精确全拼 + 末尾声母」零遗漏公平展开（覆盖 3+ 字节如 fuz/tis/yul/gex/weix/shengc/xig） ---
        // 彻底突破简拼表截断与通道 D 按字母序前 12 条打折的系统偏差：
        // 统一使用与通道 D 等价的 `IncompleteTail` 轻惩罚（0.06/字符），让微信/生成/复制/候选/预览/界面等与危险/生产/复杂 100% 公平竞争！
        let two_syl_tail_cut: Option<usize> = if start == 0
            && !lattice.has_exact_full_cover
            && !lattice.input.crosses_soft_boundary(0, n)
            && n >= 3
        {
            if let Some(cut) = clean_typing_tail_cut {
                if clean_tail_syl_est == 2 && cut >= 1 && cut < n {
                    Some(cut)
                } else {
                    None
                }
            } else if n == 3 && exact_reachable[2] {
                let b = lattice.input.clean.as_bytes()[2];
                if b.is_ascii_lowercase() && !matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'v') {
                    Some(2)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        if let Some(cut) = two_syl_tail_cut {
            let prefix_syl = &lattice.input.clean[..cut];
            let tail_init = &lattice.input.clean[cut..n];
            let comps = syl_tbl.completions_for_prefix(tail_init);
            let mut exact_mixed_hits: Vec<(String, String, u32, WordFlags, usize)> = Vec::new();
            let mut key_buf = String::with_capacity(cut + 6);
            for &sid in comps {
                key_buf.clear();
                key_buf.push_str(prefix_syl);
                key_buf.push_str(sid.as_str());
                let extra_chars = sid.as_str().len().saturating_sub(tail_init.len());
                for h in dict.lookup_phrase(&key_buf, 4) {
                    if h.word.chars().count() == 2 && h.freq >= 300 {
                        exact_mixed_hits.push((
                            h.word.to_string(),
                            format!("{}'{}", prefix_syl, sid.as_str()),
                            h.freq,
                            h.flags,
                            extra_chars,
                        ));
                    }
                }
                for uw in userdb.lookup_phrase(&key_buf) {
                    if uw.word.chars().count() == 2 {
                        let decay = UserDb::recency_decay(uw.last_used_sec);
                        let uf = ((180_000.0 + (uw.count as f64) * 120_000.0)
                            * (0.35 + 0.65 * decay))
                            .clamp(25_000.0, 2_000_000.0) as u32;
                        exact_mixed_hits.push((
                            uw.word.clone(),
                            format!("{}'{}", prefix_syl, sid.as_str()),
                            uf,
                            WordFlags::USER,
                            extra_chars,
                        ));
                    }
                }
            }
            exact_mixed_hits.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
            let mut seen_c3: FxHashSet<String> = FxHashSet::default();
            let mut added_c3 = 0usize;
            for (w, py, freq, flags, extra_chars) in exact_mixed_hits {
                if !seen_c3.insert(w.clone()) {
                    continue;
                }
                let mut edits = EditVector::default();
                edits.add_kind(EdgeKind::IncompleteTail);
                let extra_pen = extra_chars as f64 * 0.06;
                bucket_typo.push(make_word_edge(
                    0,
                    n as u16,
                    w,
                    py,
                    freq,
                    EdgeKind::IncompleteTail,
                    edits,
                    extra_pen,
                    flags,
                ));
                added_c3 += 1;
                if added_c3 >= 16 {
                    break;
                }
            }
        }

        // --- 通道 D：尾部前缀整词补全（仅在 !has_exact_full_cover 时启用） ---
        // 只有真正 >= 4 音节的长词/成语/诗词前缀（如 mulandangh -> 木兰当户织、bairiyishanj -> 白日依山尽）
        // 才放宽到 6 字节补全；2~3 音节短混拼（如 fuz/shangh/zhongg/laosh/xig）严禁凭空多补完整汉字！
        let is_long_full_prefix =
            start == 0 && n >= 6 && n <= 16 && (clean_tail_syl_est == 0 || clean_tail_syl_est >= 4);
        if !lattice.has_exact_full_cover
            && ((n - start >= 3 && n - start <= 12) || is_long_full_prefix)
            && !lattice.input.crosses_soft_boundary(start, n)
        {
            let tail_slice = &lattice.input.clean[start..n];
            let max_extra = if is_long_full_prefix { 6 } else { 3 };
            let cur_syl_est = if start == 0 {
                if two_syl_tail_cut.is_some() {
                    2
                } else {
                    clean_tail_syl_est
                }
            } else {
                0
            };
            let tail_is_single_initial =
                clean_typing_tail_cut == Some(n.saturating_sub(1)) || two_syl_tail_cut == Some(n.saturating_sub(1));
            for (hit, full_key) in dict.lookup_phrase_prefix(tail_slice, max_extra, 12) {
                let word_chars = hit.word.chars().count();
                let extra_words = if cur_syl_est > 0 {
                    word_chars.saturating_sub(cur_syl_est)
                } else {
                    0
                };
                // 3+ 音节精确前缀且零多字补全（仅补齐尾韵母，如 yeshanl->也删了、bufal->不发了）：
                // 放宽至 800 以覆盖词典大量 f=1200 的常用三字口语短语；其余（含多补字）维持 1500 门槛。
                let min_freq = if is_long_full_prefix {
                    200
                } else if cur_syl_est >= 3 && extra_words == 0 {
                    800
                } else {
                    1500
                };
                if hit.freq < min_freq {
                    continue;
                }
                // 2 音节短混拼（shangh/zhongg/laosh/xig）：禁止凭空多补出 3~4 字长词挤占本音节词（如 中概股/伤害不足/老濉河）
                if cur_syl_est == 2 && extra_words > 0 {
                    continue;
                }
                let extra_word_pen = if extra_words == 0 {
                    0.0
                } else if is_long_full_prefix && tail_slice.len() >= 9 && extra_words == 1 {
                    0.4
                } else {
                    extra_words as f64 * 2.8
                };
                // 3+ 音节零多字尾音补全，若末字为高频口语/结构助词（了/的/吗/吧/呢），
                // 温和减免 0.30 分补全惩罚，避免冷门同音地名/名词（如 冶山路 f=1440）压过常用口语（如 也删了 f=1200）。
                let oral_tail_relief = if cur_syl_est >= 3
                    && extra_words == 0
                    && tail_is_single_initial
                    && hit
                        .word
                        .chars()
                        .last()
                        .is_some_and(|c| matches!(c, '了' | '的' | '吗' | '吧' | '呢'))
                {
                    0.30
                } else {
                    0.0
                };
                let mut edits = EditVector::default();
                edits.add_kind(EdgeKind::IncompleteTail);
                let extra_chars = full_key.len().saturating_sub(tail_slice.len());
                // 前全后简（末尾仅剩单声母且不凭空多补字，如 chong'q->重庆/重启、bei'j->北京、ye'shan'l->也删了）：
                // 降低按韵母字节数的歧视系数(0.35 -> 0.06)，防止长韵母高频词(ing/iang/uang/ong)被短韵母词(i/u/a)系统性压制！
                let char_pen_scale = if tail_is_single_initial && extra_words == 0 {
                    0.06
                } else {
                    0.35
                };
                // 保留完整的口语助词尾减免（不截断至 0，IncompleteTail 基础代价仍确保低于精确全拼），
                // 既让 2 字长韵母混拼(chongq->重庆)不受歧视，也让 3 字口语尾(yeshanl->也删了)稳压冷门地名(冶山路)。
                let extra_pen = extra_chars as f64 * char_pen_scale + extra_word_pen - oral_tail_relief;
                bucket_typo.push(make_word_edge(
                    start as u16,
                    n as u16,
                    hit.word.to_string(),
                    full_key.to_string(),
                    hit.freq,
                    EdgeKind::IncompleteTail,
                    edits,
                    extra_pen,
                    hit.flags,
                ));
            }
        }

        // --- 通道 E：SmartTypo + Fuzzy 词组通道 ---
        // 在合法打字进行态（0..cut 全拼合法，末尾仅剩纯声母）下：
        // - 严禁未触及串尾(end < n)的前段局部纠错（防 mulandangh->米兰、beijingt->毕竟、shuruf->诸如）；
        // - 严禁 TypoDel/TypoIns 吞掉用户刚敲下的末尾声母（防 beijingt->北京）；
        // - 仅放行真正减少了音节数(word_chars < cur_syl_est)或邻键换位(TypoSwap)的尾键纠错
        //   （放行 nihap(3->2)->你好、xiexir(3->2)->谢谢、shijiam(3->2)->时间、wodetain->我的天；
        //    拦截 shangh(2->2)->山谷、bangw(2->2)->半个 这种非法劈韵尾改键）！
        let run_typo = (cfg.typo_enabled() || cfg.fuzzy.any_enabled())
            && ((!lattice.has_exact_full_cover && n <= 36) || n <= 10)
            // 合法打字进行态且未开模糊音时，下方过滤仅保留触及串尾(end == n)的边；
            // expand_typo_phrases 最多展开 4 音节（<=18字节），距离串尾 >18 字节的前段必然全被淘汰，直接早退！
            && (clean_typing_tail_cut.is_none() || cfg.fuzzy.any_enabled() || n - start <= 18);
        if run_typo {
            let prev_len = bucket_typo.len();
            let mut key_buf = String::with_capacity(28);
            let mut seg_buf: SmallVec<[&str; 4]> = SmallVec::new();
            let mut edits = EditVector::default();
            expand_typo_phrases(
                lattice,
                dict,
                userdb,
                cfg,
                start,
                start,
                0,
                0,
                0.0,
                &mut key_buf,
                &mut seg_buf,
                &mut edits,
                &mut bucket_typo,
            );
            // 跨音节边界相邻字母换位词边（仅真正非精确断链、非合法打字进行态、非 U 模式下触发，零逐键打字延迟损耗）
            if cfg.typo_enabled()
                && !lattice.has_exact_full_cover
                && clean_typing_tail_cut.is_none()
                && n <= 36
                && !(cfg.enable_u_mode && lattice.input.clean.starts_with('u'))
            {
                expand_cross_syllable_swaps(lattice, dict, userdb, start, &mut bucket_typo);
            }
            if clean_typing_tail_cut.is_some() && !cfg.fuzzy.any_enabled() {
                let mut i = prev_len;
                while i < bucket_typo.len() {
                    let e = &bucket_typo[i];
                    let reduces_syls = clean_tail_syl_est == 0
                        || (e.word_chars as usize) < clean_tail_syl_est
                        || e.edits.typo_swap > 0;
                    let keep = (e.end as usize) == n
                        && e.edits.typo_del == 0
                        && e.edits.typo_ins == 0
                        && (e.edits.typo_sub > 0 || e.edits.typo_swap > 0)
                        && reduces_syls;
                    if keep {
                        i += 1;
                    } else {
                        bucket_typo.swap_remove(i);
                    }
                }
            }
        }

        // F0：原拼音有强整词时不扩展邻键。极低频且模型未见的词保留原路径，
        // 但允许有整词语料支持的同音节数邻键词共同参与搜索。
        let check_whole = start == 0
            && cfg.typo_enabled()
            && (4..=16).contains(&n)
            && !lattice.input.crosses_soft_boundary(0, n)
            && lattice.input.clean.bytes().all(|b| b.is_ascii_lowercase())
            && dict.lookup_english_exact(&lattice.input.clean).is_none();
        let original = if check_whole {
            dict.lookup_phrase(&lattice.input.clean, 4)
        } else {
            Vec::new()
        };
        if check_whole && lattice.has_exact_full_cover && raw_input == lattice.input.clean {
            let legacy = n <= 14 && original.is_empty();
            let joint = n >= 6
                && cfg.lm_weight > 0.0
                && !(cfg.shuangpin.is_shuangpin() || cfg.shuangpin.is_yinxing())
                && userdb.lookup_phrase(raw_input).is_empty()
                && userdb.lookup_cell_phrase(raw_input).is_empty()
                && userdb.pins_for(raw_input).is_empty()
                && original.iter().all(|h| {
                    h.freq < 300 && lm.exact_log_count(h.word).is_none()
                });
            if legacy || joint {
                expand_whole_neighbor_substitutions(
                    lattice,
                    dict,
                    legacy,
                    joint.then_some((lm, cfg, userdb)),
                    &mut bucket_typo,
                );
            }
        }
        // 相邻换位仍要求没有原拼音整词。
        if check_whole && n <= 14 && original.is_empty() {
            let clean_bytes = lattice.input.clean.as_bytes();
            let min_swap_freq = if lattice.has_exact_full_cover {
                10_000
            } else {
                2_000
            };
            let mut swap_probe = clean_bytes.to_vec();
            for k in 0..(n - 1) {
                if swap_probe[k] == swap_probe[k + 1] {
                    continue;
                }
                swap_probe.swap(k, k + 1);
                if let Ok(pstr) = std::str::from_utf8(&swap_probe) {
                    let hits = dict.lookup_phrase(pstr, 3);
                    if !hits.is_empty() {
                        let seg_py = syl_tbl
                            .segment_min_syllables(pstr)
                            .map(|v| v.join("'"))
                            .unwrap_or_else(|| pstr.to_string());
                        for h in hits {
                            let wc = h.word.chars().count();
                            if (2..=5).contains(&wc) && h.freq >= min_swap_freq {
                                let mut edits = EditVector::default();
                                edits.add_kind(EdgeKind::TypoSwap);
                                bucket_typo.push(make_word_edge(
                                    0,
                                    n as u16,
                                    h.word.to_string(),
                                    seg_py.clone(),
                                    h.freq,
                                    EdgeKind::TypoSwap,
                                    edits,
                                    0.0,
                                    h.flags,
                                ));
                            }
                        }
                    }
                }
                swap_probe.swap(k, k + 1);
            }
        }

        // --- 通道 F：全串高频整词宽替换与双漏字快查（仅在非合法全拼且非正常打字进行态时触发，< 0.1ms） ---
        // 攻克：dengln->登录(u↔n中距手滑)、knyi->可以(e↔n)、weijn->文件(漏字+换位)、wenjn->文件、shjn->时间、bjng->北京、pgyo->朋友
        if start == 0
            && !lattice.has_exact_full_cover
            && clean_typing_tail_cut.is_none()
            && cfg.typo_enabled()
            && (4..=10).contains(&n)
            && !lattice.input.crosses_soft_boundary(0, n)
            && lattice.input.clean.bytes().all(|b| b.is_ascii_lowercase())
            && dict.lookup_english_exact(&lattice.input.clean).is_none()
        {
            let clean_bytes = lattice.input.clean.as_bytes();
            let is_strong = cfg.typo_level == tj_core::TypoLevel::Strong;

            // F1: 1-Char 宽键盘替换（dengln->denglu 登录、knyi->keyi 可以）
            let mut probe = clean_bytes.to_vec();
            for pos in 0..n {
                let saved = probe[pos];
                for cand_b in b'a'..=b'z' {
                    if cand_b == saved {
                        continue;
                    }
                    let dist = tj_core::keyboard::key_distance(saved, cand_b);
                    if !is_strong && dist > 2.85 {
                        continue;
                    }
                    probe[pos] = cand_b;
                    if let Ok(pstr) = std::str::from_utf8(&probe) {
                        let hits = dict.lookup_phrase(pstr, 2);
                        if !hits.is_empty() {
                            let min_freq = if dist <= 1.45 {
                                10_000
                            } else if dist <= 2.85 {
                                15_000
                            } else {
                                40_000
                            };
                            let extra_pen = if dist <= 1.45 {
                                0.0
                            } else if dist <= 2.85 {
                                0.65
                            } else {
                                1.5
                            };
                            let seg_py = syl_tbl
                                .segment_min_syllables(pstr)
                                .map(|v| v.join("'"))
                                .unwrap_or_else(|| pstr.to_string());
                            for h in hits {
                                let wc = h.word.chars().count();
                                if (2..=4).contains(&wc) && h.freq >= min_freq {
                                    let mut edits = EditVector::default();
                                    edits.add_kind(EdgeKind::TypoSub);
                                    bucket_typo.push(make_word_edge(
                                        0,
                                        n as u16,
                                        h.word.to_string(),
                                        seg_py.clone(),
                                        h.freq,
                                        EdgeKind::TypoSub,
                                        edits,
                                        extra_pen,
                                        h.flags,
                                    ));
                                }
                            }
                        }
                    }
                }
                probe[pos] = saved;
            }

            // F2: 高频 2 字整词双漏字 / 换位+双漏字（wenjn/weijn->文件、shjn->时间、bjng->北京、pgyo->朋友）
            if (4..=8).contains(&n) {
                let b0 = clean_bytes[0];
                let mut seen_jp2 = [false; 26];
                for pos in 1..n {
                    let b2 = clean_bytes[pos];
                    if !b2.is_ascii_lowercase() || matches!(b2, b'a' | b'e' | b'i' | b'o' | b'u' | b'v') {
                        continue;
                    }
                    let idx2 = (b2 - b'a') as usize;
                    if seen_jp2[idx2] {
                        continue;
                    }
                    seen_jp2[idx2] = true;
                    let jp2 = [b0, b2];
                    let jp_str = std::str::from_utf8(&jp2).unwrap_or("");
                    let min_f_subseq = if is_strong { 10_000 } else { 18_000 };
                    for h in dict.lookup_jianpin(jp_str, 32) {
                        if h.freq < min_f_subseq || h.word.chars().count() != 2 {
                            continue;
                        }
                        let target_clean: String = h
                            .pinyin
                            .bytes()
                            .filter(|c| c.is_ascii_lowercase())
                            .map(|c| c as char)
                            .collect();
                        let diff = target_clean.len().saturating_sub(n);
                        if !(2..=3).contains(&diff) || target_clean.as_bytes()[0] != b0 {
                            continue;
                        }
                        if diff == 3 && h.freq < (if is_strong { 30_000 } else { 50_000 }) {
                            continue;
                        }
                        let exact_subseq = is_ordered_subseq(clean_bytes, target_clean.as_bytes());
                        let swap_subseq = !exact_subseq
                            && diff == 2
                            && h.freq >= (if is_strong { 18_000 } else { 25_000 })
                            && is_subseq_after_one_swap(clean_bytes, target_clean.as_bytes());
                        if exact_subseq || swap_subseq {
                            let mut edits = EditVector::default();
                            edits.add_kind(EdgeKind::TypoDel);
                            let extra_pen = if diff == 3 {
                                1.4
                            } else if exact_subseq {
                                0.7
                            } else {
                                1.1
                            };
                            bucket_typo.push(make_word_edge(
                                0,
                                n as u16,
                                h.word.to_string(),
                                h.pinyin.to_string(),
                                h.freq,
                                EdgeKind::TypoDel,
                                edits,
                                extra_pen,
                                WordFlags::COMMON,
                            ));
                        }
                    }
                }
            }

            // F3: 前词纠错(0..n-1) + 末尾单声母 -> 3 字词典整词补全（如 chanpnm -> chanpin+m -> 产品名、wenjnm -> 文件名）
            // 若整串 0..n 已有单次拼写纠错全跨度词（如 quxiamg -> 取向），说明尾字母属于本音节韵尾，不做三字切分
            let has_full_1typo = bucket_typo.iter().any(|e| {
                e.start == 0
                    && e.end == n as u16
                    && e.edits.total_typos() == 1
                    && e.freq >= 1_000
            });
            let tail_b = clean_bytes[n - 1];
            if !has_full_1typo
                && (5..=10).contains(&n)
                && tail_b.is_ascii_lowercase()
                && !matches!(tail_b, b'a' | b'e' | b'i' | b'o' | b'u' | b'v')
            {
                let prefix_end = (n - 1) as u16;
                let mut seeds: Vec<(String, EditVector, u32)> = bucket_typo
                    .iter()
                    .filter(|e| {
                        e.start == 0
                            && e.end == prefix_end
                            && e.word_chars == 2
                            && e.freq >= 10_000
                            && e.edits.total_typos() == 1
                    })
                    .map(|e| (e.clean_pinyin.clone(), e.edits, e.freq))
                    .collect();
                // 若 0..n-1 是高频 2 字双漏字词（如 wenjn -> wenjian），也补充进 seed
                if seeds.is_empty() && n - 1 >= 4 {
                    let b0 = clean_bytes[0];
                    let sub_slice = &clean_bytes[..n - 1];
                    let mut seen_jp2 = [false; 26];
                    for &b2 in &sub_slice[1..] {
                        if !b2.is_ascii_lowercase() || matches!(b2, b'a' | b'e' | b'i' | b'o' | b'u' | b'v') {
                            continue;
                        }
                        let idx2 = (b2 - b'a') as usize;
                        if seen_jp2[idx2] {
                            continue;
                        }
                        seen_jp2[idx2] = true;
                        let jp2 = [b0, b2];
                        let jp_str = std::str::from_utf8(&jp2).unwrap_or("");
                        for h in dict.lookup_jianpin(jp_str, 24) {
                            if h.freq < 20_000 || h.word.chars().count() != 2 {
                                continue;
                            }
                            let tc: String = h
                                .pinyin
                                .bytes()
                                .filter(|c| c.is_ascii_lowercase())
                                .map(|c| c as char)
                                .collect();
                            let diff = tc.len().saturating_sub(sub_slice.len());
                            if (1..=2).contains(&diff)
                                && tc.as_bytes()[0] == b0
                                && is_ordered_subseq(sub_slice, tc.as_bytes())
                            {
                                let mut ev = EditVector::default();
                                ev.add_kind(EdgeKind::TypoDel);
                                seeds.push((tc, ev, h.freq));
                            }
                        }
                    }
                }
                seeds.sort_by(|a, b| b.2.cmp(&a.2));
                seeds.dedup_by(|a, b| a.0 == b.0);
                let mut f3_edges: Vec<WordEdge> = Vec::new();
                for (seed_py, seed_edits, _) in seeds.into_iter().take(2) {
                    let mut q = String::with_capacity(seed_py.len() + 1);
                    q.push_str(&seed_py);
                    q.push(tail_b as char);
                    for (h, full_key) in dict.lookup_phrase_prefix(&q, 4, 6) {
                        if h.word.chars().count() != 3 || h.freq < 500 {
                            continue;
                        }
                        let seg_py = syl_tbl
                            .segment_min_syllables(full_key)
                            .map(|v| v.join("'"))
                            .unwrap_or_else(|| full_key.to_string());
                        let mut ev = seed_edits;
                        ev.add_kind(EdgeKind::IncompleteTail);
                        f3_edges.push(make_word_edge(
                            0,
                            n as u16,
                            h.word.to_string(),
                            seg_py,
                            h.freq,
                            EdgeKind::IncompleteTail,
                            ev,
                            0.2,
                            h.flags,
                        ));
                    }
                }
                bucket_typo.extend(f3_edges);
            }
        }

        if start == 0
            && (6..=18).contains(&n)
            && cfg.typo_enabled()
            && cfg.shuangpin == tj_core::ShuangpinScheme::Full
            && !lattice.has_exact_full_cover
            && clean_typing_tail_cut.is_none()
            && raw_input == lattice.input.clean
            && raw_input.bytes().all(|b| b.is_ascii_lowercase())
            && dict.lookup_english_exact(raw_input).is_none()
            && userdb.lookup_phrase(raw_input).is_empty()
            && userdb.lookup_cell_phrase(raw_input).is_empty()
            && userdb.pins_for(raw_input).is_empty()
        {
            correction::recover(
                raw_input,
                dict,
                userdb,
                cfg.typo_level == tj_core::TypoLevel::Strong,
                &mut bucket_typo,
            );
        }

        let mut dedup: FxHashMap<(u16, String), WordEdge> = FxHashMap::default();
        for bucket in [
            bucket_exact,
            bucket_char,
            bucket_abbrev,
            bucket_other,
            bucket_typo,
        ] {
            for edge in bucket {
                let k = (edge.end, edge.word.clone());
                match dedup.get_mut(&k) {
                    Some(existing) => {
                        let new_e = edge.edits.total_edits();
                        let old_e = existing.edits.total_edits();
                        let new_pen = compute_edit_penalty(&edge.edits, cfg) + edge.extra_penalty;
                        let old_pen =
                            compute_edit_penalty(&existing.edits, cfg) + existing.extra_penalty;
                        let new_segs = edge.pinyin.matches('\'').count();
                        let old_segs = existing.pinyin.matches('\'').count();
                        if new_e < old_e
                            || (new_e == old_e && new_pen + 1e-6 < old_pen)
                            || (new_e == old_e
                                && (new_pen - old_pen).abs() <= 1e-6
                                && new_segs < old_segs)
                            || (new_e == old_e
                                && (new_pen - old_pen).abs() <= 1e-6
                                && new_segs == old_segs
                                && edge.freq > existing.freq)
                        {
                            *existing = edge;
                        }
                    }
                    None => {
                        dedup.insert(k, edge);
                    }
                }
            }
        }
        let mut merged: Vec<WordEdge> = dedup.into_values().collect();
        merged.sort_by(|a, b| {
            a.edits
                .total_edits()
                .cmp(&b.edits.total_edits())
                .then_with(|| b.freq.cmp(&a.freq))
                .then_with(|| a.word.cmp(&b.word))
        });
        graph[start] = merged;
    }

    if cfg.enable_mixed_english && cfg.shuangpin == tj_core::ShuangpinScheme::Full {
        terms::mixed(lattice, &exact_reachable, userdb, &mut graph);
    }
    if (11..=omission::MAX_INPUT).contains(&n)
        && cfg.typo_enabled()
        && cfg.shuangpin == tj_core::ShuangpinScheme::Full
        && clean_typing_tail_cut.is_none()
        && raw_input == lattice.input.clean
        && raw_input.bytes().all(|b| b.is_ascii_lowercase())
        && !(cfg.enable_u_mode && raw_input.starts_with('u'))
        && dict.lookup_english_exact(raw_input).is_none()
        && userdb.pins_for(raw_input).is_empty()
        && userdb.lookup_phrase(raw_input).is_empty()
        && userdb.lookup_cell_phrase(raw_input).is_empty()
    {
        omission::extend(lattice, &exact_reachable, dict, userdb, &mut graph);
    }

    if let Some(c) = cache.as_deref_mut() {
        c.last_raw.clear();
        c.last_raw.push_str(raw_input);
        c.last_clean.clear();
        c.last_clean.push_str(&lattice.input.clean);
        c.last_soft_boundaries.clear();
        c.last_soft_boundaries.extend_from_slice(&lattice.input.soft_boundaries);
        c.last_char_cap = char_cap;
        c.last_user_sig = cur_user_sig;
    }

    graph
}

#[allow(clippy::too_many_arguments)]
fn expand_exact_phrases<'a>(
    lattice: &'a SpellingLattice,
    dict: &TjDict,
    userdb: &UserDb,
    cfg: &EngineConfig,
    start: usize,
    cur: usize,
    depth: usize,
    has_vowel_split: bool,
    key_buf: &mut String,
    seg_buf: &mut SmallVec<[&'a str; 6]>,
    out: &mut Vec<WordEdge>,
) {
    if depth >= 6 || cur >= lattice.len() {
        return;
    }
    let syl_tbl = SyllableTable::global();
    for edge in &lattice.edges_from[cur] {
        if edge.kind != EdgeKind::Exact {
            continue;
        }
        // 剪除无撇号时的伪音节拆分（如 xi'ao 西奥 / bi'e 比额 / su'an 苏安 / di'an 迪安 / hu'o 湖哦）：
        // 发生无撇号合法长音节劈分时，仅保留极少数高频经典歧义词（freq >= 25_000，如 西安/方案/平安/企鹅/饥饿/长安），
        // 且绝不继续向 depth>=2 展开成 3-4 字怪词！
        let mut step_vowel_split = false;
        if let Some(&prev_syl) = seg_buf.last() {
            if !lattice.input.soft_boundaries[cur]
                && matches!(
                    edge.text.as_str(),
                    "a" | "o" | "e" | "an" | "ao" | "en" | "er" | "ou"
                )
            {
                let mut combined = [0u8; 12];
                let plen = prev_syl.len();
                let elen = edge.text.len();
                if plen + elen <= 6 {
                    combined[..plen].copy_from_slice(prev_syl.as_bytes());
                    combined[plen..plen + elen].copy_from_slice(edge.text.as_bytes());
                    if let Ok(comb_str) = std::str::from_utf8(&combined[..plen + elen]) {
                        if syl_tbl.is_normal_syllable(comb_str) {
                            if depth >= 2 || matches!(edge.text.as_str(), "o") {
                                continue;
                            }
                            step_vowel_split = true;
                        }
                    }
                }
            }
        }
        let now_vowel_split = has_vowel_split || step_vowel_split;
        let prev_len = key_buf.len();
        key_buf.push_str(&edge.text);
        seg_buf.push(&edge.text);

        let next_pos = edge.end as usize;
        let new_depth = depth + 1;

        if new_depth >= 2 {
            let has_explicit_split = lattice.input.crosses_soft_boundary(start, next_pos);
            let exact_cap = if has_explicit_split {
                cfg.exact_words_per_span.max(48)
            } else if start == 0 && next_pos == lattice.len() {
                cfg.exact_words_per_span.max(32)
            } else {
                cfg.exact_words_per_span
            };
            let mut hits = dict.lookup_phrase(key_buf, exact_cap);
            if let Some(term) = terms::chinese(key_buf, seg_buf) {
                if let Some(old) = hits.iter_mut().find(|h| h.word == term.word) {
                    old.freq = old.freq.max(term.freq);
                } else {
                    hits.push(term);
                }
            }
            // 句尾 -u / -uo 是合法全拼间的歧义。只有原读音没有常用整词时，
            // 才补充一个高频双音节词，并保留输入区间和手动分隔。
            if start > 0 && next_pos == lattice.len() && new_depth == 2
                && cfg.typo_enabled() && cfg.shuangpin == tj_core::ShuangpinScheme::Full
                && edge.text.ends_with('u') && !now_vowel_split
                && !lattice.input.soft_boundaries.iter().any(|&split| split)
                && !hits.iter().any(|h| h.freq >= 2_000)
            {
                let completed = format!("{}o", edge.text);
                if syl_tbl.is_normal_syllable(&completed) {
                    let key = format!("{key_buf}o");
                    if let Some(h) = dict.lookup_phrase(&key, 1).first() {
                        if h.freq >= 100_000 && h.word.chars().count() == 2
                            && !userdb.is_blocked(key_buf, h.word)
                            && dict.word_matches_syllables(h.word, &[seg_buf[0], &completed])
                        {
                            let mut edits = EditVector::default();
                            edits.add_kind(EdgeKind::IncompleteTail);
                            out.push(make_word_edge(start as u16, next_pos as u16,
                                h.word.to_owned(), format!("{}'{completed}", seg_buf[0]), h.freq,
                                EdgeKind::IncompleteTail, edits, 0.06, h.flags));
                        }
                    }
                }
            }
            if !hits.is_empty() {
                let seg_py = seg_buf.join("'");
                for h in &hits {
                    if h.word.chars().count() != new_depth {
                        continue;
                    }
                    // 显式撇号边界（如 ming'e / fan'gan / jin'an / dang'an）严格逐字校验音节归属，
                    // 阻止无撇号同串异切分词（民歌 / 方案 / 济南 / 单干）跨边界穿透！
                    if has_explicit_split && !dict.word_matches_syllables(h.word, seg_buf) {
                        continue;
                    }
                    // 无撇号硬劈合法单音节（如 xiao->xi'ao 西奥、bie->bi'e 比额、suan->su'an 苏安）：
                    // 只放行真正的高频双音节真词（freq >= 25_000，如 西安/方案/平安/企鹅/饥饿/长安）！
                    if now_vowel_split && h.freq < 25_000 {
                        continue;
                    }
                    out.push(make_word_edge(
                        start as u16,
                        next_pos as u16,
                        h.word.to_string(),
                        seg_py.clone(),
                        h.freq,
                        EdgeKind::Exact,
                        EditVector::default(),
                        if now_vowel_split { 2.0 } else { 0.0 },
                        h.flags,
                    ));
                }
            }
            let uhits = userdb.lookup_phrase(key_buf);
            let chits = userdb.lookup_cell_phrase(key_buf);
            if !uhits.is_empty() || !chits.is_empty() {
                let seg_py = seg_buf.join("'");
                for u in uhits {
                    if u.word.chars().count() != new_depth {
                        continue;
                    }
                    if has_explicit_split
                        && ((u.segmented_pinyin.contains('\'') && u.segmented_pinyin != seg_py)
                            || (!u.segmented_pinyin.contains('\'')
                                && !dict.word_matches_syllables(&u.word, seg_buf)))
                    {
                        continue;
                    }
                    // 罕用的系统同音词已经从原词条获得了个人加分。前两次选择时
                    // 不再复制成高频用户词，避免把词库频率从几百抬到两万以上。
                    // 自造词、反复选择、置顶和明确分音与原词不同的情况仍由原路径处理。
                    if u.count <= 2 && !now_vowel_split
                        && hits.iter().any(|h| h.word == u.word && h.freq < 2_000
                            && hits.iter().any(|r| r.syl_count == h.syl_count
                                && r.freq >= h.freq.saturating_mul(32).max(30_000)))
                        && (!has_explicit_split || dict.word_matches_syllables(&u.word, seg_buf))
                        && userdb.pin_slot(key_buf, &u.word).is_none()
                    {
                        continue;
                    }
                    out.push(make_word_edge(
                        start as u16,
                        next_pos as u16,
                        u.word.clone(),
                        seg_py.clone(),
                        15_000 + u.count.saturating_mul(5_000),
                        EdgeKind::Exact,
                        EditVector::default(),
                        0.0,
                        WordFlags::USER,
                    ));
                }
                for c in chits {
                    if c.word.chars().count() != new_depth {
                        continue;
                    }
                    if has_explicit_split
                        && ((c.segmented_pinyin.contains('\'') && c.segmented_pinyin != seg_py)
                            || (!c.segmented_pinyin.contains('\'')
                                && !dict.word_matches_syllables(&c.word, seg_buf)))
                    {
                        continue;
                    }
                    out.push(make_word_edge(
                        start as u16,
                        next_pos as u16,
                        c.word.clone(),
                        seg_py.clone(),
                        8_000 + c.count.saturating_mul(1_500),
                        EdgeKind::Exact,
                        EditVector::default(),
                        0.0,
                        WordFlags::COMMON,
                    ));
                }
            }
        }

        expand_exact_phrases(
            lattice,
            dict,
            userdb,
            cfg,
            start,
            next_pos,
            new_depth,
            now_vowel_split,
            key_buf,
            seg_buf,
            out,
        );

        seg_buf.pop();
        key_buf.truncate(prev_len);
    }
}

/// 保留原有高频词，只从同一简拼的长尾补入有强搭配证据的词。
/// 用连续两到三个前文字检查真实搭配，避免仅凭「的」「了」等单字带入无关候选。
fn retain_contextual_jianpin(hits: &mut Vec<tj_dict::JianpinHit<'_>>, cap: usize, lm: &GramLm, ctx: &str) {
    if hits.len() <= cap {
        return;
    }
    let mut joined = String::with_capacity(ctx.len() + 8);
    joined.push_str(ctx);
    let offset = ctx.len() - last_n_chars(ctx, 2).len();
    let mut best = f64::NEG_INFINITY;
    let mut extra = Vec::new();
    for (i, hit) in hits.iter().enumerate() {
        joined.truncate(ctx.len());
        joined.push_str(hit.word);
        if lm.exact_log_count(&joined).is_none()
            && (offset == 0 || lm.exact_log_count(&joined[offset..]).is_none())
        {
            continue;
        }
        let score = lm.query_collocation_with_freq(ctx, hit.word, hit.freq);
        best = best.max(score);
        if i >= cap {
            extra.push((score, *hit));
        }
    }
    // 仅补充搭配概率至少达到最强项一半的词，限制后续搜索与重排的开销。
    extra.retain(|(score, _)| *score >= best - std::f64::consts::LN_2);
    extra.sort_by(|a, b| b.0.total_cmp(&a.0));
    hits.truncate(cap);
    hits.extend(extra.into_iter().take(4).map(|(_, hit)| hit));
}

#[allow(clippy::too_many_arguments)]
fn expand_abbrev_and_mixed<'a>(
    lattice: &'a SpellingLattice,
    dict: &TjDict,
    jp_context: Option<(&GramLm, &str)>,
    userdb: &UserDb,
    cfg: &EngineConfig,
    start: usize,
    cur: usize,
    has_abbrev: bool,
    chosen: &mut SmallVec<[&'a LatticeEdge; 5]>,
    out: &mut Vec<WordEdge>,
) {
    let depth = chosen.len();
    let max_depth = if lattice.len() > 16 { 3 } else { 5 };
    if depth >= max_depth || cur >= lattice.len() {
        return;
    }

    let syl_tbl = SyllableTable::global();
    for edge in &lattice.edges_from[cur] {
        let is_ab = matches!(edge.kind, EdgeKind::Abbrev | EdgeKind::ZhChShAbbrev);
        let is_ex = edge.kind == EdgeKind::Exact;
        if !is_ab && !is_ex {
            continue;
        }
        // 严禁把完整合法单音节无撇号硬劈成「声母简拼 + 单韵母」（如 wo -> w'o 我哦、ta -> t'a 天啊、ge -> g'e 高额、ma -> m'a 美啊）
        // 以及严禁把带元音的翘舌声母 zh/ch/sh 硬劈成 z+h / c+h / s+h（如 shan -> s'h'an 随后案）！
        if let Some(prev) = chosen.last() {
            if !lattice.input.soft_boundaries[cur] {
                let pstart = prev.start as usize;
                let eend = edge.end as usize;
                let clean_b = lattice.input.clean.as_bytes();
                if eend <= clean_b.len()
                    && eend - pstart <= 6
                    && syl_tbl.is_normal_syllable(&lattice.input.clean[pstart..eend])
                {
                    continue;
                }
                if prev.kind == EdgeKind::Abbrev
                    && edge.kind == EdgeKind::Abbrev
                    && prev.end - prev.start == 1
                    && edge.end - edge.start == 1
                    && matches!(clean_b[pstart], b'z' | b'c' | b's')
                    && clean_b[cur] == b'h'
                    && eend < clean_b.len()
                    && matches!(clean_b[eend], b'a' | b'e' | b'i' | b'o' | b'u')
                {
                    continue;
                }
            }
        }

        chosen.push(edge);
        let now_has_abbrev = has_abbrev || is_ab;
        let next_pos = edge.end as usize;

        if chosen.len() >= 2 && now_has_abbrev {
            let mut initials = String::with_capacity(chosen.len());
            for e in chosen.iter() {
                if let Some(ch) = e.text.chars().next() {
                    initials.push(ch);
                }
            }
            // 混拼（含完整全拼音节，如 xi+g、bei+j、zhong+g）需扩大扫描上限至 160，
            // 避免被同声母不同韵母词（如 xiang'guan/xiao'guo）占满前 16 席导致西瓜/背景等漏召回！
            let has_exact_seg = chosen.iter().any(|e| e.kind == EdgeKind::Exact);
            let is_short_full_jp =
                !has_exact_seg && start == 0 && next_pos == lattice.len() && lattice.len() <= 5;
            // 3 字母句尾纯简拼（如 xuanzehxc 中的 hxc）放宽至完整 64 词桶，避免中高频词（如 候选词）被 24 上限截断。
            let is_tail_jp3 = !has_exact_seg
                && initials.len() == 3
                && next_pos == lattice.len()
                && !lattice.has_exact_full_cover;
            let span_cap = if is_tail_jp3 {
                64
            } else if is_short_full_jp {
                cfg.fuzzy_words_per_span.max(24)
            } else {
                cfg.fuzzy_words_per_span
            };
            let scan_limit = if has_exact_seg {
                160
            } else if is_tail_jp3 {
                64
            } else if is_short_full_jp {
                span_cap
            } else {
                (cfg.fuzzy_words_per_span * 2).max(24)
            };
            let (jp_hits, limit) = if let Some((lm, ctx)) = jp_context.filter(|_| is_short_full_jp) {
                let mut hits = dict.lookup_jianpin(&initials, tj_dict::CONTEXT_JIANPIN_LIMIT.max(span_cap));
                retain_contextual_jianpin(&mut hits, span_cap, lm, ctx);
                let limit = hits.len();
                (hits, limit)
            } else {
                // 新增的双声母长尾仅用于前文召回，保持混拼读取范围不变。
                let scan = if initials.len() == 2 { scan_limit.min(32) } else { scan_limit };
                (dict.lookup_jianpin(&initials, scan), span_cap)
            };
            let mut added_for_span = 0usize;
            for h in jp_hits {
                if added_for_span >= limit {
                    break;
                }
                if !matches_chosen_edges(chosen, h.pinyin) {
                    continue;
                }
                let mut edits = EditVector::default();
                for e in chosen.iter() {
                    edits.add_kind(e.kind);
                }
                out.push(make_word_edge(
                    start as u16,
                    next_pos as u16,
                    h.word.to_string(),
                    h.pinyin.to_string(),
                    h.freq,
                    if chosen.iter().all(|e| e.kind.is_abbrev()) {
                        EdgeKind::Abbrev
                    } else {
                        EdgeKind::ZhChShAbbrev
                    },
                    edits,
                    0.0,
                    WordFlags::COMMON,
                ));
                added_for_span += 1;
            }
            // 简拼索引只保存每组的高频词；命中不足 3 个时只展开首声母，
            // 查全拼词典找回 fsui → 粉碎、wshui → 午睡/我睡等被短索引漏掉的词。
            if added_for_span < 3
                && start == 0
                && next_pos == lattice.len()
                && chosen.len() == 2
                && chosen[0].kind.is_abbrev()
                && edge.kind == EdgeKind::Exact
                && lattice.has_initial_then_syllable()
            {
                recover_mixed_words(dict, chosen[0], edge, span_cap, out);
            }
            for (uw, upy, ucnt, uts) in userdb.lookup_jianpin_scored(&initials, 0) {
                if !matches_chosen_edges(chosen, upy) {
                    continue;
                }
                let mut edits = EditVector::default();
                for e in chosen.iter() {
                    edits.add_kind(e.kind);
                }
                let decay = UserDb::recency_decay(uts);
                let uf = ((240_000.0 + (ucnt as f64) * 150_000.0) * (0.35 + 0.65 * decay))
                    .clamp(25_000.0, 2_000_000.0) as u32;
                // 高频用户自造词在含精确音节的混拼（如 houxc->候选窗、shezye->设置页、shurb->输入板）下，
                // 温和减免部分简拼罚分，防止被冷门词或 2 字截断压到 #2/#3！
                let user_mixed_relief = if has_exact_seg && ucnt >= 2 {
                    -(((edits.abbrev as f64) * 1.4).min(3.2) * (0.4 + 0.6 * decay))
                } else {
                    0.0
                };
                out.push(make_word_edge(
                    start as u16,
                    next_pos as u16,
                    uw.to_string(),
                    upy.to_string(),
                    uf,
                    EdgeKind::Abbrev,
                    edits,
                    user_mixed_relief,
                    WordFlags::USER,
                ));
            }
            for (cw, cpy, ccnt, _) in userdb.lookup_cell_jianpin(&initials) {
                if !matches_chosen_edges(chosen, cpy) {
                    continue;
                }
                let mut edits = EditVector::default();
                for e in chosen.iter() {
                    edits.add_kind(e.kind);
                }
                let cf = (25_000 + ccnt.saturating_mul(1_200)).min(120_000);
                out.push(make_word_edge(
                    start as u16,
                    next_pos as u16,
                    cw.clone(),
                    cpy.clone(),
                    cf,
                    EdgeKind::Abbrev,
                    edits,
                    0.0,
                    WordFlags::COMMON,
                ));
            }
        }

        expand_abbrev_and_mixed(
            lattice,
            dict,
            jp_context,
            userdb,
            cfg,
            start,
            next_pos,
            now_has_abbrev,
            chosen,
            out,
        );
        chosen.pop();
    }
}

fn recover_mixed_words(
    dict: &TjDict,
    initial: &LatticeEdge,
    tail: &LatticeEdge,
    limit: usize,
    out: &mut Vec<WordEdge>,
) {
    let mut key = String::with_capacity(12);
    let mut hits = Vec::new();
    let valid_reading = |id, word: &str| {
        (0..dict.char_count(id)).any(|i| dict.lookup_char_at(id, i).is_some_and(|h| h.word == word))
    };
    for &first in SyllableTable::global().completions_for_prefix(&initial.text) {
        key.clear();
        key.push_str(first.as_str());
        key.push_str(&tail.text);
        let Some((begin, count)) = dict.phrase_span(&key) else { continue };
        for i in begin..begin + count.min(4) {
            let Some(h) = dict.phrase_entry_at(i) else { continue };
            // 全拼索引没有分隔符，必须排除 xin'gan 查到 xing'an 之类的错读。
            let Some((cut, _)) = h.word.char_indices().nth(1) else { continue };
            let (left, right) = h.word.split_at(cut);
            if h.syl_count != 2 || right.chars().count() != 1 {
                continue;
            }
            if valid_reading(first, left) && valid_reading(tail.syllable, right) {
                hits.push((h, first.as_str()));
            }
        }
    }
    hits.sort_by_key(|(h, _)| std::cmp::Reverse(h.freq));
    let mut edits = EditVector::default();
    edits.add_kind(initial.kind);
    for (h, first) in hits.into_iter().take(limit) {
        out.push(make_word_edge(
            initial.start,
            tail.end,
            h.word.to_owned(),
            format!("{first}'{}", tail.text),
            h.freq,
            EdgeKind::ZhChShAbbrev,
            edits,
            0.0,
            h.flags,
        ));
    }
}

fn matches_chosen_edges(chosen: &[&LatticeEdge], segmented_pinyin: &str) -> bool {
    let segs: SmallVec<[&str; 6]> = if segmented_pinyin.contains('\'') {
        segmented_pinyin.split('\'').collect()
    } else {
        match SyllableTable::global().segment_min_syllables(segmented_pinyin) {
            Some(v) => v.into_iter().collect(),
            None => return false,
        }
    };
    if segs.len() != chosen.len() {
        return false;
    }
    for (edge, &syl) in chosen.iter().zip(segs.iter()) {
        match edge.kind {
            EdgeKind::Exact => {
                if syl != edge.text {
                    return false;
                }
            }
            EdgeKind::ZhChShAbbrev | EdgeKind::Abbrev => {
                if !syl.starts_with(&edge.text) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// 局部纠错名额可能先被短音节用完（如 tao 的 ta 分支挤掉 tai）。
/// 只补一次邻键替换能命中整词的路径，保持原音节边界，不扩展局部拼接。
fn expand_whole_neighbor_substitutions(
    lattice: &SpellingLattice,
    dict: &TjDict,
    allow_frequency_fallback: bool,
    joint: Option<(&GramLm, &EngineConfig, &UserDb)>,
    out: &mut Vec<WordEdge>,
) {
    let table = SyllableTable::global();
    let mut input = lattice.input.clean.as_str();
    let Some(mut parts) = table.segment_min_syllables(input) else {
        return;
    };
    // 四音节固定词后接虚词时，仍按原边界恢复词干。尾音节交给词图独立解码。
    let continued = parts.len() == 5 && matches!(parts[4], "de" | "le" | "shi" | "ma" | "ba" | "ne");
    if continued {
        if joint.is_none() { return; }
        input = &input[..input.len() - parts.pop().unwrap().len()];
        if !dict.lookup_phrase(input, 4).is_empty()
            || joint.is_some_and(|(_, _, db)| !db.lookup_phrase(input).is_empty()
                || !db.lookup_cell_phrase(input).is_empty() || !db.pins_for(input).is_empty()) {
            return;
        }
    }
    if !(2..=4).contains(&parts.len()) {
        return;
    }
    let joint = joint.filter(|_| parts.len() >= 3);
    let mut probe = SmallVec::<[u8; 16]>::from_slice(input.as_bytes());
    let mut start = 0;
    for (index, part) in parts.iter().enumerate() {
        let end = start + part.len();
        for pos in start..end {
            let original = probe[pos];
            for &neighbor in tj_core::qwerty_neighbors(original) {
                probe[pos] = neighbor;
                let Ok(key) = std::str::from_utf8(&probe) else {
                    continue;
                };
                let replacement = &key[start..end];
                if !table.is_normal_syllable(replacement) {
                    continue;
                }
                // 短串或改声母容易误伤原句（如 ta'zhui -> ta'shui），沿用 F1
                // 的高频门槛。长一些的输入仅在音节内换元音时放宽至口语词频。
                let vowel_slip = input.len() >= 6
                    && pos > start
                    && b"aeiouv".contains(&original)
                    && b"aeiouv".contains(&neighbor);
                // 音节已入格不代表整词已入图，词频门槛和长度限制仍可能漏掉整词（如 taochou -> 太丑 f=902）。
                let missing_syllable = !lattice.edges_from[start]
                    .iter()
                    .any(|edge| edge.end as usize == end && edge.text == replacement);
                if joint.is_none() && !missing_syllable && !vowel_slip {
                    continue;
                }
                let min_freq = if vowel_slip { 800 } else { 10_000 };
                for hit in dict.lookup_phrase(key, 3) {
                    if hit.syl_count as usize != parts.len() {
                        continue;
                    }
                    let already_emitted = out
                        .iter()
                        .any(|e| e.end as usize == input.len() && e.word == hit.word);
                    if already_emitted {
                        continue;
                    }
                    if continued && hit.freq < 1_000 { continue; }
                    let by_frequency = !continued && allow_frequency_fallback
                        && (missing_syllable || vowel_slip)
                        && hit.freq >= min_freq;
                    if !by_frequency
                        && !joint.is_some_and(|(lm, cfg, db)| {
                            hit.word.chars().count() == parts.len()
                                && !out
                                    .iter()
                                    .any(|e| e.end as usize == input.len() && e.word == hit.word)
                                && !db.is_blocked(input, hit.word)
                                && scoring::supported_substitution(lm, cfg, hit.word, hit.freq)
                        })
                    {
                        continue;
                    }
                    let mut corrected = parts.clone();
                    corrected[index] = replacement;
                    let mut edits = EditVector::default();
                    edits.add_kind(EdgeKind::TypoSub);
                    out.push(make_word_edge(
                        0,
                        input.len() as u16,
                        hit.word.to_string(),
                        corrected.join("'"),
                        hit.freq,
                        EdgeKind::TypoSub,
                        edits,
                        0.0,
                        hit.flags,
                    ));
                }
            }
            probe[pos] = original;
        }
        start = end;
    }
}

#[allow(clippy::too_many_arguments)]
fn expand_typo_phrases<'a>(
    lattice: &'a SpellingLattice,
    dict: &TjDict,
    userdb: &UserDb,
    cfg: &EngineConfig,
    start: usize,
    cur: usize,
    depth: usize,
    non_exact_count: usize,
    acc_extra_pen: f64,
    key_buf: &mut String,
    seg_buf: &mut SmallVec<[&'a str; 4]>,
    edits: &mut EditVector,
    out: &mut Vec<WordEdge>,
) {
    if depth >= 4 || cur >= lattice.len() {
        return;
    }
    for edge in &lattice.edges_from[cur] {
        let is_non_exact = matches!(
            edge.kind,
            EdgeKind::Fuzzy
                | EdgeKind::TypoSwap
                | EdgeKind::TypoDel
                | EdgeKind::TypoSub
                | EdgeKind::TypoIns
                | EdgeKind::IncompleteTail
        );
        if edge.kind != EdgeKind::Exact && !is_non_exact {
            continue;
        }
        let next_non_exact = non_exact_count + usize::from(is_non_exact);
        if next_non_exact > 1 {
            continue;
        }

        let prev_len = key_buf.len();
        let prev_edits = *edits;
        key_buf.push_str(&edge.text);
        seg_buf.push(&edge.text);
        edits.add_kind(edge.kind);
        let next_extra = acc_extra_pen + edge.extra_penalty;
        let next_pos = edge.end as usize;
        let new_depth = depth + 1;

        if new_depth >= 2 && next_non_exact >= 1 {
            // 全拼下用户已显式敲入撇号分音（如 tao'chou'le）时，绝不跨撇号用邻键替换改写原词
            if cfg.shuangpin == tj_core::ShuangpinScheme::Full
                && edits.typo_sub > 0
                && lattice.input.crosses_soft_boundary(start, next_pos)
            {
                *edits = prev_edits;
                seg_buf.pop();
                key_buf.truncate(prev_len);
                continue;
            }
            let pure_fuzzy = edits.fuzzy > 0 && edits.total_typos() == 0;
            let edge_kind = if pure_fuzzy {
                EdgeKind::Fuzzy
            } else if is_non_exact {
                edge.kind
            } else if edits.typo_swap > 0 {
                EdgeKind::TypoSwap
            } else if edits.typo_del > 0 {
                EdgeKind::TypoDel
            } else if edits.typo_ins > 0 {
                EdgeKind::TypoIns
            } else {
                EdgeKind::TypoSub
            };
            let has_explicit_split = lattice.input.crosses_soft_boundary(start, next_pos);
            let min_freq = if pure_fuzzy { 300 } else { 1500 };
            let hits = dict.lookup_phrase(key_buf, cfg.fuzzy_words_per_span);
            let seg_py = seg_buf.join("'");
            for h in hits {
                if h.freq < min_freq || h.word.chars().count() != new_depth {
                    continue;
                }
                if has_explicit_split && !dict.word_matches_syllables(h.word, seg_buf) {
                    continue;
                }
                out.push(make_word_edge(
                    start as u16,
                    next_pos as u16,
                    h.word.to_string(),
                    seg_py.clone(),
                    h.freq,
                    edge_kind,
                    *edits,
                    next_extra,
                    h.flags,
                ));
            }
            // 同步查用户个人词库，让个人自造词也能享受模糊音与拼写纠错
            for uw in userdb.lookup_phrase(key_buf).iter().take(4) {
                if uw.word.chars().count() != new_depth {
                    continue;
                }
                out.push(make_word_edge(
                    start as u16,
                    next_pos as u16,
                    uw.word.clone(),
                    seg_py.clone(),
                    (uw.count.saturating_mul(2_000)).max(8_000),
                    edge_kind,
                    *edits,
                    next_extra,
                    WordFlags::USER,
                ));
            }
        }

        expand_typo_phrases(
            lattice,
            dict,
            userdb,
            cfg,
            start,
            next_pos,
            new_depth,
            next_non_exact,
            next_extra,
            key_buf,
            seg_buf,
            edits,
            out,
        );

        *edits = prev_edits;
        seg_buf.pop();
        key_buf.truncate(prev_len);
    }
}

/// 跨音节边界相邻字母换位词边（仅在非精确全拼覆盖下触发）：
/// 解决长句/多词短句中单音节 TypoSwap 救不了的跨界换位（如 jintianniaho -> 今天你好、
/// woxihuanmintgian -> 我喜欢明天、yongshuurfadazi -> 用输入法打字）。
fn expand_cross_syllable_swaps(
    lattice: &SpellingLattice,
    dict: &TjDict,
    userdb: &UserDb,
    start: usize,
    out: &mut Vec<WordEdge>,
) {
    let bytes = lattice.input.clean.as_bytes();
    let n = bytes.len();
    if start + 4 > n || !bytes[start].is_ascii_lowercase() {
        return;
    }
    let syl_tbl = SyllableTable::global();
    let max_end = (start + 12).min(n);
    let mut seen: FxHashSet<(usize, String)> = FxHashSet::default();
    let mut buf = [0u8; 12];

    for end in (start + 4)..=max_end {
        if !bytes[end - 1].is_ascii_lowercase() || lattice.input.crosses_soft_boundary(start, end) {
            break;
        }
        let len = end - start;
        let orig_slice = &lattice.input.clean[start..end];
        // 原切片若本身已经是合法 2~3 音节精确切分则跳过，只对非精确断链段做跨界换位
        if syl_tbl.segment_min_syllables(orig_slice).is_some() {
            continue;
        }
        buf[..len].copy_from_slice(&bytes[start..end]);
        for k in 0..(len - 1) {
            if buf[k] == buf[k + 1] {
                continue;
            }
            buf.swap(k, k + 1);
            if let Ok(swapped) = std::str::from_utf8(&buf[..len]) {
                if let Some(segs) = syl_tbl.segment_min_syllables(swapped) {
                    if (2..=3).contains(&segs.len()) {
                        let seg_py = segs.join("'");
                        let mut edits = EditVector::default();
                        edits.add_kind(EdgeKind::TypoSwap);
                        for h in dict.lookup_phrase(swapped, 4) {
                            if h.freq < 1500 || h.word.chars().count() != segs.len() {
                                continue;
                            }
                            if seen.insert((end, h.word.to_string())) {
                                out.push(make_word_edge(
                                    start as u16,
                                    end as u16,
                                    h.word.to_string(),
                                    seg_py.clone(),
                                    h.freq,
                                    EdgeKind::TypoSwap,
                                    edits,
                                    0.2,
                                    h.flags,
                                ));
                            }
                        }
                        for uw in userdb.lookup_phrase(swapped).iter().take(2) {
                            if uw.word.chars().count() != segs.len() {
                                continue;
                            }
                            if seen.insert((end, uw.word.clone())) {
                                out.push(make_word_edge(
                                    start as u16,
                                    end as u16,
                                    uw.word.clone(),
                                    seg_py.clone(),
                                    uw.count.saturating_mul(2_000).max(8_000),
                                    EdgeKind::TypoSwap,
                                    edits,
                                    0.2,
                                    WordFlags::USER,
                                ));
                            }
                        }
                    }
                }
            }
            buf.swap(k, k + 1);
        }
    }
}

/// 长句精确覆盖（n > 10）下的 LM 异常点局部纠错（Two-Pass）：
/// 仅当最优整句出现明显语言模型断崖或连续单字碎片时，对异常音节窗口生成高频合法替代（如 shou<->shuo、
/// zou<->zuo、mi<->ni、beijin->beijing、zong->zhong），轻量局部重解码并把高置信纠错句并入候选池。
/// 正常长句零开销早退，且不修改主 DecodeCache，严格保持逐键增量解码等价性。
fn recover_long_exact_lm_anomalies(
    clean: &str,
    dict: &TjDict,
    lm: &GramLm,
    userdb: &UserDb,
    cfg: &EngineConfig,
    context_before: &str,
    candidates: &mut Vec<Candidate>,
) {
    let n = clean.len();
    let Some(top) = candidates
        .iter()
        .find(|c| c.is_full_coverage(n) && c.evidence.edits.total_typos() == 0)
        .or_else(|| candidates.first().filter(|c| c.is_full_coverage(n)))
        .cloned()
    else {
        return;
    };
    let top_chars = top.text.chars().count().max(1);
    let avg_lm = top.evidence.lm_score / (top_chars as f64);
    // 严格仅在出现真实语言模型断崖、低频非成词片段或连续单字碎片时触发，
    // 确保正常流畅长句零开销跳过，不抬高常规长句 P95 延迟。
    let has_consecutive_singles = top.steps.windows(2).any(|w| {
        w[0].word.chars().count() == 1 && w[1].word.chars().count() == 1
    });
    let has_low_freq_word = top
        .steps
        .iter()
        .any(|s| s.word.chars().count() >= 2 && s.freq < 1_000);
    let has_severe_anomaly = avg_lm <= -5.5
        || (n > 10 && avg_lm <= -3.2 && has_low_freq_word)
        || (n > 10 && avg_lm <= -2.75 && has_consecutive_singles && top.steps.len() >= 3);
    if !has_severe_anomaly {
        return;
    }

    // 按最小音节切分建立完整音节表，供异常窗口定位及左右邻词典预检（避免无效重解码）。
    let syl_tbl = SyllableTable::global();
    let Some(all_syls) = syl_tbl.segment_min_syllables(clean) else {
        return;
    };
    let mut syl_bounds: SmallVec<[(usize, usize); 16]> = SmallVec::new();
    {
        let mut cur = 0usize;
        for s in &all_syls {
            syl_bounds.push((cur, cur + s.len()));
            cur += s.len();
        }
    }

    // 定位需要局部探测的音节索引（仅选低频步或单字碎片步覆盖的音节，最多 5 个）
    let mut probe_syl_indices: SmallVec<[usize; 6]> = SmallVec::new();
    for step in &top.steps {
        let s = step.start as usize;
        let e = step.end as usize;
        if s >= e || e > n {
            continue;
        }
        let is_frag = step.word.chars().count() == 1 || step.freq < 2_500;
        if is_frag {
            for (idx, &(bs, be)) in syl_bounds.iter().enumerate() {
                if bs >= s && be <= e && probe_syl_indices.len() < 5 && !probe_syl_indices.contains(&idx) {
                    probe_syl_indices.push(idx);
                }
            }
        }
    }
    if probe_syl_indices.is_empty() && avg_lm <= -5.5 {
        for idx in 0..syl_bounds.len().min(5) {
            probe_syl_indices.push(idx);
        }
    }
    if probe_syl_indices.is_empty() {
        return;
    }

    // 词典高频预检：仅当变异后的音节与其左/右相邻音节拼成 freq >= 30_000 的高频常用词时才触发重解码，
    // 兼顾召回（今天/不错/咖啡/谢谢/下午）与常规长句 0.0ms 级开销。
    let has_strong_local_word = |idx: usize, alt: &str| -> bool {
        let mut key = String::with_capacity(16);
        if idx > 0 {
            let (ls, le) = syl_bounds[idx - 1];
            key.clear();
            key.push_str(&clean[ls..le]);
            key.push_str(alt);
            if dict
                .lookup_phrase(&key, 1)
                .first()
                .is_some_and(|h| h.freq >= 30_000 && h.word.chars().count() == 2)
            {
                return true;
            }
        }
        if idx + 1 < syl_bounds.len() {
            let (rs, re) = syl_bounds[idx + 1];
            key.clear();
            key.push_str(alt);
            key.push_str(&clean[rs..re]);
            if dict
                .lookup_phrase(&key, 1)
                .first()
                .is_some_and(|h| h.freq >= 30_000 && h.word.chars().count() == 2)
            {
                return true;
            }
        }
        false
    };

    let mut probes: SmallVec<[(String, EdgeKind); 6]> = SmallVec::new();
    let push_probe = |probes: &mut SmallVec<[(String, EdgeKind); 6]>,
                      mutated: String,
                      kind: EdgeKind| {
        if probes.len() < 6 && mutated != clean && !probes.iter().any(|p| p.0 == mutated) {
            probes.push((mutated, kind));
        }
    };

    for &idx in &probe_syl_indices {
        let (s, e) = syl_bounds[idx];
        let syl = &clean[s..e];

        // 1. 高频声韵母换位：uo<->ou, mi<->ni, he<->hen
        let swapped_alt: Option<&str> = match syl {
            "shou" => Some("shuo"),
            "shuo" => Some("shou"),
            "zou" => Some("zuo"),
            "zuo" => Some("zou"),
            "dou" => Some("duo"),
            "duo" => Some("dou"),
            "gou" => Some("guo"),
            "guo" => Some("gou"),
            "hou" => Some("huo"),
            "huo" => Some("hou"),
            "lou" => Some("luo"),
            "luo" => Some("lou"),
            "mi" => Some("ni"),
            "ni" => Some("mi"),
            "he" => Some("hen"),
            "hen" => Some("he"),
            _ => None,
        };
        if let Some(alt) = swapped_alt {
            if avg_lm <= -5.5 || has_strong_local_word(idx, alt) {
                let mut mutated = String::with_capacity(n + 2);
                mutated.push_str(&clean[..s]);
                mutated.push_str(alt);
                mutated.push_str(&clean[e..]);
                let kind = if syl.len() == alt.len() {
                    if matches!(syl, "mi" | "ni") {
                        EdgeKind::TypoSub
                    } else {
                        EdgeKind::TypoSwap
                    }
                } else {
                    EdgeKind::TypoDel
                };
                push_probe(&mut probes, mutated, kind);
            }
        }

        // 2. 漏字母恢复（TypoDel）：平翘舌/前后鼻音 + 韵母单键漏打（如 cu->cuo, tan->tian, xi->xia）
        // 严禁改写单字母韵母/语气词（如 句末 a->ai 防止「你是什么课啊」被误纠成「你是什么可爱」）。
        if (2..=4).contains(&syl.len()) {
            let mut cand = String::with_capacity(6);
            for pos in 1..=syl.len() {
                for &ins in b"aeiougnh" {
                    cand.clear();
                    cand.push_str(&syl[..pos]);
                    cand.push(ins as char);
                    cand.push_str(&syl[pos..]);
                    if syl_tbl.is_normal_syllable(&cand) && has_strong_local_word(idx, &cand) {
                        let mut mutated = String::with_capacity(n + 1);
                        mutated.push_str(&clean[..s]);
                        mutated.push_str(&cand);
                        mutated.push_str(&clean[e..]);
                        push_probe(&mut probes, mutated, EdgeKind::TypoDel);
                    }
                }
            }
        }

        // 3. 多按冗余元音删键恢复（TypoIns）：如 kai->ka（咖啡）、xiei->xie（谢谢）
        if syl.len() >= 3 {
            let sb = syl.as_bytes();
            let mut cand = String::with_capacity(6);
            for k in 1..sb.len() {
                if !matches!(sb[k], b'a' | b'e' | b'i' | b'o' | b'u') {
                    continue;
                }
                cand.clear();
                cand.push_str(&syl[..k]);
                cand.push_str(&syl[k + 1..]);
                if syl_tbl.is_normal_syllable(&cand) && has_strong_local_word(idx, &cand) {
                    let mut mutated = String::with_capacity(n);
                    mutated.push_str(&clean[..s]);
                    mutated.push_str(&cand);
                    mutated.push_str(&clean[e..]);
                    push_probe(&mut probes, mutated, EdgeKind::TypoIns);
                }
            }
        }
    }

    // 4. 极差短精确覆盖句（如 xieixie 切成了 xi+ei+xie）尝试删除内部单个冗余元音字母，命中高频整词即探测
    if avg_lm <= -5.5 && n <= 12 && probes.is_empty() {
        let cb = clean.as_bytes();
        let mut mutated = String::with_capacity(n);
        for k in 1..n.saturating_sub(1) {
            if !matches!(cb[k], b'a' | b'e' | b'i' | b'o' | b'u') {
                continue;
            }
            mutated.clear();
            mutated.push_str(&clean[..k]);
            mutated.push_str(&clean[k + 1..]);
            if dict
                .lookup_phrase(&mutated, 1)
                .first()
                .is_some_and(|h| h.freq >= 15_000)
            {
                push_probe(&mut probes, mutated.clone(), EdgeKind::TypoIns);
            }
        }
    }

    if probes.is_empty() {
        return;
    }

    // 使用关闭 typo 的轻量配置进行局部重解码，避免递归放大开销
    let mut probe_cfg = cfg.clone();
    probe_cfg.enable_smart_typo = false;
    probe_cfg.beam_width = cfg.beam_width.min(20);
    probe_cfg.long_input_beam_width = cfg.long_input_beam_width.min(24);

    let top_score = top.intrinsic_score();
    let mut best_recovered: Option<Candidate> = None;

    for (mutated, kind) in probes {
        let res = SentenceDecoder::decode(&mutated, context_before, dict, lm, userdb, &probe_cfg);
        let Some(mut cand) = res
            .candidates
            .into_iter()
            .find(|c| c.is_full_coverage(mutated.len()) && c.evidence.edits.total_typos() == 0)
        else {
            continue;
        };
        if cand.text == top.text || candidates.iter().any(|c| c.text == cand.text) {
            continue;
        }
        // 附加单次纠错代价并映射坐标回原串长度 n
        let pen = match kind {
            EdgeKind::TypoSwap => cfg.typo_swap_penalty,
            EdgeKind::TypoDel => cfg.typo_del_penalty,
            EdgeKind::TypoIns => cfg.typo_ins_penalty,
            _ => cfg.typo_sub_penalty,
        };
        cand.evidence.edits.add_kind(kind);
        cand.evidence.edit_penalty -= pen;
        cand.start = 0;
        cand.end = n as u16;
        // 仅当纠错后的整句在扣除单次纠错惩罚后仍大幅领先原句（且 LM 显著更流畅）才采纳
        let strong_gain = (cand.evidence.lm_score > top.evidence.lm_score + 4.5
            && cand.intrinsic_score() > top_score + 1.5)
            || (cand.steps.len() < top.steps.len()
                && has_consecutive_singles
                && cand.steps.iter().all(|s| s.freq >= 10_000)
                && cand.evidence.lm_score > top.evidence.lm_score + 1.5
                && cand.intrinsic_score() > top_score + 0.5);
        if strong_gain {
            let take = best_recovered
                .as_ref()
                .map_or(true, |prev| cand.intrinsic_score() > prev.intrinsic_score());
            if take {
                best_recovered = Some(cand);
            }
        }
    }

    if let Some(rec) = best_recovered {
        let insert_pos = candidates
            .iter()
            .position(|c| c.intrinsic_score() < rec.intrinsic_score())
            .unwrap_or(candidates.len());
        candidates.insert(insert_pos, rec);
    }
}

#[inline]
fn compute_edit_penalty(e: &EditVector, cfg: &EngineConfig) -> f64 {
    (e.abbrev as f64) * cfg.abbrev_penalty
        + (e.zh_ch_sh_abbrev as f64) * cfg.zh_ch_sh_abbrev_penalty
        + (e.incomplete_tail as f64) * cfg.incomplete_tail_penalty
        + (e.fuzzy as f64) * cfg.fuzzy_penalty
        + (e.typo_sub as f64) * cfg.typo_sub_penalty
        + (e.typo_swap as f64) * cfg.typo_swap_penalty
        + (e.typo_del as f64) * cfg.typo_del_penalty
        + (e.typo_ins as f64) * cfg.typo_ins_penalty
}

fn append_prefix_candidates(
    edges_from_zero: &[WordEdge],
    lattice: &SpellingLattice,
    lm: &GramLm,
    cfg: &EngineConfig,
    top_score: f64,
    out: &mut Vec<Candidate>,
) {
    let input_len = lattice.len();
    if input_len <= 1 {
        return;
    }
    // 严格要求前缀词必须零编辑精确匹配完整前端音节（绝不让 zh/ch/sh 简拼假词「之后/才会/生活」污染前缀！），
    // 且终点之后必须是合法音节起点或末尾未完成声母前缀（使 mingtiant/mulandangh 可正常露出「明天/木兰」前缀词）
    let top_text = out.first().map(|c| c.text.as_str()).unwrap_or("");
    let syl_tbl = SyllableTable::global();
    // 若全覆盖中已存在零错 3+ 字单步整词（如 womend->我们的、tamend->他们的、naixind->耐心地、jintiant->今天他）
    // 或非连敲重复尾键的高共现高频 2 步零错 3+ 字短语（如 guanyuw->关于我，但排除 womenn 连敲去重），
    // 保持全覆盖整词/短语优先，前缀词仅按常规锚点紧随其后；否则允许「高频 2+ 字精确词 + 末尾单声母」按真实路径代价与全覆盖公平竞争。
    let clean_bytes = lattice.input.clean.as_bytes();
    let is_dup_tail = input_len >= 2 && clean_bytes[input_len - 1] == clean_bytes[input_len - 2];
    let has_clean_3plus_word = out.iter().any(|c| {
        c.is_full_coverage(input_len)
            && c.text.chars().count() >= 3
            && c.evidence.edits.total_typos() == 0
            && c.evidence.edits.fuzzy == 0
            && c.source != CandidateSource::English
            && (c.steps.len() == 1
                || (!is_dup_tail
                    && c.steps.len() == 2
                    && c.evidence.lm_score > -9.5
                    && c.steps.iter().all(|s| s.freq >= 10_000)))
    });
    let mut prefixes: Vec<&WordEdge> = edges_from_zero
        .iter()
        .filter(|e| {
            let end = e.end as usize;
            if end >= input_len
                || e.edits.total_edits() != 0
                || e.word_chars < 2
            {
                return false;
            }
            let next_is_exact = lattice.edges_from[end]
                .iter()
                .any(|ne| ne.kind == EdgeKind::Exact);
            let rest_is_clean_tail = input_len - end <= 2
                && !syl_tbl
                    .completions_for_prefix(&lattice.input.clean[end..input_len])
                    .is_empty();
            if !next_is_exact && !rest_is_clean_tail {
                return false;
            }
            // 若该前缀把紧随其后的元音或韵尾(a/o/e/n/g)从完整音节里劈开（如 woyao -> 我呀+o、dangh -> 但+g），默认拒绝；
            // 例外：末尾恰好只剩 1 个声母 'g' 且前段 [0..n-1] 为高频 2+ 字精确词（如 women+g/tamen+g/renmen+g/shijian+g/
            // fangjian+g/xihuan+g/wenjian+g），放行其作为打字进行态前缀按真实路径代价参与竞争（正常高频 -ng 词如
            // changjiang/beijing/xiajiang/renxing 凭借零尾代价仍稳居 #1）。
            if !lattice.input.soft_boundaries[end] && end < input_len {
                let next_ch = lattice.input.clean.as_bytes()[end];
                if matches!(next_ch, b'a' | b'o' | b'e' | b'n' | b'g') {
                    let is_tail_g_high_freq = end + 1 == input_len
                        && next_ch == b'g'
                        && e.word_chars >= 2
                        && e.freq >= 20_000;
                    if !is_tail_g_high_freq {
                        if let Some(last_syl) = e.pinyin.rsplit('\'').next() {
                            let plen = last_syl.len();
                            if plen > 0 && plen < 6 {
                                let mut comb = [0u8; 8];
                                comb[..plen].copy_from_slice(last_syl.as_bytes());
                                comb[plen] = next_ch;
                                if let Ok(cs) = std::str::from_utf8(&comb[..plen + 1]) {
                                    if syl_tbl.is_normal_syllable(cs) {
                                        return false;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let is_top_prefix = top_text.starts_with(e.word.as_str());
            if input_len >= 8 && !is_top_prefix && e.freq < 15_000 {
                return false;
            }
            true
        })
        .collect();
    prefixes.sort_by(|a, b| {
        b.end
            .cmp(&a.end)
            .then_with(|| b.freq.cmp(&a.freq))
            .then_with(|| a.word.cmp(&b.word))
    });

    // 短词（2 音节如 shiyan/nihao）所有全覆盖同音词优先于前缀词；
    // 3+ 音节词/长句（如 nihaoya/chifanle/zaijianla）前缀锚点只参考具备语料共现的精确词（score >= top - 18），
    // 绝不被零共现机械凑字废词（如 吃反了 lm=-45）拖垮，确保「你好/吃饭/再见」稳露首屏方便逐段定稿！
    let min_clean_full = out
        .iter()
        .filter(|c| {
            c.is_full_coverage(input_len)
                && c.evidence.edits.is_clean()
                && (input_len < 7 || c.intrinsic_score() >= top_score - 12.5)
        })
        .map(|c| c.intrinsic_score())
        .reduce(f64::min)
        .or_else(|| {
            // 无精确全拼覆盖时（如 guoyih -> 过一会），优先对齐零错全覆盖候选最低内禀分，
            // 绝不拿尚未被排序器降权的错拼词（如 过瘾）当锚点导致前缀词反超零错整词！
            out.iter()
                .filter(|c| {
                    c.is_full_coverage(input_len)
                        && c.evidence.edits.total_typos() == 0
                        && c.source != CandidateSource::English
                        && c.intrinsic_score() >= top_score - 12.5
                })
                .map(|c| c.intrinsic_score())
                .reduce(f64::min)
        })
        .unwrap_or(top_score);
    let anchor = if input_len >= 10 {
        top_score - 15.0
    } else {
        min_clean_full - 2.0
    };

    let tail_ch = lattice.input.clean.as_bytes()[input_len - 1];
    let tail_is_consonant = !matches!(tail_ch, b'a' | b'e' | b'i' | b'o' | b'u' | b'v');
    let max_prefix = if input_len >= 16 { 6 } else { 10 };
    let mut seen = FxHashSet::default();
    let mut added = 0usize;
    for e in prefixes {
        if added >= max_prefix {
            break;
        }
        if !seen.insert(e.word.as_str()) {
            continue;
        }
        let mut ev = PathEvidence::default();
        let is_high_conf_tail_prefix = !has_clean_3plus_word
            && e.kind != EdgeKind::English
            && tail_is_consonant
            && (e.end as usize) + 1 == input_len
            && e.word_chars >= 2
            && e.freq >= 20_000;
        if is_high_conf_tail_prefix {
            // 与单步全覆盖词完全同标尺计算真实路径分，并施加末尾单声母未完成代价(-1.95)：
            // 路径代价层级：精确全拼(0) < 高频单尾声母前缀(-1.95) < 邻键错拼纠错(-4.60 及加倍)。
            let mut raw_lm = lm.transition_score_with_freq("", &e.word, PositionRole::Single, e.freq);
            if e.flags.contains(WordFlags::USER) {
                raw_lm = raw_lm.max(-2.8 * (e.word_chars.max(1) as f64) - 0.3);
            }
            let log_p_lex = ((e.freq as f64 + 1.0).ln() - cfg.lex_log_norm).clamp(-14.0, 0.0);
            ev.lm_score = cfg.lm_weight * raw_lm;
            ev.lex_score = cfg.lex_weight * log_p_lex;
            ev.structure_score = -cfg.segment_penalty
                - cfg.syllable_penalty * (e.word_chars.max(1) as f64)
                + cfg.multi_char_word_bonus * (e.word_chars.saturating_sub(1) as f64);
            ev.edit_penalty = -2.35;
        } else {
            ev.lex_score = anchor - (input_len - e.end as usize) as f64 * 0.5
                + (e.freq as f64 + 1.0).ln() * 0.15;
        }
        ev.edits = e.edits;
        let mut steps = SmallVec::new();
        steps.push(PathStep {
            start: e.start,
            end: e.end,
            pinyin: e.pinyin.clone(),
            word: e.word.clone(),
            kind: e.kind,
            freq: e.freq,
        });
        out.push(Candidate {
            text: e.word.clone(),
            start: 0,
            end: e.end,
            steps,
            source: CandidateSource::PrefixPhrase,
            flags: e.flags,
            evidence: ev,
            comment: None,
        });
        added += 1;
    }
}

fn append_single_char_channel(
    lattice: &SpellingLattice,
    dict: &TjDict,
    userdb: &UserDb,
    top_score: f64,
    out: &mut Vec<Candidate>,
) {
    let n = lattice.len();
    let mut exact_single_edge: Option<&LatticeEdge> = None;
    let mut first_exact_edge: Option<&LatticeEdge> = None;
    for e in &lattice.edges_from[0] {
        if e.kind == EdgeKind::Exact {
            if (e.end as usize) == n {
                exact_single_edge = Some(e);
                break;
            }
            if first_exact_edge.is_none() || e.end > first_exact_edge.unwrap().end {
                first_exact_edge = Some(e);
            }
        }
    }

    let Some(edge) = exact_single_edge.or(first_exact_edge) else {
        // 情况 A：整个输入就是 1~4 字母未完成单音节前缀（如 s/w/d/zh/ch/sh/do/be/we/don/cho/bia）：
        // 补足所有以此为前缀的合法音节高频常用单字（最多 120 个）
        if n <= 4 && !lattice.has_exact_full_cover {
            let syl_tbl = SyllableTable::global();
            if !syl_tbl.completions_for_prefix(&lattice.input.clean).is_empty() {
                append_prefix_syllable_chars(
                    &lattice.input.clean,
                    n,
                    dict,
                    top_score,
                    out,
                    120,
                    false,
                    false,
                );
                return;
            }
        }
        // 情况 B：多拼音且首段为声母简拼（如 hs / nh / wt / bjtq / zhs 等，位置 0 无完整音节）：
        // 参考微信输入法，在全覆盖简拼词组滑完之后，无缝追加首声母的 100 个常用单字（end = 首声母字节长度），
        // 选中任意首字即逐段定稿并自动继续解码剩余拼音！
        if n >= 2 {
            // 优先尊重 Top-1 第一步的切分边界（如 zhs -> zh(2) 或 z(1)，hs -> h(1)）
            let first_len = out
                .first()
                .and_then(|c| c.steps.first())
                .map(|s| s.end as usize)
                .filter(|&e| e >= 1 && e < n && e <= 2)
                .unwrap_or_else(|| {
                    if n > 2
                        && !lattice.input.crosses_soft_boundary(0, 2)
                        && matches!(&lattice.input.clean[..2], "zh" | "ch" | "sh")
                    {
                        2
                    } else {
                        1
                    }
                });
            let first_prefix = &lattice.input.clean[..first_len];
            let abbrev_char_limit = if n >= 16 {
                18
            } else if n >= 9 {
                30
            } else {
                100
            };
            append_prefix_syllable_chars(
                first_prefix,
                first_len,
                dict,
                top_score,
                out,
                abbrev_char_limit,
                true,
                false,
            );
        }
        return;
    };

    let is_full = (edge.end as usize) == n;
    // 短词（<=8 字母）与单音节保持丰富单字流 + 动态分页；中等/长句自动收敛首音节单字数量，保持候选窗清爽聚焦
    let limit = if is_full {
        400
    } else if n >= 16 {
        18
    } else if n >= 9 {
        36
    } else {
        100
    };
    // 完整音节按词典顺序收集两级常用字，词频从高到低。
    // 多音节的首字候选仍以一级字为主，短输入保留深页字。
    let learned_words: FxHashSet<String> = userdb
        .lookup_phrase(&edge.text)
        .into_iter()
        .map(|entry| entry.word.to_string())
        .collect();
    let mut chars = Vec::new();
    let mut learned_rare = Vec::new();
    let mut rare_tail = Vec::new();
    for (ci, ch) in dict.lookup_chars(edge.syllable, limit).into_iter().enumerate() {
        if has_ext_bg(ch.word) {
            continue;
        }
        let eligible = if is_full {
            ch.word.chars().all(tj_core::is_common_han)
        } else {
            ch.word.chars().all(tj_core::is_core_han)
        };
        if eligible && (ci == 0 || ch.freq >= 50) {
            chars.push(ch);
        } else if learned_words.contains(ch.word) {
            learned_rare.push(ch);
        } else if !is_full && !eligible && n <= 8 {
            rare_tail.push(ch);
        }
    }

    let mut existing: FxHashSet<String> = out.iter().map(|c| c.text.clone()).collect();
    let mut append = |out: &mut Vec<Candidate>, ch: tj_dict::CharHit<'_>, score, flags| {
        if !existing.insert(ch.word.to_string()) {
            return;
        }
        out.push(Candidate {
            text: ch.word.to_string(),
            start: 0,
            end: edge.end,
            steps: smallvec::smallvec![PathStep {
                start: 0,
                end: edge.end,
                pinyin: edge.text.clone(),
                word: ch.word.to_string(),
                kind: EdgeKind::Exact,
                freq: ch.freq,
            }],
            source: CandidateSource::SingleChar,
            flags,
            evidence: PathEvidence {
                lex_score: score,
                ..Default::default()
            },
            comment: None,
        });
    };

    // 已参与搜索的单字保留上文和个人学习分，按词频补齐未进入 Beam 的同音字。
    let lowest_single_score = |items: &[Candidate]| {
        items
            .iter()
            .filter(|c| c.is_full_coverage(n) && c.source == CandidateSource::SingleChar)
            .map(|c| c.score())
            .fold(top_score, f64::min)
    };
    let base = if is_full {
        lowest_single_score(out) - 1.5
    } else {
        top_score - 30.0
    };
    for (rank, ch) in chars.into_iter().chain(rare_tail).enumerate() {
        append(out, ch, base - rank as f64 * 0.05, ch.flags);
    }

    // 学过的生僻字（如 㨧）不享受 USER 加权，也不占用触发补全的名额。
    let need_completions = is_full && n <= 3 && out.len() < 36;
    if !learned_rare.is_empty() {
        let base = if is_full {
            lowest_single_score(out) - 18.0
        } else {
            top_score - 55.0
        };
        for (rank, ch) in learned_rare.into_iter().enumerate() {
            append(out, ch, base - rank as f64 * 0.05, WordFlags::COMMON);
        }
    }

    // 生僻字也属于精确读音，补全最后追加并按当前最低分向下排。
    if is_full && n == 1 {
        append_prefix_syllable_chars(&lattice.input.clean, n, dict, top_score, out, 120, false, false);
    } else if need_completions {
        append_prefix_syllable_chars(&lattice.input.clean, n, dict, top_score, out, 60, false, true);
    }
}

/// 收集所有以 `prefix` 为严格前缀的合法音节的高频常用单字（过滤扩展 B-G 不可渲染生僻字、按词频去重排序），
/// 紧随现有候选之后追加；当 `as_partial_first_char == true` 时用于多拼音首声母单字瀑布流（排在所有词组/前缀词之后）。
fn append_prefix_syllable_chars(
    prefix: &str,
    char_end: usize,
    dict: &TjDict,
    top_score: f64,
    out: &mut Vec<Candidate>,
    max_add: usize,
    as_partial_first_char: bool,
    common_only: bool,
) {
    let syl_tbl = SyllableTable::global();
    let comps = syl_tbl.completions_for_prefix(prefix);
    if comps.is_empty() {
        return;
    }
    let mut existing: FxHashSet<String> = out.iter().map(|c| c.text.clone()).collect();
    let min_existing_score = if as_partial_first_char {
        top_score - 28.0
    } else {
        out.iter()
            .filter(|c| c.is_full_coverage(char_end))
            .map(|c| c.score())
            .fold(top_score, f64::min)
    };

    let per_syl = if comps.len() <= 4 { 40 } else { 18 };
    let mut pool: FxHashMap<String, (String, u32, WordFlags, bool)> = FxHashMap::default();
    for &sid in comps {
        for ch in dict.lookup_chars(sid, per_syl) {
            if ch
                .word
                .chars()
                .any(|c| (0x20000..=0x3FFFF).contains(&(c as u32)))
            {
                continue;
            }
            let is_core = ch.word.chars().all(tj_core::is_core_han);
            // 完整音节的扩展补全只用 GB2312 常用字，避免 䒏/鬙/螚 这类生僻字污染 en/sen/nen 候选；
            // 未完成前缀（sh/cho/e 等）保留深页生僻尾巴，满足长列表滚动需求。
            if common_only && !ch.word.chars().all(tj_core::is_common_han) {
                continue;
            }
            // 多音节首声母瀑布流只收 GB2312 一级常用字，杜绝生僻字占首屏；
            // 单音节整串前缀补全（如 a/de/le/guo）仍把一级字排在最前，但保留其余可渲染字作深页滚动候选。
            if as_partial_first_char && !is_core {
                continue;
            }
            if existing.contains(ch.word) {
                continue;
            }
            match pool.get_mut(ch.word) {
                Some(entry) => {
                    if ch.freq > entry.1 {
                        entry.0 = sid.as_str().to_string();
                        entry.1 = ch.freq;
                        entry.2 = ch.flags;
                        entry.3 = is_core;
                    }
                }
                None => {
                    pool.insert(
                        ch.word.to_string(),
                        (sid.as_str().to_string(), ch.freq, ch.flags, is_core),
                    );
                }
            }
        }
    }
    let mut sorted: Vec<(String, String, u32, WordFlags, bool)> = pool
        .into_iter()
        .map(|(w, (py, f, fl, core))| (w, py, f, fl, core))
        .collect();
    sorted.sort_by(|a, b| {
        b.4.cmp(&a.4)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    sorted.truncate(max_add);

    for (rank, (word, py, freq, flags, _)) in sorted.into_iter().enumerate() {
        if !existing.insert(word.clone()) {
            continue;
        }
        let mut ev = PathEvidence::default();
        ev.lex_score = min_existing_score - 2.0 - (rank as f64) * 0.05;
        let mut steps = SmallVec::new();
        steps.push(PathStep {
            start: 0,
            end: char_end as u16,
            pinyin: py,
            word: word.clone(),
            kind: if char_end == 2 && matches!(prefix, "zh" | "ch" | "sh") {
                EdgeKind::ZhChShAbbrev
            } else {
                EdgeKind::Abbrev
            },
            freq,
        });
        out.push(Candidate {
            text: word,
            start: 0,
            end: char_end as u16,
            steps,
            source: CandidateSource::SingleChar,
            flags,
            evidence: ev,
            comment: None,
        });
    }
}

/// 常见 2~4 字母技术大写缩写兜底表：
/// 解决词典缺少缩写（如 db -> DB）、被展开成长全称（usb -> Universal Serial Bus）
/// 或因撞车合法弱拼音切分（api -> a'pi）被踹出首屏的问题。
fn builtin_tech_acronym(clean: &str) -> Option<(&'static str, u32)> {
    match clean {
        "api" => Some(("API", 120_000)),
        "usb" => Some(("USB", 120_000)),
        "db" => Some(("DB", 80_000)),
        "sdk" => Some(("SDK", 100_000)),
        "ui" => Some(("UI", 120_000)),
        "ux" => Some(("UX", 70_000)),
        "cli" => Some(("CLI", 80_000)),
        "gui" => Some(("GUI", 80_000)),
        "ide" => Some(("IDE", 80_000)),
        "url" => Some(("URL", 110_000)),
        "uri" => Some(("URI", 60_000)),
        "sql" => Some(("SQL", 110_000)),
        "gpu" => Some(("GPU", 110_000)),
        "cpu" => Some(("CPU", 110_000)),
        "ram" => Some(("RAM", 70_000)),
        "ssd" => Some(("SSD", 90_000)),
        "vpn" => Some(("VPN", 100_000)),
        "ssh" => Some(("SSH", 90_000)),
        "dns" => Some(("DNS", 90_000)),
        "tcp" => Some(("TCP", 80_000)),
        "udp" => Some(("UDP", 80_000)),
        "tls" => Some(("TLS", 70_000)),
        "ssl" => Some(("SSL", 70_000)),
        "jwt" => Some(("JWT", 70_000)),
        "rpc" => Some(("RPC", 70_000)),
        "llm" => Some(("LLM", 90_000)),
        "rag" => Some(("RAG", 70_000)),
        "mcp" => Some(("MCP", 80_000)),
        "ocr" => Some(("OCR", 80_000)),
        "asr" => Some(("ASR", 70_000)),
        "tts" => Some(("TTS", 70_000)),
        "fps" => Some(("FPS", 90_000)),
        "dpi" => Some(("DPI", 80_000)),
        "pdf" => Some(("PDF", 120_000)),
        "gif" => Some(("GIF", 100_000)),
        "png" => Some(("PNG", 100_000)),
        "jpg" => Some(("JPG", 100_000)),
        "svg" => Some(("SVG", 90_000)),
        "csv" => Some(("CSV", 90_000)),
        "xml" => Some(("XML", 90_000)),
        "exe" => Some(("EXE", 90_000)),
        "dll" => Some(("DLL", 90_000)),
        "apk" => Some(("APK", 90_000)),
        "zip" => Some(("ZIP", 90_000)),
        "ios" => Some(("iOS", 110_000)),
        "http" => Some(("HTTP", 110_000)),
        "html" => Some(("HTML", 110_000)),
        "json" => Some(("JSON", 110_000)),
        "yaml" => Some(("YAML", 90_000)),
        "grpc" => Some(("gRPC", 80_000)),
        "wasm" => Some(("WASM", 80_000)),
        "onnx" => Some(("ONNX", 80_000)),
        _ => None,
    }
}

fn append_english_candidates(
    clean: &str,
    raw_no_apos: &str,
    dict: &TjDict,
    top_score: f64,
    out: &mut Vec<Candidate>,
) {
    let n = clean.len();
    let starts_with_upper = raw_no_apos
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_uppercase());
    let has_any_upper = raw_no_apos.bytes().any(|b| b.is_ascii_uppercase());

    // 若用户以大写字母开头输入（如 OpenAI / AI / Wotrix / MyApp / Hello / Bzhan）：
    // 检查 Viterbi 是否已拼出「大写英文 + 合法中文词」的混输整句（如 AI写代码、OpenAI怎么用）；
    // 若没有，则优先以用户原大小写或词典精准混输词（如 B站/U盘）作为一等首选，绝不强凑垃圾中文！
    let has_upper_mixed_sentence = starts_with_upper
        && out.iter().any(|c| {
            c.is_full_coverage(n)
                && c.steps.len() >= 2
                && c.steps[0].kind == EdgeKind::English
                && c.steps[1..]
                    .iter()
                    .all(|s| s.kind == EdgeKind::Exact && s.word.chars().all(|ch| !ch.is_ascii()))
                && c.evidence.edits.total_typos() == 0
                && c.evidence.edits.abbrev == 0
        });

    if starts_with_upper {
        let mut upper_hits: Vec<(String, u32, bool)> = Vec::new();
        // 1) 若命中中英混输精确词（如 Bzhan -> B站、Upan -> U盘、Cyuyan -> C语言、Agu -> A股），放进前排
        if let Some(exact) = dict.lookup_english_exact(clean) {
            if exact.display.chars().any(|c| !c.is_ascii()) {
                upper_hits.push((exact.display.to_string(), exact.freq, true));
            }
        }
        // 2) 永远保留用户亲手敲出的原大小写字面串（Wotrix / ChatGPT / OpenAI / Hello / AI）
        if !upper_hits.iter().any(|h| h.0 == raw_no_apos) {
            upper_hits.push((raw_no_apos.to_string(), 300_000, !has_upper_mixed_sentence));
        }
        // 3) 若未构成「大写英文+中文」整句，补充最多 2 个高频英文前缀补全（如 Anthro -> Anthropic、DeepSe -> DeepSeek）
        if !has_upper_mixed_sentence && n >= 3 {
            for p in dict.lookup_english_prefix(clean, 4) {
                if p.display.is_ascii()
                    && !upper_hits.iter().any(|h| h.0.eq_ignore_ascii_case(p.display))
                    && (p.freq >= 5_000 || p.lower.len() <= n + 5)
                {
                    upper_hits.push((p.display.to_string(), p.freq, false));
                    if upper_hits.len() >= 3 {
                        break;
                    }
                }
            }
        }

        // 清理纯由大写英文强凑出的非混输中文碎片，保持候选栏清爽
        if !has_upper_mixed_sentence {
            out.retain(|c| {
                c.source == CandidateSource::English
                    || (c.is_full_coverage(n)
                        && c.steps.len() >= 2
                        && c.steps[0].kind == EdgeKind::English)
            });
        }

        for (idx, (display, freq, promote_top1)) in upper_hits.into_iter().enumerate() {
            // 若 Viterbi 已产生同名低分混拼项（如 B+站），移除旧项并以一等晋升分数重新注入！
            if promote_top1 {
                out.retain(|c| c.text != display);
            } else if out.iter().any(|c| c.text == display) {
                continue;
            }
            let mut ev = PathEvidence::default();
            ev.lex_score = if promote_top1 {
                top_score + 5.0 - idx as f64 * 0.5
            } else {
                top_score + (if has_upper_mixed_sentence { -0.8 } else { 3.5 }) - idx as f64 * 0.5
            };
            let mut steps = SmallVec::new();
            steps.push(PathStep {
                start: 0,
                end: n as u16,
                pinyin: display.clone(),
                word: display.clone(),
                kind: EdgeKind::English,
                freq,
            });
            out.push(Candidate {
                text: display,
                start: 0,
                end: n as u16,
                steps,
                source: CandidateSource::English,
                flags: WordFlags::ENGLISH,
                evidence: ev,
                comment: None,
            });
        }
        return;
    }

    // 句中含大写字母（如 woyongRust / kanOpenAI）：保留完整原串作备选，同时让 Viterbi 混输句（我用Rust）稳居 #1！
    if has_any_upper {
        if !out.iter().any(|c| c.text == raw_no_apos) {
            let mut ev = PathEvidence::default();
            ev.lex_score = top_score - 2.5;
            let mut steps = SmallVec::new();
            steps.push(PathStep {
                start: 0,
                end: n as u16,
                pinyin: raw_no_apos.to_string(),
                word: raw_no_apos.to_string(),
                kind: EdgeKind::English,
                freq: 1000,
            });
            out.push(Candidate {
                text: raw_no_apos.to_string(),
                start: 0,
                end: n as u16,
                steps,
                source: CandidateSource::English,
                flags: WordFlags::ENGLISH,
                evidence: ev,
                comment: None,
            });
        }
        return;
    }

    let top_cn = out.iter().find(|c| {
        c.is_full_coverage(n)
            && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
    });

    let is_valid_py = SyllableTable::global().segment_min_syllables(clean).is_some();
    // 输入是否以合法拼音音节/声母起头（shurf→shu、beijimg→bei 为中文意图；
    // gogle / pyhton / dockre 不是拼音起头，应允许英文纠错通道介入）。
    let starts_pinyin_like = (1..=6).any(|end| {
        end <= clean.len() && SyllableTable::global().is_normal_syllable(&clean[..end])
    }) || (clean.as_bytes().first().is_some_and(|b| {
        b.is_ascii_lowercase() && !matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'v')
    }) && clean.len() > 1
        && SyllableTable::global().segment_min_syllables(&clean[1..]).is_some());
    let jp_top_freq = dict
        .lookup_jianpin(clean, 1)
        .first()
        .map(|h| h.freq)
        .unwrap_or(0);
    let has_strong_jianpin = jp_top_freq >= 15_000;

    let exact_en = dict.lookup_english_exact(clean);
    let strong_ascii_exact_en = n >= 4
        && exact_en
            .is_some_and(|e| e.display.is_ascii() && e.freq >= 30_000);

    // 精确判断当前中文 Top-1 是否真的是「高置信中文意图」：
    // - 含 English 步骤的混拼（如 Git+湖、Java+三朝日）不视为纯中文意图；
    // - 单个干净纯中文词典词（如 华为 / 小米 / 百度 / 和 / 么 / 安 / 满）=> true
    // - 零错拼的单步纯中文词典混拼/简拼整词（如 meish->没事、bangw->帮我、chongq->重庆、sd->是的）=> true
    // - 有真实语料共现的干净纯中文词组/短句（如 women / nihao / dajia）=> true
    // - 孤立单字零共现硬拼（如 openai -> 哦+喷+爱、opena -> 哦+喷+啊）或多步零共现硬凑（如 emoji -> 恶魔+及 lm=-19.57）=> false!
    let has_top3_high_freq_mixed_cn = out
        .iter()
        .filter(|c| {
            c.is_full_coverage(n)
                && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
                && !c.steps.iter().any(|s| s.kind == EdgeKind::English)
        })
        .take(3)
        .any(|c| {
            c.steps.len() == 1
                && c.evidence.edits.total_typos() == 0
                && c.steps[0].freq >= 5_000
        });

    let top_cn_is_genuine = match top_cn {
        None => false,
        Some(c) => {
            let has_english_step = c.steps.iter().any(|s| s.kind == EdgeKind::English);
            if has_english_step {
                false
            } else {
                let first_freq = c.steps.first().map(|s| s.freq).unwrap_or(0);
                if c.evidence.edits.is_clean() {
                    if c.steps.len() == 1 {
                        true
                    } else {
                        let total_chars = c.text.chars().count().max(1) as f64;
                        let avg_lm = c.evidence.lm_score / total_chars;
                        let all_single_chars = c.steps.iter().all(|s| s.word.chars().count() == 1);
                        let zero_colloc = avg_lm <= -6.2;
                        let forced_multi_vs_high_en = strong_ascii_exact_en && avg_lm <= -5.8;
                        !(all_single_chars && zero_colloc) && !forced_multi_vs_high_en
                    }
                } else {
                    (c.steps.len() == 1
                        && c.evidence.edits.total_typos() == 0
                        && first_freq >= 1_500)
                        || has_top3_high_freq_mixed_cn
                        || (has_strong_jianpin && c.evidence.edits.total_typos() == 0)
                        || (c.steps.len() == 2
                            && c.evidence.edits.total_typos() == 0
                            && c.evidence.edits.incomplete_tail == 0
                            && (c.evidence.lm_score / (c.text.chars().count().max(1) as f64)) > -4.2
                            && c.steps.iter().all(|s| s.freq >= 3_000))
                        || (c.steps.len() == 1
                            && c.evidence.edits.total_edits() <= 1
                            && first_freq >= 100_000)
                }
            }
        }
    };

    // (display, freq, is_exact, is_fuzzy_correction, is_prefix_top)
    let mut hits: Vec<(String, u32, bool, bool, bool)> = Vec::new();
    let tech_acronym = builtin_tech_acronym(clean);
    if let Some((acro, acro_freq)) = tech_acronym {
        hits.push((acro.to_string(), acro_freq, true, false, false));
    }
    if let Some(exact) = exact_en {
        let is_cn_en_mix = exact.display.chars().any(|c| !c.is_ascii());
        let has_upper = exact.display.chars().any(|c| c.is_ascii_uppercase());
        // 中文意图明确时（如 dans->但是、beij->北京、women->我们），严格过滤冷门/低频外语精确词，
        // 仅放行中英混输词（B站/U盘）或真正高频常见英文（如 bug/sql/api/ok/AI/App），避免正常打中文混进杂词！
        let allow_exact = if !top_cn_is_genuine {
            true
        } else if is_cn_en_mix {
            true
        } else if is_valid_py {
            // 合法全拼（如 ai/he/me/man/can）：仅放行极高频或显式品牌大写英文词
            exact.freq >= 30_000 || (has_upper && exact.freq >= 5_000)
        } else {
            // 非合法全拼但命中强中文半拼/简拼（如 dans->但是、bug->不过、sql->失去了）：
            // - 2~3 字母常见精确英文词（bug/sql/ok/app/api/pdf/git）放行 1 个；
            // - 4+ 字母半拼严控门槛，排除法语/冷门词（如 dans），只放行真正高频或品牌大写英文词！
            if n <= 3 {
                exact.freq >= 500 || (has_upper && exact.freq >= 3_000)
            } else {
                exact.freq >= 10_000 || (has_upper && exact.freq >= 2_000)
            }
        };
        if allow_exact && !hits.iter().any(|h| h.0.eq_ignore_ascii_case(exact.display)) {
            // 若命中了大写技术缩写兜底（如 usb -> USB），主词典全称（Universal Serial Bus）降为次要备选
            let keep_as_exact = tech_acronym.is_none() || exact.display.len() <= n + 4;
            hits.push((exact.display.to_string(), exact.freq, keep_as_exact, false, false));
        }
    }
    let mut prefix_hits = Vec::new();
    // 中文意图明确时，严禁注入任何英文前缀联想（彻底消灭 dans/beij/shij/pengy 等中文输入刷出一堆英文前缀！）
    if clean.len() >= 3 && !top_cn_is_genuine {
        for p in dict.lookup_english_prefix(clean, 24) {
            if !hits.iter().any(|h| h.0.eq_ignore_ascii_case(p.display)) {
                prefix_hits.push((p.display.to_string(), p.freq, p.lower.len()));
            }
        }
        // 按「词频对数 - 额外长度惩罚」综合排序：既保证高词频品牌词置顶，也让 thanks(+1)/thankful(+3) 排在 thankfulness(+7) 前面！
        prefix_hits.sort_by(|a, b| {
            let ea = a.2.saturating_sub(n) as f64;
            let eb = b.2.saturating_sub(n) as f64;
            let sa = (a.1 as f64 + 10.0).ln() - ea * 1.45;
            let sb = (b.1 as f64 + 10.0).ln() - eb * 1.45;
            sb.partial_cmp(&sa)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.2.cmp(&b.2))
        });
    }

    // 检查中文是否已给出单步 1-Edit 合法中文词（如 beijimg->北京、quxiamg->取向），避免被英文前缀/纠错劫持
    let top_cn_is_single_word_typo = starts_pinyin_like
        && top_cn.is_some_and(|c| {
            c.steps.len() == 1
                && c.evidence.edits.total_edits() <= 1
                && c.steps[0].freq >= 2_000
        });

    // 高置信英文前缀一等通道：
    // 用户正在打英文词中途（如 deepsee->DeepSeek、anthrop->Anthropic、opena->OpenAI、pytho->Python、
    // githu->GitHub、docke->Docker、googl->Google、windo->Windows、typescri->TypeScript、playwri->Playwright），
    // 只要精确英文未命中、无真实中文意图、且前缀命中高质量纯英文词（n >= 4），直接将最优英文前缀晋升 #1！
    // 同时跳过 1-Edit 英文纠错（防 googl 错纠成 gogol、windo 错纠成 wino）！
    let has_strong_en_prefix = exact_en.is_none()
        && !top_cn_is_genuine
        && !top_cn_is_single_word_typo
        && n >= 4
        && prefix_hits.first().is_some_and(|(disp, freq, full_len)| {
            disp.is_ascii()
                && (!is_valid_py || *freq >= 200_000)
                && (*freq >= 10_000 || (*full_len <= n + 4 && *freq >= 500))
        });

    if has_strong_en_prefix {
        // 最多给 2 个最匹配的高置信前缀（保持清爽，不刷屏）
        for (i, (disp, freq, _)) in prefix_hits.into_iter().take(2).enumerate() {
            hits.push((disp, freq, false, false, i == 0));
        }
        // 附上当前未打完的原英文串作为备选（方便直接回车/选字上屏），绝不强凑伪中文！
        if !hits.iter().any(|h| h.0.eq_ignore_ascii_case(clean)) {
            hits.push((clean.to_string(), 100, false, false, false));
        }
    } else if !top_cn_is_genuine && !top_cn_is_single_word_typo {
        // 非中文意图但未走强前缀通道（例如已命中精确英文词如 thank/docker/python，或 3 字母前缀如 pyt/git）：
        // 若已命中精确纯英文词，按词频优先补最多 3 个常用派生/关联英文词（如 thank -> thanks / thankful / thankless）；
        // 否则（短前缀）克制补最多 1 个高频合理长度的英文前缀。
        if exact_en.is_some() && !is_valid_py {
            for (disp, freq, _full_len) in prefix_hits
                .into_iter()
                .filter(|(disp, freq, full_len)| {
                    disp.is_ascii() && *freq >= 200 && *full_len <= n + 8
                })
                .take(3)
            {
                hits.push((disp, freq, false, false, false));
            }
        } else {
            for (disp, freq, _full_len) in prefix_hits
                .into_iter()
                .filter(|(_, freq, full_len)| *freq >= 5_000 && *full_len <= n + 6)
                .take(1)
            {
                hits.push((disp, freq, false, false, false));
            }
        }
    }

    // 代码/CLI 双段英文复合标识识别（放在强英文前缀之后，防止 javascrip 被错拆成 java+scrip 压掉 JavaScript）：
    // 非合法拼音且无真实纯中文意图、无强英文前缀时，若整串恰好由两个非拼音词典英文词无缝拼接而成
    // （如 usestate=use+state、cargotest=cargo+test、gitpush=git+push），
    // 直接将原串作为精确英文推出，由过滤层规则 A 彻底清掉「uses他特 / Cargo特殊提 / Git朴实」等碎片混搭。
    if hits.is_empty()
        && exact_en.is_none()
        && tech_acronym.is_none()
        && !has_strong_en_prefix
        && !is_valid_py
        && !top_cn_is_genuine
        && !top_cn_is_single_word_typo
        && n >= 6
    {
        let syl_tbl = SyllableTable::global();
        let compound_display = (3..=n - 3).find_map(|split| {
            let left = &clean[..split];
            let right = &clean[split..];
            if syl_tbl.segment_min_syllables(left).is_some()
                || syl_tbl.segment_min_syllables(right).is_some()
            {
                return None;
            }
            let l = dict
                .lookup_english_exact(left)
                .filter(|e| e.display.is_ascii() && e.freq >= 500)?;
            let r = dict
                .lookup_english_exact(right)
                .filter(|e| e.display.is_ascii() && e.freq >= 500)?;
            Some(format!("{}{}", l.display, r.display))
        });
        if let Some(disp) = compound_display {
            hits.push((disp.clone(), 10_000, true, false, false));
            if disp != clean {
                hits.push((clean.to_string(), 100, false, false, false));
            }
        }
    }

    // 英文词头 + 技术后缀。后缀即使能读成拼音（如 data），
    // 也不能仅凭低频短语或拆字就把完整标识符挤出候选。
    if hits.is_empty() && exact_en.is_none() && !is_valid_py && n >= 6
        && top_cn.is_some_and(|c| {
            let Some(first) = c.steps.first() else { return false };
            let split = first.end as usize;
            first.kind == EdgeKind::English && split >= 3
                && first.word.eq_ignore_ascii_case(&clean[..split])
                && matches!(&clean[split..], "fmt" | "runtime" | "data" | "config" | "utils" | "tools" | "sdk" | "cli")
                && c.steps[1..].iter().all(|s| s.kind != EdgeKind::Exact || s.freq < 5000 || s.word.chars().count() == 1)
                && c.evidence.personal_delta <= 0.0
        })
    {
        hits.push((clean.to_owned(), 10_000, true, false, false));
    }

    // 英文 1-Edit Damerau-Levenshtein 纠错通道（< 0.1ms）：
    // 仅在精确英文未命中 且 无高置信英文前缀匹配 且 非真实中文意图时触发（如 orcal->Oracle、pyhton->Python、gihub->GitHub、dockre->Docker）
    // 同时避免高共现高频中文混拼/1-typo 词组（如 shurf -> 输入法 lm=-6.55 lex=-4.42）被英文 1-Edit 纠错（surf）劫持！
    let top_cn_is_high_colloc = starts_pinyin_like
        && top_cn.is_some_and(|c| {
            !c.steps.iter().any(|s| s.kind == EdgeKind::English)
                && c.steps.len() <= 2
                && c.evidence.edits.total_typos() <= 1
                && c.evidence.edit_penalty >= -7.0
                && c.evidence.lm_score >= -12.5
                && c.evidence.lex_score > -5.5
        });
    // 打字中途保护：若前 n-1 字符是高频中文词（如 women -> 我们）且末尾是单字母汉语声母（如 woment / womenm），
    // 且中文已能零错覆盖全串（如 我们太 / 我们谈 / 我们吗），绝不让英文 1-Edit 删尾声母把中文输入劫持成英文词（women）！
    let is_cn_phrase_plus_tail_initial = n >= 4
        && clean
            .as_bytes()
            .last()
            .is_some_and(|&b| matches!(b, b'b'..=b'd' | b'f'..=b'h' | b'j'..=b'n' | b'p'..=b't' | b'w'..=b'z'))
        && top_cn.is_some_and(|c| {
            !c.steps.iter().any(|s| s.kind == EdgeKind::English)
                && c.evidence.edits.total_typos() == 0
        })
        && dict
            .lookup_phrase(&clean[..n - 1], 1)
            .first()
            .is_some_and(|h| h.freq >= 10_000);
    // 若中文侧前排已有零错单步中文词（如 bgang -> 宝钢、带上下文 shurf -> 输入法），
    // 绝不进入英文 1-Edit 纠错劫持中文混拼！
    let top_cn_is_clean_single_cn = top_cn.is_some_and(|c| {
        c.steps.len() == 1
            && c.evidence.edits.total_typos() == 0
            && !c.steps[0].word.is_ascii()
    }) || out
        .iter()
        .filter(|c| {
            c.is_full_coverage(n)
                && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
        })
        .take(3)
        .any(|c| {
            c.steps.len() == 1
                && c.evidence.edits.total_typos() == 0
                && !c.steps[0].word.is_ascii()
                && c.steps[0].freq >= 1_500
        });
    let mut fuzzy_promoted = false;
    if hits.is_empty()
        && exact_en.is_none()
        && tech_acronym.is_none()
        && !has_strong_en_prefix
        && !is_valid_py
        && !top_cn_is_genuine
        && !top_cn_is_clean_single_cn
        && !top_cn_is_single_word_typo
        && !top_cn_is_high_colloc
        && !is_cn_phrase_plus_tail_initial
        && (4..=16).contains(&n)
    {
        let fuzzy_hits = lookup_english_fuzzy(clean, dict);
        if !fuzzy_hits.is_empty() {
            fuzzy_promoted = true;
            // 仅当 1-edit 英文纠错命中高频常见英文词（freq >= 10_000）、
            // 首字母大写品牌专名词（如 Chrome freq=5097，freq >= 3_000）
            // 或明显的连敲重复字母删键（如 thann -> than）时才置于 #1；
            // 若仅命中低频冷门小写词（如 cyime -> chime），优先保留用户原样精确输入（cyime）在 #1，纠错词退居 #2！
            let is_dup_del = fuzzy_hits[0].0.len() + 1 == clean.len()
                && clean.as_bytes().windows(2).enumerate().any(|(i, w)| {
                    w[0] == w[1]
                        && clean[..i].eq_ignore_ascii_case(&fuzzy_hits[0].0[..i])
                        && clean[i + 1..].eq_ignore_ascii_case(&fuzzy_hits[0].0[i..])
                });
            let has_brand_upper = fuzzy_hits[0]
                .0
                .bytes()
                .any(|b| b.is_ascii_uppercase());
            let top_fuzzy_strong = fuzzy_hits[0].1 >= 10_000
                || (has_brand_upper && fuzzy_hits[0].1 >= 3_000)
                || is_dup_del;
            if !top_fuzzy_strong {
                hits.push((clean.to_string(), 100, true, false, false));
            }
            for (disp, freq) in fuzzy_hits {
                if !hits.iter().any(|h| h.0.eq_ignore_ascii_case(&disp)) {
                    hits.push((disp, freq, top_fuzzy_strong, true, false));
                }
            }
            if top_fuzzy_strong && !hits.iter().any(|h| h.0.eq_ignore_ascii_case(clean)) {
                hits.push((clean.to_string(), 100, false, false, false));
            }
        }
    }

    // 终极防乱码兜底：若输入非合法拼音、无高置信中文意图、无精确/前缀/纠错英文命中，
    // 且现有中文候选全是多步硬凑低共现垃圾句（如 deepseex / tjdict / myfuncx / foobarbaz），
    // 直接把原英文串作为 #1 字面英文推出，触发英文净场清掉所有胡拼中文垃圾！
    // 注意：绝不影响 steps.len() == 1 的词典长简拼（jjfjj/brysj/bzdwsm/jjsjj）与低编辑真词！
    let top_cn_is_multi_step_garbage = top_cn.is_some_and(|c| {
        let total_chars = c.text.chars().count().max(1) as f64;
        let avg_lm = c.evidence.lm_score / total_chars;
        let abbrevs = c.evidence.edits.abbrev + c.evidence.edits.zh_ch_sh_abbrev;
        (c.steps.len() >= 3 && c.evidence.edits.total_edits() >= 1 && avg_lm <= -5.8)
            || (c.steps.len() >= 3 && abbrevs >= 4 && avg_lm <= -2.0)
            || (c.steps.len() >= 2 && c.evidence.edits.total_edits() >= 3 && avg_lm <= -5.2)
            || (c.steps.len() >= 2 && c.evidence.edits.total_typos() >= 1 && abbrevs >= 2)
            || (c.steps.len() >= 2
                && !clean.starts_with('u')
                && !c.steps.iter().any(|s| s.kind == EdgeKind::English)
                && abbrevs >= 1
                && c.evidence.edits.incomplete_tail >= 1
                && avg_lm <= -3.4)
            || (c.steps.len() >= 2 && abbrevs >= 4 && avg_lm <= -4.8)
    });
    let top_cn_is_mixed_cn_en = out
        .iter()
        .filter(|c| {
            c.is_full_coverage(n)
                && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
        })
        .take(3)
        .any(|c| {
            let abbrevs = c.evidence.edits.abbrev + c.evidence.edits.zh_ch_sh_abbrev;
            c.steps.len() >= 2
                && c.evidence.edits.total_typos() == 0
                && c.evidence.edit_penalty > -9.5
                && c.steps.iter().any(|s| s.kind == EdgeKind::English)
                && c.steps.iter().any(|s| {
                    s.kind != EdgeKind::English && s.word.chars().any(|ch| !ch.is_ascii())
                })
                && (c.steps.len() == 2 || abbrevs == 0)
        });
    // 若前排全覆盖纯中文候选中已存在零错拼高共现的 1~2 步合法中文短句
    // （如 zuohlm->做好了吗、xiewlm->写完了吗、kanwlm->看完了吗、xiablm->下班了吗），
    // 或存在显著个人词库学习且非低共现的零错路径，绝不允许将其误判为英文乱码并清空中文候选！
    let has_coherent_cn_phrase = out
        .iter()
        .filter(|c| {
            c.is_full_coverage(n)
                && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
                && !c.steps.iter().any(|s| s.kind == EdgeKind::English)
        })
        .take(5)
        .any(|c| {
            let total_chars = c.text.chars().count().max(1) as f64;
            let avg_lm = c.evidence.lm_score / total_chars;
            c.evidence.edits.total_typos() == 0
                && ((c.steps.len() <= 2
                    && avg_lm > -3.1
                    && c.steps.iter().all(|s| s.freq >= 2_000))
                    || (c.evidence.personal_delta >= 2.0 && avg_lm > -4.0))
        });
    if hits.is_empty()
        && !is_valid_py
        && !top_cn_is_genuine
        && !top_cn_is_single_word_typo
        && !top_cn_is_mixed_cn_en
        && !has_coherent_cn_phrase
        && (top_cn.is_none() || top_cn_is_multi_step_garbage)
        && n >= 4
    {
        hits.push((clean.to_string(), 100, true, false, false));
    }

    if hits.is_empty() {
        return;
    }

    let top_cn_is_clean_exact_word = top_cn.is_some_and(|c| {
        c.evidence.edits.is_clean() && c.steps.len() == 1 && c.steps[0].freq >= 10_000
    });

    // 修正分数底线：覆盖全部全覆盖中文候选（包含半拼/简拼，不限于 is_clean()），
    // 防止 dans/xig/beij 等半拼输入因无 is_clean() 候选导致 min_cn_score 退化为 top_score、让未晋升英文插队前排！
    let mut full_cn_scores: Vec<f64> = out
        .iter()
        .filter(|c| {
            c.is_full_coverage(n)
                && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
        })
        .map(|c| c.score())
        .collect();
    full_cn_scores.sort_by(|a, b| b.total_cmp(a));
    let min_cn_score = full_cn_scores
        .iter()
        .take(6)
        .copied()
        .fold(top_score, f64::min);

    for (idx, (display, freq, is_exact, is_fuzzy, is_prefix_top)) in hits.into_iter().enumerate() {
        let mut ev = PathEvidence::default();
        if is_fuzzy {
            ev.edits.typo_sub = 1;
        }
        // 是否为雾凇中英混输词（如 B站 / U盘 / T恤 / C语言 / X光 / A股 / K歌 / QQ群 / IP地址）
        let is_cn_en_mix = display.chars().any(|c| !c.is_ascii());
        // 英文 & 中英混输一等晋升策略：
        // 1) 内置中英混合词（如 B站/T恤/U盘/X光/C罗/大V/B超/C语言/A股/K歌）：
        //    只要用户完整打对混合词编码，无论是否开启简拼/模糊音，只要中文侧无「零编辑完整高频整词」，一律优先排 #1！
        // 2) 非真实中文意图时：
        //    - 高置信英文前缀补全（deepsee->DeepSeek、anthrop->Anthropic、pytho->Python）直接晋升 #1；
        //    - 4+ 字母精确英文词或 1-Edit 英文纠错词直接晋升 #1；
        //    - 2~3 字母非拼音且非高频简拼英文词（or/of/on/os/ok/no/hi/api/git/app）直接晋升 #1！
        // 3) 高频中文词/简拼冲突（sql->失去了、bug->不过）：中文稳居 #1，精确英文词自动晋升 #2！
        let is_tech_acro_hit = tech_acronym.is_some_and(|(a, _)| a == display);
        // 2 字母中英混输词（如 aq -> 阿Q）当中文侧已有高频简拼整词（如 安全 f=21万）时不再霸占 #1，退居 #2；
        // 3+ 字母完整编码混输词（bzhan->B站 / upan->U盘 / txu->T恤 / cluo->C罗）保持一等 #1。
        let allow_cn_en_top1 = is_cn_en_mix
            && !top_cn_is_clean_exact_word
            && !(n == 2 && has_strong_jianpin);
        let promote_top1 = is_prefix_top
            || (is_tech_acro_hit && !top_cn_is_genuine)
            || (is_exact && allow_cn_en_top1)
            || (is_exact
                && !top_cn_is_genuine
                && (is_cn_en_mix
                    || (n >= 4
                        && (!is_valid_py
                            || freq >= 500
                            || display.chars().any(|c| c.is_ascii_uppercase())))
                    || (!is_valid_py && n == 3 && !has_strong_jianpin && freq >= 100)
                    || (!is_valid_py && n == 2 && !has_strong_jianpin && freq >= 100)));
        // 2 字母纯英文缩写（非中英混输词）在高频中文简拼冲突下仅放行超高频/内置技术缩写插队 #2，
        // 避免冷门 2 字母缩写抢占中文 #2 黄金槽位。
        let allow_short_en_top2 = n >= 3 || is_cn_en_mix || is_tech_acro_hit || freq >= 50_000;
        let promote_top2 = (has_strong_en_prefix && idx > 0)
            || (is_tech_acro_hit && top_cn_is_genuine)
            || (is_exact && (!is_valid_py || is_cn_en_mix) && top_cn_is_genuine && n >= 2 && allow_short_en_top2)
            || (fuzzy_promoted && idx == 1);

        ev.lex_score = if promote_top1 {
            top_score + 4.0 - idx as f64 * 0.5
        } else if promote_top2 {
            top_score + (if has_strong_en_prefix { 3.5 } else { -0.15 }) - idx as f64 * 0.5
        } else {
            min_cn_score - 2.0 - idx as f64 * 0.5
        };
        let mut steps = SmallVec::new();
        steps.push(PathStep {
            start: 0,
            end: n as u16,
            pinyin: display.clone(),
            word: display.clone(),
            kind: EdgeKind::English,
            freq,
        });
        out.push(Candidate {
            text: display,
            start: 0,
            end: n as u16,
            steps,
            source: CandidateSource::English,
            flags: WordFlags::ENGLISH,
            evidence: ev,
            comment: None,
        });
    }
}

/// 英文 1-Edit Damerau-Levenshtein 纠错（Swap / Swap+Prefix / Del / NeighborSub / Ins）
fn lookup_english_fuzzy(clean: &str, dict: &TjDict) -> Vec<(String, u32)> {
    let bytes = clean.as_bytes();
    let n = bytes.len();
    // (display, freq, priority_penalty)
    let mut cands: Vec<(String, u32, f64)> = Vec::new();
    let mut push_cand = |display: &str, freq: u32, pen: f64| {
        if let Some(existing) = cands.iter_mut().find(|c| c.0.eq_ignore_ascii_case(display)) {
            if pen < existing.2 || (pen == existing.2 && freq > existing.1) {
                existing.1 = freq;
                existing.2 = pen;
            }
        } else {
            cands.push((display.to_string(), freq, pen));
        }
    };

    let mut buf = bytes.to_vec();

    // 1. 相邻字符换位 Swap（如 pyhton->Python、dockre->Docker、windwos->Windows）
    //    以及 5+ 字母换位后 1~2 字节前缀补全（如 orcal -> swap al -> oracl -> Oracle！）
    for i in 0..n.saturating_sub(1) {
        if buf[i] == buf[i + 1] {
            continue;
        }
        buf.swap(i, i + 1);
        if let Ok(s) = std::str::from_utf8(&buf) {
            if let Some(hit) = dict.lookup_english_exact(s) {
                push_cand(hit.display, hit.freq, 0.5);
            } else if n >= 5 {
                for p in dict.lookup_english_prefix(s, 3) {
                    let extra = p.lower.len().saturating_sub(n);
                    if extra >= 1 && extra <= 2 {
                        push_cand(p.display, p.freq, 1.0 + extra as f64 * 0.4);
                    }
                }
            }
        }
        buf.swap(i, i + 1);
    }

    // 2. 删除 1 个多余/重复字母 Del（如 helllo->hello、pytthon->Python、openaii->OpenAI）
    //    严格限制删除首字母（i == 0 非重复时须极高频 >=10_000），避免 thann 误删首字母 t 纠出冷门姓氏 hann！
    let mut del_buf = Vec::with_capacity(n);
    for i in 0..n {
        del_buf.clear();
        del_buf.extend_from_slice(&bytes[..i]);
        del_buf.extend_from_slice(&bytes[i + 1..]);
        if let Ok(s) = std::str::from_utf8(&del_buf) {
            if let Some(hit) = dict.lookup_english_exact(s) {
                let is_dup = (i > 0 && bytes[i] == bytes[i - 1])
                    || (i + 1 < n && bytes[i] == bytes[i + 1]);
                if i == 0 && !is_dup && hit.freq < 10_000 {
                    continue;
                }
                if !is_dup && hit.freq < 300 {
                    continue;
                }
                let cost = if is_dup {
                    0.4
                } else if i == 0 {
                    1.8
                } else {
                    1.1
                };
                push_cand(hit.display, hit.freq, cost);
            }
        }
    }

    // 3. 键盘邻键单字符替换 Sub（如 pythom->Python、githib->GitHub、hellp->hello）
    for i in 0..n {
        let saved = buf[i];
        for cand_b in b'a'..=b'z' {
            if cand_b == saved {
                continue;
            }
            let dist = tj_core::keyboard::key_distance(saved, cand_b);
            if dist > 1.45 {
                continue;
            }
            buf[i] = cand_b;
            if let Ok(s) = std::str::from_utf8(&buf) {
                if let Some(hit) = dict.lookup_english_exact(s) {
                    if hit.freq >= 100 {
                        push_cand(hit.display, hit.freq, 1.0 + dist as f64 * 0.3);
                    }
                }
            }
        }
        buf[i] = saved;
    }

    // 4. 插入 1 个漏打字母 Ins（如 gihub->GitHub、gogle->Google、orcle->Oracle、pyton->Python）
    let mut ins_buf = Vec::with_capacity(n + 1);
    for pos in 0..=n {
        for cand_b in b'a'..=b'z' {
            ins_buf.clear();
            ins_buf.extend_from_slice(&bytes[..pos]);
            ins_buf.push(cand_b);
            ins_buf.extend_from_slice(&bytes[pos..]);
            if let Ok(s) = std::str::from_utf8(&ins_buf) {
                if let Some(hit) = dict.lookup_english_exact(s) {
                    if hit.freq >= 100 {
                        push_cand(hit.display, hit.freq, 1.3);
                    }
                }
            }
        }
    }

    cands.sort_by(|a, b| {
        let sa = (a.1 as f64 + 10.0).ln() - a.2 * 2.5;
        let sb = (b.1 as f64 + 10.0).ln() - b.2 * 2.5;
        sb.partial_cmp(&sa)
            .unwrap_or(Ordering::Equal)
            .then_with(|| b.1.cmp(&a.1))
    });
    cands.into_iter().take(2).map(|(d, f, _)| (d, f)).collect()
}

fn make_literal_candidate(raw: &str, n: usize) -> Candidate {
    let mut steps = SmallVec::new();
    steps.push(PathStep {
        start: 0,
        end: n as u16,
        pinyin: raw.to_string(),
        word: raw.to_string(),
        kind: EdgeKind::Literal,
        freq: 1,
    });
    Candidate {
        text: raw.to_string(),
        start: 0,
        end: n as u16,
        steps,
        source: CandidateSource::Special,
        flags: WordFlags::COMMON,
        evidence: PathEvidence::default(),
        comment: None,
    }
}

#[inline]
fn is_cjk_han(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

/// 抽取 `.gram` 转移可用的末尾连续汉字子句：
/// - 若上文以标点（`，` `。` `、` `？` `！` 等）、数字、英文或空白结尾，说明当前处于子句/句首边界，
///   返回 `""` 让静态 `.gram` 按句首干净打分，避免 `，+但是 / ，+就是 / --1.5+更好` 触发 -20.2 OOV 悬崖；
///   跨标点/跨句的语义连贯继续交由神经重排模型处理。
/// - 若末尾为汉字，则返回最近一个非汉字边界之后的连续汉字串。
/// 只识别末尾的「这/那 + 量词 + 单字名词」形式，不改写上文或词库键。
fn demonstrative_subject(ctx: &str) -> Option<&'static str> {
    let mut chars = ctx.chars().rev();
    let (_, classifier, head) = (chars.next()?, chars.next()?, chars.next()?);
    let pronoun = match head {
        '这' => "这个",
        '那' => "那个",
        _ => return None,
    };
    "个件本张条辆家杯块双台位支把间部只封座次种首份"
        .contains(classifier)
        .then_some(pronoun)
}

/// 独立前字 + 完整音节才按词典补足稀疏的二元搭配。已有多个前文字时，
/// 不能把词尾错认成新词开头（如「这件事」后的 shi 并不表示「事实」）。
fn single_char_continuations<'a>(
    dict: &'a TjDict,
    context: &str,
    lattice: &SpellingLattice,
) -> SmallVec<[(&'a str, u32); 4]> {
    let mut out = SmallVec::new();
    let Some(prev) = context.chars().next() else { return out };
    if context.len() != prev.len_utf8() || tj_core::is_context_echo_stop_char(prev) {
        return out;
    }
    let Some(edge) = lattice.edges_from[0].iter().find(|e| {
        e.kind == EdgeKind::Exact && e.end as usize == lattice.len()
    }) else { return out };
    for reading in dict.char_readings(prev) {
        let key = format!("{}{}", reading.as_str(), edge.syllable.as_str());
        let Some((start, count)) = dict.phrase_span(&key) else { continue };
        for i in start..start + count.min(64) {
            let Some(hit) = dict.phrase_entry_at(i) else { break };
            if hit.freq < 5_000 || hit.syl_count != 2 {
                continue;
            }
            if let Some(last) = hit.word.strip_prefix(prev) {
                if last.chars().count() == 1 {
                    out.push((last, hit.freq));
                }
            }
        }
    }
    out
}

/// 只接受末尾四字和末尾三字在语料中分别成词的情况。例如「距离超市」和
/// 「离超市」都有独立证据，而「整理抽屉」中的「理抽屉」没有。tail 是连续汉字。
fn supports_single_echo(lm: &GramLm, tail: &str, word: &str) -> bool {
    let Some((start, ch)) = tail.char_indices().nth(1) else {
        return false;
    };
    let shorter = &tail[start..];
    shorter.starts_with(word)
        && shorter.chars().count() == 3
        && !tj_core::is_context_echo_stop_char(ch)
        && lm.exact_log_count(shorter).is_some()
        && lm.exact_log_count(tail).is_some()
}

#[inline]
fn trailing_cjk_clause(s: &str) -> &str {
    let trimmed = s.trim_end_matches(|c: char| {
        c.is_whitespace()
            || c.is_control()
            || matches!(c, '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}')
    });
    let Some(last) = trimmed.chars().next_back() else {
        return "";
    };
    if !is_cjk_han(last) {
        return "";
    }
    let mut start_byte = 0usize;
    for (idx, ch) in trimmed.char_indices().rev() {
        if is_cjk_han(ch) {
            start_byte = idx;
        } else {
            break;
        }
    }
    &trimmed[start_byte..]
}

#[inline]
fn last_n_chars(s: &str, n: usize) -> &str {
    if n == 0 {
        return "";
    }
    match s.char_indices().nth_back(n - 1) {
        Some((idx, _)) => &s[idx..],
        None => s,
    }
}
