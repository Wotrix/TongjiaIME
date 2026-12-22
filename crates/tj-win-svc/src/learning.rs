//! Service adapter. No filesystem, model loading, or blocking channel sends in the key path.
use anyhow::{Context, Result};
use arc_swap::ArcSwapOption;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::*},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    time::{Duration, Instant},
};
use tj_reranker::{now, Event, Model, Runtime, State, Store};
use windows_sys::Win32::{
    System::{
        SystemInformation::GetTickCount,
        Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN},
    },
    UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
};

struct Sample {
    generation: u64,
    event: Event,
    revoked: Arc<AtomicBool>,
    mature: Instant,
}
enum Message {
    Event(Sample),
    Reset(mpsc::Sender<Result<()>>),
    Backup(mpsc::Sender<Result<String>>),
    Restore(String, bool, mpsc::Sender<Result<()>>),
    Wake,
}
pub struct Undo {
    pub commit: Option<u64>,
    revoked: Arc<AtomicBool>,
}
impl Undo {
    pub fn revoke(&self) {
        self.revoked.store(true, Release)
    }
}

struct Published {
    generation: u64,
    model: Arc<Model>,
}
// 仅内存计数。关闭或重置时清空，不保存按键、候选、输入框或进程标识。
#[derive(Default)]
struct Counts {
    scope_skipped: AtomicU64,
    target_skipped: AtomicU64,
    started: AtomicU64,
    no_comparison: AtomicU64,
    queued: AtomicU64,
    discarded: AtomicU64,
    revoked: AtomicU64,
    saved: AtomicU64,
    write_failed: AtomicU64,
}

#[derive(Default)]
struct Shared {
    // Bit zero is opt-in. Any change invalidates all queued work and snapshots.
    generation: AtomicU64,
    live: ArcSwapOption<Published>,
    report: ArcSwapOption<tj_reranker::Report>,
    total: AtomicU64,
    shadow: AtomicBool,
    available: AtomicBool,
    resetting: AtomicBool,
    counts: arc_swap::ArcSwap<Counts>,
}
#[derive(Default)]
pub struct Learning {
    shared: Arc<Shared>,
    tx: Option<SyncSender<Message>>,
}
impl Learning {
    pub fn start(enabled: bool) -> Self {
        let Some(local) = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        else {
            return Self::default();
        };
        let Ok(exe) = std::env::current_exe() else {
            return Self::default();
        };
        let Some(root) = exe.parent() else {
            return Self::default();
        };
        let assets = root.join("data/reranker");
        let store = Store::new(local.join("Tongjia/reranker"));
        let shared = Arc::new(Shared::default());
        shared.generation.store(enabled as u64, Release);
        let (tx, rx) = mpsc::sync_channel(128);
        let data = shared.clone();
        let worker = std::thread::Builder::new()
            .name("tj-local-learning".into())
            .spawn(move || worker(store, assets, data, rx, idle));
        Self {
            shared,
            tx: worker.ok().map(|_| tx),
        }
    }
    pub fn generation(&self) -> u64 {
        self.shared.generation.load(Acquire)
    }
    pub fn sampling(&self) -> bool {
        self.generation() & 1 != 0
            && !self.shared.resetting.load(Acquire)
            && self.shared.available.load(Acquire)
    }
    pub fn begin(&self, scope: bool, exe: Option<&str>) -> Option<u64> {
        let generation = self.generation();
        if !self.sampling() { return None; }
        let counts = self.shared.counts.load();
        if !scope {
            counts.scope_skipped.fetch_add(1, Relaxed);
        } else if !super::selection_log::allowed(scope, exe) {
            counts.target_skipped.fetch_add(1, Relaxed);
        } else {
            counts.started.fetch_add(1, Relaxed);
            return Some(generation);
        }
        None
    }

    pub fn skipped_selection(&self, generation: u64, same_target: bool) {
        if generation & 1 != 0 && self.generation() == generation {
            let counts = self.shared.counts.load();
            let counter = if same_target { &counts.no_comparison } else { &counts.target_skipped };
            counter.fetch_add(1, Relaxed);
        }
    }

