pub mod composer;
pub mod engloss;
pub mod format;
pub mod lunar;
mod families;
mod quality;
mod display_quality;
mod compact;
mod guesses;
pub use compact::compact_page_size;
pub use guesses::finalize_pinyin;
#[doc(hidden)]
pub mod quality_features;
mod mixed_initials;
mod chat_initials;
mod compound;
mod context;
pub use context::supports_deferred_initials;
mod neural;
mod neural_policy;
pub mod nnlm_fusion;
mod slots;
pub mod s2t;
pub mod umode;
pub mod vmode;

pub use composer::{CandidateComposer, ComposeContext, ComposerPolicy};
pub use neural_policy::NeuralRerankPolicy;

use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use tj_core::{Candidate, CandidateSource, EdgeKind, EngineConfig, PathEvidence, PathStep, WordFlags};
use tj_dict::TjDict;
use tj_ranker::HEAD_SIZE;
use tj_userdb::UserDb;

/// 纯展示层过滤与首屏配方链（绝不修改任何解码分数，仅做确定性去重、收席、屏蔽与轻辅助注入）
pub struct CandidateFilter;

impl CandidateFilter {
    pub fn apply(
        candidates: Vec<Candidate>,
        raw_input: &str,
        clean_input: &str,
        dict: &TjDict,
        userdb: &UserDb,
        cfg: &EngineConfig,
    ) -> Vec<Candidate> {
        Self::apply_with_policy(
            candidates,
            raw_input,
            clean_input,
            dict,
            userdb,
            cfg,
            &ComposerPolicy::default(),
        )
    }

