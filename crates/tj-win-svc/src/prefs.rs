//! 用户偏好、按应用记忆与剪贴板元数据持久化。
use super::*;

pub(crate) fn load_app_modes(path: &Path) -> FxHashMap<String, bool> {
    let mut modes = FxHashMap::default();
    if path.as_os_str().is_empty() {
        return modes;
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return modes;
    };
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let exe = k.trim().to_ascii_lowercase();
        if !should_remember_app_exe(&exe) {
            continue;
        }
        let chinese = match v.trim().to_ascii_lowercase().as_str() {
            "zh" | "cn" | "chinese" | "true" | "1" => true,
            "en" | "english" | "false" | "0" => false,
            _ => continue,
        };
        modes.insert(exe, chinese);
    }
    modes
}

pub(crate) fn save_app_modes(path: &Path, modes: &FxHashMap<String, bool>) -> std::io::Result<()> {
    if path.as_os_str().is_empty() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut entries: Vec<(&String, &bool)> = modes.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let mut body = String::with_capacity(entries.len() * 24 + 48);
    body.push_str("# Tongjia per-app Chinese/English mode memory\n");
    for (exe, &chinese) in entries {
        body.push_str(exe);
        body.push('=');
        body.push_str(if chinese { "zh" } else { "en" });
        body.push('\n');
    }
    let tmp = path.with_extension("ini.tmp");
    let result = std::fs::write(&tmp, body).and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[derive(Debug, Clone)]
pub(crate) struct UserPrefs {
    pub traditional_mode: bool,
    pub auto_space: bool,
    pub page_size: usize,
    pub auto_pair_punctuation: bool,
    pub slash_to_dunhao: bool,
    pub auto_number_punct: bool,
    pub corner_quotes: bool,
    pub quick_select_semicolon: bool,
    pub page_key_minus_eq: bool,
    pub page_key_brackets: bool,
    pub page_key_comma_period: bool,
    pub vertical_candidates: bool,
    pub show_pinyin_row: bool,
    pub app_aware_mode: bool,
    pub game_mode_guard: bool,
    pub deferred_mode: bool,
    pub deferred_trigger_key: DeferredTriggerKey,
    pub enable_en_gloss: bool,
    pub enable_emoji_hint: bool,
    pub enable_kaomoji_hint: bool,
    pub enable_datetime_shortcut: bool,
    pub enable_offline_translate: bool,
    pub enable_v_mode: bool,
    pub enable_u_mode: bool,
    pub enable_smart_format: bool,
    pub enable_mixed_english: bool,
    pub enable_backspace_revert: bool,
    pub enable_auto_adapt: bool,
    pub enable_local_learning: bool,
    pub enable_neural_rerank: bool,
    pub show_correction_pinyin: bool,
    pub accent_theme: u8,
    pub theme_mode: String,
    pub candidate_font_size: u8,
    pub candidate_material: String,
    pub candidate_motion: String,
    pub panel_backdrop: String,
    pub panel_default_tab: String,
    pub panel_auto_focus_search: bool,
    pub panel_emoji_skin: String,
    /// 全局热键：独立综合输入板（默认 Alt+V，空串表示不启用）
    pub panel_hotkey: String,
    /// 全局热键：独立剪贴板+常用语专窗（默认 Alt+W，空串表示不启用）
    pub clipboard_hotkey: String,
    pub clipboard_history_enabled: bool,
    pub typo_level: TypoLevel,
    pub shuangpin: ShuangpinScheme,
    pub wubi_pinyin_mix: bool,
    pub wubi_auto_commit_unique: bool,
    pub fuzzy_enabled: bool,
    pub fuzzy: FuzzyConfig,
    // --- 语音输入（按需开启，右 Alt 按住说话，API Key 另以 DPAPI 加密保存） ---
    pub voice_enabled: bool,
    pub voice_engine: String,
    pub voice_local_model: String,
    pub voice_language: String,
    pub voice_punctuate: bool,
    pub voice_live_preview: bool,
    pub voice_floating_bar: bool,
    pub voice_bar_mode: String,
    pub voice_quick_phrases: bool,
    pub voice_mic_id: String,
    pub voice_other_ime_enabled: bool,
    pub voice_cloud_base_url: String,
    pub voice_cloud_model: String,
    pub voice_cloud_fallback_local: bool,
    pub voice_trigger_mode: String,
    pub voice_ai_polish: bool,
    pub voice_ai_style: String,
    pub voice_ai_base_url: String,
    pub voice_ai_model: String,
    pub voice_ai_custom_prompt: String,
    pub voice_translate_target: String,
    pub voice_lookup_enabled: bool,
    pub voice_lookup_target: String,
    pub voice_selection_rewrite: bool,
    pub auto_update: bool,
    pub show_toolbar: bool,
    pub toolbar_x: Option<i32>,
    pub toolbar_y: Option<i32>,
}

impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            traditional_mode: false,
            auto_space: true,
            page_size: DEFAULT_PAGE_SIZE,
            auto_pair_punctuation: true,
            slash_to_dunhao: false,
            auto_number_punct: true,
            corner_quotes: false,
            quick_select_semicolon: false,
            page_key_minus_eq: true,
            page_key_brackets: false,
            page_key_comma_period: false,
            vertical_candidates: false,
            show_pinyin_row: false,
            app_aware_mode: true,
            game_mode_guard: true,
            deferred_mode: false,
            deferred_trigger_key: DeferredTriggerKey::ShiftSpace,
            enable_en_gloss: false,
            enable_emoji_hint: true,
            enable_kaomoji_hint: true,
            enable_datetime_shortcut: false,
            enable_offline_translate: false,
            enable_v_mode: true,
            enable_u_mode: true,
            enable_smart_format: true,
            enable_mixed_english: true,
            enable_backspace_revert: true,
            enable_auto_adapt: true,
            enable_local_learning: false,
            enable_neural_rerank: true,
            show_correction_pinyin: false,
            accent_theme: 0,
            theme_mode: "auto".to_string(),
            candidate_font_size: 19,
            candidate_material: "solid".to_string(),
            candidate_motion: "on".to_string(),
            panel_backdrop: "standard".to_string(),
            panel_default_tab: "last".to_string(),
            panel_auto_focus_search: false,
            panel_emoji_skin: String::new(),
            panel_hotkey: "Alt+V".to_string(),
            clipboard_hotkey: "Alt+W".to_string(),
            clipboard_history_enabled: false,
            typo_level: TypoLevel::Standard,
            shuangpin: ShuangpinScheme::Full,
            wubi_pinyin_mix: true,
            wubi_auto_commit_unique: true,
            fuzzy_enabled: false,
            fuzzy: FuzzyConfig::default(),
            voice_enabled: false,
            voice_engine: "local".to_string(),
            voice_local_model: "standard".to_string(),
            voice_language: "auto".to_string(),
            voice_punctuate: true,
            voice_live_preview: false,
            voice_floating_bar: true,
            voice_bar_mode: "always".to_string(),
            voice_quick_phrases: false,
            voice_mic_id: "default".to_string(),
            voice_other_ime_enabled: false,
            voice_cloud_base_url: "https://api.openai.com/v1".to_string(),
            voice_cloud_model: "whisper-1".to_string(),
            voice_cloud_fallback_local: true,
            voice_trigger_mode: "smart".to_string(),
            voice_ai_polish: false,
            voice_ai_style: "auto".to_string(),
            voice_ai_base_url: "https://api.deepseek.com/v1".to_string(),
            voice_ai_model: "deepseek-chat".to_string(),
            voice_ai_custom_prompt: String::new(),
            voice_translate_target: "en".to_string(),
            voice_lookup_enabled: false,
            voice_lookup_target: "zh".to_string(),
            voice_selection_rewrite: false,
            auto_update: true,
            show_toolbar: false,
            toolbar_x: None,
            toolbar_y: None,
        }
    }
}

