//! 入力部: フォルダ行・パターン行・条件チップ行とポップオーバー、☰ メニュー（spec §1）。
use egui::{RichText, Ui};
use office_grep::app_logic::{
    ChipState, apply_regex_toggle, chip_summary, reset_chip_groups, text_changed,
};
use office_grep::session::FormState;

use crate::app::{
    AppState, EXCLUDE_HIDDEN_LABEL, InputErrorField, SAVE_CRITERIA_BUTTON, handle_input_field_enter,
};
use crate::widgets::{ime_text_field, text_field};

/// フォルダ欄のアクセシブルな名前（📁 アイコンのラベルと欄を `labelled_by` で結ぶ）。
pub(crate) const FOLDER_FIELD_LABEL: &str = "検索フォルダ";
/// パターン欄のアクセシブルな名前（🔍 アイコンのラベルと欄を `labelled_by` で結ぶ）。
pub(crate) const PATTERN_FIELD_LABEL: &str = "検索パターン";
pub(crate) const CHIP_TYPES: &str = "種別";
pub(crate) const CHIP_EXCLUDE: &str = "除外";
pub(crate) const CHIP_OPTIONS: &str = "オプション";
pub(crate) const CHIP_ADVANCED: &str = "詳細";
pub(crate) const RESET_LABEL: &str = "既定に戻す";
/// 最小ウィンドウで入力部（チップ行まで）が使ってよい高さ。spec §5 の見込み 92px に余裕を足した値。
#[cfg(test)]
pub(crate) const INPUT_PANEL_BUDGET: f32 = 100.0;

/// タイムアウト欄のヒント（`FormState` の既定値と同じ）。
const DEFAULT_SEARCH_TIMEOUT: &str = "60";
/// チップ行・ポップオーバーの各欄の左端をアイコン（📁 / 🔍）の幅にそろえる字下げ。
const CHIP_ROW_INDENT: f32 = 26.0;
/// フォルダ行・パターン行・チップ行の縦の間隔。egui 既定（3）では欄どうしが接して見える。
const INPUT_ROW_GAP: f32 = 6.0;
/// フォルダ行で、フォルダ欄の右に並ぶ「参照…」と ☰ に取り分ける幅。
const FOLDER_ROW_RESERVE: f32 = 110.0;
/// パターン行で、パターン欄の右に並ぶ `.*` と「▶ 検索」に取り分ける幅。
const PATTERN_ROW_RESERVE: f32 = 150.0;
/// ポップオーバーの最小幅（欄の幅を安定させる）。
const POPOVER_MIN_WIDTH: f32 = 340.0;
/// `.*` が ON のときの補足（D1）。チップ行の「ℹ 正規表現」のホバーとオプションの先頭に出す。
const REGEX_NOTE: &str =
    "ℹ 正規表現モード: 全角半角は常に区別されます。大文字/小文字はオプションで変更できます。";

pub(crate) fn show(ui: &mut Ui, state: &mut AppState) {
    ui.spacing_mut().item_spacing.y = INPUT_ROW_GAP;
    folder_row(ui, state);
    pattern_row(ui, state);
    chip_row(ui, state);
    regex_error_band(ui, state);
}

/// 欄の前のアイコン。ツールチップとアクセシブルな名前は `name`（欄を `labelled_by` で結ぶ先）。
fn icon_label(ui: &mut Ui, icon: &str, name: &'static str) -> egui::Response {
    let resp = ui.label(icon).on_hover_text(name);
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, enabled, name));
    resp
}

fn clear_drilldown_for_folder_change(state: &mut AppState) {
    // D2: フォルダ変更時のドリルダウン自動クリア
    if !state.drilldown_files.is_empty() {
        state.drilldown_files.clear();
        state.search.status_message =
            "フォルダが変更されたためドリルダウンを解除しました".to_string();
    }
}

/// `field` が入力エラーの欄なら、欄の外側に警告色の枠を描く。
fn paint_input_error(ui: &Ui, resp: &egui::Response, state: &AppState, field: InputErrorField) {
    if state.input_error == Some(field) {
        ui.painter().rect_stroke(
            resp.rect,
            2.0,
            egui::Stroke::new(
                1.5,
                crate::theme::input_error_stroke(ui.visuals().dark_mode),
            ),
            egui::StrokeKind::Outside,
        );
    }
}

fn folder_row(ui: &mut Ui, state: &mut AppState) {
    ui.horizontal(|ui| {
        let label = icon_label(ui, "📁", FOLDER_FIELD_LABEL);
        let text_width = (ui.available_width() - FOLDER_ROW_RESERVE).max(120.0);
        let folder_resp = ime_text_field(
            ui,
            &mut state.form.folder_path,
            &mut state.ime_composing,
            &mut state.ime_committed_this_frame,
            text_width,
            "C:\\Documents\\...",
        )
        .labelled_by(label.id);
        if folder_resp.changed() {
            clear_drilldown_for_folder_change(state);
            if state.input_error == Some(InputErrorField::Folder) {
                state.input_error = None;
            }
        }
        paint_input_error(ui, &folder_resp, state, InputErrorField::Folder);
        handle_input_field_enter(ui, &folder_resp, state);
        if ui.button("参照…").clicked()
            && let Some(path) = rfd::FileDialog::new().pick_folder()
        {
            let old = state.form.folder_path.clone();
            state.form.folder_path = path.to_string_lossy().into_owned();
            if old != state.form.folder_path {
                clear_drilldown_for_folder_change(state);
                if state.input_error == Some(InputErrorField::Folder) {
                    state.input_error = None;
                }
            }
        }
        menu(ui, state);
    });
}

/// ☰ メニュー: 保存・読み込みとテーマ。
fn menu(ui: &mut Ui, state: &mut AppState) {
    let menu = ui.menu_button("☰", |ui| {
        let running = state.search.is_running();
        // E4: 絞り込み中は保存する件数をラベルに出す（キャッシュ流用）
        let save_label = if state.result_filename_filter.is_empty() {
            "結果を保存（CSV＋条件）…".to_string()
        } else {
            format!(
                "結果を保存（CSV＋条件、{} 件）…",
                state.cached_filtered_indices.len()
            )
        };
        if ui
            .add_enabled(
                !state.search.results.is_empty() && !running,
                egui::Button::new(save_label),
            )
            .clicked()
        {
            state.save_results_dialog();
        }
        if ui.button(SAVE_CRITERIA_BUTTON).clicked() {
            state.save_session_dialog();
        }
        if ui
            .add_enabled(!running, egui::Button::new("条件を読み込み"))
            .clicked()
        {
            state.load_session_dialog();
        }
        ui.separator();
        egui::global_theme_preference_buttons(ui);
    });
    let enabled = ui.is_enabled();
    menu.response
        .on_hover_text("メニュー")
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, "メニュー"));
}

fn pattern_row(ui: &mut Ui, state: &mut AppState) {
    let is_running = state.search.is_running();
    ui.horizontal(|ui| {
        let label = icon_label(ui, "🔍", PATTERN_FIELD_LABEL);
        let text_width = (ui.available_width() - PATTERN_ROW_RESERVE).max(120.0);
        let pat_resp = ime_text_field(
            ui,
            &mut state.form.search_pattern,
            &mut state.ime_composing,
            &mut state.ime_committed_this_frame,
            text_width,
            "キーワードまたは正規表現（通常は ; で複数指定・OR検索）",
        )
        .labelled_by(label.id)
        .on_hover_text(
            "通常モード: ; 区切りで複数キーワードを指定すると、いずれかを含む箇所がヒットします（OR検索）。\
             文字としての ; は \\; でエスケープできます。\n\
             正規表現モード: ; は区切りではなく正規表現の文字として扱われます。複数語は | で書きます（例: 請求書|見積書）。",
        );
        if pat_resp.changed() && state.input_error == Some(InputErrorField::Pattern) {
            state.input_error = None;
        }
        paint_input_error(ui, &pat_resp, state, InputErrorField::Pattern);
        handle_input_field_enter(ui, &pat_resp, state);

        let regex_resp = ui
            .selectable_label(state.form.use_regex, ".*")
            .on_hover_text("正規表現で検索する（オン/オフ）");
        let (on, enabled) = (state.form.use_regex, ui.is_enabled());
        regex_resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, on, "正規表現")
        });
        if regex_resp.clicked() {
            state.form.use_regex.toggle();
            apply_regex_toggle(&mut state.form);
        }

        // CUD: CUDO推奨の緑(#03AF7A)に統一。P型/D型でも「緑」として識別しやすい
        let (btn_fg, btn_fill) = crate::theme::search_button_colors(ui.visuals().dark_mode);
        let search_btn = ui
            .add_enabled(
                !is_running,
                egui::Button::new(
                    RichText::new(office_grep::search_controller::SEARCH_BUTTON_LABEL)
                        .size(14.0)
                        .color(btn_fg),
                )
                .fill(btn_fill),
            )
            .on_hover_text("Enter キーでも検索を開始できます")
            .on_disabled_hover_text(
                "検索実行中です。中断するには Esc か「キャンセル」を押してください。",
            );
        if search_btn.clicked() {
            state.start_search();
        }
    });
}

