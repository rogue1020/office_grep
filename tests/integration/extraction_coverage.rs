//! Office 形式の抽出層テスト
//! 各形式の「抜けやすい要素」が search_*_file で正しく取得されることを検証する

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};

use office_grep::criteria::SearchCriteria;
use office_grep::excel::xlsx::search_xlsx_file;
use office_grep::matcher::build_pattern;
use office_grep::powerpoint::pptx::search_pptx_file;
use office_grep::result::{ItemType, MatchResult};
use office_grep::searcher::{SearchMsg, start_search};
use office_grep::word::docx::search_docx_file;

use crate::common::{build_zip, write_tempfile};

// ─── ヘルパー ──────────────────────────────────────────────────────

fn base_criteria() -> SearchCriteria {
    SearchCriteria {
        // exclude_hidden はデフォルト false（＝非表示シート・行・列も検索対象）
        target_excel: true,
        target_word: true,
        target_powerpoint: true,
        search_timeout_secs: 10,
        ..Default::default()
    }
}

// ─── xlsx: 共通 XML 部品 ───────────────────────────────────────────

const WORKBOOK_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"
    Target="worksheets/sheet1.xml"/>
</Relationships>"#;

// ─── xlsx: 非表示シート ────────────────────────────────────────────

/// workbook に state="hidden" を付与したシート
const WORKBOOK_HIDDEN: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Hidden" sheetId="1" r:id="rId1" state="hidden"/>
  </sheets>
</workbook>"#;

const SHEET_HIDDEN_CONTENT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>hidden_sheet_text</t></is></c>
    </row>
  </sheetData>
</worksheet>"#;

#[test]
fn xlsx_hidden_sheet_is_searched_by_default() {
    // exclude_hidden のデフォルト(false)では非表示シートもヒットする
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_HIDDEN),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_HIDDEN_CONTENT),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        target_excel: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("hidden_sheet_text", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "exclude_hidden のデフォルト(false)では非表示シートもヒットする"
    );
    drop(dir);
}

// ─── xlsx: ヘッダー/フッター ──────────────────────────────────────

const WORKBOOK_NORMAL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Sheet1" sheetId="1" r:id="rId1"/>
  </sheets>
</workbook>"#;

const SHEET_WITH_HF: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData/>
  <headerFooter>
    <oddHeader>xlsx_header_text</oddHeader>
    <oddFooter>xlsx_footer_text</oddFooter>
  </headerFooter>
</worksheet>"#;

#[test]
fn xlsx_header_footer_is_searched() {
    // headerFooter/oddHeader および oddFooter がヒットする
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_WITH_HF),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("xlsx_header_text", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "xlsx のヘッダーテキストがヒットする");
    drop(dir);
}

const SHEET_WITH_EVEN_FIRST_HF: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData/>
  <headerFooter>
    <evenHeader>xlsx_even_header</evenHeader>
    <evenFooter>xlsx_even_footer</evenFooter>
    <firstHeader>xlsx_first_header</firstHeader>
    <firstFooter>xlsx_first_footer</firstFooter>
  </headerFooter>
</worksheet>"#;

#[test]
fn xlsx_even_and_first_header_footer_is_searched() {
    // evenHeader/evenFooter/firstHeader/firstFooter が検索対象になること
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_WITH_EVEN_FIRST_HF),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("xlsx_even_header", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "xlsx の evenHeader がヒットする");

    let pattern2 = build_pattern("xlsx_first_footer", true, false, true).unwrap();
    let results2 = search_xlsx_file(&path, &criteria, &pattern2).unwrap();
    assert_eq!(results2.len(), 1, "xlsx の firstFooter がヒットする");
    drop(dir);
}

/// 語の途中に書式コードが入り、区画が分かれたヘッダー/フッター（`&` は XML 上 `&amp;`）
const SHEET_WITH_FORMATTED_HF: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData/>
  <headerFooter differentOddEven="1">
    <oddHeader>&amp;L&amp;"ＭＳ ゴシック,太字"社外&amp;B秘&amp;C&amp;P / &amp;N</oddHeader>
    <oddFooter>&amp;R社&amp;U外秘</oddFooter>
    <evenHeader>&amp;C社外&amp;12秘</evenHeader>
    <firstFooter>社外&amp;I秘</firstFooter>
  </headerFooter>
</worksheet>"#;

#[test]
fn xlsx_header_footer_word_split_by_formatting_code_is_found_per_section() {
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_WITH_FORMATTED_HF),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("社外秘", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    let hits: Vec<(&str, &str)> = results
        .iter()
        .map(|r| (r.location.as_str(), r.full_value.as_str()))
        .collect();
    assert_eq!(
        hits,
        vec![
            ("ヘッダー(左)", "社外秘"),
            ("フッター(右)", "社外秘"),
            ("ヘッダー(偶数ページ・中央)", "社外秘"),
            ("フッター(最初のページ・中央)", "社外秘"),
        ]
    );
    drop(dir);
}

/// xf 1 が組み込みの日付書式 14、xf 2 が日本語の組み込み書式 31（yyyy"年"m"月"d"日"）
const STYLES_WITH_DATE_XF: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <cellXfs count="3"><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="31"/></cellXfs>
</styleSheet>"#;

/// A1・A3 は日付書式、A2 は書式なしの同じ値（2026/04/01 = 46113）
const SHEET_WITH_DATE_CELLS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" s="1"><v>46113</v></c></row>
    <row r="2"><c r="A2"><v>46113</v></c></row>
    <row r="3"><c r="A3" s="2" t="n"><v>46113.375</v></c></row>
  </sheetData>
</worksheet>"#;

