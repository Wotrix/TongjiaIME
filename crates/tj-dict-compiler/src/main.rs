mod ndict;
mod public;
mod rime_yaml;

use anyhow::{Context, Result};
use rustc_hash::{FxHashMap, FxHashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tj_core::{syllable::canonicalize_syllable, SyllableTable, WordFlags};
use tj_dict::{
    DictBuildInput, DictBuilder, RawCharItem, RawEnglishItem, RawPhraseItem, RawSymbolItem, TjDict,
};
use tj_lm::GramLm;

/// 已知幽灵读音墓碑（R23 审计确认）
fn is_tombstone(key: &str, word: &str) -> bool {
    matches!((key, word), ("ne", "那") | ("nai", "那") | ("nai", "哪"))
}

/// 词典质量清理：剔除审计与头部精审中确认污染排序的同音错字与低质伪词
fn is_known_junk_phrase(key: &str, word: &str) -> bool {
    if matches!(
        (key, word),
        ("wengjian", "翁见") | ("geduanhui", "隔断会") | ("tanxiangqin", "毯相亲")
    ) {
        return true;
    }
    matches!(
        word,
        // 用户点名 & 长尾错字样本
        "其那么早" | "那副德行" | "年关降至" | "买点吃得"
        // 头部 3+ 字同音错字精审清单（同键差 1 字、被高频正写压 8 倍以上且确认非合法常用词）
        | "安全行" | "不复合" | "不会得" | "不会使" | "不会游" | "不是恨" | "不通的" | "不同一"
        | "当时人" | "但实在" | "第一中" | "都不回" | "工作重" | "还有歌" | "会来了" | "会去了"
        | "会议时" | "即可以" | "今年来" | "久没有" | "没油了" | "你不回" | "你又没有" | "什么教"
        | "实不能" | "是几年" | "我也回" | "无所畏" | "也不回" | "一个歌" | "以个人" | "已经由"
        | "因为时" | "以小时" | "用的时" | "又不同" | "又明显" | "又这样" | "再过去" | "再后面"
        | "再一起" | "怎么回" | "怎么养" | "照一个" | "这就使" | "这使我" | "这么打" | "这种是"
        | "自己再" | "坐一个"
    )
}

/// 地理/处所固定名词「*地」后缀白名单（防误杀 阿登高地/阿尔卑斯山地/目的地/根据地 等）
fn is_geo_di_noun(word: &str) -> bool {
    const GEO_SUFFIXES: &[&str] = &[
        "高地", "山地", "盆地", "基地", "阵地", "工地", "场地", "湿地", "土地", "耕地",
        "林地", "草地", "荒地", "雪地", "洼地", "谷地", "绿地", "空地", "原地", "当地",
        "外地", "内地", "异地", "两地", "各地", "多地", "实地", "质地", "产地", "腹地",
        "圣地", "福地", "禁地", "墓地", "营地", "驻地", "根据地", "发源地", "目的地",
        "集散地", "殖民地", "居住地", "栖息地", "所在地", "发祥地", "一席之地", "不毛之地",
        "用武之地", "立足之地",
    ];
    GEO_SUFFIXES.iter().any(|s| word.ends_with(s))
}

/// 合法近义/性别/音译差异字对（低频同音错字自动清洗时保护，防误杀合法变体）
fn is_protected_diff_pair(a: char, b: char) -> bool {
    let (x, y) = if a < b { (a, b) } else { (b, a) };
    matches!(
        (x, y),
        ('他', '她') | ('他', '它') | ('她', '它')
        | ('的', '地') | ('的', '得') | ('地', '得')
        | ('那', '哪') | ('作', '做')
        | ('埃', '艾') | ('弗', '夫') | ('亚', '娅') | ('迪', '蒂') | ('尔', '耳')
    )
}

fn load_reference_wordlist(path: &Path) -> FxHashSet<String> {
    let mut set = FxHashSet::default();
    if let Ok(content) = fs::read_to_string(path) {
        for line in content.lines() {
            if let Some(word) = line.split_whitespace().next() {
                if !word.is_empty() {
                    set.insert(word.to_string());
                }
            }
        }
    }
    set
}

/// 全量词组统一清洗（覆盖 tons + tech + rime-ice 所有已合并词源）：
/// 1) 剔除精审同音错字黑名单；
/// 2) 剔除长度 >= 3、以 的/了/得/地/吗/嘛/呢/吧 结尾、不在 34.9 万基准词表、非地理 *地 且 freq < 1100 的纯碎片
///    （保留 >= 1100 的高频真实口语短语，如 吃饭了吗 / 你没事吧 / 你还好吗 / 你知道的）；
/// 3) 剔除低频（freq <= 200）3+ 字同键差 1 字、不在基准词表、被高频正写压 >= 6 倍（主词 >= 500）且非保护字对的同音错字。
fn clean_merged_phrases(
    phrases: &mut Vec<RawPhraseItem>,
    ref_wordlist: &FxHashSet<String>,
) -> (usize, usize, usize) {
    let mut junk_removed = 0usize;
    let mut frag_removed = 0usize;

    phrases.retain(|p| {
        if is_known_junk_phrase(&p.pinyin_key, &p.word) {
            junk_removed += 1;
            return false;
        }
        let char_len = p.word.chars().count();
        if char_len >= 3 && p.freq < 1100 && !ref_wordlist.contains(&p.word) {
            if let Some(last) = p.word.chars().last() {
                if matches!(last, '的' | '了' | '得' | '地' | '吗' | '嘛' | '呢' | '吧') {
                    if last != '地' || !is_geo_di_noun(&p.word) {
                        frag_removed += 1;
                        return false;
                    }
                }
            }
        }
        true
    });

    // 同键低频 3+ 字同音错字清洗（如 爱的代驾 / 艾尔兰 / 爱莫大于心死 / 爱尔兰㹴 等）
    let mut by_key: FxHashMap<String, Vec<(String, u32)>> = FxHashMap::default();
    for p in phrases.iter() {
        if p.word.chars().count() >= 3 && p.freq >= 500 {
            by_key
                .entry(p.pinyin_key.clone())
                .or_default()
                .push((p.word.clone(), p.freq));
        }
    }
    let mut low_typo_removed = 0usize;
    phrases.retain(|p| {
        if p.freq > 200 || p.word.chars().count() < 3 || ref_wordlist.contains(&p.word) {
            return true;
        }
        let Some(peers) = by_key.get(&p.pinyin_key) else {
            return true;
        };
        let wa: Vec<char> = p.word.chars().collect();
        for (wb_str, fb) in peers {
            if *fb < p.freq.saturating_mul(6) || *fb < 500 || wb_str == &p.word {
                continue;
            }
            let wb: Vec<char> = wb_str.chars().collect();
            if wb.len() != wa.len() {
                continue;
            }
            let mut diff_cnt = 0usize;
            let mut diff_pair = (' ', ' ');
            for (&c1, &c2) in wa.iter().zip(wb.iter()) {
                if c1 != c2 {
                    diff_cnt += 1;
                    diff_pair = (c1, c2);
                    if diff_cnt > 1 {
                        break;
                    }
                }
            }
            if diff_cnt == 1 && !is_protected_diff_pair(diff_pair.0, diff_pair.1) {
                low_typo_removed += 1;
                return false;
            }
        }
        true
    });

    (junk_removed, frag_removed, low_typo_removed)
}

#[derive(Default)]
struct CyimeTriage {
    /// zero_fill: word -> mapped_freq（丢频口语短语恢复）
    zero_fill: FxHashMap<String, u32>,
    /// over_cap: word -> target_freq（通胀短语压频）
    over_cap: FxHashMap<String, u32>,
    /// underweight: word -> target_freq（欠估高频口语词抬升）
    underweight: FxHashMap<String, u32>,
}

fn load_cyime_triage(path: &Path) -> Result<CyimeTriage> {
    let mut triage = CyimeTriage::default();
    if !path.exists() {
        return Ok(triage);
    }
    let content = fs::read_to_string(path)?;
    for line in content.lines().skip(1) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 {
            continue;
        }
        let bucket = cols[0].trim();
        let word = cols[1].trim();
        let mapped: u32 = cols[4].trim().parse().unwrap_or(0);
        if word.is_empty() || mapped == 0 {
            continue;
        }
        match bucket {
            "zero_fill" => {
                triage.zero_fill.insert(word.to_string(), mapped);
            }
            "over_cap" => {
                triage.over_cap.insert(word.to_string(), mapped);
            }
            "underweight" => {
                triage.underweight.insert(word.to_string(), mapped);
            }
            _ => {}
        }
    }
    Ok(triage)
}

