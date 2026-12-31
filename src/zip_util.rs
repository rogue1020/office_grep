use quick_xml::events::{BytesEnd, BytesRef, BytesStart};
use std::io::Read;

use crate::opc::{Kind, Package, ROOT_RELS, kind};
use crate::xml_util::{Truncated, XmlParseHandler, attr_str_single_line, finish, run_xml_loop};

/// quick-xml 0.39 では `&entity;` / `&#NN;` が `Event::GeneralRef` として分離される。
/// 本文に戻す文字列を返す。解決できない参照は黙って捨てず原文のまま返す
/// （検索漏れと、結果に残るはずの語の消失を避けるため）。
///
/// - 定義済みエンティティ（`lt`, `gt`, `amp`, `quot`, `apos`）は対応する文字
/// - 数値文字参照（`&#12354;` `&#x3042;`）は文字。ただし XML 1.0 で不正な C0 制御文字
///   （U+0001〜U+001F のうち `\t` `\n` `\r` 以外）は、マッチマーカー `\x01` `\x02` と
///   衝突するので文字に戻さず原文のまま返す。`&#0;` や桁あふれなど解決に失敗する参照も原文
/// - 未定義の実体参照（`&foo;`）は原文
pub(crate) fn resolve_ref(e: &BytesRef) -> String {
    if e.is_char_ref() {
        return match e.resolve_char_ref() {
            Ok(Some(c)) if !is_forbidden_c0(c) => c.to_string(),
            _ => format!("&{};", &**e),
        };
    }
    match quick_xml::escape::resolve_predefined_entity(e) {
        Some(s) => s.to_owned(),
        None => format!("&{};", &**e),
    }
}

/// XML 1.0 で不正な C0 制御文字（`\t` `\n` `\r` を除く U+0001〜U+001F）
fn is_forbidden_c0(c: char) -> bool {
    matches!(c, '\u{1}'..='\u{1f}') && !matches!(c, '\t' | '\n' | '\r')
}

/// S-2: ZIP エントリの最大展開サイズ（50 MB）
pub const MAX_ENTRY_BYTES: u64 = 50 * 1024 * 1024;

/// S-23: 1 ファイルで読むパートの合計の上限（512 MB）。展開後の宣言サイズと、
/// 圧縮されたデータのサイズを、別々に数える。
/// パートが 1 つずつは S-2 に収まっても、数が多いと展開と解析が終わらないため。
pub(crate) const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

/// 1 ファイルで読めるパートの、残りの量（バイト）。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Remaining {
    /// 展開後のサイズ
    expanded: u64,
    /// 圧縮されたデータのサイズ。ほとんど何も出力しない圧縮データを、多数の名前から
    /// 繰り返し読ませるファイルは、展開後のサイズでは止められない
    compressed: u64,
}

/// 開いた ZIP と、読める残りの量。1 ファイルの検索の間、同じものを使う。
#[doc(hidden)]
pub struct Archive {
    zip: zip::ZipArchive<std::fs::File>,
    /// 復号した名前 → 項目の番号。復号すると変わる名前（CP437）の項目だけを持つ
    decoded_names: std::collections::HashMap<String, usize>,
    remaining: Remaining,
}

impl Archive {
    pub fn new(zip: zip::ZipArchive<std::fs::File>) -> Self {
        Self::with_total_limit(zip, MAX_TOTAL_BYTES)
    }

    /// 展開後のサイズの合計の上限は、テストで小さい値を渡せるように引数で受ける。
    pub(crate) fn with_total_limit(zip: zip::ZipArchive<std::fs::File>, total_limit: u64) -> Self {
        let decoded_names = zip
            .file_names()
            .zip(zip.file_names_raw())
            .enumerate()
            .filter_map(|(index, (name, raw))| {
                let name = name.ok().filter(|name| name.as_bytes() != raw)?;
                Some((name.into_owned(), index))
            })
            .collect();
        Self {
            zip,
            decoded_names,
            remaining: Remaining {
                expanded: total_limit,
                compressed: MAX_TOTAL_BYTES,
            },
        }
    }

    /// [`zip_names`] と同じ
    pub(crate) fn names(&self) -> Vec<String> {
        zip_names(&self.zip)
    }

    /// 名前の項目の番号。`zip` クレートの `by_name` と同じ項目を返すが、`by_name` は
    /// 見つからない名前と CP437 の名前のたびに全項目を調べるので使わない
    fn index_of(&self, name: &str) -> Option<usize> {
        self.zip
            .index_for_name_raw(name.as_bytes())
            .or_else(|| self.decoded_names.get(name).copied())
    }
}

/// 警告に名前を出すパートの数。超えたぶんは件数だけ示す
const MAX_REPORTED_PART_FAILURES: usize = 5;

/// 保持する理由の数の上限。超えたことだけを覚え、超えたぶんは保持しない
const MAX_RECORDED_PART_FAILURES: usize = 100;

/// 保持する理由 1 件の文字数の上限。パート名やシート名はファイルの中の文字列なので、
/// いくらでも長くできる
const MAX_REASON_CHARS: usize = 500;

/// `max` 文字を超える文字列の中ほどを `…` に置き換えて、`max` 文字にする。
///
/// 理由の文は、長い名前の後に失敗の内容が続くことが多いので、末尾も残す。
pub(crate) fn shorten_middle(s: String, max: usize) -> String {
    let chars = s.chars().count();
    if chars <= max {
        return s;
    }
    let head = max / 2;
    let tail = max - head - 1;
    s.chars()
        .take(head)
        .chain(std::iter::once('…'))
        .chain(s.chars().skip(chars - tail))
        .collect()
}

/// 結果の「シート/セクション」の列に出す、ファイルの中の名前の文字数の上限。
/// 名前はヒットの数だけ複製される
const MAX_NAME_CHARS: usize = 255;

/// シート名・表名などを、結果に付ける長さに収める。
pub(crate) fn shorten_name(name: String) -> String {
    shorten_middle(name, MAX_NAME_CHARS)
}

/// 記録のキーを `MAX_REASON_CHARS` 文字程度に収める。長いキーどうしを混同しないように、
/// 切ったときは元のキーのハッシュ値を付ける。
fn bounded_key(key: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let short = shorten_middle(key.to_string(), MAX_REASON_CHARS);
    if short == key {
        return short;
    }
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    format!("{short}{:016x}", hasher.finish())
}

/// 複数の rels から参照されうるパートを、1 ファイルの検索で 1 回だけ読むための記録
/// （`docs/SECURITY.md` S-22、`ARCHITECTURE.md` DP-PARSER-20）。
#[derive(Default)]
pub(crate) struct ReadParts {
    /// （役割, パート名）→ 2 回目以降を読まなかったことを通知したか
    seen: std::collections::HashMap<(&'static str, String), bool>,
}

impl ReadParts {
    /// この役割で初めて読むパートなら `true`。2 回目以降は `false` を返し、
    /// 読まなかったことを `failures` に 1 回だけ記録する。そのパートの失敗を記録済みなら、
    /// 読めなかったことは伝わっているので記録しない。
    pub(crate) fn is_first(
        &mut self,
        role: &'static str,
        entry: &str,
        failures: &mut PartFailures,
    ) -> bool {
        use std::collections::hash_map::Entry;
        match self.seen.entry((role, entry.to_string())) {
            Entry::Vacant(slot) => {
                slot.insert(false);
                true
            }
            Entry::Occupied(mut slot) => {
                if !slot.insert(true) && !failures.has(entry) {
                    failures.record_with(|| {
                        format!("{entry} が複数の箇所から{role}として参照されているため、2 回目以降は読みませんでした")
                    });
                }
                false
            }
        }
    }
}

/// 読めなかったパートの記録。失敗してもファイルの検索を続けられるパートを
/// [`PartFailures::read`] で読み、最後に [`PartFailures::into_warnings`] で
/// スキップ一覧に載せる警告にする（`ARCHITECTURE.md` DP-PARSER-16）。
///
/// 失敗を `None` に潰す読み取り関数を置かないのは、S-2 の上限を超えたシートが
/// 通知なしで読み飛ばされ、ヒットが静かに漏れていたため。
#[derive(Default)]
pub struct PartFailures {
    /// パート名 → 理由。同じパートを複数回読んでも 1 件にまとまり、並びも固定される
    by_part: std::collections::BTreeMap<String, String>,
    /// 上限を超えて、保持しなかった理由があるか
    overflowed: bool,
}

impl PartFailures {
    /// パートを読む。不在と読み取り失敗はどちらも `None` で、失敗だけを記録する。
    pub fn read(&mut self, zf: &mut Archive, name: &str) -> Option<String> {
        match read_zip_entry_result(zf, name) {
            Ok(xml) => xml,
            Err(reason) => {
                self.insert(name, reason);
                None
            }
        }
    }

    /// 読み取り以外で分かった失敗を記録する（パートの参照先が無いなど）。
    pub fn record(&mut self, key: &str, reason: String) {
        self.insert(key, reason);
    }

    /// このキー（パート名）の失敗を記録済みか
    fn has(&self, key: &str) -> bool {
        self.by_part.contains_key(&bounded_key(key))
    }

    /// 理由の文をキーにして記録する。上限を超えた後は、文を作らない。
    pub(crate) fn record_with(&mut self, reason: impl FnOnce() -> String) {
        if self.overflowed {
            return;
        }
        let reason = reason();
        self.insert(&reason.clone(), reason);
    }

    fn insert(&mut self, key: &str, reason: String) {
        let key = bounded_key(key);
        if self.by_part.len() < MAX_RECORDED_PART_FAILURES || self.by_part.contains_key(&key) {
            self.by_part
                .insert(key, shorten_middle(reason, MAX_REASON_CHARS));
        } else {
            self.overflowed = true;
        }
    }

