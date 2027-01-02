//! kittest の共通ハーネスと fixture（テスト専用）。各 UI モジュールのテストから使う。
use crate::app::{AppState, DEFAULT_WINDOW_SIZE, MIN_WINDOW_SIZE, draw_app};

/// 本番と同じ設定を適用したハーネスを組み立てる（日本語フォントだけはテスト用の NotoSansJP）。
///
/// `configure_fonts_and_text_styles` はフォントアトラスを作り直すので、
/// 毎フレーム呼ぶと遅く不安定になる。初回フレームだけ実行する。
pub fn app_harness(size: egui::Vec2, state: AppState) -> egui_kittest::Harness<'static, AppState> {
    app_harness_themed(size, state, egui::Theme::Light)
}

/// `app_harness` のテーマ指定版（ダークの配色を確かめるテスト用）。
pub fn app_harness_themed(
    size: egui::Vec2,
    state: AppState,
    theme: egui::Theme,
) -> egui_kittest::Harness<'static, AppState> {
    build_harness(egui_kittest::Harness::builder(), size, state, theme, false)
}

/// 本番と同じスクロールのアニメーション（`ScrollAnimation` の既定値）を戻し、60fps 相当の
/// 刻みで回すハーネス。kittest は既定でアニメーションを切り、1 ステップを 0.25 秒進めるので、
/// アニメーションとキーリピートの競り合いはこれでないと再現しない。
pub fn app_harness_animated(
    size: egui::Vec2,
    state: AppState,
) -> egui_kittest::Harness<'static, AppState> {
    build_harness(
        egui_kittest::Harness::builder().with_step_dt(1.0 / 60.0),
        size,
        state,
        egui::Theme::Light,
        true,
    )
}

fn build_harness(
    builder: egui_kittest::HarnessBuilder<AppState>,
    size: egui::Vec2,
    state: AppState,
    theme: egui::Theme,
    scroll_animation: bool,
) -> egui_kittest::Harness<'static, AppState> {
    let mut configured = false;
    builder.with_size(size).with_theme(theme).build_ui_state(
        move |ui: &mut egui::Ui, state: &mut AppState| {
            if !configured {
                configured = true;
                crate::theme::configure_context(ui.ctx());
                // set_visuals_of は visuals を全置換するため、kittest が
                // 安定化のために設定した blink=false が消える。戻す。
                ui.ctx().all_styles_mut(|s| {
                    s.visuals.text_cursor.blink = false;
                    // kittest が切ったスクロールのアニメーションを、求められたときだけ本番の既定値に戻す。
                    if scroll_animation {
                        s.scroll_animation = egui::style::ScrollAnimation::default();
                    }
                });
            }
            draw_app(ui, state);
        },
        state,
    )
}

/// 起動時のウィンドウ寸法。`main.rs` が実際に渡すものと同じ値を使う。
pub fn default_window() -> egui::Vec2 {
    DEFAULT_WINDOW_SIZE.into()
}

/// ユーザーが縮められる下限のウィンドウ寸法。レイアウトの最悪ケース。
pub fn min_window() -> egui::Vec2 {
    MIN_WINDOW_SIZE.into()
}

/// `state_with_one_excel_hit` が積む結果行の場所列の表示ラベル（`location_label`）。
/// セレクタ側で共有する。コピー結果の期待値などは実装式の言い換えになるため、
/// この定数の対象外でリテラルのままにしてある。
pub const EXCEL_HIT_CELL_LABEL: &str = "Sheet1!A1";
/// フィクスチャの `location` に入れるセル番地（表示ラベルは `Sheet1!A1`）。
const EXCEL_HIT_LOCATION: &str = "A1";

/// 結果 1 件を積んだ AppState。場所列がクリック可能になる条件
/// （xlsx 拡張子・location/sheet が非空）を満たす。
pub fn state_with_one_excel_hit() -> AppState {
    let mut state = AppState::default();
    state.search.search_done = true;
    state.search.results.push(office_grep::result::MatchResult {
        file_path: "C:/tmp/sub/book.xlsx".to_owned(),
        file_name: "sub\\book.xlsx".to_owned(),
        sheet_or_section: "Sheet1".to_owned(),
        location: EXCEL_HIT_LOCATION.to_owned(),
        item_type: office_grep::result::ItemType::Cell,
        highlighted: "hit".to_owned(),
        full_value: "hit".to_owned(),
        matched_terms: Vec::new(),
    });
    state
}

