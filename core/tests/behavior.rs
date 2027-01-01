//! 見本(python_answers.json)では確かめきれない動き。前の版の Python の試験を Rust にしたもの。
//!
//! - リネーム: 下見のあとに変わったら何も変えない・変える直前に行き先ができていたら上書きしない・中身はそのまま
//! - 出来事: 端末ごと日ごとのファイル・出力先に書けなければ手元へ・古いもの(自分の端末だけ)を消す・壊れた行を飛ばす・
//!   なぜなぜは新しいものが勝つ・警告は1分に1度・予期しないエラーに番号
//! - VBA のソース(vba/export)と決め打ちの値が食い違わない
//! - 印刷の紙面(CSS)は紙の端から 5mm 以上内側(VER1.6.1)・画面の割合 6:4(VER1.6.2)
//! - 起動の入口(Start.vbs・*.bat)は CP932 + CRLF で、exe を呼ぶだけ
//! - VBA の一覧との突き合わせ(--compare-vba)
//! - 画面の JS(コピー・印刷の紙面)を node で動かす(node があるときだけ)

use std::path::{Path, PathBuf};

use chrono::{Local, NaiveDate};
use flt_core::router::{self, Transport};
use flt_core::{event_store, events, folder_input, logging, rename, settings};
use serde_json::{json, Value};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn listing(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

#[test]
fn rename_rules_on_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("直す");
    std::fs::create_dir_all(dir.join("Ｄｏｃｓ")).unwrap();
    for n in ["６－４＿手順.pdf", "Ａ.txt", "A.txt", "Ｘ／.txt"] {
        std::fs::write(dir.join(n), n).unwrap();
    }
    let folder = folder_input::parse(&dir.display().to_string()).unwrap();
    let fold = rename::fold_plain;
    let plan = rename::plan(&folder, true, fold).unwrap();
    assert_eq!(listing(&dir).len(), 5, "下見では何も変えない");
    let logs = std::cell::RefCell::new(Vec::new());
    let result = rename::run(&folder, true, &plan.plan_id, fold, &|l| logs.borrow_mut().push(l)).unwrap();
    assert_eq!(listing(&dir), ["6-4_手順.pdf", "A.txt", "A_1.txt", "Docs", "Ｘ／.txt"]);
    assert_eq!(std::fs::read_to_string(dir.join("A_1.txt")).unwrap(), "Ａ.txt", "中身はそのまま");
    assert_eq!(rename::result_to_json(&result)["counts"], json!({"total": 4, "ok": 3, "fail": 1}));
    assert_eq!(logs.borrow().len(), 3, "1件ずつ記録(使えない字の件は試さない)");

    // 下見のあとで別の PC が置いた → 何も変えずに断り、新しい計画を返す
    let dir2 = tmp.path().join("変わる");
    std::fs::create_dir_all(&dir2).unwrap();
    std::fs::write(dir2.join("Ａ.txt"), "x").unwrap();
    let folder2 = folder_input::parse(&dir2.display().to_string()).unwrap();
    let plan = rename::plan(&folder2, false, fold).unwrap();
    std::fs::write(dir2.join("Ｂ.txt"), "x").unwrap();
    match rename::run(&folder2, false, &plan.plan_id, fold, &|_| {}) {
        Err(rename::RunError::Changed(p)) => assert_eq!(p.items.len(), 2),
        other => panic!("断るはず: {other:?}"),
    }
    assert_eq!(listing(&dir2), ["Ａ.txt", "Ｂ.txt"]);

    // 変える直前に同じ名前ができていた → 上書きしない(その件だけ失敗、元はそのまま)
    let dir3 = tmp.path().join("割り込み");
    std::fs::create_dir_all(&dir3).unwrap();
    std::fs::write(dir3.join("Ａ.txt"), "元").unwrap();
    let folder3 = folder_input::parse(&dir3.display().to_string()).unwrap();
    let plan = rename::plan(&folder3, false, fold).unwrap();
    std::fs::write(dir3.join("A.txt"), "先に置かれた").unwrap();
    let r = rename::apply(&dir3, &folder3.to_py_string(), &plan, &|_| {});
    assert!(!r.outcomes[0].ok);
    assert_eq!(r.outcomes[0].reason, rename::REASON_APPEARED);
    assert_eq!(std::fs::read_to_string(dir3.join("A.txt")).unwrap(), "先に置かれた");
    assert!(dir3.join("Ａ.txt").exists());

    assert_eq!(rename::split_base_ext("a.b.txt"), ("a.b", "txt"));
    assert_eq!(rename::split_base_ext("README"), ("README", ""));
    assert_eq!(rename::split_base_ext(".gitignore"), ("", "gitignore"));
}

