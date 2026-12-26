//! 长句 Two-Pass 1-Edit 局部纠错（非精确断点恢复与精确覆盖异常窗口软竞争提议）。
use crate::{omission, SentenceDecoder};
use smallvec::SmallVec;
use tj_core::{Candidate, CandidateSource, EdgeKind, EngineConfig, PositionRole, SyllableTable};
use tj_dict::TjDict;
use tj_lm::GramLm;
use tj_userdb::UserDb;

/// 将单字节插入/删除重解码产出的 steps 坐标精确映射回原始输入字节范围 [0..raw_len]，
/// 严格保证 steps[0].start == 0、相邻 step 首尾相接且 steps.last().end == raw_len。
fn remap_steps_to_raw(
    steps: &mut [tj_core::PathStep],
    mutated_len: usize,
    raw_len: usize,
    edit_pos: usize,
) {
    if steps.is_empty() || mutated_len == raw_len {
        return;
    }
    let delta = raw_len as isize - mutated_len as isize;
    let map_pos = |p: u16| -> u16 {
        let pu = p as usize;
        let mapped = if delta > 0 {
            if pu > edit_pos { pu + (delta as usize) } else { pu }
        } else if pu > edit_pos {
            pu.saturating_sub((-delta) as usize)
        } else {
            pu
        };
        mapped.min(raw_len) as u16
    };
    for step in steps.iter_mut() {
        step.start = map_pos(step.start);
        step.end = map_pos(step.end);
    }
    steps[0].start = 0;
    for i in 1..steps.len() {
        steps[i].start = steps[i - 1].end;
        if steps[i].end < steps[i].start {
            steps[i].end = steps[i].start;
        }
    }
    if let Some(last) = steps.last_mut() {
        last.end = raw_len as u16;
    }
}

