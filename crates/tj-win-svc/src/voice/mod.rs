//! 桐家语音输入总控制器：
//! - 录音与转写分开，允许上一句识别时开始下一句。
//! - 支持三合一快捷家族（均围绕右 Alt）：
//!   - `右 Alt`：语音输入（支持智能短按锁定长口述 / 长按松手上屏；若有选中文字且开启 AI，自动进入选区语音改写）
//!   - `右 Alt + 空格`：语音翻译（悬浮条徽章可临时切换目标语）
//!   - `右 Alt + 回车`：划词翻译（不抢焦点白瓷卡片，支持双向互译、切语种、复制与固定）
//!   - `右 Alt + V`：一键重贴上次语音结果
//! - 本地离线（X-ASR 中英 + Silero VAD + 轻量 ITN）与云端 ASR 并列可选；
//! - 支持可选 AI 混合润色（去语气词/吃掉改口/分条/前台 App 自动场景风格/融合个人词库与术语词典）；
//! - 全部语音历史与术语仅保存于本机。

pub mod capture;
pub mod clipboard;
pub mod cloud;
mod ducking;
pub mod enhance;
pub mod history;
pub mod hook;
pub mod llm;
mod model_cache;
pub mod overlay;
pub mod phrases;
mod target;
use target::inspect_foreground_tsf;
#[cfg(test)]
mod tests;

use crate::{post_tsf_sync, PendingAsyncSync, ServiceCore, UserPrefs};
use capture::CaptureSession;
use cloud::CloudConfig;
use history::{VoiceHistoryItem, VoiceHistoryStore};
use llm::LlmConfig;
use model_cache::IdleCache;
use overlay::{NoticeTone, OverlayAnchor, OverlayKind, OverlayShowReq};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tj_asr::{
    qwen3_asr_files_present, qwen3_asr_total_bytes, vad_model_present, x_asr_files_present,
    Qwen3Asr, SileroVad, XAsr, VAD_MODEL_FILE,
};

enum LocalAsr {
    XAsr(XAsr),
    Qwen3(Qwen3Asr),
}

impl LocalAsr {
    fn model_dir(&self) -> &Path {
        match self {
            Self::XAsr(m) => m.model_dir(),
            Self::Qwen3(m) => m.model_dir(),
        }
    }

    #[cfg(test)]
    fn is_mapped(&self) -> bool {
        match self {
            Self::XAsr(m) => m.is_mapped(),
            Self::Qwen3(m) => m.is_mapped(),
        }
    }

    fn transcribe(
        &self,
        pcm_16k: &[f32],
        punctuate: bool,
        language: &str,
        hotwords: &[String],
    ) -> Result<String, tj_asr::AsrError> {
        match self {
            Self::XAsr(m) => m.transcribe(pcm_16k, punctuate),
            Self::Qwen3(m) => m.transcribe(pcm_16k, punctuate, language, hotwords),
        }
    }
}
use tj_core::DeferredTriggerKey;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_RMENU,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, PostMessageW,
};

const MIN_HOLD_MS: u128 = 260;
const VOICE_MODEL_IDLE: Duration = Duration::from_secs(120);
const SMART_TAP_LOCK_MS: u128 = 380;
const TRANSLATE_LANG_CYCLE: &[&str] = &["en", "ja", "ko", "zh", "fr", "de"];
const LOOKUP_LANG_CYCLE: &[&str] = &["zh", "en", "ja", "ko", "fr", "de"];

#[derive(Debug, Clone, serde::Serialize)]
pub struct VoiceStatusDto {
    pub model_installed: bool,
    pub model_dir: String,
    pub model_size_mb: f64,
    pub installed_models: Vec<String>,
    pub active_local_model: String,
    pub has_cloud_api_key: bool,
    pub has_llm_api_key: bool,
    pub conflict_with_deferred: bool,
    pub other_ime_supported: bool,
    pub history_count: usize,
    pub vocab_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VoiceRoute {
    Local,
    Cloud { fallback_local: bool },
    Unavailable,
}

const AUTO_CLOUD_MIN_AUDIO_MS: u64 = 6_000;

/// 根据引擎模式、音频时长、目标语言与双引擎就绪情况决定识别路由。
pub(crate) fn select_voice_route(
    engine: &str,
    audio_ms: u64,
    language: &str,
    local_ready: bool,
    cloud_ready: bool,
    fallback_local: bool,
) -> VoiceRoute {
    match engine {
        "cloud" => {
            if cloud_ready {
                VoiceRoute::Cloud {
                    fallback_local: fallback_local && local_ready,
                }
            } else if fallback_local && local_ready {
                VoiceRoute::Local
            } else {
                VoiceRoute::Unavailable
            }
        }
        "auto" => match (local_ready, cloud_ready) {
            (true, true) => {
                let prefer_cloud_lang = matches!(language, "ja" | "ko" | "yue");
                if audio_ms >= AUTO_CLOUD_MIN_AUDIO_MS || prefer_cloud_lang {
                    VoiceRoute::Cloud {
                        fallback_local: true,
                    }
                } else {
                    VoiceRoute::Local
                }
            }
            (true, false) => VoiceRoute::Local,
            (false, true) => VoiceRoute::Cloud {
                fallback_local: false,
            },
            (false, false) => VoiceRoute::Unavailable,
        },
        _ => {
            if local_ready {
                VoiceRoute::Local
            } else {
                VoiceRoute::Unavailable
            }
        }
    }
}

fn is_local_http_endpoint(url: &str) -> bool {
    let trimmed = url.trim().to_ascii_lowercase();
    trimmed.starts_with("http://127.0.0.1")
        || trimmed.starts_with("http://localhost")
        || trimmed.starts_with("http://[::1]")
}

#[derive(Clone)]
enum VoiceSessionMode {
    Dictate,
    Translate { target_lang: String },
    Rewrite { selected: String },
}

enum VoiceStage {
    Idle,
    Recording {
        session: CaptureSession,
        duck_guard: Option<ducking::AudioDuckGuard>,
        preview_stop: Arc<AtomicBool>,
        started_at: Instant,
        target_hwnd: isize,
        tsf_session_id: Option<u64>,
        voice_focus: Option<Arc<()>>,
        other_ime: bool,
        anchor: OverlayAnchor,
        mode: VoiceSessionMode,
        hands_free: bool,
        app_exe: Option<String>,
        app_name: String,
    },
}

type VoiceJob = Box<dyn FnOnce() + Send>;

/// 收音与恢复音量不能等待上一条转写。只有接收端排队，按原顺序取走已截止的音频。
fn finish_capture(
    session: CaptureSession,
    mut duck_guard: Option<ducking::AudioDuckGuard>,
    tail_ms: u64,
) -> std::sync::mpsc::Receiver<Result<Vec<f32>, String>> {
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    let deadline = Instant::now() + Duration::from_millis(tail_ms);
    // 建线程失败会 drop 捕获的 session 和音量保护，接收端得到断开错误。
    let _ = thread::Builder::new().name("tj-voice-stop".into()).spawn(move || {
        let remaining = deadline.saturating_duration_since(Instant::now()).as_millis() as u64;
        let pcm = session.finish_with_tail(remaining);
        if let Some(g) = duck_guard.as_mut() {
            g.restore();
        }
        let _ = send.send(pcm);
    });
    receive
}

/// 同一时刻只进行一次最终识别，按录音顺序上屏。最多暂存两条，避免长时间
/// 云端请求期间积累无限音频。发送端随控制器释放，工作线程随即退出。
#[derive(Default)]
struct VoiceJobs(Mutex<Option<std::sync::mpsc::SyncSender<VoiceJob>>>);

impl VoiceJobs {
    fn submit(&self, job: impl FnOnce() + Send + 'static) -> Result<(), ()> {
        let mut tx = self.0.lock().map_err(|_| ())?;
        if tx.is_none() {
            let (sender, rx) = std::sync::mpsc::sync_channel::<VoiceJob>(2);
            thread::Builder::new().name("tj-voice-transcribe".into()).spawn(move || {
                for work in rx {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
                }
            }).map_err(|_| ())?;
            *tx = Some(sender);
        }
        tx.as_ref().unwrap().try_send(Box::new(job)).map_err(|_| ())
    }
}

#[derive(Clone)]
struct LookupCardState {
    source_text: String,
    target_code: String,
    lang_label: String,
    translated: String,
    loading: bool,
    pinned: bool,
    copied: bool,
    anchor: OverlayAnchor,
}

pub struct VoiceController {
    data_dir: PathBuf,
    api_key_path: PathBuf,
    llm_key_path: PathBuf,
    vocab_path: PathBuf,
    history: VoiceHistoryStore,
    notify_hwnd: isize,
    stage: Mutex<VoiceStage>,
    generation: AtomicUsize,
    jobs: VoiceJobs,
    lookup_state: Mutex<Option<LookupCardState>>,
    mic_test: Mutex<Option<capture::MicTestMonitor>>,
    ai_cooldown_until: Mutex<Option<Instant>>,
    // 检测人声不必等待大模型加载。预览和最终识别共享同一个识别器。
    vad: IdleCache<SileroVad>,
    recognizer: IdleCache<LocalAsr>,
}

impl VoiceController {
    pub fn new(data_dir: PathBuf, api_key_path: PathBuf, notify_hwnd: isize) -> Self {
        let prefs_dir = api_key_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let llm_key_path = prefs_dir.join("voice_llm_api_key.bin");
        let vocab_path = prefs_dir.join("voice_vocab.txt");
        let history_path = prefs_dir.join("voice_history.jsonl");
        Self {
            data_dir,
            api_key_path,
            llm_key_path,
            vocab_path,
            history: VoiceHistoryStore::open(history_path),
            notify_hwnd,
            stage: Mutex::new(VoiceStage::Idle),
            generation: AtomicUsize::new(0),
            jobs: VoiceJobs::default(),
            lookup_state: Mutex::new(None),
            mic_test: Mutex::new(None),
            ai_cooldown_until: Mutex::new(None),
            vad: IdleCache::new(VOICE_MODEL_IDLE),
            recognizer: IdleCache::new(VOICE_MODEL_IDLE),
        }
    }