/// チップの末尾に付ける「開く」記号。
pub(crate) const CHIP_CARET: &str = "▼";

/// チップの文字列の末尾（▼ の後ろ）に足す空白。ボタンの内側余白は左右同じで、▼ の右側は角丸の曲線に
/// 近いため、右だけ余白を広げて ▼ が枠に接して見えないようにする。
const CHIP_TAIL: &str = " ";

/// チップに描く文字列。「ラベル 値（● 変更あり）▼」＋ 末尾の余白。
fn chip_text(label: &str, s: &ChipState) -> String {
    let mark = if s.modified { " ●" } else { "" };
    format!("{label} {}{mark} {CHIP_CARET}{CHIP_TAIL}", s.summary)
}

/// チップ 1 つ。表示は「ラベル 値 ▼」、変更ありは「●」を足し、色は `theme::chip_colors`。
///
/// アクセシブルな名前は `label`（`CHIP_*` の完全一致）に固定し、要約はツールチップに出す（計画 D16）。
/// 表示文字列のままだと要約で名前が変わり、テストが `label_contains` に頼って
/// 詳細ペインの案内文「…詳細を表示」と二重に一致する。
fn chip(ui: &mut Ui, label: &'static str, s: &ChipState) -> egui::Response {
    let (fg, fill, stroke) = crate::theme::chip_colors(ui.visuals().dark_mode, s.modified);
    let resp = ui
        .add(
            egui::Button::new(RichText::new(chip_text(label, s)).color(fg).small())
                .fill(fill)
                .stroke(egui::Stroke::new(1.0, stroke))
                .corner_radius(11.0),
        )
        .on_hover_text(format!("{label}: {}", s.summary));
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    resp
}

/// チップのポップオーバー。中の操作では閉じず、外側のクリックか Esc で閉じる。
fn popover(resp: &egui::Response, add: impl FnOnce(&mut Ui)) {
    egui::Popup::from_toggle_button_response(resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(POPOVER_MIN_WIDTH);
            add(ui);
        });
}

fn chip_row(ui: &mut Ui, state: &mut AppState) {
    // 要約は 1 フレームに 1 回だけ求める（ポップオーバーの操作は次フレームに反映される）。
    let summary = chip_summary(&state.form);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add_space(CHIP_ROW_INDENT);
        let resp = chip(ui, CHIP_TYPES, &summary.types);
        popover(&resp, |ui| types_popover(ui, state));
        let resp = chip(ui, CHIP_EXCLUDE, &summary.exclude);
        popover(&resp, |ui| exclude_popover(ui, state));
        let resp = chip(ui, CHIP_OPTIONS, &summary.options);
        popover(&resp, |ui| options_popover(ui, state));
        let resp = chip(ui, CHIP_ADVANCED, &summary.advanced);
        popover(&resp, |ui| advanced_popover(ui, state));

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if summary.any_modified() && ui.link(RESET_LABEL).clicked() {
                reset_chip_groups(&mut state.form);
            }
            if state.form.use_regex {
                ui.label(RichText::new("ℹ 正規表現").small().weak())
                    .on_hover_text(REGEX_NOTE);
            }
        });
    });
}

fn regex_error_band(ui: &mut Ui, state: &AppState) {
    if let Some(err) = &state.regex_error {
        let (fg, bg) = crate::theme::regex_error_colors(ui.visuals().dark_mode);
        egui::Frame::NONE
            .fill(bg)
            .inner_margin(egui::Margin::symmetric(6, 3))
            .show(ui, |ui| {
                ui.colored_label(fg, format!("⚠ 正規表現エラー: {err}"));
            });
    }
}

// ─── ポップオーバーの部品 ───

fn on_off(v: bool) -> &'static str {
    if v { "オン" } else { "オフ" }
}

/// 既定から変わった欄の横に出す、weak な「既定: …」。
fn default_note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(format!("既定: {text}")).weak().small());
}

fn text_default_note(ui: &mut Ui, value: &str, default: &str) {
    if text_changed(value, default) {
        default_note(
            ui,
            if default.trim().is_empty() {
                "空"
            } else {
                default
            },
        );
    }
}

/// 真偽値の欄（チェックボックス）。既定から変わっていれば「既定: オン／オフ」を横に出す。
/// `disabled_hover` があれば、無効時の理由をツールチップで示す。
fn check_row(
    ui: &mut Ui,
    value: &mut bool,
    label: &str,
    default: bool,
    enabled: bool,
    hover: Option<&str>,
    disabled_hover: Option<&str>,
) {
    ui.horizontal(|ui| {
        let mut resp = ui.add_enabled(enabled, egui::Checkbox::new(&mut *value, label));
        if let Some(h) = hover {
            resp = resp.on_hover_text(h);
        }
        if let Some(h) = disabled_hover {
            resp.on_disabled_hover_text(h);
        }
        if *value != default {
            default_note(ui, on_off(default));
        }
    });
}

/// ラベル＋欄の縦並び 1 組。欄の左上のラベルの横に既定の注記を出す。
fn labelled_text_field(
    ui: &mut Ui,
    state: &mut AppState,
    label: &str,
    hint: &str,
    pick: impl Fn(&mut FormState) -> &mut String,
    default: &str,
    help: &str,
) {
    let value = pick(&mut state.form).clone();
    let label_resp = ui
        .horizontal(|ui| {
            let l = ui.label(label);
            text_default_note(ui, &value, default);
            l
        })
        .inner;
    let resp = ime_text_field(
        ui,
        pick(&mut state.form),
        &mut state.ime_composing,
        &mut state.ime_committed_this_frame,
        POPOVER_MIN_WIDTH - 20.0,
        hint,
    )
    .labelled_by(label_resp.id);
    handle_input_field_enter(ui, &resp, state);
    ui.label(RichText::new(help).weak().small());
}

fn types_popover(ui: &mut Ui, state: &mut AppState) {
    let d = FormState::default();
    let f = &mut state.form;
    check_row(
        ui,
        &mut f.target_excel,
        "Excel (.xlsx .xlsm .xls .ods)",
        d.target_excel,
        true,
        None,
        None,
    );
    check_row(
        ui,
        &mut f.target_word,
        "Word (.docx .odt)",
        d.target_word,
        true,
        None,
        None,
    );
    check_row(
        ui,
        &mut f.target_powerpoint,
        "PowerPoint (.pptx .ppsx .pptm .odp)",
        d.target_powerpoint,
        true,
        None,
        None,
    );
    check_row(
        ui,
        &mut f.target_pdf,
        "PDF (.pdf)",
        d.target_pdf,
        true,
        None,
        None,
    );
    check_row(
        ui,
        &mut f.target_text,
        "テキスト系 (.txt .csv .md .log … 未知拡張子も自動判定)",
        d.target_text,
        true,
        None,
        None,
    );
    ui.separator();
    check_row(
        ui,
        &mut f.include_subfolders,
        "サブフォルダ",
        d.include_subfolders,
        true,
        None,
        None,
    );
}

fn exclude_popover(ui: &mut Ui, state: &mut AppState) {
    let d = FormState::default();
    labelled_text_field(
        ui,
        state,
        "除外パターン（行）",
        "通常は ; 区切りで複数指定可（正規表現モードは | を使う）",
        |f| &mut f.exclude_pattern,
        &d.exclude_pattern,
        "この語を含む行を結果から除く（通常は ; 区切り。正規表現モードでは ; で区切らず、複数語は | で書く）",
    );
    ui.add_space(6.0);
    labelled_text_field(
        ui,
        state,
        "ファイル除外パターン",
        "通常は ; 区切りで複数指定可（正規表現モードは | を使う）",
        |f| &mut f.file_not_contains,
        &d.file_not_contains,
        "この語を含むファイルを結果から除く（ファイル全体が対象。通常は ; 区切り、正規表現モードでは | を使う）",
    );
}

