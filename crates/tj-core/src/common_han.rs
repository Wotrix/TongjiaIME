use rustc_hash::FxHashSet;
use std::sync::OnceLock;

struct HanTables {
    common: FxHashSet<char>,
    core: FxHashSet<char>,
}

static HAN_TABLES: OnceLock<HanTables> = OnceLock::new();

const COMMON_HAN_RAW: &str = include_str!("../../../data/common_han.txt");
const CORE_HAN_RAW: &str = include_str!("../../../data/core_han.txt");

fn tables() -> &'static HanTables {
    HAN_TABLES.get_or_init(|| HanTables {
        common: COMMON_HAN_RAW.chars().filter(|c| !c.is_whitespace()).collect(),
        core: CORE_HAN_RAW.chars().filter(|c| !c.is_whitespace()).collect(),
    })
}

/// GB2312 一级+二级常用汉字（6763 字）。
#[inline]
pub fn is_common_han(ch: char) -> bool {
    tables().common.contains(&ch)
}

/// GB2312 一级高频核心汉字（3755 字），用于单字通道首屏主竞争；二级字与扩展区生僻字后置保留。
#[inline]
pub fn is_core_han(ch: char) -> bool {
    tables().core.contains(&ch)
}

/// 前文实义字根呼应检测中显式排除的高频虚字/代词/介词/数词/常用动词。
#[inline]
pub fn is_context_echo_stop_char(ch: char) -> bool {
    matches!(
        ch,
        '的' | '了' | '是' | '在' | '有' | '和' | '就' | '不' | '人' | '我' | '都' | '一'
            | '个' | '上' | '也' | '很' | '到' | '说' | '要' | '去' | '你' | '会' | '着' | '没'
            | '看' | '好' | '这' | '那' | '里' | '下' | '来' | '过' | '得' | '地' | '之' | '大'
            | '小' | '多' | '少' | '中' | '为' | '以' | '于' | '而' | '与' | '对' | '把' | '被'
            | '让' | '给' | '从' | '向' | '往' | '能' | '可' | '吗' | '呢' | '吧' | '啊' | '呀'
            | '哦' | '嘛' | '他' | '她' | '它' | '们' | '还' | '又' | '再' | '才' | '已' | '经'
            | '做' | '作' | '成' | '发' | '出' | '进' | '开' | '关' | '用' | '想' | '知' | '道'
    )
}

/// 通用前文实义字根呼应检测（如「山盟海誓的 + 誓言」共享「誓」、「距离超市 + 离」共享「离」）；
/// 只检查当前子句末尾 8 字内的实义字，显式排除高频虚字防止无关常用字误抬分。
pub fn has_salient_context_echo(ctx: &str, word: &str) -> bool {
    if ctx.is_empty() || word.is_empty() || word.chars().count() > 4 {
        return false;
    }
    for ch in word.chars() {
        if !('\u{4E00}'..='\u{9FFF}').contains(&ch) || is_context_echo_stop_char(ch) {
            continue;
        }
        if ctx.chars().rev().take(8).any(|c| c == ch) {
            return true;
        }
    }
    false
}

/// 高频常见中文单姓表（覆盖全国 96%+ 人口姓氏及全部常见多音姓氏，作为解码器与用户记忆层的唯一事实源）。
#[inline]
pub fn is_common_single_surname(ch: char) -> bool {
    const COMMON_SURNAMES: &str =
        "王李张刘陈杨黄赵吴周徐孙马朱胡郭何林高罗郑梁谢宋唐许邓冯曹彭曾肖田董潘袁蔡蒋余于杜叶程魏苏吕丁任卢姚沈钟姜崔谭陆汪范廖石金韦贾夏傅方邹熊白孟秦邱侯江尹薛闫段雷龙黎史陶贺毛郝顾龚邵万钱严赖覃洪武莫孔康倪戴常温文乔安易牛齐邢葛苗庄费季童欧边单查区仇解朴种翟华岳乐盛宁景裴鲍包詹冉窦穆关毕涂庞蓝向项柯阮闵";
    COMMON_SURNAMES.contains(ch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_echo_matches_salient_char_within_window() {
        assert!(has_salient_context_echo("距离超市", "离"));
        assert!(has_salient_context_echo("山盟海誓的", "誓言"));
        assert!(!has_salient_context_echo("距离超市", "里"));
        assert!(!has_salient_context_echo("距离一二三四五六七八", "离"));
    }
}