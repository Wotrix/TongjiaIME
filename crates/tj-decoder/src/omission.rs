//! 一处漏键的全拼句。只补两侧都能精确切分的缺口，坐标始终使用原始按键。
use super::{make_word_edge, WordEdge};
use rustc_hash::FxHashMap;
use std::sync::OnceLock;
use tj_core::{EdgeKind, EditVector, SyllableId, SyllableTable, SYLLABLES};
use tj_dict::TjDict;
use tj_lattice::SpellingLattice;
use tj_userdb::UserDb;

pub(super) const MAX_INPUT: usize = 48;
const MAX_ADDED: usize = 24;

pub(super) fn completions(raw: &str) -> &'static [SyllableId] {
    static INDEX: OnceLock<FxHashMap<String, Vec<SyllableId>>> = OnceLock::new();
    let index = INDEX.get_or_init(|| {
        let mut map = FxHashMap::<String, Vec<SyllableId>>::default();
        let table = SyllableTable::global();
        for (i, &syl) in SYLLABLES.iter().enumerate() {
            if syl.len() < 2 || !table.is_normal_syllable(syl) {
                continue;
            }
            for pos in 0..syl.len() {
                if pos > 0 && syl.as_bytes()[pos] == syl.as_bytes()[pos - 1] {
                    continue;
                }
                let mut key = syl.to_owned();
                key.remove(pos);
                map.entry(key).or_default().push(SyllableId(i as u16));
            }
        }
        map
    });
    index.get(raw).map_or(&[], Vec::as_slice)
}

