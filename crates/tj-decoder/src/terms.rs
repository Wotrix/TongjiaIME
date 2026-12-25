//! 领域词表与主词典并用。英文只匹配完整片段，不占用中文简拼索引。
use super::{make_word_edge, WordEdge};
use rustc_hash::FxHashMap;
use std::sync::OnceLock;
use tj_core::{
    Candidate, CandidateSource, EdgeKind, EditVector, PathEvidence, PathStep, SyllableTable,
    WordFlags,
};
use tj_dict::TjDict;
use tj_lattice::SpellingLattice;
use tj_userdb::UserDb;

const EN: &str = include_str!("../../../data/dicts/terms/english.tsv");
const CN: &str = include_str!("../../../data/dicts/cat_specialist.dict.yaml");

#[derive(Clone, Copy, Debug)]
struct Term {
    display: &'static str,
    domain: Domain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Domain {
    Bug,
    Dev,
    Ai,
    Design,
    Office,
    Finance,
    Medical,
    Engineering,
    General,
}

impl Domain {
    fn parse(domain: &str) -> Option<Self> {
        match domain {
            "bug" => Some(Self::Bug),
            "dev" => Some(Self::Dev),
            "ai" => Some(Self::Ai),
            "design" => Some(Self::Design),
            "office" => Some(Self::Office),
            "finance" => Some(Self::Finance),
            "medical" => Some(Self::Medical),
            "engineering" => Some(Self::Engineering),
            "general" => Some(Self::General),
            _ => None,
        }
    }
}

// 已有英文边保留原有回退。新添的歧义边须先通过近邻语境检查。
#[derive(Clone, Copy, Debug, Hash)]
pub(super) enum Cue {
    Optional(Domain),
    // 尚未打完的开发术语。必须有左侧动词支撑，不自动补出未输入的字母。
    DevPrefix,
    Required(Domain),
    Review,
    Archive,
    AiPrefix,
}

impl Cue {
    pub(super) fn bonus(self, before: &str, typos: u8, abbrevs: u8, suffix: usize) -> Option<f64> {
        let domain = match self {
            Self::Review => {
                return (typos == 0
                    && abbrevs == 0
                    && (["这个", "那个", "当前", "我的", "你的", "这条", "这次"]
                        .iter()
                        .any(|s| before.ends_with(s))
                        || supports(Domain::Dev, before)))
                .then_some(10.0)
            }
            Self::Archive => {
                return (typos == 0
                    && abbrevs == 0
                    && ([
                        "发个",
                        "发一个",
                        "打包成",
                        "压缩成",
                        "传个",
                        "上传",
                        "解压",
                        "发份",
                        "下载",
                    ]
                    .iter()
                    .any(|s| before.ends_with(s))
                        || supports(Domain::Office, before)))
                .then_some(10.0)
            }
            Self::AiPrefix => return Some(6.0),
            Self::DevPrefix => return (typos == 0 && abbrevs == 0 && suffix == 0
                && supports(Domain::Dev, before)).then_some(8.0),
            Self::Optional(d) | Self::Required(d) => d,
        };
        if typos == 0 && abbrevs <= 2 && supports(domain, before) {
            // 抵消中英切换的单侧或双侧代价，避免神经模型把完整术语的一部分当成错键删掉。
            Some(if suffix >= 3 { 9.6 } else { 5.2 })
        } else {
            matches!(self, Self::Optional(_)).then_some(0.0)
        }
    }
}
fn english() -> &'static FxHashMap<&'static str, Term> {
    static MAP: OnceLock<FxHashMap<&str, Term>> = OnceLock::new();
    MAP.get_or_init(|| {
        EN.lines()
            .filter(|s| !s.starts_with('#'))
            .filter_map(|s| {
                let (key, rest) = s.split_once('\t')?;
                let (domain, display) = rest.split_once('\t')?;
                Some((
                    key,
                    Term {
                        display,
                        domain: Domain::parse(domain)?,
                    },
                ))
            })
            .collect()
    })
}

pub(super) fn chinese(key: &str, syllables: &[&str]) -> Option<tj_dict::PhraseHit<'static>> {
    if syllables.len() < 3 {
        return None;
    }
    static MAP: OnceLock<FxHashMap<String, (&str, &str, u32)>> = OnceLock::new();
    let map = MAP.get_or_init(|| {
        CN.lines()
            .filter_map(|s| {
                let mut f = s.split('\t');
                let word = f.next()?;
                let py = f.next()?;
                let freq = f.next()?.parse().ok()?;
                Some((py.replace(' ', ""), (word, py, freq)))
            })
            .collect()
    });
    let &(word, py, freq) = map.get(key)?;
    py.split_whitespace()
        .eq(syllables.iter().copied())
        .then_some(tj_dict::PhraseHit {
            word,
            freq,
            flags: WordFlags::COMMON,
            syl_count: syllables.len() as u8,
        })
}

