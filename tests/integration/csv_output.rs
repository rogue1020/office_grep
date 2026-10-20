use office_grep::result::{ItemType, MatchResult, save_results_to_folder};

fn dummy_result(file_path: &str) -> MatchResult {
    MatchResult {
        file_path: file_path.to_string(),
        file_name: file_path.to_string(),
        sheet_or_section: "Sheet1".to_string(),
        location: "A1".to_string(),
        item_type: ItemType::Cell,
        highlighted: "matched".to_string(),
        full_value: "matched text".to_string(),
        matched_terms: Vec::new(),
    }
}

fn read_csv(path: &std::path::Path) -> String {
    let raw = std::fs::read(path).unwrap();
    // UTF-8 BOM を除去
    if raw.starts_with(b"\xEF\xBB\xBF") {
        String::from_utf8(raw[3..].to_vec()).unwrap()
    } else {
        String::from_utf8(raw).unwrap()
    }
}

/// results.csv は常に生成されること
#[test]
fn results_csv_always_created() {
    let dir = tempfile::TempDir::new().unwrap();
    save_results_to_folder(dir.path(), &[dummy_result("result.xlsx")], &[]).unwrap();
    assert!(dir.path().join("results.csv").exists());
}

/// results.csv は8列のヘッダーで始まること
#[test]
fn results_csv_has_header_row() {
    let dir = tempfile::TempDir::new().unwrap();
    save_results_to_folder(dir.path(), &[dummy_result("result.xlsx")], &[]).unwrap();
    let content = read_csv(&dir.path().join("results.csv"));
    assert!(
        content.starts_with("ファイルパス"),
        "results.csv はヘッダー行から始まること: {:?}",
        &content[..content.len().min(80)]
    );
}

/// A2（複数キーワード一括検索）: 8列ヘッダーで「ヒットした語」が
/// 「種別」と「該当箇所」の間にあること。
#[test]
fn results_csv_header_has_matched_terms_between_kind_and_match() {
    let dir = tempfile::TempDir::new().unwrap();
    save_results_to_folder(dir.path(), &[dummy_result("result.xlsx")], &[]).unwrap();
    let content = read_csv(&dir.path().join("results.csv"));
    let header = content.lines().next().unwrap();
    let cols: Vec<&str> = header.split(',').collect();
    assert_eq!(
        cols,
        vec![
            "ファイルパス",
            "ファイル名",
            "シート/セクション",
            "場所",
            "種別",
            "ヒットした語",
            "該当箇所",
            "完全な値",
        ],
        "8列の並びが仕様と一致しないこと: {:?}",
        cols
    );
}

/// matched_terms の値が「ヒットした語」列に出力されること。
#[test]
fn results_csv_contains_matched_terms_value() {
    let dir = tempfile::TempDir::new().unwrap();
    let mut r = dummy_result("multi.xlsx");
    r.matched_terms = vec!["apple".to_string(), "banana".to_string()];
    save_results_to_folder(dir.path(), &[r], &[]).unwrap();
    let content = read_csv(&dir.path().join("results.csv"));
    assert!(
        content.contains("apple; banana"),
        "matched_terms の値が CSV に出力されていること: {:?}",
        content
    );
}

/// results.csv に検索結果の内容が含まれること
#[test]
fn results_csv_contains_result_rows() {
    let dir = tempfile::TempDir::new().unwrap();
    save_results_to_folder(dir.path(), &[dummy_result("my_file.xlsx")], &[]).unwrap();
    let content = read_csv(&dir.path().join("results.csv"));
    assert!(content.contains("my_file.xlsx"));
    assert!(content.contains("matched text"));
}

/// results.csv は結果0件でもヘッダーのみ出力されること
#[test]
fn results_csv_header_only_when_empty() {
    let dir = tempfile::TempDir::new().unwrap();
    save_results_to_folder(dir.path(), &[], &[]).unwrap();
    let content = read_csv(&dir.path().join("results.csv"));
    // ヘッダー行のみ（行数=1）
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(
        lines.len(),
        1,
        "結果0件のとき results.csv はヘッダー1行のみ"
    );
    assert!(lines[0].starts_with("ファイルパス"));
}

