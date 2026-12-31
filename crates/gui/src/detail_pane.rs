//! 詳細ペイン（右）: 選択した行のファイル・場所・該当箇所とボタン（spec §3.4、計画 D11・D15）。
//!
//! 出すかどうかは `draw_app` が `DETAIL_PANE_MIN_WINDOW_WIDTH` で決める。ここは中身だけを描く。

use std::path::Path;
use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{Label, RichText, Ui};
use office_grep::app_logic::{kind_tag, location_copy_text, location_label};
use office_grep::result::MatchResult;

use crate::app::AppState;
use crate::results_view::{format_badge_ui, open_file, split_file_name};
use crate::widgets::build_highlight_job;

/// ペインを出すウィンドウ内寸の最小幅（pt）。
pub(crate) const DETAIL_PANE_MIN_WINDOW_WIDTH: f32 = 1000.0;
/// ペインの既定幅（pt）。
pub(crate) const DETAIL_PANE_WIDTH: f32 = 300.0;
/// ペインをドラッグで広げ縮めるときの範囲（pt）。
pub(crate) const DETAIL_PANE_MIN_WIDTH: f32 = 200.0;
pub(crate) const DETAIL_PANE_MAX_WIDTH: f32 = 600.0;

/// 未選択のときの案内。
pub(crate) const DETAIL_EMPTY_HINT: &str = "行をクリックすると詳細を表示";
/// ペインのファイル名のアクセシブルな名前の接頭辞（`ファイル名: b.docx`）。見出し行の同名の文字と区別する。
pub(crate) const DETAIL_FILE_NAME_PREFIX: &str = "ファイル名: ";
pub(crate) const DETAIL_OPEN_FILE: &str = "ファイルを開く";
pub(crate) const DETAIL_OPEN_FOLDER: &str = "フォルダを開く";
pub(crate) const DETAIL_COPY_LOCATION: &str = "場所をコピー";
/// 全文の見出し。
pub(crate) const DETAIL_FULL_TEXT_HEADING: &str = "全文";
/// 全文として表示する先頭の文字数（CSV の「完全な値」は切らない）。
const FULL_TEXT_MAX_CHARS: usize = 20_000;
/// 全文を切ったときの注記。
const DETAIL_FULL_TEXT_CUT_NOTE: &str = "長いため、先頭の 20,000 文字だけを表示しています";

/// 詳細ペインの全文。印付けは全文の長さに比例するので、選択行ごとに 1 回だけ作る。
pub(crate) struct FullTextCache {
    /// 選択行（`results` のインデックス）
    index: usize,
    /// 表示する長さに切り、印を付けた全文
    pub(crate) text: Arc<str>,
    /// 切ったか
    cut: bool,
}

/// 表示する長さに切った全文と、切ったかどうか。
fn cut_full_text(full_value: &str) -> (&str, bool) {
    match full_value.char_indices().nth(FULL_TEXT_MAX_CHARS) {
        Some((end, _)) => (&full_value[..end], true),
        None => (full_value, false),
    }
}

/// 折り返す文字列の Label。長い連続文字列（パスなど）も折り返す（`break_anywhere`。外しても egui は折るが、挙動を明示しておく）。
fn wrapped(ui: &mut Ui, mut job: LayoutJob) -> egui::Response {
    job.wrap.break_anywhere = true;
    ui.add(Label::new(job).wrap().selectable(true))
}

fn plain_job(ui: &Ui, text: &str, color: egui::Color32) -> LayoutJob {
    LayoutJob::simple(
        text.to_owned(),
        egui::TextStyle::Body.resolve(ui.style()),
        color,
        f32::INFINITY,
    )
}

