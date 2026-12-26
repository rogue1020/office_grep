//! 途中で壊れた XML の通知（DP-XML-9・DP-PARSER-16）の結合テスト。
//!
//! 手組みの ZIP を `start_search` に通し、パーサーからスキップ一覧までの配線ごと見る。
//! 単体テストは `src/` の `truncation_tests` が持つ。ここで見るのは次の 2 つ。
//!
//! - docx / pptx / xlsx のシート・ODP の `styles.xml` のように、読めた部分を検索して
//!   警告にするパートは、切れる前のヒットが残り、スキップ一覧に 1 行載ること
//! - xlsx の重要パートと ODF の `content.xml` のように、壊れていたらファイル全体を
//!   信用できないパートは、ヒットが 0 件で、理由にパート名が載ること
//!
//! どの形式も、整形式の対照（ヒットが出て、スキップ一覧が空）と対にする。
//! 切り方は 2 通り。閉じタグの欠落（入力がそこで終わる）と、終了タグの不一致（`<a>x</b>`）。

use office_grep::criteria::SearchCriteria;
use office_grep::result::MatchResult;

use crate::common::build_zip;

/// フィクスチャの中で探す語。固有の語にして、偶然のヒットで通らないようにする
const HIT_WORD: &str = "XMLCUTHITWORD";

/// 壊れ方
#[derive(Clone, Copy, Debug)]
enum Cut {
    /// 整形式のまま（対照）
    None,
    /// 閉じタグが欠けて入力が終わる
    MissingClose,
    /// 終了タグが対応しない（`<a>x</b>`）
    MismatchedEnd,
}

const BROKEN_CUTS: [Cut; 2] = [Cut::MissingClose, Cut::MismatchedEnd];

/// `prefix`（切れる前に読める部分）と `tail`（残りの閉じタグ）から、`cut` に応じた XML を作る
fn xml(prefix: &str, tail: &str, cut: Cut) -> String {
    match cut {
        Cut::None => format!("{prefix}{tail}"),
        Cut::MissingClose => prefix.to_string(),
        Cut::MismatchedEnd => format!("{prefix}</bogus>"),
    }
}

/// 検索の結果
struct Outcome {
    hits: Vec<MatchResult>,
    /// `SearchMsg::Skipped` の理由
    skipped: Vec<String>,
    /// `SearchMsg::Error` の文言
    errors: Vec<String>,
}

/// `bytes` を `file_name` に書いて `start_search` で検索する
fn search(file_name: &str, bytes: &[u8]) -> Outcome {
    use office_grep::searcher::{SearchMsg, start_search};

    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join(file_name), bytes).unwrap();
    let criteria = SearchCriteria {
        folder_path: dir.path().to_path_buf(),
        search_pattern: HIT_WORD.to_string(),
        target_excel: true,
        target_word: true,
        target_powerpoint: true,
        search_timeout_secs: 60,
        ..Default::default()
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    start_search(criteria, tx, cancel);
    let mut out = Outcome {
        hits: Vec::new(),
        skipped: Vec::new(),
        errors: Vec::new(),
    };
    loop {
        match rx.recv().unwrap() {
            SearchMsg::Result(r) => out.hits.push(r),
            SearchMsg::Skipped(_, reason) => out.skipped.push(reason),
            SearchMsg::Error(e) => out.errors.push(e),
            SearchMsg::Done => break,
            _ => {}
        }
    }
    out
}

const TRUNCATED_REASON: &str = "XML が途中で壊れています";
const BROKEN_REASON: &str = "壊れています";

