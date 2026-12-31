// src/odf/mod.rs
pub(crate) mod context;
pub mod odp;
pub mod ods;
pub mod odt;
pub(crate) mod styles;

use quick_xml::events::BytesStart;
use std::path::Path;
use zip::ZipArchive;

use crate::criteria::SearchCriteria;
use crate::hits::HitList;
use crate::result::{ItemType, MatchResult};
use crate::xml_util::Truncated;
use crate::zip_util::{Archive, MAX_TOTAL_BYTES, PartFailures, require};
use regex::Regex;
use styles::{StyleMap, collect_common_styles};

pub(super) use crate::xml_util::attr_str;

/// ODF 3形式（odt / ods / odp）に共通するエントリ処理。
/// content.xml（必須）と styles.xml（任意）を読み、styles.xml の `office:styles` を
/// 集めてから `parse` に渡す。content.xml のスタイルは `parse` が読みながら集める。
/// `kind` は "ODT" 等のエラーメッセージ用ラベル。
/// `parse` は結果を `HitList` に加え、`content.xml` が打ち切られていたら `Err` を返す
/// （ファイル全体の `Err` になる）。
/// `styles.xml` を読む形式（ODP のマスター）は、渡される `failures` に `absorb` する。
pub(super) fn search_odf_file(
    kind: &str,
    path: &Path,
    criteria: &SearchCriteria,
    limit: usize,
    parse: impl FnOnce(
        &str,
        &str,
        &StyleMap,
        &mut PartFailures,
        &mut HitList,
    ) -> Result<(), Truncated<()>>,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    search_odf_file_with_total_limit(kind, path, criteria, limit, MAX_TOTAL_BYTES, parse)
}

/// [`search_odf_file`] の本体。展開の合計の上限はテストで小さい値を渡せるように引数で受ける。
fn search_odf_file_with_total_limit(
    kind: &str,
    path: &Path,
    criteria: &SearchCriteria,
    limit: usize,
    total_limit: u64,
    parse: impl FnOnce(
        &str,
        &str,
        &StyleMap,
        &mut PartFailures,
        &mut HitList,
    ) -> Result<(), Truncated<()>>,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{kind} オープンエラー: {e}"))?;
    let zip = ZipArchive::new(file).map_err(|e| format!("{kind} ZIP エラー: {e}"))?;
    let mut zf = Archive::with_total_limit(zip, total_limit);

    // content.xml は本体なので、読み取り失敗はファイル全体の Err にする
    let content_xml = crate::zip_util::read_zip_entry_result(&mut zf, "content.xml")?
        .ok_or_else(|| format!("{kind} パースエラー: content.xml が見つかりません"))?;
    let mut failures = PartFailures::default();
    // 取り消し線を除外するときは全体の解釈に関わるので、読み取り失敗はファイル全体の
    // Err にする。除外しないときに失うのは ODP のマスターの内容だけなので警告で続ける
    let styles_xml = if criteria.skip_strikethrough {
        crate::zip_util::read_zip_entry_result(&mut zf, "styles.xml")?
    } else {
        failures.read(&mut zf, "styles.xml")
    }
    .unwrap_or_default();

    // 取り消し線の判定に使う文書が打ち切られていたら、どの文書かを示して Err にする
    // （content.xml の打ち切りは、下の `require` で Err になる）
    let common_styles = if criteria.skip_strikethrough {
        require("styles.xml", collect_common_styles(&styles_xml))?
    } else {
        StyleMap::default()
    };

    // content.xml は本体なので、打ち切りはファイル全体の Err にする
    let mut hits = HitList::new(path, limit);
    require(
        "content.xml",
        parse(
            &content_xml,
            &styles_xml,
            &common_styles,
            &mut failures,
            &mut hits,
        ),
    )?;

    Ok(hits.into_results(failures.into_warnings()))
}

/// ODF パーサー共通の「マッチしたら結果に追加」ヘルパー。
/// `buf` を trim して空なら何もしない。マッチしない場合も何もしない。
pub(super) fn push_if_match(
    hits: &mut HitList,
    buf: &str,
    pattern: &Regex,
    criteria: &SearchCriteria,
    section: impl AsRef<str> + Into<String>,
    item_type: ItemType,
    location: impl AsRef<str> + Into<String>,
) {
    let text = buf.trim();
    if text.is_empty() {
        return;
    }
    if let Some(highlighted) = hits.highlight(text, pattern, criteria.ignore_width()) {
        hits.push(section, location, item_type, highlighted, text);
    }
}

