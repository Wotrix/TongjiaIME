use serde::{Deserialize, Serialize};

/// 输入方案（全拼 + 6 大双拼 + 小鹤音形 + 五笔 86/98/新世纪 + 仓颉三/五/六代，全平台共享）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ShuangpinScheme {
    /// 标准全拼（默认）
    #[default]
    Full,
    /// 小鹤双拼
    Xiaohe,
    /// 小鹤音形（小鹤双拼 + 鹤形辅助码，兼顾四码直出与双拼整句连打）
    XiaoheYinXing,
    /// 自然码双拼
    Ziranma,
    /// 微软双拼
    Microsoft,
    /// 首道双拼
    Shoudao,
    /// 智能ABC双拼
    ZhinengABC,
    /// 拼音加加双拼
    PinyinJiajia,
    /// 五笔 86（Rime 极点 86 码表）
    Wubi86,
    /// 五笔 98（Rime 五笔 98 码表）
    Wubi98,
    /// 新世纪五笔（06 版）
    Wubi06,
    /// 仓颉三代
    Cangjie3,
    /// 仓颉五代
    Cangjie5,
    /// 仓颉六代
    Cangjie6,
}

impl ShuangpinScheme {
    pub const ALL: [ShuangpinScheme; 14] = [
        Self::Full,
        Self::Xiaohe,
        Self::XiaoheYinXing,
        Self::Ziranma,
        Self::Microsoft,
        Self::Shoudao,
        Self::ZhinengABC,
        Self::PinyinJiajia,
        Self::Wubi86,
        Self::Wubi98,
        Self::Wubi06,
        Self::Cangjie3,
        Self::Cangjie5,
        Self::Cangjie6,
    ];

    #[inline]
    pub fn is_wubi(self) -> bool {
        matches!(self, Self::Wubi86 | Self::Wubi98 | Self::Wubi06)
    }

    #[inline]
    pub fn is_cangjie(self) -> bool {
        matches!(self, Self::Cangjie3 | Self::Cangjie5 | Self::Cangjie6)
    }

    #[inline]
    pub fn is_yinxing(self) -> bool {
        matches!(self, Self::XiaoheYinXing)
    }

    /// 是否属于形码体系（五笔 / 仓颉）
    #[inline]
    pub fn is_shape_code(self) -> bool {
        self.is_wubi() || self.is_cangjie()
    }

    /// 是否需要加载本地 Rime 码表（五笔 / 仓颉 / 小鹤音形）
    #[inline]
    pub fn uses_table_bundle(self) -> bool {
        self.is_shape_code() || self.is_yinxing()
    }

    /// 形码/音形单字词最大编码长度（仓颉 5 码，五笔与小鹤音形 4 码）
    #[inline]
    pub fn max_table_code_len(self) -> usize {
        if self.is_cangjie() {
            5
        } else {
            4
        }
    }

    /// 是否为纯双拼方案（不含小鹤音形，小鹤音形走音形+小鹤双拼混合管线）
    #[inline]
    pub fn is_shuangpin(self) -> bool {
        matches!(
            self,
            Self::Xiaohe
                | Self::Ziranma
                | Self::Microsoft
                | Self::Shoudao
                | Self::ZhinengABC
                | Self::PinyinJiajia
        )
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Xiaohe => "xiaohe",
            Self::XiaoheYinXing => "xiaohe_yinxing",
            Self::Ziranma => "ziranma",
            Self::Microsoft => "microsoft",
            Self::Shoudao => "shoudao",
            Self::ZhinengABC => "zhineng_abc",
            Self::PinyinJiajia => "pinyin_jiajia",
            Self::Wubi86 => "wubi86",
            Self::Wubi98 => "wubi98",
            Self::Wubi06 => "wubi06",
            Self::Cangjie3 => "cangjie3",
            Self::Cangjie5 => "cangjie5",
            Self::Cangjie6 => "cangjie6",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "xiaohe" => Self::Xiaohe,
            "xiaohe_yinxing" | "xiaoheyinxing" | "flypy" | "xhup" | "yinxing" => {
                Self::XiaoheYinXing
            }
            "ziranma" | "zrm" => Self::Ziranma,
            "microsoft" | "ms" | "mspy" => Self::Microsoft,
            "shoudao" | "sd" => Self::Shoudao,
            "zhineng_abc" | "abc" | "zhinengabc" => Self::ZhinengABC,
            "pinyin_jiajia" | "jiajia" | "pyjj" => Self::PinyinJiajia,
            "wubi86" | "wubi" | "wb86" | "86" => Self::Wubi86,
            "wubi98" | "wb98" | "98" => Self::Wubi98,
            "wubi06" | "wb06" | "06" | "new_century" | "xinshiji" => Self::Wubi06,
            "cangjie3" | "cj3" => Self::Cangjie3,
            "cangjie5" | "cj5" | "cangjie" => Self::Cangjie5,
            "cangjie6" | "cj6" => Self::Cangjie6,
            _ => Self::Full,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Full => "全拼",
            Self::Xiaohe => "小鹤双拼",
            Self::XiaoheYinXing => "小鹤音形",
            Self::Ziranma => "自然码双拼",
            Self::Microsoft => "微软双拼",
            Self::Shoudao => "首道双拼",
            Self::ZhinengABC => "智能ABC双拼",
            Self::PinyinJiajia => "拼音加加双拼",
            Self::Wubi86 => "五笔 86",
            Self::Wubi98 => "五笔 98",
            Self::Wubi06 => "新世纪五笔",
            Self::Cangjie3 => "仓颉三代",
            Self::Cangjie5 => "仓颉五代",
            Self::Cangjie6 => "仓颉六代",
        }
    }
}

