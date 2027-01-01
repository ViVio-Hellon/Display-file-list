//! 連携契約 v1(ランチャー ⇔ 業務ツール)の、ツール側の仕組み。手本は all-lines-graph-analysis の `core/src/control.rs`。
//!
//! ```text
//! 動いている exe(デスクトップ版・ブラウザ版のどちらか1つ)
//!   runtime\state.json         pid・起動時刻・モード・URL・状態(starting / ready / busy)を書く
//!   runtime\stop_request.json  を 0.3 秒ごとに見る → runtime\stop_reply.json に 0 / 3 を書く
//!   画面の心拍(/api/alive)・閉じた合図(/api/bye)で、画面があるか・閉じたかを知る(画面ごとの番号と「表・裏」つき)
//!
//! 別に起こした exe
//!   --status   state.json と錠と pid(起動時刻つき)で答える
//!   --stop     stop_request.json を置いて答えを待つ(--force は答えが無ければ pid を落とす)
//! ```
//!
//! - **止めない理由はリネームの途中だけ**(このツールに「保存していない変更」は無い。前の版の `/api/shutdown` の 409 と同じ)
//! - ブラウザ版は、開いている画面が1つも無くなったら終わる(契約 §10)。閉じた合図から 8 秒、合図が途切れたときは
//!   最後の合図が表なら 3 分・裏なら 12 時間で閉じたとみなす(ブラウザが裏のタブを休ませると合図が止まるため)。
//!   処理中は終わらない。一度も画面がつながっていなければ終わらない。**スリープ中の時間は数えない**
//! - **閉じた画面は閉じたまま**。あとから(または順番が逆で)「裏に回った」が届いても数え直さない。
//!   再読み込みや「戻る」で戻った画面は、画面の側が新しい番号を名乗る(`web/static/js/health.js`)
//! - 標準出力には通知だけを書き、書けなくても止まらない(`println!` は使わない)

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use serde_json::{json, Map, Value};

use crate::{app_config, instance, legacy, logging};

pub const PROTOCOL: i64 = 1;
const SLEEP_GAP: Duration = Duration::from_secs(10);
/// デスクトップ版: 画面から心拍が来なくても、これだけ経てば ready を出す
const DESKTOP_READY_FALLBACK: Duration = Duration::from_secs(20);
pub const BUSY_MESSAGE: &str = "処理の途中なので止めませんでした。";

// ----------------------------------------------------------------------
// 標準出力(通知・--status・--stop の答え)。書けなくても止まらない
// ----------------------------------------------------------------------
pub fn out_line(text: &str) {
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    let _ = lock.write_all(text.as_bytes());
    let _ = lock.write_all(b"\n");
    let _ = lock.flush();
}

static LAUNCHER: AtomicBool = AtomicBool::new(false);

/// --launcher-protocol 1 で起こされたか(ブラウザ・エラーの窓を自分で出さない)
pub fn launcher() -> bool {
    LAUNCHER.load(Ordering::SeqCst)
}

pub fn set_launcher(on: bool) {
    LAUNCHER.store(on, Ordering::SeqCst);
}

/// ランチャーへの通知(JSON Lines)。ランチャー管理下のときだけ書く
pub fn emit(event: &str, mode: &str, pid: u32, extra: Value) {
    if !launcher() {
        return;
    }
    let mut m = Map::new();
    m.insert("protocol".into(), json!(PROTOCOL));
    m.insert("event".into(), json!(event));
    m.insert("app_id".into(), json!(app_config::APP_ID));
    m.insert("mode".into(), json!(mode));
    m.insert("pid".into(), json!(pid));
    m.insert("version".into(), json!(app_config::VERSION));
    if let Value::Object(x) = extra {
        for (k, v) in x {
            m.insert(k, v);
        }
    }
    out_line(&serde_json::to_string(&Value::Object(m)).unwrap_or_default());
}

pub fn emit_error(mode: &str, code: &str, message: &str) {
    emit("error", mode, std::process::id(), json!({"code": code, "message": message}));
}

// ----------------------------------------------------------------------
// 置き場所
// ----------------------------------------------------------------------
fn runtime_dir() -> PathBuf {
    app_config::local_dir("runtime")
}

