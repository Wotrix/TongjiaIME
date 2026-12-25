//! 后台服务线程、资产定位、异步预热、命名管道 IPC 服务器与崩溃日志钩子。

use crate::{clip_image, settings_ui, ServiceCore, TypingModels, RUNNING};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use tj_ipc::{
    accept_client, close_server_pipe, create_server_pipe, query_pipe_client_identity, read_frame,
    write_frame, IpcRequest, OutcomeKind, PIPE_NAME,
};
use tj_lm::{SlowPathReranker, SlowScorer};
use tj_session::InputSession;
use tj_userdb::UserDb;

#[inline]
pub(crate) fn locate_assets() -> Result<(PathBuf, PathBuf, PathBuf)> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));

    let env_data_dir = std::env::var_os("TJ_DATA_DIR").map(PathBuf::from);
    let mut dict_candidates = Vec::new();
    let mut lm_candidates = Vec::new();
    if let Some(ref d) = env_data_dir {
        dict_candidates.push(d.join("tongjia.tjdict"));
        lm_candidates.push(d.join("wanxiang-lts-zh-hans.gram"));
        lm_candidates.push(d.join("tons.gram"));
    }
    dict_candidates.extend([
        exe_dir.join("data").join("tongjia.tjdict"),
        exe_dir.join("tongjia.tjdict"),
        exe_dir.join("..").join("data").join("tongjia.tjdict"),
        exe_dir.join("..").join("..").join("data").join("tongjia.tjdict"),
    ]);
    lm_candidates.extend([
        exe_dir.join("data").join("wanxiang-lts-zh-hans.gram"),
        exe_dir.join("wanxiang-lts-zh-hans.gram"),
        exe_dir.join("..").join("data").join("wanxiang-lts-zh-hans.gram"),
        exe_dir
            .join("..")
            .join("..")
            .join("data")
            .join("wanxiang-lts-zh-hans.gram"),
        exe_dir.join("data").join("tons.gram"),
        exe_dir.join("tons.gram"),
        exe_dir.join("..").join("data").join("tons.gram"),
        exe_dir.join("..").join("..").join("data").join("tons.gram"),
    ]);

    let dict_path = dict_candidates
        .into_iter()
        .find(|p| p.exists())
        .context("cannot locate tongjia.tjdict")?;
    let lm_path = lm_candidates
        .into_iter()
        .find(|p| p.exists())
        .context("cannot locate language model (.gram)")?;

    let userdb_path = std::env::var_os("APPDATA")
        .map(|d| {
            let new_dir = Path::new(&d).join("Tongjia");
            let old_dir = Path::new(&d).join("TongjiaRustIME");
            if !new_dir.exists() && old_dir.exists() {
                let _ = std::fs::rename(&old_dir, &new_dir);
            }
            new_dir.join("userdb.json")
        })
        .unwrap_or_else(|| exe_dir.join("userdb.json"));

    Ok((dict_path, lm_path, userdb_path))
}

/// 独立低优先级后台初始化与预热：服务主线程先建管道实现 <30ms 极速就绪，
/// 本线程异步加载神经重排/NNLM/形码模型并热挂载到已有会话，随后预热热点 mmap 页与剪贴板清理。
pub(crate) fn spawn_background_warmup(core: Arc<ServiceCore>) {
    let _ = thread::Builder::new()
        .name("tj-warmup".into())
        .spawn(move || {
            let prefs = core.snapshot_prefs();
            // 1. 锁外构造并加载耗时的 ORT 神经模型与形码表，避免阻塞启动建管与按键热路径
            let mut loaded_models = {
                let guard = core.models.read().unwrap();
                TypingModels {
                    lm_dir: guard.lm_dir.clone(),
                    wubi_dir: guard.wubi_dir.clone(),
                    ..Default::default()
                }
            };
            loaded_models.configure(&prefs);
            if !RUNNING.load(Ordering::SeqCst) {
                return;
            }
            {
                let mut guard = core.models.write().unwrap();
                if guard.neural.is_none() {
                    guard.neural = loaded_models.neural.clone();
                }
                if guard.nnlm.is_none() {
                    guard.nnlm = loaded_models.nnlm.clone();
                }
                if guard.wubi.is_none() {
                    guard.wubi = loaded_models.wubi.clone();
                    guard.loaded_table_scheme = loaded_models.loaded_table_scheme;
                }
            }
            // 将异步加载完成的模型热挂载到服务启动早期已创建的会话
            {
                let models = core.models.read().unwrap();
                let mut map = core.sessions.lock().unwrap();
                for slot in map.values_mut() {
                    models.attach(&mut slot.session);
                }
            }
            let init_clip_pins = core.clipboard_pins.lock().unwrap().clone();
            clip_image::cleanup_unused_images(&core.clipboard_images_dir, &init_clip_pins);

            let mut cfg = core.config.clone();
            cfg.enable_en_gloss = prefs.enable_en_gloss;
            cfg.enable_u_mode = prefs.enable_u_mode;
            cfg.enable_neural_rerank = prefs.enable_neural_rerank;
            let warm_sess = InputSession::new(
                Arc::clone(&core.dict),
                Arc::clone(&core.lm),
                UserDb::in_memory(),
                cfg,
            )
            .with_neural(core.models.read().unwrap().neural.clone());
            for (sample, ctx_before) in [
                ("nihao", ""),
                ("jintiantianqizhenbucuo", ""),
                ("womingtianyaoqushanghaichishengjianbao", ""),
                ("gongshi", "敌军趁夜对阵地发起了猛烈的"),
                ("chanpnm", ""),
                ("apple", ""),
                ("umumu", ""),
            ] {
                if !RUNNING.load(Ordering::SeqCst) {
                    return;
                }
                let _ = warm_sess.query_once(sample, ctx_before);
            }
            if prefs.traditional_mode {
                let _ = tj_filter::s2t::global();
            }
        });
}

