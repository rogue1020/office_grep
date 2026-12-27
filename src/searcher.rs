use rayon::prelude::*;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use crate::criteria::SearchCriteria;
use crate::file_format::FileFormat;
use crate::matcher::{
    build_combined_fuzzy_pdf_pattern, build_combined_pattern, build_fuzzy_pdf_pattern,
    build_pattern, split_filter_terms, split_search_terms,
};
use crate::parser_registry::OwnedPatternSet;
use crate::result::MatchResult;

/// UI スレッドに送るメッセージ
pub enum SearchMsg {
    /// 1件の結果
    Result(MatchResult),
    /// 進捗: (完了ファイル数, 総ファイル数)
    Progress(usize, usize),
    /// 現在処理中のファイルパス（search_file 呼び出し直前に送信）
    CurrentFile(String),
    /// スキップ一覧（GUI の「エラー」タブ）に載せる 1 件: (パス, 理由)。
    /// 処理できなかったファイルのほか、結果を返したうえでの警告
    /// （PDF の読めなかったページ、ZIP 系の形式の読めなかったパート。
    /// `send_file_warnings`）も載る
    Skipped(String, String),
    /// 対象外ファイル: (パス, 理由)
    NotTarget(String, String),
    /// 検索完了
    Done,
    /// エラーメッセージ
    Error(String),
}

/// `search_file` の失敗を表す型安全エラー。
/// `Binary` はバイナリ扱いで「対象外」タブへ、`Skipped` はスキップ一覧へルーティングされる。
#[derive(Debug)]
pub(crate) enum FileSearchError {
    Binary(String),
    Skipped(String),
}

impl From<String> for FileSearchError {
    /// フォーマット別パーサーからの `String` エラーはすべて `Skipped` として扱う。
    fn from(s: String) -> Self {
        Self::Skipped(s)
    }
}

/// 明らかなバイナリ形式: 走査の段でスキップ（target_text=true でも対象外）
/// 載せる基準: `ARCHITECTURE.md` DP-PARSER-12
static BINARY_EXTS: &[&str] = &[
    // 実行ファイル・ライブラリ
    "exe", "dll", "wasm", "so", "dylib", // Java パッケージ
    "jar", "war", "ear", // Python バイトコード
    "pyc", "pyo", // アーカイブ
    "zip", "gz", "tar", "7z", "rar", "bz2", "xz", "zst", "br", "cab", "msi", "iso",
    // 画像
    "png", "jpg", "jpeg", "gif", "bmp", "ico", "webp", "tiff", "tif", // 音声・動画
    "mp3", "mp4", "avi", "mov", "wav", "flac", "aac", "ogg", "mkv", "wmv",
    // データベース・バイナリデータ
    "sqlite", "sqlite3", "mdb", "accdb", "parquet", // フォント
    "ttf", "otf", "woff", "woff2", // システム
    "bin",
];

/// 拡張子(ドットなし・小文字)が SearchCriteria の対象種別に該当するかを判定する
fn is_target_extension(ext: &str, criteria: &SearchCriteria) -> bool {
    match crate::parser_registry::format_of(ext) {
        Some(FileFormat::Excel) => criteria.target_excel,
        Some(FileFormat::Word) => criteria.target_word,
        Some(FileFormat::PowerPoint) => criteria.target_powerpoint,
        Some(FileFormat::Pdf) => criteria.target_pdf,
        Some(FileFormat::Text) => criteria.target_text,
        Some(FileFormat::LegacyUnsupported) => {
            // .doc/.ppt は target_word/target_powerpoint が true でも収集（seq_files で処理）
            criteria.target_word || criteria.target_powerpoint
        }
        None => {
            // 未知拡張子: テキスト自動判定候補（BINARY_EXTS でなければ target_text で通す）
            if criteria.target_text {
                !BINARY_EXTS.contains(&ext)
            } else {
                false
            }
        }
    }
}

/// スレッド数が自動（0）のときの数を計算する（CPU数の半分、最小1）
pub(crate) fn auto_thread_count(cpu_count: usize) -> usize {
    (cpu_count / 2).max(1)
}

/// バックグラウンドスレッドで検索を実行する
///
/// pdf_oxide のフォントキャッシュの上限をプロセス全体で 0 にし、戻さない（DP-PDF-6）。
pub fn start_search(
    criteria: SearchCriteria,
    sender: mpsc::Sender<SearchMsg>,
    cancel: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        // pdf_oxide のフォントキャッシュは検索後もメモリを抱え込むため無効にする（DP-PDF-6）
        pdf_oxide::set_global_font_cache_capacity(0);

        let Some(patterns) = compile_patterns(&criteria, &sender) else {
            let _ = sender.send(SearchMsg::Done);
            return;
        };

        let Some(files) = enumerate_target_files(&criteria, &sender) else {
            let _ = sender.send(SearchMsg::Done);
            return;
        };
        // D4: ドリルダウン対象が全て消えた場合の警告
        // Error 後も Done まで処理を続けることで UI が "検索中" 状態のまま固まらないようにする
        if files.is_empty() && !criteria.restrict_to_files.is_empty() {
            let _ = sender.send(SearchMsg::Error(
                "ドリルダウン対象ファイルが見つかりません（パスが変わった可能性があります）"
                    .to_string(),
            ));
        }
        // 総数の通知はスレッドプール構築より前に行う。
        // プール構築に失敗しても（Error → Done で終わる経路でも）UI が総数を受け取れる
        // 状態を保つため。分割前からこの順序であり、変えると失敗時に総数が 0 のままになる。
        let _ = sender.send(SearchMsg::Progress(0, files.len()));

        let Some(pool) = build_thread_pool(&criteria, &sender) else {
            let _ = sender.send(SearchMsg::Done);
            return;
        };

        process_files(files, &criteria, &patterns, &pool, &sender, &cancel);

        let _ = sender.send(SearchMsg::Done);
    });
}

/// 検索ルートからの相対パスを表示用の文字列にする（結果の `file_name`・スキップ／対象外の通知・
/// 走査エラーで共通）。区切りは Windows の `\` のまま（`ARCHITECTURE.md` DP-PARSER-4）。
///
/// `path` が `root` の下にないときは `path` をそのまま文字列にする。
pub(crate) fn relative_display_path(path: &Path, root: &Path) -> String {
    path.trim_prefix(root).to_string_lossy().into_owned()
}

/// 対象外・スキップの通知に載せるパス。検索ルートからの相対表記。
///
/// ルート自体を指すときは相対パスが空になるため、絶対パスのまま表示する。
fn notice_path(path: &Path, root: &Path) -> String {
    let relative = relative_display_path(path, root);
    if relative.is_empty() {
        path.to_string_lossy().into_owned()
    } else {
        relative
    }
}

/// 走査エラー（アクセス拒否・存在しないルート等）をスキップ通知に変換する。
fn walk_error_msg(path: &Path, err: &std::io::Error, root: &Path) -> SearchMsg {
    SearchMsg::Skipped(
        notice_path(path, root),
        format!("フォルダを読み取れません（{err}）"),
    )
}

/// 名前をそのまま扱えないファイル・フォルダの、対象外の理由。扱えるなら `None`。
fn rejected_name_reason(name: &str) -> Option<&'static str> {
    if crate::folder_check::ends_with_dot_or_space(name) {
        return Some("末尾が「.」か空白の名前（Windows が別の名前として扱う）");
    }
    // 予約名は拡張子が付いてもデバイス名になりうるので、最初の `.` より前だけを比べる
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    RESERVED_DEVICE_NAMES
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
        .then_some("Windows の予約名（デバイスとして扱われることがある）")
}

/// Windows がデバイス名として予約している名前。
const RESERVED_DEVICE_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "COM¹", "COM²", "COM³", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8",
    "LPT9", "LPT¹", "LPT²", "LPT³", "CONIN$", "CONOUT$",
];

/// Office が編集中に作る一時ファイルを対象外にするときの理由。
const OFFICE_TEMP_REASON: &str = "Office の一時ファイル（~$ で始まる名前）";

/// リンクを対象外にするときの理由。
const LINK_REASON: &str = "リンク（シンボリックリンク・ジャンクションは追跡しない）";

/// `path` の要素のうち `root` より下のもの（`root` の下にないパスは、ドライブのルートより下の
/// すべて）に、リンクがあるか。調べられない要素があれば `Err`。
///
/// `symlink_metadata` は途中のリンクをたどるので、上の要素から順に調べ、リンクで打ち切る。
fn has_link_below(path: &Path, root: &Path) -> std::io::Result<bool> {
    let skip = if path.starts_with(root) {
        root.components().count()
    } else {
        0
    };
    let mut current = PathBuf::new();
    for (index, component) in path.components().enumerate() {
        current.push(component);
        if index < skip || !matches!(component, Component::Normal(_)) {
            continue;
        }
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => return Ok(true),
            Ok(_) => {}
            // 存在しないときは、後の `is_file` に任せる
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        }
    }
    Ok(false)
}

/// `root` を走査して、ファイルを `on_file` に渡す。フォルダは `open` で開く。
///
/// フォルダを開くと、その名前を Windows が別の名前に読み替えた先（隣のリンクの行き先）まで
/// 開くことがある。そのため、開くのはフォルダ除外・名前の検査・リンクの検査を通ったものだけにする。
/// `root` 自身は名前を調べず、リンクでも開く。
///
/// 深い階層でスタックがあふれないように、再帰せず、これから開くフォルダを積んで回す。
fn walk_folder<E>(
    root: &Path,
    include_subfolders: bool,
    excluded: &[glob::Pattern],
    sender: &mpsc::Sender<SearchMsg>,
    mut open: impl FnMut(&Path) -> std::io::Result<E>,
    mut on_file: impl FnMut(PathBuf),
) where
    E: Iterator<Item = std::io::Result<std::fs::DirEntry>>,
{
    let report = |path: &Path, err: &std::io::Error| {
        let _ = sender.send(walk_error_msg(path, err, root));
    };
    let not_target = |path: &Path, reason: &str| {
        let shown = notice_path(path, root);
        let _ = sender.send(SearchMsg::NotTarget(shown, reason.to_string()));
    };

    let file_type = match std::fs::symlink_metadata(root) {
        Ok(meta) => meta.file_type(),
        Err(err) => return report(root, &err),
    };
    if file_type.is_symlink() {
        // 行き先がフォルダなら中を検索する。行き先がファイルのときは読まずに対象外にする
        match std::fs::metadata(root) {
            Err(err) => return report(root, &err),
            Ok(meta) => {
                if !meta.is_dir() {
                    return not_target(root, LINK_REASON);
                }
            }
        }
    } else if !file_type.is_dir() {
        return on_file(root.to_path_buf());
    }

    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = match open(&dir) {
            Ok(entries) => entries,
            Err(err) => {
                report(&dir, &err);
                continue;
            }
        };
        let found_from = pending.len();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                // どの項目で失敗したかは分からないので、ルートのパスで通知する
                Err(err) => {
                    report(root, &err);
                    continue;
                }
            };
            let path = entry.path();
            // リンクはたどらない（ジャンクションも `is_symlink` になる）
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(err) => {
                    report(&path, &err);
                    continue;
                }
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // 除外したリンクを「追跡しないリンク」の通知に流さないよう、リンクも名前で除外する
            if (file_type.is_dir() || file_type.is_symlink()) && !excluded.is_empty() {
                let lower = name.to_lowercase();
                if excluded.iter().any(|p| p.matches(&lower)) {
                    continue;
                }
            }
            if let Some(reason) = rejected_name_reason(&name) {
                not_target(&path, reason);
            } else if file_type.is_symlink() {
                // リンクは追跡しない（リンク先が UNC だと S-9 を迂回して SMB 認証が走る）。
                // 黙って消えると中身を検索したように見えるため、対象外として通知する
                not_target(&path, LINK_REASON);
            } else if file_type.is_dir() {
                if include_subfolders {
                    pending.push(path);
                }
            } else if file_type.is_file() {
                on_file(path);
            }
        }
        // 積んだ順の逆から取り出すので、並びを返して一覧の順に開く（通知もその順になる）
        pending[found_from..].reverse();
    }
}

/// 検索対象のファイル一覧を作る。
///
/// ドリルダウン指定があればそのリストを、なければ [`walk_folder`] でフォルダを走査する。
/// 続けてサイズ上限（S-6）・更新日時・ファイル名グロブでふるいにかける。
/// 対象外・スキップは走査中に `NotTarget` / `Skipped` として通知する。
///
/// グロブ長上限（S-7）に触れた場合だけ `Error` を送って `None` を返す。
/// `Done` は呼び出し側が送る。
fn enumerate_target_files(
    criteria: &SearchCriteria,
    sender: &mpsc::Sender<SearchMsg>,
) -> Option<Vec<PathBuf>> {
    // S-7: 長すぎるグロブは、コンパイルもフォルダの列挙もせずに止める
    if let Err(e) = check_criteria_filter_lengths(criteria) {
        let _ = sender.send(SearchMsg::Error(e));
        return None;
    }

    let mut files: Vec<PathBuf> = if !criteria.restrict_to_files.is_empty() {
        // ドリルダウン: 走査をせず → 「対象外」スキップ通知を発生させない
        // ただし、前回の検索の後でリンクに差し替わったものは通知して読まない
        let mut f: Vec<PathBuf> = criteria
            .restrict_to_files
            .iter()
            .filter(|f| {
                let relative = || notice_path(f, &criteria.folder_path);
                let msg = match has_link_below(f, &criteria.folder_path) {
                    Ok(false) => return true,
                    Ok(true) => SearchMsg::NotTarget(relative(), LINK_REASON.to_string()),
                    Err(err) => SearchMsg::Skipped(
                        relative(),
                        format!("リンクかどうかを確認できません（{err}）"),
                    ),
                };
                let _ = sender.send(msg);
                false
            })
            // `is_file` はリンクをたどるので、上の判定より後に置く
            .filter(|f| f.is_file())
            .cloned()
            .collect();
        f.sort();
        f
    } else {
        // 通常検索: フォルダを走査
        // フォルダ除外パターンをビルド（exclude_filter と同じグロブ構文・大文字小文字同一視）
        // 無効なパターンは黙って捨てず通知し、有効なパターンで続ける（`exclude_filter` と同じ）
        let mut invalid_excl_folders: Vec<String> = Vec::new();
        let excl_folder_pats: Vec<glob::Pattern> = criteria
            .exclude_folder_pattern
            .split(';')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .filter_map(|p| match glob::Pattern::new(&p.to_lowercase()) {
                Ok(pat) => Some(pat),
                Err(_) => {
                    invalid_excl_folders.push(p.to_string());
                    None
                }
            })
            .collect();
        if !invalid_excl_folders.is_empty() {
            let _ = sender.send(SearchMsg::Error(format!(
                "フォルダ除外に無効なパターンがあります: {}",
                invalid_excl_folders.join(", ")
            )));
        }

        let mut found: Vec<PathBuf> = Vec::new();
        walk_folder(
            &criteria.folder_path,
            criteria.include_subfolders,
            &excl_folder_pats,
            sender,
            |dir| std::fs::read_dir(dir),
            |path| {
                let notify = |reason: &str| {
                    let shown = notice_path(&path, &criteria.folder_path);
                    let _ = sender.send(SearchMsg::NotTarget(shown, reason.to_string()));
                };
                // 拡張子より先に調べる。種別の設定に関わらず、中身は検索しない
                let name = path.file_name().unwrap_or(path.as_os_str());
                if name.to_string_lossy().starts_with("~$") {
                    return notify(OFFICE_TEMP_REASON);
                }
                let ext_lower = crate::parser_registry::ext_key(&path);

                if is_target_extension(&ext_lower, criteria) {
                    found.push(path);
                } else {
                    let reason = if BINARY_EXTS.contains(&ext_lower.as_str()) {
                        "バイナリ形式（拡張子）"
                    } else {
                        "検索対象外の拡張子"
                    };
                    notify(reason);
                }
            },
        );
        found.sort();
        found
    };

    // S-6: ファイルサイズ上限チェック（OS メタデータで判定し、ファイル本体は読まない）。
    // 例外として、上限を超えた未知拡張子のファイルだけは先頭 512 バイトで中身を判定し、
    // バイナリなら「サイズ超過」ではなく対象外として通知する（DP-PARSER-12）
    const MB: u64 = 1024 * 1024;
    let max_bytes = if criteria.max_file_size_mb == 0 {
        u64::MAX
    } else {
        criteria.max_file_size_mb * MB
    };
    files.retain(|path| {
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if size > max_bytes {
            let relative = notice_path(path, &criteria.folder_path);
            let ext = crate::parser_registry::ext_key(path);
            let unknown_binary = crate::parser_registry::format_of(&ext).is_none()
                && crate::parser_registry::head_looks_binary(path).unwrap_or(false);
            let msg = if unknown_binary {
                SearchMsg::NotTarget(
                    relative,
                    crate::parser_registry::BINARY_CONTENT_REASON.to_string(),
                )
            } else {
                SearchMsg::Skipped(
                    relative,
                    format!("サイズ超過 ({:.1} MB)", size as f64 / MB as f64),
                )
            };
            let _ = sender.send(msg);
            false
        } else {
            true
        }
    });

    // 更新日時フィルタ（OSメタデータのみ使用・ファイル未読）
    if criteria.modified_after.is_some() || criteria.modified_before.is_some() {
        files.retain(|path| {
            let file_date = std::fs::metadata(path)
                .and_then(|m| m.modified())
                .ok()
                .map(|t| {
                    let dt: chrono::DateTime<chrono::Local> = t.into();
                    dt.date_naive()
                });
            let Some(date) = file_date else {
                return true; // メタデータ取得失敗は通す
            };
            if let Some(after) = criteria.modified_after
                && date < after
            {
                return false;
            }
            if let Some(before) = criteria.modified_before
                && date > before
            {
                return false;
            }
            true
        });
    }

    let include_pat: Option<glob::Pattern> = if criteria.filename_filter.trim().is_empty() {
        None
    } else {
        match glob::Pattern::new(&criteria.filename_filter.to_lowercase()) {
            Ok(p) => Some(p),
            Err(_) => {
                let _ = sender.send(SearchMsg::Error(format!(
                    "ファイル名フィルタが無効なパターンです: {}",
                    criteria.filename_filter
                )));
                None
            }
        }
    };
    // 除外フィルタ: セミコロン区切りで複数パターン対応
    let invalid_excl: Vec<String> = criteria
        .exclude_filter
        .split(';')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .filter(|p| glob::Pattern::new(&p.to_lowercase()).is_err())
        .map(|s| s.to_string())
        .collect();
    if !invalid_excl.is_empty() {
        let _ = sender.send(SearchMsg::Error(format!(
            "除外フィルタに無効なパターンがあります: {}",
            invalid_excl.join(", ")
        )));
    }
    let exclude_pats: Vec<glob::Pattern> = criteria
        .exclude_filter
        .split(';')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .filter_map(|p| glob::Pattern::new(&p.to_lowercase()).ok())
        .collect();
    if include_pat.is_some() || !exclude_pats.is_empty() {
        files.retain(|path| {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            if let Some(ref p) = include_pat
                && !p.matches(&name)
            {
                return false;
            }
            !exclude_pats.iter().any(|p| p.matches(&name))
        });
    }

    Some(files)
}

