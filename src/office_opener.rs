use std::path::{Path, PathBuf};
use std::process::Command;

use crate::shell_open::open_path;

/// ファイルを開く Office のアプリ
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OfficeApp {
    Excel,
    PowerPoint,
}

/// 拡張子から、ファイルを開く Office のアプリを返す。どちらでもなければ `None`
pub(crate) fn office_app(path: &Path) -> Option<OfficeApp> {
    match crate::parser_registry::ext_key(path).as_str() {
        "xlsx" | "xlsm" | "xls" => Some(OfficeApp::Excel),
        "pptx" | "ppsx" | "pptm" => Some(OfficeApp::PowerPoint),
        _ => None,
    }
}

/// 指定パスが Excel または PowerPoint ファイルかどうかを判定する
pub fn is_office_file(path: &Path) -> bool {
    office_app(path).is_some()
}

/// Office 実行ファイルのパスをキャッシュし、ファイルを適切に開くヘルパー
#[derive(Clone)]
pub struct OfficeOpener {
    excel_path: Option<PathBuf>,
    powerpnt_path: Option<PathBuf>,
}

impl OfficeOpener {
    /// アプリ起動時に一度だけ呼ぶ。レジストリから Office パスを解決する。
    pub fn new() -> Self {
        Self {
            excel_path: resolve_app_path("excel.exe"),
            powerpnt_path: resolve_app_path("POWERPNT.EXE"),
        }
    }

    /// ファイルを開く。Excel/PowerPoint は別プロセス起動、それ以外は `shell_open::open_path`。
    /// read_only=true: 読み取り専用、false: 編集可能
    /// `Err` は利用者に見せる理由。戻らないことがあるので、UI スレッドからは呼ばない。
    pub fn open(&self, path: &Path, read_only: bool) -> Result<(), String> {
        match office_app(path) {
            Some(OfficeApp::Excel) => self.open_with_args(path, &self.excel_path, true, read_only),
            Some(OfficeApp::PowerPoint) => {
                self.open_with_args(path, &self.powerpnt_path, false, read_only)
            }
            None => open_path(path),
        }
    }

    /// exe_path にコマンドライン引数を渡してプロセスを起動する。
    /// use_new_instance=true のとき /x フラグ（Excel 専用）を追加する。
    fn open_with_args(
        &self,
        path: &Path,
        exe_path: &Option<PathBuf>,
        use_new_instance: bool,
        read_only: bool,
    ) -> Result<(), String> {
        if let Some(exe) = exe_path {
            office_command(exe, path, use_new_instance, read_only)?
                .spawn()
                .map(drop)
                .map_err(|e| format!("Office を起動できませんでした（{e}）: {}", path.display()))
        } else {
            // Office が見つからない場合は OS デフォルトで開く
            open_path(path)
        }
    }
}

impl Default for OfficeOpener {
    fn default() -> Self {
        Self::new()
    }
}

/// Office を起動するコマンドを組み立てる。
///
/// パスは絶対パスにして渡す。`/dir/a.xlsx` のように `/` で始まる引数は、Excel / PowerPoint が
/// 起動スイッチとして解釈しうる。
fn office_command(
    exe: &Path,
    path: &Path,
    use_new_instance: bool,
    read_only: bool,
) -> Result<Command, String> {
    let absolute = std::path::absolute(path)
        .map_err(|e| format!("パスを解釈できません（{e}）: {}", path.display()))?;
    let mut cmd = Command::new(exe);
    if use_new_instance {
        cmd.arg("/x");
    }
    if read_only {
        cmd.arg("/r");
    }
    cmd.arg(absolute);
    Ok(cmd)
}

/// レジストリ値の文字列から引用符を除去して正規化する
pub(crate) fn normalize_registry_path(raw: &str) -> &str {
    raw.trim_matches('"')
}

/// レジストリの App Paths から Office 実行ファイルのパスを取得する。
#[cfg(windows)]
fn resolve_app_path(exe_name: &str) -> Option<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::HKEY_LOCAL_MACHINE;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let key_path = format!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{}",
        exe_name
    );
    let key = hklm.open_subkey(&key_path).ok()?;
    let raw: String = key.get_value("").ok()?;
    // パスが " で囲まれている場合を除去
    let raw = normalize_registry_path(&raw);
    let pb = PathBuf::from(raw);
    if pb.exists() { Some(pb) } else { None }
}

