use egui::Ui;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use office_grep::app_logic::{
    FilterOrderKey, GroupOrder, ReasonGroup, ResultColumn, ResultRow, SkippedRow, SortOrderKey,
    build_criteria, bundle_grouped_rows, cancel_message, compute_folder_order,
    compute_sorted_order, drilldown_files, filter_sorted_order, group_by_reason, path_order,
    skipped_rows,
};
use office_grep::result::SharedResults;
use office_grep::search_controller::{SearchController, SearchSummary};

/// 起動時のウィンドウ内寸（`main.rs` の `with_inner_size` に渡す）。
///
/// レイアウトテストが「既定ウィンドウでの見え方」を検証する基準寸法でもあるため、
/// `main.rs` に literal を置かずここで一元管理する。
pub const DEFAULT_WINDOW_SIZE: [f32; 2] = [1100.0, 720.0];

/// ウィンドウ内寸の下限（`main.rs` の `with_min_inner_size` に渡す）。
///
/// レイアウトが破綻しないことを保証すべき最悪ケースの寸法。
/// OS が下限を守るのはマウスでのリサイズだけなので、外部からのサイズ変更や保存サイズの
/// 復元で下回った場合は `enforce_min_window_size` が毎フレーム補正する。この二段構えにより、
/// テストはこの寸法で検証すれば足りる。単位は egui ズーム込みのポイントで、`pixels_per_point`
/// （ズーム × DPI）が変わるたびに OS 側の下限も `MinInnerSize` で送り直す（どの倍率でも
/// 700×420 ポイントを保証する。拡大でウィンドウが広がり、倍率を戻しても縮めない）。
///
/// 高さは「検索結果の 1 行目が実際に描画される」実測下限（405px 不成立・410px 成立）に
/// 余裕を足した値。決め方と仕組みは `ARCHITECTURE.md`「ウィンドウ寸法は `app.rs` の
/// 定数が単一の真実源」を参照（`first_result_row_is_rendered_in_the_minimum_window`
/// がこの根拠を固定している）。
pub const MIN_WINDOW_SIZE: [f32; 2] = [700.0, 420.0];

/// 内寸の不足判定に許す誤差（論理 px）。DPI 換算の丸めで 699.99… と観測されても
/// 補正を要求しないための余裕で、実測の不足（16px / 39px）に比べ十分小さい。
const MIN_SIZE_EPSILON: f32 = 0.5;

/// トースト通知と、その下のステータスバー・左の結果の表の枠との間隔。
const TOAST_GAP: f32 = 8.0;

/// トースト通知の文を折り返す幅。アイコンと閉じるボタンを足しても、最小サイズのウィンドウと、
/// 既定サイズの詳細ペインの左に収まる値にする。
const TOAST_TEXT_WIDTH: f32 = 480.0;

/// 時間で消える通知の最大行数。保存エラーの通知と重なっても、最小サイズの画面で結果の 1 行目を
/// 隠さない高さに抑える。
const TIMED_TOAST_MAX_ROWS: usize = 3;

/// トースト通知の文に、`TOAST_TEXT_WIDTH` で折り返す位置の改行を入れる。`max_rows` を超える分は
/// 「…」で省く。
///
/// egui-notify は折り返さずに幅を伸ばすので、長いパスを含む通知は詳細ペインを隠し、狭い幅では
/// 右端の「❌」がウィンドウの外に出る。レイアウト済みの `Galley` を渡しても折り返せるが、
/// テーマの切り替えなどでフォントアトラスが作り直されると文字が壊れるので、文字列で渡す。
fn wrap_toast_text(ctx: &egui::Context, text: &str, max_rows: usize) -> String {
    let wrapping = egui::text::TextWrapping {
        max_rows,
        ..egui::text::TextWrapping::wrap_at_width(TOAST_TEXT_WIDTH)
    };
    let galley = egui::WidgetText::from(text).into_galley_impl(
        ctx,
        &ctx.global_style(),
        wrapping,
        egui::FontSelection::Default,
        egui::Align::LEFT,
    );
    let rows: Vec<String> = galley.rows.iter().map(|r| r.text()).collect();
    rows.join("\n")
}

/// 内寸が `MIN_WINDOW_SIZE` を下回っているとき、広げる先の内寸を返す（egui 非依存）。
///
/// `with_min_inner_size` はウィンドウマネージャ任せで、外部からのプログラム的な
/// サイズ変更や永続化からの復元では守られない。そのとき毎フレーム呼んで補正する。
///
/// - 広げる方向のみ・不足している軸だけ補正する（足りている軸は現在値を維持）。
/// - 最小化・最大化・フルスクリーン中、内寸が不明なときは `None`。
/// - `last_requested_for` は「最後に補正を要求したときの観測内寸」。同じ観測内寸に
///   対しては再送しない。抑止できるのは「補正要求が無視されて同じ内寸が観測され続ける」
///   場合だけで、補正が効いて内寸が最小値以上に戻ればクリアされるため、その後に外部が
///   縮め直せば再び補正する（縮小のたびに 1 回ずつの往復。回数上限は設けていない）。
fn min_size_correction(
    inner: Option<[f32; 2]>,
    minimized: Option<bool>,
    maximized: Option<bool>,
    fullscreen: Option<bool>,
    last_requested_for: &mut Option<[f32; 2]>,
    min: [f32; 2],
) -> Option<[f32; 2]> {
    if minimized == Some(true) || maximized == Some(true) || fullscreen == Some(true) {
        return None;
    }
    let inner = inner?;
    let short = |cur: f32, lo: f32| cur < lo - MIN_SIZE_EPSILON;
    if !short(inner[0], min[0]) && !short(inner[1], min[1]) {
        *last_requested_for = None;
        return None;
    }
    if *last_requested_for == Some(inner) {
        return None;
    }
    *last_requested_for = Some(inner);
    Some([
        if short(inner[0], min[0]) {
            min[0]
        } else {
            inner[0]
        },
        if short(inner[1], min[1]) {
            min[1]
        } else {
            inner[1]
        },
    ])
}

/// 進捗バー（結果ツールバーの検索中表示）の幅。
///
/// 元は 300px で、件数テキストをバーに `.text()` として重ねて描画していた
/// （ダークモードで読めなくなる不具合の原因。詳細: `ARCHITECTURE.md` DP-UI-4）。
/// 件数をバー外の `Label` に分離した際、テキスト分の横幅が要らなくなったため
/// 160px に縮めた（不確定表示の `.animate(true)` バーも同じ値で揃える）。
pub(crate) const PROGRESS_BAR_WIDTH: f32 = 160.0;

/// スキップ一覧（ポップオーバー内）のスクロール領域の高さ上限。
/// ポップオーバーは Area でレイアウトを押さないので、結果テーブルの予算には影響しない。
pub(crate) const SKIPPED_LIST_MAX_HEIGHT: f32 = 240.0;

/// ☰ メニューの項目「条件を保存」のラベル。
///
/// メニューを開くテストがこの項目を引くため、UI とテストで共有する。テスト側に literal を
/// 書くと、文言変更でセレクタが黙って外れる（テストは緑のまま、検証対象を失う）。
pub(crate) const SAVE_CRITERIA_BUTTON: &str = "条件を保存";
/// 「非表示を除く」チェックボックスのラベル。`exclude_hidden` の実効範囲は Excel の
/// シート・行・列に限らない（形式ごとの範囲は `docs/PARSERS.md` の対応表が正典）。
pub(crate) const EXCLUDE_HIDDEN_LABEL: &str = "非表示シート・スライド・隠し文字を除く";

/// バックグラウンドスレッドから UI への通知型
#[derive(Debug)]
pub(crate) enum CsvResult {
    /// CSV保存成功 → トースト（緑）
    CsvSuccess(String),
    /// CSV保存エラー → トースト（赤・永続）
    CsvError(String),
    /// 条件保存の結果メッセージ → status_message
    SessionMsg(String),
    /// ファイル・フォルダを開けなかった → トースト（赤・時間で消える）
    OpenError(String),
}

/// 開く処理のスレッドが、失敗を UI に送るための送信側。
pub(crate) type CsvSender = egui_inbox::UiInboxSender<CsvResult>;

/// 「結果を保存」で書き出す値。保存ダイアログを別スレッドで開く前に複製する。
struct SaveData {
    /// 開いた時点の結果（中身は共有し、複製しない）
    results: SharedResults,
    /// 保存する行の `results` での番号（保存する順）
    rows: Vec<usize>,
    skipped: Vec<(String, String)>,
    /// 結果を出した検索のフォルダと条件（フォーム欄の今の値ではない）
    search_folder: PathBuf,
    criteria: office_grep::session::FormState,
}

impl SaveData {
    /// 保存画面で選んだ `selected` を基準に保存し、通知する内容を返す。
    /// `confirm` は既存ファイルを置き換え・削除する前に呼び、`false` なら何もせず `None` を返す。
    fn save(&self, selected: &Path, confirm: impl FnOnce(&str) -> bool) -> Option<CsvResult> {
        use office_grep::result::{
            existing_conflicts, overwrite_message, reject_link_targets, save_results, save_targets,
        };
        let targets = save_targets(selected);
        let failed = |e: std::io::Error| Some(CsvResult::CsvError(format!("⚠ 保存エラー: {}", e)));
        if let Err(e) = reject_link_targets(selected, &targets) {
            return failed(e);
        }
        let conflicts = existing_conflicts(selected, &targets);
        if !conflicts.is_empty()
            && !confirm(&overwrite_message(&conflicts, &targets, self.skipped.len()))
        {
            return None;
        }
        if let Err(e) = save_results(
            &targets,
            self.rows.iter().map(|&i| &self.results[i]),
            &self.skipped,
            &self.search_folder,
            &self.criteria,
        ) {
            return failed(e);
        }
        let path = targets.results_csv.display();
        let msg = if self.skipped.is_empty() {
            format!("保存完了 — {}件\n保存先: {}", self.rows.len(), path)
        } else {
            format!(
                "保存完了 — 結果 {}件、スキップ {}件\n保存先: {}",
                self.rows.len(),
                self.skipped.len(),
                path
            )
        };
        Some(CsvResult::CsvSuccess(msg))
    }
}

/// 置き換え・削除の確認ダイアログを出し、「はい」なら `true` を返す。
/// Enter の連打で削除まで進まないよう、既定のボタンは「いいえ」にする。
/// `rfd::MessageDialog` は既定のボタンを選べないので、`MessageBoxW` を直接呼ぶ。
fn confirm_overwrite(message: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
    };
    let to_wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let text = to_wide(message);
    let title = to_wide("検索結果を保存");
    // SAFETY: どちらの文字列も NUL で終わり、呼び出しが終わるまで有効。親ウィンドウの NULL は許されている。
    let pressed = unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    };
    pressed == IDYES
}

/// スキップ一覧（ポップオーバー）のタブ選択
#[derive(PartialEq, Clone, Copy)]
pub(crate) enum SkippedTab {
    Errors,
    NotTarget,
}

/// 対象外タブの、理由ごとのまとまりと表示行。
pub(crate) struct NotTargetList {
    /// 作った時点の件数
    len: usize,
    pub(crate) groups: Vec<ReasonGroup>,
    pub(crate) rows: Vec<SkippedRow>,
}

/// 対象外・スキップの一覧の並べ替えと表示行のキャッシュ。件数か開閉が変わったときだけ作り直し、
/// 新しい検索で消す（DP-UI-15・DP-UI-16）。
#[derive(Default)]
pub(crate) struct SkippedCache {
    /// エラータブ: (作った時点の件数, パス順の添字)
    errors: Option<(usize, Vec<usize>)>,
    not_target: Option<NotTargetList>,
    /// 開いている理由。`None` は初期状態を決める前
    open: Option<HashSet<String>>,
}

impl SkippedCache {
    pub(crate) fn error_order(&mut self, items: &[(String, String)]) -> &[usize] {
        if self.errors.as_ref().is_some_and(|(n, _)| *n != items.len()) {
            self.errors = None;
        }
        &self
            .errors
            .get_or_insert_with(|| (items.len(), path_order(items)))
            .1
    }

    pub(crate) fn not_target_list(&mut self, items: &[(String, String)]) -> &NotTargetList {
        if self
            .not_target
            .as_ref()
            .is_some_and(|l| l.len != items.len())
        {
            self.not_target = None;
        }
        let open = &mut self.open;
        self.not_target.get_or_insert_with(|| {
            let groups = group_by_reason(items);
            // 理由が 1 種類だけなら、開いておく
            let open = open.get_or_insert_with(|| match groups.as_slice() {
                [only] => HashSet::from([only.reason.clone()]),
                _ => HashSet::new(),
            });
            let rows = skipped_rows(&groups, open);
            NotTargetList {
                len: items.len(),
                groups,
                rows,
            }
        })
    }

    /// `group` 番目の理由の開閉を切り替えて、表示行を作り直す。
    pub(crate) fn toggle(&mut self, group: usize) {
        let (Some(list), Some(open)) = (&mut self.not_target, &mut self.open) else {
            return;
        };
        let Some(g) = list.groups.get(group) else {
            return;
        };
        if !open.remove(&g.reason) {
            open.insert(g.reason.clone());
        }
        list.rows = skipped_rows(&list.groups, open);
    }
}

/// 結果の表示形式。トグルは状態だけを変える（検索中の描画は T8 が一覧に固定する）。
#[derive(PartialEq, Eq, Clone, Copy, Debug, Default)]
pub(crate) enum ViewMode {
    /// ファイル別グループ表示（既定）
    #[default]
    Grouped,
    /// 一覧表示
    List,
}

/// 表示順キャッシュ第3段（グループ行）のキー。
///
/// `Sorted` の並びは並べ替え列に依存しない（Folder・昇順に固定）ので、`sort` は `Arrival`
/// （第2段の順序を使う）のときだけ入れる。`Sorted` で入れると、一覧での列ソートの変更が
/// 無関係な再構築を起こす。
#[derive(Clone, PartialEq, Eq, Debug)]
struct GroupCacheKey {
    result_len: usize,
    filter: String,
    sort: Option<SortOrderKey>,
    collapsed_rev: u64,
    order: GroupOrder,
}

/// ファイル別表示（`Sorted`）の絞り込み済み順序のキー。Folder・昇順の並びは件数だけに依存する。
#[derive(Clone, PartialEq, Eq, Debug)]
struct FolderFilterKey {
    result_len: usize,
    filter: String,
}

/// 検索結果から作る、表示順・集計・詳細ペインの全文のキャッシュ（ランタイムのみ）。
///
/// どれも今の検索結果に対する値なので、`start_search` が丸ごと既定値に戻す。
/// 検索をまたいで残す値は、ここに入れない。
///
/// 表示順は二段構成。ソート順序は絞り込み文字列に依存しないため、両者を別のキーでキャッシュする。
/// 同居させると絞り込みボックスの打鍵ごとに全件ソートが走る（`ARCHITECTURE.md` DP-SORT-5）。
#[derive(Default)]
pub(crate) struct ViewCache {
    /// 第1段: ソート順序のキャッシュキー。
    /// `sort_column` は `AppState::sort_column` そのものではなく、
    /// 検索中は `None` になる実効値（`SortOrderKey` の doc 参照）。
    sort_key: Option<SortOrderKey>,
    /// 第1段: 全結果をソートした並び順（絞り込み前）
    sorted_order: Vec<usize>,
    /// 第2段: 絞り込みのキャッシュキー。`FilterOrderKey` が第1段のキーを構造として含むため、
    /// 「第2段キーは第1段キーの上位集合」という不変条件が型で保たれる。
    filter_key: Option<FilterOrderKey>,
    pub(crate) filtered_indices: Vec<usize>,
    pub(crate) drilldown_files: Vec<PathBuf>,
    /// ファイル別表示（`Sorted`）用: 全結果を Folder・昇順に並べた順序と、その作成時の件数。
    /// 件数が変わったとき（と検索完了時）にだけ作り直す。打鍵・▼/▶ では再ソートしない（DP-SORT-10）。
    folder_order_len: Option<usize>,
    folder_order: Vec<usize>,
    /// ファイル別表示（`Sorted`）用: 上の順序を絞り込んだもの（O(n) の走査で作る）。
    folder_filter_key: Option<FolderFilterKey>,
    folder_filtered: Vec<usize>,
    /// 第3段: グループ表示の行のキャッシュキー。
    /// グループ表示で描くときだけ計算する（一覧・検索中は `None`）。
    group_key: Option<GroupCacheKey>,
    /// 第3段: グループ表示の行。**読むのは描画時点の値だけ**（テーブルの行数もここから取る）。
    /// 更新は `refresh_view_order` の中でだけ行う（Task 5 の panic 修正と同じ原則）。
    pub(crate) rows: Vec<ResultRow>,
    /// 集計と、作った時点の（結果の件数, スキップの件数）。
    pub(crate) summary: Option<((usize, usize), Arc<SearchSummary>)>,
    /// 詳細ペインの全文（選択行の番号ごと）。
    pub(crate) full_text: Option<crate::detail_pane::FullTextCache>,
}

/// 詳細条件の入力欄の不正な値を、ステータスバーに出す警告にする。なければ `None`。
///
/// `build_criteria` は不正な値を既定値に倒す（セッション復元などで使う）ので、
/// 検索開始時の入力検証はここで別に行う。トリムして空の欄は「制限なし・既定値」で許可する。
fn advanced_value_error(form: &office_grep::session::FormState) -> Option<String> {
    use office_grep::app_logic::{parse_naive_date, truncate_for_display};
    for value in [&form.modified_after_str, &form.modified_before_str] {
        let v = value.trim();
        if !v.is_empty() && parse_naive_date(v).is_none() {
            return Some(format!(
                "⚠ 更新日時は YYYY-MM-DD の形式で入力してください（入力: {}）",
                truncate_for_display(v)
            ));
        }
    }
    let v = form.max_file_size_mb_str.trim();
    if !v.is_empty() && v.parse::<u64>().is_err() {
        return Some(format!(
            "⚠ サイズ上限は 0 以上の整数（MB）で入力してください（入力: {}）",
            truncate_for_display(v)
        ));
    }
    let v = form.search_timeout_str.trim();
    if !v.is_empty() && v.parse::<u64>().is_err() {
        return Some(format!(
            "⚠ タイムアウトは 0 以上の整数（秒）で入力してください（入力: {}）",
            truncate_for_display(v)
        ));
    }
    None
}

/// 既定の「開く」処理（OS の関連付け）。
fn default_open_path(p: &std::path::Path, sender: CsvSender) {
    let p = p.to_path_buf();
    spawn_open(std::thread::Builder::new(), sender, move || {
        office_grep::shell_open::open_path(&p)
    });
}

/// 既定の Office の開き方（`OfficeOpener::open`）。
fn default_open_office(
    opener: &office_grep::office_opener::OfficeOpener,
    p: &std::path::Path,
    read_only: bool,
    sender: CsvSender,
) {
    let (opener, p) = (opener.clone(), p.to_path_buf());
    spawn_open(std::thread::Builder::new(), sender, move || {
        opener.open(&p, read_only)
    });
}

/// 開く処理を専用のスレッドで実行し、失敗は `sender` で UI に送る。
/// 警告画面などで戻らないときに UI を止めないため。
fn spawn_open(
    builder: std::thread::Builder,
    sender: CsvSender,
    open: impl FnOnce() -> Result<(), String> + Send + 'static,
) {
    let report = sender.clone();
    let spawned = builder.spawn(move || {
        if let Err(message) = open() {
            let _ = report.send(CsvResult::OpenError(message));
        }
    });
    if let Err(e) = spawned {
        let message = format!("開く処理を始められませんでした（{e}）");
        let _ = sender.send(CsvResult::OpenError(message));
    }
}

/// 入力エラーで警告色の枠を付ける欄。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InputErrorField {
    Folder,
    Pattern,
}

/// アプリの状態
pub struct AppState {
    // ─── フォームフィールド（永続化可能） ───
    pub form: office_grep::session::FormState,
    /// 直近に始めた検索の条件。`form` は検索後に変えられるので、結果と一緒に保存するのはこちら
    searched_form: office_grep::session::FormState,

    // ─── 検索コントローラ ───
    pub search: SearchController,

    // ─── エラー / ステータス ───
    pub(crate) regex_error: Option<String>,
    /// 検索開始の検証で弾かれた欄（枠を警告色にする）。その欄を編集するか検索が始まれば `None`。
    pub(crate) input_error: Option<InputErrorField>,

    // ─── IME 状態（日本語入力中に Enter で検索が起動しないよう）───
    pub(crate) ime: crate::widgets::ImeState,
    /// このフレーム / 直前のフレームに、マウスの押下かクリックでフォーカスを失った入力欄。
    pub(crate) field_left_by_click_this_frame: Option<egui::Id>,
    pub(crate) field_left_by_click_last_frame: Option<egui::Id>,

    // ─── スキップ一覧ポップオーバーのタブの記憶（開閉は egui が持つ）───
    pub(crate) skipped_tab: SkippedTab,
    /// 一覧の並べ替えと表示行。新しい検索で消す。
    pub(crate) skipped_cache: SkippedCache,

    // ─── 検索にかかった秒数（完了・中断の時点で確定。結果ツールバーの表示用）───
    pub(crate) search_elapsed_secs: Option<f64>,

    // ─── 表示制御 ───
    pub(crate) view_mode: ViewMode,
    pub(crate) result_filename_filter: String,

    // ─── ドリルダウン ───
    pub(crate) drilldown_files: Vec<PathBuf>,

    // ─── ソート状態 ───
    pub(crate) sort_column: Option<ResultColumn>,
    pub(crate) sort_ascending: bool,

    // ─── 表示順・集計・全文のキャッシュ（ランタイムのみ）───
    /// 新しい検索で、丸ごと既定値に戻す。
    pub(crate) view_cache: ViewCache,