    pub fn configure(&self, enabled: bool) {
        if (self.generation() & 1 != 0) == enabled {
            return;
        }
        self.shared.available.store(false, Release);
        self.shared.live.store(None);
        self.shared.report.store(None);
        self.shared.generation.fetch_add(1, AcqRel);
        self.shared.counts.store(Arc::default());
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(Message::Wake);
        }
    }
    pub fn snapshot(&self, generation: u64) -> Option<Arc<Model>> {
        let slot = self.shared.live.load();
        slot.as_ref()
            .filter(|p| p.generation == generation)
            .map(|p| p.model.clone())
    }
    pub fn record(&self, generation: u64, event: Event, commit: Option<u64>) -> Option<Undo> {
        if generation & 1 == 0 || generation != self.generation() {
            return None;
        }
        let revoked = Arc::new(AtomicBool::new(false));
        let counts = self.shared.counts.load();
        if self.tx
            .as_ref()?
            .try_send(Message::Event(Sample {
                event,
                generation,
                revoked: revoked.clone(),
                mature: Instant::now() + Duration::from_secs(10),
            }))
            .is_err()
        {
            counts.discarded.fetch_add(1, Relaxed);
            return None;
        }
        counts.queued.fetch_add(1, Relaxed);
        Some(Undo { commit, revoked })
    }
    pub fn backup_model(&self) -> Result<String> {
        let Some(tx) = &self.tx else { return Ok(String::new()) };
        let (done, wait) = mpsc::channel();
        tx.try_send(Message::Backup(done)).map_err(|_| anyhow::anyhow!("学习线程繁忙"))?;
        wait.recv_timeout(Duration::from_secs(15))?
    }
    pub fn restore_model(&self, text: String, replace: bool) -> Result<()> {
        if self.tx.is_none() && text.is_empty() { return Ok(()) }
        let tx = self.tx.as_ref().context("学习线程不可用")?;
        let (done, wait) = mpsc::channel();
        tx.try_send(Message::Restore(text, replace, done)).map_err(|_| anyhow::anyhow!("学习线程繁忙"))?;
        wait.recv().context("恢复模型中断")?
    }
    pub fn reset_personal_reranker(&self) -> Result<()> {
        let tx = self.tx.as_ref().context("本地学习目录不可用")?;
        anyhow::ensure!(
            !self.shared.resetting.swap(true, AcqRel),
            "正在清空个人重排数据"
        );
        self.shared.generation.fetch_add(2, AcqRel);
        self.shared.counts.store(Arc::default());
        self.shared.live.store(None);
        let (done, wait) = mpsc::channel();
        if tx.send(Message::Reset(done)).is_err() {
            self.shared.resetting.store(false, Release);
            anyhow::bail!("学习线程不可用")
        }
        wait.recv_timeout(Duration::from_secs(10))??;
        Ok(())
    }
    pub fn status(&self) -> serde_json::Value {
        let gen = self.generation();
        let c = self.shared.counts.load();
        serde_json::json!({
            "diagnostics":{
                "scope_skipped":c.scope_skipped.load(Relaxed),
                "target_skipped":c.target_skipped.load(Relaxed),
                "started":c.started.load(Relaxed),
                "no_comparison":c.no_comparison.load(Relaxed),
                "queued":c.queued.load(Relaxed),
                "discarded":c.discarded.load(Relaxed),
                "revoked":c.revoked.load(Relaxed),
                "saved":c.saved.load(Relaxed),
                "write_failed":c.write_failed.load(Relaxed)
            },
            "available":self.shared.available.load(Acquire),
            "total":self.shared.total.load(Acquire),
            "shadow":self.shared.shadow.load(Acquire),
            "last_report":self.shared.report.load_full().as_deref(),
            "active":self.snapshot(gen).is_some_and(|m|m.samples!=0)
        })
    }
}
fn idle() -> u64 {
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    unsafe {
        if GetLastInputInfo(&mut info) == 0 {
            return 0;
        }
        let ms = GetTickCount().wrapping_sub(info.dwTime);
        if ms > i32::MAX as u32 {
            0
        } else {
            u64::from(ms / 1000)
        }
    }
}