pub(super) fn extend(
    lattice: &SpellingLattice,
    prefix: &[bool],
    dict: &TjDict,
    userdb: &UserDb,
    graph: &mut [Vec<WordEdge>],
) {
    let raw = lattice.input.clean.as_str();
    let n = raw.len();
    let mut suffix = [false; MAX_INPUT + 1];
    suffix[n] = true;
    for i in (0..n).rev() {
        suffix[i] = lattice.edges_from[i]
            .iter()
            .any(|e| e.kind == EdgeKind::Exact && suffix[e.end as usize]);
    }
    // 全拼句中已有常用词连续覆盖的位置优先信任原读音。
    let mut covered = [false; MAX_INPUT];
    let mut whole = [0; MAX_INPUT + 1];
    let mut weak = [false; MAX_INPUT];
    if lattice.has_exact_full_cover {
        // 已经能全拼时，保留常用词和正常音节的边界，只有孤立韵母允许重新分音。
        let Some(parts) = SyllableTable::global().segment_min_syllables(raw) else {
            return;
        };
        let mut offset = 0;
        for (idx, &part) in parts.iter().enumerate() {
            whole[offset] = offset + part.len();
            // 用户连续输入的完整音节（如“诶诶”）不是漏键造成的散音。
            if parts.get(idx + 1) == Some(&part) {
                covered[offset..offset + 2 * part.len()].fill(true);
            }
            if offset != 0
                && offset + part.len() < n
                && matches!(part, "a" | "e" | "o" | "ei" | "ou" | "ang" | "en" | "eng")
            {
                weak[offset..offset + part.len()].fill(true);
            }
            offset += part.len();
        }
        for (i, edges) in graph.iter().enumerate().take(n) {
            if !prefix[i] {
                continue;
            }
            for e in edges {
                if e.kind == EdgeKind::Exact
                    && e.word_chars >= 2
                    && e.freq >= 6000
                    && suffix[e.end as usize]
                {
                    covered[i..e.end as usize].fill(true);
                }
            }
        }
    }
    let edits = EditVector {
        typo_del: 1,
        ..Default::default()
    };
    let mut found = Vec::new();
    let mut key = String::with_capacity(18);
    for start in 0..n {
        if !prefix[start] {
            continue;
        }
        for end in start + 1..=(start + 5).min(n) {
            let weak_vowel = weak[start..end].contains(&true);
            if !suffix[end]
                || covered[start..end].contains(&true)
                || (lattice.has_exact_full_cover
                    && !weak_vowel
                    && (whole[start] != end
                        || end == n
                        || matches!(&raw[start..end], "a" | "ei" | "en" | "an" | "er" | "ai")))
            {
                continue;
            }
            // 只在无法完整切分或出现孤立韵母时放宽词频。正常音节需更强的词典证据。
            let min_freq = if !lattice.has_exact_full_cover || weak_vowel {
                2_000
            } else if start == 0 {
                20_000
            } else {
                80_000
            };
            let fragment = &raw[start..end];
            let options = completions(fragment);
            if options.is_empty() {
                continue;
            }
            // 优先用相邻音节查实词，不单凭缺口的读音猜字。
            for &id in options {
                let syl = id.as_str();
                let mut phrase = |a: usize, b: usize| {
                    if lattice.has_exact_full_cover
                        && !weak_vowel
                        && ((a < start && whole[a] != start) || (b > end && whole[end] != b))
                    {
                        return;
                    }
                    let left = &raw[a..start];
                    let right = &raw[end..b];
                    key.clear();
                    key.push_str(left);
                    key.push_str(syl);
                    key.push_str(right);
                    let Some((base, count)) = dict.phrase_span(&key) else {
                        return;
                    };
                    let parts = [left, syl, right];
                    let parts =
                        &parts[usize::from(left.is_empty())..3 - usize::from(right.is_empty())];
                    for i in base..base + count.min(2) {
                        let Some(h) = dict.phrase_entry_at(i) else {
                            continue;
                        };
                        if h.freq < min_freq
                            || h.syl_count as usize != parts.len()
                            || !dict.word_matches_syllables(h.word, parts)
                            || userdb.is_blocked(&key, h.word)
                            || userdb.is_blocked(&raw[a..b], h.word)
                        {
                            continue;
                        }
                        found.push(make_word_edge(
                            a as u16,
                            b as u16,
                            h.word.to_owned(),
                            parts.join("'"),
                            h.freq,
                            EdgeKind::TypoDel,
                            edits,
                            0.0,
                            h.flags,
                        ));
                    }
                };
                let right = || {
                    lattice
                        .edges_from
                        .get(end)
                        .into_iter()
                        .flatten()
                        .filter(|e| e.kind == EdgeKind::Exact && suffix[e.end as usize])
                        .map(|e| e.end as usize)
                };
                for b in right() {
                    phrase(start, b);
                }
                for a in start.saturating_sub(6)..start {
                    if !prefix[a]
                        || !lattice.edges_from[a]
                            .iter()
                            .any(|e| e.kind == EdgeKind::Exact && e.end as usize == start)
                    {
                        continue;
                    }
                    phrase(a, end);
                    for b in right() {
                        phrase(a, b);
                    }
                }
                if !suffix[start] || (fragment.len() == 1 && !lattice.has_exact_full_cover) {
                    if let Some(h) = dict.lookup_char_at(id, 0) {
                        if h.freq >= 30_000
                            && !userdb.is_blocked(syl, h.word)
                            && !userdb.is_blocked(fragment, h.word)
                        {
                            found.push(make_word_edge(
                                start as u16,
                                end as u16,
                                h.word.to_owned(),
                                syl.to_owned(),
                                h.freq,
                                EdgeKind::TypoDel,
                                edits,
                                1.0,
                                h.flags,
                            ));
                        }
                    }
                }
            }
        }
    }
    found.sort_by_key(|e| std::cmp::Reverse((e.word_chars > 1, e.freq)));
    let mut added = 0;
    for edge in found {
        let edges = &mut graph[edge.start as usize];
        if edges
            .iter()
            .any(|e| e.end == edge.end && e.word == edge.word)
        {
            continue;
        }
        edges.push(edge);
        added += 1;
        if added == MAX_ADDED {
            break;
        }
    }
}
