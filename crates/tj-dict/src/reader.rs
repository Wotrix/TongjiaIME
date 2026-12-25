use crate::builder::{
    DictBuildInput, RawCharItem, RawEnglishItem, RawPhraseItem, RawSymbolItem,
};
use crate::format::*;
use memmap2::Mmap;
use rustc_hash::FxHashMap;
use std::cmp::Ordering;
use std::fs::File;
use std::path::Path;
use std::sync::OnceLock;
use tj_core::{SyllableId, SyllableTable, WordFlags};

#[derive(Debug, Clone, Copy)]
pub struct CharHit<'a> {
    pub word: &'a str,
    pub freq: u32,
    pub flags: WordFlags,
}

#[derive(Debug, Clone, Copy)]
pub struct PhraseHit<'a> {
    pub word: &'a str,
    pub freq: u32,
    pub flags: WordFlags,
    pub syl_count: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct JianpinHit<'a> {
    pub word: &'a str,
    pub pinyin: &'a str,
    pub freq: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct EnglishHit<'a> {
    pub lower: &'a str,
    pub display: &'a str,
    pub freq: u32,
}

#[derive(Debug, Clone)]
pub struct InitialCharEntry {
    pub word: String,
    pub pinyin: &'static str,
    pub freq: u32,
}

const INITIAL_BUCKETS: usize = 29; // 0..26 => 'a'..='z', 26 => "zh", 27 => "ch", 28 => "sh"
const INITIAL_TOP_CAP: usize = 48;

struct InitialCharIndex {
    buckets: [Vec<InitialCharEntry>; INITIAL_BUCKETS],
}

#[inline]
fn initial_bucket_idx(initial: &str) -> Option<usize> {
    let b = initial.as_bytes();
    match b {
        [c] if c.is_ascii_lowercase() => Some((*c - b'a') as usize),
        b"zh" => Some(26),
        b"ch" => Some(27),
        b"sh" => Some(28),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SymbolHit<'a> {
    pub symbol: &'a str,
    pub freq: u32,
}

#[derive(Debug, Clone, Copy, Default)]
struct SectionSlice {
    offset: usize,
    size: usize,
    count: usize,
}

enum Backing {
    Mmap(Mmap),
    Owned(Vec<u8>),
}

impl Backing {
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        match self {
            Backing::Mmap(m) => m.as_ref(),
            Backing::Owned(v) => v.as_slice(),
        }
    }
}

/// 零拷贝只读词典（mmap 映射，毫秒加载，所有查询返回借用切片 &'a str）
pub struct TjDict {
    backing: Backing,
    strings: SectionSlice,
    char_buckets: SectionSlice,
    char_entries: SectionSlice,
    phrase_lut: SectionSlice,
    phrase_keys: SectionSlice,
    phrase_entries: SectionSlice,
    jp_lut: SectionSlice,
    jp_keys: SectionSlice,
    jp_entries: SectionSlice,
    en_lut: SectionSlice,
    en_entries: SectionSlice,
    sym_entries: SectionSlice,
    initial_index: OnceLock<InitialCharIndex>,
    readings: OnceLock<Vec<(char, SyllableId)>>,
    pub total_entries: u64,
}

#[inline]
fn read_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

#[inline]
fn read_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

#[inline]
fn read_u64(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ])
}

impl TjDict {
    /// 通过 mmap 零拷贝打开 `.tjdict` 文件；`verify_crc` 建议仅在离线校验时开启，生产启动跳过 CRC 即可 <1ms 加载
    pub fn open<P: AsRef<Path>>(path: P, verify_crc: bool) -> Result<Self, DictError> {
        let file = File::open(path)?;
        // SAFETY: 词典文件为只读静态编译产物，运行期不被原地修改
        let mmap = unsafe { Mmap::map(&file)? };
        Self::from_backing(Backing::Mmap(mmap), verify_crc)
    }

    pub fn from_bytes(bytes: Vec<u8>, verify_crc: bool) -> Result<Self, DictError> {
        Self::from_backing(Backing::Owned(bytes), verify_crc)
    }

