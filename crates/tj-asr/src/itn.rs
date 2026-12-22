//! 轻量级中文数字规整（ITN）：
//! 专为纯离线 X-ASR 输出设计，零外部依赖、微秒级开销，将口语中文数字自然转为阿拉伯数字：
//! - 年份：`二零二六年` → `2026年`
//! - 时间：`早上九点半` → `早上9点半`、`下午三点十五分` → `下午3点15分`
//! - 百分比：`百分之五十` / `百分之三点五` → `50%` / `3.5%`
//! - 数量/金额/单位：`三百二十元` → `320元`、`十二个` → `12个`、`两千五百块` → `2500块`
//! - 长纯数字串（如编号/电话片段）：`一二三四五六` → `123456`
//! 同时严格避开成语和常用非数词（如「一下」「一般」「星期一」「第一」「一心一意」）。

/// 对识别文本执行保守、安全的中文数字规整。
pub fn normalize_zh_numbers(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let mut s = input.to_string();
    s = replace_percent(&s);
    s = replace_year(&s);
    s = replace_time(&s);
    s = replace_measured_numbers(&s);
    s = replace_digit_runs(&s);
    s
}

fn digit_val(c: char) -> Option<u64> {
    match c {
        '零' | '〇' => Some(0),
        '一' | '幺' => Some(1),
        '二' | '两' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    }
}

fn is_cn_num_char(c: char) -> bool {
    matches!(
        c,
        '零' | '〇' | '一' | '二' | '两' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十'
            | '百' | '千' | '万'
    )
}

/// 解析 0..=99_999_999 的中文整数（如 `三百二十五` → 325，`十五` → 15，`两千五` → 2500）。
pub fn parse_cn_int(text: &str) -> Option<u64> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return None;
    }
    // 纯逐位数字（至少 2 位且无单位词，如 `二零二六`）
    if chars.len() >= 2 && chars.iter().all(|&c| digit_val(c).is_some() && c != '两') {
        let mut acc = 0u64;
        for c in chars {
            acc = acc.checked_mul(10)?.checked_add(digit_val(c)?)?;
        }
        return Some(acc);
    }

    let mut total: u64 = 0;
    let mut section: u64 = 0;
    let mut number: u64 = 0;
    let mut has_num = false;
    let mut last_unit: u64 = 0;

    for &c in &chars {
        if let Some(d) = digit_val(c) {
            number = d;
            has_num = true;
        } else {
            let unit = match c {
                '十' => 10,
                '百' => 100,
                '千' => 1000,
                '万' => 10_000,
                _ => return None,
            };
            if unit == 10_000 {
                if has_num {
                    section = section.checked_add(number)?;
                    number = 0;
                    has_num = false;
                }
                if section == 0 {
                    section = 1;
                }
                total = total.checked_add(section.checked_mul(10_000)?)?;
                section = 0;
                last_unit = 10_000;
            } else {
                let n = if has_num { number } else { 1 };
                section = section.checked_add(n.checked_mul(unit)?)?;
                number = 0;
                has_num = false;
                last_unit = unit;
            }
        }
    }

    // 处理口语省略尾单位：`两千五` → 2500、`三百二` → 320、`一万五` → 15000
    if has_num {
        let tail = if last_unit >= 100
            && number > 0
            && chars.len() >= 2
            && !matches!(chars[chars.len() - 2], '零' | '〇')
        {
            number * (last_unit / 10)
        } else {
            number
        };
        section = section.checked_add(tail)?;
    }

    Some(total + section)
}

/// 解析含小数的中文数字（如 `三点五` → `"3.5"`，`五十` → `"50"`）。
fn parse_cn_decimal(text: &str) -> Option<String> {
    if let Some((int_part, frac_part)) = text.split_once('点') {
        let int_v = parse_cn_int(int_part)?;
        if frac_part.is_empty() {
            return None;
        }
        let mut frac = String::new();
        for c in frac_part.chars() {
            let d = digit_val(c)?;
            frac.push(char::from(b'0' + d as u8));
        }
        Some(format!("{int_v}.{frac}"))
    } else {
        parse_cn_int(text).map(|v| v.to_string())
    }
}

