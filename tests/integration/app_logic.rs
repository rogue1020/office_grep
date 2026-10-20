//! app_logic.rs の純粋関数群に対する外部統合テスト
//!
//! `src/app_logic.rs` の `#[cfg(test)]` 内部テストを補完し、
//! 公開 API として呼び出す形式で動作を検証する。

use office_grep::app_logic::{
    ResultColumn, SortOrderKey, build_criteria, compare_sort_keys, compute_sorted_order,
    format_badge, is_body_item, location_copy_text, location_label, parse_naive_date, shorten_path,
    sort_keys,
};
use office_grep::result::{ItemType, MatchResult};
use office_grep::session::FormState;

// ────────────────────────────────────────────────────────────────
// ヘルパー
// ────────────────────────────────────────────────────────────────

/// テスト用 MatchResult を組み立てるヘルパー。
/// `item_type` は `ItemType::Cell` で固定。変更が必要な場合は直接構築する。
fn make_cell_result(file_path: &str, sheet: &str, location: &str) -> MatchResult {
    MatchResult {
        file_path: file_path.to_string(),
        file_name: file_path.to_string(),
        sheet_or_section: sheet.to_string(),
        location: location.to_string(),
        item_type: ItemType::Cell,
        highlighted: String::new(),
        full_value: String::new(),
        matched_terms: Vec::new(),
    }
}

// ────────────────────────────────────────────────────────────────
// shorten_path
// ────────────────────────────────────────────────────────────────

/// max_chars 以内のパスは変更なしで返る
#[test]
fn shorten_path_within_limit_is_unchanged() {
    assert_eq!(shorten_path("short", 10), "short");
}

/// ちょうど max_chars 文字のパスも変更なし
#[test]
fn shorten_path_exact_limit_is_unchanged() {
    assert_eq!(shorten_path("1234567890", 10), "1234567890");
}

/// max_chars を超える場合は "..." + 末尾 max_chars 文字になる
#[test]
fn shorten_path_over_limit_gets_ellipsis_prefix() {
    let result = shorten_path("very/long/path/here", 10);
    assert!(result.starts_with("..."), "省略形式は '...' で始まる");
    // "..." (3文字) + 末尾10文字 = 合計13文字
    assert_eq!(result.chars().count(), 13);
}

/// 末尾部分が保持されている（末尾優先省略）
#[test]
fn shorten_path_preserves_tail() {
    let path = "aaa/bbb/ccc/ddd/target.xlsx";
    let result = shorten_path(path, 12);
    assert!(
        result.ends_with("target.xlsx"),
        "末尾のファイル名が保持される: {result}"
    );
}

/// Windows バックスラッシュパスでも動作する
#[test]
fn shorten_path_windows_backslash() {
    let path = r"C:\Users\username\Documents\very_long_folder\file.xlsx";
    let result = shorten_path(path, 20);
    assert!(result.starts_with("..."));
    assert_eq!(result.chars().count(), 23); // "..."(3) + 20文字
}

/// max_chars=0 は "..." + パス全体（省略なし）になる
/// 実装: count - 0 == count 番目の文字インデックスが None → start=0 → path 全体を使用
#[test]
fn shorten_path_zero_max_chars_returns_ellipsis_plus_full_path() {
    let result = shorten_path("some/path", 0);
    assert_eq!(result, "...some/path");
}

// ────────────────────────────────────────────────────────────────
// location_copy_text
// ────────────────────────────────────────────────────────────────

/// `file_name`（表示中の相対パス）まで指定して結果行を作る。
fn result_with(
    file_path: &str,
    file_name: &str,
    sheet: &str,
    location: &str,
    item_type: ItemType,
) -> MatchResult {
    MatchResult {
        file_name: file_name.to_string(),
        item_type,
        ..make_cell_result(file_path, sheet, location)
    }
}

