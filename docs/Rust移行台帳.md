# Rust 移行台帳(ファイル名一覧取得 / app_id `nlm.file-list-tool`)

指示(2027-01-01 の確認表): このリポジトリのツールを**全部 Rust に切り替える**。最終成果物に Python を残さない。
ファイル名を直す処理は、**実行前に見せて確かめる流れ**と、**途中で止まったときの扱い**を変えない。

- 移す前の版: ブランチ `before-rust`(既定ブランチの先頭 `500e709` = VER2.0.0)。ほかに取り込まれていない作業のブランチは無かった
- 手本(読むだけ): `ViVio-Hellon/all-lines-graph-analysis`(`66825d5`)。契約の原本: `ViVio-Hellon/python-business-tools-launcher` の
  `docs/連携契約_v1.md`・`contract/contract_check.ps1`(写しは `docs/連携契約_v1.md`・`contract/`)

## 1. 進み具合

| 段 | 中身 | 状態 |
|---|---|---|
| 1 | `before-rust` を push | 済 |
| 2 | この台帳(機能・データ・外とのつながり) | 済(書き足していく) |
| 3 | Python の答えを見本として固める(`tests/golden/`) | 下の 4 |
| 4 | 小さい機能から Rust へ。見本と比べる | 下の 2 |
| 5 | Python を取り除く | 下の 2 |
| 6 | Windows の Actions(画面の操作・契約の確認・前の版のデータの引き継ぎ・Python の無い起動) | 下の 7 |

## 2. 機能の一覧と移し先

Python は約 5,100 行(試験を除く)。移し先は `core/`(業務の処理と振り分け。窓に依存しない)と `src-tauri/`(exe・窓)。

| # | 機能 | いまの Python | Rust の移し先 | 見本 |
|---|---|---|---|---|
| F1 | VBA `Val`(並べ替えキー) | `app/services/vba_compat.py` | `core/src/vba.rs` | `tests/golden/vba_cases.json`・`val` の表 |
| F2 | 全角→半角の表(95 文字) | `app/services/halfwidth.py` | `core/src/halfwidth.rs` | VBA ソースの表と照合 |
| F3 | パスの読み方(前後の `"`・`file:///`・相対は断る) | `app/services/folder_input.py` | `core/src/folder_input.rs` | 見本 |
| F4 | ファイル名一覧・フォルダ名一覧(分け方・先頭 300 件の並べ替え・表示の形) | `app/services/file_list_service.py` | `core/src/file_list.rs` | `vba_cases.json`・API の見本 |
| F5 | 全角→半角リネーム: **下見(計画)→ 実行**。実行の瞬間に読み直し、下見と違えば何も変えずに断る(409・新しい計画)。変える直前にも行き先を確かめる。1件ずつ続け、失敗はその件だけ | `app/services/rename_service.py`・`app/routes/rename.py` | `core/src/rename.rs` | API・ディスクの見本 |
| F6 | 最後に使ったパス・一覧の選択(ファイル / フォルダ)・ログの出力先 | `app/repositories/settings_repository.py` | `core/src/settings.rs` | `cache/settings.json`(形を変えない) |
| F7 | 出来事の記録(番号・残すもの・経過・なぜなぜシート・CSV・画面のエラー・古いものの片付け) | `app/core/event_rules.py`・`event_log.py`・`app/routes/logs.py` | `core/src/events.rs`・`core/src/event_store.rs` | jsonl の形・API の見本 |
| F8 | 文字のログ(launcher.log はこの端末、server / app は出力先。1MB × 5 世代) | `app/core/logging_setup.py` | `core/src/logging.rs` | 行の形 |
| F9 | 要求ごとの守り(Host・トークン・同一オリジン)・書く要求の直列化・予期しないエラーに番号 | `app/application.py`・`app/web.py` | `core/src/router.rs` | API の見本 |
| F10 | 画面(HTML/CSS/JS)・テンプレートの差し込み(`{{TOKEN}}` など) | `app/routes/pages.py` | `core/src/router.rs`(exe に埋め込む) | 画面そのものは変えない |
| F11 | 心拍・閉じた合図・終了(処理中は 409) | `app/routes/health.py`・`app/core/idle_exit.py` | `core/src/control.rs` | |
| F12 | ブラウザ版(127.0.0.1) | `server.py`・`start_app.py` | `core/src/web.rs`(Axum・**ポート0**) | |
| F13 | デスクトップ版(窓・ポートなし) | `src-tauri`(Rust)+ `bridge.py`(Python) | `src-tauri`(Rust だけ) | |
| F14 | 同時に動かさない(ブラウザ版 ⇔ デスクトップ版)・2つ目の起動 | `launch_guard.py`・`src-tauri` | `core/src/instance.rs` | |
| F15 | 状態・停止(stop.bat) | `process_manager.py` | `core/src/control.rs`(連携契約 v1 の `--status` / `--stop`) | |
| F16 | 配布フォルダを作る・アイコン・照合の道具 | `scripts/*.py` | Python を使わない形へ(下の 5) | |

## 3. データ(形を変えない・消さない)

