//! 検索条件層の統合テスト
//! case_sensitive / filename_filter / include_subfolders / max_file_size_mb /
//! 無効globパターン(S-7) を start_search 経由で検証する

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime};

use office_grep::criteria::SearchCriteria;
use office_grep::searcher::{SearchMsg, start_search};

// ─── ヘルパー ──────────────────────────────────────────────────────

fn make_named_txt(dir: &tempfile::TempDir, name: &str, content: &str) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, content).unwrap();
    path
}

fn make_nested_txt(dir: &tempfile::TempDir, subdir: &str, name: &str, content: &str) -> PathBuf {
    let sub = dir.path().join(subdir);
    std::fs::create_dir_all(&sub).unwrap();
    let path = sub.join(name);
    std::fs::write(&path, content).unwrap();
    path
}

/// SearchMsg::Error は無視して結果のみ返す。エラーも検証したい場合は
/// `run_search_collect_errors` を使う。
fn run_search(folder: PathBuf, f: impl FnOnce(&mut SearchCriteria)) -> Vec<String> {
    run_search_collect_errors(folder, f).0
}

/// `run_search` と同様だが SearchMsg::Error も収集する（S-7 の無効globパターン検証等で使用）
fn run_search_collect_errors(
    folder: PathBuf,
    f: impl FnOnce(&mut SearchCriteria),
) -> (Vec<String>, Vec<String>) {
    let mut criteria = SearchCriteria {
        folder_path: folder,
        target_text: true,
        search_timeout_secs: 5,
        ..Default::default()
    };
    f(&mut criteria);
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    start_search(criteria, tx, cancel);
    let mut results = Vec::new();
    let mut errors = Vec::new();
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => results.push(r.full_value.clone()),
            SearchMsg::Error(e) => errors.push(e),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    (results, errors)
}

// ─── case_sensitive ────────────────────────────────────────────────

#[test]
fn case_insensitive_hits_uppercase_content() {
    // case_sensitive=false（デフォルト）: 小文字パターンで大文字テキストにヒットする
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "test.txt", "Hello World");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "hello".to_string();
        c.case_sensitive = false;
    });
    assert_eq!(results.len(), 1, "大文字小文字を区別しない場合はヒットする");
}

#[test]
fn case_sensitive_no_hit_on_case_mismatch() {
    // case_sensitive=true: 小文字パターンで大文字テキストはヒットしない
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "test.txt", "Hello World");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "hello".to_string();
        c.case_sensitive = true;
    });
    assert_eq!(
        results.len(),
        0,
        "大文字小文字を区別する場合はミスマッチでヒットしない"
    );
}

#[test]
fn case_sensitive_hits_exact_match() {
    // case_sensitive=true: 完全一致ならヒットする
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "test.txt", "Hello World");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "Hello".to_string();
        c.case_sensitive = true;
    });
    assert_eq!(
        results.len(),
        1,
        "完全一致なら case_sensitive=true でもヒットする"
    );
}

#[test]
fn case_insensitive_hits_mixed_case_pattern() {
    // case_sensitive=false: 混合ケースのパターンでも全大文字テキストにヒットする
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "test.txt", "HELLO WORLD");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "Hello".to_string();
        c.case_sensitive = false;
    });
    assert_eq!(
        results.len(),
        1,
        "case_sensitive=false なら混合ケースパターンも全大文字にヒットする"
    );
}

// ─── filename_filter ───────────────────────────────────────────────

#[test]
fn filename_filter_match_includes_file() {
    // *.txt フィルタ: .txt ファイルは検索対象になる
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "target.txt", "find_me");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "find_me".to_string();
        c.filename_filter = "*.txt".to_string();
    });
    assert_eq!(
        results.len(),
        1,
        "*.txt フィルタに一致するファイルはヒットする"
    );
}

#[test]
fn filename_filter_no_match_excludes_file() {
    // *.csv フィルタ: .txt ファイルは除外され 0 件になる
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "target.txt", "find_me");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "find_me".to_string();
        c.filename_filter = "*.csv".to_string();
    });
    assert_eq!(
        results.len(),
        0,
        "*.csv フィルタに一致しないファイルは除外される"
    );
}

#[test]
fn filename_filter_glob_prefix_selects_correct_file() {
    // report_*.txt フィルタ: プレフィクスが一致するファイルのみ対象
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "report_2024.txt", "target_text");
    make_named_txt(&dir, "summary.txt", "target_text");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "target_text".to_string();
        c.filename_filter = "report_*.txt".to_string();
    });
    assert_eq!(
        results.len(),
        1,
        "glob プレフィクスが一致するファイルのみヒットする"
    );
}