/// 検索語1語ぶんの「後判定用」パターン（`general`/`pdf` を対で持つ）。
///
/// A2（複数キーワード一括検索）: 主検索は `;` 区切りの語を結合した1本の正規表現で
/// パーサーに渡す（パーサー側は変更しない）が、「どの語にヒットしたか」は
/// `dispatch()` の結果（`MatchResult::full_value`）に対して語ごとに個別の正規表現で
/// 後判定する必要がある。この後判定用パターンも PDF fuzzy 変換の有無で `general`/`pdf`
/// が分かれるため、`OwnedPatternSet` と同じ「対で持つ」設計にする
/// （DP-PDF-5 と同じ理由。詳細: `ARCHITECTURE.md` DP-PDF-5 / DP-SEARCH-1）。
#[derive(Clone)]
struct TermPattern {
    /// 表示用の生の語（「ヒットした語」列にそのまま出す）。
    text: String,
    patterns: OwnedPatternSet,
}

/// 検索条件からコンパイル済みの正規表現一式。
struct CompiledPatterns {
    /// 主検索パターン（通常版 + PDF fuzzy 版の組）。
    /// PDF は `pdf_fuzzy_whitespace` が有効なら `pdf` が fuzzy 変換済み、無効なら
    /// `general` と同一。「照合するパターン」の経路をこの組1本に統一する
    /// （DP-PDF-5 対応、詳細: `ARCHITECTURE.md` DP-PDF-5）。
    /// `parser_registry::dispatch()` が PDF のときだけ `pdf` を使う。
    pattern: OwnedPatternSet,
    /// `criteria.search_pattern` を `;` 区切りで分割した語ごとの後判定用パターン。
    /// `search_file()` が `dispatch()` の結果に対して「どの語にヒットしたか」
    /// （`MatchResult::matched_terms`）を判定するために使う（DP-SEARCH-1）。
    terms: Vec<TermPattern>,
    exclude_regexes: Vec<regex::Regex>,
    /// `file_not_contains` の `;` 区切り N パターンを 1 本に結合した正規表現の組。
    /// 指定なし（空）の場合は `None`（第2パスをスキップする）。
    /// N 本を個別にコンパイルして dispatch() を N 回再呼び出ししていた旧実装から、
    /// 1 本に結合して dispatch() を 1 回にする最適化
    /// （詳細: `ARCHITECTURE.md`「非同期処理の仕組み」`file_not_contains` の第2パス）。
    /// `general`/`pdf` を対で持つ `OwnedPatternSet` にすることで、
    /// 「pdf 版だけ欠ける」不整合を型で排除する（DP-PDF-5）。
    file_not_contains: Option<OwnedPatternSet>,
}

/// 検索パターン・除外パターン・ファイル除外パターンの、欄ごとの文字数の上限。
const MAX_PATTERN_FIELD_CHARS: usize = 100_000;
/// 上の 3 欄の、欄ごとの語数の上限。
const MAX_PATTERN_TERMS: usize = 1_000;
/// グロブ系の欄の文字数の上限（S-7 / S-12）。
const MAX_FILTER_CHARS: usize = 200;
const FILTER_TOO_LONG: &str = "フィルタパターンが長すぎます（最大 200 文字）";

/// 3 欄の文字数と語数の上限を調べる。超えていればエラー文を返す。
///
/// 語を増やすとメモリの使用量が増えるので、正規表現を作る前に呼ぶ。
pub fn check_pattern_limits(
    search_pattern: &str,
    exclude_pattern: &str,
    file_not_contains: &str,
    use_regex: bool,
) -> Result<(), String> {
    type Split = fn(&str, bool) -> Vec<String>;
    let fields: [(&str, &str, Split); 3] = [
        ("検索パターン", search_pattern, split_search_terms),
        ("除外パターン", exclude_pattern, split_filter_terms),
        (
            "ファイル除外パターン",
            file_not_contains,
            split_filter_terms,
        ),
    ];
    for (label, value, split) in fields {
        let chars = value.chars().count();
        if chars > MAX_PATTERN_FIELD_CHARS {
            return Err(format!(
                "{label}が長すぎます（上限 100,000 文字、入力は {chars} 文字）"
            ));
        }
        let terms = split(value, use_regex).len();
        if terms > MAX_PATTERN_TERMS {
            return Err(format!(
                "{label}の語が多すぎます（上限 1,000 語、入力は {terms} 語）"
            ));
        }
    }
    Ok(())
}

fn check_criteria_pattern_limits(criteria: &SearchCriteria) -> Result<(), String> {
    check_pattern_limits(
        &criteria.search_pattern,
        &criteria.exclude_pattern,
        &criteria.file_not_contains,
        criteria.use_regex,
    )
}

/// グロブ系の欄の長さの上限を調べる（S-7 / S-12）。超えていればエラー文を返す。
/// バイト数ではなく文字数で数える（仕様とメッセージが「文字」）。
pub fn check_filter_lengths(filters: [&str; 4]) -> Result<(), String> {
    if filters.iter().any(|s| s.chars().count() > MAX_FILTER_CHARS) {
        return Err(FILTER_TOO_LONG.to_string());
    }
    Ok(())
}

fn check_criteria_filter_lengths(criteria: &SearchCriteria) -> Result<(), String> {
    check_filter_lengths([
        &criteria.filename_filter,
        &criteria.exclude_filter,
        &criteria.exclude_folder_pattern,
        &criteria.file_not_contains,
    ])
}

/// 主検索パターン `(general, pdf)` を組み立てる。パーサーへ渡すものと同じで、
/// 詳細ペインの全文の印（`SearchController::start`）にも使う。失敗時はエラー文。
pub fn main_search_patterns(
    criteria: &SearchCriteria,
) -> Result<(regex::Regex, regex::Regex), String> {
    // 検索を始める前に UI スレッドから呼ばれるので、ここでも上限を調べる
    check_criteria_pattern_limits(criteria)?;
    let terms = split_search_terms(&criteria.search_pattern, criteria.use_regex);
    if terms.is_empty() {
        return Err("検索パターンが空です".to_string());
    }
    let term_strs: Vec<&str> = terms.iter().map(String::as_str).collect();
    let (cs, iw) = (criteria.case_sensitive, criteria.ignore_width());
    // 語が1つなら単一パターン、2つ以上なら結合する（DP-SEARCH-1）
    let general = if let [single] = term_strs.as_slice() {
        build_pattern(single, criteria.use_regex, cs, iw)
    } else {
        build_combined_pattern(&term_strs, criteria.use_regex, cs, iw)
    }
    .map_err(|e| format!("正規表現エラー: {}", e))?;
    let pdf = if criteria.pdf_fuzzy_whitespace {
        if let [single] = term_strs.as_slice() {
            build_fuzzy_pdf_pattern(single, criteria.use_regex, cs, iw)
        } else {
            build_combined_fuzzy_pdf_pattern(&term_strs, criteria.use_regex, cs, iw)
        }
        .map_err(|e| format!("PDFパターンエラー: {}", e))?
    } else {
        general.clone()
    };
    Ok((general, pdf))
}

/// 検索パターン・除外パターン・ファイル除外パターンをコンパイルする。
///
/// いずれかが失敗したら `Error` を送って `None` を返す。`Done` は呼び出し側が送る
/// （検索の終了通知は経路によらず1箇所にまとめるため）。
fn compile_patterns(
    criteria: &SearchCriteria,
    sender: &mpsc::Sender<SearchMsg>,
) -> Option<CompiledPatterns> {
    // 長さと語数の上限は、どの正規表現を作るよりも先に調べる
    if let Err(e) = check_criteria_pattern_limits(criteria) {
        let _ = sender.send(SearchMsg::Error(e));
        return None;
    }
    if let Err(e) = check_criteria_filter_lengths(criteria) {
        let _ = sender.send(SearchMsg::Error(e));
        return None;
    }

    // A2（複数キーワード一括検索）: 検索パターン欄に書かれた `;` 区切りの語に分割する
    // （非正規表現モードのみ。正規表現モードは入力全体が1語）。`;` を含まなければ
    // 生文字列そのものが1語（前後スペースも保持）、`\;` は区切りにしない
    // （`matcher::split_search_terms` に集約。除外パターン・ファイル除外パターンの
    // 3欄で同じ分割規則を共有する。DP-SEARCH-1）。
    let terms = split_search_terms(&criteria.search_pattern, criteria.use_regex);
    if terms.is_empty() {
        let _ = sender.send(SearchMsg::Error("検索パターンが空です".to_string()));
        return None;
    }

    // 語ごとの後判定用パターン（`MatchResult::matched_terms` 用）。
    // エラー文言の帰属は既存の「正規表現エラー」経路に載せる。
    let mut term_patterns: Vec<TermPattern> = Vec::with_capacity(terms.len());
    for term in &terms {
        let general = match build_pattern(
            term,
            criteria.use_regex,
            criteria.case_sensitive,
            criteria.ignore_width(),
        ) {
            Ok(p) => p,
            Err(e) => {
                let _ = sender.send(SearchMsg::Error(format!("正規表現エラー: {}", e)));
                return None;
            }
        };
        let pdf = if criteria.pdf_fuzzy_whitespace {
            match build_fuzzy_pdf_pattern(
                term,
                criteria.use_regex,
                criteria.case_sensitive,
                criteria.ignore_width(),
            ) {
                Ok(p) => p,
                Err(e) => {
                    let _ = sender.send(SearchMsg::Error(format!("PDFパターンエラー: {}", e)));
                    return None;
                }
            }
        } else {
            general.clone()
        };
        term_patterns.push(TermPattern {
            text: term.clone(),
            patterns: OwnedPatternSet { general, pdf },
        });
    }

    // 主検索パターン: 語が1つなら単一パターン、2つ以上なら結合する。
    // 組み立ては詳細ペインの全文の印と共有する（`main_search_patterns`。DP-UI-7）。
    let (pattern, pdf_pattern) = match main_search_patterns(criteria) {
        Ok(p) => p,
        Err(e) => {
            let _ = sender.send(SearchMsg::Error(e));
            return None;
        }
    };

    // セミコロン区切りで複数パターンをコンパイルする（除外系で共通）
    let build_list = |raw: &str, label: &str| -> Option<Vec<regex::Regex>> {
        let mut out = Vec::new();
        for pat in split_filter_terms(raw, criteria.use_regex) {
            match build_pattern(
                &pat,
                criteria.use_regex,
                criteria.case_sensitive,
                criteria.ignore_width(),
            ) {
                Ok(r) => out.push(r),
                Err(e) => {
                    let _ = sender.send(SearchMsg::Error(format!("{}: {}", label, e)));
                    return None;
                }
            }
        }
        Some(out)
    };

    let exclude_regexes = build_list(&criteria.exclude_pattern, "除外パターンエラー")?;

    // file_not_contains: N パターンを 1 本の正規表現に結合する（exclude_pattern とは異なり
    // dispatch() の再実行コストが高いため、行レベル除外と違って結合の対象にする）。
    let fnc_terms = split_filter_terms(&criteria.file_not_contains, criteria.use_regex);
    let fnc_parts: Vec<&str> = fnc_terms.iter().map(String::as_str).collect();
    let file_not_contains = if fnc_parts.is_empty() {
        None
    } else {
        let general = match build_combined_pattern(
            &fnc_parts,
            criteria.use_regex,
            criteria.case_sensitive,
            criteria.ignore_width(),
        ) {
            Ok(r) => r,
            Err(e) => {
                let _ = sender.send(SearchMsg::Error(format!(
                    "ファイル除外パターンエラー: {}",
                    e
                )));
                return None;
            }
        };
        // PDF 版も同様に fuzzy 変換する（既に個別検証済みの raw パターンから作るため、
        // ここでのエラーは通常起きない。万一備えて同じエラー経路に載せる）。
        let pdf = if criteria.pdf_fuzzy_whitespace {
            match build_combined_fuzzy_pdf_pattern(
                &fnc_parts,
                criteria.use_regex,
                criteria.case_sensitive,
                criteria.ignore_width(),
            ) {
                Ok(r) => r,
                Err(e) => {
                    let _ = sender.send(SearchMsg::Error(format!(
                        "ファイル除外パターンエラー: {}",
                        e
                    )));
                    return None;
                }
            }
        } else {
            general.clone()
        };
        Some(OwnedPatternSet { general, pdf })
    };

    Some(CompiledPatterns {
        pattern: OwnedPatternSet {
            general: pattern,
            pdf: pdf_pattern,
        },
        terms: term_patterns,
        exclude_regexes,
        file_not_contains,
    })
}

