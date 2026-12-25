//! 中文人名与称呼形态学模块（纯语言学规则，零特定人名白名单）：
//! 1. 百家高频单姓、常见复姓与多音姓氏专属读音映射；
//! 2. 「姓氏 + 称呼后缀」动态合成（覆盖 3,500+ 零漏词组合，如 赵总/单总/查总/欧阳总/解老师）；
//! 3. 未收录 3 字素人姓名动态合成（百家姓 + 高频起名用字，解决 周亦辰/王俊豪/张梓萱 等硬拆）；
//! 4. 姓氏引导上文（如「我姓 + shan/zha/qu/qiu/xie/piao」）精准提权多音姓氏单字。

use smallvec::SmallVec;
use tj_core::SyllableTable;
use tj_dict::TjDict;
use tj_lattice::SpellingLattice;

/// 动态合成的人名或称呼候选。
#[derive(Debug, Clone)]
pub(crate) struct SynthesizedName {
    pub word: String,
    pub pinyin: String,
    pub freq: u32,
    /// 是否需要温和托底（仅对词典未收录或被冷门/错拼词压制的合成称呼与 OOV 人名开启，
    /// 绝不覆盖主词典已有的高频常规普通词如「理解」「成功」）。
    pub solo_floor: Option<f64>,
    pub ctx_floor: Option<f64>,
}

/// 称呼后缀元数据：(拼音无撇号, 汉字, 音节数, 是否强称呼后缀, 合成基准词频)
/// 强称呼后缀（如 总/老师/经理/博士/医生）极少与日常普通词撞车，允许独立托底；
/// 轻称呼后缀（如 哥/姐/叔/姨）在无高频常规词撞车或人名语境下才托底。
const TITLE_SUFFIXES: &[(&str, &str, u8, bool, u32)] = &[
    ("zong", "总", 1, true, 3_600),
    ("laoshi", "老师", 2, true, 4_500),
    ("jingli", "经理", 2, true, 3_600),
    ("zhuren", "主任", 2, true, 3_200),
    ("yisheng", "医生", 2, true, 3_600),
    ("boshi", "博士", 2, true, 3_200),
    ("jiaoshou", "教授", 2, true, 3_200),
    ("lvshi", "律师", 2, true, 3_000),
    ("xiansheng", "先生", 2, true, 3_800),
    ("nvshi", "女士", 2, true, 3_600),
    ("tongxue", "同学", 2, true, 3_200),
    ("xiaozhang", "校长", 2, true, 2_800),
    ("yuanzhang", "院长", 2, true, 2_800),
    ("shuji", "书记", 2, true, 2_800),
    ("jiaolian", "教练", 2, true, 2_800),
    ("daifu", "大夫", 2, true, 2_600),
    ("shifu", "师傅", 2, true, 2_800),
    ("ge", "哥", 1, false, 2_600),
    ("jie", "姐", 1, false, 2_600),
    ("shu", "叔", 1, false, 2_200),
    ("yi", "姨", 1, false, 2_200),
    ("gong", "工", 1, false, 2_000),
    ("dao", "导", 1, false, 2_000),
];

/// 常见复姓表：(拼音无撇号, 带撇号拼音, 汉字)
const COMPOUND_SURNAMES: &[(&str, &str, &str)] = &[
    ("ouyang", "ou'yang", "欧阳"),
    ("sima", "si'ma", "司马"),
    ("shangguan", "shang'guan", "上官"),
    ("zhuge", "zhu'ge", "诸葛"),
    ("situ", "si'tu", "司徒"),
    ("duanmu", "duan'mu", "端木"),
    ("nangong", "nan'gong", "南宫"),
    ("murong", "mu'rong", "慕容"),
    ("dongfang", "dong'fang", "东方"),
    ("xiahou", "xia'hou", "夏侯"),
    ("huangfu", "huang'fu", "皇甫"),
    ("yuchi", "yu'chi", "尉迟"),
    ("gongsun", "gong'sun", "公孙"),
    ("zhangsun", "zhang'sun", "长孙"),
    ("yuwen", "yu'wen", "宇文"),
    ("xuanyuan", "xuan'yuan", "轩辕"),
    ("linghu", "ling'hu", "令狐"),
    ("zhongli", "zhong'li", "钟离"),
    ("dugu", "du'gu", "独孤"),
    ("baili", "bai'li", "百里"),
    ("ximen", "xi'men", "西门"),
    ("tuoba", "tuo'ba", "拓跋"),
    ("xianyu", "xian'yu", "鲜于"),
    ("helian", "he'lian", "赫连"),
];