    fn tier_files_present(tier: &str, dir: &Path) -> bool {
        if tier == "large" {
            qwen3_asr_files_present(dir)
        } else {
            x_asr_files_present(dir)
        }
    }

    pub fn x_asr_dir_for_tier(&self, tier: &str) -> PathBuf {
        let folder = if tier == "large" { "qwen3-asr" } else { "x-asr" };
        let mut candidates: Vec<PathBuf> = Vec::new();
        if tier != "large" {
            if let Some(env_dir) = std::env::var_os("TJ_XASR_DIR") {
                candidates.push(PathBuf::from(env_dir));
            }
            if let Some(env_dir) = std::env::var_os("TJ_ASR_DIR") {
                candidates.push(PathBuf::from(env_dir));
            }
        }
        candidates.push(self.data_dir.join("asr").join(folder));
        if let Some(dir) = tj_ipc::voice_package_dir() {
            candidates.push(dir.join(folder));
        }
        if let Some(parent) = self.data_dir.parent() {
            candidates.push(parent.join("data").join("asr").join(folder));
            if let Some(grand) = parent.parent() {
                candidates.push(grand.join("data").join("asr").join(folder));
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            for anc in exe.ancestors().skip(1).take(4) {
                candidates.push(anc.join("data").join("asr").join(folder));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("data").join("asr").join(folder));
        }
        if let Some(found) = candidates
            .into_iter()
            .find(|p| Self::tier_files_present(tier, p))
        {
            return found;
        }
        self.data_dir.join("asr").join(folder)
    }

    pub fn x_asr_dir(&self) -> PathBuf {
        self.x_asr_dir_for_tier("standard")
    }

    fn resolve_active_local_dir(&self, preferred_tier: &str) -> Option<(String, PathBuf)> {
        let primary = if preferred_tier == "large" {
            "large"
        } else {
            "standard"
        };
        let p_dir = self.x_asr_dir_for_tier(primary);
        if Self::tier_files_present(primary, &p_dir) {
            return Some((primary.to_string(), p_dir));
        }
        let fallback = if primary == "large" {
            "standard"
        } else {
            "large"
        };
        let f_dir = self.x_asr_dir_for_tier(fallback);
        if Self::tier_files_present(fallback, &f_dir) {
            return Some((fallback.to_string(), f_dir));
        }
        None
    }

    fn installed_local_tiers(&self) -> Vec<String> {
        let mut out = Vec::new();
        if Self::tier_files_present("standard", &self.x_asr_dir_for_tier("standard")) {
            out.push("standard".to_string());
        }
        if Self::tier_files_present("large", &self.x_asr_dir_for_tier("large")) {
            out.push("large".to_string());
        }
        out
    }

    fn has_usable_cloud(&self, prefs: &UserPrefs) -> bool {
        cloud::has_saved_api_key(&self.api_key_path)
            || is_local_http_endpoint(&prefs.voice_cloud_base_url)
    }

    pub fn vad_model_path(&self) -> PathBuf {
        let mut candidates: Vec<PathBuf> = Vec::new();
        candidates.push(self.data_dir.join("asr").join("vad").join(VAD_MODEL_FILE));
        if let Some(parent) = self.data_dir.parent() {
            candidates.push(
                parent
                    .join("data")
                    .join("asr")
                    .join("vad")
                    .join(VAD_MODEL_FILE),
            );
            if let Some(grand) = parent.parent() {
                candidates.push(
                    grand
                        .join("data")
                        .join("asr")
                        .join("vad")
                        .join(VAD_MODEL_FILE),
                );
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            for anc in exe.ancestors().skip(1).take(4) {
                candidates.push(anc.join("data").join("asr").join("vad").join(VAD_MODEL_FILE));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("data").join("asr").join("vad").join(VAD_MODEL_FILE));
        }
        if let Some(found) = candidates.into_iter().find(|p| vad_model_present(p)) {
            return found;
        }
        self.data_dir.join("asr").join("vad").join(VAD_MODEL_FILE)
    }

    fn any_local_model_present(&self) -> bool {
        !self.installed_local_tiers().is_empty()
    }

    pub fn ort_hint_dir(&self) -> PathBuf {
        self.data_dir.join("neural")
    }

    pub fn api_key_path(&self) -> &Path {
        &self.api_key_path
    }

    pub fn llm_key_path(&self) -> &Path {
        &self.llm_key_path
    }

    pub fn read_vocab_raw(&self) -> String {
        std::fs::read_to_string(&self.vocab_path).unwrap_or_default()
    }

    pub fn save_vocab_raw(&self, content: &str) -> Result<usize, String> {
        if let Some(parent) = self.vocab_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&self.vocab_path, content).map_err(|e| format!("保存词典失败：{e}"))?;
        Ok(llm::parse_vocab_lines(content).len())
    }

    pub fn list_history(&self, mode: &str, query: &str, limit: usize) -> Vec<VoiceHistoryItem> {
        self.history.list(mode, query, limit)
    }

    pub fn delete_history(&self, id: u64) -> bool {
        self.history.delete(id)
    }

    pub fn clear_history(&self) {
        self.history.clear();
    }

    pub fn list_microphones(&self) -> Vec<capture::AudioInputDevice> {
        capture::list_input_devices()
    }

    pub fn start_mic_test(&self, device_id: Option<String>) {
        self.stop_mic_test();
        if let Ok(mut g) = self.mic_test.lock() {
            *g = Some(capture::MicTestMonitor::start(device_id));
        }
    }

    pub fn stop_mic_test(&self) {
        let prev = self.mic_test.lock().ok().and_then(|mut g| g.take());
        if let Some(m) = prev {
            m.stop();
        }
    }

    pub fn poll_mic_test(&self) -> (bool, u32, [u32; 5]) {
        if let Ok(g) = self.mic_test.lock() {
            if let Some(ref m) = *g {
                let (lvl, bands) = m.snapshot();
                return (true, lvl, bands);
            }
        }
        (false, 0, [0; 5])
    }

    fn ai_in_cooldown(&self) -> bool {
        self.ai_cooldown_until
            .lock()
            .ok()
            .and_then(|g| *g)
            .map(|until| Instant::now() < until)
            .unwrap_or(false)
    }

    fn mark_ai_failed(&self) {
        if let Ok(mut g) = self.ai_cooldown_until.lock() {
            *g = Some(Instant::now() + Duration::from_secs(180));
        }
    }

    pub fn reset_ai_cooldown(&self) {
        if let Ok(mut g) = self.ai_cooldown_until.lock() {
            *g = None;
        }
    }

    fn has_usable_llm(&self, prefs: &UserPrefs) -> bool {
        if self.ai_in_cooldown() {
            return false;
        }
        if prefs.voice_ai_base_url.trim().is_empty() || prefs.voice_ai_model.trim().is_empty() {
            return false;
        }
        let low = prefs.voice_ai_base_url.trim().to_ascii_lowercase();
        let is_local = low.starts_with("http://127.0.0.1")
            || low.starts_with("http://localhost")
            || low.starts_with("http://[::1]");
        is_local || cloud::has_saved_api_key(&self.llm_key_path)
    }

    fn build_llm_config(&self, prefs: &UserPrefs) -> LlmConfig {
        LlmConfig {
            base_url: prefs.voice_ai_base_url.clone(),
            api_key: cloud::load_encrypted_api_key(&self.llm_key_path),
            model: prefs.voice_ai_model.clone(),
            custom_prompt: prefs.voice_ai_custom_prompt.clone(),
        }
    }

    /// 融合用户「语音术语词典」与桐家 `userdb` 高频个人词条，供 AI 润色/翻译保护专有名词。
    fn collect_vocab_terms(&self, core: &ServiceCore) -> (Vec<llm::VocabEntry>, Vec<String>) {
        let entries = llm::parse_vocab_lines(&self.read_vocab_raw());
        let mut terms: Vec<String> = entries.iter().map(|e| e.term.clone()).collect();
        if let Ok(udb) = core.userdb.read() {
            for w in udb.list_user_words("", 40) {
                if w.word.chars().count() >= 2 && !terms.contains(&w.word) {
                    terms.push(w.word);
                }
            }
        }
        (entries, terms)
    }

    pub fn status(&self, prefs: &UserPrefs) -> VoiceStatusDto {
        let installed_models = self.installed_local_tiers();
        let active = self.resolve_active_local_dir(&prefs.voice_local_model);
        let installed = active.is_some();
        let (active_local_model, x_dir) = active
            .unwrap_or_else(|| (prefs.voice_local_model.clone(), self.x_asr_dir()));
        // 只统计当前激活本地规格的 ONNX 文件大小，不启动识别器。
        let bytes: u64 = if !installed {
            0
        } else if active_local_model == "large" {
            qwen3_asr_total_bytes(&x_dir)
        } else {
            use tj_asr::x_asr::{DECODER_FILE, ENCODER_FILE, JOINER_FILE};
            [ENCODER_FILE, DECODER_FILE, JOINER_FILE]
                .iter()
                .filter_map(|file| std::fs::metadata(x_dir.join(file)).ok())
                .map(|meta| meta.len())
                .sum()
        };
        let size_mb = (bytes as f64 * 10.0 / (1024.0 * 1024.0)).round() / 10.0;
        let vocab_count = llm::parse_vocab_lines(&self.read_vocab_raw()).len();
        let history_count = self.history.count();
        VoiceStatusDto {
            model_installed: installed,
            model_dir: x_dir.display().to_string(),
            model_size_mb: size_mb,
            installed_models,
            active_local_model,
            has_cloud_api_key: cloud::has_saved_api_key(&self.api_key_path),
            has_llm_api_key: cloud::has_saved_api_key(&self.llm_key_path),
            conflict_with_deferred: is_right_alt_conflict(prefs),
            other_ime_supported: true,
            history_count,
            vocab_count,
        }
    }

    /// 将当前偏好同步给全局低级键盘钩子。
    pub fn sync_hook_from_prefs(&self, prefs: &UserPrefs) {
        hook::set_voice_enabled(prefs.voice_enabled);
        hook::set_deferred_conflict(is_right_alt_conflict(prefs));
    }

    /// 同步常驻悬浮语音条（常驻底部 / 晃鼠呼出 / 关闭）的开关、品牌色与单击/长按手势回调。
    pub fn sync_floating_bar(self: &Arc<Self>, core: &Arc<ServiceCore>) {
        let prefs = core.snapshot_prefs();
        let (accent, light, _) = resolve_theme_flags(&prefs);
        let mode = resolve_dock_mode(&prefs);

        let this_start = Arc::clone(self);
        let core_start = Arc::clone(core);
        let on_start: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(move |is_hold| {
            this_start.on_bar_start(&core_start, is_hold);
        });

        let this_stop = Arc::clone(self);
        let core_stop = Arc::clone(core);
        let on_stop: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            this_stop.on_bar_stop(&core_stop);
        });

