//! Developer dictionary built from pinned public sources. The calibrated
//! release dictionary is intentionally never read or overwritten here.
use super::*;
use anyhow::{bail, ensure};

pub(super) fn compile(ice: &Path, data: &Path, out: &Path) -> Result<()> {
    ensure!(!out.exists(), "output already exists: {}", out.display());
    let mut input = DictBuildInput {
        max_entries_per_jianpin: 32,
        min_jianpin_freq: 20,
        symbols: builtin_symbols(),
        ..Default::default()
    };
    let freq: FxHashMap<_, _> = fs::read_to_string(data.join("calibrated_char_freq.tsv"))?
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some((
                fields.next()?.to_owned(),
                fields.nth(1)?.parse::<u32>().ok()?,
            ))
        })
        .collect();
    let mut readings = FxHashSet::default();
    for file in ["8105.dict.yaml", "41448.dict.yaml"] {
        for c in rime_yaml::parse_rime_char_dict(&ice.join(file), 10)? {
            if is_tombstone(c.syllable.as_str(), &c.word)
                || !readings.insert((c.syllable.0, c.word.clone()))
            {
                continue;
            }
            let weight = (c.freq / 80).clamp(10, 20_000);
            input.chars.push(RawCharItem {
                syllable: c.syllable,
                freq: freq.get(&c.word).copied().unwrap_or(weight).max(1),
                word: c.word,
                flags: WordFlags::COMMON,
            });
        }
    }
    let dicts = data.join("dicts");
    let mut files = fs::read_dir(&dicts)?
        .map(|entry| entry.map(|item| item.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    files.sort();
    let mut english = FxHashSet::default();
    let mut phrases = FxHashSet::default();
    // Prefer the project's spelling and weight when the same entry exists upstream.
    files.push(ice.join("base.dict.yaml"));
    files.push(ice.join("ext.dict.yaml"));
    files.push(ice.join("en.dict.yaml"));
    for file in files {
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if !name.ends_with(".dict.yaml") {
            continue;
        }
        if name == "en.dict.yaml" || name.ends_with("_en.dict.yaml") {
            for (lower, display, freq) in rime_yaml::parse_rime_english_dict(&file)? {
                if english.insert(lower.clone()) {
                    input.english.push(RawEnglishItem {
                        lower,
                        display,
                        freq,
                    });
                }
            }
            continue;
        }
        for e in rime_yaml::parse_rime_phrase_dict(&file, 200)? {
            if is_known_junk_phrase(&e.pinyin_key, &e.word)
                || !phrases.insert((e.pinyin_key.clone(), e.word.clone()))
            {
                continue;
            }
            input.phrases.push(RawPhraseItem {
                pinyin_key: e.pinyin_key,
                segmented_pinyin: e.segmented_pinyin,
                word: e.word,
                freq: if name == "base.dict.yaml" {
                    (e.freq / 12).clamp(240, 28_000)
                } else if name == "ext.dict.yaml" {
                    (e.freq / 12).clamp(90, 3500)
                } else {
                    e.freq.max(1)
                },
                flags: WordFlags::COMMON,
                syl_count: e.syl_count,
            });
        }
    }
    if input.chars.len() < 8000 || input.phrases.len() < 100_000 || input.english.is_empty() {
        bail!("incomplete dictionary inputs");
    }
    println!(
        "public dictionary: {} readings, {} phrases, {} English entries",
        input.chars.len(),
        input.phrases.len(),
        input.english.len()
    );
    DictBuilder::write_to_file(input, out)?;
    TjDict::open(out, false)?;
    Ok(())
}