/// スキップあり: skipped.csv が生成されること
#[test]
fn skipped_csv_created_when_skips_exist() {
    let dir = tempfile::TempDir::new().unwrap();
    let skipped = vec![(
        "path/to/scan.pdf".to_string(),
        "スキャンPDF（テキスト未検出）".to_string(),
    )];
    save_results_to_folder(dir.path(), &[], &skipped).unwrap();
    assert!(dir.path().join("skipped.csv").exists());
}

/// スキップなし: skipped.csv は生成されないこと
#[test]
fn skipped_csv_not_created_when_no_skips() {
    let dir = tempfile::TempDir::new().unwrap();
    save_results_to_folder(dir.path(), &[dummy_result("result.xlsx")], &[]).unwrap();
    assert!(
        !dir.path().join("skipped.csv").exists(),
        "スキップ0件のとき skipped.csv は生成されないこと"
    );
}

/// skipped.csv の内容にパスと理由が含まれること
#[test]
fn skipped_csv_contains_path_and_reason() {
    let dir = tempfile::TempDir::new().unwrap();
    let skipped = vec![(
        "path/to/scan.pdf".to_string(),
        "スキャンPDF（テキスト未検出）".to_string(),
    )];
    save_results_to_folder(dir.path(), &[], &skipped).unwrap();
    let content = read_csv(&dir.path().join("skipped.csv"));
    assert!(content.contains("path/to/scan.pdf"));
    assert!(content.contains("スキャンPDF（テキスト未検出）"));
}

/// skipped.csv は純粋2列CSV（混在セクションなし）であること
#[test]
fn skipped_csv_is_pure_two_column() {
    let dir = tempfile::TempDir::new().unwrap();
    let skipped = vec![(
        "a.pdf".to_string(),
        "スキャンPDF（テキスト未検出）".to_string(),
    )];
    save_results_to_folder(dir.path(), &[], &skipped).unwrap();
    let content = read_csv(&dir.path().join("skipped.csv"));
    // セクションヘッダー（#...）が含まれないこと
    assert!(
        !content.contains("# "),
        "skipped.csv にセクションヘッダーが混在しないこと"
    );
    // ヘッダー行が「ファイルパス」から始まること
    assert!(content.starts_with("ファイルパス"));
}

/// highlighted の \x01...\x02 マーカーが CSV では 【...】 に変換されること
#[test]
fn highlighted_markers_converted_to_brackets_in_csv() {
    let dir = tempfile::TempDir::new().unwrap();
    let mut r = dummy_result("test.xlsx");
    r.highlighted = "before \x01matched\x02 after".to_string();
    save_results_to_folder(dir.path(), &[r], &[]).unwrap();
    let content = read_csv(&dir.path().join("results.csv"));
    assert!(
        content.contains("【matched】"),
        "マーカーが【...】に変換されること: {:?}",
        &content[..content.len().min(200)]
    );
    assert!(!content.contains('\x01'), "\\x01 が残っていないこと");
}

/// = で始まる値はフォーミュラインジェクション対策でシングルクォートが前置されること
#[test]
fn formula_injection_prefix_added_for_equals() {
    let dir = tempfile::TempDir::new().unwrap();
    let mut r = dummy_result("test.xlsx");
    r.full_value = "=SUM(A1:B2)".to_string();
    save_results_to_folder(dir.path(), &[r], &[]).unwrap();
    let content = read_csv(&dir.path().join("results.csv"));
    assert!(
        content.contains("'=SUM(A1:B2)"),
        "数式先頭に ' が付くこと: {:?}",
        &content[..content.len().min(200)]
    );
}

/// 複数スキップ: 全件が skipped.csv に含まれること
#[test]
fn skipped_csv_multiple_entries_all_present() {
    let dir = tempfile::TempDir::new().unwrap();
    let skipped = vec![
        (
            "a.pdf".to_string(),
            "スキャンPDF（テキスト未検出）".to_string(),
        ),
        (
            "b.pdf".to_string(),
            "PDF解析失敗: unexpected EOF".to_string(),
        ),
        ("c.xlsx".to_string(), "サイズ超過 (150.0 MB)".to_string()),
    ];
    save_results_to_folder(dir.path(), &[], &skipped).unwrap();
    let content = read_csv(&dir.path().join("skipped.csv"));
    assert!(content.contains("a.pdf"));
    assert!(content.contains("b.pdf"));
    assert!(content.contains("c.xlsx"));
}
