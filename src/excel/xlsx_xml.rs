use quick_xml::Reader;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesEnd, BytesStart, Event};
use std::collections::HashSet;
use std::rc::Rc;

use super::xls::col_num_to_letter;
use crate::xml_ns::FilteringReader;
use crate::xml_util::{
    Partial, RunFilter, Tee, TextBuffer, Truncated, WmlRunState, XmlParseHandler, XmlTruncated,
    attr_str_single_line, extract_dml_paragraphs, finish, map_partial, run_xml_loop, wml_is_on,
};
use crate::zip_util::{shorten_middle, shorten_name};

struct ExtractHfTextHandler<'a> {
    tag: &'a str,
    inside: bool,
    buf: String,
}

impl<'a> ExtractHfTextHandler<'a> {
    fn new(tag: &'a str) -> Self {
        Self {
            tag,
            inside: false,
            buf: String::new(),
        }
    }

    fn into_text(self) -> Option<String> {
        (!self.buf.is_empty()).then_some(self.buf)
    }
}

impl XmlParseHandler for ExtractHfTextHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        if e.local_name().as_ref() == self.tag {
            self.inside = true;
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.inside {
            self.buf.push_str(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        if e.local_name().as_ref() == self.tag {
            self.inside = false;
        }
    }
}

/// ヘッダー・フッターのタグ。[`SheetParts::header_footers`] はこの順に並ぶ
const HF_TAGS: [&str; 6] = [
    "oddHeader",
    "oddFooter",
    "evenHeader",
    "evenFooter",
    "firstHeader",
    "firstFooter",
];

/// `HF_TAGS` の 6 種類を集める。開始と終了は、名前が一致するハンドラーにだけ渡す
/// （シートの要素は多いので、要素ごとに 6 回は呼ばない）
struct HfTextHandlers([ExtractHfTextHandler<'static>; 6]);

impl HfTextHandlers {
    fn new() -> Self {
        Self(HF_TAGS.map(ExtractHfTextHandler::new))
    }

    fn matching(&mut self, name: &str) -> Option<&mut ExtractHfTextHandler<'static>> {
        self.0.iter_mut().find(|h| h.tag == name)
    }
}

impl XmlParseHandler for HfTextHandlers {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        if let Some(h) = self.matching(e.local_name().as_ref()) {
            h.on_start(e);
        }
    }
    fn on_text(&mut self, text: &str) {
        for h in &mut self.0 {
            h.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        if let Some(h) = self.matching(e.local_name().as_ref()) {
            h.on_end(e);
        }
    }
}

/// テスト用: ヘッダー/フッター XML タグから文字列を取得
#[cfg(test)]
fn extract_hf_text(xml: &str, tag: &str) -> Result<Option<String>, Truncated<Option<String>>> {
    let mut handler = ExtractHfTextHandler::new(tag);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.into_text())
}

/// 表示形式の書式文字列（`numFmt` の `formatCode`）が日付・時刻を表すか。
///
/// 最初の区画（`;` より前）に、年月日時分秒の記号 `y` `m` `d` `h` `s` があれば日付・時刻とする。
/// 引用符の中・`\` の次・`_` と `*` の次の文字・`[…]` の中（色・条件・ロケール）は書式記号ではない。
/// `[h]` `[mm]` などの経過時間は日付ではない。
pub fn is_date_format_code(code: &str) -> bool {
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c {
            ';' => return false,
            '"' => {
                for q in chars.by_ref() {
                    if q == '"' {
                        break;
                    }
                }
            }
            '\\' | '_' | '*' => {
                chars.next();
            }
            '[' => {
                let inner: String = chars.by_ref().take_while(|&b| b != ']').collect();
                let lower = inner.to_ascii_lowercase();
                let mut letters = lower.chars();
                if let Some(first) = letters.next()
                    && matches!(first, 'h' | 'm' | 's')
                    && letters.all(|l| l == first)
                {
                    return false;
                }
            }
            _ if matches!(c.to_ascii_lowercase(), 'y' | 'm' | 'd' | 'h' | 's') => return true,
            _ => {}
        }
    }
    false
}

/// workbook.xml の `workbookPr/@date1904`（日付のシリアル値が 1904 年基準か）。
///
/// `workbookPr` を見つけたらその場で返す（以降が切れていても `Ok`）。見つからないまま
/// `Err` か、深さ ≠ 0 の `Eof` で終わったら `Err`（`partial` は `false`）。
pub(crate) fn parse_date1904(xml: &str) -> Result<bool, Truncated<bool>> {
    let mut reader = FilteringReader::new(Reader::from_str(xml));
    let mut depth: usize = 0;
    let cause = loop {
        match reader.read_event() {
            Ok((Event::Start(e), false)) | Ok((Event::Empty(e), false))
                if e.local_name().as_ref() == "workbookPr" =>
            {
                // xsd:boolean なので "1" と "true" が真
                return Ok(e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "date1904")
                    .is_some_and(|a| matches!(attr_str(&a).as_str(), "1" | "true")));
            }
            Ok((Event::Start(_), _)) => depth += 1,
            Ok((Event::End(_), _)) => depth = depth.saturating_sub(1),
            Ok((Event::Eof, _)) => {
                if depth == 0 {
                    return Ok(false);
                }
                break XmlTruncated::UnexpectedEof { open: depth };
            }
            Err(e) => {
                break XmlTruncated::malformed(reader.buffer_position(), &e);
            }
            _ => {}
        }
    };
    Err(Truncated {
        partial: false,
        cause,
    })
}

/// `parse_date_xf_indices` 用ハンドラー。
///
/// numFmt は numFmts の中だけ（dxfs の差分書式の numFmt は番号の意味を変えない）、
/// xf は cellXfs の中だけを数える。
#[derive(Default)]
struct DateXfHandler {
    explicit: std::collections::HashMap<u32, bool>,
    xf_formats: Vec<u32>,
    in_numfmts: bool,
    in_cellxfs: bool,
}

impl DateXfHandler {
    fn collect(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "numFmt" if self.in_numfmts => {
                let (mut id, mut code) = (None, String::new());
                for attr in e.attributes().flatten() {
                    match attr.key.local_name().as_ref() {
                        "numFmtId" => id = attr_str(&attr).parse::<u32>().ok(),
                        "formatCode" => code = attr_str(&attr),
                        _ => {}
                    }
                }
                if let Some(id) = id {
                    self.explicit.insert(id, is_date_format_code(&code));
                }
            }
            "xf" if self.in_cellxfs => {
                let id = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.local_name().as_ref() == "numFmtId")
                    .and_then(|a| attr_str(&a).parse::<u32>().ok())
                    .unwrap_or(0);
                self.xf_formats.push(id);
            }
            _ => {}
        }
    }
}

impl XmlParseHandler for DateXfHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "numFmts" => self.in_numfmts = true,
            "cellXfs" => self.in_cellxfs = true,
            _ => self.collect(e),
        }
    }
    fn on_text(&mut self, _text: &str) {}
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "numFmts" => self.in_numfmts = false,
            "cellXfs" => self.in_cellxfs = false,
            _ => {}
        }
    }
}

/// styles.xml の `cellXfs` のうち、日付・時刻の表示形式を持つ xf の番号の集合。
///
/// `numFmt` 要素を書かずに番号だけで参照できる組み込み書式（ISO/IEC 29500-1 numFmt の一覧）
/// のうち日付・時刻は、全言語共通の 14〜22・45・47 と、ja-JP / zh-TW / zh-CN / ko-KR の
/// 27〜36・50〜58（いずれの言語でも日付・時刻）。46 `[h]:mm:ss` は経過時間なので含めない。
/// `numFmt` で書式文字列が明示された番号は、組み込みの意味より明示を優先する。
pub(crate) fn parse_date_xf_indices(xml: &str) -> Result<HashSet<u32>, Truncated<HashSet<u32>>> {
    let mut handler = DateXfHandler::default();
    let r = run_xml_loop(xml, &mut handler);
    let DateXfHandler {
        explicit,
        xf_formats,
        ..
    } = handler;
    let indices = xf_formats
        .into_iter()
        .enumerate()
        .filter(|&(_, id)| {
            explicit.get(&id).copied().unwrap_or(matches!(
                id,
                14..=22 | 27..=36 | 45 | 47 | 50..=58
            ))
        })
        .map(|(i, _)| i as u32)
        .collect();
    finish(r, indices)
}

/// ヘッダー/フッターの区画（ISO/IEC 29500-1 evenHeader の `&L` / `&C` / `&R`）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HfSection {
    Left,
    Center,
    Right,
}

/// ヘッダー/フッターの生文字列を区画ごとの表示テキストに分ける。
///
/// 区画マーカーが無い文字列は中央とみなす。戻り値は左・中央・右の順で、空の区画は含めない。
pub fn split_hf_sections(raw: &str) -> Vec<(HfSection, String)> {
    let mut texts = [String::new(), String::new(), String::new()];
    let mut current = 1; // 中央
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            texts[current].push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('L') => current = 0,
            Some('C') => current = 1,
            Some('R') => current = 2,
            // `&&` は文字の `&`
            Some('&') => texts[current].push('&'),
            // ページ番号の加減（`&P+1`）
            Some(op @ ('+' | '-')) => texts[current].push(op),
            // 印刷時に値が入るフィールド。Excel のヘッダー編集画面の表記に倣う
            Some(f @ ('P' | 'N' | 'D' | 'T' | 'Z' | 'F' | 'A' | 'G')) => {
                texts[current].push_str(match f {
                    'P' => "&[ページ番号]",
                    'N' => "&[総ページ数]",
                    'D' => "&[日付]",
                    'T' => "&[時刻]",
                    'Z' => "&[パス]",
                    'F' => "&[ファイル名]",
                    'A' => "&[シート名]",
                    _ => "&[図]",
                });
            }
            // 装飾の切り替え（太字・斜体・下線・二重下線・取り消し線・上付き・下付き・輪郭・影）
            Some('B' | 'I' | 'U' | 'E' | 'S' | 'X' | 'Y' | 'O' | 'H') => {}
            // &"フォント名,種類"
            Some('"') => {
                chars.next();
                for q in chars.by_ref() {
                    if q == '"' {
                        break;
                    }
                }
                continue;
            }
            // &フォントサイズ（ポイント）
            Some(d) if d.is_ascii_digit() => {
                while chars.next_if(char::is_ascii_digit).is_some() {}
                continue;
            }
            Some('K') => {
                chars.next();
                skip_hf_color(&mut chars);
                continue;
            }
            _ => {
                texts[current].push(c);
                continue;
            }
        }
        chars.next();
    }
    [HfSection::Left, HfSection::Center, HfSection::Right]
        .into_iter()
        .zip(texts)
        .filter(|(_, t)| !t.is_empty())
        .collect()
}

/// `&K` に続く色指定を読み飛ばす。RGB は `RRGGBB`、テーマ色は `TT±NN`。
/// テーマ色は仕様上 `TTSNN` の 5 文字だが、`&K01+000` のように明度を 3 桁で
/// 書くファイルにも備えて、符号の後の数字は 3 桁まで読む（実ファイルでは未確認）。
fn skip_hf_color(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    let ahead: Vec<char> = chars.clone().take(3).collect();
    if ahead.len() == 3 && matches!(ahead[2], '+' | '-') {
        for _ in 0..3 {
            chars.next();
        }
        for _ in 0..3 {
            if chars.next_if(char::is_ascii_digit).is_none() {
                break;
            }
        }
    } else {
        for _ in 0..6 {
            if chars.next_if(char::is_ascii_hexdigit).is_none() {
                break;
            }
        }
    }
}

// ─── ふりがな（`<rPh>`）の扱い ────────────────────────────────────
//
// `<si>` と `<is>` は同じ CT_Rst 型で、本文（`<t>` / `<r><t>`）の後に
// ふりがな `<rPh sb=".." eb=".."><t>ケイヒ</t></rPh>` と `<phoneticPr/>` を持てる。
// ふりがなも本文と同じ `<t>` を使うため、素朴に `<t>` を拾うと本文と連結され
// 「経費」＋「ケイヒ」→ "経費ケイヒ" になる。**これは除外する。**
//   - `full_value` / `highlighted` は UI・CSV に出るため、表示テキストが壊れる
//   - 基底文字列と読みをまたぐ誤マッチが起きる（"経費ケイヒ" に対する "費ケ" 等）
//   - ふりがなは IME 変換時の自動生成で、編集されない限り本文の著述内容ではない
//   - 読み側の再現率は失っても本文でヒットするため回復可能。誤マッチは回復不能
//   - calamine の xlsx リーダーも `is_phonetic_text` フラグで `<rPh>` 配下の `<t>` を
//     除外している（`calamine/src/xlsx/mod.rs`）。本プロジェクトが .xls で使う BIFF
//     リーダーは別実装だが、ふりがなを含む ExtRst ブロックを読み飛ばすため
//     （`calamine/src/xls.rs`）、結果として .xls 側とも挙動が揃う
//   - 採らなかった選択肢: ふりがなを別 `ItemType` として出す（コメント等と同じ形）。
//     本文を汚さず読み側の再現率も保てるが、需要が観測されておらず `<rPh>` の
//     実ファイル出力形式も未検証のため現時点では採らない
//
// 実装上の注意: 空要素 `<rPh/>` も開始と終了の両方が呼ばれるので
// （`XmlParseHandler::on_empty`）、「`<rPh>` 配下にいる」フラグは残らない。
// 回帰テスト: `parse_shared_strings_empty_phonetic_element_keeps_base_text` /
// `inline_string_empty_phonetic_element_keeps_base_text`

/// `parse_shared_strings` 用ハンドラー
struct ParseSharedStringsHandler {
    filter: RunFilter,
    strings: Vec<Rc<str>>,
    in_si: bool,
    run: WmlRunState,
    current: String,
    /// `<rPh>`（ふりがな）配下にいるか（上の「ふりがな（`<rPh>`）の扱い」参照）
    in_rph: bool,
}

impl XmlParseHandler for ParseSharedStringsHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "si" => {
                self.in_si = true;
                self.current.clear();
                self.run = WmlRunState::new(self.filter);
                self.in_rph = false;
            }
            name => {
                if name == "rPh" {
                    self.in_rph = true;
                }
                self.run.on_start(e, self.in_si && !self.in_rph);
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
            "si" => {
                self.strings
                    .push(Rc::from(std::mem::take(&mut self.current)));
                self.in_si = false;
                self.in_rph = false;
            }
            "rPh" => {
                self.in_rph = false;
            }
            _ => {
                // `on_start` 側で `<rPh>` 配下の `<t>` は委譲していないが、そのゲートが
                // 将来緩んでも本文に混ざらないよう、`in_rph` のときは結果を捨てる
                let text = self.run.on_end(e);
                if !self.in_rph
                    && let Some(t) = text
                {
                    self.current.push_str(&t);
                }
            }
        }
    }
}

/// sharedStrings.xml を解析して文字列テーブルを返す
/// skip_strikethrough=true のとき <strike/> を持つ run のテキストを除外する
/// ふりがな（`<rPh>`）配下のテキストは除外する（理由: 上の解説ブロック）
///
/// 各文字列を `Rc<str>` で返すのは、参照するセル（[`SheetCell`]）の間で本文を共有するため。
/// セルごとに複製すると、長い文字列を多数のセルが参照するブックで
/// 「セル数 × 文字列長」のメモリを使う。
#[allow(clippy::type_complexity)] // T を 2 回書く Result<T, Truncated<T>>。別名にすると cargo-mutants が戻り値を Result と認識できない（DP-XML-9）
pub(crate) fn parse_shared_strings(
    xml: &str,
    skip_strikethrough: bool,
) -> Result<Vec<Rc<str>>, Truncated<Vec<Rc<str>>>> {
    let filter = RunFilter {
        skip_strikethrough,
        exclude_hidden: false,
    };
    let mut handler = ParseSharedStringsHandler {
        filter,
        strings: Vec::new(),
        in_si: false,
        run: WmlRunState::new(filter),
        current: String::new(),
        in_rph: false,
    };
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.strings)
}

