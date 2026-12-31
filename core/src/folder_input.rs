//! 画面に打たれた・貼られたフォルダのパスを読む(Python 版 `app/services/folder_input.py` と同じ)
//!
//! - 前後の空白(全角も)・改行を取る。**前後の `"` を取る**(エクスプローラーの「パスのコピー」)
//! - `file:///C:/…` の形(ブラウザのアドレス欄から写したとき)
//! - 空・相対パス・見つからない・ファイル は断る(理由と、読んだパスを返す)
//!
//! 返すパスの書き方は Python の `str(Path(…))` と同じにする(区切りの重なり・末尾の区切りを詰める)。
//! 一覧の見出し・設定に覚えるパス・計画の番号にそのまま入るため。

use std::path::PathBuf;

use crate::pyjson::{is_py_space, strip};

pub const QUOTES: &str = "\"'“”„‟「」『』";

pub const MESSAGE_EMPTY: &str = "フォルダのパスを入れてください。";
pub const MESSAGE_RELATIVE: &str = "フォルダは「C:\\…」や「\\\\サーバ\\…」のように、はじめから書いてください(エクスプローラーのアドレス欄からコピーできます)。";
/// VBA Get_FileName の MsgBox と同じ文言
pub const MESSAGE_MISSING: &str = "指定のフォルダは存在しません。";
pub const MESSAGE_FILE: &str = "ファイルではなく、フォルダのパスを入れてください。";

#[derive(Debug, Clone, PartialEq)]
pub struct FolderInputError {
    pub code: &'static str,
    pub message: &'static str,
    pub folder: String,
}

fn is_quote(c: char) -> bool {
    QUOTES.contains(c)
}

/// 打たれた文字からパスの文字だけを取り出す(フォルダがあるかはまだ見ない)
pub fn clean(text: &str) -> String {
    let mut value = strip(text).to_string();
    // 囲みの記号は何重でも外す
    while let (Some(first), Some(last)) = (value.chars().next(), value.chars().last()) {
        if !(is_quote(first) || is_quote(last)) {
            break;
        }
        value = strip(value.trim_matches(is_quote)).to_string();
        if value.is_empty() {
            break;
        }
    }
    if value.to_lowercase().starts_with("file:") {
        let rest: String = value.chars().skip(5).collect();
        // urlparse: //netloc/path?query#fragment
        let (netloc, path) = match rest.strip_prefix("//") {
            Some(after) => {
                let end = after.find(['/', '?', '#']).unwrap_or(after.len());
                (after[..end].to_string(), after[end..].to_string())
            }
            None => (String::new(), rest.clone()),
        };
        let path = path.split(['?', '#']).next().unwrap_or("").to_string();
        let path = percent_encoding::percent_decode_str(&path).decode_utf8_lossy().into_owned();
        if !netloc.is_empty() {
            value = format!("\\\\{}{}", netloc, path.replace('/', "\\"));
        } else {
            let third = path.chars().nth(2);
            value = if path.chars().count() > 2 && third == Some(':') { path.trim_start_matches('/').to_string() } else { path };
        }
    }
    value
}

/// Python の `Path` と同じ読み方をしたパス
#[derive(Debug, Clone, PartialEq)]
pub struct PyPath {
    pub drive: String,
    pub root: String,
    pub parts: Vec<String>,
    windows: bool,
}

impl PyPath {
    pub fn parse(text: &str) -> PyPath {
        if cfg!(windows) {
            Self::parse_windows(text)
        } else {
            Self::parse_posix(text)
        }
    }

    pub fn parse_posix(text: &str) -> PyPath {
        let root = if text.starts_with("//") && !text.starts_with("///") {
            "//"
        } else if text.starts_with('/') {
            "/"
        } else {
            ""
        };
        let parts = text.split('/').filter(|p| !p.is_empty() && *p != ".").map(str::to_string).collect();
        PyPath { drive: String::new(), root: root.into(), parts, windows: false }
    }