pub fn state_file() -> PathBuf {
    runtime_dir().join("state.json")
}
fn request_file() -> PathBuf {
    runtime_dir().join("stop_request.json")
}
fn reply_file() -> PathBuf {
    runtime_dir().join("stop_reply.json")
}

fn write_json(path: &PathBuf, v: &Value) {
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec(v).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn read_json(path: &PathBuf) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn random_id() -> String {
    let mut b = [0u8; 12];
    let _ = getrandom::getrandom(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ----------------------------------------------------------------------
// プロセス(pid は起動時刻と組で確かめる)
// ----------------------------------------------------------------------
pub mod process {
    /// 起動時刻(OS の値そのまま)。動いていなければ None
    #[cfg(windows)]
    pub fn started(pid: u32) -> Option<u64> {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
            fn GetProcessTimes(h: *mut c_void, c: *mut u64, e: *mut u64, k: *mut u64, u: *mut u64) -> i32;
            fn GetExitCodeProcess(h: *mut c_void, code: *mut u32) -> i32;
            fn CloseHandle(h: *mut c_void) -> i32;
        }
        unsafe {
            let h = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
            if h.is_null() {
                return None;
            }
            let (mut c, mut e, mut k, mut u, mut code) = (0u64, 0u64, 0u64, 0u64, 0u32);
            let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) != 0;
            let alive = GetExitCodeProcess(h, &mut code) != 0 && code == 259; // STILL_ACTIVE
            CloseHandle(h);
            if ok && alive { Some(c) } else { None }
        }
    }

    #[cfg(not(windows))]
    pub fn started(pid: u32) -> Option<u64> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rest = stat.rsplit_once(')')?.1;
        let fields: Vec<&str> = rest.split_whitespace().collect();
        if fields.first() == Some(&"Z") {
            return None; // 終わったが親が片付けていない
        }
        fields.get(19)?.parse().ok()
    }

    /// 起動した時刻(エポック秒)。前の版(Python)の印と比べるため
    pub fn started_epoch(pid: u32) -> Option<f64> {
        let raw = started(pid)?;
        #[cfg(windows)]
        {
            Some(raw as f64 / 1e7 - 11_644_473_600.0)
        }
        #[cfg(not(windows))]
        {
            let tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
            let btime: f64 = std::fs::read_to_string("/proc/stat")
                .ok()?
                .lines()
                .find_map(|l| l.strip_prefix("btime ").and_then(|v| v.trim().parse().ok()))?;
            Some(btime + raw as f64 / if tck > 0.0 { tck } else { 100.0 })
        }
    }

    /// 確かめた pid を落とす(--stop --force)
    #[cfg(windows)]
    pub fn kill(pid: u32) -> bool {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
            fn TerminateProcess(h: *mut c_void, code: u32) -> i32;
            fn CloseHandle(h: *mut c_void) -> i32;
        }
        unsafe {
            let h = OpenProcess(0x0001, 0, pid); // PROCESS_TERMINATE
            if h.is_null() {
                return false;
            }
            let ok = TerminateProcess(h, 1) != 0;
            CloseHandle(h);
            ok
        }
    }

    #[cfg(not(windows))]
    pub fn kill(pid: u32) -> bool {
        unsafe { libc::kill(pid as i32, 9) == 0 }
    }
}

// ----------------------------------------------------------------------
// 動いている側
// ----------------------------------------------------------------------
struct Page {
    last_seen: SystemTime,
    /// 画面が付けた順番。古い合図が遅れて届いても、表・裏を戻さない
    seq: u64,
    hidden: bool,
    closed_at: Option<SystemTime>,
}

impl Page {
    fn open(&self, now: SystemTime) -> bool {
        let lapse = if self.hidden { app_config::HIDDEN_EXIT_SECONDS } else { app_config::IDLE_EXIT_SECONDS };
        self.closed_at.is_none() && age(now, self.last_seen).as_secs() < lapse
    }
}

/// 画面からの合図の中身
#[derive(Debug, Default, Clone)]
pub struct Signal {
    pub page: String,
    pub seq: u64,
    pub hidden: bool,
    /// ブラウザに捨てられたタブが読み直されたとき: 捨てられた画面の番号(閉じた合図を出せなかった)
    pub replaces: String,
}

