//! 对完整词头 + 连续声母反查整词。每个切分只查一个简拼索引桶。
use crate::{context, nnlm_fusion::is_protected_candidate, ComposeContext};
use tj_core::{
    Candidate, CandidateSource, EdgeKind, EngineConfig, PathEvidence, PathStep, ShuangpinScheme,
    SyllableTable, WordFlags,
};
use tj_dict::{PhraseHit, TjDict};
use tj_userdb::UserDb;

fn phrase<'a>(dict: &'a TjDict, key: &str, text: &str) -> Option<PhraseHit<'a>> {
    let (start, len) = dict.phrase_span(key)?;
    (start..start + len.min(16))
        .filter_map(|i| dict.phrase_entry_at(i))
        .find(|h| h.word == text)
}

struct Term<'a> {
    head: PhraseHit<'a>,
    word: &'a str,
    reading: &'a str,
    freq: u32,
    promote: bool,
}

// 专业词的词频远低于「和」「现场」等通用词，部分旧词库还缺少整条搭配。
// 只提供有明确搭配的词尾，词头、输入读音和用户选择仍要核对。
const IME_HEADS: &[&str] = &[
    "输入法",
    "拼音",
    "简拼",
    "全拼",
    "双拼",
    "五笔",
    "搜狗",
    "中文",
];

fn ime_term(tail: &str) -> Option<(&'static str, &'static str)> {
    Some(match tail {
        "hxc" => ("候选词", "hou'xuan'ci"),
        "hxl" => ("候选栏", "hou'xuan'lan"),
        "lxc" => ("联想词", "lian'xiang'ci"),
        _ => return None,
    })
}

fn domain<'a>(
    dict: &TjDict,
    heads: &[PhraseHit<'a>],
    stem: &str,
    tail: &str,
    ctx: &str,
) -> Option<Term<'a>> {
    let ime_context = [
        "输入法",
        "拼音",
        "候选",
        "候选词",
        "打字",
        "输入法的",
        "候选词的",
    ]
    .iter()
    .any(|s| ctx.ends_with(s));
    for &head in heads {
        let h = head.word;
        let ime = IME_HEADS.contains(&h);
        let (word, reading, promote) = match tail {
            "hxc" | "hxl" | "lxc" if ime => {
                let (word, reading) = ime_term(tail)?;
                (word, reading, true)
            }
            "sr" if matches!(h, "中文" | "英文" | "键盘" | "语音" | "手写" | "拼音" | "双拼"
                | "五笔" | "手机" | "电脑" | "微信" | "文字") => ("输入", "shu'ru", true),
            "dz" if matches!(h, "公司" | "办公" | "联系" | "收货" | "家庭" | "详细" | "邮箱" | "下载") =>
                ("地址", "di'zhi", true),
            "fk" if matches!(h, "用户" | "问题" | "意见" | "客户") => ("反馈", "fan'kui", true),
            "jt" if matches!(h, "屏幕" | "窗口" | "桌面" | "网页") => ("截图", "jie'tu", true),
            "px" if matches!(h, "输入法" | "候选词" | "候选") => ("排序", "pai'xu", true),
            "cpx" if h == "候选" => ("词排序", "ci'pai'xu", true),
            "pysrf" if matches!(h, "搜狗" | "讯飞" | "百度" | "微软" | "谷歌" | "中文") => {
                ("拼音输入法", "pin'yin'shu'ru'fa", true)
            }
            "fs" if matches!(
                h,
                "输入" | "支付" | "登录" | "联系" | "使用" | "操作" | "工作"
            ) =>
            {
                ("方式", "fang'shi", true)
            }
            "kjj"
                if matches!(
                    h,
                    "桌面" | "系统" | "软件" | "输入法" | "窗口" | "全局" | "自定义"
                ) =>
            {
                ("快捷键", "kuai'jie'jian", true)
            }
            "dh" if matches!(h, "窗口" | "候选窗" | "开机" | "关机" | "启动" | "转场") => {
                ("动画", "dong'hua", true)
            }
            "azb" if matches!(h, "软件" | "应用" | "系统" | "输入法" | "驱动" | "更新") => {
                ("安装包", "an'zhuang'bao", true)
            }
            "ck" if ime => ("词库", "ci'ku", true),
            "jp" if h == "输入法" => ("简拼", "jian'pin", false),
            "sp" if h == "输入法" => ("双拼", "shuang'pin", true),
            "qp" if h == "输入法" => ("全拼", "quan'pin", true),
            "jc" if h == "输入法" => ("纠错", "jiu'cuo", true),
            "jc" if h == "智能" => ("纠错", "jiu'cuo", ime_context),
            "cp" if h == "个性化" => ("重排", "chong'pai", ime_context),
            "sz" if matches!(h, "输入法" | "微信" | "系统" | "个性化") => {
                ("设置", "she'zhi", true)
            }
            "qh" if h == "输入法" => ("切换", "qie'huan", true),
            "ty" if h == "输入法" => ("体验", "ti'yan", true),
            "gx" if matches!(h, "输入法" | "软件" | "系统" | "版本") => {
                ("更新", "geng'xin", true)
            }
            "ltjl" if matches!(h, "微信" | "群聊" | "好友") => {
                ("聊天记录", "liao'tian'ji'lu", true)
            }
            "tq" | "tqyb" | "dt" | "jc"
                if head.flags.contains(WordFlags::PLACE)
                    || phrase(dict, &format!("{stem}shi"), &format!("{h}市")).is_some() =>
            {
                match tail {
                    "tq" => ("天气", "tian'qi", true),
                    "dt" => ("地铁", "di'tie", true),
                    "jc" => ("机场", "ji'chang", true),
                    _ => ("天气预报", "tian'qi'yu'bao", true),
                }
            }
            _ => continue,
        };
        let freq = phrase(dict, &reading.replace('\'', ""), word).map_or(1, |x| x.freq);
        return Some(Term {
            head,
            word,
            reading,
            freq,
            promote,
        });
    }
    None
}