/// 高频单姓按读音索引（同音按全国人口频次降序，最多取前 2 姓；多音姓氏已归入其姓氏专有读音）。
/// 覆盖中国 96%+ 人口姓氏及全部经典多音姓氏（单 shan / 查 zha / 区 qu / 仇 qiu / 解 xie / 朴 piao / 曾 zeng 等）。
fn single_surnames_for_syllable(syl: &str) -> &'static [char] {
    match syl {
        "wang" => &['王', '汪'],
        "li" => &['李', '黎'],
        "zhang" => &['张', '章'],
        "liu" => &['刘', '柳'],
        "chen" => &['陈'],
        "yang" => &['杨'],
        "huang" => &['黄'],
        "zhao" => &['赵'],
        "wu" => &['吴', '武'],
        "zhou" => &['周'],
        "xu" => &['徐', '许'],
        "sun" => &['孙'],
        "ma" => &['马'],
        "zhu" => &['朱', '祝'],
        "hu" => &['胡'],
        "guo" => &['郭'],
        "he" => &['何', '贺'],
        "lin" => &['林'],
        "gao" => &['高'],
        "luo" => &['罗'],
        "zheng" => &['郑'],
        "liang" => &['梁'],
        "xie" => &['谢', '解'],
        "song" => &['宋'],
        "tang" => &['唐', '汤'],
        "han" => &['韩'],
        "deng" => &['邓'],
        "feng" => &['冯'],
        "cao" => &['曹'],
        "peng" => &['彭'],
        "zeng" => &['曾'],
        "xiao" => &['肖', '萧'],
        "tian" => &['田'],
        "dong" => &['董'],
        "pan" => &['潘'],
        "yuan" => &['袁'],
        "cai" => &['蔡'],
        "jiang" => &['蒋', '姜', '江'],
        "yu" => &['余', '于', '俞'],
        "du" => &['杜'],
        "ye" => &['叶'],
        "cheng" => &['程'],
        "wei" => &['魏', '韦'],
        "su" => &['苏'],
        "lv" => &['吕'],
        "ding" => &['丁'],
        "ren" => &['任'],
        "lu" => &['卢', '陆'],
        "yao" => &['姚'],
        "shen" => &['沈'],
        "zhong" => &['钟'],
        "cui" => &['崔'],
        "tan" => &['谭'],
        "fan" => &['范'],
        "liao" => &['廖'],
        "shi" => &['石', '史', '施'],
        "jin" => &['金', '靳'],
        "jia" => &['贾'],
        "xia" => &['夏'],
        "fu" => &['傅', '付'],
        "fang" => &['方'],
        "zou" => &['邹'],
        "xiong" => &['熊'],
        "bai" => &['白', '柏'],
        "meng" => &['孟'],
        "qin" => &['秦', '覃'],
        "qiu" => &['邱', '仇'],
        "hou" => &['侯'],
        "yin" => &['尹', '殷'],
        "xue" => &['薛'],
        "yan" => &['闫', '严', '颜'],
        "duan" => &['段'],
        "lei" => &['雷'],
        "long" => &['龙'],
        "tao" => &['陶'],
        "mao" => &['毛'],
        "hao" => &['郝'],
        "gu" => &['顾', '谷'],
        "gong" => &['龚'],
        "shao" => &['邵'],
        "wan" => &['万'],
        "qian" => &['钱'],
        "lai" => &['赖'],
        "hong" => &['洪'],
        "mo" => &['莫'],
        "kong" => &['孔'],
        "kang" => &['康'],
        "ni" => &['倪'],
        "dai" => &['戴'],
        "chang" => &['常'],
        "wen" => &['温', '文'],
        "qiao" => &['乔'],
        "an" => &['安'],
        "yi" => &['易'],
        "niu" => &['牛'],
        "qi" => &['齐', '祁'],
        "xing" => &['邢'],
        "ge" => &['葛', '盖'],
        "miao" => &['苗', '缪'],
        "zhuang" => &['庄'],
        "fei" => &['费'],
        "ji" => &['季', '纪'],
        "tong" => &['童'],
        "ou" => &['欧'],
        "bian" => &['边'],
        "shan" => &['单'],
        "zha" => &['查'],
        "qu" => &['区', '曲'],
        "piao" => &['朴'],
        "chong" => &['种'],
        "zhai" => &['翟'],
        "hua" => &['华'],
        "yue" => &['岳', '乐'],
        "sheng" => &['盛'],
        "ning" => &['宁'],
        "jing" => &['景'],
        "pei" => &['裴'],
        "bao" => &['鲍', '包'],
        "zhan" => &['詹'],
        "ran" => &['冉'],
        "dou" => &['窦'],
        "mu" => &['穆'],
        "guan" => &['关'],
        "bi" => &['毕'],
        "tu" => &['涂'],
        "pang" => &['庞'],
        "lan" => &['蓝'],
        "xiang" => &['向', '项'],
        "ke" => &['柯'],
        "ruan" => &['阮'],
        "min" => &['闵'],
        "ouyang" => &[],
        _ => &[],
    }
}

