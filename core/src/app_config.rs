//! アプリの名前・置き場所 ── 1か所だけ(Python 版 `app/core/config.py` と `config/app.json` と同じ決まり)
//!
//! 実行中に変わるもの(ログ・起動中の印・設定)は**利用者ごとのローカル領域**へ置く。
//!
//! ```text
//! %LOCALAPPDATA%\FileListTool\runtime   起動中の印(連携契約 v1 の state.json など)
//!                             \logs      起動・アプリのログ・出来事(出力先を決めていないとき)
//!                             \cache     設定(settings.json)
//! ```

use std::path::PathBuf;

pub const APP_ID: &str = "nlm.file-list-tool";
pub const DISPLAY_NAME: &str = "ファイル名一覧取得";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// ローカル領域のフォルダ名(%LOCALAPPDATA% の下)
pub const LOCAL_DIR_NAME: &str = "FileListTool";
/// ブラウザ版の待ち受け(127.0.0.1 だけ・ポート0)
pub const HOST: &str = "127.0.0.1";
/// 試験とローカル領域を差し替えたいときに使う(Python 版と同じ名前)
pub const ENV_LOCAL_DIR: &str = "FILELIST_TOOL_LOCAL_DIR";
/// 画面の心拍の間隔・途切れたら終わるまで・閉じた合図から終わるまで(config/app.json の monitoring)
pub const HEARTBEAT_SECONDS: u64 = 20;
/// 画面の合図が途切れたとき、閉じたとみなすまで(最後の合図が表のとき・裏のとき。連携契約 v1 §10)
pub const IDLE_EXIT_SECONDS: u64 = 180;
pub const HIDDEN_EXIT_SECONDS: u64 = 12 * 60 * 60;
pub const BYE_GRACE_SECONDS: u64 = 8;

/// 元の設定ファイル(版・アプリIDの出どころ)。exe に埋め込む
pub const APP_JSON: &str = include_str!("../../config/app.json");

fn env_text(name: &str) -> String {
    std::env::var(name).map(|v| v.trim().to_string()).unwrap_or_default()
}

/// `%LOCALAPPDATA%\FileListTool`(Windows 以外は `XDG_STATE_HOME` か `~/.local/state` の下。Python 版と同じ)
pub fn local_root() -> PathBuf {
    let over = std::env::var(ENV_LOCAL_DIR).unwrap_or_default();
    if !over.is_empty() {
        return PathBuf::from(over);
    }
    if cfg!(windows) {
        let base = env_text("LOCALAPPDATA");
        let base = if base.is_empty() {
            PathBuf::from(env_text("USERPROFILE")).join("AppData").join("Local")
        } else {
            PathBuf::from(base)
        };
        return base.join(LOCAL_DIR_NAME);
    }
    let state = std::env::var("XDG_STATE_HOME").unwrap_or_default();
    let base = if state.is_empty() { PathBuf::from(env_text("HOME")).join(".local").join("state") } else { PathBuf::from(state) };
    base.join(LOCAL_DIR_NAME)
}

/// ローカル領域の下のフォルダ。無ければ作る
pub fn local_dir(sub: &str) -> PathBuf {
    let path = local_root().join(sub);
    let _ = std::fs::create_dir_all(&path);
    path
}

/// この端末の名前(Python の `socket.gethostname()` と同じ取り方。ログのファイル名に入る)
pub fn terminal_name() -> String {
    let host = gethostname::gethostname().to_string_lossy().trim().to_string();
    if host.is_empty() { "この端末".into() } else { host }
}

/// exe のあるフォルダ(Start.vbs のある所)
pub fn app_root() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_json_agrees() {
        let v: serde_json::Value = serde_json::from_str(APP_JSON).unwrap();
        assert_eq!(v["app_id"], APP_ID);
        assert_eq!(v["display_name"], DISPLAY_NAME);
        assert_eq!(v["local_dir_name"], LOCAL_DIR_NAME);
        assert_eq!(v["monitoring"]["heartbeat_seconds"], HEARTBEAT_SECONDS);
        assert_eq!(v["monitoring"]["idle_exit_seconds"], IDLE_EXIT_SECONDS);
        assert_eq!(v["monitoring"]["hidden_exit_seconds"], HIDDEN_EXIT_SECONDS);
        assert_eq!(v["monitoring"]["bye_grace_seconds"], BYE_GRACE_SECONDS);
    }
}