/// ODF の本文ハンドラーが、開始 + 終了として扱わずに無視する空要素。
///
/// - 自己閉じの段落 `<text:p/>` `<text:h/>`: 数えると「段落 N」「行 N」「コメントの段落 N」の
///   番号が変わる
/// - `<text:span/>`: 中身が無いので無視しても結果は変わらない
/// - `<text:hidden-text/>`: `</text:hidden-text>` はどの要素の終了かを見ずに隠しテキストの
///   深さを減らすので、終了として扱うと、隠しテキストの除外が途中で解ける
pub(super) fn ignores_empty_element(e: &BytesStart) -> bool {
    matches!(e.local_name().as_ref(), "p" | "h" | "span" | "hidden-text")
}

/// `<text:s>` 1 要素から展開する空白の上限。
///
/// `text:c` は任意の大きさを指定できるので、上限がないと数十バイトの要素で
/// メモリを使い切れる（確保の失敗はプロセスの異常終了になる）。要素は
/// 接頭辞を省いても（`<s c="100"/>`）12 バイト要るため、content.xml の上限 50MB（S-2）
/// いっぱいに並べても、展開後は約 440MB に収まる。100 個を超える連続した空白の数を区別して
/// 検索する用途は考えにくい。
const MAX_SPACES_PER_ELEMENT: usize = 100;

/// 段落の中で文字の代わりに使う要素（`<text:s>` の空白、`<text:tab>` のタブ、
/// `<text:line-break>` の改行）が表す文字を `buf` に追記する。ほかの要素では何もしない。
pub(super) fn push_whitespace(buf: &mut String, e: &BytesStart) {
    match e.local_name().as_ref() {
        "s" => push_spaces(buf, e),
        "tab" => buf.push('\t'),
        "line-break" => buf.push('\n'),
        _ => {}
    }
}

/// `<text:s text:c="N"/>` が表す空白を `buf` に追記する。
/// `text:c` がない、または解釈できないときは 1 個とし、
/// [`MAX_SPACES_PER_ELEMENT`] を超える指定はその値に切り詰める。
fn push_spaces(buf: &mut String, e: &BytesStart) {
    let count = e
        .attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == "c")
        .and_then(|a| attr_str(&a.value).parse::<usize>().ok())
        .unwrap_or(1)
        .min(MAX_SPACES_PER_ELEMENT);
    buf.extend(std::iter::repeat_n(' ', count));
}

