//! ファイル名一覧(VBA `Get_FileName` の移植。Python 版 `app/services/file_list_service.py` と同じ)
//!
//! 指定したフォルダにある**全ファイル**(隠し・システムファイルも含む。サブフォルダは見ない)の名前を
//! `文書番号_名称.拡張子` として分け、文書番号の先頭の数字で並べる。
//!
//! ■ 分け方(`_` の数で変わる)
//!   `_` が1個: 文書番号 = `_` より前。並べ替えキー = Val(文書番号の最初の `-` より前)。0 なら空欄。
//!              `_` より後ろを `.` で分け、先頭が空でなければ 名称 = 先頭・拡張子 = 最後
//!   `_` が無い: 拡張子 = 最後の `.` より後ろ(無ければ名前全体)。名称 = 名前から「. + 拡張子」をすべて取り除いた残り
//!   `_` が2個以上: 最初の `_` で分ける(Q2 で直した。VBA は空行)
//!   `_` で終わる名前: 名称・拡張子を空欄にして理由を添える(Q3 で直した。VBA は実行時エラー9)
//!   `strict_vba` は直す前の VBA と同じ(VBA の結果と突き合わせる `--compare-vba` が使う)
//!
//! ■ フォルダの一覧(VER1.7.0): 直下のフォルダ。最初の `_` で分け、`.` では分けない
//!
//! ■ 並べ替え(VBA `Range("A1:E300").Sort`): 先頭 300 行だけ。数値の昇順。空欄は後ろ・読んだ順を保つ

use std::path::Path;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use serde_json::{json, Value};

use crate::folder_input::PyPath;
use crate::vba::{self, Num};

/// VBA `WS.Range("A1:E300").Sort`
pub const SORT_LIMIT_ROWS: usize = 300;
pub const NOTE_TAIL_EMPTY: &str = "「_」の後ろに名前がないため、名称と拡張子は空欄です";
pub const NOTE_FOLDER_TAIL_EMPTY: &str = "「_」の後ろに名前がないため、名称は空欄です";
pub const TARGET_FILES: &str = "files";
pub const TARGET_FOLDERS: &str = "folders";
pub const TARGETS: [&str; 2] = [TARGET_FILES, TARGET_FOLDERS];

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedName {
    /// None = 空欄
    pub sort_key: Option<Num>,
    pub doc_no: String,
    pub title: String,
    pub ext: String,
    /// VBA 互換モードで `_` が2つ以上 = 何も書かない行
    pub blank_row: bool,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileRow {
    pub file_name: String,
    pub modified: NaiveDateTime,
    pub parsed: ParsedName,
}

#[derive(Debug, Clone)]
pub struct FileList {
    pub folder: String,
    pub title: String,
    pub fetched_at: NaiveDateTime,
    pub rows: Vec<FileRow>,
    pub sorted_rows: usize,
    pub target: String,
}

/// `strict_vba` のときだけ。VBA が実行時エラー9で止まる名前
#[derive(Debug, Clone, PartialEq)]
pub struct VbaWouldStop(pub String);

fn key_of(head: &str) -> Option<Num> {
    if head.is_empty() {
        return None;
    }
    let key = vba::val(head.split('-').next().unwrap_or(""));
    if key.is_zero() { None } else { Some(key) }
}

pub fn parse_name(file_name: &str, strict_vba: bool) -> Result<ParsedName, VbaWouldStop> {
    let count = file_name.split('_').count();
    if count == 1 {
        return Ok(parse_without_underscore(file_name));
    }
    if count > 2 && strict_vba {
        return Ok(ParsedName { blank_row: true, ..Default::default() });
    }
    let (head, tail) = file_name.split_once('_').unwrap_or((file_name, ""));
    if tail.is_empty() && strict_vba {
        return Err(VbaWouldStop(file_name.to_string()));
    }
    let mut parsed = ParsedName { doc_no: head.to_string(), sort_key: key_of(head), ..Default::default() };
    let buf: Vec<&str> = tail.split('.').collect();
    if !buf[0].is_empty() {
        parsed.title = buf[0].to_string();
        parsed.ext = buf[buf.len() - 1].to_string();
    } else {
        parsed.note = NOTE_TAIL_EMPTY.to_string();
    }
    Ok(parsed)
}

fn parse_without_underscore(file_name: &str) -> ParsedName {
    // VBA InStrRev(…, ".")
    let ext = match file_name.rfind('.') {
        Some(pos) => &file_name[pos + 1..],
        None => file_name,
    };
    // VBA Replace は既定で大文字小文字を区別し、すべての出現を置き換える
    let title = file_name.replace(&format!(".{ext}"), "");
    ParsedName { title, ext: ext.to_string(), ..Default::default() }
}

/// フォルダの名前 → 1行。最初の `_` で分けるだけ(`.` では分けない)
pub fn parse_folder_name(name: &str) -> ParsedName {
    let Some((head, tail)) = name.split_once('_') else {
        return ParsedName { title: name.to_string(), ..Default::default() };
    };
    let mut parsed = ParsedName { doc_no: head.to_string(), title: tail.to_string(), sort_key: key_of(head), ..Default::default() };
    if tail.is_empty() {
        parsed.note = NOTE_FOLDER_TAIL_EMPTY.to_string();
    }
    parsed
}

/// 先頭 `limit` 行を並べ替え(空欄は後ろ・同じ値は読んだ順)、残りはそのまま後ろに付ける
pub fn sort_rows(mut rows: Vec<FileRow>, limit: usize) -> Vec<FileRow> {
    let n = rows.len().min(limit);
    rows[..n].sort_by(|a, b| {
        let ka = (a.parsed.sort_key.is_none(), a.parsed.sort_key.map(|k| k.as_f64()).unwrap_or(0.0));
        let kb = (b.parsed.sort_key.is_none(), b.parsed.sort_key.map(|k| k.as_f64()).unwrap_or(0.0));
        ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
    });
    rows
}

/// `(ファイル名, 更新日時)` を読んだ順に受け取り、並べ替えた行を返す
pub fn build_rows(entries: &[(String, NaiveDateTime)], strict_vba: bool) -> Result<Vec<FileRow>, VbaWouldStop> {
    let mut rows = Vec::with_capacity(entries.len());
    for (name, modified) in entries {
        rows.push(FileRow { file_name: name.clone(), modified: *modified, parsed: parse_name(name, strict_vba)? });
    }
    Ok(sort_rows(rows, SORT_LIMIT_ROWS))
}

pub fn build_folder_rows(entries: &[(String, NaiveDateTime)]) -> Vec<FileRow> {
    let rows = entries
        .iter()
        .map(|(name, modified)| FileRow { file_name: name.clone(), modified: *modified, parsed: parse_folder_name(name) })
        .collect();
    sort_rows(rows, SORT_LIMIT_ROWS)
}

/// FSO の DateLastModified は秒まで(端数は切り捨て)。この端末の時刻で
pub fn local_time_of(meta: &std::fs::Metadata) -> NaiveDateTime {
    let secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64))
        .unwrap_or(0);
    match Local.timestamp_opt(secs, 0) {
        chrono::LocalResult::Single(t) => t.naive_local(),
        chrono::LocalResult::Ambiguous(t, _) => t.naive_local(),
        chrono::LocalResult::None => DateTime::from_timestamp(secs, 0).map(|t| t.naive_utc()).unwrap_or_default(),
    }
}

