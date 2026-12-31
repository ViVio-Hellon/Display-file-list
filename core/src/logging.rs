//! 文字のログ(Python 版 `app/core/logging_setup.py` と同じ分け方・同じ行の形)
//!
//! ```text
//! launcher.log  起動の入口・同時起動の判断・停止            いつもこの端末の logs
//! server.log    待ち受け・断った要求                        ログの出力先(共有なら server_端末.log)
//! app.log       業務処理(一覧・リネーム・出力先の変更)      同上
//! ```
//!
//! 1行の形: `2026-10-16 09:12:01,234 INFO    [1234] app.rename: …`。1ファイル 1MB × 5 世代で回す。
//! server / app の WARNING 以上は、出来事(`出来事_….jsonl`)にも残す(同じ警告は1分に1度、間引いた数を添える)。

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use chrono::Local;

use crate::{app_config, event_store, events, settings};

const MAX_BYTES: u64 = 1_000_000;
const BACKUPS: usize = 5;
const REPEAT_SECONDS: u64 = 60;

#[derive(Clone, Copy, PartialEq, PartialOrd, Debug)]
pub enum Level {
    Info,
    Warning,
    Error,
}

impl Level {
    fn name(self) -> &'static str {
        match self {
            Level::Info => "INFO",
            Level::Warning => "WARNING",
            Level::Error => "ERROR",
        }
    }
}

struct State {
    /// server / app の書き先(None = まだ決めていない)
    dir: Option<PathBuf>,
    problem: String,
    console: bool,
    seen: BTreeMap<(String, String, u8), (Instant, u32)>,
}

static STATE: Mutex<State> = Mutex::new(State { dir: None, problem: String::new(), console: false, seen: BTreeMap::new() });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn local_dir() -> PathBuf {
    app_config::local_dir("logs")
}

/// コンソール(start.bat の窓)にも出す
pub fn set_console(on: bool) {
    state().console = on;
}

fn wanted_dir() -> PathBuf {
    settings::log_dir().unwrap_or_else(local_dir)
}

/// 書けるフォルダ。書けなければこの端末の logs(理由を覚えておく)
fn usable(wanted: &Path) -> (PathBuf, String) {
    let probe = wanted.join(".filelist_write_check");
    let ok = std::fs::create_dir_all(wanted).and_then(|_| std::fs::write(&probe, "")).and_then(|_| std::fs::remove_file(&probe));
    match ok {
        Ok(()) => (wanted.to_path_buf(), String::new()),
        Err(e) => (local_dir(), format!("{} に書けません({})", wanted.display(), crate::rename::os_reason(&e))),
    }
}

/// server.log / app.log の書き先を、いまのログの出力先へ移す
pub fn apply_log_dir() {
    let (folder, problem) = usable(&wanted_dir());
    let mut s = state();
    s.problem = problem;
    s.dir = Some(folder);
}

/// `{"dir", "problem"}`
pub fn status() -> (String, String) {
    let s = state();
    (s.dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default(), s.problem.clone())
}

fn file_for(channel: &str) -> PathBuf {
    if channel == "launcher" {
        return local_dir().join("launcher.log");
    }
    let dir = {
        let s = state();
        s.dir.clone()
    };
    let dir = match dir {
        Some(d) => d,
        None => {
            apply_log_dir();
            state().dir.clone().unwrap_or_else(local_dir)
        }
    };
    if same_dir(&dir, &local_dir()) {
        dir.join(format!("{channel}.log"))
    } else {
        dir.join(format!("{channel}_{}.log", event_store::safe_name(&app_config::terminal_name())))
    }
}

/// パスを同じものとして比べる(Windows は大文字小文字を区別しない)
pub fn same_dir(a: &Path, b: &Path) -> bool {
    let (x, y) = (crate::folder_input::py_path_str(&a.to_string_lossy()), crate::folder_input::py_path_str(&b.to_string_lossy()));
    if cfg!(windows) { x.to_lowercase() == y.to_lowercase() } else { x == y }
}

static WRITE: Mutex<()> = Mutex::new(());

