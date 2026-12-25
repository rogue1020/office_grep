use quick_xml::events::{BytesEnd, BytesStart};
use regex::Regex;
use std::collections::HashSet;
use std::path::Path;

use crate::criteria::SearchCriteria;
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{Truncated, XmlParseHandler, finish, run_xml_loop};

use super::context::ParagraphState;
use super::{attr_str, push_if_match, style_name};

pub fn search_odt_file(
    path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<Vec<MatchResult>, String> {
    search_odt_file_with_warnings(path, criteria, pattern).map(|(results, _)| results)
}

/// [`search_odt_file`] と同じ検索に加え、読めなかったパートの警告を返す
/// （`ARCHITECTURE.md` DP-PARSER-16）。
pub fn search_odt_file_with_warnings(
    path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    super::search_odf_file(
        "ODT",
        path,
        criteria,
        |content, _styles, strike, _failures| parse_odt_xml(content, criteria, pattern, strike),
    )
}

// 状態遷移:
// <table>         → table_depth++, 最外のとき table_count++, table_name/table_row をリセット
//   <table-row>   → table_row++, table_col=0
//   <table-cell>  → table_col++, cell_depth++
// <text-box>      → textbox_depth++
// <annotation>    → annotation_depth++（コメント本文の段落を inner で処理）
// <note>          → note_is_footnote を note-class 属性で決定
// <note-body>     → footnote_num or endnote_num++, note_body_depth++
//                   outer が段落処理中なら saved_outer に退避（脚注インライン対応）
// <p>/<h>         →
//   annotation_depth > 0 : inner で段落収集（コメント）
//   outer.depth == 0     : 最外段落の開始（本文/セル/テキストボックス/脚注/文末脚注を判定）
//   それ以外               : outer.push_depth()（ネスト段落）
// <span>          → strike_styles に一致したとき strike_depth++
// </p>/</h>       → inner.end() または outer.end() で push_if_match
// </note-body>    → note_body_depth--, saved_outer を復元
// </table>        → table_depth--, 0 になったら table_name.clear()
struct OdtXmlHandler<'a> {
    criteria: &'a SearchCriteria,
    pattern: &'a Regex,
    strike_styles: &'a HashSet<String>,

    // コンテキスト depth カウンター
    annotation_depth: u32,
    note_body_depth: u32,
    note_is_footnote: bool,
    textbox_depth: u32,
    cell_depth: u32,
    table_depth: u32,
    table_name: String,
    table_count: usize,
    table_row: usize,
    table_col: usize,

    // 段落状態: outer（通常）/ inner（annotation 内）
    outer: ParagraphState,
    saved_outer: Option<ParagraphState>,
    inner: ParagraphState,

    // カウンター
    body_para: usize,
    textbox_line: usize,
    annot_para: usize,
    footnote_num: usize,
    endnote_num: usize,

    // 取り消し線
    strike_depth: u32,

    hidden_section_stack: Vec<bool>,
    hidden_para_suppressed: bool,
    hidden_text_skip_depth: u32,

    results: Vec<MatchResult>,
}

impl<'a> OdtXmlHandler<'a> {
    fn new(
        criteria: &'a SearchCriteria,
        pattern: &'a Regex,
        strike_styles: &'a HashSet<String>,
    ) -> Self {
        Self {
            criteria,
            pattern,
            strike_styles,
            annotation_depth: 0,
            note_body_depth: 0,
            note_is_footnote: true,
            textbox_depth: 0,
            cell_depth: 0,
            table_depth: 0,
            table_name: String::new(),
            table_count: 0,
            table_row: 0,
            table_col: 0,
            outer: ParagraphState::default(),
            saved_outer: None,
            inner: ParagraphState::default(),
            body_para: 0,
            textbox_line: 0,
            annot_para: 0,
            footnote_num: 0,
            endnote_num: 0,
            strike_depth: 0,
            hidden_section_stack: Vec::new(),
            hidden_para_suppressed: false,
            hidden_text_skip_depth: 0,
            results: Vec::new(),
        }
    }

