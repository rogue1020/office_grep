/// セキュリティ修正の回帰テスト（S-2, S-9〜S-13）
///
/// - S-2: ZIP エントリ展開サイズ上限（ヘッダー宣言値の偽装への二重防御）
/// - S-9: UNCパス拒否（SMB NTLM漏洩防止）
/// - S-10: max_search_threads をCPU数でクランプ（crates/gui/src/app.rs #[cfg(test)] に移動済み）
/// - S-11: build_criteria のフェイルセーフデフォルト値・上限クランプ
/// - S-12: exclude_folder_pattern の長さ上限チェック
/// - S-13: 未知拡張子バイナリ判定を先頭512バイト読みに変更
use office_grep::criteria::SearchCriteria;
use office_grep::search_controller::SearchController;

/// SearchController が Done になるまで最大 `max_wait_ms` ミリ秒待機するヘルパー
fn wait_done(ctrl: &mut SearchController, max_wait_ms: u64) {
    let step_ms = 10;
    let steps = max_wait_ms / step_ms;
    for _ in 0..steps {
        ctrl.poll();
        if ctrl.search_done {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(step_ms));
    }
}

// ──────────────────────────────────────────────────────────────────────────
// S-9: UNCパス拒否
// ──────────────────────────────────────────────────────────────────────────
//
// app.rs の start_search() は `app_logic::is_unc_path()` でUNCパスを判定し、
// 該当する場合はエラーメッセージを設定して検索を拒否する（G-1）。
//
// egui イベントループ内の private メソッドのため start_search() 自体は
// テストから直接呼べないが、start_search() から呼ばれる is_unc_path() を
// 直接テストすることで実装とテストが結びついた回帰保証を実現する。

use office_grep::app_logic::is_unc_path;

/// S-9-1: バックスラッシュ形式の UNC パス（\\server\share）は
/// `app_logic::is_unc_path()` で検出できること。
/// この関数は `start_search()` の UNC ガード（G-1）から呼ばれる。
#[test]
fn s9_unc_backslash_is_detected() {
    let paths = [
        r"\\server\share",
        r"\\server\share\subdir",
        r"\\.\pipe\name",
    ];
    for &p in &paths {
        assert!(
            is_unc_path(p),
            "UNCパス '{}' が `is_unc_path()` で検出されること",
            p
        );
    }
}

/// S-9-2: スラッシュ形式の UNC パス（//server/share）は
/// `app_logic::is_unc_path()` で検出できること。
/// この関数は `start_search()` の UNC ガード（G-1）から呼ばれる。
#[test]
fn s9_unc_slash_is_detected() {
    let paths = [
        "//server/share",
        "//server/share/subdir",
        "//192.168.1.1/share",
    ];
    for &p in &paths {
        assert!(
            is_unc_path(p),
            "UNCパス '{}' が `is_unc_path()` で検出されること",
            p
        );
    }
}

/// S-9-1b: 区切り文字を混在させた UNC パス（`\/server/share` 等）も検出できること。
/// Windows は `/` と `\` を同じ区切りとして扱うため、先頭 2 文字がどちらの組み合わせでも UNC になる。
#[test]
fn s9_unc_mixed_separators_are_detected() {
    let paths = [
        r"\/server/share",
        r"/\server\share",
        r"\/server\share\subdir",
        r"/\192.168.1.1/share",
    ];
    for &p in &paths {
        assert!(
            is_unc_path(p),
            "混在区切りの UNC パス '{}' が `is_unc_path()` で検出されること",
            p
        );
    }
}

/// S-9-2: NT 名前空間の接頭辞 `\??\` で始まるパスも拒否できること。
/// `\??\UNC\host\share` は 2 文字目が `?` で、区切り 2 文字の判定をすり抜ける。
/// `\??\C:\...` のようなローカルの形も、UNC かどうかを解析せずに拒否する。
#[test]
fn s9_nt_namespace_prefix_is_detected() {
    let paths = [
        r"\??\UNC\host\share",
        r"\??\C:\x",
        r"\??\UNC\192.168.1.1\share\subdir",
    ];
    for &p in &paths {
        assert!(
            is_unc_path(p),
            "NT 名前空間のパス '{}' が `is_unc_path()` で検出されること",
            p
        );
    }
}

/// S-9-2: `\??\` が先頭にないパスは、NT 名前空間の接頭辞とみなさない。
#[test]
fn s9_question_marks_not_at_the_start_are_not_unc() {
    for &p in &[r"C:\??\x", r"?\x", r"\?\x", r"\??", r"x\??\y"] {
        assert!(
            !is_unc_path(p),
            "'{}' は `is_unc_path()` で検出されないこと",
            p
        );
    }
}

/// S-9-3: 通常のローカルパスは `app_logic::is_unc_path()` で検出されないこと。
/// この関数は `start_search()` の UNC ガード（G-1）から呼ばれる。
#[test]
fn s9_local_paths_are_not_unc() {
    let local_paths = [
        r"C:\Users\work",
        "/tmp/work",
        r"D:\Projects",
        "relative/path",
        r"\single_backslash",
        "/single_slash",
        "",
        r"\",
        "/",
        "C:",
    ];
    for &p in &local_paths {
        assert!(
            !is_unc_path(p),
            "ローカルパス '{}' は `is_unc_path()` で検出されないこと",
            p
        );
    }
}

// ──────────────────────────────────────────────────────────────────────────
// S-10: max_search_threads を CPU 数でクランプ
// ──────────────────────────────────────────────────────────────────────────
//
// S-10 のテストは `apply_session()` を直接呼ぶ形で
// `crates/gui/src/app.rs` の `#[cfg(test)]` モジュールに移動済み。
// テスト名:
//   - apply_session_clamps_max_search_threads_to_cpu_count
//   - apply_session_clamps_usize_max_threads_to_cpu_count
//   - apply_session_does_not_clamp_zero_threads

// ──────────────────────────────────────────────────────────────────────────
// S-11: build_criteria のフェイルセーフデフォルト値・上限クランプ
// ──────────────────────────────────────────────────────────────────────────

use office_grep::app_logic::build_criteria;
use office_grep::session::FormState;

/// S-11-1: max_file_size_mb_str に空文字を渡したときデフォルト値 50 MB になること。
#[test]
fn s11_empty_max_file_size_becomes_default_50() {
    let form = FormState {
        max_file_size_mb_str: String::new(),
        ..FormState::default()
    };
    let criteria = build_criteria(&form, String::new(), String::new(), vec![]);
    assert_eq!(
        criteria.max_file_size_mb, 50,
        "空文字列はデフォルト 50 MB になること"
    );
}

/// S-11-2: max_file_size_mb_str に "0" を渡したとき 0（無制限）がそのまま通ること。
#[test]
fn s11_zero_max_file_size_is_unlimited() {
    let form = FormState {
        max_file_size_mb_str: "0".to_string(),
        ..FormState::default()
    };
    let criteria = build_criteria(&form, String::new(), String::new(), vec![]);
    assert_eq!(criteria.max_file_size_mb, 0, "0 は無制限として通ること");
}

