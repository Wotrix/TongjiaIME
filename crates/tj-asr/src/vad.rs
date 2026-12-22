//! Silero VAD v5 ONNX 语音活动检测（复用 `tj-lm` 的进程级 ONNX Runtime 环境）。
//!
//! 作用：
//! - 精准区分真人说话与环境底噪/风扇/键盘敲击，大幅减少轻声误报「未听到」与静音幻觉；
//! - 自动裁掉录音首尾冗长空白（前后保留柔和气口缓冲），提升离线与云端识别速度与准确率。

use crate::AsrError;
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const VAD_MODEL_FILE: &str = "silero_vad.onnx";
const SAMPLE_RATE: i64 = 16_000;
const CHUNK_SAMPLES: usize = 512; // 32 ms @ 16 kHz
const CONTEXT_SAMPLES: usize = 64; // Silero VAD v5 帧间上下文
const STATE_LEN: usize = 2 * 128;

#[derive(Debug, Clone)]
pub struct VadOutcome {
    pub has_speech: bool,
    pub max_prob: f32,
    /// 裁掉首尾静音后的有效音频（若未检测到人声则为空）
    pub trimmed: Vec<f32>,
}

pub struct SileroVad {
    session: Mutex<Session>,
    model_path: PathBuf,
}

pub fn vad_model_present(path: &Path) -> bool {
    path.is_file()
}

impl SileroVad {
    /// 加载 `silero_vad.onnx`。`ort_hint_dir` 用于定位 `onnxruntime.dll`（一般为 `data/neural`）。
    pub fn open(model_path: &Path, ort_hint_dir: &Path) -> Result<Self, AsrError> {
        if !model_path.is_file() {
            return Err(AsrError::ModelMissing(model_path.display().to_string()));
        }
        let env =
            tj_lm::ensure_ort_env(ort_hint_dir).map_err(|e| AsrError::Runtime(e.to_string()))?;
        let session = Session::builder(env)
            .map_err(|e| AsrError::Runtime(format!("ort builder: {e}")))?
            .with_intra_threads(1)
            .map_err(|e| AsrError::Runtime(format!("ort threads: {e}")))?
            .with_inter_threads(1)
            .map_err(|e| AsrError::Runtime(format!("ort threads: {e}")))?
            .commit_from_file(model_path)
            .map_err(|e| AsrError::Model(format!("load {}: {e}", model_path.display())))?;
        Ok(Self {
            session: Mutex::new(session),
            model_path: model_path.to_path_buf(),
        })
    }

    pub fn model_path(&self) -> &Path {
        &self.model_path
    }

    /// 扫描一段 16 kHz 单声道 PCM，判断是否包含人声并裁掉首尾静音（保留前后 220ms 缓冲）。
    pub fn detect_and_trim(&self, pcm_16k: &[f32]) -> Result<VadOutcome, AsrError> {
        if pcm_16k.len() < CHUNK_SAMPLES {
            return Ok(VadOutcome {
                has_speech: false,
                max_prob: 0.0,
                trimmed: Vec::new(),
            });
        }

        let mut session = self
            .session
            .lock()
            .map_err(|_| AsrError::Runtime("vad session poisoned".into()))?;

        let mut state = vec![0.0f32; STATE_LEN];
        let mut context = [0.0f32; CONTEXT_SAMPLES];
        let mut probs: Vec<f32> = Vec::with_capacity(pcm_16k.len() / CHUNK_SAMPLES + 1);
        let mut max_prob = 0.0f32;

        let mut offset = 0usize;
        while offset < pcm_16k.len() {
            let mut input_buf = vec![0.0f32; CONTEXT_SAMPLES + CHUNK_SAMPLES];
            input_buf[..CONTEXT_SAMPLES].copy_from_slice(&context);
            let end = (offset + CHUNK_SAMPLES).min(pcm_16k.len());
            let avail = end - offset;
            input_buf[CONTEXT_SAMPLES..CONTEXT_SAMPLES + avail]
                .copy_from_slice(&pcm_16k[offset..end]);

            context.copy_from_slice(&input_buf[CHUNK_SAMPLES..CONTEXT_SAMPLES + CHUNK_SAMPLES]);

            let input_t = Tensor::from_array((vec![1usize, CONTEXT_SAMPLES + CHUNK_SAMPLES], input_buf))
                .map_err(|e| AsrError::Runtime(e.to_string()))?;
            let state_t = Tensor::from_array((vec![2usize, 1, 128], state.clone()))
                .map_err(|e| AsrError::Runtime(e.to_string()))?;
            let sr_t = Tensor::from_array((Vec::<usize>::new(), vec![SAMPLE_RATE]))
                .map_err(|e| AsrError::Runtime(e.to_string()))?;

            let outputs = session
                .run(ort::inputs![
                    "input" => input_t,
                    "state" => state_t,
                    "sr" => sr_t,
                ])
                .map_err(|e| AsrError::Runtime(format!("vad inference: {e}")))?;

            let (_, prob_slice) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| AsrError::Runtime(format!("vad prob: {e}")))?;
            let prob = prob_slice.first().copied().unwrap_or(0.0);
            if prob > max_prob {
                max_prob = prob;
            }
            probs.push(prob);

            let (_, next_state) = outputs[1]
                .try_extract_tensor::<f32>()
                .map_err(|e| AsrError::Runtime(format!("vad state: {e}")))?;
            if next_state.len() == STATE_LEN {
                state.copy_from_slice(next_state);
            }

            offset += CHUNK_SAMPLES;
        }

