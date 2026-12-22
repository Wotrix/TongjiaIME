//! 免切换「延迟转换」纯本地中英混合分段器与整句候选组装器
//! - 默认直通英文时，按下触发键（如 Shift + 空格）将刚敲入的连续缓冲区原地转成中文；
//! - 自动识别并保护 URL/域名/邮箱/路径/代码变量(驼峰、下划线、全大写)/数字/常见命令与高频英文词；
//! - 相邻拼音段（含空格分词如 `wo jintian yao gei github.com ti yige PR`）合并整句解码，返回 Top-5 完整替换候选供连按触发键循环切换。

use crate::InputSession;
use tj_core::{CandidateSource, SyllableTable};

/// 延迟转换结果（供 TSF 安全原地替换与提示胶囊展示）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredActionResult {
    /// 光标前必须严格匹配的原文（防误删）
    pub expected: String,
    /// 要原地替换成的目标文本
    pub replacement: String,
    /// 当前候选索引（0-based）
    pub index: usize,
    /// 总候选数（供气泡显示如 `1/5`）
    pub total: usize,
    /// 是否为还原回原文
    pub reverted: bool,
}

/// 会话级延迟转换态（支持连按触发键循环切词、按 Esc 一键还原原文）
#[derive(Debug, Clone, Default)]
pub struct DeferredState {
    pub original: String,
    pub(crate) previous_context: String,
    pub candidates: Vec<String>,
    pub current_idx: usize,
}

impl DeferredState {
    pub fn clear(&mut self) {
        self.original.clear();
        self.previous_context.clear();
        self.candidates.clear();
        self.current_idx = 0;
    }

