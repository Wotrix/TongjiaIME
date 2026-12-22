use smallvec::SmallVec;
use tj_core::{Candidate, CandidateSource, EdgeKind, PathEvidence, PathStep, WordFlags};

/// V 模式（对标微信输入法）：支持日期/时间格式化（v2026.12.6、v14:30）、单位换算（v37.5c、v10km、v50kg、v16gb）、
/// 进制互转（v0xff、v0b1010）、四则运算计算器（v12*3）与人民币大写（v123.45）
pub fn eval_v_mode(expr: &str, raw_len: usize) -> Vec<Candidate> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Some(date_cands) = eval_v_date(trimmed, raw_len) {
        return date_cands;
    }
    if let Some(time_cands) = eval_v_time(trimmed, raw_len) {
        return time_cands;
    }
    if let Some(radix_cands) = eval_v_radix(trimmed, raw_len) {
        return radix_cands;
    }
    if let Some(unit_cands) = eval_v_unit(trimmed, raw_len) {
        return unit_cands;
    }
    let Some(val) = eval_arithmetic(trimmed) else {
        return Vec::new();
    };
    if !val.is_finite() {
        return Vec::new();
    }

        let mut out = Vec::new();
    let formatted = format_number(val);
    out.push(make_v_cand(
        formatted.clone(),
        raw_len,
        Some("计算结果".into()),
    ));
    if trimmed.contains(['+', '-', '*', '/']) {
        out.push(make_v_cand(
            format!("{trimmed}={formatted}"),
            raw_len,
            Some("完整算式".into()),
        ));
    }
    if val >= 0.0 && val < 1_000_000_000_000.0 {
        let rmb = to_rmb_uppercase(val);
        if !rmb.is_empty() {
            out.push(make_v_cand(rmb, raw_len, Some("人民币大写".into())));
        }
    }
    // 版本号形态（如 v1.0 / v2.3）：保留原样文本便于开发输入版本号
    if trimmed.contains('.')
        && !trimmed.contains(['+', '-', '*', '/', '(', ')'])
        && trimmed.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        out.push(make_v_cand(format!("v{trimmed}"), raw_len, Some("原样版本号".into())));
    }
    // 纯十进制整数（非算式且 0 <= n <= u32::MAX）：顺手附十六进制与二进制供开发速查
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(iv) = trimmed.parse::<u32>() {
            out.push(make_v_cand(format!("0x{iv:X}"), raw_len, Some("十六进制".into())));
            if iv <= 0xFFFF {
                out.push(make_v_cand(format!("0b{iv:b}"), raw_len, Some("二进制".into())));
            }
        }
    }
    out
}

fn make_v_cand(text: String, raw_len: usize, comment: Option<String>) -> Candidate {
    let mut steps = SmallVec::new();
    steps.push(PathStep {
        start: 0,
        end: raw_len as u16,
        pinyin: String::new(),
        word: text.clone(),
        kind: EdgeKind::Literal,
        freq: 1,
    });
    Candidate {
        text,
        start: 0,
        end: raw_len as u16,
        steps,
        source: CandidateSource::Special,
        flags: WordFlags::COMMON,
        evidence: PathEvidence::default(),
        comment,
    }
}