/// 並列検索用の rayon スレッドプールを構築する。
///
/// `max_search_threads` が 0（自動）のときは `auto_thread_count` の数にする。
///
/// 構築できなければ `Error` を送って `None` を返す。`Done` は呼び出し側が送る。
fn build_thread_pool(
    criteria: &SearchCriteria,
    sender: &mpsc::Sender<SearchMsg>,
) -> Option<rayon::ThreadPool> {
    let num_threads = if criteria.max_search_threads == 0 {
        std::thread::available_parallelism()
            .map(|n| auto_thread_count(n.get()))
            .unwrap_or(1)
    } else {
        criteria.max_search_threads
    };
    match rayon::ThreadPoolBuilder::new()
        .num_threads(num_threads)
        .build()
    {
        Ok(p) => Some(p),
        Err(e) => {
            let _ = sender.send(SearchMsg::Error(format!("スレッドプール初期化失敗: {}", e)));
            None
        }
    }
}

/// スキップ一覧・対象外一覧に載せる理由 1 件の文字数の上限。ファイルの中の文字列が入ることが
/// あり、一覧は検索が終わっても残る。`PartFailures` の警告（5 件分）は切らない大きさにする
const MAX_LISTED_REASON_CHARS: usize = 3_000;

/// 理由の文を、一覧に載せる長さに収める。
fn listed_reason(reason: String) -> String {
    crate::zip_util::shorten_middle(reason, MAX_LISTED_REASON_CHARS)
}

/// ファイル検索の失敗理由を対応する `SearchMsg` に振り分けて送る。
///
/// 並列パスと逐次パスで完全に同一の処理なのでここに集約する。
/// 一方 `Ok` 側は両パスで異なる（並列側だけ結果送信中にもキャンセルを見る）ため
/// 意図的に集約していない。詳細は `process_files` のコメントを参照。
fn send_file_error(
    sender: &mpsc::Sender<SearchMsg>,
    criteria: &SearchCriteria,
    file_path: &std::path::Path,
    reason: FileSearchError,
) {
    let relative = notice_path(file_path, &criteria.folder_path);
    match reason {
        FileSearchError::Binary(msg) => {
            let _ = sender.send(SearchMsg::NotTarget(relative, listed_reason(msg)));
        }
        FileSearchError::Skipped(msg) => {
            let _ = sender.send(SearchMsg::Skipped(relative, listed_reason(msg)));
        }
    }
}

/// 結果を返したファイルの警告（PDF の読めなかったページなど）をスキップ一覧に送る。
fn send_file_warnings(
    sender: &mpsc::Sender<SearchMsg>,
    criteria: &SearchCriteria,
    file_path: &std::path::Path,
    warnings: Vec<String>,
) {
    if warnings.is_empty() {
        return;
    }
    let relative = notice_path(file_path, &criteria.folder_path);
    for w in warnings {
        let _ = sender.send(SearchMsg::Skipped(relative.clone(), listed_reason(w)));
    }
}

/// 対象ファイル群を検索して結果・進捗を送出する。
///
/// `.doc` / `.ppt` は COM がスレッドセーフでないため逐次処理、それ以外は rayon で
/// 並列処理する。完了カウンタ `done_count` と総数 `total` は**両パスで共有**するので、
/// 進捗は並列分と逐次分を合算して総数に到達する。
///
/// キャンセルの見方が両パスで意図的に非対称である点に注意:
/// - 並列パス: ファイル単位（該当ファイルだけ `return`）+ 結果送信中（`Ok` の中）
/// - 逐次パス: ファイル単位のみ（ループごと `break`）
///
/// 結果送信中のガードは並列側にしかない。`.doc`/`.ppt` は現状 `Err` を返すスタブで
/// `batch` が常に空のため実害はないが、将来 COM 実装が入る場合は非対称として扱うこと。
fn process_files(
    files: Vec<PathBuf>,
    criteria: &SearchCriteria,
    patterns: &CompiledPatterns,
    pool: &rayon::ThreadPool,
    sender: &mpsc::Sender<SearchMsg>,
    cancel: &Arc<AtomicBool>,
) {
    // 総数そのものの通知（Progress(0, total)）は呼び出し側が行う。
    // スレッドプール構築失敗時にも総数が届く順序を保つため（分割前からの挙動）。
    let total = files.len();

    // .doc / .ppt（COM 逐次処理）と それ以外（rayon 並列）に分ける
    let (seq_files, other_files): (Vec<PathBuf>, Vec<PathBuf>) = files.into_iter().partition(|f| {
        matches!(
            f.extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase()
                .as_str(),
            "doc" | "ppt"
        )
    });

    // 完了カウンタ（スレッド間共有）
    let done_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    // --- 非 .doc ファイル: rayon で並列処理（リアルタイムストリーミング）---
    pool.install(|| {
        other_files.par_iter().for_each(|file_path| {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = sender.send(SearchMsg::CurrentFile(
                file_path.to_string_lossy().into_owned(),
            ));
            match search_file_with_timeout(
                file_path,
                criteria,
                &patterns.pattern,
                &patterns.exclude_regexes,
                patterns.file_not_contains.as_ref(),
                &patterns.terms,
            ) {
                Ok((batch, warnings)) => {
                    for r in batch {
                        // 逐次パス側にはこのガードが無い（意図的な非対称）
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        let _ = sender.send(SearchMsg::Result(r));
                    }
                    send_file_warnings(sender, criteria, file_path, warnings);
                }
                Err(reason) => send_file_error(sender, criteria, file_path, reason),
            }
            let done = done_count.fetch_add(1, Ordering::Relaxed) + 1;
            let _ = sender.send(SearchMsg::Progress(done, total));
        });
    });

    // --- .doc / .ppt ファイル: 逐次処理（COM はスレッドセーフ不可）---
    for file_path in &seq_files {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let _ = sender.send(SearchMsg::CurrentFile(
            file_path.to_string_lossy().into_owned(),
        ));

        match search_file_with_timeout(
            file_path,
            criteria,
            &patterns.pattern,
            &patterns.exclude_regexes,
            patterns.file_not_contains.as_ref(),
            &patterns.terms,
        ) {
            Ok((batch, warnings)) => {
                for r in batch {
                    let _ = sender.send(SearchMsg::Result(r));
                }
                send_file_warnings(sender, criteria, file_path, warnings);
            }
            Err(reason) => send_file_error(sender, criteria, file_path, reason),
        }

        let done = done_count.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = sender.send(SearchMsg::Progress(done, total));
    }
}

/// `run_with_bounded_timeout()` の実行結果。
#[derive(Debug)]
enum BoundedRun<T> {
    /// 制限時間内に完了（完了を待つ経路も含む）。
    Completed(T),
    /// 制限時間内に完了しなかった（スレッドは放棄され、バックグラウンドで動き続ける）。
    TimedOut,
    /// `work` が結果を返さずに終わった（パニック等）。
    Disconnected,
    /// 放棄されたスレッドが上限に達しているので、`work` を実行しなかった。
    CapReached,
}

/// `work` を使い捨てのスレッドで実行し、完了を待つ。パニックは `BoundedRun::Disconnected` になる。
///
/// パニックをそのまま伝えると、rayon が呼び出し元へ再送出して検索スレッドごと終わり、残りの
/// ファイルが検索されない。`catch_unwind` で受け止めて同じワーカーを使い続けると、パーサーの
/// スレッドローカルが次のファイルに残る（pdf_oxide の `load_object` は再帰の深さと解決中の参照を
/// パニック時に戻さない）。確保の失敗はパニックではなくプロセスの異常終了で、ここでは防げない
/// （`docs/KNOWN_LIMITATIONS.md`）。スレッドを作れないときも、そのファイルのスキップに留める。
fn run_on_scoped_thread<F, T>(work: F) -> BoundedRun<T>
where
    F: FnOnce() -> T + Send,
    T: Send,
{
    std::thread::scope(|s| {
        let spawned = std::thread::Builder::new().spawn_scoped(s, work);
        match spawned.map(|thread| thread.join()) {
            Ok(Ok(t)) => BoundedRun::Completed(t),
            _ => BoundedRun::Disconnected,
        }
    })
}

/// `work` を使い捨てのスレッドで実行し、`timeout` を過ぎたらスレッドを放棄する。
/// 放棄したスレッドが `cap` 本残っている間は実行しない。
///
/// タイムアウト時にスレッドを放棄する設計（`search_file_with_timeout` 参照）は、
/// 応答しないファイルI/Oや外部クレートの異常系が連続すると OS スレッドが際限なく
/// 増え続けるおそれがある。`counter` は「タイムアウトで放棄され、まだ終わっていないスレッドの数」を
/// プロセス全体で共有するカウンタで、`cap` に達している間は `work` を実行せずに
/// `BoundedRun::CapReached` を返す（完了を待つと、応答しないファイルで検索が止まる）。
/// 制限時間内のスレッドは数えない。数えると、キャンセルした検索の処理が残っているだけで、
/// 次の検索のファイルがスキップされる。スレッドを作れないときは `BoundedRun::Disconnected` を返す。
/// 上限に達する前に始めた処理が後からタイムアウトすると、その本数だけ `cap` を超える。
/// 1 回の検索で超えるのは並列数までなので、無制限な増加を防ぐ安全網としては足りる。
fn run_with_bounded_timeout<F, T>(
    work: F,
    timeout: std::time::Duration,
    counter: &'static std::sync::atomic::AtomicUsize,
    cap: usize,
) -> BoundedRun<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    if counter.load(Ordering::Relaxed) >= cap {
        return BoundedRun::CapReached;
    }

    // 「スレッドの終了」と「放棄」のうち、先に起きた側が true にする。後から来た側は、
    // 放棄したスレッドがもう残っていないと分かるので、カウンタを 1 減らす
    let settled = Arc::new(AtomicBool::new(false));
    let settled_by_thread = settled.clone();
    let (tx, rx) = mpsc::channel::<T>();
    let spawned = std::thread::Builder::new().spawn(move || {
        // パニックによる巻き戻り時も含めて、終わったことを必ず記録する
        let _guard = std::mem::DropGuard::new(settled_by_thread, |settled| {
            if settled.swap(true, Ordering::AcqRel) {
                counter.fetch_sub(1, Ordering::Relaxed);
            }
        });

        let result = work();
        let _ = tx.send(result);
    });
    if spawned.is_err() {
        return BoundedRun::Disconnected;
    }

    match rx.recv_timeout(timeout) {
        Ok(t) => BoundedRun::Completed(t),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            // 先に足す。後にすると、直後に終わったスレッドの引き算が先になり、0 を下回る
            counter.fetch_add(1, Ordering::Relaxed);
            if settled.swap(true, Ordering::AcqRel) {
                counter.fetch_sub(1, Ordering::Relaxed);
            }
            BoundedRun::TimedOut
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => BoundedRun::Disconnected,
    }
}

/// タイムアウトで放棄された検索スレッドの同時生存数の上限。
/// 応答しないファイルI/Oや外部クレートの異常系が連続しても OS スレッドが際限なく
/// 増え続けないためのセーフティネット（詳細: `run_with_bounded_timeout` のドキュメント）。
/// 初期値は仮の値。実運用の様子を見て調整する。
const MAX_LEAKED_TIMEOUT_THREADS: usize = 64;

/// 放棄されたスレッドが上限に達して検索しなかったファイルの、スキップ理由。
const CAP_REACHED_REASON: &str =
    "タイムアウトした処理が多数残っているため、検索せずにスキップしました";

/// プロセス全体で共有する「タイムアウトで放棄され、まだ終わっていないスレッドの数」。
static LEAKED_TIMEOUT_THREAD_COUNT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// search_file をタイムアウト付きで呼び出す。
/// criteria.search_timeout_secs == 0 の場合はタイムアウトなしで完了を待つ（パニックはそのファイルの
/// スキップに留める）。
/// タイムアウト時はスレッドを放棄して Err を返す（スレッドは自然終了を待つ）。
/// 放棄されたスレッドが `MAX_LEAKED_TIMEOUT_THREADS` に達している間は、検索せずにスキップする。
fn search_file_with_timeout(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &OwnedPatternSet,
    exclude_regexes: &[regex::Regex],
    file_not_contains: Option<&OwnedPatternSet>,
    terms: &[TermPattern],
) -> Result<(Vec<MatchResult>, Vec<String>), FileSearchError> {
    let timeout_secs = criteria.search_timeout_secs;
    let outcome = if timeout_secs == 0 {
        run_on_scoped_thread(|| {
            search_file(
                file_path,
                criteria,
                pattern,
                exclude_regexes,
                file_not_contains,
                terms,
            )
        })
    } else {
        let path_owned = file_path.to_path_buf();
        let crit_cloned = criteria.clone();
        let pat_cloned = pattern.clone();
        let excl_cloned: Vec<regex::Regex> = exclude_regexes.to_vec();
        let fnc_cloned: Option<OwnedPatternSet> = file_not_contains.cloned();
        let terms_cloned: Vec<TermPattern> = terms.to_vec();

        run_with_bounded_timeout(
            move || {
                search_file(
                    &path_owned,
                    &crit_cloned,
                    &pat_cloned,
                    &excl_cloned,
                    fnc_cloned.as_ref(),
                    &terms_cloned,
                )
            },
            std::time::Duration::from_secs(timeout_secs),
            &LEAKED_TIMEOUT_THREAD_COUNT,
            MAX_LEAKED_TIMEOUT_THREADS,
        )
    };

    bounded_run_result(outcome, timeout_secs)
}

/// `BoundedRun` を `search_file_with_timeout` の戻り値にする。
fn bounded_run_result<T>(
    outcome: BoundedRun<Result<T, FileSearchError>>,
    timeout_secs: u64,
) -> Result<T, FileSearchError> {
    match outcome {
        BoundedRun::Completed(result) => result,
        BoundedRun::TimedOut => Err(FileSearchError::Skipped(format!(
            "タイムアウト ({}秒超過)",
            timeout_secs
        ))),
        BoundedRun::Disconnected => Err(FileSearchError::Skipped(
            "このファイルの処理中に異常終了しました".to_string(),
        )),
        BoundedRun::CapReached => Err(FileSearchError::Skipped(CAP_REACHED_REASON.to_string())),
    }
}

/// 語ごとの後判定用パターンから、`full_value` にヒットした語を `terms` の入力順に
/// `Vec<String>` で列挙する（表示用の `"; "` 連結は `MatchResult::matched_terms_label`）。
/// どの語にもヒットしない場合は空 Vec を返す（偽の値を入れない）。
///
/// `is_pdf` で語ごとの `general`/`pdf` のどちらを使うか選ぶ。PDF fuzzy モードでは
/// `full_value` が空白入り（`利用者 情報ＩＤ` 等）になっており、`general` では
/// 一致しないため、ファイル種別に応じた選択が必須（DP-PDF-5 と同じ理由）。
/// `ignore_width` のときは `matcher::normalize_for_match` でパーサー側
/// （`highlight_match_from`）と同じ正規化を **1 行につき 1 回** 行い、全語をその
/// 正規化済みテキストに対して照合する（`exclude_regexes` 適用と同じ流儀。
/// Important 1, 2026-09-20。詳細: `ARCHITECTURE.md` DP-SEARCH-1）。
///
/// 語が1つのときは後判定をせず、その語をそのまま返す。`dispatch()` が返す
/// `full_value` は定義上すでに主検索パターン（＝その語）にヒットしているため、
/// 後判定は不要（行ごとの正規化コピーを省く最適化）。
fn compute_matched_terms(
    full_value: &str,
    terms: &[TermPattern],
    is_pdf: bool,
    ignore_width: bool,
) -> Vec<String> {
    if let [single] = terms {
        return vec![single.text.clone()];
    }
    let target = crate::matcher::normalize_for_match(full_value, ignore_width);
    terms
        .iter()
        .filter(|t| {
            let re = if is_pdf {
                &t.patterns.pdf
            } else {
                &t.patterns.general
            };
            re.is_match(&target)
        })
        .map(|t| t.text.clone())
        .collect()
}

