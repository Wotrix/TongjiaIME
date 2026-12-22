use crate::format::*;
use rustc_hash::FxHashMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use tj_core::{SyllableId, WordFlags};

#[derive(Debug, Clone)]
pub struct RawCharItem {
    pub syllable: SyllableId,
    pub word: String,
    pub freq: u32,
    pub flags: WordFlags,
}

#[derive(Debug, Clone)]
pub struct RawPhraseItem {
    /// 无分隔小写拼音键（如 "zhongguo"）
    pub pinyin_key: String,
    /// 带撇号的标准拼音（用于简拼索引准确提取声母，如 "zhong'guo"；可为空）
    pub segmented_pinyin: String,
    pub word: String,
    pub freq: u32,
    pub flags: WordFlags,
    pub syl_count: u8,
}

#[derive(Debug, Clone)]
pub struct RawEnglishItem {
    pub lower: String,
    pub display: String,
    pub freq: u32,
}

#[derive(Debug, Clone)]
pub struct RawSymbolItem {
    pub trigger: String,
    pub symbol: String,
    pub freq: u32,
}

#[derive(Default)]
pub struct DictBuildInput {
    pub chars: Vec<RawCharItem>,
    pub phrases: Vec<RawPhraseItem>,
    pub english: Vec<RawEnglishItem>,
    pub symbols: Vec<RawSymbolItem>,
    /// 长简拼每键保留数（默认 32），两字母和三字母分别至少保留 128、64 条
    pub max_entries_per_jianpin: usize,
    /// 简拼索引最低词频门槛（默认 200，防止垃圾词污染简拼）
    pub min_jianpin_freq: u32,
}

struct StringPool {
    blob: Vec<u8>,
    dedup: FxHashMap<String, (u32, u16)>,
}

impl StringPool {
    fn new() -> Self {
        Self {
            blob: Vec::with_capacity(16 * 1024 * 1024),
            dedup: FxHashMap::default(),
        }
    }

    fn intern(&mut self, s: &str) -> (u32, u16) {
        if let Some(&pos) = self.dedup.get(s) {
            return pos;
        }
        let off = self.blob.len() as u32;
        let len = s.len().min(u16::MAX as usize) as u16;
        self.blob.extend_from_slice(&s.as_bytes()[..len as usize]);
        self.dedup.insert(s.to_string(), (off, len));
        (off, len)
    }
}

pub struct DictBuilder;

