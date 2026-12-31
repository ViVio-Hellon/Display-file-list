"""いまの Python の答えを見本として固める(Rust 移行台帳 段 3)。

    python tests/golden/make_api_golden.py        → tests/golden/python_answers.json

Python を取り除いたあとは、この台本は消し、作った JSON だけを残す(Rust の試験が読む)。

【2つに分ける】
pure  … ファイルも時計も触らない計算(Val・全角→半角・名前の分け方・並べ替え・計画・出来事の決まり)。
        入力の順まで決めて渡すので、答えの並びもそのまま比べる
api   … 決めたフォルダの木に対する要求と応答・そのあとのディスクと記録。フォルダを読む順は
        OS(ファイルシステム)が決めるので、比べるときは一覧の行・計画の件を名前で並べ直す
        (並べ替えの決まりそのものは pure の build_rows で比べる)
"""
from __future__ import annotations

import json
import os
import random
import re
import sys
import tempfile
from datetime import date, datetime
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
OUT = Path(__file__).resolve().parent / "python_answers.json"


# ======================================================================
# pure
# ======================================================================
VAL_INPUTS = ["", "6", "6-1", "007", "12", "6a", " 1 2", "\t3\n4", "1e3", "1E-2", "1.5", ".5", "5.", "-3", "+4",
              "&H10", "&hFF", "&HFFFF", "&H8000", "&H7FFF", "&H10000", "&HFFFFFFFF", "&H80000000", "&O17", "&o777",
              "&H", "&HZ", "&O8", "1D2", "1d+2", "abc", "-", ".", "1.2.3", "１２", "１２-3", "0", "00", "0-1",
              "1e", "1e+", "2.5e1", "999999999999999", "1e15", "1e16", "123456789012345678", "-0", "3 . 5"]

HALF_INPUTS = ["", "ＡＢＣ", "１２-３_ＡＢＣ.txt", "全角　空白", "！～", "〜−￥ｱｲ", "ａｂｃＸＹＺ", "abc", "Ａ／Ｂ＼Ｃ：＊？＂＜＞｜",
               "ＡＡＡ", "日本語のまま"]

NAME_INPUTS = ["6-4-2-3_新５点バキューム作業.pdf", "12-1_手順書.v2.xlsx", "6-1_手順書", "abc_手順.pdf", "手順書一覧.docx",
               "a.txt.txt", "6-4_手順_改.pdf", "abc_", "abc_.pdf", "_手順.pdf", "noext", ".hidden", "１２-3_全角.pdf",
               "&H10_十六進.txt", "1e3_指数.txt", " 1 2_空白.txt", "0-1_零.txt", "-3_負.txt", "6-1_.", "x.", ".",
               "a..b", "6_a.b.c", "6__x.txt", "6_x_y_z.txt", "ab.cd_ef.gh", "1.5_小数.txt"]

FOLDER_NAMES = ["6-1_梱包手順", "6-4_手順_改", "20260123_梱包班休憩所共有PC", "99.生産管理課　土曜日出勤者", "12-1_手順書.v2",
                "2026年2月6日 資材倉庫", "abc_", "_写真", "１２-3_全角", "noname", "0_零"]

CLEAN_INPUTS = ["", "   ", "C:\\現場\\A班", "\"C:\\現場\\A班\"", "  \"C:\\現場\\A班\"  ", "“C:\\現場”", "「C:\\現場」",
                "'C:\\a'", "\u3000C:\\a\u3000", "file:///C:/%E7%8F%BE%E5%A0%B4/A", "file://server/share/%E7%8F%BE",
                "FILE:///C:/a", "file:///home/u/x", "\"\"C:\\a\"\"", "\\\\server\\share\\A班", "/home/u/x/"]