// 整词简拼命中后还要逐音核对全拼部分，再验证词尾可以独立成词。
// 例如 bjtq 同时命中「北京天气」「北京天桥」，不能仅凭首字母决定词义。
fn indexed<'a>(
    dict: &'a TjDict,
    heads: &[PhraseHit<'a>],
    py: &str,
    tail: &str,
) -> Option<Term<'a>> {
    let key = SyllableTable::global().initials_of(py) + tail;
    let (start, len) = dict.jianpin_span(&key)?;
    (start..start + len.min(48))
        .filter_map(|i| dict.jianpin_entry_at(i))
        .filter(|h| {
            (h.freq >= 150 || tail.len() >= 3 && h.freq >= 60)
                && h.word.chars().all(tj_core::is_common_han)
        })
        .filter_map(|h| {
            let reading = h.pinyin.strip_prefix(py)?.strip_prefix('\'')?;
            let head = *heads
                .iter()
                .find(|a| a.freq >= 2000 && h.word.starts_with(a.word))?;
            let word = &h.word[head.word.len()..];
            if word.chars().count() != tail.len() {
                return None;
            }
            let freq = phrase(dict, &reading.replace('\'', ""), word)?.freq;
            if freq < 2000 {
                return None;
            }
            let weight = f64::from(h.freq).ln_1p() + 0.5 * f64::from(freq).ln_1p();
            Some((
                weight,
                Term {
                    head,
                    word,
                    reading,
                    freq,
                    promote: true,
                },
            ))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, t)| t)
}

// 逐段定稿和跨次输入都可能只剩 hxc 等声母。此时只认紧邻的专业词头。
fn after_ime(out: &mut Vec<Candidate>, ctx: &ComposeContext<'_>, dict: &TjDict, db: &UserDb) {
    let key = ctx.clean_input;
    let Some((word, reading)) = ime_term(key) else {
        return;
    };
    let Some(head) = IME_HEADS.iter().find(|h| ctx.context_before.ends_with(**h)) else {
        return;
    };
    let full = reading.replace('\'', "");
    if db.is_blocked(key, word)
        || db.is_blocked(&full, word)
        || db.is_blocked(ctx.raw_user_input, word)
    {
        out.retain(|c| c.text != word || context::is_action(c));
        return;
    }
    if db.bigram_boost(head, &out[0].text) > 0.0 {
        return;
    }
    let freq = phrase(dict, &full, word).map_or(1, |h| h.freq);
    if let Some(i) = out.iter().position(|c| c.text == word) {
        if is_protected_candidate(&out[i]) || context::is_action(&out[i]) {
            return;
        }
        out[..=i].rotate_right(1);
    } else {
        let mut evidence = PathEvidence::default();
        evidence.edits.abbrev = key.len() as u8;
        evidence.lex_score = f64::from(freq).ln_1p();
        evidence.add_rule(out[0].score() - evidence.lex_score);
        let end = key.len() as u16;
        out.insert(
            0,
            Candidate {
                text: word.into(),
                start: 0,
                end,
                source: CandidateSource::JianpinDict,
                flags: WordFlags::COMMON,
                evidence,
                comment: None,
                steps: smallvec::smallvec![PathStep {
                    start: 0,
                    end,
                    word: word.into(),
                    pinyin: reading.into(),
                    kind: EdgeKind::Abbrev,
                    freq
                }],
            },
        );
    }
    crate::quality::retain_alternatives(out, |_, c| {
        c.source != CandidateSource::Sentence
            || c.steps.len() < 2
            || c.evidence.edits.is_clean()
            || is_protected_candidate(c)
            || db.unigram_boost(key, &c.text) > 0.0
    });
}

