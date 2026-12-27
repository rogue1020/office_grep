//! OOXML のパートを、固定の名前ではなく `_rels` の種類で探すことの確認
//! （`ARCHITECTURE.md` DP-PARSER-18）。

use office_grep::criteria::SearchCriteria;
use office_grep::matcher::build_pattern;
use office_grep::result::{ItemType, MatchResult};

use crate::common::{build_zip, write_tempfile};

const T: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
const S: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships/";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG_CORE: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
const SLICER: &str = "http://schemas.microsoft.com/office/2007/relationships/slicer";
const CHART_EX: &str = "http://schemas.microsoft.com/office/2014/relationships/chartEx";
const MODERN_COMMENTS: &str = "http://schemas.microsoft.com/office/2018/10/relationships/comments";

const SML: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const WML: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const PML: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const DML: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const CX: &str = "http://schemas.microsoft.com/office/drawing/2014/chartex";
const DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";

// ─── 部品の組み立て ───────────────────────────────────────────

/// `(Id, Type, Target)` の参照。Type が空なら属性を書かない。Target の後ろに
/// ` TargetMode="External"` を付けたいときは `ext()` を使う。
struct R {
    id: String,
    kind: String,
    target: String,
    external: bool,
}

fn r(id: &str, kind: impl Into<String>, target: &str) -> R {
    R {
        id: id.to_string(),
        kind: kind.into(),
        target: target.to_string(),
        external: false,
    }
}

fn ext(id: &str, kind: impl Into<String>, target: &str) -> R {
    R {
        external: true,
        ..r(id, kind, target)
    }
}

