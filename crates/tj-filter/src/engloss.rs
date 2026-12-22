//! 全量英文候选中文释义查询器（基于 MIT 协议 ECDICT 全量英文词条）
//! 采用零拷贝 `memmap2::Mmap` + 纯字节偏移行级二分查找（零堆内存膨胀、O(log file_size) 微秒级响应、支持词形兜底还原）。

use memmap2::Mmap;
use std::collections::VecDeque;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static CUSTOM_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
static GLOSS_MMAP: OnceLock<Option<Mmap>> = OnceLock::new();
static ZH_EN_CACHE: OnceLock<Mutex<VecDeque<(String, Vec<(String, String)>)>>> = OnceLock::new();

/// 可选：由宿主（如未来 Android / iOS 或自定义部署目录）显式指定包含 `en_gloss.tsv` 的数据目录
pub fn set_data_dir<P: AsRef<Path>>(dir: P) {
    let _ = CUSTOM_DATA_DIR.set(dir.as_ref().to_path_buf());
}

fn find_gloss_file() -> Option<PathBuf> {
    if let Some(dir) = CUSTOM_DATA_DIR.get() {
        let p = dir.join("en_gloss.tsv");
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for rel in ["data/en_gloss.tsv", "../data/en_gloss.tsv", "../../data/en_gloss.tsv"] {
                let p = dir.join(rel);
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    for cand in [
        "data/en_gloss.tsv",
        "tongjia/data/en_gloss.tsv",
        "../data/en_gloss.tsv",
        "../../data/en_gloss.tsv",
    ] {
        let p = PathBuf::from(cand);
        if p.exists() {
            return Some(p);
        }
    }
    let manifest_fallback = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR")?)
        .join("..")
        .join("..")
        .join("data")
        .join("en_gloss.tsv");
    if manifest_fallback.exists() {
        return Some(manifest_fallback);
    }
    None
}

fn load_mmap() -> Option<Mmap> {
    let path = find_gloss_file()?;
    let file = File::open(path).ok()?;
    // SAFETY: en_gloss.tsv 为只读静态词典资源文件
    unsafe { Mmap::map(&file).ok() }
}

/// 在严格按 lowercase key 字典序排列的 TSV 字节流中执行零拷贝行级二分查找
fn bsearch_tsv<'a>(data: &'a [u8], key: &[u8]) -> Option<&'a str> {
    if data.is_empty() || key.is_empty() {
        return None;
    }
    let mut lo = 0usize;
    let mut hi = data.len();

    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        // 向前找到 mid 所在行的行首
        let line_start = data[..mid]
            .iter()
            .rposition(|&b| b == b'\n')
            .map(|p| p + 1)
            .unwrap_or(0);
        // 若回退到当前搜索窗口左边界以左，说明 mid 在 lo 所在行内；直接向后跳到下一行或检查该行
        let line_end = data[line_start..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|o| line_start + o)
            .unwrap_or(data.len());
        let line = &data[line_start..line_end];
        let line = line.strip_suffix(b"\r").unwrap_or(line);

        let tab_pos = line.iter().position(|&b| b == b'\t');
        let line_key = match tab_pos {
            Some(t) => &line[..t],
            None => line,
        };

        match line_key.cmp(key) {
            std::cmp::Ordering::Equal => {
                let t = tab_pos?;
                return std::str::from_utf8(&line[t + 1..]).ok();
            }
            std::cmp::Ordering::Less => {
                let next = (line_end + 1).min(data.len());
                if next <= lo {
                    break;
                }
                lo = next;
            }
            std::cmp::Ordering::Greater => {
                if line_start <= lo {
                    break;
                }
                hi = line_start;
            }
        }
    }
    None
}

