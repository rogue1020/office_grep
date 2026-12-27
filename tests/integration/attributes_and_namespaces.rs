//! 名前空間の違う要素・属性による検索漏れと、番号や名前を省いた xlsx の回帰テスト。
//!
//! パーサーは要素と属性をローカル名で見分けるので、別の名前空間の同名のものや、スキーマに
//! ない位置の要素を混ぜると、画面に見えている内容を検索から漏らせる（DP-XML-14）。

use office_grep::criteria::SearchCriteria;
use office_grep::matcher::build_pattern;

use crate::common::{build_zip, write_tempfile};

/// ヒット 1 件を (シート・セクション名, 場所, 本文) で表す
type Hit = (String, String, String);
/// ZIP に入れる (エントリ名, 内容) の並び
type Parts = Vec<(&'static str, String)>;

const SML: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const SML_STRICT: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";
const WML: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const WML_STRICT: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";
const DML: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const DML_STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/main";
const PML: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const PML_STRICT: &str = "http://purl.oclc.org/ooxml/presentationml/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";
const PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const MATH: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";

fn try_search(
    ext: &str,
    parts: &[(&str, String)],
    word: &str,
    criteria: &SearchCriteria,
) -> (Vec<Hit>, Vec<String>) {
    use office_grep::{excel::xlsx, odf, powerpoint::pptx, word::docx};

    let entries: Vec<(&str, &str)> = parts.iter().map(|(n, x)| (*n, x.as_str())).collect();
    let (_dir, path) = write_tempfile(build_zip(&entries), ext);
    let pattern = build_pattern(word, false, false, false).unwrap();
    let (results, warnings) = match ext {
        "xlsx" => xlsx::search_xlsx_file_with_warnings(&path, criteria, &pattern),
        "docx" => docx::search_docx_file_with_warnings(&path, criteria, &pattern),
        "pptx" => pptx::search_pptx_file_with_warnings(&path, criteria, &pattern),
        "ods" => odf::ods::search_ods_file_with_warnings(&path, criteria, &pattern),
        "odt" => odf::odt::search_odt_file_with_warnings(&path, criteria, &pattern),
        "odp" => odf::odp::search_odp_file_with_warnings(&path, criteria, &pattern),
        other => panic!("未対応の拡張子: {other}"),
    }
    .unwrap();
    let hits = results
        .into_iter()
        .map(|r| (r.sheet_or_section, r.location, r.full_value))
        .collect();
    (hits, warnings)
}

/// 警告なしで読めることを確かめて、ヒットを返す
fn search(ext: &str, parts: &[(&str, String)], word: &str, criteria: &SearchCriteria) -> Vec<Hit> {
    let (hits, warnings) = try_search(ext, parts, word, criteria);
    assert!(warnings.is_empty(), "{warnings:?}");
    hits
}

fn hit(section: &str, location: &str, value: &str) -> Hit {
    (section.into(), location.into(), value.into())
}

fn plain() -> SearchCriteria {
    SearchCriteria::default()
}

fn skip_strike() -> SearchCriteria {
    SearchCriteria {
        skip_strikethrough: true,
        ..Default::default()
    }
}

fn exclude_hidden() -> SearchCriteria {
    SearchCriteria {
        exclude_hidden: true,
        ..Default::default()
    }
}

// ─── フィクスチャ ────────────────────────────────────────────────

/// xlsx の本体を組み立てる。`ns` はシートとブックの名前空間、`rel` は `r:id` の名前空間
fn xlsx_book(ns: &str, rel: &str, sheets: &str, sheet_bodies: &[&str], extra: &str) -> Parts {
    let mut parts: Parts = vec![
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{ns}" xmlns:r="{rel}">{extra}<sheets>{sheets}</sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="worksheets/sheet2.xml"/></Relationships>"#
            ),
        ),
    ];
    for (name, body) in ["xl/worksheets/sheet1.xml", "xl/worksheets/sheet2.xml"]
        .into_iter()
        .zip(sheet_bodies)
    {
        parts.push((
            name,
            format!(r#"<worksheet xmlns="{ns}"><sheetData>{body}</sheetData></worksheet>"#),
        ));
    }
    parts
}

const ONE_SHEET: &str = r#"<sheet name="S" sheetId="1" r:id="rId1"/>"#;

fn xlsx_rows(rows: &str) -> Parts {
    xlsx_book(SML, REL, ONE_SHEET, &[rows], "")
}

