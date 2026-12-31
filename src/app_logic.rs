use std::path::PathBuf;

use rayon::prelude::*;

use crate::criteria::SearchCriteria;
use crate::office_opener::{OfficeApp, office_app};
use crate::result::{ItemType, MatchResult};
use crate::session::FormState;

/// 最大ファイルサイズの既定値（MB）。フォーム未入力／パース失敗時に使用。
const DEFAULT_MAX_FILE_SIZE_MB: u64 = 50;
/// 最大ファイルサイズの上限クランプ（MB）。10 GiB。
const MAX_FILE_SIZE_LIMIT_MB: u64 = 10_240;
/// 検索タイムアウトの既定値（秒）。フォーム未入力／パース失敗時に使用。
const DEFAULT_SEARCH_TIMEOUT_SECS: u64 = 60;
/// 検索タイムアウトの上限クランプ（秒）。1 日。
const MAX_SEARCH_TIMEOUT_SECS: u64 = 86_400;

/// UNCパス（\\server\share または //server/share 形式）かどうかを判定する。
///
/// Windows は `/` と `\` を同じ区切りとして扱うため、先頭 2 文字が区切り文字
/// （`\` か `/`）であれば、`\/server/share` のような混在形式も UNC とみなす。
///
/// NT 名前空間の接頭辞 `\??\` で始まるパスも拒否する。`\??\UNC\host\share` は 2 文字目が
/// `?` なので上の判定をすり抜ける。`\??\C:\...` のようなローカルの形も含め、
/// UNC かどうかを解析せずに丸ごと拒否するほうが単純で安全。
///
/// `start_search()` で UNC パス拒否ガード（G-1）として使われる。
/// SMB 認証による NTLM ハッシュ漏洩を防ぐため、UNC パスへの検索を拒否する。
pub fn is_unc_path(s: &str) -> bool {
    if s.starts_with(r"\??\") {
        return true;
    }
    let mut chars = s.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some('\\' | '/'), Some('\\' | '/'))
    )
}

/// 結果から直接開くと実行されうる拡張子（S-15）。小文字で比較する。
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "bat",
    "cmd",
    "com",
    "exe",
    "scr",
    "pif",
    "msi",
    "msp",
    "lnk",
    "url",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "cpl",
    "msc",
    "reg",
    "jar",
    "gadget",
    "application",
    "appref-ms",
    "py",
    "pyw",
    "ws",
    "wsc",
    "sct",
    "scf",
    "xll",
    "library-ms",
    "search-ms",
    "settingcontent-ms",
    // 関連付けで開くとコードを実行する
    "pyz",
    "pyzw",
    "wsb",
    "jnlp",
    "sh",
    "ahk",
    "au3",
    // UNC への接続で NTLM ハッシュを漏らしうる
    "theme",
    "themepack",
    "desktopthemepack",
    "searchconnector-ms",
    "rdp",
    "website",
    // 外部データや DDE を取り込む
    "iqy",
    "slk",
    // アプリのインストールを始める
    "appinstaller",
    // 再生リストの中の指定で、外部のホストへ接続する
    "asx",
    "wax",
    "wvx",
    "wmx",
    "m3u",
    "m3u8",
    "wpl",
    // 外部データを取り込む
    "odc",
    "dqy",
    "oqy",
    "rqy",
    // スクリプトやコードを実行する
    "rb",
    "rbw",
    "pl",
    "chm",
    "diagcab",
    // アプリやアドイン、更新プログラムを導入する
    "vsto",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "msu",
];

/// OS の関連付けで開くと「実行」になりうるファイルかどうかを判定する。
///
/// 検索結果のダブルクリック・Enter は `shell_open::open_path` に渡すため、`.bat` などをそのまま
/// 開くと実行されてしまう。該当するときは呼び出し側がファイルでなく親フォルダを開く。
/// Windows はファイル名末尾の `.` と空白を無視するため（`a.bat.` は `a.bat` として動く）、
/// 拡張子を取る前に取り除く。
///
/// 拡張子が CLSID の形（`{…}` の中が 16 進数と `-` だけ）の名前も該当とする。シェルが CLSID を
/// 種類として扱いうるための予防で、開いたときの Windows の動作は確認していない。
/// `議事録.{案 1}` のような名前は該当しない。
pub fn is_executable_file(path: &std::path::Path) -> bool {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy()) else {
        return false;
    };
    let name = name.trim_end_matches(['.', ' ']);
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    let clsid = ext.strip_prefix('{').and_then(|e| e.strip_suffix('}'));
    if clsid.is_some_and(|c| !c.is_empty() && c.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
    {
        return true;
    }
    let ext = ext.to_lowercase();
    EXECUTABLE_EXTENSIONS.contains(&ext.as_str())
}

/// 検索中断時のメッセージを生成する。
pub fn cancel_message(result_count: usize, elapsed_secs: f64) -> String {
    format!(
        "中断しました — {} 件の結果を表示中 ({:.1}秒)",
        result_count, elapsed_secs
    )
}

/// `natural_key` が数字連続部をゼロ埋めする桁数。
///
/// Excel の最大行番号は 1,048,576（7桁）、スライド番号は3桁程度のため 10 桁で足りる。
/// これを超える桁数の数字はゼロ埋めされず、その部分だけ辞書順比較に退化する（実害のない degrade）。
const NATURAL_KEY_DIGITS: usize = 10;

/// 数字の連続部分をゼロ埋めして、辞書順比較が数値順と一致するキーを作る。
///
/// 素の文字列比較では `"スライド10" < "スライド2"` / `"b10" < "b5"` となってしまうため、
/// ソートキー生成時にこの変換をかける。
///
/// 既知の制限: Excel の列記法（`AA1` と `B10`）は列文字の桁数を考慮しないため
/// `aa...` < `b...` の辞書順のままになる（変換前と同じ挙動で、退行ではない）。
fn natural_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut digits = String::new();

    // 数字連続部を貯めて、切れ目でゼロ埋めして書き出す
    let flush = |digits: &mut String, out: &mut String| {
        if !digits.is_empty() {
            for _ in digits.chars().count()..NATURAL_KEY_DIGITS {
                out.push('0');
            }
            out.push_str(digits);
            digits.clear();
        }
    };

    for c in s.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            flush(&mut digits, &mut out);
            out.push(c);
        }
    }
    flush(&mut digits, &mut out);
    out
}

/// 結果テーブルの列（一覧の 6 列）。
///
/// 表示定義（`crates/gui/src/results_view.rs` の `LIST_COLUMNS`）・ソートキー・タイブレーク連鎖・
/// セル描画がこの 1 つの型を共有する。以前は素の `usize` が 2 クレート 4 箇所に
/// 散っており、列を 1 つ挿入すると `TIEBREAK_COLS` が**サイレントに別の列を除外**した。
/// variant を足すと各所の `match` が非網羅になってコンパイルエラーになる。
///
/// 表示から消えた情報（シート・場所・種別）は列ではなく `KeyPart` の隠しキーとして
/// タイブレーク連鎖に残している（連鎖の終端性のため。`sort_keys` 参照）。
///
/// `from_index()` は egui_table の `col_nr`（`usize`）との境界でのみ使う。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum ResultColumn {
    /// 形式バッジ（`format_badge`）。
    Format,
    Folder,
    FileName,
    /// `location_label`（シートと場所を合わせた表示）。
    Location,
    /// A2（複数キーワード一括検索）: `;` 区切りで指定した語のうちヒットした語を
    /// `"; "` 区切りで列挙する列（`MatchResult::matched_terms`）。
    MatchedTerms,
    Match,
}

impl ResultColumn {
    /// テーブルの表示順。`LIST_COLUMNS` の並びと一致していること。
    pub const ALL: [ResultColumn; 6] = [
        ResultColumn::Format,
        ResultColumn::Folder,
        ResultColumn::FileName,
        ResultColumn::Location,
        ResultColumn::MatchedTerms,
        ResultColumn::Match,
    ];

    /// 表示順のインデックスから引く。範囲外は `None`。
    pub fn from_index(i: usize) -> Option<Self> {
        Self::ALL.get(i).copied()
    }

    /// ヘッダーにソートボタンを出すか。
    ///
    /// 該当箇所（`Match`）は自由文でソートの意味がないため対象外。
    /// 以前は「最後の列以外」という位置関係で表現していたため、列を末尾に
    /// 足すと該当箇所がソート可能になってしまう形だった。
    pub fn is_sortable(self) -> bool {
        self != ResultColumn::Match
    }
}

/// ソートキーの 1 要素。列に対応しない隠しキー（シート・場所・種別）も含む。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum KeyPart {
    Col(ResultColumn),
    Sheet,
    Loc,
    ItemType,
}

/// 隠しキーを含む 1 要素の生の値（`natural_key` をかける前。小文字化済み）。
fn key_part(r: &MatchResult, p: KeyPart) -> String {
    let path = std::path::Path::new(&r.file_name);
    match p {
        KeyPart::Col(ResultColumn::Format) => format_badge(&r.file_path).to_lowercase(),
        KeyPart::Col(ResultColumn::Folder) => path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
            .to_lowercase(),
        KeyPart::Col(ResultColumn::FileName) => path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
            .to_lowercase(),
        KeyPart::Col(ResultColumn::MatchedTerms) => r.matched_terms_label().to_lowercase(),
        // Location 列の先頭キーは `head_key` が Sheet と Loc から作る。
        // Match は選択列にならない（`is_sortable`）ので空キー。
        KeyPart::Col(ResultColumn::Location) | KeyPart::Col(ResultColumn::Match) => String::new(),
        KeyPart::Sheet => r.sheet_or_section.to_lowercase(),
        // xlsx のヘッダー/フッターはページ上の並び（左 → 中央 → 右 など）にする。
        // 表示名のままだと 中 < 右 < 左 の文字列順になるため（DP-XLSX-5）
        KeyPart::Loc => match r.item_type {
            ItemType::HeaderFooter => match crate::excel::xlsx::hf_location_rank(&r.location) {
                Some(rank) => format!("ヘッダー{rank:02}"),
                None => r.location.to_lowercase(),
            },
            _ => r.location.to_lowercase(),
        },
        KeyPart::ItemType => r.item_type.as_str().to_lowercase(),
    }
}

/// 選択列の先頭キー（常に 1 要素）。
///
/// Location は表示（`シート!場所` / `シート 場所`）に合わせて「シート → 場所」で比べたいので、
/// 2 つの `natural_key` を `\0` でつなぐ。`\0` はどの文字よりも小さく `natural_key` の出力に
/// 現れないため、連結した文字列の比較は「シートで比べ、同じなら場所で比べる」と一致する。
/// 先頭を 2 要素にしないのは、`compare_sort_keys`（先頭 1 要素だけ方向を適用）の意味を保つため。
fn head_key(r: &MatchResult, col: ResultColumn) -> String {
    match col {
        ResultColumn::Location => format!(
            "{}\u{0}{}",
            natural_key(&key_part(r, KeyPart::Sheet)),
            natural_key(&key_part(r, KeyPart::Loc))
        ),
        c => natural_key(&key_part(r, KeyPart::Col(c))),
    }
}

/// 選択列と同じ情報を持つ連鎖の要素か（重ねて積まない）。
fn is_same_as_head(p: KeyPart, col: ResultColumn) -> bool {
    match col {
        ResultColumn::Location => matches!(p, KeyPart::Sheet | KeyPart::Loc),
        c => p == KeyPart::Col(c),
    }
}

/// 暗黙のタイブレーク連鎖。フォルダ → ファイル名 → シート → 場所 → 種別 → ヒットした語。
///
/// シート・場所・種別は表示列ではないが、連鎖の終端性のために隠しキーとして残す（計画 D8）。
/// `Format` はファイル名の拡張子から決まるので入れない。
/// `Match`（該当箇所）は `sort_keys` が `highlighted` を終端キーとして別に積む。
///
/// 連鎖の網羅性は `tiebreak_chain_accounts_for_every_column` が固定している。
const TIEBREAK: [KeyPart; 6] = [
    KeyPart::Col(ResultColumn::Folder),
    KeyPart::Col(ResultColumn::FileName),
    KeyPart::Sheet,
    KeyPart::Loc,
    KeyPart::ItemType,
    KeyPart::Col(ResultColumn::MatchedTerms),
];

/// 結果テーブルのソートキー列を生成する。
///
/// 先頭が選択列（1 要素）、以降が固定順のタイブレークキー（`TIEBREAK` のうち選択列と
/// 同じ情報を除いたもの → 該当箇所）。長さは同じ `col` なら一定（`compare_sort_keys` の前提）。
///
/// **連鎖が必ず終端することが要件**: 検索結果は rayon ワーカーから mpsc で送られるため
/// `results` への到着順は実行ごとに非決定的で、同キー行を安定ソートで救うことができない
/// （`ARCHITECTURE.md`「非同期処理」）。見た目が同じ行でも `item_type` だけが違うことがあるため、
/// 表示列から消えたシート・場所・種別も隠しキーとして連鎖に含める。
/// 特にスライド本文マッチは `location` が空文字（`powerpoint/pptx.rs`）なので、
/// フォルダ〜場所までの連鎖では同一スライド内の全段落が同キーのままになる。
///
/// 終端キーに `full_value` ではなく `highlighted` を使う理由: `highlighted` は
/// `MATCH_CONTEXT_CHARS` と `elide_middle()` で長さに上限があるのに対し、`full_value` は
/// 段落・PDF ページ全体で無制限。この関数は全結果に対して1行1回呼ばれるため、
/// 行あたりのアロケーション量がそのままソート1回のコストになる
/// （実測値: `docs/PERFORMANCE.md`「結果テーブルのソート」）。
/// `highlighted` は該当箇所列の表示内容そのものなので、これで同値になる2行は
/// テーブルの全列で見分けがつかない。ただしキー列は `natural_key` で別ファイルが衝突しうるため、
/// 最終の決着は `file_path` の比較（`compare_keyed`）が付ける。理由は `ARCHITECTURE.md` DP-SORT-1。
///
/// 該当箇所は自由文で数値順の意味を持たないため `natural_key` はかけない。
pub fn sort_keys(r: &MatchResult, col: ResultColumn) -> Vec<String> {
    let mut keys = Vec::with_capacity(TIEBREAK.len() + 2);
    keys.push(head_key(r, col));
    keys.extend(
        TIEBREAK
            .iter()
            .filter(|&&p| !is_same_as_head(p, col))
            .map(|&p| natural_key(&key_part(r, p))),
    );
    // 終端キーは小文字化しない。該当箇所列は生の文字列を表示するので、そのまま比較したほうが
    // 見え方と一致し、大小しか違わない2行（case-sensitive 検索で到達しうる）も区別できる。
    keys.push(r.highlighted.clone());
    keys
}

/// `sort_keys` が返したキー列同士を比較する。
///
/// 先頭（選択列）だけが `ascending` に従い、**タイブレークキーは常に昇順**。
/// 降順ソート時に連鎖まで反転すると、各グループ内のファイル名が逆順に並んで
/// 直感に反するため（暗黙ソートの目的は「予測可能な並び」であって反転ではない）。
/// 前提: `a` と `b` は同じ `col` に対する `sort_keys` の戻り値であること。
/// 長さが違うと `zip` が短い方で止まり、推移性が壊れる（`["x"]` と `["x","1"]` が同値になる）。
/// 1回のソート内では `col` が固定なので長さも固定だが、その不変条件は呼び出し側にあるため
/// `debug_assert` で明示しておく。
pub fn compare_sort_keys(a: &[String], b: &[String], ascending: bool) -> std::cmp::Ordering {
    debug_assert_eq!(
        a.len(),
        b.len(),
        "compare_sort_keys は同じ col から作ったキー列同士でのみ比較できる"
    );
    let mut it = a.iter().zip(b.iter());
    // 先頭キーのみ方向を適用する
    if let Some((x, y)) = it.next() {
        let ord = if ascending { x.cmp(y) } else { y.cmp(x) };
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    for (x, y) in it {
        let ord = x.cmp(y);
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    std::cmp::Ordering::Equal
}

/// 添字つきキー `(sort_keys, 添字)` の比較。`compare_sort_keys` が同値なら `file_path` の
/// 生の文字列を**常に昇順**で比べる（`ARCHITECTURE.md` DP-SORT-1）。
///
/// キー配列に `file_path` を積まないのは、行あたりのアロケーションを増やさないため。
fn compare_keyed(
    results: &[MatchResult],
    a: &(Vec<String>, usize),
    b: &(Vec<String>, usize),
    ascending: bool,
) -> std::cmp::Ordering {
    compare_sort_keys(&a.0, &b.0, ascending)
        .then_with(|| results[a.1].file_path.cmp(&results[b.1].file_path))
}

/// 表示順キャッシュ第1段（並べ替え）のキー。
///
/// `sort_column` が `None` のときは到着順（未ソート、または検索中の並べ替え保留）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SortOrderKey {
    pub result_len: usize,
    pub sort_column: Option<ResultColumn>,
    pub ascending: bool,
}

/// 表示順キャッシュ第2段（絞り込み）のキー。
///
/// **第1段のキーを構造として含む**。この包含関係が二段キャッシュの不変条件であり、
/// 崩すと第1段だけが更新されて絞り込み結果が古いまま残る。以前はコメントで
/// 守っていたが、型で保てば `filter` の追加忘れがコンパイルエラーになる。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FilterOrderKey {
    pub sort: SortOrderKey,
    pub filter: String,
}

