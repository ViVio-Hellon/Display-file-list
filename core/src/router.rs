//! 要求1件 → 応答1件。**通り道(ポート / デスクトップ版の窓)に関係しない**(Python 版 `app/application.py` と各 `routes`)
//!
//! ブラウザ版(`web.rs`・127.0.0.1)もデスクトップ版(Tauri の独自の宛先)も、これを呼ぶ。
//!
//! | 守り | 内容 |
//! |---|---|
//! | Host 検証 | ブラウザ版は `127.0.0.1:<port>` / `localhost:<port>`、デスクトップ版は `app.localhost` / `localhost` だけ |
//! | 起動トークン | 起動ごとに作る。`/api/*` に必須(ヘッダ `X-Tool-Token` か `?t=`) |
//! | 同一オリジン | `Sec-Fetch-Site` が same-origin / none 以外なら 403 |
//! | 書く要求 | POST(心拍・停止・画面のエラーを除く)は1つずつ通す |
//!
//! 出来事の記録(何をした・断り・予期しないエラーに番号)もここで残す。

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use chrono::{Local, NaiveDate};
use rust_embed::RustEmbed;
use serde_json::{json, Map, Value};

use crate::events::{self, Fields};
use crate::{app_config, control, event_store, file_list, folder_input, logging, pyjson, rename, settings};

#[derive(RustEmbed)]
#[folder = "../web/"]
struct Web;

/// デスクトップ版の窓が画面を読む宛先の名前(Windows の WebView2 は app.localhost、ほかは app://localhost)
pub const DESKTOP_HOSTS: [&str; 2] = ["app.localhost", "localhost"];
const TOKEN_EXEMPT: [&str; 3] = ["/api/health", "/api/alive", "/api/bye"];
const LOCK_EXEMPT: [&str; 4] = ["/api/alive", "/api/bye", "/api/shutdown", "/api/log/client"];
const RENAME_LABEL: &str = "全角→半角リネーム";
const LOG_DEFAULT_DAYS: i64 = 7;
const LOG_MAX_DAYS: i64 = 93;
const CLIENT_PER_MINUTE: u32 = 30;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transport {
    /// ブラウザ版(待ち受けの番号)
    Http(u16),
    /// デスクトップ版(ポートなし)
    Bridge,
}

pub struct Request<'a> {
    pub method: &'a str,
    pub target: &'a str,
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
}

#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    fn new(status: u16, body: impl Into<Vec<u8>>, ctype: &str) -> Self {
        Reply { status, content_type: ctype.into(), headers: Vec::new(), body: body.into() }
    }
    pub fn json(data: &Value, status: u16) -> Self {
        Reply::new(status, pyjson::dumps(data).into_bytes(), "application/json; charset=utf-8")
    }
    fn html(text: &str, status: u16) -> Self {
        Reply::new(status, text.as_bytes().to_vec(), "text/html; charset=utf-8")
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    fn set_default(&mut self, name: &str, value: &str) {
        if self.header(name).is_none() {
            self.headers.push((name.into(), value.into()));
        }
    }
    /// 送る見出し(Content-Type を先頭に)
    pub fn all_headers(&self) -> Vec<(String, String)> {
        let mut h = vec![("Content-Type".to_string(), self.content_type.clone())];
        h.extend(self.headers.iter().cloned());
        h
    }
}

/// 断り(HTTP の状態 + `{"error": {"code", "message"}}` + 足すもの)
#[derive(Debug, Clone)]
pub struct HttpError {
    pub status: u16,
    pub code: String,
    pub message: String,
    pub extra: Map<String, Value>,
}

impl HttpError {
    pub fn new(status: u16, code: &str, message: impl Into<String>) -> Self {
        HttpError { status, code: code.into(), message: message.into(), extra: Map::new() }
    }
    pub fn with(mut self, key: &str, value: Value) -> Self {
        self.extra.insert(key.into(), value);
        self
    }
    fn reply(&self) -> Reply {
        let mut payload = Map::new();
        payload.insert("error".into(), json!({"code": self.code, "message": self.message}));
        for (k, v) in &self.extra {
            payload.insert(k.clone(), v.clone());
        }
        Reply::json(&Value::Object(payload), self.status)
    }
}

type R = Result<Reply, HttpError>;

// ----------------------------------------------------------------------
// アプリ1つぶんの状態(プロセスに1つ)
// ----------------------------------------------------------------------
pub struct App {
    pub token: String,
    pub transport: Transport,
    write_lock: Mutex<()>,
    client_window: Mutex<(Option<Instant>, u32)>,
}

static APP: OnceLock<App> = OnceLock::new();

/// 起動のときに1度だけ。token は窓・ブラウザの画面に埋める合言葉
pub fn init(token: &str, transport: Transport) -> &'static App {
    APP.get_or_init(|| App { token: token.into(), transport, write_lock: Mutex::new(()), client_window: Mutex::new((None, 0)) })
}

