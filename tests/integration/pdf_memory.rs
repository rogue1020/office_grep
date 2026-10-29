//! pdf_oxide のプロセス全体キャッシュがメモリを抱え込まないこと。
//!
//! 背景と実測値は `ARCHITECTURE.md` DP-PDF-6。

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use office_grep::criteria::SearchCriteria;
use office_grep::searcher::{SearchMsg, start_search};

/// 検索を走らせると、pdf_oxide のフォントキャッシュの上限が 0（無効）になっていること。
///
/// 件数（`global_font_cache_stats().0`）ではなく上限を見るのは、同じプロセスで並行に走る
/// 他のテストが PDF を解析しても値が揺れないため。上限を変えるのは本体のこの経路だけ。
#[test]
fn search_disables_pdf_font_cache() {
    let dir = tempfile::tempdir().unwrap();
    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "対象".to_string(),
        target_pdf: true,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    start_search(criteria, tx, Arc::new(AtomicBool::new(false)));
    loop {
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(SearchMsg::Done) => break,
            Ok(_) => {}
            Err(e) => panic!("検索が完了しませんでした: {e}"),
        }
    }

    let (_, capacity) = pdf_oxide::global_font_cache_stats();
    assert_eq!(capacity, 0, "検索後もフォントキャッシュが有効なままです");
}