#[test]
fn filename_filter_empty_passes_all_files() {
    // フィルタ空文字: すべてのファイルが対象
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "a.txt", "find_me");
    make_named_txt(&dir, "b.txt", "find_me");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "find_me".to_string();
        c.filename_filter = String::new();
    });
    assert_eq!(
        results.len(),
        2,
        "フィルタ空文字の場合は全ファイルがヒットする"
    );
}

// ─── S-7: 無効globパターン（エラー通知して続行） ───────────────────
//
// searcher.rs は glob::Pattern::new() が失敗した場合でも panic/hang させず、
// SearchMsg::Error を送信したうえで検索を継続する（フィルタ未適用として扱う）。
// filename_filter は該当パターンなしとして扱われ、exclude_filter は当該パターンのみ
// 無視されるため、いずれも他の全ファイルがヒットし続ける（フェイルオープン）。
// ヘルパー `run_search_collect_errors` は先頭のヘルパー群を参照。

#[test]
fn filename_filter_invalid_pattern_sends_error_and_completes() {
    // 閉じていない `[` は glob::Pattern::new が Err を返す無効パターン
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "target.txt", "find_me");
    let (results, errors) = run_search_collect_errors(dir.path().to_path_buf(), |c| {
        c.search_pattern = "find_me".to_string();
        c.filename_filter = "[unclosed".to_string();
    });
    assert!(
        errors
            .iter()
            .any(|e| e.contains("ファイル名フィルタが無効なパターンです")),
        "無効パターンのエラーが通知されること: {:?}",
        errors
    );
    assert_eq!(
        results.len(),
        1,
        "無効パターンはフィルタ未適用扱いとなり、パニックせず検索が完了して他のファイルはヒットし続ける"
    );
}

#[test]
fn exclude_filter_invalid_pattern_sends_error_and_completes() {
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "target.txt", "find_me");
    let (results, errors) = run_search_collect_errors(dir.path().to_path_buf(), |c| {
        c.search_pattern = "find_me".to_string();
        c.exclude_filter = "[unclosed".to_string();
    });
    assert!(
        errors
            .iter()
            .any(|e| e.contains("除外フィルタに無効なパターンがあります")),
        "無効パターンのエラーが通知されること: {:?}",
        errors
    );
    assert_eq!(
        results.len(),
        1,
        "無効な除外パターンは無視され、パニックせず検索が完了して対象ファイルはヒットする"
    );
}

// ─── include_subfolders ────────────────────────────────────────────

#[test]
fn subfolders_true_finds_nested_file() {
    // include_subfolders=true: サブフォルダのファイルがヒットする
    let dir = tempfile::tempdir().unwrap();
    make_nested_txt(&dir, "sub", "nested.txt", "nested_content");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "nested_content".to_string();
        c.include_subfolders = true;
    });
    assert_eq!(
        results.len(),
        1,
        "include_subfolders=true でサブフォルダのファイルがヒットする"
    );
}

#[test]
fn subfolders_false_misses_nested_file() {
    // include_subfolders=false: サブフォルダのファイルはヒットしない
    let dir = tempfile::tempdir().unwrap();
    make_nested_txt(&dir, "sub", "nested.txt", "nested_content");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "nested_content".to_string();
        c.include_subfolders = false;
    });
    assert_eq!(
        results.len(),
        0,
        "include_subfolders=false でサブフォルダのファイルは除外される"
    );
}

#[test]
fn subfolders_false_still_finds_root_file() {
    // include_subfolders=false: ルートのファイルは通常通りヒットする
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "root.txt", "root_content");
    make_nested_txt(&dir, "sub", "nested.txt", "root_content");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "root_content".to_string();
        c.include_subfolders = false;
    });
    assert_eq!(
        results.len(),
        1,
        "include_subfolders=false でもルートのファイルはヒットする"
    );
}

#[test]
fn subfolders_true_finds_root_and_nested() {
    // include_subfolders=true: ルートとサブフォルダ両方がヒットする
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "root.txt", "common_word");
    make_nested_txt(&dir, "sub", "nested.txt", "common_word");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "common_word".to_string();
        c.include_subfolders = true;
    });
    assert_eq!(
        results.len(),
        2,
        "include_subfolders=true でルートとサブフォルダ両方がヒットする"
    );
}

// ─── テキスト自動判定（未知拡張子対応） ────────────────────────────

/// .bat ファイル（テキスト内容）が target_text=true で検索されることを確認
#[test]
fn test_unknown_text_ext_bat_is_searched() {
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "deploy.bat", "echo hello world\r\n");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "hello".to_string();
    });
    assert!(!results.is_empty(), ".bat ファイルが検索されなかった");
}

/// .exe ファイル（BINARY_EXTS）は target_text=true でも「対象外」スキップされることを確認
#[test]
fn test_binary_ext_exe_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    // NULLバイトなしの .exe でも拡張子で弾かれる
    make_named_txt(&dir, "app.exe", "MZ hello world");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "hello".to_string();
    });
    assert!(results.is_empty(), ".exe ファイルが検索結果に含まれた");
}