pub(crate) fn show(ui: &mut Ui, state: &mut AppState) {
    // 選択が絞り込みや折りたたみで見えなくなっても、`selected` は保持される。そのまま表示する。
    // 参照の複製だけ（`state` をボタンに可変で渡しながら、結果を複製せずに読む）
    let results = state.search.results.clone();
    let selected = state.selected.and_then(|i| Some((i, results.get(i)?)));
    let Some((index, r)) = selected else {
        ui.add_space(8.0);
        ui.label(RichText::new(DETAIL_EMPTY_HINT).weak());
        return;
    };

    let (_, fname) = split_file_name(&r.file_name);
    let folder = Path::new(&r.file_path)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    if state
        .view_cache
        .full_text
        .as_ref()
        .is_none_or(|c| c.index != index)
    {
        state.view_cache.full_text = Some(FullTextCache {
            index,
            text: full_text_source(&state.search, r).into(),
            cut: cut_full_text(&r.full_value).1,
        });
    }
    let (full_text, cut) = match &state.view_cache.full_text {
        Some(c) => (c.text.clone(), c.cut),
        None => return,
    };

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        format_badge_ui(ui, office_grep::app_logic::format_badge(&r.file_path));
        let color = ui.visuals().strong_text_color();
        let resp = wrapped(ui, plain_job(ui, &fname, color));
        let enabled = ui.is_enabled();
        // ロールは Label のまま、名前に文脈を入れる（見出し行の同名の文字と区別する）。
        let name = format!("{DETAIL_FILE_NAME_PREFIX}{fname}");
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, enabled, &name));
    });

    // ボタンはペインの下端に固定する。入れ子の下端パネルは上から下へ描くので、見た目も
    // Tab の順も 開く → フォルダ → コピー になる（`bottom_up` だと見た目が逆になる）。
    // 残りの領域をスクロールさせる。ScrollArea は見出しの下に置く（パネル直下には置かない）。
    // `min_scrolled_height(0.0)` で既定の床（64）による押し出しを避ける。
    egui::Panel::bottom("detail_pane_buttons")
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.add_space(4.0);
            buttons(ui, state, r);
        });
    egui::ScrollArea::vertical()
        .id_salt("detail_pane_scroll")
        .min_scrolled_height(0.0)
        .max_height(ui.available_height())
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if !folder.is_empty() {
                let color = ui.visuals().weak_text_color();
                wrapped(ui, plain_job(ui, &folder, color));
            }
            location_row(ui, r);
            ui.add_space(4.0);
            hit_text(ui, r, &full_text, cut);
        });
}

/// 場所。本文以外の種別は、ラベルの後ろに weak なタグで示す。
fn location_row(ui: &mut Ui, r: &MatchResult) {
    let label = location_label(r);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("場所").weak());
        if !label.is_empty() {
            wrapped(ui, plain_job(ui, &label, ui.visuals().text_color()));
        }
        if let Some(tag) = kind_tag(r) {
            ui.label(RichText::new(tag).small().weak());
        }
    });
}

/// 全文の描画に使う文字列。表示する長さに切り、検索時のパターンで一致に印（`\x01…\x02`）を付けたもの。
/// パターンが無いときは全文そのまま（DP-UI-7）。
fn full_text_source(
    search: &office_grep::search_controller::SearchController,
    r: &MatchResult,
) -> String {
    let (text, _) = cut_full_text(&r.full_value);
    search
        .full_text_markup(r, text)
        .unwrap_or_else(|| text.to_owned())
}

/// 該当箇所（D15）: 上段にハイライト付きの抜粋、下段に全文（`full_text_source` の印でハイライト）。
fn hit_text(ui: &mut Ui, r: &MatchResult, full_text: &str, cut: bool) {
    let mut job = build_highlight_job(&r.highlighted, ui.visuals());
    job.wrap.break_anywhere = true;
    egui::Frame::NONE
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(4.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(Label::new(job).wrap().selectable(true));
        });
    ui.add_space(6.0);
    ui.label(RichText::new(DETAIL_FULL_TEXT_HEADING).small().weak());
    if cut {
        ui.label(RichText::new(DETAIL_FULL_TEXT_CUT_NOTE).small().weak());
    }
    wrapped(ui, build_highlight_job(full_text, ui.visuals()));
}

