//! 出来事の記録を**書く・読む**(形は `events`。Python 版 `app/core/event_log.py` と同じ置き場所・同じ形)
//!
//! ログの出力先(既定 `%LOCALAPPDATA%\FileListTool\logs`)に、**端末ごと・日ごと**のファイル:
//!
//! ```text
//! 出来事_2026-10-16_PC-L1.jsonl     1行が1件(JSON)
//! なぜなぜ_PC-L1.jsonl              書いてもらったなぜなぜ(1行が1回の保存)
//! ```
//!
//! 書くのは裏の1本の糸で、要求は列に置くだけで戻る。出力先に書けなければ手元の logs へ書き、
//! 5分たったらもう一度出力先を試す。読むときはフォルダの中を全部読む(どの端末で起きたことも1つの一覧に)。

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime};
use serde_json::{json, Value};

use crate::events::{self, Fields};
use crate::{app_config, logging, pyjson, settings};

pub const KEEP_DAYS: i64 = 180;
const RETRY_SECONDS: u64 = 300;
const READ_LIMIT: usize = 50_000;
pub const EVENT_PREFIX: &str = "出来事_";
pub const NOTE_PREFIX: &str = "なぜなぜ_";
pub const EXPORT_DIR: &str = "書き出し";

struct Fallback {
    reason: String,
    since: Option<Instant>,
    dir: String,
}

static FALLBACK: Mutex<Fallback> = Mutex::new(Fallback { reason: String::new(), since: None, dir: String::new() });
/// 試験が書き先を名指しするとき
static OVERRIDE: Mutex<Option<PathBuf>> = Mutex::new(None);
static PENDING: AtomicUsize = AtomicUsize::new(0);
static WRITER: OnceLock<Mutex<Sender<(String, Value, PathBuf, PathBuf)>>> = OnceLock::new();

pub fn safe_name(name: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r#"[\\/:*?"<>|\s]+"#).unwrap());
    let replaced = re.replace_all(name, "_");
    let t = replaced.trim_matches('_');
    if t.is_empty() { "端末".into() } else { t.to_string() }
}

pub fn set_override(dir: Option<PathBuf>) {
    *OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = dir;
}

pub fn default_dir() -> PathBuf {
    if let Some(d) = OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return d;
    }
    app_config::local_root().join("logs")
}

pub fn configured_dir() -> PathBuf {
    if let Some(d) = OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return d;
    }
    settings::log_dir().unwrap_or_else(default_dir)
}

pub fn read_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![configured_dir()];
    let d = default_dir();
    if !logging::same_dir(&d, &dirs[0]) {
        dirs.push(d);
    }
    dirs
}

fn show(p: &Path) -> String {
    p.display().to_string()
}

pub fn status() -> Value {
    let want = configured_dir();
    let fb = FALLBACK.lock().unwrap_or_else(|e| e.into_inner());
    json!({
        "dir": show(&want), "default_dir": show(&default_dir()),
        "is_default": logging::same_dir(&want, &default_dir()),
        "writing_to": if fb.dir.is_empty() { show(&want) } else { fb.dir.clone() },
        "fallback": fb.reason, "keep_days": KEEP_DAYS, "terminal": app_config::terminal_name(),
    })
}

