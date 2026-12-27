//! docx / xlsx / pptx の統合テスト
//! zip クレートで最小 Office ファイルをメモリ上に構築し、
//! search_*_file を実際に呼び出してスキップ動作を検証する

use office_grep::criteria::SearchCriteria;
use office_grep::excel::xlsx::search_xlsx_file;
use office_grep::matcher::build_pattern;
use office_grep::powerpoint::pptx::search_pptx_file;
use office_grep::word::docx::search_docx_file;

use crate::common::{build_zip, write_tempfile};

fn make_criteria(skip_strikethrough: bool) -> SearchCriteria {
    SearchCriteria {
        target_excel: true,
        target_word: true,
        target_powerpoint: true,
        skip_strikethrough,
        search_timeout_secs: 10,
        ..Default::default()
    }
}

// ─── .docx 統合テスト ─────────────────────────────────────────────

const DOCX_DOCUMENT_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:r>
        <w:rPr><w:strike/></w:rPr>
        <w:t>struck_text</w:t>
      </w:r>
      <w:r>
        <w:t>visible_text</w:t>
      </w:r>
    </w:p>
  </w:body>
</w:document>"#;

fn build_docx() -> Vec<u8> {
    build_zip(&[("word/document.xml", DOCX_DOCUMENT_XML)])
}

#[test]
fn docx_skip_true_excludes_struck_paragraph() {
    let (dir, path) = write_tempfile(build_docx(), "docx");
    let criteria = make_criteria(true);
    let pattern = build_pattern("struck_text", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "skip_strikethrough=true → struck_text は除外される"
    );
    drop(dir);
}

#[test]
fn docx_skip_true_keeps_visible_paragraph() {
    let (dir, path) = write_tempfile(build_docx(), "docx");
    let criteria = make_criteria(true);
    let pattern = build_pattern("visible_text", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "skip_strikethrough=true → visible_text はヒットする"
    );
    drop(dir);
}

#[test]
fn docx_skip_false_keeps_struck_paragraph() {
    let (dir, path) = write_tempfile(build_docx(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("struck_text", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "skip_strikethrough=false → struck_text もヒットする"
    );
    drop(dir);
}

// ─── docProps/custom.xml・app.xml（3形式共通スキーマ）───────────

const CUSTOM_PROPS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"
            xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="文書番号">
    <vt:lpwstr>DOC-2026-001</vt:lpwstr>
  </property>
</Properties>"#;

const APP_PROPS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">
  <Company>OfficeGrep株式会社</Company>
  <Manager>山田太郎</Manager>
</Properties>"#;

fn build_docx_with_properties() -> Vec<u8> {
    build_zip(&[
        ("word/document.xml", DOCX_DOCUMENT_XML),
        ("docProps/custom.xml", CUSTOM_PROPS_XML),
        ("docProps/app.xml", APP_PROPS_XML),
    ])
}

#[test]
fn docx_custom_property_is_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_properties(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("DOC-2026-001", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].location, "文書番号");
    drop(dir);
}

#[test]
fn docx_app_company_is_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_properties(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("OfficeGrep株式会社", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].location, "会社名");
    drop(dir);
}

// ─── .docx 統合テスト（グラフ）─────────────────────────────────

const DOCX_DOCUMENT_RELS_CHART: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart"
    Target="charts/chart1.xml"/>
</Relationships>"#;

const CHART1_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"
              xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <c:chart>
    <c:title>
      <c:tx><c:rich><a:p><a:r><a:t>売上グラフ</a:t></a:r></a:p></c:rich></c:tx>
    </c:title>
  </c:chart>
</c:chartSpace>"#;

fn build_docx_with_chart() -> Vec<u8> {
    build_zip(&[
        ("word/document.xml", DOCX_DOCUMENT_XML),
        ("word/_rels/document.xml.rels", DOCX_DOCUMENT_RELS_CHART),
        ("word/charts/chart1.xml", CHART1_XML),
    ])
}

#[test]
fn docx_chart_text_is_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_chart(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("売上グラフ", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].location, "グラフ");
    drop(dir);
}

// ─── .docx 統合テスト（SmartArt）───────────────────────────────

const DOCX_DOCUMENT_RELS_DIAGRAM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramData"
    Target="diagrams/data1.xml"/>
  <Relationship Id="rId2"
    Type="http://schemas.microsoft.com/office/2007/relationships/diagramDrawing"
    Target="diagrams/drawing1.xml"/>
</Relationships>"#;

const DIAGRAM_DATA1_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<dgm:dataModel xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram"
               xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <dgm:ptLst>
    <dgm:pt><dgm:t><a:p><a:r><a:t>仕様A</a:t></a:r></a:p></dgm:t></dgm:pt>
  </dgm:ptLst>
</dgm:dataModel>"#;

/// data1.xml と同一テキストを含む重複データ（実際の Office 生成ファイルの構造どおり）
const DIAGRAM_DRAWING1_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<dsp:drawing xmlns:dsp="http://schemas.microsoft.com/office/drawing/2008/diagram"
             xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <a:p><a:r><a:t>仕様A</a:t></a:r></a:p>
</dsp:drawing>"#;

fn build_docx_with_smartart() -> Vec<u8> {
    build_zip(&[
        ("word/document.xml", DOCX_DOCUMENT_XML),
        ("word/_rels/document.xml.rels", DOCX_DOCUMENT_RELS_DIAGRAM),
        ("word/diagrams/data1.xml", DIAGRAM_DATA1_XML),
        ("word/diagrams/drawing1.xml", DIAGRAM_DRAWING1_XML),
    ])
}

#[test]
fn docx_smartart_text_is_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_smartart(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("仕様A", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "drawing1.xml は data1.xml と重複データのため対象外。2件ヒットしてはならない"
    );
    assert_eq!(results[0].location, "図表");
    drop(dir);
}

// ─── .docx 統合テスト（フィールドコード HYPERLINK/XE）───────────

