use std::path::Path;

/// 検索結果の種別を表す enum。
/// コンパイル時に item_type 文字列の誤記を防ぐ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemType {
    Property,          // "プロパティ"
    Paragraph,         // "段落"
    TextBox,           // "テキストボックス"
    DrawingTextBox,    // "図形/テキストボックス"
    HeaderFooter,      // "ヘッダー/フッター"
    TableCell,         // "表セル"
    Comment,           // "コメント"
    Footnote,          // "脚注"
    Endnote,           // "文末脚注"
    RevisionDeleted,   // "変更履歴(削除)"
    Text,              // "テキスト"
    Note,              // "ノート"
    Chart,             // "グラフ"
    Header,            // "ヘッダー"
    Footer,            // "フッター"
    Cell,              // "セル"
    SheetName,         // "シート名"
    TextLine,          // "テキスト行"
    PdfContent,        // "PDF本文"
    Formula,           // "数式"
    ConditionalFormat, // "条件付き書式"
    Diagram,           // "図表"（SmartArt）
    NamedRange,        // "名前付き範囲"
    DataValidation,    // "入力規則"
    FieldCode,         // "フィールドコード"（HYPERLINK/XE のみ）
    TableName,         // "テーブル名"
    Slicer,            // "スライサー"
    AltText,           // "代替テキスト"
    SectionName,       // "セクション名"
    BuildingBlock,     // "文書パーツ"
    ShapeName,         // "図形名"
}

impl ItemType {
    /// CSV 出力・UI 表示用の日本語文字列を返す。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Property => "プロパティ",
            Self::Paragraph => "段落",
            Self::TextBox => "テキストボックス",
            Self::DrawingTextBox => "図形/テキストボックス",
            Self::HeaderFooter => "ヘッダー/フッター",
            Self::TableCell => "表セル",
            Self::Comment => "コメント",
            Self::Footnote => "脚注",
            Self::Endnote => "文末脚注",
            Self::RevisionDeleted => "変更履歴(削除)",
            Self::Text => "テキスト",
            Self::Note => "ノート",
            Self::Chart => "グラフ",
            Self::Header => "ヘッダー",
            Self::Footer => "フッター",
            Self::Cell => "セル",
            Self::SheetName => "シート名",
            Self::TextLine => "テキスト行",
            Self::PdfContent => "PDF本文",
            Self::Formula => "数式",
            Self::ConditionalFormat => "条件付き書式",
            Self::Diagram => "図表",
            Self::NamedRange => "名前付き範囲",
            Self::DataValidation => "入力規則",
            Self::FieldCode => "フィールドコード",
            Self::TableName => "テーブル名",
            Self::Slicer => "スライサー",
            Self::AltText => "代替テキスト",
            Self::SectionName => "セクション名",
            Self::BuildingBlock => "文書パーツ",
            Self::ShapeName => "図形名",
        }
    }
}

/// 検索結果の1件
#[derive(Clone, Debug)]
pub struct MatchResult {
    pub file_path: String,
    pub file_name: String,
    pub sheet_or_section: String,
    pub location: String,
    pub item_type: ItemType,
    pub highlighted: String,
    pub full_value: String,
    /// A2（複数キーワード一括検索）: `;` 区切りで指定した語のうち、この行の
    /// `full_value` にヒットした語（入力順）。表示・ソート・CSV 用の連結文字列は
    /// [`MatchResult::matched_terms_label`] に一本化している。
    /// 各パーサーは `Vec::new()` で初期化するだけで、値の計算は
    /// `searcher.rs::search_file`（`compute_matched_terms`）だけが行う
    /// （DP-SEARCH-1、詳細: `ARCHITECTURE.md` DP-SEARCH-1）。
    pub matched_terms: Vec<String>,
}

impl MatchResult {
    /// 「ヒットした語」列の表示・ソート・CSV 用の連結文字列（`"; "` 区切り、入力順）。
    pub fn matched_terms_label(&self) -> String {
        self.matched_terms.join("; ")
    }
}

