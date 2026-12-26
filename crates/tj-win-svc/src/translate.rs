//! 输入法内「边打边译」引擎调度模块
//!
//! 分层设计（Phase 1 立即生效 + Phase 2 扩展预留）：
//! - L0 本地词典同步快路径：复用 `tj_filter::engloss`（本地 mmap ECDICT），中↔英单词/常见短语微秒级直出；
//! - L1 AI 整句多语种路径：复用 `voice::llm::inline_translate`（WinHTTP + DPAPI 加密存 Key，支持本地 Ollama），
//!   单后台线程 + 280ms 防抖 + 请求序号单飞防乱序 + 64 条内存 LRU 缓存；
//! - L2 本地离线 ONNX NMT 扩展桩（Phase 2 预留）：通过统一 `TranslateBackend` trait 接缝，后续接入
//!   基于 `ort` 与 `updates/models.json` 的 OPUS-MT INT8 分包时零改动状态机与 UI。

use crate::voice::llm::{
    inline_translate, is_mostly_chinese, resolve_inline_target_code, short_lang_label, LlmConfig,
};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// 默认防抖时长（ms）：避免每个拼音字母都触发网络请求
pub(crate) const DEFAULT_DEBOUNCE_MS: u64 = 280;
/// 内存 LRU 缓存容量（仅驻留进程内存，绝不落盘）
const LRU_CAPACITY: usize = 64;

/// 语种切换循环表（首位为自动中↔英互译）
pub(crate) const TRANSLATE_LANG_CYCLE: &[&str] = &[
    "auto", "en", "zh", "ja", "ko", "fr", "de", "es", "ru", "zh-tw",
];

/// 按偏好解析默认目标语：未配置或默认英语时使用 `auto` 以支持中↔英自动双向互译
pub(crate) fn default_target_lang(pref_lang: &str) -> String {
    let trimmed = pref_lang.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "en" || trimmed == "zh" || trimmed == "auto" {
        "auto".to_string()
    } else if TRANSLATE_LANG_CYCLE.contains(&trimmed.as_str()) {
        trimmed
    } else {
        "auto".to_string()
    }
}

/// 切换至下一目标语种
pub(crate) fn next_target_lang(cur: &str) -> String {
    let low = cur.trim().to_ascii_lowercase();
    let idx = TRANSLATE_LANG_CYCLE
        .iter()
        .position(|&code| code == low)
        .unwrap_or(0);
    TRANSLATE_LANG_CYCLE[(idx + 1) % TRANSLATE_LANG_CYCLE.len()].to_string()
}