/// 精确查询 + 常见屈折词尾轻量兜底（仅当原词未直接收录时尝试还原 `-s/-es/-ed/-ing/-ly`）
fn lookup_with_stem<'a>(data: &'a [u8], lower: &str) -> Option<&'a str> {
    if let Some(v) = bsearch_tsv(data, lower.as_bytes()) {
        return Some(v);
    }
    if lower.len() <= 4 {
        return None;
    }
    for suffix in ["ies", "es", "s", "ied", "ed", "ing", "ly"] {
        if let Some(stem) = lower.strip_suffix(suffix) {
            if stem.len() >= 3 {
                if let Some(v) = bsearch_tsv(data, stem.as_bytes()) {
                    return Some(v);
                }
                if matches!(suffix, "ies" | "ied") {
                    let y_form = format!("{stem}y");
                    if let Some(v) = bsearch_tsv(data, y_form.as_bytes()) {
                        return Some(v);
                    }
                } else if matches!(suffix, "ed" | "ing") {
                    let e_form = format!("{stem}e");
                    if let Some(v) = bsearch_tsv(data, e_form.as_bytes()) {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

/// 查询英文词的精简中文释义（纯 ASCII 字母词，大小写不敏感，零拷贝返回静态切片）
pub fn lookup(word: &str) -> Option<&'static str> {
    if word.len() < 2 || word.len() > 36 || !word.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let mmap = GLOSS_MMAP.get_or_init(load_mmap).as_ref()?;
    let lower = word.to_ascii_lowercase();
    lookup_with_stem(mmap.as_ref(), &lower)
}

/// 剥离词典条目里的词性与学科前缀（如 `n. `、`vt. `、`[计] `、`abbr. `）并切分为干净的中文词义列表
fn extract_clean_zh_terms(gloss: &str) -> Vec<String> {
    let mut s = gloss.trim();
    loop {
        let before = s;
        if s.starts_with('[') {
            if let Some(end) = s.find(']') {
                s = s[end + 1..].trim_start();
            }
        }
        for prefix in [
            "abbr.", "prep.", "conj.", "pron.", "adj.", "adv.", "aux.", "num.", "art.", "int.",
            "vt.", "vi.", "pl.", "n.", "v.", "a.",
        ] {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.trim_start();
            }
        }
        if s == before {
            break;
        }
    }

    let mut out = Vec::new();
    for raw_part in s.split(|c| matches!(c, '；' | ';' | '、' | '，' | ',' | '/')) {
        let mut t = raw_part.trim();
        // 去掉开头的补充词性或括号说明
        for prefix in ["n.", "v.", "vt.", "vi.", "adj.", "adv.", "int."] {
            if let Some(rest) = t.strip_prefix(prefix) {
                t = rest.trim_start();
            }
        }
        if let Some(idx) = t.find('（') {
            t = t[..idx].trim();
        }
        if let Some(idx) = t.find('(') {
            t = t[..idx].trim();
        }
        t = t.trim_end_matches('…').trim_end_matches('.');
        if t.is_empty() || t.chars().count() > 16 {
            continue;
        }
        if !t.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)) {
            continue;
        }
        if !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    }
    out
}

// 离线短语只认完整拼写，允许连续输入或用撇号分词。
// 译文、原文各自可选，避免把没有单词释义的短语送回拼音解码。
const PHRASES: &[(&str, &str, &str)] = &[
    ("iloveyou", "I love you", "我爱你"),
    ("iloveyoutoo", "I love you too", "我也爱你"),
    ("imissyou", "I miss you", "我想你"),
    ("ilikeyou", "I like you", "我喜欢你"),
    ("howareyou", "How are you", "你好吗"),
    ("howdoyoudo", "How do you do", "你好"),
    ("nicetomeetyou", "Nice to meet you", "很高兴认识你"),
    ("whatsyourname", "What's your name", "你叫什么名字"),
    ("goodmorning", "Good morning", "早上好"),
    ("goodafternoon", "Good afternoon", "下午好"),
    ("goodevening", "Good evening", "晚上好"),
    ("goodnight", "Good night", "晚安"),
    ("thankyou", "Thank you", "谢谢"),
    ("thankyousomuch", "Thank you so much", "非常感谢"),
    ("thankyouverymuch", "Thank you very much", "非常感谢"),
    ("thanksalot", "Thanks a lot", "非常感谢"),
    ("yourewelcome", "You're welcome", "不客气"),
    ("noproblem", "No problem", "没问题"),
    ("nevermind", "Never mind", "没关系"),
    ("imsorry", "I'm sorry", "对不起"),
    ("excuseme", "Excuse me", "打扰一下"),
    ("idontknow", "I don't know", "我不知道"),
    ("seeyou", "See you", "再见"),
    ("seeyoulater", "See you later", "回头见"),
    ("seeyoutomorrow", "See you tomorrow", "明天见"),
    ("goodluck", "Good luck", "祝你好运"),
    ("happybirthday", "Happy birthday", "生日快乐"),
    ("happynewyear", "Happy New Year", "新年快乐"),
    ("helloworld", "Hello world", "你好，世界"),
    ("pullrequest", "pull request", "拉取请求"),
    ("codereview", "code review", "代码审查"),
    ("sourcecode", "source code", "源代码"),
    ("opensource", "open source", "开源"),
    ("machinelearning", "machine learning", "机器学习"),
    ("artificialintelligence", "artificial intelligence", "人工智能"),
];

pub fn english_phrase(joined: &str) -> Option<(&'static str, &'static str)> {
    PHRASES.iter().find(|(key, _, _)| *key == joined).map(|&(_, en, zh)| (en, zh))
}

pub fn english_phrase_prefix(joined: &str) -> bool {
    joined.len() >= 4 && PHRASES.iter().any(|(key, _, _)| key.starts_with(joined))
}

/// 纯离线英→中快捷翻译：返回干净的中文义项列表（零联网、微秒级）
pub fn translate_en_to_zh(en_word: &str, limit: usize) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }
    let Some(gloss) = lookup(en_word) else {
        return Vec::new();
    };
    let mut terms = extract_clean_zh_terms(gloss);
    if terms.len() > limit {
        terms.truncate(limit);
    }
    terms
}

