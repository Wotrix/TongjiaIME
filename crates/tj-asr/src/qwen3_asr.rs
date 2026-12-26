//! Qwen3-ASR 离线语音识别（兼容 sherpa-onnx 导出的 `Qwen3-ASR-0.6B` INT8 ONNX 模型）。
//!
//! 流程：16 kHz PCM → Whisper 128 维 log-mel（居中 STFT + Slaney 滤波器组 + Whisper 归一化）
//! → `conv_frontend.onnx` → `encoder.int8.onnx` → `decoder.int8.onnx`（固定长度 KV-Cache 贪心解码）
//! → Qwen3 Byte-Level BPE 解码与 `<asr_text>` 清洗。

use crate::whisper_fbank::{WhisperFbank, WHISPER_MEL_BINS};
use crate::AsrError;
use ort::session::SessionInputValue;
use ort::value::{Tensor, TensorElementType, TensorRef};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tj_lm::ModelSession as Session;

pub const CONV_FRONTEND_FILE: &str = "conv_frontend.onnx";
pub const ENCODER_FILE: &str = "encoder.int8.onnx";
pub const DECODER_FILE: &str = "decoder.int8.onnx";
pub const TOKENIZER_DIR: &str = "tokenizer";
const VOCAB_FILE: &str = "vocab.json";
const MERGES_FILE: &str = "merges.txt";
const TOKENIZER_CONFIG_FILE: &str = "tokenizer_config.json";

const QWEN3_CHUNK_SIZE: usize = 100;
const DEFAULT_MAX_NEW_TOKENS: usize = 128;
const LOOP_WINDOW: usize = 64;
const LOOP_MAX_DISTINCT: usize = 3;

/// 判断 Qwen3-ASR 模型目录是否文件齐全。
pub fn qwen3_asr_files_present(dir: &Path) -> bool {
    let tok = dir.join(TOKENIZER_DIR);
    dir.join(CONV_FRONTEND_FILE).is_file()
        && dir.join(ENCODER_FILE).is_file()
        && dir.join(DECODER_FILE).is_file()
        && tok.join(VOCAB_FILE).is_file()
        && tok.join(MERGES_FILE).is_file()
        && tok.join(TOKENIZER_CONFIG_FILE).is_file()
}

/// 统计目录内 Qwen3-ASR 权重总字节数（包含可选 `.data` 外部权重文件）。
pub fn qwen3_asr_total_bytes(dir: &Path) -> u64 {
    let candidates = [
        CONV_FRONTEND_FILE,
        ENCODER_FILE,
        DECODER_FILE,
        "encoder.int8.onnx.data",
        "decoder.int8.onnx.data",
    ];
    candidates
        .iter()
        .filter_map(|name| std::fs::metadata(dir.join(name)).ok())
        .map(|m| m.len())
        .sum()
}

struct Qwen3Sessions {
    conv: Session,
    encoder: Session,
    decoder: Session,
}

struct DecoderMeta {
    input_names: Vec<String>,
    num_layers: usize,
    max_total_len: usize,
    kv_heads: usize,
    head_dim: usize,
    kv_is_u16: bool,
}

pub struct Qwen3Asr {
    sessions: Mutex<Qwen3Sessions>,
    conv_in_name: String,
    enc_in_names: [String; 2],
    dec_meta: DecoderMeta,
    tokenizer: Qwen3Tokenizer,
    fbank: WhisperFbank,
    audio_pad_ids: Vec<i64>,
    prompt_ids_after: Vec<i64>,
    asr_text_token_id: i64,
    eos_token_id: i64,
    endoftext_token_id: Option<i64>,
    default_control_tokens: String,
    model_dir: PathBuf,
}

impl Qwen3Asr {
    /// 加载 Qwen3-ASR 三个 ONNX 会话与 Byte-Level BPE 分词器。
    pub fn open(model_dir: &Path, ort_hint_dir: &Path, threads: usize) -> Result<Self, AsrError> {
        if !qwen3_asr_files_present(model_dir) {
            return Err(AsrError::ModelMissing(model_dir.display().to_string()));
        }

        let tokenizer = Qwen3Tokenizer::load(&model_dir.join(TOKENIZER_DIR))?;

        let env =
            tj_lm::ensure_ort_env(ort_hint_dir).map_err(|e| AsrError::Runtime(e.to_string()))?;

        let load_sess = |file: &str, n_threads: usize| -> Result<Session, AsrError> {
            let builder = crate::speech_session(env, n_threads)?
                .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Disable)
                .map_err(|e| AsrError::Runtime(e.to_string()))?;
            crate::open_graph(builder, &model_dir.join(file))
        };

        let conv = load_sess(CONV_FRONTEND_FILE, threads.min(4))?;
        let encoder = load_sess(ENCODER_FILE, threads)?;
        let decoder = load_sess(DECODER_FILE, threads)?;

        let conv_in_name = conv
            .inputs()
            .first()
            .map(|o| o.name().to_string())
            .ok_or_else(|| AsrError::Model("conv_frontend missing input".into()))?;

        if encoder.inputs().len() != 2 {
            return Err(AsrError::Model(format!(
                "encoder expects 2 inputs, got {}",
                encoder.inputs().len()
            )));
        }
        let enc_in_names = [
            encoder.inputs()[0].name().to_string(),
            encoder.inputs()[1].name().to_string(),
        ];

        let dec_outputs_len = decoder.outputs().len();
        if dec_outputs_len < 3 || (dec_outputs_len - 1) % 2 != 0 {
            return Err(AsrError::Model(format!(
                "decoder outputs count invalid: {dec_outputs_len}"
            )));
        }
        let num_layers = (dec_outputs_len - 1) / 2;
        let dec_inputs = decoder.inputs();
        if dec_inputs.len() != 4 + 2 * num_layers {
            return Err(AsrError::Model(format!(
                "decoder inputs mismatch: expected {}, got {}",
                4 + 2 * num_layers,
                dec_inputs.len()
            )));
        }

