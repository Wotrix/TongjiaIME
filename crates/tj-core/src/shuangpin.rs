//! 主流双拼方案（小鹤双拼 / 自然码双拼 / 微软双拼）实时展开为标准全拼
//! 同时精确维护「全拼字节偏移 -> 原始双拼字节偏移」映射，保证逐段定稿、退格与用户学习零误差。

use crate::config::ShuangpinScheme;
use crate::syllable::SyllableTable;

#[derive(Debug, Clone)]
pub struct ShuangpinExpanded {
    /// 展开后的带撇号标准全拼串（直接喂给全拼解码器）
    pub full_pinyin: String,
    /// clean 全拼串（不含撇号）中每个字节边界对应的原始双拼串字节位置（长度 = clean_full.len() + 1）
    pub clean_to_raw: Vec<usize>,
    /// 原始双拼串长度
    pub raw_len: usize,
}

impl ShuangpinExpanded {
    /// 把解码器产出的 clean 全拼坐标 `[start, end]` 精确映射回原始双拼输入坐标
    #[inline]
    pub fn map_clean_pos(&self, clean_pos: usize) -> usize {
        if clean_pos >= self.clean_to_raw.len() {
            self.raw_len
        } else {
            self.clean_to_raw[clean_pos]
        }
    }
}

/// 将双拼按键串展开为标准全拼串。
/// - `ShuangpinScheme::Full` 或包含非纯小写字母/以 `u`/`v` 开头且不构成合法双拼时返回 `None`（走原生全拼/U/V模式）。
pub fn expand_shuangpin(scheme: ShuangpinScheme, raw: &str) -> Option<ShuangpinExpanded> {
    if !(scheme.is_shuangpin() || scheme.is_yinxing()) || raw.is_empty() {
        return None;
    }
    let is_valid_sp_byte = |b: u8| {
        b.is_ascii_lowercase() || (scheme == ShuangpinScheme::Microsoft && b == b';')
    };
    if !raw.bytes().all(is_valid_sp_byte) {
        return None;
    }
    let bytes = raw.as_bytes();
    let n = bytes.len();
    let syl_tbl = SyllableTable::global();

    let mut full = String::with_capacity(n * 3);
    let mut clean_to_raw: Vec<usize> = Vec::with_capacity(n * 3 + 1);
    clean_to_raw.push(0);

    let mut i = 0usize;
    let mut any_valid_pair = false;

    while i < n {
        if i + 1 < n {
            let c1 = bytes[i] as char;
            let c2 = bytes[i + 1] as char;
            if let Some(syl) = decode_pair(scheme, c1, c2, syl_tbl) {
                if !full.is_empty() {
                    full.push('\'');
                }
                full.push_str(&syl);
                let slen = syl.len();
                for k in 1..=slen {
                    let mapped = if k == slen { i + 2 } else { i + 1 };
                    clean_to_raw.push(mapped);
                }
                any_valid_pair = true;
                i += 2;
                continue;
            } else {
                // 该双键不是合法双拼组合（例如用户实际在打英文词如 openai / rust）：放弃双拼展开，回退正常中英混输！
                return None;
            }
        } else {
            // 末尾单个未完成声母键或零声母引导键（如刚敲完前两字又按第 3 字声母，或单按 a/e/o）
            let c1 = bytes[i] as char;
            let init = map_initial(scheme, c1);
            let piece = if !init.is_empty() {
                init
            } else if let Some(zero) = zero_initial_single_key(scheme, c1) {
                zero
            } else {
                return None;
            };
            if !full.is_empty() {
                full.push('\'');
            }
            full.push_str(piece);
            for _ in 0..piece.len() {
                clean_to_raw.push(i + 1);
            }
            i += 1;
        }
    }

    if n >= 2 && !any_valid_pair {
        return None;
    }

    Some(ShuangpinExpanded {
        full_pinyin: full,
        clean_to_raw,
        raw_len: n,
    })
}

