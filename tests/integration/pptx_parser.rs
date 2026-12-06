//! pptx DrawingML パーサーのユニットテスト
//! extract_paragraphs に DrawingML XML 文字列を直接渡して検証する

use office_grep::powerpoint::pptx::{
    extract_hf_placeholders, extract_non_hf_paragraphs, extract_paragraphs,
};
use office_grep::result::ItemType;

// ─── extract_paragraphs ───────────────────────────────────────────

#[test]
fn paragraphs_plain_text() {
    let xml = r#"<root>
        <a:p><a:r><a:t>Hello</a:t></a:r></a:p>
        <a:p><a:r><a:t>World</a:t></a:r></a:p>
    </root>"#;
    let result = extract_paragraphs(xml, false).unwrap();
    assert_eq!(result, vec!["Hello", "World"]);
}

#[test]
fn paragraphs_multiple_runs_concatenated() {
    let xml = r#"<root>
        <a:p>
            <a:r><a:t>Foo</a:t></a:r>
            <a:r><a:t>Bar</a:t></a:r>
        </a:p>
    </root>"#;
    let result = extract_paragraphs(xml, false).unwrap();
    assert_eq!(result, vec!["FooBar"]);
}

#[test]
fn paragraphs_skip_single_strike() {
    // sngStrike → 除外
    let xml = r#"<root>
        <a:p>
            <a:r>
                <a:rPr strike="sngStrike"/>
                <a:t>struck</a:t>
            </a:r>
            <a:r>
                <a:rPr/>
                <a:t>visible</a:t>
            </a:r>
        </a:p>
    </root>"#;
    let result = extract_paragraphs(xml, true).unwrap();
    assert_eq!(result, vec!["visible"]);
}

#[test]
fn paragraphs_skip_double_strike() {
    // dblStrike → 除外
    let xml = r#"<root>
        <a:p>
            <a:r>
                <a:rPr strike="dblStrike"/>
                <a:t>struck</a:t>
            </a:r>
            <a:r><a:t>ok</a:t></a:r>
        </a:p>
    </root>"#;
    let result = extract_paragraphs(xml, true).unwrap();
    assert_eq!(result, vec!["ok"]);
}

#[test]
fn paragraphs_no_strike_attr_keeps_text() {
    // strike 属性なし → 残る
    let xml = r#"<root>
        <a:p>
            <a:r>
                <a:rPr lang="ja-JP"/>
                <a:t>no strike</a:t>
            </a:r>
        </a:p>
    </root>"#;
    let result = extract_paragraphs(xml, true).unwrap();
    assert_eq!(result, vec!["no strike"]);
}

#[test]
fn paragraphs_nostrike_value_keeps_text() {
    // strike="noStrike" → 残る
    let xml = r#"<root>
        <a:p>
            <a:r>
                <a:rPr strike="noStrike"/>
                <a:t>not struck</a:t>
            </a:r>
        </a:p>
    </root>"#;
    let result = extract_paragraphs(xml, true).unwrap();
    assert_eq!(result, vec!["not struck"]);
}

#[test]
fn paragraphs_skip_false_keeps_struck() {
    // skip_strikethrough=false のとき sngStrike でも残る
    let xml = r#"<root>
        <a:p>
            <a:r>
                <a:rPr strike="sngStrike"/>
                <a:t>struck</a:t>
            </a:r>
        </a:p>
    </root>"#;
    let result = extract_paragraphs(xml, false).unwrap();
    assert_eq!(result, vec!["struck"]);
}

#[test]
fn paragraphs_all_struck_returns_empty() {
    let xml = r#"<root>
        <a:p>
            <a:r>
                <a:rPr strike="sngStrike"/>
                <a:t>gone</a:t>
            </a:r>
        </a:p>
    </root>"#;
    let result = extract_paragraphs(xml, true).unwrap();
    assert!(result.is_empty());
}

// ─── extract_hf_placeholders ─────────────────────────────────────