        let past_key_dtype = dec_inputs[4].dtype();
        let past_key_shape = past_key_dtype
            .tensor_shape()
            .ok_or_else(|| AsrError::Model("decoder past_key is not a tensor".into()))?;
        if past_key_shape.len() < 4 {
            return Err(AsrError::Model(format!(
                "decoder past_key shape invalid: {past_key_shape:?}"
            )));
        }
        let max_total_len = if past_key_shape[1] > 0 {
            past_key_shape[1] as usize
        } else {
            512
        };
        let kv_heads = past_key_shape[2].max(1) as usize;
        let head_dim = past_key_shape[3].max(1) as usize;
        let kv_is_u16 = match past_key_dtype.tensor_type() {
            Some(TensorElementType::Float32) => false,
            Some(TensorElementType::Uint16) => true,
            other => {
                return Err(AsrError::Model(format!(
                    "unsupported decoder past_key tensor dtype: {other:?}"
                )));
            }
        };

        let dec_meta = DecoderMeta {
            input_names: dec_inputs.iter().map(|o| o.name().to_string()).collect(),
            num_layers,
            max_total_len,
            kv_heads,
            head_dim,
            kv_is_u16,
        };

        let audio_pad_ids = tokenizer.encode("<|audio_pad|>");
        if audio_pad_ids.is_empty() {
            return Err(AsrError::Model(
                "tokenizer failed to encode <|audio_pad|>".into(),
            ));
        }
        let prompt_ids_after = tokenizer.encode("<|audio_end|><|im_end|>\n<|im_start|>assistant\n");
        let asr_text_token_id = tokenizer
            .token_id("<asr_text>")
            .ok_or_else(|| AsrError::Model("tokenizer missing <asr_text>".into()))?;
        let eos_token_id = tokenizer
            .token_id("<|im_end|>")
            .ok_or_else(|| AsrError::Model("tokenizer missing <|im_end|>".into()))?;
        let endoftext_token_id = tokenizer.token_id("<|endoftext|>");

        let default_control_tokens = if tokenizer.token_id("<digits>").is_some()
            && tokenizer.token_id("<nofiller>").is_some()
            && tokenizer.token_id("<verbatim>").is_some()
        {
            "<digits><nofiller><verbatim>".to_string()
        } else {
            String::new()
        };

