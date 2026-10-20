use std::path::{Path, PathBuf};
use std::process::Command;

/// 指定パスが Excel または PowerPoint ファイルかどうかを判定する
pub fn is_office_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase()
            .as_str(),
        "xlsx" | "xlsm" | "xls" | "pptx" | "ppsx" | "pptm"
    )
}

/// Office 実行ファイルのパスをキャッシュし、ファイルを適切に開くヘルパー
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

    /// ファイルを開く。Excel/PowerPoint は別プロセス起動、それ以外は open::that。
    /// read_only=true: 読み取り専用、false: 編集可能
    pub fn open(&self, path: &Path, read_only: bool) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        match ext.as_str() {
            "xlsx" | "xlsm" | "xls" => self.open_with_args(path, &self.excel_path, true, read_only),
            "pptx" | "ppsx" | "pptm" => {
                self.open_with_args(path, &self.powerpnt_path, false, read_only)
            }
            _ => {
                let _ = open::that(path);
            }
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
    ) {
        if let Some(exe) = exe_path {
            let mut cmd = Command::new(exe);
            if use_new_instance {
                cmd.arg("/x");
            }
            if read_only {
                cmd.arg("/r");
            }
            cmd.arg(path);
            let _ = cmd.spawn();
        } else {
            // Office が見つからない場合は OS デフォルトで開く
            let _ = open::that(path);
        }
    }
}

impl Default for OfficeOpener {
    fn default() -> Self {
        Self::new()
    }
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
