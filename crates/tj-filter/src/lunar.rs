//! 纯离线公历转农历（1900–2100 年），含天干地支、十二生肖与公历日期加减

/// 1900–2100 年农历压缩信息表（经典天文历法位编码，共 201 项）：
/// - bit 0..=3  : 闰月月份（0 表示当年无闰月，1..=12 表示闰几月）
/// - bit 4..=15 : 正月至腊月的大小月标志（bit 15 对应正月，bit 4 对应腊月；1=30天，0=29天）
/// - bit 16     : 闰月大小（1=30天，0=29天）
#[rustfmt::skip]
const LUNAR_INFO: [u32; 201] = [
    0x04bd8, 0x04ae0, 0x0a570, 0x054d5, 0x0d260, 0x0d950, 0x16554, 0x056a0, 0x09ad0, 0x055d2, // 1900..1909
    0x04ae0, 0x0a5b6, 0x0a4d0, 0x0d250, 0x1d255, 0x0b540, 0x0d6a0, 0x0ada2, 0x095b0, 0x14977, // 1910..1919
    0x04970, 0x0a4b0, 0x0b4b5, 0x06a50, 0x06d40, 0x1ab54, 0x02b60, 0x09570, 0x052f2, 0x04970, // 1920..1929
    0x06566, 0x0d4a0, 0x0ea50, 0x06e95, 0x05ad0, 0x02b60, 0x186e3, 0x092e0, 0x1c8d7, 0x0c950, // 1930..1939
    0x0d4a0, 0x1d8a6, 0x0b550, 0x056a0, 0x1a5b4, 0x025d0, 0x092d0, 0x0d2b2, 0x0a950, 0x0b557, // 1940..1949
    0x06ca0, 0x0b550, 0x15355, 0x04da0, 0x0a5b0, 0x14573, 0x052b0, 0x0a9a8, 0x0e950, 0x06aa0, // 1950..1959
    0x0aea6, 0x0ab50, 0x04b60, 0x0aae4, 0x0a570, 0x05260, 0x0f263, 0x0d950, 0x05b57, 0x056a0, // 1960..1969
    0x096d0, 0x04dd5, 0x04ad0, 0x0a4d0, 0x0d4d4, 0x0d250, 0x0d558, 0x0b540, 0x0b6a0, 0x195a6, // 1970..1979
    0x095b0, 0x049b0, 0x0a974, 0x0a4b0, 0x0b27a, 0x06a50, 0x06d40, 0x0af46, 0x0ab60, 0x09570, // 1980..1989
    0x04af5, 0x04970, 0x064b0, 0x074a3, 0x0ea50, 0x06b58, 0x055c0, 0x0ab60, 0x096d5, 0x092e0, // 1990..1999
    0x0c960, 0x0d954, 0x0d4a0, 0x0da50, 0x07552, 0x056a0, 0x0abb7, 0x025d0, 0x092d0, 0x0cab5, // 2000..2009
    0x0a950, 0x0b4a0, 0x0baa4, 0x0ad50, 0x055d9, 0x04ba0, 0x0a5b0, 0x15176, 0x052b0, 0x0a930, // 2010..2019
    0x07954, 0x06aa0, 0x0ad50, 0x05b52, 0x04b60, 0x0a6e6, 0x0a4e0, 0x0d260, 0x0ea65, 0x0d530, // 2020..2029
    0x05aa0, 0x076a3, 0x096d0, 0x04afb, 0x04ad0, 0x0a4d0, 0x1d0b6, 0x0d250, 0x0d520, 0x0dd45, // 2030..2039
    0x0b5a0, 0x056d0, 0x055b2, 0x049b0, 0x0a577, 0x0a4b0, 0x0aa50, 0x1b255, 0x06d20, 0x0ada0, // 2040..2049
    0x14b63, 0x09370, 0x049f8, 0x04970, 0x064b0, 0x168a6, 0x0ea50, 0x06b20, 0x1a6c4, 0x0aae0, // 2050..2059
    0x0a2e0, 0x0d2e3, 0x0c960, 0x0d557, 0x0d4a0, 0x0da50, 0x05d55, 0x056a0, 0x0a6d0, 0x055d4, // 2060..2069
    0x052d0, 0x0a9b8, 0x0a950, 0x0b4a0, 0x0b6a6, 0x0ad50, 0x055a0, 0x0aba4, 0x0a5b0, 0x052b0, // 2070..2079
    0x0b273, 0x06930, 0x07337, 0x06aa0, 0x0ad50, 0x14b55, 0x04b60, 0x0a570, 0x054e4, 0x0d160, // 2080..2089
    0x0e968, 0x0d520, 0x0daa0, 0x16aa6, 0x056d0, 0x04ae0, 0x0a9d4, 0x0a2d0, 0x0d150, 0x0f252, // 2090..2099
    0x0d520,                                                                                   // 2100
];