| データ | 置き場所 | 形 | 扱い |
|---|---|---|---|
| 設定(最後のパス・選択・ログの出力先) | `%LOCALAPPDATA%\FileListTool\cache\settings.json` | JSON(`list_dir` `rename_dir` `log_dir` `list_target`) | 同じ場所・同じ鍵で読み書き。知らない鍵も消さない |
| 出来事 | ログの出力先(既定 `%LOCALAPPDATA%\FileListTool\logs`)の `出来事_YYYY-MM-DD_端末.jsonl` | 1行1件(欄は `event_rules.FIELDS`) | 同じ形で書く。前の版の行もそのまま読む。共有フォルダなら Python 版の端末と混ざっても読める |
| なぜなぜ | 同じ所の `なぜなぜ_端末.jsonl` | 1行が1回の保存 | 同上 |
| CSV(書き出し) | 出力先の `書き出し\エラー一覧_日時.csv` | UTF-8(BOM つき)・CRLF | 同じ |
| 文字のログ | `logs\launcher.log`、出力先の `server(_端末).log`・`app(_端末).log` | 1行の形 `日時 段階 [pid] 名前: 文` | 同じ形 |
| 起動中の印 | `runtime\`(Python 版: `instance.lock`・`desktop.json`・`desktop.lock`・`startup.gate`) | | Rust 版は契約の `state.json`・`stop_request.json`・`stop_reply.json` と OS の錠。**前の版の印が生きていれば「前の版が動いている」として起動しない**(下の 6) |
| 画面のタブの印 | `sessionStorage`(`filelist-tab`) | | タブごとの印だけ。**localStorage は使っていない**ので、ポートが変わっても消えて困る値は無い |

## 4. 見本(段 3)

`tests/golden/` に置く。Python を取り除いたあとも見本(JSON)は残し、Rust の試験が読む。

| 見本 | 中身 | 作り方 |
|---|---|---|
| `vba_cases.json` | VBA のコードから手で書いた一覧の正解(前からある) | そのまま |
| `api_cases.json` | 決めた並びのフォルダ(名前・更新日時を固定)に対する要求と応答の本文、そのあとのディスク・設定・出来事の中身 | いまの Python(`App.handle`)で作る(`tests/golden/make_api_golden.py`。段 5 で消す) |
| `val_cases.json`・`halfwidth_cases.json`・`plan_ids.json` | `Val`・全角→半角・計画番号を Python で計算した表 | 同上 |

変わる値(時刻・番号・作業フォルダの場所・pid)は、比べる前に印(`<AT>` など)に置き換える。置き換え方は Python と Rust で同じにする。

## 5. 決めたこと(理由)

| # | 決めたこと | 理由 |
|---|---|---|
| D1 | exe は1つ(`FileListTool.exe`、配るときは `ファイル名一覧取得.exe`)。窓は Tauri、`--browser` は Axum で 127.0.0.1 のポート0 | 指示・契約 §2・§4 |
| D2 | 画面の HTML・CSS・JS は変えずに exe に埋め込む。置き場所を `app/static`・`app/templates` から `web/` へ移す(URL は `/static/…` のまま) | 指示。Python の `app/` を消すため |
| D3 | stop.bat の終了コードを契約に合わせる: 処理中で止めないのは **3**(前は 2)。止めた・もともと動いていないは 0、失敗は 1 | 契約 §6。ランチャーが 0 / 3 / 1 で読む |
| D4 | 画面からの「心拍」(`/api/alive`)・「閉じた合図」(`/api/bye`)を、契約の「画面がある・閉じた」の知らせとして使う。JS は変えない | 指示(JS はそのまま)。今の画面がすでに送っている |
| D5 | ブラウザ版の自動終了はいまの決まりのまま(心拍が 90 秒途切れたら・閉じた合図から 8 秒。処理中は終わらない。一度も画面がつながっていなければ終わらない)。**スリープ中の時間は数えない**を足す | いまの動きを変えない。契約 §6 |
| D6 | 「保存していない変更」はこのツールに無い(下見の計画は保存物ではない)。止めない理由は「リネームの途中」だけ | いまの `/api/shutdown` の 409 と同じ |
| D7 | ブラウザ版の待機画面(`/loading`)は残す(道として)。Rust 版は待ち受けを始めた時点で準備ができているので、起動では `/` を開く | 自分自身への接続の確かめは、ポート0の待ち受けを始めた時点で済む |
| D8 | 端末の名前は Python の `socket.gethostname()` と同じ取り方 | 出来事・ログのファイル名に入る。前の版と同じファイルに続けて書くため |
| D9 | 版は 3.0.0(Python を使わない版) | |
| D10 | Linux での開発用の置き場所は Python と同じ(`XDG_STATE_HOME` か `~/.local/state`) | 試験の置き場所を同じに読むため |

## 6. 前の版からの引き継ぎ

- 設定・出来事・なぜなぜ・ログは**同じ置き場所・同じ形**なので、入れ替えるだけで続きから使える(移す作業は要らない)
- 前の版(Python)のブラウザ版・デスクトップ版が**動いたまま**新しい exe を起こしたときは、起動せずに理由を出す
  (前の版の `instance.lock`・`desktop.json` を、番号と起動時刻で本人か確かめて判断する。VER1.7.1 と同じ考え)。
  `--stop` は前の版のブラウザ版も止める(前の版の `/api/shutdown` に頼む)

## 7. 実機待ち

| 項目 | 理由 |
|---|---|
| WebView2 の印刷の窓から紙が出る・紙の端から 8mm | 紙が要る |
| 一覧をコピーして Excel に貼ると列に分かれる | Excel が要る |
| 共有フォルダ(ログの出力先)に Python 版の端末と Rust 版の端末が混ざって書く | 現場の共有フォルダが要る |

## 8. Python と答えが違ったところ(いまの動きに合わせた)

(見本と比べながら書き足す)
