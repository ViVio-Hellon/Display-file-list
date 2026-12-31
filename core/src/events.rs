//! 出来事の記録の決まり ── **あとから「なぜ」を辿れる形に残す**(純粋な層。Python 版 `app/core/event_rules.py` と同じ)
//!
//! ファイルも時計も触らない(番号の乱数だけは使う)。記録の形・入力の要約・番号・経過の拾い方・
//! なぜなぜシートの組み立てだけを持つ。書く・読むのは `event_store`。

use std::cell::RefCell;

use chrono::{NaiveDate, NaiveDateTime, Timelike};
use serde_json::{json, Map, Value};

use crate::folder_input::py_split;
use crate::pyjson::{py_str, strip, take_chars, truthy};

pub type Fields = Map<String, Value>;

pub const KIND_ERROR: &str = "error";
pub const KIND_CLIENT: &str = "client";
pub const KIND_WARN: &str = "warn";
pub const KIND_REFUSED: &str = "refused";
pub const KIND_OP: &str = "op";
pub const KIND_INFO: &str = "info";

pub const KIND_LABELS: [(&str, &str); 6] = [
    (KIND_ERROR, "エラー"), (KIND_CLIENT, "画面のエラー"), (KIND_WARN, "警告"),
    (KIND_REFUSED, "断り"), (KIND_OP, "操作"), (KIND_INFO, "記録"),
];

/// 番号の末尾に使う文字。0/O・1/I/L・5/S・8/B のように見間違えるものを除く
pub const ALPHABET: &str = "234679ACDEFGHJKMNPQRTUVWXYZ";

pub const SCOPES: [(&str, &[&str]); 3] = [
    ("errors", &[KIND_ERROR, KIND_CLIENT]),
    ("problems", &[KIND_ERROR, KIND_CLIENT, KIND_WARN, KIND_REFUSED]),
    ("all", &[KIND_ERROR, KIND_CLIENT, KIND_WARN, KIND_REFUSED, KIND_OP, KIND_INFO]),
];
pub const SCOPE_LABELS: [(&str, &str); 3] = [("errors", "エラーだけ"), ("problems", "エラー・警告・断り"), ("all", "操作も全部")];
pub const DEFAULT_SCOPE: &str = "errors";

pub const STATUS_OPEN: &str = "open";
pub const STATUS_DOING: &str = "doing";
pub const STATUS_DONE: &str = "done";
pub const STATUS_LABELS: [(&str, &str); 3] = [(STATUS_OPEN, "未着手"), (STATUS_DOING, "対策中"), (STATUS_DONE, "対策済")];

pub const WHY_COUNT: usize = 5;
pub const NOTE_MAX: usize = 400;
const SECRET_WORDS: [&str; 6] = ["password", "passwd", "token", "secret", "合言葉", "パスワード"];
const INPUT_MAX_ITEMS: usize = 40;
const INPUT_MAX_LEN: usize = 200;
pub const MESSAGE_MAX: usize = 500;
pub const TRACE_MAX: usize = 8000;

pub fn kind_label(kind: &str) -> Option<&'static str> {
    KIND_LABELS.iter().find(|(k, _)| *k == kind).map(|(_, l)| *l)
}

pub fn status_label(status: &str) -> Option<&'static str> {
    STATUS_LABELS.iter().find(|(k, _)| *k == status).map(|(_, l)| *l)
}

pub fn scope_kinds(scope: &str) -> Option<&'static [&'static str]> {
    SCOPES.iter().find(|(k, _)| *k == scope).map(|(_, v)| *v)
}

fn prefix(kind: &str) -> char {
    match kind {
        KIND_ERROR => 'E',
        KIND_CLIENT => 'C',
        KIND_WARN => 'W',
        KIND_REFUSED => 'R',
        KIND_OP => 'O',
        KIND_INFO => 'I',
        _ => 'X',
    }
}

/// `E1016-0912-7KX`(種類・月日・時分・3文字)
pub fn new_id(kind: &str, now: NaiveDateTime) -> String {
    let letters: Vec<char> = ALPHABET.chars().collect();
    let mut b = [0u8; 3];
    let _ = getrandom::getrandom(&mut b);
    let tail: String = b.iter().map(|x| letters[*x as usize % letters.len()]).collect();
    format!("{}{}-{}-{}", prefix(kind), now.format("%m%d"), now.format("%H%M"), tail)
}

