use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

/// 格图边的一等来源属性（Provenance）—— 彻底告别“标量 cost 一锅烩”
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EdgeKind {
    /// 精确全拼匹配
    Exact = 0,
    /// 整体声母简拼（zh / ch / sh）
    ZhChShAbbrev = 1,
    /// 单声母简拼（b, p, m, ...）
    Abbrev = 2,
    /// 输入尾部未输完前缀补全（如 naixind 的 d->de，beijin 的 jin->jing）
    IncompleteTail = 3,
    /// 显式开启的模糊音展开（仅组词不出单字）
    Fuzzy = 4,
    /// 智能纠错：相邻字母换位（xiazia -> xiazai）
    TypoSwap = 5,
    /// 智能纠错：漏打字母（niho -> nihao, zheg -> zhege）
    TypoDel = 6,
    /// 智能纠错：QWERTY 邻键误按替换（mihao -> nihao）
    TypoSub = 7,
    /// 智能纠错：多打/重复字母（nihaao -> nihao）
    TypoIns = 8,
    /// 英文词条（中英混输一等节点）
    English = 9,
    /// 字面直出（数字、混合符号串如 nihao8）
    Literal = 10,
}

impl EdgeKind {
    #[inline]
    pub fn is_exact_like(self) -> bool {
        matches!(self, Self::Exact | Self::English | Self::Literal)
    }

    #[inline]
    pub fn is_typo(self) -> bool {
        matches!(
            self,
            Self::TypoSwap | Self::TypoDel | Self::TypoSub | Self::TypoIns
        )
    }

    #[inline]
    pub fn is_abbrev(self) -> bool {
        matches!(self, Self::Abbrev | Self::ZhChShAbbrev)
    }

    /// 是否允许仅作为单字候选出字（遵循 Rime strict_spelling 原则：模糊音/错拼不随意生成单字垃圾）
    #[inline]
    pub fn allows_single_char(self) -> bool {
        matches!(
            self,
            Self::Exact | Self::IncompleteTail | Self::Abbrev | Self::ZhChShAbbrev
        )
    }
}

/// 显式编辑计数向量（对标微信输入法 num_replacements/num_deletion/num_insertion/num_exchange/num_fuzzy）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EditVector {
    pub abbrev: u8,
    pub zh_ch_sh_abbrev: u8,
    pub incomplete_tail: u8,
    pub fuzzy: u8,
    pub typo_sub: u8,
    pub typo_swap: u8,
    pub typo_del: u8,
    pub typo_ins: u8,
    pub english_segments: u8,
}

impl EditVector {
    #[inline]
    pub fn add_kind(&mut self, kind: EdgeKind) {
        match kind {
            EdgeKind::Exact | EdgeKind::Literal => {}
            EdgeKind::Abbrev => self.abbrev = self.abbrev.saturating_add(1),
            EdgeKind::ZhChShAbbrev => {
                self.zh_ch_sh_abbrev = self.zh_ch_sh_abbrev.saturating_add(1)
            }
            EdgeKind::IncompleteTail => {
                self.incomplete_tail = self.incomplete_tail.saturating_add(1)
            }
            EdgeKind::Fuzzy => self.fuzzy = self.fuzzy.saturating_add(1),
            EdgeKind::TypoSub => self.typo_sub = self.typo_sub.saturating_add(1),
            EdgeKind::TypoSwap => self.typo_swap = self.typo_swap.saturating_add(1),
            EdgeKind::TypoDel => self.typo_del = self.typo_del.saturating_add(1),
            EdgeKind::TypoIns => self.typo_ins = self.typo_ins.saturating_add(1),
            EdgeKind::English => self.english_segments = self.english_segments.saturating_add(1),
        }
    }

    #[inline]
    pub fn merge(&mut self, other: &EditVector) {
        self.abbrev = self.abbrev.saturating_add(other.abbrev);
        self.zh_ch_sh_abbrev = self.zh_ch_sh_abbrev.saturating_add(other.zh_ch_sh_abbrev);
        self.incomplete_tail = self.incomplete_tail.saturating_add(other.incomplete_tail);
        self.fuzzy = self.fuzzy.saturating_add(other.fuzzy);
        self.typo_sub = self.typo_sub.saturating_add(other.typo_sub);
        self.typo_swap = self.typo_swap.saturating_add(other.typo_swap);
        self.typo_del = self.typo_del.saturating_add(other.typo_del);
        self.typo_ins = self.typo_ins.saturating_add(other.typo_ins);
        self.english_segments = self.english_segments.saturating_add(other.english_segments);
    }