/// 内置高频 Emoji / 符号轻量映射（微信输入法风格：仅作第 2~3 位辅助，绝不占 Top-1）
fn builtin_symbols() -> Vec<RawSymbolItem> {
    let pairs = [
        ("你好", "👋"),
        ("鲜花", "💐"),
        ("开心", "😊"),
        ("哈哈", "😂"),
        ("大笑", "🤣"),
        ("笑哭", "😂"),
        ("谢谢", "🙏"),
        ("感谢", "🙏"),
        ("加油", "💪"),
        ("好的", "👌"),
        ("没问题", "👌"),
        ("收到", "👌"),
        ("点赞", "👍"),
        ("牛逼", "👍"),
        ("厉害", "👍"),
        ("爱心", "❤️"),
        ("爱你", "❤️"),
        ("喜欢", "❤️"),
        ("咖啡", "☕"),
        ("啤酒", "🍺"),
        ("干杯", "🍻"),
        ("蛋糕", "🎂"),
        ("生日", "🎂"),
        ("礼物", "🎁"),
        ("太阳", "☀️"),
        ("下雨", "🌧️"),
        ("月亮", "🌙"),
        ("星星", "⭐"),
        ("闪电", "⚡"),
        ("火", "🔥"),
        ("火焰", "🔥"),
        ("除法", "÷"),
        ("乘法", "×"),
        ("加减", "±"),
        ("约等于", "≈"),
        ("不等于", "≠"),
        ("大于等于", "≥"),
        ("小于等于", "≤"),
        ("无穷", "∞"),
        ("度", "°"),
        ("摄氏度", "℃"),
        ("人民币", "¥"),
        ("美元", "$"),
        ("欧元", "€"),
        ("对勾", "✅"),
        ("完成", "✅"),
        ("警告", "⚠️"),
        ("火箭", "🚀"),
        ("庆祝", "🎉"),
        ("恭喜", "🎉"),
        ("鼓掌", "👏"),
        ("握手", "🤝"),
        ("再见", "👋"),
        ("拜拜", "👋"),
        ("晚安", "🌙"),
        ("早安", "☀️"),
        ("吃瓜", "🍉"),
        ("西瓜", "🍉"),
        ("火锅", "🍲"),
        ("面条", "🍜"),
        ("下载", "⏬"),
        ("上传", "⏫"),
        ("电脑", "💻"),
        ("手机", "📱"),
        ("电话", "📞"),
        ("邮件", "📧"),
        ("搜索", "🔍"),
        ("锁定", "🔒"),
        ("钥匙", "🔑"),
        ("时钟", "⏰"),
        ("音乐", "🎵"),
        ("唱歌", "🎤"),
        ("电影", "🎬"),
        ("飞机", "✈️"),
        ("火车", "🚆"),
        ("汽车", "🚗"),
        ("自行车", "🚲"),
        ("房子", "🏠"),
        ("医院", "🏥"),
        ("学校", "🏫"),
    ];
    pairs
        .into_iter()
        .map(|(t, s)| RawSymbolItem {
            trigger: t.to_string(),
            symbol: s.to_string(),
            freq: 1000,
        })
        .collect()
}

