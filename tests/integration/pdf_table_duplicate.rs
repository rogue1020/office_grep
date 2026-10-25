//! 罫線付きの表を含む PDF で、同じ語が二重にヒットしないことを確認する。
//!
//! # 背景
//!
//! pdf_oxide の `extract_text()` は `extract_tables: true` を内部で固定しており、
//! 検出した表領域のテキストを `Table::render_text()` で再出力する。
//! 二重出力を防ぐため、表セルに属する span は本文フローから除去されるが、
//! その判定は「セル bbox への包含（±0.1pt）」と「セルテキストとの完全一致」の
//! 2 段しかない。したがって **1 個の Tj が複数セルにまたがる span** は
//! どちらの網にもかからず本文フローに残り、表としても再出力されて重複する。
//!
//! # フィクスチャについて
//!
//! ここで使う PDF は **合成** である。固定幅フォントで 1 行を 1 個の Tj として
//! 描き、空白で列位置を揃えたうえで罫線を引く（旧来の帳票出力系プロデューサに
//! 見られるパターン）。`tests/fixtures/GIF/` の実 PDF 9 本はすべてタグ付き
//! （`/MarkInfo /Marked true`）で、タグ付き分岐では表の再出力自体が行われない
//! ため、この経路を踏まない。よってこのフィクスチャは
//! **「この不具合機構が存在すること」の証拠であって、実ファイルでの発生頻度の
//! 証拠ではない**。
//!
//! セルごとに Td で位置決めする一般的なプロデューサ（`per_cell` 変種）では
//! span が各セルに収まるため重複しない。これは回帰ガードとして併せて検証する。

use office_grep::criteria::SearchCriteria;
use office_grep::matcher::{build_fuzzy_pdf_pattern, build_pattern};
use office_grep::pdf::search_pdf_file;

/// 最小構成の PDF（タグなし・非圧縮・Courier）を組み立てる
///
/// `file_not_contains.rs`（DP-PDF-5 の合成 PDF テスト）からも再利用する
/// （`tests/integration/` は実ファイル fixture を使わない方針、`docs/TESTING.md` 参照）。
pub(crate) fn build_pdf(content: &str) -> Vec<u8> {
    let objects: [String; 5] = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
         /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
            .to_string(),
        format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            content.len() + 1,
            content
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".to_string(),
    ];

    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, obj).as_bytes());
    }
    let xref_pos = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for off in &offsets {
        out.extend_from_slice(format!("{:010} 00000 n \n", off).as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            xref_pos
        )
        .as_bytes(),
    );
    out
}

/// 3 列 × 3 行の罫線（x: 100..400、y: 625..700）
fn rules() -> String {
    let mut s = String::from("1 w\n");
    for y in [700, 675, 650, 625] {
        s.push_str(&format!("100 {y} m 400 {y} l S\n"));
    }
    for x in [100, 200, 300, 400] {
        s.push_str(&format!("{x} 625 m {x} 700 l S\n"));
    }
    s
}

const ROWS: [[&str; 3]; 3] = [
    ["Item", "Qty", "Price"],
    ["Widget", "12", "300"],
    ["Gadget", "7", "150"],
];
const BASELINES: [i32; 3] = [680, 655, 630];

fn wrap(body: String) -> String {
    let mut s = rules();
    s.push_str("BT /F1 12 Tf 110 755 Td (Quarterly report for the region) Tj ET\n");
    s.push_str(&body);
    s.push_str("BT /F1 12 Tf 110 590 Td (See the table above for details) Tj ET\n");
    s
}

/// 行まるごとを 1 個の Tj で描く（Courier 10pt = 1 文字 6pt、空白で列整列）
fn content_row_as_single_tj() -> String {
    let mut body = String::new();
    for (r, row) in ROWS.iter().enumerate() {
        let mut line = String::new();
        line.push_str(row[0]);
        while line.chars().count() < 17 {
            line.push(' ');
        }
        line.push_str(row[1]);
        while line.chars().count() < 34 {
            line.push(' ');
        }
        line.push_str(row[2]);
        body.push_str(&format!(
            "BT /F1 10 Tf 110 {} Td ({line}) Tj ET\n",
            BASELINES[r]
        ));
    }
    wrap(body)
}

