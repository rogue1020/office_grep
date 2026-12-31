use quick_xml::events::{BytesEnd, BytesStart};

/// 属性値の XML エスケープを解除して String に変換する。
/// Reader が手元にない場面（`XmlParseHandler` コールバック内など）向けの共通ヘルパー。
/// free 関数 `quick_xml::escape::unescape` を使う（`Attribute::unescape_value()` 系は
/// quick-xml 0.40 で非推奨。Reader がある箇所は `normalized_value` を使用する）。
///
/// quick-xml 0.42 で `Attribute::value` が `Cow<str>` になったため UTF-8 検証は不要になった。
///
/// `&名前;` の参照は本文と同じ規則（[`crate::zip_util::resolve_ref`]）で戻す。
/// 未定義の参照は原文のまま、不正な C0 の数値文字参照も原文のまま（マッチマーカー `\x01`
/// への化けを避ける）。`;` で閉じない `&` はそのまま残す。`quick_xml::escape::unescape` は
/// こうした入力で `Err` になり、値全体が空になって検索漏れになるため使わない。
pub(crate) fn attr_str(value: &str) -> String {
    if !value.contains('&') {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        // 参照は次の `;` で閉じる。その前に別の `&` が来たら、最初の `&` は裸の `&`
        match after.find([';', '&']) {
            Some(end) if after.as_bytes()[end] == b';' => {
                let name = &after[..end];
                out.push_str(&crate::zip_util::resolve_ref(
                    &quick_xml::events::BytesRef::new(name),
                ));
                rest = &after[end + 1..];
            }
            _ => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// WordprocessingML の ST_OnOff 属性を持つ要素（`<w:strike>` / `<w:vanish>` 等）から
/// ON/OFF を判定する。
/// `val="0"` / `val="false"` → `false`（明示的 OFF）、それ以外（属性なし・無効値含む）→ `true`
///
/// WML 仕様では `val` 属性省略時は ON を意味するため、`None` も `true` を返す。
/// 無効な属性値も同様に ON として扱う（仕様外の値を無効化属性とは見なさない）。
pub(crate) fn wml_is_on(e: &BytesStart) -> bool {
    !e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == "val")
        .is_some_and(|a| a.value == "0" || a.value == "false")
}

/// DrawingML の `<a:rPr>` 要素から取り消し線フラグを返す。
/// `strike="sngStrike"` / `strike="dblStrike"` → `true`、それ以外（属性なし含む）→ `false`
pub(crate) fn dml_is_strike(e: &BytesStart) -> bool {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == "strike")
        .map(|a| a.value == "sngStrike" || a.value == "dblStrike")
        .unwrap_or(false)
}

/// run 単位のテキスト除外条件。
///
/// bool を複数並べて引数で渡すと呼び出し側で取り違えても型エラーにならないため、
/// 名前付きフィールドを持つ構造体で渡す。
///
/// `pub`（`pub(crate)` ではない）: `word::docx::extract_paragraphs()` が `pub fn` で
/// 統合テストから呼ばれており、`pub(crate)` だと E0446 になる。
#[derive(Default, Clone, Copy)]
pub struct RunFilter {
    /// `<w:strike>` を持つ run のテキストを除外する
    pub skip_strikethrough: bool,
    /// `<w:vanish>`（隠し文字）を持つ run のテキストを除外する
    pub exclude_hidden: bool,
}

/// WML run-level テキスト収集ヘルパー（`<w:r>` / `<w:rPr>` / `<w:strike>` / `<w:vanish>` / `<w:t>`）。
///
/// # 使い方
/// ```ignore
/// let mut run = WmlRunState::new(filter);
/// // Start/Empty イベント: コンテナ有効フラグを渡す
/// run.on_start(&e, in_para);
/// // Text イベント: run.in_t が true のときのみ呼ぶ
/// if run.in_t { run.on_text(&text); }
/// // End イベント: Some(text) が返ったときバッファに追記する
/// if let Some(t) = run.on_end(&e) { buf.push_str(&t); }
/// ```
#[derive(Default)]
pub(crate) struct WmlRunState {
    filter: RunFilter,
    in_r: bool,
    in_rpr: bool,
    run_strike: bool,
    run_vanish: bool,
    pub in_t: bool,
    t_buf: String,
    /// `<w:r>` `<w:txbxContent>` `<w:rPrChange>` `<m:ctrlPr>` ごとに退避した外側の状態。run の中の
    /// テキストボックスなどで入れ子になるため、終了で戻す
    outer: Vec<SavedRun>,
}

/// `WmlRunState` が `<w:r>` などの開始で退避する状態
struct SavedRun {
    in_r: bool,
    in_rpr: bool,
    run_strike: bool,
    run_vanish: bool,
}

impl WmlRunState {
    /// 除外条件を保持した状態を作る。
    pub fn new(filter: RunFilter) -> Self {
        Self {
            filter,
            ..Default::default()
        }
    }

    fn save_run(&mut self) {
        self.outer.push(SavedRun {
            in_r: self.in_r,
            in_rpr: self.in_rpr,
            run_strike: self.run_strike,
            run_vanish: self.run_vanish,
        });
    }

    /// Start/Empty イベントを処理する。`in_container` は呼び出し元コンテナの有効フラグ。
    pub fn on_start(&mut self, e: &BytesStart, in_container: bool) {
        match e.local_name().as_ref() {
            // 受け付けない run も退避する。中の `<w:rPr>` が外側の書式を書き換えないように
            "r" => {
                self.save_run();
                if in_container {
                    self.in_r = true;
                    self.in_rpr = false;
                    self.run_strike = false;
                    self.run_vanish = false;
                }
            }
            // テキストボックスの中の `<w:rPr>` は、段落記号・コンテンツコントロール・数式なども
            // 持つ。`<w:rPrChange>` の中のものは変更前の書式、`<m:ctrlPr>` の中のものは数式の
            // 制御文字の書式。どれも外側の run の書式ではない
            "txbxContent" | "rPrChange" | "ctrlPr" => {
                self.save_run();
                self.in_r = false;
                self.in_rpr = false;
            }
            "rPr" if self.in_r => {
                self.in_rpr = true;
            }
            "strike" if self.in_rpr => {
                self.run_strike = wml_is_on(e);
            }
            "vanish" if self.in_rpr => {
                self.run_vanish = wml_is_on(e);
            }
            "t" if in_container => {
                self.in_t = true;
                self.t_buf.clear();
            }
            _ => {}
        }
    }

    /// Text イベントのデータを蓄積する（`in_t` が true のときのみ呼ぶこと）。
    pub fn on_text(&mut self, text: &str) {
        self.t_buf.push_str(text);
    }

    /// End イベントを処理する。
    /// `</t>` でテキストが確定したとき `Some(text)` を返し、バッファを空にする。
    /// `on_start` で受け付けていない `<t>` の終了タグには `None` を返す
    /// （前の文字列を返すと、空の `<t></t>` を並べるだけで何度でも複製させられる）。
    /// `RunFilter` の条件に該当する run（取り消し線・隠し文字）は `None` を返す。
    pub fn on_end(&mut self, e: &BytesEnd) -> Option<String> {
        match e.local_name().as_ref() {
            "rPr" => {
                self.in_rpr = false;
                None
            }
            "t" if self.in_t => {
                self.in_t = false;
                let text = std::mem::take(&mut self.t_buf);
                let excluded = (self.filter.skip_strikethrough && self.run_strike)
                    || (self.filter.exclude_hidden && self.run_vanish);
                (!excluded).then_some(text)
            }
            "r" | "txbxContent" | "rPrChange" | "ctrlPr" => {
                if let Some(saved) = self.outer.pop() {
                    self.in_r = saved.in_r;
                    self.in_rpr = saved.in_rpr;
                    self.run_strike = saved.run_strike;
                    self.run_vanish = saved.run_vanish;
                }
                None
            }
            _ => None,
        }
    }
}

/// DML run-level テキスト収集ヘルパー（`<a:r>` `<a:fld>` / `<a:rPr>` / `<a:t>`）。
/// `<a:fld>`（日付・スライド番号などのフィールド）は `<a:r>` と同じく run として扱う。
///
/// WML と異なり、取り消し線フラグは `<a:rPr>` の `strike` 属性で直接判定する
/// (`in_rpr` フィールド不要)。
///
/// `RunFilter` を取らないのは意図的: DrawingML に隠し文字（`w:vanish` 相当）の
/// 概念がなく、未使用フィールドを持つだけになるため。
#[derive(Default)]
pub(crate) struct DmlRunState {
    pub in_r: bool,
    pub run_strike: bool,
    pub in_t: bool,
    t_buf: String,
}

impl DmlRunState {
    pub fn on_start(&mut self, e: &BytesStart, in_container: bool) {
        match e.local_name().as_ref() {
            "r" | "fld" if in_container => {
                self.in_r = true;
                self.run_strike = false;
            }
            "rPr" if self.in_r => {
                self.run_strike = dml_is_strike(e);
            }
            "t" if in_container => {
                self.in_t = true;
                self.t_buf.clear();
            }
            _ => {}
        }
    }

    pub fn on_text(&mut self, text: &str) {
        self.t_buf.push_str(text);
    }

    pub fn on_end(&mut self, e: &BytesEnd, skip_strikethrough: bool) -> Option<String> {
        match e.local_name().as_ref() {
            // 受け付けていない `<t>` の終了タグは無視する（`WmlRunState::on_end` と同じ）
            "t" if self.in_t => {
                self.in_t = false;
                let text = std::mem::take(&mut self.t_buf);
                (!(skip_strikethrough && self.run_strike)).then_some(text)
            }
            "r" | "fld" if self.in_r => {
                self.in_r = false;
                None
            }
            _ => None,
        }
    }
}

// 状態遷移:
// <a:p>          → in_para=true, para_buf.clear()
//   <a:br>       → para_buf に "\n" を追加
//   <a:r>/<a:t>  → DmlRunState が管理（in_t, run_strike）
//   text          → run.in_t のとき DmlRunState に蓄積
// </a:p>         → para_buf を paragraphs に push して in_para=false
pub(crate) struct DmlParagraphHandler {
    skip_strikethrough: bool,
    paragraphs: Vec<String>,
    in_para: bool,
    run: DmlRunState,
    para_buf: TextBuffer,
}

impl DmlParagraphHandler {
    pub(crate) fn new(skip_strikethrough: bool) -> Self {
        Self {
            skip_strikethrough,
            paragraphs: Vec::new(),
            in_para: false,
            run: DmlRunState::default(),
            para_buf: TextBuffer::default(),
        }
    }

    /// 集めた段落
    pub(crate) fn into_results(self) -> Vec<String> {
        self.paragraphs
    }

    /// 開いている段落を閉じ、空でなければ結果に加える
    fn end_paragraph(&mut self) {
        if let Some(para) = self.para_buf.take() {
            self.paragraphs.push(para);
        }
        self.in_para = false;
    }
}

impl XmlParseHandler for DmlParagraphHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "p" => {
                self.in_para = true;
                self.para_buf.clear();
            }
            "br" if self.in_para => {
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
        match e.local_name().as_ref() {
            "p" if self.in_para => self.end_paragraph(),
            _ => {
                if let Some(t) = self.run.on_end(e, self.skip_strikethrough) {
                    self.para_buf.push(&t);
                }
            }
        }
    }
}