pub fn app() -> Option<&'static App> {
    APP.get()
}

/// 起動ごとの合言葉(`secrets.token_urlsafe(32)` と同じ長さ)
pub fn new_token() -> String {
    let mut b = [0u8; 32];
    let _ = getrandom::getrandom(&mut b);
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    let mut bits = 0u32;
    let mut acc = 0u32;
    for x in b {
        acc = (acc << 8) | x as u32;
        bits += 8;
        while bits >= 6 {
            bits -= 6;
            out.push(A[((acc >> bits) & 63) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(A[((acc << (6 - bits)) & 63) as usize] as char);
    }
    out
}

// ----------------------------------------------------------------------
// 要求の読み方(Python の parse_qs / http.server と同じ)
// ----------------------------------------------------------------------
struct Req {
    method: String,
    path: String,
    /// 名前 → 最初の値(来た順)
    query: Vec<(String, String)>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn unquote_plus(s: &str) -> String {
    let replaced = s.replace('+', " ");
    percent_encoding::percent_decode_str(&replaced).decode_utf8_lossy().into_owned()
}

fn build(r: &Request) -> Req {
    let (path, qs) = r.target.split_once('?').unwrap_or((r.target, ""));
    let path = path.split('#').next().unwrap_or("").to_string();
    let mut query: Vec<(String, String)> = Vec::new();
    for pair in qs.split('#').next().unwrap_or("").split('&') {
        if pair.is_empty() {
            continue;
        }
        // parse_qs(keep_blank_values=True): 「=」の無い組は空の値
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let k = unquote_plus(k);
        if !query.iter().any(|(name, _)| *name == k) {
            query.push((k, unquote_plus(v)));
        }
    }
    let headers = r.headers.iter().map(|(k, v)| (k.to_lowercase(), v.clone())).collect();
    Req { method: r.method.to_uppercase(), path, query, headers, body: r.body.to_vec() }
}

impl Req {
    fn h(&self, name: &str) -> &str {
        self.headers.get(name).map(String::as_str).unwrap_or("")
    }
    fn q(&self, name: &str) -> String {
        self.query.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()).unwrap_or_default()
    }
    fn json(&self) -> Result<Map<String, Value>, HttpError> {
        if self.body.is_empty() {
            return Ok(Map::new());
        }
        let text = std::str::from_utf8(&self.body).map_err(|_| HttpError::new(400, "bad_json", "送られた内容を読めませんでした。"))?;
        match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(m)) => Ok(m),
            Ok(_) => Err(HttpError::new(400, "bad_json", "送られた内容の形が違います。")),
            Err(_) => Err(HttpError::new(400, "bad_json", "送られた内容を読めませんでした。")),
        }
    }
}

fn require_text(data: &Map<String, Value>, key: &str) -> Result<String, HttpError> {
    match data.get(key) {
        None => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(HttpError::new(400, "bad_field", format!("{key} は文字で送ってください。"))),
    }
}

fn require_bool(data: &Map<String, Value>, key: &str) -> Result<bool, HttpError> {
    match data.get(key) {
        None => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(HttpError::new(400, "bad_field", format!("{key} は true / false で送ってください。"))),
    }
}

// ----------------------------------------------------------------------
// 入口
// ----------------------------------------------------------------------
fn allowed_hosts(app: &App) -> Vec<String> {
    match app.transport {
        Transport::Http(port) => vec![format!("127.0.0.1:{port}"), format!("localhost:{port}")],
        Transport::Bridge => DESKTOP_HOSTS.iter().map(|s| s.to_string()).collect(),
    }
}

fn request_id() -> String {
    let mut b = [0u8; 4];
    let _ = getrandom::getrandom(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// いまの要求の様子(どの画面・どのタブ・どの操作・送った中身)
fn request_context(req: &Req, rid: &str) -> Fields {
    let screen = {
        let s = req.h("x-screen");
        if !s.is_empty() { s.to_string() } else if req.path.starts_with("/api/") { String::new() } else { req.path.clone() }
    };
    let input = if req.method == "GET" {
        let mut args = Map::new();
        for (k, v) in &req.query {
            if k != "t" {
                args.insert(k.clone(), Value::String(v.clone()));
            }
        }
        if args.is_empty() { Map::new() } else { events::summarize_input(&Value::Object(args)) }
    } else {
        match serde_json::from_slice::<Value>(&req.body) {
            Ok(v) if pyjson::truthy(&v) => events::summarize_input(&v),
            _ => Map::new(),
        }
    };
    let mut f = Fields::new();
    f.insert("screen".into(), screen.into());
    f.insert("tab".into(), req.h("x-tab").into());
    f.insert("request".into(), rid.into());
    f.insert("action".into(), format!("{} {}", req.method, req.path).into());
    f.insert("input".into(), Value::Object(input));
    f
}

fn response_message(resp: &Reply) -> String {
    if !resp.content_type.starts_with("application/json") {
        return String::new();
    }
    serde_json::from_slice::<Value>(&resp.body)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.get("message")).map(pyjson::py_str))
        .unwrap_or_default()
}

pub fn user_message(event_id: &str) -> String {
    format!("思わぬエラーが起きました(エラー番号 {event_id})。もう一度押しても同じなら、この番号を管理者に伝えてください。画面右上の「ログ」でこのときの様子を見られます。")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#x27;")
}

fn error_page(event_id: &str, message: &str) -> String {
    format!(
        "<!doctype html><html lang='ja'><head><meta charset='utf-8'>\
<meta name='viewport' content='width=device-width,initial-scale=1'>\
<title>エラー</title><style>\
:root{{--bg:#fff;--fg:#17232d;--line:#c9d0db;--accent:#982326}}\
@media (prefers-color-scheme:dark){{:root{{--bg:#101820;--fg:#e2eaef;\
--line:#28343d;--accent:#e49093}}}}\
body{{background:var(--bg);color:var(--fg);font-family:sans-serif;margin:0;\
padding:32px 16px}}main{{max-width:640px;margin:0 auto}}\
h1{{font-size:20px;color:var(--accent)}}code{{font-size:18px;font-weight:bold;\
border:1px solid var(--line);padding:2px 8px;border-radius:4px}}a{{color:inherit}}\
</style></head><body><main>\
<h1>思わぬエラーが起きました</h1><p>エラー番号 <code>{id}</code></p>\
<p>{msg}</p>\
<p><a href='/'>はじめの画面へ</a> ・ <a href='/logs?id={id}'>ログを見る</a></p>\
</main></body></html>",
        id = escape(event_id),
        msg = escape(message)
    )
}

/// 要求1件。**出来事の記録**(何をした・断り・予期しないエラーに番号)もここで残す
pub fn handle(request: &Request) -> Reply {
    let started = Instant::now();
    let Some(app) = app() else {
        return Reply::json(&json!({"error": {"code": "starting", "message": "起動しています。少し待ってください。"}}), 503);
    };
    let req = build(request);
    let rid = request_id();
    let ctx = request_context(&req, &rid);
    events::set_context(Some(ctx.clone()));
    let outcome = catch_unwind(AssertUnwindSafe(|| dispatch(app, &req)));
    let mut resp = match outcome {
        Ok(Ok(r)) => {
            record(&req, &r, &ctx, started);
            r
        }
        Ok(Err(e)) => {
            let r = e.reply();
            record(&req, &r, &ctx, started);
            r
        }
        Err(panic) => unexpected(&req, &ctx, started, panic),
    };
    events::set_context(None);
    resp.set_default("Cache-Control", "no-store");
    resp.set_default("X-Content-Type-Options", "nosniff");
    resp
}

fn base_fields(req: &Req, ctx: &Fields, status: u16, started: Instant) -> Fields {
    let mut f = ctx.clone();
    f.insert("terminal".into(), app_config::terminal_name().into());
    f.insert("version".into(), app_config::VERSION.into());
    f.insert("status".into(), json!(status));
    f.insert("ms".into(), json!(started.elapsed().as_millis() as u64));
    f.insert("label".into(), events::label_of(&req.method, &req.path).into());
    f
}

fn record(req: &Req, resp: &Reply, ctx: &Fields, started: Instant) {
    let quiet = req.h("x-quiet") == "1";
    if !events::should_record(&req.method, &req.path, resp.status, quiet) {
        return;
    }
    let kind = events::kind_of_status(resp.status);
    let mut fields = base_fields(req, ctx, resp.status, started);
    if kind != events::KIND_OP {
        fields.insert("message".into(), response_message(resp).into());
    }
    event_store::record(events::make(kind, Local::now().naive_local(), "", fields));
}

/// 予期しないエラー。**番号**を付けて記録し、画面にも同じ番号を出す
fn unexpected(req: &Req, ctx: &Fields, started: Instant, panic: Box<dyn std::any::Any + Send>) -> Reply {
    let now = Local::now().naive_local();
    let event_id = events::new_id(events::KIND_ERROR, now);
    let message = user_message(&event_id);
    let text = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "panic".into());
    let mut fields = base_fields(req, ctx, 500, started);
    fields.insert("message".into(), message.clone().into());
    fields.insert("cause".into(), format!("panic: {text}").into());
    fields.insert("where".into(), crate::launch::last_panic_where().into());
    fields.insert("trace".into(), format!("panic: {text}\n{}", crate::launch::last_panic_where()).into());
    event_store::record(events::make(events::KIND_ERROR, now, &event_id, fields));
    logging::error_with_id("server.app", &format!("[{event_id}] 予期しないエラー: {} {}: {text}", req.method, req.path));
    if req.path.starts_with("/api/") {
        return HttpError::new(500, "internal", message).with("event_id", json!(event_id)).reply();
    }
    Reply::html(&error_page(&event_id, &message), 500)
}