def pure_answers() -> dict:
    from app.services import file_list_service as fls
    from app.services import folder_input, halfwidth, rename_service, vba_compat

    out: dict = {}
    out["val"] = [{"in": s, "out": vba_compat.val(s), "is_int": isinstance(vba_compat.val(s), int)} for s in VAL_INPUTS]
    out["halfwidth"] = [{"in": s, "out": halfwidth.to_halfwidth(s), "changed": halfwidth.changed_chars(s)} for s in HALF_INPUTS]
    out["halfwidth_table"] = sorted([k, v] for k, v in halfwidth.TABLE.items())

    def parsed(p):
        return {"key": p.sort_key, "doc_no": p.doc_no, "title": p.title, "ext": p.ext, "note": p.note,
                "blank_row": p.blank_row}

    names = []
    for n in NAME_INPUTS:
        row = {"in": n, "fixed": parsed(fls.parse_name(n))}
        try:
            row["strict"] = parsed(fls.parse_name(n, strict_vba=True))
        except fls.VbaWouldStop:
            row["strict"] = "error"
        names.append(row)
    out["parse_name"] = names
    out["parse_folder_name"] = [{"in": n, "out": parsed(fls.parse_folder_name(n))} for n in FOLDER_NAMES]

    # 並べ替え: 読んだ順を決めて渡す
    stamp = datetime(2026, 10, 15, 14, 56, 7)
    orders = [
        ["b", "10-1_x", "2-1_y", "a", "6-4_p", "6-1_q", "&H10_h", "1e3_e", "abc_", "-3_m", "0-1_z"],
        ["6-1_手順.pdf", "6-1_手順.xlsx", "6-1_別.pdf", "x", "6-1_最後.pdf"],
    ]
    many = [f"{(i * 37) % 400}-1_x{i}.pdf" for i in range(320)] + ["z.txt"]
    orders.append(many)
    sorts = []
    for entries in orders:
        rows = fls.build_rows([(n, stamp) for n in entries])
        sorts.append({"in": entries, "files": [r.file_name for r in rows]})
        rows = fls.build_folder_rows([(n, stamp) for n in entries])
        sorts[-1]["folders"] = [r.file_name for r in rows]
    out["build_rows"] = sorts
    out["format_modified"] = [[str(d), fls.format_modified(d)] for d in
                              (datetime(2026, 1, 2, 8, 5), datetime(2026, 10, 15, 14, 56, 59), datetime(2026, 12, 31, 0, 0))]

    out["clean"] = [{"in": s, "out": folder_input.clean(s)} for s in CLEAN_INPUTS]

    # 計画: 読んだ順と比べ方(大文字小文字)を決めて渡す
    plans = []
    plan_cases = [
        {"files": ["Ａ.txt", "Ｂ.txt", "B.txt", "ｂ.txt", "ok.txt", "Ｃ／Ｄ.txt", "末尾．", "ＣＯＮ.txt", "ＡＵＸ", "ｌｐｔ１.log",
                   "Ｘ", "X_1", "Ｘ．ｔｘｔ", "x.txt"],
         "dirs": ["Ｆ", "F", "Ｇ", "Ｈ", "ok", "Ｂ．ｔｘｔ"], "rename_folders": True},
        {"files": ["Ａ.txt", "A.txt", "A_1.txt", "Ａ.TXT"], "dirs": [], "rename_folders": False},
        {"files": ["Ａ", "A", "A_1"], "dirs": ["Ａ_2"], "rename_folders": True},
        {"files": ["１２-３_ＡＢＣ.txt", "全角　空白.txt"], "dirs": ["ＤＩＲ"], "rename_folders": False},
    ]
    for case in plan_cases:
        for fold_name, fold in (("plain", lambda s: s), ("casefold", str.casefold)):
            with mock.patch.object(rename_service, "_listing", return_value=(case["files"], case["dirs"])), \
                    mock.patch.object(Path, "is_dir", return_value=True):
                p = rename_service.plan(Path("/現場/直す"), rename_folders=case["rename_folders"], fold=fold)
            plans.append({**case, "fold": fold_name, "folder": "/現場/直す", "plan": rename_service.plan_to_dict(p)})
    out["plans"] = plans
    out["name_problem"] = [[n, rename_service.name_problem(n)] for n in
                           ["ok.txt", "a/b", "a\\b:c", "x ", "x.", "con", "CON.txt", "com1.log", "COM10", "lpt9", "aux.x.y", "prn"]]
    out["plan_id"] = []
    for folder, rf, items in [("C:\\現場\\A班", False, []), ("/x", True, [["file", "Ａ", "A", "rename"]]),
                              ("\\\\s\\共有", True, [["file", "Ａ", "A_1", "numbered"], ["folder", "Ｂ", "", "fail"]])]:
        p = rename_service.RenamePlan(folder=folder, rename_folders=rf,
                                      items=[rename_service.RenameItem(kind=k, old=o, converted="", new=n, status=s)
                                             for k, o, n, s in items])
        out["plan_id"].append({"folder": folder, "rename_folders": rf, "items": items, "plan_id": rename_service._plan_id(p)})

    out["events"] = event_rule_answers()
    return out