    pub fn is_active(&self) -> bool {
        !self.original.is_empty() && !self.candidates.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RawPiece<'a> {
    Space(&'a str),
    Word(&'a str),
    Punct(&'a str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SegKind {
    /// 保持原样（英文、代码变量、URL、邮箱、命令、数字、空白或标点）
    Keep(String),
    /// 合法拼音或单段可纠错拼音（送入本地整句引擎转中文）
    Pinyin(String),
    /// 紧随中文后的可转中文标点（如 `,` `!` `?` `;` `:` `.`）
    TrailingPunct(char),
}

/// 常见命令、编程关键字与高频英文保护表（避免把 `git/npm/data/mode/ok/hi` 等误拆成冷门拼音）
fn is_protected_ascii_word(lower: &str) -> bool {
    matches!(
        lower,
        "git"
            | "npm"
            | "npx"
            | "pnpm"
            | "yarn"
            | "cargo"
            | "rust"
            | "cd"
            | "ls"
            | "ll"
            | "pwd"
            | "ssh"
            | "scp"
            | "curl"
            | "wget"
            | "docker"
            | "kubectl"
            | "python"
            | "py"
            | "node"
            | "pip"
            | "vim"
            | "nvim"
            | "code"
            | "vscode"
            | "figma"
            | "excel"
            | "word"
            | "pdf"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "svg"
            | "webp"
            | "mp3"
            | "mp4"
            | "zip"
            | "tar"
            | "gz"
            | "exe"
            | "dll"
            | "json"
            | "yaml"
            | "yml"
            | "toml"
            | "xml"
            | "html"
            | "css"
            | "scss"
            | "js"
            | "ts"
            | "tsx"
            | "jsx"
            | "sql"
            | "api"
            | "sdk"
            | "cli"
            | "gui"
            | "tui"
            | "url"
            | "uri"
            | "http"
            | "https"
            | "tcp"
            | "udp"
            | "dns"
            | "ip"
            | "ssh2"
            | "ok"
            | "yes"
            | "no"
            | "hi"
            | "hey"
            | "hello"
            | "bye"
            | "thanks"
            | "sorry"
            | "please"
            | "commit"
            | "push"
            | "pull"
            | "merge"
            | "rebase"
            | "branch"
            | "checkout"
            | "status"
            | "diff"
            | "log"
            | "logs"
            | "test"
            | "tests"
            | "build"
            | "run"
            | "dev"
            | "start"
            | "stop"
            | "fix"
            | "feat"
            | "docs"
            | "doc"
            | "refactor"
            | "chore"
            | "bug"
            | "issue"
            | "todo"
            | "readme"
            | "config"
            | "env"
            | "true"
            | "false"
            | "null"
            | "none"
            | "void"
            | "const"
            | "let"
            | "var"
            | "fn"
            | "pub"
            | "mut"
            | "impl"
            | "struct"
            | "enum"
            | "trait"
            | "async"
            | "await"
            | "return"
            | "import"
            | "export"
            | "from"
            | "class"
            | "def"
            | "self"
            | "this"
            | "super"
            | "new"
            | "try"
            | "catch"
            | "data"
            | "mode"
            | "menu"
            | "page"
            | "site"
            | "game"
            | "open"
            | "demo"
            | "repo"
            | "meta"
            | "beta"
            | "sudo"
            | "bash"
            | "java"
            | "ruby"
            | "perl"
            | "dart"
            | "go"
            | "to"
            | "do"
            | "so"
            | "be"
            | "we"
            | "in"
            | "on"
            | "at"
            | "by"
            | "my"
            | "as"
            | "is"
            | "it"
            | "of"
            | "or"
            | "if"
            | "up"
            | "pr"
            | "mr"
            | "qa"
            | "ui"
            | "ux"
            | "llm"
            | "os"
            | "cpu"
            | "gpu"
            | "ram"
            | "ssd"
            | "app"
            | "web"
            | "ios"
            | "mac"
            | "win"
    )
}

/// 将输入拆分为空白 / 词单元 / 孤立标点（保留 URL、邮箱、路径、代码变量完整不被拆散）
fn tokenize_raw(raw: &str) -> Vec<RawPiece<'_>> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let n = bytes.len();
    let mut i = 0;

    while i < n {
        if bytes[i].is_ascii_whitespace() {
            let start = i;
            while i < n && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            out.push(RawPiece::Space(&raw[start..i]));
            continue;
        }
        let start = i;
        while i < n && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let token = &raw[start..i];
        // 剥离开头和结尾的孤立中英文句末标点（但不破坏 `.md` / `--flag` / `http://...`）
        let mut head = 0usize;
        let tbytes = token.as_bytes();
        while head < tbytes.len() && matches!(tbytes[head], b',' | b'!' | b'?' | b';' | b'(' | b'[' | b'"') {
            out.push(RawPiece::Punct(&token[head..head + 1]));
            head += 1;
        }
        let mut tail = tbytes.len();
        let mut trailing_puncts: Vec<&str> = Vec::new();
        while tail > head
            && matches!(
                tbytes[tail - 1],
                b',' | b'!' | b'?' | b';' | b':' | b')' | b']' | b'"'
            )
        {
            trailing_puncts.push(&token[tail - 1..tail]);
            tail -= 1;
        }
        // 尾部句点 `.`：若词本身不含其它点/斜杠/@，说明是句末点（如 `zhenhao.`），剥出；
        // 若是 `github.com.` 则只剥最末句点，保留 `github.com`
        if tail > head && tbytes[tail - 1] == b'.' && tail - head > 1 {
            trailing_puncts.push(&token[tail - 1..tail]);
            tail -= 1;
        }
        if head < tail {
            out.push(RawPiece::Word(&token[head..tail]));
        }
        for p in trailing_puncts.into_iter().rev() {
            out.push(RawPiece::Punct(p));
        }
    }
    out
}

/// 判定单个词是否应作为拼音转中文
fn is_pinyin_word(word: &str, single_word_input: bool, session: &InputSession) -> bool {
    if word.is_empty() {
        return false;
    }
    // 1. 允许纯小写字母、合法内部撇号 `'`（如 xi'an）以及微软双拼 `;`
    let allow_semi = session.config.shuangpin == tj_core::ShuangpinScheme::Microsoft;
    if !word
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b == b'\'' || (allow_semi && b == b';'))
    {
        return false;
    }
    if word.starts_with('\'') || word.ends_with('\'') || word.contains("''") {
        return false;
    }
    // 2. 常见命令 / 代码 / 英文短词保护表 -> 原样保留（对 "run" 在独立单段时保留，相邻拼音段时交给上下文合并判断）
    if is_protected_ascii_word(word) {
        return false;
    }
    // 2.5 双拼模式：用当前双拼方案校验是否合法展开
    if session.config.shuangpin.is_shuangpin() || session.config.shuangpin.is_yinxing() {
        let clean_no_apos = word.replace('\'', "");
        if tj_core::shuangpin::expand_shuangpin(session.config.shuangpin, &clean_no_apos).is_some()
        {
            return true;
        }
    }
    // 3. 合法全拼完整切分（支持含内部 `'` 的各段）-> 视为拼音
    let syl = SyllableTable::global();
    if word
        .split('\'')
        .all(|part| !part.is_empty() && syl.segment_min_syllables(part).is_some())
    {
        return true;
    }
    // 4. 不能全拼切分时：若是英文词典精确词（如 github / commit / hello / apple / figma）-> 保留英文！
    if session.has_exact_english_word(word) {
        return false;
    }
    // 5. 既非英文词也不是合法全拼：若是单段输入且长度 >= 2（如错拼 mihao / weijn / gongzu / niho 或简拼 bjtq / rgzn），
    //    交给本地纠错与简拼引擎处理；否则在混输长句中保守保留原样避免误转未知变量名
    single_word_input && word.len() >= 2 && !matches!(word, "v" | "i" | "u")
}

/// 将中文标点映射到全角（仅用于紧跟转换后中文片段的句末标点）
fn map_trailing_punct(ch: char, chinese_punct: bool) -> String {
    if !chinese_punct {
        return ch.to_string();
    }
    match ch {
        ',' => "，".to_string(),
        '.' => "。".to_string(),
        '!' => "！".to_string(),
        '?' => "？".to_string(),
        ';' => "；".to_string(),
        ':' => "：".to_string(),
        _ => ch.to_string(),
    }
}

/// 执行延迟转换：将整段原文拆分为「保护段 + 合并拼音段」，用本地整句引擎生成最多 5 个完整替换候选
pub fn build_deferred_candidates(session: &InputSession, raw: &str) -> Vec<String> {
    if raw.trim().is_empty() {
        return Vec::new();
    }
    // 直通模式允许保留英文分词空格。只在完整命中离线短语时整体翻译。
    if session.config.enable_offline_translate
        && (raw.starts_with("fy'") || (!session.config.shuangpin.uses_table_bundle()
            && !session.config.shuangpin.is_shuangpin()))
    {
        if let Some(rest) = raw.strip_prefix("fy") {
            let joined = rest.replace([' ', '\''], "").to_ascii_lowercase();
            if let Some((phrase, zh)) = tj_filter::engloss::english_phrase(&joined) {
                let translated = if session.config.traditional_mode {
                    tj_filter::s2t::to_traditional(zh)
                } else {
                    zh.to_owned()
                };
                return vec![translated, phrase.to_owned()];
            }
        }
    }
    // 只在独立小写简拼与英文词典冲突时尝试一次。混输片段、命令、路径、
    // 文件扩展名和双拼沿用原来的直通规则。
    let context = session.context_before();
    let check_initials = (2..=3).contains(&raw.len())
        && raw.bytes().all(|b| b"bpmfdtnlgkhjqxrzcsyw".contains(&b))
        && session.config.shuangpin == tj_core::ShuangpinScheme::Full
        && !is_protected_ascii_word(raw)
        && !matches!(raw, "why" | "fly" | "dry" | "sky" | "cry" | "sh" | "md" | "txt"
            | "cpp" | "rs" | "ps" | "cmd" | "src"
            | "www" | "ftp" | "tcp" | "csv" | "tsv" | "php")
        && context.chars().rev().take_while(|&c| tj_core::is_common_han(c)).take(4).count() == 4
        && !["命令", "执行", "运行", "变量", "变量名", "后缀", "扩展名", "缩写", "英文", "输入", "文件名"]
            .iter().any(|s| context.ends_with(s))
        && session.has_exact_english_word(raw)
        && SyllableTable::global().segment_min_syllables(raw).is_none();
    let pieces = tokenize_raw(raw);
    let word_count = pieces
        .iter()
        .filter(|p| matches!(p, RawPiece::Word(_)))
        .count();
    if word_count == 0 {
        return Vec::new();
    }
    let single_word_input = word_count == 1;

    // 1. 粗分类并合并仅以单空格相连的相邻拼音段（如 `wo jintian yao` -> `wojintianyao` 整句解码！）
    let mut segs: Vec<SegKind> = Vec::new();
    let mut i = 0;
    while i < pieces.len() {
        match pieces[i] {
            RawPiece::Word(w) => {
                if check_initials || is_pinyin_word(w, single_word_input, session) {
                    let mut merged = w.to_string();
                    let mut j = i + 1;
                    while j + 1 < pieces.len() {
                        if let (RawPiece::Space(sp), RawPiece::Word(next_w)) =
                            (&pieces[j], &pieces[j + 1])
                        {
                            if *sp == " " && is_pinyin_word(next_w, false, session) {
                                merged.push_str(next_w);
                                j += 2;
                                continue;
                            }
                        }
                        break;
                    }
                    segs.push(SegKind::Pinyin(merged));
                    i = j;
                } else {
                    segs.push(SegKind::Keep(w.to_string()));
                    i += 1;
                }
            }
            RawPiece::Space(sp) => {
                segs.push(SegKind::Keep(sp.to_string()));
                i += 1;
            }
            RawPiece::Punct(p) => {
                let prev_is_pinyin = matches!(segs.last(), Some(SegKind::Pinyin(_)));
                if prev_is_pinyin && p.len() == 1 {
                    let ch = p.as_bytes()[0] as char;
                    if matches!(ch, ',' | '.' | '!' | '?' | ';' | ':') {
                        segs.push(SegKind::TrailingPunct(ch));
                        i += 1;
                        continue;
                    }
                }
                segs.push(SegKind::Keep(p.to_string()));
                i += 1;
            }
        }
    }

    // 若整句没有任何拼音段（纯英文/代码/命令），直接返回空列表，绝不误改！
    let pinyin_indices: Vec<usize> = segs
        .iter()
        .enumerate()
        .filter_map(|(idx, s)| matches!(s, SegKind::Pinyin(_)).then_some(idx))
        .collect();
    if pinyin_indices.is_empty() {
        return Vec::new();
    }

    // 2. 逐拼音段调用本地整句引擎获取全覆盖中文候选（保留前 5 个供连按切换）
    let mut decoded_lists: Vec<(usize, Vec<String>)> = Vec::with_capacity(pinyin_indices.len());
    let mut rolling_ctx = session.context_before().to_string();

    for &seg_idx in &pinyin_indices {
        let SegKind::Pinyin(ref py) = segs[seg_idx] else {
            continue;
        };
        let raw_cands = session.query_once(py, &rolling_ctx);
        if check_initials && !tj_filter::supports_deferred_initials(context, raw, &raw_cands) {
            return Vec::new();
        }
        let py_len = py.bytes().filter(|&b| b != b'\'').count();
        let mut texts: Vec<String> = Vec::new();
        for c in &raw_cands {
            // 只要全覆盖中文候选（排除纯英文原词和快捷动作指令，确保延迟转换确实转成中文）
            if !c.is_full_coverage(py_len) {
                continue;
            }
            if c.source == CandidateSource::English {
                continue;
            }
            if c.comment.as_deref().is_some_and(|cm| cm.starts_with('\x01')) {
                continue;
            }
            if c.text.is_ascii() {
                continue;
            }
            let out_text = if session.config.traditional_mode {
                tj_filter::s2t::to_traditional(&c.text)
            } else {
                c.text.clone()
            };
            if !texts.contains(&out_text) {
                texts.push(out_text);
                if texts.len() >= 5 {
                    break;
                }
            }
        }
        if texts.is_empty() {
            // 若该段无法解出任何中文全覆盖词（例如未知英文变量被误送入），保守回退原文本
            texts.push(py.clone());
        } else {
            rolling_ctx.push_str(&texts[0]);
        }
        decoded_lists.push((seg_idx, texts));
    }

    // 3. 确定用于循环切换的主拼音段（优先选字符数最长且有多个候选的段，等长取最后一段）
    let primary_pos = decoded_lists
        .iter()
        .enumerate()
        .filter(|(_, (_, list))| list.len() > 1)
        .max_by_key(|(pos, (seg_idx, _))| {
            let len = match &segs[*seg_idx] {
                SegKind::Pinyin(py) => py.len(),
                _ => 0,
            };
            (len, *pos)
        })
        .map(|(pos, _)| pos)
        .unwrap_or(0);

    let alt_count = decoded_lists
        .get(primary_pos)
        .map(|(_, l)| l.len())
        .unwrap_or(1)
        .min(5);

    let assemble = |alt_idx: usize| -> String {
        let mut s = String::new();
        let mut map_pos = 0usize;
        for (idx, seg) in segs.iter().enumerate() {
            match seg {
                SegKind::Keep(k) => {
                    // 中文全角标点后的单个半角空格自动吸收（如 `wo, ni` -> `我，你` 而非 `我， 你`）
                    if session.chinese_punctuation
                        && k == " "
                        && idx > 0
                        && matches!(segs[idx - 1], SegKind::TrailingPunct(_))
                        && matches!(segs.get(idx + 1), Some(SegKind::Pinyin(_)))
                    {
                        continue;
                    }
                    s.push_str(k);
                }
                SegKind::TrailingPunct(ch) => {
                    s.push_str(&map_trailing_punct(*ch, session.chinese_punctuation));
                }
                SegKind::Pinyin(_) => {
                    while map_pos < decoded_lists.len() && decoded_lists[map_pos].0 < idx {
                        map_pos += 1;
                    }
                    if let Some((_, list)) = decoded_lists.get(map_pos) {
                        let pick = if map_pos == primary_pos {
                            list.get(alt_idx).unwrap_or(&list[0])
                        } else {
                            &list[0]
                        };
                        s.push_str(pick);
                    }
                }
            }
        }
        s
    };

    let mut results = Vec::with_capacity(alt_count);
    for k in 0..alt_count {
        let cand = assemble(k);
        if cand != raw && !results.contains(&cand) {
            results.push(cand);
        }
    }
    results
}
