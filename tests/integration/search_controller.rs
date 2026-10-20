use office_grep::criteria::SearchCriteria;
use office_grep::result::{ItemType, MatchResult};
use office_grep::search_controller::SearchController;

fn dummy_criteria(dir: &std::path::Path) -> SearchCriteria {
    SearchCriteria {
        folder_path: dir.to_path_buf(),
        search_pattern: "dummy".to_string(),
        target_text: true,
        max_search_threads: 1,
        ..Default::default()
    }
}

#[test]
fn new_controller_is_not_running() {
    let ctrl = SearchController::new();
    assert!(!ctrl.is_running(), "初期状態では is_running() == false");
}

#[test]
fn result_count_zero_initially() {
    let ctrl = SearchController::new();
    assert_eq!(ctrl.result_count(), 0, "初期状態では result_count() == 0");
}

#[test]
fn reset_clears_results() {
    let mut ctrl = SearchController::new();
    // 直接 results にダミーを追加してリセットを確認
    ctrl.results.push(MatchResult {
        file_path: "test.xlsx".to_string(),
        file_name: "test.xlsx".to_string(),
        sheet_or_section: "Sheet1".to_string(),
        location: "A1".to_string(),
        item_type: ItemType::Cell,
        highlighted: "dummy".to_string(),
        full_value: "dummy".to_string(),
        matched_terms: Vec::new(),
    });
    assert_eq!(ctrl.result_count(), 1);
    ctrl.reset();
    assert_eq!(ctrl.result_count(), 0, "reset() 後は result_count() == 0");
}

#[test]
fn reset_clears_search_done_flag() {
    let mut ctrl = SearchController::new();
    ctrl.search_done = true;
    ctrl.reset();
    assert!(!ctrl.search_done, "reset() 後は search_done == false");
}

#[test]
fn summary_counts_by_format() {
    let mut ctrl = SearchController::new();
    ctrl.results.push(MatchResult {
        file_path: "a.xlsx".to_string(),
        file_name: "a.xlsx".to_string(),
        sheet_or_section: String::new(),
        location: String::new(),
        item_type: ItemType::Cell,
        highlighted: String::new(),
        full_value: String::new(),
        matched_terms: Vec::new(),
    });
    ctrl.results.push(MatchResult {
        file_path: "b.xlsx".to_string(),
        file_name: "b.xlsx".to_string(),
        sheet_or_section: String::new(),
        location: String::new(),
        item_type: ItemType::Cell,
        highlighted: String::new(),
        full_value: String::new(),
        matched_terms: Vec::new(),
    });
    ctrl.results.push(MatchResult {
        file_path: "c.docx".to_string(),
        file_name: "c.docx".to_string(),
        sheet_or_section: String::new(),
        location: String::new(),
        item_type: ItemType::Paragraph,
        highlighted: String::new(),
        full_value: String::new(),
        matched_terms: Vec::new(),
    });
    let summary = ctrl.summary();
    assert_eq!(summary.total_hits, 3);
    assert_eq!(summary.excel_hits, 2);
    assert_eq!(summary.word_hits, 1);
    assert_eq!(summary.matched_files, 3);
}

#[test]
fn start_sets_is_running() {
    let dir = tempfile::TempDir::new().unwrap();
    let mut ctrl = SearchController::new();
    ctrl.start(dummy_criteria(dir.path()));
    assert!(ctrl.is_running(), "start() 後は is_running() == true");
    ctrl.cancel();
}

#[test]
fn cancel_stops_running() {
    let dir = tempfile::TempDir::new().unwrap();
    let mut ctrl = SearchController::new();
    ctrl.start(dummy_criteria(dir.path()));
    ctrl.cancel();
    assert!(!ctrl.is_running(), "cancel() 後は is_running() == false");
}

#[test]
fn poll_on_idle_does_not_panic() {
    let mut ctrl = SearchController::new();
    ctrl.poll(); // receiver がない状態でパニックしないこと
}

