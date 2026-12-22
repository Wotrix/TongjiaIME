//! 本地语音历史记录（轻量 JSONL 持久存于 `%APPDATA%\Tongjia\voice_history.jsonl`，零上传）。
//! - 保留最近 300 条语音口述、语音翻译、选区改写与划词翻译记录；
//! - 支持一键重贴最近一条（`右 Alt + V`）、按模式/关键字搜索、单条删除与清空。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_HISTORY_ITEMS: usize = 300;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceHistoryItem {
    pub id: u64,
    pub timestamp: u64,
    /// `"dictate"` | `"translate"` | `"rewrite"` | `"lookup"`
    pub mode: String,
    pub raw_text: String,
    pub final_text: String,
    pub app_name: String,
    pub engine: String,
    pub duration_ms: u32,
}

pub struct VoiceHistoryStore {
    path: PathBuf,
    items: Mutex<Vec<VoiceHistoryItem>>,
}

impl VoiceHistoryStore {
    pub fn open(path: PathBuf) -> Self {
        let items = load_from_disk(&path);
        Self {
            path,
            items: Mutex::new(items),
        }
    }

    pub fn record(
        &self,
        mode: &str,
        raw_text: String,
        final_text: String,
        app_name: String,
        engine: String,
        duration_ms: u32,
    ) -> VoiceHistoryItem {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut guard = self.items.lock().unwrap();
        let next_id = guard
            .first()
            .map(|it| it.id.saturating_add(1))
            .unwrap_or(1)
            .max(now.saturating_mul(100));
        let item = VoiceHistoryItem {
            id: next_id,
            timestamp: now,
            mode: mode.to_string(),
            raw_text,
            final_text,
            app_name,
            engine,
            duration_ms,
        };
        guard.insert(0, item.clone());
        if guard.len() > MAX_HISTORY_ITEMS {
            guard.truncate(MAX_HISTORY_ITEMS);
        }
        let _ = save_to_disk(&self.path, &guard);
        item
    }

    /// 取最近一条可重新上屏的语音结果（优先口述/语音翻译/改写，忽略空串）。
    pub fn latest_result(&self) -> Option<VoiceHistoryItem> {
        let guard = self.items.lock().ok()?;
        guard
            .iter()
            .find(|it| !it.final_text.trim().is_empty())
            .cloned()
    }

    pub fn count(&self) -> usize {
        self.items.lock().map_or(0, |items| items.len())
    }

    pub fn list(&self, mode: &str, query: &str, limit: usize) -> Vec<VoiceHistoryItem> {
        let Ok(guard) = self.items.lock() else {
            return Vec::new();
        };
        let q = query.trim().to_ascii_lowercase();
        let mode_f = mode.trim();
        guard
            .iter()
            .filter(|it| mode_f.is_empty() || mode_f == "all" || it.mode == mode_f)
            .filter(|it| {
                q.is_empty()
                    || it.final_text.to_ascii_lowercase().contains(&q)
                    || it.raw_text.to_ascii_lowercase().contains(&q)
                    || it.app_name.to_ascii_lowercase().contains(&q)
            })
            .take(limit.clamp(1, MAX_HISTORY_ITEMS))
            .cloned()
            .collect()
    }

    pub fn delete(&self, id: u64) -> bool {
        let Ok(mut guard) = self.items.lock() else {
            return false;
        };
        let before = guard.len();
        guard.retain(|it| it.id != id);
        if guard.len() != before {
            let _ = save_to_disk(&self.path, &guard);
            true
        } else {
            false
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.items.lock() {
            guard.clear();
            let _ = save_to_disk(&self.path, &guard);
        }
    }
}

fn load_from_disk(path: &Path) -> Vec<VoiceHistoryItem> {
    let Ok(txt) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in txt.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if let Ok(item) = serde_json::from_str::<VoiceHistoryItem>(l) {
            out.push(item);
        }
    }
    if out.len() > MAX_HISTORY_ITEMS {
        out.truncate(MAX_HISTORY_ITEMS);
    }
    out
}

fn save_to_disk(path: &Path, items: &[VoiceHistoryItem]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut buf = String::with_capacity(items.len() * 160);
    for it in items {
        if let Ok(line) = serde_json::to_string(it) {
            buf.push_str(&line);
            buf.push('\n');
        }
    }
    std::fs::write(path, buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_persists_filters_and_deletes() {
        let dir = std::env::temp_dir().join(format!(
            "tj_voice_hist_test_{}",
            std::process::id()
        ));
        let path = dir.join("voice_history.jsonl");
        let _ = std::fs::remove_file(&path);

        let store = VoiceHistoryStore::open(path.clone());
        let a = store.record(
            "dictate",
            "嗯明天三点不对四点".into(),
            "明天4点。".into(),
            "WeChat".into(),
            "X-ASR + DeepSeek".into(),
            1800,
        );
        let b = store.record(
            "translate",
            "你好世界".into(),
            "Hello world.".into(),
            "Cursor".into(),
            "X-ASR + DeepSeek".into(),
            1200,
        );
        assert_eq!(store.latest_result().unwrap().id, b.id);
        assert_eq!(store.list("translate", "", 20).len(), 1);
        assert_eq!(store.list("all", "cursor", 20).len(), 1);

        // 重新从磁盘加载验证持久化
        let reloaded = VoiceHistoryStore::open(path.clone());
        assert_eq!(reloaded.list("all", "", 20).len(), 2);
        assert!(reloaded.delete(a.id));
        assert_eq!(reloaded.list("all", "", 20).len(), 1);

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
