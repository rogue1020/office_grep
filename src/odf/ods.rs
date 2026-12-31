use quick_xml::events::{BytesEnd, BytesStart};
use regex::Regex;
use std::path::Path;

use crate::criteria::SearchCriteria;
use crate::hits::{HitList, MAX_HIT_BYTES};
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{Truncated, XmlParseHandler, finish, run_xml_loop};
use crate::zip_util::shorten_name;

use super::context::StrikeStack;
use super::styles::{StyleMap, Styles};
use super::{attr_str, col_to_label, push_if_match};

pub fn search_ods_file(
    path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<Vec<MatchResult>, String> {
    search_ods_file_with_warnings(path, criteria, pattern).map(|(results, _)| results)
}

/// [`search_ods_file`] と同じ検索に加え、読めなかったパートの警告を返す
/// （`ARCHITECTURE.md` DP-PARSER-16）。
pub fn search_ods_file_with_warnings(
    path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    search_ods_with_limit(path, criteria, pattern, MAX_HIT_BYTES)
}

/// [`search_ods_file_with_warnings`] の本体。上限値はテストで小さい値を渡せるように引数で受ける。
fn search_ods_with_limit(
    path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    super::search_odf_file(
        "ODS",
        path,
        criteria,
        limit,
        |content, _styles_xml, common, _failures, hits| {
            collect_ods_hits(content, criteria, pattern, common, hits)
        },
    )
}

// 状態遷移:
// <table>              → table_depth++, 最外のとき sheet_name/table_row/hidden_cols/col_counter を初期化
//                        table:style-name のスタイルが非表示なら sheet_hidden を設定
//                        最外のとき、シート名を push_if_match（SheetName）
//                        図形の中の表のときは、シートの行の状態を outer_rows に退避して行を数え直す
//   <shapes>（セルの外）→ shapes_depth++。中の段落は、図形の中の表のセルも含めて outer_buf で集め、
//                        場所を「図形」とする（DrawingTextBox。コメントは Comment）
//   <table-column>     → 列の非表示範囲を hidden_cols に、既定のセルのスタイルが
//                        取り消し線の範囲を struck_cols に記録（最外の表の列だけ）
//   <table-row>        → table_row++, number-rows-repeated を row_repeated に記録,
//                        table_col=0, visibility 属性で row_hidden を設定,
//                        既定のセルのスタイルから row_strike を設定
//   <table-cell>/<covered-table-cell>
//                      → table_col++, cell_col_repeated を記録, cell_depth++
//                        セル・行・列の順で決めた取り消し線を strike.enter_cell に渡す
//                        （セルの中の表と図形の中の表のセルは、そのセル自身のスタイルだけ）
//                        図形の段落の途中で始まったセルなら、段落を shape_paragraph に退避
//                        非表示条件 (sheet/row/col) を cell_hidden に反映（col は最外の表だけ）
//     <annotation>     → annotation_depth++, inner の位置情報（col/row/sheet）を記憶
//     <p>・<h>（annotation 内）
//                      → inner_p_depth==0 のとき inner_buf.clear() してから inner_p_depth++
//     <p>・<h>（セル内・図形内）→ outer_p_depth==0 のとき outer_buf.clear() してから outer_p_depth++
//     （どの要素の開始と終了も、先に styles と strike に渡す。取り消し線は strike が持つ）
//     text             → annotation 内なら inner_buf、セル内・図形内なら outer_buf に蓄積
//     </p>・</h>（annotation 内）
//                      → inner_p_depth--, 0 のとき push_if_match（Comment）
//     </p>・</h>（セル内・図形内）→ outer_p_depth--, 0 のとき push_if_match（Cell か DrawingTextBox）
//   </table-cell>      → cell_depth--, number-columns-repeated 分 table_col を進める,
//                        一番外側のセルなら shape_paragraph から図形の段落を戻す
//   </table-row>       → number-rows-repeated 分 table_row を進める, row_strike を None に戻す
//   </annotation>      → annotation_depth--
// </table>             → table_depth--, 図形の中の表なら outer_rows からシートの行の状態を戻す

/// 列の範囲 (min, max)（1 始まり）。隣り合う範囲はまとめ、min の昇順で持つ。
/// 列とセルを大量に持つファイルで、列数とセル数の積に比例する時間をかけないように二分探索で引く
#[derive(Default)]
struct ColumnRanges(Vec<(usize, usize)>);

impl ColumnRanges {
    /// 範囲を足す。`min` は、足し済みの範囲より後ろにある
    fn push(&mut self, min: usize, max: usize) {
        match self.0.last_mut() {
            Some(last) if last.1.saturating_add(1) >= min => last.1 = max,
            _ => self.0.push((min, max)),
        }
    }

    fn contains(&self, col: usize) -> bool {
        let after = self.0.partition_point(|&(min, _)| min <= col);
        after > 0 && col <= self.0[after - 1].1
    }
}

/// 読んでいる行の状態
struct RowState {
    table_row: usize,
    table_col: usize,
    row_repeated: usize,
    row_hidden: bool,
    /// 行の既定の取り消し線。行に名前がなければ `None`。取り消し線を除くときだけ使う
    row_strike: Option<bool>,
}

impl Default for RowState {
    fn default() -> Self {
        Self {
            table_row: 0,
            table_col: 0,
            row_repeated: 1,
            row_hidden: false,
            row_strike: None,
        }
    }
}

struct OdsXmlHandler<'a> {
    criteria: &'a SearchCriteria,
    pattern: &'a Regex,
    styles: Styles<'a>,

    sheet_name: String,
    table_depth: u32,
    row: RowState,
    /// 図形の中の表を読む間、外側の表の行の状態を退避する
    outer_rows: Vec<RowState>,
    cell_col_repeated: usize,
    cell_depth: u32,
    /// シートに直接置いた図形（`table:shapes`）の深さ。図形の中の表が図形を持つと 2 以上になる。
    /// セルの中の図形は数えない（文字はそのセルのものとする）
    shapes_depth: u32,
    annotation_depth: u32,

    // 非表示フィルタリング
    sheet_hidden: bool,
    cell_hidden: bool,
    hidden_cols: ColumnRanges,
    col_counter: usize,

    /// セルのスタイルの既定が線ありの列。取り消し線を除くときだけ使う
    struck_cols: ColumnRanges,

    outer_p_depth: u32,
    outer_buf: String,
    /// 図形の段落の中の表のセルを読む間、その段落の深さと文字を退避する
    shape_paragraph: Option<(u32, String)>,

    inner_p_depth: u32,
    inner_buf: String,
    inner_col: usize,
    inner_row: usize,
    inner_sheet: String,

    strike: StrikeStack,

    hits: &'a mut HitList,
}