fn dispatch(app: &App, req: &Req) -> R {
    let host = req.h("host");
    if !allowed_hosts(app).iter().any(|h| h == host) {
        return Err(HttpError::new(400, "bad_host", "このアドレスからは使えません。"));
    }
    if req.path.starts_with("/api/") && !TOKEN_EXEMPT.contains(&req.path.as_str()) {
        let site = req.h("sec-fetch-site");
        if !site.is_empty() && site != "same-origin" && site != "none" {
            return Err(HttpError::new(403, "cross_site", "ほかのページからは使えません。"));
        }
        let given = { let h = req.h("x-tool-token"); if h.is_empty() { req.q("t") } else { h.to_string() } };
        if !constant_eq(given.as_bytes(), app.token.as_bytes()) {
            return Err(HttpError::new(403, "bad_token", "画面が古くなっています。画面を開き直してください。"));
        }
    }
    if req.path.starts_with("/static/") && req.method == "GET" {
        return static_file(&req.path);
    }
    // 試験だけ(開発用の組み立てで、環境変数があるときだけ): 予期しないエラーを起こす道
    if cfg!(debug_assertions) && std::env::var("FILELIST_TEST_PANIC").as_deref() == Ok("1") && (req.path == "/api/__boom" || req.path == "/__boom") {
        panic!("試験のための思わぬエラー");
    }
    let Some(handler) = find(&req.method, &req.path) else {
        if allows(&req.path) {
            return Err(HttpError::new(405, "method", "この操作はできません。"));
        }
        if req.path.starts_with("/api/") {
            return Err(HttpError::new(404, "not_found", "そのような操作はありません。"));
        }
        return Ok(Reply::html("<!doctype html><meta charset=utf-8><p>ページがありません。<a href=\"/\">はじめの画面へ</a></p>", 404));
    };
    if req.method == "POST" && !LOCK_EXEMPT.contains(&req.path.as_str()) {
        let _g = app.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        return handler(app, req);
    }
    handler(app, req)
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

type Handler = fn(&App, &Req) -> R;

const ROUTES: [(&str, &str, Handler); 19] = [
    ("GET", "/", page_index),
    ("GET", "/logs", page_logs),
    ("GET", "/loading", page_loading),
    ("GET", "/api/health", api_health),
    ("POST", "/api/alive", api_alive),
    ("POST", "/api/bye", api_bye),
    ("POST", "/api/shutdown", api_shutdown),
    ("GET", "/api/state", api_state),
    ("GET", "/api/filelist", api_filelist),
    ("POST", "/api/rename/preview", api_rename_preview),
    ("POST", "/api/rename/run", api_rename_run),
    ("GET", "/api/log/events", api_log_events),
    ("GET", "/api/log/summary", api_log_summary),
    ("GET", "/api/log/event", api_log_event),
    ("POST", "/api/log/event/analysis", api_log_analysis),
    ("POST", "/api/log/csv", api_log_csv),
    ("POST", "/api/log/client", api_log_client),
    ("GET", "/api/log/settings", api_log_settings),
    ("POST", "/api/log/settings", api_log_settings_save),
];

fn find(method: &str, path: &str) -> Option<Handler> {
    ROUTES.iter().find(|(m, p, _)| *m == method && *p == path).map(|(_, _, h)| *h)
}

fn allows(path: &str) -> bool {
    ROUTES.iter().any(|(_, p, _)| *p == path)
}

// ----------------------------------------------------------------------
// 画面と静的ファイル
// ----------------------------------------------------------------------
fn asset_text(path: &str) -> String {
    Web::get(path).map(|f| String::from_utf8_lossy(&f.data).into_owned()).unwrap_or_default()
}

fn fill(text: &str, app: &App) -> String {
    text.replace("{{TOKEN}}", &app.token)
        .replace("{{VERSION}}", app_config::VERSION)
        .replace("{{APP_ID}}", app_config::APP_ID)
        .replace("{{APP_NAME}}", app_config::DISPLAY_NAME)
        .replace("{{HEARTBEAT}}", &app_config::HEARTBEAT_SECONDS.to_string())
}

fn page_index(app: &App, _req: &Req) -> R {
    if app.transport == Transport::Bridge {
        control::ready_desktop_once();
    }
    Ok(Reply::html(&fill(&asset_text("templates/index.html"), app), 200))
}

fn page_logs(app: &App, _req: &Req) -> R {
    Ok(Reply::html(&fill(&asset_text("templates/logs.html"), app), 200))
}

fn page_loading(app: &App, _req: &Req) -> R {
    Ok(Reply::html(&fill(&asset_text("loading.html"), app), 200))
}

const CONTENT_TYPES: [(&str, &str); 5] = [
    (".css", "text/css; charset=utf-8"),
    (".js", "text/javascript; charset=utf-8"),
    (".svg", "image/svg+xml"),
    (".png", "image/png"),
    (".ico", "image/x-icon"),
];

/// 埋め込んだ `web/static` から返す(`../` で外へ出させない)
pub fn static_file(path: &str) -> R {
    let rel = percent_encoding::percent_decode_str(&path["/static/".len()..]).decode_utf8_lossy().into_owned();
    let mut parts: Vec<&str> = Vec::new();
    for part in rel.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(HttpError::new(404, "not_found", "ありません。"));
                }
            }
            p => parts.push(p),
        }
    }
    let key = format!("static/{}", parts.join("/"));
    let Some(file) = Web::get(&key) else {
        return Err(HttpError::new(404, "not_found", "ありません。"));
    };
    let lower = key.to_lowercase();
    let ctype = CONTENT_TYPES
        .iter()
        .find(|(ext, _)| lower.ends_with(ext))
        .map(|(_, t)| t.to_string())
        .unwrap_or_else(|| mime_guess::from_path(&key).first().map(|m| m.to_string()).unwrap_or_else(|| "application/octet-stream".into()));
    let mut r = Reply::new(200, file.data.to_vec(), &ctype);
    // 版を ?v= で付けて読むので、控えを使い回させてよい。版が上がれば URL が変わる
    r.headers.push(("Cache-Control".into(), "no-cache".into()));
    Ok(r)
}