    pub fn apply_with_policy(
        candidates: Vec<Candidate>,
        raw_input: &str,
        clean_input: &str,
        dict: &TjDict,
        userdb: &UserDb,
        cfg: &EngineConfig,
        policy: &ComposerPolicy,
    ) -> Vec<Candidate> {
        Self::apply_with_policy_inner(
            candidates,
            raw_input,
            clean_input,
            dict,
            userdb,
            cfg,
            policy,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_with_policy_inner(
        mut candidates: Vec<Candidate>,
        raw_input: &str,
        clean_input: &str,
        dict: &TjDict,
        userdb: &UserDb,
        cfg: &EngineConfig,
        policy: &ComposerPolicy,
        apply_family_group: bool,
    ) -> Vec<Candidate> {
        let input_len = clean_input.len();

        // 0. V 模式计算器 / 人民币大写 / 日期时间（如 v12*3, v100.5, v2026.12.6, v14:30）
        if cfg.enable_v_mode && raw_input.starts_with('v') && raw_input.len() >= 2 {
            let v_cands = vmode::eval_v_mode(&raw_input[1..], raw_input.len());
            if !v_cands.is_empty() {
                return v_cands;
            }
        }

        // 0.2 智能格式补全（邮箱 wotrix@foxmail.com、网址 github.com / https://、文件扩展名 readme.md）
        if cfg.enable_smart_format {
            if let Some(fmt_cands) = format::eval_smart_format(raw_input, raw_input.len()) {
                return fmt_cands;
            }
        }

        // 0.5 U 模式部件拆字（如 uniuniuniu -> 犇, ushuishuishui -> 淼, ujiji -> 喆, ubaishao -> 的）
        // - 仅在命中拆字部件表时激活；未命中（如 ubuntu/url/user）无缝回退正常解码；
        // - 保护高置信 U 开头中英混输词（如 upan -> U盘）与全覆盖精确英文词（如 update/upload/unit）不被拆字前缀抢占 Top-1！
        if cfg.enable_u_mode
            && raw_input.starts_with('u')
            && raw_input.len() >= 2
            && raw_input.bytes().all(|b| b.is_ascii_lowercase())
        {
            let mut u_cands = umode::eval_u_mode(&raw_input[1..], raw_input.len());
            if !u_cands.is_empty() {
                let top_is_protected_u_word = candidates.first().is_some_and(|c| {
                    c.is_full_coverage(input_len)
                        && ((c.source == CandidateSource::English
                            && c.steps.first().is_some_and(|s| s.freq >= 500))
                            || (c.steps.len() <= 2
                                && c.text.starts_with(['U', 'u'])
                                && c.text.chars().any(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))))
                });
                if top_is_protected_u_word {
                    let mut merged = Vec::with_capacity(20);
                    for c in candidates {
                        if c.is_full_coverage(input_len)
                            && (c.source == CandidateSource::English
                                || c.text.starts_with(['U', 'u']))
                            && !merged.iter().any(|m: &Candidate| m.text == c.text)
                        {
                            merged.push(c);
                            if merged.len() >= 4 {
                                break;
                            }
                        }
                    }
                    for u in u_cands {
                        if !merged.iter().any(|m| m.text == u.text) {
                            merged.push(u);
                            if merged.len() >= 20 {
                                break;
                            }
                        }
                    }
                    return merged;
                }
                // 若同时存在精确英文词（如 up/ui），保留在拆字候选之后不丢失
                for c in candidates {
                    if c.source == CandidateSource::English
                        && !u_cands.iter().any(|u| u.text == c.text)
                    {
                        u_cands.push(c);
                        if u_cands.len() >= 20 {
                            break;
                        }
                    }
                }
                return u_cands;
            }
        }

        let blocked = userdb.blocked_for(clean_input);
        // 简体模式（traditional_mode=false）下屏蔽词典/语料混入的繁体专用字（如 ke'yi'me 的「可以麼」），
        // 与主流拼音输入法一致；用户词库/置顶/自定义短语显式保留，繁体模式由步骤 7 统一转换展示。
        let hide_traditional = !cfg.traditional_mode;
        candidates.retain(|c| {
            !blocked.contains(&c.text)
                && !has_unrenderable_ext_han(&c.text)
                && (!hide_traditional
                    || c.source == CandidateSource::UserDict
                    || c.flags.contains(WordFlags::PINNED)
                    || c.flags.contains(WordFlags::USER)
                    || !c.text.chars().any(s2t::is_traditional_only))
        });
        slots::deduplicate(&mut candidates);

        // 用户明确标出的英文尾段优先于擅自改键的首选（shejiUI → 设计UI）。
        if candidates.first().is_some_and(|c| c.evidence.edits.total_typos() > 0)
            && (raw_input.contains('\'') || raw_input.bytes().any(|b| b.is_ascii_uppercase()))
        {
            prefer_explicit_acronym(&mut candidates, raw_input, input_len);
        }

        // 2.5 强凑伪整句垃圾清理 + 侵入式伪中英混输清理：
        // (a) 当 Top-1 为精确英文词（非合法全拼输入）时，清除所有靠简拼/错拼多段硬凑出的伪中文句（如 hello->合理咯、sorry->是哦仍然有、world->我扔了的）；
        // (b) 通用清理：带有多处编辑且词间几乎零共现，或纯中文长句中断崖落后的零共现拼凑死句（如 我是鬼自上、我们惨家、这个手机很号）；
        // (c) 纯小写无撇号输入且 Top-1 为纯净纯汉字时，清除被合法拼音撞车或尾声母吞并硬插进来的伪英文混搭（如 我是GUI自上、在卧室GUI自上、taxi缓慢跑、拘役fans）。
        if candidates.len() > 1 {
            prune_intrusive_pinyin_english_mix(&mut candidates, raw_input, clean_input);
            prune_forced_garbage_sentences(&mut candidates, raw_input, clean_input);
        }

        // 3. 长句严格前缀碎片折叠（Top-1 覆盖整串时，仅保留前 max_strict_prefixes 个词边界前缀作为逃生口）
        if candidates.len() > 2 {
            collapse_strict_prefixes(&mut candidates, input_len, cfg.max_strict_prefixes);
        }

        if apply_family_group {
            families::group(&mut candidates, input_len);
        }
        if candidates.len() > 5 && input_len >= 3 {
            prune_cartesian_two_char_noise(&mut candidates, input_len);
            prune_cartesian_multi_single_noise(&mut candidates, input_len);
        }

        // 同一段自动识别的英文后缀在首页最多占两席。显式大小写、撇号和置顶顺位优先。
        if input_len >= 3 && raw_input.bytes().all(|b| b.is_ascii_lowercase()) {
            defer_repeated_english_tails(&mut candidates, input_len);
        }

        // 5.5 多音节首屏单字配额治理（按输入长度阶梯递减：越长越聚焦整句，同时保留展开与翻页动态单字流）
        if candidates.len() > 4 && input_len >= 6 {
            let single_cap = adaptive_first_page_single_cap(
                &candidates,
                input_len,
                policy.first_page_partial_single_cap,
            );
            cap_first_page_partial_single_chars(&mut candidates, input_len, HEAD_SIZE, single_cap);
            ensure_long_sentence_short_prefix(&mut candidates, input_len);
        }

        if cfg.typo_enabled() && raw_input == clean_input {
            prefer_corrected_homophone(&mut candidates, input_len);
        }

        // 6. 温和的符号 / 颜文字 / Emoji 轻量多态注入：
        // - 严格仅在「精确全拼单步词」（无简拼、无错拼、无多步整句）时触发，杜绝 hs/wx/gj/wanshangyao 误注符号；
        // - 优先把前排位置留给完整中文同音词（完整同音词 >= 4 时退至 #5 起，防按数字键 2/3/4 误上符号）；
        // - 单次最多注入 2 条互补形态，绝不刷屏挤占正常中文候选。
        if (cfg.enable_emoji_hint || cfg.enable_kaomoji_hint)
            && !candidates.is_empty()
            && input_len >= 2
            && input_len <= 20
        {
            let mut best_hit: Option<(usize, u32, Vec<(String, u32)>)> = None;
            for idx in 0..candidates.len().min(6) {
                let c = &candidates[idx];
                if !c.is_full_coverage(input_len)
                    || c.source == CandidateSource::JianpinDict
                    || c.evidence.edits.total_typos() > 0
                    || c.evidence.edits.abbrev > 0
                    || c.evidence.edits.zh_ch_sh_abbrev > 0
                    || c.evidence.edits.incomplete_tail > 0
                {
                    continue;
                }
                // 优先要求单步词典精确词；若因多步路径合并导致 steps.len() > 1，
                // 仅当词典确有收录该全拼整词（2~4 字）时才兜底放行，杜绝多步整句误注表情。
                if c.steps.len() != 1 {
                    let char_cnt = c.text.chars().count();
                    let in_dict = (2..=4).contains(&char_cnt)
                        && dict.phrase_span(clean_input).is_some_and(|(start, count)| {
                            (start..start + count.min(64)).any(|i| {
                                dict.phrase_entry_at(i)
                                    .is_some_and(|entry| entry.word == c.text)
                            })
                        });
                    if !in_dict {
                        continue;
                    }
                }
                let raw_syms = dict.lookup_symbols(&c.text, 6);
                if raw_syms.is_empty() {
                    continue;
                }
                let mut picked: Vec<(String, u32)> = Vec::with_capacity(2);
                // 仅当前排已有 >= 3 个高竞争完整同音中文词时才收缩为 1 条符号；
                // 若仅 1~2 个常用同音词（如 nihao 仅「你好 / 泥嚎」，第 3 名「拟好」落后 >7 分），
                // 保持 max_pick = 2 以同时展现「颜文字 + 互补 Emoji」双形态（如 (｡･ω･)ﾉﾞ + 👋）。
                let close_runner_up_for_cap = idx == 0
                    && candidates.len() >= 3
                    && candidates[1].is_full_coverage(input_len)
                    && candidates[2].is_full_coverage(input_len)
                    && candidates[2].source != CandidateSource::English
                    && candidates[2].source != CandidateSource::EmojiOrSymbol
                    && (candidates[0].score() - candidates[1].score()) < 2.2
                    && (candidates[0].score() - candidates[2].score()) < 2.0;
                let max_pick = if idx == 0 && close_runner_up_for_cap {
                    1
                } else if idx <= 2 {
                    2
                } else {
                    1
                };
                let mut eligible: Vec<(&str, u32)> = Vec::new();
                for sym in raw_syms {
                    if !cfg.enable_emoji_hint && is_emoji_symbol(sym.symbol) {
                        continue;
                    }
                    if !cfg.enable_kaomoji_hint && is_kaomoji_symbol(sym.symbol) {
                        continue;
                    }
                    if blocked.contains(sym.symbol)
                        || candidates.iter().any(|c| c.text == sym.symbol)
                        || eligible.iter().any(|(s, _)| *s == sym.symbol)
                    {
                        continue;
                    }
                    eligible.push((sym.symbol, sym.freq));
                }
                if let Some(&(first_s, first_f)) = eligible.first() {
                    picked.push((first_s.to_string(), first_f));
                    if max_pick >= 2 {
                        let is_pure_emoji = |s: &str| s.chars().count() <= 3 && is_emoji_symbol(s);
                        let first_is_emo = is_pure_emoji(first_s);
                        let first_is_kao = !first_is_emo && first_s.chars().count() >= 3;
                        // 优先补 1 条互补形态（如颜文字 + 纯 Emoji，keai -> (*╹▽╹*) + 🥰、leimu -> (ಥ_ಥ) + 🥹）
                        let second = eligible
                            .iter()
                            .skip(1)
                            .find(|&&(s, f)| {
                                f >= 1800
                                    && ((first_is_kao && is_pure_emoji(s))
                                        || (first_is_emo && !is_pure_emoji(s) && s.chars().count() >= 3))
                            })
                            .or_else(|| eligible.iter().skip(1).find(|&&(_, f)| f >= 2400));
                        if let Some(&(s2, f2)) = second {
                            picked.push((s2.to_string(), f2));
                        }
                    }
                }
                if let Some(&(_, top_freq)) = picked.first() {
                    if idx == 0 {
                        best_hit = Some((idx, top_freq, picked));
                        break;
                    }
                    let replace = match &best_hit {
                        None => true,
                        Some((_, prev_freq, _)) => top_freq > *prev_freq,
                    };
                    if replace {
                        best_hit = Some((idx, top_freq, picked));
                    }
                }
            }
            if let Some((hit_idx, _, picked_syms)) = best_hit {
                let top_end = candidates[hit_idx].end;
                let top_cn_score = candidates[0].score();
                let exact_cn_prefix = candidates
                    .iter()
                    .take(policy.symbol_min_slot)
                    .enumerate()
                    .take_while(|&(i, c)| {
                        c.is_full_coverage(input_len)
                            && c.source != CandidateSource::English
                            && c.source != CandidateSource::EmojiOrSymbol
                            && (i < 2
                                || c.score() >= top_cn_score - 6.8
                                || c.steps.first().is_some_and(|s| s.freq >= 800))
                    })
                    .count();
                // 完整同音词较多时退至 symbol_min_slot（#5 起），完整同音词不足或后续为断崖低频弱词（如 拟好 f=576）时紧跟常用中文词后（至少留前 2 席）
                let min_slot = exact_cn_prefix.clamp(2, policy.symbol_min_slot);
                let mut insert_pos = if hit_idx < min_slot {
                    min_slot.min(candidates.len())
                } else {
                    (hit_idx + 1).min(candidates.len())
                };
                // 保护停顿/漏打单字母纠错词稳留 Top-3：若插槽位置会将其挤到 #4 及之后，则符号退让至其后
                if let Some(del_pos) = candidates.iter().take(3).position(|c| {
                    c.is_full_coverage(input_len)
                        && c.evidence.edits.typo_del == 1
                        && c.evidence.edits.total_typos() == 1
                }) {
                    if insert_pos <= del_pos && del_pos == 2 {
                        insert_pos = 3.min(candidates.len());
                    }
                }
                for (sym_str, sym_freq) in picked_syms {
                    let mut steps = SmallVec::new();
                    steps.push(PathStep {
                        start: 0,
                        end: top_end,
                        pinyin: clean_input.to_string(),
                        word: sym_str.clone(),
                        kind: EdgeKind::Literal,
                        freq: sym_freq,
                    });
                    let sym_cand = Candidate {
                        text: sym_str,
                        start: 0,
                        end: top_end,
                        steps,
                        source: CandidateSource::EmojiOrSymbol,
                        flags: WordFlags::EMOJI,
                        evidence: PathEvidence::default(),
                        comment: None,
                    };
                    let pos = insert_pos.min(candidates.len());
                    candidates.insert(pos, sym_cand);
                    insert_pos = pos + 1;
                }
            }
        }

        // 6.5 日期 / 时间 / 星期（含相对日期）与内置功能面板图标入口：
        // 对标微信输入法：第 1 位保持正常中文词（如「日期」「时间」「符号」），第 2 位插入带线框图标的功能入口，
        // 选中后原地展开竖向多格式菜单（含农历干支）或直达对应内置面板，绝不抢占中文 Top-1！
        if !candidates.is_empty() {
            let mut action_cands = Vec::new();
            if cfg.enable_datetime_shortcut {
                action_cands.extend(vmode::eval_datetime_shortcuts(clean_input, input_len));
            }
            action_cands.extend(vmode::eval_panel_shortcuts(clean_input, input_len));
            if !action_cands.is_empty() {
                let mut pos = 1.min(candidates.len());
                for ac in action_cands {
                    let dup_action = candidates
                        .iter()
                        .any(|c| c.comment.is_some() && c.comment == ac.comment);
                    if !dup_action && !blocked.contains(&ac.text) {
                        candidates.insert(pos, ac);
                        pos += 1;
                    }
                }
            }
        }

        slots::add_shortcuts(&mut candidates, userdb, clean_input);
        slots::restore_pins(&mut candidates, userdb, clean_input, false);

        let cap = cfg.max_candidates.max(policy.min_batch_cap);
        candidates.truncate(cap);

        // 7. 通用繁体模式（OpenCC s2t）：仅转换展示与上屏文本，保持 steps 内部简体以便 UserDb / LM 跨模式记忆一致
        if cfg.traditional_mode {
            Self::convert_traditional_in_place(&mut candidates);
        }

        // 8. 可选英文候选精简中文释义注释（基于 MIT ECDICT 全量零拷贝 mmap 词表，开启后零额外堆内存）
        //    覆盖首屏及翻页前 36 个候选中的所有纯英文词（不再截断在第 4 个，确保 9 候选页全部英文词均有释义！）
        if cfg.enable_en_gloss {
            for c in candidates.iter_mut().take(36) {
                if c.comment.is_none()
                    && c.text.len() >= 2
                    && c.text.bytes().all(|b| b.is_ascii_alphabetic())
                    && matches!(
                        c.source,
                        CandidateSource::English | CandidateSource::Special | CandidateSource::Sentence
                    )
                {
                    if let Some(gloss) = engloss::lookup(&c.text) {
                        c.comment = Some(gloss.to_string());
                    }
                }
            }
        }

        // 9. 纠错 / 模糊音候选自动显示正确拼音（浅色小字注释，如 niho -> 你好 ni hao、dengln -> 登录 deng lu）
        //    仅在候选确实发生了错拼纠错或模糊音替换、且正确读音与用户输入不同时展示，正常打对的词绝不多此一举！
        if cfg.show_correction_pinyin {
            let syl_tbl = tj_core::SyllableTable::global();
            for c in candidates.iter_mut().take(16) {
                if c.comment.is_some()
                    || !c.is_full_coverage(input_len)
                    || matches!(
                        c.source,
                        CandidateSource::English
                            | CandidateSource::EmojiOrSymbol
                            | CandidateSource::Special
                    )
                {
                    continue;
                }
                if c.evidence.edits.total_typos() == 0 && c.evidence.edits.fuzzy == 0 {
                    continue;
                }
                let mut syls: Vec<String> = Vec::new();
                for s in &c.steps {
                    if s.pinyin.is_empty() {
                        continue;
                    }
                    let word_chars = s.word.chars().count();
                    let raw_parts: Vec<&str> = s
                        .pinyin
                        .split(|ch| ch == '\'' || ch == ' ')
                        .filter(|seg| !seg.is_empty())
                        .collect();
                    // 若步内自带撇号且切分音节数与汉字数一致，直接采用；
                    // 若存在伪撇号（如 ga'o'hao 对应 2 字「搞好」、zhong'hu'o 对应 2 字「重活」），
                    // 去撇号后按最小合法音节重切，彻底消除 `ga o` / `hu o` / `xu e` 注释瑕疵！
                    if raw_parts.len() == word_chars && raw_parts.len() >= 1 {
                        for seg in raw_parts {
                            syls.push(seg.to_string());
                        }
                    } else {
                        let clean_step: String = s
                            .pinyin
                            .bytes()
                            .filter(|b| b.is_ascii_lowercase())
                            .map(|b| b as char)
                            .collect();
                        if let Some(parts) = syl_tbl.segment_min_syllables(&clean_step) {
                            for seg in parts {
                                syls.push(seg.to_string());
                            }
                        } else if !raw_parts.is_empty() {
                            for seg in raw_parts {
                                syls.push(seg.to_string());
                            }
                        } else {
                            syls.push(s.pinyin.clone());
                        }
                    }
                }
                if !syls.is_empty() {
                    let joined_clean: String = syls.iter().map(|s| s.as_str()).collect();
                    if joined_clean != clean_input {
                        c.comment = Some(syls.join(" "));
                    }
                }
            }
        }

        candidates
    }

    /// 对候选列表执行通用繁体展示转换并去重（保留 steps 内原简体用于学习与上下文）
    pub fn convert_traditional_in_place(candidates: &mut Vec<Candidate>) {
        let conv = s2t::global();
        if !conv.is_loaded() {
            return;
        }
        for c in candidates.iter_mut() {
            if !matches!(
                c.source,
                CandidateSource::English | CandidateSource::EmojiOrSymbol
            ) && !c.text.is_ascii()
            {
                c.text = conv.convert(&c.text);
            }
        }
        slots::deduplicate(candidates);
    }
}

fn prefer_explicit_acronym(candidates: &mut [Candidate], raw: &str, input_len: usize) {
    for i in 0..candidates.len() {
        let c = &candidates[i];
        if c.flags.contains(WordFlags::PINNED) || c.flags.contains(WordFlags::USER) {
            return;
        }
        let Some(tail) = c.steps.last() else { continue };
        if tail.kind != EdgeKind::English || tail.start == 0 || tail.end as usize != input_len
            || !c.evidence.edits.is_clean() || !(2..=4).contains(&tail.word.len())
            || !tail.word.bytes().all(|b| b.is_ascii_uppercase())
        {
            continue;
        }
        if raw.ends_with(&tail.word) || raw.rsplit_once('\'').is_some_and(|(_, s)| {
            s.eq_ignore_ascii_case(&tail.word) && !tj_core::SyllableTable::global().is_normal_syllable(s)
        }) {
            candidates[..=i].rotate_right(1);
            return;
        }
    }
}

/// 自动识别的英文缩写不要借用前一音节的尾元音。如 bu'ga + IME 实际可读作
/// bu'gai'me。只处理首选为完整中文的纯小写输入，显式大写和分音由调用方保留。
fn prune_split_acronym_tails(candidates: &mut Vec<Candidate>, raw: &str, userdb: &UserDb) {
    if raw.len() < 4 || candidates.len() < 2 || !raw.bytes().all(|b| b.is_ascii_lowercase()) {
        return;
    }
    let implicit_tail = |c: &Candidate| {
        let tail = c.steps.last()?;
        let start = tail.start as usize;
        (tail.kind == EdgeKind::English
            && start > 0
            && tail.end as usize == raw.len()
            && tail.word.len() >= 3
            && tail.word.bytes().all(|b| b.is_ascii_uppercase())
            && raw.get(start..)?.eq_ignore_ascii_case(&tail.word))
            .then_some(start)
    };
    let exact = |c: &Candidate| {
        c.is_full_coverage(raw.len())
            && !c.steps.is_empty()
            && c.steps.iter().all(|s| s.kind == EdgeKind::Exact)
    };
    // 以实际首选判断中文意图。「还没」可能来自纠错，混输首选「谢IME」则保留。
    let top = &candidates[0];
    if !top.is_full_coverage(raw.len())
        || !top.text.chars().all(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))
        || !candidates.iter().skip(1).any(|c| implicit_tail(c).is_some())
    {
        return;
    }
    let Some(parts) = tj_core::SyllableTable::global().segment_min_syllables(raw) else {
        return;
    };
    let [.., prev, last] = parts.as_slice() else { return };
    if prev.len() < 2 || !prev.ends_with(['a', 'e', 'i', 'o', 'u']) {
        return;
    }
    let split = raw.len() - last.len() - 1;
    // 按输入位置处理整个后缀，避免过滤后同一位置的错拼变体又补回首屏。
    let before = candidates.len();
    // USER 标志和个人加分可能只来自前缀（如「要」）。只保护置顶和完整的混输词。
    let learned = userdb.lookup_phrase(raw);
    candidates.retain(|c| {
        implicit_tail(c) != Some(split)
            || c.flags.contains(WordFlags::PINNED)
            || c.source == CandidateSource::UserDict
            || learned.iter().any(|entry| entry.word == c.text)
    });

