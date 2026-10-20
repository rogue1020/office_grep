//! 外部OSS実ファイルスモークテスト（Apache POI / LibreOffice core）
//!
//! `tests/fixtures/external_corpus/` 配下の実ファイルを使い、`docs/KNOWN_LIMITATIONS.md`
//! で「実ファイル未検証」から除外した3項目（xlsx テーブル名・pptx セクション名・
//! docx `word/glossary/`）が実際にヒットすることを確認する。`GIF/` と同じく
//! git 管理外・ローカル配置前提のため `#[ignore]`。出典・ライセンス・取得手順は
//! `docs/TESTING.md`「外部OSS実ファイル fixture（external_corpus/）」参照。
//!
//! 実行方法:
//!   cargo test --test integration -- --ignored external_corpus::

use std::path::{Path, PathBuf};

use office_grep::criteria::SearchCriteria;
use office_grep::excel::xlsx::search_xlsx_file;
use office_grep::matcher::build_pattern;
use office_grep::powerpoint::pptx::search_pptx_file;
use office_grep::result::ItemType;
use office_grep::word::docx::search_docx_file;

const FIXTURE_MISSING_HINT: &str =
    "requires tests/fixtures/external_corpus test data (see docs/TESTING.md)";

fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/external_corpus")
}

fn criteria() -> SearchCriteria {
    SearchCriteria {
        target_excel: true,
        target_word: true,
        target_powerpoint: true,
        search_timeout_secs: 10,
        ..Default::default()
    }
}

#[test]
#[ignore = "requires tests/fixtures/external_corpus test data (see docs/TESTING.md)"]
fn external_corpus_pptx_section_name_is_searchable() {
    let path = corpus_dir().join("libreoffice/sd_slide-sections.pptx");
    assert!(path.exists(), "{FIXTURE_MISSING_HINT}: {}", path.display());
    let pattern = build_pattern("section-demo", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria(), &pattern).unwrap();
    assert!(
        results.iter().any(|r| r.item_type == ItemType::SectionName),
        "p14:section name=\"section-demo\" がセクション名としてヒットするはず。結果: {results:?}"
    );
}

#[test]
#[ignore = "requires tests/fixtures/external_corpus test data (see docs/TESTING.md)"]
fn external_corpus_docx_glossary_text_is_searchable() {
    let path = corpus_dir().join("libreoffice/sw_glossaryWithEmail.docx");
    assert!(path.exists(), "{FIXTURE_MISSING_HINT}: {}", path.display());
    let pattern = build_pattern("someone@example.com", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria(), &pattern).unwrap();
    assert!(
        results
            .iter()
            .any(|r| r.item_type == ItemType::BuildingBlock),
        "word/glossary/document.xml 内のメールアドレスが文書パーツとしてヒットするはず。結果: {results:?}"
    );
}

#[test]
#[ignore = "requires tests/fixtures/external_corpus test data (see docs/TESTING.md)"]
fn external_corpus_xlsx_table_name_is_searchable_libreoffice_source() {
    let path = corpus_dir().join("libreoffice/sc_TableEmptyHeaders.xlsx");
    assert!(path.exists(), "{FIXTURE_MISSING_HINT}: {}", path.display());
    let pattern = build_pattern("Bitcoin", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria(), &pattern).unwrap();
    assert!(
        results.iter().any(|r| r.item_type == ItemType::TableName),
        "xl/tables/table1.xml の name=\"Bitcoin\" がテーブル名としてヒットするはず。結果: {results:?}"
    );
}

#[test]
#[ignore = "requires tests/fixtures/external_corpus test data (see docs/TESTING.md)"]
fn external_corpus_xlsx_table_name_is_searchable_poi_source() {
    // LibreOffice由来だけでなくApache POI由来のファイルでも同じ実装経路を通ることを
    // 確認する（詳細: docs/TESTING.md「外部OSS実ファイル fixture」）。
    let path = corpus_dir().join("poi/ExcelTables.xlsx");
    assert!(path.exists(), "{FIXTURE_MISSING_HINT}: {}", path.display());
    let pattern = build_pattern("TableName", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria(), &pattern).unwrap();
    assert!(
        results.iter().any(|r| r.item_type == ItemType::TableName),
        "xl/tables/table1.xml の name=\"TableName\" がテーブル名としてヒットするはず。結果: {results:?}"
    );
}
