use quick_xml::events::{BytesEnd, BytesStart};
use regex::Regex;
use std::collections::HashSet;
use std::path::Path;

use crate::criteria::SearchCriteria;
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{Truncated, XmlParseHandler, finish, map_partial, run_xml_loop};

use super::{attr_str, push_if_match, style_name};

pub fn search_odp_file(
    path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<Vec<MatchResult>, String> {
    search_odp_file_with_warnings(path, criteria, pattern).map(|(results, _)| results)
}

/// [`search_odp_file`] と同じ検索に加え、読めなかったパートの警告を返す
/// （`ARCHITECTURE.md` DP-PARSER-16）。
pub fn search_odp_file_with_warnings(
    path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    super::search_odf_file(
        "ODP",
        path,
        criteria,
        |content, styles, strike, failures| {
            let content_results = parse_odp_xml(content, criteria, pattern, strike);
            // マスタースライド（styles.xml の office:master-styles > style:master-page）。
            // 打ち切りは警告にして、読めた分で続ける
            let masters = if styles.is_empty() {
                Vec::new()
            } else {
                failures.absorb(
                    "styles.xml",
                    parse_odp_masters(styles, criteria, pattern, strike),
                )
            };
            map_partial(content_results, |mut results| {
                results.extend(masters);
                results
            })
        },
    )
}

// 状態遷移:
// <draw:page>     → 外側のページの状態を退避し、slide_count++。visibility="hidden" かつ
//                   exclude_hidden=true のページは visible=false
// <presentation:notes>（visible）
//                 → in_notes++
// <office:annotation>（visible）
//                 → annotation_depth++
// <text:p>/<text:h>（visible）:
//   annotation_depth > 0:
//     inner_p_depth==0 → annot_para++, inner_buf.clear()
//     以降             → inner_p_depth++
//   outer_p_depth==0 → body_para++, outer_section/itype/loc を設定, outer_p_depth++
//   それ以外         → outer_p_depth++（ネスト段落）
// <text:span>（skip_strikethrough）
//                 → strike_styles に一致したとき strike_depth++
// text            → annotation 内は inner_buf、通常は outer_buf に蓄積
// </draw:page>    → 外側のページの状態を戻す
// </text:p>/</text:h>:
//   annotation_depth > 0 → inner_p_depth--; 0 になったとき push_if_match（Comment）
//   outer_p_depth > 0    → outer_p_depth--; 0 になったとき push_if_match
// </text:span>    → strike_depth--
struct OdpXmlHandler<'a> {
    criteria: &'a SearchCriteria,
    pattern: &'a Regex,
    strike_styles: &'a HashSet<String>,

    slide_count: usize,
    annot_para: usize,

    /// いま読んでいるページの状態。ページの外では既定値（`visible == false`）
    page: PageState,
    /// 入れ子のページに入る前の状態
    outer_pages: Vec<PageState>,

    results: Vec<MatchResult>,
}

/// `<draw:page>` ごとの状態
struct PageState {
    /// このページの内容を検索するか
    visible: bool,
    number: usize,
    in_notes: u32,
    annotation_depth: u32,

    outer_p_depth: u32,
    outer_buf: String,
    outer_section: String,
    outer_itype: ItemType,
    outer_loc: String,

    inner_p_depth: u32,
    inner_buf: String,

    body_para: usize,
    strike_depth: u32,
}

impl Default for PageState {
    fn default() -> Self {
        Self {
            visible: false,
            number: 0,
            in_notes: 0,
            annotation_depth: 0,
            outer_p_depth: 0,
            outer_buf: String::new(),
            outer_section: String::new(),
            outer_itype: ItemType::Paragraph,
            outer_loc: String::new(),
            inner_p_depth: 0,
            inner_buf: String::new(),
            body_para: 0,
            strike_depth: 0,
        }
    }
}

impl<'a> OdpXmlHandler<'a> {
    fn new(
        criteria: &'a SearchCriteria,
        pattern: &'a Regex,
        strike_styles: &'a HashSet<String>,
    ) -> Self {
        Self {
            criteria,
            pattern,
            strike_styles,
            slide_count: 0,
            annot_para: 0,
            page: PageState::default(),
            outer_pages: Vec::new(),
            results: Vec::new(),
        }
    }
}