// 只看近邻汉字。短缩写应当有能搭配的动作或名词。
fn supports(domain: Domain, before: &str) -> bool {
    let ends = |words: &[&str]| words.iter().any(|s| before.ends_with(s));
    // 动词与术语之间常有体标记和量词。如“合并了一个 PR”“修复过这个 bug”。
    // 只扩展明确的工程动作，不能让单独的“一个”触发所有英文缩写。
    if matches!(domain, Domain::Dev | Domain::Bug) {
        let stem = ["一个", "这个", "那个", "几个", "这些", "个"]
            .iter().find_map(|s| before.strip_suffix(s)).unwrap_or(before);
        let verb = stem.strip_suffix(['了', '过']).unwrap_or(stem);
        if ["提交", "合并", "新建", "创建", "关闭", "打开", "处理", "修复", "回滚",
            "审批", "审核", "更新", "撤回", "解决", "检查", "查看", "跟进", "部署"]
            .iter().any(|s| verb.ends_with(s)) {
            return true;
        }
    }
    if domain == Domain::Bug {
        return ends(&[
            "一个",
            "有个",
            "几个",
            "两个",
            "多个",
            "很多",
            "个小",
            "个大",
            "有",
            "存在",
            "出现",
            "发现",
            "修复",
            "解决",
            "排查",
            "查找",
            "定位",
            "反馈",
            "提交",
            "测试",
            "复现",
            "代码",
            "程序",
            "软件",
            "系统",
            "版本",
            "报错",
            "严重的",
            "隐藏的",
            "新的",
        ]) || ["这个", "那个", "这些", "一下"].iter().any(|s| {
            before.strip_suffix(s).is_some_and(|p| {
                [
                    "修复", "解决", "定位", "复现", "发现", "排查", "反馈", "看看", "看下", "检查",
                    "改下", "查下", "修下",
                ]
                .iter()
                .any(|v| p.ends_with(v))
            })
        });
    }
    ends(&[
        "打开",
        "使用",
        "安装",
        "下载",
        "更新",
        "启动",
        "导入",
        "导出",
        "上传",
        "生成",
        "保存为",
        "另存为",
        "转换成",
        "转成",
        "查看",
        "切换到",
        "支持",
        "学习",
        "运行",
        "配置",
        "修改",
        "添加",
        "删除",
        "创建",
        "新建",
        "设置",
        "切换",
        "启用",
        "关闭",
        "打印",
        "看下",
        "检查",
        "开发",
        "调用",
        "写个",
        "用",
    ]) || match domain {
        Domain::Dev => ends(&[
            "代码", "编译", "合并", "提交", "回滚", "执行", "调试", "部署", "接口", "版本", "分支",
            "构建", "日志", "修复", "项目", "函数", "服务",
        ]),
        Domain::Ai => ends(&[
            "模型", "训练", "推理", "显卡", "显存", "加速", "调用", "向量", "识别", "语音",
        ]),
        Domain::Design => ends(&[
            "颜色",
            "色彩",
            "格式",
            "图像",
            "图层",
            "设计",
            "渲染",
            "动画",
            "视频",
            "分辨率",
            "绘制",
            "调整",
            "调色",
        ]),
        Domain::Office => ends(&[
            "表格", "文件", "表单", "文档", "编辑", "客户", "销售", "项目", "管理", "公司", "制定",
        ]),
        Domain::Finance => ends(&[
            "投资", "购买", "买入", "卖出", "财务", "基金", "股票", "计算", "分析", "公司", "跟踪",
            "持有",
        ]),
        Domain::Medical => ends(&[
            "医院", "拍", "做", "预约", "复查", "测量", "检测", "患者", "申请", "安排", "拍个",
            "做个",
        ]),
        Domain::Engineering => ends(&[
            "电路", "芯片", "设计", "绘制", "硬件", "连接", "编程", "设备", "接口", "调试",
        ]),
        _ => false,
    }
}