        Ok(Self {
            sessions: Mutex::new(Qwen3Sessions {
                conv,
                encoder,
                decoder,
            }),
            conv_in_name,
            enc_in_names,
            dec_meta,
            tokenizer,
            fbank: WhisperFbank::new(),
            audio_pad_ids,
            prompt_ids_after,
            asr_text_token_id,
            eos_token_id,
            endoftext_token_id,
            default_control_tokens,
            model_dir: model_dir.to_path_buf(),
        })
    }

    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    pub fn is_mapped(&self) -> bool {
        self.sessions.lock().is_ok_and(|s| {
            s.conv.is_mapped() && s.encoder.is_mapped() && s.decoder.is_mapped()
        })
    }

    /// 识别一段 16 kHz 单声道音频（幅度 [-1, 1]）。
    /// - `language`：可选语言提示，如 `"zh"` / `"en"` / `"yue"` / `"ja"` / `"ko"` / `"auto"`；
    /// - `hotwords`：可选专词列表（注入 system prompt 提升专名召回）。
    pub fn transcribe(
        &self,
        pcm_16k: &[f32],
        punctuate: bool,
        language: &str,
        hotwords: &[String],
    ) -> Result<String, AsrError> {
        if pcm_16k.len() < 320 {
            return Ok(String::new());
        }
        let (feats, feat_frames) = self.fbank.compute(pcm_16k);
        if feat_frames < 2 {
            return Ok(String::new());
        }

        let mut sess = self
            .sessions
            .lock()
            .map_err(|_| AsrError::Runtime("qwen3-asr session poisoned".into()))?;

        // 1. Conv frontend: [1, feat_frames, 128] -> [1, conv_frames, conv_dim]
        let (conv_data, conv_frames, conv_dim) = {
            let conv_in = Tensor::from_array((vec![1usize, feat_frames, WHISPER_MEL_BINS], feats))
                .map_err(|e| AsrError::Runtime(e.to_string()))?;
            let inputs: Vec<(Cow<'_, str>, SessionInputValue<'_>)> =
                vec![(Cow::Borrowed(self.conv_in_name.as_str()), conv_in.into())];
            let outputs = sess
                .conv
                .run(inputs)
                .map_err(|e| AsrError::Runtime(format!("qwen3 conv_frontend: {e}")))?;
            let (shape, data) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| AsrError::Runtime(format!("qwen3 conv_out: {e}")))?;
            if shape.len() != 3 || shape[1] <= 0 || shape[2] <= 0 {
                return Ok(String::new());
            }
            (data.to_vec(), shape[1] as usize, shape[2] as usize)
        };

        // 2. Audio encoder: conv_out + bool mask -> audio_features [1, A, H]
        let expected_audio_tokens = feat_to_audio_tokens_len(feat_frames, QWEN3_CHUNK_SIZE);
        let valid_frames = expected_audio_tokens.min(conv_frames);
        if valid_frames == 0 {
            return Ok(String::new());
        }
        let mut mask_vec = vec![false; conv_frames];
        mask_vec[..valid_frames].fill(true);

        let (mut audio_feats, mut audio_len, hidden_dim) = {
            let conv_t = Tensor::from_array((vec![1usize, conv_frames, conv_dim], conv_data))
                .map_err(|e| AsrError::Runtime(e.to_string()))?;
            let mask_t = Tensor::from_array((vec![1usize, conv_frames], mask_vec))
                .map_err(|e| AsrError::Runtime(e.to_string()))?;
            let inputs: Vec<(Cow<'_, str>, SessionInputValue<'_>)> = vec![
                (Cow::Borrowed(self.enc_in_names[0].as_str()), conv_t.into()),
                (Cow::Borrowed(self.enc_in_names[1].as_str()), mask_t.into()),
            ];
            let outputs = sess
                .encoder
                .run(inputs)
                .map_err(|e| AsrError::Runtime(format!("qwen3 encoder: {e}")))?;
            let (shape, data) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| AsrError::Runtime(format!("qwen3 audio_features: {e}")))?;
            if shape.len() != 3 || shape[1] <= 0 || shape[2] <= 0 {
                return Ok(String::new());
            }
            (data.to_vec(), shape[1] as usize, shape[2] as usize)
        };

        // 3. 裁掉末尾全零静音帧，避免全静音触发模型幻觉
        let trimmed_len = trim_audio_feature_len(&audio_feats, audio_len, hidden_dim);
        if trimmed_len == 0 {
            return Ok(String::new());
        }
        if trimmed_len < audio_len {
            audio_feats.truncate(trimmed_len * hidden_dim);
            audio_len = trimmed_len;
        }
        let mut audio_token_len = valid_frames.min(audio_len);

        // 4. 构造 Qwen3 Chat Prompt
        let lang_hint = map_qwen3_language(language);
        let hw_joined = hotwords
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .take(24)
            .collect::<Vec<_>>()
            .join(" ");
        let (mut source_ids, before_len) = self.build_source_ids(&hw_joined, lang_hint, audio_token_len);

        let max_seq_len = self.dec_meta.max_total_len;
        if source_ids.len() > max_seq_len {
            let one_pad = self.audio_pad_ids.len().max(1);
            let after_len = source_ids
                .len()
                .saturating_sub(before_len + audio_token_len * one_pad);
            let budget = max_seq_len.saturating_sub(before_len + after_len);
            let keep_audio = budget / one_pad;
            if keep_audio == 0 {
                return Ok(String::new());
            }
            let ids_before = source_ids[..before_len].to_vec();
            let ids_after = source_ids[source_ids.len() - after_len..].to_vec();
            source_ids.clear();
            source_ids.extend_from_slice(&ids_before);
            for _ in 0..keep_audio {
                source_ids.extend_from_slice(&self.audio_pad_ids);
            }
            source_ids.extend_from_slice(&ids_after);
            audio_token_len = keep_audio;
            audio_feats.truncate(keep_audio * hidden_dim);
            audio_len = keep_audio;
        }
        let _ = audio_token_len;

        // 5. 初始化固定长度 KV-Cache
        let num_layers = self.dec_meta.num_layers;
        let kv_heads = self.dec_meta.kv_heads;
        let head_dim = self.dec_meta.head_dim;
        let kv_stride_pos = kv_heads * head_dim;
        let kv_buf_len = max_seq_len * kv_stride_pos;
        let mut kv_cache = if self.dec_meta.kv_is_u16 {
            KvCache::U16(vec![(vec![0u16; kv_buf_len], vec![0u16; kv_buf_len]); num_layers])
        } else {
            KvCache::F32(vec![(vec![0.0f32; kv_buf_len], vec![0.0f32; kv_buf_len]); num_layers])
        };

        // 6. Prefill
        let context_len = source_ids.len();
        let prefill_pos: Vec<i64> = (0..context_len as i64).collect();
        let prefill_mask = vec![1i64; context_len];
        let (first_token, second_best) = run_decoder_step(
            &mut sess.decoder,
            &self.dec_meta,
            &source_ids,
            &audio_feats,
            audio_len,
            hidden_dim,
            &prefill_mask,
            &prefill_pos,
            &mut kv_cache,
        )?;

        let mut next_id = first_token;
        if self.is_end_token(next_id) {
            // 与 sherpa-onnx 对齐：首步预测 EOS 时尝试次优 token，仍为 EOS 则判空
            next_id = second_best;
            if self.is_end_token(next_id) {
                return Ok(String::new());
            }
        }

        let mut generated = Vec::with_capacity(DEFAULT_MAX_NEW_TOKENS);
        generated.push(next_id);
        let mut cur_len = context_len;

        // 7. 自回归逐 token 贪心解码
        for _step in 1..DEFAULT_MAX_NEW_TOKENS {
            if cur_len >= max_seq_len {
                break;
            }
            let one_id = [next_id];
            let one_mask = [1i64];
            let one_pos = [cur_len as i64];
            let (tok, _) = run_decoder_step(
                &mut sess.decoder,
                &self.dec_meta,
                &one_id,
                &audio_feats,
                audio_len,
                hidden_dim,
                &one_mask,
                &one_pos,
                &mut kv_cache,
            )?;
            if self.is_end_token(tok) {
                break;
            }
            generated.push(tok);
            next_id = tok;
            cur_len += 1;

            if is_degenerate_repetition(&generated) {
                trim_degenerate_tail(&mut generated);
                break;
            }
        }

        // 8. 剥离 `language xxx<asr_text>` 元数据前缀并解码为 UTF-8 文本
        let cleaned_ids = self.strip_asr_header(&generated);
        let mut text = self
            .tokenizer
            .decode(cleaned_ids)
            .replace('\u{FFFD}', "");
        text = text.trim().to_string();
        if text.is_empty() {
            return Ok(String::new());
        }
        if !punctuate {
            text = strip_punctuation(&text);
            Ok(text)
        } else {
            Ok(crate::itn::normalize_zh_numbers(&text))
        }
    }

    fn is_end_token(&self, id: i64) -> bool {
        id == self.eos_token_id || self.endoftext_token_id == Some(id)
    }

    fn build_source_ids(
        &self,
        hotwords: &str,
        language: Option<&str>,
        audio_token_len: usize,
    ) -> (Vec<i64>, usize) {
        let sys_text = if self.default_control_tokens.is_empty()
            || hotwords.contains("<digits>")
            || hotwords.contains("<nodigits>")
        {
            hotwords.to_string()
        } else {
            format!("{}{}", self.default_control_tokens, hotwords)
        };
        let before_str = format!(
            "<|im_start|>system\n{sys_text}<|im_end|>\n<|im_start|>user\n<|audio_start|>"
        );
        let before_ids = self.tokenizer.encode(&before_str);
        let before_len = before_ids.len();

        let mut after_ids = self.prompt_ids_after.clone();
        if let Some(lang) = language {
            let lang_ids = self.tokenizer.encode(&format!("language {lang}"));
            after_ids.extend_from_slice(&lang_ids);
            after_ids.push(self.asr_text_token_id);
        }

        let mut out = Vec::with_capacity(
            before_ids.len() + audio_token_len * self.audio_pad_ids.len() + after_ids.len(),
        );
        out.extend_from_slice(&before_ids);
        for _ in 0..audio_token_len {
            out.extend_from_slice(&self.audio_pad_ids);
        }
        out.extend_from_slice(&after_ids);
        (out, before_len)
    }

    fn strip_asr_header<'a>(&self, generated: &'a [i64]) -> &'a [i64] {
        let window = generated.len().min(16);
        if let Some(pos) = generated[..window]
            .iter()
            .position(|&id| id == self.asr_text_token_id)
        {
            if pos > 0 {
                let prefix = self.tokenizer.decode(&generated[..=pos]);
                if prefix.starts_with("language ") && prefix.ends_with("<asr_text>") {
                    return &generated[pos + 1..];
                }
            } else {
                return &generated[1..];
            }
        }
        generated
    }
}

