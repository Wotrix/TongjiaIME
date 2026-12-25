//! 本地多维打字统计持久化模块（纯离线、零额外依赖）
//! - 支撑「今日 / 本周 / 本月 / 全部」四档实时统计
//! - 统计维度：累计字数、真实滑动窗口 CPM 与峰值、语音占比与节省时间、连续陪伴天数与等级、
//!   键盘/语音堆叠趋势、4 种输入方式构成、前台应用分布、高频词、18 周每日热力图与成就徽章
//! - 兼容旧版 `typing_stats.json`，并自动回溯 `%APPDATA%\Tongjia\local_usage.tsv`

mod backup;
pub(crate) use backup::today;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const MAX_DAILY_KEEP: usize = 365;
const FLUSH_INTERVAL_SECS: u64 = 15;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct DailyTypingStat {
    pub chars: u64,
    pub commits: u64,
    pub top1: u64,
    pub keyboard_chars: u64,
    pub voice_chars: u64,
    pub clip_chars: u64,
    pub symbol_chars: u64,
    pub peak_cpm: u32,
    pub active_minutes: u32,
    #[serde(default = "default_hours_24")]
    pub hourly_keyboard: Vec<u64>,
    #[serde(default = "default_hours_24")]
    pub hourly_voice: Vec<u64>,
    #[serde(default)]
    pub apps: BTreeMap<String, u64>,
}

fn default_hours_24() -> Vec<u64> {
    vec![0; 24]
}

impl DailyTypingStat {
    fn ensure_hours(&mut self) {
        if self.hourly_keyboard.len() != 24 {
            self.hourly_keyboard.resize(24, 0);
        }
        if self.hourly_voice.len() != 24 {
            self.hourly_voice.resize(24, 0);
        }
    }

    /// 兼容旧版仅写 `chars` 未分项的历史记录
    fn effective_keyboard(&self) -> u64 {
        let accounted = self.keyboard_chars + self.voice_chars + self.clip_chars + self.symbol_chars;
        if self.chars > accounted {
            self.keyboard_chars + (self.chars - accounted)
        } else {
            self.keyboard_chars
        }
    }

