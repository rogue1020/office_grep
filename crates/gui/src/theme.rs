//! テーマ色の単一の真実源 — アプリ固有の配色をここに集約する。
//!
//! ここに集めるのは「egui の既定を上書きしている色」と「呼び出し側に
//! 直書きされていた色」の両方。目的は WCAG コントラスト比をテストで
//! 検証可能にすること。色が呼び出し側に散っているとテストから見えず、
//! 「テストは緑だが実画面は不合格」という状態が起きる。
//!
//! 色を追加・変更したときは `tests` モジュールの表にも行を足すこと。

use egui::Color32;

use crate::system_fonts;

/// CUDO 推奨の緑 (#03AF7A)。P型/D型でも「緑」として識別しやすい。
pub const CUD_GREEN: Color32 = Color32::from_rgb(3, 175, 122);

/// 結果テーブル本文のフォントサイズ。
///
/// `TextStyle::Body` と揃える。日本語フォントは同ポイントでも欧文より
/// 字面が小さく見えるため、最も長時間読まれるテーブルだけ小さいのは逆行する。
pub const TABLE_FONT_SIZE: f32 = 14.0;

/// egui の既定フォントに、日本語フォントを優先順に足した定義を作る。
/// Proportional では欧文フォントの次、Monospace では末尾に入れる。
fn font_definitions_from(japanese: Vec<(String, egui::FontData)>) -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    for (position, (name, data)) in japanese.into_iter().enumerate() {
        fonts.font_data.insert(name.clone(), data.into());
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(1 + position, name.clone());
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .push(name);
    }
    fonts
}

/// 本番で登録するフォント定義。日本語フォントは Windows のものを読み込み、
/// 1 つも使えなければ egui の既定のままにする。
#[cfg(not(test))]
fn font_definitions() -> egui::FontDefinitions {
    let japanese = system_fonts::windows_fonts_dir()
        .map(|dir| system_fonts::load(&dir, &system_fonts::CANDIDATES))
        .unwrap_or_default();
    font_definitions_from(japanese)
}

/// テストで登録するフォント定義。テストの結果が PC に入っているフォントで変わらないように、
/// リポジトリの NotoSansJP を使う。本番のビルドには含まれない。
#[cfg(test)]
fn font_definitions() -> egui::FontDefinitions {
    let noto = &system_fonts::CANDIDATES[0];
    let data = noto.font_data(egui::FontData::from_static(include_bytes!(
        "../../../assets/NotoSansJP.ttf"
    )));
    font_definitions_from(vec![(noto.name.to_owned(), data)])
}

/// フォントとテキストスタイルを登録する。
///
/// `Context` を受け取る形にしてあるのは、テストから本番と同一の文字送りで
/// レイアウトを計測できるようにするため（列幅がヘッダー文字に足りているか等）。
pub fn configure_fonts_and_text_styles(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());

    use egui::TextStyle::{Body, Button, Heading, Monospace, Small};
    // ライト・ダークの両方に設定する。`set_global_style` は今のテーマの Style にしか書かないので、
    // 途中でテーマを切り替えると、もう片方は egui 既定（Small 9pt など）のままになる。
    ctx.all_styles_mut(|style| {
        // U-1: Small を 11→12.5pt に（日本語の視認性向上）
        style.text_styles = [
            (Heading, egui::FontId::proportional(18.0)),
            (Body, egui::FontId::proportional(TABLE_FONT_SIZE)),
            (Button, egui::FontId::proportional(TABLE_FONT_SIZE)),
            (Small, egui::FontId::proportional(12.5)),
            (Monospace, egui::FontId::monospace(13.0)),
        ]
        .into();
        // egui 0.37 で既定が (8, 2) / 20 に広がった。列幅と最小ウィンドウの収まりは
        // この寸法で決めてあるので、0.36 までの値に固定する。
        style.spacing.button_padding = egui::vec2(4.0, 1.0);
        style.spacing.interact_size.y = 18.0;
    });
}

/// 本番の `Context` 初期設定。テストのハーネスからも同じものを適用するため、
/// `OfficeGrepApp::new` から切り出してある。ここに設定を足せば両方に効く。
pub fn configure_context(ctx: &egui::Context) {
    configure_fonts_and_text_styles(ctx);
    ctx.set_visuals_of(egui::Theme::Light, light_visuals());
    ctx.set_visuals_of(egui::Theme::Dark, dark_visuals());
}

// ────────────────────────────────────────────────────────────────
// Visuals（egui 既定の上書き）
// ────────────────────────────────────────────────────────────────

