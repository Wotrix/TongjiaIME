//! 轻量 4 层双向候选判别器（`disc_step.ort`，INT8，约 6 MB）。
//!
//! 职责单一：
//! - 弥补单向因果 LM（8×448）“从左到右算均值、易被高频前缀/后缀拼凑词蒙混”的天然盲区；
//! - 一次前向同时给出候选内每个字是“正常成词”还是“硬拼假字”的双向判别分数；
//! - 严格按需触发、共享进程级 ONNX Runtime 环境与独立慢推理超时熔断，缺文件时无损退化为 `None`。

use crate::gram::LmError;
use crate::mapped::ModelSession;
use crate::neural::{ensure_ort_env, NeuralBudgetPolicy};
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const DISC_MODEL_FILE: &str = "disc_step.ort";
pub const DISC_VOCAB_FILE: &str = "disc_vocab.txt";

const MAX_CAND_CHARS: usize = 24;
const MAX_BATCH_CANDS: usize = 8;

/// 单条候选的双向判别明细（越大越像自然中文，越低越像机械拼凑垃圾词）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DiscScore {
    /// 候选各字假字 logit 均值的相反数（`-mean(fake_logit)`）。
    pub neg_mean: f64,
    /// 候选最可疑单字假字 logit 的相反数（`-max(fake_logit)`）。
    pub neg_max: f64,
}

impl DiscScore {
    /// 与双向判别模型 Listwise 训练目标一致的综合合理度分。
    #[inline]
    pub fn combined(self) -> f64 {
        self.neg_mean + 0.35 * self.neg_max
    }
}

struct DiscBreaker {
    policy: NeuralBudgetPolicy,
    consecutive_slow: u32,
    open_until: Option<Instant>,
}

impl DiscBreaker {
    fn new(policy: NeuralBudgetPolicy) -> Self {
        Self {
            policy,
            consecutive_slow: 0,
            open_until: None,
        }
    }

    fn set_policy(&mut self, policy: NeuralBudgetPolicy) {
        self.policy = policy;
        if !policy.enabled {
            self.consecutive_slow = 0;
            self.open_until = None;
        }
    }

    fn should_allow(&mut self, now: Instant) -> bool {
        if !self.policy.enabled {
            return true;
        }
        if let Some(until) = self.open_until {
            if now < until {
                return false;
            }
            self.open_until = None;
        }
        true
    }

    fn record(&mut self, elapsed: Duration, now: Instant) {
        if !self.policy.enabled {
            return;
        }
        let slow = elapsed.as_millis() >= u128::from(self.policy.slow_threshold_ms);
        if slow {
            self.consecutive_slow = self.consecutive_slow.saturating_add(1);
            if self.consecutive_slow >= self.policy.consecutive_slow_limit {
                self.open_until = Some(now + Duration::from_millis(self.policy.cooldown_ms));
                self.consecutive_slow = 0;
            }
        } else {
            self.consecutive_slow = 0;
        }
    }
}

pub struct JunkDiscriminator {
    session: Mutex<ModelSession>,
    char_to_id: FxHashMap<char, i64>,
    cls_id: i64,
    sep_id: i64,
    pad_id: i64,
    unk_id: i64,
    model_path: PathBuf,
    breaker: Mutex<DiscBreaker>,
}

