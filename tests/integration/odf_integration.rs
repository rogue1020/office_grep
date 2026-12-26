//! ODS / ODP / ODT の統合テスト
//! zip クレートで最小 ODF ファイルをメモリ上に構築し、
//! search_*_file を実際に呼び出してテストする

use office_grep::criteria::SearchCriteria;
use office_grep::matcher::build_pattern;
use office_grep::odf::odp::search_odp_file;
use office_grep::odf::ods::search_ods_file;
use office_grep::odf::odt::search_odt_file;
use office_grep::result::ItemType;

use crate::common::{build_zip, write_tempfile};

// ─── ヘルパー ──────────────────────────────────────────────────────

fn make_criteria() -> SearchCriteria {
    SearchCriteria {
        // exclude_hidden はデフォルト false（＝非表示シート・行・列も検索対象）
        search_timeout_secs: 10,
        ..Default::default()
    }
}

// ─── ODS XML 定数 ─────────────────────────────────────────────────

const ODS_CONTENT_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:spreadsheet>
      <table:table table:name="Sheet1">
        <table:table-row>
          <table:table-cell><text:p>target_cell</text:p></table:table-cell>
        </table:table-row>
      </table:table>
    </office:spreadsheet>
  </office:body>
</office:document-content>"#;

fn build_ods() -> Vec<u8> {
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;

    build_zip(&[
        ("META-INF/manifest.xml", manifest_xml),
        ("content.xml", ODS_CONTENT_XML),
    ])
}

// ─── ODP XML 定数 ─────────────────────────────────────────────────

const ODP_CONTENT_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:presentation>
      <draw:page>
        <draw:text-box><text:p>target_slide</text:p></draw:text-box>
      </draw:page>
    </office:presentation>
  </office:body>
</office:document-content>"#;

fn build_odp() -> Vec<u8> {
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.presentation"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;

    build_zip(&[
        ("META-INF/manifest.xml", manifest_xml),
        ("content.xml", ODP_CONTENT_XML),
    ])
}

// ─── ODT XML 定数 ─────────────────────────────────────────────────

const ODT_CONTENT_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:text>
      <text:p>target_paragraph</text:p>
    </office:text>
  </office:body>
</office:document-content>"#;

fn build_odt() -> Vec<u8> {
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;

    build_zip(&[
        ("META-INF/manifest.xml", manifest_xml),
        ("content.xml", ODT_CONTENT_XML),
    ])
}

// ─── ODS 統合テスト ────────────────────────────────────────────────

#[test]
fn search_ods_file_finds_cell_text() {
    let (dir, path) = write_tempfile(build_ods(), "ods");
    let criteria = make_criteria();
    let pattern = build_pattern("target_cell", true, false, true).unwrap();
    let results = search_ods_file(&path, &criteria, &pattern).unwrap();
    assert!(
        !results.is_empty(),
        "ODS ファイルから target_cell が検出されるはず"
    );
    assert!(
        results.iter().any(|r| r.item_type == ItemType::Cell),
        "ItemType::Cell が含まれるはず"
    );
    assert!(
        results.iter().any(|r| r.full_value == "target_cell"),
        "full_value が 'target_cell' であるはず"
    );
    drop(dir);
}

// ─── ODP 統合テスト ────────────────────────────────────────────────

#[test]
fn search_odp_file_finds_slide_text() {
    let (dir, path) = write_tempfile(build_odp(), "odp");
    let criteria = make_criteria();
    let pattern = build_pattern("target_slide", true, false, true).unwrap();
    let results = search_odp_file(&path, &criteria, &pattern).unwrap();
    assert!(
        !results.is_empty(),
        "ODP ファイルから target_slide が検出されるはず"
    );
    assert!(
        results
            .iter()
            .any(|r| r.sheet_or_section.contains("スライド")),
        "sheet_or_section に 'スライド' が含まれるはず: {:?}",
        results
            .iter()
            .map(|r| &r.sheet_or_section)
            .collect::<Vec<_>>()
    );
    drop(dir);
}

// ─── ODT 統合テスト ────────────────────────────────────────────────

