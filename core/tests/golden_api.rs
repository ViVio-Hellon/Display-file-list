//! いまの Python(VER2.0.0)の答え(`tests/golden/python_answers.json` の api)と比べる。
//!
//! 同じフォルダの木を作り、Python に送ったのと同じ要求を同じ順で Rust の振り分けに送り、応答の本文・
//! そのあとのディスク・設定・出来事の中身を比べる。変わる値(時刻・番号・作業フォルダ・pid・版)は
//! 比べる前に印に置き換える。フォルダを読む順は OS が決めるので、一覧の行・計画の件・出来事は並べ直して比べる
//! (並べ替えの決まりそのものは golden_pure で比べる)。

use std::path::{Path, PathBuf};

use flt_core::router::{self, Transport};
use flt_core::{control, event_store};
use regex::Regex;
use serde_json::{json, Map, Value};

/// 一時フォルダの本当の場所。Windows は `\\?\` の付かない形のまま使う(利用者が打つパスと同じ形)
fn real(p: &Path) -> PathBuf {
    if cfg!(windows) { p.to_path_buf() } else { p.canonicalize().unwrap() }
}

fn golden() -> Value {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/golden/python_answers.json")).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["api"].clone()
}

struct Roots {
    work: String,
    local: String,
    tmp: String,
    /// 端末の名前(見本を作った機械と、試験を流す機械で違う)
    term: String,
}

/// フォルダの更新日時を変えるために開く(Windows はフォルダを開くのに FILE_FLAG_BACKUP_SEMANTICS が要る)
fn open_dir(path: &Path) -> std::fs::File {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().write(true).custom_flags(0x0200_0000).open(path).unwrap()
    }
    #[cfg(not(windows))]
    {
        std::fs::File::open(path).unwrap()
    }
}

fn build_tree(base: &Path, tree: &Map<String, Value>, mtime: f64) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(mtime);
    for (key, files) in tree {
        let folder = base.join(key.trim_end_matches('/'));
        std::fs::create_dir_all(&folder).unwrap();
        for name in files.as_array().unwrap() {
            let p = folder.join(name.as_str().unwrap());
            std::fs::write(&p, "x").unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
        }
    }
    for key in tree.keys() {
        let folder = base.join(key.trim_end_matches('/'));
        open_dir(&folder).set_modified(t).unwrap();
    }
}

