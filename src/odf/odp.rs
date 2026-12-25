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
            // マスタースライド（styles.xml の office:master-styles > draw:master-page）。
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
// <draw:page>     → slide_count++, body_para=0
//                   visibility="hidden" かつ exclude_hidden=true のときスキップ（in_slide は増やさない）
// <presentation:notes>（in_slide > 0）
//                 → in_notes++
// <office:annotation>（in_slide > 0）
//                 → annotation_depth++
// <text:p>/<text:h>（in_slide > 0）:
//   annotation_depth > 0:
//     inner_p_depth==0 → annot_para++, inner_buf.clear()
//     以降             → inner_p_depth++
//   outer_p_depth==0 → body_para++, outer_section/itype/loc を設定, outer_p_depth++
//   それ以外         → outer_p_depth++（ネスト段落）
// <text:span>（skip_strikethrough）
//                 → strike_styles に一致したとき strike_depth++
// text            → annotation 内は inner_buf、通常は outer_buf に蓄積
// </draw:page>    → in_slide--, in_notes=0
// </text:p>/</text:h>:
//   annotation_depth > 0 → inner_p_depth--; 0 になったとき push_if_match（Comment）
//   outer_p_depth > 0    → outer_p_depth--; 0 になったとき push_if_match
// </text:span>    → strike_depth--
struct OdpXmlHandler<'a> {
    criteria: &'a SearchCriteria,
    pattern: &'a Regex,
    strike_styles: &'a HashSet<String>,

    slide_count: usize,
    in_slide: u32,
    in_notes: u32,
    annotation_depth: u32,

    outer_p_depth: u32,
    outer_buf: String,
    outer_section: String,
    outer_itype: ItemType,
    outer_loc: String,

    inner_p_depth: u32,
    inner_buf: String,
    annot_para: usize,

    body_para: usize,
    strike_depth: u32,

    results: Vec<MatchResult>,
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
            in_slide: 0,
            in_notes: 0,
            annotation_depth: 0,
            outer_p_depth: 0,
            outer_buf: String::new(),
            outer_section: String::new(),
            outer_itype: ItemType::Paragraph,
            outer_loc: String::new(),
            inner_p_depth: 0,
            inner_buf: String::new(),
            annot_para: 0,
            body_para: 0,
            strike_depth: 0,
            results: Vec::new(),
        }
    }
}

