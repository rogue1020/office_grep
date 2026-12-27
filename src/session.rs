use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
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

/// セッションを JSON ファイルに保存する。
///
/// 保存できたファイルを `load_session` で必ず読み込めるように、同じ上限を超える条件は
/// ファイルに書く前に断る。
pub fn save_session(data: &FormState, path: &Path) -> std::io::Result<()> {
    std::fs::write(path, to_session_json(data)?)
}

/// 保存する JSON を組み立てる。`load_session` の上限を超える条件は失敗にする。
pub(crate) fn to_session_json(data: &FormState) -> std::io::Result<String> {
    check_field_lengths(data)?;
    let json =
        serde_json::to_string_pretty(data).map_err(|e| std::io::Error::other(e.to_string()))?;
    if json.len() as u64 > MAX_SESSION_BYTES {
        return Err(std::io::Error::other(
            "検索条件が大きすぎるため保存できません（上限 1 MB）",
        ));
    }
    Ok(json)
}

/// セッション JSON のファイルの大きさの上限（バイト）。
const MAX_SESSION_BYTES: u64 = 1024 * 1024;
/// セッション JSON の文字列の欄の、文字数の上限。
const MAX_FIELD_CHARS: usize = 100_000;

/// JSON ファイルからセッションを読み込む。
///
/// 第三者が作ったファイルを読むことがあるので、ファイルの大きさと文字列の欄の長さに
/// 上限を設ける。
pub fn load_session(path: &Path) -> std::io::Result<FormState> {
    // メタデータの大きさには頼らず、上限 + 1 バイトまでしか読まない
    let mut json = Vec::new();
    File::open(path)?
        .take(MAX_SESSION_BYTES + 1)
        .read_to_end(&mut json)?;
    if json.len() as u64 > MAX_SESSION_BYTES {
        return Err(std::io::Error::other("ファイルが大きすぎます（上限 1 MB）"));
    }
    let data: FormState =
        serde_json::from_slice(&json).map_err(|e| std::io::Error::other(e.to_string()))?;
    check_field_lengths(&data)?;
    Ok(data)
}