pub fn kind_of_status(status: u16) -> &'static str {
    if status >= 500 {
        KIND_ERROR
    } else if status >= 400 {
        KIND_REFUSED
    } else {
        KIND_OP
    }
}

// ------------------------------------------------------------------
// 入力の要約
// ------------------------------------------------------------------
pub fn is_secret(key: &str) -> bool {
    let low = key.to_lowercase();
    SECRET_WORDS.iter().any(|w| low.contains(w))
}

/// 送られた中身を「鍵の道: 値」の平たい形に。空欄は残さない。伏せる鍵は ***
pub fn summarize_input(data: &Value) -> Fields {
    let mut out = Fields::new();
    let mut overflow = 0usize;

    fn put(out: &mut Fields, overflow: &mut usize, path: &str, value: &str) {
        if out.len() >= INPUT_MAX_ITEMS {
            *overflow += 1;
            return;
        }
        let mut text = py_split(value).join(" ");
        if text.chars().count() > INPUT_MAX_LEN {
            text = take_chars(&text, INPUT_MAX_LEN) + "…";
        }
        out.insert(path.to_string(), Value::String(text));
    }

    fn walk(value: &Value, path: &str, depth: usize, out: &mut Fields, overflow: &mut usize) {
        if !path.is_empty() && is_secret(path.rsplit('.').next().unwrap_or("")) {
            let blank = matches!(value, Value::Null) || matches!(value, Value::String(s) if s.is_empty());
            if !blank {
                put(out, overflow, path, "***");
            }
            return;
        }
        match value {
            Value::Object(map) => {
                if depth >= 4 {
                    put(out, overflow, path, &format!("({}項目)", map.len()));
                    return;
                }
                for (k, inner) in map {
                    let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                    walk(inner, &p, depth + 1, out, overflow);
                }
            }
            Value::Array(items) => {
                if items.is_empty() {
                    return;
                }
                if depth >= 4 || items.len() > 12 {
                    put(out, overflow, path, &format!("({}件)", items.len()));
                    return;
                }
                for (i, inner) in items.iter().enumerate() {
                    walk(inner, &format!("{path}[{i}]"), depth + 1, out, overflow);
                }
            }
            Value::Null => {}
            Value::String(s) if strip(s).is_empty() => {}
            other => put(out, overflow, if path.is_empty() { "値" } else { path }, &py_str(other)),
        }
    }

    walk(data, "", 0, &mut out, &mut overflow);
    if overflow > 0 {
        out.insert("…".into(), Value::String(format!("ほか {overflow} 項目")));
    }
    out
}

pub fn clip(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit { text.to_string() } else { take_chars(text, limit) + "…" }
}

/// Python の `str(x or "")`
pub fn text_or_empty(v: Option<&Value>) -> String {
    match v {
        Some(x) if truthy(x) => py_str(x),
        _ => String::new(),
    }
}

// ------------------------------------------------------------------
// 操作の呼び名
// ------------------------------------------------------------------
const ACTION_LABELS: [(&str, &str, &str); 9] = [
    ("GET", "/", "画面を開いた"),
    ("GET", "/logs", "ログを開いた"),
    ("GET", "/api/filelist", "ファイル名取得"),
    ("POST", "/api/rename/preview", "ファイル名変換: 変わる名前を見る"),
    ("POST", "/api/rename/run", "ファイル名変換: この内容で直す"),
    ("POST", "/api/shutdown", "終了"),
    ("POST", "/api/log/settings", "ログの出力先を変える"),
    ("POST", "/api/log/client", "画面のエラーを知らせた"),
    ("POST", "/api/log/", "ログの操作"),
];
const EXACT: [&str; 2] = ["/", "/logs"];

pub fn label_of(method: &str, path: &str) -> String {
    let method = method.to_uppercase();
    let (mut best, mut label) = ("", "");
    for (m, head, text) in ACTION_LABELS {
        if m != method {
            continue;
        }
        let hit = if EXACT.contains(&head) { path == head } else { path.starts_with(head) };
        if hit && head.len() > best.len() {
            best = head;
            label = text;
        }
    }
    if label.is_empty() { format!("{method} {path}").trim().to_string() } else { label.to_string() }
}

// ------------------------------------------------------------------
// どの要求を残すか
// ------------------------------------------------------------------
const QUIET_PATHS: [&str; 6] = ["/api/health", "/api/alive", "/api/bye", "/api/state", "/api/log/client", "/favicon.ico"];

