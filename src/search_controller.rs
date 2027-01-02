use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Instant;

use crate::criteria::SearchCriteria;
use crate::file_format::FileFormat;
use crate::result::{MatchResult, SharedResults};
use crate::searcher::{SearchMsg, start_search};

/// 検索ボタンの表示名。起動時のステータス文が指す名前と GUI のボタンで共有する
/// （core が gui に依存しないよう、定数は core 側が持つ）。
pub const SEARCH_BUTTON_LABEL: &str = "▶ 検索";

/// 検索結果の統計情報
pub struct SearchSummary {
    pub total_hits: usize,
    pub matched_files: usize,
    pub excel_hits: usize,
    pub word_hits: usize,
    pub pptx_hits: usize,
    pub pdf_hits: usize,
    pub text_hits: usize,
    pub skipped_files: usize,
    /// 語ごとのヒット行数（語一覧順、0 件の語も含む）。語が 2 つ以上のときだけ値が入り、
    /// 1 語以下なら空。照合は `matched_terms` の要素と語文字列の完全一致。
    pub term_hits: Vec<(String, usize)>,
}

pub struct SearchController {
    // ─── 実行状態 ───
    is_searching: bool,
    cancel_flag: Arc<AtomicBool>,
    /// 直近の `start()` で検索パターン欄から分割した語一覧（`matcher::split_search_terms`）。
    /// searcher の `compile_patterns` と同じ関数・同じ入力なので `TermPattern.text` と同一文字列。
    search_terms: Vec<String>,
    /// 直近の `start()` の主検索パターン `(general, pdf, ignore_width)`（`searcher::main_search_patterns`）。
    /// 詳細ペインの全文の印に使う。入力欄は検索後に変えられるので、検索時の値を保存する（DP-UI-7）
    highlight: Option<(regex::Regex, regex::Regex, bool)>,
    /// 直近の `start()` の検索フォルダ。`skipped_files` の相対パスの基準で、保存時に使う。
    /// 入力欄は検索後に変えられるので、検索時の値を保存する
    search_folder: PathBuf,
    receiver: Option<mpsc::Receiver<SearchMsg>>,

    // ─── 進捗 ───
    pub progress_done: usize,
    pub progress_total: usize,

    // ─── 結果 ───
    pub results: SharedResults,
    pub search_done: bool,
    /// 今回の検索で `SearchMsg::Error` を受けたか
    pub search_had_error: bool,
    pub search_start_time: Option<Instant>,

    // ─── 処理状況 ───
    /// バックグラウンドが現在処理中のファイルパス（生パス。表示時は shorten_path を呼ぶ）
    pub current_file: String,
    pub skipped_files: Vec<(String, String)>,
    pub not_target_files: Vec<(String, String)>,
    pub status_message: String,
}

/// 検索開始から総数が届くまでのステータス。
const STATUS_ENUMERATING: &str = "検索中... ファイルを列挙しています";
/// 総数が届いた後のステータス。件数と処理中のファイルは結果ツールバーに出る。
const STATUS_SEARCHING: &str = "検索中...";

impl SearchController {
    pub fn new() -> Self {
        Self {
            is_searching: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            search_terms: Vec::new(),
            highlight: None,
            search_folder: PathBuf::new(),
            receiver: None,
            progress_done: 0,
            progress_total: 0,
            results: SharedResults::default(),
            search_done: false,
            search_had_error: false,
            search_start_time: None,
            current_file: String::new(),
            skipped_files: Vec::new(),
            not_target_files: Vec::new(),
            status_message: format!(
                "フォルダと検索パターンを入力して「{SEARCH_BUTTON_LABEL}」を押してください。"
            ),
        }
    }

    /// 検索中かどうか
    pub fn is_running(&self) -> bool {
        self.is_searching
    }

    /// 検索スレッドの `SearchMsg::Done` をまだ受け取っていないか。
    /// キャンセルすると `is_running()` はすぐ `false` になるが、スレッドは処理中のファイルを終えるまで動く。
    pub fn is_awaiting_done(&self) -> bool {
        self.receiver.is_some()
    }

    /// テスト専用: 検索中フラグだけを立てる。
    /// `start()` は実際にバックグラウンドスレッドを起動するため、
    /// 「検索中の状態」だけを再現したいテストではこちらを使う。
    ///
    /// `#[cfg(test)]` はクレート単位で評価されるため、別クレートの
    /// `office_grep_gui` の UI テストからは見えない。代わりに feature で
    /// 出し分けると、gui の dev-dependency が feature を有効にする関係で
    /// `cargo test`（全体）と `cargo test -p office_grep` とで core の
    /// フィンガープリントが変わり、行き来のたびに core が再ビルドされる。
    /// テストヘルパ 1 個のために feature ゲートとその再ビルドを持ち込む価値は
    /// ないと判断し、`#[doc(hidden)] pub` で公開する。
    #[doc(hidden)]
    pub fn set_searching_for_test(&mut self, searching: bool) {
        self.is_searching = searching;
    }