    /// XML が途中で壊れていたパートの部分結果を受け取り、理由を記録する。
    ///
    /// `Ok` はそのまま返す。`Err` は理由を `by_part` に残して `partial`（打ち切りまでに
    /// 読めた分）を返すので、呼び出し側は読めた部分だけで検索を続けられる。
    pub(crate) fn absorb<T>(&mut self, part: &str, r: Result<T, Truncated<T>>) -> T {
        match r {
            Ok(v) => v,
            Err(t) => {
                self.insert(
                    part,
                    format!("{part}: XML が途中で壊れています（{}）", t.cause),
                );
                t.partial
            }
        }
    }

    /// スキップ一覧に載せる警告にする。失敗がなければ空で、あれば 1 件にまとめる
    /// （パートを大量に持つ細工されたファイルが、一覧を埋めないようにする）。
    pub fn into_warnings(self) -> Vec<String> {
        if self.by_part.is_empty() {
            return Vec::new();
        }
        let rest = self
            .by_part
            .len()
            .saturating_sub(MAX_REPORTED_PART_FAILURES);
        let mut reasons: Vec<String> = self
            .by_part
            .into_values()
            .take(MAX_REPORTED_PART_FAILURES)
            .collect();
        if self.overflowed {
            // 保持しなかった理由は重複を除けないので、確かな 1 件だけを足す
            reasons.push(format!("ほか {} 件以上", rest + 1));
        } else if rest > 0 {
            reasons.push(format!("ほか {rest} 件"));
        }
        vec![format!(
            "ファイルの一部を読めませんでした（{}）。読めた部分だけを検索しました",
            reasons.join("、")
        )]
    }
}

/// 重要パート（壊れていたらファイル全体を信用できない）の XML 打ち切りを `Err(String)` にする。
///
/// 文体は [`read_zip_entry_result`] の `Err` と揃える。部分結果は捨てる。
pub(crate) fn require<T>(part: &str, r: Result<T, Truncated<T>>) -> Result<T, String> {
    r.map_err(|t| format!("{part} が壊れています（{}）", t.cause))
}

/// ZIP エントリを文字列として読み込む。
///
/// - `Ok(None)`  … エントリが存在しない
/// - `Ok(Some)`  … 読み取り成功
/// - `Err(msg)`  … 存在したが読めなかった／展開サイズが上限を超えた
///
/// 失敗するとファイル全体の結果を信用できないパートに使う。例えば
/// `xl/sharedStrings.xml` は不在なら空で続行してよい（文字列セルの無い xlsx では
/// 正常）が、存在したうえでの失敗は中断させたい。それ以外のパートは
/// [`PartFailures::read`] で読む。この使い分けのために ZIP を直接開くと S-2 の
/// 防御を各パーサーが自前で持つことになり、実読み取り量の制限を落とす事故が
/// 起きる（実際に `xlsx.rs` で `take()` が落ちていた。2026-09-09 に解消）。
pub fn read_zip_entry_result(zf: &mut Archive, name: &str) -> Result<Option<String>, String> {
    match zf.index_of(name) {
        Some(index) => read_index(&mut zf.zip, index, name, MAX_ENTRY_BYTES, &mut zf.remaining),
        None => Ok(None),
    }
}

/// [`read_zip_entry_result`] の、上限を注入できる版。
///
/// 公開しているのは、S-2 の上限ロジックを 50MB のフィクスチャ無しで
/// テストするためのシーム。プロダクションコードからは常に
/// [`MAX_ENTRY_BYTES`] を渡す [`read_zip_entry_result`] を使う。
#[doc(hidden)]
pub fn read_zip_entry_result_with_limit(
    zf: &mut zip::ZipArchive<std::fs::File>,
    name: &str,
    limit: u64,
) -> Result<Option<String>, String> {
    let mut unlimited = Remaining {
        expanded: u64::MAX,
        compressed: u64::MAX,
    };
    read_entry(zf, name, limit, &mut unlimited)
}

/// 名前で探して [`read_index`] で読む。見つからない名前のたびに全項目を調べるので、
/// 本番のコードは [`Archive`] を通す。
fn read_entry(
    zf: &mut zip::ZipArchive<std::fs::File>,
    name: &str,
    limit: u64,
    remaining: &mut Remaining,
) -> Result<Option<String>, String> {
    match zf.index_for_name(name) {
        Some(index) => read_index(zf, index, name, limit, remaining),
        None => Ok(None),
    }
}

/// `limit` は 1 パートの上限（S-2）、`remaining` はファイル全体で読める残り（S-23）。
/// `name` は理由の文にだけ使う。
fn read_index(
    zf: &mut zip::ZipArchive<std::fs::File>,
    index: usize,
    name: &str,
    limit: u64,
    remaining: &mut Remaining,
) -> Result<Option<String>, String> {
    // 項目はあるので、ローカルヘッダーの破損などはエラーにする。不在（`Ok(None)`）と
    // 混同すると、そのパートが通知なしで読み飛ばされる
    let entry = zf
        .by_index(index)
        .map_err(|e| format!("{} の読み取りに失敗: {}", name, e))?;
    // `Read::take` は self を消費するため、宣言値は先に控えておく
    let declared = entry.size();
    // S-2: ZIP bomb 対策 — ヘッダーが宣言する展開後サイズで足切りする
    if declared > limit {
        return Err(format!(
            "{} がサイズ制限を超えています（展開後 {}MB まで。ZIP bomb 対策）",
            name,
            limit / (1024 * 1024)
        ));
    }
    // OPC と ODF が認めるのは無圧縮と Deflate だけ。bzip2 などは、1 バイトを返す前に
    // 大きなブロックを展開するので、下の合計では処理の量を抑えられない
    let method = entry.compression();
    if !matches!(
        method,
        zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
    ) {
        return Err(format!("{name} は対応していない圧縮方式（{method:?}）です"));
    }
    // S-23: 読む前に残量から引く。zip 9 は、宣言値を超える展開をエラーにし、
    // 圧縮されたデータも宣言されたサイズまでしか読まないので、どちらも宣言値で数えられる
    let Some(expanded) = remaining.expanded.checked_sub(declared) else {
        return Err(format!(
            "{} を読むと、展開後の合計が 1 ファイルの上限（{}MB）を超えます",
            name,
            MAX_TOTAL_BYTES / (1024 * 1024)
        ));
    };
    let Some(compressed) = remaining.compressed.checked_sub(entry.compressed_size()) else {
        return Err(format!(
            "{} を読むと、圧縮されたデータの合計が 1 ファイルの上限（{}MB）を超えます",
            name,
            MAX_TOTAL_BYTES / (1024 * 1024)
        ));
    };
    *remaining = Remaining {
        expanded,
        compressed,
    };
    // S-2: 二重防御 — 宣言値は攻撃者が自由に書ける数値で、実際の deflate
    // ストリーム長とは独立している。zip 8.6 までは deflate 経路が展開後
    // サイズを一切バウンドしなかった（`Decompressor::new()` は deflate 分岐で
    // `uncompressed_size` を使わない）ため、実読み取りバイト数も制限していた。
    // zip 9 は `ZipArchive` 経由の読み取りを宣言値で打ち切る（宣言値より大きく
    // 展開されるとライブラリが Err を返す）ので、この 2 段目は今の経路では
    // 到達しない多重防御で、これを発火させるテストはない。ライブラリ側の
    // 挙動が変わっても防御が落ちないように残している。
    //
    // limit + 1 バイト読んで超過を検出する。黙って切り詰めて成功扱いにすると
    // 「一部だけ読めたパート」が正常な結果として流れ、検索ヒットが静かに
    // 漏れる。上限に触れた時点で失敗として扱う。
    let mut buf = Vec::new();
    entry
        .take(limit.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("{} の読み取りに失敗: {}", name, e))?;
    if buf.len() as u64 > limit {
        return Err(format!(
            "{} がサイズ制限を超えています（ZIP bomb 対策: ヘッダー宣言値 {} バイトに対し実体が上限 {} バイトを超過）",
            name, declared, limit
        ));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| format!("{} の読み取りに失敗: 不正な UTF-8: {}", name, e))
}

/// ZIP 内の全エントリ名を収集する
///
/// エントリを開かず、中央ディレクトリの情報だけで列挙する。開いて列挙すると、
/// ローカルヘッダーが壊れたエントリが一覧から消え、読み取りの失敗として通知できない。
pub fn zip_names(zf: &zip::ZipArchive<std::fs::File>) -> Vec<String> {
    zf.file_names()
        .zip(zf.file_names_raw())
        .map(|(name, raw)| {
            // zip 9 は復号できない名前でエラーを返す。その場合も生のバイト列を
            // lossy に変換して残し、列挙から落とさない。
            name.map(|n| n.into_owned())
                .unwrap_or_else(|_| String::from_utf8_lossy(raw).into_owned())
        })
        .collect()
}

/// タグ名 → 表示ラベルの対応表に従って XML をパースし、(ラベル, 値) のリストを返す。
/// core.xml / app.xml のように「決まった要素のテキストをそのまま拾う」パート専用。
/// custom.xml は name 属性がキーになるため `parse_custom_props` が別実装を持つ。
///
/// 打ち切りは `Err(Truncated)` で返し、`partial` に打ち切りまでに読めた分を持つ。
fn parse_labeled_props(xml: &str, labels: &[(&str, &str)]) -> Result<Props, Truncated<Props>> {
    let mut handler = LabeledPropsHandler {
        labels,
        current_label: None,
        buf: String::new(),
        run: String::new(),
        results: Vec::new(),
    };
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

/// docProps の (フィールド名, 値) ペアのリスト（打ち切りの部分結果もこの型）。
type Props = Vec<(String, String)>;
/// `parse_labeled_props` 用ハンドラー。
struct LabeledPropsHandler<'a> {
    labels: &'a [(&'a str, &'a str)],
    current_label: Option<&'a str>,
    /// 確定済みのテキスト。
    buf: String,
    /// 直前の要素境界からまだ確定していないテキスト（`on_text` と実体参照の連なり）。
    run: String,
    results: Vec<(String, String)>,
}

/// ASCII の空白 4 文字（半角スペース・タブ・CR・LF）だけを両端から落とす。
/// 旧実装で `trim_text(true)` のリーダー（quick-xml）が落としていたのはこの 4 文字だけで、
/// 全角空白や NBSP は残っていた。要素境界の `flush_run` はこれに合わせる。
fn trim_xml_ws(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

impl LabeledPropsHandler<'_> {
    /// 溜めた `run` を両端トリムして `buf` に取り込む。実体参照でテキストが割れても、
    /// 要素に挟まれたまとまりの両端だけが落ち、中の空白は保たれる。
    /// トリムは ASCII の空白だけ（`trim_xml_ws`）。最終値の Unicode トリムは `on_end` が担う。
    fn flush_run(&mut self) {
        self.buf.push_str(trim_xml_ws(&self.run));
        self.run.clear();
    }
}

impl XmlParseHandler for LabeledPropsHandler<'_> {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.flush_run();
        let local = e.local_name();
        if let Some(lbl) = self
            .labels
            .iter()
            .find(|(tag, _)| *tag == local.as_ref())
            .map(|(_, lbl)| *lbl)
        {
            self.current_label = Some(lbl);
            self.buf.clear();
        }
    }
    fn on_empty(&mut self, _e: &BytesStart<'_>) {
        self.flush_run();
    }
    fn on_text(&mut self, text: &str) {
        if self.current_label.is_some() {
            self.run.push_str(text);
        }
    }
    fn on_end(&mut self, _e: &BytesEnd<'_>) {
        self.flush_run();
        if let Some(lbl) = self.current_label.take() {
            let val = self.buf.trim().to_string();
            if !val.is_empty() {
                self.results.push((lbl.to_string(), val));
            }
        }
    }
}