/// DrawingML の文字列を `<a:p>` 単位で取り出す。run に分かれた `<a:t>` は連結し、
/// `<a:br>` は改行にする。空の段落は返さない。
/// skip_strikethrough=true のとき `<a:rPr strike="sngStrike/dblStrike">` を持つ run を除外する。
///
/// 打ち切られた場合の `partial` には、閉じていない最後の段落も、読めた文字の分まで含める。
pub(crate) fn extract_dml_paragraphs(
    xml: &str,
    skip_strikethrough: bool,
) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let mut handler = DmlParagraphHandler::new(skip_strikethrough);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.paragraphs)
}

/// DrawingML の段落を読む 4 か所（図形・グラフ・SmartArt・モダンコメント）のテストで使う段落
#[cfg(test)]
pub(crate) mod dml_test_xml {
    /// 2 つの run に分かれた語、空の段落 2 種、改行を含む段落
    pub(crate) const PARAGRAPHS: &str = concat!(
        "<a:p><a:r><a:t>検</a:t></a:r><a:r><a:t>索</a:t></a:r></a:p>",
        "<a:p/>",
        "<a:p><a:r><a:t></a:t></a:r></a:p>",
        "<a:p><a:r><a:t>line1</a:t></a:r><a:br/><a:r><a:t>line2</a:t></a:r></a:p>",
    );
    pub(crate) const EXPECTED: [&str; 2] = ["検索", "line1\nline2"];
    /// 閉じた段落の後、2 つの `a:t` を閉じ、3 つ目の `a:t` の途中で切れる。読めた文字はすべて返す
    pub(crate) const CUT: &str = concat!(
        "<a:p><a:r><a:t>done</a:t></a:r></a:p>",
        "<a:p><a:r><a:t>AB</a:t></a:r><a:r><a:t>CD</a:t></a:r><a:r><a:t>part",
    );
    pub(crate) const CUT_EXPECTED: [&str; 2] = ["done", "ABCDpart"];
}

#[cfg(test)]
mod tests {
    use super::*;
    use quick_xml::Reader;
    use quick_xml::events::Event;