fn search_date_book(workbook: &str, query: &str) -> Vec<(String, String)> {
    let data = build_zip(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/styles.xml", STYLES_WITH_DATE_XF),
        ("xl/worksheets/sheet1.xml", SHEET_WITH_DATE_CELLS),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let pattern = build_pattern(query, false, false, true).unwrap();
    let results = search_xlsx_file(&path, &base_criteria(), &pattern).unwrap();
    drop(dir);
    results
        .into_iter()
        .map(|r| (r.location, r.full_value))
        .collect()
}

#[test]
fn xlsx_date_cells_are_found_by_the_displayed_date_not_the_serial() {
    let pair = |l: &str, v: &str| (l.to_string(), v.to_string());
    assert_eq!(
        search_date_book(WORKBOOK_NORMAL, "2026/4/1"),
        vec![pair("A1", "2026/4/1"), pair("A3", "2026/4/1 9:00")]
    );
    assert_eq!(
        search_date_book(WORKBOOK_NORMAL, "2026/04/01"),
        vec![pair("A1", "2026/04/01"), pair("A3", "2026/04/01 09:00")]
    );
    assert_eq!(
        search_date_book(WORKBOOK_NORMAL, "4月1日"),
        vec![pair("A1", "2026年4月1日"), pair("A3", "2026年4月1日 9:00")]
    );
    // シリアル値では日付のセルにヒットしない。書式なしの数値は従来どおり格納値で照合する
    assert_eq!(
        search_date_book(WORKBOOK_NORMAL, "46113"),
        vec![pair("A2", "46113")]
    );
}

#[test]
fn xlsx_date_cells_of_a_1904_workbook_use_the_1904_epoch() {
    let wb = WORKBOOK_NORMAL.replace("<sheets>", r#"<workbookPr date1904="1"/><sheets>"#);
    // 1904 年基準の 46113 は 1900 年基準より 1462 日後（A3 は同じ日の 9:00）
    assert_eq!(
        search_date_book(&wb, "2030/4/2"),
        vec![
            ("A1".to_string(), "2030/4/2".to_string()),
            ("A3".to_string(), "2030/4/2 9:00".to_string()),
        ]
    );
}

// ─── docx: テーブルセル統合テスト ────────────────────────────────

/// テーブルセルを含む document.xml
const DOCX_TABLE_DOC: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:tbl>
      <w:tr>
        <w:tc><w:p><w:r><w:t>table_cell_text</w:t></w:r></w:p></w:tc>
      </w:tr>
    </w:tbl>
  </w:body>
</w:document>"#;

#[test]
fn docx_table_cell_is_searched_via_search_file() {
    // search_docx_file 経由でテーブルセルがヒットする（統合レベル確認）
    // extract_paragraphs がテーブル内 <w:p> を除外するため、
    // 表セルは TableCell として 1 件のみヒット（二重ヒットバグ修正）
    let data = build_zip(&[("word/document.xml", DOCX_TABLE_DOC)]);
    let (dir, path) = write_tempfile(data, "docx");
    let criteria = base_criteria();
    let pattern = build_pattern("table_cell_text", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "docx のテーブルセルは TableCell として 1 件のみヒットする"
    );
    assert_eq!(
        results[0].item_type,
        office_grep::result::ItemType::TableCell
    );
    drop(dir);
}

// ─── docx: ヘッダー/フッター ──────────────────────────────────────

/// word/header1.xml（空の document.xml と組み合わせて使用）
const DOCX_HEADER_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:p><w:r><w:t>docx_header_text</w:t></w:r></w:p>
</w:hdr>"#;

const DOCX_FOOTER_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:p><w:r><w:t>docx_footer_text</w:t></w:r></w:p>
</w:ftr>"#;

const DOCX_EMPTY_DOC: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body><w:p/></w:body>
</w:document>"#;

#[test]
fn docx_header_is_searched() {
    // word/header1.xml のテキストが search_docx_file でヒットする
    let data = build_zip(&[
        ("word/document.xml", DOCX_EMPTY_DOC),
        ("word/header1.xml", DOCX_HEADER_XML),
    ]);
    let (dir, path) = write_tempfile(data, "docx");
    let criteria = base_criteria();
    let pattern = build_pattern("docx_header_text", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "docx のヘッダーテキストが search_docx_file でヒットする"
    );
    drop(dir);
}

#[test]
fn docx_footer_is_searched() {
    // word/footer1.xml のテキストが search_docx_file でヒットする
    let data = build_zip(&[
        ("word/document.xml", DOCX_EMPTY_DOC),
        ("word/footer1.xml", DOCX_FOOTER_XML),
    ]);
    let (dir, path) = write_tempfile(data, "docx");
    let criteria = base_criteria();
    let pattern = build_pattern("docx_footer_text", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "docx のフッターテキストが search_docx_file でヒットする"
    );
    assert_eq!(
        results[0].sheet_or_section, "フッター",
        "sheet_or_section が 'フッター' であること"
    );
    drop(dir);
}

// ─── docx: コメント ───────────────────────────────────────────────

/// word/comments.xml（w:author 属性つき）
const DOCX_COMMENTS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:comment w:id="0" w:author="Author1">
    <w:p><w:r><w:t>docx_comment_text</w:t></w:r></w:p>
  </w:comment>
</w:comments>"#;

#[test]
fn docx_comment_location_excludes_author() {
    // w:author が存在していても location は通し番号になり、
    // 作成者名が混ざらないこと（意図的な非対応。詳細: ARCHITECTURE.md「注意事項・設計判断」）
    let data = build_zip(&[
        ("word/document.xml", DOCX_EMPTY_DOC),
        ("word/comments.xml", DOCX_COMMENTS_XML),
    ]);
    let (dir, path) = write_tempfile(data, "docx");
    let criteria = base_criteria();
    let pattern = build_pattern("docx_comment_text", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "docx のコメントテキストがヒットする");
    assert_eq!(results[0].sheet_or_section, "コメント");
    assert_eq!(results[0].item_type, ItemType::Comment);
    assert_eq!(
        results[0].location, "1",
        "location は通し番号であり w:author の値を含まないこと"
    );
    drop(dir);
}

/// 2 件のコメント（通し番号の確認用）
const DOCX_TWO_COMMENTS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:comment w:id="0" w:author="A"><w:p><w:r><w:t>first_comment_text</w:t></w:r></w:p></w:comment>
  <w:comment w:id="1" w:author="B"><w:p><w:r><w:t>second_comment_text</w:t></w:r></w:p></w:comment>
</w:comments>"#;

#[test]
fn docx_comment_location_is_serial_number_from_one() {
    // 2 件目の location は "2"。表示は「コメント 2」（section 名 + 番号）になる
    let data = build_zip(&[
        ("word/document.xml", DOCX_EMPTY_DOC),
        ("word/comments.xml", DOCX_TWO_COMMENTS_XML),
    ]);
    let (dir, path) = write_tempfile(data, "docx");
    let criteria = base_criteria();
    let pattern = build_pattern("second_comment_text", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].sheet_or_section, "コメント");
    assert_eq!(results[0].location, "2");
    assert_eq!(
        office_grep::app_logic::location_label(&results[0]),
        "コメント 2"
    );
    drop(dir);
}

#[test]
fn docx_header_paragraph_location_omits_section_name() {
    // section が「ヘッダー」なので location にその語を重ねない
    let data = build_zip(&[
        ("word/document.xml", DOCX_EMPTY_DOC),
        ("word/header1.xml", DOCX_HEADER_XML),
    ]);
    let (dir, path) = write_tempfile(data, "docx");
    let criteria = base_criteria();
    let pattern = build_pattern("docx_header_text", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].sheet_or_section, "ヘッダー");
    assert_eq!(results[0].location, "段落1");
    drop(dir);
}

