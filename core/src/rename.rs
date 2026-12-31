//! 全角→半角リネーム(VBA `ExecuteRenameBasicErrorHandling` 一式の移植。Python 版 `app/services/rename_service.py` と同じ)
//!
//! ■ VBA と同じところ
//!   - 対象は指定フォルダの**直下**だけ。先にファイル、次に(チェックしたときだけ)直下のフォルダ
//!   - ファイル: 変換後の名前が既にあれば `名前_1.拡張子`、それも有れば `_2`…(最後の `.` で分ける)
//!   - フォルダ: 変換後の名前が既にあれば変えずに失敗として数える
//!   - 1件ずつ順に処理するので、前の件で付けた名前は後の件の「既にある」に入る
//!
//! ■ **実行の前に「変わる名前の一覧」を見せる**(`plan`)。実行(`run`)は**実行の瞬間にフォルダを
//!   読み直して**計画を作り直し、下見と違えば何も変えずに断る(`RunError::Changed`)。変える直前にも
//!   行き先を確かめ、あれば上書きせずにその件を失敗にする。途中の件が失敗しても、残りの件は続ける
//!
//! ■ 変える前に失敗とするもの: Windows の名前に使えない字・末尾が空白か `.`・予約名

use std::path::Path;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::folder_input::PyPath;
use crate::halfwidth;
use crate::pyjson;

pub const KIND_FILE: &str = "file";
pub const KIND_FOLDER: &str = "folder";
pub const STATUS_RENAME: &str = "rename";
pub const STATUS_NUMBERED: &str = "numbered";
pub const STATUS_FAIL: &str = "fail";

const INVALID_CHARS: &str = "\\/:*?\"<>|";
pub const REASON_FOLDER_EXISTS: &str = "同じ名前のフォルダが既にあります";
pub const REASON_OTHER_KIND_FILE: &str = "同じ名前のフォルダが既にあります";
pub const REASON_OTHER_KIND_FOLDER: &str = "同じ名前のファイルが既にあります";
pub const REASON_APPEARED: &str = "直前に同じ名前ができていました";
pub const MESSAGE_CHANGED: &str = "下見のあとでフォルダの中身が変わりました。新しい一覧を確かめてから、もう一度実行してください。";

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub kind: &'static str,
    pub old: String,
    /// 半角にしただけの名前
    pub converted: String,
    /// 実際に付ける名前(_1 などを付けたあと)。失敗なら空
    pub new: String,
    pub status: &'static str,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub folder: String,
    pub rename_folders: bool,
    pub items: Vec<Item>,
    pub plan_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub kind: &'static str,
    pub old: String,
    pub new: String,
    pub ok: bool,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct RunResult {
    pub folder: String,
    pub outcomes: Vec<Outcome>,
}

#[derive(Debug)]
pub enum RunError {
    /// 下見のあとにフォルダの中身が変わった(新しい計画)
    Changed(Box<Plan>),
    Io(std::io::Error),
}

/// 比べ方。Windows の名前は大文字小文字を区別しない(FSO の FileExists もそう)
pub type Fold = fn(&str) -> String;

pub fn fold_plain(s: &str) -> String {
    s.to_string()
}

pub fn fold_casefold(s: &str) -> String {
    caseless::default_case_fold_str(s)
}

pub fn default_fold() -> Fold {
    if cfg!(windows) { fold_casefold } else { fold_plain }
}

pub fn name_problem(name: &str) -> String {
    let mut bad: Vec<char> = name.chars().filter(|c| INVALID_CHARS.contains(*c)).collect();
    bad.sort();
    bad.dedup();
    if !bad.is_empty() {
        let chars: Vec<String> = bad.iter().map(|c| c.to_string()).collect();
        return format!("半角にすると Windows の名前に使えない字({})が入ります", chars.join(" "));
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return "半角にすると名前の終わりが空白か「.」になります".into();
    }
    let stem = name.split('.').next().unwrap_or("").to_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && ('1'..='9').contains(&stem.chars().nth(3).unwrap_or('0')));
    if reserved {
        return format!("半角にすると Windows の予約名({stem})になります");
    }
    String::new()
}

/// `fso.GetBaseName` / `GetExtensionName`: 最後の `.` で分ける
pub fn split_base_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(pos) => (&name[..pos], &name[pos + 1..]),
        None => (name, ""),
    }
}