enum KvCache {
    F32(Vec<(Vec<f32>, Vec<f32>)>),
    U16(Vec<(Vec<u16>, Vec<u16>)>),
}

#[allow(clippy::too_many_arguments)]
fn run_decoder_step(
    decoder: &mut Session,
    meta: &DecoderMeta,
    input_ids: &[i64],
    audio_feats: &[f32],
    audio_len: usize,
    hidden_dim: usize,
    attention_mask: &[i64],
    cache_position: &[i64],
    kv_cache: &mut KvCache,
) -> Result<(i64, i64), AsrError> {
    let seq_len = input_ids.len();
    let ids_t = TensorRef::from_array_view(([1usize, seq_len], input_ids))
        .map_err(|e| AsrError::Runtime(e.to_string()))?;
    let af_t = TensorRef::from_array_view(([1usize, audio_len, hidden_dim], audio_feats))
        .map_err(|e| AsrError::Runtime(e.to_string()))?;
    let mask_t = TensorRef::from_array_view(([1usize, seq_len], attention_mask))
        .map_err(|e| AsrError::Runtime(e.to_string()))?;
    let pos_t = TensorRef::from_array_view(([seq_len], cache_position))
        .map_err(|e| AsrError::Runtime(e.to_string()))?;

    let kv_shape = [1usize, meta.max_total_len, meta.kv_heads, meta.head_dim];
    let pos0 = cache_position[0].max(0) as usize;
    let stride_pos = meta.kv_heads * meta.head_dim;

    match kv_cache {
        KvCache::F32(layers) => {
            let (best, second, deltas) = {
                let mut inputs: Vec<(Cow<'_, str>, SessionInputValue<'_>)> =
                    Vec::with_capacity(4 + 2 * meta.num_layers);
                inputs.push((Cow::Borrowed(meta.input_names[0].as_str()), ids_t.into()));
                inputs.push((Cow::Borrowed(meta.input_names[1].as_str()), af_t.into()));
                inputs.push((Cow::Borrowed(meta.input_names[2].as_str()), mask_t.into()));
                inputs.push((Cow::Borrowed(meta.input_names[3].as_str()), pos_t.into()));
                for (i, (k, v)) in layers.iter().enumerate() {
                    let kt = TensorRef::from_array_view((kv_shape, k.as_slice()))
                        .map_err(|e| AsrError::Runtime(e.to_string()))?;
                    let vt = TensorRef::from_array_view((kv_shape, v.as_slice()))
                        .map_err(|e| AsrError::Runtime(e.to_string()))?;
                    inputs.push((
                        Cow::Borrowed(meta.input_names[4 + 2 * i].as_str()),
                        kt.into(),
                    ));
                    inputs.push((
                        Cow::Borrowed(meta.input_names[4 + 2 * i + 1].as_str()),
                        vt.into(),
                    ));
                }
                let outputs = decoder
                    .run(inputs)
                    .map_err(|e| AsrError::Runtime(format!("qwen3 decoder: {e}")))?;
                let (best, second) = extract_top2_from_logits(&outputs[0], seq_len - 1)?;
                let mut deltas = Vec::with_capacity(meta.num_layers);
                for i in 0..meta.num_layers {
                    let (ks, kd) = outputs[1 + 2 * i]
                        .try_extract_tensor::<f32>()
                        .map_err(|e| AsrError::Runtime(format!("qwen3 kv_k[{i}]: {e}")))?;
                    let (_vs, vd) = outputs[1 + 2 * i + 1]
                        .try_extract_tensor::<f32>()
                        .map_err(|e| AsrError::Runtime(format!("qwen3 kv_v[{i}]: {e}")))?;
                    let delta_s = ks.get(1).copied().unwrap_or(0).max(0) as usize;
                    deltas.push((delta_s, kd.to_vec(), vd.to_vec()));
                }
                (best, second, deltas)
            };
            for (layer, (delta_s, kd, vd)) in layers.iter_mut().zip(deltas.into_iter()) {
                let copy_s = seq_len
                    .min(delta_s)
                    .min(meta.max_total_len.saturating_sub(pos0));
                if copy_s > 0 {
                    let n_elems = copy_s * stride_pos;
                    let off = pos0 * stride_pos;
                    layer.0[off..off + n_elems].copy_from_slice(&kd[..n_elems]);
                    layer.1[off..off + n_elems].copy_from_slice(&vd[..n_elems]);
                }
            }
            Ok((best, second))
        }
        KvCache::U16(layers) => {
            let (best, second, deltas) = {
                let mut inputs: Vec<(Cow<'_, str>, SessionInputValue<'_>)> =
                    Vec::with_capacity(4 + 2 * meta.num_layers);
                inputs.push((Cow::Borrowed(meta.input_names[0].as_str()), ids_t.into()));
                inputs.push((Cow::Borrowed(meta.input_names[1].as_str()), af_t.into()));
                inputs.push((Cow::Borrowed(meta.input_names[2].as_str()), mask_t.into()));
                inputs.push((Cow::Borrowed(meta.input_names[3].as_str()), pos_t.into()));
                for (i, (k, v)) in layers.iter().enumerate() {
                    let kt = TensorRef::from_array_view((kv_shape, k.as_slice()))
                        .map_err(|e| AsrError::Runtime(e.to_string()))?;
                    let vt = TensorRef::from_array_view((kv_shape, v.as_slice()))
                        .map_err(|e| AsrError::Runtime(e.to_string()))?;
                    inputs.push((
                        Cow::Borrowed(meta.input_names[4 + 2 * i].as_str()),
                        kt.into(),
                    ));
                    inputs.push((
                        Cow::Borrowed(meta.input_names[4 + 2 * i + 1].as_str()),
                        vt.into(),
                    ));
                }
                let outputs = decoder
                    .run(inputs)
                    .map_err(|e| AsrError::Runtime(format!("qwen3 decoder: {e}")))?;
                let (best, second) = extract_top2_from_logits(&outputs[0], seq_len - 1)?;
                let mut deltas = Vec::with_capacity(meta.num_layers);
                for i in 0..meta.num_layers {
                    let (ks, kd) = outputs[1 + 2 * i]
                        .try_extract_tensor::<u16>()
                        .map_err(|e| AsrError::Runtime(format!("qwen3 kv_k[{i}]: {e}")))?;
                    let (_vs, vd) = outputs[1 + 2 * i + 1]
                        .try_extract_tensor::<u16>()
                        .map_err(|e| AsrError::Runtime(format!("qwen3 kv_v[{i}]: {e}")))?;
                    let delta_s = ks.get(1).copied().unwrap_or(0).max(0) as usize;
                    deltas.push((delta_s, kd.to_vec(), vd.to_vec()));
                }
                (best, second, deltas)
            };
            for (layer, (delta_s, kd, vd)) in layers.iter_mut().zip(deltas.into_iter()) {
                let copy_s = seq_len
                    .min(delta_s)
                    .min(meta.max_total_len.saturating_sub(pos0));
                if copy_s > 0 {
                    let n_elems = copy_s * stride_pos;
                    let off = pos0 * stride_pos;
                    layer.0[off..off + n_elems].copy_from_slice(&kd[..n_elems]);
                    layer.1[off..off + n_elems].copy_from_slice(&vd[..n_elems]);
                }
            }
            Ok((best, second))
        }
    }
}

