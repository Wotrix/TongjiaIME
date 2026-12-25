//! 在独立进程中使用内存词库运行服务内核。任何请求都不发送给桌面输入法。

use std::process::Command;
use std::time::{Duration, Instant};
use tj_ipc::{CaretRect, IpcRequest, OutcomeKind, PipeClient, SpecialAction};

fn test_pipe(pid: u32) -> String {
    format!(r"\\.\pipe\TongjiaTest-{}", pid)
}

#[test]
fn test_live_win_svc_ipc_end_to_end() {
    // 只在子进程中启动一个测试服务实例，不注册窗口、热键、录音或剪贴板监听。
    const WORKER: &str = "TJ_E2E_PIPE_WORKER";
    if std::env::var_os(WORKER).is_some() {
        let core = super::session_tests::test_core().expect("missing test dictionary or model");
        core.app_aware_mode.store(true, std::sync::atomic::Ordering::Relaxed);
        let pipe = tj_ipc::create_server_pipe(&test_pipe(std::process::id())).unwrap();
        tj_ipc::accept_client(pipe).unwrap();
        super::serve_pipe_client(&core, pipe);
        return;
    }

    let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if !data.join("tongjia.tjdict").exists() || !data.join("wanxiang-lts-zh-hans.gram").exists() {
        eprintln!("skipping service test without dictionary or model");
        return;
    }
    let boot_start = Instant::now();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "e2e_service::test_live_win_svc_ipc_end_to_end",
            "--nocapture",
        ])
        .env(WORKER, "1")
        .env_remove("APPDATA")
        .spawn()
        .expect("start isolated service");
    let pipe_name = test_pipe(child.id());
    let mut client = loop {
        if let Ok(c) = PipeClient::connect(&pipe_name, 100) {
            break c;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("test service exited before connecting: {status}");
        }
        if boot_start.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("timed out waiting for test pipe");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let boot_ms = boot_start.elapsed().as_secs_f64() * 1000.0;

    // 1. Ping 延迟测量
    let t0 = Instant::now();
    let pong = client.call(&IpcRequest::Ping).expect("Ping failed");
    let ping_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(pong.kind, OutcomeKind::Pong);

    let sid = (u64::from(std::process::id()) << 32) | 1;
    let caret = Some(CaretRect {
        x: 300,
        y: 300,
        h: 24,
        w: 0,
    });

    // 2. 逐键输入 "jintiantianqibucuo"（首键走 HandleCharFast 合并 IPC，并记录每键端到端延迟）
    let t_type = Instant::now();
    let mut last_resp = None;
    let mut per_key_ms: Vec<f64> = Vec::with_capacity(18);
    for (idx, ch) in "jintiantianqibucuo".chars().enumerate() {
        let tk = Instant::now();
        let req = if idx == 0 {
            IpcRequest::HandleCharFast {
                session_id: sid,
                ch,
                shift_held: false,
                caret,
                host_hwnd: 0,
                focus_hwnd: 0,
                context_before: Some(String::new()),
                ui_less_hint: None,
                learning_allowed: false,
            }
        } else {
            IpcRequest::HandleChar {
                session_id: sid,
                ch,
                shift_held: false,
                caret,
                host_hwnd: 0,
            }
        };
        let resp = client.call(&req).expect("HandleChar failed");
        per_key_ms.push(tk.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(resp.kind, OutcomeKind::Consumed);
        assert!(resp.is_composing);
        last_resp = Some(resp);
    }
    let type_total_ms = t_type.elapsed().as_secs_f64() * 1000.0;
    per_key_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let key_p95 = per_key_ms[((per_key_ms.len() as f64 - 1.0) * 0.95).round() as usize];
    let key_p99 = per_key_ms[((per_key_ms.len() as f64 - 1.0) * 0.99).round() as usize];
    let last_resp = last_resp.unwrap();
    assert_eq!(last_resp.preedit, "jin'tian'tian'qi'bu'cuo");

    // 3. 空格上屏整句
    let commit = client
        .call(&IpcRequest::HandleChar {
            session_id: sid,
            ch: ' ',
            shift_held: false,
            caret,
            host_hwnd: 0,
        })
        .expect("Space commit failed");
    assert_eq!(commit.kind, OutcomeKind::Commit);
    assert_eq!(commit.commit_text.as_deref(), Some("今天天气不错"));
    assert!(!commit.is_composing);

    // 4. 直接输入和从菜单选「计算」(idx 5) 按空格进入计算器都要保留首位数字。
    {
        let r = client
            .call(&IpcRequest::HandleChar {
                session_id: sid,
                ch: 'v',
                shift_held: false,
                caret,
                host_hwnd: 0,
            })
            .expect("V-mode menu failed");
        assert_eq!(r.kind, OutcomeKind::Consumed);
        for action in [SpecialAction::Down, SpecialAction::Down, SpecialAction::Right] {
            let nav = client
                .call(&IpcRequest::HandleSpecial {
                    session_id: sid,
                    action,
                    caret,
                    host_hwnd: 0,
                })
                .expect("V-mode nav failed");
            assert_eq!(nav.kind, OutcomeKind::Consumed);
        }
        for ch in " 123+456".chars() {
            let r = client
                .call(&IpcRequest::HandleChar {
                    session_id: sid,
                    ch,
                    shift_held: false,
                    caret,
                    host_hwnd: 0,
                })
                .expect("V-mode char failed");
            assert_eq!(r.kind, OutcomeKind::Consumed);
        }
        let result = client
            .call(&IpcRequest::HandleChar {
                session_id: sid,
                ch: ' ',
                shift_held: false,
                caret,
                host_hwnd: 0,
            })
            .expect("V-mode commit failed");
        assert_eq!(result.kind, OutcomeKind::Commit);
        assert_eq!(result.commit_text.as_deref(), Some("579"));
    }
    for (input, expected) in [("v123+456", "579"), ("v1123+456", "1579")] {
        for ch in input.chars() {
            let r = client
                .call(&IpcRequest::HandleChar {
                    session_id: sid,
                    ch,
                    shift_held: false,
                    caret,
                    host_hwnd: 0,
                })
                .expect("V-mode char failed");
            assert_eq!(r.kind, OutcomeKind::Consumed);
        }
        let result = client
            .call(&IpcRequest::HandleChar {
                session_id: sid,
                ch: ' ',
                shift_held: false,
                caret,
                host_hwnd: 0,
            })
            .expect("V-mode commit failed");
        assert_eq!(result.kind, OutcomeKind::Commit);
        assert_eq!(
            result.commit_text.as_deref(),
            Some(expected),
            "input={input:?}"
        );
    }

    // 5. Shift 单击切换中英文模式并切回
    let en = client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid,
            action: SpecialAction::ShiftTap,
            caret: None,
            host_hwnd: 0,
        })
        .expect("ShiftTap to EN failed");
    assert!(!en.chinese_mode);

    // 同一宿主的第二个窗口继承刚切换的英文。系统临时改为中文只影响本窗口。
    let other = sid + 1;
    let window_mode = |client: &mut PipeClient, action| client.call(&IpcRequest::HandleSpecial {
        session_id: other, action, caret: None, host_hwnd: 0,
    }).unwrap().chinese_mode;
    let focus = SpecialAction::DocumentFocus { in_game: false };
    assert!(!window_mode(&mut client, focus));
    assert!(window_mode(&mut client, SpecialAction::SetMode { chinese: true }));
    assert!(!client.call(&IpcRequest::GetMode { session_id: other }).unwrap().chinese_mode);

    let cn = client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid,
            action: SpecialAction::ShiftTap,
            caret: None,
            host_hwnd: 0,
        })
        .expect("ShiftTap to CN failed");
    assert!(cn.chinese_mode);
    assert!(window_mode(&mut client, focus));
    assert!(!window_mode(&mut client, SpecialAction::ChooseMode { chinese: false }));
    assert!(!client.call(&IpcRequest::GetMode { session_id: sid }).unwrap().chinese_mode);
    assert!(window_mode(&mut client, SpecialAction::ChooseMode { chinese: true }));

    // 6. 验证横排方向键 → 移动高亮 + 空格精准上屏第 2 个候选（用两个空前文新会话严格对照）
    let sid_nav1 = 987654322u64;
    let sid_nav2 = 987654324u64;
    for ch in "shi".chars() {
        client
            .call(&IpcRequest::HandleChar {
                session_id: sid_nav1,
                ch,
                shift_held: false,
                caret,
                host_hwnd: 0,
            })
            .expect("type shi #1 failed");
    }
    let commit1 = client
        .call(&IpcRequest::HandleChar {
            session_id: sid_nav1,
            ch: ' ',
            shift_held: false,
            caret,
            host_hwnd: 0,
        })
        .expect("Space commit #1 failed");
    assert_eq!(commit1.kind, OutcomeKind::Commit);
    let top1_text = commit1.commit_text.clone();

    for ch in "shi".chars() {
        client
            .call(&IpcRequest::HandleChar {
                session_id: sid_nav2,
                ch,
                shift_held: false,
                caret,
                host_hwnd: 0,
            })
            .expect("type shi failed");
    }
    client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid_nav2,
            action: SpecialAction::Right,
            caret,
            host_hwnd: 0,
        })
        .expect("Right failed");
    let commit2 = client
        .call(&IpcRequest::HandleChar {
            session_id: sid_nav2,
            ch: ' ',
            shift_held: false,
            caret,
            host_hwnd: 0,
        })
        .expect("Space commit #2 failed");
    assert_eq!(commit2.kind, OutcomeKind::Commit);
    assert_ne!(
        commit2.commit_text, top1_text,
        "Right + Space must commit 2nd candidate, not 1st"
    );

    // 7. 验证 `=` 翻页 + 数字键 `1` 精准上屏第 2 页第 1 项
    for ch in "shi".chars() {
        client
            .call(&IpcRequest::HandleChar {
                session_id: sid,
                ch,
                shift_held: false,
                caret,
                host_hwnd: 0,
            })
            .expect("type shi failed");
    }
    client
        .call(&IpcRequest::HandleChar {
            session_id: sid,
            ch: '=',
            shift_held: false,
            caret,
            host_hwnd: 0,
        })
        .expect("page down with = failed");
    let commit_p2 = client
        .call(&IpcRequest::HandleChar {
            session_id: sid,
            ch: '1',
            shift_held: false,
            caret,
            host_hwnd: 0,
        })
        .expect("digit 1 on page 2 failed");
    assert_eq!(commit_p2.kind, OutcomeKind::Commit);
    assert_ne!(
        commit_p2.commit_text.as_deref(),
        Some("是"),
        "page 2 digit 1 must not commit page 1 #1"
    );

    // 8. 验证 ↓ 展开候选词板（↑ 顶行收起）+ → 移动高亮 + 空格精准上屏第 2 个单字
    let sid_grid = 987654323u64;
    for ch in "wo".chars() {
        client
            .call(&IpcRequest::HandleChar {
                session_id: sid_grid,
                ch,
                shift_held: false,
                caret,
                host_hwnd: 0,
            })
            .expect("type wo failed");
    }
    client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid_grid,
            action: SpecialAction::Down,
            caret,
            host_hwnd: 0,
        })
        .expect("Down expand #1 failed");
    let grid_first = client
        .call(&IpcRequest::HandleChar {
            session_id: sid_grid,
            ch: ' ',
            shift_held: false,
            caret,
            host_hwnd: 0,
        })
        .expect("Space commit grid #1 failed");
    assert_eq!(grid_first.kind, OutcomeKind::Commit);

    for ch in "wo".chars() {
        client
            .call(&IpcRequest::HandleChar {
                session_id: sid_grid,
                ch,
                shift_held: false,
                caret,
                host_hwnd: 0,
            })
            .expect("type wo #2 failed");
    }
    client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid_grid,
            action: SpecialAction::Down,
            caret,
            host_hwnd: 0,
        })
        .expect("Down expand #2 failed");
    client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid_grid,
            action: SpecialAction::Right,
            caret,
            host_hwnd: 0,
        })
        .expect("Right in char grid failed");
    let commit_grid = client
        .call(&IpcRequest::HandleChar {
            session_id: sid_grid,
            ch: ' ',
            shift_held: false,
            caret,
            host_hwnd: 0,
        })
        .expect("Space commit in char grid failed");
    assert_eq!(commit_grid.kind, OutcomeKind::Commit);
    assert_eq!(
        commit_grid
            .commit_text
            .as_deref()
            .map(|s| s.chars().count()),
        Some(1),
        "expanded char grid must commit a single char"
    );
    assert_ne!(commit_grid.commit_text, grid_first.commit_text);

    // 9. 验证候选窗按 Shift+Tab 展开 8 分类符号面板、再按 Tab 切分类（切到 Emoji）、按 Esc 保留原组词、按空格提交符号
    let sid_sym = 987654324u64;
    for ch in "wo".chars() {
        client
            .call(&IpcRequest::HandleChar {
                session_id: sid_sym,
                ch,
                shift_held: false,
                caret,
                host_hwnd: 0,
            })
            .expect("type wo for symbol panel failed");
    }
    let sym_open = client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid_sym,
            action: SpecialAction::GridPrevOrCollapse,
            caret,
            host_hwnd: 0,
        })
        .expect("Tab open symbol panel failed");
    assert_eq!(sym_open.kind, OutcomeKind::Consumed);
    assert!(sym_open.is_composing);

    // Esc 退出符号面板但保留原组词
    let sym_back = client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid_sym,
            action: SpecialAction::Escape,
            caret,
            host_hwnd: 0,
        })
        .expect("Escape back from symbol panel failed");
    assert_eq!(sym_back.kind, OutcomeKind::Consumed);
    assert!(sym_back.is_composing);

    // 再次 Shift+Tab 打开「常用」分类，再按 Tab 切到「Emoji」分类，空格提交首个 Emoji
    client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid_sym,
            action: SpecialAction::GridPrevOrCollapse,
            caret,
            host_hwnd: 0,
        })
        .expect("Tab reopen symbol panel failed");
    client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid_sym,
            action: SpecialAction::TabToggleExpand,
            caret,
            host_hwnd: 0,
        })
        .expect("Tab switch to Emoji category failed");
    let sym_commit = client
        .call(&IpcRequest::HandleChar {
            session_id: sid_sym,
            ch: ' ',
            shift_held: false,
            caret,
            host_hwnd: 0,
        })
        .expect("Space commit emoji failed");
    assert_eq!(sym_commit.kind, OutcomeKind::Commit);
    assert_eq!(
        sym_commit.commit_text.as_deref(),
        tj_core::symbols::SYMBOL_CATEGORIES[1].items.first().copied(),
        "second Tab must switch to Emoji category and commit its first symbol"
    );

    eprintln!(
        "[E2E tj-win-svc] boot+connect={:.2}ms | ping={:.3}ms | 18-key IPC+decode={:.2}ms (avg {:.2}ms/key, p95 {:.2}ms, p99 {:.2}ms)",
        boot_ms,
        ping_ms,
        type_total_ms,
        type_total_ms / 18.0,
        key_p95,
        key_p99
    );
    assert!(
        type_total_ms / 18.0 < 30.0 && key_p95 < 60.0,
        "IPC per-key latency regression: avg={:.2}ms p95={:.2}ms",
        type_total_ms / 18.0,
        key_p95
    );

    // 8.5 验证拼音光标回改（CursorHome / CursorEnd）在 IPC 链路正常工作
    let sid_cur = 987654326u64;
    for ch in "hao".chars() {
        client
            .call(&IpcRequest::HandleChar {
                session_id: sid_cur,
                ch,
                shift_held: false,
                caret,
                host_hwnd: 0,
            })
            .unwrap();
    }
    let home = client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid_cur,
            action: SpecialAction::CursorHome,
            caret,
            host_hwnd: 0,
        })
        .unwrap();
    assert_eq!(home.kind, OutcomeKind::Consumed);
    for ch in "ni".chars() {
        client
            .call(&IpcRequest::HandleChar {
                session_id: sid_cur,
                ch,
                shift_held: false,
                caret,
                host_hwnd: 0,
            })
            .unwrap();
    }
    let end = client
        .call(&IpcRequest::HandleSpecial {
            session_id: sid_cur,
            action: SpecialAction::CursorEnd,
            caret,
            host_hwnd: 0,
        })
        .unwrap();
    assert_eq!(end.kind, OutcomeKind::Consumed);
    let cur_commit = client
        .call(&IpcRequest::HandleChar {
            session_id: sid_cur,
            ch: ' ',
            shift_held: false,
            caret,
            host_hwnd: 0,
        })
        .unwrap();
    assert_eq!(cur_commit.commit_text.as_deref(), Some("你好"));

    // 9. 游戏内绘制候选时，也要返回与普通拼音相同的前两项纠错。
    let game_sid = 987654325;
    client
        .call(&IpcRequest::SetUiLess {
            session_id: game_sid,
            ui_less: true,
        })
        .unwrap();
    let mut words = Vec::new();
    for ch in "taochoule".chars() {
        let resp = client
            .call(&IpcRequest::HandleChar {
                session_id: game_sid,
                ch,
                shift_held: false,
                caret: None,
                host_hwnd: 0,
            })
            .unwrap();
        words = resp.candidates;
    }
    assert_eq!(
        words.iter().take(2).map(String::as_str).collect::<Vec<_>>(),
        ["太丑了", "太臭了"]
    );

    let shutdown = client.call(&IpcRequest::Shutdown).unwrap();
    assert_eq!(shutdown.kind, OutcomeKind::Pong);
    drop(client);
    assert!(child.wait().unwrap().success());
    assert!(PipeClient::connect(&pipe_name, 100).is_err());
}