    fn from_backing(backing: Backing, verify_crc: bool) -> Result<Self, DictError> {
        let data = backing.as_bytes();
        if data.len() < HEADER_SIZE {
            return Err(DictError::InvalidFormat("file smaller than header".into()));
        }
        if data[0..8] != TJDICT_MAGIC {
            return Err(DictError::InvalidFormat("bad magic".into()));
        }
        let version = read_u32(data, 8);
        if version != TJDICT_VERSION {
            return Err(DictError::InvalidFormat(format!("unsupported version {version}")));
        }
        let total_size = read_u64(data, 16) as usize;
        if total_size != data.len() {
            return Err(DictError::InvalidFormat(format!(
                "file size mismatch: header={total_size}, actual={}",
                data.len()
            )));
        }
        let expected_crc = read_u32(data, 24);
        if verify_crc {
            let actual = crc32(&data[HEADER_SIZE..]);
            if actual != expected_crc {
                return Err(DictError::InvalidFormat(format!(
                    "crc32 mismatch: expected={expected_crc:#x}, actual={actual:#x}"
                )));
            }
        }
        let section_count = read_u32(data, 28) as usize;
        let sections_offset = read_u64(data, 32) as usize;
        let total_entries = read_u64(data, 40);

        let dir_bytes = section_count
            .checked_mul(SECTION_DESC_SIZE)
            .ok_or_else(|| DictError::InvalidFormat("section table overflow".into()))?;
        if sections_offset.saturating_add(dir_bytes) > data.len() {
            return Err(DictError::InvalidFormat("section directory out of bounds".into()));
        }

        let mut dict = Self {
            backing,
            strings: SectionSlice::default(),
            char_buckets: SectionSlice::default(),
            char_entries: SectionSlice::default(),
            phrase_lut: SectionSlice::default(),
            phrase_keys: SectionSlice::default(),
            phrase_entries: SectionSlice::default(),
            jp_lut: SectionSlice::default(),
            jp_keys: SectionSlice::default(),
            jp_entries: SectionSlice::default(),
            en_lut: SectionSlice::default(),
            en_entries: SectionSlice::default(),
            sym_entries: SectionSlice::default(),
            initial_index: OnceLock::new(),
            readings: OnceLock::new(),
            total_entries,
        };

        let bytes = dict.backing.as_bytes();
        for i in 0..section_count {
            let off = sections_offset + i * SECTION_DESC_SIZE;
            let kind_raw = read_u32(bytes, off);
            let count = read_u32(bytes, off + 4) as usize;
            let sec_off = read_u64(bytes, off + 8) as usize;
            let sec_size = read_u64(bytes, off + 16) as usize;
            if sec_off.saturating_add(sec_size) > bytes.len() {
                return Err(DictError::InvalidFormat(format!(
                    "section {kind_raw} out of bounds"
                )));
            }
            let slice = SectionSlice {
                offset: sec_off,
                size: sec_size,
                count,
            };
            match SectionKind::from_u32(kind_raw) {
                Some(SectionKind::StringBlob) => dict.strings = slice,
                Some(SectionKind::CharBuckets) => dict.char_buckets = slice,
                Some(SectionKind::CharEntries) => dict.char_entries = slice,
                Some(SectionKind::PhraseLut) => dict.phrase_lut = slice,
                Some(SectionKind::PhraseKeys) => dict.phrase_keys = slice,
                Some(SectionKind::PhraseEntries) => dict.phrase_entries = slice,
                Some(SectionKind::JianpinLut) => dict.jp_lut = slice,
                Some(SectionKind::JianpinKeys) => dict.jp_keys = slice,
                Some(SectionKind::JianpinEntries) => dict.jp_entries = slice,
                Some(SectionKind::EnglishLut) => dict.en_lut = slice,
                Some(SectionKind::EnglishEntries) => dict.en_entries = slice,
                Some(SectionKind::SymbolEntries) => dict.sym_entries = slice,
                None => {}
            }
        }
        Ok(dict)
    }

    #[inline]
    fn blob(&self) -> &[u8] {
        let b = self.backing.as_bytes();
        &b[self.strings.offset..self.strings.offset + self.strings.size]
    }

    #[inline]
    fn get_str(&self, off: u32, len: u16) -> &str {
        let blob = self.blob();
        let start = off as usize;
        let end = start + len as usize;
        if end <= blob.len() {
            std::str::from_utf8(&blob[start..end]).unwrap_or("")
        } else {
            ""
        }
    }

    #[inline]
    fn get_bytes(&self, off: u32, len: u16) -> &[u8] {
        let blob = self.blob();
        let start = off as usize;
        let end = start + len as usize;
        if end <= blob.len() {
            &blob[start..end]
        } else {
            &[]
        }
    }