// ----------------------------------------------------------------------
// 起動確認・心拍・停止
// ----------------------------------------------------------------------
pub fn health(app: &App) -> Value {
    let port = match app.transport {
        Transport::Http(p) => p,
        Transport::Bridge => 0,
    };
    json!({
        "app_id": app_config::APP_ID, "display_name": app_config::DISPLAY_NAME, "version": app_config::VERSION,
        "ready": true, "stage": "起動完了", "error": "", "pid": std::process::id(), "port": port,
        "desktop": app.transport == Transport::Bridge, "started_at": control::started_at_epoch(),
        "running": control::busy_labels(),
    })
}

fn api_health(app: &App, _req: &Req) -> R {
    // まだトークンを知らない相手(同時起動の判定・待機画面)が問い合わせる。識別情報と状態だけ
    Ok(Reply::json(&health(app), 200))
}

fn ok() -> Reply {
    Reply::json(&json!({"ok": true}), 200)
}

/// 画面の合図の中身。読めなくても合図としては受ける
fn signal(req: &Req) -> control::Signal {
    let v: Value = serde_json::from_slice(&req.body).unwrap_or_default();
    let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
    control::Signal { page: text("page"), seq: v["seq"].as_u64().unwrap_or(0), hidden: v["hidden"].as_bool().unwrap_or(false), replaces: text("replaces") }
}