/// S-11-3: max_file_size_mb_str に巨大な値を渡したとき 10240 MB でクランプされること。
#[test]
fn s11_huge_max_file_size_clamped_to_10240() {
    let form = FormState {
        max_file_size_mb_str: u64::MAX.to_string(),
        ..FormState::default()
    };
    let criteria = build_criteria(&form, String::new(), String::new(), vec![]);
    assert_eq!(
        criteria.max_file_size_mb, 10_240,
        "巨大値は 10240 MB にクランプされること"
    );
}

/// S-11-4: search_timeout_str に空文字を渡したときデフォルト値 60 秒になること。
#[test]
fn s11_empty_timeout_becomes_default_60() {
    let form = FormState {
        search_timeout_str: String::new(),
        ..FormState::default()
    };
    let criteria = build_criteria(&form, String::new(), String::new(), vec![]);
    assert_eq!(
        criteria.search_timeout_secs, 60,
        "空文字列はデフォルト 60 秒になること"
    );
}

/// S-11-5: search_timeout_str に非数値を渡したときデフォルト値 60 秒になること。
#[test]
fn s11_invalid_timeout_becomes_default_60() {
    let form = FormState {
        search_timeout_str: "not_a_number".to_string(),
        ..FormState::default()
    };
    let criteria = build_criteria(&form, String::new(), String::new(), vec![]);
    assert_eq!(
        criteria.search_timeout_secs, 60,
        "非数値はデフォルト 60 秒になること"
    );
}

/// S-11-6: search_timeout_str に86400を超える値を渡したとき 86400 秒でクランプされること。
#[test]
fn s11_huge_timeout_clamped_to_86400() {
    let form = FormState {
        search_timeout_str: "9999999999".to_string(),
        ..FormState::default()
    };
    let criteria = build_criteria(&form, String::new(), String::new(), vec![]);
    assert_eq!(
        criteria.search_timeout_secs, 86_400,
        "巨大値は 86400 秒（1日）にクランプされること"
    );
}

// ──────────────────────────────────────────────────────────────────────────
// S-12: exclude_folder_pattern の長さ上限チェック
// ──────────────────────────────────────────────────────────────────────────

/// S-12-1: exclude_folder_pattern が 200 文字を超えるとき、
/// searcher がエラーメッセージを送信して Done になること。
#[test]
fn s12_long_exclude_folder_pattern_causes_error() {
    let dir = tempfile::TempDir::new().unwrap();
    // 201 文字のパターン（上限 200 を超える）
    let long_pattern = "a".repeat(201);

    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "test".to_string(),
        target_text: true,
        max_search_threads: 1,
        exclude_folder_pattern: long_pattern,
        ..Default::default()
    };

    let mut ctrl = SearchController::new();
    ctrl.start(criteria);
    wait_done(&mut ctrl, 2000);

    assert!(ctrl.search_done, "長すぎるパターンでも Done になること");
    assert_eq!(ctrl.result_count(), 0, "エラー時はヒットなし");
    // エラーメッセージが設定されていること
    assert!(
        ctrl.status_message.contains("長すぎます") || ctrl.status_message.contains("エラー"),
        "エラーメッセージが設定されること: {}",
        ctrl.status_message
    );
}

/// S-12-2: exclude_folder_pattern がちょうど 200 文字のとき、
/// 正常に処理が進むこと（上限は200文字まで許容）。
#[test]
fn s12_exact_200_chars_exclude_folder_pattern_is_ok() {
    let dir = tempfile::TempDir::new().unwrap();
    // 200 文字のパターン（上限ぴったり）
    let exact_pattern = "a".repeat(200);

    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "test".to_string(),
        target_text: true,
        max_search_threads: 1,
        exclude_folder_pattern: exact_pattern,
        ..Default::default()
    };

    let mut ctrl = SearchController::new();
    ctrl.start(criteria);
    wait_done(&mut ctrl, 2000);

    assert!(ctrl.search_done, "200文字のパターンでも完了すること");
    // エラーメッセージに「長すぎます」が含まれないこと
    assert!(
        !ctrl.status_message.contains("長すぎます"),
        "200文字以内はエラーにならないこと: {}",
        ctrl.status_message
    );
}

// ──────────────────────────────────────────────────────────────────────────
// S-13: 未知拡張子バイナリ判定を先頭 512 バイト読みに変更
// ──────────────────────────────────────────────────────────────────────────

/// S-13-1: 先頭 512 バイト以内に NULL バイトを含む未知拡張子ファイルは
/// バイナリとして not_target_files に分類されること。
#[test]
fn s13_binary_in_first_512_bytes_is_not_target() {
    let dir = tempfile::TempDir::new().unwrap();

    // 先頭に NULL バイトを含むファイル（.unknown 拡張子）を作成
    let binary_file = dir.path().join("binary_data.unknown");
    let mut content = vec![0u8; 512]; // 先頭から全部NULL
    content.extend_from_slice(b"some text after binary");
    std::fs::write(&binary_file, &content).unwrap();

    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "text".to_string(),
        target_text: true,
        max_search_threads: 1,
        ..Default::default()
    };

    let mut ctrl = SearchController::new();
    ctrl.start(criteria);
    wait_done(&mut ctrl, 2000);

    assert!(
        ctrl.search_done,
        "バイナリファイルがあっても検索は完了すること"
    );
    assert_eq!(
        ctrl.result_count(),
        0,
        "バイナリファイルからはヒットしないこと"
    );
    assert!(
        !ctrl.not_target_files.is_empty(),
        "バイナリファイルは not_target_files に記録されること"
    );
    // バイナリファイルのエントリが存在すること
    let found = ctrl
        .not_target_files
        .iter()
        .any(|(path, _)| path.contains("binary_data.unknown"));
    assert!(
        found,
        "binary_data.unknown が not_target_files に含まれること"
    );
}

/// S-13-2: 先頭 512 バイトがすべてテキストで、512 バイト以降に NULL を含む
/// 未知拡張子ファイルは「バイナリ扱いされない」こと（先頭512バイトのみ検査）。
/// また、ファイル内の既知テキストがヒットすること（正側確認）。
#[test]
fn s13_binary_after_512_bytes_is_treated_as_text() {
    let dir = tempfile::TempDir::new().unwrap();

    // 先頭 512 バイトはテキスト（"hello world " を繰り返し）、その後に NULL バイト
    let text_file = dir.path().join("text_then_binary.unknown");
    let mut content = b"hello world ".repeat(512 / 12 + 1); // 先頭 512+ バイトはASCIIテキスト
    content.truncate(512); // ちょうど 512 バイト
    content.extend_from_slice(&[0u8; 100]); // 512バイト以降にNULL
    std::fs::write(&text_file, &content).unwrap();

    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "hello".to_string(),
        target_text: true,
        max_search_threads: 1,
        ..Default::default()
    };

    let mut ctrl = SearchController::new();
    ctrl.start(criteria);
    wait_done(&mut ctrl, 2000);

    assert!(ctrl.search_done, "検索が完了すること");

    // 負側確認: バイナリ扱いされていないこと
    let classified_as_binary = ctrl.not_target_files.iter().any(|(path, reason)| {
        path.contains("text_then_binary.unknown") && reason.contains("バイナリ")
    });
    assert!(
        !classified_as_binary,
        "512バイト以降のNULLは検査対象外のため、バイナリ扱いされないこと"
    );

    // 正側確認: ファイルが検索対象となり "hello" がヒットすること
    assert!(
        ctrl.result_count() >= 1,
        "テキスト部分の 'hello' が検索にヒットすること（実際のヒット数: {}）",
        ctrl.result_count()
    );
}