#[test]
fn search_odt_file_finds_paragraph_text() {
    let (dir, path) = write_tempfile(build_odt(), "odt");
    let criteria = make_criteria();
    let pattern = build_pattern("target_paragraph", true, false, true).unwrap();
    let results = search_odt_file(&path, &criteria, &pattern).unwrap();
    assert!(
        !results.is_empty(),
        "ODT ファイルから target_paragraph が検出されるはず"
    );
    assert!(
        results.iter().any(|r| r.item_type == ItemType::Paragraph),
        "ItemType::Paragraph が含まれるはず"
    );
    assert!(
        results.iter().any(|r| r.full_value == "target_paragraph"),
        "full_value が 'target_paragraph' であるはず"
    );
    drop(dir);
}

// ─── ODT 脚注 ────────────────────────────────────────

const ODT_FOOTNOTE_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:text>
      <text:p>本文テキスト<text:note text:id="ftn1" text:note-class="footnote">
        <text:note-citation>1</text:note-citation>
        <text:note-body><text:p>footnote_target</text:p></text:note-body>
      </text:note></text:p>
    </office:text>
  </office:body>
</office:document-content>"#;

fn build_odt_footnote() -> Vec<u8> {
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;

    build_zip(&[
        ("META-INF/manifest.xml", manifest_xml),
        ("content.xml", ODT_FOOTNOTE_XML),
    ])
}

/// ODT 脚注テキストが検索にヒットすること
#[test]
fn odt_footnote_content_matched() {
    let (dir, path) = write_tempfile(build_odt_footnote(), "odt");
    let criteria = make_criteria();
    let pattern = build_pattern("footnote_target", true, false, true).unwrap();
    let results = search_odt_file(&path, &criteria, &pattern).unwrap();
    assert!(
        !results.is_empty(),
        "ODT 脚注から footnote_target が検出されるはず: {:?}",
        results
    );
    assert!(
        results
            .iter()
            .any(|r| r.sheet_or_section == "脚注" && r.full_value == "footnote_target"),
        "sheet_or_section='脚注' でヒットするはず: {:?}",
        results
    );
    drop(dir);
}

// ─── ODT 表セル ─────────────────────────────────────

const ODT_TABLE_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:text>
      <table:table table:name="TestTable">
        <table:table-row>
          <table:table-cell><text:p>table_cell_target</text:p></table:table-cell>
        </table:table-row>
      </table:table>
    </office:text>
  </office:body>
</office:document-content>"#;

fn build_odt_table() -> Vec<u8> {
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;

    build_zip(&[
        ("META-INF/manifest.xml", manifest_xml),
        ("content.xml", ODT_TABLE_XML),
    ])
}

/// ODT 表セル内テキストが検索にヒットすること
#[test]
fn odt_table_cell_matched() {
    let (dir, path) = write_tempfile(build_odt_table(), "odt");
    let criteria = make_criteria();
    let pattern = build_pattern("table_cell_target", true, false, true).unwrap();
    let results = search_odt_file(&path, &criteria, &pattern).unwrap();
    assert!(
        !results.is_empty(),
        "ODT 表セルから table_cell_target が検出されるはず: {:?}",
        results
    );
    assert!(
        results
            .iter()
            .any(|r| r.item_type == ItemType::Cell && r.full_value == "table_cell_target"),
        "ItemType::Cell でヒットするはず: {:?}",
        results
    );
    drop(dir);
}

// ─── ODS 数式セルの表示値 ──────────────────────────

const ODS_FORMULA_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:spreadsheet>
      <table:table table:name="Sheet1">
        <table:table-row>
          <table:table-cell table:formula="of:=SUM(A1:A10)">
            <text:p>formula_display_value</text:p>
          </table:table-cell>
        </table:table-row>
      </table:table>
    </office:spreadsheet>
  </office:body>
</office:document-content>"#;

fn build_ods_formula() -> Vec<u8> {
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;

    build_zip(&[
        ("META-INF/manifest.xml", manifest_xml),
        ("content.xml", ODS_FORMULA_XML),
    ])
}