    /// XML 文字列から最初の Empty/Start イベントを取り出す
    fn first_elem(xml: &str) -> quick_xml::events::BytesStart<'static> {
        let mut reader = Reader::from_str(xml);
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                    return e.into_owned();
                }
                Ok(Event::Eof) | Err(_) => panic!("要素が見つかりません: {}", xml),
                _ => {}
            }
        }
    }

    // ─── wml_is_on ──────────────────────────────────────

    /// `t` の開始を受け付けていない状態で `</t>` が来ても、前の文字列を返さない
    #[test]
    fn wml_run_state_ignores_end_tag_without_accepted_start() {
        let t = BytesEnd::new("t");
        let mut run = WmlRunState::default();
        run.on_start(&first_elem("<t/>"), true);
        run.on_text("X");
        assert_eq!(run.on_end(&t).as_deref(), Some("X"));
        run.on_start(&first_elem("<t/>"), false);
        assert_eq!(run.on_end(&t), None);
        assert!(run.t_buf.is_empty(), "取り出した後は空にする");
    }

    #[test]
    fn wml_run_state_empties_buffer_of_excluded_run() {
        let mut run = WmlRunState::new(RunFilter {
            skip_strikethrough: true,
            exclude_hidden: false,
        });
        run.on_start(&first_elem("<r/>"), true);
        run.on_start(&first_elem("<rPr/>"), true);
        run.on_start(&first_elem("<strike/>"), true);
        run.on_start(&first_elem("<t/>"), true);
        run.on_text("X");
        assert_eq!(run.on_end(&BytesEnd::new("t")), None);
        assert!(run.t_buf.is_empty());
    }

    /// 入れ子の run の書式は外側に影響せず、受け付けていない `</r>` は何も変えない
    #[test]
    fn wml_run_state_restores_outer_run_after_nested_run() {
        let filter = RunFilter {
            skip_strikethrough: true,
            exclude_hidden: false,
        };
        let text_of = |run: &mut WmlRunState| {
            run.on_start(&first_elem("<t/>"), true);
            run.on_text("X");
            run.on_end(&BytesEnd::new("t"))
        };
        for accepted in [true, false] {
            let mut run = WmlRunState::new(filter);
            run.on_start(&first_elem("<r/>"), true);
            run.on_start(&first_elem("<r/>"), accepted);
            run.on_start(&first_elem("<rPr/>"), true);
            run.on_start(&first_elem("<strike/>"), true);
            run.on_end(&BytesEnd::new("rPr"));
            run.on_end(&BytesEnd::new("r"));
            assert_eq!(text_of(&mut run).as_deref(), Some("X"), "{accepted}");
        }

        let mut run = WmlRunState::new(filter);
        run.on_end(&BytesEnd::new("r"));
        run.on_start(&first_elem("<r/>"), true);
        run.on_start(&first_elem("<rPr/>"), true);
        run.on_start(&first_elem("<strike/>"), true);
        assert_eq!(text_of(&mut run), None);
    }

    #[test]
    fn dml_run_state_ignores_end_tag_without_accepted_start() {
        let t = BytesEnd::new("t");
        let mut run = DmlRunState::default();
        run.on_start(&first_elem("<t/>"), true);
        run.on_text("X");
        assert_eq!(run.on_end(&t, false).as_deref(), Some("X"));
        run.on_start(&first_elem("<t/>"), false);
        assert_eq!(run.on_end(&t, false), None);
        assert!(run.t_buf.is_empty(), "取り出した後は空にする");
    }

    #[test]
    fn dml_run_state_empties_buffer_of_excluded_run() {
        let mut run = DmlRunState::default();
        run.on_start(&first_elem("<r/>"), true);
        run.on_start(&first_elem("<rPr strike=\"sngStrike\"/>"), true);
        run.on_start(&first_elem("<t/>"), true);
        run.on_text("X");
        assert_eq!(run.on_end(&BytesEnd::new("t"), true), None);
        assert!(run.t_buf.is_empty());
    }

    #[test]
    fn wml_on_no_attr_is_true() {
        assert!(wml_is_on(&first_elem("<strike/>")), "属性なし → ON");
    }

    #[test]
    fn wml_on_val_0_is_false() {
        assert!(
            !wml_is_on(&first_elem("<strike val=\"0\"/>")),
            "val=0 → OFF"
        );
    }

    #[test]
    fn wml_on_val_false_is_false() {
        assert!(
            !wml_is_on(&first_elem("<strike val=\"false\"/>")),
            "val=false → OFF"
        );
    }

    #[test]
    fn wml_on_val_1_is_true() {
        assert!(wml_is_on(&first_elem("<strike val=\"1\"/>")), "val=1 → ON");
    }

    // ─── dml_is_strike ──────────────────────────────────

    #[test]
    fn dml_no_strike_attr_is_false() {
        assert!(
            !dml_is_strike(&first_elem("<rPr/>")),
            "strike 属性なし → false"
        );
    }

    #[test]
    fn dml_sng_strike_is_true() {
        assert!(
            dml_is_strike(&first_elem("<rPr strike=\"sngStrike\"/>")),
            "sngStrike → true"
        );
    }

    #[test]
    fn dml_dbl_strike_is_true() {
        assert!(
            dml_is_strike(&first_elem("<rPr strike=\"dblStrike\"/>")),
            "dblStrike → true"
        );
    }

    #[test]
    fn dml_nostrike_is_false() {
        assert!(
            !dml_is_strike(&first_elem("<rPr strike=\"noStrike\"/>")),
            "noStrike → false"
        );
    }

    // ─── WmlRunState ────────────────────────────────────

    /// 取り消し線を除外する `RunFilter`
    fn skip_strike() -> RunFilter {
        RunFilter {
            skip_strikethrough: true,
            ..Default::default()
        }
    }

    /// 隠し文字（`<w:vanish>`）を除外する `RunFilter`
    fn exclude_hidden() -> RunFilter {
        RunFilter {
            exclude_hidden: true,
            ..Default::default()
        }
    }

    /// `<w:p>` を段落コンテナとして `WmlRunState` を駆動する。
    /// `RunFilter` をそのまま受け取る（片方のフラグだけ露出させると
    /// もう片方の分岐が lib テストから一度も踏まれない）。
    fn run_wml_para(xml: &str, filter: RunFilter) -> Vec<String> {
        let mut reader = Reader::from_str(xml);
        reader.config_mut().trim_text(false);
        let mut paras = Vec::new();
        let mut in_para = false;
        let mut run = WmlRunState::new(filter);
        let mut buf = String::new();
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                    "p" => {
                        in_para = true;
                        buf.clear();
                    }
                    _ => {
                        run.on_start(&e, in_para);
                    }
                },
                Ok(Event::Text(e)) if run.in_t => {
                    run.on_text(&e);
                }
                Ok(Event::End(e)) => match e.local_name().as_ref() {
                    "p" => {
                        in_para = false;
                        let s = buf.trim().to_string();
                        if !s.is_empty() {
                            paras.push(s);
                        }
                    }
                    _ => {
                        if let Some(t) = run.on_end(&e) {
                            buf.push_str(&t);
                        }
                    }
                },
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        paras
    }

    #[test]
    fn wml_run_state_basic_text() {
        let xml = r#"<w:document xmlns:w="...">
          <w:p><w:r><w:t>Hello</w:t></w:r></w:p>
        </w:document>"#;
        assert_eq!(run_wml_para(xml, RunFilter::default()), vec!["Hello"]);
    }

    #[test]
    fn wml_run_state_skip_strikethrough() {
        let xml = r#"<w:document xmlns:w="...">
          <w:p>
            <w:r><w:rPr><w:strike/></w:rPr><w:t>削除</w:t></w:r>
            <w:r><w:t>残存</w:t></w:r>
          </w:p>
        </w:document>"#;
        assert_eq!(run_wml_para(xml, skip_strike()), vec!["残存"]);
    }

    #[test]
    fn wml_run_state_val_false_keeps_text() {
        let xml = r#"<w:document xmlns:w="...">
          <w:p>
            <w:r><w:rPr><w:strike w:val="false"/></w:rPr><w:t>保持</w:t></w:r>
          </w:p>
        </w:document>"#;
        assert_eq!(run_wml_para(xml, skip_strike()), vec!["保持"]);
    }

    #[test]
    fn wml_run_state_vanish_excluded_when_exclude_hidden() {
        let xml = r#"<w:document xmlns:w="...">
          <w:p>
            <w:r><w:rPr><w:vanish/></w:rPr><w:t>隠し</w:t></w:r>
            <w:r><w:t>表示</w:t></w:r>
          </w:p>
        </w:document>"#;
        assert_eq!(run_wml_para(xml, exclude_hidden()), vec!["表示"]);
    }

    // ─── run 状態機械のガード条件 ────────────────────────
    //
    // 「条件を満たさないときに状態を書き換えない」側は、文書レベルのドライバでは
    // 検出できない。`<w:r>` / `<a:r>` の開始が run_strike / run_vanish をリセットするため、
    // 誤って立ったフラグが次のテキストに届く前に消えてしまうため。
    // ここだけ状態機械を直接叩いて、フラグそのものを検証する。

    /// End イベントを名前から組み立てる（`local_name()` だけを見るため属性は不要）
    fn end_elem(name: &str) -> BytesEnd<'static> {
        BytesEnd::new(name.to_string())
    }

    #[test]
    fn wml_r_outside_container_does_not_open_run() {
        let mut run = WmlRunState::new(RunFilter::default());
        run.on_start(&first_elem("<w:r/>"), false);
        assert!(!run.in_r, "コンテナ外の <w:r> は run を開始しない");
    }

    #[test]
    fn wml_rpr_outside_run_is_ignored() {
        let mut run = WmlRunState::new(RunFilter::default());
        run.on_start(&first_elem("<w:rPr/>"), true);
        assert!(
            !run.in_rpr,
            "run 外の <w:rPr>（<w:pPr> 直下の段落マーク書式など）は rPr 状態を開かない"
        );
    }

    #[test]
    fn wml_strike_outside_rpr_is_ignored() {
        // 検証対象は run_strike フラグそのものなので RunFilter は既定でよい
        // （`on_start` は filter を参照しない）
        let mut run = WmlRunState::new(RunFilter::default());
        run.on_start(&first_elem("<w:r/>"), true);
        // <w:rPr> を通していないので in_rpr は false のまま
        run.on_start(&first_elem("<w:strike/>"), true);
        assert!(!run.run_strike, "rPr 外の <w:strike> は取り消し線にしない");
    }

    #[test]
    fn wml_vanish_outside_rpr_is_ignored() {
        let mut run = WmlRunState::new(RunFilter::default());
        run.on_start(&first_elem("<w:r/>"), true);
        run.on_start(&first_elem("<w:vanish/>"), true);
        assert!(!run.run_vanish, "rPr 外の <w:vanish> は隠し文字にしない");
    }

    #[test]
    fn wml_t_outside_container_does_not_open_text() {
        let mut run = WmlRunState::new(RunFilter::default());
        run.on_start(&first_elem("<w:t/>"), false);
        assert!(!run.in_t, "コンテナ外の <w:t> はテキスト収集を開始しない");
    }

    #[test]
    fn wml_rpr_end_closes_rpr_state() {
        let mut run = WmlRunState::new(RunFilter::default());
        run.on_start(&first_elem("<w:r/>"), true);
        run.on_start(&first_elem("<w:rPr/>"), true);
        assert!(run.in_rpr, "前提: <w:rPr> で rPr 状態が開く");
        run.on_end(&end_elem("w:rPr"));
        assert!(!run.in_rpr, "</w:rPr> で rPr 状態が閉じる");
    }

    #[test]
    fn wml_r_end_closes_run_state() {
        let mut run = WmlRunState::new(RunFilter::default());
        run.on_start(&first_elem("<w:r/>"), true);
        assert!(run.in_r, "前提: <w:r> で run 状態が開く");
        run.on_end(&end_elem("w:r"));
        assert!(!run.in_r, "</w:r> で run 状態が閉じる");
    }

    // ─── DmlRunState ────────────────────────────────────

    /// `<a:p>` を段落コンテナとして `DmlRunState` を駆動する。
    /// `DmlParagraphHandler` と同じ形（`in_container` = 段落内かどうか）。
    fn run_dml_para(xml: &str, skip_st: bool) -> Vec<String> {
        let mut reader = Reader::from_str(xml);
        reader.config_mut().trim_text(false);
        let mut paras = Vec::new();
        let mut in_para = false;
        let mut run = DmlRunState::default();
        let mut buf = String::new();
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                    "p" => {
                        in_para = true;
                        buf.clear();
                    }
                    _ => {
                        run.on_start(&e, in_para);
                    }
                },
                Ok(Event::Text(e)) if run.in_t => {
                    run.on_text(&e);
                }
                Ok(Event::End(e)) => match e.local_name().as_ref() {
                    "p" => {
                        in_para = false;
                        let s = buf.trim().to_string();
                        if !s.is_empty() {
                            paras.push(s);
                        }
                    }
                    _ => {
                        if let Some(t) = run.on_end(&e, skip_st) {
                            buf.push_str(&t);
                        }
                    }
                },
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        paras
    }

    #[test]
    fn dml_run_state_basic_text() {
        let xml = r#"<a:txBody xmlns:a="...">
          <a:p><a:r><a:t>Hello</a:t></a:r></a:p>
        </a:txBody>"#;
        assert_eq!(run_dml_para(xml, false), vec!["Hello"]);
    }

    #[test]
    fn dml_run_state_skip_strikethrough() {
        let xml = r#"<a:txBody xmlns:a="...">
          <a:p>
            <a:r><a:rPr strike="sngStrike"/><a:t>削除</a:t></a:r>
            <a:r><a:t>残存</a:t></a:r>
          </a:p>
        </a:txBody>"#;
        assert_eq!(run_dml_para(xml, true), vec!["残存"]);
    }

    #[test]
    fn dml_fld_rpr_is_run_formatting() {
        // <a:fld>（日付・スライド番号などのフィールド）は <a:r> と並ぶ run の一種で、
        // <a:rPr> と <a:t> を直接持つ。fld 自身の取り消し線も除外の対象
        let xml = r#"<a:txBody xmlns:a="...">
          <a:p>
            <a:r><a:t>本文</a:t></a:r>
            <a:fld id="{1}" type="slidenum"><a:rPr strike="sngStrike"/><a:t>3</a:t></a:fld>
          </a:p>
        </a:txBody>"#;
        assert_eq!(run_dml_para(xml, true), vec!["本文"]);
    }

    #[test]
    fn dml_fld_after_struck_run_is_not_struck() {
        // 直前の run の取り消し線は、後ろの fld に引き継がない
        let xml = r#"<a:txBody xmlns:a="...">
          <a:p>
            <a:r><a:rPr strike="sngStrike"/><a:t>削除</a:t></a:r>
            <a:fld id="{1}" type="slidenum"><a:t>3</a:t></a:fld>
          </a:p>
        </a:txBody>"#;
        assert_eq!(run_dml_para(xml, true), vec!["3"]);
    }

    /// run が閉じた後の `<a:rPr>` は、どの run の書式でもない
    #[test]
    fn dml_rpr_after_closed_run_is_ignored() {
        for name in ["r", "fld"] {
            let xml =
                format!(r#"<p><{name}><t>A</t></{name}><rPr strike="sngStrike"/><t>B</t></p>"#);
            assert_eq!(run_dml_para(&xml, true), vec!["AB"], "{name}");
        }
    }

    /// 段落の外に並んだ `<a:t></a:t>` で、直前の文字列がバッファに積まれないこと。
    /// この分は結果に出ないので、バッファを直接見る
    #[test]
    fn stray_end_tags_do_not_fill_slide_paragraph_buffer() {
        let mut handler = DmlParagraphHandler::new(false);
        let xml = "<sld><p><r><t>X</t></r></p><t></t><t></t></sld>";
        run_xml_loop(xml, &mut handler).unwrap();
        assert_eq!(handler.paragraphs, vec!["X".to_string()]);
        assert_eq!(handler.para_buf.take(), None);
    }

    // ─── 図形以外の段落の連結（グラフ・SmartArt） ────────

    fn chart_xml(body: &str) -> String {
        format!(
            r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:title><c:tx><c:rich>{body}"#
        )
    }

    fn diagram_xml(body: &str) -> String {
        format!(
            r#"<dgm:dataModel xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><dgm:ptLst><dgm:pt><dgm:t><a:bodyPr/>{body}"#
        )
    }

    #[test]
    fn extract_chart_texts_joins_runs_by_paragraph() {
        let xml = chart_xml(dml_test_xml::PARAGRAPHS)
            + "</c:rich></c:tx></c:title><c:v>12</c:v><c:v>cat</c:v></c:chartSpace>";
        let mut expected = dml_test_xml::EXPECTED.to_vec();
        expected.push("cat");
        assert_eq!(extract_chart_texts(&xml).unwrap(), expected);
    }

    #[test]
    fn extract_chart_texts_keeps_unclosed_paragraph_on_truncation() {
        let t = extract_chart_texts(&chart_xml(dml_test_xml::CUT)).unwrap_err();
        assert_eq!(t.partial, dml_test_xml::CUT_EXPECTED);
    }

    #[test]
    fn extract_diagram_texts_joins_runs_by_paragraph() {
        let xml =
            diagram_xml(dml_test_xml::PARAGRAPHS) + "</dgm:t></dgm:pt></dgm:ptLst></dgm:dataModel>";
        assert_eq!(extract_diagram_texts(&xml).unwrap(), dml_test_xml::EXPECTED);
    }

    #[test]
    fn extract_diagram_texts_keeps_unclosed_paragraph_on_truncation() {
        let t = extract_diagram_texts(&diagram_xml(dml_test_xml::CUT)).unwrap_err();
        assert_eq!(t.partial, dml_test_xml::CUT_EXPECTED);
    }

    #[test]
    fn dml_r_outside_container_does_not_open_run() {
        let mut run = DmlRunState::default();
        run.on_start(&first_elem("<a:r/>"), false);
        assert!(!run.in_r, "コンテナ外の <a:r> は run を開始しない");
    }

    #[test]
    fn dml_t_outside_container_does_not_open_text() {
        let mut run = DmlRunState::default();
        run.on_start(&first_elem("<a:t/>"), false);
        assert!(!run.in_t, "コンテナ外の <a:t> はテキスト収集を開始しない");
    }
}

// ─── XML パース共通ユーティリティ ───────────────────────────────────────

/// XMLパーサーの標準初期化（trim_text = false）。
/// 各パーサーで繰り返される2行の初期化を一元化する。
pub(crate) fn make_xml_reader(xml: &str) -> quick_xml::Reader<&[u8]> {
    let mut r = quick_xml::Reader::from_str(xml);
    r.config_mut().trim_text(false);
    r
}

