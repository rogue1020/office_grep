use quick_xml::events::{BytesEnd, BytesStart};
use regex::Regex;
use std::path::Path;
use zip::ZipArchive;

use crate::criteria::SearchCriteria;
use crate::matcher::{MATCH_CONTEXT_CHARS, highlight_match};
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{
    RunFilter, TextBuffer, WmlRunState, XmlParseHandler, collect_attr_values, collect_tag_texts,
    extract_chart_texts, extract_diagram_texts, run_xml_loop,
};
use crate::zip_util::{
    PartFailures, make_rels_path, normalize_zip_path, parse_rels, read_doc_props, zip_names,
};

// 状態遷移:
// <w:tbl>        → in_table をインクリメント（ネスト対応）。0を超える間は
//                  <w:p> を段落として扱わない（extract_table_cells 側の責務）
// <w:p>          → in_table==0 のときのみ in_para=true, para_buf.clear()
//   <w:br>/<w:cr> → para_buf に "\n" を追加
//   <w:r>/<w:t>  → WmlRunState が管理（in_t, run_strike）
//   text          → run.in_t のとき WmlRunState に蓄積
// </w:p>         → in_table==0 のとき para_buf を paragraphs に push して in_para=false
// </w:tbl>       → in_table をデクリメント
struct ParagraphHandler {
    paragraphs: Vec<String>,
    in_para: bool,
    in_table: usize,
    run: WmlRunState,
    para_buf: TextBuffer,
}

impl XmlParseHandler for ParagraphHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "tbl" => {
                self.in_table += 1;
            }
            "p" if self.in_table == 0 => {
                self.in_para = true;
                self.para_buf.clear();
            }
            "br" | "cr" if self.in_para => {
                self.para_buf.push("\n");
            }
            _ => {
                self.run.on_start(e, self.in_para);
            }
        }
    }
    fn on_empty(&mut self, e: &BytesStart<'_>) {
        self.on_start(e);
    }
    fn on_text(&mut self, text: &str) {
        if self.run.in_t {
            self.run.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "tbl" => {
                self.in_table = self.in_table.saturating_sub(1);
            }
            "p" if self.in_table == 0 => {
                self.in_para = false;
                if let Some(s) = self.para_buf.take() {
                    self.paragraphs.push(s);
                }
            }
            _ => {
                if let Some(t) = self.run.on_end(e) {
                    self.para_buf.push(&t);
                }
            }
        }
    }
}

/// Word document XML から段落テキストを抽出する
/// <w:p> 単位で <w:t> を run-level で連結して返す
/// `filter` に該当する run（取り消し線・隠し文字）のテキストは除外する
pub fn extract_paragraphs(xml: &str, filter: RunFilter) -> Vec<String> {
    let mut handler = ParagraphHandler {
        paragraphs: Vec::new(),
        in_para: false,
        in_table: 0,
        run: WmlRunState::new(filter),
        para_buf: TextBuffer::default(),
    };
    run_xml_loop(xml, &mut handler);
    handler.paragraphs
}

// 状態遷移:
// <w:tbl>        → in_table をインクリメント（ネスト対応）
//                  最外のとき row_idx=0
//                  ネスト（in_table>0 だった場合）のときは row_idx/col_idx/
//                  in_row/in_cell/cell_buf を frames に退避し、ネストした表
//                  自身の行/列カウンターとしてリセットする
//   <w:tr>       → in_row=true, col_idx=0
//     <w:tc>     → in_cell=true, cell_buf.clear()
//       <w:r>/<w:t> → WmlRunState が管理
//       text      → run.in_t のとき WmlRunState に蓄積
//     </w:tc>    → results に (table_idx, row_idx, col_idx, text) を push, col_idx++
//   </w:tr>      → in_row=false, row_idx++
// </w:tbl>       → in_table をデクリメント、0 になったとき table_idx++
//                  frames が残っていればポップして外側の行/列カウンターを復元する
//                  （ネストした表を抜けた後も外側セルのテキスト収集を継続するため）
struct TableCellFrame {
    row_idx: usize,
    col_idx: usize,
    in_row: bool,
    in_cell: bool,
    cell_buf: TextBuffer,
}