/// S-3: CSV フォーミュラインジェクション対策
/// `=`, `+`, `-`, `@`, タブ, CR で始まる値を Excel が数式として実行しないようにシングルクォートを前置する。
/// ファイル名・パスは第三者が自由に付けられるため、ヒット内容の列だけでなく全ての文字列列に適用する。
/// 内部マーカー (\x01...\x02) を可読な【...】に戻してから出力する。
fn sanitize_csv(s: &str) -> String {
    let s = s.replace('\x01', "【").replace('\x02', "】");
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{}", s)
    } else {
        s
    }
}

/// 検索結果を `results.csv` として保存する（UTF-8 BOM 付き、8列純粋CSV）
fn write_results_csv(folder: &Path, results: &[MatchResult]) -> std::io::Result<()> {
    use std::io::Write;
    let path = folder.join("results.csv");
    let mut file = std::fs::File::create(path)?;
    file.write_all(b"\xEF\xBB\xBF")?;

    let mut wtr = csv::WriterBuilder::new()
        .has_headers(false)
        .from_writer(file);

    wtr.write_record([
        "ファイルパス",
        "ファイル名",
        "シート/セクション",
        "場所",
        "種別",
        "ヒットした語",
        "該当箇所",
        "完全な値",
    ])
    .map_err(|e| std::io::Error::other(e.to_string()))?;

    for r in results {
        wtr.write_record([
            &sanitize_csv(&r.file_path),
            &sanitize_csv(&r.file_name),
            &sanitize_csv(&r.sheet_or_section),
            &sanitize_csv(&r.location),
            r.item_type.as_str(),
            &sanitize_csv(&r.matched_terms_label()),
            &sanitize_csv(&r.highlighted),
            &sanitize_csv(&r.full_value),
        ])
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    }

    wtr.flush()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(())
}

/// スキップファイルを `skipped.csv` として保存する（UTF-8 BOM 付き、2列純粋CSV）
fn write_skipped_csv(folder: &Path, skipped: &[(String, String)]) -> std::io::Result<()> {
    use std::io::Write;
    let path = folder.join("skipped.csv");
    let mut file = std::fs::File::create(path)?;
    file.write_all(b"\xEF\xBB\xBF")?;

    let mut wtr = csv::WriterBuilder::new()
        .has_headers(false)
        .from_writer(file);

    wtr.write_record(["ファイルパス", "理由"])
        .map_err(|e| std::io::Error::other(e.to_string()))?;

    for (path_str, reason) in skipped {
        wtr.write_record([sanitize_csv(path_str), sanitize_csv(reason)])
            .map_err(|e| std::io::Error::other(e.to_string()))?;
    }

    wtr.flush()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(())
}

