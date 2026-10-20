//! 除外パターンの統合テスト

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};

use office_grep::criteria::SearchCriteria;
use office_grep::searcher::{SearchMsg, start_search};

use crate::common::make_temp_txt;

fn run_search(folder: PathBuf, pattern: &str, exclude: &str) -> Vec<String> {
    let criteria = SearchCriteria {
        folder_path: folder.clone(),
        search_pattern: pattern.to_string(),
        exclude_pattern: exclude.to_string(),
        target_text: true,
        search_timeout_secs: 5,
        ..Default::default()
    };

    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    start_search(criteria, tx, cancel);

    let mut results = Vec::new();
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => results.push(r.full_value.clone()),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    results
}

#[test]
fn exclude_pattern_empty_returns_all_matches() {
    let content = "契約締結\n契約解除\n見積書";
    let (dir, _) = make_temp_txt(content);
    let results = run_search(dir.path().to_path_buf(), "契約", "");
    assert_eq!(results.len(), 2, "除外パターンが空なら両行ヒットする");
}

#[test]
fn exclude_pattern_filters_matching_lines() {
    let content = "契約締結\n契約解除\n見積書";
    let (dir, _) = make_temp_txt(content);
    let results = run_search(dir.path().to_path_buf(), "契約", "解除");
    assert_eq!(results.len(), 1, "除外パターン「解除」に合う行は除かれる");
    assert!(results[0].contains("契約締結"));
}

#[test]
fn exclude_pattern_no_match_returns_all() {
    let content = "契約締結\n契約更新";
    let (dir, _) = make_temp_txt(content);
    let results = run_search(dir.path().to_path_buf(), "契約", "解除");
    assert_eq!(
        results.len(),
        2,
        "除外パターンが一件もマッチしなければ全件返る"
    );
}

#[test]
fn exclude_pattern_filters_multiple() {
    let content = "ABC-001\nABC-002\nXYZ-001";
    let (dir, _) = make_temp_txt(content);
    let results = run_search(dir.path().to_path_buf(), "ABC", "002");
    assert_eq!(results.len(), 1);
    assert!(results[0].contains("ABC-001"));
}

#[test]
fn exclude_pattern_removes_all_matches() {
    let content = "契約解除\n契約終了";
    let (dir, _) = make_temp_txt(content);
    // 検索パターンにマッチした行が全て除外パターンにもマッチする場合
    let results = run_search(dir.path().to_path_buf(), "契約", "契約");
    assert_eq!(results.len(), 0, "全件除外されたとき空Vecを返す");
}

/// 除外パターンの `\;` は区切りにならず、非正規表現モードではアンエスケープされて
/// リテラルの `;` を含む行だけを除外する（コントローラ追加仕様 2026-09-19。
/// 検索パターン・ファイル除外パターンと記法を揃える）。
///
/// `;` を単純に区切り文字として2語（`"a\"` と `"b"`）に割ってしまう実装でも、
/// 巻き添えで `"xa;b"` は偶然除外され緑になり得る（`"b"` 側の部分一致で拾われる
/// ため）。`"xb"` 行を加えて、その偽陽性除外（本来ヒットしないはずの行が
/// 巻き添えで消える）を弁別できるようにしている。
#[test]
fn exclude_pattern_escaped_semicolon_removes_only_literal_semicolon_line() {
    let content = "xa;b\nxa\nxb\n";
    let (dir, _) = make_temp_txt(content);
    let results = run_search(dir.path().to_path_buf(), "x", r"a\;b");
    assert_eq!(
        results.len(),
        2,
        "a;b を含む行だけが除外パターンにヒットして除かれるはず: {:?}",
        results
    );
    assert!(results.contains(&"xa".to_string()));
    assert!(results.contains(&"xb".to_string()));
}
