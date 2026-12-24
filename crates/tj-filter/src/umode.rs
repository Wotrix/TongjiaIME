use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tj_core::{Candidate, CandidateSource, EdgeKind, PathEvidence, PathStep, WordFlags};

static CUSTOM_UMODE_DIR: OnceLock<PathBuf> = OnceLock::new();
static EXT_RADICALS: OnceLock<Option<ExtRadicalTable>> = OnceLock::new();
static AUX_INDEX: OnceLock<FxHashMap<char, Vec<AuxEntry>>> = OnceLock::new();

struct AuxEntry {
    /// 部件拼音原串（如 `mu·zi` 或 `牛牛牛`）
    parts: String,
    /// 各部件声母串（如 `mz`）
    initials: String,
    /// 部件拼音紧凑拼合（如 `muzi`）
    compact: String,
}

struct ExtRadicalTable {
    raw: String,
    /// 按 code 严格字典序排列的每行起始偏移（来自雾凇 radical_pinyin，覆盖 26,400+ BMP 汉字）
    line_starts: Vec<usize>,
}

/// 可选：供跨平台宿主（如 Android / iOS）显式指定 `umode_radicals.tsv` 所在数据目录
pub fn set_data_dir<P: AsRef<Path>>(dir: P) {
    let _ = CUSTOM_UMODE_DIR.set(dir.as_ref().to_path_buf());
}