fn extract_top2_from_logits(
    logits_val: &ort::value::DynValue,
    time_idx: usize,
) -> Result<(i64, i64), AsrError> {
    if let Ok((shape, data)) = logits_val.try_extract_tensor::<f32>() {
        if shape.len() < 3 || shape[1] <= 0 || shape[2] <= 0 {
            return Err(AsrError::Runtime(format!("invalid logits shape {shape:?}")));
        }
        let t = time_idx.min(shape[1] as usize - 1);
        let vocab = shape[2] as usize;
        let row = &data[t * vocab..(t + 1) * vocab];
        return Ok(argmax_top2_f32(row));
    }
    if let Ok((shape, data)) = logits_val.try_extract_tensor::<u16>() {
        if shape.len() < 3 || shape[1] <= 0 || shape[2] <= 0 {
            return Err(AsrError::Runtime(format!("invalid logits shape {shape:?}")));
        }
        let t = time_idx.min(shape[1] as usize - 1);
        let vocab = shape[2] as usize;
        let row = &data[t * vocab..(t + 1) * vocab];
        let mut best = (0i64, f32::NEG_INFINITY);
        let mut second = (0i64, f32::NEG_INFINITY);
        for (i, &bits) in row.iter().enumerate() {
            let v = f16_bits_to_f32(bits);
            if !v.is_finite() {
                continue;
            }
            if v > best.1 {
                second = best;
                best = (i as i64, v);
            } else if v > second.1 {
                second = (i as i64, v);
            }
        }
        return Ok((best.0, second.0));
    }
    Err(AsrError::Runtime("unsupported logits tensor dtype".into()))
}

fn argmax_top2_f32(row: &[f32]) -> (i64, i64) {
    let mut best = (0i64, f32::NEG_INFINITY);
    let mut second = (0i64, f32::NEG_INFINITY);
    for (i, &v) in row.iter().enumerate() {
        if !v.is_finite() {
            continue;
        }
        if v > best.1 {
            second = best;
            best = (i as i64, v);
        } else if v > second.1 {
            second = (i as i64, v);
        }
    }
    (best.0, second.0)
}