    /// テスト専用: 検索スレッドを起動せずに検索中の状態を作り、メッセージの送信側を返す。
    /// `set_searching_for_test` と同じ理由で `#[doc(hidden)] pub`。
    #[doc(hidden)]
    pub fn open_channel_for_test(&mut self) -> mpsc::Sender<SearchMsg> {
        let (tx, rx) = mpsc::channel();
        self.cancel_flag = Arc::new(AtomicBool::new(false));
        self.receiver = Some(rx);
        self.is_searching = true;
        self.search_done = false;
        tx
    }

    /// テスト専用: 語一覧を直接差し込む（`start()` は実スレッドを起動するため）。
    /// `set_searching_for_test` と同じ理由で `#[doc(hidden)] pub`。
    #[doc(hidden)]
    pub fn set_search_terms_for_test(&mut self, terms: Vec<String>) {
        self.search_terms = terms;
    }

    /// 詳細ペインの全文 `text`（`r.full_value` を呼び出し側が表示する長さに切ったもの）に、
    /// 直近の `start()` の検索パターンで印（`\x01…\x02`）を付ける。`r` はパターンの選択に使う。
    /// パターンが無い（検索前・組み立て失敗）ときは `None`。
    pub fn full_text_markup(&self, r: &MatchResult, text: &str) -> Option<String> {
        let (general, pdf, ignore_width) = self.highlight.as_ref()?;
        let ext = crate::parser_registry::ext_key(std::path::Path::new(&r.file_path));
        let pattern = if crate::parser_registry::format_of(&ext) == Some(FileFormat::Pdf) {
            pdf
        } else {
            general
        };
        Some(crate::matcher::mark_all_matches(
            text,
            pattern,
            *ignore_width,
        ))
    }

    /// テスト専用: 全文の印に使う検索パターンを差し込む（GUI クレートのテスト用。検索スレッドを
    /// 起動せず、走査結果が届いて表示が変わることも無い）。`start()` の該当行を写したもので、
    /// `start()` との一致はテストで守っていない（`start()` 側は
    /// `full_text_is_marked_with_the_patterns_of_the_last_started_search` などが守る）。
    /// `set_searching_for_test` と同じ理由で `#[doc(hidden)] pub`。
    #[doc(hidden)]
    pub fn set_highlight_for_test(&mut self, criteria: &SearchCriteria) {
        self.highlight = crate::searcher::main_search_patterns(criteria)
            .ok()
            .map(|(general, pdf)| (general, pdf, criteria.ignore_width()));
    }

    /// 直近の `start()` の検索フォルダ（検索前・`reset()` の後は空）。
    pub fn search_folder(&self) -> &Path {
        &self.search_folder
    }

    pub fn result_count(&self) -> usize {
        self.results.len()
    }

    /// 現在の結果から統計情報を集計して返す。検索中でも途中集計として機能する。
    pub fn summary(&self) -> SearchSummary {
        use std::collections::HashSet;
        let mut files: HashSet<&str> = HashSet::new();
        let (mut excel, mut word, mut pptx, mut pdf, mut text) =
            (0usize, 0usize, 0usize, 0usize, 0usize);

        for r in self.results.iter() {
            files.insert(r.file_path.as_str());
            let ext = crate::parser_registry::ext_key(std::path::Path::new(&r.file_path));
            match crate::parser_registry::format_of(&ext) {
                Some(FileFormat::Excel) => excel += 1,
                Some(FileFormat::Word) => word += 1,
                Some(FileFormat::PowerPoint) => pptx += 1,
                Some(FileFormat::Pdf) => pdf += 1,
                Some(FileFormat::Text) | None => text += 1,
                Some(FileFormat::LegacyUnsupported) => {} // .doc/.ppt は COM 非実装のためスキップ
            }
        }

        SearchSummary {
            total_hits: self.results.len(),
            matched_files: files.len(),
            excel_hits: excel,
            word_hits: word,
            pptx_hits: pptx,
            pdf_hits: pdf,
            text_hits: text,
            skipped_files: self.skipped_files.len(),
            term_hits: self.term_hits(),
        }
    }

