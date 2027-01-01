//! デスクトップ版(exe)を**窓の中で操作する**通し試験(前の版の `tools/desktop_e2e.py` を Rust にしたもの)
//!
//! ```text
//! FLT_E2E_EXE=target/debug/FileListTool xvfb-run -a cargo test -p flt-core --test e2e_window -- --nocapture   # Linux
//! FLT_E2E_EXE=target/release/FileListTool.exe FLT_E2E_NATIVE_DRIVER=<msedgedriver.exe> cargo test …          # Windows
//! ```
//!
//! 本物の exe を起動し、WebDriver(tauri-driver。Linux は WebKitWebDriver、Windows は msedgedriver = 現場と同じ WebView2)で
//! 窓を操作する。FLT_E2E_EXE が無いときは何もしない。
//!
//! 1. 一覧(ファイル / フォルダの選択)・一覧をコピー(コピーで入れる中身)・一覧を印刷(紙面ができる)
//! 2. 全角→半角(下見 → 実行で、ディスクの名前が本当に変わる)
//! 3. 上の帯の「ログ」で画面が移り、戻れる。CSS・JS は exe が返している
//! 4. 画面の「終了」で exe が終わる
//! 5. 窓の ×(Linux はウィンドウマネージャと同じ WM_DELETE_WINDOW、Windows は WM_CLOSE)で exe が終わる
//! 6. ブラウザ版が動いているときは、窓に理由が出る

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const WD_PORT: u16 = 4444;
const ELEMENT: &str = "element-6066-11e4-a52e-4f735466cecf";
#[cfg_attr(not(windows), allow(dead_code))]
const TITLE: &str = "ファイル名一覧取得";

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
    let p = std::env::var("FLT_E2E_EXE").ok().filter(|s| !s.trim().is_empty())?;
    let p = PathBuf::from(p);
    let p = if p.is_absolute() { p } else { Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(p) };
    Some(if cfg!(windows) { p } else { p.canonicalize().unwrap_or(p) })
}

/// WebDriver へ1件(ポートは試験の道具だけが使う)。tauri-driver が繋ぎ直しで落とした1件は送り直す
fn wd(method: &str, path: &str, body: Option<&Value>) -> Value {
    for attempt in 0..3 {
        let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", WD_PORT)) else {
            std::thread::sleep(Duration::from_millis(300));
            continue;
        };
        s.set_read_timeout(Some(Duration::from_secs(180))).unwrap();
        let data = body.map(|b| b.to_string()).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{WD_PORT}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
            data.len()
        );
        if s.write_all(req.as_bytes()).is_err() {
            continue;
        }
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        if out.is_empty() && attempt < 2 {
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        let text = String::from_utf8_lossy(&out).into_owned();
        let head_end = text.find("\r\n\r\n").map(|i| i + 4).unwrap_or(0);
        let head = &text[..head_end];
        let mut body = text[head_end..].to_string();
        if head.to_lowercase().contains("transfer-encoding: chunked") {
            body = dechunk(&body);
        }
        return serde_json::from_str::<Value>(&body).map(|v| v["value"].clone()).unwrap_or(Value::Null);
    }
    Value::Null
}

fn dechunk(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((size, after)) = rest.split_once("\r\n") {
        let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if n == 0 {
            break;
        }
        out.push_str(&after[..n.min(after.len())]);
        rest = after.get(n + 2..).unwrap_or("");
    }
    out
}