/// 在双拼模式下，尝试将输入按「英文前/后缀 + 完整偶数双拼汉字音节」展开为标准全拼混合键，
/// 用于完整编码精准命中内置中英混合词（如小鹤 bvj->bzhan B站、xgl->xguang X光、upj->upan U盘、
/// bic->bchao B超、clo->cluo C罗、txu->txu T恤、dav->dav 大V、cyuyj->cyuyan C语言）。
/// 严格要求至少 3 字母且汉字部分全部由完整偶数双拼对组成，绝不误匹配 2 字母首字母输入！
pub fn expand_shuangpin_mixed_keys(scheme: ShuangpinScheme, raw: &str) -> Vec<String> {
    if !(scheme.is_shuangpin() || scheme.is_yinxing()) || raw.len() < 3 || raw.len() > 16 {
        return Vec::new();
    }
    let is_valid_sp_byte = |b: u8| {
        b.is_ascii_lowercase() || (scheme == ShuangpinScheme::Microsoft && b == b';')
    };
    if !raw.bytes().all(is_valid_sp_byte) {
        return Vec::new();
    }
    let bytes = raw.as_bytes();
    let n = bytes.len();
    let syl_tbl = SyllableTable::global();
    let mut out: Vec<String> = Vec::new();

    let decode_even_pairs = |slice: &[u8]| -> Option<String> {
        if slice.is_empty() || slice.len() % 2 != 0 {
            return None;
        }
        let mut s = String::with_capacity(slice.len() * 3);
        let mut i = 0usize;
        while i < slice.len() {
            let syl = decode_pair(scheme, slice[i] as char, slice[i + 1] as char, syl_tbl)?;
            s.push_str(&syl);
            i += 2;
        }
        Some(s)
    };

    // 模式 A：1~3 字母英文前缀 + 后续完整双拼对（如 bvj->bzhan、xgl->xguang、upj->upan、bic->bchao、clo->cluo、qqqy->qqqun）
    for prefix_len in 1..=3usize {
        if n > prefix_len && (n - prefix_len) % 2 == 0 {
            if let Some(tail_py) = decode_even_pairs(&bytes[prefix_len..]) {
                let mut key = String::with_capacity(prefix_len + tail_py.len());
                key.push_str(&raw[..prefix_len]);
                key.push_str(&tail_py);
                if !out.contains(&key) {
                    out.push(key);
                }
            }
        }
    }

    // 模式 B：前面完整双拼对 + 1~2 字母英文后缀（如 dav->dav 大V）
    for suffix_len in 1..=2usize {
        if n > suffix_len && (n - suffix_len) % 2 == 0 {
            if let Some(head_py) = decode_even_pairs(&bytes[..n - suffix_len]) {
                let mut key = String::with_capacity(head_py.len() + suffix_len);
                key.push_str(&head_py);
                key.push_str(&raw[n - suffix_len..]);
                if !out.contains(&key) {
                    out.push(key);
                }
            }
        }
    }

    out
}

#[inline]
fn map_initial(scheme: ShuangpinScheme, c: char) -> &'static str {
    match (scheme, c) {
        // 小鹤 / 小鹤音形 / 自然码 / 微软：u=sh, i=ch, v=zh
        (
            ShuangpinScheme::Xiaohe
            | ShuangpinScheme::XiaoheYinXing
            | ShuangpinScheme::Ziranma
            | ShuangpinScheme::Microsoft,
            'u',
        ) => "sh",
        (
            ShuangpinScheme::Xiaohe
            | ShuangpinScheme::XiaoheYinXing
            | ShuangpinScheme::Ziranma
            | ShuangpinScheme::Microsoft,
            'i',
        ) => "ch",
        (
            ShuangpinScheme::Xiaohe
            | ShuangpinScheme::XiaoheYinXing
            | ShuangpinScheme::Ziranma
            | ShuangpinScheme::Microsoft,
            'v',
        ) => "zh",
        // 首道双拼：v=zh, i=ch, e=sh
        (ShuangpinScheme::Shoudao, 'v') => "zh",
        (ShuangpinScheme::Shoudao, 'i') => "ch",
        (ShuangpinScheme::Shoudao, 'e') => "sh",
        // 智能ABC双拼：a=zh, e=ch, v=sh
        (ShuangpinScheme::ZhinengABC, 'a') => "zh",
        (ShuangpinScheme::ZhinengABC, 'e') => "ch",
        (ShuangpinScheme::ZhinengABC, 'v') => "sh",
        // 拼音加加双拼：v=zh, u=ch, i=sh
        (ShuangpinScheme::PinyinJiajia, 'v') => "zh",
        (ShuangpinScheme::PinyinJiajia, 'u') => "ch",
        (ShuangpinScheme::PinyinJiajia, 'i') => "sh",
        // 公共单声母键
        (_, 'b') => "b",
        (_, 'p') => "p",
        (_, 'm') => "m",
        (_, 'f') => "f",
        (_, 'd') => "d",
        (_, 't') => "t",
        (_, 'n') => "n",
        (_, 'l') => "l",
        (_, 'g') => "g",
        (_, 'k') => "k",
        (_, 'h') => "h",
        (_, 'j') => "j",
        (_, 'q') => "q",
        (_, 'x') => "x",
        (_, 'r') => "r",
        (_, 'z') => "z",
        (_, 'c') => "c",
        (_, 's') => "s",
        (_, 'y') => "y",
        (_, 'w') => "w",
        _ => "",
    }
}

