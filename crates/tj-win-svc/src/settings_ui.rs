//! 桐家输入法 · 按需独立设置进程拉起器 + Settings JSON-RPC 服务
//! - 设置界面由独立按需进程 `tj-settings.exe`（WebView2 + HTML/CSS）承载
//! - 平时打字 `tj-win-svc.exe` 零 WebView2 加载、保持 ~1.7 MB 极简常驻内存
//! - 用户关闭设置窗口时 `tj-settings.exe` 立即退出，100% 释放全部 WebView 内存

use crate::{
    clip_image, current_panel_anchor_and_target, inject_text_to_target_window,
    is_system_light_theme, open_file_in_notepad, open_snippets_file, resolve_light_theme, to_wide,
    ServiceCore, UserPrefs,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tj_core::{DeferredTriggerKey, ShuangpinScheme, TypoLevel};
use tj_userdb::PersonalEntityKind;
use windows_sys::Win32::Foundation::LPARAM;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, IsWindowVisible, PostMessageW, SendMessageTimeoutW,
    SetForegroundWindow, SetWindowPos, ShowWindow, ASFW_ANY, HWND_NOTOPMOST, HWND_TOPMOST,
    SMTO_ABORTIFHUNG, SWP_NOMOVE, SWP_NOSIZE, SW_RESTORE, WM_APP, WM_COPYDATA,
};

pub const SETTINGS_WND_CLASS: &str = "TongjiaSettingsWebViewWndV1";
pub const INPUT_PANEL_WND_CLASS: &str = "TongjiaInputPanelWebViewWndV1";
pub const CLIPBOARD_PANEL_WND_CLASS: &str = "TongjiaClipboardWebViewWndV1";
const PANEL_COPYDATA_MAGIC: usize = 0x544A_504E;
const WM_PANEL_FORCE_QUIT: u32 = WM_APP + 2;
const WM_PANEL_REFOCUS: u32 = WM_APP + 3;
static LAST_PANEL_SPAWN_MS: AtomicU64 = AtomicU64::new(0);
static LAST_CLIPBOARD_SPAWN_MS: AtomicU64 = AtomicU64::new(0);

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

unsafe fn send_panel_copydata(hwnd: windows_sys::Win32::Foundation::HWND, payload_json: &str) -> bool {
    let bytes = payload_json.as_bytes();
    let cds = COPYDATASTRUCT {
        dwData: PANEL_COPYDATA_MAGIC,
        cbData: bytes.len() as u32,
        lpData: bytes.as_ptr() as *mut _,
    };
    let mut res: usize = 0;
    SendMessageTimeoutW(
        hwnd,
        WM_COPYDATA,
        0,
        &cds as *const COPYDATASTRUCT as LPARAM,
        SMTO_ABORTIFHUNG,
        150,
        &mut res,
    ) != 0
}

fn locate_settings_exe() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));

    let candidates = [
        exe_dir.join("tj-settings.exe"),
        exe_dir.join("..").join("release").join("tj-settings.exe"),
        exe_dir.join("..").join("dist").join("tj-settings.exe"),
        exe_dir.join("..").join("..").join("dist").join("tj-settings.exe"),
    ];
    candidates.into_iter().find(|p| p.exists())
}

/// 打开独立「输入板（Input Panel）」浮窗（剪贴板 / Emoji / 颜文字 / 符号）
/// - `tab = Some(...)` 时直达指定模块；`tab = None` 时恢复上次打开的模块
/// - 优先热复用已存在的隐藏输入板进程（< 15ms 瞬开，零 WebView2 冷启动）
/// - 首次打开才按需拉起 `tj-settings.exe --panel`，并加 900ms 防抖避免连按多开抢锁
pub fn open_input_panel(core: Arc<ServiceCore>, tab: Option<&str>) {
    let (ax, ay, target_hwnd) = current_panel_anchor_and_target(&core);
    unsafe {
        let cls = to_wide(INPUT_PANEL_WND_CLASS);
        let existing = FindWindowW(cls.as_ptr(), std::ptr::null());
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if !existing.is_null() {
            let cmd = serde_json::json!({
                "action": "show",
                "tab": tab,
                "x": ax,
                "y": ay,
                "target_hwnd": target_hwnd,
            })
            .to_string();
            if send_panel_copydata(existing, &cmd) {
                return;
            }
        }
    }
    let now = now_epoch_ms();
    let prev = LAST_PANEL_SPAWN_MS.load(Ordering::Relaxed);
    if now.saturating_sub(prev) < 900 {
        return;
    }
    LAST_PANEL_SPAWN_MS.store(now, Ordering::Relaxed);
    if let Some(exe) = locate_settings_exe() {
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("--panel");
        if let Some(t) = tab {
            cmd.arg("--tab").arg(t);
        }
        cmd.arg("--x")
            .arg(ax.to_string())
            .arg("--y")
            .arg(ay.to_string())
            .arg("--target")
            .arg(target_hwnd.to_string());
        let _ = cmd.spawn();
    }
}