// 中文模型对纯英文前词缺少搭配统计，优先支持词典中的零编辑专业读法。
pub(super) fn follows_term(previous: &str, next: &str) -> bool {
    match next {
        "镜像" | "容器" | "镜像仓库" | "容器化" => {
            matches!(previous, "Docker" | "Kubernetes" | "Podman" | "Linux")
        }
        "仓库" | "分支" | "提交" | "合并" => {
            matches!(previous, "Git" | "GitHub" | "GitLab" | "Gitee")
        }
        "查询" | "索引" | "语句" | "事务" => {
            matches!(previous, "SQL" | "MySQL" | "PostgreSQL" | "SQLite")
        }
        "接口" | "请求" | "参数" | "调用" => {
            matches!(previous, "API" | "HTTP" | "HTTPS" | "RPC")
        }
        "推理" | "模型" | "训练" | "权重" => {
            matches!(previous, "AI" | "LLM" | "ONNX" | "PyTorch" | "TensorFlow")
        }
        "显存" | "加速" | "驱动" => matches!(previous, "GPU" | "CUDA" | "NVIDIA"),
        "组件" | "布局" | "设计" => {
            matches!(previous, "UI" | "UX" | "Figma" | "React" | "Vue")
        }
        "图层" | "蒙版" => matches!(previous, "Photoshop" | "PSD" | "Figma"),
        "导出" | "格式" | "文档" => matches!(previous, "PDF" | "Word" | "Excel" | "CSV"),
        "表格" | "公式" | "单元格" => matches!(previous, "Excel" | "CSV" | "WPS"),
        _ => false,
    }
}

// 标识符须从头到尾都能由动作与完整单词组成。
fn identifier(raw: &str, dict: &TjDict) -> bool {
    if !(7..=40).contains(&raw.len()) {
        return false;
    }
    let Some(tail) = [
        "get", "set", "is", "has", "check", "load", "save", "create", "update", "delete", "fetch",
        "parse", "handle", "render", "build", "register", "find", "open", "close", "use", "add",
        "remove", "on", "init", "read", "write", "reset", "clear", "user", "file", "data",
        "request", "response",
    ]
    .iter()
    .find_map(|s| raw.strip_prefix(s)) else {
        return false;
    };
    if tail.len() < 4 || SyllableTable::global().segment_min_syllables(raw).is_some() {
        return false;
    }
    let mut reachable = [false; 41];
    reachable[0] = true;
    for i in 0..tail.len() {
        if !reachable[i] {
            continue;
        }
        for end in i + 2..=(i + 16).min(tail.len()) {
            let w = &tail[i..end];
            if matches!(
                w,
                "id" | "url"
                    | "info"
                    | "uuid"
                    | "dto"
                    | "params"
                    | "props"
                    | "auth"
                    | "ctx"
                    | "api"
                    | "json"
                    | "db"
                    | "config"
                    | "html"
                    | "by"
            ) || (w.len() >= 4
                && (english().contains_key(w)
                    || dict
                        .lookup_english_exact(w)
                        .is_some_and(|h| h.display.eq_ignore_ascii_case(w) && h.freq >= 500)))
            {
                reachable[end] = true;
            }
        }
    }
    reachable[tail.len()]
}

