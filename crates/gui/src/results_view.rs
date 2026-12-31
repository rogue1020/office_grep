//! 結果表示（ファイル別グループ／一覧）と行選択（spec §3.1〜3.3、計画 D9・D10）。

use std::cell::Cell;
use std::path::Path;

use egui::{Align, Layout, RichText, Sense, Ui, UiBuilder};
use egui_table::TableDelegate;
use office_grep::app_logic::{
    GroupOrder, ResultColumn, ResultRow, SelectionMove, any_group_expanded, format_badge, kind_tag,
    location_copy_text, location_label, navigate_selection,
};
use office_grep::result::MatchResult;

use crate::app::{AppState, ViewMode};
use crate::widgets::build_row_highlight_job;

/// 行高。見出し行とヒット行で同じにする（DP-UI-1。spec §5 の予算 22〜24px）。
pub(crate) const ROW_HEIGHT: f32 = 24.0;
/// テーブルのヘッダー行の高さ。
const HEADER_HEIGHT: f32 = 24.0;

/// 見出し行の開閉記号（展開中・折りたたみ中）。
pub(crate) const GLYPH_EXPANDED: &str = "▼";
pub(crate) const GLYPH_COLLAPSED: &str = "▶";
/// 見出し行の開閉ボタンのアクセシブルな名前（見た目は上の記号）。テストもこの定数で引く。
pub(crate) const COLLAPSE_LABEL: &str = "グループを折りたたむ";
pub(crate) const EXPAND_LABEL: &str = "グループを展開する";
/// ファイル別表示の表ヘッダー（「該当箇所」列の右端）にある一括トグル。ラベルは現在の状態で切り替わる
/// （1 つでも開いていれば前者、全部閉じていれば後者）。上の個別トグルの名前とは別の文字列にしてある。
pub(crate) const COLLAPSE_ALL_LABEL: &str = "▼ すべて折りたたむ";
pub(crate) const EXPAND_ALL_LABEL: &str = "▶ すべて展開";

/// 結果がまだ無いときの案内文。描画とテスト（`input_panel`）で共有する。
/// ボタン名は `SEARCH_BUTTON_LABEL` から組み立てる（名前が変わっても食い違わない）。
pub(crate) fn empty_state_guide() -> String {
    let button = office_grep::search_controller::SEARCH_BUTTON_LABEL;
    format!("フォルダとキーワードを入力して「{button}」を押すか、Enter キーで検索できます")
}

/// 一覧のヘッダー「フォルダ」。テストがここで一覧の描画を判定する。
pub(crate) const LIST_HEADER_FOLDER: &str = "フォルダ";

/// 一覧表示の列定義 —（列, ヘッダー文字列, 既定幅）。
///
/// 既定幅はヘッダー文字が収まることを `default_column_widths_fit_their_headers` が検証する。
/// 注意: ユーザーがリサイズした列幅は egui_table が永続化するため、ここを変えても
/// 既存ユーザーの表示には反映されない（新規のみ。テーブルの ID を変えれば捨てられる）。
/// 並びは `ResultColumn::ALL` と一致していること（`result_columns_match_enum_order`）。
pub(crate) const LIST_COLUMNS: &[(ResultColumn, &str, f32)] = &[
    (ResultColumn::Format, "種別", 56.0),
    (ResultColumn::Folder, LIST_HEADER_FOLDER, 134.0),
    (ResultColumn::FileName, "ファイル", 144.0),
    (ResultColumn::Location, "場所", 100.0),
    (ResultColumn::MatchedTerms, "ヒットした語", 112.0),
    // 合計 796。既定ウィンドウ 1100 から詳細ペイン 300（T9）を引いた 800 に収める。
    (ResultColumn::Match, "該当箇所", 250.0),
];

/// グループ表示の列定義 —（ヘッダー文字列, 既定幅）。見出し行は `row_ui` が全列にまたがって描く。
pub(crate) const GROUPED_COLUMNS: &[(&str, f32)] = &[("場所", 120.0), ("該当箇所", 480.0)];

/// 実際に描く表示。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Effective {
    List,
    Grouped(GroupOrder),
}

/// 実際に描く表示。検索中はトグルに関係なく一覧（到着順）で描く（spec §3.1）。
/// 別案（検索中も到着順でグループ表示）にするには、検索中の腕を
/// `Effective::Grouped(GroupOrder::Arrival)` に替えるだけでよい。
pub(crate) fn effective_view(state: &AppState) -> Effective {
    match (state.search.is_running(), state.view_mode) {
        (true, _) => Effective::List,
        (false, ViewMode::List) => Effective::List,
        (false, ViewMode::Grouped) => Effective::Grouped(GroupOrder::Sorted),
    }
}

/// 結果テーブルのキー操作を受け付けるか（spec 2026-10-10 §2）。文字入力欄（フレーム先頭か現在）に
/// フォーカスがあるとき・ポップアップが開いているときは受け付けない。
/// `egui_wants_keyboard_input()` はどのウィジェットにフォーカスがあっても true なので使わない。
fn keys_enabled(ui: &Ui, state: &AppState) -> bool {
    let ctx = ui.ctx();
    !(state.text_edit_focused_at_frame_start
        || ctx.text_edit_focused()
        || egui::Popup::is_any_open(ctx))
}

/// ↑↓・PageUp/PageDown・Home/End で選択を動かす。動かしたら、スクロール先の行番号を返す。
///
/// egui は矢印キーでフォーカスを隣のウィジェットへ移す（`Memory::begin_pass` の
/// `FocusDirection`）。移動先はフレームの終わりに決まり、フォーカスが空なら何もしない
/// （`find_widget_in_direction` の `self.focused_widget?`）ので、ここでフォーカスを外す。
fn handle_move_keys(ui: &Ui, state: &mut AppState, view: Effective, page: usize) -> Option<usize> {
    let mv = ui.input_mut(|i| {
        [
            (egui::Key::ArrowUp, SelectionMove::Up),
            (egui::Key::ArrowDown, SelectionMove::Down),
            (egui::Key::PageUp, SelectionMove::PageUp(page)),
            (egui::Key::PageDown, SelectionMove::PageDown(page)),
            (egui::Key::Home, SelectionMove::Home),
            (egui::Key::End, SelectionMove::End),
        ]
        .into_iter()
        .find(|(key, _)| i.consume_key(egui::Modifiers::NONE, *key))
        .map(|(_, mv)| mv)
    })?;
    let rows: Vec<Option<usize>> = match view {
        Effective::List => state
            .view_cache
            .filtered_indices
            .iter()
            .map(|&i| Some(i))
            .collect(),
        Effective::Grouped(_) => state
            .view_cache
            .rows
            .iter()
            .map(|r| match r {
                ResultRow::Hit { index } => Some(*index),
                ResultRow::FileHeader { .. } => None,
            })
            .collect(),
    };
    let (index, row) = navigate_selection(&rows, state.selected, mv)?;
    state.selected = Some(index);
    let ctx = ui.ctx();
    if let Some(id) = ctx.memory(|m| m.focused()) {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
    // 該当箇所のクリックで残った幅 0 のラベル選択を解除する。残すと、次の Ctrl+C が
    // 場所ではなく前に選んだ行の該当箇所の全文になる（egui は範囲が空ならラベル全体をコピーする）。
    ctx.plugin::<egui::text_selection::LabelSelectionState>()
        .lock()
        .clear_selection();
    Some(row)
}

/// 選択行への操作（spec 2026-10-10 §2）。選択が絞り込み・折りたたみで隠れていても作用する
/// （隠れた選択を表示し続ける詳細ペインとそろえる。DP-UI-7）。
/// - Enter: どのウィジェットにもフォーカスがないときだけ、読み取り専用で開く
///   （Tab で寄せたセル上の Enter は、そのセルが処理する）。
/// - Ctrl+E: フォルダを開く。
/// - Ctrl+C: egui-winit は `Event::Copy` に変換し `Key::C` を出さないので、`Event::Copy` を見る。
///   ラベルの文字列を選んでいるときは、そちらのコピーに任せる。
fn handle_action_keys(ui: &Ui, state: &mut AppState) {
    let Some(r) = state.selected.and_then(|i| state.search.results.get(i)) else {
        return;
    };
    let path = r.file_path.clone();
    let copy = location_copy_text(r);
    let ctx = ui.ctx();
    let nothing_focused = ctx.memory(|m| m.focused().is_none());
    if nothing_focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
        open_file(state, &path, true, &mut false);
    }
    if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::E))
        && let Some(dir) = Path::new(&path).parent()
    {
        state.launch_path(dir);
    }
    let label_selected = ctx
        .plugin::<egui::text_selection::LabelSelectionState>()
        .lock()
        .has_selection();
    if !label_selected && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
        ctx.copy_text(copy.clone());
        state.show_copied_toast(ctx, copy);
    }
}

pub(crate) fn show(ui: &mut Ui, state: &mut AppState) {
    if state.search.results.is_empty() {
        // U-4: 未検索状態と「0件ヒット」を明確に区別
        ui.centered_and_justified(|ui| {
            if state.search.search_done {
                ui.label(
                    RichText::new("🔍 該当なし")
                        .size(15.0)
                        .italics()
                        .color(ui.visuals().weak_text_color()),
                );
            } else if !state.search.is_running() {
                ui.label(
                    RichText::new(empty_state_guide())
                        .size(13.0)
                        .italics()
                        .color(ui.visuals().weak_text_color()),
                );
            }
        });
        return;
    }

    // 表示順キャッシュは `draw_app` が描画前に更新済みだが、その後に描かれた結果ツールバーが
    // 表示の切り替え（トグル）・検索の中断を起こしうる。ここでもう一度、**描画より前に**更新し、
    // 描く表示とキャッシュを必ず一致させる（差がなければキー比較だけで済む）。
    // 行数は、この更新のあとの描画時点のキャッシュから読む。先に読んだ古い長さで
    // 空のキャッシュを添字で引くと panic する（`drilldown_button_starts_search_immediately`）。
    state.refresh_view_order();
    let view = effective_view(state);

    // キー操作は表を組み立てる前に処理する（`scroll_to_row` はビルダーの指定なので `.show()` より前）。
    let page = (((ui.available_height() - HEADER_HEIGHT) / ROW_HEIGHT).floor() as usize).max(1);
    let scroll_to = if keys_enabled(ui, state) {
        let row = handle_move_keys(ui, state, view, page);
        handle_action_keys(ui, state);
        row
    } else {
        None
    };

    let (num_rows, salt, columns) = match view {
        Effective::List => (
            state.view_cache.filtered_indices.len(),
            "results_list_v2",
            LIST_COLUMNS
                .iter()
                .map(|(col, _, width)| {
                    column(
                        *width,
                        (*col == ResultColumn::Match).then_some(PREVIEW_MIN_WIDTH),
                    )
                })
                .collect::<Vec<_>>(),
        ),
        Effective::Grouped(_) => (
            state.view_cache.rows.len(),
            "results_grouped_v2",
            GROUPED_COLUMNS
                .iter()
                .enumerate()
                .map(|(i, (_, width))| {
                    let last = i == GROUPED_COLUMNS.len() - 1;
                    column(*width, last.then(|| grouped_preview_min_width(ui)))
                })
                .collect::<Vec<_>>(),
        ),
    };

    // delegate ブロックで &mut AppState を返却してからソートを適用する
    let sort_col = {
        let mut body_viewport = ui.available_rect_before_wrap();
        body_viewport.min.y += HEADER_HEIGHT;
        let mut delegate = ResultsDelegate {
            state,
            view,
            body_viewport,
            sort_clicked: Cell::new(None),
            col_rights: Vec::new(),
            opened: false,
        };
        let mut table = egui_table::Table::new()
            .id_salt(salt)
            .num_rows(num_rows as u64)
            .columns(columns)
            .headers([egui_table::HeaderRow::new(HEADER_HEIGHT)]);
        if let Some(row) = scroll_to {
            // キーで選択を動かしたフレームだけ。マウスの選択ではスクロールしない（DP-UI-6）。
            table = table.scroll_to_row(row as u64, None);
        }
        // 列の区切り線は輪郭（3:1）より弱める。見出し行の帯を縦に貫くため（`theme::table_column_line_color`）。
        // セルの中身も同じ Ui に描かれるが、`noninteractive.bg_stroke` を使う部品（区切り線など）は置いていない。
        // `ui.scope` で包むと表の id（`TableState::id` は親 Ui の `make_persistent_id`）が変わり、永続化された
        // 列幅が読まれなくなる（ARCHITECTURE.md「永続化される UI 状態に注意」）ので、同じ Ui の色を描く間だけ
        // 差し替えて戻す。
        let soft = crate::theme::table_column_line_color(ui.visuals().dark_mode);
        let line = &mut ui.visuals_mut().widgets.noninteractive.bg_stroke.color;
        let saved = std::mem::replace(line, soft);
        table.show(ui, &mut delegate);
        ui.visuals_mut().widgets.noninteractive.bg_stroke.color = saved;
        // 列の右端（リサイズ用の線の位置）。次のフレームの `row_ui` が当たり判定の除外に使う。
        let rights = std::mem::take(&mut delegate.col_rights);
        ui.data_mut(|d| d.insert_temp(col_edges_id(), rights));
        delegate.sort_clicked.get()
    };

    if let Some(col) = sort_col {
        if state.sort_column == Some(col) {
            state.sort_ascending.toggle();
        } else {
            state.sort_column = Some(col);
            state.sort_ascending = true;
        }
    }
}

/// 見出し行でフォルダに与える幅の下限。これより狭いときはフォルダを出さず、ファイル名を優先する
/// （「…」と `\` が読める最小の幅）。
const FOLDER_MIN_WIDTH: f32 = 24.0;

/// 該当箇所列の下限幅（畳まれると用をなさないので厚めに取る）。
const PREVIEW_MIN_WIDTH: f32 = 120.0;

fn text_width(ui: &Ui, text: &str, style: &egui::TextStyle) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            style.resolve(ui.style()),
            egui::Color32::WHITE,
        )
        .size()
        .x
}

/// ファイル別表示の該当箇所列の下限幅。列名と一括トグル（広い方のラベル）が重ならないよう、
/// 列名の幅 + 間隔 + ボタン幅 + セル内の余白を確保する（egui_table は初回に列を中身へ縮めて
/// 下限で止めるが、ヘッダーは幅を要求しないため、下限で確保しないと重なる）。
fn grouped_preview_min_width(ui: &Ui) -> f32 {
    let name = GROUPED_COLUMNS.last().map_or("", |(n, _)| *n);
    let name_w = text_width(ui, name, &egui::TextStyle::Body);
    let btn_w = [COLLAPSE_ALL_LABEL, EXPAND_ALL_LABEL]
        .iter()
        .map(|l| text_width(ui, l, &egui::TextStyle::Button))
        .fold(0.0, f32::max)
        + 2.0 * ui.spacing().button_padding.x;
    let gap = ui.spacing().item_spacing.x;
    // セル内の余白（左右）は余裕を見て 2 * 8。
    (name_w + gap + 8.0 + btn_w + 16.0).max(PREVIEW_MIN_WIDTH)
}

/// 列の定義。`preview_min` は該当箇所列の下限（それ以外は None で 40）。
fn column(width: f32, preview_min: Option<f32>) -> egui_table::Column {
    let min = preview_min.unwrap_or(40.0);
    egui_table::Column::new(width)
        .range(min..=f32::INFINITY)
        .resizable(true)
}

/// egui_table は、固定列（sticky）の領域でも `row_ui` を呼ぶ（0.11 の見出しは 1 回だけだが、判定は共通で害がない）。固定列を使わない
/// このテーブルでは、その領域の描画幅は 0 で、見えないのに同じ部品が二重に作られ、
/// 1 クリックが二度処理される（開閉が元に戻る）。幅 0 の領域では何も描かない。
fn is_empty_region(ui: &Ui) -> bool {
    ui.clip_rect().width() <= 0.0
}

/// 行の矩形。列幅の合計が表示領域より狭いときは、表示領域の右端まで広げる
/// （背景・選択の帯・見出しの「N 件」を、窓幅いっぱいに揃えるため）。
fn full_row_rect(ui: &Ui) -> egui::Rect {
    let mut rect = ui.max_rect();
    rect.max.x = rect.max.x.max(ui.clip_rect().max.x);
    rect
}

struct ResultsDelegate<'a> {
    state: &'a mut AppState,
    /// 表の本体（見出し行を除く）の見える範囲。`row_ui` がクリップをこれに戻す。
    body_viewport: egui::Rect,
    view: Effective,
    sort_clicked: Cell<Option<ResultColumn>>,
    /// このフレームに描いたセルの右端（重複なし）。
    col_rights: Vec<f32>,
    /// このフレームで、すでにファイルを開いたか。同じ入力（行とセルの両方が受ける右ダブルクリックなど）で
    /// 二重に開かないための印（`OfficeOpener::open` に重複防止は無く、Excel は `/x` で新しい窓を起動する）。
    opened: bool,
}