fn buttons(ui: &mut Ui, state: &mut AppState, r: &MatchResult) {
    let full = egui::vec2(ui.available_width(), 0.0);
    let button = |ui: &mut Ui, label: &str| ui.add(egui::Button::new(label).min_size(full));
    if button(ui, DETAIL_OPEN_FILE).clicked() {
        // Office は読み取り専用で開く（編集可能で開くのは、結果表示の右ダブルクリック）。
        open_file(state, &r.file_path, true, &mut false);
    }
    if button(ui, DETAIL_OPEN_FOLDER).clicked()
        && let Some(dir) = Path::new(&r.file_path).parent()
    {
        state.launch_path(dir);
    }
    if button(ui, DETAIL_COPY_LOCATION).clicked() {
        let copy = location_copy_text(r);
        ui.ctx().copy_text(copy.clone());
        state.show_copied_toast(ui.ctx(), copy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        app_harness, copied_text, default_window, office_opens, opened_paths, record_office_open,
        record_open, state_with_hits, state_with_one_excel_hit,
    };
    use egui_kittest::kittest::Queryable;

    fn detail_name(fname: &str) -> String {
        format!("{DETAIL_FILE_NAME_PREFIX}{fname}")
    }

    #[test]
    fn detail_pane_appears_from_1000_wide() {
        for (w, shown) in [(999.0, false), (1000.0, true)] {
            let mut h = app_harness(egui::vec2(w, 720.0), state_with_hits(&[("a.docx", 2)]));
            h.run();
            assert_eq!(
                h.query_by_label(DETAIL_EMPTY_HINT).is_some(),
                shown,
                "幅 {w}"
            );
        }
    }

    #[test]
    fn narrow_window_has_no_detail_buttons_even_with_a_selection() {
        let mut state = state_with_hits(&[("a.docx", 1)]);
        state.selected = Some(0);
        let mut h = app_harness(egui::vec2(999.0, 720.0), state);
        h.run();
        assert!(h.query_by_label(DETAIL_OPEN_FILE).is_none());
        assert!(h.query_by_label(DETAIL_EMPTY_HINT).is_none());
    }

    #[test]
    fn clicking_a_row_switches_the_detail_pane() {
        // a.docx: 段落 1 / 本文 1、b.docx: 段落 1 / 本文 2
        let mut h = app_harness(
            default_window(),
            state_with_hits(&[("a.docx", 1), ("b.docx", 1)]),
        );
        h.run();
        h.get_by_label("本文 1").click();
        h.step();
        h.run();
        assert!(h.query_by_label(DETAIL_OPEN_FILE).is_some());
        assert_eq!(h.state().selected, Some(0));
        assert!(h.query_by_label(&detail_name("a.docx")).is_some());
        h.get_by_label("本文 2").click();
        h.step();
        h.run();
        assert_eq!(h.state().selected, Some(1));
        assert!(h.query_by_label(&detail_name("b.docx")).is_some());
        assert!(h.query_by_label(&detail_name("a.docx")).is_none());
    }

    #[test]
    fn detail_pane_shows_the_selected_rows_location() {
        // a.docx: 段落 1（本文 1）、b.docx: 段落 1（本文 2）/ 段落 2（本文 3）
        let mut h = app_harness(
            default_window(),
            state_with_hits(&[("a.docx", 1), ("b.docx", 2)]),
        );
        h.run();
        assert_eq!(
            h.query_all_by_label("段落 2").count(),
            1,
            "選択前は一覧だけ"
        );
        h.get_by_label("本文 3").click();
        h.step();
        h.run();
        assert_eq!(h.state().selected, Some(2));
        assert_eq!(h.query_all_by_label("段落 2").count(), 2, "一覧とペイン");
        assert_eq!(
            h.query_all_by_label("段落 1").count(),
            2,
            "ペインは段落 2 に切り替わっている"
        );
    }

    /// 改行を含む抜粋: 一覧の行は空白で 1 行に、詳細ペインは改行を残す。
    #[test]
    fn multiline_excerpt_is_one_line_in_the_list_but_multiline_in_the_detail_pane() {
        let mut state = state_with_hits(&[("a.docx", 1)]);
        state.search.results[0].highlighted = "\x01住所\x02（例）\n　東京都".to_owned();
        // 全文は抜粋と別の文字列（改行なし）にし、改行入りのラベルが抜粋だけになるようにする。
        state.search.results[0].full_value = "住所（例）全文".to_owned();
        state.selected = Some(0);
        let mut h = app_harness(default_window(), state);
        h.run();
        assert_eq!(
            h.query_all_by_label("住所（例） 　東京都").count(),
            1,
            "一覧の行は空白 1 つで 1 行"
        );
        let excerpts: Vec<_> = h.query_all_by_label("住所（例）\n　東京都").collect();
        assert_eq!(excerpts.len(), 1, "詳細ペインの抜粋は改行を残す");
        // ラベルの文字列は行数を切り詰めても変わらないので、描画された高さで 2 行出ていることも確かめる。
        let height = excerpts[0].rect().height();
        assert!(
            height >= 2.0 * crate::theme::TABLE_FONT_SIZE,
            "詳細ペインの抜粋が 2 行で描かれていない（高さ {height}）"
        );
    }

    #[test]
    fn detail_pane_copy_button_copies_location_text() {
        let mut state = state_with_one_excel_hit();
        state.selected = Some(0);
        let mut h = app_harness(default_window(), state);
        h.run();
        h.get_by_label(DETAIL_COPY_LOCATION).click();
        h.step();
        assert_eq!(copied_text(&h).as_deref(), Some("Sheet1!A1"));
    }

    #[test]
    fn detail_pane_open_folder_passes_the_parent_folder() {
        let mut state = state_with_hits(&[("a.docx", 1)]);
        state.selected = Some(0);
        state.open_path = record_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        let _ = opened_paths();
        h.get_by_label(DETAIL_OPEN_FOLDER).click();
        h.step();
        assert_eq!(opened_paths(), vec![std::path::PathBuf::from("C:/tmp")]);
    }

    #[test]
    fn detail_pane_open_file_uses_office_opener_read_only_for_excel() {
        let mut state = state_with_one_excel_hit();
        state.selected = Some(0);
        state.open_path = record_open;
        state.open_office = record_office_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        let _ = (opened_paths(), office_opens());
        h.get_by_label(DETAIL_OPEN_FILE).click();
        h.step();
        assert_eq!(
            office_opens(),
            vec![(std::path::PathBuf::from("C:/tmp/sub/book.xlsx"), true)]
        );
        assert!(opened_paths().is_empty());
    }

    #[test]
    fn detail_pane_open_file_uses_open_path_for_non_office() {
        let mut state = state_with_hits(&[("a.docx", 1)]);
        state.selected = Some(0);
        state.open_path = record_open;
        state.open_office = record_office_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        let _ = (opened_paths(), office_opens());
        h.get_by_label(DETAIL_OPEN_FILE).click();
        h.step();
        assert_eq!(
            opened_paths(),
            vec![std::path::PathBuf::from("C:/tmp/a.docx")]
        );
        assert!(office_opens().is_empty());
    }

    #[test]
    fn detail_pane_keeps_showing_a_filtered_out_selection() {
        let mut state = state_with_hits(&[("a.docx", 1), ("b.docx", 1)]);
        state.selected = Some(0);
        state.result_filename_filter = "b.docx".into();
        let mut h = app_harness(default_window(), state);
        h.run();
        assert!(h.query_by_label(DETAIL_OPEN_FILE).is_some());
        assert!(h.query_by_label(&detail_name("a.docx")).is_some());
    }

    #[test]
    fn full_text_is_marked_with_the_search_pattern_only_after_a_search() {
        let mut state = state_with_hits(&[("a.docx", 1)]);
        state.search.results[0].full_value = "前語後 語".into();
        // 検索のパターンが無ければ印は付かない
        assert_eq!(
            full_text_source(&state.search, &state.search.results[0]),
            "前語後 語"
        );
        state
            .search
            .set_highlight_for_test(&office_grep::criteria::SearchCriteria {
                search_pattern: "語".into(),
                ..Default::default()
            });
        assert_eq!(
            full_text_source(&state.search, &state.search.results[0]),
            "前\x01語\x02後 \x01語\x02"
        );
    }

    #[test]
    fn full_text_is_cut_with_a_note_only_above_the_limit() {
        for (len, cut) in [(20_000, false), (20_001, true)] {
            let mut state = state_with_hits(&[("a.docx", 1)]);
            // 上限をまたぐ位置にも一致を置き、印付けも切った後の文字列だけにかかることを見る
            state.search.results[0].full_value = format!("{}語", "あ".repeat(len - 1));
            state
                .search
                .set_highlight_for_test(&office_grep::criteria::SearchCriteria {
                    search_pattern: "語".into(),
                    ..Default::default()
                });
            state.selected = Some(0);
            let mut h = app_harness(default_window(), state);
            h.run();
            assert_eq!(
                h.query_by_label(DETAIL_FULL_TEXT_CUT_NOTE).is_some(),
                cut,
                "{len} 文字"
            );
            let text = &h.state().view_cache.full_text.as_ref().unwrap().text;
            assert_eq!(text.chars().filter(|&c| c > '\x02').count(), 20_000);
            assert_eq!(text.contains('\x01'), !cut, "{len} 文字");
        }
    }

    #[test]
    fn full_text_is_marked_once_per_selected_row_and_cleared_by_a_new_search() {
        let mut state = state_with_hits(&[("a.docx", 2)]);
        state.selected = Some(0);
        let mut h = app_harness(default_window(), state);
        h.run();
        let cached = |h: &egui_kittest::Harness<'static, AppState>| {
            let c = h.state().view_cache.full_text.as_ref().unwrap();
            (c.index, c.text.clone())
        };
        let first = cached(&h);
        h.step();
        h.step();
        assert!(
            Arc::ptr_eq(&first.1, &cached(&h).1),
            "描画のたびに作り直さない"
        );

        h.state_mut().selected = Some(1);
        h.run();
        let second = cached(&h);
        assert_eq!((second.0, &*second.1), (1, "本文 2"));

        let dir = tempfile::tempdir().unwrap();
        h.state_mut().form.folder_path = dir.path().to_string_lossy().into_owned();
        h.state_mut().form.search_pattern = "語".into();
        assert!(h.state_mut().start_search());
        assert!(h.state().view_cache.full_text.is_none());
        assert!(h.state().view_cache.summary.is_none());
    }

    #[test]
    fn detail_pane_shows_both_the_excerpt_and_the_full_text() {
        let mut state = state_with_hits(&[("a.docx", 1)]);
        state.search.results[0].highlighted = "前\x01語\x02後".into();
        state.search.results[0].full_value = "全文の長い本文 前語後 続き".into();
        state.selected = Some(0);
        let mut h = app_harness(default_window(), state);
        h.run();
        // 抜粋は一覧とペインの 2 か所、全文はペインだけ
        assert_eq!(h.query_all_by_label("前語後").count(), 2);
        assert_eq!(
            h.query_all_by_label("全文の長い本文 前語後 続き").count(),
            1
        );
        assert!(h.query_by_label(DETAIL_FULL_TEXT_HEADING).is_some());
    }

    /// 幅 1000・高さ 420 で、長いフォルダパスと長い全文を与えても、3 つのボタンが
    /// ステータスバーの上端より上に収まる（ボタンはペインの下端に固定）。
    #[test]
    fn detail_pane_buttons_stay_above_the_status_bar_in_a_short_window() {
        let mut state = state_with_hits(&[("a.docx", 1)]);
        let long = "d".repeat(300);
        state.search.results[0].file_path = format!("C:/tmp/{long}/a.docx");
        state.search.results[0].full_value = "全文".repeat(300);
        state.selected = Some(0);
        let status = state.search.status_message.clone();
        let mut h = app_harness(egui::vec2(1000.0, 420.0), state);
        h.run();
        let status_top = h.get_by_label(&status).rect().top();
        for label in [DETAIL_OPEN_FILE, DETAIL_OPEN_FOLDER, DETAIL_COPY_LOCATION] {
            let r = h.get_by_label(label).rect();
            assert!(
                r.bottom() <= status_top,
                "{label}: 下端 {} > ステータスバー上端 {status_top}",
                r.bottom()
            );
        }
    }

    /// 見た目の並びは 開く → フォルダ → コピー（spec・brief の順）。
    #[test]
    fn detail_pane_buttons_are_ordered_open_folder_copy_from_the_top() {
        let mut state = state_with_hits(&[("a.docx", 1)]);
        state.selected = Some(0);
        let mut h = app_harness(default_window(), state);
        h.run();
        let top =
            |h: &egui_kittest::Harness<'static, AppState>, l: &str| h.get_by_label(l).rect().top();
        let (o, f, c) = (
            top(&h, DETAIL_OPEN_FILE),
            top(&h, DETAIL_OPEN_FOLDER),
            top(&h, DETAIL_COPY_LOCATION),
        );
        assert!(o < f && f < c, "上端 開く {o} / フォルダ {f} / コピー {c}");
    }

    /// Tab は登録順に進むので、見た目の順（上から下）と一致していること（WCAG 2.4.3）。
    #[test]
    fn tab_moves_from_open_file_to_open_folder_then_copy() {
        let mut state = state_with_hits(&[("a.docx", 1)]);
        state.selected = Some(0);
        let mut h = app_harness(default_window(), state);
        h.run();
        h.get_by_label(DETAIL_OPEN_FILE).focus();
        h.run();
        assert!(h.get_by_label(DETAIL_OPEN_FILE).is_focused());
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(h.get_by_label(DETAIL_OPEN_FOLDER).is_focused());
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(h.get_by_label(DETAIL_COPY_LOCATION).is_focused());
    }

    #[test]
    fn detail_pane_content_fits_inside_the_window_horizontally() {
        let mut state = state_with_hits(&[("a.docx", 1)]);
        let long = "x".repeat(300);
        state.search.results[0].file_path = format!("C:/tmp/{long}/{long}.docx");
        state.search.results[0].file_name = format!("{long}.docx");
        state.search.results[0].full_value = long.clone();
        state.selected = Some(0);
        let win = default_window();
        let mut h = app_harness(win, state);
        h.run();
        // ペインの左端: 開くボタンの左端より左には出さない。
        let open = h.get_by_label(DETAIL_OPEN_FILE).rect();
        assert!(
            open.left() > win.x - DETAIL_PANE_WIDTH - 60.0,
            "ボタンの位置 {open:?}"
        );
        // ボタン・ファイル名・フォルダ・全文の各ノードの右端がウィンドウに収まる（ノードがあるだけでは見えているとは言えない）。
        let folder = format!("C:/tmp/{long}");
        let names = [
            DETAIL_OPEN_FILE.to_owned(),
            DETAIL_OPEN_FOLDER.to_owned(),
            DETAIL_COPY_LOCATION.to_owned(),
            detail_name(&format!("{long}.docx")),
            folder,
        ];
        for label in &names {
            let r = h.get_by_label(label).rect();
            assert!(r.right() <= win.x + 0.5, "{label}: {r:?}");
        }
        let full = h.get_by_label(long.as_str()).rect();
        assert!(full.right() <= win.x + 0.5, "全文: {full:?}");
        // 折り返されて、ペインの幅を超える 1 行になっていない。
        assert!(
            full.width() <= DETAIL_PANE_WIDTH + 40.0,
            "全文の幅 {full:?}"
        );
    }
}