#[test]
fn event_store_and_capture() {
    let tmp = tempfile::tempdir().unwrap();
    let local = tmp.path().join("local");
    std::env::set_var("FILELIST_TOOL_LOCAL_DIR", &local);
    std::env::set_var("FILELIST_TEST_PANIC", "1");
    flt_core::launch::install_panic_hook();
    let dir = local.join("logs");
    std::fs::create_dir_all(&dir).unwrap();
    let wait = || event_store::flush(std::time::Duration::from_secs(5));

    // 端末ごと・日ごとのファイル
    let at = chrono::NaiveDateTime::parse_from_str("2026-10-16 09:12:01", "%Y-%m-%d %H:%M:%S").unwrap();
    let mut f = events::Fields::new();
    f.insert("terminal".into(), json!("PC 1"));
    event_store::record(events::make(events::KIND_OP, at, "O1", f));
    wait();
    assert!(dir.join("出来事_2026-10-16_PC_1.jsonl").exists());
    let d = NaiveDate::from_ymd_opt(2026, 10, 16).unwrap();
    assert_eq!(event_store::load(d, d).iter().map(|r| r["id"].clone()).collect::<Vec<_>>(), [json!("O1")]);

    // 壊れた行は飛ばす
    std::fs::write(dir.join("出来事_2026-10-16_X.jsonl"), "{\"id\": \"O2\", \"kind\": \"op\"}\n{\"id\": \"O3\", \"ki\n").unwrap();
    let ids: Vec<String> = event_store::load(d, d).iter().map(|r| events::s(r, "id")).collect();
    assert!(ids.contains(&"O2".to_string()) && !ids.contains(&"O3".to_string()));

    // 前の版と同じ読み方: 行の区切りは str.splitlines()(\r・U+2028 でも分かれる)
    std::fs::write(dir.join("出来事_2026-10-16_Y.jsonl"), "{\"id\": \"O4\"}\r{\"id\": \"O5\"}\u{2028}{\"id\": \"O6\"}\r\n").unwrap();
    let ids: Vec<String> = event_store::load(d, d).iter().map(|r| events::s(r, "id")).collect();
    assert!(["O4", "O5", "O6"].iter().all(|i| ids.contains(&i.to_string())), "{ids:?}");
    // UTF-8 で読めないファイルがあると、前の版と同じく予期しないエラー(番号つき)になる
    std::fs::write(dir.join("出来事_2026-10-17_Z.jsonl"), b"\x82\xa0\n").unwrap();
    let d17 = NaiveDate::from_ymd_opt(2026, 10, 17).unwrap();
    assert!(std::panic::catch_unwind(|| event_store::load(d17, d17)).is_err());
    std::fs::remove_file(dir.join("出来事_2026-10-17_Z.jsonl")).unwrap();

    // なぜなぜは端末をまたいで新しいものが勝つ
    std::fs::write(dir.join("なぜなぜ_A.jsonl"), "{\"id\": \"E1\", \"at\": \"2026-10-16T09:00:00\", \"status\": \"doing\"}\n").unwrap();
    std::fs::write(dir.join("なぜなぜ_B.jsonl"), "{\"id\": \"E1\", \"at\": \"2026-10-16T10:00:00\", \"status\": \"done\"}\n").unwrap();
    assert_eq!(event_store::analyses()["E1"]["status"], "done");

    // 古いもの(自分の端末だけ)を消す
    let me = event_store::safe_name(&flt_core::app_config::terminal_name());
    let (old_mine, old_other, new_mine) =
        (dir.join(format!("出来事_2026-01-01_{me}.jsonl")), dir.join("出来事_2026-01-01_OTHER-PC.jsonl"), dir.join(format!("出来事_2026-10-15_{me}.jsonl")));
    for p in [&old_mine, &old_other, &new_mine] {
        std::fs::write(p, "").unwrap();
    }
    assert_eq!(event_store::purge(d, event_store::KEEP_DAYS), 1);
    assert!(!old_mine.exists() && old_other.exists() && new_mine.exists());

    // 警告は出来事に、同じものは1分に1度
    for _ in 0..3 {
        logging::warning("app.test", "マスタが読めません", "マスタが読めません");
    }
    wait();
    let today = Local::now().date_naive();
    let warns: Vec<Value> = event_store::load(today, today).into_iter().filter(|r| r["message"] == "マスタが読めません").collect();
    assert_eq!(warns.len(), 1);
    assert_eq!(warns[0]["kind"], events::KIND_WARN);
    assert!(events::s(&warns[0], "where").contains("behavior.rs"), "{}", warns[0]["where"]);

    // 予期しないエラーに番号(API は JSON、画面は番号つきの頁)
    router::init("T", Transport::Http(1));
    let headers = vec![("Host".to_string(), "127.0.0.1:1".to_string()), ("X-Tool-Token".to_string(), "T".to_string())];
    let r = router::handle(&router::Request { method: "POST", target: "/api/__boom", headers: &headers, body: b"" });
    assert_eq!(r.status, 500);
    let body: Value = serde_json::from_slice(&r.body).unwrap();
    let id = body["event_id"].as_str().unwrap().to_string();
    assert!(body["error"]["message"].as_str().unwrap().contains(&id));
    wait();
    let rec = event_store::load(today, today).into_iter().find(|x| x["id"] == id).expect("出来事に残る");
    assert_eq!(rec["kind"], "error");
    assert!(events::s(&rec, "cause").contains("試験のための思わぬエラー"));
    assert!(events::s(&rec, "where").contains("router.rs"), "{}", rec["where"]);
    let page = router::handle(&router::Request { method: "GET", target: "/__boom", headers: &headers, body: b"" });
    assert_eq!(page.status, 500);
    assert!(String::from_utf8_lossy(&page.body).contains("エラー番号"));

    // 出力先に書けなければ手元の logs へ書き、理由を言う
    let blocker = tmp.path().join("file.txt");
    std::fs::write(&blocker, "x").unwrap();
    settings::save(settings::KEY_LOG_DIR, json!(blocker.join("logs").display().to_string()));
    event_store::reset();
    let mut f = events::Fields::new();
    f.insert("terminal".into(), json!("PCF"));
    event_store::record(events::make(events::KIND_OP, Local::now().naive_local(), "O-fallback", f));
    wait();
    let status = event_store::status();
    assert!(events::s(&status, "fallback").contains("に書けません"), "{status}");
    assert_eq!(status["writing_to"], json!(dir.display().to_string()));
    assert!(std::fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().ends_with("_PCF.jsonl")));
    settings::save(settings::KEY_LOG_DIR, json!(""));
    event_store::reset();
}

