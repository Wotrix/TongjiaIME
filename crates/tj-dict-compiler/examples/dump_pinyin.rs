use anyhow::Result;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use tj_dict::TjDict;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let src = args.get(1).map(String::as_str).unwrap_or("data/tongjia.tjdict");
    let dst = args.get(2).map(String::as_str).unwrap_or("target/word_pinyin.tsv");
    let dict = TjDict::open(Path::new(src), false)?;
    let input = dict.export_build_input();
    let mut out = BufWriter::new(File::create(dst)?);
    writeln!(out, "word\tpinyin\tfreq")?;
    for p in &input.phrases {
        writeln!(out, "{}\t{}\t{}", p.word, p.pinyin_key, p.freq)?;
    }
    Ok(())
}