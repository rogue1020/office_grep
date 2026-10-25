//! `start_search()` の進捗通知（`SearchMsg::Progress` / `CurrentFile`）と、
//! キャンセル時に「ファイル処理へ入らない」ことの統合テスト。
//!
//! `start_search()` を分割する際、関数境界を跨いで受け渡すことになるのは
//! `done_count: Arc<AtomicUsize>` / `total` / `cancel` の3つ。
//! これらを取り違えても**結果件数は変わらない**ため、結果を検証する既存の
//! 統合テスト（`start_search` 経由の6ファイル）では検知できない。ここで観測点を用意する。
//!
//! 重複回避のため、以下は本ファイルの担当外:
//! - 「開始前キャンセルで Done が届き結果が0件」→ `tests/integration/search_conditions.rs`
//!   の `cancel_before_start_receives_done_without_deadlock` が固定済み

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use office_grep::criteria::SearchCriteria;
use office_grep::searcher::{SearchMsg, start_search};

/// 検索語 "対象" にヒットするテキストファイルを `count` 件持つ一時フォルダを作る
fn make_temp_dir_with_files(count: usize) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..count {
        std::fs::write(
            dir.path().join(format!("file{i}.txt")),
            "対象の行\n無関係な行",
        )
        .unwrap();
    }
    dir
}

fn base_criteria(folder: PathBuf) -> SearchCriteria {
    SearchCriteria {
        folder_path: folder,
        search_pattern: "対象".to_string(),
        target_text: true,
        search_timeout_secs: 5,
        ..Default::default()
    }
}

/// 受け取ったメッセージを種別ごとに集計したもの。
///
/// `SearchMsg::Result` は数えない。結果件数に対する検証は既存の統合テスト群の
/// 担当で、本ファイルは「結果件数では区別できない振る舞い」だけを見る。
struct Collected {
    progress: Vec<(usize, usize)>,
    current_files: Vec<String>,
    errors: Vec<String>,
    got_done: bool,
}

/// 検索を最後まで走らせて集計する。
///
/// `recv_timeout` を使うのは、ワーカーがハングしたときにテストを
/// 永久ブロックさせずに失敗させるため（`recv()` だと送信側 drop 時しか復帰しない）。
fn run_and_collect(criteria: SearchCriteria, cancel: Arc<AtomicBool>) -> Collected {
    let (tx, rx) = mpsc::channel();
    start_search(criteria, tx, cancel);

    let mut c = Collected {
        progress: Vec::new(),
        current_files: Vec::new(),
        errors: Vec::new(),
        got_done: false,
    };
    loop {
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(SearchMsg::Progress(done, total)) => c.progress.push((done, total)),
            Ok(SearchMsg::CurrentFile(f)) => c.current_files.push(f),
            Ok(SearchMsg::Error(e)) => c.errors.push(e),
            Ok(SearchMsg::Done) => {
                c.got_done = true;
                break;
            }
            Ok(_) => {}
            Err(_) => break, // タイムアウト（got_done=false のまま抜ける）
        }
    }
    c
}

/// キャンセル済みなら、並列パス・逐次パスのどちらもファイル処理に入らないこと。
///
/// 「結果0件」だけを見ると、ファイルを処理してから結果送信だけ止めても通ってしまう
/// （キャンセル判定はファイル単位と結果送信単位の二重にある）。`CurrentFile` は
/// ファイル単位の判定を通過した後に送られるので、両者を区別できる観測点になる。
///
/// フィクスチャに `.doc` を1件混ぜるのは、逐次パス（`seq_files`）側のガードも
/// 踏むため。並列側は該当ファイルだけ `return`、逐次側はループごと `break` と
/// 挙動が意図的に違うが、テキストのみのフィクスチャでは逐次ループが空回りし、
/// このガードが一度も実行されない。
#[test]
fn cancelled_before_start_processes_no_files() {
    let dir = make_temp_dir_with_files(5);
    // 逐次パス（.doc/.ppt）側のキャンセルガードも踏むために1件混ぜる
    std::fs::write(dir.path().join("legacy.doc"), b"dummy").unwrap();

    let criteria = SearchCriteria {
        target_word: true,
        ..base_criteria(dir.path().to_path_buf())
    };
    let cancel = Arc::new(AtomicBool::new(true));

    let c = run_and_collect(criteria, cancel);

    assert!(c.got_done, "Done が届かなかった");
    assert!(c.errors.is_empty(), "想定外のエラー: {:?}", c.errors);
    // ファイル列挙自体はキャンセル前に走るので、総数の通知までは届く。
    // これを確認しておかないと、start_search が無関係な理由で早期 return しても
    // 「CurrentFile が空」が成立してしまい、テストが空振りになる。
    assert_eq!(
        c.progress.first(),
        Some(&(0, 6)),
        "対象ファイルの列挙まで到達していない: {:?}",
        c.progress
    );
    assert!(
        c.current_files.is_empty(),
        "キャンセル済みなのにファイル処理へ入っている: {:?}",
        c.current_files
    );
}