#[test]
fn search_completes_on_empty_folder() {
    let dir = tempfile::TempDir::new().unwrap();
    let mut ctrl = SearchController::new();
    ctrl.start(dummy_criteria(dir.path()));
    // 最大1秒待機して完了を確認
    for _ in 0..100 {
        ctrl.poll();
        if ctrl.search_done {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(ctrl.search_done, "空フォルダでは検索が完了するはず");
    assert_eq!(ctrl.result_count(), 0, "空フォルダではヒットなし");
}

#[test]
fn skipped_appears_in_summary() {
    let mut ctrl = SearchController::new();
    ctrl.skipped_files
        .push(("scan.pdf".to_string(), "スキャンPDF".to_string()));
    let summary = ctrl.summary();
    assert_eq!(summary.skipped_files, 1);
}

#[test]
fn reset_clears_skipped() {
    let mut ctrl = SearchController::new();
    ctrl.skipped_files
        .push(("scan.pdf".to_string(), "スキャンPDF".to_string()));
    ctrl.reset();
    assert!(
        ctrl.skipped_files.is_empty(),
        "reset() 後は skipped_files が空"
    );
}

#[test]
fn pptx_result_counted_in_pptx_hits() {
    let mut ctrl = SearchController::new();
    ctrl.results.push(MatchResult {
        file_path: "slide.pptx".to_string(),
        file_name: "slide.pptx".to_string(),
        sheet_or_section: String::new(),
        location: String::new(),
        item_type: ItemType::Text,
        highlighted: String::new(),
        full_value: String::new(),
        matched_terms: Vec::new(),
    });
    let summary = ctrl.summary();
    assert_eq!(summary.pptx_hits, 1);
    assert_eq!(summary.excel_hits, 0);
}

#[test]
fn pdf_result_counted_in_pdf_hits() {
    let mut ctrl = SearchController::new();
    ctrl.results.push(MatchResult {
        file_path: "doc.pdf".to_string(),
        file_name: "doc.pdf".to_string(),
        sheet_or_section: String::new(),
        location: String::new(),
        item_type: ItemType::PdfContent,
        highlighted: String::new(),
        full_value: String::new(),
        matched_terms: Vec::new(),
    });
    let summary = ctrl.summary();
    assert_eq!(summary.pdf_hits, 1);
}

// ─── reset() の網羅チェック ────────────────────────────────

#[test]
fn reset_clears_not_target() {
    let mut ctrl = SearchController::new();
    ctrl.not_target_files
        .push(("binary.exe".to_string(), "バイナリファイル".to_string()));
    ctrl.reset();
    assert!(
        ctrl.not_target_files.is_empty(),
        "reset() 後は not_target_files が空"
    );
}

#[test]
fn reset_clears_progress() {
    let mut ctrl = SearchController::new();
    ctrl.progress_done = 5;
    ctrl.progress_total = 10;
    ctrl.reset();
    assert_eq!(ctrl.progress_done, 0, "reset() 後は progress_done == 0");
    assert_eq!(ctrl.progress_total, 0, "reset() 後は progress_total == 0");
}

// ─── summary() の網羅チェック ─────────────────────────────

#[test]
fn summary_deduplicates_matched_files() {
    // 同一ファイルに複数ヒットがあっても matched_files は 1 になること
    let mut ctrl = SearchController::new();
    for _ in 0..3 {
        ctrl.results.push(MatchResult {
            file_path: "dup.xlsx".to_string(),
            file_name: "dup.xlsx".to_string(),
            sheet_or_section: String::new(),
            location: String::new(),
            item_type: ItemType::Cell,
            highlighted: String::new(),
            full_value: String::new(),
            matched_terms: Vec::new(),
        });
    }
    let summary = ctrl.summary();
    assert_eq!(summary.total_hits, 3, "ヒット件数は重複除去しない");
    assert_eq!(
        summary.matched_files, 1,
        "同一ファイルの複数ヒットは 1 件にカウント"
    );
}

#[test]
fn odf_formats_counted_correctly_in_summary() {
    // ODF ファイルのフォーマット分類が正しいこと
    // ods → Excel、odt → Word、odp → PowerPoint
    let mut ctrl = SearchController::new();
    for (path, itype) in [
        ("sheet.ods", ItemType::Cell),
        ("doc.odt", ItemType::Paragraph),
        ("slide.odp", ItemType::Text),
    ] {
        ctrl.results.push(MatchResult {
            file_path: path.to_string(),
            file_name: path.to_string(),
            sheet_or_section: String::new(),
            location: String::new(),
            item_type: itype,
            highlighted: String::new(),
            full_value: String::new(),
            matched_terms: Vec::new(),
        });
    }
    let summary = ctrl.summary();
    assert_eq!(summary.excel_hits, 1, ".ods は Excel にカウント");
    assert_eq!(summary.word_hits, 1, ".odt は Word にカウント");
    assert_eq!(summary.pptx_hits, 1, ".odp は PowerPoint にカウント");
    assert_eq!(summary.total_hits, 3);
}

#[test]
fn text_file_counted_in_text_hits() {
    let mut ctrl = SearchController::new();
    ctrl.results.push(MatchResult {
        file_path: "readme.txt".to_string(),
        file_name: "readme.txt".to_string(),
        sheet_or_section: String::new(),
        location: String::new(),
        item_type: ItemType::TextLine,
        highlighted: String::new(),
        full_value: String::new(),
        matched_terms: Vec::new(),
    });
    let summary = ctrl.summary();
    assert_eq!(summary.text_hits, 1);
    assert_eq!(summary.word_hits, 0);
}

#[test]
fn legacy_formats_not_counted_in_any_category() {
    // .doc / .ppt は LegacyUnsupported → どのカテゴリにもカウントされない
    let mut ctrl = SearchController::new();
    for path in ["old.doc", "old.ppt"] {
        ctrl.results.push(MatchResult {
            file_path: path.to_string(),
            file_name: path.to_string(),
            sheet_or_section: String::new(),
            location: String::new(),
            item_type: ItemType::Paragraph,
            highlighted: String::new(),
            full_value: String::new(),
            matched_terms: Vec::new(),
        });
    }
    let summary = ctrl.summary();
    assert_eq!(summary.total_hits, 2, "total_hits には含まれる");
    assert_eq!(
        summary.excel_hits
            + summary.word_hits
            + summary.pptx_hits
            + summary.pdf_hits
            + summary.text_hits,
        0,
        ".doc/.ppt は COM 非対応のためどのカテゴリにもカウントしない"
    );
}

/// `cancel()` でキャンセル済みになり、次の `start()` では新しいフラグに差し替わって
/// 未キャンセルに戻ること（統計バーの「キャンセル時点」表示の根拠）。
#[test]
fn was_cancelled_reflects_cancel_and_resets_on_start() {
    let dir = tempfile::TempDir::new().unwrap();
    let mut ctrl = SearchController::new();
    assert!(!ctrl.was_cancelled(), "初期状態は未キャンセル");
    ctrl.start(dummy_criteria(dir.path()));
    assert!(!ctrl.was_cancelled(), "start() 直後は未キャンセル");
    ctrl.cancel();
    assert!(ctrl.was_cancelled(), "cancel() 後はキャンセル済み");
    ctrl.start(dummy_criteria(dir.path()));
    assert!(!ctrl.was_cancelled(), "再 start() で未キャンセルに戻る");
    ctrl.cancel();
}

/// 実ファイルを検索し、完了まで待って `SearchController` を返す。
fn run_text_search(content: &str, pattern: &str) -> SearchController {
    run_text_search_with(content, pattern, false)
}

fn run_text_search_with(content: &str, pattern: &str, use_regex: bool) -> SearchController {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("a.txt"), content).unwrap();
    let mut ctrl = SearchController::new();
    ctrl.start(SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: pattern.to_string(),
        use_regex,
        target_text: true,
        max_search_threads: 1,
        ..Default::default()
    });
    for _ in 0..500 {
        ctrl.poll();
        if ctrl.search_done {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(ctrl.search_done, "検索が完了するはず");
    ctrl
}

/// 複数語では語一覧の順に「その語を含む結果行数」を返し、0 件の語も含める。
/// `\;` を含む語（`x;y`）や `; ` を含む語（`a; b`）も `"; "` 分割に頼らず正しく数える。
/// これは `start()` が保持する語文字列が searcher の `TermPattern.text`
/// （= `matched_terms` の要素）と同一であることの保証も兼ねる。
#[test]
fn term_hits_counts_lines_per_term_in_input_order_including_zero() {
    let ctrl = run_text_search(
        "apple pie\napple banana\nx;y here\na; b there\n",
        r"apple; banana; x\;y; a\; b; zzz",
    );
    assert_eq!(ctrl.result_count(), 4, "4 行ヒットするはず");
    assert_eq!(
        ctrl.summary().term_hits,
        vec![
            ("apple".to_string(), 2),
            ("banana".to_string(), 1),
            ("x;y".to_string(), 1),
            ("a; b".to_string(), 1),
            ("zzz".to_string(), 0),
        ]
    );
}

/// 語が1つ（`;` なし）のときは `term_hits` は空（バーに何も足さない）。
#[test]
fn term_hits_is_empty_for_single_term() {
    let ctrl = run_text_search("apple pie\n", "apple");
    assert_eq!(ctrl.result_count(), 1);
    assert!(ctrl.summary().term_hits.is_empty());
}

/// `use_regex: true` でも `x\;y` を含む複数語の `term_hits` が数えられる。語文字列は
/// 正規表現モードでは生のまま（`x\;y`）で、`start()` が `use_regex` を searcher と同じ値で
/// `split_search_terms` に渡していることの回帰テスト。
#[test]
fn term_hits_counts_terms_with_escaped_semicolon_in_regex_mode() {
    let ctrl = run_text_search_with("x;y here\napple\n", r"x\;y; zzz", true);
    assert_eq!(ctrl.result_count(), 1);
    assert_eq!(
        ctrl.summary().term_hits,
        vec![(r"x\;y".to_string(), 1), ("zzz".to_string(), 0)]
    );
}