impl<'a> OdsXmlHandler<'a> {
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
            sheet_name: String::new(),
            table_depth: 0,
            row: RowState::default(),
            outer_rows: Vec::new(),
            cell_col_repeated: 1,
            cell_depth: 0,
            shapes_depth: 0,
            annotation_depth: 0,
            sheet_hidden: false,
            cell_hidden: false,
            hidden_cols: ColumnRanges::default(),
            col_counter: 0,
            struck_cols: ColumnRanges::default(),
            outer_p_depth: 0,
            outer_buf: String::new(),
            shape_paragraph: None,
            inner_p_depth: 0,
            inner_buf: String::new(),
            inner_col: 0,
            inner_row: 0,
            inner_sheet: String::new(),
            strike: StrikeStack::default(),
            hits,
        }
    }
}

impl OdsXmlHandler<'_> {
    /// 一番外側のセルの値。セル、行の既定、列の既定の順に、最初に名前があるもので決める。
    /// シートの図形の中の表のセルは、そのセル自身のスタイルだけを見る
    fn outer_cell_struck(&self, e: &BytesStart<'_>) -> bool {
        let own = self.styles.cell_strike(e, "style-name");
        if self.table_depth > 1 {
            return own.unwrap_or(false);
        }
        own.or(self.row.row_strike)
            .unwrap_or_else(|| self.struck_cols.contains(self.row.table_col))
    }

    /// 終わった段落を結果に加える。`comment` はコメントの段落のとき真。
    /// シートに直接置いた図形には番地がないので、xlsx の図形と同じ「図形」を場所にする
    fn push_paragraph(&mut self, comment: bool) {
        // cell_hidden は直前に読んだセルの値なので、セルの外では使わない
        let hidden = if self.cell_depth > 0 {
            self.cell_hidden
        } else {
            self.criteria.exclude_hidden && self.sheet_hidden
        };
        if hidden {
            return;
        }
        let (buf, sheet, col, row) = if comment {
            (
                &self.inner_buf,
                &self.inner_sheet,
                self.inner_col,
                self.inner_row,
            )
        } else {
            (
                &self.outer_buf,
                &self.sheet_name,
                self.row.table_col,
                self.row.table_row,
            )
        };
        let in_shapes = self.shapes_depth > 0;
        let item_type = match (comment, in_shapes) {
            (true, _) => ItemType::Comment,
            (false, true) => ItemType::DrawingTextBox,
            (false, false) => ItemType::Cell,
        };
        let location = if in_shapes {
            "図形".to_string()
        } else {
            format!("{}{row}", col_to_label(col))
        };
        push_if_match(
            self.hits,
            buf,
            self.pattern,
            self.criteria,
            sheet.clone(),
            item_type,
            location,
        );
    }
}

/// LibreOffice が、別のファイルを参照するセルのために書く控えの表か。
/// 名前は `'ファイルの URL'#シート名` で、画面には出ない。条件は LibreOffice の読み込み処理
/// （`xmltabi.cxx` の `lcl_isExternalRefCache`）に合わせ、URL の種類は主なものに限る。
/// `table:table-source` では見分けない（画面に出る、別のファイルに連結したシートも持つため）
fn is_external_reference_cache(sheet_name: &str) -> bool {
    let Some(rest) = sheet_name.strip_prefix('\'') else {
        return false;
    };
    ["file:", "http:", "https:", "ftp:", "smb:", "vnd."]
        .iter()
        .any(|scheme| rest.starts_with(scheme))
        && rest
            .split_once('#')
            .is_some_and(|(url, sheet)| url.ends_with('\'') && !sheet.is_empty())
}

/// 繰り返し数の属性を読む。ファイルの値は信用できないので、0 と解釈できない値は 1 とする。
/// 巨大な値もそのまま返すので、加算には `saturating_add` を使う
fn repeat_count(value: &str) -> usize {
    attr_str(value).parse().ok().filter(|&n| n > 0).unwrap_or(1)
}

