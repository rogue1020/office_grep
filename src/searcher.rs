use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use walkdir::WalkDir;

use crate::criteria::SearchCriteria;
use crate::file_format::FileFormat;
use crate::matcher::{
    build_combined_fuzzy_pdf_pattern, build_combined_pattern, build_fuzzy_pdf_pattern,
    build_pattern, split_search_terms,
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

/// 明らかなバイナリ形式: WalkDir段でスキップ（target_text=true でも対象外）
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

/// バックグラウンドモード時のスレッド数を計算する（CPU数の半分、最小1）
pub(crate) fn background_thread_count(cpu_count: usize) -> usize {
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
        if criteria.background_mode {
            set_thread_priority_below_normal();
        }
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

/// WalkDir の走査エラー（アクセス拒否・存在しないルート等）をスキップ通知に変換する。
///
/// パスは他の通知と同じく検索ルートからの相対表記。ルート自体のエラーは相対パスが
/// 空になるため、絶対パスのまま表示する。
fn walk_error_msg(err: &walkdir::Error, root: &Path) -> SearchMsg {
    let path = err.path().unwrap_or(root);
    let relative = relative_display_path(path, root);
    let shown = if relative.is_empty() {
        path.to_string_lossy().into_owned()
    } else {
        relative
    };
    let detail = err
        .io_error()
        .map(|e| e.to_string())
        .unwrap_or_else(|| err.to_string());
    SearchMsg::Skipped(shown, format!("フォルダを読み取れません（{detail}）"))
}

/// 検索対象のファイル一覧を作る。
///
/// ドリルダウン指定があればそのリストを、なければ `WalkDir` でフォルダを走査する。
/// 続けてサイズ上限（S-6）・更新日時・ファイル名グロブでふるいにかける。
/// 対象外・スキップは走査中に `NotTarget` / `Skipped` として通知する。
///
/// グロブ長上限（S-7）に触れた場合だけ `Error` を送って `None` を返す。
/// `Done` は呼び出し側が送る。
fn enumerate_target_files(
    criteria: &SearchCriteria,
    sender: &mpsc::Sender<SearchMsg>,
) -> Option<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = if !criteria.restrict_to_files.is_empty() {
        // ドリルダウン: WalkDir をスキップ → 「対象外」スキップ通知を発生させない
        let mut f: Vec<PathBuf> = criteria
            .restrict_to_files
            .iter()
            .filter(|f| f.is_file())
            .cloned()
            .collect();
        f.sort();
        f
    } else {
        // 通常検索: WalkDir でフォルダを走査
        let walker = if criteria.include_subfolders {
            WalkDir::new(&criteria.folder_path)
        } else {
            WalkDir::new(&criteria.folder_path).max_depth(1)
        };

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
        for entry in walker
            .into_iter()
            .filter_entry(|e| {
                // ルートフォルダ自体は除外しない。サブフォルダのみ名前チェック
                // ジャンクションの file_type は dir ではなく symlink。除外したリンクを
                // 下の「追跡しないリンク」通知に流さないよう、リンクも名前で除外する
                let dir_like = e.file_type().is_dir() || e.file_type().is_symlink();
                if !excl_folder_pats.is_empty() && dir_like && e.depth() > 0 {
                    let name = e.file_name().to_string_lossy().to_lowercase();
                    !excl_folder_pats.iter().any(|p| p.matches(&name))
                } else {
                    true
                }
            })
            .filter_map(|e| match e {
                Ok(entry) => Some(entry),
                Err(err) => {
                    // 黙って捨てると「該当なし」と区別できないため、スキップ一覧に載せる
                    let _ = sender.send(walk_error_msg(&err, &criteria.folder_path));
                    None
                }
            })
            .filter(|e| {
                // リンクは追跡しない（リンク先が UNC だと S-9 を迂回して SMB 認証が走る）。
                // 黙って消えると中身を検索したように見えるため、対象外として通知する
                if e.file_type().is_symlink() {
                    let relative = relative_display_path(e.path(), &criteria.folder_path);
                    let _ = sender.send(SearchMsg::NotTarget(
                        relative,
                        "リンク（シンボリックリンク・ジャンクションは追跡しない）".to_string(),
                    ));
                    return false;
                }
                true
            })
            .filter(|e| e.file_type().is_file())
        {
            let name = entry.file_name().to_string_lossy();
            if name.starts_with("~$") {
                continue;
            }
            let path = entry.path().to_path_buf();
            let ext_lower = crate::parser_registry::ext_key(&path);

            if is_target_extension(&ext_lower, criteria) {
                found.push(path);
            } else {
                let relative = relative_display_path(&path, &criteria.folder_path);
                let reason = if BINARY_EXTS.contains(&ext_lower.as_str()) {
                    "バイナリ形式（拡張子）"
                } else {
                    "検索対象外の拡張子"
                };
                let _ = sender.send(SearchMsg::NotTarget(relative, reason.to_string()));
            }
        }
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
            let relative = relative_display_path(path, &criteria.folder_path);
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

    // S-7: グロブフィルタの長さ上限。バイト数ではなく文字数で数える
    // （仕様とメッセージが「文字」。バイト数だと日本語 67 文字で止まっていた）
    let too_long = |s: &str| s.chars().count() > 200;
    if too_long(&criteria.filename_filter)
        || too_long(&criteria.exclude_filter)
        || too_long(&criteria.exclude_folder_pattern)
        || too_long(&criteria.file_not_contains)
    {
        let _ = sender.send(SearchMsg::Error(
            "フィルタパターンが長すぎます（最大 200 文字）".to_string(),
        ));
        return None;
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

/// 主検索パターン `(general, pdf)` を組み立てる。パーサーへ渡すものと同じで、
/// 詳細ペインの全文の印（`SearchController::start`）にも使う。失敗時はエラー文。
pub fn main_search_patterns(
    criteria: &SearchCriteria,
) -> Result<(regex::Regex, regex::Regex), String> {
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
        for pat in crate::matcher::split_filter_terms(raw, criteria.use_regex) {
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
    let fnc_terms =
        crate::matcher::split_filter_terms(&criteria.file_not_contains, criteria.use_regex);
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
/// バックグラウンドモードではワーカースレッドの CPU 優先度を下げるため
/// `spawn_handler` を差し替える。差し替えに失敗した場合は優先度設定なしの
/// 標準スレッドで構築し直す（機能を落としてでも検索は続行する）。
///
/// 構築できなければ `Error` を送って `None` を返す。`Done` は呼び出し側が送る。
fn build_thread_pool(
    criteria: &SearchCriteria,
    sender: &mpsc::Sender<SearchMsg>,
) -> Option<rayon::ThreadPool> {
    let background_mode = criteria.background_mode;
    let num_threads = if criteria.background_mode && criteria.max_search_threads == 0 {
        std::thread::available_parallelism()
            .map(|n| background_thread_count(n.get()))
            .unwrap_or(1)
    } else {
        criteria.max_search_threads
    };
    match rayon::ThreadPoolBuilder::new()
        .num_threads(num_threads)
        .spawn_handler(move |thread| {
            let mut b = std::thread::Builder::new();
            if let Some(name) = thread.name() {
                b = b.name(name.to_owned());
            }
            if let Some(stack_size) = thread.stack_size() {
                b = b.stack_size(stack_size);
            }
            b.spawn(move || {
                if background_mode {
                    set_thread_priority_below_normal();
                }
                thread.run();
            })?; // io::Error をそのまま返す（クロージャ戻り値型は Result<(), std::io::Error>）
            Ok(())
        })
        .build()
        .or_else(|_| {
            // spawn_handler 失敗時のフォールバック（優先度設定なしの標準スレッド）
            rayon::ThreadPoolBuilder::new()
                .num_threads(num_threads)
                .build()
        }) {
        Ok(p) => Some(p),
        Err(e) => {
            let _ = sender.send(SearchMsg::Error(format!("スレッドプール初期化失敗: {}", e)));
            None
        }
    }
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
    let relative = relative_display_path(file_path, &criteria.folder_path);
    match reason {
        FileSearchError::Binary(msg) => {
            let _ = sender.send(SearchMsg::NotTarget(relative, msg));
        }
        FileSearchError::Skipped(msg) => {
            let _ = sender.send(SearchMsg::Skipped(relative, msg));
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
    let relative = relative_display_path(file_path, &criteria.folder_path);
    for w in warnings {
        let _ = sender.send(SearchMsg::Skipped(relative.clone(), w));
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

/// バックグラウンドモード用: 現在スレッドの CPU 優先度を BELOW_NORMAL に設定する。
/// rayon ワーカー内から呼ぶことで並列検索スレッドの優先度を下げられる。
#[cfg(target_os = "windows")]
fn set_thread_priority_below_normal() {
    const THREAD_PRIORITY_BELOW_NORMAL: i32 = -1;
    set_thread_priority(THREAD_PRIORITY_BELOW_NORMAL);
}

#[cfg(not(target_os = "windows"))]
fn set_thread_priority_below_normal() {}

#[cfg(target_os = "windows")]
unsafe extern "system" {
    fn GetCurrentThread() -> isize;
    fn GetThreadPriority(hThread: isize) -> i32;
    fn SetThreadPriority(hThread: isize, nPriority: i32) -> i32;
}

#[cfg(target_os = "windows")]
fn current_thread_priority() -> i32 {
    unsafe { GetThreadPriority(GetCurrentThread()) }
}

#[cfg(not(target_os = "windows"))]
fn current_thread_priority() -> i32 {
    0
}

#[cfg(target_os = "windows")]
fn set_thread_priority(priority: i32) {
    unsafe {
        SetThreadPriority(GetCurrentThread(), priority);
    }
}

#[cfg(not(target_os = "windows"))]
fn set_thread_priority(_priority: i32) {}

/// `run_with_bounded_timeout()` の実行結果。
#[derive(Debug)]
enum BoundedRun<T> {
    /// 制限時間内に完了（完了を待つ経路も含む）。
    Completed(T),
    /// 制限時間内に完了しなかった（スレッドは放棄され、バックグラウンドで動き続ける）。
    TimedOut,
    /// `work` が結果を返さずに終わった（パニック等）。
    Disconnected,
}

/// `work` を使い捨てのスレッドで実行し、完了を待つ。パニックは `BoundedRun::Disconnected` になる。
///
/// パニックをそのまま伝えると、rayon が呼び出し元へ再送出して検索スレッドごと終わり、残りの
/// ファイルが検索されない。`catch_unwind` で受け止めて同じワーカーを使い続けると、パーサーの
/// スレッドローカルが次のファイルに残る（pdf_oxide の `load_object` は再帰の深さと解決中の参照を
/// パニック時に戻さない）。確保の失敗はパニックではなくプロセスの異常終了で、ここでは防げない
/// （`docs/KNOWN_LIMITATIONS.md`）。ワーカーに設定したバックグラウンドモードの優先度を保つため、
/// 呼び出し元の優先度を引き継ぐ。スレッドを作れないときも、そのファイルのスキップに留める。
fn run_on_scoped_thread<F, T>(work: F) -> BoundedRun<T>
where
    F: FnOnce() -> T + Send,
    T: Send,
{
    let priority = current_thread_priority();
    std::thread::scope(|s| {
        let spawned = std::thread::Builder::new().spawn_scoped(s, move || {
            set_thread_priority(priority);
            work()
        });
        match spawned.map(|thread| thread.join()) {
            Ok(Ok(t)) => BoundedRun::Completed(t),
            _ => BoundedRun::Disconnected,
        }
    })
}

/// `work` を最大 `cap` 本までの放棄可能スレッドで実行する。
///
/// タイムアウト時にスレッドを放棄する設計（`search_file_with_timeout` 参照）は、
/// 応答しないファイルI/Oや外部クレートの異常系が連続すると OS スレッドが際限なく
/// 増え続けるおそれがある。`counter` は放棄中も含めて「現在生存している放棄可能スレッド数」を
/// プロセス全体で共有するカウンタで、`cap` に達している間は放棄可能スレッドを増やさず、
/// `run_on_scoped_thread` で `work` の完了を待つ（この呼び出しはタイムアウト保護を受けないが、
/// 結果は失われず、放棄可能スレッドは `cap` 本程度に収まる。カウンタ確認と加算は
/// アトミックな一操作ではないため、複数スレッドが同時にタイムアウトした場合に `cap` を
/// 若干超えることがあるが、無制限な増加を防ぐ安全網としては十分機能する）。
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
        return run_on_scoped_thread(work);
    }

    counter.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel::<T>();
    std::thread::spawn(move || {
        // カウンタは処理完了時（パニックによる巻き戻り時も含む）に必ず解放する
        let _guard = std::mem::DropGuard::new(counter, |c| {
            c.fetch_sub(1, Ordering::Relaxed);
        });

        let result = work();
        let _ = tx.send(result);
    });

    match rx.recv_timeout(timeout) {
        Ok(t) => BoundedRun::Completed(t),
        Err(mpsc::RecvTimeoutError::Timeout) => BoundedRun::TimedOut,
        Err(mpsc::RecvTimeoutError::Disconnected) => BoundedRun::Disconnected,
    }
}

/// タイムアウトで放棄された検索スレッドの同時生存数の上限。
/// 応答しないファイルI/Oや外部クレートの異常系が連続しても OS スレッドが際限なく
/// 増え続けないためのセーフティネット（詳細: `run_with_bounded_timeout` のドキュメント）。
/// 初期値は仮の値。実運用の様子を見て調整する。
const MAX_LEAKED_TIMEOUT_THREADS: usize = 64;

/// プロセス全体で共有する「現在生存している放棄可能スレッド数」カウンタ。
static LEAKED_TIMEOUT_THREAD_COUNT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// search_file をタイムアウト付きで呼び出す。
/// criteria.search_timeout_secs == 0 の場合はタイムアウトなしで完了を待つ（パニックはそのファイルの
/// スキップに留める）。
/// タイムアウト時はスレッドを放棄して Err を返す（スレッドは自然終了を待つ）。
/// 放棄可能スレッドが `MAX_LEAKED_TIMEOUT_THREADS` に達している間も、放棄可能スレッドを増やさず
/// 完了を待つ（タイムアウト保護は受けないが結果は失われない）。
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

    match outcome {
        BoundedRun::Completed(result) => result,
        BoundedRun::TimedOut => Err(FileSearchError::Skipped(format!(
            "タイムアウト ({}秒超過)",
            timeout_secs
        ))),
        BoundedRun::Disconnected => Err(FileSearchError::Skipped(
            "このファイルの処理中に異常終了しました".to_string(),
        )),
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

    #[test]
    fn relative_display_path_outside_root_falls_back_to_full_path() {
        let root = Path::new("C:\\data\\root");
        let p = Path::new("C:\\other\\a.txt");
        assert_eq!(relative_display_path(p, root), "C:\\other\\a.txt");
        // ルート自体は空（walk_error_msg が絶対パス表示に切り替える前提）
        assert_eq!(relative_display_path(root, root), "");
    }

    #[test]
    fn background_thread_count_single_cpu() {
        assert_eq!(background_thread_count(1), 1, "CPU 1個でも最低1スレッド");
    }

    #[test]
    fn background_thread_count_dual_cpu() {
        assert_eq!(background_thread_count(2), 1, "CPU 2個 → 1スレッド");
    }

    #[test]
    fn background_thread_count_quad_cpu() {
        assert_eq!(background_thread_count(4), 2, "CPU 4個 → 2スレッド");
    }

    #[test]
    fn background_thread_count_eight_cpu() {
        assert_eq!(background_thread_count(8), 4, "CPU 8個 → 4スレッド");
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
    /// （`highlight_match_from` → `normalize_text_with_map`）と同じ正規化で行を照合する。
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
        let mut msgs = EnumMsgs::default();
        for m in rx.iter() {
            match m {
                SearchMsg::Error(e) => msgs.errors.push(e),
                SearchMsg::Skipped(p, r) => msgs.skipped.push((p, r)),
                SearchMsg::NotTarget(p, r) => msgs.not_target.push((p, r)),
                _ => {}
            }
        }
        (files, msgs)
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
    fn bounded_timeout_runs_synchronously_when_cap_reached() {
        let cap = 2;
        CAP_REACHED_COUNTER.store(cap, Ordering::Relaxed); // 上限に達している状態を模倣

        let result = run_with_bounded_timeout(
            || 42,
            std::time::Duration::from_secs(5),
            &CAP_REACHED_COUNTER,
            cap,
        );

        assert_matches!(
            result,
            BoundedRun::Completed(42),
            "上限到達時も結果が失われないこと"
        );
        assert_eq!(
            CAP_REACHED_COUNTER.load(Ordering::Relaxed),
            cap,
            "上限到達時のスレッドは放棄しないので、カウンタは変化しない"
        );
    }

    static UNDER_CAP_COUNTER: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn bounded_timeout_completes_and_releases_counter_when_under_cap() {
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

        // ガードの解放は spawn したスレッドの終了時に走るため、send直後は反映が
        // 間に合っていない可能性がある。短時間ポーリングして 0 に戻ることを確認する。
        let released = (0..50).any(|_| {
            if UNDER_CAP_COUNTER.load(Ordering::Relaxed) == 0 {
                true
            } else {
                std::thread::sleep(std::time::Duration::from_millis(10));
                false
            }
        });
        assert!(released, "処理完了後、カウンタは 0 に戻ること");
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

    static LEAK_THEN_FALLBACK_COUNTER: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    /// 統合テスト: 放棄されたスレッドでカウンタが上限に達している間、
    /// 後続の呼び出しは放棄可能スレッドを増やさず完了を待つことを確認する。
    #[test]
    fn bounded_timeout_falls_back_after_leaked_thread_fills_cap() {
        let cap = 1;

        // 1本目: 十分長く眠るクロージャでタイムアウトさせ、スレッドを「放棄」状態にする
        let first = run_with_bounded_timeout(
            || {
                std::thread::sleep(std::time::Duration::from_millis(500));
                1
            },
            std::time::Duration::from_millis(20),
            &LEAK_THEN_FALLBACK_COUNTER,
            cap,
        );
        assert_matches!(first, BoundedRun::TimedOut);
        assert_eq!(
            LEAK_THEN_FALLBACK_COUNTER.load(Ordering::Relaxed),
            1,
            "1本目放棄直後はカウンタが上限に達していること"
        );

        // 2本目: 放棄スレッドがまだ生きている間に呼ぶ → 上限到達により完了を待つはず
        let second = run_with_bounded_timeout(
            || 2,
            std::time::Duration::from_secs(5),
            &LEAK_THEN_FALLBACK_COUNTER,
            cap,
        );
        assert_matches!(
            second,
            BoundedRun::Completed(2),
            "上限到達中でも結果が返ること（結果を失わない）"
        );
    }

    static PANIC_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn bounded_timeout_returns_disconnected_and_releases_counter_when_work_panics() {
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

        // パニックによるスタック巻き戻り中も Drop ガードは実行されるため、カウンタは解放される
        let released = (0..50).any(|_| {
            if PANIC_COUNTER.load(Ordering::Relaxed) == 0 {
                true
            } else {
                std::thread::sleep(std::time::Duration::from_millis(10));
                false
            }
        });
        assert!(
            released,
            "パニック時もカウンタは解放されること（Dropガード経由）"
        );
    }

    static CAP_PANIC_COUNTER: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    /// 放棄スレッドの上限に達したときも、パニックをそのファイルの失敗に留める。
    /// 呼び出し元へ伝わると、rayon の残りのファイルごと検索が止まる。
    #[test]
    fn bounded_timeout_returns_disconnected_when_work_panics_at_cap() {
        let cap = 2;
        CAP_PANIC_COUNTER.store(cap, Ordering::Relaxed);

        let result = run_with_bounded_timeout(
            || -> i32 { panic!("テスト用の意図的な panic") },
            std::time::Duration::from_secs(5),
            &CAP_PANIC_COUNTER,
            cap,
        );

        assert_matches!(result, BoundedRun::Disconnected);
    }

    static CAP_THREAD_LOCAL_COUNTER: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    /// パニックしたファイルのスレッドローカルを、次のファイルに持ち越さない。
    /// pdf_oxide の `load_object` は再帰の深さと解決中の参照をスレッドローカルに持ち、
    /// パニックすると戻さない。同じスレッドで続けると、次の PDF が誤ってエラーになりうる。
    #[test]
    fn panicking_work_at_cap_does_not_leave_thread_local_for_next_work() {
        thread_local! {
            static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        }
        let cap = 2;
        CAP_THREAD_LOCAL_COUNTER.store(cap, Ordering::Relaxed);
        let run = |work: fn() -> u32| {
            run_with_bounded_timeout(
                work,
                std::time::Duration::from_secs(5),
                &CAP_THREAD_LOCAL_COUNTER,
                cap,
            )
        };

        let first = run(|| {
            DEPTH.with(|d| d.set(1));
            panic!("テスト用の意図的な panic")
        });
        assert_matches!(first, BoundedRun::Disconnected);

        let second = run(|| DEPTH.with(|d| d.get()));
        assert_matches!(second, BoundedRun::Completed(0));
    }

    /// 使い捨てのスレッドは呼び出し元の優先度で動く。ワーカーに設定した
    /// バックグラウンドモードの優先度を、完了を待つ経路でも保つため。
    #[cfg(target_os = "windows")]
    #[test]
    fn scoped_thread_keeps_priority_of_caller() {
        let result = std::thread::spawn(|| {
            set_thread_priority_below_normal();
            run_on_scoped_thread(current_thread_priority)
        })
        .join()
        .unwrap();

        assert_matches!(result, BoundedRun::Completed(-1));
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
