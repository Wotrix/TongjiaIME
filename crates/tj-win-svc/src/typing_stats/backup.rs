//! Portable snapshots and daily reports. Never serialize the live speed window.
use super::*;
use anyhow::{ensure, Result};

pub(crate) fn today() -> String {
    date_key_offset(now_unix_secs(), local_tz_offset_secs(), 0)
}

fn valid_date(s: &str) -> bool {
    if s.len() != 10
        || !s.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
    {
        return false;
    }
    let y: u32 = s[..4].parse().unwrap();
    let m: usize = s[5..7].parse().unwrap();
    let d: u8 = s[8..].parse().unwrap();
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    (1970..=9999).contains(&y)
        && (1..=12).contains(&m)
        && (1..=[
            0,
            31,
            28 + u8::from(leap),
            31,
            30,
            31,
            30,
            31,
            31,
            30,
            31,
            30,
            31,
        ][m])
            .contains(&d)
}

impl TypingStatsDisk {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 2 && self.daily.len() <= MAX_DAILY_KEEP,
            "统计格式不兼容"
        );
        let mut totals = [0u64; 6];
        for (date, day) in &self.daily {
            ensure!(
                valid_date(date) && day.hourly_keyboard.len() == 24 && day.hourly_voice.len() == 24,
                "无效的统计日期或时段"
            );
            ensure!(
                day.chars <= 1_000_000_000
                    && day.active_minutes <= 2880
                    && day.commits <= day.chars
                    && day.top1 <= day.commits
                    && [
                        day.keyboard_chars,
                        day.voice_chars,
                        day.clip_chars,
                        day.symbol_chars
                    ]
                    .iter()
                    .map(|&n| n as u128)
                    .sum::<u128>()
                        <= day.chars as u128
                    && day
                        .hourly_keyboard
                        .iter()
                        .chain(&day.hourly_voice)
                        .all(|&n| n <= day.chars)
                    && day.apps.values().map(|&n| n as u128).sum::<u128>() <= day.chars as u128,
                "无效的每日统计"
            );
            for (total, count) in totals.iter_mut().zip(Self::day_totals(day)) {
                *total += count;
            }
        }
        let all = self.totals();
        ensure!(
            self.total_chars <= 1_000_000_000_000_000
                && all.iter().zip(totals).all(|(&n, daily)| n >= daily),
            "统计汇总与明细不符"
        );
        let [chars, commits, top, voice, clip, symbols] =
            std::array::from_fn(|i| all[i] - totals[i]);
        ensure!(
            top <= commits
                && commits <= chars
                && voice as u128 + clip as u128 + symbols as u128 <= chars as u128,
            "历史累计数据不一致"
        );
        Ok(())
    }

    fn totals(&self) -> [u64; 6] {
        [
            self.total_chars,
            self.total_commits,
            self.top1_commits,
            self.voice_chars,
            self.clip_chars,
            self.symbol_chars,
        ]
    }

    fn day_totals(day: &DailyTypingStat) -> [u64; 6] {
        [
            day.chars,
            day.commits,
            day.top1,
            day.voice_chars,
            day.clip_chars,
            day.symbol_chars,
        ]
    }

    // Once a day ages out we no longer know which machine contributed each event.
    // Take a single older history, never independent maxima of unrelated channels.
    fn before(&self, cutoff: Option<&String>) -> [u64; 6] {
        let mut totals = self.totals();
        for (key, day) in &self.daily {
            if Some(key) >= cutoff {
                for (n, count) in totals.iter_mut().zip(Self::day_totals(day)) {
                    *n -= count;
                }
            }
        }
        totals
    }

    fn merge(&mut self, incoming: Self) {
        let mut days = self.daily.clone();
        for (key, other) in &incoming.daily {
            if days
                .get(key)
                .is_none_or(|d| (other.chars, other.commits) > (d.chars, d.commits))
            {
                days.insert(key.clone(), other.clone());
            }
        }
        trim_old_days(&mut days);
        let cutoff = days.keys().next();
        let mut totals = self.before(cutoff);
        let other = incoming.before(cutoff);
        if (other[0], other[1]) > (totals[0], totals[1]) {
            totals = other;
        }
        for day in days.values() {
            for (n, count) in totals.iter_mut().zip(Self::day_totals(day)) {
                *n += count;
            }
        }
        self.daily = days;
        [
            self.total_chars,
            self.total_commits,
            self.top1_commits,
            self.voice_chars,
            self.clip_chars,
            self.symbol_chars,
        ] = totals;
        self.peak_cpm = self.peak_cpm.max(incoming.peak_cpm);
    }

    pub(crate) fn report(&self, csv: bool) -> Result<Vec<u8>> {
        if csv {
            let mut out = String::from("\u{feff}日期,字数,键盘,语音,剪贴板,符号,上屏次数,首选次数,峰值字数每分钟,活跃分钟\r\n");
            for (date, d) in &self.daily {
                ensure!(valid_date(date), "无效日期");
                out.push_str(&format!(
                    "{date},{},{},{},{},{},{},{},{},{}\r\n",
                    d.effective_total(),
                    d.effective_keyboard(),
                    d.voice_chars,
                    d.clip_chars,
                    d.symbol_chars,
                    d.commits,
                    d.top1,
                    d.peak_cpm,
                    d.active_minutes
                ));
            }
            return Ok(out.into_bytes());
        }
        let daily: Vec<_> = self.daily.iter().map(|(date, d)| serde_json::json!({
            "date":date,"chars":d.effective_total(),"keyboard_chars":d.effective_keyboard(),
            "voice_chars":d.voice_chars,"clip_chars":d.clip_chars,"symbol_chars":d.symbol_chars,
            "commits":d.commits,"top1":d.top1,"peak_cpm":d.peak_cpm,"active_minutes":d.active_minutes
        })).collect();
        Ok(serde_json::to_vec_pretty(&serde_json::json!({
            "format":"tongjia_typing_report_v1","total_chars":self.total_chars,
            "total_commits":self.total_commits,"top1_commits":self.top1_commits,
            "peak_cpm":self.peak_cpm,"daily":daily
        }))?)
    }
}

