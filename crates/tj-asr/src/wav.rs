//! 极简 WAV（RIFF PCM）读写：16-bit PCM / 32-bit float，读入时混为单声道。
//! 写出固定 16 kHz / 单声道 / 16-bit，用于云端接口上传与调试落盘。

use crate::AsrError;

pub struct WavData {
    pub sample_rate: u32,
    /// 单声道，归一化到 [-1, 1]
    pub samples: Vec<f32>,
}

fn u16le(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn u32le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

pub fn parse_wav(bytes: &[u8]) -> Result<WavData, AsrError> {
    let bad = |m: &str| AsrError::Audio(format!("invalid wav: {m}"));
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(bad("missing RIFF/WAVE header"));
    }
    let mut pos = 12;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32le(bytes, pos + 4) as usize;
        let body = pos + 8;
        let end = (body + size).min(bytes.len());
        if id == b"fmt " && size >= 16 {
            fmt = Some((
                u16le(bytes, body),
                u16le(bytes, body + 2),
                u32le(bytes, body + 4),
                u16le(bytes, body + 14),
            ));
        } else if id == b"data" {
            let (format, channels, rate, bits) = fmt.ok_or_else(|| bad("data before fmt"))?;
            let ch = channels.max(1) as usize;
            let data = &bytes[body..end];
            let mono: Vec<f32> = match (format, bits) {
                (1, 16) | (0xFFFE, 16) => data
                    .chunks_exact(2 * ch)
                    .map(|fr| {
                        fr.chunks_exact(2)
                            .map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0)
                            .sum::<f32>()
                            / ch as f32
                    })
                    .collect(),
                (3, 32) | (0xFFFE, 32) => data
                    .chunks_exact(4 * ch)
                    .map(|fr| {
                        fr.chunks_exact(4)
                            .map(|s| f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
                            .sum::<f32>()
                            / ch as f32
                    })
                    .collect(),
                _ => return Err(bad(&format!("unsupported format {format} / {bits} bit"))),
            };
            return Ok(WavData {
                sample_rate: rate,
                samples: mono,
            });
        }
        pos = body + size + (size & 1);
    }
    Err(bad("no data chunk"))
}

/// 16 kHz 单声道 16-bit PCM WAV 编码。
pub fn encode_wav_16k_mono(samples: &[f32]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&32_000u32.to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// 线性插值重采样到 16 kHz（仅用于读入非 16 kHz 的测试文件；实时采集由系统直接给 16 kHz）。
pub fn resample_to_16k(samples: &[f32], rate: u32) -> Vec<f32> {
    if rate == 16_000 || samples.is_empty() {
        return samples.to_vec();
    }
    let ratio = rate as f64 / 16_000.0;
    let out_len = (samples.len() as f64 / ratio) as usize;
    (0..out_len)
        .map(|i| {
            let src = i as f64 * ratio;
            let i0 = src.floor() as usize;
            let i1 = (i0 + 1).min(samples.len() - 1);
            let t = (src - i0 as f64) as f32;
            samples[i0] * (1.0 - t) + samples[i1] * t
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_wav_parses_back_to_the_same_samples() {
        let src: Vec<f32> = (0..1600).map(|i| ((i as f32) * 0.01).sin() * 0.5).collect();
        let wav = encode_wav_16k_mono(&src);
        assert_eq!(wav.len(), 44 + 3200);
        let back = parse_wav(&wav).unwrap();
        assert_eq!(back.sample_rate, 16_000);
        assert_eq!(back.samples.len(), src.len());
        for (a, b) in src.iter().zip(&back.samples) {
            assert!((a - b).abs() < 1e-4);
        }
    }

    #[test]
    fn resampling_48k_to_16k_keeps_duration() {
        let src = vec![0.25f32; 48_000];
        let out = resample_to_16k(&src, 48_000);
        assert_eq!(out.len(), 16_000);
        assert!(out.iter().all(|&v| (v - 0.25).abs() < 1e-6));
    }
}