/// 多音姓氏专用映射：在「我姓 / 他姓 / 贵姓」等姓氏语境下，返回极易被普通高频字掩盖的姓氏单字。
pub(crate) fn polyphonic_surname_for_syllable(syl: &str) -> Option<char> {
    match syl {
        "shan" => Some('单'),
        "zha" => Some('查'),
        "qu" => Some('区'),
        "qiu" => Some('仇'),
        "xie" => Some('解'),
        "piao" => Some('朴'),
        "zeng" => Some('曾'),
        "ge" => Some('盖'),
        "chong" => Some('种'),
        "zhai" => Some('翟'),
        "miao" => Some('缪'),
        "qin" => Some('覃'),
        "bai" => Some('柏'),
        "yue" => Some('乐'),
        "ren" => Some('任'),
        "hua" => Some('华'),
        _ => None,
    }
}

/// 仅在无上文下允许触发「未收录 3 字素人姓名」合成的全国核心高频单姓（覆盖 80%+ 人口），
/// 避免冷门姓氏与 3 音节普通错拼（如 顾娜曦/毕娜星/穆安琳/边辰歌/龚恩德）误撞；
/// 显式人名语境（`in_name_ctx`）下仍放开全部 ~150 姓。
fn is_core_oov_name_surname_syllable(syl: &str) -> bool {
    matches!(
        syl,
        "wang" | "li" | "zhang" | "liu" | "chen" | "yang" | "huang" | "zhao" | "wu" | "zhou"
            | "xu" | "sun" | "ma" | "zhu" | "hu" | "guo" | "he" | "lin" | "gao" | "luo"
            | "zheng" | "liang" | "xie" | "song" | "tang" | "han" | "deng" | "feng" | "cao"
            | "peng" | "zeng" | "xiao" | "tian" | "dong" | "pan" | "yuan" | "cai" | "jiang"
            | "yu" | "du" | "ye" | "cheng" | "su" | "lv" | "shen"
    )
}