impl TypingStatsStore {
    pub(crate) fn backup(&self) -> TypingStatsDisk {
        let mut disk = self.inner.lock().unwrap().disk.clone();
        disk.version = 2;
        disk
    }
    pub(crate) fn restore(&self, incoming: TypingStatsDisk, replace: bool) -> Result<()> {
        incoming.validate()?;
        let mut g = self.inner.lock().unwrap();
        let next = if replace {
            incoming
        } else {
            let mut disk = g.disk.clone();
            disk.version = 2;
            disk.validate()?;
            disk.merge(incoming);
            disk
        };
        next.validate()?;
        if let Some(path) = &self.path {
            crate::backup_file::write_atomic(path, &serde_json::to_vec(&next)?)?;
        }
        g.disk = next;
        if replace {
            g.recent_window.clear();
            g.last_minute_bucket = 0;
        }
        g.dirty = false;
        g.last_flush = Instant::now();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(date: &str, n: u64) -> TypingStatsDisk {
        let mut d = DailyTypingStat {
            chars: n,
            keyboard_chars: n,
            commits: 1,
            top1: 1,
            ..Default::default()
        };
        d.ensure_hours();
        d.hourly_keyboard[3] = n;
        d.apps.insert("private.exe".into(), n);
        TypingStatsDisk {
            version: 2,
            total_chars: n,
            total_commits: 1,
            top1_commits: 1,
            daily: [(date.to_string(), d)].into(),
            ..Default::default()
        }
    }
    #[test]
    fn backup_old_history_keeps_one_consistent_breakdown() {
        let store = TypingStatsStore::load(None);
        let mut first = sample("2026-01-01", 2);
        first.total_chars += 90;
        first.voice_chars += 90;
        let mut second = sample("2026-01-02", 3);
        second.total_chars += 95;
        second.clip_chars += 95;
        for _ in 0..2 {
            store.restore(first.clone(), false).unwrap();
            store.restore(second.clone(), false).unwrap();
        }
        let result = store.backup();
        assert_eq!(result.totals(), [100, 2, 2, 0, 95, 0]);
        let mut broken = result.clone();
        broken.daily.values_mut().next().unwrap().active_minutes = u32::MAX;
        assert!(store.restore(broken, true).is_err());
        assert_eq!(store.backup().totals(), result.totals());
    }

    #[test]
    fn backup_overlapping_days_are_idempotent() {
        let store = TypingStatsStore::load(None);
        for _ in 0..2 {
            for (date, n) in [("2026-02-01", 6), ("2026-02-02", 3), ("2026-02-01", 7)] {
                store.restore(sample(date, n), false).unwrap();
            }
        }
        let disk = store.backup();
        assert_eq!(
            (disk.total_chars, disk.total_commits, disk.top1_commits),
            (10, 2, 2)
        );
        assert_eq!(disk.daily["2026-02-01"].hourly_keyboard[3], 7);
        assert!(store.restore(sample("2026-02-29", 9), true).is_err());
        assert_eq!(store.backup().total_chars, 10);
        for csv in [true, false] {
            let report = String::from_utf8(disk.report(csv).unwrap()).unwrap();
            assert!(!report.contains("private.exe"));
            assert!(report.contains("2026-02-02"));
        }
        store.restore(sample("2024-02-29", 1), true).unwrap();
        assert_eq!(store.backup().total_chars, 1);
    }
}