        overlay::configure_dock(overlay::DockConfig {
            mode,
            accent,
            light,
            on_start: Some(on_start),
            on_stop: Some(on_stop),
        });
    }

    /// 偏好变更后轻量同步悬浮条模式与品牌主题色（保留已绑定回调）。
    pub fn sync_floating_bar_prefs(&self, prefs: &UserPrefs) {
        let (accent, light, _) = resolve_theme_flags(prefs);
        overlay::update_dock_state(resolve_dock_mode(prefs), accent, light);
    }

    /// 悬浮语音条直接单击（is_hold=false，锁定持续录音）或长按（is_hold=true，松手结束）启动录音。
    pub fn on_bar_start(self: &Arc<Self>, core: &Arc<ServiceCore>, is_hold: bool) {
        let prefs = core.snapshot_prefs();
        if !prefs.voice_enabled {
            return;
        }
        let before = self.generation.load(Ordering::Acquire);
        self.start_recording_with_mode(core, VoiceSessionMode::Dictate, !is_hold, false);
        let generation = self.generation.load(Ordering::Acquire);
        if generation == before {
            return;
        }
        self.spawn_selection_rewrite_probe(core, &prefs, generation);
    }

    /// 悬浮语音条再点一下 / 长按松开：立即结束录音并进入识别上屏。
    pub fn on_bar_stop(self: &Arc<Self>, core: &Arc<ServiceCore>) {
        self.on_key_up(core, true);
    }

    /// 悬浮工具栏 / 托盘菜单点击语音入口：录音中则结束上屏，未开启则跳转语音设置，否则启动免提口述。
    pub fn toggle_dictation(self: &Arc<Self>, core: &Arc<ServiceCore>) {
        if hook::is_recording_flag() {
            self.on_bar_stop(core);
            return;
        }
        let prefs = core.snapshot_prefs();
        if !prefs.voice_enabled {
            crate::settings_ui::open_settings_window_tab(Arc::clone(core), Some("voice"));
            return;
        }
        self.on_bar_start(core, false);
    }

