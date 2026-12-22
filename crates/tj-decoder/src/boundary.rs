//! 跨词音节边界。每条新词边只分析一次原始按键，每条前文路径只解析一次尾音节。
//! 不可能的组合在查询语言模型之前淘汰。
use super::WordEdge;
use tj_core::{EdgeKind, SyllableTable};

#[derive(Default)]
pub(super) struct Previous<'a> {
    last: &'a str,
    abbrev_len: usize,
}

impl<'a> Previous<'a> {
    pub fn from_edge(edge: Option<&'a WordEdge>) -> Self {
        let Some(edge) = edge else {
            return Self::default();
        };
        let abbreviated = edge.edits.abbrev > 0 || edge.edits.zh_ch_sh_abbrev > 0;
        Self {
            last: edge.pinyin.rsplit('\'').next().unwrap_or_default(),
            abbrev_len: if abbreviated {
                edge.end.saturating_sub(edge.start) as usize
            } else {
                0
            },
        }
    }
}

fn joins(left: &str, right: &str) -> bool {
    let len = left.len() + right.len();
    if left.is_empty() || right.is_empty() || len > 6 {
        return false;
    }
    let mut buf = [0; 6];
    buf[..left.len()].copy_from_slice(left.as_bytes());
    buf[left.len()..len].copy_from_slice(right.as_bytes());
    std::str::from_utf8(&buf[..len]).is_ok_and(|s| SyllableTable::global().is_normal_syllable(s))
}

#[derive(Default)]
pub(super) struct Boundary {
    /// 可与前一词尾音节相连的独立元音或简拼 n/g。
    suffix: Option<&'static str>,
    /// 若前一步为简拼，至少回看几个字母会组成完整音节。0 表示没有冲突。
    abbrev_overlap: u8,
}

impl Boundary {
    pub fn prepare(edge: &WordEdge, input: &str, explicit: bool) -> Self {
        let start = edge.start as usize;
        if start == 0 || explicit || matches!(edge.kind, EdgeKind::English | EdgeKind::Literal) {
            return Self::default();
        }
        let bytes = input.as_bytes();
        let key = bytes[start];
        let is_single_char = edge.word.chars().count() == 1;
        let suffix = match (edge.end - edge.start, edge.clean_pinyin.as_str()) {
            (1, "a") => Some("a"),
            (1, "o") => Some("o"),
            (1, "e") => Some("e"),
            (2, "ao") if is_single_char => Some("ao"),
            (2, "an") if is_single_char => Some("an"),
            (2, "ai") if is_single_char => Some("ai"),
            (2, "ou") if is_single_char => Some("ou"),
            (2, "en") if is_single_char => Some("en"),
            (2, "er") if is_single_char => Some("er"),
            _ if edge.edits.abbrev > 0 && key == b'n' => Some("n"),
            _ if edge.edits.abbrev > 0 && key == b'g' => Some("g"),
            _ => None,
        };
        let abbrev_overlap = match key {
            b'h' if matches!(bytes[start - 1], b'z' | b'c' | b's')
                && bytes.get(start + 1).is_some_and(|b| b"aeiou".contains(b)) =>
            {
                1
            }
            b'a' | b'o' | b'e' => {
                let table = SyllableTable::global();
                let first = edge.pinyin.split('\'').next().unwrap_or_default();
                let vowel = if first.len() <= 4 && table.is_normal_syllable(first) {
                    first
                } else {
                    let rem = &input[start..edge.end as usize];
                    (1..=3.min(rem.len()))
                        .rev()
                        .filter_map(|i| rem.get(..i))
                        .find(|s| table.is_normal_syllable(s))
                        .unwrap_or_default()
                };
                (1..=2.min(start))
                    .find(|&n| input.get(start - n..start).is_some_and(|s| joins(s, vowel)))
                    .unwrap_or(0) as u8
            }
            _ => 0,
        };
        Self {
            suffix,
            abbrev_overlap,
        }
    }

    #[inline]
    pub fn penalty(&self, prev: &Previous<'_>) -> Option<f64> {
        if let Some(suffix) = self.suffix {
            if joins(prev.last, suffix) {
                // 元音拆分可以降权保留，韵尾被改作简拼则拒绝；
                // 双字母零声母单字强拆（如 xi+ao=xiao 拼出「你好西奥」）同样给予显著劈分代价。
                return match suffix {
                    "n" | "g" => None,
                    "a" | "o" | "e" => Some(-18.0),
                    _ => Some(-12.0),
                };
            }
        }
        if self.abbrev_overlap != 0 && prev.abbrev_len >= self.abbrev_overlap as usize {
            return None;
        }
        Some(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::make_word_edge;
    use tj_core::{EditVector, WordFlags};

    fn check(input: &str, prev: &str, tail: &str, kind: EdgeKind, explicit: bool) -> Option<f64> {
        let mut edits = EditVector::default();
        edits.add_kind(kind);
        let edge = make_word_edge(
            prev.len() as u16,
            input.len() as u16,
            "字".into(),
            tail.into(),
            1,
            kind,
            edits,
            0.0,
            WordFlags::COMMON,
        );
        Boundary::prepare(&edge, input, explicit).penalty(&Previous {
            last: prev,
            abbrev_len: prev.len(),
        })
    }

    #[test]
    fn explicit_breaks_take_priority_over_implicit_syllables() {
        assert_eq!(check("huo", "hu", "o", EdgeKind::Exact, false), Some(-18.0));
        assert_eq!(check("xiao", "xi", "ao", EdgeKind::Exact, false), Some(-12.0));
        assert_eq!(check("xiao", "xi", "ao", EdgeKind::Exact, true), Some(0.0));
        assert_eq!(check("dan", "da", "n", EdgeKind::Abbrev, false), None);
        assert_eq!(check("shan", "s", "han", EdgeKind::Exact, false), None);
        assert_eq!(check("shang", "sh", "ang", EdgeKind::Exact, false), None);
        assert_eq!(check("shan", "s", "han", EdgeKind::Exact, true), Some(0.0));
        assert_eq!(
            check("shang", "sh", "ang", EdgeKind::English, false),
            Some(0.0)
        );
    }
}