    #[inline]
    pub fn total_typos(&self) -> u8 {
        self.typo_sub
            .saturating_add(self.typo_swap)
            .saturating_add(self.typo_del)
            .saturating_add(self.typo_ins)
    }

    #[inline]
    pub fn total_edits(&self) -> u8 {
        self.total_typos()
            .saturating_add(self.fuzzy)
            .saturating_add(self.abbrev)
            .saturating_add(self.zh_ch_sh_abbrev)
            .saturating_add(self.incomplete_tail)
    }

    #[inline]
    pub fn is_clean(&self) -> bool {
        self.total_edits() == 0
    }
}

/// 转移位置角色（句首 / 句中 / 句末 / 整句单段）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionRole {
    Bos,
    Mid,
    Eos,
    Single,
}

/// 词条元信息标签（仅用于路由/展示/白名单，绝不直接加死分！）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WordFlags(pub u8);

impl WordFlags {
    pub const COMMON: Self = Self(0);
    pub const TECH: Self = Self(1 << 0);
    pub const ENGLISH: Self = Self(1 << 1);
    pub const PLACE: Self = Self(1 << 2);
    pub const EMOJI: Self = Self(1 << 3);
    pub const USER: Self = Self(1 << 4);
    pub const PINNED: Self = Self(1 << 5);

    #[inline]
    pub fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// 应用语境场景（仅存粗粒度类别，绝不持久化进程名，用于分场景个性化词频偏好）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum AppDomain {
    /// 通用文档 / 浏览器 / 记事本等
    #[default]
    General = 0,
    /// 代码编辑器 / IDE / 终端（VS Code / Cursor / Windsurf / JetBrains / Terminal / PowerShell）
    Code = 1,
    /// 聊天与即时通讯（微信 / QQ / 钉钉 / 飞书 / Telegram / Discord / Slack）
    Chat = 2,
}

impl AppDomain {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Code,
            2 => Self::Chat,
            _ => Self::General,
        }
    }

    pub fn from_process_name(exe: &str) -> Self {
        let lower = exe.trim().to_ascii_lowercase();
        let name = lower.strip_suffix(".exe").unwrap_or(&lower);
        if matches!(
            name,
            "code"
                | "code - insiders"
                | "cursor"
                | "windsurf"
                | "antigravity"
                | "idea64"
                | "clion64"
                | "pycharm64"
                | "goland64"
                | "webstorm64"
                | "rustrover64"
                | "rider64"
                | "devenv"
                | "windowsterminal"
                | "wt"
                | "pwsh"
                | "powershell"
                | "cmd"
                | "alacritty"
                | "wezterm-gui"
                | "mintty"
                | "git-bash"
                | "nvim"
                | "zed"
                | "sublime_text"
        ) {
            return Self::Code;
        }
        if matches!(
            name,
            "weixin"
                | "wechat"
                | "wechatappex"
                | "qq"
                | "tim"
                | "dingtalk"
                | "feishu"
                | "lark"
                | "telegram"
                | "discord"
                | "slack"
                | "teams"
                | "ms-teams"
                | "wxwork"
        ) {
            return Self::Chat;
        }
        Self::General
    }
}

/// 显式候选语义类型（穷举全系统 18 种来源，供统一编排器 `CandidateComposer` 平等决策）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CandidateKind {
    // --- A. 短路独占类 ---
    VMode,
    SmartFormat,
    OfflineTranslate,
    UModeRadical,
    // --- B. 常规解码与词典类 ---
    UserWord,
    LexiconWord,
    ComposedSentence,
    CorrectedCandidate,
    JianpinWord,
    EnglishWord,
    FullSingleChar,
    PrefixPhrase,
    PartialSingleChar,
    RawLiteral,
    // --- C. 首屏辅助与用户触发注入类 ---
    EmojiOrSymbol,
    QuickAction,
    CustomMacro,
    Snippet,
}