/// 独立后台防抖持久化线程：将个人词库的磁盘序列化与 fsync 彻底移出按键上屏热路径。
/// 每次上屏仅原子递增 `userdb_dirty_gen`；停顿约 1.8s 后合并落盘（持续打字最多 8s 强制落盘一次），服务退出前必定同步刷盘。
pub(crate) fn spawn_userdb_persister(core: Arc<ServiceCore>) {
    let _ = thread::Builder::new()
        .name("tj-userdb-save".into())
        .spawn(move || {
            let mut saved_gen = core.userdb_dirty_gen.load(Ordering::Acquire);
            let mut first_dirty_at: Option<std::time::Instant> = None;
            let mut last_change_at: Option<std::time::Instant> = None;
            let mut observed_gen = saved_gen;
            let mut backup_check = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while RUNNING.load(Ordering::SeqCst) {
                thread::sleep(std::time::Duration::from_millis(250));
                let cur = core.userdb_dirty_gen.load(Ordering::Acquire);
                if cur == saved_gen && std::time::Instant::now() >= backup_check {
                    backup_check = std::time::Instant::now() + std::time::Duration::from_secs(300);
                    settings_ui::backup::tick(&core);
                }
                if cur != observed_gen {
                    observed_gen = cur;
                    let now = std::time::Instant::now();
                    if first_dirty_at.is_none() {
                        first_dirty_at = Some(now);
                    }
                    last_change_at = Some(now);
                }
                if cur != saved_gen {
                    let quiet_enough = last_change_at
                        .is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(1800));
                    let max_age_reached = first_dirty_at
                        .is_some_and(|t| t.elapsed() >= std::time::Duration::from_secs(8));
                    if quiet_enough || max_age_reached {
                        core.flush_userdb_now();
                        saved_gen = cur;
                        first_dirty_at = None;
                        last_change_at = None;
                    }
                }
            }
            if core.userdb_dirty_gen.load(Ordering::Acquire) != saved_gen {
                core.flush_userdb_now();
            }
        });
}

/// 剪贴板后台抓取线程：把截图 DIB 拷贝、双线性缩放、PNG 编码写盘彻底移出候选窗 UI 主线程，避免截图后打字卡死。
pub(crate) fn spawn_clipboard_worker(core: Arc<ServiceCore>) {
    let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
    let _ = core.clip_tx.set(tx);
    let _ = thread::Builder::new()
        .name("tj-clip-worker".into())
        .spawn(move || {
            while rx.recv().is_ok() {
                if !RUNNING.load(Ordering::SeqCst) {
                    break;
                }
                core.capture_clipboard();
            }
        });
}

/// 快慢双阶段可取消神经重排后台线程：高速盲打中间前缀自动跳过神经推理，停顿 35ms 后仅对最新 `input_rev` 补跑神经精排并原地刷新候选窗。
/// 仅按需从当前模型集读取 NNLM 并计算慢路径候选分数；模型未加载时返回 None。
struct ServiceNnlmScorer {
    core: std::sync::Weak<ServiceCore>,
}

impl SlowScorer for ServiceNnlmScorer {
    fn score_batch(&self, context: &str, candidates: &[String]) -> Option<Vec<Option<f32>>> {
        let core = self.core.upgrade()?;
        let model = core.models.read().ok()?.nnlm.clone()?;
        let scores = model.score_candidates(context, candidates)?;
        Some(
            scores
                .into_iter()
                .map(|s| s.is_valid().then_some(s.norm_score))
                .collect(),
        )
    }
}

/// 端侧 NNLM 慢路径异步重排线程：80ms 防抖、按会话合并最新版本、继续敲键/上屏立即作废旧结果。
pub(crate) fn spawn_nnlm_slow_worker(core: Arc<ServiceCore>) {
    let scorer: Arc<dyn SlowScorer> = Arc::new(ServiceNnlmScorer {
        core: Arc::downgrade(&core),
    });
    let cb_core = Arc::downgrade(&core);
    let reranker = SlowPathReranker::start(
        scorer,
        std::time::Duration::from_millis(80),
        move |res| {
            if let Some(core) = cb_core.upgrade() {
                core.apply_slow_rerank_result(res);
            }
        },
    );
    if let Ok(rr) = reranker {
        let _ = core.slow_reranker.set(rr);
    }
}