/// VBA `RenameFile`: `基本名_1.拡張子` から空きを探す
pub fn numbered_name(name: &str, taken: &std::collections::HashSet<String>, fold: Fold) -> String {
    let (base, ext) = split_base_ext(name);
    let mut counter = 1;
    loop {
        let candidate = if ext.is_empty() { format!("{base}_{counter}") } else { format!("{base}_{counter}.{ext}") };
        counter += 1;
        if !taken.contains(&fold(&candidate)) {
            return candidate;
        }
    }
}

/// 直下の (ファイル名の一覧, フォルダ名の一覧)。読んだ順
pub fn listing(folder: &Path) -> std::io::Result<(Vec<String>, Vec<String>)> {
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(folder)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        // os.scandir: is_dir(follow_symlinks=False) → フォルダ、is_file() はリンクの先を見る
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            dirs.push(name);
        } else if std::fs::metadata(entry.path()).map(|m| m.is_file()).unwrap_or(false) {
            files.push(name);
        }
    }
    Ok((files, dirs))
}

/// 計画(下見)。並びは渡された順(読んだ順)
pub fn plan_from(folder: &str, files: &[String], dirs: &[String], rename_folders: bool, fold: Fold) -> Plan {
    use std::collections::HashSet;
    let mut file_names: HashSet<String> = files.iter().map(|n| fold(n)).collect();
    let mut dir_names: HashSet<String> = dirs.iter().map(|n| fold(n)).collect();
    let mut items = Vec::new();

    for name in files {
        let converted = halfwidth::to_halfwidth(name);
        if &converted == name {
            continue;
        }
        let mut item = Item { kind: KIND_FILE, old: name.clone(), converted: converted.clone(), new: String::new(), status: STATUS_RENAME, reason: String::new() };
        let problem = name_problem(&converted);
        if !problem.is_empty() {
            item.status = STATUS_FAIL;
            item.reason = problem;
        } else if dir_names.contains(&fold(&converted)) {
            item.status = STATUS_FAIL;
            item.reason = REASON_OTHER_KIND_FILE.into();
        } else {
            let mut target = converted.clone();
            if file_names.contains(&fold(&converted)) {
                let taken: HashSet<String> = file_names.union(&dir_names).cloned().collect();
                target = numbered_name(&converted, &taken, fold);
                item.status = STATUS_NUMBERED;
            }
            item.new = target.clone();
            file_names.remove(&fold(name));
            file_names.insert(fold(&target));
        }
        items.push(item);
    }

    if rename_folders {
        for name in dirs {
            let converted = halfwidth::to_halfwidth(name);
            if &converted == name {
                continue;
            }
            let mut item = Item { kind: KIND_FOLDER, old: name.clone(), converted: converted.clone(), new: String::new(), status: STATUS_RENAME, reason: String::new() };
            let problem = name_problem(&converted);
            if !problem.is_empty() {
                item.status = STATUS_FAIL;
                item.reason = problem;
            } else if dir_names.contains(&fold(&converted)) {
                item.status = STATUS_FAIL;
                item.reason = REASON_FOLDER_EXISTS.into();
            } else if file_names.contains(&fold(&converted)) {
                item.status = STATUS_FAIL;
                item.reason = REASON_OTHER_KIND_FOLDER.into();
            } else {
                item.new = converted.clone();
                dir_names.remove(&fold(name));
                dir_names.insert(fold(&converted));
            }
            items.push(item);
        }
    }

    let mut plan = Plan { folder: folder.to_string(), rename_folders, items, plan_id: String::new() };
    plan.plan_id = plan_id(&plan);
    plan
}

pub fn plan(folder: &PyPath, rename_folders: bool, fold: Fold) -> std::io::Result<Plan> {
    let real = folder.to_path_buf();
    if !real.is_dir() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "フォルダが見つかりません。"));
    }
    let (files, dirs) = listing(&real)?;
    Ok(plan_from(&folder.to_py_string(), &files, &dirs, rename_folders, fold))
}