const STEMS: [&str; 10] = ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬", "癸"];
const BRANCHES: [&str; 12] = ["子", "丑", "寅", "卯", "辰", "巳", "午", "未", "申", "酉", "戌", "亥"];
const ZODIACS: [&str; 12] = ["鼠", "牛", "虎", "兔", "龙", "蛇", "马", "羊", "猴", "鸡", "狗", "猪"];
const LUNAR_MONTHS: [&str; 12] = [
    "正月", "二月", "三月", "四月", "五月", "六月", "七月", "八月", "九月", "十月", "冬月", "腊月",
];
const LUNAR_DAYS: [&str; 30] = [
    "初一", "初二", "初三", "初四", "初五", "初六", "初七", "初八", "初九", "初十",
    "十一", "十二", "十三", "十四", "十五", "十六", "十七", "十八", "十九", "二十",
    "廿一", "廿二", "廿三", "廿四", "廿五", "廿六", "廿七", "廿八", "廿九", "三十",
];

fn leap_month(year: usize) -> u32 {
    LUNAR_INFO[year - 1900] & 0xf
}

fn leap_days(year: usize) -> i32 {
    if leap_month(year) != 0 {
        if (LUNAR_INFO[year - 1900] & 0x10000) != 0 {
            30
        } else {
            29
        }
    } else {
        0
    }
}

fn month_days(year: usize, month: u32) -> i32 {
    if (LUNAR_INFO[year - 1900] & (0x10000 >> month)) != 0 {
        30
    } else {
        29
    }
}

fn year_days(year: usize) -> i32 {
    let mut sum = 348;
    let info = LUNAR_INFO[year - 1900];
    let mut mask = 0x8000u32;
    while mask > 0x8 {
        if (info & mask) != 0 {
            sum += 1;
        }
        mask >>= 1;
    }
    sum + leap_days(year)
}

/// Howard Hinnant 无分支公历转绝对天数（1970-01-01 为 0）
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = (y as i64) - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + (doe as i64) - 719468
}

/// 绝对天数转公历 `(year, month, day, day_of_week[0=日..6=六])`
pub fn civil_from_days(z: i64) -> (i32, u32, u32, u32) {
    let dow = ((z + 4).rem_euclid(7)) as u32;
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (y, m, d, dow)
}

/// 公历日期按偏移天数加减（如明天 +1，昨天 -1）
pub fn add_days(y: i32, m: u32, d: u32, delta_days: i32) -> (i32, u32, u32, u32) {
    let base = days_from_civil(y, m, d);
    civil_from_days(base + delta_days as i64)
}

/// 将公历转换为中文农历干支生肖串（如 `丙午[马]年十月廿八`）
pub fn solar_to_lunar_display(y: i32, m: u32, d: u32) -> Option<String> {
    if !(1900..=2100).contains(&y) {
        return None;
    }
    // 基准日：公历 1900-01-31 为 1900 年正月初一
    let base = days_from_civil(1900, 1, 31);
    let target = days_from_civil(y, m, d);
    let mut offset = (target - base) as i32;
    if offset < 0 {
        return None;
    }

    let mut lunar_year = 1900usize;
    while lunar_year <= 2100 {
        let yd = year_days(lunar_year);
        if offset < yd {
            break;
        }
        offset -= yd;
        lunar_year += 1;
    }
    if lunar_year > 2100 {
        return None;
    }

    let leap = leap_month(lunar_year);
    let mut is_leap = false;
    let mut lunar_month = 1u32;
    while lunar_month <= 12 {
        let md = if is_leap {
            leap_days(lunar_year)
        } else {
            month_days(lunar_year, lunar_month)
        };
        if offset < md {
            break;
        }
        offset -= md;
        if leap != 0 && lunar_month == leap && !is_leap {
            is_leap = true;
        } else {
            if is_leap {
                is_leap = false;
            }
            lunar_month += 1;
        }
    }
    let lunar_day = (offset + 1).clamp(1, 30) as usize;
    let gz_idx = lunar_year.saturating_sub(1864);
    let stem = STEMS[gz_idx % 10];
    let branch = BRANCHES[gz_idx % 12];
    let zodiac = ZODIACS[gz_idx % 12];
    let month_name = LUNAR_MONTHS[(lunar_month.clamp(1, 12) - 1) as usize];
    let day_name = LUNAR_DAYS[lunar_day - 1];

    Some(format!(
        "{stem}{branch}[{zodiac}]年{}{month_name}{day_name}",
        if is_leap { "闰" } else { "" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_solar_to_lunar_known_dates() {
        assert_eq!(
            solar_to_lunar_display(2026, 12, 6).as_deref(),
            Some("丙午[马]年十月廿八")
        );
        assert_eq!(
            solar_to_lunar_display(2026, 2, 17).as_deref(),
            Some("丙午[马]年正月初一")
        );
        assert_eq!(
            solar_to_lunar_display(2025, 1, 29).as_deref(),
            Some("乙巳[蛇]年正月初一")
        );
        assert_eq!(
            solar_to_lunar_display(2024, 2, 10).as_deref(),
            Some("甲辰[龙]年正月初一")
        );
        assert_eq!(
            solar_to_lunar_display(2000, 2, 5).as_deref(),
            Some("庚辰[龙]年正月初一")
        );
    }

    #[test]
    fn test_add_days_leap_year_and_year_rollover() {
        assert_eq!(add_days(2024, 2, 28, 1), (2024, 2, 29, 4));
        assert_eq!(add_days(2026, 12, 31, 1), (2027, 1, 1, 5));
        assert_eq!(add_days(2026, 1, 1, -1), (2025, 12, 31, 3));
        assert_eq!(add_days(2026, 12, 6, 0), (2026, 12, 6, 0));
    }
}