/// 6 大按需勾选垂直分类词库目录（Windows / Android / iOS 全平台共享）
pub const CELL_DICT_CATALOG: &[(&str, &str)] = &[
    ("programming", "编程与软件开发"),
    ("ai_ml", "AI大模型与机器学习"),
    ("math_sci", "数学与理工科研"),
    ("movie_wenshi", "影视动漫与文史"),
    ("acg_games", "二次元热门游戏"),
    ("esports", "竞技电竞(DOTA2/CS2)"),
];

fn default_true() -> bool {
    true
}

/// 模糊音精细开关配置（全部默认关闭，用户可按需单独开启；与智能纠错解耦）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FuzzyConfig {
    // 声母（7 项）
    pub z_zh: bool,
    pub c_ch: bool,
    pub s_sh: bool,
    pub k_g: bool,
    pub f_h: bool,
    pub l_n: bool,
    pub r_l: bool,
    // 韵母（10 项）
    pub an_ang: bool,
    pub en_eng: bool,
    pub in_ing: bool,
    #[serde(default)]
    pub an_ai: bool,
    #[serde(default)]
    pub eng_ong: bool,
    pub ian_iang: bool,
    #[serde(default)]
    pub on_ong: bool,
    pub uan_uang: bool,
    #[serde(default)]
    pub un_ong: bool,
    #[serde(default)]
    pub un_iong: bool,
    // 整音节（2 项）
    #[serde(default)]
    pub hui_fei: bool,
    #[serde(default)]
    pub huang_wang: bool,
}

impl FuzzyConfig {
    pub fn any_enabled(&self) -> bool {
        self.z_zh
            || self.c_ch
            || self.s_sh
            || self.l_n
            || self.f_h
            || self.r_l
            || self.k_g
            || self.an_ang
            || self.en_eng
            || self.in_ing
            || self.an_ai
            || self.eng_ong
            || self.ian_iang
            || self.on_ong
            || self.uan_uang
            || self.un_ong
            || self.un_iong
            || self.hui_fei
            || self.huang_wang
    }
}

/// 26 键智能纠错强度档位（均严格遵守“打对的精确词永远排第一”锁位铁律）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TypoLevel {
    /// 关闭智能纠错
    Off,
    /// 标准纠错（默认）：1-Edit 邻键/换位/漏字/多字 + 停顿漏字保前三
    #[default]
    Standard,
    /// 强力纠错：额外启用跨音节双漏字与更宽键盘距离高频整词纠错
    Strong,
}

impl TypoLevel {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Standard => "standard",
            Self::Strong => "strong",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "0" => Self::Off,
            "strong" | "high" | "2" => Self::Strong,
            _ => Self::Standard,
        }
    }
}

/// 免切换延迟转换模式的触发键（默认 Shift + 空格，旧 caps_lock 配置自动沿用默认项）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DeferredTriggerKey {
    /// Shift + 空格，仅在当前输入框有待转换内容时使用
    #[default]
    #[serde(alias = "CapsLock")]
    ShiftSpace,
    /// 右 Alt 键（单按转中文、连按切词，完全不触碰 Caps Lock）
    RightAlt,
}

impl DeferredTriggerKey {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::ShiftSpace => "shift_space",
            Self::RightAlt => "right_alt",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "right_alt" | "ralt" | "1" => Self::RightAlt,
            _ => Self::ShiftSpace,
        }
    }

    pub fn as_u8(self) -> u8 {
        match self {
            Self::ShiftSpace => 0,
            Self::RightAlt => 1,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::RightAlt,
            _ => Self::ShiftSpace,
        }
    }
}