/// セルごとに Td で位置決めして描く（一般的なプロデューサ）
fn content_cell_by_cell() -> String {
    let mut body = String::new();
    for (r, row) in ROWS.iter().enumerate() {
        for (c, cell) in row.iter().enumerate() {
            let x = 110 + c * 102;
            body.push_str(&format!(
                "BT /F1 10 Tf {x} {} Td ({cell}) Tj ET\n",
                BASELINES[r]
            ));
        }
    }
    wrap(body)
}

/// 合成 PDF を一時ファイルへ書き出し、`word` のヒット件数を返す
///
/// `fuzzy` = true で出荷時の既定パス（`pdf_fuzzy_whitespace` ON のページ単位マッチ）を通す。
/// `SearchCriteria::default()` は derive のため `pdf_fuzzy_whitespace = false`（行単位パス）。
/// `search_pdf_file` は `dispatch()` を経由しない直接呼び出しのため、実際の検索経路
/// （`searcher.rs::compile_patterns`）が fuzzy=true のとき `build_fuzzy_pdf_pattern` で
/// 変換したパターンを渡す、という配線をここでも再現する必要がある
/// （DP-PDF-5 修正前は `search_pdf_text` 内部で `criteria.search_pattern` から
/// 独自に再構築していたため、ここで渡す `pattern` の中身は無視されていた。
/// 修正後は渡した `pattern` がそのまま使われるため、意図的に追従する）。
fn hit_count(content: &str, word: &str, fuzzy: bool) -> usize {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作成できない");
    let path = dir.path().join("table.pdf");
    std::fs::write(&path, build_pdf(content)).expect("PDF を書き出せない");

    let criteria = SearchCriteria {
        search_pattern: word.to_string(),
        case_sensitive: true,
        pdf_fuzzy_whitespace: fuzzy,
        ..Default::default()
    };
    let pattern = if fuzzy {
        build_fuzzy_pdf_pattern(word, false, true, false).unwrap()
    } else {
        build_pattern(word, false, true, false).unwrap()
    };
    let matches = search_pdf_file(&path, &criteria, &pattern).expect("PDF 解析に失敗");
    matches.len()
}

/// フィクスチャが実際に表として検出されることを確かめる。
///
/// これが空だと「重複しない」テストは表を通らずに緑になり、
/// 上流のヒューリスティクス変更でガードが無言のまま死ぬ。
/// 本番経路の `extract_page_tables(..., text_fallback=false)` と同じ検出器・同じ
/// `text_fallback` を使う（パスのフィルタや `MAX_TABLE_EDGES` ガードまでは同一ではない）。
fn assert_table_detected(content: &str) {
    let doc = pdf_oxide::PdfDocument::from_bytes(build_pdf(content)).expect("PDF 解析に失敗");
    let config = pdf_oxide::structure::spatial_table_detector::TableDetectionConfig {
        text_fallback: false,
        ..Default::default()
    };
    let tables = doc
        .extract_tables_with_config(0, config)
        .expect("表検出に失敗");
    assert!(
        !tables.is_empty(),
        "合成フィクスチャが表として検出されていない。\
         このテストは表経路を通っておらず、ガードとして機能していない"
    );
}

#[test]
fn table_row_drawn_as_one_tj_is_not_hit_twice() {
    let content = content_row_as_single_tj();
    assert_table_detected(&content);
    // 前提確認: そもそも語が抽出できていること
    assert!(
        hit_count(&content, "Quarterly", false) >= 1,
        "本文が抽出できていない。フィクスチャが壊れている可能性がある"
    );
    assert_eq!(
        hit_count(&content, "Widget", false),
        1,
        "表セルの語が本文フローと表再出力の両方から返っている（重複ヒット・行単位パス）"
    );
    assert_eq!(
        hit_count(&content, "Widget", true),
        1,
        "表セルの語が本文フローと表再出力の両方から返っている（重複ヒット・fuzzy パス）"
    );
}

#[test]
fn table_drawn_cell_by_cell_is_not_hit_twice() {
    let content = content_cell_by_cell();
    assert_table_detected(&content);
    assert_eq!(
        hit_count(&content, "Widget", false),
        1,
        "セル単位描画の表で重複ヒットが発生している（行単位パス）"
    );
    assert_eq!(
        hit_count(&content, "Widget", true),
        1,
        "セル単位描画の表で重複ヒットが発生している（fuzzy パス）"
    );
}