/// XMLテキストノードの収集・トリム・クリアを一元管理するバッファ。
#[derive(Default)]
pub(crate) struct TextBuffer(String);

impl TextBuffer {
    /// テキストをバッファに追記する。
    pub fn push(&mut self, s: &str) {
        self.0.push_str(s);
    }

    /// バッファをトリムして返し、内部をクリアする。空なら `None`。
    pub fn take(&mut self) -> Option<String> {
        let s = std::mem::take(&mut self.0);
        let s = s.trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    }

    /// バッファを明示的にクリアする（`take()` なしでリセットしたいとき）。
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// XMLイベントを受け取るハンドラ trait（属性対応版）。
/// `run_xml_loop()` と組み合わせてイベントループを共通化する。
///
/// `WmlRunState::on_start` / `DmlRunState::on_start` はすでに `&BytesStart` を受け取るため
/// これらのヘルパーを `on_start` 内で直接呼び出せる。
pub(crate) trait XmlParseHandler {
    fn on_start(&mut self, e: &BytesStart<'_>);
    /// 空要素（`<x/>`）を受け取る。
    ///
    /// デフォルトは開始と終了を続けて呼ぶ。`<x/>` と `<x></x>` は XML として同じなので、
    /// 結果を一致させる。終了が来ない扱いにすると、開始で立てた状態が戻らず、
    /// 後続の本文が検索から漏れる。
    ///
    /// 結果を変える必要があるハンドラだけがオーバーライドする。
    fn on_empty(&mut self, e: &BytesStart<'_>) {
        self.on_start(e);
        self.on_end(&e.to_end());
    }
    /// テキストノードを受け取る。CDATA セクションの中身もここへ来る。
    fn on_text(&mut self, text: &str);
    fn on_end(&mut self, e: &BytesEnd<'_>);
    /// XML が途中で打ち切られたことを受け取る。この後、開いている要素の `on_end` が内側から順に来る。
    ///
    /// 途中までしか読めていない値を確定してはいけないハンドラーだけがオーバーライドする。
    fn on_truncated(&mut self) {}
    /// XML 実体参照（`&amp;` `&#12354;` 等）をデコードした文字列を受け取る。
    /// 未定義の実体参照や不正な数値文字参照は原文（`&foo;`）のまま来る。
    ///
    /// デフォルトは `on_text` へ委譲する（安全側）。`quick-xml` は実体参照を
    /// `Event::Text` ではなく `Event::GeneralRef` として独立に配るため、何もしない
    /// デフォルトだと `&` を含む語がコンパイルエラーにもテスト失敗にもならず
    /// 静かに欠落する。属性しか読まないハンドラは `on_text` 自体が no-op なので影響しない。
    ///
    /// テキストとして扱ってはいけないハンドラだけがオーバーライドする。
    fn on_general_ref(&mut self, text: &str) {
        self.on_text(text);
    }
}

/// 1 回の解析のイベントを、2 つのハンドラーに同じ順で渡す。3 つ以上は入れ子にする。
///
/// 同じ XML を読むハンドラーが複数あるときに、解析を 1 回にするために使う。
/// どのメソッドもそのまま渡す。既定実装に任せると、上書きしているハンドラーの動作が変わる。
pub(crate) struct Tee<A, B>(pub A, pub B);

impl<A: XmlParseHandler, B: XmlParseHandler> XmlParseHandler for Tee<A, B> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.0.on_start(e);
        self.1.on_start(e);
    }
    fn on_empty(&mut self, e: &BytesStart<'_>) {
        self.0.on_empty(e);
        self.1.on_empty(e);
    }
    fn on_text(&mut self, text: &str) {
        self.0.on_text(text);
        self.1.on_text(text);
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        self.0.on_end(e);
        self.1.on_end(e);
    }
    fn on_truncated(&mut self) {
        self.0.on_truncated();
        self.1.on_truncated();
    }
    fn on_general_ref(&mut self, text: &str) {
        self.0.on_general_ref(text);
        self.1.on_general_ref(text);
    }
}

/// 条件つきで動かすハンドラー。`None` は何もしない
impl<H: XmlParseHandler> XmlParseHandler for Option<H> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        if let Some(h) = self {
            h.on_start(e);
        }
    }
    fn on_empty(&mut self, e: &BytesStart<'_>) {
        if let Some(h) = self {
            h.on_empty(e);
        }
    }
    fn on_text(&mut self, text: &str) {
        if let Some(h) = self {
            h.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        if let Some(h) = self {
            h.on_end(e);
        }
    }
    fn on_truncated(&mut self) {
        if let Some(h) = self {
            h.on_truncated();
        }
    }
    fn on_general_ref(&mut self, text: &str) {
        if let Some(h) = self {
            h.on_general_ref(text);
        }
    }
}

struct CollectAttrValuesHandler<'a> {
    tag_names: &'a [&'a str],
    attr_name: &'a str,
    results: Vec<String>,
}

impl CollectAttrValuesHandler<'_> {
    fn maybe_collect(&mut self, e: &BytesStart<'_>) {
        if self.tag_names.contains(&e.local_name().as_ref())
            && let Some(a) = e
                .attributes()
                .flatten()
                .find(|a| a.key.local_name().as_ref() == self.attr_name)
        {
            let v = attr_str(&a.value);
            if !v.is_empty() {
                self.results.push(v);
            }
        }
    }
}

impl XmlParseHandler for CollectAttrValuesHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.maybe_collect(e);
    }
    fn on_text(&mut self, _text: &str) {}
    fn on_end(&mut self, _e: &BytesEnd<'_>) {}
}

/// 指定したローカルタグ名（複数可）のいずれかを持つ要素から、指定属性の値を収集する。
/// 例: xlsx テーブル名 `<table name="...">`、スライサー名 `<slicer name="...">`、
/// pptx セクション名 `<p:section name="...">`。
/// 空文字列の属性値は結果から除外する。
///
/// 図形の名前・代替テキスト（`cNvPr` / `docPr`）には使わない。`mc:Fallback` の二重ヒットと
/// `hidden` の図形を避けるため、専用の `collect_shape_attr_values` を使う（`ARCHITECTURE.md` DP-XML-11）。
///
/// 打ち切りは `Err(Truncated)` で返し、`partial` に打ち切りまでに集めた分を持つ。
pub(crate) fn collect_attr_values(
    xml: &str,
    tag_names: &[&str],
    attr_name: &str,
) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let mut handler = CollectAttrValuesHandler {
        tag_names,
        attr_name,
        results: Vec::new(),
    };
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

/// 図形メタデータ（`cNvPr` / `docPr` の `name`・`descr`）専用の収集。
/// 汎用の `collect_attr_values` に加えて次の 2 点を扱う。
/// - `mc:Fallback` の内側にある要素は集めない（`mc:Choice` と同じ図形の二重ヒットを避ける）
/// - `exclude_hidden` のとき、`hidden="1"` / `hidden="true"` の要素は集めない
///
/// 打ち切りの扱いは `collect_attr_values` と同じ。
pub(crate) fn collect_shape_attr_values(
    xml: &str,
    tag_names: &[&str],
    attr_name: &str,
    exclude_hidden: bool,
) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let mut handler = CollectShapeAttrValuesHandler::new(tag_names, attr_name, exclude_hidden);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.into_results())
}

/// `collect_shape_attr_values` のハンドラー。ほかのハンドラーと同じ解析で使うときは直接作る
pub(crate) struct CollectShapeAttrValuesHandler<'a> {
    inner: CollectAttrValuesHandler<'a>,
    exclude_hidden: bool,
    /// `mc:Fallback` の入れ子の深さ。0 より大きい間は集めない
    fallback_depth: usize,
}

impl<'a> CollectShapeAttrValuesHandler<'a> {
    pub(crate) fn new(tag_names: &'a [&'a str], attr_name: &'a str, exclude_hidden: bool) -> Self {
        Self {
            inner: CollectAttrValuesHandler {
                tag_names,
                attr_name,
                results: Vec::new(),
            },
            exclude_hidden,
            fallback_depth: 0,
        }
    }

    /// 集めた属性値
    pub(crate) fn into_results(self) -> Vec<String> {
        self.inner.results
    }

    fn is_hidden(e: &BytesStart<'_>) -> bool {
        e.attributes()
            .flatten()
            .find(|a| a.key.local_name().as_ref() == "hidden")
            .is_some_and(|a| matches!(attr_str(&a.value).as_str(), "1" | "true"))
    }

    fn maybe_collect(&mut self, e: &BytesStart<'_>) {
        if self.fallback_depth > 0 || (self.exclude_hidden && Self::is_hidden(e)) {
            return;
        }
        self.inner.maybe_collect(e);
    }
}

impl XmlParseHandler for CollectShapeAttrValuesHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        if e.local_name().as_ref() == "Fallback" {
            self.fallback_depth += 1;
            return;
        }
        self.maybe_collect(e);
    }
    fn on_text(&mut self, _text: &str) {}
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        if e.local_name().as_ref() == "Fallback" {
            self.fallback_depth = self.fallback_depth.saturating_sub(1);
        }
    }
}

struct CollectTagTextsHandler<'a> {
    tag: &'a str,
    inside: bool,
    buf: TextBuffer,
    texts: Vec<String>,
}

impl XmlParseHandler for CollectTagTextsHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        if e.local_name().as_ref() == self.tag {
            self.inside = true;
            self.buf.clear();
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.inside {
            self.buf.push(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        if e.local_name().as_ref() == self.tag {
            self.inside = false;
            if let Some(s) = self.buf.take() {
                self.texts.push(s);
            }
        }
    }
}

/// XML から指定ローカル名タグの text 内容を収集する。
///
/// OOXML 共通のヘルパー。xlsx / docx / pptx が使う。
pub(crate) fn collect_tag_texts(
    xml: &str,
    local_name: &str,
) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let mut handler = CollectTagTextsHandler {
        tag: local_name,
        inside: false,
        buf: TextBuffer::default(),
        texts: Vec::new(),
    };
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.texts)
}

/// グラフ XML からテキストを抽出する
/// - DrawingML テキスト (a:t): グラフタイトル・軸タイトル（段落単位で連結）
/// - 値テキスト (c:v): 系列名・カテゴリラベル（数値は除外）
///
/// xlsx / docx / pptx が共通で使う（Excel 固有ではない）。
pub(crate) fn extract_chart_texts(xml: &str) -> Result<Vec<String>, Truncated<Vec<String>>> {
    let texts = extract_dml_paragraphs(xml, false);
    let values = map_partial(collect_tag_texts(xml, "v"), |v| {
        v.into_iter()
            .filter(|s| !s.is_empty() && s.parse::<f64>().is_err())
            .collect()
    });
    concat_partial(texts, values)
}