/// NULLバイトを含む未知拡張子ファイルはスキップされることを確認
#[test]
fn test_null_byte_file_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.unknown_ext");
    std::fs::write(&path, b"hello\x00world").unwrap();

    let criteria = office_grep::criteria::SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "hello".to_string(),
        target_text: true,
        search_timeout_secs: 5,
        ..Default::default()
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    office_grep::searcher::start_search(criteria, tx, cancel);

    let mut results = Vec::new();
    let mut not_targets = Vec::new();
    loop {
        match rx.recv().unwrap() {
            office_grep::searcher::SearchMsg::Result(r) => results.push(r.full_value),
            office_grep::searcher::SearchMsg::NotTarget(path, reason) => {
                not_targets.push((path, reason))
            }
            office_grep::searcher::SearchMsg::Done => break,
            _ => {}
        }
    }
    assert!(results.is_empty(), "NULLバイトファイルが検索結果に含まれた");
    assert!(
        not_targets.iter().any(|(_, r)| r.contains("バイナリ")),
        "NULLバイトファイルがバイナリとして NotTarget にならなかった: {:?}",
        not_targets
    );
}

// ─── NotTarget ────────────────────────────────────────────────────

/// NotTarget メッセージを収集するヘルパー
fn run_search_collect_not_targets(
    folder: PathBuf,
    configure: impl FnOnce(&mut SearchCriteria),
) -> Vec<(String, String)> {
    let mut criteria = SearchCriteria {
        folder_path: folder,
        target_text: true,
        search_timeout_secs: 5,
        ..Default::default()
    };
    configure(&mut criteria);
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    start_search(criteria, tx, cancel);
    let mut not_targets = Vec::new();
    loop {
        match rx.recv().unwrap() {
            SearchMsg::NotTarget(path, reason) => not_targets.push((path, reason)),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    not_targets
}

/// 非対象拡張子ファイルは NotTarget メッセージが送られることを確認
#[test]
fn test_not_target_has_reason() {
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "data.xyz_unknown", "hello");
    // target_text=false なので xyz_unknown は対象外
    let nt = run_search_collect_not_targets(dir.path().to_path_buf(), |c| {
        c.search_pattern = "hello".to_string();
        c.target_text = false;
    });
    assert!(!nt.is_empty(), "NotTarget が送られなかった");
    assert!(!nt[0].1.is_empty(), "理由が空");
}

// ─── 組み合わせ ────────────────────────────────────────────────────

#[test]
fn case_sensitive_with_filename_filter_combined() {
    // case_sensitive=true + filename_filter の同時適用
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "report.txt", "UniqueText");
    make_named_txt(&dir, "report.csv", "UniqueText");
    // *.txt フィルタ + 完全一致パターン → report.txt のみ
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "UniqueText".to_string();
        c.case_sensitive = true;
        c.filename_filter = "*.txt".to_string();
    });
    assert_eq!(
        results.len(),
        1,
        "case_sensitive=true + filename_filter の組み合わせが正しく機能する"
    );
}

/// 同じ拡張子でテキスト形式も使われるもの（Wavefront OBJ・Protein Data Bank・
/// SPICE ライブラリ・独自の日本語テキスト .class 等）は、拡張子では弾かず中身で判定する
#[test]
fn test_ambiguous_ext_with_text_content_is_searched() {
    for ext in ["obj", "pdb", "lib", "db", "class"] {
        let dir = tempfile::tempdir().unwrap();
        make_named_txt(&dir, &format!("data.{ext}"), "検索対象の日本語テキスト\r\n");
        let results = run_search(dir.path().to_path_buf(), |c| {
            c.search_pattern = "日本語".to_string();
        });
        assert!(
            !results.is_empty(),
            ".{ext} のテキストファイルが検索されなかった"
        );
    }
}

/// 拡張子リストから外した形式でも、本物のバイナリは中身の NUL 判定で対象外になる
#[test]
fn test_ambiguous_ext_with_binary_content_is_not_target_by_content() {
    let mut lib_header =
        b"!<arch>\n/               0           0     0     0       100       `\n".to_vec();
    lib_header.extend_from_slice(&[0x00, 0x00, 0x00, 0x05]); // 第1リンカメンバのシンボル数（BE）
    let cases: [(&str, Vec<u8>); 5] = [
        (
            "class",
            vec![0xCA, 0xFE, 0xBA, 0xBE, 0x00, 0x00, 0x00, 0x34],
        ),
        (
            "pdb",
            b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\x00\x00\x00".to_vec(),
        ),
        ("lib", lib_header),
        ("db", b"SQLite format 3\x00".to_vec()),
        ("obj", vec![0x64, 0x86, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00]), // COFF x64
    ];
    for (ext, header) in cases {
        let dir = tempfile::tempdir().unwrap();
        let mut content = header;
        content.extend_from_slice(b" hello world");
        std::fs::write(dir.path().join(format!("data.{ext}")), &content).unwrap();
        let nt = run_search_collect_not_targets(dir.path().to_path_buf(), |c| {
            c.search_pattern = "hello".to_string();
        });
        assert!(
            nt.iter()
                .any(|(_, r)| r == "バイナリファイル（テキスト検索対象外）"),
            ".{ext} のバイナリが内容判定で NotTarget にならなかった: {:?}",
            nt
        );
    }
}