pub fn should_record(method: &str, path: &str, status: u16, quiet: bool) -> bool {
    let method = method.to_uppercase();
    if status >= 400 {
        return !(status == 404 && path == "/favicon.ico");
    }
    if path == "/api/log/settings" && method == "POST" {
        return true;
    }
    if path.starts_with("/static/") || path.starts_with("/api/log/") || QUIET_PATHS.contains(&path) || quiet {
        return false;
    }
    if method == "GET" && path.starts_with("/api/") {
        return path == "/api/filelist";
    }
    method == "GET" || method == "POST"
}

// ------------------------------------------------------------------
// 1件の形
// ------------------------------------------------------------------
/// 記録の欄。**この順でCSVにも出す**
pub const FIELDS: [&str; 21] = [
    "id", "at", "kind", "terminal", "screen", "action", "label", "status", "message", "cause", "where", "folder", "tab",
    "request", "ms", "logger", "version", "input", "crumbs", "trace", "count",
];

pub fn at_text(at: NaiveDateTime) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.3f").to_string()
}

/// 出来事1件。欄が欠けていても読めるよう、空で埋める
pub fn make(kind: &str, at: NaiveDateTime, id: &str, fields: Fields) -> Value {
    let mut record = Fields::new();
    for name in FIELDS {
        record.insert(name.into(), Value::String(String::new()));
    }
    record.insert("id".into(), Value::String(if id.is_empty() { new_id(kind, at) } else { id.to_string() }));
    record.insert("at".into(), Value::String(at_text(at)));
    record.insert("kind".into(), Value::String(kind.to_string()));
    for (name, value) in fields {
        if record.contains_key(&name) && !value.is_null() {
            record.insert(name, value);
        }
    }
    if !truthy(&record["label"]) && truthy(&record["action"]) {
        let action = py_str(&record["action"]);
        let (method, path) = action.split_once(' ').unwrap_or((&action, ""));
        record.insert("label".into(), Value::String(label_of(method, path)));
    }
    if !truthy(&record["folder"]) {
        if let Value::Object(input) = &record["input"] {
            let folder = input.get("folder").cloned().unwrap_or_else(|| Value::String(String::new()));
            record.insert("folder".into(), folder);
        }
    }
    let message = clip(&text_or_empty(record.get("message")), MESSAGE_MAX);
    record.insert("message".into(), Value::String(message));
    let trace = clip(&text_or_empty(record.get("trace")), TRACE_MAX);
    record.insert("trace".into(), Value::String(trace));
    Value::Object(record)
}

/// `datetime.fromisoformat`(このツールが書いた形と、日付だけの形)
pub fn parse_at(text: &str) -> Option<NaiveDateTime> {
    let t = text.trim();
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"] {
        if let Ok(v) = NaiveDateTime::parse_from_str(t, fmt) {
            return Some(v);
        }
    }
    NaiveDate::parse_from_str(t, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0))
}

fn get<'a>(rec: &'a Value, key: &str) -> Option<&'a Value> {
    rec.get(key)
}

/// `rec.get(key, "")` を文字に
pub fn s(rec: &Value, key: &str) -> String {
    get(rec, key).map(py_str).unwrap_or_default()
}

fn at_of(rec: &Value) -> Option<NaiveDateTime> {
    parse_at(&s(rec, "at"))
}

// ------------------------------------------------------------------
// 絞り込み・経過
// ------------------------------------------------------------------
pub fn select(records: &[Value], scope: &str, terminal: &str, text: &str, limit: usize) -> Vec<Value> {
    let kinds = scope_kinds(scope).unwrap_or_else(|| scope_kinds(DEFAULT_SCOPE).unwrap());
    let needle = strip(text).to_lowercase();
    let mut out: Vec<Value> = Vec::new();
    for rec in records {
        if !kinds.iter().any(|k| get(rec, "kind").and_then(Value::as_str) == Some(*k)) {
            continue;
        }
        if !terminal.is_empty() && get(rec, "terminal").and_then(Value::as_str) != Some(terminal) {
            continue;
        }
        if !needle.is_empty() {
            let hay: Vec<String> = ["id", "message", "cause", "label", "action", "folder", "screen", "where"].iter().map(|k| s(rec, k)).collect();
            if !hay.join(" ").to_lowercase().contains(&needle) {
                continue;
            }
        }
        out.push(rec.clone());
    }
    out.sort_by(|a, b| s(b, "at").cmp(&s(a, "at")));
    out.truncate(limit);
    out
}

