//! Whisper / Qwen3-ASR 兼容的 128 维 log-mel 特征提取（与 sherpa-onnx / kaldi-native-fbank 对齐）。
//!
//! 关键参数：16 kHz、400 点周期性 Hann 窗、160 点帧移、居中 STFT 反射填充（`center=True, pad_mode="reflect"`）、
//! 400 点实数 DFT 功率谱（201 频点）、librosa/Slaney 128 通道梅尔滤波器组（0–8000 Hz，面积归一化）、
//! `log10(max(x, 1e-10))` → `max(x, max - 8.0)` → `(x + 4.0) / 4.0`。

use std::f32::consts::PI;

pub const WHISPER_SAMPLE_RATE: usize = 16_000;
pub const WHISPER_N_FFT: usize = 400;
pub const WHISPER_HOP: usize = 160;
pub const WHISPER_MEL_BINS: usize = 128;
const N_FREQ_BINS: usize = WHISPER_N_FFT / 2 + 1; // 201

/// Slaney 梅尔刻度（librosa 默认，`htk=False`）。
#[inline]
fn hz_to_mel_slaney(freq: f64) -> f64 {
    const F_MIN: f64 = 0.0;
    const F_SP: f64 = 200.0 / 3.0;
    const MIN_LOG_HZ: f64 = 1000.0;
    const MIN_LOG_MEL: f64 = (MIN_LOG_HZ - F_MIN) / F_SP; // 15.0
    let logstep = 6.4_f64.ln() / 27.0;
    if freq >= MIN_LOG_HZ {
        MIN_LOG_MEL + (freq / MIN_LOG_HZ).ln() / logstep
    } else {
        (freq - F_MIN) / F_SP
    }
}

#[inline]
fn mel_to_hz_slaney(mel: f64) -> f64 {
    const F_MIN: f64 = 0.0;
    const F_SP: f64 = 200.0 / 3.0;
    const MIN_LOG_HZ: f64 = 1000.0;
    const MIN_LOG_MEL: f64 = (MIN_LOG_HZ - F_MIN) / F_SP;
    let logstep = 6.4_f64.ln() / 27.0;
    if mel >= MIN_LOG_MEL {
        MIN_LOG_HZ * (logstep * (mel - MIN_LOG_MEL)).exp()
    } else {
        F_MIN + F_SP * mel
    }
}

/// 预计算窗函数、400 点实数 DFT 旋转因子与 128 维 Slaney 梅尔滤波器组（线程安全只读）。
pub struct WhisperFbank {
    window: [f32; WHISPER_N_FFT],
    /// 按频点 k ∈ [0, 200] 扁平存放的 cos/sin 表（每行 400 点），便于自动向量化
    cos_tab: Vec<f32>,
    sin_tab: Vec<f32>,
    /// 每个 mel 通道的稀疏权重：(起始频点, 权重列表)
    mel_banks: Vec<(usize, Vec<f32>)>,
}

impl Default for WhisperFbank {
    fn default() -> Self {
        Self::new()
    }
}

impl WhisperFbank {
    pub fn new() -> Self {
        // PyTorch `torch.hann_window(400, periodic=True)`
        let mut window = [0.0f32; WHISPER_N_FFT];
        for (i, w) in window.iter_mut().enumerate() {
            let a = 2.0 * PI * (i as f32) / (WHISPER_N_FFT as f32);
            *w = 0.5 - 0.5 * a.cos();
        }

        let mut cos_tab = Vec::with_capacity(N_FREQ_BINS * WHISPER_N_FFT);
        let mut sin_tab = Vec::with_capacity(N_FREQ_BINS * WHISPER_N_FFT);
        let two_pi_over_n = 2.0 * std::f64::consts::PI / (WHISPER_N_FFT as f64);
        for k in 0..N_FREQ_BINS {
            let w_k = two_pi_over_n * (k as f64);
            for n in 0..WHISPER_N_FFT {
                let angle = w_k * (n as f64);
                cos_tab.push(angle.cos() as f32);
                sin_tab.push((-angle.sin()) as f32);
            }
        }

        // librosa.filters.mel(sr=16000, n_fft=400, n_mels=128, fmin=0, fmax=8000, norm="slaney")
        let mel_min = hz_to_mel_slaney(0.0);
        let mel_max = hz_to_mel_slaney(WHISPER_SAMPLE_RATE as f64 / 2.0);
        let mut mel_pts = Vec::with_capacity(WHISPER_MEL_BINS + 2);
        for i in 0..=(WHISPER_MEL_BINS + 1) {
            let m = mel_min + (mel_max - mel_min) * (i as f64) / ((WHISPER_MEL_BINS + 1) as f64);
            mel_pts.push(mel_to_hz_slaney(m));
        }

        let fft_freqs: Vec<f64> = (0..N_FREQ_BINS)
            .map(|k| (WHISPER_SAMPLE_RATE as f64) * (k as f64) / (WHISPER_N_FFT as f64))
            .collect();

        let mut mel_banks = Vec::with_capacity(WHISPER_MEL_BINS);
        for m in 0..WHISPER_MEL_BINS {
            let f_left = mel_pts[m];
            let f_center = mel_pts[m + 1];
            let f_right = mel_pts[m + 2];
            let enorm = 2.0 / (f_right - f_left).max(1e-12);
            let mut first = None;
            let mut weights = Vec::new();
            for (k, &f) in fft_freqs.iter().enumerate() {
                let lower = (f - f_left) / (f_center - f_left).max(1e-12);
                let upper = (f_right - f) / (f_right - f_center).max(1e-12);
                let w = lower.min(upper).max(0.0) * enorm;
                if w > 0.0 {
                    if first.is_none() {
                        first = Some(k);
                    }
                    weights.push(w as f32);
                } else if first.is_some() {
                    break;
                }
            }
            mel_banks.push((first.unwrap_or(0), weights));
        }

        Self {
            window,
            cos_tab,
            sin_tab,
            mel_banks,
        }
    }