struct TableCellHandler {
    results: Vec<(usize, usize, usize, String)>,
    table_idx: usize,
    row_idx: usize,
    col_idx: usize,
    in_table: usize,
    in_row: bool,
    in_cell: bool,
    run: WmlRunState,
    cell_buf: TextBuffer,
    frames: Vec<TableCellFrame>,
}

impl XmlParseHandler for TableCellHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            // --- テーブル境界 ---
            "tbl" => {
                if self.in_table == 0 {
                    self.row_idx = 0;
                } else {
                    // ネストした表に入る: 外側セルの行/列カウンターと
                    // 蓄積中テキストを退避し、ネストした表自身のカウンターとして
                    // ゼロから開始する
                    self.frames.push(TableCellFrame {
                        row_idx: self.row_idx,
                        col_idx: self.col_idx,
                        in_row: self.in_row,
                        in_cell: self.in_cell,
                        cell_buf: std::mem::take(&mut self.cell_buf),
                    });
                    self.row_idx = 0;
                    self.col_idx = 0;
                    self.in_row = false;
                    self.in_cell = false;
                }
                self.in_table += 1;
            }
            // --- 行境界 ---
            "tr" if self.in_table > 0 => {
                self.in_row = true;
                self.col_idx = 0;
            }
            // --- セル境界 ---
            "tc" if self.in_row => {
                self.in_cell = true;
                self.cell_buf.clear();
            }
            // --- テキスト収集（run レベルは WmlRunState に委譲）---
            _ => {
                self.run.on_start(e, self.in_cell);
            }
        }
    }
    fn on_empty(&mut self, e: &BytesStart<'_>) {
        self.on_start(e);
    }
    fn on_text(&mut self, text: &str) {
        if self.run.in_t {
            self.run.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            // --- セル確定: results に追記して列カウンターを進める ---
            "tc" if self.in_row => {
                self.in_cell = false;
                if let Some(s) = self.cell_buf.take() {
                    self.results
                        .push((self.table_idx, self.row_idx, self.col_idx, s));
                }
                self.col_idx += 1;
            }
            // --- 行終了: 行カウンターをインクリメント ---
            "tr" if self.in_table > 0 => {
                self.in_row = false;
                self.row_idx += 1;
            }
            // --- テーブル終了: 最外のとき table_idx++ ---
            "tbl" => {
                self.in_table -= 1;
                if self.in_table == 0 {
                    self.table_idx += 1;
                }
                // ネストした表から抜けた場合、外側セルの行/列カウンターと
                // 蓄積中テキストを復元する
                if let Some(frame) = self.frames.pop() {
                    self.row_idx = frame.row_idx;
                    self.col_idx = frame.col_idx;
                    self.in_row = frame.in_row;
                    self.in_cell = frame.in_cell;
                    self.cell_buf = frame.cell_buf;
                }
            }
            // --- テキスト収集（run レベルは WmlRunState に委譲）---
            _ => {
                if let Some(t) = self.run.on_end(e) {
                    self.cell_buf.push(&t);
                }
            }
        }
    }
}

/// Word document XML から表セルテキストを抽出する
/// Vec<(table_idx, row_idx, col_idx, text)>
pub fn extract_table_cells(xml: &str, filter: RunFilter) -> Vec<(usize, usize, usize, String)> {
    let mut handler = TableCellHandler {
        results: Vec::new(),
        table_idx: 0,
        row_idx: 0,
        col_idx: 0,
        in_table: 0,
        in_row: false,
        in_cell: false,
        run: WmlRunState::new(filter),
        cell_buf: TextBuffer::default(),
        frames: Vec::new(),
    };
    run_xml_loop(xml, &mut handler);
    handler.results
}