/// それまでの経過。同じ端末の前30分(最大30件)と後5分(最大5件)。同じタブがあればタブで絞る
pub fn timeline(records: &[Value], target: &Value) -> Vec<Value> {
    let Some(at) = at_of(target) else { return vec![target.clone()] };
    let start = at - chrono::Duration::minutes(30);
    let end = at + chrono::Duration::minutes(5);
    let tab = text_or_empty(get(target, "tab"));
    let terminal = text_or_empty(get(target, "terminal"));
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for rec in records {
        if get(rec, "id") == get(target, "id") {
            continue;
        }
        if !terminal.is_empty() {
            let t = get(rec, "terminal");
            let ok = matches!(t, Some(Value::String(x)) if x.is_empty() || *x == terminal);
            if !ok {
                continue;
            }
        }
        if !tab.is_empty() {
            let rt = get(rec, "tab");
            if rt.map(truthy).unwrap_or(false) && rt.map(py_str) != Some(tab.clone()) {
                continue;
            }
        }
        let Some(when) = at_of(rec) else { continue };
        if when < start || when > end {
            continue;
        }
        if when <= at { before.push((when, rec.clone())) } else { after.push((when, rec.clone())) }
    }
    before.sort_by(|a, b| a.0.cmp(&b.0));
    after.sort_by(|a, b| a.0.cmp(&b.0));
    let skip = before.len().saturating_sub(30);
    let mut out: Vec<Value> = before.into_iter().skip(skip).map(|p| p.1).collect();
    out.push(target.clone());
    out.extend(after.into_iter().take(5).map(|p| p.1));
    out
}

// ------------------------------------------------------------------
// なぜなぜシート
// ------------------------------------------------------------------
pub fn clean_note(text: Option<&Value>) -> String {
    take_chars(strip(&text_or_empty(text)), NOTE_MAX)
}

pub fn clean_analysis(body: &Value) -> Value {
    let mut whys: Vec<Value> = match body.get("whys") {
        Some(Value::Array(a)) => a.iter().take(WHY_COUNT).map(|w| Value::String(clean_note(Some(w)))).collect(),
        Some(Value::String(s)) if !s.is_empty() => s.chars().take(WHY_COUNT).map(|c| Value::String(clean_note(Some(&Value::String(c.to_string()))))).collect(),
        _ => Vec::new(),
    };
    while whys.len() < WHY_COUNT {
        whys.push(Value::String(String::new()));
    }
    let status = match body.get("status").and_then(Value::as_str) {
        Some(st) if status_label(st).is_some() => st.to_string(),
        _ => STATUS_OPEN.to_string(),
    };
    json!({"whys": whys, "measure": clean_note(body.get("measure")), "status": status,
           "by": take_chars(&clean_note(body.get("by")), 40)})
}

/// 予期しないエラーで画面に出す決まり文句の目印
pub const GENERIC_MARK: &str = "エラー番号";

pub fn is_generic(message: &str) -> bool {
    message.contains(GENERIC_MARK)
}

pub fn headline(rec: &Value) -> String {
    let message = text_or_empty(get(rec, "message"));
    if is_generic(&message) && get(rec, "cause").map(truthy).unwrap_or(false) {
        return s(rec, "cause");
    }
    if !message.is_empty() { message } else { text_or_empty(get(rec, "cause")) }
}

fn label_or_action(rec: &Value) -> String {
    let label = text_or_empty(get(rec, "label"));
    if !label.is_empty() { label } else { s(rec, "action") }
}

/// 経過の1行。`09:12:01 ファイル名取得 → 断り: 指定のフォルダは存在しません。`
pub fn step_text(rec: &Value) -> String {
    let when = at_of(rec).map(|a| a.format("%H:%M:%S").to_string()).unwrap_or_default();
    let kind = s(rec, "kind");
    let kl = kind_label(&kind).map(str::to_string).unwrap_or_else(|| kind.clone());
    let mut what = {
        let l = text_or_empty(get(rec, "label"));
        if !l.is_empty() {
            l
        } else {
            let a = text_or_empty(get(rec, "action"));
            if !a.is_empty() { a } else { kind_label(&kind).unwrap_or("").to_string() }
        }
    };
    let mut tail = if kind == KIND_OP {
        String::new()
    } else if get(rec, "message").map(truthy).unwrap_or(false) || get(rec, "cause").map(truthy).unwrap_or(false) {
        format!(" → {}: {}", kl, clip(&headline(rec), 160))
    } else {
        format!(" → {kl}")
    };
    if (kind == KIND_WARN || kind == KIND_INFO) && !get(rec, "label").map(truthy).unwrap_or(false) {
        what = s(rec, "message");
        tail = format!(" ({kl})");
    }
    format!("{when} {what}{tail}").trim().to_string()
}

