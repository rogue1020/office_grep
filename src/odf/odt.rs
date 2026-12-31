use quick_xml::events::{BytesEnd, BytesStart};
use regex::Regex;
use std::path::Path;

use crate::criteria::SearchCriteria;
use crate::hits::{HitList, MAX_HIT_BYTES};
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{Truncated, XmlParseHandler, finish, run_xml_loop};
use crate::zip_util::shorten_name;

use super::context::{ParagraphState, StrikeStack};
use super::styles::{StyleMap, Styles};
use super::{attr_str, push_if_match};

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
    search_odt_with_limit(path, criteria, pattern, MAX_HIT_BYTES)
}

/// [`search_odt_file_with_warnings`] の本体。上限値はテストで小さい値を渡せるように引数で受ける。
fn search_odt_with_limit(
    path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    super::search_odf_file(
        "ODT",
        path,
        criteria,
        limit,
        |content, _styles_xml, common, _failures, hits| {
            collect_odt_hits(content, criteria, pattern, common, hits)
        },
    )
}

/// `<text:note-body>` の開始で退避する外側の状態
struct NoteFrame {
    outer: ParagraphState,
    hidden_para_suppressed: bool,
    note_is_footnote: bool,
    note_number: usize,
}

// 状態遷移:
// <table>         → table_depth++, 最外のとき table_count++, table_name/table_row をリセット
//   <table-row>   → table_row++, table_col=0
//   <table-cell>  → table_col++, cell_depth++
//   （セルの中の表の行とセルは数えない。中の文字は外側のセルのものとする）
//   （<section> <table> は、開始も終了も脚注とコメントの外でだけ数える）
// <text-box>      → textbox_depth++
// <annotation>    → annotation_depth++（コメント本文の段落を inner で処理）
// <note>          → next_note_is_footnote を note-class 属性で決定
// <note-body>     → footnote_num or endnote_num++, note_body_depth++
//                   外側の段落と脚注の状態を note_frames に退避（脚注の中の脚注にも対応）
// <p>/<h>         →
//   annotation_depth > 0 : inner で段落収集（コメント）
//   outer.depth == 0     : 最外段落の開始（本文/セル/テキストボックス/脚注/文末脚注を判定）
//   それ以外               : outer.push_depth()（ネスト段落）
// （どの要素の開始と終了も、先に styles と strike に渡す。取り消し線は strike が持つ）
// </p>/</h>       → inner.end() または outer.end() で push_if_match
// </note-body>    → note_body_depth--, note_frames から復元
// </table>        → table_depth--, 0 になったら table_name.clear()
struct OdtXmlHandler<'a> {
    criteria: &'a SearchCriteria,
    pattern: &'a Regex,
    styles: Styles<'a>,

    // コンテキスト depth カウンター
    annotation_depth: u32,
    note_body_depth: u32,
    /// 直前の `<text:note>` の種別。`<text:note-body>` で `note_is_footnote` に移す
    next_note_is_footnote: bool,
    /// いま読んでいる脚注の種別と番号
    note_is_footnote: bool,
    note_number: usize,
    textbox_depth: u32,
    cell_depth: u32,
    table_depth: u32,
    table_name: String,
    table_count: usize,
    table_row: usize,
    table_col: usize,

    // 段落状態: outer（通常）/ inner（annotation 内）
    outer: ParagraphState,
    note_frames: Vec<NoteFrame>,
    inner: ParagraphState,

    // カウンター
    body_para: usize,
    textbox_line: usize,
    annot_para: usize,
    footnote_num: usize,
    endnote_num: usize,

    // 取り消し線
    strike: StrikeStack,

    /// 開いているセクションごとの「自分か外側のどれかが非表示か」
    hidden_section_stack: Vec<bool>,
    hidden_para_suppressed: bool,
    hidden_text_skip_depth: u32,

    hits: &'a mut HitList,
}

impl<'a> OdtXmlHandler<'a> {
    fn new(
        criteria: &'a SearchCriteria,
        pattern: &'a Regex,
        common_styles: &'a StyleMap,
        hits: &'a mut HitList,
    ) -> Self {
        Self {
            criteria,
            pattern,
            styles: Styles::for_content(
                common_styles,
                criteria.skip_strikethrough,
                criteria.exclude_hidden,
            ),
            annotation_depth: 0,
            note_body_depth: 0,
            next_note_is_footnote: true,
            note_is_footnote: true,
            note_number: 0,
            textbox_depth: 0,
            cell_depth: 0,
            table_depth: 0,
            table_name: String::new(),
            table_count: 0,
            table_row: 0,
            table_col: 0,
            outer: ParagraphState::default(),
            note_frames: Vec::new(),
            inner: ParagraphState::default(),
            body_para: 0,
            textbox_line: 0,
            annot_para: 0,
            footnote_num: 0,
            endnote_num: 0,
            strike: StrikeStack::default(),
            hidden_section_stack: Vec::new(),
            hidden_para_suppressed: false,
            hidden_text_skip_depth: 0,
            hits,
        }
    }