    /// 現在、非表示セクション（`text:display="none"`）の内側にいるかどうかを判定する。
    /// `exclude_hidden=false` のときは常に false（セクションの非表示指定を無視する）。
    fn in_hidden_section(&self) -> bool {
        self.criteria.exclude_hidden && self.hidden_section_stack.iter().any(|&h| h)
    }

    /// `<text:hidden-paragraph>` フィールド（Start/Empty いずれも）を処理する。
    /// text:p に埋め込まれるインラインフィールドであり、そのフィールド自身が
    /// 段落を開始するわけではない。text:is-hidden="true" かつ exclude_hidden が
    /// 有効なとき、現在開いている外側段落に隠し段落フラグを立てる。
    /// 属性が存在しない場合は非表示と判断しない（安全側デフォルト）。
    fn handle_hidden_paragraph_field(&mut self, e: &BytesStart<'_>) {
        if self.outer.depth == 0 || !self.criteria.exclude_hidden {
            return;
        }
        if is_hidden_attr(e) {
            self.hidden_para_suppressed = true;
        }
    }
}

/// `text:is-hidden="true"` 属性を持つかどうかを判定する。
/// `text:hidden-paragraph` と `text:hidden-text` の両方が同じ属性・同じ意味
/// （ODF仕様 §19.815: アプリが保存時に条件式を評価した結果のキャッシュ値）を持つため共通化。
/// 属性が存在しない場合は非表示と判断しない（安全側デフォルト）。
fn is_hidden_attr(e: &BytesStart<'_>) -> bool {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == "is-hidden")
        .map(|a| attr_str(&a.value) == "true")
        .unwrap_or(false)
}

