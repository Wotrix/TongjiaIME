//! 桐家输入法离线语音识别内核（跨平台，零 Windows 依赖）。
//!
//! - [`fbank`]：Kaldi 兼容 log-mel 特征；
//! - [`x_asr`]：X-ASR ONNX 离线识别（复用 `tj-lm` 的进程级 ONNX Runtime 环境）；
//! - [`vad`]：Silero VAD 语音端点检测；
//! - [`wav`]：WAV 读写，供云端上传与离线调试。

pub mod fbank;
pub mod itn;
pub mod qwen3_asr;
pub mod vad;
pub mod wav;
pub mod whisper_fbank;
pub mod x_asr;

pub use itn::normalize_zh_numbers;
pub use qwen3_asr::{qwen3_asr_files_present, qwen3_asr_total_bytes, Qwen3Asr};
pub use vad::{vad_model_present, SileroVad, VadOutcome, VAD_MODEL_FILE};
pub use x_asr::{x_asr_files_present, XAsr};

/// An updated ONNX file invalidates its old sidecar without scanning the
/// entire encoder on each cold start.
pub fn mapped_graph_path(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let source = path.metadata()?;
    let stamp = source.modified()?.duration_since(std::time::UNIX_EPOCH)
        .map_err(std::io::Error::other)?.as_nanos();
    Ok(path.with_extension(format!("onnx.{}-{stamp}.ort", source.len())))
}

fn open_graph(builder: ort::session::builder::SessionBuilder, path: &std::path::Path)
    -> Result<tj_lm::ModelSession, AsrError>
{
    let graph = mapped_graph_path(path).ok();
    tj_lm::ModelSession::open(builder, path, graph.as_deref())
        .map_err(|e| AsrError::Model(format!("load {}: {e}", path.display())))
}

/// 录音时长可变。释放推理临时空间，避免在两次输入之间保留最长录音的工作区。
fn speech_session(
    env: &ort::environment::Environment,
    threads: usize,
) -> Result<ort::session::builder::SessionBuilder, AsrError> {
    ort::session::Session::builder(env)
        .map_err(|e| AsrError::Runtime(e.to_string()))?
        .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])
        .and_then(|b| b.with_intra_threads(threads.clamp(1, 8)))
        .and_then(|b| b.with_inter_threads(1))
        .map_err(|e| AsrError::Runtime(format!("speech session: {e}")))
}

#[derive(Debug, thiserror::Error)]
pub enum AsrError {
    #[error("语音模型未安装：{0}")]
    ModelMissing(String),
    #[error("语音模型无效：{0}")]
    Model(String),
    #[error("推理失败：{0}")]
    Runtime(String),
    #[error("音频错误：{0}")]
    Audio(String),
}

/// 音频是否基本为静音（峰值过低），用于识别前快速拦截「没听到声音」。
pub fn is_silent(pcm: &[f32]) -> bool {
    let peak = pcm.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    peak < 0.01
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_noise_counts_as_silence_but_speech_level_does_not() {
        assert!(is_silent(&[0.001, -0.004, 0.002]));
        assert!(!is_silent(&[0.001, -0.3, 0.002]));
    }
}