fn respects_breaks(raw: &str, parts: &[&str]) -> bool {
    if !raw.contains('\'') {
        return true;
    }
    let mut pos = 0;
    let mut syllables = parts.iter();
    let mut boundary = 0;
    for part in raw.split('\'') {
        if part.is_empty() {
            return false;
        }
        while boundary < pos {
            let Some(syl) = syllables.next() else { break };
            boundary += syl.len();
        }
        if boundary > pos {
            return false;
        }
        pos += part.len();
    }
    true
}

// 先查有限数量的词条。完整的读音、手输撇号、单字表必须一致。
fn lookup<'a>(
    dict: &'a TjDict,
    ctx: &ComposeContext<'_>,
    stem: &str,
    tail: &str,
    weak: bool,
) -> Option<(Term<'a>, String, bool)> {
    let mut heads = dict.lookup_phrase(stem, 12);
    if heads.is_empty() {
        return None;
    }
    let table = SyllableTable::global();
    let mut parts = table.segment_min_syllables(stem)?;
    // 单音节也可能是双字地名的连写，如 xi'an。
    if parts.len() == 1 {
        let pair = (1..stem.len())
            .map(|i| [&stem[..i], &stem[i..]])
            .find(|p| {
                p.iter().all(|s| table.is_normal_syllable(s))
                    && heads.iter().any(|h| dict.word_matches_syllables(h.word, p))
            })?;
        parts = pair.to_vec();
    }
    if !respects_breaks(ctx.raw_user_input, &parts) {
        return None;
    }
    heads.retain(|h| {
        h.word.chars().all(tj_core::is_common_han) && dict.word_matches_syllables(h.word, &parts)
    });
    if heads.is_empty() {
        return None;
    }
    if let Some(term) = domain(dict, &heads, stem, tail, ctx.context_before) {
        return Some((term, parts.join("'"), true));
    }
    if !weak || matches!(tail, "zh" | "ch" | "sh") {
        return None;
    }
    let py = parts.join("'");
    let term = indexed(dict, &heads, &py, tail)?;
    Some((term, py, false))
}

impl Term<'_> {
    fn candidate(&self, word: String, py: String, cut: u16, end: u16, score: f64) -> Candidate {
        let prefix = PathStep {
            start: 0,
            end: cut,
            word: self.head.word.into(),
            pinyin: py,
            kind: EdgeKind::Exact,
            freq: self.head.freq,
        };
        let suffix = PathStep {
            start: cut,
            end,
            word: self.word.into(),
            pinyin: self.reading.into(),
            kind: EdgeKind::Abbrev,
            freq: self.freq,
        };
        let mut evidence = PathEvidence::default();
        evidence.edits.abbrev = (end - cut) as u8;
        evidence.lex_score = f64::from(self.head.freq).ln_1p() + f64::from(self.freq).ln_1p();
        evidence.add_rule(score - evidence.lex_score);
        Candidate {
            text: word,
            start: 0,
            end,
            steps: smallvec::smallvec![prefix, suffix],
            source: CandidateSource::Sentence,
            flags: self.head.flags,
            evidence,
            comment: None,
        }
    }

    // 保留同音整词及同词头的单步纠错（如「上海地铁」「上海滩」）。
    // 短词临时拼成的句子需要有完整词条佐证。
    fn supports(&self, c: &Candidate, dict: &TjDict, stem: &str, size: usize) -> bool {
        if !matches!(
            c.source,
            CandidateSource::JianpinDict | CandidateSource::Sentence
        ) || c.evidence.edits.is_clean()
            || c.text.strip_prefix(self.head.word) == Some(self.word)
        {
            return true;
        }
        if c.steps.len() == 1 {
            return c.text.starts_with(self.head.word)
                || c.evidence.edits.total_typos() == 0
                    && c.text.chars().count() == self.head.word.chars().count() + size;
        }
        let [head, suffix] = c.steps.as_slice() else {
            return false;
        };
        if c.evidence.edits.total_typos() != 0
            || head.end as usize != stem.len()
            || head.kind != EdgeKind::Exact
            || suffix.word.chars().count() != size
        {
            return false;
        }
        let full = format!("{}{}", stem, suffix.pinyin.replace('\'', ""));
        phrase(dict, &full, &c.text).is_some()
    }
}