fn format_number(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e15 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// 递归下降四则运算求值器（支持 + - * / () 与小数）
fn eval_arithmetic(input: &str) -> Option<f64> {
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let val = parse_expr(bytes, &mut pos)?;
    skip_ws(bytes, &mut pos);
    if pos == bytes.len() {
        Some(val)
    } else {
        None
    }
}

fn skip_ws(b: &[u8], pos: &mut usize) {
    while *pos < b.len() && b[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
}

fn parse_expr(b: &[u8], pos: &mut usize) -> Option<f64> {
    let mut lhs = parse_term(b, pos)?;
    loop {
        skip_ws(b, pos);
        if *pos >= b.len() {
            break;
        }
        match b[*pos] {
            b'+' => {
                *pos += 1;
                lhs += parse_term(b, pos)?;
            }
            b'-' => {
                *pos += 1;
                lhs -= parse_term(b, pos)?;
            }
            _ => break,
        }
    }
    Some(lhs)
}

fn parse_term(b: &[u8], pos: &mut usize) -> Option<f64> {
    let mut lhs = parse_factor(b, pos)?;
    loop {
        skip_ws(b, pos);
        if *pos >= b.len() {
            break;
        }
        match b[*pos] {
            b'*' => {
                *pos += 1;
                lhs *= parse_factor(b, pos)?;
            }
            b'/' => {
                *pos += 1;
                let rhs = parse_factor(b, pos)?;
                if rhs.abs() < 1e-12 {
                    return None;
                }
                lhs /= rhs;
            }
            _ => break,
        }
    }
    Some(lhs)
}

fn parse_factor(b: &[u8], pos: &mut usize) -> Option<f64> {
    skip_ws(b, pos);
    if *pos >= b.len() {
        return None;
    }
    if b[*pos] == b'(' {
        *pos += 1;
        let v = parse_expr(b, pos)?;
        skip_ws(b, pos);
        if *pos < b.len() && b[*pos] == b')' {
            *pos += 1;
            return Some(v);
        }
        return None;
    }
    if b[*pos] == b'-' {
        *pos += 1;
        return Some(-parse_factor(b, pos)?);
    }
    let start = *pos;
    let mut has_dot = false;
    while *pos < b.len() {
        let ch = b[*pos];
        if ch.is_ascii_digit() {
            *pos += 1;
        } else if ch == b'.' && !has_dot {
            has_dot = true;
            *pos += 1;
        } else {
            break;
        }
    }
    if *pos == start {
        return None;
    }
    std::str::from_utf8(&b[start..*pos]).ok()?.parse::<f64>().ok()
}

fn to_rmb_uppercase(val: f64) -> String {
    const DIGITS: &[&str] = &["零", "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖"];
    const UNITS: &[&str] = &["", "拾", "佰", "仟"];
    const BIG: &[&str] = &["", "万", "亿"];

    let total_fen = (val * 100.0).round() as u64;
    let yuan = total_fen / 100;
    let jiao = ((total_fen / 10) % 10) as usize;
    let fen = (total_fen % 10) as usize;

    let mut out = String::new();
    if yuan == 0 {
        if jiao == 0 && fen == 0 {
            return "零元整".into();
        }
    } else {
        let mut groups = Vec::new();
        let mut rem = yuan;
        while rem > 0 {
            groups.push((rem % 10000) as usize);
            rem /= 10000;
        }
        let mut need_zero = false;
        for (g_idx, &g) in groups.iter().enumerate().rev() {
            if g == 0 {
                need_zero = true;
                continue;
            }
            if need_zero && !out.is_empty() {
                out.push_str("零");
            }
            need_zero = false;
            let d = [g / 1000, (g / 100) % 10, (g / 10) % 10, g % 10];
            let mut zero_pending = false;
            for i in 0..4 {
                if d[i] == 0 {
                    if !out.is_empty() {
                        zero_pending = true;
                    }
                } else {
                    if zero_pending {
                        out.push_str("零");
                        zero_pending = false;
                    }
                    out.push_str(DIGITS[d[i]]);
                    out.push_str(UNITS[3 - i]);
                }
            }
            out.push_str(BIG[g_idx]);
        }
        out.push_str("元");
    }

    if jiao == 0 && fen == 0 {
        out.push_str("整");
    } else {
        if jiao > 0 {
            out.push_str(DIGITS[jiao]);
            out.push_str("角");
        } else if yuan > 0 {
            out.push_str("零");
        }
        if fen > 0 {
            out.push_str(DIGITS[fen]);
            out.push_str("分");
        }
    }
    out
}

#[repr(C)]
#[derive(Default)]
struct WinSystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[cfg(windows)]
extern "system" {
    fn GetLocalTime(lp_system_time: *mut WinSystemTime);
}

fn current_local_time() -> Option<WinSystemTime> {
    #[cfg(windows)]
    unsafe {
        let mut st = WinSystemTime::default();
        GetLocalTime(&mut st);
        if st.year >= 2000 && (1..=12).contains(&st.month) && (1..=31).contains(&st.day) {
            return Some(st);
        }
        None
    }
    #[cfg(not(windows))]
    {
        // 纯 Rust 跨平台公历计算（零外部依赖，兼容 Android / iOS / Linux / macOS；默认按 UTC+8 北京时间）
        use std::time::{SystemTime, UNIX_EPOCH};
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() as i64 + 8 * 3600;
        let days = secs.div_euclid(86400);
        let sod = secs.rem_euclid(86400);
        let hour = (sod / 3600) as u16;
        let minute = ((sod % 3600) / 60) as u16;
        let second = (sod % 60) as u16;
        // Howard Hinnant 算法：Unix 天数转公历年/月/日
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let mut year = (yoe as i64) + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u16;
        let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u16;
        if month <= 2 {
            year += 1;
        }
        let day_of_week = ((days + 4).rem_euclid(7)) as u16; // 1970-01-01 为星期四(4)
        Some(WinSystemTime {
            year: year as u16,
            month,
            day_of_week,
            day,
            hour,
            minute,
            second,
            milliseconds: 0,
        })
    }
}

/// 图标动作候选标记前缀（不侵入 tj-core 数据结构，供桌面端渲染矢量线框图标并展开二级菜单/内置面板）
pub const ACTION_COMMENT_PREFIX: &str = "\x01ACTION:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickAction {
    Date(i32),
    Time,
    Weekday,
    PanelSymbols,
    PanelEmoji,
    PanelKaomoji,
    PanelClipboard,
    PanelSnippets,
}

impl QuickAction {
    pub fn to_comment_tag(self) -> String {
        match self {
            QuickAction::Date(off) => format!("{ACTION_COMMENT_PREFIX}date:{off}"),
            QuickAction::Time => format!("{ACTION_COMMENT_PREFIX}time"),
            QuickAction::Weekday => format!("{ACTION_COMMENT_PREFIX}weekday"),
            QuickAction::PanelSymbols => format!("{ACTION_COMMENT_PREFIX}panel:symbols"),
            QuickAction::PanelEmoji => format!("{ACTION_COMMENT_PREFIX}panel:emoji"),
            QuickAction::PanelKaomoji => format!("{ACTION_COMMENT_PREFIX}panel:kaomoji"),
            QuickAction::PanelClipboard => format!("{ACTION_COMMENT_PREFIX}panel:clipboard"),
            QuickAction::PanelSnippets => format!("{ACTION_COMMENT_PREFIX}panel:snippets"),
        }
    }
}

pub fn parse_action_tag(comment: Option<&str>) -> Option<QuickAction> {
    let raw = comment?.strip_prefix(ACTION_COMMENT_PREFIX)?;
    if let Some(off_s) = raw.strip_prefix("date:") {
        let off: i32 = off_s.parse().ok()?;
        return Some(QuickAction::Date(off));
    }
    match raw {
        "time" => Some(QuickAction::Time),
        "weekday" => Some(QuickAction::Weekday),
        "panel:symbols" => Some(QuickAction::PanelSymbols),
        "panel:emoji" => Some(QuickAction::PanelEmoji),
        "panel:kaomoji" => Some(QuickAction::PanelKaomoji),
        "panel:clipboard" => Some(QuickAction::PanelClipboard),
        "panel:snippets" => Some(QuickAction::PanelSnippets),
        _ => None,
    }
}

/// 日期 / 时间 / 星期（含相对日期）图标入口候选：插入第 2 位，选中后原地展开竖向多格式菜单
pub fn eval_datetime_shortcuts(clean: &str, raw_len: usize) -> Vec<Candidate> {
    let entry: Option<(&'static str, QuickAction)> = match clean {
        "rq" | "riqi" | "date" => Some(("日期", QuickAction::Date(0))),
        "jintian" => Some(("今天日期", QuickAction::Date(0))),
        "mingtian" => Some(("明天日期", QuickAction::Date(1))),
        "zuotian" => Some(("昨天日期", QuickAction::Date(-1))),
        "houtian" => Some(("后天日期", QuickAction::Date(2))),
        "qiantian" => Some(("前天日期", QuickAction::Date(-2))),
        "sj" | "sjian" | "shijian" | "time" => Some(("时间", QuickAction::Time)),
        "xq" | "xingqi" | "zhouji" | "week" => Some(("星期", QuickAction::Weekday)),
        _ => None,
    };
    let Some((label, action)) = entry else {
        return Vec::new();
    };
    vec![make_v_cand(
        label.to_string(),
        raw_len,
        Some(action.to_comment_tag()),
    )]
}

/// 打字直达内置功能面板入口（fuhao/biaoqing/yanwenzi/jqb/cyy），插入第 2 位不抢词
pub fn eval_panel_shortcuts(clean: &str, raw_len: usize) -> Vec<Candidate> {
    let entry: Option<(&'static str, QuickAction)> = match clean {
        "fuhao" => Some(("符号", QuickAction::PanelSymbols)),
        "biaoqing" | "emoji" => Some(("表情", QuickAction::PanelEmoji)),
        "yanwenzi" => Some(("颜文字", QuickAction::PanelKaomoji)),
        "jqb" | "jianqieban" => Some(("剪贴板", QuickAction::PanelClipboard)),
        "cyy" | "changyongyu" => Some(("常用语", QuickAction::PanelSnippets)),
        _ => None,
    };
    let Some((label, action)) = entry else {
        return Vec::new();
    };
    vec![make_v_cand(
        label.to_string(),
        raw_len,
        Some(action.to_comment_tag()),
    )]
}

fn format_zh_date(y: i32, m: u32, d: u32) -> String {
    let zh_year: String = format!("{y:04}")
        .chars()
        .map(|c| match c {
            '0' => '〇',
            '1' => '一',
            '2' => '二',
            '3' => '三',
            '4' => '四',
            '5' => '五',
            '6' => '六',
            '7' => '七',
            '8' => '八',
            '9' => '九',
            _ => c,
        })
        .collect();
    let zh_num = |n: u32| -> String {
        const D: [&str; 10] = ["", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
        match n {
            1..=9 => D[n as usize].to_string(),
            10 => "十".to_string(),
            11..=19 => format!("十{}", D[(n - 10) as usize]),
            20 => "二十".to_string(),
            21..=29 => format!("二十{}", D[(n - 20) as usize]),
            30 => "三十".to_string(),
            31 => "三十一".to_string(),
            _ => n.to_string(),
        }
    };
    format!("{zh_year}年{}月{}日", zh_num(m), zh_num(d))
}

/// 生成日期二级竖向菜单（7 种格式，含离线农历干支生肖，对标微信输入法）
pub fn build_date_menu_items(day_offset: i32) -> Vec<String> {
    let Some(st) = current_local_time() else {
        return Vec::new();
    };
    let (y, m, d, _) = crate::lunar::add_days(st.year as i32, st.month as u32, st.day as u32, day_offset);
    let mut items = vec![
        format!("{y}年{m}月{d}日"),
        format!("{y:04}-{m:02}-{d:02}"),
        format!("{y:04}/{m:02}/{d:02}"),
        format!("{y:04}.{m:02}.{d:02}"),
        format!("{y:04}{m:02}{d:02}"),
        format_zh_date(y, m, d),
    ];
    if let Some(lunar) = crate::lunar::solar_to_lunar_display(y, m, d) {
        items.push(lunar);
    }
    items
}

/// 生成时间二级竖向菜单（5 种格式，含精确到秒与时间戳，对标微信输入法）
pub fn build_time_menu_items() -> Vec<String> {
    let Some(st) = current_local_time() else {
        return Vec::new();
    };
    vec![
        format!(
            "{}年{}月{}日{:02}:{:02}:{:02}",
            st.year, st.month, st.day, st.hour, st.minute, st.second
        ),
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.year, st.month, st.day, st.hour, st.minute, st.second
        ),
        format!(
            "{:04}{:02}{:02}{:02}{:02}{:02}",
            st.year, st.month, st.day, st.hour, st.minute, st.second
        ),
        format!("{:02}:{:02}:{:02}", st.hour, st.minute, st.second),
        format!("{:02}:{:02}", st.hour, st.minute),
    ]
}

/// 生成星期二级竖向菜单（中英文 5 种格式）
pub fn build_weekday_menu_items() -> Vec<String> {
    let Some(st) = current_local_time() else {
        return Vec::new();
    };
    const ZH_FULL: [&str; 7] = ["星期日", "星期一", "星期二", "星期三", "星期四", "星期五", "星期六"];
    const ZH_SHORT: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
    const EN_FULL: [&str; 7] = [
        "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday",
    ];
    const EN_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let idx = (st.day_of_week as usize) % 7;
    vec![
        ZH_FULL[idx].to_string(),
        ZH_SHORT[idx].to_string(),
        EN_FULL[idx].to_string(),
        EN_SHORT[idx].to_string(),
        format!("{}年{}月{}日 {}", st.year, st.month, st.day, ZH_FULL[idx]),
    ]
}

/// 根据快捷动作生成竖向二级菜单条目（返回 None 表示该动作应直接打开内置面板）
pub fn build_quick_menu(action: QuickAction) -> Option<Vec<String>> {
    match action {
        QuickAction::Date(off) => Some(build_date_menu_items(off)),
        QuickAction::Time => Some(build_time_menu_items()),
        QuickAction::Weekday => Some(build_weekday_menu_items()),
        _ => None,
    }
}

/// 展开自定义短语中的动态时间变量（`$date` / `$time` / `$datetime` / `$weekday`）
pub fn expand_macro_vars(template: &str) -> String {
    if !template.contains('$') {
        return template.to_string();
    }
    let Some(st) = current_local_time() else {
        return template.to_string();
    };
    const WEEKDAYS: [&str; 7] = [
        "星期日", "星期一", "星期二", "星期三", "星期四", "星期五", "星期六",
    ];
    let wd = WEEKDAYS[(st.day_of_week as usize) % 7];
    let date_str = format!("{:04}-{:02}-{:02}", st.year, st.month, st.day);
    let time_str = format!("{:02}:{:02}", st.hour, st.minute);
    let dt_str = format!("{} {}", date_str, time_str);
    template
        .replace("$datetime", &dt_str)
        .replace("$date", &date_str)
        .replace("$time", &time_str)
        .replace("$weekday", wd)
}

fn eval_v_date(s: &str, raw_len: usize) -> Option<Vec<Candidate>> {
    let sep = if s.contains('.') {
        '.'
    } else if s.contains('-') {
        '-'
    } else if s.contains('/') {
        '/'
    } else {
        return None;
    };
    let parts: Vec<&str> = s.split(sep).collect();
    if parts.len() != 3 || parts[0].len() != 4 {
        return None;
    }
    let y: u32 = parts[0].parse().ok()?;
    let m: u32 = parts[1].parse().ok()?;
    let d: u32 = parts[2].parse().ok()?;
    if !(1900..=2100).contains(&y) || !(1..=12).contains(&m) || d == 0 {
        return None;
    }
    let is_leap = (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0);
    let max_day = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap {
                29
            } else {
                28
            }
        }
        _ => return None,
    };
    if d > max_day {
        return None;
    }
    let zh_year: String = parts[0]
        .chars()
        .map(|c| match c {
            '0' => '〇',
            '1' => '一',
            '2' => '二',
            '3' => '三',
            '4' => '四',
            '5' => '五',
            '6' => '六',
            '7' => '七',
            '8' => '八',
            '9' => '九',
            _ => c,
        })
        .collect();
    let zh_num = |n: u32| -> String {
        const D: [&str; 10] = ["", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
        match n {
            1..=9 => D[n as usize].to_string(),
            10 => "十".to_string(),
            11..=19 => format!("十{}", D[(n - 10) as usize]),
            20 => "二十".to_string(),
            21..=29 => format!("二十{}", D[(n - 20) as usize]),
            30 => "三十".to_string(),
            31 => "三十一".to_string(),
            _ => n.to_string(),
        }
    };
    Some(vec![
        make_v_cand(format!("{y}年{m}月{d}日"), raw_len, Some("日期".into())),
        make_v_cand(
            format!("{zh_year}年{}月{}日", zh_num(m), zh_num(d)),
            raw_len,
            Some("中文日期".into()),
        ),
        make_v_cand(format!("{y:04}-{m:02}-{d:02}"), raw_len, Some("日期".into())),
        make_v_cand(format!("{y:04}/{m:02}/{d:02}"), raw_len, Some("日期".into())),
    ])
}

