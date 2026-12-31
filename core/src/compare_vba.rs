//! VBA の「一覧」と突き合わせる(Python 版 `scripts/compare_with_vba.py` の置き換え。`FileListTool.exe --compare-vba`)
//!
//! 1. Excel 版で班を選んで「一覧取得」を押す
//! 2. `vba/照合用_一覧をCSVで書き出す.bas` を取り込み、`ExportListToCsv` を実行 → `一覧_照合用.csv`
//! 3. 同じPCで: `FileListTool.exe --compare-vba --csv "…\一覧_照合用.csv" --folder "…\A班"`
//!
//! **VBA 互換モード**(直す前の VBA と同じ動き)で一覧を作って、行ごとに比べる。直した版(Q2・Q3)との違いは
//! 「意図した違い」として別に出す。戻り値: 0 = すべて一致 / 1 = 違いあり / 2 = 読めない

use std::collections::HashMap;
use std::path::Path;

use chrono::NaiveDateTime;

use crate::file_list::{self, FileRow};

pub struct VbaRow {
    pub doc_no: String,
    pub title: String,
    pub modified: String,
    pub ext: String,
}

/// CSV の1行を欄に分ける(引用符の中の , と "" を読む)
fn split_csv(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => out.push(std::mem::take(&mut cur)),
            (c, _) => cur.push(c),
        }
    }
    out.push(cur);
    out
}

pub fn read_vba_csv(path: &Path) -> std::io::Result<Vec<VbaRow>> {
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(&bytes)).into_owned();
    let mut lines = text.lines();
    let header = split_csv(lines.next().unwrap_or(""));
    let idx = |name: &str| header.iter().position(|h| h == name);
    let (a, b, c, d) = (idx("文書番号"), idx("名称"), idx("更新日時"), idx("拡張子"));
    let cell = |cells: &Vec<String>, i: Option<usize>| i.and_then(|i| cells.get(i).cloned()).unwrap_or_default();
    Ok(lines
        .map(split_csv)
        .map(|cells| VbaRow { doc_no: cell(&cells, a), title: cell(&cells, b), modified: cell(&cells, c), ext: cell(&cells, d) })
        .collect())
}

fn parse_date(text: &str) -> Option<NaiveDateTime> {
    ["%Y/%m/%d %H:%M:%S", "%Y/%m/%d %H:%M", "%Y-%m-%d %H:%M:%S"].iter().find_map(|f| NaiveDateTime::parse_from_str(text.trim(), f).ok())
}

fn hint(field: &str, py: &str) -> &'static str {
    let numeric = !py.is_empty() && py.chars().all(|c| c.is_ascii_digit() || c == '.');
    let dateish = regex::Regex::new(r"^\d{1,4}-\d{1,2}(-\d{1,2})?$").unwrap().is_match(py);
    if field == "title" && (numeric || dateish) {
        return "K7: Excel がセルを数値か日付に変えた可能性(Rust は文字のまま)";
    }
    if field == "modified" {
        return "時刻の違い。共有フォルダでは秒が丸められることがある";
    }
    ""
}

/// 違いの一覧 [(行番号, 項目, VBA, Rust, 手がかり)]
pub fn compare(vba: &[VbaRow], rows: &[FileRow]) -> Vec<(usize, String, String, String, String)> {
    let mut diffs = Vec::new();
    for i in 0..vba.len().max(rows.len()) {
        let (v, p) = (vba.get(i), rows.get(i));
        let (Some(v), Some(p)) = (v, p) else {
            diffs.push((i + 1, "行".into(), if v.is_none() { "(無い)".into() } else { "あり".into() },
                        p.map(|r| r.file_name.clone()).unwrap_or_else(|| "(無い)".into()), "行の数が違う".into()));
            continue;
        };
        for (field, vv, pv) in [("doc_no", &v.doc_no, &p.parsed.doc_no), ("title", &v.title, &p.parsed.title), ("ext", &v.ext, &p.parsed.ext)] {
            if vv != pv {
                diffs.push((i + 1, field.into(), vv.clone(), pv.clone(), hint(field, pv).into()));
            }
        }
        if p.parsed.blank_row {
            if !v.modified.trim().is_empty() {
                diffs.push((i + 1, "modified".into(), v.modified.clone(), String::new(), "空行のはず(_ が2つ以上)".into()));
            }
            continue;
        }
        let close = parse_date(&v.modified).map(|d| (d - p.modified).num_seconds().abs() <= 1).unwrap_or(false);
        if !close {
            diffs.push((i + 1, "modified".into(), v.modified.clone(), p.modified.format("%Y/%m/%d %H:%M:%S").to_string(), hint("modified", "").into()));
        }
    }
    diffs
}

/// (標準出力の文, 戻り値)
pub fn run(csv: &Path, folder: &Path) -> (String, i32) {
    let mut out = String::new();
    let (mut vba, entries) = match (read_vba_csv(csv), file_list::scan_files(folder)) {
        (Ok(v), Ok(e)) => (v, e),
        (Err(e), _) | (_, Err(e)) => return (format!("読めません: {e}"), 2),
    };
    while vba.last().map(|r| r.doc_no.is_empty() && r.title.is_empty() && r.modified.is_empty() && r.ext.is_empty()).unwrap_or(false) {
        vba.pop();
    }
    let strict = match file_list::build_rows(&entries, true) {
        Ok(r) => r,
        Err(stop) => {
            return (format!("このフォルダでは VBA は途中で止まります(実行時エラー9): {}\nRust の直した版は止まらずに一覧を作ります(移植計画 Q3)。", stop.0), 1);
        }
    };
    let mut rows = strict.clone();
    while rows.last().map(|r| r.parsed.blank_row).unwrap_or(false) {
        rows.pop();
    }
    let diffs = compare(&vba, &rows);
    out.push_str(&format!("VBA {} 行 / Rust(VBA 互換){} 行\n", vba.len(), rows.len()));
    if diffs.is_empty() {
        out.push_str("VBA 互換モードの結果は、VBA の一覧とすべて一致しました。\n");
    } else {
        out.push_str(&format!("違い {} か所:\n", diffs.len()));
        for (row, field, v, p, h) in &diffs {
            out.push_str(&format!("  {row} 行目 {field}: VBA「{v}」 / Rust「{p}」 {h}\n"));
        }
    }
    let fixed: HashMap<String, FileRow> = file_list::build_rows(&entries, false).unwrap_or_default().into_iter().map(|r| (r.file_name.clone(), r)).collect();
    let changed: Vec<&FileRow> = strict.iter().filter(|r| r.parsed.blank_row).collect();
    if !changed.is_empty() {
        out.push_str(&format!("\n意図した違い(Q2: _ が2つ以上。VBA では空行、直した版では一覧に出る) {} 件:\n", changed.len()));
        for r in changed {
            if let Some(f) = fixed.get(&r.file_name) {
                out.push_str(&format!("  {} → 文書番号「{}」 名称「{}」 拡張子「{}」\n", r.file_name, f.parsed.doc_no, f.parsed.title, f.parsed.ext));
            }
        }
    }
    (out.trim_end().to_string(), if diffs.is_empty() { 0 } else { 1 })
}