const DOCX_DOCUMENT_XML_FIELD_CODES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:instrText xml:space="preserve"> HYPERLINK "https://example.com/page" </w:instrText></w:r></w:p>
    <w:p><w:r><w:instrText xml:space="preserve"> XE "検索用語" </w:instrText></w:r></w:p>
    <w:p><w:r><w:instrText xml:space="preserve"> PAGEREF _Toc1 \h </w:instrText></w:r></w:p>
    <w:p><w:r><w:instrText xml:space="preserve"> REF "_Toc1" </w:instrText></w:r></w:p>
  </w:body>
</w:document>"#;

fn build_docx_with_field_codes() -> Vec<u8> {
    build_zip(&[("word/document.xml", DOCX_DOCUMENT_XML_FIELD_CODES)])
}

#[test]
fn docx_hyperlink_field_code_is_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_field_codes(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("example.com", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].item_type,
        office_grep::result::ItemType::FieldCode
    );
    drop(dir);
}

#[test]
fn docx_xe_field_code_is_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_field_codes(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("検索用語", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].item_type,
        office_grep::result::ItemType::FieldCode
    );
    drop(dir);
}

#[test]
fn docx_pageref_field_code_is_not_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_field_codes(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("_Toc1", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert!(results.is_empty(), "PAGEREF はノイズとして除外されるべき");
    drop(dir);
}

#[test]
fn docx_quoted_ref_field_code_is_not_searchable() {
    // REF は引用符付き引数を持つため quote-parsing だけでは除外されない。
    // HYPERLINK/XE allowlist 自体が REF を弾いていることを独立に証明する。
    let (dir, path) = write_tempfile(build_docx_with_field_codes(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("_Toc1", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "REF は HYPERLINK/XE allowlist に含まれないため除外されるべき"
    );
    drop(dir);
}

// ─── .xlsx 統合テスト（共有文字列 rich-text 取り消し線）───────────

const WORKBOOK_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Sheet1" sheetId="1" r:id="rId1"/>
  </sheets>
</workbook>"#;

const WORKBOOK_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"
    Target="worksheets/sheet1.xml"/>
</Relationships>"#;

/// A1=sharedString[0]（取り消し線）、B1=sharedString[1]（表示）
const SHEET_XML_SS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="s"><v>0</v></c>
      <c r="B1" t="s"><v>1</v></c>
    </row>
  </sheetData>
</worksheet>"#;

/// index 0: <r><rPr><strike/></rPr><t>struck_ss</t></r>
/// index 1: <t>visible_ss</t>
const SHARED_STRINGS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <si>
    <r>
      <rPr><strike/></rPr>
      <t>struck_ss</t>
    </r>
  </si>
  <si>
    <t>visible_ss</t>
  </si>
</sst>"#;

fn build_xlsx_ss() -> Vec<u8> {
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_XML),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_XML_SS),
        ("xl/sharedStrings.xml", SHARED_STRINGS_XML),
    ])
}

#[test]
fn xlsx_ss_skip_true_excludes_struck_cell() {
    let (dir, path) = write_tempfile(build_xlsx_ss(), "xlsx");
    let criteria = make_criteria(true);
    let pattern = build_pattern("struck_ss", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(results.is_empty(), "共有文字列の取り消し線セルは除外される");
    drop(dir);
}

#[test]
fn xlsx_ss_skip_true_keeps_visible_cell() {
    let (dir, path) = write_tempfile(build_xlsx_ss(), "xlsx");
    let criteria = make_criteria(true);
    let pattern = build_pattern("visible_ss", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "通常の共有文字列セルはヒットする");
    drop(dir);
}

#[test]
fn xlsx_ss_skip_false_keeps_struck_cell() {
    let (dir, path) = write_tempfile(build_xlsx_ss(), "xlsx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("struck_ss", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "skip=false なら取り消し線セルもヒットする"
    );
    drop(dir);
}

// ─── .xlsx 統合テスト（ふりがな <rPh> の除外）────────────────────
//
// ふりがなを本文と連結すると `full_value` / `highlighted` 経由で表示テキストが壊れ、
// 基底文字列と読みをまたぐ誤マッチも起きる。sharedStrings / inlineStr の
// 両経路で読みが検索対象外になることを、ユーザーから見える単位で固定する。
// 単体テスト: `parse_shared_strings_skips_phonetic` 他（src/excel/xlsx_xml.rs）

/// A1: 共有文字列参照（経費精算）、B1: inlineStr（合計金額）。いずれもふりがな付き
const SHEET_XML_PHONETIC: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="s"><v>0</v></c>
      <c r="B1" t="inlineStr"><is><t>合計金額</t><rPh sb="0" eb="4"><t>ゴウケイキンガク</t></rPh><phoneticPr fontId="1"/></is></c>
    </row>
  </sheetData>
</worksheet>"#;

/// index 0: 本文「経費精算」＋語ごとに分かれた2つの `<rPh>`（実 Excel の出力形式）
const SHARED_STRINGS_PHONETIC_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <si>
    <t>経費精算</t>
    <rPh sb="0" eb="2"><t>ケイヒ</t></rPh>
    <rPh sb="2" eb="4"><t>セイサン</t></rPh>
    <phoneticPr fontId="1"/>
  </si>
</sst>"#;

fn build_xlsx_phonetic() -> Vec<u8> {
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_XML),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_XML_PHONETIC),
        ("xl/sharedStrings.xml", SHARED_STRINGS_PHONETIC_XML),
    ])
}

/// フィクスチャを1回検索して結果を返す
fn phonetic_search(pattern: &str) -> Vec<office_grep::result::MatchResult> {
    let (dir, path) = write_tempfile(build_xlsx_phonetic(), "xlsx");
    let criteria = make_criteria(false);
    let pat = build_pattern(pattern, true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pat).unwrap();
    drop(dir);
    results
}

/// ヒット件数だけを見る版（0件を期待する否定側テスト用）
fn phonetic_hits(pattern: &str) -> usize {
    phonetic_search(pattern).len()
}

