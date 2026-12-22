//! Async, debounced, coalescing slow-path rerank queue.
//!
//! The worker never blocks the typing thread: `schedule` only updates the latest
//! request id (generation id) for a session and sends a request into a channel.
//! Requests are debounced per session, coalesced to the newest generation, and
//! results are dropped if a newer request id (or cancel/invalidate) arrived while
//! waiting or inferring. Callers typically pass their monotonic input revision as
//! `request_id`, so typing/committing during inference invalidates the old result.

use rustc_hash::FxHashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub trait SlowScorer: Send + Sync {
    /// Returns per-candidate normalized NNLM scores; `None` entries mean invalid/unavailable.
    fn score_batch(&self, context: &str, candidates: &[String]) -> Option<Vec<Option<f32>>>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct SlowRerankRequest {
    pub session_id: u64,
    /// Monotonic generation/request id per session; stale results are discarded.
    pub request_id: u64,
    pub context: String,
    pub candidates: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SlowRerankResult {
    pub session_id: u64,
    /// Generation/request id echoed from the request; callbacks must compare it
    /// against the session's current generation before touching the UI.
    pub request_id: u64,
    pub candidates: Vec<String>,
    pub scores: Vec<Option<f32>>,
}

enum SlowCommand {
    Request(SlowRerankRequest),
    Shutdown,
}

type LatestMap = Arc<Mutex<FxHashMap<u64, u64>>>;

fn is_current(latest: &LatestMap, session_id: u64, request_id: u64) -> bool {
    latest
        .lock()
        .map(|m| m.get(&session_id).copied() == Some(request_id))
        .unwrap_or(false)
}

pub struct SlowPathReranker {
    tx: Sender<SlowCommand>,
    latest: LatestMap,
    thread: Option<JoinHandle<()>>,
}

impl SlowPathReranker {
    pub fn start<F>(
        scorer: Arc<dyn SlowScorer>,
        debounce: Duration,
        on_result: F,
    ) -> std::io::Result<Self>
    where
        F: Fn(SlowRerankResult) + Send + 'static,
    {
        let (tx, rx) = mpsc::channel::<SlowCommand>();
        let latest: LatestMap = Arc::new(Mutex::new(FxHashMap::default()));
        let worker_latest = latest.clone();
        let thread = thread::Builder::new()
            .name("tj-nnlm-slow".into())
            .spawn(move || worker_loop(scorer, debounce, worker_latest, rx, on_result))?;
        Ok(Self {
            tx,
            latest,
            thread: Some(thread),
        })
    }

    /// Queue the newest snapshot for this session. Older pending requests are coalesced.
    pub fn schedule(&self, request: SlowRerankRequest) {
        if request.candidates.is_empty() {
            return;
        }
        if let Ok(mut latest) = self.latest.lock() {
            latest.insert(request.session_id, request.request_id);
        }
        let _ = self.tx.send(SlowCommand::Request(request));
    }

    /// Drop any pending/in-flight result for request ids `<= request_id`.
    pub fn invalidate(&self, session_id: u64, request_id: u64) {
        let next = request_id.saturating_add(1);
        if let Ok(mut latest) = self.latest.lock() {
            latest
                .entry(session_id)
                .and_modify(|v| *v = (*v).max(next))
                .or_insert(next);
        }
    }

    /// Drop any pending/in-flight result for the session (e.g. after commit or focus change).
    pub fn cancel(&self, session_id: u64) {
        if let Ok(mut latest) = self.latest.lock() {
            latest.remove(&session_id);
        }
    }
}

impl Drop for SlowPathReranker {
    fn drop(&mut self) {
        let _ = self.tx.send(SlowCommand::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn worker_loop<F>(
    scorer: Arc<dyn SlowScorer>,
    debounce: Duration,
    latest: LatestMap,
    rx: Receiver<SlowCommand>,
    on_result: F,
) where
    F: Fn(SlowRerankResult) + Send + 'static,
{
    let mut pending: FxHashMap<u64, (Instant, SlowRerankRequest)> = FxHashMap::default();
    loop {
        let now = Instant::now();
        let next_due = pending.values().map(|(due, _)| *due).min();
        let timeout = next_due.map(|due| due.saturating_duration_since(now));
        let cmd = match timeout {
            Some(t) => match rx.recv_timeout(t) {
                Ok(cmd) => Some(cmd),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => break,
            },
        };

        if let Some(cmd) = cmd {
            match cmd {
                SlowCommand::Shutdown => break,
                SlowCommand::Request(req) => {
                    if is_current(&latest, req.session_id, req.request_id) {
                        let due = Instant::now() + debounce;
                        pending.insert(req.session_id, (due, req));
                    }
                }
            }
            continue;
        }

        let now = Instant::now();
        let mut due: Vec<(Instant, u64)> = pending
            .iter()
            .filter(|(_, (due, _))| *due <= now)
            .map(|(sid, (due, _))| (*due, *sid))
            .collect();
        due.sort_by_key(|(due, _)| *due);
        'request: for (_, session_id) in due {
            let Some((_, req)) = pending.remove(&session_id) else {
                continue;
            };
            if !is_current(&latest, req.session_id, req.request_id) {
                continue;
            }
            let mut scores = Vec::with_capacity(req.candidates.len());
            for batch in req.candidates.chunks(4) {
                if !is_current(&latest, req.session_id, req.request_id) {
                    continue 'request;
                }
                let Some(values) = scorer.score_batch(&req.context, batch) else {
                    continue 'request;
                };
                if values.len() != batch.len() { continue 'request; }
                scores.extend(values);
            }
            if !is_current(&latest, req.session_id, req.request_id) {
                continue;
            }
            on_result(SlowRerankResult {
                session_id: req.session_id,
                request_id: req.request_id,
                candidates: req.candidates,
                scores,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RecordingScorer {
        calls: Arc<Mutex<Vec<(String, Vec<String>)>>>,
        started: Option<Sender<String>>,
        delay: Duration,
    }

    impl SlowScorer for RecordingScorer {
        fn score_batch(&self, context: &str, candidates: &[String]) -> Option<Vec<Option<f32>>> {
            if let Some(tx) = &self.started {
                let _ = tx.send(candidates.join(","));
            }
            if !self.delay.is_zero() {
                thread::sleep(self.delay);
            }
            self.calls
                .lock()
                .unwrap()
                .push((context.to_string(), candidates.to_vec()));
            Some(
                candidates
                    .iter()
                    .enumerate()
                    .map(|(i, _)| Some(-(i as f32)))
                    .collect(),
            )
        }
    }

    fn req(session: u64, request_id: u64, cand: &str) -> SlowRerankRequest {
        SlowRerankRequest {
            session_id: session,
            request_id,
            context: "ctx".into(),
            candidates: vec![cand.to_string()],
        }
    }

    #[test]
    fn debounce_coalesces_to_latest_revision() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let scorer = Arc::new(RecordingScorer {
            calls: calls.clone(),
            started: None,
            delay: Duration::ZERO,
        });
        let (tx, rx) = mpsc::channel();
        let handle = SlowPathReranker::start(scorer, Duration::from_millis(40), move |res| {
            let _ = tx.send(res);
        })
        .unwrap();
        handle.schedule(req(1, 1, "old"));
        handle.schedule(req(1, 2, "new"));
        let res = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(res.request_id, 2);
        assert_eq!(res.candidates, vec!["new".to_string()]);
        assert_eq!(res.scores, vec![Some(0.0)]);
        thread::sleep(Duration::from_millis(90));
        assert!(rx.try_recv().is_err());
        assert_eq!(calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn invalidate_and_cancel_drop_pending_work() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let started_count = Arc::new(AtomicUsize::new(0));
        let scorer = Arc::new(RecordingScorer {
            calls: calls.clone(),
            started: None,
            delay: Duration::ZERO,
        });
        let (tx, rx) = mpsc::channel();
        let handle = SlowPathReranker::start(scorer, Duration::from_millis(30), move |res| {
            let _ = tx.send(res);
        })
        .unwrap();
        handle.schedule(req(7, 10, "a"));
        handle.invalidate(7, 10);
        thread::sleep(Duration::from_millis(80));
        assert!(rx.try_recv().is_err());
        assert_eq!(started_count.load(Ordering::SeqCst), 0);

        handle.schedule(req(7, 11, "b"));
        handle.cancel(7);
        thread::sleep(Duration::from_millis(80));
        assert!(rx.try_recv().is_err());
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn newer_revision_during_inference_discards_stale_result() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (started_tx, started_rx) = mpsc::channel();
        let scorer = Arc::new(RecordingScorer {
            calls: calls.clone(),
            started: Some(started_tx),
            delay: Duration::from_millis(80),
        });
        let (tx, rx) = mpsc::channel();
        let handle = SlowPathReranker::start(scorer, Duration::from_millis(10), move |res| {
            let _ = tx.send(res);
        })
        .unwrap();
        handle.schedule(req(3, 1, "slow"));
        let first = started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(first, "slow");
        handle.schedule(req(3, 2, "fast"));
        let res = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(res.request_id, 2);
        assert_eq!(res.candidates, vec!["fast".to_string()]);
        thread::sleep(Duration::from_millis(120));
        assert!(rx.try_recv().is_err());
        let recorded = calls.lock().unwrap().clone();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].1, vec!["slow".to_string()]);
        assert_eq!(recorded[1].1, vec!["fast".to_string()]);
    }

    #[test]
    fn cancel_during_inference_discards_stale_request_id() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (started_tx, started_rx) = mpsc::channel();
        let scorer = Arc::new(RecordingScorer {
            calls: calls.clone(),
            started: Some(started_tx),
            delay: Duration::from_millis(60),
        });
        let (tx, rx) = mpsc::channel();
        let handle = SlowPathReranker::start(scorer, Duration::from_millis(5), move |res| {
            let _ = tx.send(res);
        })
        .unwrap();
        let mut old = req(4, 7, "inflight");
        old.candidates = vec!["inflight".to_string(); 8];
        handle.schedule(old);
        let started = started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(started, "inflight,inflight,inflight,inflight");
        // Commit / focus change while inference is running must invalidate the result.
        handle.cancel(4);
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        assert_eq!(calls.lock().unwrap().len(), 1);

        // A fresh generation id after cancel is accepted normally.
        handle.schedule(req(4, 8, "fresh"));
        let res = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(res.request_id, 8);
        assert_eq!(res.candidates, vec!["fresh".to_string()]);
    }

    #[test]
    fn invalidate_old_id_keeps_newer_inflight_result() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let scorer = Arc::new(RecordingScorer {
            calls: calls.clone(),
            started: None,
            delay: Duration::ZERO,
        });
        let (tx, rx) = mpsc::channel();
        let handle = SlowPathReranker::start(scorer, Duration::from_millis(10), move |res| {
            let _ = tx.send(res);
        })
        .unwrap();
        handle.schedule(req(6, 5, "newer"));
        handle.invalidate(6, 2);
        let res = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(res.request_id, 5);
        assert_eq!(res.candidates, vec!["newer".to_string()]);
    }
}