/// 强类型引擎配置 —— 零隐藏环境变量，所有行为均可序列化、可哈希、可复现
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineConfig {
    /// 模糊音设置（默认全关，与微信输入法一致）
    pub fuzzy: FuzzyConfig,
    /// 智能错拼纠错总开关（邻键、换位、漏字母、多字母）
    pub enable_smart_typo: bool,
    /// 智能纠错强度档位（关闭 / 标准 / 强力）
    #[serde(default)]
    pub typo_level: TypoLevel,
    /// 纠错或模糊音触发时，在候选词右侧以浅色小字显示正确拼音（默认开启）
    #[serde(default = "default_true")]
    pub show_correction_pinyin: bool,
    /// 启用中英混输共图解码
    pub enable_mixed_english: bool,
    /// 启用 Emoji 表情推荐（低优先注入，绝不占 Top-1）
    pub enable_emoji_hint: bool,
    /// 启用颜文字推荐（如 ~\(≧▽≦)/~，低优先注入，绝不占 Top-1）
    #[serde(default = "default_true")]
    pub enable_kaomoji_hint: bool,
    /// 启用 V 模式（算式与金额大写）
    pub enable_v_mode: bool,
    /// 启用日期 / 时间 / 星期快捷候选（rq / sj / sjian / xq）
    #[serde(default = "default_true")]
    pub enable_datetime_shortcut: bool,
    /// 启用纯离线 fy 中↔英快捷翻译（如 fyapple / fyxigua，默认开启）
    #[serde(default = "default_true")]
    pub enable_offline_translate: bool,
    /// 启用 U 模式部件拆字（如 umumu -> 森，默认开启）
    #[serde(default = "default_true")]
    pub enable_u_mode: bool,
    /// 启用邮箱 / 网址 / 文件扩展名智能补全（@ / https: / .md，默认开启）
    #[serde(default = "default_true")]
    pub enable_smart_format: bool,
    /// 启用误选退格自动降权（8 秒内连续退格删光刚上屏词时扣回学习权重，默认开启）
    #[serde(default = "default_true")]
    pub enable_backspace_revert: bool,
    /// 通用繁体输出模式（OpenCC s2t：简体解码、输出层词组级转繁体）
    #[serde(default)]
    pub traditional_mode: bool,
    /// 中英文/数字间自动加空格（盘古之白，默认关闭，可在功能面板随时切换）
    #[serde(default)]
    pub auto_space_cjk_latin: bool,
    /// 输入方案（全拼 / 6 大双拼 / CyIME 五笔 86 & 98）
    #[serde(default)]
    pub shuangpin: ShuangpinScheme,
    /// 五笔模式下启用五笔拼音混输（打不出五笔时自动回退拼音候选，并在右侧标注五笔编码反查）
    #[serde(default = "default_true")]
    pub wubi_pinyin_mix: bool,
    /// 五笔模式下四码精确命中唯一候选时自动上屏（免按空格）
    #[serde(default = "default_true")]
    pub wubi_auto_commit_unique: bool,
    /// 中文成对括号/引号自动补全与退格连删（默认开启）
    #[serde(default = "default_true")]
    pub auto_pair_punctuation: bool,
    /// 中文模式下按 `/` 键输出顿号 `、`（默认关闭）
    #[serde(default)]
    pub slash_to_dunhao: bool,
    /// 数字间标点自动转为英文半角（如 `12:00` / `3.14`，默认开启）
    #[serde(default = "default_true")]
    pub auto_number_punct: bool,
    /// 使用直角引号 `「」『』` 替代弯引号 `“”‘’`（默认关闭）
    #[serde(default)]
    pub corner_quotes: bool,
    /// 英文候选词后附精简中文释义注释（基于 MIT ECDICT，默认关闭，程序员/学习英语一键开启）
    #[serde(default)]
    pub enable_en_gloss: bool,
    /// 非组词态按 Shift+大写字母时进入英文/中英混输组合态（默认关闭，保持大写直通不出候选窗）
    #[serde(default)]
    pub uppercase_enters_composition: bool,
    /// 启用本地离线神经候选重排（ONNX Runtime `data/neural/lm_step.ort`，缺失模型自动静默降级）
    #[serde(default = "default_true")]
    pub enable_neural_rerank: bool,
    /// 纯本地离线个人自适应调节（被跳过负反馈 + 本地新词 OOV 补偿 + 纠错风格 EMA 自校准）
    #[serde(default = "default_true")]
    pub enable_auto_adapt: bool,
    /// 仅供离线采样对照，避免把校准后的分数再用于训练。
    #[serde(skip)]
    pub disable_rank_calibration: bool,

    // --- 格图与分桶预算 ---
    pub max_exact_edges_per_pos: usize,
    pub max_abbrev_edges_per_pos: usize,
    pub max_typo_edges_per_pos: usize,
    pub exact_words_per_span: usize,
    pub fuzzy_words_per_span: usize,
    pub chars_per_span_for_sentence: usize,

    // --- Beam 解码参数（平衡负对数概率域：LM 主导 + 零步数偏置） ---
    pub beam_width: usize,
    pub long_input_beam_width: usize,
    /// LM 转移对数概率权重（八元模型为第一信号）
    pub lm_weight: f64,
    /// 词典词频对数概率权重
    pub lex_weight: f64,
    /// 词频归一化对数底
    pub lex_log_norm: f64,
    /// 每步基础断词代价（正数表示扣分）
    pub segment_penalty: f64,
    /// 每多切出 1 个音节（汉字）的正交音节数代价（消灭 tian->ti'an / dian->de'an / zai->zi'a 假切分，同音节数路径间严格零偏置！）
    pub syllable_penalty: f64,
    /// 多字词每多 1 字的补偿
    pub multi_char_word_bonus: f64,
    /// 句末语气词 EOS 校准先验
    pub eos_particle_bonus: f64,
    /// 句末非结句单字虚词软惩罚（如 把/得/地）
    pub eos_anti_particle_penalty: f64,

    // --- 显式编辑向量惩罚（统一对数域，只算一次） ---
    pub abbrev_penalty: f64,
    pub zh_ch_sh_abbrev_penalty: f64,
    pub incomplete_tail_penalty: f64,
    pub fuzzy_penalty: f64,
    pub typo_sub_penalty: f64,
    pub typo_swap_penalty: f64,
    pub typo_del_penalty: f64,
    pub typo_ins_penalty: f64,

    // --- 个性化与上下文 ---
    pub user_unigram_weight: f64,
    pub user_bigram_weight: f64,
    pub cross_commit_context_weight: f64,

    // --- 展示层配方 ---
    pub max_candidates: usize,
    pub first_page_size: usize,
    pub max_strict_prefixes: usize,
}

