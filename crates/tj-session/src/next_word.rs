//! Next-word prediction after commit: user bigram + static association pool, optionally
//! reranked by the end-side NNLM, with punctuation/duplicate/blocked-word filtering and
//! foreground application policy (Code editors suppress generic chat associations and
//! downweight or block NNLM reranking).

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tj_core::AppDomain;
use tj_lm::{GramLm, NeuralReranker, NnlmModel, NnlmScore};
use tj_userdb::UserDb;

use crate::assoc;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NextWordPolicy {
    /// Baseline candidate pool size fed into NNLM rerank (before truncating to `limit`).
    pub pool_size: usize,
    /// NNLM blend weight in General/Chat.
    pub nnlm_weight: f64,
    /// NNLM blend weight in Code editors (downweighted).
    pub code_nnlm_weight: f64,
    /// Disable static association table in Code editors (keep personal bigrams only).
    pub code_block_static: bool,
    /// Disable NNLM reranking entirely in Code editors.
    pub code_block_nnlm: bool,
    /// Drop candidates whose normalized NNLM log-prob is below this threshold.
    pub min_nnlm_score: f32,
    /// Additive boost for candidates that came from the user's bigram history.
    pub user_boost: f64,
    /// Maximum candidate character length.
    pub max_chars: usize,
}

impl Default for NextWordPolicy {
    fn default() -> Self {
        Self {
            pool_size: 24,
            nnlm_weight: 0.45,
            code_nnlm_weight: 0.10,
            code_block_static: true,
            code_block_nnlm: false,
            min_nnlm_score: -12.0,
            user_boost: 0.20,
            max_chars: 16,
        }
    }
}

impl NextWordPolicy {
    pub fn effective_nnlm_weight(&self, app_domain: AppDomain) -> f64 {
        let in_code = app_domain == AppDomain::Code;
        if in_code && self.code_block_nnlm {
            return 0.0;
        }
        let w = if in_code {
            self.code_nnlm_weight
        } else {
            self.nnlm_weight
        };
        w.clamp(0.0, 1.0)
    }
}

fn is_acceptable(cand: &str, prev_trimmed: &str, userdb: &UserDb, max_chars: usize) -> bool {
    if cand.is_empty() || cand.chars().count() > max_chars {
        return false;
    }
    if cand.chars().any(|c| c.is_control()) {
        return false;
    }
    let first = cand.chars().next();
    let last = cand.chars().last();
    let allowed_inner_tech = |c: char| matches!(c, '+' | '#' | '.' | '-' | '_');
    if !first.is_some_and(char::is_alphanumeric)
        || !last.is_some_and(|c| c.is_alphanumeric() || matches!(c, '+' | '#'))
        || cand
            .chars()
            .any(|c| !c.is_alphanumeric() && !allowed_inner_tech(c))
    {
        return false;
    }
    // Do not suggest a word that is already present in the preceding context.
    if prev_trimmed.contains(cand) {
        return false;
    }
    if userdb.is_blocked("*", cand) {
        return false;
    }
    true
}

