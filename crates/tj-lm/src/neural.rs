use crate::gram::LmError;
use ort::environment::Environment;
use ort::session::Session;
use ort::value::{Tensor, TensorRef};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CONTEXT_STEP: usize = 32;
const FIXED_CAND_ROOM: usize = 32;

/// 神经重排耗时预算与自适应熔断策略：
/// - 生产环境默认开启：连续多次超时自动进入冷却期并无缝回退基础排序，防止低配/高负载设备打字粘滞；
/// - 离线质量评测使用 `unbounded()` 确定性模式，避免机器偶发抖动干扰回归口径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeuralBudgetPolicy {
    pub enabled: bool,
    pub slow_threshold_ms: u32,
    pub consecutive_slow_limit: u32,
    pub cooldown_ms: u64,
}

impl Default for NeuralBudgetPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            slow_threshold_ms: 25,
            consecutive_slow_limit: 3,
            cooldown_ms: 30_000,
        }
    }
}

impl NeuralBudgetPolicy {
    /// 离线评测与基准测试用确定性策略：记录耗时遥测，但不触发超时熔断。
    pub const fn unbounded() -> Self {
        Self {
            enabled: false,
            slow_threshold_ms: 25,
            consecutive_slow_limit: 3,
            cooldown_ms: 30_000,
        }
    }
}

/// 神经模型单条候选打分明细：均值 + 逐字断崖统计（零额外矩阵计算开销）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NeuralScoreDetail {
    pub mean: f64,
    pub min_lp: f64,
    pub min_lp_nf: f64,
    pub last_lp: f64,
    pub max_drop: f64,
}

/// 神经重排脱敏运行遥测快照（零输入明文，仅含延迟与熔断计数）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NeuralTelemetry {
    pub total_calls: u64,
    pub slow_calls: u64,
    pub circuit_trips: u64,
    pub skipped_by_circuit: u64,
    pub last_elapsed_us: u64,
    pub max_elapsed_us: u64,
    pub circuit_open: bool,
}

struct CircuitBreaker {
    policy: NeuralBudgetPolicy,
    consecutive_slow: u32,
    half_open: bool,
    open_until: Option<Instant>,
    total_calls: u64,
    slow_calls: u64,
    circuit_trips: u64,
    skipped_by_circuit: u64,
    last_elapsed_us: u64,
    max_elapsed_us: u64,
}

impl CircuitBreaker {
    fn new(policy: NeuralBudgetPolicy) -> Self {
        Self {
            policy,
            consecutive_slow: 0,
            half_open: false,
            open_until: None,
            total_calls: 0,
            slow_calls: 0,
            circuit_trips: 0,
            skipped_by_circuit: 0,
            last_elapsed_us: 0,
            max_elapsed_us: 0,
        }
    }

    fn set_policy(&mut self, policy: NeuralBudgetPolicy) {
        self.policy = policy;
        if !policy.enabled {
            self.consecutive_slow = 0;
            self.half_open = false;
            self.open_until = None;
        }
    }

    fn reset(&mut self) {
        self.consecutive_slow = 0;
        self.half_open = false;
        self.open_until = None;
    }

    fn should_allow(&mut self, now: Instant) -> bool {
        if !self.policy.enabled {
            return true;
        }
        if let Some(until) = self.open_until {
            if now < until {
                self.skipped_by_circuit = self.skipped_by_circuit.saturating_add(1);
                return false;
            }
            // 冷却到期：进入半开探测；若单次仍慢则立即重新熔断，不连续卡死 3 键。
            self.open_until = None;
            self.half_open = true;
        }
        true
    }

    fn record(&mut self, elapsed: Duration, now: Instant) {
        let us = elapsed.as_micros().min(u64::MAX as u128) as u64;
        self.total_calls = self.total_calls.saturating_add(1);
        self.last_elapsed_us = us;
        if us > self.max_elapsed_us {
            self.max_elapsed_us = us;
        }
        let slow_threshold = Duration::from_millis(self.policy.slow_threshold_ms as u64);
        if elapsed >= slow_threshold {
            self.slow_calls = self.slow_calls.saturating_add(1);
            if self.policy.enabled {
                self.consecutive_slow = self.consecutive_slow.saturating_add(1);
                let limit = self.policy.consecutive_slow_limit.max(1);
                if self.half_open || self.consecutive_slow >= limit {
                    self.circuit_trips = self.circuit_trips.saturating_add(1);
                    self.consecutive_slow = 0;
                    self.half_open = false;
                    self.open_until = Some(now + Duration::from_millis(self.policy.cooldown_ms));
                }
            }
        } else {
            self.consecutive_slow = 0;
            self.half_open = false;
        }
    }

    fn snapshot(&self, now: Instant) -> NeuralTelemetry {
        NeuralTelemetry {
            total_calls: self.total_calls,
            slow_calls: self.slow_calls,
            circuit_trips: self.circuit_trips,
            skipped_by_circuit: self.skipped_by_circuit,
            last_elapsed_us: self.last_elapsed_us,
            max_elapsed_us: self.max_elapsed_us,
            circuit_open: self.policy.enabled && self.open_until.is_some_and(|u| now < u),
        }
    }
}

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

#[derive(Debug, Clone, Deserialize)]
pub struct NeuralModelMeta {
    pub layers: usize,
    pub heads: usize,
    pub head_dim: usize,
    pub width: usize,
    pub max_positions: usize,
    pub context_chars: usize,
    pub bos: i64,
    pub unk: i64,
    #[serde(default)]
    pub self_normalized: bool,
}

#[derive(Deserialize)]
struct VocabFile {
    tokens: Vec<String>,
}

struct CachedContext {
    ctx_ids: Vec<i64>,
    len: usize,
    inc_steps: u8,
    k: Vec<f32>,
    v: Vec<f32>,
    h: Vec<f32>,
    z: Vec<f32>,
}

struct SessionCache {
    loaded: Option<RerankerState>,
    last_used: Instant,
    warming: bool,
}

struct RerankerState {
    session: crate::ModelSession,
    /// 常驻空上文 `[BOS]` KV 槽，避免无上下文查询反复冲毁有上文缓存
    bos_ctx: Option<CachedContext>,
    /// 有上文会话 KV 槽（支持 LCP 增量 Prefill）
    cached_ctx: Option<CachedContext>,
}

