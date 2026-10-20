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
