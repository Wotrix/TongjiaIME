use anyhow::Result;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tj_core::EngineConfig;
use tj_dict::TjDict;
use tj_lm::{GramLm, NeuralBudgetPolicy, NeuralReranker};
use tj_session::InputSession;
use tj_userdb::UserDb;

mod personal;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SuiteSnapshot {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pool_hits: Option<usize>,
    total: usize,
    top1: usize,
    top1_pct: f64,
    recall8: usize,
    recall8_pct: f64,
    mrr: f64,
    avg_ms: f64,
    p95_ms: f64,
    #[serde(default)]
    p99_ms: f64,
}

#[derive(Default)]
struct LenBucketStats {
    total: usize,
    top1: usize,
    recall8: usize,
    latencies_ms: Vec<f64>,
}

impl LenBucketStats {
    fn record(&mut self, hit1: bool, hit8: bool, ms: f64) {
        self.total += 1;
        if hit1 {
            self.top1 += 1;
        }
        if hit8 {
            self.recall8 += 1;
        }
        self.latencies_ms.push(ms);
    }
}

fn len_bucket_idx(input_len: usize) -> usize {
    match input_len {
        0..=3 => 0,
        4..=8 => 1,
        9..=16 => 2,
        _ => 3,
    }
}

#[derive(Debug, Clone)]
struct EvalCase {
    input: String,
    gold: String,
    bucket: String,
    context: String,
}

// 保留界面上的实际槽位。功能入口有同名文字，按空格只会展开菜单。
fn is_text_candidate(c: &tj_core::Candidate) -> bool {
    tj_filter::vmode::parse_action_tag(c.comment.as_deref()).is_none()
}

struct SuiteStats {
    name: String,
    total: usize,
    top1: usize,
    top3: usize,
    page_hits: [usize; 3],
    pool_hits: usize,
    recall8: usize,
    mrr_sum: f64,
    latencies_ms: Vec<f64>,
    len_buckets: [LenBucketStats; 4],
    failures: Vec<(String, String, String, Option<usize>, String)>, // input, gold, got1, gold_rank, bucket
}

impl SuiteStats {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            total: 0,
            top1: 0,
            top3: 0,
            page_hits: [0; 3],
            pool_hits: 0,
            recall8: 0,
            mrr_sum: 0.0,
            latencies_ms: Vec::new(),
            len_buckets: Default::default(),
            failures: Vec::new(),
        }
    }

    fn record(&mut self, case: &EvalCase, cands: &[tj_core::Candidate], ms: f64) {
        self.total += 1;
        self.latencies_ms.push(ms);
        // 支持逗号分隔的多 gold 口径（如 304 集里的 "我们,我们的"）
        let golds: Vec<&str> = case.gold.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        let rank = cands.iter().position(|c| is_text_candidate(c) && golds.contains(&c.text.as_str()));
        let mut hit1 = false;
        let mut hit8 = false;
        if let Some(r) = rank {
            self.pool_hits += 1;
            for (hits, size) in self.page_hits.iter_mut().zip([5, 7, 9]) {
                *hits += usize::from(r < size);
            }
            if r == 0 {
                self.top1 += 1;
                hit1 = true;
            }
            if r < 3 {
                self.top3 += 1;
            }
            if r < 8 {
                self.recall8 += 1;
                hit8 = true;
            }
            self.mrr_sum += 1.0 / ((r + 1) as f64);
        }
        self.len_buckets[len_bucket_idx(case.input.len())].record(hit1, hit8, ms);
        if rank != Some(0) {
            let got1 = cands
                .first()
                .map(|c| if is_text_candidate(c) { c.text.clone() } else { format!("[菜单]{}", c.text) })
                .unwrap_or_else(|| "<EMPTY>".into());
            self.failures.push((
                case.input.clone(),
                case.gold.clone(),
                got1,
                rank.map(|r| r + 1),
                case.bucket.clone(),
            ));
        }
    }

    fn merge_len_buckets_into(&self, acc: &mut [LenBucketStats; 4]) {
        for i in 0..4 {
            acc[i].total += self.len_buckets[i].total;
            acc[i].top1 += self.len_buckets[i].top1;
            acc[i].recall8 += self.len_buckets[i].recall8;
            acc[i]
                .latencies_ms
                .extend_from_slice(&self.len_buckets[i].latencies_ms);
        }
    }

    fn print_summary(&mut self, show_failures: usize) {
        self.latencies_ms
            .sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let n = self.total.max(1);
        let avg_ms = self.latencies_ms.iter().sum::<f64>() / n as f64;
        let p50 = percentile(&self.latencies_ms, 0.50);
        let p95 = percentile(&self.latencies_ms, 0.95);
        let p99 = percentile(&self.latencies_ms, 0.99);
        let max_ms = self.latencies_ms.last().copied().unwrap_or(0.0);

        println!(
            "=== {:<24} | Top1: {:>3}/{:<3} ({:>5.1}%) | Top3: {:>3} | R@8: {:>3} ({:>5.1}%) | MRR: {:.4} | avg {:.2}ms p50 {:.2}ms p95 {:.2}ms p99 {:.2}ms max {:.2}ms ===",
            self.name,
            self.top1,
            self.total,
            (self.top1 as f64) * 100.0 / (n as f64),
            self.top3,
            self.recall8,
            (self.recall8 as f64) * 100.0 / (n as f64),
            self.mrr_sum / (n as f64),
            avg_ms,
            p50,
            p95,
            p99,
            max_ms
        );
        let [p5, p7, p9] = self.page_hits;
        println!("    R@5={p5}/{n} R@7={p7}/{n} R@9={p9}/{n} pool={}/{n}", self.pool_hits);
        if show_failures > 0 && !self.failures.is_empty() {
            for (inp, gold, got1, rk, bkt) in self.failures.iter().take(show_failures) {
                let rk_s = rk.map(|r| format!("#{r}")).unwrap_or_else(|| "OUT".into());
                println!("    [MISS {:>3}] {:<34} gold={:<14} got1={:<14} ({})", rk_s, inp, gold, got1, bkt);
            }
        }
    }

    fn to_snapshot(&self) -> SuiteSnapshot {
        let n = self.total.max(1) as f64;
        let avg_ms = self.latencies_ms.iter().sum::<f64>() / n;
        let p95_ms = percentile(&self.latencies_ms, 0.95);
        let p99_ms = percentile(&self.latencies_ms, 0.99);
        SuiteSnapshot {
            name: self.name.clone(),
            pool_hits: Some(self.pool_hits),
            total: self.total,
            top1: self.top1,
            top1_pct: (self.top1 as f64) * 100.0 / n,
            recall8: self.recall8,
            recall8_pct: (self.recall8 as f64) * 100.0 / n,
            mrr: self.mrr_sum / n,
            avg_ms,
            p95_ms,
            p99_ms,
        }
    }
}

#[test]
fn menu_labels_do_not_count_as_committed_text_or_shift_rank() {
    let menu = tj_filter::vmode::eval_datetime_shortcuts("sj", 2).pop().unwrap();
    let mut word = menu.clone();
    word.comment = None;
    let case = EvalCase {
        input: "sj".into(),
        gold: "时间".into(),
        bucket: "time".into(),
        context: String::new(),
    };
    let mut stats = SuiteStats::new("test");
    let mut candidates = vec![menu; 5];
    stats.record(&case, &candidates, 0.0);
    candidates.push(word);
    stats.record(&case, &candidates, 0.0);
    assert_eq!(stats.top1, 0);
    assert_eq!(stats.pool_hits, 1);
    assert_eq!(stats.page_hits, [0, 1, 1]);
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn load_tsv_cases(path: &Path, input_col: usize, gold_col: usize, bucket_col: Option<usize>) -> Vec<EvalCase> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        if cols.len() <= input_col.max(gold_col) {
            continue;
        }
        let inp = cols[input_col].trim();
        let gold = cols[gold_col].trim();
        if inp.is_empty() || gold.is_empty() || inp == "input" || inp == "pinyin" {
            continue;
        }
        let bucket = bucket_col
            .and_then(|i| cols.get(i))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| "default".into());
        out.push(EvalCase {
            input: inp.to_string(),
            gold: gold.to_string(),
            bucket,
            context: String::new(),
        });
    }
    out
}

/// 专项基准集：对标微信输入法实测（错拼 15 + 简拼混拼 15 + 单字缺口 10 + 句末语气词 10 + 中英混输 8）
fn build_specialist_suites() -> Vec<(&'static str, Vec<EvalCase>)> {
    let make = |rows: &[(&str, &str, &str)]| -> Vec<EvalCase> {
        rows.iter()
            .map(|(i, g, b)| EvalCase {
                input: (*i).into(),
                gold: (*g).into(),
                bucket: (*b).into(),
                context: String::new(),
            })
            .collect()
    };

    vec![
        (
            "WeType_SmartTypo_12",
            make(&[
                ("mihao", "你好", "sub"),
                ("xiazia", "下载", "swap"),
                ("niho", "你好", "del"),
                ("zheg", "这个", "del"),
                ("dans", "但是", "del"),
                ("dengln", "登录", "sub"),
                ("weijn", "文件", "del"),
                ("shuruf", "输入法", "tail"),
                ("jintia", "今天", "tail"),
                ("zongguo", "中国", "del_h"),
                ("wodetain", "我的天", "swap_phrase"),
                ("nihaao", "你好", "ins"),
            ]),
        ),
        (
            "WeType_Jianpin_Unambig_10",
            make(&[
                ("jsj", "计算机", "jp3"),
                ("bjtq", "北京天气", "jp4"),
                ("mtxy", "马太效应", "jp4"),
                ("kwlchly", "克瓦拉茨赫利亚", "jp7"),
                ("chongq", "重庆", "mixed"),
                ("bjtianqi", "北京天气", "mixed"),
                ("naixind", "耐心的", "tail"),
                ("bangw", "帮我", "tail"),
                ("xi'an", "西安", "apos"),
                ("woxihuanrust", "我喜欢Rust", "en_mixed"),
            ]),
        ),
        (
            "WeType_Jianpin_Short2_Ambig_5",
            make(&[
                ("nh", "你好", "jp2_ambig"),
                ("wm", "我们", "jp2_ambig"),
                ("bj", "北京", "jp2_ambig"),
                ("zg", "中国", "jp2_ambig"),
                ("chsh", "城市", "zhchsh_ambig"),
            ]),
        ),
        (
            "Oral_EOS_Particles_10",
            make(&[
                ("womenwanshangyiqiqujichangba", "我们晚上一起去机场吧", "eos_ba"),
                ("gongyuanba", "公园吧", "eos_ba"),
                ("chifanlema", "吃饭了吗", "eos_ma"),
                ("buxingle", "不行了", "eos_le"),
                ("haodeya", "好的呀", "eos_ya"),
                ("nizainane", "你在哪呢", "eos_ne"),
                ("zhoumoyiqichifanba", "周末一起吃饭吧", "eos_ba"),
                ("nijintianchilema", "你今天吃了吗", "eos_ma"),
                ("wozhendebuxiangshuoshenmele", "我真的不想说什么了", "eos_le"),
                ("haojiumeichuchaile", "好久没出差了", "eos_le"),
            ]),
        ),
        (
            "SingleChar_Audit_10",
            make(&[
                ("qi", "期", "gb2312_gap"),
                ("shi", "石", "gb2312_gap"),
                ("shi", "似", "gb2312_gap"),
                ("shi", "驶", "gb2312_gap"),
                ("qi", "奇", "gb2312_gap"),
                ("ju", "句", "gb2312_gap"),
                ("lv", "绿", "gb2312_gap"),
                ("zhi", "址", "gb2312_gap"),
                ("kui", "岿", "gb2312_gap"),
                ("shi", "是", "top_single"),
            ]),
        ),
    ]
}