#[test]
fn xlsx_ss_phonetic_reading_is_not_searchable() {
    assert_eq!(
        phonetic_hits("ケイヒ"),
        0,
        "共有文字列のふりがながヒットしている"
    );
}

/// 本文末尾とふりがな先頭をまたぐ語（"…精算" + "ケイヒ…" → "算ケ"）が
/// ヒットしないこと。連結時にしか成立しない誤マッチなので、
/// ふりがな除外が壊れると単独で検知できる。
#[test]
fn xlsx_ss_phonetic_boundary_is_not_matched() {
    assert_eq!(
        phonetic_hits("算ケ"),
        0,
        "本文とふりがなをまたぐ誤マッチが起きている"
    );
}

/// 本文はヒットし、**表示テキストにふりがなが混入しない**こと。
///
/// 件数だけを見るテストでは「ふりがなを除外できている」と
/// 「そもそもカタカナがマッチしない」を区別できないため、
/// `full_value`（CSV・UI に出る値）を直接固定する。
#[test]
fn xlsx_ss_phonetic_base_text_still_matches() {
    let results = phonetic_search("経費精算");
    assert_eq!(results.len(), 1, "本文がヒットしない");
    assert_eq!(
        results[0].full_value, "経費精算",
        "表示テキストにふりがなが混入している"
    );
}

#[test]
fn xlsx_inline_phonetic_reading_is_not_searchable() {
    assert_eq!(
        phonetic_hits("ゴウケイ"),
        0,
        "inlineStr のふりがながヒットしている"
    );
}

/// `xlsx_ss_phonetic_boundary_is_not_matched` の inlineStr 版（"…金額" + "ゴウケイ…"）
#[test]
fn xlsx_inline_phonetic_boundary_is_not_matched() {
    assert_eq!(
        phonetic_hits("額ゴ"),
        0,
        "本文とふりがなをまたぐ誤マッチが起きている"
    );
}

/// `xlsx_ss_phonetic_base_text_still_matches` の inlineStr 版
#[test]
fn xlsx_inline_phonetic_base_text_still_matches() {
    let results = phonetic_search("合計金額");
    assert_eq!(results.len(), 1, "本文がヒットしない");
    assert_eq!(
        results[0].full_value, "合計金額",
        "表示テキストにふりがなが混入している"
    );
}

// ─── .xlsx 統合テスト（docProps/custom.xml・app.xml）───────────

const EMPTY_SHEET_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData/>
</worksheet>"#;

fn build_xlsx_with_properties() -> Vec<u8> {
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_XML),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", EMPTY_SHEET_XML),
        ("docProps/custom.xml", CUSTOM_PROPS_XML),
        ("docProps/app.xml", APP_PROPS_XML),
    ])
}

#[test]
fn xlsx_custom_property_is_searchable() {
    let (dir, path) = write_tempfile(build_xlsx_with_properties(), "xlsx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("DOC-2026-001", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].location, "文書番号");
    drop(dir);
}

#[test]
fn xlsx_app_manager_is_searchable() {
    let (dir, path) = write_tempfile(build_xlsx_with_properties(), "xlsx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("山田太郎", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].location, "管理者");
    drop(dir);
}

// ─── .xlsx 統合テスト（セルスタイル取り消し線 Phase B）───────────

/// font 0: <strike/>、font 1: 通常
/// xf 0: fontId=0 applyFont=1 → 取り消し線、xf 1: fontId=1 applyFont=1 → 通常
const STYLES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="2">
    <font><strike/><name val="Calibri"/></font>
    <font><name val="Calibri"/></font>
  </fonts>
  <cellXfs count="2">
    <xf fontId="0" applyFont="1"/>
    <xf fontId="1" applyFont="1"/>
  </cellXfs>
</styleSheet>"#;

/// A1: inlineStr s=0（取り消し線スタイル）、B1: inlineStr s=1（通常スタイル）
const SHEET_XML_STYLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr" s="0"><is><t>struck_style</t></is></c>
      <c r="B1" t="inlineStr" s="1"><is><t>visible_style</t></is></c>
    </row>
  </sheetData>
</worksheet>"#;

fn build_xlsx_style() -> Vec<u8> {
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_XML),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_XML_STYLE),
        ("xl/styles.xml", STYLES_XML),
    ])
}

#[test]
fn xlsx_style_skip_true_excludes_struck_cell() {
    let (dir, path) = write_tempfile(build_xlsx_style(), "xlsx");
    let criteria = make_criteria(true);
    let pattern = build_pattern("struck_style", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(results.is_empty(), "セルスタイル取り消し線セルは除外される");
    drop(dir);
}

#[test]
fn xlsx_style_skip_true_keeps_visible_cell() {
    let (dir, path) = write_tempfile(build_xlsx_style(), "xlsx");
    let criteria = make_criteria(true);
    let pattern = build_pattern("visible_style", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "通常セルスタイルのセルはヒットする");
    drop(dir);
}

/// 書式付き inlineStr（複数 run）。
/// A1: run をまたぐ語、A2: 取り消し線 run + 通常 run
const SHEET_XML_INLINE_RUNS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><r><t>run_</t></r><r><rPr><b/></rPr><t>joined</t></r></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><r><rPr><strike/></rPr><t>struck_run</t></r><r><t>kept_run</t></r></is></c>
    </row>
  </sheetData>
</worksheet>"#;

fn build_xlsx_inline_runs() -> Vec<u8> {
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_XML),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_XML_INLINE_RUNS),
    ])
}

/// run をまたぐ語が検索にヒットする（run 分割のままだと非ヒット）
#[test]
fn xlsx_inline_string_keyword_spanning_runs_matches() {
    let (dir, path) = write_tempfile(build_xlsx_inline_runs(), "xlsx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("run_joined", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "run をまたぐ語がヒットしない: {results:?}"
    );
    drop(dir);
}