fn api_alive(_app: &App, req: &Req) -> R {
    control::alive(&signal(req));
    Ok(ok())
}

fn api_bye(_app: &App, req: &Req) -> R {
    control::bye(&signal(req));
    Ok(ok())
}

fn api_shutdown(_app: &App, req: &Req) -> R {
    let data = req.json()?;
    let running = control::busy_labels();
    let force = data.get("force").map(pyjson::truthy).unwrap_or(false);
    if !running.is_empty() && !force {
        return Err(HttpError::new(409, "busy", control::BUSY_MESSAGE).with("running", json!(running)));
    }
    logging::info("server.health", &format!("停止の要求を受けました(force={})", if force { "True" } else { "False" }));
    let mut f = Fields::new();
    f.insert("label".into(), "終了".into());
    event_store::note("終了しました: 停止の要求", events::KIND_INFO, f);
    control::request_shutdown("停止の要求");
    Ok(Reply::json(&json!({"stopped": true}), 200))
}

// ----------------------------------------------------------------------
// 一覧
// ----------------------------------------------------------------------
fn py_repr_str(s: &str) -> String {
    pyjson::dumps(&Value::String(s.to_string())).trim_matches('"').to_string().replace("\\\"", "\"")
}

/// 打たれたパス → フォルダ。読めなければ 422 と、読んだパスを返す
fn folder_or_error(text: &str) -> Result<folder_input::PyPath, HttpError> {
    folder_input::parse(text).map_err(|e| {
        logging::info("app.filelist", &format!("フォルダを読めません({}): 入力 '{}' → '{}'", e.code, py_repr_str(text), py_repr_str(&e.folder)));
        HttpError::new(422, e.code, e.message).with("folder", json!(e.folder))
    })
}

fn api_state(_app: &App, _req: &Req) -> R {
    let mut m = Map::new();
    m.insert("app_name".into(), json!(app_config::DISPLAY_NAME));
    m.insert("version".into(), json!(app_config::VERSION));
    if let Value::Object(d) = settings::last_dirs() {
        for (k, v) in d {
            m.insert(k, v);
        }
    }
    Ok(Reply::json(&Value::Object(m), 200))
}