/// 零声母单键引导展示：当仅敲下零声母首键（或句尾奇数位）时保留合法前缀，避免候选窗空白或尾键被吞。
#[inline]
fn zero_initial_single_key(scheme: ShuangpinScheme, c: char) -> Option<&'static str> {
    match (scheme, c) {
        (
            ShuangpinScheme::Xiaohe
            | ShuangpinScheme::XiaoheYinXing
            | ShuangpinScheme::Ziranma
            | ShuangpinScheme::PinyinJiajia,
            'a',
        ) => Some("a"),
        (
            ShuangpinScheme::Xiaohe
            | ShuangpinScheme::XiaoheYinXing
            | ShuangpinScheme::Ziranma
            | ShuangpinScheme::PinyinJiajia,
            'e',
        ) => Some("e"),
        (
            ShuangpinScheme::Xiaohe
            | ShuangpinScheme::XiaoheYinXing
            | ShuangpinScheme::Ziranma
            | ShuangpinScheme::PinyinJiajia
            | ShuangpinScheme::Microsoft
            | ShuangpinScheme::ZhinengABC,
            'o',
        ) => Some("o"),
        (ShuangpinScheme::Shoudao, 'a') => Some("a"),
        (ShuangpinScheme::Shoudao, 'o') => Some("o"),
        (ShuangpinScheme::Shoudao, 'u') => Some("e"),
        (ShuangpinScheme::Microsoft, 'a') => Some("a"),
        (ShuangpinScheme::Microsoft, 'e') => Some("e"),
        _ => None,
    }
}

fn zero_initial_pair(scheme: ShuangpinScheme, c1: char, c2: char) -> Option<&'static str> {
    match scheme {
        ShuangpinScheme::Full
        | ShuangpinScheme::Wubi86
        | ShuangpinScheme::Wubi98
        | ShuangpinScheme::Wubi06
        | ShuangpinScheme::Cangjie3
        | ShuangpinScheme::Cangjie5
        | ShuangpinScheme::Cangjie6 => None,
        ShuangpinScheme::Xiaohe | ShuangpinScheme::XiaoheYinXing | ShuangpinScheme::Ziranma => {
            match (c1, c2) {
            ('a', 'a') => Some("a"),
            ('a', 'i') => Some("ai"),
            ('a', 'n') => Some("an"),
            ('a', 'h') => Some("ang"),
            ('a', 'o') => Some("ao"),
            ('e', 'e') => Some("e"),
            ('e', 'i') => Some("ei"),
            ('e', 'n') => Some("en"),
            ('e', 'g') => Some("eng"),
            ('e', 'r') => Some("er"),
            ('o', 'o') => Some("o"),
            ('o', 'u') => Some("ou"),
                _ => None,
            }
        }
        ShuangpinScheme::Microsoft => match (c1, c2) {
            ('o', 'a') => Some("a"),
            ('o', 'l') => Some("ai"),
            ('o', 'j') => Some("an"),
            ('o', 'h') => Some("ang"),
            ('o', 'k') => Some("ao"),
            ('o', 'e') => Some("e"),
            ('o', 'z') => Some("ei"),
            ('o', 'f') => Some("en"),
            ('o', 'g') => Some("eng"),
            ('o', 'r') => Some("er"),
            ('o', 'o') => Some("o"),
            ('o', 'b') => Some("ou"),
            _ => None,
        },
        // 首道双拼：兼容 o 引导与 u 引导及标准 a/o 零声母（e 键用作 sh 声母，不抢占 sh+韵母）
        ShuangpinScheme::Shoudao => match (c1, c2) {
            ('a', 'a') | ('o', 'a') | ('u', 'a') => Some("a"),
            ('a', 'i') | ('o', 'l') | ('u', 'l') => Some("ai"),
            ('a', 'n') | ('o', 'k') | ('u', 'k') => Some("an"),
            ('a', 'h') | ('o', 'j') | ('u', 'j') => Some("ang"),
            ('a', 'o') | ('o', 'd') | ('u', 'd') => Some("ao"),
            ('o', 'e') | ('u', 'e') => Some("e"),
            ('o', 'm') | ('u', 'm') => Some("ei"),
            ('o', 'y') | ('u', 'y') => Some("en"),
            ('o', 'f') | ('u', 'f') => Some("eng"),
            ('o', 'r') | ('u', 'r') => Some("er"),
            ('o', 'o') | ('u', 'o') => Some("o"),
            ('o', 'u') | ('o', 's') | ('u', 's') => Some("ou"),
            _ => None,
        },
        // 智能ABC双拼：固定 o 作为零声母引导（a=zh, e=ch 不冲突）
        ShuangpinScheme::ZhinengABC => match (c1, c2) {
            ('o', 'a') => Some("a"),
            ('o', 'l') => Some("ai"),
            ('o', 'j') => Some("an"),
            ('o', 'h') => Some("ang"),
            ('o', 'k') => Some("ao"),
            ('o', 'e') => Some("e"),
            ('o', 'q') => Some("ei"),
            ('o', 'f') => Some("en"),
            ('o', 'g') => Some("eng"),
            ('o', 'r') => Some("er"),
            ('o', 'o') => Some("o"),
            ('o', 'b') => Some("ou"),
            _ => None,
        },
        // 拼音加加双拼：韵母首字母 + 韵母键（同时兼容直拼 ai/an/ao/ei/en/ou）
        ShuangpinScheme::PinyinJiajia => match (c1, c2) {
            ('a', 'a') => Some("a"),
            ('a', 's') | ('a', 'i') => Some("ai"),
            ('a', 'f') | ('a', 'n') => Some("an"),
            ('a', 'g') | ('a', 'h') => Some("ang"),
            ('a', 'd') | ('a', 'o') => Some("ao"),
            ('e', 'e') => Some("e"),
            ('e', 'w') | ('e', 'i') => Some("ei"),
            ('e', 'r') | ('e', 'n') => Some("en"),
            ('e', 't') | ('e', 'g') => Some("eng"),
            ('e', 'q') => Some("er"),
            ('o', 'o') => Some("o"),
            ('o', 'p') | ('o', 'u') => Some("ou"),
            _ => None,
        },
    }
}