    fn show_listening_overlay(
        self: &Arc<Self>,
        core: &Arc<ServiceCore>,
        meter: Arc<capture::LiveMeter>,
        mode: &VoiceSessionMode,
        hands_free: bool,
        anchor: OverlayAnchor,
        prefs: &UserPrefs,
    ) {
        let (accent, light, material) = resolve_theme_flags(prefs);
        let this_cancel = Arc::clone(self);
        let on_cancel: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            this_cancel.on_cancel();
        });
        let this_confirm = Arc::clone(self);
        let core_confirm = Arc::clone(core);
        let on_confirm: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            this_confirm.on_key_up(&core_confirm, true);
        });

        let (badge, on_badge): (Option<String>, Option<Arc<dyn Fn() + Send + Sync>>) = match mode {
            VoiceSessionMode::Translate { target_lang } => {
                let label = format!("语音翻译 · {} ▾", llm::target_lang_label(target_lang));
                let this_b = Arc::clone(self);
                let core_b = Arc::clone(core);
                let cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                    this_b.cycle_translate_target(&core_b);
                });
                (Some(label), Some(cb))
            }
            VoiceSessionMode::Rewrite { selected } => {
                let n = selected.chars().count();
                (Some(format!("选区改写 · 已选 {n} 字")), None)
            }
            VoiceSessionMode::Dictate => (None, None),
        };

        overlay::show(OverlayShowReq {
            kind: OverlayKind::Listening {
                meter,
                hold_mode: !hands_free,
                badge,
                on_badge,
                on_cancel,
                on_confirm,
            },
            anchor,
            accent,
            light,
            material,
        });
    }

    fn cycle_translate_target(self: &Arc<Self>, core: &Arc<ServiceCore>) {
        let prefs = core.snapshot_prefs();
        let next_state = {
            let mut guard = self.stage.lock().unwrap();
            match &mut *guard {
                VoiceStage::Recording {
                    session,
                    mode: VoiceSessionMode::Translate { target_lang },
                    hands_free,
                    anchor,
                    ..
                } => {
                    let pos = TRANSLATE_LANG_CYCLE
                        .iter()
                        .position(|&c| c == target_lang.as_str())
                        .unwrap_or(0);
                    let next = TRANSLATE_LANG_CYCLE[(pos + 1) % TRANSLATE_LANG_CYCLE.len()];
                    *target_lang = next.to_string();
                    Some((
                        session.meter(),
                        VoiceSessionMode::Translate {
                            target_lang: target_lang.clone(),
                        },
                        *hands_free,
                        *anchor,
                    ))
                }
                _ => None,
            }
        };
        if let Some((meter, mode, hf, anchor)) = next_state {
            self.show_listening_overlay(core, meter, &mode, hf, anchor, &prefs);
        }
    }

    fn start_recording_with_mode(
        self: &Arc<Self>,
        core: &Arc<ServiceCore>,
        mode: VoiceSessionMode,
        hands_free: bool,
        from_hotkey: bool,
    ) {
        let prefs = core.snapshot_prefs();
        if !prefs.voice_enabled {
            return;
        }
        if from_hotkey && is_right_alt_conflict(&prefs) {
            self.on_conflict(core);
            return;
        }

        let fg_hwnd = unsafe { GetForegroundWindow() as isize };
        let (tsf_sid, caret_anchor, suppress_tsf) = inspect_foreground_tsf(core, fg_hwnd);
        if suppress_tsf {
            return;
        }
        let voice_focus = match tsf_sid {
            Some(id) => {
                let slots = core.sessions.lock().unwrap();
                let Some(slot) = slots.get(&id) else { return };
                Some(slot.voice_focus.clone())
            }
            None => None,
        };
        let other_ime = tsf_sid.is_none();
        if other_ime && !prefs.voice_other_ime_enabled {
            return;
        }

        let (accent, light, material) = resolve_theme_flags(&prefs);
        let local_ready = self.any_local_model_present();
        let cloud_ready = self.has_usable_cloud(&prefs);
        let route_check = select_voice_route(
            &prefs.voice_engine,
            0,
            &prefs.voice_language,
            local_ready,
            cloud_ready,
            prefs.voice_cloud_fallback_local,
        );
        if route_check == VoiceRoute::Unavailable {
            let (text, sub) = match prefs.voice_engine.as_str() {
                "cloud" => (
                    "未配置云端语音 AI".into(),
                    Some("请在「设置 → AI → 语音 AI」填写 API Key，或切回本地离线".into()),
                ),
                "auto" => (
                    "尚未准备语音识别引擎".into(),
                    Some("请在「设置 → 语音输入」下载离线模型，或在「AI → 语音 AI」配置云端接口".into()),
                ),
                _ => (
                    "未安装本地语音模型".into(),
                    Some("请在「设置 → 语音输入」下载离线模型，或切换云端识别".into()),
                ),
            };
            overlay::show(OverlayShowReq {
                kind: OverlayKind::Notice {
                    text,
                    sub,
                    tone: NoticeTone::Warn,
                    auto_hide_ms: 3200,
                },
                anchor: caret_anchor,
                accent,
                light,
                material,
            });
            return;
        }

        let app_exe = crate::foreground_process_exe();
        let app_name = app_exe
            .as_deref()
            .map(crate::friendly_app_name)
            .unwrap_or_default();

        let mut guard = self.stage.lock().unwrap();
        if !matches!(*guard, VoiceStage::Idle) {
            return;
        }

        let generation = self.generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let notify_hwnd = self.notify_hwnd;
        let auto_stop_cb = Arc::new(move || unsafe {
            if notify_hwnd != 0 {
                let _ = PostMessageW(notify_hwnd as HWND, hook::WM_APP_VOICE_AUTO_STOP, generation, 0);
            }
        });
        // 若正在设置页测麦，正式录音前自动释放测麦独占
        self.stop_mic_test();
        let mic_id = (!prefs.voice_mic_id.trim().is_empty() && prefs.voice_mic_id != "default")
            .then(|| prefs.voice_mic_id.clone());
        let duck_guard = Some(ducking::AudioDuckGuard::engage());
        let session = CaptureSession::start_with_device(mic_id, auto_stop_cb);
        session.set_hands_free(hands_free);
        let meter = session.meter();
        let live_buf = session.live_buffer();
        let preview_stop = Arc::new(AtomicBool::new(false));
        let mode_clone = mode.clone();

        *guard = VoiceStage::Recording {
            session,
            duck_guard,
            preview_stop: Arc::clone(&preview_stop),
            started_at: Instant::now(),
            target_hwnd: fg_hwnd,
            tsf_session_id: tsf_sid,
            voice_focus,
            other_ime,
            anchor: caret_anchor,
            mode,
            hands_free,
            app_exe,
            app_name,
        };
        drop(guard);
        hook::set_recording_flag(true);
        self.prepare_recording_async(&prefs);

        if prefs.voice_live_preview && self.any_local_model_present() {
            let this_prev = Arc::clone(self);
            let stop_prev = Arc::clone(&preview_stop);
            let prefs_prev = prefs.clone();
            let traditional = prefs.traditional_mode;
            let _ = thread::Builder::new()
                .name("tj-voice-preview".into())
                .spawn(move || {
                    for _ in 0..9 {
                        if stop_prev.load(Ordering::Acquire) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(40));
                    }
                    if !this_prev.any_local_model_present() {
                        return;
                    }
                    let mut last_raw_len: usize = 0;
                    let mut last_text = String::new();
                    while !stop_prev.load(Ordering::Acquire) {
                        let preview = this_prev.ready_recognizer().and_then(|model| {
                            capture::snapshot_live_pcm_16k(&live_buf, 14, last_raw_len)
                                .map(|(len, pcm)| (model, len, pcm))
                        });
                        if let Some((model, raw_len, pcm_16k)) = preview {
                            last_raw_len = raw_len;
                            let enh_prev = enhance::enhance_speech_16k(&pcm_16k);
                            if enh_prev.likely_noise_only {
                                continue;
                            }
                            if let Some(preview_pcm) =
                                this_prev.filter_speech_with_vad(&enh_prev.pcm)
                            {
                                if stop_prev.load(Ordering::Acquire) {
                                    return;
                                }
                                let padded = enhance::pad_speech_edges_16k(&preview_pcm, 80);
                                if let Ok(raw_text) = model.transcribe(
                                    &padded,
                                    prefs_prev.voice_punctuate,
                                    &prefs_prev.voice_language,
                                    &[],
                                ) {
                                    if stop_prev.load(Ordering::Acquire) {
                                        return;
                                    }
                                    let cleaned = raw_text.trim().to_string();
                                    if !cleaned.is_empty()
                                        && !enhance::is_likely_hallucination(
                                            &cleaned,
                                            enh_prev.snr_ratio < 2.0,
                                        )
                                    {
                                        let shown = if traditional {
                                            tj_filter::s2t::global().convert(&cleaned)
                                        } else {
                                            cleaned
                                        };
                                        if shown != last_text {
                                            last_text = shown.clone();
                                            overlay::update_preview_text(shown);
                                        }
                                    }
                                }
                            }
                        }
                        for _ in 0..9 {
                            if stop_prev.load(Ordering::Acquire) {
                                return;
                            }
                            thread::sleep(Duration::from_millis(40));
                        }
                    }
                });
        }

        self.show_listening_overlay(core, meter, &mode_clone, hands_free, caret_anchor, &prefs);
    }

    /// 收到右 Alt 按下事件：开始录音；若已配置 AI 且开启选区改写，后台极速探测是否有选中文字。
    pub fn on_auto_stop(self: &Arc<Self>, core: &Arc<ServiceCore>, generation: usize) {
        if self.generation.load(Ordering::Acquire) == generation {
            self.on_key_up(core, true);
        }
    }

    fn spawn_selection_rewrite_probe(
        self: &Arc<Self>,
        core: &Arc<ServiceCore>,
        prefs: &UserPrefs,
        generation: usize,
    ) {
        // 仅当用户主动开启 AI 整理与选区改写且配置了可用接口时才探测选区，平时零开销不发 Ctrl+C
        if prefs.voice_ai_polish && prefs.voice_selection_rewrite && self.has_usable_llm(prefs) {
            let this = Arc::clone(self);
            let core_c = Arc::clone(core);
            let _ = thread::Builder::new()
                .name("tj-voice-sel-probe".into())
                .spawn(move || {
                    if let Some(selected) = capture_selected_text_safely() {
                        let prefs_now = core_c.snapshot_prefs();
                        let updated = {
                            let mut guard = this.stage.lock().unwrap();
                            match &mut *guard {
                                VoiceStage::Recording {
                                    session,
                                    mode,
                                    hands_free,
                                    anchor,
                                    ..
                                } if this.generation.load(Ordering::Acquire) == generation
                                    && matches!(*mode, VoiceSessionMode::Dictate) =>
                                {
                                    *mode = VoiceSessionMode::Rewrite { selected };
                                    Some((session.meter(), mode.clone(), *hands_free, *anchor))
                                }
                                _ => None,
                            }
                        };
                        if let Some((meter, mode, hf, anchor)) = updated {
                            this.show_listening_overlay(
                                &core_c,
                                meter_clone(&meter),
                                &mode,
                                hf,
                                anchor,
                                &prefs_now,
                            );
                        }
                    }
                });
        }
    }

    pub fn on_key_down(self: &Arc<Self>, core: &Arc<ServiceCore>) {
        let prefs = core.snapshot_prefs();
        if !prefs.voice_enabled {
            return;
        }
        // 以 UI 线程收到的按键顺序为准，避免快速双击时钩子线程尚未看到录音标志。
        if matches!(*self.stage.lock().unwrap(), VoiceStage::Recording { hands_free: true, .. }) {
            self.on_key_up(core, true);
            return;
        }
        let before = self.generation.load(Ordering::Acquire);
        self.start_recording_with_mode(core, VoiceSessionMode::Dictate, false, true);
        let generation = self.generation.load(Ordering::Acquire);
        if generation == before {
            return;
        }

        self.spawn_selection_rewrite_probe(core, &prefs, generation);
    }

    /// 收到 `右 Alt + 空格`：进入/切换「语音翻译」免按住模式。
    pub fn on_translate_combo(self: &Arc<Self>, core: &Arc<ServiceCore>) {
        let prefs = core.snapshot_prefs();
        if !prefs.voice_enabled {
            return;
        }
        if !prefs.voice_other_ime_enabled && matches!(*self.stage.lock().unwrap(), VoiceStage::Idle) {
            return;
        }
        if !self.has_usable_llm(&prefs) {
            self.on_cancel();
            let (accent, light, material) = resolve_theme_flags(&prefs);
            let fg_hwnd = unsafe { GetForegroundWindow() as isize };
            let (_, anchor, _) = inspect_foreground_tsf(core, fg_hwnd);
            overlay::show(OverlayShowReq {
                kind: OverlayKind::Notice {
                    text: "语音翻译需先配置 AI 模型".into(),
                    sub: Some("请在「设置 → 语音输入 → AI 智能整理与翻译」填写接口与密钥".into()),
                    tone: NoticeTone::Warn,
                    auto_hide_ms: 2800,
                },
                anchor,
                accent,
                light,
                material,
            });
            return;
        }

        // 若刚因右 Alt 按下已开启录音，原地切换为语音翻译 + 免按住，零丢字
        let switched = {
            let mut guard = self.stage.lock().unwrap();
            match &mut *guard {
                VoiceStage::Recording {
                    session,
                    mode,
                    hands_free,
                    anchor,
                    ..
                } => {
                    *hands_free = true;
                    session.set_hands_free(true);
                    *mode = VoiceSessionMode::Translate {
                        target_lang: prefs.voice_translate_target.clone(),
                    };
                    Some((session.meter(), mode.clone(), *anchor))
                }
                _ => None,
            }
        };
        if let Some((meter, mode, anchor)) = switched {
            self.show_listening_overlay(core, meter, &mode, true, anchor, &prefs);
        } else {
            self.start_recording_with_mode(
                core,
                VoiceSessionMode::Translate {
                    target_lang: prefs.voice_translate_target.clone(),
                },
                true,
                true,
            );
        }
    }

    /// 收到 `右 Alt + 回车`：划词翻译（无损读选区 → 弹出不抢焦点的白瓷译文卡片）。
    pub fn on_lookup_combo(self: &Arc<Self>, core: &Arc<ServiceCore>) {
        let prefs = core.snapshot_prefs();
        if !prefs.voice_enabled || !prefs.voice_lookup_enabled {
            return;
        }
        // 取消刚因按下右 Alt 开启的录音
        self.cancel_recording_silently();

        let (accent, light, material) = resolve_theme_flags(&prefs);
        let fg_hwnd = unsafe { GetForegroundWindow() as isize };
        let (sid, anchor, suppressed) = inspect_foreground_tsf(core, fg_hwnd);
        if suppressed || (sid.is_none() && !prefs.voice_other_ime_enabled) {
            return;
        }

        if !self.has_usable_llm(&prefs) {
            overlay::show(OverlayShowReq {
                kind: OverlayKind::Notice {
                    text: "划词翻译需先配置 AI 模型".into(),
                    sub: Some("请在「设置 → 语音输入 → AI 智能整理与翻译」填写接口与密钥".into()),
                    tone: NoticeTone::Warn,
                    auto_hide_ms: 2800,
                },
                anchor,
                accent,
                light,
                material,
            });
            return;
        }

        let this = Arc::clone(self);
        let core_c = Arc::clone(core);
        let _ = thread::Builder::new()
            .name("tj-voice-lookup".into())
            .spawn(move || {
                // 等待用户松开回车/右Alt 避免干扰 Ctrl+C
                thread::sleep(Duration::from_millis(60));
                let Some(selected) = capture_selected_text_safely() else {
                    overlay::show(OverlayShowReq {
                        kind: OverlayKind::Notice {
                            text: "请先选中要翻译的文字".into(),
                            sub: None,
                            tone: NoticeTone::Info,
                            auto_hide_ms: 1300,
                        },
                        anchor,
                        accent,
                        light,
                        material,
                    });
                    return;
                };
                let app_name = crate::foreground_process_exe()
                    .as_deref()
                    .map(crate::friendly_app_name)
                    .unwrap_or_default();
                let preferred = prefs.voice_lookup_target.clone();
                let init_label = format!("译为{}", llm::target_lang_label(&preferred));
                let st = LookupCardState {
                    source_text: selected,
                    target_code: preferred,
                    lang_label: init_label,
                    translated: String::new(),
                    loading: true,
                    pinned: false,
                    copied: false,
                    anchor,
                };
                if let Ok(mut g) = this.lookup_state.lock() {
                    *g = Some(st);
                }
                this.render_lookup_card(&core_c);
                this.run_lookup_translation(&core_c, app_name);
            });
    }

    fn render_lookup_card(self: &Arc<Self>, core: &Arc<ServiceCore>) {
        let prefs = core.snapshot_prefs();
        let (accent, light, material) = resolve_theme_flags(&prefs);
        let snap = self.lookup_state.lock().ok().and_then(|g| g.clone());
        let Some(st) = snap else { return };

        let this_copy = Arc::clone(self);
        let core_copy = Arc::clone(core);
        let on_copy: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let text_to_copy = {
                let Ok(mut g) = this_copy.lookup_state.lock() else {
                    return;
                };
                if let Some(s) = g.as_mut() {
                    if !s.translated.is_empty() {
                        s.copied = true;
                        Some(s.translated.clone())
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(txt) = text_to_copy {
                unsafe {
                    let _ = crate::write_clipboard_text_raw(&txt);
                }
                this_copy.render_lookup_card(&core_copy);
            }
        });

        let this_lang = Arc::clone(self);
        let core_lang = Arc::clone(core);
        let on_cycle_lang: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let changed = {
                let Ok(mut g) = this_lang.lookup_state.lock() else {
                    return;
                };
                if let Some(s) = g.as_mut() {
                    let pos = LOOKUP_LANG_CYCLE
                        .iter()
                        .position(|&c| c == s.target_code.as_str())
                        .unwrap_or(0);
                    let next = LOOKUP_LANG_CYCLE[(pos + 1) % LOOKUP_LANG_CYCLE.len()];
                    s.target_code = next.to_string();
                    s.lang_label = format!("译为{}", llm::target_lang_label(next));
                    s.loading = true;
                    s.copied = false;
                    true
                } else {
                    false
                }
            };
            if changed {
                this_lang.render_lookup_card(&core_lang);
                let t2 = Arc::clone(&this_lang);
                let c2 = Arc::clone(&core_lang);
                let _ = thread::Builder::new()
                    .name("tj-voice-lookup-re".into())
                    .spawn(move || {
                        t2.run_lookup_translation(&c2, String::new());
                    });
            }
        });

        let this_pin = Arc::clone(self);
        let core_pin = Arc::clone(core);
        let on_toggle_pin: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Ok(mut g) = this_pin.lookup_state.lock() {
                if let Some(s) = g.as_mut() {
                    s.pinned = !s.pinned;
                }
            }
            this_pin.render_lookup_card(&core_pin);
        });

        overlay::show(OverlayShowReq {
            kind: OverlayKind::TranslateCard {
                lang_label: st.lang_label,
                text: st.translated,
                loading: st.loading,
                pinned: st.pinned,
                copied: st.copied,
                on_copy,
                on_cycle_lang,
                on_toggle_pin,
            },
            anchor: st.anchor,
            accent,
            light,
            material,
        });
    }

    fn run_lookup_translation(self: &Arc<Self>, core: &Arc<ServiceCore>, app_name: String) {
        let prefs = core.snapshot_prefs();
        let cfg = self.build_llm_config(&prefs);
        let req = self
            .lookup_state
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|s| (s.source_text.clone(), s.target_code.clone())));
        let Some((src, target)) = req else { return };
        let t0 = Instant::now();
        match llm::lookup_translate(&cfg, &src, &target) {
            Ok((translated, actual_lang)) => {
                let ms = t0.elapsed().as_millis().min(u32::MAX as u128) as u32;
                if let Ok(mut g) = self.lookup_state.lock() {
                    if let Some(s) = g.as_mut() {
                        s.lang_label = format!("译为{actual_lang}");
                        s.translated = translated.clone();
                        s.loading = false;
                        s.copied = false;
                    }
                }
                self.history.record(
                    "lookup",
                    src,
                    translated,
                    app_name,
                    prefs.voice_ai_model.clone(),
                    ms,
                );
                self.render_lookup_card(core);
            }
            Err(err) => {
                if let Ok(mut g) = self.lookup_state.lock() {
                    if let Some(s) = g.as_mut() {
                        s.translated = err;
                        s.loading = false;
                    }
                }
                self.render_lookup_card(core);
            }
        }
    }

    /// 收到 `右 Alt + V`：一键重贴最近一条语音结果（防止光标丢失白说一遍）。
    pub fn on_repaste_combo(self: &Arc<Self>, core: &Arc<ServiceCore>) {
        let prefs = core.snapshot_prefs();
        if !prefs.voice_enabled {
            return;
        }
        self.cancel_recording_silently();

        let (accent, light, material) = resolve_theme_flags(&prefs);
        let fg_hwnd = unsafe { GetForegroundWindow() as isize };
        let (tsf_sid, anchor, suppressed) = inspect_foreground_tsf(core, fg_hwnd);
        if suppressed || (tsf_sid.is_none() && !prefs.voice_other_ime_enabled) {
            return;
        }

        let Some(item) = self.history.latest_result() else {
            overlay::show(OverlayShowReq {
                kind: OverlayKind::Notice {
                    text: "暂无可重贴的语音记录".into(),
                    sub: None,
                    tone: NoticeTone::Info,
                    auto_hide_ms: 1100,
                },
                anchor,
                accent,
                light,
                material,
            });
            return;
        };
        commit_voice_text(core, tsf_sid, fg_hwnd, item.final_text, None);
        overlay::show(OverlayShowReq {
            kind: OverlayKind::Notice {
                text: "已重贴上次语音结果".into(),
                sub: None,
                tone: NoticeTone::Success,
                auto_hide_ms: 1100,
            },
            anchor,
            accent,
            light,
            material,
        });
    }

    fn cancel_recording_silently(&self) {
        let mut guard = self.stage.lock().unwrap();
        if let VoiceStage::Recording {
            session,
            preview_stop,
            ..
        } = std::mem::replace(&mut *guard, VoiceStage::Idle)
        {
            preview_stop.store(true, Ordering::SeqCst);
            session.request_stop();
            drop(session);
            hook::set_recording_flag(false);
        }
    }

    /// 收到右 Alt 松开、二次点按或 60 秒自动停止：按触发模式决定锁定长口述还是结束上屏。
    pub fn on_key_up(self: &Arc<Self>, core: &Arc<ServiceCore>, is_auto_stop: bool) {
        let prefs = core.snapshot_prefs();
        let trigger_mode = prefs.voice_trigger_mode.as_str();

        // 智能模式 / 点按模式：短按松开时不结束，自动锁定为免按住长口述
        if !is_auto_stop {
            let locked_info = {
                let mut guard = self.stage.lock().unwrap();
                match &mut *guard {
                    VoiceStage::Recording {
                        session,
                        started_at,
                        mode,
                        hands_free,
                        anchor,
                        ..
                    } => {
                        let held = started_at.elapsed().as_millis();
                        let should_lock = !*hands_free
                            && (trigger_mode == "toggle"
                                || (trigger_mode == "smart" && held < SMART_TAP_LOCK_MS));
                        if should_lock {
                            *hands_free = true;
                            session.set_hands_free(true);
                            Some((session.meter(), mode.clone(), *anchor))
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            };
            if let Some((meter, mode, anchor)) = locked_info {
                self.show_listening_overlay(core, meter, &mode, true, anchor, &prefs);
                return;
            }
        }

        let taken = {
            let mut guard = self.stage.lock().unwrap();
            match std::mem::replace(&mut *guard, VoiceStage::Idle) {
                VoiceStage::Recording {
                    session,
                    duck_guard,
                    preview_stop,
                    started_at,
                    target_hwnd,
                    tsf_session_id,
                    voice_focus,
                    other_ime,
                    anchor,
                    mode,
                    hands_free,
                    app_exe,
                    app_name,
                } => {
                    preview_stop.store(true, Ordering::SeqCst);
                    let held = started_at.elapsed().as_millis();
                    if !is_auto_stop && !hands_free && held < MIN_HOLD_MS {
                        session.request_stop();
                        drop(session);
                        drop(duck_guard);
                        hook::set_recording_flag(false);
                        overlay::hide();
                        return;
                    }
                    // 若是自动停止则立即结束，手动松手则由后台短延录 160ms 防吞尾字；状态已归位 Idle 不阻挡下次按键
                    if is_auto_stop {
                        session.request_stop();
                    }
                    Some((
                        session,
                        duck_guard,
                        target_hwnd,
                        tsf_session_id,
                        voice_focus,
                        other_ime,
                        anchor,
                        mode,
                        app_exe,
                        app_name,
                        held.min(u32::MAX as u128) as u32,
                    ))
                }
                other => {
                    *guard = other;
                    None
                }
            }
        };

        let Some((
            session,
            duck_guard,
            target_hwnd,
            tsf_session_id,
            voice_focus,
            _other_ime,
            anchor,
            mode,
            app_exe,
            app_name,
            duration_ms,
        )) = taken
        else {
            return;
        };
        let recording = finish_capture(session, duck_guard, if is_auto_stop { 0 } else { 160 });
        hook::set_recording_flag(false);

        let (accent, light, material) = resolve_theme_flags(&prefs);
        let rec_badge = match &mode {
            VoiceSessionMode::Translate { target_lang } => {
                Some(format!("正在译为{}…", llm::target_lang_label(target_lang)))
            }
            VoiceSessionMode::Rewrite { .. } => Some("正在按指令改写选区…".into()),
            VoiceSessionMode::Dictate => {
                if prefs.voice_ai_polish && self.has_usable_llm(&prefs) {
                    Some("AI 整理中…".into())
                } else {
                    None
                }
            }
        };

        overlay::show(OverlayShowReq {
            kind: OverlayKind::Recognizing { badge: rec_badge },
            anchor,
            accent,
            light,
            material: material.clone(),
        });

        let this = Arc::clone(self);
        let core_c = Arc::clone(core);
        let generation = self.generation.load(Ordering::Acquire);
        let error_theme = material.clone();
        let queued = self.jobs.submit(move || {
                let pcm_res = recording.recv().unwrap_or_else(|_| Err("录音收尾失败".into()));
                let (vocab_entries, vocab_terms) = this.collect_vocab_terms(&core_c);
                let cloud_prompt = enhance::build_cloud_hotword_prompt(&vocab_terms);
                let mut low_snr = false;
                let asr_outcome = match pcm_res {
                    Err(e) => Err(e),
                    Ok(pcm) => {
                        if pcm.len() < 3200 {
                            Err("未听到清晰声音".into())
                        } else {
                            let enhanced = enhance::enhance_speech_16k(&pcm);
                            low_snr = enhanced.snr_ratio < 2.1;
                            if enhanced.likely_noise_only {
                                Err("未听到清晰声音".into())
                            } else if let Some(speech_pcm) =
                                this.filter_speech_with_vad(&enhanced.pcm)
                            {
                                let padded = enhance::pad_speech_edges_16k(&speech_pcm, 100);
                                this.transcribe_with_prefs(
                                    &prefs,
                                    &padded,
                                    cloud_prompt.as_deref(),
                                    &vocab_terms,
                                )
                            } else {
                                Err("未听到清晰声音".into())
                            }
                        }
                    }
                };

                let final_outcome: Result<(String, String, String, Option<String>), String> =
                    match asr_outcome {
                        Err(e) => Err(e),
                        Ok((raw_asr, used_cloud, mut note)) => {
                            if enhance::is_likely_hallucination(&raw_asr, low_snr) {
                                Err("未听到清晰声音".into())
                            } else {
                                let vocab_applied =
                                    llm::apply_vocab_replacements(raw_asr.trim(), &vocab_entries);
                                let raw_clean = enhance::polish_local_fast(
                                    &vocab_applied,
                                    prefs.auto_space,
                                );
                                if raw_clean.is_empty() {
                                    Ok((String::new(), String::new(), String::new(), note))
                                } else {
                                let base_engine = if used_cloud {
                                    prefs.voice_cloud_model.clone()
                                } else if prefs.voice_local_model == "large"
                                    && qwen3_asr_files_present(&this.x_asr_dir_for_tier("large"))
                                {
                                    "Qwen3-ASR-0.6B".to_string()
                                } else {
                                    "X-ASR-zh-en".to_string()
                                };
                                let llm_ready = this.has_usable_llm(&prefs);
                                let llm_cfg = this.build_llm_config(&prefs);

                                match &mode {
                                    VoiceSessionMode::Translate { target_lang } => {
                                        match llm::translate_speech(
                                            &llm_cfg,
                                            &raw_clean,
                                            target_lang,
                                            &vocab_terms,
                                        ) {
                                            Ok(t) if !t.is_empty() => Ok((
                                                raw_clean,
                                                t,
                                                format!(
                                                    "{base_engine} + {}",
                                                    prefs.voice_ai_model.trim()
                                                ),
                                                note,
                                            )),
                                            Ok(_) => Ok((raw_clean.clone(), raw_clean, base_engine, note)),
                                            Err(e) => Err(format!("语音翻译失败：{e}")),
                                        }
                                    }
                                    VoiceSessionMode::Rewrite { selected } => {
                                        match llm::rewrite_selection(
                                            &llm_cfg,
                                            selected,
                                            &raw_clean,
                                            &vocab_terms,
                                        ) {
                                            Ok(rewritten) if !rewritten.is_empty() => Ok((
                                                format!("指令：{raw_clean}"),
                                                rewritten,
                                                format!(
                                                    "{base_engine} + {}",
                                                    prefs.voice_ai_model.trim()
                                                ),
                                                note,
                                            )),
                                            Ok(_) => Err("AI 未返回改写结果".into()),
                                            Err(e) => Err(format!("选区改写失败：{e}")),
                                        }
                                    }
                                    VoiceSessionMode::Dictate => {
                                        // 优先命中「语音快捷短语 / 常用语口令」：整句展开并跳过 AI 整理，防止邮箱/地址/模板被误改
                                        let snippet_hit = if prefs.voice_quick_phrases {
                                            let snippets = core_c.snapshot_snippets();
                                            let clip_now = crate::read_clipboard_text();
                                            phrases::match_and_expand(
                                                &raw_clean,
                                                &snippets,
                                                Some(&core_c.dict),
                                                clip_now.as_deref(),
                                            )
                                        } else {
                                            None
                                        };
                                        if let Some(expanded) = snippet_hit {
                                            Ok((raw_clean, expanded, format!("{base_engine} · 快捷短语"), note))
                                        } else if prefs.voice_ai_polish && llm_ready {
                                            match llm::polish_dictation(
                                                &llm_cfg,
                                                &raw_clean,
                                                &prefs.voice_ai_style,
                                                app_exe.as_deref(),
                                                &vocab_terms,
                                            ) {
                                                Ok(polished) if !polished.is_empty() => {
                                                    let fixed = llm::apply_vocab_replacements(
                                                        &polished,
                                                        &vocab_entries,
                                                    );
                                                    Ok((
                                                        raw_clean,
                                                        fixed,
                                                        format!(
                                                            "{base_engine} + {}",
                                                            prefs.voice_ai_model.trim()
                                                        ),
                                                        note,
                                                    ))
                                                }
                                                Ok(_) => Ok((
                                                    raw_clean.clone(),
                                                    raw_clean,
                                                    base_engine,
                                                    note,
                                                )),
                                                Err(_) => {
                                                    this.mark_ai_failed();
                                                    note = Some("AI 整理暂不可用，已直接输出原转写".into());
                                                    Ok((
                                                        raw_clean.clone(),
                                                        raw_clean,
                                                        base_engine,
                                                        note,
                                                    ))
                                                }
                                            }
                                        } else {
                                            Ok((raw_clean.clone(), raw_clean, base_engine, note))
                                        }
                                    }
                                }
                            }
                            }
                        }
                    };

                match final_outcome {
                    Ok((raw_text, out_text, engine_label, fallback_note)) => {
                        let cleaned = out_text.trim().to_string();
                        if cleaned.is_empty() {
                            let _stage = this.stage.lock().unwrap();
                            if this.generation.load(Ordering::Acquire) != generation { return; }
                            overlay::show(OverlayShowReq {
                                kind: OverlayKind::Notice {
                                    text: "未识别到语音内容".into(),
                                    sub: None,
                                    tone: NoticeTone::Info,
                                    auto_hide_ms: 1100,
                                },
                                anchor,
                                accent,
                                light,
                                material: material.clone(),
                            });
                            return;
                        }
                        let final_text = if prefs.traditional_mode
                            && !matches!(mode, VoiceSessionMode::Translate { .. })
                        {
                            tj_filter::s2t::global().convert(&cleaned)
                        } else {
                            cleaned
                        };
                        let mode_key = match mode {
                            VoiceSessionMode::Dictate => "dictate",
                            VoiceSessionMode::Translate { .. } => "translate",
                            VoiceSessionMode::Rewrite { .. } => "rewrite",
                        };
                        this.history.record(
                            mode_key,
                            raw_text,
                            final_text.clone(),
                            app_name.clone(),
                            engine_label,
                            duration_ms,
                        );
                        core_c.typing_stats.record_voice_commit(
                            &final_text,
                            (!app_name.is_empty()).then_some(app_name.as_str()),
                        );
                        // 排队期间用户可能已切到另一个应用。此时保留记录，不抢回焦点。
                        let same_target = target_hwnd != 0 && unsafe { GetForegroundWindow() as isize } == target_hwnd
                            && match tsf_session_id {
                                Some(id) => matches!(inspect_foreground_tsf(&core_c, target_hwnd),
                                    (Some(current), _, false) if current == id),
                                None => prefs.voice_other_ime_enabled,
                            };
                        let same_target = same_target && commit_voice_text(
                            &core_c, tsf_session_id, target_hwnd, final_text, voice_focus.as_ref(),
                        );
                        let _stage = this.stage.lock().unwrap();
                        if this.generation.load(Ordering::Acquire) != generation { return; }
                        if !same_target {
                            overlay::show(OverlayShowReq {
                                kind: OverlayKind::Notice {
                                    text: "输入焦点已变化，口述已保存".into(),
                                    sub: Some("回到输入框后按右 Alt + V 重贴".into()),
                                    tone: NoticeTone::Info,
                                    auto_hide_ms: 3000,
                                },
                                anchor, accent, light, material: material.clone(),
                            });
                        } else if let Some(note) = fallback_note {
                            overlay::show(OverlayShowReq {
                                kind: OverlayKind::Notice {
                                    text: note,
                                    sub: None,
                                    tone: NoticeTone::Info,
                                    auto_hide_ms: 1800,
                                },
                                anchor,
                                accent,
                                light,
                                material: material.clone(),
                            });
                        } else {
                            overlay::hide();
                        }
                    }
                    Err(err_msg) => {
                        let _stage = this.stage.lock().unwrap();
                        if this.generation.load(Ordering::Acquire) != generation { return; }
                        let is_quiet = err_msg.contains("未听到");
                        let tone = if is_quiet {
                            NoticeTone::Info
                        } else {
                            NoticeTone::Error
                        };
                        let auto_hide_ms = if is_quiet { 1100 } else { 2400 };
                        overlay::show(OverlayShowReq {
                            kind: OverlayKind::Notice {
                                text: err_msg,
                                sub: None,
                                tone,
                                auto_hide_ms,
                            },
                            anchor,
                            accent,
                            light,
                            material: material.clone(),
                        });
                    }
                }
            });
        if queued.is_err() {
            overlay::show(OverlayShowReq {
                kind: OverlayKind::Notice {
                    text: "上一段仍在处理，请稍后重说".into(),
                    sub: None, tone: NoticeTone::Warn, auto_hide_ms: 2300,
                },
                anchor, accent, light, material: error_theme,
            });
        }
    }

    /// 取消当前录音或关闭划词翻译卡（按了 Esc 或组合键）。
    pub fn on_cancel(&self) {
        self.cancel_recording_silently();
        if let Ok(mut g) = self.lookup_state.lock() {
            *g = None;
        }
        overlay::hide();
    }

    /// 检测到右 Alt 与「免切换延迟转换」冲突：弹出带「一键改为 Shift + 空格」按钮的提醒卡片。
    pub fn on_conflict(self: &Arc<Self>, core: &Arc<ServiceCore>) {
        let prefs = core.snapshot_prefs();
        let (accent, light, material) = resolve_theme_flags(&prefs);
        let fg_hwnd = unsafe { GetForegroundWindow() as isize };
        let (_, anchor, _) = inspect_foreground_tsf(core, fg_hwnd);

        let core_fix = Arc::clone(core);
        let this_fix = Arc::clone(self);
        let on_fix: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let mut next = core_fix.snapshot_prefs();
            next.deferred_trigger_key = DeferredTriggerKey::ShiftSpace;
            core_fix.apply_prefs(next.clone());
            this_fix.sync_hook_from_prefs(&next);
            let (a2, l2, m2) = resolve_theme_flags(&next);
            overlay::show(OverlayShowReq {
                kind: OverlayKind::Notice {
                    text: "已将延迟转换触发键改为 Shift + 空格".into(),
                    sub: Some("现在可以按住右 Alt 使用桐家语音输入".into()),
                    tone: NoticeTone::Success,
                    auto_hide_ms: 2400,
                },
                anchor,
                accent: a2,
                light: l2,
                material: m2,
            });
        });

        let core_open = Arc::clone(core);
        let on_open_settings: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            crate::settings_ui::open_settings_window_tab(Arc::clone(&core_open), Some("voice"));
        });

        overlay::show(OverlayShowReq {
            kind: OverlayKind::Conflict {
                title: "右 Alt 与「免切换延迟转换」冲突".into(),
                subtitle: "延迟转换占用了右 Alt，可一键改为 Shift + 空格 以启用语音".into(),
                fix_label: "改为 Shift + 空格".into(),
                on_fix,
                on_open_settings,
            },
            anchor,
            accent,
            light,
            material,
        });
    }

    /// 在录音期间异步准备模型，首次启动输入法零冷启动等待；云端模式也预热 VAD 消除裁剪卡顿。
    fn prepare_recording_async(self: &Arc<Self>, prefs: &UserPrefs) {
        let need_local = (prefs.voice_engine != "cloud" || prefs.voice_live_preview)
            && self.any_local_model_present();
        let vad_ready = self.vad.try_cached().is_some();
        let rec_ready = !need_local || self.ready_recognizer().is_some();
        if vad_ready && rec_ready {
            return;
        }
        let tier = prefs.voice_local_model.clone();
        let this = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("tj-voice-prepare".into())
            .spawn(move || {
                let _ = this.get_or_load_vad();
                if need_local {
                    let _ = this.get_or_load_recognizer_for(&tier);
                }
            });
    }

    fn get_or_load_vad(&self) -> Option<Arc<SileroVad>> {
        self.vad.access(|cached| {
            if let Some(vad) = cached.as_ref() {
                return Some(Arc::clone(vad));
            }
            let path = self.vad_model_path();
            if !vad_model_present(&path) {
                return None;
            }
            let vad = Arc::new(SileroVad::open(&path, &self.ort_hint_dir()).ok()?);
            *cached = Some(Arc::clone(&vad));
            Some(vad)
        })
    }

    fn filter_speech_with_vad(&self, pcm_16k: &[f32]) -> Option<Vec<f32>> {
        if let Some(vad) = self.get_or_load_vad() {
            if let Ok(out) = vad.detect_and_trim(pcm_16k) {
                return if out.has_speech && !out.trimmed.is_empty() {
                    Some(out.trimmed)
                } else {
                    None
                };
            }
        }
        if tj_asr::is_silent(pcm_16k) {
            None
        } else {
            Some(pcm_16k.to_vec())
        }
    }

    fn local_model_for(&self, tier: &str) -> Result<(String, PathBuf), String> {
        self.resolve_active_local_dir(tier)
            .ok_or_else(|| "未安装本地语音模型".into())
    }

    fn ready_recognizer(&self) -> Option<Arc<LocalAsr>> {
        self.recognizer.try_cached()
    }

    fn get_or_load_recognizer_for(&self, tier: &str) -> Result<Arc<LocalAsr>, String> {
        let (resolved_tier, dir) = self.local_model_for(tier)?;
        self.recognizer.access(|cached| {
            if let Some(model) = cached.as_ref() {
                if model.model_dir() == dir {
                    return Ok(Arc::clone(model));
                }
            }
            let ort = self.ort_hint_dir();
            let loaded = if resolved_tier == "large" {
                LocalAsr::Qwen3(Qwen3Asr::open(&dir, &ort, 4).map_err(|e| e.to_string())?)
            } else {
                LocalAsr::XAsr(XAsr::open(&dir, &ort, 4).map_err(|e| e.to_string())?)
            };
            let model = Arc::new(loaded);
            *cached = Some(Arc::clone(&model));
            Ok(model)
        })
    }

    #[cfg(test)]
    fn transcribe_local(&self, prefs: &UserPrefs, pcm_16k: &[f32]) -> Result<String, String> {
        self.transcribe_local_with_hotwords(prefs, pcm_16k, &[])
    }

    fn transcribe_local_with_hotwords(
        &self,
        prefs: &UserPrefs,
        pcm_16k: &[f32],
        hotwords: &[String],
    ) -> Result<String, String> {
        let model = self.get_or_load_recognizer_for(&prefs.voice_local_model)?;
        let result = model
            .transcribe(pcm_16k, prefs.voice_punctuate, &prefs.voice_language, hotwords)
            .map_err(|e| e.to_string());
        // 从识别结束开始计算可复用时长。
        let _ = self.recognizer.try_cached();
        result
    }

    fn transcribe_with_prefs(
        &self,
        prefs: &UserPrefs,
        pcm_16k: &[f32],
        cloud_prompt: Option<&str>,
        hotwords: &[String],
    ) -> Result<(String, bool, Option<String>), String> {
        let audio_ms = (pcm_16k.len() as u64) / 16;
        let local_ready = self.any_local_model_present();
        let cloud_ready = self.has_usable_cloud(prefs);
        match select_voice_route(
            &prefs.voice_engine,
            audio_ms,
            &prefs.voice_language,
            local_ready,
            cloud_ready,
            prefs.voice_cloud_fallback_local,
        ) {
            VoiceRoute::Cloud { fallback_local } => {
                let api_key = cloud::load_encrypted_api_key(&self.api_key_path);
                let cfg = CloudConfig {
                    base_url: prefs.voice_cloud_base_url.clone(),
                    api_key,
                    model: prefs.voice_cloud_model.clone(),
                    language: prefs.voice_language.clone(),
                };
                let started = std::time::Instant::now();
                match cloud::transcribe_cloud_with_prompt(&cfg, pcm_16k, cloud_prompt) {
                    Ok(text) => {
                        crate::record_voice_ai_usage(
                            true,
                            audio_ms,
                            started.elapsed().as_millis() as u64,
                        );
                        Ok((text, true, None))
                    }
                    Err(cloud_err) => {
                        if fallback_local && local_ready {
                            let local_started = std::time::Instant::now();
                            let text = self
                                .transcribe_local_with_hotwords(prefs, pcm_16k, hotwords)
                                .map_err(|e| format!("云端失败且本地识别失败：{e}"))?;
                            crate::record_voice_ai_usage(
                                false,
                                audio_ms,
                                local_started.elapsed().as_millis() as u64,
                            );
                            return Ok((
                                text,
                                false,
                                Some("云端不可用，已自动改用本地离线识别".into()),
                            ));
                        }
                        Err(cloud_err)
                    }
                }
            }
            VoiceRoute::Local => {
                let started = std::time::Instant::now();
                let text = self.transcribe_local_with_hotwords(prefs, pcm_16k, hotwords)?;
                crate::record_voice_ai_usage(false, audio_ms, started.elapsed().as_millis() as u64);
                Ok((text, false, None))
            }
            VoiceRoute::Unavailable => Err("尚未准备可用的语音识别引擎".into()),
        }
    }
}

