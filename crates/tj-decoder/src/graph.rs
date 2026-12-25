//! 分层分桶词图构建（精确全拼、单字、简拼/混拼、尾补全、SmartTypo 与跨音节换位通道）。
use crate::{
    common_prefix_bytes, compute_edit_penalty, correction, is_ordered_subseq,
    is_subseq_after_one_swap, last_n_chars, make_word_edge, omission, recover_common_reading,
    scoring, terms, DecodeCache, WordEdge,
};
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;
use std::cmp::Ordering;
use tj_core::{EdgeKind, EditVector, EngineConfig, SyllableId, SyllableTable, WordFlags};
use tj_dict::TjDict;
use tj_lattice::{LatticeEdge, SpellingLattice};
use tj_lm::GramLm;
use tj_userdb::UserDb;

/// 分层分桶构建 WordGraph（支持前缀增量缓存复用通道 A 精确词组与通道 B 精确单字）
pub(super) fn build_word_graph(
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
                cjk_ctx,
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
                    // 纯小写无撇号输入中，若低中频英文片段含相邻重复字母（如 fusshang 的 fuss、sheenshang 的 sheen），
                    // 且删去该重复字母后整串恰好命中高频中文词典整词（附上/身上），禁止该英文片段撕裂中文连敲纠错。
                    if !has_explicit_upper
                        && !has_explicit_apos_en
                        && base_freq < 20_000
                        && (start > 0 || (edge.end as usize) < n)
                        && lattice.input.raw_no_apos.bytes().all(|b| b.is_ascii_lowercase())
                        && !lattice.has_exact_full_cover
                        && n >= 7
                    {
                        let seg_b = edge.text.as_bytes();
                        let breaks_cn_dup_word = seg_b.windows(2).enumerate().any(|(k, w)| {
                            if w[0] != w[1] {
                                return false;
                            }
                            let pos = start + k;
                            let mut dedup = String::with_capacity(n - 1);
                            dedup.push_str(&lattice.input.clean[..pos]);
                            dedup.push_str(&lattice.input.clean[pos + 1..]);
                            dict.lookup_phrase(&dedup, 1)
                                .first()
                                .is_some_and(|h| h.freq >= 5_000)
                        });
                        if breaks_cn_dup_word {
                            continue;
                        }
                    }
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
                        // 全拼+3字母连续简拼（如 xuanze+hxc 中的句尾 c）在串尾单声母处适度放宽至 Top-12，
                        // 自然覆盖常用尾字（如 词/城/场/车/员/器/表/件），不向 2 字母尾（如 quanbu+sc）注入多余单字碎片。
                        let prev2_consonant = (edge.start as usize) >= 2 && {
                            let b = lattice.input.clean.as_bytes();
                            let is_cons = |x: u8| {
                                x.is_ascii_lowercase()
                                    && !matches!(x, b'a' | b'e' | b'i' | b'o' | b'u' | b'v')
                            };
                            is_cons(b[edge.start as usize - 1]) && is_cons(b[edge.start as usize - 2])
                        };
                        let is_mixed_tail_single = (edge.end as usize) == n
                            && (5..=14).contains(&n)
                            && clean_typing_tail_cut.is_none()
                            && prev2_consonant;
                        let top_k = if is_pure_short_jp_tail {
                            20
                        } else if is_mixed_tail_single {
                            12
                        } else {
                            4
                        };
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
        terms::mixed(lattice, dict, &exact_reachable, userdb, &mut graph);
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
    cjk_ctx: &str,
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
                    // - 整串覆盖（如 xian->西安 f=23694、jie->饥饿 f=5684、piao->皮袄 f=290）需严格校验音节归属与常见字，
                    //   无上文放行 freq >= 3_500，有中文上文（如「飞往+xian」「感到+jie」「穿上+piao」）放宽至 freq >= 250 交由 8×448 裁决；
                    // - 句中子串仍严控 freq >= 15_000（如「去西安玩」），杜绝低频伪拆分垃圾。
                    if now_vowel_split {
                        let is_full_span = start == 0 && next_pos == lattice.len();
                        let min_freq = if is_full_span {
                            if !cjk_ctx.is_empty() { 250 } else { 3_500 }
                        } else {
                            15_000
                        };
                        if h.freq < min_freq
                            || !h.word.chars().all(tj_core::is_common_han)
                            || !dict.word_matches_syllables(h.word, seg_buf)
                        {
                            continue;
                        }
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
            cjk_ctx,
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
            // 3 字母句尾纯简拼（如 xuanzehxc 中的 hxc）放宽至完整 64 词桶，避免中高频词（如 候选词）被截断；
            // 2 字母句尾纯简拼（如 quanbusc 中的 sc）放宽至 24 词桶，确保前段全拼 + 尾段高频双字母简拼（如 全部删除）完整进入神经精排。
            let is_tail_jp3 = !has_exact_seg
                && initials.len() == 3
                && next_pos == lattice.len()
                && !lattice.has_exact_full_cover;
            let is_tail_jp2 = start > 0
                && !has_exact_seg
                && initials.len() == 2
                && next_pos == lattice.len()
                && !lattice.has_exact_full_cover;
            let span_cap = if is_tail_jp3 {
                64
            } else if is_tail_jp2 {
                24
            } else if is_short_full_jp {
                cfg.fuzzy_words_per_span.max(24)
            } else {
                cfg.fuzzy_words_per_span
            };
            let scan_limit = if has_exact_seg {
                160
            } else if is_tail_jp3 {
                64
            } else if is_tail_jp2 {
                32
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
            // 半拼词尾 3 字母纯简拼复合词补查（如 xuanzehxc -> 选择+候选词、dakaicdq -> 打开+充电器）：
            // 主词典 3 字母简拼桶仅存前 64 高频词，容易截断「2 字词干 + 1 字后缀」型 3 字复合词（如 候选词 f=230）。
            // 用前 2 字母高频 2 字词的拼音 + 第 3 声母查主词典前缀，O(log N) 精准捞回真实 3 字整词。
            if start > 0 && is_tail_jp3 {
                let ib = initials.as_bytes();
                let third = ib[2];
                let mut seen_tail3: SmallVec<[&str; 16]> = SmallVec::new();
                let mut prefix_key = String::with_capacity(20);
                let mut extra_added = 0usize;
                for stem in dict.lookup_jianpin(&initials[..2], 24) {
                    if extra_added >= 16 {
                        break;
                    }
                    let stem_clean: String = stem
                        .pinyin
                        .bytes()
                        .filter(|b| b.is_ascii_lowercase())
                        .map(|b| b as char)
                        .collect();
                    if stem_clean.len() < 2 {
                        continue;
                    }
                    prefix_key.clear();
                    prefix_key.push_str(&stem_clean);
                    prefix_key.push(third as char);
                    for (ph, full_key) in dict.lookup_phrase_prefix(&prefix_key, 5, 6) {
                        if ph.syl_count != 3
                            || ph.word.chars().count() != 3
                            || !ph.word.starts_with(stem.word)
                            || !ph.word.chars().all(tj_core::is_common_han)
                        {
                            continue;
                        }
                        let tail_syl = &full_key[stem_clean.len()..];
                        if !syl_tbl.is_normal_syllable(tail_syl)
                            || tail_syl.as_bytes().first() != Some(&third)
                            || seen_tail3.contains(&ph.word)
                            || out.iter().any(|e| {
                                e.start as usize == start
                                    && e.end as usize == next_pos
                                    && e.word == ph.word
                            })
                        {
                            continue;
                        }
                        seen_tail3.push(ph.word);
                        let mut edits = EditVector::default();
                        for e in chosen.iter() {
                            edits.add_kind(e.kind);
                        }
                        let seg_py = format!("{}'{tail_syl}", stem.pinyin);
                        out.push(make_word_edge(
                            start as u16,
                            next_pos as u16,
                            ph.word.to_owned(),
                            seg_py,
                            ph.freq,
                            EdgeKind::Abbrev,
                            edits,
                            0.0,
                            WordFlags::COMMON,
                        ));
                        extra_added += 1;
                        if extra_added >= 16 {
                            break;
                        }
                    }
                }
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
