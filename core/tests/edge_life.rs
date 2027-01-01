//! 本物の Edge で、画面を裏に回す・戻す・閉じるとツールがどうなるかを確かめる(連携契約 v1 §10)。
//!
//! ```text
//! FLT_EDGE_LIFE_EXE=dist/FileListTool.exe cargo test -p flt-core --test edge_life -- --nocapture
//! ```
//!
//! FLT_EDGE_LIFE_EXE が無いときは何もしない。Linux では FLT_EDGE_BIN に Chromium を渡せば同じ試験を流せる。
//! 待つ長さはツールの値のまま。Edge にも、裏のタブを休ませない指定は足さない。
//!
//! 1. 裏に回してタブを休ませる(合図がまったく来ない)→ 5分たっても終わらず、戻すとそのまま使える
//! 2. 再読み込み・「戻る」では終わらない。2つ開いて1つだけ閉じても終わらない
//! 3. 最後の画面を × で閉じる → 決めた秒数で終わる
//! 4. 最小化したまま閉じる(裏の画面を閉じる)→ 同じ秒数で終わる

use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use flt_core::app_config::{BYE_GRACE_SECONDS, IDLE_EXIT_SECONDS};
use serde_json::{json, Value};
use tungstenite::{Message, WebSocket};

const REST_SECONDS: u64 = 300;

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_until(seconds: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

struct Tool {
    child: Kill,
    url: String,
}

impl Tool {
    fn start(exe: &Path, root: &Path) -> Tool {
        let mut child = Command::new(exe)
            .args(["--browser", "--no-browser", "--launcher-protocol", "1"])
            .current_dir(root)
            .env("FILELIST_TOOL_LOCAL_DIR", root.join("local"))
            .env("FILELIST_LOCK_DIR", root.join("lock"))
            .env("FILELIST_QUIET", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("exe を起こせません");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let ready: Value = serde_json::from_str(&line).unwrap_or_default();
        assert_eq!(ready["event"], "ready", "{line}");
        Tool { child: Kill(child), url: ready["url"].as_str().unwrap().into() }
    }

    fn lives(&mut self) -> bool {
        self.child.0.try_wait().unwrap().is_none()
    }

    fn stays(&mut self, seconds: u64) -> bool {
        !wait_until(seconds, || !self.lives())
    }

    /// 閉じてから終わるまでの秒が、決めた秒数どおりか
    fn ends_in_time(&mut self) {
        let t = Instant::now();
        let gone = wait_until(BYE_GRACE_SECONDS + 15, || !self.lives());
        let sec = t.elapsed().as_secs_f32();
        println!("   閉じてから終わるまで {sec:.1} 秒(決めた値 {BYE_GRACE_SECONDS})");
        assert!(gone, "閉じても終わらない");
        assert!(sec + 2.0 >= BYE_GRACE_SECONDS as f32, "早すぎる");
    }
}

/// Edge と、その DevTools の口
struct Edge {
    child: Kill,
    ws: WebSocket<TcpStream>,
    n: u64,
}

impl Edge {
    fn start(profile: &Path, url: &str) -> Edge {
        let bin = std::env::var("FLT_EDGE_BIN").map(PathBuf::from).unwrap_or_else(|_| {
            ["ProgramFiles(x86)", "ProgramFiles"]
                .iter()
                .filter_map(|v| std::env::var(v).ok())
                .map(|d| Path::new(&d).join("Microsoft/Edge/Application/msedge.exe"))
                .find(|p| p.is_file())
                .expect("Edge がありません")
        });
        let mut c = Command::new(bin);
        c.arg(format!("--user-data-dir={}", profile.display()))
            .args(["--remote-debugging-port=0", "--no-first-run", "--no-default-browser-check"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if cfg!(not(windows)) {
            c.arg("--no-sandbox");
        }
        let child = Kill(c.arg(url).spawn().unwrap());
        let file = profile.join("DevToolsActivePort");
        let mut port = Vec::new();
        assert!(
            wait_until(60, || {
                port = std::fs::read_to_string(&file).unwrap_or_default().lines().map(str::to_string).collect();
                port.len() >= 2
            }),
            "Edge の口が開かない"
        );
        let stream = TcpStream::connect(format!("127.0.0.1:{}", port[0])).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let (ws, _) = tungstenite::client(format!("ws://127.0.0.1:{}{}", port[0], port[1]), stream).unwrap();
        Edge { child, ws, n: 0 }
    }

    fn call(&mut self, session: Option<&str>, method: &str, params: Value) -> Value {
        self.n += 1;
        let mut m = json!({"id": self.n, "method": method, "params": params});
        if let Some(s) = session {
            m["sessionId"] = json!(s);
        }
        self.ws.send(Message::text(m.to_string())).unwrap();
        loop {
            let Message::Text(text) = self.ws.read().unwrap() else { continue };
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["id"] == self.n {
                assert!(v["error"].is_null(), "{method}: {}", v["error"]);
                return v["result"].clone();
            }
        }
    }

    /// url で始まる画面を見つけてつなぐ。(画面, つなぎ)
    fn attach(&mut self, url: &str, not: &str) -> (String, String) {
        let mut target = String::new();
        assert!(
            wait_until(60, || {
                let list = self.call(None, "Target.getTargets", json!({}));
                target = list["targetInfos"].as_array().unwrap().iter()
                    .filter(|t| t["type"] == "page" && t["targetId"] != not && t["url"].as_str().unwrap().starts_with(url))
                    .filter_map(|t| t["targetId"].as_str()).next().unwrap_or("").to_string();
                !target.is_empty()
            }),
            "画面が開かない: {url}"
        );
        let s = self.call(None, "Target.attachToTarget", json!({"targetId": target, "flatten": true}));
        (target, s["sessionId"].as_str().unwrap().into())
    }

    fn js(&mut self, session: &str, text: &str) -> Value {
        let r = self.call(Some(session), "Runtime.evaluate", json!({"expression": text, "awaitPromise": true, "returnByValue": true}));
        assert!(r["exceptionDetails"].is_null(), "{text}: {r}");
        r["result"]["value"].clone()
    }

    fn wait_js(&mut self, session: &str, text: &str) {
        assert!(wait_until(30, || self.js(session, text) == true), "{text}");
    }

    /// 窓の × と同じ(Windows は WM_CLOSE)
    fn close_window(&mut self, target: &str) {
        if cfg!(windows) {
            let out = Command::new("taskkill").args(["/pid", &self.child.0.id().to_string()]).output().unwrap();
            assert!(out.status.success(), "taskkill: {}", String::from_utf8_lossy(&out.stderr));
        } else {
            self.call(None, "Target.closeTarget", json!({"targetId": target}));
        }
    }
}

const READY: &str = "document.readyState === 'complete' && !document.hidden && document.getElementById('offline')?.hidden === true";

#[test]
fn background_return_and_close() {
    let Some(exe) = std::env::var("FLT_EDGE_LIFE_EXE").ok().filter(|s| !s.trim().is_empty()) else {
        eprintln!("FLT_EDGE_LIFE_EXE が無いので、本物の Edge の試験は飛ばします");
        return;
    };
    let exe = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(exe);
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("lock")).unwrap();

    // 1. 裏に回して休ませる → 戻す
    assert!(REST_SECONDS > IDLE_EXIT_SECONDS, "表の待ち時間より長く休ませないと、確かめにならない");
    let mut tool = Tool::start(&exe, root);
    let url = tool.url.clone();
    let mut edge = Edge::start(&root.join("edge1"), &url);
    let (page, s) = edge.attach(&url, "");
    edge.wait_js(&s, READY);
    edge.js(&s, "window.__ticks = 0; setInterval(() => window.__ticks++, 1000); document.getElementById('offline').dataset.seen = '1'; 1");
    let other = edge.call(None, "Target.createTarget", json!({"url": "about:blank"}))["targetId"].as_str().unwrap().to_string();
    edge.wait_js(&s, "document.hidden");
    edge.call(Some(&s), "Page.setWebLifecycleState", json!({"state": "frozen"}));
    println!("裏に回して休ませた。{REST_SECONDS} 秒待つ");
    assert!(tool.stays(REST_SECONDS), "裏で休んでいる間に終わった");
    edge.call(Some(&s), "Page.setWebLifecycleState", json!({"state": "active"}));
    edge.call(None, "Target.activateTarget", json!({"targetId": page}));
    edge.wait_js(&s, READY);
    let ticks = edge.js(&s, "window.__ticks").as_u64().unwrap();
    assert!(ticks < 60, "タブが休んでいなかった(試験の前提): {ticks}");
    let used = edge.js(&s, "fetch('/api/state', {headers: {'X-Tool-Token': document.querySelector('meta[name=tool-token]').content}}).then(r => r.status)");
    assert_eq!(used, 200);
    assert_eq!(edge.js(&s, "document.getElementById('offline').dataset.seen"), "1", "読み直さずに、そのまま使える");
    println!("OK 1. 休ませても終わらず、戻したら使える(休んでいた間の時計 {ticks} 回)");

    // 2. 再読み込み・「戻る」・2つのうち1つだけ閉じる
    let after_grace = BYE_GRACE_SECONDS + 7;
    edge.js(&s, "setTimeout(() => location.reload(), 0); 1");
    assert!(tool.stays(after_grace), "再読み込みで終わった");
    edge.js(&s, "setTimeout(() => { location.href = '/logs'; }, 0); 1");
    std::thread::sleep(Duration::from_secs(3));
    edge.js(&s, "setTimeout(() => history.back(), 0); 1");
    assert!(tool.stays(after_grace), "「戻る」で終わった");
    edge.wait_js(&s, READY);
    println!("OK 2. 再読み込み・「戻る」では終わらない");
    edge.call(None, "Target.createTarget", json!({"url": url}));
    let (second, s2) = edge.attach(&url, &page);
    edge.wait_js(&s2, READY);
    edge.call(None, "Target.closeTarget", json!({"targetId": second}));
    assert!(tool.stays(after_grace), "2つのうち1つを閉じただけで終わった");
    println!("OK 2. 2つのうち1つだけ閉じても終わらない");

    // 3. 最後の画面を × で閉じる
    edge.call(None, "Target.closeTarget", json!({"targetId": other}));
    edge.call(None, "Target.activateTarget", json!({"targetId": page}));
    edge.wait_js(&s, READY);
    edge.close_window(&page);
    tool.ends_in_time();
    println!("OK 3. 閉じたら決めた秒数で終わる");
    drop(edge);

    // 4. 最小化したまま閉じる
    let mut tool = Tool::start(&exe, root);
    let url = tool.url.clone();
    let mut edge = Edge::start(&root.join("edge2"), &url);
    let (page, s) = edge.attach(&url, "");
    edge.wait_js(&s, READY);
    if cfg!(windows) {
        let w = edge.call(None, "Browser.getWindowForTarget", json!({"targetId": page}))["windowId"].clone();
        edge.call(None, "Browser.setWindowBounds", json!({"windowId": w, "bounds": {"windowState": "minimized"}}));
    } else {
        edge.call(None, "Target.createTarget", json!({"url": "about:blank"})); // 窓の管理が無い Xvfb では最小化できない
    }
    edge.wait_js(&s, "document.hidden");
    edge.close_window(&page);
    tool.ends_in_time();
    println!("OK 4. 裏のまま閉じても決めた秒数で終わる");
}