/// workbook.xml からシート名と rId のマッピングを返す
#[allow(clippy::type_complexity)] // T を 2 回書く Result<T, Truncated<T>>。別名にすると cargo-mutants が戻り値を Result と認識できない（DP-XML-9）
pub(crate) fn parse_workbook_sheets(
    xml: &str,
) -> Result<Vec<(String, String, String)>, Truncated<Vec<(String, String, String)>>> {
    // returns vec of (sheet_name, r:id, state)
    let mut handler = WorkbookSheetsHandler { sheets: Vec::new() };
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.sheets)
}

/// `parse_workbook_sheets` 用ハンドラー。
struct WorkbookSheetsHandler {
    sheets: Vec<(String, String, String)>,
}

impl WorkbookSheetsHandler {
    fn collect(&mut self, e: &BytesStart<'_>) {
        if e.local_name().as_ref() != "sheet" {
            return;
        }
        let mut name = None;
        let mut rid = String::new();
        let mut state = String::new();
        for attr in e.attributes().flatten() {
            let key = attr.key.local_name();
            let val = attr_str_single_line(&attr.value);
            match key.as_ref() {
                "name" => name = Some(val),
                "id" => rid = val, // r:id → local name = "id"
                "state" => state = val,
                _ => {}
            }
        }
        // 名前が空のシートも中身を検索する（表示する名前は呼び出し側で付ける）。
        // `name` 属性そのものが無い要素は、シートとして扱わない
        if let Some(name) = name {
            self.sheets.push((name, rid, state));
        }
    }
}

impl XmlParseHandler for WorkbookSheetsHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.collect(e);
    }
    fn on_text(&mut self, _text: &str) {}
    fn on_end(&mut self, _e: &BytesEnd<'_>) {}
}

/// セル参照文字列（例: "B3", "AA12"）から列番号（1始まり）を返す
pub fn col_str_to_num(cell_ref: &str) -> u32 {
    let mut num = 0u32;
    for c in cell_ref.chars() {
        if c.is_ascii_alphabetic() {
            // 列の上限はファイルの内容で超えられるので、飽和させる
            num = num
                .saturating_mul(26)
                .saturating_add(c.to_ascii_uppercase() as u32 - b'A' as u32 + 1);
        } else {
            break;
        }
    }
    num
}

/// セルの番地とみなす長さの上限。シートの最大の番地 `XFD1048576` は 10 文字
const MAX_CELL_ADDRESS_LEN: usize = 20;

/// 条件付き書式と入力規則の範囲（`sqref`）の文字数の上限。離れた範囲を並べた正当な値もあるので、名前より長くする
const MAX_SQREF_CHARS: usize = 1_000;

/// `r` の値が `B3` の形の番地か。
///
/// 番地はヒットの数だけ複製されるので、`MAX_CELL_ADDRESS_LEN` を超えるものは番地とみなさない（S-21）
fn is_cell_address(s: &str) -> bool {
    if s.len() > MAX_CELL_ADDRESS_LEN {
        return false;
    }
    let digits = s.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    digits.len() < s.len() && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

// 状態遷移:
// <col>          → 非表示列の範囲を hidden_col_mins に記録
// <row>          → current_row を更新、hidden=1 のとき hidden_rows に追加
//                  r がない・数値でない行は、直前の行の次の番号
// <c>            → cell_ref/cell_type/cell_style を記録、is_cell_in_hidden_col を更新
//                  r がない・番地でないセルは、直前のセルの次の列
//                  in_c=true, value_buf/is_buf をクリア、WmlRunState をリセット
//   <v>          → in_v=true, value_buf.clear()
//   text          → in_v のとき value_buf、run.in_t のとき run に蓄積
//   </v>         → in_v=false, セル値を確定:
//                  t="s" → 共有文字列インデックスを shared_strings で解決
//                  t="str"/"inlineStr" → value_buf をそのまま使用
//                  t="n"/""（数値。"" は既定値 n）→ 格納値をそのまま使用
//                  t="b"/"e"/"d" → スキップ
//   <rPh>        → in_rph=true
//   <r>/<t> 等  → in_c かつ非 in_rph のとき WmlRunState に委譲（inlineStr の run 収集）
//   </t>         → run 単位のテキストが確定し is_buf に追記（取り消し線 run は除外）
//                  ふりがな（in_rph）配下のテキストは捨てる
//   </rPh>       → in_rph=false
// </c>           → in_c=false, in_rph=false,
//                  t="inlineStr" かつ is_buf が空でなければ results に push
// ※ 非表示行/列・取り消し線スタイルはセル確定時に skip 判定する
// ※ inlineStr を run ごとでなくセル単位で push するのは sharedStrings（`</si>` で連結）と
//    粒度を揃えるため。揃っていないと run をまたぐ語が格納方式次第でヒットしなくなる。
/// セル単位のスキップ判定に必要な状態。
///
/// `ParseSheetCellsHandler`（セル値）と `ParseCellFormulasHandler`（数式）は、
/// 収集する中身は違うが「どのセルを飛ばすか」の判断材料は完全に同じ。
/// `<col>` / `<row>` / `<c>` の解釈とスキップ条件をここに集約する。
struct CellContext<'a> {
    exclude_hidden: bool,
    strike_xf_indices: &'a HashSet<u32>,
    hidden_rows: HashSet<u32>,
    hidden_col_mins: Vec<(u32, u32)>, // (min, max) for hidden cols
    current_row: u32,
    /// 直前の `<c>` の列番号（行の先頭では 0）
    current_col: u32,
    cell_ref: String,
    cell_type: String,
    cell_style: u32, // s 属性値（スタイルインデックス）
    is_cell_in_hidden_col: bool,
}

impl<'a> CellContext<'a> {
    fn new(exclude_hidden: bool, strike_xf_indices: &'a HashSet<u32>) -> Self {
        Self {
            exclude_hidden,
            strike_xf_indices,
            hidden_rows: HashSet::new(),
            hidden_col_mins: Vec::new(),
            current_row: 0,
            current_col: 0,
            cell_ref: String::new(),
            cell_type: String::new(),
            cell_style: u32::MAX,
            is_cell_in_hidden_col: false,
        }
    }

    /// `<col>` / `<row>` / `<c>` を解釈する。処理したときだけ `true` を返す。
    ///
    /// 呼び出し側は `true` かつ `<c>` のとき、自身の収集バッファをリセットする。
    /// `<c>` 以外の要素（`<v>` / `<t>` / `<f>`）は各ハンドラーの責務なので触らない。
    ///
    /// **不変条件: `false` を返す経路では自身の状態を一切変更しない。**
    /// `ParseCellFormulasHandler` はシート内のあらゆる要素を
    /// この関数に通すため（対象要素のリストを持たせないための設計）、
    /// 対象外の要素が状態を書き換えないことが正しさの前提になっている。
    fn handle_start(&mut self, e: &BytesStart<'_>) -> bool {
        match e.local_name().as_ref() {
            "col" => {
                let mut hidden = false;
                let mut min = 0u32;
                let mut max = 0u32;
                for attr in e.attributes().flatten() {
                    match attr.key.local_name().as_ref() {
                        "hidden" => {
                            let v = attr_str(&attr);
                            hidden = v == "1" || v.eq_ignore_ascii_case("true");
                        }
                        "min" => min = attr_str(&attr).parse().unwrap_or(0),
                        "max" => max = attr_str(&attr).parse().unwrap_or(0),
                        _ => {}
                    }
                }
                if hidden {
                    self.hidden_col_mins.push((min, max));
                }
                true
            }
            "row" => {
                let mut row_num = None;
                let mut hidden = false;
                for attr in e.attributes().flatten() {
                    match attr.key.local_name().as_ref() {
                        "r" => row_num = attr_str(&attr).parse().ok(),
                        "hidden" => {
                            let v = attr_str(&attr);
                            hidden = v == "1" || v.eq_ignore_ascii_case("true");
                        }
                        _ => {}
                    }
                }
                let row_num = row_num.unwrap_or_else(|| self.current_row.saturating_add(1));
                self.current_row = row_num;
                self.current_col = 0;
                if hidden {
                    self.hidden_rows.insert(row_num);
                }
                true
            }
            "c" => {
                self.cell_ref.clear();
                self.cell_type.clear();
                self.cell_style = u32::MAX;
                for attr in e.attributes().flatten() {
                    match attr.key.local_name().as_ref() {
                        // セルは多いので、番地と型は領域を使い回し、書式番号は複製せずに読む
                        "r" => set_attr(&mut self.cell_ref, &attr),
                        "t" => set_attr(&mut self.cell_type, &attr),
                        "s" => {
                            let v = &attr.value;
                            self.cell_style = if v.contains('&') {
                                attr_str(&attr).parse()
                            } else {
                                v.parse()
                            }
                            .unwrap_or(u32::MAX);
                        }
                        _ => {}
                    }
                }
                // 列番号を取得して非表示チェック
                let col_num = if is_cell_address(&self.cell_ref) {
                    col_str_to_num(&self.cell_ref)
                } else {
                    let col = self.current_col.saturating_add(1);
                    self.cell_ref = format!(
                        "{}{}",
                        col_num_to_letter(col as usize - 1),
                        self.current_row.max(1)
                    );
                    col
                };
                self.current_col = col_num;
                self.is_cell_in_hidden_col = self
                    .hidden_col_mins
                    .iter()
                    .any(|&(min, max)| col_num >= min && col_num <= max);
                true
            }
            _ => false,
        }
    }

    /// 非表示行/列・取り消し線スタイルによるスキップ判定
    fn should_skip_cell(&self) -> bool {
        (self.exclude_hidden
            && (self.hidden_rows.contains(&self.current_row) || self.is_cell_in_hidden_col))
            || (!self.strike_xf_indices.is_empty()
                && self.strike_xf_indices.contains(&self.cell_style))
    }
}

/// セル値を集めるハンドラー
///
/// inlineStr は `<is>` 配下の run（`<r>`）を `WmlRunState` で収集し、`</c>` で
/// 1セル1エントリとして確定する。sharedStrings 側が `</si>` で run を連結するのと
/// 粒度を揃えるため（揃っていないと、同じ見た目のセルでも格納方式次第で
/// run をまたぐ語がヒットしなくなる）。
///
/// run コンテナの判定に `<is>` ではなく `in_c` を使うのは意図的:
/// `<is>` を省いて `<c t="inlineStr"><t>…</t></c>` と書く生成系があった場合でも
/// 取りこぼさない。`</c>` は必ず来る（空要素 `<c/>` でも終了が呼ばれる）ので push 地点として安全。
///
/// ただし `<rPh>`（ふりがな）配下の `<t>` は本文ではないので委譲しない
/// （理由と実装上の注意: 上の「ふりがな（`<rPh>`）の扱い」）。
struct ParseSheetCellsHandler<'a> {
    shared_strings: &'a [Rc<str>],
    ctx: CellContext<'a>,
    /// 日付・時刻の表示形式を持つ xf の番号（`parse_date_xf_indices`）
    date_xf_indices: &'a HashSet<u32>,
    results: Vec<SheetCell>,
    in_v: bool,
    value_buf: String,
    /// `<c>` の内側にいるか（inlineStr の run コンテナ判定）
    in_c: bool,
    filter: RunFilter,
    run: WmlRunState,
    /// セル単位の inlineStr テキスト（run をまたいで蓄積する）
    is_buf: String,
    /// `<rPh>`（ふりがな）配下にいるか（「ふりがな（`<rPh>`）の扱い」参照）
    in_rph: bool,
}

impl<'a> ParseSheetCellsHandler<'a> {
    fn new(
        shared_strings: &'a [Rc<str>],
        exclude_hidden: bool,
        strike_xf_indices: &'a HashSet<u32>,
        skip_strikethrough: bool,
        date_xf_indices: &'a HashSet<u32>,
    ) -> Self {
        // hidden row/col filtering は row/col の hidden 属性で行う
        // exclude_hidden は非表示行/列の話で run 単位の隠し文字ではないため RunFilter には渡さない
        let filter = RunFilter {
            skip_strikethrough,
            exclude_hidden: false,
        };
        Self {
            shared_strings,
            ctx: CellContext::new(exclude_hidden, strike_xf_indices),
            date_xf_indices,
            results: Vec::new(),
            in_v: false,
            value_buf: String::new(),
            in_c: false,
            filter,
            run: WmlRunState::new(filter),
            is_buf: String::new(),
            in_rph: false,
        }
    }
}

impl XmlParseHandler for ParseSheetCellsHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        if e.local_name().as_ref() == "rPh" {
            self.in_rph = true;
        }
        // --- 非表示行/列の記録・セル境界（共通） ---
        if self.ctx.handle_start(e) {
            if e.local_name().as_ref() == "c" {
                self.value_buf.clear();
                self.is_buf.clear();
                self.in_c = true;
                self.run = WmlRunState::new(self.filter);
                self.in_rph = false;
            }
            return;
        }
        // --- テキスト収集 ---
        if e.local_name().as_ref() == "v" {
            self.in_v = true;
            self.value_buf.clear();
            return;
        }
        // `<r>` / `<rPr>` / `<strike>` / `<t>` は run 収集に委譲する
        // （ふりがな配下では委譲しない = `<rPh><t>` を拾わない）
        self.run.on_start(e, self.in_c && !self.in_rph);
    }
    fn on_text(&mut self, text: &str) {
        if self.in_v {
            self.value_buf.push_str(text);
        } else if self.run.in_t {
            self.run.on_text(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "v" if self.in_v => {
                self.in_v = false;
                // セル値を確定: 型に応じて共有文字列解決または直接利用
                if !self.ctx.should_skip_cell() {
                    let text: Rc<str> = if self.ctx.cell_type == "s" {
                        // 共有文字列インデックス
                        self.value_buf
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|i| self.shared_strings.get(i))
                            .cloned()
                            .unwrap_or_default()
                    } else if self.ctx.cell_type == "str"
                        || self.ctx.cell_type == "inlineStr"
                        // 数値は格納値のまま返す。日付・時刻の書式なら is_date を立て、
                        // 呼び出し側が日付の書き方にする（DP-PARSER-14）。
                        // `t` 省略は既定値 `n` と同じ意味（ECMA-376 ST_CellType）
                        || self.ctx.cell_type == "n"
                        || self.ctx.cell_type.is_empty()
                    {
                        Rc::from(std::mem::take(&mut self.value_buf))
                    } else {
                        // 真偽値（b）・エラー（e）・ISO 日付（d）はスキップ
                        Rc::default()
                    };
                    if !text.is_empty() {
                        let is_number = self.ctx.cell_type == "n" || self.ctx.cell_type.is_empty();
                        // `s` 省略時の既定値は xf 0
                        let style = match self.ctx.cell_style {
                            u32::MAX => 0,
                            s => s,
                        };
                        self.results.push(SheetCell {
                            cell_ref: self.ctx.cell_ref.clone(),
                            text,
                            is_date: is_number && self.date_xf_indices.contains(&style),
                        });
                    }
                }
            }
            // inlineStr は run を連結したうえでセル単位に確定する
            "c" => {
                self.in_c = false;
                self.in_rph = false;
                if self.ctx.cell_type == "inlineStr"
                    && !self.ctx.should_skip_cell()
                    && !self.is_buf.is_empty()
                {
                    self.results.push(SheetCell {
                        cell_ref: self.ctx.cell_ref.clone(),
                        text: Rc::from(std::mem::take(&mut self.is_buf)),
                        is_date: false,
                    });
                }
            }
            "rPh" => {
                self.in_rph = false;
            }
            // `on_start` 側でセル外・ふりがな配下の `<t>` は委譲していないが、そのゲートが
            // 将来緩んでも本文に混ざらないよう、`in_c` / `in_rph` でも確認する
            // （状態を進めるため、`on_end` は呼んだうえで結果を捨てる）
            _ => {
                let text = self.run.on_end(e);
                if self.in_c
                    && !self.in_rph
                    && let Some(t) = text
                {
                    self.is_buf.push_str(&t);
                }
            }
        }
    }
    /// `12` は `123` の途中かもしれず、別の共有文字列や別の数値を指すので、値として確定しない
    fn on_truncated(&mut self) {
        self.in_v &= self.ctx.cell_type == "str";
    }
}