/// 高频现代中文起名用字表（按音节索引，仅收高辨识、低歧义的经典名用字，按起名常见度降序）。
fn given_name_chars_for_syllable(syl: &str) -> &'static [char] {
    match syl {
        "bo" => &['博', '波'],
        "chen" => &['辰', '晨', '宸'],
        "cheng" => &['诚', '程', '成'],
        "chi" => &['驰'],
        "chao" => &['超'],
        "dan" => &['丹'],
        "fan" => &['凡', '帆'],
        "fang" => &['芳'],
        "fei" => &['菲', '飞'],
        "feng" => &['峰', '锋'],
        "han" => &['涵', '晗', '翰'],
        "hang" => &['航'],
        "hao" => &['浩', '豪', '昊'],
        "he" => &['赫'],
        "heng" => &['恒'],
        "hong" => &['鸿', '宏'],
        "hui" => &['慧', '辉'],
        "jia" => &['嘉', '佳'],
        "jian" => &['健', '建'],
        "jie" => &['杰', '洁'],
        "jin" => &['锦', '瑾'],
        "jing" => &['静', '晶', '景'],
        "juan" => &['娟'],
        "jun" => &['俊', '骏', '军'],
        "kai" => &['凯', '楷'],
        "kang" => &['康'],
        "kun" => &['坤'],
        "lan" => &['岚', '兰'],
        "lang" => &['朗'],
        "lei" => &['磊', '蕾'],
        "li" => &['莉', '丽'],
        "liang" => &['亮'],
        "lin" => &['琳', '霖', '林'],
        "ling" => &['玲', '灵'],
        "lu" => &['璐', '露'],
        "mei" => &['梅', '美'],
        "meng" => &['梦', '萌'],
        "min" => &['敏'],
        "ming" => &['明', '铭'],
        "mo" => &['墨', '沫'],
        "mu" => &['沐'],
        "nan" => &['楠'],
        "ning" => &['宁', '凝'],
        "nuo" => &['诺'],
        "peng" => &['鹏'],
        "ping" => &['萍', '平'],
        "qi" => &['琪', '琦', '棋'],
        "qian" => &['谦', '倩', '茜'],
        "qiang" => &['强'],
        "qiao" => &['乔', '巧'],
        "qin" => &['琴', '勤'],
        "qing" => &['清', '晴', '青'],
        "ran" => &['然'],
        "rong" => &['蓉', '荣'],
        "ru" => &['茹', '如'],
        "rui" => &['瑞', '睿'],
        "ruo" => &['若'],
        "shan" => &['珊'],
        "shi" => &['诗'],
        "shu" => &['舒'],
        "si" => &['思'],
        "tao" => &['涛'],
        "teng" => &['腾'],
        "ting" => &['婷', '廷'],
        "tong" => &['彤', '桐', '童'],
        "wan" => &['婉'],
        "wei" => &['伟', '薇', '维'],
        "wen" => &['文', '雯'],
        "xi" => &['曦', '熙', '汐'],
        "xia" => &['霞'],
        "xiang" => &['翔', '祥'],
        "xiao" => &['晓', '潇'],
        "xin" => &['欣', '鑫'],
        "xing" => &['星'],
        "xiu" => &['秀'],
        "xu" => &['旭', '栩'],
        "xuan" => &['轩', '萱', '璇'],
        "xue" => &['雪'],
        "ya" => &['雅'],
        "yan" => &['妍', '燕', '艳'],
        "yang" => &['阳', '洋'],
        "yao" => &['瑶', '耀'],
        "ye" => &['烨'],
        "yi" => &['亦', '奕', '怡', '逸'],
        "ying" => &['颖', '莹', '英'],
        "yong" => &['勇', '永'],
        "yu" => &['宇', '雨', '语', '羽'],
        "yuan" => &['远', '媛', '源'],
        "yue" => &['悦', '月', '越'],
        "yun" => &['云', '韵'],
        "ze" => &['泽'],
        "zhe" => &['哲'],
        "zhen" => &['珍', '臻'],
        "zheng" => &['正', '政'],
        "zhi" => &['志', '智'],
        "zi" => &['子', '梓', '紫'],
        _ => &[],
    }
}

/// 姓氏引导上文（光标紧邻「姓 / 我姓 / 他姓 / 她姓 / 贵姓 / 免贵姓」）。
pub(crate) fn has_surname_context(cjk_ctx: &str) -> bool {
    cjk_ctx.ends_with('姓')
}