    // ─── 行選択・折りたたみ（ランタイムのみ）───
    /// 折りたたんだグループの `file_path`。新しい検索でクリアする。
    pub(crate) collapsed: HashSet<String>,
    /// `collapsed` を変えるたびに増やす（第3段キャッシュのキー）。
    pub(crate) collapsed_rev: u64,
    /// 選択中のヒット（`results` のインデックス）。絞り込み・折りたたみで見えなくなっても保持し、
    /// 新しい検索でクリアする。
    pub(crate) selected: Option<usize>,
    /// フレームの先頭で文字入力欄にフォーカスがあったか。結果テーブルのキー操作の判定に使う
    /// （検索語欄は Enter を押したフレームのうちにフォーカスを手放すので、表の描画時点の
    /// `text_edit_focused()` だけでは、Enter が検索語欄と選択行の両方に効く）。
    pub(crate) text_edit_focused_at_frame_start: bool,
    /// ファイル・フォルダを開く処理（テストで差し替える）。
    pub(crate) open_path: fn(&std::path::Path, CsvSender),
    /// 検索スレッドが終わったときに、空いたメモリを OS へ返す処理。
    release_memory: fn(),
    /// Office ファイルを開く処理（テストで差し替える。引数は開く対象と read_only）。
    pub(crate) open_office:
        fn(&office_grep::office_opener::OfficeOpener, &std::path::Path, bool, CsvSender),

    // ─── ファイル保存通知 ───
    csv_inbox: egui_inbox::UiInbox<CsvResult>,
    pub(crate) toasts: egui_notify::Toasts,
    /// 保存エラーの通知を出してから、通知がすべて消えるまで `true`。
    error_toast_shown: bool,
    /// 最後に足した通知が、時間で消えるものなら `true`。
    latest_toast_is_timed: bool,
    /// 直近の通知がコピーの通知なら、コピーした文字列。
    last_copied: Option<String>,

    // ─── Office ファイルオープナー ───
    pub(crate) office_opener: office_grep::office_opener::OfficeOpener,

    // ─── ウィンドウ内寸の下限補正（ランタイム専用・永続化しない）───
    /// 最後に `InnerSize` 補正を要求したときの観測内寸。同じ内寸が観測され続ける間だけ
    /// 再送を抑える（補正成功でクリアされる。詳細は `min_size_correction`）。
    last_min_size_request: Option<[f32; 2]>,
    /// 最後に `MinInnerSize` を送ったときの pixels_per_point（zoom × native scale）（`None` は未送信＝初回フレームで必ず送る）。
    last_min_inner_size_ppp: Option<f32>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            form: office_grep::session::FormState::default(),
            searched_form: office_grep::session::FormState::default(),
            search: SearchController::new(),
            regex_error: None,
            input_error: None,
            ime: crate::widgets::ImeState::default(),
            field_left_by_click_this_frame: None,
            field_left_by_click_last_frame: None,
            skipped_tab: SkippedTab::Errors,
            skipped_cache: SkippedCache::default(),
            search_elapsed_secs: None,
            view_mode: ViewMode::default(),
            result_filename_filter: String::new(),
            drilldown_files: Vec::new(),
            sort_column: None,
            sort_ascending: true,
            view_cache: ViewCache::default(),
            collapsed: HashSet::new(),
            collapsed_rev: 0,
            selected: None,
            text_edit_focused_at_frame_start: false,
            open_path: default_open_path,
            release_memory: || {
                crate::memory::release_unused();
            },
            open_office: default_open_office,
            csv_inbox: egui_inbox::UiInbox::new(),
            // 右上は検索ボタン・参照・メニュー（狭い幅ではフォルダ欄も）を、右下は詳細ペイン下端の
            // 「ファイルを開く」「フォルダを開く」「場所をコピー」を隠すので、左下に出す。
            // ステータスバーより上に置く余白は、`draw_app` が毎フレーム設定する。
            toasts: egui_notify::Toasts::default().with_anchor(egui_notify::Anchor::BottomLeft),
            error_toast_shown: false,
            latest_toast_is_timed: false,
            last_copied: None,
            office_opener: office_grep::office_opener::OfficeOpener::new(),
            last_min_size_request: None,
            last_min_inner_size_ppp: None,
        }
    }
}

impl AppState {
    /// ファイル・フォルダを開く。
    pub(crate) fn launch_path(&self, path: &Path) {
        (self.open_path)(path, self.csv_inbox.sender());
    }

    /// Office ファイルを開く。
    pub(crate) fn launch_office(&self, path: &Path, read_only: bool) {
        (self.open_office)(
            &self.office_opener,
            path,
            read_only,
            self.csv_inbox.sender(),
        );
    }

    /// バックグラウンドチャネルを受信して状態を更新する（update() の冒頭で呼ぶ）
    fn poll_receiver(&mut self, ui: &egui::Ui) {
        // 検索メッセージ処理を SearchController に委譲。
        // キャンセルした検索の Done は後から届くので、完了の処理はしない
        let done = self.search.poll();
        if done {
            (self.release_memory)();
        }
        let completed = done && !self.search.was_cancelled();

        // Done 後の経過秒の確定と、ステータスメッセージの組み立て
        if completed {
            self.search_elapsed_secs = self
                .search
                .search_start_time
                .map(|t: std::time::Instant| t.elapsed().as_secs_f64());
        }
        // エラーのときは、エラーの文言を残して完了を知らせない
        if completed && !self.search.search_had_error {
            let skip_note = if self.search.skipped_files.is_empty() {
                String::new()
            } else {
                format!("（エラー {} 件）", self.search.skipped_files.len())
            };
            let elapsed = self
                .search_elapsed_secs
                .map(|secs| format!("（{secs:.1} 秒）"))
                .unwrap_or_default();
            // ステータスバーには件数を出さない（結果ツールバーと重複するため。D13）。
            let status = format!(
                "検索完了 — 処理 {} / {} ファイル{}{}",
                self.search.progress_done, self.search.progress_total, elapsed, skip_note
            );
            // トーストは件数を含める（ステータスバーとは別の文言）。
            let toast = format!(
                "検索完了: {} 件ヒット{}{}",
                self.search.results.len(),
                skip_note,
                elapsed
            );
            self.search.status_message = status;
            self.show_timed_toast(ui.ctx(), egui_notify::Toast::info, &toast, 4);
        }

        // CSV保存・条件保存の結果と、開く処理の失敗をUIに反映
        let messages: Vec<CsvResult> = self.csv_inbox.read(ui).collect();
        for result in messages {
            match result {
                CsvResult::CsvSuccess(msg) => {
                    self.show_timed_toast(ui.ctx(), egui_notify::Toast::success, &msg, 5);
                }
                CsvResult::CsvError(msg) => {
                    self.show_error_toast(ui.ctx(), &msg);
                }
                CsvResult::SessionMsg(msg) => {
                    self.search.status_message = msg;
                }
                // `show_error_toast` は表示中の保存エラーの通知を消すので使わない。
                CsvResult::OpenError(msg) => {
                    self.show_timed_toast(ui.ctx(), egui_notify::Toast::error, &msg, 8);
                }
            }
        }
    }

    /// 時間で消える通知を出す。前に出した時間で消える通知は閉じる（積み上がって結果や入力部を
    /// 隠さないように）。保存エラーの通知は残す。
    fn show_timed_toast(
        &mut self,
        ctx: &egui::Context,
        kind: fn(String) -> egui_notify::Toast,
        text: &str,
        secs: u64,
    ) {
        if self.has_timed_toast() {
            self.toasts.dismiss_latest_toast();
        }
        self.last_copied = None;
        let mut toast = kind(wrap_toast_text(ctx, text, TIMED_TOAST_MAX_ROWS));
        toast.duration(std::time::Duration::from_secs(secs));
        self.toasts.add(toast);
        self.latest_toast_is_timed = true;
    }

    /// 保存エラーの通知を出す。閉じるまで消えないので「❌」を付け（egui-notify の既定では付かない）、
    /// 省略もしない。
    fn show_error_toast(&mut self, ctx: &egui::Context, text: &str) {
        self.toasts.dismiss_all_toasts();
        self.last_copied = None;
        self.toasts
            .error(wrap_toast_text(ctx, text, usize::MAX))
            .closable(true)
            .duration(Option::<std::time::Duration>::None);
        self.error_toast_shown = true;
        self.latest_toast_is_timed = false;
    }

    /// 場所をコピーした通知を出す。同じ場所の通知が出ている間は足さない
    /// （Ctrl+C を押し続けると `Event::Copy` が繰り返し届くため）。
    pub(crate) fn show_copied_toast(&mut self, ctx: &egui::Context, copy: String) {
        if self.has_timed_toast() && self.last_copied.as_ref() == Some(&copy) {
            return;
        }
        let text = format!("コピーしました: {copy}");
        self.show_timed_toast(ctx, egui_notify::Toast::info, &text, 3);
        self.last_copied = Some(copy);
    }

    /// 時間で消える通知が出ているか（そのときは、いちばん新しい通知がそれにあたる）。
    /// 閉じかけの通知も件数に入るので、件数だけでは保存エラーを取り違える。
    /// 保存エラーを「❌」で閉じた後、通知がすべて消えるまでは、通知が 1 件なら `false` になる（1 件余分に積むだけで済む）。
    fn has_timed_toast(&self) -> bool {
        self.latest_toast_is_timed && self.toasts.len() > usize::from(self.error_toast_shown)
    }

    /// 結果ツールバーに表示すべきものがあるか。
    ///
    /// ツールバーは高さ固定（`TOOLBAR_HEIGHT`）の 1 行で、中身が空でも場所を取る。
    /// 縦が狭いときに結果テーブルをそのぶん圧迫するので、表示するものが何も無いときは
    /// パネルごと描かない。ドリルダウン中は「解除」がツールバーにしか無いので、
    /// 結果が 0 件でも描く（描かないと解除できなくなる）。
    pub(crate) fn has_progress_content(&self) -> bool {
        self.search.is_running()
            || self.search.progress_total > 0
            || !self.search.results.is_empty()
            || !self.search.skipped_files.is_empty()
            || !self.search.not_target_files.is_empty()
            || !self.drilldown_files.is_empty()
    }

    /// 実行中の検索を中断し、ステータスバーに中断の文言を出す（Esc とキャンセルボタン共通）。
    pub(crate) fn cancel_search(&mut self) {
        let total = self.search.result_count();
        let elapsed = self
            .search
            .search_start_time
            .map(|t: std::time::Instant| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        self.search.cancel();
        self.search_elapsed_secs = Some(elapsed);
        self.search.status_message = cancel_message(total, elapsed);
    }

    /// 絞り込み中のファイルだけを対象に、すぐ再検索する（旧ドリルダウン、spec §1.4 P1）。
    pub(crate) fn start_drilldown_search(&mut self) {
        // `start_search` は `drilldown_files` を見て検索フォルダを決めるので、先に入れ替える
        let previous = std::mem::replace(
            &mut self.drilldown_files,
            self.view_cache.drilldown_files.clone(),
        );
        if !self.start_search() {
            // 断られたら前回の結果が残るので、限定の対象も戻す
            self.drilldown_files = previous;
        }
    }

    /// 検索フォルダの問題を画面に出して `false` を返す。再検索のフォルダ（`reused`）は欄の値と
    /// 違うことがあるので、欄に枠を付けず、文言にフォルダを入れる。
    fn refuse_folder(&mut self, folder: &Path, reused: bool, message: &str) -> bool {
        self.input_error = (!reused).then_some(InputErrorField::Folder);
        self.search.status_message = if reused {
            format!("{message}（再検索の対象: {}）", folder.display())
        } else {
            message.to_string()
        };
        false
    }

    /// 検索を始めたら `true`。入力の検証で止まったら、理由を画面に出して `false`。
    pub(crate) fn start_search(&mut self) -> bool {
        // バリデーション
        // G-1: UNC パス拒否（SMB 認証による NTLM ハッシュ漏洩防止）
        // Windows では \\server\share も //server/share も UNC パスとして有効
        // 再検索は、欄を書き換えていても、結果を出した検索のフォルダを基準にする
        // （別のフォルダを基準にすると、リンクの検査の対象が変わる）
        let reuses_results_folder =
            !self.drilldown_files.is_empty() && !self.search.search_folder().as_os_str().is_empty();
        let requested = if reuses_results_folder {
            self.search.search_folder().to_path_buf()
        } else {
            PathBuf::from(self.form.folder_path.trim())
        };
        // 正規化した後にも調べる（カレントが UNC の場合）。以後は正規化後のパスを使う
        // （`C:\work.` のまま検索すると、結果のファイルを開けない）。正規化できない入力
        // （空欄など）はそのまま使い、下の `is_dir` で断る。
        let is_unc = office_grep::app_logic::is_unc_path;
        let folder = std::path::absolute(&requested).unwrap_or_else(|_| requested.clone());
        if is_unc(&requested.to_string_lossy()) || is_unc(&folder.to_string_lossy()) {
            return self.refuse_folder(
                &folder,
                reuses_results_folder,
                "⚠ UNC パス（\\\\server\\share）は対象外です",
            );
        }
        // 使えない文字のうち `:` はストリーム名の指定になり、リンクの検査を通り抜ける
        if office_grep::folder_check::has_forbidden_name(&folder) {
            return self.refuse_folder(
                &folder,
                reuses_results_folder,
                "⚠ 検索フォルダに、フォルダ名に使えない文字（< > : \" | ? *）があります",
            );
        }
        // 調べる側と開く側で別の名前にならないようにする（最後の要素の `.` は正規化で落ちる）
        if office_grep::folder_check::has_dot_or_space_suffix(&folder) {
            return self.refuse_folder(
                &folder,
                reuses_results_folder,
                "⚠ 末尾が「.」か空白の名前を含むフォルダは検索できません",
            );
        }
        // `is_dir` はリンクをたどって接続するので、行き先の検査を先にする（S-9）
        if office_grep::folder_check::leads_to_network(&folder) {
            return self.refuse_folder(
                &folder,
                reuses_results_folder,
                "⚠ 検索フォルダのリンクの行き先がネットワーク上か、確認できないため、検索できません",
            );
        }
        if !folder.is_dir() {
            return self.refuse_folder(&folder, reuses_results_folder, "⚠ フォルダが存在しません");
        }
        if self.form.search_pattern.trim().is_empty() {
            self.input_error = Some(InputErrorField::Pattern);
            self.regex_error = None;
            self.search.status_message = "⚠ 検索パターンを入力してください".to_string();
            return false;
        }
        let actual_pattern = self.form.search_pattern.clone(); // 生入力をそのまま格納（前後スペースも保持）
        // 長さか語数の上限を超える条件は、正規表現を作る前に断り、前回の結果を残す
        if let Err(e) = office_grep::searcher::check_pattern_limits(
            &actual_pattern,
            self.form.exclude_pattern.trim(),
            self.form.file_not_contains.trim(),
            self.form.use_regex,
        )
        .and_then(|()| {
            office_grep::searcher::check_filter_lengths([
                self.form.filename_filter.trim(),
                self.form.exclude_filter.trim(),
                self.form.exclude_folder_pattern.trim(),
                self.form.file_not_contains.trim(),
            ])
        }) {
            self.input_error = None;
            self.regex_error = None;
            self.search.status_message = format!("⚠ {e}");
            return false;
        }
        // A2（複数キーワード一括検索）: 語ごとに個別検証する（非正規表現モードは
        // `;` 区切りの語ごと、正規表現モードは入力全体が1語。DP-SEARCH-1）。
        // 語ごとの構文エラーはここで拾う。結合後にしか分からないコンパイル後サイズ上限
        // 〈`docs/SECURITY.md` S-4〉は検索側で報告する（`docs/KNOWN_LIMITATIONS.md` 参照）。
        let terms = office_grep::matcher::split_search_terms(&actual_pattern, self.form.use_regex);
        if terms.is_empty() {
            self.input_error = Some(InputErrorField::Pattern);
            self.regex_error = None;
            self.search.status_message = "⚠ 検索パターンを入力してください".to_string();
            return false;
        }
        // フォルダとパターンの空検証はここまでで通った（正規表現エラーは別の帯で示す）。
        self.input_error = None;
        for term in &terms {
            if let Err(e) = office_grep::matcher::build_pattern(
                term,
                self.form.use_regex, // 追加
                self.form.case_sensitive,
                !self.form.distinguish_width,
            ) {
                self.regex_error = Some(format!("無効な正規表現: {}", e));
                return false;
            }
        }
        self.regex_error = None;

        // 詳細条件の不正な値は、黙って既定値（制限なし・50 MB・60 秒）に倒さず
        // 検索を始めずに知らせる。空（トリム後）は「制限なし・既定値」として許可する。
        if let Some(message) = advanced_value_error(&self.form) {
            self.search.status_message = message;
            return false;
        }

        let actual_exclude = self.form.exclude_pattern.trim().to_string(); // 生入力をそのまま格納

        // SearchController のリセット
        self.search.reset();
        self.view_cache = ViewCache::default();
        self.skipped_cache = SkippedCache::default();
        self.collapsed.clear();
        self.collapsed_rev += 1;
        self.selected = None;
        self.search_elapsed_secs = None;
        self.result_filename_filter.clear();
        // SearchCriteria を組み立てて検索開始
        let mut criteria = build_criteria(
            &self.form,
            actual_pattern,
            actual_exclude,
            self.drilldown_files.clone(),
        );
        criteria.folder_path = folder;
        let mut searched_form = self.to_session();
        if reuses_results_folder {
            searched_form.folder_path = std::mem::take(&mut self.searched_form.folder_path);
        }
        self.searched_form = searched_form;
        self.search.start(criteria);
        true
    }

    /// 結果に含まれる全ファイルのグループを折りたたむ（絞り込みで見えていないファイルも含む）。
    /// `selected` は変えない（DP-UI-6）。全件ソートは走らない（`collapsed_rev` を進めるだけ）。
    pub(crate) fn collapse_all_groups(&mut self) {
        self.collapsed = self
            .search
            .results
            .iter()
            .map(|r| r.file_path.clone())
            .collect();
        self.collapsed_rev += 1;
    }

    /// 折りたたんだグループをすべて展開する。`selected` は変えない。
    pub(crate) fn expand_all_groups(&mut self) {
        self.collapsed.clear();
        self.collapsed_rev += 1;
    }

    /// 表示順キャッシュ（並べ替え → 絞り込み → ドリルダウン対象）を最新化する。
    ///
    /// **描画より前に呼ぶこと（フレームの先頭で 1 回。`results_view::show` も、ツールバーによる表示の切り替えを拾うため描画直前にもう一度呼ぶ。キーが同じなら何もしない）。** 以前はこの計算が
    /// `show_results_table()`（現 `results_view::show`） の中にあったため、`save_results_dialog()` /
    /// 「保存 (N 件)」ボタンなど他の読み手が「今フレームで結果テーブルが描画された」
    /// ことに暗黙依存していた。`show_results_table()` は結果が空なら早期 return するので、
    /// その経路を通ったフレームでは古い（または空の）キャッシュが読まれる。
    pub(crate) fn refresh_view_order(&mut self) {
        // 検索中は並べ替えを保留する。
        //
        // `results` は検索中ほぼ毎フレーム増えるため `results.len()` が変わり続け、
        // ソートすると O(n log n) が毎フレーム走る（全体では O(n² log n)）。
        // 10万件では 1 フレーム約 312ms ≒ 3fps まで落ちる（実測: `docs/PERFORMANCE.md`）。
        // 検索中の並びはどのみち毎フレーム変わって読めないので、完了後に一度だけ並べ替える。
        let sort_key = SortOrderKey {
            result_len: self.search.results.len(),
            sort_column: if self.search.is_running() {
                None
            } else {
                self.sort_column
            },
            ascending: self.sort_ascending,
        };

        // 第1段: ソート順序（絞り込み文字列に依存しないので、打鍵では再計算しない）
        if self.view_cache.sort_key != Some(sort_key) {
            self.view_cache.sorted_order = compute_sorted_order(&self.search.results, &sort_key);
            self.view_cache.sort_key = Some(sort_key);
        }

        // 第2段: 結果のファイル名絞り込みフィルタ（dirty flag キャッシュ）
        // ソート済み順序を走査するだけなので、全順序が保たれる
        // （回帰テスト: src/app_logic.rs の
        //   filtering_a_sorted_list_equals_sorting_the_filtered_list）
        let filter_key = FilterOrderKey {
            sort: sort_key,
            filter: self.result_filename_filter.clone(),
        };
        if self.view_cache.filter_key.as_ref() != Some(&filter_key) {
            self.view_cache.filtered_indices = filter_sorted_order(
                &self.search.results,
                &self.view_cache.sorted_order,
                &filter_key.filter,
            );
            self.view_cache.drilldown_files =
                drilldown_files(&self.search.results, &self.view_cache.filtered_indices);
            self.view_cache.filter_key = Some(filter_key);
        }

        // 第3段: グループ表示の行。グループ表示で描くときだけ計算する。
        match crate::results_view::effective_view(self) {
            crate::results_view::Effective::Grouped(order) => {
                let result_len = self.search.results.len();
                let key = GroupCacheKey {
                    result_len,
                    filter: self.result_filename_filter.clone(),
                    sort: match order {
                        GroupOrder::Sorted => None,
                        GroupOrder::Arrival => Some(sort_key),
                    },
                    collapsed_rev: self.collapsed_rev,
                    order,
                };
                if self.view_cache.group_key.as_ref() != Some(&key) {
                    // 並びの元になる順序。Sorted は Folder・昇順の全件ソートを件数が変わるまで使い回し、
                    // 打鍵では絞り込むだけ、▼/▶ では束ね直すだけにする（どちらもソートなし）。
                    let ordered: &[usize] = match order {
                        GroupOrder::Arrival => &self.view_cache.filtered_indices,
                        GroupOrder::Sorted => {
                            if self.view_cache.folder_order_len != Some(result_len) {
                                self.view_cache.folder_order =
                                    compute_folder_order(&self.search.results);
                                self.view_cache.folder_order_len = Some(result_len);
                                self.view_cache.folder_filter_key = None;
                            }
                            let fkey = FolderFilterKey {
                                result_len,
                                filter: self.result_filename_filter.clone(),
                            };
                            if self.view_cache.folder_filter_key.as_ref() != Some(&fkey) {
                                self.view_cache.folder_filtered = filter_sorted_order(
                                    &self.search.results,
                                    &self.view_cache.folder_order,
                                    &fkey.filter,
                                );
                                self.view_cache.folder_filter_key = Some(fkey);
                            }
                            &self.view_cache.folder_filtered
                        }
                    };
                    self.view_cache.rows =
                        bundle_grouped_rows(&self.search.results, ordered, &self.collapsed);
                    self.view_cache.group_key = Some(key);
                }
            }
            crate::results_view::Effective::List => {
                self.view_cache.group_key = None;
                self.view_cache.rows = Vec::new();
            }
        }
    }

    /// 結果の集計。結果かスキップの件数が変わったときだけ計算し直す。
    pub(crate) fn summary(&mut self) -> Arc<SearchSummary> {
        let key = (self.search.results.len(), self.search.skipped_files.len());
        if let Some((cached_key, summary)) = &self.view_cache.summary
            && *cached_key == key
        {
            return summary.clone();
        }
        let summary = Arc::new(self.search.summary());
        self.view_cache.summary = Some((key, summary.clone()));
        summary
    }

    fn save_data(&self) -> SaveData {
        SaveData {
            results: self.search.results.clone(),
            rows: self.view_cache.filtered_indices.clone(),
            skipped: self.search.skipped_files.clone(),
            search_folder: self.search.search_folder().to_path_buf(),
            criteria: self.searched_form.clone(),
        }
    }

    /// 検索結果保存ダイアログを開く（絞り込み中は絞り込み結果のみ保存）
    pub(crate) fn save_results_dialog(&self) {
        let data = self.save_data();
        let default_name = format!(
            "OfficeGrep_結果_{}.csv",
            chrono::Local::now().format("%Y%m%d_%H%M")
        );
        let sender = self.csv_inbox.sender();

        std::thread::spawn(move || {
            let Some(selected) = rfd::FileDialog::new()
                .set_title("検索結果を保存")
                .add_filter("CSV", &["csv"])
                .set_file_name(&default_name)
                .save_file()
            else {
                return;
            };
            if let Some(notice) = data.save(&selected, confirm_overwrite) {
                let _ = sender.send(notice);
            }
        });
    }

    fn to_session(&self) -> office_grep::session::FormState {
        self.form.clone()
    }

    fn apply_session(&mut self, data: office_grep::session::FormState) {
        // 欄でフォルダを変えたときと同じく、ドリルダウンを解除する（D2）
        // 欄を書き換えて再検索した後は、欄と結果のフォルダが違うので、両方と比べる
        if self.form.folder_path != data.folder_path
            || self.searched_form.folder_path != data.folder_path
        {
            self.drilldown_files.clear();
        }
        self.form = data;
        // フォームを丸ごと置き換えるので、入力エラーの枠も解除する（D14）
        self.input_error = None;
        // use_regex=true で保存されたセッションの distinguish_width を強制補正
        // グレーアウトは UI レベルのロックのみで値を保護しないため、ここで担保する
        if self.form.use_regex {
            self.form.distinguish_width = true;
        }
        // Gap-2: max_search_threads を CPU 数上限にクランプ（JSON 経由の過大値防止）
        // unwrap_or は UI スライダー描画（app.rs:780 付近）の 8 と揃える
        let cpu_max = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(8);
        if self.form.max_search_threads > cpu_max {
            self.form.max_search_threads = cpu_max;
        }
    }

    pub(crate) fn save_session_dialog(&self) {
        let data = self.to_session();
        let timestamp = chrono::Local::now().format("%Y%m%d_%H%M").to_string();
        let default_name = format!("OfficeGrep_条件_{}.json", timestamp);
        let sender = self.csv_inbox.sender();
        std::thread::spawn(move || {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("検索条件を保存")
                .add_filter("JSON", &["json"])
                .set_file_name(&default_name)
                .save_file()
            {
                let msg = match office_grep::session::save_session(&data, &path) {
                    Ok(()) => format!("条件を保存しました: {}", path.display()),
                    Err(e) => format!("⚠ 条件保存エラー: {}", e),
                };
                let _ = sender.send(CsvResult::SessionMsg(msg));
            }
        });
    }

    pub(crate) fn load_session_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("検索条件を読み込み")
            .add_filter("JSON", &["json"])
            .pick_file()
        {
            self.apply_loaded_session(office_grep::session::load_session(&path));
        }
    }

