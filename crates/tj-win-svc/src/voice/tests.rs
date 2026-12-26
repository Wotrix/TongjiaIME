use super::*;

fn silent_recording(controller: &VoiceController) -> usize {
    let mut stage = controller.stage.lock().unwrap();
    assert!(matches!(*stage, VoiceStage::Idle));
    let generation = controller.generation.fetch_add(1, Ordering::AcqRel) + 1;
    *stage = VoiceStage::Recording {
        session: CaptureSession::silent_fixture(),
        duck_guard: None,
        preview_stop: Arc::default(),
        started_at: Instant::now(),
        target_hwnd: 0,
        tsf_session_id: None,
        voice_focus: None,
        other_ime: false,
        anchor: OverlayAnchor {
            caret_x: 0,
            caret_y: 0,
            caret_h: 0,
            has_caret: false,
        },
        mode: VoiceSessionMode::Dictate,
        hands_free: false,
        app_exe: None,
        app_name: String::new(),
    };
    generation
}

#[test]
fn manual_release_stops_capture_while_first_transcription_is_blocked() {
    let Some(core) = crate::session_tests::test_core() else { return };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let vc = Arc::new(VoiceController::new(root.join("data"), root.join("target/voice-tests/unused.bin"), 0));
    let (release, wait) = std::sync::mpsc::channel();
    vc.jobs.submit(move || { let _ = wait.recv_timeout(Duration::from_secs(5)); }).unwrap();
    silent_recording(&vc);
    let (probe, stopped) = CaptureSession::stop_probe();
    if let VoiceStage::Recording { session, started_at, .. } = &mut *vc.stage.lock().unwrap() {
        *session = probe;
        *started_at = Instant::now() - Duration::from_secs(1);
    }
    core.prefs.write().unwrap().voice_trigger_mode = "hold".into();
    vc.on_key_up(&core, false);
    stopped.recv_timeout(Duration::from_secs(2)).expect("stop waited for transcription queue");
    assert!(matches!(*vc.stage.lock().unwrap(), VoiceStage::Idle));
    release.send(()).unwrap();
}

#[test]
fn next_press_is_ready_while_previous_recognition_is_pending() {
    let Some(core) = crate::session_tests::test_core() else {
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let vc = Arc::new(VoiceController::new(
        root.join("data"),
        root.join("target/voice-tests/unused.bin"),
        0,
    ));
    let (release, wait) = std::sync::mpsc::channel();
    let (started, ready) = std::sync::mpsc::channel();
    vc.jobs
        .submit(move || {
            started.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(6)).unwrap();
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    core.prefs.write().unwrap().voice_trigger_mode = "toggle".into();
    let first = silent_recording(&vc);
    vc.on_key_up(&core, false);
    assert!(matches!(
        *vc.stage.lock().unwrap(),
        VoiceStage::Recording {
            hands_free: true,
            ..
        }
    ));
    // 钩子对第二次物理按键仍投递 down/up，由控制器结束免提。
    vc.on_key_down(&core);
    vc.on_key_up(&core, false);
    let second = silent_recording(&vc);
    vc.on_auto_stop(&core, first);
    assert!(matches!(
        *vc.stage.lock().unwrap(),
        VoiceStage::Recording { .. }
    ));
    release.send(()).unwrap();
    let (finished, drained) = std::sync::mpsc::channel();
    vc.jobs.submit(move || finished.send(()).unwrap()).unwrap();
    drained.recv_timeout(Duration::from_secs(4)).unwrap();
    assert!(matches!(
        *vc.stage.lock().unwrap(),
        VoiceStage::Recording { .. }
    ));
    vc.on_auto_stop(&core, second);
    assert!(matches!(*vc.stage.lock().unwrap(), VoiceStage::Idle));
    silent_recording(&vc);
    vc.on_cancel();
    assert!(matches!(*vc.stage.lock().unwrap(), VoiceStage::Idle));
}

#[test]
fn voice_status_reports_x_asr_without_loading_models() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let controller = VoiceController::new(
        root.join("data"),
        root.join("target/voice-tests/unused.bin"),
        0,
    );
    let mut prefs = UserPrefs::default();
    for lang in ["zh", "ja", "yue", "ko", "en"] {
        prefs.voice_language = lang.into();
        let status = controller.status(&prefs);
        if status.model_installed {
            assert_eq!(status.model_dir, controller.x_asr_dir().display().to_string());
            assert!(status.model_size_mb > 0.0);
        }
        assert!(controller.recognizer.try_cached().is_none());
    }
}

/// 只使用仓库的样本，不初始化快捷键、录音设备、云端或真实用户数据。
#[test]
fn local_voice_survives_cold_start_reuse_and_idle_eviction() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let data = root.join("data");
    let wav = data.join("asr/test_wavs/zh.wav");
    if !wav.is_file() || !x_asr_files_present(&data.join("asr/x-asr")) {
        return;
    }
    let mut controller = VoiceController::new(data, root.join("target/voice-tests/unused.bin"), 0);
    controller.recognizer = IdleCache::new(Duration::from_millis(1500));
    let controller = Arc::new(controller);
    let prefs = UserPrefs::default();
    let wav = tj_asr::wav::parse_wav(&std::fs::read(wav).unwrap()).unwrap();
    let pcm = tj_asr::wav::resample_to_16k(&wav.samples, wav.sample_rate);
    assert!(controller.ready_recognizer().is_none());
    let start = Instant::now();
    controller.prepare_recording_async(&prefs);
    let speech = controller.filter_speech_with_vad(&pcm).unwrap();
    let first = controller.transcribe_local(&prefs, &speech).unwrap();
    let cold = start.elapsed();
    assert!(!first.trim().is_empty());
    let weak = {
        let model = controller.ready_recognizer().unwrap();
        let encoder = model.model_dir().join(tj_asr::x_asr::ENCODER_FILE);
        if tj_asr::mapped_graph_path(&encoder).unwrap().is_file() {
            assert!(model.is_mapped());
        }
        Arc::downgrade(&model)
    };
    let start = Instant::now();
    controller.prepare_recording_async(&prefs);
    let second_speech = controller.filter_speech_with_vad(&pcm).unwrap();
    assert_eq!(
        first,
        controller.transcribe_local(&prefs, &second_speech).unwrap()
    );
    let warm = start.elapsed();
    assert!(weak.upgrade().is_some());
    let deadline = Instant::now() + Duration::from_secs(6);
    while weak.upgrade().is_some() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(weak.upgrade().is_none());
    let start = Instant::now();
    let reloaded = controller.transcribe_local(&prefs, &speech).unwrap();
    assert_eq!(first, reloaded);
    eprintln!(
        "voice cold={cold:?} warm={warm:?} reload={:?} sample={first}",
        start.elapsed()
    );
}