// 状態遷移:
// <wps:txbx>     → in_txbx をインクリメント、txbx_buf.clear()
//   <w:r>/<w:t>  → WmlRunState が管理
//   text          → run.in_t のとき WmlRunState に蓄積
// </wps:txbx>    → in_txbx をデクリメント、txbx_buf を results に push
struct TextBoxHandler {
    results: Vec<String>,
    in_txbx: usize,
    run: WmlRunState,
    txbx_buf: TextBuffer,
}

impl XmlParseHandler for TextBoxHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "txbx" => {
                self.in_txbx += 1;
                self.txbx_buf.clear();
            }
            _ => {
                self.run.on_start(e, self.in_txbx > 0);
            }
        }
    }
    fn on_empty(&mut self, e: &BytesStart<'_>) {
        self.on_start(e);
    }
    fn on_text(&mut self, text: &str) {
        if self.run.in_t {
            self.run.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "txbx" => {
                self.in_txbx -= 1;
                if let Some(s) = self.txbx_buf.take() {
                    self.results.push(s);
                }
            }
            _ => {
                if let Some(t) = self.run.on_end(e) {
                    self.txbx_buf.push(&t);
                }
            }
        }
    }
}

/// テキストボックス (<wps:txbx> 内の <w:t>) を抽出する
/// `filter` に該当する run（取り消し線・隠し文字）のテキストは除外する
fn extract_textboxes(xml: &str, filter: RunFilter) -> Vec<String> {
    let mut handler = TextBoxHandler {
        results: Vec::new(),
        in_txbx: 0,
        run: WmlRunState::new(filter),
        txbx_buf: TextBuffer::default(),
    };
    run_xml_loop(xml, &mut handler);
    handler.results
}

// 状態遷移:
// <w:comment>    → in_comment=true, comment_buf.clear()
//   <w:t>        → in_t=true, t_buf.clear()
//   text          → in_t のとき t_buf に蓄積
//   </w:t>       → in_t=false, comment_buf に t_buf を push
// </w:comment>   → in_comment=false, results に text を push
struct CommentHandler {
    results: Vec<String>,
    in_comment: bool,
    in_t: bool,
    t_buf: String,
    comment_buf: TextBuffer,
}

impl XmlParseHandler for CommentHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "comment" => {
                self.in_comment = true;
                self.comment_buf.clear();
            }
            "t" if self.in_comment => {
                self.in_t = true;
                self.t_buf.clear();
            }
            _ => {}
        }
    }
    fn on_empty(&mut self, e: &BytesStart<'_>) {
        self.on_start(e);
    }
    fn on_text(&mut self, text: &str) {
        if self.in_t {
            self.t_buf.push_str(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "t" => {
                self.in_t = false;
                self.comment_buf.push(&self.t_buf);
            }
            "comment" => {
                self.in_comment = false;
                if let Some(s) = self.comment_buf.take() {
                    self.results.push(s);
                }
            }
            _ => {}
        }
    }
}

/// comments.xml からコメントを抽出する
/// 戻り値: Vec<text>（作成者 w:author は意図的に非対応。Office 側のユーザー名設定に依存し信頼できないため）
fn extract_comments(xml: &str) -> Vec<String> {
    let mut handler = CommentHandler {
        results: Vec::new(),
        in_comment: false,
        in_t: false,
        t_buf: String::new(),
        comment_buf: TextBuffer::default(),
    };
    run_xml_loop(xml, &mut handler);
    handler.results
}

// 状態遷移:
// <w:del>        → in_del=true, del_buf.clear()
//   <w:delText>  → in_del_text=true, t_buf.clear()
//   text          → in_del_text のとき t_buf に蓄積
//   </w:delText> → in_del_text=false, del_buf に t_buf を push
// </w:del>       → in_del=false, del_buf を results に push
struct TrackedDeletionHandler {
    results: Vec<String>,
    in_del: bool,
    in_del_text: bool,
    del_buf: TextBuffer,
    t_buf: String,
}

