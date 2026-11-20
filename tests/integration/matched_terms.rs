//! A2（複数キーワード一括検索）+「ヒットした語」列の統合テスト。

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};

use office_grep::criteria::SearchCriteria;
use office_grep::result::MatchResult;
use office_grep::searcher::{SearchMsg, start_search};

fn run_search(criteria: SearchCriteria) -> (Vec<MatchResult>, Vec<String>) {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    start_search(criteria, tx, cancel);

    let mut results = Vec::new();
    let mut errors = Vec::new();
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => results.push(r),
            SearchMsg::Error(e) => errors.push(e),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    (results, errors)
}

/// 検索パターンが語0個（入力 `;`）のとき `SearchMsg::Error` が送られ、
/// 検索（ファイル走査・結果送出）が走らないこと。
#[test]
fn zero_terms_search_pattern_sends_error_and_yields_no_results() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("test.txt"), "hello world\n").unwrap();

    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: ";".to_string(),
        target_text: true,
        search_timeout_secs: 5,
        ..Default::default()
    };
    let (results, errors) = run_search(criteria);
    assert!(
        results.is_empty(),
        "語0個なら結果は送られないはず: {:?}",
        results
    );
    assert!(
        !errors.is_empty(),
        "語0個なら SearchMsg::Error が送られるはず"
    );
}

/// 合成 PDF（`pdf_table_duplicate::build_pdf` を再利用。実 PDF fixture は使わない方針
/// — `docs/TESTING.md`）を使い、`pdf_fuzzy_whitespace` 有効時の後判定が
/// `.pdf`（fuzzy 変換済み）パターンを使うことを確認する。
///
/// PDF テキストは "h e l l o world"（"hello" 部分だけ文字間に空白が入る）。
/// 後判定に `.general`（非fuzzy）パターンを使う実装では、"hello" は
/// スペース入りテキストにマッチせず `matched_terms` に含まれない
/// （このテストはそちらの実装では落ちる。壊して確認の対象）。
fn write_fuzzy_pdf(dir: &tempfile::TempDir) -> PathBuf {
    let content = "BT /F1 12 Tf 100 700 Td (h e l l o world) Tj ET\n";
    let bytes = crate::pdf_table_duplicate::build_pdf(content);
    let path = dir.path().join("fuzzy.pdf");
    std::fs::write(&path, bytes).expect("合成 PDF を書き出せない");
    path
}

#[test]
fn pdf_fuzzy_whitespace_matched_terms_uses_fuzzy_pattern_not_general() {
    let dir = tempfile::tempdir().unwrap();
    write_fuzzy_pdf(&dir);

    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "hello;world".to_string(),
        target_pdf: true,
        pdf_fuzzy_whitespace: true,
        use_regex: false,
        case_sensitive: true,
        search_timeout_secs: 30,
        ..Default::default()
    };
    let (results, errors) = run_search(criteria);
    assert!(
        errors.is_empty(),
        "エラーが送られてはいけない: {:?}",
        errors
    );
    assert_eq!(
        results.len(),
        1,
        "同じ行に hello/world の2語がヒットしても1行にまとまるはず（Important 2,\
         2026-09-20）: {:?}",
        results
            .iter()
            .map(|r| (&r.full_value, &r.matched_terms))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        results[0].matched_terms,
        vec!["hello", "world"],
        "hello（文字間に空白が入っている）と world の両方が matched_terms に含まれるはず: {:?}",
        results[0]
    );
}

fn regex_criteria(dir: &std::path::Path, content: &str) -> SearchCriteria {
    std::fs::write(dir.join("test.txt"), content).unwrap();
    SearchCriteria {
        folder_path: dir.to_path_buf(),
        target_text: true,
        use_regex: true,
        search_timeout_secs: 5,
        ..Default::default()
    }
}

