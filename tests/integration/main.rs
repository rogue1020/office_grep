//! 統合テストの束ね役。
//!
//! cargo は `tests/*.rs` を 1 ファイル＝1 テストバイナリとして扱うが、
//! `tests/<dir>/main.rs` はディレクトリ全体で 1 バイナリになり、`<dir>/` 配下の
//! 他の `.rs` は独立したターゲットとして検出されない。ここに `mod` を並べることで
//! リンク回数とバイナリ本数を減らす。
//!
//! **なぜ束ねるか**（2026-08-28 の実測）:
//!
//! `.cargo/config.toml` の `-C target-feature=+crt-static` により、テストバイナリは
//! 1 本あたり約 20 MB の静的リンクになる。テストファイルを分けたままだと cargo が
//! `link.exe` をファイル数だけ並列起動し、実測で **16 本同時・合計 20,152 MB の
//! コミット**を要求した。その結果:
//!
//! - Windows が `C:\pagefile.sys` を約 10 GB 緊急拡張し、C: のディスクアクティブ
//!   時間が 613% に達する
//! - 拡張が間に合わないと `memory allocation of N bytes failed` /
//!   `link.exe error 1102` で落ち、`target/` に切り詰められた rmeta が残って
//!   以降のビルドが `only metadata stub found for rlib dependency test` で連鎖失敗する
//! - リンク直後の新品バイナリ（合計 222 MB）の初回実行にウイルス対策のスキャンが
//!   かかり、コールドで 36.8 秒（ウォームは 3.4 秒）
//!
//! いずれもバイナリ本数に比例するため、束ねることが唯一の構造的な対処になる。
//!
//! **個別実行の書き方**が変わる点に注意:
//!
//! ```bash
//! cargo test --test integration security::          # ファイル単位
//! cargo test --test integration security::s9        # テスト単位
//! ```

/// `main.rs` への `mod` 宣言漏れを検出する。
///
/// このディレクトリに `.rs` を足して `mod` を書き忘れると、そのファイルは
/// コンパイルもされず**エラーにもならず黙って無視される**。テスト総数の一致では
/// 「1 ファイルまるごと落ちて偶然同数」を排除できないため、ファイル一覧と
/// `mod` 宣言を直接突き合わせる。
///
/// `main.rs` 自身を読んで宣言を集めるので、**この検査自体に保守は要らない**
/// （ファイル追加時に更新するのは `mod` の 1 行だけ）。
///
/// 検出は安全側（誤検知はしても見逃さない）に倒してある。`mod foo; // 補足` の
/// ように行末コメントを付けると `;` で終わらなくなり、このテストが落ちる。
/// サブディレクトリも `read_dir` が非再帰なので `mod` 側が余って落ちる。
/// どちらも「壊れている」のではなく、この検査の対象外という意味。
#[test]
fn every_test_file_is_declared_as_a_mod() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/integration");

    // to_string_lossy: 非 UTF-8 のファイル名を黙って捨てると「宣言漏れの見逃し」
    // 方向に倒れるため、化けてでも一覧に残して不一致として検出させる。
    // strip_suffix: trim_end_matches は接尾辞を繰り返し剥がすので使わない。
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .expect("tests/integration/ を読めない")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "main.rs")
        .filter_map(|n| n.strip_suffix(".rs").map(str::to_string))
        .collect();
    files.sort();

    let source = std::fs::read_to_string(dir.join("main.rs")).expect("main.rs を読めない");
    let mut declared: Vec<String> = source
        .lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("mod ")?
                .strip_suffix(';')
                .map(str::to_string)
        })
        .collect();
    declared.sort();

    assert_eq!(
        files, declared,
        "tests/integration/ のファイル一覧と main.rs の mod 宣言が一致しない。\
         mod を書き忘れたファイルはコンパイルされず黙って無視される"
    );
}

mod app_logic;
mod attributes_and_namespaces;
mod common;
mod csv_output;
mod docx_parser;
mod exclude_pattern;
mod external_corpus;
mod extraction_coverage;
mod file_not_contains;
mod gif_realworld;
mod matched_terms;
mod nesting_and_empty_elements;
mod odf_integration;
mod odf_styles;
mod office_integration;
mod part_names;
mod pdf_memory;
mod pdf_table_duplicate;
mod pptx_parser;
mod search_conditions;
mod search_controller;
mod search_progress_cancel;
mod security;
mod session_migration;
mod text_encoding;
mod width_normalize;
mod xml_references;
mod xml_truncation;