fn eval_v_time(s: &str, raw_len: usize) -> Option<Vec<Candidate>> {
    let (hs, ms) = s.split_once(':')?;
    if hs.is_empty() || ms.is_empty() || ms.contains(':') {
        return None;
    }
    let h: u32 = hs.parse().ok()?;
    let m: u32 = ms.parse().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    let (period, h12) = match h {
        0 => ("凌晨", 12),
        1..=5 => ("凌晨", h),
        6..=11 => ("上午", h),
        12 => ("中午", 12),
        13..=17 => ("下午", h - 12),
        _ => ("晚上", h - 12),
    };
    let spoken = if m == 0 {
        format!("{period}{h12}点整")
    } else {
        format!("{period}{h12}点{m}分")
    };
    Some(vec![
        make_v_cand(format!("{h}时{m:02}分"), raw_len, Some("时间".into())),
        make_v_cand(format!("{h:02}:{m:02}"), raw_len, Some("时间".into())),
        make_v_cand(spoken, raw_len, Some("口语时间".into())),
    ])
}

/// 进制互转（v0xff / v0b11111111 / v0o377）
fn eval_v_radix(s: &str, raw_len: usize) -> Option<Vec<Candidate>> {
    let lower = s.to_ascii_lowercase();
    let (radix, digits) = if let Some(rest) = lower.strip_prefix("0x") {
        (16u32, rest)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (2u32, rest)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (8u32, rest)
    } else {
        return None;
    };
    if digits.is_empty() {
        return None;
    }
    let val = u64::from_str_radix(digits, radix).ok()?;
    let mut out = vec![make_v_cand(val.to_string(), raw_len, Some("十进制".into()))];
    if radix != 16 {
        out.push(make_v_cand(format!("0x{val:X}"), raw_len, Some("十六进制".into())));
    }
    if radix != 2 && val <= 0xFFFF_FFFF {
        out.push(make_v_cand(format!("0b{val:b}"), raw_len, Some("二进制".into())));
    }
    if radix != 8 {
        out.push(make_v_cand(format!("0o{val:o}"), raw_len, Some("八进制".into())));
    }
    Some(out)
}