#[inline]
fn meter_clone(m: &Arc<capture::LiveMeter>) -> Arc<capture::LiveMeter> {
    Arc::clone(m)
}

/// 无损读取当前前台窗口选中的文字：
/// 1. 抑制桐家剪贴板历史捕获并备份原文本剪贴板；
/// 2. 注入 `Ctrl+C` 并检测剪贴板序列号变化；
/// 3. 读出新文本（最多 4000 字）并立即恢复原剪贴板。
fn capture_selected_text_safely() -> Option<String> {
    let old_clip = crate::read_clipboard_text();
    let seq_before = unsafe { GetClipboardSequenceNumber() };
    crate::SUPPRESS_CLIP_CAPTURE.store(true, Ordering::SeqCst);

    let key_input = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let seq = [
        key_input(VK_RMENU, true),
        key_input(VK_CONTROL, false),
        key_input(0x43, false), // 'C'
        key_input(0x43, true),
        key_input(VK_CONTROL, true),
    ];
    unsafe {
        SendInput(
            seq.len() as u32,
            seq.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }

    let mut copied: Option<String> = None;
    for _ in 0..7 {
        thread::sleep(Duration::from_millis(16));
        let seq_now = unsafe { GetClipboardSequenceNumber() };
        if seq_now != seq_before {
            if let Some(txt) = crate::read_clipboard_text() {
                let t = txt.trim();
                if !t.is_empty() {
                    let capped: String = t.chars().take(4000).collect();
                    copied = Some(capped);
                }
            }
            break;
        }
    }

    if copied.is_some() {
        if let Some(old) = old_clip {
            unsafe {
                let _ = clipboard::write_transient_clipboard_text(&old);
            }
            thread::sleep(Duration::from_millis(18));
        }
    }
    crate::SUPPRESS_CLIP_CAPTURE.store(false, Ordering::SeqCst);
    copied
}

pub fn is_right_alt_conflict(prefs: &UserPrefs) -> bool {
    prefs.voice_enabled
        && prefs.deferred_mode
        && prefs.deferred_trigger_key == DeferredTriggerKey::RightAlt
}

fn resolve_dock_mode(_prefs: &UserPrefs) -> overlay::DockMode {
    // 取消底部常驻悬浮语音条：平时保持桌面纯净，仅在按键触发语音输入/识别/提示时丝滑浮现
    overlay::DockMode::Off
}

fn resolve_theme_flags(prefs: &UserPrefs) -> (u8, bool, String) {
    let light = crate::resolve_light_theme(&prefs.theme_mode);
    (prefs.accent_theme, light, prefs.candidate_material.clone())
}

fn commit_voice_text(
    core: &ServiceCore,
    tsf_session_id: Option<u64>,
    target_hwnd: isize,
    text: String,
    expected_focus: Option<&Arc<()>>,
) -> bool {
    if let Some(sid) = tsf_session_id {
        let host_hwnd = {
            let mut sessions = core.sessions.lock().unwrap();
            if let Some(slot) = sessions.get_mut(&sid) {
                if slot.host_hwnd == 0 || expected_focus.is_some_and(|token| !Arc::ptr_eq(token, &slot.voice_focus)) {
                    return false;
                }
                slot.pending_sync.push(PendingAsyncSync::Commit(text));
                slot.host_hwnd
            } else {
                0
            }
        };
        if host_hwnd != 0 {
            post_tsf_sync(host_hwnd);
        }
        return host_hwnd != 0;
    }

    let dst = if target_hwnd != 0 {
        target_hwnd
    } else {
        unsafe { GetForegroundWindow() as isize }
    };
    clipboard::inject_voice_text(dst, text);
    true
}
