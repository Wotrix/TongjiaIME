use smallvec::SmallVec;
use tj_core::{Candidate, CandidateSource, EdgeKind, PathEvidence, PathStep, WordFlags};

/// 高频邮箱域名列表（按中文用户实际使用频率排序）
const EMAIL_DOMAINS: &[&str] = &[
    "qq.com",
    "foxmail.com",
    "163.com",
    "gmail.com",
    "outlook.com",
    "126.com",
    "icloud.com",
    "hotmail.com",
    "sina.com",
    "aliyun.com",
    "139.com",
    "yeah.net",
    "yahoo.com",
    "live.com",
    "proton.me",
    "sohu.com",
];

/// 常用顶级域名后缀
const TOP_LEVEL_DOMAINS: &[&str] = &[
    "com", "cn", "org", "net", "io", "dev", "ai", "edu.cn", "gov.cn", "top", "app", "me", "co",
];

/// 常用网址快捷补全（仅在输入 `www.` 时展示）
const COMMON_WWW_SITES: &[&str] = &[
    "www.baidu.com",
    "www.bilibili.com",
    "www.github.com",
    "www.google.com",
    "www.zhihu.com",
    "www.taobao.com",
    "www.jd.com",
];

/// 常用文件扩展名（在 `<name>.<前缀>` 输入时与顶级域名合并匹配）
const COMMON_FILE_EXTS: &[&str] = &[
    "md", "txt", "json", "yaml", "yml", "toml", "xml", "csv", "html", "css", "js", "ts", "tsx",
    "jsx", "vue", "rs", "py", "go", "java", "cpp", "c", "h", "sh", "ps1", "sql", "png", "jpg",
    "webp", "svg", "gif", "mp4", "mp3", "pdf", "docx", "xlsx", "pptx", "zip", "tar.gz", "exe",
    "dll",
];

/// 智能格式补全入口：识别邮箱（`@`）、网址协议（`http:`/`https:`）、域名与文件扩展名（`.`）。
/// 返回 `Some(candidates)` 表示当前输入属于明确格式输入，直接使用该候选列表。
pub fn eval_smart_format(raw_input: &str, clean_len: usize) -> Option<Vec<Candidate>> {
    if raw_input.len() < 2 || !raw_input.is_ascii() {
        return None;
    }

    // `v` + 数字开头属于 V 模式（计算器 / 人民币大写 / 日期时间，如 v100.5、v2026.12.6、v14:30），交由 vmode 处理
    if raw_input.starts_with('v')
        && raw_input
            .as_bytes()
            .get(1)
            .is_some_and(|b| b.is_ascii_digit())
    {
        return None;
    }

    // 1. 邮箱补全：形如 `wotrix@`、`wotrix@f`、`wotrix@foxmail.com`
    if let Some(at_pos) = raw_input.find('@') {
        return eval_email_candidates(raw_input, at_pos, clean_len);
    }

    // 2. 协议前缀快捷补全：`http:` / `https:` / `http:/` / `https:/`
    let lower = raw_input.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "http:" | "https:" | "http:/" | "https:/" | "http://" | "https://"
    ) {
        let mut out = Vec::new();
        if lower.starts_with("https") {
            out.push(make_fmt_cand("https://".into(), clean_len, "网址"));
            out.push(make_fmt_cand("http://".into(), clean_len, "网址"));
        } else {
            out.push(make_fmt_cand("http://".into(), clean_len, "网址"));
            out.push(make_fmt_cand("https://".into(), clean_len, "网址"));
        }
        return Some(out);
    }

    // 3. 域名 / 网址 / 文件扩展名补全：含 `.` 且主体含字母（避免纯小数如 3.14）
    if let Some(dot_pos) = raw_input.rfind('.') {
        return eval_dot_candidates(raw_input, dot_pos, clean_len);
    }

    None
}

