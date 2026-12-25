//! 高频现代汉语构词形态学模块（除人名外）：
//! 1. 「动作动词 + 一下」句尾口语纠偏（避免 `.gram` 公文偏置用「部署以下/对齐以下/合并以下/省级以下」压死口语「部署一下/对齐一下/合并一下/升级一下」，同时严守「18岁以下/十米以下/县级以下」零误伤）；
//! 2. 「生活/活动词 + 搭子」高产现代构词动态合成（覆盖 `旅行搭子/运动搭子/游戏搭子/咖啡搭子/...`，同时严防误伤「手机打字/电脑打字/练习打字」）。

use smallvec::SmallVec;
use tj_core::SyllableTable;
use tj_dict::TjDict;
use tj_lattice::SpellingLattice;
use tj_lm::GramLm;

/// 形态学动态合成候选，复用解码器统一注入与托底管线。
#[derive(Debug, Clone)]
pub(crate) struct SynthesizedMorph {
    pub word: String,
    pub pinyin: String,
    pub freq: u32,
    pub solo_floor: Option<f64>,
}

/// 明显属于层级、范围、数量、方位、度量单位的尾字——其后接 `yixia` 语义上几乎必然是「以下」，绝不纠偏为「一下」。
/// 注意不盲排 `'级'`（否则会误排动作词「升级/降级/评级」），省级/市级/县级等层级名词由下方名词表精准排除。
fn is_range_or_level_tail_char(ch: char) -> bool {
    matches!(
        ch,
        '岁' | '米' | '度' | '元' | '块' | '分' | '点' | '年' | '月' | '日' | '名'
            | '层' | '楼' | '号' | '线' | '万' | '千' | '百' | '十' | '零' | '以' | '及'
            | '之' | '人' | '克' | '斤' | '寸' | '尺' | '里' | '吨' | '升' | '倍' | '成'
            | '折' | '品' | '等' | '档' | '阶' | '段' | '位' | '代' | '星' | '环' | '甲'
            | '乙' | '丙' | '科' | '处' | '厅' | '部' | '市' | '省' | '县' | '乡' | '镇'
            | '村' | '学' | '校' | '中' | '下' | '上' | '前' | '后' | '内' | '外' | '龄'
            | '两' | '亩' | '项' | '条' | '款' | '章' | '节' | '页' | '版' | '期'
            | '周' | '季' | '天' | '时' | '秒' | '钱' | '角' | '毛' | '厘' | '毫' | '微'
    )
}

/// 明确倾向后续接「以下」的公文/范围上文结尾。
fn has_below_context(cjk_ctx: &str) -> bool {
    const CUES: &[&str] = &[
        "低于", "降至", "降到", "限于", "仅限", "针对", "遵循", "参照", "符合", "满足",
        "按照", "依据", "根据", "包含", "包括", "涉及", "阅读", "查看", "详见",
    ];
    CUES.iter().any(|c| cjk_ctx.ends_with(c))
}

/// 明确搭配「打字 / 大字」的前置词，绝不合成「~搭子」。
fn is_typing_or_bigchar_stem(word: &str) -> bool {
    matches!(
        word,
        "练习" | "电脑" | "手机" | "拼音" | "五笔" | "快速" | "输入" | "毛笔" | "书法"
            | "红色" | "黑色" | "白色" | "彩色" | "标语" | "横幅" | "招牌" | "速度"
            | "效率" | "声音" | "手感" | "体验" | "键盘" | "语音" | "双拼" | "全拼"
            | "手写" | "盲打" | "中文" | "英文" | "聊天" | "办公" | "日常" | "喜欢"
            | "开始" | "学会" | "可以" | "不能" | "不会" | "怎么" | "一起" | "直接"
    )
}

/// 明确适合「~搭子」现代构词的生活/兴趣/社交前置词类别（防把任意动词+打字误合成为搭子）。
fn is_dazi_activity_stem(word: &str) -> bool {
    matches!(
        word,
        "旅行" | "旅游" | "运动" | "健身" | "跑步" | "游泳" | "爬山" | "徒步" | "露营"
            | "骑行" | "滑雪" | "打球" | "羽毛球" | "篮球" | "乒乓球" | "网球" | "台球"
            | "游戏" | "开黑" | "王者" | "吃鸡" | "麻将" | "桌游" | "剧本杀" | "密室"
            | "吃饭" | "干饭" | "美食" | "火锅" | "烧烤" | "奶茶" | "咖啡" | "喝酒"
            | "微醺" | "探店" | "逛街" | "购物" | "电影" | "看展" | "演唱会" | "音乐节"
            | "拍照" | "摄影" | "钓鱼" | "学习" | "自习" | "考研" | "考公" | "考证"
            | "摸鱼" | "上班" | "通勤" | "下班" | "遛弯" | "散步" | "追剧" | "读书"
            | "拼单" | "合租" | "遛狗" | "撸猫"
    )
}