impl XmlParseHandler for OdsXmlHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.styles.on_start(e);
        self.strike
            .on_start(e, &self.styles, self.criteria.skip_strikethrough);
        match e.local_name().as_ref() {
            // --- シート境界: 最外のとき各カウンターを初期化 ---
            "table" => {
                if self.table_depth == 0 {
                    let mut name = String::new();
                    self.row = RowState::default();
                    self.hidden_cols = ColumnRanges::default();
                    self.col_counter = 0;
                    self.struck_cols = ColumnRanges::default();
                    self.sheet_hidden = self.styles.table_hidden(e);
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == "name" {
                            name = attr_str(&attr.value);
                        }
                    }
                    // 結果のシートの列に出す名前だけを切り、照合と判定には元の名前を使う（S-21）
                    self.sheet_name = shorten_name(name.clone());
                    if !(self.criteria.exclude_hidden && self.sheet_hidden)
                        && !is_external_reference_cache(&name)
                    {
                        push_if_match(
                            self.hits,
                            &name,
                            self.pattern,
                            self.criteria,
                            self.sheet_name.clone(),
                            ItemType::SheetName,
                            "(シート名)",
                        );
                    }
                } else if self.cell_depth == 0 {
                    self.outer_rows.push(std::mem::take(&mut self.row));
                }
                self.table_depth += 1;
            }
            "shapes" if self.table_depth > 0 && self.cell_depth == 0 => self.shapes_depth += 1,
            // --- 列の非表示と既定のスタイルの記録（ヘッダー行より前に出現）---
            // シートの図形（`table:shapes`）の中の表の列は、シートの列ではないので数えない
            "table-column" if self.table_depth == 1 && self.row.table_row == 0 => {
                let mut repeated = 1usize;
                let mut hidden = false;
                for attr in e.attributes().flatten() {
                    match attr.key.local_name().as_ref() {
                        "number-columns-repeated" => {
                            repeated = repeat_count(&attr.value);
                        }
                        "visibility" => {
                            let v = attr_str(&attr.value);
                            hidden = v == "collapse" || v == "filter";
                        }
                        _ => {}
                    }
                }
                if hidden {
                    self.hidden_cols.push(
                        self.col_counter.saturating_add(1),
                        self.col_counter.saturating_add(repeated),
                    );
                }
                if self.criteria.skip_strikethrough
                    && self.styles.cell_strike(e, "default-cell-style-name") == Some(true)
                {
                    self.struck_cols.push(
                        self.col_counter.saturating_add(1),
                        self.col_counter.saturating_add(repeated),
                    );
                }
                self.col_counter = self.col_counter.saturating_add(repeated);
            }
            // --- 行境界: 非表示属性を row_hidden に反映 ---
            // セルの中の表の行とセルは数えない（中の文字は外側のセルのものとする）
            "table-row" if self.table_depth > 0 && self.cell_depth == 0 => {
                self.row.table_row = self.row.table_row.saturating_add(1);
                self.row.table_col = 0;
                self.row.row_repeated = 1;
                self.row.row_hidden = false;
                if self.criteria.skip_strikethrough {
                    self.row.row_strike = self.styles.cell_strike(e, "default-cell-style-name");
                }
                for attr in e.attributes().flatten() {
                    match attr.key.local_name().as_ref() {
                        "number-rows-repeated" => self.row.row_repeated = repeat_count(&attr.value),
                        "visibility" => {
                            let v = attr_str(&attr.value);
                            self.row.row_hidden = v == "collapse" || v == "filter";
                        }
                        _ => {}
                    }
                }
            }
            // --- セル境界: 非表示判定を cell_hidden に反映 ---
            // 中の表のセルは、そのセル自身のスタイルだけを見る
            "table-cell" | "covered-table-cell" if self.cell_depth > 0 => {
                self.cell_depth += 1;
                if self.criteria.skip_strikethrough {
                    let struck = self.styles.cell_strike(e, "style-name");
                    self.strike.enter_cell(struck.unwrap_or(false));
                }
            }
            "table-cell" | "covered-table-cell" if self.table_depth > 0 => {
                self.row.table_col = self.row.table_col.saturating_add(1);
                self.cell_col_repeated = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "number-columns-repeated")
                    .map_or(1, |a| repeat_count(&a.value));
                self.cell_depth += 1;
                if self.outer_p_depth > 0 {
                    self.shape_paragraph = Some((
                        std::mem::take(&mut self.outer_p_depth),
                        std::mem::take(&mut self.outer_buf),
                    ));
                }
                if self.criteria.skip_strikethrough {
                    let struck = self.outer_cell_struck(e);
                    self.strike.enter_cell(struck);
                }
                self.cell_hidden = self.criteria.exclude_hidden
                    && (self.sheet_hidden
                        || self.row.row_hidden
                        || (self.table_depth == 1
                            && self.hidden_cols.contains(self.row.table_col)));
            }
            // --- コメント境界: inner の位置情報を確定 ---
            "annotation" if self.cell_depth > 0 || self.shapes_depth > 0 => {
                self.annotation_depth += 1;
                self.inner_col = self.row.table_col;
                self.inner_row = self.row.table_row;
                self.inner_sheet = self.sheet_name.clone();
            }
            // --- 段落開始: annotation 内は inner、セル内と図形内は outer ---
            "p" | "h" => {
                if self.annotation_depth > 0 {
                    if self.inner_p_depth == 0 {
                        self.inner_buf.clear();
                    }
                    self.inner_p_depth += 1;
                } else if self.cell_depth > 0 || self.shapes_depth > 0 {
                    if self.outer_p_depth == 0 {
                        self.outer_buf.clear();
                    }
                    self.outer_p_depth += 1;
                }
            }
            "s" | "tab" | "line-break"
                if (self.outer_p_depth > 0 || self.inner_p_depth > 0) && !self.strike.struck() =>
            {
                let target = if self.annotation_depth > 0 {
                    &mut self.inner_buf
                } else {
                    &mut self.outer_buf
                };
                super::push_whitespace(target, e);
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
        if self.strike.struck() {
            // skip
        } else if self.annotation_depth > 0 {
            // コメントの中の段落の外（作成者・日付）は、外側の段落に混ぜない
            if self.inner_p_depth > 0 {
                self.inner_buf.push_str(text);
            }
        } else if self.outer_p_depth > 0 {
            self.outer_buf.push_str(text);
        }
    }

    fn on_end(&mut self, e: &BytesEnd<'_>) {
        self.styles.on_end(e);
        self.strike.on_end(e);
        match e.local_name().as_ref() {
            "table" if self.table_depth > 0 => {
                self.table_depth -= 1;
                if self.table_depth > 0 && self.cell_depth == 0 {
                    self.row = self.outer_rows.pop().unwrap_or_default();
                }
            }
            "shapes" if self.shapes_depth > 0 && self.cell_depth == 0 => self.shapes_depth -= 1,
            "table-cell" | "covered-table-cell" if self.cell_depth > 0 => {
                self.cell_depth -= 1;
                if self.cell_depth == 0 {
                    self.row.table_col = self
                        .row
                        .table_col
                        .saturating_add(self.cell_col_repeated - 1);
                    self.cell_col_repeated = 1;
                    if let Some((depth, buf)) = self.shape_paragraph.take() {
                        self.outer_p_depth = depth;
                        self.outer_buf = buf;
                    }
                }
            }
            // 繰り返し行のヒットは最初の行の番号で出し、行を抜けるときに残りを進める
            "table-row" if self.table_depth > 0 && self.cell_depth == 0 => {
                self.row.table_row = self.row.table_row.saturating_add(self.row.row_repeated - 1);
                self.row.row_repeated = 1;
                self.row.row_strike = None;
            }
            "annotation" if self.annotation_depth > 0 => self.annotation_depth -= 1,
            "p" | "h" => {
                if self.annotation_depth > 0 && self.inner_p_depth > 0 {
                    self.inner_p_depth -= 1;
                    if self.inner_p_depth == 0 {
                        self.push_paragraph(true);
                    }
                } else if self.outer_p_depth > 0 {
                    self.outer_p_depth -= 1;
                    if self.outer_p_depth == 0 {
                        self.push_paragraph(false);
                    }
                }
            }
            _ => {}
        }
    }
}

