//! docx XML パーサーのユニットテスト
//! extract_paragraphs / extract_table_cells に XML 文字列を直接渡して検証する

use office_grep::word::docx::{extract_paragraphs, extract_table_cells};
use office_grep::xml_util::RunFilter;

/// 取り消し線スキップを有効にした RunFilter
fn skip_strike() -> RunFilter {
    RunFilter {
        skip_strikethrough: true,
        ..Default::default()
    }
}

// ─── extract_paragraphs ───────────────────────────────────────────

#[test]
fn paragraphs_plain_text() {
    let xml = r#"<root>
        <w:p><w:r><w:t>Hello</w:t></w:r></w:p>
        <w:p><w:r><w:t>World</w:t></w:r></w:p>
    </root>"#;
    let result = extract_paragraphs(xml, RunFilter::default()).unwrap();
    assert_eq!(result, vec!["Hello", "World"]);
}

#[test]
fn paragraphs_multiple_runs_concatenated() {
    // 同じ段落内の複数 run は連結される
    let xml = r#"<root>
        <w:p>
            <w:r><w:t>Foo</w:t></w:r>
            <w:r><w:t>Bar</w:t></w:r>
        </w:p>
    </root>"#;
    let result = extract_paragraphs(xml, RunFilter::default()).unwrap();
    assert_eq!(result, vec!["FooBar"]);
}

#[test]
fn paragraphs_skip_strikethrough_removes_struck_run() {
    // skip_strikethrough=true のとき <w:strike/> を持つ run は除外される
    let xml = r#"<root>
        <w:p>
            <w:r>
                <w:rPr><w:strike/></w:rPr>
                <w:t>struck</w:t>
            </w:r>
            <w:r><w:t>visible</w:t></w:r>
        </w:p>
    </root>"#;
    let result = extract_paragraphs(xml, skip_strike()).unwrap();
    assert_eq!(result, vec!["visible"]);
}

#[test]
fn paragraphs_skip_strikethrough_false_keeps_struck_run() {
    // skip_strikethrough=false のときは取り消し線テキストも残る
    let xml = r#"<root>
        <w:p>
            <w:r>
                <w:rPr><w:strike/></w:rPr>
                <w:t>struck</w:t>
            </w:r>
            <w:r><w:t>visible</w:t></w:r>
        </w:p>
    </root>"#;
    let result = extract_paragraphs(xml, RunFilter::default()).unwrap();
    assert_eq!(result, vec!["struckvisible"]);
}

#[test]
fn paragraphs_strike_explicit_off_keeps_text() {
    // val="0" は明示的 OFF → テキストは残る
    let xml = r#"<root>
        <w:p>
            <w:r>
                <w:rPr><w:strike w:val="0"/></w:rPr>
                <w:t>not struck</w:t>
            </w:r>
        </w:p>
    </root>"#;
    let result = extract_paragraphs(xml, skip_strike()).unwrap();
    assert_eq!(result, vec!["not struck"]);
}

#[test]
fn paragraphs_all_struck_returns_empty() {
    // 全 run が取り消し線 → 段落が空になり結果に含まれない
    let xml = r#"<root>
        <w:p>
            <w:r>
                <w:rPr><w:strike/></w:rPr>
                <w:t>gone</w:t>
            </w:r>
        </w:p>
    </root>"#;
    let result = extract_paragraphs(xml, skip_strike()).unwrap();
    assert!(result.is_empty());
}

#[test]
fn paragraphs_excludes_table_cell_text() {
    // テーブル内の段落は extract_paragraphs の結果に含まれない
    // （extract_table_cells 側の責務。両者を対で呼ぶことで重複を防ぐ）
    let xml = r#"<root>
        <w:tbl>
            <w:tr><w:tc><w:p><w:r><w:t>cell text</w:t></w:r></w:p></w:tc></w:tr>
        </w:tbl>
        <w:p><w:r><w:t>normal paragraph</w:t></w:r></w:p>
    </root>"#;
    let result = extract_paragraphs(xml, RunFilter::default()).unwrap();
    assert_eq!(result, vec!["normal paragraph".to_string()]);
}

#[test]
fn paragraphs_and_table_cells_have_no_overlap() {
    // extract_paragraphs と extract_table_cells を同じ XML に対して呼んでも
    // 同一テキストが両方に現れない（本文/H&F の重複ヒットバグの回帰テスト）
    let xml = r#"<root>
        <w:tbl>
            <w:tr><w:tc><w:p><w:r><w:t>uniquecellvalue</w:t></w:r></w:p></w:tc></w:tr>
        </w:tbl>
    </root>"#;
    let paras = extract_paragraphs(xml, RunFilter::default()).unwrap();
    let cells = extract_table_cells(xml, RunFilter::default()).unwrap();
    assert!(
        !paras.iter().any(|p| p.contains("uniquecellvalue")),
        "テーブル内容が段落側にも現れてはならない: {:?}",
        paras
    );
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0].3, "uniquecellvalue");
}

