//! いまの Python(VER2.0.0)の答え(`tests/golden/python_answers.json` の pure)と比べる。
//! 入力の順まで決めた計算なので、並びもそのまま比べる。

use chrono::NaiveDateTime;
use flt_core::{events, file_list, folder_input, halfwidth, rename, vba};
use serde_json::{json, Value};

fn golden() -> Value {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/golden/python_answers.json")).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["pure"].clone()
}

fn parsed(p: &file_list::ParsedName) -> Value {
    json!({"key": p.sort_key.map(|k| k.to_json()).unwrap_or(Value::Null), "doc_no": p.doc_no, "title": p.title, "ext": p.ext,
           "note": p.note, "blank_row": p.blank_row})
}

/// 数は 1 と 1.0 を同じとみなして比べる(Python の int / float と JSON の違い)
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).map(|w| same(v, w)).unwrap_or(false)),
        _ => a == b,
    }
}

#[track_caller]
fn check(what: &str, got: &Value, want: &Value) {
    assert!(same(got, want), "{what}\n  Rust:   {got}\n  Python: {want}");
}

#[test]
fn val_matches_python() {
    for case in golden()["val"].as_array().unwrap() {
        let got = vba::val(case["in"].as_str().unwrap());
        check(&format!("Val({:?})", case["in"]), &got.to_json(), &case["out"]);
        assert_eq!(matches!(got, vba::Num::Int(_)), case["is_int"].as_bool().unwrap(), "整数かどうか: {:?}", case["in"]);
    }
}

#[test]
fn halfwidth_matches_python() {
    let g = golden();
    for case in g["halfwidth"].as_array().unwrap() {
        let s = case["in"].as_str().unwrap();
        check(s, &json!(halfwidth::to_halfwidth(s)), &case["out"]);
        let changed: Vec<String> = halfwidth::changed_chars(s).iter().map(|c| c.to_string()).collect();
        check(s, &json!(changed), &case["changed"]);
    }
    let table: Vec<Value> = halfwidth::table().iter().map(|(a, b)| json!([a, b])).collect();
    check("表", &json!(table), &g["halfwidth_table"]);
}

#[test]
fn names_match_python() {
    let g = golden();
    for case in g["parse_name"].as_array().unwrap() {
        let n = case["in"].as_str().unwrap();
        check(&format!("{n} 直した版"), &parsed(&file_list::parse_name(n, false).unwrap()), &case["fixed"]);
        let strict = match file_list::parse_name(n, true) {
            Ok(p) => parsed(&p),
            Err(_) => json!("error"),
        };
        check(&format!("{n} VBA 互換"), &strict, &case["strict"]);
    }
    for case in g["parse_folder_name"].as_array().unwrap() {
        let n = case["in"].as_str().unwrap();
        check(n, &parsed(&file_list::parse_folder_name(n)), &case["out"]);
    }
}

#[test]
fn sorting_matches_python() {
    let stamp = NaiveDateTime::parse_from_str("2026-10-15 14:56:07", "%Y-%m-%d %H:%M:%S").unwrap();
    for case in golden()["build_rows"].as_array().unwrap() {
        let entries: Vec<(String, NaiveDateTime)> = case["in"].as_array().unwrap().iter().map(|n| (n.as_str().unwrap().to_string(), stamp)).collect();
        let files: Vec<String> = file_list::build_rows(&entries, false).unwrap().into_iter().map(|r| r.file_name).collect();
        check("ファイルの並び", &json!(files), &case["files"]);
        let folders: Vec<String> = file_list::build_folder_rows(&entries).into_iter().map(|r| r.file_name).collect();
        check("フォルダの並び", &json!(folders), &case["folders"]);
    }
    for case in golden()["format_modified"].as_array().unwrap() {
        let d = NaiveDateTime::parse_from_str(case[0].as_str().unwrap(), "%Y-%m-%d %H:%M:%S").unwrap();
        check("日時の見え方", &json!(file_list::format_modified(&d)), &case[1]);
    }
}

#[test]
fn clean_matches_python() {
    for case in golden()["clean"].as_array().unwrap() {
        let s = case["in"].as_str().unwrap();
        check(&format!("clean({s:?})"), &json!(folder_input::clean(s)), &case["out"]);
    }
}

#[test]
fn plans_match_python() {
    let g = golden();
    for case in g["plans"].as_array().unwrap() {
        let strs = |k: &str| -> Vec<String> { case[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect() };
        let fold: rename::Fold = if case["fold"] == "casefold" { rename::fold_casefold } else { rename::fold_plain };
        let p = rename::plan_from(case["folder"].as_str().unwrap(), &strs("files"), &strs("dirs"), case["rename_folders"].as_bool().unwrap(), fold);
        check(&format!("計画 {:?} {}", strs("files"), case["fold"]), &rename::plan_to_json(&p), &case["plan"]);
    }
    for case in g["name_problem"].as_array().unwrap() {
        check(case[0].as_str().unwrap(), &json!(rename::name_problem(case[0].as_str().unwrap())), &case[1]);
    }
    for case in g["plan_id"].as_array().unwrap() {
        let items = case["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                let k: &'static str = if i[0] == "file" { rename::KIND_FILE } else { rename::KIND_FOLDER };
                let st: &'static str = match i[3].as_str().unwrap() {
                    "rename" => rename::STATUS_RENAME,
                    "numbered" => rename::STATUS_NUMBERED,
                    _ => rename::STATUS_FAIL,
                };
                rename::Item { kind: k, old: i[1].as_str().unwrap().into(), converted: String::new(), new: i[2].as_str().unwrap().into(), status: st, reason: String::new() }
            })
            .collect();
        let p = rename::Plan { folder: case["folder"].as_str().unwrap().into(), rename_folders: case["rename_folders"].as_bool().unwrap(), items, plan_id: String::new() };
        check("計画の番号", &json!(rename::plan_id(&p)), &case["plan_id"]);
    }
}