/// docProps/core.xml をパースして (フィールド名, 値) ペアのリストを返す
fn parse_core_props(xml: &str) -> Result<Props, Truncated<Props>> {
    parse_labeled_props(
        xml,
        &[
            ("title", "タイトル"),
            ("subject", "サブジェクト"),
            ("creator", "作成者"),
            ("keywords", "キーワード"),
            ("description", "説明"),
        ],
    )
}

/// docProps/custom.xml をパースして (プロパティ名, 値) ペアのリストを返す
/// property 要素の name 属性をキー、子要素（vt:lpwstr 等、型は問わない）のテキストを値として返す
fn parse_custom_props(xml: &str) -> Result<Props, Truncated<Props>> {
    let mut handler = CustomPropsHandler {
        current_name: None,
        buf: String::new(),
        run: String::new(),
        results: Vec::new(),
    };
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.results)
}

/// `parse_custom_props` 用ハンドラー。
struct CustomPropsHandler {
    current_name: Option<String>,
    /// 確定済みのテキスト。
    buf: String,
    /// 直前の要素境界からまだ確定していないテキスト（`on_text` と実体参照の連なり）。
    run: String,
    results: Vec<(String, String)>,
}

impl CustomPropsHandler {
    /// 溜めた `run` を両端トリムして `buf` に取り込む（`LabeledPropsHandler::flush_run` と同じ）。
    fn flush_run(&mut self) {
        self.buf.push_str(trim_xml_ws(&self.run));
        self.run.clear();
    }
}

impl XmlParseHandler for CustomPropsHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.flush_run();
        if e.local_name().as_ref() == "property" {
            let mut name = String::new();
            for attr in e.attributes().flatten() {
                if attr.key.local_name().as_ref() == "name" {
                    name = attr_str_single_line(&attr.value);
                }
            }
            self.current_name = if name.is_empty() { None } else { Some(name) };
            self.buf.clear();
        }
    }
    fn on_empty(&mut self, _e: &BytesStart<'_>) {
        self.flush_run();
    }
    fn on_text(&mut self, text: &str) {
        if self.current_name.is_some() {
            self.run.push_str(text);
        }
    }
    fn on_end(&mut self, e: &BytesEnd<'_>) {
        self.flush_run();
        if e.local_name().as_ref() == "property"
            && let Some(name) = self.current_name.take()
        {
            let val = self.buf.trim().to_string();
            if !val.is_empty() {
                self.results.push((name, val));
            }
        }
    }
}

/// docProps/app.xml をパースして (フィールド名, 値) ペアのリストを返す
/// 取得対象: Company（会社名）/ Manager（管理者）。他の統計フィールドはテキスト検索価値がないため対象外
fn parse_app_props(xml: &str) -> Result<Props, Truncated<Props>> {
    parse_labeled_props(xml, &[("Company", "会社名"), ("Manager", "管理者")])
}

/// 文書のプロパティ（core / custom / app）をまとめて (フィールド名, 値) のリストにする。
/// パートは `_rels/.rels` の種類で探し、無ければ `docProps/` の固定の名前を読む。
/// 3種類すべてが省略可能なため、存在するものだけを core → custom → app の順で連結する
/// （並び順を固定しないと検索結果の行順がファイルごとにぶれる）。
pub fn read_doc_props(zf: &mut Archive, failures: &mut PartFailures) -> Vec<(String, String)> {
    let package = Package::new(zf, failures);
    read_package_doc_props(&package, zf, failures)
}

/// [`read_doc_props`] の、作成済みの索引を使う版（パーサーはこちらを使う）
pub(crate) fn read_package_doc_props(
    package: &Package,
    zf: &mut Archive,
    failures: &mut PartFailures,
) -> Vec<(String, String)> {
    type PropParser = fn(&str) -> Result<Props, Truncated<Props>>;
    const PARTS: &[(Kind, &str, &str, PropParser)] = &[
        (
            kind::CORE_PROPS,
            "docProps/core.xml",
            "コアプロパティ",
            parse_core_props,
        ),
        (
            kind::CUSTOM_PROPS,
            "docProps/custom.xml",
            "カスタムプロパティ",
            parse_custom_props,
        ),
        (
            kind::APP_PROPS,
            "docProps/app.xml",
            "拡張プロパティ",
            parse_app_props,
        ),
    ];
    let mut out = Vec::new();
    for (kind, fixed, role, parse) in PARTS {
        // プロパティは形式のフォルダの外に置かれるので、フォルダを問わない。
        // 読むのは種類ごとに 1 つだけ（値をまとめて持つので、何個でも読むとメモリを使い切る）
        let entry = package.single(ROOT_RELS, package.root(), kind, None, fixed, role, failures);
        if let Some(xml) = failures.read(zf, &entry) {
            out.extend(failures.absorb(&entry, parse(&xml)));
        }
    }
    out
}

/// rels XML をパースする。xlsx/docx/pptx の各 .rels ファイルに共通して使用する
///
/// 打ち切りは `Err(Truncated)` で返し、`partial` に打ち切りまでに読めた分を持つ。
pub fn parse_rels(xml: &str) -> Result<Rels, Truncated<Rels>> {
    let mut handler = RelsHandler::default();
    let r = run_xml_loop(xml, &mut handler);
    finish(r, handler.rels)
}

/// rels の 1 件の参照
#[derive(Debug, Default)]
pub struct Relationship {
    pub id: String,
    pub rel_type: String,
    pub target: String,
    /// `TargetMode="External"`
    pub external: bool,
}

impl Relationship {
    /// 種類が `kind` のいずれかの URI と一致するか。ASCII の大文字小文字は区別せず、
    /// URI 全体を比べる（末尾だけの一致では、別の URI を先に拾う）
    pub(crate) fn is(&self, kind: &[&str]) -> bool {
        let rel_type = self.rel_type.trim();
        kind.iter().any(|k| k.eq_ignore_ascii_case(rel_type))
    }
}

/// rels の参照の一覧。文書順の一覧と、Id からの検索の両方を持つ。
#[derive(Debug, Default)]
pub struct Rels {
    list: Vec<Relationship>,
    /// Id → `list` の位置。同じ Id は後のものが勝つ。空の Id は入れない
    by_id: std::collections::HashMap<String, usize>,
}

impl Rels {
    /// すべての参照（文書順。Id が重複するものや空のものも含む）
    pub fn iter(&self) -> std::slice::Iter<'_, Relationship> {
        self.list.iter()
    }

    pub fn relationship(&self, id: &str) -> Option<&Relationship> {
        self.by_id.get(id).map(|&i| &self.list[i])
    }

    /// Id が指す Target
    pub fn get(&self, id: &str) -> Option<&String> {
        self.relationship(id).map(|r| &r.target)
    }

    /// Id の数
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}

impl std::ops::Index<&str> for Rels {
    type Output = String;

    fn index(&self, id: &str) -> &String {
        &self.list[self.by_id[id]].target
    }
}

/// `parse_rels` 用ハンドラー。
#[derive(Default)]
struct RelsHandler {
    rels: Rels,
}

impl RelsHandler {
    fn collect(&mut self, e: &BytesStart<'_>) {
        if e.local_name().as_ref() != "Relationship" {
            return;
        }
        let mut rel = Relationship::default();
        for attr in e.attributes().flatten() {
            let value = || attr_str_single_line(&attr.value);
            match attr.key.local_name().as_ref() {
                "Id" => rel.id = value(),
                "Type" => rel.rel_type = value(),
                "Target" => rel.target = value(),
                "TargetMode" => rel.external = value().eq_ignore_ascii_case("External"),
                _ => {}
            }
        }
        // 参照先の無いものは、一覧にも索引にも入れない
        if rel.target.is_empty() {
            return;
        }
        if !rel.id.is_empty() {
            self.rels.by_id.insert(rel.id.clone(), self.rels.list.len());
        }
        self.rels.list.push(rel);
    }
}