fn append(path: &Path, line: &str) {
    let _g = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // RotatingFileHandler と同じ: 書くと上限を超えるなら先に回す
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() + line.len() as u64 >= MAX_BYTES && meta.len() > 0 {
            for i in (1..BACKUPS).rev() {
                let from = PathBuf::from(format!("{}.{i}", path.display()));
                let to = PathBuf::from(format!("{}.{}", path.display(), i + 1));
                if from.exists() {
                    let _ = std::fs::remove_file(&to);
                    let _ = std::fs::rename(&from, &to);
                }
            }
            let first = PathBuf::from(format!("{}.1", path.display()));
            let _ = std::fs::remove_file(&first);
            let _ = std::fs::rename(path, &first);
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// 1行書く。`name` は `launcher.*` / `server.*` / `app.*`
pub fn write(level: Level, name: &str, message: &str) {
    let channel = name.split('.').next().unwrap_or("app");
    let now = Local::now();
    let line = format!("{} {:<7} [{}] {}: {}\n", now.format("%Y-%m-%d %H:%M:%S,%3f"), level.name(), std::process::id(), name, message);
    append(&file_for(channel), &line);
    if state().console {
        let _ = std::io::stderr().write_all(line.as_bytes());
    }
}

pub fn info(name: &str, message: &str) {
    write(Level::Info, name, message);
}

/// 警告。server / app のものは出来事にも残す。`template` は間引きの単位(同じ形の文は1分に1度)
#[track_caller]
pub fn warning(name: &str, template: &str, message: &str) {
    let at = std::panic::Location::caller();
    write(Level::Warning, name, message);
    capture(Level::Warning, name, template, message, &format!("{}:{}", short(at.file()), at.line()), None);
}

#[track_caller]
pub fn error(name: &str, template: &str, message: &str) {
    let at = std::panic::Location::caller();
    write(Level::Error, name, message);
    capture(Level::Error, name, template, message, &format!("{}:{}", short(at.file()), at.line()), None);
}

/// 起動の記録(launcher.log)。出来事には残さない(起動できないときに読む別のもの)
pub fn launch(level: Level, message: &str) {
    write(level, "launcher.start", message);
}

fn short(file: &str) -> String {
    file.replace('\\', "/").trim_start_matches("../").to_string()
}

fn capture(level: Level, name: &str, template: &str, message: &str, where_: &str, event_id: Option<&str>) {
    if event_id.is_some() {
        return;
    }
    let channel = name.split('.').next().unwrap_or("");
    if channel != "server" && channel != "app" {
        return;
    }
    let skipped = {
        let mut s = state();
        let key = (name.to_string(), template.to_string(), level as u8);
        let now = Instant::now();
        if let Some(seen) = s.seen.get_mut(&key) {
            if now.duration_since(seen.0).as_secs() < REPEAT_SECONDS {
                seen.1 += 1;
                return;
            }
        }
        let skipped = s.seen.get(&key).map(|v| v.1).unwrap_or(0);
        s.seen.insert(key, (now, 0));
        if s.seen.len() > 500 {
            s.seen.clear();
        }
        skipped
    };
    let kind = if level >= Level::Error { events::KIND_ERROR } else { events::KIND_WARN };
    let mut fields = events::Fields::new();
    fields.insert("terminal".into(), app_config::terminal_name().into());
    fields.insert("version".into(), app_config::VERSION.into());
    fields.insert("logger".into(), name.into());
    for (k, v) in events::context() {
        fields.insert(k, v);
    }
    fields.insert("where".into(), format!("{where_} (rust)").into());
    if skipped > 0 {
        fields.insert("count".into(), format!("前の1分に同じものがほか {skipped} 件").into());
    }
    fields.insert("message".into(), message.into());
    event_store::record(events::make(kind, Local::now().naive_local(), "", fields));
}

/// 番号を付けて出来事に残したエラー(画面に番号を出したもの)。出来事へは二重に残さない
pub fn error_with_id(name: &str, message: &str) {
    write(Level::Error, name, message);
}

/// 出来事として番号を付けて残した警告(画面のエラー)。出来事へは二重に残さない
pub fn warning_noted(name: &str, message: &str) {
    write(Level::Warning, name, message);
}