#[inline]
fn f16_bits_to_f32(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = (h >> 10) & 0x1F;
    let mant = (h & 0x03FF) as u32;
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = 127 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            sign | ((e as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7F80_0000 | (mant << 13)
    } else {
        sign | (((exp as u32) + 112) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

/// 与 `sherpa-onnx` `FeatToAudioTokensLen` 完全一致的 3×stride-2 卷积帧数公式。
pub(crate) fn feat_to_audio_tokens_len(feat_len: usize, chunk_size: usize) -> usize {
    if feat_len == 0 || chunk_size == 0 {
        return 0;
    }
    let conv_3x = |n: usize| -> usize {
        let x = (n + 1) / 2;
        let x = (x + 1) / 2;
        (x + 1) / 2
    };
    let after_cnn = |n: usize| -> usize {
        if n == 0 {
            return 0;
        }
        let x = (n - 1) / 2 + 1;
        let x = (x - 1) / 2 + 1;
        (x - 1) / 2 + 1
    };
    let full = feat_len / chunk_size;
    let rem = feat_len % chunk_size;
    let mut out = full * conv_3x(chunk_size);
    if rem > 0 {
        out += after_cnn(rem);
    }
    out
}

fn trim_audio_feature_len(feats: &[f32], frames: usize, hidden: usize) -> usize {
    const EPS: f32 = 1e-6;
    for a in (0..frames).rev() {
        let slice = &feats[a * hidden..(a + 1) * hidden];
        if slice.iter().any(|v| v.abs() > EPS) {
            return a + 1;
        }
    }
    0
}

fn is_degenerate_repetition(ids: &[i64]) -> bool {
    if ids.len() < LOOP_WINDOW {
        return false;
    }
    let mut distinct = [0i64; LOOP_MAX_DISTINCT];
    let mut count = 0usize;
    for &id in &ids[ids.len() - LOOP_WINDOW..] {
        if distinct[..count].contains(&id) {
            continue;
        }
        if count == LOOP_MAX_DISTINCT {
            return false;
        }
        distinct[count] = id;
        count += 1;
    }
    true
}

fn trim_degenerate_tail(ids: &mut Vec<i64>) {
    if ids.len() < LOOP_WINDOW {
        return;
    }
    let window_start = ids.len() - LOOP_WINDOW;
    let mut distinct = [0i64; LOOP_MAX_DISTINCT];
    let mut count = 0usize;
    for &id in &ids[window_start..] {
        if !distinct[..count].contains(&id) && count < LOOP_MAX_DISTINCT {
            distinct[count] = id;
            count += 1;
        }
    }
    let mut keep = ids.len();
    while keep > window_start && distinct[..count].contains(&ids[keep - 1]) {
        keep -= 1;
    }
    ids.truncate(keep);
}

fn map_qwen3_language(lang: &str) -> Option<&'static str> {
    match lang.trim().to_ascii_lowercase().as_str() {
        "zh" => Some("Chinese"),
        "en" => Some("English"),
        "yue" => Some("Cantonese"),
        "ja" => Some("Japanese"),
        "ko" => Some("Korean"),
        "fr" => Some("French"),
        "de" => Some("German"),
        _ => None, // "auto" 或未指定时让模型自动检测语言
    }
}

fn strip_punctuation(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            !matches!(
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
                    | '、'
                    | '：'
                    | '；'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
            )
        })
        .collect::<String>()
        .trim()
        .to_string()
}

// ============================================================================
// Qwen3 Byte-Level BPE 分词器（与 sherpa-onnx `qwen-asr-tokenizer.cc` 严格对齐）
// ============================================================================

struct Qwen3Tokenizer {
    token2id: FxHashMap<String, i64>,
    id2token: Vec<String>,
    special_token_set: FxHashSet<String>,
    special_tokens: Vec<(String, i64)>,
    merges_rank: FxHashMap<(String, String), usize>,
    byte_to_unicode: [String; 256],
    unicode_to_byte: FxHashMap<char, u8>,
    unk_token_id: Option<i64>,
}

impl Qwen3Tokenizer {
    fn load(dir: &Path) -> Result<Self, AsrError> {
        let vocab_raw = std::fs::read_to_string(dir.join(VOCAB_FILE))
            .map_err(|e| AsrError::Model(format!("read vocab.json: {e}")))?;
        let merges_raw = std::fs::read_to_string(dir.join(MERGES_FILE)).unwrap_or_default();
        let config_raw = std::fs::read_to_string(dir.join(TOKENIZER_CONFIG_FILE)).unwrap_or_default();
        Self::from_contents(&vocab_raw, &merges_raw, &config_raw)
    }

    fn from_contents(
        vocab_raw: &str,
        merges_raw: &str,
        config_raw: &str,
    ) -> Result<Self, AsrError> {
        let vocab_json: serde_json::Value = serde_json::from_str(vocab_raw)
            .map_err(|e| AsrError::Model(format!("parse vocab.json: {e}")))?;
        let vocab_obj = vocab_json
            .as_object()
            .ok_or_else(|| AsrError::Model("vocab.json is not an object".into()))?;

        let mut token2id: FxHashMap<String, i64> = FxHashMap::default();
        token2id.reserve(vocab_obj.len() + 64);
        let mut max_id = 0usize;
        for (tok, val) in vocab_obj {
            if let Some(id) = val.as_i64() {
                if id >= 0 {
                    token2id.insert(tok.clone(), id);
                    max_id = max_id.max(id as usize);
                }
            }
        }
        let mut id2token = vec![String::new(); max_id + 1];
        for (tok, &id) in &token2id {
            id2token[id as usize] = tok.clone();
        }

        let mut special_token_set: FxHashSet<String> = FxHashSet::default();
        if let Ok(cfg_json) = serde_json::from_str::<serde_json::Value>(config_raw) {
            if let Some(added) = cfg_json
                .get("added_tokens_decoder")
                .and_then(|v| v.as_object())
            {
                for (id_str, item) in added {
                    let Some(obj) = item.as_object() else {
                        continue;
                    };
                    let Some(content) = obj.get("content").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    if content.is_empty() {
                        continue;
                    }
                    let id = obj
                        .get("id")
                        .and_then(|v| v.as_i64())
                        .or_else(|| id_str.parse::<i64>().ok());
                    let Some(id) = id.filter(|&v| v >= 0) else {
                        continue;
                    };
                    let uid = id as usize;
                    if uid >= id2token.len() {
                        id2token.resize(uid + 1, String::new());
                    }
                    id2token[uid] = content.to_string();
                    token2id.insert(content.to_string(), id);
                    if obj.get("special").and_then(|v| v.as_bool()) == Some(true) {
                        special_token_set.insert(content.to_string());
                    }
                }
            }
        }

        let mut merges_rank: FxHashMap<(String, String), usize> = FxHashMap::default();
        let mut rank = 0usize;
        for line in merges_raw.lines() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut it = line.split_whitespace();
            if let (Some(l), Some(r)) = (it.next(), it.next()) {
                merges_rank.insert((l.to_string(), r.to_string()), rank);
                rank += 1;
            }
        }

        let mut special_tokens: Vec<(String, i64)> = token2id
            .iter()
            .filter(|(k, _)| has_pipe_special(k) || special_token_set.contains(*k))
            .map(|(k, &v)| (k.clone(), v))
            .collect();
        special_tokens.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

        let (byte_to_unicode, unicode_to_byte) = build_byte_unicode_maps();
        let unk_token_id = token2id
            .get("<unk>")
            .or_else(|| token2id.get("<|unk|>"))
            .copied();

        Ok(Self {
            token2id,
            id2token,
            special_token_set,
            special_tokens,
            merges_rank,
            byte_to_unicode,
            unicode_to_byte,
            unk_token_id,
        })
    }

    fn token_id(&self, tok: &str) -> Option<i64> {
        self.token2id.get(tok).copied()
    }

    fn is_special(&self, tok: &str) -> bool {
        has_pipe_special(tok) || self.special_token_set.contains(tok)
    }

    fn encode(&self, text: &str) -> Vec<i64> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos < text.len() {
            let rest = &text[pos..];
            if let Some((tok, id)) = self
                .special_tokens
                .iter()
                .find(|(tok, _)| rest.starts_with(tok.as_str()))
            {
                out.push(*id);
                pos += tok.len();
                continue;
            }

            let mut next_special = text.len();
            for (tok, _) in &self.special_tokens {
                if let Some(rel) = rest.find(tok.as_str()) {
                    let abs = pos + rel;
                    if abs < next_special {
                        next_special = abs;
                    }
                }
            }

            if next_special > pos {
                for piece in split_by_qwen3_pattern(&text[pos..next_special]) {
                    let mut encoded = String::with_capacity(piece.len() * 2);
                    for &b in piece.as_bytes() {
                        encoded.push_str(&self.byte_to_unicode[b as usize]);
                    }
                    self.append_bpe_ids(&encoded, &mut out);
                }
            }
            pos = next_special;
        }
        out
    }

    fn append_bpe_ids(&self, encoded: &str, out: &mut Vec<i64>) {
        let tokens = self.bpe_encode(encoded);
        let old_len = out.len();
        let mut missing = false;
        for tok in &tokens {
            if let Some(&id) = self.token2id.get(tok) {
                out.push(id);
            } else {
                missing = true;
                break;
            }
        }
        if !missing {
            return;
        }
        out.truncate(old_len);
        for ch in encoded.chars() {
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf);
            if let Some(&id) = self.token2id.get(s) {
                out.push(id);
            } else if let Some(unk) = self.unk_token_id {
                out.push(unk);
            }
        }
    }

    fn bpe_encode(&self, word: &str) -> Vec<String> {
        let mut syms: Vec<String> = word.chars().map(|c| c.to_string()).collect();
        if syms.len() <= 1 {
            return syms;
        }
        while syms.len() > 1 {
            let mut best_rank = usize::MAX;
            let mut best_pos = None;
            for i in 0..syms.len() - 1 {
                // 查找相邻对排名
                if let Some(&r) = self
                    .merges_rank
                    .get(&(syms[i].clone(), syms[i + 1].clone()))
                {
                    if r < best_rank {
                        best_rank = r;
                        best_pos = Some(i);
                    }
                }
            }
            let Some(pos) = best_pos else {
                break;
            };
            let left = syms[pos].clone();
            let right = syms[pos + 1].clone();
            let merged = format!("{left}{right}");
            let mut next = Vec::with_capacity(syms.len());
            let mut i = 0;
            while i < syms.len() {
                if i + 1 < syms.len() && syms[i] == left && syms[i + 1] == right {
                    next.push(merged.clone());
                    i += 2;
                } else {
                    next.push(syms[i].clone());
                    i += 1;
                }
            }
            syms = next;
        }
        syms
    }

    fn decode(&self, ids: &[i64]) -> String {
        let mut out = String::new();
        let mut raw_bytes: Vec<u8> = Vec::new();
        let flush_bytes = |buf: &mut Vec<u8>, dst: &mut String| {
            if !buf.is_empty() {
                dst.push_str(&String::from_utf8_lossy(buf));
                buf.clear();
            }
        };

        for &id in ids {
            if id < 0 {
                continue;
            }
            let Some(tok) = self.id2token.get(id as usize) else {
                continue;
            };
            if tok.is_empty() {
                continue;
            }
            if self.is_special(tok) {
                if tok == "<|im_start|>" || tok == "<|im_end|>" {
                    continue;
                }
                flush_bytes(&mut raw_bytes, &mut out);
                out.push_str(tok);
            } else {
                for ch in tok.chars() {
                    if let Some(&b) = self.unicode_to_byte.get(&ch) {
                        raw_bytes.push(b);
                    } else {
                        let mut b4 = [0u8; 4];
                        raw_bytes.extend_from_slice(ch.encode_utf8(&mut b4).as_bytes());
                    }
                }
            }
        }
        flush_bytes(&mut raw_bytes, &mut out);
        out
    }
}

