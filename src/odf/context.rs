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
#[derive(Debug, Default)]
pub(crate) struct StrikeStack(Vec<bool>);

impl StrikeStack {
    /// いまの位置の文字に取り消し線が付くか
    pub fn struck(&self) -> bool {
        self.0.last().copied().unwrap_or(false)
    }

    /// `skip` が偽なら何も積まないので、[`StrikeStack::struck`] は常に偽になる
    #[inline]
    pub fn on_start(&mut self, e: &BytesStart<'_>, styles: &Styles<'_>, skip: bool) {
        if !skip {
            return;
        }
        match e.local_name().as_ref() {
            // リンク（`text:a`）とルビの文字も文字のスタイルを指す。指定のないものは、外側の指定を引き継ぐ
            "span" | "a" | "ruby-text" => {
                let struck = styles.strike(e).unwrap_or_else(|| self.struck());
                self.0.push(struck);
            }
            // スパンの中の段落は、コメント・脚注・図形などの内容なので、外側の取り消し線が付かない
            "p" | "h" => self.0.push(false),
            _ => {}
        }
    }

    #[inline]
    pub fn on_end(&mut self, e: &BytesEnd<'_>) {
        // 取り消し線を除かないときは、常に空
        if self.0.is_empty() {
            return;
        }
        if matches!(
            e.local_name().as_ref(),
            "span" | "a" | "ruby-text" | "p" | "h"
        ) {
            self.0.pop();
        }
    }
}