/// 文字列の欄の長さを調べる。エラー文には欄の名前だけを入れ、値は入れない。
fn check_field_lengths(data: &FormState) -> std::io::Result<()> {
    // 欄を足したときに検査から漏れないよう、`..` を使わずに全部の欄を受ける
    let FormState {
        folder_path,
        search_pattern,
        exclude_pattern,
        use_regex: _,
        case_sensitive: _,
        distinguish_width: _,
        skip_strikethrough: _,
        include_formulas: _,
        pdf_fuzzy_whitespace: _,
        include_subfolders: _,
        exclude_hidden: _,
        target_excel: _,
        target_word: _,
        target_powerpoint: _,
        target_pdf: _,
        target_text: _,
        filename_filter,
        exclude_filter,
        exclude_folder_pattern,
        file_not_contains,
        modified_after_str,
        modified_before_str,
        max_file_size_mb_str,
        search_timeout_str,
        max_search_threads: _,
    } = data;
    let fields = [
        ("検索フォルダ", folder_path),
        ("検索パターン", search_pattern),
        ("除外パターン", exclude_pattern),
        ("ファイル名フィルタ", filename_filter),
        ("除外ファイル", exclude_filter),
        ("フォルダ除外", exclude_folder_pattern),
        ("ファイル除外パターン", file_not_contains),
        ("更新日時（以降）", modified_after_str),
        ("更新日時（以前）", modified_before_str),
        ("サイズ上限", max_file_size_mb_str),
        ("タイムアウト", search_timeout_str),
    ];
    match fields
        .into_iter()
        .find(|(_, value)| value.chars().count() > MAX_FIELD_CHARS)
    {
        Some((label, _)) => Err(std::io::Error::other(format!(
            "{label}が長すぎます（上限 100,000 文字）"
        ))),
        None => Ok(()),
    }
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

    /// 末尾を空白で埋めて、ちょうど `len` バイトの JSON ファイルを作る。
    fn write_padded_json(path: &Path, len: usize) {
        let mut json = br#"{"search_pattern":"x"}"#.to_vec();
        json.resize(len, b' ');
        std::fs::write(path, json).unwrap();
    }

    #[test]
    fn load_session_accepts_a_file_of_exactly_1_mib_and_rejects_one_byte_more() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        write_padded_json(&path, 1024 * 1024);
        assert_eq!(load_session(&path).unwrap().search_pattern, "x");

        write_padded_json(&path, 1024 * 1024 + 1);
        let err = load_session(&path).err().expect("上限超過は失敗する");
        assert_eq!(err.to_string(), "ファイルが大きすぎます（上限 1 MB）");
    }

    /// 上限はバイト数ではなく文字数。「あ」は UTF-8 で 3 バイトなので、
    /// 100,000 文字（300,000 バイト）が通ることで文字数で数えていると分かる。
    #[test]
    fn load_session_limits_every_string_field_to_100_000_chars() {
        let fields = [
            ("folder_path", "検索フォルダ"),
            ("search_pattern", "検索パターン"),
            ("exclude_pattern", "除外パターン"),
            ("filename_filter", "ファイル名フィルタ"),
            ("exclude_filter", "除外ファイル"),
            ("exclude_folder_pattern", "フォルダ除外"),
            ("file_not_contains", "ファイル除外パターン"),
            ("modified_after_str", "更新日時（以降）"),
            ("modified_before_str", "更新日時（以前）"),
            ("max_file_size_mb_str", "サイズ上限"),
            ("search_timeout_str", "タイムアウト"),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        for (key, label) in fields {
            let write = |len: usize| {
                let json = serde_json::json!({ key: "あ".repeat(len) });
                std::fs::write(&path, json.to_string()).unwrap();
            };
            write(100_000);
            assert!(load_session(&path).is_ok(), "{key}: 上限ちょうどは通る");
            write(100_001);
            let err = load_session(&path).err().expect(key);
            assert_eq!(
                err.to_string(),
                format!("{label}が長すぎます（上限 100,000 文字）"),
                "{key}"
            );
        }
    }

    const OLD_CONTENT: &str = "old";

    /// 保存が断られ、エラー文が `want` で、既存のファイルが変わらないことを確かめる。
    fn assert_save_refused(data: &FormState, want: &str) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        std::fs::write(&path, OLD_CONTENT).unwrap();
        let err = save_session(data, &path).expect_err("保存は断られる");
        assert_eq!(err.to_string(), want);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), OLD_CONTENT);

        let new_path = dir.path().join("new.json");
        assert!(save_session(data, &new_path).is_err());
        assert!(!new_path.exists(), "ファイルを作らない");
    }

    #[test]
    fn save_session_refuses_a_too_long_field_and_keeps_the_existing_file() {
        let data = FormState {
            exclude_filter: "a".repeat(100_001),
            ..Default::default()
        };
        assert_save_refused(&data, "除外ファイルが長すぎます（上限 100,000 文字）");
    }

    /// 整形後の JSON がちょうど `len` バイトになる、各欄は上限内の条件。
    fn form_with_json_len(len: usize) -> FormState {
        let mut data = FormState {
            search_pattern: "あ".repeat(100_000),
            exclude_pattern: "あ".repeat(100_000),
            file_not_contains: "あ".repeat(100_000),
            ..Default::default()
        };
        let rest = len - serde_json::to_string_pretty(&data).unwrap().len();
        data.folder_path = "a".repeat(rest.min(100_000));
        data.filename_filter = "a".repeat(rest.saturating_sub(100_000));
        assert_eq!(serde_json::to_string_pretty(&data).unwrap().len(), len);
        data
    }

    #[test]
    fn save_session_output_of_exactly_1_mib_can_be_loaded_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let data = form_with_json_len(1024 * 1024);
        save_session(&data, &path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 1024 * 1024);
        let loaded = load_session(&path).unwrap();
        assert_eq!(loaded.search_pattern, data.search_pattern);
        assert_eq!(loaded.filename_filter, data.filename_filter);
    }

    #[test]
    fn save_session_refuses_json_over_1_mib_and_keeps_the_existing_file() {
        assert_save_refused(
            &form_with_json_len(1024 * 1024 + 1),
            "検索条件が大きすぎるため保存できません（上限 1 MB）",
        );
    }

    /// 語数の上限は読み込みを妨げないので、保存でも調べない。
    #[test]
    fn save_session_accepts_more_terms_than_the_search_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let data = FormState {
            search_pattern: "a;".repeat(1_001),
            ..Default::default()
        };
        save_session(&data, &path).unwrap();
        assert!(load_session(&path).is_ok());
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