/// 表示順キャッシュ第1段: 並べ替え順を計算する。
///
/// `key.sort_column` が `None` なら到着順（`0..result_len`）をそのまま返す。
pub fn compute_sorted_order(results: &[MatchResult], key: &SortOrderKey) -> Vec<usize> {
    match key.sort_column {
        Some(col) => {
            let mut keyed: Vec<(Vec<String>, usize)> = (0..results.len())
                .into_par_iter()
                .map(|i| (sort_keys(&results[i], col), i))
                .collect();
            keyed.par_sort_unstable_by(|a, b| compare_keyed(results, a, b, key.ascending));
            keyed.into_iter().map(|(_, i)| i).collect()
        }
        // 未ソート時・検索中は到着順のまま
        None => (0..results.len()).collect(),
    }
}

/// 表示順キャッシュ第2段: 並べ替え済み順序をファイル名で絞り込む。
///
/// `sorted_order` を走査するだけなので全順序が保たれる
/// （「ソートしてから絞り込む」＝「絞り込んでからソートする」）。
/// `filter` が空なら素通し。比較は小文字化した部分一致。
pub fn filter_sorted_order(
    results: &[MatchResult],
    sorted_order: &[usize],
    filter: &str,
) -> Vec<usize> {
    let filter_lower = filter.to_lowercase();
    sorted_order
        .iter()
        .copied()
        .filter(|&i| {
            filter_lower.is_empty() || results[i].file_name.to_lowercase().contains(&filter_lower)
        })
        .collect()
}

/// 絞り込み結果から、重複を除いたファイル一覧を作る（ドリルダウン再検索の対象）。
///
/// 順序は `filtered` の並びを保つ（初出順）。
pub fn drilldown_files(results: &[MatchResult], filtered: &[usize]) -> Vec<PathBuf> {
    // 重複判定は借用した `&Path`（従来の `PathBuf` 等値と同じ比較）で行い、
    // `PathBuf` は初めて出たファイルにだけ作る。容量の上限 1024 は、ファイル数は
    // ヒット数より少ないことが多いので、ヒット数ぶんを一度に確保しすぎないため。
    let mut seen: std::collections::HashSet<&std::path::Path> =
        std::collections::HashSet::with_capacity(filtered.len().min(1024));
    let mut files = Vec::new();
    for &i in filtered {
        let p = std::path::Path::new(&results[i].file_path);
        if seen.insert(p) {
            files.push(p.to_path_buf());
        }
    }
    files
}

/// パスが長すぎる場合は先頭を省略して返す（「...末尾」形式）。
pub fn shorten_path(path: &str, max_chars: usize) -> String {
    let count = path.chars().count();
    if count <= max_chars {
        path.to_string()
    } else {
        let start = path
            .char_indices()
            .nth(count - max_chars)
            .map(|(i, _)| i)
            .unwrap_or(0);
        format!("...{}", &path[start..])
    }
}

/// 場所列クリックでコピーする文字列。
///
/// - Excel（xlsx/xlsm/xls）で `sheet_or_section` が空でなく、`location` がセル番地または
///   範囲（`B5` `$B$5` `A1:A10`）のとき: `シート名!場所`（Excel の名前ボックス等に貼れる形）。
/// - それ以外（Excel の図形・名前付き範囲などの非セル行、他形式すべて）:
///   `file_name`（表示中の相対パス）・`sheet_or_section`・`location` のうち、空文字と `-` を
///   除いたものを半角スペース 1 個でつなぐ。
pub fn location_copy_text(r: &MatchResult) -> String {
    if is_excel_cell_row(r) {
        return format!("{}!{}", r.sheet_or_section, r.location);
    }
    [
        r.file_name.as_str(),
        r.sheet_or_section.as_str(),
        r.location.as_str(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty() && *s != "-")
    .collect::<Vec<_>>()
    .join(" ")
}

/// Excel のセル行か（`シート!セル` 形式で表せる行）。`location_copy_text` と `location_label` で共有する。
fn is_excel_cell_row(r: &MatchResult) -> bool {
    office_app(std::path::Path::new(&r.file_path)) == Some(OfficeApp::Excel)
        && !r.sheet_or_section.is_empty()
        && is_cell_bound(&r.item_type)
        && is_cell_or_range(&r.location)
}

/// 結果表示の「場所」ラベル（ファイル名は含めない）。
///
/// Excel のセル行は `シート!場所`、それ以外は `sheet_or_section` と `location` のうち
/// 空と `-` を除いたものを半角スペースでつなぐ（`ページ1 行8`、`スライド12`、`65行`）。
pub fn location_label(r: &MatchResult) -> String {
    if is_excel_cell_row(r) {
        return format!("{}!{}", r.sheet_or_section, r.location);
    }
    [r.sheet_or_section.as_str(), r.location.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty() && *s != "-")
        .collect::<Vec<_>>()
        .join(" ")
}

/// 結果表示で場所の後ろに出す種別タグ。出さないときは `None`。
///
/// 本文は出さない。種別名が `sheet_or_section` または `location` と完全一致するときも
/// 出さない（pptx のコメントの `スライド2 コメント コメント` のような重なりを避ける）。
/// 部分一致（`ヘッダー` と `ヘッダー/フッター` など）は別の情報とみなして残す。
/// 表計算（xlsx / xls / ods）は比べない。シート名・図形名など利用者が付けた名前が
/// たまたま種別名と同じだと、セルの行とコメントの行が見分けられなくなるため。
pub fn kind_tag(r: &MatchResult) -> Option<&'static str> {
    if is_body_item(&r.item_type) {
        return None;
    }
    let tag = r.item_type.as_str();
    if format_badge(&r.file_path) == "XLS" {
        return Some(tag);
    }
    if tag == r.sheet_or_section || tag == r.location {
        return None;
    }
    Some(tag)
}

/// 本文とみなす種別か。本文以外は、結果表示で場所の後ろに種別タグを出す（出すかどうかの最終判断は `kind_tag`）。
///
/// ワイルドカード腕を足さないこと。バリアントを足したときに、ここが
/// 非網羅になって判断を強制するのが目的（計画 D5）。
pub fn is_body_item(t: &ItemType) -> bool {
    match t {
        ItemType::Paragraph
        | ItemType::Text
        | ItemType::Cell
        | ItemType::TableCell
        | ItemType::TextLine
        | ItemType::PdfContent => true,
        ItemType::Property
        | ItemType::TextBox
        | ItemType::DrawingTextBox
        | ItemType::HeaderFooter
        | ItemType::Comment
        | ItemType::Footnote
        | ItemType::Endnote
        | ItemType::RevisionDeleted
        | ItemType::Note
        | ItemType::Chart
        | ItemType::Header
        | ItemType::Footer
        | ItemType::SheetName
        | ItemType::Formula
        | ItemType::ConditionalFormat
        | ItemType::Diagram
        | ItemType::NamedRange
        | ItemType::DataValidation
        | ItemType::FieldCode
        | ItemType::TableName
        | ItemType::Slicer
        | ItemType::AltText
        | ItemType::SectionName
        | ItemType::BuildingBlock
        | ItemType::ShapeName => false,
    }
}

/// 形式バッジの文字ラベル。分類は `SearchController::summary()` と同じ
/// （`parser_registry::format_of`）なので、ツールバーの内訳と行のバッジが一致する。
pub fn format_badge(file_path: &str) -> &'static str {
    use crate::file_format::FileFormat;
    let ext = crate::parser_registry::ext_key(std::path::Path::new(file_path));
    match crate::parser_registry::format_of(&ext) {
        Some(FileFormat::Excel) => "XLS",
        Some(FileFormat::Word) => "DOC",
        Some(FileFormat::PowerPoint) => "PPT",
        Some(FileFormat::Pdf) => "PDF",
        Some(FileFormat::Text) | None => "TXT",
        // .doc/.ppt は COM 非実装で結果を返さない（DP-PARSER-6）。到達しても表示が崩れない値にする
        Some(FileFormat::LegacyUnsupported) => "OLD",
    }
}

/// 場所にセル参照 / sqref を入れる種別か。`src/excel/xlsx.rs`（Cell / Formula の `cell_ref`、
/// ConditionalFormat / DataValidation の `sqref`、Comment の `cell_ref`）と `xls.rs`（Cell）が
/// これらを location に渡す。Property・SheetName・NamedRange・ShapeName・Chart・HeaderFooter・
/// TableName・Slicer・DrawingTextBox・AltText はラベルや名前を入れるので含めない
/// （名前がたまたま `Rev1` のようなセル番地の形でも `!` 形式にしないため）。
fn is_cell_bound(t: &ItemType) -> bool {
    matches!(
        t,
        ItemType::Cell
            | ItemType::Formula
            | ItemType::ConditionalFormat
            | ItemType::DataValidation
            | ItemType::Comment
    )
}

/// セル番地（`B5` `$B$5`）または範囲（`A1:A10`）か。
fn is_cell_or_range(s: &str) -> bool {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^\$?[A-Za-z]{1,3}\$?[0-9]+(:\$?[A-Za-z]{1,3}\$?[0-9]+)?$")
            .expect("固定パターン")
    });
    RE.is_match(s)
}

/// "YYYY-MM-DD" 形式の文字列を NaiveDate にパースする。空文字または不正な形式は None。
pub fn parse_naive_date(s: &str) -> Option<chrono::NaiveDate> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

/// 条件チップ 1 つぶんの表示状態。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChipState {
    pub summary: String,
    pub modified: bool,
}

/// 入力部の条件チップ 4 つの表示状態。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChipSummary {
    pub types: ChipState,
    pub exclude: ChipState,
    pub options: ChipState,
    pub advanced: ChipState,
}

impl ChipSummary {
    /// 「既定に戻す」を出すか。
    pub fn any_modified(&self) -> bool {
        self.types.modified
            || self.exclude.modified
            || self.options.modified
            || self.advanced.modified
    }
}

/// 文字列欄が既定から変わっているか。前後の空白は無視する（空白だけ＝既定の空）。
pub fn text_changed(value: &str, default: &str) -> bool {
    value.trim() != default.trim()
}

fn count_summary(changed: usize) -> ChipState {
    ChipState {
        summary: if changed == 0 {
            "既定".to_string()
        } else {
            format!("{changed} 件変更")
        },
        modified: changed > 0,
    }
}

/// 正規表現モードで「既定」とみなす (case_sensitive, distinguish_width)。
///
/// 正規表現を ON にするとこの 2 つが true になる（`apply_regex_toggle`）。
/// それを変更と数えると、正規表現を ON にしただけでオプションが「2 件変更」になる。
fn option_defaults(use_regex: bool) -> (bool, bool) {
    if use_regex {
        (true, true)
    } else {
        let d = FormState::default();
        (d.case_sensitive, d.distinguish_width)
    }
}

/// 条件チップ 4 つの要約と「既定から変わったか」を求める。
///
/// フィールドとチップの対応は計画 D2 の表が正典。`FormState` を `..` なしで
/// 分割代入しているので、フィールドを足すとここがコンパイルエラーになり、
/// どのチップに属するか（あるいはどれにも属さないか）の判断を強制する。
pub fn chip_summary(form: &FormState) -> ChipSummary {
    let FormState {
        // チップ外（行 1・行 2）
        folder_path: _,
        search_pattern: _,
        use_regex,
        // 種別
        target_excel,
        target_word,
        target_powerpoint,
        target_pdf,
        target_text,
        include_subfolders,
        // 除外
        exclude_pattern,
        file_not_contains,
        // オプション
        case_sensitive,
        distinguish_width,
        skip_strikethrough,
        exclude_hidden,
        pdf_fuzzy_whitespace,
        include_formulas,
        // 詳細
        filename_filter,
        exclude_filter,
        exclude_folder_pattern,
        modified_after_str,
        modified_before_str,
        max_file_size_mb_str,
        search_timeout_str,
        max_search_threads,
    } = form;
    let d = FormState::default();

    // ─ 種別 ─
    let kinds = [
        (*target_excel, "Excel"),
        (*target_word, "Word"),
        (*target_powerpoint, "PPT"),
        (*target_pdf, "PDF"),
        (*target_text, "テキスト"),
    ];
    let on: Vec<&str> = kinds.iter().filter(|(b, _)| *b).map(|(_, n)| *n).collect();
    let mut types_summary = match on.len() {
        5 => "すべて".to_string(),
        0 => "なし".to_string(),
        1 | 2 => on.join("・"),
        n => format!("{n} 種"),
    };
    if !include_subfolders {
        types_summary.push_str("・直下のみ");
    }
    let types = ChipState {
        summary: types_summary,
        modified: on.len() != kinds.len() || *include_subfolders != d.include_subfolders,
    };

    // ─ 除外 ─
    let mut parts = Vec::new();
    if text_changed(exclude_pattern, &d.exclude_pattern) {
        let n = crate::matcher::split_filter_terms(exclude_pattern, *use_regex).len();
        parts.push(format!("行 {n}"));
    }
    if text_changed(file_not_contains, &d.file_not_contains) {
        let n = crate::matcher::split_filter_terms(file_not_contains, *use_regex).len();
        parts.push(format!("ファイル {n}"));
    }
    let exclude = ChipState {
        modified: !parts.is_empty(),
        summary: if parts.is_empty() {
            "なし".to_string()
        } else {
            parts.join("・")
        },
    };

    // ─ オプション ─
    let (dcs, ddw) = option_defaults(*use_regex);
    let options = count_summary(
        [
            *case_sensitive != dcs,
            *distinguish_width != ddw,
            *skip_strikethrough != d.skip_strikethrough,
            *exclude_hidden != d.exclude_hidden,
            *pdf_fuzzy_whitespace != d.pdf_fuzzy_whitespace,
            *include_formulas != d.include_formulas,
        ]
        .iter()
        .filter(|b| **b)
        .count(),
    );

    // ─ 詳細 ─
    let advanced = count_summary(
        [
            text_changed(filename_filter, &d.filename_filter),
            text_changed(exclude_filter, &d.exclude_filter),
            text_changed(exclude_folder_pattern, &d.exclude_folder_pattern),
            text_changed(modified_after_str, &d.modified_after_str),
            text_changed(modified_before_str, &d.modified_before_str),
            text_changed(max_file_size_mb_str, &d.max_file_size_mb_str),
            text_changed(search_timeout_str, &d.search_timeout_str),
            *max_search_threads != d.max_search_threads,
        ]
        .iter()
        .filter(|b| **b)
        .count(),
    );

    ChipSummary {
        types,
        exclude,
        options,
        advanced,
    }
}

/// 「既定に戻す」: チップが扱う 4 グループを既定へ戻す。
///
/// フォルダ・パターン・正規表現（行 1・行 2 の値）は保つ。正規表現 ON のままなら、
/// case_sensitive / distinguish_width は正規表現モードの既定（true）にする
/// （`apply_session` の補正と同じ不変条件）。
pub fn reset_chip_groups(form: &mut FormState) {
    let folder_path = std::mem::take(&mut form.folder_path);
    let search_pattern = std::mem::take(&mut form.search_pattern);
    let use_regex = form.use_regex;
    *form = FormState {
        folder_path,
        search_pattern,
        use_regex,
        ..FormState::default()
    };
    let (cs, dw) = option_defaults(use_regex);
    form.case_sensitive = cs;
    form.distinguish_width = dw;
}