fn finals_for_key(scheme: ShuangpinScheme, k: char) -> &'static [&'static str] {
    match scheme {
        ShuangpinScheme::Full
        | ShuangpinScheme::Wubi86
        | ShuangpinScheme::Wubi98
        | ShuangpinScheme::Wubi06
        | ShuangpinScheme::Cangjie3
        | ShuangpinScheme::Cangjie5
        | ShuangpinScheme::Cangjie6 => &[],
        ShuangpinScheme::Xiaohe | ShuangpinScheme::XiaoheYinXing => match k {
            'q' => &["iu"],
            'w' => &["ei"],
            'e' => &["e"],
            'r' => &["uan"],
            't' => &["ue", "ve"],
            'y' => &["un"],
            'u' => &["u"],
            'i' => &["i"],
            'o' => &["uo", "o"],
            'p' => &["ie"],
            'a' => &["a"],
            's' => &["iong", "ong"],
            'd' => &["ai"],
            'f' => &["en"],
            'g' => &["eng"],
            'h' => &["ang"],
            'j' => &["an"],
            'k' => &["ing", "uai"],
            'l' => &["iang", "uang"],
            'z' => &["ou"],
            'x' => &["ia", "ua"],
            'c' => &["ao"],
            'v' => &["ui", "v"],
            'b' => &["in"],
            'n' => &["iao"],
            'm' => &["ian"],
            _ => &[],
        },
        ShuangpinScheme::Ziranma => match k {
            'q' => &["iu"],
            'w' => &["ia", "ua"],
            'e' => &["e"],
            'r' => &["uan", "er"],
            't' => &["ue", "ve"],
            'y' => &["ing", "uai"],
            'u' => &["u"],
            'i' => &["i"],
            'o' => &["uo", "o"],
            'p' => &["un"],
            'a' => &["a"],
            's' => &["iong", "ong"],
            'd' => &["iang", "uang"],
            'f' => &["en"],
            'g' => &["eng"],
            'h' => &["ang"],
            'j' => &["an"],
            'k' => &["ao"],
            'l' => &["ai"],
            'z' => &["ei"],
            'x' => &["ie"],
            'c' => &["iao"],
            'v' => &["ui", "v"],
            'b' => &["ou"],
            'n' => &["in"],
            'm' => &["ian"],
            ';' => &["ing"],
            _ => &[],
        },
        ShuangpinScheme::Microsoft => match k {
            'q' => &["iu"],
            'w' => &["ia", "ua"],
            'e' => &["e"],
            'r' => &["uan", "er"],
            't' => &["ue", "ve"],
            'y' => &["uai", "v"],
            'u' => &["u"],
            'i' => &["i"],
            'o' => &["uo", "o"],
            'p' => &["un"],
            'a' => &["a"],
            's' => &["iong", "ong"],
            'd' => &["iang", "uang"],
            'f' => &["en"],
            'g' => &["eng"],
            'h' => &["ang"],
            'j' => &["an"],
            'k' => &["ao"],
            'l' => &["ai"],
            'z' => &["ei"],
            'x' => &["ie"],
            'c' => &["iao"],
            'v' => &["ui", "ve", "ue"],
            'b' => &["ou"],
            'n' => &["in"],
            'm' => &["ian"],
            ';' => &["ing"],
            _ => &[],
        },
        ShuangpinScheme::Shoudao => match k {
            'q' => &["iu"],
            'w' => &["ia", "ua"],
            'e' => &["e"],
            'r' => &["ie"],
            't' => &["uan"],
            'y' => &["en"],
            'u' => &["u"],
            'i' => &["i"],
            'o' => &["uo", "o"],
            'p' => &["iao"],
            'a' => &["a"],
            's' => &["ou"],
            'd' => &["ao"],
            'f' => &["eng"],
            'g' => &["ing", "uai"],
            'h' => &["iong", "ong"],
            'j' => &["ang"],
            'k' => &["an"],
            'l' => &["ai"],
            'z' => &["un"],
            'x' => &["iang", "uang"],
            'c' => &["in"],
            'v' => &["ui", "v"],
            'b' => &["ue", "ve"],
            'n' => &["ian"],
            'm' => &["ei"],
            _ => &[],
        },
        ShuangpinScheme::ZhinengABC => match k {
            'q' => &["ei"],
            'w' => &["ian"],
            'e' => &["e"],
            'r' => &["iu", "er"],
            't' => &["iang", "uang"],
            'y' => &["ing"],
            'u' => &["u"],
            'i' => &["i"],
            'o' => &["uo", "o"],
            'p' => &["uan"],
            'a' => &["a"],
            's' => &["iong", "ong"],
            'd' => &["ia", "ua"],
            'f' => &["en"],
            'g' => &["eng"],
            'h' => &["ang"],
            'j' => &["an"],
            'k' => &["ao"],
            'l' => &["ai"],
            'z' => &["iao"],
            'x' => &["ie"],
            'c' => &["in", "uai"],
            'v' => &["v", "ve", "ue", "ui"],
            'b' => &["ou"],
            'n' => &["un"],
            'm' => &["ui", "ue", "ve"],
            _ => &[],
        },
        ShuangpinScheme::PinyinJiajia => match k {
            'q' => &["ing", "er", "iu"],
            'w' => &["ei"],
            'e' => &["e"],
            'r' => &["en"],
            't' => &["eng"],
            'y' => &["iong", "ong"],
            'u' => &["u"],
            'i' => &["i"],
            'o' => &["uo", "o"],
            'p' => &["ou"],
            'a' => &["a"],
            's' => &["ai"],
            'd' => &["ao"],
            'f' => &["an"],
            'g' => &["ang"],
            'h' => &["iang", "uang"],
            'j' => &["ian"],
            'k' => &["iao"],
            'l' => &["in"],
            'z' => &["un"],
            'x' => &["uai", "ue", "ve"],
            'c' => &["uan"],
            'v' => &["ui", "v"],
            'b' => &["ia", "ua"],
            'n' => &["iu"],
            'm' => &["ie"],
            _ => &[],
        },
    }
}