fn wait_for<T>(seconds: u64, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if Instant::now() > end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// 窓の試験の置き場所(始められないときの手がかりを読むため)
static DIAG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// 始められないときの手がかり: tauri-driver の出力と、exe の起動の記録
fn diagnostics() -> String {
    let Some(root) = DIAG.get() else { return String::new() };
    let mut out = String::new();
    for name in ["driver.out.txt", "driver.err.txt", "local/logs/launcher.log"] {
        let text = std::fs::read_to_string(root.join(name)).unwrap_or_else(|e| format!("(読めません: {e})"));
        let tail: String = text.chars().rev().take(3000).collect::<Vec<_>>().into_iter().rev().collect();
        out.push_str(&format!("---- {name}\n{tail}\n"));
    }
    out
}

struct Window {
    sid: String,
}

impl Window {
    fn open(exe: &Path) -> Window {
        let caps = json!({"capabilities": {"alwaysMatch": {"tauri:options": {"application": exe.display().to_string()}}}});
        let v = wd("POST", "/session", Some(&caps));
        let sid = v["sessionId"].as_str().unwrap_or_default().to_string();
        assert!(!sid.is_empty(), "窓の試験を始められません(WebDriver の答え): {v}\n{}", diagnostics());
        Window { sid }
    }
    fn s(&self, p: &str) -> String {
        format!("/session/{}{p}", self.sid)
    }
    fn find(&self, css: &str) -> String {
        wait_for(20, || {
            let v = wd("POST", &self.s("/element"), Some(&json!({"using": "css selector", "value": css})));
            v[ELEMENT].as_str().map(str::to_string)
        })
        .unwrap_or_else(|| panic!("見つかりません: {css}"))
    }
    fn click(&self, css: &str) {
        let el = self.find(css);
        wd("POST", &self.s(&format!("/element/{el}/click")), Some(&json!({})));
    }
    fn type_text(&self, css: &str, text: &str) {
        let el = self.find(css);
        wd("POST", &self.s(&format!("/element/{el}/clear")), Some(&json!({})));
        wd("POST", &self.s(&format!("/element/{el}/value")), Some(&json!({"text": text})));
    }
    fn text(&self, css: &str) -> String {
        let el = self.find(css);
        wd("GET", &self.s(&format!("/element/{el}/text")), None).as_str().unwrap_or("").to_string()
    }
    fn js(&self, script: &str) -> Value {
        wd("POST", &self.s("/execute/sync"), Some(&json!({"script": script, "args": []})))
    }
    fn js_async(&self, script: &str) -> Value {
        wd("POST", &self.s("/execute/async"), Some(&json!({"script": script, "args": []})))
    }
    fn wait_js(&self, script: &str, seconds: u64) -> Value {
        wait_for(seconds, || {
            let v = self.js(script);
            (!v.is_null() && v != json!(false) && v != json!("")).then_some(v)
        })
        .unwrap_or(Value::Null)
    }
    fn url(&self) -> String {
        wd("GET", &self.s("/url"), None).as_str().unwrap_or("").to_string()
    }
    fn close(&self) {
        wd("DELETE", &self.s(""), None);
    }
}

/// 窓の ×
#[cfg(windows)]
fn press_close(_pid: u32) -> usize {
    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(class: *const u16, name: *const u16) -> *mut std::ffi::c_void;
        fn PostMessageW(h: *mut std::ffi::c_void, msg: u32, w: usize, l: isize) -> i32;
    }
    let name: Vec<u16> = TITLE.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let h = FindWindowW(std::ptr::null(), name.as_ptr());
        if h.is_null() {
            return 0;
        }
        (PostMessageW(h, 0x0010, 0, 0) != 0) as usize // WM_CLOSE
    }
}