impl EngineConfig {
    /// 当前是否实际启用智能纠错
    #[inline]
    pub fn typo_enabled(&self) -> bool {
        self.enable_smart_typo && self.typo_level != TypoLevel::Off
    }

    /// 召回和首屏筛选共用同一尺度，三个分量均已加权，编辑代价为负。
    /// 三字短语更容易与其它原句撞键，要求更强的整词语料证据。
    pub fn supports_word_substitution(&self, chars: usize, lm: f64, lex: f64, edit: f64) -> bool {
        let min_lm = match chars {
            3 => -12.0,
            4 => -14.2,
            _ => return false,
        };
        self.typo_enabled()
            && self.lm_weight > 0.0
            && lm >= min_lm * self.lm_weight
            && lm + lex + edit >= -23.0
    }
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            fuzzy: FuzzyConfig::default(),
            enable_smart_typo: true,
            typo_level: TypoLevel::Standard,
            show_correction_pinyin: true,
            enable_mixed_english: true,
            enable_emoji_hint: true,
            enable_kaomoji_hint: true,
            enable_v_mode: true,
            enable_datetime_shortcut: true,
            enable_offline_translate: true,
            enable_u_mode: true,
            enable_smart_format: true,
            enable_backspace_revert: true,
            enable_auto_adapt: true,
            traditional_mode: false,
            auto_space_cjk_latin: false,
            shuangpin: ShuangpinScheme::Full,
            wubi_pinyin_mix: true,
            wubi_auto_commit_unique: true,
            auto_pair_punctuation: true,
            slash_to_dunhao: false,
            auto_number_punct: true,
            corner_quotes: false,
            enable_en_gloss: false,
            uppercase_enters_composition: false,
            enable_neural_rerank: true,
            disable_rank_calibration: false,

            max_exact_edges_per_pos: 10,
            max_abbrev_edges_per_pos: 6,
            max_typo_edges_per_pos: 8,
            exact_words_per_span: 18,
            fuzzy_words_per_span: 10,
            chars_per_span_for_sentence: 16,

            beam_width: 44,
            long_input_beam_width: 60,
            lm_weight: 1.0,
            lex_weight: 0.55,
            lex_log_norm: 17.5,
            segment_penalty: 1.4,
            syllable_penalty: 0.50,
            multi_char_word_bonus: 0.55,
            eos_particle_bonus: 4.2,
            eos_anti_particle_penalty: -4.2,

            abbrev_penalty: 3.2,
            zh_ch_sh_abbrev_penalty: 1.8,
            incomplete_tail_penalty: 1.8,
            fuzzy_penalty: 2.0,
            typo_sub_penalty: 4.6,
            typo_swap_penalty: 2.6,
            typo_del_penalty: 3.6,
            typo_ins_penalty: 3.8,

            user_unigram_weight: 1.5,
            user_bigram_weight: 2.8,
            cross_commit_context_weight: 0.68,

            max_candidates: 64,
            first_page_size: 7,
            max_strict_prefixes: 2,
        }
    }
}