/// Excel（xlsx/xlsm/xls）のセル番地・範囲は従来どおり "シート名!場所"（`$` 付き・範囲・
/// 大文字拡張子も同様）。
#[test]
fn location_copy_text_excel_cell_or_range_is_sheet_bang_location() {
    for (path, sheet, loc, want) in [
        ("C:/test.xlsx", "Sheet1", "A1", "Sheet1!A1"),
        ("D:/data.xlsm", "集計", "Z100", "集計!Z100"),
        ("C:/old.xls", "Sheet2", "B5", "Sheet2!B5"),
        ("C:/TEST.XLSX", "Sheet1", "$B$5", "Sheet1!$B$5"),
        ("C:/test.xlsx", "Sheet1", "A1:A10", "Sheet1!A1:A10"),
        ("C:/test.xlsx", "Sheet1", "$A$1:$C$3", "Sheet1!$A$1:$C$3"),
    ] {
        let r = make_cell_result(path, sheet, loc);
        assert_eq!(location_copy_text(&r), want, "{path} {sheet} {loc}");
    }
}

/// Excel の図形行（場所 `図形`）はセル番地ではないので `Sheet1!図形` にならず、
/// ファイル名・シート・場所をスペース連結する。
#[test]
fn location_copy_text_excel_shape_row_is_space_joined() {
    let r = result_with(
        "C:/r/book.xlsx",
        "book.xlsx",
        "Sheet1",
        "図形",
        ItemType::Cell,
    );
    assert_eq!(location_copy_text(&r), "book.xlsx Sheet1 図形");
}

/// 名前付き範囲（場所 `Data!$B$2`）が `Data!Data!$B$2` に壊れない。
#[test]
fn location_copy_text_excel_named_range_is_not_doubled() {
    let r = result_with(
        "C:/r/book.xlsx",
        "book.xlsx",
        "Data",
        "Data!$B$2",
        ItemType::Cell,
    );
    assert_eq!(location_copy_text(&r), "book.xlsx Data Data!$B$2");
}

/// Excel でもシート名が空ならセル番地形式にはしない（空欄は連結から除く）。
#[test]
fn location_copy_text_excel_empty_sheet_falls_back_to_join() {
    let r = result_with("C:/r/book.xlsx", "book.xlsx", "", "A1", ItemType::Cell);
    assert_eq!(location_copy_text(&r), "book.xlsx A1");
}

/// docx は "ファイル名 区分 場所"。
#[test]
fn location_copy_text_docx_joins_file_section_location() {
    let r = result_with(
        "C:/r/基本設計.docx",
        "基本設計.docx",
        "本文",
        "脚注/表1[行1列1]",
        ItemType::Paragraph,
    );
    assert_eq!(
        location_copy_text(&r),
        "基本設計.docx 本文 脚注/表1[行1列1]"
    );
}

/// 場所が空（PDF・PPT 本文など）は空欄を除いて連結する。
#[test]
fn location_copy_text_empty_location_is_omitted() {
    let r = result_with(
        "C:/r/手順書.pdf",
        "手順書.pdf",
        "ページ3",
        "",
        ItemType::Paragraph,
    );
    assert_eq!(location_copy_text(&r), "手順書.pdf ページ3");
}

/// 区分が `-`（テキストファイル）は連結から除く。
#[test]
fn location_copy_text_dash_section_is_omitted() {
    let r = result_with(
        "C:/r/README.txt",
        "README.txt",
        "-",
        "12行",
        ItemType::Paragraph,
    );
    assert_eq!(location_copy_text(&r), "README.txt 12行");
}

/// ods はセル番地でも Excel 形式（`!`）にしない。
#[test]
fn location_copy_text_ods_is_not_excel_form() {
    let r = result_with("C:/r/calc.ods", "calc.ods", "Sheet1", "B5", ItemType::Cell);
    assert_eq!(location_copy_text(&r), "calc.ods Sheet1 B5");
}

/// pptx（スライド番号が区分、場所が空）。
#[test]
fn location_copy_text_pptx_slide_without_location() {
    let r = result_with(
        "C:/r/deck.pptx",
        "deck.pptx",
        "スライド2",
        "",
        ItemType::Paragraph,
    );
    assert_eq!(location_copy_text(&r), "deck.pptx スライド2");
}

