// src/odf/mod.rs
pub(crate) mod context;
pub mod odp;
pub mod ods;
pub mod odt;

use quick_xml::XmlVersion;
use quick_xml::events::{BytesEnd, BytesStart};
use std::collections::HashSet;
use std::path::Path;
use zip::ZipArchive;

use crate::criteria::SearchCriteria;
use crate::matcher::{MATCH_CONTEXT_CHARS, highlight_match};
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{Truncated, XmlParseHandler, XmlTruncated, finish, run_xml_loop_with};
use crate::zip_util::{PartFailures, require};
use regex::Regex;

pub(super) use crate::xml_util::attr_str;

/// ODF 3形式（odt / ods / odp）に共通するエントリ処理。
/// content.xml（必須）と styles.xml（任意）を読み、取り消し線スタイル名を集めてから
/// `parse` に渡す。`kind` は "ODT" 等のエラーメッセージ用ラベル。
/// `parse` は `content.xml` の結果を返す（打ち切りならファイル全体の `Err`）。
/// `styles.xml` を読む形式（ODP のマスター）は、渡される `failures` に `absorb` する。
/// 結果の `file_name` は searcher.rs がルートからの相対パスへ上書きする（DP-PARSER-4）。
pub(super) fn search_odf_file(
    kind: &str,
    path: &Path,
    criteria: &SearchCriteria,
    parse: impl FnOnce(
        &str,
        &str,
        &HashSet<String>,
        &mut PartFailures,
    ) -> Result<Vec<MatchResult>, Truncated<Vec<MatchResult>>>,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{kind} オープンエラー: {e}"))?;
    let mut zf = ZipArchive::new(file).map_err(|e| format!("{kind} ZIP エラー: {e}"))?;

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
    let strike_styles = if criteria.skip_strikethrough {
        let mut set = require("content.xml", collect_strike_styles(&content_xml, ""))?;
        set.extend(require(
            "styles.xml",
            collect_strike_styles("", &styles_xml),
        )?);
        set
    } else {
        HashSet::new()
    };

    // content.xml は本体なので、打ち切りはファイル全体の Err にする
    let mut results = require(
        "content.xml",
        parse(&content_xml, &styles_xml, &strike_styles, &mut failures),
    )?;

    let abs_path = path.to_string_lossy().to_string();
    let basename = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    for r in &mut results {
        r.file_path = abs_path.clone();
        r.file_name = basename.clone();
    }
    Ok((results, failures.into_warnings()))
}

/// 要素の `style-name` 属性値を返す（属性がなければ空文字列）。
/// 取り消し線スタイル名の照合に 3 形式すべてが使う。
pub(super) fn style_name(e: &BytesStart) -> String {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == "style-name")
        .map(|a| attr_str(&a.value))
        .unwrap_or_default()
}

/// ODF パーサー共通の「マッチしたら結果に追加」ヘルパー。
/// `buf` を trim して空なら何もしない。マッチしない場合も何もしない。
/// `file_path`/`file_name` は searcher.rs 側で後から上書きするため空文字列で初期化する。
pub(super) fn push_if_match(
    results: &mut Vec<MatchResult>,
    buf: &str,
    pattern: &Regex,
    criteria: &SearchCriteria,
    section: impl Into<String>,
    item_type: ItemType,
    location: impl Into<String>,
) {
    let text = buf.trim().to_string();
    if text.is_empty() {
        return;
    }
    if let Some(highlighted) =
        highlight_match(&text, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
    {
        results.push(MatchResult {
            file_path: String::new(),
            file_name: String::new(),
            sheet_or_section: section.into(),
            location: location.into(),
            item_type,
            highlighted,
            full_value: text,
            matched_terms: Vec::new(),
        });
    }
}

/// ODF の本文ハンドラーが、開始 + 終了として扱わずに無視する空要素。
///
/// - 自己閉じの段落 `<text:p/>` `<text:h/>`: 数えると「段落 N」「行 N」「コメントの段落 N」の
///   番号が変わる
/// - `<text:span/>`: 中身が無いので無視しても結果は変わらない。`</text:span>` は
///   どのスパンの終了かを見ずに取り消し線の深さを減らすので、終了として扱うと、
///   取り消し線のスパンの中の空のスパンでそこから後ろの除外が解けてしまう
/// - `<text:hidden-text/>`: `span` と同じ理由（隠しテキストの除外が途中で解ける）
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

/// `<text:s text:c="N"/>` が表す空白を `buf` に追記する。
/// `text:c` がない、または解釈できないときは 1 個とし、
/// [`MAX_SPACES_PER_ELEMENT`] を超える指定はその値に切り詰める。
pub(super) fn push_spaces(buf: &mut String, e: &BytesStart) {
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

/// content.xml と styles.xml から取り消し線スタイル名セットを収集する。
///
/// 両方の文書を最後まで読み、打ち切りがあれば先に打ち切られた側の原因を返す
/// （`partial` は両方から集めた分）。
pub(super) fn collect_strike_styles(
    content_xml: &str,
    styles_xml: &str,
) -> Result<HashSet<String>, Truncated<HashSet<String>>> {
    let mut set = HashSet::new();
    let mut cause: Option<XmlTruncated> = None;
    for xml in &[content_xml, styles_xml] {
        if xml.is_empty() {
            continue;
        }
        // 文書ごとにハンドラーを作り直す（`cur_name` を文書をまたいで持ち越さない）
        let mut handler = StrikeStylesHandler {
            cur_name: None,
            set: &mut set,
        };
        if let Err(c) = run_xml_loop_with(xml, &mut handler, true) {
            cause.get_or_insert(c);
        }
    }
    finish(cause.map_or(Ok(()), Err), set)
}

/// `collect_strike_styles` 用ハンドラー。
struct StrikeStylesHandler<'a> {
    cur_name: Option<String>,
    set: &'a mut HashSet<String>,
}

impl StrikeStylesHandler<'_> {
    fn visit(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "style" => {
                self.cur_name = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "name")
                    .and_then(|a| a.normalized_value(XmlVersion::Implicit1_0).ok())
                    .map(|v| v.to_string());
            }
            "text-properties" => {
                if let Some(ref name) = self.cur_name {
                    let has_strike = e
                        .attributes()
                        .flatten()
                        .find(|a| a.key.local_name().as_ref() == "strike-through-style")
                        .and_then(|a| a.normalized_value(XmlVersion::Implicit1_0).ok())
                        .map(|v| v != "none")
                        .unwrap_or(false);
                    if has_strike {
                        self.set.insert(name.clone());
                    }
                }
            }
            _ => {}
        }
    }
}

