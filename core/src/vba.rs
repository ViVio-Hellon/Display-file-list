//! VBA の組み込み関数 `Val` の再現(Python 版 `app/services/vba_compat.py` と同じ読み方)
//!
//! 一覧の並べ替えキー(文書番号の先頭の数字)を決めているので、ふつうの数の読み方に置き換えると
//! 並び順が変わる。
//!
//! - 空白・タブ・改行は**どこにあっても取り除いてから**読む(`" 1 2"` → 12)
//! - `&H`(16進)・`&O`(8進)。4桁以内は Integer として符号付き(`&HFFFF` → -1)、超えると Long
//! - 符号・小数点・指数(`E` / `D`)を読む。読めない字で止める(`6a` → 6)。1文字も読めなければ 0
//! - 全角数字(`１２`)は数字として読まない(移植計画 Q12)

/// `Val` の答え。整数で表せるものは整数(Python 版も `int` で返す)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    Int(i64),
    Float(f64),
}

impl Num {
    pub fn as_f64(self) -> f64 {
        match self {
            Num::Int(i) => i as f64,
            Num::Float(f) => f,
        }
    }
    pub fn is_zero(self) -> bool {
        self.as_f64() == 0.0
    }
    pub fn to_json(self) -> serde_json::Value {
        match self {
            Num::Int(i) => serde_json::json!(i),
            Num::Float(f) => serde_json::Number::from_f64(f).map(serde_json::Value::Number).unwrap_or(serde_json::Value::Null),
        }
    }
}

/// VBA `Val(text)`
pub fn val(text: &str) -> Num {
    let s: Vec<char> = text.chars().filter(|c| !matches!(c, ' ' | '\t' | '\n')).collect();
    if s.len() >= 2 && s[0] == '&' && matches!(s[1], 'H' | 'h' | 'O' | 'o') {
        let hexa = matches!(s[1], 'H' | 'h');
        let radix: u32 = if hexa { 16 } else { 8 };
        let digits: Vec<u32> = s[2..].iter().map_while(|c| c.to_digit(radix)).collect();
        if digits.is_empty() {
            return Num::Int(0);
        }
        // 桁が多くても下の 32 ビットは正しく残る(Python は大きな整数のまま & 0xFFFFFFFF する)
        let mut value: u128 = 0;
        let mut big = false;
        for d in digits {
            match value.checked_mul(radix as u128).and_then(|v| v.checked_add(d as u128)) {
                Some(v) => value = v,
                None => {
                    big = true;
                    value = value.wrapping_mul(radix as u128).wrapping_add(d as u128);
                }
            }
        }
        if !big && value <= 0xFFFF {
            let v = value as i64;
            return Num::Int(if v >= 0x8000 { v - 0x10000 } else { v });
        }
        let v = (value & 0xFFFF_FFFF) as i64;
        return Num::Int(if v >= 0x8000_0000 { v - 0x1_0000_0000 } else { v });
    }

    // [+-]?([0-9]*)(\.[0-9]*)?([EeDd][+-]?[0-9]+)?
    let mut i = 0;
    let mut text = String::new();
    if i < s.len() && (s[i] == '+' || s[i] == '-') {
        text.push(s[i]);
        i += 1;
    }
    let mut mantissa_digits = 0;
    while i < s.len() && s[i].is_ascii_digit() {
        text.push(s[i]);
        i += 1;
        mantissa_digits += 1;
    }
    if i < s.len() && s[i] == '.' {
        text.push('.');
        i += 1;
        while i < s.len() && s[i].is_ascii_digit() {
            text.push(s[i]);
            i += 1;
            mantissa_digits += 1;
        }
    }
    if mantissa_digits == 0 {
        return Num::Int(0);
    }
    if i < s.len() && matches!(s[i], 'E' | 'e' | 'D' | 'd') {
        let mut j = i + 1;
        let mut exp = String::from("e");
        if j < s.len() && (s[j] == '+' || s[j] == '-') {
            exp.push(s[j]);
            j += 1;
        }
        let start = j;
        while j < s.len() && s[j].is_ascii_digit() {
            exp.push(s[j]);
            j += 1;
        }
        if j > start {
            text.push_str(&exp);
        }
    }
    let number: f64 = text.parse().unwrap_or(0.0);
    if number.fract() == 0.0 && number.abs() < 1e15 {
        Num::Int(number as i64)
    } else {
        Num::Float(number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basics() {
        assert_eq!(val("6-1"), Num::Int(6));
        assert_eq!(val(" 1 2"), Num::Int(12));
        assert_eq!(val("&HFFFF"), Num::Int(-1));
        assert_eq!(val("&H10000"), Num::Int(65536));
        assert_eq!(val("1e3"), Num::Int(1000));
        assert_eq!(val("1.5"), Num::Float(1.5));
        assert_eq!(val("１２"), Num::Int(0));
        assert_eq!(val("abc"), Num::Int(0));
    }
}