/// 日常 / 办公 / 科技高频核心汉→英精选原形词表（零内存开销静态表），
/// 校准 ECDICT 精简表中的陈旧释义、复数反超与技术缩写误压（如 性能->performance、计算机->computer、手机->phone/smartphone、用户->user、数据->data）。
fn curated_zh_to_en(zh: &str) -> Option<&'static [&'static str]> {
    match zh {
        "性能" => Some(&["performance", "capability"]),
        "计算机" | "电脑" => Some(&["computer"]),
        "手机" => Some(&["phone", "smartphone", "mobile"]),
        "电话" => Some(&["phone", "telephone"]),
        "用户" => Some(&["user"]),
        "数据" => Some(&["data"]),
        "数据库" => Some(&["database"]),
        "开发" => Some(&["develop", "development"]),
        "开发者" => Some(&["developer"]),
        "测试" => Some(&["test", "testing"]),
        "问题" => Some(&["problem", "issue", "question"]),
        "系统" => Some(&["system"]),
        "软件" => Some(&["software"]),
        "硬件" => Some(&["hardware"]),
        "网络" => Some(&["network"]),
        "接口" => Some(&["interface", "API"]),
        "算法" => Some(&["algorithm"]),
        "代码" => Some(&["code"]),
        "程序" => Some(&["program", "application"]),
        "应用" => Some(&["application", "app"]),
        "文件" => Some(&["file"]),
        "文件夹" => Some(&["folder", "directory"]),
        "文档" => Some(&["document", "documentation"]),
        "设置" => Some(&["settings", "config"]),
        "配置" => Some(&["configuration", "config"]),
        "搜索" => Some(&["search"]),
        "查询" => Some(&["query", "search"]),
        "下载" => Some(&["download"]),
        "上传" => Some(&["upload"]),
        "更新" => Some(&["update"]),
        "升级" => Some(&["upgrade"]),
        "版本" => Some(&["version", "release"]),
        "安全" => Some(&["security", "safety"]),
        "隐私" => Some(&["privacy"]),
        "密码" => Some(&["password"]),
        "账号" | "账户" => Some(&["account"]),
        "登录" => Some(&["login", "sign in"]),
        "注册" => Some(&["register", "sign up"]),
        "退出" => Some(&["exit", "logout"]),
        "错误" => Some(&["error", "bug"]),
        "异常" => Some(&["exception", "error"]),
        "修复" => Some(&["fix", "repair"]),
        "优化" => Some(&["optimize", "optimization"]),
        "发布" => Some(&["release", "publish"]),
        "部署" => Some(&["deploy", "deployment"]),
        "构建" => Some(&["build"]),
        "编译" => Some(&["compile"]),
        "运行" => Some(&["run"]),
        "调试" => Some(&["debug"]),
        "日志" => Some(&["log"]),
        "缓存" => Some(&["cache"]),
        "内存" => Some(&["memory"]),
        "延迟" => Some(&["latency", "delay"]),
        "速度" => Some(&["speed"]),
        "效率" => Some(&["efficiency"]),
        "服务器" => Some(&["server"]),
        "客户端" => Some(&["client"]),
        "浏览器" => Some(&["browser"]),
        "网站" | "网址" => Some(&["website", "URL"]),
        "链接" => Some(&["link"]),
        "图片" => Some(&["image", "picture"]),
        "视频" => Some(&["video"]),
        "音频" => Some(&["audio"]),
        "语音" => Some(&["voice", "speech"]),
        "输入法" => Some(&["input method", "IME"]),
        "键盘" => Some(&["keyboard"]),
        "鼠标" => Some(&["mouse"]),
        "屏幕" => Some(&["screen", "display"]),
        "窗口" => Some(&["window"]),
        "界面" => Some(&["interface", "UI"]),
        "按钮" => Some(&["button"]),
        "菜单" => Some(&["menu"]),
        "列表" => Some(&["list"]),
        "表格" => Some(&["table"]),
        "图表" => Some(&["chart"]),
        "剪贴板" => Some(&["clipboard"]),
        "快捷键" => Some(&["shortcut"]),
        "模型" => Some(&["model"]),
        "大模型" => Some(&["LLM", "large model"]),
        "人工智能" => Some(&["AI", "artificial intelligence"]),
        "翻译" => Some(&["translate", "translation"]),
        "词典" | "词库" => Some(&["dictionary"]),
        "项目" => Some(&["project"]),
        "任务" => Some(&["task"]),
        "计划" => Some(&["plan"]),
        "需求" => Some(&["requirement"]),
        "功能" => Some(&["feature", "function"]),
        "产品" => Some(&["product"]),
        "设计" => Some(&["design"]),
        "方案" => Some(&["solution", "plan"]),
        "架构" => Some(&["architecture"]),
        "模块" => Some(&["module"]),
        "组件" => Some(&["component"]),
        "服务" => Some(&["service"]),
        "平台" => Some(&["platform"]),
        "工具" => Some(&["tool"]),
        "报告" => Some(&["report"]),
        "总结" => Some(&["summary"]),
        "反馈" => Some(&["feedback"]),
        "建议" => Some(&["suggestion", "advice"]),
        "评论" => Some(&["comment", "review"]),
        "消息" => Some(&["message"]),
        "通知" => Some(&["notification"]),
        "信息" => Some(&["information", "message"]),
        "内容" => Some(&["content"]),
        "标题" => Some(&["title"]),
        "状态" => Some(&["status", "state"]),
        "结果" => Some(&["result"]),
        "原因" => Some(&["reason", "cause"]),
        "方法" => Some(&["method", "way"]),
        "时间" => Some(&["time"]),
        "日期" => Some(&["date"]),
        "今天" => Some(&["today"]),
        "明天" => Some(&["tomorrow"]),
        "昨天" => Some(&["yesterday"]),
        "工作" => Some(&["work"]),
        "学习" => Some(&["study", "learn"]),
        "会议" => Some(&["meeting"]),
        "公司" => Some(&["company"]),
        "团队" => Some(&["team"]),
        "朋友" => Some(&["friend"]),
        "家人" => Some(&["family"]),
        "地址" => Some(&["address"]),
        "邮箱" => Some(&["email"]),
        "你好" => Some(&["hello", "hi"]),
        "谢谢" => Some(&["thanks", "thank you"]),
        "再见" => Some(&["goodbye", "bye"]),
        "对不起" | "抱歉" => Some(&["sorry"]),
        "帮助" => Some(&["help"]),
        "开始" => Some(&["start", "begin"]),
        "结束" => Some(&["end", "finish"]),
        "完成" => Some(&["complete", "finish"]),
        "成功" => Some(&["success"]),
        "失败" => Some(&["failure", "fail"]),
        "支持" => Some(&["support"]),
        "取消" => Some(&["cancel"]),
        "确认" => Some(&["confirm"]),
        "删除" => Some(&["delete", "remove"]),
        "保存" => Some(&["save"]),
        "复制" => Some(&["copy"]),
        "粘贴" => Some(&["paste"]),
        "导入" => Some(&["import"]),
        "导出" => Some(&["export"]),
        "分享" => Some(&["share"]),
        "重要" => Some(&["important"]),
        "简单" => Some(&["simple", "easy"]),
        "复杂" => Some(&["complex"]),
        "快速" => Some(&["fast", "quick"]),
        "准确" => Some(&["accurate"]),
        "清晰" => Some(&["clear"]),
        "喜欢" => Some(&["like"]),
        "开心" => Some(&["happy"]),
        "世界" => Some(&["world"]),
        "西瓜" => Some(&["watermelon"]),
        "苹果" => Some(&["apple"]),
        _ => None,
    }
}