impl XmlParseHandler for RelsHandler {
    fn on_start(&mut self, e: &BytesStart<'_>) {
        self.collect(e);
    }
    fn on_text(&mut self, _text: &str) {}
    fn on_end(&mut self, _e: &BytesEnd<'_>) {}
}

/// ZIP エントリパスから .rels ファイルパスを生成する
/// 例: "xl/worksheets/sheet1.xml" → "xl/worksheets/_rels/sheet1.xml.rels"
/// 例: "ppt/slides/slide3.xml"    → "ppt/slides/_rels/slide3.xml.rels"
pub fn make_rels_path(entry_path: &str) -> String {
    let parts: Vec<&str> = entry_path.rsplitn(2, '/').collect();
    if parts.len() == 2 {
        format!("{}/_rels/{}.rels", parts[1], parts[0])
    } else {
        String::new()
    }
}

/// rels ファイルのパスを基準に相対 Target パスを絶対 ZIP パスに変換する
/// rels_path 例: "xl/worksheets/_rels/sheet1.xml.rels"
/// target 例: "../drawings/drawing1.xml"
/// target が "/" で始まる場合（OPC スペック上の絶対パートURI）は base_dir を無視し、
/// ZIP ルートからのパスとして扱う
pub fn normalize_zip_path(rels_path: &str, target: &str) -> String {
    // パッケージ全体の rels（`_rels/.rels`）の基準は ZIP のルート
    let base_dir = if rels_path.starts_with("_rels/") {
        ""
    } else {
        rels_path.rsplitn(2, "/_rels/").last().unwrap_or("")
    };

    let mut components: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        base_dir.split('/').filter(|c| !c.is_empty()).collect()
    };
    for part in target.split('/') {
        match part {
            // S-1: pop() 前に空チェックで過剰 .. トラバーサルを防止
            ".." => {
                if !components.is_empty() {
                    components.pop();
                }
            }
            "." | "" => {}
            other => components.push(other),
        }
    }
    components.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    // ─── make_rels_path ─────────────────────────────────────

    #[test]
    fn make_rels_path_normal() {
        // 標準的なシートパス
        assert_eq!(
            make_rels_path("xl/worksheets/sheet1.xml"),
            "xl/worksheets/_rels/sheet1.xml.rels"
        );
    }

    #[test]
    fn make_rels_path_slide() {
        // PowerPoint スライド
        assert_eq!(
            make_rels_path("ppt/slides/slide3.xml"),
            "ppt/slides/_rels/slide3.xml.rels"
        );
    }

    #[test]
    fn make_rels_path_no_slash() {
        // ルート直下（/ なし）→ 空文字列を返す
        assert_eq!(make_rels_path("workbook.xml"), "");
    }

    // ─── normalize_zip_path（S-1: パストラバーサル防止）──────

    #[test]
    fn normalize_zip_path_relative_target() {
        // 通常の相対パス解決
        assert_eq!(
            normalize_zip_path(
                "xl/worksheets/_rels/sheet1.xml.rels",
                "../drawings/drawing1.xml"
            ),
            "xl/drawings/drawing1.xml"
        );
    }

    #[test]
    fn normalize_zip_path_dot_segments() {
        // . と空セグメントは無視される
        assert_eq!(
            normalize_zip_path("xl/worksheets/_rels/sheet1.xml.rels", "./test.xml"),
            "xl/worksheets/test.xml"
        );
    }

    #[test]
    fn normalize_zip_path_excessive_dotdot_does_not_escape() {
        // 過剰な .. でも ZIP ルートより上には出ない（S-1）
        let result = normalize_zip_path(
            "xl/worksheets/_rels/sheet1.xml.rels",
            "../../../../etc/passwd",
        );
        assert!(
            !result.contains(".."),
            "過剰な .. がパスに残ってはいけない: {}",
            result
        );
        // components が空になった後に etc/passwd が積まれる
        assert_eq!(result, "etc/passwd");
    }

    #[test]
    fn normalize_zip_path_from_the_package_rels_starts_at_the_root() {
        assert_eq!(
            normalize_zip_path("_rels/.rels", "word/document.xml"),
            "word/document.xml"
        );
        assert_eq!(
            normalize_zip_path("_rels/.rels", "/xl/workbook.xml"),
            "xl/workbook.xml"
        );
    }

    #[test]
    fn parse_rels_keeps_document_order_type_and_target_mode() {
        let rels = parse_rels(
            r#"<Relationships><Relationship Id="b" Type="t1" Target="1" TargetMode="EXTERNAL"/><Relationship Type="t2" Target="2"/><Relationship Id="b" Target="3" TargetMode="Internal"/></Relationships>"#,
        )
        .unwrap();
        let got: Vec<_> = rels
            .iter()
            .map(|r| (r.rel_type.as_str(), r.target.as_str(), r.external))
            .collect();
        assert_eq!(
            got,
            [("t1", "1", true), ("t2", "2", false), ("", "3", false)]
        );
        assert_eq!(rels["b"], "3");
        assert!(!rels.is_empty());
    }

    #[test]
    fn normalize_zip_path_double_dotdot() {
        // 2段上がって別ディレクトリに入る
        // base_dir="xl/worksheets" → .. で "xl" → .. で空 → "charts/chart1.xml"
        assert_eq!(
            normalize_zip_path(
                "xl/worksheets/_rels/sheet1.xml.rels",
                "../../charts/chart1.xml"
            ),
            "charts/chart1.xml"
        );
    }

    #[test]
    fn normalize_zip_path_absolute_target_ignores_base_dir() {
        // OPC スペック上、Target が "/" で始まる場合は base_dir を無視し
        // ZIP ルートからの絶対パートURIとして扱う
        // （修正前は "word/word/charts/chart1.xml" になり、該当パートが見つからなかった）
        assert_eq!(
            normalize_zip_path("word/_rels/document.xml.rels", "/word/charts/chart1.xml"),
            "word/charts/chart1.xml"
        );
    }

    #[test]
    fn normalize_zip_path_absolute_target_dotdot_does_not_escape() {
        // 絶対パスTargetでも .. によるルートより上への脱出は防止される（S-1）
        let result = normalize_zip_path("word/_rels/document.xml.rels", "/../../etc/passwd");
        assert!(
            !result.contains(".."),
            "過剰な .. がパスに残ってはいけない: {}",
            result
        );
        assert_eq!(result, "etc/passwd");
    }

    // ─── parse_core_props ───────────────────────────────────