/// BOM 付き UTF-16 のテキストは NUL を含むが、未知拡張子でも検索される
/// （regedit がエクスポートする .reg は UTF-16LE BOM 付き）
#[test]
fn test_utf16_with_bom_unknown_ext_is_searched() {
    let text = "Windows Registry Editor\r\n\"名前\"=\"日本語の値\"\r\n";
    let le: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(text.encode_utf16().flat_map(|u| u.to_le_bytes()))
        .collect();
    let be: Vec<u8> = [0xFE, 0xFF]
        .into_iter()
        .chain(text.encode_utf16().flat_map(|u| u.to_be_bytes()))
        .collect();
    for (name, bytes) in [("export_le.reg", le), ("export_be.reg", be)] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(name), &bytes).unwrap();
        let results = run_search(dir.path().to_path_buf(), |c| {
            c.search_pattern = "日本語".to_string();
        });
        assert!(!results.is_empty(), "{name} が検索されなかった");
    }
}

/// BOM のない UTF-16 と、UTF-32LE BOM（先頭が UTF-16LE BOM と同じ `FF FE`）は
/// 未知拡張子ではバイナリとして対象外になる（docs/KNOWN_LIMITATIONS.md に記載の制限）
#[test]
fn test_utf16_without_bom_and_utf32le_bom_are_not_target() {
    let text = "hello world";
    let utf16_no_bom: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let utf32le: Vec<u8> = [0xFF, 0xFE, 0x00, 0x00]
        .into_iter()
        .chain(text.chars().flat_map(|c| (c as u32).to_le_bytes()))
        .collect();
    for (name, bytes) in [("no_bom.reg", utf16_no_bom), ("utf32.reg", utf32le)] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(name), &bytes).unwrap();
        let nt = run_search_collect_not_targets(dir.path().to_path_buf(), |c| {
            c.search_pattern = "hello".to_string();
        });
        assert!(
            nt.iter()
                .any(|(_, r)| r == "バイナリファイル（テキスト検索対象外）"),
            "{name} がバイナリとして NotTarget にならなかった: {:?}",
            nt
        );
    }
}