/// 読めた部分は検索し、警告として 1 行載るべき打ち切りの検査。
/// ヒットは `expected_hits` 件残り、スキップ一覧は `part` と固定文言を含む 1 行だけ。
fn assert_warned(out: &Outcome, expected_hits: usize, part: &str, label: &str) {
    assert!(out.errors.is_empty(), "{label}: {:?}", out.errors);
    assert_eq!(
        out.hits.len(),
        expected_hits,
        "{label}: 切れる前のヒットは残ること"
    );
    assert_eq!(
        out.skipped.len(),
        1,
        "{label}: スキップ一覧に 1 行で載ること: {:?}",
        out.skipped
    );
    assert!(
        out.skipped[0].contains(part) && out.skipped[0].contains(TRUNCATED_REASON),
        "{label}: どのパートがどう壊れたかが分かること: {}",
        out.skipped[0]
    );
}

/// ファイル全体が失敗する打ち切りの検査。ヒットは 0 件で、理由にパート名と
/// 「壊れています」が載り、途中までの内容は通知なしで「成功」として出ないこと。
fn assert_whole_file_failed(out: &Outcome, part: &str, label: &str) {
    assert!(out.hits.is_empty(), "{label}: ヒットは 0 件");
    // ファイル全体の失敗は、スキップ一覧（「エラー」タブ）に理由つきで 1 行載る
    // （`s2_oversized_workbook_is_reported_with_the_real_reason` と同じ経路）
    assert!(out.errors.is_empty(), "{label}: {:?}", out.errors);
    assert_eq!(
        out.skipped.len(),
        1,
        "{label}: 理由が 1 件載ること: {:?}",
        out.skipped
    );
    let reasons = &out.skipped;
    assert!(
        reasons[0].contains(part) && reasons[0].contains(BROKEN_REASON),
        "{label}: パート名と理由が載ること: {}",
        reasons[0]
    );
    assert!(
        !reasons[0].contains(TRUNCATED_REASON),
        "{label}: 警告ではなく、ファイル全体の失敗の文言であること: {}",
        reasons[0]
    );
}

/// 整形式の対照: ヒットが `expected_hits` 件で、スキップ一覧もエラーも空
fn assert_clean(out: &Outcome, expected_hits: usize, label: &str) {
    assert_eq!(out.hits.len(), expected_hits, "{label}: ヒット数");
    assert!(
        out.skipped.is_empty() && out.errors.is_empty(),
        "{label}: 整形式で警告・エラーが出ないこと: skipped={:?} errors={:?}",
        out.skipped,
        out.errors
    );
}

// ─── docx ──────────────────────────────────────────────────────────

const DOCX_PREFIX: &str = r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>XMLCUTHITWORD</w:t></w:r></w:p>"#;
const DOCX_TAIL: &str = r#"<w:p><w:r><w:t>after the cut</w:t></w:r></w:p></w:body></w:document>"#;

fn docx(cut: Cut) -> Vec<u8> {
    build_zip(&[("word/document.xml", &xml(DOCX_PREFIX, DOCX_TAIL, cut))])
}

#[test]
fn docx_intact_document_has_hit_and_no_warning() {
    assert_clean(&search("a.docx", &docx(Cut::None)), 1, "docx");
}

#[test]
fn docx_truncated_document_keeps_earlier_hit_and_warns() {
    for cut in BROKEN_CUTS {
        let out = search("a.docx", &docx(cut));
        assert_warned(&out, 1, "word/document.xml", &format!("docx {cut:?}"));
    }
}

const DOCX_HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>XMLCUTHITWORD</w:t></w:r></w:p></w:hdr>"#;

const MISSING_BODY_REASON: &str = "本文のパート（word/document.xml）がありません";

/// 本文のパートが ZIP に無いときは、黙って 0 件にせず警告を出す。
/// 他のパート（ヘッダー）の検索は続き、ヒットは残る。
#[test]
fn docx_missing_document_part_warns_and_keeps_header_hit() {
    let out = search("a.docx", &build_zip(&[("word/header1.xml", DOCX_HEADER)]));
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.hits.len(), 1, "ヘッダーのヒットは残ること");
    assert_eq!(out.hits[0].sheet_or_section, "ヘッダー");
    assert_eq!(out.skipped.len(), 1, "警告 1 行: {:?}", out.skipped);
    assert!(
        out.skipped[0].contains(MISSING_BODY_REASON),
        "本文が無いことが分かること: {}",
        out.skipped[0]
    );
}