#[test]
fn hf_placeholders_detects_footer() {
    let xml = r#"<root xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
        <p:sp>
            <p:nvSpPr><p:nvPr><p:ph type="ftr"/></p:nvPr></p:nvSpPr>
            <p:txBody><a:p><a:r><a:t>footer_text</a:t></a:r></a:p></p:txBody>
        </p:sp>
    </root>"#;
    let result = extract_hf_placeholders(xml, false).unwrap();
    assert_eq!(result, vec![(ItemType::Footer, "footer_text".to_string())]);
}

#[test]
fn hf_placeholders_detects_header() {
    let xml = r#"<root xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
        <p:sp>
            <p:nvSpPr><p:nvPr><p:ph type="hdr"/></p:nvPr></p:nvSpPr>
            <p:txBody><a:p><a:r><a:t>header_text</a:t></a:r></a:p></p:txBody>
        </p:sp>
    </root>"#;
    let result = extract_hf_placeholders(xml, false).unwrap();
    assert_eq!(result, vec![(ItemType::Header, "header_text".to_string())]);
}

#[test]
fn hf_placeholders_ignores_non_hf_shapes() {
    let xml = r#"<root xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
        <p:sp>
            <p:nvSpPr><p:nvPr><p:ph type="body"/></p:nvPr></p:nvSpPr>
            <p:txBody><a:p><a:r><a:t>body_text</a:t></a:r></a:p></p:txBody>
        </p:sp>
    </root>"#;
    let result = extract_hf_placeholders(xml, false).unwrap();
    assert!(result.is_empty());
}

#[test]
fn hf_placeholders_empty_text_ignored() {
    let xml = r#"<root xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
        <p:sp>
            <p:nvSpPr><p:nvPr><p:ph type="ftr"/></p:nvPr></p:nvSpPr>
            <p:txBody><a:p/></p:txBody>
        </p:sp>
    </root>"#;
    let result = extract_hf_placeholders(xml, false).unwrap();
    assert!(result.is_empty());
}

// ─── extract_non_hf_paragraphs ───────────────────────────────────

#[test]
fn non_hf_paragraphs_excludes_footer_shape() {
    let xml = r#"<root xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
        <p:sp>
            <p:nvSpPr><p:nvPr><p:ph type="ftr"/></p:nvPr></p:nvSpPr>
            <p:txBody><a:p><a:r><a:t>footer</a:t></a:r></a:p></p:txBody>
        </p:sp>
        <p:sp>
            <p:nvSpPr><p:nvPr><p:ph type="body"/></p:nvPr></p:nvSpPr>
            <p:txBody><a:p><a:r><a:t>body_text</a:t></a:r></a:p></p:txBody>
        </p:sp>
    </root>"#;
    let result = extract_non_hf_paragraphs(xml, false).unwrap();
    assert_eq!(result, vec!["body_text"]);
}

#[test]
fn non_hf_paragraphs_includes_shape_without_ph() {
    let xml = r#"<root xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
        <p:sp>
            <p:txBody><a:p><a:r><a:t>textbox</a:t></a:r></a:p></p:txBody>
        </p:sp>
    </root>"#;
    let result = extract_non_hf_paragraphs(xml, false).unwrap();
    assert_eq!(result, vec!["textbox"]);
}

// ─── <a:br> 改行対応 ─────────────────────────────────────────────

#[test]
fn paragraphs_br_inserts_newline() {
    // <a:br/> は段落内改行としてバッファに \n を挿入する
    let xml = r#"<root>
        <a:p>
            <a:r><a:t>line1</a:t></a:r>
            <a:br/>
            <a:r><a:t>line2</a:t></a:r>
        </a:p>
    </root>"#;
    let result = extract_paragraphs(xml, false).unwrap();
    assert_eq!(result, vec!["line1\nline2"]);
}

#[test]
fn paragraphs_br_skip_strikethrough_preserved() {
    // skip_strikethrough=true でも <a:br> 自体は除去されない
    let xml = r#"<root>
        <a:p>
            <a:r><a:rPr strike="sngStrike"/><a:t>struck</a:t></a:r>
            <a:br/>
            <a:r><a:t>visible</a:t></a:r>
        </a:p>
    </root>"#;
    let result = extract_paragraphs(xml, true).unwrap();
    // "struck" は除去、br は改行として残るが trim で消える → "visible"
    assert_eq!(result, vec!["visible"]);
}