impl DictBuilder {
    pub fn build_bytes(input: DictBuildInput) -> Result<Vec<u8>, DictError> {
        let max_jp = if input.max_entries_per_jianpin == 0 {
            32
        } else {
            input.max_entries_per_jianpin
        };
        let min_jp_freq = input.min_jianpin_freq;

        let mut pool = StringPool::new();

        // 1. 单字通道：按 (syllable, word) 去重取最大频次，按音节分桶，桶内频次降序
        let mut char_by_syl: Vec<Vec<(String, u32, WordFlags)>> =
            vec![Vec::new(); CHAR_BUCKET_SLOTS];
        {
            let mut dedup: FxHashMap<(u16, String), (u32, WordFlags)> = FxHashMap::default();
            for item in input.chars {
                if item.syllable.as_usize() >= CHAR_BUCKET_SLOTS || item.word.is_empty() {
                    continue;
                }
                let entry = dedup
                    .entry((item.syllable.0, item.word))
                    .or_insert((0, WordFlags::COMMON));
                if item.freq >= entry.0 {
                    entry.0 = item.freq;
                }
                entry.1 = entry.1.with(item.flags);
            }
            for ((sid, word), (freq, flags)) in dedup {
                char_by_syl[sid as usize].push((word, freq, flags));
            }
            for bucket in &mut char_by_syl {
                bucket.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            }
        }

        let mut char_buckets_buf = Vec::with_capacity(CHAR_BUCKET_SLOTS * CHAR_BUCKET_BYTES);
        let mut char_entries_buf = Vec::new();
        let mut total_char_entries = 0u32;
        for bucket in &char_by_syl {
            let start = total_char_entries;
            let count = bucket.len() as u32;
            char_buckets_buf.extend_from_slice(&start.to_le_bytes());
            char_buckets_buf.extend_from_slice(&count.to_le_bytes());
            for (word, freq, flags) in bucket {
                let (woff, wlen) = pool.intern(word);
                char_entries_buf.extend_from_slice(&woff.to_le_bytes());
                char_entries_buf.extend_from_slice(&wlen.to_le_bytes());
                char_entries_buf.push(flags.0);
                char_entries_buf.push(0);
                char_entries_buf.extend_from_slice(&freq.to_le_bytes());
            }
            total_char_entries += count;
        }

        // 2. 全拼词组通道：按 (pinyin_key, word) 去重，再按 pinyin_key 分组并按字典序排序
        let mut phrases_by_key: FxHashMap<String, Vec<(String, String, u32, WordFlags, u8)>> =
            FxHashMap::default();
        {
            let mut dedup: FxHashMap<(String, String), (String, u32, WordFlags, u8)> =
                FxHashMap::default();
            for item in input.phrases {
                if item.pinyin_key.is_empty()
                    || item.word.is_empty()
                    || !item.pinyin_key.bytes().all(|b| b.is_ascii_lowercase())
                {
                    continue;
                }
                let entry = dedup
                    .entry((item.pinyin_key, item.word))
                    .or_insert_with(|| (String::new(), 0, WordFlags::COMMON, item.syl_count));
                if item.freq >= entry.1 {
                    entry.1 = item.freq;
                    if !item.segmented_pinyin.is_empty() {
                        entry.0 = item.segmented_pinyin;
                    }
                    if item.syl_count > 0 {
                        entry.3 = item.syl_count;
                    }
                }
                entry.2 = entry.2.with(item.flags);
            }
            for ((pkey, word), (seg_py, freq, flags, syl_cnt)) in dedup {
                phrases_by_key
                    .entry(pkey)
                    .or_default()
                    .push((word, seg_py, freq, flags, syl_cnt));
            }
        }

        let mut phrase_sorted_keys: Vec<String> = phrases_by_key.keys().cloned().collect();
        phrase_sorted_keys.sort();

        // 同时生成专有简拼索引（2~6 音节的高频词）
        let syl_table = tj_core::SyllableTable::global();
        let mut jp_by_key: FxHashMap<String, Vec<(String, String, u32)>> = FxHashMap::default();

        let mut phrase_keys_buf = Vec::with_capacity(phrase_sorted_keys.len() * KEY_SPAN_BYTES);
        let mut phrase_entries_buf = Vec::new();
        let mut total_phrase_entries = 0u32;

        for pkey in &phrase_sorted_keys {
            let list = phrases_by_key.get_mut(pkey).unwrap();
            list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

            let (koff, klen) = pool.intern(pkey);
            let entry_begin = total_phrase_entries;
            let entry_count = list.len().min(u16::MAX as usize) as u16;
            phrase_keys_buf.extend_from_slice(&koff.to_le_bytes());
            phrase_keys_buf.extend_from_slice(&klen.to_le_bytes());
            phrase_keys_buf.extend_from_slice(&entry_count.to_le_bytes());
            phrase_keys_buf.extend_from_slice(&entry_begin.to_le_bytes());

            for (word, seg_py, freq, flags, syl_cnt) in list.iter().take(entry_count as usize) {
                let (woff, wlen) = pool.intern(word);
                phrase_entries_buf.extend_from_slice(&woff.to_le_bytes());
                phrase_entries_buf.extend_from_slice(&wlen.to_le_bytes());
                phrase_entries_buf.push(flags.0);
                phrase_entries_buf.push(*syl_cnt);
                phrase_entries_buf.extend_from_slice(&freq.to_le_bytes());

                // 收入简拼表：2~12 字词，按字数分级门槛（4~12 字成语/诗句/长译名键空间极稀疏，低门槛全量召回如 jjfjj->唧唧复唧唧、kwlchly->克瓦拉茨赫利亚）
                let char_len = word.chars().count();
                let effective_min_jp = if char_len >= 4 {
                    min_jp_freq.min(20)
                } else if char_len == 3 {
                    min_jp_freq.min(150)
                } else {
                    min_jp_freq.max(300)
                };
                if (2..=12).contains(&char_len) && *freq >= effective_min_jp {
                    let jp = if !seg_py.is_empty() {
                        syl_table.initials_of(seg_py)
                    } else {
                        syl_table.initials_of(pkey)
                    };
                    if jp.len() == char_len && jp.bytes().all(|b| b.is_ascii_lowercase()) {
                        let py_repr = if !seg_py.is_empty() {
                            seg_py.clone()
                        } else {
                            pkey.clone()
                        };
                        jp_by_key
                            .entry(jp)
                            .or_default()
                            .push((word.clone(), py_repr, *freq));
                    }
                }
            }
            total_phrase_entries += entry_count as u32;
        }
        let phrase_lut_buf = build_prefix_lut(&phrase_sorted_keys);

        // 3. 专有简拼索引序列化
        let mut jp_sorted_keys: Vec<String> = jp_by_key.keys().cloned().collect();
        jp_sorted_keys.sort();
        let mut jp_keys_buf = Vec::with_capacity(jp_sorted_keys.len() * KEY_SPAN_BYTES);
        let mut jp_entries_buf = Vec::new();
        let mut total_jp_entries = 0u32;

        for jp in &jp_sorted_keys {
            let list = jp_by_key.get_mut(jp).unwrap();
            list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
            // 按 word 去重保留最高频
            let mut seen = rustc_hash::FxHashSet::default();
            list.retain(|item| seen.insert(item.0.clone()));
            // 高频双声母重码多，为有前文的补充召回保留更多词。查询侧单独限制参与打分的数量。
            let bucket_cap = match jp.len() {
                2 => max_jp.max(crate::CONTEXT_JIANPIN_LIMIT),
                3 => max_jp.max(64),
                _ => max_jp,
            };
            list.truncate(bucket_cap);

            let (koff, klen) = pool.intern(jp);
            let entry_begin = total_jp_entries;
            let entry_count = list.len() as u16;
            jp_keys_buf.extend_from_slice(&koff.to_le_bytes());
            jp_keys_buf.extend_from_slice(&klen.to_le_bytes());
            jp_keys_buf.extend_from_slice(&entry_count.to_le_bytes());
            jp_keys_buf.extend_from_slice(&entry_begin.to_le_bytes());

            for (word, py, freq) in list.iter() {
                let (woff, wlen) = pool.intern(word);
                let (poff, plen) = pool.intern(py);
                jp_entries_buf.extend_from_slice(&woff.to_le_bytes());
                jp_entries_buf.extend_from_slice(&wlen.to_le_bytes());
                jp_entries_buf.extend_from_slice(&poff.to_le_bytes());
                jp_entries_buf.extend_from_slice(&plen.to_le_bytes());
                jp_entries_buf.extend_from_slice(&freq.to_le_bytes());
            }
            total_jp_entries += entry_count as u32;
        }
        let jp_lut_buf = build_prefix_lut(&jp_sorted_keys);

        // 4. 英文词典（按小写键去重排序）
        let mut en_dedup: FxHashMap<String, (String, u32)> = FxHashMap::default();
        for item in input.english {
            let lower = item.lower.to_ascii_lowercase();
            if lower.is_empty() || !lower.bytes().all(|b| b.is_ascii_lowercase()) {
                continue;
            }
            let e = en_dedup.entry(lower).or_insert((String::new(), 0));
            if item.freq >= e.1 {
                e.0 = item.display;
                e.1 = item.freq;
            }
        }
        let mut en_sorted: Vec<(String, String, u32)> = en_dedup
            .into_iter()
            .map(|(k, (d, f))| (k, d, f))
            .collect();
        en_sorted.sort_by(|a, b| a.0.cmp(&b.0));
        let en_keys_only: Vec<String> = en_sorted.iter().map(|x| x.0.clone()).collect();
        let en_lut_buf = build_prefix_lut(&en_keys_only);
        let mut en_entries_buf = Vec::with_capacity(en_sorted.len() * ENGLISH_ENTRY_BYTES);
        for (lower, display, freq) in &en_sorted {
            let (loff, llen) = pool.intern(lower);
            let (doff, dlen) = pool.intern(display);
            en_entries_buf.extend_from_slice(&loff.to_le_bytes());
            en_entries_buf.extend_from_slice(&llen.to_le_bytes());
            en_entries_buf.extend_from_slice(&doff.to_le_bytes());
            en_entries_buf.extend_from_slice(&dlen.to_le_bytes());
            en_entries_buf.extend_from_slice(&freq.to_le_bytes());
        }

        // 5. Emoji / 符号映射表
        let mut sym_sorted = input.symbols;
        sym_sorted.sort_by(|a, b| {
            a.trigger
                .cmp(&b.trigger)
                .then_with(|| b.freq.cmp(&a.freq))
                .then_with(|| a.symbol.cmp(&b.symbol))
        });
        sym_sorted.dedup_by(|a, b| a.trigger == b.trigger && a.symbol == b.symbol);
        let mut sym_entries_buf = Vec::with_capacity(sym_sorted.len() * SYMBOL_ENTRY_BYTES);
        for item in &sym_sorted {
            let (toff, tlen) = pool.intern(&item.trigger);
            let (soff, slen) = pool.intern(&item.symbol);
            sym_entries_buf.extend_from_slice(&toff.to_le_bytes());
            sym_entries_buf.extend_from_slice(&tlen.to_le_bytes());
            sym_entries_buf.extend_from_slice(&soff.to_le_bytes());
            sym_entries_buf.extend_from_slice(&slen.to_le_bytes());
            sym_entries_buf.extend_from_slice(&item.freq.to_le_bytes());
        }

        // 6. 组装全部 Section（8 字节对齐）
        let sections: Vec<(SectionKind, u32, &[u8])> = vec![
            (SectionKind::StringBlob, pool.blob.len() as u32, &pool.blob),
            (SectionKind::CharBuckets, CHAR_BUCKET_SLOTS as u32, &char_buckets_buf),
            (SectionKind::CharEntries, total_char_entries, &char_entries_buf),
            (SectionKind::PhraseLut, PREFIX_LUT_SLOTS as u32, &phrase_lut_buf),
            (SectionKind::PhraseKeys, phrase_sorted_keys.len() as u32, &phrase_keys_buf),
            (SectionKind::PhraseEntries, total_phrase_entries, &phrase_entries_buf),
            (SectionKind::JianpinLut, PREFIX_LUT_SLOTS as u32, &jp_lut_buf),
            (SectionKind::JianpinKeys, jp_sorted_keys.len() as u32, &jp_keys_buf),
            (SectionKind::JianpinEntries, total_jp_entries, &jp_entries_buf),
            (SectionKind::EnglishLut, PREFIX_LUT_SLOTS as u32, &en_lut_buf),
            (SectionKind::EnglishEntries, en_sorted.len() as u32, &en_entries_buf),
            (SectionKind::SymbolEntries, sym_sorted.len() as u32, &sym_entries_buf),
        ];

        let dir_offset = HEADER_SIZE;
        let dir_size = sections.len() * SECTION_DESC_SIZE;
        let mut cur_off = align8(dir_offset + dir_size);
        let mut descs = Vec::with_capacity(sections.len());
        for (kind, count, data) in &sections {
            descs.push((*kind as u32, *count, cur_off as u64, data.len() as u64));
            cur_off = align8(cur_off + data.len());
        }
        let total_size = cur_off;

        let mut out = vec![0u8; total_size];
        // 写 section directory
        for (i, (kind, count, off, size)) in descs.iter().enumerate() {
            let p = dir_offset + i * SECTION_DESC_SIZE;
            out[p..p + 4].copy_from_slice(&kind.to_le_bytes());
            out[p + 4..p + 8].copy_from_slice(&count.to_le_bytes());
            out[p + 8..p + 16].copy_from_slice(&off.to_le_bytes());
            out[p + 16..p + 24].copy_from_slice(&size.to_le_bytes());
        }
        // 写 section payloads
        for ((_, _, data), (_, _, off, _)) in sections.iter().zip(descs.iter()) {
            let start = *off as usize;
            out[start..start + data.len()].copy_from_slice(data);
        }

        let checksum = crc32(&out[HEADER_SIZE..]);
        let total_entries = total_char_entries as u64
            + total_phrase_entries as u64
            + en_sorted.len() as u64;

        // 写 64 字节 Header
        out[0..8].copy_from_slice(&TJDICT_MAGIC);
        out[8..12].copy_from_slice(&TJDICT_VERSION.to_le_bytes());
        out[12..16].copy_from_slice(&0u32.to_le_bytes());
        out[16..24].copy_from_slice(&(total_size as u64).to_le_bytes());
        out[24..28].copy_from_slice(&checksum.to_le_bytes());
        out[28..32].copy_from_slice(&(sections.len() as u32).to_le_bytes());
        out[32..40].copy_from_slice(&(dir_offset as u64).to_le_bytes());
        out[40..48].copy_from_slice(&total_entries.to_le_bytes());

        Ok(out)
    }