/// 统一纠错/容错成本视图（将 5 条纠错通道的输出归一为一致接口，供编排器统一评估）
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CorrectionCost {
    pub total_typos: u8,
    pub total_edits: u8,
    pub is_fuzzy: bool,
    pub is_abbrev: bool,
    pub is_incomplete_tail: bool,
    pub is_single_del_high_freq: bool,
    pub edit_penalty: f64,
}

/// 候选来源类型（清晰分层，便于 Filter 温和配方和 UI 右键菜单三态）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CandidateSource {
    /// 整句/词组解码主路径
    Sentence,
    /// 前缀词组（供逐段定稿）
    PrefixPhrase,
    /// 专有简拼词典直出
    JianpinDict,
    /// 单字通道（8105 全覆盖）
    SingleChar,
    /// 用户词库/置顶词
    UserDict,
    /// 英文词典
    English,
    /// Emoji / 符号推荐
    EmojiOrSymbol,
    /// V 模式 / 日期时间 / 字面原样
    Special,
    /// 仅为兼容旧版序列化数据保留，解码器不再生成。
    RandMash,
}

/// 路径中的单个词步骤（完整保留音节对齐信息，供 Composition 逐段定稿、拼音分隔显示与用户学习使用）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathStep {
    /// 在规范化无撇号输入串中的字节起止偏移
    pub start: u16,
    pub end: u16,
    /// 该词对应的规范拼音（多音节以 `'` 分隔，英文为原词）
    pub pinyin: String,
    /// 上屏文字
    pub word: String,
    /// 该步对应的来源属性
    pub kind: EdgeKind,
    /// 词频原始先验
    pub freq: u32,
}

/// 单一路径证据（各层共用，彻底消灭重复计分）
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct PathEvidence {
    /// 内禀语言模型对数概率和（永远按空上文计算，与光标前文无关）
    pub lm_score: f64,
    /// 跨提交静态上下文语言模型增量分（仅首步且存在中文上文时非零，严禁混入内禀结构裁决）
    #[serde(default)]
    pub context_delta: f64,
    /// 词典词频对数先验和（仅算一次）
    pub lex_score: f64,
    /// 分词与位置先验和（segment_penalty + multi_char + eos_particle）
    pub structure_score: f64,
    /// 编辑代价惩罚和（负数或 0，仅算一次）
    pub edit_penalty: f64,
    /// 三类调分的累计量，保留原有浮点累加顺序与评测字段 rk。
    pub ranker_delta: f64,
    /// 仅记录直接的用户词频和搭配加分，已包含在 ranker_delta 中。
    #[serde(default)]
    pub personal_delta: f64,
    /// 神经模型重排带来的增量，已包含在 ranker_delta 中。
    #[serde(default)]
    pub neural_delta: f64,
    /// 8×448 神经语言模型原生每字平均对数概率（0.0 表示未参与神经推理，非零恒为负）。
    #[serde(default)]
    pub neural_raw: f32,
    /// 8×448 逐字对数概率最小值（最薄弱单字，0.0 表示未提供）。
    #[serde(default)]
    pub neural_min_lp: f32,
    /// 8×448 跳过首字后的逐字对数概率最小值（抓词中/词界拼凑断崖）。
    #[serde(default)]
    pub neural_min_lp_nf: f32,
    /// 8×448 尾字对数概率（抓烂尾拼凑碎片）。
    #[serde(default)]
    pub neural_last_lp: f32,
    /// 8×448 相邻字对数概率最大骤降（min_t(lp[t] - lp[t-1]) <= 0）。
    #[serde(default)]
    pub neural_max_drop: f32,
    /// 端侧 NNLM 长度归一化对数概率（log_prob / token_count，0.0 表示未参与）。
    #[serde(default)]
    pub nnlm_score: f32,
    /// 同一纠正拼音的整词被提前展示，不改变打分。
    #[serde(default)]
    pub grouped_homophone: bool,
    /// 精确分词之外获准参与首屏竞争的整词邻键替换。
    #[serde(default)]
    pub neighbor_alternative: bool,
    /// 获准进入 #2~#5 软邻键竞争窗口的 1-edit 邻键候选（避免下游误用 rule_delta 反推而误杀强候选）。
    #[serde(default)]
    pub soft_neighbor_rival: bool,
    /// 长句精确覆盖下经局部异常探测生成的 1-edit 恢复候选，获准以软竞争身份进入 8×448 神经终审。
    #[serde(default)]
    pub long_exact_rival: bool,
    /// 完整上文和去掉首字的短语均有语料支持，且单字是该短语的起始字。
    #[serde(default)]
    pub supported_single_echo: bool,
    /// 候选整词/整句或相邻词对存在直接的用户学习记录（排除仅由单步熟词顺带沾边的多步拼接）。
    #[serde(default)]
    pub personal_pair: bool,
    /// 显式编辑计数向量
    pub edits: EditVector,
}