/// 非精确覆盖长句（n >= 10, !has_exact_full_cover）的通用 1-Edit 局部恢复：
/// 覆盖连敲重键删键（TypoIns）、相邻两键换位（TypoSwap）、句首漏声母（TypoDel）与精确断点窗口内的漏键/邻键替换。
/// 严格排除合法打字进行态（前段全精确 + 末尾 1~2 未完成声母），正常精确全拼零开销跳过，不修改主 DecodeCache。
pub(super) fn recover_long_inexact_one_edit(
    clean: &str,
    dict: &TjDict,
    lm: &GramLm,
    userdb: &UserDb,
    cfg: &EngineConfig,
    context_before: &str,
    candidates: &mut Vec<Candidate>,
) {
    let bytes = clean.as_bytes();
    let n = bytes.len();
    if n < 10 || n > 48 || !bytes.iter().all(|b| b.is_ascii_lowercase()) {
        return;
    }
    let syl_tbl = SyllableTable::global();
    // 保护合法打字进行态：前 n-1 或 n-2 字节可精确切分且末尾仅为未完成声母（非重复尾键），绝不抢纠。
    let tail_is_dup = bytes[n - 1] == bytes[n - 2];
    if !tail_is_dup {
        let tail1_consonant = tj_core::syllable::is_consonant_initial(bytes[n - 1]);
        if tail1_consonant && syl_tbl.segment_min_syllables(&clean[..n - 1]).is_some() {
            return;
        }
        if matches!(&clean[n - 2..n], "zh" | "ch" | "sh")
            && syl_tbl.segment_min_syllables(&clean[..n - 2]).is_some()
        {
            return;
        }
    }

    // (priority, mutated, kind, edit_pos)
    let mut scored_probes: Vec<(u32, String, EdgeKind, usize)> = Vec::new();
    let push_probe = |probes: &mut Vec<(u32, String, EdgeKind, usize)>,
                      priority: u32,
                      mutated: String,
                      kind: EdgeKind,
                      edit_pos: usize| {
        if let Some(ex) = probes.iter_mut().find(|p| p.1 == mutated) {
            if priority > ex.0 {
                ex.0 = priority;
                ex.2 = kind;
                ex.3 = edit_pos;
            }
        } else {
            probes.push((priority, mutated, kind, edit_pos));
        }
    };

    // 计算改后串在 edit_pos 附近的词典局部词频证据，用于按证据强弱精选 Top-4 重解码。
    let local_mut_evidence = |mutated: &str, edit_pos: usize| -> u32 {
        let Some(syls) = syl_tbl.segment_min_syllables(mutated) else {
            return 0;
        };
        let mut bounds: SmallVec<[(usize, usize); 24]> = SmallVec::new();
        let mut cur = 0usize;
        for s in &syls {
            bounds.push((cur, cur + s.len()));
            cur += s.len();
        }
        let target_idx = bounds
            .iter()
            .position(|&(s, e)| edit_pos >= s && edit_pos < e)
            .unwrap_or(bounds.len().saturating_sub(1));
        let mut best_f = 1u32;
        let lo = target_idx.saturating_sub(2);
        let hi = (target_idx + 2).min(bounds.len().saturating_sub(1));
        for a in lo..=target_idx {
            for b in target_idx..=hi {
                let words_len = b - a + 1;
                if !(2..=4).contains(&words_len) {
                    continue;
                }
                let slice = &mutated[bounds[a].0..bounds[b].1];
                if let Some(h) = dict.lookup_phrase(slice, 1).first() {
                    if h.word.chars().count() == words_len {
                        let bonus = if words_len >= 3 { h.freq.saturating_mul(3) } else { h.freq };
                        best_f = best_f.max(bonus);
                    }
                }
            }
        }
        best_f
    };

    // 1. 连敲重复键删 1 键（TypoIns）
    let mut k = 0usize;
    while k + 1 < n {
        if bytes[k] == bytes[k + 1] {
            let mut mutated = String::with_capacity(n - 1);
            mutated.push_str(&clean[..k]);
            mutated.push_str(&clean[k + 1..]);
            if syl_tbl.segment_min_syllables(&mutated).is_some() {
                let ev = local_mut_evidence(&mutated, k.min(mutated.len().saturating_sub(1)));
                push_probe(&mut scored_probes, ev.saturating_add(120_000), mutated, EdgeKind::TypoIns, k);
            }
            while k + 1 < n && bytes[k] == bytes[k + 1] {
                k += 1;
            }
        }
        k += 1;
    }

    // 2. 通用相邻 2 字节换位（TypoSwap，O(n)）：覆盖 sehnme/ignyong/diaknai/jilae/emiyou/oyudian/houxuanic
    let mut swap_buf = bytes.to_vec();
    for i in 0..n - 1 {
        if swap_buf[i] == swap_buf[i + 1] {
            continue;
        }
        swap_buf.swap(i, i + 1);
        if let Ok(s) = std::str::from_utf8(&swap_buf) {
            if syl_tbl.segment_min_syllables(s).is_some() {
                let ev = local_mut_evidence(s, i);
                push_probe(&mut scored_probes, ev.saturating_add(100_000), s.to_owned(), EdgeKind::TypoSwap, i);
            }
        }
        swap_buf.swap(i, i + 1);
    }

    // 3. 句首漏声母恢复（TypoDel at pos=0，仅 n >= 12）：覆盖 uijinyoudian/izhidao/uhaoyisi/engbuneng/ingbangwo
    let mut has_bos_del_probe = false;
    if n >= 12 {
        let mut ins0 = String::with_capacity(n + 1);
        for &c in b"bcdfghjklmnpqrstwxyz" {
            ins0.clear();
            ins0.push(c as char);
            ins0.push_str(clean);
            if let Some(syls) = syl_tbl.segment_min_syllables(&ins0) {
                let mut ev = local_mut_evidence(&ins0, 0);
                // 句首补声母经常出现“高频单字 + 高频词”边界（如 请+帮我、你+知道），
                // 用静态 .gram 的 BOS->首字->次词 真实转移分筛选，避免高词频虚字（经/定/并）挤掉真句首。
                if syls.len() >= 3 {
                    let mut next2 = String::with_capacity(16);
                    next2.push_str(syls[1]);
                    next2.push_str(syls[2]);
                    if let Some(nw) = dict
                        .lookup_phrase(&next2, 1)
                        .first()
                        .filter(|h| h.word.chars().count() == 2 && h.freq >= 10_000)
                    {
                        if let Some(id0) = syl_tbl.lookup(syls[0]) {
                            let cnt = dict.char_count(id0).min(6);
                            let mut best_lm = f64::NEG_INFINITY;
                            for ci in 0..cnt {
                                if let Some(ch0) = dict.lookup_char_at(id0, ci) {
                                    if ch0.freq < 100_000 {
                                        continue;
                                    }
                                    let t0 = lm.transition_score_with_freq(
                                        "",
                                        ch0.word,
                                        PositionRole::Bos,
                                        ch0.freq,
                                    );
                                    let t1 = lm.transition_score_with_freq(
                                        ch0.word,
                                        nw.word,
                                        PositionRole::Mid,
                                        nw.freq,
                                    );
                                    best_lm = best_lm.max(t0 + t1);
                                }
                            }
                            if best_lm > -12.0 {
                                let lm_prio = ((best_lm + 15.0).max(0.0) * 18_000.0) as u32;
                                ev = ev.max(lm_prio);
                            }
                        }
                    }
                }
                if ev >= 5_000 {
                    has_bos_del_probe = true;
                    push_probe(&mut scored_probes, ev.saturating_add(60_000), ins0.clone(), EdgeKind::TypoDel, 0);
                }
            }
        }
    }

    // 4. 精确断点窗口内的句中漏键（TypoDel）与物理邻键替换（TypoSub）：
    //    仅在前三步（重键/换位/首漏）未找到候选时触发，用 O(n) 前后向可达 DP 精确定位唯一断裂窗口。
    if scored_probes.is_empty() {
        let mut fwd = vec![false; n + 1];
        fwd[0] = true;
        let mut max_fwd = 0usize;
        for i in 0..n {
            if !fwd[i] {
                continue;
            }
            for end in (i + 1)..=(i + 6).min(n) {
                if syl_tbl.is_normal_syllable(&clean[i..end]) {
                    fwd[end] = true;
                    max_fwd = max_fwd.max(end);
                }
            }
        }
        let mut bwd = vec![false; n + 1];
        bwd[n] = true;
        let mut min_bwd = n;
        for i in (0..n).rev() {
            for end in (i + 1)..=(i + 6).min(n) {
                if bwd[end] && syl_tbl.is_normal_syllable(&clean[i..end]) {
                    bwd[i] = true;
                    min_bwd = min_bwd.min(i);
                    break;
                }
            }
        }
        // 断裂窗口：错键一定落在 [min_bwd.saturating_sub(2) ..= max_fwd.min(n - 1)] 附近
        let win_lo = min_bwd.saturating_sub(3);
        let win_hi = (max_fwd + 2).min(n);
        if win_lo < win_hi && win_hi - win_lo <= 10 {
            // 4a. 窗口内单键漏打补全（TypoDel）
            let mut ins_buf = String::with_capacity(n + 1);
            for pos in win_lo..=win_hi {
                if pos == 0 {
                    continue;
                }
                for ch in b'a'..=b'z' {
                    ins_buf.clear();
                    ins_buf.push_str(&clean[..pos]);
                    ins_buf.push(ch as char);
                    ins_buf.push_str(&clean[pos..]);
                    if syl_tbl.segment_min_syllables(&ins_buf).is_some() {
                        let ev = local_mut_evidence(&ins_buf, pos);
                        if ev >= 3_000 {
                            push_probe(&mut scored_probes, ev.saturating_add(40_000), ins_buf.clone(), EdgeKind::TypoDel, pos);
                        }
                    }
                }
            }
            // 4b. 窗口内物理邻键替换（TypoSub）
            let mut sub_buf = bytes.to_vec();
            for pos in win_lo..win_hi.min(n) {
                let orig = sub_buf[pos];
                for &nb in tj_core::qwerty_neighbors(orig) {
                    if nb == orig {
                        continue;
                    }
                    sub_buf[pos] = nb;
                    if let Ok(s) = std::str::from_utf8(&sub_buf) {
                        if syl_tbl.segment_min_syllables(s).is_some() {
                            let ev = local_mut_evidence(s, pos);
                            if ev >= 3_000 {
                                push_probe(&mut scored_probes, ev.saturating_add(20_000), s.to_owned(), EdgeKind::TypoSub, pos);
                            }
                        }
                    }
                }
                sub_buf[pos] = orig;
            }
        }
    }

    if scored_probes.is_empty() {
        return;
    }
    scored_probes.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored_probes.truncate(if has_bos_del_probe { 7 } else { 3 });

    let top_full = candidates.iter().find(|c| c.is_full_coverage(n)).cloned();
    // 若首选已是英文词典收录或高频纯英文词，不做中文强扭；
    // 但 append_english_candidates 塞入的 freq<=100 原样兜底乱码串（如 uhaoyisishizaitaimangle）
    // 绝不能阻断长句 1-Edit 纠错！
    let top_is_fallback_literal = top_full.as_ref().is_some_and(|t| {
        t.source == CandidateSource::English
            && t.text.is_ascii()
            && t.steps.first().is_some_and(|s| s.freq <= 100)
            && dict.lookup_english_exact(clean).is_none()
    });
    if top_full
        .as_ref()
        .is_some_and(|t| t.source == CandidateSource::English && t.text.is_ascii())
        && !top_is_fallback_literal
    {
        return;
    }
    let mut probe_cfg = cfg.clone();
    probe_cfg.enable_smart_typo = false;
    probe_cfg.beam_width = cfg.beam_width.min(20);
    probe_cfg.long_input_beam_width = cfg.long_input_beam_width.min(24);

    let mut recovered_list: Vec<Candidate> = Vec::new();
    for (_, mutated, kind, edit_pos) in scored_probes {
        let res = SentenceDecoder::decode(&mutated, context_before, dict, lm, userdb, &probe_cfg);
        let Some(mut cand) = res
            .candidates
            .into_iter()
            .find(|c| {
                c.is_full_coverage(mutated.len())
                    && c.evidence.edits.total_typos() == 0
                    && c.evidence.edits.english_segments == 0
            })
        else {
            continue;
        };
        if recovered_list.iter().any(|c| c.text == cand.text) {
            continue;
        }
        if let Some(existing) = candidates.iter_mut().find(|c| c.text == cand.text) {
            // 主解码器已按全额删键惩罚产出同名候选时，若属于连续重键删键（如 nn->n、ww->w），
            // 对齐至同一轻度重键代价，避免被额外单字母简拼（如 n->你）反压。
            if kind == EdgeKind::TypoIns
                && edit_pos > 0
                && bytes.get(edit_pos) == bytes.get(edit_pos - 1)
                && existing.evidence.edits.typo_ins == 1
                && existing.evidence.edits.total_edits() == 1
            {
                let dup_pen = -(cfg.typo_ins_penalty * 0.65);
                if existing.evidence.edit_penalty < dup_pen {
                    existing.evidence.edit_penalty = dup_pen;
                }
            }
            continue;
        }
        let cand_chars = cand.text.chars().count().max(1) as f64;
        if cand.evidence.lm_score / cand_chars <= -5.0 {
            continue;
        }
        cand.evidence.edits.add_kind(kind);
        let pen = match kind {
            EdgeKind::TypoIns => cfg.typo_ins_penalty * 0.65,
            EdgeKind::TypoSwap => cfg.typo_swap_penalty,
            EdgeKind::TypoDel => cfg.typo_del_penalty,
            _ => cfg.typo_sub_penalty,
        };
        cand.evidence.edit_penalty -= pen;
        cand.start = 0;
        cand.end = n as u16;
        remap_steps_to_raw(&mut cand.steps, mutated.len(), n, edit_pos);
        let accept = match &top_full {
            None => true,
            Some(_) if top_is_fallback_literal => true,
            Some(top) => {
                cand.intrinsic_score() > top.intrinsic_score() + 0.5
                    || (cand.evidence.lm_score > top.evidence.lm_score + 2.0
                        && cand.steps.len() <= top.steps.len())
            }
        };
        if accept {
            let fluent_enough = !has_bos_del_probe && cand.evidence.lm_score / cand_chars > -2.5;
            recovered_list.push(cand);
            if fluent_enough {
                break;
            }
        }
    }
    if !recovered_list.is_empty() {
        recovered_list.sort_by(|a, b| {
            b.intrinsic_score()
                .partial_cmp(&a.intrinsic_score())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // 句首补声母（如 izhidao -> 一直到/你知道、ingbangwo -> 并帮我/请帮我）保留 Top-2 交 8×448 终审；
        // 其余场景保留 Top-1，避免引入多余候选。
        recovered_list.truncate(if has_bos_del_probe { 2 } else { 1 });
        if top_is_fallback_literal {
            candidates.retain(|c| {
                !(c.source == CandidateSource::English
                    && c.is_full_coverage(n)
                    && c.steps.first().is_some_and(|s| s.freq <= 100))
            });
        }
        let best_score = recovered_list[0].intrinsic_score();
        let mut best_insert_pos = usize::MAX;
        for rec in recovered_list {
            let rec_score = rec.intrinsic_score();
            let insert_pos = candidates
                .iter()
                .position(|c| c.intrinsic_score() < rec_score)
                .unwrap_or(candidates.len());
            best_insert_pos = best_insert_pos.min(insert_pos);
            candidates.insert(insert_pos, rec);
        }
        if best_insert_pos == 0 {
            if let Some(top) = &top_full {
                if best_score > top.intrinsic_score() + 18.0 {
                    candidates.retain(|c| {
                        !c.is_full_coverage(n)
                            || c.evidence.edits.total_typos() > 0
                            || c.steps.len() <= 1
                            || c.evidence.personal_delta > 0.0
                            || c.intrinsic_score() >= best_score - 18.0
                    });
                }
            }
        }
    }
}

/// 长句精确覆盖（n > 10）下的 LM 异常点局部纠错（Two-Pass）：
/// 仅当最优整句出现明显语言模型断崖或连续单字碎片时，对异常音节窗口生成高频合法替代（如 shou<->shuo、
/// 邻键替换 fa->da、全位置漏键 ji->jia/shan->shang/zha->zhan/a->da、多按删键），
/// 轻量局部重解码并把高置信纠错句并入候选池。
/// 正常长句零开销早退，且不修改主 DecodeCache，严格保持逐键增量解码等价性。
pub(super) fn recover_long_exact_lm_anomalies(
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
    // 单步整词或已命中用户习惯时不做整句级拆改；若首选已通过 1-edit 换位/删重键恢复出字数更短的
    // 高频单步整词（MDL 更优，如 jizhongzia -> 集中在 vs 几种子啊），也不再改写后排多步死拼。
    let top_chars = top.text.chars().count().max(1);
    if top.steps.len() <= 1
        || top.evidence.personal_delta > 0.0
        || candidates.first().is_some_and(|c| {
            c.is_full_coverage(n)
                && c.steps.len() == 1
                && (c.evidence.edits.typo_swap == 1 || c.evidence.edits.typo_ins == 1)
                && c.evidence.edits.total_typos() == 1
                && c.steps[0].freq >= 10_000
                && c.text.chars().count() < top_chars
        })
    {
        return;
    }
    // 仅由 2 个合法多字实词严丝合缝拼成且无连敲重键的长句（如 豆包+输入法）信息密度极高，无局部碎片，直接早退保精度与延迟。
    let has_dup_keys_early = n >= 10 && n <= 40 && clean.as_bytes().windows(2).any(|w| w[0] == w[1]);
    let is_two_solid_multi_words = !has_dup_keys_early
        && top.steps.len() == 2
        && top
            .steps
            .iter()
            .all(|s| s.word.chars().count() >= 2 && s.freq >= 1_000);
    if is_two_solid_multi_words {
        return;
    }
    let avg_lm = top.evidence.lm_score / (top_chars as f64);
    // 排除高频语法虚词/代词相邻（如 的+都、在+这、把+它），只将含实义低中频单字的 2 连单字、
    // 或任意 3 连单字碎片（如 和+开+非）视为单字碎片。
    const HIGH_FREQ_FUNC_CHAR: u32 = 1_500_000;
    let has_consecutive_singles = top.steps.windows(2).any(|w| {
        w[0].word.chars().count() == 1
            && w[1].word.chars().count() == 1
            && (w[0].freq < HIGH_FREQ_FUNC_CHAR || w[1].freq < HIGH_FREQ_FUNC_CHAR)
    }) || top.steps.windows(3).any(|w| {
        w.iter().all(|s| s.word.chars().count() == 1)
    });
    let has_low_freq_word = top.steps.iter().any(|s| {
        let wc = s.word.chars().count();
        (wc == 2 && s.freq < 1_000) || (wc == 3 && s.freq < 400)
    });

    // 逐词静态 LM 局部断崖检测：按入边/出边最低转移分排序，确保超长句后半段的严重断崖不会被前半段挤出探测窗口。
    let mut cliff_entries: SmallVec<[(usize, f64); 10]> = SmallVec::new();
    let mut eos_tail_suspect = false;
    let mut eos_particle_tail_only = false;
    let mut step_trans: SmallVec<[f64; 16]> = SmallVec::new();
    if n >= 10 && top.steps.len() >= 2 {
        let mut prev_word = "";
        for (si, step) in top.steps.iter().enumerate() {
            let role = match (si == 0, si + 1 == top.steps.len()) {
                (true, true) => PositionRole::Single,
                (true, false) => PositionRole::Bos,
                (false, true) => PositionRole::Eos,
                (false, false) => PositionRole::Mid,
            };
            let trans = lm.transition_score_with_freq(prev_word, &step.word, role, step.freq);
            step_trans.push(trans);
            prev_word = step.word.as_str();
        }
        for (si, step) in top.steps.iter().enumerate() {
            let trans = step_trans[si];
            let next_trans = step_trans.get(si + 1).copied().unwrap_or(0.0);
            let worst_trans = if si + 1 < top.steps.len() {
                trans.min(next_trans)
            } else {
                trans
            };
            let is_eos = si + 1 == top.steps.len();
            // 句尾孤立单字（不含常见句末语气词）即使本身是高频字（如 那/把/熟/热/闸/西），放在句尾也高度疑似尾漏
            // （如 电池很那->很难、下雨怎么把->怎么办、还没熟->没睡、几个热->几个人、地铁闸->地铁站）。
            let is_eos_non_particle_single = is_eos
                && step.word.chars().count() == 1
                && !tj_lm::EOS_PARTICLES.contains(&step.word.as_str());
            let is_cliff = (si > 0 && trans <= -9.8 && step.freq < HIGH_FREQ_FUNC_CHAR)
                || (si > 0 && trans <= -10.5 && step.word.chars().count() == 1)
                || (si > 0
                    && trans <= -8.5
                    && step.word.chars().count() == 1
                    && top.steps[si - 1].word.chars().count() == 1)
                || (si > 0
                    && step.word.chars().count() == 2
                    && step.freq < 12_000
                    && (trans <= -7.2 || (si + 1 < top.steps.len() && next_trans <= -7.2)))
                || (si > 0
                    && step.word.chars().count() == 3
                    && step.freq < 12_000
                    && trans <= -10.5)
                || (si > 0
                    && step.word.chars().count() >= 4
                    && avg_lm <= -2.0
                    && step.freq < 12_000
                    && trans <= -10.5)
                || (si > 0
                    && n >= 14
                    && trans <= -9.8
                    && step.word.chars().count() == 2
                    && step.freq < 120_000)
                || (si == 0 && trans <= -9.8 && step.freq < 15_000)
                || (is_eos_non_particle_single && trans <= -5.5)
                || (is_eos && n >= 12 && step.word.chars().count() <= 2 && trans <= -6.8 && step.freq < 50_000);
            if is_cliff && cliff_entries.len() < 10 {
                cliff_entries.push((si, worst_trans));
                if is_eos {
                    eos_tail_suspect = true;
                }
            }
        }
        cliff_entries.sort_by(|a, b| a.1.total_cmp(&b.1));
        // 长句（n >= 12）句末为单字（含 哇/啊/啦 等语气词，如 很好哇->很好玩），
        // 仅允许 O(1) 尾漏词典预检（若词典不存在显著更高频的 2~3 字尾补词，零重解码开销）。
        if !eos_tail_suspect && n >= 12 && top.steps.len() >= 2 {
            let last = top.steps.last().unwrap();
            let prev = &top.steps[top.steps.len() - 2];
            if last.word.chars().count() == 1 {
                eos_tail_suspect = true;
                eos_particle_tail_only = tj_lm::EOS_PARTICLES.contains(&last.word.as_str())
                    && prev.word.chars().count() >= 2
                    && prev.freq >= 50_000;
            } else if last.word.chars().count() == 2 && last.freq < 6_000 {
                // 长句句尾为低频 2 字词（如 没熟 f=1312、典故 f=4749）：允许尾音节做 O(1) 补尾键预检
                eos_tail_suspect = true;
            }
        }
    }
    let cliff_steps: SmallVec<[usize; 10]> = cliff_entries.into_iter().map(|(si, _)| si).collect();

    let has_dup_keys = n >= 10 && n <= 40 && clean.as_bytes().windows(2).any(|w| w[0] == w[1]);
    let bos_orphan_o = n >= 14
        && clean.starts_with('o')
        && top.steps.first().is_some_and(|s| s.word.starts_with('哦'));
    // 长句句首低频假 2 字词首漏信号（如 hege->合格文件/合格方案/和各地方 -> 这个...）：
    // 先做 O(1) 词典 10 倍暴涨预检，只有真的存在「补首声母后前两音节词频 >= 原词 10 倍且 >= 200_000」时才触发，
    // 保证所有正常流畅长句（gate-typing / Daily_Sentences_100）0% 误触发、0 额外延迟！
    let bos_weak_lead_alt: Option<(usize, String, u32)> = if n >= 12
        && top.steps.len() >= 3
        && top.steps[0].word.chars().count() == 2
        && top.steps[0].freq < 35_000
    {
        let st0 = &top.steps[0];
        let mut p_iter = st0.pinyin.split('\'').filter(|p| !p.is_empty());
        if let (Some(p0), Some(p1), None) = (p_iter.next(), p_iter.next(), p_iter.next()) {
            if p0.len() + p1.len() == st0.end as usize && (1..=4).contains(&p0.len()) {
                let min_req = st0.freq.saturating_mul(10).max(200_000);
                let mut best: Option<(String, u32)> = None;
                let mut nk = String::with_capacity(16);
                for &id in omission::completions(p0) {
                    let alt = id.as_str();
                    // 仅允许在句首补声母（alt 恰比 p0 多 1 个首字符且以 p0 结尾），避免误改句首韵母
                    if alt.len() == p0.len() + 1 && alt.ends_with(p0) {
                        nk.clear();
                        nk.push_str(alt);
                        nk.push_str(p1);
                        if let Some(h) = dict.lookup_phrase(&nk, 1).first() {
                            if h.word.chars().count() == 2
                                && h.freq >= min_req
                                && best.as_ref().is_none_or(|b| h.freq > b.1)
                            {
                                best = Some((alt.to_owned(), h.freq));
                            }
                        }
                    }
                }
                best.map(|(alt, f)| (p0.len(), alt, f))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    let bos_weak_lead = bos_weak_lead_alt.is_some();
    // 通用句首零声母单字步异常（如 嗯不能->能不能、啊最近->他最近、额使用力->测试用例、哦马上->我马上），
    // 仅限孤立单字母元音及低实义语气音节 eng/en，排除 ei 与高频实义字 an/ang/er/ou（防误伤 ankuai->赶快）。
    let bos_zero_initial_single = n >= 12
        && top.steps.len() >= 2
        && top.steps[0].word.chars().count() == 1
        && {
            let e0 = top.steps[0].end as usize;
            e0 >= 1
                && e0 <= 3
                && e0 <= n
                && matches!(&clean[..e0], "a" | "e" | "o" | "eng")
        };
    // 句中或句尾出现孤立单字母元音步（如 明天早上+基地+啊+开始、再说一+比+啊 中的 啊）是高信噪比的漏韵尾/多按信号。
    let has_mid_orphan_vowel = n >= 10
        && top.steps.len() >= 3
        && top.steps[1..].iter().any(|st| {
            let s = st.start as usize;
            let e = st.end as usize;
            e == s + 1 && matches!(&clean[s..e], "a" | "e" | "o")
        });
    // 句中出现中低频 2 字词（freq < 6_000，如 汇集 4911 / 吸纳 3492 / 货车 4054）时，
    // 在长句（n >= 12, steps >= 3）中作为温和异常信号进入 O(1) 词典局部预检（无更高频词时零重解码开销）。
    let has_mid_weak_word = n >= 12
        && top.steps.len() >= 3
        && top
            .steps
            .iter()
            .skip(1)
            .any(|s| s.word.chars().count() == 2 && s.freq < 6_000);
    let has_severe_anomaly = !cliff_steps.is_empty()
        || eos_tail_suspect
        || has_dup_keys
        || bos_orphan_o
        || bos_weak_lead
        || bos_zero_initial_single
        || has_mid_orphan_vowel
        || has_mid_weak_word
        || avg_lm <= -5.5
        || (n > 10 && avg_lm <= -3.2 && has_low_freq_word)
        || (n > 10 && has_consecutive_singles && top.steps.len() >= 3 && avg_lm <= -1.9);
    if !has_severe_anomaly {
        return;
    }

    // 优先沿用 top.steps 自身的精确音节切分边界（避免贪心 segment_min_syllables 把 ji+di+a 错合为 ji+dia
    // 或把 xi+na 错切为 xin+a 导致边界错位）；仅在步骤内字节无法对齐时局部回退最小音节切分。
    let syl_tbl = SyllableTable::global();
    let Some(all_syls) = syl_tbl.segment_min_syllables(clean) else {
        return;
    };
    let mut syl_bounds: SmallVec<[(usize, usize); 16]> = SmallVec::new();
    {
        let mut aligned = true;
        let mut cur = 0usize;
        for step in &top.steps {
            let s = step.start as usize;
            let e = step.end as usize;
            if s != cur || e > n || s >= e {
                aligned = false;
                break;
            }
            let parts: SmallVec<[&str; 6]> = step.pinyin.split('\'').filter(|p| !p.is_empty()).collect();
            let sum_len: usize = parts.iter().map(|p| p.len()).sum();
            if !parts.is_empty() && sum_len == e - s {
                for p in parts {
                    syl_bounds.push((cur, cur + p.len()));
                    cur += p.len();
                }
            } else if let Some(sub) = syl_tbl.segment_min_syllables(&clean[s..e]) {
                for p in sub {
                    syl_bounds.push((cur, cur + p.len()));
                    cur += p.len();
                }
            } else {
                aligned = false;
                break;
            }
        }
        if !aligned || cur != n {
            syl_bounds.clear();
            let mut c = 0usize;
            for s in &all_syls {
                syl_bounds.push((c, c + s.len()));
                c += s.len();
            }
        }
    }

    // 定位需要局部探测的音节索引（按断崖严重度优先，其次孤立元音/尾漏/低频碎片步，最多 12 个）
    let mut probe_syl_indices: SmallVec<[usize; 12]> = SmallVec::new();
    let push_step_syls = |out: &mut SmallVec<[usize; 12]>, step: &tj_core::PathStep| {
        let s = step.start as usize;
        let e = step.end as usize;
        if s >= e || e > n {
            return;
        }
        for (idx, &(bs, be)) in syl_bounds.iter().enumerate() {
            if bs >= s && be <= e && out.len() < 12 && !out.contains(&idx) {
                out.push(idx);
            }
        }
    };
    for &si in &cliff_steps {
        push_step_syls(&mut probe_syl_indices, &top.steps[si]);
        if si > 0
            && (top.steps[si - 1].word.chars().count() == 1
                || (top.steps[si - 1].word.chars().count() <= 2
                    && top.steps[si - 1].freq < HIGH_FREQ_FUNC_CHAR))
        {
            push_step_syls(&mut probe_syl_indices, &top.steps[si - 1]);
        }
    }
    if has_mid_orphan_vowel {
        for (idx, &(bs, be)) in syl_bounds.iter().enumerate() {
            if idx > 0
                && be == bs + 1
                && matches!(&clean[bs..be], "a" | "e" | "o")
                && probe_syl_indices.len() < 12
                && !probe_syl_indices.contains(&idx)
            {
                probe_syl_indices.push(idx);
            }
        }
    }
    if eos_tail_suspect && !syl_bounds.is_empty() {
        let last_idx = syl_bounds.len() - 1;
        if probe_syl_indices.len() < 12 && !probe_syl_indices.contains(&last_idx) {
            probe_syl_indices.push(last_idx);
        }
    }
    for (si, step) in top.steps.iter().enumerate() {
        let is_single = step.word.chars().count() == 1;
        let is_low_single = is_single && step.freq < HIGH_FREQ_FUNC_CHAR;
        let adj_low_single = is_single
            && ((si > 0 && top.steps[si - 1].word.chars().count() == 1 && top.steps[si - 1].freq < HIGH_FREQ_FUNC_CHAR)
                || (si + 1 < top.steps.len() && top.steps[si + 1].word.chars().count() == 1 && top.steps[si + 1].freq < HIGH_FREQ_FUNC_CHAR));
        let in_triple_single = is_single
            && ((si >= 2 && top.steps[si - 1].word.chars().count() == 1 && top.steps[si - 2].word.chars().count() == 1)
                || (si >= 1 && si + 1 < top.steps.len() && top.steps[si - 1].word.chars().count() == 1 && top.steps[si + 1].word.chars().count() == 1)
                || (si + 2 < top.steps.len() && top.steps[si + 1].word.chars().count() == 1 && top.steps[si + 2].word.chars().count() == 1));
        let adj_bad_single_pair = is_single
            && !tj_lm::EOS_PARTICLES.contains(&step.word.as_str())
            && ((si + 1 < top.steps.len()
                && top.steps[si + 1].word.chars().count() == 1
                && !tj_lm::EOS_PARTICLES.contains(&top.steps[si + 1].word.as_str())
                && step_trans.get(si + 1).copied().unwrap_or(0.0) <= -6.2)
                || (si > 0
                    && top.steps[si - 1].word.chars().count() == 1
                    && !tj_lm::EOS_PARTICLES.contains(&top.steps[si - 1].word.as_str())
                    && step_trans.get(si).copied().unwrap_or(0.0) <= -6.2));
        let is_low_multi_frag = match step.word.chars().count() {
            2 => step.freq < 2_500,
            3 => step.freq < 400,
            _ => false,
        };
        let is_frag = is_low_single
            || adj_low_single
            || adj_bad_single_pair
            || in_triple_single
            || is_low_multi_frag
            || (has_mid_weak_word && si > 0 && step.word.chars().count() == 2 && step.freq < 6_000);
        if is_frag {
            push_step_syls(&mut probe_syl_indices, step);
        }
    }
    if (bos_orphan_o || bos_weak_lead || bos_zero_initial_single) && !syl_bounds.is_empty() {
        if probe_syl_indices.len() < 12 && !probe_syl_indices.contains(&0) {
            probe_syl_indices.push(0);
        }
    }
    if probe_syl_indices.is_empty() && avg_lm <= -5.5 {
        for idx in 0..syl_bounds.len().min(5) {
            probe_syl_indices.push(idx);
        }
    }
    if probe_syl_indices.is_empty() && !has_dup_keys {
        return;
    }

    // 仅因中低频 2 字词或句末语气词尾漏触发（无明显断崖/重键/孤立元音）时，采用高信噪比 O(1) 预检，
    // 保证正常流畅长句（Daily_Sentences_100 / Oral_EOS_Particles_10 / gate-typing）零无效重解码。
    let has_hard_anomaly = !cliff_steps.is_empty()
        || has_dup_keys
        || bos_orphan_o
        || bos_weak_lead
        || bos_zero_initial_single
        || has_mid_orphan_vowel
        || avg_lm <= -5.5
        || (n > 10 && avg_lm <= -3.2 && has_low_freq_word)
        || (n > 10 && has_consecutive_singles && top.steps.len() >= 3 && avg_lm <= -1.9);
    let weak_word_only = !has_hard_anomaly && has_mid_weak_word;
    let eos_only_strict = !has_hard_anomaly && eos_particle_tail_only;
    // 词典高频预检：返回匹配到的最高本地词频（0 表示不通过），便于按词频优先挑选最具把握的探测，
    // 绝不让字母序靠前的低频假词挤掉「打开/时间/回家/上午/地铁站/一下/怎么办」等高频真词！
    let local_word_strength = |idx: usize, alt: &str| -> u32 {
        let mut key = String::with_capacity(24);
        let orig_syl = &clean[syl_bounds[idx].0..syl_bounds[idx].1];
        let mut best_freq = 0u32;
        let is_long = n >= 10;
        let strict_precheck = weak_word_only || eos_only_strict;
        let min_2char = if strict_precheck {
            18_000
        } else if is_long {
            4_000
        } else {
            30_000
        };
        let min_3char = if strict_precheck { 4_500u32 } else { 1_200u32 };
        // 1) 左 1 + alt（2 字词）
        if idx > 0 {
            let (ls, le) = syl_bounds[idx - 1];
            let left = &clean[ls..le];
            key.clear();
            key.push_str(left);
            key.push_str(alt);
            if let Some(h) = dict.lookup_phrase(&key, 1).first() {
                if h.freq >= min_2char && h.word.chars().count() == 2 {
                    let mut orig_k = String::with_capacity(16);
                    orig_k.push_str(left);
                    orig_k.push_str(orig_syl);
                    let orig_f = dict
                        .lookup_phrase(&orig_k, 1)
                        .first()
                        .filter(|o| o.word.chars().count() == 2)
                        .map_or(0, |o| o.freq);
                    let req = if strict_precheck {
                        orig_f.saturating_mul(3).max(min_2char)
                    } else if is_long && orig_f < 10_000 {
                        orig_f.max(min_2char)
                    } else {
                        orig_f.saturating_mul(2).max(min_2char)
                    };
                    if h.freq >= req {
                        best_freq = best_freq.max(h.freq);
                    }
                }
            }
        }
        // 2) alt + 右 1（2 字词）
        if idx + 1 < syl_bounds.len() {
            let (rs, re) = syl_bounds[idx + 1];
            let right = &clean[rs..re];
            key.clear();
            key.push_str(alt);
            key.push_str(right);
            if let Some(h) = dict.lookup_phrase(&key, 1).first() {
                if h.freq >= min_2char && h.word.chars().count() == 2 {
                    let mut orig_k = String::with_capacity(16);
                    orig_k.push_str(orig_syl);
                    orig_k.push_str(right);
                    let orig_f = dict
                        .lookup_phrase(&orig_k, 1)
                        .first()
                        .filter(|o| o.word.chars().count() == 2)
                        .map_or(0, |o| o.freq);
                    let req = if strict_precheck {
                        orig_f.saturating_mul(3).max(min_2char)
                    } else if is_long && orig_f < 10_000 {
                        orig_f.max(min_2char)
                    } else {
                        orig_f.saturating_mul(2).max(min_2char)
                    };
                    if h.freq >= req {
                        best_freq = best_freq.max(h.freq);
                    }
                }
            }
        }
        if is_long {
            // 3) 左 2 + alt（3 字词，如 地铁站/没时间/怎么办/几个人/很好玩）
            if idx >= 2 {
                let (l2s, _) = syl_bounds[idx - 2];
                let (_, l1e) = syl_bounds[idx - 1];
                key.clear();
                key.push_str(&clean[l2s..l1e]);
                key.push_str(alt);
                if let Some(h) = dict.lookup_phrase(&key, 1).first() {
                    if h.freq >= min_3char && h.word.chars().count() == 3 {
                        best_freq = best_freq.max(h.freq.saturating_mul(4));
                    }
                }
            }
            // 4) 左 1 + alt + 右 1（3 字词，如 有没有/太慢了/不一样）
            if idx >= 1 && idx + 1 < syl_bounds.len() {
                let (ls, le) = syl_bounds[idx - 1];
                let (rs, re) = syl_bounds[idx + 1];
                key.clear();
                key.push_str(&clean[ls..le]);
                key.push_str(alt);
                key.push_str(&clean[rs..re]);
                if let Some(h) = dict.lookup_phrase(&key, 1).first() {
                    if h.freq >= min_3char && h.word.chars().count() == 3 {
                        best_freq = best_freq.max(h.freq.saturating_mul(4));
                    }
                }
            }
            // 5) alt + 右 2（3 字词，如 太慢了/一下子）
            if idx + 2 < syl_bounds.len() {
                let (r1s, _) = syl_bounds[idx + 1];
                let (_, r2e) = syl_bounds[idx + 2];
                key.clear();
                key.push_str(alt);
                key.push_str(&clean[r1s..r2e]);
                if let Some(h) = dict.lookup_phrase(&key, 1).first() {
                    if h.freq >= min_3char && h.word.chars().count() == 3 {
                        best_freq = best_freq.max(h.freq.saturating_mul(4));
                    }
                }
            }
            // 6) 句首零声母单字补声母（仅长句 n >= 12，如 o->wo、a->ta、eng->neng、e->ce），
            //    或句中孤立单字母 o->wo（yao+o->yao+wo），绝不在短英文 opena 上触发。
            if (idx == 0 && (orig_syl.len() == 1 || bos_zero_initial_single)) || orig_syl == "o" {
                if let Some(id) = syl_tbl.lookup(alt) {
                    if let Some(h) = dict.lookup_char_at(id, 0) {
                        let min_f = if idx == 0 { 800_000 } else { 5_000_000 };
                        if h.freq >= min_f {
                            best_freq = best_freq.max(h.freq / 4);
                        }
                    }
                }
            }
            // 7) 句尾非语气词尾漏补全（单字如 还没熟->还没睡、马上就打->马上就到；
            //    或低频 2 字尾词如 没熟 f=1312 -> 没+睡、典故 f=4749 -> 点+贵）：
            //    仅限在尾音节末尾补 1 键（alt.starts_with(orig_syl)），通过高置信 .gram 转移预检才放行。
            if idx + 1 == syl_bounds.len() && !eos_only_strict && best_freq == 0 {
                if let Some(prev_step) = top.steps.len().checked_sub(2).and_then(|i| top.steps.get(i)) {
                    let last_step = top.steps.last().unwrap();
                    if last_step.word.chars().count() == 1 {
                        let orig_t = lm.transition_score_with_freq(
                            &prev_step.word,
                            &last_step.word,
                            PositionRole::Eos,
                            last_step.freq,
                        );
                        if let Some(id) = syl_tbl.lookup(alt) {
                            let cnt = dict.char_count(id).min(4);
                            for ci in 0..cnt {
                                if let Some(ch) = dict.lookup_char_at(id, ci) {
                                    if ch.freq < 60_000 {
                                        continue;
                                    }
                                    let new_t = lm.transition_score_with_freq(
                                        &prev_step.word,
                                        ch.word,
                                        PositionRole::Eos,
                                        ch.freq,
                                    );
                                    if new_t > orig_t + 2.2 && new_t >= -6.5 {
                                        best_freq = best_freq.max(ch.freq / 10);
                                        break;
                                    }
                                }
                            }
                        }
                    } else if last_step.word.chars().count() == 2
                        && last_step.freq < 6_000
                        && alt.len() == orig_syl.len() + 1
                        && alt.starts_with(orig_syl)
                        && idx >= 1
                    {
                        // 取倒数第 2 音节的首高频单字（如 mei->没、dian->点）校验与补尾键新字的 .gram 搭配
                        let (ls, le) = syl_bounds[idx - 1];
                        let prev_syl = &clean[ls..le];
                        let mut prev_cands: SmallVec<[&str; 2]> = SmallVec::new();
                        if let Some(first_ch) = last_step.word.chars().next() {
                            let first_len = first_ch.len_utf8();
                            prev_cands.push(&last_step.word[..first_len]);
                        }
                        if let Some(pid) = syl_tbl.lookup(prev_syl) {
                            if let Some(pch) = dict.lookup_char_at(pid, 0) {
                                if !prev_cands.contains(&pch.word) {
                                    prev_cands.push(pch.word);
                                }
                            }
                        }
                        if let Some(id) = syl_tbl.lookup(alt) {
                            let cnt = dict.char_count(id).min(4);
                            'tail2: for ci in 0..cnt {
                                if let Some(ch) = dict.lookup_char_at(id, ci) {
                                    if ch.freq < 80_000 {
                                        continue;
                                    }
                                    for &pc in &prev_cands {
                                        let new_t = lm.transition_score_with_freq(
                                            pc,
                                            ch.word,
                                            PositionRole::Eos,
                                            ch.freq,
                                        );
                                        if new_t >= -5.8 {
                                            best_freq = best_freq.max(ch.freq / 10);
                                            break 'tail2;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        best_freq
    };

    // 仅服务于孤立断崖单字邻键（TypoSub）的双侧 .gram 转移预检（如 有点+囊+没时间->忙、赶快+起+休息->去、已经+嘎+给你->发），
    // 不混入 TypoDel，避免高频单字（开/会/打）抢占正常多字词漏键预算。
    let single_step_sub_lm_strength = |idx: usize, alt: &str| -> u32 {
        if idx == 0 || idx + 1 >= syl_bounds.len() {
            return 0;
        }
        let (bs, be) = syl_bounds[idx];
        let Some(si) = top.steps.iter().position(|st| {
            st.start as usize == bs && st.end as usize == be && st.word.chars().count() == 1
        }) else {
            return 0;
        };
        if si == 0 || si + 1 >= top.steps.len() {
            return 0;
        }
        let prev_w = top.steps[si - 1].word.as_str();
        let cur_st = &top.steps[si];
        let next_st = &top.steps[si + 1];
        let next_role = if si + 2 == top.steps.len() {
            PositionRole::Eos
        } else {
            PositionRole::Mid
        };
        let orig_pair = lm.transition_score_with_freq(prev_w, &cur_st.word, PositionRole::Mid, cur_st.freq)
            + lm.transition_score_with_freq(&cur_st.word, &next_st.word, next_role, next_st.freq);
        if let Some(id) = syl_tbl.lookup(alt) {
            let cnt = dict.char_count(id).min(3);
            for ci in 0..cnt {
                if let Some(ch) = dict.lookup_char_at(id, ci) {
                    if ch.freq < 120_000 {
                        continue;
                    }
                    let new_pair = lm.transition_score_with_freq(prev_w, ch.word, PositionRole::Mid, ch.freq)
                        + lm.transition_score_with_freq(ch.word, &next_st.word, next_role, next_st.freq);
                    if new_pair > orig_pair + 3.5 && new_pair >= -13.0 {
                        return (ch.freq / 400).clamp(4_000, 12_000);
                    }
                }
            }
        }
        0
    };

    let mut scored_probes: Vec<(u32, String, EdgeKind, usize)> = Vec::new();
    let mut push_probe = |priority: u32, mutated: String, kind: EdgeKind, edit_pos: usize| {
        if mutated == clean {
            return;
        }
        if let Some(existing) = scored_probes.iter_mut().find(|p| p.1 == mutated) {
            if priority > existing.0 {
                existing.0 = priority;
                existing.2 = kind;
                existing.3 = edit_pos;
            }
        } else {
            scored_probes.push((priority, mutated, kind, edit_pos));
        }
    };

    for &idx in &probe_syl_indices {
        let (s, e) = syl_bounds[idx];
        let syl = &clean[s..e];
        let is_eos_particle_only_idx = eos_particle_tail_only
            && idx + 1 == syl_bounds.len()
            && cliff_steps.is_empty();

        // 1. 通用异常窗口相邻两键换位（TypoSwap）：
        //    长句（n >= 10）自动覆盖单音节内换位与跨两音节换位（ti+na->tian / xi+na->xian / di+na->dian /
        //    ti+a->tai / hu+ci->hui / shi+a+zi->shi+zai），以窗口附近词典频次做统一准入预检；
        //    短串（n < 10）仅做单音节内 ou<->uo 换位，避免抢占短漏键词（如 teian->特点、bushaoen->不少人）。
        if n >= 10 && !is_eos_particle_only_idx {
            // 若下一音节为孤立单字母元音 a（如 ku+a+qiu），顺延 1 音节纳入跨音节换位窗口，救回 kuaqiu->kuaiqu 等 3 段错切换位；
            // 排除孤立 e/o，避免干扰 ji+la+e 或 fa+o+zhe 的正常邻键恢复。
            let (win_end, orig_syl_cnt, right_after_idx) = if idx + 2 < syl_bounds.len()
                && syl_bounds[idx + 1].1 - syl_bounds[idx + 1].0 == 1
                && &clean[syl_bounds[idx + 1].0..syl_bounds[idx + 1].1] == "a"
                && syl_bounds[idx + 2].1 - s <= 8
            {
                (syl_bounds[idx + 2].1, 3usize, idx + 3)
            } else if idx + 1 < syl_bounds.len() {
                (syl_bounds[idx + 1].1, 2usize, idx + 2)
            } else {
                (e, 1usize, idx + 1)
            };
            let mut wbuf = clean[s..win_end].as_bytes().to_vec();
            for k in 0..wbuf.len().saturating_sub(1) {
                if wbuf[k] == wbuf[k + 1] {
                    continue;
                }
                wbuf.swap(k, k + 1);
                if let Ok(sw_win) = std::str::from_utf8(&wbuf) {
                    if let Some(sw_syls) = syl_tbl.segment_min_syllables(sw_win) {
                        // MDL 约束：禁止单次换位把合法音节反向拆成更多音节（如 jian(1) -> ji+na(2) 造出「沿海以及那」）。
                        if sw_syls.len() > orig_syl_cnt {
                            wbuf.swap(k, k + 1);
                            continue;
                        }
                        let single_syl_swap = s + k + 1 < e && sw_syls.len() == 1;
                        let mut best_f = 0u32;
                        if single_syl_swap {
                            let alt = sw_syls[0];
                            best_f = local_word_strength(idx, alt);
                            if avg_lm <= -5.5 {
                                best_f = best_f.max(20_000);
                            }
                        } else {
                            // 跨音节换位（如 ti+na->tian、ti+a->tai、kua+qiu->kuai+qu）：用合并后窗口 + 左/右邻校验词典高频词
                            let mdl_shrink = sw_syls.len() < orig_syl_cnt;
                            let min_sw2 = if mdl_shrink { 2_500 } else { 8_000 };
                            let mut probe_k = String::with_capacity(24);
                            if let Some(h) = dict.lookup_phrase(sw_win, 1).first() {
                                if h.freq >= min_sw2 && h.word.chars().count() == sw_syls.len() {
                                    best_f = best_f.max(h.freq);
                                }
                            }
                            if idx > 0 {
                                let (ls, le) = syl_bounds[idx - 1];
                                probe_k.clear();
                                probe_k.push_str(&clean[ls..le]);
                                probe_k.push_str(sw_syls[0]);
                                if let Some(h) = dict.lookup_phrase(&probe_k, 1).first() {
                                    if h.freq >= min_sw2 && h.word.chars().count() == 2 {
                                        best_f = best_f.max(h.freq);
                                    }
                                }
                                if sw_syls.len() == 2 {
                                    probe_k.push_str(sw_syls[1]);
                                    if let Some(h) = dict.lookup_phrase(&probe_k, 1).first() {
                                        if h.freq >= 3_500 && h.word.chars().count() == 3 {
                                            best_f = best_f.max(h.freq.saturating_mul(3));
                                        }
                                    }
                                }
                            }
                            if right_after_idx < syl_bounds.len() {
                                let (r2s, r2e) = syl_bounds[right_after_idx];
                                probe_k.clear();
                                probe_k.push_str(sw_syls[sw_syls.len() - 1]);
                                probe_k.push_str(&clean[r2s..r2e]);
                                if let Some(h) = dict.lookup_phrase(&probe_k, 1).first() {
                                    if h.freq >= min_sw2 && h.word.chars().count() == 2 {
                                        best_f = best_f.max(h.freq);
                                    }
                                }
                                if right_after_idx + 1 < syl_bounds.len() {
                                    let (r3s, r3e) = syl_bounds[right_after_idx + 1];
                                    probe_k.push_str(&clean[r3s..r3e]);
                                    if let Some(h) = dict.lookup_phrase(&probe_k, 1).first() {
                                        if h.freq >= 1_500 && h.word.chars().count() == 3 {
                                            best_f = best_f.max(h.freq.saturating_mul(3));
                                        }
                                    }
                                }
                            }
                        }
                        if best_f > 0 {
                            let mut mutated = String::with_capacity(n);
                            mutated.push_str(&clean[..s]);
                            mutated.push_str(sw_win);
                            mutated.push_str(&clean[win_end..]);
                            push_probe(
                                best_f.saturating_add(25_000),
                                mutated,
                                EdgeKind::TypoSwap,
                                s + k,
                            );
                        }
                    }
                }
                wbuf.swap(k, k + 1);
            }
        } else if syl.len() >= 3 && (syl.ends_with("ou") || syl.ends_with("uo")) {
            let mut wbuf = syl.as_bytes().to_vec();
            let last = wbuf.len() - 1;
            wbuf.swap(last - 1, last);
            if let Ok(alt) = std::str::from_utf8(&wbuf) {
                if syl_tbl.is_normal_syllable(alt) {
                    let str_f = local_word_strength(idx, alt);
                    if avg_lm <= -5.5 || str_f > 0 {
                        let mut mutated = String::with_capacity(n);
                        mutated.push_str(&clean[..s]);
                        mutated.push_str(alt);
                        mutated.push_str(&clean[e..]);
                        push_probe(str_f.max(20_000), mutated, EdgeKind::TypoSwap, s + last - 1);
                    }
                }
            }
        }

        // 2. 全位置漏字母恢复（TypoDel）：长句复用 omission::completions（覆盖声母/介音/韵尾），
        //    禁止对句首双字母零声母音节（如 诶/哎/恩）补声母（防 eishengrikuaile -> 卫生日快乐），
        //    禁止对已成高频多字词（freq >= 10_000，如 伟大）的音节做漏键篡改（防 伟大高吗 -> 为蛋糕吗），
        //    对句中孤立单字母元音优先检查多按删键（防 zhejuahua -> 这句大话）。
        //    短串（n < 10）保持原有的非首字母韵母/鼻音补全，避免误改英文前缀（如 opena）。
        let is_eos_vowel = idx + 1 == syl_bounds.len() && syl.len() == 1;
        // 保护句首 ei（防 eishengrikuaile -> 卫生日快乐）；其它零声母（如 eng -> neng 能不能）
        // 在长句中放行，由 local_word_strength 与下游神经模型把关。
        let is_bos_zero_initial_multi = idx == 0 && syl == "ei";
        let in_multi_char_word = top.steps.iter().any(|st| {
            (st.start as usize) <= s
                && (st.end as usize) >= e
                && st.word.chars().count() >= 2
                && st.freq >= 2_000
        });
        let in_cliff = cliff_steps.iter().any(|&si| {
            let st = &top.steps[si];
            let prev_ok = si > 0
                && (top.steps[si - 1].start as usize) <= s
                && (top.steps[si - 1].end as usize) >= e
                && top.steps[si - 1].word.chars().count() == 1;
            ((st.start as usize) <= s && (st.end as usize) >= e) || prev_ok
        });
        let in_high_freq_multi_word = top.steps.iter().any(|st| {
            (st.start as usize) <= s
                && (st.end as usize) >= e
                && st.word.chars().count() >= 2
                && st.freq >= 10_000
        });
        if n >= 10 {
            // 先检查孤立单字母冗余元音删键（TypoIns，如 zhejuahua -> zhejuhua 这句话），优先级高于补声母。
            if syl.len() == 1 && idx > 0 && matches!(syl, "a" | "e" | "o") {
                if idx + 1 < syl_bounds.len() {
                    let mut mutated = String::with_capacity(n - 1);
                    mutated.push_str(&clean[..s]);
                    mutated.push_str(&clean[e..]);
                    if syl_tbl.segment_min_syllables(&mutated).is_some() {
                        let (ls, le) = syl_bounds[idx - 1];
                        let (rs, re) = syl_bounds[idx + 1];
                        let mut k2 = String::with_capacity(16);
                        k2.push_str(&clean[ls..le]);
                        k2.push_str(&clean[rs..re]);
                        let f2 = dict
                            .lookup_phrase(&k2, 1)
                            .first()
                            .map_or(0, |h| h.freq);
                        let f3 = if idx >= 2 {
                            let (l2s, _) = syl_bounds[idx - 2];
                            let mut k3 = String::with_capacity(24);
                            k3.push_str(&clean[l2s..le]);
                            k3.push_str(&clean[rs..re]);
                            dict.lookup_phrase(&k3, 1).first().map_or(0, |h| h.freq)
                        } else {
                            0
                        };
                        if f2 >= 10_000 || f3 >= 3_000 {
                            push_probe(
                                f2.max(f3.saturating_mul(4)).saturating_add(40_000),
                                mutated,
                                EdgeKind::TypoIns,
                                s,
                            );
                        }
                    }
                }
                // 同步检查孤立元音左合并漏键（含句中与句尾：如 ming+ti+a -> ming+tian 明天、ji+di+a -> ji+dian 几点、
                // yi+bi+a -> yi+bian 一遍、fang+bi+a -> fang+bian 方便）
                let (ls, le) = syl_bounds[idx - 1];
                if le - ls == 2 {
                    let merged = &clean[ls..e];
                    let mut mk = String::with_capacity(20);
                    for &id in omission::completions(merged) {
                        let alt = id.as_str();
                        let mut best_f = 0u32;
                        if idx >= 2 {
                            let (l2s, l2e) = syl_bounds[idx - 2];
                            mk.clear();
                            mk.push_str(&clean[l2s..l2e]);
                            mk.push_str(alt);
                            if let Some(h) = dict.lookup_phrase(&mk, 1).first() {
                                if h.freq >= 8_000 && h.word.chars().count() == 2 {
                                    best_f = best_f.max(h.freq);
                                }
                            }
                        }
                        if idx + 1 < syl_bounds.len() {
                            let (rs, re) = syl_bounds[idx + 1];
                            mk.clear();
                            mk.push_str(alt);
                            mk.push_str(&clean[rs..re]);
                            if let Some(h) = dict.lookup_phrase(&mk, 1).first() {
                                if h.freq >= 8_000 && h.word.chars().count() == 2 {
                                    best_f = best_f.max(h.freq);
                                }
                            }
                        }
                        if best_f > 0 {
                            let mut m_ins = String::with_capacity(n + 1);
                            m_ins.push_str(&clean[..ls]);
                            m_ins.push_str(alt);
                            m_ins.push_str(&clean[e..]);
                            push_probe(
                                best_f.saturating_add(35_000),
                                m_ins,
                                EdgeKind::TypoDel,
                                e,
                            );
                        }
                    }
                }
            }
            let allow_bos_lead_del = idx == 0 && (bos_weak_lead || bos_orphan_o);
            if !is_eos_vowel
                && !is_bos_zero_initial_multi
                && (!in_high_freq_multi_word || in_cliff || allow_bos_lead_del)
                && (1..=5).contains(&syl.len())
            {
                for &id in omission::completions(syl) {
                    let alt = id.as_str();
                    let str_f = if allow_bos_lead_del && in_high_freq_multi_word && !in_cliff {
                        // 句首假高频 2 字词补声母（如 hege 合格 -> zhege 这个）：严格要求新前两音节词频 >= 原词 5 倍且 >= 80_000
                        if syl_bounds.len() >= 2 {
                            let (rs, re) = syl_bounds[1];
                            let mut nk = String::with_capacity(16);
                            nk.push_str(alt);
                            nk.push_str(&clean[rs..re]);
                            let new_f = dict
                                .lookup_phrase(&nk, 1)
                                .first()
                                .filter(|h| h.word.chars().count() == 2)
                                .map_or(0, |h| h.freq);
                            let orig_f = top.steps[0].freq;
                            if new_f >= orig_f.saturating_mul(5).max(80_000) {
                                new_f
                            } else {
                                0
                            }
                        } else {
                            0
                        }
                    } else {
                        local_word_strength(idx, alt)
                    };
                    if str_f > 0 {
                        let mut mutated = String::with_capacity(n + 1);
                        mutated.push_str(&clean[..s]);
                        mutated.push_str(alt);
                        mutated.push_str(&clean[e..]);
                        // 漏键给轻微优先权重，避免被同位置邻键挤出 Top-10
                        push_probe(
                            str_f.saturating_add(15_000),
                            mutated,
                            EdgeKind::TypoDel,
                            s,
                        );
                    }
                }
            }

            // 3. 长句邻键替换（TypoSub）：仅 n >= 10 且该音节不属于高频多字词（防 豆包->都好）；
            //    覆盖连续单字碎片以及句中夹在多字词间的孤立严重断崖单字（如 有点+囊+没时间、赶快+起+休息、已经+嘎+给你），
            //    严禁在句尾或正常漏键位置乱发 TypoSub 抢占 TypoDel 席位。
            let in_adj_single_pair = top.steps.iter().enumerate().any(|(si, st)| {
                (st.start as usize) <= s
                    && (st.end as usize) >= e
                    && st.word.chars().count() == 1
                    && ((si > 0
                        && top.steps[si - 1].word.chars().count() == 1
                        && !tj_lm::EOS_PARTICLES.contains(&top.steps[si - 1].word.as_str()))
                        || (si + 1 < top.steps.len()
                            && top.steps[si + 1].word.chars().count() == 1
                            && !tj_lm::EOS_PARTICLES.contains(&top.steps[si + 1].word.as_str())))
            });
            let is_mid_cliff_isolated_single = idx > 0
                && idx + 1 < syl_bounds.len()
                && top.steps.iter().enumerate().any(|(si, st)| {
                    st.start as usize == s
                        && st.end as usize == e
                        && st.word.chars().count() == 1
                        && !tj_lm::EOS_PARTICLES.contains(&st.word.as_str())
                        && step_trans.get(si).copied().unwrap_or(0.0) <= -10.5
                });
            let allow_sub = !is_eos_particle_only_idx
                && !in_multi_char_word
                && (has_consecutive_singles
                    || (in_cliff && (in_adj_single_pair || is_mid_cliff_isolated_single)))
                && (2..=6).contains(&syl.len());
            if allow_sub {
                let sb = syl.as_bytes();
                let mut cand = String::with_capacity(6);
                for k in 0..sb.len() {
                    for &nb in tj_core::qwerty_neighbors(sb[k]) {
                        if nb == sb[k] {
                            continue;
                        }
                        cand.clear();
                        cand.push_str(&syl[..k]);
                        cand.push(nb as char);
                        cand.push_str(&syl[k + 1..]);
                        if syl_tbl.is_normal_syllable(&cand) {
                            let mut str_f = local_word_strength(idx, &cand);
                            if str_f == 0 && is_mid_cliff_isolated_single {
                                str_f = single_step_sub_lm_strength(idx, &cand);
                            }
                            if str_f > 0 {
                                let mut mutated = String::with_capacity(n);
                                mutated.push_str(&clean[..s]);
                                mutated.push_str(&cand);
                                mutated.push_str(&clean[e..]);
                                push_probe(
                                    str_f,
                                    mutated,
                                    EdgeKind::TypoSub,
                                    s + k,
                                );
                            }
                        }
                    }
                }
            }
        } else if (2..=4).contains(&syl.len()) {
            let mut cand = String::with_capacity(6);
            for pos in 1..=syl.len() {
                for &ins in b"aeiougnh" {
                    cand.clear();
                    cand.push_str(&syl[..pos]);
                    cand.push(ins as char);
                    cand.push_str(&syl[pos..]);
                    if syl_tbl.is_normal_syllable(&cand) {
                        let str_f = local_word_strength(idx, &cand);
                        if str_f > 0 {
                            let mut mutated = String::with_capacity(n + 1);
                            mutated.push_str(&clean[..s]);
                            mutated.push_str(&cand);
                            mutated.push_str(&clean[e..]);
                            push_probe(str_f, mutated, EdgeKind::TypoDel, s + pos);
                        }
                    }
                }
            }
        }

        // 4. 多按冗余元音删键恢复（TypoIns）：如 kai->ka（咖啡）、xiei->xie（谢谢），高优先级防被挤出；
        //    不擅自删改已成中高频多字词的非断崖音节（如 豆包 -> 都把）。
        if !is_eos_particle_only_idx
            && (!in_multi_char_word || in_cliff)
            && syl.len() >= 3
        {
            let sb = syl.as_bytes();
            let mut cand = String::with_capacity(6);
            for k in 1..sb.len() {
                if !matches!(sb[k], b'a' | b'e' | b'i' | b'o' | b'u') {
                    continue;
                }
                cand.clear();
                cand.push_str(&syl[..k]);
                cand.push_str(&syl[k + 1..]);
                if syl_tbl.is_normal_syllable(&cand) {
                    let str_f = local_word_strength(idx, &cand);
                    if str_f > 0 {
                        let mut mutated = String::with_capacity(n);
                        mutated.push_str(&clean[..s]);
                        mutated.push_str(&cand);
                        mutated.push_str(&clean[e..]);
                        push_probe(str_f.saturating_add(30_000), mutated, EdgeKind::TypoIns, s + k);
                    }
                }
            }
        }

        // 5. 跨音节借韵母漏声母拆解（仅 n >= 10，如 tian+qiu+cuo -> tian+qi+bu+cuo）
        if n >= 10 && idx > 0 && idx + 1 < syl_bounds.len() && syl.len() >= 3 {
            let (ls, le) = syl_bounds[idx - 1];
            let (rs, re) = syl_bounds[idx + 1];
            let prefix_part = &syl[..syl.len() - 1];
            let tail_char = &syl[syl.len() - 1..];
            if syl_tbl.is_normal_syllable(prefix_part) {
                let mut lk = String::with_capacity(16);
                lk.push_str(&clean[ls..le]);
                lk.push_str(prefix_part);
                let left_f = dict
                    .lookup_phrase(&lk, 1)
                    .first()
                    .filter(|h| h.freq >= 10_000 && h.word.chars().count() == 2)
                    .map_or(0, |h| h.freq);
                if left_f > 0 {
                    let mut rk = String::with_capacity(16);
                    for &id in omission::completions(tail_char) {
                        let alt = id.as_str();
                        rk.clear();
                        rk.push_str(alt);
                        rk.push_str(&clean[rs..re]);
                        if let Some(h) = dict.lookup_phrase(&rk, 1).first() {
                            if h.freq >= 10_000 && h.word.chars().count() == 2 {
                                let mut mutated = String::with_capacity(n + 1);
                                mutated.push_str(&clean[..s]);
                                mutated.push_str(prefix_part);
                                mutated.push_str(alt);
                                mutated.push_str(&clean[e..]);
                                push_probe(
                                    left_f.min(h.freq).saturating_add(10_000),
                                    mutated,
                                    EdgeKind::TypoDel,
                                    e - 1,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    drop(push_probe);
    if let Some((p0_len, ref alt, f)) = bos_weak_lead_alt {
        let mut mutated = String::with_capacity(n + 1);
        mutated.push_str(alt);
        mutated.push_str(&clean[p0_len..]);
        if !scored_probes.iter().any(|p| p.1 == mutated) {
            scored_probes.push((f.saturating_add(120_000), mutated, EdgeKind::TypoDel, 0));
        }
    }
    // 6. 精确覆盖下因多按冗余/重复键被误拆成两音节：
    //    - 短串（<= 16）：整词查表（xieixie/yaanjiusheng/geengxinle/faangcheng/nameduoreen）；
    //    - 长句（10..=40）连续重复双键（cb[k] == cb[k-1]，如 xiawusandiaankeshikeyi / xiaozhoumodaasuanqunali /
    //      wogenbenmeeitingdong / tazuijinzhuaangtaibucuo / zhegefangannkeyikaolv）：直接删去重键后按精确音节切分验证，
    //      每句通常仅 1~2 处重键，O(1) 探测即可全量恢复长句连敲！
    if (avg_lm <= -5.5 && n <= 12) || has_dup_keys {
        let cb = clean.as_bytes();
        let mut mutated = String::with_capacity(n);
        for k in 1..n.saturating_sub(1) {
            let is_dup_pair = cb[k] == cb[k - 1];
            let is_dup = is_dup_pair || cb[k] == cb[k + 1];
            let is_vowel = matches!(cb[k], b'a' | b'e' | b'i' | b'o' | b'u');
            if !is_dup && !(avg_lm <= -5.5 && n <= 12 && is_vowel) {
                continue;
            }
            // 同一对重复键只删第二个位置，避免重复探测
            if is_dup && !is_dup_pair && n > 16 {
                continue;
            }
            mutated.clear();
            mutated.push_str(&clean[..k]);
            mutated.push_str(&clean[k + 1..]);
            if mutated == clean {
                continue;
            }
            let mut prio = 0u32;
            if n <= 16 {
                if let Some(h) = dict.lookup_phrase(&mutated, 1).first() {
                    let min_f = if is_dup { 3_000 } else { 15_000 };
                    if h.freq >= min_f {
                        prio = h.freq.saturating_add(if is_dup { 80_000 } else { 40_000 });
                    }
                }
            }
            if prio == 0 && is_dup_pair && n >= 10 {
                if let Some(new_syls) = syl_tbl.segment_min_syllables(&mutated) {
                    if new_syls.len() < all_syls.len() || (new_syls.len() == all_syls.len() && !cliff_steps.is_empty()) {
                        prio = 180_000;
                    }
                }
            }
            if prio > 0 {
                if let Some(ex) = scored_probes.iter_mut().find(|p| p.1 == mutated) {
                    if prio > ex.0 {
                        ex.0 = prio;
                        ex.2 = EdgeKind::TypoIns;
                        ex.3 = k;
                    }
                } else {
                    scored_probes.push((prio, mutated.clone(), EdgeKind::TypoIns, k));
                }
            }
        }
    }

    if scored_probes.is_empty() {
        return;
    }
    // 按词典频率证据降序排序，按异常强度自适应收束重解码预算，严控正常长句增量打字延迟。
    let max_probes = if avg_lm <= -4.5 {
        8
    } else if has_hard_anomaly {
        5
    } else {
        3
    };
    scored_probes.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    // 仅当最严重断崖步（cliff_steps[0]）及其紧邻前一步在前 max_probes 中均完全缺席时，
    // 才保底补入 1 个该断崖步的高置信探测，绝不把已入围的邻步真探测（如 fa+o->dao）踢出。
    if scored_probes.len() > max_probes {
        if let Some(&worst_si) = cliff_steps.first() {
            let ws = top.steps[worst_si].start as usize;
            let we = top.steps[worst_si].end as usize;
            let cov_start = if worst_si > 0 {
                top.steps[worst_si - 1].start as usize
            } else {
                ws
            };
            let already_covered = scored_probes[..max_probes]
                .iter()
                .any(|p| p.3 >= cov_start && p.3 < we);
            if !already_covered {
                if let Some(pos) = scored_probes[max_probes..]
                    .iter()
                    .position(|p| p.3 >= ws && p.3 < we && p.0 >= 20_000)
                {
                    scored_probes.swap(max_probes - 1, max_probes + pos);
                }
            }
        }
        scored_probes.truncate(max_probes);
    }

    // 使用关闭 typo 的轻量配置进行局部重解码，避免递归放大开销
    let mut probe_cfg = cfg.clone();
    probe_cfg.enable_smart_typo = false;
    probe_cfg.beam_width = cfg.beam_width.min(16);
    probe_cfg.long_input_beam_width = cfg.long_input_beam_width.min(16);

    let top_score = top.intrinsic_score();
    // 最多保留 2 个高增益恢复候选（优先保留不同编辑类型的最优解，如漏键 vs 邻键），
    // 交由下游 8×448 神经模型做语义终审，避免静态分误用邻键假词覆盖漏键真词（如 市民 vs 时间）。
    let mut recovered: Vec<(EdgeKind, Candidate)> = Vec::new();

    for (_, mutated, kind, edit_pos) in scored_probes {
        let res = SentenceDecoder::decode(&mutated, context_before, dict, lm, userdb, &probe_cfg);
        let Some(mut cand) = res
            .candidates
            .into_iter()
            .find(|c| {
                c.is_full_coverage(mutated.len())
                    && c.evidence.edits.total_typos() == 0
                    && c.evidence.edits.english_segments == 0
            })
        else {
            continue;
        };
        if cand.text == top.text || recovered.iter().any(|(_, c)| c.text == cand.text) {
            continue;
        }
        // 附加单次纠错代价并映射坐标回原串长度 n（连续重键删键采用与非精确通路一致的 0.65x 轻度代价）
        let is_dup_del = kind == EdgeKind::TypoIns
            && edit_pos > 0
            && clean.as_bytes().get(edit_pos) == clean.as_bytes().get(edit_pos - 1);
        let pen = match kind {
            EdgeKind::TypoSwap => cfg.typo_swap_penalty,
            EdgeKind::TypoDel => cfg.typo_del_penalty,
            EdgeKind::TypoIns if is_dup_del => cfg.typo_ins_penalty * 0.65,
            EdgeKind::TypoIns => cfg.typo_ins_penalty,
            _ => cfg.typo_sub_penalty,
        };
        if let Some(existing) = candidates.iter_mut().find(|c| c.text == cand.text) {
            // 若主解码器已提前产出同名连敲重键删键候选（如 xuyaoo -> 需要），
            // 同步补标 long_exact_rival 与一致的重键代价，避免被 ExactAnchor 打入弱纠错区扣分。
            if is_dup_del
                && existing.evidence.edits.typo_ins == 1
                && existing.evidence.edits.total_edits() == 1
            {
                if existing.evidence.edit_penalty < -pen {
                    existing.evidence.edit_penalty = -pen;
                }
                if cfg.enable_neural_rerank && n >= 10 && top_chars >= 5 {
                    existing.evidence.long_exact_rival = true;
                }
            }
            continue;
        }
        cand.evidence.edits.add_kind(kind);
        cand.evidence.edit_penalty -= pen;
        cand.start = 0;
        cand.end = n as u16;
        remap_steps_to_raw(&mut cand.steps, mutated.len(), n, edit_pos);
        // 仅当纠错后的整句在扣除单次纠错惩罚后显著更流畅才采纳；
        // 对 MDL 缩字恢复（如 7 字「今天体那岂不错」-> 6 字「今天天气不错」，或连敲重键多拆 1 字），
        // 因少 1 个字的 lex_score 天然偏低，只要 LM 暴涨且步数严格减少即可放行交由神经模型终审。
        let cand_chars = cand.text.chars().count();
        let bos_o_to_wo = bos_orphan_o
            && cand.text.starts_with('我')
            && cand.evidence.lm_score > top.evidence.lm_score + 1.0
            && cand.intrinsic_score() > top_score - 8.5;
        let bos_lead_upgrade = bos_weak_lead
            && edit_pos == 0
            && cand.steps.first().is_some_and(|s| s.freq >= top.steps[0].freq.saturating_mul(5).max(80_000))
            && cand.steps.len() <= top.steps.len()
            && cand.intrinsic_score() > top_score - 6.0;
        let strong_gain = bos_o_to_wo
            || bos_lead_upgrade
            || (cand.evidence.lm_score > top.evidence.lm_score + 4.5
                && cand.intrinsic_score() > top_score + 1.5)
            || (cand.steps.len() < top.steps.len()
                && (has_consecutive_singles || !cliff_steps.is_empty() || has_dup_keys)
                && cand.steps.iter().all(|s| s.freq >= 5_000)
                && cand.evidence.lm_score > top.evidence.lm_score + 2.5
                && cand.intrinsic_score() > top_score + 0.5)
            || (cand_chars < top_chars
                && cand.steps.len() < top.steps.len()
                && cand.evidence.lm_score > top.evidence.lm_score + 6.0
                && cand.intrinsic_score() > top_score - 3.5)
            || (n >= 12
                && !cliff_steps.is_empty()
                && cand.steps.len() <= top.steps.len()
                && cand.evidence.lm_score > top.evidence.lm_score + 5.5
                && cand.intrinsic_score() > top_score - 1.0);
        // 长句伪精确神经终审软竞争提议：
        // 当静态分因全额 edit_penalty 或碰巧切成高频假词而无法独自翻盘时，
        // 按词长分档校验词频（3+ 字整词按 Zipf 分布天然在 300~2000，或原样复用原句步骤），
        // 只要局部 1-Edit 恢复句步数不膨胀且静态 LM 有所改善（或 MDL 缩字合并），
        // 标记 `long_exact_rival = true` 交由 ExactAnchor 控顶并送入 8×448 神经语言模型统一终审。
        let steps_solid = cand.steps.iter().all(|s| {
            let wc = s.word.chars().count();
            s.freq >= if wc >= 4 {
                50
            } else if wc == 3 {
                300
            } else {
                2_000
            } || top.steps.iter().any(|ts| ts.word == s.word)
        });
        let neural_rival_gain = !strong_gain
            && cfg.enable_neural_rerank
            && n >= 10
            && top_chars >= 5
            && !cand.steps.is_empty()
            && cand.steps.len() <= top.steps.len()
            && steps_solid
            && ((cand_chars == top_chars
                && cand.evidence.lm_score > top.evidence.lm_score + 0.5
                && cand.intrinsic_score() > top_score - 8.0)
                || (cand_chars + 1 == top_chars
                    && cand.evidence.lm_score > top.evidence.lm_score + 0.5
                    && cand.intrinsic_score() > top_score - 10.5));
        if strong_gain || neural_rival_gain {
            if cfg.enable_neural_rerank && n >= 10 && top_chars >= 5 {
                cand.evidence.long_exact_rival = true;
            }
            if let Some(ex) = recovered.iter_mut().find(|(k, _)| *k == kind) {
                if cand.intrinsic_score() > ex.1.intrinsic_score() {
                    ex.1 = cand;
                }
            } else {
                recovered.push((kind, cand));
            }
        }
    }

    recovered.sort_by(|a, b| {
        b.1.intrinsic_score()
            .partial_cmp(&a.1.intrinsic_score())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    recovered.truncate(2);

    let mut best_insert_pos: Option<(usize, f64)> = None;
    for (_, rec) in recovered {
        let rec_score = rec.intrinsic_score();
        let insert_pos = candidates
            .iter()
            .position(|c| c.intrinsic_score() < rec_score)
            .unwrap_or(candidates.len());
        candidates.insert(insert_pos, rec);
        if best_insert_pos.is_none() {
            best_insert_pos = Some((insert_pos, rec_score));
        }
    }
    if let Some((0, rec_score)) = best_insert_pos {
        // 若纠错整句以压倒性优势（>20 分）胜过原多步死拼（如 zaaiyouxizhong 的「在游戏中」vs「杂癌游戏中」），
        // 清退同全长且极度低分的死拼残渣，避免污染首屏。
        if rec_score > top_score + 20.0 {
            candidates.retain(|c| {
                !c.is_full_coverage(n)
                    || c.evidence.edits.total_typos() > 0
                    || c.steps.len() <= 1
                    || c.evidence.personal_delta > 0.0
                    || c.intrinsic_score() >= rec_score - 20.0
            });
        }
    }
}