/// 统一形态学入口：仅在精确全拼无撇号、长度受控（6..=18）且无高频 1-Edit 纠错词竞争时运行。
pub(crate) fn synthesize_for_exact_input(
    dict: &TjDict,
    lm: &GramLm,
    lattice: &SpellingLattice,
    cjk_ctx: &str,
    has_high_freq_typo_cover: bool,
) -> SmallVec<[SynthesizedMorph; 2]> {
    let mut out: SmallVec<[SynthesizedMorph; 2]> = SmallVec::new();
    if !lattice.has_exact_full_cover
        || lattice.input.has_non_alpha
        || lattice.input.soft_boundaries.iter().any(|&b| b)
        || has_high_freq_typo_cover
    {
        return out;
    }
    let clean = lattice.input.clean.as_str();
    let n = clean.len();
    if !(6..=18).contains(&n) {
        return out;
    }
    let max_existing_dict_freq = dict
        .phrase_span(clean)
        .and_then(|(s, _)| dict.phrase_entry_at(s))
        .map(|h| h.freq)
        .unwrap_or(0);

    // 1. 「双字动作动词 + 一下」句尾口语纠偏
    if let Some(stem) = clean.strip_suffix("yixia") {
        if (4..=12).contains(&stem.len())
            && !has_below_context(cjk_ctx)
            && max_existing_dict_freq < 3_000
        {
            let hits = dict.lookup_phrase(stem, 4);
            if let Some(top_hit) = hits.first() {
                let top_freq = top_hit.freq;
                // 在前 3 个同音双字词中寻找具备「动词体标记 `了`」共现证据、非层级范围名词、
                // 且词频不远落后于该音节主词的动作词（例：升级 f=55397 > 省级 f=19358，部署 f=20611，对齐 f=7418，合并 f=37934）。
                let verb = hits.iter().take(3).find(|h| {
                    h.word.chars().count() == 2
                        && h.freq >= 3_000
                        && h.freq.saturating_mul(2) >= top_freq
                        && !h
                            .word
                            .chars()
                            .last()
                            .is_some_and(is_range_or_level_tail_char)
                        && !matches!(
                            h.word,
                            "省级" | "市级" | "县级" | "乡级" | "镇级" | "村级" | "科级"
                                | "处级" | "厅级" | "部级" | "局级" | "年级" | "班级"
                                | "阶级" | "星级" | "初级" | "中级" | "高级" | "特级"
                                | "顶级" | "低级" | "一级" | "二级" | "三级" | "四级"
                                | "五级" | "六级" | "七级" | "八级" | "九级" | "十级"
                                | "本科" | "高中" | "初中" | "小学" | "成年" | "法定"
                                | "平均" | "标准" | "海拔" | "室温" | "市场" | "全国"
                                | "全省" | "全市" | "全县" | "城镇" | "农村" | "家庭"
                                | "企业" | "公司" | "个人" | "产品" | "价格" | "成本"
                                | "收入" | "面积" | "体积" | "重量" | "温度" | "浓度"
                                | "湿度" | "高度" | "长度" | "宽度" | "深度" | "厚度"
                                | "密度" | "速度" | "角度" | "亮度" | "频率" | "功率"
                                | "电压" | "电流" | "电阻" | "容量" | "流量" | "人数"
                                | "年龄" | "身高" | "体重" | "学历" | "职称" | "级别"
                                | "等级" | "范围" | "限额" | "额度" | "比例" | "份额"
                                | "规模" | "数量" | "金额" | "费用" | "利润" | "营收"
                        )
                        && lm.has_collocation(h.word, "了")
                });
                if let Some(v) = verb {
                    if let Some(segs) = SyllableTable::global().segment_min_syllables(stem) {
                        if segs.len() == 2 {
                            out.push(SynthesizedMorph {
                                word: format!("{}一下", v.word),
                                pinyin: format!("{}'yi'xia", segs.join("'")),
                                freq: 3_600,
                                solo_floor: Some(-8.8),
                            });
                            return out;
                        }
                    }
                }
            }
        }
    }

    // 2. 「高频生活/活动词 + 搭子」现代构词动态合成
    if let Some(stem) = clean.strip_suffix("dazi") {
        if (4..=12).contains(&stem.len()) && max_existing_dict_freq < 1_000 {
            if let Some(h) = dict.lookup_phrase(stem, 1).first() {
                if h.freq >= 5_000
                    && !is_typing_or_bigchar_stem(h.word)
                    && is_dazi_activity_stem(h.word)
                {
                    if let Some(segs) = SyllableTable::global().segment_min_syllables(stem) {
                        if segs.len() == h.word.chars().count() {
                            out.push(SynthesizedMorph {
                                word: format!("{}搭子", h.word),
                                pinyin: format!("{}'da'zi", segs.join("'")),
                                freq: 3_200,
                                solo_floor: Some(-9.4),
                            });
                        }
                    }
                }
            }
        }
    }

    out
}