/// 返回是否命中了可信整词，避免后续局部纠错重新拆分英文。
pub(super) fn whole(
    raw: &str,
    ctx: &str,
    dict: &TjDict,
    db: &UserDb,
    out: &mut Vec<Candidate>,
) -> bool {
    let n = raw.len();
    if !(2..=40).contains(&n) || !raw.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    let explicit_case = raw.bytes().any(|c| c.is_ascii_uppercase());
    let lower;
    let key = if explicit_case {
        lower = raw.to_ascii_lowercase();
        lower.as_str()
    } else {
        raw
    };
    let term = english().get(key);
    let display = if let Some(t) = term {
        if explicit_case {
            raw
        } else {
            t.display
        }
    } else if identifier(key, dict) {
        raw
    } else {
        return false;
    };
    if db.is_blocked(key, display)
        || !db.lookup_phrase(key).is_empty()
        || !db.lookup_cell_phrase(key).is_empty()
    {
        return false;
    }
    let best = out
        .iter()
        .find(|c| c.is_full_coverage(n) && c.source != CandidateSource::English);
    let chinese_word = best.is_some_and(|c| {
        c.steps.len() == 1
            && c.evidence.edits.is_clean()
            && c.steps[0].freq >= 1500
            && c.steps[0].kind == EdgeKind::Exact
    });
    let supported = term.is_some_and(|t| supports(t.domain, ctx));
    let confident = explicit_case
        || supported
        || (!chinese_word && n >= 4 && !SyllableTable::global().is_normal_syllable(raw));
    if !confident
        && out
            .iter()
            .any(|c| c.text == display && c.source != CandidateSource::English)
    {
        return false;
    }
    // 已有带大小写的连写标识符时保留它，如 Gitcommit。带空格命令仍可选。
    let joined = if display.contains(' ') && term.is_some_and(|t| t.domain == Domain::Dev) {
        out.iter()
            .find(|c| c.is_full_coverage(n) && c.text != raw && c.text.eq_ignore_ascii_case(key))
    } else {
        None
    };
    let target = if let Some(c) = joined {
        c.score() - 0.2
    } else if confident {
        // 词典中同一编码还可能对应长释义（JPEG、HDMI 等）。完整拼写优先。
        out.iter()
            .filter(|c| c.is_full_coverage(n))
            .map(Candidate::score)
            .reduce(f64::max)
            .unwrap_or(0.0)
            + 4.0
    } else {
        best.map_or(0.0, Candidate::score) - 0.2
    };
    if let Some(c) = out.iter_mut().find(|c| {
        c.source == CandidateSource::English && c.text == display && c.is_full_coverage(n)
    }) {
        let delta = (target - c.score()).max(0.0);
        c.evidence.add_rule(delta);
        return confident;
    }
    let end = n as u16;
    out.push(Candidate {
        text: display.into(),
        start: 0,
        end,
        source: CandidateSource::English,
        flags: WordFlags::ENGLISH,
        comment: None,
        evidence: PathEvidence {
            lex_score: target,
            ..Default::default()
        },
        steps: smallvec::smallvec![PathStep {
            start: 0,
            end,
            word: display.into(),
            pinyin: raw.into(),
            freq: 80_000,
            kind: EdgeKind::English
        }],
    });
    confident
}

fn dev_prefix(key: &str) -> bool {
    static PREFIXES: OnceLock<rustc_hash::FxHashSet<&str>> = OnceLock::new();
    PREFIXES.get_or_init(|| {
        let mut set = rustc_hash::FxHashSet::default();
        for (&term, t) in english() {
            if t.domain == Domain::Dev && term.is_ascii() && term.len() >= 4 {
                for i in 1..term.len().min(10) {
                    set.insert(&term[..i]);
                }
            }
        }
        set
    }).contains(key)
}

fn is_ai_compound_tail(tail: &str) -> bool {
    matches!(
        tail,
        "shurufa"
            | "srf"
            | "yuyinshurufa"
            | "yuyinsrf"
            | "yuyinshibie"
            | "damoxing"
            | "moxing"
            | "zhushou"
            | "huitu"
            | "shengcheng"
            | "yingyong"
            | "gongju"
            | "biancheng"
            | "daima"
            | "fanyi"
            | "xiezuo"
            | "sousuo"
            | "huihua"
            | "shengtu"
            | "shipin"
            | "yinpin"
            | "yuyin"
            | "kefu"
            | "wenda"
            | "duihua"
            | "jishu"
            | "chanpin"
            | "xitong"
            | "pingtai"
            | "xinpian"
            | "suanli"
            | "suanfa"
            | "yinqing"
            | "kuangjia"
            | "nengli"
            | "gongneng"
            | "fuwu"
            | "shidai"
            | "anquan"
            | "ruanjian"
            | "chajian"
            | "wangye"
            | "jiaocheng"
            | "kecheng"
            | "chuangzuo"
            | "sheji"
            | "bangong"
            | "fenxi"
            | "shibie"
            | "tuijian"
            | "jiance"
            | "chuli"
            | "shenhe"
            | "zongjie"
            | "gaixie"
            | "runse"
            | "jianji"
            | "peiyin"
            | "kelong"
            | "shuziren"
            | "zhinengti"
            | "daili"
    )
}

