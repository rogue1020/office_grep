//! 空要素（`<x/>`）と要素の入れ子が原因の検索漏れの回帰テスト。
//!
//! 手組みの ZIP を各形式の検索関数に通す。`<x/>` と `<x></x>` は XML として同じなので、
//! 結果が一致することを表で確かめる。

use office_grep::criteria::SearchCriteria;
use office_grep::matcher::build_pattern;

use crate::common::{build_zip, write_tempfile};

/// ヒット 1 件を (シート・セクション名, 場所, 本文) で表す
type Hit = (String, String, String);
/// ZIP に入れる (エントリ名, 内容) の並び
type Parts = Vec<(&'static str, String)>;

/// `ext` の形式の ZIP を作って検索し、(ヒット, 警告) を返す
fn try_search(
    ext: &str,
    parts: &[(&str, String)],
    word: &str,
    criteria: &SearchCriteria,
) -> Result<(Vec<Hit>, Vec<String>), String> {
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
    }?;
    let hits = results
        .into_iter()
        .map(|r| (r.sheet_or_section, r.location, r.full_value))
        .collect();
    Ok((hits, warnings))
}

/// 警告なしで読めることを確かめて、ヒットを返す
fn search(ext: &str, parts: &[(&str, String)], word: &str, criteria: &SearchCriteria) -> Vec<Hit> {
    let (hits, warnings) = try_search(ext, parts, word, criteria).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    hits
}

fn hit(section: &str, location: &str, value: &str) -> Hit {
    (section.into(), location.into(), value.into())
}

fn default_criteria() -> SearchCriteria {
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

fn xlsx_parts(rows: &str, shared: &str, styles: &str) -> Parts {
    vec![
        (
            "xl/workbook.xml",
            r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#.into(),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#.into(),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!("<worksheet><sheetData>{rows}</sheetData></worksheet>"),
        ),
        ("xl/sharedStrings.xml", format!("<sst>{shared}</sst>")),
        ("xl/styles.xml", format!("<styleSheet>{styles}</styleSheet>")),
    ]
}

fn docx_parts(body: &str) -> Parts {
    vec![(
        "word/document.xml",
        format!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><w:body>{body}</w:body></w:document>"#
        ),
    )]
}

fn pptx_parts(tree: &str) -> Parts {
    vec![(
        "ppt/slides/slide1.xml",
        format!(
            r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree>{tree}</p:spTree></p:cSld></p:sld>"#
        ),
    )]
}

const ODF_NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0""#;

fn odf_parts(kind: &str, body: &str) -> Parts {
    let auto = r#"<office:automatic-styles><style:style style:name="Del" style:family="text"><style:text-properties style:text-line-through-style="solid"/></style:style><style:style style:name="Hid" style:family="drawing-page"><style:drawing-page-properties presentation:visibility="hidden"/></style:style></office:automatic-styles>"#;
    vec![(
        "content.xml",
        format!(
            "<office:document-content {ODF_NS}>{auto}<office:body><office:{kind}>{body}</office:{kind}></office:body></office:document-content>"
        ),
    )]
}