/// サイズ上限を超えた未知拡張子のファイルは、先頭が NUL を含めば「サイズ超過」ではなく
/// バイナリとして対象外になる（大きい .pdb 等でスキップ一覧が埋まらないように）。
/// テキストなら従来どおりサイズ超過でスキップ
#[test]
fn test_oversized_unknown_ext_binary_is_not_target_not_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let over = 1024 * 1024 + 1; // max_file_size_mb = 1 を 1 バイト超える
    let mut bin = b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\x00\x00\x00".to_vec();
    bin.resize(over, b'A');
    std::fs::write(dir.path().join("big.pdb"), &bin).unwrap();
    std::fs::write(dir.path().join("big.dat"), vec![b'A'; over]).unwrap();

    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "hello".to_string(),
        target_text: true,
        max_file_size_mb: 1,
        search_timeout_secs: 5,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    start_search(criteria, tx, Arc::new(AtomicBool::new(false)));
    let (mut not_targets, mut skipped) = (Vec::new(), Vec::new());
    loop {
        match rx.recv().unwrap() {
            SearchMsg::NotTarget(p, r) => not_targets.push((p, r)),
            SearchMsg::Skipped(p, r) => skipped.push((p, r)),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    assert!(
        not_targets
            .iter()
            .any(|(p, r)| p == "big.pdb" && r == "バイナリファイル（テキスト検索対象外）"),
        "サイズ超過のバイナリが NotTarget にならなかった: nt={:?} skipped={:?}",
        not_targets,
        skipped
    );
    assert!(
        !skipped.iter().any(|(p, _)| p == "big.pdb"),
        "サイズ超過のバイナリがスキップ一覧に出た: {:?}",
        skipped
    );
    assert!(
        skipped
            .iter()
            .any(|(p, r)| p == "big.dat" && r.starts_with("サイズ超過")),
        "サイズ超過のテキストがスキップされなかった: {:?}",
        skipped
    );
}

/// サイズ上限を超えた既知形式（.xlsx は先頭に NUL を含む ZIP）は、中身判定の例外に入らず
/// 従来どおりサイズ超過でスキップされる（「バイナリ」と誤表示しない）
#[test]
fn test_oversized_known_format_is_skipped_not_binary() {
    let dir = tempfile::tempdir().unwrap();
    let mut zip_like = b"PK\x03\x04\x14\x00\x00\x00".to_vec();
    zip_like.resize(1024 * 1024 + 1, b'A');
    std::fs::write(dir.path().join("big.xlsx"), &zip_like).unwrap();

    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "hello".to_string(),
        target_excel: true,
        max_file_size_mb: 1,
        search_timeout_secs: 5,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    start_search(criteria, tx, Arc::new(AtomicBool::new(false)));
    let (mut not_targets, mut skipped) = (Vec::new(), Vec::new());
    loop {
        match rx.recv().unwrap() {
            SearchMsg::NotTarget(p, r) => not_targets.push((p, r)),
            SearchMsg::Skipped(p, r) => skipped.push((p, r)),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    assert!(
        skipped
            .iter()
            .any(|(p, r)| p == "big.xlsx" && r.starts_with("サイズ超過")),
        "サイズ超過の .xlsx がスキップされなかった: nt={:?} skipped={:?}",
        not_targets,
        skipped
    );
}

/// 表（BINARY_EXTS）に載った .jar は、中身がテキストでも拡張子で対象外になる
#[test]
fn test_jar_is_binary_ext_not_target() {
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "app.jar", "hello world");
    let nt = run_search_collect_not_targets(dir.path().to_path_buf(), |c| {
        c.search_pattern = "hello".to_string();
        c.target_text = true;
    });
    assert!(
        nt.iter().any(|(_, r)| r == "バイナリ形式（拡張子）"),
        "jar が BINARY_EXTS として NotTarget にならなかった: {:?}",
        nt
    );
}

/// セミコロン区切りの除外フィルタで複数パターンが機能することを確認
#[test]
fn test_semicolon_exclude_filter() {
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "report.txt", "keyword here");
    make_named_txt(&dir, "backup.txt", "keyword here");
    make_named_txt(&dir, "temp_data.txt", "keyword here");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "keyword".to_string();
        c.exclude_filter = "backup*.txt;temp*.txt".to_string();
    });
    assert_eq!(
        results.len(),
        1,
        "除外フィルタが効いていない: {:?}",
        results
    );
    assert!(
        results[0].contains("keyword"),
        "report.txt が除外された: {:?}",
        results
    );
}

// ─── max_file_size_mb ──────────────────────────────────────────────

/// 1MB を超えるファイルは Skipped メッセージが送られ結果に含まれないこと
#[test]
fn max_file_size_skips_oversized_file() {
    let dir = tempfile::tempdir().unwrap();
    // 1MB + 1 byte（keyword を含む）
    let mut content = "keyword ".repeat(1024 * 128); // 約 1MB
    content.push_str(" extra_byte");
    let path = dir.path().join("large.txt");
    std::fs::write(&path, content.as_bytes()).unwrap();
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(
        size > 1024 * 1024,
        "テストファイルが 1MB 未満: {} bytes",
        size
    );

    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "keyword".to_string(),
        target_text: true,
        max_file_size_mb: 1,
        search_timeout_secs: 5,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    start_search(criteria, tx, cancel);

    let mut results = Vec::new();
    let mut skipped = Vec::new();
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => results.push(r.full_value),
            SearchMsg::Skipped(p, reason) => skipped.push((p, reason)),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    assert!(results.is_empty(), "サイズ超過ファイルの結果が含まれた");
    assert!(
        skipped.iter().any(|(_, r)| r.contains("サイズ超過")),
        "Skipped(サイズ超過) が送られなかった: {:?}",
        skipped
    );
}

/// max_file_size_mb=0 のとき（無制限）はサイズに関わらず検索されること
#[test]
fn max_file_size_zero_means_unlimited() {
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "file.txt", "keyword_unlimited");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "keyword_unlimited".to_string();
        c.max_file_size_mb = 0;
    });
    assert!(
        !results.is_empty(),
        "max_file_size_mb=0 のとき制限なしで検索される"
    );
}

// ─── cancel フラグ ────────────────────────────────────────────────

/// 検索開始前に cancel フラグを立てると Done が確実に届きデッドロックしないこと
#[test]
fn cancel_before_start_receives_done_without_deadlock() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..5 {
        make_named_txt(&dir, &format!("file{}.txt", i), "keyword");
    }
    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "keyword".to_string(),
        target_text: true,
        search_timeout_secs: 5,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    // 検索開始前にキャンセルを立てる
    cancel.store(true, Ordering::Relaxed);
    start_search(criteria, tx, cancel);

    let mut got_done = false;
    let mut results = Vec::new();
    loop {
        match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(SearchMsg::Done) => {
                got_done = true;
                break;
            }
            Ok(SearchMsg::Result(r)) => results.push(r.full_value),
            Ok(_) => {}
            Err(_) => break, // タイムアウト
        }
    }
    assert!(got_done, "Done が届かなかった（デッドロックの可能性）");
    assert!(
        results.is_empty(),
        "キャンセル後に結果が返ってきた: {:?}",
        results
    );
}

