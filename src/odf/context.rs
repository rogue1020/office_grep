use quick_xml::events::{BytesEnd, BytesStart};

use super::styles::Styles;
use crate::result::ItemType;

/// ODF 段落コンテキストを一括管理する struct。
/// `outer` / `inner` 領域の状態、および脚注/文末脚注による退避状態を保持する。
#[derive(Debug)]
pub(crate) struct ParagraphState {
    /// 段落のネスト深さ（最外段落で 0 → 1 に上がり、終了で 0 に戻る）
    pub depth: u32,
    /// 段落テキストバッファ
    pub buf: String,
    /// MatchResult::sheet_or_section に対応
    pub section: String,
    /// MatchResult::item_type に対応
    pub itype: ItemType,
    /// MatchResult::location に対応
    pub loc: String,
}

impl Default for ParagraphState {
    fn default() -> Self {
        Self {
            depth: 0,
            buf: String::new(),
            section: String::new(),
            itype: ItemType::Paragraph,
            loc: String::new(),
        }
    }
}

impl ParagraphState {
    /// 段落開始時にバッファとメタ情報を初期化する
    pub fn begin(&mut self, section: String, itype: ItemType, loc: String) {
        self.depth += 1;
        if self.depth == 1 {
            self.buf.clear();
            self.section = section;
            self.itype = itype;
            self.loc = loc;
        }
    }

    /// ネストした段落で深さだけインクリメントする（メタ情報更新なし）。
    /// コメント注釈内のネスト段落など、セクション情報が不要な場合に使う。
    pub fn push_depth(&mut self) {
        self.depth += 1;
    }

    /// 段落終了時に深さを減らす。最外段落が閉じたとき `true` を返す
    pub fn end(&mut self) -> bool {
        if self.depth > 0 {
            self.depth -= 1;
        }
        self.depth == 0
    }
}

/// 取り消し線の有無を、文字のスタイルを指す要素（スパン・リンク・ルビの文字）と段落ごとに積む。3 形式と odp のマスターで共用する。
///
/// ハンドラーは、条件を付けずにすべての開始と終了を渡す（積み下ろしがずれないように）。
/// ods のハンドラーは、セルの開始を渡した直後に [`StrikeStack::enter_cell`] も呼ぶ。
#[derive(Debug, Default)]
pub(crate) struct StrikeStack {
    stack: Vec<bool>,
    /// 開いているセル。入れ子の表に備えて積む
    cells: Vec<Cell>,
}

#[derive(Debug)]
struct Cell {
    /// このセルの直接の子の段落に使う値
    struck: bool,
    /// セルの中で開いている要素の数。段落の開始を数えて 1 なら、セルの直接の子
    open: u32,
}

impl StrikeStack {
    /// いまの位置の文字に取り消し線が付くか
    pub fn struck(&self) -> bool {
        self.stack.last().copied().unwrap_or(false)
    }

    /// いま開始を渡した要素をセルとして扱う。`struck` は直接の子の段落に使う値。
    /// セルの終了は [`StrikeStack::on_end`] が見分けるので、対になる呼び出しはない。
    /// 取り消し線を除くときだけ呼ぶ
    pub fn enter_cell(&mut self, struck: bool) {
        self.cells.push(Cell { struck, open: 0 });
    }

    /// `skip` が偽なら何も積まないので、[`StrikeStack::struck`] は常に偽になる
    #[inline]
    pub fn on_start(&mut self, e: &BytesStart<'_>, styles: &Styles<'_>, skip: bool) {
        if skip {
            self.push(e, styles);
        }
    }

    #[inline]
    pub fn on_end(&mut self, e: &BytesEnd<'_>) {
        // 取り消し線を除かないときは、どちらも常に空
        if !self.stack.is_empty() || !self.cells.is_empty() {
            self.pop(e);
        }
    }

