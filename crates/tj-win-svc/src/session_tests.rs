use super::*;

#[test]
fn candidate_motion_defaults_on_and_respects_saved_off() {
    let path = std::env::temp_dir().join(format!("tj-motion-{}.ini", std::process::id()));
    std::fs::write(&path, "shuangpin=xiaohe\n").unwrap();
    let mut prefs = load_prefs(&path);
    assert_eq!(prefs.candidate_motion, "on");
    let mut anim = PopupAnimState::new();
    anim.show(&prefs.candidate_motion);
    assert!(anim.needs_tick(&prefs.candidate_motion));
    let initial = anim.reveal_t;
    assert!(anim.step(&prefs.candidate_motion));
    assert!(anim.reveal_t > initial);
    let after_step = anim.reveal_t;
    anim.show(&prefs.candidate_motion);
    assert_eq!(anim.reveal_t, after_step);
    for _ in 0..64 {
        anim.step(&prefs.candidate_motion);
    }
    assert!(!anim.needs_tick(&prefs.candidate_motion));

    let first = RECT { left: 4, top: 4, right: 68, bottom: 36 };
    let next = RECT { left: 72, top: 4, right: 126, bottom: 36 };
    anim.sync_pill(first, false, 0, &prefs.candidate_motion);
    anim.sync_pill(next, false, 0, &prefs.candidate_motion);
    assert!(anim.needs_tick(&prefs.candidate_motion));
    anim.step(&prefs.candidate_motion);
    assert!(anim.pill_x > 4.0 && anim.pill_x < 72.0);

    prefs.candidate_motion = "off".into();
    save_prefs(&path, &prefs);
    let saved = load_prefs(&path);
    std::fs::remove_file(path).unwrap();
    assert_eq!(saved.candidate_motion, "off");
    anim.reset_hidden();
    anim.show(&saved.candidate_motion);
    assert_eq!(anim.reveal_t, 1.0);
    assert!(!anim.needs_tick(&saved.candidate_motion));
    anim.sync_pill(first, false, 0, &saved.candidate_motion);
    assert_eq!(anim.sync_pill(next, false, 0, &saved.candidate_motion).0, 72.0);
}

#[test]
fn reveal_keeps_light_and_dark_backgrounds_stable() {
    for surface in [0xfffc_fcff, 0xff20_2024] {
        let mut pixels = [surface, 0x0080_8080];
        unsafe { finish_opaque_frame(pixels.as_mut_ptr(), 2, 1, Some((surface, 0.14))) }
        assert_eq!(pixels[0], surface);
        assert_eq!(pixels[1] >> 24, 255);
        let value = pixels[1] & 255;
        assert!(value > 128.min(surface & 255) && value < 128.max(surface & 255));
        pixels[1] = 0x0080_8080;
        unsafe { finish_opaque_frame(pixels.as_mut_ptr(), 2, 1, Some((surface, 1.0))) }
        assert_eq!(pixels[1], 0xff80_8080);
    }
}

#[test]
fn fresh_windows_profile_prioritizes_typing_and_optional_features_stay_off() {
    let p = UserPrefs::default();
    assert_eq!(p.shuangpin.as_key(), "full");
    assert_eq!(p.typo_level.as_key(), "standard");
    assert!(p.auto_pair_punctuation && p.auto_number_punct && p.app_aware_mode);
    assert!(p.enable_mixed_english && p.enable_auto_adapt && p.enable_neural_rerank);
    assert!(p.enable_backspace_revert && p.game_mode_guard && p.enable_smart_format);
    assert!(!p.enable_local_learning && !p.deferred_mode && !p.fuzzy_enabled);
    assert!(p.enable_emoji_hint && p.enable_kaomoji_hint);
    assert!(!p.enable_datetime_shortcut && !p.enable_offline_translate);
    assert!(!p.show_toolbar && p.auto_update && !p.clipboard_history_enabled);
    assert!(p.auto_space && !p.show_correction_pinyin);
    assert!(!p.voice_enabled && !p.voice_other_ime_enabled && !p.voice_quick_phrases);
    assert!(!p.voice_ai_polish && !p.voice_lookup_enabled && !p.voice_selection_rewrite);
    assert_eq!(p.voice_engine, "local");
}