fn filter_pool(
    raw: Vec<String>,
    prev_trimmed: &str,
    userdb: &UserDb,
    max_chars: usize,
    limit: usize,
) -> Vec<String> {
    let mut out = Vec::with_capacity(limit.min(raw.len()));
    let mut seen: HashSet<String> = HashSet::new();
    for item in raw {
        let cand = item.trim();
        if !is_acceptable(cand, prev_trimmed, userdb, max_chars) {
            continue;
        }
        if !seen.insert(cand.to_string()) {
            continue;
        }
        out.push(cand.to_string());
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn rerank_with_scores(
    pool: Vec<String>,
    user_set: &HashSet<String>,
    scores: &[NnlmScore],
    weight: f64,
    policy: &NextWordPolicy,
    limit: usize,
) -> Vec<String> {
    if pool.len() != scores.len() || weight <= 0.0 {
        let mut out = pool;
        out.truncate(limit);
        return out;
    }
    let mut low = f32::INFINITY;
    let mut high = f32::NEG_INFINITY;
    for s in scores {
        if s.is_valid() {
            low = low.min(s.norm_score);
            high = high.max(s.norm_score);
        }
    }
    if !low.is_finite() || !high.is_finite() {
        let mut out = pool;
        out.truncate(limit);
        return out;
    }
    let range = (high - low) as f64;
    let n = pool.len();
    let mut ranked: Vec<(f64, usize)> = Vec::with_capacity(n);
    let mut fallback: Vec<(f64, usize)> = Vec::with_capacity(n);
    for (idx, cand) in pool.iter().enumerate() {
        let s = scores.get(idx).copied().unwrap_or(NnlmScore::EMPTY);
        let prior = if n <= 1 {
            1.0
        } else {
            1.0 - (idx as f64) / ((n - 1) as f64)
        };
        let user_bonus = if user_set.contains(cand) {
            policy.user_boost
        } else {
            0.0
        };
        let valid = s.is_valid();
        let blended = if valid && range > 1e-6 {
            let unit = ((s.norm_score - low) as f64 / range).clamp(0.0, 1.0);
            (1.0 - weight) * prior + weight * unit + user_bonus
        } else if valid {
            (1.0 - weight) * prior + weight * 0.5 + user_bonus
        } else {
            prior + user_bonus
        };
        fallback.push((blended, idx));
        if valid && s.norm_score < policy.min_nnlm_score {
            continue;
        }
        ranked.push((blended, idx));
    }
    if ranked.is_empty() {
        ranked = fallback;
    }
    ranked.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    ranked
        .into_iter()
        .take(limit)
        .filter_map(|(_, idx)| pool.get(idx).cloned())
        .collect()
}

/// Baseline candidate pool and rerank settings prepared on the typing thread.
/// NNLM scoring may run asynchronously on a worker thread using this snapshot.
#[derive(Debug, Clone)]
pub struct NextWordPlan {
    prev_text: String,
    pool: Vec<String>,
    user_words: Vec<String>,
    app_domain: AppDomain,
    policy: NextWordPolicy,
    limit: usize,
}

impl NextWordPlan {
    pub fn prev_text(&self) -> &str {
        &self.prev_text
    }

    pub fn pool(&self) -> &[String] {
        &self.pool
    }
}

pub struct NextWordPredictor;

impl NextWordPredictor {
    pub fn predict(
        prev_text: &str,
        lm: &GramLm,
        userdb: &UserDb,
        traditional_mode: bool,
        nnlm: Option<&NnlmModel>,
        app_domain: AppDomain,
        limit: usize,
    ) -> Vec<String> {
        Self::predict_with_policy(
            prev_text,
            lm,
            userdb,
            traditional_mode,
            nnlm,
            app_domain,
            limit,
            NextWordPolicy::default(),
        )
    }

    /// Build the cheap baseline pool (user bigram + static associations + post filters).
    /// No NNLM inference happens here, so this is safe on the typing thread.
    pub fn build_plan(
        prev_text: &str,
        lm: &GramLm,
        userdb: &UserDb,
        traditional_mode: bool,
        app_domain: AppDomain,
        limit: usize,
    ) -> Option<NextWordPlan> {
        Self::build_plan_with_policy(
            prev_text,
            lm,
            userdb,
            traditional_mode,
            app_domain,
            limit,
            NextWordPolicy::default(),
        )
    }

    pub fn build_plan_with_policy(
        prev_text: &str,
        lm: &GramLm,
        userdb: &UserDb,
        traditional_mode: bool,
        app_domain: AppDomain,
        limit: usize,
        policy: NextWordPolicy,
    ) -> Option<NextWordPlan> {
        let trimmed = prev_text.trim();
        if trimmed.is_empty() || limit == 0 {
            return None;
        }
        let pool_limit = policy.pool_size.max(limit.saturating_mul(3)).max(limit);
        let in_code = app_domain == AppDomain::Code;
        let block_static = in_code && policy.code_block_static;

        let user_words =
            assoc::user_bigram_candidates(trimmed, userdb, traditional_mode, pool_limit);
        let raw_pool = if block_static {
            user_words.clone()
        } else {
            assoc::predict_next_words(trimmed, lm, userdb, traditional_mode, pool_limit)
        };
        let pool = filter_pool(raw_pool, trimmed, userdb, policy.max_chars, pool_limit);
        if pool.is_empty() {
            return None;
        }
        Some(NextWordPlan {
            prev_text: trimmed.to_string(),
            pool,
            user_words,
            app_domain,
            policy,
            limit,
        })
    }

    /// Apply optional NNLM scores to a prepared plan. Returns `(predictions, used_nnlm)`.
    pub fn resolve_plan(plan: &NextWordPlan, scores: Option<&[NnlmScore]>) -> (Vec<String>, bool) {
        let weight = plan.policy.effective_nnlm_weight(plan.app_domain);
        if let Some(scores) = scores {
            if weight > 0.0 && scores.len() == plan.pool.len() {
                let user_set: HashSet<String> = plan.user_words.iter().cloned().collect();
                let out = rerank_with_scores(
                    plan.pool.clone(),
                    &user_set,
                    scores,
                    weight,
                    &plan.policy,
                    plan.limit,
                );
                return (out, true);
            }
        }
        let user_set: HashSet<&str> = plan.user_words.iter().map(String::as_str).collect();
        let mut out = plan.pool.clone();
        // Keep personal bigram suggestions ahead of generic static associations.
        out.sort_by_key(|cand| {
            if user_set.contains(cand.as_str()) {
                0u8
            } else {
                1u8
            }
        });
        out.truncate(plan.limit);
        (out, false)
    }

    pub fn predict_with_policy(
        prev_text: &str,
        lm: &GramLm,
        userdb: &UserDb,
        traditional_mode: bool,
        nnlm: Option<&NnlmModel>,
        app_domain: AppDomain,
        limit: usize,
        policy: NextWordPolicy,
    ) -> Vec<String> {
        let Some(plan) = Self::build_plan_with_policy(
            prev_text,
            lm,
            userdb,
            traditional_mode,
            app_domain,
            limit,
            policy,
        ) else {
            return Vec::new();
        };
        let weight = plan.policy.effective_nnlm_weight(plan.app_domain);
        let scores = match nnlm {
            Some(model) if weight > 0.0 => model.score_candidates(&plan.prev_text, &plan.pool),
            _ => None,
        };
        Self::resolve_plan(&plan, scores.as_deref()).0
    }

    /// 通用端侧打分器预测入口：直接复用常驻 8×448 `NeuralReranker`（或 `NnlmModel`）
    /// 对候选池做语境重排与低分过滤，代码编辑器场景自动降权且不引入静态闲聊表。
    pub fn predict_with_scorer<S: NextWordScorer + ?Sized>(
        prev_text: &str,
        lm: &GramLm,
        userdb: &UserDb,
        traditional_mode: bool,
        scorer: Option<&S>,
        app_domain: AppDomain,
        limit: usize,
        policy: NextWordPolicy,
    ) -> Vec<String> {
        let Some(plan) = Self::build_plan_with_policy(
            prev_text,
            lm,
            userdb,
            traditional_mode,
            app_domain,
            limit,
            policy,
        ) else {
            return Vec::new();
        };
        let weight = plan.policy.effective_nnlm_weight(plan.app_domain);
        let scores = match scorer {
            Some(model) if weight > 0.0 => model.score_next(&plan.prev_text, &plan.pool),
            _ => None,
        };
        Self::resolve_plan(&plan, scores.as_deref()).0
    }
}

/// Async NNLM scoring backend for next-word prediction.
pub trait NextWordScorer: Send + Sync {
    fn score_next(&self, prev_text: &str, pool: &[String]) -> Option<Vec<NnlmScore>>;
}

impl NextWordScorer for NnlmModel {
    fn score_next(&self, prev_text: &str, pool: &[String]) -> Option<Vec<NnlmScore>> {
        self.score_candidates(prev_text, pool)
    }
}

impl NextWordScorer for NeuralReranker {
    fn score_next(&self, prev_text: &str, pool: &[String]) -> Option<Vec<NnlmScore>> {
        if pool.is_empty() {
            return Some(Vec::new());
        }
        let refs: Vec<&str> = pool.iter().map(String::as_str).collect();
        let (cond, prior) = self.score_with_prior(prev_text, &refs)?;
        if cond.len() != pool.len() || prior.len() != pool.len() {
            return None;
        }
        let mut out = Vec::with_capacity(pool.len());
        for ((c, p), w) in cond.into_iter().zip(prior).zip(pool.iter()) {
            let tokens = w.chars().count().max(1);
            if !c.is_finite() {
                out.push(NnlmScore::EMPTY);
                continue;
            }
            let pmi = if p.is_finite() {
                (c - p).clamp(-2.0, 3.0)
            } else {
                0.0
            };
            // 结合条件逐字对数概率与温和 PMI 语境增益，避免高频泛词霸占续写首位
            let norm = (c + 0.25 * pmi) as f32;
            out.push(NnlmScore {
                log_prob: (c * tokens as f64) as f32,
                norm_score: norm,
                token_count: tokens as u32,
            });
        }
        Some(out)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NextWordResult {
    pub session_id: u64,
    pub request_id: u64,
    pub predictions: Vec<String>,
    pub used_nnlm: bool,
}

enum NextWordCommand {
    Request {
        session_id: u64,
        request_id: u64,
        plan: NextWordPlan,
    },
    Shutdown,
}

type LatestMap = Arc<Mutex<HashMap<u64, u64>>>;

fn is_current(latest: &LatestMap, session_id: u64, request_id: u64) -> bool {
    latest
        .lock()
        .map(|m| m.get(&session_id).copied() == Some(request_id))
        .unwrap_or(false)
}

/// Non-blocking next-word NNLM queue. Baseline pool is prepared before scheduling;
/// only NNLM scoring runs here. Rapid commits coalesce per session and stale
/// request ids (typing continues / focus change) are dropped before callback.
pub struct NextWordReranker {
    tx: Sender<NextWordCommand>,
    latest: LatestMap,
    thread: Option<JoinHandle<()>>,
}

impl NextWordReranker {
    pub fn start<F>(
        scorer: Arc<dyn NextWordScorer>,
        debounce: Duration,
        on_result: F,
    ) -> std::io::Result<Self>
    where
        F: Fn(NextWordResult) + Send + 'static,
    {
        let (tx, rx) = mpsc::channel::<NextWordCommand>();
        let latest: LatestMap = Arc::new(Mutex::new(HashMap::new()));
        let worker_latest = latest.clone();
        let thread = thread::Builder::new()
            .name("tj-nnlm-nextword".into())
            .spawn(move || worker_loop(scorer, debounce, worker_latest, rx, on_result))?;
        Ok(Self {
            tx,
            latest,
            thread: Some(thread),
        })
    }

    /// Queue a next-word request. Only the newest request id per session wins.
    pub fn schedule(&self, session_id: u64, request_id: u64, plan: NextWordPlan) {
        if plan.pool.is_empty() {
            return;
        }
        if let Ok(mut latest) = self.latest.lock() {
            latest.insert(session_id, request_id);
        }
        let _ = self.tx.send(NextWordCommand::Request {
            session_id,
            request_id,
            plan,
        });
    }

    /// Drop any pending/in-flight next-word result with request id `<= request_id`.
    pub fn invalidate(&self, session_id: u64, request_id: u64) {
        let next = request_id.saturating_add(1);
        if let Ok(mut latest) = self.latest.lock() {
            latest
                .entry(session_id)
                .and_modify(|v| *v = (*v).max(next))
                .or_insert(next);
        }
    }

    pub fn cancel(&self, session_id: u64) {
        if let Ok(mut latest) = self.latest.lock() {
            latest.insert(session_id, u64::MAX);
        }
    }
}

impl Drop for NextWordReranker {
    fn drop(&mut self) {
        let _ = self.tx.send(NextWordCommand::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn worker_loop<F>(
    scorer: Arc<dyn NextWordScorer>,
    debounce: Duration,
    latest: LatestMap,
    rx: Receiver<NextWordCommand>,
    on_result: F,
) where
    F: Fn(NextWordResult) + Send + 'static,
{
    let mut pending: HashMap<u64, (Instant, u64, NextWordPlan)> = HashMap::new();
    loop {
        let now = Instant::now();
        let next_due = pending.values().map(|(due, _, _)| *due).min();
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
                NextWordCommand::Shutdown => break,
                NextWordCommand::Request {
                    session_id,
                    request_id,
                    plan,
                } => {
                    if is_current(&latest, session_id, request_id) {
                        let due = Instant::now() + debounce;
                        pending.insert(session_id, (due, request_id, plan));
                    }
                }
            }
            continue;
        }

        let now = Instant::now();
        let mut due: Vec<(Instant, u64)> = pending
            .iter()
            .filter(|(_, (due, _, _))| *due <= now)
            .map(|(sid, (due, _, _))| (*due, *sid))
            .collect();
        due.sort_by_key(|(due, _)| *due);
        for (_, session_id) in due {
            let Some((_, request_id, plan)) = pending.remove(&session_id) else {
                continue;
            };
            if !is_current(&latest, session_id, request_id) {
                continue;
            }
            let scores = scorer.score_next(&plan.prev_text, &plan.pool);
            if !is_current(&latest, session_id, request_id) {
                continue;
            }
            let (predictions, used_nnlm) =
                NextWordPredictor::resolve_plan(&plan, scores.as_deref());
            on_result(NextWordResult {
                session_id,
                request_id,
                predictions,
                used_nnlm,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_punctuation_duplicates_blocked_and_overlong() {
        let mut db = UserDb::in_memory();
        db.block_word("*", "坏词");
        let raw = vec![
            "。".to_string(),
            "好的".to_string(),
            "好的".to_string(),
            "天气".to_string(),
            "坏词".to_string(),
            "这是一段超过上限的很长很长的候选词语".to_string(),
            "明天".to_string(),
        ];
        let out = filter_pool(raw, "今天天气", &db, 8, 10);
        assert_eq!(out, vec!["好的".to_string(), "明天".to_string()]);
    }

    #[test]
    fn filters_context_duplicates_and_inner_punctuation() {
        let db = UserDb::in_memory();
        let raw = vec![
            "天气".to_string(),
            "今天".to_string(),
            "好的。".to_string(),
            "hello!".to_string(),
            "明天".to_string(),
        ];
        let out = filter_pool(raw, "今天天气", &db, 8, 10);
        assert_eq!(out, vec!["明天".to_string()]);
    }

    #[test]
    fn nnlm_rerank_blends_with_baseline_prior() {
        let pool = vec![
            "旧候选".to_string(),
            "新候选".to_string(),
            "用户词".to_string(),
        ];
        let scores = vec![
            NnlmScore {
                log_prob: -16.0,
                norm_score: -8.0,
                token_count: 2,
            },
            NnlmScore {
                log_prob: -2.0,
                norm_score: -1.0,
                token_count: 2,
            },
            NnlmScore {
                log_prob: -18.0,
                norm_score: -9.0,
                token_count: 2,
            },
        ];
        let user_set: HashSet<String> = ["用户词".to_string()].into_iter().collect();
        let policy = NextWordPolicy::default();
        let out = rerank_with_scores(pool, &user_set, &scores, 0.45, &policy, 3);
        assert_eq!(
            out,
            vec![
                "新候选".to_string(),
                "旧候选".to_string(),
                "用户词".to_string()
            ]
        );
    }

    #[test]
    fn low_nnlm_score_threshold_drops_bad_candidates() {
        let pool = vec!["保留".to_string(), "剔除".to_string()];
        let scores = vec![
            NnlmScore {
                log_prob: -2.0,
                norm_score: -1.0,
                token_count: 2,
            },
            NnlmScore {
                log_prob: -40.0,
                norm_score: -20.0,
                token_count: 2,
            },
        ];
        let policy = NextWordPolicy::default();
        let out = rerank_with_scores(pool, &HashSet::new(), &scores, 0.45, &policy, 2);
        assert_eq!(out, vec!["保留".to_string()]);
    }

    #[test]
    fn code_policy_can_block_nnlm_and_downweight() {
        let policy = NextWordPolicy::default();
        assert_eq!(policy.effective_nnlm_weight(AppDomain::General), 0.45);
        assert_eq!(policy.effective_nnlm_weight(AppDomain::Chat), 0.45);
        assert_eq!(policy.effective_nnlm_weight(AppDomain::Code), 0.10);
        let mut blocked = policy;
        blocked.code_block_nnlm = true;
        assert_eq!(blocked.effective_nnlm_weight(AppDomain::Code), 0.0);
        assert_eq!(blocked.effective_nnlm_weight(AppDomain::General), 0.45);
    }

    struct FakeNextWordScorer {
        calls: Arc<Mutex<Vec<(String, Vec<String>)>>>,
        started: Option<Sender<String>>,
        delay: Duration,
    }

    impl NextWordScorer for FakeNextWordScorer {
        fn score_next(&self, prev_text: &str, pool: &[String]) -> Option<Vec<NnlmScore>> {
            if let Some(tx) = &self.started {
                let _ = tx.send(pool.join(","));
            }
            if !self.delay.is_zero() {
                thread::sleep(self.delay);
            }
            self.calls
                .lock()
                .unwrap()
                .push((prev_text.to_string(), pool.to_vec()));
            let n = pool.len();
            Some(
                (0..n)
                    .map(|i| NnlmScore {
                        log_prob: if i + 1 == n { -1.0 } else { -10.0 },
                        norm_score: if i + 1 == n { -0.5 } else { -5.0 },
                        token_count: 2,
                    })
                    .collect(),
            )
        }
    }

    fn test_plan(pool: &[&str], user_words: &[&str], limit: usize) -> NextWordPlan {
        let policy = NextWordPolicy {
            nnlm_weight: 1.0,
            ..NextWordPolicy::default()
        };
        NextWordPlan {
            prev_text: "上下文".to_string(),
            pool: pool.iter().map(|s| s.to_string()).collect(),
            user_words: user_words.iter().map(|s| s.to_string()).collect(),
            app_domain: AppDomain::General,
            policy,
            limit,
        }
    }

    #[test]
    fn async_next_word_drops_stale_request_id_during_inference() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (started_tx, started_rx) = mpsc::channel();
        let scorer = Arc::new(FakeNextWordScorer {
            calls: calls.clone(),
            started: Some(started_tx),
            delay: Duration::from_millis(60),
        });
        let (tx, rx) = mpsc::channel();
        let handle = NextWordReranker::start(scorer, Duration::from_millis(5), move |res| {
            let _ = tx.send(res);
        })
        .unwrap();
        handle.schedule(9, 1, test_plan(&["旧一", "旧二"], &[], 2));
        let started = started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(started, "旧一,旧二");
        // Typing continues: a new generation id is scheduled while the old inference runs.
        handle.schedule(9, 2, test_plan(&["新一", "新二"], &[], 2));
        let res = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(res.session_id, 9);
        assert_eq!(res.request_id, 2);
        assert!(res.used_nnlm);
        assert_eq!(
            res.predictions,
            vec!["新二".to_string(), "新一".to_string()]
        );
        thread::sleep(Duration::from_millis(100));
        assert!(rx.try_recv().is_err());
        assert_eq!(calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn async_next_word_cancel_discards_inflight_result() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (started_tx, started_rx) = mpsc::channel();
        let scorer = Arc::new(FakeNextWordScorer {
            calls: calls.clone(),
            started: Some(started_tx),
            delay: Duration::from_millis(60),
        });
        let (tx, rx) = mpsc::channel();
        let handle = NextWordReranker::start(scorer, Duration::from_millis(5), move |res| {
            let _ = tx.send(res);
        })
        .unwrap();
        handle.schedule(11, 1, test_plan(&["一", "二"], &[], 2));
        let started = started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(started, "一,二");
        handle.cancel(11);
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        assert_eq!(calls.lock().unwrap().len(), 1);
    }
}