fn col_edges_id() -> egui::Id {
    egui::Id::unique("results_view_col_edges")
}

#[cfg(test)]
/// 表の表示領域（スクロール領域の見える範囲）。`row_ui` が毎フレーム記録し、テストが
/// 除外帯の位置を求めるために読む。
fn viewport_id() -> egui::Id {
    egui::Id::unique("results_view_viewport")
}

/// ポインタが「行の地の部分」の上にあるか。選択・ダブルクリックで開く判定の共通部品。
///
/// 採った方法は (b) 幾何的な除外。`Context::rect_contains_pointer` は矩形とレイヤーしか見ず、
/// 上に重なったウィジェットを見ない。egui に「最前面のウィジェット」を尋ねる公開 API は無く、
/// 行矩形の `interact` は D10 のとおり使えない。そこで、行の上に重なる次の 3 つを除く。
/// - 列のリサイズ用の線（`resize_grab_radius_side` の当たり判定。全行にかかる）。
/// - 右端の縦スクロールバー（`full_row_rect` が行を表示領域の右端まで広げているため）。
/// - 下端の横スクロールバー（`SplitScroll` は縦横ともスクロールでき、列は中身の幅まで広がるので
///   実データでは横バーが出る）。
///
/// 注意:
/// - 帯の幅は `bar_width + bar_inner_margin + bar_outer_margin`。実際の当たり判定（`bar_width`）
///   より 4px ほど広く、バーが出ていないときも除外する（バーの有無は egui の内部状態で、ここから
///   は見えない。誤りは常に「開かない・選択しない」側に倒れる）。
/// - 列の右端は前フレームのセルの位置。列の幅を変えた直後・横スクロールした直後・表示を切り替えた
///   直後の 1 フレームは境界の位置が古い。そのとき、古い位置の近くでは「開かない・選択しない」
///   側に誤り（安全側）、新しい境界の上では 1 フレームだけ除外が漏れうる。後者は列の幅を変えた
///   直後などに限られ、次のフレームで直るので許容する。
fn pointer_on_row(ui: &Ui, row: egui::Rect) -> bool {
    let visible = row.intersect(ui.clip_rect());
    let bar = &ui.spacing().scroll;
    let strip = bar.bar_width + bar.bar_inner_margin + bar.bar_outer_margin;
    let area = egui::Rect::from_min_max(
        visible.min,
        egui::pos2(visible.max.x - strip, visible.max.y),
    );
    if !ui.rect_contains_pointer(area) {
        return false;
    }
    let Some(p) = ui.input(|i| i.pointer.latest_pos()) else {
        return false;
    };
    // 下端の帯は、横にはみ出している（列の幅の合計 = 行の幅 > 表示幅）ときだけ除外する。
    // はみ出していなければ横バーは無く、末尾までスクロールした最終行は表示領域の下端に接するので、
    // 常に除外すると最終行の下側が押せなくなる（D10）。右端までスクロールしても行の幅は変わらないので、
    // 「最大の右端 > 表示領域の右端」ではなくこちらで判定する。
    // 帯は行ではなく表示領域（clip）の下端から測る（行の下半分を除外しない）。
    let overflows_x = ui.max_rect().width() > ui.clip_rect().width() + 0.5;
    if overflows_x && p.y > ui.clip_rect().max.y - strip {
        return false;
    }
    let grab = ui.style().interaction.resize_grab_radius_side;
    let rights: Vec<f32> = ui.data(|d| d.get_temp(col_edges_id())).unwrap_or_default();
    !rights.iter().any(|x| (p.x - x).abs() <= grab)
}

impl ResultsDelegate<'_> {
    /// 行の縞・選択背景を塗り、クリックで選択する（ヒット行の共通処理。計画 D10）。
    ///
    /// 選択は行矩形の `interact` ではなく、ポインタが行の中にあるかで見る。egui はクリックを
    /// 上に重なったウィジェット（場所のリンク・該当箇所のラベル）に渡すので、行矩形の
    /// `interact` では、そこを押したときに選択できない。
    fn paint_hit_row(&mut self, ui: &mut Ui, row_nr: u64, index: usize) {
        let rect = full_row_rect(ui);
        if ui.input(|i| i.pointer.primary_clicked()) && pointer_on_row(ui, rect) {
            self.state.selected = Some(index);
        }
        // 縞は一覧だけ（グループ表示は見出し行の帯で区切る）
        if matches!(self.view, Effective::List) && row_nr % 2 == 1 {
            ui.painter()
                .rect_filled(rect, 0.0, ui.visuals().faint_bg_color);
        }
        if self.state.selected == Some(index) {
            ui.painter().rect_filled(
                rect,
                0.0,
                crate::theme::selected_row_fill(ui.visuals().dark_mode),
            );
            // 色だけで示さないよう、行頭にバーを添える
            let bar = egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height()));
            ui.painter()
                .rect_filled(bar, 0.0, ui.visuals().strong_text_color());
        }
    }

    /// ヒット行のダブルクリックで開く。右ボタンは Office ファイルだけ編集可能として開く。
    /// `left`: 左ダブルクリックも行で受ける（グループ表示。一覧は各セルが受ける）。
    fn open_on_row_double_click(&mut self, ui: &Ui, index: usize, left: bool) {
        let rect = full_row_rect(ui);
        let (dbl_left, dbl_right) = ui.input(|i| {
            (
                i.pointer
                    .button_double_clicked(egui::PointerButton::Primary),
                i.pointer
                    .button_double_clicked(egui::PointerButton::Secondary),
            )
        });
        if !(left && dbl_left || dbl_right) || !pointer_on_row(ui, rect) {
            return;
        }
        let Some(r) = self.state.search.results.get(index) else {
            return;
        };
        let path = r.file_path.clone();
        if left && dbl_left {
            open_file(self.state, &path, true, &mut self.opened);
        } else if dbl_right && office_grep::office_opener::is_office_file(Path::new(&path)) {
            open_file(self.state, &path, false, &mut self.opened);
        }
    }

    /// グループの見出し行。全列にまたがって描く（`cell_ui` は何も描かない）。
    fn file_header_ui(&mut self, ui: &mut Ui, first: usize, count: usize, collapsed: bool) {
        let Some(r) = self.state.search.results.get(first) else {
            return;
        };
        let file_path = r.file_path.clone();
        let (folder, fname) = split_file_name(&r.file_name);
        let rect = full_row_rect(ui);
        ui.painter()
            .rect_filled(rect, 0.0, ui.visuals().faint_bg_color);

        // 右寄せの「N 件」を先に置き、その左端までを左の部品に使う。基準は行の矩形ではなく
        // 表の表示領域の右端（行は列の幅の合計まで広がり、横スクロールしないと右端が見えない）。
        let mut anchor = rect;
        anchor.max.x = rect.max.x.min(ui.clip_rect().max.x).max(rect.min.x);
        let subdued = crate::theme::subdued_text_color(ui.visuals().dark_mode);
        let count_left = ui
            .scope_builder(
                UiBuilder::new()
                    .max_rect(anchor.shrink2(egui::vec2(8.0, 0.0)))
                    .layout(Layout::right_to_left(Align::Center)),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{count} 件"))
                                .size(crate::theme::TABLE_FONT_SIZE)
                                .color(subdued),
                        )
                        .selectable(false),
                    )
                    .rect
                    .left()
                },
            )
            .inner;
        let left = egui::Rect::from_min_max(
            rect.min + egui::vec2(8.0, 0.0),
            egui::pos2((count_left - 8.0).max(rect.min.x + 8.0), rect.max.y),
        );
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(left)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                // ▼/▶（1 クリックで開閉するのでホバー時の下線＋PointingHand。計画 D9）
                let (glyph, name, hover) = if collapsed {
                    (
                        GLYPH_COLLAPSED,
                        EXPAND_LABEL,
                        "クリックでこのファイルのヒットを表示",
                    )
                } else {
                    (
                        GLYPH_EXPANDED,
                        COLLAPSE_LABEL,
                        "クリックでこのファイルのヒットを折りたたむ",
                    )
                };
                let toggle = ui
                    .add(
                        egui::Label::new(RichText::new(glyph).size(crate::theme::TABLE_FONT_SIZE))
                            .selectable(false)
                            .sense(Sense::click()),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(hover);
                underline_when_active(ui, &toggle, ui.visuals().text_color());
                toggle.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                scroll_into_view_on_key_focus(ui, &toggle);
                if toggle.clicked() {
                    if collapsed {
                        self.state.collapsed.remove(&file_path);
                    } else {
                        self.state.collapsed.insert(file_path.clone());
                    }
                    self.state.collapsed_rev += 1;
                }
                format_badge_ui(ui, format_badge(&file_path));
                // 「フォルダ\ → ファイル名」の順。幅が足りないときはファイル名を優先する:
                // `Label::truncate` は残りの幅いっぱいを使うので、フォルダを先に置くとファイル名が
                // 押し出される。ファイル名の幅を先に測り、フォルダには残りだけを与えて省略させる。
                if !folder.is_empty() {
                    let mut font = egui::TextStyle::Body.resolve(ui.style());
                    font.size = crate::theme::TABLE_FONT_SIZE;
                    let name_width = ui
                        .painter()
                        .layout_no_wrap(fname.clone(), font, egui::Color32::PLACEHOLDER)
                        .size()
                        .x;
                    let folder_width = ui.available_width() - name_width.ceil() - 1.0;
                    // 区切りの `\` はフォルダ側の文字列に含める。フォルダとファイル名の間は隙間なし。
                    // 残りが「…」も出せないほど狭いときはフォルダを出さない（ファイル名が先）。
                    if folder_width >= FOLDER_MIN_WIDTH {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.scope(|ui| {
                            ui.set_max_width(folder_width);
                            // `C:\` のようにすでに `\` で終わるときは重ねない
                            let label = if folder.ends_with('\\') {
                                folder.clone()
                            } else {
                                format!("{folder}\\")
                            };
                            folder_link(ui, self.state, &file_path, &label, true);
                        });
                    }
                }
                // 直前のフォルダ名は幅によって出入りし、親の自動 id カウンタを 1 つ消費する。
                // ファイル名の id がずれてフォーカスが外れないよう、結果の番号で id を固定する
                // （`with_stable_id` と同じ理由）。
                with_stable_id(
                    ui,
                    egui::Id::unique(("results_header_file_name", first)),
                    |ui| file_name_link(ui, self.state, &file_path, &fname, true, &mut self.opened),
                );
            },
        );
    }

    /// 全ファイルの一括折りたたみ／展開ボタン。見えている行に開いたグループが 1 つでもあれば
    /// 「折りたたむ」側、全部閉じていれば「展開」側（判定は `any_group_expanded`）。
    fn bulk_toggle_ui(&mut self, ui: &mut Ui, name_right: f32) {
        let expanded = any_group_expanded(&self.state.view_cache.rows);
        let (label, hover) = if expanded {
            (
                COLLAPSE_ALL_LABEL,
                "すべてのファイルのヒットを折りたたむ（絞り込みで見えていないファイルも含む）",
            )
        } else {
            (EXPAND_ALL_LABEL, "すべてのファイルのヒットを表示する")
        };
        // 基準は列の右端ではなく表の表示領域の右端（列は中身の幅まで広がり、列の右端は画面外になる。
        // 見出し行の「N 件」と同じ考え方）。左端は列名の右に取る。重ならないことは列の下限
        // （`grouped_preview_min_width`）で保証するが、場所列が広く該当箇所列の一部しか見えない
        // ときは、見えている幅が足りずボタンが列名にかぶりうる。
        let rect = ui.max_rect();
        let right = rect.max.x.min(ui.clip_rect().max.x);
        let left = (name_right + 8.0).min(right);
        let area =
            egui::Rect::from_min_max(egui::pos2(left, rect.min.y), egui::pos2(right, rect.max.y));
        let clicked = ui
            .scope_builder(
                // 明示 id で固定する: 列見出しの中身の自動 id はルートの詳細ペインの出入りで
                // ずれ、フォーカスが外れる（`with_stable_id` と同じ理由）。ボタンは 1 つだけ。
                UiBuilder::new()
                    .scope_id(egui::Id::unique("results_bulk_toggle"))
                    .max_rect(area)
                    .layout(Layout::right_to_left(Align::Center)),
                |ui| ui.small_button(label).on_hover_text(hover).clicked(),
            )
            .inner;
        if clicked {
            if expanded {
                self.state.collapse_all_groups();
            } else {
                self.state.expand_all_groups();
            }
        }
    }

    fn list_cell_ui(&mut self, ui: &mut Ui, col_nr: usize, idx: usize) {
        let Some(r) = self.state.search.results.get(idx) else {
            return;
        };
        let file_path = r.file_path.clone();
        let (folder, fname) = split_file_name(&r.file_name);
        // 列の追加時にここが非網羅になってコンパイルエラーになるよう、
        // `col_nr` は境界で `ResultColumn` に変換してから分岐する。
        let Some(col) = ResultColumn::from_index(col_nr) else {
            return;
        };
        match col {
            ResultColumn::Format => format_badge_ui(ui, format_badge(&file_path)),
            ResultColumn::Folder => {
                if !folder.is_empty() {
                    folder_link(ui, self.state, &file_path, &folder, false);
                }
            }
            ResultColumn::FileName => {
                file_name_link(ui, self.state, &file_path, &fname, false, &mut self.opened)
            }
            ResultColumn::Location => location_cell(ui, r),
            ResultColumn::MatchedTerms => {
                ui.add(
                    egui::Label::new(
                        RichText::new(r.matched_terms_label()).size(crate::theme::TABLE_FONT_SIZE),
                    )
                    .selectable(false),
                );
            }
            ResultColumn::Match => match_cell(ui, r),
            // ワイルドカード腕を足さないこと。列を追加したときにここが非網羅になって
            // コンパイルエラーになるのが enum 化の目的。
        }
    }
}

impl TableDelegate for ResultsDelegate<'_> {
    fn header_cell_ui(&mut self, ui: &mut Ui, cell: &egui_table::HeaderCellInfo) {
        if is_empty_region(ui) {
            return;
        }
        match self.view {
            Effective::List => {
                let Some((col, name, _)) = LIST_COLUMNS.get(cell.col_range.start) else {
                    return;
                };
                // ソート可否は列の性質で決める（位置関係ではなく）。
                if col.is_sortable() {
                    let ind = if self.state.sort_column == Some(*col) {
                        if self.state.sort_ascending {
                            " ▲"
                        } else {
                            " ▼"
                        }
                    } else {
                        ""
                    };
                    // ヘッダーセルの中身の自動 id は、ルートで出入りする詳細ペインの分だけずれて
                    // フォーカスが外れる。列で id を固定する（`with_stable_id` と同じ理由）。
                    let clicked =
                        with_stable_id(ui, egui::Id::unique(("results_list_header", *col)), |ui| {
                            ui.button(format!("{name}{ind}")).clicked()
                        });
                    if clicked {
                        self.sort_clicked.set(Some(*col));
                    }
                } else {
                    ui.strong(*name);
                }
            }
            Effective::Grouped(_) => {
                if let Some((name, _)) = GROUPED_COLUMNS.get(cell.col_range.start) {
                    let name_right = ui.strong(*name).rect.right();
                    // 最後の列（該当箇所）のヘッダー右端に、全ファイルの一括トグル。
                    if cell.col_range.start + 1 == GROUPED_COLUMNS.len() {
                        self.bulk_toggle_ui(ui, name_right);
                    }
                }
            }
        }
    }

    fn row_ui(&mut self, ui: &mut Ui, row_nr: u64) {
        if is_empty_region(ui) {
            return;
        }
        // egui_table 0.11 は本体のクリップを「見える範囲 ∩ 列幅の合計」に狭めた。行の背景・
        // 「N 件」・スクロールバーの除外帯は見える範囲を基準にするので、この行の Ui だけ戻す。
        ui.set_clip_rect(self.body_viewport);
        // テストが除外帯の位置を求めるための記録（本番では不要なのでテストビルドだけ）。
        #[cfg(test)]
        ui.data_mut(|d| d.insert_temp(viewport_id(), ui.clip_rect()));
        match self.view {
            Effective::List => {
                let Some(&index) = self.state.view_cache.filtered_indices.get(row_nr as usize)
                else {
                    return;
                };
                self.paint_hit_row(ui, row_nr, index);
                // 一覧の行: 右ダブルクリックで編集可能として開く（左は各セルが受ける）
                self.open_on_row_double_click(ui, index, false);
            }
            Effective::Grouped(_) => match self.state.view_cache.rows.get(row_nr as usize).copied()
            {
                Some(ResultRow::FileHeader {
                    first,
                    count,
                    collapsed,
                }) => with_stable_id(ui, egui::Id::unique(("results_header", first)), |ui| {
                    self.file_header_ui(ui, first, count, collapsed)
                }),
                Some(ResultRow::Hit { index }) => {
                    self.paint_hit_row(ui, row_nr, index);
                    // 行のダブルクリックで、左は読み取り専用、右は編集可能として開く
                    // （見出し行は対象外。spec §3.3）
                    self.open_on_row_double_click(ui, index, true);
                }
                None => {}
            },
        }
    }

    fn cell_ui(&mut self, ui: &mut Ui, cell: &egui_table::CellInfo) {
        let right = ui.max_rect().right();
        if !self.col_rights.iter().any(|x| (x - right).abs() < 0.5) {
            self.col_rights.push(right);
        }
        match self.view {
            Effective::List => {
                let Some(&idx) = self
                    .state
                    .view_cache
                    .filtered_indices
                    .get(cell.row_nr as usize)
                else {
                    return;
                };
                let id = egui::Id::unique(("results_list_cell", idx, cell.col_nr));
                with_stable_id(ui, id, |ui| self.list_cell_ui(ui, cell.col_nr, idx));
            }
            Effective::Grouped(_) => {
                let Some(ResultRow::Hit { index }) = self
                    .state
                    .view_cache
                    .rows
                    .get(cell.row_nr as usize)
                    .copied()
                else {
                    return; // 見出し行は `row_ui` が描く
                };
                let Some(r) = self.state.search.results.get(index) else {
                    return;
                };
                let id = egui::Id::unique(("results_grouped_cell", index, cell.col_nr));
                with_stable_id(ui, id, |ui| match cell.col_nr {
                    0 => {
                        ui.add_space(14.0); // 見出しの下に入れ子に見せる
                        location_cell(ui, r);
                        if let Some(tag) = kind_tag(r) {
                            ui.add(
                                egui::Label::new(RichText::new(tag).small().color(
                                    crate::theme::subdued_text_color(ui.visuals().dark_mode),
                                ))
                                .selectable(false),
                            );
                        }
                    }
                    _ => match_cell(ui, r),
                });
            }
        }
    }

    fn default_row_height(&self) -> f32 {
        ROW_HEIGHT
    }
}

