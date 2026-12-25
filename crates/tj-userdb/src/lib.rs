pub mod scel;

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tj_core::{AppDomain, PathStep, SyllableTable};

#[derive(Debug, Error)]
pub enum UserDbError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("invalid dict format: {0}")]
    InvalidFormat(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserWordEntry {
    pub word: String,
    pub pinyin: String,
    pub segmented_pinyin: String,
    pub count: u32,
    pub last_used_sec: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonalEntityKind {
    Phone,
    IdCard,
    Email,
    Ip,
    Url,
    LongNumber,
    Address,
}

impl PersonalEntityKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Phone => "手机",
            Self::IdCard => "身份证",
            Self::Email => "邮箱",
            Self::Ip => "IP",
            Self::Url => "网址",
            Self::LongNumber => "号码",
            Self::Address => "地址",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s {
            "phone" => Self::Phone,
            "id_card" => Self::IdCard,
            "email" => Self::Email,
            "ip" => Self::Ip,
            "url" => Self::Url,
            "address" => Self::Address,
            _ => Self::LongNumber,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersonalEntity {
    pub kind: PersonalEntityKind,
    pub value: String,
    pub count: u32,
    pub last_used_sec: u64,
    /// 用户自定义分类名（如「工号」「银行卡」「服务器」），向后兼容旧版 userdb.json
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_category: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PersonalTextSource {
    Commit,
    Manual,
    Snippet,
}

impl PersonalEntity {
    pub fn effective_label(&self) -> &str {
        self.custom_category
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.kind.label())
    }

    pub fn effective_kind_key(&self) -> String {
        if let Some(cat) = self.custom_category.as_deref().filter(|s| !s.trim().is_empty()) {
            format!("custom:{cat}")
        } else {
            match self.kind {
                PersonalEntityKind::Phone => "phone",
                PersonalEntityKind::IdCard => "id_card",
                PersonalEntityKind::Email => "email",
                PersonalEntityKind::Ip => "ip",
                PersonalEntityKind::Url => "url",
                PersonalEntityKind::LongNumber => "long_number",
                PersonalEntityKind::Address => "address",
            }
            .to_string()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedUserDb {
    version: u32,
    words: Vec<UserWordEntry>,
    bigrams: Vec<(String, String, u32, u64)>,
    pinned: Vec<(String, String, u8)>,
    blocked: Vec<(String, String)>,
    /// 分应用场景语境词频：(domain_id, pinyin_key, word, count, last_used_sec)，向后兼容旧版 userdb.json
    #[serde(default)]
    domain_words: Vec<(u8, String, String, u32, u64)>,
    /// 个人实体智能记忆（手机号 / 身份证 / 邮箱 / IP / 网址 / 长数字 / 收件地址），向后兼容旧版 userdb.json
    #[serde(default)]
    personal_entities: Vec<PersonalEntity>,
    /// 个人智能记忆用户自定义分类列表，向后兼容旧版 userdb.json
    #[serde(default)]
    custom_personal_categories: Vec<String>,
    /// 独立词库调用方的兼容状态。交互会话不从磁盘接续未完成的短词。
    #[serde(default)]
    last_short_commit: Option<(String, String, u64)>,
    /// 分次连续上屏待合成对：(w1, w2, hits, last_ts)，短 TTL 持久化，向后兼容旧版 userdb.json
    #[serde(default)]
    recent_pairs: Vec<(String, String, u8, u64)>,
}

/// Portable data excludes short-lived commit and undo state. Version 1 JSON is still readable.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserBackup {
    #[serde(flatten)]
    data: PersistedUserDb,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<PersistedAdaptProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    external: Option<Vec<UserWordEntry>>,
}

impl UserBackup {
    pub fn word_count(&self) -> usize { self.data.words.len() }

    pub fn validate(&self) -> Result<(), UserDbError> {
        if self.data.version != 1 || self.profile.as_ref().is_some_and(|p| p.version != 1)
            || self.data.words.iter().chain(self.external.iter().flatten()).any(|entry| {
                entry.pinyin.is_empty() || entry.word.is_empty() || entry.pinyin.len() > 4096
                    || entry.word.len() > 65536 || entry.segmented_pinyin.len() > 8192
            })
        {
            return Err(UserDbError::InvalidFormat("不兼容的个人词库".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedAdaptProfile {
    version: u32,
    #[serde(default)]
    skipped_top: Vec<(String, String, u32, u64)>,
    #[serde(default)]
    fresh_vocab: Vec<(String, u32, u64)>,
    #[serde(default = "default_adapt_ema")]
    typo_accept_ema: f64,
    #[serde(default)]
    total_commits: u64,
    #[serde(default)]
    total_skips: u64,
}

fn default_adapt_ema() -> f64 {
    0.50
}

#[derive(Debug, Clone)]
struct AdaptUndo {
    skipped_keys: Vec<(String, String)>,
    cleared_skip: Option<((String, String), (u32, u64))>,
    fresh_word: Option<String>,
    prev_ema: f64,
}

const MAX_RECENT_PICKS: usize = 256;
const PICK_FULL_WEIGHT_SECS: u64 = 1800;
const PICK_LIFETIME_SECS: u64 = 7200;

#[derive(Debug, Clone)]
struct RecentPick {
    pinyin: String,
    domain: AppDomain,
    deep_single: bool,
    bonus: f64,
    ts: u64,
}

#[derive(Debug, Clone)]
struct LastCommitRecord {
    id: u64,
    domain: AppDomain,
    full_py: Option<(String, String, String)>, // (pinyin_key, seg_py, word)
    staged_long_undo: Option<PendingUndo>,
    pick_undo: Option<Option<RecentPick>>, // 未深选 / 首次深选 / 覆盖上次深选
    merged_word: Option<(String, String, String)>,
    pair_undo: Option<PendingUndo>,
    /// 连续单姓(1字) + 名1(1字) 上屏的短暂内存衔接（供第 3 字落定后自动合成 3 字人名，不写盘、切窗即失效）
    surname_pair_chain: Option<(String, String, u64)>,
    bigrams: Vec<(String, String)>,
    adapt_undo: Option<AdaptUndo>,
    word: String,
    committed_sec: u64,
}

/// 一等用户记忆数据库：支持自造词学习、分次连续上屏自动合成、Unigram/Bigram 时间衰减调频、简拼同步召回、置顶、删除记忆、屏蔽与离线个人自适应调节
pub struct UserDb {
    path: Option<PathBuf>,
    /// pinyin_key (无撇号) -> entries
    by_pinyin: FxHashMap<String, Vec<UserWordEntry>>,
    /// jianpin (首字母) -> (word, seg_pinyin, count, last_used_sec)
    by_jianpin: FxHashMap<String, Vec<(String, String, u32, u64)>>,
    /// (prev_word, word) -> (count, last_used_sec)
    bigrams: FxHashMap<(String, String), (u32, u64)>,
    /// Bigram 倒排索引：prev_word -> Vec<next_word>，使联想查询从 O(N) 降为 O(1) 查桶
    bigrams_by_prev: FxHashMap<String, Vec<String>>,
    /// 超长多步偶发句内存观察池（(pinyin_key, word) -> (hits, last_sec)，第 2 次命中才晋升永久词库）
    staging_long_phrases: PendingHits,
    /// 手动导入的外部词库（独立持久化于 external_dicts.json，挂入 cell 层，不污染 userdb.json）
    external_words: Vec<UserWordEntry>,
    /// 按输入串直接查找置顶词。每个编码下按置顶先后排列，0 为首选。
    pinned: FxHashMap<String, Vec<(String, u8)>>,
    /// 按编码分组，支持直接借用候选文字查询。磁盘仍保存 (编码, 文字)。
    blocked: FxHashMap<String, FxHashSet<String>>,
    /// 每个词最近一次手选，在相同读音和应用场景内生效，不虚增真实 count。
    deep_picks: FxHashMap<String, RecentPick>,
    /// 自定义短语码表直出：code (纯小写字母) -> Vec<(展开内容或含$date变量, 期望位置/权重)>
    custom_macros: FxHashMap<String, Vec<(String, u32)>>,
    /// 常用语前 3 字首字母内存触发索引：code (2~3 位小写字母) -> Vec<常用语全文>
    snippet_triggers: FxHashMap<String, Vec<String>>,
    /// 按需勾选的垂直分类词库层（内存动态热挂载，绝不混入 userdb.json 污染个人自造词）
    cell_by_pinyin: FxHashMap<String, Vec<UserWordEntry>>,
    cell_by_jianpin: FxHashMap<String, Vec<(String, String, u32, u64)>>,
    enabled_cell_dicts: Vec<String>,
    /// 短状态：上一次短词上屏记录 (word, seg_pinyin, unix_sec)，用于分次连续上屏自动合成词
    /// 无输入会话的直接调用方使用。交互输入由提交标识验证连续性。
    last_short_commit: Option<(String, String, u64)>,
    /// 需要重复确认的相邻短词 (w1, w2) -> (出现次数, 最近命中时间)。
    /// 条目 10 分钟 TTL 内有效并随 userdb.json 持久化，防误造也防重启清零
    recent_pair_hits: PendingHits,
    /// 内存态：最近一次上屏学习记录，供「误选后立刻退格删光」自动回撤降权
    last_commit: Option<LastCommitRecord>,
    /// 当前活跃应用语境（General / Code / Chat，不落盘进程名）
    active_domain: AppDomain,
    /// 分场景语境词频：(domain_id, pinyin_key, word) -> (count, last_used_sec)
    domain_words: FxHashMap<(u8, String, String), (u32, u64)>,
    /// 个人实体智能记忆（手机号 / 身份证 / 邮箱 / IP / 网址 / 长数字 / 收件地址）
    personal_entities: Vec<PersonalEntity>,
    /// 个人智能记忆用户自定义分类列表
    custom_personal_categories: Vec<String>,
    /// 个人自适应调节：被跳过负反馈 (clean_py, word) -> (skip_count, last_used_sec)
    skipped_top: FxHashMap<(String, String), (u32, u64)>,
    /// 个人自适应调节：离线新词 OOV 补偿 word -> (hits, last_used_sec)
    fresh_vocab: FxHashMap<String, (u32, u64)>,
    /// 个人自适应调节：纠错采纳率 EMA（0.15..=0.85，默认 0.50）
    typo_accept_ema: f64,
    adapt_total_commits: u64,
    adapt_total_skips: u64,
    revision: u64,
}

impl Default for UserDb {
    fn default() -> Self {
        Self {
            path: None,
            by_pinyin: FxHashMap::default(),
            by_jianpin: FxHashMap::default(),
            bigrams: FxHashMap::default(),
            bigrams_by_prev: FxHashMap::default(),
            staging_long_phrases: FxHashMap::default(),
            external_words: Vec::new(),
            pinned: FxHashMap::default(),
            blocked: FxHashMap::default(),
            deep_picks: FxHashMap::default(),
            custom_macros: FxHashMap::default(),
            snippet_triggers: FxHashMap::default(),
            cell_by_pinyin: FxHashMap::default(),
            cell_by_jianpin: FxHashMap::default(),
            enabled_cell_dicts: Vec::new(),
            last_short_commit: None,
            recent_pair_hits: FxHashMap::default(),
            last_commit: None,
            active_domain: AppDomain::General,
            domain_words: FxHashMap::default(),
            personal_entities: Vec::new(),
            custom_personal_categories: Vec::new(),
            skipped_top: FxHashMap::default(),
            fresh_vocab: FxHashMap::default(),
            typo_accept_ema: 0.50,
            adapt_total_commits: 0,
            adapt_total_skips: 0,
            revision: 0,
        }
    }
}

/// 解码时对用户词库的只读视图。临时查表键仅在当前查询中复用。
pub struct UserScoring<'a> {
    db: &'a UserDb,
    now: u64,
    bigram: (String, String),
    domain: (u8, String, String),
}

impl UserScoring<'_> {
    /// 计算带精细时间衰减 + 短期会话热词 + 分应用场景语境的 Unigram 加成：
    /// - 单次词（count==1）随 30 天半衰期平滑退热至 0.15 底权（防止半年前误打永久占坑）；
    /// - 多次高频词保留 0.35 长期底权，15 分钟内刚使用过的词获短期会话热词加成；
    /// - 在 Code / Chat 场景下，叠加本场景专属学习记录，实现“写代码优先技术词、聊天优先口语词”。
    pub fn unigram_boost(&mut self, pinyin_key: &str, word: &str) -> f64 {
        let now = self.now;
        let mut boost = 0.0;
        if let Some(list) = self.db.by_pinyin.get(pinyin_key) {
            if let Some(entry) = list.iter().find(|e| e.word == word) {
                let decay = time_decay_at(entry.last_used_sec, now);
                // 双指数平滑衰减：
                // - 单次词（count<=1）长期底权收敛至 0.06（30 天后自然退热释放给上下文神经重排）；
                // - 多次高频词保留 0.35 长期底权；
                // - 短期会话热词由平滑短周期指数（时间常数 40 分钟）替代 900s 硬阶跃，消除突降割裂感。
                let floor = if entry.count <= 1 { 0.06 } else { 0.35 };
                let recency_burst = short_recency_burst_at(entry.last_used_sec, now);
                boost += (1.0 + entry.count as f64).ln() * (floor + (1.0 - floor) * decay)
                    + recency_burst;
            }
        }
        boost += self.db.recent_pick_bonus(word, pinyin_key, now);
        if self.db.active_domain != AppDomain::General && !self.db.domain_words.is_empty() {
            pinyin_key.clone_into(&mut self.domain.1);
            word.clone_into(&mut self.domain.2);
            if let Some(&(cnt, ts)) = self.db.domain_words.get(&self.domain) {
                let d_decay = time_decay_at(ts, now);
                boost += 0.70 * (1.0 + cnt as f64).ln() * (0.25 + 0.75 * d_decay);
            }
        }
        boost
    }

    /// 计算带时间衰减的用户 Bigram 对数加成
    pub fn bigram_boost(&mut self, prev_word: &str, word: &str) -> f64 {
        if self.db.bigrams.is_empty() {
            return 0.0;
        }
        prev_word.clone_into(&mut self.bigram.0);
        word.clone_into(&mut self.bigram.1);
        let Some(&(cnt, ts)) = self.db.bigrams.get(&self.bigram) else {
            return 0.0;
        };
        let decay = time_decay_at(ts, self.now);
        (1.0 + cnt as f64).ln() * (0.4 + 0.6 * decay)
    }

    /// 个人自适应：被跳过负反馈软降权（<= 0.0，带 30 天衰减；无记录时零开销返回 0.0）
    /// 若当前处于特定应用域（Code/Chat）且该词已在当前域显式习得，则不受其他应用域产生的全局跳过惩罚干扰。
    #[inline]
    pub fn skip_penalty(&self, pinyin_key: &str, word: &str) -> f64 {
        self.skip_penalty_for(pinyin_key, pinyin_key, word)
    }

    /// `typed_key` 是用户实际敲入的编码（skipped_top 的记账键，支持简拼/残尾）；
    /// `full_pinyin_key` 是候选词完整拼音（仅用于查分应用域习得豁免）。
    #[inline]
    pub fn skip_penalty_for(&self, typed_key: &str, full_pinyin_key: &str, word: &str) -> f64 {
        if self.db.skipped_top.is_empty() || typed_key.is_empty() || word.is_empty() {
            return 0.0;
        }
        if self.db.active_domain != AppDomain::General && !self.db.domain_words.is_empty() {
            let dk = (
                self.domain.0,
                full_pinyin_key.to_string(),
                word.to_string(),
            );
            if self.db.domain_words.contains_key(&dk) {
                return 0.0;
            }
        }
        let Some(&(cnt, ts)) = self
            .db
            .skipped_top
            .get(&(typed_key.to_string(), word.to_string()))
        else {
            return 0.0;
        };
        let decay = time_decay_at(ts, self.now);
        // 单次偶然跳过仅施以极轻且无永久底权的探测软降权，避免 1 次测试/偶发点选把超高频日常词长期打下 #1；
        // 累计跳过 >= 2 次表明用户稳定偏好其他同音词，再启动标准对数降权。
        if cnt <= 1 {
            return -(0.28 * decay);
        }
        let raw = (1.45 * (cnt as f64).ln()).min(4.2);
        -(raw * (0.15 + 0.85 * decay))
    }

    /// 个人自适应：离线新词 OOV 补偿（0.0..=2.4，用于抵消静态老语料 `.gram` 对本地高频新词的 OOV/低分悬崖）
    #[inline]
    pub fn fresh_vocab_oov_relief(&self, word: &str) -> f64 {
        if self.db.fresh_vocab.is_empty() || word.is_empty() {
            return 0.0;
        }
        let Some(&(hits, ts)) = self.db.fresh_vocab.get(word) else {
            return 0.0;
        };
        let decay = time_decay_at(ts, self.now);
        let raw = (0.95 * (1.0 + hits as f64).ln()).min(2.4);
        raw * (0.30 + 0.70 * decay)
    }

    /// 个人自适应：基于个人纠错采纳率 EMA 的纠错惩罚缩放因子（默认 1.00，范围 0.88..=1.14）
    #[inline]
    pub fn typo_penalty_scale(&self) -> f64 {
        self.db.typo_penalty_scale()
    }
}

impl UserDb {
    pub fn in_memory() -> Self {
        Self::default()
    }

    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, UserDbError> {
        let p = path.as_ref().to_path_buf();
        let mut db = if !p.exists() {
            Self {
                path: Some(p.clone()),
                ..Default::default()
            }
        } else {
            let raw = fs::read_to_string(&p)?;
            let data: PersistedUserDb = serde_json::from_str(&raw)?;
            let mut db = Self {
                path: Some(p.clone()),
                ..Default::default()
            };
            for w in data.words {
                db.insert_word_internal(w);
            }
            for (prev, cur, cnt, ts) in data.bigrams {
                db.upsert_bigram_max(prev, cur, cnt, ts);
            }
            for (py, w, slot) in data.pinned {
                db.set_pin(&py, &w, slot);
            }
            for (py, w) in data.blocked {
                db.blocked.entry(py).or_default().insert(w);
            }
            for (dom, py, w, cnt, ts) in data.domain_words {
                if dom != 0 && cnt > 0 {
                    db.domain_words.insert((dom, py, w), (cnt, ts));
                }
            }
            db.personal_entities = data.personal_entities;
            db.custom_personal_categories = data.custom_personal_categories;
            let now = now_unix_secs();
            db.last_short_commit = data
                .last_short_commit
                .filter(|(w, _, ts)| !w.is_empty() && within_window(now, *ts, PAIR_CHAIN_GAP_SECS));
            let mut pairs = data.recent_pairs;
            if pairs.len() > MAX_PENDING_HITS {
                pairs.sort_unstable_by_key(|row| std::cmp::Reverse(row.3));
            }
            for (prev, cur, hits, ts) in pairs {
                if hits > 0
                    && !prev.is_empty()
                    && !cur.is_empty()
                    && within_window(now, ts, PAIR_SYNTH_TTL_SECS)
                {
                    db.recent_pair_hits.insert((prev, cur), (hits, ts));
                    if db.recent_pair_hits.len() >= MAX_PENDING_HITS {
                        break;
                    }
                }
            }
            db.sort_personal_entities();
            db
        };
        // 自动加载同目录 custom_phrases.tsv（不存在则自动生成带注释模板，支持任意码表直出与 $date/$time 变量）
        if let Some(dir) = p.parent() {
            let custom_path = dir.join("custom_phrases.tsv");
            if !custom_path.exists() {
                let _ = fs::create_dir_all(dir);
                let _ = fs::write(
                    &custom_path,
                    concat!(
                        "# 桐家输入法自定义短语（保存后立即生效）\n",
                        "# 格式：输出内容<Tab>触发简码<Tab>顺位（1=首选，2=第2位，默认2）\n",
                        "# 支持动态变量：$date (今天日期)  $time (当前时间)  $datetime (日期时间)  $weekday (星期几)\n",
                    ),
                );
            }
            if custom_path.exists() {
                let _ = db.load_custom_phrases_file(&custom_path);
            }
            let ext_path = dir.join("external_dicts.json");
            if ext_path.exists() {
                let _ = db.load_external_dicts_file(&ext_path);
            }
            let adapt_path = dir.join("personal_profile.json");
            if adapt_path.exists() {
                let _ = db.load_adapt_profile_file(&adapt_path);
            }
        }
        Ok(db)
    }

    fn adapt_profile_path(&self) -> Option<PathBuf> {
        self.path
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.join("personal_profile.json")))
    }

    fn load_adapt_profile_file(&mut self, path: &Path) -> Result<(), UserDbError> {
        let raw = fs::read_to_string(path)?;
        let prof: PersistedAdaptProfile = serde_json::from_str(&raw)?;
        self.skipped_top.clear();
        for (py, w, cnt, ts) in prof.skipped_top {
            if cnt > 0 && !py.is_empty() && !w.is_empty() {
                self.skipped_top.insert((py, w), (cnt, ts));
            }
        }
        self.fresh_vocab.clear();
        for (w, cnt, ts) in prof.fresh_vocab {
            if cnt > 0 && !w.is_empty() {
                self.fresh_vocab.insert(w, (cnt, ts));
            }
        }
        self.typo_accept_ema = prof.typo_accept_ema.clamp(0.15, 0.85);
        self.adapt_total_commits = prof.total_commits;
        self.adapt_total_skips = prof.total_skips;
        Ok(())
    }

    fn unique_tmp_path(path: &Path) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut os = path.as_os_str().to_os_string();
        os.push(format!(".{}.{}.tmp", std::process::id(), seq));
        PathBuf::from(os)
    }

    fn save_adapt_profile(&self) -> Result<(), UserDbError> {
        let Some(path) = self.adapt_profile_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let payload = self.profile_snapshot();
        let tmp = Self::unique_tmp_path(&path);
        let serialized = serde_json::to_string(&payload)?;
        {
            use std::io::Write;
            let mut file = fs::File::create(&tmp)?;
            file.write_all(serialized.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// 个人自适应纠错缩放因子：默认 EMA=0.50 -> 1.00；常采纳纠错 -> 略放宽至 0.88；常拒绝纠错 -> 略收紧至 1.14
    #[inline]
    pub fn typo_penalty_scale(&self) -> f64 {
        let ema = self.typo_accept_ema.clamp(0.15, 0.85);
        (1.0 + (0.50 - ema) * 0.36).clamp(0.88, 1.14)
    }

    /// 离线个人自适应反馈观察：在真实选词提交后调用（无云端依赖、自动闭环、可一键重置）：
    /// - 仅在无中文前文（或被跳过项本身含纠错）时记录 `skipped_top` 负反馈，避免跨上下文同音词互伤；
    /// - 选中某词立即平反其历史跳过记录；
    /// - 对 2~6 字纯中文常用词累积 `fresh_vocab`，自动抵消静态老语料 `.gram` OOV 鸿沟；
    /// - 平滑更新个人纠错采纳率 EMA。
    pub fn observe_selection_feedback(
        &mut self,
        clean_py: &str,
        chosen_word: &str,
        chosen_had_typo: bool,
        skipped_top_words: &[(&str, bool)],
        has_ctx: bool,
    ) {
        if clean_py.is_empty() || chosen_word.is_empty() {
            return;
        }
        let now = now_unix_secs();
        let prev_ema = self.typo_accept_ema;
        self.adapt_total_commits = self.adapt_total_commits.saturating_add(1);

        // 1. 选中的词立即平反历史跳过惩罚（备份旧值供误选退格撤销时无损还原）
        let clear_key = (clean_py.to_string(), chosen_word.to_string());
        let cleared_skip = self
            .skipped_top
            .remove(&clear_key)
            .map(|old| (clear_key, old));

        // 2. 记录被跳过的前排候选（限 2 条；有中文前文时仅惩罚带纠错的前排项，绝不误伤正常同音词）
        let mut recorded_skips: Vec<(String, String)> = Vec::new();
        let mut skipped_any_typo = false;
        for &(sw, sw_had_typo) in skipped_top_words.iter().take(2) {
            if sw.is_empty() || sw == chosen_word {
                continue;
            }
            if sw_had_typo {
                skipped_any_typo = true;
            }
            if !has_ctx || sw_had_typo {
                if self.skipped_top.len() >= 512 {
                    self.skipped_top
                        .retain(|_, &mut (_, ts)| now.saturating_sub(ts) <= 60 * 86400);
                }
                let key = (clean_py.to_string(), sw.to_string());
                let e = self.skipped_top.entry(key.clone()).or_insert((0, now));
                e.0 = e.0.saturating_add(1).min(20);
                e.1 = now;
                recorded_skips.push(key);
                self.adapt_total_skips = self.adapt_total_skips.saturating_add(1);
            }
        }

        // 3. 记录本地新词 / 高频词（2~6 字纯中文），用于离线 OOV 补偿
        let chars = chosen_word.chars().count();
        let is_pure_cjk = chosen_word
            .chars()
            .all(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
        let mut recorded_fresh: Option<String> = None;
        if (2..=6).contains(&chars) && is_pure_cjk {
            if self.fresh_vocab.len() >= 512 {
                self.fresh_vocab
                    .retain(|_, &mut (_, ts)| now.saturating_sub(ts) <= 90 * 86400);
            }
            let e = self
                .fresh_vocab
                .entry(chosen_word.to_string())
                .or_insert((0, now));
            e.0 = e.0.saturating_add(1).min(50);
            e.1 = now;
            recorded_fresh = Some(chosen_word.to_string());
        }

        // 4. EMA 校准纠错风格（仅在涉及纠错接受/拒绝的真实信号时平滑移动）
        if chosen_had_typo {
            self.typo_accept_ema = (self.typo_accept_ema * 0.94 + 0.06 * 1.0).clamp(0.15, 0.85);
        } else if skipped_any_typo {
            self.typo_accept_ema = (self.typo_accept_ema * 0.94 + 0.06 * 0.0).clamp(0.15, 0.85);
        }

        if let Some(ref mut rec) = self.last_commit {
            rec.adapt_undo = Some(AdaptUndo {
                skipped_keys: recorded_skips,
                cleared_skip,
                fresh_word: recorded_fresh,
                prev_ema,
            });
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// 重置全部本地个人自适应调节参数并落盘，返回清理的记录条数
    pub fn reset_auto_adapt(&mut self) -> usize {
        let count = self.skipped_top.len() + self.fresh_vocab.len();
        self.skipped_top.clear();
        self.fresh_vocab.clear();
        self.typo_accept_ema = 0.50;
        self.adapt_total_commits = 0;
        self.adapt_total_skips = 0;
        self.revision = self.revision.wrapping_add(1);
        let _ = self.save_adapt_profile();
        count
    }

    /// 获取个人自适应状态摘要：(已降权跳过词数, 新词OOV补偿数, 纠错采纳EMA, 累计学习次数)
    pub fn auto_adapt_summary(&self) -> (usize, usize, f64, u64) {
        (
            self.skipped_top.len(),
            self.fresh_vocab.len(),
            self.typo_accept_ema,
            self.adapt_total_commits,
        )
    }

    fn external_dicts_path(&self) -> Option<PathBuf> {
        self.path
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.join("external_dicts.json")))
    }

    fn load_external_dicts_file(&mut self, path: &Path) -> Result<usize, UserDbError> {
        let raw = fs::read_to_string(path)?;
        let words: Vec<UserWordEntry> = serde_json::from_str(&raw)?;
        let mut loaded = 0usize;
        for w in words {
            self.index_into_cell_layer(&w);
            self.external_words.push(w);
            loaded += 1;
        }
        Ok(loaded)
    }

    fn save_external_dicts(&self) -> Result<(), UserDbError> {
        let Some(path) = self.external_dicts_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let serialized = serde_json::to_string(&self.external_words)?;
        {
            use std::io::Write;
            let mut file = fs::File::create(&tmp)?;
            file.write_all(serialized.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    fn index_into_cell_layer(&mut self, entry: &UserWordEntry) {
        let list = self.cell_by_pinyin.entry(entry.pinyin.clone()).or_default();
        if let Some(existing) = list.iter_mut().find(|e| e.word == entry.word) {
            existing.count = existing.count.max(entry.count);
        } else {
            list.push(entry.clone());
        }
        list.sort_by(|a, b| b.count.cmp(&a.count));

        let chars = entry.word.chars().count();
        let starts_with_particle = matches!(
            entry.word.chars().next(),
            Some('的' | '地' | '得' | '了' | '着' | '过')
        );
        if (2..=16).contains(&chars) && !(starts_with_particle && chars <= 4) {
            let jp = SyllableTable::global().initials_of(if entry.segmented_pinyin.is_empty() {
                &entry.pinyin
            } else {
                &entry.segmented_pinyin
            });
            if jp.len() == chars {
                let jp_list = self.cell_by_jianpin.entry(jp).or_default();
                if let Some(ex) = jp_list.iter_mut().find(|x| x.0 == entry.word) {
                    ex.2 = ex.2.max(entry.count);
                } else {
                    jp_list.push((
                        entry.word.clone(),
                        entry.segmented_pinyin.clone(),
                        entry.count,
                        entry.last_used_sec,
                    ));
                }
                jp_list.sort_by(|a, b| b.2.cmp(&a.2));
            }
        }
    }

    fn upsert_bigram_add(&mut self, prev: String, next: String, now: u64) {
        let key = (prev.clone(), next.clone());
        let existed = self.bigrams.contains_key(&key);
        let e = self.bigrams.entry(key).or_insert((0, now));
        e.0 = e.0.saturating_add(1);
        e.1 = now;
        if !existed {
            let bucket = self.bigrams_by_prev.entry(prev).or_default();
            if !bucket.iter().any(|w| w == &next) {
                bucket.push(next);
            }
        }
    }

    fn upsert_bigram_max(&mut self, prev: String, next: String, cnt: u32, ts: u64) {
        let key = (prev.clone(), next.clone());
        let existed = self.bigrams.contains_key(&key);
        let e = self.bigrams.entry(key).or_insert((0, 0));
        e.0 = e.0.max(cnt);
        e.1 = e.1.max(ts);
        if !existed {
            let bucket = self.bigrams_by_prev.entry(prev).or_default();
            if !bucket.iter().any(|w| w == &next) {
                bucket.push(next);
            }
        }
    }

    fn decrement_bigram(&mut self, key: &(String, String)) {
        let mut drop_key = false;
        if let Some((cnt, _)) = self.bigrams.get_mut(key) {
            *cnt = cnt.saturating_sub(1);
            if *cnt == 0 {
                drop_key = true;
            }
        }
        if drop_key {
            self.bigrams.remove(key);
            if let Some(bucket) = self.bigrams_by_prev.get_mut(&key.0) {
                bucket.retain(|w| w != &key.1);
                if bucket.is_empty() {
                    self.bigrams_by_prev.remove(&key.0);
                }
            }
        }
    }

    pub fn custom_phrases_path(&self) -> Option<PathBuf> {
        self.path
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.join("custom_phrases.tsv")))
    }

    /// 热重载 custom_phrases.tsv（不丢已学习的个人自造词）
    pub fn reload_custom_phrases(&mut self) -> Result<usize, UserDbError> {
        self.custom_macros.clear();
        if let Some(cp) = self.custom_phrases_path() {
            if cp.exists() {
                let n = self.load_custom_phrases_file(&cp)?;
                self.revision = self.revision.wrapping_add(1);
                return Ok(n);
            }
        }
        Ok(0)
    }

    /// 查询自定义短语码表直出候选（返回 `(展开内容或变量模板, 顺位/权重)`）
    pub fn lookup_custom_macros(&self, code: &str) -> &[(String, u32)] {
        self.custom_macros
            .get(code)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// 重建常用语首字母触发索引（仅驻留内存，不写入 userdb.json / custom_phrases.tsv）
    pub fn set_snippet_triggers(&mut self, pairs: Vec<(String, String)>) {
        self.snippet_triggers.clear();
        for (code, text) in pairs {
            if code.len() >= 2 && !text.is_empty() {
                let entry = self.snippet_triggers.entry(code).or_default();
                if !entry.iter().any(|x| x == &text) {
                    entry.push(text);
                }
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn lookup_snippet_triggers(&self, code: &str) -> &[String] {
        self.snippet_triggers
            .get(code)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// 加载文本自定义短语文件（格式：`词或短语\t触发编码\t可选顺位或权重`，支持 `#` 注释）
    pub fn load_custom_phrases_file<P: AsRef<Path>>(&mut self, path: P) -> Result<usize, UserDbError> {
        let raw = fs::read_to_string(path)?;
        let now = now_unix_secs();
        let mut loaded = 0usize;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let mut cols = trimmed.split('\t');
            let Some(word) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(py_raw) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let weight: u32 = cols
                .next()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .unwrap_or(2);
            let clean_py: String = py_raw
                .bytes()
                .filter(|b| b.is_ascii_alphabetic())
                .map(|b| b.to_ascii_lowercase() as char)
                .collect();
            if clean_py.is_empty() {
                continue;
            }
            // 注册到码表直出通道（支持邮箱、地址、手机号、英文数字、$date 等任意内容）
            let list = self.custom_macros.entry(clean_py.clone()).or_default();
            if !list.iter().any(|(w, _)| w == word) {
                list.push((word.to_string(), weight));
            }
            // 若为纯中文词条且非模板变量，同步并入拼音词库以支持连句和简拼
            if word.chars().all(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) && !word.contains('$') {
                let seg_py = py_raw.replace(' ', "'").to_ascii_lowercase();
                self.insert_word_internal(UserWordEntry {
                    word: word.to_string(),
                    pinyin: clean_py.clone(),
                    segmented_pinyin: seg_py,
                    count: weight.max(10),
                    last_used_sec: now,
                });
                if weight >= 100 {
                    self.set_pin(&clean_py, word, 0);
                }
            }
            loaded += 1;
        }
        Ok(loaded)
    }

    pub fn save(&self) -> Result<(), UserDbError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut words = Vec::new();
        for list in self.by_pinyin.values() {
            words.extend(list.iter().cloned());
        }
        let bigrams = self
            .bigrams
            .iter()
            .map(|((p, w), &(c, ts))| (p.clone(), w.clone(), c, ts))
            .collect();
        let pinned = self.saved_pins();
        let blocked = self.list_blocked();
        let domain_words = self
            .domain_words
            .iter()
            .map(|((dom, py, w), &(cnt, ts))| (*dom, py.clone(), w.clone(), cnt, ts))
            .collect();

        let now = now_unix_secs();
        let recent_pairs = self
            .recent_pair_hits
            .iter()
            .filter(|(_, (_, ts))| within_window(now, *ts, PAIR_SYNTH_TTL_SECS))
            .map(|((a, b), &(h, ts))| (a.clone(), b.clone(), h, ts))
            .collect();

        let payload = PersistedUserDb {
            version: 1,
            words,
            bigrams,
            pinned,
            blocked,
            domain_words,
            personal_entities: self.personal_entities.clone(),
            custom_personal_categories: self.custom_personal_categories.clone(),
            last_short_commit: self.last_short_commit.as_ref()
                .filter(|(_, _, ts)| within_window(now, *ts, PAIR_CHAIN_GAP_SECS))
                .cloned(),
            recent_pairs,
        };
        // 原子写入：使用紧凑 JSON 减小体积与序列化开销，先写唯一临时文件并 sync_all 落盘后再 rename
        let tmp = Self::unique_tmp_path(path);
        let serialized = serde_json::to_string(&payload)?;
        {
            use std::io::Write;
            let mut file = fs::File::create(&tmp)?;
            file.write_all(serialized.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        self.save_adapt_profile()
    }

    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    #[inline]
    pub fn active_domain(&self) -> AppDomain {
        self.active_domain
    }

    /// 切换当前活跃应用语境（仅当场景真正变化时更新 revision 触发增量缓存刷新）
    pub fn set_active_domain(&mut self, domain: AppDomain) {
        if self.active_domain != domain {
            self.active_domain = domain;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// 记录一次真实上屏事件：自动学习整词自造词 + 各分词 Unigram + 相邻词 Bigram + 简拼索引
    pub fn observe_commit(
        &mut self,
        prev_context_word: Option<&str>,
        committed_text: &str,
        steps: &[PathStep],
    ) {
        self.observe_commit_with_rank(prev_context_word, committed_text, steps, 0);
    }

    /// 直接词库接口用于离线学习。交互输入必须走 observe_session_commit 以验证焦点。
    pub fn observe_commit_with_rank(
        &mut self,
        prev_context_word: Option<&str>,
        committed_text: &str,
        steps: &[PathStep],
        selected_idx: usize,
    ) {
        if committed_text.is_empty() {
            return;
        }
        let prev_chain = self.last_commit.as_ref().and_then(|last| last.surname_pair_chain.clone());
        let prev = self.last_short_commit.take();
        self.learn_commit(prev_context_word, committed_text, steps, selected_idx, prev, prev_chain);
        self.last_short_commit = self.last_commit.as_ref().and_then(LastCommitRecord::short_word);
    }

    /// 输入会话只持有自己的上次提交标识。切换窗口、上文不连续、其间有其他会话
    /// 上屏或服务重启后，不得借用全局词库里最后一次输入来合词。
    pub fn observe_session_commit(
        &mut self,
        previous_id: Option<u64>,
        context: &str,
        committed_text: &str,
        steps: &[PathStep],
        selected_idx: usize,
    ) {
        if committed_text.is_empty() {
            return;
        }
        let valid_last = self.last_commit.as_ref().filter(|last| {
            previous_id == Some(last.id)
                && last.domain == self.active_domain
                && context.ends_with(&last.word)
        });
        let previous = valid_last.and_then(LastCommitRecord::short_word);
        let prev_chain = valid_last
            .and_then(|last| last.surname_pair_chain.as_ref())
            .filter(|(w, _, _)| context.ends_with(w))
            .cloned();
        self.last_short_commit = None;
        let prev_context_word = context.char_indices().rev().take(2).last()
            .map(|(i, _)| &context[i..]);
        self.learn_commit(prev_context_word, committed_text, steps, selected_idx, previous, prev_chain);
    }

    fn learn_commit(
        &mut self,
        prev_context_word: Option<&str>,
        committed_text: &str,
        steps: &[PathStep],
        selected_idx: usize,
        previous: Option<(String, String, u64)>,
        prev_surname_chain: Option<(String, String, u64)>,
    ) {
        let now = now_unix_secs();
        self.revision = self.revision.wrapping_add(1);
        let deep_bonus: f64 = if selected_idx >= 3 {
            1.15
        } else if selected_idx > 0 {
            0.75
        } else {
            0.0
        };

        // 1. 记录完整组合自造词与常用短句（1~16 字），并自动写入全拼 + 简拼召回表
        let char_len = committed_text.chars().count();
        let mut cur_seg_py = String::new();
        let mut cur_all_py = false;
        let mut rec_full_py: Option<(String, String, String)> = None;
        let mut staged_long_undo = None;
        let mut pick_undo = None;
        let mut rec_merged: Option<(String, String, String)> = None;
        let mut pair_undo = None;
        let mut next_surname_chain: Option<(String, String, u64)> = None;
        if (1..=16).contains(&char_len) && !steps.is_empty() {
            let mut full_py = String::new();
            let mut seg_py = String::new();
            let mut all_pinyin = true;
            for (i, st) in steps.iter().enumerate() {
                if !st.pinyin.bytes().all(|b| b.is_ascii_lowercase() || b == b'\'') {
                    all_pinyin = false;
                    break;
                }
                if i > 0 {
                    seg_py.push('\'');
                }
                seg_py.push_str(&st.pinyin);
                for b in st.pinyin.bytes() {
                    if b.is_ascii_lowercase() {
                        full_py.push(b as char);
                    }
                }
            }
            if all_pinyin && !full_py.is_empty() {
                // 超长多步偶发句（>=9 字且 >=4 步、默认首选上屏且尚未入正式词库）先入内存观察池，
                // 防止一次性长句膨胀 userdb.json；第 2 次命中自动晋升正式自造词与简拼索引。
                let already_known = self
                    .by_pinyin
                    .get(&full_py)
                    .is_some_and(|list| list.iter().any(|e| e.word == committed_text));
                let should_stage =
                    selected_idx == 0 && char_len >= 9 && steps.len() >= 4 && !already_known;
                let promote = !should_stage || {
                    let (hits, undo) = record_pending(
                        &mut self.staging_long_phrases,
                        (full_py.clone(), committed_text.to_string()),
                        now,
                        LONG_PHRASE_TTL_SECS,
                    );
                    if hits >= 2 {
                        self.staging_long_phrases.remove(&undo.key);
                    }
                    staged_long_undo = Some(undo);
                    hits >= 2
                };

                if promote {
                    self.bump_word(&full_py, &seg_py, committed_text, now);
                    if deep_bonus > 0.0 {
                        if self.deep_picks.len() >= MAX_RECENT_PICKS
                            && !self.deep_picks.contains_key(committed_text)
                        {
                            if let Some(oldest) = self.deep_picks.iter()
                                .min_by_key(|(_, pick)| pick.ts).map(|(word, _)| word.clone())
                            {
                                self.deep_picks.remove(&oldest);
                            }
                        }
                        pick_undo = Some(self.deep_picks.insert(committed_text.to_owned(), RecentPick {
                            pinyin: full_py.clone(),
                            domain: self.active_domain,
                            deep_single: selected_idx >= 8 && char_len == 1 && steps.len() == 1
                                && steps[0].kind == tj_core::EdgeKind::Exact
                                && committed_text.chars().all(tj_core::is_common_han),
                            bonus: deep_bonus,
                            ts: now,
                        }));
                    }
                    if self.active_domain != AppDomain::General {
                        let key = (
                            self.active_domain as u8,
                            full_py.clone(),
                            committed_text.to_string(),
                        );
                        let entry = self.domain_words.entry(key).or_insert((0, now));
                        entry.0 = entry.0.saturating_add(1);
                        entry.1 = now;
                    }
                    rec_full_py = Some((full_py, seg_py.clone(), committed_text.to_string()));
                }
                cur_seg_py = seg_py;
                cur_all_py = true;
            }
        }

        // 不把生词学习与常规句子的逐词上屏混为一谈。
        if cur_all_py && is_short_han_word(committed_text) {
            // 3 字逐字上屏人名自动合成（如 15 秒同焦点内依次选 周 -> 亦 -> 辰 => 自动合成「周亦辰」）：
            // 仅当第 1 字为常见单姓、3 字均为非虚词常见汉字时触发，撤回时随 merged_word 原子回滚。
            let cur_is_non_glue_single = char_len == 1
                && committed_text.chars().all(tj_core::is_common_han)
                && !is_sentence_glue_piece(committed_text);
            let mut tri_merged = false;
            if cur_is_non_glue_single {
                if let Some((pair_w, pair_seg, pair_ts)) = prev_surname_chain {
                    if within_window(now, pair_ts, PAIR_CHAIN_GAP_SECS) {
                        let merged_word = format!("{pair_w}{committed_text}");
                        let merged_seg = format!("{pair_seg}'{cur_seg_py}");
                        let merged_full: String = merged_seg
                            .bytes()
                            .filter(|b| b.is_ascii_lowercase())
                            .map(|b| b as char)
                            .collect();
                        if !merged_full.is_empty() {
                            self.bump_word(&merged_full, &merged_seg, &merged_word, now);
                            rec_merged = Some((merged_full, merged_seg, merged_word));
                            tri_merged = true;
                        }
                    }
                }
            }
            if !tri_merged {
                if let Some((prev_w, prev_seg, prev_ts)) = previous {
                    if within_window(now, prev_ts, PAIR_CHAIN_GAP_SECS) && is_short_han_word(&prev_w) {
                        if cur_is_non_glue_single
                            && prev_w.chars().count() == 1
                            && !is_sentence_glue_piece(&prev_w)
                            && prev_w.chars().next().is_some_and(tj_core::is_common_single_surname)
                        {
                            next_surname_chain = Some((
                                format!("{prev_w}{committed_text}"),
                                format!("{prev_seg}'{cur_seg_py}"),
                                now,
                            ));
                        }
                        let need_hits = pair_threshold(&prev_w, committed_text);
                        let confirmed = need_hits == 1 || {
                            let (hits, undo) = record_pending(
                                &mut self.recent_pair_hits,
                                (prev_w.clone(), committed_text.to_string()),
                                now,
                                PAIR_SYNTH_TTL_SECS,
                            );
                            pair_undo = Some(undo);
                            hits >= need_hits
                        };
                        if confirmed {
                            let merged_word = format!("{prev_w}{committed_text}");
                            let merged_seg = format!("{prev_seg}'{cur_seg_py}");
                            let merged_full: String = merged_seg
                                .bytes()
                                .filter(|b| b.is_ascii_lowercase())
                                .map(|b| b as char)
                                .collect();
                            if !merged_full.is_empty() {
                                self.bump_word(&merged_full, &merged_seg, &merged_word, now);
                                rec_merged = Some((merged_full, merged_seg, merged_word));
                            }
                        }
                    }
                }
            }
        }

        // 2. 记录逐段 Bigram 转移（供后续上下文/连续打字强预测，同步维护倒排索引）
        let mut prev = prev_context_word.map(|s| s.to_string());
        let mut rec_bigrams: Vec<(String, String)> = Vec::new();
        for st in steps {
            if let Some(p) = &prev {
                if !p.is_empty() && !st.word.is_empty() {
                    self.upsert_bigram_add(p.clone(), st.word.clone(), now);
                    rec_bigrams.push((p.clone(), st.word.clone()));
                }
            }
            prev = Some(st.word.clone());
        }

        self.last_commit = Some(LastCommitRecord {
            id: self.revision,
            domain: self.active_domain,
            full_py: rec_full_py,
            staged_long_undo,
            pick_undo,
            merged_word: rec_merged,
            pair_undo,
            surname_pair_chain: next_surname_chain,
            bigrams: rec_bigrams,
            adapt_undo: None,
            word: committed_text.to_string(),
            committed_sec: now,
        });
    }

    /// 只在最近选择的全额加分期内提供一个同读音、同应用类别的翻页单字。
    /// 复用临时选择记录，撤销、忘词和退出时自动失效。
    pub fn recent_deep_single(&self, pinyin: &str) -> Option<&str> {
        if self.deep_picks.is_empty() {
            return None;
        }
        let now = now_unix_secs();
        self.deep_picks.iter()
            .filter(|(_, pick)| pick.deep_single && pick.domain == self.active_domain
                && pick.pinyin == pinyin && within_window(now, pick.ts, PICK_FULL_WEIGHT_SECS))
            .max_by_key(|(_, pick)| pick.ts)
            .map(|(word, _)| word.as_str())
    }

    fn recent_pick_bonus(&self, word: &str, pinyin: &str, now: u64) -> f64 {
        let Some(pick) = self.deep_picks.get(word) else { return 0.0 };
        if pick.domain != self.active_domain || !within_window(now, pick.ts, PICK_LIFETIME_SECS)
            || !pick.pinyin.bytes().eq(pinyin.bytes().filter(|&b| b != b'\''))
        {
            return 0.0;
        }
        // 30 分钟内保留全额，之后逐渐淡出，满两小时归零。
        let elapsed = (now - pick.ts).saturating_sub(PICK_FULL_WEIGHT_SECS);
        pick.bonus * (1.0 - elapsed as f64 / (PICK_LIFETIME_SECS - PICK_FULL_WEIGHT_SECS) as f64)
    }

    /// 仅跟踪最后一次学习，切换应用或更新其他设置不会改变该标识。
    pub fn last_commit_id(&self) -> Option<u64> {
        self.last_commit.as_ref().map(|record| record.id)
    }

    /// 误选回撤自动降权：当用户刚上屏后短时间内立刻按退格删光该词时，扣回刚刚错误累加的词频、Bigram 与合词计数
    pub fn revert_last_commit(&mut self) -> Option<String> {
        let rec = self.last_commit.take()?;
        let now = now_unix_secs();
        if !within_window(now, rec.committed_sec, 15) {
            return None;
        }
        if let Some(previous) = rec.pick_undo {
            if let Some(pick) = previous {
                self.deep_picks.insert(rec.word.clone(), pick);
            } else {
                self.deep_picks.remove(&rec.word);
            }
        }
        if let Some(undo) = rec.staged_long_undo {
            undo.restore(&mut self.staging_long_phrases, now, LONG_PHRASE_TTL_SECS);
        }
        if let Some((py, seg, w)) = rec.full_py {
            self.unbump_word_by(&py, &seg, &w, 1);
            if rec.domain != AppDomain::General {
                let key = (rec.domain as u8, py, w);
                if let Some((count, _)) = self.domain_words.get_mut(&key) {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        self.domain_words.remove(&key);
                    }
                }
            }
        }
        if let Some((py, seg, w)) = rec.merged_word {
            self.unbump_word_by(&py, &seg, &w, 1);
        }
        if let Some(undo) = rec.pair_undo {
            undo.restore(&mut self.recent_pair_hits, now, PAIR_SYNTH_TTL_SECS);
        }
        self.last_short_commit = None;
        for bg in rec.bigrams {
            self.decrement_bigram(&bg);
        }
        if let Some(undo) = rec.adapt_undo {
            if let Some((key, old)) = undo.cleared_skip {
                self.skipped_top.insert(key, old);
            }
            for k in undo.skipped_keys {
                let mut drop_k = false;
                if let Some((cnt, _)) = self.skipped_top.get_mut(&k) {
                    *cnt = cnt.saturating_sub(1);
                    if *cnt == 0 {
                        drop_k = true;
                    }
                }
                if drop_k {
                    self.skipped_top.remove(&k);
                }
            }
            if let Some(fw) = undo.fresh_word {
                let mut drop_f = false;
                if let Some((cnt, _)) = self.fresh_vocab.get_mut(&fw) {
                    *cnt = cnt.saturating_sub(1);
                    if *cnt == 0 {
                        drop_f = true;
                    }
                }
                if drop_f {
                    self.fresh_vocab.remove(&fw);
                }
            }
            self.typo_accept_ema = undo.prev_ema;
        }
        self.revision = self.revision.wrapping_add(1);
        Some(rec.word)
    }

    fn unbump_word_by(&mut self, pinyin_key: &str, seg_py: &str, word: &str, delta: u32) {
        let delta = delta.max(1);
        let mut remove_key = false;
        if let Some(list) = self.by_pinyin.get_mut(pinyin_key) {
            if let Some(pos) = list.iter().position(|e| e.word == word) {
                if list[pos].count <= delta {
                    list.remove(pos);
                } else {
                    list[pos].count -= delta;
                }
                list.sort_by(|a, b| {
                    b.count
                        .cmp(&a.count)
                        .then_with(|| b.last_used_sec.cmp(&a.last_used_sec))
                });
            }
            remove_key = list.is_empty();
        }
        if remove_key {
            self.by_pinyin.remove(pinyin_key);
        }

        let chars = word.chars().count();
        if (2..=16).contains(&chars) {
            let normalized = Self::normalize_segmented_pinyin(seg_py, pinyin_key, chars);
            let jp = SyllableTable::global().initials_of(if normalized.is_empty() {
                pinyin_key
            } else {
                &normalized
            });
            if jp.len() == chars {
                let mut remove_jp = false;
                if let Some(jp_list) = self.by_jianpin.get_mut(&jp) {
                    if let Some(pos) = jp_list.iter().position(|x| x.0 == word) {
                        if jp_list[pos].2 <= delta {
                            jp_list.remove(pos);
                        } else {
                            jp_list[pos].2 -= delta;
                        }
                        jp_list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.3.cmp(&a.3)));
                    }
                    remove_jp = jp_list.is_empty();
                }
                if remove_jp {
                    self.by_jianpin.remove(&jp);
                }
            }
        }
    }

    /// 规范化用户词的分音节拼音：将多音节黏连段（如 `"shezhi'ye"` 或 `"hou'xuan'chuang'waiguan"`）
    /// 自动展开为与字数严格对应的标准单音节串（如 `"she'zhi'ye"`），防止自造多字词漏出简拼/混拼索引。
    fn normalize_segmented_pinyin(seg_py: &str, pinyin_key: &str, expected_chars: usize) -> String {
        let tbl = SyllableTable::global();
        if !seg_py.is_empty() {
            let parts: Vec<&str> = seg_py.split('\'').filter(|s| !s.is_empty()).collect();
            if parts.len() == expected_chars {
                return parts.join("'");
            }
            let mut expanded: Vec<&str> = Vec::with_capacity(expected_chars);
            let mut ok = true;
            for p in &parts {
                if tbl.is_normal_syllable(p) {
                    expanded.push(p);
                } else if let Some(syls) = tbl.segment_min_syllables(p) {
                    expanded.extend(syls);
                } else {
                    ok = false;
                    break;
                }
            }
            if ok && expanded.len() == expected_chars {
                return expanded.join("'");
            }
        }
        if let Some(syls) = tbl.segment_min_syllables(pinyin_key) {
            if syls.len() == expected_chars {
                return syls.join("'");
            }
        }
        seg_py.to_string()
    }

    fn bump_word(&mut self, pinyin_key: &str, seg_py: &str, word: &str, now: u64) {
        self.bump_word_by(pinyin_key, seg_py, word, now, 1);
    }

    fn bump_word_by(&mut self, pinyin_key: &str, seg_py: &str, word: &str, now: u64, delta: u32) {
        let delta = delta.max(1);
        let chars = word.chars().count();
        let norm_seg = Self::normalize_segmented_pinyin(seg_py, pinyin_key, chars);
        let list = self.by_pinyin.entry(pinyin_key.to_string()).or_default();
        if let Some(existing) = list.iter_mut().find(|e| e.word == word) {
            existing.count = existing.count.saturating_add(delta);
            existing.last_used_sec = now;
            if existing.segmented_pinyin.is_empty()
                || existing.segmented_pinyin.split('\'').count() != chars
            {
                if !norm_seg.is_empty() {
                    existing.segmented_pinyin = norm_seg.clone();
                }
            }
        } else {
            let entry = UserWordEntry {
                word: word.to_string(),
                pinyin: pinyin_key.to_string(),
                segmented_pinyin: norm_seg.clone(),
                count: delta,
                last_used_sec: now,
            };
            list.push(entry);
        }
        list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| b.last_used_sec.cmp(&a.last_used_sec)));

        // 同步更新用户词简拼索引（2~16 字词与常用短句，如“吴桐”->wt、“设置页”->szy、“收到我马上看下”->sdwmskx）
        // 排除以助词「的/地/得/了/着/过」开头的短残片（如「的模型/的问题」），避免空前文 3 字母简拼如 dmx 被残片截胡。
        let starts_with_particle = matches!(
            word.chars().next(),
            Some('的' | '地' | '得' | '了' | '着' | '过')
        );
        if (2..=16).contains(&chars) && !(starts_with_particle && chars <= 4) {
            let jp_src = if norm_seg.is_empty() {
                pinyin_key
            } else {
                norm_seg.as_str()
            };
            let jp = SyllableTable::global().initials_of(jp_src);
            if jp.len() == chars {
                let jp_list = self.by_jianpin.entry(jp).or_default();
                if let Some(item) = jp_list.iter_mut().find(|x| x.0 == word) {
                    item.1 = norm_seg;
                    item.2 = item.2.saturating_add(delta);
                    item.3 = now;
                } else {
                    jp_list.push((word.to_string(), norm_seg, delta, now));
                }
                jp_list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.3.cmp(&a.3)));
            }
        }
    }

    fn insert_word_internal(&mut self, mut entry: UserWordEntry) {
        let chars = entry.word.chars().count();
        let starts_with_particle = matches!(
            entry.word.chars().next(),
            Some('的' | '地' | '得' | '了' | '着' | '过')
        );
        if (2..=16).contains(&chars) && !(starts_with_particle && chars <= 4) {
            let norm_seg =
                Self::normalize_segmented_pinyin(&entry.segmented_pinyin, &entry.pinyin, chars);
            if !norm_seg.is_empty() {
                entry.segmented_pinyin = norm_seg;
            }
            let jp = SyllableTable::global().initials_of(if entry.segmented_pinyin.is_empty() {
                &entry.pinyin
            } else {
                &entry.segmented_pinyin
            });
            if jp.len() == chars {
                let jp_list = self.by_jianpin.entry(jp).or_default();
                if let Some(existing) = jp_list.iter_mut().find(|x| x.0 == entry.word) {
                    existing.1 = entry.segmented_pinyin.clone();
                    existing.2 = existing.2.max(entry.count);
                    existing.3 = existing.3.max(entry.last_used_sec);
                } else {
                    jp_list.push((
                        entry.word.clone(),
                        entry.segmented_pinyin.clone(),
                        entry.count,
                        entry.last_used_sec,
                    ));
                }
                jp_list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.3.cmp(&a.3)));
            }
        }
        let list = self.by_pinyin.entry(entry.pinyin.clone()).or_default();
        if let Some(existing) = list.iter_mut().find(|x| x.word == entry.word) {
            if !entry.segmented_pinyin.is_empty() {
                existing.segmented_pinyin = entry.segmented_pinyin;
            }
            existing.count = existing.count.max(entry.count);
            existing.last_used_sec = existing.last_used_sec.max(entry.last_used_sec);
        } else {
            list.push(entry);
        }
        list.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| b.last_used_sec.cmp(&a.last_used_sec))
        });
    }

    pub fn lookup_phrase(&self, pinyin_key: &str) -> &[UserWordEntry] {
        self.by_pinyin
            .get(pinyin_key)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    fn sort_personal_entities(&mut self) {
        self.personal_entities.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| b.last_used_sec.cmp(&a.last_used_sec))
        });
        if self.personal_entities.len() > 120 {
            self.personal_entities.truncate(120);
        }
    }

    pub fn add_personal_entity(&mut self, kind: PersonalEntityKind, value: &str) -> bool {
        self.add_personal_entity_with_category(kind, value, None)
    }

    pub fn add_personal_entity_with_category(
        &mut self,
        kind: PersonalEntityKind,
        value: &str,
        custom_category: Option<&str>,
    ) -> bool {
        let v = value.trim();
        let min_len = if custom_category.is_some() { 2 } else { 4 };
        if v.len() < min_len || v.len() > 160 || v.contains('\n') || v.contains('\r') {
            return false;
        }
        let clean_cat = custom_category
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(12).collect::<String>());
        if let Some(ref cat) = clean_cat {
            self.add_custom_personal_category(cat);
        }
        let now = now_unix_secs();
        let existing_idx = self
            .personal_entities
            .iter()
            .position(|e| e.value.eq_ignore_ascii_case(v));
        if let Some(idx) = existing_idx {
            let existing = &mut self.personal_entities[idx];
            existing.count = existing.count.saturating_add(1);
            existing.last_used_sec = now;
            if existing.kind == PersonalEntityKind::LongNumber && kind != PersonalEntityKind::LongNumber {
                existing.kind = kind;
            }
            if clean_cat.is_some() {
                existing.custom_category = clean_cat;
            }
        } else {
            // 前缀影治理：英文直输时停在 `.co` 处会把 wotrix@foxmail.co 这类半截邮箱静默学进来，
            // 和已记住的完整邮箱 wotrix@foxmail.com 只差末尾字母，候选栏里像重复条目；
            // 半截手机号（10 位、被记成泛长数字）与完整手机号也是同一类情况。
            // 同一族只保留最完整的一条：已有更长条目时忽略这次半截学习；更完整条目到来时替换旧残片。
            let family = personal_shadow_family(kind);
            if family != 0 {
                let lower = v.to_ascii_lowercase();
                let shadowed_by_longer = self.personal_entities.iter().any(|e| {
                    personal_shadow_family(e.kind) == family
                        && e.value.len() > v.len()
                        && e.value.to_ascii_lowercase().starts_with(&lower)
                });
                if shadowed_by_longer {
                    return false;
                }
                self.personal_entities.retain(|e| {
                    !(personal_shadow_family(e.kind) == family
                        && e.value.len() < v.len()
                        && lower.starts_with(&e.value.to_ascii_lowercase())
                        // 邮箱残片直接顶替；数字类只在旧条目很低频（≤2 次）时当作误学残片，避免误删真正常用的短号码
                        && (family == 1 || e.count <= 2))
                });
            }
            self.personal_entities.push(PersonalEntity {
                kind,
                value: v.to_string(),
                count: 1,
                last_used_sec: now,
                custom_category: clean_cat,
            });
        }
        self.sort_personal_entities();
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn list_custom_personal_categories(&self) -> &[String] {
        &self.custom_personal_categories
    }

    pub fn add_custom_personal_category(&mut self, name: &str) -> bool {
        let clean: String = name.trim().chars().take(12).collect();
        if clean.is_empty()
            || matches!(
                clean.as_str(),
                "全部" | "手机" | "手机号" | "身份证" | "邮箱" | "地址" | "号码" | "网址" | "IP"
            )
            || self.custom_personal_categories.iter().any(|c| c == &clean)
            || self.custom_personal_categories.len() >= 24
        {
            return false;
        }
        self.custom_personal_categories.push(clean);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn remove_custom_personal_category(&mut self, name: &str) -> bool {
        let clean = name.trim();
        let before = self.custom_personal_categories.len();
        self.custom_personal_categories.retain(|c| c != clean);
        let removed = self.custom_personal_categories.len() != before;
        for ent in &mut self.personal_entities {
            if ent.custom_category.as_deref() == Some(clean) {
                ent.custom_category = None;
            }
        }
        if removed {
            self.revision = self.revision.wrapping_add(1);
        }
        removed
    }

    /// 从真实手打上屏或常用语中自动提取并学习个人高频实体：
    /// 手机号 / 18 位身份证 / 邮箱 / IPv4 / 8~19 位长数字 / 收件地址
    /// （网址绝大多数为一次性链接，不再自动收录，仅支持用户在设置中手动添加）
    pub fn observe_personal_text(&mut self, text: &str) -> bool {
        self.observe_personal_text_inner(text, PersonalTextSource::Commit)
    }

    /// 供设置页「个人智能记忆 → 添加」手动录入时自动识别类型（包含手动输入的常用网址）
    pub fn observe_personal_text_manual(&mut self, text: &str) -> bool {
        self.observe_personal_text_inner(text, PersonalTextSource::Manual)
    }

    /// 服务启动和重载常用语只补充新条目，不改变已有记录的频次和最近使用时间。
    pub fn import_snippet_text(&mut self, text: &str) -> bool {
        self.observe_personal_text_inner(text, PersonalTextSource::Snippet)
    }

    fn observe_personal_text_inner(&mut self, text: &str, source: PersonalTextSource) -> bool {
        let trimmed = text.trim();
        if trimmed.len() < 6 || trimmed.len() > 360 {
            return false;
        }
        let mut remember = |kind, value: &str| {
            if source == PersonalTextSource::Snippet
                && self.personal_entities.iter().any(|e| e.value.eq_ignore_ascii_case(value))
            {
                return false;
            }
            self.add_personal_entity(kind, value)
        };
        let mut learned = false;

        // 1. 整段是否为收件地址短句（单行 8~72 字且含 ≥2 个地址特征字）
        if !trimmed.contains('\n') && !trimmed.contains('\r') {
            let cjk_count = trimmed
                .chars()
                .filter(|c| ('\u{4E00}'..='\u{9FFF}').contains(c))
                .count();
            let total_chars = trimmed.chars().count();
            if cjk_count >= 6 && (8..=72).contains(&total_chars) && looks_like_address(trimmed) {
                learned |= remember(PersonalEntityKind::Address, trimmed);
            }
        }

        // 2. 切分 ASCII 片段提取邮箱 / 网址 / IP / 手机号 / 身份证 / 常用长数字
        for token in extract_ascii_tokens(trimmed) {
            if is_valid_url(token) {
                if source == PersonalTextSource::Manual {
                    learned |= remember(PersonalEntityKind::Url, token);
                }
            } else if is_valid_email(token) {
                learned |= remember(PersonalEntityKind::Email, token);
            } else if is_valid_ipv4(token) {
                learned |= remember(PersonalEntityKind::Ip, token);
            } else if is_valid_cn_phone(token) {
                learned |= remember(PersonalEntityKind::Phone, token);
            } else if is_valid_cn_idcard(token) {
                learned |= remember(PersonalEntityKind::IdCard, token);
            } else if is_valid_long_number(token) {
                learned |= remember(PersonalEntityKind::LongNumber, token);
            }
        }
        learned
    }

    /// 前缀召回：打 `138` → 手机号、打 `510` → 身份证、打 `wot` → 邮箱、打 `192` → IP
    pub fn lookup_personal_prefix(&self, prefix: &str, limit: usize) -> Vec<&PersonalEntity> {
        let p = prefix.trim();
        if p.len() < 3 || self.personal_entities.is_empty() {
            return Vec::new();
        }
        let p_low = p.to_ascii_lowercase();
        let all_digits = p.bytes().all(|b| b.is_ascii_digit());
        let mut hits: Vec<&PersonalEntity> = self
            .personal_entities
            .iter()
            .filter(|e| {
                if e.kind == PersonalEntityKind::Address {
                    return false;
                }
                if e.value.len() <= p.len() {
                    return false;
                }
                if all_digits {
                    matches!(
                        e.kind,
                        PersonalEntityKind::Phone
                            | PersonalEntityKind::IdCard
                            | PersonalEntityKind::Ip
                            | PersonalEntityKind::LongNumber
                    ) && e.value.starts_with(p)
                } else {
                    e.value.to_ascii_lowercase().starts_with(&p_low)
                }
            })
            .collect();
        hits.sort_by(|a, b| {
            // 手机号/身份证/邮箱在同前缀下优先于泛长数字
            let prio = |k: PersonalEntityKind| match k {
                PersonalEntityKind::Phone => 0,
                PersonalEntityKind::IdCard => 1,
                PersonalEntityKind::Email => 2,
                PersonalEntityKind::Ip => 3,
                PersonalEntityKind::Url => 4,
                PersonalEntityKind::LongNumber => 5,
                PersonalEntityKind::Address => 6,
            };
            b.count
                .cmp(&a.count)
                .then_with(|| prio(a.kind).cmp(&prio(b.kind)))
                .then_with(|| b.last_used_sec.cmp(&a.last_used_sec))
        });
        hits.truncate(limit);
        hits
    }

    /// 中文语义直呼：sjh/shoujihao -> 手机、sfz/shenfenzheng -> 身份证、yx/youxiang -> 邮箱、dz/dizhi -> 地址、ip/wz
    pub fn lookup_personal_semantic(&self, clean_py: &str, limit: usize) -> Vec<&PersonalEntity> {
        if self.personal_entities.is_empty() {
            return Vec::new();
        }
        let target_kind = match clean_py {
            "sjh" | "shouji" | "shoujihao" | "dh" | "dianhua" | "haoma" | "sjhm" => {
                Some(PersonalEntityKind::Phone)
            }
            "sfz" | "sfzh" | "shenfen" | "shenfenzheng" => Some(PersonalEntityKind::IdCard),
            "yx" | "youxiang" | "email" | "mail" => Some(PersonalEntityKind::Email),
            "dz" | "dizhi" | "shdz" | "shouhuo" | "shouhuodizhi" => {
                Some(PersonalEntityKind::Address)
            }
            "ip" | "ipdz" => Some(PersonalEntityKind::Ip),
            "wz" | "wangzhi" => Some(PersonalEntityKind::Url),
            "qq" | "qqh" | "yhk" | "yinhangka" | "kh" | "kahao" => {
                Some(PersonalEntityKind::LongNumber)
            }
            _ => None,
        };
        let Some(kind) = target_kind else {
            return Vec::new();
        };
        self.personal_entities
            .iter()
            .filter(|e| e.kind == kind)
            .take(limit)
            .collect()
    }

    pub fn list_personal_entities(&self) -> &[PersonalEntity] {
        &self.personal_entities
    }

    pub fn remove_personal_entity(&mut self, value: &str) -> bool {
        let before = self.personal_entities.len();
        self.personal_entities
            .retain(|e| !e.value.eq_ignore_ascii_case(value.trim()));
        let removed = self.personal_entities.len() != before;
        if removed {
            self.revision = self.revision.wrapping_add(1);
        }
        removed
    }

    pub fn clear_personal_entities(&mut self) -> usize {
        let n = self.personal_entities.len();
        self.personal_entities.clear();
        if n > 0 {
            self.revision = self.revision.wrapping_add(1);
        }
        n
    }

    /// 简拼查询：返回 (word, seg_pinyin, count, last_used_sec)
    pub fn lookup_jianpin(&self, initials: &str) -> &[(String, String, u32, u64)] {
        self.by_jianpin
            .get(initials)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// 按时间衰减有效分排序的简拼召回：防止桶内 6 个陈年老词把近期高频爆发新词挤出召回池。
    /// `limit == 0` 表示不截断仅排序返回全部。
    pub fn lookup_jianpin_scored(
        &self,
        initials: &str,
        limit: usize,
    ) -> Vec<(&str, &str, u32, u64)> {
        let Some(list) = self.by_jianpin.get(initials) else {
            return Vec::new();
        };
        if list.is_empty() {
            return Vec::new();
        }
        let now = now_unix_secs();
        let mut scored: Vec<(&str, &str, u32, u64, f64)> = list
            .iter()
            .map(|(w, py, cnt, ts)| {
                let decay = time_decay_at(*ts, now);
                let eff = (1.0 + *cnt as f64).ln() * (0.20 + 0.80 * decay)
                    + short_recency_burst_at(*ts, now)
                    // 先考虑手选再截断简拼召回，否则后续重排根本看不到所选词。
                    + self.recent_pick_bonus(w, py, now);
                (w.as_str(), py.as_str(), *cnt, *ts, eff)
            })
            .collect();
        if scored.len() > 1 {
            scored.sort_by(|a, b| {
                b.4.partial_cmp(&a.4)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.3.cmp(&a.3))
            });
        }
        if limit > 0 && scored.len() > limit {
            scored.truncate(limit);
        }
        scored
            .into_iter()
            .map(|(w, py, cnt, ts, _)| (w, py, cnt, ts))
            .collect()
    }

    /// 按需分类词库层全拼查询（零拷贝切片，未勾选时为空）
    pub fn lookup_cell_phrase(&self, pinyin_key: &str) -> &[UserWordEntry] {
        self.cell_by_pinyin
            .get(pinyin_key)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// 按需分类词库层简拼查询（零拷贝切片，未勾选时为空）
    pub fn lookup_cell_jianpin(&self, initials: &str) -> &[(String, String, u32, u64)] {
        self.cell_by_jianpin
            .get(initials)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    pub fn enabled_cell_dicts(&self) -> &[String] {
        &self.enabled_cell_dicts
    }

    /// 动态热挂载/热卸载垂直分类词库（如 `["programming", "ai_ml"]`），返回挂载总词条数；绝不污染 `userdb.json`
    pub fn set_enabled_cell_dicts<P: AsRef<Path>>(
        &mut self,
        cell_dir: P,
        enabled: &[String],
    ) -> usize {
        self.cell_by_pinyin.clear();
        self.cell_by_jianpin.clear();
        self.enabled_cell_dicts = enabled.to_vec();
        let dir = cell_dir.as_ref();
        let mut total = 0usize;

        for id in enabled {
            let safe_id: String = id
                .bytes()
                .filter(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
                .map(|b| b as char)
                .collect();
            if safe_id.is_empty() {
                continue;
            }
            let file_path = dir.join(format!("{safe_id}.dict.yaml"));
            let Ok(raw) = fs::read_to_string(&file_path) else {
                continue;
            };
            let entries = scel::parse_text_or_rime_dict(&raw);
            for item in entries {
                let list = self
                    .cell_by_pinyin
                    .entry(item.clean_pinyin.clone())
                    .or_default();
                if !list.iter().any(|e| e.word == item.word) {
                    list.push(UserWordEntry {
                        word: item.word.clone(),
                        pinyin: item.clean_pinyin.clone(),
                        segmented_pinyin: item.segmented_pinyin.clone(),
                        count: item.count,
                        last_used_sec: 0,
                    });
                    total += 1;
                }
                let chars = item.word.chars().count();
                if (2..=6).contains(&chars) {
                    let jp = SyllableTable::global().initials_of(if item.segmented_pinyin.is_empty() {
                        &item.clean_pinyin
                    } else {
                        &item.segmented_pinyin
                    });
                    if jp.len() == chars {
                        let jp_list = self.cell_by_jianpin.entry(jp).or_default();
                        if !jp_list.iter().any(|x| x.0 == item.word) {
                            jp_list.push((item.word, item.segmented_pinyin, item.count, 0));
                        }
                    }
                }
            }
        }
        // 保留用户手动导入的外部词库层，避免切换内置垂直分类词库时将其误卸载
        let ext_snapshot = self.external_words.clone();
        for w in &ext_snapshot {
            self.index_into_cell_layer(w);
        }
        self.revision = self.revision.wrapping_add(1);
        total
    }

    pub fn external_word_count(&self) -> usize {
        self.external_words.len()
    }

    /// 一键卸载全部手动导入的外部词库（仅移除外挂层，绝不动个人自造词）
    pub fn clear_external_dicts(&mut self) -> usize {
        let removed = self.external_words.len();
        if removed == 0 {
            return 0;
        }
        self.external_words.clear();
        self.cell_by_pinyin.clear();
        self.cell_by_jianpin.clear();
        let _ = self.save_external_dicts();
        self.revision = self.revision.wrapping_add(1);
        removed
    }

    /// 近期活跃衰减因子（0.0..=1.0，半衰期 ~30 天，供解码器动态计算自造词简拼权重）
    pub fn recency_decay(last_used_sec: u64) -> f64 {
        time_decay(last_used_sec)
    }

    /// 查询该词是否存在于用户自造/记忆词库中（用于 UI 右键菜单决定是否显示「删除用户记忆词」）
    pub fn has_user_word(&self, word: &str) -> bool {
        self.by_pinyin
            .values()
            .any(|list| list.iter().any(|e| e.word == word))
    }

    /// 解码器按键时只需要编码数量和修订号，无需统计每个编码对应的词条。
    pub fn pinyin_key_count(&self) -> usize {
        self.by_pinyin.len()
    }

    /// 检查用户词库是否存在任意有效学习信号（含自造词、二元搭配、跳过降权、新词补偿或近期手选），
    /// 避免手动清空自造词后其余自适应信号被解码器整体短路。
    pub fn has_any_learning_signals(&self) -> bool {
        !self.by_pinyin.is_empty()
            || !self.bigrams.is_empty()
            || !self.skipped_top.is_empty()
            || !self.fresh_vocab.is_empty()
            || !self.deep_picks.is_empty()
    }

    /// 统计当前已学习的个人词条总数
    pub fn user_word_count(&self) -> usize {
        self.by_pinyin.values().map(|v| v.len()).sum()
    }

    /// 搜索并列出个人已学习的自造/记忆词（支持汉字或拼音子串过滤，按频次与最近使用降序）
    pub fn list_user_words(&self, query: &str, limit: usize) -> Vec<UserWordEntry> {
        let q = query.trim().to_ascii_lowercase();
        let mut out: Vec<UserWordEntry> = self
            .by_pinyin
            .values()
            .flat_map(|v| v.iter())
            .filter(|e| {
                if q.is_empty() {
                    true
                } else {
                    e.word.to_lowercase().contains(&q)
                        || e.pinyin.contains(&q)
                        || e.segmented_pinyin.contains(&q)
                }
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| b.last_used_sec.cmp(&a.last_used_sec))
                .then_with(|| a.word.cmp(&b.word))
        });
        if limit > 0 && out.len() > limit {
            out.truncate(limit);
        }
        out
    }

    /// 精准删除指定 `(pinyin_key, word)` 个人记忆词并同步落盘
    pub fn delete_user_word(&mut self, pinyin_key: &str, word: &str) -> bool {
        let mut removed = false;
        let mut drop_py = false;
        if let Some(list) = self.by_pinyin.get_mut(pinyin_key) {
            let before = list.len();
            list.retain(|e| e.word != word);
            if list.len() != before {
                removed = true;
            }
            drop_py = list.is_empty();
        }
        if drop_py {
            self.by_pinyin.remove(pinyin_key);
        }
        if removed {
            let still_exists = self.has_user_word(word);
            if !still_exists {
                for list in self.by_jianpin.values_mut() {
                    list.retain(|e| e.0 != word);
                }
                self.by_jianpin.retain(|_, v| !v.is_empty());
            }
            self.remove_pin(pinyin_key, word);
            self.domain_words
                .retain(|(_, py, w), _| !(py == pinyin_key && w == word));
            self.revision = self.revision.wrapping_add(1);
            let _ = self.save();
        }
        removed
    }

    /// 仅从用户记忆词库中删除某词（不加入永久屏蔽黑名单，适合清理误造词）
    pub fn forget_word(&mut self, word: &str) -> bool {
        self.deep_picks.remove(word);
        let mut removed = false;
        for list in self.by_pinyin.values_mut() {
            let before = list.len();
            list.retain(|e| e.word != word);
            if list.len() != before {
                removed = true;
            }
        }
        self.by_pinyin.retain(|_, v| !v.is_empty());
        for list in self.by_jianpin.values_mut() {
            let before = list.len();
            list.retain(|e| e.0 != word);
            if list.len() != before {
                removed = true;
            }
        }
        self.by_jianpin.retain(|_, v| !v.is_empty());
        self.pinned.retain(|_, pins| {
            let before = pins.len();
            pins.retain(|(w, _)| w != word);
            removed |= pins.len() != before;
            !pins.is_empty()
        });
        let dom_before = self.domain_words.len();
        self.domain_words.retain(|(_, _, w), _| w != word);
        if self.domain_words.len() != dom_before {
            removed = true;
        }
        if removed {
            self.revision = self.revision.wrapping_add(1);
        }
        removed
    }

    /// 一次解码共享时间点和查表缓冲区，结束后不持有查询文本。
    pub fn scoring(&self) -> UserScoring<'_> {
        UserScoring {
            db: self,
            now: now_unix_secs(),
            bigram: Default::default(),
            domain: (self.active_domain as u8, String::new(), String::new()),
        }
    }

    pub fn unigram_boost(&self, pinyin_key: &str, word: &str) -> f64 {
        self.scoring().unigram_boost(pinyin_key, word)
    }

    pub fn bigram_boost(&self, prev_word: &str, word: &str) -> f64 {
        self.scoring().bigram_boost(prev_word, word)
    }

    // 词库文件与备份继续使用原有三元组格式。
    fn saved_pins(&self) -> Vec<(String, String, u8)> {
        self.pinned.iter().flat_map(|(py, pins)| {
            pins.iter().map(move |(w, slot)| (py.clone(), w.clone(), *slot))
        }).collect()
    }

    fn set_pin(&mut self, pinyin_key: &str, word: &str, slot: u8) {
        if pinyin_key.is_empty() || word.is_empty() {
            return;
        }
        let pins = self.pinned.entry(pinyin_key.to_owned()).or_default();
        pins.retain(|(w, _)| w != word);
        pins.push((word.to_owned(), slot));
    }

    fn remove_pin(&mut self, pinyin_key: &str, word: &str) {
        if let Some(pins) = self.pinned.get_mut(pinyin_key) {
            pins.retain(|(w, _)| w != word);
            if pins.is_empty() {
                self.pinned.remove(pinyin_key);
            }
        }
    }

    pub fn pins_for(&self, pinyin_key: &str) -> &[(String, u8)] {
        self.pinned.get(pinyin_key).map_or(&[], Vec::as_slice)
    }

    /// 置顶某词（右键「固定位」）
    pub fn pin_word(&mut self, pinyin_key: &str, word: &str, slot: u8) {
        self.set_pin(pinyin_key, word, slot);
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn unpin_word(&mut self, pinyin_key: &str, word: &str) {
        self.remove_pin(pinyin_key, word);
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn pin_slot(&self, pinyin_key: &str, word: &str) -> Option<u8> {
        self.pins_for(pinyin_key).iter().find(|(w, _)| w == word).map(|(_, slot)| *slot)
    }

    /// 屏蔽/删除某词（右键「屏蔽该词」，同时清除其用户学习与简拼记录）
    pub fn block_word(&mut self, pinyin_key: &str, word: &str) {
        self.blocked
            .entry(pinyin_key.to_owned())
            .or_default()
            .insert(word.to_owned());
        self.forget_word(word);
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn is_blocked(&self, pinyin_key: &str, word: &str) -> bool {
        self.blocked_for(pinyin_key).contains(word)
    }

    /// 每次查询只定位一次当前编码和全局屏蔽集。
    pub fn blocked_for(&self, pinyin_key: &str) -> BlockedWords<'_> {
        BlockedWords {
            local: self.blocked.get(pinyin_key),
            global: if pinyin_key == "*" { None } else { self.blocked.get("*") },
        }
    }

    /// 列出全部已屏蔽词 `(pinyin_key, word)`（已排序，供桌面/手机端设置窗管理与恢复）
    pub fn list_blocked(&self) -> Vec<(String, String)> {
        let mut out: Vec<_> = self.blocked.iter()
            .flat_map(|(py, words)| words.iter().map(move |w| (py.clone(), w.clone())))
            .collect();
        out.sort();
        out
    }

    /// 解除单个已屏蔽词并持久化
    pub fn unblock_word(&mut self, pinyin_key: &str, word: &str) -> bool {
        let Some(words) = self.blocked.get_mut(pinyin_key) else { return false };
        let removed = words.remove(word);
        if words.is_empty() {
            self.blocked.remove(pinyin_key);
        }
        if removed {
            self.revision = self.revision.wrapping_add(1);
            let _ = self.save();
        }
        removed
    }

    /// 一键清空所有已屏蔽词并持久化，返回恢复条数
    pub fn clear_blocked(&mut self) -> usize {
        let n = self.blocked.values().map(FxHashSet::len).sum();
        if n > 0 {
            self.blocked.clear();
            self.revision = self.revision.wrapping_add(1);
            let _ = self.save();
        }
        n
    }

    /// 查询个人历史搭配中紧跟 `prev_word` 出现频率最高的后继词（基于倒排索引 O(1) 查桶 + 时间衰减）
    pub fn predict_next_from_bigrams(&self, prev_word: &str, limit: usize) -> Vec<(String, f64)> {
        if prev_word.is_empty() || limit == 0 {
            return Vec::new();
        }
        let Some(nexts) = self.bigrams_by_prev.get(prev_word) else {
            return Vec::new();
        };
        let now = now_unix_secs();
        let blocked = self.blocked_for("*");
        let mut scored: Vec<(String, f64)> = Vec::with_capacity(nexts.len());
        for next in nexts {
            if next.is_empty() || blocked.contains(next) {
                continue;
            }
            if let Some(&(cnt, ts)) = self
                .bigrams
                .get(&(prev_word.to_string(), next.clone()))
            {
                let score = (1.0 + cnt as f64).ln() * (0.4 + 0.6 * time_decay_at(ts, now));
                scored.push((next.clone(), score));
            }
        }
        scored.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        scored.truncate(limit);
        scored
    }

    /// 导入外部词库（自动识别搜狗 `.scel` 二进制细胞词库 / Rime `.dict.yaml` / 通用 TXT/TSV）：
    /// 写入独立可卸载的外挂词库层（`external_dicts.json` + `cell_by_pinyin`/`cell_by_jianpin`），
    /// 绝不污染 `userdb.json` 个人自造词与常规备份，返回成功导入条数。
    pub fn import_external_dict<P: AsRef<Path>>(&mut self, path: P) -> Result<usize, UserDbError> {
        let entries = scel::parse_external_dict_file(path.as_ref())
            .map_err(UserDbError::InvalidFormat)?;
        let now = now_unix_secs();
        let mut imported = 0usize;
        for item in entries {
            let entry = UserWordEntry {
                word: item.word,
                pinyin: item.clean_pinyin,
                segmented_pinyin: item.segmented_pinyin,
                count: item.count,
                last_used_sec: now,
            };
            self.index_into_cell_layer(&entry);
            if let Some(ex) = self
                .external_words
                .iter_mut()
                .find(|e| e.pinyin == entry.pinyin && e.word == entry.word)
            {
                ex.count = ex.count.max(entry.count);
                ex.last_used_sec = now;
            } else {
                self.external_words.push(entry);
            }
            imported += 1;
        }
        if imported > 0 {
            self.revision = self.revision.wrapping_add(1);
            let _ = self.save_external_dicts();
        }
        Ok(imported)
    }

    fn profile_snapshot(&self) -> PersistedAdaptProfile {
        PersistedAdaptProfile {
            version: 1,
            skipped_top: self
                .skipped_top
                .iter()
                .map(|((py, w), &(c, ts))| (py.clone(), w.clone(), c, ts))
                .collect(),
            fresh_vocab: self
                .fresh_vocab
                .iter()
                .map(|(w, &(c, ts))| (w.clone(), c, ts))
                .collect(),
            typo_accept_ema: self.typo_accept_ema,
            total_commits: self.adapt_total_commits,
            total_skips: self.adapt_total_skips,
        }
    }

    pub fn backup_snapshot(&self) -> UserBackup {
        let mut words = Vec::new();
        for list in self.by_pinyin.values() {
            words.extend(list.iter().cloned());
        }
        let data = PersistedUserDb {
            version: 1,
            words,
            bigrams: self
                .bigrams
                .iter()
                .map(|((a, b), (c, t))| (a.clone(), b.clone(), *c, *t))
                .collect(),
            pinned: self.saved_pins(),
            blocked: self.list_blocked(),
            domain_words: self
                .domain_words
                .iter()
                .map(|((d, p, w), &(c, t))| (*d, p.clone(), w.clone(), c, t))
                .collect(),
            personal_entities: self.personal_entities.clone(),
            custom_personal_categories: self.custom_personal_categories.clone(),
            last_short_commit: None,
            recent_pairs: Vec::new(),
        };
        UserBackup {
            data,
            profile: Some(self.profile_snapshot()),
            external: Some(self.external_words.clone()),
        }
    }

    pub fn export_backup<P: AsRef<Path>>(&self, dest: P) -> Result<usize, UserDbError> {
        let snapshot = self.backup_snapshot();
        if let Some(parent) = dest.as_ref().parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(dest, serde_json::to_vec_pretty(&snapshot)?)?;
        Ok(snapshot.word_count())
    }

    pub fn import_backup<P: AsRef<Path>>(&mut self, src: P) -> Result<usize, UserDbError> {
        self.restore_snapshot(serde_json::from_slice(&fs::read(src)?)?, false)
    }

    pub fn restore_snapshot(&mut self, backup: UserBackup, replace: bool) -> Result<usize, UserDbError> {
        backup.validate()?;
        let UserBackup { data, profile, external } = backup;
        if replace {
            self.by_pinyin.clear();
            self.by_jianpin.clear();
            self.bigrams.clear();
            self.bigrams_by_prev.clear();
            self.pinned.clear();
            self.blocked.clear();
            self.domain_words.clear();
            self.personal_entities.clear();
            self.custom_personal_categories.clear();
            self.deep_picks.clear();
            self.last_commit = None;
            self.last_short_commit = None;
            self.recent_pair_hits.clear();
            self.staging_long_phrases.clear();
        }
        if let Some(p) = profile {
            if replace {
                self.skipped_top.clear();
                self.fresh_vocab.clear();
            }
            for (py, w, n, t) in p.skipped_top {
                let e = self.skipped_top.entry((py, w)).or_default();
                *e = (e.0.max(n), e.1.max(t));
            }
            for (w, n, t) in p.fresh_vocab {
                let e = self.fresh_vocab.entry(w).or_default();
                *e = (e.0.max(n), e.1.max(t));
            }
            if replace || p.total_commits > self.adapt_total_commits {
                self.typo_accept_ema = p.typo_accept_ema.clamp(0.15, 0.85);
            }
            self.adapt_total_commits = if replace { p.total_commits } else { self.adapt_total_commits.max(p.total_commits) };
            self.adapt_total_skips = if replace { p.total_skips } else { self.adapt_total_skips.max(p.total_skips) };
        }
        if let Some(words) = external {
            if replace {
                self.external_words.clear();
                self.cell_by_pinyin.clear();
                self.cell_by_jianpin.clear();
            }
            let mut positions: FxHashMap<_, _> = self.external_words.iter().enumerate()
                .map(|(idx,w)| ((w.pinyin.clone(),w.word.clone()),idx)).collect();
            for w in words {
                let key = (w.pinyin.clone(),w.word.clone());
                self.index_into_cell_layer(&w);
                if let Some(&idx) = positions.get(&key) {
                    let old = &mut self.external_words[idx];
                    old.count = old.count.max(w.count);
                    old.last_used_sec = old.last_used_sec.max(w.last_used_sec);
                } else {
                    positions.insert(key, self.external_words.len());
                    self.external_words.push(w);
                }
            }
            self.save_external_dicts()?;
        }
        let mut imported = 0usize;
        for w in data.words {
            self.insert_word_internal(w);
            imported += 1;
        }
        for (prev, cur, cnt, ts) in data.bigrams {
            self.upsert_bigram_max(prev, cur, cnt, ts);
        }
        for (py, w, slot) in data.pinned {
            self.set_pin(&py, &w, slot);
        }
        for (py, w) in data.blocked {
            self.blocked.entry(py).or_default().insert(w);
        }
        for (dom, py, w, cnt, ts) in data.domain_words {
            let entry = self.domain_words.entry((dom, py, w)).or_insert((0, 0));
            entry.0 = entry.0.max(cnt);
            entry.1 = entry.1.max(ts);
        }
        for cat in data.custom_personal_categories {
            let _ = self.add_custom_personal_category(&cat);
        }
        for ent in data.personal_entities {
            if let Some(ex) = self
                .personal_entities
                .iter_mut()
                .find(|x| x.value == ent.value)
            {
                ex.count = ex.count.max(ent.count);
                ex.last_used_sec = ex.last_used_sec.max(ent.last_used_sec);
            } else {
                self.personal_entities.push(ent);
            }
        }
        self.sort_personal_entities();
        self.revision = self.revision.wrapping_add(1);
        self.save()?;
        Ok(imported)
    }
}

/// 分次连续上屏待合成对的短 TTL（秒）：10 分钟内的跨次配对继续累计，超时自然遗忘
const PAIR_SYNTH_TTL_SECS: u64 = 600;
/// 分次连续上屏衔接窗口（秒）：两次短词上屏间隔不超过该值才视为同一次连续输入（放宽至 15 秒兼顾翻页找生僻人名字）
const PAIR_CHAIN_GAP_SECS: u64 = 15;

const LONG_PHRASE_TTL_SECS: u64 = 86400;
const MAX_PENDING_HITS: usize = 256;
type PendingHits = FxHashMap<(String, String), (u8, u64)>;

#[derive(Debug, Clone)]
struct PendingUndo {
    key: (String, String),
    previous: Option<(u8, u64)>,
}

impl PendingUndo {
    fn restore(self, table: &mut PendingHits, now: u64, ttl: u64) {
        if let Some(previous) = self.previous.filter(|&(_, ts)| within_window(now, ts, ttl)) {
            table.insert(self.key, previous);
        } else {
            table.remove(&self.key);
        }
    }
}

/// 两种观察池共享过期和撤销规则。命中时按键检查，满额时才扫描全表。
fn record_pending(
    table: &mut PendingHits,
    key: (String, String),
    now: u64,
    ttl: u64,
) -> (u8, PendingUndo) {
    let previous = table.get(&key).copied().filter(|&(_, ts)| within_window(now, ts, ttl));
    if table.len() >= MAX_PENDING_HITS && previous.is_none() {
        table.retain(|_, (_, ts)| within_window(now, *ts, ttl));
        if table.len() >= MAX_PENDING_HITS {
            if let Some(oldest) = table.iter().min_by_key(|(_, (_, ts))| *ts).map(|(k, _)| k.clone()) {
                table.remove(&oldest);
            }
        }
    }
    let hits = previous.map_or(1, |(n, _)| n.saturating_add(1));
    table.insert(key.clone(), (hits, now));
    (hits, PendingUndo { key, previous })
}

impl LastCommitRecord {
    fn short_word(&self) -> Option<(String, String, u64)> {
        let (_, segmented, word) = self.full_py.as_ref()?;
        is_short_han_word(word).then(|| (word.clone(), segmented.clone(), self.committed_sec))
    }
}

fn within_window(now: u64, ts: u64, seconds: u64) -> bool {
    now.checked_sub(ts).is_some_and(|elapsed| elapsed <= seconds)
}

fn is_short_han_word(word: &str) -> bool {
    (1..=3).contains(&word.chars().count()) && word.chars().all(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

fn pair_threshold(first: &str, second: &str) -> u8 {
    if first.chars().count() + second.chars().count() == 2
        || is_sentence_glue_piece(first) || is_sentence_glue_piece(second)
    {
        2
    } else {
        1
    }
}

/// 时间、情态和连接词按整词匹配，不能把「今天」拆开后将「天」也判作功能字。
fn is_sentence_glue_piece(piece: &str) -> bool {
    const GLUE_CHARS: &str = "我你他她它您咱这那哪谁什么怎们吗呢吧啊呀哦嗯嘛的了着过是在有不没就都也还又再才很太更最要和与跟给对把被让向从到为而但或者及于去来想会能可个些每各某之其此";
    matches!(piece,
        "今天" | "昨天" | "明天" | "前天" | "后天" | "今晚" | "现在" | "刚才"
        | "上午" | "下午" | "早上" | "晚上" | "一会儿" | "马上" | "已经" | "正在"
        | "可以" | "可以吗" | "需要" | "应该" | "必须" | "可能" | "能够" | "觉得"
        | "然后" | "如果" | "因为" | "所以" | "虽然" | "但是" | "不过" | "还有"
        | "为什么" | "怎么样" | "时候" | "这里" | "那里" | "哪里" | "一下"
    ) || (!piece.is_empty() && piece.chars().all(|c| GLUE_CHARS.contains(c)))
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn time_decay(last_used_sec: u64) -> f64 {
    time_decay_at(last_used_sec, now_unix_secs())
}

fn time_decay_at(last_used_sec: u64, now: u64) -> f64 {
    if now <= last_used_sec {
        return 1.0;
    }
    let age_days = (now - last_used_sec) as f64 / 86400.0;
    (-age_days / 30.0).exp()
}

/// 短期会话热词平滑钟形衰减（峰值 0.30，半高宽约 33 分钟，彻底消除 900s 硬阶跃）
fn short_recency_burst_at(last_used_sec: u64, now: u64) -> f64 {
    if now <= last_used_sec {
        return 0.30;
    }
    let age_secs = (now - last_used_sec) as f64;
    if age_secs > 14400.0 {
        return 0.0;
    }
    let x = age_secs / 2400.0;
    0.30 * (-(x * x)).exp()
}

fn extract_ascii_tokens(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        let is_tok = ch.is_ascii_alphanumeric()
            || matches!(ch, '@' | '.' | '-' | '_' | ':' | '/' | '+' | '%' | '?' | '=' | '&' | '#');
        if is_tok {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(s) = start.take() {
            let trimmed = text[s..idx].trim_matches(|c: char| matches!(c, '.' | ',' | ':' | ';' | '-' | '/'));
            if trimmed.len() >= 6 {
                tokens.push(trimmed);
            }
        }
    }
    if let Some(s) = start {
        let trimmed = text[s..].trim_matches(|c: char| matches!(c, '.' | ',' | ':' | ';' | '-' | '/'));
        if trimmed.len() >= 6 {
            tokens.push(trimmed);
        }
    }
    tokens
}

fn is_trivial_digits(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return true;
    }
    if bytes.iter().all(|&b| b == bytes[0]) {
        return true;
    }
    let asc = bytes
        .windows(2)
        .all(|w| w[0].is_ascii_digit() && w[1].is_ascii_digit() && ((w[0] - b'0') + 1) % 10 == (w[1] - b'0'));
    let desc = bytes
        .windows(2)
        .all(|w| w[0].is_ascii_digit() && w[1].is_ascii_digit() && ((w[1] - b'0') + 1) % 10 == (w[0] - b'0'));
    asc || desc
}

fn is_valid_cn_phone(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 11
        && b[0] == b'1'
        && (b'3'..=b'9').contains(&b[1])
        && b.iter().all(|c| c.is_ascii_digit())
        && !is_trivial_digits(s)
}

fn is_valid_cn_idcard(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 18 {
        return false;
    }
    if !b[..17].iter().all(|c| c.is_ascii_digit()) {
        return false;
    }
    if !(b[17].is_ascii_digit() || b[17] == b'X' || b[17] == b'x') {
        return false;
    }
    let year: u32 = s[6..10].parse().unwrap_or(0);
    let month: u32 = s[10..12].parse().unwrap_or(0);
    let day: u32 = s[12..14].parse().unwrap_or(0);
    (1900..=2099).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// 前缀影治理分组：同一组内的条目互为前缀时只保留最完整的一条（0 = 不参与）。
/// 邮箱一组；手机号/身份证/泛长数字同属"数字号码"组（10 位半截号码会被记成泛长数字，补全后才成手机号）。
fn personal_shadow_family(kind: PersonalEntityKind) -> u8 {
    match kind {
        PersonalEntityKind::Email => 1,
        PersonalEntityKind::Phone | PersonalEntityKind::IdCard | PersonalEntityKind::LongNumber => 2,
        _ => 0,
    }
}

fn is_valid_email(s: &str) -> bool {
    if s.len() < 6 || s.len() > 80 || s.contains("://") {
        return false;
    }
    let mut parts = s.split('@');
    let (Some(user), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if user.is_empty() || domain.len() < 4 || !domain.contains('.') {
        return false;
    }
    let Some(tld) = domain.rsplit('.').next() else {
        return false;
    };
    tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_valid_ipv4(s: &str) -> bool {
    let segs: Vec<&str> = s.split('.').collect();
    if segs.len() != 4 {
        return false;
    }
    segs.iter()
        .all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u8>().is_ok())
}

fn is_valid_url(s: &str) -> bool {
    (s.starts_with("http://") || s.starts_with("https://")) && s.len() >= 12 && s.len() <= 120
}

fn is_valid_long_number(s: &str) -> bool {
    let len = s.len();
    if !(8..=19).contains(&len) || !s.bytes().all(|b| b.is_ascii_digit()) || is_trivial_digits(s) {
        return false;
    }
    // 跳过常见 10 位/13 位 Unix 时间戳（16xx/17xx/18xx 开头）
    if (len == 10 || len == 13) && (s.starts_with("16") || s.starts_with("17") || s.starts_with("18")) {
        return false;
    }
    true
}

fn looks_like_address(s: &str) -> bool {
    const MARKERS: &[&str] = &[
        "省", "市", "区", "县", "镇", "街", "路", "巷", "号", "弄", "栋", "幢", "座", "单元", "层",
        "楼", "室", "园", "广场", "大厦", "小区", "开发区", "大道",
    ];
    let hits = MARKERS.iter().filter(|&&m| s.contains(m)).count();
    hits >= 2
}

#[derive(Clone, Copy)]
pub struct BlockedWords<'a> {
    local: Option<&'a FxHashSet<String>>,
    global: Option<&'a FxHashSet<String>>,
}

impl BlockedWords<'_> {
    pub fn is_empty(self) -> bool {
        self.local.is_none() && self.global.is_none()
    }

    pub fn contains(self, word: &str) -> bool {
        self.local.is_some_and(|s| s.contains(word))
            || self.global.is_some_and(|s| s.contains(word))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tj_core::EdgeKind;

    fn step(pinyin: &str, word: &str) -> PathStep {
        PathStep {
            start: 0,
            end: pinyin.len() as u16,
            pinyin: pinyin.into(),
            word: word.into(),
            kind: EdgeKind::Exact,
            freq: 100,
        }
    }

    #[test]
    fn learning_v2_limits_pending_memory_and_rejects_future_timestamps() {
        let mut table = PendingHits::default();
        for i in 0..=MAX_PENDING_HITS {
            record_pending(&mut table, (i.to_string(), "歌".into()), 1000 + i as u64, 600);
        }
        assert_eq!(table.len(), MAX_PENDING_HITS);
        assert!(!table.contains_key(&("0".into(), "歌".into())));
        let (hits, undo) = record_pending(&mut table, ("3".into(), "歌".into()), 999, 600);
        assert_eq!(hits, 1);
        assert!(undo.previous.is_none());
    }

    #[test]
    fn learning_v2_session_does_not_consume_legacy_half_phrase() {
        let mut db = UserDb::in_memory();
        db.observe_commit(None, "小米", &[step("xiao'mi", "小米")]);
        db.observe_session_commit(None, "小米", "手机", &[step("shou'ji", "手机")], 0);
        assert!(!db.has_user_word("小米手机"));
        assert!(db.last_short_commit.is_none());
    }

    #[test]
    fn learning_v2_long_phrase_expiry_and_undo() {
        let mut db = UserDb::in_memory();
        let steps = [
            step("ming'tian", "明天"), step("shang'wu", "上午"),
            step("yi'qi", "一起"), step("qu'kai'hui", "去开会"),
        ];
        let word = "明天上午一起去开会";
        let key = ("mingtianshangwuyiqiqukaihui".to_owned(), word.to_owned());
        db.staging_long_phrases.insert(key.clone(), (1, now_unix_secs() - 86401));
        db.observe_commit(None, word, &steps);
        assert!(!db.has_user_word(word), "expired hit promoted a sentence");
        let previous = db.staging_long_phrases[&key];
        db.observe_commit(None, word, &steps);
        assert!(db.has_user_word(word));
        assert_eq!(db.revert_last_commit().as_deref(), Some(word));
        assert!(!db.has_user_word(word));
        assert_eq!(db.staging_long_phrases.get(&key), Some(&previous));
        db.observe_commit(None, word, &steps);
        assert!(db.has_user_word(word));
    }

    #[test]
    fn learning_v2_pick_matches_pronunciation_domain_and_undo() {
        let mut db = UserDb::in_memory();
        let steps = [step("chong'qing", "重庆")];
        db.set_active_domain(AppDomain::Chat);
        db.observe_commit_with_rank(None, "重庆", &steps, 8);
        let now = now_unix_secs();
        assert!(db.recent_pick_bonus("重庆", "chongqing", now) > 1.0);
        assert_eq!(db.recent_pick_bonus("重庆", "zhong'qing", now), 0.0);
        assert_eq!(db.recent_pick_bonus("重庆", "chong'qing", now + 7201), 0.0);
        db.set_active_domain(AppDomain::Code);
        assert_eq!(db.recent_pick_bonus("重庆", "chongqing", now), 0.0);
        db.observe_commit_with_rank(None, "重庆", &steps, 1);
        assert_eq!(db.revert_last_commit().as_deref(), Some("重庆"));
        db.set_active_domain(AppDomain::Chat);
        assert!(db.recent_pick_bonus("重庆", "chong'qing", now) > 1.0);
        assert!(db.forget_word("重庆"));
        assert_eq!(db.recent_pick_bonus("重庆", "chongqing", now), 0.0);
    }

    #[test]
    fn learning_v2_requires_repeated_function_phrases_on_either_side() {
        for (left, lp, right, rp) in [
            ("今天", "jin'tian", "开会", "kai'hui"),
            ("可以", "ke'yi", "退款", "tui'kuan"),
            ("出差", "chu'chai", "明天", "ming'tian"),
            ("手机", "shou'ji", "可以", "ke'yi"),
            ("什么", "shen'me", "手机", "shou'ji"),
        ] {
            let mut db = UserDb::in_memory();
            let word = format!("{left}{right}");
            for expected in [false, true] {
                db.observe_commit(None, left, &[step(lp, left)]);
                db.observe_commit(Some(left), right, &[step(rp, right)]);
                assert_eq!(db.has_user_word(&word), expected, "{word}");
            }
        }
    }

    #[test]
    fn learning_v2_expired_pair_in_small_live_table_does_not_count() {
        let mut db = UserDb::in_memory();
        let key = ("吴".to_owned(), "桐".to_owned());
        db.recent_pair_hits.insert(key.clone(), (1, now_unix_secs() - 601));
        db.observe_commit(None, "吴", &[step("wu", "吴")]);
        db.observe_commit(Some("吴"), "桐", &[step("tong", "桐")]);
        assert!(!db.has_user_word("吴桐"));
        assert_eq!(db.recent_pair_hits[&key].0, 1);
        assert_eq!(db.revert_last_commit().as_deref(), Some("桐"));
        assert!(!db.recent_pair_hits.contains_key(&key));
    }

    #[test]
    fn learning_v2_undo_does_not_refresh_the_previous_pair() {
        let mut db = UserDb::in_memory();
        let key = ("吴".to_owned(), "桐".to_owned());
        let original = (1, now_unix_secs() - 590);
        db.recent_pair_hits.insert(key.clone(), original);
        db.observe_commit(None, "吴", &[step("wu", "吴")]);
        db.observe_commit(Some("吴"), "桐", &[step("tong", "桐")]);
        assert!(db.has_user_word("吴桐"));
        assert_eq!(db.revert_last_commit().as_deref(), Some("桐"));
        assert!(!db.has_user_word("吴桐"));
        assert_eq!(db.recent_pair_hits[&key], original);
    }

    #[test]
    fn sequential_commit_three_chars_synthesizes_on_first_hit() {
        let mut db = UserDb::in_memory();
        db.observe_commit(None, "沐", &[step("mu", "沐")]);
        db.observe_commit(None, "晓棠", &[step("xiao", "晓"), step("tang", "棠")]);
        assert!(
            db.lookup_phrase("muxiaotang").iter().any(|e| e.word == "沐晓棠"),
            "3-char sequential commits must synthesize on first occurrence"
        );
        assert_eq!(
            db.lookup_jianpin("mxt").first().map(|(w, _, _, _)| w.as_str()),
            Some("沐晓棠")
        );
    }

    #[test]
    fn sequential_commit_two_chars_still_needs_two_hits() {
        let mut db = UserDb::in_memory();
        for round in 1..=2 {
            db.observe_commit(None, "吴", &[step("wu", "吴")]);
            db.observe_commit(Some("吴"), "桐", &[step("tong", "桐")]);
            let merged = db.lookup_phrase("wutong").iter().any(|e| e.word == "吴桐");
            assert_eq!(merged, round == 2, "round {round}: 2-char pair threshold mismatch");
        }
    }

    #[test]
    fn sequential_commit_glue_pair_defers_but_content_phrase_merges_once() {
        let mut db = UserDb::in_memory();
        // 句子胶水：我 + 今天 = 3 字，首次不造词，第二次才合并
        db.observe_commit(None, "我", &[step("wo", "我")]);
        db.observe_commit(Some("我"), "今天", &[step("jin", "今"), step("tian", "天")]);
        assert!(
            !db.lookup_phrase("wojintian").iter().any(|e| e.word == "我今天"),
            "glue piece pair must not synthesize on first hit"
        );
        db.observe_commit(None, "我", &[step("wo", "我")]);
        db.observe_commit(Some("我"), "今天", &[step("jin", "今"), step("tian", "天")]);
        assert!(
            db.lookup_phrase("wojintian").iter().any(|e| e.word == "我今天"),
            "glue piece pair should synthesize after second hit"
        );
        // 内容短语：小米 + 手机 = 4 字，非胶水片段，首次即合并
        db.observe_commit(None, "小米", &[step("xiao", "小"), step("mi", "米")]);
        db.observe_commit(Some("小米"), "手机", &[step("shou", "手"), step("ji", "机")]);
        assert!(
            db.lookup_phrase("xiaomishouji").iter().any(|e| e.word == "小米手机"),
            "content phrase pair must synthesize on first hit"
        );
    }

    #[test]
    fn sequential_commit_pair_state_persists_across_reopen_with_ttl() {
        let tmp = std::env::temp_dir().join(format!(
            "tj_seq_pair_{}_{}.json",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = fs::remove_file(&tmp);

        // 1) 3 字首击跨进程重启：先上屏「沐」落盘，重开后 6 秒内接「晓棠」仍能一次合成
        {
            let mut db = UserDb::open(&tmp).unwrap();
            db.observe_commit(None, "沐", &[step("mu", "沐")]);
            db.save().unwrap();
        }
        {
            let mut db = UserDb::open(&tmp).unwrap();
            db.observe_commit(None, "晓棠", &[step("xiao", "晓"), step("tang", "棠")]);
            assert!(db.lookup_phrase("muxiaotang").iter().any(|e| e.word == "沐晓棠"));
        }

        // 2) 2 字待配对计数跨进程重启：第一次命中落盘，重开后第二次命中仍达 2 次门槛
        let _ = fs::remove_file(&tmp);
        {
            let mut db = UserDb::open(&tmp).unwrap();
            db.observe_commit(None, "吴", &[step("wu", "吴")]);
            db.observe_commit(Some("吴"), "桐", &[step("tong", "桐")]);
            assert!(!db.lookup_phrase("wutong").iter().any(|e| e.word == "吴桐"));
            db.save().unwrap();
        }
        {
            let mut db = UserDb::open(&tmp).unwrap();
            assert!(db.recent_pair_hits.contains_key(&("吴".into(), "桐".into())));
            db.observe_commit(None, "吴", &[step("wu", "吴")]);
            db.observe_commit(Some("吴"), "桐", &[step("tong", "桐")]);
            assert!(
                db.lookup_phrase("wutong").iter().any(|e| e.word == "吴桐"),
                "pair hits persisted before restart must count toward 2-char threshold"
            );
        }

        // 3) 过期状态丢弃：超过 TTL 的配对、超过衔接窗口的 last_short_commit 重开后都不生效
        {
            let mut db = UserDb::open(&tmp).unwrap();
            let now = now_unix_secs();
            db.recent_pair_hits
                .insert(("阿".into(), "明".into()), (1, now.saturating_sub(PAIR_SYNTH_TTL_SECS + 5)));
            db.last_short_commit = Some(("阿".into(), "a".into(), now.saturating_sub(PAIR_CHAIN_GAP_SECS + 5)));
            db.save().unwrap();
        }
        {
            let db = UserDb::open(&tmp).unwrap();
            assert!(!db.recent_pair_hits.contains_key(&("阿".into(), "明".into())));
            assert!(db
                .last_short_commit
                .as_ref()
                .is_none_or(|(w, _, _)| w != "阿"), "stale last_short_commit must be dropped on load");
        }
        let stale = std::env::temp_dir().join(format!("tj_seq_pair_stale_{}.json", std::process::id()));
        fs::write(
            &stale,
            r#"{"version":1,"words":[],"bigrams":[],"pinned":[],"blocked":[],"last_short_commit":["阿","a",1],"recent_pairs":[["阿","明",1,1]]}"#,
        )
        .unwrap();
        {
            let db = UserDb::open(&stale).unwrap();
            assert!(db.recent_pair_hits.is_empty(), "expired pair hits on disk must be ignored on load");
            assert!(db.last_short_commit.is_none(), "expired last_short_commit on disk must be ignored on load");
        }
        let _ = fs::remove_file(&stale);
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn blocked_words_preserve_per_key_and_global_semantics() {
        let mut db = UserDb::in_memory();
        for (key, word) in [("shi", "市"), ("shi", "是"), ("shi", "市"), ("*", "事")] {
            db.block_word(key, word);
        }
        assert_eq!(db.list_blocked().len(), 3);
        assert!(db.is_blocked("*", "事"));
        assert!(db.is_blocked("shi", "事"));
        assert!(!db.is_blocked("s", "市"));
        assert!(db.unblock_word("*", "事"));
        assert!(db.blocked_for("s").is_empty());
        assert!(db.blocked_for("shi").contains("市"));
        assert_eq!(db.clear_blocked(), 2);
        assert!(db.blocked_for("shi").is_empty());
    }

    #[test]
    fn backup_snapshot_merge_is_idempotent_and_replace_restores_exact_counts() {
        let mut src = UserDb::in_memory();
        let w = UserWordEntry { word:"桐家".into(), pinyin:"tongjia".into(),
            segmented_pinyin:"tong'jia".into(), count: 7, last_used_sec: 10 };
        src.insert_word_internal(w.clone());
        src.external_words.push(w.clone());
        src.adapt_total_commits = 25;
        src.fresh_vocab.insert(w.word.clone(), (2, 10));
        let raw = serde_json::to_vec(&src.backup_snapshot()).unwrap();
        let mut dest = UserDb::in_memory();
        for _ in 0..2 {
            dest.restore_snapshot(serde_json::from_slice(&raw).unwrap(),false).unwrap();
        }
        assert_eq!(dest.lookup_phrase("tongjia")[0].count,7);
        assert_eq!(dest.adapt_total_commits,25);
        assert_eq!(dest.external_word_count(),1);
        assert_eq!(dest.fresh_vocab["桐家"].0,2);
        dest.insert_word_internal(UserWordEntry {count:10,..w});
        dest.restore_snapshot(src.backup_snapshot(),true).unwrap();
        assert_eq!(dest.lookup_phrase("tongjia")[0].count,7);
    }

    #[test]
    fn blocked_words_round_trip_through_legacy_backup_and_merge() {
        let tmp = std::env::temp_dir().join(format!("tj_blocked_test_{}.json", std::process::id()));
        let old = r#"{"version":1,"words":[],"bigrams":[],"pinned":[],"blocked":[["shi","市"],["*","事"]]}"#;
        fs::write(&tmp, old).unwrap();
        let db = UserDb::open(&tmp).unwrap();
        assert!(db.is_blocked("shi", "市"));
        assert!(db.is_blocked("s", "事"));
        db.export_backup(&tmp).unwrap();
        let mut merged = UserDb::in_memory();
        merged.block_word("shi", "是");
        merged.import_backup(&tmp).unwrap();
        merged.import_backup(&tmp).unwrap();
        assert!(merged.is_blocked("shi", "市"));
        assert!(merged.is_blocked("s", "事"));
        assert_eq!(merged.clear_blocked(), 3);
        fs::remove_file(tmp).unwrap();
    }

    #[test]
    fn pins_preserve_legacy_format_order_and_independent_removal() {
        let mut db = UserDb::in_memory();
        db.pin_word("abc", "甲", 0);
        db.pin_word("abc", "乙", 0);
        db.pin_word("abc", "甲", 2);
        let rows = db.saved_pins();
        assert_eq!(rows, vec![("abc".into(), "乙".into(), 0), ("abc".into(), "甲".into(), 2)]);
        let mut restored = UserDb::in_memory();
        for (py, w, slot) in rows {
            restored.set_pin(&py, &w, slot);
        }
        assert_eq!(restored.pin_slot("abc", "甲"), Some(2));
        restored.pin_word("def", "乙", 0);
        assert!(restored.forget_word("乙"));
        assert!(restored.pins_for("def").is_empty());
        assert_eq!(restored.pins_for("abc").len(), 1);
        restored.unpin_word("abc", "甲");
        assert!(restored.pins_for("abc").is_empty());
    }

    #[test]
    fn test_learn_and_jianpin_recall() {
        let mut db = UserDb::in_memory();
        let steps = vec![
            PathStep {
                start: 0,
                end: 6,
                pinyin: "hu'tong".into(),
                word: "胡同".into(),
                kind: EdgeKind::Exact,
                freq: 100,
            },
            PathStep {
                start: 6,
                end: 9,
                pinyin: "mao".into(),
                word: "毛".into(),
                kind: EdgeKind::Exact,
                freq: 100,
            },
        ];
        db.observe_commit(Some("去"), "胡同毛", &steps);
        assert_eq!(db.lookup_phrase("hutongmao").len(), 1);
        assert_eq!(db.lookup_jianpin("htm")[0].0, "胡同毛");
        assert!(db.bigram_boost("去", "胡同") > 0.0);
        assert!(db.bigram_boost("胡同", "毛") > 0.0);
    }

    #[test]
    fn test_time_decay_single_word_cools_down_faster_than_frequent() {
        let mut db = UserDb::in_memory();
        let now = now_unix_secs();
        let old_90d = now.saturating_sub(90 * 86400);
        let recent_5m = now.saturating_sub(300);
        let past_2h = now.saturating_sub(7200);

        // 单次 90 天前的旧词 vs 单次 5 分钟内的会话热词 vs 多次高频旧词
        db.insert_word_internal(UserWordEntry {
            word: "旧偶发".into(),
            pinyin: "jiuoufa".into(),
            segmented_pinyin: "jiu'ou'fa".into(),
            count: 1,
            last_used_sec: old_90d,
        });
        db.insert_word_internal(UserWordEntry {
            word: "新热词".into(),
            pinyin: "jiuoufa".into(),
            segmented_pinyin: "jiu'ou'fa".into(),
            count: 1,
            last_used_sec: recent_5m,
        });
        db.insert_word_internal(UserWordEntry {
            word: "两小时前".into(),
            pinyin: "jiuoufa".into(),
            segmented_pinyin: "jiu'ou'fa".into(),
            count: 1,
            last_used_sec: past_2h,
        });
        db.insert_word_internal(UserWordEntry {
            word: "老高频".into(),
            pinyin: "jiuoufa".into(),
            segmented_pinyin: "jiu'ou'fa".into(),
            count: 10,
            last_used_sec: old_90d,
        });

        let b_old_single = db.unigram_boost("jiuoufa", "旧偶发");
        let b_recent_5m = db.unigram_boost("jiuoufa", "新热词");
        let b_past_2h = db.unigram_boost("jiuoufa", "两小时前");
        let b_old_freq = db.unigram_boost("jiuoufa", "老高频");

        // 15 分钟内热词应比 2 小时前多出约 0.30 的短期会话加成
        assert!(
            b_recent_5m - b_past_2h > 0.25,
            "recent={}, past_2h={}",
            b_recent_5m,
            b_past_2h
        );
        // 90 天前的单次词应明显退热（接近 ln(2)*0.15 ≈ 0.104）
        assert!(
            b_old_single < 0.16 && b_old_single < b_past_2h * 0.3,
            "old_single={}, past_2h={}",
            b_old_single,
            b_past_2h
        );
        // 长期高频词仍保留足够底权（远强于单次老词）
        assert!(
            b_old_freq > b_old_single * 5.0,
            "old_freq={}, old_single={}",
            b_old_freq,
            b_old_single
        );
    }

    #[test]
    fn undo_removes_original_domain_boost_after_switch() {
        let mut db = UserDb::in_memory();
        let steps = [PathStep {
            start: 0, end: 6, pinyin: "jie'kou".into(), word: "接口".into(),
            kind: EdgeKind::Exact, freq: 100,
        }];
        db.set_active_domain(AppDomain::Code);
        db.observe_commit(None, "接口", &steps);
        db.set_active_domain(AppDomain::Chat);
        assert_eq!(db.revert_last_commit().as_deref(), Some("接口"));
        db.set_active_domain(AppDomain::Code);
        assert_eq!(db.unigram_boost("jiekou", "接口"), 0.0);
        assert!(db.lookup_jianpin("jk").is_empty());
    }

    #[test]
    fn test_app_domain_isolation_and_persistence() {
        let tmp = std::env::temp_dir().join(format!(
            "tj_userdb_domain_test_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp);

        let steps_jiekou = vec![PathStep {
            start: 0,
            end: 6,
            pinyin: "jie'kou".into(),
            word: "接口".into(),
            kind: EdgeKind::Exact,
            freq: 100,
        }];
        let steps_jiekou_chat = vec![PathStep {
            start: 0,
            end: 6,
            pinyin: "jie'kou".into(),
            word: "借口".into(),
            kind: EdgeKind::Exact,
            freq: 100,
        }];

        {
            let mut db = UserDb::open(&tmp).expect("open temp userdb");
            db.set_active_domain(AppDomain::Code);
            for _ in 0..3 {
                db.observe_commit(None, "接口", &steps_jiekou);
            }
            db.set_active_domain(AppDomain::Chat);
            for _ in 0..3 {
                db.observe_commit(None, "借口", &steps_jiekou_chat);
            }

            // 切到 Code 时「接口」领先「借口」；切到 Chat 时「借口」领先「接口」
            db.set_active_domain(AppDomain::Code);
            assert!(
                db.unigram_boost("jiekou", "接口") > db.unigram_boost("jiekou", "借口") + 0.5,
                "Code domain should prefer 接口"
            );
            db.set_active_domain(AppDomain::Chat);
            assert!(
                db.unigram_boost("jiekou", "借口") > db.unigram_boost("jiekou", "接口") + 0.5,
                "Chat domain should prefer 借口"
            );
            db.save().expect("save temp userdb");
        }

        // 重新加载验证 domain_words 持久化完好
        {
            let mut reloaded = UserDb::open(&tmp).expect("reload temp userdb");
            reloaded.set_active_domain(AppDomain::Code);
            assert!(
                reloaded.unigram_boost("jiekou", "接口")
                    > reloaded.unigram_boost("jiekou", "借口") + 0.5
            );
            reloaded.set_active_domain(AppDomain::Chat);
            assert!(
                reloaded.unigram_boost("jiekou", "借口")
                    > reloaded.unigram_boost("jiekou", "接口") + 0.5
            );
        }

        // 验证旧版无 domain_words 字段的 JSON 可零误差兼容反序列化
        let legacy_json = r#"{"version":1,"words":[],"bigrams":[],"pinned":[],"blocked":[]}"#;
        fs::write(&tmp, legacy_json).expect("write legacy json");
        let legacy_db = UserDb::open(&tmp).expect("load legacy json without domain_words");
        assert_eq!(legacy_db.user_word_count(), 0);
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn snippet_import_only_learns_new_entities() {
        let mut db = UserDb::in_memory();
        let email = "person@example.com";
        assert!(db.import_snippet_text("联系 person@example.com person@example.com"));
        assert_eq!(db.list_personal_entities()[0].count, 1);
        db.personal_entities[0].last_used_sec = 123;
        db.personal_entities[0].custom_category = Some("工作".into());
        assert!(!db.import_snippet_text("PERSON@example.com https://example.com/docs"));
        assert!(db.import_snippet_text("person@example.com 192.168.1.8"));
        assert_eq!(db.list_personal_entities().len(), 2);
        let original = db.list_personal_entities().iter().find(|e| e.value == email).unwrap();
        assert_eq!((original.count, original.last_used_sec), (1, 123));
        assert_eq!(original.custom_category.as_deref(), Some("工作"));
        assert!(db.observe_personal_text(email));
        assert_eq!(db.lookup_personal_prefix("per", 1)[0].count, 2);
    }

    #[test]
    fn test_personal_entities_extract_prefix_semantic_and_long_jianpin() {
        let tmp = std::env::temp_dir().join(format!(
            "tj_userdb_personal_test_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp);

        {
            let mut db = UserDb::open(&tmp).expect("open temp userdb");
            // 1. 自动学习应识别手机号、身份证、邮箱、IP、收件地址，但跳过一次性网址
            assert!(db.observe_personal_text(
                "联系人张三 13800138000 身份证 51010419900101123X 邮箱 wotrix@tongjia.dev 内网 192.168.1.88 官网 https://tongjia.dev/docs",
            ));
            assert!(
                db.lookup_personal_semantic("wz", 3).is_empty(),
                "自动提取不应收录网址"
            );
            assert!(
                db.list_personal_entities().len() >= 4,
                "expected >=4 personal entities, got {}",
                db.list_personal_entities().len()
            );
            // 手动录入常用网址时正常识别为 Url
            assert!(db.observe_personal_text_manual("https://tongjia.dev/docs"));
            assert!(db.observe_personal_text("四川省成都市高新区天府大道中段666号3栋2单元"));

            // 垃圾数字（全同/顺子/13位时间戳）不应被当成长数字记住
            assert!(!db.observe_personal_text("1111111111 1234567890 1712345678901"));

            // 2. 前缀召回：打 138 -> 命中手机号；打 510 -> 命中身份证；打 wot -> 命中邮箱
            let phone_hits = db.lookup_personal_prefix("138", 3);
            assert_eq!(phone_hits.len(), 1);
            assert_eq!(phone_hits[0].kind, PersonalEntityKind::Phone);
            assert_eq!(phone_hits[0].value, "13800138000");

            let id_hits = db.lookup_personal_prefix("510", 3);
            assert_eq!(id_hits.len(), 1);
            assert_eq!(id_hits[0].kind, PersonalEntityKind::IdCard);
            assert_eq!(id_hits[0].value, "51010419900101123X");

            let email_hits = db.lookup_personal_prefix("wot", 3);
            assert_eq!(email_hits.len(), 1);
            assert_eq!(email_hits[0].kind, PersonalEntityKind::Email);
            assert_eq!(email_hits[0].value, "wotrix@tongjia.dev");

            // 3. 中文语义直呼：sjh / sfz / yx / dz / ip / wz
            assert_eq!(
                db.lookup_personal_semantic("sjh", 3)[0].value,
                "13800138000"
            );
            assert_eq!(
                db.lookup_personal_semantic("sfz", 3)[0].value,
                "51010419900101123X"
            );
            assert_eq!(
                db.lookup_personal_semantic("yx", 3)[0].value,
                "wotrix@tongjia.dev"
            );
            assert_eq!(
                db.lookup_personal_semantic("dz", 3)[0].value,
                "四川省成都市高新区天府大道中段666号3栋2单元"
            );
            assert_eq!(db.lookup_personal_semantic("ip", 3)[0].value, "192.168.1.88");
            assert_eq!(
                db.lookup_personal_semantic("wz", 3)[0].value,
                "https://tongjia.dev/docs"
            );

            // 4. 扩容后的 7~10 字常用短句自造词 + 简拼索引（打过一次即可简拼直出）
            let steps = vec![
                PathStep {
                    start: 0,
                    end: 6,
                    pinyin: "shou'dao".into(),
                    word: "收到".into(),
                    kind: EdgeKind::Exact,
                    freq: 100,
                },
                PathStep {
                    start: 6,
                    end: 8,
                    pinyin: "wo".into(),
                    word: "我".into(),
                    kind: EdgeKind::Exact,
                    freq: 100,
                },
                PathStep {
                    start: 8,
                    end: 15,
                    pinyin: "ma'shang".into(),
                    word: "马上".into(),
                    kind: EdgeKind::Exact,
                    freq: 100,
                },
                PathStep {
                    start: 15,
                    end: 22,
                    pinyin: "kan'xia".into(),
                    word: "看下".into(),
                    kind: EdgeKind::Exact,
                    freq: 100,
                },
            ];
            db.observe_commit(None, "收到我马上看下", &steps);
            let jp_hits = db.lookup_jianpin("sdwmskx");
            assert!(
                jp_hits.iter().any(|(w, _, _, _)| w == "收到我马上看下"),
                "expected 7-char phrase in jianpin index, got {:?}",
                jp_hits
            );

            db.save().expect("save temp userdb");
        }

        // 重载后确认个人实体与长短句简拼均完整保留
        {
            let mut reloaded = UserDb::open(&tmp).expect("reload temp userdb");
            assert_eq!(
                reloaded.lookup_personal_prefix("138", 1)[0].value,
                "13800138000"
            );
            assert!(reloaded
                .lookup_jianpin("sdwmskx")
                .iter()
                .any(|(w, _, _, _)| w == "收到我马上看下"));
            assert!(reloaded.add_custom_personal_category("工号"));
            assert!(reloaded.add_personal_entity_with_category(
                PersonalEntityKind::LongNumber,
                "EMP-202608",
                Some("工号"),
            ));
            assert_eq!(reloaded.list_custom_personal_categories(), &["工号".to_string()]);
            assert!(reloaded
                .list_personal_entities()
                .iter()
                .any(|e| e.value == "EMP-202608" && e.effective_label() == "工号"));
            assert!(reloaded.remove_custom_personal_category("工号"));
            assert!(reloaded.list_custom_personal_categories().is_empty());
            assert!(reloaded.remove_personal_entity("13800138000"));
            assert!(reloaded.lookup_personal_prefix("138", 1).is_empty());
            assert!(reloaded.clear_personal_entities() >= 4);
            assert!(reloaded.list_personal_entities().is_empty());
        }
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn email_prefix_shadow_keeps_only_the_most_complete_address() {
        // 完整邮箱先存在：英文直输停在 .co 处误学的半截邮箱必须被忽略，不再出现“看起重复”的两条候选
        let mut db = UserDb::in_memory();
        assert!(db.observe_personal_text("wotrix@foxmail.com"));
        assert!(!db.observe_personal_text("wotrix@foxmail.co"));
        let emails: Vec<&str> = db
            .list_personal_entities()
            .iter()
            .filter(|e| e.kind == PersonalEntityKind::Email)
            .map(|e| e.value.as_str())
            .collect();
        assert_eq!(emails, vec!["wotrix@foxmail.com"]);

        // 半截邮箱先存在时，更完整的邮箱到来会顶替旧残片，始终只保留一条
        let mut upgraded = UserDb::in_memory();
        assert!(upgraded.add_personal_entity(PersonalEntityKind::Email, "wotrix@foxmail.co"));
        assert!(upgraded.add_personal_entity(PersonalEntityKind::Email, "wotrix@foxmail.com"));
        let emails: Vec<&str> = upgraded
            .list_personal_entities()
            .iter()
            .filter(|e| e.kind == PersonalEntityKind::Email)
            .map(|e| e.value.as_str())
            .collect();
        assert_eq!(emails, vec!["wotrix@foxmail.com"]);

        // 其它类型不套用邮箱前缀影规则：合法的 IP / 网址前缀项仍可各自保留
        let mut others = UserDb::in_memory();
        assert!(others.add_personal_entity(PersonalEntityKind::Ip, "192.168.1.8"));
        assert!(others.add_personal_entity(PersonalEntityKind::Ip, "192.168.1.88"));
        assert_eq!(others.list_personal_entities().len(), 2);

        // 数字号码同族：先误学的 10 位半截号码（泛长数字）在完整 11 位手机号到来时被顶替
        let mut numeric = UserDb::in_memory();
        assert!(numeric.add_personal_entity(PersonalEntityKind::LongNumber, "1380013800"));
        assert!(numeric.add_personal_entity(PersonalEntityKind::Phone, "13800138000"));
        let vals: Vec<&str> = numeric
            .list_personal_entities()
            .iter()
            .map(|e| e.value.as_str())
            .collect();
        assert_eq!(vals, vec!["13800138000"]);
        // 完整手机号已存在时，后到的半截号码直接忽略
        assert!(!numeric.add_personal_entity(PersonalEntityKind::LongNumber, "1380013800"));
        // 高使用次数的短号码视为真实独立号码：完整长号到来时不顶替
        let mut legit = UserDb::in_memory();
        for _ in 0..5 {
            assert!(legit.add_personal_entity(PersonalEntityKind::LongNumber, "1380013800"));
        }
        assert!(legit.add_personal_entity(PersonalEntityKind::Phone, "13800138000"));
        assert_eq!(legit.list_personal_entities().len(), 2);
    }
}