    /// 語ごとのヒット行数。語が 2 つ以上のときだけ、語一覧順に「その語を `matched_terms` に
    /// 含む結果行数」を返す（0 件の語も含む）。語が 1 つ以下なら空。
    fn term_hits(&self) -> Vec<(String, usize)> {
        if self.search_terms.len() < 2 {
            return Vec::new();
        }
        // 語 → (行数, 最後に数えた行の番号 + 1)。同じ行の中の重複は 1 行として数える
        let mut counts: HashMap<&str, (usize, usize)> = self
            .search_terms
            .iter()
            .map(|term| (term.as_str(), (0, 0)))
            .collect();
        for (row, r) in self.results.iter().enumerate() {
            for term in &r.matched_terms {
                if let Some((n, last)) = counts.get_mut(term.as_str())
                    && *last != row + 1
                {
                    *n += 1;
                    *last = row + 1;
                }
            }
        }
        self.search_terms
            .iter()
            .map(|term| (term.clone(), counts[term.as_str()].0))
            .collect()
    }

    /// バックグラウンド検索を開始する
    pub fn start(&mut self, criteria: SearchCriteria) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel_flag = cancel.clone();
        self.search_terms =
            crate::matcher::split_search_terms(&criteria.search_pattern, criteria.use_regex);
        self.highlight = crate::searcher::main_search_patterns(&criteria)
            .ok()
            .map(|(general, pdf)| (general, pdf, criteria.ignore_width()));
        self.search_folder = criteria.folder_path.clone();
        self.is_searching = true;
        self.search_start_time = Some(Instant::now());
        self.search_had_error = false;
        self.status_message = STATUS_ENUMERATING.to_string();

        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        start_search(criteria, tx, cancel);
    }

    /// 直近の検索がキャンセルされたか（`start()` で新しいフラグに差し替わる）。
    pub fn was_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::Relaxed)
    }

    /// 検索をキャンセルする。
    /// status_message のセットは AppState 側が行う（表示関心事のため）。
    pub fn cancel(&mut self) {
        self.cancel_flag.store(true, Ordering::Relaxed);
        self.is_searching = false;
    }

    /// receiver からメッセージを回収し、内部状態を更新する。
    ///
    /// この呼び出しで `SearchMsg::Done` を処理したら（検索スレッドの異常終了で補った Done を
    /// 含む）`true` を返す。receiver が無いときは `false`。
    pub fn poll(&mut self) -> bool {
        // receiver がない場合はスキップ
        let msgs: Vec<SearchMsg> = match &self.receiver {
            Some(rx) => {
                let mut buf = Vec::new();
                let disconnected = loop {
                    match rx.try_recv() {
                        Ok(msg) => buf.push(msg),
                        Err(mpsc::TryRecvError::Empty) => break false,
                        Err(mpsc::TryRecvError::Disconnected) => break true,
                    }
                };
                // Done の前に検索スレッドが終わった（パニック等）。検索中のまま残さない
                if disconnected && !buf.iter().any(|m| matches!(m, SearchMsg::Done)) {
                    buf.push(SearchMsg::Error("検索が途中で異常終了しました".to_string()));
                    buf.push(SearchMsg::Done);
                }
                buf
            }
            None => return false,
        };

        let mut done = false;
        for msg in msgs {
            match msg {
                SearchMsg::Result(r) => {
                    self.results.push(r);
                }
                SearchMsg::Progress(done, total) => {
                    self.progress_done = done;
                    self.progress_total = total;
                    // 総数は列挙が終わってから届く。列挙中に出たエラーは消さない
                    if self.status_message == STATUS_ENUMERATING {
                        self.status_message = STATUS_SEARCHING.to_string();
                    }
                }
                SearchMsg::CurrentFile(path) => {
                    // 生パスを保持する。shorten_path() は UI 描画側（results_toolbar::running_row）で呼ぶ
                    self.current_file = path;
                }
                SearchMsg::Skipped(path, reason) => {
                    self.skipped_files.push((path, reason));
                }
                SearchMsg::NotTarget(path, reason) => {
                    self.not_target_files.push((path, reason));
                }
                SearchMsg::Error(e) => {
                    self.search_had_error = true;
                    self.status_message = format!("エラー: {}", e);
                }
                SearchMsg::Done => {
                    self.is_searching = false;
                    self.search_done = true;
                    done = true;
                    self.receiver = None;
                    self.current_file.clear();
                    // status_message のセット（完了件数・時間）は AppState 側の poll_receiver() が行う
                }
            }
        }
        done
    }

    /// 次の検索に備えて結果・状態をクリアする
    pub fn reset(&mut self) {
        // `clear()` だと、保存中の複製があるときに全件を複製してから消すことになる
        self.results = SharedResults::default();
        self.search_done = false;
        self.search_had_error = false;
        self.progress_done = 0;
        self.progress_total = 0;
        self.current_file.clear();
        self.skipped_files.clear();
        self.not_target_files.clear();
        self.search_start_time = None;
        self.search_folder.clear();
        // status_message は start() 側でセットするため、ここではクリアしない
    }
}