/// 拡張子なしのファイルはセル番地形式にしない。
#[test]
fn location_copy_text_no_extension_is_space_joined() {
    let r = result_with("C:/r/noext", "noext", "Sheet1", "A1", ItemType::Cell);
    assert_eq!(location_copy_text(&r), "noext Sheet1 A1");
}

/// Excel でも場所が空なら `!` 形式にならない。
#[test]
fn location_copy_text_excel_empty_location_is_space_joined() {
    let r = result_with("C:/r/book.xlsx", "book.xlsx", "Sheet1", "", ItemType::Cell);
    assert_eq!(location_copy_text(&r), "book.xlsx Sheet1");
}

/// セル番地・範囲ではない場所文字列（表形式）は `!` 形式にならない。
#[test]
fn location_copy_text_excel_non_cell_locations_are_space_joined() {
    for loc in [
        "(シート名)",
        "ヘッダー",
        "A1:",
        ":A1",
        "A1:A10 C1:C10",
        "A1,B2",
        "1A",
        "ABCD1",
        "A",
        "Sheet1!A1",
        "Data!$B$2",
        "図形",
    ] {
        let r = result_with("C:/r/book.xlsx", "book.xlsx", "Sheet1", loc, ItemType::Cell);
        assert_eq!(
            location_copy_text(&r),
            format!("book.xlsx Sheet1 {loc}"),
            "場所 {loc:?}"
        );
    }
}

/// 場所にセル参照 / sqref を入れる種別（セル・数式・条件付き書式・入力規則・コメント。
/// `src/excel/xlsx.rs` / `xls.rs` が cell_ref / sqref を location に渡す）は `!` 形式。
#[test]
fn location_copy_text_excel_cell_bound_item_types_use_bang_form() {
    for t in [
        ItemType::Cell,
        ItemType::Formula,
        ItemType::ConditionalFormat,
        ItemType::DataValidation,
        ItemType::Comment,
    ] {
        let r = result_with("C:/r/book.xlsx", "book.xlsx", "Sheet1", "B2:C3", t.clone());
        assert_eq!(location_copy_text(&r), "Sheet1!B2:C3", "{t:?}");
    }
}

/// 場所がラベルや名前の種別は、たまたまセル番地の形（`Rev1` `ID2` `A1`）でも `!` 形式に
/// しない（ユーザー定義プロパティ名 `Rev1` が `ドキュメントプロパティ!Rev1` になる不具合の回帰）。
#[test]
fn location_copy_text_excel_non_cell_item_types_are_space_joined_even_if_cell_shaped() {
    for t in [
        ItemType::Property,
        ItemType::SheetName,
        ItemType::NamedRange,
        ItemType::ShapeName,
        ItemType::Chart,
        ItemType::HeaderFooter,
        ItemType::TableName,
        ItemType::Slicer,
        ItemType::DrawingTextBox,
        ItemType::AltText,
    ] {
        let r = result_with(
            "C:/r/book.xlsx",
            "book.xlsx",
            "ドキュメントプロパティ",
            "Rev1",
            t.clone(),
        );
        assert_eq!(
            location_copy_text(&r),
            "book.xlsx ドキュメントプロパティ Rev1",
            "{t:?}"
        );
    }
}

/// `location_label` 用に、ファイル名をパスと同じにして結果行を作る。
fn hit(path: &str, sheet: &str, loc: &str, t: ItemType) -> MatchResult {
    result_with(path, path, sheet, loc, t)
}

#[test]
fn location_label_excel_cell_is_sheet_bang_cell() {
    let r = hit("C:/a/book.xlsx", "DMD", "C14", ItemType::Cell);
    assert_eq!(location_label(&r), "DMD!C14");
}