/// document.xml だけが無い最小の docx でも警告が出る（ヒットは 0 件）
#[test]
fn docx_missing_document_part_alone_warns() {
    let out = search("a.docx", &build_zip(&[("word/styles.xml", "<w:styles/>")]));
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert!(out.hits.is_empty());
    assert_eq!(out.skipped.len(), 1, "警告 1 行: {:?}", out.skipped);
    assert!(
        out.skipped[0].contains(MISSING_BODY_REASON),
        "{}",
        out.skipped[0]
    );
}

// ─── pptx ──────────────────────────────────────────────────────────

const PPTX_PREFIX: &str = r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>XMLCUTHITWORD</a:t></a:r></a:p>"#;
const PPTX_TAIL: &str = r#"<a:p><a:r><a:t>after the cut</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;

fn pptx(cut: Cut) -> Vec<u8> {
    build_zip(&[("ppt/slides/slide1.xml", &xml(PPTX_PREFIX, PPTX_TAIL, cut))])
}

#[test]
fn pptx_intact_slide_has_hit_and_no_warning() {
    assert_clean(&search("a.pptx", &pptx(Cut::None)), 1, "pptx");
}

#[test]
fn pptx_truncated_slide_keeps_earlier_hit_and_warns() {
    for cut in BROKEN_CUTS {
        let out = search("a.pptx", &pptx(cut));
        assert_warned(&out, 1, "ppt/slides/slide1.xml", &format!("pptx {cut:?}"));
    }
}

// ─── xlsx ──────────────────────────────────────────────────────────

const XLSX_WORKBOOK_PREFIX: &str = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><workbookPr/><sheets><sheet name="Broken" sheetId="1" r:id="rId1"/><sheet name="Healthy" sheetId="2" r:id="rId2"/>"#;
const XLSX_WORKBOOK_TAIL: &str = "</sheets></workbook>";

const XLSX_RELS_PREFIX: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="worksheets/sheet2.xml"/>"#;
const XLSX_RELS_TAIL: &str = "</Relationships>";

const XLSX_STYLES_PREFIX: &str = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="1"><xf numFmtId="0"/></cellXfs>"#;
const XLSX_STYLES_TAIL: &str = "</styleSheet>";

const XLSX_SST_PREFIX: &str = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="1" uniqueCount="1"><si><t>XMLCUTHITWORD</t></si>"#;
const XLSX_SST_TAIL: &str = "</sst>";

/// 切れる前にヒットのセルがあるシート
const XLSX_SHEET_PREFIX: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>XMLCUTHITWORD</t></is></c>"#;
const XLSX_SHEET_TAIL: &str =
    r#"<c r="B1" t="inlineStr"><is><t>after the cut</t></is></c></row></sheetData></worksheet>"#;

/// 整形式の 2 シートのブック。`replace` で指定したパートだけ内容を差し替える
fn xlsx_with(replace: &[(&str, String)]) -> Vec<u8> {
    let mut entries: Vec<(&str, String)> = vec![
        (
            "xl/workbook.xml",
            xml(XLSX_WORKBOOK_PREFIX, XLSX_WORKBOOK_TAIL, Cut::None),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            xml(XLSX_RELS_PREFIX, XLSX_RELS_TAIL, Cut::None),
        ),
        (
            "xl/styles.xml",
            xml(XLSX_STYLES_PREFIX, XLSX_STYLES_TAIL, Cut::None),
        ),
        (
            "xl/worksheets/sheet1.xml",
            xml(XLSX_SHEET_PREFIX, XLSX_SHEET_TAIL, Cut::None),
        ),
        (
            "xl/worksheets/sheet2.xml",
            xml(XLSX_SHEET_PREFIX, XLSX_SHEET_TAIL, Cut::None),
        ),
    ];
    for (name, content) in replace {
        match entries.iter_mut().find(|(n, _)| n == name) {
            Some(e) => e.1 = content.clone(),
            None => entries.push((name, content.clone())),
        }
    }
    let borrowed: Vec<(&str, &str)> = entries.iter().map(|(n, c)| (*n, c.as_str())).collect();
    build_zip(&borrowed)
}