impl Default for SearchController {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn searching_with(rx: mpsc::Receiver<SearchMsg>) -> SearchController {
        let mut c = SearchController::new();
        c.receiver = Some(rx);
        c.is_searching = true;
        c.status_message = "検索中...".to_string();
        c
    }

    /// 検索スレッドが Done を送らずに終わっても、検索中のまま残らず、エラーを表示する。
    #[test]
    fn poll_ends_search_when_sender_is_gone_without_done() {
        let (tx, rx) = mpsc::channel();
        let mut c = searching_with(rx);
        tx.send(SearchMsg::Progress(1, 3)).unwrap();
        drop(tx);

        c.poll();

        assert!(!c.is_searching);
        assert!(c.search_done);
        assert!(c.receiver.is_none());
        assert_eq!(c.progress_done, 1, "切断の前に届いた分は反映する");
        assert!(
            c.status_message.starts_with("エラー"),
            "{}",
            c.status_message
        );
    }

    /// Done の後の切断は正常な終了で、エラーにしない（完了の文言は GUI 側が出す）。
    #[test]
    fn poll_does_not_report_error_when_done_arrived_before_sender_dropped() {
        let (tx, rx) = mpsc::channel();
        let mut c = searching_with(rx);
        tx.send(SearchMsg::Done).unwrap();
        drop(tx);

        c.poll();

        assert!(c.search_done);
        assert_eq!(c.status_message, "検索中...");
    }

    /// 総数が届いたら列挙は終わっているので、「列挙しています」を消す。
    #[test]
    fn poll_stops_saying_enumerating_once_total_arrives() {
        let (tx, rx) = mpsc::channel();
        let mut c = searching_with(rx);
        c.status_message = "検索中... ファイルを列挙しています".to_string();

        c.poll();
        assert!(
            c.status_message.contains("列挙"),
            "総数が届くまでは列挙中と出す"
        );

        tx.send(SearchMsg::Progress(0, 3)).unwrap();
        c.poll();
        assert_eq!(c.status_message, "検索中...");
    }

    /// 列挙中に届いたエラーは、後から届く総数で消さない。
    #[test]
    fn poll_keeps_error_when_total_arrives_after_it() {
        let (tx, rx) = mpsc::channel();
        let mut c = searching_with(rx);
        c.status_message = "検索中... ファイルを列挙しています".to_string();
        tx.send(SearchMsg::Error("対象なし".to_string())).unwrap();
        tx.send(SearchMsg::Progress(0, 0)).unwrap();

        c.poll();

        assert_eq!(c.status_message, "エラー: 対象なし");
    }

    /// 完了を処理した呼び出しだけが true を返す。
    #[test]
    fn poll_returns_true_only_for_the_call_that_handled_done() {
        let (tx, rx) = mpsc::channel();
        let mut c = searching_with(rx);

        assert!(!c.poll());
        tx.send(SearchMsg::Progress(1, 1)).unwrap();
        assert!(!c.poll());
        tx.send(SearchMsg::Done).unwrap();
        assert!(c.poll());
        assert!(!c.poll());
    }

    #[test]
    fn poll_returns_false_without_a_receiver() {
        assert!(!SearchController::new().poll());
    }

    #[test]
    fn poll_returns_true_when_done_is_supplied_for_a_dead_search_thread() {
        let (tx, rx) = mpsc::channel();
        let mut c = searching_with(rx);
        drop(tx);

        assert!(c.poll());
        assert!(c.search_had_error);
    }

    #[test]
    fn error_is_remembered_until_the_next_search() {
        let (tx, rx) = mpsc::channel();
        let mut c = searching_with(rx);
        assert!(!c.search_had_error);
        tx.send(SearchMsg::Error("対象なし".to_string())).unwrap();
        c.poll();
        assert!(c.search_had_error);

        c.reset();
        assert!(!c.search_had_error, "reset");

        c.search_had_error = true;
        c.start(SearchCriteria {
            search_pattern: "語".into(),
            folder_path: PathBuf::from("Z:\\存在しないフォルダ"),
            ..Default::default()
        });
        assert!(!c.search_had_error, "start");
    }