impl XmlParseHandler for TrackedDeletionHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "del" => {
                self.in_del = true;
                self.del_buf.clear();
            }
            "delText" if self.in_del => {
                self.in_del_text = true;
                self.t_buf.clear();
            }
            _ => {}
        }
    }
    fn on_empty(&mut self, _e: &BytesStart<'_>) {}
    fn on_text(&mut self, text: &str) {
        if self.in_del_text {
            self.t_buf.push_str(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "delText" => {
                self.in_del_text = false;
                self.del_buf.push(&self.t_buf);
            }
            "del" => {
                self.in_del = false;
                if let Some(s) = self.del_buf.take() {
                    self.results.push(s);
                }
            }
            _ => {}
        }
    }
}

/// 変更履歴の削除テキストを抽出する (w:del/w:delText)
fn extract_tracked_deletions(xml: &str) -> Vec<String> {
    let mut handler = TrackedDeletionHandler {
        results: Vec::new(),
        in_del: false,
        in_del_text: false,
        del_buf: TextBuffer::default(),
        t_buf: String::new(),
    };
    run_xml_loop(xml, &mut handler);
    handler.results
}

/// `w:instrText` のうち HYPERLINK/XE フィールドコードから引数
/// （URL・索引語）のみを抽出する。
/// TOC/PAGEREF/SEQ/REF 等の構造用フィールドコードは対象外
/// （実データ調査で無価値なノイズと確認済み。詳細は
/// `tests/integration/gif_realworld.rs::gif_smoke_docx_pagerefs_are_not_indexed_as_field_code` 参照）。
fn extract_field_code_texts(xml: &str) -> Vec<String> {
    collect_tag_texts(xml, "instrText")
        .iter()
        .filter_map(|instr| {
            let trimmed = instr.trim_start();
            let rest = trimmed
                .strip_prefix("HYPERLINK")
                .or_else(|| trimmed.strip_prefix("XE"))?;
            let start = rest.find('"')? + 1;
            let end = start + rest[start..].find('"')?;
            Some(rest[start..end].to_string())
        })
        .collect()
}

/// .docx / .docm / .dotx / .dotm ファイルを検索する
pub fn search_docx_file(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<Vec<MatchResult>, String> {
    search_docx_file_with_warnings(file_path, criteria, pattern).map(|(results, _)| results)
}

/// [`search_docx_file`] と同じ検索に加え、読めなかったパートの警告を返す
/// （[`PartFailures`]。`ARCHITECTURE.md` DP-PARSER-16）。
pub fn search_docx_file_with_warnings(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    let mut failures = PartFailures::default();
    let mut results = Vec::new();
    let fname = file_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let fp = file_path.to_string_lossy().into_owned();

    let file =
        std::fs::File::open(file_path).map_err(|e| format!("ファイルを開けませんでした: {}", e))?;
    let mut zf = ZipArchive::new(file).map_err(|e| format!("ZIP展開失敗: {}", e))?;

    let names = zip_names(&zf);
    let names_set: std::collections::HashSet<String> = names.into_iter().collect();

    let filter = RunFilter {
        skip_strikethrough: criteria.skip_strikethrough,
        exclude_hidden: criteria.exclude_hidden,
    };

    let mut add = |section: &str, location: &str, item_type: ItemType, text: &str| {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if let Some(h) =
            highlight_match(text, pattern, criteria.ignore_width(), MATCH_CONTEXT_CHARS)
        {
            results.push(MatchResult {
                file_path: fp.clone(),
                file_name: fname.clone(),
                sheet_or_section: section.to_string(),
                location: location.to_string(),
                item_type,
                highlighted: h,
                full_value: text.to_string(),
                matched_terms: Vec::new(),
            });
        }
    };

    // --- ドキュメントプロパティ ---
    for (field, value) in read_doc_props(&mut zf, &mut failures) {
        add("ドキュメントプロパティ", &field, ItemType::Property, &value);
    }

    // --- 本文 ---
    if let Some(doc_xml) = failures.read(&mut zf, "word/document.xml") {
        for (i, para) in extract_paragraphs(&doc_xml, filter).into_iter().enumerate() {
            add(
                "本文",
                &format!("段落{}", i + 1),
                ItemType::Paragraph,
                &para,
            );
        }
        for (t_idx, r_idx, c_idx, text) in extract_table_cells(&doc_xml, filter) {
            add(
                "本文",
                &format!("表{}[行{}列{}]", t_idx + 1, r_idx + 1, c_idx + 1),
                ItemType::TableCell,
                &text,
            );
        }
        for text in extract_textboxes(&doc_xml, filter) {
            add("本文", "テキストボックス", ItemType::TextBox, &text);
        }
        for text in extract_field_code_texts(&doc_xml) {
            add("本文", "フィールドコード", ItemType::FieldCode, &text);
        }
        for descr in collect_attr_values(&doc_xml, &["docPr"], "descr") {
            add("本文", "図形(代替テキスト)", ItemType::AltText, &descr);
        }
        for name in collect_attr_values(&doc_xml, &["docPr"], "name") {
            add("本文", "図形", ItemType::ShapeName, &name);
        }
        for (i, text) in extract_tracked_deletions(&doc_xml).into_iter().enumerate() {
            add(
                "変更履歴",
                &format!("削除[{}]", i + 1),
                ItemType::RevisionDeleted,
                &text,
            );
        }
    }

    // --- グラフ（word/document.xml の rels から辿る）---
    let doc_rels_path = make_rels_path("word/document.xml");
    if let Some(rels_xml) = failures.read(&mut zf, &doc_rels_path) {
        let rels = parse_rels(&rels_xml);
        for target in rels.values() {
            let target_lower = target.to_lowercase();
            // Target は部分一致で見るので、`flowchart.png` のような画像を拡張子で除く
            if target_lower.ends_with(".xml") && target_lower.contains("chart") {
                let chart_path = normalize_zip_path(&doc_rels_path, target);
                // S-5: 期待ディレクトリ外へのパスは拒否
                if !chart_path.starts_with("word/") {
                    continue;
                }
                if let Some(chart_xml) = failures.read(&mut zf, &chart_path) {
                    for text in extract_chart_texts(&chart_xml) {
                        add("本文", "グラフ", ItemType::Chart, &text);
                    }
                }
            }
            if target_lower.contains("diagrams/data") {
                let diagram_path = normalize_zip_path(&doc_rels_path, target);
                // S-5: 期待ディレクトリ外へのパスは拒否
                if !diagram_path.starts_with("word/") {
                    continue;
                }
                if let Some(diagram_xml) = failures.read(&mut zf, &diagram_path) {
                    for text in extract_diagram_texts(&diagram_xml) {
                        add("本文", "図表", ItemType::Diagram, &text);
                    }
                }
            }
        }
    }

    // --- ヘッダー/フッター ---
    let hf_entries: Vec<(String, String)> = names_set
        .iter()
        .filter_map(|name| {
            if name.starts_with("word/header") && name.ends_with(".xml") {
                Some(("ヘッダー".to_string(), name.clone()))
            } else if name.starts_with("word/footer") && name.ends_with(".xml") {
                Some(("フッター".to_string(), name.clone()))
            } else {
                None
            }
        })
        .collect();

    for (label, entry_name) in hf_entries {
        if let Some(xml) = failures.read(&mut zf, &entry_name) {
            for (i, para) in extract_paragraphs(&xml, filter).into_iter().enumerate() {
                add(
                    &label,
                    &format!("{} 段落{}", label, i + 1),
                    ItemType::HeaderFooter,
                    &para,
                );
            }
            for (t_idx, r_idx, c_idx, text) in extract_table_cells(&xml, filter) {
                add(
                    &label,
                    &format!("{}/表{}[行{}列{}]", label, t_idx + 1, r_idx + 1, c_idx + 1),
                    ItemType::TableCell,
                    &text,
                );
            }
        }
    }

    // --- コメント ---
    if names_set.contains("word/comments.xml")
        && let Some(cmt_xml) = failures.read(&mut zf, "word/comments.xml")
    {
        for text in extract_comments(&cmt_xml) {
            add("コメント", "コメント", ItemType::Comment, &text);
        }
    }

    // --- 脚注 ---
    if names_set.contains("word/footnotes.xml")
        && let Some(fn_xml) = failures.read(&mut zf, "word/footnotes.xml")
    {
        for (i, para) in extract_paragraphs(&fn_xml, filter).into_iter().enumerate() {
            add(
                "脚注",
                &format!("脚注[{}]", i + 1),
                ItemType::Footnote,
                &para,
            );
        }
        for (t_idx, r_idx, c_idx, text) in extract_table_cells(&fn_xml, filter) {
            add(
                "脚注",
                &format!("脚注/表{}[行{}列{}]", t_idx + 1, r_idx + 1, c_idx + 1),
                ItemType::TableCell,
                &text,
            );
        }
    }

    // --- 文末脚注 ---
    if names_set.contains("word/endnotes.xml")
        && let Some(en_xml) = failures.read(&mut zf, "word/endnotes.xml")
    {
        for (i, para) in extract_paragraphs(&en_xml, filter).into_iter().enumerate() {
            add(
                "文末脚注",
                &format!("文末脚注[{}]", i + 1),
                ItemType::Endnote,
                &para,
            );
        }
        for (t_idx, r_idx, c_idx, text) in extract_table_cells(&en_xml, filter) {
            add(
                "文末脚注",
                &format!("文末脚注/表{}[行{}列{}]", t_idx + 1, r_idx + 1, c_idx + 1),
                ItemType::TableCell,
                &text,
            );
        }
    }

    // --- グロッサリー（文書パーツ）---
    if names_set.contains("word/glossary/document.xml")
        && let Some(gl_xml) = failures.read(&mut zf, "word/glossary/document.xml")
    {
        for (i, para) in extract_paragraphs(&gl_xml, filter).into_iter().enumerate() {
            add(
                "文書パーツ",
                &format!("文書パーツ[{}]", i + 1),
                ItemType::BuildingBlock,
                &para,
            );
        }
        for (t_idx, r_idx, c_idx, text) in extract_table_cells(&gl_xml, filter) {
            add(
                "文書パーツ",
                &format!("文書パーツ/表{}[行{}列{}]", t_idx + 1, r_idx + 1, c_idx + 1),
                ItemType::BuildingBlock,
                &text,
            );
        }
    }

    Ok((results, failures.into_warnings()))
}

pub(crate) struct DocxParser;

impl crate::parser_registry::FileSearcher for DocxParser {
    fn extensions(&self) -> &[&'static str] {
        &["docx", "docm", "dotx", "dotm"]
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
        search_docx_file(path, criteria, pattern)
    }
    fn search_with_warnings(
        &self,
        path: &std::path::Path,
        criteria: &crate::criteria::SearchCriteria,
        pattern: &regex::Regex,
    ) -> Result<(Vec<crate::result::MatchResult>, Vec<String>), String> {
        search_docx_file_with_warnings(path, criteria, pattern)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ─── extract_tracked_deletions（テスト完全空白）─────────

    #[test]
    fn tracked_deletions_extracts_del_text() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body>
            <w:del>
              <w:r><w:delText>deleted text</w:delText></w:r>
            </w:del>
          </w:body>
        </w:document>"#;
        let results = extract_tracked_deletions(xml);
        assert_eq!(results, vec!["deleted text".to_string()]);
    }

    #[test]
    fn tracked_deletions_empty_when_no_del() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body><w:p><w:r><w:t>normal text</w:t></w:r></w:p></w:body>
        </w:document>"#;
        let results = extract_tracked_deletions(xml);
        assert!(results.is_empty());
    }

    // ─── extract_textboxes ──────────────────────────────────

    #[test]
    fn textboxes_extracts_txbx_content() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                                xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
          <wps:txbx>
            <w:p><w:r><w:t>textbox content</w:t></w:r></w:p>
          </wps:txbx>
        </w:document>"#;
        let results = extract_textboxes(xml, RunFilter::default());
        assert_eq!(results, vec!["textbox content".to_string()]);
    }

    // ─── extract_field_code_texts ────────────────────────────

    #[test]
    fn field_code_texts_extracts_hyperlink_url() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body><w:p><w:r>
            <w:instrText xml:space="preserve"> HYPERLINK "https://example.com/page" </w:instrText>
          </w:r></w:p></w:body>
        </w:document>"#;
        let results = extract_field_code_texts(xml);
        assert_eq!(results, vec!["https://example.com/page".to_string()]);
    }

    #[test]
    fn field_code_texts_extracts_xe_index_term() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body><w:p><w:r>
            <w:instrText xml:space="preserve"> XE "検索用語" </w:instrText>
          </w:r></w:p></w:body>
        </w:document>"#;
        let results = extract_field_code_texts(xml);
        assert_eq!(results, vec!["検索用語".to_string()]);
    }

    #[test]
    fn field_code_texts_ignores_toc_pageref_seq_ref() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body>
            <w:p><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r></w:p>
            <w:p><w:r><w:instrText xml:space="preserve"> PAGEREF _Toc1 \h </w:instrText></w:r></w:p>
            <w:p><w:r><w:instrText xml:space="preserve"> SEQ Figure \* ARABIC </w:instrText></w:r></w:p>
            <w:p><w:r><w:instrText xml:space="preserve"> REF _Ref1 \h </w:instrText></w:r></w:p>
          </w:body>
        </w:document>"#;
        let results = extract_field_code_texts(xml);
        assert!(results.is_empty());
    }

    #[test]
    fn field_code_texts_skips_malformed_missing_closing_quote() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body><w:p><w:r>
            <w:instrText xml:space="preserve"> HYPERLINK "https://broken.example </w:instrText>
          </w:r></w:p></w:body>
        </w:document>"#;
        let results = extract_field_code_texts(xml);
        assert!(
            results.is_empty(),
            "閉じ引用符が無い場合は panic せず除外する"
        );
    }

    // ─── extract_comments ───────────────────────────────────

    #[test]
    fn comments_extracts_text_only() {
        // 作成者（w:author）は意図的に対象外。本文のみを返す
        let xml = r#"<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:comment w:author="Author1">
            <w:p><w:r><w:t>comment text</w:t></w:r></w:p>
          </w:comment>
        </w:comments>"#;
        let results = extract_comments(xml);
        assert_eq!(results, vec!["comment text".to_string()]);
    }

    #[test]
    fn comments_empty_when_no_comments() {
        let xml = r#"<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#;
        let results = extract_comments(xml);
        assert!(results.is_empty());
    }

    /// 実体参照は段落テキストでも欠落しないこと。
    /// `XmlParseHandler::on_general_ref` の既定（`on_text` 委譲）が効いていることを固定する。
    #[test]
    fn paragraph_keeps_entity_ref() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body><w:p><w:r><w:t>R&amp;D Division</w:t></w:r></w:p></w:body>
        </w:document>"#;
        let filter = RunFilter {
            skip_strikethrough: false,
            exclude_hidden: false,
        };
        assert_eq!(
            extract_paragraphs(xml, filter),
            vec!["R&D Division".to_string()]
        );
    }
}