/// SmartArt データモデル XML（diagrams/data*.xml）からテキストを抽出する
/// - DrawingML テキスト (a:t) のみ対象（段落単位で連結）
/// - diagrams/drawing*.xml（プリレンダ済みフォールバック）は data*.xml と完全に重複するデータのため、
///   呼び出し側で対象外にすること（実ファイルで <a:t> 件数の完全一致を確認済み）
///
/// docx / pptx が使う（xlsx は SmartArt 非対応）。
pub(crate) fn extract_diagram_texts(xml: &str) -> Result<Vec<String>, Truncated<Vec<String>>> {
    extract_dml_paragraphs(xml, false)
}

/// 要素の入れ子の上限。ハンドラーは入れ子ごとに状態を退避するので、上限がないと
/// `<p><p><p>…` のような細工で入力の何十倍ものメモリを使う。
const MAX_XML_DEPTH: usize = 10_000;

/// XML が最後まで正しく読めなかった原因（打ち切りの検知）。
///
/// quick-xml は、要素の途中で切れた入力や閉じタグの欠落を `Err` にせず `Eof` で返す。
/// そのため「`Err` が返った」または「`Eof` の時点で要素が閉じていない」の両方を打ち切りとする。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlTruncated {
    /// quick-xml が `Err` を返した（`&` のエスケープ漏れ、終了タグの不一致など）。
    /// `pos` は `buffer_position()`
    Malformed { pos: u64, message: String },
    /// `Eof` の時点で要素が閉じていない。`open` は未閉の深さ
    UnexpectedEof { open: usize },
    /// 要素の入れ子が `limit` 段を超えたので、そこで読むのをやめた
    TooDeep { limit: usize },
}

/// 構文エラーの文言の文字数の上限。quick-xml の文言には要素名がそのまま入る
const MAX_SYNTAX_ERROR_CHARS: usize = 200;

impl XmlTruncated {
    /// quick-xml のエラーから作る。文言は `MAX_SYNTAX_ERROR_CHARS` 文字までにする。
    /// タグの名前などの詳細は、内側のエラーから取る（0.43 の `Error` の `Display` は種類しか書かない）。
    pub(crate) fn malformed(pos: u64, err: &quick_xml::Error) -> Self {
        let detail =
            std::error::Error::source(err).map_or_else(|| err.to_string(), |e| e.to_string());
        XmlTruncated::Malformed {
            pos,
            message: crate::zip_util::shorten_middle(detail, MAX_SYNTAX_ERROR_CHARS),
        }
    }
}

impl std::fmt::Display for XmlTruncated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            XmlTruncated::Malformed { pos, message } => {
                write!(f, "{pos} バイト目で XML の構文エラー: {message}")
            }
            XmlTruncated::UnexpectedEof { open } => {
                write!(f, "{open} 個の要素が閉じられないまま終わっています")
            }
            XmlTruncated::TooDeep { limit } => {
                write!(f, "要素の入れ子が上限（{limit} 段）を超えています")
            }
        }
    }
}

/// 部分結果つきの失敗。`partial` は打ち切りまでに読めた分。
#[must_use]
#[derive(Debug)]
pub struct Truncated<T> {
    pub partial: T,
    pub cause: XmlTruncated,
}

/// 打ち切りのあり得る結果。1 回の解析の結果をまとめる構造体のフィールドに使う
/// （関数の戻り値には使わない。DP-XML-9）
pub(crate) type Partial<T> = Result<T, Truncated<T>>;

/// `run_xml_loop` の結果とハンドラーの収集結果を `Result<T, Truncated<T>>` にまとめる。
pub(crate) fn finish<T>(r: Result<(), XmlTruncated>, partial: T) -> Result<T, Truncated<T>> {
    match r {
        Ok(()) => Ok(partial),
        Err(cause) => Err(Truncated { partial, cause }),
    }
}

/// テスト用: 結果を、値（打ち切りなら部分結果）と打ち切りの原因に分ける。
/// `Truncated` は比較できないので、2 つの結果が同じことを確かめるときに使う
#[cfg(test)]
pub(crate) fn split_result<T>(r: Result<T, Truncated<T>>) -> (T, Option<XmlTruncated>) {
    match r {
        Ok(v) => (v, None),
        Err(t) => (t.partial, Some(t.cause)),
    }
}

/// `Ok` の値・`Err` の `partial` のどちらにも `f` を適用する（`cause` はそのまま）。
pub(crate) fn map_partial<T, U>(
    r: Result<T, Truncated<T>>,
    f: impl FnOnce(T) -> U,
) -> Result<U, Truncated<U>> {
    match r {
        Ok(v) => Ok(f(v)),
        Err(t) => Err(Truncated {
            partial: f(t.partial),
            cause: t.cause,
        }),
    }
}

/// 2 つの結果を、どちらも最後まで見たうえで連結する。どちらかが `Err` なら、
/// 先に `Err` だった側の `cause` を採り、両方の部分結果を連結して `Err` にする
/// （前の `Err` で、後ろの結果を捨てない）。
pub(crate) fn concat_partial<T>(
    first: Result<Vec<T>, Truncated<Vec<T>>>,
    second: Result<Vec<T>, Truncated<Vec<T>>>,
) -> Result<Vec<T>, Truncated<Vec<T>>> {
    let (mut items, cause) = match first {
        Ok(v) => (v, None),
        Err(t) => (t.partial, Some(t.cause)),
    };
    let cause = match second {
        Ok(v) => {
            items.extend(v);
            cause
        }
        Err(t) => {
            items.extend(t.partial);
            cause.or(Some(t.cause))
        }
    };
    match cause {
        None => Ok(items),
        Some(cause) => Err(Truncated {
            partial: items,
            cause,
        }),
    }
}

/// 統一XMLイベントループ（属性対応版）。`XmlParseHandler` の実装を受け取ってXMLを処理する。
///
/// `on_general_ref` は `zip_util::resolve_ref()` でデコードした文字列として渡す
/// （解決できない参照は原文のまま）。`Event::CData` は `on_text` へ渡す。
/// `trim_text(false)` で初期化するため、テキストノードの先頭/末尾空白は保持される。
/// 扱わない名前空間の要素と属性は、ハンドラーに渡さない（`xml_ns`、DP-XML-14）。
///
/// 打ち切りは `Err` で返す（[`XmlTruncated`]）。それまでのイベントは通常どおり
/// ハンドラーに渡っていて、開いていた要素も `on_end` で閉じてあるので、呼び出し側は部分結果を残せる。
pub(crate) fn run_xml_loop(
    xml: &str,
    handler: &mut impl XmlParseHandler,
) -> Result<(), XmlTruncated> {
    run_xml_loop_with(xml, handler, false)
}

/// `run_xml_loop` の `trim_text` を指定できる版。
///
/// `trim_text = true` は各 `Text` イベントの前後の空白を個別に落とす。実体参照（`GeneralRef`）で
/// 分割されたテキストは、参照の前後で空白が落ちる（`A &amp; B` は `A` と `B`）。
/// 手書きループから移行した関数が従来の `trim_text(true)` の出力を保つために使う。
pub(crate) fn run_xml_loop_with(
    xml: &str,
    handler: &mut impl XmlParseHandler,
    trim_text: bool,
) -> Result<(), XmlTruncated> {
    use quick_xml::events::Event;
    let mut reader = make_xml_reader(xml);
    reader.config_mut().trim_text(trim_text);
    let mut reader = crate::xml_ns::FilteringReader::new(reader);
    // 開いている要素の深さ。`Empty` は Start/End の対にならないので変えない
    let mut depth: usize = 0;
    // ハンドラーに開始を渡した、開いている要素の位置と名前の長さ。位置から `<` までにあるのは空白だけ
    let mut open: Vec<(u64, usize)> = Vec::new();
    let truncated = loop {
        let start = reader.buffer_position();
        // ハンドラーに渡さない要素（`foreign`）も、深さには数える
        match reader.read_event() {
            Ok((Event::Start(e), foreign)) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    break XmlTruncated::TooDeep {
                        limit: MAX_XML_DEPTH,
                    };
                }
                if !foreign {
                    open.push((start, e.name().as_ref().len()));
                    handler.on_start(&e);
                }
            }
            Ok((Event::Empty(e), false)) => handler.on_empty(&e),
            Ok((Event::Text(e), false)) => handler.on_text(&e),
            Ok((Event::End(e), foreign)) => {
                // quick-xml は対の無い End を `Err` にするので 0 未満は通常来ないが、防御として止める
                depth = depth.saturating_sub(1);
                if !foreign {
                    open.pop();
                    handler.on_end(&e);
                }
            }
            Ok((Event::GeneralRef(e), false)) => {
                handler.on_general_ref(&crate::zip_util::resolve_ref(&e))
            }
            // CDATA の中身も本文テキストとして渡す（`<` `&` はそのまま）
            Ok((Event::CData(e), false)) => handler.on_text(&e),
            Ok((Event::Eof, _)) => {
                if depth == 0 {
                    return Ok(());
                }
                break XmlTruncated::UnexpectedEof { open: depth };
            }
            Err(e) => {
                break XmlTruncated::malformed(reader.buffer_position(), &e);
            }
            _ => {}
        }
    };
    // 多くのハンドラーは要素の終了で結果を確定するので、開いている要素をここで閉じる
    handler.on_truncated();
    for (start, len) in open.into_iter().rev() {
        handler.on_end(&BytesEnd::new(start_tag_name(xml, start, len)));
    }
    Err(truncated)
}

/// `xml` の `pos` バイト目以降にある、最初の開始タグの名前。長さは `len` バイト
fn start_tag_name(xml: &str, pos: u64, len: usize) -> &str {
    let rest = usize::try_from(pos).ok().and_then(|pos| xml.get(pos..));
    let tag = rest.and_then(|s| s.split_once('<')).map_or("", |(_, t)| t);
    tag.get(..len).unwrap_or(tag)
}

#[cfg(test)]
mod tee_tests {
    use super::*;

    /// 呼ばれたメソッドを、そのまま記録するハンドラー
    #[derive(Default)]
    struct Log(Vec<String>);

    impl XmlParseHandler for Log {
        fn on_start(&mut self, e: &BytesStart<'_>) {
            self.0.push(format!("start {}", e.name().as_ref()));
        }
        fn on_empty(&mut self, e: &BytesStart<'_>) {
            self.0.push(format!("empty {}", e.name().as_ref()));
        }
        fn on_text(&mut self, text: &str) {
            self.0.push(format!("text {text}"));
        }
        fn on_end(&mut self, e: &BytesEnd<'_>) {
            self.0.push(format!("end {}", e.name().as_ref()));
        }
        fn on_truncated(&mut self) {
            self.0.push("truncated".to_string());
        }
        fn on_general_ref(&mut self, text: &str) {
            self.0.push(format!("ref {text}"));
        }
    }