#[test]
fn location_label_excel_non_cell_row_is_space_joined_without_file_name() {
    let r = hit("C:/a/book.xlsx", "Sheet1", "図形", ItemType::ShapeName);
    assert_eq!(location_label(&r), "Sheet1 図形");
}

#[test]
fn location_label_joins_section_and_location_and_drops_empty_and_dash() {
    let pdf = hit("C:/a/手順書.pdf", "ページ1", "行8", ItemType::PdfContent);
    assert_eq!(location_label(&pdf), "ページ1 行8");
    let ppt = hit("C:/a/deck.pptx", "スライド12", "", ItemType::Text);
    assert_eq!(location_label(&ppt), "スライド12");
    let txt = hit("C:/a/README.txt", "-", "65行", ItemType::TextLine);
    assert_eq!(location_label(&txt), "65行");
    let none = hit("C:/a/x.txt", "", "", ItemType::TextLine);
    assert_eq!(location_label(&none), "");
}

#[test]
fn is_body_item_accepts_exactly_the_six_body_types() {
    use ItemType::*;
    let body = [Paragraph, Text, Cell, TableCell, TextLine, PdfContent];
    let non_body = [
        Property,
        TextBox,
        DrawingTextBox,
        HeaderFooter,
        Comment,
        Footnote,
        Endnote,
        RevisionDeleted,
        Note,
        Chart,
        Header,
        Footer,
        SheetName,
        Formula,
        ConditionalFormat,
        Diagram,
        NamedRange,
        DataValidation,
        FieldCode,
        TableName,
        Slicer,
        AltText,
        SectionName,
        BuildingBlock,
        ShapeName,
    ];
    for t in &body {
        assert!(is_body_item(t), "{t:?}");
    }
    for t in &non_body {
        assert!(!is_body_item(t), "{t:?}");
    }
    assert_eq!(body.len() + non_body.len(), 31, "ItemType のバリアント数");
}

#[test]
fn format_badge_follows_parser_registry_classification() {
    for (path, want) in [
        ("a.xlsx", "XLS"),
        ("a.ods", "XLS"),
        ("a.docx", "DOC"),
        ("a.odt", "DOC"),
        ("a.pptx", "PPT"),
        ("a.odp", "PPT"),
        ("a.pdf", "PDF"),
        ("a.md", "TXT"),
        ("Makefile", "TXT"),
    ] {
        assert_eq!(format_badge(path), want, "{path}");
    }
}

// ────────────────────────────────────────────────────────────────
// sort_keys の先頭キー（選択列のキー）
// ────────────────────────────────────────────────────────────────

/// Folder: 親ディレクトリ名（小文字）
#[test]
fn sort_keys_head_folder_returns_lowercase_parent_dir() {
    let r = make_cell_result("Parent\\Child.xlsx", "Sheet1", "A1");
    assert_eq!(sort_keys(&r, ResultColumn::Folder)[0], "parent");
}

/// Folder: 深いパスでもフルの親パスをすべて返す
#[test]
fn sort_keys_head_folder_deep_path_returns_full_parent_path() {
    let r = make_cell_result("a\\b\\c\\file.xlsx", "Sheet1", "A1");
    assert_eq!(sort_keys(&r, ResultColumn::Folder)[0], "a\\b\\c");
}

/// FileName: ファイル名（小文字）
#[test]
fn sort_keys_head_file_name_returns_lowercase_filename() {
    let r = make_cell_result("Parent\\Report.XLSX", "Sheet1", "A1");
    assert_eq!(sort_keys(&r, ResultColumn::FileName)[0], "report.xlsx");
}

/// Format: 形式バッジ（小文字）。拡張子の大小や種類が違っても同じ形式なら同じキー。
#[test]
fn sort_keys_head_format_returns_lowercase_badge() {
    let r = make_cell_result("dir\\file.DOCX", "Section1", "p.1");
    assert_eq!(sort_keys(&r, ResultColumn::Format)[0], "doc");
    let r = make_cell_result("dir\\book.xlsm", "Sheet1", "A1");
    assert_eq!(sort_keys(&r, ResultColumn::Format)[0], "xls");
}