#[test]
fn docx_footnote_and_endnote_paragraph_location_omit_section_name() {
    const FOOTNOTES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:footnote w:id="1"><w:p><w:r><w:t>footnote_para_text</w:t></w:r></w:p></w:footnote>
</w:footnotes>"#;
    const ENDNOTES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:endnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:endnote w:id="1"><w:p><w:r><w:t>endnote_para_text</w:t></w:r></w:p></w:endnote>
</w:endnotes>"#;
    let data = build_zip(&[
        ("word/document.xml", DOCX_EMPTY_DOC),
        ("word/footnotes.xml", FOOTNOTES),
        ("word/endnotes.xml", ENDNOTES),
    ]);
    let (dir, path) = write_tempfile(data, "docx");
    let criteria = base_criteria();
    for (word, section) in [
        ("footnote_para_text", "脚注"),
        ("endnote_para_text", "文末脚注"),
    ] {
        let pattern = build_pattern(word, true, false, true).unwrap();
        let results = search_docx_file(&path, &criteria, &pattern).unwrap();
        assert_eq!(results.len(), 1, "{word}");
        assert_eq!(results[0].sheet_or_section, section);
        assert_eq!(results[0].location, "段落1", "{word}");
    }
    drop(dir);
}

// ─── pptx: スライドノート ─────────────────────────────────────────

/// ppt/notesSlides/notesSlide1.xml
const PPTX_NOTES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
         xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:txBody>
          <a:p><a:r><a:t>notes_slide_text</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:notes>"#;

/// 本文テキストのないスライド
const PPTX_EMPTY_SLIDE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree/></p:cSld>
</p:sld>"#;

#[test]
fn pptx_notes_slide_is_searched() {
    // ppt/notesSlides/notesSlide1.xml のテキストがヒットする
    let data = build_zip(&[
        ("ppt/slides/slide1.xml", PPTX_EMPTY_SLIDE),
        ("ppt/notesSlides/notesSlide1.xml", PPTX_NOTES_XML),
    ]);
    let (dir, path) = write_tempfile(data, "pptx");
    let criteria = base_criteria();
    let pattern = build_pattern("notes_slide_text", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "pptx のスライドノートテキストがヒットする"
    );
    drop(dir);
}

// ─── pptx: 複数スライド ───────────────────────────────────────────

const PPTX_SLIDE2: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:txBody>
          <a:p><a:r><a:t>slide2_text</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sld>"#;

const PPTX_SLIDE1_WITH_TEXT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:txBody>
          <a:p><a:r><a:t>slide1_text</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sld>"#;

#[test]
fn pptx_multiple_slides_all_searched() {
    // slide1 と slide2 の両方がヒットする（複数スライドの全件探索確認）
    let data = build_zip(&[
        ("ppt/slides/slide1.xml", PPTX_SLIDE1_WITH_TEXT),
        ("ppt/slides/slide2.xml", PPTX_SLIDE2),
    ]);
    let (dir, path) = write_tempfile(data, "pptx");
    let criteria = base_criteria();
    let pattern = build_pattern("slide.*_text", true, true, true).unwrap(); // regex
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 2, "複数スライドがすべて検索対象になる");
    drop(dir);
}

// ─── pptx: スライドマスターのH&Fラベリング ───────────────────────

const PPTX_SLIDE_XML_MINIMAL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree/></p:cSld>
</p:sld>"#;

const PPTX_PRESENTATION_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldMasterIdLst>
    <p:sldMasterId id="2147483648" r:id="rId1"/>
  </p:sldMasterIdLst>
  <p:sldSz cx="9144000" cy="6858000"/>
  <p:notesSz cx="6858000" cy="9144000"/>
</p:presentation>"#;

const PPTX_SLIDE1_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#;

const PPTX_MASTER_WITH_FOOTER: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sldMaster xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
             xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:nvPr><p:ph type="ftr"/></p:nvPr></p:nvSpPr>
        <p:txBody>
          <a:p><a:r><a:t>master_footer_text</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:nvPr><p:ph type="body"/></p:nvPr></p:nvSpPr>
        <p:txBody>
          <a:p><a:r><a:t>master_body_text</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sldMaster>"#;

#[test]
fn pptx_master_footer_labeled_as_footer() {
    let data = build_zip(&[
        ("ppt/presentation.xml", PPTX_PRESENTATION_XML),
        ("ppt/slides/slide1.xml", PPTX_SLIDE_XML_MINIMAL),
        ("ppt/slides/_rels/slide1.xml.rels", PPTX_SLIDE1_RELS),
        ("ppt/slideMasters/slideMaster1.xml", PPTX_MASTER_WITH_FOOTER),
    ]);
    let (dir, path) = write_tempfile(data, "pptx");
    let criteria = base_criteria();
    let pattern = build_pattern("master_footer_text", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "スライドマスターのフッターテキストがヒットする"
    );
    assert_eq!(
        results[0].item_type,
        ItemType::Footer,
        "item_type が 'フッター' であること"
    );
    drop(dir);
}

#[test]
fn pptx_master_footer_not_duplicated_as_text() {
    let data = build_zip(&[
        ("ppt/presentation.xml", PPTX_PRESENTATION_XML),
        ("ppt/slides/slide1.xml", PPTX_SLIDE_XML_MINIMAL),
        ("ppt/slides/_rels/slide1.xml.rels", PPTX_SLIDE1_RELS),
        ("ppt/slideMasters/slideMaster1.xml", PPTX_MASTER_WITH_FOOTER),
    ]);
    let (dir, path) = write_tempfile(data, "pptx");
    let criteria = base_criteria();
    let pattern = build_pattern("master_footer_text", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    let text_hits: Vec<_> = results
        .iter()
        .filter(|r| r.item_type == ItemType::Text)
        .collect();
    assert!(
        text_hits.is_empty(),
        "フッターテキストが 'テキスト' ラベルで重複しないこと"
    );
    drop(dir);
}

// ─── pptx: notesMaster / handoutMaster ───────────────────────────

const PPTX_NOTES_MASTER: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:notesMaster xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
               xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:txBody>
          <a:p><a:r><a:t>notes_master_text</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:notesMaster>"#;

const PPTX_HANDOUT_MASTER: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:handoutMaster xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                 xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:txBody>
          <a:p><a:r><a:t>handout_master_text</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:handoutMaster>"#;

#[test]
fn pptx_notes_master_is_searched() {
    let data = build_zip(&[
        ("ppt/presentation.xml", PPTX_PRESENTATION_XML),
        ("ppt/slides/slide1.xml", PPTX_SLIDE_XML_MINIMAL),
        ("ppt/slides/_rels/slide1.xml.rels", PPTX_SLIDE1_RELS),
        ("ppt/notesMasters/notesMaster1.xml", PPTX_NOTES_MASTER),
    ]);
    let (dir, path) = write_tempfile(data, "pptx");
    let criteria = base_criteria();
    let pattern = build_pattern("notes_master_text", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "notesMaster のテキストがヒットする");
    assert_eq!(results[0].sheet_or_section, "ノートマスター");
    drop(dir);
}

// ─── xlsx: 非表示制御（exclude_hidden フラグ検証） ──────────────────

const SHEET_HIDDEN_ROW: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1" hidden="1">
      <c r="A1" t="inlineStr"><is><t>hidden_row_text</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>visible_row_text</t></is></c>
    </row>
  </sheetData>
</worksheet>"#;

const SHEET_HIDDEN_COL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <cols>
    <col min="1" max="1" hidden="1"/>
  </cols>
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>hidden_col_text</t></is></c>
      <c r="B1" t="inlineStr"><is><t>visible_col_text</t></is></c>
    </row>
  </sheetData>
</worksheet>"#;

#[test]
fn xlsx_hidden_sheet_is_skipped_when_exclude_hidden() {
    // exclude_hidden=true のとき非表示シートをスキップする
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_HIDDEN),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_HIDDEN_CONTENT),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        ..base_criteria()
    };
    let pattern = build_pattern("hidden_sheet_text", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        0,
        "exclude_hidden=true で非表示シートの内容がスキップされる"
    );
    drop(dir);
}