#[test]
fn install_seeds_and_legacy_prefs_keep_their_explicit_choices() {
    let path = std::env::temp_dir().join(format!("tj-prefs-policy-{}.ini", std::process::id()));
    std::fs::write(&path, "shuangpin=xiaohe\nvoice_enabled=true\n").unwrap();
    let p = load_prefs(&path);
    assert_eq!(p.shuangpin.as_key(), "xiaohe");
    assert!(p.voice_enabled && !p.voice_other_ime_enabled && !p.clipboard_history_enabled);
    save_prefs(&path, &p);
    assert!(!load_prefs(&path).clipboard_history_enabled);
    std::fs::write(&path, concat!(
        "clipboard_hotkey=Alt+W\nvoice_enabled=true\nvoice_other_ime_enabled=true\n",
        "enable_emoji_hint=true\nenable_offline_translate=true\nshow_toolbar=true\n",
    )).unwrap();
    let mut p = load_prefs(&path);
    assert!(p.clipboard_history_enabled && p.voice_enabled && p.voice_other_ime_enabled);
    assert!(p.enable_emoji_hint && p.enable_offline_translate && p.show_toolbar);
    p.clipboard_history_enabled = false;
    save_prefs(&path, &p);
    let next = load_prefs(&path);
    assert!(!next.clipboard_history_enabled && next.voice_other_ime_enabled && next.show_toolbar);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn personal_learning_opt_in_and_selection_snapshot() {
    let path = std::env::temp_dir().join(format!("tj-test-personal-prefs-{}.ini", std::process::id()));
    assert!(!UserPrefs::default().enable_local_learning);
    let mut prefs = UserPrefs::default();
    prefs.enable_local_learning = true;
    save_prefs(&path, &prefs);
    assert!(load_prefs(&path).enable_local_learning);
    std::fs::remove_file(path).unwrap();
    let Some(core) = test_core() else { return };
    let mut session = InputSession::new(
        core.dict.clone(), core.lm.clone(), UserDb::in_memory(), EngineConfig::default(),
    );
    for c in "gongshi".chars() {
        session.handle_char(c, false);
    }
    assert!(session.selection_event(0).is_none());
    session.handle_escape();
    session.set_context_before("数学");
    session.set_local_ranker(None, 9);
    for c in "gongshi".chars() {
        session.handle_char(c, false);
    }
    let e = session.selection_event(0).expect("first page snapshot");
    assert!(!e.slow && e.valid());
    let before = session.candidates()[0].text.clone();
    let scores = if let Some(dir) = std::env::var_os("TJ_NNLM_TEST_DIR") {
        let nnlm = NnlmModel::open_dir(dir, 1).unwrap();
        let names: Vec<_> = session.candidates().iter().map(|c| c.text.as_str()).collect();
        let scores: Vec<_> = nnlm.score_candidates("数学", &names).unwrap()
            .into_iter().map(|s| s.is_valid().then_some(s.norm_score)).collect();
        assert!(scores.iter().any(Option::is_some));
        scores
    } else {
        vec![Some(-1.); session.candidates().len()]
    };
    session.apply_nnlm_fusion(&scores, tj_filter::nnlm_fusion::NnlmFusionPolicy::default());
    assert_eq!(session.candidates()[0].text, before);
    let slow = session.selection_event(0).expect("second pass snapshot");
    assert!(slow.slow && !slow.rows[0].movable);
    assert_eq!(slow.initial.as_ref().unwrap().gold, 0);
    session.set_highlighted(1);
    assert!(session.slow_candidates(9).is_empty());
    session.set_highlighted(0);
    assert!(matches!(session.select_candidate(0), KeyOutcome::Commit(_)));
    assert!(session.selection_event(0).is_none());
}

// 使用内存词库和独立会话，不连接已安装的服务或写入用户偏好。
pub(super) fn test_core() -> Option<Arc<ServiceCore>> {
    let data = std::env::var_os("TJ_DATA_DIR").map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data"));
    let dict = data.join("tongjia.tjdict");
    let lm = data.join("wanxiang-lts-zh-hans.gram");
    if !dict.exists() || !lm.exists() {
        assert!(std::env::var_os("TJ_DATA_DIR").is_none(), "missing test dictionary or LTS model");
        return None;
    }
    Some(Arc::new(ServiceCore {
        dict: Arc::new(TjDict::open(&dict, false).unwrap()),
        lm: Arc::new(GramLm::open(&lm).unwrap()),
        models: RwLock::new(TypingModels {
            lm_dir: data.clone(),
            wubi_dir: data.join("wubi"),
            ..Default::default()
        }),
        lm_name: String::new(),
        lm_size_mb: 0.0,
        userdb: Arc::new(RwLock::new(UserDb::in_memory())),
        userdb_dirty_gen: AtomicU64::new(0),
        last_userdb_domain: AtomicU8::new(u8::MAX),
        clip_tx: OnceLock::new(),
        slow_reranker: OnceLock::new(),
        translate_worker: OnceLock::new(),
        translate_last_lang: Mutex::new(String::new()),
        learning: learning::Learning::default(),
        prefs_path: PathBuf::new(),
        app_modes_path: PathBuf::new(),
        snippets_path: PathBuf::new(),
        clipboard_pins_path: PathBuf::new(),
        clipboard_meta_path: PathBuf::new(),
        clipboard_images_dir: PathBuf::new(),
        typing_stats: typing_stats::TypingStatsStore::load(None),
        ai_usage: ai_usage::AiUsageStore::load(None),
        fg_tracker: Mutex::default(),
        traditional_mode: AtomicBool::new(false),
        auto_space: AtomicBool::new(false),
        auto_pair_punctuation: AtomicBool::new(true),
        app_aware_mode: AtomicBool::new(true),
        shared_chinese_mode: AtomicBool::new(true),
        game_mode_guard: AtomicBool::new(false),
        deferred_mode: AtomicBool::new(false),
        deferred_trigger_key: AtomicU8::new(0),
        page_size: AtomicUsize::new(DEFAULT_PAGE_SIZE),
        prefs: RwLock::default(),
        app_modes: Mutex::default(),
        config: EngineConfig::default(),
        clipboard_pins: Mutex::default(),
        clipboard_history: Mutex::default(),
        clipboard_meta: Mutex::default(),
        snippets: Mutex::default(),
        sessions: Mutex::default(),
        session_owners: Mutex::default(),
        display: Mutex::default(),
    }))
}

#[test]
fn fuzzy_master_switch_applies_to_new_and_existing_sessions() {
    let Some(core) = test_core() else { return };
    let mut sessions = core.sessions.lock().unwrap();
    for enabled in [false, true, false] {
        {
            let mut prefs = core.prefs.write().unwrap();
            prefs.fuzzy_enabled = enabled;
            prefs.fuzzy.z_zh = true;
        }
        let slot = core.get_or_create_session(&mut sessions, 1);
        assert_eq!(slot.session.config.fuzzy.z_zh, enabled);
        assert!(core.snapshot_prefs().fuzzy.z_zh);
    }
}

#[test]
fn repeated_syllable_updates_the_visible_prefix_before_space() {
    let Some(core) = test_core() else { return };
    for (id, raw) in ["yibanban", "yi'banban", "yi'ban'ban"].iter().enumerate() {
        let key = |ch| core.handle_request(IpcRequest::HandleChar {
            session_id: 730 + id as u64, ch, shift_held: false, caret: None, host_hwnd: 0,
        });
        let mut typed = String::new();
        for ch in raw.chars() {
            typed.push(ch);
            let reply = key(ch);
            let display = core.display.lock().unwrap();
            let snap = display.snapshot.as_ref().unwrap();
            assert_eq!(snap.raw_active_input, typed);
            assert_eq!(snap.preedit_display, reply.preedit);
            if typed == *raw {
                assert_eq!(snap.candidates[display.selected_index].text, "一般般", "{raw}");
            }
        }
        assert_eq!(key(' ').commit_text.as_deref(), Some("一般般"), "{raw}");
    }
}

#[test]
fn hot_typo_settings_recompute_the_visible_query_and_match_preview() {
    let Some(core) = test_core() else { return };
    let raw = "taochoule";
    for ch in raw.chars() {
        core.handle_request(IpcRequest::HandleChar {
            session_id: 71, ch, shift_held: false, caret: None, host_hwnd: 0,
        });
    }
    for level in [TypoLevel::Off, TypoLevel::Standard] {
        let mut prefs = core.snapshot_prefs();
        prefs.enable_neural_rerank = false;
        prefs.typo_level = level;
        core.apply_prefs(prefs);
        let preview = core.preview_query(raw, &core.snapshot_prefs());
        let display = core.display.lock().unwrap();
        let visible = display.snapshot.as_ref().unwrap();
        assert_eq!(display.active_session_id, 71);
        assert_eq!(visible.raw_active_input, raw);
        let words = |items: &[tj_core::Candidate]| items.iter().take(6)
            .map(|c| c.text.clone()).collect::<Vec<_>>();
        assert_eq!(words(&visible.candidates), words(&preview));
        assert_eq!(preview.iter().any(|c| c.text == "太丑了"), level != TypoLevel::Off);
    }
}

#[test]
fn switching_back_to_pinyin_releases_wubi_in_existing_sessions() {
    let Some(core) = test_core() else { return };
    if !core.wubi_info().0 {
        return;
    }
    let mut sessions = core.sessions.lock().unwrap();
    let session = &mut core.get_or_create_session(&mut sessions, 1).session;
    let mut models = core.models.write().unwrap();
    assert!(models.wubi.is_none());
    let mut prefs = UserPrefs {
        shuangpin: ShuangpinScheme::Wubi86,
        enable_neural_rerank: false,
        ..Default::default()
    };
    models.configure(&prefs);
    models.attach(session);
    let tables = Arc::downgrade(models.wubi.as_ref().unwrap());
    prefs.shuangpin = ShuangpinScheme::Full;
    models.configure(&prefs);
    assert!(tables.upgrade().is_some());
    models.attach(session);
    assert!(tables.upgrade().is_none());
}

#[test]
fn returning_to_chat_restores_its_learning_domain() {
    let Some(core) = test_core() else { return };
    let mut sessions = core.sessions.lock().unwrap();
    for (id, exe, expected) in [
        (1, "weixin.exe", tj_core::AppDomain::Chat),
        (2, "code.exe", tj_core::AppDomain::Code),
        (1, "weixin.exe", tj_core::AppDomain::Chat),
    ] {
        let slot = if sessions.contains_key(&id) {
            sessions.get_mut(&id).unwrap()
        } else {
            core.get_or_create_session(&mut sessions, id)
        };
        core.sync_session_app(slot, exe.to_owned());
        assert_eq!(core.userdb.read().unwrap().active_domain(), expected);
    }
}

#[test]
fn compact_quality_page_matches_display_and_selection() {
    let Some(core) = test_core() else { return };
    for (session_id, vertical) in [(431, false), (432, true)] {
        {
            let mut prefs = core.prefs.write().unwrap();
            prefs.vertical_candidates = vertical;
            prefs.page_key_minus_eq = true;
        }
        let send = |ch| core.handle_request(IpcRequest::HandleChar {
            session_id, ch, shift_held: false, caret: None, host_hwnd: 0,
        });
        for ch in "doubaosrf".chars() {
            send(ch);
        }
        let (size, next) = {
            let display = core.display.lock().unwrap();
            let candidates = &display.snapshot.as_ref().unwrap().candidates;
            assert_eq!(candidates[0].text, "豆包输入法");
            assert!((1..=3).contains(&display.page_size));
            (display.page_size, candidates[display.page_size].text.clone())
        };
        let hidden = char::from_digit((size + 1) as u32, 10).unwrap();
        assert!(send(hidden).commit_text.is_none());
        {
            let slots = core.sessions.lock().unwrap();
            let snap = slots[&session_id].session.snapshot();
            assert!(snap.confirmed_prefix.is_empty());
            assert_eq!(snap.raw_active_input, "doubaosrf");
        }
        send('=');
        assert_eq!(core.sessions.lock().unwrap()[&session_id].selected_index, size);
        send('1');
        let slots = core.sessions.lock().unwrap();
        assert_eq!(slots[&session_id].session.snapshot().confirmed_prefix, next);
    }
}

#[test]
fn tab_without_continuation_expands_and_esc_keeps_input() {
    let Some(core) = test_core() else { return };
    let sid = 811;
    let special = |action| core.handle_request(IpcRequest::HandleSpecial {
        session_id: sid, action, caret: None, host_hwnd: 0,
    });
    core.handle_request(IpcRequest::HandleChar {
        session_id: sid, ch: 'z', shift_held: false, caret: None, host_hwnd: 0,
    });
    let preview = special(SpecialAction::TabToggleExpand);
    assert!(preview.is_composing && preview.commit_text.is_none());
    assert!(core.sessions.lock().unwrap()[&sid].view == PopupView::ExpandedList);
    let exit = special(SpecialAction::Escape);
    assert!(exit.is_composing);
    assert!(core.sessions.lock().unwrap()[&sid].view == PopupView::Compact);
}

#[test]
fn cursor_continuation_works_without_highlighted_candidate_or_recent_commit() {
    let Some(core) = test_core() else { return };
    let sid = 812u64;
    let at_cursor = |text: &str, force_in_code: bool, probe: bool| {
        core.handle_request(IpcRequest::ContinueAfterCommit {
            session_id: sid,
            text: text.to_owned(),
            typed_before: None,
            at_cursor: true,
            force_in_code,
            probe,
            caret: None,
            host_hwnd: 0,
        })
    };
    // 即使从未在该会话里打过字，只要光标在非代码编辑器的已有中文句尾，也能触发续词/标点预览
    let _ = at_cursor("今天下午一起喝咖啡吧", true, true);
    core.sessions
        .lock()
        .unwrap()
        .get_mut(&sid)
        .unwrap()
        .session
        .set_app_domain(tj_core::AppDomain::Chat);
    let probe = at_cursor("今天下午一起喝咖啡吧", false, true);
    assert_eq!(probe.kind, OutcomeKind::Consumed);
    let open = at_cursor("今天下午一起喝咖啡吧", false, false);
    assert!(open.is_composing);
    assert_eq!(open.replace_expected.as_deref(), Some(""));
    let cands: Vec<String> = core.sessions.lock().unwrap()[&sid]
        .session
        .candidates()
        .iter()
        .map(|c| c.text.clone())
        .collect();
    assert!(cands.iter().any(|w| w == "，我请客"), "{cands:?}");
    assert!(cands.iter().any(|w| w == "？" || w == "~"), "{cands:?}");
    let first = cands[0].clone();
    let committed = core.handle_request(IpcRequest::HandleChar {
        session_id: sid,
        ch: ' ',
        shift_held: false,
        caret: None,
        host_hwnd: 0,
    });
    assert_eq!(committed.commit_text.as_deref(), Some(first.as_str()));
    assert_eq!(committed.replace_expected.as_deref(), Some(""));

    // 代码编辑器下裸 Tab 不抢缩进，但显式 Alt+/（force_in_code=true）仍可触发
    core.sessions.lock().unwrap().get_mut(&sid).unwrap().session.set_app_domain(tj_core::AppDomain::Code);
    assert_eq!(at_cursor("今天下午一起喝咖啡吧", false, true).kind, OutcomeKind::PassThrough);
    assert_eq!(at_cursor("今天下午一起喝咖啡吧", true, true).kind, OutcomeKind::Consumed);
}

#[test]
fn tab_continuation_preserves_composition_and_checks_previous_commit() {
    let Some(core) = test_core() else { return };
    let sid = 809u64;
    let key = |ch| core.handle_request(IpcRequest::HandleChar {
        session_id: sid, ch, shift_held: false, caret: None, host_hwnd: 0,
    });
    let special = |action| core.handle_request(IpcRequest::HandleSpecial {
        session_id: sid, action, caret: None, host_hwnd: 0,
    });
    let after = |text: &str, probe| core.handle_request(IpcRequest::ContinueAfterCommit {
        session_id: sid,
        text: text.to_owned(),
        typed_before: None,
        at_cursor: false,
        force_in_code: false,
        probe,
        caret: None,
        host_hwnd: 0,
    });
    let words = || core.sessions.lock().unwrap()[&sid].session.candidates()
        .iter().map(|c| c.text.clone()).collect::<Vec<_>>();
    let ctx = || core.sessions.lock().unwrap()[&sid].session.context_before().to_owned();
    assert_eq!(special(SpecialAction::TabToggleExpand).kind, OutcomeKind::PassThrough);
    for ch in "jintian".chars() { key(ch); }
    let original = words();
    let preview = special(SpecialAction::TabToggleExpand);
    assert_eq!(preview.preedit, "今天");
    assert!(core.sessions.lock().unwrap()[&sid].view == PopupView::ExpandedList);
    let count = words().len();
    special(SpecialAction::TabToggleExpand);
    assert_eq!(core.sessions.lock().unwrap()[&sid].selected_index, 1 % count);
    special(SpecialAction::GridPrevOrCollapse);
    assert_eq!(core.sessions.lock().unwrap()[&sid].selected_index, 0);
    assert!(preview.is_composing && preview.commit_text.is_none());
    assert!(words().iter().any(|w| w == "下午"), "{:?}", words());
    assert!(special(SpecialAction::Escape).is_composing);
    assert_eq!(words(), original);
    special(SpecialAction::TabToggleExpand);
    special(SpecialAction::Backspace);
    assert_eq!(words(), original);
    special(SpecialAction::TabToggleExpand);
    let pos = words().iter().position(|w| w=="下午").unwrap();
    let chosen = key((b'1' + pos as u8) as char);
    assert_eq!(chosen.commit_text.as_deref(), Some("今天下午"));
    assert_eq!(ctx(), "今天下午");
    // 让测试独立于当前前台窗口，编辑器里的空闲 Tab 由宿主处理。
    core.sessions.lock().unwrap().get_mut(&sid).unwrap().session.set_app_domain(tj_core::AppDomain::Code);
    assert_eq!(after("今天下午", true).kind, OutcomeKind::PassThrough);
    core.sessions.lock().unwrap().get_mut(&sid).unwrap().session.set_app_domain(tj_core::AppDomain::Chat);
    assert_eq!(after("昨天", true).kind, OutcomeKind::PassThrough);
    assert_eq!(after("今天下午", true).kind, OutcomeKind::Consumed);
    assert!(!core.sessions.lock().unwrap()[&sid].session.is_composing());
    for written in [false, true] {
        // ConfirmReselect 之后服务会按前台应用重新同步领域。
        core.sessions.lock().unwrap().get_mut(&sid).unwrap().session.set_app_domain(tj_core::AppDomain::Chat);
        let preview = after("今天下午", false);
        assert!(words().iter().any(|s| s == "一起"));
        assert!(!words().iter().any(|s| s == "好"));
        assert_eq!(preview.replace_expected.as_deref(), Some("今天下午"));
        let suffix = words()[0].clone();
        let committed = key(' ');
        let full = format!("今天下午{suffix}");
        assert_eq!(committed.commit_text.as_ref(), Some(&full));
        assert_eq!(committed.replace_expected.as_deref(), Some("今天下午"));
        assert_eq!(ctx(), "今天下午");
        special(SpecialAction::ConfirmReselect { written });
        assert_eq!(ctx(), if written { full } else { "今天下午".to_owned() });
    }
}

#[test]
fn reselect_keyboard_and_mouse_only_learn_confirmed_replacements() {
    let Some(core) = test_core() else { return };
    for sid in [781u64, 782, 783] {
        let key = |ch| core.handle_request(IpcRequest::HandleChar {
            session_id: sid, ch, shift_held: false, caret: None, host_hwnd: 0,
        });
        let special = |action| core.handle_request(IpcRequest::HandleSpecial {
            session_id: sid, action, caret: None, host_hwnd: 0,
        });
        let context = || core.sessions.lock().unwrap()[&sid].session.context_before().to_string();
        for ch in "shijie".chars() { key(ch); }
        let first = key(' ').commit_text.unwrap();
        assert_eq!(context(), first);
        let preview = special(SpecialAction::Reselect { deferred: false });
        assert_eq!(preview.replace_expected.as_ref(), Some(&first));
        assert!(preview.is_composing && preview.candidate_count >= 2);
        assert_eq!(context(), first);
        if sid == 781 {
            assert!(!special(SpecialAction::Escape).is_composing);
            assert_eq!(context(), first);
            continue;
        }
        let pick = if sid == 782 {
            key('2')
        } else {
            core.on_ui_click_target(HitTarget::Candidate {
                cand_index: 1, word: String::new(), clean_pinyin: "shijie".into(),
            });
            core.handle_request(IpcRequest::PollPendingCommit { session_id: sid })
        };
        assert_eq!(pick.replace_expected.as_ref(), Some(&first));
        let chosen = pick.commit_text.unwrap();
        assert_ne!(chosen, first);
        assert_eq!(context(), first);
        special(SpecialAction::ConfirmReselect { written: sid == 783 });
        assert_eq!(context(), if sid == 783 { chosen } else { first });
        special(SpecialAction::DocumentFocus { in_game: false });
        assert!(!special(SpecialAction::Reselect { deferred: false }).is_composing);
    }
}

#[test]
fn delayed_game_blur_keeps_the_new_windows_candidates() {
    let Some(core) = test_core() else { return };
    let old = (1u64 << 32) | 1;
    let new = (2u64 << 32) | 1;
    let set_ui = |ui_less| {
        core.handle_request(IpcRequest::SetUiLess {
            session_id: old,
            ui_less,
        })
    };
    let type_n = |session_id| {
        core.handle_request(IpcRequest::HandleChar {
            session_id,
            ch: 'n',
            shift_held: false,
            caret: None,
            host_hwnd: 0,
        })
    };
    let blur = |session_id, host_hwnd| {
        core.handle_request(IpcRequest::HandleSpecial {
            session_id,
            action: SpecialAction::FocusLost,
            caret: None,
            host_hwnd,
        })
    };
    set_ui(true);
    assert!(!type_n(old).candidates.is_empty());
    assert!(type_n(new).is_composing);
    let check_new = || {
        let display = core.display.lock().unwrap();
        assert_eq!(display.active_session_id, new);
        assert!(display.visible);
    };
    check_new();
    set_ui(false);
    check_new();
    blur(old, 1);
    check_new();
    blur(old, 0);
    check_new();
    assert!(!core.sessions.lock().unwrap().contains_key(&old));
    blur(new, 1);
    assert!(!core.display.lock().unwrap().visible);
    assert_eq!(core.display.lock().unwrap().active_session_id, 0);
    assert!(core.sessions.lock().unwrap().contains_key(&new));
}

#[test]
fn pipe_session_ownership_and_sandbox_isolation_enforced() {
    let Some(core) = test_core() else { return };
    let pid_a = 4100u32;
    let pid_b = 4200u32;
    let sid_a = (u64::from(pid_a) << 32) | 1;
    let client_a = PipeClientIdentity {
        pid: pid_a,
        is_sandboxed: false,
    };
    let client_b = PipeClientIdentity {
        pid: pid_b,
        is_sandboxed: false,
    };
    let sandbox_a = PipeClientIdentity {
        pid: pid_a,
        is_sandboxed: true,
    };

    // 1. 合法客户端 A 输入拼音正常组词
    let ok = core.handle_request_from_client(
        IpcRequest::HandleChar {
            session_id: sid_a,
            ch: 'n',
            shift_held: false,
            caret: None,
            host_hwnd: 1,
        },
        Some(client_a),
    );
    assert_eq!(ok.kind, OutcomeKind::Consumed);
    assert!(ok.is_composing);
    assert_eq!(ok.preedit, "n");

    // 2. 进程 B 伪造进程 A 的 session_id 读取或清空组词，必须被拒绝且不泄露 preedit
    let spoof_poll = core.handle_request_from_client(
        IpcRequest::PollPendingCommit { session_id: sid_a },
        Some(client_b),
    );
    assert_eq!(spoof_poll.kind, OutcomeKind::PassThrough);
    assert!(spoof_poll.preedit.is_empty());
    assert!(!spoof_poll.is_composing);

    let spoof_esc = core.handle_request_from_client(
        IpcRequest::HandleSpecial {
            session_id: sid_a,
            action: SpecialAction::Escape,
            caret: None,
            host_hwnd: 0,
        },
        Some(client_b),
    );
    assert_eq!(spoof_esc.kind, OutcomeKind::PassThrough);

    // 进程 A 原会话丝毫未受影响
    let still_a = core.handle_request_from_client(
        IpcRequest::HandleChar {
            session_id: sid_a,
            ch: 'i',
            shift_held: false,
            caret: None,
            host_hwnd: 1,
        },
        Some(client_a),
    );
    assert_eq!(still_a.kind, OutcomeKind::Consumed);
    assert_eq!(still_a.preedit, "ni");

    // 3. 沙箱进程（如 AppContainer 浏览器）禁止调用 Shutdown / SettingsRpc，但允许 Ping 与自身会话打字
    let denied_rpc = core.handle_request_from_client(
        IpcRequest::SettingsRpc {
            action: "get_prefs".to_string(),
            payload: String::new(),
        },
        Some(sandbox_a),
    );
    assert_eq!(denied_rpc.kind, OutcomeKind::PassThrough);
    assert!(denied_rpc.rpc_json.is_none());

    let denied_shutdown = core.handle_request_from_client(IpcRequest::Shutdown, Some(sandbox_a));
    assert_eq!(denied_shutdown.kind, OutcomeKind::PassThrough);

    let allowed_ping = core.handle_request_from_client(IpcRequest::Ping, Some(sandbox_a));
    assert_eq!(allowed_ping.kind, OutcomeKind::Pong);
}

#[test]
fn shortcuts_stay_second_and_space_commits_text_after_reranking() {
    let Some(core) = test_core() else { return };
    // 未启用时，常用简拼不应被日期、时间菜单占位。
    for ch in "sj".chars() {
        core.handle_request(IpcRequest::HandleChar {
            session_id: 99, ch, shift_held: false, caret: None, host_hwnd: 0,
        });
    }
    {
        let sessions = core.sessions.lock().unwrap();
        let list = sessions[&99].session.candidates();
        assert!(!list.is_empty());
        assert!(list.iter().all(|c| tj_filter::vmode::parse_action_tag(c.comment.as_deref()).is_none()));
    }
    core.prefs.write().unwrap().enable_datetime_shortcut = true;
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let model = NeuralReranker::try_open_from_data_dir(&data, 2)
        .map(|m| Arc::new(m.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded())));
    let inputs = [
        "rq", "riqi", "date", "jintian", "mingtian", "zuotian", "houtian", "qiantian",
        "sj", "sjian", "shijian", "time", "xq", "xingqi", "zhouji", "week", "fuhao",
        "biaoqing", "emoji", "yanwenzi", "jqb", "jianqieban", "cyy", "changyongyu",
    ];
    core.models.write().unwrap().neural = model;
    let mut failures = Vec::new();
    for (i, (input, context)) in inputs.iter().map(|&s| (s, "")).chain([
        ("sj", "没有足够的"), ("shijian", "请确认会议开始的"),
    ]).enumerate() {
        let session_id = 100 + i as u64;
        core.handle_request(IpcRequest::SetContextBefore { session_id, context: context.into() });
        let key = |ch| core.handle_request(IpcRequest::HandleChar {
            session_id, ch, shift_held: false, caret: None, host_hwnd: 0,
        });
        for ch in input.chars() {
            key(ch);
        }
        let (word, menu) = {
            let map = core.sessions.lock().unwrap();
            let list = map[&session_id].session.candidates();
            let index = list.iter().position(|c| {
                tj_filter::vmode::parse_action_tag(c.comment.as_deref()).is_some()
            });
            (list[0].text.clone(), index)
        };
        let resp = key(' ');
        if menu != Some(1) || resp.commit_text.as_ref() != Some(&word) {
            failures.push((input, context, word, menu, resp.commit_text));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");

    // 键盘显式选择第二项仍可进入时间菜单，且没有先写入同名文字。
    let key = |ch| core.handle_request(IpcRequest::HandleChar {
        session_id: 200, ch, shift_held: false, caret: None, host_hwnd: 0,
    });
    key('s');
    key('j');
    assert!(key('2').commit_text.is_none());
    assert!(matches!(core.sessions.lock().unwrap()[&200].view, PopupView::QuickMenu));
}

#[test]
fn pair_panel_inputs_match_both_symbol_lists_and_leave_literal_text_alone() {
    let html = include_str!("../../tj-settings/ui/input_panel.html");
    let punct = symbols::SYMBOL_CATEGORIES.iter().find(|cat| cat.name == "标点").unwrap();
    for &pair in tj_ipc::SYMBOL_PAIRS {
        assert!(punct.items.contains(&pair), "{pair}");
        assert!(html.contains(&format!("['{pair}',")), "{pair}");
        assert_eq!(pair.encode_utf16().count(), 2);
        let inputs = panel_text_inputs(pair, true);
        assert_eq!(inputs.len(), 6);
        let keys: Vec<_> = inputs.iter().map(|input| unsafe { input.Anonymous.ki }).collect();
        assert_eq!(keys[0].wScan, pair.encode_utf16().next().unwrap());
        assert_eq!(keys[2].wScan, pair.encode_utf16().last().unwrap());
        assert_eq!((keys[4].wVk, keys[5].wVk), (VK_LEFT, VK_LEFT));
        assert_eq!(keys[4].dwFlags, KEYEVENTF_EXTENDEDKEY);
        assert_eq!(keys[5].dwFlags, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP);
        assert_eq!(panel_text_inputs(pair, false).len(), 4);
    }
    for text in ["——", "……", "🙂", "（", "）", "【文字】"] {
        assert_eq!(panel_text_inputs(text, true).len(), text.encode_utf16().count() * 2);
    }
}

#[test]
fn pair_picker_keyboard_mouse_and_literal_commits() {
    let Some(core) = test_core() else { return };
    let sid = 77;
    let key = |ch| core.handle_request(IpcRequest::HandleChar {
        session_id: sid, ch, shift_held: false, caret: None, host_hwnd: 0,
    });
    let poll = || core.handle_request(IpcRequest::PollPendingCommit { session_id: sid });
    let punct = symbols::SYMBOL_CATEGORIES.iter().position(|cat| cat.name == "标点").unwrap();
    let show = || {
        let mut map = core.sessions.lock().unwrap();
        let slot = core.get_or_create_session(&mut map, sid);
        slot.view = PopupView::SymbolPicker;
        slot.switch_symbol_cat(punct);
        core.display.lock().unwrap().active_session_id = sid;
    };
    show();
    let r = key('3');
    assert_eq!(r.commit_text.as_deref(), Some("《》"));
    assert!(!r.literal_commit);
    show();
    core.on_ui_click_target(HitTarget::SymbolItem(1));
    let r = poll();
    assert_eq!(r.commit_text.as_deref(), Some("【】"));
    assert!(!r.literal_commit);
    core.snippets.lock().unwrap().push("【】".into());
    show();
    core.on_ui_click_target(HitTarget::SnippetItem(0));
    let r = poll();
    assert_eq!(r.commit_text.as_deref(), Some("【】"));
    assert!(r.literal_commit);
}

#[test]
fn picker_paging_keys_consume_at_bounds_without_leaking_chars() {
    let Some(core) = test_core() else { return };
    let sid = 8801u64;
    // 工具菜单向下一行再向右进入常用语（idx 3），数字键留给计算器。
    for ch in ['v', ' '] {
        let r = core.handle_request(IpcRequest::HandleChar {
            session_id: sid,
            ch,
            shift_held: false,
            caret: None,
            host_hwnd: 0,
        });
        assert_eq!(r.kind, OutcomeKind::Consumed);
        if ch == 'v' {
            for action in [SpecialAction::Down, SpecialAction::Right] {
                let nav = core.handle_request(IpcRequest::HandleSpecial {
                    session_id: sid,
                    action,
                    caret: None,
                    host_hwnd: 0,
                });
                assert_eq!(nav.kind, OutcomeKind::Consumed);
            }
        }
    }
    assert!(core.sessions.lock().unwrap()[&sid].view == PopupView::SnippetPicker);
    for ch in ['=', '-'] {
        let r = core.handle_request(IpcRequest::HandleChar {
            session_id: sid,
            ch,
            shift_held: false,
            caret: None,
            host_hwnd: 0,
        });
        assert_eq!(r.kind, OutcomeKind::Consumed);
        assert!(r.commit_text.is_none());
    }
}

#[test]
fn app_modes_persist_reload_and_filter_shell_processes() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "tj_app_modes_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let path = tmp_dir.join("app_modes.ini");
    let mut modes = FxHashMap::default();
    modes.insert("code.exe".to_string(), true);
    modes.insert("weixin.exe".to_string(), false);
    modes.insert("tj-win-ui.exe".to_string(), false);
    modes.insert("snipaste.exe".to_string(), false);
    save_app_modes(&path, &modes).unwrap();

    let loaded = load_app_modes(&path);
    assert_eq!(loaded.get("code.exe").copied(), Some(true));
    assert_eq!(loaded.get("weixin.exe").copied(), Some(false));
    assert!(!loaded.contains_key("tj-win-ui.exe"));
    assert!(!loaded.contains_key("snipaste.exe"));

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[ignore = "手动对比应用记忆开关的服务端耗时，使用 release 构建"]
fn app_mode_focus_timing() {
    let core = test_core().expect("需要运行版词典和语言模型");
    let exe = std::env::current_exe().unwrap().file_name().unwrap()
        .to_string_lossy().to_ascii_lowercase();
    for i in 0..33 {
        core.remember_app_mode(Some(&format!("app{i}.exe")), i % 2 == 0);
    }
    core.remember_app_mode(Some(&exe), false);
    let base = u64::from(std::process::id()) << 32;
    let mut samples = [Vec::new(), Vec::new()];
    for round in 0..=10 {
        for enabled in [round % 2 == 0, round % 2 != 0] {
            core.app_aware_mode.store(enabled, Ordering::Relaxed);
            let start = std::time::Instant::now();
            for i in 0..2000 {
                let session_id = base | (1 + i % 8);
                let reply = core.handle_request(IpcRequest::GetMode { session_id });
                assert_eq!(reply.chinese_mode, !enabled);
            }
            if round > 0 {
                samples[enabled as usize].push(start.elapsed().as_secs_f64() * 1e6 / 2000.0);
            }
        }
    }
    for (enabled, times) in samples.iter_mut().enumerate() {
        times.sort_by(f64::total_cmp);
        eprintln!("app_aware_mode={enabled} GetMode median {:.3} us/request", (times[4] + times[5]) / 2.0);
    }
}

#[test]
fn app_aware_toggle_shares_mode_without_overwriting_preferences() {
    let Some(mut core) = test_core() else { return };
    let dir = std::env::temp_dir().join(format!("tj_mode_toggle_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let prefs_path = dir.join("prefs.ini");
    let modes_path = dir.join("app_modes.ini");
    let inner = Arc::get_mut(&mut core).unwrap();
    inner.prefs_path = prefs_path.clone();
    inner.app_modes_path = modes_path.clone();
    assert!(load_prefs(&prefs_path).app_aware_mode);
    core.remember_app_mode(Some("code.exe"), false);
    let before = std::fs::read(&modes_path).unwrap();
    {
        let mut map = core.sessions.lock().unwrap();
        for (id, exe) in [(1, "code.exe"), (2, "chat.exe"), (3, "game.exe")] {
            let slot = core.get_or_create_session(&mut map, id);
            core.sync_session_app(slot, exe.into());
        }
        let game = map.get_mut(&3).unwrap();
        game.temporary_mode = true;
        game.session.chinese_mode = false;
        assert!(!map[&1].session.chinese_mode && map[&2].session.chinese_mode);
    }
    let mut prefs = core.snapshot_prefs();
    prefs.app_aware_mode = false;
    core.apply_prefs(prefs);
    assert!(!load_prefs(&prefs_path).app_aware_mode);
    {
        let mut map = core.sessions.lock().unwrap();
        assert!(map[&1].session.chinese_mode && map[&2].session.chinese_mode);
        assert!(!map[&3].session.chinese_mode);
        core.remember_app_mode(Some("chat.exe"), false);
        let other = map.get_mut(&1).unwrap();
        core.sync_session_app(other, "code.exe".into());
        assert!(!other.session.chinese_mode);
        core.remember_app_mode(Some("code.exe"), true);
        core.sync_session_app(other, "code.exe".into());
        assert!(other.session.chinese_mode);
    }
    let mut prefs = core.snapshot_prefs();
    prefs.app_aware_mode = true;
    core.apply_prefs(prefs);
    assert!(load_prefs(&prefs_path).app_aware_mode);
    assert_eq!(std::fs::read(&modes_path).unwrap(), before);
    let map = core.sessions.lock().unwrap();
    assert!(!map[&1].session.chinese_mode && map[&2].session.chinese_mode);
    assert!(!map[&3].session.chinese_mode);
    std::fs::remove_file(modes_path).unwrap();
    std::fs::remove_file(prefs_path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn app_aware_memory_syncs_across_multiple_windows_of_same_app() {
    let Some(core) = test_core() else { return };
    core.app_aware_mode.store(true, Ordering::Relaxed);

    let mut sessions = core.sessions.lock().unwrap();
    // 窗口 A 首次进入微信 -> 默认中文
    let slot_a = core.get_or_create_session(&mut sessions, 9101);
    core.sync_session_app(slot_a, "Weixin.exe".to_string());
    assert!(slot_a.session.chinese_mode);

    // 窗口 B 也进入微信 -> 默认中文
    let slot_b = core.get_or_create_session(&mut sessions, 9102);
    core.sync_session_app(slot_b, "weixin.exe".to_string());
    assert!(slot_b.session.chinese_mode);

    // 用户在窗口 A 手动切到英文并记住
    core.remember_app_mode(Some("weixin.exe"), false);

    // 切回已绑定同一 exe 的窗口 B 时，应立即同步到最新英文记忆
    let slot_b = core.get_or_create_session(&mut sessions, 9102);
    core.sync_session_app(slot_b, "weixin.exe".to_string());
    assert!(
        !slot_b.session.chinese_mode,
        "switching to another window of the same app must reflect updated mode memory"
    );

    // 编辑器和终端也统一默认中文，只有显式切换才记英文。
    let slot_code = core.get_or_create_session(&mut sessions, 9103);
    core.sync_session_app(slot_code, "code.exe".to_string());
    assert!(slot_code.session.chinese_mode);
    core.remember_app_mode(Some("code.exe"), false);
    core.sync_session_app(slot_code, "WindowsTerminal.exe".to_string());
    assert!(slot_code.session.chinese_mode);
    core.sync_session_app(slot_code, "Code.exe".to_string());
    assert!(!slot_code.session.chinese_mode);

    // 系统/自身进程不会被写入记忆表
    core.remember_app_mode(Some("tj-win-svc.exe"), false);
    assert!(!core.app_modes.lock().unwrap().contains_key("tj-win-svc.exe"));
}

#[test]
fn app_aware_delayed_switch_uses_the_requesting_process() {
    let Some(core) = test_core() else { return };
    core.app_aware_mode.store(true, Ordering::Relaxed);
    let exe = std::env::current_exe().unwrap().file_name().unwrap()
        .to_string_lossy().to_ascii_lowercase();
    let sid = (u64::from(std::process::id()) << 32) | 42;
    let mode = |session_id| core.handle_request(IpcRequest::GetMode { session_id }).chinese_mode;
    assert!(mode(sid));
    let response = core.handle_request(IpcRequest::HandleSpecial {
        session_id: sid, host_hwnd: 0, caret: None, action: SpecialAction::ShiftTap,
    });
    assert!(!response.chinese_mode);
    assert_eq!(core.app_modes.lock().unwrap().get(&exe).copied(), Some(false));
    assert!(!mode(sid + 1));
}

#[test]
fn app_aware_toolbar_targets_the_focused_document_before_typing() {
    let Some(core) = test_core() else { return };
    core.app_aware_mode.store(true, Ordering::Relaxed);
    let sid = (u64::from(std::process::id()) << 32) | 11;
    let focus = |session_id| core.handle_request(IpcRequest::HandleSpecial {
        session_id, host_hwnd: 0, caret: None, action: SpecialAction::DocumentFocus { in_game: false },
    }).chinese_mode;
    assert!(focus(sid));
    assert_eq!(core.display.lock().unwrap().active_session_id, sid);
    core.on_tray_menu_cmd(0, 0, TRAY_CMD_TOGGLE_CHINESE);
    assert!(!focus(sid + 1));
    assert!(!core.display.lock().unwrap().chinese_mode);
    assert_eq!(core.display.lock().unwrap().active_session_id, sid + 1);
    core.handle_request(IpcRequest::HandleSpecial {
        session_id: sid, host_hwnd: 0, caret: None, action: SpecialAction::FocusLost,
    });
    assert_eq!(core.display.lock().unwrap().active_session_id, sid + 1);
}

#[test]
fn app_aware_temporary_english_does_not_overwrite_manual_choice() {
    let Some(core) = test_core() else { return };
    core.app_aware_mode.store(true, Ordering::Relaxed);
    let sid = (u64::from(std::process::id()) << 32) | 70;
    let mode = |session_id| core.handle_request(IpcRequest::GetMode { session_id }).chinese_mode;
    let action = |action| core.handle_request(IpcRequest::HandleSpecial {
        session_id: sid, host_hwnd: 0, caret: None, action,
    }).chinese_mode;
    assert!(mode(sid));
    assert!(!action(SpecialAction::ShiftTap));
    assert!(action(SpecialAction::ShiftTap));
    assert!(!action(SpecialAction::SetMode { chinese: false }));
    assert!(!action(SpecialAction::CapsLockChanged { caps_on: false }));
    assert!(mode(sid + 1), "temporary state leaked into another window");
    assert!(mode(sid), "focus should restore the last explicit preference");
    assert!(!action(SpecialAction::SetMode { chinese: false }));
    assert!(action(SpecialAction::ShiftTap), "toggle must start from the visible mode");
    assert!(!action(SpecialAction::ChooseMode { chinese: false }));
    assert!(!mode(sid + 1), "language bar selection was not remembered");
    assert!(action(SpecialAction::SetMode { chinese: true }));
    assert!(!mode(sid));
    assert!(action(SpecialAction::SetMode { chinese: true }));
    assert!(!action(SpecialAction::DocumentFocus { in_game: false }));
    assert!(action(SpecialAction::ChooseMode { chinese: true }));
    core.game_mode_guard.store(true, Ordering::Relaxed);
    assert!(!action(SpecialAction::SetMode { chinese: false }));
    assert!(!action(SpecialAction::DocumentFocus { in_game: true }));
    assert!(action(SpecialAction::DocumentFocus { in_game: false }));
}

#[test]
fn learning_v2_host_and_focus_changes_end_learning_even_with_identical_text() {
    let choose = |session: &mut InputSession, raw: &str, word: &str| {
        for ch in raw.chars() {
            assert_eq!(session.handle_char(ch, false), KeyOutcome::Consumed);
        }
        let idx = session.candidates().iter().position(|c| c.text == word).unwrap();
        assert_eq!(session.select_candidate(idx), KeyOutcome::Commit(word.into()));
    };
    for (host, focus, continuous) in [
        (10, 20, true), (0, 0, true), (10, 21, false), (11, 20, false),
    ] {
        let Some(core) = test_core() else { return };
        let mut sessions = core.sessions.lock().unwrap();
        let slot = core.get_or_create_session(&mut sessions, 1);
        slot.update_input_target(10, 20);
        choose(&mut slot.session, "xiaomi", "小米");
        slot.update_input_target(host, focus);
        slot.session.set_context_before("小米");
        if !continuous {
            assert!(slot.session.revert_last_commit().is_none());
        }
        choose(&mut slot.session, "shouji", "手机");
        assert_eq!(slot.session.userdb().has_user_word("小米手机"), continuous);
    }
}

#[test]
fn ranking_v3_burst_space_number_and_mouse_commit_the_visible_candidate() {
    let Some(core) = test_core() else { return };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let Some(model) = NeuralReranker::try_open_from_data_dir(&dir, 2) else { return };
    core.models.write().unwrap().neural = Some(Arc::new(model));
    for (session_id, index, key) in [(801, 0, Some(' ')), (802, 1, Some('2')), (803, 2, None)] {
        let send = |ch| core.handle_request(IpcRequest::HandleChar {
            session_id, ch, shift_held: false, caret: None, host_hwnd: 0,
        });
        for ch in "jintiantianqizhenbucuo".chars() { send(ch); }
        let shown = core.display.lock().unwrap().snapshot.as_ref().unwrap().candidates[index].clone();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let response = match key {
            Some(ch) => send(ch),
            None => core.handle_request(IpcRequest::SelectCandidate { session_id, index }),
        };
        if shown.is_full_coverage("jintiantianqizhenbucuo".len()) {
            assert_eq!(response.commit_text.as_deref(), Some(shown.text.as_str()));
        } else {
            let map = core.sessions.lock().unwrap();
            assert_eq!(map[&session_id].session.snapshot().confirmed_prefix, shown.text);
        }
    }
}

#[test]
fn ranking_v3_slow_scores_are_limited_to_one_hidden_neighbor() {
    let Some(core) = test_core() else { return };
    let mut session = InputSession::new(
        core.dict.clone(), core.lm.clone(), UserDb::in_memory(), EngineConfig::default(),
    );
    session.set_local_ranker(None, 7);
    for raw in ["gongshi", "shishi", "shijie", "shijian", "yiyi"] {
        for ch in raw.chars() { session.handle_char(ch, false); }
        let names: Vec<_> = session.slow_candidates(7).iter().map(|c| c.text.clone()).collect();
        if names.is_empty() { session.handle_escape(); continue; }
        assert!((2..=8).contains(&names.len()));
        let before = session.snapshot();
        let frame = session.selection_event(0).expect("first page frame");
        let mut scores = vec![Some(-1.0); names.len()];
        assert!(!session.apply_slow_neighbors(7, &names, &scores));
        scores[0] = Some(f32::NAN);
        assert!(!session.apply_slow_neighbors(7, &names, &scores));
        scores[0] = Some(-4.0);
        let mut stale = names.clone();
        stale.swap(0, 1);
        assert!(!session.apply_slow_neighbors(7, &stale, &scores));
        session.set_highlighted(1);
        assert!(!session.apply_slow_neighbors(7, &names, &scores));
        session.set_highlighted(0);
        assert!(session.apply_slow_neighbors(7, &names, &scores));
        let after = session.snapshot();
        for (idx, c) in before.candidates.iter().enumerate() {
            let j = after.candidates.iter().position(|x| x.text == c.text).unwrap();
            if idx < 7 { assert_eq!(idx, j); }
            assert!(idx.abs_diff(j) <= 1);
        }
        let event = session.selection_event(0).unwrap();
        assert_eq!(event.display, frame.display);
        assert!(!event.slow);
        return;
    }
    panic!("no close hidden pair in test dictionary");
}

#[test]
fn update_check_preference_survives_reopening_settings() {
    let path = std::env::temp_dir().join(format!("tj-update-pref-{}.ini", std::process::id()));
    let mut p = UserPrefs::default();
    assert!(p.auto_update);
    p.auto_update = false;
    try_save_prefs(&path, &p).unwrap();
    assert!(!load_prefs(&path).auto_update);
    p.auto_update = true;
    try_save_prefs(&path, &p).unwrap();
    assert!(load_prefs(&path).auto_update);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn v_mode_tools_menu_has_seven_items_and_remembers_column_for_settings_row() {
    let Some(core) = test_core() else { return };
    let sid = 9001u64;
    let send_char = |ch: char| {
        core.handle_request(IpcRequest::HandleChar {
            session_id: sid,
            ch,
            shift_held: false,
            caret: None,
            host_hwnd: 0,
        })
    };
    let send_special = |action: SpecialAction| {
        core.handle_request(IpcRequest::HandleSpecial {
            session_id: sid,
            action,
            caret: None,
            host_hwnd: 0,
        })
    };

    // 单按 v 弹出 7 项菜单，默认高亮 #0（翻译）
    let r = send_char('v');
    assert_eq!(r.kind, OutcomeKind::Consumed);
    {
        let map = core.sessions.lock().unwrap();
        assert_eq!(map[&sid].view, PopupView::ToolsMenu);
        assert_eq!(map[&sid].tool_selected, 0);
    }

    // 0 -> 右到 1 -> 下到 3 -> 下到 5 -> 下落入通栏设置 6 -> 上回到右列 5
    send_special(SpecialAction::Right);
    assert_eq!(core.sessions.lock().unwrap()[&sid].tool_selected, 1);
    send_special(SpecialAction::Down);
    assert_eq!(core.sessions.lock().unwrap()[&sid].tool_selected, 3);
    send_special(SpecialAction::Down);
    assert_eq!(core.sessions.lock().unwrap()[&sid].tool_selected, 5);
    send_special(SpecialAction::Down);
    assert_eq!(core.sessions.lock().unwrap()[&sid].tool_selected, 6);
    send_special(SpecialAction::Up);
    assert_eq!(core.sessions.lock().unwrap()[&sid].tool_selected, 5);

    // 左到 4 -> 下落入通栏 6 -> 上回到左列 4 -> 左移自 6 落到 5
    send_special(SpecialAction::Left);
    assert_eq!(core.sessions.lock().unwrap()[&sid].tool_selected, 4);
    send_special(SpecialAction::Down);
    assert_eq!(core.sessions.lock().unwrap()[&sid].tool_selected, 6);
    send_special(SpecialAction::Up);
    assert_eq!(core.sessions.lock().unwrap()[&sid].tool_selected, 4);
    send_special(SpecialAction::Down);
    send_special(SpecialAction::Left);
    assert_eq!(core.sessions.lock().unwrap()[&sid].tool_selected, 5);

    // 紧跟数字无缝退出菜单进入 V 模式计算
    send_char('1');
    send_char('2');
    send_char('*');
    send_char('3');
    let map = core.sessions.lock().unwrap();
    assert_eq!(map[&sid].view, PopupView::Compact);
    assert_eq!(
        map[&sid].session.candidates().first().map(|c| c.text.as_str()),
        Some("36")
    );
}

#[test]
fn v_mode_inline_translate_end_to_end_pinyin_commit_and_exit() {
    let Some(core) = test_core() else { return };
    let sid = 9002u64;
    let send_char = |ch: char| {
        core.handle_request(IpcRequest::HandleChar {
            session_id: sid,
            ch,
            shift_held: false,
            caret: None,
            host_hwnd: 0,
        })
    };
    let send_special = |action: SpecialAction| {
        core.handle_request(IpcRequest::HandleSpecial {
            session_id: sid,
            action,
            caret: None,
            host_hwnd: 0,
        })
    };

    // v + Space 秒进边打边译，TSF 侧维持 is_composing=true 且不残留 preedit
    send_char('v');
    let enter_tr = send_char(' ');
    assert_eq!(enter_tr.kind, OutcomeKind::Consumed);
    assert!(enter_tr.is_composing);
    assert!(enter_tr.preedit.is_empty());
    assert_eq!(core.sessions.lock().unwrap()[&sid].view, PopupView::TranslateBar);

    // 敲拼音并空格选词进入 source_text，绝不提前把中文上屏给宿主，也绝不污染 userdb
    for ch in "jintiantianqizhenhao".chars() {
        let r = send_char(ch);
        assert_eq!(r.kind, OutcomeKind::Consumed);
        assert!(r.is_composing);
        assert!(r.preedit.is_empty());
    }
    let pick = send_char(' ');
    assert_eq!(pick.kind, OutcomeKind::Consumed);
    assert_eq!(core.userdb_dirty_gen.load(Ordering::Relaxed), 0);

    let (src_snapshot, seq) = {
        let map = core.sessions.lock().unwrap();
        let st = &map[&sid].translate;
        assert!(!st.source_text.is_empty());
        assert_eq!(st.status, translate::TranslateStatus::Translating);
        (st.source_text.clone(), st.seq)
    };

    // 过期 seq 回调必须被丢弃
    core.apply_translate_result(translate::TranslateResponse {
        session_id: sid,
        seq: seq.wrapping_sub(1),
        source_text: src_snapshot.clone(),
        translated: Ok(("STALE".to_string(), "英".to_string())),
    });
    assert_eq!(
        core.sessions.lock().unwrap()[&sid].translate.status,
        translate::TranslateStatus::Translating
    );

    // 正常 seq 回调就绪后，按 Enter 上屏译文并保持连续翻译模式
    core.apply_translate_result(translate::TranslateResponse {
        session_id: sid,
        seq,
        source_text: src_snapshot,
        translated: Ok(("The weather is really nice today.".to_string(), "英".to_string())),
    });
    let commit = send_special(SpecialAction::Enter);
    assert_eq!(commit.kind, OutcomeKind::Commit);
    assert_eq!(
        commit.commit_text.as_deref(),
        Some("The weather is really nice today.")
    );
    assert!(commit.literal_commit);
    assert!(commit.is_composing);
    assert_eq!(core.userdb_dirty_gen.load(Ordering::Relaxed), 0);
    {
        let map = core.sessions.lock().unwrap();
        assert_eq!(map[&sid].view, PopupView::TranslateBar);
        assert!(map[&sid].translate.source_text.is_empty());
    }

    // Tab 切语种并记忆；Esc 退出恢复普通态
    send_special(SpecialAction::TabToggleExpand);
    assert_eq!(core.sessions.lock().unwrap()[&sid].translate.target_lang, "en");
    let exit = send_special(SpecialAction::Escape);
    assert_eq!(exit.kind, OutcomeKind::Consumed);
    assert!(!exit.is_composing);
    assert_eq!(core.sessions.lock().unwrap()[&sid].view, PopupView::Compact);
}

#[test]
fn v_mode_inline_translate_commit_on_ready_and_focus_lost_cleanup() {
    let Some(core) = test_core() else { return };
    let sid = 9003u64;
    let send_char = |ch: char| {
        core.handle_request(IpcRequest::HandleChar {
            session_id: sid,
            ch,
            shift_held: false,
            caret: None,
            host_hwnd: 0,
        })
    };
    let send_special = |action: SpecialAction| {
        core.handle_request(IpcRequest::HandleSpecial {
            session_id: sid,
            action,
            caret: None,
            host_hwnd: 0,
        })
    };

    // 进入翻译态并切英文模式输入整句
    send_char('v');
    send_char(' ');
    send_special(SpecialAction::ShiftTap);
    assert_eq!(core.sessions.lock().unwrap()[&sid].view, PopupView::TranslateBar);
    for ch in "see you tomorrow afternoon".chars() {
        send_char(ch);
    }

    // 译文尚未返回就先按 Enter -> 标记 commit_on_ready，回调到达后通过 PollPendingCommit 上屏并留在翻译态
    let wait_enter = send_special(SpecialAction::Enter);
    assert_eq!(wait_enter.kind, OutcomeKind::Consumed);
    let (src, seq) = {
        let map = core.sessions.lock().unwrap();
        let st = &map[&sid].translate;
        assert!(st.commit_on_ready);
        (st.source_text.clone(), st.seq)
    };
    core.apply_translate_result(translate::TranslateResponse {
        session_id: sid,
        seq,
        source_text: src,
        translated: Ok(("明天下午见".to_string(), "中".to_string())),
    });
    let polled = core.handle_request(IpcRequest::PollPendingCommit { session_id: sid });
    assert_eq!(polled.kind, OutcomeKind::Commit);
    assert_eq!(polled.commit_text.as_deref(), Some("明天下午见"));
    assert!(polled.is_composing);

    // 再次输入后失焦：必须立即退出翻译模式并清空内存原文
    send_char('h');
    send_char('i');
    send_special(SpecialAction::FocusLost);
    let map = core.sessions.lock().unwrap();
    assert_eq!(map[&sid].view, PopupView::Compact);
    assert!(map[&sid].translate.source_text.is_empty());
    assert!(map[&sid].translate.translated.is_empty());
}

#[test]
fn v_mode_menu_actions_clean_up_preedit_and_handle_tab_and_backspace() {
    let Some(core) = test_core() else { return };
    let sid = 9004u64;
    let send_char = |ch: char| {
        core.handle_request(IpcRequest::HandleChar {
            session_id: sid,
            ch,
            shift_held: false,
            caret: None,
            host_hwnd: 0,
        })
    };
    let send_special = |action: SpecialAction| {
        core.handle_request(IpcRequest::HandleSpecial {
            session_id: sid,
            action,
            caret: None,
            host_hwnd: 0,
        })
    };

    // 1. ToolsMenu 按 Tab 应顺移选中下一项，绝不跳去旧版 SymbolPicker
    send_char('v');
    let tab1 = send_special(SpecialAction::TabToggleExpand);
    assert_eq!(tab1.kind, OutcomeKind::Consumed);
    {
        let map = core.sessions.lock().unwrap();
        assert_eq!(map[&sid].view, PopupView::ToolsMenu);
        assert_eq!(map[&sid].tool_selected, 1);
    }

    // 2. 选中「语音输入」(idx 1) 后必须清掉 v 组合串并立即隐藏候选窗（避免 voice/target.rs 因 display.visible 抑制录音）
    let voice_pick = send_char(' ');
    assert_eq!(voice_pick.kind, OutcomeKind::Consumed);
    assert!(!voice_pick.is_composing);
    assert!(voice_pick.preedit.is_empty());
    assert!(!core.display.lock().unwrap().visible);

    // 3. 选中「常用语」(idx 3) 后必须清掉底层 v 组合串（preedit 为空但 is_composing=true 接管键盘），
    //    且按一次 Backspace 即可彻底关闭面板并退出组合态
    send_char('v');
    send_special(SpecialAction::Down);
    send_special(SpecialAction::Right);
    let snip_open = send_char(' ');
    assert_eq!(snip_open.kind, OutcomeKind::Consumed);
    assert!(snip_open.is_composing);
    assert!(snip_open.preedit.is_empty());
    {
        let map = core.sessions.lock().unwrap();
        assert_eq!(map[&sid].view, PopupView::SnippetPicker);
        assert!(map[&sid].session.snapshot().raw_active_input.is_empty());
    }
    let snip_back = send_special(SpecialAction::Backspace);
    assert_eq!(snip_back.kind, OutcomeKind::Consumed);
    assert!(!snip_back.is_composing);
    assert_eq!(core.sessions.lock().unwrap()[&sid].view, PopupView::Compact);
}