/// Location: シートと場所を `\0` でつないだキー（`natural_key` 済み・小文字）
#[test]
fn sort_keys_head_location_joins_sheet_and_location() {
    let r = make_cell_result("test.xlsx", "DataSheet", "B5");
    assert_eq!(
        sort_keys(&r, ResultColumn::Location)[0],
        "datasheet\u{0}b0000000005"
    );
}

/// 該当箇所列（ソート対象外）の先頭キーは空文字
#[test]
fn sort_keys_head_match_column_is_empty() {
    let r = make_cell_result("test.xlsx", "Sheet1", "A1");
    assert_eq!(sort_keys(&r, ResultColumn::Match)[0], "");
}

// ────────────────────────────────────────────────────────────────
// parse_naive_date
// ────────────────────────────────────────────────────────────────

/// 有効な "YYYY-MM-DD" 形式は Some を返す（公開 API として呼び出せることを確認する最低限のテスト）
#[test]
fn parse_naive_date_valid_iso_format() {
    let result = parse_naive_date("2024-01-15");
    assert_eq!(
        result,
        Some(chrono::NaiveDate::from_ymd_opt(2024, 1, 15).unwrap())
    );
}

/// うるう年の 2/29 も有効
#[test]
fn parse_naive_date_leap_day_is_valid() {
    let result = parse_naive_date("2024-02-29");
    assert_eq!(
        result,
        Some(chrono::NaiveDate::from_ymd_opt(2024, 2, 29).unwrap())
    );
}

/// 完全に無効な文字列は None
#[test]
fn parse_naive_date_non_date_string_returns_none() {
    assert_eq!(parse_naive_date("not-a-date"), None);
}

/// 存在しない日付（月が 13）は None
#[test]
fn parse_naive_date_invalid_month_returns_none() {
    assert_eq!(parse_naive_date("2024-13-01"), None);
}

/// うるう年でない年の 2/29 は None
#[test]
fn parse_naive_date_non_leap_feb29_returns_none() {
    assert_eq!(parse_naive_date("2023-02-29"), None);
}

/// 前後の空白はトリムされて有効日付として解釈される
#[test]
fn parse_naive_date_with_surrounding_whitespace() {
    let result = parse_naive_date("  2024-06-01  ");
    assert_eq!(
        result,
        Some(chrono::NaiveDate::from_ymd_opt(2024, 6, 1).unwrap())
    );
}

// ────────────────────────────────────────────────────────────────
// build_criteria
// ────────────────────────────────────────────────────────────────