#[test]
fn xlsx_hidden_row_is_skipped_when_exclude_hidden() {
    // exclude_hidden=true のとき hidden="1" の行のセルをスキップする
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_HIDDEN_ROW),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        ..base_criteria()
    };
    let pattern = build_pattern("hidden_row_text", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        0,
        "exclude_hidden=true で非表示行のセルがスキップされる"
    );
    drop(dir);
}

#[test]
fn xlsx_hidden_row_is_searched_by_default() {
    // exclude_hidden のデフォルト(false)では hidden="1" の行のセルもヒットする
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_HIDDEN_ROW),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("hidden_row_text", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "exclude_hidden のデフォルト(false)では非表示行のセルもヒットする"
    );
    drop(dir);
}

#[test]
fn xlsx_hidden_col_is_skipped_when_exclude_hidden() {
    // exclude_hidden=true のとき hidden="1" の列のセルをスキップする
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_HIDDEN_COL),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        ..base_criteria()
    };
    let pattern = build_pattern("hidden_col_text", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        0,
        "exclude_hidden=true で非表示列のセルがスキップされる"
    );
    drop(dir);
}

#[test]
fn xlsx_hidden_col_is_searched_by_default() {
    // exclude_hidden のデフォルト(false)では hidden="1" の列のセルもヒットする
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_HIDDEN_COL),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("hidden_col_text", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "exclude_hidden のデフォルト(false)では非表示列のセルもヒットする"
    );
    drop(dir);
}

#[test]
fn pptx_handout_master_is_searched() {
    let data = build_zip(&[
        ("ppt/presentation.xml", PPTX_PRESENTATION_XML),
        ("ppt/slides/slide1.xml", PPTX_SLIDE_XML_MINIMAL),
        ("ppt/slides/_rels/slide1.xml.rels", PPTX_SLIDE1_RELS),
        ("ppt/handoutMasters/handoutMaster1.xml", PPTX_HANDOUT_MASTER),
    ]);
    let (dir, path) = write_tempfile(data, "pptx");
    let criteria = base_criteria();
    let pattern = build_pattern("handout_master_text", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "handoutMaster のテキストがヒットする");
    assert_eq!(results[0].sheet_or_section, "配布資料マスター");
    drop(dir);
}

// ─── xlsx: ドキュメントプロパティ ──────────────────────────────────

const CORE_PROPS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties
  xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
  xmlns:dc="http://purl.org/dc/elements/1.1/"
  xmlns:dcterms="http://purl.org/dc/terms/">
  <dc:title>docprop_title</dc:title>
  <dc:subject>docprop_subject</dc:subject>
  <dc:creator>docprop_author</dc:creator>
</cp:coreProperties>"#;

#[test]
fn xlsx_docprops_author_hit() {
    // docProps/core.xml の dc:creator フィールドがヒットする
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("docProps/core.xml", CORE_PROPS_XML),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("docprop_author", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "docProps の作成者フィールドがヒットする");
    assert_eq!(results[0].item_type, ItemType::Property);
    drop(dir);
}

#[test]
fn xlsx_docprops_title_hit() {
    // docProps/core.xml の dc:title フィールドがヒットする
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("docProps/core.xml", CORE_PROPS_XML),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("docprop_title", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "docProps のタイトルフィールドがヒットする"
    );
    assert_eq!(results[0].item_type, ItemType::Property);
    drop(dir);
}

#[test]
fn xlsx_docprops_no_hit_when_pattern_mismatches() {
    // docProps にマッチしないパターンはヒットしない
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("docProps/core.xml", CORE_PROPS_XML),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("no_such_text", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(results.is_empty(), "マッチしない場合は空");
    drop(dir);
}

// ─── xlsx: 数式・条件付き書式 ─────────────────────────────────────

/// セル数式を含むシート XML
const SHEET_WITH_FORMULA: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1"><v>3</v></c>
      <c r="A2"><v>4</v></c>
      <c r="A3"><f>SUM(A1:A2)</f><v>7</v></c>
    </row>
  </sheetData>
</worksheet>"#;

/// 条件付き書式を含むシート XML
const SHEET_WITH_CF: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData/>
  <conditionalFormatting sqref="A1:A10">
    <cfRule type="expression" priority="1">
      <formula>ISNUMBER(SEARCH("cf_formula_text",A1))</formula>
    </cfRule>
  </conditionalFormatting>
</worksheet>"#;

#[test]
fn xlsx_formula_hit_when_include_formulas_true() {
    // include_formulas=true のとき <f> タグのテキストがヒットする
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_WITH_FORMULA),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        include_formulas: true,
        target_excel: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("SUM", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        !results.is_empty(),
        "include_formulas=true で数式テキストがヒットする"
    );
    assert!(
        results.iter().any(|r| r.item_type == ItemType::Formula),
        "ItemType::Formula が含まれること"
    );
    drop(dir);
}

#[test]
fn xlsx_formula_not_hit_when_include_formulas_false() {
    // include_formulas=false（デフォルト）では <f> タグはヒットしない
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_WITH_FORMULA),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        include_formulas: false,
        target_excel: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("SUM", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "include_formulas=false では数式テキストはヒットしない。結果: {:?}",
        results
    );
    drop(dir);
}