/// S-13-3: NULL バイトを一切含まない未知拡張子ファイルはテキストとして
/// 検索対象になり、ヒットが返ること。
#[test]
fn s13_text_unknown_extension_is_searched() {
    let dir = tempfile::TempDir::new().unwrap();

    // NULLを含まないテキストファイル（.unknown 拡張子）
    let text_file = dir.path().join("plain_text.unknown");
    std::fs::write(
        &text_file,
        b"security_test_keyword in unknown extension file",
    )
    .unwrap();

    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: "security_test_keyword".to_string(),
        target_text: true,
        max_search_threads: 1,
        ..Default::default()
    };

    let mut ctrl = SearchController::new();
    ctrl.start(criteria);
    wait_done(&mut ctrl, 2000);

    assert!(ctrl.search_done, "検索が完了すること");
    assert!(
        ctrl.result_count() > 0,
        "NULLなし未知拡張子ファイルはテキスト検索で見つかること"
    );
}

// ──────────────────────────────────────────────────────────────────────────
// S-2: ZIP bomb 対策（展開サイズ 50MB 上限）
// ──────────────────────────────────────────────────────────────────────────
//
// ZIP のヘッダーが宣言する展開後サイズ（`ZipFile::size()`）は攻撃者が自由に
// 書ける数値であり、実際の deflate ストリーム長とは独立している。zip 8.6 の
// deflate 経路は展開後サイズを一切バウンドしない（`compression.rs` の
// `Decompressor::new()` は deflate 分岐で `flate2::bufread::DeflateDecoder` を
// 上限なしで生成し、`uncompressed_size` 引数には `allow(unused)` が付いている。
// `Crc32Reader` もバイト数を数えず、CRC 検証は全量を展開し終えた EOF 後）。
// そのため当時は宣言値の検査だけでは防御にならず、実読み取りバイト数の制限が要った。
// zip 9 は宣言値より大きく展開されるとライブラリが Err を返すので、実読み取り量の
// 制限（2 段目）は今の経路では到達しない多重防御になった（発火させるテストはない）。
//
// テストは2層。`s2_forged_header_size_does_not_bypass_entry_limit` が
// 「xlsx の共有文字列テーブル経路が実際に防御を通っているか」（＝壊れていた配線）を
// 実寸 50MB で見る。上限判定そのもののロジック（境界値・宣言値の偽装・不在との区別）は
// 後半の `s2_*` が `read_zip_entry_result_with_limit` に 64 バイトを渡して
// `MAX_ENTRY_BYTES` に依存せず検証する。

use office_grep::excel::xlsx::search_xlsx_file;
use office_grep::matcher::build_pattern;
use office_grep::zip_util::MAX_ENTRY_BYTES;
use std::io::Write as _;

/// 上限より後ろにだけ置く目印。ここがヒットしたら全量が展開されている。
const S2_SENTINEL: &str = "S2SENTINELPASTLIMIT";

/// 展開後サイズの宣言値を偽装できる ZIP エントリ。
struct ForgedEntry<'a> {
    name: &'a str,
    data: &'a [u8],
    /// ローカルヘッダー／中央ディレクトリに書く「展開後サイズ」。
    /// `None` なら実サイズ（正直な値）を書く。
    declared_size: Option<u32>,
}

/// 最小構成の ZIP（deflate・zip64 なし・データディスクリプタなし）を手組みする。
///
/// `zip::write::ZipWriter` は常に正しいサイズを書くため攻撃者の細工を再現できない。
/// 偽装するのは `uncompressed_size` だけで、CRC32 と圧縮後サイズは実データどおりに
/// する。`CryptoReader::Plaintext` は `compressed_size` で `take()` されるので、
/// そこが嘘だと deflate ストリームが途中で切れ、上限チェックではなく別の理由で
/// 失敗してしまい検証にならない。
fn build_forged_zip(entries: &[ForgedEntry]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();

    for e in entries {
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(e.data).unwrap();
        let compressed = enc.finish().unwrap();

        let mut hasher = flate2::Crc::new();
        hasher.update(e.data);
        let crc = hasher.sum();

        let declared = e.declared_size.unwrap_or(e.data.len() as u32);
        let offset = out.len() as u32;
        let name = e.name.as_bytes();

        // --- ローカルファイルヘッダー ---
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // general purpose flags
        out.extend_from_slice(&8u16.to_le_bytes()); // method = deflate
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        out.extend_from_slice(&declared.to_le_bytes()); // ← 偽装点
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra field len
        out.extend_from_slice(name);
        out.extend_from_slice(&compressed);

        // --- 中央ディレクトリヘッダー（宣言値はローカル側と揃える）---
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes()); // general purpose flags
        central.extend_from_slice(&8u16.to_le_bytes()); // method = deflate
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&0u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        central.extend_from_slice(&declared.to_le_bytes()); // ← 偽装点
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra field len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk number start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);

    // --- EOCD ---
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // this disk number
    out.extend_from_slice(&0u16.to_le_bytes()); // disk with central directory
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out
}

/// `xl/sharedStrings.xml` だけを偽装した最小 xlsx を組み立てる。
///
/// 共有文字列は 1 個だけにして `parse_shared_strings` 側のコストを抑え、
/// その 1 個のテキスト内で上限（`MAX_ENTRY_BYTES`）を跨がせる。
/// 目印は必ず上限より後ろに来る。
fn build_zip_bomb_xlsx() -> Vec<u8> {
    const WORKBOOK_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;
    const WORKBOOK_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"
    Target="worksheets/sheet1.xml"/>
</Relationships>"#;
    const SHEET_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row></sheetData>
</worksheet>"#;

    let head = r#"<?xml version="1.0" encoding="UTF-8"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>"#;
    let tail = "</t></si></sst>";
    let mut shared_strings =
        String::with_capacity(MAX_ENTRY_BYTES as usize + head.len() + S2_SENTINEL.len() + 64);
    shared_strings.push_str(head);
    // 目印の開始位置が上限を確実に超えるよう、詰め物だけで上限ぶんを使い切る
    shared_strings.push_str(&"A".repeat(MAX_ENTRY_BYTES as usize));
    shared_strings.push_str(S2_SENTINEL);
    shared_strings.push_str(tail);
    assert!(
        shared_strings.len() as u64 > MAX_ENTRY_BYTES,
        "フィクスチャが上限を超えていない: {} <= {}",
        shared_strings.len(),
        MAX_ENTRY_BYTES
    );

    build_forged_zip(&[
        ForgedEntry {
            name: "xl/workbook.xml",
            data: WORKBOOK_XML.as_bytes(),
            declared_size: None,
        },
        ForgedEntry {
            name: "xl/_rels/workbook.xml.rels",
            data: WORKBOOK_RELS.as_bytes(),
            declared_size: None,
        },
        ForgedEntry {
            name: "xl/worksheets/sheet1.xml",
            data: SHEET_XML.as_bytes(),
            declared_size: None,
        },
        ForgedEntry {
            name: "xl/sharedStrings.xml",
            data: shared_strings.as_bytes(),
            // ヘッダーは 1KB だと宣言する。`e.size() > MAX_ENTRY_BYTES` は素通りする
            declared_size: Some(1024),
        },
    ])
}

