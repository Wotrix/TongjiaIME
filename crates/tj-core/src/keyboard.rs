/// QWERTY 物理键盘坐标（单位：键宽），用于 SmartTypo 邻键误按判定与距离加权
/// 行错位模拟标准 ANSI 键盘：第二行右移 0.25，第三行右移 0.75
const KEY_COORDS: [(f32, f32); 26] = [
    (0.25, 1.0), // a
    (4.75, 2.0), // b
    (2.75, 2.0), // c
    (2.25, 1.0), // d
    (2.00, 0.0), // e
    (3.25, 1.0), // f
    (4.25, 1.0), // g
    (5.25, 1.0), // h
    (7.00, 0.0), // i
    (6.25, 1.0), // j
    (7.25, 1.0), // k
    (8.25, 1.0), // l
    (6.75, 2.0), // m
    (5.75, 2.0), // n
    (8.00, 0.0), // o
    (9.00, 0.0), // p
    (0.00, 0.0), // q
    (3.00, 0.0), // r
    (1.25, 1.0), // s
    (4.00, 0.0), // t
    (6.00, 0.0), // u
    (3.75, 2.0), // v
    (1.00, 0.0), // w
    (1.75, 2.0), // x
    (5.00, 0.0), // y
    (0.75, 2.0), // z
];

/// 计算两个小写 ASCII 字母在 QWERTY 键盘上的欧氏距离
#[inline]
pub fn key_distance(a: u8, b: u8) -> f32 {
    if a == b {
        return 0.0;
    }
    if !(b'a'..=b'z').contains(&a) || !(b'a'..=b'z').contains(&b) {
        return 99.0;
    }
    let (ax, ay) = KEY_COORDS[(a - b'a') as usize];
    let (bx, by) = KEY_COORDS[(b - b'a') as usize];
    let dx = ax - bx;
    let dy = ay - by;
    (dx * dx + dy * dy).sqrt()
}

/// 各向异性物理键盘邻键附加对数代价：
/// 真实打字误差呈横向椭圆分布（同排紧邻误触如 g↔h、o↔i、n↔m 明显高于跨排斜键如 h↔b、h↔u）。
/// 同排紧邻（dy == 0, |dx| <= 1.05）返回 0.0；跨排或更远邻键返回平滑递增的正代价（0.45~0.95）。
#[inline]
pub fn key_substitution_extra_cost(a: u8, b: u8) -> f64 {
    if a == b || !(b'a'..=b'z').contains(&a) || !(b'a'..=b'z').contains(&b) {
        return 0.0;
    }
    let (ax, ay) = KEY_COORDS[(a - b'a') as usize];
    let (bx, by) = KEY_COORDS[(b - b'a') as usize];
    let dx = (ax - bx) as f64;
    let dy = (ay - by) as f64;
    if dy.abs() < 0.1 && dx.abs() <= 1.05 {
        return 0.0;
    }
    // 纵向跨行权重 1.8：跨行正上方/下方约 +0.45，跨行斜对角约 +0.65~0.95
    let aniso = (dx * dx + 1.8 * dy * dy).sqrt();
    ((aniso - 1.0).max(0.0) * 1.15).clamp(0.35, 1.1)
}

/// 判定两个按键是否为物理相邻键（阈值 1.45 覆盖同行邻键 1.0 与上下斜邻 1.03~1.35）
#[inline]
pub fn are_adjacent_keys(a: u8, b: u8) -> bool {
    a != b && key_distance(a, b) <= 1.45
}

/// 返回某小写字母的所有物理相邻键（静态查表，零分配）
pub fn qwerty_neighbors(ch: u8) -> &'static [u8] {
    match ch {
        b'a' => b"qwsz",
        b'b' => b"vghn",
        b'c' => b"xdfv",
        b'd' => b"erfcxs",
        b'e' => b"wsdr",
        b'f' => b"rtgvcd",
        b'g' => b"tyhbvf",
        b'h' => b"yujnbg",
        b'i' => b"ujko",
        b'j' => b"uikmnh",
        b'k' => b"iolmj",
        b'l' => b"opk",
        b'm' => b"njk",
        b'n' => b"bhjm",
        b'o' => b"iklp",
        b'p' => b"ol",
        b'q' => b"wa",
        b'r' => b"edft",
        b's' => b"wedxza",
        b't' => b"rfgy",
        b'u' => b"yhji",
        b'v' => b"cfgb",
        b'w' => b"qase",
        b'x' => b"zsdc",
        b'y' => b"tghu",
        b'z' => b"asx",
        _ => b"",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_common_typo_neighbors() {
        assert!(are_adjacent_keys(b'm', b'n')); // mihao -> nihao
        assert!(are_adjacent_keys(b'u', b'i'));
        assert!(are_adjacent_keys(b'g', b'h'));
        assert!(!are_adjacent_keys(b'q', b'p'));
        assert!(qwerty_neighbors(b'm').contains(&b'n'));
    }
}