/// 比べる前の置き換え(文字)
fn norm_text(s: &str, roots: &Roots, version: &str) -> String {
    let mut t = s.replace(&roots.work, "<WORK>").replace(&roots.local, "<LOCAL>").replace(&roots.tmp, "<TMP>");
    // 見本は Linux の Python で作った(区切りは /)。Windows は区切りが \\ なので、両方を / にそろえて比べる
    if cfg!(windows) {
        t = t.replace('\\', "/");
    }
    // 端末の名前: 欄そのもの・CSV の欄・ファイル名の中
    if !roots.term.is_empty() {
        let safe = event_store::safe_name(&roots.term);
        if t == roots.term {
            t = "<TERM>".into();
        }
        for (from, to) in [(format!(",{},", roots.term), ",<TERM>,"), (format!("_{safe}."), "_<TERM>.")] {
            t = t.replace(&from, to);
        }
    }
    // OS が返す理由の文(Linux と Windows で違う)
    if cfg!(windows) {
        static OS: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
        let re = OS.get_or_init(|| Regex::new(r"このフォルダに書けません\([^)]*\)").unwrap());
        t = re.replace_all(&t, "このフォルダに書けません(<OS>)").into_owned();
    }
    let rules: [(&str, &str); 8] = [
        (r"plan_id=[0-9a-f]{16}", "plan_id=<PLAN>"),
        (r"[EWRCOIX]\d{4}-\d{4}-[0-9A-Z]{3}", "<ID>"),
        (r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?", "<ISO>"),
        (r"\d{4}/\d{2}/\d{2} \d{2}:\d{2}:\d{2}", "<DT>"),
        (r"\d{2}/\d{2} \d{2}:\d{2}:\d{2}", "<DT2>"),
        (r"\d{8}_\d{6}", "<STAMP>"),
        (r"\d{4}-\d{2}-\d{2}", "<DATE>"),
        (r"\b\d{2}:\d{2}:\d{2}\b", "<T>"),
    ];
    static COMPILED: std::sync::OnceLock<Vec<(Regex, &'static str)>> = std::sync::OnceLock::new();
    let compiled = COMPILED.get_or_init(|| rules.iter().map(|(re, to)| (Regex::new(re).unwrap(), *to)).collect());
    for (re, to) in compiled {
        t = re.replace_all(&t, *to).into_owned();
    }
    if !version.is_empty() {
        t = t.replace(version, "<VER>");
    }
    t
}

/// 比べる前の置き換え(JSON)。並びが OS の読む順で決まるものは並べ直す
fn norm(v: &Value, roots: &Roots, version: &str) -> Value {
    match v {
        Value::String(s) => Value::String(norm_text(s, roots, version)),
        Value::Array(items) => {
            let mut out: Vec<Value> = items.iter().map(|x| norm(x, roots, version)).collect();
            let sortable = out.iter().all(|x| x.get("file_name").is_some() || x.get("old").is_some() || x.get("id").is_some() || x.get("text").is_some());
            if sortable && !out.is_empty() {
                out.sort_by_key(|x| x.to_string());
            }
            Value::Array(out)
        }
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, val) in map {
                let x = match k.as_str() {
                    "pid" | "started_at" | "ms" | "request" | "plan_id" | "stage" => json!("<VOLATILE>"),
                    "version" => json!("<VER>"),
                    _ => norm(val, roots, version),
                };
                out.insert(k.clone(), x);
            }
            Value::Object(out)
        }
        Value::Number(n) => Value::Number(n.clone()),
        other => other.clone(),
    }
}

fn markers(text: &str) -> Vec<&'static str> {
    ["<!doctype html>", "content=\"TK\"", "{{", "ページがありません", "思わぬエラー", "起動しています"]
        .into_iter()
        .filter(|m| text.to_lowercase().contains(&m.to_lowercase()))
        .collect()
}

fn files_of(folder: &Path) -> Map<String, Value> {
    let mut out = Map::new();
    let mut stack = vec![folder.to_path_buf()];
    let mut found: Vec<PathBuf> = Vec::new();
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if matches!(p.extension().and_then(|x| x.to_str()), Some("jsonl") | Some("json")) {
                found.push(p);
            }
        }
    }
    found.sort();
    for p in found {
        let rel = p.strip_prefix(folder).unwrap().to_string_lossy().replace('\\', "/");
        let text = std::fs::read_to_string(&p).unwrap();
        let v = if rel.ends_with(".jsonl") {
            Value::Array(text.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect())
        } else {
            serde_json::from_str(&text).unwrap()
        };
        out.insert(rel, v);
    }
    out
}