struct Live {
    mode: String,
    url: String,
    nonce: String,
    started: u64,
    ready: bool,
    started_at: SystemTime,
    /// 画面(開くたびに変わる番号 → 様子)。閉じた画面も、遅れて届く合図を見分けるために残す
    pages: BTreeMap<String, Page>,
    test_busy: bool,
    stopping: bool,
    last_written: String,
}

static LIVE: OnceLock<Mutex<Live>> = OnceLock::new();
/// 実行中の処理(リネーム)。名前 → 数
static BUSY: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());
type ExitHook = Box<dyn Fn() + Send + Sync>;
static EXIT_HOOK: OnceLock<Mutex<Option<ExitHook>>> = OnceLock::new();

fn live() -> Option<std::sync::MutexGuard<'static, Live>> {
    LIVE.get().map(|m| m.lock().unwrap_or_else(|e| e.into_inner()))
}

/// 止めてはいけない処理の間だけ持つ(落とすと終わる)
pub struct BusyGuard(String);

pub fn begin_busy(label: &str) -> BusyGuard {
    *BUSY.lock().unwrap_or_else(|e| e.into_inner()).entry(label.to_string()).or_insert(0) += 1;
    write_state();
    BusyGuard(label.to_string())
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        {
            let mut b = BUSY.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(n) = b.get_mut(&self.0) {
                *n -= 1;
                if *n == 0 {
                    b.remove(&self.0);
                }
            }
        }
        write_state();
    }
}

/// 実行中の処理の名前(並べて)
pub fn busy_labels() -> Vec<String> {
    BUSY.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect()
}

/// 終わり方(窓を閉じる・待ち受けを止める)を登録する
pub fn set_exit_hook(f: impl Fn() + Send + Sync + 'static) {
    let cell = EXIT_HOOK.get_or_init(|| Mutex::new(None));
    *cell.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(f));
}

fn run_exit_hook() {
    if let Some(cell) = EXIT_HOOK.get() {
        if let Some(f) = cell.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            f();
            return;
        }
    }
    std::process::exit(0);
}

/// 画面の「終了」(/api/shutdown が受けたあと)。少し待ってから終える(応答を返し切るため)
pub fn request_shutdown(why: &str) {
    logging::info("server.health", &format!("終わります: {why}"));
    if let Some(mut l) = live() {
        l.stopping = true;
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(300));
        finish();
        run_exit_hook();
    });
}

/// 起動を始めた(錠を握ったあと)。見回りを始める
pub fn begin(mode: &str) {
    let pid = std::process::id();
    let test_busy = launcher() && std::env::var("LAUNCHER_CONTRACT_TEST_BUSY").map(|v| v.trim() == "1").unwrap_or(false);
    let now = SystemTime::now();
    let l = Live {
        mode: mode.into(),
        url: String::new(),
        nonce: random_id(),
        started: process::started(pid).unwrap_or(0),
        ready: false,
        started_at: now,
        pages: BTreeMap::new(),
        test_busy,
        stopping: false,
        last_written: String::new(),
    };
    if LIVE.set(Mutex::new(l)).is_err() {
        return;
    }
    let _ = std::fs::remove_file(request_file());
    let _ = std::fs::remove_file(reply_file());
    if test_busy {
        logging::launch(logging::Level::Info, "試験のため、起動直後から処理中として振る舞います(LAUNCHER_CONTRACT_TEST_BUSY)");
    }
    write_state();
    std::thread::spawn(watch);
}

/// ブラウザ版: 待ち受けを始めた → ready
pub fn ready_browser(url: &str) {
    if let Some(mut l) = live() {
        l.url = url.into();
        l.ready = true;
    }
    write_state();
    emit("ready", "browser", std::process::id(), json!({"url": url, "reused": false}));
}

/// デスクトップ版: 画面が開いた → ready(1回だけ)
pub fn ready_desktop_once() {
    let fire = match live() {
        Some(mut l) if !l.ready && l.mode == "desktop" => {
            l.ready = true;
            true
        }
        _ => false,
    };
    if fire {
        write_state();
        emit("ready", "desktop", std::process::id(), json!({"reused": false}));
    }
}

/// 画面の心拍(/api/alive)
pub fn alive(signal: &Signal) {
    let desktop = match live() {
        Some(mut l) => {
            record(&mut l.pages, signal, false, SystemTime::now());
            l.mode == "desktop"
        }
        None => false,
    };
    if desktop {
        ready_desktop_once();
    }
}