/// 直近フレームで実際に描かれた文字（`text` と全文が一致するもの）の色を、描かれた順にすべて返す。
/// 描画された図形（`FullOutput::shapes`）の galley から読むので、色を決めた関数や定数を
/// 読み返すだけのテストにならない。同じ文字が複数の場所に出ることがあるため（詳細ペインの
/// 種別タグなど）、1 つに絞らず全部返す。
pub fn drawn_text_colors(
    harness: &egui_kittest::Harness<'static, AppState>,
    text: &str,
) -> Vec<egui::Color32> {
    fn collect(shape: &egui::epaint::Shape, text: &str, out: &mut Vec<egui::Color32>) {
        match shape {
            egui::epaint::Shape::Text(t) if t.galley.text() == text => {
                let color = t
                    .override_text_color
                    .or_else(|| t.galley.job.sections.first().map(|s| s.format.color));
                if let Some(color) = color {
                    out.push(if color == egui::Color32::PLACEHOLDER {
                        t.fallback_color
                    } else {
                        color
                    });
                }
            }
            egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| collect(s, text, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &harness.output().shapes {
        collect(&c.shape, text, &mut out);
    }
    out
}

/// 直近フレームでコピーコマンドが発行した文字列。
pub fn copied_text(harness: &egui_kittest::Harness<'static, AppState>) -> Option<String> {
    harness
        .output()
        .platform_output
        .commands
        .iter()
        .find_map(|c| match c {
            egui::OutputCommand::CopyText(s) => Some(s.clone()),
            _ => None,
        })
}

/// 各ファイルに n 件ずつヒットを積んだ完了済みの状態。
/// ヒット j（ファイル内 1 始まり）の場所は `段落 j`、該当箇所は `本文 g`（g は全体の通し番号、1 始まり）。
/// `file_path` は `C:/tmp/<name>`、`file_name` は `<name>`（`sub\a.docx` のようにサブフォルダを含めてよい。`file_path` では `/` にする）。
pub fn state_with_hits(files: &[(&str, usize)]) -> AppState {
    let mut state = AppState::default();
    state.search.search_done = true;
    let mut g = 0;
    for (name, n) in files {
        for j in 1..=*n {
            g += 1;
            state.search.results.push(office_grep::result::MatchResult {
                file_path: format!("C:/tmp/{}", name.replace('\\', "/")),
                file_name: (*name).to_owned(),
                sheet_or_section: String::new(),
                location: format!("段落 {j}"),
                item_type: office_grep::result::ItemType::Paragraph,
                highlighted: format!("本文 {g}"),
                full_value: format!("本文 {g}"),
                matched_terms: Vec::new(),
            });
        }
    }
    state.search.progress_done = files.len();
    state.search.progress_total = files.len();
    state
}

/// 指定位置での左クリック（kittest の Node にない「要素の外側」のクリック用）。
pub fn click_at(h: &egui_kittest::Harness<'static, AppState>, pos: egui::Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
    }
}

/// 指定位置でのダブルクリック（kittest 0.37 の Node に double_click がないため）。
///
/// kittest は `Harness::event` で積んだイベントを **1 つにつき 1 フレーム**で処理し、フレームごとに
/// 時間（`step_dt`）が進むので、`event` を重ねても時間窓（0.3 秒）に収まらずダブルクリックにならない。
/// そこで `input_mut` に直接積み、1 フレームでまとめて処理させる。
pub fn double_click_at(h: &mut egui_kittest::Harness<'static, AppState>, pos: egui::Pos2) {
    double_click_button_at(h, pos, egui::PointerButton::Primary);
}

/// `double_click_at` のボタン指定版（右ダブルクリックなど）。
pub fn double_click_button_at(
    h: &mut egui_kittest::Harness<'static, AppState>,
    pos: egui::Pos2,
    button: egui::PointerButton,
) {
    h.input_mut().events.push(egui::Event::PointerMoved(pos));
    for _ in 0..2 {
        for pressed in [true, false] {
            h.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Default::default(),
            });
        }
    }
    h.step();
}

thread_local! {
    /// `record_open` が受け取ったパス（テストごとに別スレッドなので干渉しない）。
    static OPENED: std::cell::RefCell<Vec<std::path::PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// `AppState::open_path` に差し込む記録用の関数（何も開かずにパスだけ残す）。
pub fn record_open(p: &std::path::Path, _sender: crate::app::CsvSender) {
    OPENED.with(|v| v.borrow_mut().push(p.to_path_buf()));
}

/// `record_open` に渡されたパス（呼ぶと記録を空にする）。
pub fn opened_paths() -> Vec<std::path::PathBuf> {
    OPENED.with(|v| std::mem::take(&mut *v.borrow_mut()))
}

thread_local! {
    /// `record_office_open` が受け取った（パス, read_only）。
    static OFFICE_OPENED: std::cell::RefCell<Vec<(std::path::PathBuf, bool)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// `AppState::open_office` に差し込む記録用の関数（Office を起動せずに引数だけ残す）。
pub fn record_office_open(
    _opener: &office_grep::office_opener::OfficeOpener,
    p: &std::path::Path,
    read_only: bool,
    _sender: crate::app::CsvSender,
) {
    OFFICE_OPENED.with(|v| v.borrow_mut().push((p.to_path_buf(), read_only)));
}

/// `record_office_open` の記録（呼ぶと空にする）。
pub fn office_opens() -> Vec<(std::path::PathBuf, bool)> {
    OFFICE_OPENED.with(|v| std::mem::take(&mut *v.borrow_mut()))
}