impl XmlParseHandler for OdtXmlHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            // --- 隠しセクション境界: text:display="none" を記録 ---
            "section" if self.annotation_depth == 0 && self.note_body_depth == 0 => {
                let display = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "display")
                    .map(|a| attr_str(&a.value));
                self.hidden_section_stack
                    .push(display.as_deref() == Some("none"));
            }
            // --- テーブル境界 ---
            "table" if self.annotation_depth == 0 && self.note_body_depth == 0 => {
                if self.table_depth == 0 {
                    self.table_count += 1;
                    self.table_name = e
                        .attributes()
                        .flatten()
                        .find(|a| a.key.local_name().as_ref() == "name")
                        .map(|a| attr_str(&a.value))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("表{}", self.table_count));
                    self.table_row = 0;
                }
                self.table_depth += 1;
            }
            "table-row" if self.table_depth > 0 => {
                self.table_row += 1;
                self.table_col = 0;
            }
            "table-cell" if self.table_depth > 0 => {
                self.table_col += 1;
                self.cell_depth += 1;
            }
            // --- テキストボックス境界 ---
            "text-box" => self.textbox_depth += 1,
            // --- コメント（annotation）境界 ---
            "annotation" => self.annotation_depth += 1,
            // --- 脚注/文末脚注の種別判定 ---
            "note" => {
                // text:note-class="footnote"|"endnote" で種別を先読みして記憶
                self.note_is_footnote = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "note-class")
                    .map(|a| attr_str(&a.value) != "endnote")
                    .unwrap_or(true);
            }
            // --- 脚注/文末脚注の本文開始: outer を退避してネスト処理 ---
            "note-body" => {
                if self.note_is_footnote {
                    self.footnote_num += 1;
                } else {
                    self.endnote_num += 1;
                }
                self.note_body_depth += 1;
                // 段落内インライン脚注: 外側段落コンテキストを退避
                // ODF仕様上、脚注内に脚注はネストしない（単一スロット退避で十分）
                debug_assert!(
                    self.saved_outer.is_none(),
                    "saved_outer の二重退避: 仕様逸脱XML"
                );
                if self.outer.depth > 0 {
                    self.saved_outer = Some(std::mem::take(&mut self.outer));
                }
            }
            // --- 隠し段落フィールド: text:p に埋め込まれるインラインフィールド。
            //     is-hidden="true" のとき、それを含む外側段落全体を隠す対象とする
            //     （ODF仕様上、段落の外に単独で出現するケースは考慮不要） ---
            "hidden-paragraph" => self.handle_hidden_paragraph_field(e),
            // --- 隠しテキストフィールド: text:span 同様、開始/終了タグで囲まれた
            //     文字データ内容を持つインライン要素（ODF仕様 §7.7.4）。
            //     is-hidden="true" の間だけ内部テキストの取り込みを止める
            //     （段落全体ではなくインラインの一部だけを隠す点が hidden-paragraph と異なる）。
            //     ODF仕様上 <text:hidden-text> は子要素を持てない（文字データ内容のみ）ため
            //     自己ネストは発生せず、Start/End のカウントは strike_depth と同様に対称 ---
            "hidden-text" if self.criteria.exclude_hidden => {
                if is_hidden_attr(e) {
                    self.hidden_text_skip_depth += 1;
                }
            }
            // --- 段落開始: コンテキストに応じて inner/outer を決定 ---
            "p" | "h" => {
                if self.annotation_depth > 0 {
                    if self.inner.depth == 0 {
                        self.annot_para += 1;
                        self.inner.begin(
                            "コメント".to_string(),
                            ItemType::Comment,
                            format!("段落 {}", self.annot_para),
                        );
                    } else {
                        self.inner.push_depth();
                    }
                } else if self.outer.depth == 0 {
                    // 最外段落: コンテキスト確定
                    let (section, itype, loc) = if self.note_body_depth > 0 && self.note_is_footnote
                    {
                        (
                            "脚注".to_string(),
                            ItemType::Paragraph,
                            format!("脚注 {}", self.footnote_num),
                        )
                    } else if self.note_body_depth > 0 {
                        (
                            "文末脚注".to_string(),
                            ItemType::Paragraph,
                            format!("文末脚注 {}", self.endnote_num),
                        )
                    } else if self.textbox_depth > 0 {
                        self.textbox_line += 1;
                        (
                            "テキストボックス".to_string(),
                            ItemType::TextLine,
                            format!("行 {}", self.textbox_line),
                        )
                    } else if self.cell_depth > 0 {
                        (
                            self.table_name.clone(),
                            ItemType::Cell,
                            format!("行{}列{}", self.table_row, self.table_col),
                        )
                    } else {
                        self.body_para += 1;
                        (
                            "本文".to_string(),
                            ItemType::Paragraph,
                            format!("段落 {}", self.body_para),
                        )
                    };
                    self.outer.begin(section, itype, loc);
                } else {
                    self.outer.push_depth();
                }
            }
            // --- 取り消し線スパン検出 ---
            "span"
                if self.criteria.skip_strikethrough
                    && self.strike_styles.contains(&style_name(e)) =>
            {
                self.strike_depth += 1;
            }
            _ => {}
        }
    }

    fn on_empty(&mut self, e: &BytesStart<'_>) {
        if e.local_name().as_ref() == "hidden-paragraph" {
            self.handle_hidden_paragraph_field(e);
            return;
        }
        if self.strike_depth > 0 || self.in_hidden_section() || self.hidden_text_skip_depth > 0 {
            return;
        }
        let buf = if self.annotation_depth > 0 && self.inner.depth > 0 {
            &mut self.inner.buf
        } else if self.outer.depth > 0 {
            &mut self.outer.buf
        } else {
            return;
        };
        match e.local_name().as_ref() {
            "s" => {
                super::push_spaces(buf, e);
            }
            "tab" => buf.push('\t'),
            _ => {}
        }
    }

    fn on_text(&mut self, text: &str) {
        if self.strike_depth > 0 || self.in_hidden_section() || self.hidden_text_skip_depth > 0 {
            // 取り消し線中／非表示セクション中／隠しテキストフィールド中はスキップ
        } else if self.annotation_depth > 0 && self.inner.depth > 0 {
            self.inner.buf.push_str(text);
        } else if self.outer.depth > 0 {
            self.outer.buf.push_str(text);
        }
    }

    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "section" if !self.hidden_section_stack.is_empty() => {
                self.hidden_section_stack.pop();
            }
            "table" if self.table_depth > 0 => {
                self.table_depth -= 1;
                if self.table_depth == 0 {
                    self.table_name.clear();
                }
            }
            "table-cell" if self.cell_depth > 0 => self.cell_depth -= 1,
            "text-box" if self.textbox_depth > 0 => self.textbox_depth -= 1,
            "annotation" if self.annotation_depth > 0 => self.annotation_depth -= 1,
            "note-body" if self.note_body_depth > 0 => {
                self.note_body_depth -= 1;
                if let Some(saved) = self.saved_outer.take() {
                    self.outer = saved;
                }
            }
            "p" | "h" => {
                if self.annotation_depth > 0 && self.inner.depth > 0 {
                    if self.inner.end() {
                        push_if_match(
                            &mut self.results,
                            &self.inner.buf,
                            self.pattern,
                            self.criteria,
                            self.inner.section.clone(),
                            self.inner.itype.clone(),
                            self.inner.loc.clone(),
                        );
                    }
                } else if self.outer.depth > 0 && self.outer.end() {
                    if !self.hidden_para_suppressed {
                        push_if_match(
                            &mut self.results,
                            &self.outer.buf,
                            self.pattern,
                            self.criteria,
                            self.outer.section.clone(),
                            self.outer.itype.clone(),
                            self.outer.loc.clone(),
                        );
                    }
                    self.hidden_para_suppressed = false;
                }
            }
            "span" if self.strike_depth > 0 => self.strike_depth -= 1,
            "hidden-text" if self.hidden_text_skip_depth > 0 => self.hidden_text_skip_depth -= 1,
            _ => {}
        }
    }
}