/// 边打边译后台防抖调度线程：复用现有 AI 配置（DPAPI 密钥）并预留 Phase 2 本地离线 NMT 后端槽位。
pub(crate) fn spawn_translate_worker(core: Arc<ServiceCore>) {
    let weak_cfg = Arc::downgrade(&core);
    let llm_backend: Arc<dyn crate::translate::TranslateBackend> =
        Arc::new(crate::translate::LlmBackend::new(Arc::new(move || {
            let core = weak_cfg.upgrade()?;
            let prefs = core.snapshot_prefs();
            let key_path = core.prefs_dir()?.join("voice_llm_api_key.bin");
            let api_key = crate::voice::cloud::load_encrypted_api_key(&key_path);
            Some(crate::voice::llm::LlmConfig {
                base_url: prefs.voice_ai_base_url,
                api_key,
                model: prefs.voice_ai_model,
                custom_prompt: String::new(),
            })
        })));
    let nmt_backend: Arc<dyn crate::translate::TranslateBackend> =
        Arc::new(crate::translate::OfflineNmtBackend);

    let weak_cb = Arc::downgrade(&core);
    let worker = crate::translate::TranslateWorker::start(
        vec![llm_backend, nmt_backend],
        std::time::Duration::from_millis(crate::translate::DEFAULT_DEBOUNCE_MS),
        Arc::new(move |resp| {
            if let Some(c) = weak_cb.upgrade() {
                c.apply_translate_result(resp);
            }
        }),
    );
    let _ = core.translate_worker.set(worker);
}

pub(crate) fn spawn_neural_idle_worker(core: Arc<ServiceCore>) {
    let _ = thread::Builder::new()
        .name("tj-neural-idle".into())
        .spawn(move || {
            while RUNNING.load(Ordering::SeqCst) {
                thread::sleep(std::time::Duration::from_secs(15));
                let (neural, nnlm) = {
                    let models = core.models.read().unwrap();
                    (models.neural.clone(), models.nnlm.clone())
                };
                if let Some(model) = nnlm {
                    model.release_if_idle(std::time::Duration::from_secs(120));
                }
                if let Some(model) = neural {
                    model.release_if_idle(std::time::Duration::from_secs(300));
                }
            }
        });
}

pub(crate) fn serve_pipe_client(core: &Arc<ServiceCore>, pipe: windows_sys::Win32::Foundation::HANDLE) {
    let client_id = query_pipe_client_identity(pipe);
    while RUNNING.load(Ordering::SeqCst) {
        let Ok(req) = read_frame::<IpcRequest>(pipe) else {
            break;
        };
        let is_shutdown = matches!(req, IpcRequest::Shutdown);
        let resp = core.handle_request_from_client(req, Some(client_id));
        if write_frame(pipe, &resp).is_err() {
            break;
        }
        if is_shutdown && resp.kind == OutcomeKind::Pong {
            break;
        }
    }
    close_server_pipe(pipe);
}

pub(crate) fn spawn_pipe_server(core: Arc<ServiceCore>) {
    thread::spawn(move || {
        while RUNNING.load(Ordering::SeqCst) {
            let Ok(pipe) = create_server_pipe(PIPE_NAME) else {
                thread::sleep(std::time::Duration::from_millis(50));
                continue;
            };
            if accept_client(pipe).is_err() {
                close_server_pipe(pipe);
                continue;
            }
            let core_clone = Arc::clone(&core);
            let pipe_raw = pipe as usize;
            thread::spawn(move || {
                let pipe = pipe_raw as windows_sys::Win32::Foundation::HANDLE;
                serve_pipe_client(&core_clone, pipe);
            });
        }
    });
}

pub(crate) fn crash_log_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Tongjia").join("logs").join("crash.log")
}

pub(crate) fn install_crash_hook(component: &'static str) {
    std::panic::set_hook(Box::new(move |info| {
        let log_path = crash_log_path();
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(meta) = std::fs::metadata(&log_path) {
            if meta.len() > 512 * 1024 {
                let rotated = log_path.with_extension("log.1");
                let _ = std::fs::remove_file(&rotated);
                let _ = std::fs::rename(&log_path, &rotated);
            }
        }
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let line = info.location().map_or(0, |loc| loc.line());
        // Panic messages and backtraces can contain host text and user paths.
        let entry = format!("[{ts}] [{component}] {} panic line {line}\n", env!("TJ_BUILD_VERSION"));
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            use std::io::Write;
            let _ = f.write_all(entry.as_bytes());
        }
    }));
}