/// run 単位の取り消し線は skip_strikethrough=true で除外される
/// （セルスタイル由来の除外とは別機構）
#[test]
fn xlsx_inline_string_run_level_strike_excluded() {
    let (dir, path) = write_tempfile(build_xlsx_inline_runs(), "xlsx");
    let criteria = make_criteria(true);
    let pattern = build_pattern("struck_run", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(results.is_empty(), "取り消し線 run が除外されていない");
    drop(dir);
}

/// 同じセル内の通常 run は残る（除外の取りすぎ防止）
#[test]
fn xlsx_inline_string_normal_run_kept_alongside_struck_run() {
    let (dir, path) = write_tempfile(build_xlsx_inline_runs(), "xlsx");
    let criteria = make_criteria(true);
    let pattern = build_pattern("kept_run", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "同一セルの通常 run まで除外されている");
    drop(dir);
}

// ─── xlsx 数式検索統合テスト ──────────────────────────────

fn build_xlsx_with_formula(sheet_xml: &str) -> Vec<u8> {
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_XML),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", sheet_xml),
    ])
}

#[test]
fn formula_search_off_does_not_match_formula() {
    let sheet_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="str"><f>VLOOKUP("TARGET",Sheet2!A:B,2,0)</f><v>TARGET</v></c>
    </row>
  </sheetData>
</worksheet>"#;
    let data = build_xlsx_with_formula(sheet_xml);
    let (_dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        target_excel: true,
        include_formulas: false,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("VLOOKUP", false, false, false).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "VLOOKUP はセル値 TARGET にマッチしないので結果ゼロ件のはず"
    );
    assert!(
        results
            .iter()
            .all(|r| r.item_type != office_grep::result::ItemType::Formula),
        "include_formulas=false のとき Formula 種別の結果が出ないこと"
    );
}

#[test]
fn formula_search_on_matches_formula_text() {
    let sheet_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="str"><f>VLOOKUP("TARGET",Sheet2!A:B,2,0)</f><v>見つかった値</v></c>
    </row>
  </sheetData>
</worksheet>"#;
    let data = build_xlsx_with_formula(sheet_xml);
    let (_dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        target_excel: true,
        include_formulas: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("VLOOKUP", false, false, false).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    let formula_hits: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == office_grep::result::ItemType::Formula)
        .collect();
    assert_eq!(formula_hits.len(), 1);
    assert_eq!(formula_hits[0].location, "A1");
    assert!(formula_hits[0].full_value.contains("VLOOKUP"));
}

#[test]
fn conditional_format_search_on_matches_formula() {
    let sheet_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1"><v>150</v></c></row>
  </sheetData>
  <conditionalFormatting sqref="A1:A10">
    <cfRule type="expression" priority="1">
      <formula>A1&gt;THRESHOLD</formula>
    </cfRule>
  </conditionalFormatting>
</worksheet>"#;
    let data = build_xlsx_with_formula(sheet_xml);
    let (_dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        target_excel: true,
        include_formulas: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("THRESHOLD", false, false, false).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    let cf_hits: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == office_grep::result::ItemType::ConditionalFormat)
        .collect();
    assert_eq!(cf_hits.len(), 1);
    assert_eq!(cf_hits[0].location, "A1:A10");
    assert!(cf_hits[0].full_value.contains("THRESHOLD"));
}

// ─── xlsx 名前付き範囲・入力規則 統合テスト ──────────────────

// localSheetId="1" は2番目のシート（Data）を指す。1シートのみの fixture だと
// 「localSheetId を無視して常に sheets[0] を返す」バグでも "Sheet1" が返って
// 誤ってテストを通過してしまうため、2シート構成にして解決先を区別できるようにする。
const WORKBOOK_XML_WITH_DEFINED_NAME: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Sheet1" sheetId="1" r:id="rId1"/>
    <sheet name="Data" sheetId="2" r:id="rId2"/>
  </sheets>
  <definedNames>
    <definedName name="TaxRate" localSheetId="1">Data!$B$2</definedName>
  </definedNames>
</workbook>"#;

const WORKBOOK_RELS_WITH_DEFINED_NAME: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"
    Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"
    Target="worksheets/sheet2.xml"/>
</Relationships>"#;

fn build_xlsx_with_defined_name(sheet_xml: &str) -> Vec<u8> {
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_XML_WITH_DEFINED_NAME),
        (
            "xl/_rels/workbook.xml.rels",
            WORKBOOK_RELS_WITH_DEFINED_NAME,
        ),
        ("xl/worksheets/sheet1.xml", sheet_xml),
        ("xl/worksheets/sheet2.xml", EMPTY_SHEET_XML),
    ])
}

#[test]
fn defined_name_search_off_does_not_match_name() {
    let data = build_xlsx_with_defined_name(EMPTY_SHEET_XML);
    let (_dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        target_excel: true,
        include_formulas: false,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("TaxRate", false, false, false).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "include_formulas=false のとき名前付き範囲はヒットしない"
    );
}

#[test]
fn defined_name_search_on_matches_name() {
    let data = build_xlsx_with_defined_name(EMPTY_SHEET_XML);
    let (_dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        target_excel: true,
        include_formulas: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("TaxRate", false, false, false).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    let hits: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == office_grep::result::ItemType::NamedRange)
        .collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].location, "Data!$B$2");
    assert_eq!(hits[0].sheet_or_section, "Data");
    assert_eq!(hits[0].full_value, "TaxRate");
}

#[test]
fn data_validation_search_on_matches_formula() {
    let sheet_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1"><v>1</v></c></row>
  </sheetData>
  <dataValidations count="1">
    <dataValidation type="list" sqref="A1:A10">
      <formula1>"Yes,No,Maybe"</formula1>
    </dataValidation>
  </dataValidations>
</worksheet>"#;
    let data = build_xlsx_with_formula(sheet_xml);
    let (_dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        target_excel: true,
        include_formulas: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("Maybe", false, false, false).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    let hits: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == office_grep::result::ItemType::DataValidation)
        .collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].location, "A1:A10");
    assert!(hits[0].full_value.contains("Yes,No,Maybe"));
}

// ─── .pptx 統合テスト ─────────────────────────────────────────────

