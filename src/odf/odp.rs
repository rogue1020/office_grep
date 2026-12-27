use quick_xml::events::{BytesEnd, BytesStart};
use regex::Regex;
use std::path::Path;

use crate::criteria::SearchCriteria;
use crate::hits::{HitList, MAX_HIT_BYTES};
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{Truncated, XmlParseHandler, finish, run_xml_loop};

use super::context::StrikeStack;
use super::push_if_match;
use super::styles::{StyleMap, Styles};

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
    search_odp_with_limit(path, criteria, pattern, MAX_HIT_BYTES)
}

/// [`search_odp_file_with_warnings`] の本体。上限値はテストで小さい値を渡せるように引数で受ける。
fn search_odp_with_limit(
    path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    super::search_odf_file(
        "ODP",
        path,
        criteria,
        limit,
        |content, styles_xml, common, failures, hits| {
            let content_result = collect_odp_hits(content, criteria, pattern, common, hits);
            // マスタースライド（styles.xml の office:master-styles > style:master-page）。
            // 打ち切りは警告にして、読めた分で続ける
            if !styles_xml.is_empty() {
                failures.absorb(
                    "styles.xml",
                    collect_odp_masters_hits(styles_xml, criteria, pattern, hits),
                );
            }
            content_result
        },
    )
}

// 状態遷移:
// <draw:page>     → 外側のページの状態を退避し、slide_count++。draw:style-name のスタイルが
//                   非表示で exclude_hidden=true のページは visible=false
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
// （どの要素の開始と終了も、先に styles と page.strike に渡す。取り消し線はページごとに持つ）
// text            → annotation 内は inner_buf、通常は outer_buf に蓄積
// </draw:page>    → 外側のページの状態を戻す
// </text:p>/</text:h>:
//   annotation_depth > 0 → inner_p_depth--; 0 になったとき push_if_match（Comment）
//   outer_p_depth > 0    → outer_p_depth--; 0 になったとき push_if_match
struct OdpXmlHandler<'a> {
    criteria: &'a SearchCriteria,
    pattern: &'a Regex,
    styles: Styles<'a>,

    slide_count: usize,
    annot_para: usize,

    /// いま読んでいるページの状態。ページの外では既定値（`visible == false`）
    page: PageState,
    /// 入れ子のページに入る前の状態
    outer_pages: Vec<PageState>,

    hits: &'a mut HitList,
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
    strike: StrikeStack,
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
            strike: StrikeStack::default(),
        }
    }
}

impl<'a> OdpXmlHandler<'a> {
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
            slide_count: 0,
            annot_para: 0,
            page: PageState::default(),
            outer_pages: Vec::new(),
            hits,
        }
    }
}