fn run_suite(
    session: &InputSession,
    name: &str,
    cases: &[EvalCase],
    show_failures: usize,
) -> SuiteStats {
    let mut stats = SuiteStats::new(name);
    for case in cases {
        let t = Instant::now();
        let cands = session.query_once(&case.input, &case.context);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        stats.record(case, &cands, ms);
    }
    stats.print_summary(show_failures);
    stats
}

fn resolve_data_dir() -> Result<PathBuf> {
    if let Some(env_dir) = std::env::var_os("TJ_DATA_DIR") {
        let p = PathBuf::from(env_dir);
        if p.join("tongjia.tjdict").exists() {
            return Ok(p);
        }
    }
    let manifest_data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if manifest_data.join("tongjia.tjdict").exists() {
        return Ok(manifest_data);
    }
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors().skip(1).take(4) {
            let cand = anc.join("data");
            if cand.join("tongjia.tjdict").exists() {
                return Ok(cand);
            }
        }
    }
    for rel in ["data", "../data", "../../data"] {
        let p = PathBuf::from(rel);
        if p.join("tongjia.tjdict").exists() {
            return Ok(p);
        }
    }
    anyhow::bail!(
        "无法定位词典数据目录（需包含 tongjia.tjdict），请设置 TJ_DATA_DIR 或在工作区目录运行"
    )
}