const SLIDE1_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:txBody>
          <a:p>
            <a:r>
              <a:rPr strike="sngStrike"/>
              <a:t>struck_slide</a:t>
            </a:r>
            <a:r>
              <a:rPr/>
              <a:t>visible_slide</a:t>
            </a:r>
          </a:p>
        </p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sld>"#;

fn build_pptx() -> Vec<u8> {
    build_zip(&[("ppt/slides/slide1.xml", SLIDE1_XML)])
}

#[test]
fn pptx_skip_true_excludes_struck_text() {
    let (dir, path) = write_tempfile(build_pptx(), "pptx");
    let criteria = make_criteria(true);
    let pattern = build_pattern("struck_slide", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "skip_strikethrough=true → struck_slide は除外される"
    );
    drop(dir);
}

#[test]
fn pptx_skip_true_keeps_visible_text() {
    let (dir, path) = write_tempfile(build_pptx(), "pptx");
    let criteria = make_criteria(true);
    let pattern = build_pattern("visible_slide", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "skip_strikethrough=true → visible_slide はヒットする"
    );
    drop(dir);
}

#[test]
fn pptx_skip_false_keeps_struck_text() {
    let (dir, path) = write_tempfile(build_pptx(), "pptx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("struck_slide", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "skip_strikethrough=false → struck_slide もヒットする"
    );
    drop(dir);
}

// ─── .pptx 統合テスト（docProps/custom.xml・app.xml）───────────

fn build_pptx_with_properties() -> Vec<u8> {
    build_zip(&[
        ("ppt/slides/slide1.xml", SLIDE1_XML),
        ("docProps/custom.xml", CUSTOM_PROPS_XML),
        ("docProps/app.xml", APP_PROPS_XML),
    ])
}