#[test]
fn xlsx_conditional_format_formula_hit() {
    // include_formulas=true のとき conditionalFormatting の数式がヒットする
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_WITH_CF),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = SearchCriteria {
        include_formulas: true,
        target_excel: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let pattern = build_pattern("cf_formula_text", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        !results.is_empty(),
        "include_formulas=true で条件付き書式の数式がヒットする"
    );
    assert!(
        results
            .iter()
            .any(|r| r.item_type == ItemType::ConditionalFormat),
        "ItemType::ConditionalFormat が含まれること"
    );
    drop(dir);
}

// ─── xlsx: コメント ───────────────────────────────────────────────

/// シートの rels ファイル（comments1.xml へのリレーションシップ）
const SHEET1_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments"
    Target="../comments1.xml"/>
</Relationships>"#;

/// コメント XML
const COMMENTS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <authors><author>Test Author</author></authors>
  <commentList>
    <comment ref="B2" authorId="0">
      <text><r><t>xlsx_comment_text</t></r></text>
    </comment>
  </commentList>
</comments>"#;

/// 空のシート本体
const SHEET_EMPTY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData/>
</worksheet>"#;

#[test]
fn xlsx_comment_hit_via_rels() {
    // sheet rels → comments1.xml の経路でコメントテキストがヒットする。
    // fixture の <authors> は実ファイル構造を保つために残しているが、
    // 作成者はパーサーが意図的に無視するため location はセル参照のみになる。
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_EMPTY),
        ("xl/worksheets/_rels/sheet1.xml.rels", SHEET1_RELS),
        ("xl/comments1.xml", COMMENTS_XML),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("xlsx_comment_text", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "コメントテキストがヒットする");
    assert_eq!(results[0].item_type, ItemType::Comment);
    assert_eq!(
        results[0].location, "B2",
        "location は作成者を含まずセル参照のみであること"
    );
    drop(dir);
}

#[test]
fn xlsx_comment_s5_path_traversal_rejected() {
    // S-5: xl/ 外を指すコメント rels は無視される（パニックしない）。
    // `../../malicious_comments.xml` は sheet rels から正規化すると ZIP ルートの
    // `malicious_comments.xml` になる。そこにヒットする中身を実際に置くので、S-5 のガードが
    // 外れると読まれてヒットし、落ちる（置かないと読むものが無く、ガードの有無にかかわらず
    // 空になる＝恒真）。名前に `comments` を含めるのは、コメントの rels かどうかを Target の
    // 部分一致で見ており、含まないとガードに届く前に読み飛ばされるため。
    const MALICIOUS_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments"
    Target="../../malicious_comments.xml"/>
</Relationships>"#;
    let data = build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_EMPTY),
        ("xl/worksheets/_rels/sheet1.xml.rels", MALICIOUS_RELS),
        ("malicious_comments.xml", COMMENTS_XML),
    ]);
    let (dir, path) = write_tempfile(data, "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("xlsx_comment_text", true, false, true).unwrap();
    // パニックせず Ok([]) を返すこと
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(results.is_empty(), "xl/ 外パスへの rels は無視される");
    drop(dir);
}

// ─── OOXML 全バリアントの拡張子 ───────────────────────────────────

/// 最小の docx 本文（マクロ有効・テンプレート形式でも中身の構造は同じ）
const DOCM_DOC: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body><w:p><w:r><w:t>variant_needle</w:t></w:r></w:p></w:body>
</w:document>"#;

/// フォルダを検索して、ヒットしたファイル名の一覧を返す
fn search_folder_filenames(dir: &std::path::Path, pattern: &str) -> Vec<String> {
    let criteria = SearchCriteria {
        folder_path: dir.to_path_buf(),
        search_pattern: pattern.to_string(),
        target_excel: true,
        target_word: true,
        target_powerpoint: true,
        target_text: true,
        search_timeout_secs: 10,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    start_search(criteria, tx, Arc::new(AtomicBool::new(false)));
    let mut names = Vec::new();
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => names.push(r.file_name.clone()),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    names.sort();
    names.dedup();
    names
}

#[test]
fn ooxml_word_variants_are_searched() {
    // .docm / .dotx / .dotm が .docx と同様に検索される
    let dir = tempfile::tempdir().unwrap();
    for ext in ["docx", "docm", "dotx", "dotm"] {
        std::fs::write(
            dir.path().join(format!("f.{ext}")),
            build_zip(&[("word/document.xml", DOCM_DOC)]),
        )
        .unwrap();
    }
    let names = search_folder_filenames(dir.path(), "variant_needle");
    assert_eq!(
        names,
        vec![
            "f.docm".to_string(),
            "f.docx".to_string(),
            "f.dotm".to_string(),
            "f.dotx".to_string()
        ],
        "Word の全バリアントがヒットする"
    );
}

#[test]
fn ooxml_excel_variants_are_searched() {
    // .xltx / .xltm が .xlsx と同様に検索される
    let dir = tempfile::tempdir().unwrap();
    for ext in ["xlsx", "xltx", "xltm"] {
        std::fs::write(
            dir.path().join(format!("f.{ext}")),
            build_zip(&[
                ("xl/workbook.xml", WORKBOOK_ONE_SHEET),
                ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
                ("xl/worksheets/sheet1.xml", SHEET_INLINE_NEEDLE),
            ]),
        )
        .unwrap();
    }
    let names = search_folder_filenames(dir.path(), "variant_needle");
    assert_eq!(
        names,
        vec![
            "f.xlsx".to_string(),
            "f.xltm".to_string(),
            "f.xltx".to_string()
        ],
        "Excel の全バリアントがヒットする"
    );
}

#[test]
fn ooxml_powerpoint_variants_are_searched() {
    // .ppsm / .potm が .pptx と同様に検索される（.potx は別テストで扱う）
    let dir = tempfile::tempdir().unwrap();
    for ext in ["pptx", "ppsm", "potm"] {
        std::fs::write(
            dir.path().join(format!("f.{ext}")),
            build_zip(&[("ppt/slides/slide1.xml", SLIDE_VARIANT_NEEDLE)]),
        )
        .unwrap();
    }
    let names = search_folder_filenames(dir.path(), "variant_needle");
    assert_eq!(
        names,
        vec![
            "f.potm".to_string(),
            "f.ppsm".to_string(),
            "f.pptx".to_string()
        ],
        "PowerPoint の全バリアントがヒットする"
    );
}

#[test]
fn potx_template_without_slides_is_searched_via_layout() {
    // .potx は ppt/slides/ を持たないことが多い。マスター/レイアウトのテキストが拾えること
    let data = build_zip(&[(
        "ppt/slideLayouts/slideLayout1.xml",
        SLIDE_LAYOUT_VARIANT_NEEDLE,
    )]);
    let (dir, path) = write_tempfile(data, "potx");
    let criteria = base_criteria();
    let pattern = build_pattern("variant_needle", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, ".potx のレイアウトテキストがヒットする");
    assert_eq!(results[0].sheet_or_section, "レイアウト");
    drop(dir);
}

const WORKBOOK_ONE_SHEET: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;

const SHEET_INLINE_NEEDLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>variant_needle</t></is></c></row>
  </sheetData>
</worksheet>"#;

const SLIDE_VARIANT_NEEDLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody>
    <a:p><a:r><a:t>variant_needle</a:t></a:r></a:p>
  </p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#;

const SLIDE_LAYOUT_VARIANT_NEEDLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sldLayout xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
             xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody>
    <a:p><a:r><a:t>variant_needle</a:t></a:r></a:p>
  </p:txBody></p:sp></p:spTree></p:cSld>
</p:sldLayout>"#;

// ─── pptx: 非表示スライド ─────────────────────────────────────────

const SLIDE_HIDDEN: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" show="0">
  <p:cSld><p:spTree><p:sp><p:txBody>
    <a:p><a:r><a:t>hidden_slide_needle</a:t></a:r></a:p>
  </p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#;

const NOTES_FOR_HIDDEN: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
         xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody>
    <a:p><a:r><a:t>hidden_slide_needle</a:t></a:r></a:p>
  </p:txBody></p:sp></p:spTree></p:cSld>
</p:notes>"#;

/// notesSlideM.xml の rels（relationships/slide）が指すスライド番号を持つ
/// .rels XML を生成する。OOXML ではノートパート名の数字は「作成順」であり、
/// 対応スライド番号ではないため、テストでも rels を明示的に用意する。
fn notes_rels_to_slide(target_slide_num: usize) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="../slides/slide{target_slide_num}.xml"/>
</Relationships>"#
    )
}