fn load_required_tsv_cases(
    path: &Path,
    input_col: usize,
    gold_col: usize,
    bucket_col: Option<usize>,
) -> Result<Vec<EvalCase>> {
    if !path.exists() {
        anyhow::bail!("必需评测语料缺失：{}", path.display());
    }
    let cases = load_tsv_cases(path, input_col, gold_col, bucket_col);
    if cases.is_empty() {
        anyhow::bail!("必需评测语料为空：{}", path.display());
    }
    Ok(cases)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SnapshotCandidate {
    rank: usize,
    text: String,
    start: u16,
    end: u16,
    legacy_source: String,
    comment: Option<String>,
    tot: f64,
    lm: f64,
    lex: f64,
    str_s: f64,
    ed: f64,
    rk: f64,
    #[serde(default)]
    neural_raw: f64,
    #[serde(default)]
    neural_min_lp: f64,
    #[serde(default)]
    neural_min_lp_nf: f64,
    #[serde(default)]
    neural_last_lp: f64,
    #[serde(default)]
    neural_max_drop: f64,
    #[serde(default)]
    steps_cnt: u8,
    #[serde(default)]
    min_step_freq: u32,
    #[serde(default)]
    typo_sub: u8,
    #[serde(default)]
    total_typos: u8,
    #[serde(default)]
    abbrev: u8,
    #[serde(default)]
    rule: f64,
    #[serde(default)]
    personal: f64,
    #[serde(default)]
    is_clean: bool,
    #[serde(default)]
    neighbor_alt: bool,
}

impl SnapshotCandidate {
    fn from_candidate(rank: usize, c: &tj_core::Candidate) -> Self {
        let min_step_freq = c.steps.iter().map(|s| s.freq).min().unwrap_or(0);
        Self {
            rank,
            text: c.text.clone(),
            start: c.start,
            end: c.end,
            legacy_source: format!("{:?}", c.source),
            comment: c.comment.clone(),
            tot: round4(c.score()),
            lm: round4(c.evidence.lm_score),
            lex: round4(c.evidence.lex_score),
            str_s: round4(c.evidence.structure_score),
            ed: round4(c.evidence.edit_penalty),
            rk: round4(c.evidence.ranker_delta),
            neural_raw: round4(c.evidence.neural_raw as f64),
            neural_min_lp: round4(c.evidence.neural_min_lp as f64),
            neural_min_lp_nf: round4(c.evidence.neural_min_lp_nf as f64),
            neural_last_lp: round4(c.evidence.neural_last_lp as f64),
            neural_max_drop: round4(c.evidence.neural_max_drop as f64),
            steps_cnt: c.steps.len().min(255) as u8,
            min_step_freq,
            typo_sub: c.evidence.edits.typo_sub,
            total_typos: c.evidence.edits.total_typos(),
            abbrev: c.evidence.edits.abbrev.saturating_add(c.evidence.edits.zh_ch_sh_abbrev),
            rule: round4(c.evidence.rule_delta()),
            personal: round4(c.evidence.personal_delta),
            is_clean: c.evidence.edits.is_clean(),
            neighbor_alt: c.evidence.neighbor_alternative,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SnapshotEntry {
    id: String,
    input: String,
    context: String,
    shuangpin: String,
    candidates: Vec<SnapshotCandidate>,
}

fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

fn build_snapshot_entries(
    dict: &Arc<TjDict>,
    lm: &Arc<GramLm>,
    cfg: &EngineConfig,
    eval_dir: &Path,
) -> Result<Vec<SnapshotEntry>> {
    let mut entries = Vec::with_capacity(310);
    let sess = InputSession::new(dict.clone(), lm.clone(), UserDb::in_memory(), cfg.clone());

    let mut push_case = |id: String, input: &str, ctx: &str, sp_name: &str, cands: &[tj_core::Candidate]| {
        let items: Vec<SnapshotCandidate> = cands
            .iter()
            .take(20)
            .enumerate()
            .map(|(i, c)| SnapshotCandidate::from_candidate(i + 1, c))
            .collect();
        entries.push(SnapshotEntry {
            id,
            input: input.to_string(),
            context: ctx.to_string(),
            shuangpin: sp_name.to_string(),
            candidates: items,
        });
    };

    // 1. 全部 3 套 TSV 主评测集（220 条）
    for (suite, file) in [
        ("Daily_100", "daily_sentences_100.tsv"),
        ("Quality_80", "quality_words_80.tsv"),
        ("Typo_40", "typo_and_abbrev_40.tsv"),
    ] {
        let cases = load_required_tsv_cases(&eval_dir.join(file), 0, 1, Some(2))?;
        for (i, c) in cases.iter().enumerate() {
            let cs = sess.query_once(&c.input, &c.context);
            push_case(format!("{suite}#{i}"), &c.input, &c.context, "Full", &cs);
        }
    }

    // 2. 全部内置专项集 + 上下文消歧集（57 条）
    for (suite, cases) in build_specialist_suites() {
        for (i, c) in cases.iter().enumerate() {
            let cs = sess.query_once(&c.input, &c.context);
            push_case(format!("{suite}#{i}"), &c.input, &c.context, "Full", &cs);
        }
    }
    let ctx_cases = [
        ("数学", "gongshi"),
        ("发起", "gongshi"),
        ("发布", "gongshi"),
        ("做科学", "shiyan"),
        ("山盟海誓的", "shiyan"),
        ("走进", "jiaoshi"),
        ("人民", "jiaoshi"),
        ("去泳池", "youyong"),
        ("非常有", "youyong"),
        ("距离超市", "li"),
    ];
    for (i, (ctx, inp)) in ctx_cases.iter().enumerate() {
        let cs = sess.query_once(inp, ctx);
        push_case(format!("Ctx#{i}"), inp, ctx, "Full", &cs);
    }

    // 3. 23 条全分支行为探针（覆盖 R1-R10 & X1-X8 全部首屏规则：符号/单字配额/快捷入口/U/V/fy/双拼混输/伪词）
    let probes = [
        ("probe_mihao", "mihao", ""),
        ("probe_nihao", "nihao", ""),
        ("probe_weijn", "weijn", ""),
        ("probe_zongguo", "zongguo", ""),
        ("probe_xiexie", "xiexie", ""),
        ("probe_zaijian", "zaijian", ""),
        ("probe_gongzuo", "gongzuo", ""),
        ("probe_lvxing", "lvxing", ""),
        ("probe_banzhuan", "banzhuan", ""),
        ("probe_kw", "kewalaciheliya", ""),
        ("probe_dost", "tuosituoyefusiji", ""),
        ("probe_kw_miss", "kelacihiliya", ""),
        ("probe_beiliya", "beiliya", ""),
        ("probe_tongjia", "tongjia", ""),
        ("probe_vmode", "v12*3", ""),
        ("probe_umode", "uniuniuniu", ""),
        ("probe_upan", "upan", ""),
        ("probe_fy_en", "fyapple", ""),
        ("probe_fy_zh", "fyxigua", ""),
        ("probe_rq", "rq", ""),
        ("probe_hello", "hello", ""),
    ];
    for (id, inp, ctx) in probes {
        let cs = sess.query_once(inp, ctx);
        push_case(id.to_string(), inp, ctx, "Full", &cs);
    }
    // 小鹤双拼中英混输探针（X3）
    let mut sp_cfg = cfg.clone();
    sp_cfg.shuangpin = tj_core::ShuangpinScheme::Xiaohe;
    let sp_sess = InputSession::new(dict.clone(), lm.clone(), UserDb::in_memory(), sp_cfg);
    for (id, inp) in [("probe_sp_bvj", "bvj"), ("probe_sp_upj", "upj")] {
        let cs = sp_sess.query_once(inp, "");
        push_case(id.to_string(), inp, "", "Xiaohe", &cs);
    }

    Ok(entries)
}

fn diff_snapshot_entries(base: &[SnapshotEntry], cur: &[SnapshotEntry]) -> Result<()> {
    if base.len() != cur.len() {
        anyhow::bail!("snapshot count mismatch: base={} cur={}", base.len(), cur.len());
    }
    let mut order_diffs = 0usize;
    let mut score_diffs = 0usize;
    for (b, c) in base.iter().zip(cur.iter()) {
        if b.id != c.id || b.input != c.input {
            anyhow::bail!("snapshot entry alignment mismatch: {} vs {}", b.id, c.id);
        }
        let max_len = b.candidates.len().max(c.candidates.len());
        let mut entry_order_bad = false;
        let mut entry_score_bad = false;
        for i in 0..max_len {
            match (b.candidates.get(i), c.candidates.get(i)) {
                (Some(bc), Some(cc)) => {
                    if bc.text != cc.text
                        || bc.start != cc.start
                        || bc.end != cc.end
                        || bc.comment != cc.comment
                    {
                        entry_order_bad = true;
                    } else {
                        let d = (bc.tot - cc.tot)
                            .abs()
                            .max((bc.lm - cc.lm).abs())
                            .max((bc.lex - cc.lex).abs())
                            .max((bc.str_s - cc.str_s).abs())
                            .max((bc.ed - cc.ed).abs())
                            .max((bc.rk - cc.rk).abs());
                        if d > 1e-3 {
                            entry_score_bad = true;
                        }
                    }
                }
                _ => entry_order_bad = true,
            }
        }
        if entry_order_bad {
            order_diffs += 1;
            if order_diffs <= 15 {
                let bt: Vec<&str> = b.candidates.iter().take(8).map(|x| x.text.as_str()).collect();
                let ct: Vec<&str> = c.candidates.iter().take(8).map(|x| x.text.as_str()).collect();
                println!("  [ORDER DIFF] {} ({}):\n    BEFORE: {:?}\n    AFTER : {:?}", b.id, b.input, bt, ct);
            }
        } else if entry_score_bad {
            score_diffs += 1;
            if score_diffs <= 10 {
                println!("  [SCORE DIFF] {} ({})", b.id, b.input);
            }
        }
    }
    println!(
        "[diff-snapshot] checked={} entries | order_or_text_diffs={} | score_diffs={}",
        base.len(),
        order_diffs,
        score_diffs
    );
    if order_diffs > 0 || score_diffs > 0 {
        anyhow::bail!(
            "candidate-level snapshot diff failed: order_diffs={order_diffs}, score_diffs={score_diffs}"
        );
    }
    Ok(())
}

/// 从本地真实上屏日志 `%APPDATA%\Tongjia\local_usage.tsv` 抽样难例（翻页/非首选优先），输出标准回归 TSV
fn run_sample_local(limit: usize, out_path: Option<&Path>) -> Result<()> {
    let usage_path = std::env::var_os("TJ_LOCAL_USAGE_PATH")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("APPDATA")
                .map(|a| PathBuf::from(a).join("Tongjia").join("local_usage.tsv"))
        })
        .ok_or_else(|| anyhow::anyhow!("无法定位 APPDATA，可设置 TJ_LOCAL_USAGE_PATH 指定本地日志"))?;

    if !usage_path.exists() {
        println!("[sample-local] 暂无本地采样日志：{}", usage_path.display());
        return Ok(());
    }
    let raw = fs::read_to_string(&usage_path)?;
    // 格式: ts \t pinyin \t committed \t ctx_tail \t page_idx \t cand_idx
    #[derive(Clone)]
    struct Row {
        ts: u64,
        pinyin: String,
        committed: String,
        ctx_tail: String,
        page_idx: usize,
        cand_idx: usize,
    }
    let mut rows: Vec<Row> = Vec::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 6 {
            continue;
        }
        let ts = cols[0].parse::<u64>().unwrap_or(0);
        let pinyin = cols[1].trim().to_string();
        let committed = cols[2].trim().to_string();
        let ctx_tail = cols[3].trim().to_string();
        let page_idx = cols[4].parse::<usize>().unwrap_or(0);
        let cand_idx = cols[5].parse::<usize>().unwrap_or(0);
        if pinyin.is_empty() || committed.is_empty() {
            continue;
        }
        // 只抽样“翻过页或非首选”的真实难例
        if page_idx > 0 || cand_idx > 0 {
            rows.push(Row {
                ts,
                pinyin,
                committed,
                ctx_tail,
                page_idx,
                cand_idx,
            });
        }
    }
    // 优先级：翻页次数 > 候选序号 > 最新时间
    rows.sort_by(|a, b| {
        b.page_idx
            .cmp(&a.page_idx)
            .then_with(|| b.cand_idx.cmp(&a.cand_idx))
            .then_with(|| b.ts.cmp(&a.ts))
    });
    let mut seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
    let mut picked: Vec<Row> = Vec::new();
    for r in rows {
        if seen.insert((r.pinyin.clone(), r.committed.clone())) {
            picked.push(r);
            if picked.len() >= limit {
                break;
            }
        }
    }

    let mut out_buf = String::from("# pinyin\tgold\tbucket\tcontext\n");
    for r in &picked {
        let bucket = format!("local_p{}_r{}", r.page_idx + 1, r.cand_idx + 1);
        out_buf.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            r.pinyin, r.committed, bucket, r.ctx_tail
        ));
    }

    println!(
        "[sample-local] source={} hard_cases_picked={}",
        usage_path.display(),
        picked.len()
    );
    print!("{out_buf}");
    if let Some(dest) = out_path {
        if let Some(parent) = dest.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(dest, &out_buf)?;
        println!("[sample-local] saved -> {}", dest.display());
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    // 纯本地真实难例抽样模式（无需加载词典，毫秒返回）：tj-eval --sample-local [N] [out.tsv]
    if args.len() >= 2 && args[1] == "--sample-local" {
        let limit = args
            .get(2)
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(20);
        let out_path = args.get(3).map(PathBuf::from);
        return run_sample_local(limit, out_path.as_deref());
    }

    let data_dir = resolve_data_dir()?;
    let dict_path = std::env::var_os("TJ_DICT_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join("tongjia.tjdict"));
    let lm_path = std::env::var_os("TJ_LM_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let wx = data_dir.join("wanxiang-lts-zh-hans.gram");
            if wx.exists() {
                wx
            } else {
                data_dir.join("tons.gram")
            }
        });
    tj_filter::umode::set_data_dir(&data_dir);
    tj_filter::engloss::set_data_dir(&data_dir);

    let t0 = Instant::now();
    let dict = Arc::new(TjDict::open(&dict_path, false)?);
    let lm = Arc::new(GramLm::open(&lm_path)?);
    let neural = if std::env::var("TJ_DISABLE_NEURAL").ok().as_deref() == Some("1") {
        None
    } else {
        NeuralReranker::try_open_from_data_dir(&data_dir, NeuralReranker::recommended_threads())
            .map(|r| Arc::new(r.with_budget_policy(NeuralBudgetPolicy::unbounded())))
    };
    let neural_tag = neural
        .as_ref()
        .map(|n| format!("on({})", n.dim_label()))
        .unwrap_or_else(|| "off".to_string());
    println!(
        "[init] lm={} (units={}, bos={}) neural={} cold load = {:.3} ms\n",
        lm_path.display(),
        lm.unit_count(),
        lm.has_bos_marker(),
        neural_tag,
        t0.elapsed().as_secs_f64() * 1000.0
    );

    let cfg = EngineConfig::default();
    let session = InputSession::new(dict.clone(), lm.clone(), UserDb::in_memory(), cfg.clone())
        .with_neural(neural.clone());

    if args.get(1).map(String::as_str) == Some("--eval-context") {
        let path = data_dir.join("eval/context_ranking.tsv");
        let mut groups = std::collections::BTreeMap::<String, Vec<EvalCase>>::new();
        for (i, line) in fs::read_to_string(&path)?.lines().enumerate() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<_> = line.split('\t').collect();
            let [bucket, ctx, input, gold] = cols.as_slice() else {
                anyhow::bail!("{} line {}: expected 4 columns", path.display(), i + 1);
            };
            groups.entry(bucket.to_string()).or_default().push(EvalCase {
                input: input.to_string(),
                gold: gold.to_string(),
                context: ctx.to_string(),
                bucket: ctx.to_string(),
            });
        }
        for name in ["context", "object-jp", "object-full"] {
            let cases = groups.get(name).ok_or_else(|| anyhow::anyhow!("missing {name} cases"))?;
            run_suite(&session, name, cases, cases.len());
        }
        return Ok(());
    }

    if args.get(1).map(String::as_str) == Some("--gate-personal") {
        let model = neural.ok_or_else(|| anyhow::anyhow!("个人排序评测需要启用神经模型"))?;
        return personal::gate(|| {
            InputSession::new(dict.clone(), lm.clone(), UserDb::in_memory(), cfg.clone())
                .with_neural(Some(model.clone()))
        });
    }
    if args.get(1).map(String::as_str) == Some("--gate-interactive") {
        return run_interactive_gate(&dict, &lm, &neural, &cfg);
    }
    if args.get(1).map(String::as_str) == Some("--eval-local") {
        let custom_path = args.get(2).filter(|s| !s.starts_with("--")).map(PathBuf::from);
        let dump_path = args
            .windows(2)
            .find(|w| w[0] == "--dump-preds")
            .map(|w| PathBuf::from(&w[1]));
        return run_eval_local(&dict, &lm, &neural, &cfg, custom_path.as_deref(), dump_path.as_deref());
    }
    if args.get(1).map(String::as_str) == Some("--bench-jp3") {
        return run_bench_jp3(&dict, &lm, &neural, &cfg);
    }
    // 交互诊断模式：tj-eval --query <py1> [py2 ...]（输出每条的前 10 候选、来源、纠错成本、总分与注释）
    if args.len() >= 3 && args[1] == "--query" {
        for q in &args[2..] {
            let cands = session.query_once(q, "");
            println!("\n[query] '{}' (len={}, total={})", q, q.len(), cands.len());
            for (i, c) in cands.iter().take(15).enumerate() {
                let cc = c.correction_cost();
                println!(
                    "  #{:<2} {:<18} kind={:<18?} steps={} score={:>6.2} (lm={:>6.2} lex={:>5.2} pen={:>6.2} rnk={:>6.2}) typos={}(sub={} swp={} del={} ins={}) cmt={:?}",
                    i + 1,
                    c.text,
                    c.kind(q.len()),
                    c.steps.len(),
                    c.score(),
                    c.evidence.lm_score,
                    c.evidence.lex_score,
                    c.evidence.edit_penalty,
                    c.evidence.ranker_delta,
                    cc.total_typos,
                    c.evidence.edits.typo_sub,
                    c.evidence.edits.typo_swap,
                    c.evidence.edits.typo_del,
                    c.evidence.edits.typo_ins,
                    c.comment
                );
            }
        }
        return Ok(());
    }

    // 候选级全量快照导出与严格比对：
    // tj-eval --dump-snapshot <path.json> / tj-eval --diff-snapshot <path.json>
    if args.len() >= 3 && args[1] == "--dump-snapshot" {
        let dest = PathBuf::from(&args[2]);
        let entries = build_snapshot_entries(&dict, &lm, &cfg, &data_dir.join("eval"))?;
        if let Some(parent) = dest.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&dest, serde_json::to_string_pretty(&entries)?)?;
        println!(
            "[dump-snapshot] dumped {} entries (top-20 each) -> {}",
            entries.len(),
            dest.display()
        );
        return Ok(());
    }
    if args.len() >= 3 && args[1] == "--diff-snapshot" {
        let src = PathBuf::from(&args[2]);
        let base: Vec<SnapshotEntry> = serde_json::from_str(&fs::read_to_string(&src)?)?;
        let cur = build_snapshot_entries(&dict, &lm, &cfg, &data_dir.join("eval"))?;
        diff_snapshot_entries(&base, &cur)?;
        return Ok(());
    }

    // 批量离线候选池导出（用于神经重排训练难负例构造与盲测评测）：
    // 输入 TSV 每行：bucket\tcontext\tpinyin\tgold（支持 context 中用 \n 转义表示聊天换行）
    // 用法：tj-eval --batch-pool <in.tsv> <out.jsonl> [topk=8]
    if args.len() >= 4 && args[1] == "--batch-pool" {
        use std::io::{BufRead, BufReader, BufWriter, Write};
        let in_path = PathBuf::from(&args[2]);
        let out_path = PathBuf::from(&args[3]);
        let topk = args
            .get(4)
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(8);
        if let Some(parent) = out_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let reader = BufReader::new(fs::File::open(&in_path)?);
        let mut writer = BufWriter::new(fs::File::create(&out_path)?);
        let t_batch = Instant::now();
        let mut count = 0usize;
        for (line_idx, line_res) in reader.lines().enumerate() {
            let line = line_res?;
            let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = trimmed.split('\t').collect();
            if parts.len() < 4 {
                continue;
            }
            let bucket = parts[0].trim();
            let context = parts[1].replace("\\n", "\n");
            let pinyin = parts[2].trim();
            let gold = parts[3].trim();
            if pinyin.is_empty() || gold.is_empty() {
                continue;
            }
            let cands = session.query_once(pinyin, &context);
            let items: Vec<SnapshotCandidate> = cands
                .iter()
                .take(topk)
                .enumerate()
                .map(|(i, c)| SnapshotCandidate::from_candidate(i + 1, c))
                .collect();
            let row = serde_json::json!({
                "id": format!("row#{line_idx}"),
                "bucket": bucket,
                "context": context,
                "input": pinyin,
                "gold": gold,
                "candidates": items,
            });
            writeln!(writer, "{}", row)?;
            count += 1;
            if count % 2000 == 0 {
                println!(
                    "[batch-pool] processed {} rows ({:.1}s)...",
                    count,
                    t_batch.elapsed().as_secs_f64()
                );
            }
        }
        writer.flush()?;
        println!(
            "[batch-pool] done {} rows -> {} ({:.2}s)",
            count,
            out_path.display(),
            t_batch.elapsed().as_secs_f64()
        );
        return Ok(());
    }

    // 真实逐键连打增量延迟对比基准与不可洗白硬门禁：
    // tj-eval --bench-typing / tj-eval --gate-typing
    if args.len() >= 2 && (args[1] == "--bench-typing" || args[1] == "--gate-typing") {
        let enforce_gate = args[1] == "--gate-typing";
        let eval_dir = data_dir.join("eval");
        let cases_daily = load_required_tsv_cases(&eval_dir.join("daily_sentences_100.tsv"), 0, 1, Some(2))?;
        let mut long_cases: Vec<&EvalCase> = cases_daily
            .iter()
            .filter(|c| c.input.len() >= 18)
            .collect();
        long_cases.sort_by(|a, b| b.input.len().cmp(&a.input.len()));
        long_cases.truncate(20);

        // 先执行与服务启动一致的标准预热，测量并剥离冷进程 mmap 缺页噪声
        let t_warm = Instant::now();
        for wq in [
            "nihao",
            "jintiantianqizhenbucuo",
            "woxiangqushanghaichishengjianbao",
            "apple",
            "umumu",
        ] {
            let _ = session.query_once(wq, "");
        }
        println!(
            "[warmup] prewarmed dict+lm+aux in {:.2}ms",
            t_warm.elapsed().as_secs_f64() * 1000.0
        );

        let mut cold_ms = Vec::new();
        let mut inc_ms = Vec::new();
        let mut mismatches = 0usize;
        let mut inc_sess =
            InputSession::new(dict.clone(), lm.clone(), UserDb::in_memory(), cfg.clone())
                .with_neural(neural.clone());

        for case in &long_cases {
            let mut prefix = String::new();
            for ch in case.input.chars() {
                prefix.push(ch);
                let t1 = Instant::now();
                let c_cold = session.query_once(&prefix, "");
                let d1 = t1.elapsed().as_secs_f64() * 1000.0;

                let t2 = Instant::now();
                let c_inc = inc_sess.query_once_cached(&prefix, "");
                let d2 = t2.elapsed().as_secs_f64() * 1000.0;

                if prefix.len() >= 12 {
                    cold_ms.push(d1);
                    inc_ms.push(d2);
                }
                let cold_top: Vec<&str> = c_cold.iter().take(12).map(|c| c.text.as_str()).collect();
                let inc_top: Vec<&str> = c_inc.iter().take(12).map(|c| c.text.as_str()).collect();
                // 候选字面相同也可能沿用了上一次的分数，继续输入后才会改变首选。
                let score_diff = c_cold.iter().zip(&c_inc).take(12).position(|(a, b)| {
                    (a.score() - b.score()).abs() > 1e-8
                        || a.evidence.edits != b.evidence.edits
                        || a.evidence.grouped_homophone != b.evidence.grouped_homophone
                        || a.evidence.neighbor_alternative != b.evidence.neighbor_alternative
                });
                if cold_top != inc_top || score_diff.is_some() {
                    mismatches += 1;
                    println!("[DIFF] prefix='{}' cold={:?} inc={:?} score_or_path={:?}",
                        prefix, cold_top, inc_top,
                        score_diff.map(|i| (i + 1, c_cold[i].score(), c_inc[i].score())));
                }
            }
        }
        cold_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        inc_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let avg = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
        let p95 = |v: &[f64]| percentile(v, 0.95);
        let p99 = |v: &[f64]| percentile(v, 0.99);
        let inc_avg = avg(&inc_ms);
        let inc_p95 = p95(&inc_ms);
        let inc_p99 = p99(&inc_ms);
        println!(
            "[bench-typing] 20 long sentences ({} keystrokes len>=12) | equivalence mismatches={}",
            cold_ms.len(),
            mismatches
        );
        println!(
            "  COLD        : avg={:.2}ms  p95={:.2}ms  p99={:.2}ms  max={:.2}ms",
            avg(&cold_ms),
            p95(&cold_ms),
            p99(&cold_ms),
            cold_ms.last().copied().unwrap_or(0.0)
        );
        println!(
            "  INCREMENTAL : avg={:.2}ms  p95={:.2}ms  p99={:.2}ms  max={:.2}ms  (speedup {:.2}x avg, {:.2}x p95)",
            inc_avg,
            inc_p95,
            inc_p99,
            inc_ms.last().copied().unwrap_or(0.0),
            avg(&cold_ms) / inc_avg.max(0.001),
            p95(&cold_ms) / inc_p95.max(0.001)
        );
        if mismatches > 0 {
            anyhow::bail!("incremental cache equivalence check failed with {mismatches} diffs");
        }
        if enforce_gate {
            // 不可靠重存基线洗白的双重硬红线（同时抗笔记本降频/后台负载波动）：
            // 1) 相对红线（与 CPU 主频无关）：增量缓存必须保持显著提速（inc_avg <= cold_avg * 0.85）
            // 2) 绝对防雪崩红线：inc_avg <= 10.0ms, inc_p95 <= 18.0ms（空载约 4.6ms / 8.7ms，真退步如 48ms 必拦死）
            const MAX_INC_AVG_MS: f64 = 10.0;
            const MAX_INC_P95_MS: f64 = 18.0;
            const MIN_AVG_SPEEDUP: f64 = 1.15;
            let avg_speedup = avg(&cold_ms) / inc_avg.max(0.001);
            println!(
                "[gate-typing] thresholds: mismatches==0, speedup>={:.2}x (got {:.2}x), inc_avg<={:.1}ms, inc_p95<={:.1}ms",
                MIN_AVG_SPEEDUP, avg_speedup, MAX_INC_AVG_MS, MAX_INC_P95_MS
            );
            if avg_speedup < MIN_AVG_SPEEDUP || inc_avg > MAX_INC_AVG_MS || inc_p95 > MAX_INC_P95_MS {
                anyhow::bail!(
                    "typing latency gate failed: speedup={:.2}x (min {:.2}x), inc_avg={:.2}ms (limit {:.1}ms), inc_p95={:.2}ms (limit {:.1}ms)",
                    avg_speedup,
                    MIN_AVG_SPEEDUP,
                    inc_avg,
                    MAX_INC_AVG_MS,
                    inc_p95,
                    MAX_INC_P95_MS
                );
            }
            println!("[gate-typing] PASS");
        }
        return Ok(());
    }

    // 抗垃圾词与真实魔鬼场景红队硬门禁：tj-eval --gate-cleanliness [--report-only]
    if args.iter().any(|a| a == "--gate-cleanliness") {
        let report_only = args.iter().any(|a| a == "--report-only");
        // 标准预热避免首句冷缺页失真
        for wq in ["nihao", "jintiantianqizhenbucuo", "apple"] {
            let _ = session.query_once(wq, "");
        }
        let tsv_path = data_dir.join("eval").join("cleanliness_redteam.tsv");
        let content = std::fs::read_to_string(&tsv_path).map_err(|e| {
            anyhow::anyhow!("missing cleanliness redteam suite {}: {e}", tsv_path.display())
        })?;
        let mut total = 0usize;
        let mut failures = 0usize;
        let mut lats = Vec::new();
        let mut monitored = 0usize;
        let mut noisy = 0usize;
        let mut bucket_stats: std::collections::BTreeMap<String, (usize, usize)> =
            std::collections::BTreeMap::new();
        for (line_no, raw_line) in content.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 6 {
                anyhow::bail!(
                    "cleanliness_redteam.tsv line {} expected 6 columns, got {}",
                    line_no + 1,
                    cols.len()
                );
            }
            let (bucket, input, ctx_col, expect, forbid_col, flags_col) =
                (cols[0], cols[1], cols[2], cols[3], cols[4], cols[5]);
            let ctx = if ctx_col == "-" { "" } else { ctx_col };
            total += 1;
            let t0 = Instant::now();
            let cands = session.query_once(input, ctx);
            lats.push(t0.elapsed().as_secs_f64() * 1000.0);

            let top1 = cands.first().filter(|c| is_text_candidate(c));
            let top5: Vec<&str> = cands.iter().take(5)
                .map(|c| if is_text_candidate(c) { c.text.as_str() } else { "" }).collect();
            let mut reasons: Vec<String> = Vec::new();

            // 1. 检查期望命中
            if expect == "ascii" {
                if !top1.is_some_and(|c| !c.text.is_empty() && c.text.is_ascii()) {
                    reasons.push(format!("expect ASCII #1, got {:?}", top1.map(|c| &c.text)));
                }
            } else if let Some(rest) = expect.strip_prefix("~=") {
                let golds: Vec<&str> = rest.split('|').collect();
                if !top1.is_some_and(|c| golds.iter().any(|g| c.text.eq_ignore_ascii_case(g))) {
                    reasons.push(format!("expect #1 ~= {rest}, got {:?}", top1.map(|c| &c.text)));
                }
            } else if let Some(rest) = expect.strip_prefix('=') {
                let golds: Vec<&str> = rest.split('|').collect();
                if !top1.is_some_and(|c| golds.contains(&c.text.as_str())) {
                    reasons.push(format!("expect #1 = {rest}, got {:?}", top1.map(|c| &c.text)));
                }
            } else if let Some(rest) = expect.strip_prefix("@3:") {
                let golds: Vec<&str> = rest.split('|').collect();
                let top3 = &top5[..top5.len().min(3)];
                if !top3.iter().any(|t| golds.contains(t)) {
                    reasons.push(format!("expect Top-3 in {rest}, got {top3:?}"));
                }
            }

            // 只统计有负面标注或结构规则的输入。一行命中多条也只计一次。
            let clean_len = input.bytes().filter(|b| b.is_ascii_alphanumeric()).count();
            let before = reasons.len();
            let mut watch = forbid_col != "-";
            let mut bad_head = cands.iter().take(5).any(|c| c.source == tj_core::CandidateSource::RandMash);
            if cands.iter().any(|c| c.source == tj_core::CandidateSource::RandMash) {
                reasons.push("forced letter-by-letter Chinese candidate".to_owned());
            }

            // 2. 检查禁用词（Top-5）
            if forbid_col != "-" {
                for bad in forbid_col.split('|') {
                    if !bad.is_empty() && top5.iter().any(|t| t.contains(bad)) {
                        reasons.push(format!("forbidden '{bad}' leaked in top5 {top5:?}"));
                    }
                }
            }

            bad_head |= reasons.len() > before;
            // 3. 检查通用结构红线
            if flags_col != "-" {
                for flag in flags_col.split(',') {
                    if flag == "no_full_multi_cn" {
                        watch = true;
                        let junk: Vec<&str> = cands
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| {
                                c.is_full_coverage(clean_len)
                                    && c.steps.len() >= 2
                                    && c.text.chars().any(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))
                            })
                            .map(|(i, c)| {
                                bad_head |= i < 5;
                                c.text.as_str()
                            })
                            .collect();
                        if !junk.is_empty() {
                            reasons.push(format!(
                                "multi-step full CN garbage leaked ({} items, e.g. {:?})",
                                junk.len(),
                                &junk[..junk.len().min(3)]
                            ));
                        }
                    } else if flag == "no_ascii_in_top5" {
                        let bad_en: Vec<&str> = top5
                            .iter()
                            .copied()
                            .filter(|t| t.bytes().any(|b| b.is_ascii_alphabetic()))
                            .collect();
                        watch = true;
                        if !bad_en.is_empty() {
                            bad_head = true;
                            reasons.push(format!("ASCII leaked in top5: {bad_en:?}"));
                        }
                    } else if let Some(k_str) = flag.strip_prefix("no_oversplit_gt:") {
                        let k: usize = k_str.parse().unwrap_or(99);
                        let bad_len: Vec<&str> = top5
                            .iter()
                            .copied()
                            .filter(|t| t.chars().count() > k)
                            .collect();
                        watch = true;
                        if !bad_len.is_empty() {
                            bad_head = true;
                            reasons.push(format!("oversplit >{k} chars in top5: {bad_len:?}"));
                        }
                    } else if flag == "clean_top1" {
                        if !top1.is_some_and(|c| c.evidence.edits.total_typos() == 0) {
                            reasons.push(format!(
                                "top1 has typo edits: {:?}",
                                top1.map(|c| (&c.text, c.evidence.edits))
                            ));
                        }
                    }
                }
            }

            if watch {
                monitored += 1;
                noisy += usize::from(bad_head);
            }
            let entry = bucket_stats.entry(bucket.to_string()).or_insert((0, 0));
            entry.0 += 1;
            if reasons.is_empty() {
                entry.1 += 1;
            } else {
                failures += 1;
                println!(
                    "  [FAIL] [{bucket:<18}] '{input}' -> top5={top5:?} | {}",
                    reasons.join("; ")
                );
            }
        }
        lats.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let avg_ms = lats.iter().sum::<f64>() / lats.len().max(1) as f64;
        let p95_ms = percentile(&lats, 0.95);
        let p99_ms = percentile(&lats, 0.99);
        println!("=== CLEANLINESS RED-TEAM SUMMARY ({total} cases) ===");
        anyhow::ensure!(monitored > 0, "missing negative labels");
        let rate = 100.0 * noisy as f64 / monitored as f64;
        println!("[gate-cleanliness] top5 labeled violations {noisy}/{monitored} ({rate:.3}%)");
        for (b, (n, ok)) in &bucket_stats {
            println!(
                "  {:<20} : {:>2}/{:<2} ({:>5.1}%)",
                b,
                ok,
                n,
                (*ok as f64) * 100.0 / (*n).max(1) as f64
            );
        }
        println!(
            "[gate-cleanliness] total={} passed={} failures={} | avg={:.2}ms p95={:.2}ms p99={:.2}ms",
            total,
            total - failures,
            failures,
            avg_ms,
            p95_ms,
            p99_ms
        );
        anyhow::ensure!(total > 0, "cleanliness suite has no cases");
        if failures > 0 && !report_only {
            anyhow::bail!("cleanliness red-team gate failed with {failures}/{total} failures");
        }
        if failures == 0 {
            println!("[gate-cleanliness] PASS");
        }
        return Ok(());
    }

    // 中英混输与专名大小写专项评测门禁（带四维归因与脆弱分差告警）：
    // tj-eval --gate-mixed [--report-only]
    if args.iter().any(|a| a == "--gate-mixed") {
        let report_only = args.iter().any(|a| a == "--report-only");
        for wq in ["nihao", "zhegebugzenmexiu", "apple"] {
            let _ = session.query_once(wq, "");
        }
        let tsv_path = data_dir.join("eval").join("mixed_cn_en.tsv");
        let content = std::fs::read_to_string(&tsv_path).map_err(|e| {
            anyhow::anyhow!("missing mixed cn/en suite {}: {e}", tsv_path.display())
        })?;

        #[derive(Default)]
        struct BucketAcc {
            total: usize,
            top1: usize,
            recall8: usize,
            hard_total: usize,
            hard_fail: usize,
            recall_miss: usize,
            boundary_err: usize,
            rank_err: usize,
            case_err: usize,
            fragile_wins: usize,
        }

        let mut total = 0usize;
        let mut top1_ok = 0usize;
        let mut recall8_ok = 0usize;
        let mut hard_total = 0usize;
        let mut hard_failures = 0usize;
        let mut recall_miss = 0usize;
        let mut boundary_err = 0usize;
        let mut rank_err = 0usize;
        let mut case_err = 0usize;
        let mut fragile_wins = 0usize;
        let mut lats = Vec::new();
        let mut buckets: std::collections::BTreeMap<String, BucketAcc> =
            std::collections::BTreeMap::new();
        let mut details: Vec<String> = Vec::new();
        let mut fragile_notes: Vec<String> = Vec::new();

        for (line_no, raw_line) in content.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 6 {
                anyhow::bail!(
                    "mixed_cn_en.tsv line {} expected 6 columns, got {}",
                    line_no + 1,
                    cols.len()
                );
            }
            let (bucket, input, ctx_col, gold_col, en_token, mode) =
                (cols[0], cols[1], cols[2], cols[3], cols[4], cols[5]);
            let ctx = if ctx_col == "-" { "" } else { ctx_col };
            let golds: Vec<&str> = gold_col
                .split('|')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            anyhow::ensure!(matches!(mode, "hard" | "track") && !golds.is_empty()
                && !input.is_empty() && cols.len() == 6,
                "invalid mixed case or mode at line {}", line_no + 1);
            let is_hard = mode == "hard";
            let clean_len = input.bytes().filter(|b| b.is_ascii_alphanumeric()).count();

            total += 1;
            if is_hard {
                hard_total += 1;
            }
            let t0 = Instant::now();
            let cands = session.query_once(input, ctx);
            lats.push(t0.elapsed().as_secs_f64() * 1000.0);

            let top1 = cands.first();
            let top5: Vec<&str> = cands.iter().take(5).map(|c| c.text.as_str()).collect();
            let exact_rank = cands.iter().position(|c| is_text_candidate(c) && golds.contains(&c.text.as_str()));
            let icase_rank = cands
                .iter()
                .position(|c| is_text_candidate(c) && golds.iter().any(|g| c.text.eq_ignore_ascii_case(g)));

            let b = buckets.entry(bucket.to_string()).or_default();
            b.total += 1;
            if is_hard {
                b.hard_total += 1;
            }
            if exact_rank.is_some_and(|r| r < 8) {
                recall8_ok += 1;
                b.recall8 += 1;
            }

            if exact_rank == Some(0) {
                top1_ok += 1;
                b.top1 += 1;
                // 检查脆弱胜出（Top1 与下一个全覆盖候选分差 < 0.50）
                if let Some(t1) = top1 {
                    if let Some(rival) = cands
                        .iter()
                        .skip(1)
                        .find(|c| c.is_full_coverage(clean_len))
                    {
                        let margin = t1.score() - rival.score();
                        if margin < 0.50 {
                            fragile_wins += 1;
                            b.fragile_wins += 1;
                            fragile_notes.push(format!(
                                "  [FRAGILE] [{bucket:<17}] '{input}' #1='{}' ({:.2}) vs #2='{}' ({:.2}) margin={:.2}",
                                t1.text,
                                t1.score(),
                                rival.text,
                                rival.score(),
                                margin
                            ));
                        }
                    }
                }
            } else {
                if is_hard {
                    hard_failures += 1;
                    b.hard_fail += 1;
                }
                let got1 = top1.map(|c| c.text.as_str()).unwrap_or("<EMPTY>");
                let cause = if icase_rank == Some(0) {
                    case_err += 1;
                    b.case_err += 1;
                    "case_err"
                } else if let Some(r) = exact_rank {
                    rank_err += 1;
                    b.rank_err += 1;
                    let _ = r;
                    "rank_err"
                } else if en_token == "-" {
                    // 纯中文反例失手
                    if got1.bytes().any(|ch| ch.is_ascii_alphabetic()) {
                        boundary_err += 1;
                        b.boundary_err += 1;
                        "boundary_err"
                    } else {
                        rank_err += 1;
                        b.rank_err += 1;
                        "rank_err"
                    }
                } else {
                    let en_lower = en_token.to_ascii_lowercase();
                    let has_en_anywhere = cands
                        .iter()
                        .any(|c| c.text.to_ascii_lowercase().contains(&en_lower));
                    if has_en_anywhere || icase_rank.is_some() {
                        boundary_err += 1;
                        b.boundary_err += 1;
                        "boundary_err"
                    } else {
                        recall_miss += 1;
                        b.recall_miss += 1;
                        "recall_miss"
                    }
                };
                let rank_str = match exact_rank {
                    Some(r) => format!("#{}", r + 1),
                    None => match icase_rank {
                        Some(r) => format!("~#{}", r + 1),
                        None => "MISS".to_string(),
                    },
                };
                let tag = if is_hard { "FAIL-HARD" } else { "MISS-TRK " };
                details.push(format!(
                    "  [{tag}] [{bucket:<17}] [{cause:<12}] '{input}' gold='{gold_col}' got1='{got1}' ({rank_str}) top5={top5:?}"
                ));
            }
        }

        lats.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let avg_ms = lats.iter().sum::<f64>() / lats.len().max(1) as f64;
        let p95_ms = percentile(&lats, 0.95);
        let p99_ms = percentile(&lats, 0.99);

        println!("=== MIXED CN/EN & PROPER CASE DIAGNOSTIC ({total} cases: hard={hard_total}, track={}) ===", total - hard_total);
        for (name, b) in &buckets {
            println!(
                "  {:<18} | Top1 {:>2}/{:<2} ({:>5.1}%) | R@8 {:>2}/{:<2} | hard_fail={} | recall={} boundary={} rank={} case={} fragile={}",
                name,
                b.top1,
                b.total,
                (b.top1 as f64) * 100.0 / b.total.max(1) as f64,
                b.recall8,
                b.total,
                b.hard_fail,
                b.recall_miss,
                b.boundary_err,
                b.rank_err,
                b.case_err,
                b.fragile_wins
            );
        }
        println!(
            "[gate-mixed] Top1={top1_ok}/{total} ({:.1}%) R@8={recall8_ok}/{total} ({:.1}%) | hard_fail={hard_failures}/{hard_total} | attrib: recall_miss={recall_miss} boundary_err={boundary_err} rank_err={rank_err} case_err={case_err} | fragile_wins(<0.5)={fragile_wins} | avg={avg_ms:.2}ms p95={p95_ms:.2}ms p99={p99_ms:.2}ms",
            (top1_ok as f64) * 100.0 / total.max(1) as f64,
            (recall8_ok as f64) * 100.0 / total.max(1) as f64
        );
        if !details.is_empty() {
            println!("--- Failures & Track Misses ---");
            for d in &details {
                println!("{d}");
            }
        }
        if !fragile_notes.is_empty() {
            println!("--- Fragile Top1 Wins (margin < 0.50) ---");
            for f in &fragile_notes {
                println!("{f}");
            }
        }
        anyhow::ensure!(hard_total > 0, "mixed suite has no hard cases");
        if hard_failures > 0 && !report_only {
            anyhow::bail!("mixed cn/en gate failed with {hard_failures}/{hard_total} hard failures");
        }
        if hard_failures == 0 {
            println!("[gate-mixed] PASS");
        }
        return Ok(());
    }

    // LM 各阶频次与条件概率探针：tj-eval --probe-lm <ctx> <w1> [w2 ...]
    if args.len() >= 4 && args[1] == "--probe-lm" {
        let ctx = &args[2];
        let ctx_chars: Vec<char> = ctx.chars().collect();
        println!("[probe-lm] ctx='{}' (len={})", ctx, ctx_chars.len());
        for w in &args[3..] {
            let cur = lm.query_collocation(ctx, w);
            println!(
                "  word='{}' cur_colloc={:.3} exact_word={:?}",
                w,
                cur,
                lm.exact_log_count(w)
            );
            for k in 1..=ctx_chars.len().min(7) {
                let sub_ctx: String = ctx_chars[ctx_chars.len() - k..].iter().collect();
                let joined = format!("{sub_ctx}{w}");
                let c_ctx = lm.exact_log_count(&sub_ctx);
                let c_joint = lm.exact_log_count(&joined);
                let cond = match (c_joint, c_ctx) {
                    (Some(j), Some(c)) => format!("{:+.3}", j - c),
                    _ => "N/A".to_string(),
                };
                if c_joint.is_some() || k <= 3 {
                    println!(
                        "    ctx_k={} '{}' -> joint={:?}  ctx={:?}  logP(w|c)={}",
                        k, sub_ctx, c_joint, c_ctx, cond
                    );
                }
            }
        }
        return Ok(());
    }

    // 简拼双模型探针：tj-eval --probe-initials-tsv <tsv>（仅打印当前未命中 Top-1 的样本在 6x256 / 8x448 / PMI 下的分数）
    if args.len() >= 3 && args[1] == "--probe-initials-tsv" {
        let path = PathBuf::from(&args[2]);
        let main_nn = neural.as_ref().ok_or_else(|| anyhow::anyhow!("需要启用主神经模型"))?;
        let fast_nn = main_nn.initials_model().ok_or_else(|| anyhow::anyhow!("需要启用 6x256 简拼模型"))?;
        let content = fs::read_to_string(&path)?;
        for (idx, line) in content.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 4 {
                continue;
            }
            let (ctx, raw, expected) = (cols[1], cols[2], cols[3]);
            let cands = session.query_once(raw, ctx);
            let top0 = cands.first().map(|c| c.text.as_str()).unwrap_or("");
            if top0 == expected {
                continue;
            }
            let hits = tj_filter::CandidateComposer::initials_pool(raw, &dict, fast_nn);
            let words: Vec<&str> = hits.iter().map(|h| h.word).collect();
            let in_pool = words.iter().position(|&w| w == expected);
            let fast_scores = fast_nn.score_candidates(ctx, &words).unwrap_or_default();
            let mut order: Vec<usize> = (0..hits.len()).collect();
            order.sort_unstable_by(|&a, &b| {
                fast_scores[b].partial_cmp(&fast_scores[a]).unwrap_or(std::cmp::Ordering::Equal)
            });
            let exp_fast_rank = in_pool.and_then(|pi| order.iter().position(|&x| x == pi));
            let mut short_words: Vec<&str> = order.iter().take(12).map(|&i| hits[i].word).collect();
            if !short_words.contains(&top0) && !top0.is_empty() {
                short_words.push(top0);
            }
            if !short_words.contains(&expected) {
                short_words.push(expected);
            }
            let (m_ctx, m_prior) = main_nn
                .score_with_prior(ctx, &short_words)
                .unwrap_or_default();
            let f_top0 = words.iter().position(|&w| w == top0).map(|i| fast_scores[i]);
            let f_exp = in_pool.map(|i| fast_scores[i]);
            let f_best_i = order.first().copied().unwrap_or(0);
            let f_best_w = hits.get(f_best_i).map(|h| h.word).unwrap_or("");
            let f_best_s = fast_scores.get(f_best_i).copied().unwrap_or(f64::NAN);
            let m_pos = |w: &str| short_words.iter().position(|&x| x == w);
            let fmt_m = |w: &str| {
                m_pos(w)
                    .map(|p| format!("{:.2}(pri={:.2},pmi={:+.2})", m_ctx[p], m_prior[p], m_ctx[p] - m_prior[p]))
                    .unwrap_or_else(|| "N/A".to_string())
            };
            let mut m_best_i = 0usize;
            for i in 1..order.len().min(12) {
                if m_ctx[i] > m_ctx[m_best_i] {
                    m_best_i = i;
                }
            }
            let m_best_w = short_words.get(m_best_i).copied().unwrap_or("");
            println!(
                "[{:3}] {} + {} => exp={} (got={}) | pool={:?} fast_rank={:?} fast_top1={}({:.2}) f_exp={:?} f_top0={:?} | m_top1={} {} | m_exp={} | m_top0={}",
                idx,
                ctx,
                raw,
                expected,
                top0,
                in_pool,
                exp_fast_rank,
                f_best_w,
                f_best_s,
                f_exp.map(|v| (v * 100.0).round() / 100.0),
                f_top0.map(|v| (v * 100.0).round() / 100.0),
                m_best_w,
                fmt_m(m_best_w),
                fmt_m(expected),
                fmt_m(top0),
            );
        }
        return Ok(());
    }

    // 透明诊断模式：tj-eval --trace <pinyin> [context]
    if args.len() >= 3 && args[1] == "--trace" {
        let inp = &args[2];
        let ctx = args.get(3).map(|s| s.as_str()).unwrap_or("");
        let t = Instant::now();
        let cands = session.query_once(inp, ctx);
        println!(
            "[trace] input='{}' ctx='{}' ({:.2} ms, {} cands)",
            inp,
            ctx,
            t.elapsed().as_secs_f64() * 1000.0,
            cands.len()
        );
        for (i, c) in cands.iter().take(15).enumerate() {
            let steps_str: Vec<String> = c
                .steps
                .iter()
                .map(|s| format!("{}({}:f={})", s.word, s.pinyin, s.freq))
                .collect();
            println!(
                "  #{:<2} {:<16} tot={:>7.2} [lm={:>6.2} ctx={:>5.2} lex={:>6.2} str={:>6.2} ed={:>5.2} rk={:>5.2} ns={:>5.2}] personal={:.2} rule={:.2} neural={:.2}{}{} {:?}",
                i + 1,
                c.text,
                c.score(),
                c.evidence.lm_score,
                c.evidence.context_delta,
                c.evidence.lex_score,
                c.evidence.structure_score,
                c.evidence.edit_penalty,
                c.evidence.ranker_delta,
                c.evidence.neural_raw,
                c.evidence.personal_delta,
                c.evidence.rule_delta(),
                c.evidence.neural_delta,
                if c.evidence.grouped_homophone { " grouped=homophone" } else { "" },
                if c.evidence.neighbor_alternative { " alternate=neighbor" } else { "" },
                steps_str
            );
        }
        return Ok(());
    }

    // 常规评测前执行标准预热，避免冷进程 mmap 首句缺页导致延迟基准失真
    for wq in [
        "nihao",
        "jintiantianqizhenbucuo",
        "woxiangqushanghaichishengjianbao",
        "apple",
        "umumu",
    ] {
        let _ = session.query_once(wq, "");
    }

    // 解析可选质量守门参数：--save-baseline <path> / --compare-baseline <path>
    let mut save_baseline: Option<PathBuf> = None;
    let mut compare_baseline: Option<PathBuf> = None;
    let mut ai = 1usize;
    while ai + 1 < args.len() {
        match args[ai].as_str() {
            "--save-baseline" => {
                save_baseline = Some(PathBuf::from(&args[ai + 1]));
                ai += 2;
            }
            "--compare-baseline" => {
                compare_baseline = Some(PathBuf::from(&args[ai + 1]));
                ai += 2;
            }
            _ => ai += 1,
        }
    }

    let mut snapshots: Vec<SuiteSnapshot> = Vec::new();
    let mut all_len_buckets: [LenBucketStats; 4] = Default::default();
    let eval_dir = data_dir.join("eval");

    // 1. 必跑标准语料集（缺任意一套直接报错退出，绝不静默跳过！）
    let cases_daily = load_required_tsv_cases(
        &eval_dir.join("daily_sentences_100.tsv"),
        0,
        1,
        Some(2),
    )?;
    let s_daily = run_suite(&session, "Daily_Sentences_100", &cases_daily, 15);
    s_daily.merge_len_buckets_into(&mut all_len_buckets);
    snapshots.push(s_daily.to_snapshot());

    let cases_quality = load_required_tsv_cases(
        &eval_dir.join("quality_words_80.tsv"),
        0,
        1,
        Some(2),
    )?;
    let s_quality = run_suite(&session, "Quality_Words_80", &cases_quality, 15);
    s_quality.merge_len_buckets_into(&mut all_len_buckets);
    snapshots.push(s_quality.to_snapshot());

    let cases_typo = load_required_tsv_cases(
        &eval_dir.join("typo_and_abbrev_40.tsv"),
        0,
        1,
        Some(2),
    )?;
    let s_typo = run_suite(&session, "Typo_Abbrev_40", &cases_typo, 15);
    s_typo.merge_len_buckets_into(&mut all_len_buckets);
    snapshots.push(s_typo.to_snapshot());

    // 6. 专项集（错拼 / 简拼混拼 / 句末语气词 / 8105 单字覆盖）
    for (name, cases) in build_specialist_suites() {
        if name == "SingleChar_Audit_10" {
            let st = run_suite(&session, name, &cases, 0);
            snapshots.push(st.to_snapshot());
        } else if name == "WeType_Jianpin_Short2_Ambig_5" {
            // 高歧义 2 音节简拼独立口径：不拿裸 Top-1 误导排序，而是考核：
            // 1) 冷启动是否进首屏前 4 席（Top-4 / R@8）；
            // 2) 用户选中一次后，个人习惯是否立即将其提至 #1（Habit Top-1）。
            let mut top4 = 0usize;
            let mut r8 = 0usize;
            let mut habit_top1 = 0usize;
            let mut mrr_sum = 0.0;
            let mut lats = Vec::with_capacity(cases.len());
            for c in &cases {
                let t = Instant::now();
                let cands = session.query_once(&c.input, "");
                lats.push(t.elapsed().as_secs_f64() * 1000.0);
                if let Some(pos) = cands.iter().position(|x| is_text_candidate(x) && x.text == c.gold) {
                    if pos < 4 {
                        top4 += 1;
                    }
                    if pos < 8 {
                        r8 += 1;
                    }
                    mrr_sum += 1.0 / ((pos + 1) as f64);
                } else {
                    println!("    [AMBIG MISS] {} -> {} (not in candidates)", c.input, c.gold);
                }
                // 独立沙盒验证“用户选 1 次该词后立刻记住并升 #1”
                let mut habit_sess =
                    InputSession::new(dict.clone(), lm.clone(), UserDb::in_memory(), cfg.clone())
                        .with_neural(neural.clone());
                for ch in c.input.chars() {
                    let _ = habit_sess.handle_char(ch, false);
                }
                if let Some(idx) = habit_sess.candidates().iter().position(|x| is_text_candidate(x) && x.text == c.gold) {
                    let _ = habit_sess.select_candidate(idx);
                    let after = habit_sess.query_once(&c.input, "");
                    if after.first().is_some_and(|x| is_text_candidate(x) && x.text == c.gold) {
                        habit_top1 += 1;
                    } else {
                        println!(
                            "    [HABIT MISS] {} -> {} (after 1 pick got {:?})",
                            c.input,
                            c.gold,
                            after.first().map(|x| &x.text)
                        );
                    }
                }
            }
            lats.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let avg_ms = lats.iter().sum::<f64>() / lats.len().max(1) as f64;
            let p95_ms = lats[((lats.len() as f64 * 0.95) as usize).min(lats.len().saturating_sub(1))];
            let n = cases.len().max(1) as f64;
            println!(
                "=== {:<24} | Top4: {:>2}/{:<2} ({:>5.1}%) | R@8: {:>2} ({:>5.1}%) | Habit#1: {:>2}/{:<2} ({:>5.1}%) | MRR: {:.4} | avg {:.2}ms ===",
                name,
                top4,
                cases.len(),
                top4 as f64 * 100.0 / n,
                r8,
                r8 as f64 * 100.0 / n,
                habit_top1,
                cases.len(),
                habit_top1 as f64 * 100.0 / n,
                mrr_sum / n,
                avg_ms
            );
            // top1 字段记录 Habit#1 达成率，recall8 记录首屏召回，彻底避免裸 Top-1 误导优化
            snapshots.push(SuiteSnapshot {
                name: name.to_string(),
                total: cases.len(),
                pool_hits: None,
                top1: habit_top1,
                top1_pct: habit_top1 as f64 * 100.0 / n,
                recall8: r8,
                recall8_pct: r8 as f64 * 100.0 / n,
                mrr: mrr_sum / n,
                avg_ms,
                p95_ms,
                p99_ms: percentile(&lats, 0.99),
            });
        } else {
            let st = run_suite(&session, name, &cases, 15);
            st.merge_len_buckets_into(&mut all_len_buckets);
            snapshots.push(st.to_snapshot());
        }
    }

    // 7. 跨 Commit 真实上下文消歧专项（验证 gongshi / shiyan / jiaoshi 等同音词随前文自动翻转）
    let ctx_cases = vec![
        ("数学", "gongshi", "公式"),
        ("发起", "gongshi", "攻势"),
        ("发布", "gongshi", "公示"),
        ("做科学", "shiyan", "实验"),
        ("山盟海誓的", "shiyan", "誓言"),
        ("走进", "jiaoshi", "教室"),
        ("人民", "jiaoshi", "教师"),
        ("去泳池", "youyong", "游泳"),
        ("非常有", "youyong", "有用"),
        ("距离超市", "li", "离"),
    ];
    let ctx_eval: Vec<EvalCase> = ctx_cases
        .into_iter()
        .map(|(ctx, inp, gold)| EvalCase {
            input: inp.into(),
            gold: gold.into(),
            bucket: format!("ctx:{ctx}"),
            context: ctx.into(),
        })
        .collect();
    let s_ctx = run_suite(&session, "Context_Disambig_10", &ctx_eval, 10);
    s_ctx.merge_len_buckets_into(&mut all_len_buckets);
    snapshots.push(s_ctx.to_snapshot());

    let total_cases: usize = snapshots.iter().map(|s| s.total).sum();
    println!(
        "\n[summary] suites={} total_cases={}",
        snapshots.len(),
        total_cases
    );
    println!("\n=== LENGTH BUCKET BREAKDOWN (bytes) ===");
    const BUCKET_LABELS: [&str; 4] = ["len 1..=3 ", "len 4..=8 ", "len 9..=16", "len 17+   "];
    for (label, b) in BUCKET_LABELS.iter().zip(all_len_buckets.iter_mut()) {
        if b.total == 0 {
            continue;
        }
        b.latencies_ms
            .sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let n = b.total as f64;
        let avg = b.latencies_ms.iter().sum::<f64>() / n;
        let p95 = percentile(&b.latencies_ms, 0.95);
        let p99 = percentile(&b.latencies_ms, 0.99);
        println!(
            "  {} | n={:>3} | Top1 {:>5.1}% | R@8 {:>5.1}% | avg {:>5.2}ms | p95 {:>5.2}ms | p99 {:>5.2}ms",
            label,
            b.total,
            b.top1 as f64 * 100.0 / n,
            b.recall8 as f64 * 100.0 / n,
            avg,
            p95,
            p99
        );
    }

    if let Some(dest) = save_baseline {
        if let Some(parent) = dest.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&dest, serde_json::to_string_pretty(&snapshots)?)?;
        println!("\n[baseline] saved {} suites ({} cases) -> {}", snapshots.len(), total_cases, dest.display());
    }

    if let Some(base_path) = compare_baseline {
        let base: Vec<SuiteSnapshot> = serde_json::from_str(&fs::read_to_string(&base_path)?)?;
        let base_map: FxHashMap<&str, &SuiteSnapshot> =
            base.iter().map(|s| (s.name.as_str(), s)).collect();
        let cur_map: FxHashMap<&str, &SuiteSnapshot> =
            snapshots.iter().map(|s| (s.name.as_str(), s)).collect();
        println!(
            "\n=== BASELINE GATE COMPARISON ({}, {} cases) ===",
            base_path.display(),
            total_cases
        );
        let mut regressed = false;
        let mut missing_suites: Vec<String> = Vec::new();
        for prev in &base {
            if !cur_map.contains_key(prev.name.as_str()) {
                missing_suites.push(prev.name.clone());
            }
        }
        if !missing_suites.is_empty() {
            anyhow::bail!(
                "baseline gate failed: missing suites that existed in baseline: {:?}",
                missing_suites
            );
        }
        for cur in &snapshots {
            if let Some(prev) = base_map.get(cur.name.as_str()) {
                if cur.name == "SingleChar_Audit_10" {
                    // 旧版把全池命中数同时写到了 Top1、R@8 和 MRR。旧记录只能比较覆盖率。
                    let hits = cur.pool_hits.expect("single-character coverage");
                    let before = prev.pool_hits.unwrap_or(prev.top1);
                    let lost = hits < before || cur.total != prev.total;
                    regressed |= lost;
                    println!("  [{:<8}] {:<24} pool {}/{} (previous {}/{})",
                        if lost { "REGRESS!" } else { "PASS" }, cur.name, hits, cur.total, before, prev.total);
                    if prev.pool_hits.is_none() {
                        continue;
                    }
                }
                let d_top1 = cur.top1_pct - prev.top1_pct;
                let d_r8 = cur.recall8_pct - prev.recall8_pct;
                let d_mrr = cur.mrr - prev.mrr;
                let d_p95 = cur.p95_ms - prev.p95_ms;
                // 冷查询防雪崩绝对红线（兼顾后台 CPU 降频负载波动，同时彻底拦截真退步，不可靠重存基线洗白）
                let cold_p95_hard_cap = if cur.name == "Daily_Sentences_100" {
                    26.0
                } else {
                    20.0
                };
                let p95_blown = cur.p95_ms > cold_p95_hard_cap;
                let r8_regressed = d_r8 < -0.5;
                let mrr_regressed = d_mrr < -0.005;
                let flag = if d_top1 < -0.5 || r8_regressed || mrr_regressed || p95_blown {
                    regressed = true;
                    if p95_blown && d_top1 >= -0.5 && !r8_regressed && !mrr_regressed {
                        "SLOW!"
                    } else {
                        "REGRESS!"
                    }
                } else if d_top1 > 0.05 || d_mrr > 0.002 {
                    "IMPROVED"
                } else {
                    "PASS"
                };
                println!(
                    "  [{:<8}] {:<24} Top1 {:>5.1}% ({:>+5.1}%) | R@8 {:>5.1}% ({:>+5.1}%) | MRR {:.4} ({:>+.4}) | P95 {:>5.2}ms ({:>+5.2}ms) | P99 {:>5.2}ms",
                    flag, cur.name, cur.top1_pct, d_top1, cur.recall8_pct, d_r8, cur.mrr, d_mrr, cur.p95_ms, d_p95, cur.p99_ms
                );
            }
        }
        if regressed {
            anyhow::bail!("baseline gate failed: accuracy regression (>0.5% Top1 / >0.5% R@8 / >0.005 MRR) or cold P95 latency exceeded hard cap");
        }
    }

    Ok(())
}