impl XmlParseHandler for OdpXmlHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        let page = &mut self.page;
        match e.local_name().as_ref() {
            // --- スライド境界: 非表示スライドのスキップ判定 ---
            "page" => {
                self.slide_count += 1;

                // presentation:visibility="hidden" 属性をチェック
                let visibility = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "visibility")
                    .map(|a| attr_str(&a.value))
                    .unwrap_or_default();
                let is_hidden = visibility == "hidden";

                // 表示するかは、外側のページではなくこのページ自身の属性で決める
                let next = PageState {
                    visible: !(is_hidden && self.criteria.exclude_hidden),
                    number: self.slide_count,
                    ..Default::default()
                };
                self.outer_pages.push(std::mem::replace(page, next));
            }
            // --- ノート/コメント境界 ---
            "notes" if page.visible => page.in_notes += 1,
            "annotation" if page.visible => page.annotation_depth += 1,
            // --- 段落開始: コンテキストに応じてセクション/itype/loc を決定 ---
            "p" | "h" if page.visible => {
                if page.annotation_depth > 0 {
                    if page.inner_p_depth == 0 {
                        self.annot_para += 1;
                        page.inner_buf.clear();
                    }
                    page.inner_p_depth += 1;
                } else if page.outer_p_depth == 0 {
                    page.body_para += 1;
                    if page.in_notes > 0 {
                        page.outer_section = format!("スライド{}ノート", page.number);
                    } else {
                        page.outer_section = format!("スライド{}", page.number);
                    }
                    page.outer_itype = ItemType::Paragraph;
                    page.outer_loc = format!("段落 {}", page.body_para);
                    page.outer_buf.clear();
                    page.outer_p_depth += 1;
                } else {
                    page.outer_p_depth += 1;
                }
            }
            // --- 取り消し線スパン検出 ---
            "span"
                if page.visible
                    && self.criteria.skip_strikethrough
                    && self.strike_styles.contains(&style_name(e)) =>
            {
                page.strike_depth += 1;
            }
            "s" | "tab" if page.strike_depth == 0 => {
                let buf = if page.annotation_depth > 0 {
                    // 段落の外なら、次の段落の開始で消える
                    &mut page.inner_buf
                } else if page.outer_p_depth > 0 {
                    &mut page.outer_buf
                } else {
                    return;
                };
                if e.local_name().as_ref() == "s" {
                    super::push_spaces(buf, e);
                } else {
                    buf.push('\t');
                }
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
        let page = &mut self.page;
        if !page.visible || page.strike_depth > 0 {
        } else if page.annotation_depth > 0 {
            // コメントの中の段落の外（作成者・日付）は、外側の段落に混ぜない
            if page.inner_p_depth > 0 {
                page.inner_buf.push_str(text);
            }
        } else if page.outer_p_depth > 0 {
            page.outer_buf.push_str(text);
        }
    }

    fn on_end(&mut self, e: &BytesEnd<'_>) {
        let page = &mut self.page;
        match e.local_name().as_ref() {
            "page" => *page = self.outer_pages.pop().unwrap_or_default(),
            "notes" if page.in_notes > 0 => page.in_notes -= 1,
            "annotation" if page.annotation_depth > 0 => page.annotation_depth -= 1,
            "p" | "h" if page.visible => {
                if page.annotation_depth > 0 && page.inner_p_depth > 0 {
                    page.inner_p_depth -= 1;
                    if page.inner_p_depth == 0 {
                        push_if_match(
                            &mut self.results,
                            &page.inner_buf,
                            self.pattern,
                            self.criteria,
                            format!("スライド{}コメント", page.number),
                            ItemType::Comment,
                            format!("段落 {}", self.annot_para),
                        );
                    }
                } else if page.outer_p_depth > 0 {
                    page.outer_p_depth -= 1;
                    if page.outer_p_depth == 0 {
                        push_if_match(
                            &mut self.results,
                            &page.outer_buf,
                            self.pattern,
                            self.criteria,
                            page.outer_section.clone(),
                            page.outer_itype.clone(),
                            page.outer_loc.clone(),
                        );
                    }
                }
            }
            "span" if page.strike_depth > 0 => page.strike_depth -= 1,
            _ => {}
        }
    }
}