// ─── exclude_folder_pattern ────────────────────────────────────────

#[test]
fn exclude_folder_skips_matching_subfolder() {
    let dir = tempfile::tempdir().unwrap();
    make_nested_txt(&dir, "backup", "old.txt", "keyword_in_backup");
    make_named_txt(&dir, "root.txt", "keyword_in_root");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "keyword".to_string();
        c.include_subfolders = true;
        c.exclude_folder_pattern = "backup".to_string();
    });
    assert_eq!(
        results.len(),
        1,
        "除外フォルダ内のファイルが結果に含まれた: {:?}",
        results
    );
}

#[test]
fn exclude_folder_glob_pattern_skips_matching_folders() {
    let dir = tempfile::tempdir().unwrap();
    make_nested_txt(&dir, "bk_2024", "old.txt", "keyword");
    make_nested_txt(&dir, "bk_2025", "old.txt", "keyword");
    make_nested_txt(&dir, "current", "new.txt", "keyword");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "keyword".to_string();
        c.include_subfolders = true;
        c.exclude_folder_pattern = "bk_*".to_string();
    });
    assert_eq!(
        results.len(),
        1,
        "bk_* フォルダ内のファイルが除外されなかった: {:?}",
        results
    );
}

#[test]
fn exclude_folder_semicolon_multiple_patterns() {
    let dir = tempfile::tempdir().unwrap();
    make_nested_txt(&dir, "backup", "file.txt", "keyword");
    make_nested_txt(&dir, "archive", "file.txt", "keyword");
    make_nested_txt(&dir, "current", "file.txt", "keyword");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "keyword".to_string();
        c.include_subfolders = true;
        c.exclude_folder_pattern = "backup;archive".to_string();
    });
    assert_eq!(
        results.len(),
        1,
        "複数フォルダ除外が機能しなかった: {:?}",
        results
    );
}

#[test]
fn exclude_folder_empty_pattern_skips_nothing() {
    let dir = tempfile::tempdir().unwrap();
    make_nested_txt(&dir, "backup", "file.txt", "keyword");
    make_nested_txt(&dir, "current", "file.txt", "keyword");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "keyword".to_string();
        c.include_subfolders = true;
        c.exclude_folder_pattern = String::new();
    });
    assert_eq!(
        results.len(),
        2,
        "空パターンのとき全フォルダが対象になるべき: {:?}",
        results
    );
}

/// 無効なグロブは黙って捨てず `SearchMsg::Error` で通知し、有効なパターンで検索を続ける
/// （`exclude_filter_invalid_pattern_sends_error_and_completes` と同じ形）
#[test]
fn exclude_folder_invalid_pattern_sends_error_and_keeps_valid_patterns() {
    let dir = tempfile::tempdir().unwrap();
    make_nested_txt(&dir, "backup", "old.txt", "keyword_in_backup");
    make_named_txt(&dir, "root.txt", "keyword_in_root");
    let (results, errors) = run_search_collect_errors(dir.path().to_path_buf(), |c| {
        c.search_pattern = "keyword".to_string();
        c.include_subfolders = true;
        c.exclude_folder_pattern = "[unclosed;backup".to_string();
    });
    assert!(
        errors
            .iter()
            .any(|e| e == "フォルダ除外に無効なパターンがあります: [unclosed"),
        "無効パターンのエラーが通知されること: {:?}",
        errors
    );
    assert_eq!(
        results.len(),
        1,
        "有効なパターン（backup）は効き、検索は最後まで進むこと: {:?}",
        results
    );
}

// ─── 更新日時フィルタ ───────────────────────────────────────────────

/// ファイルの更新日時を過去に設定するヘルパー
fn set_file_mtime(path: &std::path::Path, days_ago: u64) {
    let past = SystemTime::now() - Duration::from_secs(days_ago * 86400);
    // Windows では属性の書き込みに書き込み権限付きのハンドルが要る。
    // そのため書き込み可能な通常ファイル専用（ディレクトリ・読み取り専用ファイルには使えない）
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_times(std::fs::FileTimes::new().set_modified(past))
        .unwrap();
}

#[test]
fn modified_after_excludes_old_files() {
    // 30日前のファイルは modified_after=7日前 のとき除外される
    let dir = tempfile::tempdir().unwrap();
    let path = make_named_txt(&dir, "old.txt", "keyword");
    set_file_mtime(&path, 30); // 30日前に変更

    let after = (chrono::Local::now() - chrono::Duration::days(7)).date_naive();
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "keyword".to_string();
        c.modified_after = Some(after);
    });
    assert!(
        results.is_empty(),
        "古いファイルが modified_after フィルタをすり抜けた: {:?}",
        results
    );
}