/// ライトテーマ。ベース色に青みを微量加えて、単調な等輝度グレーによる
/// 視覚疲労を軽減する。
pub fn light_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::light();
    v.panel_fill = Color32::from_rgb(203, 203, 210);
    v.window_fill = Color32::from_rgb(226, 226, 232);
    v.extreme_bg_color = Color32::from_rgb(233, 233, 238);
    // 交互行はパネルより「明るく」する。暗くすると縞は目立つが、本文 gray(80) との
    // コントラストが 3.30:1 まで落ちる（縞の視認性を本文の可読性で買う形になる）。
    // 明るい方向なら本文 6.20:1・縞 1.24:1 で両立する。
    v.faint_bg_color = Color32::from_rgb(225, 225, 232);
    // 区切り線と、入力欄・ボタンの輪郭を 1 色で賄う。
    // 既定はセパレータ gray(190) が 1.15:1、inactive.bg_stroke に至っては
    // Stroke::NONE で輪郭が描かれない（panel_fill を暗くしたぶん塗りの差も
    // 1.3:1 前後しか残らず、ボタンが背景から浮かない）。
    let outline = egui::Stroke::new(1.0_f32, Color32::from_rgb(110, 110, 122));
    v.widgets.noninteractive.bg_stroke = outline;
    v.widgets.inactive.bg_stroke = outline;
    // egui 既定の warn (255,100,0) は暗くした panel_fill 上で 1.84:1。
    // CUD のオレンジ赤系統を保ったまま輝度を落とす。
    v.warn_fg_color = Color32::from_rgb(150, 45, 0);
    // 既定の水色リンク (0,155,255) は panel_fill 上で 1.82:1。
    // egui ライトの選択色 Selection::light().stroke と同じ濃紺に揃える。
    v.hyperlink_color = Color32::from_rgb(0, 83, 125);
    // hint_text（プレースホルダ）は既定で text_color を 60% に薄めた色を使い、
    // panel_fill 上で 2.41:1 になる。プレースホルダは意味のあるテキストなので
    // AA の免除対象外。明示的に不透明色を与える。
    //
    // トレードオフ: これで通常本文 gray(80) との差はほぼ無くなる。この背景色では
    // 「薄める」方式の弱調が成立しないため、弱調が要る箇所はサイズ・italics・
    // 配置で表現すること。
    v.weak_text_color = Some(Color32::from_gray(86));
    v
}

/// ダークテーマ。`faint_bg_color` の既定は加算輝度 5 で縞がほぼ不可視のため補正する。
pub fn dark_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.faint_bg_color = Color32::from_rgb(48, 50, 58);
    // 本文を gray(140)→gray(160) に上げる。ダークは縞を薄めると 9 階調差になり
    // 見えなくなるため、背景ではなく文字側を動かす（縞上 4.89:1 / パネル上 6.59:1）。
    v.widgets.noninteractive.fg_stroke.color = Color32::from_gray(160);
    // ライトと同じ理由で hint_text を不透明化する（既定は 2.67:1）。
    v.weak_text_color = Some(Color32::from_gray(135));
    // ライトと同じ輪郭色を使う。既定のセパレータ gray(60) は panel gray(27) 上で
    // 1.56:1、inactive.bg_stroke は同じく Stroke::NONE。
    let outline = egui::Stroke::new(1.0_f32, Color32::from_rgb(110, 110, 122));
    v.widgets.noninteractive.bg_stroke = outline;
    v.widgets.inactive.bg_stroke = outline;
    v
}

// ────────────────────────────────────────────────────────────────
// 呼び出し側に直書きされていた配色
// ────────────────────────────────────────────────────────────────

/// 検索結果のマッチ箇所ハイライト。戻り値は `(文字色, 背景色)`。
/// 背景は半透明なので、コントラスト評価には [`blend_over`] で行背景と合成すること。
pub fn highlight_colors(dark_mode: bool) -> (Color32, Color32) {
    if dark_mode {
        // CUD: アンバー(210,120,0)は P型に赤みで沈むため黄方向へシフト。
        // 文字はライトと同じ暗色にする: 半透明ゴールドは行背景と合成すると
        // 両テーマとも明るい金色 (#A38008) に収束するため、白文字では 3.72:1 に沈む。
        (
            Color32::from_rgb(26, 26, 26),
            Color32::from_rgba_unmultiplied(220, 170, 0, 180),
        )
    } else {
        // 黄色は CUD 推奨色のため変更なし
        (
            Color32::from_rgb(26, 26, 26),
            Color32::from_rgba_unmultiplied(255, 200, 30, 180),
        )
    }
}

/// 結果テーブルの選択行の背景（不透明）。上の本文・ハイライトが AA を保つことを
/// `selected_row_*` のテストが固定する。選択は色だけで示さない（行頭にバーも描く）。
pub fn selected_row_fill(dark_mode: bool) -> Color32 {
    if dark_mode {
        Color32::from_rgb(30, 44, 78)
    } else {
        Color32::from_rgb(236, 243, 255)
    }
}

/// 控えめな文字色（見出し行のフォルダ名・「N 件」・ヒット行の種別タグ）。
/// `weak_text_color` は faint・選択行の上で AA に届かない（ダーク 3.56:1 / 3.83:1）ため、
/// 帯や選択行に載る控えめな文字はこちらを使う。panel・faint・選択行のすべての上で 4.5:1 以上
/// （`subdued_text_meets_aa_on_panel_faint_and_selected_row`）。使い分けは `ARCHITECTURE.md` DP-UI-5。
pub fn subdued_text_color(dark_mode: bool) -> Color32 {
    if dark_mode {
        // faint の上で 4.5:1 を超える最小の灰色（153 は 4.49:1）。本文 gray(160) より一段暗い。
        Color32::from_gray(154)
    } else {
        Color32::from_gray(86)
    }
}

/// 結果テーブルの列の区切り線（egui_table が `noninteractive.bg_stroke` で描く、列幅を変えるつまみ）。
/// 線はファイル別の見出し行の帯も縦に貫くので、入力欄・ボタンの輪郭（3:1）より弱める。
/// つまみはホバーで `hovered.bg_stroke`、ドラッグ中は `active.bg_stroke` に変わる（egui_table）。
pub fn table_column_line_color(dark_mode: bool) -> Color32 {
    if dark_mode {
        Color32::from_rgb(82, 84, 96)
    } else {
        Color32::from_rgb(150, 150, 160)
    }
}

/// 「▶ 検索」ボタン。戻り値は `(文字色, 塗り色)`。
pub fn search_button_colors(dark_mode: bool) -> (Color32, Color32) {
    // 白文字は CUD 緑の上で 2.83:1（ダーク）/ 4.01:1（ライト）にしかならない。
    // CUD 検討で決めた塗りは保持し、文字を黒にして 7.42:1 / 5.23:1 を得る。
    if dark_mode {
        (Color32::BLACK, CUD_GREEN)
    } else {
        (Color32::BLACK, Color32::from_rgb(0, 145, 100))
    }
}