/// 画面を閉じた合図(/api/bye)。再読込でも飛ぶので、すぐには止めない
pub fn bye(signal: &Signal) {
    if let Some(mut l) = live() {
        record(&mut l.pages, signal, true, SystemTime::now());
    }
}

fn record(pages: &mut BTreeMap<String, Page>, s: &Signal, closed: bool, now: SystemTime) {
    let p = pages.entry(s.page.clone()).or_insert(Page { last_seen: now, seq: 0, hidden: s.hidden, closed_at: None });
    if p.closed_at.is_none() {
        p.last_seen = now;
        if s.seq >= p.seq {
            p.seq = s.seq;
            p.hidden = s.hidden;
        }
        if closed {
            p.closed_at = Some(now);
        }
    }
    if !s.replaces.is_empty() && s.replaces != s.page {
        if let Some(old) = pages.get_mut(&s.replaces) {
            old.closed_at.get_or_insert(now);
        }
    }
}

fn age(now: SystemTime, then: SystemTime) -> Duration {
    now.duration_since(then).unwrap_or_default()
}

/// 終わるべきなら理由、まだなら空
fn idle_reason(l: &Live, now: SystemTime, busy: bool) -> String {
    if l.mode != "browser" || l.pages.is_empty() || busy {
        return String::new();
    }
    if l.pages.values().any(|p| p.open(now)) {
        return String::new();
    }
    match l.pages.values().filter_map(|p| p.closed_at).max() {
        // 再読み込みなら、すぐに新しい画面の合図が来る
        Some(t) if age(now, t).as_secs() < app_config::BYE_GRACE_SECONDS => String::new(),
        Some(_) => "画面が閉じられました".into(),
        None => "画面の心拍が途切れました".into(),
    }
}

/// (止めてよいか, 理由)
fn assess(l: &Live) -> (bool, String) {
    if l.test_busy {
        return (false, "処理中です(契約確認の試験)。終わってから止めてください。".into());
    }
    let running = busy_labels();
    if !running.is_empty() {
        return (false, format!("{BUSY_MESSAGE}({})終わってから止めてください。", running.join("、")));
    }
    (true, String::new())
}

fn write_state() {
    let Some(mut l) = live() else { return };
    let busy = l.test_busy || !busy_labels().is_empty();
    let state = if !l.ready { "starting" } else if busy { "busy" } else { "ready" };
    let v = json!({
        "app_id": app_config::APP_ID, "pid": std::process::id(), "started": l.started, "mode": l.mode,
        "url": l.url, "state": state, "nonce": l.nonce, "version": app_config::VERSION,
    });
    let text = v.to_string();
    if text != l.last_written {
        write_json(&state_file(), &v);
        l.last_written = text;
    }
}

/// 終わるときに状態を片付ける(この exe が書いたものだけ)
pub fn finish() {
    if let Some(v) = read_json(&state_file()) {
        if v["pid"].as_u64() == Some(std::process::id() as u64) {
            let _ = std::fs::remove_file(state_file());
        }
    }
}

fn watch() {
    let mut last_tick = SystemTime::now();
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let now = SystemTime::now();
        let gap = age(now, last_tick);
        last_tick = now;
        let mut shutdown = String::new();
        let fallback;
        {
            let Some(mut l) = live() else { return };
            if l.stopping {
                continue;
            }
            if gap > SLEEP_GAP {
                // スリープから戻った: 眠っていた時間を数えない
                for p in l.pages.values_mut() {
                    p.last_seen += gap;
                    if let Some(t) = p.closed_at.as_mut() {
                        *t += gap;
                    }
                }
                logging::info("server.idle", &format!("スリープから戻ったとみなしました({} 秒)", gap.as_secs()));
            }
            fallback = l.mode == "desktop" && !l.ready && age(now, l.started_at) > DESKTOP_READY_FALLBACK;
            let busy = l.test_busy || !busy_labels().is_empty();
            let why = idle_reason(&l, now, busy);
            if !why.is_empty() {
                l.stopping = true;
                shutdown = why;
            }
        }
        if fallback {
            ready_desktop_once();
        }
        if !shutdown.is_empty() {
            logging::info("server.idle", &format!("自動終了します: {shutdown}"));
            crate::event_store::note(&format!("終了しました: {shutdown}"), crate::events::KIND_INFO, label("終了"));
            finish();
            run_exit_hook();
            continue;
        }
        handle_request();
        write_state();
    }
}