/// 专项交互与真实规模负载硬门禁（`--gate-interactive`）：
/// 1) 半途分段选词（Partial Commit）与续拼完句；
/// 2) 中英/数字混输、标点、微软/小鹤双拼与延迟转换；
/// 3) 多轮连续提交长上下文消歧；
/// 4) 非空 5000 词 + 2000 Bigram 真实规模 `UserDb` 增量打字与联想延迟压测。
fn run_interactive_gate(
    dict: &Arc<TjDict>,
    lm: &Arc<GramLm>,
    neural: &Option<Arc<NeuralReranker>>,
    cfg: &EngineConfig,
) -> Result<()> {
    let mut checks = 0usize;
    let mut failures = 0usize;
    let mut check = |name: &str, ok: bool, detail: String| {
        checks += 1;
        if !ok {
            failures += 1;
            println!("  [FAIL] {name}: {detail}");
        }
    };

    // 1. 半途分段选词（Partial Commit）
    {
        let mut sess = InputSession::new(dict.clone(), lm.clone(), UserDb::in_memory(), cfg.clone())
            .with_neural(neural.clone());
        for ch in "zhongguorenmin".chars() {
            sess.handle_char(ch, false);
        }
        let prefix_pos = sess
            .candidates()
            .iter()
            .position(|c| c.text == "中国" && (c.end as usize) < "zhongguorenmin".len());
        check(
            "partial_commit_prefix_present",
            prefix_pos.is_some(),
            format!(
                "cands={:?}",
                sess.candidates().iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
            ),
        );
        if let Some(idx) = prefix_pos {
            let r1 = sess.select_candidate(idx);
            check(
                "partial_commit_keeps_tail",
                r1 == tj_session::KeyOutcome::Consumed && sess.is_composing(),
                format!("r1={r1:?}"),
            );
            let r2 = sess.select_candidate(0);
            check(
                "partial_commit_finishes_sentence",
                r2 == tj_session::KeyOutcome::Commit("中国人民".to_string()),
                format!("r2={r2:?}"),
            );
        }
    }

    // 2. 中英/数字混输 + 智能标点 + 微软/小鹤双拼 + 延迟转换
    {
        let mut sess = InputSession::new(dict.clone(), lm.clone(), UserDb::in_memory(), cfg.clone())
            .with_neural(neural.clone());
        let alnum = sess.query_once("gpt4zenmeyong", "");
        check(
            "alnum_mixed_gpt4",
            alnum
                .iter()
                .take(3)
                .any(|c| c.text.to_ascii_lowercase().contains("gpt4") && c.text.contains("怎么用")),
            format!("{:?}", alnum.iter().take(3).map(|c| &c.text).collect::<Vec<_>>()),
        );
        for ch in "nihao".chars() {
            sess.handle_char(ch, false);
        }
        let quote_out = sess.handle_char('"', true);
        check(
            "quote_follows_cn_punct",
            quote_out == tj_session::KeyOutcome::Commit("你好“".to_string()),
            format!("got={quote_out:?}"),
        );
        let def = sess.deferred_convert("wo ai ni");
        check(
            "deferred_wo_ai_ni",
            def.as_ref().is_some_and(|d| d.replacement == "我爱你"),
            format!("got={def:?}"),
        );
        sess.clear_deferred();

        sess.config.shuangpin = tj_core::ShuangpinScheme::Microsoft;
        for ch in "bzj;".chars() {
            sess.handle_char(ch, false);
        }
        check(
            "microsoft_shuangpin_semicolon_ing",
            sess.candidates().first().map(|c| c.text.as_str()) == Some("北京"),
            format!(
                "top3={:?}",
                sess.candidates().iter().take(3).map(|c| &c.text).collect::<Vec<_>>()
            ),
        );
        sess.handle_escape();
    }

    // 3. 多轮连续上下文长句消歧
    {
        let mut sess = InputSession::new(dict.clone(), lm.clone(), UserDb::in_memory(), cfg.clone())
            .with_neural(neural.clone());
        sess.set_context_before("我在准备明天的高等数学考试，需要背一下微积分");
        let c1 = sess.query_once("gongshi", &sess.context_before().to_string());
        check(
            "multi_turn_ctx_gongshi",
            c1.first().map(|c| c.text.as_str()) == Some("公式"),
            format!("got={:?}", c1.first().map(|c| &c.text)),
        );
        sess.set_context_before("公司最近上线了全新的在线课程平台，邀请了许多优秀的");
        let c2 = sess.query_once("jiaoshi", &sess.context_before().to_string());
        check(
            "multi_turn_ctx_jiaoshi",
            c2.first().map(|c| c.text.as_str()) == Some("教师"),
            format!("got={:?}", c2.first().map(|c| &c.text)),
        );
    }

    // 4. 非空 5000 词 + 2000 Bigram 真实规模 UserDb 负载延迟压测
    {
        let mut big_db = UserDb::in_memory();
        let syls = [
            ("ce", "测"),
            ("shi", "试"),
            ("mo", "模"),
            ("kuai", "块"),
            ("shu", "数"),
            ("ju", "据"),
            ("yin", "引"),
            ("qing", "擎"),
            ("you", "优"),
            ("hua", "化"),
            ("xing", "性"),
            ("neng", "能"),
            ("jian", "检"),
            ("cha", "查"),
            ("pei", "配"),
            ("zhi", "置"),
            ("fu", "服"),
            ("wu", "务"),
            ("jie", "接"),
            ("kou", "口"),
        ];
        let mut added = 0usize;
        'outer: for i in 0..syls.len() {
            for j in 0..syls.len() {
                for k in 0..syls.len() {
                    if added >= 5000 {
                        break 'outer;
                    }
                    let word = format!("{}{}{}", syls[i].1, syls[j].1, syls[k].1);
                    let steps = [
                        tj_core::PathStep {
                            start: 0,
                            end: syls[i].0.len() as u16,
                            pinyin: syls[i].0.to_string(),
                            word: syls[i].1.to_string(),
                            kind: tj_core::EdgeKind::Exact,
                            freq: 100,
                        },
                        tj_core::PathStep {
                            start: syls[i].0.len() as u16,
                            end: (syls[i].0.len() + syls[j].0.len()) as u16,
                            pinyin: syls[j].0.to_string(),
                            word: syls[j].1.to_string(),
                            kind: tj_core::EdgeKind::Exact,
                            freq: 100,
                        },
                        tj_core::PathStep {
                            start: (syls[i].0.len() + syls[j].0.len()) as u16,
                            end: (syls[i].0.len() + syls[j].0.len() + syls[k].0.len()) as u16,
                            pinyin: syls[k].0.to_string(),
                            word: syls[k].1.to_string(),
                            kind: tj_core::EdgeKind::Exact,
                            freq: 100,
                        },
                    ];
                    let prev = if added < 2000 {
                        Some(if added % 2 == 0 { "开始" } else { "检查" })
                    } else {
                        None
                    };
                    big_db.observe_commit(prev, &word, &steps);
                    added += 1;
                }
            }
        }
        let user_words = big_db.user_word_count();
        let t_assoc = Instant::now();
        let nexts = big_db.predict_next_from_bigrams("开始", 8);
        let assoc_ms = t_assoc.elapsed().as_secs_f64() * 1000.0;
        check(
            "loaded_5k_userdb_bigram_assoc_fast",
            !nexts.is_empty() && assoc_ms < 2.0,
            format!("words={user_words} assoc_hits={} assoc_ms={assoc_ms:.3}ms", nexts.len()),
        );

        let mut sess = InputSession::new(dict.clone(), lm.clone(), big_db, cfg.clone())
            .with_neural(neural.clone());
        // 标准预热（剥离冷启动 ORT 推理图与 mmap 缺页噪声）
        for wq in ["nihao", "jintiantianqizhenbucuo", "woxiangqushanghaichishengjianbao"] {
            let _ = sess.query_once(wq, "");
        }
        let mut lats = Vec::new();
        for sentence in [
            "womenwanshangyiqiqujichangba",
            "zhoumoyiqichifanba",
            "zhongguorenminyinhang",
        ] {
            let mut prefix = String::new();
            for ch in sentence.chars() {
                prefix.push(ch);
                let t = Instant::now();
                let _ = sess.query_once_cached(&prefix, "");
                lats.push(t.elapsed().as_secs_f64() * 1000.0);
            }
        }
        lats.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let avg = lats.iter().sum::<f64>() / lats.len().max(1) as f64;
        let p95 = percentile(&lats, 0.95);
        let p99 = percentile(&lats, 0.99);
        println!(
            "[gate-interactive] 5k-UserDb typing (n={}): avg={:.2}ms p95={:.2}ms p99={:.2}ms | bigram_assoc={:.3}ms",
            lats.len(),
            avg,
            p95,
            p99,
            assoc_ms
        );
        check(
            "loaded_5k_userdb_typing_latency",
            avg <= 12.0 && p95 <= 22.0,
            format!("avg={avg:.2}ms p95={p95:.2}ms"),
        );
    }

    println!("[gate-interactive] checks={checks} failures={failures}");
    if failures > 0 {
        anyhow::bail!("interactive gate failed with {failures} failure(s)");
    }
    println!("[gate-interactive] PASS");
    Ok(())
}