    fn call_all(handler: &mut impl XmlParseHandler) {
        handler.on_start(&BytesStart::new("a"));
        handler.on_empty(&BytesStart::new("b"));
        handler.on_text("t");
        handler.on_general_ref("&");
        handler.on_truncated();
        handler.on_end(&BytesEnd::new("a"));
    }

    const ALL: [&str; 6] = [
        "start a",
        "empty b",
        "text t",
        "ref &",
        "truncated",
        "end a",
    ];

    #[test]
    fn tee_passes_every_method_to_both_handlers() {
        let mut tee = Tee(Log::default(), Log::default());
        call_all(&mut tee);
        assert_eq!(tee.0.0, ALL);
        assert_eq!(tee.1.0, ALL);
    }

    #[test]
    fn optional_handler_receives_every_method() {
        let mut some = Some(Log::default());
        call_all(&mut some);
        assert_eq!(some.unwrap().0, ALL);

        let mut none: Option<Log> = None;
        call_all(&mut none);
        assert!(none.is_none());
    }
}

#[cfg(test)]
mod text_buffer_tests {
    use super::*;
    use quick_xml::events::{BytesEnd, BytesStart};

    #[test]
    fn take_returns_trimmed_text() {
        let mut buf = TextBuffer::default();
        buf.push("  hello  ");
        assert_eq!(buf.take(), Some("hello".to_string()));
    }

    #[test]
    fn take_clears_buffer() {
        let mut buf = TextBuffer::default();
        buf.push("hello");
        let _ = buf.take();
        assert_eq!(buf.take(), None);
    }

    #[test]
    fn take_returns_none_for_empty() {
        let mut buf = TextBuffer::default();
        assert_eq!(buf.take(), None);
    }

    #[test]
    fn take_returns_none_for_whitespace_only() {
        let mut buf = TextBuffer::default();
        buf.push("   \n  ");
        assert_eq!(buf.take(), None);
    }

    #[test]
    fn clear_empties_buffer() {
        let mut buf = TextBuffer::default();
        buf.push("data");
        buf.clear();
        assert_eq!(buf.take(), None);
    }

    #[test]
    fn make_xml_reader_sets_trim_text_false() {
        let xml = "<r> hello </r>";
        let mut reader = make_xml_reader(xml);
        use quick_xml::events::Event;
        // <r> をスキップ
        let _ = reader.read_event();
        // テキストノードは trim されないはず
        match reader.read_event() {
            Ok(Event::Text(e)) => {
                assert_eq!(e.as_ref(), " hello ");
            }
            other => panic!("Text イベントのはずが {:?}", other),
        }
    }

    // ─── run_xml_loop ─────────────────────────────────────────────────

    /// run_xml_loop の動作確認用シンプルハンドラ
    struct EventCollector {
        events: Vec<String>,
    }

    impl XmlParseHandler for EventCollector {
        fn on_start(&mut self, e: &BytesStart<'_>) {
            self.events
                .push(format!("start:{}", e.local_name().as_ref()));
        }
        fn on_empty(&mut self, e: &BytesStart<'_>) {
            self.events
                .push(format!("empty:{}", e.local_name().as_ref()));
        }
        fn on_text(&mut self, text: &str) {
            self.events.push(format!("text:{}", text));
        }
        fn on_end(&mut self, e: &BytesEnd<'_>) {
            self.events.push(format!("end:{}", e.local_name().as_ref()));
        }
    }

    #[test]
    fn run_xml_loop_fires_start_text_end() {
        let xml = "<root><item>hello</item></root>";
        let mut h = EventCollector { events: Vec::new() };
        run_xml_loop(xml, &mut h).unwrap();
        assert_eq!(
            h.events,
            vec![
                "start:root",
                "start:item",
                "text:hello",
                "end:item",
                "end:root",
            ]
        );
    }

    /// 空要素は `on_empty` だけを発火し、`on_end` は発火しない。
    ///
    /// `contains` ではなく完全一致で固定するのは、`end:br` が**来ないこと**まで
    /// 主張するため。終了を呼ぶかどうかはハンドラーの `on_empty`（既定実装は開始と終了を
    /// 呼ぶ）が決めるので、ループ側が `on_end` を呼ぶと終了が二重になる。
    /// `make_xml_reader` が `expand_empty_elements` を有効にすると RED になる。
    #[test]
    fn run_xml_loop_fires_empty_element_without_end() {
        let xml = "<root><br/></root>";
        let mut h = EventCollector { events: Vec::new() };
        run_xml_loop(xml, &mut h).unwrap();
        assert_eq!(h.events, vec!["start:root", "empty:br", "end:root"]);
    }

    #[test]
    fn run_xml_loop_strips_namespace_prefix() {
        // local_name() は名前空間プレフィックスを除去する
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p>text</w:p></w:document>"#;
        let mut h = EventCollector { events: Vec::new() };
        run_xml_loop(xml, &mut h).unwrap();
        // "start:document" が含まれること（w: プレフィックスが除去されている）
        assert!(
            h.events.contains(&"start:document".to_string()),
            "名前空間プレフィックスが除去されていない: {:?}",
            h.events
        );
    }

    /// `<t>{inner}</t>` を `EventCollector` に通したイベント列を返す
    fn collect_events_of(inner: &str) -> Vec<String> {
        let xml = format!("<t>{inner}</t>");
        let mut h = EventCollector { events: Vec::new() };
        run_xml_loop(&xml, &mut h).unwrap();
        h.events
    }

    /// 数値文字参照（10 進）は文字に戻って `on_text` に届く。
    /// `resolve_ref` の `is_char_ref` 分岐を外すと `text:A` `text:B` の間が空になって RED。
    #[test]
    fn run_xml_loop_resolves_decimal_char_ref() {
        let events = collect_events_of("A&#12354;B");
        assert_eq!(
            events,
            vec!["start:t", "text:A", "text:あ", "text:B", "end:t"]
        );
    }

    #[test]
    fn run_xml_loop_resolves_hex_char_ref() {
        let events = collect_events_of("&#x3042;");
        assert_eq!(events, vec!["start:t", "text:あ", "end:t"]);
    }

    /// 未定義の実体参照は原文のまま残る（黙って消えない）
    #[test]
    fn run_xml_loop_keeps_unknown_entity_verbatim() {
        let events = collect_events_of("&foo;");
        assert_eq!(events, vec!["start:t", "text:&foo;", "end:t"]);
    }

    /// XML 1.0 で不正な C0 制御文字（`\x01` はマッチマーカーと衝突する）は文字に戻さない
    #[test]
    fn run_xml_loop_keeps_c0_control_char_ref_verbatim() {
        for (src, want) in [
            ("&#1;", "text:&#1;"),
            ("&#x2;", "text:&#x2;"),
            ("&#31;", "text:&#31;"),
        ] {
            let events = collect_events_of(src);
            assert_eq!(events, vec!["start:t", want, "end:t"], "{src}");
        }
    }

    /// 許可される C0（`\t` `\n` `\r`）は文字に戻る
    #[test]
    fn run_xml_loop_resolves_allowed_c0_char_refs() {
        let events = collect_events_of("&#9;&#10;&#13;");
        assert_eq!(
            events,
            vec!["start:t", "text:\t", "text:\n", "text:\r", "end:t"]
        );
    }

    /// `resolve_char_ref` が失敗する参照（`&#0;`・不正な 16 進・桁あふれ）は原文のまま残る
    #[test]
    fn run_xml_loop_keeps_unresolvable_char_ref_verbatim() {
        for src in ["&#0;", "&#xZZ;", "&#99999999999;"] {
            let events = collect_events_of(src);
            assert_eq!(
                events,
                vec![
                    "start:t".to_string(),
                    format!("text:{src}"),
                    "end:t".to_string()
                ],
                "{src}"
            );
        }
    }

    /// 定義済み 5 実体は今までどおり解決される（回帰）
    #[test]
    fn run_xml_loop_still_resolves_predefined_entities() {
        let events = collect_events_of("&lt;&gt;&amp;&quot;&apos;");
        assert_eq!(
            events,
            vec![
                "start:t", "text:<", "text:>", "text:&", "text:\"", "text:'", "end:t"
            ]
        );
    }

    /// CDATA の中身は `on_text` に届く（`<` `&` もそのまま）
    #[test]
    fn run_xml_loop_delivers_cdata_as_text() {
        let events = collect_events_of("<![CDATA[A & B]]>");
        assert_eq!(events, vec!["start:t", "text:A & B", "end:t"]);
    }

    // ─── collect_attr_values ────────────────────────────────

    /// 属性値の参照は本文と同じ規則（`resolve_ref`）で戻す。
    /// 未定義の参照や `;` の無い `&` で値全体が空にならず、不正な C0 はマーカー `\x01` に戻らない。
    #[test]
    fn attr_str_resolves_references_like_body_text() {
        let cases = [
            ("A&#12354;B", "AあB"),
            ("A&foo;B&amp;C", "A&foo;B&C"),
            ("&#1;", "&#1;"),
            ("a & b", "a & b"),
            ("&lt;&gt;&quot;&apos;&amp;", "<>\"'&"),
            ("", ""),
            // 直前の `&` は裸の `&`。後ろの参照は戻す
            ("&amp&lt;", "&amp<"),
            ("x &", "x &"),
        ];
        for (input, expected) in cases {
            assert_eq!(attr_str(input), expected, "入力: {input:?}");
        }
    }

    #[test]
    fn collect_attr_values_single_tag() {
        let xml = r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="Sheet1Table"><tableColumns/></table>"#;
        let result = collect_attr_values(xml, &["table"], "name").unwrap();
        assert_eq!(result, vec!["Sheet1Table".to_string()]);
    }

    #[test]
    fn collect_attr_values_multiple_tag_names() {
        let xml = r#"<root>
            <docPr descr="A"/>
            <cNvPr descr="B"/>
            <other descr="ignored"/>
        </root>"#;
        let result = collect_attr_values(xml, &["docPr", "cNvPr"], "descr").unwrap();
        assert_eq!(result, vec!["A".to_string(), "B".to_string()]);
    }

    #[test]
    fn collect_attr_values_skips_missing_and_empty_attr() {
        let xml = r#"<root>
            <slicer/>
            <slicer name=""/>
            <slicer name="Slicer_Region"/>
        </root>"#;
        let result = collect_attr_values(xml, &["slicer"], "name").unwrap();
        assert_eq!(result, vec!["Slicer_Region".to_string()]);
    }

    // ─── collect_shape_attr_values ──────────────────────────

    const MC_NS: &str = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;

