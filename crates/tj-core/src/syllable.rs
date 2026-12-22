use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// 标准汉语拼音音节 ID（0..SYLLABLES.len()），u16 紧凑存储
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SyllableId(pub u16);

impl SyllableId {
    pub const INVALID: Self = Self(u16::MAX);

    #[inline]
    pub fn as_usize(self) -> usize {
        self.0 as usize
    }

    #[inline]
    pub fn as_str(self) -> &'static str {
        SYLLABLES.get(self.0 as usize).copied().unwrap_or("")
    }
}

/// 416 个标准汉语拼音合法音节（按字典序排列，支持二分查找与稳定 ID）
/// 包含 lv/nv/lve/nve/jve/qve/xve/yve 键盘输入规范形式，以及常见口语音节 lo/yo/hm/hng/ng/m/n
pub const SYLLABLES: &[&str] = &[
    "a", "ai", "an", "ang", "ao",
    "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi", "bian", "biang", "biao", "bie", "bin", "bing", "bo", "bu",
    "ca", "cai", "can", "cang", "cao", "ce", "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong", "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou", "cu", "cuan", "cui", "cun", "cuo",
    "da", "dai", "dan", "dang", "dao", "de", "dei", "den", "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui", "dun", "duo",
    "e", "ei", "en", "eng", "er",
    "fa", "fan", "fang", "fei", "fen", "feng", "fiao", "fo", "fou", "fu",
    "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong", "gou", "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo",
    "ha", "hai", "han", "hang", "hao", "he", "hei", "hen", "heng", "hm", "hng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui", "hun", "huo",
    "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju", "juan", "jue", "jun", "jve",
    "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong", "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo",
    "la", "lai", "lan", "lang", "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu", "lo", "long", "lou", "lu", "luan", "lue", "lun", "luo", "lv", "lve",
    "m", "ma", "mai", "man", "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu", "mo", "mou", "mu",
    "n", "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ng", "ni", "nian", "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nue", "nun", "nuo", "nv", "nve",
    "o", "ou",
    "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian", "piao", "pie", "pin", "ping", "po", "pou", "pu",
    "qi", "qia", "qian", "qiang", "qiao", "qie", "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun", "qve",
    "ran", "rang", "rao", "re", "ren", "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo",
    "sa", "sai", "san", "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei", "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun", "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo",
    "ta", "tai", "tan", "tang", "tao", "te", "tei", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan", "tui", "tun", "tuo",
    "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu",
    "xi", "xia", "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun", "xve",
    "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan", "yue", "yun", "yve",
    "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai", "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua", "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui", "zun", "zuo",
];

/// 标准 23 个声母（含整体声母 zh/ch/sh 与零声母前导 y/w）
pub const INITIALS: &[&str] = &[
    "zh", "ch", "sh", "b", "p", "m", "f", "d", "t", "n", "l", "g", "k", "h", "j", "q", "x", "r",
    "z", "c", "s", "y", "w",
];

/// 单字母非合法完整音节的声母集合（不包括 a/e/o，用于区分声母简拼）
pub fn is_consonant_initial(ch: u8) -> bool {
    matches!(
        ch,
        b'b' | b'c' | b'd' | b'f' | b'g' | b'h' | b'j' | b'k' | b'l' | b'm' | b'n' | b'p' | b'q'
            | b'r' | b's' | b't' | b'w' | b'x' | b'y' | b'z'
    )
}

/// 将键盘别名音节规范化为词典标准音节（如 jve->jue, lve->lue, nve->nue）
/// 注意：lv / nv 保留原样，因为现代汉语拼音词典普遍用 lv/nv 表示 lü/nü
#[inline]
pub fn canonicalize_syllable(syl: &str) -> &str {
    match syl {
        "jve" => "jue",
        "qve" => "que",
        "xve" => "xue",
        "yve" => "yue",
        "lve" => "lue",
        "nve" => "nue",
        _ => syl,
    }
}

/// 拆分音节为 (声母, 韵母)
pub fn split_initial_final(syl: &str) -> (&str, &str) {
    if syl.starts_with("zh") || syl.starts_with("ch") || syl.starts_with("sh") {
        (&syl[..2], &syl[2..])
    } else if let Some(&first) = syl.as_bytes().first() {
        if is_consonant_initial(first) && syl.len() > 1 {
            (&syl[..1], &syl[1..])
        } else {
            ("", syl)
        }
    } else {
        ("", "")
    }
}

pub struct SyllableTable {
    exact_map: FxHashMap<&'static str, SyllableId>,
    prefix_map: FxHashMap<String, Vec<SyllableId>>,
    valid_prefixes: FxHashSet<String>,
    /// 合法声母（不含纯单字母 m/n，以免误把 m/n 当整音节压过简拼）
    non_interjection_exact: FxHashSet<&'static str>,
}

