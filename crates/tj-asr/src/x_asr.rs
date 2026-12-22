//! X-ASR-zh-en 离线识别（sherpa-onnx 官方导出的 Zipformer2 Transducer 中英带标点 INT8 模型）。
//!
//! 流程：16 kHz PCM（[-1, 1] + 尾部 0.4s 静音缓冲）→ Kaldi Povey 80 维 fbank
//! → `encoder.int8.onnx` → 无状态 `decoder.onnx` + `joiner.int8.onnx` 贪心解码 → 中英混排文本整理。

use crate::fbank::{Fbank, NUM_MEL_BINS};
use crate::AsrError;
use tj_lm::ModelSession as Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const ENCODER_FILE: &str = "encoder.int8.onnx";
pub const DECODER_FILE: &str = "decoder.onnx";
pub const JOINER_FILE: &str = "joiner.int8.onnx";
pub const TOKENS_FILE: &str = "tokens.txt";

struct XAsrSessions {
    encoder: Session,
    decoder: Session,
    joiner: Session,
}

pub struct XAsr {
    sessions: Mutex<XAsrSessions>,
    tokens: Vec<String>,
    context_size: usize,
    blank_id: i32,
    fbank: Fbank,
    model_dir: PathBuf,
}

/// 判断 X-ASR 模型目录是否文件齐全。
pub fn x_asr_files_present(dir: &Path) -> bool {
    dir.join(ENCODER_FILE).is_file()
        && dir.join(DECODER_FILE).is_file()
        && dir.join(JOINER_FILE).is_file()
        && dir.join(TOKENS_FILE).is_file()
}

impl XAsr {
    /// 加载 X-ASR 三个 ONNX 会话与词表。`ort_hint_dir` 用于定位 `onnxruntime.dll`（一般为 `data/neural`）。
    pub fn open(model_dir: &Path, ort_hint_dir: &Path, threads: usize) -> Result<Self, AsrError> {
        if !x_asr_files_present(model_dir) {
            return Err(AsrError::ModelMissing(model_dir.display().to_string()));
        }
        let tokens_txt = std::fs::read_to_string(model_dir.join(TOKENS_FILE))
            .map_err(|e| AsrError::Model(format!("read tokens.txt: {e}")))?;
        let mut tokens: Vec<String> = Vec::new();
        for line in tokens_txt.lines() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            let (tok, id) = match line.rfind(' ') {
                Some(p) => (&line[..p], line[p + 1..].trim()),
                None => (line, ""),
            };
            let idx = id.parse::<usize>().unwrap_or(tokens.len());
            if tokens.len() <= idx {
                tokens.resize(idx + 1, String::new());
            }
            tokens[idx] = tok.to_string();
        }