fn label(text: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("label".into(), json!(text));
    m
}

fn handle_request() {
    let Some(req) = read_json(&request_file()) else { return };
    let _ = std::fs::remove_file(request_file());
    let id = req["id"].as_str().unwrap_or("").to_string();
    let force = req["force"].as_bool().unwrap_or(false);
    let (ok, nonce_ok, why) = {
        let Some(l) = live() else { return };
        let (ok, why) = assess(&l);
        (ok, req["nonce"].as_str() == Some(l.nonce.as_str()), why)
    };
    if !nonce_ok {
        write_json(&reply_file(), &json!({"id": id, "code": 1, "message": "停止の頼みが、いま動いている版のものではありません。"}));
        return;
    }
    if force || ok {
        let msg = if force { "強制終了の頼みを受けて終わります" } else { "停止の頼みを受けて終わります" };
        logging::info("launcher.stop", msg);
        crate::event_store::note(&format!("終了しました: {msg}"), crate::events::KIND_INFO, label("終了"));
        write_json(&reply_file(), &json!({"id": id, "code": 0, "message": "終了します。"}));
        if let Some(mut l) = live() {
            l.stopping = true;
        }
        finish();
        if force {
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_secs(5));
                std::process::exit(0);
            });
        }
        run_exit_hook();
    } else {
        logging::info("launcher.stop", &format!("停止の頼みを断りました: {why}"));
        write_json(&reply_file(), &json!({"id": id, "code": 3, "message": why}));
    }
}

// ----------------------------------------------------------------------
// 別に起こした exe の側(--status / --stop / 2つ目の起動)
// ----------------------------------------------------------------------
#[derive(Debug, Clone)]
pub struct Seen {
    /// stopped / starting / ready / busy
    pub state: String,
    pub mode: Option<String>,
    pub pid: Option<u32>,
    pub url: String,
    nonce: String,
}

/// いま動いているもの(錠・state.json・pid と起動時刻で確かめる)
pub fn seen() -> Seen {
    let stopped = Seen { state: "stopped".into(), mode: None, pid: None, url: String::new(), nonce: String::new() };
    let held = instance::running(app_config::APP_ID);
    let file = read_json(&state_file());
    let valid = file.as_ref().and_then(|v| {
        let pid = v["pid"].as_u64()? as u32;
        let started = v["started"].as_u64()?;
        (process::started(pid) == Some(started)).then_some((pid, v))
    });
    match (held, valid) {
        (_, Some((pid, v))) => Seen {
            state: v["state"].as_str().unwrap_or("starting").into(),
            mode: v["mode"].as_str().map(str::to_string),
            pid: Some(pid),
            url: v["url"].as_str().unwrap_or("").into(),
            nonce: v["nonce"].as_str().unwrap_or("").into(),
        },
        (true, None) => {
            let mode = instance::running_kind(app_config::APP_ID).map(str::to_string);
            Seen { state: "starting".into(), mode, ..stopped }
        }
        (false, None) => {
            if file.is_some() {
                let _ = std::fs::remove_file(state_file());
                logging::launch(logging::Level::Info, "前の起動の状態ファイルが残っていたので片付けました(異常終了の後始末)");
            }
            stopped
        }
    }
}