    fn effective_total(&self) -> u64 {
        let sum = self.keyboard_chars + self.voice_chars + self.clip_chars + self.symbol_chars;
        self.chars.max(sum)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct TypingStatsDisk {
    version: u32,
    total_chars: u64,
    total_commits: u64,
    top1_commits: u64,
    voice_chars: u64,
    clip_chars: u64,
    symbol_chars: u64,
    peak_cpm: u32,
    daily: BTreeMap<String, DailyTypingStat>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TrendBucketDto {
    pub label: String,
    pub full_label: String,
    pub keyboard: u64,
    pub voice: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct MethodSliceDto {
    pub key: String,
    pub label: String,
    pub chars: u64,
    pub pct: f64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AppShareDto {
    pub app: String,
    pub chars: u64,
    pub pct: f64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TopWordDto {
    pub word: String,
    pub count: u64,
    pub pct: f64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HeatmapCellDto {
    pub date: String,
    pub chars: u64,
    pub level: u8, // 0..=4
    pub is_today: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AchievementDto {
    pub id: String,
    pub title: String,
    pub desc: String,
    pub unlocked: bool,
    pub progress_pct: u32,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RangeStatsDto {
    pub subtitle: String,
    pub total_chars: u64,
    pub total_commits: u64,
    pub delta_pct: Option<f64>,
    pub avg_cpm: u32,
    pub peak_cpm: u32,
    pub voice_chars: u64,
    pub voice_ratio: f64,
    pub saved_minutes: u32,
    pub top1_rate: f64,
    pub trend: Vec<TrendBucketDto>,
    pub methods: Vec<MethodSliceDto>,
    pub apps: Vec<AppShareDto>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TypingStatsDto {
    // 兼容旧字段
    pub today_chars: u64,
    pub today_commits: u64,
    pub total_chars: u64,
    pub total_commits: u64,
    pub voice_chars: u64,
    pub top1_rate: f64,
    pub active_days: u64,
    pub peak_day_chars: u64,
    // 新版丰富仪表盘字段
    pub today_label: String,
    pub streak_days: u64,
    pub level_num: u32,
    pub level_title: String,
    pub ranges: BTreeMap<String, RangeStatsDto>,
    pub heatmap_18w: Vec<HeatmapCellDto>,
    pub top_words: Vec<TopWordDto>,
    pub achievements: Vec<AchievementDto>,
}

struct TypingStatsInner {
    disk: TypingStatsDisk,
    dirty: bool,
    last_flush: Instant,
    /// 最近 60 秒内的输入事件 (unix_ms, chars)，用于真实计算当前与峰值 CPM
    recent_window: VecDeque<(u64, u64)>,
    last_minute_bucket: u64,
}

pub(crate) struct TypingStatsStore {
    path: Option<PathBuf>,
    usage_path: Option<PathBuf>,
    inner: Mutex<TypingStatsInner>,
}

impl TypingStatsStore {
    pub(crate) fn load(config_dir: Option<&Path>) -> Self {
        let stats_path = config_dir.map(|d| d.join("typing_stats.json"));
        let usage_path = config_dir.map(|d| d.join("local_usage.tsv"));
        let mut loaded_from_disk = false;
        let mut disk = TypingStatsDisk {
            version: 2,
            ..Default::default()
        };

        if let Some(ref p) = stats_path {
            if let Ok(raw) = std::fs::read_to_string(p) {
                if let Ok(parsed) = serde_json::from_str::<TypingStatsDisk>(&raw) {
                    disk = parsed;
                    loaded_from_disk = true;
                }
            }
        }

        let mut dirty = false;
        if !loaded_from_disk {
            if let Some(ref up) = usage_path {
                if let Ok(raw) = std::fs::read_to_string(up) {
                    if backfill_from_local_usage(&mut disk, &raw) > 0 {
                        dirty = true;
                    }
                }
            }
        } else if disk.version < 2 {
            // 从 v1 升级到 v2：把历史每日 chars 规范到 keyboard_chars，并从 local_usage.tsv 补齐小时分布与真实速度估算
            for day in disk.daily.values_mut() {
                day.ensure_hours();
                let kb = day.effective_keyboard();
                day.keyboard_chars = kb;
            }
            if let Some(ref up) = usage_path {
                if let Ok(raw) = std::fs::read_to_string(up) {
                    enrich_hours_and_cpm_from_usage(&mut disk, &raw);
                }
            }
            disk.version = 2;
            dirty = true;
        }

        let store = Self {
            path: stats_path,
            usage_path,
            inner: Mutex::new(TypingStatsInner {
                disk,
                dirty,
                last_flush: Instant::now(),
                recent_window: VecDeque::with_capacity(64),
                last_minute_bucket: 0,
            }),
        };
        if dirty {
            store.flush();
        }
        store
    }

    pub(crate) fn record_keyboard_commit(
        &self,
        text: &str,
        cand_idx: Option<usize>,
        app_name: Option<&str>,
    ) {
        self.record_event(text, InputChannel::Keyboard(cand_idx == Some(0)), app_name);
    }

    pub(crate) fn record_voice_commit(&self, text: &str, app_name: Option<&str>) {
        self.record_event(text, InputChannel::Voice, app_name);
    }

    pub(crate) fn record_panel_commit(&self, text: &str, app_name: Option<&str>) {
        let ch = if is_mostly_symbol_or_emoji(text) {
            InputChannel::Symbol
        } else {
            InputChannel::Clipboard
        };
        self.record_event(text, ch, app_name);
    }

    fn record_event(&self, text: &str, channel: InputChannel, app_name: Option<&str>) {
        let char_count = count_effective_chars(text);
        if char_count == 0 {
            return;
        }
        let now_s = now_unix_secs();
        let now_ms = now_unix_ms();
        let off = local_tz_offset_secs();
        let (y, m, d, hour) = unix_to_local_ymdh(now_s, off);
        let today = format!("{y:04}-{m:02}-{d:02}");
        let minute_bucket = now_s / 60;

        if let Ok(mut g) = self.inner.lock() {
            // 滑动 60 秒窗口计算真实 CPM（仅针对主动输入：键盘与语音）
            let mut cur_cpm: u32 = 0;
            if matches!(channel, InputChannel::Keyboard(_) | InputChannel::Voice) {
                let cutoff = now_ms.saturating_sub(60_000);
                while let Some(&(ts, _)) = g.recent_window.front() {
                    if ts < cutoff {
                        g.recent_window.pop_front();
                    } else {
                        break;
                    }
                }
                g.recent_window.push_back((now_ms, char_count));
                let win_chars: u64 = g.recent_window.iter().map(|&(_, c)| c).sum();
                if g.recent_window.len() >= 2 {
                    let span_ms = now_ms
                        .saturating_sub(g.recent_window.front().map(|x| x.0).unwrap_or(now_ms))
                        .max(8_000);
                    let est = ((win_chars as f64) * 60_000.0 / (span_ms as f64)).round() as u32;
                    cur_cpm = est.min(360);
                } else {
                    cur_cpm = (win_chars as u32).min(120);
                }
            }

            let is_new_minute = minute_bucket != g.last_minute_bucket;
            if is_new_minute {
                g.last_minute_bucket = minute_bucket;
            }

            g.disk.total_chars = g.disk.total_chars.saturating_add(char_count);
            g.disk.total_commits = g.disk.total_commits.saturating_add(1);
            if cur_cpm > g.disk.peak_cpm {
                g.disk.peak_cpm = cur_cpm;
            }
            match channel {
                InputChannel::Keyboard(is_top1) => {
                    if is_top1 {
                        g.disk.top1_commits = g.disk.top1_commits.saturating_add(1);
                    }
                }
                InputChannel::Voice => {
                    g.disk.voice_chars = g.disk.voice_chars.saturating_add(char_count);
                }
                InputChannel::Clipboard => {
                    g.disk.clip_chars = g.disk.clip_chars.saturating_add(char_count);
                }
                InputChannel::Symbol => {
                    g.disk.symbol_chars = g.disk.symbol_chars.saturating_add(char_count);
                }
            }

            let day = g.disk.daily.entry(today).or_default();
            day.ensure_hours();
            day.chars = day.chars.saturating_add(char_count);
            day.commits = day.commits.saturating_add(1);
            if is_new_minute {
                day.active_minutes = day.active_minutes.saturating_add(1);
            }
            if cur_cpm > day.peak_cpm {
                day.peak_cpm = cur_cpm;
            }
            let h_idx = (hour as usize).min(23);
            match channel {
                InputChannel::Keyboard(is_top1) => {
                    day.keyboard_chars = day.keyboard_chars.saturating_add(char_count);
                    day.hourly_keyboard[h_idx] =
                        day.hourly_keyboard[h_idx].saturating_add(char_count);
                    if is_top1 {
                        day.top1 = day.top1.saturating_add(1);
                    }
                }
                InputChannel::Voice => {
                    day.voice_chars = day.voice_chars.saturating_add(char_count);
                    day.hourly_voice[h_idx] = day.hourly_voice[h_idx].saturating_add(char_count);
                }
                InputChannel::Clipboard => {
                    day.clip_chars = day.clip_chars.saturating_add(char_count);
                }
                InputChannel::Symbol => {
                    day.symbol_chars = day.symbol_chars.saturating_add(char_count);
                }
            }

            if let Some(app) = app_name.map(str::trim).filter(|s| !s.is_empty()) {
                let entry = day.apps.entry(app.to_string()).or_insert(0);
                *entry = entry.saturating_add(char_count);
            }

            trim_old_days(&mut g.disk.daily);
            g.dirty = true;
            let force_flush = matches!(channel, InputChannel::Voice);
            if force_flush || g.last_flush.elapsed().as_secs() >= FLUSH_INTERVAL_SECS {
                if let Some(ref p) = self.path {
                    persist_disk(p, &g.disk);
                }
                g.dirty = false;
                g.last_flush = Instant::now();
            }
        }
    }

    pub(crate) fn flush(&self) {
        if let Ok(mut g) = self.inner.lock() {
            if !g.dirty {
                return;
            }
            if let Some(ref p) = self.path {
                persist_disk(p, &g.disk);
            }
            g.dirty = false;
            g.last_flush = Instant::now();
        }
    }

    pub(crate) fn reset(&self) -> TypingStatsDto {
        if let Ok(mut g) = self.inner.lock() {
            g.disk = TypingStatsDisk {
                version: 2,
                ..Default::default()
            };
            g.recent_window.clear();
            g.dirty = false;
            g.last_flush = Instant::now();
            if let Some(ref p) = self.path {
                persist_disk(p, &g.disk);
            }
        }
        self.snapshot(&[])
    }

    /// 构建完整多维仪表盘 DTO（`top_user_words` 可由 `ServiceCore` 从 `UserDb` 注入补充高频词）
    pub(crate) fn snapshot(&self, top_user_words: &[(String, u64)]) -> TypingStatsDto {
        self.flush();
        let now = now_unix_secs();
        let off = local_tz_offset_secs();
        let (ty, tm, td, _) = unix_to_local_ymdh(now, off);
        let today_key = format!("{ty:04}-{tm:02}-{td:02}");
        let today_label = format!("{tm:02}月{td:02}日");

        let disk_clone = match self.inner.lock() {
            Ok(g) => g.disk.clone(),
            Err(_) => TypingStatsDisk::default(),
        };

        let today_stat = disk_clone
            .daily
            .get(&today_key)
            .cloned()
            .unwrap_or_default();
        let active_days = disk_clone
            .daily
            .values()
            .filter(|v| v.effective_total() > 0)
            .count() as u64;
        let peak_day_chars = disk_clone
            .daily
            .values()
            .map(|v| v.effective_total())
            .max()
            .unwrap_or(0);
        let streak_days = compute_streak_days(&disk_clone.daily, now, off);
        let (level_num, level_title) = compute_level(disk_clone.total_chars, active_days);

        // 构造 4 个时间范围：today / week / month / all
        let mut ranges = BTreeMap::new();
        ranges.insert(
            "today".to_string(),
            build_today_range(&disk_clone, now, off, &today_label),
        );
        ranges.insert(
            "week".to_string(),
            build_days_range(&disk_clone, now, off, 7, "近 7 天数据 · 实时统计中"),
        );
        ranges.insert(
            "month".to_string(),
            build_days_range(&disk_clone, now, off, 30, "近 30 天数据 · 实时统计中"),
        );
        ranges.insert(
            "all".to_string(),
            build_all_range(&disk_clone, now, off, active_days),
        );

        let heatmap_18w = build_heatmap_18w(&disk_clone.daily, now, off);
        let top_words = build_top_words(self.usage_path.as_deref(), top_user_words);

        let all_range = ranges.get("all");
        let overall_top1 = all_range.map(|r| r.top1_rate).unwrap_or(0.0);
        let overall_voice_ratio = all_range.map(|r| r.voice_ratio).unwrap_or(0.0);
        let overall_peak_cpm = disk_clone
            .peak_cpm
            .max(disk_clone.daily.values().map(|d| d.peak_cpm).max().unwrap_or(0));

        let achievements = build_achievements(
            peak_day_chars,
            overall_voice_ratio,
            disk_clone.voice_chars,
            overall_peak_cpm,
            overall_top1,
            disk_clone.total_chars,
        );

        TypingStatsDto {
            today_chars: today_stat.effective_total(),
            today_commits: today_stat.commits,
            total_chars: disk_clone.total_chars,
            total_commits: disk_clone.total_commits,
            voice_chars: disk_clone.voice_chars,
            top1_rate: overall_top1,
            active_days,
            peak_day_chars,
            today_label,
            streak_days,
            level_num,
            level_title: level_title.to_string(),
            ranges,
            heatmap_18w,
            top_words,
            achievements,
        }
    }
}

enum InputChannel {
    Keyboard(bool),
    Voice,
    Clipboard,
    Symbol,
}

fn is_mostly_symbol_or_emoji(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.starts_with("__TJ_IMG__:") {
        return false;
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() > 12 {
        return false;
    }
    let non_word = chars
        .iter()
        .filter(|&&c| !c.is_alphanumeric() && !('\u{4E00}'..='\u{9FFF}').contains(&c))
        .count();
    non_word * 2 >= chars.len()
}

fn count_effective_chars(text: &str) -> u64 {
    if text.starts_with("__TJ_IMG__:") {
        return 1;
    }
    text.chars().filter(|c| !c.is_control()).count() as u64
}

fn build_today_range(
    disk: &TypingStatsDisk,
    now: u64,
    off: i64,
    today_label: &str,
) -> RangeStatsDto {
    let today_key = date_key_offset(now, off, 0);
    let yest_key = date_key_offset(now, off, 1);
    let today = disk.daily.get(&today_key).cloned().unwrap_or_default();
    let yest_chars = disk
        .daily
        .get(&yest_key)
        .map(|d| d.effective_total())
        .unwrap_or(0);

    let total_chars = today.effective_total();
    let delta_pct = if yest_chars > 0 && total_chars > 0 {
        let pct = ((total_chars as f64 - yest_chars as f64) / yest_chars as f64) * 100.0;
        Some((pct * 10.0).round() / 10.0)
    } else {
        None
    };

    // 按 2 小时分桶展示今日 6~10 个活跃时段（默认至少展示 08:00..22:00 的 8 个时段或包含全部有数据时段）
    let mut kb_2h = [0u64; 12];
    let mut vc_2h = [0u64; 12];
    for h in 0..24 {
        let kb = today.hourly_keyboard.get(h).copied().unwrap_or(0);
        let vc = today.hourly_voice.get(h).copied().unwrap_or(0);
        kb_2h[h / 2] += kb;
        vc_2h[h / 2] += vc;
    }
    // 找出有数据的时段范围，默认聚焦 08:00 - 22:00（8 根柱子最清爽美观）
    let mut min_b = 4usize; // 08:00
    let mut max_b = 11usize; // 22:00
    for b in 0..12 {
        if kb_2h[b] + vc_2h[b] > 0 {
            if b < min_b {
                min_b = b;
            }
            if b > max_b {
                max_b = b;
            }
        }
    }
    let mut trend = Vec::new();
    for b in min_b..=max_b {
        let h_start = b * 2;
        let label = format!("{h_start:02}:00");
        let full_label = format!("{h_start:02}:00 - {:02}:00", (h_start + 2).min(24));
        let kb = kb_2h[b];
        let vc = vc_2h[b];
        trend.push(TrendBucketDto {
            label,
            full_label,
            keyboard: kb,
            voice: vc,
            total: kb + vc,
        });
    }

    let kb = today.effective_keyboard();
    let vc = today.voice_chars;
    let clip = today.clip_chars;
    let sym = today.symbol_chars;
    let avg_cpm = compute_avg_cpm(kb + vc, today.active_minutes, today.peak_cpm);
    let peak_cpm = today.peak_cpm.max(avg_cpm);

    RangeStatsDto {
        subtitle: format!("今日数据 · 实时统计中（{today_label}）"),
        total_chars,
        total_commits: today.commits,
        delta_pct,
        avg_cpm,
        peak_cpm,
        voice_chars: vc,
        voice_ratio: ratio_pct(vc, total_chars),
        saved_minutes: estimate_saved_minutes(vc),
        top1_rate: ratio_pct(today.top1, today.commits),
        trend,
        methods: build_methods(kb, vc, clip, sym),
        apps: build_app_shares(&today.apps),
    }
}

fn build_days_range(
    disk: &TypingStatsDisk,
    now: u64,
    off: i64,
    days: u64,
    subtitle: &str,
) -> RangeStatsDto {
    let mut total_chars = 0u64;
    let mut total_commits = 0u64;
    let mut total_top1 = 0u64;
    let mut kb_sum = 0u64;
    let mut vc_sum = 0u64;
    let mut clip_sum = 0u64;
    let mut sym_sum = 0u64;
    let mut active_mins = 0u32;
    let mut peak_cpm = 0u32;
    let mut apps_agg: BTreeMap<String, u64> = BTreeMap::new();

    let mut prev_chars = 0u64;
    for d_ago in days..(days * 2) {
        let key = date_key_offset(now, off, d_ago);
        if let Some(s) = disk.daily.get(&key) {
            prev_chars += s.effective_total();
        }
    }

    let mut raw_days: Vec<(String, String, u64, u64)> = Vec::with_capacity(days as usize);
    for d_ago in (0..days).rev() {
        let ts = now.saturating_sub(d_ago * 86_400);
        let (y, m, d, _) = unix_to_local_ymdh(ts, off);
        let key = format!("{y:04}-{m:02}-{d:02}");
        let short = if d_ago == 0 {
            "今天".to_string()
        } else {
            format!("{m:02}-{d:02}")
        };
        let stat = disk.daily.get(&key).cloned().unwrap_or_default();
        let kb = stat.effective_keyboard();
        let vc = stat.voice_chars;
        total_chars += stat.effective_total();
        total_commits += stat.commits;
        total_top1 += stat.top1;
        kb_sum += kb;
        vc_sum += vc;
        clip_sum += stat.clip_chars;
        sym_sum += stat.symbol_chars;
        active_mins = active_mins.saturating_add(stat.active_minutes);
        peak_cpm = peak_cpm.max(stat.peak_cpm);
        for (app, cnt) in &stat.apps {
            *apps_agg.entry(app.clone()).or_insert(0) += cnt;
        }
        raw_days.push((short, key, kb, vc));
    }

    // 7 天直接展示 7 根柱；30 天合并为 10 根（每 3 天一柱），既清晰又绝不拥挤
    let trend: Vec<TrendBucketDto> = if days <= 10 {
        raw_days
            .into_iter()
            .map(|(label, full_label, kb, vc)| TrendBucketDto {
                label,
                full_label,
                keyboard: kb,
                voice: vc,
                total: kb + vc,
            })
            .collect()
    } else {
        raw_days
            .chunks(3)
            .map(|chunk| {
                let first = &chunk[0];
                let last = &chunk[chunk.len() - 1];
                let kb: u64 = chunk.iter().map(|c| c.2).sum();
                let vc: u64 = chunk.iter().map(|c| c.3).sum();
                TrendBucketDto {
                    label: last.0.clone(),
                    full_label: format!("{} ~ {}", first.1, last.1),
                    keyboard: kb,
                    voice: vc,
                    total: kb + vc,
                }
            })
            .collect()
    };

    let delta_pct = if prev_chars > 0 && total_chars > 0 {
        let pct = ((total_chars as f64 - prev_chars as f64) / prev_chars as f64) * 100.0;
        Some((pct * 10.0).round() / 10.0)
    } else {
        None
    };

    let avg_cpm = compute_avg_cpm(kb_sum + vc_sum, active_mins, peak_cpm);
    let peak_cpm = peak_cpm.max(avg_cpm);

    RangeStatsDto {
        subtitle: subtitle.to_string(),
        total_chars,
        total_commits,
        delta_pct,
        avg_cpm,
        peak_cpm,
        voice_chars: vc_sum,
        voice_ratio: ratio_pct(vc_sum, total_chars),
        saved_minutes: estimate_saved_minutes(vc_sum),
        top1_rate: ratio_pct(total_top1, total_commits),
        trend,
        methods: build_methods(kb_sum, vc_sum, clip_sum, sym_sum),
        apps: build_app_shares(&apps_agg),
    }
}

fn build_all_range(
    disk: &TypingStatsDisk,
    now: u64,
    off: i64,
    active_days: u64,
) -> RangeStatsDto {
    let mut kb_sum = 0u64;
    let mut vc_sum = 0u64;
    let mut clip_sum = 0u64;
    let mut sym_sum = 0u64;
    let mut active_mins = 0u32;
    let mut peak_cpm = disk.peak_cpm;
    let mut apps_agg: BTreeMap<String, u64> = BTreeMap::new();
    let mut by_month: BTreeMap<String, (u64, u64)> = BTreeMap::new();

    for (date, stat) in &disk.daily {
        let kb = stat.effective_keyboard();
        let vc = stat.voice_chars;
        kb_sum += kb;
        vc_sum += vc;
        clip_sum += stat.clip_chars;
        sym_sum += stat.symbol_chars;
        active_mins = active_mins.saturating_add(stat.active_minutes);
        peak_cpm = peak_cpm.max(stat.peak_cpm);
        for (app, cnt) in &stat.apps {
            *apps_agg.entry(app.clone()).or_insert(0) += cnt;
        }
        let ym = date.get(0..7).unwrap_or(date).to_string();
        let entry = by_month.entry(ym).or_insert((0, 0));
        entry.0 += kb;
        entry.1 += vc;
    }

    // 全部视图：若只有 1 个月的数据，展示最近 7 天更有信息量；多月时展示按月趋势
    let trend: Vec<TrendBucketDto> = if by_month.len() <= 2 {
        build_days_range(disk, now, off, 7, "").trend
    } else {
        by_month
            .into_iter()
            .rev()
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|(ym, (kb, vc))| TrendBucketDto {
                label: ym.get(5..7).map(|m| format!("{m}月")).unwrap_or(ym.clone()),
                full_label: ym,
                keyboard: kb,
                voice: vc,
                total: kb + vc,
            })
            .collect()
    };

    let total_chars = disk.total_chars.max(kb_sum + vc_sum + clip_sum + sym_sum);
    let voice_total = disk.voice_chars.max(vc_sum);
    let clip_total = disk.clip_chars.max(clip_sum);
    let sym_total = disk.symbol_chars.max(sym_sum);
    let kb_total = total_chars.saturating_sub(voice_total + clip_total + sym_total);
    let avg_cpm = compute_avg_cpm(kb_total + voice_total, active_mins, peak_cpm);
    let peak_cpm = peak_cpm.max(avg_cpm);

    RangeStatsDto {
        subtitle: format!("全部历史数据 · 累计活跃 {active_days} 天"),
        total_chars,
        total_commits: disk.total_commits,
        delta_pct: None,
        avg_cpm,
        peak_cpm,
        voice_chars: voice_total,
        voice_ratio: ratio_pct(voice_total, total_chars),
        saved_minutes: estimate_saved_minutes(voice_total),
        top1_rate: ratio_pct(disk.top1_commits, disk.total_commits),
        trend,
        methods: build_methods(kb_total, voice_total, clip_total, sym_total),
        apps: build_app_shares(&apps_agg),
    }
}

fn build_methods(kb: u64, vc: u64, clip: u64, sym: u64) -> Vec<MethodSliceDto> {
    let total = kb + vc + clip + sym;
    vec![
        MethodSliceDto {
            key: "keyboard".into(),
            label: "拼音打字".into(),
            chars: kb,
            pct: ratio_pct(kb, total),
        },
        MethodSliceDto {
            key: "voice".into(),
            label: "语音输入".into(),
            chars: vc,
            pct: ratio_pct(vc, total),
        },
        MethodSliceDto {
            key: "clipboard".into(),
            label: "剪贴板 / 短语".into(),
            chars: clip,
            pct: ratio_pct(clip, total),
        },
        MethodSliceDto {
            key: "symbol".into(),
            label: "表情符号".into(),
            chars: sym,
            pct: ratio_pct(sym, total),
        },
    ]
}

fn build_app_shares(apps: &BTreeMap<String, u64>) -> Vec<AppShareDto> {
    let total: u64 = apps.values().sum();
    if total == 0 {
        return Vec::new();
    }
    let mut list: Vec<(&String, &u64)> = apps.iter().filter(|(_, &c)| c > 0).collect();
    list.sort_by(|a, b| b.1.cmp(a.1));
    list.into_iter()
        .take(5)
        .map(|(app, &chars)| AppShareDto {
            app: app.clone(),
            chars,
            pct: ratio_pct(chars, total),
        })
        .collect()
}

fn build_top_words(usage_path: Option<&Path>, top_user_words: &[(String, u64)]) -> Vec<TopWordDto> {
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    for (w, c) in top_user_words {
        if w.chars().count() >= 2 && *c > 0 {
            *counts.entry(w.clone()).or_insert(0) += *c;
        }
    }
    if let Some(p) = usage_path {
        if let Ok(raw) = std::fs::read_to_string(p) {
            for line in raw.lines() {
                let mut cols = line.split('\t');
                let _ts = cols.next();
                let _py = cols.next();
                if let Some(word) = cols.next().map(str::trim) {
                    let len = word.chars().count();
                    if (2..=8).contains(&len) {
                        *counts.entry(word.to_string()).or_insert(0) += 1;
                    }
                }
            }
        }
    }
    let mut vec: Vec<(String, u64)> = counts.into_iter().collect();
    vec.sort_by(|a, b| b.1.cmp(&a.1));
    let top: Vec<(String, u64)> = vec.into_iter().take(5).collect();
    let max_c = top.first().map(|x| x.1).unwrap_or(1).max(1);
    top.into_iter()
        .map(|(word, count)| TopWordDto {
            word,
            count,
            pct: ((count as f64 / max_c as f64) * 1000.0).round() / 10.0,
        })
        .collect()
}

fn build_heatmap_18w(
    daily: &BTreeMap<String, DailyTypingStat>,
    now: u64,
    off: i64,
) -> Vec<HeatmapCellDto> {
    const TOTAL_CELLS: u64 = 18 * 7; // 126 天
    let mut vals: Vec<(String, u64, bool)> = Vec::with_capacity(TOTAL_CELLS as usize);
    let mut max_v = 0u64;
    for d_ago in (0..TOTAL_CELLS).rev() {
        let key = date_key_offset(now, off, d_ago);
        let chars = daily.get(&key).map(|s| s.effective_total()).unwrap_or(0);
        if chars > max_v {
            max_v = chars;
        }
        vals.push((key, chars, d_ago == 0));
    }
    vals.into_iter()
        .map(|(date, chars, is_today)| {
            let level = if chars == 0 || max_v == 0 {
                0
            } else {
                let ratio = chars as f64 / max_v as f64;
                if ratio >= 0.75 {
                    4
                } else if ratio >= 0.45 {
                    3
                } else if ratio >= 0.18 {
                    2
                } else {
                    1
                }
            };
            HeatmapCellDto {
                date,
                chars,
                level,
                is_today,
            }
        })
        .collect()
}

fn build_achievements(
    peak_day_chars: u64,
    voice_ratio: f64,
    voice_chars: u64,
    peak_cpm: u32,
    top1_rate: f64,
    total_chars: u64,
) -> Vec<AchievementDto> {
    let a1_pct = ((peak_day_chars as f64 / 10_000.0) * 100.0).min(100.0).round() as u32;
    let a2_unlocked = voice_ratio >= 30.0 || voice_chars >= 500;
    let a2_pct = if a2_unlocked {
        100
    } else {
        ((voice_ratio / 30.0).max(voice_chars as f64 / 500.0) * 100.0)
            .min(99.0)
            .round() as u32
    };
    let a3_unlocked = peak_cpm >= 120 || (top1_rate >= 85.0 && total_chars >= 500);
    let a3_pct = if a3_unlocked {
        100
    } else {
        ((peak_cpm as f64 / 120.0).max(top1_rate / 85.0) * 100.0)
            .min(99.0)
            .round() as u32
    };
    let a4_pct = ((total_chars as f64 / 1_000_000.0) * 100.0).min(100.0).round() as u32;

    vec![
        AchievementDto {
            id: "daily_10k".into(),
            title: "键盘侠客".into(),
            desc: if peak_day_chars >= 10_000 {
                "单日破万字".into()
            } else {
                format!("单日最高 {} / 10,000 字", peak_day_chars)
            },
            unlocked: peak_day_chars >= 10_000,
            progress_pct: a1_pct,
        },
        AchievementDto {
            id: "voice_pioneer".into(),
            title: "语音先锋".into(),
            desc: if a2_unlocked {
                "语音占比 30%+ 或累计 500 字".into()
            } else {
                format!("进度 {a2_pct}% · 右 Alt 说话")
            },
            unlocked: a2_unlocked,
            progress_pct: a2_pct,
        },
        AchievementDto {
            id: "efficiency_pro".into(),
            title: "高效能手".into(),
            desc: if a3_unlocked {
                if peak_cpm >= 120 {
                    format!("峰值 {peak_cpm} 字/分")
                } else {
                    format!("首选直出率 {top1_rate:.1}%")
                }
            } else {
                "峰值 120+ 字/分或直出 85%+".into()
            },
            unlocked: a3_unlocked,
            progress_pct: a3_pct,
        },
        AchievementDto {
            id: "million_master".into(),
            title: "百万字宗师".into(),
            desc: if total_chars >= 1_000_000 {
                "累计突破百万字".into()
            } else {
                format!("进度 {a4_pct}%")
            },
            unlocked: total_chars >= 1_000_000,
            progress_pct: a4_pct,
        },
    ]
}

fn compute_streak_days(daily: &BTreeMap<String, DailyTypingStat>, now: u64, off: i64) -> u64 {
    let mut streak = 0u64;
    // 若今天还没打字，也允许从昨天起算连续天数不立即归零
    let today_has = daily
        .get(&date_key_offset(now, off, 0))
        .map(|s| s.effective_total() > 0)
        .unwrap_or(false);
    let start_offset = if today_has { 0 } else { 1 };
    for d_ago in start_offset..365 {
        let key = date_key_offset(now, off, d_ago);
        if daily
            .get(&key)
            .map(|s| s.effective_total() > 0)
            .unwrap_or(false)
        {
            streak += 1;
        } else {
            break;
        }
    }
    streak
}

fn compute_level(total_chars: u64, active_days: u64) -> (u32, &'static str) {
    let score = total_chars / 500 + active_days * 3;
    match score {
        0..=9 => (1, "初遇桐家"),
        10..=29 => (2, "渐入佳境"),
        30..=79 => (3, "行云流水"),
        80..=199 => (4, "妙笔生花"),
        200..=499 => (5, "飞指如电"),
        _ => (6, "疾风手"),
    }
}

fn compute_avg_cpm(chars: u64, active_minutes: u32, peak_cpm: u32) -> u32 {
    if chars == 0 {
        return 0;
    }
    if active_minutes > 0 {
        ((chars as f64 / active_minutes as f64).round() as u32).clamp(1, 260)
    } else if peak_cpm > 0 {
        ((peak_cpm as f64 * 0.72).round() as u32).max(1)
    } else {
        0
    }
}

fn estimate_saved_minutes(voice_chars: u64) -> u32 {
    if voice_chars == 0 {
        return 0;
    }
    // 假设打字约 55 字/分，语音约 160 字/分，每 100 字语音约省 1.2 分钟
    ((voice_chars as f64) * 1.2 / 100.0).ceil() as u32
}

fn ratio_pct(part: u64, total: u64) -> f64 {
    if total == 0 || part == 0 {
        return 0.0;
    }
    (((part as f64 / total as f64) * 1000.0).round() / 10.0).min(100.0)
}

fn backfill_from_local_usage(disk: &mut TypingStatsDisk, raw: &str) -> usize {
    let off = local_tz_offset_secs();
    let mut rows = 0usize;
    let mut minute_counts: BTreeMap<(String, u64), u64> = BTreeMap::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 6 {
            continue;
        }
        let Ok(ts) = cols[0].trim().parse::<u64>() else {
            continue;
        };
        let committed = cols[2];
        let char_count = count_effective_chars(committed);
        if char_count == 0 {
            continue;
        }
        let cand_idx = cols[5].trim().parse::<usize>().unwrap_or(1);
        let is_top1 = cand_idx == 0;
        let (y, m, d, hour) = unix_to_local_ymdh(ts, off);
        let date = format!("{y:04}-{m:02}-{d:02}");

        disk.total_chars = disk.total_chars.saturating_add(char_count);
        disk.total_commits = disk.total_commits.saturating_add(1);
        if is_top1 {
            disk.top1_commits = disk.top1_commits.saturating_add(1);
        }
        let day = disk.daily.entry(date.clone()).or_default();
        day.ensure_hours();
        day.chars = day.chars.saturating_add(char_count);
        day.keyboard_chars = day.keyboard_chars.saturating_add(char_count);
        day.commits = day.commits.saturating_add(1);
        day.hourly_keyboard[(hour as usize).min(23)] += char_count;
        if is_top1 {
            day.top1 = day.top1.saturating_add(1);
        }
        *minute_counts.entry((date, ts / 60)).or_insert(0) += char_count;
        rows += 1;
    }
    apply_minute_metrics(disk, &minute_counts);
    trim_old_days(&mut disk.daily);
    rows
}

fn enrich_hours_and_cpm_from_usage(disk: &mut TypingStatsDisk, raw: &str) {
    let off = local_tz_offset_secs();
    let mut minute_counts: BTreeMap<(String, u64), u64> = BTreeMap::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 6 {
            continue;
        }
        let Ok(ts) = cols[0].trim().parse::<u64>() else {
            continue;
        };
        let char_count = count_effective_chars(cols[2]);
        if char_count == 0 {
            continue;
        }
        let (y, m, d, hour) = unix_to_local_ymdh(ts, off);
        let date = format!("{y:04}-{m:02}-{d:02}");
        if let Some(day) = disk.daily.get_mut(&date) {
            day.ensure_hours();
            day.hourly_keyboard[(hour as usize).min(23)] += char_count;
        }
        *minute_counts.entry((date, ts / 60)).or_insert(0) += char_count;
    }
    apply_minute_metrics(disk, &minute_counts);
}

fn apply_minute_metrics(
    disk: &mut TypingStatsDisk,
    minute_counts: &BTreeMap<(String, u64), u64>,
) {
    let mut day_mins: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    for ((date, _min), &chars) in minute_counts {
        let e = day_mins.entry(date.clone()).or_insert((0, 0));
        e.0 = e.0.saturating_add(1);
        let cpm = (chars as u32).min(280);
        if cpm > e.1 {
            e.1 = cpm;
        }
    }
    for (date, (mins, peak)) in day_mins {
        if let Some(day) = disk.daily.get_mut(&date) {
            if day.active_minutes == 0 {
                day.active_minutes = mins;
            }
            if peak > day.peak_cpm {
                day.peak_cpm = peak;
            }
            if peak > disk.peak_cpm {
                disk.peak_cpm = peak;
            }
        }
    }
}

fn trim_old_days(daily: &mut BTreeMap<String, DailyTypingStat>) {
    while daily.len() > MAX_DAILY_KEEP {
        if let Some(first_key) = daily.keys().next().cloned() {
            daily.remove(&first_key);
        } else {
            break;
        }
    }
}

fn persist_disk(path: &Path, disk: &TypingStatsDisk) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(disk) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &json).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        } else {
            let _ = std::fs::write(path, &json);
        }
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn local_tz_offset_secs() -> i64 {
    #[repr(C)]
    struct SystemTimeWin {
        w_year: u16,
        w_month: u16,
        w_day_of_week: u16,
        w_day: u16,
        w_hour: u16,
        w_minute: u16,
        w_second: u16,
        w_milliseconds: u16,
    }
    #[repr(C)]
    struct TimeZoneInfoWin {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: SystemTimeWin,
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: SystemTimeWin,
        daylight_bias: i32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTimeZoneInformation(lp_time_zone_information: *mut TimeZoneInfoWin) -> u32;
    }
    unsafe {
        let mut tzi: TimeZoneInfoWin = std::mem::zeroed();
        let mode = GetTimeZoneInformation(&mut tzi);
        let mut bias_min = tzi.bias as i64;
        if mode == 2 {
            bias_min += tzi.daylight_bias as i64;
        } else if mode == 1 {
            bias_min += tzi.standard_bias as i64;
        }
        -bias_min * 60
    }
}

fn unix_to_local_ymdh(unix_secs: u64, offset_secs: i64) -> (i32, u32, u32, u32) {
    let local_secs = unix_secs as i64 + offset_secs;
    let sec_of_day = local_secs.rem_euclid(86_400) as u32;
    let hour = sec_of_day / 3600;
    let z = local_secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mut y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    (y as i32, m as u32, d as u32, hour)
}

pub(crate) fn local_today_key() -> String {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    date_key_offset(now_secs, local_tz_offset_secs(), 0)
}

fn date_key_offset(now_secs: u64, offset_secs: i64, days_ago: u64) -> String {
    let ts = now_secs.saturating_sub(days_ago * 86_400);
    let (y, m, d, _) = unix_to_local_ymdh(ts, offset_secs);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unix_to_local_ymd_and_backfill() {
        assert_eq!(unix_to_local_ymdh(1796774400, 28_800), (2026, 12, 9, 8));

        let sample = "1796827542\thy\t还有\tctx\t0\t0\n\
                      1796827545\tfangdao\t放到\tctx\t0\t1\n\
                      1796827546\tzuihm\t最后面\tctx\t0\t0\n";
        let mut disk = TypingStatsDisk {
            version: 2,
            ..Default::default()
        };
        let rows = backfill_from_local_usage(&mut disk, sample);
        assert_eq!(rows, 3);
        assert_eq!(disk.total_chars, 7);
        assert_eq!(disk.total_commits, 3);
        assert_eq!(disk.top1_commits, 2);
        assert_eq!(disk.daily.len(), 1);
        let day = disk.daily.values().next().unwrap();
        assert_eq!(day.keyboard_chars, 7);
        assert!(day.active_minutes >= 1);
        assert_eq!(day.peak_cpm, 7);
    }

    #[test]
    fn test_symbol_detection_and_achievements() {
        assert!(is_mostly_symbol_or_emoji("🎉✨"));
        assert!(is_mostly_symbol_or_emoji("(｡･ω･｡)"));
        assert!(!is_mostly_symbol_or_emoji("桐家输入法"));
        let ach = build_achievements(12_000, 35.0, 600, 140, 90.0, 250_000);
        assert_eq!(ach.iter().filter(|a| a.unlocked).count(), 3);
        assert_eq!(ach[3].progress_pct, 25);
    }
}