impl JunkDiscriminator {
    /// 从目录加载 `{disc_step.ort, disc_vocab.txt}`。
    pub fn open_dir<P: AsRef<Path>>(dir: P, threads: usize) -> Result<Self, LmError> {
        let dir = dir.as_ref();
        let ort_path = dir.join(DISC_MODEL_FILE);
        let vocab_path = dir.join(DISC_VOCAB_FILE);
        if !ort_path.is_file() || !vocab_path.is_file() {
            return Err(LmError::InvalidFormat(format!(
                "missing disc model files in {}",
                dir.display()
            )));
        }

        let env = ensure_ort_env(dir)?;
        let vocab_txt = std::fs::read_to_string(&vocab_path)?;
        let mut char_to_id = FxHashMap::default();
        char_to_id.reserve(22_000);
        let mut cls_id = 101i64;
        let mut sep_id = 102i64;
        let mut pad_id = 0i64;
        let mut unk_id = 100i64;
        for (idx, line) in vocab_txt.lines().enumerate() {
            let tok = line.trim_end_matches('\r');
            match tok {
                "[CLS]" => cls_id = idx as i64,
                "[SEP]" => sep_id = idx as i64,
                "[PAD]" => pad_id = idx as i64,
                "[UNK]" => unk_id = idx as i64,
                _ => {
                    let mut it = tok.chars();
                    if let (Some(ch), None) = (it.next(), it.next()) {
                        char_to_id.insert(ch, idx as i64);
                    }
                }
            }
        }

        let intra = threads.clamp(1, 4);
        let builder = Session::builder(env)
            .map_err(|e| LmError::InvalidFormat(format!("ort disc builder: {e}")))?
            .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(true).build()])
            .map_err(|e| LmError::InvalidFormat(format!("ort disc ep: {e}")))?
            .with_intra_threads(intra)
            .map_err(|e| LmError::InvalidFormat(format!("ort disc intra: {e}")))?
            .with_inter_threads(1)
            .map_err(|e| LmError::InvalidFormat(format!("ort disc inter: {e}")))?
            .with_optimization_level(GraphOptimizationLevel::Disable)
            .map_err(|e| LmError::InvalidFormat(format!("ort disc opt: {e}")))?;

        let session = ModelSession::open(builder, &ort_path, Some(&ort_path))
            .map_err(|e| LmError::InvalidFormat(format!("load {}: {e}", ort_path.display())))?;

        // 判别器默认慢推理熔断阈值 10ms，确保绝不拖垮按键热路径 SLA。
        let policy = NeuralBudgetPolicy {
            enabled: true,
            slow_threshold_ms: 10,
            consecutive_slow_limit: 3,
            cooldown_ms: 30_000,
        };

        Ok(Self {
            session: Mutex::new(session),
            char_to_id,
            cls_id,
            sep_id,
            pad_id,
            unk_id,
            model_path: ort_path,
            breaker: Mutex::new(DiscBreaker::new(policy)),
        })
    }

    pub fn try_open_dir<P: AsRef<Path>>(dir: P, threads: usize) -> Option<Self> {
        Self::open_dir(dir, threads).ok()
    }

    pub fn set_budget_policy(&self, policy: NeuralBudgetPolicy) {
        if let Ok(mut b) = self.breaker.lock() {
            b.set_policy(policy);
        }
    }

    pub fn model_path(&self) -> &Path {
        &self.model_path
    }

    /// 批量评估最多 8 条纯候选文本的双向合理度（超出部分返回默认中性分）。
    pub fn score_candidates(&self, candidates: &[&str]) -> Option<Vec<DiscScore>> {
        if candidates.is_empty() {
            return Some(Vec::new());
        }
        {
            let mut brk = self.breaker.lock().ok()?;
            if !brk.should_allow(Instant::now()) {
                return None;
            }
        }

        let started = Instant::now();
        let res = self.score_inner(candidates);
        let elapsed = started.elapsed();

        static PROF_DISC: OnceLock<bool> = OnceLock::new();
        if *PROF_DISC.get_or_init(|| std::env::var_os("TJ_PROFILE").is_some()) {
            eprintln!(
                "[prof-disc] cands={} ms={:.2}",
                candidates.len().min(MAX_BATCH_CANDS),
                elapsed.as_secs_f64() * 1000.0
            );
        }
        if let Ok(mut brk) = self.breaker.lock() {
            brk.record(elapsed, Instant::now());
        }
        res
    }

    fn score_inner(&self, candidates: &[&str]) -> Option<Vec<DiscScore>> {
        let batch = candidates.len().min(MAX_BATCH_CANDS);
        let mut seqs: Vec<Vec<i64>> = Vec::with_capacity(batch);
        let mut max_len = 2usize;
        for &text in &candidates[..batch] {
            let mut s = Vec::with_capacity(MAX_CAND_CHARS + 2);
            s.push(self.cls_id);
            for ch in text.chars().take(MAX_CAND_CHARS) {
                let lower = ch.to_ascii_lowercase();
                let id = self
                    .char_to_id
                    .get(&lower)
                    .copied()
                    .or_else(|| self.char_to_id.get(&ch).copied())
                    .unwrap_or(self.unk_id);
                s.push(id);
            }
            s.push(self.sep_id);
            max_len = max_len.max(s.len());
            seqs.push(s);
        }

        let mut input_ids = vec![self.pad_id; batch * max_len];
        let mut attn_mask = vec![0i64; batch * max_len];
        for (i, s) in seqs.iter().enumerate() {
            let row = i * max_len;
            for (j, &tok) in s.iter().enumerate() {
                input_ids[row + j] = tok;
                attn_mask[row + j] = 1;
            }
        }

        let t_ids = Tensor::from_array((vec![batch, max_len], input_ids)).ok()?;
        let t_mask = Tensor::from_array((vec![batch, max_len], attn_mask)).ok()?;

        let mut sess = self.session.lock().ok()?;
        let outputs = sess
            .run(ort::inputs![
                "input_ids" => t_ids,
                "attention_mask" => t_mask,
            ])
            .ok()?;
        let (_, logits) = outputs["logits"].try_extract_tensor::<f32>().ok()?;
        if logits.len() != batch * max_len {
            return None;
        }

        let mut scores = Vec::with_capacity(candidates.len());
        for (i, s) in seqs.iter().enumerate() {
            let char_cnt = s.len().saturating_sub(2);
            if char_cnt == 0 {
                scores.push(DiscScore::default());
                continue;
            }
            let row = i * max_len;
            let mut sum = 0.0f64;
            let mut max_fake = f64::NEG_INFINITY;
            for j in 1..=char_cnt {
                let v = logits[row + j] as f64;
                if !v.is_finite() {
                    return None;
                }
                sum += v;
                if v > max_fake {
                    max_fake = v;
                }
            }
            scores.push(DiscScore {
                neg_mean: -(sum / (char_cnt as f64)),
                neg_max: -max_fake,
            });
        }
        while scores.len() < candidates.len() {
            scores.push(DiscScore::default());
        }
        Some(scores)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disc_model_prefers_natural_phrase_over_garbled_splice_when_present() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("experiments")
            .join("neural_rerank")
            .join("models")
            .join("rerank-8x448-v4-cliff-compat");
        let Some(disc) = JunkDiscriminator::try_open_dir(&dir, 2) else {
            return;
        };
        let sc = disc
            .score_candidates(&["范围内上映", "范围内生硬", "分别抽取甲方", "分别抽取家纺"])
            .expect("disc inference");
        assert!(
            sc[0].combined() > sc[1].combined(),
            "expected natural > garbled: {:?}",
            &sc[0..2]
        );
        assert!(
            sc[2].combined() > sc[3].combined(),
            "expected natural > splice junk: {:?}",
            &sc[2..4]
        );
    }
}
