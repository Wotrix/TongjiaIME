use std::{env, fs, path::PathBuf};

// 高频键按首字母、长度分桶。只保存拼音，不复制汉字、词频或偏移到运行时词典。
fn main() {
    let path = PathBuf::from("../../data/tongjia.tjdict");
    println!("cargo:rerun-if-changed={}", path.display());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut buckets = vec![Vec::new(); 26 * 17];
    if path.is_file() {
        let dict = tj_dict::TjDict::open(&path, true).expect("read build dictionary");
        for (key, freq) in dict.phrase_key_frequencies() {
            if (5..=16).contains(&key.len())
                && freq >= if key.len() >= 8 { 1300 } else { 2000 }
                && key.bytes().all(|b| b.is_ascii_lowercase())
            {
                let first = (key.as_bytes()[0] - b'a') as usize;
                buckets[first * 17 + key.len()].extend_from_slice(key.as_bytes());
            }
        }
    } else {
        println!("cargo:warning=No local dictionary for multi-edit lookup; using syllable correction only");
    }
    let mut index = Vec::new();
    let mut keys = Vec::new();
    for (i, bucket) in buckets.into_iter().enumerate() {
        let len = i % 17;
        if len > 0 {
            let it = bucket.chunks_exact(len);
            assert!(it.clone().zip(it.skip(1)).all(|(a, b)| a <= b), "correction keys must be sorted");
        }
        index.extend_from_slice(&(keys.len() as u32).to_le_bytes());
        keys.extend_from_slice(&bucket);
    }
    index.extend_from_slice(&(keys.len() as u32).to_le_bytes());
    fs::write(out.join("correction.offsets"), index).unwrap();
    fs::write(out.join("correction.keys"), keys).unwrap();
}