fn ods_parts(rows: &str) -> Parts {
    odf_parts(
        "spreadsheet",
        &format!(r#"<table:table table:name="S">{rows}</table:table>"#),
    )
}

fn ods_row(cells: &str) -> String {
    format!("<table:table-row>{cells}</table:table-row>")
}

fn ods_cell(text: &str) -> String {
    format!("<table:table-cell><text:p>{text}</text:p></table:table-cell>")
}

fn wp(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

/// テキストボックスを持つ run。`inner` は `w:txbxContent` の中身
fn txbx_run(rpr: &str, inner: &str) -> String {
    format!(
        "<w:r>{rpr}<w:drawing><wps:txbx><w:txbxContent>{inner}</w:txbxContent></wps:txbx></w:drawing></w:r>"
    )
}

// ─── `<x/>` と `<x></x>` の一致 ──────────────────────────────────

/// 空要素を開始タグと終了タグの組に書き換える
fn expand_empty_elements(xml: &str) -> String {
    regex::Regex::new(r"<([A-Za-z][\w:.-]*)([^<>]*?)/>")
        .unwrap()
        .replace_all(xml, "<$1$2></$1>")
        .into_owned()
}

#[test]
fn empty_elements_give_same_hits_as_start_end_pairs() {
    let ods_cols = r#"<table:table-column table:visibility="collapse"/><table:table-column table:number-columns-repeated="2"/>"#;
    let cases: Vec<(&str, &str, Parts, SearchCriteria)> = vec![
        (
            "xlsx のセルと値",
            "xlsx",
            xlsx_parts(
                r#"<row r="1"/><row r="2"><c r="A2" t="str"><v/></c><c r="B2"/><c r="C2" t="inlineStr"><is><rPh/><r/><r><rPr/><t/></r><t>KEY</t></is></c><c r="D2"><f t="shared" si="0"/><v/></c><c r="E2" t="inlineStr"><is><t>KEY2</t></is></c></row>"#,
                "<si/>",
                "",
            ),
            default_criteria(),
        ),
        (
            "xlsx の共有文字列と書式",
            "xlsx",
            xlsx_parts(
                r#"<row r="1"><c r="A1" t="s" s="0"><v>1</v></c></row>"#,
                "<si/><si><t>KEY</t></si>",
                r#"<numFmts/><fonts><font/><font><strike/></font></fonts><cellXfs><xf fontId="0"/><xf fontId="1"/></cellXfs>"#,
            ),
            skip_strike(),
        ),
        (
            "docx の段落と表",
            "docx",
            docx_parts(&format!(
                "<w:tbl/><w:p/><w:p><w:r/><w:r><w:rPr/><w:t/><w:t>KEY</w:t><w:br/><w:t>2</w:t></w:r></w:p><w:tbl><w:tr/><w:tr><w:tc/><w:tc>{}</w:tc></w:tr></w:tbl>{}",
                wp("KEY3"),
                wp("KEY4"),
            )),
            default_criteria(),
        ),
        (
            "pptx の図形と段落",
            "pptx",
            pptx_parts(
                r#"<p:sp/><p:sp><p:txBody><a:p/><a:p><a:r/><a:r><a:rPr/><a:t>KEY</a:t></a:r><a:br/><a:r><a:t>2</a:t></a:r></a:p></p:txBody></p:sp>"#,
            ),
            default_criteria(),
        ),
        (
            "ods の列・行・セル・空白",
            "ods",
            ods_parts(&format!(
                r#"{ods_cols}<table:table-row/>{}"#,
                ods_row(
                    r#"<table:table-cell/><table:covered-table-cell table:number-columns-repeated="2"/><table:table-cell><text:p>KEY<text:s text:c="2"/><text:tab/><text:line-break/>x</text:p></table:table-cell>"#
                ),
            )),
            exclude_hidden(),
        ),
        (
            "odt の表・隠し段落・節",
            "odt",
            odf_parts(
                "text",
                r#"<text:section text:display="none"/><text:p>KEY<text:s/><text:tab/><text:line-break/>a</text:p><text:p>KEY hidden<text:hidden-paragraph text:is-hidden="true"/></text:p><table:table table:name="T"><table:table-row/><table:table-row><table:table-cell/><table:table-cell><text:p>KEYcell</text:p></table:table-cell></table:table-row></table:table>"#,
            ),
            exclude_hidden(),
        ),
        (
            "odp の空のスライド",
            "odp",
            odf_parts(
                "presentation",
                r#"<draw:page/><draw:page><draw:frame><draw:text-box><text:p>KEY<text:s/><text:tab/><text:line-break/>a</text:p></draw:text-box></draw:frame></draw:page>"#,
            ),
            default_criteria(),
        ),
    ];

    for (name, ext, parts, criteria) in cases {
        let short = search(ext, &parts, "KEY", &criteria);
        let expanded: Parts = parts
            .iter()
            .map(|(n, x)| (*n, expand_empty_elements(x)))
            .collect();
        assert!(
            expanded.iter().zip(&parts).any(|(a, b)| a.1 != b.1),
            "{name}"
        );
        assert!(!short.is_empty(), "{name}: ヒットが無い");
        assert_eq!(short, search(ext, &expanded, "KEY", &criteria), "{name}");
    }
}

// ─── 空要素 ──────────────────────────────────────────────────────

#[test]
fn xlsx_empty_v_does_not_swallow_following_inline_string() {
    let parts = xlsx_parts(
        r#"<row r="1"><c r="A1" t="str"><v/></c><c r="B1" t="inlineStr"><is><t>KEY</t></is></c></row>"#,
        "",
        "",
    );
    assert_eq!(
        search("xlsx", &parts, "KEY", &default_criteria()),
        [hit("S", "B1", "KEY")]
    );
}

#[test]
fn xlsx_empty_si_keeps_shared_string_index() {
    let parts = xlsx_parts(
        r#"<row r="1"><c r="A1" t="s"><v>1</v></c></row>"#,
        "<si/><si><t>KEY</t></si>",
        "",
    );
    assert_eq!(
        search("xlsx", &parts, "KEY", &default_criteria()),
        [hit("S", "A1", "KEY")]
    );
}

#[test]
fn xlsx_empty_font_keeps_font_numbering() {
    let parts = xlsx_parts(
        r#"<row r="1"><c r="A1" s="0" t="inlineStr"><is><t>KEY</t></is></c><c r="B1" s="1" t="inlineStr"><is><t>KEYstruck</t></is></c></row>"#,
        "",
        r#"<fonts><font/><font><strike/></font></fonts><cellXfs><xf fontId="0"/><xf fontId="1"/></cellXfs>"#,
    );
    assert_eq!(
        search("xlsx", &parts, "KEY", &skip_strike()),
        [hit("S", "A1", "KEY")]
    );
}

#[test]
fn docx_empty_tbl_does_not_hide_following_body() {
    let parts = docx_parts(&format!("<w:tbl/>{}", wp("KEY")));
    let hits = search("docx", &parts, "KEY", &default_criteria());
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].2, "KEY");
}