impl XmlParseHandler for OdpXmlHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.styles.on_start(e);
        let page = &mut self.page;
        page.strike
            .on_start(e, &self.styles, self.criteria.skip_strikethrough);
        match e.local_name().as_ref() {
            // --- スライド境界: 非表示スライドのスキップ判定 ---
            "page" => {
                self.slide_count += 1;

                let is_hidden = self.styles.page_hidden(e);

                // 表示するかは、外側のページではなくこのページ自身のスタイルで決める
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
            "s" | "tab" if !page.strike.struck() => {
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
        if !page.visible || page.strike.struck() {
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
        self.styles.on_end(e);
        let page = &mut self.page;
        page.strike.on_end(e);
        match e.local_name().as_ref() {
            "page" => *page = self.outer_pages.pop().unwrap_or_default(),
            "notes" if page.in_notes > 0 => page.in_notes -= 1,
            "annotation" if page.annotation_depth > 0 => page.annotation_depth -= 1,
            "p" | "h" if page.visible => {
                if page.annotation_depth > 0 && page.inner_p_depth > 0 {
                    page.inner_p_depth -= 1;
                    if page.inner_p_depth == 0 {
                        push_if_match(
                            self.hits,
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
                            self.hits,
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
            _ => {}
        }
    }
}

/// content.xml からスライド・ノート・コメントを抽出し、`hits` に加える
pub(crate) fn collect_odp_hits(
    xml: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
    common_styles: &StyleMap,
    hits: &mut HitList,
) -> Result<(), Truncated<()>> {
    let mut handler = OdpXmlHandler::new(criteria, pattern, common_styles, hits);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, ())
}

/// [`collect_odp_hits`] の結果を `Vec` で受け取る（ユニットテスト用）
#[cfg(test)]
pub(crate) fn parse_odp_xml(
    xml: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
    common_styles: &StyleMap,
) -> Result<Vec<MatchResult>, Truncated<Vec<MatchResult>>> {
    let mut hits = HitList::new(Path::new(""), MAX_HIT_BYTES);
    let r = collect_odp_hits(xml, criteria, pattern, common_styles, &mut hits);
    crate::xml_util::map_partial(r, |()| hits.into_results(Vec::new()).0)
}

// 状態遷移:
// <style:master-page>  → in_master++
// <text:p>/<text:h>（in_master > 0）:
//   p_depth==0 → para_num++, p_buf.clear(), p_depth++
//   p_depth > 0 → p_depth++（ネスト段落）
// （どの要素の開始と終了も、先に styles と strike に渡す）
// text          → in_master > 0 かつ p_depth > 0 かつ取り消し線でない のとき p_buf に蓄積
// </text:p>/</text:h> → p_depth--; 0 になったとき push_if_match（セクション "マスター"）
// </style:master-page> → in_master--
struct OdpMasterHandler<'a> {
    criteria: &'a SearchCriteria,
    pattern: &'a Regex,
    styles: Styles<'static>,

    in_master: u32,
    p_depth: u32,
    p_buf: String,
    para_num: usize,
    strike: StrikeStack,

    hits: &'a mut HitList,
}

impl<'a> OdpMasterHandler<'a> {
    fn new(criteria: &'a SearchCriteria, pattern: &'a Regex, hits: &'a mut HitList) -> Self {
        Self {
            criteria,
            pattern,
            styles: Styles::for_styles_xml(criteria.skip_strikethrough),
            in_master: 0,
            p_depth: 0,
            p_buf: String::new(),
            para_num: 0,
            strike: StrikeStack::default(),
            hits,
        }
    }
}

impl XmlParseHandler for OdpMasterHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.styles.on_start(e);
        self.strike
            .on_start(e, &self.styles, self.criteria.skip_strikethrough);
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
            "s" if self.in_master > 0 && self.p_depth > 0 && !self.strike.struck() => {
                super::push_spaces(&mut self.p_buf, e);
            }
            "tab" if self.in_master > 0 && self.p_depth > 0 && !self.strike.struck() => {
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
        if self.in_master > 0 && self.p_depth > 0 && !self.strike.struck() {
            self.p_buf.push_str(text);
        }
    }

    fn on_end(&mut self, e: &BytesEnd<'_>) {
        self.styles.on_end(e);
        self.strike.on_end(e);
        match e.local_name().as_ref() {
            "master-page" if self.in_master > 0 => self.in_master -= 1,
            "p" | "h" if self.in_master > 0 && self.p_depth > 0 => {
                self.p_depth -= 1;
                if self.p_depth == 0 {
                    push_if_match(
                        self.hits,
                        &self.p_buf,
                        self.pattern,
                        self.criteria,
                        "マスター",
                        ItemType::Paragraph,
                        format!("段落 {}", self.para_num),
                    );
                }
            }
            _ => {}
        }
    }
}

/// styles.xml のマスタースライドテキストを抽出し、`hits` に加える
pub(crate) fn collect_odp_masters_hits(
    xml: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
    hits: &mut HitList,
) -> Result<(), Truncated<()>> {
    let mut handler = OdpMasterHandler::new(criteria, pattern, hits);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, ())
}

/// [`collect_odp_masters_hits`] の結果を `Vec` で受け取る（ユニットテスト用）
#[cfg(test)]
pub(crate) fn parse_odp_masters(
    xml: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<Vec<MatchResult>, Truncated<Vec<MatchResult>>> {
    let mut hits = HitList::new(Path::new(""), MAX_HIT_BYTES);
    let r = collect_odp_masters_hits(xml, criteria, pattern, &mut hits);
    crate::xml_util::map_partial(r, |()| hits.into_results(Vec::new()).0)
}

pub(crate) struct OdpParser;

impl crate::parser_registry::FileSearcher for OdpParser {
    fn extensions(&self) -> &[&'static str] {
        &["odp"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::PowerPoint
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
        let results = parse_odp_masters(xml, &make_criteria(), &pattern).unwrap();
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
        let results = parse_odp_masters(MASTER_XML, &criteria, &pattern).unwrap();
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
        let results = if master {
            // マスターのスタイルは、同じ文書（styles.xml）から集める
            let styles = r#"<office:styles><style:style style:name="Del" style:family="text"><style:text-properties style:text-line-through-style="solid"/></style:style></office:styles>"#;
            parse_odp_masters(&format!("<r>{styles}{xml}</r>"), criteria, &pattern)
        } else {
            parse_odp_xml(xml, criteria, &pattern, &StyleMap::struck(&["Del"]))
        };
        results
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
        let xml = r#"<office:document-content><office:automatic-styles><style:style style:name="Hid" style:family="drawing-page"><style:drawing-page-properties presentation:visibility="hidden"/></style:style></office:automatic-styles><office:presentation><draw:page draw:style-name="Hid"><presentation:notes><text:p>KEYnote</text:p></presentation:notes><office:annotation><text:p>KEYc1</text:p></office:annotation></draw:page><draw:page><office:annotation><text:p>KEYc2</text:p></office:annotation><text:p>KEYbody</text:p></draw:page></office:presentation></office:document-content>"#;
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

/// 1 ファイルのヒットの合計の上限（`hits.rs`）で、結果が途中で止まること。
#[cfg(test)]
mod hit_limit_tests {
    use super::*;
    use crate::hits::testing::assert_cut_after;

    #[test]
    fn content_and_masters_share_one_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.odp");
        crate::hits::testing::write_zip(
            &path,
            &[
                (
                    "content.xml",
                    r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"><office:body><office:presentation><draw:page><draw:text-box><text:p>hit-one</text:p><text:p>hit-two</text:p></draw:text-box></draw:page></office:presentation></office:body></office:document-content>"#,
                ),
                (
                    "styles.xml",
                    r#"<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"><office:master-styles><style:master-page><text:p>hit-master-one</text:p><text:p>hit-master-two</text:p></style:master-page></office:master-styles></office:document-styles>"#,
                ),
            ],
        );
        let pattern = regex::Regex::new("hit-").unwrap();
        assert_cut_after(3, |limit| {
            search_odp_with_limit(&path, &SearchCriteria::default(), &pattern, limit).unwrap()
        });
    }
}