/// S-2-1: `xl/sharedStrings.xml` のヘッダー宣言サイズを偽装した xlsx が、
/// 展開サイズ上限（`MAX_ENTRY_BYTES` = 50MB）を超えて読み込まれないこと。
///
/// 宣言値は 1KB・実体は 50MB 超。宣言値の検査（`e.size() > MAX_ENTRY_BYTES`）
/// だけではこの偽装をすり抜けるため、実読み取りバイト数の制限が無ければ全量が
/// 展開され、上限より後ろに置いた目印がヒットしてしまう。
///
/// 上限超過は「黙って切り詰めて Ok」ではなく `Err` にする。共有文字列が欠けると
/// 検索ヒットが静かに漏れるため（`src/excel/xlsx.rs` のコメント参照）、
/// 切り詰めた結果を成功として返すのは S-2 が守ろうとしたものを自分で壊す。
///
/// **`#[ignore]` にしていない**。ZIP bomb はディスク上では小さく（このフィクスチャは
/// 約 50KB）、`docs/TESTING.md` が 2026-08-12 に見送った理由「約50MBの一時ファイル
/// 生成コスト」は当てはまらない。実測（2026-09-09）は防御が効いていれば 0.98 秒
/// （上限で弾くので後続の XML パースと照合が走らない）、穴が開いていると 25.2 秒。
/// 遅くなるのは壊れているときだけで、そのときこそ実行されてほしい。
#[test]
fn s2_forged_header_size_does_not_bypass_entry_limit() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("zip_bomb.xlsx");
    std::fs::write(&path, build_zip_bomb_xlsx()).unwrap();

    let criteria = SearchCriteria {
        target_excel: true,
        search_timeout_secs: 120,
        ..Default::default()
    };
    let pattern = build_pattern(S2_SENTINEL, false, true, false).unwrap();

    match search_xlsx_file(&path, &criteria, &pattern) {
        // 「サイズ制限」だけを見ると 1 段目（宣言値の検査）のメッセージにも含まれる
        // ため弁別にならない。宣言は 1KB なので 1 段目は発火し得ないが、xlsx.rs が
        // 宣言値だけを見る自前チェックに戻る（＝今回直した壊れ方の再発）と 1 段目
        // 相当のメッセージで素通りしてしまう。そこで「1 段目のメッセージではない Err」
        // を合格とする（zip 9 ではライブラリが先に弾く。2 段目は到達しない）。
        Err(msg) => assert!(
            !msg.contains("ZIP bomb 対策）"),
            "実読み取り量の制限（2段目）以外の理由で失敗している: {msg}"
        ),
        // Ok で返ってくる壊れ方は2種類あり、どちらが起きたかで直す場所が違う。
        // メッセージで区別する。
        Ok(results) if !results.is_empty() => panic!(
            "S-2 違反（実読み取り量の制限が無い）: ヘッダーが 1KB と宣言したエントリが\
             上限 {} バイトを超えて全量展開された（上限より後ろに置いた目印が {} 件ヒットした）",
            MAX_ENTRY_BYTES,
            results.len()
        ),
        Ok(_) => panic!(
            "S-2 違反（上限超過が Err になっていない）: 上限 {} バイトで黙って切り詰められ、\
             欠けたまま成功として返された（目印は 0 件＝全量展開はされていない）。\
             切り詰めを成功扱いにすると共有文字列が欠けて検索ヒットが静かに漏れる",
            MAX_ENTRY_BYTES
        ),
    }
}

// ─── S-2: 上限ロジックの高速テスト（limit を注入して 50MB に依存させない）───
//
// `read_zip_entry_result_with_limit` は上限を引数に取るシームで、
// プロダクションコードは常に `MAX_ENTRY_BYTES` を渡す。ここでは 64 バイトを
// 渡して、境界値・宣言値の偽装・「不在」と「読み取り失敗」の区別を
// 一時ファイル数十バイトで検証する。

use office_grep::zip_util::read_zip_entry_result_with_limit;

/// 手組み ZIP を一時ファイルに書き、`limit` を指定して読む。
///
/// `TempDir` は `ZipArchive`（＝開いたままの `File`）より後に落とす。
/// Windows では開いているファイルを消せず、後始末が黙って失敗するため。
fn read_forged_with_limit(
    entries: &[ForgedEntry],
    name: &str,
    limit: u64,
) -> Result<Option<String>, String> {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("probe.zip");
    std::fs::write(&path, build_forged_zip(entries)).unwrap();
    let result = {
        let file = std::fs::File::open(&path).unwrap();
        let mut zf = zip::ZipArchive::new(file).unwrap();
        read_zip_entry_result_with_limit(&mut zf, name, limit)
    };
    drop(dir);
    result
}

/// S-2-2: 存在しないエントリは `Ok(None)`。
/// 「不在」を「読み取り失敗」と混同しないことが、xlsx の共有文字列を
/// `read_zip_entry_result` に寄せられる前提になっている。
#[test]
fn s2_absent_entry_is_ok_none() {
    let data = b"hello";
    let entries = [ForgedEntry {
        name: "a.xml",
        data,
        declared_size: None,
    }];
    let got = read_forged_with_limit(&entries, "missing.xml", 64);
    assert_eq!(got, Ok(None), "不在は Ok(None) で返ること");
}

/// S-2-3: 上限ちょうどのエントリは読めること（境界値: `len == limit` は通る）。
///
/// 実装は `take(limit + 1)` で読んで長さを見る。`take(limit)` にすると
/// 「上限ちょうどの正当なエントリ」と「切り詰められた巨大エントリ」が
/// 区別できなくなるため、この境界は落とせない。
#[test]
fn s2_exact_limit_is_read() {
    let data = vec![b'x'; 64];
    let entries = [ForgedEntry {
        name: "a.xml",
        data: &data,
        declared_size: None,
    }];
    let got = read_forged_with_limit(&entries, "a.xml", 64);
    assert_eq!(
        got,
        Ok(Some("x".repeat(64))),
        "上限ちょうど（64バイト）は読めること"
    );
}

/// S-2-4: ヘッダーが正直に上限超を宣言している場合は、宣言値の検査（1段目）で
/// 弾かれること。
#[test]
fn s2_honest_declared_size_over_limit_is_err() {
    let data = vec![b'x'; 65];
    let entries = [ForgedEntry {
        name: "a.xml",
        data: &data,
        declared_size: None,
    }];
    let err = read_forged_with_limit(&entries, "a.xml", 64).unwrap_err();
    assert!(
        err.contains("サイズ制限を超えています") && !err.contains("ヘッダー宣言値"),
        "宣言値の検査（1段目）で弾かれること: {err}"
    );
}