/// なぜ1の手がかり(書くのは人)
pub fn why_hint(rec: &Value) -> String {
    let mut parts = Vec::new();
    let label = label_or_action(rec);
    if !label.is_empty() {
        parts.push(format!("「{label}」の途中で"));
    }
    let message = text_or_empty(get(rec, "message"));
    if !message.is_empty() && !is_generic(&message) {
        parts.push(format!("「{}」と出た。", clip(&message, 80)));
    }
    if get(rec, "cause").map(truthy).unwrap_or(false) {
        parts.push(format!("直接には {}", clip(&s(rec, "cause"), 120)));
    }
    if get(rec, "where").map(truthy).unwrap_or(false) {
        parts.push(format!("(コードの {})", s(rec, "where")));
    }
    parts.join(" ")
}

fn pairs(items: Vec<(&str, Value)>) -> Value {
    Value::Array(items.into_iter().filter(|(_, v)| truthy(v)).map(|(k, v)| json!({"label": k, "value": py_str(&v)})).collect())
}

fn field(rec: &Value, key: &str) -> Value {
    get(rec, key).cloned().unwrap_or_else(|| Value::String(String::new()))
}

/// なぜなぜシート1枚。**記録から言えること**と**人が書くこと**を分けて持つ
pub fn sheet(target: &Value, steps: &[Value], analysis: Option<&Value>) -> Value {
    let at = at_of(target);
    let when = match at {
        Some(a) => Value::String(a.format("%Y/%m/%d %H:%M:%S").to_string()),
        None => field(target, "at"),
    };
    let kind = s(target, "kind");
    let label = {
        let l = get(target, "label");
        if l.map(truthy).unwrap_or(false) { l.cloned().unwrap() } else { field(target, "action") }
    };
    let facts = pairs(vec![
        ("番号", field(target, "id")),
        ("いつ", when),
        ("種類", kind_label(&kind).map(|x| Value::String(x.into())).unwrap_or_else(|| field(target, "kind"))),
        ("どの端末", field(target, "terminal")),
        ("どの画面", field(target, "screen")),
        ("何をした", label),
        ("何と出た", field(target, "message")),
    ]);
    let status = text_or_empty(get(target, "status"));
    let cause = pairs(vec![
        ("例外", field(target, "cause")),
        ("コードの場所", field(target, "where")),
        ("記録した所", field(target, "logger")),
        ("応答", Value::String(status)),
    ]);
    let state = pairs(vec![("フォルダ", field(target, "folder")), ("版", field(target, "version"))]);
    let empty = Value::Object(Fields::new());
    let note = analysis.unwrap_or(&empty);
    let whys = match note.get("whys") {
        Some(w) if truthy(w) => w.clone(),
        _ => json!(vec![""; WHY_COUNT]),
    };
    let note_status = note.get("status").map(py_str).unwrap_or_else(|| STATUS_OPEN.into());
    let target_id = get(target, "id");
    let steps_json: Vec<Value> = steps
        .iter()
        .map(|r| json!({"id": field(r, "id"), "text": step_text(r), "kind": field(r, "kind"), "is_target": get(r, "id") == target_id}))
        .collect();
    json!({
        "id": field(target, "id"),
        "facts": facts,
        "cause": cause,
        "state": state,
        "input": get(target, "input").filter(|v| truthy(v)).cloned().unwrap_or_else(|| Value::Object(Fields::new())),
        "crumbs": get(target, "crumbs").filter(|v| truthy(v)).cloned().unwrap_or_else(|| json!([])),
        "trace": field(target, "trace"),
        "steps": steps_json,
        "hint": why_hint(target),
        "analysis": {
            "whys": whys,
            "measure": note.get("measure").cloned().unwrap_or_else(|| json!("")),
            "status": note_status,
            "status_label": status_label(&note_status).unwrap_or(""),
            "by": note.get("by").cloned().unwrap_or_else(|| json!("")),
            "at": note.get("at").cloned().unwrap_or_else(|| json!("")),
            "terminal": note.get("terminal").cloned().unwrap_or_else(|| json!("")),
        },
    })
}