    #[test]
    fn collect_shape_attr_values_skips_fallback_duplicates() {
        let xml = format!(
            r#"<root {MC_NS}><mc:AlternateContent>
                <mc:Choice><cNvPr id="2" name="Shape A" descr="Alt A"/></mc:Choice>
                <mc:Fallback><cNvPr id="3" name="Shape A" descr="Alt A"/></mc:Fallback>
            </mc:AlternateContent></root>"#
        );
        let names = collect_shape_attr_values(&xml, &["cNvPr"], "name", false).unwrap();
        assert_eq!(names, vec!["Shape A".to_string()]);
        let descrs = collect_shape_attr_values(&xml, &["cNvPr"], "descr", false).unwrap();
        assert_eq!(descrs, vec!["Alt A".to_string()]);
    }

    #[test]
    fn collect_shape_attr_values_keeps_same_name_outside_fallback() {
        let xml = format!(
            r#"<root {MC_NS}>
                <cNvPr name="Same"/>
                <mc:AlternateContent>
                    <mc:Choice><cNvPr name="Same"/></mc:Choice>
                    <mc:Fallback><cNvPr name="Same"/></mc:Fallback>
                </mc:AlternateContent>
            </root>"#
        );
        let names = collect_shape_attr_values(&xml, &["cNvPr"], "name", false).unwrap();
        assert_eq!(names, vec!["Same".to_string(), "Same".to_string()]);
    }

    #[test]
    fn collect_shape_attr_values_collects_again_after_fallback_closes() {
        let xml = format!(
            r#"<root {MC_NS}>
                <mc:AlternateContent>
                    <mc:Choice><cNvPr name="In choice"/></mc:Choice>
                    <mc:Fallback><cNvPr name="In fallback"/></mc:Fallback>
                </mc:AlternateContent>
                <cNvPr name="After"/>
            </root>"#
        );
        let names = collect_shape_attr_values(&xml, &["cNvPr"], "name", false).unwrap();
        assert_eq!(names, vec!["In choice".to_string(), "After".to_string()]);
    }

    #[test]
    fn collect_shape_attr_values_nested_fallback_keeps_skipping_until_outer_closes() {
        let xml = format!(
            r#"<root {MC_NS}>
                <mc:Fallback>
                    <mc:Fallback><cNvPr name="inner"/></mc:Fallback>
                    <cNvPr name="still skipped"/>
                </mc:Fallback>
                <cNvPr name="After"/>
            </root>"#
        );
        let names = collect_shape_attr_values(&xml, &["cNvPr"], "name", false).unwrap();
        assert_eq!(names, vec!["After".to_string()]);
    }

    #[test]
    fn collect_shape_attr_values_self_closing_fallback_does_not_change_depth() {
        let xml = format!(
            r#"<root {MC_NS}>
                <mc:AlternateContent>
                    <mc:Choice><cNvPr name="A"/></mc:Choice>
                    <mc:Fallback/>
                </mc:AlternateContent>
                <cNvPr name="B"/>
            </root>"#
        );
        let names = collect_shape_attr_values(&xml, &["cNvPr"], "name", false).unwrap();
        assert_eq!(names, vec!["A".to_string(), "B".to_string()]);
    }

    #[test]
    fn collect_shape_attr_values_excludes_hidden_when_requested() {
        let xml = r#"<root>
            <cNvPr name="one" descr="d1" hidden="1"/>
            <cNvPr name="true" descr="d2" hidden="true"/>
            <cNvPr name="zero" descr="d3" hidden="0"/>
            <cNvPr name="false" descr="d4" hidden="false"/>
            <cNvPr name="none" descr="d5"/>
        </root>"#;
        let names = collect_shape_attr_values(xml, &["cNvPr"], "name", true).unwrap();
        assert_eq!(
            names,
            vec!["zero".to_string(), "false".to_string(), "none".to_string()]
        );
        let descrs = collect_shape_attr_values(xml, &["cNvPr"], "descr", true).unwrap();
        assert_eq!(
            descrs,
            vec!["d3".to_string(), "d4".to_string(), "d5".to_string()]
        );
    }

    #[test]
    fn collect_shape_attr_values_keeps_hidden_when_not_excluding() {
        let xml = r#"<root>
            <cNvPr name="one" hidden="1"/>
            <cNvPr name="true" hidden="true"/>
            <cNvPr name="none"/>
        </root>"#;
        let names = collect_shape_attr_values(xml, &["cNvPr"], "name", false).unwrap();
        assert_eq!(
            names,
            vec!["one".to_string(), "true".to_string(), "none".to_string()]
        );
    }

    #[test]
    fn collect_shape_attr_values_skips_empty_values() {
        let xml = r#"<root><cNvPr name=""/><cNvPr/><cNvPr name="x"/></root>"#;
        let names = collect_shape_attr_values(xml, &["cNvPr"], "name", false).unwrap();
        assert_eq!(names, vec!["x".to_string()]);
    }

    #[test]
    fn collect_shape_attr_values_returns_partial_on_truncation() {
        let t = collect_shape_attr_values(r#"<r><p n="x"/><p n="y"/>"#, &["p"], "n", false)
            .unwrap_err();
        assert_eq!(t.partial, vec!["x".to_string(), "y".to_string()]);
    }

    // ─── extract_chart_texts / extract_diagram_texts ────────
    #[test]
    fn extract_chart_texts_filters_numeric_values() {
        // 数値の <c:v> は除外され、テキストのみ抽出される
        let xml = r#"<c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"
                              xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
          <a:p><a:r><a:t>グラフタイトル</a:t></a:r></a:p>
          <c:v>123.45</c:v>
          <c:v>カテゴリA</c:v>
        </c:chart>"#;
        let texts = extract_chart_texts(xml).unwrap();
        assert!(texts.contains(&"グラフタイトル".to_string()));
        assert!(texts.contains(&"カテゴリA".to_string()));
        assert!(!texts.iter().any(|t| t == "123.45"), "数値は除外される");
    }

    #[test]
    fn extract_diagram_texts_collects_a_t() {
        // dgm:dataModel の簡略構造（実 fixture のスキーマに準拠）
        let xml = r#"<dgm:dataModel xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram"
                                     xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
          <dgm:ptLst>
            <dgm:pt><dgm:t><a:p><a:r><a:t>仕様A</a:t></a:r></a:p></dgm:t></dgm:pt>
            <dgm:pt><dgm:t><a:p><a:r><a:t>仕様B</a:t></a:r></a:p></dgm:t></dgm:pt>
          </dgm:ptLst>
        </dgm:dataModel>"#;
        let texts = extract_diagram_texts(xml).unwrap();
        assert_eq!(texts, vec!["仕様A".to_string(), "仕様B".to_string()]);
    }

    #[test]
    fn extract_diagram_texts_skips_empty() {
        let xml = r#"<root xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
          <a:p><a:r><a:t></a:t></a:r></a:p>
          <a:p><a:r><a:t>値</a:t></a:r></a:p>
        </root>"#;
        let texts = extract_diagram_texts(xml).unwrap();
        assert_eq!(texts, vec!["値".to_string()]);
    }

    // ─── collect_tag_texts ──────────────────────────────────────

    #[test]
    fn basic_collection() {
        let xml = r#"<root><t>hello</t><t>world</t></root>"#;
        let result = collect_tag_texts(xml, "t").unwrap();
        assert_eq!(result, vec!["hello", "world"]);
    }

    #[test]
    fn self_closing_does_not_leak_text() {
        // <t/> の後に続くテキストが誤収集されないこと
        let xml = r#"<root><t/>orphan</root>"#;
        let result = collect_tag_texts(xml, "t").unwrap();
        assert!(
            result.is_empty(),
            "自己閉じ <t/> の後のテキストは収集してはならない"
        );
    }

    #[test]
    fn entity_ref_concatenated() {
        // &amp; はエンティティ参照として分離されても1エントリにまとまること
        let xml = r#"<root><t>Sales &amp; Marketing</t></root>"#;
        let result = collect_tag_texts(xml, "t").unwrap();
        assert_eq!(result, vec!["Sales & Marketing"]);
    }
}

#[cfg(test)]
mod truncation_tests {
    use super::*;
    use quick_xml::events::{BytesEnd, BytesStart};

    /// 受け取ったイベントを記録するだけのハンドラー
    #[derive(Default)]
    struct Recorder {
        events: Vec<String>,
    }

    impl XmlParseHandler for Recorder {
        fn on_start(&mut self, e: &BytesStart<'_>) {
            self.events
                .push(format!("start:{}", e.local_name().as_ref().len()));
        }
        fn on_empty(&mut self, _e: &BytesStart<'_>) {
            self.events.push("empty".to_string());
        }
        fn on_text(&mut self, text: &str) {
            self.events.push(format!("text:{text}"));
        }
        fn on_end(&mut self, _e: &BytesEnd<'_>) {
            self.events.push("end".to_string());
        }
    }

    enum Expect {
        Ok,
        Eof(usize),
        Malformed,
    }

    fn check(name: &str, xml: &str, trim: bool, expect: &Expect) {
        let mut h = Recorder::default();
        let got = run_xml_loop_with(xml, &mut h, trim);
        match (expect, got) {
            (Expect::Ok, Ok(())) => {}
            (Expect::Eof(n), Err(XmlTruncated::UnexpectedEof { open })) => {
                assert_eq!(open, *n, "{name} (trim={trim}): 未閉の深さ");
            }
            (Expect::Malformed, Err(XmlTruncated::Malformed { pos, message })) => {
                assert!(pos <= xml.len() as u64, "{name}: pos={pos}");
                assert!(!message.is_empty(), "{name}: message が空");
            }
            (_, got) => panic!("{name} (trim={trim}): 想定外の結果 {got:?}"),
        }
    }

    #[test]
    fn run_xml_loop_stops_beyond_max_depth() {
        let nested =
            |n: usize, inner: &str| format!("{}{inner}{}", "<a>".repeat(n), "</a>".repeat(n));
        for (name, xml, expected, starts) in [
            (
                "上限ちょうど",
                nested(MAX_XML_DEPTH, ""),
                Ok(()),
                MAX_XML_DEPTH,
            ),
            (
                "上限の深さの空要素は深さを増やさない",
                nested(MAX_XML_DEPTH, "<b/>"),
                Ok(()),
                MAX_XML_DEPTH,
            ),
            (
                "上限超え",
                nested(MAX_XML_DEPTH + 1, ""),
                Err(XmlTruncated::TooDeep { limit: 10_000 }),
                MAX_XML_DEPTH,
            ),
        ] {
            let mut h = Recorder::default();
            assert_eq!(run_xml_loop(&xml, &mut h), expected, "{name}");
            let got = h.events.iter().filter(|e| e.starts_with("start:")).count();
            assert_eq!(got, starts, "{name}: 上限を超えた要素は渡さない");
        }
        assert_eq!(
            XmlTruncated::TooDeep { limit: 10_000 }.to_string(),
            "要素の入れ子が上限（10000 段）を超えています"
        );
    }