/// `.*` トグルを押した直後に呼ぶ。`form.use_regex` はトグル後の値。
///
/// ON: 大文字小文字・全角半角を「区別する」にする。OFF: 無条件に既定（区別しない）へ戻す
/// （正規表現 ON 中に case_sensitive を手で変えていた場合も含む）。
pub fn apply_regex_toggle(form: &mut FormState) {
    let (cs, dw) = option_defaults(form.use_regex);
    form.case_sensitive = cs;
    form.distinguish_width = dw;
}

/// UIフォームフィールドから SearchCriteria を組み立てる。
/// actual_pattern / actual_exclude は start_search でエスケープ済みの値を渡す。
pub fn build_criteria(
    form: &FormState,
    actual_pattern: String,
    actual_exclude: String,
    restrict_to_files: Vec<PathBuf>,
) -> SearchCriteria {
    SearchCriteria {
        folder_path: PathBuf::from(form.folder_path.trim()),
        search_pattern: actual_pattern,
        exclude_pattern: actual_exclude,
        use_regex: form.use_regex,
        case_sensitive: form.case_sensitive,
        distinguish_width: form.distinguish_width,
        skip_strikethrough: form.skip_strikethrough,
        include_formulas: form.include_formulas,
        pdf_fuzzy_whitespace: form.pdf_fuzzy_whitespace,
        include_subfolders: form.include_subfolders,
        exclude_hidden: form.exclude_hidden,
        target_excel: form.target_excel,
        target_word: form.target_word,
        target_powerpoint: form.target_powerpoint,
        target_pdf: form.target_pdf,
        target_text: form.target_text,
        filename_filter: form.filename_filter.trim().to_string(),
        exclude_filter: form.exclude_filter.trim().to_string(),
        exclude_folder_pattern: form.exclude_folder_pattern.trim().to_string(),
        file_not_contains: form.file_not_contains.trim().to_string(),
        modified_after: parse_naive_date(&form.modified_after_str),
        modified_before: parse_naive_date(&form.modified_before_str),
        max_file_size_mb: form
            .max_file_size_mb_str
            .trim()
            .parse::<u64>()
            .unwrap_or(DEFAULT_MAX_FILE_SIZE_MB)
            .min(MAX_FILE_SIZE_LIMIT_MB),
        search_timeout_secs: form
            .search_timeout_str
            .trim()
            .parse::<u64>()
            .unwrap_or(DEFAULT_SEARCH_TIMEOUT_SECS)
            .min(MAX_SEARCH_TIMEOUT_SECS),
        // max_search_threads のクランプは呼び出し元（apply_session）の責務。
        // build_criteria はフォーム値をそのまま渡す。
        max_search_threads: form.max_search_threads,
        restrict_to_files,
    }
}

/// エラー表示に含める、外から来た文字列の文字数の上限。
const MAX_DISPLAY_INPUT_CHARS: usize = 200;

/// エラー表示に含める、外から来た文字列を `MAX_DISPLAY_INPUT_CHARS` 文字で切る。
/// 切ったら末尾に `…` を付ける。
pub fn truncate_for_display(s: &str) -> std::borrow::Cow<'_, str> {
    match s.char_indices().nth(MAX_DISPLAY_INPUT_CHARS) {
        Some((end, _)) => format!("{}…", &s[..end]).into(),
        None => s.into(),
    }
}

/// セッション JSON の読み込みに成功したときの状態欄の文言。
/// サイズ上限かタイムアウトが 0（無制限）なら、続けて知らせる。
pub fn session_loaded_message(form: &FormState) -> String {
    // 0 の解釈は `build_criteria` に合わせる
    let unlimited = |s: &str| s.trim().parse::<u64>() == Ok(0);
    let names: Vec<&str> = [
        ("サイズ上限", &form.max_file_size_mb_str),
        ("タイムアウト", &form.search_timeout_str),
    ]
    .into_iter()
    .filter(|(_, value)| unlimited(value))
    .map(|(name, _)| name)
    .collect();
    let mut msg = "検索条件を読み込みました".to_string();
    if !names.is_empty() {
        msg.push_str(&format!("（注意: {}が無制限です）", names.join("と")));
    }
    msg
}

/// セッション JSON の読み込みに失敗したときの状態欄の文言。
pub fn session_load_error_message(err: &std::io::Error) -> String {
    // serde のエラー文にはファイル内の文字列が入るので切り詰める
    format!("読み込みエラー: {}", truncate_for_display(&err.to_string()))
}

/// 結果表示の 1 行（ファイル別グループ表示）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultRow {
    /// `first`: グループで最初に並ぶヒットの `results` インデックス（見出しの表示に使う）。
    /// `count`: `visible` に含まれるそのファイルのヒット数。
    FileHeader {
        first: usize,
        count: usize,
        collapsed: bool,
    },
    Hit {
        index: usize,
    },
}

/// グループとグループ内ヒットの並べ方。
///
/// 描画側は「検索中は一覧表示・完了時に Sorted のグループ表示」を採る（spec §3.1）。
/// 別案（検索中も Arrival でグループ表示）へは、描画側の分岐 1 か所で切り替えられる。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GroupOrder {
    /// パスの自然順（`sort_keys(r, Folder)` の昇順。グループ内も同じキー）。
    Sorted,
    /// `visible` 内の初出順（グループ内も `visible` の順）。
    Arrival,
}

thread_local! {
    static FOLDER_SORT_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// これまでにこのスレッドで走ったファイル別表示用ソートの回数（診断用）。
/// 「打鍵や ▼/▶ で全件ソートが走らない」ことをテストで確かめるために公開している。
pub fn folder_sort_runs() -> usize {
    FOLDER_SORT_RUNS.with(|c| c.get())
}

/// `indices` を Folder・昇順に並べ替える。ファイル別表示のソートはすべてここを通る。
fn sort_by_folder(results: &[MatchResult], indices: impl Iterator<Item = usize>) -> Vec<usize> {
    FOLDER_SORT_RUNS.with(|c| c.set(c.get() + 1));
    let indices: Vec<usize> = indices.collect();
    let mut keyed: Vec<(Vec<String>, usize)> = indices
        .into_par_iter()
        .map(|i| (sort_keys(&results[i], ResultColumn::Folder), i))
        .collect();
    keyed.par_sort_unstable_by(|a, b| compare_keyed(results, a, b, true));
    keyed.into_iter().map(|(_, i)| i).collect()
}

/// ファイル別表示（`GroupOrder::Sorted`）の並び: 全結果を Folder・昇順に並べた順序。
///
/// 並びは並べ替え列に依存しない。結果の件数が変わったとき（と検索完了時）にだけ
/// 計算し、絞り込みは `filter_sorted_order` で、▼/▶ は `bundle_grouped_rows` だけで済ませる
/// （`ARCHITECTURE.md` DP-SORT-10）。
pub fn compute_folder_order(results: &[MatchResult]) -> Vec<usize> {
    sort_by_folder(results, 0..results.len())
}

/// 並べ終えたインデックス（`ordered`）を `file_path` で束ねて行にする。ソートはしない（O(n)）。
///
/// グループは `ordered` での初出順、グループ内のヒットも `ordered` の順。
/// Sorted の並びでも、`natural_key` が衝突する名前（「資料1」と「資料01」）では
/// 別ファイルのヒットが交互に並びうるため、連続を仮定せず `file_path` の索引で束ねる。
pub fn bundle_grouped_rows(
    results: &[MatchResult],
    ordered: &[usize],
    collapsed: &std::collections::HashSet<String>,
) -> Vec<ResultRow> {
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    let mut pos: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for &i in ordered {
        let key = results[i].file_path.as_str();
        let g = *pos.entry(key).or_insert_with(|| {
            groups.push((key, Vec::new()));
            groups.len() - 1
        });
        groups[g].1.push(i);
    }

    let mut rows = Vec::with_capacity(groups.len() + ordered.len());
    for (path, hits) in groups {
        let is_collapsed = collapsed.contains(path);
        rows.push(ResultRow::FileHeader {
            first: hits[0],
            count: hits.len(),
            collapsed: is_collapsed,
        });
        if !is_collapsed {
            rows.extend(hits.into_iter().map(|index| ResultRow::Hit { index }));
        }
    }
    rows
}

/// 見えている行の中に、開いている（`collapsed == false` の）見出し行が 1 つでもあるか。
///
/// ファイル別表示の表ヘッダーの一括トグルのラベルを決める。1 つでも開いていれば
/// 「すべて折りたたむ」、全部閉じていれば（見出し行が 0 のときも）「すべて展開」を出す。
pub fn any_group_expanded(rows: &[ResultRow]) -> bool {
    rows.iter().any(|r| {
        matches!(
            r,
            ResultRow::FileHeader {
                collapsed: false,
                ..
            }
        )
    })
}

/// キーボードで選択を動かす操作（spec 2026-10-10 §3.2）。`PageUp` / `PageDown` は表示行数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionMove {
    Up,
    Down,
    PageUp(usize),
    PageDown(usize),
    Home,
    End,
}

/// キーボードで選択を動かした先を返す。戻り値は `(results のインデックス, 行番号)`。
///
/// `rows` は表示行ごとの「ヒット行ならその `results` インデックス、見出し行なら `None`」。
/// 一覧は全行が `Some`、ファイル別は `ResultRow::Hit` が `Some`・`FileHeader` が `None`。
/// - 端では止まる（回り込まない）。
/// - `PageUp` / `PageDown` は行番号で n 行（最低 1）動いてから、進む方向の最寄りのヒット行に寄せる。
///   進む方向に無ければ逆方向に寄せる。見出し行を 1 行と数えるので、1 画面ぶんと送り幅がそろう。
/// - `current` が `None` か `rows` に無い（絞り込み・折りたたみで隠れた）ときは、`End` は最後、
///   それ以外は最初のヒット行。
/// - ヒット行が無ければ `None`。
pub fn navigate_selection(
    rows: &[Option<usize>],
    current: Option<usize>,
    mv: SelectionMove,
) -> Option<(usize, usize)> {
    let hit = |r: usize| rows[r].map(|i| (i, r));
    let first = || (0..rows.len()).find_map(hit);
    let last = || (0..rows.len()).rev().find_map(hit);
    let Some(cur) = current.and_then(|c| rows.iter().position(|r| *r == Some(c))) else {
        return match mv {
            SelectionMove::End => last(),
            _ => first(),
        };
    };
    let stay = Some((rows[cur]?, cur));
    match mv {
        SelectionMove::Up => (0..cur).rev().find_map(hit).or(stay),
        SelectionMove::Down => (cur + 1..rows.len()).find_map(hit).or(stay),
        SelectionMove::Home => first(),
        SelectionMove::End => last(),
        SelectionMove::PageDown(n) => {
            let t = cur.saturating_add(n.max(1)).min(rows.len() - 1);
            (t..rows.len())
                .find_map(hit)
                .or_else(|| (0..t).rev().find_map(hit))
        }
        SelectionMove::PageUp(n) => {
            let t = cur.saturating_sub(n.max(1));
            (0..=t)
                .rev()
                .find_map(hit)
                .or_else(|| (t + 1..rows.len()).find_map(hit))
        }
    }
}

/// 可視行（`visible`）から行を作る。`Sorted` ではその場で全件ソートする（O(n log n)）ので、
/// 画面の更新経路（`AppState::refresh_view_order`）では使わず、`compute_folder_order` の
/// キャッシュと `bundle_grouped_rows` を使う。こちらは単発の構築と、等価性テストの基準用。
pub fn build_grouped_rows(
    results: &[MatchResult],
    visible: &[usize],
    collapsed: &std::collections::HashSet<String>,
    order: GroupOrder,
) -> Vec<ResultRow> {
    match order {
        GroupOrder::Arrival => bundle_grouped_rows(results, visible, collapsed),
        GroupOrder::Sorted => {
            let ordered = sort_by_folder(results, visible.iter().copied());
            bundle_grouped_rows(results, &ordered, collapsed)
        }
    }
}

// ─── 対象外・スキップの一覧 ───

/// 一覧の 1 理由ぶん。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReasonGroup {
    pub reason: String,
    /// この理由の項目の添字（入力に対するもの）。パス順。
    pub indices: Vec<usize>,
}

/// 対象外の一覧の 1 行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkippedRow {
    /// `group` は `group_by_reason` の結果の添字。
    Header { group: usize, expanded: bool },
    /// `index` は入力の添字。
    File { index: usize },
}

