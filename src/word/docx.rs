use quick_xml::events::{BytesEnd, BytesStart};
use regex::Regex;
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use zip::ZipArchive;

use crate::criteria::SearchCriteria;
use crate::hits::{HitList, MAX_HIT_BYTES};
use crate::opc::{Package, kind};
use crate::result::{ItemType, MatchResult};
use crate::xml_util::{
    CollectShapeAttrValuesHandler, Partial, RunFilter, Tee, TextBuffer, Truncated, WmlRunState,
    XmlParseHandler, attr_str, extract_chart_texts, extract_diagram_texts, finish, run_xml_loop,
};
use crate::zip_util::{Archive, MAX_TOTAL_BYTES, PartFailures, read_package_doc_props};

/// `mc:AlternateContent` の `mc:Choice` と `mc:Fallback` が、ハンドラーの結果のどこからどこまでかを記録する。
///
/// Word はテキストボックスを、新しい形式（`Choice`）と古い形式（`Fallback`）の両方で書くので、
/// 同じ内容が 2 回集まる。ハンドラーは `Fallback` の終了で両方の範囲を比べ、同じなら `Fallback` の分を捨てる。
/// `Fallback` にしか文字がないこともあるので、`Choice` があるだけでは捨てない
/// （`ARCHITECTURE.md` DP-XML-18）。
///
/// `M` は結果の位置。捨てるのは残す範囲と同じ内容だけで、別の名前空間の同じ名前の要素があっても
/// 文字は漏れない。このため `xml_ns.rs` の一覧には `AlternateContent`・`Choice` を足していない。
struct AlternateRanges<M> {
    /// 開いている `mc:AlternateContent` ごとの記録
    open: Vec<AlternateFrame<M>>,
}

struct AlternateFrame<M> {
    /// 直前の `mc:Choice` の範囲。`mc:Fallback` の終了で取り出す
    choice: Option<Range<M>>,
    /// 最後に始まった `mc:Choice` か `mc:Fallback` の開始位置
    start: M,
}

impl<M: Copy + PartialOrd> AlternateRanges<M> {
    fn new() -> Self {
        Self { open: Vec::new() }
    }

    /// 要素の開始で呼ぶ。`now` は結果の今の位置
    fn on_start(&mut self, local_name: &str, now: M) {
        match local_name {
            "AlternateContent" => self.open.push(AlternateFrame {
                choice: None,
                start: now,
            }),
            "Choice" | "Fallback" => {
                if let Some(frame) = self.open.last_mut() {
                    frame.start = now;
                }
            }
            _ => {}
        }
    }

    /// 要素の終了で呼ぶ。`mc:Fallback` の終了なら、比べる `mc:Choice` の範囲と、`mc:Fallback` の開始位置を返す
    fn on_end(&mut self, local_name: &str, now: M) -> Option<(Range<M>, M)> {
        match local_name {
            "AlternateContent" => {
                self.open.pop();
            }
            "Choice" => {
                if let Some(frame) = self.open.last_mut() {
                    frame.choice = Some(frame.start..now);
                }
            }
            "Fallback" => {
                let frame = self.open.last_mut()?;
                // 比べるのは 1 回だけにする。`Fallback` を入れ子にした細工で、同じ範囲を何度も比べないため
                let choice = frame.choice.take()?;
                // `Fallback` の中に `Choice` があると範囲が重なり、残す分まで捨ててしまう
                if choice.end <= frame.start {
                    return Some((choice, frame.start));
                }
            }
            _ => {}
        }
        None
    }
}

// 状態遷移:
// <w:tbl>        → 段落の状態を退避し、in_table をインクリメント（ネスト対応）。0を超える間は
//                  <w:p> を段落として扱わない（extract_table_cells 側の責務）
// <w:p>          → in_table==0 のときのみ段落の状態を退避し、in_para=true
//                  （段落の中のテキストボックスに段落が入れ子になる）
//   <w:br>/<w:cr> → para_buf に "\n" を追加
//   <w:r>/<w:t>  → WmlRunState が管理（in_t, run_strike）
//   text          → run.in_t のとき WmlRunState に蓄積
// </w:p>         → in_table==0 のとき para_buf を paragraphs に push して、段落の状態を戻す
// </w:tbl>       → in_table をデクリメントして、段落の状態を戻す
// </mc:Fallback> → 中の段落が直前の <mc:Choice> と同じなら、paragraphs から捨てる
struct ParagraphHandler {
    paragraphs: Vec<String>,
    in_para: bool,
    in_table: usize,
    run: WmlRunState,
    para_buf: TextBuffer,
    /// 入れ子に入る前の段落の状態（`in_para`, `para_buf`）
    outer: Vec<(bool, TextBuffer)>,
    alternates: AlternateRanges<usize>,
}

impl ParagraphHandler {
    fn new(filter: RunFilter) -> Self {
        Self {
            paragraphs: Vec::new(),
            in_para: false,
            in_table: 0,
            run: WmlRunState::new(filter),
            para_buf: TextBuffer::default(),
            outer: Vec::new(),
            alternates: AlternateRanges::new(),
        }
    }

    /// 段落の状態を退避して、空の状態にする
    fn save_paragraph(&mut self) {
        let in_para = std::mem::take(&mut self.in_para);
        self.outer
            .push((in_para, std::mem::take(&mut self.para_buf)));
    }

    fn restore_paragraph(&mut self) {
        (self.in_para, self.para_buf) = self.outer.pop().unwrap_or_default();
    }
}