/// 窓の ×(ウィンドウマネージャが送るのと同じ ClientMessage(WM_DELETE_WINDOW)を Xlib で送る)
#[cfg(not(windows))]
fn press_close(pid: u32) -> usize {
    use std::ffi::{c_char, c_int, c_long, c_ulong, c_void, CString};
    #[repr(C)]
    struct ClientMessage {
        kind: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut c_void,
        window: c_ulong,
        message_type: c_ulong,
        format: c_int,
        l: [c_long; 5],
    }
    #[repr(C)]
    union XEvent {
        xclient: std::mem::ManuallyDrop<ClientMessage>,
        pad: [c_long; 24],
    }
    #[link(name = "X11")]
    extern "C" {
        fn XOpenDisplay(name: *const c_char) -> *mut c_void;
        fn XInternAtom(d: *mut c_void, name: *const c_char, only: c_int) -> c_ulong;
        fn XSendEvent(d: *mut c_void, w: c_ulong, prop: c_int, mask: c_long, ev: *mut XEvent) -> c_int;
        fn XFlush(d: *mut c_void) -> c_int;
        fn XCloseDisplay(d: *mut c_void) -> c_int;
    }
    let search = || -> Vec<c_ulong> {
        // 窓の名前(日本語)は _NET_WM_NAME にしか入らないので、exe の番号で探す
        let found = Command::new("xdotool").args(["search", "--pid", &pid.to_string()]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        found.split_whitespace().filter_map(|x| x.parse().ok()).collect()
    };
    let Some(ids) = wait_for(10, || Some(search()).filter(|v: &Vec<c_ulong>| !v.is_empty())) else { return 0 };
    let display = CString::new(std::env::var("DISPLAY").unwrap_or_default()).unwrap();
    unsafe {
        let d = XOpenDisplay(display.as_ptr());
        if d.is_null() {
            return 0;
        }
        let protocols = XInternAtom(d, c"WM_PROTOCOLS".as_ptr(), 0);
        let delete = XInternAtom(d, c"WM_DELETE_WINDOW".as_ptr(), 0);
        for id in &ids {
            let mut ev = XEvent { pad: [0; 24] };
            ev.xclient = std::mem::ManuallyDrop::new(ClientMessage { kind: 33, serial: 0, send_event: 0, display: d, window: *id, message_type: protocols, format: 32, l: [delete as c_long, 0, 0, 0, 0] });
            XSendEvent(d, *id, 0, 0, &mut ev);
        }
        XFlush(d);
        XCloseDisplay(d);
    }
    ids.len()
}

fn state_pid(local: &Path) -> Option<u32> {
    let v: Value = serde_json::from_slice(&std::fs::read(local.join("runtime/state.json")).ok()?).ok()?;
    v["pid"].as_u64().map(|p| p as u32)
}

fn alive(pid: u32) -> bool {
    flt_core::control::process::started(pid).is_some()
}

#[test]
fn window_e2e() {
    let Some(exe) = exe() else {
        eprintln!("FLT_E2E_EXE が無いので窓の試験は飛ばします");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = real(tmp.path());
    let local = root.join("local");
    let files = root.join("現場").join("A班");
    let fix = root.join("現場").join("直す");
    std::fs::create_dir_all(files.join("3-1_写真")).unwrap();
    std::fs::create_dir_all(files.join("99.生産管理課 土曜日出勤者")).unwrap();
    std::fs::create_dir_all(&fix).unwrap();
    for n in ["6-1_梱包手順書.xlsx", "007-1_検査要領.pdf", "12-1_手順書.v2.xlsx", "手順書一覧.docx"] {
        std::fs::write(files.join(n), "x").unwrap();
    }
    std::fs::write(fix.join("１２-３_ＡＢＣ.txt"), "x").unwrap();
    std::fs::create_dir_all(root.join("lock")).unwrap();
    std::env::set_var("FILELIST_TOOL_LOCAL_DIR", &local);
    std::env::set_var("FILELIST_LOCK_DIR", root.join("lock"));
    std::env::set_var("FILELIST_QUIET", "1");

    let mut args = vec!["--port".to_string(), WD_PORT.to_string()];
    if let Ok(native) = std::env::var("FLT_E2E_NATIVE_DRIVER") {
        args.push("--native-driver".into());
        args.push(native);
    } else if cfg!(not(windows)) {
        args.extend(["--native-driver".into(), "/usr/bin/WebKitWebDriver".into()]);
    }
    let _ = DIAG.set(root.clone());
    let (dout, derr) = (std::fs::File::create(root.join("driver.out.txt")).unwrap(), std::fs::File::create(root.join("driver.err.txt")).unwrap());
    let driver = Kill(Command::new("tauri-driver").args(&args).stdout(dout).stderr(derr).spawn().expect("tauri-driver を起こせません"));
    std::thread::sleep(Duration::from_secs(2));
    let mut failures = Vec::new();
    let mut check = |good: bool, what: String| {
        println!("{} {what}", if good { "OK" } else { "NG" });
        if !good {
            failures.push(what);
        }
    };

    // 1)〜4)
    let win = Window::open(&exe);
    check(win.wait_js("return !!document.getElementById('btn-list')", 60) == json!(true), "窓に業務画面が出る".into());
    let served = win.js_async(
        "const done = arguments[arguments.length - 1];\
         Promise.all(['/static/css/app.css', '/static/js/app.js'].map(u => fetch(u).then(r => r.status + ':' + r.headers.get('Content-Type'))))\
         .then(done, e => done(String(e)));",
    );
    check(served == json!(["200:text/css; charset=utf-8", "200:text/javascript; charset=utf-8"]), format!("CSS・JS は exe が返す: {served}"));
    win.type_text("#list-folder", &files.display().to_string());
    win.click("#btn-list");
    win.wait_js("return !document.getElementById('list-table').hidden", 20);
    let rows = win.js("return [...document.querySelectorAll('#list-body tr')].map(r => r.cells[1].textContent)");
    check(rows == json!(["6-1", "007-1", "12-1", ""]), format!("ファイルの一覧(VBA どおりの並び): {rows}"));
    // 本物のクリップボードには書かせず、コピーで入れる中身を画面の中で受け取る(仮想画面のクリップボードは試験の道具を不安定にする)
    win.js("window.__clip = {}; document.execCommand = function (cmd) { if (cmd !== 'copy') return false;\
            const ev = new Event('copy', {cancelable: true}); ev.clipboardData = {setData: (t, v) => { window.__clip[t] = v; }};\
            document.dispatchEvent(ev); return true; };");
    win.click("#btn-copy");
    let status = win.wait_js("return document.querySelector('#list-status.ok, #list-status.error') && document.getElementById('list-status').textContent", 20);
    let clip = win.js("return window.__clip");
    let plain = clip["text/plain"].as_str().unwrap_or("").to_string();
    check(
        status.as_str().unwrap_or("").contains("コピーしました") && plain.starts_with("文書番号\t名称\t更新日時\t拡張子\r\n6-1\t梱包手順書\t") && clip["text/html"].as_str().unwrap_or("").contains("mso-number-format"),
        format!("一覧をコピー(Excel 用の表とタブ区切り): {status}"),
    );
    win.js("window.__printed = 0; window.print = () => { window.__printed++; }");
    win.click("#btn-print");
    let sheet = win.js("return {h1: document.querySelector('#print-sheet h1')?.textContent, rows: document.querySelectorAll('#print-sheet tbody tr').length, printed: window.__printed}");
    check(sheet == json!({"h1": "A班 の一覧", "rows": 4, "printed": 1}), format!("一覧を印刷(紙面ができて印刷が呼ばれる): {sheet}"));
    win.click("input[value='folders']");
    check(win.text("#btn-list") == "フォルダ名取得", "選択ボタンでボタンの名前が変わる".into());
    win.click("#btn-list");
    win.wait_js("return document.getElementById('list-title').textContent.includes('フォルダ一覧')", 20);
    let rows = win.js("return [...document.querySelectorAll('#list-body tr')].map(r => r.cells[2].textContent)");
    check(rows == json!(["写真", "99.生産管理課 土曜日出勤者"]), format!("フォルダの一覧: {rows}"));
    win.click("#tab-rename");
    win.type_text("#rename-folder", &fix.display().to_string());
    win.click("#btn-preview");
    let preview = win.wait_js("return !document.getElementById('btn-run').disabled && document.getElementById('rename-body').textContent", 20);
    check(preview.as_str().unwrap_or("").contains("12-3_ABC.txt"), format!("下見で変わる名前を見せる(まだ変えない): {}", fix.join("１２-３_ＡＢＣ.txt").exists()));
    win.click("#btn-run");
    let done = wait_for(20, || fix.join("12-3_ABC.txt").exists().then_some(()));
    check(done.is_some() && !fix.join("１２-３_ＡＢＣ.txt").exists(), "全角→半角(実行で名前が変わる)".into());
    win.click("#link-logs");
    check(wait_for(20, || win.url().split('?').next().unwrap_or("").ends_with("/logs").then_some(())).is_some(), format!("「ログ」の画面へ移る: {}", win.url()));
    wd("POST", &win.s("/back"), Some(&json!({})));
    check(win.wait_js("return !!document.getElementById('btn-list')", 20) == json!(true), "戻れる".into());
    let pid = state_pid(&local).unwrap_or(0);
    win.js("window.confirm = () => true");
    win.click("#btn-exit");
    check(wait_for(20, || (!alive(pid)).then_some(())).is_some(), "画面の「終了」で exe が終わる".into());
    win.close();

    // 5) 窓の ×
    let win = Window::open(&exe);
    win.wait_js("return !!document.getElementById('btn-list')", 60);
    let pid = state_pid(&local).unwrap_or(0);
    let sent = press_close(pid);
    check(sent > 0 && wait_for(20, || (!alive(pid)).then_some(())).is_some(), format!("窓の × で exe が終わる(送った窓 {sent})"));
    win.close();

    // 6) ブラウザ版が動いているとき
    let browser = Kill(Command::new(&exe).args(["--browser", "--no-browser"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    wait_for(30, || state_pid(&local).filter(|p| *p == browser.0.id()));
    let win = Window::open(&exe);
    let shown = win.wait_js("return document.body && document.body.innerText.includes('ブラウザ版') && document.body.innerText", 60);
    let shown = shown.as_str().unwrap_or("").to_string();
    check(shown.contains("ブラウザ版のファイル名一覧取得が動いています") && shown.contains("stop.bat"), format!("ブラウザ版が動いていると窓に理由が出る: {}", shown.replace('\n', " ")));
    win.close();
    drop(browser);
    drop(driver);
    assert!(failures.is_empty(), "{failures:#?}");
}