// ------------------------------------------------------------------
// 書く
// ------------------------------------------------------------------
fn writer() -> std::sync::MutexGuard<'static, Sender<(String, Value, PathBuf, PathBuf)>> {
    WRITER
        .get_or_init(|| {
            let (tx, rx) = channel::<(String, Value, PathBuf, PathBuf)>();
            std::thread::Builder::new()
                .name("event-log".into())
                .spawn(move || {
                    for (name, item, want, local) in rx {
                        append(&name, &item, &want, &local);
                        PENDING.fetch_sub(1, Ordering::SeqCst);
                    }
                })
                .expect("event-log");
            Mutex::new(tx)
        })
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn put(name: String, item: Value) {
    PENDING.fetch_add(1, Ordering::SeqCst);
    let job = (name, item, configured_dir(), default_dir());
    if writer().send(job).is_err() {
        PENDING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 1件を列に置く。すぐ戻る(書くのは裏の糸)。書き先は置いた時点で決める
pub fn record(item: Value) -> Value {
    let at = events::parse_at(&events::s(&item, "at")).unwrap_or_else(|| Local::now().naive_local());
    let terminal = events::text_or_empty(item.get("terminal"));
    let terminal = if terminal.is_empty() { app_config::terminal_name() } else { terminal };
    let name = format!("{EVENT_PREFIX}{}_{}.jsonl", at.format("%Y-%m-%d"), safe_name(&terminal));
    put(name, item.clone());
    item
}

/// 残しておく出来事(起動・終了・出力先の変更・リネームの結果 など)
pub fn note(message: &str, kind: &str, extra: Fields) -> Value {
    let mut base = Fields::new();
    base.insert("terminal".into(), app_config::terminal_name().into());
    base.insert("version".into(), app_config::VERSION.into());
    for (k, v) in events::context() {
        base.insert(k, v);
    }
    for (k, v) in extra {
        base.insert(k, v);
    }
    base.insert("message".into(), message.into());
    record(events::make(kind, Local::now().naive_local(), "", base))
}

/// なぜなぜを残す。上書きせず足していく(読むときは新しいものが勝つ)
pub fn save_analysis(event_id: &str, body: &Value) -> Value {
    let mut note = events::clean_analysis(body);
    if let Value::Object(m) = &mut note {
        m.insert("id".into(), event_id.into());
        m.insert("at".into(), Local::now().naive_local().format("%Y-%m-%dT%H:%M:%S").to_string().into());
        m.insert("terminal".into(), app_config::terminal_name().into());
    }
    put(format!("{NOTE_PREFIX}{}.jsonl", safe_name(&app_config::terminal_name())), note.clone());
    flush(Duration::from_secs(5));
    note
}

pub fn flush(timeout: Duration) -> bool {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        if PENDING.load(Ordering::SeqCst) == 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn append(name: &str, item: &Value, want: &Path, local: &Path) {
    let line = pyjson::dumps(item) + "\n";
    if !logging::same_dir(want, local) {
        let stuck = {
            let fb = FALLBACK.lock().unwrap_or_else(|e| e.into_inner());
            !fb.reason.is_empty() && fb.since.map(|t| t.elapsed().as_secs() < RETRY_SECONDS).unwrap_or(false)
        };
        if !stuck {
            match write_line(&want.join(name), &line) {
                Ok(()) => {
                    let mut fb = FALLBACK.lock().unwrap_or_else(|e| e.into_inner());
                    if !fb.reason.is_empty() {
                        *fb = Fallback { reason: String::new(), since: None, dir: String::new() };
                    }
                    return;
                }
                Err(e) => {
                    let mut fb = FALLBACK.lock().unwrap_or_else(|e| e.into_inner());
                    *fb = Fallback { reason: format!("{} に書けません({})", show(want), crate::rename::os_reason(&e)), since: Some(Instant::now()), dir: show(local) };
                }
            }
        }
    }
    let _ = write_line(&local.join(name), &line);
}

fn write_line(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(line.as_bytes())
}

/// 出力先を変えたとき。書けなかった印を消して、すぐ新しい先を試す
pub fn reset() {
    flush(Duration::from_secs(2));
    *FALLBACK.lock().unwrap_or_else(|e| e.into_inner()) = Fallback { reason: String::new(), since: None, dir: String::new() };
}

/// `keep_days` 日より前の**自分の端末のぶん**を消す。ほかの端末のファイルには触らない
pub fn purge(today: NaiveDate, keep_days: i64) -> usize {
    let limit = today - chrono::Duration::days(keep_days);
    let mine = format!("_{}.jsonl", safe_name(&app_config::terminal_name()));
    let mut removed = 0;
    for folder in read_dirs() {
        for path in glob(&folder, EVENT_PREFIX) {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !name.ends_with(&mine) {
                continue;
            }
            if let Some(day) = file_date(&name) {
                if day < limit && std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
        }
    }
    removed
}

// ------------------------------------------------------------------
// 読む
// ------------------------------------------------------------------
/// フォルダの中の `<頭>*.jsonl`(名前の順)
fn glob(folder: &Path, head: &str) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut out: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            n.starts_with(head) && n.ends_with(".jsonl") && p.is_file()
        })
        .collect();
    out.sort();
    out
}

fn file_date(name: &str) -> Option<NaiveDate> {
    let rest = name.strip_prefix(EVENT_PREFIX)?;
    let (day, tail) = rest.split_at(rest.char_indices().nth(10).map(|(i, _)| i).unwrap_or(rest.len()));
    if !tail.starts_with('_') || day.len() != 10 {
        return None;
    }
    let ok = day.chars().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() });
    if !ok {
        return None;
    }
    NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()
}

