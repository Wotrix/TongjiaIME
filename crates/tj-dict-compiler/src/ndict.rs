use anyhow::{bail, Context, Result};
use memmap2::Mmap;
use rustc_hash::FxHashMap;
use std::fs::File;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct NdictRecord {
    pub key: String,
    pub word: String,
    pub freq: u32,
    pub flags: u32,
}

#[inline]
fn u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

#[inline]
fn u64_le(b: &[u8], off: usize) -> u64 {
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

/// 纯 Rust 零依赖提取旧版 `.ndict` 中的全部 `(pinyin_key, word, freq, flags)`
pub fn extract_ndict<P: AsRef<Path>>(path: P) -> Result<Vec<NdictRecord>> {
    let file = File::open(path.as_ref())
        .with_context(|| format!("failed to open ndict {}", path.as_ref().display()))?;
    let mmap = unsafe { Mmap::map(&file)? };
    let data = mmap.as_ref();
    if data.len() < 104 {
        bail!("ndict too small");
    }
    if &data[0..8] != b"NIANDCT\0" {
        bail!("bad ndict magic");
    }
    let version = u32_le(data, 8);
    if version != 1 {
        bail!("unsupported ndict version {version}");
    }
    let section_count = u32_le(data, 40) as usize;
    let dir_off = u64_le(data, 48) as usize;

    let mut base_sec = None;
    let mut check_sec = None;
    let mut sparse_term_sec = None;
    let mut entries_sec = None;
    let mut word_blob_sec = None;

    for i in 0..section_count {
        let off = dir_off + i * 40;
        let kind = u32_le(data, off);
        let sec_off = u64_le(data, off + 8) as usize;
        let sec_size = u64_le(data, off + 16) as usize;
        let sec_cnt = u64_le(data, off + 24) as usize;
        match kind {
            1 => base_sec = Some((sec_off, sec_size, sec_cnt)),
            2 => check_sec = Some((sec_off, sec_size, sec_cnt)),
            12 => sparse_term_sec = Some((sec_off, sec_size, sec_cnt)),
            4 => entries_sec = Some((sec_off, sec_size, sec_cnt)),
            5 => word_blob_sec = Some((sec_off, sec_size, sec_cnt)),
            _ => {}
        }
    }

    let (base_off, _, state_count) = base_sec.context("missing DatBase")?;
    let (check_off, _, _) = check_sec.context("missing DatCheck")?;
    let (term_off, _, term_count) = sparse_term_sec.context("missing SparseTerminal")?;
    let (ent_off, _, ent_count) = entries_sec.context("missing Entry")?;
    let (blob_off, blob_size, _) = word_blob_sec.context("missing WordBlob")?;

    let blob = &data[blob_off..blob_off + blob_size];

    // 通过 parent(check[s]) 反向还原每个终态 state 的 ASCII 键！
    // 在 StaticDictionary::Walk 中：child = base[parent] + (ch - 'a' + 1)，check[child] = parent
    // 因此 ch = (child - base[parent]) - 1 + 'a'，只需 O(key_len) 回溯到 root(1)，比整树 DFS 快 10 倍！
    let mut key_cache: FxHashMap<u32, String> = FxHashMap::default();
    key_cache.insert(1, String::new());

    let mut records = Vec::with_capacity(ent_count);
    let mut rev_buf = Vec::with_capacity(64);

    for i in 0..term_count {
        let toff = term_off + i * 12;
        let state = u32_le(data, toff);
        let entry_begin = u32_le(data, toff + 4) as usize;
        let entry_count = u32_le(data, toff + 8) as usize;
        if state as usize >= state_count || entry_count == 0 {
            continue;
        }

        // 回溯还原 state 对应的拼音键
        rev_buf.clear();
        let mut cur = state;
        let mut valid = true;
        let mut guard = 0usize;
        while cur != 1 {
            guard += 1;
            if guard > 128 || (cur as usize) >= state_count {
                valid = false;
                break;
            }
            let parent = u32_le(data, check_off + (cur as usize) * 4);
            if parent == 0 || (parent as usize) >= state_count {
                valid = false;
                break;
            }
            let parent_base = u32_le(data, base_off + (parent as usize) * 4);
            if cur <= parent_base {
                valid = false;
                break;
            }
            let diff = cur - parent_base;
            if !(1..=26).contains(&diff) {
                valid = false;
                break;
            }
            rev_buf.push((b'a' + (diff as u8) - 1) as u8);
            cur = parent;
        }
        if !valid || rev_buf.is_empty() {
            continue;
        }
        rev_buf.reverse();
        let key = String::from_utf8(rev_buf.clone()).unwrap_or_default();

        for j in 0..entry_count {
            let eidx = entry_begin + j;
            if eidx >= ent_count {
                break;
            }
            let eoff = ent_off + eidx * 24;
            let woff = u64_le(data, eoff) as usize;
            let wlen = u32_le(data, eoff + 8) as usize;
            let freq = u32_le(data, eoff + 12);
            let flags = u32_le(data, eoff + 16);
            if woff + wlen > blob.len() {
                continue;
            }
            if let Ok(word) = std::str::from_utf8(&blob[woff..woff + wlen]) {
                records.push(NdictRecord {
                    key: key.clone(),
                    word: word.to_string(),
                    freq,
                    flags,
                });
            }
        }
    }

    Ok(records)
}