fn worker(
    store: Store,
    assets: PathBuf,
    shared: Arc<Shared>,
    rx: Receiver<Message>,
    idle: fn() -> u64,
) {
    let background =
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) } != 0;
    let mut pending = VecDeque::<Sample>::new();
    let mut state = State::default();
    let mut generation = 0;
    let mut retry = Instant::now();
    let mut runtime = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(750)) {
            Ok(Message::Backup(done)) => {
                let _ = done.send(store.backup_model());
                continue;
            }
            Ok(Message::Restore(text, replace, done)) => {
                let result = (|| -> Result<()> {
                    if !text.is_empty() && runtime.is_none() {
                        runtime = Some(Runtime::open(&assets.join("lib_lightgbm.dll"))?);
                    }
                    if store.restore_model(runtime.as_ref(), &text, replace)? {
                        shared.live.store(None);
                        shared.shadow.store(false, Release);
                        shared.generation.fetch_add(2, AcqRel);
                        // Re-read the committed booster before publishing it to new sessions.
                        generation = 0;
                    }
                    Ok(())
                })();
                let _ = done.send(result);
            }
            Ok(Message::Reset(done)) => {
                pending.clear();
                shared.live.store(None);
                shared.report.store(None);
                shared.total.store(0, Release);
                shared.shadow.store(false, Release);
                shared.available.store(false, Release);
                state = State::default();
                generation = shared.generation.load(Acquire);
                let result = store.reset();
                if result.is_ok() {
                    generation = 0;
                }
                shared.resetting.store(false, Release);
                let _ = done.send(result);
                continue;
            }
            Ok(Message::Event(sample)) => {
                if pending.len() < 256 {
                    pending.push_back(sample)
                } else if sample.generation == shared.generation.load(Acquire) {
                    shared.counts.load().discarded.fetch_add(1, Relaxed);
                }
            }
            Ok(Message::Wake) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let current = shared.generation.load(Acquire);
        if shared.resetting.load(Acquire) {
            continue;
        }
        if generation != current {
            pending.retain(|s| s.generation == current);
            generation = current;
            shared.available.store(false, Release);
            if current & 1 != 0 {
                if runtime.is_none() {
                    runtime = Runtime::open(&assets.join("lib_lightgbm.dll")).ok();
                }
                if let Some(rt) = &runtime {
                    if let Ok(s) = store.state() {
                        state = s;
                        shared.report.store(state.last_report.map(Arc::new));
                        if let Some(model) = store
                            .current(rt)
                            .or_else(|| {
                                std::fs::read_to_string(assets.join("base_reranker.txt"))
                                    .ok()
                                    .and_then(|text| Model::load(rt, text, 0).ok())
                            })
                            .map(Arc::new)
                        {
                            shared
                                .live
                                .store(Some(Arc::new(Published { generation, model })));
                        }
                        shared.available.store(true, Release);
                    }
                }
            }
        }
        if current & 1 == 0 || !shared.available.load(Acquire) {
            pending.clear();
            continue;
        }
        while pending.front().is_some_and(|s| s.mature <= Instant::now()) {
            let sample = pending.pop_front().unwrap();
            let counts = shared.counts.load();
            if sample.generation != generation || generation != shared.generation.load(Acquire) {
                continue;
            }
            if sample.revoked.load(Acquire) {
                counts.revoked.fetch_add(1, Relaxed);
            } else if store.append(&mut state, &sample.event).is_err() {
                counts.write_failed.fetch_add(1, Relaxed);
                retry = Instant::now() + Duration::from_secs(60);
            } else {
                counts.saved.fetch_add(1, Relaxed);
            }
        }
        shared.total.store(state.total, Release);
        shared.shadow.store(state.shadow.is_some(), Release);
        if !background || Instant::now() < retry {
            continue;
        }
        let Some(rt) = &runtime else { continue };
        let cancel = || {
            shared.generation.load(Acquire) != generation
                || idle() < 180
                || !super::RUNNING.load(Acquire)
        };
        let live = shared.live.load_full();
        let incumbent = live
            .as_ref()
            .filter(|s| s.generation == generation)
            .map(|s| s.model.as_ref());
        let attempt = state.attempt;
        let result = store.cycle(rt, incumbent, &mut state, now(), idle(), &cancel);
        if state.attempt != attempt && shared.generation.load(Acquire) == generation {
            shared.report.store(state.last_report.map(Arc::new));
            shared.shadow.store(state.shadow.is_some(), Release);
        }
        match result {
            Ok(Some(m)) if shared.generation.load(Acquire) == generation => {
                shared.live.store(Some(Arc::new(Published {
                    generation,
                    model: Arc::new(m),
                })));
            }
            Ok(_) => {}
            Err(_) => {
                retry = Instant::now() + Duration::from_secs(60);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tj_reranker::{Row, SCHEMA, WIDTH};
    fn event(i: usize) -> Event {
        let mut rows = vec![
            Row {
                x: [0.; WIDTH],
                movable: true,
                challenge: true
            };
            3
        ];
        let gold_idx = if i.is_multiple_of(3) { 0 } else { 2 };
        rows[gold_idx].x[18] = 1.;
        Event {
            schema: SCHEMA,
            ts: i as u64 + 1,
            slow: false,
            rows,
            display: vec![0, 1, 2],
            gold_idx,
            initial: None,
        }
    }
    fn until(p: impl Fn() -> bool) {
        let start = Instant::now();
        while !p() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "worker timed out"
            );
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    #[test]
    fn ranking_v3_private_scopes_and_real_selection_journal() {
        let Some(core) = crate::session_tests::test_core() else { return };
        let path = std::env::temp_dir().join(format!("tj-sample-{}-{}", std::process::id(), now()));
        let store = Store::new(path.clone());
        let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/reranker").canonicalize().unwrap();
        let (tx, rx) = mpsc::sync_channel(8);
        let shared = Arc::new(Shared::default());
        let data = shared.clone();
        let worker = std::thread::spawn(move || worker(store, assets, data, rx, || 0));
        let service = Learning { shared, tx: Some(tx) };
        assert!(service.begin(true, Some("editor.exe")).is_none());
        service.configure(true);
        until(|| service.sampling());
        assert!(service.begin(false, Some("editor.exe")).is_none());
        assert!(service.begin(true, None).is_none());
        let generation = service.begin(true, Some("editor.exe")).unwrap();
        let mut session = crate::InputSession::new(
            core.dict.clone(), core.lm.clone(), crate::UserDb::in_memory(), crate::EngineConfig::default(),
        );
        session.set_local_ranker(service.snapshot(generation), 7);
        for ch in "gongshi".chars() { session.handle_char(ch, false); }
        let sample = session.selection_event(1).unwrap();
        assert!(sample.valid());
        assert!(matches!(session.select_candidate(1), crate::KeyOutcome::Commit(_)));
        service.record(generation, sample.clone(), session.undo_id()).unwrap().revoke();
        service.record(generation, sample, session.undo_id()).unwrap();
        assert_eq!(service.status()["total"], 0);
        std::thread::sleep(Duration::from_secs(10));
        until(|| service.status()["total"] == 1);
        let stats = service.status();
        let d = &stats["diagnostics"];
        for (key, expected) in [
            ("scope_skipped", 1), ("target_skipped", 1), ("started", 1),
            ("queued", 2), ("saved", 1), ("revoked", 1), ("write_failed", 0),
        ] {
            assert_eq!(d[key], expected, "{key}");
        }
        assert!(!stats.to_string().contains("editor.exe"));
        service.reset_personal_reranker().unwrap();
        assert_eq!(service.status()["diagnostics"]["saved"], 0);
        drop(service);
        worker.join().unwrap();
        std::fs::remove_dir(path).unwrap();
    }

    #[test]
    fn journal_shadow_publish_toggle_undo_and_reset() {
        let dir = std::env::temp_dir().join(format!("tj-service-{}-{}", std::process::id(), now()));
        let store = Store::new(dir.clone());
        let mut s = State::default();
        for i in 0..500 {
            store.append(&mut s, &event(i)).unwrap();
        }
        let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/reranker")
            .canonicalize()
            .unwrap();
        let (tx, rx) = mpsc::sync_channel(128);
        let shared = Arc::new(Shared::default());
        let data = shared.clone();
        let thread = std::thread::spawn(move || worker(store, assets, data, rx, || 200));
        let service = Learning {
            shared,
            tx: Some(tx),
        };
        assert!(service.record(0, event(501), None).is_none());
        service.configure(true);
        until(|| service.shared.shadow.load(Acquire));
        assert!(service.snapshot(1).is_none());
        let send = |i, discard| {
            service
                .tx
                .as_ref()
                .unwrap()
                .send(Message::Event(Sample {
                    event: event(i),
                    generation: 1,
                    revoked: Arc::new(AtomicBool::new(discard)),
                    mature: Instant::now(),
                }))
                .unwrap()
        };
        send(500, true);
        for i in 500..600 {
            send(i, false)
        }
        until(|| service.snapshot(1).is_some());
        let held = service.snapshot(1).unwrap();
        assert_eq!(service.shared.total.load(Acquire), 600);
        assert_eq!(held.samples, 500);
        assert_eq!(service.status()["last_report"]["n"], 100);
        let undo = service.record(1, event(601), Some(23)).unwrap();
        undo.revoke();
        assert!(undo.revoked.load(Acquire));
        service.configure(false);
        assert!(!service.sampling());
        assert!(service.snapshot(2).is_none());
        service.configure(true);
        until(|| service.snapshot(3).is_some());
        service.record(3, event(602), Some(24)).unwrap();
        service.reset_personal_reranker().unwrap();
        assert!(service.status()["last_report"].is_null());
        assert!(service.snapshot(service.generation()).is_none());
        assert!(service.record(3, event(603), None).is_none());
        assert_eq!(held.order(&event(1).rows, false, false).unwrap(), [0, 2, 1]);
        drop(service);
        thread.join().unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