#[test]
fn ods_empty_cells_keep_column_position() {
    for (empty, expected) in [
        ("<table:table-cell/>", "B1"),
        ("<table:covered-table-cell/>", "B1"),
        (
            r#"<table:table-cell table:number-columns-repeated="3"/>"#,
            "D1",
        ),
        (
            r#"<table:covered-table-cell table:number-columns-repeated="3"/>"#,
            "D1",
        ),
    ] {
        let parts = ods_parts(&ods_row(&format!("{empty}{}", ods_cell("KEY"))));
        assert_eq!(
            search("ods", &parts, "KEY", &default_criteria()),
            [hit("S", expected, "KEY")],
            "{empty}"
        );
    }
}

#[test]
fn odt_empty_table_cell_keeps_column_number() {
    let parts = odf_parts(
        "text",
        r#"<table:table table:name="T"><table:table-row><table:table-cell/><table:table-cell><text:p>KEY</text:p></table:table-cell></table:table-row></table:table>"#,
    );
    assert_eq!(
        search("odt", &parts, "KEY", &default_criteria()),
        [hit("T", "行1列2", "KEY")]
    );
}

#[test]
fn odf_self_closing_paragraphs_are_not_numbered() {
    let odt = odf_parts("text", "<text:p/><text:h/><text:p>KEY</text:p>");
    assert_eq!(
        search("odt", &odt, "KEY", &default_criteria()),
        [hit("本文", "段落 1", "KEY")]
    );
    let odp = odf_parts(
        "presentation",
        "<draw:page><text:p/><text:h/><text:p>KEY</text:p></draw:page>",
    );
    assert_eq!(
        search("odp", &odp, "KEY", &default_criteria()),
        [hit("スライド1", "段落 1", "KEY")]
    );
}

#[test]
fn odf_empty_span_inside_struck_span_keeps_strikethrough() {
    let p = r#"<text:p>KEY<text:span text:style-name="Del">a<text:span text:style-name="X"/>b</text:span>z</text:p>"#;
    for (ext, parts) in [
        ("odt", odf_parts("text", p)),
        (
            "odp",
            odf_parts("presentation", &format!("<draw:page>{p}</draw:page>")),
        ),
        (
            "ods",
            ods_parts(&ods_row(&format!(
                "<table:table-cell>{p}</table:table-cell>"
            ))),
        ),
    ] {
        let hits = search(ext, &parts, "KEY", &skip_strike());
        assert_eq!(hits.len(), 1, "{ext}: {hits:?}");
        assert_eq!(hits[0].2, "KEYz", "{ext}");
    }
}

#[test]
fn odt_empty_section_or_table_in_note_keeps_outer_context() {
    let note = |body: &str| {
        format!(
            r#"<text:note text:note-class="footnote"><text:note-body>{body}<text:p>note</text:p></text:note-body></text:note>"#
        )
    };
    // 非表示の節の中の脚注にある空の節で、外側の非表示が解除されない
    let hidden = odf_parts(
        "text",
        &format!(
            r#"<text:section text:display="none"><text:p>x{}</text:p><text:p>KEY</text:p></text:section>"#,
            note("<text:section/>")
        ),
    );
    assert_eq!(search("odt", &hidden, "KEY", &exclude_hidden()), []);
    // 表のセルの中の脚注にある空の表で、外側の表の名前が失われない
    let table = odf_parts(
        "text",
        &format!(
            r#"<table:table table:name="T"><table:table-row><table:table-cell><text:p>x{}</text:p><text:p>KEY</text:p></table:table-cell></table:table-row></table:table>"#,
            note("<table:table/>")
        ),
    );
    assert_eq!(
        search("odt", &table, "KEY", &default_criteria()),
        [hit("T", "行1列1", "KEY")]
    );
}

// ─── 入れ子 ──────────────────────────────────────────────────────

/// 本文の段落のヒット（テキストボックスとしてのヒットを除く）の本文
fn docx_body_values(body: &str, criteria: &SearchCriteria) -> Vec<String> {
    search("docx", &docx_parts(body), "KEY", criteria)
        .into_iter()
        .filter(|h| h.1.starts_with("段落"))
        .map(|h| h.2)
        .collect()
}

#[test]
fn docx_paragraph_around_textbox_is_kept_as_one_paragraph() {
    let run = |t: &str| format!("<w:r><w:t>{t}</w:t></w:r>");
    let boxed = txbx_run("", &wp("KEYbox"));
    for (body, expected) in [
        (format!("<w:p>{boxed}{}</w:p>", run("KEYafter")), "KEYafter"),
        (
            format!("<w:p>{}{boxed}</w:p>", run("KEYbefore")),
            "KEYbefore",
        ),
        (
            format!("<w:p>{}{boxed}{}</w:p>", run("KEY前"), run("後")),
            "KEY前後",
        ),
    ] {
        assert_eq!(
            docx_body_values(&body, &default_criteria()),
            ["KEYbox", expected],
            "{body}"
        );
    }
}