/// 生成顶栏左侧紧凑语种胶囊文案（克制简洁，不暴露技术实现细节）
pub(crate) fn lang_pill_text(target_lang: &str, resolved_label: &str, source_text: &str) -> String {
    let code = target_lang.trim().to_ascii_lowercase();
    if code.is_empty() || code == "auto" {
        if source_text.trim().is_empty() {
            "自动 ▾".to_string()
        } else if !resolved_label.is_empty() {
            let src = if resolved_label == "英" { "中" } else { "英" };
            format!("{src} → {resolved_label} ▾")
        } else if is_mostly_chinese(source_text) {
            "中 → 英 ▾".to_string()
        } else {
            "英 → 中 ▾".to_string()
        }
    } else {
        format!("→ {} ▾", short_lang_label(&code))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) enum TranslateStatus {
    #[default]
    Idle,
    Translating,
    Ready,
    NeedConfig,
    Error(String),
}

/// 单个输入会话的边打边译状态（挂在 `SessionSlot` 上，退出即清理文本）
#[derive(Clone, Debug, Default)]
pub(crate) struct TranslateSessionState {
    /// 已通过选词或英文直输累积的待译原文
    pub source_text: String,
    /// 当前目标语种代码（见 `TRANSLATE_LANG_CYCLE`）
    pub target_lang: String,
    /// 最近一次就绪译文
    pub translated: String,
    /// 与 `translated` 对应的原文快照（用于核对是否同步）
    pub translated_for: String,
    /// 实际翻译目标语短标签（如 `"英"` / `"中"` / `"日"`）
    pub resolved_lang_label: String,
    /// 当前翻译状态
    pub status: TranslateStatus,
    /// 单调递增请求序号，丢弃过期异步回调
    pub seq: u64,
    /// 用户在翻译进行中按下回车，待本次回调到达后自动上屏译文
    pub commit_on_ready: bool,
}

impl TranslateSessionState {
    pub(crate) fn enter(&mut self, target_lang: String) {
        self.source_text.clear();
        self.translated.clear();
        self.translated_for.clear();
        self.resolved_lang_label.clear();
        self.status = TranslateStatus::Idle;
        self.commit_on_ready = false;
        self.target_lang = target_lang;
        self.seq = self.seq.wrapping_add(1);
    }

    /// 上屏后清空本句内容并保留当前目标语，方便连续翻译下一句
    pub(crate) fn reset_sentence(&mut self) {
        self.source_text.clear();
        self.translated.clear();
        self.translated_for.clear();
        self.resolved_lang_label.clear();
        self.status = TranslateStatus::Idle;
        self.commit_on_ready = false;
        self.seq = self.seq.wrapping_add(1);
    }

    /// 退出翻译模式并使一切在途回调失效
    pub(crate) fn clear_all(&mut self) {
        self.reset_sentence();
    }

    /// 当前是否有可直接上屏且与给定原文一致的译文
    pub(crate) fn ready_for(&self, effective_source: &str) -> Option<&str> {
        let trimmed = effective_source.trim();
        if !trimmed.is_empty()
            && self.status == TranslateStatus::Ready
            && !self.translated.is_empty()
            && self.translated_for == trimmed
        {
            Some(&self.translated)
        } else {
            None
        }
    }
}

/// 传给 UI 渲染层的只读快照
#[derive(Clone, Debug, Default)]
pub(crate) struct TranslateDisplaySnapshot {
    pub source_text: String,
    pub target_lang: String,
    pub translated: String,
    pub resolved_lang_label: String,
    pub status: TranslateStatus,
}

impl TranslateDisplaySnapshot {
    pub(crate) fn from_state(st: &TranslateSessionState) -> Self {
        Self {
            source_text: st.source_text.clone(),
            target_lang: st.target_lang.clone(),
            translated: st.translated.clone(),
            resolved_lang_label: st.resolved_lang_label.clone(),
            status: st.status.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TranslateRequest {
    pub session_id: u64,
    pub seq: u64,
    pub text: String,
    pub target_lang: String,
    /// `true` 表示用户已按回车，跳过防抖立即请求
    pub immediate: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TranslateError {
    NeedConfig,
    Failed(String),
}

#[derive(Clone, Debug)]
pub(crate) struct TranslateResponse {
    pub session_id: u64,
    pub seq: u64,
    pub source_text: String,
    pub translated: Result<(String, String), TranslateError>,
}

/// 统一翻译后端接口（Phase 1：LlmBackend；Phase 2：OfflineNmtBackend）
pub(crate) trait TranslateBackend: Send + Sync {
    fn is_available(&self) -> bool;
    fn translate(
        &self,
        text: &str,
        target_lang: &str,
    ) -> Result<(String, &'static str), TranslateError>;
}

/// Phase 1 后端：复用现有 OpenAI 兼容接口（含本地 Ollama）
pub(crate) struct LlmBackend {
    config_loader: Arc<dyn Fn() -> Option<LlmConfig> + Send + Sync>,
}

impl LlmBackend {
    pub(crate) fn new(config_loader: Arc<dyn Fn() -> Option<LlmConfig> + Send + Sync>) -> Self {
        Self { config_loader }
    }

    fn load_ready_config(&self) -> Option<LlmConfig> {
        let cfg = (self.config_loader)()?;
        let url = cfg.base_url.trim();
        let model = cfg.model.trim();
        if url.is_empty() || model.is_empty() {
            return None;
        }
        let low = url.to_ascii_lowercase();
        let is_local = low.starts_with("http://127.0.0.1")
            || low.starts_with("http://localhost")
            || low.starts_with("http://[::1]");
        if cfg.api_key.trim().is_empty() && !is_local {
            return None;
        }
        Some(cfg)
    }
}

impl TranslateBackend for LlmBackend {
    fn is_available(&self) -> bool {
        self.load_ready_config().is_some()
    }

    fn translate(
        &self,
        text: &str,
        target_lang: &str,
    ) -> Result<(String, &'static str), TranslateError> {
        let Some(cfg) = self.load_ready_config() else {
            return Err(TranslateError::NeedConfig);
        };
        inline_translate(&cfg, text, target_lang)
            .map_err(|e| TranslateError::Failed(shorten_error(&e)))
    }
}

/// Phase 2 扩展桩：本地离线 ONNX 神经机器翻译后端（Helsinki-NLP OPUS-MT INT8，CC-BY-4.0）
///
/// 后续接入契约：
/// - 模型分包通过 `updates/models.json` 按需下载至 `%LOCALAPPDATA%\Tongjia\models\translate-zh-en-v1`；
/// - 复用工作区已有 `ort` 动态运行时与 300s 空闲内存回收机制；
/// - 实现 `is_available()` 与 `translate()` 后，无需修改 `TranslateWorker`、`SessionSlot` 或候选窗 UI。
pub(crate) struct OfflineNmtBackend;

impl TranslateBackend for OfflineNmtBackend {
    fn is_available(&self) -> bool {
        false
    }

    fn translate(
        &self,
        _text: &str,
        _target_lang: &str,
    ) -> Result<(String, &'static str), TranslateError> {
        Err(TranslateError::NeedConfig)
    }
}

/// L0 本地离线词典同步快路径（微秒级，零联网，基于本地 mmap ECDICT）
///
/// 仅在目标语为中/英（或 `auto`）且输入为单个词/常见短语时命中；
/// 整句或其他语种返回 `None`，无缝交由 L1/L2 异步引擎处理。
pub(crate) fn try_offline_dict_translate<F>(
    text: &str,
    target_lang: &str,
    en_freq: F,
) -> Option<(String, &'static str)>
where
    F: FnMut(&str) -> u32,
{
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let actual_code = resolve_inline_target_code(trimmed, target_lang);
    if !actual_code.eq_ignore_ascii_case("en") && !actual_code.eq_ignore_ascii_case("zh") {
        return None;
    }

    if actual_code.eq_ignore_ascii_case("zh") {
        // 英 → 中：常见连写短语或单个纯英文词（不含句子标点）
        if trimmed.len() <= 40 && trimmed.bytes().all(|b| b.is_ascii_alphabetic() || b == b' ') {
            let compact: String = trimmed
                .bytes()
                .filter(|b| b.is_ascii_alphabetic())
                .map(|b| (b as char).to_ascii_lowercase())
                .collect();
            if !trimmed.contains(' ') {
                if let Some((_, zh)) = tj_filter::engloss::english_phrase(&compact) {
                    return Some((zh.to_string(), "中"));
                }
                let hits = tj_filter::engloss::translate_en_to_zh(&compact, 1);
                if let Some(first) = hits.into_iter().next() {
                    return Some((first, "中"));
                }
            } else if let Some((_, zh)) = tj_filter::engloss::english_phrase(&compact) {
                return Some((zh.to_string(), "中"));
            }
        }
        return None;
    }

    // 中 → 英：1..=4 个纯汉字词，仅接受精确义项匹配（过滤「不要」前缀误命中「不要脸...」等脏匹配）
    let char_count = trimmed.chars().count();
    if (1..=4).contains(&char_count)
        && trimmed
            .chars()
            .all(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
    {
        let hits = tj_filter::engloss::translate_zh_to_en(trimmed, 6, en_freq);
        for (word, gloss) in hits {
            if gloss_has_exact_zh_term(&gloss, trimmed) {
                return Some((word, "英"));
            }
        }
    }
    None
}

fn gloss_has_exact_zh_term(gloss: &str, query: &str) -> bool {
    if gloss.trim() == query {
        return true;
    }
    gloss
        .split(|c: char| {
            matches!(
                c,
                ',' | '，' | ';' | '；' | '、' | '/' | '·' | '(' | ')' | '（' | '）' | '[' | ']' | ' ' | '\t'
            )
        })
        .any(|seg| {
            let clean = seg
                .trim()
                .trim_start_matches(|c: char| c.is_ascii_alphabetic() || c == '.');
            clean.trim() == query
        })
}

/// 精简错误文案（适配单行译文栏，避免超长技术堆栈）
fn shorten_error(raw: &str) -> String {
    let s = raw.trim();
    if s.contains("超时") || s.to_ascii_lowercase().contains("timeout") {
        return "翻译超时，按回车重试".to_string();
    }
    if s.contains("API Key") || s.contains("密钥") || s.contains("HTTP 401") || s.contains("HTTP 403") {
        return "AI 密钥无效，请检查设置".to_string();
    }
    let clean: String = s.chars().take(36).collect();
    if s.chars().count() > 36 {
        format!("{clean}…")
    } else {
        clean
    }
}

struct PendingJob {
    req: TranslateRequest,
    ready_at: Instant,
}

struct WorkerState {
    pending: Option<PendingJob>,
    cache: VecDeque<((String, String), (String, String))>,
    shutdown: bool,
}

/// 边打边译后台异步调度器（防抖 + 单飞覆盖 + 64 条内存 LRU 缓存）
pub(crate) struct TranslateWorker {
    state: Arc<(Mutex<WorkerState>, Condvar)>,
    backends: Arc<Vec<Arc<dyn TranslateBackend>>>,
    debounce: Duration,
}

impl TranslateWorker {
    pub(crate) fn start(
        backends: Vec<Arc<dyn TranslateBackend>>,
        debounce: Duration,
        on_result: Arc<dyn Fn(TranslateResponse) + Send + Sync>,
    ) -> Self {
        let backends = Arc::new(backends);
        let worker_backends = Arc::clone(&backends);
        let state = Arc::new((
            Mutex::new(WorkerState {
                pending: None,
                cache: VecDeque::with_capacity(LRU_CAPACITY),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let worker_state = Arc::clone(&state);
        let _ = thread::Builder::new()
            .name("tj-translate".into())
            .spawn(move || {
                let (lock, cv) = &*worker_state;
                loop {
                    let req = {
                        let mut guard = lock.lock().unwrap();
                        loop {
                            if guard.shutdown {
                                return;
                            }
                            if let Some(ref job) = guard.pending {
                                let now = Instant::now();
                                if now >= job.ready_at {
                                    break guard.pending.take().unwrap().req;
                                }
                                let wait = job.ready_at.saturating_duration_since(now);
                                let (g, _) = cv.wait_timeout(guard, wait).unwrap();
                                guard = g;
                            } else {
                                guard = cv.wait(guard).unwrap();
                            }
                        }
                    };

                    let key = (req.target_lang.clone(), req.text.clone());
                    let cached = {
                        let guard = lock.lock().unwrap();
                        guard
                            .cache
                            .iter()
                            .find(|(k, _)| *k == key)
                            .map(|(_, v)| v.clone())
                    };

                    let translated = if let Some(hit) = cached {
                        Ok(hit)
                    } else {
                        let res = run_backends(&worker_backends, &req.text, &req.target_lang);
                        if let Ok((ref text, ref label)) = res {
                            let mut guard = lock.lock().unwrap();
                            guard.cache.retain(|(k, _)| *k != key);
                            if guard.cache.len() >= LRU_CAPACITY {
                                guard.cache.pop_front();
                            }
                            guard
                                .cache
                                .push_back((key, (text.clone(), label.clone())));
                        }
                        res
                    };

                    on_result(TranslateResponse {
                        session_id: req.session_id,
                        seq: req.seq,
                        source_text: req.text,
                        translated,
                    });
                }
            });

        Self {
            state,
            backends,
            debounce,
        }
    }

    /// 是否至少存在一个已就绪的整句翻译后端（已配 AI 接口或已安装本地 NMT 模型）
    pub(crate) fn has_available_backend(&self) -> bool {
        self.backends.iter().any(|b| b.is_available())
    }

    /// 提交翻译请求：若命中内存 LRU 缓存直接同步返回 `Some`，否则交后台防抖执行
    pub(crate) fn schedule(&self, req: TranslateRequest) -> Option<TranslateResponse> {
        let key = (req.target_lang.clone(), req.text.clone());
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap();
        if let Some((_, val)) = guard.cache.iter().find(|(k, _)| *k == key).cloned() {
            return Some(TranslateResponse {
                session_id: req.session_id,
                seq: req.seq,
                source_text: req.text,
                translated: Ok(val),
            });
        }
        let delay = if req.immediate {
            Duration::ZERO
        } else {
            self.debounce
        };
        guard.pending = Some(PendingJob {
            req,
            ready_at: Instant::now() + delay,
        });
        cv.notify_one();
        None
    }

    /// 取消指定会话尚未发出的防抖请求
    pub(crate) fn cancel(&self, session_id: u64) {
        let (lock, _) = &*self.state;
        let mut guard = lock.lock().unwrap();
        if guard
            .pending
            .as_ref()
            .is_some_and(|j| j.req.session_id == session_id)
        {
            guard.pending = None;
        }
    }
}

impl Drop for TranslateWorker {
    fn drop(&mut self) {
        let (lock, cv) = &*self.state;
        if let Ok(mut guard) = lock.lock() {
            guard.shutdown = true;
            cv.notify_all();
        }
    }
}

fn run_backends(
    backends: &[Arc<dyn TranslateBackend>],
    text: &str,
    target_lang: &str,
) -> Result<(String, String), TranslateError> {
    let mut last_err = TranslateError::NeedConfig;
    for b in backends {
        if !b.is_available() {
            continue;
        }
        match b.translate(text, target_lang) {
            Ok((out, label)) if !out.trim().is_empty() => {
                return Ok((out.trim().to_string(), label.to_string()));
            }
            Ok(_) => {
                last_err = TranslateError::Failed("返回结果为空".to_string());
            }
            Err(e) => {
                last_err = e;
            }
        }
    }
    Err(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    struct MockBackend {
        calls: Arc<AtomicUsize>,
        available: bool,
        fail: Option<String>,
    }

    impl TranslateBackend for MockBackend {
        fn is_available(&self) -> bool {
            self.available
        }

        fn translate(
            &self,
            text: &str,
            target_lang: &str,
        ) -> Result<(String, &'static str), TranslateError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(ref msg) = self.fail {
                return Err(TranslateError::Failed(msg.clone()));
            }
            let code = resolve_inline_target_code(text, target_lang);
            Ok((format!("[{code}]{text}"), short_lang_label(code)))
        }
    }

    #[test]
    fn lang_cycle_and_pill_labels_work() {
        assert_eq!(default_target_lang(""), "auto");
        assert_eq!(default_target_lang("en"), "auto");
        assert_eq!(default_target_lang("ja"), "ja");
        assert_eq!(next_target_lang("auto"), "en");
        assert_eq!(next_target_lang("zh-tw"), "auto");
        assert_eq!(lang_pill_text("auto", "", ""), "自动 ▾");
        assert_eq!(lang_pill_text("auto", "", "你好"), "中 → 英 ▾");
        assert_eq!(lang_pill_text("auto", "", "hello"), "英 → 中 ▾");
        assert_eq!(lang_pill_text("ja", "", "你好"), "→ 日 ▾");
    }

    #[test]
    fn worker_debounces_coalesces_and_caches_results() {
        let calls = Arc::new(AtomicUsize::new(0));
        let backend: Arc<dyn TranslateBackend> = Arc::new(MockBackend {
            calls: Arc::clone(&calls),
            available: true,
            fail: None,
        });
        let (tx, rx) = mpsc::channel();
        let worker = TranslateWorker::start(
            vec![backend, Arc::new(OfflineNmtBackend)],
            Duration::from_millis(25),
            Arc::new(move |resp| {
                let _ = tx.send(resp);
            }),
        );

        // 快速连续提交两条，前一条应被防抖合并，仅调用后端一次
        assert!(worker
            .schedule(TranslateRequest {
                session_id: 1,
                seq: 1,
                text: "今天".into(),
                target_lang: "auto".into(),
                immediate: false,
            })
            .is_none());
        assert!(worker
            .schedule(TranslateRequest {
                session_id: 1,
                seq: 2,
                text: "今天天气真好".into(),
                target_lang: "auto".into(),
                immediate: false,
            })
            .is_none());

        let resp = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(resp.seq, 2);
        assert_eq!(
            resp.translated,
            Ok(("[en]今天天气真好".to_string(), "英".to_string()))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 同句再次请求应直接同步命中 LRU 缓存，不新增后端调用
        let hit = worker
            .schedule(TranslateRequest {
                session_id: 1,
                seq: 3,
                text: "今天天气真好".into(),
                target_lang: "auto".into(),
                immediate: false,
            })
            .expect("should hit LRU cache synchronously");
        assert_eq!(hit.seq, 3);
        assert_eq!(
            hit.translated,
            Ok(("[en]今天天气真好".to_string(), "英".to_string()))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn worker_returns_need_config_when_no_backend_available() {
        let backend: Arc<dyn TranslateBackend> = Arc::new(MockBackend {
            calls: Arc::new(AtomicUsize::new(0)),
            available: false,
            fail: None,
        });
        let (tx, rx) = mpsc::channel();
        let worker = TranslateWorker::start(
            vec![backend, Arc::new(OfflineNmtBackend)],
            Duration::from_millis(5),
            Arc::new(move |resp| {
                let _ = tx.send(resp);
            }),
        );
        worker.schedule(TranslateRequest {
            session_id: 7,
            seq: 1,
            text: "这是一段完整的测试句子".into(),
            target_lang: "auto".into(),
            immediate: true,
        });
        let resp = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(resp.translated, Err(TranslateError::NeedConfig));
    }

    #[test]
    fn offline_dict_fast_path_skips_sentences_and_non_en_zh() {
        assert!(try_offline_dict_translate("今天天气真不错啊", "auto", |_| 0).is_none());
        assert!(try_offline_dict_translate("hello world today", "auto", |_| 0).is_none());
        assert!(try_offline_dict_translate("apple", "ja", |_| 0).is_none());
        // 前缀子串不构成精确词义，绝不可把「不要脸的家伙」误判为「不要」的译文
        assert!(!gloss_has_exact_zh_term("n. 不要脸的家伙, 混蛋", "不要"));
        assert!(gloss_has_exact_zh_term("n. 西瓜", "西瓜"));
        assert!(gloss_has_exact_zh_term("n. 苹果，苹果树", "苹果"));
    }
}