#[test]
fn event_rules_match_python() {
    let g = golden()["events"].clone();
    for case in g["summarize_input"].as_array().unwrap() {
        check(&format!("要約 {}", case["in"]), &Value::Object(events::summarize_input(&case["in"])), &case["out"]);
    }
    for case in g["label_of"].as_array().unwrap() {
        check("呼び名", &json!(events::label_of(case[0].as_str().unwrap(), case[1].as_str().unwrap())), &case[2]);
    }
    for case in g["should_record"].as_array().unwrap() {
        let got = events::should_record(case[0].as_str().unwrap(), case[1].as_str().unwrap(), case[2].as_u64().unwrap() as u16, case[3].as_bool().unwrap());
        check(&format!("残すか {case}"), &json!(got), &case[4]);
    }
    for case in g["kind_of_status"].as_array().unwrap() {
        check("種類", &json!(events::kind_of_status(case[0].as_u64().unwrap() as u16)), &case[1]);
    }
    // 出来事1件の形: Python が作ったものの欄を渡して、同じものができるか
    let made: Vec<Value> = g["make"].as_array().unwrap().clone();
    for want in &made {
        let mut fields = events::Fields::new();
        for (k, v) in want.as_object().unwrap() {
            if !["id", "at", "kind"].contains(&k.as_str()) && v != &json!("") {
                fields.insert(k.clone(), v.clone());
            }
        }
        // make は message・trace を切り詰めるので、元の長さのものを渡す(Python の試験と同じ)
        let at = events::parse_at(want["at"].as_str().unwrap()).unwrap();
        let got = events::make(want["kind"].as_str().unwrap(), at, want["id"].as_str().unwrap(), fields);
        check(&format!("make {}", want["id"]), &got, want);
    }
    let ids = |v: Vec<Value>| json!(v.iter().map(|r| r["id"].clone()).collect::<Vec<_>>());
    let sel = &g["select"];
    check("select errors", &ids(events::select(&made, "errors", "", "", 500)), &sel["errors"]);
    check("select problems", &ids(events::select(&made, "problems", "", "", 500)), &sel["problems"]);
    check("select all PC-1", &ids(events::select(&made, "all", "PC-1", "", 500)), &sel["all_pc1"]);
    check("select text", &ids(events::select(&made, "all", "", "存在", 500)), &sel["text"]);
    check("select bad scope", &ids(events::select(&made, "x", "", "", 1)), &sel["bad_scope_limit"]);
    for rec in &made {
        let id = rec["id"].as_str().unwrap();
        check(&format!("timeline {id}"), &ids(events::timeline(&made, rec)), &g["timeline"][id]);
    }
    let note = json!({"whys": ["a", "b"], "measure": "m", "status": "doing", "by": "x", "at": "2026-10-16T10:00:00", "terminal": "PC-1"});
    check("sheet", &events::sheet(&made[2], &events::timeline(&made, &made[2]), Some(&note)), &g["sheet"][0]);
    check("sheet なぜなぜなし", &events::sheet(&made[1], &[made[1].clone()], None), &g["sheet"][1]);
    let steps: Vec<String> = made.iter().map(events::step_text).collect();
    check("step_text", &json!(steps), &g["step_text"]);
    check("csv_row", &json!(events::csv_row(&made[2], Some(&note))), &g["csv_row"][0]);
    check("csv_row なし", &json!(events::csv_row(&made[0], None)), &g["csv_row"][1]);
    check("list_row", &events::list_row(&made[2], Some(&note)), &g["list_row"][0]);
    check("list_row 画面", &events::list_row(&made[5], None), &g["list_row"][1]);
    let bodies = [json!({}), json!({"whys": ["  x  ", "y".repeat(500), "a", "b", "c", "d"], "status": "done", "by": "b".repeat(50), "measure": 3}), json!({"status": "bogus"})];
    let cleaned: Vec<Value> = bodies.iter().map(events::clean_analysis).collect();
    check("clean_analysis", &json!(cleaned), &g["clean_analysis"]);
    assert_eq!(g["new_id_alphabet"], events::ALPHABET);
    let id = events::new_id(events::KIND_REFUSED, NaiveDateTime::parse_from_str("2026-10-16 09:12:01", "%Y-%m-%d %H:%M:%S").unwrap());
    assert!(id.starts_with("R1016-0912-") && id.len() == 14, "{id}");
    assert!(id[11..].chars().all(|c| events::ALPHABET.contains(c)));
}