def event_rule_answers() -> dict:
    from app.core import event_rules as rule
    out: dict = {}
    out["summarize_input"] = []
    for data in [{"folder": "C:\\a", "rename_folders": False}, {"password": "x", "token": "", "a": {"secret_key": 1}},
                 {"a": "  ", "b": None, "c": [], "d": [1, 2], "e": "x  y\nz"}, {"long": "あ" * 250},
                 {f"k{i}": i for i in range(45)}, {"l": list(range(13))}, {"n": {"a": {"b": {"c": {"d": 1}}}}},
                 [1, "x"], "単独", {"t": True, "f": 0.5}, {"パスワード": "p", "合言葉x": ""}]:
        out["summarize_input"].append({"in": data, "out": rule.summarize_input(data)})
    out["label_of"] = [[m, p, rule.label_of(m, p)] for m, p in
                       [("GET", "/"), ("GET", "/logs"), ("GET", "/logs/x"), ("GET", "/api/filelist"), ("POST", "/api/rename/run"),
                        ("POST", "/api/log/settings"), ("POST", "/api/log/csv"), ("POST", "/api/log/client"),
                        ("GET", "/api/state"), ("post", "/api/shutdown"), ("PUT", "/x"), ("", "")]]
    out["should_record"] = [[m, p, s, q, rule.should_record(m, p, s, quiet=q)] for m, p, s, q in
                            [("GET", "/", 200, False), ("GET", "/api/health", 200, False), ("GET", "/api/filelist", 200, False),
                             ("GET", "/api/state", 200, False), ("GET", "/api/state", 403, False), ("GET", "/favicon.ico", 404, False),
                             ("GET", "/favicon.ico", 500, False), ("POST", "/api/log/settings", 200, False),
                             ("POST", "/api/log/csv", 200, False), ("POST", "/api/rename/run", 200, False),
                             ("POST", "/api/rename/run", 200, True), ("GET", "/static/js/app.js", 200, False),
                             ("GET", "/logs", 200, False), ("POST", "/api/alive", 200, False), ("HEAD", "/", 200, False),
                             ("GET", "/api/log/events", 200, False)]]
    out["kind_of_status"] = [[s, rule.kind_of_status(s)] for s in (200, 302, 400, 404, 409, 422, 499, 500, 503)]
    at = datetime(2026, 10, 16, 9, 12, 1, 234567)
    made = [
        rule.make(rule.KIND_OP, at=at, id="O1016-0912-AAA", action="GET /api/filelist", status=200, terminal="PC-1",
                  input={"folder": "C:\\x"}, tab="t1", screen="/"),
        rule.make(rule.KIND_REFUSED, at=datetime(2026, 10, 16, 9, 12, 5), id="R1016-0912-BBB", action="GET /api/filelist",
                  status=422, message="指定のフォルダは存在しません。", terminal="PC-1", tab="t1"),
        rule.make(rule.KIND_ERROR, at=datetime(2026, 10, 16, 9, 13, 0), id="E1016-0913-CCC", action="POST /api/rename/run",
                  status=500, message="思わぬエラーが起きました(エラー番号 E1016-0913-CCC)。", cause="ValueError: x",
                  where="app/a.py:3 (f)", terminal="PC-1", tab="t1", trace="T" * 9000, logger="server.app", version="2.0.0"),
        rule.make(rule.KIND_INFO, at=datetime(2026, 10, 16, 9, 14, 0), id="I1016-0914-DDD", message="起動しました", terminal="PC-1"),
        rule.make(rule.KIND_WARN, at=datetime(2026, 10, 16, 9, 50, 0), id="W1016-0950-EEE", message="書けません", terminal="PC-2"),
        rule.make(rule.KIND_CLIENT, at=datetime(2026, 10, 16, 8, 0, 0), id="C1016-0800-FFF", message="m" * 600, terminal="PC-1",
                  tab="t2", crumbs=["a", "b"], label="画面のエラー"),
    ]
    out["make"] = made
    out["select"] = {
        "errors": [r["id"] for r in rule.select(made)],
        "problems": [r["id"] for r in rule.select(made, scope="problems")],
        "all_pc1": [r["id"] for r in rule.select(made, scope="all", terminal="PC-1")],
        "text": [r["id"] for r in rule.select(made, scope="all", text="存在")],
        "bad_scope_limit": [r["id"] for r in rule.select(made, scope="x", limit=1)],
    }
    out["timeline"] = {r["id"]: [x["id"] for x in rule.timeline(made, r)] for r in made}
    note = {"whys": ["a", "b"], "measure": "m", "status": "doing", "by": "x", "at": "2026-10-16T10:00:00", "terminal": "PC-1"}
    out["sheet"] = [rule.sheet(made[2], rule.timeline(made, made[2]), note), rule.sheet(made[1], [made[1]])]
    out["step_text"] = [rule.step_text(r) for r in made]
    out["csv_row"] = [rule.csv_row(made[2], note), rule.csv_row(made[0])]
    out["list_row"] = [rule.list_row(made[2], note), rule.list_row(made[5])]
    out["clean_analysis"] = [rule.clean_analysis(b) for b in
                             [{}, {"whys": ["  x  ", "y" * 500, "a", "b", "c", "d"], "status": "done", "by": "b" * 50, "measure": 3},
                              {"status": "bogus"}]]
    out["new_id"] = rule.new_id(rule.KIND_REFUSED, at, random.Random(7))
    out["new_id_alphabet"] = rule._ALPHABET
    return out