/// 判断英文词是否为明显屈折/复数派生词形（原形在词典中存在），用于汉→英排序中让单数原形稳居首位
fn is_inflected_form(data: &[u8], en: &str) -> bool {
    if en.len() <= 4 || !en.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    if matches!(
        en,
        "class"
            | "glass"
            | "grass"
            | "pass"
            | "mass"
            | "process"
            | "access"
            | "address"
            | "success"
            | "progress"
            | "status"
            | "focus"
            | "news"
            | "series"
            | "species"
            | "settings"
            | "thanks"
            | "means"
            | "basis"
            | "analysis"
            | "business"
            | "building"
            | "meeting"
            | "morning"
            | "evening"
            | "feeling"
            | "meaning"
            | "training"
            | "learning"
            | "warning"
            | "setting"
    ) {
        return false;
    }
    if let Some(stem) = en.strip_suffix("ies") {
        if stem.len() >= 3 {
            let y_form = format!("{stem}y");
            if bsearch_tsv(data, y_form.as_bytes()).is_some() {
                return true;
            }
        }
    }
    if let Some(stem) = en.strip_suffix("es") {
        if stem.len() >= 3 && bsearch_tsv(data, stem.as_bytes()).is_some() {
            return true;
        }
    }
    if let Some(stem) = en.strip_suffix('s') {
        if !stem.ends_with('s') && stem.len() >= 3 && bsearch_tsv(data, stem.as_bytes()).is_some() {
            return true;
        }
    }
    if let Some(stem) = en.strip_suffix("ed") {
        if stem.len() >= 3 {
            if bsearch_tsv(data, stem.as_bytes()).is_some()
                || bsearch_tsv(data, format!("{stem}e").as_bytes()).is_some()
            {
                return true;
            }
        }
    }
    if let Some(stem) = en.strip_suffix("ing") {
        if stem.len() >= 3 {
            if bsearch_tsv(data, stem.as_bytes()).is_some()
                || bsearch_tsv(data, format!("{stem}e").as_bytes()).is_some()
            {
                return true;
            }
        }
    }
    false
}