/// ODS 数式セルの表示値テキストが検索にヒットすること
#[test]
fn ods_formula_cell_value_matched() {
    let (dir, path) = write_tempfile(build_ods_formula(), "ods");
    let criteria = make_criteria();
    let pattern = build_pattern("formula_display_value", true, false, true).unwrap();
    let results = search_ods_file(&path, &criteria, &pattern).unwrap();
    assert!(
        !results.is_empty(),
        "ODS 数式セルの表示値 formula_display_value が検出されるはず: {:?}",
        results
    );
    assert!(
        results
            .iter()
            .any(|r| r.item_type == ItemType::Cell && r.full_value == "formula_display_value"),
        "ItemType::Cell でヒットするはず: {:?}",
        results
    );
    drop(dir);
}

// ─── ODP 発表者ノート ──────────────────────────────

const ODP_NOTES_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
  xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:presentation>
      <draw:page>
        <draw:text-box><text:p>スライド本文</text:p></draw:text-box>
        <presentation:notes>
          <draw:text-box><text:p>notes_target_text</text:p></draw:text-box>
        </presentation:notes>
      </draw:page>
    </office:presentation>
  </office:body>
</office:document-content>"#;

fn build_odp_notes() -> Vec<u8> {
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.presentation"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;

    build_zip(&[
        ("META-INF/manifest.xml", manifest_xml),
        ("content.xml", ODP_NOTES_XML),
    ])
}

/// ODP 発表者ノートが検索にヒットすること
#[test]
fn odp_notes_matched() {
    let (dir, path) = write_tempfile(build_odp_notes(), "odp");
    let criteria = make_criteria();
    let pattern = build_pattern("notes_target_text", true, false, true).unwrap();
    let results = search_odp_file(&path, &criteria, &pattern).unwrap();
    assert!(
        !results.is_empty(),
        "ODP 発表者ノートから notes_target_text が検出されるはず: {:?}",
        results
    );
    assert!(
        results
            .iter()
            .any(|r| r.sheet_or_section.contains("ノート")),
        "sheet_or_section に 'ノート' が含まれるはず: {:?}",
        results
            .iter()
            .map(|r| &r.sheet_or_section)
            .collect::<Vec<_>>()
    );
    drop(dir);
}

// ─── ODT 取り消し線スキップ ────────────────────────

/// styles.xml に取り消し線スタイル定義を含む ODT ZIPを構築する
fn build_odt_strikethrough() -> Vec<u8> {
    // manifest.xml: ODF 仕様で必須のマニフェストファイル
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
  <manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;

    // styles.xml: スタイル "StrikeStyle" に text-line-through-style=solid を定義
    let styles_xml = r#"<?xml version="1.0"?>
<office:document-styles
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:styles>
    <style:style style:name="StrikeStyle" style:family="text">
      <style:text-properties style:text-line-through-style="solid"/>
    </style:style>
  </office:styles>
</office:document-styles>"#;

    // content.xml: "StrikeStyle" スタイルの span に取り消し線テキストを含む
    let content_xml = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:text>
      <text:p>通常テキスト <text:span text:style-name="StrikeStyle">strikethrough_target</text:span> 末尾</text:p>
    </office:text>
  </office:body>
</office:document-content>"#;

    build_zip(&[
        ("META-INF/manifest.xml", manifest_xml),
        ("content.xml", content_xml),
        ("styles.xml", styles_xml),
    ])
}

/// ODT の取り消し線テキストが skip_strikethrough=true のときスキップされること
#[test]
fn odt_strikethrough_skipped() {
    let (dir, path) = write_tempfile(build_odt_strikethrough(), "odt");
    let criteria = SearchCriteria {
        skip_strikethrough: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("strikethrough_target", true, false, true).unwrap();
    let results = search_odt_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "skip_strikethrough=true のとき取り消し線テキストはヒットしないはず: {:?}",
        results
    );
    drop(dir);
}

// ─── ODS: 非表示シート・行 ────────────────────────────────────────

