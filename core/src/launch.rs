//! 起動の準備(ブラウザ版・デスクトップ版で同じ。Python 版 `start_app.py` / `bridge.py` の準備と同じ順)
//!
//! 1. 文字のログを組む(launcher.log はこの端末、server / app はログの出力先)
//! 2. 180 日より古い、この端末の出来事を消す
//! 3. 起動したことを出来事に残す

use std::sync::Mutex;

use crate::logging::{self, Level};
use crate::{app_config, event_store, events};

static LAST_PANIC: Mutex<String> = Mutex::new(String::new());

/// 予期しないエラー(panic)の場所を覚える(出来事の「コードの場所」に入れる)
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(loc) = info.location() {
            *LAST_PANIC.lock().unwrap_or_else(|e| e.into_inner()) = format!("{}:{}", loc.file().replace('\\', "/"), loc.line());
        }
        if std::env::var("FILELIST_PANIC_QUIET").is_err() {
            default(info);
        }
    }));
}

pub fn last_panic_where() -> String {
    LAST_PANIC.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn startup(mode: &str, console: bool) {
    install_panic_hook();
    logging::set_console(console);
    logging::launch(Level::Info, &format!("起動: 版 {} / {} / 置き場所 {} / pid {}", app_config::VERSION, mode, app_config::app_root().display(), std::process::id()));
    logging::apply_log_dir();
    let removed = event_store::purge(chrono::Local::now().date_naive(), event_store::KEEP_DAYS);
    if removed > 0 {
        logging::info("app.logs", &format!("{} 日より古い出来事を {removed} 件消しました", event_store::KEEP_DAYS));
    }
}

/// 起動したことを出来事に残す(ログの面の経過に並ぶように)
pub fn note_started(text: &str) {
    let mut f = events::Fields::new();
    f.insert("label".into(), "起動".into());
    event_store::note(text, events::KIND_INFO, f);
}
