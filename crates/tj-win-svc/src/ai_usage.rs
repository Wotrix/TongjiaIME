//! 本地 AI 用量与调用统计（仅保存数值指标，绝不记录输入原文、译文、音频或密钥）
//!
//! - 持久化于 `%APPDATA%\Tongjia\ai_usage.json`，按自然日滚动保留最近 365 天；
//! - 文字 AI：解析 OpenAI 兼容响应 `usage` 字段，缺失时自动估算并计入 `estimated_calls`；
//! - 语音 AI：区分本地离线与云端 API 调用次数、音频时长与平均耗时。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_RETAINED_DAYS: usize = 365;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AiUsageDay {
    pub text_calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub estimated_calls: u64,
    pub text_latency_ms: u64,
    pub polish_calls: u64,
    pub translate_calls: u64,
    pub lookup_calls: u64,
    pub rewrite_calls: u64,
    pub voice_local_calls: u64,
    pub voice_cloud_calls: u64,
    pub voice_audio_ms: u64,
    pub voice_latency_ms: u64,
    pub voice_cloud_audio_ms: u64,
    pub voice_cloud_latency_ms: u64,
}

impl AiUsageDay {
    fn merge_from(&mut self, other: &AiUsageDay) {
        self.text_calls = self.text_calls.saturating_add(other.text_calls);
        self.prompt_tokens = self.prompt_tokens.saturating_add(other.prompt_tokens);
        self.completion_tokens = self.completion_tokens.saturating_add(other.completion_tokens);
        self.total_tokens = self.total_tokens.saturating_add(other.total_tokens);
        self.estimated_calls = self.estimated_calls.saturating_add(other.estimated_calls);
        self.text_latency_ms = self.text_latency_ms.saturating_add(other.text_latency_ms);
        self.polish_calls = self.polish_calls.saturating_add(other.polish_calls);
        self.translate_calls = self.translate_calls.saturating_add(other.translate_calls);
        self.lookup_calls = self.lookup_calls.saturating_add(other.lookup_calls);
        self.rewrite_calls = self.rewrite_calls.saturating_add(other.rewrite_calls);
        self.voice_local_calls = self.voice_local_calls.saturating_add(other.voice_local_calls);
        self.voice_cloud_calls = self.voice_cloud_calls.saturating_add(other.voice_cloud_calls);
        self.voice_audio_ms = self.voice_audio_ms.saturating_add(other.voice_audio_ms);
        self.voice_latency_ms = self.voice_latency_ms.saturating_add(other.voice_latency_ms);
        self.voice_cloud_audio_ms = self
            .voice_cloud_audio_ms
            .saturating_add(other.voice_cloud_audio_ms);
        self.voice_cloud_latency_ms = self
            .voice_cloud_latency_ms
            .saturating_add(other.voice_cloud_latency_ms);
    }