/// folder_path の前後空白がトリムされる
#[test]
fn build_criteria_folder_path_trimmed() {
    let form = FormState {
        folder_path: "  C:/work  ".to_string(),
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(c.folder_path, std::path::PathBuf::from("C:/work"));
}

/// actual_pattern / actual_exclude がそのまま criteria に渡る
#[test]
fn build_criteria_pattern_and_exclude_passed_through() {
    let form = FormState::default();
    let c = build_criteria(
        &form,
        "search_pattern".to_string(),
        "exclude_pattern".to_string(),
        false,
        vec![],
    );
    assert_eq!(c.search_pattern, "search_pattern");
    assert_eq!(c.exclude_pattern, "exclude_pattern");
}

/// フラグ系フィールドが FormState から正しくコピーされる
#[test]
fn build_criteria_flags_copied_from_form() {
    let form = FormState {
        use_regex: true,
        case_sensitive: true,
        distinguish_width: true,
        skip_strikethrough: true,
        include_formulas: true,
        pdf_fuzzy_whitespace: true,
        include_subfolders: false,
        exclude_hidden: true,
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert!(c.use_regex);
    assert!(c.case_sensitive);
    assert!(c.distinguish_width);
    assert!(c.skip_strikethrough);
    assert!(c.include_formulas);
    assert!(c.pdf_fuzzy_whitespace);
    assert!(!c.include_subfolders);
    assert!(c.exclude_hidden);
}

/// ターゲット種別フラグが FormState から正しくコピーされる
#[test]
fn build_criteria_target_flags_copied() {
    let form = FormState {
        target_excel: true,
        target_word: false,
        target_powerpoint: true,
        target_pdf: false,
        target_text: true,
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert!(c.target_excel);
    assert!(!c.target_word);
    assert!(c.target_powerpoint);
    assert!(!c.target_pdf);
    assert!(c.target_text);
}

/// 有効な max_file_size_mb_str がパースされる
#[test]
fn build_criteria_valid_max_file_size_parsed() {
    let form = FormState {
        max_file_size_mb_str: "100".to_string(),
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(c.max_file_size_mb, 100);
}

/// 無効な max_file_size_mb_str はデフォルト 50 になる
#[test]
fn build_criteria_invalid_max_file_size_defaults_to_50() {
    let form = FormState {
        max_file_size_mb_str: "abc".to_string(),
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(c.max_file_size_mb, 50);
}

/// max_file_size_mb は 10,240 MB を上限にクランプされる
#[test]
fn build_criteria_max_file_size_clamped_at_10240() {
    let form = FormState {
        max_file_size_mb_str: "99999999".to_string(),
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(c.max_file_size_mb, 10_240);
}

/// 有効な search_timeout_str がパースされる
#[test]
fn build_criteria_valid_timeout_parsed() {
    let form = FormState {
        search_timeout_str: "120".to_string(),
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(c.search_timeout_secs, 120);
}

/// 無効な search_timeout_str はデフォルト 60 になる
#[test]
fn build_criteria_invalid_timeout_defaults_to_60() {
    let form = FormState {
        search_timeout_str: "x".to_string(),
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(c.search_timeout_secs, 60);
}

/// search_timeout_secs は 86,400 秒（24時間）を上限にクランプされる
#[test]
fn build_criteria_timeout_clamped_at_86400() {
    let form = FormState {
        search_timeout_str: "99999999".to_string(),
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(c.search_timeout_secs, 86_400);
}

/// background_mode が引数からそのまま伝播される
#[test]
fn build_criteria_background_mode_propagated() {
    let form = FormState::default();
    let c = build_criteria(&form, String::new(), String::new(), true, vec![]);
    assert!(c.background_mode);
}

/// restrict_to_files が引数からそのまま伝播される
#[test]
fn build_criteria_restrict_to_files_propagated() {
    let files = vec![
        std::path::PathBuf::from("C:/a.xlsx"),
        std::path::PathBuf::from("C:/b.docx"),
    ];
    let form = FormState::default();
    let c = build_criteria(&form, String::new(), String::new(), false, files.clone());
    assert_eq!(c.restrict_to_files, files);
}

/// 日付フィールドが正しくパースされて criteria に入る
#[test]
fn build_criteria_date_fields_parsed() {
    let form = FormState {
        modified_after_str: "2024-01-01".to_string(),
        modified_before_str: "2024-12-31".to_string(),
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(
        c.modified_after,
        Some(chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap())
    );
    assert_eq!(
        c.modified_before,
        Some(chrono::NaiveDate::from_ymd_opt(2024, 12, 31).unwrap())
    );
}

/// 無効な日付文字列は None になる
#[test]
fn build_criteria_invalid_date_becomes_none() {
    let form = FormState {
        modified_after_str: "invalid".to_string(),
        modified_before_str: "also-bad".to_string(),
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(c.modified_after, None);
    assert_eq!(c.modified_before, None);
}

/// filename_filter / exclude_filter / exclude_folder_pattern の前後空白がトリムされる
#[test]
fn build_criteria_filter_strings_trimmed() {
    let form = FormState {
        filename_filter: "  *.xlsx  ".to_string(),
        exclude_filter: "  ~$*  ".to_string(),
        exclude_folder_pattern: "  .git;backup  ".to_string(),
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(c.filename_filter, "*.xlsx");
    assert_eq!(c.exclude_filter, "~$*");
    assert_eq!(c.exclude_folder_pattern, ".git;backup");
}

/// max_search_threads が FormState からそのまま引き継がれる
#[test]
fn build_criteria_max_search_threads_copied() {
    let form = FormState {
        max_search_threads: 4,
        ..FormState::default()
    };
    let c = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(c.max_search_threads, 4);
}

// build_criteria は max_search_threads をクランプしない（apply_session の責務）
#[test]
fn build_criteria_max_search_threads_not_clamped() {
    let form = FormState {
        max_search_threads: 9999,
        ..FormState::default()
    };
    let criteria = build_criteria(&form, String::new(), String::new(), false, vec![]);
    assert_eq!(
        criteria.max_search_threads, 9999,
        "build_criteria は max_search_threads をクランプしない（apply_session の責務）"
    );
}

// ────────────────────────────────────────────────────────────────
// sort_keys / compare_sort_keys — 到着順非依存の検証
// ────────────────────────────────────────────────────────────────

/// 本番の並べ替えパイプライン（`app_logic::compute_sorted_order`）をそのまま呼ぶ。
///
/// **手書きで再現してはいけない。** 以前はここに `app.rs` の構築部と同じ処理を
/// コピーしていたため、本番側のキャッシュ再計算が壊れてもこのテスト群は緑のまま通った。
/// 引数の形を揃えるためだけの薄いラッパーに留めること。
fn sort_indices(results: &[MatchResult], col: ResultColumn, ascending: bool) -> Vec<usize> {
    compute_sorted_order(
        results,
        &SortOrderKey {
            result_len: results.len(),
            sort_column: Some(col),
            ascending,
        },
    )
}

/// 並べ替え結果を比較可能な形（表示される値の列）に落とす。
fn rendered(results: &[MatchResult], order: &[usize]) -> Vec<String> {
    order
        .iter()
        .map(|&i| {
            let r = &results[i];
            format!(
                "{}|{}|{}|{}|{}",
                r.file_name,
                r.sheet_or_section,
                r.location,
                r.item_type.as_str(),
                r.highlighted
            )
        })
        .collect()
}

/// pptx のスライド本文マッチを模したデータ（location が空文字）。
fn pptx_paragraph(slide: &str, text: &str) -> MatchResult {
    MatchResult {
        file_path: "deck.pptx".to_string(),
        file_name: "deck.pptx".to_string(),
        sheet_or_section: slide.to_string(),
        location: String::new(),
        item_type: ItemType::Text,
        highlighted: text.to_string(),
        full_value: text.to_string(),
        matched_terms: Vec::new(),
    }
}

/// 検索結果は rayon ワーカーから mpsc で送られるため到着順が非決定的。
/// 入力順を入れ替えても並べ替え後の見え方が変わらないことを固定する。
#[test]
fn sort_is_independent_of_arrival_order() {
    let a = pptx_paragraph("スライド2", "案A");
    let b = pptx_paragraph("スライド10", "案B");
    let c = pptx_paragraph("スライド2", "案C");
    let d = pptx_paragraph("スライド1", "案D");

    let forward = vec![a.clone(), b.clone(), c.clone(), d.clone()];
    let reversed = vec![d, c, b, a];

    for col in [
        ResultColumn::Format,
        ResultColumn::Folder,
        ResultColumn::FileName,
        ResultColumn::MatchedTerms,
        ResultColumn::Location,
    ] {
        for asc in [true, false] {
            let x = rendered(&forward, &sort_indices(&forward, col, asc));
            let y = rendered(&reversed, &sort_indices(&reversed, col, asc));
            assert_eq!(
                x, y,
                "col={col:?} ascending={asc}: 到着順で並びが変わってはいけない"
            );
        }
    }
}

/// 場所列のソートでシート部分が数値順になること（スライド1 < 2 < 10 < 11）。
#[test]
fn sort_by_section_orders_slides_numerically() {
    let results = vec![
        pptx_paragraph("スライド11", "e"),
        pptx_paragraph("スライド2", "b"),
        pptx_paragraph("スライド1", "a"),
        pptx_paragraph("スライド10", "d"),
    ];
    let order = sort_indices(&results, ResultColumn::Location, true);
    let sections: Vec<&str> = order
        .iter()
        .map(|&i| results[i].sheet_or_section.as_str())
        .collect();
    assert_eq!(
        sections,
        ["スライド1", "スライド2", "スライド10", "スライド11"]
    );
}

/// 場所列（セル参照）のソートが数値順になること（B5 < B10）。
#[test]
fn sort_by_location_orders_cell_rows_numerically() {
    let results = vec![
        make_cell_result("book.xlsx", "Sheet1", "B10"),
        make_cell_result("book.xlsx", "Sheet1", "B5"),
        make_cell_result("book.xlsx", "Sheet1", "B2"),
    ];
    let order = sort_indices(&results, ResultColumn::Location, true);
    let locs: Vec<&str> = order
        .iter()
        .map(|&i| results[i].location.as_str())
        .collect();
    assert_eq!(locs, ["B2", "B5", "B10"]);
}

/// 形式で降順にしても、同一形式内のファイル名は昇順のまま保たれること。
#[test]
fn descending_primary_keeps_filenames_ascending() {
    let results = vec![
        make_cell_result("dir\\c.xlsx", "Sheet1", "A1"),
        make_cell_result("dir\\a.xlsx", "Sheet1", "A1"),
        make_cell_result("dir\\b.xlsx", "Sheet1", "A1"),
    ];
    let order = sort_indices(&results, ResultColumn::Format, false);
    let names: Vec<&str> = order
        .iter()
        .map(|&i| results[i].file_name.as_str())
        .collect();
    assert_eq!(names, ["dir\\a.xlsx", "dir\\b.xlsx", "dir\\c.xlsx"]);
}

/// 二段キャッシュ（ソート順序を絞り込みと分離）が依存する不変条件。
///
/// 「全件をソートしてから絞り込む」結果は「絞り込んでからソートする」結果と一致する。
/// 全順序である限り成り立つが、`compare_sort_keys` が全順序を成すことの確認も兼ねる。
#[test]
fn filtering_a_sorted_list_equals_sorting_the_filtered_list() {
    let results: Vec<MatchResult> = (0..40)
        .map(|i| {
            let mut r = make_cell_result(
                &format!("dir{}/report{}.xlsx", i % 4, i % 7),
                &format!("Sheet{}", i % 5),
                &format!("B{}", (i * 13) % 30),
            );
            r.highlighted = format!("...\u{1}語{i}\u{2}...");
            r
        })
        .collect();

    let keep = |r: &MatchResult| r.file_name.contains("report3") || r.file_name.contains("dir1");

    for col in [
        ResultColumn::Format,
        ResultColumn::Folder,
        ResultColumn::FileName,
        ResultColumn::MatchedTerms,
        ResultColumn::Location,
    ] {
        for asc in [true, false] {
            // ソートしてから絞り込む
            let sorted_then_filtered: Vec<usize> = sort_indices(&results, col, asc)
                .into_iter()
                .filter(|&i| keep(&results[i]))
                .collect();

            // 絞り込んでからソートする（変更前の順序）
            let subset: Vec<usize> = (0..results.len()).filter(|&i| keep(&results[i])).collect();
            let mut keyed: Vec<(Vec<String>, usize)> = subset
                .iter()
                .map(|&i| (sort_keys(&results[i], col), i))
                .collect();
            keyed.sort_unstable_by(|a, b| compare_sort_keys(&a.0, &b.0, asc));
            let filtered_then_sorted: Vec<usize> = keyed.into_iter().map(|(_, i)| i).collect();

            assert_eq!(
                rendered(&results, &sorted_then_filtered),
                rendered(&results, &filtered_then_sorted),
                "col={col:?} ascending={asc}"
            );
        }
    }
}