fn cp932(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap();
    let (text, _, bad) = encoding_rs::SHIFT_JIS.decode(&bytes);
    assert!(!bad, "CP932 で読めません: {}", path.display());
    text.replace("\r\n", "\n")
}

#[test]
fn vba_source_agrees() {
    let export = root().join("vba").join("export");
    let src = cp932(&export.join("記録.bas"));
    assert!(src.contains(&format!("WS.Range(\"A1:E{}\").Sort", flt_core::file_list::SORT_LIMIT_ROWS)));
    assert!(src.contains(&format!("MsgBox \"{}\"", folder_input::MESSAGE_MISSING)));
    assert!(!src.contains("Option Explicit"), "移植計画 Q1");
    let re = regex::Regex::new(r#"Case UF\.OB(\w+):\s+strF = "(.+?)""#).unwrap();
    let found: Vec<(String, String)> = re.captures_iter(&src).map(|c| (c[1].to_string(), c[2].to_string())).collect();
    assert_eq!(found, [("A", "A班"), ("B", "B班"), ("C", "C班"), ("D", "D班"), ("HIRU", "日勤")].map(|(a, b)| (a.to_string(), b.to_string())));
    for name in ["記録.bas", "全角文字を半角文字に.bas", "UF.frm"] {
        assert!(!cp932(&export.join(name)).contains("ListFilesInFolder"), "移植計画 Q6");
    }
    // 全角→半角: VBA の ConvertZenkakuToHankaku の Select Case をソースから読んで、同じ表を作る
    let zen = cp932(&export.join("全角文字を半角文字に.bas"));
    let body = &zen[zen.find("Private Function ConvertZenkakuToHankaku").unwrap()..];
    let body = &body[..body.find("End Function").unwrap()];
    let mut table = std::collections::BTreeMap::new();
    for c in regex::Regex::new(r"Case (\d+) To (\d+).*\n.*asciiCode - \d+ \+ (\d+)").unwrap().captures_iter(body) {
        let (lo, hi, base): (u32, u32, u32) = (c[1].parse().unwrap(), c[2].parse().unwrap(), c[3].parse().unwrap());
        for code in lo..=hi {
            table.insert(code, code - lo + base);
        }
    }
    table.insert(12288, 0x20);
    for c in regex::Regex::new(r#"Case (\d+): result = result & "(.)""#).unwrap().captures_iter(body) {
        table.insert(c[1].parse().unwrap(), c[2].chars().next().unwrap() as u32);
    }
    for c in regex::Regex::new(r"Case (\d+): result = result & Chr\(34\)").unwrap().captures_iter(body) {
        table.insert(c[1].parse().unwrap(), 34);
    }
    let pairs: Vec<(u32, u32)> = table.into_iter().collect();
    assert_eq!(pairs.len(), 95);
    assert_eq!(pairs, flt_core::halfwidth::table(), "VBA の表と同じ");
    // フォームの表記
    let frx = std::fs::read(export.join("UF.frx")).unwrap();
    assert!(frx.windows(17).any(|w| w == b"ThisWorkbook.Path"));
    let mut texts = String::new();
    for start in [0, 1] {
        let units: Vec<u16> = frx[start..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        texts.push_str(&String::from_utf16_lossy(&units));
    }
    for caption in ["ファイル名取得", "ファイル名変換", "PDF作成", "全角を半角に", "全角数字 → 半角数字", "ﾌｫﾙﾀﾞも対象"] {
        assert!(texts.contains(caption), "{caption}");
    }
}

/// 画面の割合(VER1.6.2): 結果:操作 = 6:4、操作は 360px より狭くしない
#[test]
fn layout_is_six_to_four() {
    let css = std::fs::read_to_string(root().join("web/static/css/app.css")).unwrap();
    let m = regex::Regex::new(r"\.work\{[^}]*grid-template-columns:([^;}]*)").unwrap().captures(&css).unwrap();
    assert_eq!(m[1].trim(), "minmax(0,3fr) minmax(360px,2fr)");
}

#[test]
fn print_sheet_is_inside_the_printable_area() {
    let css = std::fs::read_to_string(root().join("web/static/css/app.css")).unwrap();
    let css = regex::Regex::new(r"(?s)/\*.*?\*/").unwrap().replace_all(&css, "").into_owned();
    let pages: Vec<&str> = regex::Regex::new(r"@page\s*\{([^}]*)\}").unwrap().captures_iter(&css).map(|c| c.get(1).unwrap().as_str()).collect();
    assert_eq!(pages.len(), 1, "{pages:?}");
    assert!(regex::Regex::new(r"size\s*:\s*A4 portrait").unwrap().is_match(pages[0]));
    assert!(regex::Regex::new(r"margin\s*:\s*0\s*(;|$)").unwrap().is_match(pages[0]));
    let start = css.find("@media print{").unwrap();
    let block = &css[start..];
    let rule = regex::Regex::new(r"(?:^|[}\s])\.print-sheet\s*\{([^}]*)\}").unwrap().captures(block).unwrap()[1].to_string();
    let pad: f64 = regex::Regex::new(r"padding\s*:\s*([\d.]+)mm").unwrap().captures(&rule).unwrap()[1].parse().unwrap();
    assert!(pad >= 5.0, "紙の端から 5mm 以上");
    assert!(rule.contains("box-decoration-break:clone") && rule.contains("-webkit-box-decoration-break:clone"));
    assert!(rule.contains("print-color-adjust:exact"));
    assert!(!regex::Regex::new(r"@(top|bottom)-(left|center|right)").unwrap().is_match(&css));
}

#[test]
fn launch_files_are_cp932_crlf_and_call_the_exe() {
    for name in ["Start.vbs", "start.bat", "stop.bat", "launcher_check.bat", "launcher_stop.bat"] {
        let raw = std::fs::read(root().join(name)).unwrap();
        let text = cp932(&root().join(name));
        assert!(std::str::from_utf8(&raw).is_err(), "{name}: UTF-8 で保存し直していない");
        let lf_only = raw.windows(2).filter(|w| w[1] == b'\n' && w[0] != b'\r').count() + usize::from(raw.first() == Some(&b'\n'));
        assert_eq!(lf_only, 0, "{name}: CRLF");
        assert!(text.contains("ファイル名一覧取得.exe") && text.contains("FileListTool.exe"), "{name}: exe を呼ぶ");
        assert!(!text.to_lowercase().contains("pythonw") && !text.contains(".py\"") && !text.to_lowercase().contains("python.exe"), "{name}: Python を使わない");
        if name.ends_with(".bat") {
            let head = &raw[..raw.windows(8).position(|w| w == b"chcp 932").unwrap()];
            assert!(head.iter().all(|b| *b < 0x80), "{name}: chcp の前は ASCII");
        }
    }
    let t = |n: &str| cp932(&root().join(n));
    assert!(t("Start.vbs").contains("--browser\", 0, False"));
    assert!(t("launcher_check.bat").contains("start \"\" /b /wait \"%EXE%\" --status --text") && !t("launcher_check.bat").contains("pause"));
    assert!(t("launcher_stop.bat").contains("--stop %*") && t("stop.bat").contains("--stop %*"));
    assert!(t("start.bat").contains("--browser --console %*"));
}

#[test]
fn compare_with_vba_csv() {
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("A班");
    std::fs::create_dir_all(&dir).unwrap();
    let stamp = chrono::NaiveDateTime::parse_from_str("2026-10-01 08:30:15", "%Y-%m-%d %H:%M:%S").unwrap();
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(stamp.and_local_timezone(Local).unwrap().timestamp() as u64);
    for n in ["手順書.pdf", "12-1_b.pdf", "6-4_手順_改.pdf", "6-1_a.pdf"] {
        std::fs::write(dir.join(n), "x").unwrap();
        std::fs::File::options().write(true).open(dir.join(n)).unwrap().set_modified(t).unwrap();
    }
    // VBA が作るはずの一覧(手で書いた)。_ が2つの名前は空行で、空欄キーの組の中で元の順
    let order: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    let d = "2026/10/01 08:30:15";
    let mut rows = vec![vec!["6-1", "a", d, "pdf"], vec!["12-1", "b", d, "pdf"]];
    for n in order.iter().filter(|n| *n == "手順書.pdf" || *n == "6-4_手順_改.pdf") {
        rows.push(if n == "手順書.pdf" { vec!["", "手順書", d, "pdf"] } else { vec!["", "", "", ""] });
    }
    let write = |rows: &Vec<Vec<&str>>| {
        let csv = tmp.path().join("一覧_照合用.csv");
        let mut f = std::fs::File::create(&csv).unwrap();
        f.write_all(&[0xEF, 0xBB, 0xBF]).unwrap();
        writeln!(f, "行,文書番号,名称,更新日時,拡張子").unwrap();
        for (i, r) in rows.iter().enumerate() {
            writeln!(f, "{},{}", i + 1, r.join(",")).unwrap();
        }
        csv
    };
    let (out, code) = flt_core::compare_vba::run(&write(&rows), &dir);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("すべて一致") && out.contains("6-4_手順_改.pdf → 文書番号「6-4」 名称「手順_改」"), "{out}");
    rows[0][1] = "45293";
    let (out, code) = flt_core::compare_vba::run(&write(&rows), &dir);
    assert_eq!(code, 1);
    assert!(out.contains("1 行目 title"), "{out}");
}

/// 画面の JS(コピーの中身・印刷の紙面)。node があるときだけ(Windows の Actions には入っている)
#[test]
fn js_modules_with_node() {
    let Ok(out) = std::process::Command::new("node").arg("--version").output() else {
        eprintln!("node が無いので JS の確かめは飛ばします");
        return;
    };
    assert!(out.status.success());
    let run = |name: &str| -> Value {
        let o = std::process::Command::new("node").arg(root().join("tests/js").join(name)).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice(&o.stdout).unwrap()
    };
    let c = run("copytable_check.mjs");
    let tsv: Vec<&str> = c["tsv"].as_str().unwrap().split("\r\n").collect();
    assert_eq!(tsv[0], "文書番号\t名称\t更新日時\t拡張子");
    assert_eq!(tsv[1], "6-1\t梱包手順書\t2026/10/15 14:56\txlsx");
    assert_eq!(tsv[3], "\t手順書一覧\t2026/10/15 14:56\tdocx");
    assert_eq!(tsv[4], "x\tタブ と改行 が入った名前\t\t");
    let html = c["html"].as_str().unwrap();
    assert!(html.contains("<td style=\"mso-number-format:'\\@'\">6-1</td>") && html.contains("A&amp;B &lt;改&gt;"));
    assert_eq!(html.matches("<tr>").count(), 5);
    let folders: Vec<&str> = c["folderTsv"].as_str().unwrap().split("\r\n").collect();
    assert_eq!(folders[0], "文書番号\t名称\t更新日時");
    assert!(!c["folderHtml"].as_str().unwrap().contains("拡張子"));
    let p = run("printsheet_check.mjs");
    let normal = p["normal"].as_str().unwrap();
    assert!(normal.contains("<h1>A班 の一覧</h1>") && normal.contains("A&amp;B &lt;改&gt;") && !normal.contains("<改>"));
    assert!(p["stale"].as_str().unwrap().contains("ファイル名を直しました"));
    assert!(p["empty"].as_str().unwrap().contains("印刷する一覧がありません"));
    assert!(p["folders"].as_str().unwrap().contains("<h1>A班 のフォルダ一覧</h1>"));
}

/// 版は Cargo.toml(ワークスペース)だけで決める。ほかの所に版を書き足していない
#[test]
fn version_is_decided_in_one_place() {
    let read = |f: &str| std::fs::read_to_string(root().join(f)).unwrap();
    assert!(read("Cargo.toml").contains(&format!("version = \"{}\"", flt_core::app_config::VERSION)));
    for json in ["config/app.json", "src-tauri/tauri.conf.json"] {
        let v: Value = serde_json::from_str(&read(json)).unwrap();
        assert!(v.get("version").is_none(), "{json}");
    }
    for toml in ["src-tauri/Cargo.toml", "core/Cargo.toml"] {
        assert!(read(toml).lines().any(|l| l == "version.workspace = true"), "{toml}");
    }
}