#[cfg(not(windows))]
fn resolve_app_path(_exe_name: &str) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_office_file_excel_extensions() {
        assert!(is_office_file(Path::new("report.xlsx")));
        assert!(is_office_file(Path::new("macro.xlsm")));
        assert!(is_office_file(Path::new("legacy.xls")));
    }

    #[test]
    fn is_office_file_ppt_extensions() {
        assert!(is_office_file(Path::new("slide.pptx")));
        assert!(is_office_file(Path::new("show.ppsx")));
        assert!(is_office_file(Path::new("macro.pptm")));
    }

    #[test]
    fn is_office_file_non_office() {
        assert!(!is_office_file(Path::new("doc.docx")));
        assert!(!is_office_file(Path::new("file.pdf")));
        assert!(!is_office_file(Path::new("notes.txt")));
        assert!(!is_office_file(Path::new("noext")));
    }

    #[test]
    fn is_office_file_case_insensitive_extension() {
        assert!(is_office_file(Path::new("FILE.XLSX")));
        assert!(is_office_file(Path::new("SLIDE.PPTX")));
    }

    #[test]
    fn office_opener_new_does_not_panic() {
        let _opener = OfficeOpener::new();
    }

    /// Office が見つからない状態の `OfficeOpener`。
    fn opener_without_office() -> OfficeOpener {
        OfficeOpener {
            excel_path: None,
            powerpnt_path: None,
        }
    }

    // 以下の 4 件は存在しないパスだけを渡すので、何も起動しない。
    #[test]
    fn office_launch_failure_returns_reason() {
        let dir = tempfile::tempdir().unwrap();
        let opener = OfficeOpener {
            excel_path: Some(dir.path().join("missing-excel.exe")),
            powerpnt_path: None,
        };
        let message = opener
            .open(&dir.path().join("book.xlsx"), true)
            .unwrap_err();
        assert!(message.contains("book.xlsx"), "{message}");
    }

    #[test]
    fn excel_files_are_opened_with_excel() {
        let dir = tempfile::tempdir().unwrap();
        let opener = OfficeOpener {
            excel_path: Some(dir.path().join("missing-excel.exe")),
            powerpnt_path: None,
        };
        let message = opener
            .open(&dir.path().join("book.xlsx"), true)
            .unwrap_err();
        assert!(
            message.contains("Office を起動できませんでした"),
            "{message}"
        );
    }

    #[test]
    fn powerpoint_files_are_opened_with_powerpnt() {
        let dir = tempfile::tempdir().unwrap();
        let opener = OfficeOpener {
            excel_path: None,
            powerpnt_path: Some(dir.path().join("missing-powerpnt.exe")),
        };
        let message = opener
            .open(&dir.path().join("deck.pptx"), true)
            .unwrap_err();
        assert!(
            message.contains("Office を起動できませんでした"),
            "{message}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn non_office_open_failure_returns_reason() {
        let dir = tempfile::tempdir().unwrap();
        let result = opener_without_office().open(&dir.path().join("missing.txt"), true);
        assert!(result.unwrap_err().contains("missing.txt"));
    }

    #[cfg(windows)]
    #[test]
    fn fallback_without_office_returns_reason() {
        let dir = tempfile::tempdir().unwrap();
        let result = opener_without_office().open(&dir.path().join("missing.xlsx"), true);
        assert!(result.unwrap_err().contains("missing.xlsx"));
    }

    /// `office_command` が組み立てた引数。コマンドは実行しない。
    #[cfg(windows)]
    fn command_args(path: &str, use_new_instance: bool, read_only: bool) -> Vec<String> {
        office_command(
            Path::new("office.exe"),
            Path::new(path),
            use_new_instance,
            read_only,
        )
        .unwrap()
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
    }

    // `/` で始まる引数は、Excel / PowerPoint が起動スイッチとして解釈しうる。
    #[cfg(windows)]
    #[test]
    fn office_path_argument_never_starts_with_a_slash() {
        for path in ["/dir/a.xlsx", "/r.xlsx", r"\dir\a.xlsx", "a.xlsx"] {
            let args = command_args(path, true, true);
            assert_eq!(args.len(), 3, "{args:?}");
            assert_eq!(args[..2], ["/x", "/r"]);
            assert!(!args[2].starts_with('/'), "{args:?}");
            assert!(Path::new(&args[2]).is_absolute(), "{args:?}");
        }
        let args = command_args("/dir/deck.pptx", false, false);
        assert_eq!(args.len(), 1, "{args:?}");
        assert!(!args[0].starts_with('/'), "{args:?}");
    }

    #[test]
    fn office_command_fails_when_path_cannot_be_made_absolute() {
        let message =
            office_command(Path::new("office.exe"), Path::new(""), true, true).unwrap_err();
        assert!(message.contains("パスを解釈できません"), "{message}");
    }

    #[test]
    fn normalize_registry_path_strips_surrounding_double_quotes() {
        assert_eq!(
            normalize_registry_path(r#""C:\Program Files\EXCEL.EXE""#),
            r"C:\Program Files\EXCEL.EXE"
        );
    }

    #[test]
    fn normalize_registry_path_no_quotes_unchanged() {
        let input = r"C:\Office\EXCEL.EXE";
        assert_eq!(normalize_registry_path(input), input);
    }

    #[test]
    fn normalize_registry_path_empty_string() {
        assert_eq!(normalize_registry_path(""), "");
    }
}