#[test]
fn modified_after_includes_recent_files() {
    // 3日前のファイルは modified_after=7日前 のとき含まれる
    let dir = tempfile::tempdir().unwrap();
    let path = make_named_txt(&dir, "recent.txt", "keyword");
    set_file_mtime(&path, 3);

    let after = (chrono::Local::now() - chrono::Duration::days(7)).date_naive();
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "keyword".to_string();
        c.modified_after = Some(after);
    });
    assert_eq!(
        results.len(),
        1,
        "最近のファイルが modified_after フィルタで除外された: {:?}",
        results
    );
}

#[test]
fn modified_before_excludes_recent_files() {
    // 最近（当日）のファイルは modified_before=7日前 のとき除外される
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "new.txt", "keyword"); // 現在のタイムスタンプ

    let before = (chrono::Local::now() - chrono::Duration::days(7)).date_naive();
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "keyword".to_string();
        c.modified_before = Some(before);
    });
    assert!(
        results.is_empty(),
        "新しいファイルが modified_before フィルタをすり抜けた: {:?}",
        results
    );
}

#[test]
fn date_range_both_bounds() {
    // 古いファイルと新しいファイルのうち、範囲内のファイルだけヒットする
    let dir = tempfile::tempdir().unwrap();
    let path_old = make_named_txt(&dir, "old.txt", "keyword");
    set_file_mtime(&path_old, 60); // 60日前
    let path_mid = make_named_txt(&dir, "mid.txt", "keyword");
    set_file_mtime(&path_mid, 20); // 20日前 → 範囲内
    make_named_txt(&dir, "new.txt", "keyword"); // 今日 → 範囲外

    let after = (chrono::Local::now() - chrono::Duration::days(30)).date_naive();
    let before = (chrono::Local::now() - chrono::Duration::days(7)).date_naive();
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "keyword".to_string();
        c.modified_after = Some(after);
        c.modified_before = Some(before);
    });
    assert_eq!(
        results.len(),
        1,
        "両端フィルタで mid.txt だけがヒットするべき: {:?}",
        results
    );
}

// ─── リテラルモード（use_regex=false）特殊文字テスト ───────────────────────

#[test]
fn literal_mode_plus_is_not_regex_quantifier() {
    // use_regex=false: "C++" をリテラルとして検索できること
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "test.txt", "C++ プログラミング入門");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "C++".to_string();
        c.use_regex = false;
    });
    assert_eq!(
        results.len(),
        1,
        "リテラルモードで 'C++' は文字列としてヒットする"
    );
}

#[test]
fn literal_mode_halfwidth_paren_hits_company_abbreviation() {
    // use_regex=false: "(株)" をリテラルとして検索できること
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(&dir, "company.txt", "サンプル (株) の会社概要");
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "(株)".to_string();
        c.use_regex = false;
    });
    assert_eq!(
        results.len(),
        1,
        "リテラルモードで '(株)' はキャプチャグループでなくリテラルとしてヒットする"
    );
}

#[test]
fn literal_mode_backslash_hits_windows_path_in_document() {
    // use_regex=false: Windowsパス "C:\Users" をリテラルとして検索できること
    let dir = tempfile::tempdir().unwrap();
    make_named_txt(
        &dir,
        "path_note.txt",
        "保存先: C:\\Users\\document\\report.docx",
    );
    let results = run_search(dir.path().to_path_buf(), |c| {
        c.search_pattern = "C:\\Users".to_string();
        c.use_regex = false;
    });
    assert_eq!(
        results.len(),
        1,
        "リテラルモードで 'C:\\Users' はWindowsパスとしてヒットする"
    );
}

// ─── フォルダ走査の失敗 ──────────────────────────────────────────

/// 走査系テスト用に集めたメッセージ
struct WalkOutcome {
    skipped: Vec<(String, String)>,
    not_targets: Vec<(String, String)>,
    result_files: Vec<String>,
}

/// 検索を最後まで走らせて Skipped / NotTarget / ヒットしたファイル名を集める
fn run_search_collect_walk_outcome(criteria: SearchCriteria) -> WalkOutcome {
    let (tx, rx) = mpsc::channel();
    start_search(criteria, tx, Arc::new(AtomicBool::new(false)));
    let mut out = WalkOutcome {
        skipped: Vec::new(),
        not_targets: Vec::new(),
        result_files: Vec::new(),
    };
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Skipped(p, r) => out.skipped.push((p, r)),
            SearchMsg::NotTarget(p, r) => out.not_targets.push((p, r)),
            SearchMsg::Result(m) => out.result_files.push(m.file_name),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    out
}