// ------------------------------------------------------------------
// CSV・一覧の1行
// ------------------------------------------------------------------
pub fn csv_header() -> Vec<String> {
    let mut h: Vec<String> = ["番号", "日時", "種類", "端末", "画面", "操作", "応答", "何と出た", "例外", "コードの場所", "フォルダ", "版", "送った中身"]
        .iter()
        .map(|x| x.to_string())
        .collect();
    for i in 1..=WHY_COUNT {
        h.push(format!("なぜ{i}"));
    }
    h.extend(["対策", "状態", "書いた人", "書いた日時"].iter().map(|x| x.to_string()));
    h
}

pub fn csv_row(rec: &Value, analysis: Option<&Value>) -> Vec<String> {
    let empty = Value::Object(Fields::new());
    let note = analysis.unwrap_or(&empty);
    let mut whys: Vec<String> = match note.get("whys") {
        Some(Value::Array(a)) => a.iter().map(py_str).collect(),
        _ => Vec::new(),
    };
    while whys.len() < WHY_COUNT {
        whys.push(String::new());
    }
    let at = match at_of(rec) {
        Some(a) => a.format("%Y/%m/%d %H:%M:%S").to_string(),
        None => s(rec, "at"),
    };
    let sent = match get(rec, "input") {
        Some(Value::Object(m)) => m.iter().map(|(k, v)| format!("{k}={}", py_str(v))).collect::<Vec<_>>().join("; "),
        _ => String::new(),
    };
    let kind = s(rec, "kind");
    let mut row = vec![
        s(rec, "id"), at, kind_label(&kind).map(str::to_string).unwrap_or(kind), s(rec, "terminal"), s(rec, "screen"),
        label_or_action(rec), text_or_empty(get(rec, "status")), s(rec, "message"), s(rec, "cause"), s(rec, "where"),
        s(rec, "folder"), s(rec, "version"), sent,
    ];
    row.extend(whys.into_iter().take(WHY_COUNT));
    let has_note = truthy(note);
    row.push(note.get("measure").map(py_str).unwrap_or_default());
    row.push(if has_note { note.get("status").and_then(Value::as_str).and_then(status_label).unwrap_or("").to_string() } else { String::new() });
    row.push(note.get("by").map(py_str).unwrap_or_default());
    row.push(note.get("at").map(py_str).unwrap_or_default());
    row
}

/// 一覧の1行。画面はこれを写すだけ
pub fn list_row(rec: &Value, analysis: Option<&Value>) -> Value {
    let at = match at_of(rec) {
        Some(a) => a.format("%m/%d %H:%M:%S").to_string(),
        None => s(rec, "at"),
    };
    let empty = Value::Object(Fields::new());
    let note = analysis.unwrap_or(&empty);
    let has_note = truthy(note);
    let kind = s(rec, "kind");
    let status = if has_note { note.get("status").map(py_str).unwrap_or_default() } else { String::new() };
    json!({
        "id": field(rec, "id"),
        "at": at,
        "kind": field(rec, "kind"),
        "kind_label": kind_label(&kind).unwrap_or(""),
        "terminal": field(rec, "terminal"),
        "screen": field(rec, "screen"),
        "label": label_or_action(rec),
        "message": clip(&headline(rec), 160),
        "count": get(rec, "count").filter(|v| truthy(v)).cloned().unwrap_or_else(|| json!("")),
        "status": status,
        "status_label": if has_note { status_label(&status).unwrap_or("") } else { "" },
    })
}

// ------------------------------------------------------------------
// いまの要求の様子(どの画面・どのタブ・どの操作)。要求の外なら空
// ------------------------------------------------------------------
thread_local! {
    static CONTEXT: RefCell<Option<Fields>> = const { RefCell::new(None) };
}

pub fn set_context(ctx: Option<Fields>) {
    CONTEXT.with(|c| *c.borrow_mut() = ctx);
}

pub fn context() -> Fields {
    CONTEXT.with(|c| c.borrow().clone().unwrap_or_default())
}

/// 秒の端数を落とした今
pub fn now_seconds(now: NaiveDateTime) -> NaiveDateTime {
    now.with_nanosecond(0).unwrap_or(now)
}