impl XmlParseHandler for ParagraphHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.alternates
            .on_start(e.local_name().as_ref(), self.paragraphs.len());
        match e.local_name().as_ref() {
            "tbl" => {
                self.save_paragraph();
                self.in_table += 1;
            }
            "p" if self.in_table == 0 => {
                self.save_paragraph();
                self.in_para = true;
            }
            "br" | "cr" if self.in_para => {
                self.para_buf.push("\n");
            }
            _ => {
                self.run.on_start(e, self.in_para);
            }
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.run.in_t {
            self.run.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        if let Some((choice, fallback)) = self
            .alternates
            .on_end(e.local_name().as_ref(), self.paragraphs.len())
            && self.paragraphs[choice] == self.paragraphs[fallback..]
        {
            self.paragraphs.truncate(fallback);
        }
        match e.local_name().as_ref() {
            "tbl" => {
                self.in_table = self.in_table.saturating_sub(1);
                self.restore_paragraph();
            }
            "p" if self.in_table == 0 => {
                if let Some(s) = self.para_buf.take() {
                    self.paragraphs.push(s);
                }
                self.restore_paragraph();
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
pub fn extract_paragraphs(
    xml: &str,
    filter: RunFilter,
) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let mut handler = ParagraphHandler::new(filter);
    finish(run_xml_loop(xml, &mut handler), handler.paragraphs)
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
// </mc:Fallback> → 中の表が直前の <mc:Choice> と同じなら results から捨て、table_idx を戻す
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
    /// 位置は (`results` の長さ, `table_idx`)
    alternates: AlternateRanges<(usize, usize)>,
}

impl TableCellHandler {
    fn new(filter: RunFilter) -> Self {
        Self {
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
            alternates: AlternateRanges::new(),
        }
    }

    /// `choice` の範囲と、`fallback` から後ろのセルが同じか。表の番号は、それぞれの先頭から数えて比べる
    fn is_same_cells(&self, choice: &Range<(usize, usize)>, fallback: (usize, usize)) -> bool {
        let choice_cells = &self.results[choice.start.0..choice.end.0];
        let fallback_cells = &self.results[fallback.0..];
        choice_cells.len() == fallback_cells.len()
            && choice_cells.iter().zip(fallback_cells).all(|(c, f)| {
                (c.0 - choice.start.1, c.1, c.2, &c.3) == (f.0 - fallback.1, f.1, f.2, &f.3)
            })
    }
}

impl XmlParseHandler for TableCellHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.alternates.on_start(
            e.local_name().as_ref(),
            (self.results.len(), self.table_idx),
        );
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
    fn on_text(&mut self, text: &str) {
        if self.run.in_t {
            self.run.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        if let Some((choice, fallback)) = self.alternates.on_end(
            e.local_name().as_ref(),
            (self.results.len(), self.table_idx),
        ) && self.is_same_cells(&choice, fallback)
        {
            self.results.truncate(fallback.0);
            self.table_idx = fallback.1;
        }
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
#[allow(clippy::type_complexity)] // T を 2 回書く Result<T, Truncated<T>>。別名にすると cargo-mutants が戻り値を Result と認識できない（DP-XML-9）
pub fn extract_table_cells(
    xml: &str,
    filter: RunFilter,
) -> Result<Vec<(usize, usize, usize, String)>, Truncated<Vec<(usize, usize, usize, String)>>> {
    let mut handler = TableCellHandler::new(filter);
    finish(run_xml_loop(xml, &mut handler), handler.results)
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

impl TextBoxHandler {
    fn new(filter: RunFilter) -> Self {
        Self {
            results: Vec::new(),
            in_txbx: 0,
            run: WmlRunState::new(filter),
            txbx_buf: TextBuffer::default(),
        }
    }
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

/// テスト用: テキストボックス (<wps:txbx> 内の <w:t>) を抽出する
/// `filter` に該当する run（取り消し線・隠し文字）のテキストは除外する
#[cfg(test)]
fn extract_textboxes(xml: &str, filter: RunFilter) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let mut handler = TextBoxHandler::new(filter);
    finish(run_xml_loop(xml, &mut handler), handler.results)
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
    fn on_text(&mut self, text: &str) {
        if self.in_t {
            self.t_buf.push_str(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "t" if self.in_t => {
                self.in_t = false;
                self.comment_buf.push(&std::mem::take(&mut self.t_buf));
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
fn extract_comments(xml: &str) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let mut handler = CommentHandler {
        results: Vec::new(),
        in_comment: false,
        in_t: false,
        t_buf: String::new(),
        comment_buf: TextBuffer::default(),
    };
    finish(run_xml_loop(xml, &mut handler), handler.results)
}

// 状態遷移:
// <w:del>        → in_del=true, del_buf.clear()
//   <w:delText>  → in_del_text=true, t_buf.clear()
//   text          → in_del_text のとき t_buf に蓄積
//   </w:delText> → in_del_text=false, del_buf に t_buf を push
// </w:del>       → in_del=false, del_buf を results に push
#[derive(Default)]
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
    // 空要素は無視する。段落記号や行の削除を表す `<w:del/>` が削除範囲の中に現れると
    // （削除したテキストボックスの段落記号など）、開始 + 終了にすると範囲がそこで終わり、
    // 後ろの削除テキストが漏れる
    fn on_empty(&mut self, _e: &BytesStart<'_>) {}
    fn on_text(&mut self, text: &str) {
        if self.in_del_text {
            self.t_buf.push_str(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "delText" if self.in_del_text => {
                self.in_del_text = false;
                self.del_buf.push(&std::mem::take(&mut self.t_buf));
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

/// テスト用: 変更履歴の削除テキストを抽出する (w:del/w:delText)
#[cfg(test)]
fn extract_tracked_deletions(xml: &str) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let mut handler = TrackedDeletionHandler::default();
    finish(run_xml_loop(xml, &mut handler), handler.results)
}

/// 開始から終了までの、フィールド 1 つ分の状態
struct Field {
    code: String,
    /// `separate` より前（コードの部分）か
    in_code: bool,
}

// 状態遷移:
// <w:fldChar>    → begin: fields に積む（フィールドは入れ子になる）
//                  separate: コードを確定する
//                  end: コードが未確定なら確定して、fields から下ろす
// <w:instrText>  → in_instr=true, instr.clear()
//   text          → in_instr のとき instr に蓄積
// </w:instrText> → 一番内側のフィールドがコードの部分なら、そのコードに連結する。
//                  フィールドの外と結果の部分では、1 要素を 1 つのコードとして読む
// 最後まで end のないフィールドのコードは、FieldCodeHandler::into_results が最後に確定する
#[derive(Default)]
struct FieldCodeHandler {
    results: Vec<String>,
    fields: Vec<Field>,
    in_instr: bool,
    instr: String,
}

impl FieldCodeHandler {
    /// 一番内側のフィールドのコードを確定する
    fn end_code(&mut self) {
        if let Some(field) = self.fields.last_mut()
            && std::mem::take(&mut field.in_code)
        {
            self.results.extend(field_argument(&field.code));
        }
    }

    /// 集めた引数。`end` のないフィールドの、確定していないコードもここで読む
    /// （正常に終わった XML でも起きる）
    fn into_results(mut self) -> Vec<String> {
        self.results.extend(
            self.fields
                .iter()
                .filter(|field| field.in_code)
                .filter_map(|field| field_argument(&field.code)),
        );
        self.results
    }
}

impl XmlParseHandler for FieldCodeHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "fldChar" => {
                let kind = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "fldCharType")
                    .map(|a| attr_str(&a.value));
                match kind.as_deref() {
                    Some("begin") => self.fields.push(Field {
                        code: String::new(),
                        in_code: true,
                    }),
                    Some("separate") => self.end_code(),
                    Some("end") => {
                        self.end_code();
                        self.fields.pop();
                    }
                    _ => {}
                }
            }
            "instrText" => {
                self.in_instr = true;
                self.instr.clear();
            }
            _ => {}
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.in_instr {
            self.instr.push_str(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        // 対応する開始を受け付けたときだけ確定する。終了のたびに積むと、入れ子の `instrText` で
        // 出力が入力より桁違いに大きくなる（DP-XML-12）
        if e.local_name().as_ref() == "instrText" && std::mem::take(&mut self.in_instr) {
            let instr = std::mem::take(&mut self.instr);
            match self.fields.last_mut() {
                Some(field) if field.in_code => field.code.push_str(&instr),
                _ => self.results.extend(field_argument(&instr)),
            }
        }
    }
}

/// HYPERLINK/XE フィールドコードの、最初の引用符の中（URL・索引語）を返す
fn field_argument(code: &str) -> Option<String> {
    let code = code.trim_start();
    let rest = code
        .strip_prefix("HYPERLINK")
        .or_else(|| code.strip_prefix("XE"))?;
    let start = rest.find('"')? + 1;
    let end = start + rest[start..].find('"')?;
    Some(rest[start..end].to_string())
}

/// テスト用: `w:instrText` のうち HYPERLINK/XE フィールドコードから引数
/// （URL・索引語）のみを抽出する。複数の run に分かれたコードは連結する。
/// TOC/PAGEREF/SEQ/REF 等の構造用フィールドコードは対象外
/// （実データ調査で無価値なノイズと確認済み。詳細は
/// `tests/integration/gif_realworld.rs::gif_smoke_docx_pagerefs_are_not_indexed_as_field_code` 参照）。
///
/// 打ち切られた場合の `partial` には、閉じていないフィールドの、読めたコードの分も含める。
#[cfg(test)]
fn extract_field_code_texts(xml: &str) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let mut handler = FieldCodeHandler::default();
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.into_results())
}

/// 本文を 1 回解析して集めた結果。打ち切られた場合は、どれも部分結果と同じ原因を持つ
struct BodyParts {
    paragraphs: Partial<Vec<String>>,
    /// `(table_idx, row_idx, col_idx, text)`
    cells: Partial<Vec<(usize, usize, usize, String)>>,
    textboxes: Partial<Vec<String>>,
    fields: Partial<Vec<String>>,
    descrs: Partial<Vec<String>>,
    names: Partial<Vec<String>>,
    deletions: Partial<Vec<String>>,
}

/// 本文の XML を 1 回解析して、検索する内容を集める
fn parse_body(xml: &str, filter: RunFilter, exclude_hidden: bool) -> BodyParts {
    let shapes =
        |attr_name| CollectShapeAttrValuesHandler::new(&["docPr"], attr_name, exclude_hidden);
    let mut all = Tee(
        Tee(ParagraphHandler::new(filter), TableCellHandler::new(filter)),
        Tee(
            Tee(TextBoxHandler::new(filter), FieldCodeHandler::default()),
            Tee(
                Tee(shapes("descr"), shapes("name")),
                TrackedDeletionHandler::default(),
            ),
        ),
    );
    let r = run_xml_loop(xml, &mut all);
    let Tee(Tee(paragraphs, cells), Tee(Tee(textboxes, fields), Tee(Tee(descrs, names), dels))) =
        all;
    BodyParts {
        paragraphs: finish(r.clone(), paragraphs.paragraphs),
        cells: finish(r.clone(), cells.results),
        textboxes: finish(r.clone(), textboxes.results),
        fields: finish(r.clone(), fields.into_results()),
        descrs: finish(r.clone(), descrs.into_results()),
        names: finish(r.clone(), names.into_results()),
        deletions: finish(r, dels.results),
    }
}

/// 本文以外の本文形式のパートを 1 回解析して集めた結果。打ち切られた場合は、どちらも部分結果と同じ原因を持つ
struct StoryParts {
    paragraphs: Partial<Vec<String>>,
    /// (表の番号, 行の番号, 列の番号, 内容)
    cells: Partial<Vec<(usize, usize, usize, String)>>,
}

/// 本文以外の本文形式のパート（ヘッダー・フッター・脚注・文末脚注・文書パーツ）を
/// 1 回解析して、段落と表のセルを集める
fn parse_story(xml: &str, filter: RunFilter) -> StoryParts {
    let mut all = Tee(ParagraphHandler::new(filter), TableCellHandler::new(filter));
    let r = run_xml_loop(xml, &mut all);
    let Tee(paragraphs, cells) = all;
    StoryParts {
        paragraphs: finish(r.clone(), paragraphs.paragraphs),
        cells: finish(r, cells.results),
    }
}

/// 段落は `段落{番号}`、表のセルは `表{表}[行{行}列{列}]` の場所にして、`add` に渡す
fn add_story(
    add: &mut impl FnMut(&str, &str, ItemType, &str),
    section: &str,
    para_type: ItemType,
    cell_type: ItemType,
    paragraphs: Vec<String>,
    cells: Vec<(usize, usize, usize, String)>,
) {
    for (i, para) in paragraphs.into_iter().enumerate() {
        add(section, &format!("段落{}", i + 1), para_type.clone(), &para);
    }
    for (t_idx, r_idx, c_idx, text) in cells {
        add(
            section,
            &format!("表{}[行{}列{}]", t_idx + 1, r_idx + 1, c_idx + 1),
            cell_type.clone(),
            &text,
        );
    }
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
    search_docx_with_limit(file_path, criteria, pattern, MAX_HIT_BYTES)
}

/// [`search_docx_file_with_warnings`] の本体。上限値はテストで小さい値を渡せるように引数で受ける。
fn search_docx_with_limit(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    search_docx_with_limits(file_path, criteria, pattern, limit, MAX_TOTAL_BYTES)
}

/// 展開の合計の上限も受ける版。
fn search_docx_with_limits(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &Regex,
    limit: usize,
    total_limit: u64,
) -> Result<(Vec<MatchResult>, Vec<String>), String> {
    let mut failures = PartFailures::default();
    let mut hits = HitList::new(file_path, limit);

    let file =
        std::fs::File::open(file_path).map_err(|e| format!("ファイルを開けませんでした: {}", e))?;
    let zip = ZipArchive::new(file).map_err(|e| format!("ZIP展開失敗: {}", e))?;
    let mut zf = Archive::with_total_limit(zip, total_limit);

    // パートの索引と `_rels/.rels`
    let package = Package::new(&mut zf, &mut failures);

    let filter = RunFilter {
        skip_strikethrough: criteria.skip_strikethrough,
        exclude_hidden: criteria.exclude_hidden,
    };

    let mut add = |section: &str, location: &str, item_type: ItemType, text: &str| {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if let Some(h) = hits.highlight(text, pattern, criteria.ignore_width()) {
            hits.push(section, location, item_type, h, text);
        }
    };

    // --- ドキュメントプロパティ ---
    for (field, value) in read_package_doc_props(&package, &mut zf, &mut failures) {
        add("ドキュメントプロパティ", &field, ItemType::Property, &value);
    }

    // --- 本文 ---
    let body = package.main_part("word/", "word/document.xml", &mut failures);
    // `PartFailures::read` は不在を記録しない。本文が無いまま黙って 0 件にならないよう、
    // ここで警告にする（読み取りの失敗は `read` が記録するので二重にしない）。
    // ヘッダー・コメントなど他のパートの検索は続ける（DP-PARSER-16）。
    if package.find(&body).is_none() {
        failures.record(
            "word/document.xml",
            "本文のパート（word/document.xml）がありません".to_string(),
        );
    }
    if let Some(doc_xml) = failures.read(&mut zf, &body) {
        let parts = parse_body(&doc_xml, filter, criteria.exclude_hidden);
        let paragraphs = failures.absorb(&body, parts.paragraphs);
        let cells = failures.absorb(&body, parts.cells);
        add_story(
            &mut add,
            "本文",
            ItemType::Paragraph,
            ItemType::TableCell,
            paragraphs,
            cells,
        );
        for text in failures.absorb(&body, parts.textboxes) {
            add("本文", "テキストボックス", ItemType::TextBox, &text);
        }
        for text in failures.absorb(&body, parts.fields) {
            add("本文", "フィールドコード", ItemType::FieldCode, &text);
        }
        for descr in failures.absorb(&body, parts.descrs) {
            add("本文", "図形(代替テキスト)", ItemType::AltText, &descr);
        }
        for name in failures.absorb(&body, parts.names) {
            add("本文", "図形", ItemType::ShapeName, &name);
        }
        for (i, text) in failures
            .absorb(&body, parts.deletions)
            .into_iter()
            .enumerate()
        {
            add(
                "変更履歴",
                &format!("削除[{}]", i + 1),
                ItemType::RevisionDeleted,
                &text,
            );
        }
    }

    // --- グラフと SmartArt（本体の rels から辿る）---
    let (rels_path, rels) = package.rels_of(&mut zf, &body, &mut failures);
    let mut seen: HashSet<(&str, String)> = HashSet::new();
    // 本体と、種類で見つけたパート。固定の名前の収集では除く
    let mut claimed: HashSet<String> = HashSet::from([body.clone()]);
    for rel in rels.iter() {
        let target_lower = rel.target.to_lowercase();
        // ここで扱う種類の参照は、名前が一致しても別の役割では読まない
        let typed_here = [
            kind::CHART,
            kind::CHART_EX,
            kind::DIAGRAM_DATA,
            kind::HEADER,
            kind::FOOTER,
            kind::COMMENTS,
            kind::FOOTNOTES,
            kind::ENDNOTES,
            kind::GLOSSARY,
        ]
        .iter()
        .any(|k| rel.is(k));
        let mut pick = |role: &'static str, typed: bool, by_name: bool| {
            package
                .pick(
                    &rels_path,
                    rel,
                    Some("word/"),
                    typed,
                    by_name,
                    role,
                    &mut failures,
                )
                .filter(|entry| seen.insert((role, entry.clone())))
        };
        // Target は部分一致で見るので、`flowchart.png` のような画像を拡張子で除く
        let chart = pick(
            "グラフ",
            rel.is(kind::CHART) || rel.is(kind::CHART_EX),
            !typed_here && target_lower.ends_with(".xml") && target_lower.contains("chart"),
        );
        let diagram = pick(
            "図表",
            rel.is(kind::DIAGRAM_DATA),
            !typed_here && target_lower.contains("diagrams/data"),
        );
        if typed_here {
            claimed.extend(chart.iter().chain(&diagram).cloned());
        }
        if let Some(chart_path) = chart
            && let Some(chart_xml) = failures.read(&mut zf, &chart_path)
        {
            for text in failures.absorb(&chart_path, extract_chart_texts(&chart_xml)) {
                add("本文", "グラフ", ItemType::Chart, &text);
            }
        }
        if let Some(diagram_path) = diagram
            && let Some(diagram_xml) = failures.read(&mut zf, &diagram_path)
        {
            for text in failures.absorb(&diagram_path, extract_diagram_texts(&diagram_xml)) {
                add("本文", "図表", ItemType::Diagram, &text);
            }
        }
    }

    // --- ヘッダー/フッター ---
    // 種類で見つけたものを rels の順に、固定の名前で残ったものを名前順に並べる
    let mut hf_entries: Vec<(&str, String)> = Vec::new();
    let mut seen_hf = HashSet::new();
    for rel in rels.iter() {
        let label = if rel.is(kind::HEADER) {
            "ヘッダー"
        } else if rel.is(kind::FOOTER) {
            "フッター"
        } else {
            continue;
        };
        if let Some(entry) = package.pick(
            &rels_path,
            rel,
            Some("word/"),
            true,
            false,
            label,
            &mut failures,
        ) && seen_hf.insert((label, entry.clone()))
        {
            hf_entries.push((label, entry));
        }
    }
    let mut typed =
        |kind, role| package.typed(&rels_path, &rels, kind, Some("word/"), role, &mut failures);
    let mut comments = typed(kind::COMMENTS, "コメント");
    let mut footnotes = typed(kind::FOOTNOTES, "脚注");
    let mut endnotes = typed(kind::ENDNOTES, "文末脚注");
    let mut glossaries = typed(kind::GLOSSARY, "文書パーツ");
    claimed.extend(hf_entries.iter().map(|(_, entry)| entry.clone()));
    for list in [&comments, &footnotes, &endnotes, &glossaries] {
        claimed.extend(list.iter().cloned());
    }
    for (list, fixed) in [
        (&mut comments, "word/comments.xml"),
        (&mut footnotes, "word/footnotes.xml"),
        (&mut endnotes, "word/endnotes.xml"),
        (&mut glossaries, "word/glossary/document.xml"),
    ] {
        if let Some(entry) = package.find(fixed)
            && !claimed.contains(entry)
        {
            list.push(entry.to_string());
        }
    }

    let mut named: Vec<(&str, &String)> = package
        .names()
        .iter()
        .filter(|name| name.ends_with(".xml") && !claimed.contains(*name))
        .filter_map(|name| {
            if name.starts_with("word/header") {
                Some(("ヘッダー", name))
            } else if name.starts_with("word/footer") {
                Some(("フッター", name))
            } else {
                None
            }
        })
        .collect();
    named.sort_by(|a, b| a.1.cmp(b.1));
    hf_entries.extend(named.into_iter().map(|(label, name)| (label, name.clone())));

    for (label, entry_name) in hf_entries {
        if let Some(xml) = failures.read(&mut zf, &entry_name) {
            let parts = parse_story(&xml, filter);
            let paragraphs = failures.absorb(&entry_name, parts.paragraphs);
            let cells = failures.absorb(&entry_name, parts.cells);
            add_story(
                &mut add,
                label,
                ItemType::HeaderFooter,
                ItemType::TableCell,
                paragraphs,
                cells,
            );
        }
    }

    // --- コメント ---
    for entry in comments {
        if let Some(cmt_xml) = failures.read(&mut zf, &entry) {
            for (i, text) in failures
                .absorb(&entry, extract_comments(&cmt_xml))
                .into_iter()
                .enumerate()
            {
                add("コメント", &(i + 1).to_string(), ItemType::Comment, &text);
            }
        }
    }

    // --- 脚注・文末脚注・グロッサリー（文書パーツ）---
    // (表示名, 段落の種類, 表のセルの種類, パート)
    for (section, para_type, cell_type, entries) in [
        ("脚注", ItemType::Footnote, ItemType::TableCell, footnotes),
        ("文末脚注", ItemType::Endnote, ItemType::TableCell, endnotes),
        (
            "文書パーツ",
            ItemType::BuildingBlock,
            ItemType::BuildingBlock,
            glossaries,
        ),
    ] {
        for entry in entries {
            let Some(xml) = failures.read(&mut zf, &entry) else {
                continue;
            };
            let parts = parse_story(&xml, filter);
            let paragraphs = failures.absorb(&entry, parts.paragraphs);
            let cells = failures.absorb(&entry, parts.cells);
            add_story(
                &mut add,
                section,
                para_type.clone(),
                cell_type.clone(),
                paragraphs,
                cells,
            );
        }
    }

    Ok(hits.into_results(failures.into_warnings()))
}

pub(crate) struct DocxParser;

impl crate::parser_registry::FileSearcher for DocxParser {
    fn extensions(&self) -> &[&'static str] {
        &["docx", "docm", "dotx", "dotm"]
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
        search_docx_file_with_warnings(path, criteria, pattern)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ─── extract_tracked_deletions（テスト完全空白）─────────

    // 以下は、開始タグを受け付けていない `</t>`（`</delText>`）で、直前の文字列が
    // もう一度追加されないことを固定する。内側の要素が閉じると外側の残りは受け付けなく
    // なるので、そこに空の要素を並べる

    #[test]
    fn stray_end_tags_do_not_repeat_text_in_paragraph() {
        let xml = "<body><p><p><r><t>X</t></r></p><t></t><t></t></p></body>";
        assert_eq!(
            extract_paragraphs(xml, RunFilter::default()).unwrap(),
            vec!["X".to_string()]
        );
    }

    #[test]
    fn stray_end_tags_do_not_repeat_text_in_table_cell() {
        let xml = "<tbl><tr><tc><tc><p><r><t>X</t></r></p></tc><t></t><t></t></tc></tr></tbl>";
        assert_eq!(
            extract_table_cells(xml, RunFilter::default()).unwrap(),
            vec![(0, 0, 0, "X".to_string())]
        );
    }

    // `mc:Choice` と同じ `mc:Fallback` を捨てる処理（`AlternateRanges`）。
    // 実際の構造での確認は `tests/integration/nesting_and_empty_elements.rs`

    /// `C[..]` を `mc:Choice`、`F[..]` を `mc:Fallback`、`A[..]` を `mc:AlternateContent` にし、ほかの文字は `item` で要素にする
    fn alternate_xml(layout: &str, item: impl Fn(char) -> String) -> String {
        let mut open = Vec::new();
        let mut xml = String::from("<body>");
        for c in layout.chars() {
            match c {
                'A' | 'C' | 'F' => open.push(match c {
                    'A' => "AlternateContent",
                    'C' => "Choice",
                    _ => "Fallback",
                }),
                '[' => xml += &format!("<{}>", open.last().unwrap()),
                ']' => xml += &format!("</{}>", open.pop().unwrap()),
                _ => xml += &item(c),
            }
        }
        xml + "</body>"
    }

    #[test]
    fn fallback_is_dropped_only_when_same_as_choice() {
        for (layout, expected) in [
            // (要素の並び, 残る段落と表)
            ("xA[C[yz]F[yz]]w", "xyzw"),
            ("xA[C[y]F[z]]w", "xyzw"),
            ("xA[C[y]F[yz]]w", "xyyzw"),
            ("xA[C[]F[y]]w", "xyw"),
            ("xA[F[y]]w", "xyw"),
            // 前の `mc:AlternateContent` の `mc:Choice` とは比べない
            ("A[C[y]F[y]]A[F[y]]", "yy"),
            // 内側を閉じた後は、外側の `mc:Choice` と比べる
            ("A[C[A[C[y]F[y]]]F[A[C[y]F[y]]]]w", "yw"),
            // `mc:Fallback` の中の `mc:Choice` は、残す分と範囲が重なる
            ("A[F[xC[y]]]w", "xyw"),
            // 1 つの `mc:Choice` と比べるのは 1 回だけ（入れ子の数だけ比べると、処理時間が延びる）
            ("A[C[y]F[y]F[y]]w", "yyw"),
            ("A[C[y]F[F[y]]]w", "yw"),
        ] {
            let p = |c| format!("<p><r><t>{c}</t></r></p>");
            let paragraphs =
                extract_paragraphs(&alternate_xml(layout, p), RunFilter::default()).unwrap();
            assert_eq!(paragraphs.concat(), expected, "段落: {layout}");

            let tbl = |c| format!("<tbl><tr><tc>{}</tc></tr></tbl>", p(c));
            let cells =
                extract_table_cells(&alternate_xml(layout, tbl), RunFilter::default()).unwrap();
            let expected: Vec<_> = expected
                .chars()
                .enumerate()
                .map(|(i, c)| (i, 0, 0, c.to_string()))
                .collect();
            assert_eq!(cells, expected, "表: {layout}");
        }
    }

    #[test]
    fn fallback_table_with_different_position_is_kept() {
        let xml = "<body><AlternateContent><Choice><tbl><tr><tc><p><r><t>X</t></r></p></tc></tr></tbl></Choice><Fallback><tbl><tr><tc/><tc><p><r><t>X</t></r></p></tc></tr></tbl></Fallback></AlternateContent></body>";
        assert_eq!(
            extract_table_cells(xml, RunFilter::default()).unwrap(),
            [(0, 0, 0, "X".to_string()), (1, 0, 1, "X".to_string())]
        );
    }

    #[test]
    fn stray_end_tags_do_not_fill_textbox_buffer() {
        // テキストボックスの外で追加された分は結果に出ないので、バッファを直接見る
        let mut handler = TextBoxHandler {
            results: Vec::new(),
            in_txbx: 0,
            run: WmlRunState::default(),
            txbx_buf: TextBuffer::default(),
        };
        let xml = "<body><txbx><p><r><t>X</t></r></p></txbx><t></t><t></t></body>";
        run_xml_loop(xml, &mut handler).unwrap();
        assert_eq!(handler.results, vec!["X".to_string()]);
        assert_eq!(handler.txbx_buf.take(), None);
    }

    #[test]
    fn stray_end_tags_do_not_repeat_text_in_comment() {
        let xml = "<comments><comment><comment><p><r><t>X</t></r></p></comment><t></t><t></t></comment></comments>";
        assert_eq!(extract_comments(xml).unwrap(), vec!["X".to_string()]);
    }

    #[test]
    fn stray_end_tags_do_not_repeat_text_in_tracked_deletion() {
        let xml = "<body><del><del><r><delText>X</delText></r></del><delText></delText><delText></delText></del></body>";
        assert_eq!(
            extract_tracked_deletions(xml).unwrap(),
            vec!["X".to_string()]
        );
    }

    #[test]
    fn tracked_deletions_extracts_del_text() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body>
            <w:del>
              <w:r><w:delText>deleted text</w:delText></w:r>
            </w:del>
          </w:body>
        </w:document>"#;
        let results = extract_tracked_deletions(xml).unwrap();
        assert_eq!(results, vec!["deleted text".to_string()]);
    }

    #[test]
    fn tracked_deletions_empty_when_no_del() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body><w:p><w:r><w:t>normal text</w:t></w:r></w:p></w:body>
        </w:document>"#;
        let results = extract_tracked_deletions(xml).unwrap();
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
        let results = extract_textboxes(xml, RunFilter::default()).unwrap();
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
        let results = extract_field_code_texts(xml).unwrap();
        assert_eq!(results, vec!["https://example.com/page".to_string()]);
    }

    #[test]
    fn field_code_texts_extracts_xe_index_term() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body><w:p><w:r>
            <w:instrText xml:space="preserve"> XE "検索用語" </w:instrText>
          </w:r></w:p></w:body>
        </w:document>"#;
        let results = extract_field_code_texts(xml).unwrap();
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
        let results = extract_field_code_texts(xml).unwrap();
        assert!(results.is_empty());
    }

    #[test]
    fn field_code_texts_skips_malformed_missing_closing_quote() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
          <w:body><w:p><w:r>
            <w:instrText xml:space="preserve"> HYPERLINK "https://broken.example </w:instrText>
          </w:r></w:p></w:body>
        </w:document>"#;
        let results = extract_field_code_texts(xml).unwrap();
        assert!(
            results.is_empty(),
            "閉じ引用符が無い場合は panic せず除外する"
        );
    }

    const BEGIN: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#;
    const SEPARATE: &str = r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
    const END: &str = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;

    fn code(text: &str) -> String {
        format!("<w:r><w:instrText>{text}</w:instrText></w:r>")
    }

    /// 閉じタグのない本文を作る
    fn open_body(parts: &[&str]) -> String {
        format!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p>{}"#,
            parts.concat()
        )
    }

    fn field_codes(parts: &[&str]) -> Vec<String> {
        extract_field_code_texts(&(open_body(parts) + "</w:p></w:body></w:document>")).unwrap()
    }

    #[test]
    fn field_code_split_into_runs_is_joined() {
        let (a, b, c) = (
            code(" HYPER"),
            code("LINK \"https://exam"),
            code("ple.com\" "),
        );
        // 結果の部分（`separate` から後ろ）がないフィールドは、`end` までがコード
        for tail in [[SEPARATE, "<w:r><w:t>x</w:t></w:r>", END], [END, "", ""]] {
            let parts = [&[BEGIN, &a, &b, &c], &tail[..]].concat();
            assert_eq!(field_codes(&parts), ["https://example.com"]);
        }
    }

    #[test]
    fn field_codes_of_adjacent_fields_are_not_joined() {
        let (a, b) = (code("XE \"一"), code("二\""));
        let parts = [BEGIN, &a, END, BEGIN, &b, END];
        assert_eq!(field_codes(&parts), Vec::<String>::new());
    }

    #[test]
    fn nested_field_code_does_not_break_outer_field_code() {
        // コードの中と結果の中のどちらのフィールドも、外側とは別に読む
        let (a, xe, b) = (code("HYPERLINK \"left"), code("XE \"語\""), code("right\""));
        let parts = [
            BEGIN, &a, BEGIN, &xe, SEPARATE, END, &b, SEPARATE, BEGIN, &xe, END, END,
        ];
        assert_eq!(field_codes(&parts), ["語", "leftright", "語"]);
    }

    #[test]
    fn field_code_after_separator_or_end_is_read_by_element() {
        let xe = code("XE \"語\"");
        let link = code("HYPERLINK \"url\"");
        let parts = [BEGIN, &link, SEPARATE, &xe, END, &xe, END, SEPARATE, &xe];
        assert_eq!(field_codes(&parts), ["url", "語", "語", "語"]);
    }

    /// 根に名前空間がないパートでは入れ子の `instrText` も渡るので、終了タグの数だけ
    /// 同じ文字列を積まないこと（DP-XML-12）
    #[test]
    fn nested_instr_text_does_not_repeat_field_code() {
        let nested = format!(
            "{}XE \"KEY\"{}",
            "<instrText>".repeat(3),
            "</instrText>".repeat(3)
        );
        let xml = format!("<d>{nested}</d>");
        assert_eq!(extract_field_code_texts(&xml).unwrap(), ["KEY"]);

        let mut handler = FieldCodeHandler::default();
        let xml = format!(r#"<d><fldChar fldCharType="begin"/>{nested}</d>"#);
        run_xml_loop(&xml, &mut handler).unwrap();
        assert_eq!(handler.fields[0].code, "XE \"KEY\"");
        assert!(handler.instr.is_empty(), "取り出した後は空にする");
    }

    /// コードを確定するのは `instrText` の終了だけ。中の要素の終了では確定せず、
    /// 終了した後の文字は含めない
    #[test]
    fn only_the_end_of_instr_text_ends_field_code() {
        let xml = r#"<d><r><instrText>XE "a<x/>b"</instrText><t>c</t></r></d>"#;
        assert_eq!(extract_field_code_texts(xml).unwrap(), ["ab"]);

        let xml = concat!(
            r#"<d><fldChar fldCharType="begin"/><r><instrText>XE "a</instrText><t>c</t></r>"#,
            r#"<r><instrText>b"</instrText></r></d>"#
        );
        assert_eq!(extract_field_code_texts(xml).unwrap(), ["ab"]);
    }

    #[test]
    fn field_code_read_before_truncation_is_kept() {
        let (xe, a, b) = (code("XE \"語\""), code("HYPERLINK \"u"), code("rl\""));
        // 閉じていないフィールドが 2 段ある
        let xml = open_body(&[BEGIN, &xe, BEGIN, &a, &b]);
        let t = extract_field_code_texts(&xml).unwrap_err();
        assert_eq!(t.partial, ["語", "url"]);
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
        let results = extract_comments(xml).unwrap();
        assert_eq!(results, vec!["comment text".to_string()]);
    }

    #[test]
    fn comments_empty_when_no_comments() {
        let xml = r#"<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#;
        let results = extract_comments(xml).unwrap();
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
            extract_paragraphs(xml, filter).unwrap(),
            vec!["R&D Division".to_string()]
        );
    }
}

/// 打ち切り検知: 途中で切れた XML パートが、ヒットを残したまま警告になること。
#[cfg(test)]
mod truncation_tests {
    use super::*;
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape""#;

    /// 本文（`word/document.xml`）の中身。段落・表・テキストボックス・削除・フィールド・図形名を 1 つずつ持つ
    const DOC_BODY: &str = concat!(
        r#"<w:body><w:p><w:r><w:t>zzdocpara</w:t></w:r></w:p>"#,
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>zzdoccell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        r#"<wps:txbx><w:p><w:r><w:t>zzdocbox</w:t></w:r></w:p></wps:txbx>"#,
        r#"<w:p><w:del><w:r><w:delText>zzdocdel</w:delText></w:r></w:del></w:p>"#,
        r#"<w:p><w:r><w:instrText> HYPERLINK "http://zzdocfield" </w:instrText></w:r></w:p>"#,
        r#"<w:p><w:r><w:drawing><wp:docPr id="1" name="zzdocshape" descr="zzdocalt"/></w:drawing></w:r></w:p>"#,
    );

    /// 閉じていない最後の要素も、読めた文字の分まで返す
    #[test]
    fn text_in_open_elements_is_kept_on_truncation() {
        let f = RunFilter::default();
        let xml = |inner: &str| format!("<w:document {NS}><w:body>{inner}");
        const T: &str = "<w:r><w:t>AB</w:t></w:r><w:r><w:t>CD";

        let t = extract_paragraphs(&xml(&format!("<w:p>{T}")), f).unwrap_err();
        assert_eq!(t.partial, ["ABCD"]);

        // テキストボックスの中で切れたとき、外側の段落の前半も返す
        let nested = xml(&format!(
            "<w:p><w:r><w:t>outer</w:t></w:r><w:r><wps:txbx><w:txbxContent><w:p>{T}"
        ));
        let t = extract_paragraphs(&nested, f).unwrap_err();
        assert_eq!(t.partial, ["ABCD", "outer"]);
        assert_eq!(extract_textboxes(&nested, f).unwrap_err().partial, ["ABCD"]);

        // 表の中の表で切れたとき、外側のセルの前半も返す
        let cell = "<w:tbl><w:tr><w:tc><w:p>";
        let t = extract_table_cells(
            &xml(&format!("{cell}<w:r><w:t>outer</w:t></w:r></w:p>{cell}{T}")),
            f,
        )
        .unwrap_err();
        let texts: Vec<_> = t.partial.iter().map(|c| c.3.as_str()).collect();
        assert_eq!(texts, ["ABCD", "outer"]);

        // 名前の壊れた要素を、表の終了として数えない
        let t = extract_table_cells(
            &xml(&format!("{cell}<w:r><w:t>outer</w:t></w:r></w:p><w:tbl/x>")),
            f,
        )
        .unwrap_err();
        assert_eq!(t.partial, [(0, 0, 0, "outer".to_string())]);

        let t = extract_comments(&format!("<w:comments {NS}><w:comment><w:p>{T}")).unwrap_err();
        assert_eq!(t.partial, ["ABCD"]);

        let deleted = xml(&format!("<w:p><w:del>{}", T.replace("w:t>", "w:delText>")));
        assert_eq!(
            extract_tracked_deletions(&deleted).unwrap_err().partial,
            ["ABCD"]
        );
    }

    /// 途中で切れても、取り消し線の除外は効く
    #[test]
    fn struck_text_stays_excluded_on_truncation() {
        let xml = format!(
            "<w:document {NS}><w:body><w:p><w:r><w:t>keep</w:t></w:r><w:r><w:rPr><w:strike/></w:rPr><w:t>gone"
        );
        let f = RunFilter {
            skip_strikethrough: true,
            exclude_hidden: false,
        };
        assert_eq!(extract_paragraphs(&xml, f).unwrap_err().partial, ["keep"]);
    }

    /// 段落 1 つと表セル 1 つ（ヘッダー・フッター・脚注などの共通の中身）
    fn para_and_cell(prefix: &str) -> String {
        format!(
            "<w:p><w:r><w:t>zz{prefix}para</w:t></w:r></w:p>\
             <w:tbl><w:tr><w:tc><w:p><w:r><w:t>zz{prefix}cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"
        )
    }

    /// `root` 要素で包んだパート。`cut` なら閉じタグを落とす（途中で切れた形）
    fn part(root: &str, inner: &str, cut: bool) -> String {
        if cut {
            format!("<w:{root} {NS}>{inner}")
        } else {
            format!("<w:{root} {NS}>{inner}</w:{root}>")
        }
    }

    fn doc_part(cut: bool) -> String {
        if cut {
            format!("<w:document {NS}>{DOC_BODY}")
        } else {
            format!("<w:document {NS}>{DOC_BODY}</w:body></w:document>")
        }
    }

    fn run(parts: &[(&str, String)]) -> (Vec<MatchResult>, Vec<String>) {
        run_with(parts, &SearchCriteria::default())
    }

    fn run_with(
        parts: &[(&str, String)],
        criteria: &SearchCriteria,
    ) -> (Vec<MatchResult>, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.docx");
        let mut zip = ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (name, body) in parts {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        search_docx_file_with_warnings(&path, criteria, &Regex::new("zz").unwrap()).unwrap()
    }

    /// `mc:Choice` と `mc:Fallback` に同じ図形を置いた本文（合成の形。実ファイルでの確認はしていない）と、非表示の図形 1 つ
    fn shapes_doc() -> String {
        format!(
            concat!(
                r#"<w:document {} xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">"#,
                r#"<w:body><w:p><w:r><mc:AlternateContent>"#,
                r#"<mc:Choice><w:drawing><wp:docPr id="1" name="zzdup" descr="zzdupalt"/></w:drawing></mc:Choice>"#,
                r#"<mc:Fallback><w:pict><wp:docPr id="2" name="zzdup" descr="zzdupalt"/></w:pict></mc:Fallback>"#,
                r#"</mc:AlternateContent></w:r></w:p>"#,
                r#"<w:p><w:r><w:drawing><wp:docPr id="3" name="zzhid" descr="zzhidalt" hidden="1"/></w:drawing></w:r></w:p>"#,
                r#"</w:body></w:document>"#,
            ),
            NS
        )
    }

    fn count(results: &[MatchResult], item_type: ItemType, text: &str) -> usize {
        results
            .iter()
            .filter(|r| r.item_type == item_type && r.full_value == text)
            .count()
    }

    #[test]
    fn comment_locations_are_serial_numbers_from_one() {
        let comments = part(
            "comments",
            concat!(
                r#"<w:comment w:id="0"><w:p><w:r><w:t>zzfirst</w:t></w:r></w:p></w:comment>"#,
                r#"<w:comment w:id="1"><w:p><w:r><w:t>zzsecond</w:t></w:r></w:p></w:comment>"#,
            ),
            false,
        );
        let (results, _) = run(&[
            ("word/document.xml", doc_part(false)),
            ("word/comments.xml", comments),
        ]);
        let locations: Vec<&str> = results
            .iter()
            .filter(|r| r.item_type == ItemType::Comment)
            .map(|r| r.location.as_str())
            .collect();
        assert_eq!(locations, ["1", "2"]);
    }

    #[test]
    fn shape_name_and_alt_text_in_fallback_are_not_duplicated() {
        let (results, _) = run(&[("word/document.xml", shapes_doc())]);
        assert_eq!(count(&results, ItemType::ShapeName, "zzdup"), 1);
        assert_eq!(count(&results, ItemType::AltText, "zzdupalt"), 1);
    }

    #[test]
    fn hidden_shape_is_excluded_only_when_exclude_hidden_is_set() {
        let parts = [("word/document.xml", shapes_doc())];
        let on = SearchCriteria {
            exclude_hidden: true,
            ..Default::default()
        };
        let (results, _) = run_with(&parts, &on);
        assert_eq!(count(&results, ItemType::ShapeName, "zzhid"), 0);
        assert_eq!(count(&results, ItemType::AltText, "zzhidalt"), 0);
        let (results, _) = run_with(&parts, &SearchCriteria::default());
        assert_eq!(count(&results, ItemType::ShapeName, "zzhid"), 1);
        assert_eq!(count(&results, ItemType::AltText, "zzhidalt"), 1);
    }

    fn has(results: &[MatchResult], item_type: ItemType, text: &str) -> bool {
        results
            .iter()
            .any(|r| r.item_type == item_type && r.full_value == text)
    }

    /// 本文以外のパートと、そこから出るはずのヒット
    #[allow(clippy::type_complexity)]
    fn side_parts() -> Vec<(
        &'static str,
        &'static str,
        String,
        Vec<(ItemType, &'static str)>,
    )> {
        vec![
            (
                "word/header1.xml",
                "hdr",
                para_and_cell("hdr"),
                vec![
                    (ItemType::HeaderFooter, "zzhdrpara"),
                    (ItemType::TableCell, "zzhdrcell"),
                ],
            ),
            (
                "word/footer1.xml",
                "ftr",
                para_and_cell("ftr"),
                vec![
                    (ItemType::HeaderFooter, "zzftrpara"),
                    (ItemType::TableCell, "zzftrcell"),
                ],
            ),
            (
                "word/comments.xml",
                "comments",
                "<w:comment><w:p><w:r><w:t>zzcmtbody</w:t></w:r></w:p></w:comment>".to_string(),
                vec![(ItemType::Comment, "zzcmtbody")],
            ),
            (
                "word/footnotes.xml",
                "footnotes",
                para_and_cell("fn"),
                vec![
                    (ItemType::Footnote, "zzfnpara"),
                    (ItemType::TableCell, "zzfncell"),
                ],
            ),
            (
                "word/endnotes.xml",
                "endnotes",
                para_and_cell("en"),
                vec![
                    (ItemType::Endnote, "zzenpara"),
                    (ItemType::TableCell, "zzencell"),
                ],
            ),
            (
                "word/glossary/document.xml",
                "glossaryDocument",
                para_and_cell("gl"),
                vec![
                    (ItemType::BuildingBlock, "zzglpara"),
                    (ItemType::BuildingBlock, "zzglcell"),
                ],
            ),
        ]
    }

    fn doc_hits() -> Vec<(ItemType, &'static str)> {
        vec![
            (ItemType::Paragraph, "zzdocpara"),
            (ItemType::TableCell, "zzdoccell"),
            (ItemType::TextBox, "zzdocbox"),
            (ItemType::RevisionDeleted, "zzdocdel"),
            (ItemType::FieldCode, "http://zzdocfield"),
            (ItemType::AltText, "zzdocalt"),
            (ItemType::ShapeName, "zzdocshape"),
        ]
    }

    #[test]
    fn well_formed_docx_has_every_hit_and_no_warnings() {
        let mut parts = vec![("word/document.xml", doc_part(false))];
        let mut want = doc_hits();
        for (name, root, inner, hits) in side_parts() {
            parts.push((name, part(root, &inner, false)));
            want.extend(hits);
        }
        let (results, warnings) = run(&parts);
        for (t, text) in want {
            assert!(has(&results, t.clone(), text), "{t:?} {text} が無い");
        }
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn truncated_document_keeps_every_hit_and_warns_with_the_part_path() {
        let (results, warnings) = run(&[("word/document.xml", doc_part(true))]);
        for (t, text) in doc_hits() {
            assert!(has(&results, t.clone(), text), "{t:?} {text} が無い");
        }
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("XML が途中で壊れています")
                && warnings[0].contains("word/document.xml"),
            "{warnings:?}"
        );
    }

    #[test]
    fn malformed_document_keeps_earlier_hits_and_warns() {
        // 終了タグの不一致（Eof ではなく quick-xml の Err で止まる形）
        let xml = format!(
            "<w:document {NS}><w:body><w:p><w:r><w:t>zzdocpara</w:t></w:r></w:p></w:x></w:body></w:document>"
        );
        let (results, warnings) = run(&[("word/document.xml", xml)]);
        assert!(has(&results, ItemType::Paragraph, "zzdocpara"));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("XML が途中で壊れています")
                && warnings[0].contains("word/document.xml"),
            "{warnings:?}"
        );
    }

    #[test]
    fn each_truncated_side_part_warns_with_its_own_path_and_keeps_its_hits() {
        for (name, root, inner, hits) in side_parts() {
            // 本文は整形式。切れているのはこのパートだけ
            let (results, warnings) = run(&[
                ("word/document.xml", doc_part(false)),
                (name, part(root, &inner, true)),
            ]);
            for (t, text) in hits {
                assert!(
                    has(&results, t.clone(), text),
                    "{name}: {t:?} {text} が無い"
                );
            }
            assert_eq!(warnings.len(), 1, "{name}: {warnings:?}");
            assert!(
                warnings[0].contains("XML が途中で壊れています") && warnings[0].contains(name),
                "{name}: {warnings:?}"
            );
            // 警告は 1 件にまとまる。切れていない本文のパスが混ざらないこと（別パート名で記録する誤りの検知）
            assert!(
                !warnings[0].contains("word/document.xml"),
                "{name}: {warnings:?}"
            );
            // 切れたパートは 1 つだけ。空のパート名などで余分に記録していないこと
            assert_eq!(
                warnings[0].matches("XML が途中で壊れています").count(),
                1,
                "{name}: {warnings:?}"
            );
        }
    }

    #[test]
    fn every_extractor_returns_err_with_its_partial_when_the_xml_is_cut() {
        use crate::xml_util::XmlTruncated;
        let cut = doc_part(true);
        let f = RunFilter::default();
        let eof = XmlTruncated::UnexpectedEof { open: 2 };

        let t = extract_paragraphs(&cut, f).unwrap_err();
        assert!(
            t.partial.contains(&"zzdocpara".to_string()),
            "{:?}",
            t.partial
        );
        assert_eq!(t.cause, eof);

        let t = extract_table_cells(&cut, f).unwrap_err();
        assert!(
            t.partial.iter().any(|c| c.3 == "zzdoccell"),
            "{:?}",
            t.partial
        );
        assert_eq!(t.cause, eof);

        let t = extract_textboxes(&cut, f).unwrap_err();
        assert_eq!(t.partial, vec!["zzdocbox".to_string()]);
        assert_eq!(t.cause, eof);

        let t = extract_tracked_deletions(&cut).unwrap_err();
        assert_eq!(t.partial, vec!["zzdocdel".to_string()]);
        assert_eq!(t.cause, eof);

        let comments = part(
            "comments",
            "<w:comment><w:p><w:r><w:t>zzcmtbody</w:t></w:r></w:p></w:comment>",
            true,
        );
        let t = extract_comments(&comments).unwrap_err();
        assert_eq!(t.partial, vec!["zzcmtbody".to_string()]);
        assert_eq!(t.cause, XmlTruncated::UnexpectedEof { open: 1 });
    }

    #[test]
    fn truncated_document_rels_warn_with_the_rels_path_and_keep_the_partial_targets() {
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/chart" Target="charts/chart1.xml"/>"#;
        let chart = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:p><a:r><a:t>zzchart</a:t></a:r></a:p></c:chartSpace>"#;
        let (results, warnings) = run(&[
            ("word/document.xml", doc_part(false)),
            ("word/_rels/document.xml.rels", rels.to_string()),
            ("word/charts/chart1.xml", chart.to_string()),
        ]);
        assert!(
            results.iter().any(|r| r.full_value == "zzchart"),
            "切れる前の参照は辿る: {:?}",
            results.iter().map(|r| &r.full_value).collect::<Vec<_>>()
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("word/_rels/document.xml.rels")
                && warnings[0].contains("XML が途中で壊れています"),
            "{warnings:?}"
        );
    }
}

/// 1 回の解析（`parse_body`・`parse_story`）の結果が、種類ごとに解析した結果と一致すること
#[cfg(test)]
mod single_pass_tests {
    use super::*;
    use crate::xml_util::{collect_shape_attr_values, split_result};

    /// 集めるものをすべて含む本文。表の中のテキストボックス、非表示の図形、取り消し線、
    /// 隠し文字、削除範囲の中の空要素の `<w:del/>`、閉じていないフィールドを含む
    const BODY: &str = concat!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" "#,
        r#"xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" "#,
        r#"xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" "#,
        r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><w:body>"#,
        r#"<w:p><w:r><w:t>A&amp;B</w:t></w:r><w:r><w:rPr><w:strike/></w:rPr><w:t>消</w:t></w:r>"#,
        r#"<w:r><w:rPr><w:vanish/></w:rPr><w:t>隠</w:t></w:r><w:r><w:br/><w:t><![CDATA[<c>]]></w:t></w:r></w:p>"#,
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>表</w:t></w:r><w:r><w:rPr><w:strike/></w:rPr><w:t>消</w:t></w:r><w:r><wps:txbx><w:p><w:r><w:t>箱</w:t></w:r>"#,
        r#"<w:r><w:rPr><w:vanish/></w:rPr><w:t>隠</w:t></w:r></w:p>"#,
        r#"</wps:txbx></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>XE "索引"</w:instrText></w:r>"#,
        r#"<w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText>HYPERLINK "u"</w:instrText></w:r></w:p>"#,
        r#"<wp:docPr id="1" name="図1" descr="説明"/><wp:docPr id="2" name="非表示" descr="隠れた説明" hidden="1"/>"#,
        r#"<mc:AlternateContent><mc:Fallback><wp:docPr id="3" name="予備" descr="予備の説明"/></mc:Fallback></mc:AlternateContent>"#,
        r#"<w:p><w:del><w:r><w:delText>削</w:delText></w:r><w:del/><w:r><w:delText>除</w:delText></w:r></w:del></w:p>"#,
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>XE "未完"</w:instrText></w:r></w:p>"#,
        r#"</w:body></w:document>"#,
    );

    fn assert_same(xml: &str, filter: RunFilter, exclude_hidden: bool) {
        let parts = parse_body(xml, filter, exclude_hidden);
        assert_eq!(
            split_result(parts.paragraphs),
            split_result(extract_paragraphs(xml, filter)),
            "{xml}"
        );
        assert_eq!(
            split_result(parts.cells),
            split_result(extract_table_cells(xml, filter)),
            "{xml}"
        );
        assert_eq!(
            split_result(parts.textboxes),
            split_result(extract_textboxes(xml, filter)),
            "{xml}"
        );
        assert_eq!(
            split_result(parts.fields),
            split_result(extract_field_code_texts(xml)),
            "{xml}"
        );
        for (got, attr_name) in [(parts.descrs, "descr"), (parts.names, "name")] {
            assert_eq!(
                split_result(got),
                split_result(collect_shape_attr_values(
                    xml,
                    &["docPr"],
                    attr_name,
                    exclude_hidden
                )),
                "{xml}"
            );
        }
        assert_eq!(
            split_result(parts.deletions),
            split_result(extract_tracked_deletions(xml)),
            "{xml}"
        );
        let story = parse_story(xml, filter);
        assert_eq!(
            split_result(story.paragraphs),
            split_result(extract_paragraphs(xml, filter)),
            "{xml}"
        );
        assert_eq!(
            split_result(story.cells),
            split_result(extract_table_cells(xml, filter)),
            "{xml}"
        );
    }

    #[test]
    fn single_pass_matches_separate_parses_at_every_cut() {
        for cut in (0..=BODY.len()).filter(|&i| BODY.is_char_boundary(i)) {
            for (skip_strikethrough, exclude_hidden) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                let filter = RunFilter {
                    skip_strikethrough,
                    exclude_hidden,
                };
                assert_same(&BODY[..cut], filter, exclude_hidden);
            }
        }
    }

    /// 比較の相手が空同士にならないこと
    #[test]
    fn single_pass_collects_every_kind() {
        let parts = parse_body(BODY, RunFilter::default(), false);
        assert_eq!(parts.paragraphs.unwrap(), ["A&B消隠\n<c>"]);
        assert_eq!(parts.cells.unwrap().len(), 1);
        assert_eq!(parts.textboxes.unwrap(), ["箱隠"]);
        assert_eq!(parts.fields.unwrap(), ["索引", "u", "未完"]);
        assert_eq!(parts.descrs.unwrap(), ["説明", "隠れた説明"]);
        assert_eq!(parts.names.unwrap(), ["図1", "非表示"]);
        assert_eq!(parts.deletions.unwrap(), ["削除"]);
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
        let path = dir.path().join("test.docx");
        crate::hits::testing::write_zip(
            &path,
            &[(
                "word/document.xml",
                r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>hit-one</w:t></w:r></w:p><w:p><w:r><w:t>hit-two</w:t></w:r></w:p><w:p><w:r><w:t>hit-three</w:t></w:r></w:p></w:body></w:document>"#,
            )],
        );
        let pattern = regex::Regex::new("hit-").unwrap();
        assert_cut_after(2, |limit| {
            search_docx_with_limit(&path, &SearchCriteria::default(), &pattern, limit).unwrap()
        });
    }
}

/// 展開の合計の上限（S-23）を超えたパートは読まず、読めた分を検索する。
#[cfg(test)]
mod total_limit_tests {
    use super::*;

    #[test]
    fn a_part_over_the_total_limit_is_warned_and_the_read_parts_are_searched() {
        let body = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>hit-body</w:t></w:r></w:p></w:body></w:document>"#;
        let header = r#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>hit-header</w:t></w:r></w:p></w:hdr>"#;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.docx");
        crate::hits::testing::write_zip(
            &path,
            &[("word/document.xml", body), ("word/header1.xml", header)],
        );
        let pattern = regex::Regex::new("hit-").unwrap();
        let (results, warnings) = search_docx_with_limits(
            &path,
            &SearchCriteria::default(),
            &pattern,
            MAX_HIT_BYTES,
            body.len() as u64,
        )
        .unwrap();
        let values: Vec<&str> = results.iter().map(|r| r.full_value.as_str()).collect();
        assert_eq!(values, ["hit-body"]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("word/header1.xml を読むと、展開後の合計が"),
            "{warnings:?}"
        );
    }
}