/// 跨平台轻量神经候选重排器（基于 ONNX Runtime 动态加载 `lm_step.ort`，兼容 6x256 / 8x448）。
///
/// 特性：
/// - 零 Windows 强依赖（`tj-lm` 全平台共享，Windows / Android / iOS / macOS / Linux 均可复用）；
/// - 内置上文 KV 缓存：同一前文（包括空前文 `[BOS]`）只算一次，连续逐键打字跳过上文编码；
/// - 共享前缀树计算：一次前向同时给多个候选打分，6x256-v3 本机 CPU 仅 ~1.5–2 ms。
pub struct NeuralReranker {
    meta: NeuralModelMeta,
    char_to_id: FxHashMap<char, i64>,
    state: Mutex<SessionCache>,
    intra: usize,
    budget: Mutex<CircuitBreaker>,
    model_path: PathBuf,
    disc: Option<crate::JunkDiscriminator>,
    initials: Option<std::sync::Arc<Self>>,
    nouns: FxHashMap<String, String>,
}

fn platform_ort_lib_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "onnxruntime.dll"
    }
    #[cfg(target_os = "macos")]
    {
        "libonnxruntime.dylib"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "libonnxruntime.so"
    }
}

/// 进程内唯一的 ONNX Runtime 环境（神经重排与离线语音识别共用，避免重复加载动态库）。
/// `model_dir` 仅用于探测 `onnxruntime` 动态库位置；首次调用后结果被缓存。
pub fn ensure_ort_env(model_dir: &Path) -> Result<&'static Environment, LmError> {
    let res = ORT_ENV.get_or_init(|| {
        let lib_name = platform_ort_lib_name();
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(env_path) = std::env::var_os("ORT_DYLIB_PATH") {
            candidates.push(PathBuf::from(env_path));
        }
        candidates.push(model_dir.join(lib_name));
        if let Some(parent) = model_dir.parent() {
            candidates.push(parent.join(lib_name));
            if let Some(grand) = parent.parent() {
                candidates.push(grand.join(lib_name));
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            for anc in exe.ancestors().skip(1).take(4) {
                candidates.push(anc.join(lib_name));
                candidates.push(anc.join("data").join("neural").join(lib_name));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join(lib_name));
            candidates.push(cwd.join("data").join("neural").join(lib_name));
        }

        let builder = if let Some(found) = candidates.into_iter().find(|p| p.exists()) {
            // Windows 的 ONNX Runtime 加载器可能拒绝相对路径。
            // 先固定到刚才确认存在的文件，避免进程首次初始化失败后一直退回统计模型。
            let found = std::path::absolute(&found)
                .map_err(|e| format!("cannot resolve {}: {e}", found.display()))?;
            ort::init_from(&found)
                .map_err(|e| format!("failed to load {}: {e}", found.display()))?
        } else {
            ort::init_from(lib_name)
                .map_err(|e| format!("cannot locate {lib_name}: {e}"))?
        };
        builder
            .with_name("tongjia-ime")
            .build()
            .map_err(|e| format!("ort env build failed: {e}"))
    });

    match res {
        Ok(env) => Ok(env),
        Err(msg) => Err(LmError::InvalidFormat(msg.clone())),
    }
}

/// 固定预留候选位（消除候选长度从 15->16 阶梯变化时击穿 KV 缓存）并按 32 字步长真正平滑移窗：
/// 满 `max_ctx_chars` 后一次性丢弃一个步长（32 字），后续连续 32 字增长完全复用前缀 KV Cache。
fn rerank_context(context: &str, max_ctx_chars: usize) -> String {
    let chars: Vec<char> = context.chars().collect();
    if chars.len() <= max_ctx_chars {
        chars.into_iter().collect()
    } else {
        let step = CONTEXT_STEP.max(1);
        let overflow = chars.len() - max_ctx_chars;
        let drop = overflow.div_ceil(step) * step;
        let drop = drop.min(chars.len().saturating_sub(1));
        chars[drop..].iter().collect()
    }
}

impl NeuralReranker {
    /// 根据宿主可用 CPU 并发度返回神经重排推荐线程数：
    /// 8+ 逻辑核设备使用 4 线程（实测 8x448 矩阵乘最优拐点），4~7 核使用 2 线程，低核设备使用 1 线程。
    pub fn recommended_threads() -> usize {
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        if cpus >= 8 {
            4
        } else if cpus >= 4 {
            2
        } else {
            1
        }
    }

    /// 检查目录中是否存在可用的神经重排模型（优先 `lm_step_v2.ort`，兼容旧版 `lm_step.ort`）。
    pub fn model_present<P: AsRef<Path>>(dir: P) -> bool {
        let dir = dir.as_ref();
        dir.join("lm_step_v2.ort").is_file() || dir.join("lm_step.ort").is_file()
    }

    /// 从目录加载 `{lm_step_v2.ort | lm_step.ort, model.json, vocab.json}`，自动探测同目录或 exe 同目录的 `onnxruntime` 动态库。
    pub fn open_dir<P: AsRef<Path>>(dir: P, threads: usize) -> Result<Self, LmError> {
        // 空闲回收后宿主可能已经切换了工作目录。
        Self::open_inner(&std::path::absolute(dir)?, threads, true)
    }

    pub fn initials_model(&self) -> Option<&Self> {
        self.initials.as_deref()
    }