fn inline_cell(attrs: &str, text: &str) -> String {
    format!(r#"<c{attrs}><is><t>{text}</t></is></c>"#)
}

fn docx_ns(ns: &str, body: &str) -> Parts {
    vec![(
        "word/document.xml",
        format!(
            r#"<w:document xmlns:w="{ns}" xmlns:m="{MATH}"><w:body>{body}</w:body></w:document>"#
        ),
    )]
}

fn docx(body: &str) -> Parts {
    docx_ns(WML, body)
}

fn slide_ns(p: &str, a: &str, tree: &str) -> String {
    format!(
        r#"<p:sld xmlns:p="{p}" xmlns:a="{a}"><p:cSld><p:spTree>{tree}</p:spTree></p:cSld></p:sld>"#
    )
}

fn pptx(tree: &str) -> Parts {
    vec![("ppt/slides/slide1.xml", slide_ns(PML, DML, tree))]
}

const ODF_NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:x="urn:x""#;

fn odf(kind: &str, body: &str) -> Parts {
    let auto = r#"<office:automatic-styles><style:style style:name="Del" style:family="text"><style:text-properties style:text-line-through-style="solid"/></style:style><style:style style:name="Hid" style:family="drawing-page"><style:drawing-page-properties presentation:visibility="hidden"/></style:style></office:automatic-styles>"#;
    vec![(
        "content.xml",
        format!(
            "<office:document-content {ODF_NS}>{auto}<office:body><office:{kind}>{body}</office:{kind}></office:body></office:document-content>"
        ),
    )]
}

fn ods(rows: &str) -> Parts {
    odf(
        "spreadsheet",
        &format!(r#"<table:table table:name="S">{rows}</table:table>"#),
    )
}

// ─── 名前空間の違う属性 ─────────────────────────────────────────

#[test]
fn xlsx_foreign_attribute_named_t_does_not_change_cell_type() {
    let cases = [
        r#" r="A1" xmlns:t="urn:x" t="inlineStr""#,
        r#" r="A1" t="inlineStr" xmlns:t="urn:x""#,
        r#" r="A1" xmlns:x="urn:x" x:t="n" t="inlineStr""#,
        r#" r="A1" xmlns:x="urn:x" t="inlineStr" x:t="n""#,
    ];
    for attrs in cases {
        let parts = xlsx_rows(&format!(
            r#"<row r="1">{}</row>"#,
            inline_cell(attrs, "KEY")
        ));
        assert_eq!(
            search("xlsx", &parts, "KEY", &plain()),
            vec![hit("S", "A1", "KEY")],
            "{attrs}"
        );
    }
}

#[test]
fn docx_foreign_attribute_does_not_change_strikethrough() {
    // (属性, Word の表示で取り消し線が付くか)
    let cases = [
        (r#"x:val="0" w:val="1""#, true),
        (r#"w:val="1" x:val="0""#, true),
        (r#"x:val="1" w:val="0""#, false),
        (r#"w:val="0" x:val="1""#, false),
    ];
    for (attrs, struck) in cases {
        let parts = docx(&format!(
            r#"<w:p><w:r><w:rPr><w:strike xmlns:x="urn:x" {attrs}/></w:rPr><w:t>KEY</w:t></w:r></w:p>"#
        ));
        let expected = if struck {
            vec![]
        } else {
            vec![hit("本文", "段落1", "KEY")]
        };
        assert_eq!(
            search("docx", &parts, "KEY", &skip_strike()),
            expected,
            "{attrs}"
        );
    }
}

#[test]
fn xlsx_foreign_hidden_attribute_does_not_hide_row() {
    let parts = xlsx_rows(&format!(
        r#"<row r="1" xmlns:x="urn:x" x:hidden="1">{}</row>"#,
        inline_cell(r#" r="A1" t="inlineStr""#, "KEY")
    ));
    assert_eq!(
        search("xlsx", &parts, "KEY", &exclude_hidden()),
        vec![hit("S", "A1", "KEY")]
    );
}

#[test]
fn xlsx_foreign_date1904_does_not_change_date_base() {
    for extra in [
        r#"<workbookPr xmlns:x="urn:x" x:date1904="1"/>"#,
        r#"<x:workbookPr xmlns:x="urn:x" date1904="1"/><workbookPr/>"#,
        r#"<x:workbookPr xmlns:x="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" date1904="1"/><workbookPr/>"#,
    ] {
        let mut parts = xlsx_book(
            SML,
            REL,
            ONE_SHEET,
            &[r#"<row r="1"><c r="A1" s="0"><v>45000</v></c></row>"#],
            extra,
        );
        parts.push((
            "xl/styles.xml",
            format!(
                r#"<styleSheet xmlns="{SML}"><cellXfs><xf numFmtId="14"/></cellXfs></styleSheet>"#
            ),
        ));
        let hits = search("xlsx", &parts, "2023/03/15", &plain());
        assert_eq!(hits.len(), 1, "{extra}: {hits:?}");
        assert_eq!(hits[0].1, "A1");
    }
}

#[test]
fn pptx_foreign_show_attribute_does_not_hide_slide() {
    let slide = format!(
        r#"<p:sld xmlns:p="{PML}" xmlns:a="{DML}" xmlns:x="urn:x" x:show="0"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>KEY</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
    );
    let parts = vec![("ppt/slides/slide1.xml", slide)];
    assert_eq!(
        search("pptx", &parts, "KEY", &exclude_hidden()),
        vec![hit("スライド1", "", "KEY")]
    );
}

#[test]
fn foreign_attribute_in_rels_does_not_change_target() {
    let mut parts = xlsx_rows(&format!(
        r#"<row r="1">{}</row>"#,
        inline_cell(r#" r="A1" t="inlineStr""#, "KEY")
    ));
    parts[1].1 = format!(
        r#"<Relationships xmlns="{PKG_REL}" xmlns:x="urn:x"><Relationship Id="rId1" Target="worksheets/sheet1.xml" x:Target="worksheets/none.xml"/></Relationships>"#
    );
    assert_eq!(
        search("xlsx", &parts, "KEY", &plain()),
        vec![hit("S", "A1", "KEY")]
    );
}

#[test]
fn odf_foreign_attributes_do_not_hide_content() {
    let span = odf(
        "text",
        r#"<text:p><text:span x:style-name="Del">KEY</text:span></text:p>"#,
    );
    assert_eq!(
        search("odt", &span, "KEY", &skip_strike()),
        vec![hit("本文", "段落 1", "KEY")]
    );

    let section = odf(
        "text",
        r#"<text:section x:display="none"><text:p>KEY</text:p></text:section>"#,
    );
    assert_eq!(
        search("odt", &section, "KEY", &exclude_hidden()),
        vec![hit("本文", "段落 1", "KEY")]
    );

    let row = ods(
        r#"<table:table-row x:visibility="collapse"><table:table-cell><text:p>KEY</text:p></table:table-cell></table:table-row>"#,
    );
    assert_eq!(
        search("ods", &row, "KEY", &exclude_hidden()),
        vec![hit("S", "A1", "KEY")]
    );
}

// ─── 名前空間の違う要素 ─────────────────────────────────────────

#[test]
fn docx_foreign_tr_and_tc_inside_cell_keep_table_position() {
    let cell = |inner: &str, text: &str| {
        format!("<w:tc>{inner}<w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>")
    };
    for foreign in [
        r#"<x:tr xmlns:x="urn:x"/>"#,
        r#"<x:tc xmlns:x="urn:x"/>"#,
        r#"<x:tbl xmlns:x="urn:x"/>"#,
    ] {
        let parts = docx(&format!(
            "<w:tbl><w:tr>{}{}</w:tr></w:tbl>",
            cell(foreign, "a"),
            cell("", "KEY")
        ));
        assert_eq!(
            search("docx", &parts, "KEY", &plain()),
            vec![hit("本文", "表1[行1列2]", "KEY")],
            "{foreign}"
        );
    }
}

#[test]
fn xlsx_foreign_si_inside_si_keeps_shared_string() {
    let mut parts = xlsx_rows(r#"<row r="1"><c r="A1" t="s"><v>0</v></c></row>"#);
    parts.push((
        "xl/sharedStrings.xml",
        format!(r#"<sst xmlns="{SML}" xmlns:x="urn:x"><si><x:si/><t>KEY</t></si></sst>"#),
    ));
    assert_eq!(
        search("xlsx", &parts, "KEY", &plain()),
        vec![hit("S", "A1", "KEY")]
    );
}

#[test]
fn pptx_foreign_p_inside_paragraph_keeps_text() {
    let parts = pptx(
        r#"<p:sp><p:txBody><a:p><x:p xmlns:x="urn:x"/><a:r><a:t>KEY</a:t></a:r></a:p></p:txBody></p:sp>"#,
    );
    assert_eq!(
        search("pptx", &parts, "KEY", &plain()),
        vec![hit("スライド1", "", "KEY")]
    );
}

#[test]
fn pptx_foreign_sp_inside_shape_keeps_master_text() {
    let tree = r#"<p:sp><x:sp xmlns:x="urn:x"/><p:txBody><a:p><a:r><a:t>KEY</a:t></a:r></a:p></p:txBody></p:sp>"#;
    let parts = vec![(
        "ppt/slideMasters/slideMaster1.xml",
        slide_ns(PML, DML, tree),
    )];
    assert_eq!(
        search("pptx", &parts, "KEY", &plain()),
        vec![hit("スライドマスター", "", "KEY")]
    );
}

#[test]
fn ods_foreign_cell_does_not_move_column() {
    let cell =
        |inner: &str| format!("<table:table-cell>{inner}<text:p>KEY</text:p></table:table-cell>");
    // セルの中の同名要素（DP-XML-13 の退避でも列は動かない）
    let nested = ods(&format!(
        "<table:table-row>{}</table:table-row>",
        cell("<x:table-cell/>")
    ));
    assert_eq!(
        search("ods", &nested, "KEY", &plain()),
        vec![hit("S", "A1", "KEY")]
    );
    // セルと並ぶ同名要素は列に数えない
    let sibling = ods(&format!(
        "<table:table-row><x:table-cell/>{}</table:table-row>",
        cell("")
    ));
    assert_eq!(
        search("ods", &sibling, "KEY", &plain()),
        vec![hit("S", "A1", "KEY")]
    );
}

#[test]
fn ods_foreign_annotation_does_not_move_cell_text_to_comment() {
    let parts = ods(
        r#"<table:table-row><table:table-cell><text:p>K<x:annotation>E</x:annotation>Y</text:p></table:table-cell></table:table-row>"#,
    );
    assert_eq!(
        search("ods", &parts, "KEY", &plain()),
        vec![hit("S", "A1", "KEY")]
    );
}

// ─── 正規の名前空間は落とさない（元の動作を固定する） ──────────

#[test]
fn nonstandard_prefixes_for_known_namespaces_are_read() {
    let parts = vec![(
        "word/document.xml",
        format!(
            r#"<a:document xmlns:a="{WML}"><a:body><a:p><a:r><a:rPr><a:strike a:val="0"/></a:rPr><a:t>KEY</a:t></a:r></a:p></a:body></a:document>"#
        ),
    )];
    assert_eq!(
        search("docx", &parts, "KEY", &skip_strike()),
        vec![hit("本文", "段落1", "KEY")]
    );
}

#[test]
fn namespace_uri_written_with_character_reference_is_read() {
    let ns = WML.replace("main", "m&#97;in");
    let parts = docx_ns(
        &ns,
        r#"<w:p><w:r><w:rPr><w:strike w:val="0"/></w:rPr><w:t>KEY</w:t></w:r></w:p>"#,
    );
    assert_eq!(
        search("docx", &parts, "KEY", &skip_strike()),
        vec![hit("本文", "段落1", "KEY")]
    );
}

#[test]
fn strict_namespaces_are_read() {
    let parts = docx_ns(
        WML_STRICT,
        r#"<w:p><w:r><w:rPr><w:strike w:val="0"/></w:rPr><w:t>KEY</w:t></w:r></w:p>"#,
    );
    assert_eq!(
        search("docx", &parts, "KEY", &skip_strike()),
        vec![hit("本文", "段落1", "KEY")]
    );

    let row = format!(
        r#"<row r="1">{}</row>"#,
        inline_cell(r#" r="A1" t="inlineStr""#, "KEY")
    );
    let parts = xlsx_book(SML_STRICT, REL_STRICT, ONE_SHEET, &[&row], "");
    assert_eq!(
        search("xlsx", &parts, "KEY", &plain()),
        vec![hit("S", "A1", "KEY")]
    );

    let tree = r#"<p:sp><p:txBody><a:p><a:r><a:t>KEY</a:t></a:r></a:p></p:txBody></p:sp>"#;
    let parts = vec![(
        "ppt/slides/slide1.xml",
        slide_ns(PML_STRICT, DML_STRICT, tree),
    )];
    assert_eq!(
        search("pptx", &parts, "KEY", &plain()),
        vec![hit("スライド1", "", "KEY")]
    );
}

#[test]
fn elements_and_attributes_with_undeclared_prefix_are_read() {
    let parts = vec![(
        "word/document.xml",
        r#"<w:document><w:body><w:p><w:r><w:rPr><w:strike w:val="0"/></w:rPr><w:t>KEY</w:t></w:r></w:p></w:body></w:document>"#.to_string(),
    )];
    assert_eq!(
        search("docx", &parts, "KEY", &skip_strike()),
        vec![hit("本文", "段落1", "KEY")]
    );
}

// ─── 名前空間の解決のエラーと深さ ──────────────────────────────

#[test]
fn too_many_namespace_bindings_are_reported() {
    let decls: String = (0..200)
        .map(|i| format!(r#" xmlns:n{i}="urn:n{i}""#))
        .collect();
    let parts = docx(&format!(
        r#"<w:p><w:r><w:t>KEY</w:t></w:r></w:p><w:p{decls}/>"#
    ));
    let (hits, warnings) = try_search("docx", &parts, "KEY", &plain());
    assert_eq!(hits, vec![hit("本文", "段落1", "KEY")]);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("word/document.xml"), "{warnings:?}");
}

#[test]
fn foreign_elements_count_toward_depth_limit() {
    let deep = "<x:a>".repeat(10_001) + &"</x:a>".repeat(10_001);
    let parts = docx(&format!(
        r#"<w:p><w:r><w:t>KEY</w:t></w:r></w:p><x:r xmlns:x="urn:x">{deep}</x:r>"#
    ));
    let (hits, warnings) = try_search("docx", &parts, "KEY", &plain());
    assert_eq!(hits, vec![hit("本文", "段落1", "KEY")]);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("入れ子"), "{warnings:?}");
}

// ─── 行とセルの番号がない xlsx ──────────────────────────────────

#[test]
fn xlsx_rows_and_cells_without_reference_are_numbered_in_order() {
    let rows = [
        format!("<row>{}</row>", inline_cell(r#" t="inlineStr""#, "KEY1")),
        format!(
            r#"<row r="5">{}{}</row>"#,
            inline_cell(r#" r="C5" t="inlineStr""#, "KEY2"),
            inline_cell(r#" t="inlineStr""#, "KEY3")
        ),
        format!(
            r#"<row r="abc">{}{}</row>"#,
            inline_cell(r#" r="??" t="inlineStr""#, "KEY4"),
            inline_cell(r#" t="inlineStr""#, "KEY5")
        ),
    ]
    .concat();
    assert_eq!(
        search("xlsx", &xlsx_rows(&rows), "KEY", &plain()),
        vec![
            hit("S", "A1", "KEY1"),
            hit("S", "C5", "KEY2"),
            hit("S", "D5", "KEY3"),
            hit("S", "A6", "KEY4"),
            hit("S", "B6", "KEY5"),
        ]
    );
}

#[test]
fn xlsx_hidden_row_without_number_does_not_hide_next_row() {
    let rows = format!(
        r#"<row hidden="1">{}</row><row>{}</row>"#,
        inline_cell("", "HIDDEN"),
        inline_cell(r#" t="inlineStr""#, "KEY")
    );
    let parts = xlsx_rows(&rows);
    assert_eq!(
        search("xlsx", &parts, "KEY", &exclude_hidden()),
        vec![hit("S", "A2", "KEY")]
    );
    assert_eq!(search("xlsx", &parts, "HIDDEN", &exclude_hidden()), vec![]);
}

#[test]
fn xlsx_hidden_column_applies_to_cells_without_reference() {
    let mut parts = xlsx_rows("");
    parts[2].1 = format!(
        r#"<worksheet xmlns="{SML}"><cols><col min="2" max="2" hidden="1"/></cols><sheetData><row>{}{}</row></sheetData></worksheet>"#,
        inline_cell(r#" t="inlineStr""#, "KEY1"),
        inline_cell(r#" t="inlineStr""#, "KEY2")
    );
    assert_eq!(
        search("xlsx", &parts, "KEY", &exclude_hidden()),
        vec![hit("S", "A1", "KEY1")]
    );
}

#[test]
fn xlsx_formula_without_reference_uses_computed_location() {
    let parts = xlsx_rows(r#"<row r="3"><c><v>1</v></c><c><f>KEY()</f><v>2</v></c></row>"#);
    let criteria = SearchCriteria {
        include_formulas: true,
        ..Default::default()
    };
    let hits = search("xlsx", &parts, "KEY", &criteria);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].1, "B3");
}

#[test]
fn xlsx_huge_row_and_column_numbers_do_not_overflow() {
    let rows = format!(
        r#"<row r="4294967295">{}{}</row><row>{}</row>"#,
        inline_cell(r#" r="ZZZZZZZZZZ1" t="inlineStr""#, "KEY1"),
        inline_cell(r#" t="inlineStr""#, "KEY2"),
        inline_cell(r#" t="inlineStr""#, "KEY3")
    );
    let hits = search("xlsx", &xlsx_rows(&rows), "KEY", &exclude_hidden());
    assert_eq!(hits.len(), 3, "{hits:?}");
    assert_eq!(hits[2].1, "A4294967295");
}

// ─── シート名が空の xlsx ────────────────────────────────────────

#[test]
fn xlsx_sheet_with_empty_name_is_searched() {
    let sheets =
        r#"<sheet name="" sheetId="1" r:id="rId1"/><sheet name="" sheetId="2" r:id="rId2"/>"#;
    let row = |text: &str| {
        format!(
            r#"<row r="1">{}</row>"#,
            inline_cell(r#" r="A1" t="inlineStr""#, text)
        )
    };
    let (first, second) = (row("KEY1"), row("KEY2"));
    let parts = xlsx_book(SML, REL, sheets, &[&first, &second], "");
    assert_eq!(
        search("xlsx", &parts, "KEY", &plain()),
        vec![hit("シート1", "A1", "KEY1"), hit("シート2", "A1", "KEY2")]
    );
    // 代わりに表示する名前は、シート名の検索の対象にしない
    assert_eq!(search("xlsx", &parts, "シート", &plain()), vec![]);
}

#[test]
fn xlsx_hidden_sheet_with_empty_name_is_excluded() {
    let sheets = r#"<sheet name="" sheetId="1" state="hidden" r:id="rId1"/><sheet name="" sheetId="2" r:id="rId2"/>"#;
    let row = format!(
        r#"<row r="1">{}</row>"#,
        inline_cell(r#" r="A1" t="inlineStr""#, "KEY")
    );
    let parts = xlsx_book(SML, REL, sheets, &[&row, &row], "");
    assert_eq!(
        search("xlsx", &parts, "KEY", &exclude_hidden()),
        vec![hit("シート2", "A1", "KEY")]
    );
}

#[test]
fn xlsx_defined_name_local_to_unnamed_sheet_shows_its_number() {
    let sheets =
        r#"<sheet name="" sheetId="1" r:id="rId1"/><sheet name="B" sheetId="2" r:id="rId2"/>"#;
    let mut parts = xlsx_book(SML, REL, sheets, &["", ""], "");
    parts[0].1 = parts[0].1.replace(
        "</sheets>",
        r#"</sheets><definedNames><definedName name="KEY" localSheetId="0">A1</definedName></definedNames>"#,
    );
    let criteria = SearchCriteria {
        include_formulas: true,
        ..Default::default()
    };
    assert_eq!(
        search("xlsx", &parts, "KEY", &criteria),
        vec![hit("シート1", "A1", "KEY")]
    );
}

#[test]
fn ods_sheet_with_empty_name_is_searched() {
    let parts = odf(
        "spreadsheet",
        r#"<table:table table:name=""><table:table-row><table:table-cell><text:p>KEY</text:p></table:table-cell></table:table-row></table:table>"#,
    );
    assert_eq!(
        search("ods", &parts, "KEY", &plain()),
        vec![hit("", "A1", "KEY")]
    );
}

// ─── ルビの中の数式の書式 ───────────────────────────────────────

#[test]
fn docx_math_control_format_in_ruby_does_not_strike_outer_run() {
    let parts = docx(
        r#"<w:p><w:r><w:ruby><w:rubyBase><m:oMath><m:f><m:fPr><m:ctrlPr><w:rPr><w:strike/></w:rPr></m:ctrlPr></m:fPr></m:f></m:oMath></w:rubyBase></w:ruby><w:t>KEY</w:t></w:r></w:p>"#,
    );
    assert_eq!(
        search("docx", &parts, "KEY", &skip_strike()),
        vec![hit("本文", "段落1", "KEY")]
    );
}

/// 番地の形でない `r` は、番号のないセルと同じに扱う
#[test]
fn xlsx_malformed_cell_reference_is_numbered_in_order() {
    for reference in ["5", "B", "B3x", "", "3B"] {
        let row = format!(
            r#"<row r="7">{}</row>"#,
            inline_cell(&format!(r#" r="{reference}" t="inlineStr""#), "KEY")
        );
        assert_eq!(
            search("xlsx", &xlsx_rows(&row), "KEY", &plain()),
            [hit("S", "A7", "KEY")],
            "{reference}"
        );
    }
}

/// シート名は検索の対象で、名前が空のシートに付けた代わりの名前は対象にしない
#[test]
fn xlsx_sheet_name_is_searched_but_substitute_name_is_not() {
    let sheets = r#"<sheet name="" sheetId="1" r:id="rId1"/><sheet name="シート名KEY" sheetId="2" r:id="rId2"/>"#;
    let parts = xlsx_book(SML, REL, sheets, &["", ""], "");
    assert_eq!(
        search("xlsx", &parts, "シート", &plain()),
        [hit("シート名KEY", "(シート名)", "シート名KEY")]
    );
}

// ─── 親子関係のおかしい要素（DP-XML-14） ────────────────────────

const DC: &str = "http://purl.org/dc/elements/1.1/";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

/// 根に足す属性。`x` は扱わない名前空間で、`mc:Ignorable` に挙げる
fn ignorable() -> String {
    format!(r#"xmlns:mc="{MC}" xmlns:x="urn:x" mc:Ignorable="x""#)
}

/// 各パートの根の要素に属性を足す
fn with_root_attrs(mut parts: Parts, attrs: &str) -> Parts {
    for (_, xml) in &mut parts {
        let end = xml.find('>').expect("根の開始タグがある");
        xml.insert_str(end, &format!(" {attrs}"));
    }
    parts
}

/// `x` を扱わない名前空間として宣言する。`mc:Ignorable` の有無で結果は変わらないので、
/// 両方で確かめる
fn both_ways(parts: Parts) -> [Parts; 2] {
    [
        with_root_attrs(parts.clone(), r#"xmlns:x="urn:x""#),
        with_root_attrs(parts, &ignorable()),
    ]
}

const KEY_CELL: &str = r#"<c r="A1" t="inlineStr"><is><t>KEY</t></is></c>"#;

/// `x:z` などで包んだ行・セル・値の要素が中にあっても、KEY を含むセルはヒットする
#[test]
fn xlsx_misplaced_elements_do_not_hide_cell() {
    let is = "<is><t>KEY</t></is>";
    let inline =
        |inner: &str| format!(r#"<row r="1"><c r="A1" t="inlineStr">{inner}{is}</c></row>"#);
    let cases = [
        inline("<x:z><c/></x:z>"),
        inline(r#"<x:z><c xmlns=""/></x:z>"#),
        inline("<q:c/>"),
        inline("<c/>"),
        format!(r#"<row r="1"><x:z><row r="1" hidden="1"/></x:z>{KEY_CELL}</row>"#),
        format!(r#"<row r="1"><row r="1" hidden="1"/>{KEY_CELL}</row>"#),
        // `extLst` の中
        format!(
            r#"<row r="1"><c r="A1" t="inlineStr">{is}<extLst><ext uri="u"><c/></ext></extLst></c></row>"#
        ),
        inline(r#"<extLst><ext uri="u"><row r="1" hidden="1"/></ext></extLst>"#),
        // `mc:AlternateContent` の中
        inline(&format!(
            r#"<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice Requires="x"><c/></mc:Choice></mc:AlternateContent>"#
        )),
        // 追跡している要素を 1 つ挟む
        inline(r#"<si><c t="s"/></si>"#),
        inline(r#"<comment><c t="s"/></comment>"#),
        inline(r#"<definedName><c t="s"/></definedName>"#),
        inline(r#"<dataValidation><c t="s"/></dataValidation>"#),
        inline(r#"<conditionalFormatting><c t="s"/></conditionalFormatting>"#),
        inline(r#"<font><c t="s"/></font>"#),
        inline("<is><t>K<x:z><t/></x:z>EY</t></is>").replace(is, ""),
        inline("<is><t>K<rPr><t/></rPr>EY</t></is>").replace(is, ""),
    ];
    for rows in cases {
        for parts in both_ways(xlsx_rows(&rows)) {
            assert_eq!(
                search("xlsx", &parts, "KEY", &exclude_hidden()),
                vec![hit("S", "A1", "KEY")],
                "{rows}"
            );
        }
    }
}

/// 値の中の `<v>`・`<is>` は、外側の値を作り直さない
#[test]
fn xlsx_misplaced_value_does_not_replace_cell_value() {
    for row in [
        r#"<c r="A1" t="str"><v>K<x:z><v/></x:z>EY</v></c>"#,
        r#"<c r="A1" t="str"><v>K<x:z><is/></x:z>EY</v></c>"#,
        r#"<c r="A1" t="str"><v>K<x:z><t/></x:z>EY</v></c>"#,
        r#"<c r="A1" t="str"><v>K<x:z>9</x:z>EY</v></c>"#,
    ] {
        for parts in both_ways(xlsx_rows(&format!(r#"<row r="1">{row}</row>"#))) {
            assert_eq!(
                search("xlsx", &parts, "KEY", &plain()),
                vec![hit("S", "A1", "KEY")],
                "{row}"
            );
        }
    }
}

#[test]
fn xlsx_misplaced_formula_does_not_replace_formula() {
    let criteria = SearchCriteria {
        include_formulas: true,
        ..Default::default()
    };
    for inner in [
        "<x:z><f/></x:z>",
        "<x:z><v/></x:z>",
        "<x:z><t/></x:z>",
        "<x:z><is/></x:z>",
    ] {
        let row = format!(r#"<row r="1"><c r="A1"><f>KE{inner}Y()</f></c></row>"#);
        for parts in both_ways(xlsx_rows(&row)) {
            assert_eq!(
                search("xlsx", &parts, "KEY", &criteria),
                vec![hit("S", "A1", "KEY()")],
                "{inner}"
            );
        }
    }
}

/// `<c t="inlineStr"><t>…</t></c>`（`is` なし）は今までどおり読む
#[test]
fn xlsx_inline_text_without_is_is_read() {
    let parts = xlsx_rows(r#"<row r="1"><c r="A1" t="inlineStr"><t>KEY</t></c></row>"#);
    assert_eq!(
        search("xlsx", &parts, "KEY", &plain()),
        vec![hit("S", "A1", "KEY")]
    );
}

fn shared_strings_book(sst: &str) -> Parts {
    let mut parts = xlsx_rows(r#"<row r="1"><c r="A1" t="s"><v>0</v></c></row>"#);
    parts.push((
        "xl/sharedStrings.xml",
        format!(r#"<sst xmlns="{SML}">{sst}</sst>"#),
    ));
    parts
}

#[test]
fn xlsx_misplaced_shared_string_does_not_disturb_numbering() {
    for sst in [
        "<si><x:z><si/></x:z><t>KEY</t></si>",
        "<si><si/><t>KEY</t></si>",
        "<x:z><si><t>other</t></si></x:z><si><t>KEY</t></si>",
        "<si><t>K<x:z><t/></x:z>EY</t></si>",
        "<si><t>K<x:z><si/></x:z>EY</t></si>",
    ] {
        for parts in both_ways(shared_strings_book(sst)) {
            assert_eq!(
                search("xlsx", &parts, "KEY", &plain()),
                vec![hit("S", "A1", "KEY")],
                "{sst}"
            );
        }
    }
}

/// 文字列の run の書式を、扱わない名前空間の要素の中や、`rPr` の外から変えない
#[test]
fn xlsx_misplaced_format_does_not_strike_shared_string() {
    for sst in [
        "<si><r><rPr><x:z><strike/></x:z></rPr><t>KEY</t></r></si>",
        "<si><r><x:z><rPr><strike/></rPr></x:z><t>KEY</t></r></si>",
    ] {
        for parts in both_ways(shared_strings_book(sst)) {
            assert_eq!(
                search("xlsx", &parts, "KEY", &skip_strike()),
                vec![hit("S", "A1", "KEY")],
                "{sst}"
            );
        }
    }
    // 正規の取り消し線は効く
    let parts = shared_strings_book("<si><r><rPr><strike/></rPr><t>KEY</t></r></si>");
    assert_eq!(search("xlsx", &parts, "KEY", &skip_strike()), vec![]);
}

fn styled_book(styles: &str) -> Parts {
    let mut parts =
        xlsx_rows(r#"<row r="1"><c r="A1" s="0" t="inlineStr"><is><t>KEY</t></is></c></row>"#);
    parts.push((
        "xl/styles.xml",
        format!(r#"<styleSheet xmlns="{SML}">{styles}</styleSheet>"#),
    ));
    parts
}

#[test]
fn xlsx_misplaced_styles_do_not_strike_cell() {
    let fonts = "<fonts><font/><font><strike/></font></fonts>";
    let xfs = r#"<cellXfs><xf fontId="0"/><xf fontId="1"/></cellXfs>"#;
    for styles in [
        format!("<fonts><font><x:z><strike/></x:z></font></fonts>{xfs}"),
        format!("<fonts><font><x:z><font/></x:z></font></fonts>{xfs}"),
        format!("<fonts><font/><x:z><fonts><font><strike/></font></fonts></x:z></fonts>{xfs}"),
        format!("<fonts><x:z><font><strike/></font></x:z><font/></fonts>{xfs}"),
        format!(r#"{fonts}<x:z><cellXfs><xf fontId="1"/></cellXfs></x:z>{xfs}"#),
        format!(r#"{fonts}<cellXfs><x:z><xf fontId="1"/></x:z><xf fontId="0"/></cellXfs>"#),
    ] {
        for parts in both_ways(styled_book(&styles)) {
            assert_eq!(
                search("xlsx", &parts, "KEY", &skip_strike()),
                vec![hit("S", "A1", "KEY")],
                "{styles}"
            );
        }
    }
    let parts = styled_book(&format!(r#"{fonts}<cellXfs><xf fontId="1"/></cellXfs>"#));
    assert_eq!(search("xlsx", &parts, "KEY", &skip_strike()), vec![]);
}

#[test]
fn xlsx_misplaced_number_format_does_not_change_date() {
    let book = |formats: &str| {
        let mut parts = xlsx_rows(r#"<row r="1"><c r="A1" s="0"><v>45000</v></c></row>"#);
        parts.push((
            "xl/styles.xml",
            format!(
                r#"<styleSheet xmlns="{SML}">{formats}<cellXfs><xf numFmtId="200"/></cellXfs></styleSheet>"#
            ),
        ));
        parts
    };
    let date = r#"<numFmt numFmtId="200" formatCode="yyyy/mm/dd"/>"#;
    let number = r#"<numFmt numFmtId="200" formatCode="0.00"/>"#;
    for formats in [
        format!("<numFmts>{date}<x:z>{number}</x:z></numFmts>"),
        format!("<numFmts>{date}</numFmts><x:z><numFmts>{number}</numFmts></x:z>"),
        format!("<numFmts><x:z><numFmts/></x:z>{date}</numFmts>"),
    ] {
        for parts in both_ways(book(&formats)) {
            let hits = search("xlsx", &parts, "2023/03/15", &plain());
            assert_eq!(hits.len(), 1, "{formats}: {hits:?}");
        }
    }
}

/// シートの `sheetData` の後ろに `after` を置く
fn sheet_with(after: &str) -> Parts {
    let mut parts = xlsx_rows("");
    parts[2].1 = format!(r#"<worksheet xmlns="{SML}"><sheetData/>{after}</worksheet>"#);
    parts
}

fn with_formulas() -> SearchCriteria {
    SearchCriteria {
        include_formulas: true,
        ..Default::default()
    }
}

#[test]
fn xlsx_misplaced_rule_elements_do_not_drop_rule_formulas() {
    let cf = |inner: &str| {
        format!(
            r#"<conditionalFormatting sqref="B1"><cfRule>{inner}</cfRule></conditionalFormatting>"#
        )
    };
    let dv = |inner: &str| {
        format!(
            r#"<dataValidations><dataValidation sqref="B1">{inner}</dataValidation></dataValidations>"#
        )
    };
    for after in [
        cf("<formula>KE<x:z><formula/></x:z>Y</formula>"),
        cf("<formula>KEY</formula><x:z><cfRule/></x:z>"),
        cf("<formula>KEY</formula><x:z><conditionalFormatting/></x:z>"),
        dv("<formula1>KE<x:z><formula1/></x:z>Y</formula1>"),
        dv("<formula1>KE<x:z><formula2/></x:z>Y</formula1>"),
        dv("<formula1>KEY</formula1><x:z><dataValidation/></x:z>"),
    ] {
        for parts in both_ways(sheet_with(&after)) {
            assert_eq!(
                search("xlsx", &parts, "KEY", &with_formulas()),
                vec![hit("S", "B1", "KEY")],
                "{after}"
            );
        }
    }
}

/// `ext` の中にある x14 の入力規則は読む
#[test]
fn xlsx_extension_data_validation_is_read() {
    let parts = sheet_with(
        r#"<extLst><ext uri="u" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:dataValidations><x14:dataValidation><x14:formula1><xm:f xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main">KEY!A1</xm:f></x14:formula1></x14:dataValidation></x14:dataValidations></ext></extLst>"#,
    );
    assert_eq!(
        search("xlsx", &parts, "KEY", &with_formulas()),
        vec![hit("S", "", "KEY!A1")]
    );
}

#[test]
fn xlsx_misplaced_header_does_not_cut_header_text() {
    for inner in ["<x:z><oddHeader/></x:z>", "<x:z><evenFooter/></x:z>"] {
        let parts = sheet_with(&format!(
            "<headerFooter><oddHeader>KE{inner}Y</oddHeader></headerFooter>"
        ));
        for parts in both_ways(parts) {
            let hits = search("xlsx", &parts, "KEY", &plain());
            assert_eq!(hits.len(), 1, "{inner}: {hits:?}");
            assert_eq!(hits[0].2, "KEY", "{inner}");
        }
    }
}

#[test]
fn xlsx_misplaced_defined_name_does_not_drop_name() {
    let mut parts = xlsx_rows("");
    parts[0].1 = parts[0].1.replace(
        "</sheets>",
        r#"</sheets><definedNames><definedName name="KEY">A<x:z><definedName/></x:z>1</definedName></definedNames>"#,
    );
    for parts in both_ways(parts) {
        assert_eq!(search("xlsx", &parts, "KEY", &with_formulas()).len(), 1);
    }
}

#[test]
fn xlsx_misplaced_comment_does_not_drop_comment_text() {
    let comments = format!(
        r#"<comments xmlns="{SML}"><commentList><comment ref="A1"><text><r><t>K</t></r><x:z><comment/></x:z><r><t>E<x:z><t/></x:z>Y</t></r></text></comment></commentList></comments>"#
    );
    let mut parts = xlsx_rows("");
    parts.push((
        "xl/worksheets/_rels/sheet1.xml.rels",
        format!(
            r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Type="x/comments" Target="../comments1.xml"/></Relationships>"#
        ),
    ));
    parts.push(("xl/comments1.xml", comments));
    let x = r#"xmlns:x="urn:x""#;
    parts[3].1 = parts[3].1.replace("<comments ", &format!("<comments {x} "));
    assert_eq!(
        search("xlsx", &parts, "KEY", &plain()),
        vec![hit("S", "A1", "KEY")]
    );
}

#[test]
fn docx_misplaced_elements_do_not_drop_text() {
    let run = |inner: &str| format!("<w:p><w:r>{inner}</w:r></w:p>");
    let cases = [
        run("<w:t>K<x:z><w:t>zz</w:t></x:z>EY</w:t>"),
        run("<w:t>K<w:t/>EY</w:t>"),
        run("<w:t>K<w:instrText/>EY</w:t>"),
        run("<w:t>K<w:r><w:t/></w:r>EY</w:t>"),
        run("<w:t>K<w:rPr><w:t/></w:rPr>EY</w:t>"),
        run("<w:t>K<x:z>zz</x:z>EY</w:t>"),
        // CDATA と実体参照・文字参照も渡さない
        run("<w:t>K<x:z><![CDATA[zz]]>&amp;&#65;</x:z>EY</w:t>"),
        run("<w:t>K<x:z><x:z/><x:z>a</x:z>b</x:z>EY</w:t>"),
        run(r#"<w:t>K<y:z xmlns:y="urn:x">zz</y:z>EY</w:t>"#),
        run(r#"<w:t>K<z xmlns="urn:x">zz</z>EY</w:t>"#),
    ];
    for body in cases {
        for parts in both_ways(docx(&body)) {
            assert_eq!(
                search("docx", &parts, "KEY", &plain()),
                vec![hit("本文", "段落1", "KEY")],
                "{body}"
            );
        }
    }
}

/// 文字の要素は子要素を持たないので、中の要素は、どの名前空間のものでも文字ごと落とす
#[test]
fn element_inside_text_does_not_change_text() {
    const CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
    for ns in [DC, PKG_REL, CHART, MATH, MC, DML] {
        let inner = format!(r#"K<n:z xmlns:n="{ns}">z<n:y>z</n:y></n:z>EY"#);
        assert_eq!(
            search(
                "docx",
                &docx(&format!("<w:p><w:r><w:t>{inner}</w:t></w:r></w:p>")),
                "KEY",
                &plain()
            ),
            vec![hit("本文", "段落1", "KEY")],
            "{ns}"
        );
        for cell in [
            format!(r#"<c r="A1" t="inlineStr"><is><t>{inner}</t></is></c>"#),
            format!(r#"<c r="A1" t="str"><v>{inner}</v></c>"#),
        ] {
            assert_eq!(
                search(
                    "xlsx",
                    &xlsx_rows(&format!(r#"<row r="1">{cell}</row>"#)),
                    "KEY",
                    &plain()
                ),
                vec![hit("S", "A1", "KEY")],
                "{cell}"
            );
        }
        let slide = pptx(&shape(&format!("<a:p><a:r><a:t>{inner}</a:t></a:r></a:p>")));
        let values: Vec<_> = search("pptx", &slide, "KEY", &plain())
            .into_iter()
            .map(|(_, _, value)| value)
            .collect();
        assert_eq!(values, ["KEY"], "{ns}");
    }
}

/// rels・docProps の名前空間の要素は、本文のパートでは読まない
#[test]
fn package_namespace_element_between_text_is_not_read() {
    for ns in [DC, PKG_REL] {
        let body = format!(
            r#"<w:p><w:r><w:t>K</w:t><n:t xmlns:n="{ns}">zz</n:t><w:t>EY</w:t></w:r></w:p>"#
        );
        assert_eq!(
            search("docx", &docx(&body), "KEY", &plain()),
            vec![hit("本文", "段落1", "KEY")],
            "{ns}"
        );
    }
}

/// セルの中で、扱わない名前空間の要素か `ext` に包んだ `<f>` は、セルの数式を作り直さない
#[test]
fn xlsx_wrapped_formula_inside_cell_does_not_replace_formula() {
    for wrapped in [
        "<x:z><f>q</f></x:z>",
        r#"<extLst><ext uri="u"><f>q</f></ext></extLst>"#,
    ] {
        let rows = format!(r#"<row r="1"><c r="A1"><f>KEY()</f>{wrapped}<v>1</v></c></row>"#);
        for parts in both_ways(xlsx_rows(&rows)) {
            assert_eq!(
                search("xlsx", &parts, "KEY", &with_formulas()),
                vec![hit("S", "A1", "KEY()")],
                "{wrapped}"
            );
        }
    }
}

#[test]
fn docx_misplaced_format_does_not_strike_or_hide_run() {
    for format in ["strike", "vanish"] {
        let cases = [
            format!("<w:rPr><x:z><w:{format}/></x:z></w:rPr>"),
            format!("<x:z><w:rPr><w:{format}/></w:rPr></x:z>"),
            format!(r#"<w:rPr><w:extLst><w:ext uri="u"><w:{format}/></w:ext></w:extLst></w:rPr>"#),
        ];
        for inner in cases {
            let body = format!("<w:p><w:r>{inner}<w:t>KEY</w:t></w:r></w:p>");
            let criteria = SearchCriteria {
                skip_strikethrough: true,
                exclude_hidden: true,
                ..Default::default()
            };
            for parts in both_ways(docx(&body)) {
                assert_eq!(
                    search("docx", &parts, "KEY", &criteria),
                    vec![hit("本文", "段落1", "KEY")],
                    "{inner}"
                );
            }
        }
    }
}

fn para(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

#[test]
fn docx_misplaced_table_elements_keep_cell_text_and_position() {
    let table = |first: &str, between: &str| {
        format!(
            "<w:tbl><w:tr><w:tc>{}{first}</w:tc>{between}<w:tc>{}</w:tc></w:tr></w:tbl>",
            para("KEY1"),
            para("KEY2")
        )
    };
    let cases = [
        table("<x:z><w:tc/></x:z>", ""),
        table("<w:tc/>", ""),
        table("<w:tr><w:tc/></w:tr>", ""),
        table("<w:r><w:tc/></w:r>", ""),
        table("<x:z><w:tbl/></x:z>", "<x:z><w:tr/></x:z>"),
        table("", "<x:z><w:tr/></x:z>"),
        table("<w:tr/>", ""),
    ];
    for body in cases {
        for parts in both_ways(docx(&body)) {
            assert_eq!(
                search("docx", &parts, "KEY", &plain()),
                vec![
                    hit("本文", "表1[行1列1]", "KEY1"),
                    hit("本文", "表1[行1列2]", "KEY2"),
                ],
                "{body}"
            );
        }
    }
}

#[test]
fn docx_misplaced_comment_does_not_drop_comment_text() {
    let body = "<w:comment><w:p><w:r><w:t>KE</w:t></w:r><w:r><x:z><w:comment/></x:z><w:t>Y</w:t></w:r></w:p></w:comment>";
    let mut parts = docx(&para("other"));
    parts.push((
        "word/comments.xml",
        format!(r#"<w:comments xmlns:w="{WML}" xmlns:x="urn:x">{body}</w:comments>"#),
    ));
    let hits = search("docx", &parts, "KEY", &plain());
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].2, "KEY");
}

fn shape(paragraph: &str) -> String {
    format!("<p:sp><p:txBody>{paragraph}</p:txBody></p:sp>")
}

#[test]
fn pptx_misplaced_elements_do_not_drop_paragraph_text() {
    let run = "<a:r><a:t>KEY</a:t></a:r>";
    let cases = [
        format!("<a:p><x:z><a:p/></x:z>{run}</a:p>"),
        format!("<a:p><a:p/>{run}</a:p>"),
        // `extLst` の中
        r#"<a:p><a:r><a:rPr><a:extLst><a:ext uri="u"><a:p/></a:ext></a:extLst></a:rPr><a:t>KEY</a:t></a:r></a:p>"#.to_string(),
        "<a:p><a:r><a:t>K<x:z><a:t/></x:z>EY</a:t></a:r></a:p>".to_string(),
        "<a:p><a:r><a:t>K<a:r><a:t/></a:r>EY</a:t></a:r></a:p>".to_string(),
        "<a:p><a:r><a:t>K<a:p/>EY</a:t></a:r></a:p>".to_string(),
        "<a:p><a:r><a:t>K<a:rPr><a:p/></a:rPr>EY</a:t></a:r></a:p>".to_string(),
        "<a:p><a:r><a:rPr><a:p/></a:rPr><a:t>KEY</a:t></a:r></a:p>".to_string(),
    ];
    for paragraph in cases {
        for parts in both_ways(pptx(&shape(&paragraph))) {
            assert_eq!(
                search("pptx", &parts, "KEY", &plain()),
                vec![hit("スライド1", "", "KEY")],
                "{paragraph}"
            );
        }
    }
}

#[test]
fn pptx_misplaced_run_properties_do_not_strike_run() {
    for inner in [
        r#"<x:z><a:rPr strike="sngStrike"/></x:z>"#,
        r#"<a:rPr/><x:z><a:rPr strike="sngStrike"/></x:z>"#,
    ] {
        let paragraph = format!("<a:p><a:r>{inner}<a:t>KEY</a:t></a:r></a:p>");
        for parts in both_ways(pptx(&shape(&paragraph))) {
            assert_eq!(
                search("pptx", &parts, "KEY", &skip_strike()),
                vec![hit("スライド1", "", "KEY")],
                "{inner}"
            );
        }
    }
}

#[test]
fn pptx_misplaced_comment_text_does_not_drop_comment() {
    for inner in ["<x:z><p:text/></x:z>", "<x:z><a:t/></x:z>"] {
        let mut parts = pptx("");
        parts.push((
            "ppt/slides/_rels/slide1.xml.rels",
            format!(
                r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Type="x/comments" Target="../comments/comment1.xml"/></Relationships>"#
            ),
        ));
        let body = if inner.contains("p:text") {
            format!("<p:text>KE{inner}Y</p:text>")
        } else {
            format!("<a:p><a:r><a:t>KE{inner}Y</a:t></a:r></a:p>")
        };
        parts.push((
            "ppt/comments/comment1.xml",
            format!(
                r#"<p:cmLst xmlns:p="{PML}" xmlns:a="{DML}" xmlns:x="urn:x"><p:cm>{body}</p:cm></p:cmLst>"#
            ),
        ));
        let hits = search("pptx", &parts, "KEY", &plain());
        assert_eq!(hits.len(), 1, "{inner}: {hits:?}");
        assert_eq!(hits[0].2, "KEY", "{inner}");
    }
}

/// 3 形式のパートに、共通の名前空間や ODF の要素・属性を混ぜる
#[test]
fn elements_of_other_namespaces_do_not_hide_content() {
    const ODF_TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
    const CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
    let declare = |ns: &str| format!(r#"xmlns:o="{ns}""#);
    let cell = r#"<row r="1"><c r="A1" t="inlineStr"><o:c/><is><t>KEY</t></is></c></row>"#;
    for ns in [
        ODF_TABLE,
        CHART,
        MATH,
        PKG_REL,
        "http://purl.org/dc/elements/1.1/",
    ] {
        let parts = with_root_attrs(xlsx_rows(cell), &declare(ns));
        assert_eq!(
            search("xlsx", &parts, "KEY", &plain()),
            vec![hit("S", "A1", "KEY")],
            "{ns}"
        );
    }
    let odf_attrs = declare(ODF_TABLE);
    for row in [
        r#"<row r="1"><c r="A1" t="inlineStr" o:t="n"><is><t>KEY</t></is></c></row>"#.to_string(),
        format!(r#"<row r="1" o:hidden="1">{KEY_CELL}</row>"#),
    ] {
        let parts = with_root_attrs(xlsx_rows(&row), &odf_attrs);
        assert_eq!(
            search("xlsx", &parts, "KEY", &exclude_hidden()),
            vec![hit("S", "A1", "KEY")],
            "{row}"
        );
    }
    for body in [
        "<w:p><w:r><w:t>K<o:t/>EY</w:t></w:r></w:p>".to_string(),
        "<w:p><w:r><w:t>K<o:x>zz</o:x>EY</w:t></w:r></w:p>".to_string(),
    ] {
        let parts = with_root_attrs(docx(&body), &odf_attrs);
        assert_eq!(
            search("docx", &parts, "KEY", &plain()),
            vec![hit("本文", "段落1", "KEY")],
            "{body}"
        );
    }
    let tr = "<w:tbl><w:tr><o:tr/><w:tc><w:p><w:r><w:t>KEY</w:t></w:r></w:p></w:tc></w:tr></w:tbl>";
    assert_eq!(
        search(
            "docx",
            &with_root_attrs(docx(tr), &odf_attrs),
            "KEY",
            &plain()
        ),
        vec![hit("本文", "表1[行1列1]", "KEY")]
    );
    let paragraph = shape("<a:p><o:p/><a:r><a:t>KEY</a:t></a:r></a:p>");
    assert_eq!(
        search(
            "pptx",
            &with_root_attrs(pptx(&paragraph), &odf_attrs),
            "KEY",
            &plain()
        ),
        vec![hit("スライド1", "", "KEY")]
    );
}

/// Office が表示する要素は、`mc:Ignorable` に挙げられていても中身を読む
#[test]
fn contents_of_foreign_elements_are_read() {
    let body = format!(
        "<x:keep>{}</x:keep><y:any>{}<x:drop>{}</x:drop></y:any>",
        para("KEY1"),
        para("KEY2"),
        para("KEY3")
    );
    let attrs = format!(
        r#"xmlns:mc="{MC}" xmlns:x="urn:x" xmlns:y="urn:y" mc:Ignorable="x y" mc:ProcessContent="x:keep y:*""#
    );
    assert_eq!(
        search(
            "docx",
            &with_root_attrs(docx(&body), &attrs),
            "KEY",
            &plain()
        ),
        vec![
            hit("本文", "段落1", "KEY1"),
            hit("本文", "段落2", "KEY2"),
            hit("本文", "段落3", "KEY3"),
        ]
    );
}

const WPC: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";
const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";

/// キャンバスの中のテキストボックス。`inner` はテキストボックスの中身
fn canvas(inner: &str) -> Parts {
    let body = format!(
        r#"<w:p><w:r><w:drawing><wpc:wpc><wps:wsp xmlns:wps="{WPS}"><wps:txbx><w:txbxContent>{inner}</w:txbxContent></wps:txbx></wps:wsp></wpc:wpc></w:drawing></w:r></w:p>"#
    );
    with_root_attrs(
        docx(&body),
        &format!(r#"xmlns:mc="{MC}" xmlns:wpc="{WPC}" mc:Ignorable="wpc""#),
    )
}

#[test]
fn docx_text_and_format_in_canvas_are_read() {
    for format in ["strike", "vanish"] {
        let parts = canvas(&format!(
            "<w:p><w:r><w:rPr><w:{format}/></w:rPr><w:t>KEYGONE</w:t></w:r><w:r><w:t>KEY</w:t></w:r></w:p>"
        ));
        let criteria = SearchCriteria {
            skip_strikethrough: true,
            exclude_hidden: true,
            ..Default::default()
        };
        let hits = search("docx", &parts, "KEY", &criteria);
        assert!(!hits.is_empty(), "{format}");
        assert!(hits.iter().all(|h| h.2 == "KEY"), "{format}: {hits:?}");
    }
}

/// 表の中の表と、セルの中のテキストボックスやキャンバスの中の表は落とさない
#[test]
fn docx_nested_tables_are_read() {
    let cell = |inner: String| format!("<w:tbl><w:tr><w:tc>{inner}</w:tc></w:tr></w:tbl>");
    let nested = cell(format!(
        "{}{}{}",
        para("KEY1"),
        cell(para("KEY2")),
        para("KEY3")
    ));
    let values = |parts: &Parts| -> Vec<(String, String)> {
        search("docx", parts, "KEY", &plain())
            .into_iter()
            .map(|h| (h.1, h.2))
            .collect()
    };
    let found = values(&docx(&nested));
    for key in ["KEY1", "KEY2", "KEY3"] {
        assert!(
            found.iter().any(|(_, v)| v.contains(key)),
            "{key}: {found:?}"
        );
    }
    for wrapper in [("<wps:wsp>", "</wps:wsp>"), ("<wpc:wpc>", "</wpc:wpc>")] {
        let boxed = format!(
            "<w:p><w:r><w:drawing>{}<wps:txbx><w:txbxContent>{}</w:txbxContent></wps:txbx>{}</w:drawing></w:r></w:p>",
            wrapper.0,
            cell(para("KEY2")),
            wrapper.1
        );
        let parts = with_root_attrs(
            docx(&cell(format!("{}{boxed}{}", para("KEY1"), para("KEY3")))),
            &format!(r#"xmlns:wps="{WPS}" xmlns:wpc="{WPC}""#),
        );
        let found = values(&parts);
        for key in ["KEY1", "KEY2", "KEY3"] {
            assert!(
                found.iter().any(|(_, v)| v.contains(key)),
                "{key}: {found:?}"
            );
        }
    }
}

#[test]
fn docx_ruby_text_and_format_are_read() {
    let parts = docx(
        "<w:p><w:r><w:ruby><w:rt><w:r><w:t>YOMI</w:t></w:r></w:rt><w:rubyBase><w:r><w:rPr><w:strike/></w:rPr><w:t>GONE</w:t></w:r><w:r><w:t>KEY</w:t></w:r></w:rubyBase></w:ruby></w:r></w:p>",
    );
    let hits = search("docx", &parts, "KEY", &skip_strike());
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].2, "YOMIKEY");
}

/// SmartArt の `dgm:t` は `a:p` を持つ。`t` の中の段落として落とさない
#[test]
fn smartart_paragraphs_inside_diagram_text_are_read() {
    for diagram in [
        "http://schemas.openxmlformats.org/drawingml/2006/diagram",
        "http://purl.oclc.org/ooxml/drawingml/diagram",
    ] {
        let data = format!(
            r#"<dgm:dataModel xmlns:dgm="{diagram}" xmlns:a="{DML}"><dgm:ptLst><dgm:pt><dgm:t><a:bodyPr/><a:p><a:r><a:t>KEY</a:t></a:r></a:p></dgm:t></dgm:pt></dgm:ptLst></dgm:dataModel>"#
        );
        let mut parts = pptx("");
        parts.push((
            "ppt/slides/_rels/slide1.xml.rels",
            format!(
                r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Type="x/diagramData" Target="../diagrams/data1.xml"/></Relationships>"#
            ),
        ));
        parts.push(("ppt/diagrams/data1.xml", data.clone()));
        assert_eq!(
            search("pptx", &parts, "KEY", &plain()),
            vec![hit("スライド1", "図表", "KEY")],
            "{diagram}"
        );
        // 本文の `t` の中に `dgm:t` を挟んでも、文字は消えない
        let attack = data.replace("KEY", "K<x:z><dgm:t/></x:z>EY");
        parts.pop();
        parts.push((
            "ppt/diagrams/data1.xml",
            attack.replace("<dgm:dataModel ", r#"<dgm:dataModel xmlns:x="urn:x" "#),
        ));
        assert_eq!(
            search("pptx", &parts, "KEY", &plain()),
            vec![hit("スライド1", "図表", "KEY")],
            "{diagram}"
        );
    }
}

#[test]
fn pptx_math_inside_foreign_element_is_read() {
    let paragraph = shape(&format!(
        r#"<a:p><a14:m xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main"><m:oMath xmlns:m="{MATH}"><m:r><a:rPr/><m:t>KEY</m:t></m:r></m:oMath></a14:m></a:p>"#
    ));
    assert_eq!(
        search("pptx", &pptx(&paragraph), "KEY", &plain()),
        vec![hit("スライド1", "", "KEY")]
    );
}

#[test]
fn pptx_modern_comment_in_foreign_elements_is_read() {
    const P188: &str = "http://schemas.microsoft.com/office/powerpoint/2018/8/main";
    let mut parts = pptx("");
    parts.push((
        "ppt/slides/_rels/slide1.xml.rels",
        format!(
            r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Type="x/comments" Target="../comments/modernComment_1.xml"/></Relationships>"#
        ),
    ));
    parts.push((
        "ppt/comments/modernComment_1.xml",
        format!(
            r#"<p188:cmLst xmlns:p188="{P188}" xmlns:a="{DML}" xmlns:mc="{MC}" mc:Ignorable="p188"><p188:cm><p188:txBody><a:p><a:r><a:t>KEY</a:t></a:r></a:p></p188:txBody></p188:cm></p188:cmLst>"#
        ),
    ));
    let hits = search("pptx", &parts, "KEY", &plain());
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].2, "KEY");
}

/// 中身を持たない指定の要素でも、扱わない名前空間の要素で包んだものは読まない
#[test]
fn hiding_settings_inside_foreign_element_are_not_read() {
    // 非表示の列
    let mut parts = xlsx_rows("");
    parts[2].1 = format!(
        r#"<worksheet xmlns="{SML}" xmlns:x="urn:x"><x:z><cols><col min="1" max="1" hidden="1"/></cols></x:z><cols><x:z><col min="1" max="1" hidden="1"/></x:z></cols><sheetData><row r="1">{KEY_CELL}</row></sheetData></worksheet>"#
    );
    assert_eq!(
        search("xlsx", &parts, "KEY", &exclude_hidden()),
        vec![hit("S", "A1", "KEY")]
    );

    // 日付の基準
    let mut parts = xlsx_book(
        SML,
        REL,
        ONE_SHEET,
        &[r#"<row r="1"><c r="A1" s="0"><v>45000</v></c></row>"#],
        r#"<x:z xmlns:x="urn:x"><workbookPr date1904="1"/></x:z><workbookPr/>"#,
    );
    parts.push((
        "xl/styles.xml",
        format!(r#"<styleSheet xmlns="{SML}"><cellXfs><xf numFmtId="14"/></cellXfs></styleSheet>"#),
    ));
    assert_eq!(search("xlsx", &parts, "2023/03/15", &plain()).len(), 1);
}

/// `ext` の中にあるセクション名は読む
#[test]
fn pptx_section_name_in_extension_is_read() {
    let mut parts = pptx("");
    parts.push((
        "ppt/presentation.xml",
        format!(
            r#"<p:presentation xmlns:p="{PML}"><p:extLst><p:ext uri="u"><p14:sectionLst xmlns:p14="http://schemas.microsoft.com/office/powerpoint/2010/main"><p14:section name="KEY"/></p14:sectionLst></p:ext></p:extLst></p:presentation>"#
        ),
    ));
    assert_eq!(
        search("pptx", &parts, "KEY", &plain()),
        vec![hit("プレゼンテーション", "セクション名", "KEY")]
    );
}

#[test]
fn depth_and_namespace_errors_are_reported_inside_dropped_element() {
    let deep = "<x:a>".repeat(10_001) + &"</x:a>".repeat(10_001);
    let decls: String = (0..200)
        .map(|i| format!(r#" xmlns:n{i}="urn:n{i}""#))
        .collect();
    for (inner, expected) in [
        (deep, "入れ子"),
        (format!("<x:b{decls}/>"), "word/document.xml"),
    ] {
        let parts = with_root_attrs(
            docx(&format!("{}<w:tc><w:tc>{inner}</w:tc></w:tc>", para("KEY"))),
            r#"xmlns:x="urn:x""#,
        );
        let (hits, warnings) = try_search("docx", &parts, "KEY", &plain());
        assert_eq!(hits, vec![hit("本文", "段落1", "KEY")]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains(expected), "{warnings:?}");
    }
}

// ─── 形式の違う名前空間 ─────────────────────────────────────────

#[test]
fn xlsx_word_namespace_elements_and_attributes_are_not_read() {
    for (rows, criteria, ns) in [
        (
            r#"<row r="1"><c r="A1" t="inlineStr"><x:c/><is><t>KEY</t></is></c></row>"#.to_string(),
            plain(),
            WML,
        ),
        (
            format!(r#"<row r="1" x:hidden="1">{KEY_CELL}</row>"#),
            exclude_hidden(),
            WML,
        ),
        (
            r#"<row r="1"><c r="A1" t="inlineStr" x:t="n"><is><t>KEY</t></is></c></row>"#
                .to_string(),
            plain(),
            REL,
        ),
    ] {
        let parts = with_root_attrs(xlsx_rows(&rows), &format!(r#"xmlns:x="{ns}""#));
        assert_eq!(
            search("xlsx", &parts, "KEY", &criteria),
            vec![hit("S", "A1", "KEY")],
            "{rows}"
        );
    }
}

#[test]
fn docx_excel_namespace_element_is_not_read() {
    let parts = docx(&format!(
        r#"<w:p><w:r><w:t>K<x:t xmlns:x="{SML}"/>EY</w:t></w:r></w:p>"#
    ));
    assert_eq!(
        search("docx", &parts, "KEY", &plain()),
        vec![hit("本文", "段落1", "KEY")]
    );
}

#[test]
fn shared_part_does_not_read_format_specific_elements() {
    // 図形やグラフのように、根が 3 形式で共通の名前空間のパート
    for ns in [WML, SML, PML] {
        let chart = format!(
            r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="{DML}" xmlns:x="{ns}"><a:p><a:r><a:t>K<x:t/>EY</a:t></a:r></a:p></c:chartSpace>"#
        );
        let mut parts = docx(&para("other"));
        parts.push(("word/charts/chart1.xml", chart));
        parts.push((
            "word/_rels/document.xml.rels",
            format!(
                r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Type="x/chart" Target="charts/chart1.xml"/></Relationships>"#
            ),
        ));
        let hits = search("docx", &parts, "KEY", &plain());
        assert_eq!(hits.len(), 1, "{ns}: {hits:?}");
        assert_eq!(hits[0].2, "KEY", "{ns}");
    }
}

/// WordprocessingML の属性で接頭辞付きで読むのは `val` だけで、Word のパートに限る
#[test]
fn wordprocessing_attributes_other_than_val_in_word_are_not_read() {
    let row = r#"<row r="1"><c r="A1" t="inlineStr"><is><r><rPr><strike x:val="0"/></rPr><t>KEY</t></r></is></c></row>"#;
    let parts = with_root_attrs(xlsx_rows(row), &format!(r#"xmlns:x="{WML}""#));
    assert_eq!(search("xlsx", &parts, "KEY", &skip_strike()), vec![]);

    let parts = docx(
        r#"<w:p><w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><wp:docPr id="1" name="KEY" w:hidden="1"/></wp:inline></w:drawing></w:r></w:p>"#,
    );
    let hits = search("docx", &parts, "KEY", &exclude_hidden());
    assert_eq!(hits.len(), 1, "{hits:?}");
}

// ─── 名前空間ごとの要素名と属性名 ──────────────────────────────

const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const WPD: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";
const CP: &str = "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";

/// 名前を借りた要素は、そのパートで扱わないものとして落とす
#[test]
fn xlsx_element_name_of_other_namespace_does_not_shift_shared_strings() {
    for ns in [DML, X14] {
        let sst = "<a:si/><si><t>KEY</t></si>";
        let parts = with_root_attrs(shared_strings_book(sst), &format!(r#"xmlns:a="{ns}""#));
        assert_eq!(
            search("xlsx", &parts, "KEY", &plain()),
            vec![hit("S", "A1", "KEY")],
            "{ns}"
        );
    }
}

#[test]
fn xlsx_element_name_of_other_namespace_does_not_hide_column() {
    for ns in [DML, X14] {
        let row = format!(r#"<a:col min="1" max="1" hidden="1"/><row r="1">{KEY_CELL}</row>"#);
        let parts = with_root_attrs(xlsx_rows(&row), &format!(r#"xmlns:a="{ns}""#));
        assert_eq!(
            search("xlsx", &parts, "KEY", &exclude_hidden()),
            vec![hit("S", "A1", "KEY")],
            "{ns}"
        );
    }
}

fn with_dml(body: &str) -> Parts {
    with_root_attrs(docx(body), &format!(r#"xmlns:a="{DML}""#))
}

#[test]
fn docx_drawingml_table_and_run_properties_do_not_hide_text() {
    let parts = with_dml(&format!("<a:tbl>{}</a:tbl>", para("KEY")));
    assert_eq!(
        search("docx", &parts, "KEY", &plain()),
        vec![hit("本文", "段落1", "KEY")]
    );

    let parts =
        with_dml("<w:p><w:r><a:rPr><w:strike/><w:vanish/></a:rPr><w:t>KEY</w:t></w:r></w:p>");
    for criteria in [skip_strike(), exclude_hidden()] {
        assert_eq!(
            search("docx", &parts, "KEY", &criteria),
            vec![hit("本文", "段落1", "KEY")]
        );
    }

    let table = |extra_row: &str, extra_cell: &str| {
        with_dml(&format!(
            "<w:tbl>{extra_row}<w:tr>{extra_cell}<w:tc>{}</w:tc></w:tr></w:tbl>",
            para("KEY")
        ))
    };
    for parts in [table("<a:tr/>", ""), table("", "<a:tc/>")] {
        assert_eq!(
            search("docx", &parts, "KEY", &plain()),
            vec![hit("本文", "表1[行1列1]", "KEY")]
        );
    }
}

#[test]
fn docx_wps_paragraph_does_not_split_text() {
    let parts = with_root_attrs(
        docx("<w:p><w:r><w:t>K</w:t></w:r><wps:p><w:r><w:t>EY</w:t></w:r></wps:p></w:p>"),
        &format!(r#"xmlns:wps="{WPS}""#),
    );
    assert_eq!(
        search("docx", &parts, "KEY", &plain()),
        vec![hit("本文", "段落1", "KEY")]
    );
}

#[test]
fn pptx_element_name_of_other_namespace_does_not_strike_or_end_shape() {
    let run = r#"<a:r><p:rPr strike="sngStrike"/><a:t>KEY</a:t></a:r>"#;
    let parts = pptx(&shape(&format!("<a:p>{run}</a:p>")));
    assert_eq!(
        search("pptx", &parts, "KEY", &skip_strike()),
        vec![hit("スライド1", "", "KEY")]
    );

    let tree = format!(
        r#"<p:sp><p14:sp xmlns:p14="{P14}"/><p:txBody><a:p><a:r><a:t>KEY</a:t></a:r></a:p></p:txBody></p:sp>"#
    );
    let parts = vec![(
        "ppt/slideMasters/slideMaster1.xml",
        slide_ns(PML, DML, &tree),
    )];
    assert_eq!(
        search("pptx", &parts, "KEY", &plain()),
        vec![hit("スライドマスター", "", "KEY")]
    );
}

#[test]
fn odf_element_name_of_other_namespace_does_not_move_position() {
    let key_row = "<table:table-row><table:table-cell><text:p>KEY</text:p></table:table-cell></table:table-row>";
    let parts = ods(&format!("<text:table-row/>{key_row}"));
    assert_eq!(
        search("ods", &parts, "KEY", &plain()),
        vec![hit("S", "A1", "KEY")]
    );

    for before in [
        "<draw:p>x</draw:p>".to_string(),
        format!(r#"<a:p xmlns:a="{DML}">x</a:p>"#),
    ] {
        let parts = odf("text", &format!("{before}<text:p>KEY</text:p>"));
        assert_eq!(
            search("odt", &parts, "KEY", &plain()),
            vec![hit("本文", "段落 1", "KEY")],
            "{before}"
        );
    }
}

#[test]
fn package_part_does_not_read_common_namespace_element() {
    // `a` は `title` を定義しないが、グラフは定義するので、根の形式で落とす
    for ns in [
        DML,
        "http://schemas.openxmlformats.org/drawingml/2006/chart",
    ] {
        let parts = vec![
            ("word/document.xml", docx("").remove(0).1),
            (
                "docProps/core.xml",
                format!(
                    r#"<cp:coreProperties xmlns:cp="{CP}" xmlns:dc="{DC}" xmlns:a="{ns}"><dc:title>KEY<a:title></a:title></dc:title></cp:coreProperties>"#
                ),
            ),
        ];
        assert_eq!(
            search("docx", &parts, "KEY", &plain()),
            vec![hit("ドキュメントプロパティ", "タイトル", "KEY")],
            "{ns}"
        );
    }
}

#[test]
fn odf_attribute_of_other_odf_namespace_does_not_hide_content() {
    let row = |attr: &str| {
        ods(&format!(
            "<table:table-row {attr}><table:table-cell><text:p>KEY</text:p></table:table-cell></table:table-row>"
        ))
    };
    // 別の ODF の名前空間と、接頭辞のない属性
    for attr in [r#"text:visibility="collapse""#, r#"visibility="collapse""#] {
        assert_eq!(
            search("ods", &row(attr), "KEY", &exclude_hidden()),
            vec![hit("S", "A1", "KEY")],
            "{attr}"
        );
    }
    let parts = odf(
        "text",
        r#"<text:p><text:hidden-paragraph table:is-hidden="true"/>KEY</text:p>"#,
    );
    assert_eq!(
        search("odt", &parts, "KEY", &exclude_hidden()),
        vec![hit("本文", "段落 1", "KEY")]
    );
    let parts = odf(
        "presentation",
        r#"<draw:page text:visibility="hidden"><text:p>KEY</text:p></draw:page>"#,
    );
    assert_eq!(search("odp", &parts, "KEY", &exclude_hidden()).len(), 1);

    // 非表示はページのスタイルの指定が効き、`draw:page` に直接書いた指定は効かない
    let parts = odf(
        "presentation",
        r#"<draw:page draw:style-name="Hid"><text:p>KEY</text:p></draw:page>"#,
    );
    assert_eq!(search("odp", &parts, "KEY", &exclude_hidden()), vec![]);
    let parts = odf(
        "presentation",
        r#"<draw:page presentation:visibility="hidden"><text:p>KEY</text:p></draw:page>"#,
    );
    assert_eq!(
        search("odp", &parts, "KEY", &exclude_hidden()),
        vec![hit("スライド1", "段落 1", "KEY")]
    );
}

#[test]
fn docx_unprefixed_val_does_not_override_format() {
    for (format, criteria) in [("strike", skip_strike()), ("vanish", exclude_hidden())] {
        let parts = docx(&format!(
            r#"<w:p><w:r><w:rPr><w:{format} val="1" w:val="0"/></w:rPr><w:t>KEY</w:t></w:r></w:p>"#
        ));
        assert_eq!(
            search("docx", &parts, "KEY", &criteria),
            vec![hit("本文", "段落1", "KEY")],
            "{format}"
        );
    }
}

#[test]
fn xlsx_unprefixed_id_does_not_change_sheet_part() {
    let sheets = r#"<sheet name="S" sheetId="1" r:id="rId1" id="rId2"/>"#;
    let other = r#"<row r="1"><c r="A1" t="inlineStr"><is><t>other</t></is></c></row>"#;
    let key = format!(r#"<row r="1">{KEY_CELL}</row>"#);
    let parts = xlsx_book(SML, REL, sheets, &[&key, other], "");
    assert_eq!(
        search("xlsx", &parts, "KEY", &plain()),
        vec![hit("S", "A1", "KEY")]
    );
}

/// SpreadsheetML の `val` と、DrawingML の `strike` は接頭辞なしが正規
#[test]
fn unprefixed_regular_attributes_are_read() {
    let row = r#"<row r="1"><c r="A1" t="inlineStr"><is><r><rPr><strike val="0"/></rPr><t>KEY</t></r></is></c></row>"#;
    assert_eq!(
        search("xlsx", &xlsx_rows(row), "KEY", &skip_strike()),
        vec![hit("S", "A1", "KEY")]
    );

    let parts = pptx(&shape(
        r#"<a:p><a:r><a:rPr strike="sngStrike"/><a:t>KEY</a:t></a:r></a:p>"#,
    ));
    assert_eq!(search("pptx", &parts, "KEY", &skip_strike()), vec![]);

    let parts = docx(&format!(
        r#"<w:p><w:r><w:drawing><wp:inline xmlns:wp="{WPD}"><wp:docPr id="1" name="n" descr="KEY"/></wp:inline></w:drawing></w:r></w:p>"#
    ));
    assert_eq!(search("docx", &parts, "KEY", &plain()).len(), 1);
}

#[test]
fn docx_locked_canvas_text_is_read() {
    let parts = with_dml(
        r#"<w:p><w:r><w:drawing><lc:lockedCanvas xmlns:lc="http://schemas.openxmlformats.org/drawingml/2006/lockedCanvas"><a:sp><a:txSp><a:txBody><a:p><a:r><a:t>KEY</a:t></a:r></a:p></a:txBody></a:txSp></a:sp></lc:lockedCanvas></w:drawing></w:r><w:r><w:t>other</w:t></w:r></w:p>"#,
    );
    // `a:p` は、外側の段落とは別の段落になる
    let hits = search("docx", &parts, "KEY", &plain());
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].2, "KEY");
}

#[test]
fn math_run_keeps_its_run_properties() {
    let parts =
        docx("<w:p><m:oMath><m:r><w:rPr><w:strike/></w:rPr><m:t>KEY</m:t></m:r></m:oMath></w:p>");
    assert_eq!(search("docx", &parts, "KEY", &plain()).len(), 1);
    assert_eq!(search("docx", &parts, "KEY", &skip_strike()), vec![]);

    let parts = with_root_attrs(
        pptx(&shape(
            r#"<a:p><m:oMath><m:r><a:rPr strike="sngStrike"/><m:t>KEY</m:t></m:r></m:oMath></a:p>"#,
        )),
        &format!(r#"xmlns:m="{MATH}""#),
    );
    assert_eq!(search("pptx", &parts, "KEY", &plain()).len(), 1);
    assert_eq!(search("pptx", &parts, "KEY", &skip_strike()), vec![]);
}

// ─── 名前空間のない要素と、構造のおかしい要素 ──────────────────

/// 根の形式が決まるパートで、名前空間のない要素（`xmlns=""` と、宣言のないもの）は、
/// 読む名前なら落とす
#[test]
fn xlsx_element_without_namespace_does_not_shift_strings_or_hide_column() {
    let parts = shared_strings_book(r#"<si xmlns=""/><si><t>KEY</t></si>"#);
    assert_eq!(
        search("xlsx", &parts, "KEY", &plain()),
        vec![hit("S", "A1", "KEY")]
    );

    let row = format!(r#"<col xmlns="" min="1" max="1" hidden="1"/><row r="1">{KEY_CELL}</row>"#);
    assert_eq!(
        search("xlsx", &xlsx_rows(&row), "KEY", &exclude_hidden()),
        vec![hit("S", "A1", "KEY")]
    );
}

#[test]
fn docx_element_without_namespace_does_not_hide_text() {
    for (body, criteria) in [
        (
            "<w:p><w:r><rPr><w:strike/></rPr><w:t>KEY</w:t></w:r></w:p>",
            skip_strike(),
        ),
        ("<tbl><w:p><w:r><w:t>KEY</w:t></w:r></w:p></tbl>", plain()),
    ] {
        assert_eq!(
            search("docx", &docx(body), "KEY", &criteria),
            vec![hit("本文", "段落1", "KEY")],
            "{body}"
        );
    }
}

#[test]
fn pptx_element_without_namespace_does_not_hide_text() {
    for (paragraph, criteria) in [
        (
            r#"<a:p><a:r><rPr strike="sngStrike"/><a:t>KEY</a:t></a:r></a:p>"#,
            skip_strike(),
        ),
        (
            "<a:p><a:r><a:t>K</a:t></a:r><p/><a:r><a:t>EY</a:t></a:r></a:p>",
            plain(),
        ),
    ] {
        assert_eq!(
            search("pptx", &pptx(&shape(paragraph)), "KEY", &criteria),
            vec![hit("スライド1", "", "KEY")],
            "{paragraph}"
        );
    }
}

/// 図形の `sp` は PresentationML で書く
#[test]
fn pptx_sp_of_other_namespace_does_not_end_shape() {
    for first in [
        "<sp/>",
        "<a:sp/>",
        r#"<xdr:sp xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"/>"#,
    ] {
        let tree = format!(
            "<p:sp>{first}<p:txBody><a:p><a:r><a:t>KEY</a:t></a:r></a:p></p:txBody></p:sp>"
        );
        let parts = vec![(
            "ppt/slideMasters/slideMaster1.xml",
            slide_ns(PML, DML, &tree),
        )];
        assert_eq!(
            search("pptx", &parts, "KEY", &plain()),
            vec![hit("スライドマスター", "", "KEY")],
            "{first}"
        );
    }
}

#[test]
fn odf_element_without_namespace_does_not_hide_content() {
    let key_row = "<table:table-row><table:table-cell><text:p>KEY</text:p></table:table-cell></table:table-row>";
    for before in [r#"<table-column visibility="collapse"/>"#, "<table-row/>"] {
        assert_eq!(
            search(
                "ods",
                &ods(&format!("{before}{key_row}")),
                "KEY",
                &exclude_hidden()
            ),
            vec![hit("S", "A1", "KEY")],
            "{before}"
        );
    }
    for body in [
        r#"<text:p><hidden-paragraph is-hidden="true"/>KEY</text:p>"#,
        "<p>x</p><text:p>KEY</text:p>",
    ] {
        assert_eq!(
            search("odt", &odf("text", body), "KEY", &exclude_hidden()),
            vec![hit("本文", "段落 1", "KEY")],
            "{body}"
        );
    }
}

/// run の中の run と `ctrlPr` は、run の書式を変えない
#[test]
fn pptx_nested_run_or_control_properties_do_not_strike_run() {
    let struck = r#"<a:rPr strike="sngStrike"/>"#;
    for inner in [
        format!("<m:r>{struck}</m:r>"),
        format!("<a:r>{struck}</a:r>"),
        format!("<m:ctrlPr>{struck}</m:ctrlPr>"),
        format!("<a:rPr><m:ctrlPr>{struck}</m:ctrlPr></a:rPr>"),
    ] {
        let paragraph = format!("<a:p><a:r>{inner}<a:t>KEY</a:t></a:r></a:p>");
        let parts = with_root_attrs(pptx(&shape(&paragraph)), &format!(r#"xmlns:m="{MATH}""#));
        assert_eq!(
            search("pptx", &parts, "KEY", &skip_strike()),
            vec![hit("スライド1", "", "KEY")],
            "{inner}"
        );
    }
}

/// `Fallback` は `mc` の要素
#[test]
fn fallback_of_other_namespace_does_not_hide_alt_text() {
    let parts = docx(&format!(
        r#"<w:p><w:r><w:Fallback><w:drawing><wp:inline xmlns:wp="{WPD}"><wp:docPr id="1" name="n" descr="KEY"/></wp:inline></w:drawing></w:Fallback></w:r></w:p>"#
    ));
    assert_eq!(search("docx", &parts, "KEY", &plain()).len(), 1);

    let parts = pptx(
        r#"<p:Fallback><p:sp><p:nvSpPr><p:cNvPr id="1" name="n" descr="KEY"/></p:nvSpPr></p:sp></p:Fallback>"#,
    );
    assert_eq!(search("pptx", &parts, "KEY", &plain()).len(), 1);
}

fn master(tree: &str) -> Parts {
    vec![(
        "ppt/slideMasters/slideMaster1.xml",
        slide_ns(PML, DML, tree),
    )]
}

/// 図形の中の図形は落とす。描画キャンバスの `a:sp` は図形の中にないので読む
#[test]
fn pptx_nested_shape_does_not_end_outer_shape() {
    let text = "<p:txBody><a:p><a:r><a:t>KEY</a:t></a:r></a:p></p:txBody>";
    for inner in ["<p:sp/>", "<a:sp/>", "<x:z xmlns:x=\"urn:x\"><p:sp/></x:z>"] {
        let parts = master(&format!("<p:sp>{inner}{text}</p:sp>"));
        assert_eq!(
            search("pptx", &parts, "KEY", &plain()),
            vec![hit("スライドマスター", "", "KEY")],
            "{inner}"
        );
    }

    let canvas = r#"<p:graphicFrame><a:graphic><a:graphicData><lc:lockedCanvas xmlns:lc="http://schemas.openxmlformats.org/drawingml/2006/lockedCanvas"><a:sp><a:txSp><a:txBody><a:p><a:r><a:t>KEY</a:t></a:r></a:p></a:txBody></a:txSp></a:sp></lc:lockedCanvas></a:graphicData></a:graphic></p:graphicFrame>"#;
    assert_eq!(
        search("pptx", &master(canvas), "KEY", &plain()),
        vec![hit("スライドマスター", "", "KEY")]
    );
}

/// 段落の間に図形を挟んでも、段落の入れ子の規則をすり抜けない
#[test]
fn pptx_shape_inside_paragraph_does_not_split_text() {
    let body = "<a:p><a:r><a:t>K</a:t></a:r><p:sp><a:p/></p:sp><a:r><a:t>EY</a:t></a:r></a:p>";
    assert_eq!(
        search("pptx", &pptx(&shape(body)), "KEY", &plain()),
        vec![hit("スライド1", "", "KEY")]
    );
}

/// DrawingML 以外の名前空間の `fld` は、`a:fld` と同じ run としては扱わない。
/// run の中に置いても取り消し線の除外は解けず、段落の直下に置いても書式は効かない
#[test]
fn pptx_fld_of_other_namespace_is_not_treated_as_run() {
    let math = format!(r#"xmlns:m="{MATH}""#);
    for (name, declare) in [
        ("p:fld", ""),
        ("fld", ""),
        ("m:fld", math.as_str()),
        ("x:fld", r#"xmlns:x="urn:x""#),
    ] {
        let inside_run =
            format!(r#"<a:r><a:rPr strike="sngStrike"/><{name} {declare}/><a:t>KEY</a:t></a:r>"#);
        let parts = pptx(&shape(&format!("<a:p>{inside_run}</a:p>")));
        assert_eq!(
            search("pptx", &parts, "KEY", &skip_strike()),
            vec![],
            "{name}"
        );

        let wrapper =
            format!(r#"<{name} {declare}><a:rPr strike="sngStrike"/><a:t>KEY</a:t></{name}>"#);
        let parts = pptx(&shape(&format!("<a:p>{wrapper}</a:p>")));
        assert_eq!(
            search("pptx", &parts, "KEY", &skip_strike()),
            vec![hit("スライド1", "", "KEY")],
            "{name}"
        );
    }
}

/// 別の名前空間の `fldChar` や属性で、フィールドコードの途中を区切らせない
#[test]
fn docx_field_code_is_not_split_by_other_namespaces() {
    let field = |inner: &str, attribute: &str| {
        format!(
            r#"<w:p><w:r><w:fldChar w:fldCharType="begin"{attribute}/></w:r><w:r><w:instrText>XE "K</w:instrText></w:r>{inner}<w:r><w:instrText>EY"</w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#
        )
    };
    let cases = [
        field("", ""),
        field(r#"<x:fldChar w:fldCharType="end"/>"#, ""),
        field(r#"<a:fldChar w:fldCharType="end"/>"#, ""),
        field(r#"<x:z><w:fldChar w:fldCharType="end"/></x:z>"#, ""),
        field("", r#" x:fldCharType="end""#),
    ];
    for body in cases {
        // 同じ属性が 2 つあるとき、扱わない名前空間のものが先でも結果は同じ
        let swapped = body.replace(
            r#"w:fldCharType="begin" x:fldCharType="end""#,
            r#"x:fldCharType="end" w:fldCharType="begin""#,
        );
        for body in [&body, &swapped] {
            let parts = with_root_attrs(docx(body), &format!(r#"xmlns:x="urn:x" xmlns:a="{DML}""#));
            let hits = search("docx", &parts, "KEY", &plain());
            assert_eq!(hits.len(), 1, "{body}: {hits:?}");
        }
    }
}