/// S-2-5: ヘッダー宣言値を偽装しても弾かれること。
///
/// かつて塞いだ穴。宣言値は 1 バイトなので 1 段目の `entry.size() > limit` は
/// 素通りする。zip 8.6 では 2 段目（実読み取り量の制限）が弾いていたが、zip 9 では
/// ライブラリが先に Err を返す。1 段目のメッセージ（「ZIP bomb 対策）」で終わる文）
/// でない Err であることを見ている。
#[test]
fn s2_forged_declared_size_is_rejected() {
    let data = vec![b'x'; 65];
    let entries = [ForgedEntry {
        name: "a.xml",
        data: &data,
        declared_size: Some(1),
    }];
    let err = read_forged_with_limit(&entries, "a.xml", 64).unwrap_err();
    assert!(
        !err.contains("ZIP bomb 対策）"),
        "1 段目以外（ライブラリまたは 2 段目）で弾かれること: {err}"
    );
}

/// S-2-6: 上限内でも UTF-8 として不正なら `Err`。
/// 「不在（`Ok(None)`）」と「存在したが読めない（`Err`）」が区別されること。
#[test]
fn s2_invalid_utf8_is_err_not_absent() {
    let data = vec![0xff, 0xfe, 0xfd];
    let entries = [ForgedEntry {
        name: "a.xml",
        data: &data,
        declared_size: None,
    }];
    let err = read_forged_with_limit(&entries, "a.xml", 64).unwrap_err();
    assert!(
        err.contains("不正な UTF-8"),
        "不在ではなく読み取り失敗として返ること: {err}"
    );
}

// ─── S-2: 上限超過のパートをスキップ一覧に載せる ───────────────────────
//
// 上限を超えたパートが黙って読み飛ばされると、利用者はヒットの取りこぼしに
// 気づけない。宣言サイズだけを上限超にしたエントリなら 1 段目の検査が本物の
// `MAX_ENTRY_BYTES` で発火するので、50MB のフィクスチャは要らない。検索は
// `start_search` から通し、パーサーからスキップ一覧までの配線ごと見る。

/// 上限を超えると宣言するエントリの宣言値
const S2_OVER_LIMIT: Option<u32> = Some((MAX_ENTRY_BYTES + 1) as u32);
/// フィクスチャの中で探す語
const S2_HIT_WORD: &str = "S2HITWORD";

/// `entries` を `file_name` の ZIP にして検索し、(ヒットの値, スキップの理由) を返す
fn search_forged(file_name: &str, entries: &[ForgedEntry]) -> (Vec<String>, Vec<String>) {
    search_forged_with(file_name, entries, |_| {})
}

/// [`search_forged`] の、検索条件を変えられる版
fn search_forged_with(
    file_name: &str,
    entries: &[ForgedEntry],
    configure: impl FnOnce(&mut SearchCriteria),
) -> (Vec<String>, Vec<String>) {
    search_zip_bytes(file_name, &build_forged_zip(entries), configure)
}

/// ZIP のバイト列を `file_name` に書いて検索し、(ヒットの値, スキップの理由) を返す
fn search_zip_bytes(
    file_name: &str,
    bytes: &[u8],
    configure: impl FnOnce(&mut SearchCriteria),
) -> (Vec<String>, Vec<String>) {
    use office_grep::searcher::{SearchMsg, start_search};

    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join(file_name), bytes).unwrap();
    let mut criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: S2_HIT_WORD.to_string(),
        target_excel: true,
        target_word: true,
        target_powerpoint: true,
        search_timeout_secs: 60,
        ..Default::default()
    };
    configure(&mut criteria);
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    start_search(criteria, tx, cancel);
    let (mut hits, mut skipped) = (Vec::new(), Vec::new());
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => hits.push(r.full_value),
            SearchMsg::Skipped(_, reason) => skipped.push(reason),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    (hits, skipped)
}

/// 正直なサイズのエントリ
fn honest<'a>(name: &'a str, data: &'a str) -> ForgedEntry<'a> {
    ForgedEntry {
        name,
        data: data.as_bytes(),
        declared_size: None,
    }
}

/// 上限超を宣言するエントリ（中身はヒットする語を含む小さな XML）
fn over_limit<'a>(name: &'a str, data: &'a str) -> ForgedEntry<'a> {
    ForgedEntry {
        name,
        data: data.as_bytes(),
        declared_size: S2_OVER_LIMIT,
    }
}

const TWO_SHEET_WORKBOOK: &str = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Big" sheetId="1" r:id="rId1"/><sheet name="Small" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
const TWO_SHEET_RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="worksheets/sheet2.xml"/></Relationships>"#;
const HIT_SHEET: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>S2HITWORD</t></is></c></row></sheetData></worksheet>"#;

/// 上限を超えたシートはスキップ一覧に理由つきで載り、ほかのシートのヒットは残ること。
#[test]
fn s2_oversized_sheet_is_reported_and_other_sheets_are_searched() {
    let (hits, skipped) = search_forged(
        "big.xlsx",
        &[
            honest("xl/workbook.xml", TWO_SHEET_WORKBOOK),
            honest("xl/_rels/workbook.xml.rels", TWO_SHEET_RELS),
            over_limit("xl/worksheets/sheet1.xml", HIT_SHEET),
            honest("xl/worksheets/sheet2.xml", HIT_SHEET),
        ],
    );
    assert_eq!(hits, [S2_HIT_WORD], "読めるシートのヒットは残ること");
    assert_eq!(
        skipped.len(),
        1,
        "スキップ一覧に 1 行で載ること: {skipped:?}"
    );
    assert!(
        skipped[0].contains("xl/worksheets/sheet1.xml")
            && skipped[0].contains("サイズ制限を超えています")
            && skipped[0].contains("50MB"),
        "どのパートをなぜ読めなかったかが分かること: {}",
        skipped[0]
    );
}

/// 正常なファイルでは警告が出ないこと（陽性対照）。
#[test]
fn s2_within_limit_parts_produce_no_warning() {
    let (hits, skipped) = search_forged(
        "ok.xlsx",
        &[
            honest("xl/workbook.xml", TWO_SHEET_WORKBOOK),
            honest("xl/_rels/workbook.xml.rels", TWO_SHEET_RELS),
            honest("xl/worksheets/sheet1.xml", HIT_SHEET),
            honest("xl/worksheets/sheet2.xml", HIT_SHEET),
        ],
    );
    assert_eq!(hits.len(), 2);
    assert!(skipped.is_empty(), "{skipped:?}");
}