thread_local! {
    static SKIPPED_BUILD_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// これまでにこのスレッドで走った、一覧の並べ替えと行の組み立ての回数（診断用）。
/// 毎フレーム作り直していないことをテストで確かめるために公開している。
pub fn skipped_build_runs() -> usize {
    SKIPPED_BUILD_RUNS.with(|c| c.get())
}

fn count_skipped_build() {
    SKIPPED_BUILD_RUNS.with(|c| c.set(c.get() + 1));
}

/// (パス, 理由) の添字を、パス順（大文字小文字を区別しない。同じなら元の文字列順）に並べる。
/// 同じパスの項目は届いた順を保つ。
pub fn path_order(items: &[(String, String)]) -> Vec<usize> {
    count_skipped_build();
    let mut order: Vec<usize> = (0..items.len()).collect();
    // 安定ソートなので、同じパスは添字順のまま残る
    order.par_sort_by_cached_key(|&i| (items[i].0.to_lowercase(), items[i].0.as_str()));
    order
}

/// (パス, 理由) を理由ごとにまとめる。件数の多い順、同数なら理由の文字列順。
pub fn group_by_reason(items: &[(String, String)]) -> Vec<ReasonGroup> {
    let mut groups: Vec<ReasonGroup> = Vec::new();
    let mut positions: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for index in path_order(items) {
        let reason = items[index].1.as_str();
        let group = *positions.entry(reason).or_insert_with(|| {
            groups.push(ReasonGroup {
                reason: reason.to_owned(),
                indices: Vec::new(),
            });
            groups.len() - 1
        });
        groups[group].indices.push(index);
    }
    groups.sort_by(|a, b| {
        b.indices
            .len()
            .cmp(&a.indices.len())
            .then_with(|| a.reason.cmp(&b.reason))
    });
    groups
}

/// 一覧の表示行を作る。`open` にある理由は、見出しの下にファイルの行を並べる。
pub fn skipped_rows(
    groups: &[ReasonGroup],
    open: &std::collections::HashSet<String>,
) -> Vec<SkippedRow> {
    count_skipped_build();
    let mut rows = Vec::new();
    for (group, g) in groups.iter().enumerate() {
        let expanded = open.contains(&g.reason);
        rows.push(SkippedRow::Header { group, expanded });
        if expanded {
            rows.extend(g.indices.iter().map(|&index| SkippedRow::File { index }));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::result::ItemType;
    use crate::session::FormState;
    use std::collections::HashSet;

    #[test]
    fn truncate_for_display_keeps_200_chars_and_marks_the_cut() {
        let exact = "あ".repeat(200);
        assert_eq!(truncate_for_display(&exact), exact.as_str());
        let over = "あ".repeat(201);
        assert_eq!(truncate_for_display(&over), format!("{exact}…"));
        assert_eq!(truncate_for_display(""), "");
    }

    #[test]
    fn session_load_error_message_truncates_the_error_text() {
        let err = std::io::Error::other("あ".repeat(201));
        assert_eq!(
            session_load_error_message(&err),
            format!("読み込みエラー: {}…", "あ".repeat(200))
        );
    }

    #[test]
    fn session_loaded_message_names_the_unlimited_settings() {
        let message = |size: &str, timeout: &str| {
            session_loaded_message(&FormState {
                max_file_size_mb_str: size.into(),
                search_timeout_str: timeout.into(),
                ..Default::default()
            })
        };
        let plain = "検索条件を読み込みました";
        assert_eq!(message("50", "60"), plain);
        // 空や不正な値は既定値になる（`build_criteria`）ので、無制限ではない
        assert_eq!(message("", "abc"), plain);
        assert_eq!(
            message(" 0 ", "60"),
            format!("{plain}（注意: サイズ上限が無制限です）")
        );
        assert_eq!(
            message("50", "00"),
            format!("{plain}（注意: タイムアウトが無制限です）")
        );
        assert_eq!(
            message("0", "0"),
            format!("{plain}（注意: サイズ上限とタイムアウトが無制限です）")
        );
    }

    // ── is_unc_path ─────────────────────────────────────
    // 網羅的なテストは tests/integration/security.rs（S-9）にある。ミューテーション検査は
    // lib テストだけで判定する（.cargo/mutants.toml）ので、真偽の両側をここでも押さえる。

    #[test]
    fn unc_and_nt_namespace_paths_are_rejected_and_local_paths_are_not() {
        for s in [r"\\server\share", "//server/share", r"\??\UNC\host\share"] {
            assert!(is_unc_path(s), "{s} は UNC として拒否すること");
        }
        for s in [r"C:\work", r"C:\??\x", ""] {
            assert!(!is_unc_path(s), "{s} は拒否しないこと");
        }
    }

    // ── is_executable_file ──────────────────────────────

    #[test]
    fn executable_extensions_are_detected_case_insensitively() {
        for name in [
            "a.bat",
            "a.CMD",
            "a.Ps1",
            "a.vbs",
            "a.vbe",
            "a.js",
            "a.jse",
            "a.wsf",
            "a.wsh",
            "a.exe",
            "a.com",
            "a.scr",
            "a.msi",
            "a.msp",
            "a.lnk",
            "a.hta",
            "a.cpl",
            "a.pif",
            "a.reg",
            "a.jar",
            "a.url",
            "a.appref-ms",
            "a.msc",
            "a.gadget",
            "a.application",
        ] {
            assert!(
                is_executable_file(std::path::Path::new(&format!(r"C:\x\{name}"))),
                "{name} は実行系として扱うこと"
            );
        }
    }

    /// 関連付けで開くとコードを実行する・NTLM ハッシュを漏らしうる・外部データや DDE を
    /// 取り込む・アプリのインストールを始める拡張子（S-15）。
    #[test]
    fn extensions_that_run_code_or_leak_credentials_on_open_are_detected() {
        for name in [
            "a.theme",
            "a.themepack",
            "a.desktopthemepack",
            "b.searchConnector-ms",
            "c.pyz",
            "a.pyzw",
            "d.wsb",
            "a.rdp",
            "a.website",
            "a.iqy",
            "a.slk",
            "a.jnlp",
            "a.appinstaller",
            "e.sh",
            "a.ahk",
            "a.au3",
        ] {
            assert!(
                is_executable_file(std::path::Path::new(&format!(r"C:\x\{name}"))),
                "{name} は実行系として扱うこと"
            );
        }
    }

    /// 再生リスト・外部データ・スクリプト・導入の種類（S-15）。
    #[test]
    fn playlist_data_script_and_installer_extensions_are_detected() {
        for ext in [
            "asx",
            "wax",
            "wvx",
            "wmx",
            "m3u",
            "M3U8",
            "wpl",
            "odc",
            "dqy",
            "oqy",
            "rqy",
            "rb",
            "rbw",
            "pl",
            "chm",
            "diagcab",
            "vsto",
            "msix",
            "msixbundle",
            "appx",
            "appxbundle",
            "msu",
        ] {
            let name = format!("a.{ext}");
            assert!(
                is_executable_file(std::path::Path::new(&format!(r"C:\x\{name}"))),
                "{name} は実行系として扱うこと"
            );
        }
    }

    #[test]
    fn clsid_extensions_are_detected() {
        for name in [
            "報告書.{645FF040-5081-101B-9F08-00AA002F954E}",
            "a.{645ff040-5081-101b-9f08-00aa002f954e}. .",
        ] {
            assert!(
                is_executable_file(std::path::Path::new(&format!(r"C:\x\{name}"))),
                "{name:?} は実行系として扱うこと"
            );
        }
        for name in [
            "a.{b}.txt",
            "a.{645FF040",
            "a.645FF040}",
            "{a}",
            "a{.}b",
            "a.{}",
            // CLSID の形でない波括弧の名前は、ふつうのファイルとして開く
            "議事録.{案 1}",
            "a.{645FF040 5081}",
        ] {
            assert!(
                !is_executable_file(std::path::Path::new(&format!(r"C:\x\{name}"))),
                "{name:?} は実行系として扱わないこと"
            );
        }
    }

    /// Windows は末尾の `.` と空白を無視して開くため、これらも実行系とみなす。
    #[test]
    fn trailing_dots_and_spaces_do_not_hide_an_executable_extension() {
        for name in ["a.bat.", "a.bat ", "a.bat. .", "a.exe..."] {
            assert!(
                is_executable_file(std::path::Path::new(&format!(r"C:\x\{name}"))),
                "{name:?} は実行系として扱うこと"
            );
        }
    }

    #[test]
    fn document_and_text_files_are_not_executable() {
        for name in [
            "a.txt", "a.xlsx", "a.docx", "a.pdf", "a.md", "a.csv", "a.log", "a.ini", "bat",
            "a.batx", "exe", ".bat.txt", "noext",
        ] {
            assert!(
                !is_executable_file(std::path::Path::new(&format!(r"C:\x\{name}"))),
                "{name} は実行系として扱わないこと"
            );
        }
    }

    // ── any_group_expanded ──────────────────────────────

    fn header(collapsed: bool) -> ResultRow {
        ResultRow::FileHeader {
            first: 0,
            count: 1,
            collapsed,
        }
    }

    #[test]
    fn any_group_expanded_is_true_when_one_header_is_open() {
        let rows = [
            header(true),
            header(false),
            ResultRow::Hit { index: 0 },
            header(true),
        ];
        assert!(any_group_expanded(&rows));
    }

    #[test]
    fn any_group_expanded_is_false_when_all_headers_are_closed() {
        assert!(!any_group_expanded(&[header(true), header(true)]));
    }

    #[test]
    fn any_group_expanded_is_false_for_empty_rows() {
        assert!(!any_group_expanded(&[]));
    }

    #[test]
    fn any_group_expanded_ignores_hit_rows() {
        // ヒット行だけが残っている状態は、開いている見出し行ではない。
        assert!(!any_group_expanded(&[ResultRow::Hit { index: 0 }]));
    }

    // ── navigate_selection ──────────────────────────────

    use SelectionMove::*;

    /// 見出し行 = None、ヒット行 = Some(results インデックス)。
    /// 行: 0=見出し, 1=hit10, 2=hit11, 3=見出し, 4=hit20
    fn grouped_rows() -> Vec<Option<usize>> {
        vec![None, Some(10), Some(11), None, Some(20)]
    }

    #[test]
    fn navigate_down_and_up_skip_headers() {
        let rows = grouped_rows();
        assert_eq!(navigate_selection(&rows, Some(11), Down), Some((20, 4)));
        assert_eq!(navigate_selection(&rows, Some(20), Up), Some((11, 2)));
        assert_eq!(navigate_selection(&rows, Some(10), Down), Some((11, 2)));
    }

    #[test]
    fn navigate_stops_at_both_ends() {
        let rows = grouped_rows();
        assert_eq!(navigate_selection(&rows, Some(10), Up), Some((10, 1)));
        assert_eq!(navigate_selection(&rows, Some(20), Down), Some((20, 4)));
    }

    #[test]
    fn navigate_home_and_end() {
        let rows = grouped_rows();
        assert_eq!(navigate_selection(&rows, Some(20), Home), Some((10, 1)));
        assert_eq!(navigate_selection(&rows, Some(10), End), Some((20, 4)));
    }

    #[test]
    fn navigate_page_down_snaps_forward_from_a_header() {
        // 行 1 から 2 行先は行 3（見出し）→ 進む方向の最寄りは行 4
        let rows = grouped_rows();
        assert_eq!(
            navigate_selection(&rows, Some(10), PageDown(2)),
            Some((20, 4))
        );
    }

    #[test]
    fn navigate_page_up_snaps_backward_from_a_header() {
        // 行 4 から 1 行前は行 3（見出し）→ 進む方向（上）の最寄りは行 2
        let rows = grouped_rows();
        assert_eq!(
            navigate_selection(&rows, Some(20), PageUp(1)),
            Some((11, 2))
        );
    }

    #[test]
    fn navigate_page_up_snaps_forward_when_nothing_is_above() {
        // 行 2 から 5 行前は行 0（先頭・見出し）。上にヒット行は無い → 下の最寄り（行 1）
        let rows = grouped_rows();
        assert_eq!(
            navigate_selection(&rows, Some(11), PageUp(5)),
            Some((10, 1))
        );
    }

    #[test]
    fn navigate_page_down_clamps_at_the_end() {
        // 末尾の見出し行に着き、下にヒット行が無い → 上の最寄り
        let rows = vec![None, Some(1), Some(2), None];
        assert_eq!(
            navigate_selection(&rows, Some(1), PageDown(10)),
            Some((2, 2))
        );
    }

    #[test]
    fn navigate_page_down_with_a_huge_page_does_not_overflow() {
        let rows = vec![Some(1), Some(2)];
        assert_eq!(
            // cur = 1（行番号）。cur = 0 だと `0 + usize::MAX` で桁あふれしない。
            navigate_selection(&rows, Some(2), PageDown(usize::MAX)),
            Some((2, 1))
        );
    }

    #[test]
    fn navigate_page_size_zero_moves_at_least_one_row() {
        let rows = vec![Some(1), Some(2)];
        assert_eq!(
            navigate_selection(&rows, Some(1), PageDown(0)),
            Some((2, 1))
        );
    }

    #[test]
    fn navigate_without_a_visible_selection_starts_at_the_first_hit() {
        let rows = grouped_rows();
        for current in [None, Some(99)] {
            for mv in [Up, Down, PageUp(3), PageDown(3), Home] {
                assert_eq!(
                    navigate_selection(&rows, current, mv),
                    Some((10, 1)),
                    "{current:?} {mv:?}"
                );
            }
            assert_eq!(navigate_selection(&rows, current, End), Some((20, 4)));
        }
    }

    #[test]
    fn navigate_with_no_hit_rows_returns_none() {
        assert_eq!(navigate_selection(&[], None, Down), None);
        assert_eq!(navigate_selection(&[None, None], Some(0), End), None);
    }

    #[test]
    fn navigate_page_up_lands_on_a_hit_row_directly() {
        // 行 2（値 3）から 1 行前は行 1（ヒット）。見出しを経由せず、その行に直接着く
        let rows = vec![Some(1), Some(2), Some(3)];
        assert_eq!(navigate_selection(&rows, Some(3), PageUp(1)), Some((2, 1)));
    }

    #[test]
    fn navigate_page_up_size_zero_moves_at_least_one_row() {
        // PageUp(0) は 1 行として扱う。行 1 から 1 行上は行 0
        let rows = vec![Some(1), Some(2)];
        assert_eq!(navigate_selection(&rows, Some(2), PageUp(0)), Some((1, 0)));
    }

    // ── parse_naive_date ──────────────────────────────

    #[test]
    fn parse_naive_date_accepts_only_real_iso_dates() {
        let ymd = chrono::NaiveDate::from_ymd_opt;
        for (input, want) in [
            ("2024-01-15", ymd(2024, 1, 15)),
            // うるう年の 2/29 は有効
            ("2024-02-29", ymd(2024, 2, 29)),
            // 前後の空白はトリムする
            ("  2024-06-01  ", ymd(2024, 6, 1)),
            ("", None),
            ("   ", None),
            ("2024/01/15", None),
            ("not-a-date", None),
            // 存在しない日付
            ("2024-13-01", None),
            ("2023-02-29", None),
        ] {
            assert_eq!(parse_naive_date(input), want, "入力 {input:?}");
        }
    }

    // ── shorten_path ────────────────────────────────

    /// `max_chars` 以内はそのまま、超えたら "..." + 末尾 `max_chars` 文字。
    /// `max_chars` が 0 のときは "..." + パス全体になる。
    #[test]
    fn shorten_path_keeps_the_tail() {
        for (path, max_chars, want) in [
            ("short", 10, "short"),
            ("1234567890", 10, "1234567890"),
            ("very/long/path/here", 10, ".../path/here"),
            ("aaa/bbb/ccc/ddd/target.xlsx", 12, ".../target.xlsx"),
            (
                r"C:\Users\username\Documents\very_long_folder\file.xlsx",
                20,
                r"...ong_folder\file.xlsx",
            ),
            ("some/path", 0, "...some/path"),
        ] {
            assert_eq!(
                shorten_path(path, max_chars),
                want,
                "{path} max_chars={max_chars}"
            );
        }
    }

    // ── location_copy_text / location_label / is_body_item / format_badge ──

    /// `file_name`（表示中の相対パス）まで指定して結果行を作る。
    fn result_with(
        file_path: &str,
        file_name: &str,
        sheet: &str,
        location: &str,
        item_type: ItemType,
    ) -> MatchResult {
        MatchResult {
            file_name: file_name.to_string(),
            item_type,
            ..make_result(file_path, sheet, location)
        }
    }

    /// Excel（xlsx/xlsm/xls）のセル番地・範囲は従来どおり "シート名!場所"（`$` 付き・範囲・
    /// 大文字拡張子も同様）。
    #[test]
    fn location_copy_text_excel_cell_or_range_is_sheet_bang_location() {
        for (path, sheet, loc, want) in [
            ("C:/test.xlsx", "Sheet1", "A1", "Sheet1!A1"),
            ("D:/data.xlsm", "集計", "Z100", "集計!Z100"),
            ("C:/old.xls", "Sheet2", "B5", "Sheet2!B5"),
            ("C:/TEST.XLSX", "Sheet1", "$B$5", "Sheet1!$B$5"),
            ("C:/test.xlsx", "Sheet1", "A1:A10", "Sheet1!A1:A10"),
            ("C:/test.xlsx", "Sheet1", "$A$1:$C$3", "Sheet1!$A$1:$C$3"),
        ] {
            let r = make_result(path, sheet, loc);
            assert_eq!(location_copy_text(&r), want, "{path} {sheet} {loc}");
        }
    }

    /// Excel のセル行の形にならないものは、ファイル名・区分・場所のうち空と `-` を除いて
    /// スペースでつなぐ。
    #[test]
    fn location_copy_text_joins_file_section_and_location() {
        use ItemType::{Cell, Paragraph, TableCell};
        for (case, path, file_name, sheet, loc, item_type, want) in [
            (
                "Excel の図形行（場所 `図形`）はセル番地ではないので `Sheet1!図形` にならない",
                "C:/r/book.xlsx",
                "book.xlsx",
                "Sheet1",
                "図形",
                Cell,
                "book.xlsx Sheet1 図形",
            ),
            (
                "名前付き範囲（場所 `Data!$B$2`）が `Data!Data!$B$2` に壊れない",
                "C:/r/book.xlsx",
                "book.xlsx",
                "Data",
                "Data!$B$2",
                Cell,
                "book.xlsx Data Data!$B$2",
            ),
            (
                "Excel でもシート名が空ならセル番地形式にしない",
                "C:/r/book.xlsx",
                "book.xlsx",
                "",
                "A1",
                Cell,
                "book.xlsx A1",
            ),
            (
                "docx は「ファイル名 区分 場所」",
                "C:/r/基本設計.docx",
                "基本設計.docx",
                "脚注",
                "表1[行1列1]",
                TableCell,
                "基本設計.docx 脚注 表1[行1列1]",
            ),
            (
                "場所が空（PDF・PPT 本文など）は空欄を除く",
                "C:/r/手順書.pdf",
                "手順書.pdf",
                "ページ3",
                "",
                Paragraph,
                "手順書.pdf ページ3",
            ),
            (
                "区分が `-`（テキストファイル）は除く",
                "C:/r/README.txt",
                "README.txt",
                "-",
                "12行",
                Paragraph,
                "README.txt 12行",
            ),
            (
                "ods はセル番地でも Excel 形式（`!`）にしない",
                "C:/r/calc.ods",
                "calc.ods",
                "Sheet1",
                "B5",
                Cell,
                "calc.ods Sheet1 B5",
            ),
            (
                "pptx はスライド番号が区分で、場所が空",
                "C:/r/deck.pptx",
                "deck.pptx",
                "スライド2",
                "",
                Paragraph,
                "deck.pptx スライド2",
            ),
            (
                "拡張子なしのファイルはセル番地形式にしない",
                "C:/r/noext",
                "noext",
                "Sheet1",
                "A1",
                Cell,
                "noext Sheet1 A1",
            ),
            (
                "Excel でも場所が空なら `!` 形式にしない",
                "C:/r/book.xlsx",
                "book.xlsx",
                "Sheet1",
                "",
                Cell,
                "book.xlsx Sheet1",
            ),
        ] {
            let r = result_with(path, file_name, sheet, loc, item_type);
            assert_eq!(location_copy_text(&r), want, "{case}");
        }
    }

    /// セル番地・範囲ではない場所文字列（表形式）は `!` 形式にならない。
    #[test]
    fn location_copy_text_excel_non_cell_locations_are_space_joined() {
        for loc in [
            "(シート名)",
            "ヘッダー",
            "A1:",
            ":A1",
            "A1:A10 C1:C10",
            "A1,B2",
            "1A",
            "ABCD1",
            "A",
            "Sheet1!A1",
            "Data!$B$2",
            "図形",
        ] {
            let r = result_with("C:/r/book.xlsx", "book.xlsx", "Sheet1", loc, ItemType::Cell);
            assert_eq!(
                location_copy_text(&r),
                format!("book.xlsx Sheet1 {loc}"),
                "場所 {loc:?}"
            );
        }
    }

    /// 場所にセル参照 / sqref を入れる種別（セル・数式・条件付き書式・入力規則・コメント。
    /// `src/excel/xlsx.rs` / `xls.rs` が cell_ref / sqref を location に渡す）は `!` 形式。
    #[test]
    fn location_copy_text_excel_cell_bound_item_types_use_bang_form() {
        for t in [
            ItemType::Cell,
            ItemType::Formula,
            ItemType::ConditionalFormat,
            ItemType::DataValidation,
            ItemType::Comment,
        ] {
            let r = result_with("C:/r/book.xlsx", "book.xlsx", "Sheet1", "B2:C3", t.clone());
            assert_eq!(location_copy_text(&r), "Sheet1!B2:C3", "{t:?}");
        }
    }

    /// 場所がラベルや名前の種別は、たまたまセル番地の形（`Rev1` `ID2` `A1`）でも `!` 形式に
    /// しない（ユーザー定義プロパティ名 `Rev1` が `ドキュメントプロパティ!Rev1` になる不具合の回帰）。
    #[test]
    fn location_copy_text_excel_non_cell_item_types_are_space_joined_even_if_cell_shaped() {
        for t in [
            ItemType::Property,
            ItemType::SheetName,
            ItemType::NamedRange,
            ItemType::ShapeName,
            ItemType::Chart,
            ItemType::HeaderFooter,
            ItemType::TableName,
            ItemType::Slicer,
            ItemType::DrawingTextBox,
            ItemType::AltText,
        ] {
            let r = result_with(
                "C:/r/book.xlsx",
                "book.xlsx",
                "ドキュメントプロパティ",
                "Rev1",
                t.clone(),
            );
            assert_eq!(
                location_copy_text(&r),
                "book.xlsx ドキュメントプロパティ Rev1",
                "{t:?}"
            );
        }
    }

    /// `location_label` 用に、ファイル名をパスと同じにして結果行を作る。
    fn hit(path: &str, sheet: &str, loc: &str, t: ItemType) -> MatchResult {
        result_with(path, path, sheet, loc, t)
    }

    #[test]
    fn location_label_excel_cell_is_sheet_bang_cell() {
        let r = hit("C:/a/book.xlsx", "DMD", "C14", ItemType::Cell);
        assert_eq!(location_label(&r), "DMD!C14");
    }

    #[test]
    fn location_label_excel_non_cell_row_is_space_joined_without_file_name() {
        let r = hit("C:/a/book.xlsx", "Sheet1", "図形", ItemType::ShapeName);
        assert_eq!(location_label(&r), "Sheet1 図形");
    }

    #[test]
    fn location_label_joins_section_and_location_and_drops_empty_and_dash() {
        let pdf = hit("C:/a/手順書.pdf", "ページ1", "行8", ItemType::PdfContent);
        assert_eq!(location_label(&pdf), "ページ1 行8");
        let ppt = hit("C:/a/deck.pptx", "スライド12", "", ItemType::Text);
        assert_eq!(location_label(&ppt), "スライド12");
        let txt = hit("C:/a/README.txt", "-", "65行", ItemType::TextLine);
        assert_eq!(location_label(&txt), "65行");
        let none = hit("C:/a/x.txt", "", "", ItemType::TextLine);
        assert_eq!(location_label(&none), "");
    }

    #[test]
    fn is_body_item_accepts_exactly_the_six_body_types() {
        use ItemType::*;
        let body = [Paragraph, Text, Cell, TableCell, TextLine, PdfContent];
        let non_body = [
            Property,
            TextBox,
            DrawingTextBox,
            HeaderFooter,
            Comment,
            Footnote,
            Endnote,
            RevisionDeleted,
            Note,
            Chart,
            Header,
            Footer,
            SheetName,
            Formula,
            ConditionalFormat,
            Diagram,
            NamedRange,
            DataValidation,
            FieldCode,
            TableName,
            Slicer,
            AltText,
            SectionName,
            BuildingBlock,
            ShapeName,
        ];
        for t in &body {
            assert!(is_body_item(t), "{t:?}");
        }
        for t in &non_body {
            assert!(!is_body_item(t), "{t:?}");
        }
        assert_eq!(body.len() + non_body.len(), 31, "ItemType のバリアント数");
    }

    #[test]
    fn format_badge_follows_parser_registry_classification() {
        for (path, want) in [
            ("a.xlsx", "XLS"),
            ("a.ods", "XLS"),
            ("a.docx", "DOC"),
            ("a.odt", "DOC"),
            ("a.pptx", "PPT"),
            ("a.odp", "PPT"),
            ("a.pdf", "PDF"),
            ("a.md", "TXT"),
            ("Makefile", "TXT"),
        ] {
            assert_eq!(format_badge(path), want, "{path}");
        }
    }

    // ── cancel_message ──────────────────────────────

    #[test]
    fn test_cancel_message_format() {
        assert_eq!(
            cancel_message(42, 3.5),
            "中断しました — 42 件の結果を表示中 (3.5秒)"
        );
    }

    // ── ヘルパー ───────────────────────────

    fn make_result(file_path: &str, sheet: &str, location: &str) -> MatchResult {
        MatchResult {
            file_path: file_path.to_string(),
            file_name: file_path.to_string(),
            sheet_or_section: sheet.to_string(),
            location: location.to_string(),
            item_type: ItemType::Cell,
            highlighted: String::new(),
            full_value: String::new(),
            matched_terms: Vec::new(),
        }
    }

    // ── kind_tag ────────────────────────────────────

    fn tag_result(sheet: &str, location: &str, item_type: ItemType) -> MatchResult {
        MatchResult {
            item_type,
            ..make_result("a.docx", sheet, location)
        }
    }

    #[test]
    fn kind_tag_is_none_for_body_items() {
        // 本文は section/location がタグ名と違っても出さない
        let r = tag_result("本文", "段落1", ItemType::Paragraph);
        assert_eq!(kind_tag(&r), None);
    }

    #[test]
    fn kind_tag_is_none_when_section_equals_tag() {
        let r = tag_result("コメント", "1", ItemType::Comment);
        assert_eq!(kind_tag(&r), None);
    }

    #[test]
    fn kind_tag_is_none_when_location_equals_tag() {
        let r = tag_result("スライド2", "コメント", ItemType::Comment);
        assert_eq!(kind_tag(&r), None);
    }

    #[test]
    fn kind_tag_is_kept_for_spreadsheets_even_when_the_sheet_name_equals_tag() {
        // 表計算のシート名は利用者が付けた名前。シート「コメント」の B2 で、セルとコメントの
        // 両方がヒットしたとき、タグを消すと 2 行とも「コメント!B2」で見分けがつかなくなる
        for path in ["a.xlsx", "a.xls", "a.ods"] {
            let r = MatchResult {
                item_type: ItemType::Comment,
                ..make_result(path, "コメント", "B2")
            };
            assert_eq!(kind_tag(&r), Some("コメント"), "{path}");
        }
        let r = MatchResult {
            item_type: ItemType::ShapeName,
            ..make_result("a.xlsx", "Sheet1", "図形名")
        };
        assert_eq!(
            kind_tag(&r),
            Some("図形名"),
            "図形の名前が「図形名」でも残す"
        );
    }

    #[test]
    fn kind_tag_is_kept_when_neither_equals_tag() {
        let r = tag_result("本文", "図1", ItemType::TextBox);
        assert_eq!(kind_tag(&r), Some("テキストボックス"));
    }

    #[test]
    fn kind_tag_keeps_partial_matches() {
        // 部分一致は別情報として残す
        // タグが section に含まれる側（section の方が長い）
        let r = tag_result("ヘッダー/フッター", "段落1", ItemType::Header);
        assert_eq!(kind_tag(&r), Some("ヘッダー"));
        // section がタグに含まれる側（タグの方が長い）
        let r = tag_result("ヘッダー", "段落1", ItemType::HeaderFooter);
        assert_eq!(kind_tag(&r), Some("ヘッダー/フッター"));
    }

    // ── natural_key ─────────────────────────────────

    #[test]
    fn test_natural_key_pads_digit_run() {
        // 数字連続部をゼロ埋めすることで辞書順比較が数値順と一致する
        assert!(natural_key("b5") < natural_key("b10"));
    }

    #[test]
    fn test_natural_key_slide_numbers_sort_numerically() {
        // pptx.rs が生成する "スライドN"（素の文字列比較では 1 < 10 < 11 < 2 になる）
        let mut v = vec!["スライド11", "スライド2", "スライド1", "スライド10"];
        v.sort_by_key(|s| natural_key(s));
        assert_eq!(v, ["スライド1", "スライド2", "スライド10", "スライド11"]);
    }

    #[test]
    fn test_natural_key_without_digits_is_unchanged() {
        assert_eq!(natural_key("report.xlsx"), "report.xlsx");
    }

    #[test]
    fn test_natural_key_handles_multiple_digit_runs() {
        // 数字が複数箇所に現れてもそれぞれ独立にゼロ埋めされる
        assert!(natural_key("a2\\b9.txt") < natural_key("a2\\b10.txt"));
        assert!(natural_key("a2\\b10.txt") < natural_key("a10\\b1.txt"));
    }

    #[test]
    fn test_natural_key_digits_at_end_are_padded() {
        // 末尾の数字連続部が flush されずに落ちないことを固定する
        assert!(natural_key("sheet9") < natural_key("sheet10"));
    }

    #[test]
    fn test_natural_key_run_longer_than_pad_width_is_not_truncated() {
        // NATURAL_KEY_DIGITS を超える桁数でも文字が欠落しない（比較は辞書順に退化する）
        let s = "x123456789012345";
        assert_eq!(natural_key(s), s);
    }

    // ── sort_keys ───────────────────────────────────

    #[test]
    fn test_sort_keys_primary_is_selected_column() {
        let mut r = make_result("parent\\child.xlsx", "Sheet1", "B5");
        r.matched_terms = vec!["Apple".to_string(), "Banana".to_string()];
        assert_eq!(sort_keys(&r, ResultColumn::Format)[0], "xls");
        assert_eq!(sort_keys(&r, ResultColumn::Folder)[0], "parent");
        assert_eq!(sort_keys(&r, ResultColumn::FileName)[0], "child.xlsx");
        assert_eq!(
            sort_keys(&r, ResultColumn::MatchedTerms)[0],
            "apple; banana"
        );
    }

    /// 選択列のキー（先頭）は小文字。Folder は親パス全体、Format は形式バッジ、
    /// Location はシートと場所を `\0` でつないで `natural_key` を通した値。
    /// 該当箇所列（ソート対象外）は空文字。
    #[test]
    fn sort_keys_head_is_the_lowercase_value_of_the_selected_column() {
        use ResultColumn::{FileName, Folder, Format, Location, Match};
        for (path, sheet, loc, col, want) in [
            ("Parent\\Child.xlsx", "Sheet1", "A1", Folder, "parent"),
            ("a\\b\\c\\file.xlsx", "Sheet1", "A1", Folder, "a\\b\\c"),
            (
                "Parent\\Report.XLSX",
                "Sheet1",
                "A1",
                FileName,
                "report.xlsx",
            ),
            // 拡張子の大小や種類が違っても、同じ形式なら同じキー
            ("dir\\file.DOCX", "Section1", "p.1", Format, "doc"),
            ("dir\\book.xlsm", "Sheet1", "A1", Format, "xls"),
            (
                "test.xlsx",
                "DataSheet",
                "B5",
                Location,
                "datasheet\u{0}b0000000005",
            ),
            ("test.xlsx", "Sheet1", "A1", Match, ""),
        ] {
            let r = make_result(path, sheet, loc);
            assert_eq!(sort_keys(&r, col)[0], want, "{path} {sheet} {loc} {col:?}");
        }
    }

    /// 旧 `test_sort_keys_does_not_repeat_primary_column` の書き直し。
    #[test]
    fn test_sort_keys_does_not_repeat_primary_column() {
        let r = make_result("parent\\child.xlsx", "Sheet1", "B5");
        // Folder 選択: 先頭 1 + 連鎖 6 − 重複 1（Folder）+ 終端 1 = 7
        assert_eq!(sort_keys(&r, ResultColumn::Folder).len(), 7);
        // Location 選択: 先頭 1 + 連鎖 6 − 重複 2（シート・場所）+ 終端 1 = 6
        assert_eq!(sort_keys(&r, ResultColumn::Location).len(), 6);
        // Format 選択: 連鎖に Format はない = 8
        assert_eq!(sort_keys(&r, ResultColumn::Format).len(), 8);
    }

    #[test]
    fn location_key_is_sheet_then_location_joined_by_nul() {
        let r = make_result("d\\b.xlsx", "Sheet2", "B5");
        assert_eq!(
            sort_keys(&r, ResultColumn::Location)[0],
            format!("{}\u{0}{}", natural_key("sheet2"), natural_key("b5"))
        );
    }

    #[test]
    fn location_column_sorts_by_sheet_then_location_naturally() {
        let rows = [
            make_result("d\\a.pptx", "スライド10", ""),
            make_result("d\\a.pptx", "スライド2", ""),
            make_result("d\\b.xlsx", "S", "B10"),
            make_result("d\\b.xlsx", "S 2", "A1"),
            make_result("d\\b.xlsx", "S", "Z9"),
            make_result("d\\b.xlsx", "S", "B5"),
        ];
        let key = SortOrderKey {
            result_len: rows.len(),
            sort_column: Some(ResultColumn::Location),
            ascending: true,
        };
        let order = compute_sorted_order(&rows, &key);
        let labels: Vec<String> = order
            .iter()
            .map(|&i| format!("{}|{}", rows[i].sheet_or_section, rows[i].location))
            .collect();
        // シート「S」の行がすべて「S 2」より前（区切りが \0 であることの検証を兼ねる）
        assert_eq!(
            labels,
            [
                "S|B5",
                "S|B10",
                "S|Z9",
                "S 2|A1",
                "スライド2|",
                "スライド10|"
            ]
        );
    }

    #[test]
    fn format_column_sorts_by_badge_label() {
        let rows = [
            make_result("d\\a.xlsx", "S", "A1"),
            make_result("d\\b.pdf", "ページ1", ""),
        ];
        let key = SortOrderKey {
            result_len: 2,
            sort_column: Some(ResultColumn::Format),
            ascending: true,
        };
        assert_eq!(compute_sorted_order(&rows, &key), vec![1, 0]);
    }

    /// 表示から種別列が消えても、item_type だけが違う 2 行の順序は到着順に依存しない
    /// （到着順は rayon + mpsc で非決定的。`sort_keys` の doc 参照）。
    #[test]
    fn hidden_item_type_key_keeps_chain_total() {
        let mut a = make_result("d\\a.docx", "", "段落 3");
        let mut b = a.clone();
        a.item_type = ItemType::Paragraph;
        b.item_type = ItemType::Comment;
        let key = SortOrderKey {
            result_len: 2,
            sort_column: Some(ResultColumn::Folder),
            ascending: true,
        };
        let ab = compute_sorted_order(&[a.clone(), b.clone()], &key);
        let ba = compute_sorted_order(&[b, a], &key);
        // 同じ item_type の行が同じ位置に来る
        assert_eq!(ab[0], 1 - ba[0]);
    }

    /// 選択列が Folder でも、隠しキーのシート → 場所が数値順のタイブレークとして効く。
    #[test]
    fn hidden_sheet_and_location_keys_break_ties_naturally() {
        let rows = [
            make_result("d\\b.xlsx", "Sheet2", "B10"),
            make_result("d\\b.xlsx", "Sheet10", "A1"),
            make_result("d\\b.xlsx", "Sheet2", "B5"),
        ];
        let key = SortOrderKey {
            result_len: rows.len(),
            sort_column: Some(ResultColumn::Folder),
            ascending: true,
        };
        let order = compute_sorted_order(&rows, &key);
        let labels: Vec<String> = order
            .iter()
            .map(|&i| format!("{}|{}", rows[i].sheet_or_section, rows[i].location))
            .collect();
        assert_eq!(labels, ["Sheet2|B5", "Sheet2|B10", "Sheet10|A1"]);
    }

    #[test]
    fn test_sort_keys_chain_terminates_for_empty_location_rows() {
        // pptx のスライド本文マッチは location が空文字。
        // フォルダ〜場所まで全て同値でも、該当箇所で必ず順序が決まること。
        let mut a = make_result("deck.pptx", "スライド1", "");
        let mut b = make_result("deck.pptx", "スライド1", "");
        a.item_type = ItemType::Text;
        b.item_type = ItemType::Text;
        a.highlighted = "\u{1}案A\u{2}".to_string();
        b.highlighted = "\u{1}案B\u{2}".to_string();

        assert_ne!(
            compare_sort_keys(
                &sort_keys(&a, ResultColumn::Format),
                &sort_keys(&b, ResultColumn::Format),
                true
            ),
            std::cmp::Ordering::Equal,
            "location が空でも該当箇所で順序が確定しなければならない"
        );
    }

    /// 相対パスの区切りは `\`（0x5C）。数字（0x30〜）や `-` より大きいので、親フォルダの下の
    /// サブフォルダ（`a\b`）は、名前が数字で続く兄弟（`a1`）より後ろに並ぶ。
    /// 区切りが `/`（0x2F）だった頃は `a/b` が `a1` より前だった（ARCHITECTURE.md DP-PARSER-4）。
    #[test]
    fn test_folder_sort_places_subfolder_after_digit_sibling_with_backslash() {
        let rs = vec![
            make_result("a\\b\\x.txt", "", ""),
            make_result("a1\\x.txt", "", ""),
            make_result("a\\x.txt", "", ""),
            make_result("b\\x.txt", "", ""),
        ];
        let key = SortOrderKey {
            result_len: rs.len(),
            sort_column: Some(ResultColumn::Folder),
            ascending: true,
        };
        assert_eq!(compute_sorted_order(&rs, &key), vec![2, 1, 0, 3]);
    }

    #[test]
    fn test_compare_sort_keys_descending_primary_keeps_tiebreaks_ascending() {
        // 形式（Format）降順。形式が同値なので比較はタイブレーク（ファイル名）に落ちる。
        // ここまで反転すると b.xlsx が a.xlsx より前に来てしまう。
        let a = make_result("dir\\a.xlsx", "Sheet1", "A1");
        let b = make_result("dir\\b.xlsx", "Sheet1", "A1");

        assert_eq!(
            compare_sort_keys(
                &sort_keys(&a, ResultColumn::Format),
                &sort_keys(&b, ResultColumn::Format),
                false
            ),
            std::cmp::Ordering::Less,
            "降順でもタイブレークは昇順を保つ"
        );
    }

    #[test]
    fn test_compare_sort_keys_descending_reverses_primary() {
        // 先頭キー（場所）自体は方向に従って反転する
        let a = make_result("dir\\x.xlsx", "Sheet1", "A1");
        let b = make_result("dir\\x.xlsx", "Sheet1", "A2");

        assert_eq!(
            compare_sort_keys(
                &sort_keys(&a, ResultColumn::Location),
                &sort_keys(&b, ResultColumn::Location),
                true
            ),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            compare_sort_keys(
                &sort_keys(&a, ResultColumn::Location),
                &sort_keys(&b, ResultColumn::Location),
                false
            ),
            std::cmp::Ordering::Greater
        );
    }

    #[test]
    fn test_sort_keys_location_sorts_numerically() {
        // 場所: 素の文字列比較では "b10" < "b5" になる
        let a = make_result("dir\\x.xlsx", "Sheet1", "B5");
        let b = make_result("dir\\x.xlsx", "Sheet1", "B10");

        assert_eq!(
            compare_sort_keys(
                &sort_keys(&a, ResultColumn::Location),
                &sort_keys(&b, ResultColumn::Location),
                true
            ),
            std::cmp::Ordering::Less,
            "B5 は B10 より前"
        );
    }

    #[test]
    fn test_sort_keys_xlsx_header_footer_follows_the_page_layout_order() {
        // 文字列順だと 中(4E2D) < 右(53F3) < 左(5DE6)、フ < ヘ、偶 < 左 になってしまう
        let expected = [
            "ヘッダー(左)",
            "ヘッダー(中央)",
            "ヘッダー(右)",
            "ヘッダー(偶数ページ・左)",
            "ヘッダー(最初のページ・右)",
            "フッター(中央)",
            "フッター(偶数ページ・右)",
        ];
        let mut results: Vec<MatchResult> = expected
            .iter()
            .rev()
            .map(|loc| MatchResult {
                item_type: ItemType::HeaderFooter,
                ..make_result("dir\\x.xlsx", "Sheet1", loc)
            })
            .collect();
        results.sort_by(|a, b| {
            compare_sort_keys(
                &sort_keys(a, ResultColumn::Location),
                &sort_keys(b, ResultColumn::Location),
                true,
            )
        });
        let got: Vec<&str> = results.iter().map(|r| r.location.as_str()).collect();
        assert_eq!(got, expected);
    }

    #[test]
    fn test_sort_keys_sheet_sorts_numerically() {
        // Location 選択時のシート部分: "スライド10" < "スライド2" にならないこと
        let a = make_result("deck.pptx", "スライド2", "");
        let b = make_result("deck.pptx", "スライド10", "");

        assert_eq!(
            compare_sort_keys(
                &sort_keys(&a, ResultColumn::Location),
                &sort_keys(&b, ResultColumn::Location),
                true
            ),
            std::cmp::Ordering::Less,
            "スライド2 は スライド10 より前"
        );
    }

    // ── build_criteria ──────────────────────────────

    #[test]
    fn test_build_criteria_basic_fields() {
        let form = FormState {
            folder_path: "  C:/work  ".to_string(),
            search_pattern: "raw".to_string(),
            use_regex: false,
            case_sensitive: true,
            target_excel: true,
            target_word: false,
            max_file_size_mb_str: "50".to_string(),
            search_timeout_str: "30".to_string(),
            ..FormState::default()
        };
        let criteria = build_criteria(&form, "escaped".to_string(), "".to_string(), vec![]);

        assert_eq!(criteria.folder_path, std::path::PathBuf::from("C:/work"));
        assert_eq!(criteria.search_pattern, "escaped");
        assert!(criteria.case_sensitive);
        assert!(criteria.target_excel);
        assert!(!criteria.target_word);
        assert_eq!(criteria.max_file_size_mb, 50);
        assert_eq!(criteria.search_timeout_secs, 30);
    }

    #[test]
    fn test_build_criteria_date_parsing() {
        let form = FormState {
            modified_after_str: "2024-01-01".to_string(),
            modified_before_str: "2024-12-31".to_string(),
            ..FormState::default()
        };
        let criteria = build_criteria(&form, String::new(), String::new(), vec![]);

        assert_eq!(
            criteria.modified_after,
            Some(chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap())
        );
        assert_eq!(
            criteria.modified_before,
            Some(chrono::NaiveDate::from_ymd_opt(2024, 12, 31).unwrap())
        );
    }

    #[test]
    fn test_build_criteria_invalid_date_becomes_none() {
        for (after, before) in [("not-a-date", ""), ("invalid", "also-bad")] {
            let form = FormState {
                modified_after_str: after.to_string(),
                modified_before_str: before.to_string(),
                ..FormState::default()
            };
            let criteria = build_criteria(&form, String::new(), String::new(), vec![]);
            assert_eq!(criteria.modified_after, None, "after={after:?}");
            assert_eq!(criteria.modified_before, None, "before={before:?}");
        }
    }

    #[test]
    fn build_criteria_trims_text_fields() {
        let form = FormState {
            folder_path: "  C:/work  ".to_string(),
            filename_filter: "  *.xlsx  ".to_string(),
            exclude_filter: "  ~$*  ".to_string(),
            exclude_folder_pattern: "  .git;backup  ".to_string(),
            file_not_contains: "  sensitive  ".to_string(),
            ..FormState::default()
        };
        let c = build_criteria(&form, String::new(), String::new(), vec![]);
        assert_eq!(c.folder_path, std::path::PathBuf::from("C:/work"));
        assert_eq!(c.filename_filter, "*.xlsx");
        assert_eq!(c.exclude_filter, "~$*");
        assert_eq!(c.exclude_folder_pattern, ".git;backup");
        assert_eq!(c.file_not_contains, "sensitive");

        let c = build_criteria(&FormState::default(), String::new(), String::new(), vec![]);
        assert_eq!(c.file_not_contains, "", "未指定なら空のまま");
    }

    /// 引数の検索パターン・除外パターン・対象ファイルは、そのまま渡る。
    #[test]
    fn build_criteria_passes_arguments_through() {
        let files = vec![
            std::path::PathBuf::from("C:/a.xlsx"),
            std::path::PathBuf::from("C:/b.docx"),
        ];
        let c = build_criteria(
            &FormState::default(),
            "search_pattern".to_string(),
            "exclude_pattern".to_string(),
            files.clone(),
        );
        assert_eq!(c.search_pattern, "search_pattern");
        assert_eq!(c.exclude_pattern, "exclude_pattern");
        assert_eq!(c.restrict_to_files, files);
    }

    /// 真偽値の項目を 1 つずつ反転し、全項目がフォームの同じ名前の項目と同じ値になることを確かめる
    /// （コピー元の取り違えと、値が逆になる不具合を検知する）。
    #[test]
    fn build_criteria_copies_each_flag_from_its_own_field() {
        type InForm = fn(&mut FormState) -> &mut bool;
        type InCriteria = fn(&crate::criteria::SearchCriteria) -> bool;
        let flags: [(&str, InForm, InCriteria); 13] = [
            ("use_regex", |f| &mut f.use_regex, |c| c.use_regex),
            (
                "case_sensitive",
                |f| &mut f.case_sensitive,
                |c| c.case_sensitive,
            ),
            (
                "distinguish_width",
                |f| &mut f.distinguish_width,
                |c| c.distinguish_width,
            ),
            (
                "skip_strikethrough",
                |f| &mut f.skip_strikethrough,
                |c| c.skip_strikethrough,
            ),
            (
                "include_formulas",
                |f| &mut f.include_formulas,
                |c| c.include_formulas,
            ),
            (
                "pdf_fuzzy_whitespace",
                |f| &mut f.pdf_fuzzy_whitespace,
                |c| c.pdf_fuzzy_whitespace,
            ),
            (
                "include_subfolders",
                |f| &mut f.include_subfolders,
                |c| c.include_subfolders,
            ),
            (
                "exclude_hidden",
                |f| &mut f.exclude_hidden,
                |c| c.exclude_hidden,
            ),
            ("target_excel", |f| &mut f.target_excel, |c| c.target_excel),
            ("target_word", |f| &mut f.target_word, |c| c.target_word),
            (
                "target_powerpoint",
                |f| &mut f.target_powerpoint,
                |c| c.target_powerpoint,
            ),
            ("target_pdf", |f| &mut f.target_pdf, |c| c.target_pdf),
            ("target_text", |f| &mut f.target_text, |c| c.target_text),
        ];
        for (flipped, in_form, _) in flags {
            let mut form = FormState::default();
            let value = in_form(&mut form);
            *value = !*value;
            let c = build_criteria(&form, String::new(), String::new(), vec![]);
            for (name, in_form, in_criteria) in flags {
                assert_eq!(
                    in_criteria(&c),
                    *in_form(&mut form),
                    "フォームの {flipped} を反転したときの {name}"
                );
            }
        }
    }

    /// S-11（docs/SECURITY.md）の回帰テスト。数値として読めないときは既定値にし、
    /// 大きすぎる値は上限に丸める。
    #[test]
    fn build_criteria_size_and_timeout_fall_back_and_clamp() {
        let u64_max = u64::MAX.to_string();
        for (input, want) in [
            ("100", 100),
            (" 100 ", 100),
            // 0 は無制限
            ("0", 0),
            ("", 50),
            ("abc", 50),
            ("10240", 10240),
            ("10241", 10240),
            ("99999999", 10240),
            ("99999999999999", 10240),
            (u64_max.as_str(), 10240),
            // u64 に入らない値は読めない扱い
            ("99999999999999999999", 50),
        ] {
            let form = FormState {
                max_file_size_mb_str: input.to_string(),
                ..FormState::default()
            };
            let c = build_criteria(&form, String::new(), String::new(), vec![]);
            assert_eq!(c.max_file_size_mb, want, "サイズの入力 {input:?}");
        }
        for (input, want) in [
            ("120", 120),
            (" 120 ", 120),
            ("0", 0),
            ("", 60),
            ("x", 60),
            ("not_a_number", 60),
            ("86400", 86400),
            ("86401", 86400),
            ("99999999", 86400),
            ("9999999999", 86400),
        ] {
            let form = FormState {
                search_timeout_str: input.to_string(),
                ..FormState::default()
            };
            let c = build_criteria(&form, String::new(), String::new(), vec![]);
            assert_eq!(c.search_timeout_secs, want, "タイムアウトの入力 {input:?}");
        }
    }

    // build_criteria は max_search_threads をクランプしない（apply_session の責務）
    #[test]
    fn build_criteria_does_not_clamp_max_search_threads() {
        for threads in [4, 9999] {
            let form = FormState {
                max_search_threads: threads,
                ..FormState::default()
            };
            let c = build_criteria(&form, String::new(), String::new(), vec![]);
            assert_eq!(c.max_search_threads, threads, "指定 {threads}");
        }
    }

    // ── ResultColumn ────────────────────────────────────

    /// ソート可能な全表示列がタイブレーク連鎖のどこかで説明されていること。
    ///
    /// `sort_keys` の連鎖が必ず終端することの前提。列を追加したとき
    /// 「連鎖に入れる／意図的に外す」の判断を強制するためのガード。
    /// 隠しキー（シート・場所・種別）が連鎖に入っていることもここで固定する。
    #[test]
    fn tiebreak_chain_accounts_for_every_column() {
        for col in ResultColumn::ALL.into_iter().filter(|c| c.is_sortable()) {
            let accounted = TIEBREAK.contains(&KeyPart::Col(col))
                // 形式はファイル名の拡張子から決まるため冗長として意図的に除外
                || col == ResultColumn::Format
                // 場所列は隠しキー（シート・場所）の合成で、連鎖に両方入っている
                || (col == ResultColumn::Location
                    && TIEBREAK.contains(&KeyPart::Sheet)
                    && TIEBREAK.contains(&KeyPart::Loc));
            assert!(
                accounted,
                "{col:?} がタイブレーク連鎖にも除外理由にも入っていない。\
                 連鎖に加えるか、ここに除外理由を明記すること"
            );
        }
        // 表示から消えた情報も、連鎖の終端性のために隠しキーとして残っている
        for hidden in [KeyPart::Sheet, KeyPart::Loc, KeyPart::ItemType] {
            assert!(TIEBREAK.contains(&hidden), "{hidden:?} が連鎖に無い");
        }
    }

    /// タイブレーク連鎖の**並び**を固定する。
    ///
    /// `tiebreak_chain_accounts_for_every_column` は集合の網羅性しか見ないため、
    /// 並びを入れ替えても緑のまま通る。並びは実際の表示順序を決める。
    #[test]
    fn tiebreak_chain_order_is_fixed() {
        assert_eq!(
            TIEBREAK,
            [
                KeyPart::Col(ResultColumn::Folder),
                KeyPart::Col(ResultColumn::FileName),
                KeyPart::Sheet,
                KeyPart::Loc,
                KeyPart::ItemType,
                KeyPart::Col(ResultColumn::MatchedTerms),
            ],
            "フォルダ → ファイル名 → シート → 場所 → 種別 → ヒットした語"
        );
    }

    #[test]
    fn result_column_all_is_the_six_list_columns_in_display_order() {
        use ResultColumn::*;
        assert_eq!(
            ResultColumn::ALL,
            [Format, Folder, FileName, Location, MatchedTerms, Match]
        );
        assert_eq!(ResultColumn::from_index(0), Some(Format));
        assert_eq!(ResultColumn::from_index(6), None);
    }

    #[test]
    fn result_column_from_index_follows_display_order() {
        for (i, col) in ResultColumn::ALL.iter().enumerate() {
            assert_eq!(ResultColumn::from_index(i), Some(*col));
        }
        assert_eq!(ResultColumn::from_index(ResultColumn::ALL.len()), None);
    }

    // ── key_part（旧 sort_key の単体テストの置き換え）────────────

    #[test]
    fn key_part_columns_are_lowercase_values() {
        let mut r = make_result("Parent\\Child.XLSX", "Sheet1", "B5");
        r.matched_terms = vec!["Apple".to_string(), "Banana".to_string()];
        assert_eq!(key_part(&r, KeyPart::Col(ResultColumn::Format)), "xls");
        assert_eq!(key_part(&r, KeyPart::Col(ResultColumn::Folder)), "parent");
        assert_eq!(
            key_part(&r, KeyPart::Col(ResultColumn::FileName)),
            "child.xlsx"
        );
        assert_eq!(
            key_part(&r, KeyPart::Col(ResultColumn::MatchedTerms)),
            "apple; banana"
        );
        // Location / Match は先頭キー側で扱うので空
        assert_eq!(key_part(&r, KeyPart::Col(ResultColumn::Location)), "");
        assert_eq!(key_part(&r, KeyPart::Col(ResultColumn::Match)), "");
    }

    #[test]
    fn key_part_hidden_keys_are_lowercase_values() {
        let r = make_result("test.xlsx", "Sheet1", "B5");
        assert_eq!(key_part(&r, KeyPart::Sheet), "sheet1");
        assert_eq!(key_part(&r, KeyPart::Loc), "b5");
        // ItemType::Cell.as_str() == "セル"
        assert_eq!(key_part(&r, KeyPart::ItemType), "セル");
    }

    #[test]
    fn only_match_column_is_unsortable() {
        for col in ResultColumn::ALL {
            assert_eq!(
                col.is_sortable(),
                col != ResultColumn::Match,
                "{col:?} のソート可否"
            );
        }
    }

    // ── compute_sorted_order ────────────────────────────

    fn cell(file_name: &str, sheet: &str, loc: &str) -> MatchResult {
        MatchResult {
            file_path: format!("C:/{}", file_name),
            file_name: file_name.to_string(),
            sheet_or_section: sheet.to_string(),
            location: loc.to_string(),
            item_type: ItemType::Cell,
            highlighted: format!("<{}>", loc),
            full_value: loc.to_string(),
            matched_terms: Vec::new(),
        }
    }

    /// 「検索中は並べ替えを保留する」は `sort_column: None` として表現される。
    /// キャンセル直後（`is_running()` が false になった直後）に `Some(col)` を渡せば
    /// そのフレームで整列することを、呼び出し側と独立に固定する。
    #[test]
    fn compute_sorted_order_sorts_as_soon_as_a_column_is_given() {
        let results = vec![cell("b.xlsx", "S1", "A2"), cell("a.xlsx", "S1", "A1")];
        let held = SortOrderKey {
            result_len: results.len(),
            sort_column: None, // 検索中（保留）
            ascending: true,
        };
        let resumed = SortOrderKey {
            sort_column: Some(ResultColumn::FileName), // キャンセル/完了後
            ..held
        };
        assert_eq!(compute_sorted_order(&results, &held), vec![0, 1]);
        assert_eq!(compute_sorted_order(&results, &resumed), vec![1, 0]);
    }

    #[test]
    fn compute_sorted_order_without_column_keeps_arrival_order() {
        let results = vec![cell("b.xlsx", "S1", "A2"), cell("a.xlsx", "S1", "A1")];
        let key = SortOrderKey {
            result_len: results.len(),
            sort_column: None,
            ascending: true,
        };
        assert_eq!(compute_sorted_order(&results, &key), vec![0, 1]);
    }

    #[test]
    fn compute_sorted_order_sorts_by_file_name_column() {
        // 到着順は b, a だがファイル名昇順では a, b になる。
        let results = vec![cell("b.xlsx", "S1", "A2"), cell("a.xlsx", "S1", "A1")];
        let key = SortOrderKey {
            result_len: results.len(),
            sort_column: Some(ResultColumn::FileName),
            ascending: true,
        };
        assert_eq!(compute_sorted_order(&results, &key), vec![1, 0]);
    }

    /// 本番の並べ替えパイプライン（`app_logic::compute_sorted_order`）をそのまま呼ぶ。
    ///
    /// **手書きで再現してはいけない。** 以前はここに `app.rs` の構築部と同じ処理を
    /// コピーしていたため、本番側のキャッシュ再計算が壊れてもこのテスト群は緑のまま通った。
    /// 引数の形を揃えるためだけの薄いラッパーに留めること。
    fn sort_indices(results: &[MatchResult], col: ResultColumn, ascending: bool) -> Vec<usize> {
        compute_sorted_order(
            results,
            &SortOrderKey {
                result_len: results.len(),
                sort_column: Some(col),
                ascending,
            },
        )
    }

    /// 並べ替え結果を比較可能な形（表示される値の列）に落とす。
    fn rendered(results: &[MatchResult], order: &[usize]) -> Vec<String> {
        order
            .iter()
            .map(|&i| {
                let r = &results[i];
                format!(
                    "{}|{}|{}|{}|{}",
                    r.file_name,
                    r.sheet_or_section,
                    r.location,
                    r.item_type.as_str(),
                    r.highlighted
                )
            })
            .collect()
    }

    /// pptx のスライド本文マッチを模したデータ（location が空文字）。
    fn pptx_paragraph(slide: &str, text: &str) -> MatchResult {
        MatchResult {
            file_path: "deck.pptx".to_string(),
            file_name: "deck.pptx".to_string(),
            sheet_or_section: slide.to_string(),
            location: String::new(),
            item_type: ItemType::Text,
            highlighted: text.to_string(),
            full_value: text.to_string(),
            matched_terms: Vec::new(),
        }
    }

    /// 検索結果は rayon ワーカーから mpsc で送られるため到着順が非決定的。
    /// 入力順を入れ替えても並べ替え後の見え方が変わらないことを固定する。
    #[test]
    fn sort_is_independent_of_arrival_order() {
        let a = pptx_paragraph("スライド2", "案A");
        let b = pptx_paragraph("スライド10", "案B");
        let c = pptx_paragraph("スライド2", "案C");
        let d = pptx_paragraph("スライド1", "案D");

        let forward = vec![a.clone(), b.clone(), c.clone(), d.clone()];
        let reversed = vec![d, c, b, a];

        for col in [
            ResultColumn::Format,
            ResultColumn::Folder,
            ResultColumn::FileName,
            ResultColumn::MatchedTerms,
            ResultColumn::Location,
        ] {
            for asc in [true, false] {
                let x = rendered(&forward, &sort_indices(&forward, col, asc));
                let y = rendered(&reversed, &sort_indices(&reversed, col, asc));
                assert_eq!(
                    x, y,
                    "col={col:?} ascending={asc}: 到着順で並びが変わってはいけない"
                );
            }
        }
    }

    /// 二段キャッシュ（ソート順序を絞り込みと分離）が依存する不変条件。
    ///
    /// 「全件をソートしてから絞り込む」結果は「絞り込んでからソートする」結果と一致する。
    /// 全順序である限り成り立つが、`compare_sort_keys` が全順序を成すことの確認も兼ねる。
    #[test]
    fn filtering_a_sorted_list_equals_sorting_the_filtered_list() {
        let results: Vec<MatchResult> = (0..40)
            .map(|i| {
                let mut r = make_result(
                    &format!("dir{}/report{}.xlsx", i % 4, i % 7),
                    &format!("Sheet{}", i % 5),
                    &format!("B{}", (i * 13) % 30),
                );
                r.highlighted = format!("...\u{1}語{i}\u{2}...");
                r
            })
            .collect();

        let keep =
            |r: &MatchResult| r.file_name.contains("report3") || r.file_name.contains("dir1");

        for col in [
            ResultColumn::Format,
            ResultColumn::Folder,
            ResultColumn::FileName,
            ResultColumn::MatchedTerms,
            ResultColumn::Location,
        ] {
            for asc in [true, false] {
                // ソートしてから絞り込む
                let sorted_then_filtered: Vec<usize> = sort_indices(&results, col, asc)
                    .into_iter()
                    .filter(|&i| keep(&results[i]))
                    .collect();

                // 絞り込んでからソートする（変更前の順序）
                let subset: Vec<usize> =
                    (0..results.len()).filter(|&i| keep(&results[i])).collect();
                let mut keyed: Vec<(Vec<String>, usize)> = subset
                    .iter()
                    .map(|&i| (sort_keys(&results[i], col), i))
                    .collect();
                keyed.sort_unstable_by(|a, b| compare_sort_keys(&a.0, &b.0, asc));
                let filtered_then_sorted: Vec<usize> = keyed.into_iter().map(|(_, i)| i).collect();

                assert_eq!(
                    rendered(&results, &sorted_then_filtered),
                    rendered(&results, &filtered_then_sorted),
                    "col={col:?} ascending={asc}"
                );
            }
        }
    }

    // ── file_path の最終タイブレーク ────────────────────

    /// `natural_key` が衝突する別ファイル（「資料1」と「資料01」…）で、ほかのキーもすべて同じ行。
    /// タイブレークがないと同値の 2 行は入力順に引きずられて並ぶので、入力順を変えた 3 通り
    /// （順・逆・回転。ペア内の順序が逆になるのは主に「逆」）のすべてで同じ並びになることを確かめる。
    fn colliding_rows() -> Vec<MatchResult> {
        let mut v = Vec::new();
        for i in 1..=15 {
            for name in [format!("資料{i}.xlsx"), format!("資料0{i}.xlsx")] {
                v.push(cell(&name, "S1", "A1"));
            }
        }
        v
    }

    fn arrival_orders(rows: &[MatchResult]) -> Vec<Vec<MatchResult>> {
        let fwd = rows.to_vec();
        let mut rev = rows.to_vec();
        rev.reverse();
        let mut rot = rows.to_vec();
        rot.rotate_left(7);
        vec![fwd, rev, rot]
    }

    /// 期待順: 番号（自然順）→ 同番号の中では `file_path` の生の文字列昇順（`0i` が `i` より前）。
    /// 降順では番号の並びだけが逆になり、同番号の中（タイブレーク）は常に昇順。
    fn expected_paths(ascending: bool) -> Vec<String> {
        let nums: Vec<u32> = if ascending {
            (1..=15).collect()
        } else {
            (1..=15).rev().collect()
        };
        nums.into_iter()
            .flat_map(|i| [format!("C:/資料0{i}.xlsx"), format!("C:/資料{i}.xlsx")])
            .collect()
    }

    #[test]
    fn compute_sorted_order_breaks_natural_key_collisions_by_file_path() {
        let rows = colliding_rows();
        for ascending in [true, false] {
            for col in [ResultColumn::FileName, ResultColumn::Folder] {
                // Folder 列は全行同値なので方向が効かず、連鎖（ファイル名昇順）だけが残る
                let expected = expected_paths(ascending || col == ResultColumn::Folder);
                for input in arrival_orders(&rows) {
                    let key = SortOrderKey {
                        result_len: input.len(),
                        sort_column: Some(col),
                        ascending,
                    };
                    let got: Vec<String> = compute_sorted_order(&input, &key)
                        .into_iter()
                        .map(|i| input[i].file_path.clone())
                        .collect();
                    // 選択列が同値の行どうしは、昇順・降順に関わらず file_path 昇順
                    assert_eq!(got, expected, "asc={ascending} col={col:?}");
                }
            }
        }
    }

    #[test]
    fn compute_folder_order_breaks_natural_key_collisions_by_file_path() {
        let rows = colliding_rows();
        let expected = expected_paths(true);
        for input in arrival_orders(&rows) {
            let got: Vec<String> = compute_folder_order(&input)
                .into_iter()
                .map(|i| input[i].file_path.clone())
                .collect();
            assert_eq!(got, expected);
        }
    }

    // ── filter_sorted_order ─────────────────────────────

    #[test]
    fn filter_sorted_order_keeps_given_order_and_matches_case_insensitively() {
        let results = vec![
            cell("Report.xlsx", "S1", "A1"),
            cell("notes.docx", "S1", "A2"),
            cell("REPORT2.xlsx", "S1", "A3"),
        ];
        // 走査順を逆にして、絞り込みが順序を作り直さないことも同時に固定する
        let sorted_order = vec![2, 1, 0];
        assert_eq!(
            filter_sorted_order(&results, &sorted_order, "report"),
            vec![2, 0]
        );
    }

    // ── drilldown_files ─────────────────────────────────

    #[test]
    fn drilldown_files_dedupes_keeping_first_occurrence_order() {
        // 同一ファイルの複数ヒットが1件にまとまり、順序は filtered の初出順であること
        let results = vec![
            cell("b.xlsx", "S1", "A1"),
            cell("a.xlsx", "S1", "A2"),
            cell("b.xlsx", "S2", "A3"),
        ];
        let filtered = vec![2, 1, 0];
        assert_eq!(
            drilldown_files(&results, &filtered),
            vec![PathBuf::from("C:/b.xlsx"), PathBuf::from("C:/a.xlsx")]
        );
    }

    #[test]
    fn drilldown_files_pins_interleaved_duplicates_subset_and_empty() {
        // cell() は file_path を "C:/<name>" にする。期待値は手書き。
        let results = vec![
            cell("a.xlsx", "S1", "A1"), // 0
            cell("b.xlsx", "S1", "A1"), // 1
            cell("a.xlsx", "S1", "A2"), // 2
            cell("c.xlsx", "S1", "A1"), // 3
            cell("b.xlsx", "S1", "A2"), // 4
            cell("a.xlsx", "S1", "A3"), // 5
        ];
        // 交互に現れる並び: a b a c b a -> a b c
        assert_eq!(
            drilldown_files(&results, &[0, 1, 2, 3, 4, 5]),
            vec![
                PathBuf::from("C:/a.xlsx"),
                PathBuf::from("C:/b.xlsx"),
                PathBuf::from("C:/c.xlsx")
            ]
        );
        // 一部だけ選ばれた添字（逆順・飛び飛び）: 4(b) 5(a) 3(c) 1(b)
        assert_eq!(
            drilldown_files(&results, &[4, 5, 3, 1]),
            vec![
                PathBuf::from("C:/b.xlsx"),
                PathBuf::from("C:/a.xlsx"),
                PathBuf::from("C:/c.xlsx")
            ]
        );
        // 同じファイルの連続ヒットのみ
        assert_eq!(
            drilldown_files(&results, &[0, 2, 5]),
            vec![PathBuf::from("C:/a.xlsx")]
        );
        // 空
        assert_eq!(drilldown_files(&results, &[]), Vec::<PathBuf>::new());
    }

    #[test]
    fn filter_sorted_order_with_empty_filter_passes_everything_through() {
        let results = vec![cell("a.xlsx", "S1", "A1"), cell("b.xlsx", "S1", "A2")];
        let sorted_order = vec![1, 0];
        assert_eq!(filter_sorted_order(&results, &sorted_order, ""), vec![1, 0]);
    }

    // ─── 条件チップ ───

    fn flags(s: &ChipSummary) -> [bool; 4] {
        [
            s.types.modified,
            s.exclude.modified,
            s.options.modified,
            s.advanced.modified,
        ]
    }

    #[test]
    fn chip_summary_default_form_is_unmodified() {
        let s = chip_summary(&FormState::default());
        assert_eq!(flags(&s), [false; 4]);
        assert_eq!(s.types.summary, "すべて");
        assert_eq!(s.exclude.summary, "なし");
        assert_eq!(s.options.summary, "既定");
        assert_eq!(s.advanced.summary, "既定");
        assert!(!s.any_modified());
    }

    /// D2 の対応表を 1 フィールドずつ固定する。行を足し忘れたフィールドは、
    /// `chip_summary` の `..` なし分割代入がコンパイルエラーで知らせる。
    #[test]
    fn every_form_field_marks_exactly_its_own_chip() {
        type Mutate = fn(&mut FormState);
        const T: [bool; 4] = [true, false, false, false];
        const E: [bool; 4] = [false, true, false, false];
        const O: [bool; 4] = [false, false, true, false];
        const A: [bool; 4] = [false, false, false, true];
        const NONE: [bool; 4] = [false; 4];
        let cases: &[(&str, Mutate, [bool; 4])] = &[
            ("folder_path", |f| f.folder_path = "C:\\x".into(), NONE),
            ("search_pattern", |f| f.search_pattern = "x".into(), NONE),
            ("target_excel", |f| f.target_excel = false, T),
            ("target_word", |f| f.target_word = false, T),
            ("target_powerpoint", |f| f.target_powerpoint = false, T),
            ("target_pdf", |f| f.target_pdf = false, T),
            ("target_text", |f| f.target_text = false, T),
            ("include_subfolders", |f| f.include_subfolders = false, T),
            ("exclude_pattern", |f| f.exclude_pattern = "x".into(), E),
            ("file_not_contains", |f| f.file_not_contains = "x".into(), E),
            ("case_sensitive", |f| f.case_sensitive = true, O),
            ("distinguish_width", |f| f.distinguish_width = true, O),
            ("skip_strikethrough", |f| f.skip_strikethrough = true, O),
            ("exclude_hidden", |f| f.exclude_hidden = true, O),
            (
                "pdf_fuzzy_whitespace",
                |f| f.pdf_fuzzy_whitespace = false,
                O,
            ),
            ("include_formulas", |f| f.include_formulas = true, O),
            (
                "filename_filter",
                |f| f.filename_filter = "*.xlsx".into(),
                A,
            ),
            ("exclude_filter", |f| f.exclude_filter = "tmp*".into(), A),
            (
                "exclude_folder_pattern",
                |f| f.exclude_folder_pattern = ".git".into(),
                A,
            ),
            (
                "modified_after_str",
                |f| f.modified_after_str = "2026-01-01".into(),
                A,
            ),
            (
                "modified_before_str",
                |f| f.modified_before_str = "2026-12-31".into(),
                A,
            ),
            (
                "max_file_size_mb_str",
                |f| f.max_file_size_mb_str = "10".into(),
                A,
            ),
            (
                "search_timeout_str",
                |f| f.search_timeout_str = "5".into(),
                A,
            ),
            ("max_search_threads", |f| f.max_search_threads = 2, A),
        ];
        for (name, mutate, want) in cases {
            let mut form = FormState::default();
            mutate(&mut form);
            let got = flags(&chip_summary(&form));
            assert_eq!(&got, want, "{name}");
        }
    }

    #[test]
    fn whitespace_only_text_fields_count_as_default() {
        let form = FormState {
            filename_filter: "   ".into(),
            max_file_size_mb_str: " 50 ".into(),
            exclude_pattern: " ".into(),
            ..Default::default()
        };
        let s = chip_summary(&form);
        assert_eq!(flags(&s), [false; 4]);
    }

    #[test]
    fn types_summary_lists_one_or_two_and_counts_three_or_more() {
        let only = |excel, word, ppt, pdf, text| FormState {
            target_excel: excel,
            target_word: word,
            target_powerpoint: ppt,
            target_pdf: pdf,
            target_text: text,
            ..Default::default()
        };
        let s = |f: FormState| chip_summary(&f).types.summary;
        assert_eq!(s(only(true, false, false, true, false)), "Excel・PDF");
        assert_eq!(s(only(false, true, false, false, false)), "Word");
        assert_eq!(s(only(true, true, true, false, false)), "3 種");
        assert_eq!(s(only(false, false, false, false, false)), "なし");
        let no_sub = FormState {
            include_subfolders: false,
            ..Default::default()
        };
        assert_eq!(s(no_sub), "すべて・直下のみ");
    }

    #[test]
    fn exclude_summary_counts_terms_per_field() {
        let f = FormState {
            exclude_pattern: "a;b".into(),
            file_not_contains: "c".into(),
            ..Default::default()
        };
        assert_eq!(chip_summary(&f).exclude.summary, "行 2・ファイル 1");
        let f = FormState {
            file_not_contains: "c".into(),
            ..Default::default()
        };
        assert_eq!(chip_summary(&f).exclude.summary, "ファイル 1");
    }

    #[test]
    fn options_and_advanced_summaries_count_changes() {
        let f = FormState {
            case_sensitive: true,
            include_formulas: true,
            max_search_threads: 4,
            ..Default::default()
        };
        let s = chip_summary(&f);
        assert_eq!(s.options.summary, "2 件変更");
        assert_eq!(s.advanced.summary, "1 件変更");
    }

    /// D4: 正規表現 ON は case_sensitive / distinguish_width を true にする。
    /// それを「変更」と数えると、正規表現を ON にしただけで常に「2 件変更」になる。
    #[test]
    fn regex_on_alone_keeps_options_chip_default() {
        let mut f = FormState {
            use_regex: true,
            ..Default::default()
        };
        apply_regex_toggle(&mut f);
        assert!(f.case_sensitive && f.distinguish_width);
        let s = chip_summary(&f);
        assert_eq!(flags(&s), [false; 4]);
    }

    #[test]
    fn regex_off_resets_case_and_width_flags() {
        let mut f = FormState {
            use_regex: false,
            case_sensitive: true,
            distinguish_width: true,
            ..Default::default()
        };
        apply_regex_toggle(&mut f);
        assert!(!f.case_sensitive && !f.distinguish_width);
    }

    #[test]
    fn reset_keeps_folder_pattern_regex_and_restores_the_rest() {
        let mut f = FormState {
            folder_path: "C:\\data".into(),
            search_pattern: "住所".into(),
            target_pdf: false,
            exclude_pattern: "x".into(),
            skip_strikethrough: true,
            max_search_threads: 3,
            ..Default::default()
        };
        reset_chip_groups(&mut f);
        assert_eq!(f.folder_path, "C:\\data");
        assert_eq!(f.search_pattern, "住所");
        assert!(!chip_summary(&f).any_modified());
    }

    /// D4: 正規表現 ON のままリセットしても distinguish_width=false に戻さない
    /// （`apply_session` の補正と同じ不変条件）。
    #[test]
    fn reset_under_regex_keeps_regex_implied_flags() {
        let mut f = FormState {
            use_regex: true,
            case_sensitive: false,
            distinguish_width: true,
            skip_strikethrough: true,
            ..Default::default()
        };
        reset_chip_groups(&mut f);
        assert!(f.use_regex);
        assert!(f.case_sensitive && f.distinguish_width);
        assert!(!f.skip_strikethrough);
    }

    // ─── グループ行モデル ───

    fn at(path: &str, loc: &str) -> MatchResult {
        let mut r = make_result(path, "", loc);
        r.file_path = format!("C:/root/{path}");
        r
    }

    fn render(rows: &[ResultRow], results: &[MatchResult]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                ResultRow::FileHeader {
                    first,
                    count,
                    collapsed,
                } => {
                    format!(
                        "H {} {} {}",
                        results[*first].file_name,
                        count,
                        if *collapsed { "▸" } else { "▾" }
                    )
                }
                ResultRow::Hit { index } => format!("  {}", results[*index].location),
            })
            .collect()
    }

    #[test]
    fn grouped_rows_sorted_orders_groups_by_path_and_hits_by_location() {
        let rs = vec![
            at("b.txt", "10行"),
            at("a.txt", "3行"),
            at("b.txt", "2行"),
            at("a.txt", "1行"),
        ];
        let visible: Vec<usize> = (0..rs.len()).collect();
        let rows = build_grouped_rows(&rs, &visible, &HashSet::new(), GroupOrder::Sorted);
        assert_eq!(
            render(&rows, &rs),
            [
                "H a.txt 2 ▾",
                "  1行",
                "  3行",
                "H b.txt 2 ▾",
                "  2行",
                "  10行"
            ]
        );
    }

    #[test]
    fn grouped_rows_arrival_keeps_first_seen_group_order_and_visible_order() {
        let rs = vec![at("b.txt", "10行"), at("a.txt", "3行"), at("b.txt", "2行")];
        let visible = vec![0, 1, 2];
        let rows = build_grouped_rows(&rs, &visible, &HashSet::new(), GroupOrder::Arrival);
        assert_eq!(
            render(&rows, &rs),
            ["H b.txt 2 ▾", "  10行", "  2行", "H a.txt 1 ▾", "  3行"]
        );
    }

    #[test]
    fn grouped_rows_respect_visible_subset_and_collapsed_groups() {
        let rs = vec![at("a.txt", "1行"), at("a.txt", "2行"), at("b.txt", "1行")];
        let collapsed: HashSet<String> = [rs[2].file_path.clone()].into_iter().collect();
        let rows = build_grouped_rows(&rs, &[1, 2], &collapsed, GroupOrder::Sorted);
        assert_eq!(render(&rows, &rs), ["H a.txt 1 ▾", "  2行", "H b.txt 1 ▸"]);
    }

    #[test]
    fn grouped_rows_first_points_at_first_listed_hit() {
        let rs = vec![at("a.txt", "9行"), at("a.txt", "1行")];
        let rows = build_grouped_rows(&rs, &[0, 1], &HashSet::new(), GroupOrder::Sorted);
        assert_eq!(
            rows[0],
            ResultRow::FileHeader {
                first: 1,
                count: 2,
                collapsed: false
            }
        );
    }

    /// 参照実装: その場で可視行を Folder・昇順にソートし、`file_path` で束ねる。
    /// （旧 `build_grouped_rows(Sorted)` の考え方をそのまま写したもの）
    fn reference_grouped_rows(
        results: &[MatchResult],
        visible: &[usize],
        collapsed: &HashSet<String>,
    ) -> Vec<ResultRow> {
        let mut ordered = visible.to_vec();
        ordered.sort_by(|&a, &b| {
            compare_sort_keys(
                &sort_keys(&results[a], ResultColumn::Folder),
                &sort_keys(&results[b], ResultColumn::Folder),
                true,
            )
        });
        let mut paths: Vec<&str> = Vec::new();
        for &i in &ordered {
            if !paths.contains(&results[i].file_path.as_str()) {
                paths.push(results[i].file_path.as_str());
            }
        }
        let mut rows = Vec::new();
        for p in paths {
            let hits: Vec<usize> = ordered
                .iter()
                .copied()
                .filter(|&i| results[i].file_path == p)
                .collect();
            let is_collapsed = collapsed.contains(p);
            rows.push(ResultRow::FileHeader {
                first: hits[0],
                count: hits.len(),
                collapsed: is_collapsed,
            });
            if !is_collapsed {
                rows.extend(hits.into_iter().map(|index| ResultRow::Hit { index }));
            }
        }
        rows
    }

    /// 同じ並び（Folder・昇順）を、全件ソートの結果を絞り込んで得る新しい経路。
    fn grouped_rows_via_cached_order(
        results: &[MatchResult],
        folder_order: &[usize],
        filter: &str,
        collapsed: &HashSet<String>,
    ) -> Vec<ResultRow> {
        let visible = filter_sorted_order(results, folder_order, filter);
        bundle_grouped_rows(results, &visible, collapsed)
    }

    /// AC-P1: 新しい経路の行が、参照実装（その場で全件ソートして束ねる）と一致する。
    /// `natural_key` が衝突する名前（資料1 / 資料01）・同じフォルダに複数ファイル・
    /// 1 ファイルに複数ヒットを含み、絞り込みと折りたたみの組み合わせで確かめる。
    #[test]
    fn cached_folder_order_rows_equal_the_reference_for_every_filter_and_collapse() {
        let mk = |dir: &str, name: &str, loc: &str, n: usize| {
            let mut r = make_result(name, "", loc);
            r.file_name = format!("{dir}\\{name}");
            r.file_path = format!("C:/root/{dir}/{name}");
            r.highlighted = format!("hit {n}");
            r
        };
        // 到着順はわざと入り乱れさせる。資料1 と 資料01 は natural_key が同じなので、
        // 場所が同じヒットが別ファイルから交互に並ぶ。
        let rs = vec![
            mk("b", "資料1.docx", "2行", 0),
            mk("a", "z.docx", "1行", 1),
            mk("b", "資料01.docx", "1行", 2),
            mk("b", "資料1.docx", "1行", 3),
            mk("a", "y.docx", "5行", 4),
            mk("b", "資料01.docx", "2行", 5),
            mk("a", "z.docx", "3行", 6),
            mk("c", "資料1.docx", "1行", 7),
            mk("a", "y.docx", "10行", 8),
            mk("a", "y.docx", "2行", 9),
        ];
        let folder_order = compute_folder_order(&rs);
        assert_eq!(folder_order.len(), rs.len());

        let all_paths: HashSet<String> = rs.iter().map(|r| r.file_path.clone()).collect();
        let collapse_sets: [HashSet<String>; 3] = [
            HashSet::new(),
            ["C:/root/b/資料01.docx".to_owned()].into_iter().collect(),
            all_paths,
        ];
        for filter in ["", "資料", "資料01", "A\\", "docx", "zzz"] {
            for collapsed in &collapse_sets {
                let all: Vec<usize> = (0..rs.len()).collect();
                let visible = filter_sorted_order(&rs, &all, filter);
                if filter == "A\\" {
                    // 区切りを含む絞り込みが空振りして "zzz" と同じにならないこと
                    assert!(!visible.is_empty() && visible.len() < rs.len());
                }
                let expected = reference_grouped_rows(&rs, &visible, collapsed);
                let actual = grouped_rows_via_cached_order(&rs, &folder_order, filter, collapsed);
                assert_eq!(
                    actual,
                    expected,
                    "filter={filter:?} collapsed={}",
                    collapsed.len()
                );
            }
        }
        // 比較が空振りしていないこと（絞り込みなし・折りたたみなしで 10 ヒット + 5 見出し）。
        let rows = grouped_rows_via_cached_order(&rs, &folder_order, "", &HashSet::new());
        assert_eq!(rows.len(), 10 + 5);
    }

    #[test]
    fn grouped_rows_empty_visible_is_empty() {
        let rs = vec![at("a.txt", "1行")];
        assert!(build_grouped_rows(&rs, &[], &HashSet::new(), GroupOrder::Sorted).is_empty());
    }

    fn skipped(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(p, r)| (p.to_string(), r.to_string()))
            .collect()
    }

    #[test]
    fn path_order_ignores_case_then_uses_the_original_text() {
        let items = skipped(&[("b.txt", ""), ("A.txt", ""), ("a.txt", ""), ("C", "")]);
        assert_eq!(path_order(&items), [1, 2, 0, 3]);
    }

    #[test]
    fn path_order_keeps_arrival_order_for_the_same_path() {
        let items = skipped(&[("b", "3"), ("a", "2"), ("a", "1"), ("a", "3")]);
        assert_eq!(path_order(&items), [1, 2, 3, 0]);
    }

    #[test]
    fn group_by_reason_orders_by_count_then_reason_and_sorts_paths() {
        let items = skipped(&[
            ("z", "少"),
            ("c", "多"),
            ("B", "同b"),
            ("a", "多"),
            ("y", "同a"),
            ("b", "多"),
            ("d", "同b"),
            ("x", "同a"),
        ]);
        let groups = group_by_reason(&items);
        let got: Vec<(&str, Vec<usize>)> = groups
            .iter()
            .map(|g| (g.reason.as_str(), g.indices.clone()))
            .collect();
        assert_eq!(
            got,
            [
                ("多", vec![3, 5, 1]),
                ("同a", vec![7, 4]),
                ("同b", vec![2, 6]),
                ("少", vec![0]),
            ]
        );
    }

    #[test]
    fn group_by_reason_of_nothing_is_empty() {
        assert!(group_by_reason(&[]).is_empty());
        assert!(path_order(&[]).is_empty());
        assert!(skipped_rows(&[], &HashSet::new()).is_empty());
    }

    #[test]
    fn skipped_rows_lists_files_only_under_open_reasons() {
        let items = skipped(&[("b", "x"), ("a", "x"), ("c", "y")]);
        let groups = group_by_reason(&items);
        let closed = skipped_rows(&groups, &HashSet::new());
        assert_eq!(
            closed,
            [
                SkippedRow::Header {
                    group: 0,
                    expanded: false
                },
                SkippedRow::Header {
                    group: 1,
                    expanded: false
                },
            ]
        );
        let open: HashSet<String> = ["x".to_owned()].into_iter().collect();
        assert_eq!(
            skipped_rows(&groups, &open),
            [
                SkippedRow::Header {
                    group: 0,
                    expanded: true
                },
                SkippedRow::File { index: 1 },
                SkippedRow::File { index: 0 },
                SkippedRow::Header {
                    group: 1,
                    expanded: false
                },
            ]
        );
    }
}
