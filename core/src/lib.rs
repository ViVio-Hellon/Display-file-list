//! ファイル名一覧取得 ── 本体(Python 版 `app/` の置き換え。Python は使わない)
//!
//! 画面(HTML / CSS / JavaScript)は `web/` をそのまま埋め込み、API は Python 版と同じ道・同じ JSON を返す。

pub mod app_config;
pub mod compare_vba;
pub mod control;
pub mod event_store;
pub mod events;
pub mod file_list;
pub mod folder_input;
pub mod halfwidth;
pub mod instance;
pub mod launch;
pub mod legacy;
pub mod logging;
pub mod pyjson;
pub mod rename;
pub mod router;
pub mod settings;
pub mod vba;
pub mod web;