/// content.xml を解析して、ヒットを `hits` に加える
pub(crate) fn collect_ods_hits(
    xml: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
    common_styles: &StyleMap,
    hits: &mut HitList,
) -> Result<(), Truncated<()>> {
    let mut handler = OdsXmlHandler::new(criteria, pattern, common_styles, hits);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, ())
}

/// [`collect_ods_hits`] の結果を `Vec` で受け取る（ユニットテスト用）
#[cfg(test)]
pub(crate) fn parse_ods_xml(
    xml: &str,
    criteria: &SearchCriteria,
    pattern: &Regex,
    common_styles: &StyleMap,
) -> Result<Vec<MatchResult>, Truncated<Vec<MatchResult>>> {
    let mut hits = HitList::new(Path::new(""), MAX_HIT_BYTES);
    let r = collect_ods_hits(xml, criteria, pattern, common_styles, &mut hits);
    crate::xml_util::map_partial(r, |()| hits.into_results(Vec::new()).0)
}

pub(crate) struct OdsParser;

impl crate::parser_registry::FileSearcher for OdsParser {
    fn extensions(&self) -> &[&'static str] {
        &["ods"]
    }
    fn format(&self) -> crate::file_format::FileFormat {
        crate::file_format::FileFormat::Excel
    }
    fn search_with_warnings(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<(Vec<crate::result::MatchResult>, Vec<String>), String> {
        search_ods_file_with_warnings(path, criteria, pattern)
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
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:spreadsheet>
      <table:table table:name="Sheet1">
        <table:table-row>
          <table:table-cell><text:p>Alpha</text:p></table:table-cell>
          <table:table-cell><text:p>Beta</text:p></table:table-cell>
        </table:table-row>
        <table:table-row>
          <table:table-cell>
            <text:p>WithComment</text:p>
            <office:annotation><text:p>AnnotationText</text:p></office:annotation>
          </table:table-cell>
        </table:table-row>
      </table:table>
      <table:table table:name="Sheet2">
        <table:table-row>
          <table:table-cell><text:p>Sheet2Cell</text:p></table:table-cell>
        </table:table-row>
      </table:table>
    </office:spreadsheet>
  </office:body>
</office:document-content>"#;

    #[test]
    fn ods_text_s_count_is_capped_in_cell_and_comment() {
        let xml = r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:spreadsheet><table:table table:name="S"><table:table-row><table:table-cell><text:p>head<text:s text:c="150"/>tail</text:p><office:annotation><text:p>note<text:s text:c="150"/>end</text:p></office:annotation></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#;
        let pattern = build_pattern("head|note", true, false, false).unwrap();
        let results = parse_ods_xml(xml, &make_criteria(), &pattern, &Default::default()).unwrap();
        let values: Vec<&str> = results.iter().map(|r| r.full_value.as_str()).collect();
        let cell = format!("head{}tail", " ".repeat(100));
        let comment = format!("note{}end", " ".repeat(100));
        assert_eq!(values.len(), 2, "{values:?}");
        assert!(values.contains(&cell.as_str()), "セル本文: {values:?}");
        assert!(values.contains(&comment.as_str()), "コメント: {values:?}");
    }

    #[test]
    fn ods_text_s_in_struck_span_is_skipped() {
        let xml = r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:spreadsheet><table:table table:name="S"><table:table-row><table:table-cell><text:p>head<text:span text:style-name="T1">x<text:s text:c="3"/></text:span>tail</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#;
        let criteria = SearchCriteria {
            skip_strikethrough: true,
            ..make_criteria()
        };
        let styles = StyleMap::struck(&["T1"]);
        let pattern = build_pattern("head", true, false, false).unwrap();
        let results = parse_ods_xml(xml, &criteria, &pattern, &styles).unwrap();
        assert_eq!(results.len(), 1, "{results:?}");
        assert_eq!(results[0].full_value, "headtail");
    }

    #[test]
    fn ods_cell_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("Alpha", false, false, false).unwrap();
        let results = parse_ods_xml(SAMPLE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.iter().any(|r| r.sheet_or_section == "Sheet1"
                && r.item_type == ItemType::Cell
                && r.location == "A1"),
            "Sheet1!A1 がヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn ods_annotation_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("Annotation", false, false, false).unwrap();
        let results = parse_ods_xml(SAMPLE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.iter().any(|r| r.item_type == ItemType::Comment),
            "コメントがヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn ods_second_sheet_matched() {
        let criteria = make_criteria();
        let pattern = build_pattern("Sheet2Cell", false, false, false).unwrap();
        let results = parse_ods_xml(SAMPLE_XML, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.iter().any(|r| r.sheet_or_section == "Sheet2"),
            "Sheet2 がヒットするはず: {:?}",
            results
        );
    }

    #[test]
    fn ods_entity_ref_kept_in_cell_text() {
        // XML 実体参照（&amp;）がセルテキストから欠落しないこと。
        let xml = r#"<?xml version="1.0"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body><office:spreadsheet>
    <table:table table:name="Sheet1">
      <table:table-row>
        <table:table-cell><text:p>R&amp;D Division</text:p></table:table-cell>
      </table:table-row>
    </table:table>
  </office:spreadsheet></office:body>
</office:document-content>"#;
        let criteria = make_criteria();
        let pattern = build_pattern("R&D", false, false, false).unwrap();
        let results = parse_ods_xml(xml, &criteria, &pattern, &Default::default()).unwrap();
        assert!(
            results.iter().any(|r| r.full_value.contains("R&D")),
            "実体参照 &amp; が復元され R&D がヒットするはず: {:?}",
            results
        );
    }

    /// ヒットを (シート名, セル番地, 本文) で返す
    fn cells(body: &str, criteria: &SearchCriteria) -> Vec<(String, String, String)> {
        let xml = format!(
            r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"><office:body><office:spreadsheet>{body}</office:spreadsheet></office:body></office:document-content>"#
        );
        let pattern = build_pattern("KEY", false, false, false).unwrap();
        parse_ods_xml(&xml, criteria, &pattern, &StyleMap::struck(&["Del"]))
            .unwrap()
            .into_iter()
            .map(|r| (r.sheet_or_section, r.location, r.full_value))
            .collect()
    }

    fn cell(text: &str) -> String {
        format!("<table:table-cell><text:p>{text}</text:p></table:table-cell>")
    }

    fn found(list: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
        list.iter()
            .map(|&(s, l, v)| (s.to_string(), l.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn ods_hidden_columns_and_rows_are_excluded_only_when_requested() {
        // 列は A: 表示、B・C: collapse、D: filter、E: 表示
        let columns = r#"<table:table-column/><table:table-column table:number-columns-repeated="2" table:visibility="collapse"/><table:table-column table:visibility="filter"/><table:table-column/>"#;
        let row = |attrs: &str, cells: String| {
            format!("<table:table-row{attrs}>{cells}</table:table-row>")
        };
        let all: String = ["KEYa", "KEYb", "KEYc", "KEYd", "KEYe"].map(cell).concat();
        let body = format!(
            r#"<table:table table:name="S">{columns}{}{}{}{}</table:table><table:table table:name="T">{}</table:table>"#,
            row("", all),
            row(r#" table:visibility="filter""#, cell("KEYf")),
            row(r#" table:visibility="collapse""#, cell("KEYg")),
            // 空のセル（単独と繰り返し）の後ろにある、見えている列のセル
            row(
                "",
                format!(
                    r#"<table:table-cell/><table:table-cell table:number-columns-repeated="3"/>{}"#,
                    cell("KEYh")
                )
            ),
            // 次のシートには非表示の列の指定が持ち越されない
            row("", format!("<table:table-cell/>{}", cell("KEYi"))),
        );

        let exclude = SearchCriteria {
            exclude_hidden: true,
            ..make_criteria()
        };
        assert_eq!(
            cells(&body, &exclude),
            found(&[
                ("S", "A1", "KEYa"),
                ("S", "E1", "KEYe"),
                ("S", "E4", "KEYh"),
                ("T", "B1", "KEYi"),
            ])
        );
        assert_eq!(
            cells(&body, &make_criteria()),
            found(&[
                ("S", "A1", "KEYa"),
                ("S", "B1", "KEYb"),
                ("S", "C1", "KEYc"),
                ("S", "D1", "KEYd"),
                ("S", "E1", "KEYe"),
                ("S", "A2", "KEYf"),
                ("S", "A3", "KEYg"),
                ("S", "E4", "KEYh"),
                ("T", "B1", "KEYi"),
            ])
        );
    }

    #[test]
    fn ods_columns_of_subtable_do_not_hide_outer_columns() {
        let subtable = r#"<table:table-cell><table:table><table:table-column table:visibility="collapse"/></table:table></table:table-cell>"#;
        let body = format!(
            r#"<table:table table:name="S"><table:table-column table:number-columns-repeated="2"/><table:table-row>{subtable}{}{}</table:table-row></table:table>"#,
            cell("KEYb"),
            cell("KEYc"),
        );
        let exclude = SearchCriteria {
            exclude_hidden: true,
            ..make_criteria()
        };
        assert_eq!(
            cells(&body, &exclude),
            found(&[("S", "B1", "KEYb"), ("S", "C1", "KEYc")])
        );
    }

    /// セルの終了で cell_depth が戻らないと、後のシートの図形の段落がセルとして出る
    #[test]
    fn ods_paragraph_outside_cells_is_not_reported_as_cell() {
        let body = format!(
            r#"<table:table table:name="S"><table:table-row>{}</table:table-row></table:table><table:table table:name="T"><table:shapes><draw:frame><draw:text-box><text:p>KEYshape</text:p></draw:text-box></draw:frame></table:shapes></table:table>"#,
            cell("KEYa")
        );
        assert_eq!(
            cells(&body, &make_criteria()),
            found(&[("S", "A1", "KEYa"), ("T", "図形", "KEYshape")])
        );
    }

    /// 見出しも段落と同じく、セルとコメントの文字として読む
    #[test]
    fn ods_headings_in_cell_and_comment_are_searched() {
        let body = r#"<table:table table:name="S"><table:table-row><table:table-cell><office:annotation><text:h>KEYnote</text:h></office:annotation><text:h>KEYhead<text:s/>x</text:h><text:p>KEYp</text:p></table:table-cell></table:table-row></table:table>"#;
        assert_eq!(
            cells(body, &make_criteria()),
            found(&[
                ("S", "A1", "KEYnote"),
                ("S", "A1", "KEYhead x"),
                ("S", "A1", "KEYp")
            ])
        );
    }

    /// シートの図形の中の表に行があっても、シートの行の番号と列の定義は変わらない
    #[test]
    fn ods_rows_of_table_in_shape_do_not_shift_the_sheet() {
        let shape = |inner: &str| {
            format!(
                "<table:shapes><draw:frame><table:table>{inner}</table:table></draw:frame></table:shapes>"
            )
        };
        let hidden_row = |key: &str| {
            format!(
                r#"<table:table-row table:visibility="collapse">{}</table:table-row>"#,
                cell(key)
            )
        };
        let row = |cells: &str| format!("<table:table-row>{cells}</table:table-row>");
        let hidden_first = r#"<table:table-column table:visibility="collapse"/>"#;
        let inner = format!(
            r#"<table:table-row table:number-rows-repeated="3">{}</table:table-row>{}"#,
            cell("KEYshape"),
            hidden_row("KEYhiddenrow")
        );
        let body = format!(
            r#"<table:table table:name="S">{}{hidden_first}{}{}</table:table>"#,
            shape(&inner),
            row(&(cell("KEYa") + &cell("KEYb"))),
            row(&(cell("KEYc") + &cell("KEYd"))),
        );
        let exclude = SearchCriteria {
            exclude_hidden: true,
            ..make_criteria()
        };
        assert_eq!(
            cells(&body, &exclude),
            found(&[
                ("S", "図形", "KEYshape"),
                ("S", "B1", "KEYb"),
                ("S", "B2", "KEYd")
            ])
        );
        assert_eq!(
            cells(&body, &make_criteria()),
            found(&[
                ("S", "図形", "KEYshape"),
                ("S", "図形", "KEYhiddenrow"),
                ("S", "A1", "KEYa"),
                ("S", "B1", "KEYb"),
                ("S", "A2", "KEYc"),
                ("S", "B2", "KEYd")
            ])
        );
        // 図形の中の表に、さらに図形の中の表がある。内側を読んだ後は、それぞれの行の続きから数える
        let nested = shape(&(shape(&row(&cell("KEYinner"))) + &row(&cell("KEYouter"))));
        let body = format!(
            r#"<table:table table:name="S">{nested}{}</table:table>"#,
            row(&cell("KEYsheet"))
        );
        assert_eq!(
            cells(&body, &make_criteria()),
            found(&[
                ("S", "図形", "KEYinner"),
                ("S", "図形", "KEYouter"),
                ("S", "A1", "KEYsheet")
            ])
        );
        // シートの列の定義が図形より前にあっても、図形の中の表のセルには使わない
        let body = format!(
            r#"<table:table table:name="S">{hidden_first}{}</table:table>"#,
            shape(&row(&cell("KEYshape")))
        );
        assert_eq!(cells(&body, &exclude), found(&[("S", "図形", "KEYshape")]));
    }

    /// セルの中の表の行は、外側の繰り返し行の番号を進めない
    #[test]
    fn ods_rows_of_subtable_do_not_advance_the_outer_row() {
        let subtable = format!(
            "<table:table-cell><table:table><table:table-row>{}</table:table-row></table:table></table:table-cell>",
            cell("KEYsub")
        );
        let body = format!(
            r#"<table:table table:name="S"><table:table-row table:number-rows-repeated="3">{subtable}{}</table:table-row><table:table-row>{}</table:table-row></table:table>"#,
            cell("KEYb"),
            cell("KEYc")
        );
        assert_eq!(
            cells(&body, &make_criteria()),
            found(&[
                ("S", "A1", "KEYsub"),
                ("S", "B1", "KEYb"),
                ("S", "A4", "KEYc")
            ])
        );
    }

    /// セルの外のコメント（図形に付いたもの）の後ろのセルも読む
    #[test]
    fn ods_annotation_outside_cells_does_not_break_following_cells() {
        let body = format!(
            r#"<table:table table:name="S"><table:shapes><office:annotation><text:p>KEYnote</text:p></office:annotation></table:shapes><table:table-row>{}</table:table-row></table:table>"#,
            cell("KEYa")
        );
        assert_eq!(
            cells(&body, &make_criteria()),
            found(&[("S", "図形", "KEYnote"), ("S", "A1", "KEYa")])
        );
    }

    #[test]
    fn ods_line_breaks_separate_the_text_around_them() {
        let p = r#"<text:p>KEY上<text:line-break/><text:span text:style-name="Del">x<text:line-break/></text:span>下</text:p>"#;
        let body = format!(
            r#"<table:table table:name="S"><table:shapes><draw:rect>{p}</draw:rect></table:shapes><table:table-row><table:table-cell><office:annotation>{p}</office:annotation>{p}</table:table-cell></table:table-row></table:table>"#
        );
        let skip = SearchCriteria {
            skip_strikethrough: true,
            ..make_criteria()
        };
        for (criteria, value) in [(make_criteria(), "KEY上\nx\n下"), (skip, "KEY上\n下")] {
            assert_eq!(
                cells(&body, &criteria),
                found(&[("S", "図形", value), ("S", "A1", value), ("S", "A1", value)])
            );
        }
    }

    /// シートに直接置いた図形の文字を、シート名と「図形」を場所にして返す
    #[test]
    fn ods_text_of_sheet_shapes_is_searched() {
        let sheet = |name: &str, inner: &str| {
            format!(r#"<table:table table:name="{name}">{inner}</table:table>"#)
        };
        let row = |key: &str| format!("<table:table-row>{}</table:table-row>", cell(key));
        let shapes = "<table:shapes>\
             <draw:frame draw:name=\"n\"><draw:text-box><text:p>KEYbox</text:p><text:h>KEYhead</text:h></draw:text-box><svg:title>KEYtitle</svg:title></draw:frame>\
             <draw:custom-shape><text:list><text:list-item><text:p>KEY<text:span>cus</text:span><text:s/>tom</text:p></text:list-item></text:list></draw:custom-shape>\
             <draw:g><draw:rect><text:p>KEYrect<text:tab/>t</text:p></draw:rect></draw:g>\
             </table:shapes>";
        let body = sheet("S1", &(shapes.to_string() + &row("KEYa"))) + &sheet("S2", &row("KEYb"));
        assert_eq!(
            cells(&body, &make_criteria()),
            found(&[
                ("S1", "図形", "KEYbox"),
                ("S1", "図形", "KEYhead"),
                ("S1", "図形", "KEYcus tom"),
                ("S1", "図形", "KEYrect\tt"),
                ("S1", "A1", "KEYa"),
                ("S2", "A1", "KEYb")
            ])
        );
        let pattern = build_pattern("KEY", false, false, false).unwrap();
        let types: Vec<_> = parse_ods_xml(&body, &make_criteria(), &pattern, &Default::default())
            .unwrap()
            .into_iter()
            .map(|r| r.item_type)
            .collect();
        assert_eq!(types[..4], vec![ItemType::DrawingTextBox; 4]);
        assert_eq!(types[4..], [ItemType::Cell, ItemType::Cell]);
    }

    /// 図形の除外はシートの非表示だけで決まり、直前に読んだセルの非表示を引きずらない。
    /// セルに固定した図形の文字は、そのセルのものとする
    #[test]
    fn ods_sheet_shapes_follow_only_the_sheet_visibility() {
        let shape = |key: &str| {
            format!("<table:shapes><draw:rect><text:p>{key}</text:p></draw:rect></table:shapes>")
        };
        let hidden_row = format!(
            r#"<table:table-row table:visibility="collapse">{}</table:table-row>"#,
            cell("KEYhidden")
        );
        let anchored = "<table:table-row><table:table-cell><draw:rect><text:p>KEYanchored</text:p></draw:rect></table:table-cell></table:table-row>";
        let body = format!(
            r#"<table:table table:name="S1">{}{hidden_row}{}{anchored}</table:table>"#,
            shape("KEYfirst"),
            shape("KEYlast"),
        );
        let exclude = SearchCriteria {
            exclude_hidden: true,
            ..make_criteria()
        };
        assert_eq!(
            cells(&body, &exclude),
            found(&[
                ("S1", "図形", "KEYfirst"),
                ("S1", "図形", "KEYlast"),
                ("S1", "A2", "KEYanchored")
            ])
        );
    }

    /// セルの中の表が持つ図形は、外側のセルのものとする。シートの外の図形と、図形とセルの外の文字は読まない
    #[test]
    fn ods_shapes_in_cells_and_text_outside_shapes() {
        let shapes = |key: &str| {
            format!("<table:shapes><draw:rect><text:p>{key}</text:p></draw:rect></table:shapes>")
        };
        let note = "<office:annotation><text:p>KEYnote</text:p></office:annotation>";
        let body = format!(
            r#"{}<table:table table:name="S">{note}<text:p>KEYstray</text:p><table:table-row><table:table-cell><table:table>{}</table:table></table:table-cell>{}</table:table-row></table:table>"#,
            shapes("KEYbefore"),
            shapes("KEYsub"),
            cell("KEYb"),
        );
        assert_eq!(
            cells(&body, &make_criteria()),
            found(&[("S", "A1", "KEYsub"), ("S", "B1", "KEYb")])
        );
    }

    /// 図形の段落の中に表があっても、セルごとに分け、非表示の行を除外する。段落の残りの文字も失わない
    #[test]
    fn ods_table_in_shape_paragraph_is_split_into_cells() {
        let body = format!(
            r#"<table:table table:name="S"><table:shapes><draw:frame><draw:text-box><text:p>KEY前<draw:frame><table:table><table:table-row>{}{}</table:table-row><table:table-row table:visibility="collapse">{}</table:table-row></table:table></draw:frame>後</text:p></draw:text-box></draw:frame></table:shapes></table:table>"#,
            cell("KEY1"),
            cell("KEY2"),
            cell("KEYhidden")
        );
        let exclude = SearchCriteria {
            exclude_hidden: true,
            ..make_criteria()
        };
        let all = found(&[
            ("S", "図形", "KEY1"),
            ("S", "図形", "KEY2"),
            ("S", "図形", "KEYhidden"),
            ("S", "図形", "KEY前後"),
        ]);
        assert_eq!(cells(&body, &make_criteria()), all);
        let mut visible = all;
        visible.remove(2);
        assert_eq!(cells(&body, &exclude), visible);
    }

    /// 図形の文字に付いたコメントの作成者と日付は、図形の文字に混ぜない
    #[test]
    fn ods_comment_in_shape_text_is_separated() {
        let body = r#"<table:table table:name="S"><table:shapes><draw:rect><text:p>KEY前<office:annotation><dc:creator>KEYwho</dc:creator><text:p>KEYnote</text:p></office:annotation>後</text:p></draw:rect></table:shapes></table:table>"#;
        assert_eq!(
            cells(body, &make_criteria()),
            found(&[("S", "図形", "KEYnote"), ("S", "図形", "KEY前後")])
        );
    }

    #[test]
    fn ods_long_sheet_names_are_shortened_only_in_the_sheet_column() {
        let long = format!("{}KEY{}", "あ".repeat(500), "い".repeat(500));
        let label = format!("{}…{}", "あ".repeat(127), "い".repeat(127));
        let body = format!(
            r#"<table:table table:name="{long}"><table:table-row>{}</table:table-row></table:table>"#,
            cell("KEY1")
        );
        assert_eq!(
            cells(&body, &make_criteria()),
            found(&[(&label, "(シート名)", &long), (&label, "A1", "KEY1")])
        );
    }

    /// シート名も検索する。名前のないシートと、図形やセルの中の表の名前は対象にしない
    #[test]
    fn ods_sheet_names_are_searched() {
        let inner = r#"<table:table table:name="KEYinner"/>"#;
        let body = format!(
            r#"<table:table table:name="KEY&amp;1"><table:shapes><draw:frame>{inner}</draw:frame></table:shapes><table:table-row><table:table-cell>{inner}</table:table-cell></table:table-row></table:table><table:table/><table:table table:name="other"/>"#
        );
        let pattern = build_pattern("KEY", false, false, false).unwrap();
        let results =
            parse_ods_xml(&body, &make_criteria(), &pattern, &Default::default()).unwrap();
        assert_eq!(results.len(), 1, "{results:?}");
        assert_eq!(results[0].item_type, ItemType::SheetName);
        assert_eq!(results[0].sheet_or_section, "KEY&1");
        assert_eq!(results[0].location, "(シート名)");
        assert_eq!(results[0].full_value, "KEY&1");
    }

    /// 「非表示を除く」で外すシート名は、非表示のシートのものだけ
    #[test]
    fn ods_names_of_hidden_sheets_are_excluded_only_when_requested() {
        let xml = r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"><office:automatic-styles><style:style style:name="ta1" style:family="table"><style:table-properties table:display="false"/></style:style></office:automatic-styles><office:body><office:spreadsheet><table:table table:name="KEYshown"/><table:table table:name="KEYhidden" table:style-name="ta1"/></office:spreadsheet></office:body></office:document-content>"#;
        let names = |criteria: &SearchCriteria| -> Vec<String> {
            let pattern = build_pattern("KEY", false, false, false).unwrap();
            parse_ods_xml(xml, criteria, &pattern, &Default::default())
                .unwrap()
                .into_iter()
                .map(|r| r.full_value)
                .collect()
        };
        assert_eq!(names(&make_criteria()), ["KEYshown", "KEYhidden"]);
        let exclude = SearchCriteria {
            exclude_hidden: true,
            ..make_criteria()
        };
        assert_eq!(names(&exclude), ["KEYshown"]);
    }

    /// LibreOffice が外部参照の控えとして書く、画面に出ない表の名前は対象にしない
    #[test]
    fn ods_names_of_external_reference_caches_are_not_searched() {
        let names = |name: &str| {
            let body = format!(r#"<table:table table:name="{name}"/>"#);
            let pattern = build_pattern("KEY", false, false, false).unwrap();
            parse_ods_xml(&body, &make_criteria(), &pattern, &Default::default())
                .unwrap()
                .len()
        };
        for cache in [
            "'file:///C:/KEY/b.ods'#KEY1",
            "'file:///C:/KEY's.ods'#KEY 1#2",
            "'https://example.com/KEY.ods'#1",
        ] {
            assert_eq!(names(cache), 0, "{cache}");
        }
        // 表示用に切ると `'#` が無くなる長い名前でも、元の名前で判定する
        let long = "a".repeat(300);
        assert_eq!(names(&format!("'file:///C:/{long}/b.ods'#KEY{long}")), 0);
        // LibreOffice が普通のシートとして読む名前
        for sheet in [
            "'KEY'#1",
            "file:///KEY'#1",
            "'file:///KEY#1",
            "'file:///KEY#1'#2",
            "'file:///KEY'#",
            "'file:///KEY'",
        ] {
            assert_eq!(names(sheet), 1, "{sheet}");
        }
    }

    /// 隣り合う列を大量に並べても、溜める範囲は増えない
    #[test]
    fn ods_adjacent_columns_are_kept_as_one_range() {
        let mut ranges = ColumnRanges::default();
        for (min, max) in [(1, 1), (2, 4), (5, 5), (7, 8)] {
            ranges.push(min, max);
        }
        assert_eq!(ranges.0, [(1, 5), (7, 8)]);
        let inside: Vec<usize> = (0..10).filter(|&col| ranges.contains(col)).collect();
        assert_eq!(inside, [1, 2, 3, 4, 5, 7, 8]);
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
        let path = dir.path().join("test.ods");
        crate::hits::testing::write_zip(
            &path,
            &[(
                "content.xml",
                r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"><office:body><office:spreadsheet><table:table table:name="hit-sheet"><table:table-row><table:table-cell><text:p>hit-one</text:p></table:table-cell><table:table-cell><text:p>hit-two</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#,
            )],
        );
        let pattern = regex::Regex::new("hit-").unwrap();
        assert_cut_after(2, |limit| {
            search_ods_with_limit(&path, &SearchCriteria::default(), &pattern, limit).unwrap()
        });
    }
}
