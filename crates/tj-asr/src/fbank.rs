//! Kaldi 兼容的 80 维 log-mel filterbank 特征（与 sherpa-onnx / kaldi-native-fbank 配置对齐）。
//!
//! 配置：16 kHz、25 ms 帧长 / 10 ms 帧移、snip_edges、去直流、预加重 0.97、Hamming 窗、
//! 512 点 FFT 功率谱、Kaldi mel 刻度三角滤波（20 Hz – 8 kHz）、对数下限 f32::EPSILON。
//! 纯 Rust 实现，零外部依赖。

use std::f32::consts::PI;

pub const SAMPLE_RATE: usize = 16_000;
pub const NUM_MEL_BINS: usize = 80;
const FRAME_LEN: usize = 400; // 25 ms
const FRAME_SHIFT: usize = 160; // 10 ms
const FFT_SIZE: usize = 512;
const PREEMPH: f32 = 0.97;
const LOW_FREQ: f32 = 20.0;

/// 预计算好窗函数、mel 滤波器与 FFT 旋转因子的特征提取器（可复用，线程安全只读）。
pub struct Fbank {
    window: Vec<f32>,
    /// 每个 mel 通道：(起始 FFT bin, 权重序列)
    mel_banks: Vec<(usize, Vec<f32>)>,
    twiddles: Vec<(f32, f32)>,
    bitrev: Vec<usize>,
}

#[inline]
fn mel_scale(freq: f32) -> f32 {
    1127.0 * (1.0 + freq / 700.0).ln()
}

impl Default for Fbank {
    fn default() -> Self {
        Self::new()
    }
}

impl Fbank {
    /// 通用 Kaldi 配置：Hamming 窗、20 Hz – 8000 Hz。
    pub fn new() -> Self {
        Self::with_config(false, SAMPLE_RATE as f32 / 2.0)
    }

    /// sherpa-onnx / icefall Zipformer 配置：Povey 窗（Hann^0.85）、20 Hz – 7600 Hz。
    pub fn new_povey() -> Self {
        Self::with_config(true, SAMPLE_RATE as f32 / 2.0 - 400.0)
    }

    fn with_config(use_povey: bool, high_freq: f32) -> Self {
        let window = (0..FRAME_LEN)
            .map(|i| {
                let a = 2.0 * PI * i as f32 / (FRAME_LEN as f32 - 1.0);
                if use_povey {
                    (0.5 - 0.5 * a.cos()).max(0.0).powf(0.85)
                } else {
                    0.54 - 0.46 * a.cos()
                }
            })
            .collect();

        let num_fft_bins = FFT_SIZE / 2;
        let fft_bin_width = SAMPLE_RATE as f32 / FFT_SIZE as f32;
        let mel_low = mel_scale(LOW_FREQ);
        let mel_high = mel_scale(high_freq);
        let mel_delta = (mel_high - mel_low) / (NUM_MEL_BINS as f32 + 1.0);
        let mut mel_banks = Vec::with_capacity(NUM_MEL_BINS);
        for m in 0..NUM_MEL_BINS {
            let left = mel_low + m as f32 * mel_delta;
            let center = left + mel_delta;
            let right = center + mel_delta;
            let mut first = None;
            let mut weights = Vec::new();
            for i in 0..num_fft_bins {
                let mel = mel_scale(fft_bin_width * i as f32);
                if mel > left && mel < right {
                    let w = if mel <= center {
                        (mel - left) / (center - left)
                    } else {
                        (right - mel) / (right - center)
                    };
                    if first.is_none() {
                        first = Some(i);
                    }
                    weights.push(w);
                }
            }
            mel_banks.push((first.unwrap_or(0), weights));
        }

        let twiddles = (0..FFT_SIZE / 2)
            .map(|k| {
                let a = -2.0 * PI * k as f32 / FFT_SIZE as f32;
                (a.cos(), a.sin())
            })
            .collect();
        let bits = FFT_SIZE.trailing_zeros();
        let bitrev = (0..FFT_SIZE)
            .map(|i| i.reverse_bits() >> (usize::BITS - bits))
            .collect();

        Self {
            window,
            mel_banks,
            twiddles,
            bitrev,
        }
    }

    /// 帧数（snip_edges 规则）：不足一帧时为 0。
    pub fn num_frames(num_samples: usize) -> usize {
        if num_samples < FRAME_LEN {
            0
        } else {
            1 + (num_samples - FRAME_LEN) / FRAME_SHIFT
        }
    }