/// 列インデックス（1始まり）を A1 記法のカラムラベルに変換する
pub(super) fn col_to_label(col: usize) -> String {
    let mut n = col;
    let mut result = String::new();
    while n > 0 {
        n -= 1;
        result.push((b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    result.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `<text:s>` の属性部分を指定して、`push_spaces` が追記した文字列を返す
    fn spaces(attrs: &str) -> String {
        let xml = format!("<text:s{attrs}/>");
        let mut reader = quick_xml::Reader::from_str(&xml);
        let quick_xml::events::Event::Empty(e) = reader.read_event().unwrap() else {
            panic!("空要素のはず: {xml}");
        };
        let mut buf = String::from("a");
        push_spaces(&mut buf, &e);
        buf
    }

    #[test]
    fn push_spaces_follows_text_c_up_to_limit() {
        for (attrs, expected) in [
            ("", 1),
            (" text:c=\"0\"", 0),
            (" text:c=\"3\"", 3),
            (" text:c=\"100\"", 100),
            (" text:c=\"101\"", 100),
            (" text:c=\"abc\"", 1),
            (" text:c=\"-1\"", 1),
        ] {
            assert_eq!(
                spaces(attrs),
                format!("a{}", " ".repeat(expected)),
                "属性: {attrs:?}"
            );
        }
    }

    #[test]
    fn col_to_label_basic() {
        assert_eq!(col_to_label(1), "A");
        assert_eq!(col_to_label(26), "Z");
        assert_eq!(col_to_label(27), "AA");
        assert_eq!(col_to_label(28), "AB");
    }
}

/// `search_odf_file` 経由で、`content.xml`・`styles.xml` の打ち切りの扱いを固定する
/// （`ARCHITECTURE.md` DP-PARSER-16）。
#[cfg(test)]
mod truncation_tests {
    use super::*;
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};

    const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0""#;

    /// 形式ごとの、整形式の `content.xml` と、終了タグを落として切った版
    fn content(kind: &str, cut: bool) -> String {
        let (open, body, close) = match kind {
            "odt" => (
                "<office:body><office:text>",
                "<text:p>alphatext</text:p>",
                "</office:text></office:body>",
            ),
            "ods" => (
                "<office:body><office:spreadsheet><table:table table:name=\"S1\">",
                "<table:table-row><table:table-cell><text:p>alphatext</text:p></table:table-cell></table:table-row>",
                "</table:table></office:spreadsheet></office:body>",
            ),
            "odp" => (
                "<office:body><office:presentation><draw:page>",
                "<draw:text-box><text:p>alphatext</text:p></draw:text-box>",
                "</draw:page></office:presentation></office:body>",
            ),
            _ => unreachable!(),
        };
        let tail = if cut {
            ""
        } else {
            "</office:document-content>"
        };
        let close = if cut { "" } else { close };
        format!("<office:document-content {NS}>{open}{body}{close}{tail}")
    }

    /// マスターを 1 つ持つ、整形式の `styles.xml`
    fn styles(cut: bool) -> String {
        let tail = if cut {
            ""
        } else {
            "</office:master-styles></office:document-styles>"
        };
        format!(
            "<office:document-styles {NS}><office:master-styles><style:master-page><draw:text-box><text:p>MasterText</text:p></draw:text-box></style:master-page>{tail}"
        )
    }

    fn run(
        kind: &str,
        content_xml: &str,
        styles_xml: Option<&str>,
        criteria: &SearchCriteria,
    ) -> Result<(Vec<MatchResult>, Vec<String>), String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("t.{kind}"));
        let mut zip = ZipWriter::new(std::fs::File::create(&path).unwrap());
        let mut parts = vec![("content.xml", content_xml)];
        if let Some(s) = styles_xml {
            parts.push(("styles.xml", s));
        }
        for (name, body) in parts {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let pattern = Regex::new("alphatext|MasterText").unwrap();
        match kind {
            "odt" => odt::search_odt_file_with_warnings(&path, criteria, &pattern),
            "ods" => ods::search_ods_file_with_warnings(&path, criteria, &pattern),
            "odp" => odp::search_odp_file_with_warnings(&path, criteria, &pattern),
            _ => unreachable!(),
        }
    }

    fn strike() -> SearchCriteria {
        SearchCriteria {
            skip_strikethrough: true,
            ..Default::default()
        }
    }

    fn texts(results: &[MatchResult]) -> Vec<&str> {
        results.iter().map(|r| r.full_value.as_str()).collect()
    }

    #[test]
    fn well_formed_content_and_styles_have_no_warnings() {
        for kind in ["odt", "ods", "odp"] {
            for criteria in [SearchCriteria::default(), strike()] {
                let (results, warnings) =
                    run(kind, &content(kind, false), Some(&styles(false)), &criteria).unwrap();
                assert!(
                    texts(&results).contains(&"alphatext"),
                    "{kind}: {results:?}"
                );
                assert!(warnings.is_empty(), "{kind}: {warnings:?}");
            }
        }
    }

    #[test]
    fn truncated_content_xml_fails_the_whole_file() {
        for kind in ["odt", "ods", "odp"] {
            for criteria in [SearchCriteria::default(), strike()] {
                let err =
                    run(kind, &content(kind, true), Some(&styles(false)), &criteria).unwrap_err();
                assert!(
                    err.contains("content.xml") && err.contains("壊れています"),
                    "{kind}: {err}"
                );
            }
        }
    }

    #[test]
    fn truncated_styles_xml_fails_the_whole_file_only_when_skipping_strikethrough() {
        for kind in ["odt", "ods", "odp"] {
            let err = run(kind, &content(kind, false), Some(&styles(true)), &strike()).unwrap_err();
            assert!(
                err.contains("styles.xml") && err.contains("壊れています"),
                "{kind}: {err}"
            );
        }
    }

    #[test]
    fn truncated_styles_xml_is_not_parsed_by_odt_and_ods_without_skipping_strikethrough() {
        // odt・ods は、取り消し線を除外しないときは styles.xml を解析しない。
        // 壊れていても、検索で失うものは無いので、通知もしない（DP-XML-9 の残る限界）
        for kind in ["odt", "ods"] {
            let (results, warnings) = run(
                kind,
                &content(kind, false),
                Some(&styles(true)),
                &SearchCriteria::default(),
            )
            .unwrap();
            assert!(!results.is_empty(), "{kind}: 結果が空");
            assert!(warnings.is_empty(), "{kind}: {warnings:?}");
        }
    }

    #[test]
    fn truncated_odp_master_warns_and_keeps_the_file() {
        let (results, warnings) = run(
            "odp",
            &content("odp", false),
            Some(&styles(true)),
            &SearchCriteria::default(),
        )
        .unwrap();
        let got = texts(&results);
        assert!(
            got.contains(&"alphatext") && got.contains(&"MasterText"),
            "{got:?}"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("styles.xml") && warnings[0].contains("XML が途中で壊れています"),
            "{warnings:?}"
        );
    }
}

#[cfg(test)]
mod open_element_tests {
    use super::styles::StyleMap;
    use crate::criteria::SearchCriteria;
    use crate::result::MatchResult;
    use regex::Regex;

    const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0""#;

    fn values(results: Vec<MatchResult>) -> Vec<(String, String)> {
        results
            .into_iter()
            .map(|r| (r.full_value, r.location))
            .collect()
    }

    /// 閉じていない最後の段落と、それを囲む段落も、読めた文字の分まで検索する
    #[test]
    fn text_in_open_paragraphs_is_searched_on_truncation() {
        let criteria = SearchCriteria::default();
        let re = Regex::new("zz").unwrap();
        let common = StyleMap::default();
        let content = |inner: &str| format!("<office:document-content {NS}><office:body>{inner}");
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());

        let xml = content(
            "<office:text><text:p>zzouter<text:note><text:note-body><text:p>zz<text:span>note",
        );
        let t = super::odt::parse_odt_xml(&xml, &criteria, &re, &common).unwrap_err();
        assert_eq!(
            values(t.partial),
            [pair("zznote", "脚注 1"), pair("zzouter", "段落 1")]
        );

        let xml = content(
            r#"<office:spreadsheet><table:table table:name="S"><table:table-row><table:table-cell><text:p>zzcell"#,
        );
        let t = super::ods::parse_ods_xml(&xml, &criteria, &re, &common).unwrap_err();
        assert_eq!(values(t.partial), [pair("zzcell", "A1")]);

        let xml = content("<office:presentation><draw:page><draw:text-box><text:p>zzslide");
        let t = super::odp::parse_odp_xml(&xml, &criteria, &re, &common).unwrap_err();
        assert_eq!(values(t.partial), [pair("zzslide", "段落 1")]);

        let xml = format!(
            "<office:document-styles {NS}><office:master-styles><style:master-page><text:p>zzmaster"
        );
        let t = super::odp::parse_odp_masters(&xml, &criteria, &re).unwrap_err();
        assert_eq!(values(t.partial), [pair("zzmaster", "段落 1")]);
    }
}