    /// 计算 Whisper/Qwen3-ASR 归一化后的 128 维 log-mel 特征，返回 `(data, num_frames)`，
    /// 布局为行优先 `[num_frames, 128]`。
    pub fn compute(&self, samples: &[f32]) -> (Vec<f32>, usize) {
        let num_frames = samples.len() / WHISPER_HOP;
        if num_frames == 0 || samples.is_empty() {
            return (Vec::new(), 0);
        }

        // 居中 STFT 反射填充：左右各 pad n_fft / 2 = 200 点
        let pad = WHISPER_N_FFT / 2;
        let padded_len = samples.len() + 2 * pad;
        let mut padded = vec![0.0f32; padded_len];
        let n = samples.len();
        if n > 1 {
            for i in 0..pad {
                let src_l = reflect_index(pad - i, n);
                padded[i] = samples[src_l];
                let src_r = reflect_index(n - 2 - i, n);
                padded[pad + n + i] = samples[src_r];
            }
        }
        padded[pad..pad + n].copy_from_slice(samples);

        let mut out = Vec::with_capacity(num_frames * WHISPER_MEL_BINS);
        let mut windowed = [0.0f32; WHISPER_N_FFT];
        let mut power = [0.0f32; N_FREQ_BINS];

        for t in 0..num_frames {
            let start = t * WHISPER_HOP;
            let slice = &padded[start..start + WHISPER_N_FFT];
            for i in 0..WHISPER_N_FFT {
                windowed[i] = slice[i] * self.window[i];
            }

            // 400 点实数 DFT 功率谱（201 个非负频点）
            for k in 0..N_FREQ_BINS {
                let row = k * WHISPER_N_FFT;
                let cos_row = &self.cos_tab[row..row + WHISPER_N_FFT];
                let sin_row = &self.sin_tab[row..row + WHISPER_N_FFT];
                let mut re = 0.0f32;
                let mut im = 0.0f32;
                for i in 0..WHISPER_N_FFT {
                    let x = windowed[i];
                    re += x * cos_row[i];
                    im += x * sin_row[i];
                }
                power[k] = re * re + im * im;
            }

            for (first, weights) in &self.mel_banks {
                let mut e = 0.0f32;
                for (j, &w) in weights.iter().enumerate() {
                    e += w * power[*first + j];
                }
                out.push(e);
            }
        }

        normalize_whisper_features(&mut out);
        (out, num_frames)
    }
}

/// 镜像反射下标，兼容短于 `pad` 的极短音频。
#[inline]
fn reflect_index(idx: usize, len: usize) -> usize {
    if len <= 1 {
        return 0;
    }
    let period = 2 * (len - 1);
    let m = idx % period;
    if m < len {
        m
    } else {
        period - m
    }
}

/// 等价于 `NormalizeWhisperFeatures`：
/// `log_spec = log10(max(x, 1e-10))`, `max(log_spec, global_max - 8.0)`, `(log_spec + 4.0) / 4.0`。
pub fn normalize_whisper_features(features: &mut [f32]) {
    let mut max_v = f32::NEG_INFINITY;
    for v in features.iter_mut() {
        let lv = v.max(1e-10).log10();
        *v = lv;
        if lv > max_v {
            max_v = lv;
        }
    }
    let floor_v = max_v - 8.0;
    for v in features.iter_mut() {
        *v = (v.max(floor_v) + 4.0) / 4.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_second_yields_100_frames_of_128_bins() {
        let fb = WhisperFbank::new();
        let (feats, frames) = fb.compute(&vec![0.0; 16_000]);
        assert_eq!(frames, 100);
        assert_eq!(feats.len(), 100 * WHISPER_MEL_BINS);
        // 全零音频 log10(1e-10) = -10, (-10 + 4) / 4 = -1.5
        assert!(feats.iter().all(|&v| (v - (-1.5)).abs() < 1e-4));
    }

    #[test]
    fn sine_wave_peaks_in_expected_slaney_mel_bin() {
        let fb = WhisperFbank::new();
        let n = 8000; // 0.5 s
        let pcm: Vec<f32> = (0..n)
            .map(|i| 0.5 * (2.0 * PI * 1000.0 * i as f32 / 16_000.0).sin())
            .collect();
        let (feats, frames) = fb.compute(&pcm);
        assert_eq!(frames, 50);
        let mid = &feats[25 * WHISPER_MEL_BINS..26 * WHISPER_MEL_BINS];
        let peak = mid
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap()
            .0;
        // 1000 Hz 对应 Slaney mel=15.0，总跨度 [0, 45.245]，128 bin 下中心约在 bin 41..43
        assert!((40..=44).contains(&peak), "unexpected peak bin {peak}");
    }
}