#[test]
fn changed_focus_in_same_session_rejects_delayed_voice_text() {
    let Some(core) = crate::session_tests::test_core() else { return };
    let id = 107;
    let token = {
        let mut sessions = core.sessions.lock().unwrap();
        let slot = core.get_or_create_session(&mut sessions, id);
        slot.host_hwnd = 1;
        std::mem::replace(&mut slot.voice_focus, Arc::new(()))
    };
    assert!(!commit_voice_text(&core, Some(id), 0, "旧录音".into(), Some(&token)));
    assert!(core.sessions.lock().unwrap()[&id].pending_sync.is_empty());
}

#[test]
fn smart_voice_route_handles_auto_local_cloud_and_fallbacks() {
    // auto：双引擎就绪时短句走本地、长句或小语种走云端并自动兜底本地
    assert_eq!(
        select_voice_route("auto", 2_500, "auto", true, true, false),
        VoiceRoute::Local
    );
    assert_eq!(
        select_voice_route("auto", 6_500, "auto", true, true, false),
        VoiceRoute::Cloud {
            fallback_local: true
        }
    );
    assert_eq!(
        select_voice_route("auto", 1_800, "ja", true, true, false),
        VoiceRoute::Cloud {
            fallback_local: true
        }
    );
    // auto：单边就绪自动适配
    assert_eq!(
        select_voice_route("auto", 9_000, "ja", true, false, false),
        VoiceRoute::Local
    );
    assert_eq!(
        select_voice_route("auto", 1_200, "zh", false, true, false),
        VoiceRoute::Cloud {
            fallback_local: false
        }
    );
    assert_eq!(
        select_voice_route("auto", 1_200, "zh", false, false, true),
        VoiceRoute::Unavailable
    );
    // cloud / local：尊重明确模式与容错开关
    assert_eq!(
        select_voice_route("cloud", 1_000, "zh", true, true, true),
        VoiceRoute::Cloud {
            fallback_local: true
        }
    );
    assert_eq!(
        select_voice_route("cloud", 1_000, "zh", true, false, true),
        VoiceRoute::Local
    );
    assert_eq!(
        select_voice_route("cloud", 1_000, "zh", true, false, false),
        VoiceRoute::Unavailable
    );
    assert_eq!(
        select_voice_route("local", 9_000, "ja", true, true, true),
        VoiceRoute::Local
    );
    assert_eq!(
        select_voice_route("local", 1_000, "zh", false, true, true),
        VoiceRoute::Unavailable
    );
}
