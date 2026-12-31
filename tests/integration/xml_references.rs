//! XML の数値文字参照（`&#12354;`）と CDATA が検索対象に入ること、属性値の中の解決できない参照で
//! 値全体が空にならないことの結合テスト。
//!
//! 手組みの docx と xlsx を `start_search` に通し、パーサーから検索結果までの配線ごと見る。
//! 単体テストは `src/xml_util.rs` の `run_xml_loop_*`。
//! 参照が黙って落ちると、その語を含む文書がヒットしない（検索漏れ）。

use office_grep::criteria::SearchCriteria;
use office_grep::result::MatchResult;

use crate::common::build_zip;

/// `bytes` を `file_name` に書き、`pattern` を `start_search` で検索してヒットを返す
fn search_hits(file_name: &str, bytes: &[u8], pattern: &str) -> Vec<MatchResult> {
    use office_grep::searcher::{SearchMsg, start_search};

    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join(file_name), bytes).unwrap();
    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: pattern.to_string(),
        target_word: true,
        target_excel: true,
        search_timeout_secs: 60,
        ..Default::default()
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    start_search(criteria, tx, cancel);
    let mut hits = Vec::new();
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => hits.push(r),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    hits
}

fn docx_with_body_text(text: &str) -> Vec<u8> {
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"#
    );
    build_zip(&[("word/document.xml", &doc)])
}

#[test]
fn docx_body_numeric_char_ref_is_searchable() {
    let bytes = docx_with_body_text("東京&#12354;大阪");
    let hits = search_hits("a.docx", &bytes, "東京あ大阪");
    assert_eq!(hits.len(), 1, "数値文字参照を文字に戻して検索できること");
    assert_eq!(hits[0].sheet_or_section, "本文");
}

#[test]
fn docx_body_hex_char_ref_is_searchable() {
    let bytes = docx_with_body_text("東京&#x3042;大阪");
    let hits = search_hits("a.docx", &bytes, "東京あ大阪");
    assert_eq!(hits.len(), 1);
}

#[test]
fn docx_core_props_cdata_is_searchable() {
    let core = r#"<?xml version="1.0" encoding="UTF-8"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title><![CDATA[A & B]]></dc:title></cp:coreProperties>"#;
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>none</w:t></w:r></w:p></w:body></w:document>"#;
    let bytes = build_zip(&[("docProps/core.xml", core), ("word/document.xml", doc)]);
    let hits = search_hits("a.docx", &bytes, "A & B");
    assert_eq!(
        hits.len(),
        1,
        "CDATA の中身がプロパティとして検索できること"
    );
    assert_eq!(hits[0].sheet_or_section, "ドキュメントプロパティ");
}

#[test]
fn docx_shape_alt_text_with_undefined_reference_is_searchable() {
    // 属性値の未定義の参照（`&foo;`）で値全体が空になると、前後の語も検索できなくなる
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><w:body><w:p><w:r><w:drawing><wp:docPr id="1" name="fig" descr="東京&foo;大阪"/></w:drawing></w:r></w:p></w:body></w:document>"#;
    let bytes = build_zip(&[("word/document.xml", doc)]);
    let hits = search_hits("a.docx", &bytes, "東京&foo;大阪");
    assert_eq!(
        hits.len(),
        1,
        "未定義の参照は原文のまま残り、値全体が消えないこと"
    );
    assert_eq!(hits[0].sheet_or_section, "本文");
}

/// シート 1 枚とカスタムプロパティ 1 件の xlsx。セルと値のどちらにも「検証用語」が入る。
/// 引数は XML にそのまま埋め込む属性値（`target` は `xl/` からのシートの参照先）と、シートの ZIP 内の名前。
fn xlsx_with_raw_attrs(sheet: &str, prop: &str, target: &str, sheet_part: &str) -> Vec<u8> {
    let workbook = format!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="{sheet}" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="{target}"/></Relationships>"#
    );
    let custom = format!(
        r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"><property fmtid="x" pid="2" name="{prop}"><vt:lpwstr>検証用語の値</vt:lpwstr></property></Properties>"#
    );
    let worksheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>セルの検証用語</t></is></c></row></sheetData></worksheet>"#;
    build_zip(&[
        ("xl/workbook.xml", &workbook),
        ("xl/_rels/workbook.xml.rels", &rels),
        ("docProps/custom.xml", &custom),
        (sheet_part, worksheet),
    ])
}

/// シート名・カスタムプロパティの項目名・シートの参照先に、未定義の参照や閉じない `&` があっても、
/// 値全体は空にならない（空になると、項目やシートごと検索から漏れる）
#[test]
fn xlsx_names_and_targets_with_unresolved_references_are_kept() {
    const SHEET: &str = "worksheets/sheet1.xml";
    const PART: &str = "xl/worksheets/sheet1.xml";
    for (case, sheet, prop, target, part, want_sheet, want_prop) in [
        (
            "対照",
            "売上&amp;原価",
            "案件&amp;番号",
            SHEET,
            PART,
            "売上&原価",
            "案件&番号",
        ),
        (
            "シート名 未定義",
            "売上&foo;原価",
            "案件",
            SHEET,
            PART,
            "売上&foo;原価",
            "案件",
        ),
        (
            "シート名 裸の&",
            "売上&原価",
            "案件",
            SHEET,
            PART,
            "売上&原価",
            "案件",
        ),
        (
            "項目名 未定義",
            "集計",
            "案件&foo;番号",
            SHEET,
            PART,
            "集計",
            "案件&foo;番号",
        ),
        (
            "項目名 裸の&",
            "集計",
            "案件&番号",
            SHEET,
            PART,
            "集計",
            "案件&番号",
        ),
        (
            "参照先 裸の&",
            "集計",
            "案件",
            "worksheets/a&b.xml",
            "xl/worksheets/a&b.xml",
            "集計",
            "案件",
        ),
    ] {
        let bytes = xlsx_with_raw_attrs(sheet, prop, target, part);
        let hits = search_hits("a.xlsx", &bytes, "検証用語");
        let mut got: Vec<_> = hits
            .iter()
            .map(|h| (h.sheet_or_section.as_str(), h.location.as_str()))
            .collect();
        got.sort_unstable();
        let mut want = vec![(want_sheet, "A1"), ("ドキュメントプロパティ", want_prop)];
        want.sort_unstable();
        assert_eq!(got, want, "{case}");
    }
}
