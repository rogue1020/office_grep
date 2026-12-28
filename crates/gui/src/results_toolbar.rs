//! 結果ツールバー（1 行）。進捗・絞り込み・統計を 1 行にまとめる（spec §2）。
//!
//! 高さは `TOOLBAR_HEIGHT` に固定し、検索中と完了後で同じにする。幅が足りないときに省く
//! 順番と判定は純粋関数 `toolbar_plan` に切り出してある（段階ごとにテストできる）。

use egui::{Align, Color32, Layout, RichText, TextStyle, Ui};

use crate::app::{
    AppState, PROGRESS_BAR_WIDTH, SKIPPED_LIST_MAX_HEIGHT, SkippedTab, ViewMode,
    show_not_target_list, show_skipped_list, term_hits_note,
};
use office_grep::app_logic::shorten_path;

/// 絞り込みのクリアボタンの表示（アクセシブルな名前も同じ）。
pub(crate) const CLEAR_FILTER_MARK: &str = "×";

/// ツールバーの高さ。検索中と完了後で同じにし、下の行がずれないようにする。
pub(crate) const TOOLBAR_HEIGHT: f32 = 28.0;

/// 絞り込み欄の既定幅と、幅が足りないときの狭い幅。
const FILTER_WIDTH_FULL: f32 = 160.0;
const FILTER_WIDTH_NARROW: f32 = 110.0;
/// 検索中、処理中のファイル名を出すのに必要な残り幅（これ未満なら出さない）。
const PROCESSING_FILE_MIN_WIDTH: f32 = 120.0;
/// 幅の見積もりの誤差（丸め・枠線）を吸収する余裕。足りないよりはみ出すほうが悪いので多めに取る。
const FIT_SLACK: f32 = 8.0;
/// 対象外・スキップのポップオーバーの中身の幅。見出しの開閉やスクロールで変わらないように固定する。
const SKIPPED_LIST_WIDTH: f32 = 620.0;
/// ポップオーバーとウィンドウの端の間に残す幅（枠と余白のぶんを含む）。
const SKIPPED_LIST_WINDOW_MARGIN: f32 = 40.0;

/// 絞り込み欄のアクセシブルな名前。
pub(crate) const FILTER_FIELD_LABEL: &str = "結果を絞り込み";
/// 絞り込み欄のヒント。
const FILTER_HINT: &str = "絞り込み";
/// 表示形式のトグルの 2 つのラベル。
pub(crate) const VIEW_GROUPED_LABEL: &str = "ファイル別";
pub(crate) const VIEW_LIST_LABEL: &str = "一覧";
/// 表示形式のトグルで、選ばれている側の枠の太さ（色だけで示さないため。選ばれていない側は輪郭の 1px）。
pub(crate) const VIEW_SELECTED_STROKE_WIDTH: f32 = 2.0;

/// 再検索ボタンのアクセシブルな名前（幅が足りずアイコンだけになっても同じ名前を保つ）。
pub(crate) fn rerun_label(n: usize) -> String {
    format!("この {n} ファイルで再検索")
}

/// ツールバー各要素の幅（layout_no_wrap で測った値）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct ToolbarWidths {
    /// 省かない要素（ドリルダウン表示・件数・ファイル数と秒）と要素間の余白の合計。
    pub fixed: f32,
    pub badges: f32,
    pub terms: f32,
    pub filter_full: f32,
    pub filter_narrow: f32,
    pub toggle: f32,
    pub rerun_full: f32,
    pub rerun_icon: f32,
    /// エラー・対象外のボタン。`skip_short` は省くときの幅（片方しか無ければ `skip_full` と同じ）。
    pub skip_full: f32,
    pub skip_short: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ToolbarPlan {
    pub badges: bool,
    pub terms: bool,
    pub filter_narrow: bool,
    pub rerun_icon: bool,
    pub skip_compact: bool,
}

/// spec §5-4 の順で省く: 形式バッジ → 語ごとの表示 → 絞り込み欄を狭く → 再検索をアイコンに →
/// エラー・対象外のボタンを短く。
pub(crate) fn toolbar_plan(w: &ToolbarWidths, available: f32) -> ToolbarPlan {
    let mut p = ToolbarPlan {
        badges: true,
        terms: true,
        filter_narrow: false,
        rerun_icon: false,
        skip_compact: false,
    };
    let total = |p: &ToolbarPlan| {
        w.fixed
            + if p.badges { w.badges } else { 0.0 }
            + if p.terms { w.terms } else { 0.0 }
            + if p.filter_narrow {
                w.filter_narrow
            } else {
                w.filter_full
            }
            + w.toggle
            + if p.rerun_icon {
                w.rerun_icon
            } else {
                w.rerun_full
            }
            + if p.skip_compact {
                w.skip_short
            } else {
                w.skip_full
            }
    };
    let steps: [fn(&mut ToolbarPlan); 5] = [
        |p| p.badges = false,
        |p| p.terms = false,
        |p| p.filter_narrow = true,
        |p| p.rerun_icon = true,
        |p| p.skip_compact = true,
    ];
    for step in steps {
        if total(&p) <= available {
            break;
        }
        step(&mut p);
    }
    p
}

fn text_width(ui: &Ui, text: &str, style: &TextStyle) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), style.resolve(ui.style()), Color32::WHITE)
        .size()
        .x
}

/// ボタンの幅（文字幅 + 左右の余白）。
fn button_width(ui: &Ui, text: &str) -> f32 {
    text_width(ui, text, &TextStyle::Button) + 2.0 * ui.spacing().button_padding.x
}

/// エラー・対象外のボタンの文言と、幅が足りないときの短い文言。件数が 0 の側は出さない。
fn skip_button_texts(errors: usize, not_target: usize) -> (String, String) {
    let full = match (errors, not_target) {
        (0, 0) => String::new(),
        (e, 0) => format!("⚠ エラー {e} 件"),
        (0, n) => format!("対象外 {n} 件"),
        (e, n) => format!("⚠ エラー {e} 件 · 対象外 {n} 件"),
    };
    let short = if errors > 0 && not_target > 0 {
        format!("⚠ {errors} · 📁 {not_target}")
    } else {
        full.clone()
    };
    (full, short)
}

/// 結果ツールバーを描く。`draw_app` が `Panel::top` の中で呼ぶ。
pub(crate) fn show(ui: &mut Ui, state: &mut AppState) {
    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        if state.search.is_running() {
            running_row(ui, state);
        } else {
            done_row(ui, state);
        }
    });
}

/// 検索中: 進捗バー、件数、処理中のファイル名、右寄せでキャンセル。
fn running_row(ui: &mut Ui, state: &mut AppState) {
    let sp = ui.spacing().item_spacing.x;
    if state.search.progress_total > 0 {
        let ratio = state.search.progress_done as f32 / state.search.progress_total as f32;
        // CUD: 検索ボタンと同系色に統一
        let bar_color = crate::theme::progress_bar_fill_color(ui.visuals().dark_mode);
        ui.add(
            egui::ProgressBar::new(ratio)
                .desired_width(PROGRESS_BAR_WIDTH)
                .fill(bar_color),
        );
        // 件数はバーに重ねず独立したラベルとして横に出す（ダークモードで読めなくなって
        // いた不具合の修正。壊れ方の詳細は再掲しない: `ARCHITECTURE.md` DP-UI-4）。
        ui.label(format!(
            "{} / {} ファイル  ({} 件ヒット)",
            state.search.progress_done,
            state.search.progress_total,
            state.search.results.len()
        ));
    } else {
        ui.add(
            egui::ProgressBar::new(0.0)
                .desired_width(PROGRESS_BAR_WIDTH)
                .animate(true),
        );
    }

    let cancel_text = "  キャンセル (Esc)  ";
    let remaining = ui.available_width() - button_width(ui, cancel_text) - 2.0 * sp;
    if !state.search.current_file.is_empty() && remaining >= PROCESSING_FILE_MIN_WIDTH {
        let dim = crate::theme::processing_file_color(ui.visuals().dark_mode);
        let text = RichText::new(format!(
            "処理中: {}",
            shorten_path(&state.search.current_file, 50)
        ))
        // theme.rs U-1: Small は 11→12.5pt に統一済み。`.size(11.0)` の直書きは、Small の値を
        // 動かしたときに黙って乖離するため、スタイル参照にする。
        .text_style(TextStyle::Small)
        .color(dim);
        ui.scope(|ui| {
            ui.set_max_width(remaining);
            ui.add(egui::Label::new(text).truncate());
        });
    }

    // id を固定する（進捗の件数ラベルや「処理中」が出入りすると親の自動 id がずれ、キーボードで
    // フォーカスしたボタンが別物と見なされて外れる）。`with_layout` は `UiBuilder::layout` だけの
    // `scope_builder` なので、id を足しても配置は変わらない。
    ui.scope_builder(
        egui::UiBuilder::new()
            .scope_id(egui::Id::unique("running_row_right"))
            .layout(Layout::right_to_left(Align::Center)),
        |ui| {
            if ui.button(cancel_text).clicked() {
                state.cancel_search();
            }
        },
    );
}