    // 腾出的整句位优先给同一语气词的精确备选（不该么 / 不改么）。
    // 只前移一条，且仅越过普通前缀或错拼，避免整句被后续低分尾部清理误删。
    if candidates.len() == before || !exact(&candidates[0]) {
        return;
    }
    let [base, particle] = candidates[0].steps.as_slice() else { return };
    if particle.word != "么" && !tj_lm::EOS_PARTICLES.contains(&particle.word.as_str()) {
        return;
    }
    let protected = |c: &Candidate| {
        c.flags.contains(WordFlags::PINNED)
            || c.flags.contains(WordFlags::USER)
            || c.source == CandidateSource::UserDict
            || c.evidence.personal_delta > 0.0
    };
    if let Some(i) = (1..candidates.len()).find(|&i| {
        let c = &candidates[i];
        protected(c) || (c.is_full_coverage(raw.len()) && c.evidence.edits.total_typos() == 0)
    }) {
        let alt = &candidates[i];
        if i > 1
            && exact(alt)
            && !protected(alt)
            && matches!(alt.steps.as_slice(), [other, end]
                if other.end == base.end && end.word == particle.word)
        {
            candidates[1..=i].rotate_right(1);
        }
    }
}

/// 以尾段起点区分自动混输切法，保留各组内的排序和后续翻页。
fn defer_repeated_english_tails(candidates: &mut [Candidate], input_len: usize) {
    let head = &candidates[..HEAD_SIZE.min(candidates.len())];
    let suffix = |c: &Candidate| {
        c.steps
            .last()
            .filter(|s| s.kind == EdgeKind::English && s.start > 0 && s.end as usize == input_len)
            .map(|s| s.start)
    };
    if head.iter().filter_map(suffix).count() < 3
        || candidates.iter().any(|c| c.flags.contains(WordFlags::PINNED))
    {
        return;
    }
    // 只把别的候选移到前面，保留后续翻页能选到的所有英文组合。
    let mut counts = FxHashMap::default();
    let mut next = 0;
    for i in 0..head.len() {
        while let Some(c) = candidates.get(next) {
            if let Some(start) = suffix(c) {
                let count = counts.entry(start).or_insert(0);
                if *count >= 2 {
                    next += 1;
                    continue;
                }
                *count += 1;
            }
            if next != i {
                candidates[i..=next].rotate_right(1);
            }
            next += 1;
            break;
        }
    }
}

/// 剔除 Unicode 扩展 B–G 区超高位生僻汉字（U+20000..=U+3FFFF），
/// 这些字在 Windows 微软雅黑及多数聊天/办公软件中均无字形而呈现为空白格；
/// 保留全部 BMP 汉字（U+4E00..=U+9FFF、扩展 A）、ASCII 及 Emoji（U+1F000..=U+1FFFF）。
#[inline]
fn has_unrenderable_ext_han(s: &str) -> bool {
    s.chars().any(|c| {
        let cp = c as u32;
        (0x20000..=0x3FFFF).contains(&cp)
    })
}