fn options_popover(ui: &mut Ui, state: &mut AppState) {
    let d = FormState::default();
    let f = &mut state.form;
    let regex = f.use_regex;
    if regex {
        ui.label(RichText::new(REGEX_NOTE).small());
        ui.separator();
    }
    // 正規表現 ON では、この 2 つの既定は true（`apply_regex_toggle`）。
    check_row(
        ui,
        &mut f.case_sensitive,
        "大文字/小文字を区別する",
        regex || d.case_sensitive,
        true,
        None,
        None,
    );
    check_row(
        ui,
        &mut f.skip_strikethrough,
        "取り消し線テキストをスキップ",
        d.skip_strikethrough,
        true,
        None,
        None,
    );
    check_row(
        ui,
        &mut f.distinguish_width,
        "全角半角を区別する",
        regex || d.distinguish_width,
        !regex,
        None,
        Some(
            "正規表現モードでは NFKC 正規化がパターン自体を変換するため、全角半角は常に区別されます（チェック状態に関わらず）。",
        ),
    );
    check_row(
        ui,
        &mut f.exclude_hidden,
        EXCLUDE_HIDDEN_LABEL,
        d.exclude_hidden,
        true,
        Some(
            "Excel/ODS の非表示シート・行・列（.xls は対象外）、PowerPoint/ODP の非表示スライド、Word の隠し文字、ODT の隠しセクション・隠し段落・隠しテキストを検索対象から除外します。",
        ),
        None,
    );
    check_row(
        ui,
        &mut f.pdf_fuzzy_whitespace,
        "PDF: 文字間の空白・改行を無視",
        d.pdf_fuzzy_whitespace,
        !regex,
        Some(
            "PDF は見た目が一続きの語でも、抽出時に空白や改行で分断されることがあります。\
             このオプションは文字間の空白・改行をまたいでマッチします（既定でオン）。\
             逆に「検 索」のように空白を挟んだ箇所にもヒットするため、\
             厳密一致に戻したい場合はオフにしてください。",
        ),
        // 無効時は on_hover_text が表示されない（egui の仕様）。
        // チェックは入ったまま効かない状態こそ説明が要るので専用の文言を出す。
        Some(
            "正規表現モードでは、パターンの解釈をすべて利用者に委ねるため\
             このオプションは適用されません（チェック状態に関わらず無効）。\
             空白を跨ぎたい場合はパターン側に \\s* を書いてください。",
        ),
    );
    check_row(
        ui,
        &mut f.include_formulas,
        "数式・条件付き書式を含める(.xlsx)",
        d.include_formulas,
        true,
        Some(
            ".xlsx/.xlsm のセル数式および条件付き書式ルールの数式テキストを検索対象に含めます。.xls は対象外です。",
        ),
        None,
    );
}

/// 詳細ポップオーバーの、ラベル・欄・既定の注記を 1 行に並べる表の 1 行分。
fn advanced_text_row(
    ui: &mut Ui,
    state: &mut AppState,
    label: &str,
    hint: &str,
    width: f32,
    pick: impl Fn(&mut FormState) -> &mut String,
    default: &str,
) {
    let label_resp = ui.label(label);
    let resp = ime_text_field(
        ui,
        pick(&mut state.form),
        &mut state.ime_composing,
        &mut state.ime_committed_this_frame,
        width,
        hint,
    )
    .labelled_by(label_resp.id);
    handle_input_field_enter(ui, &resp, state);
    let value = pick(&mut state.form).clone();
    text_default_note(ui, &value, default);
    ui.end_row();
}

