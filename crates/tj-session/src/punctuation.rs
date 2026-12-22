/// 标点分类结果（严格对标微信输入法表层交互规范）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PunctAction {
    /// 并入当前组合串（例如组合态下的句点 `.` 用于输入 URL / 文件名，如 nihao.com）
    MergeIntoComposition,
    /// 先上屏首选候选，再跟随输出中文标点（如 `nihao` + `,` -> `你好，`）
    CommitWith(&'static str),
    /// 直接输出映射后的静态标点串（或组合态提交后跟随半角标点）
    Direct(&'static str),
    /// 未在全角映射表中的标点（如 `-` `=` `+` `/` `*` `@` `#` `$` `%` `&` `|` `~` `` ` `` `{` `}`），原样输出字符本身
    DirectChar,
}

/// 根据字符、Shift 状态、是否在组合态、以及前一个上屏字符（如数字）决定标点行为
pub fn classify_punctuation(
    ch: char,
    shift_held: bool,
    in_composition: bool,
    last_char: Option<char>,
) -> PunctAction {
    classify_punctuation_with(ch, shift_held, in_composition, last_char, true, false)
}

/// 判断当前非组合态上下文是否紧跟英文/数字表达式末尾（用于 `.` 自动输出半角句点/小数点）
pub fn is_english_dot_context(context_before: &str, last_char: Option<char>) -> bool {
    let last = last_char.or_else(|| context_before.chars().last());
    let Some(c) = last else {
        return false;
    };
    if c.is_ascii_alphanumeric() {
        return true;
    }
    if !matches!(c, ')' | ']' | '}' | '"' | '\'' | '`' | '_' | ' ') {
        return false;
    }
    for ch in context_before.chars().rev() {
        if matches!(
            ch,
            '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\'' | '`' | '_' | ' '
        ) {
            continue;
        }
        return ch.is_ascii_alphanumeric();
    }
    false
}

/// 判断前文末尾是否是孤立的 Windows 盘符字母（如行首/空白/括号后的单字母 `C`、`D`）
pub fn is_drive_letter_context(context_before: &str, last_char: Option<char>) -> bool {
    let Some(c) = last_char.or_else(|| context_before.chars().last()) else {
        return false;
    };
    if !c.is_ascii_alphabetic() {
        return false;
    }
    let mut chars = context_before.chars().rev();
    let tail = chars.next();
    let prev = if tail == Some(c) { chars.next() } else { tail };
    match prev {
        None => true,
        Some(p) => !p.is_ascii_alphanumeric() && p != '_',
    }
}

/// 带开关控制的标点分类器（支持数字间英文标点开关与 `/` 键输出顿号开关）
pub fn classify_punctuation_with(
    ch: char,
    shift_held: bool,
    in_composition: bool,
    last_char: Option<char>,
    auto_number_punct: bool,
    slash_to_dunhao: bool,
) -> PunctAction {
    classify_punctuation_in_context(
        ch,
        shift_held,
        in_composition,
        last_char,
        "",
        auto_number_punct,
        slash_to_dunhao,
    )
}

/// 带前文上下文感知的标点分类器（支持英文/数字表达式尾部按 `.` 自动半角，如 `3.14`、`main.rs`、`foo().`、`Hello world .`）
pub fn classify_punctuation_in_context(
    ch: char,
    _shift_held: bool,
    in_composition: bool,
    last_char: Option<char>,
    context_before: &str,
    auto_number_punct: bool,
    slash_to_dunhao: bool,
) -> PunctAction {
    // 规则 1：非组合态数字后紧跟 `.` / `:` / `,` 自动半角（支持 3.14 / 12:30 / 1,000）；
    // 以及英文/数字表达式后按 `.` 自动半角（支持 wotrix@foxmail.com / main.rs / console.log / foo(). / Hello .），
    // Windows 盘符路径（如 `C:\`）的单字母后 `:` 与 `:` 后 `\` 自动半角；
    // 而普通英文字母后的 `,` / `:` 保持中文标点，中文汉字后的 `.` 仍保持 `。`！
    if auto_number_punct && !in_composition {
        if last_char.map(|c| c.is_ascii_digit()).unwrap_or(false) {
            match ch {
                '.' => return PunctAction::Direct("."),
                ':' => return PunctAction::Direct(":"),
                ',' => return PunctAction::Direct(","),
                _ => {}
            }
        } else if ch == ':'
            && last_char.map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
            && is_drive_letter_context(context_before, last_char)
        {
            return PunctAction::Direct(":");
        } else if ch == '\\' && last_char == Some(':') {
            return PunctAction::Direct("\\");
        } else if ch == '.' && is_english_dot_context(context_before, last_char) {
            return PunctAction::Direct(".");
        }
    }

    // 规则 1.5：中文下按 `/` 键输出顿号 `、`（开启后无论组字态还是非组字态均立即输出顿号）
    if slash_to_dunhao && ch == '/' {
        return if in_composition {
            PunctAction::CommitWith("、")
        } else {
            PunctAction::Direct("、")
        };
    }

    // 规则 2：组合态下 `.` / `@` / `/` 并入组合，方便 URL / 邮箱 / 路径输入（如 test@gmail.com、https://...）
    if in_composition && matches!(ch, '.' | '@' | '/') {
        return PunctAction::MergeIntoComposition;
    }

    // 规则 3：标准中文全角标点映射（组合态按 `"` 同样走 CommitWith("\"")，由上层按弯引号/直角引号规则解析）
    let mapped = match ch {
        ',' => "，",
        '.' => "。",
        '?' => "？",
        '!' => "！",
        ':' => "：",
        ';' => "；",
        '(' => "（",
        ')' => "）",
        '[' => "【",
        ']' => "】",
        '<' => "《",
        '>' => "》",
        '\\' => "、",
        '$' => "￥",
        '^' => "……",
        '_' => "——",
        '"' => "\"",
        '\'' => "'",
        _ => return PunctAction::DirectChar,
    };

    if in_composition {
        PunctAction::CommitWith(mapped)
    } else {
        PunctAction::Direct(mapped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wetype_punctuation_rules() {
        // nihao + , -> 提交+，
        assert_eq!(
            classify_punctuation(',', false, true, None),
            PunctAction::CommitWith("，")
        );
        // nihao + . -> 并入组合
        assert_eq!(
            classify_punctuation('.', false, true, None),
            PunctAction::MergeIntoComposition
        );
        // 3 + . -> 半角 .
        assert_eq!(
            classify_punctuation('.', false, false, Some('3')),
            PunctAction::Direct(".")
        );
        // 12 + : -> 半角 :
        assert_eq!(
            classify_punctuation(':', false, false, Some('2')),
            PunctAction::Direct(":")
        );
        // auto_number_punct 关闭时，数字后仍输出中文标点
        assert_eq!(
            classify_punctuation_with('.', false, false, Some('3'), false, false),
            PunctAction::Direct("。")
        );
        assert_eq!(
            classify_punctuation_with(':', false, false, Some('2'), false, false),
            PunctAction::Direct("：")
        );
        // slash_to_dunhao 开启时，/ 直接输出顿号 、（组合态提交并附 、）
        assert_eq!(
            classify_punctuation_with('/', false, false, None, true, true),
            PunctAction::Direct("、")
        );
        assert_eq!(
            classify_punctuation_with('/', false, true, None, true, true),
            PunctAction::CommitWith("、")
        );
        // slash_to_dunhao 关闭时保持原行为（非组字态原样输出，组字态并入 URL/路径）
        assert_eq!(
            classify_punctuation_with('/', false, false, None, true, false),
            PunctAction::DirectChar
        );
        assert_eq!(
            classify_punctuation_with('/', false, true, None, true, false),
            PunctAction::MergeIntoComposition
        );
        // Shift+4 ($) 输出中文人民币符号 ￥
        assert_eq!(
            classify_punctuation('$', true, false, None),
            PunctAction::Direct("￥")
        );
        // 英文字母后紧跟 `.` 自动输出英文半角点（如 wotrix@foxmail.com / main.rs），但 `,` 与汉字后 `.` 保持中文标点
        assert_eq!(
            classify_punctuation('.', false, false, Some('l')),
            PunctAction::Direct(".")
        );
        assert_eq!(
            classify_punctuation('.', false, false, Some('好')),
            PunctAction::Direct("。")
        );
        assert_eq!(
            classify_punctuation(',', false, false, Some('K')),
            PunctAction::Direct("，")
        );
        assert_eq!(
            classify_punctuation_with('.', false, false, Some('l'), false, false),
            PunctAction::Direct("。")
        );
        // 英文表达式尾随括号/引号/空格后按 `.` 同样自动半角；中文后紧跟空格/括号仍保持中文句号 `。`
        assert_eq!(
            classify_punctuation_in_context('.', false, false, Some(')'), "foo()", true, false),
            PunctAction::Direct(".")
        );
        assert_eq!(
            classify_punctuation_in_context('.', false, false, Some(' '), "Hello world ", true, false),
            PunctAction::Direct(".")
        );
        assert_eq!(
            classify_punctuation_in_context('.', false, false, Some(' '), "你好 ", true, false),
            PunctAction::Direct("。")
        );
        assert_eq!(
            classify_punctuation_in_context('.', false, false, Some('）'), "（你好）", true, false),
            PunctAction::Direct("。")
        );
    }
}