    /// 読み込んだ結果を画面に反映する。失敗したときは状態欄の文言だけを変える。
    fn apply_loaded_session(&mut self, result: std::io::Result<office_grep::session::FormState>) {
        match result {
            Ok(data) => {
                let msg = office_grep::app_logic::session_loaded_message(&data);
                self.apply_session(data);
                self.search.status_message = msg;
            }
            Err(e) => {
                self.search.status_message = office_grep::app_logic::session_load_error_message(&e);
            }
        }
    }
}

/// 内寸が `MIN_WINDOW_SIZE` を下回っていれば `InnerSize` で広げるよう要求する（毎フレーム 1 回）。
///
/// `with_min_inner_size` が効かない経路（外部からのプログラム的リサイズ・永続化からの復元）の
/// 補正。判定は `min_size_correction`。追加のフレーム要求はしない。
fn enforce_min_window_size(ctx: &egui::Context, state: &mut AppState) {
    let (inner, minimized, maximized, fullscreen) = ctx.input(|i| {
        let v = i.viewport();
        (
            v.inner_rect.map(|r| [r.width(), r.height()]),
            v.minimized,
            v.maximized,
            v.fullscreen,
        )
    });
    // OS の下限（`with_min_inner_size`）は生成時の zoom で固定される。egui-winit は
    // `MinInnerSize` を「ポイント × 現在の pixels_per_point」で物理 px にし、winit は
    // それを Physical で保持して DPI 変化で換算し直さない。よって pixels_per_point
    // （= zoom × native scale）が変わるたび（初回フレームを含む）に送り直すと、
    // どの倍率・どのモニタでも 700×420 ポイントになる。
    // native scale の変化は raw input 経由で、同じ pass の `ctx.pixels_per_point()` に反映される。
    let ppp = ctx.pixels_per_point();
    let ppp_changed = state.last_min_inner_size_ppp != Some(ppp);
    if ppp_changed {
        state.last_min_inner_size_ppp = Some(ppp);
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(MIN_WINDOW_SIZE.into()));
        // ズーム変更の pass は `viewport().inner_rect` が旧倍率のポイントのままなのに、
        // `InnerSize` は新しい倍率で換算されて単位が混ざる。DPI 変化では単位は混ざらないが、
        // 判定を単純に保つため一律に補正を次フレームに回す（1 フレームの遅れで害はない）。
        return;
    }

    if let Some(size) = min_size_correction(
        inner,
        minimized,
        maximized,
        fullscreen,
        &mut state.last_min_size_request,
        MIN_WINDOW_SIZE,
    ) {
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size.into()));
    }
}

/// egui アプリ本体
pub struct OfficeGrepApp {
    state: AppState,
    ime_text_filter: ImeTextFilter,
}

impl OfficeGrepApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // フォント・配色は theme.rs が単一の真実源（コントラスト比はそこでテストしている）
        crate::theme::configure_context(&cc.egui_ctx);

        Self {
            state: AppState::default(),
            ime_text_filter: ImeTextFilter::default(),
        }
    }
}

/// アプリ 1 フレーム分の描画。
///
/// `eframe::Frame` に public コンストラクタが無いため、テストから駆動できるよう
/// `eframe::App` の実装から本体を分離している。`_frame` は元々未使用だった。
pub(crate) fn draw_app(ui: &mut egui::Ui, state: &mut AppState) {
    enforce_min_window_size(ui.ctx(), state);
    state.text_edit_focused_at_frame_start = ui.ctx().text_edit_focused();

    // バックグラウンドからの結果を受信
    state.poll_receiver(ui);

    // U-2: Escape キーで検索を中断
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) && state.search.is_running() {
        state.cancel_search();
    }

    // 表示順キャッシュを「描画より前」かつ「検索状態を変えうる処理より後」に更新する（`results_view::show` も、ここより後に描かれるツールバーの操作を拾うため描画直前にもう一度呼ぶ。キーが同じなら何もしない）。
    //
    // - 描画より前: 「保存 (N 件)」ボタン（入力パネル）は CentralPanel の結果テーブルより
    //   先に描画されるため、テーブル側で計算していると1フレーム古い値を読む。
    // - Escape 中断より後: `cancel()` が `is_running()` を即座に false にするので、
    //   ここより前で計算すると「並べ替え保留」のまま1フレーム古い並びが残る。
    //   検索の正常完了は `poll_receiver` が先行するので元から影響しない。
    state.refresh_view_order();

    // IME コンポジション追跡（日本語入力の確定前に Enter で検索が起動しないよう）
    //
    // 【重要】Commit イベントと Enter キーは同一フレームに届く。
    // Commit で `ime.composing` を false にするだけでは同フレームの Enter を捕捉できないため、
    // 「今フレームで確定した」フラグを別途持ち、次フレームの先頭でリセットする。
    state.ime.committed_this_frame = false;
    // 押下かクリックでフォーカスを失った欄の記録（`handle_input_field_enter`）。`lost_focus()` は
    // 失った次のフレームまで真なので、直前フレームの記録も残す。
    state.field_left_by_click_last_frame = state.field_left_by_click_this_frame.take();
    ui.input(|i| {
        for event in &i.events {
            if let egui::Event::Ime(ime_event) = event {
                match ime_event {
                    // egui 0.36 で `Preedit` はタプル→構造体バリアントに変更（`text` フィールド化）。
                    // 空の preedit 文字列は IME が解除されたことを示す（egui 側のドキュメント通り）。
                    egui::ImeEvent::Preedit { text, .. } => {
                        state.ime.composing = !text.is_empty();
                    }
                    egui::ImeEvent::Commit(_) => {
                        state.ime.composing = false;
                        state.ime.committed_this_frame = true;
                    }
                    // egui 0.36 で追加（カーソル周辺テキストの削除要求）。
                    // 編集自体は egui の TextEdit 側が処理するため、ここではコンポジション状態の
                    // 追跡のみを目的として無視する。
                    egui::ImeEvent::DeleteSurrounding { .. } => {}
                    // egui 0.36 で "No longer used by egui" として非推奨化され、現行の
                    // egui-winit はもう発行しないが、enum が存続する限り exhaustive match のため残す。
                    // `Disabled` は非推奨だが到達したら安全側に倒し、元の解除処理を維持しておく
                    // （将来のバックエンドが発行しても composing フラグが残留しないようにする防御）。
                    #[allow(deprecated)]
                    egui::ImeEvent::Enabled => {}
                    #[allow(deprecated)]
                    egui::ImeEvent::Disabled => {
                        state.ime.composing = false;
                    }
                }
            }
        }
    });

    // 検索中と、キャンセル後に検索スレッドが終わるまでは再描画を継続（Done を受け取るため）
    if state.search.is_running() || state.search.is_awaiting_done() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }

    // ─── 上部パネル（入力部）───
    //
    // 内容の高さに追従させる（`min_size`・`max_size` を付けない）。高さはウィンドウに依存せず、
    // 最小ウィンドウでの予算は `input_panel::INPUT_PANEL_BUDGET` がテストで固定する。
    // 背の高い設定はチップのポップオーバー（Area）に出すので、パネルの高さには影響しない。
    egui::Panel::top("input_panel_v2").show(ui, |ui| {
        ui.add_space(4.0);
        crate::input_panel::show(ui, state);
    });

    // ─── 結果ツールバー（表示するものがあるときだけ）───
    //
    // 高さは `TOOLBAR_HEIGHT` に固定。スキップ一覧はポップオーバー（Area）なので、
    // レイアウトを押さず、結果テーブルの予算を食わない。
    // ツールバーはテーブルより先に描かれるので、再検索・キャンセル・解除で結果やキャッシュが
    // 空になっても、テーブルは描画時点の状態を読む（古い長さで空のキャッシュを引かない）。
    if state.has_progress_content() {
        egui::Panel::top("results_toolbar")
            .exact_size(crate::results_toolbar::TOOLBAR_HEIGHT)
            .show(ui, |ui| crate::results_toolbar::show(ui, state));
    }

    // ─── ステータスバー（下部）───
    let status_rect = egui::Panel::bottom("status_bar").show(ui, |ui| {
        ui.separator();
        ui.horizontal(|ui| {
            let msg = &state.search.status_message;
            if msg.starts_with('⚠') {
                ui.colored_label(ui.visuals().warn_fg_color, msg);
            } else {
                ui.label(msg);
            }
        });
    });
    let status_rect = status_rect.response.rect;

    // ─── 詳細ペイン（右）───
    //
    // 判定はウィンドウ内寸の幅（`content_rect`）。`ui.available_width()` はルートの余白ぶん
    // 小さくなり、境界（1000）の判定が崩れる。パネルの直下に ScrollArea は置かない
    // （`detail_pane::show` が見出し行の下に置く）。ステータスバーの後、CentralPanel の前。
    if ui.ctx().content_rect().width() >= crate::detail_pane::DETAIL_PANE_MIN_WINDOW_WIDTH {
        egui::Panel::right("detail_pane")
            .default_size(crate::detail_pane::DETAIL_PANE_WIDTH)
            .resizable(true)
            .size_range(
                crate::detail_pane::DETAIL_PANE_MIN_WIDTH
                    ..=crate::detail_pane::DETAIL_PANE_MAX_WIDTH,
            )
            .show(ui, |ui| crate::detail_pane::show(ui, state));
    }

    // ─── 結果テーブル（中央） ───
    egui::CentralPanel::default().show(ui, |ui| {
        crate::results_view::show(ui, state);
    });

    // ─── トースト通知 ───
    // 余白はウィンドウの端からの距離。ステータスバーの高さは文字サイズや文言で変わるので実測する。
    let margin = egui::vec2(
        status_rect.left() + TOAST_GAP,
        ui.ctx().content_rect().bottom() - status_rect.top() + TOAST_GAP,
    );
    state.toasts = std::mem::take(&mut state.toasts).with_margin(margin);
    state.toasts.show(ui.ctx());
    if state.toasts.is_empty() {
        state.error_toast_shown = false;
    }
}

impl eframe::App for OfficeGrepApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let focused = ctx.memory(|m| m.focused());
        drop_text_during_ime_composition(&mut raw_input.events, &mut self.ime_text_filter, focused);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        draw_app(ui, &mut self.state);
    }
}

/// `drop_text_during_ime_composition` がフレームをまたいで持つ状態。
/// `AppState::ime`（`draw_app` 内で更新）とは独立で、`raw_input_hook` だけが触る。
#[derive(Default)]
pub(crate) struct ImeTextFilter {
    composing: bool,
    /// 変換開始時にフォーカスのあった欄（`ctx.memory().focused()`＝直前フレームの値）。
    focus_at_start: Option<egui::Id>,
}

/// IME 変換中に二重に届く `Event::Text` を取り除く。
///
/// 非力な機で変換開始直後に次のキーを打つと、そのキーが IME の Preedit に入ると同時に
/// `Text` としても届く。egui-winit は `VK_PROCESSKEY` のキーを除外するが、この瞬間は
/// 印が付かずすり抜ける。`TextEdit` は `Text` で preedit の範囲を消してから挿入するので、
/// 表示が崩れる（実機ログで確認）。日本語 IME は変換中の文字キーをすべて受けるため、
/// 変換中に届く `Text` は二重入力とみなして捨てる。`Text` 以外のイベントは消さず、順序も変えない。
///
/// 変換中フラグの残留（別の欄をクリックした後に英字がすべて捨てられる事故）を防ぐため、
/// バッチの先頭で `focused` が変換開始時と違っていれば解除する。
pub(crate) fn drop_text_during_ime_composition(
    events: &mut Vec<egui::Event>,
    state: &mut ImeTextFilter,
    focused: Option<egui::Id>,
) {
    if state.composing && state.focus_at_start != focused {
        state.composing = false;
    }
    events.retain(|event| match event {
        egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
            if text.is_empty() {
                state.composing = false;
            } else if !state.composing {
                state.composing = true;
                state.focus_at_start = focused;
            }
            true
        }
        egui::Event::Ime(egui::ImeEvent::Commit(_)) => {
            state.composing = false;
            true
        }
        // 非推奨だが、将来のバックエンドが発行しても変換中フラグが残留しないための防御。
        #[allow(deprecated)]
        egui::Event::Ime(egui::ImeEvent::Disabled) => {
            state.composing = false;
            true
        }
        egui::Event::WindowFocused(false) => {
            state.composing = false;
            true
        }
        egui::Event::Text(_) => !state.composing,
        _ => true,
    });
}

// ─── ユーティリティ ───

/// テキスト入力フィールドの IME + Enter 検索起動ロジック。
/// IME 確定直後は Enter を無視し、フォーカスを維持する。
/// マウスクリックでフォーカスが外れた場合はフォーカス保護を行わない（`left_by_click` ガード）。
/// 確定でも変換中でもない場合にのみ Enter で検索を開始する。
/// 入力エラーで検索が始まらなければ、すぐ直せるように Enter を押した欄へフォーカスを戻す
/// （クリックで離れた欄は除く）。
pub(crate) fn handle_input_field_enter(ui: &Ui, response: &egui::Response, state: &mut AppState) {
    if !response.lost_focus() {
        return;
    }
    // egui 0.36 では、空白やボタンのクリックで欄のフォーカスが外れるのはクリック成立（解放）の
    // フレーム（既定の `SurrenderFocusOn::Clicks`）、別のテキスト欄へ移るときは押下のフレーム。
    // `lost_focus()` はその次のフレームまで真なので、失ったフレームに押下かクリックがあった欄を
    // 記録し、次のフレームでも見る。
    // 「直近のクリック」だけで判定してはならない: 欄の中や別の欄のクリックの次フレームに Enter で
    // 失った `lost_focus()` を、マウスで離れたと取り違える。仕組みは ARCHITECTURE.md「IME 制御」。
    if ui.input(|i| i.pointer.any_pressed() || i.pointer.any_click()) {
        state.field_left_by_click_this_frame = Some(response.id);
    }
    let left_by_click = [
        state.field_left_by_click_this_frame,
        state.field_left_by_click_last_frame,
    ]
    .contains(&Some(response.id));
    // IME 確定直後のフォーカス喪失を保護（lock_focus 漏れへのフォールバック）。
    // クリックで離れた欄は引き戻さないが、このフレームの Enter はその欄のものではない
    // （離れた次のフレームも `lost_focus()` が真なので、移った先の欄の確定＋Enter がここに届く）。
    if state.ime.committed_this_frame {
        if !left_by_click {
            response.request_focus();
        }
        return;
    }
    if !state.ime.composing
        && !state.search.is_running()
        && ui.input(|i| i.key_pressed(egui::Key::Enter))
    {
        let started = state.start_search();
        if !started && !left_by_click {
            response.request_focus();
        }
    }
}

/// 対象外・スキップの一覧の行の高さと、表示の高さ（内容の高さと上限の小さいほう）。
/// 行が無いか、1 行も入らない予算しか無いときは `None`。
///
/// 本番では常に `SKIPPED_LIST_MAX_HEIGHT`（240）が渡るので、予算不足は起こらない。予算 0 でも
/// `show_rows` は 1 行ぶんに満たない高さを消費するため、描いても読めないだけになる。
fn skipped_list_metrics(ui: &Ui, rows: usize, max_height: f32) -> Option<(f32, f32)> {
    // `show_rows` に渡す行の高さと、実際に確保する行の高さを一致させる。ずれるとコンテンツ高が
    // スクロール位置によって揺れ、スクロールバーのつまみ寸法と最大オフセットが安定しない。
    // Body の行高だけだと、`interact_size.y` を下回って低く見積もる。
    let row_height = ui
        .text_style_height(&egui::TextStyle::Body)
        .max(ui.spacing().interact_size.y);
    if rows == 0 || max_height < row_height {
        return None;
    }
    // 高さは「内容の高さと上限の小さいほう」に**固定**する（上下限を同じ値で挟む）。
    // 可用領域に委ねると、パネルの高さが内容から決まる作りと噛み合って不動点にハマり、
    // 既定 `min_scrolled_size`（64px）の床でしか止まらない。修正前はこの床のせいで
    // `max_height(120.0)` が一度も効かず、ウィンドウをどれだけ広げても 64px 止まりだった
    // （詳細: `ARCHITECTURE.md`「永続化される UI 状態に注意」）。
    // 回帰テスト: `results_toolbar::tests::skipped_list_viewport_fits_every_row_under_the_cap`
    //
    // 内容高は `show_rows` の内部式と同じ `(row_height + item_spacing.y) * n - item_spacing.y`。
    // 行間を落とすと、上限に当たらない件数でも常にスクロールバーが出て最終行が切れる。
    let spacing = ui.spacing().item_spacing.y;
    let content_height = ((row_height + spacing) * rows as f32 - spacing).max(0.0);
    Some((row_height, content_height.min(max_height)))
}

/// 一覧のスクロール領域。高さは [`skipped_list_metrics`] の値に固定し、幅は使える幅いっぱいにする。
fn skipped_scroll_area(salt: &str, height: f32) -> egui::ScrollArea {
    egui::ScrollArea::vertical()
        .id_salt(salt)
        .max_height(height)
        .min_scrolled_height(height)
        .auto_shrink([false, true])
}

/// 一覧の 1 行の幅。右端に重ねて描かれるスクロールバーのぶんを空ける。
fn skipped_row_width(ui: &Ui) -> f32 {
    (ui.available_width() - ui.spacing().scroll.bar_width).max(0.0)
}

/// 行の中の `rect` に、切り詰めた 1 行の文字を置く。切れたときはホバーで全体が出る。
fn skipped_cell(ui: &mut Ui, rect: egui::Rect, text: &str) {
    let mut cell = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    cell.add(egui::Label::new(text).truncate());
}

/// 縞模様。絶対の行番号で決めるので、スクロールで縞が反転しない。
fn skipped_stripe(ui: &Ui, rect: egui::Rect, row: usize) {
    if row % 2 == 1 {
        ui.painter()
            .rect_filled(rect, 0.0, ui.visuals().faint_bg_color);
    }
}