const INITIALS: &[u8] = b"bcdfghjklmnpqrstwxyz";

pub(super) fn recover(
    out: &mut Vec<Candidate>,
    ctx: &ComposeContext<'_>,
    dict: &TjDict,
    db: &UserDb,
    cfg: &EngineConfig,
) {
    let key = ctx.clean_input;
    let n = key.len();
    let Some(top) = out.first() else { return };
    if !((6..=22).contains(&n) || (n == 3 && !ctx.context_before.is_empty())) {
        return;
    }
    if cfg.shuangpin != ShuangpinScheme::Full
        || cfg.traditional_mode
        || ctx.shuangpin_expanded
        || ctx.has_exact_full_cover
        || !key.bytes().all(|b| b.is_ascii_lowercase())
        || !key.as_bytes()[n - 2..].iter().all(|b| INITIALS.contains(b))
        || !ctx
            .raw_user_input
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'\'')
        || is_protected_candidate(top)
        || context::is_action(top)
        || top.source != CandidateSource::English
            && top.is_full_coverage(n)
            && top.evidence.edits.is_clean()
        || top.source == CandidateSource::English
            && (top.text != key || dict.lookup_english_exact(key).is_some())
        || db.unigram_boost(key, &top.text) > 0.0
        || !db.pins_for(key).is_empty()
        || context::has_han_tail(ctx.context_before, 1) && context::keep_choice(ctx.context_before, db, top)
    {
        return;
    }

    if n == 3 {
        after_ime(out, ctx, dict, db);
        return;
    }
    let literal = top.source == CandidateSource::English;
    let weak = literal || !top.is_full_coverage(n) || top.evidence.lm_score < -14.0;
    for size in 2..=5.min(n - 4) {
        let (stem, tail) = key.split_at(n - size);
        if tail != "azb" && !INITIALS.contains(&tail.as_bytes()[0]) {
            break;
        }
        let Some((t, py, specific)) = lookup(dict, ctx, stem, tail, weak) else {
            continue;
        };
        let word = format!("{}{}", t.head.word, t.word);
        let full_tail = t.reading.replace('\'', "");
        if !t
            .reading
            .split('\'')
            .filter_map(|s| s.bytes().next())
            .eq(tail.bytes())
            || db.is_blocked(key, &word)
            || db.is_blocked(ctx.raw_user_input, &word)
            || db.is_blocked(&format!("{stem}{full_tail}"), &word)
            || db.is_blocked(stem, t.head.word)
            || db.is_blocked(key, t.head.word)
            || db.is_blocked(tail, t.word)
            || db.is_blocked(&full_tail, t.word)
        {
            return;
        }

        let pos = out.iter().position(|c| c.text == word);
        if pos.is_some_and(|i| is_protected_candidate(&out[i]) || context::is_action(&out[i])) {
            return;
        }
        // 普通词典搭配只能补充已有的合理解，不能把「不是很」擅自补成「不是很难」。
        if !specific && !literal && pos.is_some_and(|i| i < 5) {
            return;
        }
        let slot = usize::from(!t.promote && pos != Some(0));
        let cut = stem.len() as u16;
        let score = top.score() - slot as f64;
        let make_candidate = || t.candidate(word, py, cut, n as u16, score);
        if let Some(i) = pos {
            let c = &out[i];
            if c.is_full_coverage(n)
                && c.evidence.edits.total_typos() == 0
                && (c.source == CandidateSource::JianpinDict
                    || matches!(c.steps.as_slice(),[a,b]
                    if a.kind==EdgeKind::Exact && a.end==cut && b.kind.is_abbrev() && b.word==t.word))
            {
                let delta = (score - c.score()).max(0.0);
                out[i].evidence.add_rule(delta);
                context::move_word(out, i, slot);
            } else {
                out.remove(i);
                out.insert(slot, make_candidate());
            }
        } else {
            out.insert(slot, make_candidate());
        }
        if literal || specific {
            crate::quality::retain_alternatives(out, |_, c| {
                if !c.is_full_coverage(n)
                    || is_protected_candidate(c)
                    || context::is_action(c)
                    || db.unigram_boost(key, &c.text) > 0.0
                {
                    return true;
                }
                if c.source == CandidateSource::English && c.text == key {
                    return false;
                }
                !specific || t.supports(c, dict, stem, size)
            });
        }
        if slot == 0 {
            crate::mixed_initials::offer_prefix(out, key, stem, t.head, db);
        }
        return;
    }
}