/// 進捗の総数が対象ファイル数と一致し、最初に 0 件で通知されること
#[test]
fn progress_total_equals_target_file_count() {
    let dir = make_temp_dir_with_files(4);
    let criteria = base_criteria(dir.path().to_path_buf());
    let cancel = Arc::new(AtomicBool::new(false));

    let c = run_and_collect(criteria, cancel);

    assert!(c.got_done, "Done が届かなかった");
    assert_eq!(
        c.progress.first(),
        Some(&(0, 4)),
        "最初の Progress が (0, 総数) でない"
    );
    assert!(
        c.progress.iter().all(|&(_, total)| total == 4),
        "総数がぶれている: {:?}",
        c.progress
    );
}

/// 全ファイルを処理し終えると進捗が総数に到達すること。
///
/// 分割時に完了カウンタ（`done_count`）を取り違えても結果件数は変わらないため、
/// ここで到達点を固定しておく。
#[test]
fn progress_reaches_the_total() {
    let dir = make_temp_dir_with_files(4);
    let criteria = base_criteria(dir.path().to_path_buf());
    let cancel = Arc::new(AtomicBool::new(false));

    let c = run_and_collect(criteria, cancel);

    assert!(c.got_done, "Done が届かなかった");
    let max_done = c.progress.iter().map(|&(done, _)| done).max().unwrap_or(0);
    assert_eq!(max_done, 4, "進捗が総数に到達していない: {:?}", c.progress);
}

/// 並列パスと逐次パスが混在しても、完了カウンタが両方を数えて総数に到達すること。
///
/// `.doc` / `.ppt` は COM 未実装のため `seq_files`（逐次）へ、それ以外は
/// `other_files`（rayon 並列）へ振り分けられる。`done_count` は両パスで
/// **共有される** 1つの `Arc<AtomicUsize>` なので、分割時にどちらかへ別カウンタを
/// 渡してしまうと総数に届かなくなる。テキストのみのフィクスチャでは
/// `seq_files` が常に空になり、この取り違えを検知できない。
///
/// `.doc` パーサーは即 `Err` を返すスタブなので COM も実ファイルも不要。
/// エラーでも完了カウントは進む（＝スキップ一覧に出つつ進捗は完走する）。
#[test]
fn progress_reaches_the_total_with_the_sequential_path() {
    let dir = make_temp_dir_with_files(2);
    // 中身は問われない（DocParser が即 Err を返すため）
    std::fs::write(dir.path().join("legacy.doc"), b"dummy").unwrap();

    let criteria = SearchCriteria {
        // .doc を収集対象にするために target_word が必要
        target_word: true,
        ..base_criteria(dir.path().to_path_buf())
    };
    let cancel = Arc::new(AtomicBool::new(false));

    let c = run_and_collect(criteria, cancel);

    assert!(c.got_done, "Done が届かなかった");
    assert_eq!(
        c.progress.first(),
        Some(&(0, 3)),
        "並列2件 + 逐次1件が総数に数えられていない: {:?}",
        c.progress
    );
    // 総数が「全対象ファイル数(3)」であり「並列側だけの件数(2)」でないこと。
    // 並列と逐次が混在するこのフィクスチャでしか両者を数値で区別できないため、
    // ここで総数そのものを固定する（分割時に process_files へ other_files.len()
    // を渡す取り違えは、first() と max_done だけでは通り抜けてしまう）。
    assert!(
        c.progress.iter().all(|&(_, total)| total == 3),
        "総数が全対象ファイル数になっていない: {:?}",
        c.progress
    );
    let max_done = c.progress.iter().map(|&(done, _)| done).max().unwrap_or(0);
    assert_eq!(
        max_done, 3,
        "逐次パス分が完了カウンタに加算されていない: {:?}",
        c.progress
    );
}

/// 処理中のファイルが通知されること（対象ファイル数と同数）
#[test]
fn processed_files_are_reported_as_current_file() {
    let dir = make_temp_dir_with_files(3);
    let criteria = base_criteria(dir.path().to_path_buf());
    let cancel = Arc::new(AtomicBool::new(false));

    let c = run_and_collect(criteria, cancel);

    assert!(c.got_done, "Done が届かなかった");
    assert_eq!(
        c.current_files.len(),
        3,
        "CurrentFile の件数が対象ファイル数と一致しない: {:?}",
        c.current_files
    );
    assert!(
        c.current_files.iter().all(|f| f.ends_with(".txt")),
        "想定外のファイルが通知されている: {:?}",
        c.current_files
    );
}