    pub fn initials_nouns<'a>(&'a self, raw: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.nouns.get(raw).into_iter().flat_map(|row| row.split('\t'))
            .take(192).filter_map(|term| term.split_once(':'))
            .filter(move |(word, py)| {
                word.chars().count() == 2 && py.len() <= 13 && py.is_ascii()
                    && py.split('\'').filter_map(|s| s.bytes().next()).eq(raw.bytes())
            })
    }

    fn open_inner(dir: &Path, threads: usize, with_initials: bool) -> Result<Self, LmError> {
        let v2_path = dir.join("lm_step_v2.ort");
        let ort_path = if v2_path.is_file() {
            v2_path
        } else {
            dir.join("lm_step.ort")
        };
        let meta_path = dir.join("model.json");
        let vocab_path = dir.join("vocab.json");

        if !ort_path.exists() || !meta_path.exists() || !vocab_path.exists() {
            return Err(LmError::InvalidFormat(format!(
                "missing neural model files in {}",
                dir.display()
            )));
        }


        let meta_txt = std::fs::read_to_string(&meta_path)?;
        let meta: NeuralModelMeta = serde_json::from_str(&meta_txt)
            .map_err(|e| LmError::InvalidFormat(format!("invalid model.json: {e}")))?;

        let vocab_txt = std::fs::read_to_string(&vocab_path)?;
        let vocab: VocabFile = serde_json::from_str(&vocab_txt)
            .map_err(|e| LmError::InvalidFormat(format!("invalid vocab.json: {e}")))?;

        let mut char_to_id = FxHashMap::default();
        char_to_id.reserve(vocab.tokens.len());
        for (i, tok) in vocab.tokens.iter().enumerate() {
            let mut it = tok.chars();
            if let (Some(ch), None) = (it.next(), it.next()) {
                char_to_id.insert(ch, i as i64);
            }
        }

        let env_threads = std::env::var("TJ_NEURAL_THREADS")
            .ok()
            .and_then(|s| s.parse::<usize>().ok());
        let intra = env_threads.unwrap_or(threads).clamp(1, 8);
        let loaded = Self::load_state(&ort_path, intra)?;

        let disc = if std::env::var("TJ_DISABLE_DISC").ok().as_deref() == Some("1") {
            None
        } else {
            crate::JunkDiscriminator::try_open_dir(dir, intra)
        };

        Ok(Self {
            meta,
            char_to_id,
            intra,
            state: Mutex::new(SessionCache {
                loaded: Some(loaded),
                last_used: Instant::now(),
                warming: false,
            }),
            budget: Mutex::new(CircuitBreaker::new(NeuralBudgetPolicy::default())),
            model_path: ort_path,
            nouns: if with_initials {
                FxHashMap::default()
            } else {
                std::fs::read_to_string(dir.join("nouns.tsv")).unwrap_or_default().lines()
                    .filter_map(|s| s.split_once('\t'))
                    .map(|(key, row)| (key.to_owned(), row.to_owned())).collect()
            },
            // 仅在打开主模型时加载一次可选小模型。缺包或不兼容时保留主链路。
            initials: if with_initials && Self::model_present(dir.join("initials")) {
                Self::open_inner(&dir.join("initials"), threads, false).ok().map(std::sync::Arc::new)
            } else {
                None
            },
            disc,
        })
    }

    fn load_state(ort_path: &Path, intra: usize) -> Result<RerankerState, LmError> {
        let env = ensure_ort_env(ort_path.parent().unwrap_or(Path::new(".")))?;
        let builder = Session::builder(env)
            .map_err(|e| LmError::InvalidFormat(format!("ort builder error: {e}")))?
            // 启用 CPU Arena 内存池减少逐键 malloc/free 系统调用，显著压低神经重排 P99 尾延迟
            .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(true).build()])
            .map_err(|e| LmError::InvalidFormat(format!("ort cpu allocator: {e}")))?
            .with_intra_threads(intra)
            .map_err(|e| LmError::InvalidFormat(format!("ort intra_threads error: {e}")))?
            .with_inter_threads(1)
            .map_err(|e| LmError::InvalidFormat(format!("ort inter_threads error: {e}")))?;
        let session = crate::ModelSession::open(builder, ort_path, Some(ort_path))
            .map_err(|e| LmError::InvalidFormat(format!("ort load {} failed: {e}", ort_path.display())))?;

        Ok(RerankerState { session, bos_ctx: None, cached_ctx: None })
    }

    /// 共享会话持有 ORT 内存池和两组 KV。空闲回收不改变词表、偏好或个人词库。
    pub fn release_if_idle(&self, idle: Duration) -> bool {
        if let Some(model) = &self.initials { model.release_if_idle(idle); }
        let Ok(mut cache) = self.state.try_lock() else { return false };
        if cache.warming || cache.last_used.elapsed() < idle {
            return false;
        }
        let expired = cache.loaded.take();
        drop(cache);
        expired.is_some()
    }

    /// 组合首键就开始异步回暖：ORT 会话全程在锁外加载，彻底避免阻塞按键热路径或误触发熔断器。
    pub fn warm_after_idle(self: &std::sync::Arc<Self>) {
        if let Some(model) = &self.initials { model.warm_after_idle(); }
        let Ok(mut cache) = self.state.try_lock() else { return };
        cache.last_used = Instant::now();
        if cache.loaded.is_some() || cache.warming {
            return;
        }
        cache.warming = true;
        drop(cache);
        let model = self.clone();
        if std::thread::Builder::new().name("tj-neural-warm".into()).spawn(move || {
            let loaded = Self::load_state(&model.model_path, model.intra).ok();
            if let Ok(mut cache) = model.state.lock() {
                if cache.loaded.is_none() {
                    cache.loaded = loaded;
                }
                cache.last_used = Instant::now();
                cache.warming = false;
            }
        }).is_err() {
            if let Ok(mut cache) = self.state.lock() {
                cache.warming = false;
            }
        }
    }

    /// 构造期配置耗时预算与熔断策略（例如离线评测调用 `NeuralBudgetPolicy::unbounded()`）。
    pub fn with_budget_policy(self, policy: NeuralBudgetPolicy) -> Self {
        self.set_budget_policy(policy);
        self
    }

    /// 运行期调整耗时预算与熔断策略。
    pub fn set_budget_policy(&self, policy: NeuralBudgetPolicy) {
        if let Some(model) = &self.initials { model.set_budget_policy(policy); }
        if let Ok(mut b) = self.budget.lock() {
            b.set_policy(policy);
        }
        if let Some(disc) = &self.disc {
            let disc_policy = NeuralBudgetPolicy {
                slow_threshold_ms: policy.slow_threshold_ms.min(10),
                ..policy
            };
            disc.set_budget_policy(disc_policy);
        }
    }

    /// 是否已加载配套的双向候选判别模型（`disc_step.ort`）。
    #[inline]
    pub fn has_discriminator(&self) -> bool {
        self.disc.is_some()
    }

    /// 按需运行双向假字/拼凑垃圾词判别器（未加载或触发熔断时返回 `None`）。
    pub fn score_junk_batch(&self, candidates: &[&str]) -> Option<Vec<crate::DiscScore>> {
        self.disc.as_ref()?.score_candidates(candidates)
    }

    /// 手动重置熔断器状态（立即恢复探测）。
    pub fn reset_circuit(&self) {
        if let Some(model) = &self.initials { model.reset_circuit(); }
        if let Ok(mut b) = self.budget.lock() {
            b.reset();
        }
    }

    /// 读取脱敏遥测快照（独立锁，不阻塞正在进行的推理）。
    pub fn telemetry(&self) -> NeuralTelemetry {
        self.budget
            .lock()
            .map(|b| b.snapshot(Instant::now()))
            .unwrap_or_default()
    }

    /// 宽容加载：目录缺失或 DLL 不存在时返回 `None`，绝不影响主输入法启动。
    pub fn try_open_dir<P: AsRef<Path>>(dir: P, threads: usize) -> Option<Self> {
        Self::open_dir(dir, threads).ok()
    }

    /// 自动探测常见目录（环境变量 `TJ_NEURAL_DIR` -> `data_dir/neural`）。
    pub fn try_open_from_data_dir(data_dir: &Path, threads: usize) -> Option<Self> {
        if let Some(env_dir) = std::env::var_os("TJ_NEURAL_DIR") {
            let p = PathBuf::from(env_dir);
            if let Some(rr) = Self::try_open_dir(&p, threads) {
                return Some(rr);
            }
        }
        let neural_dir = data_dir.join("neural");
        Self::try_open_dir(&neural_dir, threads)
    }

    #[inline]
    pub fn meta(&self) -> &NeuralModelMeta {
        &self.meta
    }

    #[inline]
    pub fn model_path(&self) -> &Path {
        &self.model_path
    }

    #[inline]
    pub fn dim_label(&self) -> String {
        format!("{}x{}", self.meta.layers, self.meta.width)
    }

    fn encode(&self, text: &str) -> Vec<i64> {
        text.chars()
            .map(|c| self.char_to_id.get(&c).copied().unwrap_or(self.meta.unk))
            .collect()
    }

    /// 给定前文与一组候选文本，返回每个候选的每字平均对数概率（越大越自然通顺）。
    /// 失败时返回 `None`，调用方可安全回退原有排序。
    pub fn score_candidates(&self, context: &str, candidates: &[&str]) -> Option<Vec<f64>> {
        self.score_candidates_detailed(context, candidates)
            .map(|v| v.into_iter().map(|d| d.mean).collect())
    }

    /// 返回每个候选的每字均值及逐字断崖分布统计（兼容不含断崖输出头的旧版 `.ort` 模型）。
    pub fn score_candidates_detailed(
        &self,
        context: &str,
        candidates: &[&str],
    ) -> Option<Vec<NeuralScoreDetail>> {
        self.score_batch(context, candidates, false)
    }

    /// 一次推理返回接在前文之后和单独输入的每字对数概率，保留原有前文缓存。
    pub fn score_with_prior(
        &self,
        context: &str,
        candidates: &[&str],
    ) -> Option<(Vec<f64>, Vec<f64>)> {
        let (cond, prior) = self.score_with_prior_detailed(context, candidates)?;
        Some((
            cond.into_iter().map(|d| d.mean).collect(),
            prior.into_iter().map(|d| d.mean).collect(),
        ))
    }

    /// 一次推理同时返回接在前文之后和单独输入的详细打分（含逐字断崖分布），保留原有前文缓存。
    pub fn score_with_prior_detailed(
        &self,
        context: &str,
        candidates: &[&str],
    ) -> Option<(Vec<NeuralScoreDetail>, Vec<NeuralScoreDetail>)> {
        let mut conditional = self.score_batch(context, candidates, true)?;
        let prior = conditional.split_off(candidates.len());
        Some((conditional, prior))
    }

    fn score_batch(
        &self,
        context: &str,
        candidates: &[&str],
        include_prior: bool,
    ) -> Option<Vec<NeuralScoreDetail>> {
        if candidates.is_empty() {
            return Some(Vec::new());
        }
        let budget_enabled = {
            let mut breaker = self.budget.lock().ok()?;
            if !breaker.should_allow(Instant::now()) {
                return None;
            }
            breaker.policy.enabled
        };
        let started = Instant::now();
        let (out, ran_inference) =
            self.score_batch_inner(context, candidates, include_prior, budget_enabled);
        let elapsed = started.elapsed();
        static PROF_NN: OnceLock<bool> = OnceLock::new();
        if *PROF_NN.get_or_init(|| std::env::var_os("TJ_PROFILE").is_some()) {
            eprintln!(
                "[prof-nn] cands={} prior={} ctx_len={} ran={} ms={:.2}",
                candidates.len(),
                include_prior,
                context.chars().count(),
                ran_inference,
                elapsed.as_secs_f64() * 1000.0
            );
        }
        if ran_inference {
            if let Ok(mut breaker) = self.budget.lock() {
                breaker.record(elapsed, Instant::now());
            }
        }
        out
    }

    fn score_batch_inner(
        &self,
        context: &str,
        candidates: &[&str],
        include_prior: bool,
        nonblocking_hot_path: bool,
    ) -> (Option<Vec<NeuralScoreDetail>>, bool) {
        let max_ctx_budget = self
            .meta
            .max_positions
            .saturating_sub(FIXED_CAND_ROOM + 16)
            .min(128)
            .max(self.meta.context_chars);
        let ctx_tail = rerank_context(context, max_ctx_budget);

        let mut ctx_ids = Vec::with_capacity(ctx_tail.chars().count() + 1);
        ctx_ids.push(self.meta.bos);
        ctx_ids.extend(self.encode(&ctx_tail));

        let bodies: Vec<Vec<i64>> = candidates
            .iter()
            .map(|c| {
                let ids = self.encode(c);
                if ids.is_empty() {
                    vec![self.meta.unk]
                } else {
                    ids
                }
            })
            .collect();

        let mut cache = if nonblocking_hot_path {
            match self.state.try_lock() {
                Ok(g) => g,
                Err(_) => return (None, false),
            }
        } else {
            match self.state.lock() {
                Ok(g) => g,
                Err(_) => return (None, false),
            }
        };
        cache.last_used = Instant::now();
        if cache.loaded.is_none() {
            if nonblocking_hot_path {
                // 生产按键热路径绝不阻塞同步加载 ORT 模型，也不将未就绪状态误计入熔断器。
                return (None, false);
            }
            let Ok(loaded) = Self::load_state(&self.model_path, self.intra) else {
                return (None, false);
            };
            cache.loaded = Some(loaded);
        }
        let res = self.score_with_loaded_state(&mut cache, &ctx_ids, &bodies, include_prior);
        (res, true)
    }

    fn score_with_loaded_state(
        &self,
        cache: &mut SessionCache,
        ctx_ids: &[i64],
        bodies: &[Vec<i64>],
        include_prior: bool,
    ) -> Option<Vec<NeuralScoreDetail>> {
        let guard = cache.loaded.as_mut()?;
        let use_bos_slot = ctx_ids.len() == 1;

        if use_bos_slot {
            if guard.bos_ctx.is_none() {
                let empty_k = Tensor::from_array((
                    vec![self.meta.layers, self.meta.heads, 0usize, self.meta.head_dim],
                    Vec::<f32>::new(),
                ))
                .ok()?;
                let empty_v = Tensor::from_array((
                    vec![self.meta.layers, self.meta.heads, 0usize, self.meta.head_dim],
                    Vec::<f32>::new(),
                ))
                .ok()?;
                let empty_h =
                    Tensor::from_array((vec![0usize, self.meta.width], Vec::<f32>::new())).ok()?;
                let empty_z = Tensor::from_array((vec![0usize], Vec::<f32>::new())).ok()?;
                let t_nodes = Tensor::from_array((vec![1usize], ctx_ids.to_vec())).ok()?;
                let t_pos = Tensor::from_array((vec![1usize], vec![0i64])).ok()?;
                let t_vis = Tensor::from_array((vec![1usize, 1usize], vec![true])).ok()?;
                let t_cands = Tensor::from_array((vec![1usize, 1usize], vec![ctx_ids[0]])).ok()?;
                let t_steps = Tensor::from_array((vec![1usize, 1usize], vec![0i64])).ok()?;
                let t_lens = Tensor::from_array((vec![1usize], vec![1i64])).ok()?;

                let (k_vec, v_vec, h_vec, z_vec) = {
                    let outputs = guard
                        .session
                        .run(ort::inputs![
                            "cache_k" => empty_k,
                            "cache_v" => empty_v,
                            "cache_h" => empty_h,
                            "cache_z" => empty_z,
                            "nodes" => t_nodes,
                            "positions" => t_pos,
                            "visible" => t_vis,
                            "candidates" => t_cands,
                            "steps" => t_steps,
                            "lengths" => t_lens,
                        ])
                        .ok()?;
                    let (_, k_slice) = outputs["next_k"].try_extract_tensor::<f32>().ok()?;
                    let (_, v_slice) = outputs["next_v"].try_extract_tensor::<f32>().ok()?;
                    let (_, h_slice) = outputs["next_h"].try_extract_tensor::<f32>().ok()?;
                    let (_, z_slice) = outputs["next_z"].try_extract_tensor::<f32>().ok()?;
                    (
                        k_slice.to_vec(),
                        v_slice.to_vec(),
                        h_slice.to_vec(),
                        z_slice.to_vec(),
                    )
                };
                guard.bos_ctx = Some(CachedContext {
                    ctx_ids: ctx_ids.to_vec(),
                    len: 1,
                    inc_steps: 0,
                    k: k_vec,
                    v: v_vec,
                    h: h_vec,
                    z: z_vec,
                });
            }
        } else {
            // 连续增量 prefill 最多 6 步后自动做一次干净全量 prefill，防止动态量化激活 scale 漂移累积
            const MAX_INC_PREFILL_STEPS: u8 = 6;
            let lcp_extend_from = guard.cached_ctx.as_ref().and_then(|c| {
                if c.ctx_ids == ctx_ids {
                    Some((usize::MAX, c.inc_steps)) // 精确命中，零 Prefill
                } else if c.len > 0
                    && c.len < ctx_ids.len()
                    && c.inc_steps < MAX_INC_PREFILL_STEPS
                    && ctx_ids.starts_with(&c.ctx_ids)
                {
                    Some((c.len, c.inc_steps)) // 严格前缀扩展：LCP 增量 Prefill！
                } else {
                    None
                }
            });

            match lcp_extend_from {
                Some((usize::MAX, _)) => {}
                Some((old_len, prev_inc_steps)) => {
                    let delta = &ctx_ids[old_len..];
                    let d_len = delta.len();
                    let new_len = ctx_ids.len();
                    let positions: Vec<i64> = (old_len as i64..new_len as i64).collect();
                    let mut visible = vec![false; d_len * new_len];
                    for i in 0..d_len {
                        let row = i * new_len;
                        visible[row..=(row + old_len + i)].fill(true);
                    }
                    let (k_vec, v_vec, h_vec, z_vec) = {
                        let RerankerState {
                            session,
                            cached_ctx,
                            ..
                        } = &mut *guard;
                        let prev = cached_ctx.as_ref()?;
                        let old_shape = [
                            self.meta.layers,
                            self.meta.heads,
                            old_len,
                            self.meta.head_dim,
                        ];
                        let t_ck = TensorRef::from_array_view((old_shape, prev.k.as_slice())).ok()?;
                        let t_cv = TensorRef::from_array_view((old_shape, prev.v.as_slice())).ok()?;
                        let t_ch = TensorRef::from_array_view((
                            [old_len, self.meta.width],
                            prev.h.as_slice(),
                        ))
                        .ok()?;
                        let t_cz =
                            TensorRef::from_array_view(([old_len], prev.z.as_slice())).ok()?;
                        let t_nodes = Tensor::from_array((vec![d_len], delta.to_vec())).ok()?;
                        let t_pos = Tensor::from_array((vec![d_len], positions)).ok()?;
                        let t_vis = Tensor::from_array((vec![d_len, new_len], visible)).ok()?;
                        let t_cands =
                            Tensor::from_array((vec![1usize, 1usize], vec![ctx_ids[0]])).ok()?;
                        let t_steps = Tensor::from_array((vec![1usize, 1usize], vec![0i64])).ok()?;
                        let t_lens = Tensor::from_array((vec![1usize], vec![1i64])).ok()?;
                        let outputs = session
                            .run(ort::inputs![
                                "cache_k" => t_ck,
                                "cache_v" => t_cv,
                                "cache_h" => t_ch,
                                "cache_z" => t_cz,
                                "nodes" => t_nodes,
                                "positions" => t_pos,
                                "visible" => t_vis,
                                "candidates" => t_cands,
                                "steps" => t_steps,
                                "lengths" => t_lens,
                            ])
                            .ok()?;
                        let (_, k_slice) = outputs["next_k"].try_extract_tensor::<f32>().ok()?;
                        let (_, v_slice) = outputs["next_v"].try_extract_tensor::<f32>().ok()?;
                        let (_, h_slice) = outputs["next_h"].try_extract_tensor::<f32>().ok()?;
                        let (_, z_slice) = outputs["next_z"].try_extract_tensor::<f32>().ok()?;
                        (
                            k_slice.to_vec(),
                            v_slice.to_vec(),
                            h_slice.to_vec(),
                            z_slice.to_vec(),
                        )
                    };
                    guard.cached_ctx = Some(CachedContext {
                        ctx_ids: ctx_ids.to_vec(),
                        len: new_len,
                        inc_steps: prev_inc_steps.saturating_add(1),
                        k: k_vec,
                        v: v_vec,
                        h: h_vec,
                        z: z_vec,
                    });
                }
                None => {
                    let n = ctx_ids.len();
                    let positions: Vec<i64> = (0..n as i64).collect();
                    let mut visible = Vec::with_capacity(n * n);
                    for i in 0..n {
                        for j in 0..n {
                            visible.push(j <= i);
                        }
                    }
                    let empty_k = Tensor::from_array((
                        vec![self.meta.layers, self.meta.heads, 0usize, self.meta.head_dim],
                        Vec::<f32>::new(),
                    ))
                    .ok()?;
                    let empty_v = Tensor::from_array((
                        vec![self.meta.layers, self.meta.heads, 0usize, self.meta.head_dim],
                        Vec::<f32>::new(),
                    ))
                    .ok()?;
                    let empty_h =
                        Tensor::from_array((vec![0usize, self.meta.width], Vec::<f32>::new()))
                            .ok()?;
                    let empty_z = Tensor::from_array((vec![0usize], Vec::<f32>::new())).ok()?;
                    let t_nodes = Tensor::from_array((vec![n], ctx_ids.to_vec())).ok()?;
                    let t_pos = Tensor::from_array((vec![n], positions)).ok()?;
                    let t_vis = Tensor::from_array((vec![n, n], visible)).ok()?;
                    let t_cands =
                        Tensor::from_array((vec![1usize, 1usize], vec![ctx_ids[0]])).ok()?;
                    let t_steps = Tensor::from_array((vec![1usize, 1usize], vec![0i64])).ok()?;
                    let t_lens = Tensor::from_array((vec![1usize], vec![1i64])).ok()?;

                    let (k_vec, v_vec, h_vec, z_vec) = {
                        let outputs = guard
                            .session
                            .run(ort::inputs![
                                "cache_k" => empty_k,
                                "cache_v" => empty_v,
                                "cache_h" => empty_h,
                                "cache_z" => empty_z,
                                "nodes" => t_nodes,
                                "positions" => t_pos,
                                "visible" => t_vis,
                                "candidates" => t_cands,
                                "steps" => t_steps,
                                "lengths" => t_lens,
                            ])
                            .ok()?;
                        let (_, k_slice) = outputs["next_k"].try_extract_tensor::<f32>().ok()?;
                        let (_, v_slice) = outputs["next_v"].try_extract_tensor::<f32>().ok()?;
                        let (_, h_slice) = outputs["next_h"].try_extract_tensor::<f32>().ok()?;
                        let (_, z_slice) = outputs["next_z"].try_extract_tensor::<f32>().ok()?;
                        (
                            k_slice.to_vec(),
                            v_slice.to_vec(),
                            h_slice.to_vec(),
                            z_slice.to_vec(),
                        )
                    };
                    guard.cached_ctx = Some(CachedContext {
                        ctx_ids: ctx_ids.to_vec(),
                        len: n,
                        inc_steps: 0,
                        k: k_vec,
                        v: v_vec,
                        h: h_vec,
                        z: z_vec,
                    });
                }
            }
        }

        // 构造候选共享前缀树输入（与 Python step_inputs 完全一致）
        let n_ctx = if use_bos_slot {
            guard.bos_ctx.as_ref()?.len
        } else {
            guard.cached_ctx.as_ref()?.len
        };
        let mut prefix_index = FxHashMap::default();
        let mut fresh = Vec::new();
        for body in bodies {
            for t in 1..body.len() {
                let pref = &body[..t];
                prefix_index.entry(pref).or_insert_with(|| {
                    let idx = fresh.len();
                    fresh.push(pref);
                    idx
                });
            }
        }

        // 第 0 组可见完整上文，第 1 组只看缓存首位 BOS。两棵树互不可见，
        // 同一前缀在两组内使用相同的相对下标，位置编码各自从根节点开始。
        let groups = 1 + usize::from(include_prior);
        let n_fresh = fresh.len() * groups;
        let n_total = n_ctx + n_fresh;
        let mut nodes2 = Vec::with_capacity(n_fresh);
        let mut pos2 = Vec::with_capacity(n_fresh);
        let mut vis2 = vec![false; n_fresh * n_total];
        let width = bodies.iter().map(|b| b.len()).max().unwrap_or(1);
        let batch = bodies.len() * groups;
        let mut pad_cands = vec![0i64; batch * width];
        let mut steps2 = vec![0i64; batch * width];
        let mut lens2 = Vec::with_capacity(batch);
        for group in 0..groups {
            let root = if group == 0 { n_ctx - 1 } else { 0 };
            let offset = n_ctx + group * fresh.len();
            for prefix in &fresh {
                let row = nodes2.len() * n_total;
                nodes2.push(*prefix.last()?);
                pos2.push((root + prefix.len()) as i64);
                vis2[row..=row + root].fill(true);
                for t in 1..=prefix.len() {
                    vis2[row + offset + prefix_index[&prefix[..t]]] = true;
                }
            }
            for body in bodies {
                let start = lens2.len() * width;
                lens2.push(body.len() as i64);
                for (t, &tok) in body.iter().enumerate() {
                    pad_cands[start + t] = tok;
                    steps2[start + t] = if t == 0 {
                        root as i64
                    } else {
                        (offset + prefix_index[&body[..t]]) as i64
                    };
                }
            }
        }

        // 同步推理期间由 Mutex 保持上下文有效，复用缓存，避免按键时复制四份张量。
        let RerankerState {
            session,
            bos_ctx,
            cached_ctx,
        } = &mut *guard;
        let c = if use_bos_slot {
            bos_ctx.as_ref()?
        } else {
            cached_ctx.as_ref()?
        };
        let shape = [self.meta.layers, self.meta.heads, n_ctx, self.meta.head_dim];
        let t_ck = TensorRef::from_array_view((shape, c.k.as_slice())).ok()?;
        let t_cv = TensorRef::from_array_view((shape, c.v.as_slice())).ok()?;
        let t_ch = TensorRef::from_array_view(([n_ctx, self.meta.width], c.h.as_slice())).ok()?;
        let t_cz = TensorRef::from_array_view(([n_ctx], c.z.as_slice())).ok()?;
        let t_nodes2 = Tensor::from_array((vec![n_fresh], nodes2)).ok()?;
        let t_pos2 = Tensor::from_array((vec![n_fresh], pos2)).ok()?;
        let t_vis2 = Tensor::from_array((vec![n_fresh, n_total], vis2)).ok()?;
        let t_cands2 = Tensor::from_array((vec![batch, width], pad_cands)).ok()?;
        let t_steps2 = Tensor::from_array((vec![batch, width], steps2)).ok()?;
        let t_lens2 = Tensor::from_array((vec![batch], lens2)).ok()?;

        let outputs = session
            .run(ort::inputs![
                "cache_k" => t_ck,
                "cache_v" => t_cv,
                "cache_h" => t_ch,
                "cache_z" => t_cz,
                "nodes" => t_nodes2,
                "positions" => t_pos2,
                "visible" => t_vis2,
                "candidates" => t_cands2,
                "steps" => t_steps2,
                "lengths" => t_lens2,
            ])
            .ok()?;

        let (_, scores) = outputs["scores"].try_extract_tensor::<f32>().ok()?;
        if scores.len() != batch || scores.iter().any(|s| !s.is_finite()) {
            return None;
        }
        let extract_opt = |name: &str| -> Option<&[f32]> {
            outputs
                .get(name)
                .and_then(|v| v.try_extract_tensor::<f32>().ok())
                .map(|(_, sl)| sl)
                .filter(|sl| sl.len() == batch && sl.iter().all(|x| x.is_finite()))
        };
        let min_lps = extract_opt("min_lp");
        let min_lp_nfs = extract_opt("min_lp_nf");
        let last_lps = extract_opt("last_lp");
        let max_drops = extract_opt("max_drop");
        Some(
            (0..batch)
                .map(|i| {
                    let mean = scores[i] as f64;
                    NeuralScoreDetail {
                        mean,
                        min_lp: min_lps.map_or(mean, |s| s[i] as f64),
                        min_lp_nf: min_lp_nfs.map_or(mean, |s| s[i] as f64),
                        last_lp: last_lps.map_or(mean, |s| s[i] as f64),
                        max_drop: max_drops.map_or(0.0, |s| s[i] as f64),
                    }
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn ranking_v3_relative_neural_dir_survives_idle_reload() {
        let dir = Path::new("../../data/neural");
        if !NeuralReranker::model_present(dir) { return; }
        let model = std::sync::Arc::new(NeuralReranker::open_dir(dir, 2).unwrap());
        assert!(model.model_path.is_absolute());
        if NeuralReranker::model_present(dir.join("initials")) {
            let small = model.initials_model().unwrap();
            assert!(small.model_path.is_absolute());
            let words = &["雨伞", "钥匙"];
            let expected = small.score_candidates("要下雨了记得带", words).unwrap();
            assert!(model.release_if_idle(Duration::ZERO));
            // 按键路径不能同步重载。验证父模型发出的回暖也会恢复简拼模型。
            assert!(small.score_candidates("要下雨了记得带", words).is_none());
            model.warm_after_idle();
            let start = Instant::now();
            for rr in [model.as_ref(), small] {
                while rr.state.lock().unwrap().warming {
                    assert!(start.elapsed() < Duration::from_secs(10), "model warmup timed out");
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(rr.state.lock().unwrap().loaded.is_some());
            }
            assert_eq!(small.score_candidates("要下雨了记得带", words).unwrap(), expected);
        }
    }

    #[test]
    fn idle_release_is_nonblocking_and_preserves_scores() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
        if !NeuralReranker::model_present(&dir) { return; }
        let rr = std::sync::Arc::new(NeuralReranker::open_dir(&dir, 2).unwrap()
            .with_budget_policy(NeuralBudgetPolicy::unbounded()));
        let words = &["语言", "预言"];
        let expected = rr.score_candidates("编程", words).unwrap();
        assert!(!rr.release_if_idle(Duration::from_secs(120)));
        let _guard = rr.state.lock().unwrap();
        assert!(!rr.release_if_idle(Duration::ZERO));
        drop(_guard);
        assert!(rr.release_if_idle(Duration::ZERO));
        assert!(!rr.release_if_idle(Duration::ZERO));
        rr.warm_after_idle();
        assert_eq!(rr.score_candidates("编程", words).unwrap(), expected);
        assert!(rr.state.lock().unwrap().loaded.is_some());
    }

    #[test]
    fn paired_scores_match_separate_runs_and_keep_context() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
        if !NeuralReranker::model_present(&dir) {
            return;
        }
        let rr = NeuralReranker::open_dir(&dir, 2).unwrap();
        for (context, words) in [
            ("走进", &["教室", "教师", "教室里", "教", "较少", "教师"][..]),
            ("电", &["线", "先", "现"][..]),
            ("", &["攻势", "公式", "公示"][..]),
            ("社会", &[][..]),
        ] {
            let base = rr.score_candidates("", words).unwrap();
            let with_context = rr.score_candidates(context, words).unwrap();
            let (a, b) = rr.score_with_prior(context, words).unwrap();
            assert_eq!((a.len(), b.len()), (words.len(), words.len()));
            for (x, y) in a.iter().zip(&with_context).chain(b.iter().zip(&base)) {
                // 随附模型动态量化，批次范围改变会引入小幅误差。
                assert!((x - y).abs() < 0.15, "{context} {words:?}: {x} vs {y}");
            }
            assert_eq!(rr.score_candidates(context, words).unwrap(), with_context);
        }
    }

    #[test]
    fn lcp_incremental_kv_cache_matches_cold_scoring() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
        if !NeuralReranker::model_present(&dir) {
            return;
        }
        let inc = NeuralReranker::open_dir(&dir, 2).unwrap();
        let cold = NeuralReranker::open_dir(&dir, 2).unwrap();
        let cands = &["公式", "攻势", "公示"][..];
        let chain = [
            "今天",
            "今天下午",
            "今天下午学习高等数学",
            "今天下午学习高等数学的微积分",
        ];
        for ctx in chain {
            let s_inc = inc.score_candidates(ctx, cands).unwrap();
            // 每次用空上下文/无关上下文冲刷 cold 的缓存再冷算，验证增量 LCP Prefill 与全量冷算等价
            let _ = cold.score_candidates("无关历史句", &["测试"]);
            let s_cold = cold.score_candidates(ctx, cands).unwrap();
            assert_eq!(s_inc.len(), s_cold.len());
            let max_inc = s_inc.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let max_cold = s_cold.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            for (a, b) in s_inc.iter().zip(&s_cold) {
                // 随附模型为动态量化，连续增量 prefill 会产生轻微整体偏移，但相对分差与排序必须高度一致
                assert!(
                    (a - b).abs() < 0.35 && ((a - max_inc) - (b - max_cold)).abs() < 0.20,
                    "LCP KV cache mismatch on ctx='{ctx}': inc={s_inc:?} vs cold={s_cold:?}"
                );
            }
            let mut order_inc: Vec<usize> = (0..s_inc.len()).collect();
            let mut order_cold: Vec<usize> = (0..s_cold.len()).collect();
            order_inc.sort_by(|&i, &j| s_inc[j].partial_cmp(&s_inc[i]).unwrap());
            order_cold.sort_by(|&i, &j| s_cold[j].partial_cmp(&s_cold[i]).unwrap());
            assert_eq!(order_inc, order_cold, "candidate order diverged on ctx='{ctx}'");
        }
    }

    #[test]
    fn neural_reranker_scores_context_and_homophones_when_present() {
        let neural_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/neural");
        if !NeuralReranker::model_present(&neural_dir) {
            return;
        }
        let rr = NeuralReranker::open_dir(&neural_dir, 2)
            .expect("should load bundled data/neural/lm_step.ort");
        assert!(
            rr.meta().layers >= 6 && rr.meta().width >= 256,
            "unexpected model shape: {}x{}",
            rr.meta().layers,
            rr.meta().width
        );

        // 1. 长距上下文消歧
        let sc1 = rr
            .score_candidates("敌军趁夜对阵地发起了猛烈的", &["攻势", "公式", "公示"])
            .expect("score ctx");
        assert!(sc1[0] > sc1[1] && sc1[0] > sc1[2], "expected 攻势 highest: {:?}", sc1);

        // 2. 同音长句（并测二次缓存命中延迟）
        let t0 = Instant::now();
        let sc2 = rr
            .score_candidates("", &["实在不行就换吧", "是在不行就换吧"])
            .expect("score sent");
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(sc2[0] > sc2[1], "expected 实在不行就换吧 > 是在不行就换吧: {:?}", sc2);
        let sc3 = rr
            .score_candidates("", &["你有时间的话来玩吧", "你有时间的话莱万吧"])
            .expect("score sent 2");
        assert!(sc3[0] > sc3[1], "expected 来玩吧 > 莱万吧: {:?}", sc3);
        assert!(ms < 50.0, "unexpectedly slow inference: {:.2}ms", ms);
    }

    #[test]
    fn circuit_breaker_trips_skips_and_recovers_after_cooldown() {
        let policy = NeuralBudgetPolicy {
            enabled: true,
            slow_threshold_ms: 25,
            consecutive_slow_limit: 3,
            cooldown_ms: 5_000,
        };
        let mut cb = CircuitBreaker::new(policy);
        let t0 = Instant::now();

        // 偶发 2 次慢推理夹杂 1 次正常推理，不应误熔断
        assert!(cb.should_allow(t0));
        cb.record(Duration::from_millis(30), t0);
        cb.record(Duration::from_millis(30), t0 + Duration::from_millis(50));
        cb.record(Duration::from_millis(5), t0 + Duration::from_millis(100));
        assert!(!cb.snapshot(t0 + Duration::from_millis(100)).circuit_open);

        // 连续 3 次超阈值后熔断开启
        cb.record(Duration::from_millis(26), t0 + Duration::from_millis(200));
        cb.record(Duration::from_millis(40), t0 + Duration::from_millis(250));
        cb.record(Duration::from_millis(28), t0 + Duration::from_millis(300));
        let snap = cb.snapshot(t0 + Duration::from_millis(301));
        assert!(snap.circuit_open);
        assert_eq!(snap.circuit_trips, 1);

        // 冷却期内直接跳过
        assert!(!cb.should_allow(t0 + Duration::from_millis(1_000)));
        assert!(!cb.should_allow(t0 + Duration::from_millis(4_999)));
        assert_eq!(
            cb.snapshot(t0 + Duration::from_millis(4_999)).skipped_by_circuit,
            2
        );

        // 冷却到期放行探测，恢复快速推理即自动闭合
        let t_recover = t0 + Duration::from_millis(5_301);
        assert!(cb.should_allow(t_recover));
        cb.record(Duration::from_millis(4), t_recover);
        assert!(!cb.snapshot(t_recover).circuit_open);

        // unbounded 策略永不熔断但仍保留遥测统计
        cb.set_policy(NeuralBudgetPolicy::unbounded());
        for i in 0..5 {
            let ti = t_recover + Duration::from_millis(100 + i * 10);
            assert!(cb.should_allow(ti));
            cb.record(Duration::from_millis(80), ti);
        }
        assert!(!cb.snapshot(t_recover + Duration::from_millis(200)).circuit_open);
        assert_eq!(cb.snapshot(t_recover + Duration::from_millis(200)).circuit_trips, 1);
    }
}