/// 清理纯小写中文输入中的「侵入式伪中英混输」垃圾（如 我是GUI自上、在卧室GUI自上、放在GUI资历、taxi缓慢跑、拘役fans）：
/// - 仅在用户全程纯小写且无撇号，且 Top-1 已是无错拼纯汉字全覆盖词/句时触发；
/// - 100% 保留显式大写（woshiGUI/shejiUI）、撇号分隔（sheji'ui/ws'ui）、非拼音缩写（PDF文件/USB文件/CPU温度/API安全/这个bug怎么修）及短词翻页兜底（wogui）。
fn prune_intrusive_pinyin_english_mix(
    candidates: &mut Vec<Candidate>,
    raw_input: &str,
    clean_input: &str,
) {
    let input_len = clean_input.len();
    if candidates.len() < 2 || input_len < 6 {
        return;
    }
    if !raw_input.bytes().all(|b| b.is_ascii_lowercase()) {
        return;
    }
    let top = &candidates[0];
    let top_is_pure_cn = top.is_full_coverage(input_len)
        && top.source != CandidateSource::English
        && top.evidence.edits.total_typos() == 0
        && !top.steps.iter().any(|s| s.kind == EdgeKind::English)
        && top
            .text
            .chars()
            .all(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch));
    if !top_is_pure_cn {
        return;
    }
    let top_score = top.score();
    let top_multi_spans: SmallVec<[(usize, usize); 8]> = top
        .steps
        .iter()
        .filter(|s| s.word.chars().count() >= 2)
        .map(|s| (s.start as usize, s.end as usize))
        .collect();
    let syl_tbl = tj_core::SyllableTable::global();

    let mut idx = 0usize;
    candidates.retain(|c| {
        let cur = idx;
        idx += 1;
        if cur == 0
            || !c.is_full_coverage(input_len)
            || c.steps.len() < 2
            || c.flags.contains(WordFlags::PINNED)
            || c.flags.contains(WordFlags::USER)
        {
            return true;
        }
        let score_gap = top_score - c.score();
        for s in &c.steps {
            if s.kind != EdgeKind::English {
                continue;
            }
            let st = s.start as usize;
            let ed = s.end as usize;
            if st >= ed || ed > input_len {
                continue;
            }
            let seg = &clean_input[st..ed];
            let seg_is_valid_py = syl_tbl.is_normal_syllable(seg)
                || syl_tbl.segment_min_syllables(seg).is_some();
            let is_lower_en = !s.word.bytes().any(|b| b.is_ascii_uppercase());
            let swallows_tail_consonant = st > 0
                && is_lower_en
                && seg.len() >= 3
                && tj_core::syllable::is_consonant_initial(seg.as_bytes()[seg.len() - 1])
                && syl_tbl.is_normal_syllable(&seg[..seg.len() - 1]);
            let splits_top_word = top_multi_spans
                .iter()
                .any(|&(ts, te)| st < te && ed > ts && !(st == ts && ed == te));

            // 1. 合法拼音被自动替换成英文夹在中文句中（如 我是+GUI+自上、在卧室+GUI+自上、放在+GUI+资历）
            if seg_is_valid_py && st > 0 && ed < input_len {
                return false;
            }
            // 2. 合法拼音英文或吞并尾声母的小写英文，硬生生撕裂 Top-1 多字中文词（如 taxi缓慢跑、拘役fans/据以fans/聚义fans）
            if (seg_is_valid_py || swallows_tail_consonant) && splits_top_word {
                return false;
            }
            // 3. 长纯中文句里的低分合法拼音撞车英文混搭（保护 len<=5 的 wogui 翻页兜底）
            if seg_is_valid_py && input_len >= 8 && score_gap >= 8.0 {
                return false;
            }
            // 4. 吞并尾声母的小写英文复数/变形词（如 我们fans）
            if swallows_tail_consonant && score_gap >= 1.5 {
                return false;
            }
            // 5. 纯小写输入里由英文词典自动 TitleCase 出来的英文片段（如 qingwen -> 亲Gwen / 秦Gwen）：
            //    撕裂 Top-1 多字中文词且分差明显时属于伪中英混输噪声，直接清理；
            //    整句混输首选（我要用GitHub/这个bug怎么修）以及显式大写/撇号输入已在入口被保护。
            let auto_titlecase_en = !is_lower_en
                && s.word.bytes().all(|b| b.is_ascii_alphabetic())
                && s.word.bytes().any(|b| b.is_ascii_uppercase())
                && s.word.bytes().any(|b| b.is_ascii_lowercase());
            if auto_titlecase_en && splits_top_word && score_gap >= 6.0 {
                return false;
            }
        }
        true
    });
}

/// 记录差异所在的字符位置。不同位置出现相同字时，不能把词内的差异算到单字上。
fn diff_positions_within_two(top: &str, candidate: &str) -> Option<SmallVec<[usize; 2]>> {
    let mut diffs = SmallVec::new();
    let mut other = candidate.chars();
    for (pos, ch) in top.chars().enumerate() {
        if ch != other.next()? {
            if diffs.len() == 2 {
                return None;
            }
            diffs.push(pos);
        }
    }
    (other.next().is_none() && !diffs.is_empty()).then_some(diffs)
}

#[test]
fn repeated_char_differences_are_positional() {
    let positions = diff_positions_within_two("他的那本书", "他的拿本书").unwrap();
    assert_eq!(positions.as_slice(), &[2]);
    let repeated = diff_positions_within_two("我想去旅游", "我想去旅去").unwrap();
    assert_eq!(repeated.as_slice(), &[4]);
    assert!(diff_positions_within_two("相同", "相同").is_none());
    assert!(diff_positions_within_two("两个", "三个字").is_none());
    assert!(diff_positions_within_two("不一样", "三个字").is_none());
}

