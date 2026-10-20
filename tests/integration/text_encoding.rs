//! テキストファイルのエンコーディング検出統合テスト
//!
//! UTF-8 BOM付き・Shift-JIS・UTF-16LE の各エンコーディングで書かれた
//! テキストファイルが `search_text_file` によって正しく検索できることを確認する。

use std::io::Write;

use office_grep::criteria::SearchCriteria;
use office_grep::text::search_text_file;
use regex::Regex;

// ─── ヘルパー ─────────────────────────────────────────────────────────────────

/// リテラル文字列から検索用の Regex を生成する（特殊文字をエスケープ）
fn literal_regex(pattern: &str) -> Regex {
    Regex::new(&regex::escape(pattern)).expect("Regex の生成に失敗しました")
}

/// デフォルトの SearchCriteria を返す（テスト用: 全角半角を区別しない）
fn default_criteria() -> SearchCriteria {
    SearchCriteria {
        distinguish_width: false,
        ..Default::default()
    }
}

// ─── テスト ───────────────────────────────────────────────────────────────────

/// UTF-8 BOM 付きテキストファイルの日本語テキストが検索にヒットすること
#[test]
fn utf8_bom_file_matched() {
    // UTF-8 BOM (\xEF\xBB\xBF) + 日本語テキストをバイト列として書き込む
    let mut tmp = tempfile::NamedTempFile::new().expect("一時ファイルの作成に失敗しました");
    let mut bytes = vec![0xEF_u8, 0xBB, 0xBF]; // UTF-8 BOM
    bytes.extend_from_slice("エンコーディングテスト\nBOM付きUTF8ファイル".as_bytes());
    tmp.write_all(&bytes)
        .expect("一時ファイルへの書き込みに失敗しました");
    tmp.flush().unwrap();

    let criteria = default_criteria();
    let pattern = literal_regex("BOM付きUTF8");

    let results =
        search_text_file(tmp.path(), &criteria, &pattern).expect("search_text_file が失敗しました");

    assert!(
        !results.is_empty(),
        "UTF-8 BOM 付きファイルで検索結果が空でした"
    );
    assert!(
        results.iter().any(|r| r.full_value.contains("BOM付きUTF8")),
        "期待するテキスト 'BOM付きUTF8' がヒットしませんでした: {:?}",
        results.iter().map(|r| &r.full_value).collect::<Vec<_>>()
    );
}

/// Shift-JIS エンコードされたテキストファイルの日本語テキストが検索にヒットすること
#[test]
fn sjis_file_matched() {
    // chardetng はバイト列が短いと UTF-8 と誤認するリスクがあるため、
    // 識別精度を上げるために 30 文字以上の日本語テキストを使用する。
    let text = "テスト完了。これはShift-JISエンコードのファイルです。日本語テキストの検索確認用サンプルです。";
    let (sjis_bytes, _, _) = encoding_rs::SHIFT_JIS.encode(text);

    let mut tmp = tempfile::NamedTempFile::new().expect("一時ファイルの作成に失敗しました");
    tmp.write_all(&sjis_bytes)
        .expect("一時ファイルへの書き込みに失敗しました");
    tmp.flush().unwrap();

    let criteria = default_criteria();
    // chardetng が Shift-JIS を自動検出して UTF-8 にデコードした後に検索できることを確認
    let pattern = literal_regex("Shift-JISエンコードのファイル");

    let results =
        search_text_file(tmp.path(), &criteria, &pattern).expect("search_text_file が失敗しました");

    assert!(
        !results.is_empty(),
        "Shift-JIS ファイルで検索結果が空でした"
    );
    assert!(
        results
            .iter()
            .any(|r| r.full_value.contains("Shift-JISエンコードのファイル")),
        "期待するテキスト 'Shift-JISエンコードのファイル' がヒットしませんでした: {:?}",
        results.iter().map(|r| &r.full_value).collect::<Vec<_>>()
    );
}

/// UTF-16LE BOM 付きテキストファイルが正しく処理されること
#[test]
fn utf16le_file_matched() {
    // UTF-16LE BOM (\xFF\xFE) + "UTF16テスト\n検索確認" を UTF-16LE でエンコードして書き込む
    let text = "UTF16テスト\n検索確認";
    let mut bytes: Vec<u8> = vec![0xFF, 0xFE]; // UTF-16LE BOM
    for ch in text.encode_utf16() {
        bytes.push((ch & 0xFF) as u8); // 下位バイト（リトルエンディアン）
        bytes.push((ch >> 8) as u8); // 上位バイト
    }

    let mut tmp = tempfile::NamedTempFile::new().expect("一時ファイルの作成に失敗しました");
    tmp.write_all(&bytes)
        .expect("一時ファイルへの書き込みに失敗しました");
    tmp.flush().unwrap();

    let criteria = default_criteria();
    let pattern = literal_regex("UTF16テスト");

    let results =
        search_text_file(tmp.path(), &criteria, &pattern).expect("search_text_file が失敗しました");

    assert!(!results.is_empty(), "UTF-16LE ファイルで検索結果が空でした");
    assert!(
        results.iter().any(|r| r.full_value.contains("UTF16テスト")),
        "期待するテキスト 'UTF16テスト' がヒットしませんでした: {:?}",
        results.iter().map(|r| &r.full_value).collect::<Vec<_>>()
    );
}