/// 真实上屏日志（%APPDATA%\Tongjia\local_usage.tsv）全量神经 ON / OFF A/B 评测
fn run_eval_local(
    dict: &Arc<TjDict>,
    lm: &Arc<GramLm>,
    neural: &Option<Arc<NeuralReranker>>,
    cfg: &EngineConfig,
    custom_path: Option<&Path>,
    dump_path: Option<&Path>,
) -> Result<()> {
    let usage_path = custom_path
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("TJ_LOCAL_USAGE_PATH").map(PathBuf::from))
        .or_else(|| {
            std::env::var_os("APPDATA")
                .map(|a| PathBuf::from(a).join("Tongjia").join("local_usage.tsv"))
        })
        .ok_or_else(|| anyhow::anyhow!("无法定位 local_usage.tsv"))?;

    if !usage_path.exists() {
        anyhow::bail!("本地日志不存在: {}", usage_path.display());
    }
    let raw = fs::read_to_string(&usage_path)?;
    let mut rows: Vec<(String, String, String)> = Vec::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 6 {
            continue;
        }
        let py = cols[1].trim();
        let gold = cols[2].trim();
        let ctx = cols[3].trim();
        if py.is_empty()
            || gold.is_empty()
            || !py.bytes().all(|b| b.is_ascii_alphabetic() || b == b'\'')
        {
            continue;
        }
        rows.push((py.to_string(), gold.to_string(), ctx.to_string()));
    }
    println!(
        "[eval-local] source={} total_cases={}",
        usage_path.display(),
        rows.len()
    );

    for (label, model) in [("neural=OFF", None), ("neural=ON ", neural.clone())] {
        if model.is_none() && label.contains("ON") {
            println!("[eval-local] {label}: skipped (no neural model loaded)");
            continue;
        }
        let sess = InputSession::new(dict.clone(), lm.clone(), UserDb::in_memory(), cfg.clone())
            .with_neural(model);
        // 预热
        for wq in ["nihao", "dmx", "jintiantianqi"] {
            let _ = sess.query_once(wq, "");
        }
        let mut top1 = 0usize;
        let mut top3 = 0usize;
        let mut top5 = 0usize;
        let mut top8 = 0usize;
        let mut mrr = 0.0f64;
        let mut lats = Vec::with_capacity(rows.len());
        let mut dump_lines: Vec<String> = Vec::new();
        for (py, gold, ctx) in &rows {
            let t0 = Instant::now();
            let cands = sess.query_once(py, ctx);
            lats.push(t0.elapsed().as_secs_f64() * 1000.0);
            if dump_path.is_some() && label.contains("ON") {
                let got1 = cands.first().filter(|c| is_text_candidate(c)).map(|c| c.text.as_str()).unwrap_or("");
                dump_lines.push(format!("{py}\t{gold}\t{got1}\t{ctx}"));
            }
            if let Some(pos) = cands.iter().position(|c| is_text_candidate(c) && c.text == *gold) {
                if pos == 0 {
                    top1 += 1;
                }
                if pos < 3 {
                    top3 += 1;
                }
                if pos < 5 {
                    top5 += 1;
                }
                if pos < 8 {
                    top8 += 1;
                }
                mrr += 1.0 / (pos + 1) as f64;
            }
        }
        lats.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let n = rows.len().max(1) as f64;
        let avg_ms = lats.iter().sum::<f64>() / n;
        let p95_ms = percentile(&lats, 0.95);
        println!(
            "[eval-local] {} | n={} Top1={:.2}% ({}/{}) Top3={:.2}% Top5={:.2}% R@8={:.2}% MRR={:.4} | avg={:.2}ms p95={:.2}ms",
            label,
            rows.len(),
            top1 as f64 * 100.0 / n,
            top1,
            rows.len(),
            top3 as f64 * 100.0 / n,
            top5 as f64 * 100.0 / n,
            top8 as f64 * 100.0 / n,
            mrr / n,
            avg_ms,
            p95_ms,
        );
        if let Some(dp) = dump_path {
            if label.contains("ON") {
                fs::write(dp, dump_lines.join("\n"))?;
            }
        }
    }
    Ok(())
}