/// 走査できなかったフォルダはスキップ一覧に載る（黙って消えると「該当なし」と区別できない）。
///
/// アクセス拒否のサブフォルダを移植性のある形で作れないため、同じ WalkDir の
/// エラー経路を通る「存在しないルート」で代用する。
#[test]
fn test_unreadable_folder_is_reported_as_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("does_not_exist");
    let criteria = SearchCriteria {
        folder_path: missing.clone(),
        search_pattern: "hello".to_string(),
        target_text: true,
        search_timeout_secs: 5,
        ..Default::default()
    };
    let skipped = run_search_collect_walk_outcome(criteria).skipped;
    assert!(
        skipped
            .iter()
            .any(|(p, r)| p.contains("does_not_exist") && r.starts_with("フォルダを読み取れません")),
        "走査できないフォルダがスキップ一覧に載らなかった: {:?}",
        skipped
    );
}

/// ジャンクション（リンク）は追跡せず、対象外一覧に載る。
///
/// 追跡しないのは、リンク先が `\\server\share` だと S-9（UNC 拒否）を迂回して
/// SMB 認証が走るため。黙って消えると中身が検索されたように見えるので通知する。
/// ジャンクションは管理者権限なしで作れる（シンボリックリンクは要権限）ため、こちらで検証する。
#[cfg(windows)]
#[test]
fn test_junction_is_not_followed_and_reported_as_not_target() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("inner.txt"), "hello").unwrap();
    let link = root.path().join("linked");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(outside.path())
        .output()
        .unwrap();
    assert!(status.status.success(), "mklink /J に失敗: {:?}", status);

    let criteria = SearchCriteria {
        folder_path: root.path().to_path_buf(),
        search_pattern: "hello".to_string(),
        target_text: true,
        search_timeout_secs: 5,
        ..Default::default()
    };
    let out = run_search_collect_walk_outcome(criteria);
    assert!(
        out.result_files.is_empty(),
        "ジャンクション先の中身がヒットした（追跡されている）: {:?}",
        out.result_files
    );
    assert!(
        out.not_targets
            .iter()
            .any(|(p, r)| p == "linked" && r.contains("リンク")),
        "ジャンクションが対象外一覧に載らなかった: {:?}",
        out.not_targets
    );
}

/// フォルダ除外パターンに一致するジャンクションは通知しない（利用者が明示的に除外したもの）。
///
/// ジャンクションの file_type は dir ではなく symlink なので、除外判定が dir だけを見ていると
/// 除外したはずのリンク（pnpm の `node_modules` 配下など）が対象外一覧を埋める。
#[cfg(windows)]
#[test]
fn test_excluded_junction_is_not_reported() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let link = root.path().join("node_modules");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(outside.path())
        .output()
        .unwrap();
    assert!(status.status.success(), "mklink /J に失敗: {:?}", status);

    let criteria = SearchCriteria {
        folder_path: root.path().to_path_buf(),
        search_pattern: "hello".to_string(),
        target_text: true,
        exclude_folder_pattern: "node_modules".to_string(),
        search_timeout_secs: 5,
        ..Default::default()
    };
    let out = run_search_collect_walk_outcome(criteria);
    assert!(
        !out.not_targets.iter().any(|(p, _)| p == "node_modules"),
        "除外パターンに一致するジャンクションが対象外一覧に載った: {:?}",
        out.not_targets
    );
}

// ─── 相対パスの区切り（DP-PARSER-4。Windows の \） ─────────────────

/// サブフォルダ内のヒットは file_name が sub\x.txt（Windows の区切り）になる。
/// 検索フォルダ欄やエクスプローラーの表記と揃えるため / へは置換しない。
#[test]
fn test_result_file_name_in_subfolder_uses_backslash() {
    let dir = tempfile::tempdir().unwrap();
    make_nested_txt(&dir, "sub", "x.txt", "needle");
    make_nested_txt(&dir, "sub\\deep", "y.txt", "needle");
    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "needle".to_string(),
        target_text: true,
        include_subfolders: true,
        search_timeout_secs: 5,
        ..Default::default()
    };
    let mut names = run_search_collect_walk_outcome(criteria).result_files;
    names.sort();
    assert_eq!(
        names,
        vec!["sub\\deep\\y.txt".to_string(), "sub\\x.txt".to_string()]
    );
}

/// 対象外の通知（非対象拡張子）のパスも同じ \ 区切り。
#[test]
fn test_not_target_path_in_subfolder_uses_backslash() {
    let dir = tempfile::tempdir().unwrap();
    make_nested_txt(&dir, "sub", "data.xyz_unknown", "hello");
    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "hello".to_string(),
        target_text: false,
        include_subfolders: true,
        search_timeout_secs: 5,
        ..Default::default()
    };
    let nt = run_search_collect_walk_outcome(criteria).not_targets;
    assert!(
        nt.iter().any(|(p, _)| p == "sub\\data.xyz_unknown"),
        "対象外の通知のパスが Windows の区切りでない: {nt:?}"
    );
}