/// 增量基座合并模式：以既有 `tongjia.tjdict` 为基座无损解包，
/// 将 `cell_dicts/*.dict.yaml` 全部垂直专业词库严格去重后直接并入主词库，同时补全高频现代英文词（如 emoji）。
fn run_merge_base(base_path: &Path, cell_dir: &Path, out_path: &Path) -> Result<()> {
    let t0 = Instant::now();
    println!("[merge-base] opening base dict: {}", base_path.display());
    let base_dict = TjDict::open(base_path, false)?;
    let mut build_input = base_dict.export_build_input();
    let orig_phrases = build_input.phrases.len();
    let orig_english = build_input.english.len();
    println!(
        "[merge-base] exported base: chars={}, phrases={}, english={}, symbols={} ({:.2}s)",
        build_input.chars.len(),
        orig_phrases,
        orig_english,
        build_input.symbols.len(),
        t0.elapsed().as_secs_f64()
    );

    // 1. 建立主词库已有 (pinyin_key, word) 精确去重集合（主库已有词条绝不重复、不覆盖原高频）
    let mut existing_phrases: FxHashSet<(String, String)> =
        FxHashSet::with_capacity_and_hasher(build_input.phrases.len() + 32_768, Default::default());
    for p in &build_input.phrases {
        existing_phrases.insert((p.pinyin_key.clone(), p.word.clone()));
    }

    let mut cell_added = 0usize;
    let mut cell_dup_skipped = 0usize;
    let mut cell_invalid_skipped = 0usize;

    if cell_dir.exists() {
        let mut yaml_files: Vec<PathBuf> = fs::read_dir(cell_dir)?
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.is_file() && p.to_string_lossy().ends_with(".dict.yaml"))
            .collect();
        yaml_files.sort();

        for yf in yaml_files {
            let content = fs::read_to_string(&yf)
                .with_context(|| format!("failed to read {}", yf.display()))?;
            let mut in_body = !content.contains("\n...");
            let mut file_added = 0usize;
            let mut file_dup = 0usize;

            for line in content.lines() {
                let trimmed = line.trim();
                if !in_body {
                    if trimmed == "..." {
                        in_body = true;
                    }
                    continue;
                }
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let mut cols = trimmed.split('\t');
                let Some(word) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let Some(raw_py) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let raw_freq: u32 = cols
                    .next()
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .unwrap_or(500);

                // 仅收纯多字中文专业词（2..=12 字），跳过已有垃圾词和异常键
                let char_len = word.chars().count();
                if !(2..=12).contains(&char_len) || !word.chars().all(|c| !c.is_ascii()) {
                    cell_invalid_skipped += 1;
                    continue;
                }
                let syls: Vec<String> = raw_py
                    .split(|c: char| c.is_ascii_whitespace() || c == '\'')
                    .filter(|s| !s.is_empty())
                    .map(|s| canonicalize_syllable(&s.to_ascii_lowercase()).to_string())
                    .collect();
                if syls.len() != char_len
                    || syls
                        .iter()
                        .any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_lowercase()))
                {
                    cell_invalid_skipped += 1;
                    continue;
                }
                let pkey = syls.concat();
                if is_known_junk_phrase(&pkey, word) {
                    cell_invalid_skipped += 1;
                    continue;
                }
                if !existing_phrases.insert((pkey.clone(), word.to_string())) {
                    file_dup += 1;
                    cell_dup_skipped += 1;
                    continue;
                }
                // 温和限幅专业词词频到 450..=2800，确保全拼/简拼准确召回且不压过日常高频词
                let freq = raw_freq.clamp(450, 2800);
                build_input.phrases.push(RawPhraseItem {
                    pinyin_key: pkey,
                    segmented_pinyin: syls.join("'"),
                    word: word.to_string(),
                    freq,
                    flags: WordFlags::COMMON,
                    syl_count: char_len as u8,
                });
                file_added += 1;
                cell_added += 1;
            }
            println!(
                "[merge-base] cell dict {}: added={}, dup_skipped={}",
                yf.file_name().unwrap_or_default().to_string_lossy(),
                file_added,
                file_dup
            );
        }
    }

    // 1.5 内置品牌自有核心词（确保打 tongjia / tongjiashurufa 稳出 桐家 / 桐家输入法）
    let brand_phrases: &[(&str, &str, &str, u32, u8)] = &[
        ("tongjia", "tong'jia", "桐家", 55_000, 2),
        ("tongjiashurufa", "tong'jia'shu'ru'fa", "桐家输入法", 50_000, 5),
    ];
    for &(pkey, seg, word, freq, syl_cnt) in brand_phrases {
        if let Some(item) = build_input
            .phrases
            .iter_mut()
            .find(|p| p.pinyin_key == pkey && p.word == word)
        {
            if item.freq < freq {
                item.freq = freq;
            }
        } else {
            build_input.phrases.push(RawPhraseItem {
                pinyin_key: pkey.to_string(),
                segmented_pinyin: seg.to_string(),
                word: word.to_string(),
                freq,
                flags: WordFlags::COMMON,
                syl_count: syl_cnt,
            });
            existing_phrases.insert((pkey.to_string(), word.to_string()));
            cell_added += 1;
        }
    }

    // 2. 补充/校准高频现代英文词（特别是 emoji 等易撞多音节拼音的现代高频词）
    let modern_en: &[(&str, &str, u32)] = &[
        ("emoji", "emoji", 85_000),
        ("emojis", "emojis", 25_000),
        ("deepseek", "DeepSeek", 120_000),
        ("anthropic", "Anthropic", 95_000),
        ("claude", "Claude", 110_000),
        ("cursor", "Cursor", 90_000),
        ("gemini", "Gemini", 100_000),
        ("ollama", "Ollama", 65_000),
        ("vllm", "vLLM", 55_000),
        ("mcp", "MCP", 85_000),
        ("llm", "LLM", 120_000),
        ("wasm", "Wasm", 55_000),
        ("tauri", "Tauri", 60_000),
        ("nextjs", "Next.js", 70_000),
        ("supabase", "Supabase", 60_000),
        ("vercel", "Vercel", 70_000),
        ("tailwind", "Tailwind", 65_000),
        ("swiftui", "SwiftUI", 65_000),
        ("jetpack", "Jetpack", 60_000),
        ("rustup", "rustup", 50_000),
    ];
    let mut en_index: FxHashMap<String, usize> =
        FxHashMap::with_capacity_and_hasher(build_input.english.len() + 64, Default::default());
    for (idx, item) in build_input.english.iter().enumerate() {
        en_index.insert(item.lower.clone(), idx);
    }
    let mut en_updated = 0usize;
    for &(lower, display, min_freq) in modern_en {
        if let Some(&idx) = en_index.get(lower) {
            if build_input.english[idx].freq < min_freq {
                build_input.english[idx].freq = min_freq;
                build_input.english[idx].display = display.to_string();
                en_updated += 1;
            }
        } else {
            let idx = build_input.english.len();
            build_input.english.push(RawEnglishItem {
                lower: lower.to_string(),
                display: display.to_string(),
                freq: min_freq,
            });
            en_index.insert(lower.to_string(), idx);
            en_updated += 1;
        }
    }

    // 3. 同步合并仓库自维护的 data/dicts/emoji_kaomoji_symbols.txt（颜文字 / 符号 / 现代 Emoji 按 (trigger, symbol) upsert）
    let mut sym_upserted = 0usize;
    let symbols_map_path = out_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("dicts")
        .join("emoji_kaomoji_symbols.txt");
    if symbols_map_path.exists() {
        let mut sym_index: FxHashMap<(String, String), usize> =
            FxHashMap::with_capacity_and_hasher(build_input.symbols.len() + 1024, Default::default());
        for (idx, item) in build_input.symbols.iter().enumerate() {
            sym_index.insert((item.trigger.clone(), item.symbol.clone()), idx);
        }
        if let Ok(content) = fs::read_to_string(&symbols_map_path) {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let cols: Vec<&str> = trimmed.split('\t').collect();
                if cols.len() >= 2 {
                    let trigger = cols[0].trim();
                    let symbol = cols[1].trim();
                    let freq: u32 = cols
                        .get(2)
                        .and_then(|s| s.trim().parse().ok())
                        .unwrap_or(2000);
                    if !trigger.is_empty() && !symbol.is_empty() {
                        let key = (trigger.to_string(), symbol.to_string());
                        if let Some(&idx) = sym_index.get(&key) {
                            if build_input.symbols[idx].freq != freq {
                                build_input.symbols[idx].freq = freq;
                                sym_upserted += 1;
                            }
                        } else {
                            let idx = build_input.symbols.len();
                            build_input.symbols.push(RawSymbolItem {
                                trigger: key.0.clone(),
                                symbol: key.1.clone(),
                                freq,
                            });
                            sym_index.insert(key, idx);
                            sym_upserted += 1;
                        }
                    }
                }
            }
        }
    }

    println!(
        "[merge-base] summary: phrases {} -> {} (+{}, dup_skipped={}, invalid={}), english {} -> {} (upserted={}), symbols={} (upserted={})",
        orig_phrases,
        build_input.phrases.len(),
        cell_added,
        cell_dup_skipped,
        cell_invalid_skipped,
        orig_english,
        build_input.english.len(),
        en_updated,
        build_input.symbols.len(),
        sym_upserted
    );

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let build_t = Instant::now();
    let bytes_written = DictBuilder::write_to_file(build_input, out_path)
        .with_context(|| format!("failed to write {}", out_path.display()))?;
    println!(
        "[merge-base] built {} ({:.2} MiB) in {:.2}s",
        out_path.display(),
        bytes_written as f64 / (1024.0 * 1024.0),
        build_t.elapsed().as_secs_f64()
    );

    let dict = TjDict::open(out_path, false)?;
    println!(
        "[verify] total_entries={}, emoji={:?}, zhuyilijizhi={:?}, nh={:?}",
        dict.total_entries,
        dict.lookup_english_exact("emoji").map(|e| (e.display, e.freq)),
        dict.lookup_phrase("zhuyilijizhi", 3)
            .iter()
            .map(|h| (h.word, h.freq))
            .collect::<Vec<_>>(),
        dict.lookup_jianpin("nh", 3)
            .iter()
            .map(|h| (h.word, h.freq))
            .collect::<Vec<_>>()
    );
    Ok(())
}