/// 人名引导上文（说话人明显在引出姓名或称呼）。
pub(crate) fn has_person_name_context(cjk_ctx: &str) -> bool {
    const CUES: &[&str] = &[
        "我叫", "叫我", "名叫", "叫做", "姓名", "联系", "联系一下", "找一下", "问一下",
        "发给", "转给", "请问是", "这位是", "介绍", "认识", "谢谢", "感谢", "辛苦",
        "你好", "您好", "通知", "告诉", "回复", "请找", "我是",
    ];
    CUES.iter().any(|cue| cjk_ctx.ends_with(cue))
}

/// 判断首音节对应词组在普通语料中是否明显为日常非人名句首虚词/代词，防止把日常短句误合成假人名。
fn is_non_name_head_syllable(syl: &str) -> bool {
    matches!(
        syl,
        "wo" | "ni" | "ta" | "zhe" | "na" | "bu" | "mei" | "dou" | "ye" | "jiu" | "hen"
            | "hai" | "hui" | "yao" | "qu" | "lai" | "shuo" | "zuo" | "kan" | "xiang"
            | "neng" | "ke" | "zai" | "shi" | "you" | "de" | "le" | "ge" | "yi"
    )
}

/// 排行前缀 + 亲属称谓映射（仅在称呼/人名语境下激活，绝不干扰无上文常规高频词如 打鼓/效益/而就）。
const KINSHIP_RANKS: &[(&str, char)] = &[
    ("da", '大'),
    ("er", '二'),
    ("san", '三'),
    ("si", '四'),
    ("wu", '五'),
    ("xiao", '小'),
    ("lao", '老'),
];

const KINSHIP_ROLES: &[(&str, char)] = &[
    ("ge", '哥'),
    ("jie", '姐'),
    ("di", '弟'),
    ("mei", '妹'),
    ("shu", '叔'),
    ("bo", '伯'),
    ("gu", '姑'),
    ("yi", '姨'),
    ("jiu", '舅'),
    ("ye", '爷'),
    ("nai", '奶'),
    ("sao", '嫂'),
];

/// 常见地理/建筑通名尾字：当主词典已收录以这些字结尾的 3 字真词（如 天河路 f=160）时，
/// 3 字素人姓名合成必须主动退让，绝不生成假人名（如 田赫璐）反压真实地名/路名/站名。
fn is_place_suffix_char(ch: char) -> bool {
    matches!(
        ch,
        '路' | '街' | '道' | '站' | '区' | '镇' | '村' | '县' | '市' | '省' | '桥' | '湾'
            | '港' | '湖' | '山' | '河' | '江' | '海' | '岛' | '园' | '院' | '馆' | '校'
            | '厂' | '场' | '城' | '门' | '口' | '厦' | '楼' | '亭' | '寺' | '庙' | '宫'
            | '塔' | '岭' | '坡' | '坪' | '坝' | '塘' | '沟' | '庄' | '屯' | '堡' | '营'
            | '关' | '峡' | '谷' | '峰' | '滩' | '洲'
    )
}