/// エラータブの 2 列（パス・理由）の一覧。`order` はパス順の添字。
///
/// **`show_rows()` は行仮想化 API であり、見た目のための選択ではない。**
/// `ScrollArea::show()` + 全件ループに戻すと、レイアウトコストが件数に比例して
/// **毎フレーム**かかる（実測: 1千件 1.1ms / 1万件 12ms / 10万件 141ms ≒ 7fps）。
///
/// 2026-04-09 のコミットが「ソート・行選択・ヘッダーが不要だから `TableBuilder` は過剰」
/// という理由で `body.rows()`（= 仮想化 API）ごと素のループへ置き換え、この仮想化を
/// 意図せず失った経緯がある。TableBuilder が過剰という判断自体は妥当だったが、
/// `.rows()` が同時に仮想化 API でもある点が見落とされた。
/// 回帰テスト: `skipped_panel_tests::skipped_panel_errors_tab_is_virtualized`
pub(crate) fn show_skipped_list(
    ui: &mut Ui,
    items: &[(String, String)],
    order: &[usize],
    max_height: f32,
) {
    let Some((row_height, height)) = skipped_list_metrics(ui, order.len(), max_height) else {
        return;
    };
    skipped_scroll_area("skipped_errors", height).show_rows(
        ui,
        row_height,
        order.len(),
        |ui, range| {
            let width = skipped_row_width(ui);
            let gap = ui.spacing().item_spacing.x;
            let path_width = ((width - gap) / 2.0).floor().max(0.0);
            for row in range {
                let (path, reason) = &items[order[row]];
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, row_height), egui::Sense::hover());
                skipped_stripe(ui, rect, row);
                let (left, mut right) = rect.split_left_right_at_x(rect.left() + path_width);
                right.min.x = (right.min.x + gap).min(right.max.x);
                skipped_cell(ui, left, path);
                skipped_cell(ui, right, reason);
            }
        },
    );
}

/// 理由の見出し。行全体を押せて、Tab で移動して Enter / Space でも、支援技術からの
/// `Expand` / `Collapse` でも開閉できる。開閉を切り替えるなら `true`。
fn reason_header(
    ui: &mut Ui,
    rect: egui::Rect,
    reason: &str,
    count: usize,
    expanded: bool,
) -> bool {
    // 画面外の見出しも Tab の移動先にするので、id は並びや位置に依存させない
    let resp = ui.interact(
        rect,
        egui::Id::unique(("skipped_reason_header", reason)),
        egui::Sense::click(),
    );
    let text = format!("{reason}  {count} 件");
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::DisclosureTriangle, enabled, &text));
    ui.ctx()
        .accesskit_node_builder(resp.id, |node| node.set_expanded(expanded));
    if resp.gained_focus() && !ui.input(|i| i.pointer.any_pressed() || i.pointer.any_down()) {
        ui.scroll_to_rect(rect, None);
    }
    let toggled = resp.clicked() || expansion_requested(ui, &resp, expanded);
    if !ui.is_rect_visible(rect) {
        return toggled;
    }
    let visuals = *ui.style().interact(&resp);
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect(
            rect,
            visuals.corner_radius,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    let glyph = if expanded {
        crate::results_view::GLYPH_EXPANDED
    } else {
        crate::results_view::GLYPH_COLLAPSED
    };
    let galley = egui::WidgetText::from(egui::RichText::new(format!("{glyph} {text}")).strong())
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (rect.width() - 4.0).max(0.0),
            egui::TextStyle::Body,
        );
    let elided = galley.elided;
    let pos = egui::pos2(rect.left() + 2.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, visuals.text_color());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if elided {
        resp.on_hover_text(text);
    }
    toggled
}

/// 支援技術が、部品 `resp` の開閉状態を今の `expanded` から変えるように求めたか。
///
/// egui 0.37 は `Click` だけを `Response::clicked` に変え、`Expand` / `Collapse` は処理しない
/// （`ARCHITECTURE.md` DP-UI-17）。
fn expansion_requested(ui: &Ui, resp: &egui::Response, expanded: bool) -> bool {
    let action = if expanded {
        egui::accesskit::Action::Collapse
    } else {
        egui::accesskit::Action::Expand
    };
    resp.enabled() && ui.input(|i| i.has_accesskit_action_request(resp.id, action))
}

/// 対象外タブの一覧（理由の見出しと、開いた見出しの下のファイル）。開閉を切り替える見出しの
/// 理由の番号を返す。支援技術からの要求は、同じフレームに複数の見出しへ届くことがある。
///
/// ファイルの行は `show_rows` で仮想化する。見出しは理由の数だけなので、画面外のものも毎フレーム
/// 登録して Tab で移動できるようにする。
pub(crate) fn show_not_target_list(
    ui: &mut Ui,
    items: &[(String, String)],
    list: &NotTargetList,
    max_height: f32,
) -> Vec<usize> {
    let Some((row_height, height)) = skipped_list_metrics(ui, list.rows.len(), max_height) else {
        return Vec::new();
    };
    // 見出しの行番号。開いている理由のファイル数を足して求める（理由の数に比例）
    let mut headers = Vec::with_capacity(list.groups.len());
    let mut row = 0;
    for (group, g) in list.groups.iter().enumerate() {
        let expanded = matches!(
            list.rows.get(row),
            Some(SkippedRow::Header { expanded: true, .. })
        );
        headers.push((row, group, expanded));
        row += 1 + if expanded { g.indices.len() } else { 0 };
    }

    let mut toggled = Vec::new();
    skipped_scroll_area("skipped_not_target", height).show_rows(
        ui,
        row_height,
        list.rows.len(),
        |ui, range| {
            let width = skipped_row_width(ui);
            let indent = ui.spacing().indent;
            let pitch = row_height + ui.spacing().item_spacing.y;
            let origin = ui.max_rect().min;
            let rect_of = |row: usize| {
                let top = origin.y + (row as f32 - range.start as f32) * pitch;
                egui::Rect::from_min_size(egui::pos2(origin.x, top), egui::vec2(width, row_height))
            };
            let mut header = |ui: &mut Ui, &(row, group, expanded): &(usize, usize, bool)| {
                let g = &list.groups[group];
                if reason_header(ui, rect_of(row), &g.reason, g.indices.len(), expanded) {
                    toggled.push(group);
                }
            };
            // Tab の順が行の順になるように、表示範囲より前の見出しから順に登録する
            for h in headers.iter().filter(|h| h.0 < range.start) {
                header(ui, h);
            }
            for row in range.clone() {
                let rect = rect_of(row);
                ui.allocate_exact_size(egui::vec2(width, row_height), egui::Sense::hover());
                match list.rows[row] {
                    SkippedRow::Header { group, expanded } => header(ui, &(row, group, expanded)),
                    SkippedRow::File { index } => {
                        skipped_stripe(ui, rect, row);
                        let mut inner = rect;
                        inner.min.x = (inner.min.x + indent).min(inner.max.x);
                        skipped_cell(ui, inner, &items[index].0);
                    }
                }
            }
            for h in headers.iter().filter(|h| h.0 >= range.end) {
                header(ui, h);
            }
        },
    );
    toggled
}

/// 統計バー末尾に足す「語ごとのヒット」表示（A2 複数語検索）。
pub(crate) struct TermHitsNote {
    /// バーに出す 1 行の文言。
    pub(crate) text: String,
    /// ホバーで出す内訳（語一覧順、`語: N 件` を改行区切り）。
    pub(crate) tooltip: String,
    /// ヒット 0 件の語があるか（警告色で描く）。
    pub(crate) has_missing: bool,
}

/// `SearchSummary::term_hits` から統計バーの追加表示を組み立てる。空なら `None`。
pub(crate) fn term_hits_note(
    term_hits: &[(String, usize)],
    cancelled: bool,
) -> Option<TermHitsNote> {
    if term_hits.is_empty() {
        return None;
    }
    let missing = term_hits.iter().filter(|(_, n)| *n == 0).count();
    let mut text = if missing > 0 {
        format!("⚠ ヒットなし {missing} 語")
    } else {
        format!("✔ 全 {} 語ヒット", term_hits.len())
    };
    if cancelled {
        text.push_str("（中断）");
    }
    let mut lines: Vec<String> = Vec::new();
    if cancelled {
        lines.push("検索を中断したため、中断時点の件数です".to_string());
    }
    lines.extend(term_hits.iter().map(|(term, n)| format!("{term}: {n} 件")));
    let tooltip = lines.join("\n");
    Some(TermHitsNote {
        text,
        tooltip,
        has_missing: missing > 0,
    })
}

#[cfg(test)]
mod skipped_panel_tests {
    use super::*;

    /// ヘッドレス egui で1フレーム描画し、**レイアウトされたテキスト数**を返す。
    ///
    /// 図形数ではなくテキストレイアウト数を見るのは、`ScrollArea` が描画をクリップするため
    /// 図形数は仮想化の有無で変わらないから。行仮想化が効くのはレイアウト段階であり、
    /// そこを測らないと退行を検出できない。
    fn draw_panel_layout_count(item_count: usize, tab: SkippedTab) -> usize {
        let mut state = AppState::default();
        let items: Vec<(String, String)> = (0..item_count)
            .map(|i| (format!("C:/work/file{i}.png"), "対象外の拡張子".to_string()))
            .collect();
        match tab {
            SkippedTab::NotTarget => state.search.not_target_files = items,
            SkippedTab::Errors => state.search.skipped_files = items,
        }
        state.skipped_tab = tab;

        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        // egui 0.36: FullOutput を drop 時に textures_delta 未処理のまま捨てると panic するため
        // （epaint の Debug ビルド保護）、テスト用の使い捨て実行でも明示的に clear する。
        let mut output = ctx.run_ui(input, |ui| {
            // 上限を十分に大きく取り、スクロール領域が SKIPPED_LIST_MAX_HEIGHT
            // いっぱいまで使える状態（＝仮想化が効いていなければ galley が溢れる状態）にする

            crate::results_toolbar::show_skipped_contents(ui, &mut state, SKIPPED_LIST_MAX_HEIGHT);
        });
        output.textures_delta.clear();
        ctx.fonts(|f| f.num_galleys_in_cache())
    }

    /// スキップ一覧は行仮想化されていること。
    ///
    /// **この panel から `ScrollArea::show_rows` を外すとこのテストが落ちる。**
    /// 2026-04-09 のコミットは「ソート・行選択・ヘッダー不要なので TableBuilder は過剰」
    /// という理由で `body.rows()`（= 仮想化 API）ごと素のループに置き換え、
    /// 行仮想化を意図せず失った。同じ判断が再び来ても気づけるようにするための回帰テスト。
    #[test]
    fn skipped_panel_rows_are_virtualized() {
        // 件数を100倍にしても描画コストが比例しないこと
        let small = draw_panel_layout_count(100, SkippedTab::NotTarget);
        let large = draw_panel_layout_count(10_000, SkippedTab::NotTarget);
        assert!(
            large < small * 3,
            "行仮想化が失われている: 100件={small} → 10000件={large}（比例していたら仮想化なし）"
        );
    }

    /// エラータブ側も同様に仮想化されていること（2タブで実装が分かれているため両方固定する）。
    #[test]
    fn skipped_panel_errors_tab_is_virtualized() {
        let small = draw_panel_layout_count(100, SkippedTab::Errors);
        let large = draw_panel_layout_count(10_000, SkippedTab::Errors);
        assert!(
            large < small * 3,
            "エラータブの行仮想化が失われている: 100件={small} → 10000件={large}"
        );
    }
}

#[cfg(test)]
mod ime_text_filter_tests {
    use super::*;
    use egui::{Event, ImeEvent};

    fn preedit(s: &str) -> Event {
        Event::Ime(ImeEvent::Preedit {
            text: s.to_string(),
            active_range_chars: None,
        })
    }

    fn text(s: &str) -> Event {
        Event::Text(s.to_string())
    }

    fn key(k: egui::Key, pressed: bool) -> Event {
        Event::Key {
            key: k,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn run(
        state: &mut ImeTextFilter,
        mut events: Vec<Event>,
        focus: Option<egui::Id>,
    ) -> Vec<Event> {
        drop_text_during_ime_composition(&mut events, state, focus);
        events
    }

    #[test]
    fn real_device_log_batch_drops_only_the_duplicate_text() {
        let mut st = ImeTextFilter::default();
        let batch = vec![
            preedit("ｑ"),
            key(egui::Key::Q, false),
            key(egui::Key::W, true),
            text("w"),
        ];
        let out = run(&mut st, batch, None);
        assert_eq!(
            out,
            vec![
                preedit("ｑ"),
                key(egui::Key::Q, false),
                key(egui::Key::W, true)
            ]
        );
    }

    #[test]
    fn text_outside_composition_is_kept() {
        let mut st = ImeTextFilter::default();
        let out = run(&mut st, vec![text("a")], None);
        assert_eq!(out, vec![text("a")]);
    }

    #[test]
    fn text_after_commit_in_the_same_batch_is_kept() {
        let mut st = ImeTextFilter::default();
        let batch = vec![
            preedit("あ"),
            Event::Ime(ImeEvent::Commit("あ".into())),
            text("b"),
        ];
        let out = run(&mut st, batch.clone(), None);
        assert_eq!(out, batch);
    }

    #[test]
    fn composition_continues_across_batches() {
        let mut st = ImeTextFilter::default();
        let first = run(&mut st, vec![preedit("ｑ")], None);
        assert_eq!(first, vec![preedit("ｑ")]);
        let second = run(&mut st, vec![text("w")], None);
        assert!(
            second.is_empty(),
            "2 回目のバッチの Text が残った: {second:?}"
        );
    }

    #[test]
    fn empty_preedit_ends_composition() {
        let mut st = ImeTextFilter::default();
        let batch = vec![preedit("あ"), preedit(""), text("b")];
        let out = run(&mut st, batch.clone(), None);
        assert_eq!(out, batch);
    }

    #[test]
    fn window_unfocus_ends_composition() {
        let mut st = ImeTextFilter::default();
        run(&mut st, vec![preedit("あ")], None);
        let batch = vec![Event::WindowFocused(false), text("b")];
        let out = run(&mut st, batch.clone(), None);
        assert_eq!(out, batch);
    }

    #[test]
    #[allow(deprecated)]
    fn ime_disabled_ends_composition() {
        let mut st = ImeTextFilter::default();
        run(&mut st, vec![preedit("あ")], None);
        let batch = vec![Event::Ime(ImeEvent::Disabled), text("b")];
        let out = run(&mut st, batch.clone(), None);
        assert_eq!(out, batch);
    }

    #[test]
    fn focus_change_ends_composition() {
        let a = Some(egui::Id::unique("field_a"));
        let b = Some(egui::Id::unique("field_b"));
        let mut st = ImeTextFilter::default();
        run(&mut st, vec![preedit("あ")], a);
        // 同じ欄にいる間は変換中のまま
        assert!(run(&mut st, vec![text("x")], a).is_empty());
        // 別の欄に移った後の Text は残る
        let out = run(&mut st, vec![text("c")], b);
        assert_eq!(out, vec![text("c")]);
        // 解除は残留しない（元の欄に戻っても変換中には戻らない）
        let out = run(&mut st, vec![text("d")], a);
        assert_eq!(out, vec![text("d")]);
    }

    #[test]
    fn preedit_in_a_new_field_starts_composition_there() {
        let a = Some(egui::Id::unique("field_a"));
        let b = Some(egui::Id::unique("field_b"));
        let mut st = ImeTextFilter::default();
        run(&mut st, vec![preedit("あ")], a);
        // 欄 b に移った直後のバッチに Preedit が来たら、b での変換として扱う
        let out = run(&mut st, vec![preedit("い"), text("w")], b);
        assert_eq!(out, vec![preedit("い")]);
        assert!(run(&mut st, vec![text("x")], b).is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input_panel::{CHIP_ADVANCED, FOLDER_FIELD_LABEL, PATTERN_FIELD_LABEL};
    use egui_kittest::kittest::Queryable;
    use office_grep::searcher::SearchMsg;
    use office_grep::session::FormState;

    use crate::test_support::{
        EXCEL_HIT_CELL_LABEL, app_harness, copied_text, default_window, min_window,
        state_with_one_excel_hit,
    };
    // ─── 一括折りたたみ／展開 ───

    #[test]
    fn collapse_all_groups_includes_files_hidden_by_the_filter() {
        let mut state = crate::test_support::state_with_hits(&[("a.docx", 2), ("b.xlsx", 1)]);
        state.result_filename_filter = "a.docx".into();
        state.refresh_view_order();
        let rev = state.collapsed_rev;
        state.collapse_all_groups();
        let want: HashSet<String> = ["C:/tmp/a.docx", "C:/tmp/b.xlsx"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(state.collapsed, want, "絞り込みで見えない b.xlsx も閉じる");
        assert_eq!(state.collapsed_rev, rev + 1);
    }

    #[test]
    fn expand_all_groups_clears_and_bumps_rev() {
        let mut state = crate::test_support::state_with_hits(&[("a.docx", 2), ("b.xlsx", 1)]);
        state.collapse_all_groups();
        let rev = state.collapsed_rev;
        state.expand_all_groups();
        assert!(state.collapsed.is_empty());
        assert_eq!(state.collapsed_rev, rev + 1);
    }

    #[test]
    fn bulk_collapse_and_expand_keep_the_selection() {
        let mut state = crate::test_support::state_with_hits(&[("a.docx", 2), ("b.xlsx", 1)]);
        state.selected = Some(1);
        state.collapse_all_groups();
        assert_eq!(state.selected, Some(1), "折りたたみで隠れても選択は保持");
        state.expand_all_groups();
        assert_eq!(state.selected, Some(1));
    }

    // ─── min_size_correction（内寸下限の補正判定）───

    const MIN: [f32; 2] = MIN_WINDOW_SIZE;

    fn correct(inner: Option<[f32; 2]>, last: &mut Option<[f32; 2]>) -> Option<[f32; 2]> {
        min_size_correction(inner, None, None, None, last, MIN)
    }

    #[test]
    fn correction_widens_only_the_short_axes() {
        // 実測の 684×381 は両軸不足
        assert_eq!(correct(Some([684.0, 381.0]), &mut None), Some(MIN));
        // 幅だけ不足: 高さは現在値を維持する（広げすぎない）
        assert_eq!(
            correct(Some([600.0, 900.0]), &mut None),
            Some([700.0, 900.0])
        );
        // 高さだけ不足: 幅は現在値を維持する
        assert_eq!(
            correct(Some([1100.0, 400.0]), &mut None),
            Some([1100.0, 420.0])
        );
    }

    #[test]
    fn correction_is_none_at_or_above_minimum() {
        assert_eq!(correct(Some(MIN), &mut None), None);
        assert_eq!(correct(Some([1100.0, 720.0]), &mut None), None);
        // DPI 換算の丸め誤差（許容内）は補正しない
        assert_eq!(correct(Some([699.6, 419.6]), &mut None), None);
        // 許容の境界ちょうど（min - 0.5）も補正しない。超えたら補正する
        assert_eq!(correct(Some([699.5, 420.0]), &mut None), None);
        assert_eq!(
            correct(Some([699.0, 420.0]), &mut None),
            Some([700.0, 420.0])
        );
    }

    #[test]
    fn correction_is_skipped_when_minimized_maximized_fullscreen_or_unknown() {
        let small = Some([100.0, 100.0]);
        for (min_, max_, full) in [
            (Some(true), None, None),
            (None, Some(true), None),
            (None, None, Some(true)),
        ] {
            assert_eq!(
                min_size_correction(small, min_, max_, full, &mut None, MIN),
                None
            );
        }
        // 内寸が取得できないときは何もしない
        assert_eq!(correct(None, &mut None), None);
        // Some(false) は制限にならない
        assert_eq!(
            min_size_correction(small, Some(false), Some(false), Some(false), &mut None, MIN),
            Some(MIN)
        );
    }

    #[test]
    fn correction_is_not_resent_for_the_same_observed_size() {
        let mut last = None;
        assert_eq!(correct(Some([684.0, 381.0]), &mut last), Some(MIN));
        assert_eq!(last, Some([684.0, 381.0]));
        // 外部が同じ寸法に縮め続けても再送しない
        assert_eq!(correct(Some([684.0, 381.0]), &mut last), None);
        // 観測内寸が変わったら（別の不足寸法）再度補正する
        assert_eq!(
            correct(Some([650.0, 381.0]), &mut last),
            Some([700.0, 420.0])
        );
        assert_eq!(last, Some([650.0, 381.0]));
    }

    #[test]
    fn correction_hold_is_cleared_when_size_recovers() {
        let mut last = None;
        assert_eq!(correct(Some([684.0, 381.0]), &mut last), Some(MIN));
        // 最小値以上に戻ったら保持をクリアする
        assert_eq!(correct(Some(MIN), &mut last), None);
        assert_eq!(last, None);
        // 同じ不足寸法へ再び縮められたら、また補正する
        assert_eq!(correct(Some([684.0, 381.0]), &mut last), Some(MIN));
    }

    #[test]
    fn correction_hold_survives_minimize_and_unknown_frames() {
        let mut last = None;
        assert_eq!(correct(Some([684.0, 381.0]), &mut last), Some(MIN));
        // 最小化中・内寸不明のフレームでは保持を変えない（復帰後に再送しない）
        assert_eq!(
            min_size_correction(Some([684.0, 381.0]), Some(true), None, None, &mut last, MIN),
            None
        );
        assert_eq!(correct(None, &mut last), None);
        assert_eq!(last, Some([684.0, 381.0]));
        assert_eq!(correct(Some([684.0, 381.0]), &mut last), None);
    }

    // ─── 内寸下限の補正（draw_app 入口の配線）───

    /// 直近フレームでルートビューポートへ発行された `InnerSize` コマンドを返す。
    fn last_inner_size_command(
        harness: &egui_kittest::Harness<'static, AppState>,
    ) -> Option<egui::Vec2> {
        harness
            .output()
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .and_then(|v| {
                v.commands.iter().rev().find_map(|c| match c {
                    egui::ViewportCommand::InnerSize(size) => Some(*size),
                    _ => None,
                })
            })
    }

    /// ウィンドウマネージャが報告する内寸（`viewport().inner_rect`）を差し替えて 1 フレーム進める。
    fn step_with_inner_size(
        harness: &mut egui_kittest::Harness<'static, AppState>,
        size: egui::Vec2,
    ) {
        harness
            .input_mut()
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .inner_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size));
        harness.step();
    }

    #[test]
    fn app_requests_inner_size_when_window_is_below_minimum() {
        let mut harness = app_harness(default_window(), AppState::default());
        harness.run();
        step_with_inner_size(&mut harness, egui::vec2(684.0, 381.0));
        assert_eq!(last_inner_size_command(&harness), Some(min_window()));
    }

    #[test]
    fn app_does_not_request_inner_size_at_or_above_minimum() {
        let mut harness = app_harness(default_window(), AppState::default());
        harness.run();
        step_with_inner_size(&mut harness, min_window());
        assert_eq!(last_inner_size_command(&harness), None);
        step_with_inner_size(&mut harness, default_window());
        assert_eq!(last_inner_size_command(&harness), None);
    }

    #[test]
    fn app_does_not_resend_inner_size_for_the_same_observed_size() {
        let mut harness = app_harness(default_window(), AppState::default());
        harness.run();
        step_with_inner_size(&mut harness, egui::vec2(684.0, 381.0));
        assert!(last_inner_size_command(&harness).is_some());
        // 外部が同じ寸法に縮め続けている状況: 2 フレーム目は送らない
        step_with_inner_size(&mut harness, egui::vec2(684.0, 381.0));
        assert_eq!(last_inner_size_command(&harness), None);
    }

    /// 直近フレームでルートビューポートへ発行された `MinInnerSize` コマンドを返す。
    fn last_min_inner_size_command(
        harness: &egui_kittest::Harness<'static, AppState>,
    ) -> Option<egui::Vec2> {
        harness
            .output()
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .and_then(|v| {
                v.commands.iter().rev().find_map(|c| match c {
                    egui::ViewportCommand::MinInnerSize(size) => Some(*size),
                    _ => None,
                })
            })
    }

    #[test]
    fn app_does_not_request_inner_size_while_minimized_or_maximized() {
        for (minimized, maximized) in [(Some(true), None), (None, Some(true))] {
            let mut harness = app_harness(default_window(), AppState::default());
            harness.run();
            let vp = harness
                .input_mut()
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap();
            vp.minimized = minimized;
            vp.maximized = maximized;
            step_with_inner_size(&mut harness, egui::vec2(684.0, 381.0));
            assert_eq!(last_inner_size_command(&harness), None);
        }
    }

    #[test]
    fn app_does_not_request_inner_size_while_fullscreen() {
        let mut harness = app_harness(default_window(), AppState::default());
        harness.run();
        harness
            .input_mut()
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .fullscreen = Some(true);
        step_with_inner_size(&mut harness, egui::vec2(684.0, 381.0));
        assert_eq!(last_inner_size_command(&harness), None);
    }

    #[test]
    fn app_skips_inner_size_on_the_frame_where_zoom_changes() {
        // 倍率が変わったフレームの `viewport().inner_rect` は旧倍率のポイントのまま
        // （egui context.rs の new_zoom_factor 処理）。単位が混ざるので、そのフレームは
        // InnerSize を出さず、次のフレームで（まだ不足なら）出す。
        let mut harness = app_harness(default_window(), AppState::default());
        harness.run();
        harness.ctx.set_zoom_factor(2.0);
        step_with_inner_size(&mut harness, egui::vec2(684.0, 381.0));
        assert_eq!(last_inner_size_command(&harness), None);
        harness.step();
        assert_eq!(last_inner_size_command(&harness), Some(min_window()));
    }

    fn set_native_ppp(harness: &mut egui_kittest::Harness<'static, AppState>, ppp: f32) {
        harness
            .input_mut()
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(ppp);
    }

    #[test]
    fn app_resends_min_inner_size_when_native_scale_changes_only() {
        // winit は MinInnerSize を Physical で保持し DPI 変化で換算し直さない。
        // モニタ移動（native_pixels_per_point の変化）でも送り直す必要がある。
        let mut harness = app_harness(default_window(), AppState::default());
        harness.run();
        set_native_ppp(&mut harness, 1.5);
        harness.step();
        assert_eq!(last_min_inner_size_command(&harness), Some(min_window()));
        // 同じ値のままなら再送しない
        set_native_ppp(&mut harness, 1.5);
        harness.step();
        assert_eq!(last_min_inner_size_command(&harness), None);
        // 戻したときも送り直す
        set_native_ppp(&mut harness, 1.0);
        harness.step();
        assert_eq!(last_min_inner_size_command(&harness), Some(min_window()));
    }

    #[test]
    fn app_skips_inner_size_on_the_frame_where_native_scale_changes() {
        let mut harness = app_harness(default_window(), AppState::default());
        harness.run();
        set_native_ppp(&mut harness, 1.5);
        step_with_inner_size(&mut harness, egui::vec2(684.0, 381.0));
        assert_eq!(last_inner_size_command(&harness), None);
        harness.step();
        assert_eq!(last_inner_size_command(&harness), Some(min_window()));
    }

    #[test]
    fn app_sends_min_inner_size_when_zoom_changes_only() {
        let mut harness = app_harness(default_window(), AppState::default());
        harness.run();
        // 倍率が変わった次のフレームで OS の下限を送り直す（値はポイント単位の最小寸法）
        harness.ctx.set_zoom_factor(2.0);
        harness.step();
        assert_eq!(last_min_inner_size_command(&harness), Some(min_window()));
        // 倍率が変わらなければ再送しない
        harness.step();
        assert_eq!(last_min_inner_size_command(&harness), None);
        harness.step();
        assert_eq!(last_min_inner_size_command(&harness), None);
        // 戻したときも送り直す
        harness.ctx.set_zoom_factor(1.0);
        harness.step();
        assert_eq!(last_min_inner_size_command(&harness), Some(min_window()));
    }

    #[test]
    fn app_sends_min_inner_size_on_the_first_frame() {
        // 永続化で倍率が復元される場合に備え、初回フレームで必ず 1 回送る
        let ctx = egui::Context::default();
        crate::theme::configure_context(&ctx);
        let mut state = AppState::default();
        let sent = |out: &egui::FullOutput| {
            out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|c| matches!(c, egui::ViewportCommand::MinInnerSize(s) if *s == min_window()))
        };
        // 未適用のテクスチャ差分を持ったまま drop すると二重 panic になるので clear する
        let mut first = ctx.run_ui(egui::RawInput::default(), |ui| draw_app(ui, &mut state));
        let (first_sent, _) = (sent(&first), first.textures_delta.clear());
        let mut second = ctx.run_ui(egui::RawInput::default(), |ui| draw_app(ui, &mut state));
        let (second_sent, _) = (sent(&second), second.textures_delta.clear());
        assert!(first_sent);
        assert!(!second_sent);
    }

    #[test]
    fn harness_can_drive_the_app() {
        let mut harness = app_harness(default_window(), AppState::default());
        harness.run();
        assert!(
            harness.query_by_label(CHIP_ADVANCED).is_some(),
            "入力部のチップ行のノードが見つからない"
        );
    }

    #[test]
    fn start_search_marks_the_offending_field() {
        let mut s = AppState::default();
        s.start_search();
        assert_eq!(s.input_error, Some(InputErrorField::Folder));
        let dir = tempfile::tempdir().unwrap();
        s.form.folder_path = dir.path().to_string_lossy().into_owned();
        s.start_search();
        assert_eq!(s.input_error, Some(InputErrorField::Pattern));
        s.form.folder_path = "\\\\server\\share".into();
        s.start_search();
        assert_eq!(s.input_error, Some(InputErrorField::Folder));
    }

    /// ジャンクションを作る（管理者権限は要らない）。
    fn junction(link: &Path, target: &Path) {
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J に失敗: {out:?}");
    }

    const NETWORK_LINK_MESSAGE: &str =
        "⚠ 検索フォルダのリンクの行き先がネットワーク上か、確認できないため、検索できません";

    fn assert_refused_as_network_link(folder: &Path) {
        let mut s = AppState::default();
        s.form.folder_path = folder.to_string_lossy().into_owned();
        s.form.search_pattern = "x".into();
        assert!(!s.start_search(), "{folder:?}");
        assert_eq!(s.input_error, Some(InputErrorField::Folder), "{folder:?}");
        assert_eq!(s.search.status_message, NETWORK_LINK_MESSAGE, "{folder:?}");
    }

    /// 検査が壊れても外に出ないよう、行き先はループバックにする。
    #[test]
    fn start_search_refuses_a_folder_linked_to_the_network() {
        let dir = tempfile::tempdir().unwrap();
        let unc = dir.path().join("unc");
        match std::os::windows::fs::symlink_dir(r"\\127.0.0.1\og-no-such-share", &unc) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(1314) => {
                eprintln!("シンボリックリンクを作る権限がないので、このテストは終える: {e}");
                return;
            }
            Err(e) => panic!("シンボリックリンクを作れない: {e}"),
        }
        let hop = dir.path().join("hop");
        junction(&hop, &unc);

        assert_refused_as_network_link(&unc);
        assert_refused_as_network_link(&unc.join("sub"));
        assert_refused_as_network_link(&hop);
    }

    #[test]
    fn start_search_refuses_a_link_loop_and_accepts_a_local_junction() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        junction(&a, &b);
        junction(&b, &a);
        assert_refused_as_network_link(&a);

        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let local = dir.path().join("local");
        junction(&local, &real);
        let mut s = AppState::default();
        s.form.folder_path = local.to_string_lossy().into_owned();
        s.form.search_pattern = "x".into();
        assert!(s.start_search(), "{}", s.search.status_message);
        s.search.cancel();
    }