/// `workbook.xml` が上限を超えたら、「見つかりません」ではなく本当の理由で載ること。
#[test]
fn s2_oversized_workbook_is_reported_with_the_real_reason() {
    let (hits, skipped) = search_forged(
        "big.xlsx",
        &[
            over_limit("xl/workbook.xml", TWO_SHEET_WORKBOOK),
            honest("xl/_rels/workbook.xml.rels", TWO_SHEET_RELS),
            honest("xl/worksheets/sheet1.xml", HIT_SHEET),
        ],
    );
    assert!(hits.is_empty());
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(
        skipped[0].contains("サイズ制限を超えています") && !skipped[0].contains("見つかりません"),
        "{}",
        skipped[0]
    );
}

/// ブックの rels が上限を超えたら、全シートが消えるのでファイル全体を載せること。
#[test]
fn s2_oversized_workbook_rels_is_reported() {
    let (_, skipped) = search_forged(
        "big.xlsx",
        &[
            honest("xl/workbook.xml", TWO_SHEET_WORKBOOK),
            over_limit("xl/_rels/workbook.xml.rels", TWO_SHEET_RELS),
            honest("xl/worksheets/sheet1.xml", HIT_SHEET),
        ],
    );
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0].contains("workbook.xml.rels"), "{}", skipped[0]);
}