impl XmlParseHandler for StrikeStylesHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.visit(e);
    }
    fn on_text(&mut self, _text: &str) {}
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        if e.local_name().as_ref() == "style" {
            self.cur_name = None;
        }
    }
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

    #[test]
    fn collect_strike_styles_detects_strike() {
        let xml = r#"<office:document-content xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
                                               xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
          <office:automatic-styles>
            <style:style style:name="T1" style:family="text">
              <style:text-properties text:strike-through-style="solid"/>
            </style:style>
            <style:style style:name="T2" style:family="text">
              <style:text-properties text:strike-through-style="none"/>
            </style:style>
          </office:automatic-styles>
        </office:document-content>"#;
        let styles = collect_strike_styles(xml, "").unwrap();
        assert!(styles.contains("T1"), "T1 は取り消し線スタイルのはず");
        assert!(
            !styles.contains("T2"),
            "T2（none）は取り消し線スタイルではないはず"
        );
    }
}

/// 手書きの XML ループから `run_xml_loop_with` への移行（振る舞い保存）の特性テスト。
/// 移行前の実装で緑にしてから、移行後も同じ出力であることを確かめる。
#[cfg(test)]
mod xml_loop_migration_characterization {
    use super::*;

    fn set(v: &[&str]) -> HashSet<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn strike_styles_reads_both_documents_and_skips_empty_one() {
        let content = "<office:document-content xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\">\n\
              <office:automatic-styles>\n\
                <style:style style:name=\"T1\" style:family=\"text\">\n\
                  <style:text-properties text:strike-through-style=\"solid\"/>\n\
                </style:style>\n\
                <style:style style:name=\"T2\">\n\
                  <style:text-properties text:strike-through-style=\"none\"/>\n\
                </style:style>\n\
                <style:style style:name=\"A &amp; B\">\n\
                  <style:text-properties text:strike-through-style=\"double\"></style:text-properties>\n\
                </style:style>\n\
                <style:style style:name=\"T3\">\n\
                  <style:text-properties fo:color=\"#000000\"/>\n\
                </style:style>\n\
                <style:text-properties text:strike-through-style=\"solid\"/>\n\
              </office:automatic-styles>\n\
            </office:document-content>";
        let styles = "<office:document-styles xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\">\n\
              <style:style style:name=\"S1\">\n\
                <style:text-properties text:strike-through-style=\"solid\"/>\n\
              </style:style>\n\
            </office:document-styles>";
        assert_eq!(
            collect_strike_styles(content, styles).unwrap(),
            set(&["T1", "A & B", "S1"])
        );
        assert_eq!(
            collect_strike_styles(content, "").unwrap(),
            set(&["T1", "A & B"]),
            "styles.xml が空でも content.xml の分は集める"
        );
    }

    #[test]
    fn strike_styles_ignores_text_properties_after_empty_style() {
        // 空要素 `<style/>` の名前が残ると、後ろの style 外の取り消し線がその名前のものになり、
        // 「取り消し線を除く」で通常の文字が検索から漏れる
        let after_empty = "<r xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\">\
              <style:style style:name=\"Lone\"/>\
              <style:text-properties text:strike-through-style=\"solid\"/>\
            </r>";
        assert_eq!(collect_strike_styles(after_empty, "").unwrap(), set(&[]));

        // cur_name は文書をまたいで持ち越さない（content.xml の末尾の `Lone` が
        // styles.xml の style 外の text-properties に帰属しない）
        let content = "<r xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\"><style:style style:name=\"Lone\"/></r>";
        let styles = "<r xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\">\
              <style:text-properties text:strike-through-style=\"solid\"/>\
            </r>";
        assert_eq!(collect_strike_styles(content, styles).unwrap(), set(&[]));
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