/// フォルダ直下のファイル / フォルダ(読んだ順)
pub fn scan(folder: &Path, folders: bool) -> std::io::Result<Vec<(String, NaiveDateTime)>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let Ok(entry) = entry else { continue };
        // os.scandir の is_file / is_dir と stat はリンクの先を見る
        let Ok(meta) = std::fs::metadata(entry.path()) else { continue };
        if (folders && meta.is_dir()) || (!folders && meta.is_file()) {
            out.push((entry.file_name().to_string_lossy().into_owned(), local_time_of(&meta)));
        }
    }
    Ok(out)
}

pub fn scan_files(folder: &Path) -> std::io::Result<Vec<(String, NaiveDateTime)>> {
    scan(folder, false)
}

/// フォルダは呼ぶ側で確かめておく(`folder_input::parse`)
pub fn list_folder(folder: &PyPath, target: &str, now: NaiveDateTime) -> std::io::Result<FileList> {
    let real = folder.to_path_buf();
    let rows = if target == TARGET_FOLDERS {
        build_folder_rows(&scan(&real, true)?)
    } else {
        build_rows(&scan(&real, false)?, false).unwrap_or_default()
    };
    let name = folder.name();
    let text = folder.to_py_string();
    Ok(FileList {
        title: if name.is_empty() { text.clone() } else { name },
        folder: text,
        fetched_at: now,
        sorted_rows: rows.len().min(SORT_LIMIT_ROWS),
        rows,
        target: target.to_string(),
    })
}

/// Excel 既定の日付時刻の見え方 `yyyy/m/d h:mm`(移植計画 Q11)
pub fn format_modified(v: &NaiveDateTime) -> String {
    use chrono::{Datelike, Timelike};
    format!("{}/{}/{} {}:{:02}", v.year(), v.month(), v.day(), v.hour(), v.minute())
}

pub fn to_json(result: &FileList) -> Value {
    let rows: Vec<Value> = result
        .rows
        .iter()
        .map(|row| {
            let p = &row.parsed;
            json!({
                "file_name": row.file_name,
                "doc_no": p.doc_no,
                "title": p.title,
                "modified": format_modified(&row.modified),
                "modified_iso": row.modified.format("%Y-%m-%dT%H:%M:%S").to_string(),
                "ext": p.ext,
                "note": p.note,
            })
        })
        .collect();
    let total = rows.len();
    let unsorted = total - result.sorted_rows;
    let mut message = format!("{total} 件");
    if unsorted > 0 {
        message.push_str(&format!("(先頭 {SORT_LIMIT_ROWS} 件だけ並べ替えています。残りの {unsorted} 件は読んだ順です)"));
    }
    json!({
        "folder": result.folder,
        "target": result.target,
        "title": result.title,
        "fetched_at": result.fetched_at.format("%Y/%m/%d %H:%M:%S").to_string(),
        "count": total,
        "sorted_rows": result.sorted_rows,
        "message": message,
        "rows": rows,
    })
}