/// content.xml を解析して MatchResult のリストを返す（ユニットテスト用に公開）
pub(crate) fn parse_odt_xml(
    xml: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
    strike_styles: &HashSet<String>,
) -> Result<Vec<MatchResult>, Truncated<Vec<MatchResult>>> {
    let mut handler = OdtXmlHandler::new(criteria, pattern, strike_styles);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

pub(crate) struct OdtParser;

impl crate::parser_registry::FileSearcher for OdtParser {
    fn extensions(&self) -> &[&'static str] {
        &["odt"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::Word
    }
    fn search(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<Vec<crate::result::MatchResult>, String> {
        search_odt_file(path, criteria, pattern)
    }
    fn search_with_warnings(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<(Vec<crate::result::MatchResult>, Vec<String>), String> {
        search_odt_file_with_warnings(path, criteria, pattern)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::criteria::SearchCriteria;
    use crate::matcher::build_pattern;
    use crate::result::ItemType;

    fn make_criteria() -> SearchCriteria {
        SearchCriteria {
            ..Default::default()
        }
    }

    const SAMPLE_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
  xmlns:dc="http://purl.org/dc/elements/1.1/">
  <office:body>
    <office:text>
      <text:p>Hello World</text:p>
      <table:table table:name="Sheet1">
        <table:table-row>
          <table:table-cell><text:p>CellA1</text:p></table:table-cell>
          <table:table-cell><text:p>CellB1</text:p></table:table-cell>
        </table:table-row>
      </table:table>
      <draw:text-box>
        <text:p>TextBoxContent</text:p>
      </draw:text-box>
      <text:p>Para with <office:annotation><text:p>CommentText</text:p></office:annotation> end</text:p>
    </office:text>
  </office:body>
</office:document-content>"#;

    #[test]
    fn odt_text_s_count_is_capped() {
        let xml = r#"<office:document-content xmlns:office="o" xmlns:text="t"><office:body><office:text><text:p>head<text:s text:c="150"/>tail</text:p></office:text></office:body></office:document-content>"#;
        let pattern = build_pattern("head", false, false, false).unwrap();
        let results = parse_odt_xml(xml, &make_criteria(), &pattern, &Default::default()).unwrap();
        assert_eq!(results.len(), 1, "{results:?}");
        assert_eq!(
            results[0].full_value,
            format!("head{}tail", " ".repeat(100))
        );
    }

    #[test]
    fn odt_body_paragraph_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("Hello", false, false, false).unwrap();
        let results = parse_odt_xml(SAMPLE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results
                .iter()
                .any(|r| r.sheet_or_section == "本文" && r.full_value.contains("Hello")),
            "本文段落がヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn odt_table_cell_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("CellA1", false, false, false).unwrap();
        let results = parse_odt_xml(SAMPLE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results
                .iter()
                .any(|r| r.sheet_or_section == "Sheet1" && r.item_type == ItemType::Cell),
            "テーブルセルがヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn odt_textbox_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("TextBox", false, false, false).unwrap();
        let results = parse_odt_xml(SAMPLE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results
                .iter()
                .any(|r| r.sheet_or_section == "テキストボックス"),
            "テキストボックスがヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn odt_annotation_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("Comment", false, false, false).unwrap();
        let results = parse_odt_xml(SAMPLE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.iter().any(|r| r.sheet_or_section == "コメント"),
            "コメントがヒットするはず: {:?}",
            results
        );
    }

    const FOOTNOTE_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:text>
      <text:p>Main<text:note text:id="ftn1" text:note-class="footnote">
        <text:note-citation>1</text:note-citation>
        <text:note-body><text:p>FootnoteText</text:p></text:note-body>
      </text:note></text:p>
      <text:p>Also<text:note text:id="etn1" text:note-class="endnote">
        <text:note-citation>i</text:note-citation>
        <text:note-body><text:p>EndnoteText</text:p></text:note-body>
      </text:note></text:p>
    </office:text>
  </office:body>
</office:document-content>"#;

    #[test]
    fn odt_footnote_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("Footnote", false, false, false).unwrap();
        let results =
            parse_odt_xml(FOOTNOTE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.iter().any(|r| r.sheet_or_section == "脚注"),
            "脚注がヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn odt_endnote_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("Endnote", false, false, false).unwrap();
        let results =
            parse_odt_xml(FOOTNOTE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results
                .iter()
                .any(|r| r.sheet_or_section == "文末脚注" && r.location == "文末脚注 1"),
            "文末脚注がヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn odt_strikethrough_skipped() {
        let xml = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:text>
      <text:p>Normal <text:span text:style-name="S1">STRIKE</text:span> end</text:p>
    </office:text>
  </office:body>
</office:document-content>"#;
        let mut criteria = make_criteria();
        criteria.skip_strikethrough = true;
        let pattern = build_pattern("STRIKE", false, false, false).unwrap();
        let mut strike_styles = std::collections::HashSet::new();
        strike_styles.insert("S1".to_string());
        let results = parse_odt_xml(xml, &criteria, &pattern, &strike_styles).unwrap();
        assert!(results.is_empty(), "取り消し線テキストはヒットしないはず");
    }

    // ─── 隠しセクション（text:section display=none）────────

    const HIDDEN_SECTION_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:text>
      <text:p>VisibleBefore</text:p>
      <text:section text:name="Sec1" text:display="none">
        <text:p>HiddenSectionText</text:p>
      </text:section>
      <text:p>VisibleAfter</text:p>
    </office:text>
  </office:body>
</office:document-content>"#;

    #[test]
    fn odt_hidden_section_excluded_when_exclude_hidden_true() {
        let mut criteria = make_criteria();
        criteria.exclude_hidden = true;
        let pattern = build_pattern("HiddenSectionText", false, false, false).unwrap();
        let results =
            parse_odt_xml(HIDDEN_SECTION_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.is_empty(),
            "非表示セクション内のテキストは除外される: {:?}",
            results
        );
    }

    #[test]
    fn odt_hidden_section_included_when_exclude_hidden_false() {
        let criteria = make_criteria();
        let pattern = build_pattern("HiddenSectionText", false, false, false).unwrap();
        let results =
            parse_odt_xml(HIDDEN_SECTION_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert_eq!(
            results.len(),
            1,
            "exclude_hidden=false なら非表示セクションもヒットする"
        );
    }

    #[test]
    fn odt_visible_text_not_affected_by_hidden_section() {
        let mut criteria = make_criteria();
        criteria.exclude_hidden = true;
        let pattern = build_pattern("VisibleBefore", false, false, false).unwrap();
        let results =
            parse_odt_xml(HIDDEN_SECTION_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert_eq!(
            results.len(),
            1,
            "非表示セクション外のテキストは影響を受けない"
        );
    }

    // ─── 隠し段落（text:hidden-paragraph / text:is-hidden）──

    // text:hidden-paragraph は段落レベルの要素ではなく、text:p に埋め込まれる
    // インラインフィールド（ODF仕様）。フィールドが is-hidden=true のとき
    // それを含む text:p 全体が隠される。
    const HIDDEN_PARAGRAPH_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:text>
      <text:p><text:hidden-paragraph text:condition="userVar() eq 1" text:is-hidden="true"/>HiddenParaText</text:p>
      <text:p><text:hidden-paragraph text:condition="userVar() eq 0" text:is-hidden="false"/>ShownParaText</text:p>
    </office:text>
  </office:body>
</office:document-content>"#;

    #[test]
    fn odt_hidden_paragraph_excluded_when_is_hidden_true() {
        let mut criteria = make_criteria();
        criteria.exclude_hidden = true;
        let pattern = build_pattern("HiddenParaText", false, false, false).unwrap();
        let results = parse_odt_xml(
            HIDDEN_PARAGRAPH_XML,
            &criteria,
            &pattern,
            &Default::default(),
        )
        .unwrap();
        assert!(
            results.is_empty(),
            "text:is-hidden=\"true\" の隠し段落は除外される: {:?}",
            results
        );
    }

    #[test]
    fn odt_hidden_paragraph_is_hidden_false_not_excluded() {
        let mut criteria = make_criteria();
        criteria.exclude_hidden = true;
        let pattern = build_pattern("ShownParaText", false, false, false).unwrap();
        let results = parse_odt_xml(
            HIDDEN_PARAGRAPH_XML,
            &criteria,
            &pattern,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(results.len(), 1, "text:is-hidden=\"false\" は除外されない");
    }

    #[test]
    fn odt_hidden_paragraph_kept_when_exclude_hidden_false() {
        let criteria = make_criteria();
        let pattern = build_pattern("HiddenParaText", false, false, false).unwrap();
        let results = parse_odt_xml(
            HIDDEN_PARAGRAPH_XML,
            &criteria,
            &pattern,
            &Default::default(),
        )
        .unwrap();
        assert_eq!(
            results.len(),
            1,
            "exclude_hidden=false なら is-hidden=true でもヒットする"
        );
    }

    // ─── 隠しテキストフィールド（text:hidden-text / text:is-hidden）──
    //
    // text:hidden-text は text:hidden-paragraph と異なり、開始/終了タグで囲まれた
    // 文字データを内容として持つ（ODF仕様 §7.7.4: "has character data content"）。
    // 段落全体ではなく、インラインの一部だけを隠す点が hidden-paragraph との違い。

    const HIDDEN_TEXT_XML: &str = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:text>
      <text:p>Before <text:hidden-text text:condition="userVar() eq 1" text:is-hidden="true">SecretText</text:hidden-text> After</text:p>
      <text:p>Visible <text:hidden-text text:condition="userVar() eq 0" text:is-hidden="false">ShownFieldText</text:hidden-text> Text</text:p>
    </office:text>
  </office:body>
</office:document-content>"#;

    #[test]
    fn odt_hidden_text_excluded_when_is_hidden_true() {
        let mut criteria = make_criteria();
        criteria.exclude_hidden = true;
        let pattern = build_pattern("SecretText", false, false, false).unwrap();
        let results =
            parse_odt_xml(HIDDEN_TEXT_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.is_empty(),
            "text:is-hidden=\"true\" の隠しテキストは除外される: {:?}",
            results
        );
    }

    #[test]
    fn odt_hidden_text_is_hidden_false_not_excluded() {
        let mut criteria = make_criteria();
        criteria.exclude_hidden = true;
        let pattern = build_pattern("ShownFieldText", false, false, false).unwrap();
        let results =
            parse_odt_xml(HIDDEN_TEXT_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert_eq!(results.len(), 1, "text:is-hidden=\"false\" は除外されない");
    }

    #[test]
    fn odt_hidden_text_kept_when_exclude_hidden_false() {
        let criteria = make_criteria();
        let pattern = build_pattern("SecretText", false, false, false).unwrap();
        let results =
            parse_odt_xml(HIDDEN_TEXT_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert_eq!(
            results.len(),
            1,
            "exclude_hidden=false なら is-hidden=true でもヒットする"
        );
    }

    /// hidden-paragraph との違い: 段落全体ではなく、隠しテキスト部分だけが除外され、
    /// 前後の通常テキストは残ること。
    #[test]
    fn odt_hidden_text_only_suppresses_inline_content_not_whole_paragraph() {
        let mut criteria = make_criteria();
        criteria.exclude_hidden = true;
        let pattern = build_pattern("Before", false, false, false).unwrap();
        let results =
            parse_odt_xml(HIDDEN_TEXT_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert_eq!(
            results.len(),
            1,
            "隠しテキストの前後にある通常テキストはヒットするはず: {:?}",
            results
        );
        assert!(
            !results[0].full_value.contains("SecretText"),
            "段落自体は残るが、隠しテキスト部分の内容は含まれないこと: {:?}",
            results[0].full_value
        );
        assert!(
            results[0].full_value.contains("After"),
            "隠しテキストの後ろの通常テキストも残ること: {:?}",
            results[0].full_value
        );
    }

    #[test]
    fn odt_hidden_text_missing_is_hidden_attribute_defaults_to_shown() {
        let mut criteria = make_criteria();
        criteria.exclude_hidden = true;
        let xml = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:text>
      <text:p>Prefix <text:hidden-text text:condition="userVar() eq 1">NoAttrText</text:hidden-text> Suffix</text:p>
    </office:text>
  </office:body>
</office:document-content>"#;
        let pattern = build_pattern("NoAttrText", false, false, false).unwrap();
        let results = parse_odt_xml(xml, &criteria, &pattern, &Default::default()).unwrap();
        assert_eq!(
            results.len(),
            1,
            "text:is-hidden 属性が無い場合は非表示と判断せず、安全側デフォルトでヒットする: {:?}",
            results
        );
    }

    #[test]
    fn odt_entity_ref_kept_in_body_text() {
        // XML 実体参照（&amp;）が本文テキストから欠落しないこと。
        // 欠落すると "R&D" の検索が静かにヒットしなくなる。
        let xml = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body><office:text>
    <text:p>R&amp;D Division</text:p>
  </office:text></office:body>
</office:document-content>"#;
        let criteria = make_criteria();
        let pattern = build_pattern("R&D", false, false, false).unwrap();
        let results = parse_odt_xml(xml, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.iter().any(|r| r.full_value.contains("R&D")),
            "実体参照 &amp; が復元され R&D がヒットするはず: {:?}",
            results
        );
    }
}