pub(crate) fn load_prefs(path: &Path) -> UserPrefs {
    let mut prefs = UserPrefs::default();
    let mut seen_fuzzy_enabled = false;
    let mut saved_clipboard_history = None;
    let mut legacy_clipboard_prefs = false;
    if let Ok(s) = std::fs::read_to_string(path) {
        for raw in s.lines() {
            let line = raw.trim();
            if let Some(v) = line.strip_prefix("traditional_mode=") {
                prefs.traditional_mode = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("auto_space=") {
                prefs.auto_space = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("auto_pair_punctuation=") {
                prefs.auto_pair_punctuation = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("slash_to_dunhao=") {
                prefs.slash_to_dunhao = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("auto_number_punct=") {
                prefs.auto_number_punct = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("corner_quotes=") {
                prefs.corner_quotes = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("quick_select_semicolon=") {
                prefs.quick_select_semicolon = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("page_key_minus_eq=") {
                prefs.page_key_minus_eq = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("page_key_brackets=") {
                prefs.page_key_brackets = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("page_key_comma_period=") {
                prefs.page_key_comma_period = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("vertical_candidates=") {
                prefs.vertical_candidates = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("show_pinyin_row=") {
                prefs.show_pinyin_row = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("app_aware_mode=") {
                prefs.app_aware_mode = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("game_mode_guard=") {
                prefs.game_mode_guard = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("deferred_mode=") {
                prefs.deferred_mode = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("deferred_trigger_key=") {
                prefs.deferred_trigger_key = DeferredTriggerKey::from_key(v);
            } else if let Some(v) = line.strip_prefix("enable_en_gloss=") {
                prefs.enable_en_gloss = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("enable_emoji_hint=") {
                prefs.enable_emoji_hint = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("enable_kaomoji_hint=") {
                prefs.enable_kaomoji_hint = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("enable_datetime_shortcut=") {
                prefs.enable_datetime_shortcut = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("enable_offline_translate=") {
                prefs.enable_offline_translate = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("enable_v_mode=") {
                prefs.enable_v_mode = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("enable_u_mode=") {
                prefs.enable_u_mode = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("enable_smart_format=") {
                prefs.enable_smart_format = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("enable_mixed_english=") {
                prefs.enable_mixed_english = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("enable_backspace_revert=") {
                prefs.enable_backspace_revert = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("enable_auto_adapt=") {
                prefs.enable_auto_adapt = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("enable_local_learning=") {
                prefs.enable_local_learning = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("enable_neural_rerank=") {
                prefs.enable_neural_rerank = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("fuzzy_enabled=") {
                prefs.fuzzy_enabled = v.trim() == "true";
                seen_fuzzy_enabled = true;
            } else if let Some(v) = line.strip_prefix("show_correction_pinyin=") {
                prefs.show_correction_pinyin = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("accent_theme=") {
                if let Ok(a) = v.trim().parse::<u8>() {
                    if a <= 4 {
                        prefs.accent_theme = a;
                    }
                }
            } else if let Some(v) = line.strip_prefix("theme_mode=") {
                let m = v.trim();
                if matches!(m, "auto" | "light" | "dark") {
                    prefs.theme_mode = m.to_string();
                }
            } else if let Some(v) = line.strip_prefix("candidate_font_size=") {
                if let Ok(sz) = v.trim().parse::<u8>() {
                    prefs.candidate_font_size = sz.clamp(15, 27);
                }
            } else if let Some(_v) = line.strip_prefix("candidate_material=") {
                // 候选窗已统一为纯色实底渲染，旧配置兼容归并为 solid
                prefs.candidate_material = "solid".to_string();
            } else if let Some(v) = line.strip_prefix("candidate_motion=") {
                let m = v.trim();
                prefs.candidate_motion = if m == "off" {
                    "off".to_string()
                } else {
                    "on".to_string()
                };
            } else if let Some(v) = line.strip_prefix("panel_backdrop=") {
                let m = v.trim();
                if matches!(m, "translucent" | "standard" | "solid") {
                    prefs.panel_backdrop = m.to_string();
                }
            } else if let Some(v) = line.strip_prefix("panel_default_tab=") {
                let t = v.trim();
                if matches!(t, "last" | "clipboard" | "snippets" | "emoji" | "kaomoji" | "symbols") {
                    prefs.panel_default_tab = t.to_string();
                }
            } else if let Some(v) = line.strip_prefix("panel_auto_focus_search=") {
                prefs.panel_auto_focus_search = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("panel_emoji_skin=") {
                let s = v.trim();
                if s.is_empty()
                    || matches!(s, "\u{1F3FB}" | "\u{1F3FC}" | "\u{1F3FD}" | "\u{1F3FE}" | "\u{1F3FF}")
                {
                    prefs.panel_emoji_skin = s.to_string();
                }
            } else if let Some(v) = line.strip_prefix("panel_hotkey=") {
                let s = v.trim();
                if s.is_empty() {
                    prefs.panel_hotkey.clear();
                } else if let Ok(Some((_, _, norm))) = parse_global_hotkey(s) {
                    prefs.panel_hotkey = norm;
                }
            } else if let Some(v) = line.strip_prefix("clipboard_history_enabled=") {
                saved_clipboard_history = Some(v.trim() == "true");
            } else if let Some(v) = line.strip_prefix("clipboard_hotkey=") {
                legacy_clipboard_prefs = true;
                let s = v.trim();
                if s.is_empty() {
                    prefs.clipboard_hotkey.clear();
                } else if let Ok(Some((_, _, norm))) = parse_global_hotkey(s) {
                    prefs.clipboard_hotkey = norm;
                }
            } else if let Some(v) = line.strip_prefix("typo_level=") {
                prefs.typo_level = TypoLevel::from_key(v);
            } else if let Some(v) = line.strip_prefix("shuangpin=") {
                prefs.shuangpin = ShuangpinScheme::from_key(v);
            } else if let Some(v) = line.strip_prefix("wubi_pinyin_mix=") {
                prefs.wubi_pinyin_mix = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("wubi_auto_commit_unique=") {
                prefs.wubi_auto_commit_unique = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("page_size=") {
                if let Ok(n) = v.trim().parse::<usize>() {
                    if matches!(n, 5 | 7 | 9) {
                        prefs.page_size = n;
                    }
                }
            } else if let Some(v) = line.strip_prefix("fuzzy_z_zh=") {
                prefs.fuzzy.z_zh = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_c_ch=") {
                prefs.fuzzy.c_ch = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_s_sh=") {
                prefs.fuzzy.s_sh = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_k_g=") {
                prefs.fuzzy.k_g = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_l_n=") {
                prefs.fuzzy.l_n = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_f_h=") {
                prefs.fuzzy.f_h = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_r_l=") {
                prefs.fuzzy.r_l = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_an_ang=") {
                prefs.fuzzy.an_ang = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_en_eng=") {
                prefs.fuzzy.en_eng = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_in_ing=") {
                prefs.fuzzy.in_ing = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_an_ai=") {
                prefs.fuzzy.an_ai = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_eng_ong=") {
                prefs.fuzzy.eng_ong = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_ian_iang=") {
                prefs.fuzzy.ian_iang = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_on_ong=") {
                prefs.fuzzy.on_ong = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_uan_uang=") {
                prefs.fuzzy.uan_uang = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_un_ong=") {
                prefs.fuzzy.un_ong = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_un_iong=") {
                prefs.fuzzy.un_iong = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_hui_fei=") {
                prefs.fuzzy.hui_fei = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("fuzzy_huang_wang=") {
                prefs.fuzzy.huang_wang = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("voice_enabled=") {
                prefs.voice_enabled = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("voice_engine=") {
                prefs.voice_engine = match v.trim() {
                    "cloud" => "cloud".to_string(),
                    "auto" => "auto".to_string(),
                    _ => "local".to_string(),
                };
            } else if let Some(v) = line.strip_prefix("voice_local_model=") {
                prefs.voice_local_model = match v.trim() {
                    "large" => "large".to_string(),
                    _ => "standard".to_string(),
                };
            } else if let Some(v) = line.strip_prefix("voice_language=") {
                prefs.voice_language = match v.trim() {
                    "zh" | "en" | "yue" | "ja" | "ko" | "auto" => v.trim().to_string(),
                    _ => "auto".to_string(),
                };
            } else if let Some(v) = line.strip_prefix("voice_punctuate=") {
                prefs.voice_punctuate = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("voice_live_preview=") {
                prefs.voice_live_preview = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("voice_floating_bar=") {
                prefs.voice_floating_bar = v.trim() != "false";
                if !prefs.voice_floating_bar && prefs.voice_bar_mode == "always" {
                    prefs.voice_bar_mode = "off".to_string();
                }
            } else if let Some(v) = line.strip_prefix("voice_bar_mode=") {
                prefs.voice_bar_mode = match v.trim() {
                    "shake" => "shake".to_string(),
                    "off" => "off".to_string(),
                    _ => "always".to_string(),
                };
                prefs.voice_floating_bar = prefs.voice_bar_mode != "off";
            } else if let Some(v) = line.strip_prefix("voice_quick_phrases=") {
                prefs.voice_quick_phrases = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("voice_mic_id=") {
                let t = v.trim();
                prefs.voice_mic_id = if t.is_empty() {
                    "default".to_string()
                } else {
                    t.to_string()
                };
            } else if let Some(v) = line.strip_prefix("voice_other_ime_enabled=") {
                prefs.voice_other_ime_enabled = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("voice_cloud_base_url=") {
                let t = v.trim();
                if !t.is_empty() {
                    prefs.voice_cloud_base_url = t.to_string();
                }
            } else if let Some(v) = line.strip_prefix("voice_cloud_model=") {
                let t = v.trim();
                if !t.is_empty() {
                    prefs.voice_cloud_model = t.to_string();
                }
            } else if let Some(v) = line.strip_prefix("voice_cloud_fallback_local=") {
                prefs.voice_cloud_fallback_local = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("check_updates_on_open=") {
                prefs.auto_update = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("voice_trigger_mode=") {
                prefs.voice_trigger_mode = match v.trim() {
                    "hold" => "hold".to_string(),
                    "toggle" => "toggle".to_string(),
                    _ => "smart".to_string(),
                };
            } else if let Some(v) = line.strip_prefix("voice_ai_polish=") {
                prefs.voice_ai_polish = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("voice_ai_style=") {
                prefs.voice_ai_style = match v.trim() {
                    "clean" | "chat" | "formal" | "prompt" | "auto" => v.trim().to_string(),
                    _ => "auto".to_string(),
                };
            } else if let Some(v) = line.strip_prefix("voice_ai_base_url=") {
                let t = v.trim();
                if !t.is_empty() {
                    prefs.voice_ai_base_url = t.to_string();
                }
            } else if let Some(v) = line.strip_prefix("voice_ai_model=") {
                let t = v.trim();
                if !t.is_empty() {
                    prefs.voice_ai_model = t.to_string();
                }
            } else if let Some(v) = line.strip_prefix("voice_ai_custom_prompt=") {
                prefs.voice_ai_custom_prompt = v.replace("\\n", "\n");
            } else if let Some(v) = line.strip_prefix("voice_translate_target=") {
                let t = v.trim();
                if !t.is_empty() {
                    prefs.voice_translate_target = t.to_string();
                }
            } else if let Some(v) = line.strip_prefix("voice_lookup_enabled=") {
                prefs.voice_lookup_enabled = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("voice_lookup_target=") {
                let t = v.trim();
                if !t.is_empty() {
                    prefs.voice_lookup_target = t.to_string();
                }
            } else if let Some(v) = line.strip_prefix("voice_selection_rewrite=") {
                prefs.voice_selection_rewrite = v.trim() == "true";
            } else if let Some(v) = line.strip_prefix("show_toolbar=") {
                prefs.show_toolbar = v.trim() != "false";
            } else if let Some(v) = line.strip_prefix("toolbar_x=") {
                prefs.toolbar_x = v.trim().parse::<i32>().ok();
            } else if let Some(v) = line.strip_prefix("toolbar_y=") {
                prefs.toolbar_y = v.trim().parse::<i32>().ok();
            }
        }
    }
    // 旧版完整配置总会写出剪贴板快捷键。安装器只写方案的种子文件属于新用户。
    prefs.clipboard_history_enabled = saved_clipboard_history.unwrap_or(legacy_clipboard_prefs);
    if !seen_fuzzy_enabled {
        prefs.fuzzy_enabled = prefs.fuzzy.any_enabled();
    }
    prefs
}

pub(crate) fn save_prefs(path: &Path, p: &UserPrefs) {
    let _ = try_save_prefs(path, p);
}

pub(crate) fn try_save_prefs(path: &Path, p: &UserPrefs) -> std::io::Result<()> {
    if path.as_os_str().is_empty() { return Ok(()) }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let b = |v: bool| if v { "true" } else { "false" };
    let body = format!(
        concat!(
            "traditional_mode={}\n",
            "auto_space={}\n",
            "page_size={}\n",
            "auto_pair_punctuation={}\n",
            "slash_to_dunhao={}\n",
            "auto_number_punct={}\n",
            "corner_quotes={}\n",
            "quick_select_semicolon={}\n",
            "page_key_minus_eq={}\n",
            "page_key_brackets={}\n",
            "page_key_comma_period={}\n",
            "vertical_candidates={}\n",
            "show_pinyin_row={}\n",
            "app_aware_mode={}\n",
            "game_mode_guard={}\n",
            "deferred_mode={}\n",
            "deferred_trigger_key={}\n",
            "enable_en_gloss={}\n",
            "enable_emoji_hint={}\n",
            "enable_kaomoji_hint={}\n",
            "enable_datetime_shortcut={}\n",
            "enable_offline_translate={}\n",
            "enable_v_mode={}\n",
            "enable_u_mode={}\n",
            "enable_smart_format={}\n",
            "enable_mixed_english={}\n",
            "enable_backspace_revert={}\n",
            "enable_auto_adapt={}\n",
            "enable_local_learning={}\n",
            "enable_neural_rerank={}\n",
            "show_correction_pinyin={}\n",
            "accent_theme={}\n",
            "theme_mode={}\n",
            "candidate_font_size={}\n",
            "candidate_material={}\n",
            "candidate_motion={}\n",
            "panel_backdrop={}\n",
            "panel_default_tab={}\n",
            "panel_auto_focus_search={}\n",
            "panel_emoji_skin={}\n",
            "panel_hotkey={}\n",
            "clipboard_hotkey={}\n",
            "clipboard_history_enabled={}\n",
            "typo_level={}\n",
            "shuangpin={}\n",
            "wubi_pinyin_mix={}\n",
            "wubi_auto_commit_unique={}\n",
            "fuzzy_enabled={}\n",
            "fuzzy_z_zh={}\n",
            "fuzzy_c_ch={}\n",
            "fuzzy_s_sh={}\n",
            "fuzzy_k_g={}\n",
            "fuzzy_l_n={}\n",
            "fuzzy_f_h={}\n",
            "fuzzy_r_l={}\n",
            "fuzzy_an_ang={}\n",
            "fuzzy_en_eng={}\n",
            "fuzzy_in_ing={}\n",
            "fuzzy_an_ai={}\n",
            "fuzzy_eng_ong={}\n",
            "fuzzy_ian_iang={}\n",
            "fuzzy_on_ong={}\n",
            "fuzzy_uan_uang={}\n",
            "fuzzy_un_ong={}\n",
            "fuzzy_un_iong={}\n",
            "fuzzy_hui_fei={}\n",
            "fuzzy_huang_wang={}\n",
            "voice_enabled={}\n",
            "voice_engine={}\n",
            "voice_local_model={}\n",
            "voice_language={}\n",
            "voice_punctuate={}\n",
            "voice_live_preview={}\n",
            "voice_floating_bar={}\n",
            "voice_bar_mode={}\n",
            "voice_quick_phrases={}\n",
            "voice_mic_id={}\n",
            "voice_other_ime_enabled={}\n",
            "voice_cloud_base_url={}\n",
            "voice_cloud_model={}\n",
            "voice_cloud_fallback_local={}\n",
            "voice_trigger_mode={}\n",
            "voice_ai_polish={}\n",
            "voice_ai_style={}\n",
            "voice_ai_base_url={}\n",
            "voice_ai_model={}\n",
            "voice_ai_custom_prompt={}\n",
            "voice_translate_target={}\n",
            "voice_lookup_enabled={}\n",
            "voice_lookup_target={}\n",
            "voice_selection_rewrite={}\n",
            "check_updates_on_open={}\n",
            "show_toolbar={}\n",
            "toolbar_x={}\n",
            "toolbar_y={}\n",
        ),
        b(p.traditional_mode),
        b(p.auto_space),
        p.page_size,
        b(p.auto_pair_punctuation),
        b(p.slash_to_dunhao),
        b(p.auto_number_punct),
        b(p.corner_quotes),
        b(p.quick_select_semicolon),
        b(p.page_key_minus_eq),
        b(p.page_key_brackets),
        b(p.page_key_comma_period),
        b(p.vertical_candidates),
        b(p.show_pinyin_row),
        b(p.app_aware_mode),
        b(p.game_mode_guard),
        b(p.deferred_mode),
        p.deferred_trigger_key.as_key(),
        b(p.enable_en_gloss),
        b(p.enable_emoji_hint),
        b(p.enable_kaomoji_hint),
        b(p.enable_datetime_shortcut),
        b(p.enable_offline_translate),
        b(p.enable_v_mode),
        b(p.enable_u_mode),
        b(p.enable_smart_format),
        b(p.enable_mixed_english),
        b(p.enable_backspace_revert),
        b(p.enable_auto_adapt),
        b(p.enable_local_learning),
        b(p.enable_neural_rerank),
        b(p.show_correction_pinyin),
        p.accent_theme,
        p.theme_mode,
        p.candidate_font_size,
        p.candidate_material,
        p.candidate_motion,
        p.panel_backdrop,
        p.panel_default_tab,
        b(p.panel_auto_focus_search),
        p.panel_emoji_skin,
        p.panel_hotkey,
        p.clipboard_hotkey,
        b(p.clipboard_history_enabled),
        p.typo_level.as_key(),
        p.shuangpin.as_key(),
        b(p.wubi_pinyin_mix),
        b(p.wubi_auto_commit_unique),
        b(p.fuzzy_enabled),
        b(p.fuzzy.z_zh),
        b(p.fuzzy.c_ch),
        b(p.fuzzy.s_sh),
        b(p.fuzzy.k_g),
        b(p.fuzzy.l_n),
        b(p.fuzzy.f_h),
        b(p.fuzzy.r_l),
        b(p.fuzzy.an_ang),
        b(p.fuzzy.en_eng),
        b(p.fuzzy.in_ing),
        b(p.fuzzy.an_ai),
        b(p.fuzzy.eng_ong),
        b(p.fuzzy.ian_iang),
        b(p.fuzzy.on_ong),
        b(p.fuzzy.uan_uang),
        b(p.fuzzy.un_ong),
        b(p.fuzzy.un_iong),
        b(p.fuzzy.hui_fei),
        b(p.fuzzy.huang_wang),
        b(p.voice_enabled),
        p.voice_engine,
        p.voice_local_model,
        p.voice_language,
        b(p.voice_punctuate),
        b(p.voice_live_preview),
        b(p.voice_floating_bar),
        p.voice_bar_mode,
        b(p.voice_quick_phrases),
        p.voice_mic_id.replace(['\r', '\n'], ""),
        b(p.voice_other_ime_enabled),
        p.voice_cloud_base_url.replace(['\r', '\n'], ""),
        p.voice_cloud_model.replace(['\r', '\n'], ""),
        b(p.voice_cloud_fallback_local),
        p.voice_trigger_mode,
        b(p.voice_ai_polish),
        p.voice_ai_style,
        p.voice_ai_base_url.replace(['\r', '\n'], ""),
        p.voice_ai_model.replace(['\r', '\n'], ""),
        p.voice_ai_custom_prompt.replace('\r', "").replace('\n', "\\n"),
        p.voice_translate_target.replace(['\r', '\n'], ""),
        b(p.voice_lookup_enabled),
        p.voice_lookup_target.replace(['\r', '\n'], ""),
        b(p.voice_selection_rewrite),
        b(p.auto_update),
        b(p.show_toolbar),
        p.toolbar_x.map(|v| v.to_string()).unwrap_or_default(),
        p.toolbar_y.map(|v| v.to_string()).unwrap_or_default(),
    );
    backup_file::write_atomic(path, body.as_bytes())
}

pub(crate) fn load_clipboard_pins(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn save_clipboard_pins(path: &Path, pins: &[String]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(pins) {
        let _ = std::fs::write(path, json);
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct ClipboardMeta {
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub item_categories: FxHashMap<String, String>,
    /// 剪贴板来源应用友好名（纯本地展示，不上传）
    #[serde(default)]
    pub item_sources: FxHashMap<String, String>,
    /// 剪贴板捕获时间戳（Unix 秒）
    #[serde(default)]
    pub item_timestamps: FxHashMap<String, u64>,
}


pub(crate) fn load_clipboard_meta(path: &Path) -> ClipboardMeta {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<ClipboardMeta>(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn save_clipboard_meta(path: &Path, meta: &ClipboardMeta) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(meta) {
        let _ = std::fs::write(path, json);
    }
}