    pub fn parse_windows(text: &str) -> PyPath {
        let t = text.replace('/', "\\");
        let (drive, rest) = if let Some(after) = t.strip_prefix("\\\\") {
            // \\server\share\…
            let mut it = after.splitn(3, '\\');
            let server = it.next().unwrap_or("");
            match it.next() {
                Some(share) if !server.is_empty() && !share.is_empty() => {
                    let rest = it.next().map(|r| format!("\\{r}")).unwrap_or_else(|| "\\".into());
                    (format!("\\\\{server}\\{share}"), rest)
                }
                _ => (format!("\\\\{server}"), String::new()),
            }
        } else {
            let chars: Vec<char> = t.chars().collect();
            if chars.len() >= 2 && chars[1] == ':' && chars[0].is_ascii_alphabetic() {
                (chars[..2].iter().collect(), chars[2..].iter().collect())
            } else {
                (String::new(), t.clone())
            }
        };
        let unc_with_share = drive.starts_with("\\\\") && drive[2..].contains('\\');
        let root = if rest.starts_with('\\') || unc_with_share { "\\" } else { "" };
        let parts = rest.split('\\').filter(|p| !p.is_empty() && *p != ".").map(str::to_string).collect();
        PyPath { drive, root: root.into(), parts, windows: true }
    }

    pub fn is_absolute(&self) -> bool {
        if self.windows {
            !self.drive.is_empty() && !self.root.is_empty()
        } else {
            !self.root.is_empty()
        }
    }

    /// `Path.name`
    pub fn name(&self) -> String {
        self.parts.last().cloned().unwrap_or_default()
    }

    /// `str(Path)`
    pub fn to_py_string(&self) -> String {
        let sep = if self.windows { "\\" } else { "/" };
        let anchor = format!("{}{}", self.drive, self.root);
        if self.parts.is_empty() {
            return if anchor.is_empty() { ".".into() } else { anchor };
        }
        format!("{}{}", anchor, self.parts.join(sep))
    }

    pub fn to_path_buf(&self) -> PathBuf {
        PathBuf::from(self.to_py_string())
    }
}

/// `str(Path(text))`
pub fn py_path_str(text: &str) -> String {
    PyPath::parse(text).to_py_string()
}

/// フォルダを返す(書き方は `str(Path)` と同じ)。読めなければ `FolderInputError`
pub fn parse(text: &str) -> Result<PyPath, FolderInputError> {
    let value = clean(text);
    if value.is_empty() {
        return Err(FolderInputError { code: "folder_empty", message: MESSAGE_EMPTY, folder: String::new() });
    }
    let path = PyPath::parse(&value);
    if !path.is_absolute() {
        return Err(FolderInputError { code: "folder_relative", message: MESSAGE_RELATIVE, folder: value });
    }
    let real = path.to_path_buf();
    if real.is_dir() {
        return Ok(path);
    }
    if std::fs::metadata(&real).is_ok() {
        return Err(FolderInputError { code: "folder_is_file", message: MESSAGE_FILE, folder: value });
    }
    Err(FolderInputError { code: "folder_missing", message: MESSAGE_MISSING, folder: value })
}

/// Python の `str.split()`(空白で区切り、空の欄は捨てる)
pub fn py_split(s: &str) -> Vec<&str> {
    s.split(is_py_space).filter(|p| !p.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_paths_like_pathlib() {
        let p = PyPath::parse_windows("C:\\a\\\\b\\");
        assert_eq!(p.to_py_string(), "C:\\a\\b");
        assert!(p.is_absolute());
        assert_eq!(PyPath::parse_windows("C:/x/./y").to_py_string(), "C:\\x\\y");
        assert_eq!(PyPath::parse_windows("C:\\").to_py_string(), "C:\\");
        let unc = PyPath::parse_windows("\\\\srv\\share");
        assert_eq!(unc.to_py_string(), "\\\\srv\\share\\");
        assert!(unc.is_absolute());
        assert_eq!(unc.name(), "");
        assert_eq!(PyPath::parse_windows("\\\\srv\\share\\A班\\").to_py_string(), "\\\\srv\\share\\A班");
        assert!(!PyPath::parse_windows("A班").is_absolute());
        assert!(!PyPath::parse_windows("\\x").is_absolute());
        assert!(!PyPath::parse_windows("C:x").is_absolute());
    }

    #[test]
    fn posix_paths_like_pathlib() {
        assert_eq!(PyPath::parse_posix("/a//b/").to_py_string(), "/a/b");
        assert_eq!(PyPath::parse_posix("//a").to_py_string(), "//a");
        assert_eq!(PyPath::parse_posix("///a").to_py_string(), "/a");
        assert_eq!(PyPath::parse_posix("/").to_py_string(), "/");
        assert!(!PyPath::parse_posix("a").is_absolute());
    }
}