/// 検索結果をフォルダに保存する
///
/// - `results.csv`: 常に生成（結果0件でもヘッダー行は出力）
/// - `skipped.csv`: スキップが1件以上の場合のみ生成
///
/// JSON（検索条件）の保存は呼び出し側が `session::save_session` で行う。
pub fn save_results_to_folder(
    folder: &Path,
    results: &[MatchResult],
    skipped: &[(String, String)],
) -> std::io::Result<()> {
    write_results_csv(folder, results)?;
    if !skipped.is_empty() {
        write_skipped_csv(folder, skipped)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result_with_terms(terms: &[&str]) -> MatchResult {
        MatchResult {
            file_path: String::new(),
            file_name: String::new(),
            sheet_or_section: String::new(),
            location: String::new(),
            item_type: ItemType::Cell,
            highlighted: String::new(),
            full_value: String::new(),
            matched_terms: terms.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// 連結は `"; "` 区切り・入力順。語自体に `; ` を含んでも要素は崩さず連結だけする。
    #[test]
    fn matched_terms_label_joins_with_semicolon_space() {
        assert_eq!(result_with_terms(&[]).matched_terms_label(), "");
        assert_eq!(result_with_terms(&["a"]).matched_terms_label(), "a");
        assert_eq!(
            result_with_terms(&["apple", "banana"]).matched_terms_label(),
            "apple; banana"
        );
        assert_eq!(
            result_with_terms(&["a; b", "c"]).matched_terms_label(),
            "a; b; c"
        );
    }

    #[test]
    fn item_type_formula_as_str() {
        assert_eq!(ItemType::Formula.as_str(), "数式");
    }

    #[test]
    fn item_type_conditional_format_as_str() {
        assert_eq!(ItemType::ConditionalFormat.as_str(), "条件付き書式");
    }

    #[test]
    fn item_type_diagram_as_str() {
        assert_eq!(ItemType::Diagram.as_str(), "図表");
    }

    #[test]
    fn item_type_named_range_as_str() {
        assert_eq!(ItemType::NamedRange.as_str(), "名前付き範囲");
    }

    #[test]
    fn item_type_data_validation_as_str() {
        assert_eq!(ItemType::DataValidation.as_str(), "入力規則");
    }

    #[test]
    fn item_type_field_code_as_str() {
        assert_eq!(ItemType::FieldCode.as_str(), "フィールドコード");
    }

    #[test]
    fn item_type_table_name_as_str() {
        assert_eq!(ItemType::TableName.as_str(), "テーブル名");
    }

    #[test]
    fn item_type_slicer_as_str() {
        assert_eq!(ItemType::Slicer.as_str(), "スライサー");
    }

    #[test]
    fn item_type_alt_text_as_str() {
        assert_eq!(ItemType::AltText.as_str(), "代替テキスト");
    }

    #[test]
    fn item_type_section_name_as_str() {
        assert_eq!(ItemType::SectionName.as_str(), "セクション名");
    }

    #[test]
    fn item_type_building_block_as_str() {
        assert_eq!(ItemType::BuildingBlock.as_str(), "文書パーツ");
    }

    #[test]
    fn item_type_shape_name_as_str() {
        assert_eq!(ItemType::ShapeName.as_str(), "図形名");
    }

    #[test]
    fn item_type_all_variants_as_str() {
        // 既存テストで確認済みの10個（Formula/ConditionalFormat/Diagram/NamedRange/
        // DataValidation/FieldCode/TableName/Slicer/AltText/SectionName）は省略し、
        // 残り19 variant を検証
        assert_eq!(ItemType::Property.as_str(), "プロパティ");
        assert_eq!(ItemType::Paragraph.as_str(), "段落");
        assert_eq!(ItemType::TextBox.as_str(), "テキストボックス");
        assert_eq!(ItemType::DrawingTextBox.as_str(), "図形/テキストボックス");
        assert_eq!(ItemType::HeaderFooter.as_str(), "ヘッダー/フッター");
        assert_eq!(ItemType::TableCell.as_str(), "表セル");
        assert_eq!(ItemType::Comment.as_str(), "コメント");
        assert_eq!(ItemType::Footnote.as_str(), "脚注");
        assert_eq!(ItemType::Endnote.as_str(), "文末脚注");
        assert_eq!(ItemType::RevisionDeleted.as_str(), "変更履歴(削除)");
        assert_eq!(ItemType::Text.as_str(), "テキスト");
        assert_eq!(ItemType::Note.as_str(), "ノート");
        assert_eq!(ItemType::Chart.as_str(), "グラフ");
        assert_eq!(ItemType::Header.as_str(), "ヘッダー");
        assert_eq!(ItemType::Footer.as_str(), "フッター");
        assert_eq!(ItemType::Cell.as_str(), "セル");
        assert_eq!(ItemType::SheetName.as_str(), "シート名");
        assert_eq!(ItemType::TextLine.as_str(), "テキスト行");
        assert_eq!(ItemType::PdfContent.as_str(), "PDF本文");
    }

    #[test]
    fn save_results_csv_written() -> std::io::Result<()> {
        let temp_dir = tempfile::TempDir::new()?;
        let folder = temp_dir.path();

        let result = MatchResult {
            file_path: "test_path".to_string(),
            file_name: "test_file.xlsx".to_string(),
            sheet_or_section: "Sheet1".to_string(),
            location: "A1".to_string(),
            item_type: ItemType::Cell,
            highlighted: "test".to_string(),
            full_value: "test value".to_string(),
            matched_terms: Vec::new(),
        };

        save_results_to_folder(folder, &[result], &[])?;

        let results_csv_path = folder.join("results.csv");
        assert!(results_csv_path.exists(), "results.csv should be created");

        let content = std::fs::read(&results_csv_path)?;
        assert!(
            content.starts_with(b"\xEF\xBB\xBF"),
            "results.csv should start with UTF-8 BOM"
        );

        let skipped_csv_path = folder.join("skipped.csv");
        assert!(
            !skipped_csv_path.exists(),
            "skipped.csv should not exist when skipped is empty"
        );

        Ok(())
    }

    #[test]
    fn save_skipped_csv_written_when_nonempty() -> std::io::Result<()> {
        let temp_dir = tempfile::TempDir::new()?;
        let folder = temp_dir.path();

        let skipped = vec![(
            "path/to/file.docx".to_string(),
            "パスワード保護".to_string(),
        )];

        save_results_to_folder(folder, &[], &skipped)?;

        let results_csv_path = folder.join("results.csv");
        assert!(
            results_csv_path.exists(),
            "results.csv should be created even when results is empty"
        );

        let skipped_csv_path = folder.join("skipped.csv");
        assert!(
            skipped_csv_path.exists(),
            "skipped.csv should be created when skipped is nonempty"
        );

        let content = std::fs::read(&skipped_csv_path)?;
        assert!(
            content.starts_with(b"\xEF\xBB\xBF"),
            "skipped.csv should start with UTF-8 BOM"
        );

        Ok(())
    }

    /// S-3: 数式として解釈されうる値で始まるセルは、全列・両 CSV でシングルクォートが前置される。
    /// ファイル名は攻撃者が自由に付けられるため、ヒット内容の列だけでなくパス系の列も対象。
    #[test]
    fn csv_formula_prefix_is_neutralized_in_every_column() -> std::io::Result<()> {
        let temp_dir = tempfile::TempDir::new()?;
        let folder = temp_dir.path();

        let result = MatchResult {
            file_path: "=cmd|' /c calc'!A1".to_string(),
            file_name: "+evil.xlsx".to_string(),
            sheet_or_section: "-sheet".to_string(),
            location: "@A1".to_string(),
            item_type: ItemType::Cell,
            highlighted: "=1+1".to_string(),
            full_value: "\t=1+1".to_string(),
            matched_terms: vec!["\r=x".to_string()],
        };
        let skipped = vec![("=bad.docx".to_string(), "@reason".to_string())];

        save_results_to_folder(folder, &[result], &skipped)?;

        let read_rows = |name: &str| -> std::io::Result<Vec<csv::StringRecord>> {
            let bytes = std::fs::read(folder.join(name))?;
            let mut rdr = csv::ReaderBuilder::new()
                .has_headers(false)
                .from_reader(&bytes[3..]);
            Ok(rdr.records().map(|r| r.unwrap()).collect())
        };
        for name in ["results.csv", "skipped.csv"] {
            for row in read_rows(name)?.iter().skip(1) {
                for (i, cell) in row.iter().enumerate() {
                    // item_type（種別）は固定ラベルなので対象外
                    if name == "results.csv" && i == 4 {
                        continue;
                    }
                    assert!(
                        cell.starts_with('\''),
                        "{name} 列{i} にクォートが前置されていない: {cell:?}"
                    );
                }
            }
        }
        Ok(())
    }
}