        let env =
            tj_lm::ensure_ort_env(ort_hint_dir).map_err(|e| AsrError::Runtime(e.to_string()))?;
        // 按需打开 INT8 模型时，跳过每次加载的图重写，缩短第一条口述的等待。
        let load = |file: &str, threads: usize| {
            let builder = crate::speech_session(env, threads)?
                .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Disable)
                .map_err(|e| AsrError::Runtime(e.to_string()))?;
            crate::open_graph(builder, &model_dir.join(file))
        };
        let encoder = load(ENCODER_FILE, threads)?;
        let decoder = load(DECODER_FILE, 1)?;
        let joiner = load(JOINER_FILE, 1)?;

        let context_size = decoder
            .metadata()
            .ok()
            .and_then(|md| md.custom("context_size"))
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(2)
            .max(1);

        Ok(Self {
            sessions: Mutex::new(XAsrSessions {
                encoder,
                decoder,
                joiner,
            }),
            tokens,
            context_size,
            blank_id: 0,
            fbank: Fbank::new_povey(),
            model_dir: model_dir.to_path_buf(),
        })
    }

    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    pub fn is_mapped(&self) -> bool {
        self.sessions.lock().is_ok_and(|s| {
            s.encoder.is_mapped() && s.decoder.is_mapped() && s.joiner.is_mapped()
        })
    }

    /// 识别一段 16 kHz 单声道音频（幅度 [-1, 1]）。
    pub fn transcribe(&self, pcm_16k: &[f32], punctuate: bool) -> Result<String, AsrError> {
        if pcm_16k.len() < 400 {
            return Ok(String::new());
        }
        // 尾部追加 0.35s 零填充，确保 Zipformer 下采样后尾字完整吐出
        let mut padded = Vec::with_capacity(pcm_16k.len() + 5600);
        padded.extend_from_slice(pcm_16k);
        padded.resize(pcm_16k.len() + 5600, 0.0);

        let feats = self.fbank.compute(&padded);
        let frames = feats.len() / NUM_MEL_BINS;
        if frames == 0 {
            return Ok(String::new());
        }

        let x = Tensor::from_array((vec![1usize, frames, NUM_MEL_BINS], feats))
            .map_err(|e| AsrError::Runtime(e.to_string()))?;
        let x_lens = Tensor::from_array((vec![1usize], vec![frames as i32]))
            .map_err(|e| AsrError::Runtime(e.to_string()))?;

        let mut sess = self
            .sessions
            .lock()
            .map_err(|_| AsrError::Runtime("x-asr session poisoned".into()))?;

        // 1. Encoder 前向
        let (enc_out, enc_len, enc_dim) = {
            let outputs = sess
                .encoder
                .run(ort::inputs![
                    "x" => x,
                    "x_lens" => x_lens,
                ])
                .map_err(|e| AsrError::Runtime(format!("encoder: {e}")))?;
            let (shape, data) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| AsrError::Runtime(format!("encoder_out: {e}")))?;
            let dims: Vec<i64> = shape.iter().copied().collect();
            if dims.len() != 3 {
                return Err(AsrError::Runtime(format!(
                    "unexpected encoder_out shape {dims:?}"
                )));
            }
            let max_t = dims[1] as usize;
            let dim = dims[2] as usize;
            let valid_t = outputs[1]
                .try_extract_tensor::<i32>()
                .ok()
                .and_then(|(_, s)| s.first().copied())
                .map(|v| (v.max(0) as usize).min(max_t))
                .unwrap_or(max_t);
            (data.to_vec(), valid_t, dim)
        };

        if enc_len == 0 {
            return Ok(String::new());
        }

        // 2. 初始化无状态 Decoder 上下文 [blank, blank]
        let mut ctx = vec![self.blank_id; self.context_size];
        let mut dec_out = run_decoder(&mut sess.decoder, &ctx)?;

        // 3. 逐帧 Transducer 贪心搜索（每帧发射最多 1 个非 blank token，对齐 sherpa-onnx greedy_search）
        let mut emitted: Vec<usize> = Vec::with_capacity(64);
        for t in 0..enc_len {
            let enc_frame = &enc_out[t * enc_dim..(t + 1) * enc_dim];
            let best_id = run_joiner_argmax(&mut sess.joiner, enc_frame, &dec_out)?;
            if best_id != self.blank_id as usize && best_id != 1 {
                emitted.push(best_id);
                if self.context_size > 1 {
                    ctx.copy_within(1.., 0);
                }
                ctx[self.context_size - 1] = best_id as i32;
                dec_out = run_decoder(&mut sess.decoder, &ctx)?;
            }
        }

        let text = detokenize_bpe(&emitted, &self.tokens, punctuate);
        if punctuate {
            Ok(crate::itn::normalize_zh_numbers(&text))
        } else {
            Ok(text)
        }
    }
}

fn run_decoder(decoder: &mut Session, ctx: &[i32]) -> Result<Vec<f32>, AsrError> {
    let y = Tensor::from_array((vec![1usize, ctx.len()], ctx.to_vec()))
        .map_err(|e| AsrError::Runtime(e.to_string()))?;
    let outputs = decoder
        .run(ort::inputs!["y" => y])
        .map_err(|e| AsrError::Runtime(format!("decoder: {e}")))?;
    let (_, data) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| AsrError::Runtime(format!("decoder_out: {e}")))?;
    Ok(data.to_vec())
}