fn api_filelist(_app: &App, req: &Req) -> R {
    let given = req.q("target");
    let target = if given.is_empty() { file_list::TARGET_FILES.to_string() } else { given };
    if !file_list::TARGETS.contains(&target.as_str()) {
        return Err(HttpError::new(422, "bad_target", "一覧にするもの(ファイル / フォルダ)を選んでください。"));
    }
    let folder = folder_or_error(&req.q("folder"))?;
    let result = file_list::list_folder(&folder, &target, events::now_seconds(Local::now().naive_local())).map_err(|e| {
        HttpError::new(422, "folder_unreadable", format!("フォルダを読めません({})。", rename::os_reason(&e))).with("folder", json!(folder.to_py_string()))
    })?;
    settings::save(settings::KEY_LIST_DIR, json!(folder.to_py_string()));
    settings::save(settings::KEY_LIST_TARGET, json!(target));
    logging::info("app.filelist", &format!("一覧({}): {} {} 件", target, result.folder, result.rows.len()));
    Ok(Reply::json(&file_list::to_json(&result), 200))
}

// ----------------------------------------------------------------------
// 全角→半角リネーム(下見 → 実行の2段)
// ----------------------------------------------------------------------
fn rename_folder(data: &Map<String, Value>) -> Result<folder_input::PyPath, HttpError> {
    let folder = folder_or_error(&require_text(data, "folder")?)?;
    settings::save(settings::KEY_RENAME_DIR, json!(folder.to_py_string()));
    Ok(folder)
}

fn api_rename_preview(_app: &App, req: &Req) -> R {
    let data = req.json()?;
    let folder = rename_folder(&data)?;
    let plan = rename::plan(&folder, require_bool(&data, "rename_folders")?, rename::default_fold())
        .map_err(|e| HttpError::new(422, "folder_unreadable", format!("フォルダを読めません({})。", rename::os_reason(&e))))?;
    Ok(Reply::json(&rename::plan_to_json(&plan), 200))
}

fn api_rename_run(_app: &App, req: &Req) -> R {
    let data = req.json()?;
    let folder = rename_folder(&data)?;
    let plan_id = require_text(&data, "plan_id")?;
    if plan_id.is_empty() {
        return Err(HttpError::new(400, "no_plan", "先に「変わる名前を見る」を押してください。"));
    }
    let result = {
        let _busy = control::begin_busy(RENAME_LABEL);
        let rename_folders = require_bool(&data, "rename_folders")?;
        rename::run(&folder, rename_folders, &plan_id, rename::default_fold(), &|line| logging::info("app.rename", &line))
    };
    let result = match result {
        Ok(r) => r,
        Err(rename::RunError::Changed(plan)) => {
            return Err(HttpError::new(409, "plan_changed", rename::MESSAGE_CHANGED).with("plan", rename::plan_to_json(&plan)));
        }
        Err(rename::RunError::Io(e)) => {
            return Err(HttpError::new(422, "folder_unreadable", format!("フォルダを読めません({})。", rename::os_reason(&e))));
        }
    };
    let ok = result.outcomes.iter().filter(|o| o.ok).count();
    let fail = result.outcomes.len() - ok;
    logging::info("app.rename", &format!("リネーム完了: {} 成功 {ok} 件 / 失敗 {fail} 件", folder.to_py_string()));
    let failed: Vec<String> = result.outcomes.iter().filter(|o| !o.ok).map(|o| format!("{}({})", o.old, o.reason)).collect();
    let mut message = format!("リネームの結果: 成功 {ok} 件 / 失敗 {fail} 件");
    if !failed.is_empty() {
        message.push_str(&format!("。失敗: {}", failed.iter().take(10).cloned().collect::<Vec<_>>().join("、")));
    }
    let mut f = Fields::new();
    f.insert("label".into(), "ファイル名変換の結果".into());
    f.insert("folder".into(), folder.to_py_string().into());
    event_store::note(&message, if failed.is_empty() { events::KIND_INFO } else { events::KIND_WARN }, f);
    Ok(Reply::json(&rename::result_to_json(&result), 200))
}

// ----------------------------------------------------------------------
// ログ
// ----------------------------------------------------------------------
fn period(get: &dyn Fn(&str) -> String) -> (NaiveDate, NaiveDate) {
    let today = Local::now().date_naive();
    let parse = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
    let end_text = get("end");
    let end = if end_text.is_empty() { today } else { parse(&end_text).unwrap_or(today) };
    let start_text = get("start");
    let fallback = end - chrono::Duration::days(LOG_DEFAULT_DAYS - 1);
    let mut start = if start_text.is_empty() { fallback } else { parse(&start_text).unwrap_or(fallback) };
    let mut end = end;
    if start > end {
        std::mem::swap(&mut start, &mut end);
    }
    if (end - start).num_days() >= LOG_MAX_DAYS {
        start = end - chrono::Duration::days(LOG_MAX_DAYS - 1);
    }
    (start, end)
}