impl SyllableTable {
    pub fn global() -> &'static Self {
        static TABLE: OnceLock<SyllableTable> = OnceLock::new();
        TABLE.get_or_init(Self::build)
    }

    fn build() -> Self {
        let mut exact_map = FxHashMap::default();
        let mut prefix_map: FxHashMap<String, Vec<SyllableId>> = FxHashMap::default();
        let mut valid_prefixes = FxHashSet::default();
        let mut non_interjection_exact = FxHashSet::default();

        for (idx, &syl) in SYLLABLES.iter().enumerate() {
            let id = SyllableId(idx as u16);
            exact_map.insert(syl, id);
            // m/n/ng/hm/hng 是极少单独出现的叹词音节，在连打切分中不应轻易压过正常声母简拼
            if !matches!(syl, "m" | "n" | "ng" | "hm" | "hng") {
                non_interjection_exact.insert(syl);
            }
            for len in 1..=syl.len() {
                let p = &syl[..len];
                valid_prefixes.insert(p.to_string());
                // 只把非完整音节或严格前缀加入前缀补全表，避免过多膨胀
                if len < syl.len() {
                    prefix_map.entry(p.to_string()).or_default().push(id);
                }
            }
        }

        Self {
            exact_map,
            prefix_map,
            valid_prefixes,
            non_interjection_exact,
        }
    }

    #[inline]
    pub fn lookup(&self, s: &str) -> Option<SyllableId> {
        self.exact_map.get(s).copied()
    }

    #[inline]
    pub fn is_normal_syllable(&self, s: &str) -> bool {
        self.non_interjection_exact.contains(s)
    }

    #[inline]
    pub fn is_valid_prefix(&self, s: &str) -> bool {
        self.valid_prefixes.contains(s)
    }

    /// 返回以 `prefix` 为严格前缀的所有完整音节（用于尾部未输完补全，如 `beijin` 尾部的 `jin`->`jing` 或 `naixind` 的 `d`->`de`）
    #[inline]
    pub fn completions_for_prefix(&self, prefix: &str) -> &[SyllableId] {
        self.prefix_map
            .get(prefix)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// 给定一个无分隔拼音串，返回其最少段数的标准音节切分（用于提取精确首字母简拼和可视化）
    pub fn segment_min_syllables<'a>(&self, pinyin: &'a str) -> Option<Vec<&'a str>> {
        let n = pinyin.len();
        if n == 0 {
            return Some(Vec::new());
        }
        // dp[i] = (min_segments, prev_pos)
        let mut dp: Vec<(usize, usize)> = vec![(usize::MAX, 0); n + 1];
        dp[0] = (0, 0);
        for i in 0..n {
            if dp[i].0 == usize::MAX {
                continue;
            }
            let max_end = (i + 6).min(n);
            for end in (i + 1)..=max_end {
                let piece = &pinyin[i..end];
                if self.is_normal_syllable(piece) {
                    let cand = dp[i].0 + 1;
                    // 段数更少优先；段数相同时优先更长的当前段（偏向常规切分如 xian 而非 xi'an）
                    if cand < dp[end].0 || (cand == dp[end].0 && i < dp[end].1) {
                        dp[end] = (cand, i);
                    }
                }
            }
        }
        if dp[n].0 == usize::MAX {
            return None;
        }
        let mut res = Vec::with_capacity(dp[n].0);
        let mut cur = n;
        while cur > 0 {
            let prev = dp[cur].1;
            res.push(&pinyin[prev..cur]);
            cur = prev;
        }
        res.reverse();
        Some(res)
    }

    /// 提取拼音串的简拼首字母（支持带撇号或无撇号拼音）
    pub fn initials_of(&self, pinyin: &str) -> String {
        if pinyin.contains('\'') {
            return pinyin
                .split('\'')
                .filter_map(|s| s.as_bytes().first().copied())
                .map(|b| b as char)
                .collect();
        }
        if let Some(segs) = self.segment_min_syllables(pinyin) {
            return segs
                .into_iter()
                .filter_map(|s| s.as_bytes().first().copied())
                .map(|b| b as char)
                .collect();
        }
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_syllable_table_sorted_and_unique() {
        for w in SYLLABLES.windows(2) {
            assert!(w[0] < w[1], "SYLLABLES not strictly sorted: {} >= {}", w[0], w[1]);
        }
        let tbl = SyllableTable::global();
        assert!(tbl.lookup("zhong").is_some());
        assert!(tbl.lookup("biang").is_some());
        assert!(tbl.lookup("lv").is_some());
        assert!(tbl.lookup("xyz").is_none());
    }

    #[test]
    fn test_segment_and_initials() {
        let tbl = SyllableTable::global();
        assert_eq!(
            tbl.segment_min_syllables("zhongguo"),
            Some(vec!["zhong", "guo"])
        );
        assert_eq!(tbl.initials_of("beijingtianqi"), "bjtq");
        assert_eq!(tbl.initials_of("xi'an"), "xa");
    }
}