fn prune_forced_garbage_sentences(
    candidates: &mut Vec<Candidate>,
    raw_input: &str,
    clean_input: &str,
) {
    let input_len = clean_input.len();
    let has_explicit_sep = raw_input != clean_input;
    let top_is_exact_english = candidates[0].source == CandidateSource::English
        && candidates[0].is_full_coverage(input_len)
        && candidates[0].text.is_ascii();
    // 英文原串已排首位时，不用第一个声母补出整页无关单字（codeeup → 出、成…）。
    // 显式分音、完整首音节和真正的简拼首选仍可逐段确认。
    let literal_first = top_is_exact_english && !has_explicit_sep
        && input_len >= 4 && candidates[0].text == clean_input;
    let top_is_pure_cn_anchor = candidates[0].is_full_coverage(input_len)
        && candidates[0].source != CandidateSource::English
        && candidates[0].evidence.edits.total_typos() == 0
        && !candidates[0]
            .steps
            .iter()
            .any(|s| s.kind == EdgeKind::English);
    let top_exact_full_cn_chars: Option<usize> = if top_is_pure_cn_anchor
        && candidates[0].evidence.edits.abbrev == 0
        && candidates[0].evidence.edits.zh_ch_sh_abbrev == 0
        && candidates[0].evidence.edits.incomplete_tail == 0
        && candidates[0].text.chars().count() >= 2
    {
        Some(candidates[0].text.chars().count())
    } else {
        None
    };
    let top_is_clean_mixed_anchor = candidates[0].is_full_coverage(input_len)
        && candidates[0].source != CandidateSource::English
        && candidates[0].evidence.edits.total_typos() == 0
        && candidates[0].evidence.edits.abbrev == 0
        && candidates[0].evidence.edits.zh_ch_sh_abbrev == 0
        && candidates[0].steps.len() >= 2
        && candidates[0].steps.iter().any(|s| s.kind == EdgeKind::English);
    let top_score = candidates[0].intrinsic_ranked_score();

    // 当 Top-1 已是用 1 次错拼还原出的高置信完整单整词（如 quxiamg->取向、beijimg->北京、pemgyou->朋友、mimgtian->明天），
    // 按最小描述长度(MDL)原则清理所有靠简拼强行多拆字的伪整句垃圾（如 去厦门个、取下美国、北极某个、配额每个有、密码改天）！
    let top_single_typo_word_info: Option<(usize, String)> = if candidates[0].is_full_coverage(input_len)
        && candidates[0].steps.len() == 1
        && candidates[0].evidence.edits.total_typos() == 1
        && candidates[0].evidence.edits.abbrev == 0
        && candidates[0].evidence.edits.zh_ch_sh_abbrev == 0
    {
        Some((candidates[0].text.chars().count(), candidates[0].text.clone()))
    } else {
        None
    };

    // 若除待剪枝项外还存在至少一个可靠候选，则允许执行通用垃圾剪枝
    let has_reliable_anchor = top_is_exact_english
        || top_single_typo_word_info.is_some()
        || candidates.iter().any(|c| {
            c.source == CandidateSource::English
                || c.evidence.edits.is_clean()
                || (c.steps.len() == 1 && c.steps[0].freq >= 10_000)
        });

    // 规则 F 预检：3 字母纯简拼下，若前排已有至少 2 个高置信实词（如 大明星/大模型/大冒险），
    // 允许直接清理后排（idx >= 3）极低频且 N-gram 几乎底线的冷门生僻词（如 东门溪/东明相/地魔星），不依赖神经模型兜底。
    let has_strong_jianpin_head = input_len == 3
        && candidates.iter().take(4).filter(|c| {
            c.is_full_coverage(input_len)
                && c.steps.len() == 1
                && c.kind(input_len) == tj_core::CandidateKind::JianpinWord
                && (c.evidence.lm_score >= -11.5 || c.steps[0].freq >= 5_000)
        }).count() >= 2;
    let mut idx = 0usize;
    candidates.retain(|c| {
        let cur = idx;
        idx += 1;
        if cur == 0 || c.flags.contains(WordFlags::PINNED) {
            return true;
        }
        if literal_first && c.source == CandidateSource::SingleChar
            && !c.flags.contains(WordFlags::USER)
            && c.end <= 2 && c.steps.first().is_some_and(|s| {
                matches!(s.kind, EdgeKind::Abbrev | EdgeKind::ZhChShAbbrev)
            })
        {
            return false;
        }
        // 规则 A：英文净场——精确/前缀/纠错纯 ASCII 英文为 Top-1 时，清除所有硬凑出来的中文伪整句
        // （如 deepsee->的恶评色恶、anthrop->按他好热哦皮、typescri->统一配额市场日、opena->哦喷啊、
        //   orcal->哦如此阿里、pyhton->朋友会同、githu->Git湖、javascri->Java三朝日），
        // 以及 2 字母非拼音英文（如 no/ok/or）下的无意义简拼乱词（如 no->你哦、or->哦如）
        if top_is_exact_english
            && c.source != CandidateSource::English
            && ((c.source == CandidateSource::Sentence
                && c.steps.len() >= 2
                && (!c.evidence.edits.is_clean()
                    || c.steps.iter().any(|s| s.kind == EdgeKind::English)
                    || (c.steps.iter().all(|s| s.word.chars().count() == 1)
                        && (c.evidence.lm_score / (c.text.chars().count().max(1) as f64)) <= -6.0)))
                || (input_len <= 2 && c.source == CandidateSource::JianpinDict)
                || (c.source == CandidateSource::SingleChar
                    && c.steps.first().is_some_and(|s| s.freq < 500)))
        {
            return false;
        }
        // 规则 B：1-Edit 整词纠错副产物清理——Top-1 已还原 K 字单整词，清除所有含简拼/错拼/非首词续写尾残缺且强拆出 > K 字的多步伪整句
        // （同时保留如 womenn -> 我们 + 能/那/呢 这类首词完全一致的自然进行态尾声母补全）
        if let Some((top_k, ref top_word)) = top_single_typo_word_info {
            let is_natural_tail_cont = c.evidence.edits.total_typos() == 0
                && c.evidence.edits.abbrev == 0
                && c.evidence.edits.zh_ch_sh_abbrev == 0
                && c.evidence.edits.incomplete_tail == 1
                && c.steps.first().is_some_and(|s| s.word == *top_word);
            if c.is_full_coverage(input_len)
                && !c.flags.contains(WordFlags::USER)
                && c.steps.len() >= 2
                && !is_natural_tail_cont
                && (c.evidence.edits.abbrev > 0
                    || c.evidence.edits.zh_ch_sh_abbrev > 0
                    || c.evidence.edits.incomplete_tail > 0
                    || c.evidence.edits.total_typos() > 0)
                && c.text.chars().count() > top_k
            {
                return false;
            }
        }
        // 规则 B2：精确全拼超字数强拆垃圾清理——Top-1 已是零错零简拼的 K 字纯中文全覆盖词/句
        // （如 dangwan->当晚(2)、dangwanba->当晚吧(3)、bieyou->别有(2)、shanghai->上海(2)），
        // 清理所有靠错拼、简拼或低共现多段硬拆出 > K 字的拼凑鬼词（如 但个案/单个俺/单个案吧/单个安保/比额头/毕业偶/不饿优/是啊女孩）；
        // 合法零错整词切分歧义（如 steps==1 && typos==0 的 西安/方案/档案/平安）与用户显式撇号切分（raw_input != clean_input）完全保留。
        if let Some(top_k) = top_exact_full_cn_chars {
            if c.is_full_coverage(input_len)
                && !c.flags.contains(WordFlags::USER)
                && !matches!(
                    c.source,
                    CandidateSource::English
                        | CandidateSource::EmojiOrSymbol
                        | CandidateSource::Special
                )
                && !c.steps.iter().any(|s| s.kind == EdgeKind::English)
                && c.text.chars().count() > top_k
            {
                let is_typo_over_split = c.evidence.edits.total_typos() >= 1
                    && !(c.steps.len() == 1
                        && c.correction_cost().is_single_del_high_freq
                        && c.steps[0].freq >= 100_000);
                let is_abbrev_over_split = c.evidence.edits.abbrev > 0
                    || c.evidence.edits.zh_ch_sh_abbrev > 0
                    || c.evidence.edits.incomplete_tail > 0;
                let is_weak_composed_over_split = !has_explicit_sep
                    && c.steps.len() >= 2
                    && ((c.evidence.lm_score / (c.text.chars().count().max(1) as f64)) <= -5.8
                        || top_score - c.intrinsic_ranked_score() >= 18.0);
                if is_typo_over_split || is_abbrev_over_split || is_weak_composed_over_split {
                    return false;
                }
            }
        }
        // 规则 C：通用零共现硬凑垃圾剪枝——多段(>=2) + 编辑(>=1且3+段，或>=2) + 词间在 373MB 语言模型几乎零共现
        if has_reliable_anchor
            && c.source == CandidateSource::Sentence
            && ((c.steps.len() >= 3 && c.evidence.edits.total_edits() >= 1)
                || (c.steps.len() >= 2 && c.evidence.edits.total_edits() >= 2))
        {
            let total_chars = c.text.chars().count().max(1) as f64;
            if (c.evidence.lm_score / total_chars) <= -6.0 {
                return false;
            }
        }
        // 规则 D：纯中文高置信首选下的极端零共现拼凑死句剪枝（绝不误杀静态分略低但可被神经重排翻盘的同音好句如「请再等我五分钟」）：
        // - 含强拆音节惩罚（如 我们残疾啊 pen=-18.0）且分差 >= 15.0；
        // - 或总分断崖落后 >= 28.0 且词间静态 LM 严重零共现（lm_score <= -30.0，如 我们惨家/放在柜子力/这个平台不措/他喜欢慢泡/据以反射）；
        // 其余语义死句（如 我是鬼自上/这个手机很号/用工具晚膳/我想去北京完）交由神经重排打分后再精准淘汰。
        if top_is_pure_cn_anchor
            && input_len >= 8
            && c.is_full_coverage(input_len)
            && c.steps.len() >= 2
            && !c.flags.contains(WordFlags::PINNED)
            && !c.flags.contains(WordFlags::USER)
            && !matches!(
                c.source,
                CandidateSource::English | CandidateSource::EmojiOrSymbol | CandidateSource::Special
            )
        {
            let gap = top_score - c.intrinsic_ranked_score();
            let avg_lm = c.evidence.lm_score / (c.text.chars().count().max(1) as f64);
            if gap >= 28.0 && avg_lm <= -5.6 {
                return false;
            }
            if c.evidence.edit_penalty <= -12.0 && gap >= 15.0 {
                return false;
            }
        }
        // 规则 E：当 Top-1 为零错零简拼的干净中英混输词（如 发一个PDF / 打开PDF / 发个PPT / 写HTML / 复制URL / 用GPU）时，
        // 清理把英文缩写强行拆成简拼或带编辑硬凑出的天书句（如 发一个泡打粉 / 大咖IP地方 / 复杂hiURL / 法语歌PDF / 协会他们了 / 辅助人力）。
        if top_is_clean_mixed_anchor {
            let gap = top_score - c.intrinsic_ranked_score();
            let abbs = c.evidence.edits.abbrev + c.evidence.edits.zh_ch_sh_abbrev;
            let has_en = c.steps.iter().any(|s| s.kind == EdgeKind::English);
            if (!has_en && gap >= 10.0 && (abbs >= 3 || c.evidence.edit_penalty <= -8.0))
                || (gap >= 14.0
                    && (abbs >= 2
                        || c.evidence.edits.total_typos() >= 1
                        || c.evidence.edit_penalty <= -6.0))
                || (!has_en && gap >= 22.0 && abbs >= 1)
            {
                return false;
            }
        }
        // 规则 F：3+ 字母纯简拼静态生僻垃圾词收口（不依赖神经模型，纯词典 + N-gram 生效）
        if has_strong_jianpin_head
            && cur >= 3
            && c.is_full_coverage(input_len)
            && c.steps.len() == 1
            && c.kind(input_len) == tj_core::CandidateKind::JianpinWord
            && !c.flags.contains(WordFlags::PINNED)
            && !c.flags.contains(WordFlags::USER)
            && c.steps[0].freq < 1_800
            && c.evidence.lm_score <= -12.0
            && (top_score - c.intrinsic_ranked_score()) >= 1.5
        {
            return false;
        }
        true
    });
}