/// 句首高置信短缩写（仅在整串无法纯中文全拼覆盖且无高频 1-Edit 中文纠错词时触发，
/// 让 `appduan -> App端`、`abceshi -> AB测试`、`prhebing -> PR合并`、`okde -> OK的` 零切换直出）。
const HEAD_ACRONYMS: &[(&str, &str)] = &[
    ("app", "App"),
    ("web", "Web"),
    ("ios", "iOS"),
    ("mac", "Mac"),
    ("api", "API"),
    ("sdk", "SDK"),
    ("gpu", "GPU"),
    ("cpu", "CPU"),
    ("sql", "SQL"),
    ("pdf", "PDF"),
    ("ppt", "PPT"),
    ("csv", "CSV"),
    ("llm", "LLM"),
    ("mcp", "MCP"),
    ("bgm", "BGM"),
    ("ab", "AB"),
    ("pr", "PR"),
    ("pm", "PM"),
    ("hr", "HR"),
    ("qa", "QA"),
    ("ok", "OK"),
    ("ui", "UI"),
    ("ux", "UX"),
    ("pc", "PC"),
    ("ip", "IP"),
];

/// 单字母/短缩写固定中文构词（仅在整串非合法纯中文全拼时召回，无上文对高频简拼词主动礼让，有上文交由 8×448 升首）。
const SINGLE_LETTER_CN_COMPOUNDS: &[(&str, &str, f64)] = &[
    ("bduan", "B端", 1.8),
    ("cduan", "C端", 2.6),
    ("gduan", "G端", 1.8),
    ("aduan", "A端", 1.8),
    ("nbei", "N倍", 2.2),
    ("qban", "Q版", 1.2),
    ("kge", "K歌", 1.2),
    ("txu", "T恤", 1.2),
    ("xguang", "X光", 1.2),
    ("appduan", "App端", 0.0),
    ("webduan", "Web端", 0.0),
    ("pcduan", "PC端", 0.0),
    ("okde", "OK的", 0.0),
    ("okle", "OK了", 0.0),
    ("okba", "OK吧", 0.0),
    ("okma", "OK吗", 0.0),
];

