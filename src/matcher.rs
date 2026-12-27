use regex::{Regex, RegexBuilder};
use std::borrow::Cow;
use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfkc_quick};

/// パターン正規化用（NFKC）。
/// カタカナは半角→全角方向で統一される。
/// テキスト側も同じ NFKC で正規化するため双方向マッチが成立する。
pub fn normalize_pattern(s: &str) -> String {
    s.chars().nfkc().collect()
}

/// 本文を照合用に正規化する（文字列全体への NFKC。`normalize_pattern` と同じ結果）。
///
/// 正規化しても変わらない本文は借用のまま返し、確保しない。ASCII と、NFKC の Quick Check
/// （Unicode UAX #15）で「正規化済み」と分かる文字列が当たる。
fn normalize_text(s: &str) -> Cow<'_, str> {
    if s.is_ascii() || is_nfkc_quick(s.chars()) == IsNormalized::Yes {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(s.nfkc().collect())
    }
}

/// 元テキストを「一緒に正規化しないと結果が変わる文字のまとまり」に区切り、前から順に返す。
///
/// まとまりになるのは、結合文字・半角濁点など（NFKD の先頭が非スターター）と、前の文字と
/// 合成されるスターター（ハングル字母など）。まとまりごとの NFKC をつなぐと、文字列全体への
/// NFKC と一致する。返すのは、元テキストでの長さと、正規化後の長さ（どちらもバイト）。
struct Clusters<'a> {
    rest: &'a str,
    /// 区切っている途中のまとまりのうち、`rest` の先頭から `done` バイトまでの NFKC。
    /// 1 文字ごとの確保を避けて使い回す
    norm: String,
    done: usize,
}

impl<'a> Clusters<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            rest: text,
            norm: String::new(),
            done: 0,
        }
    }

    /// `norm` を、`rest` の先頭から `end` バイトまでの NFKC にする。
    ///
    /// まとまりが続くのは、`norm` の最後の文字がスターターで、次の文字と合成されるときだけ。
    /// それより前の文字は変わらないので、最後の文字と、加わった文字だけを正規化する。
    /// 毎回まとまり全体を計算し直すと、合成が続く文字（U+16D67 の後ろに並べた U+16D68 など）で
    /// 長さの 2 乗の時間がかかる。
    fn normalize_up_to(&mut self, end: usize) {
        let added = &self.rest[self.done..end];
        if added.is_empty() {
            return;
        }
        let last = self.norm.pop();
        if last.is_none() && added.is_ascii() {
            self.norm.push_str(added);
        } else {
            self.norm
                .extend(last.into_iter().chain(added.chars()).nfkc());
        }
        self.done = end;
    }
}

impl Iterator for Clusters<'_> {
    type Item = (usize, usize);

    fn next(&mut self) -> Option<(usize, usize)> {
        let rest = self.rest;
        let mut end = rest.chars().next()?.len_utf8();
        self.norm.clear();
        self.done = 0;
        // まとまりの NFKC は、スターターが来て「確定するか」を決めるときにだけ計算する。
        // 非スターターのたびに計算し直すと、結合文字が k 個続く入力で O(k²) になる
        for c in rest[end..].chars() {
            // ASCII はスターターで、前の文字と合成されることもない
            if c.is_ascii() {
                break;
            }
            let first = std::iter::once(c).nfkd().next().unwrap_or(c);
            if !is_non_starter(first) {
                self.normalize_up_to(end);
                let last = self.norm.chars().next_back();
                if !last.is_some_and(|last| composes_with(last, first)) {
                    break;
                }
            }
            end += c.len_utf8();
        }
        self.normalize_up_to(end);
        self.rest = &rest[end..];
        Some((end, self.norm.len()))
    }
}

/// 正規化後の位置を、元テキストの位置に戻す（どちらもバイト）。
///
/// 全文字ぶんの対応表は作らず、問い合わせに合わせて元テキストを前から 1 回だけたどる。
/// 対応表は本文の何倍ものメモリを使い、細工した文書でアプリが異常終了していた
/// （`ARCHITECTURE.md` DP-SEARCH-1「位置の戻し方」）。そのため、問い合わせる位置は
/// 前回以上でなければならない（`start(s)`、`end(e)` を一致の順に呼べば満たす）。
struct Locator<'a> {
    /// `None` は、正規化で何も変わらない（位置がそのまま同じ）とき
    clusters: Option<Clusters<'a>>,
    /// いま見ているまとまりの範囲。末尾まで進んだ後は、末尾の空の範囲
    norm: std::ops::Range<usize>,
    orig: std::ops::Range<usize>,
}

impl<'a> Locator<'a> {
    fn new(text: &'a str, ignore_width: bool) -> Self {
        let mut locator = Self {
            clusters: (ignore_width && !text.is_ascii()).then(|| Clusters::new(text)),
            norm: 0..0,
            orig: 0..0,
        };
        locator.advance();
        locator
    }

    /// 次のまとまりへ進む。末尾にいるときは `false`。
    fn advance(&mut self) -> bool {
        let next = self.clusters.as_mut().and_then(Iterator::next);
        let (orig_len, norm_len) = next.unwrap_or((0, 0));
        self.orig = self.orig.end..self.orig.end + orig_len;
        self.norm = self.norm.end..self.norm.end + norm_len;
        next.is_some()
    }

    /// 正規化後の位置 `pos` から始まる一致の、元テキストでの開始位置。
    /// まとまりの途中なら、まとまりの先頭まで広げる。
    fn start(&mut self, pos: usize) -> usize {
        if self.clusters.is_none() {
            return pos;
        }
        while self.norm.end <= pos && self.advance() {}
        self.orig.start
    }

    /// 正規化後の位置 `pos`（排他）で終わる一致の、元テキストでの終了位置。
    ///
    /// まとまりの途中で終わる一致（`à` + U+0301 の `à`、`㍻` → `平成` の `平`）は、まとまりの
    /// 終わりまで広げる。先頭に戻すと、印が空になったり短くなったりする。
    fn end(&mut self, pos: usize) -> usize {
        if self.clusters.is_none() {
            return pos;
        }
        while self.norm.end < pos && self.advance() {}
        if pos <= self.norm.start {
            self.orig.start
        } else {
            self.orig.end
        }
    }
}

/// NFKD の先頭の文字 `first` が非スターターか（結合文字、U+3099 に分解される半角濁点など）。
/// 非スターターは前の文字と並べ替え・合成されるので、必ず直前のまとまりに付ける。
///
/// 余分にまとめても正規化結果は変わらない（位置の対応が粗くなるだけ）。
/// まとめ損ねると文字列全体の NFKC と食い違うので、迷う場合はまとめる側に倒す。
fn is_non_starter(first: char) -> bool {
    unicode_normalization::char::canonical_combining_class(first) != 0
}

/// NFKD の先頭がスターター `first` である文字が、直前のまとまりの正規化後の最後の文字
/// `last` と合成されるか（ハングル字母など）。スターターの前に非スターターがあると
/// 合成は遮られるので、直前の 1 文字だけを見ればよい。
fn composes_with(last: char, first: char) -> bool {
    unicode_normalization::char::compose(last, first).is_some()
}

/// 結果行のテキストを、パーサー側の照合（`highlight_match_from`）と同じ正規化で
/// 「後判定用」に整える。戻り値に対して各パターンの `is_match` を呼ぶ。
///
/// `ignore_width` のときは `normalize_text` で正規化する（パーサー側と同じ関数を通すことで
/// 判定を揃える。詳細: `ARCHITECTURE.md` DP-SEARCH-1）。`ignore_width` でないときと、
/// 正規化しても変わらないときは、借用のまま返す。
///
/// 正規化は 1 行につき 1 回で済ませ、N 語の後判定・M 本の除外パターンは
/// 同じ戻り値に対して照合する（語ごとに正規化し直すと行あたり N 回のコピーになる）。
pub fn normalize_for_match(text: &str, ignore_width: bool) -> Cow<'_, str> {
    if ignore_width {
        normalize_text(text)
    } else {
        Cow::Borrowed(text)
    }
}

/// パターン長バリデーション + 全角正規化を行い、処理済みパターン文字列を返す
fn prepare_pattern(pattern: &str, ignore_width: bool) -> Result<String, regex::Error> {
    // S-4: バイト数ではなく文字数で数える（仕様とメッセージが「文字」。バイト数だと日本語
    // 334 文字で止まっていた）。コンパイル後の肥大化は compile_regex の size_limit で止める
    if pattern.chars().count() > 1000 {
        return Err(regex::Error::Syntax(
            "パターンが長すぎます（最大 1000 文字）".into(),
        ));
    }
    Ok(if ignore_width {
        normalize_pattern(pattern)
    } else {
        pattern.to_string()
    })
}

/// 正規化済みパターン文字列から Regex をコンパイルする
fn compile_regex(pat: &str, case_sensitive: bool) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pat)
        .case_insensitive(!case_sensitive)
        .size_limit(10 * 1024 * 1024) // コンパイル後の正規表現の大きさ最大 10 MB（DFA のキャッシュの上限ではない）
        .build()
}

/// 検索用正規表現を構築する
pub fn build_pattern(
    pattern: &str,
    use_regex: bool,
    case_sensitive: bool,
    ignore_width: bool,
) -> Result<Regex, regex::Error> {
    let pat = prepare_pattern(pattern, ignore_width)?;
    let pat = if use_regex { pat } else { regex::escape(&pat) };
    compile_regex(&pat, case_sensitive)
}

/// `raw` を `;` 区切りで複数の検索語に分割する。
///
/// 検索パターン欄・除外パターン欄・ファイル除外パターン欄の3欄が共有する分割規則
/// （1箇所に集約することで記法を揃える）。
///
/// - `raw` が `;` を一切含まない場合、`raw` そのものを1語として返す（前後スペースは
///   無加工で保持する。`crates/gui/src/app.rs` の「生入力をそのまま格納」の契約）。
/// - `raw` が `;` を含む場合（エスケープされた `\;` のみの場合も含む）は分割経路に入る:
///   `\;`（バックスラッシュ+セミコロンの2文字並びのみ特殊扱い。`\\` 等の一般的な
///   エスケープ規則は導入しない）は区切りとして扱わず、それ以外の `;` だけで分割する。
///   各パートは `trim()` し、空パートは除去する。
/// - 分割後の各語について `\;` を `;` にアンエスケープしてから返す
///   （`build_pattern` が内部で `regex::escape` するため、ここで `;` を素の文字に
///   戻しておけばリテラル検索できる）。
/// - `use_regex=true`（正規表現モード）では分割せず、`raw` を無加工（trim なし）で
///   1語として返す。`;` は正規表現の一部としてそのまま regex クレートに渡る
///   （`ARCHITECTURE.md` DP-SEARCH-1）。
///
/// 非正規表現モードで全パートが空（例: 入力 `;` や ` ; `）の場合は空の `Vec` を返す。
/// 呼び出し側でエラー扱いにすること。
pub fn split_search_terms(raw: &str, use_regex: bool) -> Vec<String> {
    if use_regex {
        return vec![raw.to_string()];
    }
    if !raw.contains(';') {
        return vec![raw.to_string()];
    }
    split_and_normalize_terms(raw)
}