// ─── セルの部品 ───

/// 相対パス（`file_name`）をフォルダとファイル名に分ける。
pub(crate) fn split_file_name(file_name: &str) -> (String, String) {
    let path = Path::new(file_name);
    let folder = path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let fname = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    (folder, fname)
}

/// 形式バッジ（`XLS` など）。色だけで区別せず、文字を主にする。
pub(crate) fn format_badge_ui(ui: &mut Ui, label: &str) {
    let (fg, fill) = crate::theme::format_badge_colors(label, ui.visuals().dark_mode);
    egui::Frame::NONE
        .fill(fill)
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(label).small().color(fg)).selectable(false));
        });
}

/// 表のセルの部品がキーボードでフォーカスを受けたら、上下 2 行ぶん広げた矩形が見えるまでスクロールする。
///
/// なぜ必要か: egui_table は見えている行しか描かない（仮想化）。描かれない行の部品はそのフレームに
/// 存在せず Tab の候補にならないので、表示範囲の端で Tab を押すと次の行へ進めず、フォーカスが
/// 表の外へ抜ける。egui はキーボードでフォーカスした部品を自動ではスクロールしない。
/// 隣の行が少しでも見えていれば egui_table が描くので、余白を付けて見せれば
/// 通常の Tab / Shift+Tab がそのまま進める。
///
/// 余白を 2 行にするのは、Tab を押しっぱなしにしたとき、スクロールのアニメーションが終わる前に
/// 次のリピートが来るため。余白が 1 行だと、表示領域の端が行のどこで切れるか（ウィンドウの高さ）
/// によっては隣の行がまだ描かれておらず、フォーカスが表の外へ抜けた（ファイル別で、高さ 690〜740 の
/// 2px 刻みのうち 14 通り。`held_tab_keeps_up_at_every_window_height_*`）。代わりに、Tab での
/// スクロールが 1 行早く始まる。
///
/// 上側だけ見出し行の高さも足す: 表のスクロール領域は、上端に固定された見出し行の裏まで含む。
/// 見出しの裏に隠れた行も領域の中と見なされてスクロールしないため、Shift+Tab が見出しの裏の行へ
/// 進み、その先で表の外へ抜けていた。egui_table の `scroll_to_rows` も同じ理由で見出しの高さを
/// 差し引いている（`table.rs` の `sticky_height`）。
///
/// なぜマウスでは動かさないか: 下端に半分見えている行をダブルクリックするとき、1 回目の
/// クリックでスクロールすると 2 回目が別の行に当たる。ポインタのボタンが押されている
/// フレームは対象外にする。
fn scroll_into_view_on_key_focus(ui: &Ui, resp: &egui::Response) {
    if !resp.gained_focus() || ui.input(|i| i.pointer.any_pressed() || i.pointer.any_down()) {
        return;
    }
    let mut rect = resp.rect.expand2(egui::vec2(0.0, 2.0 * ROW_HEIGHT));
    rect.min.y -= HEADER_HEIGHT;
    ui.scroll_to_rect(rect, None);
}