fn advanced_popover(ui: &mut Ui, state: &mut AppState) {
    let d = FormState::default();
    egui::Grid::new("advanced_grid")
        .num_columns(3)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            advanced_text_row(
                ui,
                state,
                "ファイル名フィルタ",
                "例: report*.xlsx（空=すべて）",
                200.0,
                |f| &mut f.filename_filter,
                &d.filename_filter,
            );
            advanced_text_row(
                ui,
                state,
                "除外ファイル",
                "例: tmp*.xlsx;bk_*（; 区切り）",
                200.0,
                |f| &mut f.exclude_filter,
                &d.exclude_filter,
            );
            advanced_text_row(
                ui,
                state,
                "フォルダ除外",
                "例: backup;archive*;.git（; 区切り）",
                200.0,
                |f| &mut f.exclude_folder_pattern,
                &d.exclude_folder_pattern,
            );

            // 更新日時（範囲）
            ui.label("更新日時");
            ui.horizontal(|ui| {
                let after = text_field(ui, &mut state.form.modified_after_str, 90.0, "YYYY-MM-DD")
                    .on_hover_text(
                        "この日付以降に更新されたファイルのみ対象 (YYYY-MM-DD, 空=制限なし)",
                    );
                handle_input_field_enter(ui, &after, state);
                ui.label("〜");
                let before =
                    text_field(ui, &mut state.form.modified_before_str, 90.0, "YYYY-MM-DD")
                        .on_hover_text(
                            "この日付以前に更新されたファイルのみ対象 (YYYY-MM-DD, 空=制限なし)",
                        );
                handle_input_field_enter(ui, &before, state);
            });
            if text_changed(&state.form.modified_after_str, &d.modified_after_str)
                || text_changed(&state.form.modified_before_str, &d.modified_before_str)
            {
                default_note(ui, "空");
            }
            ui.end_row();

            // サイズ上限
            ui.label("サイズ上限");
            ui.horizontal(|ui| {
                let resp = text_field(ui, &mut state.form.max_file_size_mb_str, 60.0, "0")
                    .on_hover_text("0 = 無制限");
                handle_input_field_enter(ui, &resp, state);
                ui.label("MB").on_hover_text("0 = 無制限");
            });
            text_default_note(
                ui,
                &state.form.max_file_size_mb_str,
                &d.max_file_size_mb_str,
            );
            ui.end_row();

            // タイムアウト
            ui.label("タイムアウト");
            ui.horizontal(|ui| {
                let resp = text_field(
                    ui,
                    &mut state.form.search_timeout_str,
                    60.0,
                    DEFAULT_SEARCH_TIMEOUT,
                );
                handle_input_field_enter(ui, &resp, state);
                ui.label("秒 (0=無制限)");
            });
            text_default_note(ui, &state.form.search_timeout_str, &d.search_timeout_str);
            ui.end_row();

            // 並列スレッド数
            let max_threads = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(8);
            let threads_label = ui
                .label("並列スレッド数")
                .on_hover_text("0 = 自動（CPUコア数の半分）\nNASでは 2〜4 を推奨");
            ui.horizontal(|ui| {
                ui.add(
                    egui::Slider::new(&mut state.form.max_search_threads, 0..=max_threads)
                        .clamping(egui::SliderClamping::Always),
                )
                .labelled_by(threads_label.id);
                ui.label(if state.form.max_search_threads == 0 {
                    "0（自動）".to_string()
                } else {
                    format!("{} スレッド", state.form.max_search_threads)
                });
            });
            if state.form.max_search_threads != d.max_search_threads {
                default_note(ui, "0（自動）");
            }
            ui.end_row();
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{app_harness, default_window, min_window};
    use egui_kittest::kittest::Queryable;

    /// 起動時のステータス文が指すボタンが、画面に実在する（名前の食い違いの再発防止）。
    #[test]
    fn initial_status_points_at_an_existing_search_button() {
        let label = office_grep::search_controller::SEARCH_BUTTON_LABEL;
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        assert!(
            h.query_by_label(label).is_some(),
            "検索ボタン「{label}」が無い"
        );
        let status = &h.state().search.status_message;
        assert!(status.contains(&format!("「{label}」")), "{status}");
    }

    #[test]
    fn chip_popover_stays_open_on_inner_click_and_closes_on_outside_click() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(CHIP_TYPES).click();
        h.run();
        let pdf = h.get_by_label("PDF (.pdf)");
        pdf.click();
        h.run();
        assert!(
            h.query_by_label("PDF (.pdf)").is_some(),
            "中のチェックボックスで閉じてはいけない"
        );
        assert!(!h.state().form.target_pdf);
        // 結果領域の中央（ポップオーバーの外）をクリック
        crate::test_support::click_at(&h, egui::pos2(550.0, 600.0));
        h.run();
        assert!(
            h.query_by_label("PDF (.pdf)").is_none(),
            "外側クリックで閉じる"
        );
    }

    #[test]
    fn reset_link_appears_only_when_a_chip_is_modified() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        assert!(h.query_by_label(RESET_LABEL).is_none());
        h.state_mut().form.target_pdf = false;
        h.state_mut().form.folder_path = "C:\\keep".into();
        h.run();
        h.get_by_label(RESET_LABEL).click();
        h.run();
        assert!(h.state().form.target_pdf);
        assert_eq!(h.state().form.folder_path, "C:\\keep");
        assert!(h.query_by_label(RESET_LABEL).is_none());
    }

    #[test]
    fn exclude_hidden_checkbox_is_bound_to_form_field() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(CHIP_OPTIONS).click();
        h.run();
        assert!(!h.state().form.exclude_hidden, "初期値は OFF のはず");
        h.get_by_label(EXCLUDE_HIDDEN_LABEL).click();
        h.run();
        assert!(h.state().form.exclude_hidden);
    }

    #[test]
    fn input_panel_fits_its_budget_in_the_minimum_window() {
        let mut h = app_harness(min_window(), AppState::default());
        h.run();
        let bottom = h.get_by_label(CHIP_ADVANCED).rect().bottom();
        assert!(
            bottom <= INPUT_PANEL_BUDGET,
            "チップ行の下端 {bottom} > {INPUT_PANEL_BUDGET}"
        );
    }

    /// フォルダ欄・パターン欄・チップ行の間に `INPUT_ROW_GAP` の隙間がある（欄どうしが接して見えない）。
    #[test]
    fn input_rows_are_separated_by_the_row_gap() {
        let mut h = app_harness(min_window(), AppState::default());
        h.run();
        let folder = h.get_by_label(FOLDER_FIELD_LABEL).rect();
        let pattern = h.get_by_label(PATTERN_FIELD_LABEL).rect();
        let chip = h.get_by_label(CHIP_TYPES).rect();
        for (name, upper, lower) in [
            ("フォルダ欄とパターン欄", folder, pattern),
            ("パターン欄とチップ行", pattern, chip),
        ] {
            let gap = lower.top() - upper.bottom();
            assert!(
                gap >= INPUT_ROW_GAP - 0.5,
                "{name}の隙間 {gap} < {INPUT_ROW_GAP}"
            );
        }
    }

    #[test]
    fn input_panel_height_does_not_depend_on_window_height() {
        // チップは上から詰めて描かれ、パネルが伸びても動かない。パネルより下の最初の要素
        // （空状態の案内文）の上端を比べる。
        let below = |size: egui::Vec2| {
            let mut h = app_harness(size, AppState::default());
            h.run();
            h.get_by_label(&crate::results_view::empty_state_guide())
                .rect()
                .top()
        };
        assert_eq!(
            below(min_window()),
            below(egui::vec2(min_window().x, 720.0))
        );
    }

    /// チップの ▼ の字形の右端と枠の右端の余白が、最初の字形の左端と枠の左端の余白以上で 4px 以上。
    /// 余白は設定値でなく描画結果から求める: 枠の幅 − 同じフォントで並べた文字列の幅 = 左右の内側余白の合計
    /// （左右同じ）。そこに、字形の実寸（描画矩形の位置と送り幅）の差を足す。
    #[test]
    fn chip_caret_keeps_a_margin_from_the_right_edge() {
        let mut modified = AppState::default();
        modified.form.exclude_pattern = "x".into();
        modified.form.target_pdf = false;
        modified.form.skip_strikethrough = true;
        modified.form.max_search_threads = 2;
        for (name, state) in [("既定", AppState::default()), ("変更あり", modified)] {
            let mut h = app_harness(default_window(), state);
            h.run();
            let summary = chip_summary(&h.state().form);
            let chips = [
                (CHIP_TYPES, &summary.types),
                (CHIP_EXCLUDE, &summary.exclude),
                (CHIP_OPTIONS, &summary.options),
                (CHIP_ADVANCED, &summary.advanced),
            ];
            let mut any_modified = false;
            for (label, s) in chips {
                any_modified |= s.modified;
                let text = chip_text(label, s);
                let font = h.ctx.global_style().text_styles[&egui::TextStyle::Small].clone();
                let galley = h
                    .ctx
                    .fonts_mut(|f| f.layout_no_wrap(text, font, egui::Color32::BLACK));
                let glyphs = &galley.rows[0].glyphs;
                let first = &glyphs[0];
                let last = glyphs.iter().rfind(|g| g.chr == '▼').unwrap();
                let chip_width = h.get_by_label(label).rect().width();
                let pad = (chip_width - galley.size().x) / 2.0;
                let left = pad + first.pos.x + first.uv_rect.offset.x;
                let last_ink_right = last.pos.x + last.uv_rect.offset.x + last.uv_rect.size.x;
                let right = pad + (galley.size().x - last_ink_right);
                assert!(
                    right >= 4.0 && right >= left,
                    "{name} {label}: ▼ の右余白 {right} が 4px 未満か左余白 {left} より小さい"
                );
            }
            assert_eq!(any_modified, name == "変更あり", "変更あり（●）も測る");
        }
    }

    #[test]
    fn chip_row_fits_the_minimum_width_with_every_extra_shown() {
        let mut state = AppState::default();
        state.form.use_regex = true;
        apply_regex_toggle(&mut state.form);
        state.form.target_pdf = false;
        state.form.exclude_pattern = "x".into();
        state.form.skip_strikethrough = true;
        state.form.max_search_threads = 2;
        let mut h = app_harness(min_window(), state);
        h.run();
        let chip_right = h.get_by_label(CHIP_ADVANCED).rect().right();
        let note = h.get_by_label_contains("ℹ 正規表現").rect();
        let reset = h.get_by_label(RESET_LABEL).rect();
        // 右寄せ部品（「ℹ 正規表現」が最も左）とチップが重ならない。
        assert!(
            chip_right <= note.left(),
            "詳細チップの右端 {chip_right} が右寄せ部品の左端 {} に食い込む",
            note.left()
        );
        // 右寄せ部品がウィンドウ内に収まる。
        assert!(
            note.left() >= 0.0 && reset.right() <= min_window().x,
            "右寄せ部品がウィンドウからはみ出す（既定に戻す右端 {}）",
            reset.right()
        );
    }

    #[test]
    fn regex_toggle_flips_use_regex_and_applies_the_regex_defaults() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        assert!(!h.state().form.use_regex);
        h.get_by_label("正規表現").click();
        h.run();
        assert!(h.state().form.use_regex);
        assert!(
            h.state().form.case_sensitive,
            "ON で apply_regex_toggle が効く"
        );
        assert!(
            h.query_by_label_contains("ℹ 正規表現").is_some(),
            "ON の間はチップ行に補足を出す（D1）"
        );
        h.get_by_label("正規表現").click();
        h.run();
        assert!(!h.state().form.use_regex);
        assert!(!h.state().form.case_sensitive);
    }

    #[test]
    fn menu_button_is_named_and_holds_the_save_criteria_item() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        assert!(h.query_by_label(SAVE_CRITERIA_BUTTON).is_none());
        h.get_by_label("メニュー").click();
        h.run();
        assert!(h.query_by_label(SAVE_CRITERIA_BUTTON).is_some());
        assert!(h.query_by_label("条件を読み込み").is_some());
        assert!(
            h.query_by_label("結果を保存（CSV＋条件）…").is_some(),
            "絞り込みなしの保存項目の名前"
        );
    }

    #[test]
    fn popover_shows_the_default_next_to_a_changed_field() {
        let mut state = AppState::default();
        state.form.search_timeout_str = "30".into();
        let mut h = app_harness(default_window(), state);
        h.run();
        h.get_by_label(CHIP_ADVANCED).click();
        h.run();
        assert!(h.query_by_label("既定: 60").is_some());
    }

    /// `chip` のポップオーバーを開き、既定が空の欄 `field` に 1 文字目を打って「既定: 空」が出ても、
    /// 欄のフォーカスが外れない（2 文字目が入る）ことを確かめる。`value` は欄に結んだフォームの値。
    fn assert_field_keeps_focus_while_the_default_note_appears(
        chip: &str,
        field: &str,
        value: fn(&AppState) -> &str,
    ) {
        let role = egui::accesskit::Role::TextInput;
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(chip).click();
        h.run();
        assert!(
            h.query_by_label("既定: 空").is_none(),
            "前提: 既定のままなら注記は無い（{field}）"
        );
        h.get_by_role_and_label(role, field).focus();
        h.run();
        h.get_by_role_and_label(role, field).type_text("a");
        h.run();
        assert!(
            h.query_by_label("既定: 空").is_some(),
            "前提: 1 文字目で注記が出ている（{field}）"
        );
        assert!(
            h.get_by_role_and_label(role, field).is_focused(),
            "注記が出たときに欄のフォーカスが外れた（{field}）"
        );
        h.get_by_role_and_label(role, field).type_text("b");
        h.run();
        assert_eq!(
            value(h.state()),
            "ab",
            "注記が出たときにフォーカスが外れ、2 文字目が入らない（{field}）"
        );
    }

    /// 除外の欄。注記は欄の前に出るが、`ui.horizontal` の子 Ui の中なので親の自動 id を進めない。
    /// 注記を子 Ui の外へ出すと、欄の自動 id がずれてこのテストが落ちる。
    #[test]
    fn exclude_field_keeps_focus_while_the_default_note_appears() {
        assert_field_keeps_focus_while_the_default_note_appears(
            CHIP_EXCLUDE,
            "除外パターン（行）",
            |s| &s.form.exclude_pattern,
        );
    }

    /// 詳細の Grid の欄。注記は同じ Grid の Ui で欄の後ろに出るので、欄自身の自動 id は動かない。
    /// 注記を欄の前へ移すと、欄の自動 id がずれてこのテストが落ちる。
    #[test]
    fn advanced_field_keeps_focus_while_the_default_note_appears() {
        assert_field_keeps_focus_while_the_default_note_appears(
            CHIP_ADVANCED,
            "ファイル名フィルタ",
            |s| &s.form.filename_filter,
        );
    }

    /// 詳細ポップオーバーの更新日時の「以降」の欄。欄に名前が無いので、「更新日時」のラベルと同じ行の
    /// 入力欄のうち一番左のものを取る（プレースホルダーは値が入ると取れなくなるので使わない）。
    fn modified_after_field<'a>(
        h: &'a egui_kittest::Harness<'static, AppState>,
    ) -> egui_kittest::Node<'a> {
        let row = h.get_by_label("更新日時").rect();
        h.query_all_by(|n| n.role() == egui::accesskit::Role::TextInput)
            .filter(|n| (n.rect().center().y - row.center().y).abs() < row.height())
            .min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
            .expect("更新日時の欄がある")
    }

    /// 更新日時の欄に 1 文字目を打って「既定: 空」が出ても、欄のフォーカスは外れない（2 文字目が入る）。
    /// 注記は Grid の同じ Ui で 2 つの欄（横並びの子 Ui）の後ろに出るので、欄の自動 id は動かない。
    /// 注記を欄の前へ移すと、欄の自動 id がずれてこのテストが落ちる。
    #[test]
    fn modified_date_field_keeps_focus_while_the_default_note_appears() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(CHIP_ADVANCED).click();
        h.run();
        assert!(
            h.query_by_label("既定: 空").is_none(),
            "前提: 既定のままなら注記は無い"
        );
        modified_after_field(&h).focus();
        h.run();
        modified_after_field(&h).type_text("2");
        h.run();
        assert!(
            h.query_by_label("既定: 空").is_some(),
            "前提: 1 文字目で注記が出ている"
        );
        assert!(
            modified_after_field(&h).is_focused(),
            "注記が出たときに更新日時の欄のフォーカスが外れた"
        );
        modified_after_field(&h).type_text("0");
        h.run();
        assert_eq!(
            h.state().form.modified_after_str,
            "20",
            "注記が出たときにフォーカスが外れ、2 文字目が入らない"
        );
    }

    /// 詳細ポップオーバーの更新日時の「以前」の欄。「以降」と同じ行の入力欄のうち一番右のものを取る。
    fn modified_before_field<'a>(
        h: &'a egui_kittest::Harness<'static, AppState>,
    ) -> egui_kittest::Node<'a> {
        let row = h.get_by_label("更新日時").rect();
        h.query_all_by(|n| n.role() == egui::accesskit::Role::TextInput)
            .filter(|n| (n.rect().center().y - row.center().y).abs() < row.height())
            .max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
            .expect("更新日時の「以前」の欄がある")
    }

    /// 更新日時の「以前」の欄に 1 文字目を打って「既定: 空」が出ても、欄のフォーカスは外れない。
    /// 注記は Grid の同じ Ui で 2 つの欄（横並びの子 Ui）の後ろに出るので、欄の自動 id は動かない。
    /// 注記を 2 つの欄の間（横並びの中で「以前」の欄の前）へ移すと、「以前」の欄の自動 id がずれて
    /// このテストが落ちる（「以降」の欄のテストでは検出できない）。
    #[test]
    fn modified_before_field_keeps_focus_while_the_default_note_appears() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(CHIP_ADVANCED).click();
        h.run();
        assert!(
            h.query_by_label("既定: 空").is_none(),
            "前提: 既定のままなら注記は無い"
        );
        modified_before_field(&h).focus();
        h.run();
        modified_before_field(&h).type_text("2");
        h.run();
        // `query_by_label` にしない: 注記を欄の間へ移す崩し方では「既定: 空」のノードが 2 つ見え、
        // `query_by_label` が panic して下の狙いのアサーションに届かなかった（崩して確かめたときの実測）。
        // 「以前」の欄を取り違えていないことは、最後の値の比較が確かめる。
        assert!(
            h.query_all_by_label("既定: 空").next().is_some(),
            "前提: 1 文字目で注記が出ている"
        );
        assert!(
            modified_before_field(&h).is_focused(),
            "注記が出たときに更新日時の「以前」の欄のフォーカスが外れた"
        );
        modified_before_field(&h).type_text("0");
        h.run();
        assert_eq!(
            h.state().form.modified_before_str,
            "20",
            "注記が出たときにフォーカスが外れ、2 文字目が入らない（以前）"
        );
    }

    /// `chip` のポップオーバーのチェックボックス `label` にフォーカスし、Space で切り替えて
    /// 「既定: …」が出ても、フォーカスが外れず、もう一度 Space で値が元に戻ることを確かめる。
    /// `value` は結んだフォームの値、`note` は期待する注記（既定の表示）。
    fn assert_checkbox_keeps_focus_while_the_default_note_appears(
        chip: &str,
        label: &str,
        value: fn(&AppState) -> bool,
        note: &str,
    ) {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(chip).click();
        h.run();
        let initial = value(h.state());
        assert!(
            h.query_by_label(note).is_none(),
            "前提: 既定のままなら注記は無い（{label}）"
        );
        h.get_by_label(label).focus();
        h.run();
        assert!(
            h.get_by_label(label).is_focused(),
            "前提: フォーカスを与えた（{label}）"
        );
        h.key_press(egui::Key::Space);
        h.run();
        assert_eq!(
            value(h.state()),
            !initial,
            "前提: Space で値が切り替わった（{label}）"
        );
        assert!(
            h.query_by_label(note).is_some(),
            "前提: 切り替えで注記が出ている（{label}）"
        );
        assert!(
            h.get_by_label(label).is_focused(),
            "注記が出たときにチェックボックスのフォーカスが外れた（{label}）"
        );
        h.key_press(egui::Key::Space);
        h.run();
        assert_eq!(
            value(h.state()),
            initial,
            "注記が出たときにフォーカスが外れ、2 回目の切り替えが効かない（{label}）"
        );
    }

    /// 種別ポップオーバーの「PDF (.pdf)」（既定オン）。注記は `check_row` の横並びの中で
    /// チェックボックスの後ろに出る。注記をチェックボックスの前へ出すと、自動 id がずれて落ちる。
    #[test]
    fn type_checkbox_keeps_focus_while_the_default_note_appears() {
        assert_checkbox_keeps_focus_while_the_default_note_appears(
            CHIP_TYPES,
            "PDF (.pdf)",
            |s| s.form.target_pdf,
            "既定: オン",
        );
    }

    /// オプションポップオーバーの「取り消し線テキストをスキップ」（既定オフ）。上と同じ構造を守る。
    #[test]
    fn option_checkbox_keeps_focus_while_the_default_note_appears() {
        assert_checkbox_keeps_focus_while_the_default_note_appears(
            CHIP_OPTIONS,
            "取り消し線テキストをスキップ",
            |s| s.form.skip_strikethrough,
            "既定: オフ",
        );
    }

    /// 詳細ポップオーバーの並列スレッド数のスライダー。名前が無いので、スライダーのロールで取る
    /// （詳細の中のスライダーはこれ 1 つ）。矢印キーで 0 → 1 にして「既定: 0（自動）」が出ても、
    /// フォーカスが外れず、もう一度（← で 0 へ）動かせる。注記をスライダーの前へ出すと、自動 id がずれて落ちる。
    #[test]
    fn thread_slider_keeps_focus_while_the_default_note_appears() {
        let role = egui::accesskit::Role::Slider;
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(CHIP_ADVANCED).click();
        h.run();
        assert_eq!(h.state().form.max_search_threads, 0, "前提: 既定は 0");
        assert!(
            h.query_by_label("既定: 0（自動）").is_none(),
            "前提: 既定のままなら注記は無い"
        );
        h.get_by_role(role).focus();
        h.run();
        assert!(h.get_by_role(role).is_focused(), "前提: フォーカスを与えた");
        h.key_press(egui::Key::ArrowRight);
        h.run();
        assert_eq!(
            h.state().form.max_search_threads,
            1,
            "前提: 矢印キーで 0 → 1 になった"
        );
        assert!(
            h.query_by_label("既定: 0（自動）").is_some(),
            "前提: 0 → 1 で注記が出ている"
        );
        assert!(
            h.get_by_role(role).is_focused(),
            "注記が出たときにスライダーのフォーカスが外れた"
        );
        // 2 回目は ← で 1 → 0 に戻す（上限は論理 CPU 数なので、→ で 2 にするとコア 1 の環境で届かない）。
        h.key_press(egui::Key::ArrowLeft);
        h.run();
        assert_eq!(
            h.state().form.max_search_threads,
            0,
            "注記が出たときにフォーカスが外れ、もう一度動かせない"
        );
    }

    /// 入力エラーのある欄 `field` に 1 文字目を打ってエラーが消えても、欄のフォーカスが外れない
    /// （2 文字目が入る）ことを確かめる。エラーの印は欄の枠を描くだけで部品を置かないので、
    /// 欄の自動 id は動かない。欄の前にエラーの部品を出すと、エラーが消えたフレームで id がずれて落ちる。
    fn assert_field_keeps_focus_while_the_input_error_clears(
        field: &str,
        error: InputErrorField,
        value: fn(&AppState) -> &str,
    ) {
        let role = egui::accesskit::Role::TextInput;
        let mut state = AppState::default();
        state.input_error = Some(error);
        let mut h = app_harness(default_window(), state);
        h.run();
        h.get_by_role_and_label(role, field).focus();
        h.run();
        assert_eq!(
            h.state().input_error,
            Some(error),
            "前提: フォーカスしただけではエラーは消えない（{field}）"
        );
        h.get_by_role_and_label(role, field).type_text("a");
        h.run();
        assert_eq!(
            h.state().input_error,
            None,
            "前提: 1 文字目でエラーが消えている（{field}）"
        );
        assert!(
            h.get_by_role_and_label(role, field).is_focused(),
            "エラーが消えたときに欄のフォーカスが外れた（{field}）"
        );
        h.get_by_role_and_label(role, field).type_text("b");
        h.run();
        assert_eq!(
            value(h.state()),
            "ab",
            "エラーが消えたときにフォーカスが外れ、2 文字目が入らない（{field}）"
        );
    }

    #[test]
    fn pattern_field_keeps_focus_while_the_input_error_clears() {
        assert_field_keeps_focus_while_the_input_error_clears(
            PATTERN_FIELD_LABEL,
            InputErrorField::Pattern,
            |s| &s.form.search_pattern,
        );
    }

    #[test]
    fn folder_field_keeps_focus_while_the_input_error_clears() {
        assert_field_keeps_focus_while_the_input_error_clears(
            FOLDER_FIELD_LABEL,
            InputErrorField::Folder,
            |s| &s.form.folder_path,
        );
    }

    #[test]
    fn regex_error_band_is_shown_under_the_chip_row() {
        let mut state = AppState::default();
        state.regex_error = Some("bad".into());
        let mut h = app_harness(default_window(), state);
        h.run();
        let band = h.get_by_label_contains("正規表現エラー").rect().top();
        let chips = h.get_by_label(CHIP_ADVANCED).rect().bottom();
        assert!(band >= chips, "帯 {band} はチップ行の下端 {chips} より下");
    }

    // ─── IME 制御の回帰テスト（kittest 導入前の 2026-04-06 の修正 4 件を守る） ───

    fn ime_preedit(text: &str) -> egui::Event {
        egui::Event::Ime(egui::ImeEvent::Preedit {
            text: text.to_owned(),
            active_range_chars: None,
        })
    }

    fn ime_commit(text: &str) -> egui::Event {
        egui::Event::Ime(egui::ImeEvent::Commit(text.to_owned()))
    }

    /// `Commit` と Enter（押下・解放）を **同じフレーム** に流す。
    /// `Harness::event` は積んだイベントを 1 件ごとに 1 フレームへ分けるため、
    /// 本番で起きる「同フレーム着」を再現するには `input_mut()` に直接積んで 1 回だけ進める。
    fn commit_and_enter_in_one_frame(h: &mut egui_kittest::Harness<'static, AppState>) {
        let enter = |pressed| egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let events = &mut h.input_mut().events;
        events.push(ime_commit("日本"));
        events.push(enter(true));
        events.push(enter(false));
        h.step();
    }

    /// 詳細ポップオーバーを開いた状態のハーネス（IME テスト用）。
    fn harness_with_advanced_open() -> egui_kittest::Harness<'static, AppState> {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(CHIP_ADVANCED).click();
        h.run();
        h
    }

    /// 変換中（Preedit が非空）の Tab ではフォーカスが検索語欄から移らない。
    /// `ime_text_field_inner` の `.lock_focus(*ime_composing)` を守る。
    /// 変換中 Tab 保護の後継（当時の `ctx.input_mut` 方式は 2026-04-08 に lock_focus 方式へ置換）。
    #[test]
    fn tab_while_ime_composing_keeps_focus_in_the_pattern_field() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run();
        h.event(ime_preedit("にほん"));
        h.run();
        assert!(
            h.state().ime_composing,
            "前提: Preedit が kittest 経由で ime_composing に届いている"
        );
        assert!(h.get_by_label(PATTERN_FIELD_LABEL).is_focused());
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(
            h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "変換中の Tab でフォーカスが検索語欄から移った"
        );
    }

    /// 確定（Commit）と同じフレームの Enter では検索を起動せず、フォーカスも欄に残す。
    /// `handle_input_field_enter` の `ime_committed_this_frame` 分岐を守る（当初から存在）。
    /// 対照（IME なしの Enter で起動する）は app.rs の `enter_in_pattern_field_starts_search_when_idle`。
    /// 同じ分岐の `left_by_click`（旧実装の後継）は、下の「クリックと確定が近いフレームで重なる」8 件が守る。
    #[test]
    fn enter_in_the_same_frame_as_ime_commit_does_not_start_a_search() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run();
        h.event(ime_preedit("にほん"));
        h.run();
        commit_and_enter_in_one_frame(&mut h);
        h.run();
        assert!(
            !h.state().search.status_message.starts_with('⚠'),
            "確定と同フレームの Enter で検索が起動した: {:?}",
            h.state().search.status_message
        );
        assert!(
            h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "確定と同フレームの Enter で検索語欄のフォーカスが外れた"
        );
    }

    /// 検索語欄で変換中にし、ポインタを欄の外（画面下の余白）へ動かしたハーネスと、その位置。
    /// IME 確定とマウスで欄を離れる操作が近いフレームで重なる場合のテスト用。
    fn composing_in_pattern_field_with_pointer_outside()
    -> (egui_kittest::Harness<'static, AppState>, egui::Pos2) {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run();
        h.event(ime_preedit("にほん"));
        h.run();
        let size = default_window();
        let pos = egui::pos2(size.x / 2.0, size.y - 4.0);
        h.event(egui::Event::PointerMoved(pos));
        h.run();
        (h, pos)
    }

    fn primary_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }

    /// `events` を **1 フレーム** に積んで進める（`Harness::event` は 1 件ごとにフレームを分けるため）。
    fn step_with(h: &mut egui_kittest::Harness<'static, AppState>, events: Vec<egui::Event>) {
        h.input_mut().events.extend(events);
        h.step();
    }

    /// 確定と同じフレームに、欄の外での押下と解放が両方入ったら、フォーカスを戻さない。
    /// egui 0.36 の既定 `SurrenderFocusOn::Clicks` では欄がフォーカスを手放すのは **解放**（click 成立）の
    /// フレームなので、押下だけを確定と同じフレームに積んでも分岐に届かない。押下と解放を 1 フレームに積む。
    #[test]
    fn click_outside_in_the_same_frame_as_ime_commit_releases_focus() {
        let (mut h, pos) = composing_in_pattern_field_with_pointer_outside();
        step_with(
            &mut h,
            vec![
                ime_commit("日本"),
                primary_button(pos, true),
                primary_button(pos, false),
            ],
        );
        h.run();
        assert!(
            !h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "確定と同フレームに欄の外をクリックしたのに、検索語欄へフォーカスが戻った"
        );
    }

    /// 押下が前のフレーム、解放が確定と同じフレームでも、フォーカスを戻さない（実機で普通に起きる並び）。
    /// 欄がフォーカスを手放すのは解放のフレームなので、押下の有無では判定できない。
    #[test]
    fn release_outside_in_the_same_frame_as_ime_commit_releases_focus() {
        let (mut h, pos) = composing_in_pattern_field_with_pointer_outside();
        step_with(&mut h, vec![primary_button(pos, true)]);
        step_with(&mut h, vec![ime_commit("日本"), primary_button(pos, false)]);
        h.run();
        assert!(
            !h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "押下の次フレームで解放と確定が重なり、検索語欄へフォーカスが戻った"
        );
    }

    /// クリックで欄を離れた次のフレームに確定が届いても、フォーカスを戻さない。
    /// `lost_focus()` は失った次のフレームまで真のままなので（egui 0.36 の 2 フレーム窓）、
    /// 確定と同じフレームのクリックだけを見ると、ここで欄へ引き戻してしまう。
    #[test]
    fn ime_commit_in_the_frame_after_clicking_outside_does_not_restore_focus() {
        let (mut h, pos) = composing_in_pattern_field_with_pointer_outside();
        step_with(
            &mut h,
            vec![primary_button(pos, true), primary_button(pos, false)],
        );
        assert!(
            !h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "前提: クリックしたフレームで検索語欄はフォーカスを失う"
        );
        step_with(&mut h, vec![ime_commit("日本")]);
        h.run();
        assert!(
            !h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "クリックの次フレームに届いた確定で、検索語欄へフォーカスが戻った"
        );
    }

    /// 押下・解放・確定が 1 フレームずつずれて届いても、フォーカスを戻さない。
    /// 欄がフォーカスを失うのは解放のフレームなので、記録するのは押下でなく解放（クリック成立）。
    /// 押下を記録すると、確定のフレームから見て 2 つ前になり、`lost_focus()` の窓から外れる。
    #[test]
    fn ime_commit_in_the_frame_after_a_slow_click_outside_does_not_restore_focus() {
        let (mut h, pos) = composing_in_pattern_field_with_pointer_outside();
        step_with(&mut h, vec![primary_button(pos, true)]);
        step_with(&mut h, vec![primary_button(pos, false)]);
        step_with(&mut h, vec![ime_commit("日本")]);
        h.run();
        assert!(
            !h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "押下・解放の次フレームに届いた確定で、検索語欄へフォーカスが戻った"
        );
    }

    /// フォルダ欄から検索語欄へクリックで移った次のフレームに、検索語欄で確定と Enter が同時に届いても
    /// 検索を起動せず、検索語欄にフォーカスを残す。「クリックで離れた」記録はフォルダ欄のもので、
    /// Enter で離れた検索語欄のものではない。フォルダ欄もこのフレームは `lost_focus()` が真のままなので、
    /// 引き戻さないだけでなく Enter でも検索しない。
    #[test]
    fn enter_with_ime_commit_after_clicking_from_another_field_does_not_start_a_search() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(FOLDER_FIELD_LABEL).focus();
        h.run();
        let pos = h.get_by_label(PATTERN_FIELD_LABEL).rect().center();
        h.event(egui::Event::PointerMoved(pos));
        h.run();
        step_with(
            &mut h,
            vec![primary_button(pos, true), primary_button(pos, false)],
        );
        assert!(
            h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "前提: クリックで検索語欄へ移る"
        );
        commit_and_enter_in_one_frame(&mut h);
        h.run();
        assert!(
            !h.state().search.status_message.starts_with('⚠'),
            "別の欄から移った次フレームの、確定と同フレームの Enter で検索が起動した: {:?}",
            h.state().search.status_message
        );
        assert!(
            h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "別の欄から移った次フレームの、確定と同フレームの Enter で検索語欄のフォーカスが外れた"
        );
    }

    /// 変換中にフォルダ欄を **押下** したフレームに確定が届いても、検索語欄へフォーカスを戻さない。
    /// クリック先がテキスト欄だと、フォーカスは解放を待たず押下のフレームで移るので、
    /// `field_left_by_click_*` には記録されない。それでも戻らないのは、先に描かれるフォルダ欄の
    /// `gained_focus()` が `ime_committed_this_frame` を false に戻すから（`widgets.rs` の `ime_text_field_inner`）。
    #[test]
    fn pressing_another_field_in_the_same_frame_as_ime_commit_does_not_restore_focus() {
        let (mut h, _) = composing_in_pattern_field_with_pointer_outside();
        let pos = h.get_by_label(FOLDER_FIELD_LABEL).rect().center();
        h.event(egui::Event::PointerMoved(pos));
        h.run();
        step_with(&mut h, vec![ime_commit("日本"), primary_button(pos, true)]);
        h.run();
        assert!(
            !h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "フォルダ欄を押下したフレームの確定で、検索語欄へフォーカスが戻った"
        );
        assert!(h.get_by_label(FOLDER_FIELD_LABEL).is_focused());
    }

    /// 日付「以前」で変換中に、先に描かれる日付「以後」を **押下** したフレームに確定が届いても、
    /// 「以前」へフォーカスを戻さない。どちらも `text_field` で、`gained_focus()` で確定フラグを戻さないので、
    /// 押下のフレームで離れたことも「クリックで離れた」と記録する必要がある。
    #[test]
    fn pressing_an_earlier_drawn_text_field_in_the_same_frame_as_ime_commit_does_not_restore_focus()
    {
        let mut h = harness_with_advanced_open();
        modified_before_field(&h).focus();
        h.run();
        assert!(
            modified_before_field(&h).is_focused(),
            "前提: 「以前」にフォーカス"
        );
        h.event(ime_preedit("にほん"));
        h.run();
        let pos = modified_after_field(&h).rect().center();
        h.event(egui::Event::PointerMoved(pos));
        h.run();
        step_with(&mut h, vec![ime_commit("日本"), primary_button(pos, true)]);
        h.run();
        assert!(
            !modified_before_field(&h).is_focused(),
            "「以後」を押下したフレームの確定で、「以前」へフォーカスが戻った"
        );
    }

    /// 変換中に検索語欄 **自身** をクリックした次のフレームでも、確定と同フレームの Enter で検索を起動しない。
    /// 欄の中のクリックではフォーカスは外れないので、「クリックで欄を離れた」と数えてはならない。
    /// 数えると、Enter による `lost_focus()` を「マウスで離れた」と取り違え、検索まで進んでしまう
    /// （直近 2 フレームのクリック有無だけで判定していた版で実際に起きた）。
    #[test]
    fn enter_with_ime_commit_after_clicking_inside_the_field_does_not_start_a_search() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run();
        h.event(ime_preedit("にほん"));
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).click();
        h.step();
        assert!(
            h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "前提: 欄の中のクリックではフォーカスは外れない"
        );
        commit_and_enter_in_one_frame(&mut h);
        h.run();
        assert!(
            !h.state().search.status_message.starts_with('⚠'),
            "欄の中をクリックした次フレームの、確定と同フレームの Enter で検索が起動した: {:?}",
            h.state().search.status_message
        );
        assert!(
            h.get_by_label(PATTERN_FIELD_LABEL).is_focused(),
            "欄の中をクリックした次フレームの、確定と同フレームの Enter で検索語欄のフォーカスが外れた"
        );
    }

    /// Commit も Disabled も来ない IME でも、別の欄へフォーカスが移れば `ime_composing` の残留は解け、
    /// その欄で Tab が効く（次の部品へ進める）。`gained_focus()` での解除を守る。
    #[test]
    fn stale_ime_composing_is_cleared_when_another_field_gains_focus() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run();
        h.event(ime_preedit("にほん"));
        h.run();
        assert!(
            h.state().ime_composing,
            "前提: 変換中のまま Commit / Disabled が来ない"
        );
        h.get_by_label(FOLDER_FIELD_LABEL).focus();
        h.run();
        assert!(h.get_by_label(FOLDER_FIELD_LABEL).is_focused());
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(
            !h.get_by_label(FOLDER_FIELD_LABEL).is_focused(),
            "ime_composing が残留し、フォルダ欄で Tab が効かない"
        );
    }

    /// 詳細ポップオーバーの欄（ファイル名フィルタ）でも、確定と同フレームの Enter で検索は起動しない。
    /// `advanced_text_row` の `handle_input_field_enter` を守る（詳細設定の欄への接続）。対照は `enter_in_an_advanced_field_starts_a_search_without_ime`。
    #[test]
    fn enter_in_the_same_frame_as_ime_commit_in_an_advanced_field_does_not_start_a_search() {
        let role = egui::accesskit::Role::TextInput;
        let mut h = harness_with_advanced_open();
        h.get_by_role_and_label(role, "ファイル名フィルタ").focus();
        h.run();
        h.event(ime_preedit("にほん"));
        h.run();
        commit_and_enter_in_one_frame(&mut h);
        h.run();
        assert!(
            !h.state().search.status_message.starts_with('⚠'),
            "詳細の欄で、確定と同フレームの Enter が検索を起動した: {:?}",
            h.state().search.status_message
        );
    }

    /// 確定したフレームの次のフレーム以降の Enter では、検索が起動する。
    /// フレーム先頭の `ime_committed_this_frame = false` のリセットを守る（当初から存在）。
    /// 消すと、一度確定した後は Enter のたびにフォーカスを戻す分岐に入り、検索が二度と起動しない。
    #[test]
    fn enter_in_a_later_frame_than_ime_commit_starts_a_search() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run();
        h.event(ime_preedit("にほん"));
        h.run();
        h.event(ime_commit("日本"));
        h.run();
        assert!(
            !h.state().search.status_message.starts_with('⚠'),
            "前提: Commit だけでは検索は起動しない"
        );
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(
            h.state().search.status_message.starts_with('⚠'),
            "確定の次フレーム以降の Enter で検索が起動しない: {:?}",
            h.state().search.status_message
        );
    }

    /// `enter_in_the_same_frame_as_ime_commit_in_an_advanced_field_does_not_start_a_search` の対照:
    /// 同じ欄で IME なしの Enter なら検索が起動する。
    /// これが無いと、その欄では Enter がそもそも何もしない場合も上のテストが通ってしまう。
    #[test]
    fn enter_in_an_advanced_field_starts_a_search_without_ime() {
        let role = egui::accesskit::Role::TextInput;
        let mut h = harness_with_advanced_open();
        h.get_by_role_and_label(role, "ファイル名フィルタ").focus();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(h.state().search.status_message.starts_with('⚠'));
    }

    // ─── 入力エラー後のフォーカス ───

    /// フォーカスのある欄へ文字を送る。`Node::type_text` は欄をフォーカスし直してから打つので、
    /// フォーカスが残っていることの確認には使えない。
    fn type_into_focused(h: &mut egui_kittest::Harness<'static, AppState>, text: &str) {
        h.event(egui::Event::Text(text.to_owned()));
        h.run();
    }

    /// 検索を始められる入力がそろった状態（フォルダは空の一時フォルダ）。
    fn state_ready_to_search(dir: &tempfile::TempDir) -> AppState {
        let mut state = AppState::default();
        state.form.folder_path = dir.path().to_string_lossy().into_owned();
        state.form.search_pattern = "hit".to_owned();
        state
    }

    fn press_enter_in(h: &mut egui_kittest::Harness<'static, AppState>, label: &str) {
        let role = egui::accesskit::Role::TextInput;
        h.get_by_role_and_label(role, label).focus();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(
            h.state().search.status_message.starts_with('⚠') || h.state().regex_error.is_some(),
            "前提: Enter で入力エラーになる（{}）",
            h.state().search.status_message
        );
        assert!(
            h.get_by_role_and_label(role, label).is_focused(),
            "入力エラーの後、Enter を押した欄（{label}）からフォーカスが外れた"
        );
    }

    #[test]
    fn enter_with_an_empty_pattern_keeps_focus_in_the_pattern_field() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_ready_to_search(&dir);
        state.form.search_pattern.clear();
        let mut h = app_harness(default_window(), state);
        h.run();
        press_enter_in(&mut h, PATTERN_FIELD_LABEL);
        type_into_focused(&mut h, "z");
        assert_eq!(h.state().form.search_pattern, "z");
    }

    #[test]
    fn enter_with_a_missing_folder_keeps_focus_in_the_folder_field() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_ready_to_search(&dir);
        state.form.folder_path.push_str("/missing");
        let before = state.form.folder_path.clone();
        let mut h = app_harness(default_window(), state);
        h.run();
        press_enter_in(&mut h, FOLDER_FIELD_LABEL);
        type_into_focused(&mut h, "z");
        assert_eq!(h.state().form.folder_path, format!("{before}z"));
    }

    #[test]
    fn enter_with_a_unc_path_keeps_focus_in_the_folder_field() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_ready_to_search(&dir);
        state.form.folder_path = r"\\server\share".to_owned();
        let mut h = app_harness(default_window(), state);
        h.run();
        press_enter_in(&mut h, FOLDER_FIELD_LABEL);
        assert!(h.state().search.status_message.contains("UNC"));
        type_into_focused(&mut h, "z");
        assert_eq!(h.state().form.folder_path, r"\\server\sharez");
    }

    /// エラーの原因が別の欄（フォルダ）でも、フォーカスは Enter を押した欄に残す。
    #[test]
    fn focus_stays_in_the_entered_field_when_another_field_is_at_fault() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_ready_to_search(&dir);
        state.form.folder_path.push_str("/missing");
        let mut h = app_harness(default_window(), state);
        h.run();
        press_enter_in(&mut h, PATTERN_FIELD_LABEL);
        type_into_focused(&mut h, "z");
        assert_eq!(h.state().form.search_pattern, "hitz");
    }

    #[test]
    fn enter_with_a_bad_regex_keeps_focus_and_fixing_it_starts_the_search() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_ready_to_search(&dir);
        state.form.use_regex = true;
        state.form.search_pattern = "(".to_owned();
        let mut h = app_harness(default_window(), state);
        h.run();
        press_enter_in(&mut h, PATTERN_FIELD_LABEL);
        type_into_focused(&mut h, "a)");
        assert_eq!(h.state().form.search_pattern, "(a)");
        h.key_press(egui::Key::Enter);
        // 検索中はスピナーが再描画を要求し続けるので、固定回数だけ進める。
        h.run_steps(3);
        assert!(h.state().search.search_start_time.is_some(), "検索が始まる");
        h.state_mut().search.cancel();
    }

    #[test]
    fn enter_with_a_bad_advanced_value_keeps_focus_in_advanced_fields() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_ready_to_search(&dir);
        let mut h = app_harness(default_window(), state);
        h.run();
        h.get_by_label(CHIP_ADVANCED).click();
        h.run();
        h.state_mut().form.max_file_size_mb_str = "abc".to_owned();
        h.run();

        // ラベルのある欄（`advanced_text_row`）
        press_enter_in(&mut h, "ファイル名フィルタ");
        type_into_focused(&mut h, "z");
        assert_eq!(h.state().form.filename_filter, "z");

        // ラベルのない欄（`text_field`）
        fn size_field<'a>(
            h: &'a egui_kittest::Harness<'static, AppState>,
        ) -> egui_kittest::Node<'a> {
            h.get_by_role_and_label(egui::accesskit::Role::TextInput, "0 = 無制限")
        }
        size_field(&h).focus();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(size_field(&h).is_focused(), "サイズ上限の欄に残らない");
        type_into_focused(&mut h, "d");
        assert_eq!(h.state().form.max_file_size_mb_str, "abcd");
    }

    #[test]
    fn enter_that_starts_a_search_releases_the_focus() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = app_harness(default_window(), state_ready_to_search(&dir));
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert!(h.state().search.search_start_time.is_some(), "検索が始まる");
        assert!(!h.get_by_label(PATTERN_FIELD_LABEL).is_focused());
        h.state_mut().search.cancel();
    }

    /// エラー後は Enter を押し直すまで検索せず、押し直せば始まる。
    #[test]
    fn one_enter_starts_at_most_one_search_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = state_ready_to_search(&dir);
        state.form.search_pattern.clear();
        let mut h = app_harness(default_window(), state);
        h.run();
        press_enter_in(&mut h, PATTERN_FIELD_LABEL);
        h.state_mut().form.search_pattern = "hit".to_owned();
        h.run();
        h.run();
        assert!(
            h.state().search.search_start_time.is_none(),
            "Enter を押していないのに検索が始まった"
        );
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert!(h.state().search.search_start_time.is_some(), "検索が始まる");
        h.state_mut().search.cancel();
    }

    #[test]
    fn enter_after_an_input_error_does_not_open_the_selected_row() {
        let mut state = crate::test_support::state_with_one_excel_hit();
        state.selected = Some(0);
        state.open_path = crate::test_support::record_open;
        state.open_office = crate::test_support::record_office_open;
        let mut h = app_harness(default_window(), state);
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run();
        // 1 回目の Enter で入力エラー、2 回目が選択行に効かないことを確かめる。
        for _ in 0..2 {
            h.key_press(egui::Key::Enter);
            h.run();
        }
        assert!(h.state().search.status_message.starts_with('⚠'));
        assert!(crate::test_support::office_opens().is_empty());
        assert!(crate::test_support::opened_paths().is_empty());
    }

    /// クリックで離れた欄は、直後の Enter が入力エラーになってもフォーカスを引き戻さない。
    #[test]
    fn input_error_does_not_pull_focus_back_to_a_field_left_by_click() {
        let mut h = app_harness(default_window(), AppState::default());
        h.run();
        h.get_by_label(PATTERN_FIELD_LABEL).focus();
        h.run();
        crate::test_support::click_at(&h, egui::pos2(550.0, 600.0));
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(
            h.state().search.status_message.starts_with('⚠'),
            "前提: 離れた直後の Enter が検索を試みる"
        );
        assert!(!h.get_by_label(PATTERN_FIELD_LABEL).is_focused());
    }
}