pub(super) fn mixed(
    lattice: &SpellingLattice,
    dict: &TjDict,
    prefix: &[bool],
    db: &UserDb,
    graph: &mut [Vec<WordEdge>],
) {
    let s = &lattice.input;
    let raw = &s.clean;
    let n = raw.len();
    // ai 单独输入仍按「爱」处理。当后缀属于高置信科技/产品语义尾且整串无纯中文高频整词撞车时引入 AI。
    if n >= 4
        && s.raw_no_apos.starts_with("ai")
        && !s.crosses_soft_boundary(0, 2)
        && is_ai_compound_tail(&raw[2..])
        && dict
            .phrase_span(raw)
            .and_then(|(st, _)| dict.phrase_entry_at(st))
            .is_none_or(|h| h.freq < 500)
        && !db.is_blocked("ai", "AI")
        && !graph[0]
            .iter()
            .any(|e| e.kind == EdgeKind::English && e.end == 2)
    {
        let mut edits = EditVector::default();
        edits.add_kind(EdgeKind::English);
        let mut edge = make_word_edge(
            0,
            2,
            "AI".into(),
            "ai".into(),
            100_000,
            EdgeKind::English,
            edits,
            0.0,
            WordFlags::ENGLISH,
        );
        edge.cue = Some(Cue::AiPrefix);
        graph[0].push(edge);
    }
    if n < 3
        || (lattice.has_exact_full_cover && !s.soft_boundaries.iter().any(|&b| b))
        || !s
            .raw_no_apos
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    {
        return;
    }
    // 单字母/短缩写固定中文构词（B端 / C端 / App端 / OK的 / Q版 / K歌 / T恤 / X光 等）：
    // 仅在非合法纯中文全拼（!has_exact_full_cover）时精确整串注入，不干扰高频纯中文简拼首选；
    // 命中固定整词后直接返回，避免后续 `HEAD_ACRONYMS` 再拆出 `App段/OK德` 等分段噪音反压整词。
    if !lattice.has_exact_full_cover && !s.soft_boundaries.iter().any(|&b| b) {
        if let Some(&(_, display, pen)) = SINGLE_LETTER_CN_COMPOUNDS
            .iter()
            .find(|&&(k, _, _)| k == raw)
        {
            if !db.is_blocked(raw, display)
                && !db.is_blocked("*", display)
                && !graph[0]
                    .iter()
                    .any(|e| e.end as usize == n && e.word == display)
            {
                graph[0].push(make_word_edge(
                    0,
                    n as u16,
                    display.into(),
                    raw.clone(),
                    15_000,
                    EdgeKind::Exact,
                    EditVector::default(),
                    pen,
                    WordFlags::COMMON,
                ));
            }
            return;
        }
    }
    if n < 4 {
        return;
    }
    // 反向做一次可达性检查，拒绝只识别了开头、留下拼不成音节的尾巴。
    let mut suffix = vec![false; n + 1];
    suffix[n] = true;
    for i in (0..n).rev() {
        suffix[i] = lattice.edges_from[i]
            .iter()
            .any(|e| e.kind == EdgeKind::Exact && suffix[e.end as usize]);
    }
    // 句首高置信短缩写（App端 / AB测试 / PR合并 / PM需求 / HR通知 / QA测试 等）：
    // 仅在无法纯中文全拼覆盖、无高频 1-Edit 中文纠错整词抢占、且尾部 100% 为合法精确拼音覆盖时注入；
    // 对 2 字母短缩写额外要求尾部至少 2 个完整音节（防 `pchui` 等半拼被拆成 `PC会`）。
    if !lattice.has_exact_full_cover {
        let has_high_freq_typo_cover = graph[0]
            .iter()
            .any(|e| e.end as usize == n && e.edits.total_typos() == 1 && e.freq >= 2_000);
        if !has_high_freq_typo_cover {
            let syl_tbl = SyllableTable::global();
            for &(key, display) in HEAD_ACRONYMS {
                let klen = key.len();
                let min_tail = if klen == 2 { 4 } else { 2 };
                if klen + min_tail <= n
                    && raw.starts_with(key)
                    && suffix[klen]
                    && !s.crosses_soft_boundary(0, klen)
                    && (klen >= 3
                        || syl_tbl
                            .segment_min_syllables(&raw[klen..])
                            .is_some_and(|segs| segs.len() >= 2))
                    && !db.is_blocked(key, display)
                    && !graph[0]
                        .iter()
                        .any(|e| e.kind == EdgeKind::English && e.end as usize == klen)
                {
                    let mut edits = EditVector::default();
                    edits.add_kind(EdgeKind::English);
                    let mut edge = make_word_edge(
                        0,
                        klen as u16,
                        display.into(),
                        key.into(),
                        100_000,
                        EdgeKind::English,
                        edits,
                        0.0,
                        WordFlags::ENGLISH,
                    );
                    edge.cue = Some(Cue::AiPrefix);
                    graph[0].push(edge);
                    break;
                }
            }
        }
    }
    let index = english();
    // 极短片段只在已经出现英文词的开发语境里接受，普通拼音优先。
    if n >= 9 && !lattice.has_exact_full_cover {
        for start in n.saturating_sub(9).max(6)..n {
            let key = &raw[start..];
            if (key.len() < 3 && !key.starts_with(['i', 'v', 'u']))
                || s.crosses_soft_boundary(start, n) || index.contains_key(key)
                || !dev_prefix(key) || SyllableTable::global().segment_min_syllables(key).is_some()
                || db.is_blocked(key, key)
            {
                continue;
            }
            let mut edits = EditVector::default();
            edits.add_kind(EdgeKind::English);
            let mut edge = make_word_edge(start as u16, n as u16, key.into(), key.into(),
                60_000, EdgeKind::English, edits, 1.5, WordFlags::ENGLISH);
            edge.cue = Some(Cue::DevPrefix);
            graph[start].push(edge);
        }
    }
    for start in 0..n - 1 {
        for end in start + 2..=(start + 24).min(n) {
            if !suffix[end] || (start == 0 && end == n) {
                continue;
            }
            let key = &raw[start..end];
            let Some(t) = index.get(key) else {
                continue;
            };
            let joined = s.crosses_soft_boundary(start, end);
            if joined
                && !(key == "bug"
                    && start > 0
                    && end == n
                    && s.soft_boundaries[end - 1]
                    && !s.soft_boundaries[start + 1])
            {
                continue;
            }
            if db.is_blocked(key, t.display) {
                continue;
            }
            let explicit = start > 0 && s.soft_boundaries[start] && !joined;
            if !explicit && lattice.has_exact_full_cover {
                continue;
            }
            if end < n && !s.soft_boundaries[end] && !prefix[start] && key != "bug" {
                continue;
            }
            if start == 0 && (key.len() < 4 || n - end < 3) {
                continue;
            }
            if end < n
                && !s.soft_boundaries[end]
                && matches!(raw.as_bytes()[end], b'a' | b'e' | b'o')
            {
                continue;
            }
            let paired = if !explicit && start >= 3 && prefix[start] && end < n {
                let tail = &raw[end..];
                match key {
                    "pr" if [
                        "xuyao", "yao", "xiugai", "hebing", "shenhe", "tijiao", "huigun", "meiyou",
                        "yijing",
                    ]
                    .iter()
                    .any(|w| tail.starts_with(w)) =>
                    {
                        Some(Cue::Review)
                    }
                    "zip"
                        if ["gei", "wenjian", "yasuo", "bao", "fadao", "chuan"]
                            .iter()
                            .any(|w| tail.starts_with(w)) =>
                    {
                        Some(Cue::Archive)
                    }
                    _ => None,
                }
            } else {
                None
            };
            let edges = &mut graph[start];
            if let Some(e) = edges
                .iter_mut()
                .find(|e| e.kind == EdgeKind::English && e.end as usize == end)
            {
                if !explicit && start > 0 && (key.len() <= 3 || t.domain == Domain::Dev) {
                    e.cue = paired.or(Some(Cue::Optional(t.domain)));
                }
                continue;
            }
            if paired.is_none() && !explicit && key.len() < 3 && (start == 0 || end < n) {
                continue;
            }
            let mut edits = EditVector::default();
            edits.add_kind(EdgeKind::English);
            let mut edge = make_word_edge(
                start as u16,
                end as u16,
                t.display.into(),
                key.into(),
                100_000,
                EdgeKind::English,
                edits,
                if explicit { 0.0 } else { 1.5 },
                WordFlags::ENGLISH,
            );
            if paired.is_some() {
                edge.cue = paired;
            } else if !explicit && (key.len() <= 3 || joined || !prefix[start]) {
                edge.cue = Some(Cue::Required(t.domain));
            } else if start > 0 && t.domain == Domain::Dev {
                edge.cue = Some(Cue::Optional(t.domain));
            }
            edges.push(edge);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn term_tables_are_unambiguous() {
        let rows = EN.lines().filter(|s| !s.starts_with('#') && !s.is_empty());
        assert_eq!(
            rows.clone().count(),
            english().len(),
            "invalid or duplicate key"
        );
        for (key, t) in english() {
            assert!(
                (2..=24).contains(&key.len())
                    && key
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
                "{key}"
            );
            assert!(
                t.display.is_ascii() && !t.display.trim().is_empty(),
                "{key}"
            );
        }
        let mut keys = std::collections::HashSet::new();
        for line in CN
            .lines()
            .skip_while(|s| *s != "...")
            .skip(1)
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            let mut fields = line.split('\t');
            let word = fields.next().unwrap();
            let syllables: Vec<_> = fields.next().unwrap().split_whitespace().collect();
            let key = syllables.concat();
            assert!(keys.insert(key.clone()), "{key}");
            assert_eq!(word.chars().count(), syllables.len(), "{word}");
            assert_eq!(chinese(&key, &syllables).unwrap().word, word);
        }
        assert!(!keys.is_empty());
    }
}