fn hidden_slide_pptx() -> Vec<u8> {
    let rels = notes_rels_to_slide(1);
    build_zip(&[
        ("ppt/slides/slide1.xml", SLIDE_HIDDEN),
        ("ppt/notesSlides/notesSlide1.xml", NOTES_FOR_HIDDEN),
        ("ppt/notesSlides/_rels/notesSlide1.xml.rels", &rels),
    ])
}

#[test]
fn pptx_hidden_slide_is_searched_by_default() {
    // exclude_hidden はデフォルト false（＝非表示スライドも検索対象）
    let (dir, path) = write_tempfile(hidden_slide_pptx(), "pptx");
    let criteria = base_criteria();
    let pattern = build_pattern("hidden_slide_needle", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        2,
        "デフォルトでは本文とノートの両方がヒットする"
    );
    drop(dir);
}

#[test]
fn pptx_hidden_slide_is_skipped_when_exclude_hidden() {
    // show="0" のスライド本文が除外される
    let (dir, path) = write_tempfile(hidden_slide_pptx(), "pptx");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        ..base_criteria()
    };
    let pattern = build_pattern("hidden_slide_needle", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "非表示スライドの本文もノートも除外される（実際: {results:?}）"
    );
    drop(dir);
}

#[test]
fn pptx_visible_slide_is_kept_when_exclude_hidden() {
    // show 属性のないスライドは exclude_hidden=true でも残る
    let data = build_zip(&[("ppt/slides/slide1.xml", SLIDE_VARIANT_NEEDLE)]);
    let (dir, path) = write_tempfile(data, "pptx");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        ..base_criteria()
    };
    let pattern = build_pattern("variant_needle", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "表示スライドは除外されない");
    drop(dir);
}

// ─── pptx: ノートパート番号とスライド番号のずれ（rels 逆引き）───────────
//
// OOXML では notesSlideM.xml の M は「M番目に作成されたノートパート」の
// 番号であり、対応スライド番号ではない。真の対応関係は notesSlide の
// rels（relationships/slide の Target）が持つ。以下は番号が意図的に
// ずれる構成で、ファイル名の数字をそのまま使う実装だと壊れることを示す。

fn sld_with_show(show_attr: &str, needle: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"{show_attr}>
  <p:cSld><p:spTree><p:sp><p:txBody>
    <a:p><a:r><a:t>{needle}</a:t></a:r></a:p>
  </p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#
    )
}

fn notes_with_text(needle: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
         xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody>
    <a:p><a:r><a:t>{needle}</a:t></a:r></a:p>
  </p:txBody></p:sp></p:spTree></p:cSld>
</p:notes>"#
    )
}

#[test]
fn pptx_notes_section_label_uses_rels_target_slide_number() {
    // notesSlide1.xml（ファイル名番号=1）の rels は slide2.xml を指す。
    // sheet_or_section はファイル名由来の「スライド1」ではなく
    // rels 由来の「スライド2」になるべき
    let slide1 = sld_with_show("", "slide1_body");
    let slide2 = sld_with_show("", "slide2_body");
    let notes = notes_with_text("rels_note_needle");
    let rels = notes_rels_to_slide(2);
    let data = build_zip(&[
        ("ppt/slides/slide1.xml", &slide1),
        ("ppt/slides/slide2.xml", &slide2),
        ("ppt/notesSlides/notesSlide1.xml", &notes),
        ("ppt/notesSlides/_rels/notesSlide1.xml.rels", &rels),
    ]);
    let (dir, path) = write_tempfile(data, "pptx");
    let criteria = base_criteria();
    let pattern = build_pattern("rels_note_needle", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].sheet_or_section, "スライド2",
        "notesSlide1 の rels は slide2 を指すためラベルは「スライド2」になるべき"
    );
    drop(dir);
}

#[test]
fn pptx_note_excluded_via_rels_when_target_slide_hidden() {
    // notesSlide1（ファイル名番号=1）が rels で非表示の slide2 を指す。
    // ファイル名の数字だけを見る実装では番号が不一致のため除外されない
    // （偽陰性）が、rels 逆引きなら正しく除外される
    let slide1 = sld_with_show("", "slide1_body");
    let slide2_hidden = sld_with_show(r#" show="0""#, "slide2_body");
    let notes = notes_with_text("rels_hidden_note_needle");
    let rels = notes_rels_to_slide(2);
    let data = build_zip(&[
        ("ppt/slides/slide1.xml", &slide1),
        ("ppt/slides/slide2.xml", &slide2_hidden),
        ("ppt/notesSlides/notesSlide1.xml", &notes),
        ("ppt/notesSlides/_rels/notesSlide1.xml.rels", &rels),
    ]);
    let (dir, path) = write_tempfile(data, "pptx");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        ..base_criteria()
    };
    let pattern = build_pattern("rels_hidden_note_needle", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "notesSlide1 は rels で非表示の slide2 を指すため除外されるべき（実際: {results:?}）"
    );
    drop(dir);
}