fn decode_pair(
    scheme: ShuangpinScheme,
    c1: char,
    c2: char,
    syl_tbl: &SyllableTable,
) -> Option<String> {
    if let Some(z) = zero_initial_pair(scheme, c1, c2) {
        return Some(z.to_string());
    }
    let init = map_initial(scheme, c1);
    if init.is_empty() {
        return None;
    }
    for &fin in finals_for_key(scheme, c2) {
        // j/q/x/y 后接 ü 规范写为 u（如 jue / qu / xu / yue）；n/l 后保留 v/ve（lv / nv / lve / nve）
        let normalized_fin = if matches!(init, "j" | "q" | "x" | "y") {
            match fin {
                "v" => "u",
                "ve" => "ue",
                other => other,
            }
        } else if matches!(init, "n" | "l") && fin == "ue" {
            "ve"
        } else {
            fin
        };
        let cand = format!("{init}{normalized_fin}");
        if syl_tbl.is_normal_syllable(&cand) {
            return Some(cand);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_xiaohe_shuangpin_expansion() {
        // 小鹤: nihc -> ni'hao, vsgorf -> zhong'guo'ren, xnhe -> xiao'he
        let nihao = expand_shuangpin(ShuangpinScheme::Xiaohe, "nihc").unwrap();
        assert_eq!(nihao.full_pinyin, "ni'hao");
        assert_eq!(nihao.map_clean_pos(2), 2);
        assert_eq!(nihao.map_clean_pos(5), 4);

        let zgr = expand_shuangpin(ShuangpinScheme::Xiaohe, "vsgorf").unwrap();
        assert_eq!(zgr.full_pinyin, "zhong'guo'ren");

        let xiaohe = expand_shuangpin(ShuangpinScheme::Xiaohe, "xnhe").unwrap();
        assert_eq!(xiaohe.full_pinyin, "xiao'he");

        let an = expand_shuangpin(ShuangpinScheme::Xiaohe, "an").unwrap();
        assert_eq!(an.full_pinyin, "an");

        // 微软双拼: nihk -> ni'hao, oj -> an, bzj; -> bei'jing, m;tm -> ming'tian
        let ms_nihao = expand_shuangpin(ShuangpinScheme::Microsoft, "nihk").unwrap();
        assert_eq!(ms_nihao.full_pinyin, "ni'hao");
        let ms_an = expand_shuangpin(ShuangpinScheme::Microsoft, "oj").unwrap();
        assert_eq!(ms_an.full_pinyin, "an");
        let ms_bj = expand_shuangpin(ShuangpinScheme::Microsoft, "bzj;").unwrap();
        assert_eq!(ms_bj.full_pinyin, "bei'jing");
        let ms_mt = expand_shuangpin(ShuangpinScheme::Microsoft, "m;tm").unwrap();
        assert_eq!(ms_mt.full_pinyin, "ming'tian");

        // 双拼零声母单键/句尾不吞字
        let xh_a = expand_shuangpin(ShuangpinScheme::Xiaohe, "a").unwrap();
        assert_eq!(xh_a.full_pinyin, "a");
        assert_eq!(xh_a.map_clean_pos(1), 1);
        let xh_tail_a = expand_shuangpin(ShuangpinScheme::Xiaohe, "nihca").unwrap();
        assert_eq!(xh_tail_a.full_pinyin, "ni'hao'a");
        assert_eq!(xh_tail_a.map_clean_pos(6), 5);

        // 自然码: nihk -> ni'hao
        let zrm = expand_shuangpin(ShuangpinScheme::Ziranma, "nihk").unwrap();
        assert_eq!(zrm.full_pinyin, "ni'hao");

        // 首道双拼: e=sh, s=ou, d=ao -> esdd -> shou'dao; v=zh, h=ong, g=g, o=uo -> vhgo -> zhong'guo
        let sd = expand_shuangpin(ShuangpinScheme::Shoudao, "esdd").unwrap();
        assert_eq!(sd.full_pinyin, "shou'dao");
        let sd_zg = expand_shuangpin(ShuangpinScheme::Shoudao, "vhgo").unwrap();
        assert_eq!(sd_zg.full_pinyin, "zhong'guo");

        // 智能ABC双拼: a=zh, s=ong, e=ch, f=en, v=sh, u=u -> asefvu -> zhong'chen'shu; oj -> an
        let abc = expand_shuangpin(ShuangpinScheme::ZhinengABC, "asefvu").unwrap();
        assert_eq!(abc.full_pinyin, "zhong'chen'shu");
        let abc_an = expand_shuangpin(ShuangpinScheme::ZhinengABC, "oj").unwrap();
        assert_eq!(abc_an.full_pinyin, "an");

        // 拼音加加双拼: v=zh, y=ong, g=g, o=uo, r=r, r=en -> vygorr -> zhong'guo'ren; nihd -> ni'hao
        let jj = expand_shuangpin(ShuangpinScheme::PinyinJiajia, "vygorr").unwrap();
        assert_eq!(jj.full_pinyin, "zhong'guo'ren");
        let jj_nh = expand_shuangpin(ShuangpinScheme::PinyinJiajia, "nihd").unwrap();
        assert_eq!(jj_nh.full_pinyin, "ni'hao");
    }
}