fn sheet_names(out: &Outcome) -> Vec<&str> {
    let mut names: Vec<&str> = out
        .hits
        .iter()
        .map(|h| h.sheet_or_section.as_str())
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn xlsx_intact_workbook_has_hits_and_no_warning() {
    let out = search("a.xlsx", &xlsx_with(&[]));
    assert_clean(&out, 2, "xlsx");
    assert_eq!(sheet_names(&out), ["Broken", "Healthy"]);
}

#[test]
fn xlsx_intact_workbook_with_shared_strings_has_no_warning() {
    // 重要パートの対照。sharedStrings.xml を持つ整形式のブックで警告が出ないこと
    let sst = xml(XLSX_SST_PREFIX, XLSX_SST_TAIL, Cut::None);
    let out = search("a.xlsx", &xlsx_with(&[("xl/sharedStrings.xml", sst)]));
    assert_eq!(out.hits.len(), 2, "シート 2 枚のヒット");
    assert!(out.skipped.is_empty() && out.errors.is_empty());
}

#[test]
fn xlsx_truncated_sheet_keeps_other_sheet_and_earlier_hit_and_warns() {
    for cut in BROKEN_CUTS {
        let broken = xml(XLSX_SHEET_PREFIX, XLSX_SHEET_TAIL, cut);
        let out = search(
            "a.xlsx",
            &xlsx_with(&[("xl/worksheets/sheet1.xml", broken)]),
        );
        let label = format!("xlsx sheet {cut:?}");
        assert_warned(&out, 2, "xl/worksheets/sheet1.xml", &label);
        // 壊れていないシートと、壊れたシートの切れる前の両方が残る
        assert_eq!(sheet_names(&out), ["Broken", "Healthy"], "{label}");
    }
}

#[test]
fn xlsx_truncated_critical_part_fails_the_whole_file() {
    let critical: [(&str, &str, &str); 4] = [
        ("xl/styles.xml", XLSX_STYLES_PREFIX, XLSX_STYLES_TAIL),
        ("xl/sharedStrings.xml", XLSX_SST_PREFIX, XLSX_SST_TAIL),
        ("xl/workbook.xml", XLSX_WORKBOOK_PREFIX, XLSX_WORKBOOK_TAIL),
        (
            "xl/_rels/workbook.xml.rels",
            XLSX_RELS_PREFIX,
            XLSX_RELS_TAIL,
        ),
    ];
    for (part, prefix, tail) in critical {
        for cut in BROKEN_CUTS {
            let out = search("a.xlsx", &xlsx_with(&[(part, xml(prefix, tail, cut))]));
            assert_whole_file_failed(&out, part, &format!("{part} {cut:?}"));
        }
    }
}

// ─── ODF ───────────────────────────────────────────────────────────

const ODF_NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0""#;

/// ODF の `content.xml`。`body_prefix` は本文の切れる前の部分、`body_tail` は本文の残りと閉じタグ
fn odf_content(body_prefix: &str, body_tail: &str, cut: Cut) -> String {
    let prefix = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content {ODF_NS}><office:body>{body_prefix}"#
    );
    let tail = format!("{body_tail}</office:body></office:document-content>");
    xml(&prefix, &tail, cut)
}

const ODT_BODY_PREFIX: &str = "<office:text><text:p>XMLCUTHITWORD</text:p>";
const ODT_BODY_TAIL: &str = "<text:p>after the cut</text:p></office:text>";