/// 3 字母简拼批量延迟基准（要求 p95 < 10ms）
fn run_bench_jp3(
    dict: &Arc<TjDict>,
    lm: &Arc<GramLm>,
    neural: &Option<Arc<NeuralReranker>>,
    cfg: &EngineConfig,
) -> Result<()> {
    const JP3_SAMPLES: &[&str] = &[
        "dmx", "wsm", "bzd", "zgr", "bjt", "xxs", "gzs", "rzg", "yyg", "sjk",
        "zfb", "wxy", "dny", "sjh", "jsj", "kfd", "cpj", "yht", "xmt", "dsj",
        "znt", "rgz", "hlw", "dzs", "yys", "glz", "fwy", "gcy", "jyz", "xzz",
        "mrz", "zsz", "qrz", "xrz", "brz", "crz", "drz", "frz", "grz", "hrz",
        "dmx", "bky", "myw", "bxh", "msj", "mwt", "zmy", "hyy", "dsm", "wbd",
        "zhm", "jtm", "mtw", "xwz", "zxc", "qwe", "rty", "dfg", "hjk", "bnm",
        "swd", "kyd", "nyd", "tyd", "gyd", "lyd", "pyd", "cyd", "zyd", "syd",
        "gjs", "sjs", "xjs", "yjs", "zjs", "djs", "bjs", "cjs", "fjs", "hjs",
    ];
    let sess = InputSession::new(dict.clone(), lm.clone(), UserDb::in_memory(), cfg.clone())
        .with_neural(neural.clone());
    for &q in &JP3_SAMPLES[..10] {
        let _ = sess.query_once(q, "");
    }
    let mut lats = Vec::with_capacity(JP3_SAMPLES.len());
    for &q in JP3_SAMPLES {
        let t0 = Instant::now();
        let _ = sess.query_once(q, "");
        lats.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    lats.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let avg = lats.iter().sum::<f64>() / lats.len().max(1) as f64;
    let p50 = percentile(&lats, 0.50);
    let p95 = percentile(&lats, 0.95);
    let p99 = percentile(&lats, 0.99);
    println!(
        "[bench-jp3] n={} avg={:.2}ms p50={:.2}ms p95={:.2}ms p99={:.2}ms (gate: p95 < 10.00ms)",
        lats.len(),
        avg,
        p50,
        p95,
        p99
    );
    if p95 >= 10.0 {
        anyhow::bail!("3-letter jianpin p95 latency {:.2}ms >= 10ms", p95);
    }
    println!("[bench-jp3] PASS");
    Ok(())
}