    /// 現在、非表示セクション（`text:display="none"`）の内側にいるかどうかを判定する。
    /// `exclude_hidden=false` のときは常に false（セクションの非表示指定を無視する）。
    fn in_hidden_section(&self) -> bool {
        self.criteria.exclude_hidden && self.hidden_section_stack.last() == Some(&true)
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
        self.styles.on_start(e);
        self.strike
            .on_start(e, &self.styles, self.criteria.skip_strikethrough);
        match e.local_name().as_ref() {
            // --- 隠しセクション境界: text:display="none" を記録 ---
            "section" if self.annotation_depth == 0 && self.note_body_depth == 0 => {
                let display = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "display")
                    .map(|a| attr_str(&a.value));
                let outer_hidden = self.hidden_section_stack.last() == Some(&true);
                self.hidden_section_stack
                    .push(outer_hidden || display.as_deref() == Some("none"));
            }
            // --- テーブル境界 ---
            "table" if self.annotation_depth == 0 && self.note_body_depth == 0 => {
                if self.table_depth == 0 {
                    self.table_count += 1;
                    self.table_name = e
                        .attributes()
                        .flatten()
                        .find(|a| a.key.local_name().as_ref() == "name")
                        .map(|a| shorten_name(attr_str(&a.value)))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("表{}", self.table_count));
                    self.table_row = 0;
                }
                self.table_depth += 1;
            }
            "table-row" if self.table_depth > 0 && self.cell_depth == 0 => {
                self.table_row += 1;
                self.table_col = 0;
            }
            "table-cell" if self.table_depth > 0 => {
                if self.cell_depth == 0 {
                    self.table_col += 1;
                }
                self.cell_depth += 1;
            }
            // --- テキストボックス境界 ---
            "text-box" => self.textbox_depth += 1,
            // --- コメント（annotation）境界 ---
            "annotation" => self.annotation_depth += 1,
            // --- 脚注/文末脚注の種別判定 ---
            "note" => {
                // text:note-class="footnote"|"endnote" で種別を先読みして記憶
                self.next_note_is_footnote = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "note-class")
                    .map(|a| attr_str(&a.value) != "endnote")
                    .unwrap_or(true);
            }
            // --- 脚注/文末脚注の本文開始: 外側の状態を退避してネスト処理 ---
            "note-body" => {
                // 段落内インライン脚注: 外側段落コンテキストと、脚注の中の脚注に備えて
                // 外側の脚注の種別・番号も退避する
                self.note_frames.push(NoteFrame {
                    outer: std::mem::take(&mut self.outer),
                    hidden_para_suppressed: std::mem::take(&mut self.hidden_para_suppressed),
                    note_is_footnote: self.note_is_footnote,
                    note_number: self.note_number,
                });
                self.note_is_footnote = self.next_note_is_footnote;
                let counter = if self.note_is_footnote {
                    &mut self.footnote_num
                } else {
                    &mut self.endnote_num
                };
                *counter += 1;
                self.note_number = *counter;
                self.note_body_depth += 1;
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
            //     自己ネストは発生せず、Start/End のカウントは対称 ---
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
                            format!("脚注 {}", self.note_number),
                        )
                    } else if self.note_body_depth > 0 {
                        (
                            "文末脚注".to_string(),
                            ItemType::Paragraph,
                            format!("文末脚注 {}", self.note_number),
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
            // --- 空白・タブ・改行 ---
            "s" | "tab" | "line-break" => {
                if self.strike.struck()
                    || self.in_hidden_section()
                    || self.hidden_text_skip_depth > 0
                {
                    return;
                }
                let buf = if self.annotation_depth > 0 {
                    // 段落の外なら、次の段落の開始で消える
                    &mut self.inner.buf
                } else if self.outer.depth > 0 {
                    &mut self.outer.buf
                } else {
                    return;
                };
                super::push_whitespace(buf, e);
            }
            _ => {}
        }
    }

    fn on_empty(&mut self, e: &BytesStart<'_>) {
        if super::ignores_empty_element(e) {
            return;
        }
        self.on_start(e);
        self.on_end(&e.to_end());
    }

    fn on_text(&mut self, text: &str) {
        if self.strike.struck() || self.in_hidden_section() || self.hidden_text_skip_depth > 0 {
            // 取り消し線中／非表示セクション中／隠しテキストフィールド中はスキップ
        } else if self.annotation_depth > 0 {
            // コメントの中の段落の外（作成者・日付）は、外側の段落に混ぜない
            if self.inner.depth > 0 {
                self.inner.buf.push_str(text);
            }
        } else if self.outer.depth > 0 {
            self.outer.buf.push_str(text);
        }
    }

    fn on_end(&mut self, e: &BytesEnd<'_>) {
        self.styles.on_end(e);
        self.strike.on_end(e);
        match e.local_name().as_ref() {
            "section" if self.annotation_depth == 0 && self.note_body_depth == 0 => {
                self.hidden_section_stack.pop();
            }
            "table"
                if self.table_depth > 0
                    && self.annotation_depth == 0
                    && self.note_body_depth == 0 =>
            {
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
                if let Some(frame) = self.note_frames.pop() {
                    self.outer = frame.outer;
                    self.hidden_para_suppressed = frame.hidden_para_suppressed;
                    self.note_is_footnote = frame.note_is_footnote;
                    self.note_number = frame.note_number;
                }
            }
            "p" | "h" => {
                if self.annotation_depth > 0 && self.inner.depth > 0 {
                    if self.inner.end() {
                        push_if_match(
                            self.hits,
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
                            self.hits,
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
            "hidden-text" if self.hidden_text_skip_depth > 0 => self.hidden_text_skip_depth -= 1,
            _ => {}
        }
    }
}

/// content.xml を解析して、ヒットを `hits` に加える
pub(crate) fn collect_odt_hits(
    xml: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
    common_styles: &StyleMap,
    hits: &mut HitList,
) -> Result<(), Truncated<()>> {
    let mut handler = OdtXmlHandler::new(criteria, pattern, common_styles, hits);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, ())
}

/// [`collect_odt_hits`] の結果を `Vec` で受け取る（ユニットテスト用）
#[cfg(test)]
pub(crate) fn parse_odt_xml(
    xml: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
    common_styles: &StyleMap,
) -> Result<Vec<MatchResult>, Truncated<Vec<MatchResult>>> {
    let mut hits = HitList::new(Path::new(""), MAX_HIT_BYTES);
    let r = collect_odt_hits(xml, criteria, pattern, common_styles, &mut hits);
    crate::xml_util::map_partial(r, |()| hits.into_results(Vec::new()).0)
}

pub(crate) struct OdtParser;

impl crate::parser_registry::FileSearcher for OdtParser {
    fn extensions(&self) -> &[&'static str] {
        &["odt"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::Word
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
        let xml = r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text><text:p>head<text:s text:c="150"/>tail</text:p></office:text></office:body></office:document-content>"#;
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
        let styles = StyleMap::struck(&["S1"]);
        let results = parse_odt_xml(xml, &criteria, &pattern, &styles).unwrap();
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

    #[test]
    fn odt_hidden_state_is_restored_as_nested_sections_close() {
        let xml = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:text>
      <text:section text:name="Outer" text:display="none">
        <text:section text:name="Inner">
          <text:p>WordInShownInsideHidden</text:p>
        </text:section>
        <text:p>WordAfterInner</text:p>
      </text:section>
      <text:p>WordAfterOuter</text:p>
      <text:section text:name="Shown">
        <text:section text:name="Gone" text:display="none">
          <text:p>WordInHiddenInsideShown</text:p>
        </text:section>
        <text:p>WordAfterGone</text:p>
      </text:section>
    </office:text>
  </office:body>
</office:document-content>"#;
        let mut criteria = make_criteria();
        criteria.exclude_hidden = true;
        let pattern = build_pattern("Word", false, false, false).unwrap();
        let results = parse_odt_xml(xml, &criteria, &pattern, &Default::default()).unwrap();
        let found: Vec<&str> = results.iter().map(|r| r.full_value.as_str()).collect();
        assert_eq!(found, ["WordAfterOuter", "WordAfterGone"]);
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

    /// ヒットを (セクション名, 場所, 本文) で返す
    fn hits(body: &str, criteria: &SearchCriteria) -> Vec<(String, String, String)> {
        let xml = format!(
            r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text>{body}</office:text></office:body></office:document-content>"#
        );
        let pattern = build_pattern("KEY", false, false, false).unwrap();
        let strike = StyleMap::struck(&["Del"]);
        parse_odt_xml(&xml, criteria, &pattern, &strike)
            .unwrap()
            .into_iter()
            .map(|r| (r.sheet_or_section, r.location, r.full_value))
            .collect()
    }

    fn found(list: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
        list.iter()
            .map(|&(s, l, v)| (s.to_string(), l.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn odt_spaces_and_tabs_follow_the_text_around_them() {
        let skip = SearchCriteria {
            skip_strikethrough: true,
            exclude_hidden: true,
            ..make_criteria()
        };
        // 取り消し線・隠しテキストの中の空白とタブは出さない。
        // hidden-text は本来文字だけを持つが、子要素があっても漏らさない
        for body in [
            r#"<text:p>KEY<text:span text:style-name="Del">x<text:s/><text:tab/></text:span>z</text:p>"#,
            r#"<text:p>KEY<text:hidden-text text:is-hidden="true">x<text:s/><text:tab/></text:hidden-text>z</text:p>"#,
        ] {
            assert_eq!(
                hits(body, &skip),
                found(&[("本文", "段落 1", "KEYz")]),
                "{body}"
            );
        }

        // コメントの中の空白とタブはコメントに入り、本文には入らない
        let comment = r#"<text:p>KEY本<office:annotation><text:p>KEY注<text:s text:c="2"/><text:tab/>c</text:p></office:annotation>文</text:p>"#;
        assert_eq!(
            hits(comment, &make_criteria()),
            found(&[
                ("コメント", "段落 1", "KEY注  \tc"),
                ("本文", "段落 1", "KEY本文"),
            ])
        );
    }

    #[test]
    fn odt_line_breaks_separate_the_text_around_them() {
        let skip = SearchCriteria {
            skip_strikethrough: true,
            exclude_hidden: true,
            ..make_criteria()
        };
        let body = r#"<text:p>KEY上<text:line-break/>下<office:annotation><text:p>KEY注<text:line-break/>釈</text:p></office:annotation></text:p>"#;
        assert_eq!(
            hits(body, &make_criteria()),
            found(&[
                ("コメント", "段落 1", "KEY注\n釈"),
                ("本文", "段落 1", "KEY上\n下"),
            ])
        );
        // 取り消し線・隠しテキストの中の改行は出さない
        for body in [
            r#"<text:p>KEY<text:span text:style-name="Del">x<text:line-break/></text:span>z</text:p>"#,
            r#"<text:p>KEY<text:hidden-text text:is-hidden="true">x<text:line-break/></text:hidden-text>z</text:p>"#,
        ] {
            assert_eq!(
                hits(body, &skip),
                found(&[("本文", "段落 1", "KEYz")]),
                "{body}"
            );
        }
    }

    #[test]
    fn odt_long_table_names_are_shortened() {
        let long = format!("{}{}", "あ".repeat(500), "い".repeat(500));
        let label = format!("{}…{}", "あ".repeat(127), "い".repeat(127));
        let body = format!(
            r#"<table:table table:name="{long}"><table:table-row><table:table-cell><text:p>KEY</text:p></table:table-cell></table:table-row></table:table>"#
        );
        assert_eq!(
            hits(&body, &make_criteria()),
            found(&[(&label, "行1列1", "KEY")])
        );
    }

    #[test]
    fn odt_each_table_is_reported_under_its_own_name() {
        let table = |name: &str| {
            format!(
                r#"<table:table table:name="{name}"><table:table-row><table:table-cell><text:p>KEY{name}</text:p></table:table-cell></table:table-row></table:table>"#
            )
        };
        assert_eq!(
            hits(&format!("{}{}", table("T1"), table("T2")), &make_criteria()),
            found(&[("T1", "行1列1", "KEYT1"), ("T2", "行1列1", "KEYT2")])
        );
    }
}

/// 1 ファイルのヒットの合計の上限（`hits.rs`）で、結果が途中で止まること。
#[cfg(test)]
mod hit_limit_tests {
    use super::*;
    use crate::hits::testing::assert_cut_after;

    #[test]
    fn hits_over_the_limit_are_omitted_with_one_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.odt");
        crate::hits::testing::write_zip(
            &path,
            &[(
                "content.xml",
                r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"><office:body><office:text><text:p>hit-one</text:p><text:p>hit-two</text:p><text:p>hit-three</text:p></office:text></office:body></office:document-content>"#,
            )],
        );
        let pattern = regex::Regex::new("hit-").unwrap();
        assert_cut_after(2, |limit| {
            search_odt_with_limit(&path, &SearchCriteria::default(), &pattern, limit).unwrap()
        });
    }
}