const ODS_BODY_PREFIX: &str = r#"<office:spreadsheet><table:table table:name="Sheet1"><table:table-row><table:table-cell><text:p>XMLCUTHITWORD</text:p></table:table-cell>"#;
const ODS_BODY_TAIL: &str = "</table:table-row></table:table></office:spreadsheet>";

const ODP_BODY_PREFIX: &str =
    "<office:presentation><draw:page><draw:frame><draw:text-box><text:p>XMLCUTHITWORD</text:p>";
const ODP_BODY_TAIL: &str = "</draw:text-box></draw:frame></draw:page></office:presentation>";

fn odf(
    file_name: &str,
    body_prefix: &str,
    body_tail: &str,
    cut: Cut,
    extra: &[(&str, String)],
) -> Outcome {
    let content = odf_content(body_prefix, body_tail, cut);
    let mut entries: Vec<(&str, &str)> = vec![("content.xml", content.as_str())];
    entries.extend(extra.iter().map(|(n, c)| (*n, c.as_str())));
    search(file_name, &build_zip(&entries))
}

/// (ファイル名, 本文の切れる前の部分, 本文の残り)
const ODF_FORMATS: [(&str, &str, &str); 3] = [
    ("a.odt", ODT_BODY_PREFIX, ODT_BODY_TAIL),
    ("a.ods", ODS_BODY_PREFIX, ODS_BODY_TAIL),
    ("a.odp", ODP_BODY_PREFIX, ODP_BODY_TAIL),
];

#[test]
fn odf_intact_content_has_hit_and_no_warning() {
    for (file_name, prefix, tail) in ODF_FORMATS {
        let out = odf(file_name, prefix, tail, Cut::None, &[]);
        assert_clean(&out, 1, file_name);
    }
}

#[test]
fn odf_truncated_content_fails_the_whole_file() {
    for (file_name, prefix, tail) in ODF_FORMATS {
        for cut in BROKEN_CUTS {
            let out = odf(file_name, prefix, tail, cut, &[]);
            assert_whole_file_failed(&out, "content.xml", &format!("{file_name} {cut:?}"));
        }
    }
}

/// ODP のマスタースライド（`styles.xml`）。ヒットの語を含む
const ODP_STYLES_PREFIX: &str = r#"<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:master-styles><style:master-page><draw:frame><draw:text-box><text:p>XMLCUTHITWORD</text:p>"#;
const ODP_STYLES_TAIL: &str = "</draw:text-box></draw:frame></style:master-page></office:master-styles></office:document-styles>";

fn odp_with_styles(cut: Cut) -> Outcome {
    odf(
        "a.odp",
        ODP_BODY_PREFIX,
        ODP_BODY_TAIL,
        Cut::None,
        &[("styles.xml", xml(ODP_STYLES_PREFIX, ODP_STYLES_TAIL, cut))],
    )
}

#[test]
fn odp_intact_styles_has_content_and_master_hits_and_no_warning() {
    // content.xml とマスタースライドの 2 件
    let out = odp_with_styles(Cut::None);
    assert_clean(&out, 2, "odp styles");
    let mut sections: Vec<&str> = out
        .hits
        .iter()
        .map(|h| h.sheet_or_section.as_str())
        .collect();
    sections.sort_unstable();
    assert_eq!(sections, ["スライド1", "マスター"]);
}

#[test]
fn odp_truncated_styles_does_not_fail_the_file_and_warns() {
    for cut in BROKEN_CUTS {
        // ファイルは失敗せず、content.xml のヒットが残る。マスターのヒットは切れる前の段落なので残る
        let out = odp_with_styles(cut);
        let label = format!("odp styles {cut:?}");
        assert_warned(&out, 2, "styles.xml", &label);
        let mut sections: Vec<&str> = out
            .hits
            .iter()
            .map(|h| h.sheet_or_section.as_str())
            .collect();
        sections.sort_unstable();
        assert_eq!(sections, ["スライド1", "マスター"], "{label}");
    }
}