/// テスト用: セル値を集めながら、集めたセルごとの型（`t` 属性）も記録する。
/// 型は検索結果に使わないので、`SheetCell` は持たない
#[cfg(test)]
struct CellTypeRecorder<'a> {
    cells: ParseSheetCellsHandler<'a>,
    types: Vec<String>,
}

#[cfg(test)]
impl XmlParseHandler for CellTypeRecorder<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.cells.on_start(e);
    }
    fn on_text(&mut self, text: &str) {
        self.cells.on_text(text);
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        self.cells.on_end(e);
        // セルが増えたときの型が、そのセルの型
        self.types
            .resize(self.cells.results.len(), self.cells.ctx.cell_type.clone());
    }
    fn on_truncated(&mut self) {
        self.cells.on_truncated();
    }
}

/// テスト用: 日付の判定をせずにセル値を読み、`(cell_ref, cell_type, text)` の組で返す。
#[cfg(test)]
fn parse_sheet_cells(
    xml: &str,
    shared_strings: &[String],
    exclude_hidden: bool,
    strike_xf_indices: &HashSet<u32>,
    skip_strikethrough: bool,
) -> Vec<(String, String, String)> {
    let shared_strings: Vec<Rc<str>> = shared_strings.iter().map(|s| Rc::from(&**s)).collect();
    let no_dates = HashSet::new();
    let mut handler = CellTypeRecorder {
        cells: ParseSheetCellsHandler::new(
            &shared_strings,
            exclude_hidden,
            strike_xf_indices,
            skip_strikethrough,
            &no_dates,
        ),
        types: Vec::new(),
    };
    run_xml_loop(xml, &mut handler).unwrap();
    handler
        .cells
        .results
        .into_iter()
        .zip(handler.types)
        .map(|(c, cell_type)| (c.cell_ref, cell_type, c.text.to_string()))
        .collect()
}

/// シート XML から抽出した 1 セル。
#[derive(Debug, Clone, PartialEq)]
pub struct SheetCell {
    pub cell_ref: String,
    /// 格納値（数値セルはシリアル値などの格納値のまま）。
    /// 共有文字列のセル（`t="s"`）は、共有文字列テーブルと本文を共有する
    pub text: Rc<str>,
    /// 日付・時刻の表示形式を持つ数値セルか（呼び出し側が `date_text::date_texts` で照合文字列にする）
    pub is_date: bool,
}

/// テスト用: シート XML からセル値を抽出する（引数の意味は [`parse_sheet`] と同じ）
#[cfg(test)]
fn parse_sheet_cells_with_dates(
    xml: &str,
    shared_strings: &[Rc<str>],
    exclude_hidden: bool,
    strike_xf_indices: &HashSet<u32>,
    skip_strikethrough: bool,
    date_xf_indices: &HashSet<u32>,
) -> Result<Vec<SheetCell>, Truncated<Vec<SheetCell>>> {
    let mut handler = ParseSheetCellsHandler::new(
        shared_strings,
        exclude_hidden,
        strike_xf_indices,
        skip_strikethrough,
        date_xf_indices,
    );
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

/// シート 1 枚を 1 回解析して集めた結果。打ち切られた場合は、どれも部分結果と同じ原因を持つ
pub(crate) struct SheetParts {
    pub cells: Partial<Vec<SheetCell>>,
    /// `include_formulas` のときだけ `Some`
    pub formulas: Option<SheetFormulas>,
    /// `HF_TAGS` の順（奇数ページ・偶数ページ・先頭ページの、ヘッダーとフッター）
    pub header_footers: [Partial<Option<String>>; 6],
}

/// 数式を検索するときだけ集めるもの
pub(crate) struct SheetFormulas {
    /// `(cell_ref, formula_text)`
    pub cells: Partial<Vec<(String, String)>>,
    /// `(sqref, formula_text)`。1 cfRule = 1 件
    pub conditional_formats: Partial<Vec<(String, String)>>,
    /// `(sqref, formula_text)`。1 dataValidation = 1 件
    pub data_validations: Partial<Vec<(String, String)>>,
}

/// シート XML を 1 回解析して、検索する内容を集める。
/// inline_string は type="inlineStr"、shared_string は type="s" でインデックス参照
/// exclude_hidden=true のとき非表示行・列をスキップする
/// strike_xf_indices: 取り消し線フォントを持つ xf インデックス集合（空=スキップなし）
/// skip_strikethrough=true のとき inlineStr セル内の `<rPr><strike/>` を持つ run を除外する
/// date_xf_indices（[`parse_date_xf_indices`]）の書式を持つ数値セルに `is_date` を立てる
/// include_formulas=false のときは、数式・条件付き書式・入力規則のハンドラーを動かさない
///
/// `skip_strikethrough` を `exclude_hidden` と隣接させず後ろに置くのは意図的:
/// 間に `&HashSet<u32>` が挟まるため、2つの bool を取り違えるとコンパイルエラーになる。
/// bare bool を受けて内部で `RunFilter` を組むのは `parse_shared_strings` と同じ形。
pub(crate) fn parse_sheet(
    xml: &str,
    shared_strings: &[Rc<str>],
    exclude_hidden: bool,
    strike_xf_indices: &HashSet<u32>,
    skip_strikethrough: bool,
    date_xf_indices: &HashSet<u32>,
    include_formulas: bool,
) -> SheetParts {
    let cells = ParseSheetCellsHandler::new(
        shared_strings,
        exclude_hidden,
        strike_xf_indices,
        skip_strikethrough,
        date_xf_indices,
    );
    let formulas = include_formulas.then(|| {
        Tee(
            ParseCellFormulasHandler::new(exclude_hidden, strike_xf_indices),
            Tee(
                ParseConditionalFormatsHandler::default(),
                ParseDataValidationsHandler::default(),
            ),
        )
    });
    let mut all = Tee(cells, Tee(HfTextHandlers::new(), formulas));
    let r = run_xml_loop(xml, &mut all);
    let Tee(cells, Tee(header_footers, formulas)) = all;
    SheetParts {
        cells: finish(r.clone(), cells.results),
        formulas: formulas.map(|Tee(cells, Tee(conditional, validations))| SheetFormulas {
            cells: finish(r.clone(), cells.results),
            conditional_formats: finish(r.clone(), conditional.results),
            data_validations: finish(r.clone(), validations.results),
        }),
        header_footers: header_footers.0.map(|h| finish(r.clone(), h.into_text())),
    }
}

fn attr_str(a: &quick_xml::events::attributes::Attribute<'_>) -> String {
    crate::xml_util::attr_str(&a.value)
}

/// [`attr_str`] と同じ内容を、`buf` の領域を使い回して入れる
fn set_attr(buf: &mut String, a: &quick_xml::events::attributes::Attribute<'_>) {
    if a.value.contains('&') {
        *buf = attr_str(a);
    } else {
        buf.clear();
        buf.push_str(&a.value);
    }
}

// 状態遷移:
// <col>          → 非表示列の範囲を hidden_col_mins に記録
// <row>          → current_row を更新、hidden=1 のとき hidden_rows に追加
// <c>            → cell_ref/cell_style を記録、is_cell_in_hidden_col を更新
//   <f>          → in_f=true, formula_buf.clear()
//   text          → in_f のとき formula_buf に蓄積
//   </f>         → in_f=false
// </c>           → formula_buf が空でなければ非表示/取り消し線チェック後に results に push
/// セルの数式を集めるハンドラー
struct ParseCellFormulasHandler<'a> {
    ctx: CellContext<'a>,
    results: Vec<(String, String)>,
    in_f: bool,
    formula_buf: String,
}

impl<'a> ParseCellFormulasHandler<'a> {
    fn new(exclude_hidden: bool, strike_xf_indices: &'a HashSet<u32>) -> Self {
        Self {
            ctx: CellContext::new(exclude_hidden, strike_xf_indices),
            results: Vec::new(),
            in_f: false,
            formula_buf: String::new(),
        }
    }
}

impl XmlParseHandler for ParseCellFormulasHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        // --- 非表示行/列の記録・セル境界（共通） ---
        if self.ctx.handle_start(e) {
            if e.local_name().as_ref() == "c" {
                self.formula_buf.clear();
            }
            return;
        }
        // --- 数式テキスト収集 ---
        if e.local_name().as_ref() == "f" {
            self.in_f = true;
            self.formula_buf.clear();
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.in_f {
            self.formula_buf.push_str(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "f" => {
                self.in_f = false;
            }
            "c" if !self.formula_buf.is_empty() && !self.ctx.should_skip_cell() => {
                // `<c>` が入れ子でも同じ数式を繰り返し追加しないよう、取り出して空にする
                let formula = std::mem::take(&mut self.formula_buf);
                self.results.push((self.ctx.cell_ref.clone(), formula));
            }
            _ => {}
        }
    }
}

/// テスト用: シート XML からセル数式テキストを抽出する
/// 戻り値: Vec<(cell_ref, formula_text)>
/// exclude_hidden=true のとき非表示行・列をスキップする
/// strike_xf_indices に含まれるスタイルのセルをスキップする
#[cfg(test)]
#[allow(clippy::type_complexity)] // T を 2 回書く Result<T, Truncated<T>>。別名にすると cargo-mutants が戻り値を Result と認識できない（DP-XML-9）
fn parse_cell_formulas(
    xml: &str,
    exclude_hidden: bool,
    strike_xf_indices: &HashSet<u32>,
) -> Result<Vec<(String, String)>, Truncated<Vec<(String, String)>>> {
    let mut handler = ParseCellFormulasHandler::new(exclude_hidden, strike_xf_indices);
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

// 状態遷移:
// <conditionalFormatting> → in_cf=true, sqref 属性を current_sqref に記録
//   <cfRule>              → in_cf_rule=true, formula_parts.clear()
//     <formula>           → in_formula=true, formula_buf.clear()
//     text                → in_formula のとき formula_buf に蓄積
//     </formula>          → in_formula=false, formula_buf を formula_parts に push
//   </cfRule>             → in_cf_rule=false, formula_parts を ", " で結合して results に push
//                           （<formula> を持たない cfRule はスキップ）
// </conditionalFormatting>→ in_cf=false
/// 条件付き書式の数式を集めるハンドラー
#[derive(Default)]
struct ParseConditionalFormatsHandler {
    results: Vec<(String, String)>,
    current_sqref: String,
    in_cf: bool,
    in_cf_rule: bool,
    in_formula: bool,
    formula_parts: Vec<String>,
    formula_buf: TextBuffer,
}

impl XmlParseHandler for ParseConditionalFormatsHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            // --- 条件付き書式範囲: sqref を記録 ---
            "conditionalFormatting" => {
                self.in_cf = true;
                self.current_sqref.clear();
                for attr in e.attributes().flatten() {
                    if attr.key.local_name().as_ref() == "sqref" {
                        self.current_sqref = shorten_middle(attr_str(&attr), MAX_SQREF_CHARS);
                    }
                }
            }
            // --- ルール境界 ---
            "cfRule" if self.in_cf => {
                self.in_cf_rule = true;
                self.formula_parts.clear();
            }
            // --- 数式テキスト収集 ---
            "formula" if self.in_cf_rule => {
                self.in_formula = true;
                self.formula_buf.clear();
            }
            _ => {}
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.in_formula {
            self.formula_buf.push(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "formula" if self.in_cf_rule => {
                self.in_formula = false;
                if let Some(trimmed) = self.formula_buf.take() {
                    self.formula_parts.push(trimmed);
                }
            }
            "cfRule" => {
                self.in_cf_rule = false;
                self.in_formula = false;
                // 受け付けていない `</cfRule>` で同じ数式を追加しないよう、取り出して空にする
                let parts = std::mem::take(&mut self.formula_parts);
                if !parts.is_empty() {
                    self.results
                        .push((self.current_sqref.clone(), parts.join(", ")));
                }
            }
            "conditionalFormatting" => {
                self.in_cf = false;
                self.in_cf_rule = false;
                self.in_formula = false;
            }
            _ => {}
        }
    }
}

/// テスト用: シート XML から条件付き書式ルールの数式テキストを抽出する
/// 戻り値: Vec<(sqref, formula_text)>
/// 1 cfRule = 1 件。<formula> 複数（between 等）は ", " で連結する。
#[cfg(test)]
#[allow(clippy::type_complexity)] // T を 2 回書く Result<T, Truncated<T>>。別名にすると cargo-mutants が戻り値を Result と認識できない（DP-XML-9）
fn parse_conditional_formats(
    xml: &str,
) -> Result<Vec<(String, String)>, Truncated<Vec<(String, String)>>> {
    let mut handler = ParseConditionalFormatsHandler::default();
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

// 状態遷移:
// <comment>         → in_comment=true, ref 属性を記録, comment_texts.clear()
//                     ※ <authors>/<author> は意図的に無視する（doc コメント参照）
//   <t>             → in_t=true, text_buf.clear()
//   text            → in_t のとき text_buf に蓄積
//   </t>            → in_t=false, text_buf を comment_texts に push
// </comment>        → in_comment=false, comment_texts を結合して results に push
/// `parse_comments_xml` 用ハンドラー
struct ParseCommentsXmlHandler {
    results: Vec<(String, String)>,
    in_comment: bool,
    current_ref: String,
    in_t: bool,
    text_buf: String,
    comment_texts: Vec<String>,
}

impl XmlParseHandler for ParseCommentsXmlHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            // --- コメント境界: セル参照を記録 ---
            "comment" => {
                self.in_comment = true;
                self.current_ref.clear();
                self.comment_texts.clear();
                for attr in e.attributes().flatten() {
                    if attr.key.local_name().as_ref() == "ref" {
                        self.current_ref = shorten_name(attr_str(&attr));
                    }
                }
            }
            // --- コメントテキスト収集 ---
            "t" if self.in_comment => {
                self.in_t = true;
                self.text_buf.clear();
            }
            _ => {}
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.in_t {
            self.text_buf.push_str(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "t" if self.in_t => {
                self.in_t = false;
                if !self.text_buf.is_empty() {
                    self.comment_texts.push(std::mem::take(&mut self.text_buf));
                }
            }
            "comment" => {
                self.in_comment = false;
                // `<comment>` が入れ子でも同じ文字列を繰り返し追加しないよう、取り出して空にする
                let combined = std::mem::take(&mut self.comment_texts).concat();
                if !combined.is_empty() {
                    self.results.push((self.current_ref.clone(), combined));
                }
            }
            _ => {}
        }
    }
}