/// テスト専用: この名前のファイルを `search_file` に渡すとパニックする。パニックを
/// スキップに留める経路（`search_file_with_timeout`）を、外部クレートのバグに頼らず
/// end-to-end で試すための注入口。`cfg(test)` なのでリリースビルドには入らない。
#[cfg(test)]
const PANIC_INJECTION_FILE_NAME: &str = "__office_grep_inject_panic__.txt";

/// 印を持たない文字列欄の生の `\x01`/`\x02` を U+FFFD に置き換える（結果の出口。DP-PARSER-7）。
///
/// `highlighted` は `matcher::highlight_match*` の入口で処理済みなので触らない。`matched_terms` は
/// ユーザーが入力した語、`file_path`/`file_name` はファイルシステム由来（Windows のファイル名に
/// 制御文字は使えない）なので対象外。
fn escape_marker_chars_in_result(r: &mut MatchResult) {
    for field in [&mut r.sheet_or_section, &mut r.location, &mut r.full_value] {
        if let std::borrow::Cow::Owned(escaped) = crate::matcher::escape_marker_chars(field) {
            *field = escaped;
        }
    }
}

/// 1ファイルを拡張子で振り分けて検索する。
/// 成功時は Ok((results, warnings))、スキップ/エラー時は Err(FileSearchError) を返す。
/// warnings はヒットの有無にかかわらずスキップ一覧に載せる警告（PDF の読めなかったページなど）。
fn search_file(
    file_path: &Path,
    criteria: &SearchCriteria,
    pattern: &OwnedPatternSet,
    exclude_regexes: &[regex::Regex],
    file_not_contains: Option<&OwnedPatternSet>,
    terms: &[TermPattern],
) -> Result<(Vec<MatchResult>, Vec<String>), FileSearchError> {
    #[cfg(test)]
    if file_path
        .file_name()
        .is_some_and(|name| name == PANIC_INJECTION_FILE_NAME)
    {
        panic!("テスト用の意図的な panic");
    }

    let ext = crate::parser_registry::ext_key(file_path);

    let (mut results, warnings) = crate::parser_registry::dispatch_with_warnings(
        &ext,
        file_path,
        criteria,
        &pattern.as_ref(),
    )?;

    // 除外パターンがある場合、full_value がマッチする結果を除去する
    // 正規化は `compute_matched_terms` と同じ `matcher::normalize_for_match`
    // （パーサー側の照合と同じ正規化、1 行につき 1 回）を使う。以前はここで
    // `normalize_pattern`（文字列全体の NFKC）を使っており、結合文字を含む行を
    // 除外できない不整合があった（Important 1, 2026-09-20。詳細: `ARCHITECTURE.md` DP-SEARCH-1）。
    if !exclude_regexes.is_empty() {
        results.retain(|r| {
            let target =
                crate::matcher::normalize_for_match(&r.full_value, criteria.ignore_width());
            !exclude_regexes.iter().any(|ex| ex.is_match(&target))
        });
    }

    // ファイルレベル除外（第2パス）:
    // 主検索が非空かつ file_not_contains が指定されているときのみ実行する。
    // N パターンを結合済みの 1 本の正規表現でファイル全体を再スキャンし、
    // ヒットすればこのファイルの結果を空にする（dispatch() の再実行は1回のみ）。
    // `file_not_contains` は `OwnedPatternSet`（general/pdf を対で保持）なので、
    // 「pdf 版だけ欠ける」不整合はここで扱う必要がない（DP-PDF-5）。
    if !results.is_empty()
        && let Some(excl_patterns) = file_not_contains
    {
        let check =
            crate::parser_registry::dispatch(&ext, file_path, criteria, &excl_patterns.as_ref())?;
        if !check.is_empty() {
            // ファイルごと除外したので、そのファイルの警告も出さない
            return Ok((vec![], vec![]));
        }
    }

    // file_name を検索ルートフォルダからの相対パスに置換
    // （例: "subdir1\subdir2\報告書.xlsx" のように階層を表示する）
    let relative = relative_display_path(file_path, &criteria.folder_path);
    // A2（複数キーワード一括検索）: 語ごとの後判定で「ヒットした語」列を埋める。
    // ファイル種別で general/pdf を選ぶのは DP-PDF-5 と同じ理由（PDF fuzzy モードでは
    // full_value が空白入りになっているため）。
    let is_pdf = crate::parser_registry::format_of(&ext) == Some(FileFormat::Pdf);
    for r in &mut results {
        r.file_name = relative.clone();
        r.matched_terms =
            compute_matched_terms(&r.full_value, terms, is_pdf, criteria.ignore_width());
        escape_marker_chars_in_result(r);
    }

    Ok((results, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;

    #[test]
    fn relative_display_path_keeps_windows_separator() {
        let root = Path::new("C:\\data\\root");
        let p = Path::new("C:\\data\\root\\sub\\deep\\報告書.xlsx");
        assert_eq!(relative_display_path(p, root), "sub\\deep\\報告書.xlsx");
    }

    #[test]
    fn main_search_patterns_are_the_ones_the_parsers_use() {
        // 詳細ペインの全文の印に使う。パーサーに渡す主検索パターンと同じものを返す
        let criteria = SearchCriteria {
            search_pattern: "東京;大阪".into(),
            pdf_fuzzy_whitespace: true,
            ..Default::default()
        };
        let (general, pdf) = main_search_patterns(&criteria).unwrap();
        assert!(general.is_match("大阪"));
        assert!(general.is_match("東京"));
        assert!(!general.is_match("東 京"));
        // PDF 版は文字間の空白・改行を無視する
        assert!(pdf.is_match("東 京"));

        let single = SearchCriteria {
            search_pattern: "abc".into(),
            ..Default::default()
        };
        let (general, pdf) = main_search_patterns(&single).unwrap();
        assert!(general.is_match("xabcx"));
        // fuzzy が OFF なら PDF 版も同じ
        assert!(!pdf.is_match("a b c"));

        // `;` だけだと語が 0 個になる（`split_search_terms`）
        let empty = SearchCriteria {
            search_pattern: ";".into(),
            ..Default::default()
        };
        assert!(main_search_patterns(&empty).is_err());
    }

    #[test]
    fn reasons_sent_to_the_lists_are_bounded() {
        let (tx, rx) = mpsc::channel();
        let criteria = SearchCriteria::default();
        let path = Path::new("a.xlsx");
        let long = || format!("先頭{}末尾", "あ".repeat(10_000));
        send_file_warnings(&tx, &criteria, path, vec![long()]);
        send_file_error(&tx, &criteria, path, FileSearchError::Skipped(long()));
        send_file_error(&tx, &criteria, path, FileSearchError::Binary(long()));
        drop(tx);
        let got: Vec<String> = rx
            .iter()
            .map(|m| match m {
                SearchMsg::Skipped(_, r) | SearchMsg::NotTarget(_, r) => r,
                _ => panic!("理由以外が届いた"),
            })
            .collect();
        assert_eq!(got.len(), 3);
        for r in got {
            assert_eq!(r.chars().count(), 3_000);
            assert!(r.starts_with("先頭") && r.ends_with("末尾"));
        }
    }

    #[test]
    fn file_warnings_are_sent_to_the_skipped_list_with_the_relative_path() {
        // 結果を返したファイルの警告（PDF の読めなかったページなど）もスキップ一覧に載せる
        let (tx, rx) = mpsc::channel();
        let criteria = SearchCriteria {
            folder_path: PathBuf::from("C:\\data\\root"),
            ..Default::default()
        };
        send_file_warnings(
            &tx,
            &criteria,
            Path::new("C:\\data\\root\\sub\\手順書.pdf"),
            vec!["警告1".to_string(), "警告2".to_string()],
        );
        drop(tx);
        let got: Vec<(String, String)> = rx
            .iter()
            .map(|m| match m {
                SearchMsg::Skipped(p, r) => (p, r),
                _ => panic!("Skipped 以外が届いた"),
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("sub\\手順書.pdf".to_string(), "警告1".to_string()),
                ("sub\\手順書.pdf".to_string(), "警告2".to_string()),
            ]
        );
    }

    /// 検索フォルダに指定したファイル自体が読めないときも、空欄にせず絶対パスを載せる。
    #[test]
    fn notices_about_a_file_given_as_the_search_folder_show_its_path() {
        let (tx, rx) = mpsc::channel();
        let file = "C:\\data\\a.xlsx";
        let criteria = SearchCriteria {
            folder_path: PathBuf::from(file),
            ..Default::default()
        };
        let path = Path::new(file);
        send_file_warnings(&tx, &criteria, path, vec!["警告".to_string()]);
        send_file_error(&tx, &criteria, path, FileSearchError::Skipped("x".into()));
        send_file_error(&tx, &criteria, path, FileSearchError::Binary("x".into()));
        drop(tx);
        let got: Vec<String> = rx
            .iter()
            .map(|m| match m {
                SearchMsg::Skipped(p, _) | SearchMsg::NotTarget(p, _) => p,
                _ => panic!("一覧以外の通知が届いた"),
            })
            .collect();
        assert_eq!(got, [file; 3]);
    }

    #[test]
    fn relative_display_path_outside_root_falls_back_to_full_path() {
        let root = Path::new("C:\\data\\root");
        let p = Path::new("C:\\other\\a.txt");
        assert_eq!(relative_display_path(p, root), "C:\\other\\a.txt");
        // ルート自体は空（notice_path が絶対パス表示に切り替える前提）
        assert_eq!(relative_display_path(root, root), "");
    }

    #[test]
    fn auto_thread_count_single_cpu() {
        assert_eq!(auto_thread_count(1), 1, "CPU 1個でも最低1スレッド");
    }

    #[test]
    fn auto_thread_count_dual_cpu() {
        assert_eq!(auto_thread_count(2), 1, "CPU 2個 → 1スレッド");
    }

    #[test]
    fn auto_thread_count_quad_cpu() {
        assert_eq!(auto_thread_count(4), 2, "CPU 4個 → 2スレッド");
    }

    #[test]
    fn auto_thread_count_eight_cpu() {
        assert_eq!(auto_thread_count(8), 4, "CPU 8個 → 4スレッド");
    }

    /// スレッド数 0（自動）の pool は、論理コア数の半分（最小 1）で作る。
    #[test]
    fn auto_thread_pool_uses_half_of_cores() {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        // 1 コアでは「半分」と「全コア」が同じ値になり、区別できない
        if cores < 2 {
            return;
        }
        let criteria = SearchCriteria {
            max_search_threads: 0,
            ..Default::default()
        };
        let (tx, _rx) = mpsc::channel();
        let pool = build_thread_pool(&criteria, &tx).unwrap();
        assert_eq!(pool.current_num_threads(), (cores / 2).max(1));
    }

    /// Test A: file_not_contains が空の場合、第2パスは走らず既存動作と同じこと。
    /// `file_not_contains: Option<OwnedPatternSet>` に None を渡す経路が存在することを確認する。
    #[test]
    fn file_not_contains_empty_skips_second_pass() {
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "hello world\n").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: "hello".to_string(),
            target_text: true,
            ..Default::default()
        };
        let pattern = crate::matcher::build_pattern(
            &criteria.search_pattern,
            criteria.use_regex,
            criteria.case_sensitive,
            criteria.ignore_width(),
        )
        .unwrap();

        // file_not_contains に None を渡す — 第2パスは走らない
        // pdf は対象が .txt なので使われないが、OwnedPatternSet は対必須なので pattern を複製して渡す
        let pattern_set = OwnedPatternSet {
            general: pattern.clone(),
            pdf: pattern,
        };
        let result = search_file(&path, &criteria, &pattern_set, &[], None, &[]);
        assert!(result.is_ok(), "search_file が失敗した: {:?}", result);
        let (results, _) = result.unwrap();
        assert_eq!(results.len(), 1, "hello が1件ヒットするはず: {:?}", results);
    }

    /// テスト用に語ごとの `TermPattern` 一式を組み立てるヘルパー。
    /// `compile_patterns` と同じ流儀（general は `build_pattern`、pdf は
    /// `pdf_fuzzy_whitespace` が有効なら `build_fuzzy_pdf_pattern`、無効なら
    /// `general` のクローン）で構築する。
    fn make_term_patterns(terms: &[&str], criteria: &SearchCriteria) -> Vec<TermPattern> {
        terms
            .iter()
            .map(|t| {
                let general = crate::matcher::build_pattern(
                    t,
                    criteria.use_regex,
                    criteria.case_sensitive,
                    criteria.ignore_width(),
                )
                .unwrap();
                let pdf = if criteria.pdf_fuzzy_whitespace {
                    crate::matcher::build_fuzzy_pdf_pattern(
                        t,
                        criteria.use_regex,
                        criteria.case_sensitive,
                        criteria.ignore_width(),
                    )
                    .unwrap()
                } else {
                    general.clone()
                };
                TermPattern {
                    text: (*t).to_string(),
                    patterns: OwnedPatternSet { general, pdf },
                }
            })
            .collect()
    }

    /// A2（複数キーワード一括検索）: `apple;banana` で3行がヒットし、
    /// 各行の `matched_terms` にヒットした語が入ること（複数語は `"; "` 区切り）。
    /// 語が1つのときは従来と同じ件数で、全行 `matched_terms` がその語になること。
    #[test]
    fn matched_terms_multi_term_search_lists_hit_terms_per_line() {
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "apple\nbanana\napple banana\ncherry\n").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: "apple;banana".to_string(),
            target_text: true,
            ..Default::default()
        };
        let terms = ["apple", "banana"];
        let term_patterns = make_term_patterns(&terms, &criteria);
        let main = crate::matcher::build_combined_pattern(
            &terms,
            criteria.use_regex,
            criteria.case_sensitive,
            criteria.ignore_width(),
        )
        .unwrap();
        let pattern_set = OwnedPatternSet {
            general: main.clone(),
            pdf: main,
        };

        let results = search_file(&path, &criteria, &pattern_set, &[], None, &term_patterns)
            .expect("search_file が失敗した")
            .0;
        assert_eq!(
            results.len(),
            3,
            "apple/banana/apple banana の3行がヒットするはず: {:?}",
            results
        );

        let by_full_value = |v: &str| {
            results
                .iter()
                .find(|r| r.full_value == v)
                .unwrap_or_else(|| panic!("{v:?} を含む行が見つからない: {results:?}"))
        };
        assert_eq!(by_full_value("apple").matched_terms, vec!["apple"]);
        assert_eq!(by_full_value("banana").matched_terms, vec!["banana"]);
        assert_eq!(
            by_full_value("apple banana").matched_terms,
            vec!["apple", "banana"]
        );
    }

    /// 語が1つのときは matched_terms が全行その語（従来件数のまま列が増えるだけ）。
    #[test]
    fn matched_terms_single_term_fills_every_row_with_that_term() {
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "hello world\nhello there\n").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: "hello".to_string(),
            target_text: true,
            ..Default::default()
        };
        let terms = ["hello"];
        let term_patterns = make_term_patterns(&terms, &criteria);
        let main = crate::matcher::build_pattern(
            "hello",
            criteria.use_regex,
            criteria.case_sensitive,
            criteria.ignore_width(),
        )
        .unwrap();
        let pattern_set = OwnedPatternSet {
            general: main.clone(),
            pdf: main,
        };

        let results = search_file(&path, &criteria, &pattern_set, &[], None, &term_patterns)
            .expect("search_file が失敗した")
            .0;
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|r| r.matched_terms == ["hello"]));
    }

    /// `ignore_width` 経路: 語が全角（`ＡＢＣ`）、テキストが半角（`ABC`）でも
    /// マッチし、表示（`matched_terms`）は生の語（全角）のまま。
    #[test]
    fn matched_terms_ignore_width_displays_raw_term_not_normalized() {
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "ABC\n").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: "ＡＢＣ".to_string(),
            target_text: true,
            distinguish_width: false,
            ..Default::default()
        };
        let terms = ["ＡＢＣ"];
        let term_patterns = make_term_patterns(&terms, &criteria);
        let main = crate::matcher::build_pattern(
            "ＡＢＣ",
            criteria.use_regex,
            criteria.case_sensitive,
            criteria.ignore_width(),
        )
        .unwrap();
        let pattern_set = OwnedPatternSet {
            general: main.clone(),
            pdf: main,
        };

        let results = search_file(&path, &criteria, &pattern_set, &[], None, &term_patterns)
            .expect("search_file が失敗した")
            .0;
        assert_eq!(
            results.len(),
            1,
            "全角パターンが半角テキストにマッチするはず"
        );
        assert_eq!(
            results[0].matched_terms,
            vec!["ＡＢＣ"],
            "表示は生の語（全角）のまま"
        );
    }

    /// `compute_matched_terms` の後判定は `full_value`（生テキスト）に対して行う。
    /// `full_value` 側が全角（PDF実務でよくあるケース）で語が半角でも、
    /// `ignore_width` のときはテキスト側を NFKC 正規化してから照合する必要がある。
    /// この正規化を外すと `full_value` が全角のままのため `is_match` が失敗し、
    /// `matched_terms` が空文字のまま残ってしまう（壊して確認済み）。
    #[test]
    fn matched_terms_ignore_width_matches_fullwidth_full_value_against_halfwidth_term() {
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "ＡＢＣ\n").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: "ABC".to_string(),
            target_text: true,
            distinguish_width: false,
            ..Default::default()
        };
        let terms = ["ABC"];
        let term_patterns = make_term_patterns(&terms, &criteria);
        let main = crate::matcher::build_pattern(
            "ABC",
            criteria.use_regex,
            criteria.case_sensitive,
            criteria.ignore_width(),
        )
        .unwrap();
        let pattern_set = OwnedPatternSet {
            general: main.clone(),
            pdf: main,
        };

        let results = search_file(&path, &criteria, &pattern_set, &[], None, &term_patterns)
            .expect("search_file が失敗した")
            .0;
        assert_eq!(
            results.len(),
            1,
            "半角パターンが全角テキストにマッチするはず"
        );
        assert_eq!(
            results[0].matched_terms,
            vec!["ABC"],
            "全角の full_value に対しても正規化して照合し、語がヒットしたことになるはず"
        );
    }

    /// Important 1（レビュー指摘・2026-09-20）: 後判定の正規化がパーサーと不一致だった
    /// バグの回帰テスト。後判定（`compute_matched_terms`）はパーサー側の照合
    /// （`highlight_match_from`）と同じ正規化で行を照合する。
    /// 本文は分解形（"cafe" + 結合アクセント U+0301）、検索語は合成済みの "café"。
    /// 正規化すると両方 "café" になるので主検索はヒットし、後判定が正規化を省くと
    /// `matched_terms` が空になる（2026-10-20 に本文側の正規化が結合文字を合成するよう
    /// 変わったため、検索語を "cafe" から "café" に変更。DP-SEARCH-1）。
    #[test]
    fn matched_terms_combining_character_matches_same_normalization_as_parser() {
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        // "cafe" + 結合アクセント（U+0301） + " latte"
        std::fs::write(&path, "cafe\u{0301} latte\ntea\n").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: "caf\u{e9};zzz".to_string(),
            target_text: true,
            distinguish_width: false,
            ..Default::default()
        };
        let terms = ["caf\u{e9}", "zzz"];
        let term_patterns = make_term_patterns(&terms, &criteria);
        let main = crate::matcher::build_combined_pattern(
            &terms,
            criteria.use_regex,
            criteria.case_sensitive,
            criteria.ignore_width(),
        )
        .unwrap();
        let pattern_set = OwnedPatternSet {
            general: main.clone(),
            pdf: main,
        };

        let results = search_file(&path, &criteria, &pattern_set, &[], None, &term_patterns)
            .expect("search_file が失敗した")
            .0;
        assert_eq!(
            results.len(),
            1,
            "結合文字を含む行が主検索でヒットするはず: {:?}",
            results
        );
        assert_eq!(
            results[0].matched_terms,
            vec!["caf\u{e9}"],
            "matched_terms がパーサーと同じ正規化で判定されず空になっている可能性がある"
        );
    }

    /// 同じ不一致は `exclude_regexes` 適用（`search_file` 内の `results.retain`）にも
    /// あり、結合文字を含む行を除外パターンで除外できなかった。
    #[test]
    fn exclude_pattern_combining_character_excludes_line_matching_parser_normalization() {
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "cafe\u{0301} latte\njuice\n").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: "latte;juice".to_string(),
            target_text: true,
            distinguish_width: false,
            ..Default::default()
        };
        let terms = ["latte", "juice"];
        let term_patterns = make_term_patterns(&terms, &criteria);
        let main = crate::matcher::build_combined_pattern(
            &terms,
            criteria.use_regex,
            criteria.case_sensitive,
            criteria.ignore_width(),
        )
        .unwrap();
        let pattern_set = OwnedPatternSet {
            general: main.clone(),
            pdf: main,
        };
        // 本文は分解形の "cafe\u{0301}"。合成済みの "café" で除外できること（上のテストと同じ理由）
        let exclude = crate::matcher::build_pattern(
            "caf\u{e9}",
            criteria.use_regex,
            criteria.case_sensitive,
            criteria.ignore_width(),
        )
        .unwrap();

        let results = search_file(
            &path,
            &criteria,
            &pattern_set,
            &[exclude],
            None,
            &term_patterns,
        )
        .expect("search_file が失敗した")
        .0;
        assert_eq!(
            results.len(),
            1,
            "結合文字を含む行が除外パターンで除外されるはず: {:?}",
            results
        );
        assert_eq!(results[0].full_value, "juice");
    }

    // ─── `\;` エスケープ（コントローラ追加仕様 2026-09-19） ───
    // `split_search_terms` は `compile_patterns` 経由でしか呼ばれないため、
    // `start_search`（公開 API）を通した end-to-end テストで確認する。

    /// 検索パターン `r"x\;y"` は `\;` を含むため区切りにならず、非正規表現モードでは
    /// `\;` がアンエスケープされて1語 `"x;y"` になる。`;` そのものをリテラル検索できる。
    #[test]
    fn search_pattern_escaped_semicolon_matches_literal_semicolon_non_regex() {
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "x;y\nx\n").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: r"x\;y".to_string(),
            target_text: true,
            search_timeout_secs: 5,
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        start_search(criteria, tx, cancel);
        let mut results = Vec::new();
        loop {
            match rx.recv().unwrap() {
                SearchMsg::Result(r) => results.push(r),
                SearchMsg::Done => break,
                _ => {}
            }
        }
        assert_eq!(
            results.len(),
            1,
            "x;y の行だけがヒットするはず（x 単体はヒットしない）: {:?}",
            results
        );
        assert_eq!(results[0].full_value, "x;y");
        assert_eq!(results[0].matched_terms, vec!["x;y"]);
    }

    /// フォルダ除外の無効なグロブは、黙って捨てずに Error で通知し、有効なパターンでは除外を続ける。
    /// `enumerate_target_files` を直接呼ぶ（ミューテーション検査は lib テストだけで判定するので、
    /// 同じ内容の結合テスト `exclude_folder_invalid_pattern_sends_error_and_keeps_valid_patterns`
    /// だけでは、この分岐の変異が missed になる）。
    #[test]
    fn exclude_folder_invalid_pattern_is_reported_and_valid_pattern_still_excludes() {
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("backup")).unwrap();
        std::fs::create_dir(dir.path().join("keep")).unwrap();
        std::fs::write(dir.path().join("backup").join("a.txt"), "x").unwrap();
        std::fs::write(dir.path().join("keep").join("b.txt"), "x").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: "x".to_string(),
            target_text: true,
            include_subfolders: true,
            exclude_folder_pattern: "[unclosed;backup".to_string(),
            search_timeout_secs: 5,
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let files = enumerate_target_files(&criteria, &tx).expect("列挙は続く");
        drop(tx);
        let errors: Vec<String> = rx
            .iter()
            .filter_map(|m| match m {
                SearchMsg::Error(e) => Some(e),
                _ => None,
            })
            .collect();
        assert_eq!(
            errors,
            vec!["フォルダ除外に無効なパターンがあります: [unclosed".to_string()]
        );
        assert_eq!(
            files,
            vec![dir.path().join("keep").join("b.txt")],
            "有効なパターン（backup）は効き、keep だけが残る"
        );
    }

    // ─── enumerate_target_files の境界値（ミューテーション検査は lib テストだけで判定するので、
    // tests/integration/ にある同種の検証とは別に、ここで直接呼んで固定する） ───

    /// `enumerate_target_files` が送った通知を種別ごとにまとめたもの。
    #[derive(Default)]
    struct EnumMsgs {
        errors: Vec<String>,
        skipped: Vec<(String, String)>,
        not_target: Vec<(String, String)>,
    }

    fn run_enumerate(criteria: &SearchCriteria) -> (Option<Vec<PathBuf>>, EnumMsgs) {
        let (tx, rx) = mpsc::channel();
        let files = enumerate_target_files(criteria, &tx);
        drop(tx);
        (files, collect_msgs(rx))
    }

    fn collect_msgs(rx: mpsc::Receiver<SearchMsg>) -> EnumMsgs {
        let mut msgs = EnumMsgs::default();
        for m in rx.iter() {
            match m {
                SearchMsg::Error(e) => msgs.errors.push(e),
                SearchMsg::Skipped(p, r) => msgs.skipped.push((p, r)),
                SearchMsg::NotTarget(p, r) => msgs.not_target.push((p, r)),
                _ => {}
            }
        }
        msgs
    }

    /// パスの末尾のファイル名だけを（列挙順のまま）取り出す。
    fn file_names(files: &[PathBuf]) -> Vec<String> {
        files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    fn text_criteria(dir: &Path) -> SearchCriteria {
        SearchCriteria {
            folder_path: dir.to_path_buf(),
            search_pattern: "x".to_string(),
            target_text: true,
            include_subfolders: true,
            ..Default::default()
        }
    }

    const TRAILING: &str = "末尾が「.」か空白の名前（Windows が別の名前として扱う）";
    const RESERVED: &str = "Windows の予約名（デバイスとして扱われることがある）";

    #[test]
    fn rejected_name_reason_covers_trailing_dot_space_and_reserved_names() {
        for name in ["a.", "a.txt.", "a ", "a.txt ", "...", "nul."] {
            assert_eq!(rejected_name_reason(name), Some(TRAILING), "{name:?}");
        }
        for name in [
            "CON",
            "con",
            "PRN",
            "Aux",
            "NUL",
            "nul.txt",
            "NUL .txt",
            "nul.tar.gz",
            "COM1",
            "com9",
            "LPT1",
            "lpt9.log",
            "COM¹",
            "COM²",
            "COM³",
            "LPT¹",
            "LPT²",
            "LPT³",
            "CONIN$",
            "conout$.txt",
        ] {
            assert_eq!(rejected_name_reason(name), Some(RESERVED), "{name:?}");
        }
        for name in [
            "console.txt",
            "COM10.txt",
            "auxiliary",
            "COM0",
            "LPT0",
            "COM",
            "nu",
            "a.nul",
            " nul",
            "CONIN",
            ".nul",
        ] {
            assert_eq!(rejected_name_reason(name), None, "{name:?}");
        }
    }

    /// 通知をパスの順に並べる。
    #[cfg(windows)]
    fn sorted(mut v: Vec<(String, String)>) -> Vec<(String, String)> {
        v.sort();
        v
    }

    #[cfg(windows)]
    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    /// Win32 は末尾の `.` を無視するので、`link.` に入ると隣の `link` の行き先が列挙される。
    #[cfg(windows)]
    #[test]
    fn enumerate_does_not_reach_a_sibling_link_through_a_trailing_dot_folder() {
        use crate::test_links::{VerbatimTempDir, junction, verbatim};
        let root = VerbatimTempDir::new();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("inner.txt"), "x").unwrap();
        junction(&root.path().join("link"), outside.path());
        std::fs::create_dir(verbatim(&root.path().join("link."))).unwrap();

        let (files, msgs) = run_enumerate(&text_criteria(root.path()));

        assert_eq!(files.unwrap(), Vec::<PathBuf>::new());
        assert_eq!(
            sorted(msgs.not_target),
            pairs(&[
                (
                    "link",
                    "リンク（シンボリックリンク・ジャンクションは追跡しない）"
                ),
                ("link.", TRAILING),
            ])
        );
    }

    #[cfg(windows)]
    #[test]
    fn enumerate_reports_files_ending_with_dot_or_space() {
        use crate::test_links::{VerbatimTempDir, verbatim};
        let root = VerbatimTempDir::new();
        for name in ["ok.txt", "dot.txt.", "space.txt "] {
            std::fs::write(verbatim(&root.path().join(name)), "x").unwrap();
        }

        let (files, msgs) = run_enumerate(&text_criteria(root.path()));

        assert_eq!(file_names(&files.unwrap()), ["ok.txt"]);
        assert_eq!(
            sorted(msgs.not_target),
            pairs(&[("dot.txt.", TRAILING), ("space.txt ", TRAILING)])
        );
    }

    /// `x` と `x.` を重ねても、`x.` から `x` をたどり直さない（各ファイルは 1 回）。
    #[cfg(windows)]
    #[test]
    fn enumerate_lists_each_file_once_under_stacked_trailing_dot_folders() {
        use crate::test_links::{VerbatimTempDir, verbatim};
        fn fill(dir: &Path, depth: usize) {
            std::fs::write(verbatim(&dir.join("f.txt")), "x").unwrap();
            if depth == 0 {
                return;
            }
            for name in ["x", "x."] {
                // `dir` が `x.` の下でも読み替えられないよう、`\\?\` 付きのまま重ねる
                let child = dir.join(name);
                std::fs::create_dir(verbatim(&child)).unwrap();
                fill(&child, depth - 1);
            }
        }
        let root = VerbatimTempDir::new();
        fill(root.path(), 3);

        let (files, msgs) = run_enumerate(&text_criteria(root.path()));

        let files: Vec<String> = files
            .unwrap()
            .iter()
            .map(|p| relative_display_path(p, root.path()))
            .collect();
        assert_eq!(files, ["f.txt", r"x\f.txt", r"x\x\f.txt", r"x\x\x\f.txt"]);
        assert_eq!(
            sorted(msgs.not_target),
            pairs(&[("x.", TRAILING), (r"x\x.", TRAILING), (r"x\x\x.", TRAILING)])
        );
        assert!(msgs.skipped.is_empty(), "{:?}", msgs.skipped);
    }

    /// `NUL` は 0 バイトとして読めてしまうので、黙って漏らさず対象外にする。
    #[cfg(windows)]
    #[test]
    fn enumerate_reports_reserved_names_and_does_not_enter_reserved_folders() {
        use crate::test_links::{VerbatimTempDir, verbatim};
        let root = VerbatimTempDir::new();
        for name in ["NUL", "COM10.txt"] {
            std::fs::write(verbatim(&root.path().join(name)), "x").unwrap();
        }
        let aux = root.path().join("aux");
        std::fs::create_dir(verbatim(&aux)).unwrap();
        std::fs::write(verbatim(&aux.join("in.txt")), "x").unwrap();

        let (files, msgs) = run_enumerate(&text_criteria(root.path()));

        assert_eq!(file_names(&files.unwrap()), ["COM10.txt"]);
        assert_eq!(
            sorted(msgs.not_target),
            pairs(&[("NUL", RESERVED), ("aux", RESERVED)])
        );
    }

    #[cfg(windows)]
    #[test]
    fn enumerate_keeps_folder_exclusion_silent_for_trailing_dot_folders() {
        use crate::test_links::{VerbatimTempDir, verbatim};
        let root = VerbatimTempDir::new();
        std::fs::create_dir(verbatim(&root.path().join("x."))).unwrap();
        let criteria = SearchCriteria {
            exclude_folder_pattern: "x.".to_string(),
            ..text_criteria(root.path())
        };

        let (_, msgs) = run_enumerate(&criteria);

        assert!(msgs.not_target.is_empty(), "{:?}", msgs.not_target);
    }

    /// 検索フォルダ自身の名前は調べない（`\\?\` 付きで渡せば読み替えは起きない）。
    #[cfg(windows)]
    #[test]
    fn enumerate_does_not_reject_the_search_folder_by_name() {
        use crate::test_links::{VerbatimTempDir, verbatim};
        let root = VerbatimTempDir::new();
        let folder = verbatim(&root.path().join("d."));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("ok.txt"), "x").unwrap();

        let (files, msgs) = run_enumerate(&text_criteria(&folder));

        assert_eq!(file_names(&files.unwrap()), ["ok.txt"]);
        assert!(msgs.not_target.is_empty(), "{:?}", msgs.not_target);
    }

    const LINK: &str = "リンク（シンボリックリンク・ジャンクションは追跡しない）";

    fn drilldown_criteria(dir: &Path, files: &[PathBuf]) -> SearchCriteria {
        SearchCriteria {
            restrict_to_files: files.to_vec(),
            ..text_criteria(dir)
        }
    }

    /// 前回の結果のファイルがリンクに差し替わっていたら、行き先を読まない。
    #[cfg(windows)]
    #[test]
    fn drilldown_does_not_read_a_file_replaced_by_a_link() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "x").unwrap();
        let kept = root.path().join("kept.txt");
        std::fs::write(&kept, "x").unwrap();
        let replaced = root.path().join("replaced.txt");
        if !crate::test_links::symlink_file(&replaced, &secret) {
            return;
        }

        let (files, msgs) =
            run_enumerate(&drilldown_criteria(root.path(), &[kept.clone(), replaced]));

        assert_eq!(files.unwrap(), [kept]);
        assert_eq!(msgs.not_target, pairs(&[("replaced.txt", LINK)]));
    }

    #[cfg(windows)]
    #[test]
    fn drilldown_does_not_read_through_a_folder_replaced_by_a_junction() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("deep")).unwrap();
        std::fs::write(outside.path().join("deep").join("a.txt"), "x").unwrap();
        crate::test_links::junction(&root.path().join("sub"), outside.path());
        let target = root.path().join("sub").join("deep").join("a.txt");

        let (files, msgs) = run_enumerate(&drilldown_criteria(root.path(), &[target]));

        assert_eq!(files.unwrap(), Vec::<PathBuf>::new());
        assert_eq!(msgs.not_target, pairs(&[(r"sub\deep\a.txt", LINK)]));
    }

    /// 検索フォルダ自身（とその上）のリンクは許す。
    #[cfg(windows)]
    #[test]
    fn drilldown_allows_the_search_folder_itself_to_be_a_link() {
        let real = tempfile::tempdir().unwrap();
        std::fs::write(real.path().join("a.txt"), "x").unwrap();
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("root");
        crate::test_links::junction(&root, real.path());

        let (files, msgs) = run_enumerate(&drilldown_criteria(&root, &[root.join("a.txt")]));

        assert_eq!(files.unwrap(), [root.join("a.txt")]);
        assert!(msgs.not_target.is_empty(), "{:?}", msgs.not_target);
    }

    /// 検索フォルダの下にないパスは、ドライブのルートより下をすべて調べる。
    #[cfg(windows)]
    #[test]
    fn drilldown_checks_every_component_of_a_path_outside_the_search_folder() {
        let root = tempfile::tempdir().unwrap();
        let real = tempfile::tempdir().unwrap();
        std::fs::write(real.path().join("a.txt"), "x").unwrap();
        let other = tempfile::tempdir().unwrap();
        let link = other.path().join("link");
        crate::test_links::junction(&link, real.path());

        let (files, msgs) = run_enumerate(&drilldown_criteria(root.path(), &[link.join("a.txt")]));

        assert_eq!(files.unwrap(), Vec::<PathBuf>::new());
        assert_eq!(msgs.not_target.len(), 1, "{:?}", msgs.not_target);
        assert_eq!(msgs.not_target[0].1, LINK);
    }

    // ─── 走査の起点と深さ ───

    #[test]
    fn enumerate_a_file_given_as_the_search_folder() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.txt", "a.exe", "~$a.txt"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }

        let (files, msgs) = run_enumerate(&text_criteria(&dir.path().join("a.txt")));
        assert_eq!(files.unwrap(), [dir.path().join("a.txt")]);
        assert!(msgs.not_target.is_empty() && msgs.skipped.is_empty());

        let (files, msgs) = run_enumerate(&text_criteria(&dir.path().join("a.exe")));
        assert!(files.unwrap().is_empty());
        let exe = dir.path().join("a.exe").to_string_lossy().into_owned();
        assert_eq!(
            msgs.not_target,
            pairs(&[(exe.as_str(), "バイナリ形式（拡張子）")])
        );

        let (files, msgs) = run_enumerate(&text_criteria(&dir.path().join("~$a.txt")));
        assert!(files.unwrap().is_empty());
        let temp = dir.path().join("~$a.txt").to_string_lossy().into_owned();
        assert_eq!(msgs.not_target, pairs(&[(temp.as_str(), OFFICE_TEMP)]));
        assert!(msgs.skipped.is_empty());
    }

    const OFFICE_TEMP: &str = "Office の一時ファイル（~$ で始まる名前）";

    /// 種別の設定がすべてオフでも `~$` のファイルは通知し、サブフォルダでは相対パスを載せる。
    #[test]
    fn enumerate_reports_office_temp_files_even_when_every_type_is_off() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("~$a.docx"), "x").unwrap();
        std::fs::write(dir.path().join("sub").join("~$b.xlsx"), "x").unwrap();
        let criteria = SearchCriteria {
            target_text: false,
            ..text_criteria(dir.path())
        };

        let (files, mut msgs) = run_enumerate(&criteria);

        assert!(files.unwrap().is_empty());
        msgs.not_target.sort();
        let sub = Path::new("sub").join("~$b.xlsx");
        let sub = sub.to_string_lossy().into_owned();
        let mut expected = vec![
            ("~$a.docx".to_string(), OFFICE_TEMP.to_string()),
            (sub, OFFICE_TEMP.to_string()),
        ];
        expected.sort();
        assert_eq!(msgs.not_target, expected);
    }

    /// `~$` の判定は拡張子の判定より先。
    #[test]
    fn enumerate_reports_tilde_dollar_exe_as_office_temp() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("~$a.exe"), "x").unwrap();

        let (files, msgs) = run_enumerate(&text_criteria(dir.path()));

        assert!(files.unwrap().is_empty());
        assert_eq!(
            msgs.not_target,
            vec![("~$a.exe".to_string(), OFFICE_TEMP.to_string())]
        );
    }

    /// `~$` で始まるフォルダは、今までどおり中を走査する。
    #[test]
    fn enumerate_walks_folders_starting_with_tilde_dollar() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("~$d")).unwrap();
        std::fs::write(dir.path().join("~$d").join("in.txt"), "x").unwrap();

        let (files, msgs) = run_enumerate(&text_criteria(dir.path()));

        assert_eq!(files.unwrap(), [dir.path().join("~$d").join("in.txt")]);
        assert!(msgs.not_target.is_empty(), "{:?}", msgs.not_target);
    }

    /// 検索フォルダに指定したファイルが大きすぎるときも、絶対パスを載せる。
    #[test]
    fn enumerate_an_oversize_file_given_as_the_search_folder_shows_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("big.txt");
        std::fs::write(&file, vec![b'x'; 2 * 1024 * 1024]).unwrap();
        let criteria = SearchCriteria {
            max_file_size_mb: 1,
            ..text_criteria(&file)
        };

        let (files, msgs) = run_enumerate(&criteria);

        assert!(files.unwrap().is_empty());
        assert_eq!(msgs.skipped.len(), 1, "{:?}", msgs.skipped);
        assert_eq!(msgs.skipped[0].0, file.to_string_lossy());
    }

    /// 起点を調べられないときは、絶対パスのままスキップに載せる。
    fn assert_root_is_skipped(root: &Path) {
        let (files, msgs) = run_enumerate(&text_criteria(root));
        assert!(files.unwrap().is_empty());
        assert!(msgs.not_target.is_empty(), "{:?}", msgs.not_target);
        assert_eq!(msgs.skipped.len(), 1, "{:?}", msgs.skipped);
        assert_eq!(msgs.skipped[0].0, root.to_string_lossy());
        let reason = &msgs.skipped[0].1;
        assert!(reason.starts_with("フォルダを読み取れません（"), "{reason}");
        assert!(reason.contains("os error "), "{reason}");
    }

    #[test]
    fn enumerate_a_missing_search_folder_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        assert_root_is_skipped(&dir.path().join("missing"));
        assert_root_is_skipped(Path::new(""));
    }

    /// 検索フォルダがフォルダへのリンクなら中を検索し、対象外は通知しない。
    #[cfg(windows)]
    #[test]
    fn enumerate_a_junction_given_as_the_search_folder() {
        let real = tempfile::tempdir().unwrap();
        std::fs::write(real.path().join("a.txt"), "x").unwrap();
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("root");
        crate::test_links::junction(&root, real.path());

        let (files, msgs) = run_enumerate(&text_criteria(&root));
        assert_eq!(files.unwrap(), [root.join("a.txt")]);
        assert!(msgs.not_target.is_empty(), "{:?}", msgs.not_target);
        assert!(msgs.skipped.is_empty(), "{:?}", msgs.skipped);

        let dangling = parent.path().join("dangling");
        crate::test_links::junction(&dangling, &parent.path().join("missing"));
        assert_root_is_skipped(&dangling);
    }

    #[cfg(windows)]
    #[test]
    fn enumerate_a_file_link_given_as_the_search_folder_reads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        let link = dir.path().join("link.txt");
        if !crate::test_links::symlink_file(&link, &dir.path().join("a.txt")) {
            return;
        }

        let (files, msgs) = run_enumerate(&text_criteria(&link));

        assert!(files.unwrap().is_empty());
        let shown = link.to_string_lossy().into_owned();
        assert_eq!(msgs.not_target, pairs(&[(shown.as_str(), LINK)]));
    }

    /// サブフォルダを含めないときも、直下の名前とリンクは通知する。
    #[cfg(windows)]
    #[test]
    fn enumerate_without_subfolders_still_reports_direct_entries() {
        use crate::test_links::{VerbatimTempDir, junction, verbatim};
        let root = VerbatimTempDir::new();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.txt"), "x").unwrap();
        for name in ["sub", "d.", "aux", "skip"] {
            let dir = root.path().join(name);
            std::fs::create_dir(verbatim(&dir)).unwrap();
            std::fs::write(verbatim(&dir).join("in.txt"), "x").unwrap();
        }
        junction(&root.path().join("link"), outside.path());
        let criteria = SearchCriteria {
            include_subfolders: false,
            exclude_folder_pattern: "skip".to_string(),
            ..text_criteria(root.path())
        };

        let (files, msgs) = run_enumerate(&criteria);

        assert_eq!(files.unwrap(), [root.path().join("a.txt")]);
        assert_eq!(
            sorted(msgs.not_target),
            pairs(&[("aux", RESERVED), ("d.", TRAILING), ("link", LINK)])
        );
        assert!(msgs.skipped.is_empty(), "{:?}", msgs.skipped);
    }

    /// 深い階層（パスは 260 文字を超える）でも最後まで列挙し、パスには `\\?\` を付けない。
    #[cfg(windows)]
    #[test]
    fn enumerate_reaches_the_bottom_of_a_deep_tree() {
        use crate::test_links::{VerbatimTempDir, verbatim};
        let root = VerbatimTempDir::new();
        let mut deep = root.path().to_path_buf();
        for _ in 0..200 {
            deep.push("d");
        }
        std::fs::create_dir_all(verbatim(&deep)).unwrap();
        std::fs::write(verbatim(&deep.join("bottom.txt")), "x").unwrap();
        assert!(deep.as_os_str().len() > 260);

        let (files, msgs) = run_enumerate(&text_criteria(root.path()));

        assert_eq!(files.unwrap(), [deep.join("bottom.txt")]);
        assert!(msgs.skipped.is_empty(), "{:?}", msgs.skipped);
        assert!(msgs.not_target.is_empty(), "{:?}", msgs.not_target);
    }

    // ─── walk_folder が開くフォルダ ───

    /// `walk_folder` を実行して、開いたパス（順不同）と、渡されたファイルと通知を返す。
    fn run_walk(
        root: &Path,
        include_subfolders: bool,
        excluded: &[&str],
    ) -> (Vec<PathBuf>, Vec<PathBuf>, EnumMsgs) {
        let (tx, rx) = mpsc::channel();
        let excluded: Vec<glob::Pattern> = excluded
            .iter()
            .map(|p| glob::Pattern::new(p).unwrap())
            .collect();
        let mut opened = Vec::new();
        let mut files = Vec::new();
        walk_folder(
            root,
            include_subfolders,
            &excluded,
            &tx,
            |dir| {
                opened.push(dir.to_path_buf());
                std::fs::read_dir(dir)
            },
            |file| files.push(file),
        );
        drop(tx);
        opened.sort();
        files.sort();
        (opened, files, collect_msgs(rx))
    }

    /// `ok` と、外すはずの `rejected` を作り、開いたのが起点と `ok` だけであることを確かめる。
    #[cfg(windows)]
    fn assert_never_opened(rejected: &str, excluded: &[&str]) {
        use crate::test_links::{VerbatimTempDir, verbatim};
        let root = VerbatimTempDir::new();
        for name in ["ok", rejected] {
            let dir = root.path().join(name);
            std::fs::create_dir(verbatim(&dir)).unwrap();
            std::fs::create_dir(verbatim(&dir).join("inner")).unwrap();
        }

        let (opened, _, _) = run_walk(root.path(), true, excluded);

        let ok = root.path().join("ok");
        assert_eq!(
            opened,
            [root.path().to_path_buf(), ok.clone(), ok.join("inner")],
            "{rejected}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn walk_never_opens_a_trailing_dot_folder() {
        assert_never_opened("d.", &[]);
    }

    #[cfg(windows)]
    #[test]
    fn walk_never_opens_a_reserved_name_folder() {
        assert_never_opened("aux", &[]);
    }

    #[cfg(windows)]
    #[test]
    fn walk_never_opens_an_excluded_folder() {
        assert_never_opened("skip", &["skip"]);
    }

    #[cfg(windows)]
    #[test]
    fn walk_never_opens_a_junction() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("inner")).unwrap();
        std::fs::create_dir(root.path().join("ok")).unwrap();
        crate::test_links::junction(&root.path().join("link"), outside.path());

        let (opened, _, msgs) = run_walk(root.path(), true, &[]);

        assert_eq!(opened, [root.path().to_path_buf(), root.path().join("ok")]);
        assert_eq!(msgs.not_target, pairs(&[("link", LINK)]));
    }

    #[test]
    fn walk_opens_only_the_root_without_subfolders() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("sub")).unwrap();
        std::fs::write(root.path().join("a.txt"), "x").unwrap();

        let (opened, files, _) = run_walk(root.path(), false, &[]);

        assert_eq!(opened, [root.path().to_path_buf()]);
        assert_eq!(files, [root.path().join("a.txt")]);
    }

    /// `link.` を開くと、隣の `link` の行き先（UNC）に接続する。
    /// 検査が壊れても外に出ないよう、行き先はループバックにする。
    #[cfg(windows)]
    #[test]
    fn walk_does_not_connect_through_a_trailing_dot_folder_beside_a_unc_link() {
        use crate::test_links::{VerbatimTempDir, symlink_dir, verbatim};
        let root = VerbatimTempDir::new();
        let link = root.path().join("link");
        if !symlink_dir(&link, Path::new(r"\\127.0.0.1\og-no-such-share")) {
            return;
        }
        std::fs::create_dir(verbatim(&root.path().join("link."))).unwrap();

        for include_subfolders in [true, false] {
            let (opened, _, msgs) = run_walk(root.path(), include_subfolders, &[]);

            assert_eq!(opened, [root.path().to_path_buf()], "{include_subfolders}");
            // 検索の列挙でも、接続の失敗（スキップ）は出ない
            let criteria = SearchCriteria {
                include_subfolders,
                ..text_criteria(root.path())
            };
            let (_, searched) = run_enumerate(&criteria);
            assert!(searched.skipped.is_empty(), "{:?}", searched.skipped);
            assert!(msgs.skipped.is_empty(), "{:?}", msgs.skipped);
            assert_eq!(
                sorted(msgs.not_target),
                pairs(&[("link", LINK), ("link.", TRAILING)]),
                "{include_subfolders}"
            );
        }
    }

    /// 開けないフォルダと、途中で読めなくなった項目はスキップに載せて、ほかの走査を続ける。
    #[test]
    fn walk_reports_unreadable_folders_and_entries_and_continues() {
        let root = tempfile::tempdir().unwrap();
        for name in ["locked", "ok"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
            std::fs::write(root.path().join(name).join("a.txt"), "x").unwrap();
        }
        let denied = || std::io::Error::from_raw_os_error(5);
        let (tx, rx) = mpsc::channel();
        let mut files = Vec::new();

        walk_folder(
            root.path(),
            true,
            &[],
            &tx,
            |dir| {
                if dir.ends_with("locked") {
                    return Err(denied());
                }
                // 起点の列挙は、途中で 1 回失敗してから項目を返す
                let failure = (dir == root.path()).then(|| Err(denied()));
                Ok(failure.into_iter().chain(std::fs::read_dir(dir)?))
            },
            |file| files.push(file),
        );
        drop(tx);

        let msgs = collect_msgs(rx);
        let reason = format!("フォルダを読み取れません（{}）", denied());
        assert_eq!(
            sorted(msgs.skipped),
            sorted(vec![
                (root.path().to_string_lossy().into_owned(), reason.clone()),
                ("locked".to_string(), reason),
            ])
        );
        assert_eq!(files, [root.path().join("ok").join("a.txt")]);
    }

    #[test]
    fn a_missing_file_is_not_a_link() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("sub").join("a.txt");
        assert!(!has_link_below(&missing, root.path()).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn drilldown_does_not_read_a_file_whose_links_cannot_be_checked() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("a.txt"), "x").unwrap();
        let link = root.path().join("sub");
        crate::test_links::junction(&link, outside.path());
        let mut denied = crate::test_links::Denied::default();
        denied.hide_attributes(&link);

        let (files, msgs) = run_enumerate(&drilldown_criteria(root.path(), &[link.join("a.txt")]));

        assert_eq!(files.unwrap(), Vec::<PathBuf>::new());
        assert_eq!(msgs.skipped.len(), 1, "{:?}", msgs.skipped);
        assert_eq!(msgs.skipped[0].0, r"sub\a.txt");
        let reason = &msgs.skipped[0].1;
        assert!(
            reason.starts_with("リンクかどうかを確認できません（"),
            "{reason}"
        );
    }

    /// S-6: 上限ちょうどのファイルは通し、1 バイト超えたものだけを「サイズ超過」にする。
    /// `0` は無制限。
    #[test]
    fn enumerate_size_limit_includes_exactly_the_limit_and_skips_one_byte_over() {
        const MB: usize = 1024 * 1024;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("small.txt"), "x").unwrap();
        std::fs::write(dir.path().join("exact.txt"), vec![b'a'; MB]).unwrap();
        std::fs::write(dir.path().join("over.txt"), vec![b'a'; MB + 1]).unwrap();

        let mut criteria = text_criteria(dir.path());
        criteria.max_file_size_mb = 1;
        let (files, msgs) = run_enumerate(&criteria);
        assert_eq!(file_names(&files.unwrap()), ["exact.txt", "small.txt"]);
        assert_eq!(
            msgs.skipped,
            [("over.txt".to_string(), "サイズ超過 (1.0 MB)".to_string())]
        );
        assert!(msgs.not_target.is_empty());

        // 0 = 無制限
        criteria.max_file_size_mb = 0;
        let (files, msgs) = run_enumerate(&criteria);
        assert_eq!(
            file_names(&files.unwrap()),
            ["exact.txt", "over.txt", "small.txt"]
        );
        assert!(msgs.skipped.is_empty());
    }

    /// 上限超過のファイルの分類（DP-PARSER-12）: 先頭が NUL を含む「未知拡張子」だけが
    /// 「バイナリ」として対象外になる。既知拡張子（`.txt`）は中身が何でも「サイズ超過」、
    /// 未知拡張子でも中身がテキストなら「サイズ超過」。
    #[test]
    fn enumerate_oversize_is_not_target_only_for_unknown_extension_with_binary_head() {
        const MB: usize = 1024 * 1024;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("known_nul.txt"), vec![0u8; MB + 1]).unwrap();
        std::fs::write(dir.path().join("unknown_nul.zzz"), vec![0u8; MB + 1]).unwrap();
        std::fs::write(dir.path().join("unknown_text.zzz"), vec![b'a'; MB + 1]).unwrap();

        let mut criteria = text_criteria(dir.path());
        criteria.max_file_size_mb = 1;
        let (files, mut msgs) = run_enumerate(&criteria);
        assert!(files.unwrap().is_empty());
        msgs.skipped.sort();
        assert_eq!(
            msgs.skipped,
            [
                (
                    "known_nul.txt".to_string(),
                    "サイズ超過 (1.0 MB)".to_string()
                ),
                (
                    "unknown_text.zzz".to_string(),
                    "サイズ超過 (1.0 MB)".to_string()
                ),
            ]
        );
        assert_eq!(
            msgs.not_target,
            [(
                "unknown_nul.zzz".to_string(),
                crate::parser_registry::BINARY_CONTENT_REASON.to_string()
            )]
        );
    }

    /// 更新日時フィルタは「日付」で比べ、`modified_after` / `modified_before` の当日を含む。
    /// どちらか片方だけの指定でも効く。
    #[test]
    fn enumerate_modified_filter_includes_boundary_days_and_works_with_one_side_only() {
        use chrono::TimeZone;
        let day = chrono::NaiveDate::from_ymd_opt(2024, 6, 10).unwrap();
        let at = |d: chrono::NaiveDate, h: u32, m: u32, s: u32| -> std::time::SystemTime {
            chrono::Local
                .from_local_datetime(&d.and_hms_opt(h, m, s).unwrap())
                .earliest()
                .unwrap()
                .into()
        };
        let dir = tempfile::tempdir().unwrap();
        let stamps = [
            ("prev_end.txt", at(day.pred_opt().unwrap(), 23, 59, 59)),
            ("day_start.txt", at(day, 0, 0, 0)),
            ("day_end.txt", at(day, 23, 59, 59)),
            ("next_start.txt", at(day.succ_opt().unwrap(), 0, 0, 0)),
        ];
        for (name, t) in stamps {
            let p = dir.path().join(name);
            std::fs::write(&p, "x").unwrap();
            std::fs::OpenOptions::new()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(t)
                .unwrap();
        }

        let found = |after, before| {
            let mut criteria = text_criteria(dir.path());
            criteria.modified_after = after;
            criteria.modified_before = before;
            let mut names = file_names(&run_enumerate(&criteria).0.unwrap());
            names.sort();
            names
        };
        assert_eq!(
            found(Some(day), None),
            ["day_end.txt", "day_start.txt", "next_start.txt"]
        );
        assert_eq!(
            found(None, Some(day)),
            ["day_end.txt", "day_start.txt", "prev_end.txt"]
        );
        assert_eq!(
            found(Some(day), Some(day)),
            ["day_end.txt", "day_start.txt"]
        );
        assert_eq!(found(None, None).len(), 4);
    }

    /// S-7: グロブ系 4 欄の長さ上限は 200 文字ちょうどまで通り、201 文字で全体を止める。
    /// 欄ごとに単独で確かめる（どれか 1 欄だけが超えても止まる）。
    #[test]
    fn enumerate_s7_glob_length_limit_is_200_chars_for_each_of_four_fields() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();

        type Setter = fn(&mut SearchCriteria, String);
        let setters: [(&str, Setter); 4] = [
            ("filename_filter", |c, v| c.filename_filter = v),
            ("exclude_filter", |c, v| c.exclude_filter = v),
            ("exclude_folder_pattern", |c, v| {
                c.exclude_folder_pattern = v
            }),
            ("file_not_contains", |c, v| c.file_not_contains = v),
        ];
        // 上限はバイト数ではなく文字数（docs/SECURITY.md S-7、メッセージも「文字」）。
        // 「あ」は UTF-8 で 3 バイトなので、200 文字（600 バイト）が通ることで文字数で数えていると分かる
        for unit in ["a", "あ"] {
            for (field, set) in setters {
                let mut criteria = text_criteria(dir.path());
                set(&mut criteria, unit.repeat(200));
                let (files, msgs) = run_enumerate(&criteria);
                assert!(files.is_some(), "{field}/{unit}: 200 文字は通る");
                assert!(
                    msgs.errors.is_empty(),
                    "{field}/{unit}: 200 文字でエラーは出ない"
                );

                set(&mut criteria, unit.repeat(201));
                let (files, msgs) = run_enumerate(&criteria);
                assert!(files.is_none(), "{field}/{unit}: 201 文字は止まる");
                assert_eq!(
                    msgs.errors,
                    ["フィルタパターンが長すぎます（最大 200 文字）"],
                    "{field}/{unit}"
                );
            }
        }
    }

    // ─── 検索条件の長さと語数の上限 ───

    /// `compile_patterns` が失敗したときの `Error` を返す。成功したら空。
    fn compile_errors(criteria: &SearchCriteria) -> Vec<String> {
        let (tx, rx) = mpsc::channel();
        let compiled = compile_patterns(criteria, &tx);
        drop(tx);
        let errors = collect_msgs(rx).errors;
        assert_eq!(compiled.is_some(), errors.is_empty(), "{errors:?}");
        errors
    }

    type PatternSetter = fn(&mut SearchCriteria, String);
    const PATTERN_FIELDS: [(&str, PatternSetter); 3] = [
        ("検索パターン", |c, v| c.search_pattern = v),
        ("除外パターン", |c, v| c.exclude_pattern = v),
        ("ファイル除外パターン", |c, v| {
            c.file_not_contains = v
        }),
    ];

    fn numbered_terms(n: usize) -> String {
        (0..n)
            .map(|i| format!("t{i}"))
            .collect::<Vec<_>>()
            .join(";")
    }

    #[test]
    fn pattern_fields_accept_exactly_1000_terms() {
        for (label, set) in &PATTERN_FIELDS[..2] {
            let mut criteria = SearchCriteria {
                search_pattern: "x".to_string(),
                pdf_fuzzy_whitespace: true,
                ..Default::default()
            };
            set(&mut criteria, numbered_terms(1_000));
            assert_eq!(compile_errors(&criteria), Vec::<String>::new(), "{label}");
        }
    }

    #[test]
    fn pattern_fields_reject_1001_terms() {
        for (label, set) in PATTERN_FIELDS {
            let mut criteria = SearchCriteria {
                search_pattern: "x".to_string(),
                ..Default::default()
            };
            // 空の語は数えない（分割した結果の語数で判定する）
            set(&mut criteria, format!("{};;;", numbered_terms(1_001)));
            assert_eq!(
                compile_errors(&criteria),
                [format!(
                    "{label}の語が多すぎます（上限 1,000 語、入力は 1001 語）"
                )]
            );
        }
    }

    #[test]
    fn pattern_fields_reject_100_001_chars_counted_as_chars_not_bytes() {
        for (label, set) in PATTERN_FIELDS {
            let mut criteria = SearchCriteria {
                search_pattern: "x".to_string(),
                ..Default::default()
            };
            set(&mut criteria, "あ".repeat(100_001));
            assert_eq!(
                compile_errors(&criteria),
                [format!(
                    "{label}が長すぎます（上限 100,000 文字、入力は 100001 文字）"
                )]
            );
        }
    }

    /// 100,000 文字ちょうどは、この上限では止めない（後の 1 語 1,000 文字の上限で止まる）。
    #[test]
    fn pattern_field_of_exactly_100_000_chars_is_not_stopped_by_the_field_limit() {
        let criteria = SearchCriteria {
            search_pattern: "あ".repeat(100_000),
            ..Default::default()
        };
        let errors = compile_errors(&criteria);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].starts_with("正規表現エラー: "), "{errors:?}");
    }

    /// 上限の検査は、どの正規表現を作るよりも先に行う。先頭の語や前の欄に
    /// コンパイルできない語（1,001 文字）があっても、語数のエラーになる。
    #[test]
    fn term_limit_is_checked_before_any_regex_is_compiled() {
        let bad_term = "a".repeat(1_001);
        let criteria = SearchCriteria {
            search_pattern: format!("{bad_term};{}", numbered_terms(1_000)),
            ..Default::default()
        };
        let want = "検索パターンの語が多すぎます（上限 1,000 語、入力は 1001 語）";
        assert_eq!(compile_errors(&criteria), [want]);
        assert_eq!(main_search_patterns(&criteria).unwrap_err(), want);

        let criteria = SearchCriteria {
            search_pattern: bad_term,
            exclude_pattern: numbered_terms(1_001),
            ..Default::default()
        };
        assert_eq!(
            compile_errors(&criteria),
            ["除外パターンの語が多すぎます（上限 1,000 語、入力は 1001 語）"]
        );
    }

    /// グロブ系の欄の 200 文字の検査も、語ごとのコンパイルより先に行う。
    #[test]
    fn filter_length_is_checked_before_terms_are_compiled() {
        let criteria = SearchCriteria {
            search_pattern: "x".to_string(),
            file_not_contains: "a".repeat(1_001),
            ..Default::default()
        };
        assert_eq!(
            compile_errors(&criteria),
            ["フィルタパターンが長すぎます（最大 200 文字）"]
        );
    }

    /// 長すぎるときは、フォルダ除外のグロブのコンパイルもフォルダの列挙も行わない
    /// （無効なパターンの通知と対象外の通知が出ないことで分かる）。
    #[test]
    fn filter_length_is_checked_before_globs_and_enumeration() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.zip"), "x").unwrap();
        let mut criteria = text_criteria(dir.path());
        criteria.exclude_folder_pattern = format!("[unclosed;{}", "a".repeat(200));
        let (files, msgs) = run_enumerate(&criteria);
        assert!(files.is_none());
        assert_eq!(
            msgs.errors,
            ["フィルタパターンが長すぎます（最大 200 文字）"]
        );
        assert!(msgs.not_target.is_empty(), "{:?}", msgs.not_target);
    }

    /// フォルダ除外: 検索ルート自体（深さ 0）は、名前がパターンに合っても除外しない。
    /// 除外の対象はサブフォルダだけで、パターンに名前が合うファイルは除外しない。
    #[test]
    fn enumerate_exclude_folder_skips_matching_subfolders_but_not_root_or_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("skiproot");
        std::fs::create_dir_all(root.join("skipdir")).unwrap();
        std::fs::create_dir_all(root.join("keep")).unwrap();
        std::fs::write(root.join("skip.txt"), "x").unwrap();
        std::fs::write(root.join("skipdir").join("in.txt"), "x").unwrap();
        std::fs::write(root.join("keep").join("ok.txt"), "x").unwrap();

        let mut criteria = text_criteria(&root);
        criteria.exclude_folder_pattern = "skip*".to_string();
        let (files, msgs) = run_enumerate(&criteria);
        assert_eq!(
            files.unwrap(),
            [root.join("keep").join("ok.txt"), root.join("skip.txt")]
        );
        assert!(msgs.errors.is_empty());
    }

    /// ファイル名フィルタ（`filename_filter`）と除外フィルタ（`exclude_filter`）は、
    /// それぞれ単独でも効く。無効な除外パターンは通知し、有効なパターンでは除外を続ける。
    #[test]
    fn enumerate_filename_filters_work_alone_and_report_invalid_exclude_patterns() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a_keep.txt", "b_skip.txt", "c.txt"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        let found = |include: &str, exclude: &str| {
            let mut criteria = text_criteria(dir.path());
            criteria.filename_filter = include.to_string();
            criteria.exclude_filter = exclude.to_string();
            let (files, msgs) = run_enumerate(&criteria);
            (file_names(&files.unwrap()), msgs.errors)
        };
        assert_eq!(found("", "").0, ["a_keep.txt", "b_skip.txt", "c.txt"]);
        assert_eq!(found("*KEEP*", "").0, ["a_keep.txt"]);
        assert_eq!(found("", "*SKIP*").0, ["a_keep.txt", "c.txt"]);
        assert_eq!(found("*.txt", "*skip*").0, ["a_keep.txt", "c.txt"]);
        let (names, errors) = found("", "[unclosed;*skip*");
        assert_eq!(names, ["a_keep.txt", "c.txt"]);
        assert_eq!(
            errors,
            ["除外フィルタに無効なパターンがあります: [unclosed"]
        );
    }

    /// 本文に生の `\x01`/`\x02` があっても、UI へ届く結果で印として読まれるのは
    /// `highlighted` の対になった 1 組だけにする（DP-PARSER-7）。印を持たない `full_value` は
    /// 出口（`search_file`）で U+FFFD に置き換える。
    #[test]
    fn start_search_replaces_raw_marker_chars_in_results() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("raw.txt"), "a\x01b\x02c語句d\n").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: "語句".to_string(),
            target_text: true,
            search_timeout_secs: 0,
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        start_search(criteria, tx, Arc::new(AtomicBool::new(false)));

        let mut hits = Vec::new();
        loop {
            match rx.recv().expect("Done が届く前に検索スレッドが終了した") {
                SearchMsg::Result(r) => hits.push(r),
                SearchMsg::Done => break,
                _ => {}
            }
        }
        assert_eq!(hits.len(), 1);
        let r = &hits[0];
        assert_eq!(r.full_value, "a\u{FFFD}b\u{FFFD}c語句d");
        assert_eq!(r.highlighted, "a\u{FFFD}b\u{FFFD}c\x01語句\x02d");
        assert_eq!(r.highlighted.matches('\x01').count(), 1);
        assert_eq!(r.highlighted.matches('\x02').count(), 1);
    }

    /// 出口の置き換えは、印を持たない文字列欄（`sheet_or_section`・`location`・`full_value`）
    /// すべてに掛かる。印を持つ `highlighted` と、ユーザー入力由来の `matched_terms` には触れない。
    #[test]
    fn escape_marker_chars_in_result_covers_every_markerless_text_field() {
        use crate::result::ItemType;

        let mut r = MatchResult {
            file_path: "C:\\p\\f.xlsx".to_string(),
            file_name: "f.xlsx".to_string(),
            sheet_or_section: "s\x01t\x02u".to_string(),
            location: "l\x01m\x02n".to_string(),
            item_type: ItemType::TextLine,
            highlighted: "h\x01i\x02j".to_string(),
            full_value: "v\x01w\x02x".to_string(),
            matched_terms: vec!["t\x01".to_string()],
        };
        escape_marker_chars_in_result(&mut r);
        assert_eq!(r.sheet_or_section, "s\u{FFFD}t\u{FFFD}u");
        assert_eq!(r.location, "l\u{FFFD}m\u{FFFD}n");
        assert_eq!(r.full_value, "v\u{FFFD}w\u{FFFD}x");
        assert_eq!(r.highlighted, "h\x01i\x02j");
        assert_eq!(r.matched_terms, vec!["t\x01".to_string()]);
    }

    /// 正規表現モードでは `;` で分割せず入力全体を1語として渡す。regex クレートが
    /// `\;` を「リテラルの `;`」として解釈するため、非正規表現モードと同じ行がヒットし、
    /// 表示（`matched_terms`）は生の語 `x\;y`（バックスラッシュ付き）のまま。
    #[test]
    fn search_pattern_escaped_semicolon_matches_literal_semicolon_use_regex() {
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "x;y\nx\n").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: r"x\;y".to_string(),
            target_text: true,
            use_regex: true,
            search_timeout_secs: 5,
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        start_search(criteria, tx, cancel);
        let mut results = Vec::new();
        loop {
            match rx.recv().unwrap() {
                SearchMsg::Result(r) => results.push(r),
                SearchMsg::Done => break,
                _ => {}
            }
        }
        assert_eq!(
            results.len(),
            1,
            "正規表現モードでも x;y の行だけがヒットするはず: {:?}",
            results
        );
        assert_eq!(
            results[0].matched_terms,
            vec![r"x\;y"],
            "正規表現モードでは生の語（\\; のまま）が表示される"
        );
    }

    // ─── run_with_bounded_timeout ───
    // タイムアウトで放棄されるスレッドが無制限に増えるのを防ぐためのカウンタ上限機能。
    // テストごとに専用の static カウンタを使い、並列実行される他のテストと干渉しないようにする。

    static CAP_REACHED_COUNTER: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn bounded_timeout_does_not_run_work_when_cap_reached() {
        let cap = 2;
        CAP_REACHED_COUNTER.store(cap, Ordering::Relaxed); // 上限に達している状態を模倣
        let called = Arc::new(AtomicBool::new(false));
        let flag = called.clone();

        let result = run_with_bounded_timeout(
            move || flag.store(true, Ordering::SeqCst),
            std::time::Duration::from_secs(5),
            &CAP_REACHED_COUNTER,
            cap,
        );

        assert_matches!(result, BoundedRun::CapReached);
        assert!(!called.load(Ordering::SeqCst), "work は呼ばれないこと");
        assert_eq!(
            CAP_REACHED_COUNTER.load(Ordering::Relaxed),
            cap,
            "スレッドを作らないので、カウンタは変化しない"
        );
    }

    /// 制限時間内に終わったスレッドが、数えていないカウンタを減らさないことを確かめる。
    /// スレッドの後始末は結果を受け取った後に走るので、少しの間 0 のままかを見る。
    fn stays_zero(counter: &std::sync::atomic::AtomicUsize) -> bool {
        (0..20).all(|_| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            counter.load(Ordering::Relaxed) == 0
        })
    }

    static UNDER_CAP_COUNTER: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn bounded_timeout_completes_without_counting_when_under_cap() {
        let result = run_with_bounded_timeout(
            || 7,
            std::time::Duration::from_secs(5),
            &UNDER_CAP_COUNTER,
            /* cap */ 4,
        );

        assert_matches!(
            result,
            BoundedRun::Completed(7),
            "上限未満なら別スレッドで実行され、結果が返ること"
        );

        assert!(stays_zero(&UNDER_CAP_COUNTER), "カウンタは変化しないこと");
    }

    static TIMEOUT_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn bounded_timeout_returns_timed_out_and_eventually_releases_counter() {
        let result = run_with_bounded_timeout(
            || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                99
            },
            std::time::Duration::from_millis(30),
            &TIMEOUT_COUNTER,
            /* cap */ 4,
        );

        assert_matches!(
            result,
            BoundedRun::TimedOut,
            "処理が制限時間を超えたら TimedOut を返すこと"
        );
        assert_eq!(
            TIMEOUT_COUNTER.load(Ordering::Relaxed),
            1,
            "タイムアウト直後はスレッドがまだ生きているためカウンタは減っていないこと"
        );

        // 放棄したスレッドがバックグラウンドで完了するのを待ち、カウンタが解放されることを確認する
        let released = (0..50).any(|_| {
            if TIMEOUT_COUNTER.load(Ordering::Relaxed) == 0 {
                true
            } else {
                std::thread::sleep(std::time::Duration::from_millis(20));
                false
            }
        });
        assert!(
            released,
            "放棄したスレッドの終了後、カウンタは 0 に戻ること"
        );
    }

    static LEAK_THEN_SKIP_COUNTER: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    /// 統合テスト: 放棄されたスレッドでカウンタが上限に達している間は後続の work を実行せず、
    /// 放棄スレッドが終わると再び実行する。
    #[test]
    fn bounded_timeout_skips_while_leaked_thread_fills_cap_and_resumes_after_it_ends() {
        let cap = 1;
        let (release, wait) = mpsc::channel::<()>();

        // 1本目: 合図があるまで終わらない処理をタイムアウトさせ、スレッドを「放棄」状態にする
        let first = run_with_bounded_timeout(
            move || {
                let _ = wait.recv();
                1
            },
            std::time::Duration::from_millis(20),
            &LEAK_THEN_SKIP_COUNTER,
            cap,
        );
        assert_matches!(first, BoundedRun::TimedOut);
        assert_eq!(
            LEAK_THEN_SKIP_COUNTER.load(Ordering::Relaxed),
            1,
            "1本目放棄直後はカウンタが上限に達していること"
        );

        let run_second = || {
            run_with_bounded_timeout(
                || 2,
                std::time::Duration::from_secs(5),
                &LEAK_THEN_SKIP_COUNTER,
                cap,
            )
        };
        assert_matches!(run_second(), BoundedRun::CapReached);

        drop(release);
        let released = (0..50).any(|_| {
            if LEAK_THEN_SKIP_COUNTER.load(Ordering::Relaxed) == 0 {
                true
            } else {
                std::thread::sleep(std::time::Duration::from_millis(10));
                false
            }
        });
        assert!(released, "放棄スレッドの終了後、カウンタは 0 に戻ること");
        assert_matches!(run_second(), BoundedRun::Completed(2));
    }

    static ABANDONED_PANIC_COUNTER: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn bounded_timeout_releases_counter_when_abandoned_work_panics() {
        let (release, wait) = mpsc::channel::<()>();
        let result = run_with_bounded_timeout(
            move || -> i32 {
                let _ = wait.recv();
                panic!("テスト用の意図的な panic")
            },
            std::time::Duration::from_millis(20),
            &ABANDONED_PANIC_COUNTER,
            /* cap */ 4,
        );
        assert_matches!(result, BoundedRun::TimedOut);
        assert_eq!(ABANDONED_PANIC_COUNTER.load(Ordering::Relaxed), 1);

        drop(release);
        let released = (0..50).any(|_| {
            if ABANDONED_PANIC_COUNTER.load(Ordering::Relaxed) == 0 {
                true
            } else {
                std::thread::sleep(std::time::Duration::from_millis(10));
                false
            }
        });
        assert!(released, "放棄後のパニックでも、カウンタは 0 に戻ること");
    }

    static RUNNING_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// キャンセルした検索の処理が残っていても、タイムアウトしていなければ次の検索をスキップしない。
    #[test]
    fn bounded_timeout_does_not_count_running_threads_toward_cap() {
        let cap = 1;
        let (started_tx, started) = mpsc::channel::<()>();
        let (release, wait) = mpsc::channel::<()>();

        let running = std::thread::spawn(move || {
            run_with_bounded_timeout(
                move || {
                    started_tx.send(()).unwrap();
                    let _ = wait.recv();
                    1
                },
                std::time::Duration::from_secs(30),
                &RUNNING_COUNTER,
                cap,
            )
        });
        started.recv().unwrap();

        let second = run_with_bounded_timeout(
            || 2,
            std::time::Duration::from_secs(30),
            &RUNNING_COUNTER,
            cap,
        );
        drop(release);

        assert_matches!(second, BoundedRun::Completed(2));
        assert_matches!(running.join().unwrap(), BoundedRun::Completed(1));
        assert_eq!(RUNNING_COUNTER.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn cap_reached_becomes_a_skip_with_a_reason() {
        let result = bounded_run_result::<()>(BoundedRun::CapReached, 60);

        assert_matches!(
            result,
            Err(FileSearchError::Skipped(reason))
                if reason == "タイムアウトした処理が多数残っているため、検索せずにスキップしました"
        );
    }

    static PANIC_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn bounded_timeout_returns_disconnected_without_counting_when_work_panics() {
        let result = run_with_bounded_timeout(
            || -> i32 { panic!("テスト用の意図的な panic") },
            std::time::Duration::from_secs(5),
            &PANIC_COUNTER,
            /* cap */ 4,
        );

        assert_matches!(
            result,
            BoundedRun::Disconnected,
            "work がパニックした場合は Disconnected を返すこと"
        );

        assert!(stays_zero(&PANIC_COUNTER), "カウンタは変化しないこと");
    }

    /// タイムアウトなしで完了を待つときも、パニックをそのファイルの失敗に留める。
    /// 呼び出し元へ伝わると、rayon の残りのファイルごと検索が止まる。
    #[test]
    fn scoped_thread_returns_disconnected_when_work_panics() {
        let result =
            run_on_scoped_thread(|| -> i32 { panic!("テスト用の意図的な panic") });

        assert_matches!(result, BoundedRun::Disconnected);
    }

    /// パニックしたファイルのスレッドローカルを、次のファイルに持ち越さない。
    /// pdf_oxide の `load_object` は再帰の深さと解決中の参照をスレッドローカルに持ち、
    /// パニックすると戻さない。同じスレッドで続けると、次の PDF が誤ってエラーになりうる。
    #[test]
    fn panicking_work_on_scoped_thread_does_not_leave_thread_local_for_next_work() {
        thread_local! {
            static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        }
        let run = |work: fn() -> u32| run_on_scoped_thread(work);

        let first = run(|| {
            DEPTH.with(|d| d.set(1));
            panic!("テスト用の意図的な panic")
        });
        assert_matches!(first, BoundedRun::Disconnected);

        let second = run(|| DEPTH.with(|d| d.get()));
        assert_matches!(second, BoundedRun::Completed(0));
    }

    /// タイムアウト 0 でも、パニックするファイルはスキップ一覧に載り、
    /// 他のファイルの検索は続いて Done まで届く。
    /// パニック源は `search_file` のテスト専用の注入口（`PANIC_INJECTION_FILE_NAME`）。
    /// 以前は切り詰めた `.xls` で calamine 0.38 をパニックさせていたが、0.39 で直った。
    /// 外部クレートのバグに頼ると上流の修正でテストが役目を失うので、注入口に替えた。
    #[test]
    fn search_without_timeout_skips_panicking_file_and_finishes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PANIC_INJECTION_FILE_NAME), "語句\n").unwrap();
        std::fs::write(dir.path().join("other.txt"), "語句\n").unwrap();

        let criteria = SearchCriteria {
            folder_path: dir.path().to_path_buf(),
            search_pattern: "語句".to_string(),
            target_text: true,
            search_timeout_secs: 0,
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        start_search(criteria, tx, Arc::new(AtomicBool::new(false)));

        let mut hits = Vec::new();
        let mut skipped = Vec::new();
        loop {
            match rx.recv().expect("Done が届く前に検索スレッドが終了した") {
                SearchMsg::Result(r) => hits.push(r.file_name),
                SearchMsg::Skipped(path, reason) => skipped.push((path, reason)),
                SearchMsg::Done => break,
                _ => {}
            }
        }
        assert_eq!(hits, ["other.txt"]);
        assert_eq!(
            skipped,
            [(
                PANIC_INJECTION_FILE_NAME.to_string(),
                "このファイルの処理中に異常終了しました".to_string()
            )]
        );
    }
}