/// 统一入口：为精确全拼输入按语言学形态生成高可信「姓氏+称呼」、「亲属排行称谓」与「未收录 3 字素人姓名」。
/// - 仅在 `lattice.has_exact_full_cover` 且输入无非字母字符时运行，零额外延迟；
/// - 严格遵循「不覆盖主词典已有高频常规普通词」及「向主词典真实 1-Edit 高频纠错词退让」原则。
pub(crate) fn synthesize_for_exact_input(
    dict: &TjDict,
    lattice: &SpellingLattice,
    cjk_ctx: &str,
    has_high_freq_typo_cover: bool,
) -> SmallVec<[SynthesizedName; 4]> {
    let mut out: SmallVec<[SynthesizedName; 4]> = SmallVec::new();
    if !lattice.has_exact_full_cover || lattice.input.has_non_alpha {
        return out;
    }
    let clean = lattice.input.clean.as_str();
    let n = clean.len();
    if !(4..=16).contains(&n) {
        return out;
    }

    let in_name_ctx = has_person_name_context(cjk_ctx);
    let max_existing_dict_freq = dict
        .phrase_span(clean)
        .and_then(|(start, _)| dict.phrase_entry_at(start))
        .map(|h| h.freq)
        .unwrap_or(0);

    // 1. 「单姓/复姓 + 称呼后缀」动态合成（覆盖 3,500+ 组合：赵总/单总/查总/欧阳总/解老师/区经理…）
    for &(suf_py, suf_han, suf_syls, strong_title, base_freq) in TITLE_SUFFIXES {
        let Some(stem_py) = clean.strip_suffix(suf_py) else {
            continue;
        };
        if stem_py.is_empty() {
            continue;
        }
        // 1a. 复姓 + 称呼（如 ouyangzong -> 欧阳总、simalaoshi -> 司马老师）
        if let Some(&(_, seg_stem, surname_han)) =
            COMPOUND_SURNAMES.iter().find(|&&(py, _, _)| py == stem_py)
        {
            let word = format!("{surname_han}{suf_han}");
            let pinyin = if suf_syls == 1 {
                format!("{seg_stem}'{suf_py}")
            } else {
                let Some(segs) = SyllableTable::global().segment_min_syllables(suf_py) else {
                    continue;
                };
                format!("{seg_stem}'{}", segs.join("'"))
            };
            // 无高频常规普通词竞争（或处于人名语境）时给予温和托底，避免 .gram OOV 淹没复姓称呼
            let allow_floor = strong_title && max_existing_dict_freq < 3_000 || in_name_ctx;
            out.push(SynthesizedName {
                word,
                pinyin,
                freq: base_freq,
                solo_floor: allow_floor.then_some(-8.6),
                ctx_floor: in_name_ctx.then_some(-4.8),
            });
            return out;
        }

        // 1b. 单姓 + 称呼（如 zhaozong -> 赵总、shanzong -> 单总、zhazong -> 查总、zhangge -> 张哥）
        let surnames = single_surnames_for_syllable(stem_py);
        if surnames.is_empty() {
            continue;
        }
        // 弱单字称呼后缀（哥/姐/叔/姨/爷/奶/董/导/工/师）在无上文且存在真实 1-Edit 高频词（如 qiange->强的、
        // xuanjie->衔接、wanggong->网红）时主动退让，避免凭空合成假称呼挤掉 1-Edit 纠错词；
        // 若词典本身已收录该称呼（如 张哥）或属于强称呼后缀（总/老师/经理等）则正常处理。
        if !strong_title && has_high_freq_typo_cover && !in_name_ctx {
            let mut any_in_dict = false;
            if let Some((start, count)) = dict.phrase_span(clean) {
                for i in start..start.saturating_add(count) {
                    if let Some(h) = dict.phrase_entry_at(i) {
                        if h.freq >= 1_000
                            && surnames
                                .iter()
                                .take(2)
                                .any(|&ch| h.word.starts_with(ch) && h.word.ends_with(suf_han))
                        {
                            any_in_dict = true;
                            break;
                        }
                    }
                }
            }
            if !any_in_dict {
                return out;
            }
        }
        let suf_seg_py = if suf_syls == 1 {
            suf_py.to_owned()
        } else {
            let Some(segs) = SyllableTable::global().segment_min_syllables(suf_py) else {
                continue;
            };
            segs.join("'")
        };
        // 若主词典中已有非常高频的常规普通词（如 理解 lijie f=281k、成功 chenggong f=500k、
        // 总理 zongli、文章等），无上文时绝不给称呼托底，仅做轻量入池供人名语境（联系一下 + lijie）交由 8×448 切换！
        let strong_common_collision = max_existing_dict_freq >= if strong_title { 4_000 } else { 2_500 };
        for (rank, &sur_ch) in surnames.iter().take(2).enumerate() {
            let word = format!("{sur_ch}{suf_han}");
            let pinyin = format!("{stem_py}'{suf_seg_py}");
            // 仅主姓氏（rank == 0）且无强常规词撞车时在无上文下托底（如 赵总 压过 昭宗 f=468、单总 压过错拼 山中、查总 压过 扎总/渣总）
            let solo_floor = if !strong_common_collision && (strong_title || rank == 0) {
                let penalty = if rank == 0 { 0.0 } else { -0.8 };
                let base = if strong_title { -8.6 } else { -9.4 };
                Some(base + penalty)
            } else {
                None
            };
            let ctx_floor = if in_name_ctx && rank == 0 {
                Some(-5.0)
            } else {
                None
            };
            out.push(SynthesizedName {
                word,
                pinyin,
                freq: if rank == 0 { base_freq } else { base_freq / 2 },
                solo_floor,
                ctx_floor,
            });
        }
        return out;
    }

    // 1c. 亲属排行称谓（大姑 / 二舅 / 小姨 / 三叔 / 二姐 / 老舅…）：
    //     仅在明确人名/称呼语境（联系一下 / 找一下 / 问一下 / 发给…）下激活词频对齐与上文托底，
    //     无上文时零侵入，不抢 打鼓/效益/而就 等高频常规词。
    if in_name_ctx {
        for &(rank_py, rank_ch) in KINSHIP_RANKS {
            let Some(role_py) = clean.strip_prefix(rank_py) else {
                continue;
            };
            if let Some(&(_, role_ch)) = KINSHIP_ROLES.iter().find(|&&(py, _)| py == role_py) {
                let mut word = String::with_capacity(6);
                word.push(rank_ch);
                word.push(role_ch);
                out.push(SynthesizedName {
                    word,
                    pinyin: format!("{rank_py}'{role_py}"),
                    freq: 3_600,
                    solo_floor: None,
                    ctx_floor: Some(-4.2),
                });
                return out;
            }
        }
    }

    // 2. 未收录 3 字素人姓名动态合成（如 zhouyichen -> 周亦辰/周奕辰、wangjunhao -> 王俊豪、zhangzixuan -> 张梓萱）
    //    严格退让与纯净度门禁：
    //    a) 无人名引导上文时，若已存在主词典 1-Edit 高频全覆盖纠错词（如 wangwanhui->往往会、baikemeng->宝可梦、
    //       dingnanya->东南亚、weihengjian->卫生间），直接退让，绝不以假素人名抢占纠错词；
    //    b) 若主词典已收录真实地名/路名/站名（尾字为地理通名且 freq >= 80，如 天河路 f=160），
    //       或已存在首字异于待合成姓氏的 3 字真词（freq >= 150），直接退让，严禁假人名压制真实词；
    //    c) 仅当无撇号、恰切为 3 音节、主词典无 freq >= 500 的 3 字整词、首音节为常见单姓（无上文限核心大姓）
    //       且后两音节均命中高辨识现代起名用字时触发。
    if !in_name_ctx && has_high_freq_typo_cover {
        return out;
    }
    let Some(syls) = SyllableTable::global().segment_min_syllables(clean) else {
        return out;
    };
    if syls.len() != 3 || max_existing_dict_freq >= 500 || is_non_name_head_syllable(syls[0]) {
        return out;
    }
    if !in_name_ctx && !is_core_oov_name_surname_syllable(syls[0]) {
        return out;
    }
    let surnames = single_surnames_for_syllable(syls[0]);
    if surnames.is_empty() {
        return out;
    }
    let sur = surnames[0];
    if !in_name_ctx {
        if let Some((start, count)) = dict.phrase_span(clean) {
            for i in start..start.saturating_add(count) {
                if let Some(h) = dict.phrase_entry_at(i) {
                    if h.word.chars().count() == 3 {
                        let ends_place = h.word.chars().last().is_some_and(is_place_suffix_char);
                        let diff_head = h.word.chars().next().is_some_and(|c| c != sur);
                        if (ends_place && h.freq >= 80) || (diff_head && h.freq >= 150) {
                            return out;
                        }
                    }
                }
            }
        }
    }
    let g1 = given_name_chars_for_syllable(syls[1]);
    let g2 = given_name_chars_for_syllable(syls[2]);
    if g1.is_empty() || g2.is_empty() {
        return out;
    }
    // 避开明显高频常规 2+1 / 1+2 词组（如「周一+走」「王军+说」「周三+见」不强制抢占，
    // 除非处于人名语境或词典组合本身是低连贯硬拆；仅检查后两音节是否组成超高频日常动词/时间词）。
    let tail2_py = format!("{}{}", syls[1], syls[2]);
    let tail2_freq = dict
        .phrase_span(&tail2_py)
        .and_then(|(s, _)| dict.phrase_entry_at(s))
        .map(|h| h.freq)
        .unwrap_or(0);
    if !in_name_ctx && tail2_freq >= 15_000 {
        return out;
    }
    let head2_py = format!("{}{}", syls[0], syls[1]);
    let head2_freq = dict
        .phrase_span(&head2_py)
        .and_then(|(s, _)| dict.phrase_entry_at(s))
        .map(|h| h.freq)
        .unwrap_or(0);
    // 若前两音节组成超高频普通词（如 `zhouyi` 周一 f=16553、`huangse`、`xianzai`），
    // 非人名常见高权重姓氏或非强名用字组合保持克制；对常见姓氏 + 经典起名双字（如 周+亦+辰、王+俊+豪）温和注入。
    if !in_name_ctx && head2_freq >= 80_000 {
        return out;
    }

    // 组合生成最多 3 个最自然的高频起名候选（避免与主词典已有条目重复）
    let mut combos: SmallVec<[(char, char, u32); 4]> = SmallVec::new();
    for (i, &c1) in g1.iter().take(2).enumerate() {
        for (j, &c2) in g2.iter().take(2).enumerate() {
            if c1 == sur && c2 == sur {
                continue;
            }
            let score = 2_400u32.saturating_sub((i as u32) * 500 + (j as u32) * 400);
            combos.push((c1, c2, score));
        }
    }
    combos.sort_by(|a, b| b.2.cmp(&a.2));
    let seg_py = format!("{}'{}'{}", syls[0], syls[1], syls[2]);
    for (idx, (c1, c2, freq)) in combos.into_iter().take(3).enumerate() {
        let mut word = String::with_capacity(9);
        word.push(sur);
        word.push(c1);
        word.push(c2);
        // 仅首推起名候选给予温和 solo_floor，使之胜过「周一+沉 / 王军+号」等生硬 2+1 拆字，
        // 若存在任何真实高频常规词仍让真实常规词占优。
        let solo_floor = if idx == 0 {
            Some(-10.2)
        } else {
            Some(-10.8)
        };
        let ctx_floor = in_name_ctx.then_some(-5.4);
        out.push(SynthesizedName {
            word,
            pinyin: seg_py.clone(),
            freq,
            solo_floor,
            ctx_floor,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polyphonic_surnames_and_context_cues_match() {
        assert_eq!(polyphonic_surname_for_syllable("shan"), Some('单'));
        assert_eq!(polyphonic_surname_for_syllable("zha"), Some('查'));
        assert_eq!(polyphonic_surname_for_syllable("qu"), Some('区'));
        assert_eq!(polyphonic_surname_for_syllable("qiu"), Some('仇'));
        assert_eq!(polyphonic_surname_for_syllable("xie"), Some('解'));
        assert_eq!(polyphonic_surname_for_syllable("piao"), Some('朴'));
        assert!(has_surname_context("我姓"));
        assert!(!has_surname_context("你好"));
        assert!(has_person_name_context("联系一下"));
        assert!(has_person_name_context("我叫"));
        assert!(tj_core::is_common_single_surname('周'));
        assert!(tj_core::is_common_single_surname('单'));
        assert!(!tj_core::is_common_single_surname('的'));
    }
}