/// 1 パートの上限いっぱいを宣言するパートを 11 個並べると、合計の上限（512MB、S-23）に
/// 収まる 10 個だけを読み、残りをスキップ一覧に載せること。各形式の入口から確かめる。
#[test]
fn s23_parts_over_the_total_limit_are_reported_in_every_ooxml_format() {
    let header = r#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>S2HITWORD</w:t></w:r></w:p></w:hdr>"#;
    let slide = r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>S2HITWORD</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
    let ids = 10..21;
    let sheets: String = ids
        .clone()
        .map(|i| format!(r#"<sheet name="S{i}" sheetId="{i}" r:id="rId{i}"/>"#))
        .collect();
    let workbook = format!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{sheets}</sheets></workbook>"#
    );
    let targets: String = ids
        .clone()
        .map(|i| format!(r#"<Relationship Id="rId{i}" Target="worksheets/sheet{i}.xml"/>"#))
        .collect();
    let rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{targets}</Relationships>"#
    );
    for (file_name, fixed, part, xml) in [
        (
            "t.docx",
            vec![honest("word/document.xml", "<document/>")],
            "word/header",
            header,
        ),
        (
            "t.xlsx",
            vec![
                honest("xl/workbook.xml", &workbook),
                honest("xl/_rels/workbook.xml.rels", &rels),
            ],
            "xl/worksheets/sheet",
            HIT_SHEET,
        ),
        (
            "t.pptx",
            vec![honest("ppt/presentation.xml", "<presentation/>")],
            "ppt/slides/slide",
            slide,
        ),
    ] {
        let names: Vec<String> = ids.clone().map(|i| format!("{part}{i}.xml")).collect();
        let mut entries = fixed;
        entries.extend(names.iter().map(|name| ForgedEntry {
            name,
            data: xml.as_bytes(),
            declared_size: Some(MAX_ENTRY_BYTES as u32),
        }));
        let (hits, skipped) = search_forged(file_name, &entries);
        assert_eq!(hits.len(), 10, "{file_name}: {skipped:?}");
        assert_eq!(skipped.len(), 1, "{file_name}: {skipped:?}");
        assert!(
            skipped[0].contains(&format!(
                "（{part}20.xml を読むと、展開後の合計が 1 ファイルの上限（512MB）を超えます）"
            )),
            "{file_name}: {skipped:?}"
        );
    }
}

/// 同じパートを何度読んでも、警告には 1 回しか出ないこと。
#[test]
fn s2_part_read_twice_is_reported_once() {
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="worksheets/sheet1.xml"/></Relationships>"#;
    let (_, skipped) = search_forged(
        "big.xlsx",
        &[
            honest("xl/workbook.xml", TWO_SHEET_WORKBOOK),
            honest("xl/_rels/workbook.xml.rels", rels),
            over_limit("xl/worksheets/sheet1.xml", HIT_SHEET),
        ],
    );
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert_eq!(
        skipped[0].matches("sheet1.xml").count(),
        1,
        "{}",
        skipped[0]
    );
}

/// パートが多くても警告は 1 行で、先頭 5 件と残りの件数にまとまること。
#[test]
fn s2_many_failed_parts_collapse_into_one_warning() {
    let names: Vec<String> = (1..=7)
        .map(|i| format!("xl/worksheets/sheet{i}.xml"))
        .collect();
    let workbook = format!(
        r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{}</sheets></workbook>"#,
        (1..=7)
            .map(|i| format!(r#"<sheet name="S{i}" sheetId="{i}" r:id="rId{i}"/>"#))
            .collect::<String>()
    );
    let rels = format!(
        r#"<Relationships>{}</Relationships>"#,
        (1..=7)
            .map(|i| format!(r#"<Relationship Id="rId{i}" Target="worksheets/sheet{i}.xml"/>"#))
            .collect::<String>()
    );
    let mut entries = vec![
        honest("xl/workbook.xml", &workbook),
        honest("xl/_rels/workbook.xml.rels", &rels),
    ];
    entries.extend(names.iter().map(|n| over_limit(n, HIT_SHEET)));
    let (_, skipped) = search_forged("big.xlsx", &entries);
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert_eq!(
        skipped[0].matches("サイズ制限").count(),
        5,
        "{}",
        skipped[0]
    );
    assert!(skipped[0].contains("ほか 2 件"), "{}", skipped[0]);
}

/// ドキュメントプロパティのパートも対象であること（`read_doc_props` の経路）。
#[test]
fn s2_oversized_doc_props_are_reported() {
    let (hits, skipped) = search_forged(
        "big.xlsx",
        &[
            over_limit("docProps/core.xml", "<coreProperties/>"),
            honest("xl/workbook.xml", ONE_SHEET_WORKBOOK),
            honest("xl/_rels/workbook.xml.rels", ONE_SHEET_RELS),
            honest("xl/worksheets/sheet1.xml", HIT_SHEET),
        ],
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0].contains("docProps/core.xml"), "{}", skipped[0]);
}

const DOCX_HIT: &str = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>S2HITWORD</w:t></w:r></w:p></w:body></w:document>"#;
const DOCX_HEADER_HIT: &str = r#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>S2HITWORD</w:t></w:r></w:p></w:hdr>"#;

/// docx の本文が上限を超えても、理由が載り、ヘッダーのヒットは残ること。
#[test]
fn s2_oversized_docx_body_is_reported() {
    let (hits, skipped) = search_forged(
        "big.docx",
        &[
            over_limit("word/document.xml", DOCX_HIT),
            honest("word/header1.xml", DOCX_HEADER_HIT),
        ],
    );
    assert_eq!(hits, [S2_HIT_WORD], "読めるパートのヒットは残ること");
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0].contains("word/document.xml"), "{}", skipped[0]);
}

const PPTX_HIT: &str = r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>S2HITWORD</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;

/// pptx のスライドが上限を超えても、理由が載り、ほかのスライドのヒットは残ること。
#[test]
fn s2_oversized_pptx_slide_is_reported() {
    let (hits, skipped) = search_forged(
        "big.pptx",
        &[
            over_limit("ppt/slides/slide1.xml", PPTX_HIT),
            honest("ppt/slides/slide2.xml", PPTX_HIT),
        ],
    );
    assert_eq!(hits, [S2_HIT_WORD], "読めるスライドのヒットは残ること");
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(
        skipped[0].contains("ppt/slides/slide1.xml"),
        "{}",
        skipped[0]
    );
}

const ODF_NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0""#;

/// ODF 3 形式の、ヒットする語を含む `content.xml`
fn odf_content(ext: &str) -> String {
    let body = match ext {
        "odt" => "<office:text><text:p>S2HITWORD</text:p></office:text>",
        "ods" => {
            r#"<office:spreadsheet><table:table table:name="S"><table:table-row><table:table-cell><text:p>S2HITWORD</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet>"#
        }
        "odp" => {
            r#"<office:presentation><draw:page draw:name="p1"><draw:frame><draw:text-box><text:p>S2HITWORD</text:p></draw:text-box></draw:frame></draw:page></office:presentation>"#
        }
        _ => unreachable!(),
    };
    format!(
        r#"<office:document-content {ODF_NS}><office:body>{body}</office:body></office:document-content>"#
    )
}

/// ODF の `content.xml` が上限を超えたら、「見つかりません」ではなく本当の理由で載ること。
#[test]
fn s2_oversized_odf_content_is_reported_with_the_real_reason() {
    for ext in ["odt", "ods", "odp"] {
        let content = odf_content(ext);
        let (hits, skipped) = search_forged(
            &format!("big.{ext}"),
            &[over_limit("content.xml", &content)],
        );
        assert!(hits.is_empty(), "{ext}");
        assert_eq!(skipped.len(), 1, "{ext}: {skipped:?}");
        assert!(
            skipped[0].contains("サイズ制限を超えています")
                && !skipped[0].contains("見つかりません"),
            "{ext}: {}",
            skipped[0]
        );
    }
}

/// ODF の `styles.xml` が上限を超えても、理由が載り、`content.xml` のヒットは残ること。
/// 3 形式とも見るのは、警告を返す窓口がパーサーごとにあるため。
#[test]
fn s2_oversized_odf_styles_are_reported() {
    for ext in ["odt", "ods", "odp"] {
        let content = odf_content(ext);
        let (hits, skipped) = search_forged(
            &format!("big.{ext}"),
            &[
                honest("content.xml", &content),
                over_limit("styles.xml", "<office:document-styles/>"),
            ],
        );
        assert_eq!(hits, [S2_HIT_WORD], "{ext}");
        assert_eq!(skipped.len(), 1, "{ext}: {skipped:?}");
        assert!(skipped[0].contains("styles.xml"), "{ext}: {}", skipped[0]);
    }
}

/// 宣言値を偽らない実寸のシートでも同じであること。圧縮率の高い 50MB 超のシートは
/// 7MB ほどのファイルになり、ファイルサイズ上限（S-6）を通ってこの経路に届く。
/// ヒットする語は上限より手前の 1 行目に置く。展開の前に弾くので検索は一瞬で終わる。
#[test]
fn s2_real_oversized_sheet_is_reported() {
    let mut sheet = String::from(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>S2HITWORD</t></is></c></row>"#,
    );
    let mut row = 2;
    while sheet.len() as u64 <= MAX_ENTRY_BYTES {
        sheet.push_str(&format!(
            r#"<row r="{row}"><c r="A{row}" t="inlineStr"><is><t>filler {row}</t></is></c></row>"#
        ));
        row += 1;
    }
    sheet.push_str("</sheetData></worksheet>");

    let (hits, skipped) = search_forged(
        "big.xlsx",
        &[
            honest("xl/workbook.xml", ONE_SHEET_WORKBOOK),
            honest("xl/_rels/workbook.xml.rels", ONE_SHEET_RELS),
            honest("xl/worksheets/sheet1.xml", &sheet),
        ],
    );
    assert!(hits.is_empty(), "上限を超えたシートは読まれないこと");
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(
        skipped[0].contains("xl/worksheets/sheet1.xml") && skipped[0].contains("50MB"),
        "{}",
        skipped[0]
    );
}

/// `xl/styles.xml` は全セルの解釈（日付・取り消し線）を決めるので、読めなければ
/// 誤ったヒットと取りこぼしを出さず、ファイルごとスキップすること。
#[test]
fn s2_oversized_xlsx_styles_skip_the_whole_file() {
    let (hits, skipped) = search_forged(
        "big.xlsx",
        &[
            over_limit("xl/styles.xml", "<styleSheet/>"),
            honest("xl/workbook.xml", TWO_SHEET_WORKBOOK),
            honest("xl/_rels/workbook.xml.rels", TWO_SHEET_RELS),
            honest("xl/worksheets/sheet1.xml", HIT_SHEET),
        ],
    );
    assert!(
        hits.is_empty(),
        "解釈を確定できないセルをヒットにしないこと"
    );
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(
        skipped[0].contains("xl/styles.xml") && !skipped[0].contains("読めた部分"),
        "{}",
        skipped[0]
    );
}

/// ODF の `styles.xml` も、取り消し線を除外する設定では全体の解釈に関わるので
/// ファイルごとスキップすること。
#[test]
fn s2_oversized_odf_styles_skip_the_file_when_excluding_strikethrough() {
    for ext in ["odt", "ods", "odp"] {
        let content = odf_content(ext);
        let (hits, skipped) = search_forged_with(
            &format!("big.{ext}"),
            &[
                honest("content.xml", &content),
                over_limit("styles.xml", "<office:document-styles/>"),
            ],
            |c| c.skip_strikethrough = true,
        );
        assert!(hits.is_empty(), "{ext}");
        assert_eq!(skipped.len(), 1, "{ext}: {skipped:?}");
        assert!(!skipped[0].contains("読めた部分"), "{ext}: {}", skipped[0]);
    }
}

/// 名前に `chart` や `drawing` を含むだけの画像は、読みに行かず警告も出さないこと。
/// rels の Target は部分一致で判定しているので、拡張子で絞らないと正常なファイルに
/// 「不正な UTF-8」の警告が出る。
#[test]
fn s2_binary_part_named_like_a_chart_is_not_reported() {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\xff\xfe";
    let binary = |name| ForgedEntry {
        name,
        data: PNG,
        declared_size: None,
    };

    let doc_rels =
        r#"<Relationships><Relationship Id="rId1" Target="media/flowchart.png"/></Relationships>"#;
    let (hits, skipped) = search_forged(
        "ok.docx",
        &[
            honest("word/document.xml", DOCX_HIT),
            honest("word/_rels/document.xml.rels", doc_rels),
            binary("word/media/flowchart.png"),
        ],
    );
    assert_eq!(hits.len(), 1);
    assert!(skipped.is_empty(), "docx: {skipped:?}");

    let slide_rels = r#"<Relationships><Relationship Id="rId1" Target="../media/chart_comment.png"/></Relationships>"#;
    let (hits, skipped) = search_forged(
        "ok.pptx",
        &[
            honest("ppt/slides/slide1.xml", PPTX_HIT),
            honest("ppt/slides/_rels/slide1.xml.rels", slide_rels),
            binary("ppt/media/chart_comment.png"),
        ],
    );
    assert_eq!(hits.len(), 1);
    assert!(skipped.is_empty(), "pptx: {skipped:?}");

    let sheet_rels = r#"<Relationships><Relationship Id="rId1" Target="../media/drawing_comments.png"/><Relationship Id="rId2" Target="../drawings/drawing1.xml"/></Relationships>"#;
    let drawing_rels = r#"<Relationships><Relationship Id="rId1" Target="../media/chart_logo.png"/></Relationships>"#;
    let (hits, skipped) = search_forged(
        "ok.xlsx",
        &[
            honest("xl/workbook.xml", ONE_SHEET_WORKBOOK),
            honest("xl/_rels/workbook.xml.rels", ONE_SHEET_RELS),
            honest("xl/worksheets/sheet1.xml", HIT_SHEET),
            honest("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels),
            honest("xl/drawings/drawing1.xml", "<wsDr/>"),
            honest("xl/drawings/_rels/drawing1.xml.rels", drawing_rels),
            binary("xl/media/drawing_comments.png"),
            binary("xl/media/chart_logo.png"),
        ],
    );
    assert_eq!(hits.len(), 1);
    assert!(skipped.is_empty(), "xlsx: {skipped:?}");
}

/// `entry` のローカルヘッダーの署名を壊した ZIP を作る。中央ディレクトリは無傷なので
/// `ZipArchive::new` は通り、そのエントリを開くときに初めて失敗する。
fn zip_with_broken_local_header(entries: &[ForgedEntry], entry: &str) -> Vec<u8> {
    let mut bytes = build_forged_zip(entries);
    let name_at = bytes
        .windows(entry.len())
        .position(|w| w == entry.as_bytes())
        .expect("エントリ名が見つかること");
    // ローカルヘッダーの固定部は 30 バイトで、その直後に名前が続く
    bytes[name_at - 30] = 0;
    bytes
}

/// ローカルヘッダーが壊れたシートは「不在」ではなく、読めなかったパートとして載ること。
#[test]
fn s2_broken_local_header_is_reported_for_a_named_part() {
    let bytes = zip_with_broken_local_header(
        &[
            honest("xl/workbook.xml", TWO_SHEET_WORKBOOK),
            honest("xl/_rels/workbook.xml.rels", TWO_SHEET_RELS),
            honest("xl/worksheets/sheet1.xml", HIT_SHEET),
            honest("xl/worksheets/sheet2.xml", HIT_SHEET),
        ],
        "xl/worksheets/sheet1.xml",
    );
    let (hits, skipped) = search_zip_bytes("broken.xlsx", &bytes, |_| {});
    assert_eq!(hits, [S2_HIT_WORD], "読めるシートのヒットは残ること");
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(
        skipped[0].contains("xl/worksheets/sheet1.xml"),
        "{}",
        skipped[0]
    );
}

/// 一覧から探すパート（pptx のスライド）でも、ヘッダーが壊れていれば載ること。
/// `zip_names` が開けないエントリを落とすと、読みに行く前に消えて通知されない。
#[test]
fn s2_broken_local_header_is_reported_for_an_enumerated_part() {
    let bytes = zip_with_broken_local_header(
        &[
            honest("ppt/slides/slide1.xml", PPTX_HIT),
            honest("ppt/slides/slide2.xml", PPTX_HIT),
        ],
        "ppt/slides/slide1.xml",
    );
    let (hits, skipped) = search_zip_bytes("broken.pptx", &bytes, |_| {});
    assert_eq!(hits, [S2_HIT_WORD], "読めるスライドのヒットは残ること");
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(
        skipped[0].contains("ppt/slides/slide1.xml"),
        "{}",
        skipped[0]
    );
}

// ─── xlsx: ブックの rels からシートのパートを解決する ───────────────────

const ONE_SHEET_RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#;
const ONE_SHEET_WORKBOOK: &str = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Only" sheetId="1" r:id="rId1"/></sheets></workbook>"#;

/// `rels` の Target でシートを指す xlsx を検索する。シートの本体は `sheet_entry` に置く
fn search_xlsx_with_rels(rels: &str, sheet_entry: &str) -> (Vec<String>, Vec<String>) {
    search_forged(
        "rels.xlsx",
        &[
            honest("xl/workbook.xml", ONE_SHEET_WORKBOOK),
            honest("xl/_rels/workbook.xml.rels", rels),
            honest(sheet_entry, HIT_SHEET),
        ],
    )
}

fn rels_with_target(target: &str) -> String {
    format!(r#"<Relationships><Relationship Id="rId1" Target="{target}"/></Relationships>"#)
}

/// 絶対パスの Target のシートが検索されること。openpyxl 3.1.5 はこの形式で書く
/// （`worksheet.py` の `_path = "/xl/worksheets/sheet{0}.xml"`）。
#[test]
fn xlsx_sheet_with_absolute_target_is_searched() {
    let rels = rels_with_target("/xl/worksheets/sheet1.xml");
    let (hits, skipped) = search_xlsx_with_rels(&rels, "xl/worksheets/sheet1.xml");
    assert_eq!(hits, [S2_HIT_WORD]);
    assert!(skipped.is_empty(), "{skipped:?}");
}

/// 相対パスの Target は従来どおり `xl/` からの解決であること。
#[test]
fn xlsx_sheet_with_relative_target_is_searched() {
    let rels = rels_with_target("worksheets/sheet1.xml");
    let (hits, skipped) = search_xlsx_with_rels(&rels, "xl/worksheets/sheet1.xml");
    assert_eq!(hits, [S2_HIT_WORD]);
    assert!(skipped.is_empty(), "{skipped:?}");
}

/// S-5: `xl/` の外を指す Target は読まず、通知すること。
#[test]
fn xlsx_sheet_target_outside_xl_is_rejected_and_reported() {
    let rels = rels_with_target("../../other/sheet1.xml");
    let (hits, skipped) = search_xlsx_with_rels(&rels, "other/sheet1.xml");
    assert!(hits.is_empty(), "xl/ の外は読まないこと: {hits:?}");
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0].contains("Only"), "{}", skipped[0]);
}

/// rels が指すシートが ZIP に無ければ、そのシートを通知すること。
#[test]
fn xlsx_sheet_missing_from_the_zip_is_reported() {
    let rels = rels_with_target("worksheets/sheet1.xml");
    let (hits, skipped) = search_xlsx_with_rels(&rels, "xl/worksheets/other.xml");
    assert!(hits.is_empty());
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0].contains("Only"), "{}", skipped[0]);
}

/// シートの r:id が rels に無ければ、そのシートを通知すること。
#[test]
fn xlsx_sheet_without_a_relationship_is_reported() {
    let rels = rels_with_target("worksheets/sheet1.xml").replace("rId1", "rId9");
    let (hits, skipped) = search_xlsx_with_rels(&rels, "xl/worksheets/sheet1.xml");
    assert!(hits.is_empty());
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0].contains("Only"), "{}", skipped[0]);
}