fn fmt_unit_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 && v.abs() < 1e12 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// 常用物理与存储单位离线换算（温度 / 长度 / 重量 / 存储容量）
fn eval_v_unit(s: &str, raw_len: usize) -> Option<Vec<Candidate>> {
    let split_idx = s.find(|c: char| c.is_ascii_alphabetic())?;
    if split_idx == 0 {
        return None;
    }
    let num_part = &s[..split_idx];
    let unit = s[split_idx..].to_ascii_lowercase();
    let val: f64 = num_part.parse().ok()?;
    if !val.is_finite() {
        return None;
    }

    let items: Vec<(String, &'static str)> = match unit.as_str() {
        "c" => {
            let f = val * 9.0 / 5.0 + 32.0;
            let k = val + 273.15;
            vec![
                (format!("{}°F", fmt_unit_num(f)), "华氏度"),
                (format!("{}°C = {}°F", fmt_unit_num(val), fmt_unit_num(f)), "温度换算"),
                (format!("{}K", fmt_unit_num(k)), "开尔文"),
            ]
        }
        "f" => {
            let c = (val - 32.0) * 5.0 / 9.0;
            vec![
                (format!("{}°C", fmt_unit_num(c)), "摄氏度"),
                (format!("{}°F = {}°C", fmt_unit_num(val), fmt_unit_num(c)), "温度换算"),
            ]
        }
        "km" => vec![
            (format!("{}m", fmt_unit_num(val * 1000.0)), "米"),
            (format!("{}mi", fmt_unit_num(val * 0.621371)), "英里"),
            (format!("{}里", fmt_unit_num(val * 2.0)), "市里"),
        ],
        "m" => vec![
            (format!("{}cm", fmt_unit_num(val * 100.0)), "厘米"),
            (format!("{}ft", fmt_unit_num(val * 3.28084)), "英尺"),
            (format!("{}km", fmt_unit_num(val / 1000.0)), "千米"),
        ],
        "cm" => {
            let total_in = val / 2.54;
            let feet = (total_in / 12.0).floor() as i64;
            let rem_in = (total_in - (feet as f64) * 12.0).round() as i64;
            vec![
                (format!("{}m", fmt_unit_num(val / 100.0)), "米"),
                (format!("{feet}'{rem_in}\""), "英尺英寸"),
                (format!("{}in", fmt_unit_num(total_in)), "英寸"),
            ]
        }
        "mm" => vec![
            (format!("{}cm", fmt_unit_num(val / 10.0)), "厘米"),
            (format!("{}in", fmt_unit_num(val / 25.4)), "英寸"),
        ],
        "mi" => vec![(format!("{}km", fmt_unit_num(val * 1.60934)), "千米")],
        "in" => vec![
            (format!("{}cm", fmt_unit_num(val * 2.54)), "厘米"),
            (format!("{}mm", fmt_unit_num(val * 25.4)), "毫米"),
        ],
        "ft" => vec![
            (format!("{}m", fmt_unit_num(val * 0.3048)), "米"),
            (format!("{}cm", fmt_unit_num(val * 30.48)), "厘米"),
        ],
        "kg" => vec![
            (format!("{}斤", fmt_unit_num(val * 2.0)), "市斤"),
            (format!("{}lb", fmt_unit_num(val * 2.20462)), "磅"),
            (format!("{}g", fmt_unit_num(val * 1000.0)), "克"),
        ],
        "g" => vec![
            (format!("{}kg", fmt_unit_num(val / 1000.0)), "千克"),
            (format!("{}oz", fmt_unit_num(val / 28.3495)), "盎司"),
        ],
        "lb" => vec![
            (format!("{}kg", fmt_unit_num(val * 0.453592)), "千克"),
            (format!("{}斤", fmt_unit_num(val * 0.907185)), "市斤"),
        ],
        "oz" => vec![(format!("{}g", fmt_unit_num(val * 28.3495)), "克")],
        "jin" => vec![
            (format!("{}kg", fmt_unit_num(val * 0.5)), "千克"),
            (format!("{}g", fmt_unit_num(val * 500.0)), "克"),
        ],
        "tb" => vec![(format!("{}GB", fmt_unit_num(val * 1024.0)), "存储")],
        "gb" => vec![
            (format!("{}MB", fmt_unit_num(val * 1024.0)), "存储"),
            (format!("{}TB", fmt_unit_num(val / 1024.0)), "存储"),
        ],
        "mb" => vec![
            (format!("{}GB", fmt_unit_num(val / 1024.0)), "存储"),
            (format!("{}KB", fmt_unit_num(val * 1024.0)), "存储"),
        ],
        "kb" => vec![
            (format!("{}MB", fmt_unit_num(val / 1024.0)), "存储"),
            (format!("{}B", fmt_unit_num(val * 1024.0)), "存储"),
        ],
        _ => return None,
    };

    Some(
        items
            .into_iter()
            .map(|(text, tag)| make_v_cand(text, raw_len, Some(tag.into())))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_v_mode_calc_and_rmb() {
        let cands = eval_v_mode("12*3", 5);
        assert_eq!(cands[0].text, "36");
        assert_eq!(cands[1].text, "12*3=36");
        assert_eq!(cands[2].text, "叁拾陆元整");
    }

    #[test]
    fn test_v_mode_date_and_time() {
        let d = eval_v_mode("2026.12.6", 10);
        assert_eq!(d[0].text, "2026年12月6日");
        assert_eq!(d[1].text, "二〇二六年十二月六日");
        assert_eq!(d[2].text, "2026-12-06");

        let t = eval_v_mode("14:30", 6);
        assert_eq!(t[0].text, "14时30分");
        assert_eq!(t[1].text, "14:30");
        assert_eq!(t[2].text, "下午2点30分");
    }

    #[test]
    fn test_v_mode_units_and_radix() {
        let hex = eval_v_mode("0xff", 5);
        assert_eq!(hex[0].text, "255");
        assert!(hex.iter().any(|c| c.text == "0b11111111"));

        let dec = eval_v_mode("255", 4);
        assert_eq!(dec[0].text, "255");
        assert!(dec.iter().any(|c| c.text == "0xFF"));

        let temp = eval_v_mode("37.5c", 6);
        assert_eq!(temp[0].text, "99.5°F");

        let wt = eval_v_mode("50kg", 5);
        assert_eq!(wt[0].text, "100斤");

        let mem = eval_v_mode("16gb", 5);
        assert_eq!(mem[0].text, "16384MB");
    }

    #[test]
    fn test_datetime_shortcuts() {
        let rq = eval_datetime_shortcuts("rq", 2);
        assert_eq!(rq.len(), 1);
        assert_eq!(parse_action_tag(rq[0].comment.as_deref()), Some(QuickAction::Date(0)));
        let date_menu = build_date_menu_items(0);
        assert_eq!(date_menu.len(), 7);
        assert!(date_menu[0].contains('年') && date_menu[0].contains('日'));
        assert_eq!(date_menu[1].len(), 10);
        assert_eq!(date_menu[4].len(), 8);
        assert!(date_menu[6].contains('[') && date_menu[6].contains("]年"));

        let mt = eval_datetime_shortcuts("mingtian", 8);
        assert_eq!(parse_action_tag(mt[0].comment.as_deref()), Some(QuickAction::Date(1)));

        let sj = eval_datetime_shortcuts("sj", 2);
        assert_eq!(parse_action_tag(sj[0].comment.as_deref()), Some(QuickAction::Time));
        let time_menu = build_time_menu_items();
        assert_eq!(time_menu.len(), 5);
        assert!(time_menu[3].contains(':'));

        let xq = eval_datetime_shortcuts("xq", 2);
        assert_eq!(parse_action_tag(xq[0].comment.as_deref()), Some(QuickAction::Weekday));
        let wd_menu = build_weekday_menu_items();
        assert_eq!(wd_menu.len(), 5);
        assert!(wd_menu[0].starts_with("星期"));

        let fh = eval_panel_shortcuts("fuhao", 5);
        assert_eq!(parse_action_tag(fh[0].comment.as_deref()), Some(QuickAction::PanelSymbols));
    }
}