/// 单字硬拆同音变体清理（神经重排后的展示层）：
/// Top-1 已完整命中零错零简拼的纯中文词/句时，淘汰把其中某一段拆成同音单字硬拼出的机械变体：
/// - 等长变体（>=3 字，如 我不想跟你说话 → 握不想跟你说话、没关系 → 美关系、对不起 → 队不起、怎么样 → 怎么阳）：仅差 1~2 字、差异位置在候选中是独立单字步骤；
/// - 多一字变体（如 软件 → 如案件、快乐 → 酷爱了/苦挨了）：Top-1 是词典整词，候选靠音节边界歧义拆成单字 + 多字词；
/// - 同时要求候选混合包含单字步骤与多字词步骤（避免误杀纯单字同音备选）、零编辑、分差 >=7.5（长句 >=10），不碰置顶/用户词，并尊重神经原分保护。
pub(crate) fn prune_single_char_spliced_sentences(
    candidates: &mut Vec<Candidate>,
    input_len: usize,
) {
    if candidates.len() < 2 || input_len < 5 {
        return;
    }
    let top = &candidates[0];
    let top_chars = top.text.chars().count();
    if top_chars < 2
        || !top.is_full_coverage(input_len)
        || top.source == CandidateSource::English
        || top.evidence.edits.total_typos() != 0
        || top.evidence.edits.abbrev != 0
        || top.evidence.edits.zh_ch_sh_abbrev != 0
        || top.evidence.edits.incomplete_tail != 0
        || !top.text.chars().all(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))
        || top.steps.iter().any(|s| s.kind == EdgeKind::English)
    {
        return;
    }
    let top_text = top.text.clone();
    let top_ns = top.evidence.neural_raw;
    let top_score = top.score();
    let top_is_word = top.kind(input_len) == tj_core::CandidateKind::LexiconWord;
    let min_gap = if input_len >= 12 { 10.0 } else { 7.5 };
    candidates.retain(|c| {
        if !c.is_full_coverage(input_len)
            || c.source != CandidateSource::Sentence
            || c.steps.len() < 2
            || c.flags.contains(WordFlags::PINNED)
            || c.flags.contains(WordFlags::USER)
            || c.steps.iter().any(|s| s.kind == EdgeKind::English)
            || c.evidence.personal_delta > 0.0
            || !c.evidence.edits.is_clean()
            || (top_ns < 0.0 && c.evidence.neural_raw < 0.0 && c.evidence.neural_raw >= top_ns)
            || top_score - c.score() < min_gap
        {
            return true;
        }
        let c_chars = c.text.chars().count();
        if !c.text.chars().all(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch)) {
            return true;
        }
        let mut has_single = false;
        let mut has_multi = false;
        for step in &c.steps {
            let len = step.word.chars().count();
            if len == 1 {
                has_single = true;
            } else if len >= 2 {
                has_multi = true;
            }
        }
        if !(has_single && has_multi) {
            return true;
        }
        if c_chars == top_chars {
            if top_chars < 3 {
                return true;
            }
            // Top-1 本身就是单步词典整词时，混合「单字 + 多字词」的同音硬拼（如 没关系 → 美观西/美观习）直接清理；
            // Top-1 是长整句时仅清理差异处为独立单字步骤的机械变体（如 握不想跟你说话），保留正常词级同音替换。
            if top_is_word {
                return false;
            }
            let Some(diffs) = diff_positions_within_two(&top_text, &c.text) else {
                return true;
            };
            let mut start = 0;
            for step in &c.steps {
                let len = step.word.chars().count();
                if len == 1 && diffs.contains(&start) {
                    return false;
                }
                start += len;
            }
            true
        } else if c_chars > top_chars && c_chars <= top_chars + 2 {
            !top_is_word
        } else {
            true
        }
    });
    // 同音硬拆清理后，原本排在后面的弱纠错假词会前移；Top-1 已是零错完整中文时，
    // 把分差明显落后且非单字高频漏字/邻键备选的假纠错也一并清掉，避免 `再剑来` 这类词回填首屏。
    candidates.retain(|c| {
        if c.is_full_coverage(input_len)
            && c.source == CandidateSource::Sentence
            && c.evidence.edits.total_typos() > 0
            && !c.flags.contains(WordFlags::PINNED)
            && !c.flags.contains(WordFlags::USER)
            && c.evidence.personal_delta <= 0.0
            && !c.steps.iter().any(|s| s.kind == EdgeKind::English)
            && !c.correction_cost().is_single_del_high_freq
            && !c.evidence.neighbor_alternative
            && top_score - c.score() >= min_gap
        {
            return false;
        }
        true
    });
}

/// 神经重排之后的后验置信度收敛（输入越长、信息熵越低、候选越精简聚焦）：
/// - 仅针对 `input_len >= 10` 且 Top-1 为零错零简拼的高置信全覆盖长句（`>= 4` 字）触发；
/// - 依据最终融合总分与神经原分，按长度梯度收紧分差窗口，淘汰已被模型判定明显落后的拼凑废句；
/// - 保护置顶词、用户词、表情/动作项、英文词、前缀逃生口、分差相近（<=4.5）及高神经分备选，绝不误杀合理同音句；
/// - 清理完成后按长度递减配额复核首屏部分单字（长句 `>= 15` 字母收紧为 0，单字由展开/翻页动态流按需提供）。
pub(crate) fn prune_post_neural_confidence(
    candidates: &mut Vec<Candidate>,
    input_len: usize,
    policy: &ComposerPolicy,
) {
    if candidates.len() < 2 || input_len < 10 {
        return;
    }
    let top = &candidates[0];
    let top_chars = top.text.chars().count();
    let top_is_confident_long = top.is_full_coverage(input_len)
        && top.source == CandidateSource::Sentence
        && top_chars >= 4
        && !top.flags.contains(WordFlags::PINNED)
        && top.evidence.edits.total_typos() == 0
        && top.evidence.edits.abbrev == 0
        && top.evidence.edits.zh_ch_sh_abbrev == 0
        && top.evidence.edits.incomplete_tail == 0;
    if !top_is_confident_long {
        return;
    }

    let (max_drop, max_full_sentences) = if input_len >= 20 {
        (8.5, 3usize)
    } else if input_len >= 14 {
        // 11.5 而非 10.5：给 14~19 字母句保留间隙内的合理同音备份（如 woshidengwangguanle 的
        // 「卧室灯忘关了」与首选差约 10.6 分），避免被后验收敛误杀出 Top-3。
        (11.5, 4usize)
    } else {
        (12.5, 5usize)
    };
    let top_score = top.score();
    let top_ns = top.evidence.neural_raw;

    let top_steps = top.steps.len();
    let mut kept_full = 1usize;
    let mut write = 1usize;
    for read in 1..candidates.len() {
        let keep = {
            let c = &candidates[read];
            if !c.is_full_coverage(input_len)
                || c.evidence.personal_delta > 0.0
                || c.evidence.neighbor_alternative
                || c.correction_cost().is_single_del_high_freq
                || c.flags.contains(WordFlags::PINNED)
                || c.flags.contains(WordFlags::USER)
                || c.flags.contains(WordFlags::EMOJI)
                || matches!(
                    c.source,
                    CandidateSource::English
                        | CandidateSource::EmojiOrSymbol
                        | CandidateSource::Special
                        | CandidateSource::PrefixPhrase
                        | CandidateSource::SingleChar
                )
            {
                true
            } else {
                let gap = top_score - c.score();
                let strong_neural_backup = top_ns < 0.0
                    && c.evidence.neural_raw < 0.0
                    && c.evidence.neural_raw >= top_ns - 0.35
                    && (gap < max_drop + 3.0 || (c.evidence.edits.is_clean()
                        && c.evidence.neural_raw >= top_ns && gap < 20.0));
                // 首选的局部词频可能压低同音专业词。保留靠前、分词不更碎且
                // 神经分相近的完整备选，不为简拼、错拼和拆字凑句放宽门槛。
                let coherent_alternative = read <= 2
                    && c.evidence.edits.is_clean()
                    && c.steps.len() <= top_steps
                    && c.text.chars().count() == top_chars
                    && top_ns < 0.0 && c.evidence.neural_raw < 0.0
                    && c.evidence.neural_raw >= top_ns - 0.65
                    && gap <= 18.0;
                let too_far = gap > max_drop && !strong_neural_backup && !coherent_alternative;
                let excess_tail = kept_full >= max_full_sentences && gap > 5.5 && !strong_neural_backup;
                if too_far || excess_tail {
                    false
                } else {
                    kept_full += 1;
                    true
                }
            }
        };
        if keep {
            if write != read {
                candidates.swap(write, read);
            }
            write += 1;
        }
    }
    candidates.truncate(write);

    // 淘汰弱凑句后复核首屏部分单字，防止队尾单字前移填满长句首屏
    let single_cap = adaptive_first_page_single_cap(
        candidates,
        input_len,
        policy.first_page_partial_single_cap,
    );
    cap_first_page_partial_single_chars(candidates, input_len, HEAD_SIZE, single_cap);
}

