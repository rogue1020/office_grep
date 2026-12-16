use serde::{Deserialize, Serialize};
use std::path::Path;

/// 検索フォームの全入力値（永続化可能なスナップショット）。
/// AppState に `pub form: FormState` として埋め込まれる。
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct FormState {
    pub folder_path: String,
    pub search_pattern: String,
    pub exclude_pattern: String,
    pub use_regex: bool,
    pub case_sensitive: bool,
    pub distinguish_width: bool,
    pub skip_strikethrough: bool,
    pub include_formulas: bool,
    pub pdf_fuzzy_whitespace: bool,
    pub include_subfolders: bool,
    pub exclude_hidden: bool,
    pub target_excel: bool,
    pub target_word: bool,
    pub target_powerpoint: bool,
    pub target_pdf: bool,
    pub target_text: bool,
    pub filename_filter: String,
    pub exclude_filter: String,
    /// フォルダ除外パターン（グロブ、セミコロン区切りで複数指定可、空=除外なし）
    pub exclude_folder_pattern: String,
    /// ファイル全体を対象とした除外パターン。ここで指定されたパターンを含むファイルは検索結果から除外される（空=除外なし）
    pub file_not_contains: String,
    /// 更新日時フィルタ（下限）: "YYYY-MM-DD" 形式、空=制限なし
    pub modified_after_str: String,
    /// 更新日時フィルタ（上限）: "YYYY-MM-DD" 形式、空=制限なし
    pub modified_before_str: String,
    /// ファイルサイズ上限 (MB) の文字列表現。"0" = 無制限
    pub max_file_size_mb_str: String,
    /// ファイルごとのタイムアウト (秒) の文字列表現。"0" = 無制限
    pub search_timeout_str: String,
    /// 並列検索スレッド数上限。0 = 自動（CPUコア数の半分、最小1）
    pub max_search_threads: usize,
}

impl Default for FormState {
    fn default() -> Self {
        Self {
            folder_path: String::new(),
            search_pattern: String::new(),
            exclude_pattern: String::new(),
            use_regex: false,
            case_sensitive: false,
            distinguish_width: false,
            skip_strikethrough: false,
            include_formulas: false,
            // PDF は同一ベースライン上にある語が別行として抽出されることがあるため既定 ON
            pdf_fuzzy_whitespace: true,
            include_subfolders: true,
            exclude_hidden: false,
            target_excel: true,
            target_word: true,
            target_powerpoint: true,
            target_pdf: true,
            target_text: true,
            filename_filter: String::new(),
            exclude_filter: String::new(),
            exclude_folder_pattern: String::new(),
            file_not_contains: String::new(),
            modified_after_str: String::new(),
            modified_before_str: String::new(),
            max_file_size_mb_str: "50".to_string(),
            search_timeout_str: "60".to_string(),
            max_search_threads: 0,
        }
    }
}

/// セッションを JSON ファイルに保存する
pub fn save_session(data: &FormState, path: &Path) -> std::io::Result<()> {
    let json =
        serde_json::to_string_pretty(data).map_err(|e| std::io::Error::other(e.to_string()))?;
    std::fs::write(path, json)
}

/// JSON ファイルからセッションを読み込む
pub fn load_session(path: &Path) -> std::io::Result<FormState> {
    let json = std::fs::read_to_string(path)?;
    serde_json::from_str(&json).map_err(|e| std::io::Error::other(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let data = FormState {
            folder_path: "C:\\test".to_string(),
            search_pattern: "pattern".to_string(),
            use_regex: true,
            case_sensitive: true,
            distinguish_width: true,
            target_excel: true,
            target_word: true,
            ..Default::default()
        };
        save_session(&data, &path).unwrap();
        let loaded = load_session(&path).unwrap();
        assert_eq!(loaded.folder_path, "C:\\test");
        assert_eq!(loaded.search_pattern, "pattern");
        assert!(loaded.use_regex);
        assert!(loaded.case_sensitive);
        assert!(loaded.distinguish_width);
        assert!(loaded.target_excel);
        assert!(loaded.target_word);
    }

    /// PDF は視覚的に一続きの語が別行として抽出されることがあり、
    /// このオプションが OFF だと利用者が気づかないまま取りこぼす（2026-08-14）。
    #[test]
    fn pdf_fuzzy_whitespace_default_is_true() {
        assert!(FormState::default().pdf_fuzzy_whitespace);
    }

    #[test]
    fn load_nonexistent_file_returns_error() {
        let result = load_session(Path::new("/nonexistent/session.json"));
        assert!(result.is_err());
    }

    #[test]
    fn load_invalid_json_returns_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        std::fs::write(&path, "not valid json").unwrap();
        let result = load_session(&path);
        assert!(result.is_err());
    }

    #[test]
    fn default_values_are_correct() {
        let d = FormState::default();
        assert!(
            d.include_subfolders,
            "include_subfolders のデフォルトは true"
        );
        assert!(d.target_excel, "target_excel のデフォルトは true");
        assert!(d.target_word, "target_word のデフォルトは true");
        assert!(d.target_powerpoint, "target_powerpoint のデフォルトは true");
        assert!(d.target_pdf, "target_pdf のデフォルトは true");
        assert!(d.target_text, "target_text のデフォルトは true");
        assert_eq!(d.max_file_size_mb_str, "50");
        assert_eq!(d.search_timeout_str, "60");
    }

    #[test]
    fn file_not_contains_default_is_empty() {
        let d = FormState::default();
        assert_eq!(d.file_not_contains, "");
    }

    #[test]
    fn file_not_contains_missing_in_json_becomes_empty() {
        // JSON 逆シリアル化時に file_not_contains が存在しなくても String::new() になること
        // (file_not_contains は型既定・コンテナ既定がどちらも "" なので、
        //  この結果だけではどちらに由来するか区別できない。区別は下のテストで行う)
        let json = r#"{"folder_path":"C:\\test"}"#;
        let loaded: FormState = serde_json::from_str(json).unwrap();
        assert_eq!(loaded.file_not_contains, "");
    }

    /// コンテナレベル `#[serde(default)]`（struct 全体に付与）は、欠損フィールドを
    /// 型既定 (`String::default()` 等) ではなく `FormState::default()` の値で埋める。
    /// フィールドレベルの `#[serde(default)]` を残していた場合はここが型既定 "" に
    /// 化けて回帰する(2026-09-13 コード監査クリーンアップのレビューで発覚)。
    #[test]
    fn missing_fields_fall_back_to_container_default() {
        let json = r#"{"folder_path":"C:\\test"}"#;
        let loaded: FormState = serde_json::from_str(json).unwrap();
        assert_eq!(loaded.max_file_size_mb_str, "50");
        assert_eq!(loaded.search_timeout_str, "60");
    }
}