// ─── docx: 隠し文字（w:vanish）─────────────────────────────────────

const DOCX_VANISH_DOC: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden_text_needle</w:t></w:r></w:p>
  </w:body>
</w:document>"#;

/// val="0" は明示的 OFF（＝隠し文字ではない）
const DOCX_VANISH_OFF_DOC: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:rPr><w:vanish w:val="0"/></w:rPr><w:t>hidden_text_needle</w:t></w:r></w:p>
  </w:body>
</w:document>"#;

#[test]
fn docx_hidden_text_is_searched_by_default() {
    // exclude_hidden はデフォルト false（＝隠し文字も検索対象）
    let data = build_zip(&[("word/document.xml", DOCX_VANISH_DOC)]);
    let (dir, path) = write_tempfile(data, "docx");
    let criteria = base_criteria();
    let pattern = build_pattern("hidden_text_needle", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "デフォルトでは隠し文字もヒットする");
    drop(dir);
}

#[test]
fn docx_hidden_text_is_skipped_when_exclude_hidden() {
    let data = build_zip(&[("word/document.xml", DOCX_VANISH_DOC)]);
    let (dir, path) = write_tempfile(data, "docx");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        ..base_criteria()
    };
    let pattern = build_pattern("hidden_text_needle", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "隠し文字は除外される(実際: {results:?})"
    );
    drop(dir);
}

#[test]
fn docx_vanish_val_0_is_not_hidden() {
    // <w:vanish w:val="0"/> は明示的 OFF なので exclude_hidden=true でも残る
    let data = build_zip(&[("word/document.xml", DOCX_VANISH_OFF_DOC)]);
    let (dir, path) = write_tempfile(data, "docx");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        ..base_criteria()
    };
    let pattern = build_pattern("hidden_text_needle", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "val=0 の vanish は隠し文字ではない");
    drop(dir);
}

/// 表セル内に隠し文字（w:vanish）を持つ run が1つだけある docx。
/// extract_table_cells 単体テスト（tests/integration/docx_parser.rs）は search_docx_file を経由しないため、
/// search_docx_file → extract_table_cells への filter 配線はここでのみ検証される。
const DOCX_VANISH_TABLE_CELL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:tbl>
      <w:tr>
        <w:tc><w:p><w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden_cell_needle</w:t></w:r></w:p></w:tc>
      </w:tr>
    </w:tbl>
  </w:body>
</w:document>"#;

#[test]
fn docx_table_cell_hidden_text_is_skipped_when_exclude_hidden() {
    // search_docx_file が extract_table_cells に RunFilter を正しく配線していることを固定する。
    let data = build_zip(&[("word/document.xml", DOCX_VANISH_TABLE_CELL)]);
    let (dir, path) = write_tempfile(data, "docx");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        ..base_criteria()
    };
    let pattern = build_pattern("hidden_cell_needle", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.is_empty(),
        "表セル内の隠し文字は除外される（実際: {results:?}）"
    );
    drop(dir);
}

#[test]
fn pptx_note_not_excluded_when_notes_file_number_coincidentally_matches_hidden_slide() {
    // slide1 は非表示、notesSlide1（ファイル名番号=1）は数字が偶然一致するが、
    // rels は表示中の slide2 を指す。ファイル名の数字だけを見る実装では
    // 誤って除外してしまう（偽陽性）が、rels 逆引きなら除外されない
    let slide1_hidden = sld_with_show(r#" show="0""#, "slide1_body");
    let slide2 = sld_with_show("", "slide2_body");
    let notes = notes_with_text("rels_coincidence_note_needle");
    let rels = notes_rels_to_slide(2);
    let data = build_zip(&[
        ("ppt/slides/slide1.xml", &slide1_hidden),
        ("ppt/slides/slide2.xml", &slide2),
        ("ppt/notesSlides/notesSlide1.xml", &notes),
        ("ppt/notesSlides/_rels/notesSlide1.xml.rels", &rels),
    ]);
    let (dir, path) = write_tempfile(data, "pptx");
    let criteria = SearchCriteria {
        exclude_hidden: true,
        ..base_criteria()
    };
    let pattern = build_pattern("rels_coincidence_note_needle", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        results.len(),
        1,
        "notesSlide1 は表示中の slide2 に対応するため除外されないはず（実際: {results:?}）"
    );
    assert_eq!(results[0].sheet_or_section, "スライド2");
    drop(dir);
}

// ─── 図形名（ShapeName）─────────────────────────────────────────

/// 図形名としてヒットした結果の全文
fn shape_names(results: &[MatchResult]) -> Vec<&str> {
    results
        .iter()
        .filter(|r| r.item_type == ItemType::ShapeName)
        .map(|r| r.full_value.as_str())
        .collect()
}

const PPTX_SLIDE_WITH_SHAPE_NAME: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="フローチャート: 判断 5"/></p:nvSpPr>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sld>"#;

fn build_pptx_with_shape_name() -> Vec<u8> {
    build_zip(&[("ppt/slides/slide1.xml", PPTX_SLIDE_WITH_SHAPE_NAME)])
}

#[test]
fn pptx_shape_name_is_searchable() {
    let (dir, path) = write_tempfile(build_pptx_with_shape_name(), "pptx");
    let criteria = base_criteria();
    let pattern = build_pattern("フローチャート", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "{:?}", results);
    assert_eq!(results[0].item_type, ItemType::ShapeName);
    assert_eq!(results[0].location, "図形");
    assert_eq!(results[0].sheet_or_section, "スライド1");
    assert_eq!(results[0].full_value, "フローチャート: 判断 5");
    drop(dir);
}

const PPTX_SLIDE_WITH_EMPTY_SHAPE_NAME: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name=""/></p:nvSpPr>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="3" name="判断 5"/></p:nvSpPr>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sld>"#;

fn build_pptx_with_empty_shape_name() -> Vec<u8> {
    build_zip(&[("ppt/slides/slide1.xml", PPTX_SLIDE_WITH_EMPTY_SHAPE_NAME)])
}

#[test]
fn pptx_empty_shape_name_is_not_searchable() {
    let (dir, path) = write_tempfile(build_pptx_with_empty_shape_name(), "pptx");
    let criteria = base_criteria();
    // `.*` は空文字列にも一致するので、空の名前が残っていれば結果に出る
    let pattern = build_pattern(".*", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        shape_names(&results),
        ["判断 5"],
        "空の name 属性は ShapeName としてヒットしないはず: {results:?}"
    );
    drop(dir);
}

#[test]
fn pptx_shape_name_not_matching_pattern_is_not_searchable() {
    let (dir, path) = write_tempfile(build_pptx_with_shape_name(), "pptx");
    let criteria = base_criteria();
    let pattern = build_pattern("該当なしパターン", true, false, true).unwrap();
    let results = search_pptx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.iter().all(|r| r.item_type != ItemType::ShapeName),
        "マッチしない名前は ShapeName としてヒットしないはず: {:?}",
        results
    );
    drop(dir);
}