/// 除外パターン欄・ファイル除外パターン欄用の分割。
///
/// 検索パターン欄（`split_search_terms`）と違い、この2欄には「前後スペースを
/// 無加工で保持する」契約が無く、`;` が無くても常に trim・空パート除去を行う
/// （従来の `raw.split(';').map(str::trim).filter(...)` と同じ挙動）。
/// 非正規表現モードでは `\;` エスケープ規則を検索パターン欄と共有する
/// （`split_and_normalize_terms`、DP-SEARCH-1）。正規表現モード（`use_regex=true`）では
/// 分割せず、trim した全体を1語として返す（trim 後が空なら空の `Vec`）。
/// 空文字列 `raw` に対しては空の `Vec` を返す
/// （「フィルタなし」を意味する。`split_search_terms` のように `raw` をそのまま
/// 1語として返すと、既定値の空文字列が「空文字列にマッチする語」に化けてしまう）。
pub fn split_filter_terms(raw: &str, use_regex: bool) -> Vec<String> {
    if use_regex {
        let t = raw.trim();
        return if t.is_empty() {
            Vec::new()
        } else {
            vec![t.to_string()]
        };
    }
    split_and_normalize_terms(raw)
}

/// `split_search_terms` / `split_filter_terms`（非正規表現モード）共通の分割本体。
///
/// "エスケープされていない `;`"（直前が `\` でない `;`）だけで分割し、各パートを
/// trim・空パート除去したうえで `\;` を `;` にアンエスケープする
/// （`build_pattern` が内部で `regex::escape` するため、ここで `;` を素の文字に
/// 戻しておけばリテラル検索できる）。正規表現モードはこの関数に到達しない。
fn split_and_normalize_terms(raw: &str) -> Vec<String> {
    let bytes = raw.as_bytes();
    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0usize;
    for i in 0..bytes.len() {
        if bytes[i] == b';' && (i == 0 || bytes[i - 1] != b'\\') {
            parts.push(&raw[start..i]);
            start = i + 1;
        }
    }
    parts.push(&raw[start..]);

    parts
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.replace("\\;", ";"))
        .collect()
}

/// 複数パターン（`;` 区切りで分割済み）を 1 本の正規表現に結合する。
///
/// `file_not_contains`（ファイルレベル除外）用。各パターンは `build_pattern` と
/// 同じ正規化（NFKC）・エスケープ・フラグ（`case_sensitive`）で個別に検証してから
/// （エラー文言の帰属を保つため）、検証済みの `Regex::as_str()`（正規化・エスケープ後の
/// 文字列。ビルダーのフラグでは書き換わらない）を `(?:pat1)|(?:pat2)|...` の形で
/// 結合し、`compile_regex` のコンパイル後サイズ上限（S-4）を結合後の 1 本に対して適用する。
/// 個別バリデーション時のパターン長上限（1000文字/パターン）は結合前に既に
/// 適用済みなので、結合文字列を再度 `prepare_pattern` に通してはならない
/// （N パターンで人為的に上限超過するのを防ぐ）。
///
/// `patterns` が空の場合は呼び出し側で判定すること（この関数は空スライスを渡さない前提）。
pub fn build_combined_pattern(
    patterns: &[&str],
    use_regex: bool,
    case_sensitive: bool,
    ignore_width: bool,
) -> Result<Regex, regex::Error> {
    build_combined_pattern_with(patterns, case_sensitive, |pat| {
        build_pattern(pat, use_regex, case_sensitive, ignore_width)
    })
}

/// `build_combined_pattern` の PDF fuzzy 版。各パートを `build_pattern` ではなく
/// `build_fuzzy_pdf_pattern` で構築してから結合する。
///
/// PDF 単語分割緩和（`pdf_fuzzy_whitespace`）が有効なとき、`file_not_contains` の
/// 生パターン（`;` 区切りで分割済み、まだエスケープされていない元の文字列）を直接
/// 渡す必要がある。`build_combined_pattern` が返す結合後の正規表現の `as_str()` は
/// 既にエスケープ・`(?:...)|(?:...)` 結合済みの文字列であり、これを
/// `build_fuzzy_pdf_pattern`（文字ごとに再エスケープして `\s*` を挿む）に通すと
/// 二重エスケープや `(?:` `)` の文字間分割で壊れるため、生パターンから個別に
/// fuzzy 変換してから結合する必要がある（詳細: `ARCHITECTURE.md` DP-PDF-5）。
pub fn build_combined_fuzzy_pdf_pattern(
    patterns: &[&str],
    use_regex: bool,
    case_sensitive: bool,
    ignore_width: bool,
) -> Result<Regex, regex::Error> {
    build_combined_pattern_with(patterns, case_sensitive, |pat| {
        build_fuzzy_pdf_pattern(pat, use_regex, case_sensitive, ignore_width)
    })
}

/// `build_combined_pattern` / `build_combined_fuzzy_pdf_pattern` の共通実装。
/// パートごとのビルダー（`build_pattern` または `build_fuzzy_pdf_pattern` を
/// 部分適用したクロージャ）を受け取り、個別検証→結合→再コンパイルの流儀を共有する。
fn build_combined_pattern_with<F>(
    patterns: &[&str],
    case_sensitive: bool,
    build_part: F,
) -> Result<Regex, regex::Error>
where
    F: Fn(&str) -> Result<Regex, regex::Error>,
{
    let mut parts = Vec::with_capacity(patterns.len());
    for pat in patterns {
        // 個別に build_part で検証する（エラー文言の帰属を保つ）。
        // 検証に使ったコンパイル済み Regex の as_str() は、ビルダーのフラグ
        // （case_insensitive・size_limit）に左右されない「正規化・エスケープ後の
        // 生パターン文字列」を返すため、そのまま結合に再利用できる。
        let compiled = build_part(pat)?;
        parts.push(format!("(?:{})", compiled.as_str()));
    }
    // 結合後の1本に対してコンパイル後サイズ上限（S-4）を適用する。
    // parts は既に個別検証済みの文字列なので prepare_pattern（1000文字/パターン上限）
    // には再度通さない（N パターンで人為的に上限超過させないため）。
    compile_regex(&parts.join("|"), case_sensitive)
}

/// PDF 単語分割緩和用の正規表現を構築する
///
/// 非正規表現モードの場合、各文字の間に `\s*` を挿入することで、
/// PDF テキスト抽出時に単語が空白・改行で分割されていても検索にヒットさせる。
/// `\s` は改行にもマッチするため、呼び出し側（`pdf.rs`）が行単位ではなく
/// ページ単位でマッチさせることで初めて改行跨ぎが成立する点に注意。
/// 正規表現モードの場合は通常の `build_pattern` と同じ動作（ユーザーが制御できるため）。
pub fn build_fuzzy_pdf_pattern(
    pattern: &str,
    use_regex: bool,
    case_sensitive: bool,
    ignore_width: bool,
) -> Result<Regex, regex::Error> {
    if use_regex {
        return build_pattern(pattern, true, case_sensitive, ignore_width);
    }
    let normalized = prepare_pattern(pattern, ignore_width)?;
    // 各文字をエスケープして \s* で結合
    let fuzzy: String = normalized
        .chars()
        .map(|c| regex::escape(&c.to_string()))
        .collect::<Vec<_>>()
        .join(r"\s*");
    compile_regex(&fuzzy, case_sensitive)
}

/// `highlight_match` に渡すマッチ前後の文脈文字数の既定値。
/// 全パーサーで共通の表示文脈幅。
pub const MATCH_CONTEXT_CHARS: usize = 40;

/// ハイライト文字列のうち、マッチ部分（`\x01`〜`\x02`）に表示する最大文字数。
///
/// `MATCH_CONTEXT_CHARS` はマッチの前後しか制限しないため、マッチ部分自体が
/// 長大になるケース（PDF の fuzzy パターンは `\s*` が空行をまたいで
/// 数行先まで飲み込みうる）では該当箇所列の表示が破綻する。
/// 上限を超える場合は中央を省略し、両端を残して何にマッチしたか分かるようにする。
pub const MATCH_DISPLAY_MAX_CHARS: usize = 120;

/// 本文に生で入っている `\x01`/`\x02` を U+FFFD に置き換える。
///
/// 抽出テキスト（XML に生で書かれた制御文字、テキストファイルなど）にこの 2 文字があると、
/// マッチの印（`\x01…\x02`）と区別できなくなる。1 文字を 1 文字に置き換えるので char
/// インデックスは変わらない。含まないとき（ほぼ全部）は借用のまま返し、確保しない
/// （DP-PARSER-7）。
pub fn escape_marker_chars(text: &str) -> Cow<'_, str> {
    if text.contains(['\x01', '\x02']) {
        Cow::Owned(text.replace(['\x01', '\x02'], "\u{FFFD}"))
    } else {
        Cow::Borrowed(text)
    }
}

/// テキストがパターンにマッチするか確認し、マッチ箇所を \x01...\x02 で囲んで返す。
/// マッチしない場合は None を返す。
pub fn highlight_match(
    text: &str,
    pattern: &Regex,
    ignore_width: bool,
    context: usize,
) -> Option<String> {
    highlight_match_from(text, pattern, ignore_width, context, 0).map(|m| m.highlighted)
}