    #[test]
    fn run_xml_loop_reports_truncation_by_case() {
        let cases: Vec<(&str, &str, Expect)> = vec![
            ("整形式", "<r><a>x</a><b>tail</b></r>", Expect::Ok),
            ("空入力", "", Expect::Ok),
            ("閉じタグ欠落", "<r><a>x</a><b>tail</b>", Expect::Eof(1)),
            ("要素の途中で切れる", "<r><a>x</a><b>ta", Expect::Eof(2)),
            ("終了タグ不一致", "<r><a>x</b>", Expect::Malformed),
            ("& の漏れ", "<r><a>x & y</a>", Expect::Malformed),
            ("Empty は深さを変えない", "<r><a/><b/></r>", Expect::Ok),
            ("Empty だけ残して閉じない", "<r><a/>", Expect::Eof(1)),
            ("End が先行", "</a><b>x</b>", Expect::Malformed),
            ("対の無い End", "<r></r></r>", Expect::Malformed),
        ];
        for (name, xml, expect) in &cases {
            check(name, xml, false, expect);
            check(name, xml, true, expect);
        }
    }

    #[test]
    fn run_xml_loop_reports_position_of_malformed_xml() {
        let position = |xml: &str| match run_xml_loop(xml, &mut Recorder::default()) {
            Err(XmlTruncated::Malformed { pos, .. }) => pos,
            other => panic!("{other:?}"),
        };
        let near = position("<r><a>x</b>");
        assert!(near > 1);
        // 前に 4 バイト増やすと、位置も 4 バイト後ろになる
        assert_eq!(position("<r><c/><a>x</b>"), near + 4);
    }

    #[test]
    fn run_xml_loop_delivers_events_before_truncation() {
        let mut h = Recorder::default();
        let r = run_xml_loop("<r><a>x</a><b>ta", &mut h);
        assert_eq!(r, Err(XmlTruncated::UnexpectedEof { open: 2 }));
        assert_eq!(
            h.events,
            vec![
                "start:1", "start:1", "text:x", "end", "start:1", "text:ta", "end", "end"
            ]
        );
    }

    #[test]
    fn run_xml_loop_delivers_events_before_malformed() {
        let mut h = Recorder::default();
        let r = run_xml_loop("<r><a>x</b>", &mut h);
        assert!(matches!(r, Err(XmlTruncated::Malformed { .. })), "{r:?}");
        assert_eq!(h.events, vec!["start:1", "start:1", "text:x", "end", "end"]);
    }

    /// 終了タグの名前と、打ち切りの知らせを記録する
    #[derive(Default)]
    struct EndRecorder(Vec<String>);

    impl XmlParseHandler for EndRecorder {
        fn on_start(&mut self, _e: &BytesStart<'_>) {}
        fn on_text(&mut self, _text: &str) {}
        fn on_end(&mut self, e: &BytesEnd<'_>) {
            self.0.push(e.name().as_ref().to_string());
        }
        fn on_truncated(&mut self) {
            self.0.push("!".to_string());
        }
    }

    #[test]
    fn run_xml_loop_closes_open_elements_on_truncation() {
        let word = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
        let foreign = format!(r#"<w:p {word} xmlns:x="urn:x"><x:r><w:r><x:t a="1">te"#);
        let cases: [(&str, &str, &[&str]); 11] = [
            (
                "内側から順に閉じる",
                "<r><a>x</a><b n='1'><c>ta",
                &["a", "!", "c", "b", "r"],
            ),
            ("構文エラー", "<r><a>x</b>", &["!", "a", "r"]),
            ("タグの途中", "<r><a>x</a><b", &["a", "!", "r"]),
            (
                "空要素は開いたままにならない",
                "<r><a/><b>",
                &["a", "!", "b", "r"],
            ),
            (
                "空白とコメントの後の開始",
                "<r>\n <!-- <z> -->\n <a\n>x",
                &["!", "a", "r"],
            ),
            (
                "BOM とマルチバイト文字",
                "\u{feff}<r>あ<a>い",
                &["!", "a", "r"],
            ),
            (
                "CDATA の中の `<`",
                "<r><![CDATA[<z>]]><a>",
                &["!", "a", "r"],
            ),
            ("ハンドラーに渡さない要素", &foreign, &["!", "w:r", "w:p"]),
            (
                "処理命令・DOCTYPE・実体参照の後の開始",
                "<?xml version='1.0'?><!DOCTYPE r><r>&amp;<a><?p <z> ?><b>x",
                &["!", "b", "a", "r"],
            ),
            // 名前の終わりは空白だけ。開始を渡したときと同じ名前で閉じる
            (
                "区切りに見える文字を含む名前",
                "<r><a/x><b\u{c}y>",
                &["!", "b\u{c}y", "a/x", "r"],
            ),
            ("最後まで読めた XML", "<r><a>x</a></r>", &["a", "r"]),
        ];
        for (name, xml, expected) in cases {
            for trim in [false, true] {
                let mut h = EndRecorder::default();
                let _ = run_xml_loop_with(xml, &mut h, trim);
                assert_eq!(h.0, expected, "{name} (trim={trim})");
            }
        }
    }

    #[test]
    fn run_xml_loop_closes_open_elements_beyond_max_depth() {
        let mut h = EndRecorder::default();
        let r = run_xml_loop(&"<a>".repeat(MAX_XML_DEPTH + 1), &mut h);
        assert!(matches!(r, Err(XmlTruncated::TooDeep { .. })), "{r:?}");
        assert_eq!(h.0.iter().filter(|e| *e == "a").count(), MAX_XML_DEPTH);
    }

    #[test]
    fn finish_wraps_partial_with_cause() {
        assert_eq!(finish(Ok(()), 5).unwrap(), 5);
        let cause = XmlTruncated::UnexpectedEof { open: 3 };
        let t = finish(Err(cause.clone()), 5).unwrap_err();
        assert_eq!(t.partial, 5);
        assert_eq!(t.cause, cause);
    }

    fn eof(open: usize) -> XmlTruncated {
        XmlTruncated::UnexpectedEof { open }
    }

    fn err(partial: Vec<&str>, open: usize) -> Result<Vec<String>, Truncated<Vec<String>>> {
        Err(Truncated {
            partial: partial.into_iter().map(String::from).collect(),
            cause: eof(open),
        })
    }

    fn ok(v: Vec<&str>) -> Result<Vec<String>, Truncated<Vec<String>>> {
        Ok(v.into_iter().map(String::from).collect())
    }

    #[test]
    fn collect_tag_texts_and_attr_values_keep_partial_on_truncation() {
        let t = collect_tag_texts("<r><t>a</t><t>b</t>", "t").unwrap_err();
        assert_eq!(t.partial, vec!["a", "b"]);
        assert_eq!(t.cause, eof(1));

        let t = collect_attr_values(r#"<r><p n="x"/><p n="y"/>"#, &["p"], "n").unwrap_err();
        assert_eq!(t.partial, vec!["x", "y"]);
        assert_eq!(t.cause, eof(1));
    }

    #[test]
    fn extract_chart_texts_reads_both_collectors_even_when_truncated() {
        // `t` と `v` の両方を最後まで読み、部分結果を連結する（前者の Err で後者を捨てない）
        let t =
            extract_chart_texts("<c><p><r><t>title</t></r></p><v>cat</v><v>12</v>").unwrap_err();
        assert_eq!(t.partial, vec!["title", "cat"]);
        assert_eq!(t.cause, eof(1));
    }

    #[test]
    fn extract_diagram_texts_keeps_partial_on_truncation() {
        let t = extract_diagram_texts(
            "<d><p><r><t>x</t></r></p><p><r><t></t></r></p><p><r><t>y</t></r></p>",
        )
        .unwrap_err();
        assert_eq!(t.partial, vec!["x", "y"]);
    }

    #[test]
    fn concat_partial_keeps_both_sides_and_the_first_cause() {
        assert_eq!(
            concat_partial(ok(vec!["a"]), ok(vec!["b"])).unwrap(),
            vec!["a", "b"]
        );
        let t = concat_partial(err(vec!["a"], 1), ok(vec!["b"])).unwrap_err();
        assert_eq!((t.partial, t.cause), (vec!["a".into(), "b".into()], eof(1)));
        let t = concat_partial(ok(vec!["a"]), err(vec!["b"], 2)).unwrap_err();
        assert_eq!((t.partial, t.cause), (vec!["a".into(), "b".into()], eof(2)));
        let t = concat_partial(err(vec!["a"], 1), err(vec!["b"], 2)).unwrap_err();
        assert_eq!((t.partial, t.cause), (vec!["a".into(), "b".into()], eof(1)));
    }

    #[test]
    fn map_partial_maps_ok_and_partial() {
        let len = |v: Vec<String>| v.len();
        assert_eq!(map_partial(ok(vec!["a", "b"]), len).unwrap(), 2);
        let t = map_partial(err(vec!["a"], 3), len).unwrap_err();
        assert_eq!((t.partial, t.cause), (1, eof(3)));
    }

    #[test]
    fn malformed_message_is_bounded_and_keeps_both_ends() {
        let name = "a".repeat(100_000);
        let mut handler = Recorder::default();
        let Err(XmlTruncated::Malformed { message, .. }) =
            run_xml_loop(&format!("<r><{name}>x</b></r>"), &mut handler)
        else {
            panic!("構文エラーになるはず");
        };
        let short = {
            let mut handler = Recorder::default();
            match run_xml_loop("<r><a>x</b></r>", &mut handler) {
                Err(XmlTruncated::Malformed { message, .. }) => message,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(message.chars().count(), 200, "{message}");
        assert_eq!(message[..10], short[..10]);
        assert!(message.ends_with(&short[short.len() - 3..]), "{message}");
    }

    /// quick-xml 0.43 の `Error` の `Display` は、種類だけの定型文になる（食い違ったタグの名前が消える）
    #[test]
    fn malformed_message_is_the_detail_without_the_kind() {
        let mut handler = Recorder::default();
        let Err(XmlTruncated::Malformed { message, .. }) =
            run_xml_loop("<r><a>x</b></r>", &mut handler)
        else {
            panic!("構文エラーになるはず");
        };
        assert_eq!(message, "expected `</a>`, but `</b>` was found");
    }

    #[test]
    fn xml_truncated_display_is_japanese() {
        assert_eq!(
            XmlTruncated::UnexpectedEof { open: 2 }.to_string(),
            "2 個の要素が閉じられないまま終わっています"
        );
        assert_eq!(
            XmlTruncated::Malformed {
                pos: 12,
                message: "boom".to_string()
            }
            .to_string(),
            "12 バイト目で XML の構文エラー: boom"
        );
    }
}