    pub fn write_to_file<P: AsRef<Path>>(input: DictBuildInput, path: P) -> Result<usize, DictError> {
        let bytes = Self::build_bytes(input)?;
        let file = File::create(path)?;
        let mut writer = BufWriter::new(file);
        writer.write_all(&bytes)?;
        writer.flush()?;
        Ok(bytes.len())
    }
}

#[inline]
fn align8(x: usize) -> usize {
    (x + 7) & !7
}

fn build_prefix_lut(sorted_keys: &[String]) -> Vec<u8> {
    let mut ranges = vec![(0u32, 0u32); PREFIX_LUT_SLOTS];
    let mut idx = 0usize;
    while idx < sorted_keys.len() {
        let bucket = prefix_lut_index(sorted_keys[idx].as_bytes());
        let start = idx as u32;
        while idx < sorted_keys.len() && prefix_lut_index(sorted_keys[idx].as_bytes()) == bucket {
            idx += 1;
        }
        ranges[bucket] = (start, idx as u32);
    }
    // 填充空桶边界，使单字母范围查询 (b0*27 ..= b0*27+26) 始终单调正确
    let mut last_end = 0u32;
    for r in &mut ranges {
        if r.0 == 0 && r.1 == 0 {
            *r = (last_end, last_end);
        } else {
            last_end = r.1;
        }
    }
    let mut buf = Vec::with_capacity(PREFIX_LUT_SLOTS * LUT_RANGE_BYTES);
    for (b, e) in ranges {
        buf.extend_from_slice(&b.to_le_bytes());
        buf.extend_from_slice(&e.to_le_bytes());
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::TjDict;
    use tj_core::SyllableTable;

    #[test]
    fn two_initial_index_retains_context_candidates_after_the_frequent_words() {
        let mut input = DictBuildInput::default();
        for i in 0..140u32 {
            input.phrases.push(RawPhraseItem {
                pinyin_key: "xiezi".into(),
                segmented_pinyin: "xie'zi".into(),
                word: format!("鞋{}", char::from_u32(0x4e00 + i).unwrap()),
                freq: 1000 - i,
                flags: WordFlags::COMMON,
                syl_count: 2,
            });
        }
        let bytes = DictBuilder::build_bytes(input).unwrap();
        let dict = TjDict::from_bytes(bytes, true).unwrap();
        let hits = dict.lookup_jianpin("xz", 140);
        assert_eq!(hits.len(), crate::CONTEXT_JIANPIN_LIMIT);
        assert_eq!(dict.lookup_jianpin("xz", 24).last().unwrap().freq, 977);
        assert!(hits.windows(2).all(|pair| pair[0].freq > pair[1].freq));
    }

    #[test]
    fn test_roundtrip_all_views() {
        let tbl = SyllableTable::global();
        let mut input = DictBuildInput::default();
        input.chars.push(RawCharItem {
            syllable: tbl.lookup("qi").unwrap(),
            word: "期".into(),
            freq: 5000,
            flags: WordFlags::COMMON,
        });
        input.chars.push(RawCharItem {
            syllable: tbl.lookup("qi").unwrap(),
            word: "其".into(),
            freq: 9000,
            flags: WordFlags::COMMON,
        });
        input.phrases.push(RawPhraseItem {
            pinyin_key: "nihao".into(),
            segmented_pinyin: "ni'hao".into(),
            word: "你好".into(),
            freq: 200000,
            flags: WordFlags::COMMON,
            syl_count: 2,
        });
        input.phrases.push(RawPhraseItem {
            pinyin_key: "beijingtianqi".into(),
            segmented_pinyin: "bei'jing'tian'qi".into(),
            word: "北京天气".into(),
            freq: 50000,
            flags: WordFlags::COMMON,
            syl_count: 4,
        });
        input.english.push(RawEnglishItem {
            lower: "rust".into(),
            display: "Rust".into(),
            freq: 80000,
        });
        input.symbols.push(RawSymbolItem {
            trigger: "你好".into(),
            symbol: "👋".into(),
            freq: 100,
        });

        let bytes = DictBuilder::build_bytes(input).unwrap();
        let dict = TjDict::from_bytes(bytes, true).unwrap();

        let qi = dict.lookup_chars(tbl.lookup("qi").unwrap(), 10);
        assert_eq!(qi.len(), 2);
        assert_eq!(qi[0].word, "其");
        assert_eq!(qi[1].word, "期");

        let ph = dict.lookup_phrase("nihao", 5);
        assert_eq!(ph.len(), 1);
        assert_eq!(ph[0].word, "你好");

        let jp = dict.lookup_jianpin("bjtq", 5);
        assert_eq!(jp.len(), 1);
        assert_eq!(jp[0].word, "北京天气");

        let en = dict.lookup_english_exact("rust").unwrap();
        assert_eq!(en.display, "Rust");

        let syms = dict.lookup_symbols("你好", 3);
        assert_eq!(syms[0].symbol, "👋");
    }
}