        // 判定人声：单帧高置信 (>=0.38) 或至少 2 帧温和置信 (>=0.22)，兼容轻声说话且过滤瞬时杂音
        let active_frames: Vec<usize> = probs
            .iter()
            .enumerate()
            .filter_map(|(i, &p)| (p >= 0.22).then_some(i))
            .collect();
        let has_speech = max_prob >= 0.38 || active_frames.len() >= 2;
        if !has_speech {
            return Ok(VadOutcome {
                has_speech: false,
                max_prob,
                trimmed: Vec::new(),
            });
        }

        let first_f = active_frames.first().copied().unwrap_or(0);
        let last_f = active_frames
            .last()
            .copied()
            .unwrap_or(probs.len().saturating_sub(1));
        // 首尾各保留约 224ms（7 帧）缓冲，防止切掉清辅音或尾音
        let pad_frames = 7usize;
        let start_sample = first_f.saturating_sub(pad_frames) * CHUNK_SAMPLES;
        let end_sample = ((last_f + 1 + pad_frames) * CHUNK_SAMPLES).min(pcm_16k.len());
        let trimmed = if end_sample > start_sample {
            pcm_16k[start_sample..end_sample].to_vec()
        } else {
            pcm_16k.to_vec()
        };

        Ok(VadOutcome {
            has_speech: true,
            max_prob,
            trimmed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silero_vad_distinguishes_silence_from_real_speech_if_model_present() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let model = root.join("data/asr/vad/silero_vad.onnx");
        let ort_dir = root.join("data/neural");
        if !model.is_file() || !ort_dir.join("onnxruntime.dll").is_file() {
            return;
        }
        let vad = SileroVad::open(&model, &ort_dir).expect("load silero_vad.onnx");

        // 1 秒纯底噪不应触发人声
        let noise: Vec<f32> = (0..16_000)
            .map(|i| (i as f32 * 13.7).sin() * 0.002)
            .collect();
        let silent_out = vad.detect_and_trim(&noise).expect("vad on noise");
        assert!(
            !silent_out.has_speech,
            "low noise should not trigger speech (max_prob={})",
            silent_out.max_prob
        );

        // 若本地有 zh.wav 样本，应高置信识别出人声
        let wav_path = root.join("data/asr/test_wavs/zh.wav");
        if wav_path.is_file() {
            let bytes = std::fs::read(&wav_path).expect("read zh.wav");
            let wav = crate::wav::parse_wav(&bytes).expect("parse zh.wav");
            let pcm = crate::wav::resample_to_16k(&wav.samples, wav.sample_rate);
            let speech_out = vad.detect_and_trim(&pcm).expect("vad on zh.wav");
            assert!(
                speech_out.has_speech && speech_out.max_prob > 0.6,
                "zh.wav should trigger speech (max_prob={})",
                speech_out.max_prob
            );
            assert!(!speech_out.trimmed.is_empty());
        }
    }
}