const DOCX_DOCUMENT_XML_WITH_SHAPE_NAME: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
            xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing">
  <w:body>
    <w:p><w:r><w:drawing>
      <wp:inline>
        <wp:docPr id="1" name="正方形/長方形 3"/>
      </wp:inline>
    </w:drawing></w:r></w:p>
  </w:body>
</w:document>"#;

fn build_docx_with_shape_name() -> Vec<u8> {
    build_zip(&[("word/document.xml", DOCX_DOCUMENT_XML_WITH_SHAPE_NAME)])
}

#[test]
fn docx_shape_name_is_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_shape_name(), "docx");
    let criteria = base_criteria();
    let pattern = build_pattern("正方形/長方形", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "{:?}", results);
    assert_eq!(results[0].item_type, ItemType::ShapeName);
    assert_eq!(results[0].location, "図形");
    assert_eq!(results[0].sheet_or_section, "本文");
    assert_eq!(results[0].full_value, "正方形/長方形 3");
    drop(dir);
}

const DOCX_DOCUMENT_XML_WITH_EMPTY_SHAPE_NAME: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
            xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing">
  <w:body>
    <w:p><w:r><w:drawing>
      <wp:inline>
        <wp:docPr id="1" name=""/>
      </wp:inline>
      <wp:inline>
        <wp:docPr id="2" name="長方形 3"/>
      </wp:inline>
    </w:drawing></w:r></w:p>
  </w:body>
</w:document>"#;

fn build_docx_with_empty_shape_name() -> Vec<u8> {
    build_zip(&[("word/document.xml", DOCX_DOCUMENT_XML_WITH_EMPTY_SHAPE_NAME)])
}

#[test]
fn docx_empty_shape_name_is_not_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_empty_shape_name(), "docx");
    let criteria = base_criteria();
    // `.*` は空文字列にも一致するので、空の名前が残っていれば結果に出る
    // （docx は、属性値を集めるときと結果に加えるときの両方で空の値を除く。片方が残っていれば出ない）
    let pattern = build_pattern(".*", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        shape_names(&results),
        ["長方形 3"],
        "空の name 属性は ShapeName としてヒットしないはず: {results:?}"
    );
    drop(dir);
}

#[test]
fn docx_shape_name_not_matching_pattern_is_not_searchable() {
    let (dir, path) = write_tempfile(build_docx_with_shape_name(), "docx");
    let criteria = base_criteria();
    let pattern = build_pattern("該当なしパターン", true, false, true).unwrap();
    let results = search_docx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.iter().all(|r| r.item_type != ItemType::ShapeName),
        "マッチしない名前は ShapeName としてヒットしないはず: {:?}",
        results
    );
    drop(dir);
}

const SHEET1_RELS_DRAWING_SHAPE_NAME: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing"
    Target="../drawings/drawing1.xml"/>
</Relationships>"#;

const DRAWING1_XML_SHAPE_NAME: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing">
  <xdr:twoCellAnchor>
    <xdr:sp>
      <xdr:nvSpPr>
        <xdr:cNvPr id="2" name="図 9"/>
      </xdr:nvSpPr>
    </xdr:sp>
  </xdr:twoCellAnchor>
</xdr:wsDr>"#;

fn build_xlsx_with_shape_name() -> Vec<u8> {
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_EMPTY),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            SHEET1_RELS_DRAWING_SHAPE_NAME,
        ),
        ("xl/drawings/drawing1.xml", DRAWING1_XML_SHAPE_NAME),
    ])
}

#[test]
fn xlsx_shape_name_is_searchable() {
    let (dir, path) = write_tempfile(build_xlsx_with_shape_name(), "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("図 9", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(results.len(), 1, "{:?}", results);
    assert_eq!(results[0].item_type, ItemType::ShapeName);
    assert_eq!(results[0].location, "図形");
    assert_eq!(results[0].sheet_or_section, "Sheet1");
    assert_eq!(results[0].full_value, "図 9");
    drop(dir);
}

fn build_xlsx_with_empty_shape_name() -> Vec<u8> {
    const DRAWING1_XML_EMPTY_SHAPE_NAME: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing">
  <xdr:twoCellAnchor>
    <xdr:sp>
      <xdr:nvSpPr>
        <xdr:cNvPr id="2" name=""/>
      </xdr:nvSpPr>
    </xdr:sp>
  </xdr:twoCellAnchor>
  <xdr:twoCellAnchor>
    <xdr:sp>
      <xdr:nvSpPr>
        <xdr:cNvPr id="3" name="図 9"/>
      </xdr:nvSpPr>
    </xdr:sp>
  </xdr:twoCellAnchor>
</xdr:wsDr>"#;
    build_zip(&[
        ("xl/workbook.xml", WORKBOOK_NORMAL),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
        ("xl/worksheets/sheet1.xml", SHEET_EMPTY),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            SHEET1_RELS_DRAWING_SHAPE_NAME,
        ),
        ("xl/drawings/drawing1.xml", DRAWING1_XML_EMPTY_SHAPE_NAME),
    ])
}

#[test]
fn xlsx_empty_shape_name_is_not_searchable() {
    let (dir, path) = write_tempfile(build_xlsx_with_empty_shape_name(), "xlsx");
    let criteria = base_criteria();
    // `.*` は空文字列にも一致するので、空の名前が残っていれば結果に出る
    let pattern = build_pattern(".*", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert_eq!(
        shape_names(&results),
        ["図 9"],
        "空の name 属性は ShapeName としてヒットしないはず: {results:?}"
    );
    drop(dir);
}

#[test]
fn xlsx_shape_name_not_matching_pattern_is_not_searchable() {
    let (dir, path) = write_tempfile(build_xlsx_with_shape_name(), "xlsx");
    let criteria = base_criteria();
    let pattern = build_pattern("該当なしパターン", true, false, true).unwrap();
    let results = search_xlsx_file(&path, &criteria, &pattern).unwrap();
    assert!(
        results.iter().all(|r| r.item_type != ItemType::ShapeName),
        "マッチしない名前は ShapeName としてヒットしないはず: {:?}",
        results
    );
    drop(dir);
}