#[test]
fn pptx_custom_property_is_searchable() {
    let (dir, path) = write_tempfile(build_pptx_with_properties(), "pptx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("DOC-2026-001", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].location, "文書番号");
    drop(dir);
}

#[test]
fn pptx_app_company_is_searchable() {
    let (dir, path) = write_tempfile(build_pptx_with_properties(), "pptx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("OfficeGrep株式会社", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].location, "会社名");
    drop(dir);
}

// ─── .pptx 統合テスト（SmartArt）───────────────────────────────

const SLIDE1_RELS_DIAGRAM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramData"
    Target="../diagrams/data1.xml"/>
  <Relationship Id="rId2"
    Type="http://schemas.microsoft.com/office/2007/relationships/diagramDrawing"
    Target="../diagrams/drawing1.xml"/>
</Relationships>"#;

fn build_pptx_with_smartart() -> Vec<u8> {
    build_zip(&[
        ("ppt/slides/slide1.xml", SLIDE1_XML),
        ("ppt/slides/_rels/slide1.xml.rels", SLIDE1_RELS_DIAGRAM),
        ("ppt/diagrams/data1.xml", DIAGRAM_DATA1_XML),
        ("ppt/diagrams/drawing1.xml", DIAGRAM_DRAWING1_XML),
    ])
}

#[test]
fn pptx_smartart_text_is_searchable() {
    let (dir, path) = write_tempfile(build_pptx_with_smartart(), "pptx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("仕様A", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "drawing1.xml は data1.xml と重複データのため対象外。2件ヒットしてはならない"
    );
    assert_eq!(results[0].location, "図表");
    drop(dir);
}

// ─── .pptx 統合テスト（グラフ、既存機能の恒久回帰テスト）───────────
// Task 10 でチャートrelsループを SmartArt 対応に拡張した際、
// pptx のグラフ機能を検証する統合テストが1件も存在しなかったため追加する。

const SLIDE1_RELS_CHART: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart"
    Target="../charts/chart1.xml"/>
</Relationships>"#;

fn build_pptx_with_chart() -> Vec<u8> {
    build_zip(&[
        ("ppt/slides/slide1.xml", SLIDE1_XML),
        ("ppt/slides/_rels/slide1.xml.rels", SLIDE1_RELS_CHART),
        ("ppt/charts/chart1.xml", CHART1_XML),
    ])
}

#[test]
fn pptx_chart_text_is_searchable() {
    let (dir, path) = write_tempfile(build_pptx_with_chart(), "pptx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("売上グラフ", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].location, "グラフ");
    drop(dir);
}

// ─── .pptx 統合テスト（コメント、レガシー+モダン2形式）───────────

const SLIDE1_RELS_COMMENT_LEGACY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments"
    Target="../comments/comment1.xml"/>
</Relationships>"#;

const COMMENT1_XML_LEGACY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:cmLst xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cm authorId="0" dt="2026-08-02T00:00:00.000">
    <p:pos x="100" y="200"/>
    <p:text>レガシーコメント本文</p:text>
  </p:cm>
</p:cmLst>"#;

fn build_pptx_with_legacy_comment() -> Vec<u8> {
    build_zip(&[
        ("ppt/slides/slide1.xml", SLIDE1_XML),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            SLIDE1_RELS_COMMENT_LEGACY,
        ),
        ("ppt/comments/comment1.xml", COMMENT1_XML_LEGACY),
    ])
}

#[test]
fn pptx_legacy_comment_text_is_searchable() {
    let (dir, path) = write_tempfile(build_pptx_with_legacy_comment(), "pptx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("レガシーコメント本文", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].item_type, office_grep::result::ItemType::Comment);
    drop(dir);
}

const SLIDE1_RELS_COMMENT_MODERN: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.microsoft.com/office/2018/10/relationships/comments"
    Target="../commentThreads/commentThread1.xml"/>
</Relationships>"#;

const COMMENT_THREAD1_XML_MODERN: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p188:cmLst xmlns:p188="http://schemas.microsoft.com/office/powerpoint/2018/8/main"
            xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p188:cm id="1" authorId="0" created="2026-08-02T00:00:00.000Z">
    <p188:txBody>
      <a:p><a:r><a:t>モダンコメント本文</a:t></a:r></a:p>
    </p188:txBody>
  </p188:cm>
</p188:cmLst>"#;

fn build_pptx_with_modern_comment() -> Vec<u8> {
    build_zip(&[
        ("ppt/slides/slide1.xml", SLIDE1_XML),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            SLIDE1_RELS_COMMENT_MODERN,
        ),
        (
            "ppt/commentThreads/commentThread1.xml",
            COMMENT_THREAD1_XML_MODERN,
        ),
    ])
}

#[test]
fn pptx_modern_comment_text_is_searchable() {
    let (dir, path) = write_tempfile(build_pptx_with_modern_comment(), "pptx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("モダンコメント本文", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].item_type, office_grep::result::ItemType::Comment);
    drop(dir);
}

// ─── docx 配線退化検知テスト ──────────────────────────────────
// RunFilter 配線がリファクタで壊れても検知できるよう、
// search_docx_file() 経由の統合テストを追加する
// （extract_textboxes/extract_table_cells 自体の単体テストはあるが、
//   search_docx_file からの配線を検証するテストが無かった）。

const DOCX_DOCUMENT_XML_WITH_TEXTBOX: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
            xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
  <w:body>
    <wps:txbx>
      <w:p><w:r><w:t>テキストボックス内容</w:t></w:r></w:p>
    </wps:txbx>
  </w:body>
</w:document>"#;

fn build_docx_with_textbox() -> Vec<u8> {
    build_zip(&[("word/document.xml", DOCX_DOCUMENT_XML_WITH_TEXTBOX)])
}

#[test]
fn docx_textbox_is_searchable_via_search_docx_file() {
    // 注: extract_paragraphs は <wps:txbx> 内の <w:p> もネスト無視で拾うため、
    // 同一テキストが Paragraph としても重複ヒットする（既存の仕様）。
    // ここでは TextBox 種別としての配線を検証する。
    let (dir, path) = write_tempfile(build_docx_with_textbox(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("テキストボックス内容", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    let textbox_hits: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == office_grep::result::ItemType::TextBox)
        .collect();
    assert_eq!(textbox_hits.len(), 1);
    drop(dir);
}

const DOCX_HEADER1_XML_WITH_TABLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:tbl>
    <w:tr>
      <w:tc><w:p><w:r><w:t>ヘッダー表セル内容</w:t></w:r></w:p></w:tc>
    </w:tr>
  </w:tbl>
</w:hdr>"#;

fn build_docx_with_header_table() -> Vec<u8> {
    build_zip(&[
        ("word/document.xml", DOCX_DOCUMENT_XML),
        ("word/header1.xml", DOCX_HEADER1_XML_WITH_TABLE),
    ])
}

#[test]
fn docx_header_table_cell_is_searchable_via_search_docx_file() {
    // 本文/H&F の表セル二重ヒットバグ修正の回帰テスト:
    // extract_paragraphs はテーブル内 <w:p> を除外するため、
    // 表セルとして 1 件のみヒットし、HeaderFooter として重複ヒットしない。
    let (dir, path) = write_tempfile(build_docx_with_header_table(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("ヘッダー表セル内容", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "テーブル内容は TableCell としてのみヒットし、HeaderFooter と重複しない: {:?}",
        results
    );
    assert_eq!(
        results[0].item_type,
        office_grep::result::ItemType::TableCell
    );
    assert_eq!(results[0].sheet_or_section, "ヘッダー");
    assert_eq!(results[0].location, "表1[行1列1]");
    drop(dir);
}

const DOCX_FOOTNOTES_XML_WITH_TABLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:footnote w:id="1">
    <w:tbl>
      <w:tr>
        <w:tc><w:p><w:r><w:t>脚注表セル内容</w:t></w:r></w:p></w:tc>
      </w:tr>
    </w:tbl>
  </w:footnote>
</w:footnotes>"#;

fn build_docx_with_footnote_table() -> Vec<u8> {
    build_zip(&[
        ("word/document.xml", DOCX_DOCUMENT_XML),
        ("word/footnotes.xml", DOCX_FOOTNOTES_XML_WITH_TABLE),
    ])
}

#[test]
fn docx_footnote_table_cell_is_searchable_via_search_docx_file() {
    // 配線退化検知テスト: word/footnotes.xml の extract_table_cells 配線が
    // 削除されても検知できるようにする（H&F と同型のテスト）
    let (dir, path) = write_tempfile(build_docx_with_footnote_table(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("脚注表セル内容", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "{:?}", results);
    assert_eq!(
        results[0].item_type,
        office_grep::result::ItemType::TableCell
    );
    assert_eq!(results[0].sheet_or_section, "脚注");
    assert_eq!(results[0].location, "表1[行1列1]");
    drop(dir);
}

// ─── .xlsx 統合テスト（テーブル名/スライサー名/代替テキスト）───────

const SHEET1_RELS_TABLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/table"
    Target="../tables/table1.xml"/>
</Relationships>"#;

const TABLE1_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
       id="1" name="売上テーブル" displayName="SalesTable" ref="A1:B2">
  <autoFilter ref="A1:B2"/>
  <tableColumns count="1"><tableColumn id="1" name="日付"/></tableColumns>
</table>"#;

fn build_xlsx_with_table() -> Vec<u8> {
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_XML),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", EMPTY_SHEET_XML),
        ("xl/worksheets/_rels/sheet1.xml.rels", SHEET1_RELS_TABLE),
        ("xl/tables/table1.xml", TABLE1_XML),
    ])
}

#[test]
fn xlsx_table_name_is_searchable() {
    let (dir, path) = write_tempfile(build_xlsx_with_table(), "xlsx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("売上テーブル", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].item_type,
        office_grep::result::ItemType::TableName
    );
    assert_eq!(results[0].sheet_or_section, "Sheet1");
    drop(dir);
}

const SHEET1_RELS_SLICER: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.microsoft.com/office/2007/relationships/slicer"
    Target="../slicers/slicer1.xml"/>
</Relationships>"#;

const SLICER1_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<slicers xmlns="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main">
  <slicer name="地域スライサー"/>
</slicers>"#;

fn build_xlsx_with_slicer() -> Vec<u8> {
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_XML),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", EMPTY_SHEET_XML),
        ("xl/worksheets/_rels/sheet1.xml.rels", SHEET1_RELS_SLICER),
        ("xl/slicers/slicer1.xml", SLICER1_XML),
    ])
}

#[test]
fn xlsx_slicer_name_is_searchable() {
    let (dir, path) = write_tempfile(build_xlsx_with_slicer(), "xlsx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("地域スライサー", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].item_type, office_grep::result::ItemType::Slicer);
    drop(dir);
}

const SHEET1_RELS_DRAWING_ALTTEXT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing"
    Target="../drawings/drawing1.xml"/>
</Relationships>"#;

const DRAWING1_XML_ALTTEXT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing">
  <xdr:twoCellAnchor>
    <xdr:pic>
      <xdr:nvPicPr>
        <xdr:cNvPr id="2" name="Picture 1" descr="グラフの代替テキスト説明"/>
      </xdr:nvPicPr>
    </xdr:pic>
  </xdr:twoCellAnchor>
</xdr:wsDr>"#;

fn build_xlsx_with_alt_text() -> Vec<u8> {
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_XML),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", EMPTY_SHEET_XML),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            SHEET1_RELS_DRAWING_ALTTEXT,
        ),
        ("xl/drawings/drawing1.xml", DRAWING1_XML_ALTTEXT),
    ])
}