/// 纯离线汉→英快捷翻译：零堆内存膨胀流式扫描 mmap 双语表，并用外部词频函数把高频地道英文词排到最前
pub fn translate_zh_to_en<F>(zh_word: &str, limit: usize, mut en_freq: F) -> Vec<(String, String)>
where
    F: FnMut(&str) -> u32,
{
    let q = zh_word.trim();
    if limit == 0
        || q.is_empty()
        || q.chars().count() > 10
        || !q.chars().all(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
    {
        return Vec::new();
    }

    let cache = ZH_EN_CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(48)));
    if let Ok(guard) = cache.lock() {
        if let Some((_, cached)) = guard.iter().find(|(k, _)| k == q) {
            return cached.iter().take(limit).cloned().collect();
        }
    }

    let mut out: Vec<(String, String)> = Vec::new();
    if let Some(curated) = curated_zh_to_en(q) {
        for &w in curated {
            out.push((w.to_string(), q.to_string()));
        }
    }

    let Some(mmap) = GLOSS_MMAP.get_or_init(load_mmap).as_ref() else {
        return out.into_iter().take(limit).collect();
    };
    let data = mmap.as_ref();
    let needle = q.as_bytes();
    if needle.is_empty() || data.len() < needle.len() {
        return out.into_iter().take(limit).collect();
    }

    let mut scored: Vec<(i64, String, String)> = Vec::new();
    let first = needle[0];
    let nlen = needle.len();
    let mut pos = 0usize;

    while pos + nlen <= data.len() {
        let Some(rel) = data[pos..data.len() - nlen + 1]
            .iter()
            .position(|&b| b == first)
        else {
            break;
        };
        let hit = pos + rel;
        if &data[hit..hit + nlen] == needle {
            let line_start = data[..hit]
                .iter()
                .rposition(|&b| b == b'\n')
                .map(|p| p + 1)
                .unwrap_or(0);
            let line_end = data[hit + nlen..]
                .iter()
                .position(|&b| b == b'\n')
                .map(|o| hit + nlen + o)
                .unwrap_or(data.len());
            pos = (line_end + 1).min(data.len());

            let line = &data[line_start..line_end];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let Some(tab) = line.iter().position(|&b| b == b'\t') else {
                continue;
            };
            let key_bytes = &line[..tab];
            if key_bytes.len() < 2
                || key_bytes.len() > 24
                || !key_bytes
                    .iter()
                    .all(|&b| b.is_ascii_alphabetic() || b == b'-' || b == b' ')
            {
                continue;
            }
            let Ok(en) = std::str::from_utf8(key_bytes) else {
                continue;
            };
            let Ok(gloss) = std::str::from_utf8(&line[tab + 1..]) else {
                continue;
            };
            if gloss.contains("abbr.") {
                continue;
            }

            let terms = extract_clean_zh_terms(gloss);
            let match_score: i64 = if terms.first().map(|s| s.as_str()) == Some(q) {
                125
            } else if terms.iter().any(|s| s == q) {
                92
            } else if q.chars().count() >= 2 && terms.iter().any(|s| s.ends_with(q)) {
                55
            } else if q.chars().count() >= 2 && terms.first().is_some_and(|s| s.starts_with(q)) {
                18
            } else {
                continue;
            };

            let mut score = match_score * 1000;
            let freq = en_freq(en) as i64;
            // 主词典高频英文词提权，但抑制极短缩写（ui/dlc/udp/sdk）与复数屈折词形反超单数原形
            if freq > 0 {
                let freq_boost = ((freq as f64).ln() * 12_000.0) as i64;
                score += if match_score >= 90 {
                    freq_boost
                } else {
                    freq_boost / 2
                };
            }
            if en.bytes().all(|b| b.is_ascii_lowercase()) {
                score += 6_000;
            }
            if en.len() <= 3 && match_score < 120 {
                score -= 42_000;
            }
            if is_inflected_form(data, en) {
                score -= 34_000;
            }
            if (3..=12).contains(&en.len()) {
                score += 4_000;
            } else if en.len() > 16 {
                score -= 8_000;
            }
            if gloss.starts_with('[') {
                score -= 10_000;
            }
            scored.push((score, en.to_string(), gloss.to_string()));
        } else {
            pos = hit + 1;
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())));
    for (_, en, g) in scored {
        if !out.iter().any(|(x, _)| x.eq_ignore_ascii_case(&en)) {
            out.push((en, g));
            if out.len() >= 10 {
                break;
            }
        }
    }

    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 48 {
            guard.pop_front();
        }
        guard.push_back((q.to_string(), out.clone()));
    }
    out.into_iter().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_en_gloss_lookup() {
        if find_gloss_file().is_some() {
            let g1 = lookup("latency").unwrap_or("");
            assert!(g1.contains("延迟"), "expected latency gloss, got '{}'", g1);
            let g2 = lookup("Rust").unwrap_or("");
            assert!(!g2.is_empty(), "expected Rust gloss");
            let g3 = lookup("ephemeral").unwrap_or("");
            assert!(!g3.is_empty(), "expected ephemeral gloss");
            let g4 = lookup("thankless").unwrap_or("");
            assert!(!g4.is_empty(), "expected thankless gloss, got empty");
        }
    }

    #[test]
    fn test_offline_translate_en_zh_roundtrip() {
        if find_gloss_file().is_some() {
            let zh = translate_en_to_zh("apple", 4);
            assert!(
                zh.iter().any(|x| x == "苹果"),
                "expected 苹果 for apple, got {:?}",
                zh
            );
            let en = translate_zh_to_en("西瓜", 5, |w| if w == "watermelon" { 50_000 } else { 0 });
            assert_eq!(
                en.first().map(|x| x.0.as_str()),
                Some("watermelon"),
                "expected watermelon for 西瓜, got {:?}",
                en
            );
        }
    }
}