    /// 计算整段音频的特征，返回行优先 `[num_frames * 80]`。
    /// `samples` 的幅度刻度由调用方决定（例如 X-ASR 使用 [-1, 1]）。
    pub fn compute(&self, samples: &[f32]) -> Vec<f32> {
        let n = Self::num_frames(samples.len());
        let mut out = Vec::with_capacity(n * NUM_MEL_BINS);
        let mut frame = [0.0f32; FRAME_LEN];
        let mut re = vec![0.0f32; FFT_SIZE];
        let mut im = vec![0.0f32; FFT_SIZE];
        let mut power = vec![0.0f32; FFT_SIZE / 2 + 1];

        for f in 0..n {
            let start = f * FRAME_SHIFT;
            frame.copy_from_slice(&samples[start..start + FRAME_LEN]);

            let mean = frame.iter().sum::<f32>() / FRAME_LEN as f32;
            for x in frame.iter_mut() {
                *x -= mean;
            }
            for i in (1..FRAME_LEN).rev() {
                frame[i] -= PREEMPH * frame[i - 1];
            }
            frame[0] -= PREEMPH * frame[0];

            for i in 0..FFT_SIZE {
                re[i] = 0.0;
                im[i] = 0.0;
            }
            for i in 0..FRAME_LEN {
                re[self.bitrev[i]] = frame[i] * self.window[i];
            }
            self.fft_in_place(&mut re, &mut im);
            for (k, p) in power.iter_mut().enumerate() {
                *p = re[k] * re[k] + im[k] * im[k];
            }

            for (first, weights) in &self.mel_banks {
                let mut e = 0.0f32;
                for (j, w) in weights.iter().enumerate() {
                    e += w * power[first + j];
                }
                out.push(e.max(f32::EPSILON).ln());
            }
        }
        out
    }

    /// 迭代式基 2 FFT；输入须已按位反转顺序摆放。
    fn fft_in_place(&self, re: &mut [f32], im: &mut [f32]) {
        let mut len = 2;
        while len <= FFT_SIZE {
            let half = len / 2;
            let step = FFT_SIZE / len;
            for start in (0..FFT_SIZE).step_by(len) {
                for k in 0..half {
                    let (wr, wi) = self.twiddles[k * step];
                    let a = start + k;
                    let b = a + half;
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            len <<= 1;
        }
    }
}

/// 低帧率拼帧（LFR）：每 `shift` 帧取连续 `window` 帧拼接，与 sherpa-onnx 实现一致（不做首帧填充）。
pub fn apply_lfr(feats: &[f32], dim: usize, window: usize, shift: usize) -> (Vec<f32>, usize) {
    let in_frames = feats.len() / dim;
    if in_frames < window || shift == 0 {
        return (Vec::new(), 0);
    }
    let out_frames = (in_frames - window) / shift + 1;
    let out_dim = dim * window;
    let mut out = Vec::with_capacity(out_frames * out_dim);
    for i in 0..out_frames {
        let s = i * shift * dim;
        out.extend_from_slice(&feats[s..s + out_dim]);
    }
    (out, out_frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, secs: f32, amp: f32) -> Vec<f32> {
        let n = (SAMPLE_RATE as f32 * secs) as usize;
        (0..n)
            .map(|i| amp * (2.0 * PI * freq * i as f32 / SAMPLE_RATE as f32).sin())
            .collect()
    }

    #[test]
    fn one_second_gives_98_frames() {
        // Kaldi snip_edges：1 + (16000 - 400) / 160 = 98
        assert_eq!(Fbank::num_frames(16_000), 98);
        assert_eq!(Fbank::num_frames(399), 0);
        let feats = Fbank::new().compute(&vec![0.0; 16_000]);
        assert_eq!(feats.len(), 98 * NUM_MEL_BINS);
    }

    #[test]
    fn tone_energy_peaks_in_the_mel_bin_covering_its_frequency() {
        let fb = Fbank::new();
        let feats = fb.compute(&sine(1000.0, 0.5, 8000.0));
        let frame = &feats[10 * NUM_MEL_BINS..11 * NUM_MEL_BINS];
        let peak = frame
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap()
            .0;
        // 1000 Hz 的 Kaldi mel 值约 999.99；mel 通道中心 = mel(20) + (m+1)·Δ，Δ≈(2840.02-31.75)/81≈34.67
        // => m ≈ (999.99-31.75)/34.67 - 1 ≈ 26.9，峰值应落在 26 或 27 号通道
        assert!(peak == 26 || peak == 27, "peak bin = {peak}");
    }

    #[test]
    fn silence_is_floored_at_log_epsilon() {
        let feats = Fbank::new().compute(&vec![0.0; 800]);
        assert!(feats.iter().all(|&v| (v - f32::EPSILON.ln()).abs() < 1e-4));
    }

    #[test]
    fn lfr_stacks_seven_frames_every_six() {
        let dim = 2;
        let feats: Vec<f32> = (0..20 * dim).map(|v| v as f32).collect();
        let (out, frames) = apply_lfr(&feats, dim, 7, 6);
        // (20 - 7) / 6 + 1 = 3
        assert_eq!(frames, 3);
        assert_eq!(out.len(), 3 * 14);
        assert_eq!(out[14], 12.0); // 第 2 个输出帧从第 6 帧（值 12）开始
    }
}