/// 正規表現モードで `;` 単独はリテラルの `;` を検索する（語0個エラーにならない）。
#[test]
fn regex_mode_semicolon_alone_searches_literal_semicolon() {
    let dir = tempfile::tempdir().unwrap();
    let criteria = SearchCriteria {
        search_pattern: ";".to_string(),
        ..regex_criteria(dir.path(), "a;b\nplain\n")
    };
    let (results, errors) = run_search(criteria);
    assert!(errors.is_empty(), "errors: {:?}", errors);
    assert_eq!(results.len(), 1, "results: {:?}", results);
    assert_eq!(results[0].full_value, "a;b", "{:?}", results[0]);
}

/// 正規表現モードでは `;` を含むパターンが1本の正規表現として扱われる。
#[test]
fn regex_mode_pattern_with_semicolon_is_single_regex() {
    let dir = tempfile::tempdir().unwrap();
    let criteria = SearchCriteria {
        search_pattern: r"\s*;".to_string(),
        ..regex_criteria(dir.path(), "x ;y\nx\ny\n")
    };
    let (results, errors) = run_search(criteria);
    assert!(errors.is_empty(), "errors: {:?}", errors);
    assert_eq!(results.len(), 1, "results: {:?}", results);
    assert_eq!(results[0].full_value, "x ;y", "{:?}", results[0]);
    assert_eq!(results[0].matched_terms, vec![r"\s*;"]);
}

/// 選択（`|`）は1つの正規表現のまま。matched_terms は1語。
#[test]
fn regex_mode_alternation_is_single_matched_term() {
    let dir = tempfile::tempdir().unwrap();
    let criteria = SearchCriteria {
        search_pattern: "foo|bar".to_string(),
        ..regex_criteria(dir.path(), "foo\nbar\n")
    };
    let (results, errors) = run_search(criteria);
    assert!(errors.is_empty(), "errors: {:?}", errors);
    assert_eq!(results.len(), 2, "results: {:?}", results);
    for r in &results {
        assert_eq!(r.matched_terms, vec!["foo|bar"], "{:?}", r);
    }
}

/// 除外パターンに `;` を含めても分割されず、`a;b` というリテラルだけを除外する。
#[test]
fn regex_mode_exclude_pattern_with_semicolon_excludes_only_literal() {
    let dir = tempfile::tempdir().unwrap();
    let criteria = SearchCriteria {
        search_pattern: "k".to_string(),
        exclude_pattern: "a;b".to_string(),
        ..regex_criteria(dir.path(), "k a;b\nk a\nk b\n")
    };
    let (results, errors) = run_search(criteria);
    assert!(errors.is_empty(), "errors: {:?}", errors);
    let mut values: Vec<&str> = results.iter().map(|r| r.full_value.as_str()).collect();
    values.sort();
    assert_eq!(values, vec!["k a", "k b"]);
}

/// 空白のみの除外パターンは「フィルタなし」。
#[test]
fn regex_mode_whitespace_only_exclude_is_no_filter() {
    let dir = tempfile::tempdir().unwrap();
    let criteria = SearchCriteria {
        search_pattern: "k".to_string(),
        exclude_pattern: "   ".to_string(),
        ..regex_criteria(dir.path(), "k   1\nk 2\n")
    };
    let (results, errors) = run_search(criteria);
    assert!(errors.is_empty(), "errors: {:?}", errors);
    assert_eq!(results.len(), 2, "results: {:?}", results);
}

/// 非正規表現モードでは従来どおり `;` で分割される。
#[test]
fn non_regex_mode_still_splits_on_semicolon() {
    let dir = tempfile::tempdir().unwrap();
    let criteria = SearchCriteria {
        use_regex: false,
        search_pattern: "a;b".to_string(),
        ..regex_criteria(dir.path(), "a\nb\nc\n")
    };
    let (results, errors) = run_search(criteria);
    assert!(errors.is_empty(), "errors: {:?}", errors);
    assert_eq!(results.len(), 2, "results: {:?}", results);
}