fn rels(list: &[R]) -> String {
    let mut s = String::from(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    for x in list {
        s.push_str(&format!(r#"<Relationship Id="{}""#, x.id));
        if !x.kind.is_empty() {
            s.push_str(&format!(r#" Type="{}""#, x.kind));
        }
        s.push_str(&format!(r#" Target="{}""#, x.target));
        if x.external {
            s.push_str(r#" TargetMode="External""#);
        }
        s.push_str("/>");
    }
    s.push_str("</Relationships>");
    s
}

fn core(title: &str) -> String {
    format!(
        r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{title}</dc:title></cp:coreProperties>"#
    )
}

fn app(company: &str) -> String {
    format!(
        r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Company>{company}</Company></Properties>"#
    )
}

fn custom(value: &str) -> String {
    format!(
        r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"><property name="部署"><lpwstr>{value}</lpwstr></property></Properties>"#
    )
}

fn workbook(sheet_name: &str) -> String {
    format!(
        r#"<workbook xmlns="{SML}" xmlns:r="{R_NS}"><sheets><sheet name="{sheet_name}" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    )
}

fn sheet(cell: &str) -> String {
    format!(
        r#"<worksheet xmlns="{SML}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>{cell}</t></is></c></row></sheetData></worksheet>"#
    )
}

fn shared_sheet() -> String {
    format!(
        r#"<worksheet xmlns="{SML}"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" s="1"><v>45000</v></c></row></sheetData></worksheet>"#
    )
}

fn sst(text: &str) -> String {
    format!(r#"<sst xmlns="{SML}"><si><t>{text}</t></si></sst>"#)
}

/// 2 番目の書式が日付のスタイル
const DATE_STYLES: &str = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/></cellXfs></styleSheet>"#;

fn drawing(text: &str) -> String {
    format!(
        r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{DML}"><xdr:sp><xdr:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></xdr:txBody></xdr:sp></xdr:wsDr>"#
    )
}

fn chart(text: &str) -> String {
    format!(
        r#"<c:chartSpace xmlns:c="{CHART}" xmlns:a="{DML}"><c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>{text}</a:t></a:r></a:p></c:rich></c:tx></c:title></c:chart></c:chartSpace>"#
    )
}

fn chart_ex(text: &str) -> String {
    format!(
        r#"<cx:chartSpace xmlns:cx="{CX}" xmlns:a="{DML}"><cx:chart><cx:title><cx:tx><cx:rich><a:p><a:r><a:t>{text}</a:t></a:r></a:p></cx:rich></cx:tx></cx:title></cx:chart></cx:chartSpace>"#
    )
}

fn comments(text: &str) -> String {
    format!(
        r#"<comments xmlns="{SML}"><commentList><comment ref="B2"><text><t>{text}</t></text></comment></commentList></comments>"#
    )
}

fn table(name: &str) -> String {
    format!(r#"<table xmlns="{SML}" name="{name}" displayName="{name}"/>"#)
}

fn slicer(name: &str) -> String {
    format!(
        r#"<slicers xmlns="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><slicer name="{name}"/></slicers>"#
    )
}

fn document(text: &str) -> String {
    format!(
        r#"<w:document xmlns:w="{WML}"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"#
    )
}

fn wml_part(root: &str, text: &str) -> String {
    format!(r#"<w:{root} xmlns:w="{WML}"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:{root}>"#)
}

fn docx_comments(text: &str) -> String {
    format!(
        r#"<w:comments xmlns:w="{WML}"><w:comment w:id="0"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:comment></w:comments>"#
    )
}

fn diagram(text: &str) -> String {
    format!(
        r#"<dgm:dataModel xmlns:dgm="{DGM}" xmlns:a="{DML}"><dgm:ptLst><dgm:pt><dgm:t><a:p><a:r><a:t>{text}</a:t></a:r></a:p></dgm:t></dgm:pt></dgm:ptLst></dgm:dataModel>"#
    )
}

/// `rids` は `p:sldId` の `r:id`。`p14:sldId` を持つセクションも付ける
fn presentation(section: &str, rids: &[&str]) -> String {
    let ids: String = rids
        .iter()
        .enumerate()
        .map(|(i, rid)| format!(r#"<p:sldId id="{}" r:id="{rid}"/>"#, 256 + i))
        .collect();
    format!(
        r#"<p:presentation xmlns:p="{PML}" xmlns:r="{R_NS}" xmlns:p14="http://schemas.microsoft.com/office/powerpoint/2010/main"><p:sldIdLst>{ids}</p:sldIdLst><p:extLst><p:ext><p14:sectionLst><p14:section name="{section}"><p14:sldIdLst><p14:sldId id="256"/><p14:sldId id="257"/></p14:sldIdLst></p14:section></p14:sectionLst></p:ext></p:extLst></p:presentation>"#
    )
}

fn pml_part(root: &str, show: bool, text: &str) -> String {
    let attr = if show { "" } else { r#" show="0""# };
    format!(
        r#"<p:{root} xmlns:p="{PML}" xmlns:a="{DML}"{attr}><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:{root}>"#
    )
}

fn slide(text: &str) -> String {
    pml_part("sld", true, text)
}

fn hidden_slide(text: &str) -> String {
    pml_part("sld", false, text)
}

fn notes(text: &str) -> String {
    pml_part("notes", true, text)
}

fn pptx_comment(text: &str) -> String {
    format!(r#"<p:cmLst xmlns:p="{PML}"><p:cm><p:text>{text}</p:text></p:cm></p:cmLst>"#)
}

// ─── 検索 ─────────────────────────────────────────────────────

struct Found {
    hits: Vec<MatchResult>,
    warnings: Vec<String>,
}

impl Found {
    /// `value` のヒットがちょうど 1 件あり、場所の表示が一致すること
    #[track_caller]
    fn one(&self, value: &str, section: &str, location: &str, item_type: ItemType) {
        let found: Vec<_> = self.hits.iter().filter(|h| h.full_value == value).collect();
        assert_eq!(found.len(), 1, "{value}: {:?}", self.values());
        assert_eq!(
            (
                found[0].sheet_or_section.as_str(),
                found[0].location.as_str(),
                &found[0].item_type
            ),
            (section, location, &item_type),
            "{value}"
        );
    }

    fn values(&self) -> Vec<&str> {
        self.hits.iter().map(|h| h.full_value.as_str()).collect()
    }

    #[track_caller]
    fn absent(&self, needle: &str) {
        assert!(
            !self.values().iter().any(|v| v.contains(needle)),
            "{needle}: {:?}",
            self.values()
        );
    }

    #[track_caller]
    fn no_warnings(&self) {
        assert!(self.warnings.is_empty(), "{:?}", self.warnings);
    }

    #[track_caller]
    fn warns(&self, needles: &[&str]) {
        let all = self.warnings.join("\n");
        for n in needles {
            assert!(all.contains(n), "{n}: {all}");
        }
    }
}

fn search_with(entries: &[(&str, String)], ext: &str, criteria: &SearchCriteria) -> Found {
    let entries: Vec<(&str, &str)> = entries.iter().map(|(n, c)| (*n, c.as_str())).collect();
    let (_dir, path) = write_tempfile(build_zip(&entries), ext);
    let pattern = build_pattern("(?s).+", true, false, false).unwrap();
    let (hits, warnings) = match ext {
        "xlsx" => {
            office_grep::excel::xlsx::search_xlsx_file_with_warnings(&path, criteria, &pattern)
        }
        "docx" => {
            office_grep::word::docx::search_docx_file_with_warnings(&path, criteria, &pattern)
        }
        _ => {
            office_grep::powerpoint::pptx::search_pptx_file_with_warnings(&path, criteria, &pattern)
        }
    }
    .unwrap();
    Found { hits, warnings }
}

fn search(entries: &[(&str, String)], ext: &str) -> Found {
    search_with(entries, ext, &SearchCriteria::default())
}

fn root_rels(prefix: &str, main: &str) -> String {
    rels(&[r("rId1", format!("{prefix}officeDocument"), main)])
}

// ─── 別名のパート ─────────────────────────────────────────────

#[test]
fn renamed_xlsx_parts_are_searched_for_every_relationship_type() {
    for p in [T, S] {
        let k = |name: &str| format!("{p}{name}");
        let f = search(
            &[
                ("_rels/.rels", root_rels(p, "xl/book.xml")),
                ("xl/book.xml", workbook("S1")),
                (
                    "xl/_rels/book.xml.rels",
                    rels(&[
                        r("rId1", k("worksheet"), "a/one.xml"),
                        r("rId2", k("sharedStrings"), "str.xml"),
                        r("rId3", k("styles"), "fmt.xml"),
                    ]),
                ),
                ("xl/str.xml", sst("shared")),
                ("xl/fmt.xml", DATE_STYLES.to_string()),
                ("xl/a/one.xml", shared_sheet()),
                (
                    "xl/a/_rels/one.xml.rels",
                    rels(&[
                        r("rId1", k("drawing"), "../shapes/s.xml"),
                        r("rId2", k("comments"), "../m1.xml"),
                        r("rId4", k("table"), "../m3.xml"),
                        r("rId5", SLICER, "../m4.xml"),
                    ]),
                ),
                ("xl/shapes/s.xml", drawing("shape")),
                (
                    "xl/shapes/_rels/s.xml.rels",
                    rels(&[
                        r("rId1", k("chart"), "../g/g1.xml"),
                        r("rId2", CHART_EX, "../g/g2.xml"),
                    ]),
                ),
                ("xl/g/g1.xml", chart("chart1")),
                ("xl/g/g2.xml", chart_ex("chart2")),
                ("xl/m1.xml", comments("legacy")),
                ("xl/m3.xml", table("tbl")),
                ("xl/m4.xml", slicer("slc")),
            ],
            "xlsx",
        );
        f.no_warnings();
        f.one("shared", "S1", "A1", ItemType::Cell);
        // 日付の書式は `fmt.xml` にあるので、読めていれば日付で照合する
        assert!(
            f.hits
                .iter()
                .any(|h| h.location == "B1" && h.full_value.contains("2023")),
            "{:?}",
            f.values()
        );
        f.one("shape", "S1", "図形", ItemType::DrawingTextBox);
        f.one("chart1", "S1", "グラフ", ItemType::Chart);
        f.one("chart2", "S1", "グラフ", ItemType::Chart);
        f.one("legacy", "S1", "B2", ItemType::Comment);
        f.one("tbl", "S1", "(テーブル名)", ItemType::TableName);
        f.one("slc", "S1", "(スライサー名)", ItemType::Slicer);
    }
}

#[test]
fn renamed_docx_parts_are_searched_for_every_relationship_type() {
    for p in [T, S] {
        let k = |name: &str| format!("{p}{name}");
        let f = search(
            &[
                ("_rels/.rels", root_rels(p, "/word/main.xml")),
                ("word/main.xml", document("body")),
                (
                    "word/_rels/main.xml.rels",
                    rels(&[
                        r("rId1", k("header"), "top.xml"),
                        r("rId2", k("footer"), "header9.xml"),
                        r("rId3", k("comments"), "c.xml"),
                        r("rId4", k("footnotes"), "fn.xml"),
                        r("rId5", k("endnotes"), "en.xml"),
                        r("rId6", k("glossaryDocument"), "g/doc.xml"),
                        r("rId7", k("chart"), "graphs/g1.xml"),
                        r("rId8", CHART_EX, "graphs/g2.xml"),
                        r("rId9", k("diagramData"), "smart/d.xml"),
                    ]),
                ),
                ("word/top.xml", wml_part("hdr", "head")),
                // 名前が header でも、種類が footer なら「フッター」
                ("word/header9.xml", wml_part("ftr", "foot")),
                ("word/c.xml", docx_comments("note")),
                ("word/fn.xml", wml_part("footnotes", "footnote")),
                ("word/en.xml", wml_part("endnotes", "endnote")),
                ("word/g/doc.xml", document("glossary")),
                ("word/graphs/g1.xml", chart("chart1")),
                ("word/graphs/g2.xml", chart_ex("chart2")),
                ("word/smart/d.xml", diagram("smart")),
            ],
            "docx",
        );
        f.no_warnings();
        f.one("body", "本文", "段落1", ItemType::Paragraph);
        f.one("head", "ヘッダー", "段落1", ItemType::HeaderFooter);
        f.one("foot", "フッター", "段落1", ItemType::HeaderFooter);
        f.one("note", "コメント", "1", ItemType::Comment);
        f.one("footnote", "脚注", "段落1", ItemType::Footnote);
        f.one("endnote", "文末脚注", "段落1", ItemType::Endnote);
        f.one("glossary", "文書パーツ", "段落1", ItemType::BuildingBlock);
        f.one("chart1", "本文", "グラフ", ItemType::Chart);
        f.one("chart2", "本文", "グラフ", ItemType::Chart);
        f.one("smart", "本文", "図表", ItemType::Diagram);
    }
}

#[test]
fn renamed_pptx_parts_are_searched_for_every_relationship_type() {
    for p in [T, S] {
        let k = |name: &str| format!("{p}{name}");
        let f = search(
            &[
                ("_rels/.rels", root_rels(p, "ppt/deck.xml")),
                ("ppt/deck.xml", presentation("sec", &["rId1"])),
                (
                    "ppt/_rels/deck.xml.rels",
                    rels(&[
                        r("rId1", k("slide"), "s/a.xml"),
                        r("rId2", k("slideMaster"), "m/m.xml"),
                        r("rId3", k("notesMaster"), "m/n.xml"),
                        r("rId4", k("handoutMaster"), "m/h.xml"),
                    ]),
                ),
                ("ppt/s/a.xml", slide("slide")),
                (
                    "ppt/s/_rels/a.xml.rels",
                    rels(&[
                        r("rId1", k("notesSlide"), "../n/x.xml"),
                        r("rId2", k("slideLayout"), "../l/from_slide.xml"),
                        r("rId3", k("comments"), "../c1.xml"),
                        r("rId4", MODERN_COMMENTS, "../c2.xml"),
                        r("rId5", k("chart"), "../g1.xml"),
                        r("rId6", CHART_EX, "../g2.xml"),
                        r("rId7", k("diagramData"), "../d.xml"),
                    ]),
                ),
                ("ppt/n/x.xml", notes("memo")),
                (
                    "ppt/l/from_slide.xml",
                    pml_part("sldLayout", true, "layoutA"),
                ),
                (
                    "ppt/l/from_master.xml",
                    pml_part("sldLayout", true, "layoutB"),
                ),
                ("ppt/m/m.xml", pml_part("sldMaster", true, "master")),
                (
                    "ppt/m/_rels/m.xml.rels",
                    rels(&[r("rId1", k("slideLayout"), "../l/from_master.xml")]),
                ),
                ("ppt/m/n.xml", pml_part("notesMaster", true, "nmaster")),
                ("ppt/m/h.xml", pml_part("handoutMaster", true, "hmaster")),
                ("ppt/c1.xml", pptx_comment("legacy")),
                ("ppt/c2.xml", pptx_comment("modern")),
                ("ppt/g1.xml", chart("chart1")),
                ("ppt/g2.xml", chart_ex("chart2")),
                ("ppt/d.xml", diagram("smart")),
            ],
            "pptx",
        );
        f.no_warnings();
        f.one(
            "sec",
            "プレゼンテーション",
            "セクション名",
            ItemType::SectionName,
        );
        f.one("slide", "スライド1", "", ItemType::Text);
        f.one("memo", "スライド1", "", ItemType::Note);
        f.one("layoutA", "レイアウト", "", ItemType::Text);
        f.one("layoutB", "レイアウト", "", ItemType::Text);
        f.one("master", "スライドマスター", "", ItemType::Text);
        f.one("nmaster", "ノートマスター", "", ItemType::Text);
        f.one("hmaster", "配布資料マスター", "", ItemType::Text);
        f.one("legacy", "スライド1", "コメント", ItemType::Comment);
        f.one("modern", "スライド1", "コメント", ItemType::Comment);
        f.one("chart1", "スライド1", "グラフ", ItemType::Chart);
        f.one("chart2", "スライド1", "グラフ", ItemType::Chart);
        f.one("smart", "スライド1", "図表", ItemType::Diagram);
    }
}

// ─── 本体のおとり ─────────────────────────────────────────────

#[test]
fn main_part_named_by_rels_wins_over_the_fixed_name() {
    let x = search(
        &[
            ("_rels/.rels", root_rels(T, "xl/book.xml")),
            ("xl/book.xml", workbook("real")),
            ("xl/workbook.xml", workbook("decoy")),
            (
                "xl/_rels/book.xml.rels",
                rels(&[r("rId1", format!("{T}worksheet"), "s.xml")]),
            ),
            ("xl/s.xml", sheet("cell")),
        ],
        "xlsx",
    );
    x.no_warnings();
    x.one("cell", "real", "A1", ItemType::Cell);
    x.absent("decoy");

    let d = search(
        &[
            ("_rels/.rels", root_rels(T, "word/main.xml")),
            ("word/main.xml", document("real")),
            ("word/document.xml", document("decoy")),
        ],
        "docx",
    );
    d.no_warnings();
    d.one("real", "本文", "段落1", ItemType::Paragraph);
    d.absent("decoy");

    let p = search(
        &[
            ("_rels/.rels", root_rels(T, "ppt/deck.xml")),
            ("ppt/deck.xml", presentation("real", &[])),
            ("ppt/presentation.xml", presentation("decoy", &[])),
        ],
        "pptx",
    );
    p.no_warnings();
    p.one(
        "real",
        "プレゼンテーション",
        "セクション名",
        ItemType::SectionName,
    );
    p.absent("decoy");
}

// ─── 読めない参照 ─────────────────────────────────────────────

#[test]
fn unreadable_typed_references_are_reported() {
    // xlsx のシートの rels と図形の rels
    for kind in [
        format!("{T}drawing"),
        format!("{T}comments"),
        format!("{S}table"),
        SLICER.to_string(),
    ] {
        let f = search(
            &[
                ("xl/workbook.xml", workbook("S1")),
                (
                    "xl/_rels/workbook.xml.rels",
                    rels(&[r("rId1", "", "s.xml")]),
                ),
                ("xl/s.xml", sheet("cell")),
                (
                    "xl/_rels/s.xml.rels",
                    rels(&[
                        r("b1", &kind, "/outside/o.xml"),
                        r("b2", &kind, "gone.xml"),
                        ext("b3", &kind, "http://example.com/e.xml"),
                    ]),
                ),
                ("outside/o.xml", drawing("leak")),
            ],
            "xlsx",
        );
        f.warns(&[
            "outside/o.xml が xl/ の外にあります",
            "xl/gone.xml がありません",
            "http://example.com/e.xml が外部を指しています",
        ]);
        f.absent("leak");
    }

    // docx の本体の rels（不在は word/ の中のパスにする）
    for name in [
        "header",
        "footer",
        "comments",
        "footnotes",
        "endnotes",
        "glossaryDocument",
        "chart",
        "diagramData",
    ] {
        let kind = format!("{T}{name}");
        let f = search(
            &[
                ("word/document.xml", document("body")),
                (
                    "word/_rels/document.xml.rels",
                    rels(&[
                        r("b1", &kind, "/outside/o.xml"),
                        r("b2", &kind, "gone.xml"),
                        ext("b3", &kind, "http://example.com/e.xml"),
                    ]),
                ),
                ("outside/o.xml", document("leak")),
            ],
            "docx",
        );
        f.warns(&[
            "outside/o.xml が word/ の外にあります",
            "word/gone.xml がありません",
            "http://example.com/e.xml が外部を指しています",
        ]);
        f.absent("leak");
    }

    // pptx の本体の rels・スライドの rels・スライドマスターの rels
    let bad = |name: &str| -> Vec<R> {
        let kind = format!("{T}{name}");
        vec![
            r("b1", &kind, "/outside/o.xml"),
            r("b2", &kind, "/ppt/gone.xml"),
            ext("b3", &kind, "http://example.com/e.xml"),
        ]
    };
    for (rels_path, names) in [
        (
            "ppt/_rels/presentation.xml.rels",
            vec!["slide", "slideMaster", "notesMaster", "handoutMaster"],
        ),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            vec![
                "notesSlide",
                "slideLayout",
                "comments",
                "chart",
                "diagramData",
            ],
        ),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            vec!["slideLayout"],
        ),
    ] {
        for name in names {
            let f = search(
                &[
                    ("ppt/slides/slide1.xml", slide("body")),
                    (
                        "ppt/slideMasters/slideMaster1.xml",
                        pml_part("sldMaster", true, "master"),
                    ),
                    (rels_path, rels(&bad(name))),
                ],
                "pptx",
            );
            f.warns(&[
                "ppt/ の外にあります",
                "がありません",
                "が外部を指しています",
            ]);
        }
    }
}

/// 受け入れ基準の「フォルダの外」のサンプル（_ngout と F117docx_ng）にあたる構成
#[test]
fn absolute_targets_outside_the_format_folder_are_reported() {
    for (kind, target) in [
        ("drawing", "/drawings/drawing1.xml"),
        ("comments", "/notes/comments1.xml"),
        ("table", "/tables/table1.xml"),
    ] {
        let f = search(
            &[
                ("xl/workbook.xml", workbook("S1")),
                (
                    "xl/_rels/workbook.xml.rels",
                    rels(&[r("rId1", "", "s.xml")]),
                ),
                ("xl/s.xml", sheet("cell")),
                (
                    "xl/_rels/s.xml.rels",
                    rels(&[r("rId1", format!("{T}{kind}"), target)]),
                ),
                (&target[1..], drawing("leak")),
            ],
            "xlsx",
        );
        f.warns(&[&target[1..], "xl/ の外にあります"]);
        f.absent("leak");
    }

    let f = search(
        &[
            ("xl/workbook.xml", workbook("S1")),
            (
                "xl/_rels/workbook.xml.rels",
                rels(&[r("rId1", "", "s.xml")]),
            ),
            ("xl/s.xml", sheet("cell")),
            (
                "xl/_rels/s.xml.rels",
                rels(&[r("rId1", format!("{T}drawing"), "d.xml")]),
            ),
            ("xl/d.xml", drawing("shape")),
            (
                "xl/_rels/d.xml.rels",
                rels(&[r("rId1", format!("{T}chart"), "/charts/chart1.xml")]),
            ),
            ("charts/chart1.xml", chart("leak")),
        ],
        "xlsx",
    );
    f.warns(&["charts/chart1.xml", "xl/ の外にあります"]);
    f.absent("leak");

    for (kind, target) in [
        ("chart", "/charts/chart1.xml"),
        ("comments", "/comments/comment1.xml"),
        ("diagramData", "/diagrams/data1.xml"),
    ] {
        let f = search(
            &[
                ("ppt/slides/slide1.xml", slide("body")),
                (
                    "ppt/slides/_rels/slide1.xml.rels",
                    rels(&[r("rId1", format!("{T}{kind}"), target)]),
                ),
                (&target[1..], chart("leak")),
            ],
            "pptx",
        );
        f.warns(&[&target[1..], "ppt/ の外にあります"]);
        f.absent("leak");
    }

    let f = search(
        &[
            ("word/document.xml", document("body")),
            (
                "word/_rels/document.xml.rels",
                rels(&[r("rId1", format!("{T}chart"), "/charts/chart1.xml")]),
            ),
            ("charts/chart1.xml", chart("leak")),
        ],
        "docx",
    );
    f.warns(&["charts/chart1.xml", "word/ の外にあります"]);
    f.absent("leak");
}

#[test]
fn unreadable_sheet_and_slide_references_are_reported() {
    let x = search(
        &[
            ("xl/workbook.xml", workbook("S1")),
            (
                "xl/_rels/workbook.xml.rels",
                rels(&[ext("rId1", format!("{T}worksheet"), "s.xml")]),
            ),
            ("xl/s.xml", sheet("leak")),
        ],
        "xlsx",
    );
    x.warns(&["シート「S1」の参照先が外部を指しています"]);
    x.absent("leak");

    let p = search(
        &[
            (
                "ppt/presentation.xml",
                presentation("sec", &["rId1", "rId2"]),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                rels(&[ext("rId1", format!("{T}slide"), "x.xml")]),
            ),
            ("ppt/x.xml", slide("leak")),
        ],
        "pptx",
    );
    p.warns(&[
        "スライド1の参照先が外部を指しています",
        "スライド2の参照先がありません",
    ]);
    p.absent("leak");
}

/// 種類が一致せず名前だけで拾う参照は通知しない。External は読みにも行かない
#[test]
fn external_hyperlinks_that_look_like_parts_are_silent_and_unread() {
    let link = format!("{T}hyperlink");
    let links = || {
        rels(&[
            ext("rId1", &link, "chart.xml"),
            ext("rId2", &link, "comments.xml"),
            ext(
                "rId3",
                &link,
                "http://example.com/drawing/chart/comments.xml",
            ),
        ])
    };
    let x = search(
        &[
            ("xl/workbook.xml", workbook("S1")),
            (
                "xl/_rels/workbook.xml.rels",
                rels(&[r("rId1", "", "s.xml")]),
            ),
            ("xl/s.xml", sheet("cell")),
            ("xl/_rels/s.xml.rels", links()),
            ("xl/chart.xml", chart("leak")),
            ("xl/comments.xml", comments("leak")),
        ],
        "xlsx",
    );
    x.no_warnings();
    x.absent("leak");

    let d = search(
        &[
            ("word/document.xml", document("body")),
            ("word/_rels/document.xml.rels", links()),
            ("word/chart.xml", chart("leak")),
        ],
        "docx",
    );
    d.no_warnings();
    d.absent("leak");

    let p = search(
        &[
            ("ppt/slides/slide1.xml", slide("body")),
            ("ppt/slides/_rels/slide1.xml.rels", links()),
            ("ppt/slides/chart.xml", chart("leak")),
            ("ppt/slides/comments.xml", pptx_comment("leak")),
        ],
        "pptx",
    );
    p.no_warnings();
    p.absent("leak");
}

// ─── 名前の照合 ───────────────────────────────────────────────

#[test]
fn type_and_target_are_matched_like_opc_names() {
    let f = search(
        &[
            (
                "_rels/.rels",
                rels(&[
                    // 末尾だけが同じ別の URI
                    r(
                        "rId0",
                        "http://example.com/officeDocument",
                        "word/decoy.xml",
                    ),
                    r(
                        "rId1",
                        format!("{T}officeDocument").to_uppercase(),
                        "WORD/Main.xml",
                    ),
                ]),
            ),
            ("word/decoy.xml", document("decoy")),
            ("word/main.xml", document("body")),
            (
                "word/_Rels/MAIN.xml.rels",
                rels(&[r(
                    "rId1",
                    format!("{T}header").to_uppercase(),
                    "My%20TOP.XML",
                )]),
            ),
            ("word/my top.xml", wml_part("hdr", "head")),
        ],
        "docx",
    );
    f.no_warnings();
    f.one("body", "本文", "段落1", ItemType::Paragraph);
    f.one("head", "ヘッダー", "段落1", ItemType::HeaderFooter);
    f.absent("decoy");
}

#[test]
fn files_without_rels_or_types_are_searched_by_fixed_names() {
    let d = search(
        &[
            ("_rels/.rels", rels(&[r("rId1", "", "word/other.xml")])),
            ("word/document.xml", document("body")),
            ("word/comments.xml", docx_comments("note")),
            ("docProps/core.xml", core("title")),
        ],
        "docx",
    );
    d.no_warnings();
    d.one("body", "本文", "段落1", ItemType::Paragraph);
    d.one("note", "コメント", "1", ItemType::Comment);
    d.one(
        "title",
        "ドキュメントプロパティ",
        "タイトル",
        ItemType::Property,
    );
}

#[test]
fn parts_matching_both_type_and_name_are_hit_once() {
    let k = |n: &str| format!("{T}{n}");
    let d = search(
        &[
            ("word/document.xml", document("body")),
            (
                "word/_rels/document.xml.rels",
                rels(&[
                    r("rId1", k("header"), "header1.xml"),
                    r("rId2", k("comments"), "comments.xml"),
                    r("rId3", k("chart"), "charts/chart1.xml"),
                    r("rId4", k("chart"), "charts/chart1.xml"),
                ]),
            ),
            ("word/header1.xml", wml_part("hdr", "head")),
            ("word/comments.xml", docx_comments("note")),
            ("word/charts/chart1.xml", chart("graph")),
        ],
        "docx",
    );
    d.no_warnings();
    d.one("head", "ヘッダー", "段落1", ItemType::HeaderFooter);
    d.one("note", "コメント", "1", ItemType::Comment);
    d.one("graph", "本文", "グラフ", ItemType::Chart);

    let p = search(
        &[
            ("ppt/presentation.xml", presentation("sec", &["rId1"])),
            (
                "ppt/_rels/presentation.xml.rels",
                rels(&[
                    r("rId1", k("slide"), "slides/slide1.xml"),
                    r("rId2", k("slideMaster"), "slideMasters/slideMaster1.xml"),
                ]),
            ),
            ("ppt/slides/slide1.xml", slide("body")),
            (
                "ppt/slides/_rels/slide1.xml.rels",
                rels(&[
                    r("rId1", k("notesSlide"), "../notesSlides/notesSlide1.xml"),
                    r("rId2", k("comments"), "../comments/comment1.xml"),
                ]),
            ),
            ("ppt/notesSlides/notesSlide1.xml", notes("memo")),
            ("ppt/comments/comment1.xml", pptx_comment("remark")),
            (
                "ppt/slideMasters/slideMaster1.xml",
                pml_part("sldMaster", true, "master"),
            ),
        ],
        "pptx",
    );
    p.no_warnings();
    p.one("body", "スライド1", "", ItemType::Text);
    p.one("memo", "スライド1", "", ItemType::Note);
    p.one("remark", "スライド1", "コメント", ItemType::Comment);
    p.one("master", "スライドマスター", "", ItemType::Text);
}

#[test]
fn header_and_footer_order_is_rels_order_then_name_order() {
    let f = search(
        &[
            ("word/document.xml", document("body")),
            (
                "word/_rels/document.xml.rels",
                rels(&[
                    r("rId1", format!("{T}footer"), "z.xml"),
                    r("rId2", format!("{T}header"), "y.xml"),
                ]),
            ),
            ("word/z.xml", wml_part("ftr", "h1")),
            ("word/y.xml", wml_part("hdr", "h2")),
            ("word/header3.xml", wml_part("hdr", "h5")),
            ("word/header1.xml", wml_part("hdr", "h4")),
            ("word/footer1.xml", wml_part("ftr", "h3")),
        ],
        "docx",
    );
    assert_eq!(f.values(), ["body", "h1", "h2", "h3", "h4", "h5"]);
}

// ─── スライドの番号と非表示 ───────────────────────────────────

#[test]
fn slide_numbers_follow_the_slide_id_list() {
    let k = |n: &str| format!("{T}{n}");
    let f = search(
        &[
            (
                "ppt/presentation.xml",
                presentation("sec", &["rId2", "rId9", "rId1"]),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                rels(&[
                    r("rId1", k("slide"), "slides/slide1.xml"),
                    r("rId2", k("slide"), "slides/slide2.xml"),
                ]),
            ),
            ("ppt/slides/slide1.xml", slide("one")),
            ("ppt/slides/slide2.xml", slide("two")),
            ("ppt/slides/slide7.xml", slide("seven")),
        ],
        "pptx",
    );
    f.one("two", "スライド1", "", ItemType::Text);
    f.one("one", "スライド3", "", ItemType::Text);
    f.one("seven", "スライド7", "", ItemType::Text);
    assert_eq!(
        f.values()
            .into_iter()
            .filter(|v| *v != "sec")
            .collect::<Vec<_>>(),
        ["two", "one", "seven"]
    );
    f.warns(&["スライド2の参照先がありません"]);
}

fn exclude_hidden() -> SearchCriteria {
    SearchCriteria {
        exclude_hidden: true,
        ..Default::default()
    }
}

#[test]
fn notes_of_hidden_slides_are_excluded_by_entry_name() {
    let k = |n: &str| format!("{T}{n}");
    let to_note = |target: &str| rels(&[r("rId1", format!("{T}notesSlide"), target)]);
    let entries = [
        // 番号 1 = slide2.xml（表示）、番号 2 = a.xml（非表示）
        (
            "ppt/presentation.xml",
            presentation("sec", &["rId2", "rId3"]),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[
                r("rId2", k("slide"), "slides/slide2.xml"),
                r("rId3", k("slide"), "slides/a.xml"),
            ]),
        ),
        ("ppt/slides/slide2.xml", slide("visible")),
        ("ppt/slides/_rels/slide2.xml.rels", to_note("../n/v.xml")),
        ("ppt/slides/a.xml", hidden_slide("hidden-a")),
        (
            "ppt/slides/_rels/a.xml.rels",
            rels(&[
                r("rId1", k("notesSlide"), "../n/h.xml"),
                r("rId2", k("notesSlide"), "../n/both.xml"),
            ]),
        ),
        // sldIdLst にない非表示のスライド。ファイル名の番号 1 は slide2.xml の番号と重なる
        ("ppt/slides/slide1.xml", hidden_slide("hidden-1")),
        // 表示と非表示の両方から参照されるノート
        ("ppt/slides/slide3.xml", slide("third")),
        ("ppt/slides/_rels/slide3.xml.rels", to_note("../n/both.xml")),
        ("ppt/n/v.xml", notes("note-v")),
        ("ppt/n/h.xml", notes("note-h")),
        ("ppt/n/both.xml", notes("note-both")),
    ];
    let f = search_with(&entries, "pptx", &exclude_hidden());
    f.one("note-v", "スライド1", "", ItemType::Note);
    f.one("note-both", "スライド3", "", ItemType::Note);
    f.absent("note-h");
    f.absent("hidden");

    let all = search(&entries, "pptx");
    all.one("note-h", "スライド2", "", ItemType::Note);
    all.one("note-both", "スライド2", "", ItemType::Note);
}

#[test]
fn notes_without_a_referring_slide_use_their_rels_then_the_file_number() {
    let k = |n: &str| format!("{T}{n}");
    let back = |target: &str| rels(&[r("rId1", format!("{T}slide"), target)]);
    let f = search_with(
        &[
            (
                "ppt/presentation.xml",
                presentation("sec", &["rId1", "rId2"]),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                rels(&[
                    r("rId1", k("slide"), "slides/b.xml"),
                    r("rId2", k("slide"), "slides/a.xml"),
                ]),
            ),
            ("ppt/slides/b.xml", slide("first")),
            ("ppt/slides/a.xml", hidden_slide("second")),
            ("ppt/notesSlides/notesSlide9.xml", notes("to-b")),
            (
                "ppt/notesSlides/_rels/notesSlide9.xml.rels",
                back("../slides/b.xml"),
            ),
            ("ppt/notesSlides/notesSlide8.xml", notes("to-a")),
            (
                "ppt/notesSlides/_rels/notesSlide8.xml.rels",
                back("../slides/a.xml"),
            ),
            // 対応が分からないノート。同じ番号の slideN.xml が無いので、除外せずに検索する
            ("ppt/notesSlides/notesSlide2.xml", notes("num2")),
            ("ppt/notesSlides/notesSlide4.xml", notes("num4")),
        ],
        "pptx",
        &exclude_hidden(),
    );
    f.one("to-b", "スライド1", "", ItemType::Note);
    f.one("num4", "スライド4", "", ItemType::Note);
    f.absent("to-a");
    f.one("num2", "スライド2", "", ItemType::Note);
}

// ─── 1 つしか使わないパート ───────────────────────────────────

#[test]
fn untyped_tables_slicers_and_diagrams_are_found_by_name() {
    let f = search(
        &[
            ("xl/workbook.xml", workbook("S1")),
            (
                "xl/_rels/workbook.xml.rels",
                rels(&[r("rId1", "", "worksheets/sheet1.xml")]),
            ),
            ("xl/worksheets/sheet1.xml", sheet("cell")),
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                rels(&[
                    r("rId1", "", "../tables/table1.xml"),
                    r("rId2", "", "../slicers/slicer1.xml"),
                ]),
            ),
            ("xl/tables/table1.xml", table("tbl")),
            ("xl/slicers/slicer1.xml", slicer("slc")),
        ],
        "xlsx",
    );
    f.one("tbl", "S1", "(テーブル名)", ItemType::TableName);
    f.one("slc", "S1", "(スライサー名)", ItemType::Slicer);

    let f = search(
        &[
            ("word/document.xml", document("body")),
            (
                "word/_rels/document.xml.rels",
                rels(&[r("rId1", "", "diagrams/data1.xml")]),
            ),
            ("word/diagrams/data1.xml", diagram("dgm")),
        ],
        "docx",
    );
    f.one("dgm", "本文", "図表", ItemType::Diagram);
}

/// 種類が書かれていない参照は、スライドの名前に見える、外部でないものを使う
#[test]
fn notes_with_untyped_references_use_the_internal_slide_target() {
    let f = search(
        &[
            ("ppt/presentation.xml", presentation("sec", &[])),
            ("ppt/slides/slide7.xml", slide("seven")),
            ("ppt/notesSlides/notesSlide1.xml", notes("note-7")),
            (
                "ppt/notesSlides/_rels/notesSlide1.xml.rels",
                rels(&[
                    ext("rId1", "", "https://example.com/slides/slide3.xml"),
                    r("rId2", "", "../theme/theme2.xml"),
                    r("rId3", "", "../slides/slide7.xml"),
                ]),
            ),
        ],
        "pptx",
    );
    f.no_warnings();
    f.one("note-7", "スライド7", "", ItemType::Note);
}

#[test]
fn a_second_single_use_part_is_reported() {
    let k = |n: &str| format!("{T}{n}");
    let x = search(
        &[
            (
                "_rels/.rels",
                rels(&[
                    r("rId1", k("officeDocument"), "xl/book.xml"),
                    r("rId2", k("officeDocument"), "xl/book2.xml"),
                ]),
            ),
            ("xl/book.xml", workbook("S1")),
            ("xl/book2.xml", workbook("S2")),
            (
                "xl/_rels/book.xml.rels",
                rels(&[
                    r("rId1", k("worksheet"), "s.xml"),
                    r("rId2", k("sharedStrings"), "a.xml"),
                    r("rId3", k("sharedStrings"), "b.xml"),
                    r("rId4", k("styles"), "c.xml"),
                    r("rId5", k("styles"), "d.xml"),
                ]),
            ),
            ("xl/s.xml", shared_sheet()),
            ("xl/a.xml", sst("first")),
            ("xl/b.xml", sst("second")),
            ("xl/c.xml", DATE_STYLES.to_string()),
            ("xl/d.xml", DATE_STYLES.to_string()),
        ],
        "xlsx",
    );
    x.one("first", "S1", "A1", ItemType::Cell);
    x.absent("second");
    x.warns(&[
        "本体が複数あります",
        "共有文字列が複数あります",
        "スタイルが複数あります",
    ]);
}

#[test]
fn unusable_first_reference_falls_through_to_the_next_one() {
    let f = search(
        &[
            (
                "_rels/.rels",
                rels(&[
                    r("rId1", format!("{T}officeDocument"), "word/gone.xml"),
                    r("rId2", format!("{T}officeDocument"), "word/main.xml"),
                ]),
            ),
            ("word/main.xml", document("body")),
        ],
        "docx",
    );
    f.one("body", "本文", "段落1", ItemType::Paragraph);
    f.warns(&["word/gone.xml がありません", "本体が複数あります"]);
}

// ─── プロパティ ───────────────────────────────────────────────

#[test]
fn doc_properties_are_found_by_type_in_any_folder() {
    for (core_kind, app_kind, custom_kind) in [
        (
            PKG_CORE.to_string(),
            format!("{T}extended-properties"),
            format!("{T}custom-properties"),
        ),
        (
            format!("{T}metadata/core-properties"),
            format!("{S}extendedProperties"),
            format!("{S}customProperties"),
        ),
    ] {
        let f = search(
            &[
                (
                    "_rels/.rels",
                    rels(&[
                        r("rId1", &app_kind, "meta/a.xml"),
                        r("rId2", &core_kind, "package/services/x.psmdcp"),
                        r("rId3", &custom_kind, "meta/c.xml"),
                    ]),
                ),
                ("package/services/x.psmdcp", core("title")),
                ("meta/a.xml", app("company")),
                ("meta/c.xml", custom("dept")),
                ("word/document.xml", document("body")),
            ],
            "docx",
        );
        f.no_warnings();
        assert_eq!(f.values(), ["title", "dept", "company", "body"]);
    }

    let bad = search(
        &[
            ("_rels/.rels", rels(&[r("rId1", PKG_CORE, "gone.xml")])),
            ("docProps/core.xml", core("title")),
            ("word/document.xml", document("body")),
        ],
        "docx",
    );
    bad.warns(&["gone.xml がありません"]);
    bad.one(
        "title",
        "ドキュメントプロパティ",
        "タイトル",
        ItemType::Property,
    );
}

/// 種類ごとに 1 つだけ読む。何個でも読むと、大きなパートの値を参照の数だけ持つことになる
#[test]
fn only_one_doc_property_part_is_read_per_type() {
    let app_kind = format!("{T}extended-properties");
    let custom_kind = format!("{T}custom-properties");
    let f = search(
        &[
            (
                "_rels/.rels",
                rels(&[
                    r("rId1", PKG_CORE, "gone.xml"),
                    r("rId2", PKG_CORE, "core1.xml"),
                    r("rId3", PKG_CORE, "core2.xml"),
                    r("rId4", &app_kind, "app1.xml"),
                    r("rId5", &app_kind, "app2.xml"),
                    r("rId6", &custom_kind, "custom1.xml"),
                    r("rId7", &custom_kind, "custom2.xml"),
                ]),
            ),
            ("core1.xml", core("title1")),
            ("core2.xml", core("title2")),
            ("app1.xml", app("company1")),
            ("app2.xml", app("company2")),
            ("custom1.xml", custom("dept1")),
            ("custom2.xml", custom("dept2")),
            ("word/document.xml", document("body")),
        ],
        "docx",
    );
    assert_eq!(f.values(), ["title1", "dept1", "company1", "body"]);
    f.warns(&[
        "gone.xml がありません",
        "コアプロパティが複数あります",
        "カスタムプロパティが複数あります",
        "拡張プロパティが複数あります",
    ]);
}

// ─── 長いパス ─────────────────────────────────────────────────

/// `head` と `tail` の間を `./` などで埋めて、ちょうど `len` バイトの Target にする
fn padded(head: &str, tail: &str, len: usize) -> String {
    let fill = len - head.len() - tail.len();
    let odd = if fill % 2 == 1 { "/" } else { "" };
    format!("{head}{}{odd}{tail}", "./".repeat(fill / 2))
}

#[test]
fn targets_longer_than_the_limit_are_reported_instead_of_read() {
    let rels_path = "word/_rels/document.xml.rels";
    let header = format!("{T}header");
    for (head, tail, limit) in [
        ("", "h.xml", 4096 - rels_path.len()),
        ("/", "word/h.xml", 4096),
    ] {
        let run = |len: usize, kind: &str| {
            search(
                &[
                    ("word/document.xml", document("body")),
                    (
                        rels_path,
                        rels(&[r("rId1", kind, &padded(head, tail, len))]),
                    ),
                    ("word/h.xml", wml_part("hdr", "head")),
                ],
                "docx",
            )
        };
        let ok = run(limit, &header);
        ok.one("head", "ヘッダー", "段落1", ItemType::HeaderFooter);
        ok.no_warnings();

        let long = run(limit + 1, &header);
        long.absent("head");
        long.warns(&["ヘッダーの参照先のパスが長すぎます"]);
    }

    // 名前の部分一致だけで拾う参照も通知する。External の判定が先
    let long = "x/".repeat(3000) + "chart1.xml";
    let f = search(
        &[
            ("word/document.xml", document("body")),
            (
                rels_path,
                rels(&[
                    r("rId1", "", &long),
                    ext("rId2", format!("{T}footer"), &long),
                ]),
            ),
        ],
        "docx",
    );
    f.warns(&[
        "グラフの参照先のパスが長すぎます",
        "フッターの参照先 x/x/",
        "が外部を指しています",
    ]);
}

#[test]
fn long_targets_of_single_parts_sheets_slides_and_notes_are_reported() {
    let long = "./".repeat(3000);
    let main = search(
        &[
            ("_rels/.rels", root_rels(T, &format!("{long}word/main.xml"))),
            ("word/main.xml", document("renamed")),
            ("word/document.xml", document("fixed")),
        ],
        "docx",
    );
    main.one("fixed", "本文", "段落1", ItemType::Paragraph);
    main.absent("renamed");
    main.warns(&["本体の参照先のパスが長すぎます"]);

    let sheets = search(
        &[
            ("xl/workbook.xml", workbook("S1")),
            (
                "xl/_rels/workbook.xml.rels",
                rels(&[r("rId1", "", &format!("{long}s.xml"))]),
            ),
            ("xl/s.xml", sheet("cell")),
        ],
        "xlsx",
    );
    sheets.absent("cell");
    sheets.warns(&["シート「S1」の参照先のパスが長すぎます"]);

    let slides = search(
        &[
            ("ppt/presentation.xml", presentation("sec", &["rId1"])),
            (
                "ppt/_rels/presentation.xml.rels",
                rels(&[r("rId1", "", &format!("{long}a.xml"))]),
            ),
            ("ppt/a.xml", slide("unreached")),
            ("ppt/notesSlides/notesSlide1.xml", notes("note")),
            (
                "ppt/notesSlides/_rels/notesSlide1.xml.rels",
                rels(&[r("rId1", "", &format!("{long}../slides/slide5.xml"))]),
            ),
        ],
        "pptx",
    );
    slides.absent("unreached");
    slides.one("note", "スライド1", "", ItemType::Note);
    slides.warns(&[
        "スライド1の参照先のパスが長すぎます",
        "ノートのスライドの参照先のパスが長すぎます",
    ]);
}

// ─── 対応するスライドが rels から分からないノート ─────────────

#[test]
fn notes_without_rels_follow_the_slide_with_the_same_file_number() {
    let k = |n: &str| format!("{T}{n}");
    let entries = [
        (
            "ppt/presentation.xml",
            presentation("sec", &["rId2", "rId1"]),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[
                r("rId1", k("slide"), "slides/slide1.xml"),
                r("rId2", k("slide"), "slides/slide2.xml"),
            ]),
        ),
        ("ppt/slides/slide1.xml", hidden_slide("one")),
        ("ppt/slides/slide2.xml", slide("two")),
        ("ppt/notesSlides/notesSlide1.xml", notes("note1")),
        ("ppt/notesSlides/notesSlide2.xml", notes("note2")),
    ];
    let f = search_with(&entries, "pptx", &exclude_hidden());
    f.one("note2", "スライド1", "", ItemType::Note);
    f.absent("note1");

    let all = search(&entries, "pptx");
    all.one("note1", "スライド2", "", ItemType::Note);
    all.one("note2", "スライド1", "", ItemType::Note);
}

// ─── 役割の重複 ───────────────────────────────────────────────

#[test]
fn a_typed_reference_is_not_read_in_another_role_by_its_name() {
    let k = |n: &str| format!("{T}{n}");
    let p = search(
        &[
            ("ppt/slides/slide1.xml", slide("s")),
            (
                "ppt/slides/_rels/slide1.xml.rels",
                rels(&[
                    r("rId1", k("chart"), "../g/comment1.xml"),
                    r("rId2", k("chart"), "../g/comment2.xml"),
                ]),
            ),
            ("ppt/g/comment1.xml", pptx_comment("as-comment")),
            ("ppt/g/comment2.xml", chart("as-chart")),
        ],
        "pptx",
    );
    p.one("as-chart", "スライド1", "グラフ", ItemType::Chart);
    p.absent("as-comment");

    // 種類がコメントの参照は、名前がグラフや図表でも、その役割では読まない
    let by_comment = search(
        &[
            ("ppt/slides/slide1.xml", slide("s")),
            (
                "ppt/slides/_rels/slide1.xml.rels",
                rels(&[
                    r("rId1", k("comments"), "../g/chart1.xml"),
                    r("rId2", k("comments"), "../diagrams/data1.xml"),
                ]),
            ),
            ("ppt/g/chart1.xml", chart("not-a-chart")),
            ("ppt/diagrams/data1.xml", diagram("not-a-diagram")),
        ],
        "pptx",
    );
    // コメントとして 1 件ずつ読み、グラフや図表としては読まない
    by_comment.one("not-a-chart", "スライド1", "コメント", ItemType::Comment);
    by_comment.one("not-a-diagram", "スライド1", "コメント", ItemType::Comment);

    let d = search(
        &[
            ("word/header-body.xml", document("body")),
            ("_rels/.rels", root_rels(T, "word/header-body.xml")),
            (
                "word/_rels/header-body.xml.rels",
                rels(&[
                    r("rId1", k("comments"), "header-notes.xml"),
                    r("rId2", k("footnotes"), "footer-chart.xml"),
                ]),
            ),
            ("word/header-notes.xml", docx_comments("cm")),
            ("word/footer-chart.xml", chart("not-a-chart")),
        ],
        "docx",
    );
    d.one("cm", "コメント", "1", ItemType::Comment);
    d.one("body", "本文", "段落1", ItemType::Paragraph);
    // 脚注としては読み、グラフとしては読まない
    d.one("not-a-chart", "脚注", "段落1", ItemType::Footnote);
    assert_eq!(d.values(), ["body", "cm", "not-a-chart"]);

    let x = search(
        &[
            ("xl/workbook.xml", workbook("S1")),
            (
                "xl/_rels/workbook.xml.rels",
                rels(&[r("rId1", "", "s.xml")]),
            ),
            ("xl/s.xml", sheet("cell")),
            (
                "xl/_rels/s.xml.rels",
                rels(&[r("rId1", k("comments"), "drawing1.xml")]),
            ),
            ("xl/drawing1.xml", drawing("as-drawing")),
        ],
        "xlsx",
    );
    x.absent("as-drawing");
}

#[test]
fn unhandled_types_keep_the_name_match() {
    let k = |n: &str| format!("{T}{n}");
    let p = search(
        &[
            ("ppt/slides/slide1.xml", slide("s")),
            (
                "ppt/slides/_rels/slide1.xml.rels",
                rels(&[
                    r("rId1", k("header"), "../g/chart1.xml"),
                    r("rId2", k("image"), "../g/comment1.xml"),
                ]),
            ),
            ("ppt/g/chart1.xml", chart("c")),
            ("ppt/g/comment1.xml", pptx_comment("m")),
        ],
        "pptx",
    );
    p.one("c", "スライド1", "グラフ", ItemType::Chart);
    p.one("m", "スライド1", "コメント", ItemType::Comment);

    let d = search(
        &[
            ("word/document.xml", document("body")),
            (
                "word/_rels/document.xml.rels",
                rels(&[r("rId1", k("image"), "header1.xml")]),
            ),
            ("word/header1.xml", wml_part("hdr", "h")),
        ],
        "docx",
    );
    d.one("h", "ヘッダー", "段落1", ItemType::HeaderFooter);
}

#[test]
fn one_part_referenced_by_two_types_is_read_in_both_roles() {
    let k = |n: &str| format!("{T}{n}");
    let d = search(
        &[
            ("word/document.xml", document("body")),
            (
                "word/_rels/document.xml.rels",
                rels(&[
                    r("rId1", k("header"), "both.xml"),
                    r("rId2", k("footer"), "both.xml"),
                    r("rId3", k("header"), "both.xml"),
                ]),
            ),
            ("word/both.xml", wml_part("hdr", "h")),
        ],
        "docx",
    );
    let sections: Vec<_> = d
        .hits
        .iter()
        .filter(|h| h.full_value == "h")
        .map(|h| h.sheet_or_section.as_str())
        .collect();
    assert_eq!(sections, ["ヘッダー", "フッター"]);
}

// ─── rels の書き方 ────────────────────────────────────────────

#[test]
fn an_empty_target_is_reported_as_a_missing_reference() {
    let f = search(
        &[
            ("xl/workbook.xml", workbook("S1")),
            (
                "xl/_rels/workbook.xml.rels",
                rels(&[r("rId1", format!("{T}worksheet"), "")]),
            ),
        ],
        "xlsx",
    );
    f.warns(&["シート「S1」の参照先がありません"]);
}

#[test]
fn spaces_around_the_type_are_ignored() {
    let f = search(
        &[
            ("word/document.xml", document("body")),
            (
                "word/_rels/document.xml.rels",
                rels(&[r("rId1", format!(" {T}header "), "top.xml")]),
            ),
            ("word/top.xml", wml_part("hdr", "h")),
        ],
        "docx",
    );
    f.one("h", "ヘッダー", "段落1", ItemType::HeaderFooter);
}

#[test]
fn entries_that_differ_only_in_case_are_reported() {
    let f = search(
        &[
            ("word/document.xml", document("body")),
            ("word/a.xml", wml_part("hdr", "h1")),
            ("word/A.xml", wml_part("hdr", "h2")),
            ("word/b.xml", wml_part("hdr", "h3")),
            ("word/%62.xml", wml_part("hdr", "h4")),
        ],
        "docx",
    );
    assert_eq!(f.warnings.len(), 1);
    assert_eq!(
        f.warnings[0]
            .matches("名前の大文字小文字などだけが違うパートがあります")
            .count(),
        1,
        "{:?}",
        f.warnings
    );

    // フォルダのエントリは数えない
    let folders = search(
        &[
            ("word/", String::new()),
            ("Word/", String::new()),
            ("word/document.xml", document("body")),
        ],
        "docx",
    );
    folders.no_warnings();
}