    #[test]
    fn parse_core_props_all_fields() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
                           xmlns:dc="http://purl.org/dc/elements/1.1/">
          <dc:title>テストタイトル</dc:title>
          <dc:subject>テストサブジェクト</dc:subject>
          <dc:creator>テスト作成者</dc:creator>
          <cp:keywords>キーワード1</cp:keywords>
          <dc:description>テスト説明</dc:description>
        </cp:coreProperties>"#;
        let props = parse_core_props(xml).unwrap();
        assert_eq!(props.len(), 5);
        assert_eq!(
            props[0],
            ("タイトル".to_string(), "テストタイトル".to_string())
        );
        assert_eq!(
            props[1],
            ("サブジェクト".to_string(), "テストサブジェクト".to_string())
        );
        assert_eq!(props[2], ("作成者".to_string(), "テスト作成者".to_string()));
        assert_eq!(
            props[3],
            ("キーワード".to_string(), "キーワード1".to_string())
        );
        assert_eq!(props[4], ("説明".to_string(), "テスト説明".to_string()));
    }

    #[test]
    fn parse_core_props_partial_fields() {
        // title のみ存在
        let xml = r#"<coreProperties xmlns="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
                                     xmlns:dc="http://purl.org/dc/elements/1.1/">
          <dc:title>Only Title</dc:title>
        </coreProperties>"#;
        let props = parse_core_props(xml).unwrap();
        assert_eq!(props.len(), 1);
        assert_eq!(props[0].0, "タイトル");
    }

    #[test]
    fn parse_core_props_empty_value_skipped() {
        // 空の title は結果に含まれない
        let xml = r#"<coreProperties xmlns:dc="http://purl.org/dc/elements/1.1/">
          <dc:title>  </dc:title>
        </coreProperties>"#;
        let props = parse_core_props(xml).unwrap();
        assert_eq!(props.len(), 0, "空白のみの値はスキップされる");
    }

    // ─── parse_rels ─────────────────────────────────────────

    #[test]
    fn parse_rels_multiple_relationships() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
          <Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
          <Relationship Id="rId2" Target="worksheets/sheet2.xml"/>
        </Relationships>"#;
        let map = parse_rels(xml).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map["rId1"], "worksheets/sheet1.xml");
        assert_eq!(map["rId2"], "worksheets/sheet2.xml");
    }

    /// 参照先の中の改行とタブは空白 1 つにする
    #[test]
    fn parse_rels_normalizes_whitespace_in_target() {
        let xml =
            "<Relationships><Relationship Id=\"rId1\" Target=\"a\tb\r\nc.xml\"/></Relationships>";
        assert_eq!(parse_rels(xml).unwrap()["rId1"], "a b c.xml");
    }

    #[test]
    fn parse_rels_empty() {
        let xml = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#;
        let map = parse_rels(xml).unwrap();
        assert!(map.is_empty());
    }

    #[test]
    fn parse_rels_ignores_non_relationship_elements() {
        // 要素名フィルタの保証。実 .rels に他要素は現れないため入力は合成だが、
        // 「Relationship 要素だけを収集する」という契約そのものを固定する。
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
          <Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
          <Other Id="rId9" Target="should/not/appear.xml"/>
        </Relationships>"#;
        let map = parse_rels(xml).unwrap();
        assert_eq!(map.len(), 1, "Relationship 以外の要素は収集しない");
        assert_eq!(map["rId1"], "worksheets/sheet1.xml");
    }

    // ─── parse_rels: 実体参照（特性テスト）──────────────────
    // 移行前後で &amp; 等の XML 実体参照が正しく解除されることを保証する
    #[test]
    fn parse_rels_target_entity_ref_decoded() {
        // Target に &amp; を含む URL（クエリパラメータ区切り）
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
          <Relationship Id="rId1" Target="http://a.example/?x=1&amp;y=2"/>
        </Relationships>"#;
        let map = parse_rels(xml).unwrap();
        // &amp; → & が解除されて返ること
        assert_eq!(
            map.get("rId1").map(|s| s.as_str()),
            Some("http://a.example/?x=1&y=2"),
            "Target の &amp; は & に解除される（実体参照解除の現挙動を固定）"
        );
    }

    // ─── parse_custom_props ─────────────────────────────────

    /// 項目名の中の改行とタブは空白 1 つにする
    #[test]
    fn parse_custom_props_normalizes_whitespace_in_name() {
        let xml = "<Properties><property name=\"文書\t番\r\n号\"><v>1</v></property></Properties>";
        assert_eq!(
            parse_custom_props(xml).unwrap(),
            vec![("文書 番 号".to_string(), "1".to_string())]
        );
    }

    #[test]
    fn parse_custom_props_multiple_properties_type_agnostic() {
        // 実 fixture のスキーマを模した XML。型タグ (vt:lpwstr / vt:i4) を問わずテキストを抽出する
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"
                    xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
          <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="文書番号">
            <vt:lpwstr>DOC-2026-001</vt:lpwstr>
          </property>
          <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="3" name="版数">
            <vt:i4>3</vt:i4>
          </property>
        </Properties>"#;
        let props = parse_custom_props(xml).unwrap();
        assert_eq!(props.len(), 2);
        assert_eq!(
            props[0],
            ("文書番号".to_string(), "DOC-2026-001".to_string())
        );
        assert_eq!(props[1], ("版数".to_string(), "3".to_string()));
    }

    #[test]
    fn parse_custom_props_value_committed_at_property_end() {
        // 子要素が複数ある型（vt:vector）の property。値が確定するのは </property> であって
        // 内側の要素の End ではないことを固定する。
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"
                    xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
          <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="配布先">
            <vt:vector size="2" baseType="lpstr">
              <vt:lpstr>営業部</vt:lpstr>
              <vt:lpstr>開発部</vt:lpstr>
            </vt:vector>
          </property>
        </Properties>"#;
        let props = parse_custom_props(xml).unwrap();
        // 区切り文字なしで連結されるのは現挙動の固定であり、意図した仕様ではない
        assert_eq!(
            props,
            vec![("配布先".to_string(), "営業部開発部".to_string())],
            "property 単位で 1 値にまとまる（内側要素の End では確定しない）"
        );
    }

    #[test]
    fn parse_custom_props_missing_name_attribute_skipped() {
        let xml = r#"<Properties xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
          <property fmtid="{...}" pid="2"><vt:lpwstr>名前なし</vt:lpwstr></property>
        </Properties>"#;
        let props = parse_custom_props(xml).unwrap();
        assert!(
            props.is_empty(),
            "name 属性が無い property はスキップされる"
        );
    }

    #[test]
    fn parse_custom_props_empty_value_skipped() {
        let xml = r#"<Properties xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
          <property fmtid="{...}" pid="2" name="空欄"><vt:lpwstr>  </vt:lpwstr></property>
        </Properties>"#;
        let props = parse_custom_props(xml).unwrap();
        assert!(props.is_empty(), "空白のみの値はスキップされる");
    }

    // ─── parse_app_props ────────────────────────────────────

    #[test]
    fn parse_app_props_company_and_manager() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">
          <Application>Microsoft Office Word</Application>
          <Company>OfficeGrep株式会社</Company>
          <Manager>山田太郎</Manager>
          <Pages>1</Pages>
        </Properties>"#;
        let props = parse_app_props(xml).unwrap();
        assert_eq!(props.len(), 2, "Company/Manager 以外は対象外");
        assert_eq!(
            props[0],
            ("会社名".to_string(), "OfficeGrep株式会社".to_string())
        );
        assert_eq!(props[1], ("管理者".to_string(), "山田太郎".to_string()));
    }

    #[test]
    fn parse_app_props_empty_value_skipped() {
        let xml = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">
          <Company></Company>
          <Manager>担当者A</Manager>
        </Properties>"#;
        let props = parse_app_props(xml).unwrap();
        assert_eq!(props.len(), 1);
        assert_eq!(props[0].0, "管理者");
    }

    #[test]
    fn parse_app_props_neither_present() {
        let xml = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">
          <Application>Microsoft Office Excel</Application>
        </Properties>"#;
        let props = parse_app_props(xml).unwrap();
        assert!(props.is_empty());
    }
}

