use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// 検索条件
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SearchCriteria {
    // ── 共通: 基本検索条件 ────────────────────────────────────
    pub folder_path: PathBuf,
    pub search_pattern: String,
    pub exclude_pattern: String,
    pub use_regex: bool,
    pub case_sensitive: bool,
    pub distinguish_width: bool,
    pub include_subfolders: bool,
    /// true = 非表示シート・行・列を検索対象から除外する（デフォルト false = 含める）
    pub exclude_hidden: bool,

    // ── 共通: 対象ファイル種別 ────────────────────────────────
    pub target_excel: bool,
    pub target_word: bool,
    pub target_powerpoint: bool,
    pub target_pdf: bool,
    pub target_text: bool,

    // ── 共通: ファイルフィルタ ────────────────────────────────
    /// ファイル名の包含フィルタ（グロブパターン、空=すべて対象）
    pub filename_filter: String,
    /// ファイル名の除外フィルタ（グロブパターン、空=除外なし）
    pub exclude_filter: String,
    /// フォルダ除外パターン（グロブ、セミコロン区切りで複数指定可、空=除外なし）
    /// 例: "backup;archive*;.git" → これらの名前を持つフォルダをスキップする
    pub exclude_folder_pattern: String,
    /// ファイル全体を対象とした除外パターン。ここで指定されたパターンを含むファイルは検索結果から除外される（空=除外なし）
    pub file_not_contains: String,

    // ── 共通: 更新日時フィルタ ────────────────────────────────
    /// 更新日時フィルタ（下限・包含）。この日付以降に更新されたファイルのみ対象。
    /// `#[serde(skip)]` → JSON 保存なし（FormState の文字列フィールドで管理）
    #[serde(skip, default)]
    pub modified_after: Option<chrono::NaiveDate>,
    /// 更新日時フィルタ（上限・包含）。この日付以前に更新されたファイルのみ対象。
    #[serde(skip, default)]
    pub modified_before: Option<chrono::NaiveDate>,

    // ── Office 共通: テキスト処理 ─────────────────────────────
    /// 取り消し線テキストをスキップする（.docx/.pptx/.xlsx 対応）
    pub skip_strikethrough: bool,

    // ── Excel 専用 ────────────────────────────────────────────
    /// 数式テキスト・条件付き書式ルールを検索対象に含める（.xlsx/.xlsm のみ）
    pub include_formulas: bool,

    // ── PDF 専用 ──────────────────────────────────────────────
    /// PDF 単語分割緩和: 非正規表現モード時に文字間の空白・改行を無視してマッチする。
    /// 有効時（非正規表現モード時のみ）は行単位ではなくページ単位でマッチする
    /// （`ARCHITECTURE.md`「注意事項・設計判断」）。
    /// `FormState::default()` では `true`（UI 既定 ON）だが、この derive 既定は `false`。
    pub pdf_fuzzy_whitespace: bool,

    // ── 共通: パフォーマンス・リソース制御 ───────────────────
    /// ファイルサイズ上限 (MB)。0 = 無制限（S-6）
    pub max_file_size_mb: u64,
    /// ファイルごとのタイムアウト (秒)。0 = 無制限
    pub search_timeout_secs: u64,
    /// 並列検索スレッド数上限。0 = 自動（CPU数）
    pub max_search_threads: usize,
    /// バックグラウンドモード: true = 検索スレッドの CPU 優先度を下げる（セッション保存対象外）
    #[serde(skip, default)]
    pub background_mode: bool,

    // ── 共通: ドリルダウン ────────────────────────────────────
    /// ドリルダウン: このファイルリストのみを検索対象にする（空=制限なし）
    #[serde(skip, default)]
    pub restrict_to_files: Vec<PathBuf>,
}

impl SearchCriteria {
    /// highlight_match / build_pattern の ignore_width 引数に渡す値を返す
    pub fn ignore_width(&self) -> bool {
        !self.distinguish_width
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn criteria_defaults() {
        let c = SearchCriteria::default();
        assert!(!c.include_formulas);
        // デフォルトでは非表示シート・行・列を除外しない（＝含めて検索する）
        assert!(!c.exclude_hidden);
        assert_eq!(c.file_not_contains, "");
    }
}