/// 完了後: ドリルダウン表示、件数、ファイル数と秒、語ごとの表示、形式バッジ、スキップ。
/// 右寄せで絞り込み欄・表示形式のトグル・再検索。
fn done_row(ui: &mut Ui, state: &mut AppState) {
    let sp = ui.spacing().item_spacing.x;
    let hyperlink = ui.visuals().hyperlink_color;
    let summary = state.summary();
    let has_results = !state.search.results.is_empty();
    let filtering = !state.result_filename_filter.is_empty();
    let drill_n = state.drilldown_files.len();
    let err_n = state.search.skipped_files.len();
    let nt_n = state.search.not_target_files.len();
    let skip_n = err_n + nt_n;

    let drill_text = format!("🔍 {drill_n} ファイルに限定中");
    let release_text = "解除";
    let count_text = if filtering {
        format!(
            "{} / {} 件",
            state.cached_filtered_indices.len(),
            summary.total_hits
        )
    } else {
        format!("{} 件", summary.total_hits)
    };
    let stats_text = match state.search_elapsed_secs {
        Some(secs) => format!("{} ファイル · {secs:.1} 秒", summary.matched_files),
        None => format!("{} ファイル", summary.matched_files),
    };
    let (skip_text, skip_short_text) = skip_button_texts(err_n, nt_n);
    // 形式別の内訳（0 件の形式は出さない）。ラベルは行のバッジ（`format_badge`）と同じ。
    let badges: Vec<(&str, &str, usize)> = [
        ("XLS", "Excel", summary.excel_hits),
        ("DOC", "Word", summary.word_hits),
        ("PPT", "PPT", summary.pptx_hits),
        ("PDF", "PDF", summary.pdf_hits),
        ("TXT", "テキスト", summary.text_hits),
    ]
    .into_iter()
    .filter(|(_, _, n)| *n > 0)
    .collect();
    let note = if has_results {
        term_hits_note(&summary.term_hits, state.search.was_cancelled())
    } else {
        None
    };

    // ─── 幅の見積もり（省く順の判定。描画と同じフォントで測る）───
    let small = TextStyle::Small;
    let badge_margin = 8.0;
    let rerun_name = rerun_label(state.cached_drilldown_files.len());
    let clear_w = if filtering {
        button_width(ui, CLEAR_FILTER_MARK) + sp
    } else {
        0.0
    };
    let drill_w = if drill_n > 0 {
        text_width(ui, &drill_text, &small) + sp + button_width(ui, release_text) + sp
    } else {
        0.0
    };
    let (skip_full, skip_short) = if skip_n > 0 {
        (
            button_width(ui, &skip_text) + sp,
            button_width(ui, &skip_short_text) + sp,
        )
    } else {
        (0.0, 0.0)
    };
    let widths = ToolbarWidths {
        fixed: drill_w
            + text_width(ui, &count_text, &TextStyle::Body)
            + sp
            + text_width(ui, &stats_text, &small)
            + sp
            + FIT_SLACK,
        badges: badges
            .iter()
            .map(|(label, _, n)| {
                text_width(ui, &format!("{label} {n}"), &small) + badge_margin + sp
            })
            .sum(),
        terms: note
            .as_ref()
            .map_or(0.0, |n| text_width(ui, &n.text, &small) + sp),
        filter_full: FILTER_WIDTH_FULL + sp + clear_w,
        filter_narrow: FILTER_WIDTH_NARROW + sp + clear_w,
        // 2 つは隙間なく並ぶ（`done_row` の右寄せ部分）。
        toggle: button_width(ui, VIEW_GROUPED_LABEL) + button_width(ui, VIEW_LIST_LABEL) + sp,
        rerun_full: button_width(ui, &rerun_name),
        rerun_icon: button_width(ui, "⟳"),
        skip_full,
        skip_short,
    };
    let plan = if has_results {
        toolbar_plan(&widths, ui.available_width())
    } else {
        // 右寄せの部品（絞り込み・トグル・再検索）は結果があるときだけ。省くものもない。
        ToolbarPlan {
            badges: true,
            terms: true,
            filter_narrow: false,
            rerun_icon: false,
            skip_compact: false,
        }
    };

    // ─── 左: 情報 ───
    if drill_n > 0 {
        ui.label(RichText::new(drill_text).small().color(hyperlink).strong());
        if ui
            .small_button(release_text)
            .on_hover_text("ドリルダウンを解除し、全ファイルを検索対象に戻す")
            .clicked()
        {
            state.drilldown_files.clear();
        }
    }

    // 省いた情報は件数ラベルのホバーに回す。
    let mut omitted: Vec<String> = Vec::new();
    if !plan.badges {
        omitted.extend(badges.iter().map(|(_, name, n)| format!("{name}: {n} 件")));
    }
    if !plan.terms
        && let Some(n) = &note
    {
        omitted.push(n.text.clone());
        omitted.push(n.tooltip.clone());
    }
    let count = ui.label(RichText::new(count_text).strong());
    if !omitted.is_empty() {
        count.on_hover_text(omitted.join("\n"));
    }
    ui.label(RichText::new(stats_text).small().weak());

    if plan.terms
        && let Some(note) = note
    {
        let color = if note.has_missing {
            ui.visuals().warn_fg_color
        } else {
            ui.visuals().strong_text_color()
        };
        ui.label(RichText::new(note.text).small().color(color))
            .on_hover_text(note.tooltip);
    }
    if plan.badges {
        let dark = ui.visuals().dark_mode;
        for (label, name, n) in &badges {
            let (fg, fill) = crate::theme::format_badge_colors(label, dark);
            egui::Frame::NONE
                .fill(fill)
                .corner_radius(3.0)
                .inner_margin(egui::Margin::symmetric((badge_margin / 2.0) as i8, 1))
                .show(ui, |ui| {
                    ui.label(RichText::new(format!("{label} {n}")).small().color(fg));
                })
                .response
                .on_hover_text(format!("{name}: {n} 件"));
        }
    }
    if skip_n > 0 {
        // id を固定する（幅で形式バッジ・語別表示が出入りすると親の自動 id がずれ、ポップオーバーの
        // 開閉キー `response.id.with("popup")` が別物になって閉じる）。`push_id` は子の自動 id に
        // 親のカウンタが混ざるので効かない。`UiBuilder::scope_id` の明示 id なら子の自動 id はそれだけで決まる。
        let btn = ui
            .scope_builder(
                egui::UiBuilder::new().scope_id(egui::Id::unique("skipped_button")),
                |ui| {
                    if !plan.skip_compact || skip_short_text == skip_text {
                        return ui.button(&skip_text);
                    }
                    // 短くしても、読み上げる名前とホバーは長い文言のままにする
                    let enabled = ui.is_enabled();
                    let resp = ui.button(&skip_short_text);
                    resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, enabled, &skip_text)
                    });
                    resp.on_hover_text(&skip_text)
                },
            )
            .inner;
        skipped_popover(&btn, state);
    }

    // ─── 右寄せ: 再検索・表示形式・絞り込み（右端から順に置く）───
    if !has_results {
        return;
    }
    // id を固定する（手前のドリルダウン表示・形式バッジ・語別表示・スキップボタンが幅で出入りすると
    // 親の自動 id がずれ、再検索・表示形式のトグルがフォーカスを失う）。`push_id` は親のカウンタが
    // 混ざるので効かない。`with_layout` は `UiBuilder::layout` だけの `scope_builder` なので配置は変わらない。
    ui.scope_builder(
        egui::UiBuilder::new()
            .scope_id(egui::Id::unique("done_row_right"))
            .layout(Layout::right_to_left(Align::Center)),
        |ui| {
            let enabled = ui.is_enabled();
            let rerun_text = if plan.rerun_icon { "⟳" } else { &rerun_name };
            let resp = ui.button(rerun_text).on_hover_text(format!(
                "{rerun_name}\nヒットしたファイルのみを対象に再検索します"
            ));
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, enabled, &rerun_name)
            });
            if resp.clicked() {
                // 結果とキャッシュをこのフレームで空にする。テーブルはこのあとに描かれ、
                // 描画時点の状態を読むので、古い長さで空のキャッシュを引くことはない。
                state.start_drilldown_search();
            }

            // トグルは状態だけを変える（検索中の描画は T8 が一覧に固定する）。
            // 選ばれていない側にも枠を描き、隙間なく並べて 1 組の切替に見せる（`selectable_label` は
            // 選ばれていない側を枠のない文字で描くので、押せる部品に見えない）。
            // 選ばれている側は色だけでなく、枠の太さでも示す（WCAG 1.4.1。枠の有無という形の手がかりが
            // 無くなるため。印の文字を足す案は、最小ウィンドウのドリルダウン中に幅が足りなかった）。
            // 外側は右寄せだが、この 1 組だけは左から右に置き、Tab の順を見た目（ファイル別 → 一覧）に合わせる。
            let size = egui::vec2(
                button_width(ui, VIEW_GROUPED_LABEL) + button_width(ui, VIEW_LIST_LABEL),
                ui.spacing().interact_size.y,
            );
            let selected_stroke = egui::Stroke::new(
                VIEW_SELECTED_STROKE_WIDTH,
                ui.visuals().selection.stroke.color,
            );
            ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let r = ui.visuals().widgets.inactive.corner_radius;
                let enabled = ui.is_enabled();
                let segment = |ui: &mut Ui,
                               selected: bool,
                               text: &str,
                               round: egui::CornerRadius| {
                    let resp = ui.add(
                        egui::Button::selectable(selected, text)
                            .frame_when_inactive(true)
                            .corner_radius(round),
                    );
                    // `Button::stroke` で太くすると、枠の分だけボタンが大きくなり、切り替えで幅と高さが揺れる。
                    // 置いた後に同じ矩形の内側へ描き足す。
                    if selected {
                        ui.painter().rect_stroke(
                            resp.rect,
                            round,
                            selected_stroke,
                            egui::StrokeKind::Inside,
                        );
                    }
                    // 押しても解除されない 2 択なので、ラジオボタンとして出す。
                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, selected, text)
                    });
                    resp.clicked()
                };
                let left = egui::CornerRadius { ne: 0, se: 0, ..r };
                let right = egui::CornerRadius { nw: 0, sw: 0, ..r };
                let list = state.view_mode == ViewMode::List;
                if segment(ui, !list, VIEW_GROUPED_LABEL, left) {
                    state.view_mode = ViewMode::Grouped;
                }
                if segment(ui, list, VIEW_LIST_LABEL, right) {
                    state.view_mode = ViewMode::List;
                }
            });

            // 「×」は絞り込み中だけ出るので、再検索・トグルより後（この子 Ui の末尾側）に置く。
            // 前へ移すと、絞り込みの開始・解除で再検索・トグルの自動 id がずれてフォーカスが外れる
            // （後ろの絞り込み欄は固定 id なので影響しない）。
            if filtering
                && ui
                    .small_button(CLEAR_FILTER_MARK)
                    .on_hover_text("絞り込みをクリア")
                    .clicked()
            {
                state.result_filename_filter.clear();
            }
            // lock_focus を直接使うと、IME が Disabled を発行しない環境で
            // ime_composing が true のまま残り Tab が塞がれる。widgets 側のガードを通す。
            let width = if plan.filter_narrow {
                FILTER_WIDTH_NARROW
            } else {
                FILTER_WIDTH_FULL
            };
            // id を固定する（「×」が絞り込み中だけ欄の前に出るため、自動 id だと 1 文字目で id がずれ、
            // 欄がフォーカスを失う）。
            let resp = crate::widgets::ime_text_field_with_id(
                ui,
                egui::Id::unique("result_filter_field"),
                &mut state.result_filename_filter,
                &mut state.ime_composing,
                &mut state.ime_committed_this_frame,
                width,
                FILTER_HINT,
            );
            let text = state.result_filename_filter.clone();
            resp.widget_info(|| egui::WidgetInfo {
                label: Some(FILTER_FIELD_LABEL.to_owned()),
                ..egui::WidgetInfo::text_edit(enabled, text.clone(), text.clone(), FILTER_HINT)
            });
        },
    );
}