/// 計画の番号: `json.dumps([folder, rename_folders, [[kind, old, new, status], …]], ensure_ascii=False)` の SHA-256 の頭16桁
pub fn plan_id(p: &Plan) -> String {
    let items: Vec<Value> = p.items.iter().map(|i| json!([i.kind, i.old, i.new, i.status])).collect();
    let body = pyjson::dumps(&json!([p.folder, p.rename_folders, items]));
    let digest = Sha256::digest(body.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect::<String>()[..16].to_string()
}

/// OS の言葉の理由(Python の `exc.strerror`)。Rust が足す「(os error N)」は外す
pub fn os_reason(e: &std::io::Error) -> String {
    let text = e.to_string();
    match text.rfind(" (os error ") {
        Some(pos) if text.ends_with(')') => text[..pos].to_string(),
        _ => text,
    }
}

/// 行き先があれば失敗する名前の変更(Windows の `os.rename` と同じ。POSIX は呼ぶ前に行き先を確かめる)
fn rename_no_replace(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
        }
        let w = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(std::iter::once(0)).collect() };
        let (a, b) = (w(src), w(dst));
        // 0 = MOVEFILE_REPLACE_EXISTING を付けない(行き先があれば失敗)
        if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 0) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(src, dst)
    }
}

/// 実行。`log` には1件ずつ「リネーム成功 / 失敗(理由)」を渡す
pub fn run(folder: &PyPath, rename_folders: bool, plan_id_given: &str, fold: Fold, log: &dyn Fn(String)) -> Result<RunResult, RunError> {
    let current = plan(folder, rename_folders, fold).map_err(RunError::Io)?;
    if current.plan_id != plan_id_given {
        return Err(RunError::Changed(Box::new(current)));
    }
    Ok(apply(&folder.to_path_buf(), &folder.to_py_string(), &current, log))
}

/// 計画どおりに1件ずつ変える。**変える直前に行き先を確かめ**、あれば上書きせずにその件を失敗にする。
/// 途中の件が失敗しても、残りの件は続ける
pub fn apply(real: &Path, shown: &str, current: &Plan, log: &dyn Fn(String)) -> RunResult {
    let mut result = RunResult { folder: shown.to_string(), outcomes: Vec::new() };
    for item in &current.items {
        if item.status == STATUS_FAIL {
            result.outcomes.push(Outcome { kind: item.kind, old: item.old.clone(), new: item.converted.clone(), ok: false, reason: item.reason.clone() });
            continue;
        }
        let (src, dst) = (real.join(&item.old), real.join(&item.new));
        // 行き先を直前にもう一度確かめる(POSIX の rename は上書きしてしまう)
        let outcome = if std::fs::symlink_metadata(&dst).is_ok() {
            Outcome { kind: item.kind, old: item.old.clone(), new: item.new.clone(), ok: false, reason: REASON_APPEARED.into() }
        } else {
            match rename_no_replace(&src, &dst) {
                Ok(()) => Outcome { kind: item.kind, old: item.old.clone(), new: item.new.clone(), ok: true, reason: String::new() },
                // 開かれている・権限が無い・消えた など。VBA もここで失敗として数えた
                Err(e) => Outcome { kind: item.kind, old: item.old.clone(), new: item.new.clone(), ok: false, reason: os_reason(&e) },
            }
        };
        let state = if outcome.ok { "成功".to_string() } else { format!("失敗({})", outcome.reason) };
        log(format!("リネーム{state}: {shown} / {} → {}", item.old, item.new));
        result.outcomes.push(outcome);
    }
    result
}

pub fn counts(p: &Plan) -> Value {
    let will = p.items.iter().filter(|i| i.status != STATUS_FAIL).count();
    json!({"total": p.items.len(), "rename": will, "fail": p.items.len() - will,
           "numbered": p.items.iter().filter(|i| i.status == STATUS_NUMBERED).count()})
}

pub fn plan_to_json(p: &Plan) -> Value {
    let items: Vec<Value> = p
        .items
        .iter()
        .map(|i| json!({"kind": i.kind, "old": i.old, "converted": i.converted, "new": i.new, "status": i.status, "reason": i.reason}))
        .collect();
    json!({"folder": p.folder, "rename_folders": p.rename_folders, "plan_id": p.plan_id, "counts": counts(p), "items": items})
}

pub fn result_to_json(r: &RunResult) -> Value {
    let ok = r.outcomes.iter().filter(|o| o.ok).count();
    let outcomes: Vec<Value> = r
        .outcomes
        .iter()
        .map(|o| json!({"kind": o.kind, "old": o.old, "new": o.new, "ok": o.ok, "reason": o.reason}))
        .collect();
    json!({"folder": r.folder, "counts": {"total": r.outcomes.len(), "ok": ok, "fail": r.outcomes.len() - ok}, "outcomes": outcomes})
}