/// 手書きの XML ループから `run_xml_loop` への移行（振る舞い保存）の特性テスト。
/// 移行前の実装で緑にしてから、移行後も同じ出力であることを確かめる。
/// C2 で足した、実体参照とトリムの新しい振る舞いのテストも含む。
#[cfg(test)]
mod xml_loop_migration_characterization {
    use super::*;

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.to_string(), b.to_string())
    }

    #[test]
    fn labeled_props_trims_text_and_skips_blank_and_unlabeled() {
        let xml = "<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n\
              <dc:title>  Hello   World  </dc:title>\n\
              <dc:creator>\n   Alice\n  </dc:creator>\n\
              <dc:subject>    </dc:subject>\n\
              <dc:language>ja</dc:language>\n\
              <dc:description/>\n\
            </cp:coreProperties>";
        let got = parse_labeled_props(
            xml,
            &[
                ("title", "タイトル"),
                ("subject", "サブジェクト"),
                ("creator", "作成者"),
                ("description", "説明"),
            ],
        )
        .unwrap();
        assert_eq!(
            got,
            vec![pair("タイトル", "Hello   World"), pair("作成者", "Alice")]
        );
    }

    #[test]
    fn labeled_props_empty_element_does_not_open_a_label() {
        // 空要素は開始タグと同じには扱わない（`on_empty` は何もしない）。空の `<dc:description/>` が
        // ラベルを開いたままにすると、直後の無関係な要素のテキスト `ja` が「説明」として拾われる。
        let xml = "<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
              <dc:description/><dc:language>ja</dc:language>\
            </cp:coreProperties>";
        let got = parse_labeled_props(xml, &[("description", "説明")]).unwrap();
        assert_eq!(got, Vec::<(String, String)>::new());
    }

    #[test]
    fn labeled_props_any_end_tag_closes_the_label() {
        // 入れ子の子要素の終了タグでラベルが閉じる。以降のテキストは捨てられる（現状の固定）
        let xml = "<r><title><b>x</b>y</title></r>";
        let got = parse_labeled_props(xml, &[("title", "T")]).unwrap();
        assert_eq!(got, vec![pair("T", "x")]);
    }

    #[test]
    fn labeled_props_keeps_entity_references_and_surrounding_spaces() {
        // 実体参照は文字に直り、参照の前後の空白は保たれる（端の空白だけが落ちる）。
        let xml = "<r><title>A &amp; B</title><creator>R&amp;D</creator></r>";
        let got = parse_labeled_props(xml, &[("title", "T"), ("creator", "C")]).unwrap();
        assert_eq!(got, vec![pair("T", "A & B"), pair("C", "R&D")]);
    }

    #[test]
    fn labeled_props_resolves_all_five_predefined_entities() {
        let xml = "<r><title>&lt; &gt; &quot; &apos; &amp;</title></r>";
        let got = parse_labeled_props(xml, &[("title", "T")]).unwrap();
        assert_eq!(got, vec![pair("T", "< > \" ' &")]);
    }

    #[test]
    fn custom_props_collects_name_attr_and_child_text() {
        let xml = "<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/custom-properties\" xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\">\n\
              <property fmtid=\"{X}\" pid=\"2\" name=\"Project\">\n\
                <vt:lpwstr>  Alpha   Beta  </vt:lpwstr>\n\
              </property>\n\
              <property pid=\"3\"><vt:lpwstr>no name</vt:lpwstr></property>\n\
              <property pid=\"4\" name=\"Blank\"><vt:lpwstr>   </vt:lpwstr></property>\n\
              <property pid=\"5\" name=\"EmptyElem\"/>\n\
              <property pid=\"6\" name=\"A &amp; B\"><vt:lpwstr>v</vt:lpwstr></property>\n\
              <property pid=\"7\" name=\"Multi\"><vt:lpwstr>a</vt:lpwstr><vt:i4>5</vt:i4></property>\n\
            </Properties>";
        let got = parse_custom_props(xml).unwrap();
        assert_eq!(
            got,
            vec![
                pair("Project", "Alpha   Beta"),
                pair("A & B", "v"),
                pair("Multi", "a5"),
            ]
        );
    }

    #[test]
    fn custom_props_keeps_entity_references_and_surrounding_spaces() {
        // 実体参照は文字に直り、参照の前後の空白は保たれる（端の空白だけが落ちる）。
        let xml = "<Properties><property name=\"Mixed\"><vt:lpwstr>A &amp; B</vt:lpwstr></property>\
                   <property name=\"Co\"><vt:lpwstr>R&amp;D</vt:lpwstr></property></Properties>";
        let got = parse_custom_props(xml).unwrap();
        assert_eq!(got, vec![pair("Mixed", "A & B"), pair("Co", "R&D")]);
    }

    #[test]
    fn custom_props_still_concatenates_child_elements_without_separator() {
        // 旧実装（`trim_text(true)`）の振る舞いの固定: 子要素の間の空白（改行・インデント）は落ち、"ab" になる。
        let xml = "<Properties><property name=\"n\"><vt:vector><vt:lpwstr>a</vt:lpwstr>\n  <vt:lpwstr>b</vt:lpwstr></vt:vector></property></Properties>";
        let got = parse_custom_props(xml).unwrap();
        assert_eq!(got, vec![pair("n", "ab")]);
    }

    #[test]
    fn labeled_props_trims_each_run_around_empty_element() {
        // 空要素は要素境界。前後のテキストのまとまりが個別に両端トリムされ、"xy" になる
        // （旧実装の `trim_text(true)` と同じ）。
        let xml = "<r><title>x <br/> y</title></r>";
        let got = parse_labeled_props(xml, &[("title", "T")]).unwrap();
        assert_eq!(got, vec![pair("T", "xy")]);
    }

    #[test]
    fn custom_props_trims_each_run_around_empty_element() {
        let xml = "<Properties><property name=\"n\">x <br/> y</property></Properties>";
        let got = parse_custom_props(xml).unwrap();
        assert_eq!(got, vec![pair("n", "xy")]);
    }

    #[test]
    fn labeled_props_trims_text_before_a_start_tag() {
        // 開始タグも要素境界。直前のテキスト "x " の末尾が落ち、"xy" になる（旧実装と同じ）。
        let xml = "<r><title>x <b>y</b></title></r>";
        let got = parse_labeled_props(xml, &[("title", "T")]).unwrap();
        assert_eq!(got, vec![pair("T", "xy")]);
    }

    #[test]
    fn custom_props_trims_text_before_a_start_tag() {
        let xml =
            "<Properties><property name=\"n\">x <vt:lpwstr>y</vt:lpwstr></property></Properties>";
        let got = parse_custom_props(xml).unwrap();
        assert_eq!(got, vec![pair("n", "xy")]);
    }

    #[test]
    fn custom_props_keeps_ideographic_space_between_child_elements() {
        // 要素境界のトリムは ASCII の空白だけ。全角空白（U+3000）は落とさない（旧実装と同じ）。
        let xml = "<Properties><property name=\"n\"><vt:vector><vt:lpstr>営業部\u{3000}</vt:lpstr><vt:lpstr>開発部</vt:lpstr></vt:vector></property></Properties>";
        let got = parse_custom_props(xml).unwrap();
        assert_eq!(got, vec![pair("n", "営業部\u{3000}開発部")]);
    }

    #[test]
    fn labeled_props_ideographic_space_is_not_trimmed_at_element_boundaries() {
        let xml = "<r><title>x\u{3000}<br/>\u{3000}y</title></r>";
        let got = parse_labeled_props(xml, &[("title", "T")]).unwrap();
        assert_eq!(got, vec![pair("T", "x\u{3000}\u{3000}y")]);
    }

    #[test]
    fn labeled_props_final_value_is_unicode_trimmed() {
        // 端の全角空白は、`on_end` の最終値の `trim()`（Unicode）が落とす。
        let xml = "<r><title>\u{3000}x\u{3000}</title></r>";
        let got = parse_labeled_props(xml, &[("title", "T")]).unwrap();
        assert_eq!(got, vec![pair("T", "x")]);
    }

    #[test]
    fn custom_props_final_value_is_unicode_trimmed() {
        let xml = "<Properties><property name=\"n\">\u{3000}x\u{3000}</property></Properties>";
        let got = parse_custom_props(xml).unwrap();
        assert_eq!(got, vec![pair("n", "x")]);
    }

    #[test]
    fn labeled_props_comment_is_not_an_element_boundary() {
        // 旧実装（`AB`）との既知の差。コメント・PI・CDATA のイベントは `run_xml_loop` が捨てるので
        // 要素境界にならず、前後のテキストが 1 つのまとまりとして扱われ、中の空白が残る。
        let xml = "<r><title>A <!--c--> B</title></r>";
        let got = parse_labeled_props(xml, &[("title", "T")]).unwrap();
        assert_eq!(got, vec![pair("T", "A  B")]);
    }

    #[test]
    fn custom_props_resolves_all_five_predefined_entities() {
        let xml = "<Properties><property name=\"E\"><vt:lpwstr>&lt; &gt; &quot; &apos; &amp;</vt:lpwstr></property></Properties>";
        let got = parse_custom_props(xml).unwrap();
        assert_eq!(got, vec![pair("E", "< > \" ' &")]);
    }

    #[test]
    fn rels_collects_start_and_empty_relationships() {
        let xml = "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n\
              <Relationship Id=\"rId1\" Type=\"t\" Target=\"a.xml\"/>\n\
              <Relationship Id=\"rId2\" Target=\"b&amp;c.xml\">text</Relationship>\n\
              <Relationship Target=\"noid.xml\"/>\n\
              <Relationship Id=\"rId3\"/>\n\
              <Other Id=\"zz\" Target=\"ignored.xml\"/>\n\
              <Relationship Id=\"rId1\" Target=\"dup.xml\"/>\n\
            </Relationships>";
        let got = parse_rels(xml).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got["rId1"], "dup.xml"); // 同じ Id は後勝ち
        assert_eq!(got["rId2"], "b&c.xml"); // 属性値の実体参照は解決される
        assert!(got.relationship("rId3").is_none()); // Target の無い参照は残さない
    }
}

#[cfg(test)]
mod truncation_failure_tests {
    use super::*;
    use crate::xml_util::{Truncated, XmlTruncated};

    fn eof(open: usize) -> XmlTruncated {
        XmlTruncated::UnexpectedEof { open }
    }

    fn truncated(partial: Vec<u32>, cause: XmlTruncated) -> Result<Vec<u32>, Truncated<Vec<u32>>> {
        Err(Truncated { partial, cause })
    }

    #[test]
    fn absorb_passes_ok_through_without_recording() {
        let mut failures = PartFailures::default();
        let got = failures.absorb("word/document.xml", Ok(vec![1, 2]));
        assert_eq!(got, vec![1, 2]);
        assert!(failures.into_warnings().is_empty());
    }

    #[test]
    fn absorb_err_records_reason_and_returns_partial() {
        let mut failures = PartFailures::default();
        let got = failures.absorb("word/document.xml", truncated(vec![7, 8], eof(2)));
        assert_eq!(got, vec![7, 8]);
        assert_eq!(
            failures.into_warnings(),
            vec![
                "ファイルの一部を読めませんでした（word/document.xml: XML が途中で壊れています（2 個の要素が閉じられないまま終わっています））。読めた部分だけを検索しました"
                    .to_string()
            ]
        );
    }

