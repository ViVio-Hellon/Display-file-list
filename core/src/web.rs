//! ブラウザ版の待ち受け(Axum・127.0.0.1 だけ・**ポート0**)。中身は `router::handle` に渡すだけ。
//!
//! 起動中の URL は `runtime\browser.json` と `runtime\state.json` に書き、2つ目のブラウザ版はそこを開くだけで
//! 終わる(ランチャー管理下では ready(reused) を出す)。

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, Response, StatusCode};
use axum::Router;
use serde_json::json;

use crate::router::{self, Transport};
use crate::{app_config, control, logging};

/// 本文を受け取る上限(Python 版の server.MAX_BODY と同じ)
pub const BODY_LIMIT: usize = 1_000_000;

pub fn runtime_file() -> std::path::PathBuf {
    app_config::local_dir("runtime").join("browser.json")
}

async fn serve_one(req: Request) -> Response<Body> {
    let method = req.method().as_str().to_string();
    if method != "GET" && method != "POST" && method != "HEAD" {
        return Response::builder().status(StatusCode::NOT_IMPLEMENTED).body(Body::from("Unsupported method")).unwrap();
    }
    let target = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_else(|| "/".into());
    let headers: Vec<(String, String)> = req
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
        .collect();
    let body = match to_bytes(req.into_body(), BODY_LIMIT).await {
        Ok(b) => b,
        Err(_) => return Response::builder().status(StatusCode::PAYLOAD_TOO_LARGE).body(Body::empty()).unwrap(),
    };
    let head = method == "HEAD";
    let reply = tokio::task::spawn_blocking(move || {
        let m = if method == "HEAD" { "GET".to_string() } else { method };
        router::handle(&router::Request { method: &m, target: &target, headers: &headers, body: &body })
    })
    .await
    .unwrap_or_else(|e| router::Reply::json(&json!({"error": {"code": "internal", "message": e.to_string()}}), 500));
    if reply.status >= 400 {
        logging::info("server.http", &format!("{} → {}", reply.status, reply.status));
    }
    let mut b = Response::builder().status(StatusCode::from_u16(reply.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR));
    for (k, v) in reply.all_headers() {
        if let (Ok(k), Ok(v)) = (HeaderName::try_from(k), HeaderValue::from_str(&v)) {
            b = b.header(k, v);
        }
    }
    let len = reply.body.len();
    b = b.header("Server", "FileListTool").header("Content-Length", len.to_string());
    b.body(if head { Body::empty() } else { Body::from(reply.body) }).unwrap()
}

pub fn app() -> Router {
    Router::new().fallback(serve_one)
}

/// ブラウザ版を動かす(止まるまで戻らない)。待ち受けはポート0(OS が選ぶ)だけ
pub fn run(open_browser: bool) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(async move {
        // 連携契約 v1 §4: ポート0で OS に選ばせ、このリスナーをそのままサーバーへ渡す。決まった番号は使わない
        let listener = tokio::net::TcpListener::bind((app_config::HOST, 0)).await.map_err(|e| {
            logging::launch(logging::Level::Error, &format!("待ち受けを始められません: {e}"));
            e.to_string()
        })?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        router::init(&router::new_token(), Transport::Http(port));
        let url = format!("http://{}:{}/", app_config::HOST, port);
        logging::launch(logging::Level::Info, &format!("待ち受けを始めました: {url}"));
        logging::info("server.http", &format!("待ち受けを始めました: {url}"));
        let _ = std::fs::write(runtime_file(), crate::pyjson::dumps(&json!({"url": url})));
        crate::launch::note_started(&format!("起動しました(ブラウザ版・版 {}・ポート {port})", app_config::VERSION));
        let stop = std::sync::Arc::new(tokio::sync::Notify::new());
        let stop2 = stop.clone();
        control::set_exit_hook(move || stop2.notify_one());
        control::ready_browser(&url);
        if !control::launcher() {
            control::out_line(&url); // start.bat の窓に出す
            if open_browser {
                let _ = webbrowser::open(&url); // 待ち受けを始めてから開く
            }
        }
        let served = axum::serve(listener, app().into_make_service())
            .with_graceful_shutdown(async move {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = stop.notified() => {}
                }
            })
            .await;
        let _ = std::fs::remove_file(runtime_file());
        control::finish();
        logging::info("server.http", "待ち受けを閉じました");
        served.map_err(|e| e.to_string())
    })
}

/// 動いているブラウザ版の URL(runtime\browser.json)
pub fn running_url() -> String {
    std::fs::read_to_string(runtime_file())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("url").and_then(|u| u.as_str()).map(str::to_string))
        .unwrap_or_default()
}