/// テキスト全体の一致すべてを `\x01…\x02` で囲む（詳細ペインの全文用）。
///
/// 照合は `highlight_match_from` と同じく正規化後のテキストで行い、位置は `Locator` で
/// 元テキストに戻す。0 幅の一致には印を付けない。抜粋と違い範囲で切らず、省略もしない。
/// 正規化のまとまり（`㍻` → `平成`、`à` + U+0301）の途中で一致が終わると、印はまとまりの
/// 終わりまで広げる（`Locator::end`。抜粋と同じ挙動。DP-PARSER-15）。前の印に含まれる一致には
/// 印を付けない。
pub fn mark_all_matches(text: &str, pattern: &Regex, ignore_width: bool) -> String {
    let escaped = escape_marker_chars(text);
    let text: &str = &escaped;
    let normalized = normalize_for_match(text, ignore_width);
    let mut locator = Locator::new(text, ignore_width);
    let mut out = String::with_capacity(text.len() + 16);
    let mut cursor = 0;
    // `find_iter` は 0 幅の一致の次へも進む
    for m in pattern.find_iter(&normalized).filter(|m| !m.is_empty()) {
        let start = locator.start(m.start()).max(cursor);
        let end = locator.end(m.end());
        // 前の印に含まれる一致（同じまとまりの中）には印を付けない（highlight_match_from と同じ）
        if end <= start {
            continue;
        }
        out.push_str(&text[cursor..start]);
        out.push('\x01');
        out.push_str(&text[start..end]);
        out.push('\x02');
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// `highlight_match_from` の結果。位置は元テキストの char インデックス。
pub struct HighlightedMatch {
    /// マッチ開始位置（元テキストの char インデックス）
    pub start: usize,
    /// マッチ終了位置（元テキストの char インデックス、終端排他）
    pub end: usize,
    /// マッチ箇所を \x01...\x02 で囲んだ文脈付き文字列
    pub highlighted: String,
}

/// `max` 文字を超える場合に中央を省略する（両端は残して何にマッチしたか分かるようにする）。
/// 戻り値は省略記号込みで `max` 文字以内に収まる。
fn elide_middle(s: &str, max: usize) -> Cow<'_, str> {
    if s.chars().nth(max).is_none() {
        return Cow::Borrowed(s);
    }
    // max == 0 では省略記号すら入らない（入れると max を超える）
    if max == 0 {
        return Cow::Borrowed("");
    }
    // 省略記号1文字分を差し引いて前後に配分する
    let keep = max - 1;
    let head = keep.div_ceil(2);
    let tail = keep - head;
    Cow::Owned(format!(
        "{}…{}",
        &s[..forward(s, 0, head)],
        &s[back(s, s.len(), tail)..]
    ))
}

/// `pos` から `n` 文字進んだバイト位置。足りなければ末尾。
fn forward(s: &str, pos: usize, n: usize) -> usize {
    s[pos..]
        .char_indices()
        .nth(n)
        .map_or(s.len(), |(i, _)| pos + i)
}

/// `pos` から `n` 文字戻ったバイト位置。足りなければ先頭。
fn back(s: &str, pos: usize, n: usize) -> usize {
    match n.checked_sub(1) {
        Some(k) => s[..pos].char_indices().rev().nth(k).map_or(0, |(i, _)| i),
        None => pos,
    }
}

/// 抜粋の前後の文脈を、元テキストで数えたときの上限（`context` の何倍か）。
/// 文脈は正規化後の文字で数えるので、結合文字の長い連続が 1 まとまりになると、抜粋が全文に
/// 近い長さになる。分解したハングル（3 文字で 1 文字）などの通常の本文では上限に達しない。
const CONTEXT_ORIG_FACTOR: usize = 4;

/// `highlight_match` と同じ処理に加え、元テキスト内のマッチ位置を返す。
///
/// `from_char` 以降を検索対象とすることで、同一テキスト内の複数マッチを順に取得できる。
/// PDF のページ単位マッチで行番号を逆算するために使用する。
pub fn highlight_match_from(
    text: &str,
    pattern: &Regex,
    ignore_width: bool,
    context: usize,
    from_char: usize,
) -> Option<HighlightedMatch> {
    // from_char 文字目以降を検索対象とし、得られた位置を元テキスト基準に戻す。
    //
    // ここは全パーサーのマッチ経路（xlsx のセル単位など）が通るホットパスなので、
    // 最頻の from_char == 0 では一切アロケートせず元スライスをそのまま使う。
    // それ以外もバイトオフセットで借用スライスを取り、文字列の再構築は行わない。
    // （生の `\x01`/`\x02` を含むときだけ置き換えた複製を使う。含まなければ借用のまま）
    let escaped = escape_marker_chars(text);
    let text: &str = &escaped;
    let text = if from_char == 0 {
        text
    } else {
        match text.char_indices().nth(from_char) {
            Some((byte_off, _)) => &text[byte_off..],
            // ちょうど末尾なら空スライス（find が None を返す）。超過は範囲外。
            None if from_char == text.chars().count() => "",
            None => return None,
        }
    };

    let normalized = normalize_for_match(text, ignore_width);
    let m = pattern.find(&normalized)?;

    // 抜粋の範囲（前後 context 文字）。正規化後の文字で数える
    let ctx_start = back(&normalized, m.start(), context);
    let ctx_end = forward(&normalized, m.end(), context);

    // ここから先は、元テキストのバイト位置。`Locator` には前から順に問い合わせる
    let mut locator = Locator::new(text, ignore_width);
    let orig_ctx_start = locator.start(ctx_start);
    let orig_start = locator.start(m.start());
    let orig_end = locator.end(m.end());
    // 元テキスト側の上限。前は最初の一致から、後ろは 2 つ目以降の一致を含む範囲全体で数える
    let orig_limit = context * CONTEXT_ORIG_FACTOR;
    let orig_ctx_start = orig_ctx_start.max(back(text, orig_start, orig_limit));
    let orig_end_limit = forward(text, orig_end, orig_limit);

    let mut result = String::new();
    let push_mark = |result: &mut String, from: usize, to: usize| {
        result.push('\x01');
        result.push_str(&elide_middle(&text[from..to], MATCH_DISPLAY_MAX_CHARS));
        result.push('\x02');
    };
    // from_char > 0 のときは切り出しより前にも本文があるので省略記号を付ける
    if orig_ctx_start > 0 || from_char > 0 {
        result.push_str("...");
    }
    result.push_str(&text[orig_ctx_start..orig_start]);
    push_mark(&mut result, orig_start, orig_end);

    // 抜粋の範囲（最初の一致で決まる）の中にある 2 つ目以降の一致にも印を付ける。
    // 範囲の端にかかる一致・0 幅の一致には付けない
    let mut cursor = orig_end;
    let mut pos = m.end();
    while pos <= ctx_end {
        let Some(m2) = pattern.find_at(&normalized, pos) else {
            break;
        };
        if m2.start() >= ctx_end || m2.end() > ctx_end {
            break;
        }
        if m2.is_empty() {
            // 0 幅の一致は次の文字へ進める（範囲の終わりより前なので、次の文字は必ずある）
            pos = forward(&normalized, m2.end(), 1);
            continue;
        }
        pos = m2.end();
        // 前の印はまとまりの終わりまで広がっているので、同じまとまりの中の一致は
        // その印に含まれている。重なる部分は切り詰め、何も残らなければ印を付けない
        let start = locator.start(m2.start()).max(cursor);
        let end = locator.end(m2.end());
        if end <= start {
            continue;
        }
        if end > orig_end_limit {
            break;
        }
        result.push_str(&text[cursor..start]);
        push_mark(&mut result, start, end);
        cursor = end;
    }
    let orig_ctx_end = locator.end(ctx_end).min(orig_end_limit).max(cursor);
    result.push_str(&text[cursor..orig_ctx_end]);
    if orig_ctx_end < text.len() {
        result.push_str("...");
    }

    let start = from_char + text[..orig_start].chars().count();
    Some(HighlightedMatch {
        start,
        end: start + text[orig_start..orig_end].chars().count(),
        highlighted: result,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_match_extending_past_the_original_text_limit_is_not_marked() {
        let re = Regex::new("X").unwrap();
        let over_limit = MATCH_CONTEXT_CHARS * CONTEXT_ORIG_FACTOR + 40;
        let text = format!("X X{}", "\u{301}".repeat(over_limit));

        let highlighted = highlight_match(&text, &re, true, MATCH_CONTEXT_CHARS).unwrap();

        assert_eq!(highlighted.matches('\x01').count(), 1, "{highlighted:?}");
    }

    #[test]
    fn excerpt_is_bounded_when_combining_marks_form_a_long_cluster() {
        let re = Regex::new("NEEDLE").unwrap();
        let marks = "\u{344}".repeat(100_000);
        let limit = MATCH_CONTEXT_CHARS * CONTEXT_ORIG_FACTOR;
        // 前後の上限 + 一致 + 印 2 文字 + 省略記号 2 つ
        let max = 2 * limit + "NEEDLE".len() + 2 + 6;
        for (case, text) in [
            ("一致の前", format!("x{marks}NEEDLE")),
            ("一致の後ろ", format!("NEEDLEx{marks}")),
            ("2 つの一致の間", format!("NEEDLEx{marks}NEEDLE")),
        ] {
            let h = highlight_match(&text, &re, true, MATCH_CONTEXT_CHARS).unwrap();
            let len = h.chars().count();
            assert!(len <= max, "{case}: {len} > {max}");
            assert!(h.contains("\x01NEEDLE\x02"), "{case}");
            assert!(h.contains("..."), "{case}: 切ったことを示す");
        }
    }

    #[test]
    fn excerpt_context_of_decomposed_hangul_is_not_cut() {
        let re = Regex::new("NEEDLE").unwrap();
        // 「각」を字母に分解した形（元は 3 文字、正規化後は 1 文字）
        let syllable = "\u{1100}\u{1161}\u{11A8}";
        let text = format!("{0}NEEDLE{0}", syllable.repeat(50));
        let h = highlight_match(&text, &re, true, MATCH_CONTEXT_CHARS).unwrap();
        let context = syllable.repeat(MATCH_CONTEXT_CHARS);
        assert_eq!(h, format!("...{context}\x01NEEDLE\x02{context}..."));
    }

    /// まとまりごとの正規化をつないだ文字列と、正規化後の文字ごとの元の位置（char）。
    /// 本番のコードはこの表を作らない（`Locator`）。区切り方を確かめるために組み立てる。
    pub(super) struct ClustersWithMap {
        pub(super) text: String,
        pub(super) char_map: Vec<usize>,
    }

    pub(super) fn clusters_with_map(s: &str) -> ClustersWithMap {
        let (mut text, mut char_map) = (String::new(), Vec::new());
        let (mut clusters, mut pos) = (Clusters::new(s), 0);
        while let Some((len, _)) = clusters.next() {
            text.push_str(&clusters.norm);
            let start = s[..pos].chars().count();
            char_map.extend(clusters.norm.chars().map(|_| start));
            pos += len;
        }
        ClustersWithMap { text, char_map }
    }

    // ─── normalize_pattern ───

    #[test]
    fn normalize_fullwidth_digits() {
        assert_eq!(normalize_pattern("０１２３４５６７８９"), "0123456789");
    }

    #[test]
    fn normalize_fullwidth_alpha() {
        assert_eq!(normalize_pattern("ＡＢＣａｂｃ"), "ABCabc");
    }

    #[test]
    fn normalize_fullwidth_space() {
        assert_eq!(normalize_pattern("hello　world"), "hello world");
    }

    #[test]
    fn normalize_fullwidth_katakana() {
        // NFKC は全角カタカナをそのまま保持する
        assert_eq!(normalize_pattern("カタカナ"), "カタカナ");
    }

    #[test]
    fn normalize_ascii_unchanged() {
        assert_eq!(normalize_pattern("abc 123"), "abc 123");
    }

    #[test]
    fn normalize_mixed() {
        assert_eq!(normalize_pattern("Ａ1ａ２"), "A1a2");
    }

    #[test]
    fn normalize_halfwidth_katakana_to_fullwidth() {
        // 半角カタカナ → 全角カタカナ（NFKC方向）
        assert_eq!(normalize_pattern("ｶﾀｶﾅ"), "カタカナ");
        assert_eq!(normalize_pattern("ｱｲｳｴｵ"), "アイウエオ");
    }

    #[test]
    fn normalize_dakuten_combining() {
        // 半角濁音（2文字）→ 全角濁音（1文字）
        assert_eq!(normalize_pattern("ｶﾞ"), "ガ");
        assert_eq!(normalize_pattern("ﾋﾞ"), "ビ");
        assert_eq!(normalize_pattern("ﾌﾟ"), "プ");
        assert_eq!(normalize_pattern("ｳﾞ"), "ヴ");
        // 全角濁音はそのまま
        assert_eq!(normalize_pattern("ガ"), "ガ");
        assert_eq!(normalize_pattern("ビ"), "ビ");
    }

    #[test]
    fn normalize_fullwidth_symbols_nfkc() {
        // 全角記号 → 半角記号（NFKC）
        assert_eq!(normalize_pattern("（"), "(");
        assert_eq!(normalize_pattern("）"), ")");
        assert_eq!(normalize_pattern("！"), "!");
        assert_eq!(normalize_pattern("？"), "?");
        assert_eq!(normalize_pattern("（株）"), "(株)");
    }

    // ─── build_pattern ───

    #[test]
    fn build_pattern_basic() {
        let re = build_pattern("hello", true, true, false).unwrap();
        assert!(re.is_match("hello world"));
        assert!(!re.is_match("Hello world"));
    }

    #[test]
    fn build_pattern_case_insensitive() {
        let re = build_pattern("hello", true, false, false).unwrap();
        assert!(re.is_match("Hello World"));
        assert!(re.is_match("HELLO"));
    }

    #[test]
    fn build_pattern_ignore_width() {
        // パターン側も正規化されるため、半角パターンで全角入力にマッチできる
        let re = build_pattern("abc", true, false, true).unwrap();
        let normalized = normalize_pattern("ａｂｃ");
        assert!(re.is_match(&normalized));
    }

    #[test]
    fn build_pattern_too_long_returns_error() {
        let long_pattern = "a".repeat(1001);
        assert!(build_pattern(&long_pattern, true, true, false).is_err());
    }

    #[test]
    fn build_pattern_invalid_regex_returns_error() {
        assert!(build_pattern("[unclosed", true, true, false).is_err());
    }

    // ─── highlight_match ───

    #[test]
    fn highlight_match_basic() {
        let re = build_pattern("world", true, true, false).unwrap();
        let result = highlight_match("hello world", &re, false, 10).unwrap();
        assert!(result.contains("\x01world\x02"));
    }

    #[test]
    fn highlight_match_no_match_returns_none() {
        let re = build_pattern("xyz", true, true, false).unwrap();
        assert!(highlight_match("hello world", &re, false, 10).is_none());
    }

    #[test]
    fn highlight_match_with_context_ellipsis() {
        let re = build_pattern("middle", true, true, false).unwrap();
        // context=2 なので前後2文字まで、超えると "..." が付く
        let result = highlight_match("aaa middle bbb", &re, false, 2).unwrap();
        assert!(result.contains("\x01middle\x02"));
        assert!(result.starts_with("...") || result.contains("..."));
    }

    #[test]
    fn highlight_match_marks_every_match_inside_the_excerpt() {
        // 抜粋の範囲は最初の一致で決まる。その中にある 2 つ目以降の一致にも印を付ける
        let re = build_pattern("abc", true, true, false).unwrap();
        assert_eq!(
            highlight_match("abc def abc", &re, false, 40).unwrap(),
            "\x01abc\x02 def \x01abc\x02"
        );
    }

    #[test]
    fn highlight_match_does_not_mark_matches_outside_or_across_the_excerpt_end() {
        let re = build_pattern("ab", true, true, false).unwrap();
        // context=3: 範囲は "ab" の後ろ 3 文字まで。
        // 1 つ目の例の 2 つ目の "ab" は範囲の端にかかり、2 つ目の例の 2 つ目の "ab" は範囲の外
        assert_eq!(
            highlight_match("ab12ab", &re, false, 3).unwrap(),
            "\x01ab\x0212a..."
        );
        assert_eq!(
            highlight_match("ab123456ab", &re, false, 3).unwrap(),
            "\x01ab\x02123..."
        );
    }

    #[test]
    fn highlight_match_marks_each_keyword_of_a_combined_pattern() {
        // `;` 区切りの複数語は 1 本の正規表現に結合される（DP-SEARCH-1）
        let terms = split_search_terms("東京;大阪", false);
        let terms: Vec<&str> = terms.iter().map(String::as_str).collect();
        let re = build_combined_pattern(&terms, false, false, false).unwrap();
        assert_eq!(
            highlight_match("東京から大阪へ", &re, false, 40).unwrap(),
            "\x01東京\x02から\x01大阪\x02へ"
        );
    }

    #[test]
    fn highlight_match_marks_later_matches_with_original_width_characters() {
        // 全角・半角を同一視するとき、印の中は元の文字のまま
        let re = build_pattern("abc", false, false, true).unwrap();
        assert_eq!(
            highlight_match("ＡＢＣとabc", &re, true, 40).unwrap(),
            "\x01ＡＢＣ\x02と\x01abc\x02"
        );
    }

    #[test]
    fn highlight_match_maps_later_matches_back_when_normalization_shortens_the_text() {
        // 半角カナの濁点は正規化で 2 文字 → 1 文字になる。2 つ目の一致も元の位置に印を付ける
        let re = build_pattern("ガイド", false, false, true).unwrap();
        assert_eq!(
            highlight_match("ｶﾞｲﾄﾞとｶﾞｲﾄﾞ", &re, true, 40).unwrap(),
            "\x01ｶﾞｲﾄﾞ\x02と\x01ｶﾞｲﾄﾞ\x02"
        );
    }

    #[test]
    fn highlight_match_keeps_the_leading_ellipsis_with_several_marks() {
        // 抜粋の先頭が切れる場合も、印と印の間の文字は欠けない
        let re = build_pattern("ab", true, true, false).unwrap();
        assert_eq!(
            highlight_match("xxxxab ab", &re, false, 3).unwrap(),
            "...xxx\x01ab\x02 \x01ab\x02"
        );
    }

    #[test]
    fn highlight_match_elides_a_long_later_match_on_its_own() {
        // 2 つ目以降の一致も、印の中身は MATCH_DISPLAY_MAX_CHARS で個別に省略する
        let re = build_pattern("a+", true, true, false).unwrap();
        let text = format!("a {}", "a".repeat(130));
        let want = format!("\x01a\x02 \x01{}…{}\x02", "a".repeat(60), "a".repeat(59));
        assert_eq!(highlight_match(&text, &re, false, 200).unwrap(), want);
    }

    #[test]
    fn highlight_match_does_not_mark_zero_width_matches_after_the_first() {
        let re = build_pattern("x*", true, true, false).unwrap();
        assert_eq!(highlight_match("ab", &re, false, 40).unwrap(), "\x01\x02ab");
    }

    // ─── 生の \x01/\x02 とマーカーの衝突（DP-PARSER-7） ───

    #[test]
    fn highlight_match_replaces_raw_x01_before_the_match_with_replacement_char() {
        let re = build_pattern("b", false, true, false).unwrap();
        assert_eq!(
            highlight_match("a\x01b", &re, false, 40).unwrap(),
            "a\u{FFFD}\x01b\x02"
        );
    }

    #[test]
    fn highlight_match_replaces_raw_x02_before_the_match_with_replacement_char() {
        let re = build_pattern("b", false, true, false).unwrap();
        assert_eq!(
            highlight_match("a\x02b", &re, false, 40).unwrap(),
            "a\u{FFFD}\x01b\x02"
        );
    }

    #[test]
    fn highlight_match_replaces_raw_markers_after_the_match_and_keeps_char_positions() {
        let re = build_pattern("b", false, true, false).unwrap();
        let m = highlight_match_from("xb\x01\x02y", &re, false, 40, 0).unwrap();
        assert_eq!(m.highlighted, "x\x01b\x02\u{FFFD}\u{FFFD}y");
        assert_eq!((m.start, m.end), (1, 2));
    }

    #[test]
    fn highlight_match_from_replaces_raw_markers_with_nonzero_from_char() {
        let re = build_pattern("b", false, true, false).unwrap();
        let m = highlight_match_from("\x01a\x02b", &re, false, 40, 1).unwrap();
        assert_eq!(m.highlighted, "...a\u{FFFD}\x01b\x02");
        assert_eq!((m.start, m.end), (3, 4));
    }

    #[test]
    fn highlight_match_replaces_raw_markers_with_ignore_width() {
        let re = build_pattern("ガイド", false, false, true).unwrap();
        assert_eq!(
            highlight_match("\x01ｶﾞｲﾄﾞ\x02", &re, true, 40).unwrap(),
            "\u{FFFD}\x01ｶﾞｲﾄﾞ\x02\u{FFFD}"
        );
    }

    #[test]
    fn mark_all_matches_replaces_raw_markers_in_the_text() {
        let re = build_pattern("b", false, true, false).unwrap();
        assert_eq!(
            mark_all_matches("a\x01b\x02c", &re, false),
            "a\u{FFFD}\x01b\x02\u{FFFD}c"
        );
        // マッチが無くても、生の制御文字は残さない
        let none = build_pattern("zzz", false, true, false).unwrap();
        assert_eq!(
            mark_all_matches("a\x01b\x02", &none, false),
            "a\u{FFFD}b\u{FFFD}"
        );
    }

    // ─── mark_all_matches ───

    #[test]
    fn mark_all_matches_marks_every_match_in_the_whole_text() {
        // 抜粋と違い範囲で切らず、省略もしない
        let re = build_pattern("ab", true, true, false).unwrap();
        let text = format!("ab{}ab", "x".repeat(200));
        assert_eq!(
            mark_all_matches(&text, &re, false),
            format!("\x01ab\x02{}\x01ab\x02", "x".repeat(200))
        );
        assert_eq!(mark_all_matches("xyz", &re, false), "xyz");
    }

    #[test]
    fn mark_all_matches_maps_back_to_the_original_characters() {
        // 半角カナの濁点は正規化で文字数が変わる。印は元の文字に付ける。改行も保つ
        let re = build_pattern("ガイド", false, false, true).unwrap();
        assert_eq!(
            mark_all_matches("ｶﾞｲﾄﾞ\r\nとｶﾞｲﾄﾞ", &re, true),
            "\x01ｶﾞｲﾄﾞ\x02\r\nと\x01ｶﾞｲﾄﾞ\x02"
        );
    }

    #[test]
    fn mark_all_matches_ignores_zero_width_matches() {
        let re = build_pattern("x*", true, true, false).unwrap();
        assert_eq!(mark_all_matches("ab", &re, false), "ab");
        let re = build_pattern("b|x*", true, true, false).unwrap();
        assert_eq!(mark_all_matches("abab", &re, false), "a\x01b\x02a\x01b\x02");
    }

    // ─── build_fuzzy_pdf_pattern ───

    #[test]
    fn fuzzy_pdf_pattern_matches_with_spaces() {
        // "ABC" → "A\s*B\s*C" になり、"A B C" にマッチする
        let re = build_fuzzy_pdf_pattern("ABC", false, true, false).unwrap();
        assert!(re.is_match("A B C"));
        assert!(re.is_match("ABC"));
        assert!(re.is_match("A\nB\nC"));
    }

    #[test]
    fn fuzzy_pdf_pattern_use_regex_passes_through() {
        // 正規表現モードでは通常の build_pattern と同じ動作
        let re = build_fuzzy_pdf_pattern("A.C", true, true, false).unwrap();
        assert!(re.is_match("ABC"));
        assert!(re.is_match("AXC"));
        // \s* が挿入されないので "A B C" にはマッチしない（正規表現 A.C のルール通り）
        assert!(!re.is_match("A B C"));
    }

    #[test]
    fn fuzzy_pdf_pattern_case_insensitive() {
        let re = build_fuzzy_pdf_pattern("abc", false, false, false).unwrap();
        assert!(re.is_match("A B C"));
        assert!(re.is_match("ABC"));
    }

    #[test]
    fn fuzzy_pdf_pattern_escapes_special_chars() {
        // "a.b" の "." はリテラルとして扱われる
        let re = build_fuzzy_pdf_pattern("a.b", false, true, false).unwrap();
        assert!(re.is_match("a.b"));
        assert!(re.is_match("a . b"));
        // "axb" にはマッチしない（"." がエスケープされているため）
        assert!(!re.is_match("axb"));
    }

    #[test]
    fn highlight_match_fullwidth_target() {
        // テキスト側が全角、ignore_width=true で半角パターンがマッチ
        let re = build_pattern("abc", true, false, true).unwrap();
        let result = highlight_match("ａｂｃdef", &re, true, 10);
        assert!(result.is_some());
        let s = result.unwrap();
        assert!(s.contains('\x01') && s.contains('\x02'));
    }

    #[test]
    fn text_already_normalized_is_matched_without_copying() {
        for text in ["abc", "かな漢字", "가"] {
            assert!(
                matches!(normalize_for_match(text, true), Cow::Borrowed(_)),
                "{text}"
            );
        }
        assert_eq!(normalize_for_match("ｶﾞ１", true), "ガ1");
        assert_eq!(normalize_for_match("ｶﾞ１", false), "ｶﾞ１");
    }

    /// U+16D68 は U+16D67 を 2 つ並べた文字に分解されるので、いくつ並べても 1 つのまとまりに
    /// なる。文字が加わるたびにまとまり全体を正規化し直すと、長さの 2 乗の時間がかかる。
    #[test]
    fn a_long_cluster_of_composing_starters_is_located_in_linear_time() {
        let chain = format!("\u{16D67}{}", "\u{16D68}".repeat(20_000));
        let text = format!("needle{chain}needle");
        let re = build_pattern("needle", false, false, true).unwrap();
        let start = std::time::Instant::now();
        let marked = mark_all_matches(&text, &re, true);
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
        assert_eq!(marked, format!("\x01needle\x02{chain}\x01needle\x02"));
    }

    // ─── まとまりの区切り方（Clusters） ───

    #[test]
    fn normalized_with_map_identity() {
        // 1:1 変換のみ: char_map は連番
        let n = clusters_with_map("カタカナ");
        assert_eq!(n.text, "カタカナ");
        assert_eq!(n.char_map, vec![0usize, 1, 2, 3]);
    }

    #[test]
    fn normalized_with_map_dakuten_halfwidth() {
        // ｶﾞ（半角2文字）→ ガ（全角1文字）: char_map長は1
        let n = clusters_with_map("ｶﾞ");
        assert_eq!(n.text, "ガ");
        assert_eq!(n.char_map, vec![0usize]); // ガはｶ（原インデックス0）から
    }

    #[test]
    fn normalized_with_map_mixed() {
        // "Xｶﾞｲ" → "Xガイ": char_map = [0, 1, 3]
        // 原: X=0 ｶ=1 ﾞ=2 ｲ=3
        // 正: X=0 ガ=1       イ=2
        let n = clusters_with_map("Xｶﾞｲ");
        assert_eq!(n.text, "Xガイ");
        assert_eq!(n.char_map, vec![0usize, 1, 3]);
    }

    #[test]
    fn normalized_with_map_fullwidth_dakuten() {
        // ガ（全角1文字）→ ガ（1:1）
        let n = clusters_with_map("ガ");
        assert_eq!(n.text, "ガ");
        assert_eq!(n.char_map, vec![0usize]);
    }

    #[test]
    fn normalized_with_map_composes_nfd_kana() {
        // 分解形（NFD）の か + 結合濁点 U+3099 → が: 2 元文字が 1 正規化文字になる
        let n = clusters_with_map("か\u{3099}き");
        assert_eq!(n.text, "がき");
        assert_eq!(n.char_map, vec![0usize, 2]);
    }

    #[test]
    fn normalized_with_map_reorders_combining_marks() {
        // 合成されない結合文字（U+0315、結合クラス 232）が先にあっても、後ろの U+0300
        // （230）は並べ替えで前に出て a と合成される。結合文字ごとに区切ると à にならない
        let n = clusters_with_map("a\u{0315}\u{0300}b");
        assert_eq!(n.text, "\u{E0}\u{0315}b");
        assert_eq!(n.char_map, vec![0usize, 0, 3]);
    }

    #[test]
    fn normalized_with_map_composes_hangul_jamo() {
        // スターター同士の合成: 字母 ᄀ + ᅡ + ᆨ → 각。
        // 半角字母（U+FFA1 + U+FFC2）は NFKC で字母に戻ってから 가 に合成される
        let n = clusters_with_map("\u{1100}\u{1161}\u{11A8}\u{FFA1}\u{FFC2}");
        assert_eq!(n.text, "\u{AC01}\u{AC00}");
        assert_eq!(n.char_map, vec![0usize, 3]);
    }

    #[test]
    fn highlight_match_extends_the_mark_to_the_end_of_a_normalization_cluster() {
        // à（合成済み）+ U+0301 は NFKC しても 2 文字のまま 1 つのまとまりになる。
        // à で終わる一致の印を、まとまりの先頭に潰さずまとまりの終わりまで広げる
        let re = build_pattern("\u{E0}", false, false, true).unwrap();
        let h = highlight_match("\u{E0}\u{301}x", &re, true, MATCH_CONTEXT_CHARS);
        assert_eq!(h.as_deref(), Some("\x01\u{E0}\u{301}\x02x"));

        let re = build_pattern("b\u{E0}", false, false, true).unwrap();
        let h = highlight_match("ab\u{E0}\u{301}x", &re, true, MATCH_CONTEXT_CHARS);
        assert_eq!(h.as_deref(), Some("a\x01b\u{E0}\u{301}\x02x"));

        // 1:N に展開される互換文字の途中で終わる一致も、元の 1 文字全体に印を付ける
        let re = build_pattern("平", false, false, true).unwrap();
        let h = highlight_match("㍻x", &re, true, MATCH_CONTEXT_CHARS);
        assert_eq!(h.as_deref(), Some("\x01㍻\x02x"));
    }

    #[test]
    fn mark_all_matches_extends_marks_to_the_end_of_a_normalization_cluster() {
        let re = build_pattern("\u{E0}", false, false, true).unwrap();
        assert_eq!(
            mark_all_matches("\u{E0}\u{301}x\u{E0}\u{301}", &re, true),
            "\x01\u{E0}\u{301}\x02x\x01\u{E0}\u{301}\x02"
        );
    }

    #[test]
    fn matches_inside_an_already_marked_cluster_get_no_extra_mark() {
        // a + U+0300 + U+0301 + U+0301 は「à + U+0301 + U+0301」の 1 つのまとまり。
        // U+0301 での 2 つの一致は、どちらもまとまり全体の 1 つの印に収まる
        let re = build_pattern("\u{301}", false, false, true).unwrap();
        let text = "a\u{300}\u{301}\u{301}b";
        let expected = "\x01a\u{300}\u{301}\u{301}\x02b";
        assert_eq!(
            highlight_match(text, &re, true, MATCH_CONTEXT_CHARS).as_deref(),
            Some(expected)
        );
        assert_eq!(mark_all_matches(text, &re, true), expected);
    }

    #[test]
    fn highlight_match_finds_precomposed_term_in_nfd_text() {
        // Mac で作られたファイルに多い分解形の本文を、入力した合成済みの語で探す
        let re = build_pattern("が", false, false, true).unwrap();
        let h = highlight_match("か\u{3099}きく", &re, true, MATCH_CONTEXT_CHARS);
        assert_eq!(h.as_deref(), Some("\x01か\u{3099}\x02きく"));
    }

    #[test]
    fn highlight_match_dakuten_fullwidth_text() {
        let re = build_pattern("ガ", true, false, true).unwrap();

        // 中間マッチ: "Xガイド" のガがハイライトされる
        let result = highlight_match("Xガイド", &re, true, 10).unwrap();
        assert!(result.contains("\x01ガ\x02"), "got: {result:?}");

        // 末尾マッチ: パニックしないこと
        let result2 = highlight_match("Xガ", &re, true, 10);
        assert!(result2.is_some());
        assert!(result2.unwrap().contains("\x01ガ\x02"));
    }

    #[test]
    fn highlight_match_dakuten_halfwidth_text() {
        // 元テキストが半角濁音でも全角パターンでマッチする
        let re = build_pattern("ガイド", true, false, true).unwrap();
        let result = highlight_match("Xｶﾞｲﾄﾞ", &re, true, 10).unwrap();
        // ハイライト区間が半角側の文字列 "ｶﾞｲﾄﾞ" であること
        assert!(result.contains("\x01ｶﾞｲﾄﾞ\x02"), "got: {result:?}");
    }

    // ─── build_pattern (use_regex=false / literal mode) ───

    #[test]
    fn build_pattern_literal_fullwidth_paren_ignore_width() {
        // ignore_width=true のとき全角括弧を含むリテラルパターンがコンパイルできること
        let re = build_pattern("（宛先", false, false, true).unwrap();
        // 全角括弧はリテラルとして扱われ、正規化後の "(" にマッチする
        assert!(re.is_match("(宛先"));
    }

    #[test]
    fn build_pattern_literal_fullwidth_paren_matches_fullwidth() {
        // ignore_width=true のとき全角テキストにもマッチすること
        let re = build_pattern("（宛先", false, false, true).unwrap();
        // テキスト側も normalize されるため全角でもマッチ
        let normalized_text = normalize_pattern("（宛先様");
        assert!(re.is_match(&normalized_text));
    }

    #[test]
    fn build_pattern_literal_does_not_treat_as_regex() {
        // use_regex=false では "[unclosed" がリテラルとして扱われエラーにならないこと
        let re = build_pattern("[unclosed", false, false, false);
        assert!(re.is_ok(), "リテラルモードでは正規表現として解釈しない");
        let re = re.unwrap();
        assert!(re.is_match("[unclosed"));
        assert!(!re.is_match("anything"));
    }

    #[test]
    fn build_pattern_literal_dot_is_literal() {
        // use_regex=false では "." がワイルドカードでなくリテラルであること
        let re = build_pattern("a.b", false, false, false).unwrap();
        assert!(re.is_match("a.b"));
        assert!(!re.is_match("axb")); // '.' はワイルドカードではない
    }

    #[test]
    fn build_pattern_literal_halfwidth_paren() {
        // use_regex=false では '(' ')' がキャプチャグループでなくリテラルとして扱われること
        let re = build_pattern("(株)", false, false, false).unwrap();
        assert!(re.is_match("(株)"));
        assert!(!re.is_match("株")); // 括弧なしではマッチしない
    }

    #[test]
    fn build_pattern_literal_plus_is_literal() {
        // use_regex=false では '+' が量化子でなくリテラルとして扱われること
        let re = build_pattern("C++", false, false, false).unwrap();
        assert!(re.is_match("C++"));
        assert!(!re.is_match("C")); // '+' は量化子ではない（リテラル）
    }

    #[test]
    fn build_pattern_literal_backslash_is_literal() {
        // use_regex=false では '\' がエスケープ開始文字でなくリテラルとして扱われること（Windowsパス検索）
        let re = build_pattern(r"C:\Users", false, false, false).unwrap();
        assert!(re.is_match(r"C:\Users\data"));
        assert!(!re.is_match("C/Users")); // バックスラッシュはリテラル
    }

    #[test]
    fn build_pattern_literal_asterisk_is_literal() {
        // use_regex=false では '*' が量化子でなくリテラルとして扱われること
        let re = build_pattern("*重要*", false, false, false).unwrap();
        assert!(re.is_match("*重要*"));
        assert!(!re.is_match("重要")); // '*' は量化子ではない（リテラル）
    }

    #[test]
    fn build_pattern_literal_pipe_is_literal() {
        // use_regex=false では '|' が OR 演算子でなくリテラルとして扱われること
        let re = build_pattern("A|B", false, false, false).unwrap();
        assert!(re.is_match("A|B"));
        assert!(!re.is_match("A")); // '|' は OR ではない
        assert!(!re.is_match("B")); // '|' は OR ではない
    }

    #[test]
    fn build_pattern_literal_question_is_literal() {
        // use_regex=false では '?' が量化子でなくリテラルとして扱われること
        let re = build_pattern("何か?", false, false, false).unwrap();
        assert!(re.is_match("何か?"));
        assert!(!re.is_match("何か")); // '?' は省略記号ではない
    }

    #[test]
    fn build_pattern_literal_combined_special_chars() {
        // 複数の特殊文字を含むパターンがすべてリテラルとして扱われること
        let re = build_pattern("(ver.1.0+)", false, false, false).unwrap();
        assert!(re.is_match("(ver.1.0+)"));
        assert!(!re.is_match("ver110")); // '.' がワイルドカードなら "ver110" にもマッチするが、リテラルなのでしない
        assert!(!re.is_match("ver.1.0")); // '(' ')' はリテラル（括弧なしはマッチしない）
        assert!(!re.is_match("(ver.1.0)")); // '+' はリテラル（'+' なしはマッチしない）
    }

    // ─── build_fuzzy_pdf_pattern (use_regex=false + 全角記号の回帰テスト) ───

    #[test]
    fn fuzzy_pdf_pattern_fullwidth_paren_literal() {
        // use_regex=false かつ ignore_width=true のとき全角括弧を含む生パターンが
        // 正常な fuzzy パターンになり、対象テキストにマッチすること（問題3の回帰テスト）
        let re = build_fuzzy_pdf_pattern("（宛先", false, true, true).unwrap();
        // "(宛先" にマッチ（正規化後）
        assert!(re.is_match("(宛先"));
        // 空白を挟んでもマッチ（fuzzy の本来の目的）
        assert!(re.is_match("( 宛 先"));
    }

    #[test]
    fn fuzzy_pdf_pattern_plus_is_literal() {
        // fuzzy モードで use_regex=false のとき '+' がリテラルとして扱われること
        let re = build_fuzzy_pdf_pattern("C++", false, true, false).unwrap();
        assert!(re.is_match("C++"));
        // fuzzy: 文字間に空白を挟んでもマッチする
        assert!(re.is_match("C + +"));
        assert!(!re.is_match("C")); // '+' は量化子ではない（リテラル）
    }

    /// `max == 0` のとき、省略記号だけが残って `max` を超えてしまわないこと。
    /// doc の「戻り値は省略記号込みで `max` 文字以内」を全ての `max` で満たすため。
    #[test]
    fn elide_middle_returns_empty_when_max_is_zero() {
        assert_eq!(elide_middle("abcdef", 0), "");
    }

    /// 上限ちょうどは1文字も変えない（他パーサーの既存表示を変えないことの保証）
    #[test]
    fn elide_middle_keeps_text_at_the_exact_limit() {
        let s = "あ".repeat(MATCH_DISPLAY_MAX_CHARS);
        assert_eq!(elide_middle(&s, MATCH_DISPLAY_MAX_CHARS), s);
    }

    /// 上限を1文字超えたら中略し、結果は上限以内に収まる
    #[test]
    fn elide_middle_elides_one_char_over_the_limit() {
        let s = "あ".repeat(MATCH_DISPLAY_MAX_CHARS + 1);
        let out = elide_middle(&s, MATCH_DISPLAY_MAX_CHARS);
        assert_ne!(out, s);
        assert_eq!(out.chars().count(), MATCH_DISPLAY_MAX_CHARS);
    }

    /// マッチ部分そのものが極端に長くなるケース（PDF の fuzzy は `\s*` が
    /// 空行をまたいで数行先まで飲み込みうる）で、該当箇所列の表示が破綻しないこと。
    /// `context` は前後の文脈しか制限しないため、matched 側にも上限が要る。
    #[test]
    fn highlight_elides_a_matched_part_over_the_limit() {
        let re = build_fuzzy_pdf_pattern("AB", false, true, false).unwrap();
        let text = format!("A{}B", " ".repeat(500));

        let out = highlight_match(&text, &re, false, 40).unwrap();

        let matched = out
            .split('\x01')
            .nth(1)
            .and_then(|s| s.split('\x02').next())
            .expect("マーカーで囲まれた部分が取れること");
        assert!(
            matched.chars().count() <= MATCH_DISPLAY_MAX_CHARS,
            "matched が上限を超えている: {} 文字",
            matched.chars().count()
        );
        // 中略しても両端は残す（何にマッチしたか分かるように）
        assert!(matched.starts_with('A'), "got: {matched:?}");
        assert!(matched.ends_with('B'), "got: {matched:?}");
    }

    /// 0幅マッチ（`x*` 等）が空テキストにマッチする場合に、範囲外の添字アクセスで
    /// panic していた実バグの回帰テスト（2026-09-09 発見）。
    #[test]
    fn highlight_match_zero_width_match_on_empty_text_does_not_panic() {
        let re = build_pattern("x*", true, true, false).unwrap();
        let result = highlight_match("", &re, false, 10);
        assert_eq!(result, Some("\x01\x02".to_string()));
    }

    /// 空文字列は「マッチがテキスト末尾から始まる」ケースの特殊例にすぎない。
    /// 末尾の位置を誤って 0 にしても、上の空文字列のテストでは末尾と 0 が同じ値なので
    /// 通ってしまう。非空テキストの `$`（0幅マッチ）で区別する（レビュー指摘 C-1、2026-09-09）。
    #[test]
    fn highlight_match_from_zero_width_match_at_text_end_with_nonempty_text() {
        let re = build_pattern("$", true, true, false).unwrap();
        let m = highlight_match_from("abc", &re, false, 10, 0).unwrap();
        assert_eq!(m.highlighted, "abc\x01\x02");
        assert_eq!(m.start, 3);
        assert_eq!(m.end, 3);
    }

    // ─── ミューテーション検査で見つかった missed を潰すテスト（2026-09-09） ───
    // 各テストが対応する mutants.out/missed.txt の候補をコメントで明示する。

    /// missed: src/matcher.rs:33 `orig_chars[i + 1] == '\u{FF9F}'`（半角半濁点）の
    /// `==`→`!=`、`+`→`*`。既存の `normalized_with_map_dakuten_halfwidth` は
    /// 半角濁点（U+FF9E）しか通さないため、半濁点（U+FF9F）側の分岐が未検証だった。
    #[test]
    fn normalized_with_map_handakuten_halfwidth() {
        // ﾌ（半角）+ ﾟ（半角半濁点）→ プ（全角、1文字合成）
        let n = clusters_with_map("ﾌﾟ");
        assert_eq!(n.text, "プ");
        assert_eq!(n.char_map, vec![0usize]);
    }

    /// 経緯: 当時の判定 `pattern.len() > 1000` の `>`→`>=` がミューテーション検査で missed だった
    /// （現在の判定は `prepare_pattern` の `pattern.chars().count() > 1000`）。
    /// 既存の境界テストは 1001 文字（エラー）のみで、ちょうど 1000 文字が
    /// 許容されることを見ていなかった。
    #[test]
    fn build_pattern_boundary_1000_chars_is_ok() {
        let pattern = "a".repeat(1000);
        assert!(build_pattern(&pattern, true, true, false).is_ok());
    }

    /// S-4 のパターン長はバイト数ではなく文字数で数える（docs/SECURITY.md S-4、メッセージも「文字」）。
    /// 「あ」は UTF-8 で 3 バイトなので、1000 文字（3000 バイト）が通ることで文字数で数えていると分かる。
    /// 正規表現のコンパイル後の肥大化は、別に `size_limit`（10 MB）で止める。
    #[test]
    fn build_pattern_length_limit_counts_chars_not_bytes() {
        for ignore_width in [false, true] {
            assert!(
                build_pattern(&"あ".repeat(1000), true, true, ignore_width).is_ok(),
                "ignore_width={ignore_width}: 1000 文字は通る"
            );
            assert!(
                build_pattern(&"あ".repeat(1001), true, true, ignore_width).is_err(),
                "ignore_width={ignore_width}: 1001 文字は弾く"
            );
        }
    }

    /// missed: src/matcher.rs:78 `10 * 1024 * 1024` の2箇所の `*`→`+`。
    /// `(?:a{500}){500}` の展開後サイズは実測で 10MB 上限には収まるが、
    /// どちらかの `*` が `+` に壊れて閾値が 1,048,586 または 11,264 に
    /// 縮むと収まらなくなり Err に変わる（閾値は手潰しで実測して選定）。
    #[test]
    fn build_pattern_large_repetition_within_10mb_size_limit() {
        let pattern = "(?:a{500}){500}";
        let re = build_pattern(pattern, true, true, false);
        assert!(re.is_ok(), "10MB上限では収まるはず: {:?}", re.err());
    }

    /// missed: src/matcher.rs:196 の match guard
    /// `from_char == text.chars().count()` を `true`/`false` に固定、`==`→`!=`。
    /// 範囲外（`from_char` がテキスト長を超える）は None を返すべきで、
    /// ガードが `true` や `!=` に壊れると誤って空スライス扱いになる。
    /// 0幅マッチするパターンで弁別する（find("") が Some を返すため、
    /// panic 修正後は「None かどうか」で観測できる）。
    #[test]
    fn highlight_match_from_out_of_range_from_char_returns_none() {
        let re = build_pattern("x*", true, true, false).unwrap();
        // text は3文字なので from_char=4 は範囲外
        assert!(highlight_match_from("abc", &re, false, 10, 4).is_none());
    }

    /// missed: src/matcher.rs:196 の match guard（上記と対）。
    /// `from_char` がちょうどテキスト末尾のときは空スライス扱いで Some を返すべき。
    /// ガードが `false` に壊れると誤って None になる。
    #[test]
    fn highlight_match_from_exact_end_from_char_returns_some_empty_match() {
        let re = build_pattern("x*", true, true, false).unwrap();
        // text は3文字なので from_char=3 はちょうど末尾
        let m = highlight_match_from("abc", &re, false, 10, 3).unwrap();
        assert_eq!(m.highlighted, "...\x01\x02");
        assert_eq!(m.start, 3);
        assert_eq!(m.end, 3);
    }

    /// missed: src/matcher.rs:230（現在行では該当箇所参照）
    /// `let ce_norm = (e_char_norm + context).min(...)` の `+`→`*`。
    /// マッチ終端が far away で min によるクランプが効かない位置に置き、
    /// 加算と乗算で結果が明確に分かれる値を選んで弁別する。
    #[test]
    fn highlight_match_from_context_end_uses_addition_not_multiplication() {
        let text = format!("{}X{}", "a".repeat(20), "b".repeat(40));
        let re = build_pattern("X", true, true, false).unwrap();
        let m = highlight_match_from(&text, &re, false, 5, 0).unwrap();
        assert_eq!(
            m.highlighted,
            format!("...{}\x01X\x02{}...", "a".repeat(5), "b".repeat(5))
        );
        assert_eq!(m.start, 20);
        assert_eq!(m.end, 21);
    }

    /// missed: `if orig_cs > 0 || from_char > 0 { "..." を付ける }` の
    /// `||`→`&&`、両辺の `>`→`==`/`<`/`>=`（計7ミューテーション）。
    /// 真理値表の3点（両方false／片方だけtrue×2）で全パターンを弁別する。
    #[test]
    fn highlight_match_from_leading_ellipsis_truth_table() {
        let re = build_pattern("X", true, true, false).unwrap();

        // (1) orig_cs == 0 かつ from_char == 0 → 先頭に "..." は付かない
        let text1 = format!("X{}", "a".repeat(8));
        let m1 = highlight_match_from(&text1, &re, false, 10, 0).unwrap();
        assert!(
            !m1.highlighted.starts_with("..."),
            "got: {:?}",
            m1.highlighted
        );

        // (2) orig_cs > 0（context越えで切り出し）かつ from_char == 0 → 先頭に "..."
        let text2 = format!("{}X{}", "a".repeat(10), "b".repeat(5));
        let m2 = highlight_match_from(&text2, &re, false, 5, 0).unwrap();
        assert!(
            m2.highlighted.starts_with("..."),
            "got: {:?}",
            m2.highlighted
        );

        // (3) orig_cs == 0（スライス内では先頭）かつ from_char > 0 → 先頭に "..."
        let text3 = format!("{}X{}", "a".repeat(5), "b".repeat(5));
        let m3 = highlight_match_from(&text3, &re, false, 3, 5).unwrap();
        assert!(
            m3.highlighted.starts_with("..."),
            "got: {:?}",
            m3.highlighted
        );
    }

    /// missed: `if orig_ce < orig_chars.len() { "..." を付ける }` の
    /// `<`→`==`/`>`/`<=`（計3ミューテーション）。
    #[test]
    fn highlight_match_from_trailing_ellipsis_boundary() {
        let re = build_pattern("X", true, true, false).unwrap();

        // orig_ce < len（末尾まで届かず途中で切れる）→ 末尾に "..."
        let text_a = format!("X{}", "a".repeat(10));
        let m_a = highlight_match_from(&text_a, &re, false, 3, 0).unwrap();
        assert!(
            m_a.highlighted.ends_with("..."),
            "got: {:?}",
            m_a.highlighted
        );

        // orig_ce == len ちょうど（末尾に届く）→ "..." は付かない
        let text_b = format!("X{}", "a".repeat(3));
        let m_b = highlight_match_from(&text_b, &re, false, 3, 0).unwrap();
        assert!(
            !m_b.highlighted.ends_with("..."),
            "got: {:?}",
            m_b.highlighted
        );
    }

    #[test]
    fn fuzzy_pdf_pattern_backslash_is_literal() {
        // fuzzy モードで use_regex=false のとき '\' がリテラルとして扱われること（Windowsパス）
        let re = build_fuzzy_pdf_pattern(r"C:\Data", false, true, false).unwrap();
        assert!(re.is_match(r"C:\Data"));
        // fuzzy: 文字間に空白を挟んでもマッチする
        assert!(re.is_match(r"C : \ Data"));
        assert!(!re.is_match("C/Data")); // バックスラッシュはリテラル
    }

    // ─── split_search_terms ───

    /// `;` を含まない生文字列は、そのまま1語として扱う（前後スペースも保持）。
    /// `crates/gui/src/app.rs` の「生入力をそのまま格納（前後スペースも保持）」の
    /// 契約を `split_search_terms` を挟んでも維持する回帰テスト。
    #[test]
    fn split_search_terms_no_semicolon_returns_whole_string_as_single_term() {
        assert_eq!(
            split_search_terms("  hello world  ", false),
            vec!["  hello world  "]
        );
        assert_eq!(split_search_terms("hello", true), vec!["hello"]);
    }

    #[test]
    fn split_search_terms_splits_on_semicolon_and_trims_and_drops_empty() {
        assert_eq!(split_search_terms("a; b ;;c", false), vec!["a", "b", "c"]);
    }

    #[test]
    fn split_search_terms_all_empty_parts_returns_empty_vec() {
        let empty: Vec<String> = Vec::new();
        assert_eq!(split_search_terms(";", false), empty);
        assert_eq!(split_search_terms(" ; ", false), empty);
    }

    /// `\;`（バックスラッシュ+セミコロン）は区切りにならず、非正規表現モードでは
    /// アンエスケープされてリテラルの `;` を含む語になる。
    #[test]
    fn split_search_terms_escaped_semicolon_kept_literal_in_non_regex_mode() {
        assert_eq!(split_search_terms(r"a\;b;c", false), vec!["a;b", "c"]);
    }

    /// 正規表現モードでは分割せず、入力をそのまま1語として返す（DP-SEARCH-1）。
    #[test]
    fn split_search_terms_regex_mode_does_not_split_on_semicolon() {
        assert_eq!(split_search_terms(r"\s*;", true), vec![r"\s*;"]);
        assert_eq!(split_search_terms(r"a\;b;c", true), vec![r"a\;b;c"]);
        assert_eq!(split_search_terms(";", true), vec![";"]);
    }

    #[test]
    fn split_search_terms_regex_mode_keeps_surrounding_spaces() {
        assert_eq!(split_search_terms(" a;b ", true), vec![" a;b "]);
    }

    #[test]
    fn split_filter_terms_regex_mode_trims_but_does_not_split() {
        assert_eq!(split_filter_terms(" a;b ", true), vec!["a;b"]);
        let empty: Vec<String> = Vec::new();
        assert_eq!(split_filter_terms("   ", true), empty);
        assert_eq!(split_filter_terms("", true), empty);
    }

    /// `\;` 単体は「`;` を含む」とみなして分割経路に入り、非正規表現モードでは
    /// アンエスケープされて1語 `";"` になる（語0個のエラーにはならない）。
    #[test]
    fn split_search_terms_only_escaped_semicolon_is_not_zero_terms() {
        assert_eq!(split_search_terms(r"\;", false), vec![";"]);
    }

    /// 正規表現モードでは式全体がそのまま regex に渡る（`;` で分割しない）ので、
    /// 利用者が書いた `\;` がリテラルの `;` として解釈されることの根拠
    /// （regex クレートの挙動の一次確認）。
    #[test]
    fn regex_crate_treats_backslash_semicolon_as_literal_semicolon() {
        let re = regex::Regex::new(r"\;").unwrap();
        assert!(re.is_match(";"));
    }

    // ─── split_filter_terms（除外パターン・ファイル除外パターン用） ───

    /// 検索パターン欄と違い、`;` が無くても常に trim される
    /// （前後スペース保持の契約は検索パターン欄だけのもの）。
    #[test]
    fn split_filter_terms_trims_even_without_semicolon() {
        assert_eq!(split_filter_terms("  secret  ", false), vec!["secret"]);
    }

    /// 空文字列（既定値）は「フィルタなし」= 空の Vec になること。
    /// `split_search_terms` のような「raw をそのまま1語」シュートカットを
    /// 使うと、既定値の空文字列が「空文字列にマッチする語」に化けて
    /// 除外パターン・ファイル除外パターンが常時発動してしまう回帰の防止。
    #[test]
    fn split_filter_terms_empty_string_returns_empty_vec() {
        let empty: Vec<String> = Vec::new();
        assert_eq!(split_filter_terms("", false), empty);
        assert_eq!(split_filter_terms("   ", false), empty);
    }

    #[test]
    fn split_filter_terms_splits_and_unescapes_like_split_search_terms() {
        assert_eq!(split_filter_terms(r"a\;b;c", false), vec!["a;b", "c"]);
    }

    // ─── build_combined_fuzzy_pdf_pattern ───

    /// 各パートが独立して fuzzy 変換（文字間 `\s*` 挿入）されたうえで結合されること。
    #[test]
    fn combined_fuzzy_pdf_pattern_matches_each_part_with_spaces() {
        let patterns = ["ABC", "XYZ"];
        let re = build_combined_fuzzy_pdf_pattern(&patterns, false, true, false).unwrap();
        assert!(
            re.is_match("A B C"),
            "1本目のパートが空白入りでマッチしない"
        );
        assert!(
            re.is_match("X Y Z"),
            "2本目のパートが空白入りでマッチしない"
        );
        assert!(!re.is_match("hello"), "無関係な文字列にマッチしてしまった");
    }

    /// `use_regex=true` のときは通常の `build_combined_pattern` と同じ動作
    /// （`\s*` を挿入しない）になること。
    #[test]
    fn combined_fuzzy_pdf_pattern_use_regex_passes_through() {
        let patterns = ["A.C"];
        let re = build_combined_fuzzy_pdf_pattern(&patterns, true, true, false).unwrap();
        assert!(re.is_match("ABC"));
        assert!(
            !re.is_match("A B C"),
            "正規表現モードでは \\s* を挿入しない"
        );
    }

    /// 個別パートの生パターンを渡す必要がある（結合後のエスケープ済み文字列を
    /// 再度 fuzzy 変換すると壊れる、というのがこの関数を新設した理由そのもの）。
    /// 特殊文字を含むパートでもリテラルとして機能することを確認する。
    #[test]
    fn combined_fuzzy_pdf_pattern_escapes_special_chars_per_part() {
        let patterns = ["a.b", "c+d"];
        let re = build_combined_fuzzy_pdf_pattern(&patterns, false, true, false).unwrap();
        assert!(
            re.is_match("a . b"),
            "'.' はリテラルかつ fuzzy でマッチするはず"
        );
        assert!(
            !re.is_match("axb"),
            "'.' がワイルドカード扱いになってしまった"
        );
        assert!(
            re.is_match("c + d"),
            "'+' はリテラルかつ fuzzy でマッチするはず"
        );
        assert!(!re.is_match("cd"), "'+' が量化子扱いになってしまった");
    }
}

/// 性質テスト（proptest）。手書きの例では試さない入力を機械に生成させる。
#[cfg(test)]
mod property_tests {
    use super::tests::clusters_with_map;
    use super::*;
    use proptest::prelude::*;

    /// 本文に使う文字。任意の Unicode だけでは正規化の境目（半角カナ＋濁点、結合文字、
    /// 1:N に展開される互換文字）をほとんど引かないので、それらを重み付きで混ぜる。
    fn text_char() -> impl Strategy<Value = char> {
        prop_oneof![
            4 => prop::char::range('a', 'z'),
            2 => prop::sample::select(vec!['A', 'Z', '0', '9', ' ', '.', '*', '+', '?', '(', ')', '[', ']', '{', '}', '|', '^', '$', '\\']),
            3 => prop::char::range('ぁ', 'ん'),
            3 => prop::char::range('ァ', 'ヶ'),
            3 => prop::char::range('ｦ', 'ﾝ'),
            2 => prop::sample::select(vec!['\u{FF9E}', '\u{FF9F}']),
            2 => prop::sample::select(vec!['Ａ', 'ｚ', '０', '　', '①', '㍻', 'ﬁ', '™']),
            1 => prop::sample::select(vec!['ß', '\u{212A}', 'İ', 'ᄀ', 'ᅡ', 'ᆨ', '가']),
            // スターター同士で合成する組（オリヤ文字 U+0B47 + U+0B3E → U+0B4B）と、
            // 合成されない結合記号を使う文字（タイ文字の母音・声調記号、デーヴァナーガリーのヴィラーマ）
            1 => prop::sample::select(vec!['\u{0B47}', '\u{0B3E}', 'ก', '\u{0E39}', '\u{0E48}', 'क', '\u{094D}', 'ष']),
            // いくつ並べても 1 つのまとまりになるスターター（キラト・ライ文字の母音記号）
            1 => prop::char::range('\u{16D67}', '\u{16D6A}'),
            1 => prop::sample::select(vec!['\u{16D63}', '\u{16D67}', '\u{16D68}']),
            // 結合文字（並べ替えの起きる組み合わせを含む: U+0315 は U+0300 より後ろに並ぶ）
            2 => prop::sample::select(vec!['\u{0300}', '\u{0301}', '\u{0302}', '\u{0315}', '\u{0323}', '\u{3099}', '\u{309A}']),
            // 印の制御文字（DP-PARSER-7）が本文にあると、印の取り出しが本物の印と取り違える
            1 => any::<char>().prop_filter("印の制御文字は除く", |c| !matches!(c, '\x01' | '\x02')),
        ]
    }

    /// 文字列全体への NFKC。「正規化後の文字単位」の基準として使う。
    fn nfkc(s: &[char]) -> String {
        normalize_pattern(&s.iter().collect::<String>())
    }

    proptest! {
        /// 本文側の正規化（位置対応表つき）は、検索語側と同じ「文字列全体への NFKC」になる。
        /// 対応表は正規化後の文字ごとに 1 つあり、元テキストの位置を前から順に指す。
        #[test]
        fn text_normalization_equals_whole_string_nfkc(
            chars in prop::collection::vec(text_char(), 0..40),
        ) {
            let text: String = chars.iter().collect();
            let n = clusters_with_map(&text);
            prop_assert_eq!(&n.text, &nfkc(&chars));
            prop_assert_eq!(normalize_text(&text), nfkc(&chars));
            prop_assert_eq!(n.char_map.len(), n.text.chars().count());
            prop_assert!(n.char_map.windows(2).all(|w| w[0] <= w[1]));
            prop_assert!(n.char_map.iter().all(|&i| i < chars.len()));
        }

        /// 正規表現オフの検索では、本文の部分文字列で検索すれば、その本文は必ずヒットする。
        /// パーサーの照合経路（`build_pattern` → `highlight_match`）をそのまま通す。
        ///
        /// 全角半角を無視するときは「正規化後の文字単位」で切った部分文字列だけを対象にする。
        /// 本文全体の NFKC が「前・語・後ろそれぞれの NFKC の連結」と一致する切り方がそれに当たる。
        /// `ｶﾞ`（正規化すると `ガ`）の中の `ｶ` や単独の濁点は、文字の途中で切っているので対象外。
        #[test]
        fn literal_search_finds_every_substring_of_the_text(
            chars in prop::collection::vec(text_char(), 1..40),
            range in (0usize..40, 1usize..40),
            case_sensitive in any::<bool>(),
            ignore_width in any::<bool>(),
        ) {
            let start = range.0 % chars.len();
            let end = (start + range.1).min(chars.len());
            let text: String = chars.iter().collect();
            let term: String = chars[start..end].iter().collect();
            if ignore_width {
                let pieces = [&chars[..start], &chars[start..end], &chars[end..]].map(nfkc).concat();
                prop_assume!(pieces == nfkc(&chars), "正規化後の文字の途中で切っている");
            }

            let re = build_pattern(&term, false, case_sensitive, ignore_width)
                .expect("リテラル検索のパターンは常にコンパイルできる");
            prop_assert!(
                highlight_match(&text, &re, ignore_width, MATCH_CONTEXT_CHARS).is_some(),
                "部分文字列で見つからない: text={:?} term={:?} case_sensitive={} ignore_width={}",
                text, term, case_sensitive, ignore_width
            );
        }

        /// ハイライトの印の中身（`\x01`〜`\x02`）だけを取り出して正規化しても、検索語に一致する。
        /// 一致が正規化のまとまり（`à` + U+0301 など）の途中で終わっても、印が空になったり
        /// 欠けたりしない。抜粋（`highlight_match`）と全文（`mark_all_matches`）の最初の印を見る。
        #[test]
        fn highlighted_mark_alone_matches_the_term(
            chars in prop::collection::vec(text_char(), 1..40),
            range in (0usize..40, 1usize..40),
            case_sensitive in any::<bool>(),
            ignore_width in any::<bool>(),
        ) {
            let start = range.0 % chars.len();
            let end = (start + range.1).min(chars.len());
            let text: String = chars.iter().collect();
            let term: String = chars[start..end].iter().collect();
            if ignore_width {
                let pieces = [&chars[..start], &chars[start..end], &chars[end..]].map(nfkc).concat();
                prop_assume!(pieces == nfkc(&chars), "正規化後の文字の途中で切っている");
            }
            let re = build_pattern(&term, false, case_sensitive, ignore_width)
                .expect("リテラル検索のパターンは常にコンパイルできる");

            let excerpt = highlight_match(&text, &re, ignore_width, MATCH_CONTEXT_CHARS)
                .expect("部分文字列は必ず見つかる（literal_search_finds_every_substring_of_the_text）");
            let full = mark_all_matches(&text, &re, ignore_width);
            for (kind, marked) in [("抜粋", &excerpt), ("全文", &full)] {
                let mark = marked
                    .split_once('\x01')
                    .and_then(|(_, rest)| rest.split_once('\x02'))
                    .map(|(inside, _)| inside);
                prop_assert!(
                    mark.is_some_and(|m| re.is_match(&normalize_for_match(m, ignore_width))),
                    "{}の印の中身が語に一致しない: marked={:?} text={:?} term={:?} case_sensitive={} ignore_width={}",
                    kind, marked, text, term, case_sensitive, ignore_width
                );
            }
        }
    }
}