#[test]
fn xlsx_alt_text_is_searchable() {
    let (dir, path) = write_tempfile(build_xlsx_with_alt_text(), "xlsx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("グラフの代替テキスト説明", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "{:?}", results);
    assert_eq!(results[0].item_type, office_grep::result::ItemType::AltText);
    drop(dir);
}

// ─── .docx 統合テスト（代替テキスト）─────────────────────────

// 実docxの図形は外側 wp:docPr（この行が代替テキストを持つ）に加え、
// 内側の pic:cNvPr にも同じ descr を持つことがある（LibreOffice/一部Wordバージョン）。
// docx.rs の配線が docPr のみを対象にしていることを検証するため、
// 意図的に両タグへ同一 descr を持たせている（配線が誤って cNvPr も拾うと
// results.len() が 2 になり検知できる）。
const DOCX_DOCUMENT_XML_WITH_ALTTEXT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
            xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
            xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
            xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
  <w:body>
    <w:p><w:r><w:drawing>
      <wp:inline>
        <wp:docPr id="1" name="図1" descr="ドキュメント内画像の代替テキスト"/>
        <a:graphic>
          <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
            <pic:pic>
              <pic:nvPicPr>
                <pic:cNvPr id="1" name="図1" descr="ドキュメント内画像の代替テキスト"/>
              </pic:nvPicPr>
            </pic:pic>
          </a:graphicData>
        </a:graphic>
      </wp:inline>
    </w:drawing></w:r></w:p>
  </w:body>
</w:document>"#;

fn build_docx_with_alt_text() -> Vec<u8> {
    build_zip(&[("word/document.xml", DOCX_DOCUMENT_XML_WITH_ALTTEXT)])
}

#[test]
fn docx_alt_text_is_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_alt_text(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("ドキュメント内画像の代替テキスト", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "{:?}", results);
    assert_eq!(results[0].item_type, office_grep::result::ItemType::AltText);
    drop(dir);
}

// ─── .pptx 統合テスト（代替テキスト・セクション名）─────────────

const PPTX_SLIDE1_XML_WITH_ALTTEXT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:pic>
        <p:nvPicPr>
          <p:cNvPr id="2" name="図2" descr="スライド画像の代替テキスト"/>
        </p:nvPicPr>
      </p:pic>
    </p:spTree>
  </p:cSld>
</p:sld>"#;

fn build_pptx_with_alt_text() -> Vec<u8> {
    build_zip(&[("ppt/slides/slide1.xml", PPTX_SLIDE1_XML_WITH_ALTTEXT)])
}

#[test]
fn pptx_alt_text_is_searchable() {
    let (dir, path) = write_tempfile(build_pptx_with_alt_text(), "pptx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("スライド画像の代替テキスト", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "{:?}", results);
    assert_eq!(results[0].item_type, office_grep::result::ItemType::AltText);
    drop(dir);
}

// 実PowerPointファイルはセクションを p:extLst > p:ext > p14:sectionLst > p14:section
// に格納する（p:sectionLst/p:section 直下ではない）。collect_attr_values は
// local_name() のみでタグ判定するため名前空間プレフィックス非依存で動作することを、
// 実ファイルに近い構造のフィクスチャで示す。
const PPTX_PRESENTATION_XML_WITH_SECTION: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:extLst>
    <p:ext uri="{521415D9-A6A1-4C46-9871-6BE4C25B4C46}">
      <p14:sectionLst xmlns:p14="http://schemas.microsoft.com/office/powerpoint/2010/main">
        <p14:section name="導入セクション">
          <p14:sldIdLst/>
        </p14:section>
      </p14:sectionLst>
    </p:ext>
  </p:extLst>
</p:presentation>"#;

fn build_pptx_with_section() -> Vec<u8> {
    build_zip(&[("ppt/presentation.xml", PPTX_PRESENTATION_XML_WITH_SECTION)])
}

#[test]
fn pptx_section_name_is_searchable() {
    let (dir, path) = write_tempfile(build_pptx_with_section(), "pptx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("導入セクション", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "{:?}", results);
    assert_eq!(
        results[0].item_type,
        office_grep::result::ItemType::SectionName
    );
    drop(dir);
}

// ─── .docx 統合テスト（glossary / 文書パーツ）───────────────

const DOCX_GLOSSARY_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:glossaryDocument xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docParts>
    <w:docPart>
      <w:p><w:r><w:t>定型句サンプル</w:t></w:r></w:p>
    </w:docPart>
  </w:docParts>
</w:glossaryDocument>"#;

fn build_docx_with_glossary() -> Vec<u8> {
    build_zip(&[
        ("word/document.xml", DOCX_DOCUMENT_XML),
        ("word/glossary/document.xml", DOCX_GLOSSARY_XML),
    ])
}

#[test]
fn docx_glossary_paragraph_is_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_glossary(), "docx");
    let criteria = make_criteria(false);
    let pattern = build_pattern("定型句サンプル", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "{:?}", results);
    assert_eq!(
        results[0].item_type,
        office_grep::result::ItemType::BuildingBlock
    );
    assert_eq!(results[0].sheet_or_section, "文書パーツ");
    assert_eq!(results[0].location, "段落1");
    drop(dir);
}

// ─── 複数の run に分かれた語（図形・グラフ・SmartArt・モダンコメント）───

/// 語 `splitword` を 2 つの run に分けた段落
const SPLIT_PARAGRAPH: &str = "<a:p><a:r><a:t>split</a:t></a:r><a:r><a:t>word</a:t></a:r></a:p>";

const DML_NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;

fn split_part(root: &str, ns: &str, wrapper: &str) -> String {
    format!(r#"<{root} {ns} {DML_NS}><{wrapper}>{SPLIT_PARAGRAPH}</{wrapper}></{root}>"#)
}

fn split_drawing() -> String {
    split_part(
        "xdr:wsDr",
        r#"xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing""#,
        "xdr:sp",
    )
}

fn split_chart() -> String {
    split_part(
        "c:chartSpace",
        r#"xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart""#,
        "c:rich",
    )
}

fn split_diagram() -> String {
    split_part(
        "dgm:dataModel",
        r#"xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram""#,
        "dgm:t",
    )
}

fn split_comment() -> String {
    split_part(
        "p188:cmLst",
        r#"xmlns:p188="http://schemas.microsoft.com/office/powerpoint/2018/8/main""#,
        "p188:txBody",
    )
}

fn one_rel(kind: &str, target: &str) -> String {
    format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/{kind}" Target="{target}"/></Relationships>"#
    )
}

/// `splitword` を検索し、ヒットがその 1 件だけであることを確かめる
#[track_caller]
fn assert_split_word_hit(ext: &str, parts: &[(&str, &str)], location: &str) {
    let (_dir, path) = write_tempfile(build_zip(parts), ext);
    let criteria = make_criteria(false);
    let pattern = build_pattern("splitword", false, false, false).unwrap();
    let results = match ext {
        "xlsx" => search_xlsx_file(&path, &criteria, &pattern),
        "docx" => search_docx_file(&path, &criteria, &pattern),
        _ => search_pptx_file(&path, &criteria, &pattern),
    }
    .unwrap();
    let hits: Vec<_> = results
        .iter()
        .map(|r| (r.location.as_str(), r.full_value.as_str()))
        .collect();
    assert_eq!(hits, vec![(location, "splitword")], "{ext}");
}

#[test]
fn xlsx_drawing_and_chart_words_split_into_runs_are_found() {
    const SML: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let workbook = format!(
        r#"<workbook xmlns="{SML}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let workbook_rels = one_rel("worksheet", "worksheets/sheet1.xml");
    let sheet = format!(r#"<worksheet xmlns="{SML}"><sheetData/></worksheet>"#);
    let sheet_rels = one_rel("drawing", "../drawings/drawing1.xml");
    let base = [
        ("xl/workbook.xml", workbook.as_str()),
        ("xl/_rels/workbook.xml.rels", &workbook_rels),
        ("xl/worksheets/sheet1.xml", &sheet),
        ("xl/worksheets/_rels/sheet1.xml.rels", &sheet_rels),
    ];

    let drawing = split_drawing();
    let mut parts = base.to_vec();
    parts.push(("xl/drawings/drawing1.xml", &drawing));
    assert_split_word_hit("xlsx", &parts, "図形");

    let empty_drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"/>"#;
    let drawing_rels = one_rel("chart", "../charts/chart1.xml");
    let chart = split_chart();
    let mut parts = base.to_vec();
    parts.push(("xl/drawings/drawing1.xml", empty_drawing));
    parts.push(("xl/drawings/_rels/drawing1.xml.rels", &drawing_rels));
    parts.push(("xl/charts/chart1.xml", &chart));
    assert_split_word_hit("xlsx", &parts, "グラフ");
}

#[test]
fn docx_chart_and_smartart_words_split_into_runs_are_found() {
    let document = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body/></w:document>"#;
    for (kind, target, part, xml, location) in [
        (
            "chart",
            "charts/chart1.xml",
            "word/charts/chart1.xml",
            split_chart(),
            "グラフ",
        ),
        (
            "diagramData",
            "diagrams/data1.xml",
            "word/diagrams/data1.xml",
            split_diagram(),
            "図表",
        ),
    ] {
        let rels = one_rel(kind, target);
        let parts = [
            ("word/document.xml", document),
            ("word/_rels/document.xml.rels", rels.as_str()),
            (part, xml.as_str()),
        ];
        assert_split_word_hit("docx", &parts, location);
    }
}

#[test]
fn pptx_chart_smartart_and_comment_words_split_into_runs_are_found() {
    let slide = r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld/></p:sld>"#;
    for (kind, target, part, xml, location) in [
        (
            "chart",
            "../charts/chart1.xml",
            "ppt/charts/chart1.xml",
            split_chart(),
            "グラフ",
        ),
        (
            "diagramData",
            "../diagrams/data1.xml",
            "ppt/diagrams/data1.xml",
            split_diagram(),
            "図表",
        ),
        (
            "comments",
            "../comments/modernComment_1.xml",
            "ppt/comments/modernComment_1.xml",
            split_comment(),
            "コメント",
        ),
    ] {
        let rels = one_rel(kind, target);
        let parts = [
            ("ppt/slides/slide1.xml", slide),
            ("ppt/slides/_rels/slide1.xml.rels", rels.as_str()),
            (part, xml.as_str()),
        ];
        assert_split_word_hit("pptx", &parts, location);
    }
}