/// content.xml からスライド・ノート・コメントを抽出する
pub(crate) fn parse_odp_xml(
    xml: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
    strike_styles: &HashSet<String>,
) -> Result<Vec<MatchResult>, Truncated<Vec<MatchResult>>> {
    let mut handler = OdpXmlHandler::new(criteria, pattern, strike_styles);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

// 状態遷移:
// <style:master-page>  → in_master++
// <text:p>/<text:h>（in_master > 0）:
//   p_depth==0 → para_num++, p_buf.clear(), p_depth++
//   p_depth > 0 → p_depth++（ネスト段落）
// <text:span>（skip_strikethrough）
//              → strike_styles に一致したとき strike_depth++
// text          → in_master > 0 かつ p_depth > 0 かつ strike_depth==0 のとき p_buf に蓄積
// </text:p>/</text:h> → p_depth--; 0 になったとき push_if_match（セクション "マスター"）
// </style:master-page> → in_master--
struct OdpMasterHandler<'a> {
    criteria: &'a SearchCriteria,
    pattern: &'a Regex,
    strike_styles: &'a HashSet<String>,

    in_master: u32,
    p_depth: u32,
    p_buf: String,
    para_num: usize,
    strike_depth: u32,

    results: Vec<MatchResult>,
}

impl<'a> OdpMasterHandler<'a> {
    fn new(
        criteria: &'a SearchCriteria,
        pattern: &'a Regex,
        strike_styles: &'a HashSet<String>,
    ) -> Self {
        Self {
            criteria,
            pattern,
            strike_styles,
            in_master: 0,
            p_depth: 0,
            p_buf: String::new(),
            para_num: 0,
            strike_depth: 0,
            results: Vec::new(),
        }
    }
}

impl XmlParseHandler for OdpMasterHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "master-page" => self.in_master += 1,
            "p" | "h" if self.in_master > 0 && self.p_depth == 0 => {
                self.para_num += 1;
                self.p_buf.clear();
                self.p_depth += 1;
            }
            "p" | "h" if self.in_master > 0 => {
                self.p_depth += 1;
            }
            "span"
                if self.in_master > 0
                    && self.criteria.skip_strikethrough
                    && self.strike_styles.contains(&style_name(e)) =>
            {
                self.strike_depth += 1;
            }
            "s" if self.in_master > 0 && self.p_depth > 0 && self.strike_depth == 0 => {
                super::push_spaces(&mut self.p_buf, e);
            }
            "tab" if self.in_master > 0 && self.p_depth > 0 && self.strike_depth == 0 => {
                self.p_buf.push('\t');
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
        if self.in_master > 0 && self.p_depth > 0 && self.strike_depth == 0 {
            self.p_buf.push_str(text);
        }
    }

    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "master-page" if self.in_master > 0 => self.in_master -= 1,
            "p" | "h" if self.in_master > 0 && self.p_depth > 0 => {
                self.p_depth -= 1;
                if self.p_depth == 0 {
                    push_if_match(
                        &mut self.results,
                        &self.p_buf,
                        self.pattern,
                        self.criteria,
                        "マスター",
                        ItemType::Paragraph,
                        format!("段落 {}", self.para_num),
                    );
                }
            }
            "span" if self.strike_depth > 0 => self.strike_depth -= 1,
            _ => {}
        }
    }
}

