use rustc_hash::FxHashSet;
use smallvec::SmallVec;
use tj_core::{
    keyboard::{key_substitution_extra_cost, qwerty_neighbors},
    syllable::{canonicalize_syllable, is_consonant_initial, split_initial_final},
    EdgeKind, EngineConfig, FuzzyConfig, SyllableId, SyllableTable,
};
use tj_dict::TjDict;

/// 音节格图中的单条有向边（显式携带来源属性 EdgeKind）
#[derive(Debug, Clone)]
pub struct LatticeEdge {
    pub start: u16,
    pub end: u16,
    /// 对应的标准音节（Exact / Fuzzy / Typo / IncompleteTail），Abbrev 或 English 时可为 INVALID
    pub syllable: SyllableId,
    /// 对应规范字符串（如 "zhong" / "zh" / "b" / "Rust"）
    pub text: String,
    pub kind: EdgeKind,
    /// 附加微调权重（例如 QWERTY 距离更近的邻键代价更小），纯对数惩罚在 Decoder 统一计算
    pub extra_penalty: f64,
}

/// 规范化输入结果：将撇号转成软边界位图，绝不阻断整句解码
#[derive(Debug, Clone)]
pub struct NormalizedInput {
    /// 去除撇号后的小写 ASCII 串（保留英文/数字）
    pub clean: String,
    /// 保留原始大小写的无撇号串（用于英文原样回显）
    pub raw_no_apos: String,
    /// 软边界提示：`soft_boundaries[i] == true` 表示位置 i 处用户显式输入了撇号 `'`
    pub soft_boundaries: Vec<bool>,
    /// 是否包含非字母字符（数字、句点等，触发字面/混合模式）
    pub has_non_alpha: bool,
}

impl NormalizedInput {
    pub fn parse(raw: &str) -> Self {
        let mut clean = String::with_capacity(raw.len());
        let mut raw_no_apos = String::with_capacity(raw.len());
        let mut soft_boundaries = vec![false; raw.len() + 1];
        let mut has_non_alpha = false;

        for ch in raw.chars() {
            if ch == '\'' {
                let pos = clean.len();
                if pos < soft_boundaries.len() {
                    soft_boundaries[pos] = true;
                }
                continue;
            }
            if ch.is_ascii_alphabetic() {
                clean.push(ch.to_ascii_lowercase());
                raw_no_apos.push(ch);
            } else if ch.is_ascii() && !ch.is_ascii_control() {
                clean.push(ch);
                raw_no_apos.push(ch);
                has_non_alpha = true;
            }
        }
        soft_boundaries.truncate(clean.len() + 1);
        Self {
            clean,
            raw_no_apos,
            soft_boundaries,
            has_non_alpha,
        }
    }

    /// 检查 `[start, end)` 区间内部是否严格跨越了用户手打的撇号
    #[inline]
    pub fn crosses_soft_boundary(&self, start: usize, end: usize) -> bool {
        if end <= start + 1 {
            return false;
        }
        self.soft_boundaries[start + 1..end].iter().any(|&b| b)
    }
}

/// 完整多通道音节格图
#[derive(Debug, Clone)]
pub struct SpellingLattice {
    pub input: NormalizedInput,
    /// 按起点 `pos` 分组的出边列表（0..=clean.len()）
    pub edges_from: Vec<Vec<LatticeEdge>>,
    /// 是否存在从 0 到 len 的纯 Exact 全拼覆盖路径
    pub has_exact_full_cover: bool,
}