/// `百分之五十` / `百分之三点五` → `50%` / `3.5%`
fn replace_percent(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if i + 3 < chars.len() && chars[i] == '百' && chars[i + 1] == '分' && chars[i + 2] == '之'
        {
            let mut j = i + 3;
            while j < chars.len() && (is_cn_num_char(chars[j]) || chars[j] == '点') {
                j += 1;
            }
            if j > i + 3 {
                let num_str: String = chars[i + 3..j].iter().collect();
                if let Some(val) = parse_cn_decimal(&num_str) {
                    out.push_str(&val);
                    out.push('%');
                    i = j;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 四位中文年份：`二零二六年` → `2026年`
fn replace_year(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if i + 4 < chars.len()
            && chars[i + 4] == '年'
            && matches!(chars[i], '一' | '二')
            && (0..4).all(|k| digit_val(chars[i + k]).is_some() && chars[i + k] != '两')
        {
            for k in 0..4 {
                let d = digit_val(chars[i + k]).unwrap();
                out.push(char::from(b'0' + d as u8));
            }
            out.push('年');
            i += 5;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 时间表达：`九点` / `九点半` / `十四点二十五分` → `9点` / `9点半` / `14点25分`
fn replace_time(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if is_cn_num_char(chars[i]) {
            let mut j = i;
            while j < chars.len() && is_cn_num_char(chars[j]) {
                j += 1;
            }
            // 仅在紧跟「点」且不是「一点儿/一点点/有一点」时转换小时
            if j < chars.len() && chars[j] == '点' {
                let hr_str: String = chars[i..j].iter().collect();
                let prev = if i > 0 { Some(chars[i - 1]) } else { None };
                let next_after_dot = chars.get(j + 1).copied();
                let is_yidian_idiom = hr_str == "一"
                    && (matches!(prev, Some('有' | '这' | '那' | '好' | '差' | '少' | '多'))
                        || matches!(next_after_dot, Some('儿' | '点' | '都' | '也' | '不' | '没')));
                if !is_yidian_idiom {
                    if let Some(hr) = parse_cn_int(&hr_str) {
                        if hr <= 24 {
                            // 看看「点」后面是否还有分钟数字（如 `十五分` / `二十`）
                            let mut k = j + 1;
                            while k < chars.len() && is_cn_num_char(chars[k]) {
                                k += 1;
                            }
                            let has_min_digits = k > j + 1;
                            let time_hint = matches!(
                                prev,
                                Some(
                                    '早' | '上' | '中' | '下' | '晚' | '夜' | '凌' | '晨' | '至'
                                        | '到' | '从' | '约' | '在' | '于' | '午' | '点'
                                        | '天' | '今' | '明' | '昨' | '每' | '是' | '改' | '成'
                                )
                            ) || matches!(
                                next_after_dot,
                                Some('半' | '钟' | '整' | '差' | '前' | '后' | '左' | '右' | '开')
                            ) || has_min_digits;

                            if time_hint {
                                out.push_str(&hr.to_string());
                                out.push('点');
                                if has_min_digits {
                                    let min_str: String = chars[j + 1..k].iter().collect();
                                    if let Some(m) = parse_cn_int(&min_str) {
                                        if m < 60 {
                                            out.push_str(&m.to_string());
                                            i = k;
                                            continue;
                                        }
                                    }
                                }
                                i = j + 1;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 明确带度量/货币/日期单位的中文数字（`三百元` → `300元`、`十五分钟` → `15分钟`、`十二号` → `12号`）
fn replace_measured_numbers(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if is_cn_num_char(chars[i]) {
            let mut j = i;
            while j < chars.len() && is_cn_num_char(chars[j]) {
                j += 1;
            }
            let num_str: String = chars[i..j].iter().collect();
            let prev = if i > 0 { Some(chars[i - 1]) } else { None };
            let next = chars.get(j).copied();

            // 明确度量单位（避开易歧义的「个」「下」「次」搭配单字「一」）
            let strong_unit = matches!(
                next,
                Some(
                    '元' | '块' | '角' | '毛' | '分' | '秒' | '岁' | '米' | '厘' | '毫' | '克'
                        | '斤' | '吨' | '度' | '号' | '月' | '日' | '楼' | '层' | '页' | '行'
                        | '倍' | '折' | '万' | '亿' | '千' | '兆' | 'G' | 'M' | 'K'
                )
            );
            let multi_char_unit = j + 1 < chars.len()
                && matches!(
                    (chars[j], chars[j + 1]),
                    ('小', '时')
                        | ('分', '钟')
                        | ('公', '里')
                        | ('公', '斤')
                        | ('平', '方')
                        | ('美', '元')
                        | ('人', '民')
                        | ('毫', '秒')
                );
            // 保护固定前缀：星期一、周一、第一、一般、一下、一共、一起、一直
            let guarded_prev = matches!(prev, Some('期' | '周' | '第' | '礼' | '拜'));
            let single_ambiguous = num_str.chars().count() == 1
                && matches!(num_str.as_str(), "一" | "二" | "两")
                && matches!(next, Some('分' | '号' | '日' | '月' | '倍' | '度'));

            if (strong_unit || multi_char_unit) && !guarded_prev && !single_ambiguous {
                if let Some(val) = parse_cn_int(&num_str) {
                    // 仅对 >= 2 或明确多字数/货币/时钟单位转换，避免把「一分钟」以外的孤立「一」误改
                    let allow = val >= 2
                        || multi_char_unit
                        || matches!(next, Some('元' | '块' | '秒' | '岁' | '米' | '克' | '斤' | '吨' | '楼' | '页' | '折'));
                    if allow {
                        out.push_str(&val.to_string());
                        i = j;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 连续 4 位以上纯中文数字串（如编号/电话/验证码片段）：`一三八零零一三八` → `13800138`
fn replace_digit_runs(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if digit_val(chars[i]).is_some() && chars[i] != '两' {
            let mut j = i;
            while j < chars.len() && digit_val(chars[j]).is_some() && chars[j] != '两' {
                j += 1;
            }
            if j - i >= 4 {
                for &c in &chars[i..j] {
                    out.push(char::from(b'0' + digit_val(c).unwrap() as u8));
                }
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_time_money_percent_year_and_codes() {
        assert_eq!(
            normalize_zh_numbers("开放时间早上九点至下午五点"),
            "开放时间早上9点至下午5点"
        );
        assert_eq!(
            normalize_zh_numbers("明天下午三点半开会，大约四十五分钟"),
            "明天下午3点半开会，大约45分钟"
        );
        assert_eq!(
            normalize_zh_numbers("二零二六年涨幅达到百分之十二点五，共三百二十元"),
            "2026年涨幅达到12.5%，共320元"
        );
        assert_eq!(
            normalize_zh_numbers("验证码是幺三八九零二"),
            "验证码是138902"
        );
    }

    #[test]
    fn preserves_idioms_and_non_numeric_phrases() {
        assert_eq!(normalize_zh_numbers("有一点儿累"), "有一点儿累");
        assert_eq!(normalize_zh_numbers("星期一见"), "星期一见");
        assert_eq!(normalize_zh_numbers("一心一意做好第一版"), "一心一意做好第一版");
    }
}