    /// 1. 单字独立通道查询：O(1) 纳秒级返回该音节的所有单字（按频降序，支持 8105 全覆盖）
    pub fn lookup_chars(&self, syl: SyllableId, limit: usize) -> Vec<CharHit<'_>> {
        let idx = syl.as_usize();
        if idx >= self.char_buckets.count || limit == 0 {
            return Vec::new();
        }
        let b = self.backing.as_bytes();
        let boff = self.char_buckets.offset + idx * CHAR_BUCKET_BYTES;
        let start = read_u32(b, boff) as usize;
        let count = (read_u32(b, boff + 4) as usize).min(limit);
        let mut out = Vec::with_capacity(count);
        let max_entries = self.char_entries.count;
        for i in 0..count {
            let eidx = start + i;
            if eidx >= max_entries {
                break;
            }
            let eoff = self.char_entries.offset + eidx * CHAR_ENTRY_BYTES;
            let woff = read_u32(b, eoff);
            let wlen = read_u16(b, eoff + 4);
            let flags = WordFlags(b[eoff + 6]);
            let freq = read_u32(b, eoff + 8);
            out.push(CharHit {
                word: self.get_str(woff, wlen),
                freq,
                flags,
            });
        }
        out
    }

    /// 反查前一个字的全部读音，供跨提交的两字词查找。按词典延迟建立紧凑索引。
    pub fn char_readings(&self, ch: char) -> impl Iterator<Item = SyllableId> + '_ {
        let index = self.readings.get_or_init(|| {
            let mut pairs = Vec::with_capacity(self.char_entries.count);
            for i in 0..tj_core::SYLLABLES.len() {
                let id = SyllableId(i as u16);
                for hit in self.lookup_chars(id, self.char_entries.count) {
                    if let Some(c) = hit.word.chars().next() {
                        pairs.push((c, id));
                    }
                }
            }
            pairs.sort_unstable();
            pairs.dedup();
            pairs
        });
        let start = index.partition_point(|&(c, _)| c < ch);
        index[start..].iter().take_while(move |&&(c, _)| c == ch).map(|&(_, id)| id)
    }

    /// 1a. 零堆分配检查单个汉字在词典单字表中是否具备给定音节读音。
    pub fn char_has_syllable(&self, ch: char, syl: SyllableId) -> bool {
        let idx = syl.as_usize();
        if idx >= self.char_buckets.count {
            return false;
        }
        let b = self.backing.as_bytes();
        let boff = self.char_buckets.offset + idx * CHAR_BUCKET_BYTES;
        let start = read_u32(b, boff) as usize;
        let count = read_u32(b, boff + 4) as usize;
        let max_entries = self.char_entries.count;
        let mut buf = [0u8; 4];
        let target = ch.encode_utf8(&mut buf);
        for i in 0..count {
            let eidx = start + i;
            if eidx >= max_entries {
                break;
            }
            let eoff = self.char_entries.offset + eidx * CHAR_ENTRY_BYTES;
            let woff = read_u32(b, eoff);
            let wlen = read_u16(b, eoff + 4);
            if self.get_str(woff, wlen) == target {
                return true;
            }
        }
        false
    }

    /// 1a+. 校验词条各汉字是否与显式切分音节序列逐位匹配（用于严格遵守撇号 `'` 显式边界，
    /// 防止 `ming'e` 穿透 `民歌(min'ge)`、`fan'gan` 穿透 `方案(fang'an)`、`jin'an` 穿透 `济南(ji'nan)`）。
    /// 对未建单字桶的精简单测词典与非汉字字符保守放行。
    pub fn word_matches_syllables(&self, word: &str, syls: &[&str]) -> bool {
        let tbl = SyllableTable::global();
        let mut chars = word.chars();
        for &syl in syls {
            let Some(ch) = chars.next() else {
                return false;
            };
            if !('\u{4E00}'..='\u{9FFF}').contains(&ch) {
                continue;
            }
            let Some(syl_id) = tbl.lookup(syl) else {
                continue;
            };
            if self.char_count(syl_id) == 0 {
                continue;
            }
            if !self.char_has_syllable(ch, syl_id) {
                return false;
            }
        }
        chars.next().is_none()
    }

    /// 1b. 全字符字典自驱动的「声母 -> Top-N 常用单字」索引（替代解码器手写白名单）：
    /// 懒加载聚合 26 个单字母前缀及 zh/ch/sh 下全部合法音节的校准单字，按字去重保留最高频读音，
    /// 排除扩展 B-G 死僻字，首次构建 <0.5ms，后续 O(1) 零分配切片返回。
    pub fn lookup_initial_chars(&self, initial: &str, limit: usize) -> &[InitialCharEntry] {
        let Some(bidx) = initial_bucket_idx(initial) else {
            return &[];
        };
        if limit == 0 {
            return &[];
        }
        let idx = self.initial_index.get_or_init(|| self.build_initial_char_index());
        let list = &idx.buckets[bidx];
        &list[..list.len().min(limit)]
    }

    fn build_initial_char_index(&self) -> InitialCharIndex {
        let syl_tbl = SyllableTable::global();
        let mut buckets: [Vec<InitialCharEntry>; INITIAL_BUCKETS] =
            std::array::from_fn(|_| Vec::new());

        let keys: [(&str, usize); INITIAL_BUCKETS] = [
            ("a", 0), ("b", 1), ("c", 2), ("d", 3), ("e", 4), ("f", 5), ("g", 6), ("h", 7),
            ("i", 8), ("j", 9), ("k", 10), ("l", 11), ("m", 12), ("n", 13), ("o", 14), ("p", 15),
            ("q", 16), ("r", 17), ("s", 18), ("t", 19), ("u", 20), ("v", 21), ("w", 22), ("x", 23),
            ("y", 24), ("z", 25), ("zh", 26), ("ch", 27), ("sh", 28),
        ];

        for &(prefix, bidx) in &keys {
            let comps = syl_tbl.completions_for_prefix(prefix);
            if comps.is_empty() {
                continue;
            }
            let mut best_by_word: FxHashMap<&str, (&'static str, u32)> = FxHashMap::default();
            for &sid in comps {
                let py_str = sid.as_str();
                for ch in self.lookup_chars(sid, 12) {
                    if ch.word.is_empty()
                        || ch
                            .word
                            .chars()
                            .any(|c| (0x20000..=0x3FFFF).contains(&(c as u32)))
                    {
                        continue;
                    }
                    match best_by_word.get_mut(ch.word) {
                        Some(entry) => {
                            if ch.freq > entry.1 {
                                entry.0 = py_str;
                                entry.1 = ch.freq;
                            }
                        }
                        None => {
                            best_by_word.insert(ch.word, (py_str, ch.freq));
                        }
                    }
                }
            }
            let mut items: Vec<InitialCharEntry> = best_by_word
                .into_iter()
                .map(|(w, (py, f))| InitialCharEntry {
                    word: w.to_string(),
                    pinyin: py,
                    freq: f,
                })
                .collect();
            items.sort_by(|a, b| b.freq.cmp(&a.freq).then_with(|| a.word.cmp(&b.word)));
            items.truncate(INITIAL_TOP_CAP);
            buckets[bidx] = items;
        }
        InitialCharIndex { buckets }
    }

    /// 统计某音节的单字总数
    pub fn char_count(&self, syl: SyllableId) -> usize {
        let idx = syl.as_usize();
        if idx >= self.char_buckets.count {
            return 0;
        }
        let b = self.backing.as_bytes();
        let boff = self.char_buckets.offset + idx * CHAR_BUCKET_BYTES;
        read_u32(b, boff + 4) as usize
    }

    /// O(1) 零分配按偏移读取音节桶中的第 `offset` 个单字（桶内已按 freq 降序排列，专供 K 路归并流式分页）
    #[inline]
    pub fn lookup_char_at(&self, syl: SyllableId, offset: usize) -> Option<CharHit<'_>> {
        let idx = syl.as_usize();
        if idx >= self.char_buckets.count {
            return None;
        }
        let b = self.backing.as_bytes();
        let boff = self.char_buckets.offset + idx * CHAR_BUCKET_BYTES;
        let start = read_u32(b, boff) as usize;
        let count = read_u32(b, boff + 4) as usize;
        if offset >= count {
            return None;
        }
        let eidx = start + offset;
        if eidx >= self.char_entries.count {
            return None;
        }
        let eoff = self.char_entries.offset + eidx * CHAR_ENTRY_BYTES;
        let woff = read_u32(b, eoff);
        let wlen = read_u16(b, eoff + 4);
        let flags = WordFlags(b[eoff + 6]);
        let freq = read_u32(b, eoff + 8);
        Some(CharHit {
            word: self.get_str(woff, wlen),
            freq,
            flags,
        })
    }

    /// 定位精确全拼词条区间 `(begin, count)`，供分页游标 O(1) 增量拉取
    #[inline]
    pub fn phrase_span(&self, pinyin_key: &str) -> Option<(usize, usize)> {
        self.find_key_span(self.phrase_lut, self.phrase_keys, pinyin_key.as_bytes())
    }

    /// 按绝对索引 O(1) 读取一条精确全拼词条
    #[inline]
    pub fn phrase_entry_at(&self, eidx: usize) -> Option<PhraseHit<'_>> {
        if eidx >= self.phrase_entries.count {
            return None;
        }
        let b = self.backing.as_bytes();
        let eoff = self.phrase_entries.offset + eidx * PHRASE_ENTRY_BYTES;
        let woff = read_u32(b, eoff);
        let wlen = read_u16(b, eoff + 4);
        let flags = WordFlags(b[eoff + 6]);
        let syl_count = b[eoff + 7];
        let freq = read_u32(b, eoff + 8);
        Some(PhraseHit {
            word: self.get_str(woff, wlen),
            freq,
            flags,
            syl_count,
        })
    }

    /// 定位简拼词条区间 `(begin, count)`，供分页游标 O(1) 增量拉取
    #[inline]
    pub fn jianpin_span(&self, initials: &str) -> Option<(usize, usize)> {
        if initials.len() < 2 {
            return None;
        }
        self.find_key_span(self.jp_lut, self.jp_keys, initials.as_bytes())
    }

    /// 按绝对索引 O(1) 读取一条简拼词条
    #[inline]
    pub fn jianpin_entry_at(&self, eidx: usize) -> Option<JianpinHit<'_>> {
        if eidx >= self.jp_entries.count {
            return None;
        }
        let b = self.backing.as_bytes();
        let eoff = self.jp_entries.offset + eidx * JIANPIN_ENTRY_BYTES;
        let woff = read_u32(b, eoff);
        let wlen = read_u16(b, eoff + 4);
        let poff = read_u32(b, eoff + 6);
        let plen = read_u16(b, eoff + 10);
        let freq = read_u32(b, eoff + 12);
        Some(JianpinHit {
            word: self.get_str(woff, wlen),
            pinyin: self.get_str(poff, plen),
            freq,
        })
    }

    #[inline]
    fn lut_range(&self, lut: SectionSlice, key_bytes: &[u8], total_keys: usize) -> (usize, usize) {
        if lut.count < PREFIX_LUT_SLOTS {
            return (0, total_keys);
        }
        let b = self.backing.as_bytes();
        if key_bytes.len() >= 2 {
            let idx = prefix_lut_index(key_bytes);
            let off = lut.offset + idx * LUT_RANGE_BYTES;
            let begin = (read_u32(b, off) as usize).min(total_keys);
            let end = (read_u32(b, off + 4) as usize).min(total_keys);
            (begin, end)
        } else if key_bytes.len() == 1 && key_bytes[0].is_ascii_lowercase() {
            // 单字节键覆盖该首字母下所有 27 个子桶
            let b0 = (key_bytes[0] - b'a' + 1) as usize;
            let first_off = lut.offset + (b0 * 27) * LUT_RANGE_BYTES;
            let last_off = lut.offset + (b0 * 27 + 26) * LUT_RANGE_BYTES;
            let begin = (read_u32(b, first_off) as usize).min(total_keys);
            let end = (read_u32(b, last_off + 4) as usize).min(total_keys);
            (begin, end)
        } else {
            (0, total_keys)
        }
    }

    fn find_key_span(
        &self,
        lut: SectionSlice,
        keys: SectionSlice,
        query: &[u8],
    ) -> Option<(usize, usize)> {
        if query.is_empty() || keys.count == 0 {
            return None;
        }
        let (mut lo, mut hi) = self.lut_range(lut, query, keys.count);
        let b = self.backing.as_bytes();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let koff = keys.offset + mid * KEY_SPAN_BYTES;
            let str_off = read_u32(b, koff);
            let str_len = read_u16(b, koff + 4);
            let candidate = self.get_bytes(str_off, str_len);
            match candidate.cmp(query) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => {
                    let count = read_u16(b, koff + 6) as usize;
                    let begin = read_u32(b, koff + 8) as usize;
                    return Some((begin, count));
                }
            }
        }
        None
    }

    /// 按词典序借用拼音键和每组最高词频，供离线索引生成。无需反序列化整本词典。
    pub fn phrase_key_frequencies(&self) -> impl Iterator<Item = (&str, u32)> {
        let bytes = self.backing.as_bytes();
        (0..self.phrase_keys.count).filter_map(move |idx| {
            let pos = self.phrase_keys.offset + idx * KEY_SPAN_BYTES;
            let key = self.get_str(read_u32(bytes, pos), read_u16(bytes, pos + 4));
            let first = self.phrase_entry_at(read_u32(bytes, pos + 8) as usize)?;
            Some((key, first.freq))
        })
    }

    /// 2. 精确全拼查词（传入无分隔小写拼音键，如 "zhongguo"）
    pub fn lookup_phrase(&self, pinyin_key: &str, limit: usize) -> Vec<PhraseHit<'_>> {
        if limit == 0 {
            return Vec::new();
        }
        let Some((begin, count)) =
            self.find_key_span(self.phrase_lut, self.phrase_keys, pinyin_key.as_bytes())
        else {
            return Vec::new();
        };
        let take = count.min(limit);
        let b = self.backing.as_bytes();
        let max_entries = self.phrase_entries.count;
        let mut out = Vec::with_capacity(take);
        for i in 0..take {
            let eidx = begin + i;
            if eidx >= max_entries {
                break;
            }
            let eoff = self.phrase_entries.offset + eidx * PHRASE_ENTRY_BYTES;
            let woff = read_u32(b, eoff);
            let wlen = read_u16(b, eoff + 4);
            let flags = WordFlags(b[eoff + 6]);
            let syl_count = b[eoff + 7];
            let freq = read_u32(b, eoff + 8);
            out.push(PhraseHit {
                word: self.get_str(woff, wlen),
                freq,
                flags,
                syl_count,
            });
        }
        out
    }

    /// 2b. 前缀查词（如 `beijin` 尾未输完匹配 `beijing` 词条，用于尾部补全）
    pub fn lookup_phrase_prefix(
        &self,
        prefix: &str,
        max_extra_bytes: usize,
        limit: usize,
    ) -> Vec<(PhraseHit<'_>, &str)> {
        let q = prefix.as_bytes();
        if q.len() < 2 || limit == 0 || self.phrase_keys.count == 0 {
            return Vec::new();
        }
        let (mut lo, hi) = self.lut_range(self.phrase_lut, q, self.phrase_keys.count);
        let b = self.backing.as_bytes();
        let mut r = hi;
        while lo < r {
            let mid = lo + (r - lo) / 2;
            let koff = self.phrase_keys.offset + mid * KEY_SPAN_BYTES;
            let cand = self.get_bytes(read_u32(b, koff), read_u16(b, koff + 4));
            if cand < q {
                lo = mid + 1;
            } else {
                r = mid;
            }
        }
        let mut collected: Vec<(PhraseHit<'_>, &str)> = Vec::new();
        let max_scan_keys = 128;
        for kidx in lo..hi.min(lo + max_scan_keys) {
            let koff = self.phrase_keys.offset + kidx * KEY_SPAN_BYTES;
            let key_str = self.get_str(read_u32(b, koff), read_u16(b, koff + 4));
            if !key_str.as_bytes().starts_with(q) {
                break;
            }
            if key_str.len() == q.len() || key_str.len() > q.len() + max_extra_bytes {
                continue;
            }
            let count = (read_u16(b, koff + 6) as usize).min(4);
            let begin = read_u32(b, koff + 8) as usize;
            for i in 0..count {
                let eidx = begin + i;
                if eidx >= self.phrase_entries.count {
                    break;
                }
                let eoff = self.phrase_entries.offset + eidx * PHRASE_ENTRY_BYTES;
                collected.push((
                    PhraseHit {
                        word: self.get_str(read_u32(b, eoff), read_u16(b, eoff + 4)),
                        flags: WordFlags(b[eoff + 6]),
                        syl_count: b[eoff + 7],
                        freq: read_u32(b, eoff + 8),
                    },
                    key_str,
                ));
            }
        }
        collected.sort_by(|a, b| b.0.freq.cmp(&a.0.freq).then_with(|| a.0.word.cmp(b.0.word)));
        collected.truncate(limit);
        collected
    }

    /// 3. 专有简拼词典直查（如 "nh" -> 你好/您好/你还, "bjtq" -> 北京天气）
    pub fn lookup_jianpin(&self, initials: &str, limit: usize) -> Vec<JianpinHit<'_>> {
        if limit == 0 || initials.len() < 2 {
            return Vec::new();
        }
        let Some((begin, count)) =
            self.find_key_span(self.jp_lut, self.jp_keys, initials.as_bytes())
        else {
            return Vec::new();
        };
        let take = count.min(limit);
        let b = self.backing.as_bytes();
        let max_entries = self.jp_entries.count;
        let mut out = Vec::with_capacity(take);
        for i in 0..take {
            let eidx = begin + i;
            if eidx >= max_entries {
                break;
            }
            let eoff = self.jp_entries.offset + eidx * JIANPIN_ENTRY_BYTES;
            let woff = read_u32(b, eoff);
            let wlen = read_u16(b, eoff + 4);
            let poff = read_u32(b, eoff + 6);
            let plen = read_u16(b, eoff + 10);
            let freq = read_u32(b, eoff + 12);
            out.push(JianpinHit {
                word: self.get_str(woff, wlen),
                pinyin: self.get_str(poff, plen),
                freq,
            });
        }
        out
    }

    /// 3b. 从主词典提取最高频的 2~3 字通用中文词（供离线续词联想动态共现检索使用）。
    pub fn top_common_phrases(&self, limit: usize) -> Vec<String> {
        if limit == 0 || self.phrase_entries.count == 0 {
            return Vec::new();
        }
        let mut pool: Vec<(&str, u32)> = Vec::with_capacity(limit.saturating_mul(2));
        for eidx in 0..self.phrase_entries.count {
            let Some(hit) = self.phrase_entry_at(eidx) else {
                break;
            };
            if hit.freq < 3_000 || !(2..=3).contains(&hit.syl_count) {
                continue;
            }
            let chars = hit.word.chars().count();
            if (2..=3).contains(&chars) && hit.word.chars().all(tj_core::is_common_han) {
                pool.push((hit.word, hit.freq));
            }
        }
        pool.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut seen = std::collections::HashSet::with_capacity(limit);
        let mut out = Vec::with_capacity(limit);
        for (word, _) in pool {
            if seen.insert(word) {
                out.push(word.to_owned());
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    }

    /// 4. 英文词典精确查询（不区分大小写，返回标准大小写形式如 Rust / GitHub / API）
    pub fn lookup_english_exact(&self, lower_query: &str) -> Option<EnglishHit<'_>> {
        let q = lower_query.as_bytes();
        if q.is_empty() || self.en_entries.count == 0 {
            return None;
        }
        let (mut lo, mut hi) = self.lut_range(self.en_lut, q, self.en_entries.count);
        let b = self.backing.as_bytes();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let eoff = self.en_entries.offset + mid * ENGLISH_ENTRY_BYTES;
            let cand = self.get_bytes(read_u32(b, eoff), read_u16(b, eoff + 4));
            match cand.cmp(q) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => {
                    return Some(EnglishHit {
                        lower: self.get_str(read_u32(b, eoff), read_u16(b, eoff + 4)),
                        display: self.get_str(read_u32(b, eoff + 6), read_u16(b, eoff + 10)),
                        freq: read_u32(b, eoff + 12),
                    });
                }
            }
        }
        None
    }

    /// 4b. 英文前缀联想（如 "pyth" -> "Python"）
    pub fn lookup_english_prefix(&self, lower_prefix: &str, limit: usize) -> Vec<EnglishHit<'_>> {
        let q = lower_prefix.as_bytes();
        if q.len() < 2 || limit == 0 || self.en_entries.count == 0 {
            return Vec::new();
        }
        let (mut lo, hi) = self.lut_range(self.en_lut, q, self.en_entries.count);
        let b = self.backing.as_bytes();
        let mut r = hi;
        while lo < r {
            let mid = lo + (r - lo) / 2;
            let eoff = self.en_entries.offset + mid * ENGLISH_ENTRY_BYTES;
            let cand = self.get_bytes(read_u32(b, eoff), read_u16(b, eoff + 4));
            if cand < q {
                lo = mid + 1;
            } else {
                r = mid;
            }
        }
        let mut out = Vec::new();
        for idx in lo..hi.min(lo + 512) {
            let eoff = self.en_entries.offset + idx * ENGLISH_ENTRY_BYTES;
            let lower = self.get_str(read_u32(b, eoff), read_u16(b, eoff + 4));
            if !lower.as_bytes().starts_with(q) {
                break;
            }
            out.push(EnglishHit {
                lower,
                display: self.get_str(read_u32(b, eoff + 6), read_u16(b, eoff + 10)),
                freq: read_u32(b, eoff + 12),
            });
        }
        let qlen = q.len();
        out.sort_by(|a, b| {
            let sa = (a.freq as f64 + 10.0).ln()
                - (a.lower.len().saturating_sub(qlen) as f64) * 0.65
                - if a.display.is_ascii() { 0.0 } else { 1.5 };
            let sb = (b.freq as f64 + 10.0).ln()
                - (b.lower.len().saturating_sub(qlen) as f64) * 0.65
                - if b.display.is_ascii() { 0.0 } else { 1.5 };
            sb.partial_cmp(&sa)
                .unwrap_or(Ordering::Equal)
                .then_with(|| b.freq.cmp(&a.freq))
                .then_with(|| a.display.len().cmp(&b.display.len()))
        });
        out.truncate(limit);
        out
    }

    /// 5. Emoji / 符号映射查询（按中文词触发，如 "你好" -> 👋）
    pub fn lookup_symbols(&self, trigger: &str, limit: usize) -> Vec<SymbolHit<'_>> {
        let q = trigger.as_bytes();
        if q.is_empty() || limit == 0 || self.sym_entries.count == 0 {
            return Vec::new();
        }
        let b = self.backing.as_bytes();
        let mut lo = 0usize;
        let mut hi = self.sym_entries.count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let eoff = self.sym_entries.offset + mid * SYMBOL_ENTRY_BYTES;
            let cand = self.get_bytes(read_u32(b, eoff), read_u16(b, eoff + 4));
            if cand < q {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let mut out = Vec::new();
        for idx in lo..self.sym_entries.count {
            if out.len() >= limit {
                break;
            }
            let eoff = self.sym_entries.offset + idx * SYMBOL_ENTRY_BYTES;
            let cand = self.get_bytes(read_u32(b, eoff), read_u16(b, eoff + 4));
            if cand != q {
                break;
            }
            out.push(SymbolHit {
                symbol: self.get_str(read_u32(b, eoff + 6), read_u16(b, eoff + 10)),
                freq: read_u32(b, eoff + 12),
            });
        }
        out
    }

    /// 6. 无损全量导出为 `DictBuildInput`（支持脱离原始源词库，直接以现有 `.tjdict` 为基座做去重增量合并）
    pub fn export_build_input(&self) -> DictBuildInput {
        let b = self.backing.as_bytes();
        let mut input = DictBuildInput {
            chars: Vec::with_capacity(self.char_entries.count),
            phrases: Vec::with_capacity(self.phrase_entries.count),
            english: Vec::with_capacity(self.en_entries.count),
            symbols: Vec::with_capacity(self.sym_entries.count),
            max_entries_per_jianpin: 32,
            min_jianpin_freq: 300,
        };

        // 1) 单字通道
        for sid_idx in 0..self.char_buckets.count {
            let boff = self.char_buckets.offset + sid_idx * CHAR_BUCKET_BYTES;
            let start = read_u32(b, boff) as usize;
            let count = read_u32(b, boff + 4) as usize;
            let sid = SyllableId(sid_idx as u16);
            for i in 0..count {
                let eidx = start + i;
                if eidx >= self.char_entries.count {
                    break;
                }
                let eoff = self.char_entries.offset + eidx * CHAR_ENTRY_BYTES;
                input.chars.push(RawCharItem {
                    syllable: sid,
                    word: self.get_str(read_u32(b, eoff), read_u16(b, eoff + 4)).to_string(),
                    flags: WordFlags(b[eoff + 6]),
                    freq: read_u32(b, eoff + 8),
                });
            }
        }

        // 2) 先从简拼索引收集带撇号的 segmented_pinyin，用于精确回填词组通道
        let mut seg_by_key_word: FxHashMap<(String, String), String> =
            FxHashMap::with_capacity_and_hasher(self.jp_entries.count, Default::default());
        for idx in 0..self.jp_entries.count {
            let eoff = self.jp_entries.offset + idx * JIANPIN_ENTRY_BYTES;
            let word = self.get_str(read_u32(b, eoff), read_u16(b, eoff + 4));
            let seg_py = self.get_str(read_u32(b, eoff + 6), read_u16(b, eoff + 10));
            if seg_py.contains('\'') {
                let clean: String = seg_py
                    .bytes()
                    .filter(|c| c.is_ascii_lowercase())
                    .map(|c| c as char)
                    .collect();
                seg_by_key_word
                    .entry((clean, word.to_string()))
                    .or_insert_with(|| seg_py.to_string());
            }
        }

        // 3) 全拼词组通道
        for kidx in 0..self.phrase_keys.count {
            let koff = self.phrase_keys.offset + kidx * KEY_SPAN_BYTES;
            let pkey = self.get_str(read_u32(b, koff), read_u16(b, koff + 4));
            let count = read_u16(b, koff + 6) as usize;
            let begin = read_u32(b, koff + 8) as usize;
            for i in 0..count {
                let eidx = begin + i;
                if eidx >= self.phrase_entries.count {
                    break;
                }
                let eoff = self.phrase_entries.offset + eidx * PHRASE_ENTRY_BYTES;
                let word = self.get_str(read_u32(b, eoff), read_u16(b, eoff + 4));
                let flags = WordFlags(b[eoff + 6]);
                let syl_count = b[eoff + 7];
                let freq = read_u32(b, eoff + 8);
                let segmented_pinyin = seg_by_key_word
                    .get(&(pkey.to_string(), word.to_string()))
                    .cloned()
                    .unwrap_or_default();
                input.phrases.push(RawPhraseItem {
                    pinyin_key: pkey.to_string(),
                    segmented_pinyin,
                    word: word.to_string(),
                    freq,
                    flags,
                    syl_count,
                });
            }
        }

        // 4) 英文词典
        for idx in 0..self.en_entries.count {
            let eoff = self.en_entries.offset + idx * ENGLISH_ENTRY_BYTES;
            input.english.push(RawEnglishItem {
                lower: self.get_str(read_u32(b, eoff), read_u16(b, eoff + 4)).to_string(),
                display: self
                    .get_str(read_u32(b, eoff + 6), read_u16(b, eoff + 10))
                    .to_string(),
                freq: read_u32(b, eoff + 12),
            });
        }

        // 5) 符号 / Emoji 通道
        for idx in 0..self.sym_entries.count {
            let eoff = self.sym_entries.offset + idx * SYMBOL_ENTRY_BYTES;
            input.symbols.push(RawSymbolItem {
                trigger: self.get_str(read_u32(b, eoff), read_u16(b, eoff + 4)).to_string(),
                symbol: self
                    .get_str(read_u32(b, eoff + 6), read_u16(b, eoff + 10))
                    .to_string(),
                freq: read_u32(b, eoff + 12),
            });
        }

        input
    }
}