pub fn files_between(start: NaiveDate, end: NaiveDate) -> Vec<PathBuf> {
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    for folder in read_dirs() {
        for path in glob(&folder, EVENT_PREFIX) {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let Some(day) = file_date(&name) else { continue };
            if day < start || day > end {
                continue;
            }
            let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if seen.insert(key) {
                out.push(path);
            }
        }
    }
    out
}

/// Python の str.splitlines() と同じ区切り
fn py_splitlines(text: &str) -> impl Iterator<Item = &str> {
    let mut parts: Vec<&str> = text.split(|c| matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}')).collect();
    if parts.last() == Some(&"") {
        parts.pop();
    }
    parts.into_iter()
}

fn read_lines(paths: &[PathBuf]) -> Vec<Value> {
    let mut out = Vec::new();
    for path in paths {
        let Ok(bytes) = std::fs::read(path) else { continue };
        // 前の版と同じ: UTF-8 で読めないファイルは読み飛ばさずに、予期しないエラーにする(台帳 8)
        let text = match String::from_utf8(bytes) {
            Ok(t) => t,
            Err(e) => panic!("'utf-8' codec can't decode {}: {e}", path.display()),
        };
        // 前の版は文字で読み(改行の \r\n・\r は \n に)、str.splitlines() で分けていた
        for line in py_splitlines(&text.replace("\r\n", "\n").replace('\r', "\n")) {
            let line = pyjson::strip(line);
            if line.is_empty() {
                continue;
            }
            if let Ok(item @ Value::Object(_)) = serde_json::from_str::<Value>(line) {
                out.push(item);
            }
        }
    }
    let skip = out.len().saturating_sub(READ_LIMIT);
    out.split_off(skip)
}

/// 期間の出来事ぜんぶ(全端末)。同じ番号は1件にする(逃げ先と二重のとき)
pub fn load(start: NaiveDate, end: NaiveDate) -> Vec<Value> {
    flush(Duration::from_secs(1));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in read_lines(&files_between(start, end)) {
        let key = events::s(&item, "id");
        if !key.is_empty() && !seen.insert(key) {
            continue;
        }
        out.push(item);
    }
    out
}

fn date_from_id(event_id: &str, today: NaiveDate) -> Option<NaiveDate> {
    let c: Vec<char> = event_id.chars().collect();
    if c.len() < 6 || !c[0].is_ascii_uppercase() || !c[1..5].iter().all(|x| x.is_ascii_digit()) || c[5] != '-' {
        return None;
    }
    let month: u32 = c[1..3].iter().collect::<String>().parse().ok()?;
    let day: u32 = c[3..5].iter().collect::<String>().parse().ok()?;
    let d = NaiveDate::from_ymd_opt(today.year(), month, day)?;
    if d <= today + chrono::Duration::days(1) {
        Some(d)
    } else {
        NaiveDate::from_ymd_opt(today.year() - 1, month, day)
    }
}

