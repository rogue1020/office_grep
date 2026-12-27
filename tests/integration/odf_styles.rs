//! ODF の取り消し線・非表示スライド・非表示シートを、規格どおりスタイルから読むことのテスト
//! （`ARCHITECTURE.md` DP-XML-15）。手組みの ZIP を各形式の検索関数に通す。

use office_grep::criteria::SearchCriteria;
use office_grep::matcher::build_pattern;

use crate::common::{build_zip, write_tempfile};

/// ヒット 1 件を (シート・セクション名, 場所, 本文) で表す
type Hit = (String, String, String);

const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0""#;

const FORMATS: [&str; 3] = ["odt", "ods", "odp"];

const LINE: &str = r#"style:text-line-through-style="solid""#;
const TYPE: &str = r#"style:text-line-through-type="single""#;
const NONE: &str = r#"style:text-line-through-style="none" style:text-line-through-type="none""#;

/// `content.xml` と `styles.xml` の中身
#[derive(Default)]
struct Doc {
    /// content.xml の office:automatic-styles
    auto: String,
    /// content.xml の office:body の中の要素（形式の要素の中身）
    body: String,
    /// styles.xml の office:styles
    common: String,
    /// styles.xml の office:automatic-styles
    styles_auto: String,
    /// styles.xml の office:master-styles
    master: String,
}

impl Doc {
    fn new(body: impl Into<String>) -> Self {
        Self {
            body: body.into(),
            ..Default::default()
        }
    }

    fn auto(mut self, styles: impl Into<String>) -> Self {
        self.auto = styles.into();
        self
    }

    fn common(mut self, styles: impl Into<String>) -> Self {
        self.common = styles.into();
        self
    }

    fn styles_auto(mut self, styles: impl Into<String>) -> Self {
        self.styles_auto = styles.into();
        self
    }

    fn master(mut self, master: impl Into<String>) -> Self {
        self.master = master.into();
        self
    }