impl XmlParseHandler for OdpXmlHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            // --- スライド境界: 非表示スライドのスキップ判定 ---
            "page" => {
                self.slide_count += 1;
                self.body_para = 0;

                // presentation:visibility="hidden" 属性をチェック
                let visibility = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "visibility")
                    .map(|a| attr_str(&a.value))
                    .unwrap_or_default();
                let is_hidden = visibility == "hidden";

                // exclude_hidden が true かつスライドが非表示の場合、スキップ（in_slide は増やさない）
                let skip = is_hidden && self.criteria.exclude_hidden;
                if !skip {
                    self.in_slide += 1;
                }
            }
            // --- ノート/コメント境界 ---
            "notes" if self.in_slide > 0 => self.in_notes += 1,
            "annotation" if self.in_slide > 0 => self.annotation_depth += 1,
            // --- 段落開始: コンテキストに応じてセクション/itype/loc を決定 ---
            "p" | "h" if self.in_slide > 0 => {
                if self.annotation_depth > 0 {
                    if self.inner_p_depth == 0 {
                        self.annot_para += 1;
                        self.inner_buf.clear();
                    }
                    self.inner_p_depth += 1;
                } else if self.outer_p_depth == 0 {
                    self.body_para += 1;
                    if self.in_notes > 0 {
                        self.outer_section = format!("スライド{}ノート", self.slide_count);
                    } else {
                        self.outer_section = format!("スライド{}", self.slide_count);
                    }
                    self.outer_itype = ItemType::Paragraph;
                    self.outer_loc = format!("段落 {}", self.body_para);
                    self.outer_buf.clear();
                    self.outer_p_depth += 1;
                } else {
                    self.outer_p_depth += 1;
                }
            }
            // --- 取り消し線スパン検出 ---
            "span"
                if self.in_slide > 0
                    && self.criteria.skip_strikethrough
                    && self.strike_styles.contains(&style_name(e)) =>
            {
                self.strike_depth += 1;
            }
            _ => {}
        }
    }

    fn on_empty(&mut self, e: &BytesStart<'_>) {
        if self.strike_depth > 0 {
        } else if self.annotation_depth > 0 && self.inner_p_depth > 0 {
            match e.local_name().as_ref() {
                "s" => {
                    super::push_spaces(&mut self.inner_buf, e);
                }
                "tab" => self.inner_buf.push('\t'),
                _ => {}
            }
        } else if self.outer_p_depth > 0 {
            match e.local_name().as_ref() {
                "s" => {
                    super::push_spaces(&mut self.outer_buf, e);
                }
                "tab" => self.outer_buf.push('\t'),
                _ => {}
            }
        }
    }

    fn on_text(&mut self, text: &str) {
        if self.in_slide == 0 || self.strike_depth > 0 {
        } else if self.annotation_depth > 0 && self.inner_p_depth > 0 {
            self.inner_buf.push_str(text);
        } else if self.outer_p_depth > 0 {
            self.outer_buf.push_str(text);
        }
    }

    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "page" if self.in_slide > 0 => {
                self.in_slide -= 1;
                if self.in_slide == 0 {
                    self.in_notes = 0;
                }
            }
            "notes" if self.in_notes > 0 => self.in_notes -= 1,
            "annotation" if self.annotation_depth > 0 => self.annotation_depth -= 1,
            "p" | "h" if self.in_slide > 0 => {
                if self.annotation_depth > 0 && self.inner_p_depth > 0 {
                    self.inner_p_depth -= 1;
                    if self.inner_p_depth == 0 {
                        push_if_match(
                            &mut self.results,
                            &self.inner_buf,
                            self.pattern,
                            self.criteria,
                            format!("スライド{}コメント", self.slide_count),
                            ItemType::Comment,
                            format!("段落 {}", self.annot_para),
                        );
                    }
                } else if self.outer_p_depth > 0 {
                    self.outer_p_depth -= 1;
                    if self.outer_p_depth == 0 {
                        push_if_match(
                            &mut self.results,
                            &self.outer_buf,
                            self.pattern,
                            self.criteria,
                            self.outer_section.clone(),
                            self.outer_itype.clone(),
                            self.outer_loc.clone(),
                        );
                    }
                }
            }
            "span" if self.strike_depth > 0 => self.strike_depth -= 1,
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
// <draw:master-page>  → in_master++
// <text:p>/<text:h>（in_master > 0）:
//   p_depth==0 → para_num++, p_buf.clear(), p_depth++
//   p_depth > 0 → p_depth++（ネスト段落）
// <text:span>（skip_strikethrough）
//              → strike_styles に一致したとき strike_depth++
// text          → in_master > 0 かつ p_depth > 0 かつ strike_depth==0 のとき p_buf に蓄積
// </text:p>/</text:h> → p_depth--; 0 になったとき push_if_match（セクション "マスター"）
// </draw:master-page> → in_master--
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
            _ => {}
        }
    }

    fn on_empty(&mut self, e: &BytesStart<'_>) {
        if self.in_master > 0 && self.p_depth > 0 && self.strike_depth == 0 {
            match e.local_name().as_ref() {
                "s" => {
                    super::push_spaces(&mut self.p_buf, e);
                }
                "tab" => self.p_buf.push('\t'),
                _ => {}
            }
        }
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
  xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:master-styles>
    <draw:master-page>
      <draw:text-box><text:p>MasterText</text:p></draw:text-box>
    </draw:master-page>
  </office:master-styles>
</office:document-styles>"#;

    #[test]
    fn odp_text_s_count_is_capped_in_slide_and_comment() {
        let xml = r#"<office:document-content xmlns:office="o" xmlns:draw="d" xmlns:text="t"><office:body><office:presentation><draw:page><draw:text-box><text:p>head<text:s text:c="150"/>tail</text:p></draw:text-box><office:annotation><text:p>note<text:s text:c="150"/>end</text:p></office:annotation></draw:page></office:presentation></office:body></office:document-content>"#;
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
        let xml = r#"<office:document-styles xmlns:office="o" xmlns:draw="d" xmlns:text="t"><office:master-styles><draw:master-page><draw:text-box><text:p>head<text:s text:c="150"/>tail</text:p></draw:text-box></draw:master-page></office:master-styles></office:document-styles>"#;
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
}