const ODS_HIDDEN_SHEET_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
  xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0">
  <office:automatic-styles>
    <style:style style:name="ta1" style:family="table">
      <style:table-properties table:display="false"/>
    </style:style>
  </office:automatic-styles>
  <office:body>
    <office:spreadsheet>
      <table:table table:name="HiddenSheet" table:style-name="ta1">
        <table:table-row>
          <table:table-cell><text:p>ods_hidden_sheet_text</text:p></table:table-cell>
        </table:table-row>
      </table:table>
    </office:spreadsheet>
  </office:body>
</office:document-content>"#;

fn build_ods_with_hidden_sheet() -> Vec<u8> {
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;
    build_zip(&[
        ("META-INF/manifest.xml", manifest_xml),
        ("content.xml", ODS_HIDDEN_SHEET_XML),
    ])
}

#[test]
fn ods_hidden_sheet_excluded_when_exclude_hidden() {
    let (dir, path) = write_tempfile(build_ods_with_hidden_sheet(), "ods");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("ods_hidden_sheet_text", true, false, true).unwrap();
    let results = search_ods_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "exclude_hidden=true では非表示シートのテキストはヒットしない"
    );
    drop(dir);
}

#[test]
fn ods_hidden_sheet_included_by_default() {
    let (dir, path) = write_tempfile(build_ods_with_hidden_sheet(), "ods");
    let criteria = SearchCriteria {
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("ods_hidden_sheet_text", true, false, true).unwrap();
    let results = search_ods_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "exclude_hidden のデフォルト(false)では非表示シートのテキストがヒットする"
    );
    drop(dir);
}

const ODS_HIDDEN_ROW_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:spreadsheet>
      <table:table table:name="Sheet1">
        <table:table-row table:visibility="collapse">
          <table:table-cell><text:p>ods_hidden_row_text</text:p></table:table-cell>
        </table:table-row>
      </table:table>
    </office:spreadsheet>
  </office:body>
</office:document-content>"#;

fn build_ods_with_hidden_row() -> Vec<u8> {
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;
    build_zip(&[
        ("META-INF/manifest.xml", manifest_xml),
        ("content.xml", ODS_HIDDEN_ROW_XML),
    ])
}

#[test]
fn ods_hidden_row_excluded_when_exclude_hidden() {
    let (dir, path) = write_tempfile(build_ods_with_hidden_row(), "ods");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("ods_hidden_row_text", true, false, true).unwrap();
    let results = search_ods_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "exclude_hidden=true では非表示行のテキストはヒットしない"
    );
    drop(dir);
}

// ─── ODP: 非表示スライド ──────────────────────────────────────────

const ODP_HIDDEN_SLIDE_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
  xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0"
  xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0">
  <office:automatic-styles>
    <style:style style:name="dp1" style:family="drawing-page">
      <style:drawing-page-properties presentation:visibility="hidden"/>
    </style:style>
  </office:automatic-styles>
  <office:body>
    <office:presentation>
      <draw:page draw:name="Slide1" draw:style-name="dp1">
        <draw:text-box><text:p>odp_hidden_slide_text</text:p></draw:text-box>
      </draw:page>
    </office:presentation>
  </office:body>
</office:document-content>"#;

fn build_odp_with_hidden_slide() -> Vec<u8> {
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
  <manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.presentation"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;
    build_zip(&[
        ("META-INF/manifest.xml", manifest_xml),
        ("content.xml", ODP_HIDDEN_SLIDE_XML),
    ])
}

#[test]
fn odp_hidden_slide_excluded_when_exclude_hidden() {
    let (dir, path) = write_tempfile(build_odp_with_hidden_slide(), "odp");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("odp_hidden_slide_text", true, false, true).unwrap();
    let results = search_odp_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "exclude_hidden=true では非表示スライドのテキストはヒットしない"
    );
    drop(dir);
}

#[test]
fn odp_hidden_slide_included_by_default() {
    let (dir, path) = write_tempfile(build_odp_with_hidden_slide(), "odp");
    let criteria = SearchCriteria {
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("odp_hidden_slide_text", true, false, true).unwrap();
    let results = search_odp_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "exclude_hidden のデフォルト(false)では非表示スライドのテキストがヒットする"
    );
    drop(dir);
}