/// Alt+V 开关切换独立输入板浮窗：当前可见则瞬间隐藏（保持热复用），未显示则在光标/鼠标旁秒弹并记住上次 Tab
pub fn toggle_input_panel(core: Arc<ServiceCore>, tab: Option<&str>) {
    unsafe {
        let cls = to_wide(INPUT_PANEL_WND_CLASS);
        let existing = FindWindowW(cls.as_ptr(), std::ptr::null());
        if !existing.is_null() && IsWindowVisible(existing) != 0 {
            let _ = send_panel_copydata(existing, r#"{"action":"hide"}"#);
            return;
        }
    }
    open_input_panel(core, tab);
}

/// 连续输入模式（Ctrl+点击 / Ctrl+Enter）或钉住窗口上屏完成后，把对应可见浮窗温和带回前景
pub fn refocus_input_panel() {
    unsafe {
        for cls_name in [CLIPBOARD_PANEL_WND_CLASS, INPUT_PANEL_WND_CLASS] {
            let cls = to_wide(cls_name);
            let existing = FindWindowW(cls.as_ptr(), std::ptr::null());
            if !existing.is_null() && IsWindowVisible(existing) != 0 {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                PostMessageW(existing, WM_PANEL_REFOCUS, 0, 0);
                return;
            }
        }
    }
}

/// 打开独立「剪贴板 + 常用语」专窗（Alt+W 默认热键，仅含剪贴板与常用语，按需 WebView2 热复用）
pub fn open_clipboard_panel(core: Arc<ServiceCore>, tab: Option<&str>) {
    let (ax, ay, target_hwnd) = current_panel_anchor_and_target(&core);
    unsafe {
        let cls = to_wide(CLIPBOARD_PANEL_WND_CLASS);
        let existing = FindWindowW(cls.as_ptr(), std::ptr::null());
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if !existing.is_null() {
            let cmd = serde_json::json!({
                "action": "show",
                "tab": tab,
                "x": ax,
                "y": ay,
                "target_hwnd": target_hwnd,
            })
            .to_string();
            if send_panel_copydata(existing, &cmd) {
                return;
            }
        }
    }
    let now = now_epoch_ms();
    let prev = LAST_CLIPBOARD_SPAWN_MS.load(Ordering::Relaxed);
    if now.saturating_sub(prev) < 900 {
        return;
    }
    LAST_CLIPBOARD_SPAWN_MS.store(now, Ordering::Relaxed);
    if let Some(exe) = locate_settings_exe() {
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("--clipboard");
        if let Some(t) = tab {
            cmd.arg("--tab").arg(t);
        }
        cmd.arg("--x")
            .arg(ax.to_string())
            .arg("--y")
            .arg(ay.to_string())
            .arg("--target")
            .arg(target_hwnd.to_string());
        let _ = cmd.spawn();
    }
}

/// 开关切换独立「剪贴板 + 常用语」专窗：当前可见则瞬间隐藏，未显示则在光标/鼠标旁秒弹
pub fn toggle_clipboard_panel(core: Arc<ServiceCore>, tab: Option<&str>) {
    unsafe {
        let cls = to_wide(CLIPBOARD_PANEL_WND_CLASS);
        let existing = FindWindowW(cls.as_ptr(), std::ptr::null());
        if !existing.is_null() && IsWindowVisible(existing) != 0 {
            let _ = send_panel_copydata(existing, r#"{"action":"hide"}"#);
            return;
        }
    }
    open_clipboard_panel(core, tab);
}

/// 设置页变更主题、毛玻璃通透度或面板偏好后，静默通知已驻留的 Alt+V 输入板与 Alt+W 剪贴板即时同步
pub fn broadcast_panel_prefs_sync() {
    unsafe {
        for cls_name in [INPUT_PANEL_WND_CLASS, CLIPBOARD_PANEL_WND_CLASS] {
            let cls = to_wide(cls_name);
            let existing = FindWindowW(cls.as_ptr(), std::ptr::null());
            if !existing.is_null() {
                let _ = send_panel_copydata(existing, r#"{"action":"sync"}"#);
            }
        }
    }
}

/// 主服务退出时优雅关闭独立剪贴板专窗
pub fn shutdown_clipboard_panel() {
    unsafe {
        let cls = to_wide(CLIPBOARD_PANEL_WND_CLASS);
        let existing = FindWindowW(cls.as_ptr(), std::ptr::null());
        if !existing.is_null() {
            PostMessageW(existing, WM_PANEL_FORCE_QUIT, 0, 0);
        }
    }
}

/// 主服务退出时优雅通知常驻输入板进程退出，不留孤儿进程
pub fn shutdown_input_panel() {
    unsafe {
        let cls = to_wide(INPUT_PANEL_WND_CLASS);
        let existing = FindWindowW(cls.as_ptr(), std::ptr::null());
        if !existing.is_null() {
            PostMessageW(existing, WM_PANEL_FORCE_QUIT, 0, 0);
        }
    }
}

/// 打开或唤醒单例独立设置进程 `tj-settings.exe`
pub fn open_settings_window(core: Arc<ServiceCore>) {
    open_settings_window_tab(core, None);
}

/// 打开或唤醒独立设置进程并定位到指定标签页
pub fn open_settings_window_tab(_core: Arc<ServiceCore>, tab: Option<&str>) {
    unsafe {
        let cls = to_wide(SETTINGS_WND_CLASS);
        let existing = FindWindowW(cls.as_ptr(), std::ptr::null());
        if !existing.is_null() {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            ShowWindow(existing, SW_RESTORE);
            SetWindowPos(existing, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            SetWindowPos(existing, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            SetForegroundWindow(existing);
            return;
        }
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));

    let candidates = [
        exe_dir.join("tj-settings.exe"),
        exe_dir.join("..").join("release").join("tj-settings.exe"),
        exe_dir.join("..").join("dist").join("tj-settings.exe"),
        exe_dir.join("..").join("..").join("dist").join("tj-settings.exe"),
    ];

    for p in candidates {
        if p.exists() {
            let mut cmd = std::process::Command::new(&p);
            if let Some(t) = tab {
                cmd.arg("--tab").arg(t);
            }
            let _ = cmd.spawn();
            return;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
struct FuzzyDto {
    z_zh: bool,
    c_ch: bool,
    s_sh: bool,
    k_g: bool,
    l_n: bool,
    f_h: bool,
    r_l: bool,
    an_ang: bool,
    en_eng: bool,
    in_ing: bool,
    an_ai: bool,
    eng_ong: bool,
    ian_iang: bool,
    on_ong: bool,
    uan_uang: bool,
    un_ong: bool,
    un_iong: bool,
    hui_fei: bool,
    huang_wang: bool,
}

fn default_true_dto() -> bool {
    true
}

fn default_theme_mode() -> String {
    "auto".to_string()
}

fn default_panel_backdrop() -> String {
    "standard".to_string()
}

fn default_panel_default_tab() -> String {
    "last".to_string()
}

fn default_font_size() -> u8 {
    19
}

fn default_candidate_material() -> String {
    "solid".to_string()
}

fn default_candidate_motion() -> String {
    "on".to_string()
}

fn default_panel_hotkey() -> String {
    "Alt+V".to_string()
}

fn default_clipboard_hotkey() -> String {
    "Alt+W".to_string()
}

fn default_deferred_trigger_key() -> String {
    "shift_space".to_string()
}

fn default_voice_engine() -> String {
    "local".to_string()
}

fn default_voice_language() -> String {
    "auto".to_string()
}

fn default_voice_trigger_mode() -> String {
    "smart".to_string()
}

fn default_voice_bar_mode() -> String {
    "always".to_string()
}

fn default_voice_mic_id() -> String {
    "default".to_string()
}

fn default_voice_ai_style() -> String {
    "auto".to_string()
}

fn default_voice_ai_base_url() -> String {
    "https://api.deepseek.com/v1".to_string()
}

fn default_voice_ai_model() -> String {
    "deepseek-chat".to_string()
}

fn default_voice_translate_target() -> String {
    "en".to_string()
}

fn default_voice_lookup_target() -> String {
    "zh".to_string()
}

fn default_voice_cloud_base_url() -> String {
    "https://api.openai.com/v1".to_string()
}

fn default_voice_cloud_model() -> String {
    "whisper-1".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PrefsDto {
    traditional_mode: bool,
    auto_space: bool,
    page_size: usize,
    auto_pair_punctuation: bool,
    #[serde(default)]
    slash_to_dunhao: bool,
    #[serde(default = "default_true_dto")]
    auto_number_punct: bool,
    #[serde(default)]
    corner_quotes: bool,
    #[serde(default)]
    quick_select_semicolon: bool,
    #[serde(default = "default_true_dto")]
    page_key_minus_eq: bool,
    #[serde(default)]
    page_key_brackets: bool,
    #[serde(default)]
    page_key_comma_period: bool,
    #[serde(default)]
    vertical_candidates: bool,
    #[serde(default)]
    show_pinyin_row: bool,
    #[serde(default = "default_true_dto")]
    app_aware_mode: bool,
    #[serde(default = "default_true_dto")]
    game_mode_guard: bool,
    #[serde(default)]
    deferred_mode: bool,
    #[serde(default = "default_deferred_trigger_key")]
    deferred_trigger_key: String,
    enable_en_gloss: bool,
    enable_emoji_hint: bool,
    #[serde(default = "default_true_dto")]
    enable_kaomoji_hint: bool,
    #[serde(default = "default_true_dto")]
    enable_datetime_shortcut: bool,
    #[serde(default = "default_true_dto")]
    enable_offline_translate: bool,
    #[serde(default = "default_true_dto")]
    enable_v_mode: bool,
    #[serde(default = "default_true_dto")]
    enable_u_mode: bool,
    #[serde(default = "default_true_dto")]
    enable_smart_format: bool,
    #[serde(default = "default_true_dto")]
    enable_mixed_english: bool,
    #[serde(default = "default_true_dto")]
    enable_backspace_revert: bool,
    #[serde(default = "default_true_dto")]
    enable_auto_adapt: bool,
    #[serde(default)]
    enable_local_learning: bool,
    #[serde(default = "default_true_dto")]
    enable_neural_rerank: bool,
    show_correction_pinyin: bool,
    accent_theme: u8,
    #[serde(default = "default_theme_mode")]
    theme_mode: String,
    #[serde(default = "default_font_size")]
    candidate_font_size: u8,
    #[serde(default = "default_candidate_material")]
    candidate_material: String,
    #[serde(default = "default_candidate_motion")]
    candidate_motion: String,
    #[serde(default = "default_panel_backdrop")]
    panel_backdrop: String,
    #[serde(default = "default_panel_default_tab")]
    panel_default_tab: String,
    #[serde(default)]
    panel_auto_focus_search: bool,
    #[serde(default)]
    panel_emoji_skin: String,
    #[serde(default = "default_panel_hotkey")]
    panel_hotkey: String,
    #[serde(default = "default_clipboard_hotkey")]
    clipboard_hotkey: String,
    typo_level: String,
    shuangpin: String,
    #[serde(default = "default_true_dto")]
    wubi_pinyin_mix: bool,
    #[serde(default = "default_true_dto")]
    wubi_auto_commit_unique: bool,
    #[serde(default)]
    fuzzy_enabled: bool,
    fuzzy: FuzzyDto,
    #[serde(default = "default_true_dto")]
    voice_enabled: bool,
    #[serde(default = "default_voice_engine")]
    voice_engine: String,
    #[serde(default = "default_voice_language")]
    voice_language: String,
    #[serde(default = "default_true_dto")]
    voice_punctuate: bool,
    #[serde(default)]
    voice_live_preview: bool,
    #[serde(default = "default_true_dto")]
    voice_floating_bar: bool,
    #[serde(default = "default_voice_bar_mode")]
    voice_bar_mode: String,
    #[serde(default = "default_true_dto")]
    voice_quick_phrases: bool,
    #[serde(default = "default_voice_mic_id")]
    voice_mic_id: String,
    #[serde(default = "default_true_dto")]
    voice_other_ime_enabled: bool,
    #[serde(default = "default_voice_cloud_base_url")]
    voice_cloud_base_url: String,
    #[serde(default = "default_voice_cloud_model")]
    voice_cloud_model: String,
    #[serde(default = "default_true_dto")]
    voice_cloud_fallback_local: bool,
    #[serde(default = "default_voice_trigger_mode")]
    voice_trigger_mode: String,
    #[serde(default)]
    voice_ai_polish: bool,
    #[serde(default = "default_voice_ai_style")]
    voice_ai_style: String,
    #[serde(default = "default_voice_ai_base_url")]
    voice_ai_base_url: String,
    #[serde(default = "default_voice_ai_model")]
    voice_ai_model: String,
    #[serde(default)]
    voice_ai_custom_prompt: String,
    #[serde(default = "default_voice_translate_target")]
    voice_translate_target: String,
    #[serde(default = "default_true_dto")]
    voice_lookup_enabled: bool,
    #[serde(default = "default_voice_lookup_target")]
    voice_lookup_target: String,
    #[serde(default)]
    voice_selection_rewrite: bool,
    #[serde(default = "default_true_dto")]
    auto_update: bool,
    #[serde(default = "default_true_dto")]
    show_toolbar: bool,
    #[serde(default)]
    toolbar_x: Option<i32>,
    #[serde(default)]
    toolbar_y: Option<i32>,
}

impl From<&UserPrefs> for PrefsDto {
    fn from(p: &UserPrefs) -> Self {
        Self {
            traditional_mode: p.traditional_mode,
            auto_space: p.auto_space,
            page_size: p.page_size,
            auto_pair_punctuation: p.auto_pair_punctuation,
            slash_to_dunhao: p.slash_to_dunhao,
            auto_number_punct: p.auto_number_punct,
            corner_quotes: p.corner_quotes,
            quick_select_semicolon: p.quick_select_semicolon,
            page_key_minus_eq: p.page_key_minus_eq,
            page_key_brackets: p.page_key_brackets,
            page_key_comma_period: p.page_key_comma_period,
            vertical_candidates: p.vertical_candidates,
            show_pinyin_row: p.show_pinyin_row,
            app_aware_mode: p.app_aware_mode,
            game_mode_guard: p.game_mode_guard,
            deferred_mode: p.deferred_mode,
            deferred_trigger_key: p.deferred_trigger_key.as_key().to_string(),
            enable_en_gloss: p.enable_en_gloss,
            enable_emoji_hint: p.enable_emoji_hint,
            enable_kaomoji_hint: p.enable_kaomoji_hint,
            enable_datetime_shortcut: p.enable_datetime_shortcut,
            enable_offline_translate: p.enable_offline_translate,
            enable_v_mode: p.enable_v_mode,
            enable_u_mode: p.enable_u_mode,
            enable_smart_format: p.enable_smart_format,
            enable_mixed_english: p.enable_mixed_english,
            enable_backspace_revert: p.enable_backspace_revert,
            enable_auto_adapt: p.enable_auto_adapt,
            enable_local_learning: p.enable_local_learning,
            enable_neural_rerank: p.enable_neural_rerank,
            show_correction_pinyin: p.show_correction_pinyin,
            accent_theme: p.accent_theme,
            theme_mode: p.theme_mode.clone(),
            candidate_font_size: p.candidate_font_size,
            candidate_material: p.candidate_material.clone(),
            candidate_motion: p.candidate_motion.clone(),
            panel_backdrop: p.panel_backdrop.clone(),
            panel_default_tab: p.panel_default_tab.clone(),
            panel_auto_focus_search: p.panel_auto_focus_search,
            panel_emoji_skin: p.panel_emoji_skin.clone(),
            panel_hotkey: p.panel_hotkey.clone(),
            clipboard_hotkey: p.clipboard_hotkey.clone(),
            typo_level: p.typo_level.as_key().to_string(),
            shuangpin: p.shuangpin.as_key().to_string(),
            wubi_pinyin_mix: p.wubi_pinyin_mix,
            wubi_auto_commit_unique: p.wubi_auto_commit_unique,
            fuzzy_enabled: p.fuzzy_enabled,
            fuzzy: FuzzyDto {
                z_zh: p.fuzzy.z_zh,
                c_ch: p.fuzzy.c_ch,
                s_sh: p.fuzzy.s_sh,
                k_g: p.fuzzy.k_g,
                l_n: p.fuzzy.l_n,
                f_h: p.fuzzy.f_h,
                r_l: p.fuzzy.r_l,
                an_ang: p.fuzzy.an_ang,
                en_eng: p.fuzzy.en_eng,
                in_ing: p.fuzzy.in_ing,
                an_ai: p.fuzzy.an_ai,
                eng_ong: p.fuzzy.eng_ong,
                ian_iang: p.fuzzy.ian_iang,
                on_ong: p.fuzzy.on_ong,
                uan_uang: p.fuzzy.uan_uang,
                un_ong: p.fuzzy.un_ong,
                un_iong: p.fuzzy.un_iong,
                hui_fei: p.fuzzy.hui_fei,
                huang_wang: p.fuzzy.huang_wang,
            },
            voice_enabled: p.voice_enabled,
            voice_engine: p.voice_engine.clone(),
            voice_language: p.voice_language.clone(),
            voice_punctuate: p.voice_punctuate,
            voice_live_preview: p.voice_live_preview,
            voice_floating_bar: p.voice_floating_bar,
            voice_bar_mode: p.voice_bar_mode.clone(),
            voice_quick_phrases: p.voice_quick_phrases,
            voice_mic_id: p.voice_mic_id.clone(),
            voice_other_ime_enabled: p.voice_other_ime_enabled,
            voice_cloud_base_url: p.voice_cloud_base_url.clone(),
            voice_cloud_model: p.voice_cloud_model.clone(),
            voice_cloud_fallback_local: p.voice_cloud_fallback_local,
            voice_trigger_mode: p.voice_trigger_mode.clone(),
            voice_ai_polish: p.voice_ai_polish,
            voice_ai_style: p.voice_ai_style.clone(),
            voice_ai_base_url: p.voice_ai_base_url.clone(),
            voice_ai_model: p.voice_ai_model.clone(),
            voice_ai_custom_prompt: p.voice_ai_custom_prompt.clone(),
            voice_translate_target: p.voice_translate_target.clone(),
            voice_lookup_enabled: p.voice_lookup_enabled,
            voice_lookup_target: p.voice_lookup_target.clone(),
            voice_selection_rewrite: p.voice_selection_rewrite,
            auto_update: p.auto_update,
            show_toolbar: p.show_toolbar,
            toolbar_x: p.toolbar_x,
            toolbar_y: p.toolbar_y,
        }
    }
}

impl PrefsDto {
    fn into_user_prefs(self) -> UserPrefs {
        let mut p = UserPrefs::default();
        p.traditional_mode = self.traditional_mode;
        p.auto_space = self.auto_space;
        p.page_size = if matches!(self.page_size, 5 | 7 | 9) {
            self.page_size
        } else {
            9
        };
        p.auto_pair_punctuation = self.auto_pair_punctuation;
        p.slash_to_dunhao = self.slash_to_dunhao;
        p.auto_number_punct = self.auto_number_punct;
        p.corner_quotes = self.corner_quotes;
        p.quick_select_semicolon = self.quick_select_semicolon;
        p.page_key_minus_eq = self.page_key_minus_eq;
        p.page_key_brackets = self.page_key_brackets;
        p.page_key_comma_period = self.page_key_comma_period;
        p.vertical_candidates = self.vertical_candidates;
        p.show_pinyin_row = self.show_pinyin_row;
        p.app_aware_mode = self.app_aware_mode;
        p.game_mode_guard = self.game_mode_guard;
        p.deferred_mode = self.deferred_mode;
        p.deferred_trigger_key = DeferredTriggerKey::from_key(&self.deferred_trigger_key);
        p.enable_en_gloss = self.enable_en_gloss;
        p.enable_emoji_hint = self.enable_emoji_hint;
        p.enable_kaomoji_hint = self.enable_kaomoji_hint;
        p.enable_datetime_shortcut = self.enable_datetime_shortcut;
        p.enable_offline_translate = self.enable_offline_translate;
        p.enable_v_mode = self.enable_v_mode;
        p.enable_u_mode = self.enable_u_mode;
        p.enable_smart_format = self.enable_smart_format;
        p.enable_mixed_english = self.enable_mixed_english;
        p.enable_backspace_revert = self.enable_backspace_revert;
        p.enable_auto_adapt = self.enable_auto_adapt;
        p.enable_local_learning = self.enable_local_learning;
        p.enable_neural_rerank = self.enable_neural_rerank;
        p.show_correction_pinyin = self.show_correction_pinyin;
        p.accent_theme = self.accent_theme.min(4);
        p.theme_mode = match self.theme_mode.as_str() {
            "light" | "dark" | "auto" => self.theme_mode,
            _ => "auto".to_string(),
        };
        p.candidate_font_size = self.candidate_font_size.clamp(15, 27);
        p.candidate_material = "solid".to_string();
        p.candidate_motion = match self.candidate_motion.as_str() {
            "off" => "off".to_string(),
            _ => "on".to_string(),
        };
        p.panel_backdrop = match self.panel_backdrop.as_str() {
            "translucent" | "standard" | "solid" => self.panel_backdrop,
            _ => "standard".to_string(),
        };
        p.panel_default_tab = match self.panel_default_tab.as_str() {
            "last" | "clipboard" | "snippets" | "emoji" | "kaomoji" | "symbols" => {
                self.panel_default_tab
            }
            _ => "last".to_string(),
        };
        p.panel_auto_focus_search = self.panel_auto_focus_search;
        p.panel_emoji_skin = match self.panel_emoji_skin.as_str() {
            "" | "\u{1F3FB}" | "\u{1F3FC}" | "\u{1F3FD}" | "\u{1F3FE}" | "\u{1F3FF}" => {
                self.panel_emoji_skin
            }
            _ => String::new(),
        };
        p.panel_hotkey = self.panel_hotkey;
        p.clipboard_hotkey = self.clipboard_hotkey;
        p.typo_level = TypoLevel::from_key(&self.typo_level);
        p.shuangpin = ShuangpinScheme::from_key(&self.shuangpin);
        p.wubi_pinyin_mix = self.wubi_pinyin_mix;
        p.wubi_auto_commit_unique = self.wubi_auto_commit_unique;
        p.fuzzy_enabled = self.fuzzy_enabled;
        p.fuzzy.z_zh = self.fuzzy.z_zh;
        p.fuzzy.c_ch = self.fuzzy.c_ch;
        p.fuzzy.s_sh = self.fuzzy.s_sh;
        p.fuzzy.k_g = self.fuzzy.k_g;
        p.fuzzy.l_n = self.fuzzy.l_n;
        p.fuzzy.f_h = self.fuzzy.f_h;
        p.fuzzy.r_l = self.fuzzy.r_l;
        p.fuzzy.an_ang = self.fuzzy.an_ang;
        p.fuzzy.en_eng = self.fuzzy.en_eng;
        p.fuzzy.in_ing = self.fuzzy.in_ing;
        p.fuzzy.an_ai = self.fuzzy.an_ai;
        p.fuzzy.eng_ong = self.fuzzy.eng_ong;
        p.fuzzy.ian_iang = self.fuzzy.ian_iang;
        p.fuzzy.on_ong = self.fuzzy.on_ong;
        p.fuzzy.uan_uang = self.fuzzy.uan_uang;
        p.fuzzy.un_ong = self.fuzzy.un_ong;
        p.fuzzy.un_iong = self.fuzzy.un_iong;
        p.fuzzy.hui_fei = self.fuzzy.hui_fei;
        p.fuzzy.huang_wang = self.fuzzy.huang_wang;
        p.voice_enabled = self.voice_enabled;
        p.voice_engine = match self.voice_engine.as_str() {
            "cloud" => "cloud".to_string(),
            _ => "local".to_string(),
        };
        p.voice_language = match self.voice_language.as_str() {
            "zh" | "en" | "yue" | "ja" | "ko" | "auto" => self.voice_language,
            _ => "auto".to_string(),
        };
        p.voice_punctuate = self.voice_punctuate;
        p.voice_live_preview = self.voice_live_preview;
        p.voice_bar_mode = match self.voice_bar_mode.as_str() {
            "shake" => "shake".to_string(),
            "off" => "off".to_string(),
            "always" => "always".to_string(),
            _ => if self.voice_floating_bar { "always".to_string() } else { "off".to_string() },
        };
        p.voice_floating_bar = p.voice_bar_mode != "off";
        p.voice_quick_phrases = self.voice_quick_phrases;
        let mic_clean = self.voice_mic_id.trim();
        p.voice_mic_id = if mic_clean.is_empty() {
            "default".to_string()
        } else {
            mic_clean.to_string()
        };
        p.voice_other_ime_enabled = self.voice_other_ime_enabled;
        let url_clean = self.voice_cloud_base_url.trim();
        p.voice_cloud_base_url = if url_clean.is_empty() {
            default_voice_cloud_base_url()
        } else {
            url_clean.to_string()
        };
        let model_clean = self.voice_cloud_model.trim();
        p.voice_cloud_model = if model_clean.is_empty() {
            default_voice_cloud_model()
        } else {
            model_clean.to_string()
        };
        p.voice_cloud_fallback_local = self.voice_cloud_fallback_local;
        p.voice_trigger_mode = match self.voice_trigger_mode.as_str() {
            "hold" => "hold".to_string(),
            "toggle" => "toggle".to_string(),
            _ => "smart".to_string(),
        };
        p.voice_ai_polish = self.voice_ai_polish;
        p.voice_ai_style = match self.voice_ai_style.as_str() {
            "clean" | "chat" | "formal" | "prompt" | "auto" => self.voice_ai_style,
            _ => "auto".to_string(),
        };
        let ai_url = self.voice_ai_base_url.trim();
        p.voice_ai_base_url = if ai_url.is_empty() {
            default_voice_ai_base_url()
        } else {
            ai_url.to_string()
        };
        let ai_model = self.voice_ai_model.trim();
        p.voice_ai_model = if ai_model.is_empty() {
            default_voice_ai_model()
        } else {
            ai_model.to_string()
        };
        p.voice_ai_custom_prompt = self.voice_ai_custom_prompt;
        let vt = self.voice_translate_target.trim();
        p.voice_translate_target = if vt.is_empty() {
            default_voice_translate_target()
        } else {
            vt.to_string()
        };
        p.voice_lookup_enabled = self.voice_lookup_enabled;
        let lt = self.voice_lookup_target.trim();
        p.voice_lookup_target = if lt.is_empty() {
            default_voice_lookup_target()
        } else {
            lt.to_string()
        };
        p.voice_selection_rewrite = self.voice_selection_rewrite;
        p.auto_update = self.auto_update;
        p.show_toolbar = self.show_toolbar;
        p.toolbar_x = self.toolbar_x;
        p.toolbar_y = self.toolbar_y;
        p
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CustomPhraseDto {
    word: String,
    code: String,
    rank: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BlockedDto {
    pinyin: String,
    word: String,
}

#[derive(Debug, Clone, Serialize)]
struct UserWordDto {
    word: String,
    pinyin: String,
    segmented_pinyin: String,
    count: u32,
    last_used_sec: u64,
}

#[derive(Debug, Clone, Serialize)]
struct PersonalEntityDto {
    kind: String,
    label: String,
    value: String,
    count: u32,
    last_used_sec: u64,
}

fn to_personal_dto(e: &tj_userdb::PersonalEntity) -> PersonalEntityDto {
    PersonalEntityDto {
        kind: e.effective_kind_key(),
        label: e.effective_label().to_string(),
        value: e.value.clone(),
        count: e.count,
        last_used_sec: e.last_used_sec,
    }
}

#[derive(Debug, Clone, Serialize)]
struct PreviewCandDto {
    word: String,
    pinyin: String,
    comment: String,
}

#[derive(Debug, Serialize)]
struct FullStateDto {
    build_version: String,
    prefs: PrefsDto,
    system_light: bool,
    dict_entries: u64,
    lm_name: String,
    lm_size_mb: f64,
    neural_loaded: bool,
    initials_loaded: bool,
    neural_name: String,
    wubi86_loaded: bool,
    wubi98_loaded: bool,
    config_dir: String,
    snippets: Vec<String>,
    custom_phrases: Vec<CustomPhraseDto>,
    blocked: Vec<BlockedDto>,
    user_words_total: usize,
    user_words: Vec<UserWordDto>,
    personal_entities_total: usize,
    personal_entities: Vec<PersonalEntityDto>,
    personal_categories: Vec<String>,
    clipboard_count: usize,
    clipboard_categories: Vec<String>,
    typing_stats: crate::typing_stats::TypingStatsDto,
    voice: crate::voice::VoiceStatusDto,
}

fn read_custom_phrases_file(core: &ServiceCore) -> Vec<CustomPhraseDto> {
    let Some(path) = core.userdb.read().unwrap().custom_phrases_path() else {
        return Vec::new();
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let mut cols = t.split('\t');
        let Some(word) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(code) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let rank = cols
            .next()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(2);
        out.push(CustomPhraseDto {
            word: word.to_string(),
            code: code.to_string(),
            rank,
        });
    }
    out
}

fn build_full_state(core: &ServiceCore) -> FullStateDto {
    let prefs = core.snapshot_prefs();
    let snippets = core.reload_snippets();
    let custom_phrases = read_custom_phrases_file(core);
    let (
        blocked,
        user_words_total,
        user_words,
        personal_entities_total,
        personal_entities,
        personal_categories,
    ) = {
        let udb = core.userdb.read().unwrap();
        let blocked = udb
            .list_blocked()
            .into_iter()
            .map(|(pinyin, word)| BlockedDto { pinyin, word })
            .collect();
        let total = udb.user_word_count();
        let words: Vec<UserWordDto> = udb
            .list_user_words("", 60)
            .into_iter()
            .map(|e| UserWordDto {
                word: e.word,
                pinyin: e.pinyin,
                segmented_pinyin: e.segmented_pinyin,
                count: e.count,
                last_used_sec: e.last_used_sec,
            })
            .collect();
        let p_items: Vec<PersonalEntityDto> = udb
            .list_personal_entities()
            .into_iter()
            .map(to_personal_dto)
            .collect();
        let p_total = p_items.len();
        let p_cats = udb.list_custom_personal_categories().to_vec();
        (blocked, total, words, p_total, p_items, p_cats)
    };
    let clipboard_count = core.clipboard_items_flat().len();
    let clip_meta = core.snapshot_clipboard_meta();
    let config_dir = core
        .prefs_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    let (lm_name, lm_size_mb) = core.lm_info();
    let (neural_loaded, neural_name) = core.neural_info();
    let (wubi86_loaded, wubi98_loaded) = core.wubi_info();
    let top_uw: Vec<(String, u64)> = user_words
        .iter()
        .take(20)
        .map(|w| (w.word.clone(), w.count as u64))
        .collect();
    let typing_stats = core.typing_stats.snapshot(&top_uw);
    let voice = build_voice_status(core, &prefs);

    FullStateDto {
        build_version: env!("TJ_BUILD_VERSION").to_string(),
        prefs: PrefsDto::from(&prefs),
        system_light: is_system_light_theme(),
        dict_entries: core.dict_total_entries(),
        lm_name,
        lm_size_mb,
        neural_loaded,
        initials_loaded: core.models.read().unwrap().neural.as_ref()
            .is_some_and(|model| model.initials_model().is_some()),
        neural_name,
        wubi86_loaded,
        wubi98_loaded,
        config_dir,
        snippets,
        custom_phrases,
        blocked,
        user_words_total,
        user_words,
        personal_entities_total,
        personal_entities,
        personal_categories,
        clipboard_count,
        clipboard_categories: clip_meta.categories,
        typing_stats,
        voice,
    }
}

fn build_voice_status(core: &ServiceCore, prefs: &UserPrefs) -> crate::voice::VoiceStatusDto {
    if let Some(vc) = crate::VOICE_CTRL.get() {
        return vc.status(prefs);
    }
    let key_path = core
        .prefs_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("voice_api_key.bin");
    crate::voice::VoiceStatusDto {
        model_installed: false,
        model_dir: String::new(),
        model_size_mb: 0.0,
        has_cloud_api_key: crate::voice::cloud::has_saved_api_key(&key_path),
        has_llm_api_key: false,
        conflict_with_deferred: crate::voice::is_right_alt_conflict(prefs),
        other_ime_supported: true,
        history_count: 0,
        vocab_count: 0,
    }
}

fn write_snippets_list(core: &ServiceCore, items: Vec<String>) -> Result<Vec<String>, String> {
    let clean: Vec<String> = items
        .into_iter()
        .map(|s| {
            s.replace("\r\n", "\\n")
                .replace(['\r', '\n'], "\\n")
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .collect();
    let mut content = String::from(
        "# 桐家输入法 · 常用语配置文件（支持「内容」或「触发词<Tab>内容」，# 开头为注释，保存后立即生效）\n",
    );
    for line in &clean {
        content.push_str(line);
        content.push('\n');
    }
    if let Some(parent) = core.snippets_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&core.snippets_path, content).map_err(|e| format!("写入常用语失败：{e}"))?;
    Ok(core.reload_snippets())
}

fn write_custom_phrases_list(
    core: &ServiceCore,
    items: Vec<CustomPhraseDto>,
) -> Result<Vec<CustomPhraseDto>, String> {
    let Some(path) = core.userdb.read().unwrap().custom_phrases_path() else {
        return Err("未找到自定义短语路径".to_string());
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut content = String::from(
        "# 桐家输入法 · 自定义短语（格式：内容<Tab>编码<Tab>顺位，支持 $date/$time 变量）\n",
    );
    let mut clean = Vec::new();
    for it in items {
        let word = it.word.replace(['\r', '\n', '\t'], " ").trim().to_string();
        let code: String = it
            .code
            .trim()
            .bytes()
            .filter(|b| b.is_ascii_alphabetic())
            .map(|b| b.to_ascii_lowercase() as char)
            .collect();
        if word.is_empty() || code.is_empty() {
            continue;
        }
        let rank = it.rank.clamp(1, 999);
        content.push_str(&format!("{word}\t{code}\t{rank}\n"));
        clean.push(CustomPhraseDto { word, code, rank });
    }
    std::fs::write(&path, content).map_err(|e| format!("写入自定义短语失败：{e}"))?;
    core.userdb
        .write()
        .unwrap()
        .reload_custom_phrases()
        .map_err(|e| format!("热重载自定义短语失败：{e}"))?;
    Ok(clean)
}

fn ok_json<T: Serialize>(data: &T) -> String {
    serde_json::json!({ "ok": true, "data": data }).to_string()
}

fn err_json(msg: impl AsRef<str>) -> String {
    serde_json::json!({ "ok": false, "error": msg.as_ref() }).to_string()
}

#[test]
fn app_aware_mode_settings_round_trip() {
    let mut prefs = UserPrefs::default();
    prefs.app_aware_mode = false;
    let mut json = serde_json::to_value(PrefsDto::from(&prefs)).unwrap();
    let read = |value| serde_json::from_value::<PrefsDto>(value).unwrap().into_user_prefs();
    assert!(!read(json.clone()).app_aware_mode);
    json.as_object_mut().unwrap().remove("app_aware_mode");
    assert!(read(json).app_aware_mode);
}

/// 处理来自独立设置进程 `tj-settings.exe` 的 JSON-RPC 请求
pub fn handle_settings_rpc(core: &Arc<ServiceCore>, action: &str, payload: &str) -> String {
    match action {
        "get_state" => ok_json(&build_full_state(core)),

        "update_prefs" => match serde_json::from_str::<PrefsDto>(payload) {
            Ok(dto) => {
                let prev = core.snapshot_prefs();
                let mut next = dto.into_user_prefs();
                if next.toolbar_x.is_none() && next.toolbar_y.is_none() {
                    next.toolbar_x = prev.toolbar_x;
                    next.toolbar_y = prev.toolbar_y;
                }
                core.apply_prefs(next);
                broadcast_panel_prefs_sync();
                let cur = core.snapshot_prefs();
                ok_json(&PrefsDto::from(&cur))
            }
            Err(e) => err_json(format!("配置解析失败：{e}")),
        },

        "reset_defaults" => {
            let def = UserPrefs::default();
            let _ = crate::apply_global_hotkeys_sync(&def.panel_hotkey, &def.clipboard_hotkey);
            core.apply_prefs(def.clone());
            broadcast_panel_prefs_sync();
            ok_json(&PrefsDto::from(&def))
        }

        "reset_typing_stats" => {
            let fresh = core.typing_stats.reset();
            ok_json(&fresh)
        }

        "preview_query" => {
            #[derive(Deserialize)]
            struct Req {
                raw: String,
            }
            let raw = serde_json::from_str::<Req>(payload)
                .map(|r| r.raw)
                .unwrap_or_default();
            let prefs = core.snapshot_prefs();
            let list: Vec<PreviewCandDto> = core
                .preview_query(&raw, &prefs)
                .into_iter()
                .map(|c| {
                    let pinyin = c
                        .steps
                        .iter()
                        .map(|s| s.pinyin.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    let comment = match tj_filter::vmode::parse_action_tag(c.comment.as_deref()) {
                        Some(tj_filter::vmode::QuickAction::Date(_)) => "日期菜单".to_string(),
                        Some(tj_filter::vmode::QuickAction::Time) => "时间菜单".to_string(),
                        Some(tj_filter::vmode::QuickAction::Weekday) => "星期菜单".to_string(),
                        Some(_) => "打开面板".to_string(),
                        None => c.comment.unwrap_or_default(),
                    };
                    PreviewCandDto {
                        word: c.text,
                        pinyin,
                        comment,
                    }
                })
                .collect();
            ok_json(&list)
        }

        "save_snippets" => match serde_json::from_str::<Vec<String>>(payload) {
            Ok(items) => match write_snippets_list(core, items) {
                Ok(reloaded) => ok_json(&reloaded),
                Err(e) => err_json(e),
            },
            Err(e) => err_json(format!("常用语参数无效：{e}")),
        },

        "save_custom_phrases" => match serde_json::from_str::<Vec<CustomPhraseDto>>(payload) {
            Ok(items) => match write_custom_phrases_list(core, items) {
                Ok(clean) => ok_json(&clean),
                Err(e) => err_json(e),
            },
            Err(e) => err_json(format!("自定义短语参数无效：{e}")),
        },

        "unblock_word" => match serde_json::from_str::<BlockedDto>(payload) {
            Ok(req) => {
                let removed = core
                    .userdb
                    .write()
                    .unwrap()
                    .unblock_word(&req.pinyin, &req.word);
                let rest: Vec<BlockedDto> = core
                    .userdb
                    .read()
                    .unwrap()
                    .list_blocked()
                    .into_iter()
                    .map(|(pinyin, word)| BlockedDto { pinyin, word })
                    .collect();
                ok_json(&serde_json::json!({ "removed": removed, "blocked": rest }))
            }
            Err(e) => err_json(format!("参数无效：{e}")),
        },

        "clear_blocked" => {
            let cleared = core.userdb.write().unwrap().clear_blocked();
            ok_json(&serde_json::json!({ "cleared": cleared }))
        }

        "local_learning_status" => ok_json(&core.learning.status()),
        "reset_personal_reranker" => {
            let reset = core.learning.reset_personal_reranker();
            for slot in core.sessions.lock().unwrap().values_mut() {
                slot.learning_generation = 0;
                slot.pending_learning = None;
                slot.session.set_local_ranker(None, 0);
            }
            match reset {
                Ok(()) => ok_json(&core.learning.status()),
                Err(e) => err_json(format!("重置个人重排失败，{e}")),
            }
        }
        "reset_auto_adapt" => {
            let cleared = core.userdb.write().unwrap().reset_auto_adapt();
            ok_json(&serde_json::json!({ "cleared": cleared }))
        }

        "import_external_dict" => {
            #[derive(Deserialize)]
            struct Req {
                path: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => match core
                    .userdb
                    .write()
                    .unwrap()
                    .import_external_dict(PathBuf::from(&req.path))
                {
                    Ok(n) => ok_json(&serde_json::json!({ "imported": n })),
                    Err(e) => err_json(format!("导入词库失败：{e}")),
                },
                Err(e) => err_json(format!("路径参数无效：{e}")),
            }
        }

        "export_backup" => {
            #[derive(Deserialize)]
            struct Req {
                path: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let tmp_path = std::env::temp_dir().join(format!(
                        "tongjia_udb_export_{}.json",
                        std::process::id()
                    ));
                    let exported = match core.userdb.read().unwrap().export_backup(&tmp_path) {
                        Ok(n) => n,
                        Err(e) => {
                            let _ = std::fs::remove_file(&tmp_path);
                            return err_json(format!("导出个人词库失败：{e}"));
                        }
                    };
                    let udb_val: serde_json::Value = match std::fs::read_to_string(&tmp_path)
                        .ok()
                        .and_then(|s| serde_json::from_str(&s).ok())
                    {
                        Some(v) => v,
                        None => {
                            let _ = std::fs::remove_file(&tmp_path);
                            return err_json("读取临时词库备份失败");
                        }
                    };
                    let _ = std::fs::remove_file(&tmp_path);

                    let prefs = PrefsDto::from(&core.snapshot_prefs());
                    let snippets = core.reload_snippets();
                    let custom_phrases = read_custom_phrases_file(core);
                    let clipboard_pins = core.snapshot_clipboard_pins();
                    let bundle = serde_json::json!({
                        "format": "tongjia_migration_v2",
                        "version": 2,
                        "prefs": prefs,
                        "snippets": snippets,
                        "custom_phrases": custom_phrases,
                        "clipboard_pins": clipboard_pins,
                        "userdb": udb_val,
                    });
                    match serde_json::to_string_pretty(&bundle)
                        .map_err(|e| format!("序列化迁移包失败：{e}"))
                        .and_then(|text| {
                            std::fs::write(&req.path, text)
                                .map_err(|e| format!("写入迁移包失败：{e}"))
                        }) {
                        Ok(_) => ok_json(&serde_json::json!({
                            "exported": exported,
                            "full_bundle": true,
                            "snippets": snippets.len(),
                            "custom_phrases": custom_phrases.len(),
                            "clipboard_pins": clipboard_pins.len(),
                        })),
                        Err(e) => err_json(e),
                    }
                }
                Err(e) => err_json(format!("路径参数无效：{e}")),
            }
        }

        "import_backup" => {
            #[derive(Deserialize)]
            struct Req {
                path: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let raw = match std::fs::read_to_string(&req.path) {
                        Ok(s) => s,
                        Err(e) => return err_json(format!("读取备份文件失败：{e}")),
                    };
                    let val: serde_json::Value = match serde_json::from_str(&raw) {
                        Ok(v) => v,
                        Err(e) => return err_json(format!("备份文件不是有效 JSON：{e}")),
                    };
                    if val.get("format").and_then(|v| v.as_str()) == Some("tongjia_migration_v2") {
                        // 1. 恢复全部偏好开关、双拼、模糊音与主题色
                        if let Some(p_val) = val.get("prefs") {
                            if let Ok(dto) = serde_json::from_value::<PrefsDto>(p_val.clone()) {
                                core.apply_prefs(dto.into_user_prefs());
                            }
                        }
                        // 2. 合并常用语（保留本机已有并追加包内新条目）
                        if let Some(s_val) = val.get("snippets") {
                            if let Ok(incoming) = serde_json::from_value::<Vec<String>>(s_val.clone()) {
                                let mut merged = core.reload_snippets();
                                for line in incoming {
                                    let t = line.replace(['\r', '\n'], " ").trim().to_string();
                                    if !t.is_empty() && !merged.iter().any(|x| x == &t) {
                                        merged.push(t);
                                    }
                                }
                                let _ = write_snippets_list(core, merged);
                            }
                        }
                        // 3. 合并自定义短语（按编码+内容去重）
                        if let Some(cp_val) = val.get("custom_phrases") {
                            if let Ok(incoming) =
                                serde_json::from_value::<Vec<CustomPhraseDto>>(cp_val.clone())
                            {
                                let mut merged = read_custom_phrases_file(core);
                                for item in incoming {
                                    let dup = merged
                                        .iter()
                                        .any(|x| x.code == item.code && x.word == item.word);
                                    if !dup {
                                        merged.push(item);
                                    }
                                }
                                let _ = write_custom_phrases_list(core, merged);
                            }
                        }
                        // 4. 合并置顶剪贴板
                        if let Some(pins_val) = val.get("clipboard_pins") {
                            if let Ok(pins) =
                                serde_json::from_value::<Vec<String>>(pins_val.clone())
                            {
                                let _ = core.merge_clipboard_pins(pins);
                            }
                        }
                        // 5. 合并恢复个人学习词库与屏蔽词
                        let mut imported = 0usize;
                        if let Some(udb_val) = val.get("userdb") {
                            let tmp_path = std::env::temp_dir().join(format!(
                                "tongjia_udb_import_{}.json",
                                std::process::id()
                            ));
                            if let Ok(text) = serde_json::to_string(udb_val) {
                                if std::fs::write(&tmp_path, text).is_ok() {
                                    imported = core
                                        .userdb
                                        .write()
                                        .unwrap()
                                        .import_backup(&tmp_path)
                                        .unwrap_or(0);
                                }
                            }
                            let _ = std::fs::remove_file(&tmp_path);
                        }
                        ok_json(&serde_json::json!({
                            "imported": imported,
                            "full_bundle": true
                        }))
                    } else {
                        // 向下兼容旧版纯个人词库 JSON 备份
                        match core
                            .userdb
                            .write()
                            .unwrap()
                            .import_backup(PathBuf::from(&req.path))
                        {
                            Ok(n) => ok_json(&serde_json::json!({
                                "imported": n,
                                "full_bundle": false
                            })),
                            Err(e) => err_json(format!("恢复备份失败：{e}")),
                        }
                    }
                }
                Err(e) => err_json(format!("路径参数无效：{e}")),
            }
        }

        "open_clipboard" => {
            core.capture_clipboard();
            open_settings_window_tab(Arc::clone(core), Some("snippets"));
            ok_json(&true)
        }

        "list_user_words" => {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct Req {
                query: String,
                limit: usize,
            }
            let req = serde_json::from_str::<Req>(payload).unwrap_or_default();
            let lim = if req.limit == 0 { 80 } else { req.limit.min(300) };
            let udb = core.userdb.read().unwrap();
            let total = udb.user_word_count();
            let items: Vec<UserWordDto> = udb
                .list_user_words(&req.query, lim)
                .into_iter()
                .map(|e| UserWordDto {
                    word: e.word,
                    pinyin: e.pinyin,
                    segmented_pinyin: e.segmented_pinyin,
                    count: e.count,
                    last_used_sec: e.last_used_sec,
                })
                .collect();
            ok_json(&serde_json::json!({
                "total": total,
                "items": items
            }))
        }

        "delete_user_word" => {
            #[derive(Deserialize)]
            struct Req {
                pinyin: String,
                word: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let (removed, total) = {
                        let mut udb = core.userdb.write().unwrap();
                        let r = udb.delete_user_word(&req.pinyin, &req.word);
                        (r, udb.user_word_count())
                    };
                    ok_json(&serde_json::json!({
                        "removed": removed,
                        "total": total
                    }))
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "list_personal_entities" => {
            let (items, categories) = {
                let udb = core.userdb.read().unwrap();
                let list: Vec<PersonalEntityDto> = udb
                    .list_personal_entities()
                    .into_iter()
                    .map(to_personal_dto)
                    .collect();
                let cats = udb.list_custom_personal_categories().to_vec();
                (list, cats)
            };
            let total = items.len();
            ok_json(&serde_json::json!({
                "total": total,
                "items": items,
                "categories": categories
            }))
        }

        "add_personal_category" => {
            #[derive(Deserialize)]
            struct Req {
                name: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let (added, categories) = {
                        let mut udb = core.userdb.write().unwrap();
                        let ok = udb.add_custom_personal_category(&req.name);
                        if ok {
                            let _ = udb.save();
                        }
                        (ok, udb.list_custom_personal_categories().to_vec())
                    };
                    ok_json(&serde_json::json!({
                        "added": added,
                        "categories": categories
                    }))
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "remove_personal_category" => {
            #[derive(Deserialize)]
            struct Req {
                name: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let (items, categories) = {
                        let mut udb = core.userdb.write().unwrap();
                        if udb.remove_custom_personal_category(&req.name) {
                            let _ = udb.save();
                        }
                        let list: Vec<PersonalEntityDto> = udb
                            .list_personal_entities()
                            .into_iter()
                            .map(to_personal_dto)
                            .collect();
                        (list, udb.list_custom_personal_categories().to_vec())
                    };
                    ok_json(&serde_json::json!({
                        "total": items.len(),
                        "items": items,
                        "categories": categories
                    }))
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "add_personal_entity" => {
            #[derive(Deserialize)]
            struct Req {
                #[serde(default)]
                kind: String,
                value: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let v = req.value.trim();
                    if v.is_empty() {
                        return err_json("内容不能为空");
                    }
                    let (added, items, categories) = {
                        let mut udb = core.userdb.write().unwrap();
                        let kind_key = req.kind.trim();
                        let n = if let Some(custom_cat) = kind_key.strip_prefix("custom:") {
                            let fallback_kind = if v.bytes().all(|b| b.is_ascii_digit()) {
                                PersonalEntityKind::LongNumber
                            } else {
                                PersonalEntityKind::Address
                            };
                            usize::from(udb.add_personal_entity_with_category(
                                fallback_kind,
                                v,
                                Some(custom_cat),
                            ))
                        } else if !kind_key.is_empty() {
                            usize::from(
                                udb.add_personal_entity(PersonalEntityKind::from_key(kind_key), v),
                            )
                        } else if udb.observe_personal_text_manual(v) {
                            1
                        } else {
                            usize::from(udb.add_personal_entity(
                                if v.bytes().all(|b| b.is_ascii_digit()) {
                                    PersonalEntityKind::LongNumber
                                } else {
                                    PersonalEntityKind::Address
                                },
                                v,
                            ))
                        };
                        if n > 0 {
                            let _ = udb.save();
                        }
                        let list: Vec<PersonalEntityDto> = udb
                            .list_personal_entities()
                            .into_iter()
                            .map(to_personal_dto)
                            .collect();
                        (n, list, udb.list_custom_personal_categories().to_vec())
                    };
                    ok_json(&serde_json::json!({
                        "added": added,
                        "total": items.len(),
                        "items": items,
                        "categories": categories
                    }))
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "remove_personal_entity" => {
            #[derive(Deserialize)]
            struct Req {
                value: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let (removed, items) = {
                        let mut udb = core.userdb.write().unwrap();
                        let r = udb.remove_personal_entity(&req.value);
                        if r {
                            let _ = udb.save();
                        }
                        let list: Vec<PersonalEntityDto> = udb
                            .list_personal_entities()
                            .into_iter()
                            .map(to_personal_dto)
                            .collect();
                        (r, list)
                    };
                    ok_json(&serde_json::json!({
                        "removed": removed,
                        "total": items.len(),
                        "items": items
                    }))
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "clear_personal_entities" => {
            let cleared = {
                let mut udb = core.userdb.write().unwrap();
                let n = udb.clear_personal_entities();
                if n > 0 {
                    let _ = udb.save();
                }
                n
            };
            if let Some(appdata) = std::env::var_os("APPDATA") {
                let _ = std::fs::remove_file(PathBuf::from(appdata).join("Tongjia").join("local_usage.tsv"));
            }
            ok_json(&serde_json::json!({
                "cleared": cleared,
                "total": 0,
                "items": []
            }))
        }

        "export_diagnostic_log" => {
            #[derive(Deserialize)]
            struct Req {
                path: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let prefs = core.snapshot_prefs();
                    let (_, lm_size_mb) = core.lm_info();
                    let (neural_loaded, _) = core.neural_info();
                    let neural_summary = match core.neural_telemetry() {
                        Some(t) if neural_loaded => format!(
                            "已加载 (calls={}, slow={}, trips={}, skipped={}, last={:.2}ms, max={:.2}ms, open={})",
                            t.total_calls,
                            t.slow_calls,
                            t.circuit_trips,
                            t.skipped_by_circuit,
                            t.last_elapsed_us as f64 / 1000.0,
                            t.max_elapsed_us as f64 / 1000.0,
                            t.circuit_open
                        ),
                        _ => if neural_loaded { "已加载" } else { "未加载" }.to_string(),
                    };
                    let (user_words_total, blocked_total, cell_dicts) = {
                        let udb = core.userdb.read().unwrap();
                        (
                            udb.user_word_count(),
                            udb.list_blocked().len(),
                            udb.enabled_cell_dicts().len(),
                        )
                    };
                    let active_sessions = core.sessions.lock().map(|m| m.len()).unwrap_or(0);
                    let ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let report = format!(
                        "=== 桐家输入法脱敏诊断报告 ===\n\
                         构建版本: {}\n\
                         生成时间戳: {ts}\n\
                         架构: {}\n\
                         主词典词条: {}\n\
                         语言模型大小: {:.1} MB\n\
                         神经重排: {}\n\
                         个人学习词条数: {}（已脱敏，不含词条内容）\n\
                         已屏蔽词数: {}（已脱敏）\n\
                         活跃会话数: {}\n\
                         启用分类词库数: {}\n\
                         输入方案: {:?}\n\
                         拼写纠错: {:?}\n\
                         候选排列: {}\n\
                         每页候选数: {}\n\
                         游戏防误触: {}\n",
                        env!("TJ_BUILD_VERSION"),
                        std::env::consts::ARCH,
                        core.dict_total_entries(),
                        lm_size_mb,
                        neural_summary,
                        user_words_total,
                        blocked_total,
                        active_sessions,
                        cell_dicts,
                        prefs.shuangpin,
                        prefs.typo_level,
                        if prefs.vertical_candidates { "竖向" } else { "横向" },
                        prefs.page_size,
                        prefs.game_mode_guard,
                    );
                    match std::fs::write(&req.path, report) {
                        Ok(_) => ok_json(&serde_json::json!({ "path": req.path })),
                        Err(e) => err_json(format!("写入诊断日志失败：{e}")),
                    }
                }
                Err(e) => err_json(format!("路径参数无效：{e}")),
            }
        }

        "open_config_folder" => {
            if let Some(dir) = core.prefs_dir() {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
            }
            ok_json(&true)
        }

        "open_external_url" => {
            #[derive(Deserialize)]
            struct UrlReq {
                url: String,
            }
            match serde_json::from_str::<UrlReq>(payload) {
                Ok(req) => {
                    let u = req.url.trim();
                    if (u.starts_with("mailto:") || u.starts_with("https://"))
                        && !u.contains(['\r', '\n', '"', '&', '|', ';', '`'])
                    {
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", u])
                            .spawn();
                        ok_json(&true)
                    } else {
                        err_json("不支持的外部链接协议")
                    }
                }
                Err(e) => err_json(format!("链接参数无效：{e}")),
            }
        }

        "open_snippets_file" => {
            open_snippets_file(&core.snippets_path);
            ok_json(&true)
        }

        "open_custom_phrases_file" => {
            if let Some(cp) = core.userdb.read().unwrap().custom_phrases_path() {
                open_file_in_notepad(&cp);
            }
            ok_json(&true)
        }

        // ==================== 独立输入板（Input Panel）RPC ====================
        "open_input_panel" => {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct OpenReq {
                tab: Option<String>,
            }
            let req = serde_json::from_str::<OpenReq>(payload).unwrap_or_default();
            let tab_ref = req
                .tab
                .as_deref()
                .filter(|t| matches!(*t, "clipboard" | "snippets" | "emoji" | "kaomoji" | "symbols"));
            open_input_panel(Arc::clone(core), tab_ref);
            ok_json(&true)
        }

        "open_clipboard_panel" => {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct OpenReq {
                tab: Option<String>,
            }
            let req = serde_json::from_str::<OpenReq>(payload).unwrap_or_default();
            let tab_ref = req
                .tab
                .as_deref()
                .filter(|t| matches!(*t, "clipboard" | "snippets"));
            open_clipboard_panel(Arc::clone(core), tab_ref);
            ok_json(&true)
        }

        "update_hotkeys" => {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct HotkeyReq {
                panel_hotkey: String,
                clipboard_hotkey: String,
            }
            match serde_json::from_str::<HotkeyReq>(payload) {
                Ok(req) => match crate::apply_global_hotkeys_sync(
                    &req.panel_hotkey,
                    &req.clipboard_hotkey,
                ) {
                    Ok((norm_panel, norm_clip)) => {
                        let mut next = core.snapshot_prefs();
                        next.panel_hotkey = norm_panel;
                        next.clipboard_hotkey = norm_clip;
                        core.apply_prefs(next.clone());
                        ok_json(&serde_json::json!({
                            "prefs": PrefsDto::from(&next),
                            "panel_hotkey": next.panel_hotkey,
                            "clipboard_hotkey": next.clipboard_hotkey,
                        }))
                    }
                    Err(msg) => err_json(msg),
                },
                Err(e) => err_json(format!("快捷键参数无效：{e}")),
            }
        }

        "panel_get_state" => {
            let prefs = core.snapshot_prefs();
            let light = resolve_light_theme(&prefs.theme_mode);
            let list = core.clipboard_merged_list();
            let clip_meta = core.snapshot_clipboard_meta();
            let snippets = core.reload_snippets();
            let now_sec = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let items: Vec<serde_json::Value> = list
                .into_iter()
                .enumerate()
                .map(|(idx, (text, pinned))| {
                    let category = clip_meta
                        .item_categories
                        .get(&text)
                        .cloned()
                        .unwrap_or_default();
                    let source_app = clip_meta
                        .item_sources
                        .get(&text)
                        .cloned()
                        .unwrap_or_default();
                    let ts_sec = clip_meta.item_timestamps.get(&text).copied().unwrap_or(0);
                    let time_label = if pinned {
                        "置顶常用".to_string()
                    } else if ts_sec > 0 && now_sec >= ts_sec {
                        let diff = now_sec - ts_sec;
                        if diff < 60 {
                            "刚刚".to_string()
                        } else if diff < 3600 {
                            format!("{}分钟前", diff / 60)
                        } else if diff < 86400 {
                            format!("{}小时前", diff / 3600)
                        } else {
                            format!("{}天前", diff / 86400)
                        }
                    } else if idx == 0 {
                        "刚刚".to_string()
                    } else {
                        "最近复制".to_string()
                    };
                    if let Some((_, w, h)) = clip_image::parse_image_meta(&text) {
                        let image_url =
                            clip_image::load_thumbnail_data_url(&core.clipboard_images_dir, &text)
                                .unwrap_or_default();
                        serde_json::json!({
                            "id": format!("clip-live-{idx}"),
                            "text": text,
                            "type": "image",
                            "imageUrl": image_url,
                            "imageWidth": w,
                            "imageHeight": h,
                            "category": category,
                            "sourceApp": source_app,
                            "pinned": pinned,
                            "timeLabel": time_label,
                            "ts": if ts_sec > 0 { ts_sec as i64 } else { 1_000_000i64 - (idx as i64) },
                        })
                    } else {
                        let typ = classify_clipboard_text(&text);
                        serde_json::json!({
                            "id": format!("clip-live-{idx}"),
                            "text": text,
                            "type": typ,
                            "category": category,
                            "sourceApp": source_app,
                            "pinned": pinned,
                            "timeLabel": time_label,
                            "ts": if ts_sec > 0 { ts_sec as i64 } else { 1_000_000i64 - (idx as i64) },
                        })
                    }
                })
                .collect();
            ok_json(&serde_json::json!({
                "light": light,
                "accent_theme": prefs.accent_theme,
                "panel_backdrop": prefs.panel_backdrop,
                "panel_default_tab": prefs.panel_default_tab,
                "panel_auto_focus_search": prefs.panel_auto_focus_search,
                "panel_emoji_skin": prefs.panel_emoji_skin,
                "panel_hotkey": prefs.panel_hotkey,
                "clipboard_hotkey": prefs.clipboard_hotkey,
                "clipboard": items,
                "clipboard_categories": clip_meta.categories,
                "snippets": snippets,
            }))
        }

        "add_clipboard_category" => {
            #[derive(Deserialize)]
            struct Req {
                name: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let categories = core.add_clipboard_category(&req.name);
                    ok_json(&serde_json::json!({ "categories": categories }))
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "remove_clipboard_category" => {
            #[derive(Deserialize)]
            struct Req {
                name: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let categories = core.remove_clipboard_category(&req.name);
                    ok_json(&serde_json::json!({ "categories": categories }))
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "panel_set_clip_category" => {
            #[derive(Deserialize)]
            struct Req {
                text: String,
                #[serde(default)]
                category: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    core.set_clipboard_item_category(&req.text, &req.category);
                    ok_json(&true)
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "panel_set_skin" => {
            #[derive(Deserialize)]
            struct SkinReq {
                skin: String,
            }
            match serde_json::from_str::<SkinReq>(payload) {
                Ok(req) => {
                    let s = req.skin.trim();
                    let valid = s.is_empty()
                        || matches!(
                            s,
                            "\u{1F3FB}" | "\u{1F3FC}" | "\u{1F3FD}" | "\u{1F3FE}" | "\u{1F3FF}"
                        );
                    if !valid {
                        return err_json("无效的肤色参数");
                    }
                    let mut p = core.snapshot_prefs();
                    p.panel_emoji_skin = s.to_string();
                    core.apply_prefs(p);
                    ok_json(&true)
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "panel_add_snippet" => {
            #[derive(Deserialize)]
            struct AddSnipReq {
                text: String,
                #[serde(default)]
                trigger: String,
            }
            match serde_json::from_str::<AddSnipReq>(payload) {
                Ok(req) => {
                    let clean_text = req
                        .text
                        .replace("\r\n", "\\n")
                        .replace(['\r', '\n'], "\\n")
                        .trim()
                        .to_string();
                    if clean_text.is_empty() {
                        return err_json("常用语内容不能为空");
                    }
                    let clean_trig: String = req
                        .trigger
                        .trim()
                        .replace(['\t', '\r', '\n'], "")
                        .chars()
                        .take(12)
                        .collect();
                    let entry = if clean_trig.is_empty() {
                        clean_text
                    } else {
                        format!("{clean_trig}\t{clean_text}")
                    };
                    let mut cur = core.reload_snippets();
                    if !cur.iter().any(|x| x == &entry) {
                        cur.insert(0, entry);
                    }
                    match write_snippets_list(core, cur) {
                        Ok(saved) => ok_json(&saved),
                        Err(e) => err_json(e),
                    }
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "panel_toggle_pin" => {
            #[derive(Deserialize)]
            struct PinReq {
                text: String,
            }
            match serde_json::from_str::<PinReq>(payload) {
                Ok(req) => {
                    let pinned = core.toggle_clipboard_pin(&req.text);
                    ok_json(&serde_json::json!({ "pinned": pinned }))
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "panel_delete_clip" => {
            #[derive(Deserialize)]
            struct DelReq {
                text: String,
            }
            match serde_json::from_str::<DelReq>(payload) {
                Ok(req) => {
                    core.delete_clipboard_entry(&req.text);
                    ok_json(&true)
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "panel_edit_clip" => {
            #[derive(Deserialize)]
            struct EditReq {
                old_text: String,
                new_text: String,
            }
            match serde_json::from_str::<EditReq>(payload) {
                Ok(req) => match core.edit_clipboard_entry(&req.old_text, &req.new_text) {
                    Ok(updated) => ok_json(&serde_json::json!({ "text": updated })),
                    Err(msg) => err_json(msg),
                },
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "panel_delete_snippet" => {
            #[derive(Deserialize)]
            struct DelSnipReq {
                raw: String,
            }
            match serde_json::from_str::<DelSnipReq>(payload) {
                Ok(req) => {
                    let mut cur = core.reload_snippets();
                    cur.retain(|x| x != &req.raw);
                    match write_snippets_list(core, cur) {
                        Ok(saved) => ok_json(&saved),
                        Err(e) => err_json(e),
                    }
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "panel_update_snippet" => {
            #[derive(Deserialize)]
            struct UpdSnipReq {
                old_raw: String,
                text: String,
                #[serde(default)]
                trigger: String,
            }
            match serde_json::from_str::<UpdSnipReq>(payload) {
                Ok(req) => {
                    let clean_text = req
                        .text
                        .replace("\r\n", "\\n")
                        .replace(['\r', '\n'], "\\n")
                        .trim()
                        .to_string();
                    if clean_text.is_empty() {
                        return err_json("常用语内容不能为空");
                    }
                    let clean_trig: String = req
                        .trigger
                        .trim()
                        .replace(['\t', '\r', '\n'], "")
                        .chars()
                        .take(12)
                        .collect();
                    let next_entry = if clean_trig.is_empty() {
                        clean_text
                    } else {
                        format!("{clean_trig}\t{clean_text}")
                    };
                    let mut cur = core.reload_snippets();
                    let mut replaced = false;
                    for item in cur.iter_mut() {
                        if item == &req.old_raw {
                            *item = next_entry.clone();
                            replaced = true;
                            break;
                        }
                    }
                    if !replaced && !cur.iter().any(|x| x == &next_entry) {
                        cur.insert(0, next_entry);
                    }
                    match write_snippets_list(core, cur) {
                        Ok(saved) => ok_json(&saved),
                        Err(e) => err_json(e),
                    }
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "panel_clear_unpinned" => {
            let removed = core.clear_unpinned_clipboard();
            ok_json(&serde_json::json!({ "removed": removed }))
        }

        "panel_insert" => {
            #[derive(Deserialize)]
            struct InsertReq {
                text: String,
                #[serde(default)]
                from_symbols: bool,
                #[serde(default)]
                target_hwnd: isize,
                #[serde(default)]
                keep_open: bool,
            }
            match serde_json::from_str::<InsertReq>(payload) {
                Ok(req) => {
                    let app_label = crate::current_foreground_app_name();
                    core.typing_stats
                        .record_panel_commit(&req.text, app_label.as_deref());
                    inject_text_to_target_window(
                        req.target_hwnd,
                        req.text,
                        req.keep_open,
                        req.from_symbols && core.auto_pair_punctuation.load(Ordering::Relaxed),
                        Some(core.clipboard_images_dir.clone()),
                    );
                    ok_json(&true)
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "voice_status" => {
            let prefs = core.snapshot_prefs();
            ok_json(&build_voice_status(core, &prefs))
        }

        "voice_save_api_key" => {
            #[derive(Deserialize)]
            struct Req {
                api_key: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let key_path = crate::VOICE_CTRL
                        .get()
                        .map(|vc| vc.api_key_path().to_path_buf())
                        .unwrap_or_else(|| {
                            core.prefs_dir()
                                .unwrap_or_else(|| PathBuf::from("."))
                                .join("voice_api_key.bin")
                        });
                    match crate::voice::cloud::save_encrypted_api_key(&key_path, &req.api_key) {
                        Ok(()) => {
                            let prefs = core.snapshot_prefs();
                            ok_json(&build_voice_status(core, &prefs))
                        }
                        Err(e) => err_json(e),
                    }
                }
                Err(e) => err_json(format!("参数无效：{e}")),
            }
        }

        "voice_test_cloud" => {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct Req {
                base_url: String,
                model: String,
                language: String,
                api_key: String,
            }
            let req = serde_json::from_str::<Req>(payload).unwrap_or_default();
            let prefs = core.snapshot_prefs();
            let key_path = crate::VOICE_CTRL
                .get()
                .map(|vc| vc.api_key_path().to_path_buf())
                .unwrap_or_else(|| {
                    core.prefs_dir()
                        .unwrap_or_else(|| PathBuf::from("."))
                        .join("voice_api_key.bin")
                });
            let api_key = if !req.api_key.trim().is_empty() {
                req.api_key.trim().to_string()
            } else {
                crate::voice::cloud::load_encrypted_api_key(&key_path)
            };
            let cfg = crate::voice::cloud::CloudConfig {
                base_url: if req.base_url.trim().is_empty() {
                    prefs.voice_cloud_base_url.clone()
                } else {
                    req.base_url
                },
                api_key,
                model: if req.model.trim().is_empty() {
                    prefs.voice_cloud_model.clone()
                } else {
                    req.model
                },
                language: if req.language.trim().is_empty() {
                    prefs.voice_language.clone()
                } else {
                    req.language
                },
            };
            match crate::voice::cloud::test_connection(&cfg) {
                Ok(msg) => ok_json(&serde_json::json!({ "message": msg })),
                Err(e) => err_json(e),
            }
        }

        "voice_fix_conflict" => {
            let mut next = core.snapshot_prefs();
            next.deferred_trigger_key = DeferredTriggerKey::ShiftSpace;
            core.apply_prefs(next.clone());
            let voice = build_voice_status(core, &next);
            ok_json(&serde_json::json!({
                "prefs": PrefsDto::from(&next),
                "voice": voice
            }))
        }

        "voice_save_llm_key" => {
            #[derive(Deserialize)]
            struct Req {
                api_key: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let key_path = crate::VOICE_CTRL
                        .get()
                        .map(|vc| vc.llm_key_path().to_path_buf())
                        .unwrap_or_else(|| {
                            core.prefs_dir()
                                .unwrap_or_else(|| PathBuf::from("."))
                                .join("voice_llm_api_key.bin")
                        });
                    match crate::voice::cloud::save_encrypted_api_key(&key_path, &req.api_key) {
                        Ok(()) => {
                            if let Some(vc) = crate::VOICE_CTRL.get() {
                                vc.reset_ai_cooldown();
                            }
                            let prefs = core.snapshot_prefs();
                            let voice = build_voice_status(core, &prefs);
                            ok_json(&serde_json::json!({ "voice": voice }))
                        }
                        Err(e) => err_json(&e),
                    }
                }
                Err(e) => err_json(&format!("参数错误：{e}")),
            }
        }

        "voice_test_llm" => {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct Req {
                base_url: String,
                model: String,
                api_key: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let prefs = core.snapshot_prefs();
                    let key_path = crate::VOICE_CTRL
                        .get()
                        .map(|vc| vc.llm_key_path().to_path_buf())
                        .unwrap_or_else(|| {
                            core.prefs_dir()
                                .unwrap_or_else(|| PathBuf::from("."))
                                .join("voice_llm_api_key.bin")
                        });
                    let effective_key = if !req.api_key.trim().is_empty() {
                        req.api_key.trim().to_string()
                    } else {
                        crate::voice::cloud::load_encrypted_api_key(&key_path)
                    };
                    let cfg = crate::voice::llm::LlmConfig {
                        base_url: if req.base_url.trim().is_empty() {
                            prefs.voice_ai_base_url
                        } else {
                            req.base_url
                        },
                        api_key: effective_key,
                        model: if req.model.trim().is_empty() {
                            prefs.voice_ai_model
                        } else {
                            req.model
                        },
                        custom_prompt: String::new(),
                    };
                    match crate::voice::llm::test_llm_connection(&cfg) {
                        Ok(msg) => ok_json(&serde_json::json!({ "message": msg })),
                        Err(e) => err_json(&e),
                    }
                }
                Err(e) => err_json(&format!("参数错误：{e}")),
            }
        }

        "voice_history_list" => {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct Req {
                mode: String,
                query: String,
                limit: usize,
            }
            let req = serde_json::from_str::<Req>(payload).unwrap_or_default();
            let lim = if req.limit == 0 { 80 } else { req.limit };
            let items = crate::VOICE_CTRL
                .get()
                .map(|vc| vc.list_history(&req.mode, &req.query, lim))
                .unwrap_or_default();
            ok_json(&serde_json::json!({ "items": items }))
        }

        "voice_history_delete" => {
            #[derive(Deserialize)]
            struct Req {
                id: u64,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let removed = crate::VOICE_CTRL
                        .get()
                        .map(|vc| vc.delete_history(req.id))
                        .unwrap_or(false);
                    let prefs = core.snapshot_prefs();
                    ok_json(&serde_json::json!({
                        "removed": removed,
                        "voice": build_voice_status(core, &prefs)
                    }))
                }
                Err(e) => err_json(&format!("参数错误：{e}")),
            }
        }

        "voice_history_clear" => {
            if let Some(vc) = crate::VOICE_CTRL.get() {
                vc.clear_history();
            }
            let prefs = core.snapshot_prefs();
            ok_json(&serde_json::json!({ "voice": build_voice_status(core, &prefs) }))
        }

        "voice_history_copy" => {
            #[derive(Deserialize)]
            struct Req {
                text: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    let ok = unsafe { crate::write_clipboard_text_raw(&req.text) };
                    if ok {
                        ok_json(&serde_json::json!({ "copied": true }))
                    } else {
                        err_json("写入剪贴板失败")
                    }
                }
                Err(e) => err_json(&format!("参数错误：{e}")),
            }
        }

        "voice_vocab_get" => {
            let content = crate::VOICE_CTRL
                .get()
                .map(|vc| vc.read_vocab_raw())
                .unwrap_or_default();
            ok_json(&serde_json::json!({ "content": content }))
        }

        "voice_vocab_save" => {
            #[derive(Deserialize)]
            struct Req {
                content: String,
            }
            match serde_json::from_str::<Req>(payload) {
                Ok(req) => {
                    if let Some(vc) = crate::VOICE_CTRL.get() {
                        match vc.save_vocab_raw(&req.content) {
                            Ok(count) => {
                                let prefs = core.snapshot_prefs();
                                ok_json(&serde_json::json!({
                                    "count": count,
                                    "voice": build_voice_status(core, &prefs)
                                }))
                            }
                            Err(e) => err_json(&e),
                        }
                    } else {
                        err_json("语音服务未就绪")
                    }
                }
                Err(e) => err_json(&format!("参数错误：{e}")),
            }
        }

        "voice_list_mics" => {
            let devices = crate::VOICE_CTRL
                .get()
                .map(|vc| vc.list_microphones())
                .unwrap_or_else(crate::voice::capture::list_input_devices);
            ok_json(&serde_json::json!({ "devices": devices }))
        }

        "voice_mic_test_start" => {
            #[derive(Deserialize, Default)]
            struct Req {
                #[serde(default)]
                device_id: String,
            }
            let req = serde_json::from_str::<Req>(payload).unwrap_or_default();
            if let Some(vc) = crate::VOICE_CTRL.get() {
                let id = (!req.device_id.trim().is_empty() && req.device_id.trim() != "default")
                    .then(|| req.device_id.trim().to_string());
                vc.start_mic_test(id);
                ok_json(&true)
            } else {
                err_json("语音服务未就绪")
            }
        }

        "voice_mic_test_poll" => {
            let (active, level, bands) = crate::VOICE_CTRL
                .get()
                .map(|vc| vc.poll_mic_test())
                .unwrap_or((false, 0, [0; 5]));
            ok_json(&serde_json::json!({
                "active": active,
                "level": level,
                "bands": bands
            }))
        }

        "voice_mic_test_stop" => {
            if let Some(vc) = crate::VOICE_CTRL.get() {
                vc.stop_mic_test();
            }
            ok_json(&true)
        }

        _ => err_json(format!("未知操作：{action}")),
    }
}

/// 自动识别剪贴板条目类型（链接 / 代码 / 文本），供输入板分类胶囊与复制规则引擎共用
pub(crate) fn classify_clipboard_text(text: &str) -> &'static str {
    let t = text.trim();
    if t.starts_with("http://")
        || t.starts_with("https://")
        || t.starts_with("ftp://")
        || (t.starts_with("www.") && !t.contains(' '))
    {
        return "link";
    }
    let code_hits = [
        "fn ", "let ", "const ", "function ", "class ", "import ", "export ", "return ", "=>",
        "SELECT ", "INSERT ", "UPDATE ", "DELETE ", "cargo ", "git ", "npm ", "pnpm ", "python ",
        "#!/", "pub ", "struct ", "impl ", "def ", "var ", "async ", "await ",
    ]
    .iter()
    .any(|kw| t.contains(kw));
    let sym_hits = t.contains('{') && t.contains('}')
        || t.contains("();")
        || t.contains("::")
        || (t.contains('\n') && (t.contains(';') || t.contains("  ")));
    if code_hits || sym_hits {
        "code"
    } else {
        "text"
    }
}

#[test]
fn diagnostic_export_excludes_user_text_and_paths() {
    let core = crate::session_tests::test_core().expect("test dictionary");
    core.userdb.write().unwrap().observe_personal_text("private@example.com");
    let path = std::env::temp_dir().join(format!("tj-diag-test-{}.txt", std::process::id()));
    let payload = serde_json::json!({"path":path}).to_string();
    let resp = handle_settings_rpc(&core, "export_diagnostic_log", &payload);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&resp).unwrap()["ok"], true);
    let report = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(report.contains(env!("TJ_BUILD_VERSION")));
    for field in ["private@example.com", "tsf_crash.log", "crash.log", "backtrace:", r":\", "APPDATA"] {
        assert!(!report.contains(field), "{field}");
    }
}
