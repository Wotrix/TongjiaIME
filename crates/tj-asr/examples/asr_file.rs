//! 离线识别 WAV 文件并打印耗时：
//! `cargo run --release -p tj-asr --example asr_file -- <model_dir> <wav>... [--no-punct]`

use std::path::PathBuf;
use std::time::Instant;
use tj_asr::wav::{parse_wav, resample_to_16k};
use tj_asr::XAsr;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut punct = true;
    if let Some(i) = args.iter().position(|a| a == "--no-punct") {
        punct = false;
        args.remove(i);
    }
    if args.len() < 2 {
        eprintln!("usage: asr_file <model_dir> <wav>... [--no-punct]");
        std::process::exit(2);
    }
    let model_dir = PathBuf::from(&args[0]);
    let ort_hint = std::env::current_dir().unwrap().join("data").join("neural");

    let t0 = Instant::now();
    let xasr = match XAsr::open(&model_dir, &ort_hint, 4) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("load failed: {e}");
            std::process::exit(1);
        }
    };
    println!("model loaded in {} ms", t0.elapsed().as_millis());

    for path in &args[1..] {
        let bytes = std::fs::read(path).expect("read wav");
        let wav = parse_wav(&bytes).expect("parse wav");
        let pcm = resample_to_16k(&wav.samples, wav.sample_rate);
        let secs = pcm.len() as f32 / 16_000.0;
        let t = Instant::now();
        let text = xasr.transcribe(&pcm, punct).expect("transcribe");
        println!(
            "{path}\t{secs:.2}s audio\t{} ms\t{text}",
            t.elapsed().as_millis()
        );
    }
}