    /// `C:\work.` や `C:/work` で検索しても、結果のパスは開ける形（正規化後）になる。
    #[test]
    fn start_search_uses_the_normalized_folder_and_keeps_the_input() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        std::fs::write(work.join("a.txt"), "needle").unwrap();
        let base = dir.path().to_string_lossy().into_owned();
        for input in [
            format!(r"{base}\work."),
            format!("{}/work", base.replace('\\', "/")),
        ] {
            let mut s = AppState::default();
            s.form.folder_path = input.clone();
            s.form.search_pattern = "needle".into();
            assert!(s.start_search(), "{input}");
            let started = std::time::Instant::now();
            while s.search.is_running() {
                assert!(started.elapsed().as_secs() < 30, "検索が終わらない");
                std::thread::sleep(std::time::Duration::from_millis(5));
                s.search.poll();
            }

            let paths: Vec<&str> = s
                .search
                .results
                .iter()
                .map(|r| r.file_path.as_str())
                .collect();
            assert_eq!(paths, [work.join("a.txt").to_str().unwrap()], "{input}");
            assert_eq!(s.form.folder_path, input);
            assert_eq!(s.searched_form.folder_path, input);
        }
    }

    /// 正規化した後にも UNC（デバイスを含む）かを調べる。`NUL` は `\\.\NUL` になる。
    #[test]
    fn start_search_checks_for_unc_again_after_normalizing() {
        let mut s = AppState::default();
        s.form.folder_path = "NUL".into();
        assert!(!s.start_search());
        assert_eq!(s.input_error, Some(InputErrorField::Folder));
        assert!(
            s.search.status_message.contains("UNC"),
            "{}",
            s.search.status_message
        );
    }

    /// 途中の末尾が「.」や空白の名前は、調べる側と開く側で別の名前になりうるので断る。
    #[test]
    fn start_search_refuses_names_ending_with_dot_or_space() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["foo ", "bar.."] {
            let mut s = AppState::default();
            s.form.folder_path = dir
                .path()
                .join(name)
                .join("sub")
                .to_string_lossy()
                .into_owned();
            s.form.search_pattern = "x".into();
            assert!(!s.start_search(), "{name:?}");
            assert_eq!(s.input_error, Some(InputErrorField::Folder), "{name:?}");
            assert_eq!(
                s.search.status_message, "⚠ 末尾が「.」か空白の名前を含むフォルダは検索できません",
                "{name:?}"
            );
        }
    }

    /// `link:s` のようなストリーム名と、引用符付きで貼り付けたパスを、文字の問題として知らせる。
    #[test]
    fn start_search_refuses_characters_not_allowed_in_names() {
        let dir = tempfile::tempdir().unwrap();
        let quoted = format!("\"{}\"", dir.path().display());
        for folder in [
            quoted,
            dir.path().join("link:s").to_string_lossy().into_owned(),
            dir.path().join("a<b").to_string_lossy().into_owned(),
        ] {
            let mut s = AppState::default();
            s.form.folder_path = folder.clone();
            s.form.search_pattern = "x".into();
            assert!(!s.start_search(), "{folder}");
            assert_eq!(s.input_error, Some(InputErrorField::Folder), "{folder}");
            assert_eq!(
                s.search.status_message,
                "⚠ 検索フォルダに、フォルダ名に使えない文字（< > : \" | ? *）があります",
                "{folder}"
            );
        }
    }

    /// 欄と違うフォルダの再検索が止まったときは、どのフォルダの問題かを知らせる。
    #[test]
    fn a_refused_drilldown_names_the_folder_of_the_results() {
        let parent = tempfile::tempdir().unwrap();
        let old = parent.path().join("old");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("a.txt"), "needle").unwrap();
        let mut s = AppState::default();
        s.form.folder_path = old.to_string_lossy().into_owned();
        s.form.search_pattern = "needle".into();
        assert!(s.start_search());
        wait_for_search(&mut s);
        std::fs::remove_dir_all(&old).unwrap();
        s.form.folder_path = parent.path().to_string_lossy().into_owned();

        s.start_drilldown_search();

        assert_eq!(s.input_error, None, "欄のフォルダの問題ではない");
        assert_eq!(
            s.search.status_message,
            format!(
                "⚠ フォルダが存在しません（再検索の対象: {}）",
                old.display()
            )
        );
    }

    fn wait_for_search(s: &mut AppState) {
        let started = std::time::Instant::now();
        while s.search.is_running() {
            assert!(started.elapsed().as_secs() < 30, "検索が終わらない");
            std::thread::sleep(std::time::Duration::from_millis(5));
            s.search.poll();
        }
        s.refresh_view_order();
    }

    /// 再検索は、欄を書き換えても、結果を出した検索のフォルダを基準にする。
    #[test]
    fn drilldown_search_uses_the_folder_of_the_results() {
        let real = tempfile::tempdir().unwrap();
        std::fs::write(real.path().join("a.txt"), "needle").unwrap();
        let parent = tempfile::tempdir().unwrap();
        let link = parent.path().join("link");
        junction(&link, real.path());
        let mut s = AppState::default();
        s.form.folder_path = link.to_string_lossy().into_owned();
        s.form.search_pattern = "needle".into();
        assert!(s.start_search());
        wait_for_search(&mut s);
        assert_eq!(s.search.results.len(), 1);

        let typed = parent.path().to_string_lossy().into_owned();
        s.form.folder_path = typed.clone();
        s.start_drilldown_search();
        wait_for_search(&mut s);

        assert_eq!(s.search.search_folder(), link);
        assert_eq!(s.search.results.len(), 1, "{:?}", s.search.not_target_files);
        assert_eq!(s.form.folder_path, typed);
        // 保存する条件は、実際に検索したフォルダにする
        assert_eq!(s.searched_form.folder_path, link.to_string_lossy());
    }

    #[test]
    fn successful_start_search_clears_the_input_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = AppState::default();
        s.form.folder_path = dir.path().to_string_lossy().into_owned();
        s.start_search();
        assert_eq!(s.input_error, Some(InputErrorField::Pattern));
        s.form.search_pattern = "x".into();
        s.start_search();
        assert_eq!(s.input_error, None);
        s.search.cancel();
    }

    /// 検索が始められる最小のフォーム（`dir` は呼び出し側が保持する）
    fn startable_state(dir: &tempfile::TempDir) -> AppState {
        let mut s = AppState::default();
        s.form.folder_path = dir.path().to_string_lossy().into_owned();
        s.form.search_pattern = "x".into();
        s
    }

    #[test]
    fn advanced_value_error_truncates_the_input() {
        type Setter = fn(&mut office_grep::session::FormState, String);
        let setters: [Setter; 3] = [
            |f, v| f.modified_after_str = v,
            |f, v| f.max_file_size_mb_str = v,
            |f, v| f.search_timeout_str = v,
        ];
        for set in setters {
            let mut form = office_grep::session::FormState::default();
            set(&mut form, "あ".repeat(201));
            let msg = advanced_value_error(&form).expect("不正な値");
            assert!(
                msg.ends_with(&format!("（入力: {}…）", "あ".repeat(200))),
                "{msg}"
            );
        }
    }

    #[test]
    fn failed_session_load_keeps_the_form_results_and_drilldown() {
        let mut s = state_with_hit("C:\\a\\b.txt", "b.txt", "", "1");
        s.form.folder_path = "C:\\a".into();
        s.form.search_pattern = "x".into();
        s.drilldown_files = vec!["C:\\a\\b.txt".into()];
        s.apply_loaded_session(Err(std::io::Error::other("壊れている")));
        assert_eq!(s.search.status_message, "読み込みエラー: 壊れている");
        assert_eq!(s.form.folder_path, "C:\\a");
        assert_eq!(s.form.search_pattern, "x");
        assert_eq!(s.drilldown_files.len(), 1);
        assert_eq!(s.search.results.len(), 1);
    }

    #[test]
    fn session_load_reports_unlimited_settings_in_the_status() {
        let mut s = AppState::default();
        s.apply_loaded_session(Ok(office_grep::session::FormState {
            max_file_size_mb_str: "0".into(),
            ..Default::default()
        }));
        assert_eq!(
            s.search.status_message,
            "検索条件を読み込みました（注意: サイズ上限が無制限です）"
        );
    }

    /// 上限を超える条件は、検索を始める前に断り、前回の結果などを残す。
    /// 検索パターンの先頭の語はコンパイルできない長さにしてあるので、
    /// 正規表現を作れば `regex_error` が入る。
    #[test]
    fn start_search_refuses_over_limit_patterns_and_keeps_the_previous_results() {
        type Setter = fn(&mut office_grep::session::FormState);
        let cases: [(Setter, &str); 4] = [
            (
                |f| f.search_pattern = format!("{}{}", "a".repeat(1_001), ";b".repeat(1_000)),
                "⚠ 検索パターンの語が多すぎます（上限 1,000 語、入力は 1001 語）",
            ),
            (
                |f| {
                    f.search_pattern = "a".repeat(1_001);
                    f.exclude_pattern = "b;".repeat(1_001);
                },
                "⚠ 除外パターンの語が多すぎます（上限 1,000 語、入力は 1001 語）",
            ),
            (
                |f| {
                    f.search_pattern = "a".repeat(1_001);
                    f.file_not_contains = "b;".repeat(1_001);
                },
                "⚠ ファイル除外パターンの語が多すぎます（上限 1,000 語、入力は 1001 語）",
            ),
            (
                |f| f.search_pattern = "a".repeat(100_001),
                "⚠ 検索パターンが長すぎます（上限 100,000 文字、入力は 100001 文字）",
            ),
        ];
        for (set, want) in cases {
            let dir = tempfile::tempdir().unwrap();
            let mut s = state_with_hit("C:\\a\\b.txt", "b.txt", "", "1");
            s.form.folder_path = dir.path().to_string_lossy().into_owned();
            s.drilldown_files = vec!["C:\\a\\b.txt".into()];
            s.selected = Some(0);
            s.search.skipped_files.push(("c.txt".into(), "理由".into()));
            s.regex_error = Some("前回のエラー".into());
            set(&mut s.form);

            assert!(!s.start_search(), "{want}");
            assert_eq!(s.search.status_message, want);
            assert_eq!(s.regex_error, None, "{want}");
            assert!(!s.search.is_running(), "{want}");
            assert!(s.search.search_done, "{want}");
            assert_eq!(s.search.results.len(), 1, "{want}");
            assert_eq!(s.selected, Some(0), "{want}");
            assert_eq!(s.drilldown_files.len(), 1, "{want}");
            assert_eq!(s.search.skipped_files.len(), 1, "{want}");
        }
    }

    /// 200 文字までの欄（S-7）も、超えていれば検索を始める前に断り、前回の結果を残す。
    #[test]
    fn start_search_refuses_filters_over_200_chars_and_keeps_the_previous_results() {
        type Setter = fn(&mut office_grep::session::FormState, String);
        let setters: [Setter; 4] = [
            |f, v| f.filename_filter = v,
            |f, v| f.exclude_filter = v,
            |f, v| f.exclude_folder_pattern = v,
            |f, v| f.file_not_contains = v,
        ];
        for (i, set) in setters.into_iter().enumerate() {
            let dir = tempfile::tempdir().unwrap();
            let mut s = state_with_hit("C:\\a\\b.txt", "b.txt", "", "1");
            s.form.folder_path = dir.path().to_string_lossy().into_owned();
            s.form.search_pattern = "x".into();
            s.selected = Some(0);
            set(&mut s.form, "あ".repeat(201));

            assert!(!s.start_search(), "欄 {i}");
            assert_eq!(
                s.search.status_message, "⚠ フィルタパターンが長すぎます（最大 200 文字）",
                "欄 {i}"
            );
            assert_eq!(s.search.results.len(), 1, "欄 {i}");
            assert_eq!(s.selected, Some(0), "欄 {i}");

            // ちょうど 200 文字は、前後に空白があっても断らない
            set(&mut s.form, format!(" {} ", "あ".repeat(200)));
            assert!(s.start_search(), "欄 {i}");
        }
    }

    /// 「この N ファイルで再検索」を断ったら、限定の対象を押す前の状態に戻す。
    #[test]
    fn refused_drilldown_search_restores_the_previous_drilldown_files() {
        for before in [vec![], vec![PathBuf::from("C:\\a\\before.txt")]] {
            let dir = tempfile::tempdir().unwrap();
            let mut s = state_with_hit("C:\\a\\b.txt", "b.txt", "", "1");
            s.form.folder_path = dir.path().to_string_lossy().into_owned();
            s.form.search_pattern = "x".into();
            s.form.exclude_pattern = "b;".repeat(1_001);
            s.drilldown_files = before.clone();
            s.view_cache.drilldown_files = vec!["C:\\a\\b.txt".into()];

            s.start_drilldown_search();

            assert!(!s.search.is_running());
            assert_eq!(s.search.results.len(), 1);
            assert_eq!(s.drilldown_files, before);
        }
    }

    #[test]
    fn start_search_accepts_exactly_1000_terms() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = startable_state(&dir);
        s.form.search_pattern = "b;".repeat(1_000);
        assert!(s.start_search(), "{}", s.search.status_message);
        s.search.cancel();
    }

    #[test]
    fn start_search_rejects_an_invalid_advanced_value_instead_of_using_the_default() {
        type Setter = fn(&mut AppState);
        let cases: [(&str, Setter, &str); 4] = [
            (
                "modified_after",
                |s| s.form.modified_after_str = "2026/01/01".into(),
                "⚠ 更新日時は YYYY-MM-DD の形式で入力してください（入力: 2026/01/01）",
            ),
            (
                "modified_before",
                |s| s.form.modified_before_str = "not-a-date".into(),
                "⚠ 更新日時は YYYY-MM-DD の形式で入力してください（入力: not-a-date）",
            ),
            (
                "max_file_size_mb",
                |s| s.form.max_file_size_mb_str = "abc".into(),
                "⚠ サイズ上限は 0 以上の整数（MB）で入力してください（入力: abc）",
            ),
            (
                "search_timeout",
                |s| s.form.search_timeout_str = "-5".into(),
                "⚠ タイムアウトは 0 以上の整数（秒）で入力してください（入力: -5）",
            ),
        ];
        for (label, set, message) in cases {
            let dir = tempfile::tempdir().unwrap();
            let mut s = startable_state(&dir);
            set(&mut s);
            s.start_search();
            assert!(!s.search.is_running(), "{label}: 検索が始まらないこと");
            assert_eq!(s.search.status_message, message, "{label}");
        }
    }

    #[test]
    fn start_search_accepts_empty_and_valid_advanced_values() {
        type Setter = fn(&mut AppState);
        let cases: [(&str, Setter); 3] = [
            ("empty (default)", |_| {}),
            ("blank", |s| {
                s.form.modified_after_str = "  ".into();
                s.form.modified_before_str = "".into();
                s.form.max_file_size_mb_str = " ".into();
                s.form.search_timeout_str = "".into();
            }),
            ("valid", |s| {
                s.form.modified_after_str = "2026-01-01".into();
                s.form.modified_before_str = " 2026-12-31 ".into();
                s.form.max_file_size_mb_str = "50".into();
                s.form.search_timeout_str = "0".into();
            }),
        ];
        for (label, set) in cases {
            let dir = tempfile::tempdir().unwrap();
            let mut s = startable_state(&dir);
            set(&mut s);
            s.start_search();
            assert!(s.search.is_running(), "{label}: 検索が始まること");
            s.search.cancel();
        }
    }

    #[test]
    fn editing_the_offending_field_clears_the_error() {
        let state = AppState {
            input_error: Some(InputErrorField::Pattern),
            ..Default::default()
        };
        let mut h = app_harness(default_window(), state);
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).type_text("x");
        h.run();
        assert_eq!(h.state().form.search_pattern, "x", "入力が届いていない");
        assert_eq!(h.state().input_error, None);
    }

    #[test]
    fn editing_the_other_field_keeps_the_error() {
        let state = AppState {
            input_error: Some(InputErrorField::Pattern),
            ..Default::default()
        };
        let mut h = app_harness(default_window(), state);
        h.run();
        h.get_by_label(FOLDER_FIELD_LABEL).focus();
        h.run();
        h.get_by_label(FOLDER_FIELD_LABEL).type_text("x");
        h.run();
        assert!(
            h.state().form.folder_path.ends_with('x'),
            "入力が届いていない"
        );
        assert_eq!(h.state().input_error, Some(InputErrorField::Pattern));
    }

    /// 検索中の状態にして Done を送る。次のフレームの `poll` が完了を処理する。
    fn send_done(state: &mut AppState) {
        state
            .search
            .open_channel_for_test()
            .send(SearchMsg::Done)
            .unwrap();
    }

    /// 検索中に文言が変わっても、完了したら経過秒と完了の文言を確定する。
    #[test]
    fn done_after_the_status_changed_during_the_search_still_completes() {
        let mut state = state_with_one_excel_hit();
        let tx = state.search.open_channel_for_test();
        state.search.status_message = "条件を保存しました".into();
        state.search.search_start_time = Some(std::time::Instant::now());
        tx.send(SearchMsg::Done).unwrap();
        let mut h = app_harness(default_window(), state);
        h.step();

        let secs = h
            .state()
            .search_elapsed_secs
            .expect("経過秒数が確定している");
        assert_eq!(
            h.state().search.status_message,
            format!("検索完了 — 処理 0 / 0 ファイル（{secs:.1} 秒）")
        );
    }

    #[test]
    fn done_after_a_search_error_keeps_the_error_and_fixes_the_elapsed_time() {
        let mut state = state_with_one_excel_hit();
        let tx = state.search.open_channel_for_test();
        state.search.search_start_time = Some(std::time::Instant::now());
        tx.send(SearchMsg::Error("対象なし".into())).unwrap();
        tx.send(SearchMsg::Done).unwrap();
        let mut h = app_harness(default_window(), state);
        h.step();

        assert_eq!(h.state().search.status_message, "エラー: 対象なし");
        assert!(h.state().search_elapsed_secs.is_some());
        assert!(h.state().toasts.is_empty(), "完了の通知は出さない");
    }

    #[test]
    fn done_after_cancel_keeps_the_cancel_message() {
        let mut state = state_with_one_excel_hit();
        let tx = state.search.open_channel_for_test();
        state.search.search_start_time = Some(std::time::Instant::now());
        state.cancel_search();
        let message = state.search.status_message.clone();
        let elapsed = state.search_elapsed_secs;
        tx.send(SearchMsg::Done).unwrap();
        let mut h = app_harness(default_window(), state);
        h.step();

        assert!(h.state().search.search_done, "Done は処理されている");
        assert_eq!(h.state().search.status_message, message);
        assert_eq!(h.state().search_elapsed_secs, elapsed);
        assert!(h.state().toasts.is_empty(), "完了の通知は出さない");
    }

    #[test]
    fn releases_memory_once_when_done_arrives_even_after_cancel() {
        thread_local! {
            static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        }
        for cancel in [false, true] {
            CALLS.set(0);
            let mut state = state_with_one_excel_hit();
            state.release_memory = || CALLS.set(CALLS.get() + 1);
            let tx = state.search.open_channel_for_test();
            if cancel {
                state.cancel_search();
            }
            let mut h = app_harness(default_window(), state);
            h.step();
            assert_eq!(CALLS.get(), 0, "Done の前（キャンセル: {cancel}）");

            tx.send(SearchMsg::Done).unwrap();
            h.run_steps(3);
            assert_eq!(CALLS.get(), 1, "Done の後（キャンセル: {cancel}）");
        }
    }

    /// キャンセルしても、検索スレッドは処理中のファイルを終えるまで動いている。再描画が止まると、
    /// 次の操作があるまで Done を受け取れず、`memory::release_unused` も呼ばれない。
    #[test]
    fn keeps_repainting_after_cancel_until_done_arrives() {
        fn repaint_delay(h: &egui_kittest::Harness<'_, AppState>) -> std::time::Duration {
            h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay
        }
        let mut state = state_with_one_excel_hit();
        let tx = state.search.open_channel_for_test();
        state.cancel_search();
        let mut h = app_harness(default_window(), state);
        // 起動直後のレイアウトとアニメーションによる再描画が終わるまで進める
        h.run_steps(60);
        let limit = std::time::Duration::from_millis(100);
        assert!(
            repaint_delay(&h) <= limit,
            "Done を待つ間の再描画までの時間: {:?}",
            repaint_delay(&h)
        );

        tx.send(SearchMsg::Done).unwrap();
        h.run_steps(60);
        assert!(h.state().search.search_done);
        assert!(
            repaint_delay(&h) > limit,
            "Done の後も再描画が続いている: {:?}",
            repaint_delay(&h)
        );
    }

    #[test]
    fn done_status_message_has_no_hit_count() {
        let mut state = state_with_one_excel_hit();
        send_done(&mut state);
        state.search.progress_done = 3;
        state.search.progress_total = 3;
        state.search.search_start_time = Some(std::time::Instant::now());
        state
            .search
            .skipped_files
            .push(("a.xlsx".into(), "壊れている".into()));
        let mut h = app_harness(default_window(), state);
        // トーストのアニメーションが再描画を要求し続けるので、`run` でなく 1 フレームだけ進める。
        h.step();
        let msg = h.state().search.status_message.clone();
        let secs = h
            .state()
            .search_elapsed_secs
            .expect("経過秒数が確定している");
        assert_eq!(
            msg,
            format!("検索完了 — 処理 3 / 3 ファイル（{secs:.1} 秒）（エラー 1 件）")
        );
        assert!(!msg.contains("件ヒット"), "{msg}");
        // トーストの文言は kittest から観測できない（アクセシビリティノードを持たない）ため未検証。
    }

    /// レビュー指摘（Minor, 2026-09-20）: 無効な正規表現でバナーが立った後、
    /// 検索パターンを空にして再度検索すると、語0個の早期 return
    /// （`self.form.search_pattern.trim().is_empty()`）が `regex_error` を
    /// クリアしないまま return していたため、前回のバナーが残っていた。
    #[test]
    fn start_search_clears_stale_regex_error_when_pattern_becomes_empty() {
        let mut state = AppState::default();
        state.form.folder_path = std::env::temp_dir().to_string_lossy().to_string();
        state.form.use_regex = true;
        state.form.search_pattern = "(".to_string(); // 無効な正規表現
        state.start_search();
        assert!(
            state.regex_error.is_some(),
            "無効な正規表現でバナーが立つはず"
        );

        state.form.search_pattern = "   ".to_string(); // trim で空 → 早期 return
        state.start_search();
        assert!(
            state.regex_error.is_none(),
            "前回の「無効な正規表現」バナーが残ってはいけない"
        );
    }

    /// 最小ウィンドウで、検索結果の 1 行目が実際に描画されること。
    ///
    /// `input_panel::input_panel_fits_its_budget_in_the_minimum_window` は未検索状態しか通らないため、
    /// 進捗パネルが積まれた**検索後**の状態はこのテストだけが踏む。
    /// レイアウトの仕組みと寸法の根拠は
    /// `ARCHITECTURE.md`「ウィンドウ寸法は `app.rs` の定数が単一の真実源」を参照。
    ///
    /// ヘッダー行の有無では検出できない。結果領域が潰れてもヘッダーは描かれるため。
    /// egui_table はビューポートに入る行だけを構築するので、行の AccessKit
    /// ノードが在るかどうかが「実際に見えているか」の直接の観測になる。
    ///
    /// 比較相手はステータスバー（下部パネル）の上端であって画面下端ではない。
    /// 画面下端と比べると、行がステータスバーの裏に完全に隠れていても通ってしまう。
    /// 実測ではこの 2 つの差がそのまま成否を分けており、egui_table が行を出す条件
    /// そのものを見ていることになる（閾値の実数は上記 ARCHITECTURE.md 側にある）。
    ///
    /// 上に積まれるものが伸びる経路 2 つ（正規表現エラー帯・ドリルダウン中の表示）を組み合わせて
    /// 4 通り踏む。スキップ一覧はポップオーバー（Area）でレイアウトを押さないので、軸に入れない
    /// （`results_toolbar::tests::skipped_popover_does_not_move_the_first_row` が固定する）。
    #[test]
    fn first_result_row_is_rendered_in_the_minimum_window() {
        for regex_error in [false, true] {
            for drilldown in [false, true] {
                let mut state = state_with_one_excel_hit();
                if drilldown {
                    state.drilldown_files = vec![PathBuf::from("C:/tmp/sub/book.xlsx")];
                }
                state.regex_error = regex_error.then(|| "x".to_owned());
                // ステータスバーのラベル文字列。既定値は非空なのでノードを引ける。
                let status = state.search.status_message.clone();
                let case = format!("正規表現エラー帯 {regex_error} / ドリルダウン中 {drilldown}");
                let mut harness = app_harness(min_window(), state);
                harness.run();

                assert!(
                    harness.query_by_label(CHIP_ADVANCED).is_some(),
                    "最小ウィンドウで入力部のチップ行が消えている（{case}）"
                );
                let Some(row) = harness
                    .query_by_label(EXCEL_HIT_CELL_LABEL)
                    .map(|n| n.rect())
                else {
                    panic!(
                        "最小ウィンドウ {:?} で結果テーブルの 1 行目が構築されていない（{case}）",
                        min_window()
                    );
                };
                let status_top = harness.get_by_label(&status).rect().top();
                assert!(
                    row.bottom() <= status_top,
                    "結果テーブルの 1 行目がステータスバーに隠れている\
                     （行下端 {}, ステータスバー上端 {status_top}, {case}）",
                    row.bottom()
                );
            }
        }
    }

    /// 「処理中: &lt;ファイル&gt;」ラベルは `TextStyle::Small` を使うべきだが `.size(11.0)` を
    /// 直書きしていた（`theme.rs` U-1「Small を 11→12.5pt に」の統一からすり抜けていた）。
    /// 期待値はリテラルではなく実際の `Small` スタイル設定から引く
    /// （リテラルで固定すると、U-1 が将来 Small の値を動かしたときに今回と
    /// 同じ「サイズ直書きがすり抜ける」事故を再現するだけになる）。
    #[test]
    fn processing_file_label_uses_small_text_style_size() {
        let mut state = AppState::default();
        state.search.set_searching_for_test(true);
        state.search.progress_total = 10;
        state.search.progress_done = 3;
        state.search.current_file = "sample.docx".to_owned();

        let mut harness = app_harness(default_window(), state);
        // is_running() 中は毎フレーム request_repaint_after を積むため
        // （app.rs 561-564）、run() は収束せず max_steps 超過で panic する。
        // 固定回数（レイアウトの収束に必要な最小値ではなく安全側の値）だけ進める。
        harness.run_steps(3);
        let rendered_height = harness.get_by_label("処理中: sample.docx").rect().height();

        let small_font_id = harness
            .ctx
            .global_style()
            .text_styles
            .get(&egui::TextStyle::Small)
            .expect("TextStyle::Small が未設定")
            .clone();
        let expected_height = harness.ctx.fonts_mut(|f| f.row_height(&small_font_id));

        assert!(
            (rendered_height - expected_height).abs() < 1.0,
            "処理中ラベルの高さ {rendered_height} が TextStyle::Small の行高 {expected_height} \
             と一致しない（.size() の直書きが残っている疑い）"
        );
    }

    /// CRITICAL回帰（詳細: `ARCHITECTURE.md` DP-UI-4）。件数テキストが **アクセシブル
    /// ロール `Label`** のノードとして存在することだけを固定する（描画位置そのものは
    /// 見ていない）。egui `progress_bar.rs` は `.text()` 使用時に
    /// `WidgetInfo::labeled(Role::ProgressIndicator, ...)` を発行しロールが
    /// `ProgressIndicator` に変わるため、`.text()` へ戻すとこのロールでの検索が
    /// `None` になり検出できる。
    #[test]
    fn progress_count_label_has_the_plain_label_role_not_progress_indicator() {
        let mut state = AppState::default();
        state.search.set_searching_for_test(true);
        state.search.progress_total = 10;
        state.search.progress_done = 3;

        let mut harness = app_harness(default_window(), state);
        harness.run_steps(3);

        let expected = "3 / 10 ファイル  (0 件ヒット)";
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::Label, expected)
                .is_some(),
            "件数 '{expected}' が Label ロールのノードとして見つからない \
             （ProgressBar の .text() に戻っている可能性がある）"
        );
    }

    /// 最小ウィンドウで検索実行中（`progress_total > 0`）のとき、進捗バー＋件数ラベル＋
    /// キャンセルボタンの行が横に収まること。
    ///
    /// 件数ラベルをバーから分離した際にバー幅を 300→160px（`PROGRESS_BAR_WIDTH`）へ
    /// 縮めたが、他の最小ウィンドウ系テストは検索完了後の状態
    /// （`state_with_one_excel_hit` = `search_done`、`progress_total` は 0 のまま）しか
    /// 踏んでおらず、検索中の3要素が並ぶ行の横幅は固定されていなかった。
    #[test]
    fn progress_row_fits_in_the_minimum_window_while_searching() {
        let mut state = AppState::default();
        state.search.set_searching_for_test(true);
        // 桁数を現実的な最大まで振る。桁数が少ないと 300px 時代の余裕にそのまま収まって
        // しまい、160px への変更を守るテストとして機能しない。
        state.search.progress_total = 999_999;
        state.search.progress_done = 123_456;
        state.search.results = (0..99_999)
            .map(|i| office_grep::result::MatchResult {
                file_path: format!("f{i}.docx"),
                file_name: format!("f{i}.docx"),
                sheet_or_section: "本文".to_owned(),
                location: String::new(),
                item_type: office_grep::result::ItemType::Paragraph,
                highlighted: "hit".to_owned(),
                full_value: "hit".to_owned(),
                matched_terms: Vec::new(),
            })
            .collect::<Vec<_>>()
            .into();

        let mut harness = app_harness(min_window(), state);
        harness.run_steps(3);

        // キャンセルは右寄せの唯一の部品で、その右端は常にパネルの右端になる（恒真）。
        // 左の最後の要素（件数ラベル）がキャンセルと重ならないことを測る。
        let count = harness.get_by_label_contains("ファイル  (").rect();
        let cancel = harness.get_by_label("  キャンセル (Esc)  ").rect();
        assert!(
            count.right() <= cancel.left(),
            "検索中の進捗行で件数ラベルの右端 {} がキャンセルボタンの左端 {} に食い込む",
            count.right(),
            cancel.left()
        );
        assert!(cancel.right() <= min_window().x);
    }

    /// 結果テーブルの既定列幅が、そのヘッダー文字を収めきれるかを実測で検証する。
    ///
    /// ヘッダーは `ui.button()` 描画なので左右の button_padding を伴い、
    /// ソート中の列にはさらにインジケータ（" ▼"）が付く。目測や
    /// 「全角 1 文字 = フォントサイズ px」という概算では取りこぼすため、
    /// テスト用の日本語フォント（NotoSansJP）と本番のテキストスタイルで galley を実測する。
    #[test]
    fn default_column_widths_fit_their_headers() {
        let ctx = egui::Context::default();
        crate::theme::configure_fonts_and_text_styles(&ctx);

        // 折り返しで幅が過小に出ないよう、十分広い画面を与える
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(4000.0, 2000.0),
            )),
            ..Default::default()
        };

        // 実際の Button ウィジェットを組み立てて実測する。padding も
        // フォントメトリクスも egui 自身に計算させるのが最も忠実。
        // フォントアトラスが温まるまで 1 パスでは値が安定しないことがあるため 2 パス回す。
        let mut measured: Vec<(&str, f32, f32)> = Vec::new();
        // egui 0.36: FullOutput を drop 時に textures_delta 未処理のまま捨てると panic するため
        // （epaint の Debug ビルド保護)、テスト用の使い捨て実行でも明示的に clear する。
        for _ in 0..2 {
            measured.clear();
            let mut output = ctx.run_ui(input.clone(), |ui| {
                // 一覧とグループの両方の列定義を検証する（グループのヘッダーは強調文字だが、
                // 並べ替えボタンと同じ寸法で測れば十分に保守的）。
                let list = crate::results_view::LIST_COLUMNS
                    .iter()
                    .map(|(_, n, w)| (*n, *w));
                let grouped = crate::results_view::GROUPED_COLUMNS.iter().copied();
                for (name, width) in list.chain(grouped) {
                    // ソート中の列にはインジケータが付く
                    let rect = ui.button(format!("{name} ▼")).rect;
                    measured.push((name, width, rect.width()));
                }
            });
            output.textures_delta.clear();
        }

        // 最初の 1 件で止めず、全列の不足をまとめて報告する
        let shortfalls: Vec<String> = measured
            .iter()
            .filter(|(_, width, needed)| width < needed)
            .map(|(name, width, needed)| {
                format!("列「{name}」: 既定幅 {width}px < 必要 {needed:.1}px")
            })
            .collect();
        assert!(
            shortfalls.is_empty(),
            "ヘッダー文字が収まらない列がある:\n  {}",
            shortfalls.join("\n  ")
        );
    }

    /// 既定列幅の合計が、既定ウィンドウから詳細ペインを引いた幅に収まること。
    ///
    /// 既定サイズ（1100）では詳細ペイン（300）が出るので、結果表示に使えるのは 800。
    /// 比較対象はウィンドウの外寸なので、CentralPanel の内側余白と縦スクロールバーの
    /// 幅は差し引いていない（＝ここを通っても数 px の横スクロールは起こり得る）。
    /// 厳密化するとフォント・スタイル既定値の変化で列幅の見直しを迫られるため、
    /// 「明らかにはみ出す変更」を止める下限のガードとして意図的にこの粒度に留める。
    #[test]
    fn default_column_widths_fit_the_default_window() {
        let total: f32 = crate::results_view::LIST_COLUMNS
            .iter()
            .map(|(_, _, w)| w)
            .sum();
        let width = DEFAULT_WINDOW_SIZE[0] - crate::detail_pane::DETAIL_PANE_WIDTH;
        assert!(total < width, "既定列幅の合計 {total}px >= {width}px");
    }

    /// 限定したままだと、読み込んだフォルダではなく、前の結果のフォルダを検索してしまう。
    #[test]
    fn apply_session_clears_the_drilldown_only_when_the_folder_changes() {
        let mut state = AppState::default();
        state.form.folder_path = r"C:\a".into();
        state.searched_form.folder_path = r"C:\a".into();
        state.drilldown_files = vec![PathBuf::from(r"C:\a\x.txt")];
        let mut data = state.to_session();
        data.search_pattern = "別の語".into();
        state.apply_session(data.clone());
        assert_eq!(state.drilldown_files.len(), 1);

        data.folder_path = r"C:\b".into();
        state.apply_session(data.clone());
        assert!(state.drilldown_files.is_empty());

        // 欄を書き換えて再検索した後は、欄が同じでも結果のフォルダと違う
        state.drilldown_files = vec![PathBuf::from(r"C:\a\x.txt")];
        state.apply_session(data);
        assert!(state.drilldown_files.is_empty());
    }

    /// 条件を読み込むと、入力エラーの枠が解除される（D14）。
    #[test]
    fn apply_session_clears_the_input_error() {
        let mut state = AppState {
            input_error: Some(InputErrorField::Folder),
            ..Default::default()
        };
        state.apply_session(FormState::default());
        assert_eq!(state.input_error, None);
    }

    /// use_regex=true で保存されたセッションを apply_session で復元したとき、
    /// distinguish_width が true に強制補正されることを確認する。
    #[test]
    fn apply_session_corrects_distinguish_width_when_use_regex_true() {
        let mut state = AppState::default();
        let data = FormState {
            use_regex: true,
            distinguish_width: false,
            ..Default::default()
        };
        state.apply_session(data);
        assert!(
            state.form.distinguish_width,
            "use_regex=true のとき distinguish_width は true に補正されること"
        );
    }

    /// use_regex=false の場合は distinguish_width を補正しないことを確認する。
    #[test]
    fn apply_session_does_not_correct_distinguish_width_when_use_regex_false() {
        let mut state = AppState::default();
        let data = FormState {
            use_regex: false,
            distinguish_width: false,
            ..Default::default()
        };
        state.apply_session(data);
        assert!(
            !state.form.distinguish_width,
            "use_regex=false のとき distinguish_width はそのまま false であること"
        );
    }

    // ── S-10: max_search_threads を CPU 数でクランプ ──────────────────────

    /// S-10-1: JSON 経由で過大な max_search_threads が渡されたとき、
    /// apply_session() が CPU 数以下にクランプすることを確認する。
    #[test]
    fn apply_session_clamps_max_search_threads_to_cpu_count() {
        let cpu_max = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(8);
        let mut state = AppState::default();
        let data = FormState {
            max_search_threads: cpu_max * 100,
            ..Default::default()
        };
        state.apply_session(data);
        assert!(
            state.form.max_search_threads <= cpu_max,
            "クランプ後のスレッド数({})は CPU 数({})以下であること",
            state.form.max_search_threads,
            cpu_max
        );
        assert_eq!(
            state.form.max_search_threads, cpu_max,
            "クランプ後はちょうど CPU 数上限になること"
        );
    }

    /// 表示定義の並びが `ResultColumn::ALL` と一致すること。
    ///
    /// `cell_ui` は `col_nr`（`LIST_COLUMNS` 上の位置）を `ResultColumn::from_index`
    /// （`ALL` 上の位置）で解決する。両者がずれると、列見出しと中身が食い違ったまま
    /// コンパイルも通り、テストも他に落ちるものが無い。
    #[test]
    fn result_columns_match_enum_order() {
        let displayed: Vec<ResultColumn> = crate::results_view::LIST_COLUMNS
            .iter()
            .map(|(c, _, _)| *c)
            .collect();
        assert_eq!(displayed, ResultColumn::ALL.to_vec());
    }

    fn make_result(file_name: &str, sheet: &str, loc: &str) -> office_grep::result::MatchResult {
        office_grep::result::MatchResult {
            file_path: format!("C:/tmp/{}", file_name),
            file_name: file_name.to_owned(),
            sheet_or_section: sheet.to_owned(),
            location: loc.to_owned(),
            item_type: office_grep::result::ItemType::Cell,
            highlighted: format!("hit {}", loc),
            full_value: format!("hit {}", loc),
            matched_terms: Vec::new(),
        }
    }

    /// 表示順キャッシュは描画に依存せず更新されること。
    ///
    /// 以前はこの計算が `show_results_table()` の中にあったため、
    /// 結果テーブルを描画しないフレームでは `save_results_dialog()` /
    /// 「保存 (N 件)」が空のキャッシュを読んで 0 件の CSV を書き得た。
    #[test]
    fn refresh_view_order_updates_cache_without_drawing() {
        let mut state = AppState::default();
        state.search.results = vec![
            make_result("b.xlsx", "Sheet1", "A1"),
            make_result("a.xlsx", "Sheet1", "A2"),
        ]
        .into();

        state.refresh_view_order();

        assert_eq!(
            state.view_cache.filtered_indices.len(),
            2,
            "描画を経ずに絞り込み結果が構築されること: {:?}",
            state.view_cache.filtered_indices
        );
        assert_eq!(
            state.view_cache.drilldown_files.len(),
            2,
            "ドリルダウン対象も同時に構築されること"
        );
    }

    /// 絞り込み文字列も描画を経ずに反映されること。
    #[test]
    fn refresh_view_order_applies_filename_filter() {
        let mut state = AppState::default();
        state.search.results = vec![
            make_result("report.xlsx", "Sheet1", "A1"),
            make_result("notes.docx", "Sheet1", "A2"),
        ]
        .into();
        state.result_filename_filter = "report".to_string();

        state.refresh_view_order();

        assert_eq!(state.view_cache.filtered_indices, vec![0]);
    }

    /// S-10-2: usize::MAX を渡しても apply_session() がクランプして正常値になること。
    #[test]
    fn apply_session_clamps_usize_max_threads_to_cpu_count() {
        let cpu_max = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(8);
        let mut state = AppState::default();
        let data = FormState {
            max_search_threads: usize::MAX,
            ..Default::default()
        };
        state.apply_session(data);
        assert_eq!(
            state.form.max_search_threads, cpu_max,
            "usize::MAX も apply_session() により CPU 数上限にクランプされること"
        );
    }

    /// S-10-3: 0（自動）は apply_session() でクランプされずそのまま保持されること
    /// （0 = CPU 数自動の意味）。
    #[test]
    fn apply_session_does_not_clamp_zero_threads() {
        let mut state = AppState::default();
        let data = FormState {
            max_search_threads: 0,
            ..Default::default()
        };
        state.apply_session(data);
        assert_eq!(
            state.form.max_search_threads, 0,
            "0 は apply_session() でクランプされずそのまま保持されること"
        );
    }

    // ── クリック可能セルの sense 回帰テスト ──────────────────────────────
    //
    // 場所列は `Label` に `sense` が無く `clicked()` が恒久的に false という
    // バグが実装以来ずっと存在していた（ツールチップだけが「クリックでコピー」と
    // 表示され続けていた）。ノードの存在だけを見ても検出できない（sense が無い
    // Label でも AccessKit ノードは生成される）ため、振る舞いを直接観測する。

    /// 場所列のクリックでセル番地がコピーされること。
    ///
    /// ノードの存在だけを見ても意味がない。sense が無い Label でも
    /// AccessKit ノードは生成されるため、元のバグ（clicked() が恒久的に false）は
    /// 振る舞いを直接観測しないと捕まえられない。
    ///
    /// クリック後は `run()` ではなく `step()` を 1 回だけ呼ぶ。`run()` は
    /// リペイント要求が収まるまでフレームを進め続けるため、`clicked()` が
    /// true になる「離す」フレームの直後にもう1フレーム進んでしまい、
    /// クリップボードコマンドのような単発の platform_output が
    /// 次のフレームの出力で上書きされて消える（実測で確認済み）。
    /// `click()` が積む3イベント（hover/press/release）は `step()` 1回の
    /// 内部ループで処理され切るため、`step()` 1回で「離す」フレームの
    /// 出力がそのまま残る。
    #[test]
    fn location_cell_click_copies_cell_address() {
        let mut harness = app_harness(default_window(), state_with_one_excel_hit());
        harness.run();

        harness.get_by_label(EXCEL_HIT_CELL_LABEL).click();
        harness.step();

        let copied = harness
            .output()
            .platform_output
            .commands
            .iter()
            .find_map(|c| match c {
                egui::OutputCommand::CopyText(s) => Some(s.clone()),
                _ => None,
            });
        assert_eq!(
            copied.as_deref(),
            Some("Sheet1!A1"),
            "場所列のクリックでコピーコマンドが発行されていない"
        );
    }

    /// 結果 1 件（file_name は searcher と同じ相対パス形式）だけを積んだ AppState。
    fn state_with_hit(file_path: &str, file_name: &str, sheet: &str, location: &str) -> AppState {
        let mut state = AppState::default();
        state.search.search_done = true;
        state.search.results.push(office_grep::result::MatchResult {
            file_path: file_path.to_owned(),
            file_name: file_name.to_owned(),
            sheet_or_section: sheet.to_owned(),
            location: location.to_owned(),
            item_type: office_grep::result::ItemType::Paragraph,
            highlighted: "hit".to_owned(),
            full_value: "hit".to_owned(),
            matched_terms: Vec::new(),
        });
        state
    }

    /// Excel 以外（docx）の場所クリックで `ファイル名 区分 場所` がコピーされること。
    #[test]
    fn location_cell_click_copies_file_section_location_for_docx() {
        let state = state_with_hit(
            "C:/tmp/sub/基本設計.docx",
            "sub\\基本設計.docx",
            "本文",
            "脚注",
        );
        let mut harness = app_harness(default_window(), state);
        harness.run();

        harness.get_by_label("本文 脚注").click();
        harness.step();

        assert_eq!(
            copied_text(&harness).as_deref(),
            Some("sub\\基本設計.docx 本文 脚注")
        );
    }

    /// 場所が空の行（PDF）でも、場所列の表示（`ページ3`）を押して `ファイル名 区分` がコピーされること。
    #[test]
    fn location_cell_click_copies_file_and_section_when_location_is_empty() {
        let state = state_with_hit("C:/tmp/sub/手順書.pdf", "sub\\手順書.pdf", "ページ3", "");
        let mut harness = app_harness(default_window(), state);
        harness.run();

        harness.get_by_label("ページ3").click();
        harness.step();

        assert_eq!(
            copied_text(&harness).as_deref(),
            Some("sub\\手順書.pdf ページ3")
        );
    }

    /// 場所の表示ラベルが空（区分も場所も空）の行は `コピー` を出し、押すと `ファイル名` がコピーされること。
    /// 列の作り直し（`location_label` 表示）で、旧テストが通っていた `コピー` 経路を通らなくなったため追加。
    #[test]
    fn location_cell_shows_copy_label_when_location_label_is_empty() {
        let state = state_with_hit("C:/tmp/sub/手順書.pdf", "sub\\手順書.pdf", "", "");
        let mut harness = app_harness(default_window(), state);
        harness.run();

        harness.get_by_label("コピー").click();
        harness.step();

        assert_eq!(copied_text(&harness).as_deref(), Some("sub\\手順書.pdf"));
    }

    /// ファイル名列が Tab フォーカスを取れること。
    /// 既定がグループ表示のため、ここで見ているのは見出し行のファイル名。一覧のセルは
    /// `results_view::tests::list_folder_and_file_name_cells_are_focusable` が受け持つ。
    /// selectable(true) に戻すと select_sense から FOCUSABLE が外れるため落ちる。
    #[test]
    fn file_name_cell_is_focusable() {
        let mut harness = app_harness(default_window(), state_with_one_excel_hit());
        harness.run();

        harness.get_by_label("book.xlsx").focus();
        harness.run();

        assert!(
            harness.get_by_label("book.xlsx").is_focused(),
            "ファイル名列がフォーカスを取れない（キーボードでファイルを開けない）"
        );
    }

    /// フォルダ列がフォーカスを取れること。
    ///
    /// フォルダ列のラベルは `file_path` ではなく `file_name` の親パスから
    /// 導出される（`cell_ui` 参照）。`searcher.rs` は `file_name` を検索
    /// ルートからの相対パスへ上書きするため、フィクスチャの `file_name` も
    /// ディレクトリを含む "sub\book.xlsx" にしてある（実運用の値に合わせた
    /// 形）。このためフォルダ列には 一覧では "sub"、見出し行では "sub\" が表示される。
    /// 既定がグループ表示のため、ここで見ているのは見出し行のフォルダ。一覧のセルは
    /// `results_view::tests::list_folder_and_file_name_cells_are_focusable` が受け持つ。
    #[test]
    fn folder_cell_is_focusable() {
        let mut harness = app_harness(default_window(), state_with_one_excel_hit());
        harness.run();

        harness.get_by_label("sub\\").focus();
        harness.run();

        assert!(
            harness.get_by_label("sub\\").is_focused(),
            "フォルダ列がフォーカスを取れない"
        );
    }

    fn hits(pairs: &[(&str, usize)]) -> Vec<(String, usize)> {
        pairs.iter().map(|(t, n)| (t.to_string(), *n)).collect()
    }

    /// `term_hits` が空（語が 1 つ以下）なら何も足さない。
    #[test]
    fn term_hits_note_is_none_when_empty() {
        assert!(term_hits_note(&[], false).is_none());
    }

    /// 0 件の語があれば `⚠ ヒットなし N 語`（警告色フラグ立て）。内訳は語一覧順の `語: N 件`。
    #[test]
    fn term_hits_note_reports_missing_terms_with_breakdown() {
        let note = term_hits_note(&hits(&[("apple", 3), ("zzz", 0), ("yyy", 0)]), false).unwrap();
        assert_eq!(note.text, "⚠ ヒットなし 2 語");
        assert!(note.has_missing);
        assert_eq!(
            note.tooltip,
            "apple: 3 件
zzz: 0 件
yyy: 0 件"
        );
    }

    /// 全語ヒットなら `✔ 全 N 語ヒット`（警告色ではない）。
    #[test]
    fn term_hits_note_reports_all_terms_hit() {
        let note = term_hits_note(&hits(&[("a", 1), ("b", 2)]), false).unwrap();
        assert_eq!(note.text, "✔ 全 2 語ヒット");
        assert!(!note.has_missing);
    }

    /// キャンセルされた検索では末尾に `（中断）` が付く（両パターンとも）。
    #[test]
    fn term_hits_note_marks_cancelled_search() {
        let missing = term_hits_note(&hits(&[("a", 1), ("b", 0)]), true).unwrap();
        assert_eq!(missing.text, "⚠ ヒットなし 1 語（中断）");
        let all = term_hits_note(&hits(&[("a", 1), ("b", 2)]), true).unwrap();
        assert_eq!(all.text, "✔ 全 2 語ヒット（中断）");
    }

    /// キャンセル時のみ、ツールチップ先頭に中断の説明 1 行が内訳行の前に付く。
    #[test]
    fn term_hits_note_cancelled_tooltip_starts_with_interruption_line() {
        let h = hits(&[("a", 1), ("b", 0)]);
        let cancelled = term_hits_note(&h, true).unwrap();
        assert_eq!(
            cancelled.tooltip,
            "検索を中断したため、中断時点の件数です
a: 1 件
b: 0 件"
        );
        let normal = term_hits_note(&h, false).unwrap();
        assert_eq!(
            normal.tooltip,
            "a: 1 件
b: 0 件"
        );
    }

    /// P6: 検索中に入力欄で Enter を押しても、検索を二重に起動しない。
    /// `start_search` は古い cancel_flag を立てずに差し替えるため、二重起動すると
    /// 前の検索スレッドが走り続ける（`search_controller.rs:156`）。
    #[test]
    fn enter_in_pattern_field_does_not_restart_a_running_search() {
        let mut state = AppState::default();
        state.search.set_searching_for_test(true);
        state.search.status_message = "検索中".to_owned();
        let mut h = crate::test_support::app_harness(crate::test_support::default_window(), state);
        // 検索中はスピナーが再描画を要求し続けるため、run() ではなく固定回数だけ進める
        h.run_steps(3);
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run_steps(2);
        assert!(h.get_by_label(PATTERN_FIELD_LABEL).is_focused());
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(h.state().search.status_message, "検索中");
    }

    #[test]
    fn enter_in_pattern_field_starts_search_when_idle() {
        let mut h = crate::test_support::app_harness(
            crate::test_support::default_window(),
            AppState::default(),
        );
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(h.state().search.status_message.starts_with('⚠'));
    }

    /// フォルダ欄もラベルと結ばれていて、kittest から欄として取れる。
    #[test]
    fn folder_field_is_labelled() {
        let mut h = crate::test_support::app_harness(
            crate::test_support::default_window(),
            AppState::default(),
        );
        h.run();
        h.get_by_label(FOLDER_FIELD_LABEL).focus();
        h.run();
        assert!(h.get_by_label(FOLDER_FIELD_LABEL).is_focused());
    }

    /// P1: ドリルダウンは対象を絞って**すぐに**再検索する（ツールチップどおり）。
    #[test]
    fn drilldown_starts_search_immediately() {
        // tempdir はフォルダの存在チェックを通すためだけ。ドリルダウン対象（C:/tmp/a.txt）は存在しないので、
        // 検索スレッドはすぐ Error と Done を返す。ここは poll しないので開始直後の状態を確かめられる。
        let dir = tempfile::tempdir().unwrap();
        let mut state = crate::test_support::state_with_hits(&[("a.txt", 1)]);
        state.form.folder_path = dir.path().to_string_lossy().into_owned();
        state.form.search_pattern = "hit".to_owned();
        state.refresh_view_order();
        state.start_drilldown_search();
        assert_eq!(state.drilldown_files.len(), 1);
        assert!(state.search.is_running());
        state.search.cancel();
    }

    /// P1 の配線: 結果ツールバーの「この N ファイルで再検索」を押すと、その場で再検索が始まる。
    #[test]
    fn drilldown_button_starts_search_immediately() {
        // tempdir はフォルダの存在チェックを通すためだけ。ドリルダウン対象（C:/tmp/a.txt）は存在しないので、検索はすぐ Error と Done を返す。
        let dir = tempfile::tempdir().unwrap();
        let mut state = crate::test_support::state_with_hits(&[("a.txt", 1)]);
        state.form.folder_path = dir.path().to_string_lossy().into_owned();
        state.form.search_pattern = "hit".to_owned();
        let mut h = crate::test_support::app_harness(crate::test_support::default_window(), state);
        h.run();
        h.get_by_label_contains("ファイルで再検索").click();
        // クリックを処理したフレームの直後に確かめる（poll はフレーム先頭なので、Done を受け取る前）。
        // 2 フレーム以上進めると、対象が存在せず即 Done を返す検索が終わってしまい不安定になる。
        h.step();
        assert_eq!(h.state().drilldown_files.len(), 1);
        assert!(h.state().search.is_running());
        h.state_mut().search.cancel();
    }

    // ─── 最小ウィンドウの受け入れテスト（spec §5 の 1・3）───

    /// ステータスバーの上端より上に下端がある行ラベルの数。
    fn visible_rows(h: &egui_kittest::Harness<'static, AppState>, labels: &[String]) -> usize {
        let status_top = h
            .get_by_label(&h.state().search.status_message)
            .rect()
            .top();
        labels
            .iter()
            .filter(|l| {
                h.query_by_label(l)
                    .is_some_and(|n| n.rect().bottom() <= status_top)
            })
            .count()
    }

    fn hit_labels() -> Vec<String> {
        (1..=20).map(|g| format!("本文 {g}")).collect()
    }

    /// 正規表現エラー帯・ドリルダウン中・「ℹ 正規表現」を同時に出す（入力部とツールバーの最悪ケース）。
    fn apply_min_window_stress(state: &mut AppState) {
        state.regex_error = Some("x".to_owned());
        state.drilldown_files = vec![PathBuf::from("C:/tmp/sub/book.xlsx")];
        state.form.use_regex = true;
    }

    #[test]
    fn min_window_list_view_shows_enough_hit_rows() {
        for stress in [false, true] {
            let names: Vec<String> = (1..=20).map(|i| format!("f{i}.docx")).collect();
            let files: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 1)).collect();
            let mut state = crate::test_support::state_with_hits(&files);
            state.view_mode = ViewMode::List;
            if stress {
                apply_min_window_stress(&mut state);
            }
            let mut h = app_harness(min_window(), state);
            h.run();
            let n = visible_rows(&h, &hit_labels());
            let need = if stress { 7 } else { 8 };
            assert!(
                n >= need,
                "一覧で見えるヒット行 {n} < {need}（stress {stress}）"
            );
            assert_eq!(visible_rows(&h, &["本文 1".to_owned()]), 1, "1 行目");
        }
    }

    /// Task 8 からの持ち越し: 該当箇所が長くても、見出し行の右寄せ「N 件」が
    /// 横スクロールなしで（ウィンドウ内に）見える。
    #[test]
    fn min_window_grouped_view_keeps_the_count_visible_with_long_matches() {
        let mut state = crate::test_support::state_with_hits(&[("f1.docx", 20)]);
        let long = "あ".repeat(500);
        for r in state.search.results.iter_mut() {
            r.highlighted = format!("{}{long}", r.highlighted);
            r.full_value = r.highlighted.clone();
        }
        let mut h = app_harness(min_window(), state);
        h.run();
        // ツールバーの「20 件」(上) ではなく、見出し行の方（テーブルの中）を引く。
        let head = h.get_by_label("f1.docx").rect();
        let counts: Vec<egui::Rect> = h
            .query_all_by_label("20 件")
            .map(|n| n.rect())
            .filter(|r| r.top() >= head.top() - 1.0 && r.bottom() <= head.bottom() + 1.0)
            .collect();
        assert_eq!(counts.len(), 1, "見出し行の「20 件」が引けない: {counts:?}");
        assert!(
            counts[0].right() <= min_window().x,
            "見出し行の「20 件」の右端 {} がウィンドウ幅 {} の外",
            counts[0].right(),
            min_window().x
        );
    }

    /// 右へスクロールしても、見出し行の「N 件」は表示領域の右端に留まる
    /// （行の矩形の右端に置くと、スクロール量に応じて動いてしまう）。
    #[test]
    fn min_window_grouped_view_keeps_the_count_visible_when_scrolled_right() {
        let mut state = crate::test_support::state_with_hits(&[("f1.docx", 20)]);
        let long = "あ".repeat(500);
        for r in state.search.results.iter_mut() {
            r.highlighted = format!("{}{long}", r.highlighted);
            r.full_value = r.highlighted.clone();
        }
        let mut h = app_harness(min_window(), state);
        h.run();
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(350.0, 250.0)));
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(-1500.0, 0.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Default::default(),
        });
        h.step();
        h.run_steps(30);
        let row1 = h.get_by_label_contains("本文 1あ").rect();
        assert!(row1.left() < 0.0, "横スクロールできていない（行 {row1:?}）");
        let head = h.get_by_label("f1.docx").rect();
        let counts: Vec<egui::Rect> = h
            .query_all_by_label("20 件")
            .map(|n| n.rect())
            .filter(|r| r.top() >= head.top() - 1.0 && r.bottom() <= head.bottom() + 1.0)
            .collect();
        assert_eq!(counts.len(), 1, "見出し行の「20 件」が引けない: {counts:?}");
        assert!(
            counts[0].right() <= min_window().x && counts[0].left() >= 0.0,
            "スクロール後の「20 件」が表示領域の外: {:?}",
            counts[0]
        );
    }

    #[test]
    fn min_window_grouped_view_shows_header_and_seven_hits() {
        for stress in [false, true] {
            let mut state = crate::test_support::state_with_hits(&[("f1.docx", 20)]);
            if stress {
                apply_min_window_stress(&mut state);
            }
            let mut h = app_harness(min_window(), state);
            h.run();
            assert_eq!(
                visible_rows(&h, &["f1.docx".to_owned()]),
                1,
                "見出し行（stress {stress}）"
            );
            let n = visible_rows(&h, &hit_labels());
            assert!(
                n >= 7,
                "グループ表示で見えるヒット行 {n} < 7（stress {stress}）"
            );
        }
    }

    // ─── トーストの位置 ───

    /// 直近フレームで描かれた、`prefix` で始まる通知の背景の矩形。
    /// egui-notify は `layer_painter` に直接描き、アクセシビリティのノードを持たないので、
    /// 描画された図形（背景の矩形 → アイコン → 通知文の順）から引く。
    fn drawn_toast_rect(h: &egui_kittest::Harness<'static, AppState>, prefix: &str) -> egui::Rect {
        let shapes = &h.output().shapes;
        let text = shapes
            .iter()
            .position(
                |c| matches!(&c.shape, egui::Shape::Text(t) if t.galley.text().starts_with(prefix)),
            )
            .unwrap_or_else(|| panic!("通知「{prefix}」が描かれていない"));
        shapes[..text]
            .iter()
            .rev()
            .find_map(|c| match &c.shape {
                egui::Shape::Rect(r) => Some(r.rect),
                _ => None,
            })
            .expect("通知の背景が無い")
    }

    /// 長いパスを含む通知も、最小サイズの画面と、既定サイズの詳細ペインの左に収まる。
    #[test]
    fn long_toasts_wrap_instead_of_growing_past_the_window_or_detail_pane() {
        let long = "とても長いフォルダ名/".repeat(20);
        for (size, right) in [
            (min_window(), min_window().x),
            (
                default_window(),
                default_window().x - crate::detail_pane::DETAIL_PANE_WIDTH,
            ),
        ] {
            for prefix in ["⚠ 保存エラー: ", "保存完了 — ", "コピーしました: "]
            {
                let file = format!("{long}a.docx");
                let mut state = crate::test_support::state_with_hits(&[(file.as_str(), 1)]);
                state.selected = Some(0);
                let sender = state.csv_inbox.sender();
                let mut h = app_harness(size, state);
                h.run();
                let msg = format!("{prefix}{long}");
                match prefix {
                    "⚠ 保存エラー: " => drop(sender.send(CsvResult::CsvError(msg))),
                    "保存完了 — " => drop(sender.send(CsvResult::CsvSuccess(msg))),
                    _ => h.event(egui::Event::Copy),
                }
                h.run_steps(8);
                let toast = drawn_toast_rect(&h, prefix);
                assert!(
                    toast.left() >= 0.0 && toast.right() <= right,
                    "{prefix}{toast:?} が右端の上限 {right} を超える（{size:?}）"
                );
            }
        }
    }

    fn send_save_error(h: &mut egui_kittest::Harness<'static, AppState>, msg: &str) {
        let sender = h.state().csv_inbox.sender();
        drop(sender.send(CsvResult::CsvError(msg.to_owned())));
        h.run_steps(8);
    }

    /// テーマを変えるとフォントアトラスが作り直されるので、通知の文も毎フレーム
    /// レイアウトし直されていなければ、古いアトラスの座標で描かれて文字が壊れる。
    #[test]
    fn toast_text_is_laid_out_again_after_the_theme_changes() {
        let mut h = app_harness(default_window(), AppState::default());
        h.ctx.set_theme(egui::Theme::Dark);
        h.run();
        let msg = "⚠ 保存エラー: 書き込めません";
        send_save_error(&mut h, msg);
        h.ctx.set_theme(egui::Theme::Light);
        h.run_steps(3);
        let drawn = h
            .output()
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with(msg) => Some(t.galley.clone()),
                _ => None,
            })
            .expect("通知が描かれていない");
        let fresh = h.ctx.fonts_mut(|f| f.layout_job((*drawn.job).clone()));
        let uv = |g: &egui::Galley| -> Vec<egui::Pos2> {
            g.rows
                .iter()
                .flat_map(|r| r.visuals.mesh.vertices.iter().map(|v| v.uv))
                .collect()
        };
        assert!(!uv(&fresh).is_empty());
        assert_eq!(uv(&drawn), uv(&fresh), "古いフォントアトラスを参照している");
    }

    fn send_open_error(h: &mut egui_kittest::Harness<'static, AppState>, msg: &str) {
        let sender = h.state().csv_inbox.sender();
        drop(sender.send(CsvResult::OpenError(msg.to_owned())));
        h.run_steps(8);
    }

    /// 別スレッドから届く通知が出るまで、フレームを進める。
    fn wait_for_toast(h: &mut egui_kittest::Harness<'static, AppState>) {
        for _ in 0..1000 {
            h.step();
            if !h.state().toasts.is_empty() {
                h.run_steps(8);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("通知が出ない");
    }

    #[test]
    fn open_error_toast_keeps_the_save_error_toast() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        send_save_error(&mut h, "⚠ 保存エラー: x");
        send_open_error(&mut h, "開けませんでした: a");
        drawn_toast_rect(&h, "⚠ 保存エラー: ");
        drawn_toast_rect(&h, "開けませんでした: a");
        assert_eq!(h.state().toasts.len(), 2);
    }

    #[test]
    fn open_error_toasts_do_not_pile_up() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        // 前の通知が時間切れで消える前に、続けて届ける。
        for name in ["a", "b", "c"] {
            let sender = h.state().csv_inbox.sender();
            drop(sender.send(CsvResult::OpenError(format!("開けませんでした: {name}"))));
            h.step();
        }
        h.run_steps(4);
        assert_eq!(h.state().toasts.len(), 1);
        drawn_toast_rect(&h, "開けませんでした: c");
    }

    // 以下の 2 件は実際の開く処理を通すが、存在しないパスなので何も起動しない。
    #[test]
    fn failing_to_open_a_path_shows_a_toast() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.state().launch_path(&dir.path().join("missing"));
        wait_for_toast(&mut h);
        drawn_toast_rect(&h, "開けませんでした");
    }

    #[test]
    fn failing_to_open_via_office_opener_shows_a_toast() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        // Office の拡張子だと、入っている環境では Office が起動するので使わない。
        h.state()
            .launch_office(&dir.path().join("missing.txt"), true);
        wait_for_toast(&mut h);
        drawn_toast_rect(&h, "開けませんでした");
    }

    /// 開く処理が戻らなくても、呼び出した側は先に進む。
    #[test]
    fn opening_does_not_block_the_ui_thread() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        spawn_open(
            std::thread::Builder::new(),
            h.state().csv_inbox.sender(),
            move || match blocked.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(()) => Err("呼び出し元は先に戻った".to_owned()),
                Err(_) => Err("呼び出し元が待たされた".to_owned()),
            },
        );
        release.send(()).expect("開く処理のスレッドが終了している");
        wait_for_toast(&mut h);
        drawn_toast_rect(&h, "呼び出し元は先に戻った");
    }

    #[test]
    fn failing_to_spawn_the_open_thread_shows_a_toast() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        // 確保できない大きさのスタックを指定して、スレッドの生成を失敗させる。
        let builder = std::thread::Builder::new().stack_size(1 << (usize::BITS - 2));
        spawn_open(builder, h.state().csv_inbox.sender(), || Ok(()));
        wait_for_toast(&mut h);
        drawn_toast_rect(&h, "開く処理を始められませんでした");
    }

    /// 保存エラーの通知は自動で消えないので、「❌」で閉じられる必要がある。
    #[test]
    fn save_error_toast_can_be_closed_with_its_button() {
        let mut h = app_harness(min_window(), AppState::default());
        h.run();
        send_save_error(
            &mut h,
            &format!("⚠ 保存エラー: {}", "長いフォルダ名/".repeat(12)),
        );
        assert_eq!(h.state().toasts.len(), 1);
        let cross = h
            .output()
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == "❌" => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()))
                }
                _ => None,
            })
            .expect("「❌」が無い");
        assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, min_window()).contains_rect(cross));
        crate::test_support::click_at(&h, cross.center());
        h.run_steps(8);
        assert!(h.state().toasts.is_empty(), "押しても消えない");
    }

    /// 保存エラーが残っているときに続けてコピーしても、最小サイズの 1 行目を隠さない。
    #[test]
    fn repeated_toasts_do_not_pile_up_over_the_first_row() {
        let long = "とても長いフォルダ名/".repeat(20);
        let names: Vec<String> = (1..=6).map(|i| format!("{long}{i}.docx")).collect();
        let files: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 1)).collect();
        let mut h = app_harness(min_window(), crate::test_support::state_with_hits(&files));
        h.run();
        send_save_error(&mut h, "⚠ 保存エラー: 書き込めません");
        for i in 0..6 {
            h.state_mut().selected = Some(i);
            h.event(egui::Event::Copy);
            h.step();
        }
        h.run_steps(3);
        assert_eq!(
            h.state().toasts.len(),
            2,
            "エラーと、最後のコピーだけが残る"
        );
        drawn_toast_rect(&h, "⚠ 保存エラー: ");
        let toast = drawn_toast_rect(&h, "コピーしました: ");
        let row = h.get_by_label("本文 1").rect();
        assert!(row.bottom() <= toast.top(), "{row:?} を {toast:?} が隠す");
    }

    /// 閉じかけの通知も件数に入るので、保存エラーの直後の通知が保存エラーを閉じないことを確かめる。
    #[test]
    fn toast_right_after_a_save_error_does_not_close_the_error() {
        let files = [("a.docx", 1), ("b.docx", 1)];
        let mut h = app_harness(min_window(), crate::test_support::state_with_hits(&files));
        h.run();
        h.state_mut().selected = Some(0);
        h.event(egui::Event::Copy);
        h.run_steps(3);
        let sender = h.state().csv_inbox.sender();
        drop(sender.send(CsvResult::CsvError("⚠ 保存エラー: x".to_owned())));
        // テストの 1 フレームは 0.25 秒で、閉じる動きが終わってしまうので、同じフレームに届ける。
        h.state_mut().selected = Some(1);
        h.event(egui::Event::Copy);
        h.run_steps(4);
        drawn_toast_rect(&h, "⚠ 保存エラー: ");
        assert_eq!(
            h.state().toasts.len(),
            2,
            "保存エラーと、2 回目のコピーが残る"
        );
    }

    /// Ctrl+C を押し続けると `Event::Copy` が繰り返し届く。同じ通知は積まない。
    #[test]
    fn holding_copy_shows_a_single_toast() {
        let mut state = crate::test_support::state_with_hits(&[("a.docx", 1)]);
        state.selected = Some(0);
        let mut h = app_harness(min_window(), state);
        h.run();
        for _ in 0..5 {
            h.event(egui::Event::Copy);
            h.step();
            assert_eq!(h.state().toasts.len(), 1);
        }
    }

    /// 詳細ペインの「場所をコピー」の通知も折り返す（Ctrl+C とは別のコード）。
    #[test]
    fn long_copy_toast_from_the_detail_pane_does_not_cover_the_pane() {
        let file = format!("{}a.docx", "とても長いフォルダ名/".repeat(20));
        let mut state = crate::test_support::state_with_hits(&[(file.as_str(), 1)]);
        state.selected = Some(0);
        let mut h = app_harness(default_window(), state);
        h.run();
        h.get_by_label(crate::detail_pane::DETAIL_COPY_LOCATION)
            .click();
        h.run_steps(8);
        let toast = drawn_toast_rect(&h, "コピーしました: ");
        assert!(
            toast.right() <= default_window().x - crate::detail_pane::DETAIL_PANE_WIDTH,
            "詳細ペインに重なる（{toast:?}）"
        );
    }

    #[test]
    fn done_toast_covers_no_controls() {
        for (size, stress) in [
            (default_window(), false),
            (min_window(), false),
            (min_window(), true),
        ] {
            let mut state = crate::test_support::state_with_hits(&[("a.docx", 3)]);
            state.selected = Some(0);
            send_done(&mut state);
            state.search.search_start_time = Some(std::time::Instant::now());
            state
                .search
                .skipped_files
                .push(("a.xlsx".into(), "壊れている".into()));
            if stress {
                apply_min_window_stress(&mut state);
            }
            let mut h = app_harness(size, state);
            // 出現のアニメーションを終わらせる（表示時間の 4 秒は超えない）。
            h.run_steps(4);
            // 進行中の線は背景の下端から 2px はみ出す。
            let mut toast = drawn_toast_rect(&h, "検索完了: ");
            toast.max.y += 2.0;
            let case = format!("{size:?} stress {stress} toast {toast:?}");

            assert!(
                egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(toast),
                "画面の外（{case}）"
            );
            // ステータスバーの背景（下端の、ほぼ全幅の低い矩形。ルートの余白が 8px ある）。
            let status_top = h
                .output()
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Rect(r)
                        if r.rect.width() >= size.x - 20.0
                            && r.rect.bottom() >= size.y - 10.0
                            && r.rect.height() < 60.0 =>
                    {
                        Some(r.rect.top())
                    }
                    _ => None,
                })
                .next()
                .expect("ステータスバーの背景が無い");
            assert!(
                toast.bottom() <= status_top,
                "ステータスバー（上端 {status_top}）に重なる（{case}）"
            );
            if size == default_window() {
                assert!(
                    toast.right() <= size.x - crate::detail_pane::DETAIL_PANE_WIDTH,
                    "詳細ペインに重なる（{case}）"
                );
            }
            // 1 行目より下にあれば、その上の入力部と結果ツールバーにも重ならない。
            // 詳細ペインにも同じ文が出るので、左にある方（結果の表の行）を取る。
            let row = h
                .query_all_by_label("本文 1")
                .map(|n| n.rect())
                .min_by(|a, b| a.left().total_cmp(&b.left()))
                .expect("結果の 1 行目が無い");
            assert!(
                row.bottom() <= toast.top(),
                "結果の 1 行目 {row:?} を隠す（{case}）"
            );
        }
    }

    // ─── 結果の保存 ───

    fn save_data_with_one_skip(dir: &std::path::Path) -> SaveData {
        let mut state = crate::test_support::state_with_hits(&[("a.docx", 2)]);
        state.refresh_view_order();
        let mut data = state.save_data();
        data.search_folder = dir.to_path_buf();
        data.skipped = vec![("b.docx".into(), "理由".into())];
        data
    }

    /// 検索の後に入力欄を書き換えても、保存する条件とスキップ一覧の基準は検索時のもの。
    /// 検証で止まって始まらなかった検索の条件にも変わらない。
    #[test]
    fn save_data_keeps_the_criteria_of_the_search_after_the_form_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = AppState::default();
        state.form.folder_path = dir.path().to_string_lossy().into_owned();
        state.form.search_pattern = "語".into();
        assert!(state.start_search());
        state.form.folder_path = "Z:\\別のフォルダ".into();
        state.form.search_pattern = "別の語".into();
        state.form.target_excel = false;
        assert!(!state.start_search(), "フォルダが無いので始まらない");

        let data = state.save_data();

        assert_eq!(data.search_folder, dir.path());
        assert_eq!(data.criteria.folder_path, dir.path().to_string_lossy());
        assert_eq!(data.criteria.search_pattern, "語");
        assert!(data.criteria.target_excel);
        assert_eq!(
            state.to_session().search_pattern,
            "別の語",
            "画面の条件は変えない"
        );
    }

    #[test]
    fn save_data_shares_the_results_instead_of_copying_them() {
        let mut state = crate::test_support::state_with_hits(&[("a.docx", 2)]);
        state.refresh_view_order();

        let data = state.save_data();

        assert!(data.results.ptr_eq(&state.search.results));
        assert_eq!(data.rows, [0, 1]);
    }

    /// 保存ダイアログを開いたまま次の検索を始めても、開いた時点の結果（絞り込み後）を保存する。
    #[test]
    fn save_data_keeps_the_results_of_when_it_was_taken_after_a_new_search() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = crate::test_support::state_with_hits(&[("a.docx", 2), ("b.docx", 1)]);
        state.result_filename_filter = "a.docx".into();
        state.refresh_view_order();
        let data = state.save_data();

        state.form.folder_path = dir.path().to_string_lossy().into_owned();
        state.form.search_pattern = "語".into();
        assert!(state.start_search());
        state.search.results = vec![one_result()].into();

        let notice = data.save(&dir.path().join("x.csv"), |_| panic!("確認する対象は無い"));

        assert!(
            matches!(&notice, Some(CsvResult::CsvSuccess(m)) if m.starts_with("保存完了 — 2件")),
            "{notice:?}"
        );
        let csv = std::fs::read_to_string(dir.path().join("x.csv")).unwrap();
        assert!(csv.contains("本文 1") && csv.contains("本文 2"), "{csv}");
        assert!(
            !csv.contains("本文 3") && !csv.contains("新しい結果"),
            "{csv}"
        );
    }

    fn one_result() -> office_grep::result::MatchResult {
        let state = crate::test_support::state_with_hits(&[("c.docx", 1)]);
        let mut r = state.search.results[0].clone();
        r.full_value = "新しい結果".into();
        r
    }

    /// 件数が変わらないフレームでは集計し直さず、件数かスキップの件数が変わると更新する。
    #[test]
    fn summary_is_recomputed_only_when_counts_change() {
        let state = crate::test_support::state_with_hits(&[("a.docx", 2)]);
        let mut h = crate::test_support::app_harness(crate::test_support::default_window(), state);
        h.run();
        let first = h.state().view_cache.summary.as_ref().unwrap().1.clone();
        assert_eq!(first.total_hits, 2);

        // 件数を変えずに中身を変える。集計し直していれば「2 ファイル」になる
        h.state_mut().search.results[1].file_path = "C:/tmp/other.docx".into();
        h.run();
        h.run();
        let second = h.state().view_cache.summary.as_ref().unwrap().1.clone();
        assert!(Arc::ptr_eq(&first, &second), "描画のたびに集計しない");
        assert!(h.query_by_label("1 ファイル").is_some());

        let added = h.state().search.results[0].clone();
        h.state_mut().search.results.push(added);
        h.run();
        assert!(h.query_by_label("3 件").is_some());
        assert_eq!(
            h.state()
                .view_cache
                .summary
                .as_ref()
                .unwrap()
                .1
                .matched_files,
            2
        );

        h.state_mut()
            .search
            .skipped_files
            .push(("x.docx".into(), "理由".into()));
        h.run();
        assert_eq!(
            h.state()
                .view_cache
                .summary
                .as_ref()
                .unwrap()
                .1
                .skipped_files,
            1
        );
    }

    #[test]
    fn declining_the_confirmation_writes_and_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x_スキップ.csv"), "old").unwrap();
        let mut data = save_data_with_one_skip(dir.path());
        data.skipped.clear();
        let mut asked = String::new();

        let notice = data.save(&dir.path().join("x.csv"), |message| {
            asked = message.to_owned();
            false
        });

        assert!(notice.is_none(), "通知しない: {notice:?}");
        assert!(asked.contains("x_スキップ.csv"), "{asked}");
        assert!(asked.contains("削除"), "{asked}");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["x_スキップ.csv"]);
        let old = std::fs::read_to_string(dir.path().join("x_スキップ.csv")).unwrap();
        assert_eq!(old, "old");
    }

    #[test]
    fn save_notice_names_the_results_csv_and_counts() {
        let dir = tempfile::tempdir().unwrap();
        let data = save_data_with_one_skip(dir.path());

        let notice = data.save(&dir.path().join("x"), |_| panic!("確認する対象は無い"));

        let Some(CsvResult::CsvSuccess(msg)) = notice else {
            panic!("{notice:?}");
        };
        assert_eq!(
            msg,
            format!(
                "保存完了 — 結果 2件、スキップ 1件\n保存先: {}",
                dir.path().join("x.csv").display()
            )
        );
        assert!(dir.path().join("x_スキップ.csv").exists());
    }

    #[test]
    fn save_after_confirmation_replaces_and_reports_without_skip_count() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x_条件.json"), "old").unwrap();
        let mut data = save_data_with_one_skip(dir.path());
        data.skipped.clear();

        let notice = data.save(&dir.path().join("x.csv"), |_| true);

        let Some(CsvResult::CsvSuccess(msg)) = notice else {
            panic!("{notice:?}");
        };
        assert!(msg.starts_with("保存完了 — 2件\n保存先: "), "{msg}");
        let json = std::fs::read_to_string(dir.path().join("x_条件.json")).unwrap();
        assert_ne!(json, "old");
    }

    /// リンクは、確認ダイアログを出す前に断る。
    #[test]
    fn save_refuses_a_linked_companion_file_before_asking() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        junction(&dir.path().join("x_条件.json"), &real);
        let data = save_data_with_one_skip(dir.path());

        let notice = data.save(&dir.path().join("x.csv"), |_| panic!("確認しない"));

        let Some(CsvResult::CsvError(message)) = notice else {
            panic!("{notice:?}");
        };
        assert!(message.starts_with("⚠ 保存エラー: "), "{message}");
        assert!(message.contains("x_条件.json"), "{message}");
        assert!(message.contains("リンク"), "{message}");
        assert!(!dir.path().join("x.csv").exists());
    }

    #[test]
    fn save_failure_is_reported_as_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("x.csv")).unwrap();
        let data = save_data_with_one_skip(dir.path());

        let notice = data.save(&dir.path().join("x.csv"), |_| true);

        assert!(
            matches!(&notice, Some(CsvResult::CsvError(m)) if m.starts_with("⚠ 保存エラー: ")),
            "{notice:?}"
        );
    }
}