impl PathEvidence {
    #[inline]
    pub fn add_rule(&mut self, delta: f64) {
        self.ranker_delta += delta;
    }

    #[inline]
    pub fn add_neural(&mut self, delta: f64) {
        self.neural_delta += delta;
        self.ranker_delta += delta;
    }

    /// 展示诊断时才拆分，避免额外保存一份冗余分数。
    pub fn rule_delta(&self) -> f64 {
        self.ranker_delta - self.personal_delta - self.neural_delta
    }

    /// 纯内禀解码分（不含跨提交上文增量与排序/神经调分）
    #[inline]
    pub fn decoder_score(&self) -> f64 {
        self.lm_score + self.lex_score + self.structure_score + self.edit_penalty
    }

    /// 内禀结构裁决分（纯内禀解码分 + 个人词频/搭配偏好，不受跨提交上文影响）
    #[inline]
    pub fn intrinsic_score(&self) -> f64 {
        self.decoder_score() + self.personal_delta
    }

    /// 去除静态上下文增量后的当前总分（用于内禀层规则限分与内禀剪枝）
    #[inline]
    pub fn intrinsic_ranked_score(&self) -> f64 {
        self.decoder_score() + self.ranker_delta
    }

    /// 最终排序总分（内禀解码分 + 静态上下文增量 + 个人/规则/神经调分）
    #[inline]
    pub fn final_score(&self) -> f64 {
        self.decoder_score() + self.context_delta + self.ranker_delta
    }
}

/// 最终候选词结构
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub text: String,
    /// 覆盖输入串的起止偏移（字节）
    pub start: u16,
    pub end: u16,
    /// 逐词/逐音节对齐步骤
    pub steps: SmallVec<[PathStep; 6]>,
    pub source: CandidateSource,
    pub flags: WordFlags,
    pub evidence: PathEvidence,
    /// 可选注释（如 V 模式金额说明、错音提示）
    pub comment: Option<String>,
}

impl Candidate {
    #[inline]
    pub fn score(&self) -> f64 {
        self.evidence.final_score()
    }

    #[inline]
    pub fn intrinsic_score(&self) -> f64 {
        self.evidence.intrinsic_score()
    }

    #[inline]
    pub fn intrinsic_ranked_score(&self) -> f64 {
        self.evidence.intrinsic_ranked_score()
    }

    #[inline]
    pub fn is_full_coverage(&self, input_len: usize) -> bool {
        self.start == 0 && (self.end as usize) == input_len
    }

    /// 词典词正好匹配一个声母和一个完整音节，例如 n + zhui → ni'zhui。
    pub fn matches_initial_and_syllable(&self, input: &str) -> bool {
        if self.source != CandidateSource::JianpinDict
            || !self.is_full_coverage(input.len())
            || self.steps.len() != 1
            || self.evidence.edits.total_edits() != 1
            || self.evidence.edits.total_typos() != 0
        {
            return false;
        }
        let Some((head, tail)) = self.steps[0].pinyin.split_once('\'') else {
            return false;
        };
        tail.len() >= 2 && input.strip_suffix(tail).is_some_and(|initial| {
            (initial.len() == 1 || matches!(initial, "zh" | "ch" | "sh"))
                && head.starts_with(initial)
        })
    }

