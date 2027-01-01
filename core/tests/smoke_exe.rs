//! 作った exe を本当に起動して確かめる(GitHub Actions の Windows と、開発機の Linux + Xvfb)。
//!
//! ```text
//! FLT_SMOKE_EXE=target/release/FileListTool.exe cargo test -p flt-core --test smoke_exe -- --nocapture
//! ```
//!
//! FLT_SMOKE_EXE が無いときは何もしない(ふだんの `cargo test` では exe を起こさない)。
//! exe を起こすときは、PATH から Python を外す(**Python の無い PC でも動く**ことを確かめる)。
//!
//! 1. --version・--check
//! 2. **前の版(Python)のデータを引き継ぐ**: 前の版が書いた設定・出来事・なぜなぜを置いてから起動し、画面の API で見える
//! 3. デスクトップ版が起動して画面(/)を開く。**ポートで待ち受けない**。--status は desktop・ready
//! 4. 2つ目の exe は窓を開かずに終わる。デスクトップ版が動いている間、ブラウザ版は止まる
//! 5. --stop でデスクトップ版が終わる。起動した直後(画面がまだ答えない間)でも、10秒ほどで止まる
//! 6. ブラウザ版(--browser --launcher-protocol 1): ready の url・/api/health・画面・一覧。2つ目は reused
//! 7. 処理中(LAUNCHER_CONTRACT_TEST_BUSY)は --stop が 3、--stop --force で止まる
//! 8. ブラウザ版は画面を閉じた合図(/api/bye)から少しで自分で終わる
//! 9. 前の版(Python)がまだ動いていれば、起動しない

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// 一時フォルダの本当の場所。Windows は `\\?\` の付かない形のまま使う(利用者が打つパスと同じ形)
fn real(p: &Path) -> PathBuf {
    if cfg!(windows) { p.to_path_buf() } else { p.canonicalize().unwrap() }
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn exe() -> Option<PathBuf> {
    let p = std::env::var("FLT_SMOKE_EXE").ok().filter(|s| !s.trim().is_empty())?;
    let p = PathBuf::from(p);
    let p = if p.is_absolute() { p } else { Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(p) };
    Some(if cfg!(windows) { p } else { p.canonicalize().unwrap_or(p) })
}

/// PATH から Python を外したもの
fn path_without_python() -> String {
    let sep = if cfg!(windows) { ';' } else { ':' };
    std::env::var("PATH")
        .unwrap_or_default()
        .split(sep)
        .filter(|p| !p.to_lowercase().contains("python"))
        .collect::<Vec<_>>()
        .join(&sep.to_string())
}

fn command(exe: &Path, root: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(exe);
    c.args(args)
        .current_dir(root)
        .env("FILELIST_TOOL_LOCAL_DIR", root.join("local"))
        .env("FILELIST_LOCK_DIR", root.join("lock"))
        .env("FILELIST_QUIET", "1")
        .env("PATH", path_without_python())
        .env_remove("LAUNCHER_CONTRACT_TEST_BUSY");
    c
}

/// 終わるまで待つ(長くかかれば失敗)
fn finish(mut c: Command, seconds: u64) -> (Option<i32>, String) {
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("exe を起こせません");
    let end = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            let mut out = String::new();
            let _ = child.stdout.take().unwrap().read_to_string(&mut out);
            let mut err = String::new();
            let _ = child.stderr.take().unwrap().read_to_string(&mut err);
            return (status.code(), out + &err);
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return (None, "終わりませんでした".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn wait_until(seconds: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    false
}

fn alive(pid: u32) -> bool {
    flt_core::control::process::started(pid).is_some()
}

/// pid が待ち受けているか(Windows は netstat、Linux は /proc)
fn listening(pid: u32) -> Vec<String> {
    if cfg!(windows) {
        let out = Command::new("netstat").args(["-ano", "-p", "TCP"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        return out
            .lines()
            .filter(|l| {
                let p: Vec<&str> = l.split_whitespace().collect();
                p.len() >= 5 && p[3] == "LISTENING" && p[4] == pid.to_string()
            })
            .map(str::to_string)
            .collect();
    }
    let mut inodes = Vec::new();
    for name in ["/proc/net/tcp", "/proc/net/tcp6"] {
        for row in std::fs::read_to_string(name).unwrap_or_default().lines().skip(1) {
            let c: Vec<&str> = row.split_whitespace().collect();
            if c.len() > 9 && c[3] == "0A" {
                inodes.push(format!("socket:[{}]", c[9]));
            }
        }
    }
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|fd| std::fs::read_link(fd.path()).ok())
        .map(|l| l.to_string_lossy().into_owned())
        .filter(|l| inodes.contains(l))
        .collect()
}

/// Linux: そのプロセスと子孫(WebView のプロセスも入る)
fn tree(pid: u32) -> Vec<u32> {
    let mut out = vec![pid];
    if cfg!(windows) {
        return out;
    }
    let table: Vec<(u32, u32)> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p: u32 = e.file_name().to_string_lossy().parse().ok()?;
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            let ppid: u32 = stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()?;
            Some((p, ppid))
        })
        .collect();
    let mut i = 0;
    while i < out.len() {
        let parent = out[i];
        out.extend(table.iter().filter(|(_, pp)| *pp == parent).map(|(p, _)| *p));
        i += 1;
    }
    out
}

fn http(url: &str, method: &str, path: &str, token: &str, body: &str) -> (u16, String) {
    let hostport = url.trim_start_matches("http://").split('/').next().unwrap().to_string();
    let mut s = std::net::TcpStream::connect(&hostport).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {hostport}\r\nX-Tool-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let status = text.split_whitespace().nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
    (status, text.split_once("\r\n\r\n").map(|x| x.1.to_string()).unwrap_or_default())
}

fn events_text(root: &Path) -> String {
    let dir = root.join("local").join("logs");
    std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().starts_with("出来事_"))
        .map(|f| std::fs::read_to_string(f.path()).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 前の版(Python)が書いた形のデータを置く(tests/golden/python_answers.json の形)
fn seed_previous_version(root: &Path, work: &Path) -> (String, String) {
    let local = root.join("local");
    std::fs::create_dir_all(local.join("cache")).unwrap();
    std::fs::create_dir_all(local.join("logs")).unwrap();
    let settings = json!({"list_dir": work.display().to_string(), "list_target": "folders", "rename_dir": work.display().to_string(), "log_dir": "", "前の版だけの鍵": "消さない"});
    std::fs::write(local.join("cache/settings.json"), flt_core::pyjson::dumps_indent(&settings, 2)).unwrap();
    let today = chrono::Local::now().naive_local();
    let terminal = flt_core::event_store::safe_name(&flt_core::app_config::terminal_name());
    let id = format!("R{}-0900-PYT", today.format("%m%d"));
    let record = json!({"id": id, "at": format!("{}T09:00:00.000", today.format("%Y-%m-%d")), "kind": "refused", "terminal": flt_core::app_config::terminal_name(),
        "screen": "/", "action": "GET /api/filelist", "label": "ファイル名取得", "status": 422, "message": "指定のフォルダは存在しません。", "cause": "", "where": "",
        "folder": "C:\\前の版", "tab": "t", "request": "abcd1234", "ms": 3, "logger": "", "version": "2.0.0", "input": {"folder": "C:\\前の版"}, "crumbs": "", "trace": "", "count": ""});
    let file = local.join("logs").join(format!("出来事_{}_{terminal}.jsonl", today.format("%Y-%m-%d")));
    std::fs::write(&file, flt_core::pyjson::dumps(&record) + "\n").unwrap();
    let note = json!({"whys": ["前の版で書いた", "", "", "", ""], "measure": "m", "status": "doing", "by": "b", "id": id, "at": "2026-12-01T09:00:00", "terminal": flt_core::app_config::terminal_name()});
    std::fs::write(local.join("logs").join(format!("なぜなぜ_{terminal}.jsonl")), flt_core::pyjson::dumps(&note) + "\n").unwrap();
    (id, file.display().to_string())
}

fn read_ready(child: &mut Child) -> Value {
    let mut out = child.stdout.take().unwrap();
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    let end = Instant::now() + Duration::from_secs(60);
    while Instant::now() < end {
        match out.read(&mut b) {
            Ok(1) if b[0] == b'\n' => break,
            Ok(1) => line.push(b[0]),
            _ => break,
        }
    }
    // 残りは読み捨て続ける(パイプが詰まらないように)
    std::thread::spawn(move || {
        let mut sink = Vec::new();
        let _ = out.read_to_end(&mut sink);
    });
    serde_json::from_slice(&line).unwrap_or(Value::Null)
}

fn token_of(url: &str) -> String {
    let (_, page) = http(url, "GET", "/", "", "");
    page.split("name=\"tool-token\" content=\"").nth(1).and_then(|x| x.split('"').next()).unwrap_or("").to_string()
}

#[test]
fn exe_smoke() {
    let Some(exe) = exe() else {
        eprintln!("FLT_SMOKE_EXE が無いので exe の確かめは飛ばします");
        return;
    };
    assert!(exe.is_file(), "exe がありません: {}", exe.display());
    let tmp = tempfile::tempdir().unwrap();
    let root = real(tmp.path());
    std::fs::create_dir_all(root.join("lock")).unwrap();
    // 試験のこの側も同じ置き場所を見る(--status などの答えを読むため)
    std::env::set_var("FILELIST_TOOL_LOCAL_DIR", root.join("local"));
    std::env::set_var("FILELIST_LOCK_DIR", root.join("lock"));
    let work = root.join("現場").join("A班");
    std::fs::create_dir_all(work.join("3-1_写真")).unwrap();
    for n in ["6-1_梱包手順書.xlsx", "007-1_検査要領.pdf", "Ａ.txt"] {
        std::fs::write(work.join(n), "x").unwrap();
    }
    let (old_id, old_file) = seed_previous_version(&root, &work);
    let old_line = std::fs::read_to_string(&old_file).unwrap();
    let mut failures: Vec<String> = Vec::new();
    let mut fail = |cond: bool, text: String| {
        if !cond {
            println!("NG {text}");
            failures.push(text);
        } else {
            println!("OK {text}");
        }
    };

    // 1) 診断
    let (code, out) = finish(command(&exe, &root, &["--version"]), 60);
    fail(code == Some(0) && out.contains(flt_core::app_config::VERSION), format!("1) --version: {code:?} {}", out.trim()));
    let (code, out) = finish(command(&exe, &root, &["--check"]), 60);
    fail(code == Some(0) && out.contains("[OK] ローカル領域"), format!("1) --check: {code:?} {}", out.replace('\n', " / ")));

    // 3)〜5) デスクトップ版
    {
        let desk = Kill(command(&exe, &root, &[]).spawn().expect("exe を起こせません"));
        let pid = desk.0.id();
        fail(wait_until(120, || events_text(&root).contains("\"action\": \"GET /\"")), "3) デスクトップ版が画面(/)を開いた".into());
        let busy: Vec<String> = tree(pid).into_iter().flat_map(listening).collect();
        fail(busy.is_empty(), format!("3) デスクトップ版(と WebView)はポートで待ち受けない: {busy:?}"));
        let (code, out) = finish(command(&exe, &root, &["--status"]), 30);
        fail(code == Some(0) && out.contains("\"mode\":\"desktop\""), format!("3) --status: {code:?} {}", out.trim()));
        let (code, _) = finish(command(&exe, &root, &[]), 60);
        fail(code.is_some() && alive(pid), format!("4) 2つ目の exe は開かずに終わる(終了コード {code:?})・1つ目は動いている"));
        let (code, out) = finish(command(&exe, &root, &["--browser", "--no-browser"]), 60);
        fail(code.unwrap_or(0) != 0 && out.contains("デスクトップ版のファイル名一覧取得が動いています"), format!("4) デスクトップ版が動いている間のブラウザ版: {code:?} {}", out.trim()));
        let (code, out) = finish(command(&exe, &root, &["--stop"]), 60);
        fail(code == Some(0), format!("5) --stop: {code:?} {}", out.trim()));
        fail(wait_until(20, || !alive(pid)), "5) デスクトップ版が終わった".into());

        // 起動した直後に止める(画面の答えが無くても、処理中でないことはアプリ自身が知っている)
        let desk = Kill(command(&exe, &root, &[]).spawn().expect("exe を起こせません"));
        let pid = desk.0.id();
        let seen = wait_until(60, || finish(command(&exe, &root, &["--status"]), 30).0 != Some(1));
        let t = Instant::now();
        let (code, out) = finish(command(&exe, &root, &["--stop"]), 60);
        let sec = t.elapsed().as_secs_f32();
        fail(seen && code == Some(0) && sec < 15.0 && wait_until(5, || !alive(pid)), format!("5) 起動した直後の --stop: {code:?} {sec:.1}秒 {}", out.trim()));
    }

    // 6) 2) ブラウザ版(ランチャー管理下)
    {
        let mut child = command(&exe, &root, &["--browser", "--no-browser", "--launcher-protocol", "1"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let ready = read_ready(&mut child);
        let pid = child.id();
        let _k = Kill(child);
        let url = ready["url"].as_str().unwrap_or("").to_string();
        fail(ready["event"] == "ready" && ready["mode"] == "browser" && url.starts_with("http://127.0.0.1:") && url.ends_with('/'), format!("6) ready: {ready}"));
        if !url.is_empty() {
            let (_, health) = http(&url, "GET", "/api/health", "", "");
            let h: Value = serde_json::from_str(&health).unwrap_or(Value::Null);
            fail(h["app_id"] == "nlm.file-list-tool" && h["pid"] == pid && h["ready"] == true, format!("6) /api/health: {health}"));
            fail(!listening(pid).is_empty(), "6) ブラウザ版は待ち受けている".into());
            let token = token_of(&url);
            fail(token.len() >= 40, "6) 画面に合言葉が入っている".into());
            let (_, state) = http(&url, "GET", "/api/state", &token, "");
            let st: Value = serde_json::from_str(&state).unwrap_or(Value::Null);
            fail(st["list_dir"] == work.display().to_string() && st["list_target"] == "folders", format!("2) 前の版の設定を引き継ぐ: {state}"));
            let q = flt_core::pyjson::dumps(&json!(work.display().to_string()));
            let target = format!("/api/filelist?target=files&folder={}", percent(&q[1..q.len() - 1]));
            let (code, list) = http(&url, "GET", &target, &token, "");
            let l: Value = serde_json::from_str(&list).unwrap_or(Value::Null);
            let docs: Vec<&str> = l["rows"].as_array().map(|r| r.iter().filter_map(|x| x["doc_no"].as_str()).collect()).unwrap_or_default();
            fail(code == 200 && docs == ["6-1", "007-1", ""], format!("6) 一覧: {code} {docs:?}"));
            let (_, events) = http(&url, "GET", "/api/log/events?scope=all", &token, "");
            fail(events.contains(&old_id), "2) 前の版の出来事が一覧に出る".into());
            let (_, sheet) = http(&url, "GET", &format!("/api/log/event?id={old_id}"), &token, "");
            fail(sheet.contains("前の版で書いた"), "2) 前の版のなぜなぜが出る".into());
            let after = std::fs::read_to_string(&old_file).unwrap_or_default();
            fail(after.starts_with(&old_line) && after.len() > old_line.len(), "2) 前の版の出来事のファイルに続けて書く(前の行はそのまま)".into());
            let settings = std::fs::read_to_string(root.join("local/cache/settings.json")).unwrap_or_default();
            fail(settings.contains("前の版だけの鍵"), "2) 設定の知らない鍵を消さない".into());
            // 2つ目のブラウザ版(ランチャー管理下)は reused
            let (code, out) = finish(command(&exe, &root, &["--browser", "--no-browser", "--launcher-protocol", "1"]), 60);
            fail(code == Some(0) && out.contains("\"reused\":true") && out.contains(&url), format!("6) 2つ目: {code:?} {}", out.trim()));
            let (code, out) = finish(command(&exe, &root, &["--launcher-protocol", "1"]), 60);
            fail(code == Some(2) && out.contains("already_running_other_mode"), format!("6) ブラウザ版が動いている間のデスクトップ版: {code:?} {}", out.trim()));
            let (code, out) = finish(command(&exe, &root, &["--stop"]), 60);
            fail(code == Some(0), format!("6) --stop: {code:?} {}", out.trim()));
            fail(wait_until(20, || !alive(pid)), "6) ブラウザ版が終わった".into());
        }
    }

    // 7) 処理中は止めない
    {
        let mut c = command(&exe, &root, &["--browser", "--no-browser", "--launcher-protocol", "1"]);
        c.env("LAUNCHER_CONTRACT_TEST_BUSY", "1");
        let mut child = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let _ready = read_ready(&mut child);
        let pid = child.id();
        let _k = Kill(child);
        let (code, out) = finish(command(&exe, &root, &["--status"]), 30);
        fail(code == Some(0) && out.contains("\"state\":\"busy\""), format!("7) --status: {code:?} {}", out.trim()));
        let (code, out) = finish(command(&exe, &root, &["--stop"]), 60);
        fail(code == Some(3) && alive(pid), format!("7) 処理中の --stop は 3: {code:?} {}", out.trim()));
        let (code, out) = finish(command(&exe, &root, &["--stop", "--force"]), 60);
        fail(code == Some(0) && wait_until(20, || !alive(pid)), format!("7) --stop --force: {code:?} {}", out.trim()));
    }

    // 8) ブラウザ版は画面を閉じた合図から少しで終わる
    {
        let mut child = command(&exe, &root, &["--browser", "--no-browser", "--launcher-protocol", "1"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let ready = read_ready(&mut child);
        let pid = child.id();
        let _k = Kill(child);
        let url = ready["url"].as_str().unwrap_or("").to_string();
        if !url.is_empty() {
            http(&url, "POST", "/api/alive", "", "{}");
            std::thread::sleep(Duration::from_millis(500));
            http(&url, "POST", "/api/bye", "", "{}");
            fail(wait_until(30, || !alive(pid)), "8) 閉じた合図から 8 秒ほどで終わった".into());
        }
    }

    // 9) 前の版(Python)がまだ動いていれば起動しない
    {
        let sleeper = if cfg!(windows) {
            Command::new("ping").args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap()
        } else {
            Command::new("sleep").arg("60").spawn().unwrap()
        };
        let sp = Kill(sleeper);
        let started = flt_core::control::process::started_epoch(sp.0.id()).unwrap_or(0.0);
        let lock = json!({"app_id": "nlm.file-list-tool", "pid": sp.0.id(), "port": 1, "started_at": started + 1.0, "proc_started": started, "token": "x"});
        std::fs::write(root.join("local/runtime/instance.lock"), lock.to_string()).unwrap();
        let (code, out) = finish(command(&exe, &root, &["--browser", "--no-browser", "--launcher-protocol", "1"]), 60);
        fail(code == Some(2) && out.contains("前の版(Python)"), format!("9) 前の版が動いているとブラウザ版は起動しない: {code:?} {}", out.trim()));
        let (code, out) = finish(command(&exe, &root, &["--launcher-protocol", "1"]), 60);
        fail(code == Some(2) && out.contains("前の版(Python)"), format!("9) デスクトップ版も起動しない: {code:?} {}", out.trim()));
        drop(sp);
        std::thread::sleep(Duration::from_secs(1));
        let (code, out) = finish(command(&exe, &root, &["--status"]), 30);
        fail(code == Some(1), format!("9) 前の版が終われば「動いていません」: {code:?} {}", out.trim()));
        let _ = std::fs::remove_file(root.join("local/runtime/instance.lock"));
    }

    assert!(failures.is_empty(), "{failures:#?}");
}

fn percent(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_./".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}