#[test]
fn docx_table_in_textbox_does_not_leak_into_outer_paragraph() {
    let table = format!("<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>", wp("KEYcell"));
    let body = format!(
        "<w:p><w:r><w:t>KEY前</w:t></w:r>{}<w:r><w:t>後</w:t></w:r></w:p>",
        txbx_run("", &table)
    );
    assert_eq!(docx_body_values(&body, &default_criteria()), ["KEY前後"]);
}

#[test]
fn docx_nested_run_format_does_not_affect_outer_run() {
    let strike = "<w:rPr><w:strike/></w:rPr>";
    let hidden = "<w:rPr><w:vanish/></w:rPr>";
    let criteria = SearchCriteria {
        skip_strikethrough: true,
        exclude_hidden: true,
        ..Default::default()
    };
    // 1 つの run の中で、テキストボックスの後に本文の文字が続く
    let outer = |rpr: &str, inner_rpr: &str| {
        let inner = format!("<w:p><w:r>{inner_rpr}<w:t>KEY中</w:t></w:r></w:p>");
        format!(
            "<w:p><w:r>{rpr}<w:drawing><wps:txbx><w:txbxContent>{inner}</w:txbxContent></wps:txbx></w:drawing><w:t>KEY外</w:t></w:r></w:p>"
        )
    };
    for format in [strike, hidden] {
        assert_eq!(
            docx_body_values(&outer("", format), &criteria),
            ["KEY外"],
            "中の書式は外に影響しない: {format}"
        );
        assert_eq!(
            docx_body_values(&outer(format, ""), &criteria),
            ["KEY中"],
            "外の書式は中に影響せず、中の run の後も残る: {format}"
        );
    }
}