/// エラー・対象外の件数のボタンが開くポップオーバー。Area なのでレイアウトを押さない。
fn skipped_popover(btn: &egui::Response, state: &mut AppState) {
    egui::Popup::from_toggle_button_response(btn)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| show_skipped_contents(ui, state, SKIPPED_LIST_MAX_HEIGHT));
}

/// ポップオーバーの中身（エラー / 対象外の 2 タブ + 仮想化された一覧）。
pub(crate) fn show_skipped_contents(ui: &mut Ui, state: &mut AppState, max_height: f32) {
    let err_count = state.search.skipped_files.len();
    let nt_count = state.search.not_target_files.len();
    if err_count == 0 && nt_count == 0 {
        return;
    }
    // 片方しか無いときは、記憶しているタブに関わらずある方を出す。
    let tab = if err_count == 0 {
        SkippedTab::NotTarget
    } else if nt_count == 0 {
        SkippedTab::Errors
    } else {
        state.skipped_tab
    };
    let window_width = ui.ctx().content_rect().width();
    ui.set_width(SKIPPED_LIST_WIDTH.min(window_width - SKIPPED_LIST_WINDOW_MARGIN));
    ui.horizontal(|ui| {
        if err_count > 0
            && ui
                .selectable_label(
                    tab == SkippedTab::Errors,
                    format!("⚠ エラー: {err_count} 件"),
                )
                .clicked()
        {
            state.skipped_tab = SkippedTab::Errors;
        }
        if nt_count > 0
            && ui
                .selectable_label(
                    tab == SkippedTab::NotTarget,
                    format!("📁 対象外: {nt_count} 件"),
                )
                .clicked()
        {
            state.skipped_tab = SkippedTab::NotTarget;
        }
    });
    match tab {
        SkippedTab::Errors => {
            let items = &state.search.skipped_files;
            let order = state.skipped_cache.error_order(items);
            show_skipped_list(ui, items, order, max_height);
        }
        SkippedTab::NotTarget => {
            let items = &state.search.not_target_files;
            let list = state.skipped_cache.not_target_list(items);
            let toggled = show_not_target_list(ui, items, list, max_height);
            for &group in &toggled {
                state.skipped_cache.toggle(group);
            }
            if !toggled.is_empty() {
                ui.ctx().request_repaint();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::show_skipped_list;
    use crate::input_panel::{CHIP_ADVANCED, RESET_LABEL};
    use crate::test_support::{
        EXCEL_HIT_CELL_LABEL, app_harness, click_at, default_window, drawn_text_colors, min_window,
        state_with_one_excel_hit,
    };
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::path::PathBuf;

    fn widths() -> ToolbarWidths {
        ToolbarWidths {
            fixed: 200.0,
            badges: 120.0,
            terms: 90.0,
            filter_full: 160.0,
            filter_narrow: 110.0,
            toggle: 110.0,
            rerun_full: 170.0,
            rerun_icon: 28.0,
            skip_full: 0.0,
            skip_short: 0.0,
        }
    }

    #[test]
    fn toolbar_plan_drops_items_in_the_specified_order() {
        let w = widths();
        let full = w.fixed + w.badges + w.terms + w.filter_full + w.toggle + w.rerun_full;
        assert_eq!(
            toolbar_plan(&w, full),
            ToolbarPlan {
                badges: true,
                terms: true,
                filter_narrow: false,
                rerun_icon: false,
                skip_compact: false
            }
        );
        assert_eq!(
            toolbar_plan(&w, full - 1.0),
            ToolbarPlan {
                badges: false,
                terms: true,
                filter_narrow: false,
                rerun_icon: false,
                skip_compact: false
            }
        );
        let no_badges = full - w.badges;
        assert_eq!(
            toolbar_plan(&w, no_badges - 1.0),
            ToolbarPlan {
                badges: false,
                terms: false,
                filter_narrow: false,
                rerun_icon: false,
                skip_compact: false
            }
        );
        let no_terms = no_badges - w.terms;
        assert_eq!(
            toolbar_plan(&w, no_terms - 1.0),
            ToolbarPlan {
                badges: false,
                terms: false,
                filter_narrow: true,
                rerun_icon: false,
                skip_compact: false
            }
        );
        let narrow = no_terms - (w.filter_full - w.filter_narrow);
        assert_eq!(
            toolbar_plan(&w, narrow - 1.0),
            ToolbarPlan {
                badges: false,
                terms: false,
                filter_narrow: true,
                rerun_icon: true,
                skip_compact: false
            }
        );
    }

    /// 各段階の境界ちょうどでは、その段階の手前の状態が保たれる（`<=` で比べる）。
    #[test]
    fn toolbar_plan_keeps_an_item_when_it_fits_exactly() {
        let w = widths();
        let full = w.fixed + w.badges + w.terms + w.filter_full + w.toggle + w.rerun_full;
        assert!(toolbar_plan(&w, full).badges);
        assert!(toolbar_plan(&w, full - w.badges).terms);
        let no_terms = full - w.badges - w.terms;
        assert!(!toolbar_plan(&w, no_terms).filter_narrow);
        let narrow = no_terms - (w.filter_full - w.filter_narrow);
        assert!(!toolbar_plan(&w, narrow).rerun_icon);
    }

    // ─── kittest ───

    fn skipped_file_label(i: usize) -> String {
        format!("bad{i}.docx")
    }

    fn skip_button_label(errors: usize, not_target: usize) -> String {
        match (errors, not_target) {
            (e, 0) => format!("⚠ エラー {e} 件"),
            (0, n) => format!("対象外 {n} 件"),
            (e, n) => format!("⚠ エラー {e} 件 · 対象外 {n} 件"),
        }
    }

    /// 上限に当たるだけのスキップ件数。`SKIPPED_LIST_MAX_HEIGHT` / 行ピッチ より多ければよい。
    const SKIPPED_OVERFLOW_COUNT: usize = 12;

    /// 結果 1 件 + スキップ n 件を積んだ状態（一覧は閉じている）。
    fn state_with_skipped(count: usize) -> AppState {
        let mut state = state_with_one_excel_hit();
        for i in 0..count {
            state
                .search
                .skipped_files
                .push((skipped_file_label(i), "破損".to_owned()));
        }
        state
    }

    /// 検索中と完了後で、ツールバーの高さが同じ（結果の 1 行目が動かない）。
    #[test]
    fn toolbar_height_is_the_same_while_searching_and_after() {
        let row_top = |searching: bool| {
            let mut state = state_with_one_excel_hit();
            // 完了後の既定（ファイル別）は先頭に見出し行が入り、ヒット行が 1 行下がる。
            // ここで測りたいのはツールバーの高さだけなので、検索中と同じ一覧表示に揃える。
            state.view_mode = ViewMode::List;
            if searching {
                state.search.search_done = false;
                state.search.set_searching_for_test(true);
            }
            let mut h = app_harness(default_window(), state);
            // 検索中は進捗バーが再描画を要求し続けるので、固定回数だけ進める。
            h.run_steps(4);
            h.get_by_label(EXCEL_HIT_CELL_LABEL).rect().top()
        };
        assert_eq!(
            row_top(true),
            row_top(false),
            "検索中と完了後でツールバーの高さが違う（1 行目の y が動く）"
        );
    }

    /// スキップ一覧のポップオーバーを開いても、結果の 1 行目は動かない（既定・最小の両サイズ）。
    /// 上限未満の件数なら全行が描かれる。
    #[test]
    fn skipped_popover_does_not_move_the_first_row() {
        for size in [default_window(), min_window()] {
            for count in [4, SKIPPED_OVERFLOW_COUNT] {
                let case = format!("{size:?} / スキップ {count} 件");
                let mut h = app_harness(size, state_with_skipped(count));
                h.run();
                let closed = h.get_by_label(EXCEL_HIT_CELL_LABEL).rect().bottom();
                assert!(
                    h.query_by_label(&skipped_file_label(0)).is_none(),
                    "閉じているのに一覧の行が描かれている（{case}）"
                );

                h.get_by_label(&skip_button_label(count, 0)).click();
                h.run();
                let opened = h.get_by_label(EXCEL_HIT_CELL_LABEL).rect().bottom();
                assert_eq!(closed, opened, "一覧を開くと 1 行目が動く（{case}）");

                assert!(
                    h.query_by_label(&skipped_file_label(0)).is_some(),
                    "ポップオーバーに一覧が出ていない（{case}）"
                );
                if count < SKIPPED_OVERFLOW_COUNT {
                    for i in 0..count {
                        assert!(
                            h.query_by_label(&skipped_file_label(i)).is_some(),
                            "上限未満なのに {i} 行目が描かれていない（{case}）"
                        );
                    }
                }
            }
        }
    }

    /// スキップ一覧を開いたままウィンドウ幅を変え、形式バッジと語別表示が出入りしても
    /// ポップオーバーは閉じない（ボタンの id が前の部品の数に左右されない）。
    #[test]
    fn skipped_popover_stays_open_while_badges_toggle_with_width() {
        let wide = egui::vec2(1600.0, min_window().y);
        let mut h = app_harness(wide, state_with_longest_toolbar(false, false));
        h.run_steps(3);
        assert!(
            h.query_by_label_contains("XLS 19999").is_some(),
            "前提: 広い幅では形式バッジが出ている"
        );
        h.get_by_label(&skip_button_label(999, 0)).click();
        h.run_steps(3);
        assert!(
            h.query_by_label("x0.xlsx").is_some(),
            "前提: ポップオーバーが開いている"
        );

        h.set_size(min_window());
        h.run_steps(3);
        assert!(
            h.query_by_label_contains("XLS 19999").is_none(),
            "前提: 最小幅では形式バッジが省かれている"
        );
        assert!(
            h.query_by_label("x0.xlsx").is_some(),
            "幅を狭めて形式バッジが消えたらポップオーバーが閉じた"
        );

        h.set_size(wide);
        h.run_steps(3);
        assert!(
            h.query_by_label_contains("XLS 19999").is_some(),
            "前提: 広い幅に戻すと形式バッジが出ている"
        );
        assert!(
            h.query_by_label("x0.xlsx").is_some(),
            "幅を戻して形式バッジが出たらポップオーバーが閉じた"
        );
    }

    /// 上限未満の件数なら、スクロール領域の実高が行の必要高以上（最終行が切れない）。
    ///
    /// ラベルのノードは `show_rows` が件数で頭打ちにして全件作るため、ノードの有無では
    /// 切れを検出できない。スクロール領域が確保した高さを直接測る。
    #[test]
    fn skipped_list_viewport_fits_every_row_under_the_cap() {
        use std::cell::Cell;
        use std::rc::Rc;
        let count = 4;
        let height = Rc::new(Cell::new(0.0_f32));
        let h2 = height.clone();
        let mut state = state_with_skipped(count);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(800.0, 600.0))
            .build_ui(move |ui| {
                crate::theme::configure_context(ui.ctx());
                let top = ui.cursor().top();
                let order: Vec<usize> = (0..count).collect();
                show_skipped_list(
                    ui,
                    &state.search.skipped_files,
                    &order,
                    SKIPPED_LIST_MAX_HEIGHT,
                );
                h2.set(ui.min_rect().bottom() - top);
                let _ = &mut state;
            });
        harness.run();
        let rects: Vec<egui::Rect> = (0..count)
            .map(|i| harness.get_by_label(&skipped_file_label(i)).rect())
            .collect();
        let top = rects.iter().map(|r| r.top()).fold(f32::INFINITY, f32::min);
        let bottom = rects
            .iter()
            .map(|r| r.bottom())
            .fold(f32::NEG_INFINITY, f32::max);
        let needed = bottom - top;
        assert!(
            height.get() >= needed,
            "スクロール領域の高さ {} が行の必要高 {needed} に足りず最終行が切れている",
            height.get()
        );
    }

    /// ツールバーが最も長くなる状態を作る（実運用の最大桁に近づけてある）。
    /// 総ヒット 5 桁（19,999 件 × 5 形式 = 99,995）、ファイル数 4 桁（1,500 × 5 = 7,500）、
    /// スキップ 3 桁（999）、語数 2 桁（12 語）。`all_hit` が false なら 2 語だけヒットして
    /// 「ヒットなし 10 語」、true なら 12 語全部ヒットして「全 12 語ヒット」。
    fn state_with_longest_toolbar(all_hit: bool, cancelled: bool) -> AppState {
        let terms: Vec<String> = (1..=12).map(|i| format!("term{i}")).collect();
        let hit_terms = if all_hit { 12 } else { 2 };
        let mut state = AppState::default();
        state.search.search_done = true;
        state.search.set_search_terms_for_test(terms.clone());
        for ext in ["xlsx", "docx", "pptx", "pdf", "txt"] {
            for i in 0..19_999usize {
                let file = format!("f{}.{ext}", i % 1_500);
                state.search.results.push(office_grep::result::MatchResult {
                    file_path: format!("C:/tmp/{file}"),
                    file_name: file,
                    sheet_or_section: String::new(),
                    location: String::new(),
                    item_type: office_grep::result::ItemType::Paragraph,
                    highlighted: "hit".to_owned(),
                    full_value: "hit".to_owned(),
                    matched_terms: vec![terms[i % hit_terms].clone()],
                });
            }
        }
        state.search.skipped_files = (0..999)
            .map(|i| (format!("x{i}.xlsx"), "err".to_owned()))
            .collect();
        if cancelled {
            state.search.cancel();
        }
        state
    }

    /// 最小ウィンドウで、ツールバーの部品が重ならず、右端がウィンドウ内に収まる。
    ///
    /// 右寄せレイアウトの先頭（再検索）の右端だけを測ると、常にパネルの右端になって
    /// 恒真になる。左の情報の最後（スキップ）から右寄せの部品を順に、隣どうしが重ならない
    /// ことを確かめる。
    fn assert_toolbar_fits(state: AppState, case: &str) {
        let mut h = app_harness(min_window(), state);
        h.run_steps(3);
        assert_toolbar_parts_fit(&h, &skip_button_label(999, 0), case);
    }

    /// スキップから右寄せの部品までが重ならず、再検索の右端が最小ウィンドウ内に収まる。
    fn assert_toolbar_parts_fit(
        h: &egui_kittest::Harness<'static, AppState>,
        skip_label: &str,
        case: &str,
    ) {
        let skip = h.get_by_label(skip_label).rect();
        let filter = h.get_by_label(FILTER_FIELD_LABEL).rect();
        let grouped = h.get_by_label(VIEW_GROUPED_LABEL).rect();
        let list = h.get_by_label(VIEW_LIST_LABEL).rect();
        let rerun = h.get_by_label_contains("ファイルで再検索").rect();
        assert!(
            skip.right() <= filter.left(),
            "スキップ右端 {} が絞り込み欄の左端 {} に食い込む（{case}）",
            skip.right(),
            filter.left()
        );
        assert!(
            filter.right() <= grouped.left()
                && grouped.right() <= list.left()
                && list.right() <= rerun.left(),
            "右寄せの部品どうしが重なる（{case}）: 絞り込み {filter:?} / ファイル別 {grouped:?} / 一覧 {list:?} / 再検索 {rerun:?}"
        );
        assert!(
            rerun.right() <= min_window().x,
            "再検索ボタンの右端 {} が最小ウィンドウ幅 {} を超える（{case}）",
            rerun.right(),
            min_window().x
        );
    }

    // 10 万件の fixture を描くので 1 ケースが直列で約 1.4 秒かかる。ケースごとに別テストへ分けて
    // 並列に回す（並列では CPU を取り合い 1 件あたり約 2.5 秒。2026-10-25 実測）。
    fn assert_longest_toolbar_fits(all_hit: bool, cancelled: bool) {
        assert_toolbar_fits(
            state_with_longest_toolbar(all_hit, cancelled),
            &format!("全語ヒット {all_hit} / 中断 {cancelled}"),
        );
    }

    #[test]
    fn toolbar_fits_the_minimum_width_with_missed_terms() {
        assert_longest_toolbar_fits(false, false);
    }

    #[test]
    fn toolbar_fits_the_minimum_width_with_all_terms_hit() {
        assert_longest_toolbar_fits(true, false);
    }

    #[test]
    fn toolbar_fits_the_minimum_width_with_missed_terms_when_cancelled() {
        assert_longest_toolbar_fits(false, true);
    }

    #[test]
    fn toolbar_fits_the_minimum_width_with_all_terms_hit_when_cancelled() {
        assert_longest_toolbar_fits(true, true);
    }

    /// 語ごとの表示が無い（1 語検索）ケース。
    #[test]
    fn toolbar_fits_the_minimum_width_with_a_single_term() {
        let mut state = state_with_longest_toolbar(false, false);
        state
            .search
            .set_search_terms_for_test(vec!["term1".to_owned()]);
        assert_toolbar_fits(state, "語なし");
    }

    /// ドリルダウン中（数千ファイル）に最大桁（99,995 件・スキップ 999）を
    /// 重ねても、最小幅でツールバーの部品が重ならず、ウィンドウ内に収まる。
    fn assert_drilled_down_toolbar_fits(all_hit: bool, cancelled: bool) {
        let mut state = state_with_longest_toolbar(all_hit, cancelled);
        state.drilldown_files = (0..9_999)
            .map(|i| PathBuf::from(format!("C:/tmp/d{i}.xlsx")))
            .collect();
        let case = format!("ドリルダウン 9999 / 全語ヒット {all_hit} / 中断 {cancelled}");
        let mut h = app_harness(min_window(), state);
        h.run_steps(3);
        let drill = h.get_by_label("🔍 9999 ファイルに限定中").rect();
        let release = h.get_by_label("解除").rect();
        let skip = h.get_by_label(&skip_button_label(999, 0)).rect();
        assert!(
            drill.right() <= release.left(),
            "限定中と解除が重なる（{case}）"
        );
        assert!(
            release.right() <= skip.left(),
            "解除 {release:?} とスキップ {skip:?} が重なる（{case}）"
        );
        assert_toolbar_parts_fit(&h, &skip_button_label(999, 0), &case);
    }

    #[test]
    fn toolbar_fits_the_minimum_width_while_drilled_down_with_missed_terms() {
        assert_drilled_down_toolbar_fits(false, false);
    }

    #[test]
    fn toolbar_fits_the_minimum_width_while_drilled_down_with_all_terms_hit() {
        assert_drilled_down_toolbar_fits(true, false);
    }

    #[test]
    fn toolbar_fits_the_minimum_width_while_drilled_down_with_missed_terms_when_cancelled() {
        assert_drilled_down_toolbar_fits(false, true);
    }

    #[test]
    fn toolbar_fits_the_minimum_width_while_drilled_down_with_all_terms_hit_when_cancelled() {
        assert_drilled_down_toolbar_fits(true, true);
    }

    /// 幅が足りないと再検索ボタンはアイコンだけになるが、アクセシブルな名前は変わらない。
    #[test]
    fn rerun_button_becomes_an_icon_but_keeps_its_name() {
        let width_at = |size: egui::Vec2| {
            let mut h = app_harness(size, state_with_longest_toolbar(false, false));
            h.run_steps(3);
            let n = h.state().cached_drilldown_files.len();
            h.get_by_label(&rerun_label(n)).rect().width()
        };
        let narrow = width_at(min_window());
        let wide = width_at(egui::vec2(1600.0, min_window().y));
        assert!(
            narrow < 40.0,
            "最小幅で再検索がアイコンになっていない（幅 {narrow}）"
        );
        assert!(
            wide > 100.0,
            "広いウィンドウで再検索が文字つきで出ていない（幅 {wide}）"
        );
    }

    /// 最小幅では形式バッジが省かれ、十分に広いウィンドウでは（同じ最大桁 fixture で）出る。
    #[test]
    fn toolbar_omits_format_badges_only_when_they_do_not_fit() {
        let mut narrow = app_harness(min_window(), state_with_longest_toolbar(false, false));
        narrow.run_steps(3);
        assert!(
            narrow.query_by_label_contains("XLS 19999").is_none(),
            "最小幅では形式バッジが省略されるはず"
        );

        let mut wide = app_harness(
            egui::vec2(1600.0, min_window().y),
            state_with_longest_toolbar(false, false),
        );
        wide.run_steps(3);
        assert!(
            wide.query_by_label_contains("XLS 19999").is_some(),
            "十分に広いウィンドウでは形式バッジが表示されるはず"
        );
    }

    /// 形式バッジと語ごとの表示を省いたとき、件数ラベルのホバーに回る。
    #[test]
    fn toolbar_moves_omitted_items_to_the_count_hover() {
        let mut harness = app_harness(min_window(), state_with_longest_toolbar(false, false));
        harness.run_steps(3);
        harness.get_by_label_contains("99995 件").hover();
        harness.run_steps(5);
        for line in [
            "Excel: 19999 件",
            "Word: 19999 件",
            "PDF: 19999 件",
            "⚠ ヒットなし 10 語",
        ] {
            assert!(
                harness.query_by_label_contains(line).is_some(),
                "ツールバーから省いた {line:?} がホバーに出るはず"
            );
        }
    }

    /// ツールバーは、表示するものが何も無いときだけ描かない。
    #[test]
    fn toolbar_is_hidden_only_when_there_is_nothing_to_show() {
        let state = AppState::default();
        assert!(
            !state.has_progress_content(),
            "初期状態（未検索・結果なし・スキップなし）では描かない"
        );

        let mut state = AppState::default();
        state.search.set_searching_for_test(true);
        assert!(
            state.has_progress_content(),
            "検索開始直後（progress_total がまだ 0）でも描く"
        );

        let mut state = AppState::default();
        state.search.progress_total = 10;
        assert!(state.has_progress_content(), "進捗があれば描く");

        let state = state_with_one_excel_hit();
        assert!(state.has_progress_content(), "結果があれば描く");

        let mut state = AppState::default();
        state
            .search
            .skipped_files
            .push(("a.docx".to_owned(), "破損".to_owned()));
        assert!(state.has_progress_content(), "スキップ一覧があれば描く");

        let mut state = AppState::default();
        state
            .search
            .not_target_files
            .push(("a.zip".to_owned(), "対象外".to_owned()));
        assert!(state.has_progress_content(), "対象外一覧があれば描く");

        let mut state = AppState::default();
        state.drilldown_files = vec![PathBuf::from("C:/tmp/a.xlsx")];
        assert!(
            state.has_progress_content(),
            "ドリルダウン中は「解除」がここにしか無いので、結果が 0 件でも描く"
        );
    }

    /// ドリルダウン中は「N ファイルに限定中」と「解除」が出て、解除で対象が空になる。
    #[test]
    fn drilldown_indicator_and_release() {
        let mut state = state_with_one_excel_hit();
        state.drilldown_files = vec![PathBuf::from("C:/tmp/sub/book.xlsx")];
        let mut h = app_harness(default_window(), state);
        h.run();
        assert!(h.query_by_label("🔍 1 ファイルに限定中").is_some());
        assert!(
            h.query_by_label_contains("ドリルダウン中").is_none(),
            "入力部のチップ行に仮置きした表示は、ツールバーへ移って消えている"
        );

        h.get_by_label("解除").click();
        h.run();
        assert!(h.state().drilldown_files.is_empty());
        assert!(h.query_by_label_contains("限定中").is_none());
        assert_eq!(
            h.state().search.results.len(),
            1,
            "解除は結果を消さない（次の検索から全ファイルが対象に戻る）"
        );
    }

    /// 表示形式のトグルは状態だけを変える。
    #[test]
    fn view_toggle_switches_the_view_mode() {
        let mut h = app_harness(default_window(), state_with_one_excel_hit());
        h.run();
        assert_eq!(h.state().view_mode, ViewMode::Grouped, "既定はグループ表示");
        h.get_by_label(VIEW_LIST_LABEL).click();
        h.run();
        assert_eq!(h.state().view_mode, ViewMode::List);
        h.get_by_label(VIEW_GROUPED_LABEL).click();
        h.run();
        assert_eq!(h.state().view_mode, ViewMode::Grouped);
    }

    /// 直近フレームで、`rect` とほぼ同じ矩形に塗りか枠が描かれているか（ボタンの枠の有無）。
    fn has_frame_at(h: &egui_kittest::Harness<'static, AppState>, rect: egui::Rect) -> bool {
        fn walk(shape: &egui::epaint::Shape, rect: egui::Rect) -> bool {
            match shape {
                egui::epaint::Shape::Rect(r) => {
                    let near = (r.rect.min - rect.min).length() <= 1.5
                        && (r.rect.max - rect.max).length() <= 1.5;
                    near && (r.fill.a() > 0 || r.stroke.width > 0.0)
                }
                egui::epaint::Shape::Vec(v) => v.iter().any(|s| walk(s, rect)),
                _ => false,
            }
        }
        h.output().shapes.iter().any(|c| walk(&c.shape, rect))
    }

    /// 「ファイル別｜一覧」は 1 組の切替: 選ばれていない側にも枠があり、2 つは隙間なく並び、高さが同じ。
    #[test]
    fn view_toggle_is_a_segmented_pair() {
        for mode in [ViewMode::Grouped, ViewMode::List] {
            let mut state = crate::test_support::state_with_hits(&[("a.docx", 2), ("b.xlsx", 1)]);
            state.view_mode = mode;
            let mut h = app_harness(default_window(), state);
            h.run();
            let grouped = h.get_by_label(VIEW_GROUPED_LABEL).rect();
            let list = h.get_by_label(VIEW_LIST_LABEL).rect();
            for (name, r) in [("ファイル別", grouped), ("一覧", list)] {
                assert!(has_frame_at(&h, r), "{mode:?}: 「{name}」に枠が無い");
            }
            let gap = list.left() - grouped.right();
            assert!(
                (-1.5..=0.5).contains(&gap),
                "{mode:?}: 2 つの間が {gap}（1 組に見えない）"
            );
            assert_eq!(grouped.height(), list.height(), "{mode:?}: 高さが違う");
        }
    }

    /// 直近フレームで、`rect` とほぼ同じ矩形に描かれた枠の太さの最大値（無ければ 0）。
    fn frame_stroke_width_at(
        h: &egui_kittest::Harness<'static, AppState>,
        rect: egui::Rect,
    ) -> f32 {
        fn walk(shape: &egui::epaint::Shape, rect: egui::Rect, out: &mut f32) {
            match shape {
                egui::epaint::Shape::Rect(r)
                    if (r.rect.min - rect.min).length() <= 1.5
                        && (r.rect.max - rect.max).length() <= 1.5 =>
                {
                    *out = out.max(r.stroke.width);
                }
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, rect, out)),
                _ => {}
            }
        }
        let mut w = 0.0;
        for c in &h.output().shapes {
            walk(&c.shape, rect, &mut w);
        }
        w
    }

    /// 選ばれている側は色だけでなく枠の太さ（`VIEW_SELECTED_STROKE_WIDTH`）でも示す（WCAG 1.4.1）。
    /// 名前は「ファイル別」「一覧」のままで、ロールはラジオボタン。切り替えてもボタンの幅は変わらない。
    #[test]
    fn view_toggle_marks_the_selected_side_without_relying_on_color() {
        let mut widths = Vec::new();
        for (mode, on, off) in [
            (ViewMode::Grouped, VIEW_GROUPED_LABEL, VIEW_LIST_LABEL),
            (ViewMode::List, VIEW_LIST_LABEL, VIEW_GROUPED_LABEL),
        ] {
            let mut state = crate::test_support::state_with_hits(&[("a.docx", 2)]);
            state.view_mode = mode;
            let mut h = app_harness(default_window(), state);
            h.run();
            let on_w = frame_stroke_width_at(&h, h.get_by_label(on).rect());
            let off_w = frame_stroke_width_at(&h, h.get_by_label(off).rect());
            assert!(
                on_w >= VIEW_SELECTED_STROKE_WIDTH && off_w < VIEW_SELECTED_STROKE_WIDTH,
                "{mode:?}: 枠の太さが選択状態で変わらない（選択 {on_w} / 非選択 {off_w}）"
            );
            for label in [on, off] {
                let node = h.get_by_label(label);
                assert_eq!(
                    egui_kittest::kittest::NodeT::accesskit_node(&node).role(),
                    egui::accesskit::Role::RadioButton,
                    "{mode:?}: 「{label}」のロール"
                );
            }
            widths.push((
                h.get_by_label(VIEW_GROUPED_LABEL).rect().width(),
                h.get_by_label(VIEW_LIST_LABEL).rect().width(),
            ));
        }
        assert_eq!(widths[0], widths[1], "切り替えでボタンの幅が変わる");
    }

    /// 「ファイル別｜一覧」の Tab の順は見た目どおり左から右（ファイル別 → 一覧）。
    #[test]
    fn view_toggle_tab_order_follows_the_visual_order() {
        let mut h = app_harness(
            default_window(),
            crate::test_support::state_with_hits(&[("a.docx", 2)]),
        );
        h.run();
        h.get_by_label(VIEW_GROUPED_LABEL).focus();
        h.run();
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(
            h.get_by_label(VIEW_LIST_LABEL).is_focused(),
            "ファイル別の次の Tab で一覧へ進まない"
        );
    }

    /// 絞り込み欄に入力すると件数が「表示 / 全体」になり、クリアボタンで戻る。
    #[test]
    fn filter_field_narrows_the_count_and_can_be_cleared() {
        let mut h = app_harness(
            default_window(),
            crate::test_support::state_with_hits(&[("a.docx", 2), ("b.xlsx", 1)]),
        );
        h.run();
        assert!(h.query_by_label("3 件").is_some());
        h.get_by_label(FILTER_FIELD_LABEL).focus();
        h.run();
        h.get_by_label(FILTER_FIELD_LABEL).type_text("a.docx");
        h.run();
        assert_eq!(h.state().result_filename_filter, "a.docx");
        assert!(
            h.query_by_label("2 / 3 件").is_some(),
            "絞り込み中の件数が「表示 / 全体」になっていない"
        );
        h.get_by_label(CLEAR_FILTER_MARK).click();
        h.run();
        assert!(h.state().result_filename_filter.is_empty());
        assert!(h.query_by_label("3 件").is_some());
    }

    /// 1 文字目で「×」が現れても、絞り込み欄のフォーカスは外れない（2 文字目が入る）。
    /// 全部消して「×」が消えるときも、欄の id が変わらない（「×」を押す経路は検証していない）。
    #[test]
    fn filter_field_keeps_focus_while_the_clear_button_appears_and_disappears() {
        let mut h = app_harness(
            default_window(),
            crate::test_support::state_with_hits(&[("a.docx", 2), ("b.xlsx", 1)]),
        );
        h.run();
        h.get_by_label(FILTER_FIELD_LABEL).focus();
        h.run();
        h.get_by_label(FILTER_FIELD_LABEL).type_text("a");
        h.run();
        assert!(h.query_by_label(CLEAR_FILTER_MARK).is_some(), "×が出ている");
        assert!(
            h.get_by_label(FILTER_FIELD_LABEL).is_focused(),
            "1 文字目でフォーカスが外れた"
        );
        h.get_by_label(FILTER_FIELD_LABEL).type_text("b");
        h.run();
        assert_eq!(h.state().result_filename_filter, "ab");
        assert!(h.get_by_label(FILTER_FIELD_LABEL).is_focused());

        // 全部消して「×」が消えても、欄はフォーカスを保つ。
        for _ in 0..2 {
            h.key_press(egui::Key::Backspace);
            h.run();
        }
        assert!(
            h.query_by_label(CLEAR_FILTER_MARK).is_none(),
            "×が消えている"
        );
        assert!(
            h.get_by_label(FILTER_FIELD_LABEL).is_focused(),
            "×が消えるときにフォーカスが外れた"
        );
    }

    /// 右寄せの部品（再検索・「一覧」「ファイル別」）は、ウィンドウ幅を縮めて手前の形式バッジなどが
    /// 省かれてもフォーカスを保つ。右寄せの子 Ui の id を固定しないと、手前の部品の増減で自動 id が
    /// ずれ、キーボードでフォーカスした部品が外れる（幅 840 付近で「一覧」が外れた）。
    /// 「×」は対象外: 絞り込み中だけ出る部品で、再検索・トグルより後に置いてあるので前の部品の id を
    /// ずらさない（`done_row` のコメント）。後ろの絞り込み欄は固定 id を持つ。
    #[test]
    fn right_aligned_buttons_keep_focus_while_the_window_narrows() {
        let hits = [
            ("a.docx", 1),
            ("b.xlsx", 1),
            ("c.pptx", 1),
            ("d.pdf", 1),
            ("e.txt", 1),
        ];
        for target in ["一覧", "ファイル別", "rerun"] {
            let mut state = crate::test_support::state_with_hits(&hits);
            state.view_mode = ViewMode::Grouped;
            let mut h = app_harness(default_window(), state);
            h.run_steps(3);
            let label = if target == "rerun" {
                rerun_label(h.state().cached_drilldown_files.len())
            } else {
                target.to_owned()
            };
            assert!(
                h.query_by_label_contains("XLS 1").is_some(),
                "前提: 既定幅では形式バッジが出ている"
            );
            h.get_by_label(&label).focus();
            h.run();
            assert!(
                h.get_by_label(&label).is_focused(),
                "前提: {label} にフォーカス"
            );

            let mut w = default_window().x;
            while w >= min_window().x {
                h.set_size(egui::vec2(w, default_window().y));
                h.run_steps(3);
                assert!(
                    h.get_by_label(&label).is_focused(),
                    "幅 {w} で {label} のフォーカスが外れた"
                );
                w -= 10.0;
            }
            assert!(
                h.query_by_label_contains("XLS 1").is_none(),
                "前提: 最小幅までに形式バッジが省かれている"
            );
        }
    }

    /// 検索中のキャンセルボタンは、その前に件数ラベル・「処理中」が出入りしてもフォーカスを保つ。
    /// ボタンは右寄せの子 Ui にあり、id を固定しないと前の部品の増減で自動 id がずれ、
    /// キーボードで Tab 移動していたフォーカスが外れる。
    #[test]
    fn cancel_button_keeps_focus_when_the_count_label_appears() {
        assert_cancel_keeps_focus(true, false, "10 ファイル");
    }

    /// 同上。「処理中: …」のラベルが出る場合。
    #[test]
    fn cancel_button_keeps_focus_when_the_current_file_label_appears() {
        assert_cancel_keeps_focus(false, true, "処理中:");
    }

    /// 件数ラベル（`count`）か処理中ラベル（`current`）を後から出し、`marker` で出たことを
    /// 確かめたうえで、キャンセルボタンのフォーカスが残ることを確かめる。
    fn assert_cancel_keeps_focus(count: bool, current: bool, marker: &str) {
        const CANCEL: &str = "  キャンセル (Esc)  ";
        {
            let mut state = AppState::default();
            state.search.set_searching_for_test(true);
            let mut h = app_harness(default_window(), state);
            h.run_steps(3);
            assert!(
                h.query_by_label_contains(marker).is_none(),
                "前提: 開始時点では {marker} が出ていない"
            );
            h.get_by_label(CANCEL).focus();
            h.run_steps(2);
            assert!(
                h.get_by_label(CANCEL).is_focused(),
                "前提: キャンセルにフォーカスが入っている"
            );

            if count {
                h.state_mut().search.progress_total = 10;
            }
            if current {
                h.state_mut().search.current_file = "C:/x/a.docx".into();
            }
            h.run_steps(3);
            assert!(
                h.query_by_label_contains(marker).is_some(),
                "前提: {marker} が実際に出ている"
            );
            assert!(
                h.get_by_label(CANCEL).is_focused(),
                "{marker} が出た途端にキャンセルのフォーカスが外れた"
            );
        }
    }

    /// 最小ウィンドウで、ドリルダウン中・正規表現 ON・チップ変更ありを同時に出しても、
    /// チップ行（左のチップと右寄せ部品が重ならない）とツールバー（部品が重ならず、ウィンドウ内）
    /// の両方が収まる。ドリルダウンの表示はツールバーだけにある。
    #[test]
    fn minimum_window_with_drilldown_regex_and_modified_chips_fits() {
        let mut state = state_with_skipped(999);
        state.drilldown_files = vec![PathBuf::from("C:/tmp/sub/book.xlsx")];
        state.form.use_regex = true;
        office_grep::app_logic::apply_regex_toggle(&mut state.form);
        state.form.target_pdf = false;
        state.form.exclude_pattern = "x".into();
        let mut h = app_harness(min_window(), state);
        h.run();

        // チップ行: 詳細チップの右端が、右寄せ部品（「ℹ 正規表現」が最も左）に食い込まない。
        let chip_right = h.get_by_label(CHIP_ADVANCED).rect().right();
        let note = h.get_by_label_contains("ℹ 正規表現").rect();
        let reset = h.get_by_label(RESET_LABEL).rect();
        assert!(
            chip_right <= note.left(),
            "詳細チップの右端 {chip_right} が右寄せ部品の左端 {} に食い込む",
            note.left()
        );
        assert!(
            reset.right() <= min_window().x,
            "チップ行の右寄せ部品がはみ出す（既定に戻す右端 {}）",
            reset.right()
        );
        assert!(
            h.query_by_label_contains("ドリルダウン中").is_none(),
            "ドリルダウンの表示はチップ行に無い"
        );

        // ツールバー: 左の情報（限定中・スキップ）と右寄せの部品が重ならず、ウィンドウ内。
        let drill = h.get_by_label("🔍 1 ファイルに限定中").rect();
        let skip = h.get_by_label(&skip_button_label(999, 0)).rect();
        let filter = h.get_by_label(FILTER_FIELD_LABEL).rect();
        let rerun = h.get_by_label_contains("ファイルで再検索").rect();
        assert!(
            drill.right() <= skip.left(),
            "限定中の表示がスキップと重なる"
        );
        assert!(
            skip.right() <= filter.left(),
            "スキップ右端 {} が絞り込み欄の左端 {} に食い込む",
            skip.right(),
            filter.left()
        );
        assert!(
            rerun.right() <= min_window().x,
            "再検索ボタンの右端 {} がウィンドウ外",
            rerun.right()
        );
    }

    // ─── 対象外・スキップの件数のボタンと、理由ごとの一覧 ───

    /// エラーが `errors` 件、対象外が `not_target` 件の完了状態。結果 1 件つき。
    fn state_with_counts(errors: usize, not_target: usize) -> AppState {
        let mut state = state_with_skipped(errors);
        state.search.not_target_files = (0..not_target)
            .map(|i| (format!("n{i}.png"), "理由".to_owned()))
            .collect();
        state
    }

    #[test]
    fn skip_button_shows_only_the_kinds_that_exist() {
        for (errors, not_target, want) in [
            (3, 128, "⚠ エラー 3 件 · 対象外 128 件"),
            (3, 0, "⚠ エラー 3 件"),
            (0, 128, "対象外 128 件"),
        ] {
            let mut h = app_harness(default_window(), state_with_counts(errors, not_target));
            h.run();
            assert!(h.query_by_label(want).is_some(), "{want:?} が出ていない");
            assert!(
                !drawn_text_colors(&h, want).is_empty(),
                "{want:?} が描かれていない"
            );
        }
    }

    #[test]
    fn toolbar_plan_shortens_the_skip_button_last() {
        let w = ToolbarWidths {
            skip_full: 200.0,
            skip_short: 60.0,
            ..widths()
        };
        let all_omitted = w.fixed + w.filter_narrow + w.toggle + w.rerun_icon + w.skip_full;
        let p = toolbar_plan(&w, all_omitted);
        assert!(p.rerun_icon && !p.skip_compact);
        let p = toolbar_plan(&w, all_omitted - 1.0);
        assert!(p.rerun_icon && p.skip_compact);
    }

    /// 最大桁の件数に、対象外 5 桁を足した状態。
    fn state_with_longest_toolbar_and_not_target(all_hit: bool, cancelled: bool) -> AppState {
        let mut state = state_with_longest_toolbar(all_hit, cancelled);
        state.search.not_target_files = (0..99_999)
            .map(|i| (format!("n{i}.png"), "理由".to_owned()))
            .collect();
        state
    }

    fn assert_toolbar_fits_with_not_target(all_hit: bool, cancelled: bool, drilled_down: bool) {
        let mut state = state_with_longest_toolbar_and_not_target(all_hit, cancelled);
        if drilled_down {
            state.drilldown_files = (0..9_999)
                .map(|i| PathBuf::from(format!("C:/tmp/d{i}.xlsx")))
                .collect();
        }
        let case = format!(
            "対象外 99999 / ドリルダウン {drilled_down} / 全語ヒット {all_hit} / 中断 {cancelled}"
        );
        let mut h = app_harness(min_window(), state);
        h.run_steps(3);
        let label = skip_button_label(999, 99_999);
        if drilled_down {
            let release = h.get_by_label("解除").rect();
            let skip = h.get_by_label(&label).rect();
            assert!(
                release.right() <= skip.left(),
                "解除とボタンが重なる（{case}）"
            );
        }
        assert_toolbar_parts_fit(&h, &label, &case);
    }

    #[test]
    fn toolbar_fits_the_minimum_width_with_many_not_target_files() {
        assert_toolbar_fits_with_not_target(false, true, false);
    }

    #[test]
    fn toolbar_fits_the_minimum_width_while_drilled_down_with_many_not_target_files() {
        assert_toolbar_fits_with_not_target(false, true, true);
    }

    /// 幅が足りないと短い文言になるが、アクセシブルな名前とホバーは長い文言のまま。
    #[test]
    fn skip_button_shortens_but_keeps_its_name_and_hover() {
        let long = skip_button_label(999, 99_999);
        let short = "⚠ 999 · 📁 99999";
        let mut state = state_with_longest_toolbar_and_not_target(false, false);
        state.drilldown_files = vec![PathBuf::from("C:/tmp/d.xlsx")];
        let mut h = app_harness(min_window(), state);
        h.run_steps(3);
        assert!(
            !drawn_text_colors(&h, short).is_empty(),
            "短い文言が出ていない"
        );
        assert!(drawn_text_colors(&h, &long).is_empty());

        h.get_by_label(&long).hover();
        h.run_steps(5);
        assert!(
            !drawn_text_colors(&h, &long).is_empty(),
            "ホバーに長い文言が出ていない"
        );

        let mut wide = app_harness(
            egui::vec2(1600.0, min_window().y),
            state_with_longest_toolbar_and_not_target(false, false),
        );
        wide.run_steps(3);
        assert!(!drawn_text_colors(&wide, &long).is_empty());
        assert!(drawn_text_colors(&wide, short).is_empty());
    }

    /// 短い文言に変わっても、ポップオーバーは閉じない。
    #[test]
    fn skipped_popover_stays_open_while_the_button_shortens() {
        let wide = egui::vec2(1600.0, min_window().y);
        let mut h = app_harness(
            wide,
            state_with_longest_toolbar_and_not_target(false, false),
        );
        h.run_steps(3);
        h.get_by_label(&skip_button_label(999, 99_999)).click();
        h.run_steps(3);
        assert!(h.query_by_label("x0.xlsx").is_some(), "前提: 開いている");

        for size in [min_window(), wide] {
            h.set_size(size);
            h.run_steps(3);
            assert!(h.query_by_label("x0.xlsx").is_some(), "閉じた（{size:?}）");
        }
    }

    const REASON_A: &str = "理由A";
    const REASON_B: &str = "理由B";

    fn header_label(reason: &str, n: usize) -> String {
        format!("{reason}  {n} 件")
    }

    /// 対象外が理由 A を `a` 件、理由 B を `b` 件持つ状態（エラーは無い）。
    fn state_with_reasons(a: usize, b: usize) -> AppState {
        let mut state = state_with_one_excel_hit();
        state.search.not_target_files = (0..a)
            .map(|i| (format!("a{i:05}.png"), REASON_A.to_owned()))
            .chain((0..b).map(|i| (format!("b{i:05}.png"), REASON_B.to_owned())))
            .collect();
        state
    }

    /// ポップオーバーを開いたハーネス。
    fn open_popover(size: egui::Vec2, state: AppState) -> egui_kittest::Harness<'static, AppState> {
        let errors = state.search.skipped_files.len();
        let not_target = state.search.not_target_files.len();
        let mut h = app_harness(size, state);
        h.run();
        h.get_by_label(&skip_button_label(errors, not_target))
            .click();
        h.run();
        h
    }

    fn is_expanded(h: &egui_kittest::Harness<'static, AppState>, label: &str) -> Option<bool> {
        h.get_by_label(label).accesskit_node().data().is_expanded()
    }

    #[test]
    fn not_target_headers_start_closed_and_open_on_click() {
        let mut h = open_popover(default_window(), state_with_reasons(3, 2));
        let a = header_label(REASON_A, 3);
        let b = header_label(REASON_B, 2);
        assert_eq!(is_expanded(&h, &a), Some(false));
        assert_eq!(is_expanded(&h, &b), Some(false));
        assert!(h.query_by_label("a00000.png").is_none());
        assert!(!drawn_text_colors(&h, &format!("▶ {a}")).is_empty());
        assert!(
            h.get_by_label(&a).rect().top() < h.get_by_label(&b).rect().top(),
            "件数の多い理由が上"
        );

        // 見出しは行全体を押せる
        let rect = h.get_by_label(&a).rect();
        assert!(
            rect.width() > 500.0,
            "見出しが行の幅いっぱいでない: {rect:?}"
        );
        click_at(&h, egui::pos2(rect.right() - 4.0, rect.center().y));
        h.run();
        assert_eq!(is_expanded(&h, &a), Some(true));
        assert_eq!(is_expanded(&h, &b), Some(false));
        assert!(h.query_by_label("a00000.png").is_some());
        assert!(h.query_by_label("b00000.png").is_none());
        assert!(!drawn_text_colors(&h, &format!("▼ {a}")).is_empty());
        assert!(
            h.get_by_label("a00000.png").rect().left() > h.get_by_label(&a).rect().left() + 10.0,
            "ファイルは字下げする"
        );

        h.get_by_label(&a).click();
        h.run();
        assert_eq!(is_expanded(&h, &a), Some(false));
        assert!(h.query_by_label("a00000.png").is_none());
    }

    #[test]
    fn a_single_reason_starts_open_and_can_be_closed() {
        let mut h = open_popover(default_window(), state_with_reasons(3, 0));
        let a = header_label(REASON_A, 3);
        assert_eq!(is_expanded(&h, &a), Some(true));
        assert!(h.query_by_label("a00000.png").is_some());

        h.get_by_label(&a).click();
        h.run_steps(4);
        assert_eq!(is_expanded(&h, &a), Some(false), "閉じた後に開き直さない");
        assert!(h.query_by_label("a00000.png").is_none());
    }

    /// 支援技術（UI Automation の `ExpandCollapsePattern` など）から、`labels` の見出しすべてに
    /// 同じフレームで `action` を要求する。
    fn request_action(
        h: &mut egui_kittest::Harness<'static, AppState>,
        labels: &[&str],
        action: egui::accesskit::Action,
    ) {
        for label in labels {
            let (target_node, target_tree) = h.get_by_label(label).accesskit_node().locate();
            // `Harness::event` は 1 件ごとにフレームを進めるので、入力へ直接積む
            h.input_mut()
                .events
                .push(egui::Event::AccessKitActionRequest(
                    egui::accesskit::ActionRequest {
                        action,
                        target_tree,
                        target_node,
                        data: None,
                    },
                ));
        }
        h.run();
    }

    /// 開閉状態を持つ部品には、支援技術からの操作が `Click` ではなく `Expand` / `Collapse` で届く。
    #[test]
    fn assistive_technology_can_expand_and_collapse_a_header() {
        use egui::accesskit::Action;
        let mut h = open_popover(default_window(), state_with_reasons(3, 2));
        let a = header_label(REASON_A, 3);
        let b = header_label(REASON_B, 2);

        request_action(&mut h, &[&a], Action::Expand);
        assert_eq!(is_expanded(&h, &a), Some(true));
        assert_eq!(is_expanded(&h, &b), Some(false), "別の見出しまで開いた");
        assert!(h.query_by_label("a00000.png").is_some());

        request_action(&mut h, &[&a], Action::Expand);
        assert_eq!(
            is_expanded(&h, &a),
            Some(true),
            "開いた見出しへの Expand で閉じた"
        );

        request_action(&mut h, &[&a], Action::Collapse);
        assert_eq!(is_expanded(&h, &a), Some(false));
        assert!(h.query_by_label("a00000.png").is_none());

        request_action(&mut h, &[&a], Action::Collapse);
        assert_eq!(
            is_expanded(&h, &a),
            Some(false),
            "閉じた見出しへの Collapse で開いた"
        );
    }

    #[test]
    fn requests_to_several_headers_in_one_frame_all_take_effect() {
        use egui::accesskit::Action;
        let mut h = open_popover(default_window(), state_with_reasons(3, 2));
        let a = header_label(REASON_A, 3);
        let b = header_label(REASON_B, 2);

        request_action(&mut h, &[&a, &b], Action::Expand);
        assert_eq!(is_expanded(&h, &a), Some(true));
        assert_eq!(is_expanded(&h, &b), Some(true));
    }

    #[test]
    fn assistive_technology_can_expand_a_header_outside_the_visible_rows() {
        use egui::accesskit::Action;
        let mut h = open_popover(default_window(), state_with_reasons(1_000, 2));
        let a = header_label(REASON_A, 1_000);
        let b = header_label(REASON_B, 2);
        request_action(&mut h, &[&a], Action::Expand);
        assert!(
            drawn_text_colors(&h, &format!("▶ {b}")).is_empty(),
            "前提: 見出し B は画面外"
        );

        request_action(&mut h, &[&b], Action::Expand);
        assert_eq!(is_expanded(&h, &b), Some(true));
    }

    /// `label` の見出しにフォーカスが移るまで Tab を押す。
    fn tab_to(h: &mut egui_kittest::Harness<'static, AppState>, label: &str) {
        for _ in 0..40 {
            h.key_press(egui::Key::Tab);
            h.run();
            if h.get_by_label(label).is_focused() {
                return;
            }
        }
        panic!("{label:?} に Tab で移れない");
    }

    #[test]
    fn not_target_headers_are_toggled_from_the_keyboard() {
        let mut h = open_popover(default_window(), state_with_reasons(3, 2));
        let a = header_label(REASON_A, 3);
        tab_to(&mut h, &a);
        for key in [egui::Key::Enter, egui::Key::Space] {
            h.key_press(key);
            h.run();
            assert_eq!(is_expanded(&h, &a), Some(true), "{key:?} で開く");
            assert!(
                h.get_by_label(&a).is_focused(),
                "{key:?} の後もフォーカスが残る"
            );
            h.key_press(key);
            h.run();
            assert_eq!(is_expanded(&h, &a), Some(false), "{key:?} で閉じる");
        }
    }

    /// 開いた理由のファイルが多く、隣の見出しが画面外でも、Tab と Shift+Tab で移れて開閉できる。
    #[test]
    fn tab_reaches_headers_outside_the_visible_rows() {
        let mut h = open_popover(default_window(), state_with_reasons(1_000, 2));
        let a = header_label(REASON_A, 1_000);
        let b = header_label(REASON_B, 2);
        tab_to(&mut h, &a);
        h.key_press(egui::Key::Enter);
        h.run();
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(h.get_by_label(&b).is_focused(), "画面外の見出しに移れない");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(is_expanded(&h, &b), Some(true));
        assert!(
            h.query_by_label("b00000.png").is_some(),
            "フォーカスした見出しの位置までスクロールする"
        );

        h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Tab);
        h.run();
        assert!(
            h.get_by_label(&a).is_focused(),
            "表示範囲より上の見出しに戻れない"
        );
        assert!(
            h.query_by_label("a00000.png").is_some(),
            "上の見出しの位置までスクロールする"
        );
    }

    #[test]
    fn a_new_search_resets_the_opened_reasons() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = open_popover(default_window(), state_with_reasons(3, 2));
        let a = header_label(REASON_A, 3);
        h.get_by_label(&a).click();
        h.run();
        assert_eq!(is_expanded(&h, &a), Some(true), "前提");

        let state = h.state_mut();
        state.form.folder_path = dir.path().to_string_lossy().into_owned();
        state.form.search_pattern = "x".to_owned();
        assert!(state.start_search(), "前提: 検索が始まる");
        // 実際の検索の結果は使わず、同じ対象外が届いた状態にする。検索中の表示のままだと
        // ボタンが出ず、完了の通知が届く時機で結果が変わるので、中断してから入れる
        let fresh = state_with_reasons(3, 2);
        state.search.cancel();
        state.search.reset();
        state.search.search_done = true;
        state.search.results = fresh.search.results;
        state.search.not_target_files = fresh.search.not_target_files;
        h.run_steps(3);
        if h.query_by_label(&a).is_none() {
            h.get_by_label(&skip_button_label(0, 5)).click();
            h.run_steps(3);
        }
        assert_eq!(is_expanded(&h, &a), Some(false), "初期状態に戻る");
    }

    /// ポップオーバーの矩形。
    fn popover_rect(h: &egui_kittest::Harness<'static, AppState>, inside: &str) -> egui::Rect {
        let pos = h.get_by_label(inside).rect().center();
        let layer = h.ctx.layer_id_at(pos).unwrap();
        h.ctx.memory(|m| m.area_rect(layer.id)).unwrap()
    }

    /// 長いパスと理由を持つ状態。
    fn state_with_long_entries() -> AppState {
        let mut state = state_with_one_excel_hit();
        let long = "とても長いフォルダ名".repeat(30);
        state.search.not_target_files = (0..30)
            .map(|i| (format!("{long}\\n{i:02}.png"), REASON_A.to_owned()))
            .chain([(format!("{long}\\z.zip"), REASON_B.to_owned())])
            .collect();
        state.search.skipped_files = vec![(format!("{long}\\e.docx"), "壊れている".repeat(60))];
        state.skipped_tab = SkippedTab::NotTarget;
        state
    }

    #[test]
    fn popover_width_does_not_change_and_fits_the_minimum_window() {
        let mut h = open_popover(min_window(), state_with_long_entries());
        let a = header_label(REASON_A, 30);
        let fits = |r: egui::Rect| {
            assert!(
                r.left() >= 0.0 && r.right() <= min_window().x && r.bottom() <= min_window().y,
                "ウィンドウからはみ出す: {r:?}"
            );
        };
        let closed = popover_rect(&h, &a);
        fits(closed);
        // 中身の幅に、枠と余白のぶんを足した幅
        assert!(
            closed.width() >= SKIPPED_LIST_WIDTH && closed.width() < SKIPPED_LIST_WIDTH + 20.0,
            "固定の幅になっていない: {closed:?}"
        );
        h.get_by_label(&a).click();
        h.run_steps(4);
        let opened = popover_rect(&h, &a);
        fits(opened);
        assert_eq!(closed.width(), opened.width(), "開閉で幅が変わる");

        let inside = h.get_by_label(&a).rect().center();
        h.event(egui::Event::PointerMoved(inside));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -5_000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Default::default(),
        });
        h.run_steps(4);
        let b = header_label(REASON_B, 1);
        let scrolled = popover_rect(&h, &b);
        fits(scrolled);
        assert_eq!(closed.width(), scrolled.width(), "スクロールで幅が変わる");

        h.get_by_label("⚠ エラー: 1 件").click();
        h.run_steps(4);
        let errors = popover_rect(&h, "⚠ エラー: 1 件");
        fits(errors);
        assert_eq!(closed.width(), errors.width(), "タブで幅が変わる");
    }

    /// 切れたパスと理由は、ホバーで全体が出る。
    #[test]
    fn truncated_paths_and_reasons_are_shown_in_full_on_hover() {
        let long = "とても長いフォルダ名".repeat(30);
        let path = format!("{long}\\e.docx");
        let reason = "壊れている".repeat(60);
        // エラータブの 2 列と、対象外タブのパス
        for (target, tab) in [
            (path.as_str(), SkippedTab::Errors),
            (reason.as_str(), SkippedTab::Errors),
            (path.as_str(), SkippedTab::NotTarget),
        ] {
            let mut state = state_with_one_excel_hit();
            match tab {
                SkippedTab::Errors => {
                    state.search.skipped_files = vec![(path.clone(), reason.clone())];
                }
                SkippedTab::NotTarget => {
                    state.search.not_target_files = vec![(path.clone(), REASON_A.to_owned())];
                }
            }
            let mut h = open_popover(default_window(), state);
            let count =
                |h: &egui_kittest::Harness<'static, AppState>| h.query_all_by_label(target).count();
            let before = count(&h);
            h.get_by_label(target).hover();
            h.run_steps(5);
            assert!(count(&h) > before, "ホバーで全体が出ない");
        }
    }

    /// 並べ替えと行の組み立ては、毎フレームは走らない。
    #[test]
    fn skipped_lists_are_not_rebuilt_every_frame() {
        use office_grep::app_logic::skipped_build_runs;
        let mut state = state_with_reasons(3, 2);
        state.search.skipped_files = vec![("e.docx".to_owned(), "破損".to_owned())];
        state.skipped_tab = SkippedTab::NotTarget;
        let base = skipped_build_runs();
        let mut h = open_popover(default_window(), state);
        h.run_steps(4);
        // 対象外タブ: 並べ替え 1 回 + 行の組み立て 1 回
        assert_eq!(skipped_build_runs(), base + 2);

        h.get_by_label(&header_label(REASON_A, 3)).click();
        h.run_steps(4);
        assert_eq!(skipped_build_runs(), base + 3, "開閉では行だけを作り直す");

        h.get_by_label("⚠ エラー: 1 件").click();
        h.run_steps(4);
        assert_eq!(skipped_build_runs(), base + 4);
        h.get_by_label("📁 対象外: 5 件").click();
        h.run_steps(4);
        assert_eq!(skipped_build_runs(), base + 4, "タブの往復では作り直さない");

        h.state_mut()
            .search
            .not_target_files
            .push(("c.png".to_owned(), REASON_A.to_owned()));
        h.run_steps(4);
        assert_eq!(skipped_build_runs(), base + 6, "件数が変わったら作り直す");
        assert_eq!(is_expanded(&h, &header_label(REASON_A, 4)), Some(true));
    }

    /// 対象外タブは、開いた状態でも行が仮想化されている。
    #[test]
    fn open_not_target_groups_are_virtualized() {
        let layouts = |n: usize| {
            let mut h = open_popover(default_window(), state_with_reasons(n, 2));
            h.get_by_label(&header_label(REASON_A, n)).click();
            h.run_steps(3);
            assert!(h.query_by_label("a00000.png").is_some(), "前提: 開いている");
            h.query_all_by_label_contains(".png").count()
        };
        let small = layouts(100);
        let large = layouts(10_000);
        assert!(large < 30, "描くのは見えている行だけ: {large}");
        assert_eq!(small, large);
    }

    /// 対象外タブのエラータブ側も、パス順で出す。
    #[test]
    fn errors_tab_lists_paths_in_order_and_keeps_arrival_order_within_a_path() {
        let mut state = state_with_one_excel_hit();
        state.search.skipped_files = [("b", "1"), ("A", "2"), ("a", "4"), ("a", "3")]
            .map(|(p, r)| (p.to_owned(), format!("理由{r}")))
            .to_vec();
        let h = open_popover(default_window(), state);
        let tops = ["理由2", "理由4", "理由3", "理由1"].map(|r| h.get_by_label(r).rect().top());
        assert!(tops.windows(2).all(|w| w[0] < w[1]), "{tops:?}");
    }
}