/// 按词典单字读音表对无撇号 `pinyin_key` 做精确音节对齐回溯（解决 xi'an / chang'e 等多义切分）
fn recover_segmented_pinyin(
    word: &str,
    pinyin_key: &str,
    char_syls: &FxHashMap<char, Vec<&'static str>>,
    syl_tbl: &SyllableTable,
) -> String {
    let chars: Vec<char> = word.chars().collect();
    if chars.is_empty() || chars.len() > 12 {
        return String::new();
    }
    fn dfs<'a>(
        chars: &[char],
        idx: usize,
        rest: &str,
        char_syls: &FxHashMap<char, Vec<&'static str>>,
        path: &mut Vec<&'static str>,
    ) -> bool {
        if idx == chars.len() {
            return rest.is_empty();
        }
        if rest.is_empty() {
            return false;
        }
        let Some(cands) = char_syls.get(&chars[idx]) else {
            return false;
        };
        for &syl in cands {
            if let Some(next_rest) = rest.strip_prefix(syl) {
                path.push(syl);
                if dfs(chars, idx + 1, next_rest, char_syls, path) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }
    let mut path = Vec::with_capacity(chars.len());
    if dfs(&chars, 0, pinyin_key, char_syls, &mut path) {
        return path.join("'");
    }
    if let Some(segs) = syl_tbl.segment_min_syllables(pinyin_key) {
        if segs.len() == chars.len() {
            return segs.join("'");
        }
    }
    String::new()
}

/// 语料校准重编模式：无损导出原 `.tjdict` 全部 12 个 Section，
/// 注入现代语料校准词频（含多音字占比保护）、清除统计识别的碎片整词，
/// 精确恢复缺失的 `segmented_pinyin` 并按校准词频重建全拼与简拼索引。
fn run_calibrate_dict(
    base_path: &Path,
    word_freq_path: &Path,
    char_freq_path: &Path,
    out_path: &Path,
) -> Result<()> {
    let t0 = Instant::now();
    println!(
        "[calibrate] base={} word_freq={} char_freq={}",
        base_path.display(),
        word_freq_path.display(),
        char_freq_path.display()
    );

    // 1. 加载词组校准词频与碎片标记
    let mut word_cal: FxHashMap<String, (u32, bool)> = FxHashMap::default();
    {
        let raw = fs::read_to_string(word_freq_path)
            .with_context(|| format!("failed to read {}", word_freq_path.display()))?;
        for line in raw.lines().skip(1) {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 9 {
                continue;
            }
            let word = cols[0];
            let mapped: u32 = cols[2].parse().unwrap_or(0);
            let flags = cols[8];
            let is_frag = mapped == 0 || flags.contains("FRAG_");
            word_cal.insert(word.to_string(), (mapped, is_frag));
        }
    }
    // 2. 加载单字校准词频
    let mut char_cal: FxHashMap<String, u32> = FxHashMap::default();
    if char_freq_path.exists() {
        let raw = fs::read_to_string(char_freq_path)
            .with_context(|| format!("failed to read {}", char_freq_path.display()))?;
        for line in raw.lines().skip(1) {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 3 {
                continue;
            }
            if let Ok(mapped) = cols[2].parse::<u32>() {
                char_cal.insert(cols[0].to_string(), mapped);
            }
        }
    }
    println!(
        "[calibrate] loaded tables: word_cal={}, char_cal={} ({:.2}s)",
        word_cal.len(),
        char_cal.len(),
        t0.elapsed().as_secs_f64()
    );

    // 3. 无损导出原词典全部通道
    let base_dict = TjDict::open(base_path, false)
        .with_context(|| format!("failed to open {}", base_path.display()))?;
    let mut input = base_dict.export_build_input();
    let syl_tbl = SyllableTable::global();

    // 构建单字合法读音表（按原单字频降序，用于恢复精确 segmented_pinyin 与多音字比例保护）
    let mut max_char_orig: FxHashMap<String, u32> = FxHashMap::default();
    let mut char_syl_pairs: FxHashMap<char, Vec<(&'static str, u32)>> = FxHashMap::default();
    for c in &input.chars {
        let e = max_char_orig.entry(c.word.clone()).or_insert(0);
        if c.freq > *e {
            *e = c.freq;
        }
        if let Some(ch) = c.word.chars().next() {
            if c.word.chars().count() == 1 {
                let s = c.syllable.as_str();
                if !s.is_empty() {
                    char_syl_pairs.entry(ch).or_default().push((s, c.freq));
                }
            }
        }
    }
    let mut char_syls: FxHashMap<char, Vec<&'static str>> =
        FxHashMap::with_capacity_and_hasher(char_syl_pairs.len(), Default::default());
    for (ch, mut pairs) in char_syl_pairs {
        pairs.sort_by(|a, b| b.1.cmp(&a.1));
        pairs.dedup_by(|a, b| a.0 == b.0);
        char_syls.insert(ch, pairs.into_iter().map(|(s, _)| s).collect());
    }

    // 4. 校准单字频（严格保留多音字主/次读音相对比例）
    let mut chars_calibrated = 0usize;
    for c in &mut input.chars {
        if let Some(&cal_f) = char_cal.get(&c.word) {
            let max_orig = max_char_orig.get(&c.word).copied().unwrap_or(c.freq).max(1);
            let ratio = (c.freq as f64 / max_orig as f64).clamp(0.0, 1.0);
            c.freq = ((cal_f as f64) * ratio).round().clamp(5.0, 80_000_000.0) as u32;
            chars_calibrated += 1;
        }
    }

    // 5. 校准词组词频、过滤统计碎片整词、精确恢复缺失 segmented_pinyin
    let orig_phrases = input.phrases.len();
    let mut frags_removed = 0usize;
    let mut phrases_calibrated = 0usize;
    let mut seg_recovered = 0usize;
    let mut kept_phrases = Vec::with_capacity(orig_phrases);
    for mut p in input.phrases {
        if let Some(&(mapped, is_frag)) = word_cal.get(&p.word) {
            if is_frag {
                frags_removed += 1;
                continue;
            }
            p.freq = mapped;
            phrases_calibrated += 1;
        }
        if p.segmented_pinyin.is_empty() && p.freq >= 150 {
            let rec = recover_segmented_pinyin(&p.word, &p.pinyin_key, &char_syls, syl_tbl);
            if !rec.is_empty() {
                p.segmented_pinyin = rec;
                seg_recovered += 1;
            }
        }
        kept_phrases.push(p);
    }
    input.phrases = kept_phrases;

    // 5.1 注入人工现代词表中“原词典不存在”的新词（MODERN_PATCH 行由 recompute 脚本写入 TSV）。
    // 增量校准模式以旧 tjdict 为底，没有这一步时新增到 modern_cn.dict.yaml 的词不会进入词典。
    let modern_dict_path = word_freq_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("dicts")
        .join("modern_cn.dict.yaml");
    let mut modern_injected = 0usize;
    if modern_dict_path.exists() {
        let modern_entries = rime_yaml::parse_rime_phrase_dict(&modern_dict_path, 35_000)?;
        let mut existing: FxHashSet<String> = input.phrases.iter().map(|p| p.word.clone()).collect();
        for e in modern_entries {
            if existing.contains(&e.word) {
                continue;
            }
            let Some(&(mapped, is_frag)) = word_cal.get(&e.word) else {
                continue;
            };
            if is_frag || mapped == 0 {
                continue;
            }
            existing.insert(e.word.clone());
            input.phrases.push(RawPhraseItem {
                pinyin_key: e.pinyin_key,
                segmented_pinyin: e.segmented_pinyin,
                word: e.word,
                freq: mapped,
                flags: WordFlags::COMMON,
                syl_count: e.syl_count,
            });
            modern_injected += 1;
        }
    }

    // 长简拼保留 32 项。构建器为两字母和三字母索引分别保留 128 和 64 项。
    input.max_entries_per_jianpin = 32;
    input.min_jianpin_freq = 300;

    println!(
        "[calibrate] chars_cal={}, phrases {} -> {} (cal={}, frags_rm={}, seg_recovered={}, modern_injected={}) ({:.2}s)",
        chars_calibrated,
        orig_phrases,
        input.phrases.len(),
        phrases_calibrated,
        frags_removed,
        seg_recovered,
        modern_injected,
        t0.elapsed().as_secs_f64()
    );

    // 6. 原子写出并校验关键探针
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = out_path.with_extension("tjdict.tmp");
    let build_t = Instant::now();
    let bytes = DictBuilder::write_to_file(input, &tmp)
        .with_context(|| format!("failed to write {}", tmp.display()))?;
    drop(base_dict);
    fs::rename(&tmp, out_path)?;
    println!(
        "[calibrate] wrote {} ({:.2} MiB) in {:.2}s (total {:.2}s)",
        out_path.display(),
        bytes as f64 / (1024.0 * 1024.0),
        build_t.elapsed().as_secs_f64(),
        t0.elapsed().as_secs_f64()
    );

    let dict = TjDict::open(out_path, false)?;
    println!(
        "[verify] total_entries={}, nihaoxiao={:?}",
        dict.total_entries,
        dict.lookup_phrase("nihaoxiao", 5)
            .iter()
            .map(|h| (h.word, h.freq))
            .collect::<Vec<_>>()
    );
    println!(
        "[verify] jp 'dmx' top15 = {:?}",
        dict.lookup_jianpin("dmx", 15)
            .iter()
            .map(|h| (h.word, h.pinyin, h.freq))
            .collect::<Vec<_>>()
    );
    println!(
        "[verify] jp 'xa' top8 = {:?}",
        dict.lookup_jianpin("xa", 8)
            .iter()
            .map(|h| (h.word, h.pinyin, h.freq))
            .collect::<Vec<_>>()
    );
    Ok(())
}

fn main() -> Result<()> {
    let t0 = Instant::now();
    let args: Vec<String> = std::env::args().collect();

    if args.get(1).is_some_and(|arg| arg == "--public") {
        anyhow::ensure!(args.len() == 5, "usage: --public <rime-inputs> <data> <output>");
        return public::compile(Path::new(&args[2]), Path::new(&args[3]), Path::new(&args[4]));
    }

    if args.len() >= 6 && args[1] == "--calibrate-dict" {
        return run_calibrate_dict(
            Path::new(&args[2]),
            Path::new(&args[3]),
            Path::new(&args[4]),
            Path::new(&args[5]),
        );
    }
    if args.len() >= 5 && args[1] == "--merge-base" {
        return run_merge_base(
            Path::new(&args[2]),
            Path::new(&args[3]),
            Path::new(&args[4]),
        );
    }
    if args.len() >= 4 && args[1] == "--rebuild-existing" {
        let src = Path::new(&args[2]);
        let dst = Path::new(&args[3]);
        let old_dict = TjDict::open(src, false)
            .with_context(|| format!("failed to open {}", src.display()))?;
        let mut input = old_dict.export_build_input();
        input.max_entries_per_jianpin = 32;
        let tmp = dst.with_extension("tjdict.tmp");
        let bytes = DictBuilder::write_to_file(input, &tmp)
            .with_context(|| format!("failed to write {}", tmp.display()))?;
        drop(old_dict);
        fs::rename(&tmp, dst)?;
        println!(
            "[compiler] rebuilt {} ({:.2} MiB) in {:.2}s",
            dst.display(),
            bytes as f64 / (1024.0 * 1024.0),
            t0.elapsed().as_secs_f64()
        );
        return Ok(());
    }

    let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    // 默认路径指向工作区根目录下的既有资产
    let workspace_root = if args.len() >= 2 {
        PathBuf::from(&args[1])
    } else {
        project_root
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    };
    let out_path = if args.len() >= 3 {
        PathBuf::from(&args[2])
    } else {
        project_root.join("data").join("tongjia.tjdict")
    };

    let dict_dir = workspace_root.join(r"tongjia-ime\data\dictionary\runtime");
    let legacy_ndict = workspace_root.join(r"tongjia-ime\data\dictionary\legacy\core-backup-20260831.ndict");
    let triage_path = workspace_root.join(r"tongjia-ime\docs\audits\CYIME_FREQ_TRIAGE_2026-11-29.tsv");
    let single_gap_path = workspace_root.join(r"tongjia-ime\docs\audits\DICTIONARY_SINGLE_CHAR_GAPS_2026-11-29.tsv");
    let gram_path = workspace_root.join(r"tongjia-ime\data\language\tons.gram");

    println!("[compiler] workspace = {}", workspace_root.display());
    let syl_tbl = SyllableTable::global();

    // 1. 读取 CyIME 词频校准表
    let triage = load_cyime_triage(&triage_path)?;
    println!(
        "[compiler] loaded CyIME triage: zero_fill={}, over_cap={}, underweight={}",
        triage.zero_fill.len(),
        triage.over_cap.len(),
        triage.underweight.len()
    );

    // 2. 提取主库 tons.ndict
    let tons_path = dict_dir.join("tons.ndict");
    let tons_records = ndict::extract_ndict(&tons_path)?;
    println!(
        "[compiler] extracted tons.ndict: {} records in {:.2}s",
        tons_records.len(),
        t0.elapsed().as_secs_f64()
    );

    // 统计对称词（解决 CyIME 语料里 他 > 她 的性别偏置：如 他在 vs 她在, 给他 vs 给她）
    let mut zero_fill_adjusted = triage.zero_fill.clone();
    let ta_words: Vec<String> = zero_fill_adjusted
        .keys()
        .filter(|w| w.contains('他'))
        .cloned()
        .collect();
    for w_male in ta_words {
        let w_female = w_male.replace('他', "她");
        let f_m = *zero_fill_adjusted.get(&w_male).unwrap_or(&0);
        let f_f = *zero_fill_adjusted.get(&w_female).unwrap_or(&0);
        if f_m > 0 && f_f > 0 {
            // 取几何均值并略微收敛，避免强男性偏置压倒上下文中的“她”
            let balanced = ((f_m as f64) * (f_f as f64)).sqrt().round() as u32;
            zero_fill_adjusted.insert(w_male, balanced.min(40_000));
            zero_fill_adjusted.insert(w_female, balanced.min(40_000));
        }
    }
    // 明确保护高频两字缩写“你好”不被 0 频回填词“你还”超过
    if let Some(f) = zero_fill_adjusted.get_mut("你还") {
        *f = (*f).min(120_000);
    }

    let mut build_input = DictBuildInput {
        max_entries_per_jianpin: 32,
        min_jianpin_freq: 300,
        ..Default::default()
    };

    let mut char_seen: FxHashSet<(u16, String)> = FxHashSet::default();
    let mut zero_dropped = 0usize;
    let mut zero_restored = 0usize;
    let mut over_capped = 0usize;
    let mut under_boosted = 0usize;

    for rec in tons_records {
        if is_tombstone(&rec.key, &rec.word) || is_known_junk_phrase(&rec.key, &rec.word) {
            continue;
        }
        let char_count = rec.word.chars().count();
        let mut freq = rec.freq;

        // 单字走独立 CharIndex 通道（同时不挤占词组预算！）
        if char_count == 1 {
            let canon = canonicalize_syllable(&rec.key);
            if let Some(sid) = syl_tbl.lookup(canon) {
                let adj_freq = freq.max(100);
                char_seen.insert((sid.0, rec.word.clone()));
                build_input.chars.push(RawCharItem {
                    syllable: sid,
                    word: rec.word,
                    freq: adj_freq,
                    flags: WordFlags::COMMON,
                });
            }
            continue;
        }

        // 多字词频治理：
        if freq == 0 {
            // 仅恢复 CyIME 证实有真实口语权重的词；其余 7 万+ 模板伪词彻底剔除！
            if let Some(&mapped) = zero_fill_adjusted.get(&rec.word) {
                // 使用温和阻尼缩放，避免新建词猛冲抢夺既有 Beam 平衡
                freq = (mapped as f64 * 0.55).round().max(1200.0) as u32;
                zero_restored += 1;
            } else {
                zero_dropped += 1;
                continue;
            }
        } else {
            // 压平通胀 X的Y 短语（仅对 3 字以上过估短语或明确 over_cap 条目）
            if let Some(&cap) = triage.over_cap.get(&rec.word) {
                if freq > cap.saturating_mul(3) {
                    // 阻尼压频，保留合理基础但消除百倍通胀
                    let target = ((freq as f64).powf(0.45) * (cap.max(500) as f64).powf(0.55))
                        .round() as u32;
                    freq = target.max(1500);
                    over_capped += 1;
                }
            }
            // 抬升明显欠估的高频日常口语词（哈哈/好的/谢谢/是的等）
            if let Some(&boost) = triage.underweight.get(&rec.word) {
                if boost > freq {
                    let target = ((freq as f64) * (boost as f64)).sqrt().round() as u32;
                    freq = target.max(freq);
                    under_boosted += 1;
                }
            }
        }

        // 估算音节切分（用于准确建简拼表）
        let (seg_py, syl_cnt) = match syl_tbl.segment_min_syllables(&rec.key) {
            Some(segs) => {
                let cnt = segs.len().min(255) as u8;
                (segs.join("'"), cnt)
            }
            None => (String::new(), char_count.min(255) as u8),
        };

        build_input.phrases.push(RawPhraseItem {
            pinyin_key: rec.key,
            segmented_pinyin: seg_py,
            word: rec.word,
            freq,
            flags: WordFlags::COMMON,
            syl_count: syl_cnt,
        });
    }

    println!(
        "[compiler] tons cleaned: zero_restored={}, zero_dropped={}, over_capped={}, under_boosted={}",
        zero_restored, zero_dropped, over_capped, under_boosted
    );

    // 3. 补全 8105 / GB2312 单字通道（从 single_gap TSV + legacy core-backup 提取全部 11,500+ 单字！）
    let mut legacy_chars_added = 0usize;
    if single_gap_path.exists() {
        let content = fs::read_to_string(&single_gap_path)?;
        for line in content.lines().skip(1) {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 4 {
                continue;
            }
            let ch = cols[0].trim();
            let py = canonicalize_syllable(cols[1].trim());
            let suggested: u32 = cols[3].trim().parse().unwrap_or(3000);
            if let Some(sid) = syl_tbl.lookup(py) {
                // single_gap 补字仅填补缺失/极低频字，温和封顶在 1200 以免挤压一级常用字首屏
                char_seen.insert((sid.0, ch.to_string()));
                build_input.chars.push(RawCharItem {
                    syllable: sid,
                    word: ch.to_string(),
                    freq: suggested.clamp(50, 1200),
                    flags: WordFlags::COMMON,
                });
                legacy_chars_added += 1;
            }
        }
    }
    // 补上审计指出的唯一缺音字 "岿 -> kui"
    if let Some(sid) = syl_tbl.lookup("kui") {
        if char_seen.insert((sid.0, "岿".to_string())) {
            build_input.chars.push(RawCharItem {
                syllable: sid,
                word: "岿".to_string(),
                freq: 600,
                flags: WordFlags::COMMON,
            });
        }
    }
    // 从 legacy 208万库补齐所有剩余单字（覆盖 11,500+ CJK 汉字，永不缺字；
    // 仅兜底生僻/异体字，词频严格压在 [5, 80]，绝不污染常用字前排！）
    if legacy_ndict.exists() {
        let legacy_records = ndict::extract_ndict(&legacy_ndict)?;
        for rec in legacy_records {
            if rec.word.chars().count() != 1 || is_tombstone(&rec.key, &rec.word) {
                continue;
            }
            let canon = canonicalize_syllable(&rec.key);
            if let Some(sid) = syl_tbl.lookup(canon) {
                if char_seen.insert((sid.0, rec.word.clone())) {
                    build_input.chars.push(RawCharItem {
                        syllable: sid,
                        word: rec.word,
                        freq: (rec.freq / 100).clamp(5, 80),
                        flags: WordFlags::COMMON,
                    });
                    legacy_chars_added += 1;
                }
            }
        }
    }

    // 3.5 现代词组构词活力反哺单字排序（零硬编码）：
    // 聚合 148 万条现代词组中每个 (音节, 汉字) 的加权构词总频，修正 tons.ndict 中
    // 诸如 yi(以>一)、xiao(哮/啸>笑/校)、er(而>>二) 等单字先验失真，同时保留高频虚词/助词首屏地位！
    {
        let mut char_phrase_mass: FxHashMap<(u16, char), u64> = FxHashMap::default();
        for ph in &build_input.phrases {
            if ph.freq < 100 || ph.segmented_pinyin.is_empty() {
                continue;
            }
            let syls: Vec<&str> = ph.segmented_pinyin.split('\'').collect();
            let chs: Vec<char> = ph.word.chars().collect();
            if syls.len() != chs.len() {
                continue;
            }
            for (s, c) in syls.into_iter().zip(chs.into_iter()) {
                if let Some(sid) = syl_tbl.lookup(canonicalize_syllable(s)) {
                    *char_phrase_mass.entry((sid.0, c)).or_insert(0) += ph.freq as u64;
                }
            }
        }
        for item in &mut build_input.chars {
            if let Some(ch) = item.word.chars().next() {
                let mass = char_phrase_mass.get(&(item.syllable.0, ch)).copied().unwrap_or(0);
                if mass > 0 {
                    // 构词活力按温和比例融合（取 max(orig, orig*0.65 + mass*0.35)，压制无构词的生僻/繁体字）
                    let blended = ((item.freq as f64) * 0.65 + (mass as f64) * 0.35)
                        .min(u32::MAX as f64) as u32;
                    item.freq = item.freq.max(blended);
                } else if item.freq > 200 && item.freq <= 5000 {
                    // 在 148 万现代词组里完全零构词却占 200..5000 中频的冷门/古体字温和降权
                    item.freq = (item.freq / 10).max(20);
                }
            }
        }
    }
    println!(
        "[compiler] single-char channel total={}, newly_filled_from_audit_and_legacy={}",
        build_input.chars.len(),
        legacy_chars_added
    );

    // 4. 合并 tech.ndict（只保留 WordFlags::TECH 标签，绝不让类别码暴涨词频）
    let tech_path = dict_dir.join("tech.ndict");
    if tech_path.exists() {
        let tech_records = ndict::extract_ndict(&tech_path)?;
        let mut tech_added = 0usize;
        for rec in tech_records {
            if rec.word.chars().count() <= 1 || rec.freq == 0 {
                continue;
            }
            let (seg_py, syl_cnt) = match syl_tbl.segment_min_syllables(&rec.key) {
                Some(segs) => (segs.join("'"), segs.len().min(255) as u8),
                None => (String::new(), rec.word.chars().count().min(255) as u8),
            };
            // tech 独有词给温和合理词频，重叠词由 DictBuilder 取最大值且不注水
            let moderated_freq = rec.freq.min(50_000);
            build_input.phrases.push(RawPhraseItem {
                pinyin_key: rec.key,
                segmented_pinyin: seg_py,
                word: rec.word,
                freq: moderated_freq,
                flags: WordFlags::TECH,
                syl_count: syl_cnt,
            });
            tech_added += 1;
        }
        println!("[compiler] merged tech.ndict: {} records", tech_added);
    }

    // 4.5 融合开源雾凇拼音 rime-ice（GPL-3.0，193万精校现代词库 + 古诗词/成语 + 25亿语料8105单字 + 41448扩展单字）
    // 同时支持任意外部 Rime `.dict.yaml` 词库目录扩展，彻底摆脱黑盒 .ndict 束缚！
    let rime_ice_dir = workspace_root.join(".tmp").join("_rimeice_full").join("rime-ice-main");
    if rime_ice_dir.exists() {
        let cn_dir = rime_ice_dir.join("cn_dicts");
        let en_dir = rime_ice_dir.join("en_dicts");

        let mut existing_phrases: FxHashSet<(String, String)> = build_input
            .phrases
            .iter()
            .map(|p| (p.pinyin_key.clone(), p.word.clone()))
            .collect();

        // 4.5.1 8105.dict.yaml（25亿语料标准单字频）+ 41448.dict.yaml（扩展生僻字）
        let p8105 = cn_dir.join("8105.dict.yaml");
        let mut primary_char_map: FxHashMap<char, (String, u32)> = FxHashMap::default();
        if p8105.exists() {
            let chars_8105 = rime_yaml::parse_rime_char_dict(&p8105, 50)?;
            primary_char_map = rime_yaml::build_primary_char_pinyin_map(&chars_8105);
            let mut added_8105 = 0usize;
            for c in chars_8105 {
                if is_tombstone(c.syllable.as_str(), &c.word) {
                    continue;
                }
                // 25 亿语料权重保守缩放，仅用于补全 tons 缺失字/读音，绝不压过已校准高频常用字
                let scaled = (c.freq / 80).clamp(15, 20_000);
                if char_seen.insert((c.syllable.0, c.word.clone())) {
                    build_input.chars.push(RawCharItem {
                        syllable: c.syllable,
                        word: c.word,
                        freq: scaled,
                        flags: WordFlags::COMMON,
                    });
                    added_8105 += 1;
                }
            }
            println!("[compiler] merged rime-ice 8105.dict.yaml: newly_added={}", added_8105);
        }
        let p41448 = cn_dir.join("41448.dict.yaml");
        if p41448.exists() {
            let chars_ext = rime_yaml::parse_rime_char_dict(&p41448, 10)?;
            let mut added_ext = 0usize;
            for c in chars_ext {
                if is_tombstone(c.syllable.as_str(), &c.word) {
                    continue;
                }
                if char_seen.insert((c.syllable.0, c.word.clone())) {
                    build_input.chars.push(RawCharItem {
                        syllable: c.syllable,
                        word: c.word,
                        freq: c.freq.clamp(5, 40),
                        flags: WordFlags::COMMON,
                    });
                    added_ext += 1;
                }
            }
            println!("[compiler] merged rime-ice 41448.dict.yaml: newly_added={}", added_ext);
        }

        // 4.5.2 base.dict.yaml / ext.dict.yaml / others.dict.yaml（带人工精校拼音）
        // 关键原则：tons.ndict 对已存在词条保持权威（已与 tons.gram 及口语评测深度校准），
        // rime-ice 仅做缺词补全并按语料量级分层平滑缩放，避免平台封顶压平词频梯度！
        for (fname, default_w, div, floor_w, cap_w) in [
            ("base.dict.yaml", 200u32, 12u32, 240u32, 28_000u32),
            ("others.dict.yaml", 300u32, 8u32, 200u32, 10_000u32),
            ("ext.dict.yaml", 100u32, 12u32, 90u32, 3_500u32),
        ] {
            let fpath = cn_dir.join(fname);
            if !fpath.exists() {
                continue;
            }
            let entries = rime_yaml::parse_rime_phrase_dict(&fpath, default_w)?;
            let mut added = 0usize;
            for e in entries {
                if is_known_junk_phrase(&e.pinyin_key, &e.word) {
                    continue;
                }
                if existing_phrases.insert((e.pinyin_key.clone(), e.word.clone())) {
                    let freq = (e.freq / div).clamp(floor_w, cap_w);
                    build_input.phrases.push(RawPhraseItem {
                        pinyin_key: e.pinyin_key,
                        segmented_pinyin: e.segmented_pinyin,
                        word: e.word,
                        freq,
                        flags: WordFlags::COMMON,
                        syl_count: e.syl_count,
                    });
                    added += 1;
                }
            }
            println!("[compiler] merged rime-ice {}: newly_added={}", fname, added);
        }

        // 4.5.3 tencent.dict.yaml（98万三字及以上现代词，按 8105 主音自动注音补缺）
        let p_tencent = cn_dir.join("tencent.dict.yaml");
        if p_tencent.exists() && !primary_char_map.is_empty() {
            let entries = rime_yaml::parse_rime_word_only_dict(&p_tencent, &primary_char_map, 100)?;
            let mut added = 0usize;
            for e in entries {
                if existing_phrases.insert((e.pinyin_key.clone(), e.word.clone())) {
                    build_input.phrases.push(RawPhraseItem {
                        pinyin_key: e.pinyin_key,
                        segmented_pinyin: e.segmented_pinyin,
                        word: e.word,
                        freq: (e.freq / 12).clamp(60, 1_500),
                        flags: WordFlags::COMMON,
                        syl_count: e.syl_count,
                    });
                    added += 1;
                }
            }
            println!("[compiler] merged rime-ice tencent.dict.yaml: newly_added={}", added);
        }

        // 4.5.4 雾凇精校英文词库 en.dict.yaml / en_ext.dict.yaml + 中英混输词表 cn_en.txt
        for fname in ["en.dict.yaml", "en_ext.dict.yaml"] {
            let fpath = en_dir.join(fname);
            if fpath.exists() {
                let items = rime_yaml::parse_rime_english_dict(&fpath)?;
                let cnt = items.len();
                for (lower, display, freq) in items {
                    build_input.english.push(RawEnglishItem {
                        lower,
                        display,
                        freq,
                    });
                }
                println!("[compiler] merged rime-ice {}: {} entries", fname, cnt);
            }
        }
        let p_cn_en = en_dir.join("cn_en.txt");
        if p_cn_en.exists() {
            let items = rime_yaml::parse_rime_cn_en_dict(&p_cn_en)?;
            let cnt = items.len();
            for (lower, display, freq) in items {
                build_input.english.push(RawEnglishItem {
                    lower,
                    display,
                    freq,
                });
            }
            println!("[compiler] merged rime-ice en_dicts/cn_en.txt: {} entries", cnt);
        }
    }

    // 5. 合并 en_case.ndict（英文一等通道，保留标准大小写）
    let en_path = dict_dir.join("en_case.ndict");
    if en_path.exists() {
        let en_records = ndict::extract_ndict(&en_path)?;
        for rec in en_records {
            // 仅保留纯 ASCII 字母英文词，剔除带尾句点/符号的脏缩略词（如 no. / mr.）
            if rec.key.len() < 2
                || !rec.key.bytes().all(|b| b.is_ascii_alphabetic())
                || !rec.word.bytes().all(|b| b.is_ascii_alphabetic())
            {
                continue;
            }
            build_input.english.push(RawEnglishItem {
                lower: rec.key,
                display: rec.word,
                freq: rec.freq.max(100),
            });
        }
        println!("[compiler] merged en_case.ndict: {} entries", build_input.english.len());
    }
    // 确保现代高频技术与日常英文词标准大小写
    for (display, freq) in [
        ("OK", 320_000),
        ("no", 220_000),
        ("hi", 200_000),
        ("UI", 200_000),
        ("UX", 160_000),
        ("PC", 200_000),
        ("VR", 160_000),
        ("ID", 200_000),
        ("IP", 200_000),
        ("VS", 180_000),
        ("Rust", 250_000),
        ("GitHub", 220_000),
        ("TypeScript", 200_000),
        ("JavaScript", 220_000),
        ("Python", 260_000),
        ("Docker", 180_000),
        ("Kubernetes", 120_000),
        ("API", 280_000),
        ("AI", 300_000),
        ("LLM", 180_000),
        ("Claude", 160_000),
        ("Gemini", 160_000),
        ("iPhone", 240_000),
        ("macOS", 180_000),
        ("Windows", 240_000),
        ("Linux", 220_000),
        ("WeChat", 200_000),
    ] {
        build_input.english.push(RawEnglishItem {
            lower: display.to_ascii_lowercase(),
            display: display.to_string(),
            freq,
        });
    }

    // 5.5 加载仓库自维护的现代与垂直分类词库（自动扫描 data/dicts/*.dict.yaml，按文件名确定性排序）
    // 规则：*_en.dict.yaml 走英文通道，其余 *.dict.yaml 全部走中文分类词库通道，方便持续增量维护
    let local_dicts_dir = out_path.parent().unwrap_or(&workspace_root).join("dicts");
    if local_dicts_dir.exists() {
        let mut dict_files: Vec<PathBuf> = fs::read_dir(&local_dicts_dir)?
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| {
                p.is_file()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with(".dict.yaml"))
            })
            .collect();
        dict_files.sort();

        for dpath in dict_files {
            let fname = dpath
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown.dict.yaml");
            if fname.ends_with("_en.dict.yaml") {
                let items = rime_yaml::parse_rime_english_dict(&dpath)?;
                let cnt = items.len();
                for (lower, display, freq) in items {
                    build_input.english.push(RawEnglishItem {
                        lower,
                        display,
                        freq,
                    });
                }
                println!("[compiler] merged {}: {} entries", fname, cnt);
            } else {
                let is_cat_dict = fname.starts_with("cat_");
                let entries = rime_yaml::parse_rime_phrase_dict(&dpath, 35_000)?;
                let cnt = entries.len();
                for e in entries {
                    // 分类专名词库按字长分级封顶，保证全拼与 4+ 字简拼稳居 Top-1，
                    // 同时绝不在 2~3 字母日常高频简拼（如 sd/dr/bjt）中挤占基础常用词
                    let adj_freq = if is_cat_dict {
                        match e.word.chars().count() {
                            0..=2 => e.freq.min(5_500),
                            3 => e.freq.min(9_500),
                            _ => e.freq.min(18_000),
                        }
                    } else {
                        e.freq
                    };
                    build_input.phrases.push(RawPhraseItem {
                        pinyin_key: e.pinyin_key,
                        segmented_pinyin: e.segmented_pinyin,
                        word: e.word,
                        freq: adj_freq,
                        flags: WordFlags::COMMON,
                        syl_count: e.syl_count,
                    });
                }
                println!("[compiler] merged {}: {} entries", fname, cnt);
            }
        }
    }

    // 6. Emoji / 符号 / 颜文字（精选内置高频 Emoji + 仓库自维护 emoji_kaomoji_symbols.txt + 雾凇 opencc/emoji.txt）
    build_input.symbols = builtin_symbols();
    let symbols_map_path = local_dicts_dir.join("emoji_kaomoji_symbols.txt");
    if symbols_map_path.exists() {
        if let Ok(content) = fs::read_to_string(&symbols_map_path) {
            let mut cnt = 0usize;
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let cols: Vec<&str> = trimmed.split('\t').collect();
                if cols.len() >= 2 {
                    let trigger = cols[0].trim();
                    let symbol = cols[1].trim();
                    let freq: u32 = cols
                        .get(2)
                        .and_then(|s| s.trim().parse().ok())
                        .unwrap_or(2000);
                    if !trigger.is_empty() && !symbol.is_empty() {
                        build_input.symbols.push(tj_dict::RawSymbolItem {
                            trigger: trigger.to_string(),
                            symbol: symbol.to_string(),
                            freq,
                        });
                        cnt += 1;
                    }
                }
            }
            println!("[compiler] merged emoji_kaomoji_symbols.txt: {} entries", cnt);
        }
    }
    let p_emoji = rime_ice_dir.join("opencc").join("emoji.txt");
    if p_emoji.exists() {
        let emojis = rime_yaml::parse_rime_emoji_dict(&p_emoji)?;
        let cnt = emojis.len();
        for (trigger, symbol, freq) in emojis {
            build_input.symbols.push(tj_dict::RawSymbolItem {
                trigger,
                symbol,
                freq,
            });
        }
        println!("[compiler] merged rime-ice opencc/emoji.txt: {} entries", cnt);
    }

    // 6.5 全量词组质量大清洗（精审高频同音错字 + 34.9 万基准词表助词碎片清洗 + 低频 3+ 字同音错字自动清洗）
    let wordlist_path = workspace_root.join(r"tongjia-ime\data\corpus\zh_common\wordlist.txt");
    let ref_wordlist = load_reference_wordlist(&wordlist_path);
    let before_clean = build_input.phrases.len();
    let (junk_rm, frag_rm, low_typo_rm) =
        clean_merged_phrases(&mut build_input.phrases, &ref_wordlist);
    println!(
        "[compiler] quality cleanup (ref_wordlist={}): before={}, after={}, junk_rm={}, frag_rm={}, low_typo_rm={}",
        ref_wordlist.len(),
        before_clean,
        build_input.phrases.len(),
        junk_rm,
        frag_rm,
        low_typo_rm
    );

    // 7. 写出零拷贝 .tjdict
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let build_t = Instant::now();
    let bytes_written = DictBuilder::write_to_file(build_input, &out_path)
        .with_context(|| format!("failed to write {}", out_path.display()))?;
    println!(
        "[compiler] built {} ({:.2} MiB) in {:.2}s",
        out_path.display(),
        bytes_written as f64 / (1024.0 * 1024.0),
        build_t.elapsed().as_secs_f64()
    );

    // 8. 验证零拷贝冷启动与关键探针
    let open_t = Instant::now();
    let dict = TjDict::open(&out_path, false)?;
    println!(
        "[verify] TjDict::open (mmap, zero-copy) took {:.3} ms, total_entries={}",
        open_t.elapsed().as_secs_f64() * 1000.0,
        dict.total_entries
    );
    let qi = dict.lookup_chars(syl_tbl.lookup("qi").unwrap(), 30);
    let shi = dict.lookup_chars(syl_tbl.lookup("shi").unwrap(), 30);
    println!(
        "[verify] qi single chars: total={}, has '期'={}",
        dict.char_count(syl_tbl.lookup("qi").unwrap()),
        qi.iter().any(|c| c.word == "期")
    );
    println!(
        "[verify] shi single chars: total={}, has '石'={}, has '似'={}, has '驶'={}",
        dict.char_count(syl_tbl.lookup("shi").unwrap()),
        shi.iter().any(|c| c.word == "石"),
        shi.iter().any(|c| c.word == "似"),
        shi.iter().any(|c| c.word == "驶")
    );
    println!(
        "[verify] jianpin 'nh' -> {:?}",
        dict.lookup_jianpin("nh", 5)
            .iter()
            .map(|h| (h.word, h.freq))
            .collect::<Vec<_>>()
    );
    println!(
        "[verify] jianpin 'bjtq' -> {:?}",
        dict.lookup_jianpin("bjtq", 5)
            .iter()
            .map(|h| (h.word, h.freq))
            .collect::<Vec<_>>()
    );

    // 9. 验证 tons.gram 零拷贝加载与 BOS/EOS 探测
    if gram_path.exists() {
        let lm_t = Instant::now();
        let lm = GramLm::open(&gram_path)?;
        println!(
            "[verify] GramLm::open (mmap) took {:.3} ms, units={}, has_bos_marker={}",
            lm_t.elapsed().as_secs_f64() * 1000.0,
            lm.unit_count(),
            lm.has_bos_marker()
        );
        println!(
            "[verify] LM '机场'+'吧'={:.3} vs '机场'+'把'={:.3} | EOS '机场'+'吧'={:.3} vs '机场'+'把'={:.3}",
            lm.query_collocation("去机场", "吧"),
            lm.query_collocation("去机场", "把"),
            lm.transition_score("去机场", "吧", tj_core::PositionRole::Eos),
            lm.transition_score("去机场", "把", tj_core::PositionRole::Eos),
        );
    }

    println!("[compiler] total elapsed: {:.2}s", t0.elapsed().as_secs_f64());
    Ok(())
}