fn eval_email_candidates(raw: &str, at_pos: usize, clean_len: usize) -> Option<Vec<Candidate>> {
    let local = &raw[..at_pos];
    let domain_part = &raw[at_pos + 1..];

    // 必须有合法用户名部分，且只允许出现一个 `@`
    if local.is_empty()
        || domain_part.contains('@')
        || !local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
    {
        return None;
    }
    if !domain_part
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return None;
    }

    let domain_lower = domain_part.to_ascii_lowercase();
    let mut out: Vec<Candidate> = Vec::with_capacity(12);

    // 若用户已键入含 `.` 的域名（如自定义企业邮箱 wotrix@mycorp.cn），优先保留原样
    if domain_part.contains('.') && !domain_part.ends_with('.') {
        push_unique(&mut out, raw.to_string(), clean_len, "邮箱");
    }

    for &dom in EMAIL_DOMAINS {
        if domain_lower.is_empty() || dom.starts_with(&domain_lower) {
            push_unique(&mut out, format!("{local}@{dom}"), clean_len, "邮箱");
            if out.len() >= 9 {
                break;
            }
        }
    }

    // 兜底保留原输入，防止用户想输冷门域名时无法选中
    if !domain_part.is_empty() {
        push_unique(&mut out, raw.to_string(), clean_len, "邮箱");
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn eval_dot_candidates(raw: &str, dot_pos: usize, clean_len: usize) -> Option<Vec<Candidate>> {
    let stem = &raw[..dot_pos];
    let ext_part = &raw[dot_pos + 1..];

    // stem 必须非空、至少含一个 ASCII 字母，且由合法网址/文件名字符组成
    if stem.is_empty()
        || !stem.bytes().any(|b| b.is_ascii_alphabetic())
        || !stem.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'/' | b':')
        })
    {
        return None;
    }
    if !ext_part
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }

    let stem_lower = stem.to_ascii_lowercase();
    let ext_lower = ext_part.to_ascii_lowercase();
    let mut out: Vec<Candidate> = Vec::with_capacity(10);

    // 特例：`www.` 给出常见站点快捷补全 + 原样
    if stem_lower == "www" && ext_lower.is_empty() {
        for &site in COMMON_WWW_SITES {
            push_unique(&mut out, site.to_string(), clean_len, "网址");
        }
        push_unique(&mut out, raw.to_string(), clean_len, "网址");
        return Some(out);
    }

    // 如果后缀已是完整常见后缀（如 github.com / main.rs），直接排首位
    let is_exact_tld = !ext_lower.is_empty() && TOP_LEVEL_DOMAINS.contains(&ext_lower.as_str());
    let is_exact_file_ext = !ext_lower.is_empty() && COMMON_FILE_EXTS.contains(&ext_lower.as_str());
    if is_exact_tld {
        push_unique(&mut out, raw.to_string(), clean_len, "网址");
    } else if is_exact_file_ext {
        push_unique(&mut out, raw.to_string(), clean_len, "文件");
    }

    // 匹配顶级域名
    let url_like = stem_lower.starts_with("www.")
        || stem_lower.contains("://")
        || !stem.contains('_');
    if url_like {
        for &tld in TOP_LEVEL_DOMAINS {
            if ext_lower.is_empty() || tld.starts_with(&ext_lower) {
                push_unique(&mut out, format!("{stem}.{tld}"), clean_len, "网址");
                if out.len() >= 9 {
                    break;
                }
            }
        }
    }

    // 若用户输入了后缀前缀（如 readme.m / config.j / main.r），也匹配常见文件扩展名
    if !ext_lower.is_empty() && !stem_lower.starts_with("www.") && !stem_lower.contains("://") {
        for &fext in COMMON_FILE_EXTS {
            if fext.starts_with(&ext_lower) {
                push_unique(&mut out, format!("{stem}.{fext}"), clean_len, "文件");
                if out.len() >= 9 {
                    break;
                }
            }
        }
    }

    // 兜底保留原输入（方便输入任意自定义域名、版本号或文件名）
    if !ext_part.is_empty() {
        push_unique(&mut out, raw.to_string(), clean_len, "直出");
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn push_unique(out: &mut Vec<Candidate>, full: String, clean_len: usize, tag: &'static str) {
    if !out.iter().any(|c| c.text.eq_ignore_ascii_case(&full)) {
        out.push(make_fmt_cand(full, clean_len, tag));
    }
}

fn make_fmt_cand(text: String, clean_len: usize, tag: &'static str) -> Candidate {
    let mut steps = SmallVec::new();
    steps.push(PathStep {
        start: 0,
        end: clean_len as u16,
        pinyin: String::new(),
        word: text.clone(),
        kind: EdgeKind::Literal,
        freq: 1,
    });
    Candidate {
        text,
        start: 0,
        end: clean_len as u16,
        steps,
        source: CandidateSource::Special,
        flags: WordFlags::COMMON,
        evidence: PathEvidence::default(),
        comment: Some(tag.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_email_completion() {
        let cands = eval_smart_format("wotrix@", 7).expect("should match email");
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"wotrix@foxmail.com"));
        assert!(texts.contains(&"wotrix@qq.com"));
        assert!(texts.contains(&"wotrix@gmail.com"));

        let fox = eval_smart_format("wotrix@f", 8).expect("should filter foxmail");
        assert_eq!(fox[0].text, "wotrix@foxmail.com");
        assert_eq!(fox[0].comment.as_deref(), Some("邮箱"));

        let num = eval_smart_format("wotrix@1", 8).expect("should filter numeric domains");
        assert_eq!(num[0].text, "wotrix@163.com");
        assert_eq!(num[1].text, "wotrix@126.com");

        let custom = eval_smart_format("wotrix@company.cn", 17).expect("custom email");
        assert_eq!(custom[0].text, "wotrix@company.cn");
    }

    #[test]
    fn test_domain_and_file_ext_completion() {
        let gh = eval_smart_format("github.", 7).expect("domain");
        assert_eq!(gh[0].text, "github.com");
        assert!(gh.iter().any(|c| c.text == "github.io"));

        let proto = eval_smart_format("https:", 6).expect("proto");
        assert_eq!(proto[0].text, "https://");

        let md = eval_smart_format("readme.m", 8).expect("file ext");
        assert!(md.iter().any(|c| c.text == "readme.md"));

        // 纯小数不误触发
        assert!(eval_smart_format("3.14", 4).is_none());
    }
}