fn has_pipe_special(tok: &str) -> bool {
    tok.len() >= 5 && tok.starts_with("<|") && tok.ends_with("|>")
}

fn build_byte_unicode_maps() -> ([String; 256], FxHashMap<char, u8>) {
    let mut used = [false; 256];
    let mut pairs: Vec<(u8, u32)> = Vec::with_capacity(256);
    for b in 33u8..=126 {
        used[b as usize] = true;
        pairs.push((b, b as u32));
    }
    for b in 161u8..=172 {
        used[b as usize] = true;
        pairs.push((b, b as u32));
    }
    for b in 174u8..=255 {
        used[b as usize] = true;
        pairs.push((b, b as u32));
    }
    let mut n = 0u32;
    for b in 0u16..256 {
        if !used[b as usize] {
            pairs.push((b as u8, 256 + n));
            n += 1;
        }
    }
    let mut b2u: [String; 256] = std::array::from_fn(|_| String::new());
    let mut u2b: FxHashMap<char, u8> = FxHashMap::default();
    u2b.reserve(256);
    for (b, cp) in pairs {
        let ch = char::from_u32(cp).unwrap();
        b2u[b as usize] = ch.to_string();
        u2b.insert(ch, b);
    }
    (b2u, u2b)
}

fn is_qwen_letter(c: char) -> bool {
    let cp = c as u32;
    c.is_ascii_alphabetic()
        || matches!(cp,
            0x00C0..=0x00D6 | 0x00D8..=0x00F6 | 0x00F8..=0x00FF
            | 0x0100..=0x024F | 0x1E00..=0x1EFF
            | 0x0370..=0x03FF | 0x0400..=0x052F
            | 0x0590..=0x05FF | 0x0600..=0x06FF
            | 0x0900..=0x097F
            | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
            | 0x3040..=0x30FF | 0xAC00..=0xD7AF
        )
}

