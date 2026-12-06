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
use crate::xml_util::{XmlParseHandler, run_xml_loop_with};
use crate::zip_util::PartFailures;
use regex::Regex;

pub(super) use crate::xml_util::attr_str;

/// ODF 3形式（odt / ods / odp）に共通するエントリ処理。
/// content.xml（必須）と styles.xml（任意）を読み、取り消し線スタイル名を集めてから
/// `parse` に渡す。`kind` は "ODT" 等のエラーメッセージ用ラベル。
/// 結果の `file_name` は searcher.rs がルートからの相対パスへ上書きする（DP-PARSER-4）。
pub(super) fn search_odf_file(
    kind: &str,
    path: &Path,
    criteria: &SearchCriteria,
    parse: impl FnOnce(&str, &str, &HashSet<String>) -> Vec<MatchResult>,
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

    let strike_styles = if criteria.skip_strikethrough {
        collect_strike_styles(&content_xml, &styles_xml)
    } else {
        HashSet::new()
    };

    let mut results = parse(&content_xml, &styles_xml, &strike_styles);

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

/// content.xml と styles.xml から取り消し線スタイル名セットを収集する
pub(super) fn collect_strike_styles(content_xml: &str, styles_xml: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    for xml in &[content_xml, styles_xml] {
        if xml.is_empty() {
            continue;
        }
        // 文書ごとにハンドラーを作り直す（`cur_name` を文書をまたいで持ち越さない）
        let mut handler = StrikeStylesHandler {
            cur_name: None,
            set: &mut set,
        };
        run_xml_loop_with(xml, &mut handler, true);
    }
    set
}

/// `collect_strike_styles` 用ハンドラー。開始タグと空要素は同じ処理にする。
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
    fn on_empty(&mut self, e: &BytesStart<'_>) {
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
        let styles = collect_strike_styles(xml, "");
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
        let content = "<office:document-content xmlns:style=\"s\" xmlns:text=\"t\">\n\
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
        let styles = "<office:document-styles xmlns:style=\"s\" xmlns:text=\"t\">\n\
              <style:style style:name=\"S1\">\n\
                <style:text-properties text:strike-through-style=\"solid\"/>\n\
              </style:style>\n\
            </office:document-styles>";
        assert_eq!(
            collect_strike_styles(content, styles),
            set(&["T1", "A & B", "S1"])
        );
        assert_eq!(
            collect_strike_styles(content, ""),
            set(&["T1", "A & B"]),
            "styles.xml が空でも content.xml の分は集める"
        );
    }

    #[test]
    fn strike_styles_quirks_empty_style_leaks_name_but_not_across_documents() {
        // 現状の固定: 空要素 `<style/>` は終了タグが来ないので cur_name が残り、
        // 後続の style 外の text-properties がその名前に帰属する。
        let leaky = "<r xmlns:style=\"s\" xmlns:text=\"t\">\
              <style:style style:name=\"Lone\"/>\
              <style:text-properties text:strike-through-style=\"solid\"/>\
            </r>";
        assert_eq!(collect_strike_styles(leaky, ""), set(&["Lone"]));

        // cur_name は文書をまたいで持ち越さない（content.xml の末尾の `Lone` が
        // styles.xml の style 外の text-properties に帰属しない）
        let content = "<r xmlns:style=\"s\"><style:style style:name=\"Lone\"/></r>";
        let styles = "<r xmlns:style=\"s\" xmlns:text=\"t\">\
              <style:text-properties text:strike-through-style=\"solid\"/>\
            </r>";
        assert_eq!(collect_strike_styles(content, styles), set(&[]));
    }
}
