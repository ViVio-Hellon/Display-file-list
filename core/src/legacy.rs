//! 前の版(Python・VER2.0.0 まで)が**まだ動いている**かを見る・止める(Rust 移行台帳 6)
//!
//! 前の版は `runtime\instance.lock`(ブラウザ版: pid・ポート・トークン・起動時刻)と `runtime\desktop.json`
//! (デスクトップ版: Python の pid・窓の pid・起動時刻)を置いていた。番号は使い回されるので、
//! **番号と起動時刻の両方**で本人か確かめる(前の版の VER1.7.1 と同じ考え)。
//!
//! - 動いていれば、新しい exe は起動しない(同じ設定・ログを2つが触らないように)
//! - `--stop` は前の版のブラウザ版に、前の版の `/api/shutdown` で止まってもらう

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use crate::app_config;
use crate::control::process;

const TOLERANCE: f64 = 2.0;

#[derive(Debug, Clone)]
pub struct Old {
    /// "browser" / "desktop"
    pub mode: &'static str,
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub url: String,
}

fn runtime() -> PathBuf {
    app_config::local_root().join("runtime")
}

fn read(name: &str) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(runtime().join(name)).ok()?).ok()
}

fn num(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

/// 印を書いた本人がまだ動いているか(前の版の `lock_owner_status` と同じ判断)
fn owner_alive(pid: u32, proc_started: f64, written_at: f64) -> bool {
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    let Some(actual) = process::started_epoch(pid) else { return false };
    if proc_started > 0.0 {
        return (actual - proc_started).abs() <= TOLERANCE;
    }
    // 起動時刻の無い印: 書いた時刻より後に起動したプロセスは書いた本人ではない
    written_at <= 0.0 || actual <= written_at + TOLERANCE
}

/// 前の版が動いていれば、その様子
pub fn running() -> Option<Old> {
    if let Some(v) = read("instance.lock") {
        let pid = num(&v, "pid") as u32;
        let port = num(&v, "port") as u16;
        if v.get("app_id").and_then(Value::as_str).unwrap_or(app_config::APP_ID) == app_config::APP_ID
            && owner_alive(pid, num(&v, "proc_started"), num(&v, "started_at"))
        {
            return Some(Old {
                mode: "browser",
                pid,
                port,
                token: v.get("token").and_then(Value::as_str).unwrap_or("").to_string(),
                url: if port > 0 { format!("http://127.0.0.1:{port}/") } else { String::new() },
            });
        }
    }
    if let Some(v) = read("desktop.json") {
        let pid = num(&v, "pid") as u32;
        if owner_alive(pid, num(&v, "proc_started"), num(&v, "started_at")) {
            return Some(Old { mode: "desktop", pid, port: 0, token: String::new(), url: String::new() });
        }
    }
    None
}

/// 起動を断るときの文
pub fn message(old: &Old) -> String {
    match old.mode {
        "browser" => "前の版(Python)のファイル名一覧取得(ブラウザ版)が動いています。ブラウザの画面で「終了」を押すか、stop.bat で止めてから、もう一度開いてください。".into(),
        _ => "前の版(Python)のファイル名一覧取得(デスクトップ版)が動いています。その窓を閉じてから、もう一度開いてください。".into(),
    }
}

/// 前の版の `/api/shutdown` に頼む。(状態, 本文)
fn ask_shutdown(port: u16, token: &str, force: bool) -> Option<(u16, String)> {
    let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(3)).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(8)));
    let body = if force { "{\"force\": true}" } else { "{}" };
    let req = format!(
        "POST /api/shutdown HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Tool-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf).into_owned();
    let status: u16 = text.split_whitespace().nth(1)?.parse().ok()?;
    let body = text.split_once("\r\n\r\n").map(|x| x.1.to_string()).unwrap_or_default();
    Some((status, body))
}

/// 前の版を止める(連携契約 v1 の --stop と同じ戻り値: 0 / 3 / 1)
pub fn stop(old: &Old, force: bool) -> (String, i32) {
    let gone = |limit: u64| {
        for _ in 0..limit * 5 {
            if process::started(old.pid).is_none() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        false
    };
    if old.mode == "desktop" {
        if force && process::kill(old.pid) && gone(10) {
            return ("前の版(Python)のデスクトップ版を強制終了しました。".into(), 0);
        }
        return ("前の版(Python)のデスクトップ版が動いています。その窓を閉じてください(強制終了は stop.bat --force)。".into(), 1);
    }
    match ask_shutdown(old.port, &old.token, force) {
        Some((409, body)) => {
            let message = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| crate::control::BUSY_MESSAGE.to_string());
            (format!("前の版(Python)のブラウザ版: {message}"), 3)
        }
        Some((200, _)) if gone(20) => ("前の版(Python)のブラウザ版を終了しました。".into(), 0),
        _ if force && process::kill(old.pid) && gone(10) => ("前の版(Python)のブラウザ版が答えないので強制終了しました。".into(), 0),
        _ => ("前の版(Python)のブラウザ版が答えません。強制終了するときは stop.bat --force で止めてください。".into(), 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 番号の使い回し(前の版の tests/test_pid_reuse.py と同じ場合分け)
    #[test]
    fn pid_reuse_is_not_the_owner() {
        let mut child = if cfg!(windows) {
            std::process::Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap()
        } else {
            std::process::Command::new("sleep").arg("30").spawn().unwrap()
        };
        let pid = child.id();
        let started = process::started_epoch(pid).expect("起動時刻が読める");
        assert!(owner_alive(pid, started, started + 1.0), "番号と起動時刻が同じなら本人");
        assert!(!owner_alive(pid, started - 3600.0, started - 3600.0), "起動時刻が違えば別のプログラム");
        assert!(!owner_alive(pid, 0.0, started - 3600.0), "印がプロセスの起動より前に書かれていれば別のプログラム");
        assert!(owner_alive(pid, 0.0, started + 5.0), "起動時刻の無い古い印でも、起動の後に書かれていれば本人");
        assert!(!owner_alive(std::process::id(), 0.0, 0.0), "自分は前の版ではない");
        child.kill().unwrap();
        child.wait().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!owner_alive(pid, started, started), "終わったプロセスは本人ではない");
    }
}