#[test]
fn api_matches_python() {
    let g = golden();
    let py = Roots {
        work: g["roots"]["work"].as_str().unwrap().into(),
        local: g["roots"]["local"].as_str().unwrap().into(),
        tmp: g["roots"]["tmp"].as_str().unwrap().into(),
        term: g["terminal"].as_str().unwrap().into(),
    };
    let tmp = tempfile::tempdir().unwrap();
    let tmp_path = real(tmp.path());
    let (base, local) = (tmp_path.join("work"), tmp_path.join("local"));
    build_tree(&base, g["tree"].as_object().unwrap(), g["mtime"].as_f64().unwrap());
    std::env::set_var("FILELIST_TOOL_LOCAL_DIR", &local);
    let me = Roots {
        work: base.display().to_string(),
        local: local.display().to_string(),
        tmp: tmp_path.display().to_string(),
        term: flt_core::app_config::terminal_name(),
    };
    router::init("TK", Transport::Http(8753));
    flt_core::launch::startup("試験", false);

    let swap = |s: &str| s.replace(&py.work, &me.work).replace(&py.local, &me.local).replace(&py.tmp, &me.tmp);
    let mut plan_ids: Vec<String> = Vec::new();
    let mut refused_id = String::new();
    let mut busy: Option<control::BusyGuard> = None;
    let mut failures = Vec::new();

    for step in g["steps"].as_array().unwrap() {
        let name = step["name"].as_str().unwrap();
        // Python の試験と同じ割り込み
        match name {
            "run_changed" => std::fs::rename(base.join("直す/Ｃ.txt"), base.join("直す/Ｃ２.txt")).unwrap(),
            "shutdown_busy" => busy = Some(control::begin_busy("全角→半角リネーム")),
            "log_settings_get" => busy = None,
            "log_settings_unwritable" => std::fs::write(tmp_path.join("blocker"), "x").unwrap(),
            _ => {}
        }
        let mut target = swap(step["target"].as_str().unwrap());
        if name.starts_with("log_event") && name != "log_events_all" && name != "log_event_missing" && target.contains("id=") {
            target = format!("/api/log/event?id={refused_id}");
        }
        let mut body = step["body"].clone();
        if let Some(obj) = body.as_object_mut() {
            for v in obj.values_mut() {
                if let Value::String(s) = v {
                    *s = swap(s);
                }
            }
            if obj.contains_key("plan_id") && !obj["plan_id"].as_str().unwrap_or("").is_empty() {
                obj.insert("plan_id".into(), json!(plan_ids.last().cloned().unwrap_or_default()));
            }
            if name == "log_analysis" {
                obj.insert("id".into(), json!(refused_id));
            }
        }
        let raw = if body.is_null() { Vec::new() } else { flt_core::pyjson::dumps(&body).into_bytes() };
        let mut headers: Vec<(String, String)> = vec![("Host".into(), "127.0.0.1:8753".into()), ("X-Tab".into(), "tab1".into()), ("X-Screen".into(), "/".into())];
        if step["token"].as_bool().unwrap() {
            headers.push(("X-Tool-Token".into(), "TK".into()));
        }
        for (k, v) in step["headers"].as_object().unwrap() {
            headers.retain(|(hk, _)| !hk.eq_ignore_ascii_case(k));
            headers.push((k.clone(), v.as_str().unwrap().to_string()));
        }
        let t0 = std::time::Instant::now();
        let reply = router::handle(&router::Request { method: step["method"].as_str().unwrap(), target: &target, headers: &headers, body: &raw });
        let t1 = t0.elapsed();
        event_store::flush(std::time::Duration::from_secs(3));
        if std::env::var("FLT_TIMING").is_ok() {
            eprintln!("{name}: 応答 {:?} / 書き終わり {:?}", t1, t0.elapsed());
        }

        let mut problems = Vec::new();
        if reply.status as u64 != step["status"].as_u64().unwrap() {
            problems.push(format!("状態 Rust {} / Python {}", reply.status, step["status"]));
        }
        if reply.content_type != step["content_type"].as_str().unwrap() {
            problems.push(format!("種類 Rust {} / Python {}", reply.content_type, step["content_type"]));
        }
        let want_headers = step["response_headers"].as_object().unwrap();
        for (k, v) in want_headers {
            let got = reply.headers.iter().find(|(hk, _)| hk.eq_ignore_ascii_case(k)).map(|(_, hv)| hv.as_str());
            if got != v.as_str() {
                problems.push(format!("見出し {k}: Rust {got:?} / Python {v}"));
            }
        }
        if let Some(want) = step.get("json") {
            let got: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
            if name.starts_with("preview") {
                plan_ids.push(got["plan_id"].as_str().unwrap_or("").to_string());
            }
            if name == "log_events_all" {
                refused_id = got["rows"].as_array().unwrap().iter().filter(|r| r["kind"] == "refused").map(|r| r["id"].as_str().unwrap().to_string()).next_back().unwrap_or_default();
            }
            let (a, b) = (norm(&got, &me, flt_core::app_config::VERSION), norm(want, &py, "2.0.0"));
            if a != b {
                problems.push(format!("本文\n    Rust:   {a}\n    Python: {b}"));
            }
        } else {
            let text = String::from_utf8_lossy(&reply.body);
            let got = markers(&text);
            let want: Vec<&str> = step["text_has"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
            if got != want {
                problems.push(format!("画面の中身 Rust {got:?} / Python {want:?}"));
            }
        }
        if !problems.is_empty() {
            failures.push(format!("[{name}] {}", problems.join("\n  ")));
        }
    }
    drop(busy);
    event_store::flush(std::time::Duration::from_secs(3));

    // ディスク・設定・出来事・CSV
    let mut disk: Vec<String> = std::fs::read_dir(base.join("直す")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    disk.sort();
    if json!(disk) != g["disk_after_run"] {
        failures.push(format!("[リネームのあとのディスク] Rust {disk:?} / Python {}", g["disk_after_run"]));
    }
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(local.join("cache/settings.json")).unwrap()).unwrap();
    if norm(&settings, &me, "") != norm(&g["settings"], &py, "") {
        failures.push(format!("[設定] Rust {settings} / Python {}", g["settings"]));
    }
    for (label, mine, theirs) in [("この端末の logs", files_of(&local.join("logs")), &g["local_files"]), ("共有の出力先", files_of(&tmp_path.join("shared_logs")), &g["shared_files"])] {
        // ファイル名(鍵)にも端末の名前が入るので、それぞれの機械の名前で置き換える(前は両方を Rust 側の名前で置き換えていた)
        let rekey = |v: Value, r: &Roots| -> Value { Value::Object(v.as_object().unwrap().iter().map(|(k, x)| (norm_text(k, r, ""), x.clone())).collect()) };
        let a = rekey(norm(&Value::Object(mine.clone()), &me, flt_core::app_config::VERSION), &me);
        let b = rekey(norm(theirs, &py, "2.0.0"), &py);
        let keys = |v: &Value| -> Vec<String> { v.as_object().unwrap().keys().cloned().collect() };
        if keys(&a) != keys(&b) {
            failures.push(format!("[{label} のファイル] Rust {:?} / Python {:?}", keys(&a), keys(&b)));
            continue;
        }
        for (k, va) in a.as_object().unwrap() {
            let vb = &b.as_object().unwrap()[k];
            if va != vb {
                let (la, lb) = (va.as_array().map(|x| x.len()).unwrap_or(0), vb.as_array().map(|x| x.len()).unwrap_or(0));
                let mut detail = format!("[{label} / {k}] Rust {la} 件 / Python {lb} 件");
                if let (Some(xa), Some(xb)) = (va.as_array(), vb.as_array()) {
                    for x in xa.iter().filter(|x| !xb.contains(x)).take(3) {
                        detail.push_str(&format!("\n    Rust だけ:   {x}"));
                    }
                    for x in xb.iter().filter(|x| !xa.contains(x)).take(3) {
                        detail.push_str(&format!("\n    Python だけ: {x}"));
                    }
                }
                failures.push(detail);
            }
        }
    }
    let csv_dir = local.join("logs/書き出し");
    let csv = std::fs::read_dir(&csv_dir).ok().and_then(|mut rd| rd.next()).and_then(|e| e.ok()).map(|e| std::fs::read(e.path()).unwrap()).unwrap_or_default();
    assert!(csv.starts_with(&[0xEF, 0xBB, 0xBF]), "CSV は BOM つき");
    let csv_text = String::from_utf8_lossy(&csv[3..]).into_owned();
    let lines = |t: &str, r: &Roots, v: &str| -> Vec<String> {
        let mut l: Vec<String> = norm_text(t, r, v).split("\r\n").map(str::to_string).collect();
        l[1..].sort();
        l
    };
    if lines(&csv_text, &me, flt_core::app_config::VERSION) != lines(g["csv_text"].as_str().unwrap(), &py, "2.0.0") {
        failures.push(format!("[CSV]\n    Rust:   {:?}\n    Python: {:?}", lines(&csv_text, &me, flt_core::app_config::VERSION), lines(g["csv_text"].as_str().unwrap(), &py, "2.0.0")));
    }
    assert!(failures.is_empty(), "Python と違うところ {} か所:\n{}", failures.len(), failures.join("\n"));
}