/// 清理“首选已高置信”时的深尾噪声（神经重排后）：
/// - Top-1 为零错零简拼全覆盖纯中文时，深尾中分差 >=14 的纯中文干净拼句（如 托立马/脱力吗）全部淘汰，
///   保留前两位合理抢跑项、词/前缀逃生口、英文/符号、用户词与置顶；
/// - 同时收敛同音节部分单字瀑布：10 字母内最多 3 个、长句最多 2 个，避免展开网格被 握/沃/卧/窝/涡/蜗 填满。
/// 不改变排序，只截断极低置信尾部；深页可由 CandidatePager 按需再生。
pub(crate) fn prune_clean_sentence_tail(candidates: &mut Vec<Candidate>, input_len: usize) {
    if candidates.len() <= 1 || input_len < 6 {
        return;
    }
    let top = &candidates[0];
    let top_chars = top.text.chars().count();
    if top_chars < 3
        || top.steps.len() < 2
        || !top.is_full_coverage(input_len)
        || top.source != CandidateSource::Sentence
        || top.evidence.edits.abbrev != 0
        || top.evidence.edits.zh_ch_sh_abbrev != 0
        || top.evidence.edits.incomplete_tail != 0
        || !top.text.chars().all(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))
        || top.steps.iter().any(|s| s.kind == EdgeKind::English)
    {
        return;
    }
    // 零错首选同时清理深尾弱拼句；单错纠错首选只收敛单字瀑布，避免影响合理纠错备选。
    let top_clean = top.evidence.edits.total_typos() == 0;
    let top_score = top.score();
    let single_limit = if input_len >= 10 { 2usize } else { 3usize };
    let mut write = 1usize;
    let mut singles = 0usize;
    for read in 1..candidates.len() {
        let c = &candidates[read];
        let protected = c.flags.contains(WordFlags::PINNED)
            || c.flags.contains(WordFlags::USER)
            || c.evidence.personal_delta > 0.0
            || matches!(
                c.source,
                CandidateSource::UserDict
                    | CandidateSource::English
                    | CandidateSource::EmojiOrSymbol
                    | CandidateSource::Special
                    | CandidateSource::PrefixPhrase
                    | CandidateSource::JianpinDict
            );
        let drop_single = !protected
            && c.source == CandidateSource::SingleChar
            && !c.is_full_coverage(input_len);
        if drop_single {
            if singles >= single_limit {
                continue;
            }
            singles += 1;
        } else if top_clean
            && !protected
            && read >= 2
            && c.is_full_coverage(input_len)
            && c.source == CandidateSource::Sentence
            && c.steps.len() >= 2
            && c.evidence.edits.is_clean()
            && c.text.chars().all(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))
            && !c.steps.iter().any(|s| s.kind == EdgeKind::English)
            && top_score - c.score() >= 14.0
        {
            continue;
        }
        if write != read {
            candidates.swap(write, read);
        }
        write += 1;
    }
    candidates.truncate(write);
}

fn collapse_strict_prefixes(
    candidates: &mut Vec<Candidate>,
    input_len: usize,
    max_keep: usize,
) {
    let top = &candidates[0];
    let top_chars = top.text.chars().count();
    if !top.is_full_coverage(input_len) || top_chars < 3 {
        return;
    }
    let top_text = top.text.clone();
    let cap_all_prefixes = input_len >= 10
        && top_chars >= 4
        && top.evidence.edits.total_typos() == 0
        && top.evidence.edits.abbrev == 0
        && top.evidence.edits.zh_ch_sh_abbrev == 0;
    // 长句（>=5 字）且配额 >=2 时，优先为前 2~3 字高频短前缀词保留至少 1 个逃生槽位，
    // 防止较长的 4~6 字前缀先占满配额导致用户无法分段改选开头短词。
    let reserve_short_slot = top_chars >= 5 && max_keep >= 2;
    let has_short_prefix = reserve_short_slot
        && candidates.iter().skip(1).any(|c| {
            let cc = c.text.chars().count();
            c.start == 0
                && (c.end as usize) < input_len
                && c.source == CandidateSource::PrefixPhrase
                && (2..=3).contains(&cc)
                && c.text.len() < top_text.len()
                && top_text.starts_with(&c.text)
        });
    let max_long_prefixes = if has_short_prefix {
        max_keep - 1
    } else {
        max_keep
    };
    let mut kept_prefixes = 0usize;
    let mut kept_long_prefixes = 0usize;
    let mut write = 1usize;
    for read in 1..candidates.len() {
        let c = &candidates[read];
        let is_prefix_phrase = c.start == 0
            && (c.end as usize) < input_len
            && c.source == CandidateSource::PrefixPhrase;
        let is_strict_prefix =
            is_prefix_phrase && c.text.len() < top_text.len() && top_text.starts_with(&c.text);
        if is_strict_prefix || (cap_all_prefixes && is_prefix_phrase) {
            let cc = c.text.chars().count();
            let is_short = is_strict_prefix && (2..=3).contains(&cc);
            if kept_prefixes >= max_keep || (!is_short && kept_long_prefixes >= max_long_prefixes) {
                continue;
            }
            kept_prefixes += 1;
            if !is_short {
                kept_long_prefixes += 1;
            }
        }
        if write != read {
            candidates.swap(write, read);
        }
        write += 1;
    }
    candidates.truncate(write);
}

/// 长句首屏黄金配比：
/// 若 Top-1 为 >=5 字全覆盖整句且前 4 席全被长整句占满，在队中寻找高质量前 2~3 字前缀词温和提至第 4 席
/// （下标 3，紧跟 Top-1~3 整句之后），方便用户半途按词定稿而不干扰 Top-1~3 排序与 R@8。
fn ensure_long_sentence_short_prefix(candidates: &mut [Candidate], input_len: usize) {
    if candidates.len() < 5 {
        return;
    }
    let top = &candidates[0];
    if !top.is_full_coverage(input_len) || top.text.chars().count() < 5 {
        return;
    }
    let top4_all_long_full = candidates[..4].iter().all(|c| {
        c.is_full_coverage(input_len)
            && c.text.chars().count() >= 5
            && !c.flags.contains(WordFlags::PINNED)
    });
    if !top4_all_long_full {
        return;
    }
    // 若第 4 席是用户显式学习词，不越位
    if candidates[3].flags.contains(WordFlags::USER) {
        return;
    }
    let top_text = top.text.clone();
    let Some(pos) = candidates.iter().enumerate().skip(4).find_map(|(i, c)| {
        let cc = c.text.chars().count();
        (c.start == 0
            && (c.end as usize) < input_len
            && c.source == CandidateSource::PrefixPhrase
            && (2..=3).contains(&cc)
            && top_text.starts_with(&c.text))
        .then_some(i)
    }) else {
        return;
    };
    candidates[3..=pos].rotate_right(1);
}

/// 收敛 2 步纯单字机械拼接废词（如 nihao 下的 你号/尼好/泥好/你豪、tongjia 下的 酮家/桶家/筒家/瞳家）：
/// - 绝不动 Top-1、词典实词（steps.len()==1）、用户词与非全覆盖单字/前缀；
/// - 若已存在至少 1 个词典实词（steps.len()==1 且 freq>=1000），直接淘汰零语料共现（lm_score<=-38.0）的纯单字拼凑伪词；
/// - 有共现的组合同尾字最多留 2 个、总计最多留 4 个，避免伪词污染首屏与展开网格！
fn prune_cartesian_two_char_noise(candidates: &mut Vec<Candidate>, input_len: usize) {
    let has_dict_word = candidates.iter().any(|c| {
        c.is_full_coverage(input_len)
            && c.steps.len() == 1
            && c.steps[0].freq >= 1_000
            && c.source != CandidateSource::English
    });
    let mut tail_counts: FxHashMap<String, usize> = FxHashMap::default();
    let mut kept_two_single = 0usize;
    let mut write = 0usize;

    for read in 0..candidates.len() {
        let keep = if read == 0 || candidates[read].flags.contains(WordFlags::PINNED) {
            true
        } else {
            let c = &candidates[read];
            let is_two_single_combo = c.is_full_coverage(input_len)
                && c.source == CandidateSource::Sentence
                && c.steps.len() == 2
                && !c.flags.contains(WordFlags::USER)
                && c.steps
                    .iter()
                    .all(|s| s.word.chars().count() == 1 && !s.word.is_ascii());
            if is_two_single_combo {
                if has_dict_word
                    && c.evidence.lm_score + c.evidence.context_delta.max(0.0) <= -18.5
                {
                    false
                } else {
                    let tail = &c.steps[1].word;
                    let tc = tail_counts.get(tail).copied().unwrap_or(0);
                    let max_total = if has_dict_word { 2 } else { 4 };
                    if kept_two_single >= max_total || tc >= 2 {
                        false
                    } else {
                        *tail_counts.entry(tail.clone()).or_insert(0) += 1;
                        kept_two_single += 1;
                        true
                    }
                }
            } else {
                true
            }
        };
        if keep {
            if write != read {
                candidates.swap(write, read);
            }
            write += 1;
        }
    }
    candidates.truncate(write);
}