/// 進捗バーの塗り。検索ボタンと同系色に統一する
/// （`search_button_colors` を参照。値の二重管理を避けるため委譲する）。
///
/// バーにはテキストを重ねて描画しない（塗りとトラックの二背景問題を避けるため。
/// 件数表示はバーの外に独立したラベルとして出す — 呼び出し側 `app.rs` 参照）。
pub fn progress_bar_fill_color(dark_mode: bool) -> Color32 {
    search_button_colors(dark_mode).1
}

/// 正規表現エラー枠。戻り値は `(文字色, 背景色)`。
/// CUD: 純赤ではなくオレンジ寄りの赤（P型でも輝度差で識別しやすい）。
pub fn regex_error_colors(dark_mode: bool) -> (Color32, Color32) {
    if dark_mode {
        (
            Color32::from_rgb(255, 145, 100),
            Color32::from_rgb(75, 30, 0),
        )
    } else {
        // (200,60,0) は 4.28:1 で僅かに未達。オレンジ赤の系統は保つ。
        (
            Color32::from_rgb(180, 50, 0),
            Color32::from_rgb(255, 230, 215),
        )
    }
}

/// 入力エラーの欄の枠（フォルダ・パターン）。欄の背景（`extreme_bg_color`）に対して 3:1 以上
/// （テストが固定）。`regex_error_colors` と同じオレンジ赤の系統で、純赤は避ける（CUD）。
pub fn input_error_stroke(dark_mode: bool) -> Color32 {
    if dark_mode {
        Color32::from_rgb(255, 130, 80)
    } else {
        Color32::from_rgb(190, 55, 0)
    }
}

/// 「処理中: <ファイル名>」の淡色表示。
///
/// テーマ非依存の直書きだと、ライトで通してもダークで沈む（gray(85) は
/// panel_fill gray(27) 上で 2.31:1）。淡色でもテーマごとに持つ。
pub fn processing_file_color(dark_mode: bool) -> Color32 {
    if dark_mode {
        Color32::from_gray(150)
    } else {
        Color32::from_gray(85)
    }
}

/// 条件チップの配色。戻り値は `(文字色, 塗り色, 枠色)`。
/// `modified` は「既定から変わっている」で、色だけでなく ● と値の文言でも示す（呼び出し側）。
pub fn chip_colors(dark_mode: bool, modified: bool) -> (Color32, Color32, Color32) {
    // 枠はパネル背景に対して 3:1 以上、文字は塗りに対して 4.5:1 以上（テストが固定）。
    // 変更ありは青系の塗り＋濃い枠。変更なしは中立色で、既存の輪郭色（110,110,122）に揃える。
    match (dark_mode, modified) {
        (false, false) => (
            Color32::from_rgb(26, 26, 30),
            Color32::from_rgb(233, 233, 238),
            Color32::from_rgb(110, 110, 122),
        ),
        (false, true) => (
            Color32::from_rgb(10, 30, 60),
            Color32::from_rgb(206, 224, 244),
            Color32::from_rgb(0, 83, 125),
        ),
        (true, false) => (
            Color32::from_gray(210),
            Color32::from_gray(44),
            Color32::from_rgb(110, 110, 122),
        ),
        (true, true) => (
            Color32::from_rgb(230, 238, 250),
            Color32::from_rgb(30, 58, 92),
            Color32::from_rgb(120, 175, 235),
        ),
    }
}

/// 形式バッジ（`XLS`・`DOC`・`PPT`・`PDF`・`TXT`）の配色。戻り値は `(文字色, 塗り色)`。
///
/// 色だけで形式を区別しない（文字ラベルが主で、色は補助）。文字は塗りの上で AA（4.5:1）を
/// 満たす（テストが 5 種 × ライト・ダークで固定）。未知のラベルは `TXT` と同じ中立色。
pub fn format_badge_colors(label: &str, dark_mode: bool) -> (Color32, Color32) {
    let rgb = Color32::from_rgb;
    match (label, dark_mode) {
        ("XLS", false) => (rgb(10, 70, 40), rgb(214, 238, 223)),
        ("DOC", false) => (rgb(10, 40, 100), rgb(212, 226, 247)),
        ("PPT", false) => (rgb(110, 40, 0), rgb(249, 226, 208)),
        ("PDF", false) => (rgb(120, 10, 10), rgb(249, 214, 214)),
        ("XLS", true) => (rgb(200, 240, 215), rgb(24, 66, 44)),
        ("DOC", true) => (rgb(205, 222, 250), rgb(28, 52, 96)),
        ("PPT", true) => (rgb(250, 225, 205), rgb(92, 50, 20)),
        ("PDF", true) => (rgb(250, 215, 215), rgb(98, 30, 30)),
        (_, false) => (rgb(40, 40, 46), rgb(228, 228, 233)),
        (_, true) => (rgb(225, 225, 230), rgb(54, 54, 60)),
    }
}

// ────────────────────────────────────────────────────────────────
// WCAG コントラスト計算
// ────────────────────────────────────────────────────────────────
//
// 実行時には使わないためテストビルドにのみ含める（`cargo lint` は
// `-D warnings` なので dead_code を残せない）。

/// sRGB の 1 チャネルを線形化する（WCAG 2.x の定義）。
#[cfg(test)]
fn linearize(channel: u8) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.03928 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// 相対輝度。
#[cfg(test)]
fn relative_luminance(c: Color32) -> f64 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b)
}