    /// 送信側が生きていてメッセージが無いだけなら、検索は続いている。
    #[test]
    fn poll_keeps_searching_while_sender_is_alive() {
        let (_tx, rx) = mpsc::channel();
        let mut c = searching_with(rx);

        c.poll();

        assert!(c.is_searching);
        assert!(!c.search_done);
        assert!(c.receiver.is_some());
    }

    fn hit(file: &str, full_value: &str) -> MatchResult {
        MatchResult {
            file_path: file.into(),
            file_name: file.into(),
            sheet_or_section: String::new(),
            location: String::new(),
            item_type: crate::result::ItemType::Paragraph,
            highlighted: String::new(),
            full_value: full_value.into(),
            matched_terms: Vec::new(),
        }
    }

    fn markup(c: &SearchController, r: &MatchResult) -> Option<String> {
        c.full_text_markup(r, &r.full_value)
    }

    #[test]
    fn full_text_is_marked_with_the_patterns_of_the_last_started_search() {
        let mut c = SearchController::new();
        // 検索前は印を付けない（パターンが無い）
        assert_eq!(markup(&c, &hit("a.docx", "前語後")), None);

        c.start(SearchCriteria {
            search_pattern: "語句".into(),
            pdf_fuzzy_whitespace: true,
            folder_path: std::path::PathBuf::from("Z:\\存在しないフォルダ"),
            ..Default::default()
        });
        assert_eq!(
            markup(&c, &hit("a.docx", "前語句後 語 句")).as_deref(),
            Some("前\x01語句\x02後 語 句")
        );
        // PDF は文字間の空白を無視する PDF 用のパターンで印を付ける
        assert_eq!(
            markup(&c, &hit("b.pdf", "前語 句後")).as_deref(),
            Some("前\x01語 句\x02後")
        );
    }

    /// 全角半角を無視する設定も、検索開始時の値で全文の印に渡す。
    #[test]
    fn full_text_marks_follow_the_width_setting_of_the_last_started_search() {
        let mut c = SearchController::new();
        let start = |c: &mut SearchController, distinguish_width| {
            c.start(SearchCriteria {
                search_pattern: "ｶﾞ".into(),
                distinguish_width,
                folder_path: std::path::PathBuf::from("Z:\\存在しないフォルダ"),
                ..Default::default()
            })
        };
        // パターンは全角に正規化されるので、全文の側を半角にしないと区別できない
        start(&mut c, false);
        assert_eq!(
            markup(&c, &hit("a.docx", "前ｶﾞ後")).as_deref(),
            Some("前\x01ｶﾞ\x02後")
        );
        start(&mut c, true);
        assert_eq!(
            markup(&c, &hit("a.docx", "前ガ後")).as_deref(),
            Some("前ガ後")
        );
    }

    #[test]
    fn search_folder_is_that_of_the_last_started_search_until_reset() {
        let mut c = SearchController::new();
        assert_eq!(c.search_folder(), Path::new(""));
        for folder in ["Z:\\存在しないフォルダ1", "Z:\\存在しないフォルダ2"] {
            c.start(SearchCriteria {
                search_pattern: "語".into(),
                folder_path: PathBuf::from(folder),
                ..Default::default()
            });
            assert_eq!(c.search_folder(), Path::new(folder));
        }
        c.reset();
        assert_eq!(c.search_folder(), Path::new(""));
    }

    /// 起動時のステータス文は、実在するボタンの表示名（`SEARCH_BUTTON_LABEL`）を
    /// 「」で囲んで指す。ボタン名を変えたのに案内文が古いまま残る不具合の再発防止。
    #[test]
    fn initial_status_names_the_search_button() {
        let status = SearchController::new().status_message;
        assert!(
            status.contains(&format!("「{SEARCH_BUTTON_LABEL}」")),
            "初期ステータス文がボタン名を指していない: {status}"
        );
    }

    /// 語一覧順で 0 件の語も含む。語一覧の重複は両方に同じ件数。1 行に同じ語が 2 回あっても 1 行。
    #[test]
    fn term_hits_counts_each_row_once_and_gives_duplicate_terms_the_same_count() {
        let mut c = SearchController::new();
        c.set_search_terms_for_test(["b", "a", "none", "b"].map(String::from).to_vec());
        for terms in [&["a", "a", "b"][..], &["a"], &["b", "b"], &["other"]] {
            let mut r = hit("a.docx", "");
            r.matched_terms = terms.iter().map(|t| t.to_string()).collect();
            c.results.push(r);
        }

        let expected = [("b", 2), ("a", 2), ("none", 0), ("b", 2)]
            .map(|(t, n)| (t.to_string(), n))
            .to_vec();
        assert_eq!(c.summary().term_hits, expected);
    }
}