    fn parts(&self, ext: &str) -> [(&'static str, String); 2] {
        let kind = match ext {
            "odt" => "text",
            "ods" => "spreadsheet",
            _ => "presentation",
        };
        let content = format!(
            "<office:document-content {NS}><office:automatic-styles>{}</office:automatic-styles><office:body><office:{kind}>{}</office:{kind}></office:body></office:document-content>",
            self.auto, self.body
        );
        let styles = format!(
            "<office:document-styles {NS}><office:styles>{}</office:styles><office:automatic-styles>{}</office:automatic-styles><office:master-styles>{}</office:master-styles></office:document-styles>",
            self.common, self.styles_auto, self.master
        );
        [("content.xml", content), ("styles.xml", styles)]
    }
}

fn run(
    ext: &str,
    parts: &[(&str, String)],
    criteria: &SearchCriteria,
) -> Result<(Vec<Hit>, Vec<String>), String> {
    use office_grep::odf;

    let entries: Vec<(&str, &str)> = parts.iter().map(|(n, x)| (*n, x.as_str())).collect();
    let (_dir, path) = write_tempfile(build_zip(&entries), ext);
    let pattern = build_pattern("KEY", false, false, false).unwrap();
    let (results, warnings) = match ext {
        "odt" => odf::odt::search_odt_file_with_warnings(&path, criteria, &pattern),
        "ods" => odf::ods::search_ods_file_with_warnings(&path, criteria, &pattern),
        "odp" => odf::odp::search_odp_file_with_warnings(&path, criteria, &pattern),
        other => panic!("未対応の拡張子: {other}"),
    }?;
    let hits = results
        .into_iter()
        .map(|r| (r.sheet_or_section, r.location, r.full_value))
        .collect();
    Ok((hits, warnings))
}

fn search(ext: &str, doc: &Doc, criteria: &SearchCriteria) -> Vec<Hit> {
    let (hits, warnings) = run(ext, &doc.parts(ext), criteria).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    hits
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

fn hit(section: &str, location: &str, value: &str) -> Hit {
    (section.into(), location.into(), value.into())
}

/// 段落 1 つを、各形式の本文に置く
fn paragraph(ext: &str, inner: &str) -> String {
    let p = format!("<text:p>{inner}</text:p>");
    match ext {
        "odt" => p,
        "ods" => format!(
            r#"<table:table table:name="S"><table:table-row><table:table-cell>{p}</table:table-cell></table:table-row></table:table>"#
        ),
        _ => format!("<draw:page>{p}</draw:page>"),
    }
}

/// 本文の段落のヒット
fn body_hit(ext: &str, value: &str) -> Hit {
    match ext {
        "odt" => hit("本文", "段落 1", value),
        "ods" => hit("S", "A1", value),
        _ => hit("スライド1", "段落 1", value),
    }
}

fn comment_hit(ext: &str, value: &str) -> Hit {
    match ext {
        "odt" => hit("コメント", "段落 1", value),
        "ods" => hit("S", "A1", value),
        _ => hit("スライド1コメント", "段落 1", value),
    }
}

fn span(style: &str, inner: &str) -> String {
    format!(r#"<text:span text:style-name="{style}">{inner}</text:span>"#)
}

fn style(name: &str, family: &str, children: &str) -> String {
    format!(r#"<style:style style:name="{name}" style:family="{family}">{children}</style:style>"#)
}

fn text_properties(attrs: &str) -> String {
    format!("<style:text-properties {attrs}/>")
}

fn text_style(name: &str, attrs: &str) -> String {
    style(name, "text", &text_properties(attrs))
}

fn page_properties(value: &str) -> String {
    format!(r#"<style:drawing-page-properties presentation:visibility="{value}"/>"#)
}

fn table_properties(value: &str) -> String {
    format!(r#"<style:table-properties table:display="{value}"/>"#)
}

// ─── 取り消し線 ──────────────────────────────────────────────────

#[test]
fn strikethrough_is_read_from_text_properties_of_text_style() {
    let body = format!("KEY{}", span("T1", "gone"));
    for ext in FORMATS {
        let base = || Doc::new(paragraph(ext, &body));
        let struck = [
            (
                "両方の属性",
                base().auto(text_style("T1", &format!("{LINE} {TYPE}"))),
            ),
            ("style だけ", base().auto(text_style("T1", LINE))),
            ("type だけ", base().auto(text_style("T1", TYPE))),
            (
                "親があり、自分にも指定がある",
                base().auto(format!(
                    r#"<style:style style:name="T1" style:family="text" style:parent-style-name="P">{}</style:style>"#,
                    text_properties(LINE)
                )),
            ),
            (
                "type が double",
                base().auto(text_style("T1", r#"style:text-line-through-type="double""#)),
            ),
            (
                "office:styles の定義",
                base().common(text_style("T1", LINE)),
            ),
            (
                "同じ内容の定義が 2 つ",
                base().auto(text_style("T1", LINE).repeat(2)),
            ),
        ];
        for (label, doc) in struck {
            assert_eq!(
                search(ext, &doc, &skip_strike()),
                [body_hit(ext, "KEY")],
                "{ext} {label}"
            );
            assert_eq!(
                search(ext, &doc, &SearchCriteria::default()),
                [body_hit(ext, "KEYgone")],
                "{ext} {label}: 取り消し線を除かないとき"
            );
        }

        let kept = [
            ("両方 none", base().auto(text_style("T1", NONE))),
            (
                "片方が none",
                base().auto(text_style(
                    "T1",
                    &format!(r#"{LINE} style:text-line-through-type="none""#),
                )),
            ),
            (
                "未知の値",
                base().auto(text_style("T1", r#"style:text-line-through-style="blink""#)),
            ),
            (
                "別の family に同名",
                base().auto(format!(
                    "{}{}",
                    style("T1", "paragraph", &text_properties(LINE)),
                    text_style("T1", "")
                )),
            ),
            (
                "text でない family の定義だけ",
                base().auto(style("T1", "paragraph", &text_properties(LINE))),
            ),
            (
                "family がない",
                base().auto(format!(
                    r#"<style:style style:name="T1">{}</style:style>"#,
                    text_properties(LINE)
                )),
            ),
            (
                "styles.xml の automatic-styles に同名",
                base()
                    .auto(text_style("T1", ""))
                    .styles_auto(text_style("T1", LINE)),
            ),
            (
                "styles.xml の automatic-styles だけ",
                base().styles_auto(text_style("T1", LINE)),
            ),
            (
                "content.xml の指定なしの定義が office:styles より先",
                base()
                    .auto(text_style("T1", ""))
                    .common(text_style("T1", LINE)),
            ),
            (
                "誤った属性名",
                base().auto(text_style("T1", r#"text:strike-through-style="solid""#)),
            ),
            (
                "食い違う重複定義（線あり・線なし）",
                base().auto(text_style("T1", LINE) + &text_style("T1", NONE)),
            ),
            (
                "食い違う重複定義（線なし・線あり）",
                base().auto(text_style("T1", NONE) + &text_style("T1", LINE)),
            ),
            (
                "食い違う重複定義（指定なし・線あり）",
                base().auto(text_style("T1", "") + &text_style("T1", LINE)),
            ),
            (
                "1 つのスタイルに食い違うプロパティ要素が 2 つ",
                base().auto(style(
                    "T1",
                    "text",
                    &(text_properties(LINE) + &text_properties("")),
                )),
            ),
            (
                "空要素のスタイルの後ろのプロパティ要素",
                base().auto(format!(
                    r#"<style:style style:name="T1" style:family="text"/>{}"#,
                    text_properties(LINE)
                )),
            ),
            (
                "default-style の中",
                base().auto(text_style("T1", "")).common(format!(
                    r#"<style:default-style style:family="text">{}</style:default-style>"#,
                    text_properties(LINE)
                )),
            ),
        ];
        for (label, doc) in kept {
            assert_eq!(
                search(ext, &doc, &skip_strike()),
                [body_hit(ext, "KEYgone")],
                "{ext} {label}"
            );
        }
    }
}

#[test]
fn every_line_value_of_the_specification_strikes() {
    for value in [
        "solid",
        "dotted",
        "dash",
        "long-dash",
        "dot-dash",
        "dot-dot-dash",
        "wave",
    ] {
        let doc = Doc::new(paragraph("odt", &format!("KEY{}", span("T1", "gone")))).auto(
            text_style("T1", &format!(r#"style:text-line-through-style="{value}""#)),
        );
        assert_eq!(
            search("odt", &doc, &skip_strike()),
            [body_hit("odt", "KEY")],
            "{value}"
        );
    }
}

#[test]
fn style_name_with_reference_matches_between_definition_and_span() {
    let doc = Doc::new(paragraph(
        "odt",
        &format!("KEY{}", span("A &amp; B", "gone")),
    ))
    .auto(text_style("A &amp; B", LINE));
    assert_eq!(
        search("odt", &doc, &skip_strike()),
        [body_hit("odt", "KEY")]
    );
}

#[test]
fn automatic_styles_inside_body_are_not_used() {
    for ext in FORMATS {
        let late = format!(
            "<office:automatic-styles>{}</office:automatic-styles>",
            text_style("T1", LINE)
        );
        let doc = Doc::new(late + &paragraph(ext, &format!("KEY{}", span("T1", "kept"))));
        assert_eq!(
            search(ext, &doc, &skip_strike()),
            [body_hit(ext, "KEYkept")],
            "{ext}"
        );
    }
}

#[test]
fn content_collection_ends_at_body() {
    let block =
        |styles: &str| format!("<office:automatic-styles>{styles}</office:automatic-styles>");
    let p = format!("<text:p>KEY{}</text:p>", span("T1", "kept"));
    let body = format!("<office:body><office:text>{p}</office:text></office:body>");
    let none = block(&text_style("T1", NONE));
    let late = block(&text_style("T1", LINE));
    for (label, inner) in [
        (
            "2 つの automatic-styles の食い違い（線あり・線なし）",
            format!("{late}{none}{body}"),
        ),
        (
            "2 つの automatic-styles の食い違い（線なし・線あり）",
            format!("{none}{late}{body}"),
        ),
        (
            "body の中（手前に automatic-styles がない）",
            format!("<office:body><office:text>{late}{p}</office:text></office:body>"),
        ),
    ] {
        let content = format!("<office:document-content {NS}>{inner}</office:document-content>");
        let (hits, warnings) = run("odt", &[("content.xml", content)], &skip_strike()).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(hits, [body_hit("odt", "KEYkept")], "{label}");
    }
}

/// `office:automatic-styles` と `office:styles` の外の定義と、`content.xml` の `office:styles` は使わない
#[test]
fn styles_outside_the_regular_containers_are_not_used() {
    let p = format!("<text:p>KEY{}</text:p>", span("T1", "kept"));
    let content = |before_body: &str| {
        format!(
            "<office:document-content {NS}>{before_body}<office:body><office:text>{p}</office:text></office:body></office:document-content>"
        )
    };
    let styles =
        |inner: &str| format!("<office:document-styles {NS}>{inner}</office:document-styles>");
    let line = text_style("T1", LINE);
    let in_styles = format!("<office:styles>{line}</office:styles>");
    for (label, content, styles) in [
        (
            "content.xml の office:styles",
            content(&in_styles),
            styles(""),
        ),
        ("content.xml の根の直下", content(&line), styles("")),
        (
            "styles.xml の office:styles の後ろ",
            content(""),
            styles(&format!("<office:styles></office:styles>{line}")),
        ),
    ] {
        let parts = [("content.xml", content), ("styles.xml", styles)];
        let (hits, _) = run("odt", &parts, &skip_strike()).unwrap();
        assert_eq!(hits, [body_hit("odt", "KEYkept")], "{label}");
    }
}

/// タブと空白も、取り消し線のスパンの中だけ落とす（本文とコメント）
#[test]
fn tab_and_space_are_dropped_only_in_struck_span() {
    let text = format!(
        "KEY<text:tab/>a<text:s/>{}b",
        span("T1", "<text:tab/>x<text:s/>")
    );
    let comment = format!("<office:annotation><text:p>{text}</text:p></office:annotation>");
    for ext in FORMATS {
        let doc =
            Doc::new(paragraph(ext, &format!("{text}{comment}"))).auto(text_style("T1", LINE));
        let mut hits = search(ext, &doc, &skip_strike());
        hits.sort();
        let mut expected = [body_hit(ext, "KEY\ta b"), comment_hit(ext, "KEY\ta b")];
        expected.sort();
        assert_eq!(hits, expected, "{ext}");
    }

    // ods のコメントは、段落の外（セルの直下）に置くのが普通
    let cell = format!(
        r#"<table:table table:name="S"><table:table-row><table:table-cell>{comment}</table:table-cell></table:table-row></table:table>"#
    );
    let doc = Doc::new(cell).auto(text_style("T1", LINE));
    assert_eq!(
        search("ods", &doc, &skip_strike()),
        [comment_hit("ods", "KEY\ta b")]
    );
}

// ─── スパンの入れ子 ──────────────────────────────────────────────

fn nesting_styles() -> String {
    text_style("Del", LINE)
        + &text_style("Plain", "")
        + &text_style("Keep", NONE)
        + r#"<style:style style:name="Child" style:family="text" style:parent-style-name="Common"/>"#
}

#[test]
fn nested_spans_restore_the_outer_strikethrough() {
    let cases = [
        // 線ありの中の、指定なしのスパンと定義のないスパンは、外側を引き継ぐ
        (
            span(
                "Del",
                &format!("a{}b{}c", span("Plain", "x"), span("Unknown", "y")),
            ),
            "KEYz",
        ),
        // 線ありの中の「線なし」は残り、その後ろは除外される
        (span("Del", &format!("a{}b", span("Keep", "x"))), "KEYxz"),
        // 空のコメント・テキストボックスの後ろも除外される
        (
            span("Del", "a<office:annotation/><draw:text-box/>b"),
            "KEYz",
        ),
        // 親のある指定なしのスタイルは、親を調べずに「線なし」とする
        (span("Del", &format!("a{}b", span("Child", "x"))), "KEYxz"),
        // リンク（`text:a`）も、スパンと同じように自分のスタイルを見る
        (
            r#"<text:a text:style-name="Del">a</text:a>"#.to_string(),
            "KEYz",
        ),
        (
            span("Del", r#"a<text:a text:style-name="Keep">x</text:a>b"#),
            "KEYxz",
        ),
        (span("Del", "a<text:a>x</text:a><text:a/>b"), "KEYz"),
        // ルビの文字（`text:ruby-text`）も同じ
        (
            span(
                "Del",
                r#"a<text:ruby><text:ruby-base>b</text:ruby-base><text:ruby-text text:style-name="Keep">x</text:ruby-text></text:ruby>c"#,
            ),
            "KEYxz",
        ),
        // 外側のスパンを抜けたら除外しない
        (span("Plain", &format!("a{}b", span("Del", "x"))), "KEYabz"),
    ];
    for ext in FORMATS {
        for (inner, expected) in &cases {
            let doc = Doc::new(paragraph(ext, &format!("KEY{inner}z"))).auto(nesting_styles());
            assert_eq!(
                search(ext, &doc, &skip_strike()),
                [body_hit(ext, expected)],
                "{ext} {inner}"
            );
        }
    }
}

#[test]
fn paragraph_inside_struck_span_is_not_struck() {
    for ext in FORMATS {
        let search_inner = |inner: &str| {
            let body = format!("KEY{}z", span("Del", &format!("a{inner}b")));
            let doc = Doc::new(paragraph(ext, &body)).auto(nesting_styles());
            search(ext, &doc, &skip_strike())
        };

        assert_eq!(
            search_inner("<office:annotation><text:p>KEYc</text:p></office:annotation>"),
            [comment_hit(ext, "KEYc"), body_hit(ext, "KEYz")],
            "{ext} コメント"
        );

        let note = r#"<text:note text:note-class="footnote"><text:note-body><text:p>KEYn</text:p></text:note-body></text:note>"#;
        // 脚注を別の段落として扱うのは odt だけで、ほかは外側の段落の一部になる
        let expected = if ext == "odt" {
            vec![hit("脚注", "脚注 1", "KEYn"), body_hit(ext, "KEYz")]
        } else {
            vec![body_hit(ext, "KEYKEYnz")]
        };
        assert_eq!(search_inner(note), expected, "{ext} 脚注");

        assert_eq!(
            search_inner(
                "<draw:frame><draw:text-box><text:p>KEYbox</text:p></draw:text-box></draw:frame>"
            ),
            [body_hit(ext, "KEYKEYboxz")],
            "{ext} テキストボックス"
        );

        // `draw:text-box` を挟まず、段落や見出しを直接持つ図形
        for shape in ["custom-shape", "rect", "ellipse"] {
            for tag in ["p", "h"] {
                let shape = format!(
                    "<draw:g><draw:{shape}><text:{tag}>KEYs</text:{tag}></draw:{shape}></draw:g>"
                );
                assert_eq!(
                    search_inner(&shape),
                    [body_hit(ext, "KEYKEYsz")],
                    "{ext} {shape}"
                );
            }
        }
    }
}

// ─── odp のマスター ──────────────────────────────────────────────

#[test]
fn master_strikethrough_is_resolved_in_styles_xml() {
    let master = format!(
        "<style:master-page><draw:frame><draw:text-box><text:p>KEY{}</text:p></draw:text-box></draw:frame></style:master-page>",
        span("T1", "gone")
    );
    let base = || Doc::new("").master(master.clone());
    let expect = |doc: Doc, value: &str, label: &str| {
        assert_eq!(
            search("odp", &doc, &skip_strike()),
            [hit("マスター", "段落 1", value)],
            "{label}"
        );
    };
    expect(
        base().styles_auto(text_style("T1", LINE)),
        "KEY",
        "styles.xml の automatic-styles",
    );
    expect(
        base().common(text_style("T1", LINE)),
        "KEY",
        "office:styles",
    );
    expect(
        base().auto(text_style("T1", LINE)),
        "KEYgone",
        "content.xml の定義はマスターに使わない",
    );
    expect(
        base()
            .styles_auto(text_style("T1", NONE))
            .common(text_style("T1", LINE)),
        "KEYgone",
        "automatic-styles が office:styles より先",
    );
}

// ─── 非表示スライドと非表示シート ────────────────────────────────

/// 1 枚目（`attrs` を付ける）と 2 枚目のスライドかシート
fn two(ext: &str, attrs: &str) -> String {
    if ext == "odp" {
        format!(
            "<draw:page{attrs}><text:p>KEYfirst</text:p></draw:page><draw:page><text:p>KEYsecond</text:p></draw:page>"
        )
    } else {
        let row = |text: &str| {
            format!(
                "<table:table-row><table:table-cell><text:p>{text}</text:p></table:table-cell></table:table-row>"
            )
        };
        format!(
            r#"<table:table table:name="H"{attrs}>{}</table:table><table:table table:name="V">{}</table:table>"#,
            row("KEYfirst"),
            row("KEYsecond")
        )
    }
}

fn both(ext: &str) -> Vec<Hit> {
    let mut hits = second(ext);
    hits.insert(
        0,
        if ext == "odp" {
            hit("スライド1", "段落 1", "KEYfirst")
        } else {
            hit("H", "A1", "KEYfirst")
        },
    );
    hits
}

fn second(ext: &str) -> Vec<Hit> {
    vec![if ext == "odp" {
        hit("スライド2", "段落 1", "KEYsecond")
    } else {
        hit("V", "A1", "KEYsecond")
    }]
}

#[test]
fn hidden_slide_and_sheet_are_read_from_their_styles() {
    // (形式, 参照の属性, family, プロパティ要素, 非表示の値, 表示の値, 直接の指定)
    let cases = [
        (
            "odp",
            r#" draw:style-name="S1""#,
            "drawing-page",
            page_properties as fn(&str) -> String,
            "hidden",
            "visible",
            r#" presentation:visibility="hidden""#,
        ),
        (
            "ods",
            r#" table:style-name="S1""#,
            "table",
            table_properties,
            "false",
            "true",
            r#" table:display="false""#,
        ),
    ];
    for (ext, reference, family, properties, hidden, visible, direct) in cases {
        let def = |family: &str, value: &str| style("S1", family, &properties(value));
        let with = |auto: String| Doc::new(two(ext, reference)).auto(auto);

        for (label, doc) in [
            ("非表示", with(def(family, hidden))),
            ("同じ内容の定義が 2 つ", with(def(family, hidden).repeat(2))),
        ] {
            assert_eq!(
                search(ext, &doc, &exclude_hidden()),
                second(ext),
                "{ext} {label}"
            );
            assert_eq!(
                search(ext, &doc, &SearchCriteria::default()),
                both(ext),
                "{ext} {label}: 非表示を除かないとき"
            );
        }

        for (label, doc) in [
            ("表示", with(def(family, visible))),
            ("大文字の値", with(def(family, &hidden.to_uppercase()))),
            ("family 違い", with(def("graphic", hidden))),
            ("直接書いた指定", Doc::new(two(ext, direct))),
            (
                "office:styles の定義",
                Doc::new(two(ext, reference)).common(def(family, hidden)),
            ),
            (
                "styles.xml の automatic-styles",
                Doc::new(two(ext, reference)).styles_auto(def(family, hidden)),
            ),
            (
                "食い違う重複定義（非表示・表示）",
                with(def(family, hidden) + &def(family, visible)),
            ),
            (
                "食い違う重複定義（表示・非表示）",
                with(def(family, visible) + &def(family, hidden)),
            ),
            (
                "1 つのスタイルに食い違うプロパティ要素が 2 つ",
                with(style(
                    "S1",
                    family,
                    &(properties(hidden) + &properties(visible)),
                )),
            ),
        ] {
            assert_eq!(
                search(ext, &doc, &exclude_hidden()),
                both(ext),
                "{ext} {label}"
            );
        }
    }
}

#[test]
fn broken_styles_xml_does_not_fail_the_file_when_only_excluding_hidden() {
    for ext in FORMATS {
        let doc = Doc::new(paragraph(ext, "KEY"));
        let mut parts = doc.parts(ext);
        parts[1].1 = format!("<office:document-styles {NS}><office:styles>");
        let (hits, _) = run(ext, &parts, &exclude_hidden()).unwrap();
        assert_eq!(hits, [body_hit(ext, "KEY")], "{ext}");
    }
}

// ─── 段落とセルのスタイルの取り消し線 ────────────────────────────

fn para_style(name: &str, attrs: &str) -> String {
    style(name, "paragraph", &text_properties(attrs))
}

fn cell_style(name: &str, attrs: &str) -> String {
    style(name, "table-cell", &text_properties(attrs))
}

/// 段落とセルのスタイル。`PDel`・`CDel` は線あり、`Keep` は線なし、`Plain` は指定なし
fn block_styles() -> String {
    para_style("PDel", LINE)
        + &para_style("PKeep", NONE)
        + &para_style("PPlain", "")
        + &cell_style("CDel", LINE)
        + &cell_style("CDel2", TYPE)
        + &cell_style("CKeep", NONE)
        + &cell_style("CPlain", "")
        + &text_style("Keep", NONE)
}

fn ods_doc(body: impl Into<String>) -> Doc {
    Doc::new(body).auto(block_styles())
}

fn sheet(name: &str, content: &str) -> String {
    format!(r#"<table:table table:name="{name}">{content}</table:table>"#)
}

fn row(attrs: &str, cells: &str) -> String {
    format!("<table:table-row{attrs}>{cells}</table:table-row>")
}

fn cell(attrs: &str, content: &str) -> String {
    format!("<table:table-cell{attrs}>{content}</table:table-cell>")
}

fn p(text: &str) -> String {
    format!("<text:p>{text}</text:p>")
}

fn cell_name(name: &str) -> String {
    format!(r#" table:style-name="{name}""#)
}

fn default_cell(name: &str) -> String {
    format!(r#" table:default-cell-style-name="{name}""#)
}

/// 線ありの段落スタイルを指す段落や見出し
fn struck_block(tag: &str, style: &str, inner: &str) -> String {
    format!(r#"<text:{tag} text:style-name="{style}">{inner}</text:{tag}>"#)
}

fn in_body(ext: &str, block: &str) -> String {
    match ext {
        "odt" => block.to_string(),
        "ods" => sheet("S", &row("", &cell("", block))),
        _ => format!("<draw:page>{block}</draw:page>"),
    }
}

#[test]
fn paragraph_style_strikes_paragraphs_and_headings() {
    for ext in FORMATS {
        for tag in ["p", "h"] {
            let body = in_body(ext, &struck_block(tag, "PDel", "KEYgone"));
            for (label, doc) in [
                ("automatic-styles", ods_doc(body.clone())),
                (
                    "office:styles",
                    Doc::new(body.clone()).common(para_style("PDel", LINE)),
                ),
            ] {
                assert_eq!(
                    search(ext, &doc, &skip_strike()),
                    [] as [Hit; 0],
                    "{ext} {tag} {label}"
                );
                assert_eq!(
                    search(ext, &doc, &SearchCriteria::default()),
                    [body_hit(ext, "KEYgone")],
                    "{ext} {tag} {label}: 取り消し線を除かないとき"
                );
            }
            for name in ["PKeep", "PPlain", "Undefined", ""] {
                let doc = ods_doc(in_body(ext, &struck_block(tag, name, "KEYkept")));
                assert_eq!(
                    search(ext, &doc, &skip_strike()),
                    [body_hit(ext, "KEYkept")],
                    "{ext} {tag} {name}"
                );
            }
        }
    }
}

#[test]
fn paragraph_style_strikes_notes_and_master() {
    let notes = format!(
        "<draw:page><presentation:notes><draw:frame><draw:text-box>{}{}</draw:text-box></draw:frame></presentation:notes></draw:page>",
        struck_block("p", "PDel", "KEYgone"),
        p("KEYkept")
    );
    let doc = ods_doc(notes);
    assert_eq!(
        search("odp", &doc, &skip_strike()),
        [hit("スライド1ノート", "段落 2", "KEYkept")]
    );
    assert_eq!(search("odp", &doc, &SearchCriteria::default()).len(), 2);

    let master = format!(
        "<style:master-page><draw:frame><draw:text-box>{}{}</draw:text-box></draw:frame></style:master-page>",
        struck_block("p", "M", "KEYgone"),
        p("KEYkept")
    );
    let base = || Doc::new("").master(master.clone());
    for (label, doc) in [
        (
            "styles.xml の automatic-styles",
            base().styles_auto(para_style("M", LINE)),
        ),
        ("office:styles", base().common(para_style("M", LINE))),
    ] {
        assert_eq!(
            search("odp", &doc, &skip_strike()),
            [hit("マスター", "段落 2", "KEYkept")],
            "{label}"
        );
        assert_eq!(
            search("odp", &doc, &SearchCriteria::default()).len(),
            2,
            "{label}"
        );
    }
}

#[test]
fn only_spans_without_line_remain_in_struck_paragraph() {
    let inner = format!(
        "KEY{}<text:s/>x<text:tab/><text:a>y</text:a>{}{}",
        span("Keep", "KEYa"),
        span("Unknown", "z"),
        span("Keep", "b"),
    );
    for ext in FORMATS {
        let doc = ods_doc(in_body(ext, &struck_block("p", "PDel", &inner)));
        assert_eq!(
            search(ext, &doc, &skip_strike()),
            [body_hit(ext, "KEYab")],
            "{ext}"
        );
        assert_eq!(
            search(ext, &doc, &SearchCriteria::default()),
            [body_hit(ext, "KEYKEYa x\tyzb")],
            "{ext}"
        );
    }
}

#[test]
fn contents_nested_in_struck_paragraph_are_kept() {
    for ext in FORMATS {
        let search_inner = |inner: &str| {
            let block = struck_block("p", "PDel", &format!("KEYgone{inner}"));
            search(ext, &ods_doc(in_body(ext, &block)), &skip_strike())
        };
        assert_eq!(
            search_inner("<office:annotation><text:p>KEYc</text:p></office:annotation>"),
            [comment_hit(ext, "KEYc")],
            "{ext} コメント"
        );
        let note = r#"<text:note text:note-class="footnote"><text:note-body><text:p>KEYn</text:p></text:note-body></text:note>"#;
        let expected = if ext == "odt" {
            vec![hit("脚注", "脚注 1", "KEYn")]
        } else {
            vec![body_hit(ext, "KEYn")]
        };
        assert_eq!(search_inner(note), expected, "{ext} 脚注");
        assert_eq!(
            search_inner(
                "<draw:frame><draw:text-box><text:p>KEYbox</text:p></draw:text-box></draw:frame>"
            ),
            [body_hit(ext, "KEYbox")],
            "{ext} テキストボックス"
        );
    }
}

#[test]
fn paragraph_and_text_families_of_the_same_name_are_distinguished() {
    let body = |ext| {
        in_body(
            ext,
            &struck_block("p", "X", &format!("KEY{}", span("X", "span"))),
        )
    };
    for ext in FORMATS {
        let text_struck = Doc::new(body(ext)).auto(text_style("X", LINE) + &para_style("X", NONE));
        assert_eq!(
            search(ext, &text_struck, &skip_strike()),
            [body_hit(ext, "KEY")],
            "{ext} 文字だけ線あり"
        );
        let para_struck = Doc::new(body(ext)).auto(para_style("X", LINE) + &text_style("X", NONE));
        assert_eq!(
            search(ext, &para_struck, &skip_strike()),
            [] as [Hit; 0],
            "{ext} 段落だけ線あり（スパンは線なし）"
        );
        for doc in [text_struck, para_struck] {
            assert_eq!(
                search(ext, &doc, &SearchCriteria::default()),
                [body_hit(ext, "KEYspan")],
                "{ext}"
            );
        }
    }
    // 段落だけ線ありのとき、線なしのスパンは残る
    for ext in FORMATS {
        let doc = Doc::new(in_body(
            ext,
            &struck_block("p", "X", &format!("gone{}", span("X", "KEYspan"))),
        ))
        .auto(para_style("X", LINE) + &text_style("X", NONE));
        assert_eq!(
            search(ext, &doc, &skip_strike()),
            [body_hit(ext, "KEYspan")],
            "{ext}"
        );
    }
}

/// セル・行・列の既定の名前の全組み合わせ。先に見つかった空でない名前で決まる
#[test]
fn cell_value_is_taken_from_cell_row_column_in_order() {
    // `None` は属性なし
    const NAMES: [Option<&str>; 6] = [
        None,
        Some(""),
        Some("CDel"),
        Some("CKeep"),
        Some("CPlain"),
        Some("Undefined"),
    ];
    let attr = |f: fn(&str) -> String, n: Option<&str>| n.map(f).unwrap_or_default();
    let mut body = String::new();
    let mut expected = Vec::new();
    let mut all = Vec::new();
    for (i, c) in NAMES.into_iter().enumerate() {
        for (j, r) in NAMES.into_iter().enumerate() {
            for (k, col) in NAMES.into_iter().enumerate() {
                let name = format!("S{i}{j}{k}");
                let column = format!("<table:table-column{}/>", attr(default_cell, col));
                let cells = cell(&attr(cell_name, c), &p("KEY"));
                body += &sheet(&name, &(column + &row(&attr(default_cell, r), &cells)));
                let effective = [c, r, col].into_iter().flatten().find(|n| !n.is_empty());
                if effective != Some("CDel") {
                    expected.push(hit(&name, "A1", "KEY"));
                }
                all.push(hit(&name, "A1", "KEY"));
            }
        }
    }
    let doc = ods_doc(body);
    assert_eq!(search("ods", &doc, &skip_strike()), expected);
    assert_eq!(search("ods", &doc, &SearchCriteria::default()), all);
}

#[test]
fn cell_styles_in_common_styles_are_used() {
    let body = sheet(
        "S",
        &row(
            "",
            &(cell(&cell_name("C"), &p("KEYgone")) + &cell("", &p("KEY"))),
        ),
    );
    let doc = Doc::new(body).common(cell_style("C", LINE));
    assert_eq!(search("ods", &doc, &skip_strike()), [hit("S", "B1", "KEY")]);
    assert_eq!(search("ods", &doc, &SearchCriteria::default()).len(), 2);
}

#[test]
fn column_defaults_follow_repeat_boundaries() {
    let column = |name: &str, n: usize| {
        format!(
            r#"<table:table-column{} table:number-columns-repeated="{n}"/>"#,
            default_cell(name)
        )
    };
    // 列 1-2 は線なし、3-5 は線あり（CDel 2 列と CDel2 1 列）、6 は線なし、7 は線あり
    let columns = column("CKeep", 2)
        + &column("CDel", 2)
        + &column("CDel2", 1)
        + &column("CPlain", 1)
        + &column("CDel", 1);
    let each: String = (1..=8).map(|i| cell("", &p(&format!("KEY{i}")))).collect();
    // 繰り返すセルは先頭の列で判定し、後ろのセルの列は繰り返し数だけ進む
    let repeated = |n: usize, text: &str| {
        cell(
            &format!(r#" table:number-columns-repeated="{n}""#),
            &p(text),
        )
    };
    let spans_2_to_4 = cell("", &p("KEYa")) + &repeated(3, "KEYb") + &cell("", &p("KEYc"));
    let spans_3_to_5 = repeated(2, "KEYd") + &repeated(3, "KEYe") + &repeated(1, "KEYf");
    let covered = r#"<table:covered-table-cell table:number-columns-repeated="2"><text:p>KEYg</text:p></table:covered-table-cell><table:covered-table-cell><text:p>KEYh</text:p></table:covered-table-cell>"#;
    let doc = ods_doc(sheet(
        "S",
        &(columns
            + &row("", &each)
            + &row("", &spans_2_to_4)
            + &row("", &spans_3_to_5)
            + &row("", covered)),
    ));
    assert_eq!(
        search("ods", &doc, &skip_strike()),
        [
            hit("S", "A1", "KEY1"),
            hit("S", "B1", "KEY2"),
            hit("S", "F1", "KEY6"),
            hit("S", "H1", "KEY8"),
            hit("S", "A2", "KEYa"),
            hit("S", "B2", "KEYb"),
            // 列 5 の KEYc は線あり
            hit("S", "A3", "KEYd"),
            // KEYe は列 3、KEYf は列 6
            hit("S", "F3", "KEYf"),
            hit("S", "A4", "KEYg"),
        ]
    );
    assert_eq!(search("ods", &doc, &SearchCriteria::default()).len(), 16);
}

#[test]
fn row_and_column_defaults_do_not_carry_over() {
    let column = format!("<table:table-column{}/>", default_cell("CDel"));
    let two = |a: &str, b: &str| cell("", &p(a)) + &cell("", &p(b));
    let first = column
        + &row("", &two("KEYgone", "KEY1"))
        + &row(&default_cell("CDel"), &two("KEYgone", "KEYgone"))
        + &row("", &two("KEYgone", "KEY2"))
        + &row(
            &format!(
                r#"{} table:number-rows-repeated="3""#,
                default_cell("CKeep")
            ),
            &two("KEY3", "KEY4"),
        )
        + &row("", &two("KEYgone", "KEY5"));
    // 2 枚目と 3 枚目のシートには列の定義がない
    let second = row(&default_cell("CDel"), &two("KEYgone", "KEYgone"));
    let third = row("", &two("KEY6", "KEY7"));
    let doc = ods_doc(sheet("S", &first) + &sheet("T", &second) + &sheet("U", &third));
    assert_eq!(
        search("ods", &doc, &skip_strike()),
        [
            hit("S", "B1", "KEY1"),
            hit("S", "B3", "KEY2"),
            hit("S", "A4", "KEY3"),
            hit("S", "B4", "KEY4"),
            hit("S", "B7", "KEY5"),
            hit("U", "A1", "KEY6"),
            hit("U", "B1", "KEY7"),
        ]
    );
    assert_eq!(search("ods", &doc, &SearchCriteria::default()).len(), 14);
}

#[test]
fn cell_value_applies_only_to_direct_paragraphs() {
    let struck_cell = |content: &str| sheet("S", &row("", &cell(&cell_name("CDel"), content)));
    let annotation = "<office:annotation><text:p>KEYc</text:p></office:annotation>";
    let nested = |cells: &str| {
        format!("<table:table><table:table-row>{cells}</table:table-row></table:table>")
    };

    // (中身, 残るヒット)
    let cases: Vec<(String, Vec<Hit>)> = vec![
        (p("KEYgone"), vec![]),
        (
            format!("{annotation}{}", p("KEYgone")),
            vec![hit("S", "A1", "KEYc")],
        ),
        (
            format!(
                "<draw:frame><draw:text-box>{}</draw:text-box></draw:frame>{}",
                p("KEYbox"),
                p("KEYgone")
            ),
            vec![hit("S", "A1", "KEYbox")],
        ),
        (
            format!("<draw:rect>{}</draw:rect>", p("KEYshape")),
            vec![hit("S", "A1", "KEYshape")],
        ),
        (
            format!(
                "<text:list><text:list-item>{}</text:list-item></text:list>{}",
                p("KEYlist"),
                p("KEYgone")
            ),
            vec![hit("S", "A1", "KEYlist")],
        ),
        // 中の表のセルは、そのセル自身の指定だけを見る。中の表の後ろの段落は外側のセルの値
        (
            format!("{}{}", nested(&cell("", &p("KEYinner"))), p("KEYgone")),
            vec![hit("S", "A1", "KEYinner")],
        ),
        (
            nested(&(cell(&cell_name("CDel"), &p("KEYgone")) + &cell("", &p("KEYb")))),
            vec![hit("S", "A1", "KEYb")],
        ),
        // 段落のスタイルの指定がセルより優先
        (
            struck_block("p", "PKeep", "KEYkeep"),
            vec![hit("S", "A1", "KEYkeep")],
        ),
        (struck_block("p", "PPlain", "KEYgone"), vec![]),
        // 段落の中の線なしのスパンは残る
        (
            p(&format!("gone{}", span("Keep", "KEYspan"))),
            vec![hit("S", "A1", "KEYspan")],
        ),
    ];
    for (content, expected) in cases {
        let doc = ods_doc(struck_cell(&content));
        assert_eq!(search("ods", &doc, &skip_strike()), expected, "{content}");
        assert!(
            !search("ods", &doc, &SearchCriteria::default()).is_empty(),
            "{content}"
        );
    }

    // 中の表のセルには、行と列の既定を使わない
    let column = format!("<table:table-column{}/>", default_cell("CDel"));
    let doc = ods_doc(sheet(
        "S",
        &(column
            + &row(
                &default_cell("CDel"),
                &cell(&cell_name("CKeep"), &nested(&cell("", &p("KEYinner")))),
            )),
    ));
    assert_eq!(
        search("ods", &doc, &skip_strike()),
        [hit("S", "A1", "KEYinner")]
    );
}

#[test]
fn empty_elements_leave_no_value_behind() {
    let struck = cell_name("CDel");
    let body = sheet(
        "S",
        &row(
            "",
            &(format!("<table:table-cell{struck}/>")
                + &cell("", &p("KEY1"))
                + &cell(
                    &struck,
                    &format!(
                        r#"<text:p/><text:p text:style-name="PDel"/><draw:rect/><text:h/>{}"#,
                        p("KEYgone")
                    ),
                )
                + &cell("", &p("KEY2"))),
        ),
    );
    assert_eq!(
        search("ods", &ods_doc(body), &skip_strike()),
        [hit("S", "B1", "KEY1"), hit("S", "D1", "KEY2")]
    );
    for ext in FORMATS {
        let block = format!(
            r#"<text:p text:style-name="PDel"/><text:h text:style-name="PDel"/>{}"#,
            p("KEY")
        );
        let doc = ods_doc(in_body(ext, &block));
        assert_eq!(
            search(ext, &doc, &skip_strike()),
            [body_hit(ext, "KEY")],
            "{ext}"
        );
    }
}

/// 文字の書式がセルのスタイルに付くかを確認できていないので、odt の表のセルは対象外
#[test]
fn cell_styles_are_not_used_outside_ods() {
    let body = format!(
        "<table:table><table:table-row>{}</table:table-row></table:table>",
        cell(&cell_name("CDel"), &p("KEY"))
    );
    let doc = ods_doc(body);
    assert_eq!(
        search("odt", &doc, &skip_strike()),
        [hit("表1", "行1列1", "KEY")]
    );
}

#[test]
fn huge_repeat_counts_and_names_do_not_stall() {
    let long = "N".repeat(1_000_000);
    let max = usize::MAX;
    let column = |name: &str| {
        format!(
            r#"<table:table-column{} table:number-columns-repeated="{max}"/>"#,
            default_cell(name)
        )
    };
    let repeated = |text: &str| {
        cell(
            &format!(r#" table:number-columns-repeated="{max}""#),
            &p(text),
        )
    };
    let body = sheet(
        "S",
        &(column("CDel")
            + &column("CDel")
            + &column(&long)
            + &row(
                &default_cell(&long),
                &(cell("", &p("KEY1")) + &repeated("KEYr") + &cell("", &p("KEY2"))),
            )
            + &row("", &(repeated("KEYgone") + &cell("", &p("KEYgone"))))),
    );
    let doc = ods_doc(body);
    let hits = search("ods", &doc, &skip_strike());
    // 行の既定（未定義の名前）がある 1 行目は残る。2 行目は列の既定で線あり
    assert_eq!(hits.len(), 3, "{hits:?}");
    assert_eq!(hits[0].2, "KEY1");
    assert!(hits.iter().all(|h| h.1.ends_with('1')), "{hits:?}");
}

/// 行の既定は、その行の中だけで使う（行の外のセルは規格にないが、内容を漏らさない）
#[test]
fn row_default_ends_with_the_row() {
    let outside = cell("", &p("KEYkept"));
    let struck_row = row(&default_cell("CDel"), &cell("", &p("KEYgone")));
    let doc = ods_doc(sheet("S", &(struck_row.clone() + &outside)) + &sheet("T", &struck_row));
    let hits = search("ods", &doc, &skip_strike());
    let values: Vec<_> = hits.iter().map(|h| h.2.as_str()).collect();
    assert_eq!(values, ["KEYkept"]);
}

/// 行と列の既定は、table 名前空間の属性だけを読む
#[test]
fn cell_defaults_of_other_namespaces_are_ignored() {
    let cells = cell("", &p("KEY1")) + &cell("", &p("KEY2"));
    let both = [hit("S", "A1", "KEY1"), hit("S", "B1", "KEY2")];
    for attr in [
        r#" xmlns:x="urn:x" x:default-cell-style-name="CDel""#,
        r#" text:default-cell-style-name="CDel""#,
        r#" default-cell-style-name="CDel""#,
        r#" xmlns:default-cell-style-name="CDel""#,
        r#" xmlns:x="urn:x" x:default-cell-style-name="CDel" table:default-cell-style-name="CKeep""#,
    ] {
        let column = format!(r#"<table:table-column{attr} table:number-columns-repeated="5"/>"#);
        for (label, content) in [("行", row(attr, &cells)), ("列", column + &row("", &cells))] {
            let doc = ods_doc(sheet("S", &content));
            assert_eq!(search("ods", &doc, &skip_strike()), both, "{label}: {attr}");
        }
    }
}

/// シートの図形の中の表の列と行は、シート自身のセルに影響しない。図形の中の表のセルは、自分のスタイルだけを見る
#[test]
fn table_in_sheet_shape_does_not_change_cells_of_the_sheet() {
    let shapes = |content: &str| {
        format!(
            "<table:shapes><draw:frame><draw:text-box><table:table>{content}</table:table></draw:text-box></draw:frame></table:shapes>"
        )
    };
    let columns =
        |attrs: &str| format!(r#"<table:table-column{attrs} table:number-columns-repeated="2"/>"#);
    let cells = |a: &str, b: &str| cell("", &p(a)) + &cell("", &p(b));
    let values = |content: String, criteria: &SearchCriteria| -> Vec<String> {
        search("ods", &ods_doc(sheet("S", &content)), criteria)
            .into_iter()
            .map(|h| h.2)
            .collect()
    };
    let struck = default_cell("CDel");
    let sheet_row = row("", &cells("KEY1", "KEY2"));

    // 図形の中の表の列の既定
    let content = shapes(&columns(&struck)) + &columns("") + &sheet_row;
    assert_eq!(values(content, &skip_strike()), ["KEY1", "KEY2"]);

    // 図形の中の表の列の数だけ、シートの列の番号がずれない
    let column = format!("<table:table-column{struck}/>");
    let content = shapes(&columns("")) + &column + &row("", &cells("KEYgone", "KEY2"));
    assert_eq!(values(content, &skip_strike()), ["KEY2"]);

    // 図形の中の表に行もある。既定は、中の表のセルにも使わない
    let inner_cells = cells("KEYshape", "KEYtext") + &cell(&cell_name("CDel"), &p("KEYgone"));
    let inner = columns(&struck) + &row(&struck, &inner_cells);
    let content = shapes(&inner) + &sheet_row;
    assert_eq!(
        values(content, &skip_strike()),
        ["KEYshape", "KEYtext", "KEY1", "KEY2"]
    );

    // シートの列の既定は、図形の中の表のセルに使わない（規格と違い、列の定義が図形より前にあるとき）
    let content = columns(&struck) + &shapes(&row("", &cells("KEYshape", "KEYtext")));
    assert_eq!(values(content, &skip_strike()), ["KEYshape", "KEYtext"]);

    // 非表示の列も同じ
    let hidden = columns(r#" table:visibility="collapse""#);
    let content = shapes(&hidden) + &columns("") + &sheet_row;
    assert_eq!(values(content, &exclude_hidden()), ["KEY1", "KEY2"]);
}

/// 取り消し線を除くとき、シートの図形の段落は、段落と文字のスタイルに従う。行と列の既定は使わない
#[test]
fn text_of_sheet_shape_follows_paragraph_and_text_styles() {
    let shapes = format!(
        "<table:shapes><draw:rect>{}{}{}</draw:rect></table:shapes>",
        struck_block("p", "PDel", "KEYgone"),
        p(&format!("KEY1{}", span("Del", "gone"))),
        p("KEY2"),
    );
    let column = format!("<table:table-column{}/>", default_cell("CDel"));
    let content = shapes + &column + &row("", &cell("", &p("KEYcell")));
    let doc = Doc::new(sheet("S", &content)).auto(block_styles() + &text_style("Del", LINE));
    assert_eq!(
        search("ods", &doc, &skip_strike()),
        [hit("S", "図形", "KEY1"), hit("S", "図形", "KEY2")]
    );
}

/// 非表示のシートは、図形の文字とシート名も除外する
#[test]
fn shapes_and_name_of_hidden_sheet_are_excluded() {
    let shape = |text: &str| {
        format!(
            "<table:shapes><draw:rect>{}</draw:rect></table:shapes>",
            p(text)
        )
    };
    let hidden = format!(
        r#"<table:table table:name="KEY隠" table:style-name="Hid">{}</table:table>"#,
        shape("KEY1")
    );
    let doc = Doc::new(hidden + &sheet("KEY表", &shape("KEY2"))).auto(style(
        "Hid",
        "table",
        &table_properties("false"),
    ));
    let visible = [
        hit("KEY表", "(シート名)", "KEY表"),
        hit("KEY表", "図形", "KEY2"),
    ];
    assert_eq!(search("ods", &doc, &exclude_hidden()), visible);
    let mut all = vec![
        hit("KEY隠", "(シート名)", "KEY隠"),
        hit("KEY隠", "図形", "KEY1"),
    ];
    all.extend(visible);
    assert_eq!(search("ods", &doc, &SearchCriteria::default()), all);
}

/// 表の名前空間にない `shapes` で行を包んでも、セルの場所は変わらない
#[test]
fn shapes_of_other_namespaces_are_ignored() {
    let content = format!(
        "<text:shapes>{}</text:shapes>",
        row("", &cell("", &p("KEYcell")))
    );
    assert_eq!(
        search(
            "ods",
            &ods_doc(sheet("S", &content)),
            &SearchCriteria::default()
        ),
        [hit("S", "A1", "KEYcell")]
    );
}