#[test]
fn odp_nested_page_does_not_break_outer_slide() {
    for (nested, criteria) in [
        (
            r#"<draw:page draw:style-name="Hid"></draw:page>"#,
            exclude_hidden(),
        ),
        (
            r#"<draw:page draw:style-name="Hid"><text:p>KEYsecret</text:p></draw:page>"#,
            exclude_hidden(),
        ),
        (r#"<draw:page draw:style-name="Hid"/>"#, exclude_hidden()),
    ] {
        let parts = odf_parts(
            "presentation",
            &format!(
                "<draw:page><text:p>KEY前{nested}後</text:p><text:p>KEY次</text:p></draw:page><draw:page><text:p>KEY3</text:p></draw:page>"
            ),
        );
        // 入れ子のページもスライドとして番号を数えるので、次のスライドは 3 番になる
        assert_eq!(
            search("odp", &parts, "KEY", &criteria),
            [
                hit("スライド1", "段落 1", "KEY前後"),
                hit("スライド1", "段落 2", "KEY次"),
                hit("スライド3", "段落 1", "KEY3"),
            ],
            "{nested}"
        );
    }
}

#[test]
fn odp_nested_visible_page_in_hidden_page_uses_own_visibility() {
    let parts = odf_parts(
        "presentation",
        r#"<draw:page draw:style-name="Hid"><text:p>KEYhidden<draw:page><text:p>KEY中</text:p></draw:page></text:p><text:p>KEYhidden2</text:p></draw:page>"#,
    );
    assert_eq!(
        search("odp", &parts, "KEY", &exclude_hidden()),
        [hit("スライド2", "段落 1", "KEY中")]
    );
}

fn odt_note(class: &str, body: &str) -> String {
    format!(
        r#"<text:note text:note-class="{class}"><text:note-body>{body}</text:note-body></text:note>"#
    )
}

#[test]
fn odt_nested_footnotes_restore_each_outer_paragraph() {
    let inner = odt_note("endnote", "<text:p>KEY内</text:p>");
    let outer = odt_note(
        "footnote",
        &format!("<text:p>KEY注{inner}続</text:p><text:p>KEY二段落</text:p>"),
    );
    // 先に脚注を 1 つ置き、外側の脚注の番号（2）と内側の文末脚注の番号（1）を変える
    let first = odt_note("footnote", "<text:p>先</text:p>");
    let parts = odf_parts("text", &format!("<text:p>{first}KEY本{outer}文</text:p>"));
    assert_eq!(
        search("odt", &parts, "KEY", &default_criteria()),
        [
            hit("文末脚注", "文末脚注 1", "KEY内"),
            hit("脚注", "脚注 2", "KEY注続"),
            hit("脚注", "脚注 2", "KEY二段落"),
            hit("本文", "段落 1", "KEY本文"),
        ]
    );
}

#[test]
fn odt_hidden_paragraph_is_not_shared_between_note_levels() {
    let field = r#"<text:hidden-paragraph text:is-hidden="true"/>"#;
    // 外側が非表示: 脚注は出て、外側は出ない
    let outer_hidden = odf_parts(
        "text",
        &format!(
            "<text:p>KEY本{field}{}文</text:p>",
            odt_note("footnote", "<text:p>KEY注</text:p>")
        ),
    );
    assert_eq!(
        search("odt", &outer_hidden, "KEY", &exclude_hidden()),
        [hit("脚注", "脚注 1", "KEY注")]
    );
    // 内側が非表示: 外側の脚注と本文は出る
    let inner = odt_note("footnote", &format!("<text:p>KEY内{field}</text:p>"));
    let outer = odt_note("footnote", &format!("<text:p>KEY注{inner}</text:p>"));
    let inner_hidden = odf_parts("text", &format!("<text:p>KEY本{outer}</text:p>"));
    assert_eq!(
        search("odt", &inner_hidden, "KEY", &exclude_hidden()),
        [
            hit("脚注", "脚注 1", "KEY注"),
            hit("本文", "段落 1", "KEY本")
        ]
    );
}

// ─── ods の繰り返し数 ────────────────────────────────────────────

#[test]
fn ods_repeated_rows_advance_row_number() {
    let parts = ods_parts(&format!(
        r#"<table:table-row table:number-rows-repeated="5">{}</table:table-row><table:table-row table:number-rows-repeated="3"/>{}"#,
        ods_cell("KEYrepeat"),
        ods_row(&ods_cell("KEYnext")),
    ));
    assert_eq!(
        search("ods", &parts, "KEY", &default_criteria()),
        [hit("S", "A1", "KEYrepeat"), hit("S", "A9", "KEYnext")]
    );
}

#[test]
fn ods_untrusted_repeat_counts_do_not_panic() {
    let huge = usize::MAX.to_string();
    for count in ["0", "-1", "abc", "", "99999999999999999999999999", &huge] {
        let parts = ods_parts(&format!(
            r#"<table:table-column table:number-columns-repeated="{count}" table:visibility="collapse"/><table:table-column table:number-columns-repeated="{count}"/><table:table-row table:number-rows-repeated="{count}"><table:table-cell table:number-columns-repeated="{count}"/><table:table-cell table:number-columns-repeated="{count}"><text:p>KEY</text:p></table:table-cell><table:table-cell><text:p>KEY</text:p></table:table-cell></table:table-row><table:table-row table:number-rows-repeated="{count}"/><table:table-row><table:table-cell><text:p>KEYlast</text:p></table:table-cell></table:table-row>"#
        ));
        let hits = search("ods", &parts, "KEY", &default_criteria());
        assert_eq!(hits.len(), 3, "{count}: {hits:?}");
        if count.parse::<usize>().is_err() || count == "0" {
            assert_eq!(
                hits.iter().map(|h| h.1.as_str()).collect::<Vec<_>>(),
                ["B1", "C1", "A3"],
                "0 と不正値は 1 とみなす: {count}"
            );
        }
    }
}

// ─── 途中で切れた入力・深すぎる入れ子 ────────────────────────────

#[test]
fn truncated_nested_xml_keeps_partial_results_with_warning() {
    let docx = vec![(
        "word/document.xml",
        format!(
            "<w:document><w:body>{}<w:p><w:r><w:t>KEY外</w:t></w:r><w:r><w:txbxContent><w:p><w:r><w:t>KEY中",
            wp("KEYdone")
        ),
    )];
    let (hits, warnings) = try_search("docx", &docx, "KEY", &default_criteria()).unwrap();
    assert!(hits.iter().any(|h| h.2 == "KEYdone"), "{hits:?}");
    assert_eq!(warnings.len(), 1, "{warnings:?}");

    // content.xml は重要パートなので、打ち切りはファイル全体の Err（DP-XML-9）
    for ext in ["odt", "odp"] {
        let parts = vec![(
            "content.xml",
            "<draw:page><text:p>a<text:note><text:note-body><text:p><draw:page><text:p>b"
                .to_string(),
        )];
        let e = try_search(ext, &parts, "KEY", &default_criteria()).unwrap_err();
        assert!(e.contains("content.xml"), "{e}");
    }
}

#[test]
fn too_deep_nesting_is_reported_as_warning_or_error() {
    let deep = "<w:p>".repeat(20_000);
    let docx = vec![(
        "word/document.xml",
        format!("<w:document><w:body>{}{deep}", wp("KEY")),
    )];
    let (hits, warnings) = try_search("docx", &docx, "KEY", &default_criteria()).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert!(
        warnings[0].contains("要素の入れ子が上限（10000 段）を超えています"),
        "{warnings:?}"
    );

    let odt = vec![("content.xml", "<text:p>".repeat(20_000))];
    let e = try_search("odt", &odt, "KEY", &default_criteria()).unwrap_err();
    assert!(e.contains("10000 段"), "{e}");
}

#[test]
fn docx_empty_del_inside_deleted_range_does_not_end_it() {
    let body = "<w:p><w:del><w:r><w:delText>KEY前</w:delText></w:r><w:del/><w:r><w:delText>後</w:delText></w:r></w:del></w:p>";
    let hits = search("docx", &docx_parts(body), "KEY", &default_criteria());
    assert_eq!(hits, [hit("変更履歴", "削除[1]", "KEY前後")]);
}

/// コメントの作成者と日付は、本文にもコメントの本文にも入れない（DP-PARSER-9）
#[test]
fn odf_annotation_metadata_does_not_leak_into_surrounding_text() {
    let para = "<text:p>KEY<office:annotation><dc:creator>who</dc:creator><text:tab/><text:s/><dc:date>2026</dc:date><text:p>KEYnote</text:p></office:annotation>z</text:p>";
    let cell = format!("<table:table-cell>{para}</table:table-cell>");
    for (ext, parts) in [
        ("odt", odf_parts("text", para)),
        (
            "odp",
            odf_parts("presentation", &format!("<draw:page>{para}</draw:page>")),
        ),
        ("ods", ods_parts(&ods_row(&cell))),
    ] {
        let values: Vec<String> = search(ext, &parts, "KEY", &default_criteria())
            .into_iter()
            .map(|h| h.2)
            .collect();
        assert_eq!(values, ["KEYnote", "KEYz"], "{ext}");
    }
}

/// テキストボックスの中の段落記号などの書式と、変更履歴に残る変更前の書式は、外側の run の書式ではない
#[test]
fn docx_run_format_ignores_formats_that_belong_to_other_elements() {
    // テキストボックスの中で、run 以外に `<w:rPr>` を持つ要素
    let owners = ["w:pPr", "w:sdtPr", "w:sdtEndPr", "m:ctrlPr"];
    for (owner, (tag, criteria)) in owners
        .into_iter()
        .flat_map(|o| [("strike", skip_strike()), ("vanish", exclude_hidden())].map(|t| (o, t)))
    {
        let boxed = |val: &str| {
            format!(
                "<w:drawing><wps:txbx><w:txbxContent><w:p><{owner}><w:rPr><w:{tag}{val}/></w:rPr></{owner}></w:p></w:txbxContent></wps:txbx></w:drawing>"
            )
        };
        let kept = [
            format!("<w:r>{}<w:t>KEY</w:t></w:r>", boxed("")),
            format!(
                "<w:r><w:rPr><w:b/><w:rPrChange><w:rPr><w:{tag}/></w:rPr></w:rPrChange></w:rPr><w:t>KEY</w:t></w:r>"
            ),
        ];
        let excluded = [
            format!(
                "<w:r><w:rPr><w:{tag}/></w:rPr>{}<w:t>KEY</w:t></w:r>",
                boxed(r#" w:val="0""#)
            ),
            format!(
                "<w:r><w:rPr><w:{tag}/><w:rPrChange><w:rPr><w:{tag} w:val=\"0\"/></w:rPr></w:rPrChange></w:rPr><w:t>KEY</w:t></w:r>"
            ),
            format!(
                "<w:r><w:rPr><w:rPrChange><w:rPr/></w:rPrChange><w:{tag}/></w:rPr><w:t>KEY</w:t></w:r>"
            ),
        ];
        for (runs, expected) in [(&kept[..], 1), (&excluded[..], 0)] {
            for run in runs {
                // 本文の段落と表のセルの両方で確かめる
                for body in [
                    format!("<w:p>{run}</w:p>"),
                    format!("<w:tbl><w:tr><w:tc><w:p>{run}</w:p></w:tc></w:tr></w:tbl>"),
                ] {
                    let hits = search("docx", &docx_parts(&body), "KEY", &criteria);
                    assert_eq!(hits.len(), expected, "{body}");
                }
            }
        }
    }
}

/// セルの中の表・行・セルは、外側のセルの番地と非表示の判定を変えない
#[test]
fn ods_elements_inside_a_cell_do_not_move_the_outer_cell() {
    for inner in [
        r#"<table:table table:is-sub-table="true"><table:table-row table:number-rows-repeated="3"><table:table-cell table:number-columns-repeated="2"/><table:table-cell><text:p>KEYsub</text:p></table:table-cell></table:table-row></table:table>"#,
        "<table:table-cell/><text:p>KEYsub</text:p>",
        r#"<table:table-row table:visibility="collapse"/><text:p>KEYsub</text:p>"#,
    ] {
        let rows = format!(
            r#"<table:table-column table:number-columns-repeated="2"/><table:table-column table:visibility="collapse"/><table:table-row><table:table-cell>{inner}<text:p>KEYa</text:p></table:table-cell>{}</table:table-row>{}"#,
            ods_cell("KEYb"),
            ods_row(&ods_cell("KEYnext")),
        );
        for criteria in [default_criteria(), exclude_hidden()] {
            assert_eq!(
                search("ods", &ods_parts(&rows), "KEY", &criteria),
                [
                    hit("S", "A1", "KEYsub"),
                    hit("S", "A1", "KEYa"),
                    hit("S", "B1", "KEYb"),
                    hit("S", "A2", "KEYnext"),
                ],
                "{inner}"
            );
        }
    }
}

#[test]
fn odt_table_inside_a_cell_does_not_move_the_outer_cell() {
    let table = |name: &str, rows: &str| {
        format!(r#"<table:table table:name="{name}">{rows}</table:table>"#)
    };
    let inner = table(
        "In",
        &ods_row(&format!("{}{}", ods_cell("KEYin"), ods_cell("x"))),
    );
    let note = odt_note("footnote", &inner);
    for (nested, section, location) in [
        (inner.clone(), "Out", "行1列1"),
        (format!("<text:p>x{note}</text:p>"), "脚注", "脚注 1"),
    ] {
        let rows = format!(
            "{}{}",
            ods_row(&format!(
                "<table:table-cell>{nested}</table:table-cell>{}",
                ods_cell("KEYb")
            )),
            ods_row(&ods_cell("KEYnext"))
        );
        let parts = odf_parts("text", &table("Out", &rows));
        assert_eq!(
            search("odt", &parts, "KEY", &default_criteria()),
            [
                hit(section, location, "KEYin"),
                hit("Out", "行1列2", "KEYb"),
                hit("Out", "行2列1", "KEYnext"),
            ]
        );
    }
}

#[test]
fn odt_empty_hidden_text_inside_hidden_text_keeps_exclusion() {
    let hidden = r#"text:is-hidden="true""#;
    let para = format!(
        "<text:p>KEY<text:hidden-text {hidden}>a<text:hidden-text/>b</text:hidden-text>c</text:p>"
    );
    assert_eq!(
        search("odt", &odf_parts("text", &para), "KEY", &exclude_hidden()),
        [hit("本文", "段落 1", "KEYc")]
    );
}

// ─── `mc:AlternateContent` の重複 ────────────────────────────────

const MC_NS: &str = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml""#;

/// Word と同じ構造の、`mc:Choice`（DrawingML）と `mc:Fallback`（VML）のテキストボックスを持つ run
fn alternate_txbx_run(choice: &str, fallback: &str) -> String {
    format!(
        r#"<w:r><mc:AlternateContent {MC_NS}><mc:Choice Requires="wps"><w:drawing><wps:txbx><w:txbxContent>{choice}</w:txbxContent></wps:txbx></w:drawing></mc:Choice><mc:Fallback><w:pict><v:shape><v:textbox><w:txbxContent>{fallback}</w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r>"#
    )
}

fn docx_body_hits(body: &str) -> Vec<Hit> {
    search("docx", &docx_parts(body), "KEY", &default_criteria())
}

#[test]
fn docx_fallback_same_as_choice_is_not_repeated() {
    let inner = wp("KEY箱1") + &wp("KEY箱2");
    let body = format!(
        "<w:p><w:r><w:t>KEY前</w:t></w:r>{}<w:r><w:t>後</w:t></w:r></w:p>{}",
        alternate_txbx_run(&inner, &inner),
        wp("KEY次")
    );
    assert_eq!(
        docx_body_hits(&body),
        [
            hit("本文", "段落1", "KEY箱1"),
            hit("本文", "段落2", "KEY箱2"),
            hit("本文", "段落3", "KEY前後"),
            hit("本文", "段落4", "KEY次"),
            hit("本文", "テキストボックス", "KEY箱1KEY箱2"),
        ]
    );
}

#[test]
fn docx_fallback_different_from_choice_is_kept() {
    for (choice, fallback, expected) in [
        (String::new(), wp("KEY旧"), vec!["KEY旧", "KEY外"]),
        (wp("KEY新"), wp("KEY旧"), vec!["KEY新", "KEY旧", "KEY外"]),
        // 一部だけ同じときは、すべて残す
        (
            wp("KEY新"),
            wp("KEY新") + &wp("KEY旧"),
            vec!["KEY新", "KEY新", "KEY旧", "KEY外"],
        ),
    ] {
        let body = format!(
            "<w:p>{}<w:r><w:t>KEY外</w:t></w:r></w:p>",
            alternate_txbx_run(&choice, &fallback)
        );
        assert_eq!(docx_body_values(&body, &default_criteria()), expected);
    }
}

#[test]
fn docx_fallback_text_in_run_is_kept_when_choice_has_no_text() {
    // 文字を属性のコードで表す `w16se:symEx`（絵文字）は読まないので、`Fallback` の `w:t` を残す
    let body = format!(
        r#"<w:p><w:r><w:t>KEY</w:t></w:r><w:r><mc:AlternateContent {MC_NS}><mc:Choice Requires="w16se"><w16se:symEx xmlns:w16se="http://schemas.microsoft.com/office/word/2015/wordml/symex" w16se:font="Segoe UI Emoji" w16se:char="1F60A"/></mc:Choice><mc:Fallback><w:t>😊</w:t></mc:Fallback></mc:AlternateContent></w:r></w:p>"#
    );
    assert_eq!(docx_body_values(&body, &default_criteria()), ["KEY😊"]);
}

#[test]
fn docx_same_textbox_in_separate_alternate_contents_is_kept() {
    let boxed = alternate_txbx_run(&wp("KEY箱"), &wp("KEY箱"));
    // 2 つ目は Fallback しか持たない。1 つ目の Choice と比べてはならない
    let fallback_only = format!(
        "<w:r><mc:AlternateContent {MC_NS}><mc:Fallback><w:pict><v:textbox><w:txbxContent>{}</w:txbxContent></v:textbox></w:pict></mc:Fallback></mc:AlternateContent></w:r>",
        wp("KEY箱")
    );
    assert_eq!(
        docx_body_values(
            &format!("<w:p>{boxed}</w:p><w:p>{boxed}</w:p><w:p>{fallback_only}</w:p>"),
            &default_criteria()
        ),
        ["KEY箱", "KEY箱", "KEY箱"]
    );
}

#[test]
fn docx_choice_inside_fallback_does_not_remove_itself() {
    // Fallback の中に Choice を直接置いた、不正な並び
    let body = format!(
        "<mc:AlternateContent {MC_NS}><mc:Fallback>{}<mc:Choice>{}</mc:Choice></mc:Fallback></mc:AlternateContent>",
        wp("KEY1"),
        wp("KEY2")
    );
    assert_eq!(
        docx_body_values(&body, &default_criteria()),
        ["KEY1", "KEY2"]
    );
}

#[test]
fn docx_nested_alternate_content_is_not_repeated() {
    let inner = format!(
        "<w:p>{}</w:p>",
        alternate_txbx_run(&wp("KEY内"), &wp("KEY内"))
    );
    let body = format!("<w:p>{}</w:p>", alternate_txbx_run(&inner, &inner));
    assert_eq!(docx_body_values(&body, &default_criteria()), ["KEY内"]);
}

#[test]
fn docx_table_in_fallback_same_as_choice_is_not_repeated() {
    let table = |t: &str| format!("<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>", wp(t));
    let body = |choice: &str, fallback: &str| {
        format!(
            "{}<w:p>{}</w:p>{}",
            table("KEY先"),
            alternate_txbx_run(&table(choice), &table(fallback)),
            table("KEY後")
        )
    };
    let cells = |body: &str| -> Vec<(String, String)> {
        docx_body_hits(body)
            .into_iter()
            .filter(|h| h.1.starts_with('表'))
            .map(|h| (h.1, h.2))
            .collect()
    };
    let cell = |n: usize, t: &str| (format!("表{n}[行1列1]"), t.to_string());
    assert_eq!(
        cells(&body("KEY箱", "KEY箱")),
        [cell(1, "KEY先"), cell(2, "KEY箱"), cell(3, "KEY後")]
    );
    assert_eq!(
        cells(&body("KEY新", "KEY旧")),
        [
            cell(1, "KEY先"),
            cell(2, "KEY新"),
            cell(3, "KEY旧"),
            cell(4, "KEY後")
        ]
    );
}

#[test]
fn docx_table_in_textbox_in_cell_keeps_outer_cell_position() {
    let table = |t: &str| format!("<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>", wp(t));
    let body = |choice: &str, fallback: &str| {
        format!(
            "<w:tbl><w:tr><w:tc>{}</w:tc><w:tc><w:p><w:r><w:t>KEY前</w:t></w:r>{}<w:r><w:t>後</w:t></w:r></w:p></w:tc><w:tc>{}</w:tc></w:tr></w:tbl>{}",
            wp("KEY左"),
            alternate_txbx_run(&table(choice), &table(fallback)),
            wp("KEY右"),
            table("KEY次")
        )
    };
    let cells = |body: &str| -> Vec<(String, String)> {
        docx_body_hits(body)
            .into_iter()
            .filter(|h| h.1.starts_with('表'))
            .map(|h| (h.1, h.2))
            .collect()
    };
    let cell = |at: &str, t: &str| (at.to_string(), t.to_string());
    let left = cell("表1[行1列1]", "KEY左");
    let rest = [
        cell("表1[行1列2]", "KEY前後"),
        cell("表1[行1列3]", "KEY右"),
        cell("表2[行1列1]", "KEY次"),
    ];
    let same = [
        vec![left.clone(), cell("表1[行1列1]", "KEY箱")],
        rest.to_vec(),
    ]
    .concat();
    assert_eq!(cells(&body("KEY箱", "KEY箱")), same);
    let different = [
        vec![
            left,
            cell("表1[行1列1]", "KEY新"),
            cell("表1[行1列1]", "KEY旧"),
        ],
        rest.to_vec(),
    ]
    .concat();
    assert_eq!(cells(&body("KEY新", "KEY旧")), different);
}

#[test]
fn docx_header_fallback_same_as_choice_is_not_repeated() {
    let mut parts = docx_parts(&wp("本文"));
    parts.push((
        "word/header1.xml",
        format!(
            r#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><w:p>{}</w:p></w:hdr>"#,
            alternate_txbx_run(&wp("KEY箱"), &wp("KEY箱"))
        ),
    ));
    let values: Vec<String> = search("docx", &parts, "KEY", &default_criteria())
        .into_iter()
        .map(|h| h.2)
        .collect();
    assert_eq!(values, ["KEY箱"]);
}