/// styles.xml のマスタースライドテキストを抽出する
pub(crate) fn parse_odp_masters(
    xml: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
    strike_styles: &HashSet<String>,
) -> Result<Vec<MatchResult>, Truncated<Vec<MatchResult>>> {
    let mut handler = OdpMasterHandler::new(criteria, pattern, strike_styles);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

pub(crate) struct OdpParser;

impl crate::parser_registry::FileSearcher for OdpParser {
    fn extensions(&self) -> &[&'static str] {
        &["odp"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::PowerPoint
    }
    fn search(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<Vec<crate::result::MatchResult>, String> {
        search_odp_file(path, criteria, pattern)
    }
    fn search_with_warnings(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<(Vec<crate::result::MatchResult>, Vec<String>), String> {
        search_odp_file_with_warnings(path, criteria, pattern)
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
  xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
  xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:presentation>
      <draw:page>
        <draw:text-box><text:p>SlideText</text:p></draw:text-box>
        <presentation:notes>
          <draw:text-box><text:p>NotesText</text:p></draw:text-box>
        </presentation:notes>
        <office:annotation><text:p>CommentText</text:p></office:annotation>
      </draw:page>
      <draw:page>
        <draw:text-box><text:p>Slide2Text</text:p></draw:text-box>
      </draw:page>
    </office:presentation>
  </office:body>
</office:document-content>"#;

    const MASTER_XML: &str = r#"<?xml version="1.0"?>
<office:document-styles
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
  xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:master-styles>
    <style:master-page>
      <draw:text-box><text:p>MasterText</text:p></draw:text-box>
    </style:master-page>
  </office:master-styles>
</office:document-styles>"#;

    #[test]
    fn odp_text_s_count_is_capped_in_slide_and_comment() {
        let xml = r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:presentation><draw:page><draw:text-box><text:p>head<text:s text:c="150"/>tail</text:p></draw:text-box><office:annotation><text:p>note<text:s text:c="150"/>end</text:p></office:annotation></draw:page></office:presentation></office:body></office:document-content>"#;
        let pattern = build_pattern("head|note", true, false, false).unwrap();
        let results = parse_odp_xml(xml, &make_criteria(), &pattern, &Default::default()).unwrap();
        let values: Vec<&str> = results.iter().map(|r| r.full_value.as_str()).collect();
        let slide = format!("head{}tail", " ".repeat(100));
        let comment = format!("note{}end", " ".repeat(100));
        assert_eq!(values.len(), 2, "{values:?}");
        assert!(values.contains(&slide.as_str()), "スライド本文: {values:?}");
        assert!(values.contains(&comment.as_str()), "コメント: {values:?}");
    }

    #[test]
    fn odp_text_s_count_is_capped_in_master() {
        let xml = r#"<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:master-styles><style:master-page><draw:text-box><text:p>head<text:s text:c="150"/>tail</text:p></draw:text-box></style:master-page></office:master-styles></office:document-styles>"#;
        let pattern = build_pattern("head", false, false, false).unwrap();
        let results =
            parse_odp_masters(xml, &make_criteria(), &pattern, &Default::default()).unwrap();
        assert_eq!(results.len(), 1, "{results:?}");
        assert_eq!(
            results[0].full_value,
            format!("head{}tail", " ".repeat(100))
        );
    }

    #[test]
    fn odp_slide_text_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("SlideText", false, false, false).unwrap();
        let results = parse_odp_xml(SAMPLE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.iter().any(|r| r.sheet_or_section == "スライド1"),
            "スライド1テキストがヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn odp_notes_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("Notes", false, false, false).unwrap();
        let results = parse_odp_xml(SAMPLE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results
                .iter()
                .any(|r| r.sheet_or_section.contains("ノート")),
            "ノートがヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn odp_annotation_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("Comment", false, false, false).unwrap();
        let results = parse_odp_xml(SAMPLE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.iter().any(|r| r.item_type == ItemType::Comment),
            "コメントがヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn odp_master_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("Master", false, false, false).unwrap();
        let results =
            parse_odp_masters(MASTER_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.iter().any(|r| r.sheet_or_section == "マスター"),
            "マスターがヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn odp_entity_ref_kept_in_slide_text() {
        // XML 実体参照（&amp;）がスライドテキストから欠落しないこと。
        let xml = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body><office:presentation>
    <draw:page>
      <draw:text-box><text:p>R&amp;D Division</text:p></draw:text-box>
    </draw:page>
  </office:presentation></office:body>
</office:document-content>"#;
        let criteria = make_criteria();
        let pattern = build_pattern("R&D", false, false, false).unwrap();
        let results = parse_odp_xml(xml, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.iter().any(|r| r.full_value.contains("R&D")),
            "実体参照 &amp; が復元され R&D がヒットするはず: {:?}",
            results
        );
    }

    /// ヒットを (セクション名, 場所, 本文) で返す
    fn hits(xml: &str, criteria: &SearchCriteria, master: bool) -> Vec<(String, String, String)> {
        let pattern = build_pattern("KEY", false, false, false).unwrap();
        let strike = HashSet::from(["Del".to_string()]);
        let parse = if master {
            parse_odp_masters
        } else {
            parse_odp_xml
        };
        parse(xml, criteria, &pattern, &strike)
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
    fn odp_body_after_notes_and_comments_keeps_its_location() {
        let xml = r#"<office:presentation><draw:page><office:annotation><text:p>KEYc1</text:p><text:p>KEYc2</text:p></office:annotation><presentation:notes><text:p>KEYnote</text:p></presentation:notes><text:p>KEYbody</text:p><office:annotation><text:p>KEYc3</text:p></office:annotation><text:p>KEY前<draw:frame><draw:text-box><text:p>中</text:p></draw:text-box></draw:frame>後</text:p></draw:page></office:presentation>"#;
        assert_eq!(
            hits(xml, &make_criteria(), false),
            found(&[
                ("スライド1コメント", "段落 1", "KEYc1"),
                ("スライド1コメント", "段落 2", "KEYc2"),
                ("スライド1ノート", "段落 1", "KEYnote"),
                ("スライド1", "段落 2", "KEYbody"),
                ("スライド1コメント", "段落 3", "KEYc3"),
                ("スライド1", "段落 3", "KEY前中後"),
            ])
        );
    }

    #[test]
    fn odp_hidden_slide_notes_and_comments_are_skipped_and_not_numbered() {
        let xml = r#"<office:presentation><draw:page presentation:visibility="hidden"><presentation:notes><text:p>KEYnote</text:p></presentation:notes><office:annotation><text:p>KEYc1</text:p></office:annotation></draw:page><draw:page><office:annotation><text:p>KEYc2</text:p></office:annotation><text:p>KEYbody</text:p></draw:page></office:presentation>"#;
        let exclude = SearchCriteria {
            exclude_hidden: true,
            ..make_criteria()
        };
        assert_eq!(
            hits(xml, &exclude, false),
            found(&[
                ("スライド2コメント", "段落 1", "KEYc2"),
                ("スライド2", "段落 1", "KEYbody"),
            ])
        );
        assert_eq!(
            hits(xml, &make_criteria(), false),
            found(&[
                ("スライド1ノート", "段落 1", "KEYnote"),
                ("スライド1コメント", "段落 1", "KEYc1"),
                ("スライド2コメント", "段落 2", "KEYc2"),
                ("スライド2", "段落 1", "KEYbody"),
            ])
        );
    }

    #[test]
    fn odp_spaces_tabs_and_strikethrough_in_body_comment_and_master() {
        let p = r#"<text:p>KEY<text:s text:c="2"/><text:tab/><text:span text:style-name="Plain">a</text:span><text:span text:style-name="Del">x<text:s/><text:tab/></text:span>z</text:p>"#;
        let skip = SearchCriteria {
            skip_strikethrough: true,
            ..make_criteria()
        };
        for (criteria, value) in [(make_criteria(), "KEY  \tax \tz"), (skip, "KEY  \taz")] {
            for (xml, master, section) in [
                (format!("<draw:page>{p}</draw:page>"), false, "スライド1"),
                (
                    format!("<draw:page><office:annotation>{p}</office:annotation></draw:page>"),
                    false,
                    "スライド1コメント",
                ),
                (
                    format!("<style:master-page>{p}</style:master-page>"),
                    true,
                    "マスター",
                ),
            ] {
                assert_eq!(
                    hits(&xml, &criteria, master),
                    found(&[(section, "段落 1", value)]),
                    "{section}"
                );
            }
        }
    }
}