fn filters(get: &dyn Fn(&str) -> String) -> (String, String, String) {
    let scope = get("scope");
    let scope = if events::scope_kinds(&scope).is_some() { scope } else { events::DEFAULT_SCOPE.into() };
    (scope, get("terminal"), get("q"))
}

fn filters_json(f: &(String, String, String)) -> Value {
    json!({"scope": f.0, "terminal": f.1, "text": f.2})
}

/// いまの出力先と、書けていないならその理由(出来事と文字のログの両方)
fn log_status() -> Value {
    let mut out = event_store::status();
    let (dir, problem) = logging::status();
    if let Value::Object(m) = &mut out {
        m.insert("setting".into(), json!(events::text_or_empty(settings::get(settings::KEY_LOG_DIR).as_ref())));
        m.insert("text_dir".into(), json!(dir));
        m.insert("text_problem".into(), json!(problem));
    }
    out
}

fn query_getter(req: &Req) -> impl Fn(&str) -> String + '_ {
    move |k: &str| req.q(k)
}

fn api_log_events(_app: &App, req: &Req) -> R {
    let get = query_getter(req);
    let (start, end) = period(&get);
    let f = filters(&get);
    let records = event_store::load(start, end);
    let picked = events::select(&records, &f.0, &f.1, &f.2, 500);
    let notes = event_store::analyses();
    let mut counts = Map::new();
    for (key, kinds) in events::SCOPES {
        let n = records.iter().filter(|x| kinds.iter().any(|k| x.get("kind").and_then(Value::as_str) == Some(*k))).count();
        counts.insert(key.into(), json!(n));
    }
    let rows: Vec<Value> = picked.iter().map(|x| events::list_row(x, notes.get(&events::s(x, "id")))).collect();
    let scopes: Vec<Value> = events::SCOPE_LABELS.iter().map(|(k, v)| json!({"key": k, "label": v})).collect();
    Ok(Reply::json(
        &json!({
            "rows": rows, "start": start.to_string(), "end": end.to_string(), "filters": filters_json(&f),
            "counts": counts, "terminals": event_store::terminals(&records), "status": log_status(), "scopes": scopes,
        }),
        200,
    ))
}

fn api_log_summary(_app: &App, _req: &Req) -> R {
    Ok(Reply::json(&json!({"open_errors": event_store::open_errors(2, Local::now().date_naive()), "problem": log_status()["fallback"]}), 200))
}

fn statuses() -> Value {
    Value::Array(events::STATUS_LABELS.iter().map(|(k, v)| json!({"key": k, "label": v})).collect())
}

fn api_log_event(_app: &App, req: &Req) -> R {
    let event_id = pyjson::strip(&req.q("id")).to_string();
    let (target, records) = event_store::find(&event_id);
    let Some(target) = target else {
        return Err(HttpError::new(404, "not_found", format!("番号 {event_id} の記録が見つかりません(番号の打ち間違いか、出力先を変える前の記録です)。")));
    };
    let notes = event_store::analyses();
    let note = notes.get(&event_id);
    Ok(Reply::json(
        &json!({"sheet": events::sheet(&target, &events::timeline(&records, &target), note), "why_count": events::WHY_COUNT, "statuses": statuses()}),
        200,
    ))
}

fn api_log_analysis(_app: &App, req: &Req) -> R {
    let body = req.json()?;
    let event_id = pyjson::strip(&require_text(&body, "id")?).to_string();
    let (target, records) = event_store::find(&event_id);
    let Some(target) = target else {
        return Err(HttpError::new(404, "not_found", format!("番号 {event_id} の記録が見つかりません。")));
    };
    let note = event_store::save_analysis(&event_id, &Value::Object(body));
    logging::info("app.logs", &format!("なぜなぜを残しました: {event_id} ({})", events::status_label(&events::s(&note, "status")).unwrap_or("")));
    Ok(Reply::json(
        &json!({"sheet": events::sheet(&target, &events::timeline(&records, &target), Some(&note)), "message": format!("{event_id} のなぜなぜを残しました")}),
        200,
    ))
}

