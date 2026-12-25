use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use tj_core::{
    has_salient_context_echo, Candidate, CandidateSource, EdgeKind, EditVector, EngineConfig,
    PathEvidence, PathStep, PositionRole, SyllableId, SyllableTable, WordFlags,
};
use tj_dict::TjDict;
use tj_lattice::SpellingLattice;
use tj_lm::GramLm;
use tj_userdb::UserDb;

mod beam;
mod boundary;
mod channels;
mod correction;
pub use correction::{missing_key_word, single_edit_word};
mod english;
mod graph;
mod long_recovery;
mod morphology;
mod omission;
mod pager;
pub use pager::CandidatePager;
mod person_name;
mod terms;
mod scoring;
use beam::{prune_final_ids, BeamPruner};
use channels::{append_prefix_candidates, append_single_char_channel};
use english::{append_english_candidates, make_literal_candidate};
use graph::build_word_graph;
use long_recovery::{recover_long_exact_lm_anomalies, recover_long_inexact_one_edit};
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
        let mut word_edges = build_word_graph(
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
        let phrase_continuations = cross_commit_phrase_continuations(dict, cjk_ctx, &lattice);
        // 仅对“词典原本缺失的新注入后缀（如 平平+无奇 / 画蛇+添足）”或“3+1 固定词尾字（如 迫不及+待）”
        // 启用跨提交托底；主词典中本就独立存在的常规多字词（如 中国+故事 / 编程+语言）绝不篡改其原生
        // .gram 转移分与用户学习权重。
        let mut stitch_boosts: SmallVec<[(&str, u32, bool); 4]> = SmallVec::new();
        if !phrase_continuations.is_empty() && !word_edges.is_empty() {
            for (suffix, full_freq, suffix_py, kind) in &phrase_continuations {
                if userdb.is_blocked(&lattice.input.clean, suffix)
                    || userdb.is_blocked("*", suffix)
                {
                    continue;
                }
                let existing = word_edges[0]
                    .iter()
                    .filter(|e| {
                        e.end as usize == n
                            && e.word == *suffix
                            && e.edits.total_typos() == 0
                    })
                    .map(|e| e.freq)
                    .max();
                match existing {
                    None => {
                        let mut edits = EditVector::default();
                        if *kind == EdgeKind::Abbrev {
                            edits.abbrev = n as u8;
                        }
                        let extra_pen = compute_edit_penalty(&edits, cfg);
                        word_edges[0].push(make_word_edge(
                            0,
                            n as u16,
                            (*suffix).to_owned(),
                            suffix_py.clone(),
                            (*full_freq).max(2_000),
                            *kind,
                            edits,
                            extra_pen,
                            WordFlags::COMMON,
                        ));
                        stitch_boosts.push((suffix, *full_freq, true));
                    }
                    Some(existing_freq) => {
                        if suffix.chars().count() == 1
                            || (existing_freq < 300 && !lm.has_collocation(ctx_tail, suffix))
                        {
                            stitch_boosts.push((suffix, *full_freq, false));
                        }
                    }
                }
            }
        }
        // 人名与称呼 + 现代构词形态学动态合成（姓氏称呼、亲属排行、未收录 3 字素人姓名、动+一下口语纠偏、~搭子构词）：
        // 位于增量指纹计算之前，确保增量缓存 0 equivalence mismatch，且严格尊重用户屏蔽与 1-Edit 高频纠错词退让。
        let has_high_freq_typo_cover = lattice.has_exact_full_cover
            && !lattice.input.has_non_alpha
            && (4..=18).contains(&n)
            && !word_edges.is_empty()
            && word_edges[0].iter().any(|e| {
                e.end as usize == n && e.edits.total_typos() == 1 && e.freq >= 1_500
            });
        let synthesized_names = if lattice.has_exact_full_cover
            && !lattice.input.has_non_alpha
            && (4..=16).contains(&n)
            && !word_edges.is_empty()
        {
            person_name::synthesize_for_exact_input(
                dict,
                &lattice,
                cjk_ctx,
                has_high_freq_typo_cover,
            )
        } else {
            SmallVec::new()
        };
        let synthesized_morphs = if lattice.has_exact_full_cover
            && !lattice.input.has_non_alpha
            && (6..=18).contains(&n)
            && !word_edges.is_empty()
        {
            morphology::synthesize_for_exact_input(
                dict,
                lm,
                &lattice,
                cjk_ctx,
                has_high_freq_typo_cover,
            )
        } else {
            SmallVec::new()
        };
        let mut name_boosts: SmallVec<[(&str, Option<f64>, Option<f64>); 6]> = SmallVec::new();
        if !synthesized_names.is_empty() && !word_edges.is_empty() {
            for item in &synthesized_names {
                if userdb.is_blocked(&lattice.input.clean, &item.word)
                    || userdb.is_blocked("*", &item.word)
                {
                    continue;
                }
                let mut found_existing = false;
                for edge in &mut word_edges[0] {
                    if edge.end as usize == n
                        && edge.word == item.word
                        && edge.edits.total_typos() == 0
                    {
                        // 若主词典已收录但词频偏低（如 谢老师 f=83、陈宇轩 f=20），对齐到不低于合成词频，
                        // 避免后排未收录同音合成项（如 解老师 / 陈宇萱）凭更高 lex 词频倒挂反超主姓/已有整名。
                        if item.solo_floor.is_some() || item.ctx_floor.is_some() {
                            edge.freq = edge.freq.max(item.freq);
                        }
                        found_existing = true;
                    }
                }
                if !found_existing {
                    word_edges[0].push(make_word_edge(
                        0,
                        n as u16,
                        item.word.clone(),
                        item.pinyin.clone(),
                        item.freq,
                        EdgeKind::Exact,
                        EditVector::default(),
                        0.0,
                        WordFlags::COMMON,
                    ));
                }
                if item.solo_floor.is_some() || item.ctx_floor.is_some() {
                    name_boosts.push((item.word.as_str(), item.solo_floor, item.ctx_floor));
                }
            }
        }
        if !synthesized_morphs.is_empty() && !word_edges.is_empty() {
            for item in &synthesized_morphs {
                if userdb.is_blocked(&lattice.input.clean, &item.word)
                    || userdb.is_blocked("*", &item.word)
                {
                    continue;
                }
                let mut found_existing = false;
                for edge in &mut word_edges[0] {
                    if edge.end as usize == n
                        && edge.word == item.word
                        && edge.edits.total_typos() == 0
                    {
                        edge.freq = edge.freq.max(item.freq);
                        found_existing = true;
                    }
                }
                if !found_existing {
                    word_edges[0].push(make_word_edge(
                        0,
                        n as u16,
                        item.word.clone(),
                        item.pinyin.clone(),
                        item.freq,
                        EdgeKind::Exact,
                        EditVector::default(),
                        0.0,
                        WordFlags::COMMON,
                    ));
                }
                if item.solo_floor.is_some() {
                    name_boosts.push((item.word.as_str(), item.solo_floor, None));
                }
            }
        }
        // 多音姓氏语境（如「我姓 + shan/zha/qu/qiu/xie/piao」）：确保多音姓氏单字在首位置候选池中并获清晰上文托底
        let polyphonic_surname_target: Option<String> = if person_name::has_surname_context(cjk_ctx)
            && lattice.has_exact_full_cover
            && !lattice.input.has_non_alpha
            && !word_edges.is_empty()
        {
            person_name::polyphonic_surname_for_syllable(&lattice.input.clean).and_then(|ch| {
                let s = ch.to_string();
                if userdb.is_blocked(&lattice.input.clean, &s) || userdb.is_blocked("*", &s) {
                    return None;
                }
                let mut found_existing = false;
                for edge in &mut word_edges[0] {
                    if edge.end as usize == n
                        && edge.word == s
                        && edge.edits.total_typos() == 0
                    {
                        edge.freq = edge.freq.max(200_000);
                        found_existing = true;
                    }
                }
                if !found_existing {
                    word_edges[0].push(make_word_edge(
                        0,
                        n as u16,
                        s.clone(),
                        lattice.input.clean.clone(),
                        200_000,
                        EdgeKind::Exact,
                        EditVector::default(),
                        0.0,
                        WordFlags::COMMON,
                    ));
                }
                Some(s)
            })
        } else {
            None
        };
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
                        let matched_stitch = if !stitch_boosts.is_empty()
                            && end == n
                            && edge.edits.total_typos() == 0
                        {
                            stitch_boosts
                                .iter()
                                .find(|(w, _, _)| *w == edge.word.as_str())
                                .map(|(_, freq, injected)| (*freq, *injected))
                        } else {
                            None
                        };
                        if let Some((full_freq, true)) = matched_stitch {
                            // 仅对词典原本缺失的新注入成语后半截（如「平平无奇」的「无奇」）温和兜底，
                            // 抵消独立 OOV(-15.78)，再由上文分与 8×448 公平终审；绝不改动既有词的 no_ctx。
                            let solo_floor =
                                -9.2 + ((full_freq as f64) / 500.0).max(1.0).ln().min(1.5);
                            no_ctx = no_ctx.max(solo_floor);
                        }
                        let matched_name_boost = if !name_boosts.is_empty()
                            && end == n
                            && edge.kind == EdgeKind::Exact
                            && edge.edits.is_clean()
                        {
                            name_boosts
                                .iter()
                                .find(|(w, _, _)| *w == edge.word.as_str())
                                .map(|(_, sf, cf)| (*sf, *cf))
                        } else {
                            None
                        };
                        if let Some((Some(sf), _)) = matched_name_boost {
                            no_ctx = no_ctx.max(sf);
                        }
                        let matched_poly_surname = polyphonic_surname_target
                            .as_deref()
                            .is_some_and(|sur_s| {
                                end == n
                                    && edge.kind == EdgeKind::Exact
                                    && edge.edits.is_clean()
                                    && edge.word == sur_s
                            });
                        if matched_poly_surname {
                            // 仅在明确姓氏语境（「我姓 / 贵姓 / 姓」）下，将多音姓氏单字的静态 unigram 对齐到常用单字下限，
                            // 避免因该多音读法在日常语料中极少出现而被 -11~-13 的静态 unigram 永久掩盖。
                            no_ctx = no_ctx.max(-6.50);
                        }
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
                            if let Some((full_freq, injected)) = matched_stitch {
                                let base = if injected { -4.2 } else { -4.6 };
                                let stitch_floor =
                                    base + ((full_freq as f64) / 500.0).max(1.0).ln().min(1.6);
                                with_ctx = with_ctx.max(stitch_floor);
                            }
                            if let Some((_, Some(cf))) = matched_name_boost {
                                with_ctx = with_ctx.max(cf);
                            }
                            if matched_poly_surname {
                                with_ctx = with_ctx.max(-1.0);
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

        // M3: 长句 1-Edit 局部纠错（Two-Pass，不改动主 cache 以保增量等价）
        if !complete_english
            && cfg.typo_enabled()
            && cfg.shuangpin == tj_core::ShuangpinScheme::Full
            && n >= 5
            && n <= 48
            && !raw_input.contains('\'')
            && !lattice.input.has_non_alpha
        {
            if lattice.has_exact_full_cover {
                recover_long_exact_lm_anomalies(
                    &lattice.input.clean,
                    dict,
                    lm,
                    userdb,
                    cfg,
                    context_before,
                    &mut candidates,
                );
            } else if n >= 10 {
                recover_long_inexact_one_edit(
                    &lattice.input.clean,
                    dict,
                    lm,
                    userdb,
                    cfg,
                    context_before,
                    &mut candidates,
                );
            }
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

/// 跨提交成语 / 固定整词续接（Context Phrase Stitching）：
/// 用户先上屏成语/固定词前半截（如「平平」「画蛇」「破釜」「迫不及」），再打后半截全拼或简拼
/// （如 `wuqi` / `wq` / `tianzu` / `chenzhou` / `dai`）时，利用主词典反查前文读音并与当前输入拼接
/// 检索完整 3~6 字词典词（如「平平无奇」「画蛇添足」「破釜沉舟」「迫不及待」），剥离前文后精准召回后半截。
fn cross_commit_phrase_continuations<'a>(
    dict: &'a TjDict,
    context: &str,
    lattice: &SpellingLattice,
) -> SmallVec<[(&'a str, u32, String, EdgeKind); 4]> {
    let mut out: SmallVec<[(&'a str, u32, String, EdgeKind); 4]> = SmallVec::new();
    let clean = lattice.input.clean.as_str();
    let n = clean.len();
    if context.chars().count() < 2
        || !(2..=18).contains(&n)
        || !clean.bytes().all(|b| b.is_ascii_lowercase())
    {
        return out;
    }

    let is_stop_prefix = |s: &str| {
        s.chars().all(|c| {
            matches!(
                c,
                '的' | '地' | '得' | '了' | '是' | '在' | '我' | '你' | '他' | '她' | '它'
                    | '这' | '那' | '都' | '也' | '就' | '不' | '有' | '和' | '与' | '着' | '过'
            )
        })
    };

    let push_hit = |out: &mut SmallVec<[(&'a str, u32, String, EdgeKind); 4]>,
                    suffix: &'a str,
                    freq: u32,
                    py: String,
                    kind: EdgeKind| {
        if let Some(ex) = out.iter_mut().find(|(w, _, _, _)| *w == suffix) {
            if freq > ex.1 {
                ex.1 = freq;
                ex.2 = py;
                ex.3 = kind;
            }
        } else if out.len() < 4 {
            out.push((suffix, freq, py, kind));
        }
    };

    // 模式 A：全拼精确续接（如 平平 + wuqi -> 平平无奇 -> 无奇；迫不及 + dai -> 迫不及待 -> 待）
    if lattice.has_exact_full_cover {
        if let Some(clean_syls) = SyllableTable::global().segment_min_syllables(clean) {
            if (1..=4).contains(&clean_syls.len()) {
                let joined_py = clean_syls.join("'");
                for k in [2usize, 3usize] {
                    if context.chars().count() < k || k + clean_syls.len() > 6 {
                        continue;
                    }
                    let prefix = last_n_chars(context, k);
                    if is_stop_prefix(prefix) {
                        continue;
                    }
                    // 枚举前文每字最多前 2 个读音（常见字仅 1 读音，最多 4~8 次 O(1) 词典查询）
                    let mut py_combos: SmallVec<[String; 8]> = SmallVec::new();
                    py_combos.push(String::new());
                    let mut valid_prefix = true;
                    for ch in prefix.chars() {
                        let reads: SmallVec<[&str; 2]> = dict
                            .char_readings(ch)
                            .take(2)
                            .map(|id| id.as_str())
                            .collect();
                        if reads.is_empty() {
                            valid_prefix = false;
                            break;
                        }
                        let mut next_combos: SmallVec<[String; 8]> = SmallVec::new();
                        for base in &py_combos {
                            for &r in &reads {
                                if next_combos.len() >= 8 {
                                    break;
                                }
                                let mut s = String::with_capacity(base.len() + r.len() + n);
                                s.push_str(base);
                                s.push_str(r);
                                next_combos.push(s);
                            }
                        }
                        py_combos = next_combos;
                    }
                    if !valid_prefix {
                        continue;
                    }
                    let expected_syls = (k + clean_syls.len()) as u8;
                    for mut full_key in py_combos {
                        full_key.push_str(clean);
                        let Some((start, count)) = dict.phrase_span(&full_key) else {
                            continue;
                        };
                        for i in start..start + count.min(32) {
                            let Some(hit) = dict.phrase_entry_at(i) else {
                                break;
                            };
                            if hit.freq < 300 || hit.syl_count != expected_syls {
                                continue;
                            }
                            if let Some(suffix) = hit.word.strip_prefix(prefix) {
                                if suffix.chars().count() == clean_syls.len()
                                    && suffix.chars().all(tj_core::is_common_han)
                                    && dict.word_matches_syllables(suffix, &clean_syls)
                                {
                                    push_hit(&mut out, suffix, hit.freq, joined_py.clone(), EdgeKind::Exact);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // 模式 B：纯 2~3 字母简拼续接（如 平平 + wq -> 平平无奇 -> 无奇；画蛇 + tz -> 画蛇添足 -> 添足）
    if out.is_empty() && (2..=3).contains(&n) && (!lattice.has_exact_full_cover || n == 2) {
        let k = 2usize;
        if context.chars().count() >= k {
            let prefix = last_n_chars(context, k);
            if !is_stop_prefix(prefix) {
                let mut init_combos: SmallVec<[String; 4]> = SmallVec::new();
                init_combos.push(String::new());
                let mut valid = true;
                for ch in prefix.chars() {
                    let mut inits: SmallVec<[u8; 2]> = SmallVec::new();
                    for id in dict.char_readings(ch).take(3) {
                        if let Some(&b) = id.as_str().as_bytes().first() {
                            if !inits.contains(&b) && inits.len() < 2 {
                                inits.push(b);
                            }
                        }
                    }
                    if inits.is_empty() {
                        valid = false;
                        break;
                    }
                    let mut next: SmallVec<[String; 4]> = SmallVec::new();
                    for base in &init_combos {
                        for &b in &inits {
                            if next.len() >= 4 {
                                break;
                            }
                            let mut s = String::with_capacity(base.len() + 1 + n);
                            s.push_str(base);
                            s.push(b as char);
                            next.push(s);
                        }
                    }
                    init_combos = next;
                }
                if valid {
                    for mut jp_key in init_combos {
                        jp_key.push_str(clean);
                        for hit in dict.lookup_jianpin(&jp_key, 16) {
                            if hit.freq < 500 {
                                continue;
                            }
                            if let Some(suffix) = hit.word.strip_prefix(prefix) {
                                if suffix.chars().count() == n
                                    && suffix.chars().all(tj_core::is_common_han)
                                {
                                    let parts: SmallVec<[&str; 6]> = hit
                                        .pinyin
                                        .split('\'')
                                        .filter(|p| !p.is_empty())
                                        .collect();
                                    let suffix_py = if parts.len() == k + n {
                                        parts[k..].join("'")
                                    } else {
                                        clean.to_owned()
                                    };
                                    push_hit(&mut out, suffix, hit.freq, suffix_py, EdgeKind::Abbrev);
                                }
                            }
                        }
                    }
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