/// ダブルクリック、または Tab で寄せて Enter。
/// Enter は focus 中の擬似クリックとして届く。マウスの単クリックで誤って開かないよう、
/// キー押下を伴う場合だけ開く。
fn activated(ui: &Ui, resp: &egui::Response) -> bool {
    resp.double_clicked() || (resp.clicked() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
}

/// ファイル名（ダブルクリックで開くのでホバー時の下線のみ・カーソルは既定。計画 D9）。
///
/// `in_header`: 見出し行では残り幅に合わせて省略する。表のセルでは省略しない
/// （egui_table は初回に各列を中身の幅へ合わせるため、省略すると列が下限幅に潰れる）。
fn file_name_link(
    ui: &mut Ui,
    state: &mut AppState,
    file_path: &str,
    fname: &str,
    in_header: bool,
    opened: &mut bool,
) {
    let is_office = office_grep::office_opener::is_office_file(Path::new(file_path));
    let hover = if is_office {
        "ダブルクリック: 読み取り専用で開く\n右ダブルクリック: 編集可能で開く"
    } else {
        "ダブルクリックで開く"
    };
    // selectable(true) は select_sense から FOCUSABLE を外すため Tab で到達できない。
    // click sense にしてキーボード経路を得る（代償としてファイル名のテキスト選択は失われる）。
    let mut label = egui::Label::new(RichText::new(fname).size(crate::theme::TABLE_FONT_SIZE))
        .selectable(false)
        .sense(Sense::click());
    if in_header {
        label = label.truncate();
    }
    let resp = ui.add(label).on_hover_text(hover);
    underline_when_active(ui, &resp, ui.visuals().text_color());
    scroll_into_view_on_key_focus(ui, &resp);
    if activated(ui, &resp) {
        open_file(state, file_path, true, opened);
    } else if resp.double_clicked_by(egui::PointerButton::Secondary) && is_office {
        open_file(state, file_path, false, opened);
    }
}

/// 押せる文字（▼/▶・フォルダ・ファイル名・場所）の下線。ポインタを載せたときとキーボードで
/// フォーカスしたときだけ、文字の下端に引く（計画 D9 の「押せる」手がかり）。常時引くと、表の
/// ほぼすべてのセルに下線が並んで本文が読みにくくなるため。色は文字と同じ。
fn underline_when_active(ui: &Ui, resp: &egui::Response, color: egui::Color32) {
    if resp.hovered() || resp.has_focus() {
        let y = resp.rect.bottom() - 1.0;
        ui.painter()
            .hline(resp.rect.x_range(), y, egui::Stroke::new(1.0, color));
    }
}

/// セル・見出し行の中身を、結果の番号から作った明示 id の子 Ui で描く。
///
/// egui_table は行・セルの Ui を `id_salt` で作るので（`IdSource::Child`）、中の部品の自動 id に
/// 「表示範囲の先頭から何番目か」が混ざる。スクロールで先頭行が変わる・詳細ペインが出入りすると
/// id がずれ、Tab で寄せたセルのフォーカスが外れる。明示 id なら中の自動 id はそれだけで決まる。
/// 行番号ではなく結果の番号を使うのは、並べ替え・絞り込みで行番号が変わっても同じ結果を指すため。
fn with_stable_id<R>(ui: &mut Ui, id: egui::Id, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(UiBuilder::new().scope_id(id), add).inner
}

/// フォルダ（ダブルクリックでエクスプローラー。ホバー時の下線のみ・カーソルは既定。計画 D9）。
fn folder_link(ui: &mut Ui, state: &AppState, file_path: &str, folder: &str, in_header: bool) {
    let color = if in_header {
        crate::theme::subdued_text_color(ui.visuals().dark_mode)
    } else {
        ui.visuals().text_color()
    };
    let text = RichText::new(folder)
        .size(crate::theme::TABLE_FONT_SIZE)
        .color(color);
    let mut label = egui::Label::new(text)
        .selectable(false)
        .sense(Sense::click());
    if in_header {
        label = label.truncate();
    }
    let resp = ui.add(label).on_hover_text(format!(
        "ダブルクリックでこのファイルのあるフォルダを開く\n{file_path}"
    ));
    underline_when_active(ui, &resp, color);
    scroll_into_view_on_key_focus(ui, &resp);
    if activated(ui, &resp)
        && let Some(dir) = Path::new(file_path).parent()
    {
        state.launch_path(dir);
    }
}

/// 場所（1 クリックでコピーするのでホバー時の下線＋PointingHand）。コピー文字列は `location_copy_text`。
///
/// sense を付けないと Label の既定は `Sense::hover()` のままで `clicked()` が永久に false に
/// なる。表示ラベルが空の行は押せる文字が無いので、`コピー` を italics で出す
/// （弱調はサイズ・italics・配置で表現する。theme.rs のとおり色は足さない）。
fn location_cell(ui: &mut Ui, r: &MatchResult) {
    let copy = location_copy_text(r);
    let label = location_label(r);
    let text = if label.is_empty() {
        RichText::new("コピー")
            .size(crate::theme::TABLE_FONT_SIZE)
            .italics()
    } else {
        RichText::new(&label).size(crate::theme::TABLE_FONT_SIZE)
    };
    let resp = ui
        .add(
            egui::Label::new(text)
                .selectable(false)
                .sense(Sense::click()),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("クリックでコピー: {copy}"));
    underline_when_active(ui, &resp, ui.visuals().text_color());
    scroll_into_view_on_key_focus(ui, &resp);
    if resp.clicked() {
        ui.ctx().copy_text(copy);
    }
}

/// 該当箇所（テキスト選択・コピー可）。
fn match_cell(ui: &mut Ui, r: &MatchResult) {
    let job = build_row_highlight_job(&r.highlighted, ui.visuals());
    ui.add(egui::Label::new(job).selectable(true));
}

/// ファイルを開く。Office は `open_office`（読み取り専用／編集可能）、それ以外は `open_path`。
/// 実行系の拡張子（`.bat` など）は、ファイルでなく親フォルダを `open_path` に渡す（S-15）。
/// `opened`: このフレームで開いていれば何もしない（1 回の入力で開くのは 1 回だけ）。
pub(crate) fn open_file(state: &mut AppState, file_path: &str, read_only: bool, opened: &mut bool) {
    if std::mem::replace(opened, true) {
        return;
    }
    let p = Path::new(file_path);
    if office_grep::office_opener::is_office_file(p) {
        state.launch_office(p, read_only);
    } else if office_grep::app_logic::is_executable_file(p) {
        // S-15: 実行系のファイルは OS の関連付けで開くと実行されるため、親フォルダを開く。
        if let Some(dir) = p.parent() {
            state.launch_path(dir);
        }
    } else {
        state.launch_path(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::results_toolbar::{VIEW_GROUPED_LABEL, VIEW_LIST_LABEL};
    use crate::test_support::{
        app_harness, copied_text, default_window, double_click_at, min_window, state_with_hits,
    };
    use egui_kittest::kittest::Queryable;

    /// 直近フレームで、`text` と全文が一致する文字に下線が引かれているか。
    /// 下線は、文字の書式（`TextFormat::underline`）か、文字の下端に沿った横線のどちらでもよい。
    fn drawn_underlined(h: &egui_kittest::Harness<'static, AppState>, text: &str) -> bool {
        fn texts(shape: &egui::epaint::Shape, text: &str, out: &mut Vec<(egui::Rect, bool)>) {
            match shape {
                egui::epaint::Shape::Text(t) if t.galley.text() == text => {
                    let styled = t
                        .galley
                        .job
                        .sections
                        .iter()
                        .any(|s| s.format.underline.width > 0.0);
                    out.push((t.visual_bounding_rect(), styled));
                }
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| texts(s, text, out)),
                _ => {}
            }
        }
        fn hlines(shape: &egui::epaint::Shape, out: &mut Vec<[egui::Pos2; 2]>) {
            match shape {
                egui::epaint::Shape::LineSegment { points, stroke }
                    if points[0].y == points[1].y && stroke.width > 0.0 =>
                {
                    out.push(*points);
                }
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| hlines(s, out)),
                _ => {}
            }
        }
        let (mut found, mut lines) = (Vec::new(), Vec::new());
        for c in &h.output().shapes {
            texts(&c.shape, text, &mut found);
            hlines(&c.shape, &mut lines);
        }
        assert!(!found.is_empty(), "「{text}」が描かれていない");
        found.iter().any(|(r, styled)| {
            *styled
                || lines.iter().any(|[a, b]| {
                    (a.y - r.bottom()).abs() <= 3.0
                        && a.x.min(b.x) <= r.left() + 1.0
                        && a.x.max(b.x) >= r.right() - 1.0
                })
        })
    }

    /// 押せる文字（▼/▶・フォルダ・ファイル名・場所）の下線は、ポインタを載せたときとキーボードで
    /// フォーカスしたときだけ引く。常時引くと、表が下線だらけで読みにくい。
    #[test]
    fn clickable_cells_are_underlined_only_on_hover_or_focus() {
        for mode in [ViewMode::Grouped, ViewMode::List] {
            let mut state = state_with_hits(&[("sub\\a.docx", 2)]);
            state.view_mode = mode;
            let mut h = app_harness(default_window(), state);
            h.run();
            // フォルダの区切り `\` はファイル別の見出し行だけに付く（DP-UI-5 の見出し行の説明）。
            let mut texts = vec!["a.docx", "段落 1"];
            if mode == ViewMode::Grouped {
                texts.extend(["sub\\", GLYPH_EXPANDED]);
            } else {
                texts.push("sub");
            }
            for text in &texts {
                assert!(
                    !drawn_underlined(&h, text),
                    "{mode:?}: 「{text}」に何もしないうちから下線がある"
                );
            }
            // （アクセシブルな名前, 描かれる文字）。▼ の名前は「グループを折りたたむ」。
            let mut hovered = vec![("a.docx", "a.docx"), ("段落 1", "段落 1")];
            if mode == ViewMode::Grouped {
                hovered.extend([("sub\\", "sub\\"), (COLLAPSE_LABEL, GLYPH_EXPANDED)]);
            } else {
                hovered.push(("sub", "sub"));
            }
            for (name, text) in hovered {
                h.get_all_by_label(name).next().unwrap().hover();
                h.run();
                assert!(
                    drawn_underlined(&h, text),
                    "{mode:?}: 「{text}」にポインタを載せても下線が無い"
                );
            }
            // ポインタを表の外へ逃がしてから（ホバーの下線と区別する）フォーカスする。
            h.input_mut()
                .events
                .push(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
            h.run();
            h.get_all_by_label("a.docx").next().unwrap().focus();
            h.run();
            assert!(
                drawn_underlined(&h, "a.docx"),
                "{mode:?}: キーボードでフォーカスした「a.docx」に下線が無い"
            );
        }
    }

    /// 列の区切り線（egui_table のリサイズつまみ）は `theme::table_column_line_color` で描かれる。
    /// 見るのは実際に描かれた縦線で、位置は表が記録した列の右端（`col_edges_id`）から取る。
    #[test]
    fn column_lines_use_the_table_line_color() {
        for (theme, dark) in [(egui::Theme::Light, false), (egui::Theme::Dark, true)] {
            for mode in [ViewMode::Grouped, ViewMode::List] {
                let mut state = state_with_hits(&[("a.docx", 2), ("b.xlsx", 1)]);
                state.view_mode = mode;
                let mut h = crate::test_support::app_harness_themed(default_window(), state, theme);
                h.run();
                let rights: Vec<f32> = h
                    .ctx
                    .data(|d| d.get_temp(col_edges_id()))
                    .expect("列の右端が記録されていない");
                fn walk(shape: &egui::epaint::Shape, out: &mut Vec<(f32, egui::Color32)>) {
                    match shape {
                        egui::epaint::Shape::LineSegment { points, stroke }
                            if points[0].x == points[1].x =>
                        {
                            out.push((points[0].x, stroke.color));
                        }
                        egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                        _ => {}
                    }
                }
                let mut vlines = Vec::new();
                for c in &h.output().shapes {
                    walk(&c.shape, &mut vlines);
                }
                let want = crate::theme::table_column_line_color(dark);
                let mut seen = 0;
                for x in &rights {
                    for (_, color) in vlines.iter().filter(|(lx, _)| (lx - x).abs() < 1.0) {
                        assert_eq!(*color, want, "{theme:?} {mode:?}: x={x} の縦線の色");
                        seen += 1;
                    }
                }
                assert!(seen > 0, "{theme:?} {mode:?}: 列の右端に縦線が見つからない");
            }
        }
    }

    #[test]
    fn done_search_shows_grouped_view_and_running_search_shows_list() {
        let mut h = app_harness(
            default_window(),
            state_with_hits(&[("a.docx", 3), ("b.xlsx", 3)]),
        );
        h.run();
        assert!(h.query_by_label("a.docx").is_some(), "見出し行のファイル名");
        assert!(
            h.query_by_label(LIST_HEADER_FOLDER).is_none(),
            "グループ表示に一覧のヘッダーはない"
        );
        h.state_mut().search.set_searching_for_test(true);
        h.run_steps(3);
        assert!(
            h.query_by_label(LIST_HEADER_FOLDER).is_some(),
            "検索中は一覧"
        );
    }

    #[test]
    fn collapse_toggle_hides_and_restores_hits() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 3)]));
        h.run();
        assert!(h.query_by_label("段落 1").is_some());
        h.get_by_label(COLLAPSE_LABEL).click();
        h.run();
        assert!(h.query_by_label("段落 1").is_none());
        h.get_by_label(EXPAND_LABEL).click();
        h.run();
        assert!(h.query_by_label("段落 1").is_some());
    }

    #[test]
    fn bulk_toggle_collapses_and_restores_every_file() {
        use office_grep::app_logic::folder_sort_runs;
        let mut h = app_harness(
            default_window(),
            state_with_hits(&[("a.docx", 3), ("b.xlsx", 2)]),
        );
        h.run();
        let base = folder_sort_runs();
        assert!(h.query_by_label(COLLAPSE_ALL_LABEL).is_some());
        assert!(h.query_by_label(EXPAND_ALL_LABEL).is_none());
        assert_eq!(h.query_all_by_label("段落 1").count(), 2);

        h.get_by_label(COLLAPSE_ALL_LABEL).click();
        h.run();
        assert!(h.query_by_label("段落 1").is_none(), "全ヒット行が消える");
        assert!(h.query_by_label("a.docx").is_some(), "見出し行は残る");
        assert!(h.query_by_label("b.xlsx").is_some(), "見出し行は残る");
        assert_eq!(h.query_all_by_label(EXPAND_LABEL).count(), 2);
        assert!(h.query_by_label(COLLAPSE_ALL_LABEL).is_none());
        assert!(
            h.query_by_label(EXPAND_ALL_LABEL).is_some(),
            "ラベルが展開側"
        );

        h.get_by_label(EXPAND_ALL_LABEL).click();
        h.run();
        assert_eq!(
            h.query_all_by_label("段落 1").count(),
            2,
            "両ファイルが戻る"
        );
        assert!(h.query_by_label(COLLAPSE_ALL_LABEL).is_some());
        assert!(h.query_by_label(EXPAND_ALL_LABEL).is_none());
        assert_eq!(folder_sort_runs(), base, "全件ソートは走らない");
    }

    #[test]
    fn bulk_toggle_label_is_collapse_while_any_group_is_open() {
        let mut state = state_with_hits(&[("a.docx", 1), ("b.xlsx", 1)]);
        state.collapsed.insert("C:/tmp/a.docx".into());
        let mut h = app_harness(default_window(), state);
        h.run();
        assert!(
            h.query_by_label(COLLAPSE_ALL_LABEL).is_some(),
            "b が開いている"
        );
        assert!(h.query_by_label(EXPAND_ALL_LABEL).is_none());
    }

    #[test]
    fn bulk_collapse_also_closes_files_hidden_by_the_filter() {
        let mut state = state_with_hits(&[("a.docx", 1), ("b.xlsx", 1)]);
        state.result_filename_filter = "a.docx".into();
        let mut h = app_harness(default_window(), state);
        h.run();
        assert!(h.query_by_label("b.xlsx").is_none(), "絞り込みで見えない");
        h.get_by_label(COLLAPSE_ALL_LABEL).click();
        h.run();
        assert!(h.query_by_label(EXPAND_ALL_LABEL).is_some());
        h.state_mut().result_filename_filter.clear();
        h.run();
        assert!(h.query_by_label("b.xlsx").is_some());
        assert_eq!(
            h.query_all_by_label(EXPAND_LABEL).count(),
            2,
            "絞り込みで見えなかった b も閉じている"
        );
        assert!(h.query_by_label("段落 1").is_none());
    }

    /// 該当箇所の列が中身の幅まで広がって横スクロールが要る状態でも、一括トグルは
    /// 表の表示領域の中（右端寄せ）に見える。列の右端基準だと画面外へ押し出される。
    #[test]
    fn bulk_toggle_stays_inside_the_viewport_when_the_match_column_is_wide() {
        let mut h = app_harness(default_window(), wide_state("a.docx", 3));
        h.run();
        assert_horizontally_scrollable(&h);
        let (vp, _) = viewport_and_strip(&h);
        let r = h.get_by_label(COLLAPSE_ALL_LABEL).rect();
        assert!(
            r.left() >= vp.left() && r.right() <= vp.right(),
            "一括トグル {r:?} が表示領域 {vp:?} の外にある"
        );
    }

    /// 短いヒットだけで該当箇所の列が下限まで縮んでも、一括トグルは列名「該当箇所」に重ならない。
    #[test]
    fn bulk_toggle_does_not_overlap_the_match_column_name() {
        for state_label in [false, true] {
            let mut state = state_with_hits(&[("a.docx", 3), ("b.xlsx", 2)]);
            if state_label {
                state.collapse_all_groups();
            }
            let mut h = app_harness(default_window(), state);
            h.run();
            let name = h.get_by_label(GROUPED_COLUMNS[1].0).rect();
            let label = if state_label {
                EXPAND_ALL_LABEL
            } else {
                COLLAPSE_ALL_LABEL
            };
            let btn = h.get_by_label(label).rect();
            assert!(
                btn.left() >= name.right(),
                "一括トグル {btn:?}（左端 {}）が列名 {name:?}（右端 {}）に重なる",
                btn.left(),
                name.right()
            );
        }
    }

    #[test]
    fn bulk_toggle_is_not_shown_in_the_list_view() {
        let mut state = state_with_hits(&[("a.docx", 1)]);
        state.view_mode = ViewMode::List;
        let mut h = app_harness(default_window(), state);
        h.run();
        assert!(
            h.query_by_label(LIST_HEADER_FOLDER).is_some(),
            "一覧で描いている"
        );
        assert!(h.query_by_label(COLLAPSE_ALL_LABEL).is_none());
        assert!(h.query_by_label(EXPAND_ALL_LABEL).is_none());
    }

    /// S-15: 実行系の拡張子（`.bat` など）は、ファイルそのものでなく親フォルダを開く。
    /// 通常のファイルは従来どおりファイルを開く。
    #[test]
    fn open_file_opens_the_parent_folder_for_executable_files() {
        let mut state = state_with_hits(&[]);
        state.open_path = crate::test_support::record_open;
        crate::test_support::opened_paths();
        open_file(&mut state, "C:/tmp/run.BAT", true, &mut false);
        assert_eq!(
            crate::test_support::opened_paths(),
            vec![std::path::PathBuf::from("C:/tmp")]
        );
        open_file(&mut state, "C:/tmp/note.txt", true, &mut false);
        assert_eq!(
            crate::test_support::opened_paths(),
            vec![std::path::PathBuf::from("C:/tmp/note.txt")]
        );
    }

    /// 拡張子のないファイルと、拡張子に空白を含むように見える名前は、ファイル自体を開く。
    #[test]
    fn extensionless_or_spaced_extension_opens_the_file_itself() {
        let mut state = state_with_hits(&[]);
        state.open_path = crate::test_support::record_open;
        crate::test_support::opened_paths();
        for path in ["C:/tmp/README", "C:/tmp/議事録 1. 概要"] {
            open_file(&mut state, path, true, &mut false);
            assert_eq!(
                crate::test_support::opened_paths(),
                vec![std::path::PathBuf::from(path)]
            );
        }
    }

    #[test]
    fn exe_sh_and_ps1_open_the_parent_folder() {
        let mut state = state_with_hits(&[]);
        state.open_path = crate::test_support::record_open;
        crate::test_support::opened_paths();
        for path in ["C:/tmp/a.exe", "C:/tmp/a.sh", "C:/tmp/a.ps1"] {
            open_file(&mut state, path, true, &mut false);
            assert_eq!(
                crate::test_support::opened_paths(),
                vec![std::path::PathBuf::from("C:/tmp")],
                "{path}"
            );
        }
    }

    #[test]
    fn double_clicking_the_file_name_does_not_toggle_collapse() {
        // 実際に Office を起動しないよう、Office 以外の拡張子にして「開く」を記録に差し替える。
        let mut state = state_with_hits(&[("a.txt", 3)]);
        state.open_path = crate::test_support::record_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        crate::test_support::opened_paths();
        let pos = h.get_by_label("a.txt").rect().center();
        double_click_at(&mut h, pos);
        h.run();
        assert!(h.state().collapsed.is_empty());
        assert_eq!(
            crate::test_support::opened_paths().len(),
            1,
            "ダブルクリックはファイルを開く（開閉ではない）"
        );
    }

    #[test]
    fn clicking_the_location_label_selects_the_row() {
        assert_clicking_selects_row_2("段落 2");
    }

    /// 該当箇所のラベル（`selectable(true)` でクリックを受ける）の上でも選択される。
    /// 行矩形の `interact` 方式だと、場所のケースとは別にここでも落ちる（D10）。
    #[test]
    fn clicking_the_match_text_selects_the_row() {
        assert_clicking_selects_row_2("本文 2");
    }

    fn assert_clicking_selects_row_2(target: &str) {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 3)]));
        h.run();
        h.get_by_label(target).click();
        h.step();
        let sel = h.state().selected.expect(target);
        assert_eq!(h.state().search.results[sel].location, "段落 2", "{target}");
    }

    /// 列の境界（リサイズ用の線）のダブルクリックでは、行のファイルを開かない。
    #[test]
    fn double_click_on_a_column_border_does_not_open_the_file() {
        let mut state = state_with_hits(&[("a.txt", 3)]);
        state.open_path = crate::test_support::record_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        crate::test_support::opened_paths();
        let border = h.get_by_label("本文 2").rect().left();
        let y = h.get_by_label("本文 2").rect().center().y;
        double_click_at(&mut h, egui::pos2(border - 1.0, y));
        h.run();
        assert!(
            crate::test_support::opened_paths().is_empty(),
            "列の境界（x={border}）のダブルクリックで開いた"
        );
        // 対照: 同じ行の境界から離れた余白では開く
        double_click_at(&mut h, egui::pos2(border + 300.0, y));
        h.run();
        assert_eq!(crate::test_support::opened_paths().len(), 1);
    }

    /// 表の表示領域と、スクロールバーの除外帯の幅（`ui.spacing().scroll` から求める）。
    fn viewport_and_strip(h: &egui_kittest::Harness<'static, AppState>) -> (egui::Rect, f32) {
        let vp: egui::Rect = h
            .ctx
            .data(|d| d.get_temp(viewport_id()))
            .expect("row_ui が表示領域を記録している");
        let s = h.ctx.global_style().spacing.scroll;
        (vp, s.bar_width + s.bar_inner_margin + s.bar_outer_margin)
    }

    /// 長い該当箇所を 1 件だけ混ぜて列を広げ、横スクロールバーが出る状態にする。
    fn wide_state(name: &str, n: usize) -> AppState {
        let mut state = state_with_hits(&[(name, n)]);
        state.search.results[0].highlighted = "長い該当箇所".repeat(80);
        state
    }

    fn assert_horizontally_scrollable(h: &egui_kittest::Harness<'static, AppState>) {
        let (vp, _) = viewport_and_strip(h);
        let rights: Vec<f32> = h
            .ctx
            .data(|d| d.get_temp(col_edges_id()))
            .unwrap_or_default();
        assert!(
            rights.iter().any(|r| *r > vp.max.x),
            "横スクロールバーが出る状態ではない（列の右端 {rights:?}、表示領域 {vp:?}）"
        );
    }

    /// 右端（縦スクロールバーの領域）の 1 クリックでは選択しない。
    #[test]
    fn clicking_in_the_scrollbar_strip_does_not_select() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 200)]));
        h.run();
        let (vp, strip) = viewport_and_strip(&h);
        let y = h.get_by_label("段落 2").rect().center().y;
        crate::test_support::click_at(&h, egui::pos2(vp.max.x - strip / 2.0, y));
        h.step();
        assert!(
            h.state().selected.is_none(),
            "縦スクロールバーの領域で選択された"
        );
        // 対照: 同じ行の、帯の外の余白では選択される
        crate::test_support::click_at(&h, egui::pos2(vp.max.x - strip - 40.0, y));
        h.step();
        assert!(h.state().selected.is_some());
    }

    /// 下端（横スクロールバーの領域）の 1 クリックでは選択せず、ダブルクリックでは開かない。
    /// 対照として、帯の外の同じ列では選択され、開く。
    #[test]
    fn bottom_scrollbar_strip_does_not_select_or_open() {
        let mut state = wide_state("a.txt", 200);
        state.open_path = crate::test_support::record_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        assert_horizontally_scrollable(&h);
        crate::test_support::opened_paths();
        let (vp, strip) = viewport_and_strip(&h);
        let x = vp.min.x + 5.0;
        let (y_in, y_out) = (vp.max.y - 2.0, vp.max.y - strip - 8.0);

        crate::test_support::click_at(&h, egui::pos2(x, y_in));
        h.step();
        assert!(
            h.state().selected.is_none(),
            "横スクロールバーの領域で選択された"
        );
        double_click_at(&mut h, egui::pos2(x, y_in));
        h.run();
        assert!(
            crate::test_support::opened_paths().is_empty(),
            "横スクロールバーの領域のダブルクリックで開いた"
        );

        crate::test_support::click_at(&h, egui::pos2(x, y_out));
        h.step();
        assert!(h.state().selected.is_some(), "対照: 帯の外では選択される");
        double_click_at(&mut h, egui::pos2(x, y_out));
        h.run();
        assert_eq!(
            crate::test_support::opened_paths().len(),
            1,
            "対照: 帯の外では開く"
        );
    }

    /// 横にはみ出さないときは下端の帯を除外しない: 末尾までスクロールした最終行は表示領域の下端に
    /// 接するが、その場所ラベルを押せば選択される（D10）。
    #[test]
    fn last_row_is_selectable_when_not_scrolled_horizontally() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 200)]));
        h.run_steps(30); // スクロールのアニメーションを待つ
        let (vp, strip) = viewport_and_strip(&h);
        // 表の上でホイールを回し、末尾までスクロールする
        let over = vp.center();
        h.input_mut().events.push(egui::Event::PointerMoved(over));
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -100_000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Default::default(),
        });
        h.step();
        h.run_steps(30); // スクロールのアニメーションを待つ
        let last = h.get_by_label("段落 200").rect();
        assert!(
            last.center().y > vp.max.y - strip,
            "最終行の中央 {} が下端の帯（{} 以下）に入っていない: テストが不具合の領域を踏んでいない",
            last.center().y,
            vp.max.y - strip
        );
        crate::test_support::click_at(&h, last.center());
        h.step();
        let sel = h.state().selected.expect("最終行の場所ラベルで選択される");
        assert_eq!(sel, 199);
    }

    /// 一覧の行: ファイル名以外（該当箇所の右の余白）の右ダブルクリックでも Office を編集可能で開く。
    /// `row_ui` の List の分岐から `open_on_row_double_click` を外すと落ちる。
    #[test]
    fn list_row_blank_right_double_click_opens_office_once() {
        let mut h = app_harness(default_window(), office_state(ViewMode::List));
        h.run();
        crate::test_support::office_opens();
        let hit = h.get_by_label("本文 2").rect();
        let pos = egui::pos2(hit.right() + 40.0, hit.center().y);
        crate::test_support::double_click_button_at(&mut h, pos, egui::PointerButton::Secondary);
        h.run();
        assert_eq!(
            crate::test_support::office_opens(),
            vec![(std::path::PathBuf::from("C:/tmp/a.xlsx"), false)]
        );
    }

    fn office_state(mode: ViewMode) -> AppState {
        let mut state = state_with_hits(&[("a.xlsx", 3)]);
        state.view_mode = mode;
        state.open_office = crate::test_support::record_office_open;
        state
    }

    /// 1 回の入力で Office を開くのは 1 回だけ。一覧のファイル名は、行とセルの両方が右ダブルクリックを
    /// 受けうるので二重に開きやすい（`OfficeOpener::open` に重複防止は無い）。
    /// `right_double_click_on_a_non_office_row_does_nothing` の否定に対する肯定側。
    #[test]
    fn list_file_name_double_click_opens_office_once() {
        let mut h = app_harness(default_window(), office_state(ViewMode::List));
        h.run();
        crate::test_support::office_opens();
        let pos = h
            .query_all_by_label("a.xlsx")
            .next()
            .expect("ファイル名")
            .rect()
            .center();
        let path = std::path::PathBuf::from("C:/tmp/a.xlsx");
        crate::test_support::double_click_button_at(&mut h, pos, egui::PointerButton::Secondary);
        h.run();
        assert_eq!(
            crate::test_support::office_opens(),
            vec![(path.clone(), false)]
        );
        double_click_at(&mut h, pos);
        h.run();
        assert_eq!(crate::test_support::office_opens(), vec![(path, true)]);
    }

    /// グループのヒット行でも、左は読み取り専用・右は編集可能で、それぞれ 1 回だけ開く。
    #[test]
    fn grouped_hit_row_double_click_opens_office_once() {
        let mut h = app_harness(default_window(), office_state(ViewMode::Grouped));
        h.run();
        crate::test_support::office_opens();
        let hit = h.get_by_label("本文 2").rect();
        let pos = egui::pos2(hit.right() + 40.0, hit.center().y);
        let path = std::path::PathBuf::from("C:/tmp/a.xlsx");
        crate::test_support::double_click_button_at(&mut h, pos, egui::PointerButton::Secondary);
        h.run();
        assert_eq!(
            crate::test_support::office_opens(),
            vec![(path.clone(), false)]
        );
        double_click_at(&mut h, pos);
        h.run();
        assert_eq!(crate::test_support::office_opens(), vec![(path, true)]);
    }

    /// 見出し行のファイル名（グループ）も、左右とも 1 回だけ。
    #[test]
    fn group_header_file_name_double_click_opens_office_once() {
        let mut h = app_harness(default_window(), office_state(ViewMode::Grouped));
        h.run();
        crate::test_support::office_opens();
        let pos = h
            .query_all_by_label("a.xlsx")
            .next()
            .expect("ファイル名")
            .rect()
            .center();
        let path = std::path::PathBuf::from("C:/tmp/a.xlsx");
        double_click_at(&mut h, pos);
        h.run();
        assert_eq!(
            crate::test_support::office_opens(),
            vec![(path.clone(), true)]
        );
        crate::test_support::double_click_button_at(&mut h, pos, egui::PointerButton::Secondary);
        h.run();
        assert_eq!(crate::test_support::office_opens(), vec![(path, false)]);
    }

    /// グループのヒット行の左ダブルクリックで開く。
    #[test]
    fn double_click_on_a_grouped_hit_row_opens_the_file() {
        let mut state = state_with_hits(&[("a.txt", 3)]);
        state.open_path = crate::test_support::record_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        crate::test_support::opened_paths();
        let hit = h.get_by_label("本文 2").rect();
        double_click_at(&mut h, egui::pos2(hit.right() + 40.0, hit.center().y));
        h.run();
        assert_eq!(crate::test_support::opened_paths().len(), 1);
    }

    /// 右ダブルクリックは Office ファイルだけ編集可能として開く。`.txt` では左と違って何も起きない
    /// （Office の起動そのものは実機で確かめる。T12）。グループ・一覧の両方。
    #[test]
    fn right_double_click_on_a_non_office_row_does_nothing() {
        for mode in [ViewMode::Grouped, ViewMode::List] {
            let mut state = state_with_hits(&[("a.txt", 3)]);
            state.view_mode = mode;
            state.open_path = crate::test_support::record_open;
            let mut h = app_harness(default_window(), state);
            h.run();
            crate::test_support::opened_paths();
            let hit = h.get_by_label("本文 2").rect();
            let pos = egui::pos2(hit.right() + 40.0, hit.center().y);
            crate::test_support::double_click_button_at(
                &mut h,
                pos,
                egui::PointerButton::Secondary,
            );
            h.run();
            assert!(
                crate::test_support::opened_paths().is_empty(),
                "{mode:?}: 右ダブルクリックで開いた"
            );
            // 対照（グループのみ）: 左ダブルクリックは開く
            if mode == ViewMode::Grouped {
                double_click_at(&mut h, pos);
                h.run();
                assert_eq!(crate::test_support::opened_paths().len(), 1);
            }
        }
    }

    /// 見出し行のバッジと余白のダブルクリックでは何も起きない（開かない・開閉しない）。
    #[test]
    fn double_click_on_the_header_badge_or_blank_does_nothing() {
        let mut state = state_with_hits(&[("a.txt", 3)]);
        state.open_path = crate::test_support::record_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        crate::test_support::opened_paths();
        let head_y = h.get_by_label("a.txt").rect().center().y;
        let badge = h.get_by_label("TXT").rect().center();
        double_click_at(&mut h, badge);
        h.run();
        let count_left = h
            .query_all_by_label("3 件")
            .map(|n| n.rect())
            .find(|r| (r.center().y - head_y).abs() < 1.0)
            .expect("見出し行の件数")
            .left();
        double_click_at(&mut h, egui::pos2(count_left - 30.0, head_y));
        h.run();
        assert!(crate::test_support::opened_paths().is_empty());
        assert!(h.state().collapsed.is_empty());
    }

    /// ファイル名に Tab で寄せて Enter を押すと開く（キーボード経路）。
    #[test]
    fn enter_on_the_focused_file_name_opens_the_file() {
        let mut state = state_with_hits(&[("a.txt", 1)]);
        state.open_path = crate::test_support::record_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        crate::test_support::opened_paths();
        h.get_by_label("a.txt").focus();
        h.run();
        assert!(
            crate::test_support::opened_paths().is_empty(),
            "フォーカスだけでは開かない"
        );
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(crate::test_support::opened_paths().len(), 1);
    }

    /// 行の余白（どのウィジェットの上でもない所）のクリックでも選択される。
    #[test]
    fn clicking_the_blank_part_of_a_hit_row_selects_it() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 3)]));
        h.run();
        let loc = h.get_by_label("段落 2").rect();
        let hit = h.get_by_label("本文 2").rect();
        // 該当箇所のテキストの右（列の余白。ウィジェットは無い）。場所のラベルは使わない。
        let pos = egui::pos2(hit.right() + 40.0, hit.center().y);
        assert!(
            loc.right() <= hit.left(),
            "場所 {loc:?} は該当箇所 {hit:?} の左"
        );
        crate::test_support::click_at(&h, pos);
        h.step();
        let sel = h.state().selected.expect("余白のクリックで選択される");
        assert_eq!(h.state().search.results[sel].location, "段落 2");
    }

    #[test]
    fn clicking_the_location_link_selects_and_copies() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 3)]));
        h.run();
        h.get_by_label("段落 2").click();
        h.step();
        assert_eq!(copied_text(&h).as_deref(), Some("a.docx 段落 2"));
        assert!(h.state().selected.is_some());
    }

    #[test]
    fn clicking_a_header_row_does_not_select_a_hit() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 3)]));
        h.run();
        h.get_by_label(COLLAPSE_LABEL).click();
        h.step();
        assert!(h.state().selected.is_none());
    }

    #[test]
    fn single_click_on_folder_cell_does_not_open_explorer() {
        let mut state = state_with_hits(&[("sub\\a.docx", 1)]);
        state.view_mode = ViewMode::List;
        state.open_path = crate::test_support::record_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        crate::test_support::opened_paths(); // 記録を空にする
        h.get_by_label("sub").click();
        h.run();
        assert!(
            crate::test_support::opened_paths().is_empty(),
            "1 クリックで開いてはいけない"
        );
        let pos = h.get_by_label("sub").rect().center();
        double_click_at(&mut h, pos);
        h.run();
        assert_eq!(
            crate::test_support::opened_paths().len(),
            1,
            "ダブルクリックで 1 回開く"
        );
    }

    /// グループの見出し行のフォルダも、1 クリックでは開かず、ダブルクリックで開く。
    #[test]
    fn group_header_folder_opens_only_on_double_click() {
        let mut state = state_with_hits(&[("sub\\a.docx", 1)]);
        state.open_path = crate::test_support::record_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        crate::test_support::opened_paths();
        h.get_by_label("sub\\").click();
        h.run();
        assert!(crate::test_support::opened_paths().is_empty());
        let pos = h.get_by_label("sub\\").rect().center();
        double_click_at(&mut h, pos);
        h.run();
        assert_eq!(crate::test_support::opened_paths().len(), 1);
    }

    /// 新しい検索で選択と折りたたみをクリアする。検証を通って結果をリセットする位置
    /// （`search.reset()` と同じ場所）でクリアし、入力エラーで検索が始まらなかったときは
    /// 前の結果の選択を残す。
    #[test]
    fn new_search_clears_selection_and_collapsed_groups() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_with_hits(&[("a.docx", 1)]);
        state.selected = Some(0);
        state.collapsed.insert("C:/tmp/a.docx".into());
        state.start_search(); // フォルダが空 → 検証で止まる
        assert_eq!(state.selected, Some(0), "検証エラーでは選択を残す");
        assert_eq!(state.collapsed.len(), 1, "検証エラーでは折りたたみも残す");
        state.form.folder_path = dir.path().to_string_lossy().into_owned();
        state.form.search_pattern = "x".into();
        state.start_search();
        assert!(state.selected.is_none() && state.collapsed.is_empty());
        state.search.cancel();
    }

    /// `VIEW_*_LABEL` のトグルを、押す・離すを 1 フレームにまとめて押す
    /// （kittest の `click()` は別フレームで処理するため、同じフレームでの切り替えを測れない）。
    fn press_in_one_frame(h: &mut egui_kittest::Harness<'static, AppState>, label: &str) {
        let pos = h.get_by_label(label).rect().center();
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
        }
        h.step();
    }

    /// トグルを押した同じフレームで、描かれる表示が切り替わる（押した次のフレームまで
    /// 古い表示や空のテーブルが残らない）。両方向を確かめる。
    #[test]
    fn view_toggle_takes_effect_in_the_same_frame() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 3)]));
        h.run();
        press_in_one_frame(&mut h, VIEW_LIST_LABEL);
        assert_eq!(h.state().view_mode, ViewMode::List);
        assert!(h.query_by_label(LIST_HEADER_FOLDER).is_some());
        assert!(h.query_by_label("段落 1").is_some(), "一覧に行が描かれる");

        press_in_one_frame(&mut h, VIEW_GROUPED_LABEL);
        assert_eq!(h.state().view_mode, ViewMode::Grouped);
        assert!(
            h.query_by_label(COLLAPSE_LABEL).is_some(),
            "ファイル別の見出し行が、押した同じフレームで描かれる"
        );
        assert!(h.query_by_label("段落 1").is_some());
    }

    /// 一覧の 6 列のヘッダーが出て、「フォルダ」で並べ替えられる。
    #[test]
    fn list_view_has_six_headers_and_sorts_by_folder() {
        let mut state = state_with_hits(&[("a.docx", 2)]);
        state.view_mode = ViewMode::List;
        let mut h = app_harness(default_window(), state);
        h.run();
        // 「種別」は入力部の条件チップと同名なので、表のヘッダー行（「フォルダ」と同じ高さ）で探す。
        let header_y = h.get_by_label(LIST_HEADER_FOLDER).rect().center().y;
        assert!(
            h.query_all_by_label("種別")
                .any(|n| (n.rect().center().y - header_y).abs() < 1.0),
            "ヘッダー 種別"
        );
        for name in [
            LIST_HEADER_FOLDER,
            "ファイル",
            "場所",
            "ヒットした語",
            "該当箇所",
        ] {
            assert!(h.query_by_label(name).is_some(), "ヘッダー {name}");
        }
        h.get_by_label(LIST_HEADER_FOLDER).click();
        h.run();
        assert_eq!(h.state().sort_column, Some(ResultColumn::Folder));
    }

    /// 並べ替え中の列をもう一度押すと昇順・降順が入れ替わり、さらに押すと昇順に戻る。
    #[test]
    fn clicking_the_sorted_header_again_flips_the_direction() {
        let mut state = state_with_hits(&[("a.docx", 2)]);
        state.view_mode = ViewMode::List;
        let mut h = app_harness(default_window(), state);
        h.run();
        h.get_by_label(LIST_HEADER_FOLDER).click();
        h.run();
        assert!(h.state().sort_ascending, "1 回目は昇順");
        h.get_by_label(&format!("{LIST_HEADER_FOLDER} ▲")).click();
        h.run();
        assert_eq!(h.state().sort_column, Some(ResultColumn::Folder));
        assert!(!h.state().sort_ascending, "2 回目で降順");
        h.get_by_label(&format!("{LIST_HEADER_FOLDER} ▼")).click();
        h.run();
        assert!(h.state().sort_ascending, "3 回目で昇順に戻る");
    }

    #[test]
    fn grouped_view_has_no_sort_buttons_and_two_headers() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 2)]));
        h.run();
        assert!(h.query_by_label("場所").is_some());
        assert!(h.query_by_label("該当箇所").is_some());
        assert!(h.query_by_label("ヒットした語").is_none());
        h.get_by_label("場所").click();
        h.run();
        assert_eq!(
            h.state().sort_column,
            None,
            "グループのヘッダーは並べ替えない"
        );
    }

    /// 見出し行とヒット行は同じ行高（DP-UI-1）。行の間隔が `ROW_HEIGHT`。
    #[test]
    fn hit_rows_are_spaced_by_the_row_height() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 3)]));
        h.run();
        let y1 = h.get_by_label("段落 1").rect().center().y;
        let y2 = h.get_by_label("段落 2").rect().center().y;
        assert!((y2 - y1 - ROW_HEIGHT).abs() < 0.5, "行間 {}", y2 - y1);
        let head = h.get_by_label("a.docx").rect().center().y;
        assert!(
            (y1 - head - ROW_HEIGHT).abs() < 0.5,
            "見出し→1 行目 {}",
            y1 - head
        );
    }

    /// 行の仮想化: 数千件のヒットでも画面外の行は構築されない。
    #[test]
    fn grouped_rows_are_virtualized() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 5000)]));
        h.run();
        assert!(h.query_by_label("段落 1").is_some());
        assert!(h.query_by_label("段落 4000").is_none());
    }

    /// 見出し行の右端の件数は、ファイル名・フォルダと重ならず、ウィンドウに収まる。
    /// （右寄せ部品の右端だけを測ると恒真になるので、左の部品との位置関係を測る。）
    #[test]
    fn group_header_count_does_not_collide_with_a_long_folder_name() {
        let long = "とても\\長い\\フォルダ\\の\\階層\\がある\\場合\\でも\\a.docx";
        let mut h = app_harness(min_window(), state_with_hits(&[(long, 2)]));
        h.run();
        let name = h.get_by_label("a.docx").rect();
        // 「2 件」はツールバーにも出るので、見出し行（ファイル名と同じ高さ）のものを取る。
        let count = h
            .query_all_by_label("2 件")
            .map(|n| n.rect())
            .find(|r| (r.center().y - name.center().y).abs() < 1.0)
            .expect("見出し行の件数");
        let folder = h.get_by_label_contains("とても").rect();
        assert!(
            name.right() <= count.left(),
            "ファイル名 {name:?} と件数 {count:?}"
        );
        assert!(
            folder.right() <= count.left(),
            "フォルダ {folder:?} と件数 {count:?}"
        );
        assert!(
            count.right() <= min_window().x,
            "件数がウィンドウの外 {count:?}"
        );
        assert!(count.left() > folder.left(), "件数は左の部品より右");
    }

    /// 見出し行は「フォルダ\ → ファイル名」の順。どこのファイルかを先に読ませ、
    /// 区切りの `\` とファイル名の間に item_spacing の隙間を空けない。
    /// ノードの有無ではなく矩形で配置を測る。
    #[test]
    fn group_header_puts_the_folder_before_the_file_name() {
        let mut h = app_harness(default_window(), state_with_hits(&[("sub\\a.docx", 1)]));
        h.run();
        let folder = h.get_by_label("sub\\").rect();
        let name = h.get_by_label("a.docx").rect();
        assert!(
            folder.right() <= name.left(),
            "フォルダ {folder:?} はファイル名 {name:?} より左"
        );
        assert!(
            name.left() - folder.right() < 2.0,
            "区切りとファイル名の間に隙間がある: {folder:?} {name:?}"
        );
        assert!((folder.center().y - name.center().y).abs() < 1.0, "同じ行");
    }

    /// フォルダがすでに `\` で終わる（ドライブ直下 `C:\` など、ルート外のフォールバック経路）ときは、
    /// 区切りを重ねない。
    #[test]
    fn group_header_does_not_double_the_trailing_separator() {
        let mut h = app_harness(default_window(), state_with_hits(&[("C:\\a.docx", 1)]));
        h.run();
        assert!(h.query_by_label("C:\\").is_some(), "C:\\ が出ていない");
        assert!(
            h.query_by_label_contains("\\\\").is_none(),
            "区切りが重なっている"
        );
    }

    /// 検索ルート直下のファイルは、フォルダを出さずファイル名だけ（`\` だけの部品も出さない）。
    #[test]
    fn group_header_without_a_folder_shows_only_the_file_name() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 1)]));
        h.run();
        assert!(h.query_by_label("a.docx").is_some());
        assert!(
            h.query_by_label_contains("\\").is_none(),
            "フォルダの部品が出ている"
        );
    }

    /// 幅が足りないとき、省略されるのはフォルダ側。ファイル名は全幅で見え、フォルダと重ならない。
    /// 全幅の幅は広いウィンドウで測る（省略されたラベルの矩形は省略後の幅になるため）。
    #[test]
    fn narrow_window_truncates_the_folder_and_keeps_the_file_name() {
        let mut wide = app_harness(default_window(), state_with_hits(&[("a.docx", 1)]));
        wide.run();
        let natural = wide.get_by_label("a.docx").rect().width();

        // 最小ウィンドウの幅を確実に超えるフォルダ（短いと省略が起きず、優先順位を測れない）
        let long = format!(
            "{}a.docx",
            "とても\\長い\\フォルダ\\の\\階層\\がある\\場合\\でも\\".repeat(4)
        );
        let mut h = app_harness(min_window(), state_with_hits(&[(long.as_str(), 2)]));
        h.run();
        let name = h.get_by_label("a.docx").rect();
        let folder = h.get_by_label_contains("とても").rect();
        assert!(
            name.width() >= natural - 0.5,
            "ファイル名が省略された: {} < {natural}",
            name.width()
        );
        assert!(
            name.left() >= 0.0 && name.right() <= min_window().x,
            "ファイル名がビューポートの外 {name:?}"
        );
        assert!(
            folder.right() <= name.left(),
            "フォルダ {folder:?} がファイル名 {name:?} に重なる"
        );
    }

    /// ファイル名自体が入りきらないときは、ファイル名を省略する。フォルダ・ファイル名・件数は重ならず、
    /// 右端はウィンドウに収まる。
    #[test]
    fn narrow_window_truncates_an_overlong_file_name_without_overlap() {
        let long = "とても\\長い\\フォルダ\\ファイル名がとてもとてもとてもとてもとてもとても長い資料です.docx";
        let mut h = app_harness(min_window(), state_with_hits(&[(long, 2)]));
        h.run();
        let name = h.get_by_label_contains("ファイル名がとても").rect();
        let count = h
            .query_all_by_label("2 件")
            .map(|n| n.rect())
            .find(|r| (r.center().y - name.center().y).abs() < 1.0)
            .expect("見出し行の件数");
        assert!(name.right() <= count.left(), "{name:?} と件数 {count:?}");
        assert!(count.right() <= min_window().x, "件数がウィンドウの外");
        if let Some(folder) = h.query_by_label_contains("とても\\").map(|n| n.rect()) {
            assert!(folder.right() <= name.left(), "{folder:?} と {name:?}");
        }
    }

    /// 一覧表示でも、フォルダとファイル名は Tab で寄せられる（Enter で開く経路）。
    #[test]
    fn list_folder_and_file_name_cells_are_focusable() {
        let mut state = crate::test_support::state_with_one_excel_hit();
        state.view_mode = ViewMode::List;
        let mut h = app_harness(default_window(), state);
        h.run();
        for label in ["sub", "book.xlsx"] {
            h.get_by_label(label).focus();
            h.run();
            assert!(h.get_by_label(label).is_focused(), "{label}");
        }
    }

    /// 1 ヒットずつのファイルを `n` 個積んだ状態。ファイル名は `f{i}.docx`（重ならない名前）。
    fn many_files_state(n: usize, view: ViewMode) -> AppState {
        let names: Vec<String> = (0..n).map(|i| format!("f{i}.docx")).collect();
        let files: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 1)).collect();
        let mut state = state_with_hits(&files);
        state.view_mode = view;
        state
    }

    /// Tab で寄せたファイル名のセルは、少しスクロールして表示範囲の先頭行が変わっても
    /// フォーカスを保つ（一覧・ファイル別とも）。egui_table の行・セルの id には表示範囲の先頭から
    /// 数えた自動 id が混ざるため、セルの中身の id を結果の番号で固定しないと外れる。
    #[test]
    fn focused_file_name_cell_keeps_focus_when_scrolled() {
        for view in [ViewMode::List, ViewMode::Grouped] {
            let mut h = app_harness(default_window(), many_files_state(60, view));
            h.run_steps(5);
            let target = "f8.docx";
            h.get_by_label(target).focus();
            h.run();
            assert!(
                h.get_by_label(target).is_focused(),
                "前提: フォーカス（{view:?}）"
            );
            let top = h.get_by_label(target).rect().top();
            let over = h.get_by_label(target).rect().center();
            h.input_mut().events.push(egui::Event::PointerMoved(over));
            h.input_mut().events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -100.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Default::default(),
            });
            h.step();
            h.run_steps(30); // スクロールのアニメーションを待つ
            let moved = h.get_by_label(target).rect().top();
            assert!(
                moved < top && h.query_by_label("f0.docx").is_none(),
                "前提: スクロールして表示範囲の先頭行が変わった（{view:?}: {top} → {moved}）"
            );
            assert!(
                h.get_by_label(target).is_focused(),
                "スクロールしたらファイル名のセルのフォーカスが外れた（{view:?}）"
            );
        }
    }

    /// Tab（`back` なら Shift+Tab）を `target` にフォーカスが届くまで押す。途中で検索パターン欄
    /// （表の外）へ出たら、その回数を返す。
    /// 1 回ごとに、フォーカスが移って `scroll_to_rect` が呼ばれ、次のフレームでスクロール位置が
    /// 変わり、egui_table が新しい行を描く（次の Tab の行き先ができる）までフレームを回す。
    /// kittest はスクロールのアニメーションを切る（`ScrollAnimation::none()`）ので、本番の
    /// アニメーション時間は待たなくてよい。
    fn press_tab_until(
        h: &mut egui_kittest::Harness<'static, AppState>,
        target: &str,
        back: bool,
        max_presses: usize,
    ) -> Result<usize, String> {
        use crate::input_panel::PATTERN_FIELD_LABEL;
        for n in 1..=max_presses {
            if back {
                h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Tab);
            } else {
                h.key_press(egui::Key::Tab);
            }
            h.run_steps(3);
            if h.query_by_label(PATTERN_FIELD_LABEL)
                .is_some_and(|f| f.is_focused())
            {
                return Err(format!("{n} 回目の Tab で表の外（検索パターン欄）へ出た"));
            }
            if h.query_by_label(target).is_some_and(|f| f.is_focused()) {
                return Ok(n);
            }
        }
        Err(format!(
            "{max_presses} 回押しても {target} にフォーカスが届かない"
        ))
    }

    /// 先頭行のファイル名から Tab で進み、最初は描かれていなかったファイルまで届く。
    /// そこから Shift+Tab で先頭まで戻れる。egui_table は見えている行しか描かず、見えない行の
    /// 部品は Tab の候補にならないので、スクロールが付いてこないと表の外へ抜ける。
    fn assert_tab_walks_through_undrawn_rows(view: ViewMode) {
        let mut h = app_harness(default_window(), many_files_state(60, view));
        h.run_steps(5);
        let far = "f30.docx";
        assert!(
            h.query_by_label(far).is_none(),
            "前提: {far} は最初は描かれていない（{view:?}）"
        );
        h.get_by_label("f0.docx").focus();
        h.run();
        assert!(
            h.get_by_label("f0.docx").is_focused(),
            "前提: 先頭行にフォーカス（{view:?}）"
        );
        let n = press_tab_until(&mut h, far, false, 250)
            .unwrap_or_else(|e| panic!("前進（{view:?}）: {e}"));
        assert!(n > 1, "前提: 何回かの Tab が要る（{view:?}）");
        press_tab_until(&mut h, "f0.docx", true, 250)
            .unwrap_or_else(|e| panic!("後退（{view:?}）: {e}"));
    }

    /// Tab（`back` なら Shift+Tab）を押しっぱなしにしたときのキーリピートを、2 フレームに 1 回
    /// （60fps で約 30 回/秒）の押下で真似て `target` まで進む。最初の押下からリピートの間隔で
    /// 押すので、実機（初回の遅延がある）より厳しい。
    fn hold_tab_until(
        h: &mut egui_kittest::Harness<'static, AppState>,
        target: &str,
        back: bool,
    ) -> Result<usize, String> {
        use crate::input_panel::PATTERN_FIELD_LABEL;
        let modifiers = if back {
            egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::NONE
        };
        h.event(egui::Event::ModifiersChanged(modifiers));
        h.step();
        for n in 1..=250 {
            h.event(egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: n > 1,
                modifiers,
            });
            h.step();
            h.step();
            if h.query_by_label(PATTERN_FIELD_LABEL)
                .is_some_and(|f| f.is_focused())
            {
                return Err(format!(
                    "{n} 回目のリピートで表の外（検索パターン欄）へ出た"
                ));
            }
            if h.query_by_label(target).is_some_and(|f| f.is_focused()) {
                return Ok(n);
            }
        }
        Err(format!(
            "250 回リピートしても {target} にフォーカスが届かない"
        ))
    }

    /// Tab を押しっぱなしにしても、スクロールのアニメーションが追いつき表の外へ抜けない。
    /// 先回りして上下 2 行まで見せているので、アニメーション中でも次の行が描かれている。
    /// 描画が 1 フレームにリピート 1 回まで落ちる（30fps 前後）と、余白 1 行のときは追いつかなかった
    /// （一時的な試験で観測）。2 行にしてからは確かめていない。テストには固定していない。
    fn assert_held_tab_keeps_up_with_the_scroll(view: ViewMode) {
        let mut h =
            crate::test_support::app_harness_animated(default_window(), many_files_state(60, view));
        h.run_steps(5);
        assert!(
            h.query_by_label("f30.docx").is_none(),
            "前提: f30.docx は最初は描かれていない（{view:?}）"
        );
        h.get_by_label("f0.docx").focus();
        h.run_steps(5);
        hold_tab_until(&mut h, "f30.docx", false)
            .unwrap_or_else(|e| panic!("前進（{view:?}）: {e}"));
        h.run_steps(30);
        hold_tab_until(&mut h, "f0.docx", true).unwrap_or_else(|e| panic!("後退（{view:?}）: {e}"));
    }

    /// 既定の高さだけでなく、ウィンドウの高さを 2px 刻みで変えても Tab の押しっぱなしで表の外へ抜けない。
    /// 抜けるかどうかは表示領域の下端が行のどこで切れるか（行の位相）で変わり、既定の 720 だけでは
    /// 690〜696・714・724〜740 で抜けるのを見逃していた（2026-10-25、余白 1 行・行間を変える前のコードで確認。
    /// 抜けたのはファイル別だけで、一覧はこの範囲では余白 1 行でも抜けなかった）。
    /// 範囲は行ピッチ 24 の 1 周期ずつに分け、テストを並列に走らせる。
    fn assert_held_tab_keeps_up_at_every_height(
        view: ViewMode,
        heights: std::ops::RangeInclusive<u32>,
    ) {
        let mut fails = Vec::new();
        for height in heights.step_by(2) {
            let size = egui::vec2(default_window().x, height as f32);
            let mut h = crate::test_support::app_harness_animated(size, many_files_state(60, view));
            h.run_steps(5);
            h.get_by_label("f0.docx").focus();
            h.run_steps(5);
            if let Err(e) = hold_tab_until(&mut h, "f30.docx", false) {
                fails.push(format!("高さ {height} 前進: {e}"));
                continue;
            }
            h.run_steps(30);
            if let Err(e) = hold_tab_until(&mut h, "f0.docx", true) {
                fails.push(format!("高さ {height} 後退: {e}"));
            }
        }
        assert!(fails.is_empty(), "{view:?}: {fails:#?}");
    }

    #[test]
    fn held_tab_keeps_up_at_every_window_height_in_the_list_view_690_to_714() {
        assert_held_tab_keeps_up_at_every_height(ViewMode::List, 690..=714);
    }

    #[test]
    fn held_tab_keeps_up_at_every_window_height_in_the_list_view_716_to_740() {
        assert_held_tab_keeps_up_at_every_height(ViewMode::List, 716..=740);
    }

    #[test]
    fn held_tab_keeps_up_at_every_window_height_in_the_grouped_view_690_to_714() {
        assert_held_tab_keeps_up_at_every_height(ViewMode::Grouped, 690..=714);
    }

    #[test]
    fn held_tab_keeps_up_at_every_window_height_in_the_grouped_view_716_to_740() {
        assert_held_tab_keeps_up_at_every_height(ViewMode::Grouped, 716..=740);
    }

    #[test]
    fn held_tab_keeps_up_with_the_scroll_in_the_list_view() {
        assert_held_tab_keeps_up_with_the_scroll(ViewMode::List);
    }

    #[test]
    fn held_tab_keeps_up_with_the_scroll_in_the_grouped_view() {
        assert_held_tab_keeps_up_with_the_scroll(ViewMode::Grouped);
    }

    #[test]
    fn tab_walks_through_undrawn_rows_in_the_list_view() {
        assert_tab_walks_through_undrawn_rows(ViewMode::List);
    }

    #[test]
    fn tab_walks_through_undrawn_rows_in_the_grouped_view() {
        assert_tab_walks_through_undrawn_rows(ViewMode::Grouped);
    }

    /// 一覧で、中心が表示領域の下端にちょうど来る（下半分が見えない）行まで表をスクロールし、
    /// その行のファイル名を返す。
    ///
    /// 表示領域の下端が行のどこで切れるか（ウィンドウ・入力部の高さで変わる）に依存しないよう、
    /// 下端にかかる行が描かれていなければ、最後に描かれた行の 1 つ下の行（行ピッチ `ROW_HEIGHT`）の
    /// 中心が下端に来るまでスクロールし、そこに来た行を選ぶ。
    fn scroll_a_row_to_half_visible(h: &mut egui_kittest::Harness<'static, AppState>) -> String {
        let (vp, _) = viewport_and_strip(h);
        let centers: Vec<(String, f32)> = (0..60)
            .map(|i| format!("f{i}.docx"))
            .filter_map(|n| {
                let y = h.query_by_label(&n)?.rect().center().y;
                Some((n, y))
            })
            .collect();
        let straddling = centers.iter().find(|(_, y)| *y >= vp.max.y - 1.0);
        let shift = match straddling {
            Some((_, y)) => y - vp.max.y,
            None => {
                let last = centers.iter().map(|(_, y)| *y).fold(f32::MIN, f32::max);
                assert!(last > f32::MIN, "前提: 行が描かれている");
                last + ROW_HEIGHT - vp.max.y
            }
        };
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(vp.center()));
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -shift),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Default::default(),
        });
        h.step();
        h.run_steps(30);
        let name = (0..60)
            .map(|i| format!("f{i}.docx"))
            .min_by(|a, b| {
                let d = |n: &String| {
                    h.query_by_label(n)
                        .map_or(f32::MAX, |l| (l.rect().center().y - vp.max.y).abs())
                };
                d(a).total_cmp(&d(b))
            })
            .expect("前提: 行が描かれている");
        let y = h.get_by_label(&name).rect().center().y;
        assert!(
            (y - vp.max.y).abs() < 2.0,
            "前提: {name} の中心 {y} が表示領域の下端 {} にある",
            vp.max.y
        );
        name
    }

    /// 下端の半分見えている行をマウスでクリックしても、表はスクロールしない。1 回目のクリックで
    /// 動くと、2 回目（ダブルクリックの後半）が別の行に当たる。
    /// 注意: このテストは `scroll_into_view_on_key_focus` のポインタのガードでは通っていない。
    /// egui はマウスクリックでは Label にフォーカスを渡さず `gained_focus` が立たないので、
    /// ガードを外しても通る。利用者側の振る舞い（クリックで動かない）の回帰防止として置く。
    /// ガード自体は次のテストが見る。
    #[test]
    fn clicking_a_half_visible_row_does_not_scroll_the_table() {
        let mut h = app_harness(default_window(), many_files_state(60, ViewMode::List));
        h.run_steps(5);
        let name = scroll_a_row_to_half_visible(&mut h);
        let (vp, _) = viewport_and_strip(&h);
        let before = h.get_by_label(&name).rect();
        let click = egui::pos2(before.center().x, (before.top() + vp.max.y) / 2.0);
        crate::test_support::click_at(&h, click);
        h.step();
        h.run_steps(30);
        assert_eq!(h.get_by_label(&name).rect(), before, "クリックで表が動いた");
    }

    /// マウスのボタンが押されているフレームでフォーカスが移っても動かさない（キーボード専用の
    /// スクロールをマウス操作に混ぜない）。下端の半分見えている行のファイル名にフォーカスを
    /// 移すのと同じフレームでボタンを押す。
    #[test]
    fn focus_gained_while_the_mouse_button_is_down_does_not_scroll_the_table() {
        let mut h = app_harness(default_window(), many_files_state(60, ViewMode::List));
        h.run_steps(5);
        let name = scroll_a_row_to_half_visible(&mut h);
        let (vp, _) = viewport_and_strip(&h);
        let before = h.get_by_label(&name).rect();
        let at = egui::pos2(before.center().x, (before.top() + vp.max.y) / 2.0);
        h.event(egui::Event::PointerMoved(at));
        h.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.get_by_label(&name).focus();
        h.step();
        h.run_steps(30);
        assert_eq!(
            h.get_by_label(&name).rect(),
            before,
            "ボタンを押している間にスクロールした"
        );
    }

    /// 幅 `DETAIL_PANE_MIN_WINDOW_WIDTH` をまたいで詳細ペインが出入りしても、ファイル名のセルは
    /// フォーカスを保つ。
    #[test]
    fn focused_file_name_cell_keeps_focus_when_the_detail_pane_toggles() {
        use crate::detail_pane::{DETAIL_EMPTY_HINT, DETAIL_PANE_MIN_WINDOW_WIDTH};
        let wide = egui::vec2(DETAIL_PANE_MIN_WINDOW_WIDTH + 200.0, default_window().y);
        let narrow = egui::vec2(DETAIL_PANE_MIN_WINDOW_WIDTH - 100.0, default_window().y);
        for view in [ViewMode::List, ViewMode::Grouped] {
            let mut h = app_harness(wide, many_files_state(5, view));
            h.run_steps(5);
            assert!(
                h.query_by_label(DETAIL_EMPTY_HINT).is_some(),
                "前提: 広い幅で詳細ペインが出ている（{view:?}）"
            );
            let target = "f2.docx";
            h.get_by_label(target).focus();
            h.run();
            assert!(
                h.get_by_label(target).is_focused(),
                "前提: フォーカス（{view:?}）"
            );
            h.set_size(narrow);
            h.run_steps(5);
            assert!(
                h.query_by_label(DETAIL_EMPTY_HINT).is_none(),
                "前提: 狭い幅で詳細ペインが消えている（{view:?}）"
            );
            assert!(
                h.get_by_label(target).is_focused(),
                "詳細ペインが消えたらファイル名のセルのフォーカスが外れた（{view:?}）"
            );
            h.set_size(wide);
            h.run_steps(5);
            assert!(
                h.query_by_label(DETAIL_EMPTY_HINT).is_some(),
                "前提: 広い幅に戻すと詳細ペインが出ている（{view:?}）"
            );
            assert!(
                h.get_by_label(target).is_focused(),
                "詳細ペインが出たらファイル名のセルのフォーカスが外れた（{view:?}）"
            );
        }
    }

    /// ファイル別表示の見出し行のファイル名は、幅の変化でフォルダ名が出入りしてもフォーカスを保つ。
    /// フォルダ名は同じ子 Ui の直前に置かれ、残り幅が `FOLDER_MIN_WIDTH` 以上のときだけ出る。
    /// 子 Ui の id は親の自動 id カウンタから決まるので、見出し行の部品を明示 id で固定しないと
    /// フォルダ名が消えた瞬間にファイル名の id がずれてフォーカスが外れる。
    #[test]
    fn focused_group_header_file_name_keeps_focus_when_the_folder_name_toggles() {
        let name = format!("dir\\{}.docx", "n".repeat(70));
        let label = format!("{}.docx", "n".repeat(70));
        let mut state = state_with_hits(&[(name.as_str(), 2)]);
        state.view_mode = ViewMode::Grouped;
        let mut h = app_harness(default_window(), state);
        h.run_steps(3);
        assert!(
            h.query_by_label_contains("dir\\").is_some(),
            "前提: 既定の幅ではフォルダ名が出ている"
        );
        h.get_by_label(&label).focus();
        h.run();
        assert!(h.get_by_label(&label).is_focused(), "前提: フォーカス");
        let mut w = default_window().x;
        let mut folder_gone = false;
        while w > min_window().x {
            w = (w - 10.0).max(min_window().x);
            h.set_size(egui::vec2(w, default_window().y));
            h.run_steps(3);
            folder_gone |= h.query_by_label_contains("dir\\").is_none();
            assert!(
                h.get_by_label(&label).is_focused(),
                "幅を縮めたら見出し行のファイル名のフォーカスが外れた（幅 {w}、フォルダ名の有無: {}）",
                h.query_by_label_contains("dir\\").is_some()
            );
        }
        assert!(folder_gone, "前提: 幅を縮める途中でフォルダ名が消えた");
        // 逆方向: 広げてフォルダ名が再び出ても外れない
        while w < default_window().x {
            w = (w + 10.0).min(default_window().x);
            h.set_size(egui::vec2(w, default_window().y));
            h.run_steps(3);
            assert!(
                h.get_by_label(&label).is_focused(),
                "幅を広げたら見出し行のファイル名のフォーカスが外れた（幅 {w}）"
            );
        }
        assert!(
            h.query_by_label_contains("dir\\").is_some(),
            "前提: 広げるとフォルダ名が再び出ている"
        );
    }

    /// 一覧表示の列見出しの並べ替えボタンは、詳細ペインが出入りしてもフォーカスを保つ。
    /// ヘッダーセルの中身の自動 id は、ルートで出入りする詳細ペインの分だけずれる。
    /// 列ごとに明示 id で固定しないと、ペインが消えた瞬間にフォーカスが外れる。
    #[test]
    fn focused_list_sort_button_keeps_focus_when_the_detail_pane_toggles() {
        use crate::detail_pane::{DETAIL_EMPTY_HINT, DETAIL_PANE_MIN_WINDOW_WIDTH};
        let wide = egui::vec2(DETAIL_PANE_MIN_WINDOW_WIDTH + 200.0, default_window().y);
        let narrow = egui::vec2(DETAIL_PANE_MIN_WINDOW_WIDTH - 100.0, default_window().y);
        // 「種別」は入力部のチップにも同名のボタンがあるので、表の見出し（いちばん下）を選ぶ。
        fn sort_button<'a>(
            h: &'a egui_kittest::Harness<'static, AppState>,
            name: &'a str,
        ) -> egui_kittest::Node<'a> {
            h.query_all_by_role_and_label(egui::accesskit::Role::Button, name)
                .max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
                .expect("並べ替えボタンがある")
        }
        for (col, name, _) in LIST_COLUMNS.iter().filter(|(c, _, _)| c.is_sortable()) {
            let mut state = state_with_hits(&[("a.docx", 1), ("b.docx", 1)]);
            state.view_mode = ViewMode::List;
            let mut h = app_harness(wide, state);
            h.run_steps(5);
            assert!(
                h.query_by_label(DETAIL_EMPTY_HINT).is_some(),
                "前提: 広い幅で詳細ペインが出ている（{col:?}）"
            );
            sort_button(&h, name).focus();
            h.run();
            assert!(
                sort_button(&h, name).is_focused(),
                "前提: フォーカス（{col:?}）"
            );
            h.set_size(narrow);
            h.run_steps(5);
            assert!(
                h.query_by_label(DETAIL_EMPTY_HINT).is_none(),
                "前提: 狭い幅で詳細ペインが消えている（{col:?}）"
            );
            assert!(
                sort_button(&h, name).is_focused(),
                "詳細ペインが消えたら並べ替えボタンのフォーカスが外れた（{col:?}）"
            );
            h.set_size(wide);
            h.run_steps(5);
            assert!(
                h.query_by_label(DETAIL_EMPTY_HINT).is_some(),
                "前提: 広い幅に戻すと詳細ペインが出ている（{col:?}）"
            );
            assert!(
                sort_button(&h, name).is_focused(),
                "詳細ペインが出たら並べ替えボタンのフォーカスが外れた（{col:?}）"
            );
        }
    }

    /// ファイル別表示の「すべて折りたたむ」ボタンは、詳細ペインが出入りしてもフォーカスを保つ。
    /// 列見出しの中身の自動 id はルートの詳細ペインの出入りでずれるので、明示 id で固定しないと
    /// ペインが消えた瞬間にフォーカスが外れる。
    #[test]
    fn focused_bulk_toggle_keeps_focus_when_the_detail_pane_toggles() {
        use crate::detail_pane::{DETAIL_EMPTY_HINT, DETAIL_PANE_MIN_WINDOW_WIDTH};
        let wide = egui::vec2(DETAIL_PANE_MIN_WINDOW_WIDTH + 200.0, default_window().y);
        let narrow = egui::vec2(DETAIL_PANE_MIN_WINDOW_WIDTH - 100.0, default_window().y);
        let mut state = state_with_hits(&[("a.docx", 2), ("b.docx", 2)]);
        state.view_mode = ViewMode::Grouped;
        let mut h = app_harness(wide, state);
        h.run_steps(5);
        assert!(
            h.query_by_label(DETAIL_EMPTY_HINT).is_some(),
            "前提: 広い幅で詳細ペインが出ている"
        );
        h.get_by_label(COLLAPSE_ALL_LABEL).focus();
        h.run();
        assert!(
            h.get_by_label(COLLAPSE_ALL_LABEL).is_focused(),
            "前提: フォーカス"
        );
        h.set_size(narrow);
        h.run_steps(5);
        assert!(
            h.query_by_label(DETAIL_EMPTY_HINT).is_none(),
            "前提: 狭い幅で詳細ペインが消えている"
        );
        assert!(
            h.get_by_label(COLLAPSE_ALL_LABEL).is_focused(),
            "詳細ペインが消えたら一括トグルのフォーカスが外れた"
        );
        h.set_size(wide);
        h.run_steps(5);
        assert!(
            h.query_by_label(DETAIL_EMPTY_HINT).is_some(),
            "前提: 広い幅に戻すと詳細ペインが出ている"
        );
        assert!(
            h.get_by_label(COLLAPSE_ALL_LABEL).is_focused(),
            "詳細ペインが出たら一括トグルのフォーカスが外れた"
        );
    }

    #[test]
    fn empty_state_shows_the_guide() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        assert!(h.query_by_label(&empty_state_guide()).is_some());
    }

    /// 案内文が指すボタン名は、実在のボタン名（`SEARCH_BUTTON_LABEL`）と食い違わない。
    #[test]
    fn empty_state_guide_names_the_search_button() {
        let label = office_grep::search_controller::SEARCH_BUTTON_LABEL;
        let guide = empty_state_guide();
        assert!(
            guide.contains(&format!("「{label}」")),
            "案内文がボタン名を指していない: {guide}"
        );
    }

    /// 第3段キャッシュはグループ表示で描くときだけ計算する。
    #[test]
    fn grouped_rows_are_cached_only_for_the_grouped_view() {
        let mut state = state_with_hits(&[("a.docx", 2)]);
        state.refresh_view_order();
        assert_eq!(state.view_cache.rows.len(), 3, "見出し 1 + ヒット 2");
        state.view_mode = ViewMode::List;
        state.refresh_view_order();
        assert!(state.view_cache.rows.is_empty(), "一覧では計算しない");
        state.view_mode = ViewMode::Grouped;
        state.search.set_searching_for_test(true);
        state.refresh_view_order();
        assert!(state.view_cache.rows.is_empty(), "検索中は一覧");
    }

    #[test]
    fn collapsing_rebuilds_rows_and_selection_survives_being_hidden() {
        let mut state = state_with_hits(&[("a.docx", 2)]);
        state.selected = Some(1);
        state.refresh_view_order();
        state.collapsed.insert("C:/tmp/a.docx".into());
        state.collapsed_rev += 1;
        state.refresh_view_order();
        assert_eq!(state.view_cache.rows.len(), 1, "見出しだけ");
        assert_eq!(state.selected, Some(1), "見えなくても選択は保持");
    }

    /// 帯（faint）や選択行に載る控えめな文字は、`weak_text_color` ではなく専用の色で描く（DP-UI-5）。
    /// 描かれた文字の色を読む（色の定数を読み返すだけにしない）。
    #[test]
    fn subdued_texts_are_drawn_with_the_subdued_color() {
        use crate::test_support::{app_harness_themed, drawn_text_colors};
        for (theme, dark) in [(egui::Theme::Light, false), (egui::Theme::Dark, true)] {
            let want = crate::theme::subdued_text_color(dark);

            // 見出し行のフォルダ名と「N 件」。合計（ツールバーの「5 件」）と見出しの件数が
            // 文字列で衝突しないように 2 + 3 にする。
            let state = state_with_hits(&[("sub\\a.docx", 2), ("sub\\b.docx", 3)]);
            let mut h = app_harness_themed(default_window(), state, theme);
            h.run();
            for text in ["sub\\", "2 件", "3 件"] {
                let colors = drawn_text_colors(&h, text);
                assert!(!colors.is_empty(), "dark={dark}: {text:?} が描かれていない");
                assert!(
                    colors.iter().all(|&c| c == want),
                    "dark={dark}: {text:?} の色 {colors:?} が控えめな色 {want:?} でない"
                );
            }

            // ヒット行の種別タグ。選択行の上でも、選択していない行でも同じ色。
            // 選択すると詳細ペインにも同じ文字が出る（そちらは panel 上の weak）ので、
            // 選択時は「行の分が控えめな色で描かれている」ことを見る。
            for selected in [Some(0), None] {
                let mut state = state_with_hits(&[("sub\\a.docx", 1)]);
                state.search.results[0].item_type = office_grep::result::ItemType::Comment;
                state.selected = selected;
                let mut h = app_harness_themed(default_window(), state, theme);
                h.run();
                let colors = drawn_text_colors(&h, "コメント");
                assert!(
                    colors.contains(&want),
                    "dark={dark} selected={selected:?}: 種別タグの色 {colors:?} に {want:?} がない"
                );
                if selected.is_none() {
                    assert!(colors.iter().all(|&c| c == want), "{colors:?}");
                }
            }
        }
    }

    /// ファイル別表示では、絞り込みの打鍵や ▼/▶ のたびに全件ソートを走らせない（DP-SORT-10）。
    /// 件数が変わったときと検索完了時にだけ 1 回走る。
    #[test]
    fn grouped_view_sorts_only_when_results_change() {
        use office_grep::app_logic::folder_sort_runs;
        let mut state = state_with_hits(&[("b\\x.docx", 2), ("a\\y.docx", 2), ("a\\z.docx", 1)]);
        state.search.search_done = false;
        state.search.set_searching_for_test(true);
        let base = folder_sort_runs();

        // 検索中は一覧で描くのでファイル別のソートは走らない。
        state.refresh_view_order();
        assert_eq!(folder_sort_runs(), base, "検索中");

        // 完了すると 1 回だけ走る。
        state.search.set_searching_for_test(false);
        state.search.search_done = true;
        state.refresh_view_order();
        assert_eq!(folder_sort_runs(), base + 1, "検索完了時");
        state.refresh_view_order();
        assert_eq!(folder_sort_runs(), base + 1, "何も変わらなければ走らない");

        // (a) 絞り込み文字列だけを変える。
        for f in ["x", "xy", "", "a", "a\\"] {
            state.result_filename_filter = f.into();
            state.refresh_view_order();
        }
        assert_eq!(folder_sort_runs(), base + 1, "打鍵では走らない");

        // (b) collapsed_rev だけを変える。
        let path = state.search.results[0].file_path.clone();
        for i in 0..4 {
            if i % 2 == 0 {
                state.collapsed.insert(path.clone());
            } else {
                state.collapsed.remove(&path);
            }
            state.collapsed_rev += 1;
            state.refresh_view_order();
        }
        assert_eq!(folder_sort_runs(), base + 1, "▼/▶ では走らない");

        // 件数が変わったら 1 回だけ走る。
        let extra = state.search.results[0].clone();
        state.search.results.push(extra);
        state.refresh_view_order();
        state.refresh_view_order();
        assert_eq!(folder_sort_runs(), base + 2, "件数が変わったとき");
    }

    /// 10 万件のファイル別表示で、打鍵・▼/▶・検索完了後の初回構築が 1 回あたり何 ms かかるかを測る。
    /// 実行: `cargo test --release -p office_grep_gui bench_grouped -- --ignored --nocapture`
    /// 数値は `docs/PERFORMANCE.md` に転記する。通常のテストでは走らせない。
    #[test]
    #[ignore = "性能実測（release で --ignored 付きで実行する）"]
    fn bench_grouped_view_100k() {
        use std::time::Instant;
        // 2 万ファイル x 5 ヒット = 10 万件。200 フォルダに 100 ファイルずつ。
        let names: Vec<String> = (0..20_000)
            .map(|f| format!("dir{:03}/file{:05}.docx", f % 200, f))
            .collect();
        let files: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 5)).collect();
        let mut state = state_with_hits(&files);
        assert_eq!(state.search.results.len(), 100_000);

        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
        let median = |mut v: Vec<f64>| {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v[v.len() / 2]
        };

        let t = Instant::now();
        state.refresh_view_order();
        let first = ms(t);

        // 打鍵 1 回（絞り込み空 → 1 文字）。毎回空に戻してから測る。
        let mut v = Vec::new();
        for _ in 0..5 {
            state.result_filename_filter.clear();
            state.refresh_view_order();
            state.result_filename_filter = "1".into();
            let t = Instant::now();
            state.refresh_view_order();
            v.push(ms(t));
        }
        let key_from_empty = median(v);

        // 打鍵 1 回（絞り込み中: "1" <-> "12"）
        let mut v = Vec::new();
        for i in 0..6 {
            state.result_filename_filter = if i % 2 == 0 { "12" } else { "1" }.into();
            let t = Instant::now();
            state.refresh_view_order();
            v.push(ms(t));
        }
        let key_while_filtering = median(v);

        // ▼/▶ 1 回（絞り込みなし）
        state.result_filename_filter.clear();
        state.refresh_view_order();
        let path = state.search.results[0].file_path.clone();
        let mut v = Vec::new();
        for i in 0..6 {
            if i % 2 == 0 {
                state.collapsed.insert(path.clone());
            } else {
                state.collapsed.remove(&path);
            }
            state.collapsed_rev += 1;
            let t = Instant::now();
            state.refresh_view_order();
            v.push(ms(t));
        }
        let toggle = median(v);

        println!(
            "BENCH 100k grouped: first_build={first:.1}ms key_from_empty={key_from_empty:.1}ms \
             key_while_filtering={key_while_filtering:.1}ms toggle={toggle:.1}ms"
        );
    }

    // ── キーボードでの選択（spec 2026-10-10） ──────────────

    /// 選択中のヒットの該当箇所（`state_with_hits` では全体の通し番号「本文 g」で一意）。
    fn selected_text(h: &egui_kittest::Harness<'static, AppState>) -> Option<String> {
        h.state()
            .selected
            .map(|i| h.state().search.results[i].highlighted.clone())
    }

    fn press(h: &mut egui_kittest::Harness<'static, AppState>, key: egui::Key) {
        h.key_press(key);
        h.run();
    }

    #[test]
    fn keyboard_arrows_home_end_move_over_hit_rows() {
        for view in [ViewMode::List, ViewMode::Grouped] {
            let mut state = state_with_hits(&[("a.docx", 2), ("b.docx", 1)]);
            state.view_mode = view;
            let mut h = app_harness(default_window(), state);
            h.run();
            press(&mut h, egui::Key::ArrowDown);
            assert_eq!(
                selected_text(&h).as_deref(),
                Some("本文 1"),
                "{view:?}: 選択なしから先頭"
            );
            press(&mut h, egui::Key::ArrowDown);
            press(&mut h, egui::Key::ArrowDown);
            assert_eq!(
                selected_text(&h).as_deref(),
                Some("本文 3"),
                "{view:?}: b.docx の見出し行を飛ばす"
            );
            press(&mut h, egui::Key::ArrowDown);
            assert_eq!(
                selected_text(&h).as_deref(),
                Some("本文 3"),
                "{view:?}: 末尾で止まる"
            );
            press(&mut h, egui::Key::Home);
            assert_eq!(
                selected_text(&h).as_deref(),
                Some("本文 1"),
                "{view:?}: Home"
            );
            press(&mut h, egui::Key::End);
            assert_eq!(
                selected_text(&h).as_deref(),
                Some("本文 3"),
                "{view:?}: End"
            );
            press(&mut h, egui::Key::ArrowUp);
            assert_eq!(selected_text(&h).as_deref(), Some("本文 2"), "{view:?}: ↑");
        }
    }

    /// Tab でセルに寄せた後の ↓ は、選択を動かし、egui の矢印キーによるフォーカス移動
    /// （`Memory::begin_pass` の `FocusDirection::Down`）を起こさない。
    #[test]
    fn keyboard_arrow_after_tab_moves_the_selection_not_the_focus() {
        let mut h = app_harness(default_window(), many_files_state(5, ViewMode::List));
        h.run();
        h.get_by_label("f1.docx").focus();
        h.run();
        assert!(h.get_by_label("f1.docx").is_focused(), "前提: フォーカス");
        press(&mut h, egui::Key::ArrowDown);
        assert!(h.state().selected.is_some(), "選択が動く");
        assert_eq!(
            h.ctx.memory(|m| m.focused()),
            None,
            "フォーカスは外れる（隣のセルへ移らない）"
        );
    }

    #[test]
    fn keyboard_keys_are_left_to_the_focused_text_field() {
        use crate::input_panel::PATTERN_FIELD_LABEL;
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 3)]));
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run();
        for key in [
            egui::Key::ArrowDown,
            egui::Key::ArrowUp,
            egui::Key::Home,
            egui::Key::End,
        ] {
            press(&mut h, key);
            assert_eq!(h.state().selected, None, "{key:?} を横取りした");
        }
    }

    #[test]
    fn keyboard_keys_are_left_to_an_open_popover() {
        use crate::input_panel::CHIP_TYPES;
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 3)]));
        h.run();
        h.get_by_label(CHIP_TYPES).click();
        h.run();
        assert!(
            egui::Popup::is_any_open(&h.ctx),
            "前提: ポップオーバーが開いている"
        );
        press(&mut h, egui::Key::ArrowDown);
        assert_eq!(h.state().selected, None);
    }

    #[test]
    fn keyboard_end_scrolls_the_last_row_into_view() {
        for view in [ViewMode::List, ViewMode::Grouped] {
            let mut h = app_harness(default_window(), many_files_state(60, view));
            h.run_steps(5);
            assert!(
                h.query_by_label("f59.docx").is_none(),
                "前提: 最後の行は描かれていない（{view:?}）"
            );
            h.key_press(egui::Key::End);
            h.run_steps(5);
            assert_eq!(selected_text(&h).as_deref(), Some("本文 60"), "{view:?}");
            assert!(
                h.query_by_label("f59.docx").is_some(),
                "End で表がスクロールしない（{view:?}）"
            );
        }
    }

    #[test]
    fn keyboard_page_down_moves_about_one_page_and_scrolls() {
        let mut h = app_harness(default_window(), many_files_state(60, ViewMode::List));
        h.run_steps(5);
        press(&mut h, egui::Key::Home);
        h.key_press(egui::Key::PageDown);
        h.run_steps(5);
        // 1 ページの行数は `max(1, floor((表の領域の高さ - HEADER_HEIGHT) / ROW_HEIGHT))`。
        // 既定ウィンドウでは表の領域が 548.75px（実測。入力部の行間を 6 にした 2026-10-25 に測り直した。
        // 以前は 554.75）なので floor((548.75-24)/24) = 21。
        // 計算式を外から求め直せないため、実測した値を固定する（レイアウトが変わったら、
        // この値を実測し直す。`- HEADER_HEIGHT` の欠落や floor→ceil だと 22 になり検出できる）。
        const PAGE: usize = 21;
        assert_eq!(
            h.state().selected,
            Some(PAGE),
            "1 回目の PageDown でちょうど 1 ページ進む"
        );
        // 1 回目は画面の下端の行に着くだけでスクロールしなくても見えるため、
        // 2 回目で画面外へ出る移動にする（スクロールの有無を区別するため）。
        let target = h.state().search.results[2 * PAGE].file_name.clone();
        assert!(
            h.query_by_label(&target).is_none(),
            "前提: 移動先の行 {target} はまだ描かれていない"
        );
        h.key_press(egui::Key::PageDown);
        h.run_steps(5);
        let sel = h.state().selected.expect("PageDown で選択される");
        assert_eq!(sel, 2 * PAGE, "2 回目もちょうど 1 ページ進む");
        let name = h.state().search.results[sel].file_name.clone();
        assert!(
            h.query_by_label(&name).is_some(),
            "選んだ行 {name} が描かれる"
        );
    }

    /// ↓ で表示範囲の外の行へ移ると、表がスクロールしてその行が描かれる（一覧・ファイル別とも）。
    /// 先頭から ↓ を 1 つずつ押し、毎回、選んだ行が描かれていることを確かめる。
    /// 1 回で動くのは 1 行なので、スクロールが無いと、表示範囲の下端を越えた時点で行が描かれなくなる。
    #[test]
    fn keyboard_arrow_down_scrolls_to_the_row_below_the_view() {
        for view in [ViewMode::List, ViewMode::Grouped] {
            let mut h = app_harness(default_window(), many_files_state(60, view));
            h.run_steps(5);
            assert!(
                h.query_by_label("f30.docx").is_none(),
                "前提: 30 行目は表示範囲の外（{view:?}）"
            );
            press(&mut h, egui::Key::Home);
            for _ in 0..30 {
                h.key_press(egui::Key::ArrowDown);
                h.run_steps(5);
                let sel = h.state().selected.expect("選択される");
                let name = h.state().search.results[sel].file_name.clone();
                assert!(
                    h.query_by_label(&name).is_some(),
                    "↓ で表がスクロールしない: 選んだ行 {name} が描かれていない（{view:?}）"
                );
            }
            assert_eq!(h.state().selected, Some(30), "{view:?}");
            assert!(
                h.query_by_label("f0.docx").is_none(),
                "前提: 先頭の行は表示範囲の外へ出ている（{view:?}）"
            );
        }
    }

    fn ctrl() -> egui::Modifiers {
        // Windows の egui-winit は Ctrl で ctrl と command の両方を立てる
        egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        }
    }

    fn txt_state() -> AppState {
        let mut state = state_with_hits(&[("a.txt", 2)]);
        state.open_path = crate::test_support::record_open;
        state
    }

    #[test]
    fn keyboard_enter_opens_the_selected_row() {
        let mut h = app_harness(default_window(), txt_state());
        h.run();
        crate::test_support::opened_paths(); // 記録を空にする
        press(&mut h, egui::Key::ArrowDown);
        press(&mut h, egui::Key::Enter);
        assert_eq!(
            crate::test_support::opened_paths(),
            vec![std::path::PathBuf::from("C:/tmp/a.txt")]
        );
    }

    #[test]
    fn keyboard_enter_after_a_click_on_the_blank_opens_the_row() {
        let mut h = app_harness(default_window(), txt_state());
        h.run();
        crate::test_support::opened_paths();
        let hit = h.get_by_label("本文 2").rect();
        crate::test_support::click_at(&h, egui::pos2(hit.right() + 40.0, hit.center().y));
        h.run();
        assert_eq!(
            selected_text(&h).as_deref(),
            Some("本文 2"),
            "前提: 余白のクリックで選択"
        );
        press(&mut h, egui::Key::Enter);
        assert_eq!(crate::test_support::opened_paths().len(), 1);
    }

    /// 選択行（a.txt）とフォーカス中のセル（b.txt の見出し）を別のファイルにする。
    /// 同じファイルだと、選択行の側が Enter を消費してセルの擬似クリックが起きなくても
    /// 「1 件開いた」になり、誤った経路を検出できない。
    #[test]
    fn keyboard_enter_on_a_focused_cell_opens_that_cell_only() {
        let mut state = state_with_hits(&[("a.txt", 1), ("b.txt", 1)]);
        state.open_path = crate::test_support::record_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        press(&mut h, egui::Key::ArrowDown); // a.txt のヒットを選ぶ
        assert_eq!(
            selected_text(&h).as_deref(),
            Some("本文 1"),
            "前提: a.txt を選択"
        );
        crate::test_support::opened_paths();
        h.get_by_label("b.txt").focus();
        h.run();
        press(&mut h, egui::Key::Enter);
        assert_eq!(
            crate::test_support::opened_paths(),
            vec![std::path::PathBuf::from("C:/tmp/b.txt")],
            "フォーカス中のセル（b.txt）だけが開く"
        );
    }

    /// 検索語欄は Enter のフレームでフォーカスを手放す。表の描画時点の判定だけだと、
    /// 検索中（新しい検索が始まらず選択も消えない）に Enter が選択行を開いてしまう。
    #[test]
    fn keyboard_enter_in_the_pattern_field_does_not_open_the_selected_row() {
        use crate::input_panel::PATTERN_FIELD_LABEL;
        let mut state = txt_state();
        state.selected = Some(0);
        state.search.set_searching_for_test(true);
        let mut h = app_harness(default_window(), state);
        // 検索中は毎フレーム再描画を求めるので run() は収束しない。固定回数だけ進める。
        h.run_steps(3);
        crate::test_support::opened_paths();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run_steps(3);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert!(crate::test_support::opened_paths().is_empty());
    }

    #[test]
    fn keyboard_ctrl_e_opens_the_folder_of_the_selected_row() {
        let mut h = app_harness(default_window(), txt_state());
        h.run();
        press(&mut h, egui::Key::ArrowDown);
        crate::test_support::opened_paths();
        h.key_press_modifiers(ctrl(), egui::Key::E);
        h.run();
        assert_eq!(
            crate::test_support::opened_paths(),
            vec![std::path::PathBuf::from("C:/tmp")]
        );
    }

    /// Ctrl+C は egui-winit が `Event::Copy` に変換し、`Key::C` は届かない。
    /// `key_press_modifiers(.., Key::C)` では実機と違う入力になるので、`Event::Copy` を直接送る。
    #[test]
    fn keyboard_copy_event_copies_the_location_of_the_selected_row() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 2)]));
        h.run();
        press(&mut h, egui::Key::ArrowDown);
        h.input_mut().events.push(egui::Event::Copy);
        h.step();
        assert_eq!(copied_text(&h).as_deref(), Some("a.docx 段落 1"));
        // 通知（トースト）の数で観測する（描画は画面に塗られるだけでラベルとして引けない）。
        assert_eq!(h.state().toasts.len(), 1, "コピーの通知が 1 件出る");
    }

    #[test]
    fn keyboard_copy_event_is_left_to_a_label_text_selection() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 2)]));
        h.run();
        press(&mut h, egui::Key::ArrowDown);
        // 該当箇所「本文 2」の文字をドラッグで選ぶ
        let r = h.get_by_label("本文 2").rect();
        let (from, to) = (r.center(), r.right_center() - egui::vec2(1.0, 0.0));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        // 押す前にポインタを置くフレームが要る（同じフレームだと、押した時点でラベルの上と
        // みなされず選択が始まらない）。また左端は選択が始まらないので中央から押す。
        h.input_mut().events.push(egui::Event::PointerMoved(from));
        h.step();
        h.input_mut().events.push(button(from, true));
        h.step();
        h.input_mut().events.push(egui::Event::PointerMoved(to));
        h.step();
        h.input_mut().events.push(button(to, false));
        h.step();
        assert!(
            h.ctx
                .plugin::<egui::text_selection::LabelSelectionState>()
                .lock()
                .has_selection(),
            "前提: ラベルの文字列が選ばれている"
        );
        h.input_mut().events.push(egui::Event::Copy);
        h.step();
        assert_eq!(
            selected_text(&h).as_deref(),
            Some("本文 1"),
            "前提: ドラッグでは選択行は動かない（選択行の場所は「a.docx 段落 1」のまま）"
        );
        // `copied_text` は最初の CopyText を返す。こちらのキー処理は表の描画前に実行するので、
        // 横取りすると場所が最初の CopyText になる。ラベル側のコピーはパスの終わり（on_end_pass）
        // なので、横取りしなければ最初の CopyText はラベルの文字列になる。
        let copied = copied_text(&h).expect("前提: ラベルの選択がコピーされる");
        assert!(
            !copied.is_empty() && "本文 2".contains(copied.as_str()),
            "コピーされたのがラベルの文字列（全体か一部）でない: {copied:?}"
        );
        assert!(
            h.state().toasts.is_empty(),
            "場所のコピーの通知が出ている（場所のコピーを実行した）"
        );
    }

    /// 該当箇所の文字を 1 回クリックすると、egui は幅 0 のラベル選択を作り、Ctrl+C で
    /// ラベル全体をコピーする（ユーザー決定: ラベルを優先）。その後キーで選択を動かすと
    /// ラベルの選択が解除され、Ctrl+C は場所になる。
    #[test]
    fn keyboard_move_clears_the_label_selection_left_by_a_click() {
        let mut h = app_harness(default_window(), state_with_hits(&[("a.docx", 3)]));
        h.run();
        h.get_by_label("本文 1").click();
        h.run();
        assert!(
            h.ctx
                .plugin::<egui::text_selection::LabelSelectionState>()
                .lock()
                .has_selection(),
            "前提: クリックでラベルの選択ができる"
        );
        press(&mut h, egui::Key::ArrowDown);
        assert_eq!(selected_text(&h).as_deref(), Some("本文 2"));
        h.input_mut().events.push(egui::Event::Copy);
        h.step();
        assert_eq!(copied_text(&h).as_deref(), Some("a.docx 段落 2"));
    }

    #[test]
    fn keyboard_action_keys_do_nothing_without_a_selection() {
        let mut h = app_harness(default_window(), txt_state());
        h.run();
        crate::test_support::opened_paths();
        press(&mut h, egui::Key::Enter);
        h.key_press_modifiers(ctrl(), egui::Key::E);
        h.run();
        h.input_mut().events.push(egui::Event::Copy);
        h.step();
        assert!(crate::test_support::opened_paths().is_empty());
        assert_eq!(copied_text(&h), None);
    }
}