    /// 除かないときの呼び出し元を小さく保つため、展開させない
    #[inline(never)]
    fn push(&mut self, e: &BytesStart<'_>, styles: &Styles<'_>) {
        if let Some(cell) = self.cells.last_mut() {
            cell.open += 1;
        }
        match e.local_name().as_ref() {
            // リンク（`text:a`）とルビの文字も文字のスタイルを指す。指定のないものは、外側の指定を引き継ぐ
            "span" | "a" | "ruby-text" => {
                let struck = styles.strike(e).unwrap_or_else(|| self.struck());
                self.stack.push(struck);
            }
            // スパンや段落の中の段落は、コメント・脚注・図形などの内容なので、外側の取り消し線が付かない。
            // 自分のスタイルに指定がなければ、セルの直接の子の段落だけがセルの値を使う
            "p" | "h" => {
                let struck = styles.paragraph_strike(e).unwrap_or_else(|| {
                    self.cells
                        .last()
                        .is_some_and(|cell| cell.open == 1 && cell.struck)
                });
                self.stack.push(struck);
            }
            _ => {}
        }
    }

    #[inline(never)]
    fn pop(&mut self, e: &BytesEnd<'_>) {
        // 中で開いている要素がないときの終了は、そのセル自身の終了
        if self.cells.last().is_some_and(|cell| cell.open == 0) {
            self.cells.pop();
        }
        if let Some(cell) = self.cells.last_mut() {
            cell.open = cell.open.saturating_sub(1);
        }
        if matches!(
            e.local_name().as_ref(),
            "span" | "a" | "ruby-text" | "p" | "h"
        ) {
            self.stack.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::odf::styles::StyleMap;
    use crate::xml_util::{XmlParseHandler, run_xml_loop};

    /// `c` をセルとして扱い（`s="1"` なら線あり）、文字ごとに取り消し線の有無を記録する
    struct Recorder<'a> {
        styles: Styles<'a>,
        strike: StrikeStack,
        seen: Vec<(String, bool)>,
    }

    impl XmlParseHandler for Recorder<'_> {
        fn on_start(&mut self, e: &BytesStart<'_>) {
            self.strike.on_start(e, &self.styles, true);
            if e.local_name().as_ref() == "c" {
                let struck = e.attributes().flatten().any(|a| a.value.as_ref() == "1");
                self.strike.enter_cell(struck);
            }
        }
        fn on_empty(&mut self, e: &BytesStart<'_>) {
            self.on_start(e);
            self.on_end(&e.to_end());
        }
        fn on_text(&mut self, text: &str) {
            self.seen.push((text.to_string(), self.strike.struck()));
        }
        fn on_end(&mut self, e: &BytesEnd<'_>) {
            self.strike.on_end(e);
        }
    }

    fn struck_texts(xml: &str) -> Vec<String> {
        let common = StyleMap::default();
        let mut handler = Recorder {
            styles: Styles::for_content(&common, true, false),
            strike: StrikeStack::default(),
            seen: Vec::new(),
        };
        run_xml_loop(xml, &mut handler).unwrap();
        assert!(handler.strike.stack.is_empty(), "{xml}");
        assert!(handler.strike.cells.is_empty(), "{xml}");
        handler
            .seen
            .into_iter()
            .filter_map(|(text, struck)| struck.then_some(text))
            .collect()
    }

    #[test]
    fn only_direct_paragraphs_take_the_cell_value() {
        let xml =
            r#"<r><c s="1"><p>a</p><x><p>b</p></x><p>c<x><p>d</p></x></p><h>e</h></c><p>f</p></r>"#;
        assert_eq!(struck_texts(xml), ["a", "c", "e"]);
    }

    #[test]
    fn nested_cells_restore_the_outer_cell() {
        let xml = r#"<r><c s="1"><t><c s="0"><p>a</p></c><c s="1"><p>b</p></c></t><p>c</p></c><c s="0"><p>d</p></c></r>"#;
        assert_eq!(struck_texts(xml), ["b", "c"]);
    }

    #[test]
    fn empty_elements_keep_the_cell_depth() {
        let xml = r#"<r><c s="1"/><p>a</p><c s="1"><x/><c s="0"/><p>b</p></c><p>c</p></r>"#;
        assert_eq!(struck_texts(xml), ["b"]);
    }
}