impl SpellingLattice {
    pub fn build(raw_input: &str, dict: &TjDict, cfg: &EngineConfig) -> Self {
        let input = NormalizedInput::parse(raw_input);
        let n = input.clean.len();
        let bytes = input.clean.as_bytes();
        let syl_tbl = SyllableTable::global();

        let mut edges_from: Vec<Vec<LatticeEdge>> = vec![Vec::new(); n + 1];

        // Pass 1: 精确全拼边 + 简拼边 + 模糊音边 + 英文边
        for i in 0..n {
            if !bytes[i].is_ascii_lowercase() {
                // 非字母字符（数字/点等）作为 Literal 边；连续数字合并为单条 Literal 边，便于 `gpt4zenmeyong` / `iphone16jiage` 混输
                if bytes[i].is_ascii_digit() {
                    let mut num_end = i + 1;
                    while num_end < n && bytes[num_end].is_ascii_digit() {
                        num_end += 1;
                    }
                    edges_from[i].push(LatticeEdge {
                        start: i as u16,
                        end: num_end as u16,
                        syllable: SyllableId::INVALID,
                        text: input.raw_no_apos[i..num_end].to_string(),
                        kind: EdgeKind::Literal,
                        extra_penalty: 0.0,
                    });
                    if num_end > i + 1 {
                        edges_from[i].push(LatticeEdge {
                            start: i as u16,
                            end: (i + 1) as u16,
                            syllable: SyllableId::INVALID,
                            text: (bytes[i] as char).to_string(),
                            kind: EdgeKind::Literal,
                            extra_penalty: 0.2,
                        });
                    }
                } else {
                    edges_from[i].push(LatticeEdge {
                        start: i as u16,
                        end: (i + 1) as u16,
                        syllable: SyllableId::INVALID,
                        text: (bytes[i] as char).to_string(),
                        kind: EdgeKind::Literal,
                        extra_penalty: 0.0,
                    });
                }
                continue;
            }
            // 英数复合词干边（如 `gpt4`、`vue3`、`iphone16`、`mp3`、`k8s`、`h264`）：当后面紧邻数字时整体作为单条 Literal/English 边
            if cfg.enable_mixed_english && input.has_non_alpha {
                let mut alpha_end = i;
                while alpha_end < n && bytes[alpha_end].is_ascii_lowercase() {
                    alpha_end += 1;
                }
                if alpha_end > i
                    && alpha_end - i <= 10
                    && alpha_end < n
                    && bytes[alpha_end].is_ascii_digit()
                {
                    let mut alnum_end = alpha_end;
                    while alnum_end < n && bytes[alnum_end].is_ascii_digit() {
                        alnum_end += 1;
                    }
                    // 支持类似 `k8s` / `mp3` 后的单字母尾缀（紧跟串尾或下个音节开头）
                    let stem_alpha = &input.clean[i..alpha_end];
                    let stem_raw = &input.raw_no_apos[i..alnum_end];
                    let display_stem = if let Some(hit) = dict
                        .lookup_english_exact(stem_alpha)
                        .filter(|h| h.display.eq_ignore_ascii_case(stem_alpha))
                    {
                        format!("{}{}", hit.display, &input.raw_no_apos[alpha_end..alnum_end])
                    } else if stem_alpha.len() <= 4 {
                        format!(
                            "{}{}",
                            stem_alpha.to_ascii_uppercase(),
                            &input.raw_no_apos[alpha_end..alnum_end]
                        )
                    } else {
                        stem_raw.to_string()
                    };
                    edges_from[i].push(LatticeEdge {
                        start: i as u16,
                        end: alnum_end as u16,
                        syllable: SyllableId::INVALID,
                        text: display_stem,
                        kind: EdgeKind::Literal,
                        extra_penalty: 0.0,
                    });
                }
            }

            // 1.1 Exact 精确音节边（按长度降序生成：长音节 guo/tian/xian 优先，彻底避免假拆 gu'o/ti'an 抢占先机）
            let max_end = (i + 6).min(n);
            let mut exact_added = 0usize;
            for end in ((i + 1)..=max_end).rev() {
                if !bytes[i..end].iter().all(|b| b.is_ascii_lowercase()) {
                    continue;
                }
                if input.crosses_soft_boundary(i, end) {
                    continue;
                }
                let piece = &input.clean[i..end];
                if syl_tbl.is_normal_syllable(piece) {
                    let canon = canonicalize_syllable(piece);
                    if let Some(sid) = syl_tbl.lookup(canon) {
                        if exact_added < cfg.max_exact_edges_per_pos {
                            // 汉语拼音中几乎不会在无撇号时于 `i` 韵母后紧接孤立零声母 `o`（如 xio/jio/qio），
                            // 或紧接重复单字母元音（如 wo+o、haode+e、ta+a）。施加接续惩罚防止伪零错压过真实漏键/消重词，
                            // 用户若确需输入 `xi'o` / `wo'o` 仍可手打撇号零惩罚直出。
                            let orphan_o_pen = if piece == "o"
                                && i > 0
                                && !input.soft_boundaries[i]
                                && bytes[i - 1] == b'i'
                            {
                                10.5
                            } else if piece.len() == 1
                                && i > 0
                                && !input.soft_boundaries[i]
                                && bytes[i - 1] == bytes[i]
                                && matches!(bytes[i], b'a' | b'e' | b'o')
                            {
                                6.5
                            } else {
                                0.0
                            };
                            edges_from[i].push(LatticeEdge {
                                start: i as u16,
                                end: end as u16,
                                syllable: sid,
                                text: canon.to_string(),
                                kind: EdgeKind::Exact,
                                extra_penalty: orphan_o_pen,
                            });
                            exact_added += 1;
                        }
                        // 1.2 显式模糊音展开（仅在用户开启对应模糊音时生成）
                        if cfg.fuzzy.any_enabled() {
                            for f_syl in expand_fuzzy_syllables(canon, &cfg.fuzzy) {
                                if let Some(fsid) = syl_tbl.lookup(&f_syl) {
                                    edges_from[i].push(LatticeEdge {
                                        start: i as u16,
                                        end: end as u16,
                                        syllable: fsid,
                                        text: f_syl,
                                        kind: EdgeKind::Fuzzy,
                                        extra_penalty: 0.0,
                                    });
                                }
                            }
                        }
                    }
                } else if cfg.fuzzy.on_ong && piece.len() >= 3 && piece.ends_with("on") {
                    // on = ong 模糊音（如 zon -> zong、don -> dong、zhon -> zhong）
                    let mut cand_ong = String::with_capacity(piece.len() + 1);
                    cand_ong.push_str(piece);
                    cand_ong.push('g');
                    if let Some(fsid) = syl_tbl.lookup(&cand_ong) {
                        edges_from[i].push(LatticeEdge {
                            start: i as u16,
                            end: end as u16,
                            syllable: fsid,
                            text: cand_ong,
                            kind: EdgeKind::Fuzzy,
                            extra_penalty: 0.0,
                        });
                    }
                }
            }

            // 1.3 简拼边：zh/ch/sh 整体声母优先于单字母声母
            if i + 2 <= n && !input.crosses_soft_boundary(i, i + 2) {
                let two = &input.clean[i..i + 2];
                if matches!(two, "zh" | "ch" | "sh") {
                    edges_from[i].push(LatticeEdge {
                        start: i as u16,
                        end: (i + 2) as u16,
                        syllable: SyllableId::INVALID,
                        text: two.to_string(),
                        kind: EdgeKind::ZhChShAbbrev,
                        extra_penalty: 0.0,
                    });
                }
            }
            // 仅在 2~4 字母纯简拼串中对零声母 a/e/o 生成 Abbrev 边（如 aq/aj/ej/ewm/aqd/oz），
            // 绝不在普通长英文/全拼串中无端造出零声母简拼碎片（如 hellooww）。
            let is_short_jp_with_zero_initial = n <= 4
                && (0..n).all(|idx| {
                    is_consonant_initial(bytes[idx])
                        || (matches!(bytes[idx], b'a' | b'e' | b'o')
                            && idx + 1 < n
                            && !input.soft_boundaries[idx + 1]
                            && is_consonant_initial(bytes[idx + 1])
                            && !syl_tbl.is_normal_syllable(&input.clean[idx..idx + 2]))
                });
            let is_zero_initial_jp = is_short_jp_with_zero_initial
                && matches!(bytes[i], b'a' | b'e' | b'o');
            if is_consonant_initial(bytes[i]) || is_zero_initial_jp {
                edges_from[i].push(LatticeEdge {
                    start: i as u16,
                    end: (i + 1) as u16,
                    syllable: SyllableId::INVALID,
                    text: (bytes[i] as char).to_string(),
                    kind: EdgeKind::Abbrev,
                    extra_penalty: 0.0,
                });
            }

            // 1.4 英文一等边（中英混输共图）：
            // (a) 显式大写字母开头的英文段（用户主动按 Shift 输入，如 woyongRust / AIxiedaima / OpenAI / Wotrix）：
            //     直接按原大小写生成一等 English 边（零额外惩罚），支持句中/句首自由大小写英文混输！
            let raw_bytes = input.raw_no_apos.as_bytes();
            let is_upper_start = i < raw_bytes.len()
                && raw_bytes[i].is_ascii_uppercase()
                && (i == 0 || !raw_bytes[i - 1].is_ascii_uppercase());
            if cfg.enable_mixed_english && is_upper_start {
                let mut u_end = i;
                while u_end < n && raw_bytes[u_end].is_ascii_alphanumeric() && u_end - i < 24 {
                    if u_end > i && input.soft_boundaries[u_end] {
                        break;
                    }
                    u_end += 1;
                }
                let mut push_upper_en = |end_pos: usize, extra_pen: f64| {
                    if end_pos <= i || end_pos > n {
                        return;
                    }
                    if edges_from[i]
                        .iter()
                        .any(|e| e.kind == EdgeKind::English && e.end as usize == end_pos)
                    {
                        return;
                    }
                    edges_from[i].push(LatticeEdge {
                        start: i as u16,
                        end: end_pos as u16,
                        syllable: SyllableId::INVALID,
                        text: input.raw_no_apos[i..end_pos].to_string(),
                        kind: EdgeKind::English,
                        extra_penalty: extra_pen,
                    });
                };
                // 1) 连续全大写缩写边界（如 AIxiedaima -> AI + xiedaima，PPTzuo -> PPT + zuo）
                let mut has_mixed_cn_tail = false;
                let mut caps_end = i;
                while caps_end < u_end && raw_bytes[caps_end].is_ascii_uppercase() {
                    caps_end += 1;
                }
                if caps_end > i && caps_end < u_end {
                    let tail_is_py = syl_tbl
                        .segment_min_syllables(&input.clean[caps_end..u_end])
                        .is_some();
                    if tail_is_py && caps_end - i >= 2 {
                        has_mixed_cn_tail = true;
                    }
                    push_upper_en(caps_end, 0.0);
                    if caps_end - i >= 2 {
                        push_upper_en(caps_end - 1, 0.0);
                    }
                }
                // 2) 扫描段内已知英文词边界（如 yongOpenAIxiedaima 中的 OpenAI、kanGitHubdaima 中的 GitHub）
                for k in (i + 2)..u_end {
                    let sub = &input.clean[i..k];
                    if dict.lookup_english_exact(sub).is_some() {
                        if syl_tbl.segment_min_syllables(&input.clean[k..u_end]).is_some() {
                            has_mixed_cn_tail = true;
                        }
                        push_upper_en(k, 0.0);
                    }
                }
                // 3) 整个连续英文/数字段（覆盖 Wotrix / OpenAI / Rust / MyVar / GPT4）；
                //    若整段非词典英文且已拆出「大写英文 + 合法中文全拼」(如 AIxiedaima)，适当让路给混输整句，自身仍留备选！
                let whole_is_known_en = dict.lookup_english_exact(&input.clean[i..u_end]).is_some();
                let whole_pen = if has_mixed_cn_tail && !whole_is_known_en {
                    32.0
                } else {
                    0.0
                };
                push_upper_en(u_end, whole_pen);
            }
            // (b) 全小写高频英文词一等边（按汉语拼音音系学冲突等级分层准入，兼顾通用中英混输与纯中文零误伤）：
            // - Tier 1 (超高频核心词，如 python/figma/git/vscode/pdf/api): len>=4 freq>=30_000, len==3 freq>=120_000
            // - Tier 2 (无法切分为合法拼音的普通英文词，如 logo/excel/word/code/test/design/app/png/zip/bug/doc):
            //   因根本无法构成合法中文全拼，对纯中文全拼零误伤！
            //   * len>=4 && freq>=500 均可入格图
            //   * len==3 且位于混输位置(i>0 || en_end<n) && freq>=1_000 可入格图
            // - Tier 3 (恰好可切为合法拼音但无高频中文整词的常用英文，如 demo/menu/mini/wiki/beta/meta/data/java/node):
            //   len>=4 && freq>=2_000 且词典无高频中文整词(freq<2_000)时，以较高惩罚入格图，仅在中文碎字无共现时胜出
            // - Tier 4 (无中文双字母声母冲突的极高频 2 字母缩写，如 ui/ux/id/ip/ok/os/vr/vs):
            //   仅当 i>0(前接中文) && freq>=100_000 && 非合法拼音 && 含非声母字母(i/u/v/o) 时入格图，绝不劫持 nh/wm/bj 等简拼
            if cfg.enable_mixed_english {
                let mut en_end = i;
                while en_end < n && bytes[en_end].is_ascii_lowercase() && en_end - i < 20 {
                    if en_end > i && input.soft_boundaries[en_end] {
                        break;
                    }
                    en_end += 1;
                    let len = en_end - i;
                    if len < 2 {
                        continue;
                    }
                    let slice = &input.clean[i..en_end];
                    let explicit_left = cfg.shuangpin == tj_core::ShuangpinScheme::Full
                        && i > 0
                        && input.soft_boundaries[i];
                    // pr 也可以是普通简拼。仅当中文前缀为完整全拼且有开发动作提示时引入缩写。
                    let review_suffix = slice == "pr" && en_end == n && i >= 4
                        && cfg.shuangpin == tj_core::ShuangpinScheme::Full
                        && {
                            let prefix = &input.clean[..i];
                            let action = ["zhege", "nage", "yige", "ge"]
                                .iter()
                                .find_map(|suffix| prefix.strip_suffix(suffix))
                                .unwrap_or(prefix);
                            [
                                "tijiao", "hebing", "shenhe", "chakan", "kanxia", "kanyixia",
                                "faqi", "chexiao", "guanbi", "chuangjian",
                            ]
                            .iter()
                            .any(|verb| action.ends_with(verb))
                        }
                        && syl_tbl.segment_min_syllables(&input.clean[..i]).is_some();
                    let explicit_acro = if (explicit_left || review_suffix) && (2..=4).contains(&len) {
                        explicit_apostrophe_acronym(slice)
                    } else {
                        None
                    };
                    let hit_opt = dict.lookup_english_exact(slice);
                    if hit_opt.is_none() && explicit_acro.is_none() {
                        continue;
                    }
                    if let Some(hit) = hit_opt {
                        if !hit.display.is_ascii() && explicit_acro.is_none() {
                            continue;
                        }
                    }
                    if edges_from[i]
                        .iter()
                        .any(|e| e.kind == EdgeKind::English && e.end as usize == en_end)
                    {
                        continue;
                    }

                    let is_mixed_pos = i > 0 || en_end < n;
                    let is_single_syl = len <= 6 && syl_tbl.is_normal_syllable(slice);
                    let is_valid_py_seq =
                        is_single_syl || syl_tbl.segment_min_syllables(slice).is_some();
                    // 全拼下用户亲手敲入撇号切入常见技术缩写（如 kanxia'pr -> 看下PR、xie'db -> 写DB、yong'ts -> 用TS）：
                    // 只要后缀为空/撇号/合法中文全拼且缩写本身非合法拼音，零额外惩罚直接生成一等 English 边。
                    if let Some(acro_disp) = explicit_acro {
                        let tail_ok = en_end == n
                            || input.soft_boundaries[en_end]
                            || syl_tbl
                                .segment_min_syllables(&input.clean[en_end..n])
                                .is_some();
                        if tail_ok && !is_valid_py_seq {
                            edges_from[i].push(LatticeEdge {
                                start: i as u16,
                                end: en_end as u16,
                                syllable: SyllableId::INVALID,
                                text: acro_disp.to_owned(),
                                kind: EdgeKind::English,
                                extra_penalty: 0.0,
                            });
                            continue;
                        }
                    }
                    let Some(hit) = hit_opt else {
                        continue;
                    };
                    if !hit.display.is_ascii() {
                        continue;
                    }
                    // 句首/句中/句尾全小写普通英文词（Tier 2/3）必须与合法中文拼音或已有英文边对称衔接：
                    // - 句首（i == 0）要求后缀可切为合法中文全拼（防 deepseex / foobarx / helloworld 被强拆）；
                    // - 句中/句尾（i > 0 且无显式撇号）要求前缀可切为合法中文全拼、紧接已有英文边（如 git+commit），
                    //   或是“非英文词且以合法拼音开头带 1~2 声母混拼”的高频混输（如 shurf+logo），
                    //   且后缀为空/有撇号/合法中文全拼（从格图源头杜绝 helloworld->喝了老world、myvar->没有var、foobarbaz->佛哦barb阿泽）！
                    let tail_is_orphan_vowel = en_end + 1 == n
                        && !input.soft_boundaries[en_end]
                        && matches!(bytes[en_end], b'a' | b'o' | b'e');
                    let tail_is_clean_cn_py = en_end < n
                        && !tail_is_orphan_vowel
                        && syl_tbl
                            .segment_min_syllables(&input.clean[en_end..n])
                            .is_some();
                    let prefix_slice = &input.clean[..i];
                    let mixed_en_min_freq = if en_end == n {
                        2_000
                    } else {
                        5_000
                    };
                    let prefix_is_mixed_cn_py = i >= 3
                        && hit.freq >= mixed_en_min_freq
                        && dict.lookup_english_exact(prefix_slice).is_none()
                        && (1..=2usize).any(|tail_c| {
                            i > tail_c
                                && prefix_slice.as_bytes()[i - tail_c..]
                                    .iter()
                                    .all(|&b| is_consonant_initial(b))
                                && syl_tbl
                                    .segment_min_syllables(&prefix_slice[..i - tail_c])
                                    .is_some()
                        });
                    let prefix_is_jp_cn_word = en_end == n
                        && (len >= 4 || (len == 3 && hit.freq >= 5_000))
                        && (2..=4).contains(&i)
                        && hit.freq >= 2_000
                        // 源头拦截英文复合标识（如 myvar = 英文 my + 小写 var）被强拆为纯简拼+英文垃圾
                        && dict.lookup_english_exact(prefix_slice).is_none()
                        && !(i == 2
                            && len == 3
                            && !hit.display.bytes().any(|b| b.is_ascii_uppercase())
                            && hit.freq < 30_000)
                        && prefix_slice.bytes().all(is_consonant_initial)
                        && dict
                            .lookup_jianpin(prefix_slice, 1)
                            .first()
                            .is_some_and(|h| h.freq >= 5_000);
                    let prefix_is_clean_cn_py = i == 0
                        || input.soft_boundaries[i]
                        || syl_tbl.segment_min_syllables(prefix_slice).is_some()
                        || prefix_is_mixed_cn_py
                        || prefix_is_jp_cn_word
                        || (0..i).any(|prev| {
                            edges_from[prev]
                                .iter()
                                .any(|e| e.kind == EdgeKind::English && e.end as usize == i)
                        });
                    let tail_ok_for_mixed =
                        en_end == n || input.soft_boundaries[en_end] || tail_is_clean_cn_py;
                    let allow_tier2_mixed = prefix_is_clean_cn_py && tail_ok_for_mixed;

                    // 词库中的 USB、GIF 等缩写可能保存为英文全称。只有每个
                    // 单词的首字母都与输入精确对应时，才在混输里还原缩写。
                    let expanded = hit.display.contains(' ')
                        && hit.display.split_ascii_whitespace()
                            .map(|w| w.as_bytes()[0].to_ascii_lowercase())
                            .eq(slice.bytes());
                    let uppercase_acronym = hit.display.eq_ignore_ascii_case(slice)
                        && hit.display.bytes().all(|b| b.is_ascii_uppercase());
                    let explicit = en_end < n && input.soft_boundaries[en_end];
                    // 拼音还未打完时，不让小写英文借用上一音节的韵尾或拆走常用的拼音尾段。
                    // 独立英文、显式大小写、手动分音及有搭配证据的专业词仍走各自路径。
                    if i > 0
                        && en_end == n
                        && !explicit_left
                        && cfg.shuangpin == tj_core::ShuangpinScheme::Full
                        && input.raw_no_apos[i..]
                            .bytes()
                            .all(|b| b.is_ascii_lowercase())
                        && prefix_is_clean_cn_py
                    {
                        let borrows_final = matches!(bytes[i], b'g' | b'n')
                            && syl_tbl.is_normal_syllable(&slice[1..])
                            && (1..=i.min(5)).any(|len| {
                                let stem = &input.clean[i - len..=i];
                                !input.crosses_soft_boundary(i - len, i + 1)
                                    && syl_tbl.is_normal_syllable(stem)
                                    && syl_tbl.is_normal_syllable(&stem[..len])
                            });
                        let plain_pinyin = hit.display.bytes().all(|b| b.is_ascii_lowercase())
                            && (len == 2 && syl_tbl.is_valid_prefix(slice)
                                || len >= 4
                                    && is_valid_py_seq
                                    && hit.freq < 30_000
                                    && i >= 6
                                    && !matches!(
                                        slice,
                                        "demo"
                                            | "menu"
                                            | "mini"
                                            | "wiki"
                                            | "data"
                                            | "java"
                                            | "node"
                                    ));
                        if borrows_final || plain_pinyin {
                            continue;
                        }
                    }
                    // 拦截纯小写、无显式撇号分隔的普通英文词跨音节边界「偷窃下一个汉语拼音音节的声母」：
                    // 例：senteng -> sent + eng(嗯/鞥)、benteng -> bent + eng、handan -> hand + an(安)、
                    //     tankai -> tank + ai(爱)、bankai -> bank + ai、wentan -> went + an、
                    //     rentou -> rent + ou(欧)、mendao -> mend + ao(奥)。
                    // 不影响：串尾纯英文(sent/hand/bank)、显式撇号(sent'eng)、显式大写(Senteng)、
                    //         品牌/大写缩写(Mac/API/PDF/USB)及后接正常声母的混输(sendgeiwo/handyinyue)。
                    let steals_next_cn_initial = len >= 3
                        && en_end < n
                        && !explicit
                        && !uppercase_acronym
                        && !hit.display.bytes().any(|b| b.is_ascii_uppercase())
                        && input.raw_no_apos[i..en_end]
                            .bytes()
                            .all(|b| b.is_ascii_lowercase())
                        && is_consonant_initial(bytes[en_end - 1])
                        && syl_tbl.is_normal_syllable(&slice[..len - 1])
                        && ((en_end + 1)..=(en_end + 5).min(n)).any(|k| {
                            syl_tbl.is_normal_syllable(&input.clean[en_end..k])
                                && syl_tbl.is_normal_syllable(&input.clean[en_end - 1..k])
                        });
                    if steals_next_cn_initial {
                        continue;
                    }
                    // 只在后面是词典中的完整多字词（含长句首词，如 appzenmedabukai 中的 zenme）时放行低频技术缩写。
                    // 直接降低全部三字母词的门槛会把 dalhenjiu 等误拆为英文。
                    let tech = if i == 0 && len == 3 && !explicit && !is_valid_py_seq && tail_is_clean_cn_py
                        && input.raw_no_apos[..len].bytes().all(|b| b.is_ascii_lowercase())
                    {
                        technical_prefix(slice).filter(|_| {
                            tail_starts_with_common_cn_phrase(&input.clean[en_end..], dict)
                        })
                    } else {
                        None
                    };
                    let common_dev_3 = len == 3
                        && matches!(slice, "bug" | "log" | "app")
                        && !is_valid_py_seq
                        && is_mixed_pos
                        && allow_tier2_mixed
                        && (i > 0 || tail_starts_with_common_cn_phrase(&input.clean[en_end..], dict));
                    let expanded_mid = i > 0
                        && len == 3
                        && expanded
                        && !is_valid_py_seq
                        && hit.freq >= 500
                        && syl_tbl.segment_min_syllables(&input.clean[..i]).is_some();
                    let short_prefix = (i == 0
                        && (len == 2 || (len == 3 && hit.freq < 15_000))
                        && n >= en_end + 2
                        && tail_is_clean_cn_py
                        && !is_valid_py_seq
                        && hit.freq >= 500
                        && (explicit
                            || expanded
                            || (hit.freq >= 5_000
                                && (uppercase_acronym || matches!(bytes[0], b'i' | b'u' | b'v')))))
                        || expanded_mid;
                    let extra_pen_opt: Option<f64> = if explicit_left
                        && tail_ok_for_mixed
                        && !is_valid_py_seq
                        && ((len == 2 && (hit.freq >= 5_000 || uppercase_acronym))
                            || (len >= 3 && hit.freq >= 500))
                    {
                        // 用户全拼显式敲撇号切入非拼音英文段（如 zhege'bug / kanxia'pr / sheji'ui）：
                        // 享受与显式大写对等的零额外惩罚直通，严格尊重显式边界意图。
                        Some(0.0)
                    } else if tech.is_some() || short_prefix {
                        Some(1.8)
                    } else if common_dev_3 {
                        Some(2.0)
                    } else if len == 2 {
                        // Tier 4: 仅允许前接中文的极高频无声母冲突 2 字母缩写（ui/ux/id/ip/ok/os/vr/vs）
                        let has_non_initial = slice
                            .bytes()
                            .any(|b| matches!(b, b'i' | b'u' | b'v' | b'o'));
                        if i > 0
                            && allow_tier2_mixed
                            && !is_valid_py_seq
                            && has_non_initial
                            && hit.freq >= 100_000
                        {
                            Some(2.0)
                        } else {
                            None
                        }
                    } else if len == 3 {
                        if is_mixed_pos && hit.freq >= 120_000 && (!is_single_syl || hit.freq >= 200_000) {
                            // Tier 1: 混输位置的超高频 3 字母词（api/pdf/git/ppt 等）；
                            // 整串 3 字母全小写（如 bun/dal）统一交由 append_english_candidates 判断中英意图，防止 Bun 误抢「不能」！
                            Some(if is_single_syl { 3.5 } else { 1.5 })
                        } else if !is_valid_py_seq
                            && is_mixed_pos
                            && allow_tier2_mixed
                            && ((i > 0 && hit.freq >= 3_000) || (i == 0 && hit.freq >= 15_000))
                        {
                            // Tier 2 (len=3): 句中/句尾(i>0)保持放行高频英文词（app/bug/doc/zip/css/sql/svg 等），
                            // 句首(i==0)提高门槛至 15_000，防止 dal 等低频 3 字母串霸占中文漏韵母长句（dalhenduo/dalhenjiu）
                            Some(if hit.freq >= 10_000 { 1.8 } else { 2.4 })
                        } else {
                            None
                        }
                    } else {
                        // len >= 4
                        let is_common_pinyin = is_single_syl && len <= 4;
                        let is_common_cn_phrase = is_valid_py_seq
                            && !is_single_syl
                            && !input.soft_boundaries[i]
                            && dict
                                .lookup_phrase(slice, 1)
                                .first()
                                .is_some_and(|p| p.freq >= 1_000);
                        if !is_common_cn_phrase
                            && hit.freq >= 30_000
                            && (!is_common_pinyin || hit.freq >= 200_000)
                        {
                            // Tier 1: 超高频 4+ 字母英文词（排除与常用中文整词同拼的全小写品牌如 Doubao/Hunyuan）
                            Some(if is_common_pinyin { 3.5 } else { 1.5 })
                        } else if !is_valid_py_seq && allow_tier2_mixed && hit.freq >= 500 {
                            // 拦截打字中途把「完整汉语拼音音节 + 末尾单字母声母」误吞成低频英文复数/变形词
                            // （如 juyifans->拘役fans、wopans->我pans、wocans->我cans、woland->我land），
                            // 仅在无显式撇号、纯小写普通英文且词频 < 10_000 时拦截；大写缩写与高频技术词(code/word/test/logo)零误伤！
                            let swallows_incomplete_cn_tail = i > 0
                                && !input.soft_boundaries[i]
                                && !hit.display.bytes().any(|b| b.is_ascii_uppercase())
                                && hit.freq < 10_000
                                && is_consonant_initial(bytes[en_end - 1])
                                && syl_tbl.is_normal_syllable(&slice[..len - 1]);
                            if swallows_incomplete_cn_tail {
                                None
                            } else {
                                // Tier 2 (len>=4): 混输位置不可拼成合法中文拼音的日常英文词（logo/excel/word/code/test/design/icon/font 等）
                                // 整串纯英文（如 thank）交由 inject_english_candidates 统一处理以保留 thanks 等前缀联想！
                                Some(if hit.freq >= 5_000 { 1.6 } else { 2.4 })
                            }
                        } else if is_valid_py_seq
                            && !is_single_syl
                            && allow_tier2_mixed
                            && is_mixed_pos
                            && hit.freq >= 2_000
                            // 拦截无撇号重复键边界上的伪英文混拼（如 woomen -> wo + omen，实为连敲 o 的 TypoIns）
                            && !(i > 0
                                && !input.soft_boundaries[i]
                                && bytes[i - 1] == bytes[i]
                                && !hit.display.bytes().any(|b| b.is_ascii_uppercase()))
                        {
                            // Tier 3: 可切为多音节合法拼音但非高频中文整词的混输英文词（demo/menu/mini/wiki/data/java/node 等）
                            let cn_top_freq = dict
                                .lookup_phrase(slice, 1)
                                .first()
                                .map(|p| p.freq)
                                .unwrap_or(0);
                            if cn_top_freq < 2_000 {
                                Some(2.8)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    };

                    if let Some(extra_penalty) = extra_pen_opt {
                        // 简拼后面的完整音节不能被自动识别的英文前缀截断。
                        // 例如 n + bang 不应变成 NBA + n + g。保留显式分隔、
                        // 大写和后接完整拼音的混输（如 nbaqiuyuan、apianquan）。
                        if (!tail_is_clean_cn_py || en_end + 1 == n)
                            && splits_pinyin_after_initial(&input, i, en_end)
                        {
                            continue;
                        }
                        edges_from[i].push(LatticeEdge {
                            start: i as u16,
                            end: en_end as u16,
                            syllable: SyllableId::INVALID,
                            text: if let Some(name) = tech {
                                name.to_owned()
                            } else if expanded && is_mixed_pos {
                                slice.to_ascii_uppercase()
                            } else {
                                hit.display.to_string()
                            },
                            kind: EdgeKind::English,
                            extra_penalty,
                        });
                    }
                }
            }
        }

        // 计算是否存在纯 Exact 全拼覆盖（用于动态调节容错策略）
        let has_exact_full_cover = check_exact_full_cover(&edges_from, n);

        // Pass 2: 尾部未输完前缀补全（仅当整串没有精确全拼覆盖时启用）：
        // - 2~3 字母纯辅音简拼（如 dmx / jsj，零元音）绝不把末字母当 IncompleteTail，
        //   防止「代码+需(-8.60) / 代码+系(-8.60)」比正经 3 字简拼「大模型(-9.60)」更便宜；
        // - 4+ 字母（如 xxnd -> 谢谢你的）及含元音的残尾串（naixind / bangw / shuruf）保持完整补全！
        // - 2~3 字母纯简拼（含纯辅音如 dmx/jsj 与零声母简拼如 aq/aj/ej/ewm/aqd）绝不把末字母当 IncompleteTail，
        //   防止「额+外面 / 啊+确定 / 代码+需」比正经整词简拼更便宜；
        // - 4+ 字母（如 xxnd -> 谢谢你的）及含完整多字母音节的残尾串（naixind / bangw / shuruf）保持完整补全！
        let is_short_pure_consonant_jp = n <= 3
            && (0..n).all(|idx| {
                is_consonant_initial(bytes[idx])
                    || (matches!(bytes[idx], b'a' | b'e' | b'o')
                        && idx + 1 < n
                        && is_consonant_initial(bytes[idx + 1])
                        && !syl_tbl.is_normal_syllable(&input.clean[idx..idx + 2]))
            });
        if n >= 2 && !has_exact_full_cover && !is_short_pure_consonant_jp {
            let tail_min_start = n.saturating_sub(5);
            for i in tail_min_start..n {
                if input.crosses_soft_boundary(i, n) {
                    continue;
                }
                let tail = &input.clean[i..n];
                if !tail.bytes().all(|b| b.is_ascii_lowercase()) {
                    continue;
                }
                let completions = syl_tbl.completions_for_prefix(tail);
                if completions.is_empty() {
                    continue;
                }
                let max_extra = 2;
                let mut added = 0usize;
                for &sid in completions {
                    let full_syl = sid.as_str();
                    if full_syl.len() > tail.len() + max_extra {
                        continue;
                    }
                    if tail.len() == 1 && !is_high_freq_tail_completion(full_syl) {
                        continue;
                    }
                    if added >= 6 {
                        break;
                    }
                    edges_from[i].push(LatticeEdge {
                        start: i as u16,
                        end: n as u16,
                        syllable: sid,
                        text: full_syl.to_string(),
                        kind: EdgeKind::IncompleteTail,
                        extra_penalty: (full_syl.len() - tail.len()) as f64 * 0.4,
                    });
                    added += 1;
                }
            }
        }

        // Pass 3: SmartTypo 智能纠错边
        // 克制精准生成：
        // - 当 !has_exact_full_cover（输入明显缺字母/换位/错键）时，覆盖长度 <= 36；
        // - 当 has_exact_full_cover（输入本身就是合法完整全拼）时，只在短输入 <= 10 字母（如 mihao/xiazia/niho/zongguo）启用高置信纠错，长精确句绝不无端乱改字母！
        if cfg.typo_enabled() && n >= 2 && ((!has_exact_full_cover && n <= 36) || n <= 10) {
            add_smart_typo_edges(&input, &mut edges_from, cfg, has_exact_full_cover);
        } else if cfg.typo_enabled() && has_exact_full_cover && n > 10 && n <= 48 {
            // 长精确句中仅针对相邻同字母重复键（如 woomen/taamen/zheege/haodee）补充低开销 TypoIns 消重边，
            // 零误伤无重复字母的正常精确长句。
            add_dup_ins_only_edges(&input, &mut edges_from);
        }

        Self {
            input,
            edges_from,
            has_exact_full_cover,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.input.clean.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.input.clean.is_empty()
    }

    /// 直接复用格图确认“首声母 + 一个完整音节”，包括 zh/ch/sh。
    /// 显式分隔和大写英文由原有路径处理，不能跨用户指定的边界。
    pub fn has_initial_then_syllable(&self) -> bool {
        let n = self.len();
        !self.has_exact_full_cover
            && (3..=8).contains(&n)
            && self.input.raw_no_apos.bytes().all(|b| b.is_ascii_lowercase())
            && self.edges_from[0].iter().any(|e| {
                let cut = e.end as usize;
                e.kind.is_abbrev() && cut + 2 <= n
                    && self.edges_from[cut].iter().any(|s| {
                        s.kind == EdgeKind::Exact && s.end as usize == n
                    })
            })
    }
}

fn technical_prefix(key: &str) -> Option<&'static str> {
    Some(match key {
        "app" => "App",
        "mac" => "Mac",
        "web" => "Web",
        "zip" => "ZIP",
        "apk" => "APK",
        "exe" => "EXE",
        "dll" => "DLL",
        "doc" => "DOC",
        _ => return None,
    })
}

/// 仅在全拼模式下用户亲手敲入撇号 `'` 切入（如 `kanxia'pr` / `xie'db` / `yong'ts`）时激活的
/// 常见技术与工程缩写规范表；无撇号普通中文输入绝不触发。
fn explicit_apostrophe_acronym(key: &str) -> Option<&'static str> {
    Some(match key {
        "pr" => "PR",
        "db" => "DB",
        "js" => "JS",
        "ts" => "TS",
        "ui" => "UI",
        "ux" => "UX",
        "qa" => "QA",
        "pm" => "PM",
        "hr" => "HR",
        "os" => "OS",
        "vr" => "VR",
        "ar" => "AR",
        "ip" => "IP",
        "id" => "ID",
        "io" => "IO",
        "ci" => "CI",
        "cd" => "CD",
        "mr" => "MR",
        "cr" => "CR",
        "ok" => "OK",
        "api" => "API",
        "sdk" => "SDK",
        "cli" => "CLI",
        "gui" => "GUI",
        "ide" => "IDE",
        "url" => "URL",
        "uri" => "URI",
        "sql" => "SQL",
        "gpu" => "GPU",
        "cpu" => "CPU",
        "ram" => "RAM",
        "ssd" => "SSD",
        "vpn" => "VPN",
        "pdf" => "PDF",
        "png" => "PNG",
        "svg" => "SVG",
        "usb" => "USB",
        "git" => "Git",
        "http" => "HTTP",
        "json" => "JSON",
        "yaml" => "YAML",
        "html" => "HTML",
        _ => return None,
    })
}

/// 检查技术前缀之后的中文全拼尾串是否为高频多字词，或以高频多字词开头（如 appzenmedabukai 中的 zenme）。
fn tail_starts_with_common_cn_phrase(tail: &str, dict: &TjDict) -> bool {
    if dict
        .lookup_phrase(tail, 1)
        .first()
        .is_some_and(|h| h.syl_count >= 2 && h.freq >= 1_000)
    {
        return true;
    }
    let Some(syls) = SyllableTable::global().segment_min_syllables(tail) else {
        return false;
    };
    if syls.len() < 2 {
        return false;
    }
    let mut prefix = String::with_capacity(tail.len().min(18));
    for (idx, syl) in syls.iter().take(3).enumerate() {
        prefix.push_str(syl);
        if idx >= 1
            && dict
                .lookup_phrase(&prefix, 1)
                .first()
                .is_some_and(|h| h.syl_count >= 2 && h.freq >= 1_000)
        {
            return true;
        }
    }
    false
}

fn splits_pinyin_after_initial(input: &NormalizedInput, start: usize, end: usize) -> bool {
    let n = input.clean.len();
    let syllable_start = start + 1;
    if end >= n
        || !(3..=6).contains(&(end - start))
        || !is_consonant_initial(input.clean.as_bytes()[start])
        || !is_consonant_initial(input.clean.as_bytes()[syllable_start])
        || !input.raw_no_apos[start..end].bytes().all(|b| b.is_ascii_lowercase())
    {
        return false;
    }
    (end + 1..=n.min(syllable_start + 6)).any(|to| {
        !input.crosses_soft_boundary(syllable_start, to)
            && SyllableTable::global().is_normal_syllable(&input.clean[syllable_start..to])
    })
}

fn check_exact_full_cover(edges_from: &[Vec<LatticeEdge>], n: usize) -> bool {
    if n == 0 {
        return true;
    }
    let mut reach = vec![false; n + 1];
    reach[0] = true;
    for i in 0..n {
        if !reach[i] {
            continue;
        }
        for e in &edges_from[i] {
            if e.kind == EdgeKind::Exact {
                reach[e.end as usize] = true;
            }
        }
    }
    reach[n]
}

fn is_high_freq_tail_completion(syl: &str) -> bool {
    matches!(
        syl,
        "de" | "di" | "da" | "do" | "du"
            | "wo" | "we" | "wa"
            | "le" | "la" | "li" | "lu"
            | "ma" | "me" | "mi" | "mo"
            | "ba" | "bu" | "bi" | "bo"
            | "ne" | "ni" | "na"
            | "ta" | "ti" | "tu"
            | "ge" | "gu" | "ga"
            | "he" | "ha" | "hu"
            | "ji" | "ju"
            | "qi" | "qu"
            | "xi" | "xu"
            | "fa" | "fu" | "fe"
            | "shi" | "shu" | "sha"
            | "zhi" | "zhe" | "zhu"
            | "chi" | "che" | "chu"
            | "zi" | "za" | "zu"
            | "ci" | "ca" | "cu"
            | "si" | "sa" | "su"
            | "yi" | "ya" | "ye" | "yu"
            | "ke" | "ka" | "ku"
            | "pa" | "pi" | "pu"
            | "re" | "ri" | "ru"
    )
}

/// 展开模糊音音节（19 项精细声母/韵母/整音节模糊音，有序、可单独开关）
fn expand_fuzzy_syllables(syl: &str, f: &FuzzyConfig) -> SmallVec<[String; 8]> {
    let mut out: SmallVec<[String; 8]> = SmallVec::new();

    // 整音节模糊音（hui = fei、huang = wang）
    if f.hui_fei {
        if syl == "hui" {
            out.push("fei".to_string());
        } else if syl == "fei" {
            out.push("hui".to_string());
        }
    }
    if f.huang_wang {
        if syl == "huang" {
            out.push("wang".to_string());
        } else if syl == "wang" {
            out.push("huang".to_string());
        }
    }

    let (init, fin) = split_initial_final(syl);
    let mut inits: SmallVec<[&str; 4]> = SmallVec::new();
    inits.push(init);
    match init {
        "z" if f.z_zh => inits.push("zh"),
        "zh" if f.z_zh => inits.push("z"),
        "c" if f.c_ch => inits.push("ch"),
        "ch" if f.c_ch => inits.push("c"),
        "s" if f.s_sh => inits.push("sh"),
        "sh" if f.s_sh => inits.push("s"),
        "l" => {
            if f.l_n {
                inits.push("n");
            }
            if f.r_l {
                inits.push("r");
            }
        }
        "n" if f.l_n => inits.push("l"),
        "r" if f.r_l => inits.push("l"),
        "f" if f.f_h => inits.push("h"),
        "h" if f.f_h => inits.push("f"),
        "k" if f.k_g => inits.push("g"),
        "g" if f.k_g => inits.push("k"),
        _ => {}
    }

    let mut fins: SmallVec<[&str; 4]> = SmallVec::new();
    fins.push(fin);
    match fin {
        "an" => {
            if f.an_ang {
                fins.push("ang");
            }
            if f.an_ai {
                fins.push("ai");
            }
        }
        "ang" if f.an_ang => fins.push("an"),
        "ai" if f.an_ai => fins.push("an"),
        "en" if f.en_eng => fins.push("eng"),
        "eng" => {
            if f.en_eng {
                fins.push("en");
            }
            if f.eng_ong {
                fins.push("ong");
            }
        }
        "ong" => {
            if f.eng_ong {
                fins.push("eng");
            }
            if f.un_ong {
                fins.push("un");
            }
        }
        "in" if f.in_ing => fins.push("ing"),
        "ing" if f.in_ing => fins.push("in"),
        "ian" if f.ian_iang => fins.push("iang"),
        "iang" if f.ian_iang => fins.push("ian"),
        "uan" if f.uan_uang => fins.push("uang"),
        "uang" if f.uan_uang => fins.push("uan"),
        "un" => {
            if f.un_ong {
                fins.push("ong");
            }
            if f.un_iong {
                fins.push("iong");
            }
        }
        "iong" if f.un_iong => fins.push("un"),
        _ => {}
    }

    for &i_str in &inits {
        for &f_str in &fins {
            if i_str == init && f_str == fin {
                continue;
            }
            let combined = format!("{i_str}{f_str}");
            if SyllableTable::global().is_normal_syllable(&combined)
                && !out.iter().any(|x| x == &combined)
            {
                out.push(combined);
            }
        }
    }
    out
}

/// 生成高质量 SmartTypo 纠错边：换位 / 漏字母 / QWERTY 邻键 / 重复多打
fn add_smart_typo_edges(
    input: &NormalizedInput,
    edges_from: &mut [Vec<LatticeEdge>],
    _cfg: &EngineConfig,
    has_exact_full_cover: bool,
) {
    let n = input.clean.len();
    let bytes = input.clean.as_bytes();
    let syl_tbl = SyllableTable::global();

    // Swap/Del 沿用原精确预算保证既有排序不漂移；TypoSub / TypoIns 使用独立配额，
    // 且优先覆盖标准最小切分音节，避免短假切片（如 ha）或漏字边把真正主音节的 1-edit 邻键（如 hao->gao/hai）饿死。
    let per_pos_cap = if has_exact_full_cover {
        _cfg.max_typo_edges_per_pos.min(6)
    } else {
        _cfg.max_typo_edges_per_pos.max(12)
    };
    let ins_cap = if has_exact_full_cover { 2 } else { 4 };
    let main_span_end: Vec<usize> = {
        let mut spans = vec![0usize; n];
        if let Some(parts) = syl_tbl.segment_min_syllables(&input.clean) {
            let mut pos = 0usize;
            for part in parts {
                let end = pos + part.len();
                if pos < n && end <= n && !input.crosses_soft_boundary(pos, end) {
                    spans[pos] = end;
                }
                pos = end;
            }
        }
        spans
    };

    for i in 0..n {
        if !bytes[i].is_ascii_lowercase() {
            continue;
        }
        let mut seen: FxHashSet<(usize, u16)> = FxHashSet::default();
        // 先标记已有 Exact 边，避免重复生成相同 (end, syllable)
        for e in &edges_from[i] {
            if e.syllable != SyllableId::INVALID {
                seen.insert((e.end as usize, e.syllable.0));
            }
        }

        let mut added = 0usize;
        let mut added_ins = 0usize;
        let max_end = (i + 6).min(n);

        // 1. 相邻换位 (TypoSwap): xiazia -> xia+zai, wodetain -> wo+de+tian, hzi -> zhi
        for end in (i + 2)..=max_end {
            if added >= per_pos_cap {
                break;
            }
            if !bytes[end - 1].is_ascii_lowercase() || input.crosses_soft_boundary(i, end) {
                break;
            }
            let slice = &bytes[i..end];
            if slice.len() > 6 {
                continue;
            }
            let mut buf = [0u8; 6];
            buf[..slice.len()].copy_from_slice(slice);
            for k in 0..(slice.len() - 1) {
                if buf[k] == buf[k + 1] {
                    continue;
                }
                buf.swap(k, k + 1);
                if let Ok(s) = std::str::from_utf8(&buf[..slice.len()]) {
                    let canon = canonicalize_syllable(s);
                    if syl_tbl.is_normal_syllable(canon) {
                        if let Some(sid) = syl_tbl.lookup(canon) {
                            if seen.insert((end, sid.0)) {
                                edges_from[i].push(LatticeEdge {
                                    start: i as u16,
                                    end: end as u16,
                                    syllable: sid,
                                    text: canon.to_string(),
                                    kind: EdgeKind::TypoSwap,
                                    extra_penalty: 0.0,
                                });
                                added += 1;
                            }
                        }
                    }
                }
                buf.swap(k, k + 1);
            }
        }

        // 2. 漏打字母 (TypoDel): niho -> nihao, zheg -> zhege, zongguo -> zhongguo, weijn -> wenjian, dans -> danshi
        const INSERT_CANDIDATES: &[u8] = b"hngaeuio";
        for end in (i + 2)..=max_end.min(i + 5) {
            if added >= per_pos_cap {
                break;
            }
            if !bytes[end - 1].is_ascii_lowercase() || input.crosses_soft_boundary(i, end) {
                break;
            }
            let slice = &bytes[i..end];
            let len = slice.len();
            if len >= 6 {
                continue;
            }
            // 若该段本身已经是一个完整常见音节且非 z/c/s 漏 h 或 n 漏 g，避免过度展开
            let piece_str = &input.clean[i..end];
            let is_exact_syl = syl_tbl.is_normal_syllable(piece_str);

            let mut buf = [0u8; 7];
            for pos in 1..=len {
                for &ins in INSERT_CANDIDATES {
                    // 若原串本身是精确音节，只允许极常见漏打：
                    // - 平翘舌漏 h (z/c/s + h)、前后鼻音漏 g (n + g)、ao 漏 a (ho -> hao)
                    // - 韵腹介音漏 a (un->uan 如 xihun->喜欢、in->ian 如 wenjin->文件/shijin->时间、ing->iang)
                    // - 末尾漏单韵母 (gongzu -> gongzuo)
                    if is_exact_syl {
                        let is_zh_drop = pos == 1
                            && ins == b'h'
                            && matches!(slice[0], b'z' | b'c' | b's');
                        let is_ng_drop = pos == len && ins == b'g' && slice[len - 1] == b'n';
                        // 常见漏韵尾 n：严格限定高频漏 n 音节（she->shen 什么、re->ren 人民、me->men 我们），
                        // 仅在短输入且不抢占其他音节配额时放行，彻底避免挤压 zheg->zhege、nihao->您好、hellooww 等路径。
                        let is_n_drop = n <= 10
                            && len >= 2
                            && pos == len
                            && ins == b'n'
                            && matches!(piece_str, "she" | "re" | "me")
                            && (end == n || is_consonant_initial(bytes[end]));
                        let is_ao_drop =
                            pos == len - 1 && ins == b'a' && slice[len - 1] == b'o'; // ho -> hao (niho)
                        let is_medial_a_drop = ins == b'a'
                            && ((len >= 3
                                && pos == len - 1
                                && matches!(slice[len - 2], b'u' | b'i')
                                && slice[len - 1] == b'n')
                                || (len >= 4
                                    && pos == len - 2
                                    && slice[len - 3] == b'i'
                                    && slice[len - 2] == b'n'
                                    && slice[len - 1] == b'g'));
                        let is_tail_vowel = end == n && pos == len && matches!(ins, b'e' | b'i' | b'a' | b'u' | b'o');
                        // 常见句中漏介音/尾韵母：yo -> you、u -> uo/ui、i -> ai/ei、o -> ou
                        let is_yo_you = piece_str == "yo" && pos == 2 && ins == b'u';
                        let is_common_vowel_drop = !has_exact_full_cover
                            && ((slice[len - 1] == b'u' && pos == len && matches!(ins, b'o' | b'i'))
                                || (slice[len - 1] == b'i'
                                    && pos == len - 1
                                    && matches!(ins, b'a' | b'e'))
                                || (slice[len - 1] == b'o' && pos == len && ins == b'u'));
                        if !(is_zh_drop
                            || is_ng_drop
                            || is_n_drop
                            || is_ao_drop
                            || is_medial_a_drop
                            || is_tail_vowel
                            || is_yo_you
                            || is_common_vowel_drop)
                        {
                            continue;
                        }
                    }
                    buf[..pos].copy_from_slice(&slice[..pos]);
                    buf[pos] = ins;
                    buf[pos + 1..len + 1].copy_from_slice(&slice[pos..]);
                    if let Ok(s) = std::str::from_utf8(&buf[..len + 1]) {
                        let canon = canonicalize_syllable(s);
                        if syl_tbl.is_normal_syllable(canon) {
                            if let Some(sid) = syl_tbl.lookup(canon) {
                                if seen.insert((end, sid.0)) {
                                    // 平翘舌漏 h 或结尾漏单字母惩罚稍轻
                                    let extra = if pos == 1 && ins == b'h' { 0.0 } else { 0.3 };
                                    edges_from[i].push(LatticeEdge {
                                        start: i as u16,
                                        end: end as u16,
                                        syllable: sid,
                                        text: canon.to_string(),
                                        kind: EdgeKind::TypoDel,
                                        extra_penalty: extra,
                                    });
                                    added += 1;
                                    if added >= per_pos_cap {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                if added >= per_pos_cap {
                    break;
                }
            }
            // 2.5 漏双元音介音 / 声母+鼻尾压缩纠错（仅当输入无精确全拼覆盖且短输入 <= 10 时启用，零额外干扰）：
            // - 如 weijn (we + ijn -> wen + jian -> 文件)、shijn/shjn -> 时间、tijn/tjn -> 条件、kjn -> 看见、djn -> 点击/地点
            if !has_exact_full_cover && n <= 10 && added < per_pos_cap {
                // (a) 2 字母「辅音声母 + n」补高频双元音介音 ia/ua（如 jn -> jian, qn -> qian, xn -> xian, tn -> tian, dn -> dian）
                if i + 2 <= n
                    && !input.crosses_soft_boundary(i, i + 2)
                    && bytes[i + 1] == b'n'
                    && matches!(
                        bytes[i],
                        b'j' | b'q' | b'x' | b't' | b'd' | b'l' | b'b' | b'p' | b'm'
                    )
                {
                    let cand = format!("{}ian", bytes[i] as char);
                    if let Some(sid) = syl_tbl.lookup(&cand) {
                        if seen.insert((i + 2, sid.0)) {
                            edges_from[i].push(LatticeEdge {
                                start: i as u16,
                                end: (i + 2) as u16,
                                syllable: sid,
                                text: cand,
                                kind: EdgeKind::TypoDel,
                                extra_penalty: 1.4,
                            });
                            added += 1;
                        }
                    }
                }
                // (b) 3 字母「i + 辅音声母 + n」（如 weijn 中的 ijn -> jian，键序抢按+漏介音 a）
                if i + 3 <= n
                    && added < per_pos_cap
                    && !input.crosses_soft_boundary(i, i + 3)
                    && bytes[i] == b'i'
                    && bytes[i + 2] == b'n'
                    && matches!(
                        bytes[i + 1],
                        b'j' | b'q' | b'x' | b't' | b'd' | b'l' | b'b' | b'p' | b'm'
                    )
                {
                    let cand = format!("{}ian", bytes[i + 1] as char);
                    if let Some(sid) = syl_tbl.lookup(&cand) {
                        if seen.insert((i + 3, sid.0)) {
                            edges_from[i].push(LatticeEdge {
                                start: i as u16,
                                end: (i + 3) as u16,
                                syllable: sid,
                                text: cand,
                                kind: EdgeKind::TypoDel,
                                extra_penalty: 1.6,
                            });
                            added += 1;
                        }
                    }
                }
            }
        }

        // 2.6 高频翘舌韵母缩略容错（仅非精确覆盖下触发，救活 mingtianwanshg->明天晚上、womashgdao->我马上到 等）
        if !has_exact_full_cover && i + 3 <= n && !input.crosses_soft_boundary(i, i + 3) {
            let tri = &input.clean[i..i + 3];
            let targets: &[&str] = match tri {
                "shg" => &["shang"],
                "zhg" => &["zhang", "zhong"],
                "chg" => &["chang", "cheng"],
                "shn" => &["shen", "shan"],
                "zhn" => &["zhen", "zhan"],
                "chn" => &["chen", "chan"],
                _ => &[],
            };
            for &canon in targets {
                if let Some(sid) = syl_tbl.lookup(canon) {
                    if seen.insert((i + 3, sid.0)) {
                        edges_from[i].push(LatticeEdge {
                            start: i as u16,
                            end: (i + 3) as u16,
                            syllable: sid,
                            text: canon.to_string(),
                            kind: EdgeKind::TypoDel,
                            extra_penalty: 0.3,
                        });
                        added += 1;
                    }
                }
            }
        }

        // 3. QWERTY 邻键替换 (TypoSub): mihao -> nihao, dengln -> denglu, nihaoxiao -> nigaoxiao/nihaixiao
        // 优先为主切分完整音节（如 hao）生成合法 1-edit 邻键（独立配额，不被短切片 ha 或 TypoDel 饿死）；
        // 其余非主切分 span 从长到短在剩余预算内补充。
        let mut emit_sub_for_end = |end: usize, cap: usize, counter: &mut usize| {
            if *counter >= cap
                || end > max_end
                || end < i + 2
                || !bytes[end - 1].is_ascii_lowercase()
                || input.crosses_soft_boundary(i, end)
            {
                return;
            }
            let slice = &bytes[i..end];
            let len = slice.len();
            if len > 6 {
                return;
            }
            let mut buf = [0u8; 6];
            buf[..len].copy_from_slice(slice);
            for k in 0..len {
                let orig = buf[k];
                for &nb in qwerty_neighbors(orig) {
                    buf[k] = nb;
                    if let Ok(s) = std::str::from_utf8(&buf[..len]) {
                        let canon = canonicalize_syllable(s);
                        if syl_tbl.is_normal_syllable(canon) {
                            if let Some(sid) = syl_tbl.lookup(canon) {
                                if seen.insert((end, sid.0)) {
                                    edges_from[i].push(LatticeEdge {
                                        start: i as u16,
                                        end: end as u16,
                                        syllable: sid,
                                        text: canon.to_string(),
                                        kind: EdgeKind::TypoSub,
                                        extra_penalty: key_substitution_extra_cost(orig, nb),
                                    });
                                    *counter += 1;
                                    if *counter >= cap {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                buf[k] = orig;
                if *counter >= cap {
                    break;
                }
            }
        };

        let main_end = main_span_end[i];
        if main_end >= i + 2 && main_end <= max_end {
            let main_sub_cap = if has_exact_full_cover { 8 } else { per_pos_cap };
            let mut added_main_sub = 0usize;
            emit_sub_for_end(main_end, main_sub_cap, &mut added_main_sub);
        }
        let mut added_sub = if has_exact_full_cover { added } else { 0 };
        let sub_cap = per_pos_cap;
        for end in ((i + 2)..=max_end).rev() {
            if end == main_end {
                continue;
            }
            if added_sub >= sub_cap {
                break;
            }
            emit_sub_for_end(end, sub_cap, &mut added_sub);
        }

        // 4. 重复多打/误碰多余字母 (TypoIns): nihaao -> nihao, zhonggguo -> zhongguo, haop -> hao
        for end in (i + 3)..=(i + 7).min(n) {
            if added_ins >= ins_cap {
                break;
            }
            if !bytes[end - 1].is_ascii_lowercase() || input.crosses_soft_boundary(i, end) {
                break;
            }
            let slice = &bytes[i..end];
            let len = slice.len();
            let mut buf = [0u8; 7];
            for k in 0..len {
                if added_ins >= ins_cap {
                    break;
                }
                let is_dup = (k + 1 < len && slice[k] == slice[k + 1])
                    || (k > 0 && slice[k] == slice[k - 1]);
                // 精确覆盖下仅消重复键；非精确覆盖下禁止删首辅音（防吞 wding/nbang）与串尾非重复末键（防 chanpnm 吞 m 变「产品」）
                if !is_dup && (has_exact_full_cover || k == 0 || (k == len - 1 && end == n)) {
                    continue;
                }
                buf[..k].copy_from_slice(&slice[..k]);
                buf[k..len - 1].copy_from_slice(&slice[k + 1..]);
                if let Ok(s) = std::str::from_utf8(&buf[..len - 1]) {
                    let canon = canonicalize_syllable(s);
                    if syl_tbl.is_normal_syllable(canon) {
                        if let Some(sid) = syl_tbl.lookup(canon) {
                            if seen.insert((end, sid.0)) {
                                edges_from[i].push(LatticeEdge {
                                    start: i as u16,
                                    end: end as u16,
                                    syllable: sid,
                                    text: canon.to_string(),
                                    kind: EdgeKind::TypoIns,
                                    extra_penalty: if is_dup { -0.5 } else { 0.5 },
                                });
                                added_ins += 1;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// 针对长精确句（`n > 10 && has_exact_full_cover`）仅在相邻同字母重复处（如 `woomen` / `zheege` / `taamen`）
/// 生成极低开销的 `TypoIns` 消重边，避免连按相同元音被硬切出「我+哦+们」或「我+我们」。
fn add_dup_ins_only_edges(input: &NormalizedInput, edges_from: &mut [Vec<LatticeEdge>]) {
    let syl_tbl = SyllableTable::global();
    let bytes = input.clean.as_bytes();
    let n = bytes.len();
    if !bytes.windows(2).any(|w| w[0] == w[1] && w[0].is_ascii_lowercase()) {
        return;
    }
    for i in 0..n {
        if !bytes[i].is_ascii_lowercase() {
            continue;
        }
        let mut seen: SmallVec<[(usize, u16); 8]> = SmallVec::new();
        for end in (i + 3)..=(i + 7).min(n) {
            if !bytes[end - 1].is_ascii_lowercase() || input.crosses_soft_boundary(i, end) {
                break;
            }
            let slice = &bytes[i..end];
            let len = slice.len();
            if !slice.windows(2).any(|w| w[0] == w[1]) {
                continue;
            }
            let mut buf = [0u8; 7];
            for k in 0..len {
                let is_dup = (k + 1 < len && slice[k] == slice[k + 1])
                    || (k > 0 && slice[k] == slice[k - 1]);
                if !is_dup {
                    continue;
                }
                buf[..k].copy_from_slice(&slice[..k]);
                buf[k..len - 1].copy_from_slice(&slice[k + 1..]);
                if let Ok(s) = std::str::from_utf8(&buf[..len - 1]) {
                    let canon = canonicalize_syllable(s);
                    if syl_tbl.is_normal_syllable(canon) {
                        if let Some(sid) = syl_tbl.lookup(canon) {
                            if !seen.contains(&(end, sid.0)) {
                                seen.push((end, sid.0));
                                edges_from[i].push(LatticeEdge {
                                    start: i as u16,
                                    end: end as u16,
                                    syllable: sid,
                                    text: canon.to_string(),
                                    kind: EdgeKind::TypoIns,
                                    extra_penalty: -0.5,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tj_dict::{DictBuildInput, DictBuilder};

    #[test]
    fn test_soft_apostrophe_and_smart_typo() {
        let dict = TjDict::from_bytes(DictBuilder::build_bytes(DictBuildInput::default()).unwrap(), false).unwrap();
        let cfg = EngineConfig::default();

        // xi'an 不能生成跨撇号的 xian 单音节，但保留 xi 和 an
        let lat = SpellingLattice::build("xi'an", &dict, &cfg);
        assert!(lat.edges_from[0].iter().any(|e| e.text == "xi" && e.end == 2));
        assert!(!lat.edges_from[0].iter().any(|e| e.text == "xian" && e.end == 4));
        assert!(lat.edges_from[2].iter().any(|e| e.text == "an" && e.end == 4));

        // mihao 应生成 TypoSub 边 ni (0..2)
        let lat2 = SpellingLattice::build("mihao", &dict, &cfg);
        assert!(lat2.edges_from[0].iter().any(|e| e.text == "ni" && e.kind == EdgeKind::TypoSub));

        // xiazia 应生成 TypoSwap 边 zai (3..6)
        let lat3 = SpellingLattice::build("xiazia", &dict, &cfg);
        assert!(lat3.edges_from[3].iter().any(|e| e.text == "zai" && e.kind == EdgeKind::TypoSwap));

        // nihaoxiao 在主切分音节 hao (2..5) 上应召回 gao / hai 邻键边，不被短切片 ha 饿死
        let lat4 = SpellingLattice::build("nihaoxiao", &dict, &cfg);
        assert!(lat4.edges_from[2]
            .iter()
            .any(|e| e.text == "gao" && e.end == 5 && e.kind == EdgeKind::TypoSub));
        assert!(lat4.edges_from[2]
            .iter()
            .any(|e| e.text == "hai" && e.end == 5 && e.kind == EdgeKind::TypoSub));
    }
}