fn is_qwen_number(c: char) -> bool {
    let cp = c as u32;
    c.is_ascii_digit()
        || matches!(cp, 0x0660..=0x0669 | 0x0966..=0x096F | 0xFF10..=0xFF19)
}

fn is_qwen_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0B' | '\x0C')
}

fn try_match_contraction(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'\'') {
        return None;
    }
    if bytes.len() >= 2 {
        let c1 = bytes[1].to_ascii_lowercase();
        if matches!(c1, b's' | b't' | b'm' | b'd') {
            return Some(2);
        }
        if bytes.len() >= 3 {
            let c2 = bytes[2].to_ascii_lowercase();
            if matches!((c1, c2), (b'r', b'e') | (b'v', b'e') | (b'l', b'l')) {
                return Some(3);
            }
        }
    }
    None
}

fn split_by_qwen3_pattern(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < text.len() {
        let rest = &text[i..];
        if let Some(len) = try_match_contraction(rest) {
            out.push(&text[i..i + len]);
            i += len;
            continue;
        }
        let mut chars = rest.chars();
        let Some(cp) = chars.next() else {
            break;
        };
        let first_end = i + cp.len_utf8();
        let next_cp = chars.next();

        let is_nl = |c: char| c == '\n' || c == '\r';
        let cur_ok_prefix = !is_nl(cp) && !is_qwen_letter(cp) && !is_qwen_number(cp);
        if is_qwen_letter(cp) || (cur_ok_prefix && next_cp.is_some_and(is_qwen_letter)) {
            let mut j = first_end;
            for c in text[first_end..].chars() {
                if !is_qwen_letter(c) {
                    break;
                }
                j += c.len_utf8();
            }
            out.push(&text[i..j]);
            i = j;
            continue;
        }

        if is_qwen_number(cp) {
            out.push(&text[i..first_end]);
            i = first_end;
            continue;
        }

        let is_punct = |c: char| !is_qwen_ws(c) && !is_qwen_letter(c) && !is_qwen_number(c);
        if (cp == ' ' && next_cp.is_some_and(is_punct)) || is_punct(cp) {
            let mut j = first_end;
            for c in text[first_end..].chars() {
                if !is_punct(c) {
                    break;
                }
                j += c.len_utf8();
            }
            for c in text[j..].chars() {
                if !is_nl(c) {
                    break;
                }
                j += c.len_utf8();
            }
            out.push(&text[i..j]);
            i = j;
            continue;
        }

        if is_qwen_ws(cp) {
            let mut j = i;
            let mut saw_nl = false;
            for c in text[i..].chars() {
                if is_nl(c) {
                    saw_nl = true;
                    break;
                }
                if !is_qwen_ws(c) {
                    break;
                }
                j += c.len_utf8();
            }
            if saw_nl {
                for c in text[j..].chars() {
                    if !is_nl(c) {
                        break;
                    }
                    j += c.len_utf8();
                }
            }
            if j == i {
                j = first_end;
            }
            out.push(&text[i..j]);
            i = j;
            continue;
        }

        out.push(&text[i..first_end]);
        i = first_end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feat_to_audio_tokens_matches_sherpa_formula() {
        assert_eq!(feat_to_audio_tokens_len(0, 100), 0);
        // 100 帧 (1s): (100+1)/2=50 -> 25 -> 13
        assert_eq!(feat_to_audio_tokens_len(100, 100), 13);
        // 250 帧 (2.5s): 2*13 + aftercnn(50)=7 => 33
        assert_eq!(feat_to_audio_tokens_len(250, 100), 33);
    }

    #[test]
    fn degenerate_repetition_detection_and_trim_works() {
        let mut ids: Vec<i64> = vec![10, 20, 30, 40, 50];
        for _ in 0..32 {
            ids.push(7);
            ids.push(8);
        }
        assert!(is_degenerate_repetition(&ids));
        trim_degenerate_tail(&mut ids);
        assert_eq!(ids, vec![10, 20, 30, 40, 50]);
    }

    #[test]
    fn qwen3_tokenizer_handles_specials_and_byte_bpe_roundtrip() {
        let vocab = r#"{"h":1,"i":2,"hi":3,"Ġ":4,"w":5,"o":6,"r":7,"l":8,"d":9}"#;
        let merges = "#version: 0.2\nh i\n";
        let cfg = r#"{
            "added_tokens_decoder": {
                "151644": {"content": "<|im_start|>", "special": true},
                "151645": {"content": "<|im_end|>", "special": true},
                "151670": {"content": "<asr_text>", "special": true}
            }
        }"#;
        let tok = Qwen3Tokenizer::from_contents(vocab, merges, cfg).unwrap();
        let ids = tok.encode("<|im_start|>hi<asr_text><|im_end|>");
        assert_eq!(ids, vec![151644, 3, 151670, 151645]);
        assert_eq!(tok.decode(&ids), "hi<asr_text>");
    }

    #[test]
    #[ignore = "requires downloaded data/asr/qwen3-asr model"]
    fn qwen3_asr_live_transcribe_sample_wav() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let model_dir = root.join("data/asr/qwen3-asr");
        let ort_dir = root.join("data/neural");
        assert!(qwen3_asr_files_present(&model_dir));
        let t_load = std::time::Instant::now();
        let asr = Qwen3Asr::open(&model_dir, &ort_dir, 4).unwrap();
        eprintln!("Qwen3-ASR open: {:?}", t_load.elapsed());
        for (file, lang) in [
            ("zh.wav", "auto"),
            ("en.wav", "auto"),
            ("yue.wav", "auto"),
            ("ja.wav", "auto"),
            ("ko.wav", "auto"),
        ] {
            let wav = root.join("data/asr/test_wavs").join(file);
            if !wav.is_file() {
                continue;
            }
            let wav_bytes = std::fs::read(&wav).unwrap();
            let pcm = crate::wav::parse_wav(&wav_bytes).unwrap().samples;
            let t0 = std::time::Instant::now();
            let text = asr.transcribe(&pcm, true, lang, &[]).unwrap();
            eprintln!("Qwen3-ASR [{file}] ({:?}): {text}", t0.elapsed());
            assert!(!text.is_empty(), "empty transcript for {file}");
        }
    }
}