fn find_radicals_file() -> Option<PathBuf> {
    if let Some(dir) = CUSTOM_UMODE_DIR.get() {
        let p = dir.join("umode_radicals.tsv");
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for rel in [
                "data/umode_radicals.tsv",
                "../data/umode_radicals.tsv",
                "../../data/umode_radicals.tsv",
            ] {
                let p = dir.join(rel);
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    for cand in [
        "data/umode_radicals.tsv",
        "tongjia/data/umode_radicals.tsv",
        "../data/umode_radicals.tsv",
        "../../data/umode_radicals.tsv",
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
        .join("umode_radicals.tsv");
    if manifest_fallback.exists() {
        return Some(manifest_fallback);
    }
    None
}

fn load_ext_radicals() -> Option<ExtRadicalTable> {
    let path = find_radicals_file()?;
    let raw = fs::read_to_string(path).ok()?;
    let mut line_starts = Vec::with_capacity(38_000);
    let bytes = raw.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let end = bytes[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|o| pos + o)
            .unwrap_or(bytes.len());
        if end > pos {
            line_starts.push(pos);
        }
        pos = end + 1;
    }
    Some(ExtRadicalTable { raw, line_starts })
}

impl ExtRadicalTable {
    fn line_at(&self, idx: usize) -> &str {
        let start = self.line_starts[idx];
        let rest = &self.raw[start..];
        let end = rest.find('\n').unwrap_or(rest.len());
        rest[..end].trim_end_matches('\r')
    }

    fn code_at(&self, idx: usize) -> &str {
        let line = self.line_at(idx);
        line.split('\t').next().unwrap_or("")
    }

    fn query(&self, q: &str, max_exact: usize, max_prefix: usize) -> (Vec<(&str, &str, &str)>, Vec<(&str, &str, &str)>) {
        let mut exact = Vec::new();
        let mut prefix = Vec::new();
        let start = self.line_starts.partition_point(|&off| {
            let rest = &self.raw[off..];
            let end = rest.find('\t').unwrap_or_else(|| rest.find('\n').unwrap_or(rest.len()));
            &rest[..end] < q
        });
        let mut idx = start;
        while idx < self.line_starts.len() {
            let code = self.code_at(idx);
            if code == q {
                if exact.len() < max_exact {
                    let mut cols = self.line_at(idx).split('\t');
                    let _ = cols.next();
                    if let (Some(han), Some(py), Some(parts)) = (cols.next(), cols.next(), cols.next()) {
                        exact.push((han, py, parts));
                    }
                }
            } else if q.len() >= 3 && code.starts_with(q) {
                if prefix.len() < max_prefix {
                    let mut cols = self.line_at(idx).split('\t');
                    let _ = cols.next();
                    if let (Some(han), Some(py), Some(parts)) = (cols.next(), cols.next(), cols.next()) {
                        prefix.push((han, py, parts));
                    }
                } else {
                    break;
                }
            } else {
                break;
            }
            idx += 1;
        }
        (exact, prefix)
    }
}

struct SplitCharEntry {
    code: &'static str,
    han: &'static str,
    pinyin: &'static str,
    parts: &'static str,
}

/// 常见难读叠字、合体字、人名高频字与古籍/网络热字拆字表（U 模式：u + 部件拼音）
const SPLIT_TABLE: &[SplitCharEntry] = &[
    // === 三叠字 / 四叠字 ===
    SplitCharEntry { code: "niuniuniu", han: "犇", pinyin: "bēn", parts: "牛牛牛" },
    SplitCharEntry { code: "shuishuishui", han: "淼", pinyin: "miǎo", parts: "水水水" },
    SplitCharEntry { code: "huohuohuo", han: "焱", pinyin: "yàn", parts: "火火火" },
    SplitCharEntry { code: "huohuohuohuo", han: "燚", pinyin: "yì", parts: "火火火火" },
    SplitCharEntry { code: "mumumu", han: "森", pinyin: "sēn", parts: "木木木" },
    SplitCharEntry { code: "jinjinjin", han: "鑫", pinyin: "xīn", parts: "金金金" },
    SplitCharEntry { code: "tututu", han: "垚", pinyin: "yáo", parts: "土土土" },
    SplitCharEntry { code: "shishishi", han: "磊", pinyin: "lěi", parts: "石石石" },
    SplitCharEntry { code: "ririri", han: "晶", pinyin: "jīng", parts: "日日日" },
    SplitCharEntry { code: "koukoukou", han: "品", pinyin: "pǐn", parts: "口口口" },
    SplitCharEntry { code: "renrenren", han: "众", pinyin: "zhòng", parts: "人人人" },
    SplitCharEntry { code: "lilili", han: "劦", pinyin: "xié", parts: "力力力" },
    SplitCharEntry { code: "niuniu", han: "牪", pinyin: "yàn", parts: "牛牛" },
    SplitCharEntry { code: "yuyuyu", han: "鱻", pinyin: "xiān", parts: "鱼鱼鱼" },
    SplitCharEntry { code: "mamama", han: "骉", pinyin: "biāo", parts: "马马马" },
    SplitCharEntry { code: "quanquanquan", han: "猋", pinyin: "biāo", parts: "犬犬犬" },
    SplitCharEntry { code: "yangyangyang", han: "羴", pinyin: "shān", parts: "羊羊羊" },
    SplitCharEntry { code: "lululu", han: "麤", pinyin: "cū", parts: "鹿鹿鹿" },
    SplitCharEntry { code: "checheche", han: "轰", pinyin: "hōng", parts: "车车车" },
    SplitCharEntry { code: "zhizhizhi", han: "矗", pinyin: "chù", parts: "直直直" },
    SplitCharEntry { code: "ererer", han: "聂", pinyin: "niè", parts: "耳耳耳" },
    SplitCharEntry { code: "maomaomao", han: "毳", pinyin: "cuì", parts: "毛毛毛" },
    SplitCharEntry { code: "shoushoushou", han: "掱", pinyin: "pá", parts: "手手手" },
    SplitCharEntry { code: "xinxinxin", han: "惢", pinyin: "suǒ/ruǐ", parts: "心心心" },
    SplitCharEntry { code: "baibaibai", han: "皛", pinyin: "xiǎo", parts: "白白白" },
    SplitCharEntry { code: "longlonglong", han: "龘", pinyin: "dá", parts: "龙龙龙" },
    SplitCharEntry { code: "leileilei", han: "靐", pinyin: "bìng", parts: "雷雷雷" },
    SplitCharEntry { code: "feifeifei", han: "飝", pinyin: "fēi", parts: "飞飞飞" },
    SplitCharEntry { code: "xiangxiangxiang", han: "馫", pinyin: "xīn", parts: "香香香" },
    SplitCharEntry { code: "nvnnv", han: "姦", pinyin: "jiān", parts: "女女女" },
    SplitCharEntry { code: "nvnvnv", han: "姦", pinyin: "jiān", parts: "女女女" },
    SplitCharEntry { code: "zizizi", han: "孨", pinyin: "zhuǎn", parts: "子子子" },
    SplitCharEntry { code: "beibeibei", han: "贔", pinyin: "bì", parts: "贝贝贝" },
    SplitCharEntry { code: "chongchongchong", han: "蟲", pinyin: "chóng", parts: "虫虫虫" },
    SplitCharEntry { code: "yanyanyan", han: "譶", pinyin: "tà", parts: "言言言" },
    SplitCharEntry { code: "jijiji", han: "嚞", pinyin: "zhé", parts: "吉吉吉" },
    SplitCharEntry { code: "youyouyou", han: "叒", pinyin: "ruò", parts: "又又又" },
    SplitCharEntry { code: "youyouyouyou", han: "叕", pinyin: "zhuó", parts: "又又又又" },
    SplitCharEntry { code: "yiyiyiyi", han: "亖", pinyin: "sì", parts: "一一一一" },
    // === 二叠字（人名/高频生僻字） ===
    SplitCharEntry { code: "jiji", han: "喆", pinyin: "zhé", parts: "吉吉" },
    SplitCharEntry { code: "huohuo", han: "炎", pinyin: "yán", parts: "火火" },
    SplitCharEntry { code: "mumu", han: "林", pinyin: "lín", parts: "木木" },
    SplitCharEntry { code: "renren", han: "从", pinyin: "cóng", parts: "人人" },
    SplitCharEntry { code: "tutu", han: "圭", pinyin: "guī", parts: "土土" },
    SplitCharEntry { code: "wangwang", han: "珏", pinyin: "jué", parts: "王王" },
    SplitCharEntry { code: "yuyu", han: "珏", pinyin: "jué", parts: "王玉" },
    SplitCharEntry { code: "riri", han: "昌", pinyin: "chāng", parts: "日日" },
    SplitCharEntry { code: "yueyue", han: "朋", pinyin: "péng", parts: "月月" },
    SplitCharEntry { code: "koukou", han: "吕", pinyin: "lǚ", parts: "口口" },
    SplitCharEntry { code: "shanshan", han: "出", pinyin: "chū", parts: "山山" },
    SplitCharEntry { code: "daodao", han: "刕", pinyin: "lí", parts: "刀刀" },
    SplitCharEntry { code: "gugu", han: "槑", pinyin: "méi", parts: "呆呆" },
    SplitCharEntry { code: "daidai", han: "槑", pinyin: "méi", parts: "呆呆" },
    SplitCharEntry { code: "xixi", han: "囍", pinyin: "xǐ", parts: "喜喜" },
    SplitCharEntry { code: "gege", han: "戋", pinyin: "jiān", parts: "戈戈" },
    SplitCharEntry { code: "renzhou", han: "侜", pinyin: "zhōu", parts: "人舟" },
    SplitCharEntry { code: "shuishui", han: "沝", pinyin: "zhuǐ", parts: "水水" },
    SplitCharEntry { code: "xinxin", han: "惢", pinyin: "ruǐ", parts: "心心" },
    SplitCharEntry { code: "youyou", han: "双", pinyin: "shuāng", parts: "又又" },
    SplitCharEntry { code: "dudu", han: "芔", pinyin: "huì", parts: "卉" },
    SplitCharEntry { code: "yanyan", han: "誩", pinyin: "jìng", parts: "言言" },
    SplitCharEntry { code: "cheche", han: "軎", pinyin: "wèi", parts: "车车" },
    SplitCharEntry { code: "longlong", han: "龖", pinyin: "dá", parts: "龙龙" },
    // === 常见合体字 / 易忘读音字 / 网络热字 ===
    SplitCharEntry { code: "buhua", han: "歪", pinyin: "wāi", parts: "不正" },
    SplitCharEntry { code: "buzheng", han: "歪", pinyin: "wāi", parts: "不正" },
    SplitCharEntry { code: "buhao", han: "孬", pinyin: "nāo", parts: "不好" },
    SplitCharEntry { code: "buyong", han: "甭", pinyin: "béng", parts: "不用" },
    SplitCharEntry { code: "buyao", han: "嫑", pinyin: "biáo", parts: "不要" },
    SplitCharEntry { code: "shangxia", han: "卡", pinyin: "kǎ/qiǎ", parts: "上下" },
    SplitCharEntry { code: "shangxin", han: "忐", pinyin: "tǎn", parts: "上心" },
    SplitCharEntry { code: "xiaxin", han: "忑", pinyin: "tè", parts: "下心" },
    SplitCharEntry { code: "ruishui", han: "氼", pinyin: "nì", parts: "人水" },
    SplitCharEntry { code: "renshui", han: "氼", pinyin: "nì", parts: "人水" },
    SplitCharEntry { code: "rushui", han: "汆", pinyin: "cuān", parts: "入水" },
    SplitCharEntry { code: "kaishui", han: "烎", pinyin: "yín", parts: "开火" },
    SplitCharEntry { code: "kaihuo", han: "烎", pinyin: "yín", parts: "开火" },
    SplitCharEntry { code: "zhuyao", han: "嘦", pinyin: "jiào", parts: "只要" },
    SplitCharEntry { code: "zhiyao", han: "嘦", pinyin: "jiào", parts: "只要" },
    SplitCharEntry { code: "qiangli", han: "勥", pinyin: "jiàng", parts: "强力" },
    SplitCharEntry { code: "gongfu", han: "巭", pinyin: "bū", parts: "功夫" },
    SplitCharEntry { code: "wangba", han: "兲", pinyin: "tiān", parts: "王八" },
    SplitCharEntry { code: "kouba", han: "囧", pinyin: "jiǒng", parts: "口八口" },
    SplitCharEntry { code: "riyue", han: "明", pinyin: "míng", parts: "日月" },
    SplitCharEntry { code: "yuyang", han: "鲜", pinyin: "xiān", parts: "鱼羊" },
    SplitCharEntry { code: "nvzi", han: "好", pinyin: "hǎo", parts: "女子" },
    SplitCharEntry { code: "renmu", han: "休", pinyin: "xiū", parts: "人木" },
    SplitCharEntry { code: "xiaoda", han: "尖", pinyin: "jiān", parts: "小大" },
    SplitCharEntry { code: "xiaotu", han: "尘", pinyin: "chén", parts: "小土" },
    SplitCharEntry { code: "heshou", han: "拿", pinyin: "ná", parts: "合手" },
    SplitCharEntry { code: "shoufenshou", han: "掰", pinyin: "bāi", parts: "手分手" },
    SplitCharEntry { code: "tianli", han: "男", pinyin: "nán", parts: "田力" },
    SplitCharEntry { code: "shuimu", han: "泪", pinyin: "lèi", parts: "水目" },
    SplitCharEntry { code: "shuitian", han: "沺", pinyin: "tián", parts: "水田" },
    SplitCharEntry { code: "riyi", han: "旦", pinyin: "dàn", parts: "日一" },
    SplitCharEntry { code: "rili", han: "昱", pinyin: "yù", parts: "日立" },
    SplitCharEntry { code: "richeng", han: "晟", pinyin: "shèng/chéng", parts: "日成" },
    SplitCharEntry { code: "ritian", han: "昊", pinyin: "hào", parts: "日天" },
    SplitCharEntry { code: "riwen", han: "旻", pinyin: "mín", parts: "日文" },
    SplitCharEntry { code: "rihuo", han: "炅", pinyin: "jiǒng/guì", parts: "日火" },
    SplitCharEntry { code: "rijun", han: "昀", pinyin: "yún", parts: "日匀" },
    SplitCharEntry { code: "riyun", han: "昀", pinyin: "yún", parts: "日匀" },
    SplitCharEntry { code: "rijin", han: "昕", pinyin: "xīn", parts: "日斤" },
    SplitCharEntry { code: "riyong", han: "昶", pinyin: "chǎng", parts: "永日" },
    SplitCharEntry { code: "yongri", han: "昶", pinyin: "chǎng", parts: "永日" },
    SplitCharEntry { code: "rijun", han: "晖", pinyin: "huī", parts: "日军" },
    SplitCharEntry { code: "rihan", han: "晗", pinyin: "hán", parts: "日含" },
    SplitCharEntry { code: "rihua", han: "晔", pinyin: "yè", parts: "日华" },
    SplitCharEntry { code: "rixi", han: "曦", pinyin: "xī", parts: "日羲" },
    SplitCharEntry { code: "huoqiu", han: "秋", pinyin: "qiū", parts: "禾火" },
    SplitCharEntry { code: "hehuo", han: "秋", pinyin: "qiū", parts: "禾火" },
    SplitCharEntry { code: "huoshan", han: "灿", pinyin: "càn", parts: "火山" },
    SplitCharEntry { code: "huohua", han: "烨", pinyin: "yè", parts: "火华" },
    SplitCharEntry { code: "huoxuan", han: "炫", pinyin: "xuàn", parts: "火玄" },
    SplitCharEntry { code: "huoyu", han: "煜", pinyin: "yù", parts: "火昱" },
    SplitCharEntry { code: "wangjun", han: "珺", pinyin: "jùn", parts: "王君" },
    SplitCharEntry { code: "wangwan", han: "琬", pinyin: "wǎn", parts: "王宛" },
    SplitCharEntry { code: "wangyan", han: "琰", pinyin: "yǎn", parts: "王炎" },
    SplitCharEntry { code: "wangjin", han: "瑾", pinyin: "jǐn", parts: "王堇" },
    SplitCharEntry { code: "wangyu", han: "瑜", pinyin: "yú", parts: "王俞" },
    SplitCharEntry { code: "wangxuan", han: "璇", pinyin: "xuán", parts: "王旋" },
    SplitCharEntry { code: "wanglu", han: "璐", pinyin: "lù", parts: "王路" },
    SplitCharEntry { code: "wangjing", han: "璟", pinyin: "jǐng", parts: "王景" },
    SplitCharEntry { code: "wangcan", han: "璨", pinyin: "càn", parts: "王粲" },
    SplitCharEntry { code: "wangwei", han: "玮", pinyin: "wěi", parts: "王韦" },
    SplitCharEntry { code: "wangke", han: "珂", pinyin: "kē", parts: "王可" },
    SplitCharEntry { code: "wangheng", han: "珩", pinyin: "héng", parts: "王行" },
    SplitCharEntry { code: "wangchen", han: "琛", pinyin: "chēn", parts: "王深" },
    SplitCharEntry { code: "wangqi", han: "琦", pinyin: "qí", parts: "王奇" },
    SplitCharEntry { code: "wanglin", han: "琳", pinyin: "lín", parts: "王林" },
    SplitCharEntry { code: "wangying", han: "瑛", pinyin: "yīng", parts: "王英" },
    SplitCharEntry { code: "wangyao", han: "瑶", pinyin: "yáo", parts: "王傜" },
    SplitCharEntry { code: "changhuo", han: "灰", pinyin: "huī", parts: "厂火" },
    SplitCharEntry { code: "huopie", han: "彧", pinyin: "yù", parts: "或彡" },
    SplitCharEntry { code: "mugen", han: "根", pinyin: "gēn", parts: "木艮" },
    SplitCharEntry { code: "muxin", han: "梓", pinyin: "zǐ", parts: "木辛" },
    SplitCharEntry { code: "mutong", han: "桐", pinyin: "tóng", parts: "木同" },
    SplitCharEntry { code: "jintong", han: "铜", pinyin: "tóng", parts: "金同" },
    SplitCharEntry { code: "jinming", han: "铭", pinyin: "míng", parts: "金名" },
    SplitCharEntry { code: "jinkai", han: "铠", pinyin: "kǎi", parts: "金岂" },
    SplitCharEntry { code: "jinyu", han: "钰", pinyin: "yù", parts: "金玉" },
    SplitCharEntry { code: "jinrui", han: "锐", pinyin: "ruì", parts: "金兑" },
    SplitCharEntry { code: "jinhao", han: "镐", pinyin: "gǎo/hào", parts: "金高" },
    SplitCharEntry { code: "jinjun", han: "钧", pinyin: "jūn", parts: "金匀" },
    SplitCharEntry { code: "jinze", han: "铎", pinyin: "duó", parts: "金泽" },
    SplitCharEntry { code: "jinbo", han: "铂", pinyin: "bó", parts: "金白" },
    SplitCharEntry { code: "liyu", han: "翊", pinyin: "yì", parts: "立羽" },
    SplitCharEntry { code: "lingyu", han: "翎", pinyin: "líng", parts: "令羽" },
    SplitCharEntry { code: "baochen", han: "宸", pinyin: "chén", parts: "宀辰" },
    SplitCharEntry { code: "gaoyu", han: "逖", pinyin: "tì", parts: "辶狄" },
    SplitCharEntry { code: "yutong", han: "潼", pinyin: "tóng", parts: "水童" },
    SplitCharEntry { code: "shuitong", han: "潼", pinyin: "tóng", parts: "水童" },
    SplitCharEntry { code: "shuihan", han: "涵", pinyin: "hán", parts: "水函" },
    SplitCharEntry { code: "shuize", han: "泽", pinyin: "zé", parts: "水尺" },
    SplitCharEntry { code: "shuimu", han: "沐", pinyin: "mù", parts: "水木" },
    SplitCharEntry { code: "shuixi", han: "汐", pinyin: "xī", parts: "水夕" },
    SplitCharEntry { code: "shuiqing", han: "清", pinyin: "qīng", parts: "水青" },
    SplitCharEntry { code: "caoxuan", han: "萱", pinyin: "xuān", parts: "艹宣" },
    SplitCharEntry { code: "caozhi", han: "芷", pinyin: "zhǐ", parts: "艹止" },
    SplitCharEntry { code: "caoming", han: "茗", pinyin: "míng", parts: "艹名" },
    SplitCharEntry { code: "nvjing", han: "婧", pinyin: "jìng", parts: "女青" },
    SplitCharEntry { code: "nvting", han: "婷", pinyin: "tíng", parts: "女亭" },
    SplitCharEntry { code: "nvya", han: "娅", pinyin: "yà", parts: "女亚" },
    SplitCharEntry { code: "nvna", han: "娜", pinyin: "nà", parts: "女那" },
    SplitCharEntry { code: "shixuan", han: "瑄", pinyin: "xuān", parts: "王宣" },
    SplitCharEntry { code: "wangxuan", han: "瑄", pinyin: "xuān", parts: "王宣" },
    SplitCharEntry { code: "yukun", han: "鲲", pinyin: "kūn", parts: "鱼昆" },
    SplitCharEntry { code: "pengniao", han: "鹏", pinyin: "péng", parts: "朋鸟" },
    SplitCharEntry { code: "guili", han: "魑", pinyin: "chī", parts: "鬼离" },
    SplitCharEntry { code: "guiwei", han: "魅", pinyin: "mèi", parts: "鬼未" },
    SplitCharEntry { code: "guiwang", han: "魍", pinyin: "wǎng", parts: "鬼罔" },
    SplitCharEntry { code: "guiliang", han: "魉", pinyin: "liǎng", parts: "鬼两" },
    SplitCharEntry { code: "zoushi", han: "赳", pinyin: "jiū", parts: "走丩" },
    SplitCharEntry { code: "shanfeng", han: "岚", pinyin: "lán", parts: "山风" },
];

/// U 模式拆字求值（输入如 `uniuniuniu` -> 传入 `niuniuniu`）
/// 精确匹配排最前，前缀匹配紧随其后；未命中任何部件则返回空（回退正常英文/拼音解码，绝不拦截 ubuntu/url/user！）
pub fn eval_u_mode(query: &str, raw_len: usize) -> Vec<Candidate> {
    let q = query.trim();
    if q.is_empty() || !q.bytes().all(|b| b.is_ascii_lowercase()) {
        return Vec::new();
    }

    let mut exact: Vec<(&str, &str, &str)> = Vec::new();
    let mut prefix: Vec<(usize, &str, &str, &str)> = Vec::new();

    // 1. 优先命中精选 181 条高频叠字/合体字/人名生僻字（确保 犇/淼/喆/焱/龘 等永远置顶）
    for entry in SPLIT_TABLE {
        if entry.code == q {
            exact.push((entry.han, entry.pinyin, entry.parts));
        } else if q.len() >= 2 && entry.code.starts_with(q) {
            prefix.push((entry.code.len(), entry.han, entry.pinyin, entry.parts));
        }
    }
    prefix.sort_by_key(|e| e.0);

    // 2. 补充查询 37,480 条雾凇万字级部件拆字库（覆盖 26,400+ BMP 汉字，懒加载 O(log N) 二分）
    //    仅对 >=3 字母部件组合查扩展库，避免短英文词（如 up/ui/us/uk）被拆字误抢
    if q.len() >= 3 {
        if let Some(ext) = EXT_RADICALS.get_or_init(load_ext_radicals).as_ref() {
            let (ext_exact, ext_prefix) = ext.query(q, 16, 12);
            exact.extend(ext_exact);
            for (han, py, parts) in ext_prefix {
                prefix.push((q.len() + 1, han, py, parts));
            }
        }
    }

    if exact.is_empty() && prefix.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut seen = rustc_hash::FxHashSet::default();
    for (han, pinyin, parts) in exact
        .into_iter()
        .chain(prefix.into_iter().map(|(_, h, p, pt)| (h, p, pt)))
    {
        if !seen.insert(han) {
            continue;
        }
        let mut steps = SmallVec::new();
        steps.push(PathStep {
            start: 0,
            end: raw_len as u16,
            pinyin: pinyin.to_string(),
            word: han.to_string(),
            kind: EdgeKind::Literal,
            freq: 1,
        });
        let comment = if pinyin.is_empty() {
            Some(parts.to_string())
        } else {
            Some(format!("{} · {}", pinyin, parts))
        };
        out.push(Candidate {
            text: han.to_string(),
            start: 0,
            end: raw_len as u16,
            steps,
            source: CandidateSource::Special,
            flags: WordFlags::COMMON,
            evidence: PathEvidence::default(),
            comment,
        });
        if out.len() >= 18 {
            break;
        }
    }
    out
}

fn build_aux_index() -> FxHashMap<char, Vec<AuxEntry>> {
    let mut map: FxHashMap<char, Vec<AuxEntry>> = FxHashMap::default();
    let mut insert_entry = |ch: char, compact: &str, parts: &str, initials: String| {
        if initials.is_empty() && compact.is_empty() {
            return;
        }
        let entries = map.entry(ch).or_default();
        if entries.iter().any(|e| e.initials == initials && e.compact == compact) {
            return;
        }
        entries.push(AuxEntry {
            parts: parts.to_owned(),
            initials,
            compact: compact.to_owned(),
        });
    };

    if let Some(ext) = EXT_RADICALS.get_or_init(load_ext_radicals).as_ref() {
        for idx in 0..ext.line_starts.len() {
            let line = ext.line_at(idx);
            let mut cols = line.split('\t');
            let (Some(code), Some(han), Some(_py), Some(parts)) =
                (cols.next(), cols.next(), cols.next(), cols.next())
            else {
                continue;
            };
            let mut chars = han.chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                continue;
            };
            let initials: String = parts
                .split('·')
                .filter_map(|p| p.bytes().next())
                .filter(|b| b.is_ascii_alphabetic())
                .map(|b| b.to_ascii_lowercase() as char)
                .collect();
            insert_entry(ch, code, parts, initials);
        }
    }

    // 补充精选拆字表（如 犇/淼/鑫/喆 等），确保罕见叠字也能用辅助码直出
    for entry in SPLIT_TABLE {
        let mut chars = entry.han.chars();
        let (Some(ch), None) = (chars.next(), chars.next()) else {
            continue;
        };
        let mut initials = String::new();
        if let Some(syls) = tj_core::SyllableTable::global().segment_min_syllables(entry.code) {
            for s in syls {
                if let Some(b) = s.bytes().next() {
                    initials.push(b.to_ascii_lowercase() as char);
                }
            }
        }
        insert_entry(ch, entry.code, entry.parts, initials);
    }
    map
}

/// 汉字辅助码匹配：用于常规全拼/双拼末尾加反引号 `` ` `` 筛字（如 `` li`m ``、`` li`mz ``、`` ming`ry ``）。
/// 返回 `Some((tier, parts_hint))`：
/// - `tier = 3`：精确命中完整部件声母串（如 `mz` -> 李）或完整拆拼（如 `muzi` -> 李）
/// - `tier = 2`：命中首部件声母或首部件拼音前缀（如 `m` / `mu` -> 李）
/// - `tier = 1`：命中任意非首部件声母或拼音前缀（如 `z` / `zi` -> 李）
pub fn match_aux_code(ch: char, aux: &str) -> Option<(u8, String)> {
    if aux.is_empty() || !aux.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let idx = AUX_INDEX.get_or_init(build_aux_index);
    let entries = idx.get(&ch)?;
    let mut best: Option<(u8, &str)> = None;
    for e in entries {
        let tier = if e.initials == aux || e.compact == aux {
            3
        } else if e.initials.starts_with(aux)
            || e.parts
                .split('·')
                .next()
                .is_some_and(|first| first.starts_with(aux))
        {
            2
        } else if e.parts
            .split('·')
            .skip(1)
            .any(|part| part.starts_with(aux))
            || (aux.len() == 1 && e.initials.as_bytes().contains(&aux.as_bytes()[0]))
        {
            1
        } else {
            0
        };
        if tier > 0 && best.is_none_or(|(bt, _)| tier > bt) {
            best = Some((tier, e.parts.as_str()));
            if tier == 3 {
                break;
            }
        }
    }
    best.map(|(t, p)| (t, p.to_owned()))
}

/// 返回汉字的首条自然拆字部件提示（供用户刚敲下反引号 `` ` `` 时预览提示）。
pub fn aux_hint(ch: char) -> Option<String> {
    let idx = AUX_INDEX.get_or_init(build_aux_index);
    idx.get(&ch)?.first().map(|e| e.parts.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_u_mode_split_chars() {
        let ben = eval_u_mode("niuniuniu", 10);
        assert_eq!(ben.first().map(|c| c.text.as_str()), Some("犇"));
        assert!(ben[0].comment.as_deref().unwrap_or("").contains("bēn"));

        let miao = eval_u_mode("shuishuishui", 13);
        assert_eq!(miao.first().map(|c| c.text.as_str()), Some("淼"));

        let zhe = eval_u_mode("jiji", 5);
        assert_eq!(zhe.first().map(|c| c.text.as_str()), Some("喆"));

        // 常见英文 u 开头词（ubuntu/url/user）绝不误触发拆字
        assert!(eval_u_mode("buntu", 6).is_empty());
        assert!(eval_u_mode("rl", 3).is_empty());
        assert!(eval_u_mode("ser", 4).is_empty());
    }

    #[test]
    fn test_aux_code_matching() {
        // 依赖 data/umode_radicals.tsv，若测试环境存在则全量验证常见字
        if EXT_RADICALS.get_or_init(load_ext_radicals).is_some() {
            let (t_exact, _) = match_aux_code('李', "mz").expect("李 应命中 mz(木子)");
            assert_eq!(t_exact, 3);
            let (t_first, _) = match_aux_code('李', "m").expect("李 应命中首部件 m(木)");
            assert!(t_first >= 2);
            let (t_second, _) = match_aux_code('李', "z").expect("李 应命中次部件 z(子)");
            assert!(t_second >= 1);
            let (t_ming, _) = match_aux_code('明', "ry").expect("明 应命中 ry(日月)");
            assert_eq!(t_ming, 3);
            assert!(match_aux_code('明', "k").is_none());
        }
        // 内置 SPLIT_TABLE 叠字无论外部文件是否存在都应命中
        let (t_xin, _) = match_aux_code('鑫', "jjj").expect("鑫 应命中 jjj");
        assert_eq!(t_xin, 3);
    }
}