/// comments XML からコメントテキストを抽出する
/// 戻り値: Vec<(cell_ref, text)>
///
/// 作成者（`<authors>`/`<author>`）は意図的に取得しない。Office 側のユーザー名設定に
/// 依存し信頼できない値のため、`location` 列に混ぜると意味が壊れる。将来スレッドコメント
/// の返信テキストに対応する場合、互換プレースホルダーの作成者は `tc={uid}` 形式（MS-XLSX
/// 仕様）になるため、そのときは判別キーとして再検討の余地がある。
#[allow(clippy::type_complexity)] // T を 2 回書く Result<T, Truncated<T>>。別名にすると cargo-mutants が戻り値を Result と認識できない（DP-XML-9）
pub(crate) fn parse_comments_xml(
    xml: &str,
) -> Result<Vec<(String, String)>, Truncated<Vec<(String, String)>>> {
    let mut handler = ParseCommentsXmlHandler {
        results: Vec::new(),
        in_comment: false,
        current_ref: String::new(),
        in_t: false,
        text_buf: String::new(),
        comment_texts: Vec::new(),
    };
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

/// drawing XML から図形テキストを `<a:p>` 単位で抽出する
/// skip_strikethrough=true のとき <a:rPr strike="sngStrike/dblStrike"> を持つ run を除外する
pub(crate) fn extract_drawing_texts(
    xml: &str,
    skip_strikethrough: bool,
) -> Result<Vec<String>, Truncated<Vec<String>>> {
    extract_dml_paragraphs(xml, skip_strikethrough)
}

/// styles.xml を解析して取り消し線フォントを持つ cellXfs インデックス集合を返す
/// セルの `s` 属性値をこの集合と照合することでセルスタイル strikethrough を判定できる
pub(crate) fn parse_strike_xf_indices(xml: &str) -> Result<HashSet<u32>, Truncated<HashSet<u32>>> {
    let mut handler = StrikeXfHandler::default();
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.strike_xfs)
}

/// `parse_strike_xf_indices` 用ハンドラー。
#[derive(Default)]
struct StrikeXfHandler {
    strike_fonts: HashSet<u32>,
    strike_xfs: HashSet<u32>,
    in_fonts: bool,
    in_cellxfs: bool,
    in_font: bool,
    font_idx: u32,
    xf_idx: u32,
    current_font_has_strike: bool,
}

impl StrikeXfHandler {
    fn visit(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "fonts" => {
                self.in_fonts = true;
                self.font_idx = 0;
            }
            "cellXfs" => {
                self.in_cellxfs = true;
                self.xf_idx = 0;
            }
            "font" if self.in_fonts => {
                self.in_font = true;
                self.current_font_has_strike = false;
            }
            "strike" if self.in_font && wml_is_on(e) => {
                self.current_font_has_strike = true;
            }
            "xf" if self.in_cellxfs => {
                let mut font_id: u32 = 0;
                let mut apply_font = true; // 省略時は適用とみなす
                for attr in e.attributes().flatten() {
                    match attr.key.local_name().as_ref() {
                        "fontId" => {
                            font_id = attr
                                .normalized_value(XmlVersion::Implicit1_0)
                                .unwrap_or_default()
                                .parse()
                                .unwrap_or(0)
                        }
                        "applyFont" => {
                            let v = attr
                                .normalized_value(XmlVersion::Implicit1_0)
                                .unwrap_or_default();
                            apply_font = v.as_ref() != "0" && v.as_ref() != "false";
                        }
                        _ => {}
                    }
                }
                if apply_font && self.strike_fonts.contains(&font_id) {
                    self.strike_xfs.insert(self.xf_idx);
                }
                self.xf_idx += 1;
            }
            _ => {}
        }
    }
}

impl XmlParseHandler for StrikeXfHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.visit(e);
    }
    fn on_text(&mut self, _text: &str) {}
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "fonts" => {
                self.in_fonts = false;
            }
            "cellXfs" => {
                self.in_cellxfs = false;
            }
            "font" if self.in_fonts => {
                if self.current_font_has_strike {
                    self.strike_fonts.insert(self.font_idx);
                }
                self.font_idx += 1;
                self.in_font = false;
            }
            _ => {}
        }
    }
}

/// `parse_defined_names` 用ハンドラー
struct ParseDefinedNamesHandler {
    results: Vec<(String, String, Option<u32>)>,
    current_name: String,
    current_local_sheet_id: Option<u32>,
    in_defined_name: bool,
    name_buf: TextBuffer,
}