#[test]
fn paragraphs_nested_table_is_fully_excluded() {
    // ネストしたテーブル（表の中の表）も同様に除外される
    let xml = r#"<root>
        <w:tbl>
            <w:tr><w:tc>
                <w:tbl>
                    <w:tr><w:tc><w:p><w:r><w:t>nested cell</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            </w:tc></w:tr>
        </w:tbl>
    </root>"#;
    let result = extract_paragraphs(xml, RunFilter::default()).unwrap();
    assert!(
        result.is_empty(),
        "ネストした表の内容も除外される: {:?}",
        result
    );
}

#[test]
fn paragraphs_movefrom_text_still_captured() {
    // w:moveFrom/w:moveTo は <w:t>（<w:delText> ではない）を使うため、
    // 既存の run 抽出ロジックで特別扱いなしに拾える（ECMA-376 一次情報で確認済み）。
    // 移動元・移動先の両方に同じテキストが現れる仕様であり、挙動変更はしない。
    let xml = r#"<root>
        <w:p><w:moveFrom><w:r><w:t>moved sentence</w:t></w:r></w:moveFrom></w:p>
    </root>"#;
    let result = extract_paragraphs(xml, RunFilter::default()).unwrap();
    assert_eq!(result, vec!["moved sentence".to_string()]);
}

// ─── extract_table_cells ─────────────────────────────────────────

#[test]
fn table_cells_basic() {
    let xml = r#"<root>
        <w:tbl>
            <w:tr>
                <w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc>
            </w:tr>
            <w:tr>
                <w:tc><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc>
            </w:tr>
        </w:tbl>
    </root>"#;
    let result = extract_table_cells(xml, RunFilter::default()).unwrap();
    // (table_idx, row_idx, col_idx, text)
    assert_eq!(result.len(), 4);
    assert_eq!(result[0], (0, 0, 0, "A1".to_string()));
    assert_eq!(result[1], (0, 0, 1, "B1".to_string()));
    assert_eq!(result[2], (0, 1, 0, "A2".to_string()));
    assert_eq!(result[3], (0, 1, 1, "B2".to_string()));
}

#[test]
fn table_cells_skip_strikethrough() {
    let xml = r#"<root>
        <w:tbl>
            <w:tr>
                <w:tc>
                    <w:p>
                        <w:r>
                            <w:rPr><w:strike/></w:rPr>
                            <w:t>struck</w:t>
                        </w:r>
                        <w:r><w:t>kept</w:t></w:r>
                    </w:p>
                </w:tc>
            </w:tr>
        </w:tbl>
    </root>"#;
    let result = extract_table_cells(xml, skip_strike()).unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].3, "kept");
}

#[test]
fn table_cells_fully_struck_cell_excluded() {
    // セル内テキストが全て取り消し線 → セル自体が結果に含まれない
    let xml = r#"<root>
        <w:tbl>
            <w:tr>
                <w:tc>
                    <w:p>
                        <w:r>
                            <w:rPr><w:strike/></w:rPr>
                            <w:t>gone</w:t>
                        </w:r>
                    </w:p>
                </w:tc>
                <w:tc><w:p><w:r><w:t>visible</w:t></w:r></w:p></w:tc>
            </w:tr>
        </w:tbl>
    </root>"#;
    let result = extract_table_cells(xml, skip_strike()).unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].3, "visible");
}

#[test]
fn table_cells_nested_table_preserves_outer_cell_text_before_and_after() {
    // 外側セルにネストした表があり、その前後に外側セル自身のテキストがある場合、
    // 両方とも正しく抽出される（外側セルがサイレントに消えるバグの回帰）
    let xml = r#"<root>
        <w:tbl>
            <w:tr><w:tc>
                <w:p><w:r><w:t>OUTERBEFORE</w:t></w:r></w:p>
                <w:tbl>
                    <w:tr><w:tc><w:p><w:r><w:t>INNER</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:t>OUTERAFTER</w:t></w:r></w:p>
            </w:tc></w:tr>
        </w:tbl>
    </root>"#;
    let result = extract_table_cells(xml, RunFilter::default()).unwrap();
    assert_eq!(
        result.len(),
        2,
        "ネストしたセルと外側セルの2件が抽出されるはず: {:?}",
        result
    );
    assert_eq!(
        result[0],
        (0, 0, 0, "INNER".to_string()),
        "ネストしたセル自身は独立した行/列0として抽出される"
    );
    assert_eq!(
        result[1],
        (0, 0, 0, "OUTERBEFOREOUTERAFTER".to_string()),
        "外側セルはネスト表前後のテキストを両方保持するはず"
    );
}