    #[test]
    fn absorb_malformed_reason_includes_position_and_message() {
        let mut failures = PartFailures::default();
        let cause = XmlTruncated::Malformed {
            pos: 12,
            message: "boom".to_string(),
        };
        let _ = failures.absorb("xl/worksheets/sheet1.xml", truncated(vec![], cause));
        let warnings = failures.into_warnings();
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains(
                "xl/worksheets/sheet1.xml: XML が途中で壊れています（12 バイト目で XML の構文エラー: boom）"
            ),
            "{warnings:?}"
        );
    }

    #[test]
    fn absorb_same_part_twice_is_one_entry() {
        let mut failures = PartFailures::default();
        let _ = failures.absorb("a.xml", truncated(vec![], eof(1)));
        let _ = failures.absorb("a.xml", truncated(vec![], eof(1)));
        let warnings = failures.into_warnings();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].matches("a.xml").count(), 1, "{warnings:?}");
    }

    #[test]
    fn absorb_records_distinct_parts_in_name_order() {
        let mut failures = PartFailures::default();
        let _ = failures.absorb("b.xml", truncated(vec![], eof(1)));
        let _ = failures.absorb("a.xml", truncated(vec![], eof(1)));
        let warnings = failures.into_warnings();
        assert_eq!(warnings.len(), 1);
        let a = warnings[0].find("a.xml").expect("a.xml");
        let b = warnings[0].find("b.xml").expect("b.xml");
        assert!(a < b, "{warnings:?}");
    }

    #[test]
    fn shorten_middle_keeps_both_ends_within_the_limit() {
        let s = |v: &str| v.to_string();
        assert_eq!(shorten_middle(s("あいうえお"), 5), "あいうえお");
        assert_eq!(shorten_middle(s("あいうえおか"), 5), "あい…おか");
        assert_eq!(shorten_middle(s("abcdefg"), 6), "abc…fg");
        assert_eq!(shorten_middle(s(""), 5), "");
    }

    #[test]
    fn read_parts_allows_one_read_per_role_and_reports_the_rest_once() {
        let mut parts = ReadParts::default();
        let mut failures = PartFailures::default();
        assert!(parts.is_first("グラフ", "xl/a.xml", &mut failures));
        assert!(parts.is_first("図形", "xl/a.xml", &mut failures));
        assert!(parts.is_first("グラフ", "xl/b.xml", &mut failures));
        assert!(failures.by_part.is_empty());
        for _ in 0..3 {
            assert!(!parts.is_first("グラフ", "xl/a.xml", &mut failures));
        }
        // 読めなかったことを記録済みのパートには、重ねて通知しない
        failures.record("xl/c.xml", "読めない".to_string());
        assert!(parts.is_first("グラフ", "xl/c.xml", &mut failures));
        assert!(!parts.is_first("グラフ", "xl/c.xml", &mut failures));
        // 同じパートの別の失敗（XML の打ち切りなど）を上書きしない
        let _ = failures.absorb("xl/a.xml", truncated(vec![], eof(1)));
        assert_eq!(failures.by_part.len(), 3, "{:?}", failures.by_part);
        assert_eq!(
            failures.by_part["xl/a.xml が複数の箇所からグラフとして参照されているため、2 回目以降は読みませんでした"],
            "xl/a.xml が複数の箇所からグラフとして参照されているため、2 回目以降は読みませんでした"
        );
    }

    #[test]
    fn recorded_reasons_and_keys_are_bounded() {
        let long = "あ".repeat(10_000);
        let mut failures = PartFailures::default();
        failures.record(&long, format!("シート「{long}」の参照先がありません"));
        let _ = failures.absorb(&format!("{long}.xml"), truncated(vec![], eof(1)));
        failures.record_with(|| format!("{long} の参照先が長すぎます"));
        for (key, reason) in &failures.by_part {
            assert!(key.chars().count() <= MAX_REASON_CHARS + 20, "{key}");
            assert_eq!(reason.chars().count(), MAX_REASON_CHARS);
        }
        let warning = only_warning(failures);
        for end in [
            "」の参照先がありません",
            "XML が途中で壊れています（1 個の要素が閉じられないまま終わっています）",
            " の参照先が長すぎます",
        ] {
            assert!(warning.contains(end), "{warning}");
        }
    }

    #[test]
    fn long_keys_that_differ_only_in_the_middle_are_separate_entries() {
        let key = |c: &str| format!("{}{c}{}", "a".repeat(5_000), "a".repeat(5_000));
        let mut failures = PartFailures::default();
        failures.record(&key("x"), "理由x".into());
        failures.record(&key("y"), "理由y".into());
        failures.record(&key("x"), "理由x".into());
        assert_eq!(failures.by_part.len(), 2);
    }

    /// `n` 件の別々のパートを記録した [`PartFailures`]
    fn recorded(n: usize) -> PartFailures {
        let mut failures = PartFailures::default();
        for i in 0..n {
            failures.record(&format!("{i:03}"), format!("理由{i:03}"));
        }
        failures
    }

    fn only_warning(failures: PartFailures) -> String {
        let warnings = failures.into_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        warnings[0].clone()
    }

    fn five_reasons_and(rest: &str) -> String {
        format!(
            "ファイルの一部を読めませんでした（理由000、理由001、理由002、理由003、理由004、{rest}）。読めた部分だけを検索しました"
        )
    }

    #[test]
    fn warning_counts_exactly_up_to_the_recording_limit() {
        assert_eq!(only_warning(recorded(100)), five_reasons_and("ほか 95 件"));
    }

    #[test]
    fn reasons_beyond_the_recording_limit_are_only_counted() {
        assert_eq!(
            only_warning(recorded(101)),
            five_reasons_and("ほか 96 件以上")
        );
        // 保持しているキーの上書きは、件数に数えない
        let mut failures = recorded(99);
        failures.record_with(|| "理由999".to_string());
        failures.record("000", "理由000".to_string());
        failures.record_with(|| "理由999".to_string());
        assert_eq!(only_warning(failures), five_reasons_and("ほか 95 件"));
        // 上限を超えた分は保持しないので、名前順で先になるキーも表示されない
        let mut failures = recorded(100);
        failures.record("!", "理由!".to_string());
        assert_eq!(only_warning(failures), five_reasons_and("ほか 96 件以上"));
    }

    #[test]
    fn absorb_and_read_obey_the_recording_limit() {
        let mut failures = recorded(100);
        let _ = failures.absorb("!", truncated(vec![], eof(1)));
        assert_eq!(only_warning(failures), five_reasons_and("ほか 96 件以上"));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file("!", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, &[0xff]).unwrap();
        zip.finish().unwrap();
        let mut zf =
            Archive::new(zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap());
        let mut failures = recorded(100);
        assert_eq!(failures.read(&mut zf, "!"), None);
        assert_eq!(only_warning(failures), five_reasons_and("ほか 96 件以上"));
    }

    #[test]
    fn reasons_are_not_built_once_the_limit_is_exceeded() {
        let mut failures = recorded(101);
        failures.record_with(|| unreachable!("上限を超えた後は理由を作らない"));
        assert_eq!(only_warning(failures), five_reasons_and("ほか 96 件以上"));
    }

    #[test]
    fn parse_rels_skips_relationships_without_a_target() {
        let rels = parse_rels(
            r#"<Relationships><Relationship Id="a" Target="x"/><Relationship Id="a" Target=""/><Relationship Id="b"/></Relationships>"#,
        )
        .unwrap();
        assert_eq!(rels.iter().count(), 1);
        assert_eq!(rels.len(), 1);
        assert_eq!(rels.get("a").map(String::as_str), Some("x"));
    }

    #[test]
    fn require_passes_ok_through() {
        assert_eq!(require("xl/styles.xml", Ok(vec![1u32])), Ok(vec![1]));
    }

    #[test]
    fn require_err_is_a_string_with_part_and_cause() {
        let r = require("xl/styles.xml", truncated(vec![1], eof(2)));
        assert_eq!(
            r,
            Err(
                "xl/styles.xml が壊れています（2 個の要素が閉じられないまま終わっています）"
                    .to_string()
            )
        );
    }
}