fn api_log_csv(_app: &App, req: &Req) -> R {
    let body = req.json()?;
    let get = |k: &str| body.get(k).map(|v| events::text_or_empty(Some(v))).unwrap_or_default();
    let (start, end) = period(&get);
    let f = filters(&|k: &str| body.get(k).map(pyjson::py_str).unwrap_or_default());
    let f = (f.0, events::text_or_empty(body.get("terminal")), events::text_or_empty(body.get("q")));
    let records = events::select(&event_store::load(start, end), &f.0, &f.1, &f.2, 100_000);
    if records.is_empty() {
        return Err(HttpError::new(422, "empty", "この絞り込みでは1件もありません。"));
    }
    let path = event_store::export_csv(&records, &event_store::analyses(), Local::now().naive_local())
        .map_err(|e| HttpError::new(422, "write_failed", format!("CSV を書けませんでした({e})。")))?;
    let shown = path.display().to_string();
    Ok(Reply::json(&json!({"path": shown, "message": format!("{} 件を CSV に出しました: {}", records.len(), shown)}), 200))
}

fn api_log_client(app: &App, req: &Req) -> R {
    {
        let mut w = app.client_window.lock().unwrap_or_else(|e| e.into_inner());
        if w.0.map(|t| t.elapsed().as_secs() > 60).unwrap_or(true) {
            *w = (Some(Instant::now()), 0);
        }
        w.1 += 1;
        if w.1 > CLIENT_PER_MINUTE {
            return Ok(Reply::json(&json!({"id": "", "skipped": true}), 200));
        }
    }
    let body = req.json()?;
    let mut fields = events::context();
    fields.remove("action");
    fields.remove("input");
    let screen = {
        let s = events::text_or_empty(body.get("screen"));
        if !s.is_empty() { s } else { events::text_or_empty(fields.get("screen")) }
    };
    fields.insert("terminal".into(), app_config::terminal_name().into());
    fields.insert("screen".into(), screen.into());
    fields.insert("label".into(), "画面のエラー".into());
    fields.insert("message".into(), events::clip(&events::text_or_empty(body.get("message")), events::MESSAGE_MAX).into());
    fields.insert("where".into(), events::clip(&events::text_or_empty(body.get("where")), 200).into());
    let kind = events::text_or_empty(body.get("kind"));
    fields.insert("cause".into(), events::clip(if kind.is_empty() { "error" } else { &kind }, 40).into());
    fields.insert("trace".into(), events::clip(&events::text_or_empty(body.get("stack")), events::TRACE_MAX).into());
    let crumbs: Vec<Value> = match body.get("crumbs") {
        Some(Value::Array(a)) => {
            let skip = a.len().saturating_sub(20);
            a.iter().skip(skip).map(|c| Value::String(events::clip(&pyjson::py_str(c), 120))).collect()
        }
        _ => Vec::new(),
    };
    fields.insert("crumbs".into(), Value::Array(crumbs));
    fields.insert("version".into(), events::text_or_empty(body.get("version")).into());
    let record = events::make(events::KIND_CLIENT, Local::now().naive_local(), "", fields);
    event_store::record(record.clone());
    let id = events::s(&record, "id");
    logging::warning_noted("server.app", &format!("[{id}] 画面のエラー: {} ({})", events::s(&record, "message"), events::s(&record, "screen")));
    Ok(Reply::json(&json!({"id": id}), 200))
}

fn api_log_settings(_app: &App, _req: &Req) -> R {
    Ok(Reply::json(&log_status(), 200))
}

fn api_log_settings_save(_app: &App, req: &Req) -> R {
    let data = req.json()?;
    let text = folder_input::clean(&require_text(&data, "log_dir")?);
    if !text.is_empty() {
        let path = folder_input::PyPath::parse(&text);
        if !path.is_absolute() {
            return Err(HttpError::new(422, "folder_relative", folder_input::MESSAGE_RELATIVE).with("folder", json!(text)));
        }
        let real = path.to_path_buf();
        let probe = real.join(".filelist_write_check");
        let ok = std::fs::create_dir_all(&real).and_then(|_| std::fs::write(&probe, "")).and_then(|_| std::fs::remove_file(&probe));
        if let Err(e) = ok {
            return Err(HttpError::new(
                422,
                "log_dir_unwritable",
                format!("このフォルダに書けません({})。共有フォルダなら、つながっているか・書く権限があるかを確かめてください。", rename::os_reason(&e)),
            )
            .with("folder", json!(text)));
        }
    }
    let before = events::s(&log_status(), "dir");
    settings::save(settings::KEY_LOG_DIR, json!(text));
    event_store::reset();
    logging::apply_log_dir();
    let after = events::s(&log_status(), "dir");
    if before != after {
        logging::info("app.logs", &format!("ログの出力先を変えました: {before} → {after}"));
        let mut f = Fields::new();
        f.insert("label".into(), "ログの出力先を変えた".into());
        event_store::note(&format!("ログの出力先を変えました: {before} → {after}"), events::KIND_INFO, f);
    }
    let mut out = match log_status() {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    out.insert("message".into(), json!(format!("ログの出力先: {after}")));
    Ok(Reply::json(&Value::Object(out), 200))
}

/// 試験用: 埋め込んだ画面のファイルの一覧
pub fn embedded_files() -> Vec<String> {
    Web::iter().map(|f| f.to_string()).collect()
}