impl XmlParseHandler for ParseDefinedNamesHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        if e.local_name().as_ref() == "definedName" {
            self.in_defined_name = true;
            self.current_name.clear();
            self.current_local_sheet_id = None;
            self.name_buf.clear();
            for attr in e.attributes().flatten() {
                match attr.key.local_name().as_ref() {
                    "name" => self.current_name = attr_str(&attr),
                    "localSheetId" => {
                        self.current_local_sheet_id = attr_str(&attr).parse::<u32>().ok();
                    }
                    _ => {}
                }
            }
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.in_defined_name {
            self.name_buf.push(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        if e.local_name().as_ref() == "definedName" {
            self.in_defined_name = false;
            if let Some(refers_to) = self.name_buf.take()
                && !self.current_name.is_empty()
            {
                self.results.push((
                    refers_to,
                    self.current_name.clone(),
                    self.current_local_sheet_id,
                ));
            }
        }
    }
}

/// `xl/workbook.xml` の `definedNames`（名前付き範囲）を解析する。
/// 戻り値: Vec<(refers_to, name, local_sheet_id)>。
/// name（ユーザーが付けた識別子）が検索対象コンテンツ、refers_to は location 表示用。
/// localSheetId があればシート限定の名前（シート名への解決は呼び出し側の責務）。
#[allow(clippy::type_complexity)] // T を 2 回書く Result<T, Truncated<T>>。別名にすると cargo-mutants が戻り値を Result と認識できない（DP-XML-9）
pub(crate) fn parse_defined_names(
    xml: &str,
) -> Result<Vec<(String, String, Option<u32>)>, Truncated<Vec<(String, String, Option<u32>)>>> {
    let mut handler = ParseDefinedNamesHandler {
        results: Vec::new(),
        current_name: String::new(),
        current_local_sheet_id: None,
        in_defined_name: false,
        name_buf: TextBuffer::default(),
    };
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

/// 入力規則の数式を集めるハンドラー
#[derive(Default)]
struct ParseDataValidationsHandler {
    results: Vec<(String, String)>,
    current_sqref: String,
    in_dv: bool,
    in_formula: bool,
    formula_parts: Vec<String>,
    formula_buf: TextBuffer,
}

impl XmlParseHandler for ParseDataValidationsHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "dataValidation" => {
                self.in_dv = true;
                self.current_sqref.clear();
                self.formula_parts.clear();
                for attr in e.attributes().flatten() {
                    if attr.key.local_name().as_ref() == "sqref" {
                        self.current_sqref = shorten_middle(attr_str(&attr), MAX_SQREF_CHARS);
                    }
                }
            }
            "formula1" | "formula2" if self.in_dv => {
                self.in_formula = true;
                self.formula_buf.clear();
            }
            _ => {}
        }
    }
    fn on_text(&mut self, text: &str) {
        if self.in_formula {
            self.formula_buf.push(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        match e.local_name().as_ref() {
            "formula1" | "formula2" if self.in_dv => {
                self.in_formula = false;
                if let Some(trimmed) = self.formula_buf.take() {
                    self.formula_parts.push(trimmed);
                }
            }
            "dataValidation" => {
                self.in_dv = false;
                self.in_formula = false;
                let parts = std::mem::take(&mut self.formula_parts);
                if !parts.is_empty() {
                    self.results
                        .push((self.current_sqref.clone(), parts.join(", ")));
                }
            }
            _ => {}
        }
    }
}

/// テスト用: シート XML から入力規則（dataValidation）の formula1/formula2 テキストを抽出する。
/// 戻り値: Vec<(sqref, formula_text)>。1 dataValidation = 1 件。
/// formula1・formula2 の両方がある場合（between 等）は ", " で連結する
/// （`parse_conditional_formats` と同じ規約）。
#[cfg(test)]
#[allow(clippy::type_complexity)] // T を 2 回書く Result<T, Truncated<T>>。別名にすると cargo-mutants が戻り値を Result と認識できない（DP-XML-9）
fn parse_data_validations(
    xml: &str,
) -> Result<Vec<(String, String)>, Truncated<Vec<(String, String)>>> {
    let mut handler = ParseDataValidationsHandler::default();
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

/// `xl/tables/tableN.xml` のルート要素からテーブル名（`name` 属性）を取得する
pub(crate) fn parse_table_name(xml: &str) -> Result<Option<String>, Truncated<Option<String>>> {
    map_partial(
        crate::xml_util::collect_attr_values(xml, &["table"], "name"),
        |v| v.into_iter().next(),
    )
}

/// `xl/slicers/slicerN.xml` の `slicer` 要素から名前（`name` 属性）を収集する。
/// 1ファイルに複数 slicer が含まれる場合に備え全件を返す。
pub(crate) fn parse_slicer_names(xml: &str) -> Result<Vec<String>, Truncated<Vec<String>>> {
    crate::xml_util::collect_attr_values(xml, &["slicer"], "name")
}

#[cfg(test)]
mod tests {
    use super::*;

    // ─── col_str_to_num ─────────────────────────────────────

    #[test]
    fn overlong_cell_addresses_are_replaced_with_the_position() {
        // 20 文字までは番地として扱い、超えたら番地が無いときと同じく位置から決める
        let ok = format!("B{}", "0".repeat(18) + "7");
        let long = format!("C{}", "0".repeat(19) + "7");
        let xml = format!(
            r#"<worksheet><row r="7"><c r="{ok}" t="str"><f>F1</f><v>x</v></c><c r="{long}" t="str"><f>F2</f><v>y</v></c></row></worksheet>"#
        );
        let cells = parse_sheet_cells(&xml, &[], false, &HashSet::new(), false);
        let refs: Vec<&str> = cells.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(refs, [ok.as_str(), "C7"]);
        let formulas = parse_cell_formulas(&xml, false, &HashSet::new()).unwrap();
        let refs: Vec<&str> = formulas.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(refs, [ok.as_str(), "C7"]);
    }

    #[test]
    fn long_sqref_is_shortened_beyond_1000_chars() {
        let exact = "A".repeat(1_000);
        let over = format!("{}{}", "A".repeat(600), "B".repeat(600));
        let short = format!("{}…{}", "A".repeat(500), "B".repeat(499));
        for (sqref, want) in [(&exact, &exact), (&over, &short)] {
            let cf = format!(
                r#"<worksheet><conditionalFormatting sqref="{sqref}"><cfRule><formula>X</formula></cfRule></conditionalFormatting></worksheet>"#
            );
            assert_eq!(&parse_conditional_formats(&cf).unwrap()[0].0, want);
            let dv = format!(
                r#"<worksheet><dataValidation sqref="{sqref}"><formula1>X</formula1></dataValidation></worksheet>"#
            );
            assert_eq!(&parse_data_validations(&dv).unwrap()[0].0, want);
        }
    }

    #[test]
    fn comment_ref_is_shortened_and_not_carried_over() {
        let long = "A".repeat(300);
        let xml = format!(
            r#"<comments><commentList><comment ref="{long}"><t>x</t></comment><comment><t>y</t></comment></commentList></comments>"#
        );
        let got = parse_comments_xml(&xml).unwrap();
        assert_eq!(got[0].0.chars().count(), 255);
        assert_eq!(got[1], (String::new(), "y".to_string()));
    }

    #[test]
    fn cells_referring_to_the_same_shared_string_share_one_allocation() {
        let shared = parse_shared_strings("<sst><si><t>long</t></si></sst>", false).unwrap();
        let xml = r#"<worksheet><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>0</v></c></row></worksheet>"#;
        let cells = parse_sheet_cells_with_dates(
            xml,
            &shared,
            false,
            &HashSet::new(),
            false,
            &HashSet::new(),
        )
        .unwrap();
        assert_eq!(cells.len(), 2);
        for cell in &cells {
            assert!(Rc::ptr_eq(&cell.text, &shared[0]), "{cell:?}");
        }
    }

    // 以下は、終了タグが重なったり余ったりしても、同じ文字列が繰り返し追加されないことを
    // 固定する

    #[test]
    fn stray_end_tags_do_not_fill_shared_string_buffer() {
        let mut handler = ParseSharedStringsHandler {
            filter: RunFilter::default(),
            strings: Vec::new(),
            in_si: false,
            run: WmlRunState::default(),
            current: String::new(),
            in_rph: false,
        };
        let xml = "<sst><si><t>X</t></si><t></t><t></t></sst>";
        run_xml_loop(xml, &mut handler).unwrap();
        assert_eq!(handler.strings.len(), 1);
        assert_eq!(handler.current, "");
    }

    #[test]
    fn stray_end_tags_do_not_repeat_text_in_nested_shared_string() {
        let xml = "<sst><si><si><t>X</t></si><t></t><t></t></si></sst>";
        let strings = parse_shared_strings(xml, false).unwrap();
        let strings: Vec<&str> = strings.iter().map(|s| &**s).collect();
        assert_eq!(strings, vec!["X", ""]);
    }

    #[test]
    fn nested_text_end_tags_do_not_repeat_comment_text() {
        let xml = r#"<comments><comment ref="A1"><text><t><t><t>X</t></t></t></text></comment></comments>"#;
        assert_eq!(
            parse_comments_xml(xml).unwrap(),
            vec![("A1".to_string(), "X".to_string())]
        );
    }

    #[test]
    fn nested_comment_end_tags_do_not_repeat_comment_text() {
        let xml = r#"<comments><comment ref="A1"><comment ref="A1"><comment ref="A1"><text><t>X</t></text></comment></comment></comment></comments>"#;
        assert_eq!(
            parse_comments_xml(xml).unwrap(),
            vec![("A1".to_string(), "X".to_string())]
        );
    }

    #[test]
    fn stray_cf_rule_end_tags_do_not_repeat_formula() {
        let xml = r#"<worksheet><conditionalFormatting sqref="A1"><cfRule><formula>X</formula></cfRule></conditionalFormatting><cfRule></cfRule><cfRule></cfRule></worksheet>"#;
        assert_eq!(
            parse_conditional_formats(xml).unwrap(),
            vec![("A1".to_string(), "X".to_string())]
        );
    }

    #[test]
    fn nested_data_validation_end_tags_do_not_repeat_formula() {
        let xml = r#"<worksheet><dataValidation sqref="A1"><dataValidation sqref="A1"><formula1>X</formula1></dataValidation></dataValidation></worksheet>"#;
        assert_eq!(
            parse_data_validations(xml).unwrap(),
            vec![("A1".to_string(), "X".to_string())]
        );
    }

    #[test]
    fn nested_cell_end_tags_do_not_repeat_cell_formula() {
        let xml = r#"<worksheet><row r="1"><c r="A1"><c r="A1"><f>X</f></c></c></row></worksheet>"#;
        assert_eq!(
            parse_cell_formulas(xml, false, &HashSet::new()).unwrap(),
            vec![("A1".to_string(), "X".to_string())]
        );
    }

    #[test]
    fn nested_cell_end_tags_do_not_repeat_cell_value() {
        for xml in [
            r#"<worksheet><row r="1"><c r="A1" t="inlineStr"><c r="A1" t="inlineStr"><is><t>X</t></is></c></c></row></worksheet>"#,
            r#"<worksheet><row r="1"><c r="A1" t="str"><v><v><v>X</v></v></v></c></row></worksheet>"#,
        ] {
            let cells = parse_sheet_cells(xml, &[], false, &HashSet::new(), false);
            assert_eq!(cells.len(), 1, "{xml}: {cells:?}");
        }
    }

    #[test]
    fn nested_value_end_tags_do_not_repeat_shared_string_cell() {
        let xml = r#"<worksheet><row r="1"><c r="A1" t="s"><v><v>0</v></v></c></row></worksheet>"#;
        let cells = parse_sheet_cells(xml, &["X".to_string()], false, &HashSet::new(), false);
        assert_eq!(cells.len(), 1, "{cells:?}");
    }

    #[test]
    fn inline_string_text_after_phonetic_run_is_kept() {
        let xml = r#"<worksheet><row r="1"><c r="A1" t="inlineStr"><is><rPh><t>ヨミ</t></rPh><r><t>本文</t></r></is></c></row></worksheet>"#;
        let cells = parse_sheet_cells(xml, &[], false, &HashSet::new(), false);
        assert_eq!(cells.len(), 1, "{cells:?}");
        assert_eq!(cells[0].2, "本文");
    }

    #[test]
    fn col_str_to_num_single_letter() {
        assert_eq!(col_str_to_num("A1"), 1);
        assert_eq!(col_str_to_num("B5"), 2);
        assert_eq!(col_str_to_num("Z99"), 26);
    }

    #[test]
    fn col_str_to_num_double_letter() {
        assert_eq!(col_str_to_num("AA1"), 27);
        assert_eq!(col_str_to_num("AZ1"), 52);
        assert_eq!(col_str_to_num("BA1"), 53);
    }

    #[test]
    fn col_str_to_num_empty() {
        // 数字のみの場合は 0 を返す（列文字なし）
        assert_eq!(col_str_to_num("123"), 0);
    }

    // ─── parse_shared_strings ───────────────────────────────

    #[test]
    fn parse_shared_strings_basic() {
        let xml = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <si><t>Hello</t></si>
          <si><t>World</t></si>
        </sst>"#;
        let ss = parse_shared_strings(xml, false).unwrap();
        assert_eq!(ss.len(), 2);
        assert_eq!(&*ss[0], "Hello");
        assert_eq!(&*ss[1], "World");
    }

    #[test]
    fn parse_shared_strings_multi_run() {
        // 複数 <r> を持つ <si> は連結される
        let xml = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <si>
            <r><t>Aaa</t></r>
            <r><t>Bbb</t></r>
          </si>
        </sst>"#;
        let ss = parse_shared_strings(xml, false).unwrap();
        assert_eq!(ss.len(), 1);
        assert_eq!(&*ss[0], "AaaBbb");
    }

    #[test]
    fn parse_shared_strings_skip_strike() {
        // skip_strikethrough=true で <strike/> run を除外
        let xml = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <si>
            <r><rPr><strike/></rPr><t>struck</t></r>
            <r><t>visible</t></r>
          </si>
        </sst>"#;
        let ss = parse_shared_strings(xml, true).unwrap();
        assert_eq!(ss.len(), 1);
        assert_eq!(&*ss[0], "visible");
    }

    #[test]
    fn parse_shared_strings_strike_val_false_keeps() {
        // <strike val="false"/> は明示的OFF → テキスト保持
        let xml = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <si>
            <r><rPr><strike val="false"/></rPr><t>kept</t></r>
          </si>
        </sst>"#;
        let ss = parse_shared_strings(xml, true).unwrap();
        assert_eq!(ss.len(), 1);
        assert_eq!(&*ss[0], "kept");
    }

    // ─── ふりがな（<rPh>）の除外 ────────────────────────────
    //
    // `<rPh>` は基底文字列と同じ `<t>` でふりがなを持つため、素朴に `<t>` を拾うと
    // 本文と連結されてしまう（「経費」＋「ケイヒ」→ "経費ケイヒ"）。
    // 除外する理由・判断根拠は `parse_shared_strings` / `ParseSheetCellsHandler`
    // のドキュメントコメントを参照。

    #[test]
    fn parse_shared_strings_skips_phonetic() {
        // 実 Excel の出力形式: 本文 <t> の後に <rPh sb eb><t>読み</t></rPh>、末尾に <phoneticPr/>
        let xml = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <si>
            <t>経費</t>
            <rPh sb="0" eb="2"><t>ケイヒ</t></rPh>
            <phoneticPr fontId="1"/>
          </si>
        </sst>"#;
        let ss = parse_shared_strings(xml, false).unwrap();
        assert_eq!(
            ss.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            vec!["経費".to_string()],
            "ふりがなが本文に連結されている"
        );
    }

    #[test]
    fn parse_shared_strings_skips_multiple_phonetic_runs() {
        // 書式付き（複数 run）＋ 語ごとに分かれた複数の <rPh>
        let xml = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <si>
            <r><t>経費</t></r>
            <r><rPr><b/></rPr><t>精算</t></r>
            <rPh sb="0" eb="2"><t>ケイヒ</t></rPh>
            <rPh sb="2" eb="4"><t>セイサン</t></rPh>
            <phoneticPr fontId="1"/>
          </si>
        </sst>"#;
        let ss = parse_shared_strings(xml, false).unwrap();
        assert_eq!(
            ss.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            vec!["経費精算".to_string()],
            "run は連結し、ふりがなだけを落とすこと"
        );
    }

    /// 空要素 `<rPh/>` で「ふりがな内」フラグが立ちっぱなしにならないこと。
    ///
    /// 空要素は開始と終了の両方が呼ばれる（`XmlParseHandler::on_empty`）。終了が呼ばれないと、
    /// フラグが残って本文が丸ごと落ちる。
    /// 実 Excel は `<rPh>` に必ず `<t>` を書くため、これは防御的なケース。
    #[test]
    fn parse_shared_strings_empty_phonetic_element_keeps_base_text() {
        let xml = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <si>
            <t>経費</t>
            <rPh sb="0" eb="2"/>
            <phoneticPr fontId="1"/>
          </si>
          <si><t>合計</t></si>
        </sst>"#;
        let ss = parse_shared_strings(xml, false).unwrap();
        assert_eq!(
            ss.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            vec!["経費".to_string(), "合計".to_string()],
            "空の <rPh/> の後でテキストが落ちている"
        );
    }

    // ─── parse_strike_xf_indices ────────────────────────────

    #[test]
    fn parse_strike_xf_indices_basic() {
        let xml = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <fonts>
            <font></font>
            <font><strike/></font>
          </fonts>
          <cellXfs>
            <xf fontId="0"/>
            <xf fontId="1"/>
          </cellXfs>
        </styleSheet>"#;
        let indices = parse_strike_xf_indices(xml).unwrap();
        assert!(
            !indices.contains(&0),
            "非 strike フォントの xf は含まれない"
        );
        assert!(indices.contains(&1), "strike フォントの xf が含まれる");
    }

    #[test]
    fn parse_strike_xf_indices_apply_font_false() {
        // applyFont="0" のとき fontId の strike は無視される
        let xml = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <fonts>
            <font><strike/></font>
          </fonts>
          <cellXfs>
            <xf fontId="0" applyFont="0"/>
          </cellXfs>
        </styleSheet>"#;
        let indices = parse_strike_xf_indices(xml).unwrap();
        assert!(indices.is_empty(), "applyFont=0 のとき strike は無効");
    }

    // ─── parse_defined_names ─────────────────────────────────

    #[test]
    fn parse_defined_names_with_local_sheet_id() {
        let xml = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <definedNames>
            <definedName name="TaxRate" localSheetId="0">Sheet1!$B$2</definedName>
          </definedNames>
        </workbook>"#;
        let result = parse_defined_names(xml).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, "Sheet1!$B$2");
        assert_eq!(result[0].1, "TaxRate");
        assert_eq!(result[0].2, Some(0));
    }

    #[test]
    fn parse_defined_names_without_local_sheet_id_is_workbook_scoped() {
        let xml = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <definedNames>
            <definedName name="GlobalConst">100</definedName>
          </definedNames>
        </workbook>"#;
        let result = parse_defined_names(xml).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].1, "GlobalConst");
        assert_eq!(result[0].2, None);
    }

    #[test]
    fn parse_defined_names_no_defined_names_returns_empty() {
        let xml = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
        </workbook>"#;
        let result = parse_defined_names(xml).unwrap();
        assert!(result.is_empty());
    }

    // ─── parse_data_validations ──────────────────────────────

    #[test]
    fn parse_data_validations_single_formula() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <dataValidations count="1">
            <dataValidation type="list" sqref="A1:A10">
              <formula1>"Yes,No,Maybe"</formula1>
            </dataValidation>
          </dataValidations>
        </worksheet>"#;
        let result = parse_data_validations(xml).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, "A1:A10");
        assert_eq!(result[0].1, r#""Yes,No,Maybe""#);
    }

    #[test]
    fn parse_data_validations_between_joins_formulas() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <dataValidations count="1">
            <dataValidation type="whole" operator="between" sqref="B1:B5">
              <formula1>10</formula1>
              <formula2>20</formula2>
            </dataValidation>
          </dataValidations>
        </worksheet>"#;
        let result = parse_data_validations(xml).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].1, "10, 20");
    }

    #[test]
    fn parse_data_validations_no_formula_skipped() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <dataValidations count="1">
            <dataValidation type="textLength" operator="lessThan" sqref="C1:C5"></dataValidation>
          </dataValidations>
        </worksheet>"#;
        let result = parse_data_validations(xml).unwrap();
        assert!(result.is_empty());
    }

    // ─── parse_table_name ────────────────────────────────────

    #[test]
    fn parse_table_name_basic() {
        let xml = r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                              id="1" name="売上テーブル" displayName="SalesTable" ref="A1:C10">
          <autoFilter ref="A1:C10"/>
          <tableColumns count="1"><tableColumn id="1" name="日付"/></tableColumns>
        </table>"#;
        assert_eq!(
            parse_table_name(xml).unwrap(),
            Some("売上テーブル".to_string())
        );
    }

    #[test]
    fn parse_table_name_missing_returns_none() {
        let xml = r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" id="1" ref="A1:C10"/>"#;
        assert_eq!(parse_table_name(xml).unwrap(), None);
    }

    // ─── parse_slicer_names ──────────────────────────────────

    #[test]
    fn parse_slicer_names_multiple() {
        let xml = r#"<slicers xmlns="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main">
          <slicer name="地域スライサー"/>
          <slicer name="年度スライサー"/>
        </slicers>"#;
        let names = parse_slicer_names(xml).unwrap();
        assert_eq!(
            names,
            vec!["地域スライサー".to_string(), "年度スライサー".to_string()]
        );
    }

    #[test]
    fn parse_slicer_names_none_returns_empty() {
        let xml =
            r#"<slicers xmlns="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"/>"#;
        assert!(parse_slicer_names(xml).unwrap().is_empty());
    }

    // ─── parse_cell_formulas ────────────────────────────────

    #[test]
    fn parse_cell_formulas_basic() {
        // <f> タグを持つセルは抽出される
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
      <sheetData>
        <row r="1">
          <c r="A1" t="str"><f>VLOOKUP("キーワード",Sheet2!A:B,2,0)</f><v>結果</v></c>
          <c r="B1"><v>42</v></c>
        </row>
      </sheetData>
    </worksheet>"#;
        let result = parse_cell_formulas(xml, false, &std::collections::HashSet::new()).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, "A1");
        assert_eq!(result[0].1, r#"VLOOKUP("キーワード",Sheet2!A:B,2,0)"#);
    }

    #[test]
    fn parse_cell_formulas_skips_hidden_row() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
      <sheetData>
        <row r="1" hidden="1">
          <c r="A1"><f>SUM(B1:B10)</f><v>0</v></c>
        </row>
        <row r="2">
          <c r="A2"><f>COUNT(B1:B10)</f><v>0</v></c>
        </row>
      </sheetData>
    </worksheet>"#;
        let result = parse_cell_formulas(xml, true, &std::collections::HashSet::new()).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, "A2");
    }

    /// `<f t="shared" si="N"/>`（共有数式参照）の空要素がテキストを飲み込まないこと。
    ///
    /// この空要素で立てた `in_f` が残ると、後続の `<v>` テキストが formula_buf に
    /// 流入し、以降のセルにも漏れ続ける。空要素は開始と終了の両方が呼ばれるので残らない。
    #[test]
    fn parse_cell_formulas_shared_formula_ref_does_not_leak_value() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
      <sheetData>
        <row r="1">
          <c r="A1"><f>SUM(B1:B2)</f><v>1</v></c>
          <c r="B1"><f t="shared" si="0"/><v>2</v></c>
        </row>
      </sheetData>
    </worksheet>"#;
        let result = parse_cell_formulas(xml, false, &std::collections::HashSet::new()).unwrap();
        assert_eq!(result.len(), 1, "共有数式参照が値を拾っている: {result:?}");
        assert_eq!(result[0], ("A1".to_string(), "SUM(B1:B2)".to_string()));
    }

    /// 非表示「列」のスキップ。行・取り消し線と違いテストがなかった経路。
    ///
    /// `<col/>` は自己終了タグなので `on_empty`（既定実装は開始と終了を呼ぶ）を通る。
    /// `<row>` とはイベントが異なるため、別途固定しておく。
    #[test]
    fn parse_cell_formulas_skips_hidden_col() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
      <cols>
        <col min="1" max="1" hidden="1"/>
      </cols>
      <sheetData>
        <row r="1">
          <c r="A1"><f>HIDDEN_COL()</f><v>0</v></c>
          <c r="B1"><f>VISIBLE()</f><v>0</v></c>
        </row>
      </sheetData>
    </worksheet>"#;
        let result = parse_cell_formulas(xml, true, &std::collections::HashSet::new()).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, "B1");
    }

    #[test]
    fn parse_cell_formulas_skips_strike_style() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
      <sheetData>
        <row r="1">
          <c r="A1" s="1"><f>OBSOLETE()</f><v>0</v></c>
          <c r="B1" s="0"><f>VALID()</f><v>0</v></c>
        </row>
      </sheetData>
    </worksheet>"#;
        let mut strike_set = std::collections::HashSet::new();
        strike_set.insert(1u32);
        let result = parse_cell_formulas(xml, false, &strike_set).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, "B1");
    }

    /// 除外したセルの数式が、数式を持たない次のセルのものとして出ないこと
    #[test]
    fn parse_cell_formulas_does_not_carry_skipped_formula_to_next_cell() {
        let xml = r#"<worksheet><sheetData><row r="1"><c r="A1" s="1"><f>OBSOLETE()</f></c><c r="B1"><v>1</v></c></row></sheetData></worksheet>"#;
        let strike = std::collections::HashSet::from([1u32]);
        assert_eq!(parse_cell_formulas(xml, false, &strike).unwrap(), []);
    }

    // ─── parse_conditional_formats ──────────────────────────

    #[test]
    fn parse_conditional_formats_single_rule() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
      <conditionalFormatting sqref="A1:A10">
        <cfRule type="expression" priority="1">
          <formula>A1&gt;100</formula>
        </cfRule>
      </conditionalFormatting>
    </worksheet>"#;
        let result = parse_conditional_formats(xml).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, "A1:A10");
        assert_eq!(result[0].1, "A1>100");
    }

    #[test]
    fn parse_conditional_formats_multiple_rules() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
      <conditionalFormatting sqref="B1:B5">
        <cfRule type="expression"><formula>B1&lt;0</formula></cfRule>
        <cfRule type="expression"><formula>B1&gt;1000</formula></cfRule>
      </conditionalFormatting>
    </worksheet>"#;
        let result = parse_conditional_formats(xml).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].0, "B1:B5");
        assert_eq!(result[0].1, "B1<0");
        assert_eq!(result[1].1, "B1>1000");
    }

    #[test]
    fn parse_conditional_formats_between_joins_formulas() {
        // between ルールは <formula> が2つある → ", " で連結
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
      <conditionalFormatting sqref="C1:C10">
        <cfRule type="cellIs" operator="between">
          <formula>10</formula>
          <formula>20</formula>
        </cfRule>
      </conditionalFormatting>
    </worksheet>"#;
        let result = parse_conditional_formats(xml).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].1, "10, 20");
    }

    #[test]
    fn parse_conditional_formats_no_formula_cf_rule_skipped() {
        // <formula> を持たない cfRule（colorScale 等）は結果に含まれない
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
      <conditionalFormatting sqref="D1:D5">
        <cfRule type="colorScale"></cfRule>
      </conditionalFormatting>
    </worksheet>"#;
        let result = parse_conditional_formats(xml).unwrap();
        assert!(result.is_empty());
    }

    // ─── parse_sheet_cells ──────────────────────────────────────

    /// 非表示行のスキップを `</v>` 経路（`t="s"` の共有文字列セル）で固定する。
    ///
    /// 既存のスキップテストはすべて `t="inlineStr"` セルで、`</t>` 側の分岐しか
    /// 踏んでいなかった。`should_skip_cell()` の呼び出し3箇所のうち
    /// `on_end "v"` を通る経路がこれで塞がる。
    #[test]
    fn shared_string_cell_in_hidden_row_skipped() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
      <sheetData>
        <row r="1" hidden="1">
          <c r="A1" t="s"><v>0</v></c>
        </row>
        <row r="2">
          <c r="A2" t="s"><v>1</v></c>
        </row>
      </sheetData>
    </worksheet>"#;
        let shared = vec![
            "hidden_sst_text".to_string(),
            "visible_sst_text".to_string(),
        ];
        let result =
            parse_sheet_cells(xml, &shared, true, &std::collections::HashSet::new(), false);
        assert_eq!(result.len(), 1, "非表示行のセルが残っている: {result:?}");
        assert_eq!(result[0].0, "A2");
        assert_eq!(result[0].2, "visible_sst_text");
    }

    /// `<v/>` の後で、後続セルの数式テキストが値として混入しないこと。
    ///
    /// 空要素 `<v/>` は開始と終了の両方が呼ばれるので `in_v` は残らない。
    /// 加えて、`v` / `t` / `c` の各開始でバッファを無条件にクリアする。
    #[test]
    fn empty_v_element_does_not_leak_following_formula_text() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1"><v/></c>
            </row>
            <row r="2">
              <c r="A2"><f>SUM(A1:A1)</f><v>3</v></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        assert_eq!(
            results,
            vec![("A2".to_string(), String::new(), "3".to_string())],
            "空の <v/> の後で数式テキストが値に混入している"
        );
    }

    /// `t="n"` を明示した数値セルは `t` 省略時と同じく格納値で照合する。
    ///
    /// ECMA-376 の `ST_CellType` は既定値が `n` で、両者は同じ意味。Excel は `t` を省略して
    /// 書き出すが、`t="n"` を明示する生成ツールもあるため、生成元で検索結果が変わってはならない。
    #[test]
    fn explicit_numeric_type_is_searched_like_omitted_type() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1"><v>1001</v></c>
              <c r="B1" t="n"><v>1001</v></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        let refs: Vec<(&str, &str)> = results
            .iter()
            .map(|r| (r.0.as_str(), r.2.as_str()))
            .collect();
        assert_eq!(refs, vec![("A1", "1001"), ("B1", "1001")]);
    }

    /// 同一セル内の空 `<t/>` が、後続 run のテキストに前の run を継ぎ足さないこと。
    ///
    /// [`empty_v_element_does_not_leak_following_formula_text`] と同じ不変条件を
    /// `<t>` 分岐で固定する。ただし `<t/>` を**別セル**に置くと間の `<c>` が
    /// `value_buf` をクリアしてしまい `<t>` 側の clear を壊しても検知できないため、
    /// 書式付き inlineStr（`<is>` 直下に複数の `<r>`）で同一セル内に閉じ込める。
    ///
    /// run 連結の導入で期待値は `["前半後半"]` になった（旧: `["前半", "後半"]`）。
    /// 連結後も漏洩時は `"前半前半後半"` になるため、変異検知力は保たれる。
    /// クリア地点は `WmlRunState::on_start` の `"t"` 腕に移っている。
    #[test]
    fn empty_t_element_does_not_leak_into_next_run() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="inlineStr"><is><r><t>前半</t></r><r><rPr><b/></rPr><t/></r><r><t>後半</t></r></is></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        let texts: Vec<&str> = results.iter().map(|r| r.2.as_str()).collect();
        assert_eq!(
            texts,
            vec!["前半後半"],
            "空の <t/> をまたいで前の run のテキストが残っている"
        );
    }

    /// 共有文字列テーブル（SST）経由の参照が正しく解決される
    #[test]
    fn shared_string_resolved() {
        // sharedStrings 相当のデータを直接スライスとして渡す
        let shared = vec![
            "SSTエントリ0".to_string(),
            "検索対象テキスト".to_string(),
            "SSTエントリ2".to_string(),
        ];
        // t="s" でインデックス 1 を参照するセル
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="s"><v>1</v></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(
            xml,
            &shared,
            false,
            &std::collections::HashSet::new(),
            false,
        );
        assert_eq!(results.len(), 1, "共有文字列参照セルが1件抽出される");
        assert_eq!(results[0].0, "A1");
        assert_eq!(results[0].1, "s");
        assert_eq!(
            results[0].2, "検索対象テキスト",
            "インデックス1の SST エントリが解決される"
        );
    }

    /// 範囲外の SST インデックスは空文字扱いで結果に含まれない
    #[test]
    fn shared_string_out_of_range_skipped() {
        let shared = vec!["only_one".to_string()];
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="s"><v>99</v></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(
            xml,
            &shared,
            false,
            &std::collections::HashSet::new(),
            false,
        );
        assert!(
            results.is_empty(),
            "範囲外 SST インデックスはスキップされる"
        );
    }

    /// 数式セル（t="str"）の計算済み結果値が検索対象になる
    #[test]
    fn formula_cell_value_extracted() {
        // t="str" は数式の評価済み文字列値を <v> に持つ
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="B2" t="str"><f>CONCATENATE("Hello","World")</f><v>HelloWorld</v></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        assert_eq!(results.len(), 1, "数式セルの評価済み値が1件抽出される");
        assert_eq!(results[0].0, "B2");
        assert_eq!(results[0].1, "str");
        assert_eq!(results[0].2, "HelloWorld", "計算済み結果値が取得される");
    }

    /// インライン文字列セル（t="inlineStr"）が正しく処理される
    #[test]
    fn inline_string_cell_matched() {
        // inlineStr は <is><t>テキスト</t></is> 構造を持つ
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="C3" t="inlineStr"><is><t>インラインテキスト</t></is></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        assert_eq!(results.len(), 1, "インライン文字列セルが1件抽出される");
        assert_eq!(results[0].0, "C3");
        assert_eq!(results[0].1, "inlineStr");
        assert_eq!(
            results[0].2, "インラインテキスト",
            "インライン文字列テキストが取得される"
        );
    }

    /// 書式付き inlineStr の複数 run は1セル1エントリに連結される。
    ///
    /// sharedStrings 側は `</si>` で run を連結する（`parse_shared_strings_multi_run`）のに対し、
    /// inlineStr 側が run ごとに分割されていると、同じ見た目のセルでも格納方式次第で
    /// run をまたぐ語が検索にヒットしなくなる。この非対称を解消する。
    #[test]
    fn inline_string_multi_run_joined() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="inlineStr"><is><r><t>経</t></r><r><rPr><b/></rPr><t>費</t></r></is></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        assert_eq!(
            results,
            vec![(
                "A1".to_string(),
                "inlineStr".to_string(),
                "経費".to_string()
            )],
            "複数 run が連結されていない"
        );
    }

    /// inlineStr セル内の `<rPr><strike/>` を持つ run が skip_strikethrough で除外される。
    ///
    /// 従来 inlineStr に効くのはセル単位のスタイル（`strike_xf_indices`）だけで、
    /// run 単位の取り消し線は sharedStrings 側にしかなかった（`parse_shared_strings_skip_strike`）。
    /// 連結を `WmlRunState` に委ねたことでこの非対称も解消する。
    #[test]
    fn inline_string_run_level_strike_excluded() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="inlineStr"><is><r><rPr><strike/></rPr><t>取消</t></r><r><t>残存</t></r></is></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), true);
        assert_eq!(
            results,
            vec![(
                "A1".to_string(),
                "inlineStr".to_string(),
                "残存".to_string()
            )],
            "取り消し線 run が除外されていない"
        );
    }

    /// `skip_strikethrough=false` のときは取り消し線 run も残る（除外の取りすぎ防止）。
    #[test]
    fn inline_string_run_level_strike_kept_when_disabled() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="inlineStr"><is><r><rPr><strike/></rPr><t>取消</t></r><r><t>残存</t></r></is></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        assert_eq!(
            results,
            vec![(
                "A1".to_string(),
                "inlineStr".to_string(),
                "取消残存".to_string()
            )],
            "skip_strikethrough=false なのに run が除外されている"
        );
    }

    // ─── inlineStr のふりがな（<rPh>）除外 ──────────────────
    //
    // `<is>` は `<si>` と同じ CT_Rst 型なので `<rPh>` / `<phoneticPr>` を同じ形で持つ。
    // sharedStrings 側（`parse_shared_strings_skips_phonetic` 他）と同じ挙動に揃える。

    #[test]
    fn inline_string_phonetic_skipped() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="inlineStr"><is><t>経費</t><rPh sb="0" eb="2"><t>ケイヒ</t></rPh><phoneticPr fontId="1"/></is></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        assert_eq!(
            results,
            vec![(
                "A1".to_string(),
                "inlineStr".to_string(),
                "経費".to_string()
            )],
            "ふりがなが本文に連結されている"
        );
    }

    #[test]
    fn inline_string_multiple_phonetic_runs_skipped() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="inlineStr"><is><r><t>経費</t></r><r><rPr><b/></rPr><t>精算</t></r><rPh sb="0" eb="2"><t>ケイヒ</t></rPh><rPh sb="2" eb="4"><t>セイサン</t></rPh><phoneticPr fontId="1"/></is></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        assert_eq!(
            results,
            vec![(
                "A1".to_string(),
                "inlineStr".to_string(),
                "経費精算".to_string()
            )],
            "run は連結し、ふりがなだけを落とすこと"
        );
    }

    /// 空要素 `<rPh/>` で「ふりがな内」フラグが立ちっぱなしにならないこと
    /// （`parse_shared_strings_empty_phonetic_element_keeps_base_text` の inlineStr 版）。
    #[test]
    fn inline_string_empty_phonetic_element_keeps_base_text() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="inlineStr"><is><t>経費</t><rPh sb="0" eb="2"/><phoneticPr fontId="1"/></is></c>
              <c r="B1" t="inlineStr"><is><t>合計</t></is></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        let texts: Vec<&str> = results.iter().map(|r| r.2.as_str()).collect();
        assert_eq!(
            texts,
            vec!["経費", "合計"],
            "空の <rPh/> の後でテキストが落ちている"
        );
    }

    /// `<is>` を省いた `<c t="inlineStr"><t>…</t></c>` でも取りこぼさない。
    ///
    /// run コンテナの判定に `<is>` ではなく `in_c` を使う設計の根拠。
    /// 既存フィクスチャはすべて `<is>` 付きなのでこの形状は他のテストで覆われない。
    #[test]
    fn inline_string_without_is_wrapper_extracted() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="inlineStr"><t>ラッパーなし</t></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        assert_eq!(
            results,
            vec![(
                "A1".to_string(),
                "inlineStr".to_string(),
                "ラッパーなし".to_string()
            )],
            "<is> なしの inlineStr が取りこぼされている"
        );
    }

    /// セル単位バッファ `is_buf` が前のセルのテキストを持ち越さないこと。
    /// 空要素 `<c/>`（開始と終了の両方が呼ばれる）を間に挟んでも持ち越さないこと。
    ///
    /// `<c>` での `is_buf.clear()` が抜けると A2 が `"一件目二件目"` になる。
    /// [`empty_v_element_does_not_leak_following_formula_text`] の inlineStr 版。
    #[test]
    fn inline_string_buffer_does_not_carry_over_between_cells() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="inlineStr"><is><t>一件目</t></is></c>
              <c r="B1" s="1"/>
            </row>
            <row r="2"><c r="A2" t="inlineStr"><is><t>二件目</t></is></c></row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        let texts: Vec<&str> = results.iter().map(|r| r.2.as_str()).collect();
        assert_eq!(
            texts,
            vec!["一件目", "二件目"],
            "セルをまたいで inlineStr バッファが持ち越されている"
        );
    }

    /// 非表示行の inlineStr セルは exclude_hidden=true でスキップされる
    #[test]
    fn inline_string_hidden_row_skipped() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1" hidden="1">
              <c r="A1" t="inlineStr"><is><t>非表示テキスト</t></is></c>
            </row>
            <row r="2">
              <c r="A2" t="inlineStr"><is><t>表示テキスト</t></is></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], true, &std::collections::HashSet::new(), false);
        assert_eq!(results.len(), 1, "非表示行の inlineStr はスキップされる");
        assert_eq!(results[0].2, "表示テキスト");
    }

    /// シート名の中の改行とタブは空白 1 つにする（結果の「場所」が複数行にならない）。
    /// 文字参照で書かれた改行は、XML の規則どおり改行のまま残る。
    #[test]
    fn sheet_name_whitespace_is_normalized() {
        let xml = "<workbook><sheets><sheet name=\"A\tB\nC\r\nD\rE&#10;F\" id=\"rId1\"/></sheets></workbook>";
        let sheets = parse_workbook_sheets(xml).unwrap();
        assert_eq!(sheets[0].0, "A B C D E\nF");
    }

    // ─── parse_workbook_sheets（非表示シート state 確認）──────

    /// parse_workbook_sheets が非表示シートの state="hidden" を返す
    /// 呼び出し元はこの state を見てスキップするため、パーサーが正しく state を抽出することを確認する
    #[test]
    fn hidden_sheet_state_returned() {
        let xml = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                              xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
          <sheets>
            <sheet name="Sheet1" sheetId="1" r:id="rId1"/>
            <sheet name="HiddenSheet" sheetId="2" r:id="rId2" state="hidden"/>
            <sheet name="VeryHidden" sheetId="3" r:id="rId3" state="veryHidden"/>
          </sheets>
        </workbook>"#;
        let sheets = parse_workbook_sheets(xml).unwrap();
        assert_eq!(sheets.len(), 3);

        // 通常シート
        assert_eq!(sheets[0].0, "Sheet1");
        assert_eq!(sheets[0].2, "", "通常シートの state は空文字");

        // 非表示シート（state="hidden"）
        assert_eq!(sheets[1].0, "HiddenSheet");
        assert_eq!(
            sheets[1].2, "hidden",
            "非表示シートの state が hidden として返される"
        );

        // 完全非表示シート（state="veryHidden"）
        assert_eq!(sheets[2].0, "VeryHidden");
        assert_eq!(
            sheets[2].2, "veryHidden",
            "veryHidden シートの state が正しく返される"
        );
    }

    // ─── parse_comments_xml ──────────────────────────────────

    #[test]
    fn parse_comments_xml_ignores_authors() {
        // <authors> は意図的に無視される。本文と cell_ref のみが取得できること
        let xml = r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <authors><author>Test Author</author></authors>
          <commentList>
            <comment ref="B2" authorId="0">
              <text><r><t>note text</t></r></text>
            </comment>
          </commentList>
        </comments>"#;
        let results = parse_comments_xml(xml).unwrap();
        assert_eq!(results, vec![("B2".to_string(), "note text".to_string())]);
    }

    /// 実体参照はセル値でも欠落しないこと。
    /// `XmlParseHandler::on_general_ref` の既定（`on_text` 委譲）が効いていることを固定する。
    /// 既定を no-op に戻すと "R&D" が "RD" になって落ちる。
    #[test]
    fn sheet_cell_inline_string_keeps_entity_ref() {
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
          <sheetData>
            <row r="1">
              <c r="A1" t="inlineStr"><is><t>R&amp;D Division</t></is></c>
            </row>
          </sheetData>
        </worksheet>"#;
        let results = parse_sheet_cells(xml, &[], false, &std::collections::HashSet::new(), false);
        assert_eq!(
            results,
            vec![(
                "A1".to_string(),
                "inlineStr".to_string(),
                "R&D Division".to_string()
            )]
        );
    }

    // ─── is_date_format_code ────────────────────────────────

    #[test]
    fn date_and_time_format_codes_are_dates() {
        for code in [
            "yyyy/m/d",
            "yyyy\\-mm\\-dd",
            "[$-411]ge.m.d",
            "[$-411]ggge\"年\"m\"月\"d\"日\"",
            "[$-F800]dddd\\,\\ mmmm\\ dd\\,\\ yyyy",
            "h:mm",
            "h:mm AM/PM",
            "m\"月\"d\"日\"",
        ] {
            assert!(is_date_format_code(code), "{code}");
        }
    }

    #[test]
    fn number_text_and_elapsed_time_format_codes_are_not_dates() {
        for code in [
            "General",
            "0.0%",
            "#,##0",
            "0.00E+00",
            "@",
            // 引用符・エスケープ・`_`/`*` の次の文字・`[…]` の中は書式記号ではない
            "_-* #,##0.00\\ \"Ft\"_-;\\-* #,##0.00\\ \"Ft\"_-;_-* \"-\"??\\ \"Ft\"_-;_-@_-",
            "0\" days\"",
            "\\d0",
            "0*s",
            "0_h",
            "[Red]0;[Blue]-0",
            "[$¥-411]#,##0",
            // 経過時間は日付ではない
            "[h]:mm:ss",
            "[mm]:ss",
            // 最初の区画だけを見る
            "0;yyyy",
        ] {
            assert!(!is_date_format_code(code), "{code}");
        }
    }

    #[test]
    fn number_cell_without_a_style_uses_xf_0_for_the_date_check() {
        // `s` 省略時の既定値は 0。xf 0 が日付書式なら日付として扱う。文字列セルは対象外
        let xml = r#"<worksheet><sheetData><row r="1">
            <c r="A1"><v>46113</v></c>
            <c r="B1" s="1"><v>46113</v></c>
            <c r="C1" t="str"><v>46113</v></c>
        </row></sheetData></worksheet>"#;
        let dates: Vec<(String, bool)> = parse_sheet_cells_with_dates(
            xml,
            &[],
            false,
            &HashSet::new(),
            false,
            &HashSet::from([0]),
        )
        .unwrap()
        .into_iter()
        .map(|c| (c.cell_ref, c.is_date))
        .collect();
        assert_eq!(
            dates,
            vec![
                ("A1".to_string(), true),
                ("B1".to_string(), false),
                ("C1".to_string(), false),
            ]
        );
    }

    #[test]
    fn date_xf_indices_ignore_number_formats_of_conditional_formatting() {
        // dxfs（条件付き書式の差分書式）の numFmt は cellXfs の番号の意味を変えない。
        // 空要素の <cellXfs/> の後ろの xf も数えない
        let xml = r#"<styleSheet>
  <numFmts count="1"><numFmt numFmtId="176" formatCode="0.0"/></numFmts>
  <cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="176"/></cellXfs>
  <dxfs count="1"><dxf><numFmt numFmtId="176" formatCode="yyyy/m/d"/></dxf></dxfs>
</styleSheet>"#;
        assert_eq!(parse_date_xf_indices(xml).unwrap(), HashSet::new());

        let empty =
            r#"<styleSheet><cellXfs/><cellStyles><xf numFmtId="14"/></cellStyles></styleSheet>"#;
        assert_eq!(parse_date_xf_indices(empty).unwrap(), HashSet::new());
    }

    // ─── parse_date1904 ─────────────────────────────────────

    #[test]
    fn date1904_is_read_from_workbook_pr() {
        let wb = |pr: &str| {
            format!(
                r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{pr}<sheets/></workbook>"#
            )
        };
        assert!(parse_date1904(&wb(r#"<workbookPr date1904="1"/>"#)).unwrap());
        assert!(parse_date1904(&wb(r#"<workbookPr date1904="true"/>"#)).unwrap());
        assert!(!parse_date1904(&wb(r#"<workbookPr date1904="0"/>"#)).unwrap());
        assert!(!parse_date1904(&wb(r#"<workbookPr defaultThemeVersion="164011"/>"#)).unwrap());
        assert!(!parse_date1904(&wb("")).unwrap());
    }

    /// 見つからないまま入力が打ち切られたら `Err`（部分結果は `false`）。
    /// 見つかった後は、残りが切れていても `Ok`（早期に返すので読まない）。
    #[test]
    fn date1904_reports_truncation_only_when_not_found() {
        let cut = parse_date1904(r#"<workbook><sheets>"#).unwrap_err();
        assert!(!cut.partial);
        assert_eq!(cut.cause, XmlTruncated::UnexpectedEof { open: 2 });

        let bad = parse_date1904(r#"<workbook><sheets>&</sheets></workbook>"#).unwrap_err();
        assert!(!bad.partial);
        assert!(
            matches!(bad.cause, XmlTruncated::Malformed { .. }),
            "{:?}",
            bad.cause
        );

        assert!(parse_date1904(r#"<workbook><workbookPr date1904="1"/><sheets>"#).unwrap());
        assert!(!parse_date1904(r#"<workbook><workbookPr/><sheets>"#).unwrap());
        assert!(!parse_date1904("<workbook><sheets/></workbook>").unwrap());
    }

    // ─── parse_date_xf_indices ──────────────────────────────

    #[test]
    fn date_xf_indices_follow_implied_and_explicit_number_formats() {
        let xml = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <numFmts count="3">
    <numFmt numFmtId="176" formatCode="yyyy/m/d"/>
    <numFmt numFmtId="177" formatCode="0.0"/>
    <numFmt numFmtId="34" formatCode="_-* #,##0.00\ &quot;Ft&quot;_-"/>
  </numFmts>
  <cellStyleXfs count="1"><xf numFmtId="14"/></cellStyleXfs>
  <cellXfs count="8">
    <xf numFmtId="0"/>
    <xf numFmtId="14"/>
    <xf numFmtId="31"/>
    <xf numFmtId="34"/>
    <xf numFmtId="176"><alignment/></xf>
    <xf numFmtId="177"/>
    <xf numFmtId="46"/>
    <xf numFmtId="56"/>
  </cellXfs>
</styleSheet>"#;
        // 0: General / 3: 34 は明示の通貨書式が暗黙の日付より優先 / 5: 数値 / 6: 経過時間
        // cellStyleXfs の xf は cellXfs の番号に数えない
        assert_eq!(
            parse_date_xf_indices(xml).unwrap(),
            HashSet::from([1, 2, 4, 7]),
        );
    }

    // ─── split_hf_sections ──────────────────────────────────

    #[test]
    fn split_hf_sections_splits_left_center_right() {
        assert_eq!(
            split_hf_sections("&L左の文&C中央の文&R右の文"),
            vec![
                (HfSection::Left, "左の文".to_string()),
                (HfSection::Center, "中央の文".to_string()),
                (HfSection::Right, "右の文".to_string()),
            ]
        );
    }

    #[test]
    fn split_hf_sections_strips_formatting_codes_inside_a_word() {
        // 語の途中に書式コードが挟まっても、表示どおりの文字列になる
        assert_eq!(
            split_hf_sections(
                "&C機&B密&B文&\"ＭＳ ゴシック,太字\"書&12の&Kff0000取&K01+000扱&I&U&E&S&X&Y&O&H注意"
            ),
            vec![(HfSection::Center, "機密文書の取扱注意".to_string())]
        );
    }

    #[test]
    fn split_hf_sections_shows_fields_in_excel_notation() {
        assert_eq!(
            split_hf_sections("&L&F（&A）&C&P&+1 / &N&R&D &T &Z&G"),
            vec![
                (HfSection::Left, "&[ファイル名]（&[シート名]）".to_string()),
                (
                    HfSection::Center,
                    "&[ページ番号]+1 / &[総ページ数]".to_string()
                ),
                (HfSection::Right, "&[日付] &[時刻] &[パス]&[図]".to_string()),
            ]
        );
    }

    #[test]
    fn split_hf_sections_unescapes_double_ampersand() {
        // `&&R` は区画マーカーではなく文字の `&` と `R`
        assert_eq!(
            split_hf_sections("&LR&&D部門"),
            vec![(HfSection::Left, "R&D部門".to_string())]
        );
    }

    #[test]
    fn split_hf_sections_treats_text_without_a_marker_as_center() {
        assert_eq!(
            split_hf_sections("本文&Bだけ"),
            vec![(HfSection::Center, "本文だけ".to_string())]
        );
    }

    #[test]
    fn split_hf_sections_keeps_unknown_codes_and_a_trailing_ampersand() {
        // 一覧に無いコードと末尾の単独の `&` は文字として残す
        assert_eq!(
            split_hf_sections("&CA&QB&"),
            vec![(HfSection::Center, "A&QB&".to_string())]
        );
    }

    #[test]
    fn split_hf_sections_stops_reading_a_color_at_its_length() {
        // RGB は 6 桁、テーマ色は符号の後 3 桁まで。続く本文は残る
        assert_eq!(
            split_hf_sections("&L&KFF0000ABC&R&K01+0002x"),
            vec![
                (HfSection::Left, "ABC".to_string()),
                (HfSection::Right, "2x".to_string()),
            ]
        );
    }

    #[test]
    fn split_hf_sections_drops_the_rest_after_an_unclosed_font_name() {
        // 閉じない `&"` は残りをフォント名として読み飛ばす（壊れたファイル。DP-XLSX-5）
        assert_eq!(
            split_hf_sections("&L前&\"ＭＳ ゴシック後"),
            vec![(HfSection::Left, "前".to_string())]
        );
    }

    #[test]
    fn split_hf_sections_concatenates_repeated_markers_in_order() {
        assert_eq!(
            split_hf_sections("&L前半&C中央&L後半"),
            vec![
                (HfSection::Left, "前半後半".to_string()),
                (HfSection::Center, "中央".to_string()),
            ]
        );
    }
}

/// 手書きの XML ループから `run_xml_loop` への移行（振る舞い保存）の特性テスト。
/// 移行前の実装で緑にしてから、移行後も同じ出力であることを確かめる。
#[cfg(test)]
mod xml_loop_migration_characterization {
    use super::*;

    fn set(v: &[u32]) -> HashSet<u32> {
        v.iter().copied().collect()
    }

    #[test]
    fn date_xf_indices_counts_only_cellxfs_and_prefers_explicit_numfmt() {
        let xml = "<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\n\
              <numFmts count=\"3\">\n\
                <numFmt numFmtId=\"164\" formatCode=\"yyyy\\-mm\\-dd\"/>\n\
                <numFmt numFmtId=\"165\" formatCode=\"0.00\"/>\n\
                <numFmt numFmtId=\"14\" formatCode=\"0.00\"/>\n\
              </numFmts>\n\
              <cellStyleXfs count=\"1\"><xf numFmtId=\"15\"/></cellStyleXfs>\n\
              <cellXfs count=\"8\">\n\
                <xf numFmtId=\"0\"/>\n\
                <xf numFmtId=\"14\"/>\n\
                <xf numFmtId=\"164\"><alignment horizontal=\"left\"/></xf>\n\
                <xf numFmtId=\"165\"/>\n\
                <xf numFmtId=\"22\"/>\n\
                <xf numFmtId=\"46\"/>\n\
                <xf/>\n\
                <xf numFmtId=\"15\"/>\n\
              </cellXfs>\n\
              <dxfs count=\"1\"><dxf><numFmt numFmtId=\"166\" formatCode=\"yyyy\"/></dxf></dxfs>\n\
            </styleSheet>";
        // 0:0 no / 1:14 は明示の "0.00" が優先 no / 2:164 yes / 3:165 no / 4:22 yes
        // 5:46 経過時間 no / 6:numFmtId 無し(0) no / 7:15 yes
        assert_eq!(parse_date_xf_indices(xml).unwrap(), set(&[2, 4, 7]));
    }

    #[test]
    fn workbook_sheets_collects_start_and_empty_with_attrs() {
        let xml = "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\n\
              <sheets>\n\
                <sheet name=\"A\" sheetId=\"1\" r:id=\"rId1\"/>\n\
                <sheet name=\"B &amp; C\" sheetId=\"2\" state=\"hidden\" r:id=\"rId2\"></sheet>\n\
                <sheet sheetId=\"3\" r:id=\"rId3\"/>\n\
                <sheet name=\"D\"/>\n\
              </sheets>\n\
            </workbook>";
        let t = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(
            parse_workbook_sheets(xml).unwrap(),
            vec![
                t("A", "rId1", ""),
                t("B & C", "rId2", "hidden"),
                t("D", "", ""),
            ]
        );
    }

    #[test]
    fn strike_xf_indices_maps_strike_fonts_through_cellxfs() {
        let xml = "<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\n\
              <fonts count=\"4\">\n\
                <font><sz val=\"11\"/></font>\n\
                <font><strike/></font>\n\
                <font><strike val=\"0\"/></font>\n\
                <font><b/><strike val=\"true\"/></font>\n\
              </fonts>\n\
              <cellStyleXfs count=\"1\"><xf fontId=\"1\"/></cellStyleXfs>\n\
              <cellXfs count=\"7\">\n\
                <xf fontId=\"0\"/>\n\
                <xf fontId=\"1\"/>\n\
                <xf fontId=\"1\" applyFont=\"0\"/>\n\
                <xf fontId=\"3\" applyFont=\"1\"/>\n\
                <xf fontId=\"2\"/>\n\
                <xf/>\n\
                <xf fontId=\"1\"><alignment horizontal=\"left\"/></xf>\n\
              </cellXfs>\n\
              <dxfs count=\"1\"><dxf><font><strike/></font></dxf></dxfs>\n\
            </styleSheet>";
        // 1:font1(strike) yes / 2:applyFont=0 no / 3:font3(strike val=true) yes
        // 4:font2(strike val=0) no / 5:fontId 無し(0) no / 6:font1 yes
        assert_eq!(parse_strike_xf_indices(xml).unwrap(), set(&[1, 3, 6]));
    }

    // 以下の 5 件は cargo-mutants の missed を殺す。順序を崩した入力や、整形式だがスキーマ上は
    // 無効な入力でしか差が出ないので、スキーマ順どおりの入力だけでは捕まらない。
    // 最後の 1 件（`"font" if self.in_fonts` の開始側の守りを `true` にする変異）は、当初
    // 「スキーマ上有効な入力では差が出ない」ことから等価として残そうとしたが、レビューで
    // 殺せる入力が示された。「スキーマ上有効な入力では等価」までは言えるが、それ以上は言えない。

    #[test]
    fn date_xf_indices_ignores_xf_after_cellxfs_closes() {
        let xml = "<styleSheet>\
              <cellXfs><xf numFmtId=\"0\"/></cellXfs>\
              <cellStyleXfs><xf numFmtId=\"14\"/></cellStyleXfs>\
            </styleSheet>";
        assert_eq!(parse_date_xf_indices(xml).unwrap(), set(&[]));
    }

    #[test]
    fn strike_xf_indices_ignores_xf_after_cellxfs_closes() {
        let xml = "<styleSheet>\
              <fonts><font><strike/></font></fonts>\
              <cellXfs><xf fontId=\"0\"/></cellXfs>\
              <cellStyleXfs><xf fontId=\"0\"/></cellStyleXfs>\
            </styleSheet>";
        assert_eq!(parse_strike_xf_indices(xml).unwrap(), set(&[0]));
    }

    #[test]
    fn strike_xf_indices_ignores_dxf_font_after_fonts_closes() {
        let xml = "<styleSheet>\
              <fonts><font><b/></font></fonts>\
              <dxfs><dxf><font><strike/></font></dxf></dxfs>\
              <cellXfs><xf fontId=\"1\"/></cellXfs>\
            </styleSheet>";
        assert_eq!(parse_strike_xf_indices(xml).unwrap(), set(&[]));
    }

    #[test]
    fn strike_xf_indices_ignores_stray_font_end_outside_fonts() {
        // `<font></font>` は Start+End の組にする（`<font/>` だと End が来ず検査にならない）
        let xml = "<styleSheet>\
              <fonts><font><strike/></font></fonts>\
              <dxfs><dxf><font></font></dxf></dxfs>\
              <cellXfs><xf fontId=\"1\"/></cellXfs>\
            </styleSheet>";
        assert_eq!(parse_strike_xf_indices(xml).unwrap(), set(&[]));
    }

    #[test]
    fn strike_xf_indices_ignores_font_wrapping_empty_fonts() {
        // 整形式だがスキーマ上は無効な入力。外側の `<font>` は `in_fonts` が偽の間に開いたので
        // 無視され、`<strike/>` も `in_font` が偽のまま無視される。空要素 `<fonts/>` は
        // 開始と終了の両方が呼ばれるので、`in_fonts` は立ったままにならない。
        let xml = "<styleSheet>\
              <font><fonts/><strike/></font>\
              <cellXfs><xf fontId=\"0\"/></cellXfs>\
            </styleSheet>";
        assert_eq!(parse_strike_xf_indices(xml).unwrap(), set(&[]));
    }

    // ─── extract_hf_text / extract_drawing_texts（ミューテーション検査で missed になった穴） ───

    #[test]
    fn hf_text_returns_text_inside_the_requested_tag_only() {
        let xml = "<hf><oddHeader>head</oddHeader><oddFooter>foot</oddFooter></hf>";
        assert_eq!(
            extract_hf_text(xml, "oddHeader").unwrap(),
            Some("head".to_string())
        );
        assert_eq!(
            extract_hf_text(xml, "oddFooter").unwrap(),
            Some("foot".to_string())
        );
        assert_eq!(extract_hf_text(xml, "evenHeader").unwrap(), None);
        assert_eq!(
            extract_hf_text("<hf><oddHeader/></hf>", "oddHeader").unwrap(),
            None,
            "空要素はテキストなし"
        );
    }

    #[test]
    fn hf_text_keeps_text_read_before_truncation() {
        let t = extract_hf_text("<hf><oddHeader>head</oddHeader>", "oddHeader").unwrap_err();
        assert_eq!(t.partial, Some("head".to_string()));
        assert_eq!(t.cause, XmlTruncated::UnexpectedEof { open: 1 });
    }

    #[test]
    fn drawing_texts_without_strike_filter_drop_empty_strings() {
        let xml = "<d><a:p><a:r><a:t>keep</a:t></a:r></a:p><a:p><a:r><a:t></a:t></a:r></a:p><a:p><a:r><a:t>two</a:t></a:r></a:p></d>";
        assert_eq!(
            extract_drawing_texts(xml, false).unwrap(),
            vec!["keep", "two"]
        );
    }

    fn drawing_xml(body: &str) -> String {
        format!(
            r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:sp><xdr:txBody>{body}"#
        )
    }

    const DRAWING_END: &str = "</xdr:txBody></xdr:sp></xdr:wsDr>";

    #[test]
    fn drawing_texts_join_runs_by_paragraph() {
        use crate::xml_util::dml_test_xml::{EXPECTED, PARAGRAPHS};
        let xml = drawing_xml(PARAGRAPHS) + DRAWING_END;
        for skip in [false, true] {
            assert_eq!(extract_drawing_texts(&xml, skip).unwrap(), EXPECTED);
        }
    }

    #[test]
    fn drawing_texts_keep_unclosed_paragraph_on_truncation() {
        use crate::xml_util::dml_test_xml::{CUT, CUT_EXPECTED};
        for skip in [false, true] {
            let t = extract_drawing_texts(&drawing_xml(CUT), skip).unwrap_err();
            assert_eq!(t.partial, CUT_EXPECTED);
        }
    }

    #[test]
    fn drawing_texts_drop_only_struck_runs_of_a_split_word() {
        let body = concat!(
            "<a:p><a:r><a:t>検</a:t></a:r>",
            r#"<a:r><a:rPr strike="sngStrike"/><a:t>XX</a:t></a:r>"#,
            "<a:r><a:t>索</a:t></a:r></a:p>",
        );
        let xml = drawing_xml(body) + DRAWING_END;
        assert_eq!(extract_drawing_texts(&xml, true).unwrap(), vec!["検索"]);
        assert_eq!(extract_drawing_texts(&xml, false).unwrap(), vec!["検XX索"]);
    }
}

/// 1 回の解析（`parse_sheet`）の結果が、種類ごとに解析した結果と一致すること
#[cfg(test)]
mod single_pass_tests {
    use super::*;
    use crate::xml_util::split_result;

    /// 集めるものをすべて含むシート。非表示の行と列、取り消し線のセルと run、
    /// 実体参照、CDATA、空要素を混ぜる
    const SHEET: &str = concat!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        r#"<cols><col min="4" max="4" hidden="1"/></cols><sheetData>"#,
        r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" s="1"><f>SUM(A1)&amp;"x"</f><v>46113</v></c>"#,
        r#"<c r="C1" t="inlineStr"><is><r><t>A&amp;B</t></r><r><rPr><strike/></rPr><t>del</t></r><rPh><t>ヨミ</t></rPh></is></c>"#,
        r#"<c r="D1" t="str"><f>列</f><v><![CDATA[<hidden col>]]></v></c></row>"#,
        r#"<row r="2" hidden="1"><c r="A2"><f>行</f><v>2</v></c></row>"#,
        r#"<row r="3"><c s="2"><f>取消</f><v>3</v></c><c><v/></c><c t="n"><v>4</v></c></row>"#,
        r#"</sheetData><conditionalFormatting sqref="A1:B2"><cfRule><formula>A1&gt;1</formula><formula>2</formula></cfRule></conditionalFormatting>"#,
        r#"<dataValidations><dataValidation sqref="C1"><formula1>1</formula1><formula2>9</formula2></dataValidation></dataValidations>"#,
        r#"<headerFooter><oddHeader>&amp;L奇数上</oddHeader><oddFooter>奇数下</oddFooter><evenHeader>偶数上</evenHeader>"#,
        r#"<evenFooter>偶数下</evenFooter><firstHeader><![CDATA[先頭上]]></firstHeader><firstFooter>先頭下</firstFooter></headerFooter>"#,
        r#"</worksheet>"#,
    );

    /// `xml` の 1 回の解析と、種類ごとの解析を比べる
    fn assert_same(xml: &str, exclude_hidden: bool, skip_strikethrough: bool) {
        let shared: Vec<Rc<str>> = vec![Rc::from("共有")];
        let strike = if skip_strikethrough {
            HashSet::from([2])
        } else {
            HashSet::new()
        };
        let dates = HashSet::from([1]);
        let parts = parse_sheet(
            xml,
            &shared,
            exclude_hidden,
            &strike,
            skip_strikethrough,
            &dates,
            true,
        );
        assert_eq!(
            split_result(parts.cells),
            split_result(parse_sheet_cells_with_dates(
                xml,
                &shared,
                exclude_hidden,
                &strike,
                skip_strikethrough,
                &dates,
            )),
            "{xml}"
        );
        let formulas = parts.formulas.unwrap();
        assert_eq!(
            split_result(formulas.cells),
            split_result(parse_cell_formulas(xml, exclude_hidden, &strike)),
            "{xml}"
        );
        assert_eq!(
            split_result(formulas.conditional_formats),
            split_result(parse_conditional_formats(xml)),
            "{xml}"
        );
        assert_eq!(
            split_result(formulas.data_validations),
            split_result(parse_data_validations(xml)),
            "{xml}"
        );
        for (tag, got) in HF_TAGS.iter().zip(parts.header_footers) {
            assert_eq!(
                split_result(got),
                split_result(extract_hf_text(xml, tag)),
                "{tag}: {xml}"
            );
        }
    }

    #[test]
    fn single_pass_matches_separate_parses_at_every_cut() {
        for cut in (0..=SHEET.len()).filter(|&i| SHEET.is_char_boundary(i)) {
            for (exclude_hidden, skip_strikethrough) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                assert_same(&SHEET[..cut], exclude_hidden, skip_strikethrough);
            }
        }
    }

    /// 比較の相手が空同士にならないこと
    #[test]
    fn single_pass_collects_every_kind() {
        let none = HashSet::new();
        let shared: Vec<Rc<str>> = vec![Rc::from("共有")];
        let parts = parse_sheet(SHEET, &shared, false, &none, false, &none, true);
        assert_eq!(parts.cells.unwrap().len(), 7);
        let formulas = parts.formulas.unwrap();
        assert_eq!(formulas.cells.unwrap().len(), 4);
        assert_eq!(formulas.conditional_formats.unwrap().len(), 1);
        assert_eq!(formulas.data_validations.unwrap().len(), 1);
        for text in parts.header_footers {
            assert!(text.unwrap().is_some());
        }
    }

    #[test]
    fn formulas_are_not_collected_unless_requested() {
        let none = HashSet::new();
        let parts = parse_sheet(SHEET, &[], false, &none, false, &none, false);
        assert!(parts.formulas.is_none());
    }

    #[test]
    fn set_attr_replaces_the_previous_contents() {
        use quick_xml::events::attributes::Attribute;
        let mut buf = String::from("前の値");
        // `Attribute::from` は値をエスケープするので、`A&B` の格納値は `A&amp;B` になる
        for value in ["B2", "A&B", ""] {
            let attr = Attribute::from(("r", std::borrow::Cow::Borrowed(value)));
            set_attr(&mut buf, &attr);
            assert_eq!(buf, value);
        }
    }

    /// 番地と型の領域は使い回すので、前のセルの値が残らないこと。参照は戻して読む
    #[test]
    fn cell_attributes_do_not_carry_over_to_the_next_cell() {
        let xml = r#"<worksheet><row r="1"><c r="AA1" t="inlineStr" s="1"><is><t>x</t></is></c><c r="B&#49;" t="&#115;" s="&#49;"><v>0</v></c><c r="C1"><v>7</v></c><c s="&#49;"><v>8</v></c></row></worksheet>"#;
        let shared: Vec<Rc<str>> = vec![Rc::from("共有")];
        let cells = parse_sheet_cells_with_dates(
            xml,
            &shared,
            false,
            &HashSet::new(),
            false,
            &HashSet::from([1]),
        )
        .unwrap();
        let got: Vec<(&str, &str, bool)> = cells
            .iter()
            .map(|c| (c.cell_ref.as_str(), &*c.text, c.is_date))
            .collect();
        assert_eq!(
            got,
            [
                ("AA1", "x", false),
                ("B1", "共有", false),
                ("C1", "7", false),
                ("D1", "8", true),
            ]
        );
    }
}

#[cfg(test)]
mod open_element_tests {
    use super::*;

    const NS: &str = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main""#;

    fn cells(cell: &str) -> Vec<String> {
        let xml = format!(r#"<worksheet {NS}><sheetData><row r="1">{cell}"#);
        let shared: Vec<Rc<str>> = (0..20).map(|i| Rc::from(format!("s{i}"))).collect();
        let none = HashSet::new();
        parse_sheet_cells_with_dates(&xml, &shared, false, &none, false, &none)
            .unwrap_err()
            .partial
            .into_iter()
            .map(|c| c.text.to_string())
            .collect()
    }

    #[test]
    fn text_of_an_open_cell_is_kept_on_truncation() {
        assert_eq!(
            cells(r#"<c r="A1" t="inlineStr"><is><r><t>AB</t></r><r><t>CD"#),
            ["ABCD"]
        );
        assert_eq!(cells(r#"<c r="A1" t="str"><f>X</f><v>AB"#), ["AB"]);
    }

    /// 途中で切れた番号や数値は別の値を指すので、確定しない
    #[test]
    fn cut_index_or_number_is_not_taken_as_a_value() {
        assert!(cells(r#"<c r="A1" t="s"><v>1"#).is_empty());
        assert!(cells(r#"<c r="A1"><v>12"#).is_empty());
        assert!(cells(r#"<c r="A1" t="n"><v>12"#).is_empty());
        // `v` が閉じていれば、セルが閉じていなくても値は確定している
        assert_eq!(cells(r#"<c r="A1" t="s"><v>1</v>"#), ["s1"]);
    }

    #[test]
    fn other_sheet_texts_in_open_elements_are_kept_on_truncation() {
        let sheet = |inner: &str| format!("<worksheet {NS}>{inner}");
        let pair = |a: &str, b: &str| vec![(a.to_string(), b.to_string())];

        let xml = sheet(r#"<sheetData><row r="1"><c r="A1"><f>SUM(B"#);
        let t = parse_cell_formulas(&xml, false, &HashSet::new()).unwrap_err();
        assert_eq!(t.partial, pair("A1", "SUM(B"));

        let xml =
            sheet(r#"<conditionalFormatting sqref="A1"><cfRule><formula>X</formula><formula>Y"#);
        let t = parse_conditional_formats(&xml).unwrap_err();
        assert_eq!(t.partial, pair("A1", "X, Y"));

        let xml = sheet(r#"<dataValidations><dataValidation sqref="A1"><formula1>X"#);
        assert_eq!(
            parse_data_validations(&xml).unwrap_err().partial,
            pair("A1", "X")
        );

        let xml = format!(
            r#"<comments {NS}><commentList><comment ref="A1"><text><r><t>AB</t></r><r><t>CD"#
        );
        assert_eq!(
            parse_comments_xml(&xml).unwrap_err().partial,
            pair("A1", "ABCD")
        );
    }
}