/// WCAG コントラスト比（1.0〜21.0）。前景・背景の順序は問わない。
/// 半透明色を渡しても意味のある値にならないので、事前に [`blend_over`] で合成すること。
#[cfg(test)]
pub fn contrast_ratio(a: Color32, b: Color32) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// 半透明の `fg` を不透明な `backdrop` の上に合成した実効色を返す。
///
/// egui の `Color32` はガンマ空間なので、合成もガンマ空間で行う
/// （egui の描画と同じ扱い）。
#[cfg(test)]
pub fn blend_over(fg: Color32, backdrop: Color32) -> Color32 {
    let [r, g, b, a] = fg.to_srgba_unmultiplied();
    let alpha = f64::from(a) / 255.0;
    let [br, bg, bb, _] = backdrop.to_srgba_unmultiplied();
    let mix = |f: u8, k: u8| (alpha * f64::from(f) + (1.0 - alpha) * f64::from(k)).round() as u8;
    Color32::from_rgb(mix(r, br), mix(g, bg), mix(b, bb))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同じ日本語を描いたときにフォントアトラスへ増える α の合計（インクの量）。
    fn japanese_ink(definitions: egui::FontDefinitions, family: egui::FontFamily) -> u64 {
        use egui::epaint::text::{Fonts, TextOptions};
        let ink = |fonts: &Fonts| -> u64 {
            let image = fonts.image();
            image.pixels.iter().map(|p| u64::from(p.a())).sum()
        };
        let mut fonts = Fonts::new(TextOptions::default(), definitions);
        let before = ink(&fonts);
        let _ = fonts.with_pixels_per_point(1.0).layout_no_wrap(
            "日本語の検索結果あいうえお".to_owned(),
            egui::FontId::new(TABLE_FONT_SIZE, family),
            Color32::WHITE,
        );
        ink(&fonts) - before
    }

    /// NotoSansJP の既定の太さは Thin なので、太さの指定が本番のフォント定義から抜けたり、
    /// 描画に効かなくなったりすると、日本語のインクの量が既定と同じになる。
    #[test]
    fn japanese_font_is_drawn_heavier_than_the_thin_default_weight() {
        let mut thin = font_definitions();
        thin.font_data.insert(
            "NotoSansJP".to_owned(),
            egui::FontData::from_static(include_bytes!("../../../assets/NotoSansJP.ttf")).into(),
        );
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            let production = japanese_ink(font_definitions(), family.clone());
            let default_weight = japanese_ink(thin.clone(), family.clone());
            assert!(default_weight > 0, "{family:?}: インクの量を測れていない");
            // 実測は約 1.85 倍。Light（wght 300、約 1.38 倍）以下に細くしたら落ちるよう、
            // 下限を 1.5 倍にする。
            assert!(
                production * 2 >= default_weight * 3,
                "{family:?}: 本番 {production} / 既定 {default_weight}"
            );
        }
    }

    /// 本番コードの文字列リテラルから、ASCII・かな・漢字・全角記号以外の文字（記号類）を集める。
    /// コメント行・行末コメント・`mod tests` 以降は除く。`(文字, 最初に現れたファイル)` を返す。
    fn collect_ui_symbols() -> std::collections::BTreeMap<char, &'static str> {
        const SOURCES: [(&str, &str); 9] = [
            ("app.rs", include_str!("app.rs")),
            ("detail_pane.rs", include_str!("detail_pane.rs")),
            ("input_panel.rs", include_str!("input_panel.rs")),
            ("results_toolbar.rs", include_str!("results_toolbar.rs")),
            ("results_view.rs", include_str!("results_view.rs")),
            ("theme.rs", include_str!("theme.rs")),
            ("widgets.rs", include_str!("widgets.rs")),
            (
                "search_controller.rs (core)",
                include_str!("../../../src/search_controller.rs"),
            ),
            ("main.rs", include_str!("main.rs")),
        ];
        // 日本語フォントで描ける範囲（記号ではなく本文の文字）。
        let is_text = |c: char| {
            c.is_ascii()
                || matches!(c as u32,
                    0x3000..=0x30FF   // 全角記号・ひらがな・カタカナ
                    | 0x4E00..=0x9FFF // 漢字
                    | 0xFF00..=0xFFEF // 全角英数・半角カナ
                )
        };
        let mut out = std::collections::BTreeMap::new();
        for (file, src) in SOURCES {
            let src = src.split("\nmod tests {").next().unwrap_or(src);
            for line in src.lines() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                // 文字列リテラルの中だけを見る（`\"` のエスケープを考慮。行末コメントは対象外）。
                let (mut in_str, mut esc) = (false, false);
                let mut chars = line.chars().peekable();
                while let Some(c) = chars.next() {
                    if in_str {
                        if esc {
                            esc = false;
                        } else if c == '\\' {
                            esc = true;
                        } else if c == '"' {
                            in_str = false;
                        } else if !is_text(c) {
                            out.entry(c).or_insert(file);
                        }
                    } else if c == '"' {
                        in_str = true;
                    } else if c == '/' && chars.peek() == Some(&'/') {
                        break;
                    }
                }
            }
        }
        out
    }

    /// UI に出す記号（本番コードの文字列リテラルから自動で集める）のすべてに、
    /// テストで使うフォント構成（NotoSansJP）で字形があること。無いと □ で描かれる。
    #[test]
    fn ui_symbols_have_glyphs() {
        assert_ui_symbols_have_glyphs(font_definitions(), "NotoSansJP");
    }

    /// 実行時に読み込む候補のそれぞれでも、UI の記号に字形があること。
    /// この PC に無いフォントの組は飛ばす。
    #[test]
    fn ui_symbols_have_glyphs_with_each_installed_font() {
        let [noto, biz, yu_gothic, ms_gothic] = &system_fonts::CANDIDATES;
        let dir = system_fonts::windows_fonts_dir().expect("フォントフォルダ");
        // BIZ UDPGothic は単独では使わないので、補完する Yu Gothic UI と組み合わせる。
        for set in [&[noto][..], &[biz, yu_gothic], &[yu_gothic], &[ms_gothic]] {
            if let Some(absent) = set.iter().find(|c| !dir.join(c.file).exists()) {
                eprintln!("{} がこの PC に無いので飛ばす", absent.file);
                continue;
            }
            let japanese: Vec<_> = set
                .iter()
                .flat_map(|c| system_fonts::load(&dir, std::slice::from_ref(*c)))
                .collect();
            let label = set.iter().map(|c| c.name).collect::<Vec<_>>().join(" + ");
            assert_eq!(japanese.len(), set.len(), "{label}: 読み込めない");
            assert_ui_symbols_have_glyphs(font_definitions_from(japanese), &label);
        }
    }

    #[test]
    fn japanese_fonts_are_registered_in_priority_order() {
        let data = || egui::FontData::from_static(&[]);
        let fonts = font_definitions_from(vec![
            ("first".to_owned(), data()),
            ("second".to_owned(), data()),
        ]);
        let default = egui::FontDefinitions::default();
        let mut proportional = default.families[&egui::FontFamily::Proportional].clone();
        proportional.splice(1..1, ["first".to_owned(), "second".to_owned()]);
        let mut monospace = default.families[&egui::FontFamily::Monospace].clone();
        monospace.extend(["first".to_owned(), "second".to_owned()]);
        assert_eq!(
            fonts.families[&egui::FontFamily::Proportional],
            proportional
        );
        assert_eq!(fonts.families[&egui::FontFamily::Monospace], monospace);
    }

    /// 日本語フォントが 1 つも使えないときは egui の既定のままで、日本語を含む画面を描いても
    /// panic しない。
    #[test]
    fn default_fonts_are_used_when_no_japanese_font_is_usable() {
        let dir = tempfile::tempdir().unwrap();
        for candidate in &system_fonts::CANDIDATES {
            std::fs::write(dir.path().join(candidate.file), b"broken").unwrap();
        }
        let fonts =
            font_definitions_from(system_fonts::load(dir.path(), &system_fonts::CANDIDATES));
        assert_eq!(fonts, egui::FontDefinitions::default());
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts);
        ctx.run_ui(Default::default(), |ui| {
            ui.label("日本語の検索結果");
            ui.monospace("日本語の検索結果");
        })
        .textures_delta
        .clear();
    }

    fn assert_ui_symbols_have_glyphs(definitions: egui::FontDefinitions, label: &str) {
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions);
        // フォントの登録は次の pass の開始時に反映される。
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear(); // 破棄時の未処理チェックを避ける
        let collected = collect_ui_symbols();
        // 収集が空・取りこぼしで恒真にならないこと（本番の定数の記号と、中黒を含む）。
        for must in [
            crate::input_panel::CHIP_CARET,
            crate::results_view::GLYPH_EXPANDED,
            crate::results_view::GLYPH_COLLAPSED,
            crate::results_toolbar::CLEAR_FILTER_MARK,
            office_grep::search_controller::SEARCH_BUTTON_LABEL,
            "·",
        ] {
            for c in must.chars().filter(|c| !c.is_ascii() && *c != ' ') {
                let is_text =
                    matches!(c as u32, 0x3000..=0x30FF | 0x4E00..=0x9FFF | 0xFF00..=0xFFEF);
                assert!(
                    is_text || collected.contains_key(&c),
                    "文字列リテラルからの収集で U+{:04X} {c} が見つからない（収集が壊れている）",
                    c as u32
                );
            }
        }
        assert!(
            collected.len() >= 8,
            "収集された記号が少なすぎる: {collected:?}"
        );
        let symbols: Vec<(String, String)> = collected
            .iter()
            .map(|(c, file)| (file.to_string(), c.to_string()))
            .collect();
        // 判定は「その字が、どのフォントにも無い字（U+FFFF）と同じ字形で描かれるか」。
        // `FontsView::has_glyph` は、□ 用の代替字形（◻ U+25FB）を持つ face に
        // 解決された字も false にする（epaint 0.36.2 font.rs の TODO 参照）ため、
        // 同梱の絵文字フォントにある ℹ ✔ 📁 などが偽陽性で落ちる。レイアウト結果の
        // `Glyph::uv_rect` が代替字形のものと同じなら □ で描かれている。
        let id = egui::FontId::proportional(13.0);
        let missing: Vec<String> = ctx.fonts_mut(|f| {
            let mut uv = |c: char| {
                let galley = f.layout_no_wrap(c.to_string(), id.clone(), egui::Color32::WHITE);
                galley.rows[0].glyphs[0].uv_rect
            };
            let tofu = uv('\u{FFFF}');
            let mut out = Vec::new();
            for (name, s) in &symbols {
                for c in s.chars().filter(|c| !c.is_whitespace()) {
                    if uv(c) == tofu {
                        out.push(format!("{name} U+{:04X} {c}", c as u32));
                    }
                }
            }
            out
        });
        // レイアウトで増えたフォントアトラスの差分を捨てる（未処理のまま破棄すると panic）。
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        assert!(
            missing.is_empty(),
            "{label}: 字形が無く □ で描かれる記号: {missing:#?}"
        );
    }

    /// 文字サイズはライト・ダークの両方に効く。起動時のテーマだけに設定すると、途中で
    /// テーマを切り替えたときに egui 既定（Small 9pt など）へ戻ってしまう。
    #[test]
    fn text_styles_apply_to_both_themes() {
        for start in [egui::Theme::Dark, egui::Theme::Light] {
            let ctx = egui::Context::default();
            ctx.set_theme(start);
            configure_context(&ctx);
            for theme in [egui::Theme::Light, egui::Theme::Dark] {
                let small = &ctx.style_of(theme).text_styles[&egui::TextStyle::Small];
                assert_eq!(
                    small.size, 12.5,
                    "{start:?} で起動したときの {theme:?} の Small が {} pt",
                    small.size
                );
            }
            assert_eq!(
                ctx.style_of(egui::Theme::Light).text_styles,
                ctx.style_of(egui::Theme::Dark).text_styles,
                "{start:?} で起動したとき、ライトとダークで文字サイズが違う"
            );
        }
    }

    /// 通常テキストの WCAG AA 基準。本アプリの文字は最大 14pt（= large text の
    /// 18pt 相当に届かない）ため、3:1 への緩和は使えない。
    const AA_TEXT: f64 = 4.5;

    /// テーマごとの `(dark_mode, Visuals)` を列挙する。
    fn themes() -> [(bool, egui::Visuals); 2] {
        [(false, light_visuals()), (true, dark_visuals())]
    }

    /// 交互行の縞がパネル背景から識別できる下限（本プロジェクトの設計値であって
    /// WCAG の基準ではない）。1.15:1 はライトで約 20 階調差に相当する。
    ///
    /// このガードが無いと「本文コントラストを上げる」修正が縞を消す方向に
    /// 逃げられてしまう（縞を消せば AA は簡単に通る）。
    const MIN_STRIPE: f64 = 1.15;

    /// UI コンポーネントの境界に必要なコントラスト（WCAG 1.4.11）。
    const AA_NON_TEXT: f64 = 3.0;

    #[test]
    fn component_outlines_meet_non_text_contrast() {
        // ライトの inactive.bg_stroke は egui 既定が Stroke::NONE。
        // panel_fill を暗くしたことで塗りの差も 1.3:1 前後しかなく、
        // 入力欄とボタンの輪郭が事実上存在しない状態になっている。
        for (dark, v) in themes() {
            for (name, stroke) in [
                ("separator", v.widgets.noninteractive.bg_stroke),
                ("input/button outline", v.widgets.inactive.bg_stroke),
            ] {
                assert!(
                    stroke.width > 0.0,
                    "dark_mode={dark} {name}: 線幅が 0（描画されない）"
                );
                let ratio = contrast_ratio(stroke.color, v.panel_fill);
                assert!(
                    ratio >= AA_NON_TEXT,
                    "dark_mode={dark} {name}: {ratio:.2}:1 < {AA_NON_TEXT}:1"
                );
            }
        }
    }

    /// 列の区切り線の下限（設計値）。縞と同じ考えで、弱めても線が消えないこと。
    const MIN_COLUMN_LINE: f64 = 1.5;

    /// 列の区切り線は、入力欄・ボタンの輪郭より弱く、パネル・縞・選択行のどの上でも見える。
    #[test]
    fn table_column_line_is_softer_than_outlines_but_visible() {
        for (dark, v) in themes() {
            let line = table_column_line_color(dark);
            let outline = contrast_ratio(v.widgets.inactive.bg_stroke.color, v.panel_fill);
            let on_panel = contrast_ratio(line, v.panel_fill);
            assert!(
                on_panel < outline,
                "dark_mode={dark}: 区切り線 {on_panel:.2}:1 が輪郭 {outline:.2}:1 より弱くない"
            );
            for (name, bg) in [
                ("panel", v.panel_fill),
                ("faint", v.faint_bg_color),
                ("selected", selected_row_fill(dark)),
            ] {
                let ratio = contrast_ratio(line, bg);
                assert!(
                    ratio >= MIN_COLUMN_LINE,
                    "dark_mode={dark} on {name}: {ratio:.2}:1 < {MIN_COLUMN_LINE}:1"
                );
            }
        }
    }

    /// 表示形式のトグルで選ばれている側の太い枠（`selection.stroke` の色。`results_toolbar.rs`）は、
    /// パネル背景と選択の塗りの両方に対して 3:1 以上（WCAG 1.4.11）。
    #[test]
    fn selection_stroke_meets_non_text_contrast() {
        for (dark, v) in themes() {
            let stroke = v.selection.stroke.color;
            for (name, bg) in [("panel", v.panel_fill), ("selection", v.selection.bg_fill)] {
                let ratio = contrast_ratio(stroke, bg);
                assert!(
                    ratio >= AA_NON_TEXT,
                    "dark_mode={dark} on {name}: {ratio:.2}:1 < {AA_NON_TEXT}:1"
                );
            }
        }
    }

    #[test]
    fn weak_text_meets_aa_on_panel() {
        // weak_text_color() は TextEdit の hint_text（プレースホルダ）に使われる。
        // プレースホルダは装飾ではなく意味のあるテキストなので AA の免除対象外。
        // 既定は text_color().gamma_multiply(0.6) の半透明色なので合成してから測る。
        for (dark, v) in themes() {
            let effective = blend_over(v.weak_text_color(), v.panel_fill);
            let ratio = contrast_ratio(effective, v.panel_fill);
            assert!(
                ratio >= AA_TEXT,
                "dark_mode={dark}: {ratio:.2}:1 < {AA_TEXT}:1"
            );
        }
    }

    /// 控えめな文字色は、帯（faint）・選択行・パネルのどの上でも AA を満たす（DP-UI-5）。
    /// `weak_text_color` は faint の上（ダーク 3.56:1）と選択行の上（同 3.83:1）で足りない。
    #[test]
    fn subdued_text_meets_aa_on_panel_faint_and_selected_row() {
        for (dark, v) in themes() {
            let fg = subdued_text_color(dark);
            for (name, bg) in [
                ("panel", v.panel_fill),
                ("faint", v.faint_bg_color),
                ("selected", selected_row_fill(dark)),
            ] {
                let ratio = contrast_ratio(fg, bg);
                assert!(
                    ratio >= AA_TEXT,
                    "dark_mode={dark} on {name}: {ratio:.2}:1 < {AA_TEXT}:1"
                );
            }
        }
    }

    /// 見出し（控えめ）と本文の濃淡の差を残す: 控えめな色は本文色より暗い（ダーク）か同じ以下の
    /// 明るさ側にとどまり、同一にはならない側へ寄せすぎない。
    #[test]
    fn subdued_text_is_not_brighter_than_body_text_in_dark() {
        let v = dark_visuals();
        let body = v.text_color();
        let subdued = subdued_text_color(true);
        assert!(
            subdued.r() <= body.r() && subdued != body,
            "控えめな色 {subdued:?} が本文色 {body:?} より明るいか同じ"
        );
    }

    #[test]
    fn input_error_stroke_meets_non_text_contrast_on_field_background() {
        // 欄（TextEdit）の背景は extreme_bg_color。
        for (dark, v) in themes() {
            let ratio = contrast_ratio(input_error_stroke(dark), v.extreme_bg_color);
            assert!(
                ratio >= AA_NON_TEXT,
                "dark_mode={dark}: {ratio:.2}:1 < {AA_NON_TEXT}:1"
            );
        }
    }

    #[test]
    fn processing_file_text_meets_aa_on_panel() {
        // gray(85) はテーマ非依存の直書きだった。ライトは通るがダークで 2.31:1 に沈む。
        for (dark, v) in themes() {
            let ratio = contrast_ratio(processing_file_color(dark), v.panel_fill);
            assert!(
                ratio >= AA_TEXT,
                "dark_mode={dark}: {ratio:.2}:1 < {AA_TEXT}:1"
            );
        }
    }

    #[test]
    fn regex_error_text_meets_aa_on_its_own_box() {
        // エラー枠は自前の背景を敷くため、パネル背景ではなくその背景で評価する。
        for dark in [false, true] {
            let (fg, bg) = regex_error_colors(dark);
            let ratio = contrast_ratio(fg, bg);
            assert!(
                ratio >= AA_TEXT,
                "dark_mode={dark}: {ratio:.2}:1 < {AA_TEXT}:1"
            );
        }
    }

    /// 進捗バーはテキストを乗せず塗りのみで進捗を示す（`app.rs` 参照。件数は
    /// バー外の独立したラベルに出す）。そのため未達部分（`extreme_bg_color`）との
    /// 差が WCAG 1.4.11（非テキスト UI 要素 3:1）を満たす必要がある。
    ///
    /// 旧実装（塗りにテキストを重ねる方式）は `search_button_colors` と別の
    /// 専用の塗り色（ライトで `rgb(0,180,135)`）を持っていたが、
    /// `extreme_bg_color`（ライト `rgb(233,233,238)`）との比は 2.20:1 で
    /// このテストの基準を満たしていなかった（黒文字を乗せる前提の色選定だった
    /// ため、その観点のテストが無かった＝テストの穴）。`search_button_colors`
    /// への統一で `rgb(0,145,100)`（比 3.31:1）になり解消される。
    #[test]
    fn progress_bar_fill_distinguishable_from_track() {
        for (dark, v) in themes() {
            let fill = progress_bar_fill_color(dark);
            let ratio = contrast_ratio(fill, v.extreme_bg_color);
            assert!(
                ratio >= AA_NON_TEXT,
                "dark_mode={dark}: {ratio:.2}:1 < {AA_NON_TEXT}:1 — 塗りがトラックから見分けられない"
            );
        }
    }

    #[test]
    fn search_button_label_meets_aa_on_its_fill() {
        // アプリで最も重要なボタン。塗りを CUD 緑に固定しているぶん、
        // 文字色側で AA を確保する必要がある。
        for dark in [false, true] {
            let (fg, fill) = search_button_colors(dark);
            let ratio = contrast_ratio(fg, fill);
            assert!(
                ratio >= AA_TEXT,
                "dark_mode={dark}: {ratio:.2}:1 < {AA_TEXT}:1"
            );
        }
    }

    #[test]
    fn hyperlink_text_meets_aa_on_panel() {
        // app.rs の「🔍 ドリルダウン中: N ファイル」がこの色を使う。
        for (dark, v) in themes() {
            let ratio = contrast_ratio(v.hyperlink_color, v.panel_fill);
            assert!(
                ratio >= AA_TEXT,
                "dark_mode={dark}: {ratio:.2}:1 < {AA_TEXT}:1"
            );
        }
    }

    #[test]
    fn warning_status_text_meets_aa_on_panel() {
        // app.rs のステータスバーは入力検証メッセージ（UNC 拒否・フォルダ不在・
        // パターン未入力）の唯一の通知経路。ここが読めないと検証結果が伝わらない。
        for (dark, v) in themes() {
            let ratio = contrast_ratio(v.warn_fg_color, v.panel_fill);
            assert!(
                ratio >= AA_TEXT,
                "dark_mode={dark}: {ratio:.2}:1 < {AA_TEXT}:1"
            );
        }
    }

    #[test]
    fn body_text_meets_aa_on_both_row_backgrounds() {
        // 本文色は Visuals から読む。ダークの修正は fg_stroke 自体を動かすため、
        // gray(140) 等を直書きすると期待値が黙って陳腐化する。
        for (dark, v) in themes() {
            for (name, bg) in [("even", v.panel_fill), ("odd", v.faint_bg_color)] {
                let ratio = contrast_ratio(v.text_color(), bg);
                assert!(
                    ratio >= AA_TEXT,
                    "dark_mode={dark} row={name}: {ratio:.2}:1 < {AA_TEXT}:1"
                );
            }
        }
    }

    #[test]
    fn striped_rows_stay_distinguishable_from_panel() {
        for (dark, v) in themes() {
            let ratio = contrast_ratio(v.faint_bg_color, v.panel_fill);
            assert!(
                ratio >= MIN_STRIPE,
                "dark_mode={dark}: 縞とパネルの差 {ratio:.3}:1 < {MIN_STRIPE}:1 — 縞が見えない"
            );
        }
    }

    #[test]
    fn highlight_text_meets_aa_over_both_row_backgrounds() {
        for (dark, v) in themes() {
            let (fg, bg) = highlight_colors(dark);
            // ハイライト背景は半透明。結果テーブルの偶数行(panel_fill)と
            // 奇数行(faint_bg_color)の両方に載るため、双方で検証する。
            for (name, backdrop) in [("even", v.panel_fill), ("odd", v.faint_bg_color)] {
                let effective = blend_over(bg, backdrop);
                let ratio = contrast_ratio(fg, effective);
                assert!(
                    ratio >= AA_TEXT,
                    "dark_mode={dark} row={name}: {ratio:.2}:1 < {AA_TEXT}:1 (合成後の背景 {effective:?})"
                );
            }
        }
    }

    /// 選択行: 本文が AA、ハイライトの文字が選択行の上で AA、縞・パネルと区別できる。
    #[test]
    fn selected_row_keeps_text_readable_and_is_distinguishable() {
        for (dark, v) in themes() {
            let sel = selected_row_fill(dark);
            let body = contrast_ratio(v.text_color(), sel);
            assert!(
                body >= AA_TEXT,
                "dark_mode={dark}: 本文 {body:.2}:1 < {AA_TEXT}:1"
            );
            let (fg, bg) = highlight_colors(dark);
            let effective = blend_over(bg, sel);
            let hl = contrast_ratio(fg, effective);
            assert!(
                hl >= AA_TEXT,
                "dark_mode={dark}: ハイライト {hl:.2}:1 < {AA_TEXT}:1（合成後の背景 {effective:?}）"
            );
            // パネル（偶数行）とは輝度差 MIN_STRIPE 以上で区別する。
            // 縞（奇数行）の上では、輝度差だけでも両立はする（例: ダークの (37,39,52) は本文 gray160 に
            // 5.66:1、パネルに 1.163:1、縞に 1.158:1）。ただしそれは偶数行と奇数行の中間の輝度になり、
            // 行の区別がかえって曖昧になる。そこで、ダークは縞より暗く青みのある色を採り、
            // 輝度差か青みの差のどちらかで区別する（どちらでも、行頭のバーが色に依らない目印になる）。
            // 青みの閾値 20 は、縞（48,50,58）の青み 9 に対し、肉眼で色相の違いが分かる最小の目安として
            // 置いた経験値（現在の選択色は 30 以上離れている。下限の厳密な根拠は無い）。
            let d = contrast_ratio(sel, v.panel_fill);
            assert!(
                d >= MIN_STRIPE,
                "dark_mode={dark}: 選択行とパネルの差 {d:.3}:1 < {MIN_STRIPE}:1"
            );
            let tint = |c: Color32| i32::from(c.b()) - (i32::from(c.r()) + i32::from(c.g())) / 2;
            let on_stripe = contrast_ratio(sel, v.faint_bg_color);
            let tint_gap = tint(sel) - tint(v.faint_bg_color);
            assert!(
                on_stripe >= MIN_STRIPE || tint_gap >= 20,
                "dark_mode={dark}: 選択行と縞の差（輝度 {on_stripe:.3}:1、青み {tint_gap}）が足りない"
            );
        }
    }

    /// 条件チップは、文字が塗りの上で AA（4.5:1）、変更ありの枠がパネル背景から 3:1 以上。
    /// 変更なしの枠も、輪郭として同じ 3:1 を満たす。
    #[test]
    fn chip_colors_meet_contrast() {
        for (dark, v) in themes() {
            for modified in [false, true] {
                let (fg, fill, stroke) = chip_colors(dark, modified);
                let text = contrast_ratio(fg, fill);
                assert!(
                    text >= AA_TEXT,
                    "dark_mode={dark} modified={modified}: 文字 {text:.2}:1 < {AA_TEXT}:1"
                );
                let outline = contrast_ratio(stroke, v.panel_fill);
                assert!(
                    outline >= AA_NON_TEXT,
                    "dark_mode={dark} modified={modified}: 枠 {outline:.2}:1 < {AA_NON_TEXT}:1"
                );
            }
        }
    }

    /// 形式バッジは、文字が塗りの上で AA（4.5:1）。5 種すべて、ライト・ダークの両方。
    #[test]
    fn format_badge_colors_meet_contrast() {
        for dark in [false, true] {
            for label in ["XLS", "DOC", "PPT", "PDF", "TXT"] {
                let (fg, fill) = format_badge_colors(label, dark);
                let ratio = contrast_ratio(fg, fill);
                assert!(
                    ratio >= AA_TEXT,
                    "dark_mode={dark} {label}: {ratio:.2}:1 < {AA_TEXT}:1"
                );
            }
        }
    }

    /// 変更ありのチップは、変更なしと塗りか枠の色が違う（色だけに頼らない ● の補助として、
    /// 少なくとも色でも見分けられること）。
    #[test]
    fn chip_colors_differ_when_modified() {
        for dark in [false, true] {
            assert_ne!(chip_colors(dark, false), chip_colors(dark, true));
        }
    }
}