/// 收敛 3 步及以上纯单字机械拼接废词（如 re'zha'yi 下的 热炸一/热扎一/热炸以/热渣一/热诈一…）：
/// 三音节以上且无整词覆盖时，解码器会把同音单字做笛卡尔积，一次生成十几到几十个无语用共现的组合并刷满候选面板；
/// - 只要候选里已有真实词典词/词前缀锚点（steps.len()==1 且频次>=100），淘汰平均 LM <= -9.5/字 的纯单字拼接（本类约 -13/字）；
/// - 没有锚点时最多保留 3 个、每个尾字最多 1 个，够给用户备选而不刷屏；
/// - 不动 Top-1、词典整词/前缀、用户词、置顶、带编辑的候选，也不碰中英混输与正常共现的双字/整句候选。
fn prune_cartesian_multi_single_noise(candidates: &mut Vec<Candidate>, input_len: usize) {
    if candidates.len() <= 3 {
        return;
    }
    let has_lexical_anchor = candidates.iter().any(|c| {
        c.source != CandidateSource::English
            && c.source != CandidateSource::EmojiOrSymbol
            && c.steps.len() == 1
            && c.steps[0].word.chars().count() >= 2
            && c.steps[0].freq >= 100
            && !c.steps.iter().any(|s| s.kind == EdgeKind::English)
    });
    let is_lowfreq_word_tail = |c: &Candidate| {
        c.is_full_coverage(input_len)
            && c.source == CandidateSource::Sentence
            && c.steps.len() == 2
            && c.evidence.edits.is_clean()
            && c.steps[0].word.chars().count() == 2
            && c.steps[0].freq < 1_000
            && c.steps[1].word.chars().count() == 1
            && !c.steps.iter().any(|s| s.kind == EdgeKind::English || s.word.is_ascii())
            && c.text.chars().all(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))
    };
    let mut tail_counts: FxHashMap<String, usize> = FxHashMap::default();
    let mut lowfreq_prefix_counts: FxHashMap<String, usize> = FxHashMap::default();
    let mut kept = 0usize;
    let mut write = 0usize;

    for read in 0..candidates.len() {
        let keep = if read == 0
            || candidates[read].flags.contains(WordFlags::PINNED)
            || candidates[read].flags.contains(WordFlags::USER)
        {
            true
        } else {
            let c = &candidates[read];
            if is_lowfreq_word_tail(c) {
                let cnt = lowfreq_prefix_counts
                    .get(&c.steps[0].word)
                    .copied()
                    .unwrap_or(0);
                cnt < 2
            } else {
                let is_multi_single = c.is_full_coverage(input_len)
                    && c.source == CandidateSource::Sentence
                    && c.steps.len() >= 3
                    && c.evidence.edits.is_clean()
                    && c.steps.iter().all(|s| {
                        s.word.chars().count() == 1
                            && !s.word.is_ascii()
                            && s.kind != EdgeKind::English
                    });
                if is_multi_single {
                    let chars = c.text.chars().count().max(1) as f64;
                    let avg_lm = c.evidence.lm_score / chars;
                    if has_lexical_anchor && avg_lm <= -9.5 {
                        false
                    } else {
                        let tail = c
                            .steps
                            .last()
                            .map(|s| s.word.clone())
                            .unwrap_or_default();
                        let tc = tail_counts.get(&tail).copied().unwrap_or(0);
                        let max_total = if has_lexical_anchor { 2 } else { 3 };
                        if kept >= max_total || tc >= 1 {
                            false
                        } else {
                            *tail_counts.entry(tail).or_insert(0) += 1;
                            kept += 1;
                            true
                        }
                    }
                } else {
                    true
                }
            }
        };
        if keep {
            let c = &candidates[read];
            if is_lowfreq_word_tail(c) {
                *lowfreq_prefix_counts
                    .entry(c.steps[0].word.clone())
                    .or_insert(0) += 1;
            }
            if write != read {
                candidates.swap(write, read);
            }
            write += 1;
        }
    }
    candidates.truncate(write);
}

/// 按输入长度阶梯计算首屏部分覆盖单字上限：
/// - 长句（>=15 字母，Top-1 为零错 >=5 字整句且已有 >=2 条非单字候选）：收紧至 0（单字留给展开/翻页动态拉取）；
/// - 中长句（10..=14 字母，Top-1 为零错 >=3 字整句）：收紧至 1；
/// - 其余短词（6..=9 字母）维持策略默认值（2），兼顾词组后单字直选与展开流完整。
fn adaptive_first_page_single_cap(
    candidates: &[Candidate],
    input_len: usize,
    base_cap: usize,
) -> usize {
    let Some(top) = candidates.first() else {
        return base_cap;
    };
    let top_clean_full = top.is_full_coverage(input_len)
        && top.evidence.edits.total_typos() == 0
        && top.evidence.edits.abbrev == 0
        && top.evidence.edits.zh_ch_sh_abbrev == 0
        && top.evidence.edits.incomplete_tail == 0;
    if !top_clean_full {
        return base_cap;
    }
    let top_chars = top.text.chars().count();
    if input_len >= 15 && top_chars >= 5 {
        let non_single_cnt = candidates
            .iter()
            .take(HEAD_SIZE)
            .filter(|c| c.is_full_coverage(input_len) || c.source != CandidateSource::SingleChar)
            .count();
        if non_single_cnt >= 2 {
            return 0;
        }
    }
    if input_len >= 10 && top_chars >= 3 {
        return base_cap.min(1);
    }
    base_cap
}

/// 限制多音节输入在首屏（前 `page_size` 位）内部分覆盖单字的数量：
/// - 若非单字候选足够填满首屏，则超出配额的部分覆盖单字顺延至首屏之后（不丢弃，保持深翻页完整）；
/// - 若输入本身允许候选不足一页（input_len >= 4，含 zenmeyang/nezha/nali），剪掉超配额的部分单字，
///   不让多余的首音节单字反过来填满首屏；深页由 CandidatePager 按需再生。
fn cap_first_page_partial_single_chars(
    candidates: &mut Vec<Candidate>,
    input_len: usize,
    page_size: usize,
    max_single_on_first_page: usize,
) {
    let has_multi_or_full = candidates
        .iter()
        .take(page_size)
        .any(|c| c.is_full_coverage(input_len) || (input_len >= 6 && c.text.chars().count() >= 2));
    if !has_multi_or_full {
        return;
    }
    // 只处理需要补位的前缀，不复制后续分页候选。
    let top_is_clean_full = candidates.first().is_some_and(|c| {
        c.is_full_coverage(input_len) && c.evidence.edits.total_typos() == 0
    });
    let mut selected = 0;
    let mut singles = 0;
    let mut scan = 0;
    while selected < page_size && scan < candidates.len() {
        let c = &candidates[scan];
        if !c.is_full_coverage(input_len) && c.source == CandidateSource::SingleChar {
            if singles >= max_single_on_first_page {
                scan += 1;
                continue;
            }
            singles += 1;
        } else if top_is_clean_full
            && scan >= page_size
            && c.evidence.edits.total_typos() > 0
            && !c.correction_cost().is_single_del_high_freq
            && !c.evidence.neighbor_alternative
        {
            // 不把排序器刻意推迟到首屏之后的弱纠错重新捞回第一页
            scan += 1;
            continue;
        }
        if selected != scan {
            candidates[selected..=scan].rotate_right(1);
        }
        scan += 1;
        selected += 1;
    }
    if selected < page_size && input_len >= 4 && candidates.len() < 70 {
        // 候选池本来就很薄（如 zenmeyang/nezha/nali）：剪掉超配额的部分单字，
        // 避免首屏只剩单字瀑布；深页由 CandidatePager 按需再生。
        // 候选池深厚时（>=70，如 nihao/wutong/shurufa）保留尾部瀑布供滚动翻页。
        candidates.truncate(selected);
    }
}

/// 首选明确为一次纠错的整词时，在分数接近的纠错项中给同读法整词留第二席。
/// 只调整展示顺序，不改变首选或模型分数。不能跨过正确拼写、置顶或个人偏好。
fn prefer_corrected_homophone(candidates: &mut [Candidate], input_len: usize) {
    const TIE_MARGIN: f64 = 1.0;
    let [first, second, _, ..] = &*candidates else { return };
    let edits = first.evidence.edits;
    if first.steps.len() != 1
        || edits.total_typos() != 1
        || edits.total_edits() != 1
        || edits.english_segments != 0
        || first.score() - second.score() <= TIE_MARGIN
    {
        return;
    }
    let same_edit = |c: &Candidate| {
        c.source == CandidateSource::Sentence
            && c.is_full_coverage(input_len)
            && c.evidence.edits == edits
            && !c.flags.contains(WordFlags::PINNED)
            && !c.flags.contains(WordFlags::USER)
    };
    if !same_edit(first) {
        return;
    }
    let reading = &first.steps[0].pinyin;
    let runner_up = second.score();
    for (i, c) in candidates.iter().enumerate().take(5).skip(1) {
        // 首选始终不动，只保护会被移动的候选已有的学习或调序结果。
        if !same_edit(c)
            || c.evidence.ranker_delta != 0.0
            || (runner_up - c.score()).abs() > TIE_MARGIN
        {
            break;
        }
        if c.steps.len() == 1 && c.steps[0].pinyin == *reading {
            if i > 1 {
                candidates[1..=i].rotate_right(1);
            }
            candidates[1].evidence.grouped_homophone = true;
            break;
        }
    }
}

/// 判定候选符号是否为 Emoji 表情
#[inline]
fn is_emoji_symbol(s: &str) -> bool {
    s.chars().any(|c| {
        let cp = c as u32;
        (0x1F000..=0x1FAFF).contains(&cp)
            || cp == 0xFE0F
            || (0x2600..=0x27BF).contains(&cp)
            || matches!(cp, 0x231A..=0x231B | 0x23E9..=0x23F3 | 0x23F8..=0x23FA | 0x2B50 | 0x2B55)
    })
}

/// 判定候选符号是否为颜文字（多字符非 Emoji、非纯汉字组合，如 ~\(≧▽≦)/~、(*╹▽╹*)、Orz）
#[inline]
fn is_kaomoji_symbol(s: &str) -> bool {
    if is_emoji_symbol(s) {
        return false;
    }
    let char_count = s.chars().count();
    if char_count < 3 {
        return false;
    }
    // 排除纯汉字词组
    !s.chars()
        .all(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c) || ('\u{3400}'..='\u{4DBF}').contains(&c))
}