    /// 推导显式 18 变体语义来源类型（与历史 `CandidateSource` 100% 兼容）
    pub fn kind(&self, input_len: usize) -> CandidateKind {
        let full = self.is_full_coverage(input_len);
        match self.source {
            CandidateSource::EmojiOrSymbol => CandidateKind::EmojiOrSymbol,
            CandidateSource::PrefixPhrase => CandidateKind::PrefixPhrase,
            CandidateSource::JianpinDict => CandidateKind::JianpinWord,
            CandidateSource::English => CandidateKind::EnglishWord,
            CandidateSource::UserDict => CandidateKind::UserWord,
            CandidateSource::SingleChar => {
                if full {
                    CandidateKind::FullSingleChar
                } else {
                    CandidateKind::PartialSingleChar
                }
            }
            CandidateSource::Special => match self.comment.as_deref() {
                Some("常用语") => CandidateKind::Snippet,
                Some("自定义") => CandidateKind::CustomMacro,
                Some(c) if c.starts_with('\x01') => CandidateKind::QuickAction,
                Some(c) if c.contains("译") => CandidateKind::OfflineTranslate,
                Some(c) if c.contains("拆字") || c.contains('·') => CandidateKind::UModeRadical,
                Some(c) if c.contains("邮箱") || c.contains("网址") || c.contains("文件") => {
                    CandidateKind::SmartFormat
                }
                Some(_) => CandidateKind::VMode,
                None => CandidateKind::RawLiteral,
            },
            CandidateSource::RandMash => CandidateKind::ComposedSentence,
            CandidateSource::Sentence => {
                if self.flags.contains(WordFlags::USER) {
                    CandidateKind::UserWord
                } else if self.evidence.edits.total_typos() > 0
                    || self.evidence.edits.fuzzy > 0
                    || self.evidence.edits.incomplete_tail > 0
                {
                    CandidateKind::CorrectedCandidate
                } else if self.steps.len() == 1 {
                    if self.steps[0].kind == EdgeKind::Literal {
                        CandidateKind::RawLiteral
                    } else {
                        CandidateKind::LexiconWord
                    }
                } else {
                    CandidateKind::ComposedSentence
                }
            }
        }
    }

    /// 高频整词只多按一键。尾部新声母优先按继续输入处理，连敲去重除外。
    pub fn common_word_with_extra_key(&self, input: &str) -> bool {
        let e = &self.evidence;
        if e.edits.typo_ins != 1 || e.edits.total_edits() != 1 || self.steps.len() != 1
            || self.steps[0].freq < 10_000 || !self.is_full_coverage(input.len())
        {
            return false;
        }
        if e.edit_penalty >= -3.5 {
            return true;
        }
        let mut spelling = self.steps[0].pinyin.bytes().filter(u8::is_ascii_alphabetic);
        let mut typed = input.bytes();
        while let Some(want) = spelling.next() {
            let Some(got) = typed.next() else { return false };
            if got != want {
                return typed.next() == Some(want) && typed.eq(spelling);
            }
        }
        false
    }

    /// 归一化纠错成本视图（将 5 条纠错通道统一为一致字段供编排器读取）
    #[inline]
    pub fn correction_cost(&self) -> CorrectionCost {
        let ev = &self.evidence;
        let total_typos = ev.edits.total_typos();
        let is_single_del_high_freq = ev.edits.typo_del == 1
            && total_typos == 1
            && self.steps.len() == 1
            && self.steps[0].freq >= 10_000;
        CorrectionCost {
            total_typos,
            total_edits: ev.edits.total_edits(),
            is_fuzzy: ev.edits.fuzzy > 0,
            is_abbrev: ev.edits.abbrev > 0 || ev.edits.zh_ch_sh_abbrev > 0,
            is_incomplete_tail: ev.edits.incomplete_tail > 0,
            is_single_del_high_freq,
            edit_penalty: ev.edit_penalty,
        }
    }

    /// 构造标准读法签名（用于同读法变体去重/收拢）
    pub fn reading_signature(&self) -> String {
        let mut out = String::new();
        for (i, step) in self.steps.iter().enumerate() {
            if i > 0 {
                out.push('\'');
            }
            out.push_str(&step.pinyin);
        }
        out
    }
}