# ======================================================================
# api
# ======================================================================
MTIME = datetime(2026, 10, 15, 14, 56, 7).timestamp()

TREE = {
    "A班": ["6-1_梱包手順書.xlsx", "007-1_検査要領.pdf", "12-1_手順書.v2.xlsx", "手順書一覧.docx", "6-4_手順_改.pdf", "abc_",
            "a.txt.txt", "１２-3_全角.pdf", ".hidden"],
    "A班/3-1_写真/": [],
    "A班/99.生産管理課 土曜日出勤者/": [],
    "A班/xyz_/": [],
    "空": [],
    "直す": ["１２-３_ＡＢＣ.txt", "Ａ／Ｂ_作業.pdf", "ok.txt", "Ｚ.txt", "Ｃ.txt"],
    "直す/ＤＩＲ/": [],
}


def build_tree(base: Path) -> None:
    for key, files in TREE.items():
        folder = base / key.rstrip("/")
        folder.mkdir(parents=True, exist_ok=True)
        for name in files:
            p = folder / name
            p.write_text("x", encoding="utf-8")
            os.utime(p, (MTIME, MTIME))
    for key in TREE:
        folder = base / key.rstrip("/")
        os.utime(folder, (MTIME, MTIME))


def api_answers() -> dict:
    tmp = Path(tempfile.mkdtemp(prefix="flt-golden-"))
    base, local = tmp / "work", tmp / "local"
    build_tree(base)
    os.environ["FILELIST_TOOL_LOCAL_DIR"] = str(local)
    from app.application import App
    from app.core import event_log
    from app.web import Request
    from app.core import logging_setup
    logging_setup.setup()                     # 本番の起動と同じく文字のログを組む(text_dir が入る)
    event_log.install()

    app = App(port=8753, token="TK")
    app.state.ready = True
    host = "127.0.0.1:8753"
    steps = []

    def call(name, method, target, body=None, headers=None, token=True):
        h = {"Host": host, "X-Tab": "tab1", "X-Screen": "/"}
        if token:
            h["X-Tool-Token"] = "TK"
        h.update(headers or {})
        raw = json.dumps(body, ensure_ascii=False).encode("utf-8") if body is not None else b""
        resp = app.handle(Request.build(method, target, h, raw))
        is_json = resp.content_type.startswith("application/json")
        entry = {"name": name, "method": method, "target": target, "body": body, "headers": headers or {}, "token": token,
                 "status": resp.status, "content_type": resp.content_type,
                 "response_headers": dict(resp.headers)}
        if is_json:
            entry["json"] = json.loads(resp.body)
        else:
            text = resp.body.decode("utf-8", "replace")
            entry["text_has"] = [s for s in ("<!doctype html>", 'content="TK"', "{{", "ページがありません", "思わぬエラー",
                                             "起動しています") if s.lower() in text.lower()]
        steps.append(entry)
        event_log.flush(2.0)
        return entry

    q = lambda p: str(base / p)  # noqa: E731
    from urllib.parse import quote
    call("state_first", "GET", "/api/state")
    call("list_files", "GET", "/api/filelist?folder=" + quote('"' + q("A班") + '"'))
    call("list_folders", "GET", "/api/filelist?target=folders&folder=" + quote(q("A班")))
    call("state_after", "GET", "/api/state")
    call("list_empty", "GET", "/api/filelist?folder=" + quote(q("空")))
    call("list_missing", "GET", "/api/filelist?folder=" + quote(q("無い")))
    call("list_relative", "GET", "/api/filelist?folder=A%E7%8F%AD")
    call("list_blank", "GET", "/api/filelist?folder=")
    call("list_is_file", "GET", "/api/filelist?folder=" + quote(q("A班/a.txt.txt")))
    call("list_bad_target", "GET", "/api/filelist?target=both&folder=" + quote(q("A班")))
    call("bad_host", "GET", "/api/state", headers={"Host": "evil.example"})
    call("no_token", "GET", "/api/state", token=False)
    call("wrong_token", "GET", "/api/state", headers={"X-Tool-Token": "ü"})
    call("query_token", "GET", "/api/state?t=TK", token=False)
    call("cross_site", "GET", "/api/state", headers={"Sec-Fetch-Site": "cross-site"})
    call("health_no_token", "GET", "/api/health", token=False)
    call("not_found_api", "GET", "/api/nothing")
    call("not_found_page", "GET", "/nothing")
    call("method_not_allowed", "GET", "/api/rename/preview")
    call("static_escape", "GET", "/static/../application.py")
    call("static_ok", "GET", "/static/js/app.js")
    call("index", "GET", "/")
    call("logs_page", "GET", "/logs")
    call("loading_page", "GET", "/loading")
    call("alive", "POST", "/api/alive")
    call("bye", "POST", "/api/bye")
    call("bad_json", "POST", "/api/rename/preview", body=None, headers={"Content-Type": "application/json"})
    call("preview_bad_field", "POST", "/api/rename/preview", {"folder": 3, "rename_folders": False})
    call("preview_bad_bool", "POST", "/api/rename/preview", {"folder": q("直す"), "rename_folders": "yes"})
    pv = call("preview", "POST", "/api/rename/preview", {"folder": q("直す"), "rename_folders": True})
    call("run_no_plan", "POST", "/api/rename/run", {"folder": q("直す"), "rename_folders": True, "plan_id": ""})
    (base / "直す" / "Ｃ.txt").rename(base / "直す" / "Ｃ２.txt")          # 下見のあとで中身が変わった
    call("run_changed", "POST", "/api/rename/run", {"folder": q("直す"), "rename_folders": True, "plan_id": pv["json"]["plan_id"]})
    pv2 = call("preview_again", "POST", "/api/rename/preview", {"folder": q("直す"), "rename_folders": True})
    call("run", "POST", "/api/rename/run", {"folder": q("直す"), "rename_folders": True, "plan_id": pv2["json"]["plan_id"]})
    disk = sorted(os.listdir(base / "直す"))
    app.state.begin("全角→半角リネーム")
    call("shutdown_busy", "POST", "/api/shutdown", {})
    app.state.end("全角→半角リネーム")
    call("log_settings_get", "GET", "/api/log/settings")
    call("log_settings_relative", "POST", "/api/log/settings", {"log_dir": "rel"})
    blocker = tmp / "blocker"
    blocker.write_text("x", encoding="utf-8")
    call("log_settings_unwritable", "POST", "/api/log/settings", {"log_dir": str(blocker / "sub")})
    call("client_error", "POST", "/api/log/client", {"message": "boom", "where": "app.js:1", "kind": "TypeError",
                                                       "stack": "s", "crumbs": ["c1", "c2"], "version": "9.9.9-画面", "screen": "/"})
    call("log_summary", "GET", "/api/log/summary")
    ev = call("log_events_all", "GET", "/api/log/events?scope=all")
    call("log_events_errors", "GET", "/api/log/events")
    call("log_events_bad_dates", "GET", "/api/log/events?start=x&end=y&scope=problems")
    refused = [r for r in ev["json"]["rows"] if r["kind"] == "refused"]
    rid = refused[-1]["id"] if refused else ""
    call("log_event", "GET", "/api/log/event?id=" + rid)
    call("log_event_missing", "GET", "/api/log/event?id=R0101-0000-ZZZ")
    call("log_analysis", "POST", "/api/log/event/analysis", {"id": rid, "whys": ["w1", "w2"], "measure": "m", "status": "doing", "by": "b"})
    call("log_event_after", "GET", "/api/log/event?id=" + rid)
    call("log_csv_empty", "POST", "/api/log/csv", {"scope": "errors", "q": "存在しない言葉"})
    csv = call("log_csv", "POST", "/api/log/csv", {"scope": "all"})
    csv_text = Path(csv["json"]["path"]).read_bytes().decode("utf-8-sig") if csv["status"] == 200 else ""
    newdir = tmp / "shared_logs"
    call("log_settings_set", "POST", "/api/log/settings", {"log_dir": '"' + str(newdir) + '"'})
    call("list_after_move", "GET", "/api/filelist?folder=" + quote(q("A班")))
    call("log_settings_clear", "POST", "/api/log/settings", {"log_dir": ""})
    event_log.flush(3.0)

    def files_of(folder: Path) -> dict:
        out = {}
        for p in sorted(folder.rglob("*")) if folder.exists() else []:
            if p.is_file() and p.suffix in (".jsonl", ".json"):
                rel = p.relative_to(folder).as_posix()
                lines = [json.loads(x) for x in p.read_text(encoding="utf-8").splitlines() if x.strip()] \
                    if p.suffix == ".jsonl" else json.loads(p.read_text(encoding="utf-8"))
                out[rel] = lines
        return out

    from app.core.event_log import safe_name, terminal_name
    data = {"steps": steps, "disk_after_run": disk, "csv_text": csv_text,
            "local_files": files_of(local / "logs"), "shared_files": files_of(newdir),
            "settings": json.loads((local / "cache" / "settings.json").read_text(encoding="utf-8")),
            "tree": TREE, "mtime": MTIME, "terminal": safe_name(terminal_name()),
            "roots": {"work": str(base), "local": str(local), "tmp": str(tmp)}}
    return data


def main() -> int:
    data = {"_説明": "いまの Python(VER2.0.0)の答え。tests/golden/make_api_golden.py で作った。Rust の試験がこれと比べる。"
                     "変わる値(時刻・番号・作業フォルダ・pid)は比べる前に置き換える。",
            "made_at": date.today().isoformat(), "python": sys.version.split()[0], "platform": sys.platform,
            "pure": pure_answers(), "api": api_answers()}
    OUT.write_text(json.dumps(data, ensure_ascii=False, indent=1, default=str) + "\n", encoding="utf-8")
    print(f"作りました: {OUT} ({OUT.stat().st_size} バイト)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
