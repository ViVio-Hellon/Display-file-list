//! 利用者ごとの覚え書き(Python 版 `app/repositories/settings_repository.py` と同じ場所・同じ形)
//!
//! 最後に使えたパス・一覧の選択(ファイル / フォルダ)・ログの出力先を `cache/settings.json` に置く。
//! 書くときは一時ファイルに書いてから置き換える(書きかけで落ちても壊れない)。知らない鍵は消さない。

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Map, Value};

use crate::{app_config, logging, pyjson};

pub const KEY_LIST_DIR: &str = "list_dir";
pub const KEY_RENAME_DIR: &str = "rename_dir";
pub const KEY_LOG_DIR: &str = "log_dir";
pub const KEY_LIST_TARGET: &str = "list_target";

static LOCK: Mutex<()> = Mutex::new(());

pub fn path() -> PathBuf {
    app_config::local_dir("cache").join("settings.json")
}

pub fn load() -> Map<String, Value> {
    let text = match std::fs::read_to_string(path()) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Map::new(),
        Err(e) => {
            logging::warning("app.settings", "覚え書きを読めませんでした(空で続けます): %s", &format!("覚え書きを読めませんでした(空で続けます): {e}"));
            return Map::new();
        }
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(m)) => m,
        Ok(_) => Map::new(),
        Err(e) => {
            logging::warning("app.settings", "覚え書きを読めませんでした(空で続けます): %s", &format!("覚え書きを読めませんでした(空で続けます): {e}"));
            Map::new()
        }
    }
}

pub fn get(key: &str) -> Option<Value> {
    load().get(key).cloned()
}

/// 書けなくても業務は止めない(覚えておけないだけ)
pub fn save(key: &str, value: Value) {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut data = load();
    if data.get(key) == Some(&value) {
        return;
    }
    data.insert(key.to_string(), value);
    let target = path();
    let tmp = target.with_file_name(format!("settings.{}.tmp", std::process::id()));
    let text = pyjson::dumps_indent(&Value::Object(data), 2);
    let result = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &target));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        logging::warning("app.settings", "覚え書きを保存できませんでした: %s", &format!("覚え書きを保存できませんでした: {e}"));
    }
}

fn text_of(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) if !pyjson::truthy(other) => String::new(),
        Some(other) => pyjson::py_str(other),
    }
}

/// `{"list_dir", "rename_dir", "list_target"}`
pub fn last_dirs() -> Value {
    let data = load();
    let target = match data.get(KEY_LIST_TARGET) {
        Some(Value::String(t)) if t == "files" || t == "folders" => t.clone(),
        _ => "files".into(),
    };
    serde_json::json!({"list_dir": text_of(data.get(KEY_LIST_DIR)), "rename_dir": text_of(data.get(KEY_RENAME_DIR)), "list_target": target})
}

/// ログの出力先。決めていなければ None(この端末の logs を使う)
pub fn log_dir() -> Option<PathBuf> {
    let text = text_of(get(KEY_LOG_DIR).as_ref());
    let text = pyjson::strip(&text);
    if text.is_empty() { None } else { Some(PathBuf::from(crate::folder_input::py_path_str(text))) }
}