#[cfg(test)]
mod doc_props_truncation_tests {
    use super::*;
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};

    const CORE: &str = r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>TitleOK</dc:title><dc:creator>Alice</dc:creator></cp:coreProperties>"#;
    /// `CORE` から終了タグを落とした、途中で切れた core.xml（`title` は閉じている）
    const CORE_CUT: &str = r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>TitleOK</dc:title><dc:creator>Alice</dc:creator>"#;
    const APP: &str = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Company>CompanyOK</Company><Manager>Bob</Manager></Properties>"#;
    const APP_CUT: &str = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Company>CompanyOK</Company><Manager>Bob</Manager>"#;
    const CUSTOM: &str = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"><property name="Dept"><lpwstr>SalesOK</lpwstr></property></Properties>"#;
    const CUSTOM_CUT: &str = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"><property name="Dept"><lpwstr>SalesOK</lpwstr></property>"#;

    fn run(parts: &[(&str, &str)]) -> (Vec<(String, String)>, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.zip");
        let mut zip = ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (name, body) in parts {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let mut zf =
            Archive::new(zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap());
        let mut failures = PartFailures::default();
        let props = read_doc_props(&mut zf, &mut failures);
        (props, failures.into_warnings())
    }

    fn pair(label: &str, value: &str) -> (String, String) {
        (label.to_string(), value.to_string())
    }

    #[test]
    fn well_formed_doc_props_have_no_warnings() {
        let (props, warnings) = run(&[
            ("docProps/core.xml", CORE),
            ("docProps/custom.xml", CUSTOM),
            ("docProps/app.xml", APP),
        ]);
        assert_eq!(
            props,
            vec![
                pair("タイトル", "TitleOK"),
                pair("作成者", "Alice"),
                pair("Dept", "SalesOK"),
                pair("会社名", "CompanyOK"),
                pair("管理者", "Bob"),
            ]
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn truncated_core_xml_warns_and_keeps_the_values_before_the_cut() {
        let (props, warnings) = run(&[("docProps/core.xml", CORE_CUT)]);
        assert_eq!(
            props,
            vec![pair("タイトル", "TitleOK"), pair("作成者", "Alice")]
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("docProps/core.xml")
                && warnings[0].contains("XML が途中で壊れています"),
            "{warnings:?}"
        );
    }

    #[test]
    fn truncated_app_xml_warns_and_keeps_the_values_before_the_cut() {
        let (props, warnings) = run(&[("docProps/app.xml", APP_CUT)]);
        assert_eq!(
            props,
            vec![pair("会社名", "CompanyOK"), pair("管理者", "Bob")]
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("docProps/app.xml")
                && warnings[0].contains("XML が途中で壊れています"),
            "{warnings:?}"
        );
    }

    #[test]
    fn truncated_custom_xml_warns_and_keeps_the_values_before_the_cut() {
        let (props, warnings) = run(&[("docProps/custom.xml", CUSTOM_CUT)]);
        assert_eq!(props, vec![pair("Dept", "SalesOK")]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("docProps/custom.xml")
                && warnings[0].contains("XML が途中で壊れています"),
            "{warnings:?}"
        );
    }

    #[test]
    fn parse_rels_well_formed_is_ok() {
        let xml = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Target="a.xml"/><Relationship Id="rId2" Target="b.xml"/></Relationships>"#;
        let map = parse_rels(xml).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map["rId1"], "a.xml");
        assert_eq!(map["rId2"], "b.xml");
    }

    #[test]
    fn parse_rels_truncated_keeps_the_entries_before_the_cut() {
        let xml = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Target="a.xml"/><Relationship Id="rId2" Target="b.xml"/>"#;
        let t = parse_rels(xml).unwrap_err();
        assert_eq!(t.partial.len(), 2, "{:?}", t.partial);
        assert_eq!(t.partial["rId1"], "a.xml");
        assert_eq!(t.partial["rId2"], "b.xml");
        assert!(
            matches!(
                t.cause,
                crate::xml_util::XmlTruncated::UnexpectedEof { open: 1 }
            ),
            "{:?}",
            t.cause
        );
    }
}

/// 1 ファイルで展開する量の合計の上限（S-23）。
#[cfg(test)]
mod total_limit_tests {
    use super::*;
    use crate::hits::testing::write_zip;

    fn open(dir: &std::path::Path, parts: &[(&str, &str)], total_limit: u64) -> Archive {
        let path = dir.join("t.zip");
        write_zip(&path, parts);
        let zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        Archive::with_total_limit(zip, total_limit)
    }

    fn remaining(expanded: u64, compressed: u64) -> Remaining {
        Remaining {
            expanded,
            compressed,
        }
    }

    fn over(name: &str) -> Result<Option<String>, String> {
        Err(format!(
            "{name} を読むと、展開後の合計が 1 ファイルの上限（512MB）を超えます"
        ))
    }

    fn ok(body: &str) -> Result<Option<String>, String> {
        Ok(Some(body.to_string()))
    }

    #[test]
    fn a_part_that_exactly_fills_the_total_limit_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut zf = open(dir.path(), &[("a", "1234"), ("b", "567")], 7);
        assert_eq!(read_zip_entry_result(&mut zf, "a"), ok("1234"));
        assert_eq!(read_zip_entry_result(&mut zf, "b"), ok("567"));
    }

    #[test]
    fn a_part_one_byte_over_the_total_limit_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut zf = open(dir.path(), &[("a", "1234"), ("b", "567")], 6);
        assert_eq!(read_zip_entry_result(&mut zf, "a"), ok("1234"));
        assert_eq!(read_zip_entry_result(&mut zf, "b"), over("b"));
    }

    #[test]
    fn a_smaller_part_is_still_read_after_a_refused_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut zf = open(dir.path(), &[("big", "123456"), ("small", "12345")], 5);
        assert_eq!(read_zip_entry_result(&mut zf, "big"), over("big"));
        assert_eq!(read_zip_entry_result(&mut zf, "small"), ok("12345"));
    }

    #[test]
    fn a_part_refused_by_the_entry_limit_is_not_counted() {
        let dir = tempfile::tempdir().unwrap();
        let mut zf = open(dir.path(), &[("big", "123456")], 0);
        let mut remaining = remaining(5, 100);
        // 1 パートの上限と合計の上限の両方を超えるときは、1 パートの上限（S-2）を先に見る
        let refused = read_entry(&mut zf.zip, "big", 4, &mut remaining).unwrap_err();
        assert!(refused.contains("サイズ制限を超えています"), "{refused}");
        assert_eq!(remaining, self::remaining(5, 100));
        let mut remaining = self::remaining(100, 100);
        assert!(read_entry(&mut zf.zip, "big", 4, &mut remaining).is_err());
        assert_eq!(remaining, self::remaining(100, 100));
    }

    #[test]
    fn a_missing_part_is_not_counted() {
        let dir = tempfile::tempdir().unwrap();
        let mut zf = open(dir.path(), &[("a", "1234")], 4);
        assert_eq!(read_zip_entry_result(&mut zf, "none"), Ok(None));
        assert_eq!(read_zip_entry_result(&mut zf, "a"), ok("1234"));
    }

    #[test]
    fn reading_the_same_part_again_is_counted_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut zf = open(dir.path(), &[("a", "1234")], 8);
        assert_eq!(read_zip_entry_result(&mut zf, "a"), ok("1234"));
        assert_eq!(read_zip_entry_result(&mut zf, "a"), ok("1234"));
        assert_eq!(read_zip_entry_result(&mut zf, "a"), over("a"));
    }

    #[test]
    fn every_name_that_points_at_the_same_data_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file("a", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, b"1234").unwrap();
        zip.shallow_copy_file("a", "b").unwrap();
        zip.shallow_copy_file("a", "c").unwrap();
        zip.finish().unwrap();
        let zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let mut zf = Archive::with_total_limit(zip, 8);
        assert_eq!(read_zip_entry_result(&mut zf, "a"), ok("1234"));
        assert_eq!(read_zip_entry_result(&mut zf, "b"), ok("1234"));
        assert_eq!(read_zip_entry_result(&mut zf, "c"), over("c"));
    }

    /// 中身が 1 つで、圧縮方式を指定した ZIP
    fn single(
        dir: &std::path::Path,
        body: &[u8],
        method: zip::CompressionMethod,
    ) -> zip::ZipArchive<std::fs::File> {
        let path = dir.join("t.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default().compression_method(method);
        zip.start_file("a", options).unwrap();
        std::io::Write::write_all(&mut zip, body).unwrap();
        zip.finish().unwrap();
        zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap()
    }

    #[test]
    fn compressed_data_is_counted_separately_from_the_expanded_size() {
        let dir = tempfile::tempdir().unwrap();
        // 無圧縮なので、圧縮されたデータも 4 バイト
        let mut zip = single(dir.path(), b"1234", zip::CompressionMethod::Stored);
        let mut left = remaining(100, 8);
        for after in [remaining(96, 4), remaining(92, 0)] {
            assert_eq!(read_entry(&mut zip, "a", 100, &mut left), ok("1234"));
            assert_eq!(left, after);
        }
        assert_eq!(
            read_entry(&mut zip, "a", 100, &mut left),
            Err(
                "a を読むと、圧縮されたデータの合計が 1 ファイルの上限（512MB）を超えます"
                    .to_string()
            )
        );
        assert_eq!(left, remaining(92, 0), "断ったパートは、どちらにも数えない");
    }

    #[test]
    fn only_stored_and_deflated_parts_are_read() {
        let dir = tempfile::tempdir().unwrap();
        for method in [
            zip::CompressionMethod::Stored,
            zip::CompressionMethod::Deflated,
        ] {
            let mut zip = single(dir.path(), b"1234", method);
            let mut left = remaining(100, 100);
            assert_eq!(read_entry(&mut zip, "a", 100, &mut left), ok("1234"));
        }
        let mut zip = single(dir.path(), b"1234", zip::CompressionMethod::Bzip2);
        let mut left = remaining(100, 100);
        assert_eq!(
            read_entry(&mut zip, "a", 100, &mut left),
            Err("a は対応していない圧縮方式（Bzip2）です".to_string())
        );
        assert_eq!(left, remaining(100, 100));
    }

    #[test]
    fn the_test_seam_reads_without_a_total_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut zip = single(dir.path(), b"1234", zip::CompressionMethod::Stored);
        let mut read = |limit| read_zip_entry_result_with_limit(&mut zip, "a", limit);
        assert_eq!(read(4), ok("1234"));
        assert!(read(3).is_err());
    }

    /// 入口の関数が、本物の上限を渡していること
    #[test]
    fn a_new_archive_uses_the_real_limit() {
        let dir = tempfile::tempdir().unwrap();
        let zf = Archive::new(single(dir.path(), b"1234", zip::CompressionMethod::Stored));
        assert_eq!(zf.remaining, remaining(512 << 20, 512 << 20));
    }

    /// 名前の中の `#` を、ZIP を書いた後で 0x82（CP437 の `é`）に置き換えた ZIP。
    /// UTF-8 として読めなくなるので、`zip` クレートは名前を CP437 として復号する
    fn open_with_cp437_names(dir: &std::path::Path, parts: &[(&str, &str)]) -> Archive {
        let path = dir.join("cp437.zip");
        write_zip(&path, parts);
        let mut bytes = std::fs::read(&path).unwrap();
        for (name, _) in parts.iter().filter(|(name, _)| name.contains('#')) {
            let mut replaced = 0;
            for at in 0..bytes.len() - name.len() {
                if bytes[at..].starts_with(name.as_bytes()) {
                    bytes[at + name.find('#').unwrap()] = 0x82;
                    replaced += 1;
                }
            }
            assert_eq!(replaced, 2, "ローカルヘッダーと目次の 2 か所");
        }
        std::fs::write(&path, bytes).unwrap();
        Archive::new(zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap())
    }

    #[test]
    fn a_part_is_found_by_its_decoded_name() {
        let dir = tempfile::tempdir().unwrap();
        let mut zf = open_with_cp437_names(dir.path(), &[("a", "1"), ("x1#", "2"), ("#b", "3")]);
        assert_eq!(zf.names(), ["a", "x1é", "éb"]);
        assert_eq!(read_zip_entry_result(&mut zf, "a"), ok("1"));
        assert_eq!(read_zip_entry_result(&mut zf, "x1é"), ok("2"));
        assert_eq!(read_zip_entry_result(&mut zf, "éb"), ok("3"));
        assert_eq!(read_zip_entry_result(&mut zf, "x1#"), Ok(None));
    }

    #[test]
    fn a_raw_name_takes_precedence_over_a_decoded_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut zf = open_with_cp437_names(dir.path(), &[("x1#", "cp437"), ("x1é", "utf8")]);
        assert_eq!(read_zip_entry_result(&mut zf, "x1é"), ok("utf8"));
    }

    /// 名前ごとに全項目を調べると、項目の数の 2 乗の時間がかかる
    /// （6 万項目の pptx で約 35 秒かかった）
    #[test]
    fn looking_up_names_does_not_scan_every_entry() {
        const ENTRIES: usize = 20_000;
        let dir = tempfile::tempdir().unwrap();
        let names: Vec<String> = (0..ENTRIES).map(|i| format!("ppt/slides/{i}")).collect();
        let parts: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "")).collect();
        let mut zf = open(dir.path(), &parts, 0);
        let started = std::time::Instant::now();
        for i in 0..ENTRIES * 3 {
            assert_eq!(
                read_zip_entry_result(&mut zf, &format!("none/{i}")),
                Ok(None)
            );
        }
        let elapsed = started.elapsed();
        assert!(elapsed.as_secs() < 5, "{elapsed:?}");
    }

    #[test]
    fn a_refused_part_is_recorded_as_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let mut zf = open(dir.path(), &[("a", "1234")], 3);
        let mut failures = PartFailures::default();
        assert_eq!(failures.read(&mut zf, "a"), None);
        let warnings = failures.into_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("1 ファイルの上限"), "{warnings:?}");
    }
}