    fn to_period_dto(&self) -> AiUsagePeriodDto {
        let voice_total = self.voice_local_calls.saturating_add(self.voice_cloud_calls);
        AiUsagePeriodDto {
            text_calls: self.text_calls,
            prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens,
            total_tokens: self.total_tokens,
            estimated_calls: self.estimated_calls,
            text_avg_ms: if self.text_calls > 0 {
                self.text_latency_ms / self.text_calls
            } else {
                0
            },
            polish_calls: self.polish_calls,
            translate_calls: self.translate_calls,
            lookup_calls: self.lookup_calls,
            rewrite_calls: self.rewrite_calls,
            voice_local_calls: self.voice_local_calls,
            voice_cloud_calls: self.voice_cloud_calls,
            voice_total_calls: voice_total,
            voice_audio_ms: self.voice_audio_ms,
            voice_avg_ms: if voice_total > 0 {
                self.voice_latency_ms / voice_total
            } else {
                0
            },
            voice_cloud_audio_ms: self.voice_cloud_audio_ms,
            voice_cloud_avg_ms: if self.voice_cloud_calls > 0 {
                self.voice_cloud_latency_ms / self.voice_cloud_calls
            } else {
                0
            },
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct AiUsageDisk {
    version: u32,
    days: BTreeMap<String, AiUsageDay>,
    total: AiUsageDay,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub(crate) struct AiUsagePeriodDto {
    pub text_calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub estimated_calls: u64,
    pub text_avg_ms: u64,
    pub polish_calls: u64,
    pub translate_calls: u64,
    pub lookup_calls: u64,
    pub rewrite_calls: u64,
    pub voice_local_calls: u64,
    pub voice_cloud_calls: u64,
    pub voice_total_calls: u64,
    pub voice_audio_ms: u64,
    pub voice_avg_ms: u64,
    pub voice_cloud_audio_ms: u64,
    pub voice_cloud_avg_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub(crate) struct AiUsageSnapshotDto {
    pub today: AiUsagePeriodDto,
    pub month: AiUsagePeriodDto,
    pub total: AiUsagePeriodDto,
}

pub(crate) struct AiUsageStore {
    path: Option<PathBuf>,
    inner: Mutex<AiUsageDisk>,
}

impl AiUsageStore {
    pub(crate) fn load(dir: Option<&Path>) -> Self {
        let path = dir.map(|d| d.join("ai_usage.json"));
        let disk = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<AiUsageDisk>(&raw).ok())
            .unwrap_or_else(|| AiUsageDisk {
                version: 1,
                ..Default::default()
            });
        Self {
            path,
            inner: Mutex::new(disk),
        }
    }

    pub(crate) fn record_text(
        &self,
        scene: &str,
        prompt_tokens: u64,
        completion_tokens: u64,
        estimated: bool,
        latency_ms: u64,
    ) {
        let day_key = today_key();
        let total_tokens = prompt_tokens.saturating_add(completion_tokens);
        let mut guard = self.inner.lock().unwrap();
        let apply = |d: &mut AiUsageDay| {
            d.text_calls = d.text_calls.saturating_add(1);
            d.prompt_tokens = d.prompt_tokens.saturating_add(prompt_tokens);
            d.completion_tokens = d.completion_tokens.saturating_add(completion_tokens);
            d.total_tokens = d.total_tokens.saturating_add(total_tokens);
            if estimated {
                d.estimated_calls = d.estimated_calls.saturating_add(1);
            }
            d.text_latency_ms = d.text_latency_ms.saturating_add(latency_ms);
            match scene {
                "polish" => d.polish_calls = d.polish_calls.saturating_add(1),
                "inline_translate" | "voice_translate" => {
                    d.translate_calls = d.translate_calls.saturating_add(1)
                }
                "lookup" => d.lookup_calls = d.lookup_calls.saturating_add(1),
                "rewrite" => d.rewrite_calls = d.rewrite_calls.saturating_add(1),
                _ => {}
            }
        };
        apply(guard.days.entry(day_key).or_default());
        apply(&mut guard.total);
        prune_old_days(&mut guard.days);
        self.save_locked(&guard);
    }

    pub(crate) fn record_voice(&self, is_cloud: bool, audio_ms: u64, latency_ms: u64) {
        let day_key = today_key();
        let mut guard = self.inner.lock().unwrap();
        let apply = |d: &mut AiUsageDay| {
            if is_cloud {
                d.voice_cloud_calls = d.voice_cloud_calls.saturating_add(1);
                d.voice_cloud_audio_ms = d.voice_cloud_audio_ms.saturating_add(audio_ms);
                d.voice_cloud_latency_ms = d.voice_cloud_latency_ms.saturating_add(latency_ms);
            } else {
                d.voice_local_calls = d.voice_local_calls.saturating_add(1);
            }
            d.voice_audio_ms = d.voice_audio_ms.saturating_add(audio_ms);
            d.voice_latency_ms = d.voice_latency_ms.saturating_add(latency_ms);
        };
        apply(guard.days.entry(day_key).or_default());
        apply(&mut guard.total);
        prune_old_days(&mut guard.days);
        self.save_locked(&guard);
    }

    pub(crate) fn snapshot(&self) -> AiUsageSnapshotDto {
        let today = today_key();
        let month_prefix = &today[..7.min(today.len())];
        let guard = self.inner.lock().unwrap();
        let today_dto = guard
            .days
            .get(&today)
            .map(AiUsageDay::to_period_dto)
            .unwrap_or_default();
        let mut month_acc = AiUsageDay::default();
        for (k, v) in &guard.days {
            if k.starts_with(month_prefix) {
                month_acc.merge_from(v);
            }
        }
        AiUsageSnapshotDto {
            today: today_dto,
            month: month_acc.to_period_dto(),
            total: guard.total.to_period_dto(),
        }
    }

    pub(crate) fn reset(&self) {
        let mut guard = self.inner.lock().unwrap();
        guard.days.clear();
        guard.total = AiUsageDay::default();
        self.save_locked(&guard);
    }

    fn save_locked(&self, disk: &AiUsageDisk) {
        let Some(ref path) = self.path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(disk) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
    }
}

fn prune_old_days(days: &mut BTreeMap<String, AiUsageDay>) {
    while days.len() > MAX_RETAINED_DAYS {
        if let Some(oldest) = days.keys().next().cloned() {
            days.remove(&oldest);
        } else {
            break;
        }
    }
}

fn today_key() -> String {
    crate::typing_stats::local_today_key()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn records_persists_and_resets_ai_usage_metrics() {
        let dir = std::env::temp_dir().join(format!(
            "tj_ai_usage_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let store = AiUsageStore::load(Some(&dir));
        store.record_text("inline_translate", 120, 40, false, 300);
        store.record_text("polish", 80, 60, true, 500);
        store.record_voice(false, 2400, 180);
        store.record_voice(true, 3600, 420);

        let snap = store.snapshot();
        assert_eq!(snap.today.text_calls, 2);
        assert_eq!(snap.today.prompt_tokens, 200);
        assert_eq!(snap.today.completion_tokens, 100);
        assert_eq!(snap.today.total_tokens, 300);
        assert_eq!(snap.today.estimated_calls, 1);
        assert_eq!(snap.today.text_avg_ms, 400);
        assert_eq!(snap.today.translate_calls, 1);
        assert_eq!(snap.today.polish_calls, 1);
        assert_eq!(snap.today.voice_local_calls, 1);
        assert_eq!(snap.today.voice_cloud_calls, 1);
        assert_eq!(snap.today.voice_total_calls, 2);
        assert_eq!(snap.today.voice_audio_ms, 6000);
        assert_eq!(snap.today.voice_avg_ms, 300);
        assert_eq!(snap.today.voice_cloud_audio_ms, 3600);
        assert_eq!(snap.today.voice_cloud_avg_ms, 420);
        assert_eq!(snap.total, snap.today);

        // 重载后持久化数据应完整恢复
        let reloaded = AiUsageStore::load(Some(&dir));
        assert_eq!(reloaded.snapshot().total, snap.total);

        reloaded.reset();
        assert_eq!(reloaded.snapshot().total.total_tokens, 0);
        assert_eq!(reloaded.snapshot().total.voice_total_calls, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