/// 番号の1件と、その日(と前後1日)の出来事(経過を作るため)
pub fn find(event_id: &str) -> (Option<Value>, Vec<Value>) {
    let today = Local::now().date_naive();
    let Some(day) = date_from_id(event_id, today) else { return (None, Vec::new()) };
    let records = load(day - chrono::Duration::days(1), day + chrono::Duration::days(1));
    let hit = records.iter().find(|r| r.get("id").and_then(Value::as_str) == Some(event_id)).cloned();
    (hit, records)
}

/// 書いてもらったなぜなぜ。番号ごとに新しいもの(全端末)
pub fn analyses() -> HashMap<String, Value> {
    flush(Duration::from_secs(1));
    let mut paths = Vec::new();
    for folder in read_dirs() {
        paths.extend(glob(&folder, NOTE_PREFIX));
    }
    let mut latest: HashMap<String, Value> = HashMap::new();
    for item in read_lines(&paths) {
        let key = events::s(&item, "id");
        if key.is_empty() {
            continue;
        }
        let newer = match latest.get(&key) {
            None => true,
            Some(old) => events::s(&item, "at") >= events::s(old, "at"),
        };
        if newer {
            latest.insert(key, item);
        }
    }
    latest
}

/// まだ対策済にしていないエラーの数(この `days` 日)
pub fn open_errors(days: i64, today: NaiveDate) -> usize {
    let records = load(today - chrono::Duration::days(days - 1), today);
    let notes = analyses();
    let kinds = events::scope_kinds("errors").unwrap();
    records
        .iter()
        .filter(|r| kinds.iter().any(|k| r.get("kind").and_then(Value::as_str) == Some(*k)))
        .filter(|r| notes.get(&events::s(r, "id")).and_then(|n| n.get("status")).and_then(Value::as_str) != Some(events::STATUS_DONE))
        .count()
}

pub fn terminals(records: &[Value]) -> Vec<String> {
    let mut set: Vec<String> = records
        .iter()
        .filter(|r| r.get("terminal").map(pyjson::truthy).unwrap_or(false))
        .map(|r| events::s(r, "terminal"))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    set.sort();
    set
}

/// Python の csv(QUOTE_MINIMAL)と同じ1欄
fn csv_field(v: &str) -> String {
    if v.contains(',') || v.contains('"') || v.contains('\r') || v.contains('\n') {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v.to_string()
    }
}

pub fn csv_text(records: &[Value], notes: &HashMap<String, Value>) -> String {
    let mut out = String::new();
    let line = |cells: &[String]| -> String {
        // Python の csv は1欄だけで空の行を "" と書く
        if cells.len() == 1 && cells[0].is_empty() {
            return "\"\"\r\n".into();
        }
        cells.iter().map(|c| csv_field(c)).collect::<Vec<_>>().join(",") + "\r\n"
    };
    out.push_str(&line(&events::csv_header()));
    for rec in records {
        out.push_str(&line(&events::csv_row(rec, notes.get(&events::s(rec, "id")))));
    }
    out
}

/// 一覧を CSV にして**ログの出力先の「書き出し」へ**置く(ダウンロードはしない)。Excel で開ける UTF-8(BOM つき)
pub fn export_csv(records: &[Value], notes: &HashMap<String, Value>, now: NaiveDateTime) -> std::io::Result<PathBuf> {
    let text = csv_text(records, notes);
    let name = format!("エラー一覧_{}.csv", now.format("%Y%m%d_%H%M%S"));
    for folder in [configured_dir(), default_dir()] {
        let path = folder.join(EXPORT_DIR).join(&name);
        let ok = path.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| {
            let mut bytes = vec![0xEF, 0xBB, 0xBF];
            bytes.extend_from_slice(text.as_bytes());
            std::fs::write(&path, bytes)
        });
        if ok.is_ok() {
            return Ok(path);
        }
    }
    Err(std::io::Error::other("CSV を書けるフォルダがありません"))
}

/// 試験・診断用: いま書き先として選ばれているフォルダ
pub fn fallback_dir() -> String {
    FALLBACK.lock().unwrap_or_else(|e| e.into_inner()).dir.clone()
}

