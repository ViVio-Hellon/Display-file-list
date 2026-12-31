//! 全角→半角(VBA `ConvertZenkakuToHankaku` の移植。Python 版 `app/services/halfwidth.py` と同じ表)
//!
//! U+FF01〜U+FF5E(！〜～ の 94 文字)→ U+0021〜U+007E、U+3000(全角空白)→ U+0020 の 95 文字だけ。
//! カタカナ・ひらがな・漢字・「〜」(U+301C)・「−」(U+2212)・「￥」(U+FFE5)・半角カナは変えない。

/// 1文字を半角に。表に無ければそのまま
pub fn half(c: char) -> char {
    let code = c as u32;
    if (0xFF01..=0xFF5E).contains(&code) {
        return char::from_u32(code - 0xFEE0).unwrap_or(c);
    }
    if code == 0x3000 {
        return ' ';
    }
    c
}

pub fn in_table(c: char) -> bool {
    let code = c as u32;
    (0xFF01..=0xFF5E).contains(&code) || code == 0x3000
}

pub fn to_halfwidth(text: &str) -> String {
    text.chars().map(half).collect()
}

/// 変わる文字(重複なし、出てきた順)
pub fn changed_chars(text: &str) -> Vec<char> {
    let mut seen = Vec::new();
    for c in text.chars() {
        if in_table(c) && !seen.contains(&c) {
            seen.push(c);
        }
    }
    seen
}

/// 表そのもの(全角の位置 → 半角の位置)
pub fn table() -> Vec<(u32, u32)> {
    let mut t: Vec<(u32, u32)> = (0xFF01..=0xFF5E).map(|c| (c, c - 0xFEE0)).collect();
    t.push((0x3000, 0x20));
    t.sort();
    t
}