/// 展開の合計の上限（S-23）を超えた `styles.xml` は読まず、`content.xml` はエラーにする。
#[cfg(test)]
mod total_limit_tests {
    use super::*;

    const CONTENT: &str = "<content>hit-body</content>";
    const STYLES: &str = "<styles>hit-master</styles>";

    /// `parse` は、渡された 2 つの文書をそのままヒットにする
    fn search(total_limit: usize) -> Result<(Vec<MatchResult>, Vec<String>), String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.odt");
        crate::hits::testing::write_zip(&path, &[("content.xml", CONTENT), ("styles.xml", STYLES)]);
        search_odf_file_with_total_limit(
            "ODT",
            &path,
            &SearchCriteria::default(),
            crate::hits::MAX_HIT_BYTES,
            total_limit as u64,
            |content, styles, _common, _failures, hits| {
                for text in [content, styles] {
                    if !text.is_empty() {
                        hits.push("s", "l", ItemType::Cell, text.to_string(), text);
                    }
                }
                Ok(())
            },
        )
    }

    #[test]
    fn styles_over_the_total_limit_are_warned_and_the_content_is_searched() {
        let (results, warnings) = search(CONTENT.len()).unwrap();
        let values: Vec<&str> = results.iter().map(|r| r.full_value.as_str()).collect();
        assert_eq!(values, [CONTENT]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("styles.xml を読むと、展開後の合計が"),
            "{warnings:?}"
        );
    }

    #[test]
    fn content_over_the_total_limit_fails_the_file() {
        let error = search(CONTENT.len() - 1).unwrap_err();
        assert!(
            error.starts_with("content.xml を読むと、展開後の合計が"),
            "{error}"
        );
    }
}