fn run_joiner_argmax(
    joiner: &mut Session,
    enc_frame: &[f32],
    dec_out: &[f32],
) -> Result<usize, AsrError> {
    let enc_t = Tensor::from_array((vec![1usize, enc_frame.len()], enc_frame.to_vec()))
        .map_err(|e| AsrError::Runtime(e.to_string()))?;
    let dec_t = Tensor::from_array((vec![1usize, dec_out.len()], dec_out.to_vec()))
        .map_err(|e| AsrError::Runtime(e.to_string()))?;
    let outputs = joiner
        .run(ort::inputs![
            "encoder_out" => enc_t,
            "decoder_out" => dec_t,
        ])
        .map_err(|e| AsrError::Runtime(format!("joiner: {e}")))?;
    let (_, logits) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| AsrError::Runtime(format!("joiner logit: {e}")))?;
    let mut best_i = 0usize;
    let mut best_v = f32::NEG_INFINITY;
    for (i, &v) in logits.iter().enumerate() {
        if v > best_v {
            best_v = v;
            best_i = i;
        }
    }
    Ok(best_i)
}

fn is_punct_char(c: char) -> bool {
    matches!(
        c,
        ',' | '.'
            | '!'
            | '?'
            | ':'
            | ';'
            | '，'
            | '。'
            | '！'
            | '？'
            | '：'
            | '；'
            | '、'
    )
}

fn is_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '\''
}

/// 将 SentencePiece BPE 序列整理为自然中英混排文本：
/// - 英文单词间保留单个空格；中文字符间不插空格；标点前不留多余空格；
/// - `punctuate == false` 时平滑剔除句中/句末标点。
pub fn detokenize_bpe(ids: &[usize], tokens: &[String], punctuate: bool) -> String {
    let mut out = String::new();
    for &id in ids {
        let Some(tok) = tokens.get(id) else { continue };
        if tok.is_empty() || (tok.starts_with('<') && tok.ends_with('>')) {
            continue;
        }
        let has_leading_space = tok.starts_with('\u{2581}');
        let piece = tok.strip_prefix('\u{2581}').unwrap_or(tok);
        if piece.is_empty() {
            continue;
        }
        if !punctuate && piece.chars().all(is_punct_char) {
            continue;
        }
        let first_ch = piece.chars().next().unwrap();
        let prev_ch = out.chars().last();
        if has_leading_space {
            if let Some(prev) = prev_ch {
                // 仅当新词是英文/数字且前面也是英文/数字或英文标点时插入空格
                let need_space = is_ascii_word(first_ch)
                    && (is_ascii_word(prev) || matches!(prev, ',' | '.' | '!' | '?' | ':' | ';'));
                if need_space {
                    out.push(' ');
                }
            }
        }
        out.push_str(piece);
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detokenize_bpe_handles_zh_en_mix_and_punctuation_toggle() {
        let vocab: Vec<String> = [
            "<blk>", "<sos/eos>", "▁我", "▁用", "▁Rust", "▁code", "▁写", "▁代码", "▁。",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let ids = [2, 3, 4, 5, 6, 7, 8];
        assert_eq!(detokenize_bpe(&ids, &vocab, true), "我用Rust code写代码。");
        assert_eq!(detokenize_bpe(&ids, &vocab, false), "我用Rust code写代码");
    }

    #[test]
    fn x_asr_transcribes_sample_wavs_if_model_present() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let model_dir = root.join("data/asr/x-asr");
        let ort_dir = root.join("data/neural");
        if !x_asr_files_present(&model_dir) || !ort_dir.join("onnxruntime.dll").is_file() {
            return;
        }
        let xasr = XAsr::open(&model_dir, &ort_dir, 4).expect("load x-asr");
        for name in ["zh.wav", "en.wav"] {
            let wav_path = root.join("data/asr/test_wavs").join(name);
            if !wav_path.is_file() {
                continue;
            }
            let bytes = std::fs::read(&wav_path).expect("read wav");
            let wav = crate::wav::parse_wav(&bytes).expect("parse wav");
            let pcm = crate::wav::resample_to_16k(&wav.samples, wav.sample_rate);
            let t0 = std::time::Instant::now();
            let text = xasr.transcribe(&pcm, true).expect("x-asr transcribe");
            let ms = t0.elapsed().as_millis();
            println!("[X-ASR] {name} ({ms} ms): {text}");
            assert!(!text.is_empty(), "{name} should produce non-empty text");
        }
    }
}