/// 準備ができるまで待つ(2つ目の起動・--stop)
pub fn wait_ready(limit: Duration) -> Seen {
    let end = SystemTime::now() + limit;
    loop {
        let s = seen();
        if s.state != "starting" || SystemTime::now() > end {
            return s;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn mode_label(mode: Option<&str>) -> &'static str {
    match mode {
        Some("browser") => "ブラウザ版",
        Some("desktop") => "デスクトップ版",
        _ => "",
    }
}

/// --status。(標準出力の1行, 終了コード)
pub fn status(text: bool) -> (String, i32) {
    let mut s = seen();
    // 前の版(Python)が動いていれば、それを答える
    if s.state == "stopped" {
        if let Some(old) = legacy::running() {
            s = Seen { state: "ready".into(), mode: Some(old.mode.to_string()), pid: Some(old.pid), url: old.url.clone(), nonce: String::new() };
        }
    }
    let label = mode_label(s.mode.as_deref());
    let (message, code) = match s.state.as_str() {
        "ready" if s.mode.as_deref() == Some("browser") && !s.url.is_empty() => (format!("ブラウザ版が使えます({})", s.url), 0),
        "ready" => (format!("{label}が使えます"), 0),
        "busy" if s.mode.as_deref() == Some("browser") => (format!("ブラウザ版が使えます(処理中です)({})", s.url), 0),
        "busy" => (format!("{label}が使えます(処理中です)"), 0),
        "starting" => (format!("{}準備中です", if label.is_empty() { String::new() } else { format!("{label}の") }), 2),
        _ => ("動いていません".to_string(), 1),
    };
    if text {
        return (message, code);
    }
    let mut m = Map::new();
    m.insert("protocol".into(), json!(PROTOCOL));
    m.insert("app_id".into(), json!(app_config::APP_ID));
    m.insert("state".into(), json!(s.state));
    m.insert("mode".into(), json!(s.mode));
    m.insert("pid".into(), json!(s.pid));
    if s.mode.as_deref() == Some("browser") && !s.url.is_empty() {
        m.insert("url".into(), json!(s.url));
    }
    m.insert("message".into(), json!(message));
    (serde_json::to_string(&Value::Object(m)).unwrap_or_default(), code)
}

fn wait_gone(pid: u32, started: Option<u64>, limit: Duration) -> bool {
    let end = SystemTime::now() + limit;
    while SystemTime::now() < end {
        let now = process::started(pid);
        if now.is_none() || (started.is_some() && now != started) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

/// --stop。(標準出力の1行, 終了コード 0 / 3 / 1)
pub fn stop(force: bool) -> (String, i32) {
    let s = wait_ready(Duration::from_secs(if force { 3 } else { 10 }));
    if s.state == "stopped" {
        if let Some(old) = legacy::running() {
            return legacy::stop(&old, force);
        }
        return ("動いていません(止める必要はありません)。".into(), 0);
    }
    let Some(pid) = s.pid else {
        return ("起動の途中で、止める相手を確かめられませんでした。少し待ってからもう一度止めてください。".into(), 1);
    };
    let started = process::started(pid);
    let label = mode_label(s.mode.as_deref());
    let id = random_id();
    let _ = std::fs::remove_file(reply_file());
    write_json(&request_file(), &json!({"id": id, "force": force, "nonce": s.nonce, "by": std::process::id()}));
    let end = SystemTime::now() + Duration::from_secs(if force { 5 } else { 10 });
    let mut reply = None;
    while SystemTime::now() < end {
        if let Some(r) = read_json(&reply_file()) {
            if r["id"].as_str() == Some(id.as_str()) {
                let _ = std::fs::remove_file(reply_file());
                reply = Some(r);
                break;
            }
        }
        if process::started(pid).is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = std::fs::remove_file(request_file());
    match reply.as_ref().and_then(|r| r["code"].as_i64()) {
        Some(3) => (reply.unwrap()["message"].as_str().unwrap_or(BUSY_MESSAGE).to_string(), 3),
        Some(0) | None => {
            if wait_gone(pid, started, Duration::from_secs(20)) {
                logging::launch(logging::Level::Info, &format!("{label}を止めました(pid {pid}{})", if force { "・強制" } else { "" }));
                return (format!("{label}を終了しました。"), 0);
            }
            if force && process::kill(pid) && wait_gone(pid, started, Duration::from_secs(10)) {
                logging::launch(logging::Level::Warning, &format!("{label}が答えないので落としました(pid {pid})"));
                return (format!("{label}が答えないので強制終了しました。"), 0);
            }
            if reply.is_some() {
                (format!("{label}は終了の手続きをしましたが、まだ動いています。"), 1)
            } else {
                (format!("{label}が答えません(固まっているかもしれません)。強制終了するときは stop.bat --force で止めてください。"), 1)
            }
        }
        Some(_) => (reply.unwrap()["message"].as_str().unwrap_or("止められませんでした。").to_string(), 1),
    }
}

/// 起動した時刻(エポック秒。/api/health の started_at)
pub fn started_at_epoch() -> f64 {
    live()
        .map(|l| l.started_at)
        .unwrap_or_else(SystemTime::now)
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// いまのモード(browser / desktop)。動かしていなければ空
pub fn mode() -> String {
    live().map(|l| l.mode.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live_with(pages: BTreeMap<String, Page>) -> Live {
        Live {
            mode: "browser".into(), url: String::new(), nonce: String::new(), started: 0, ready: true, started_at: SystemTime::now(),
            pages, test_busy: false, stopping: false, last_written: String::new(),
        }
    }

    /// (何秒に, 画面, 順番, 裏か, 閉じたか) を届いた順に受けたとき、at 秒に終わるか
    fn ends(signals: &[(u64, &str, u64, bool, bool)], at: u64, busy: bool) -> bool {
        let t0 = SystemTime::now();
        let mut pages = BTreeMap::new();
        for (t, page, seq, hidden, closed) in signals {
            let s = Signal { page: page.to_string(), seq: *seq, hidden: *hidden, ..Default::default() };
            record(&mut pages, &s, *closed, t0 + Duration::from_secs(*t));
        }
        !idle_reason(&live_with(pages), t0 + Duration::from_secs(at), busy).is_empty()
    }

    const HOUR: u64 = 3600;

    #[test]
    fn silent_page_waits_by_front_or_hidden() {
        assert!(!ends(&[], 100 * HOUR, false), "一度も画面がつながっていなければ終わらない");
        let front = [(0, "a", 1, false, false)];
        assert!(!ends(&front, 179, false));
        assert!(ends(&front, 180, false), "表は3分");
        let hidden = [(0, "a", 1, false, false), (1, "a", 2, true, false)];
        assert!(!ends(&hidden, 12 * HOUR, false), "裏は12時間待つ");
        assert!(ends(&hidden, 12 * HOUR + 1, false));
        // 表だったときの合図が、裏に回った合図に追い越されて届いた
        assert!(!ends(&[(0, "a", 2, true, false), (1, "a", 1, false, false)], HOUR, false));
        // 裏から戻れば、表として数える
        assert!(ends(&[(0, "a", 1, true, false), (1, "a", 2, false, false)], 181, false));
    }

    #[test]
    fn closed_page_stays_closed_in_any_order() {
        let closed = (10, "a", 2, false, true);
        for signals in [
            vec![(0, "a", 1, false, false), closed],
            vec![(0, "a", 1, false, false), closed, (10, "a", 3, true, false)], // 閉じた → 裏に回った
            vec![(0, "a", 1, false, false), (10, "a", 3, true, false), closed], // 逆の順
            vec![(0, "a", 1, true, false), closed],                             // 裏のまま閉じた
        ] {
            assert!(!ends(&signals, 17, false), "{signals:?}");
            assert!(ends(&signals, 18, false), "{signals:?}");
            assert!(!ends(&signals, 100 * HOUR, true), "処理中は終わらない");
        }
    }

    #[test]
    fn returned_or_second_page_keeps_running() {
        // 再読み込み・「戻る」: 新しい番号で戻る
        assert!(!ends(&[(0, "a", 1, false, false), (10, "a", 2, false, true), (12, "b", 1, false, false)], 60, false));
        // 2つ開いて1つだけ閉じた(残りが裏でも)
        assert!(!ends(&[(0, "a", 1, true, false), (0, "b", 1, false, false), (10, "b", 2, false, true)], HOUR, false));
        assert!(ends(&[(0, "a", 1, true, false), (0, "b", 1, false, false), (10, "b", 2, false, true), (20, "a", 2, true, true)], 28, false));
    }

    #[test]
    fn discarded_tab_does_not_linger() {
        let now = SystemTime::now();
        let mut pages = BTreeMap::new();
        record(&mut pages, &Signal { page: "old".into(), seq: 1, hidden: true, ..Default::default() }, false, now);
        let new = Signal { page: "new".into(), seq: 1, replaces: "old".into(), ..Default::default() };
        record(&mut pages, &new, false, now);
        assert!(pages["new"].open(now) && !pages["old"].open(now));
    }

    #[test]
    fn desktop_ends_by_window() {
        let now = SystemTime::now();
        let mut pages = BTreeMap::new();
        record(&mut pages, &Signal::default(), true, now - Duration::from_secs(1000));
        let mut l = live_with(pages);
        l.mode = "desktop".into();
        assert_eq!(idle_reason(&l, now, false), "");
    }
}
