//! UI ウィジェット群 — AppState に依存しない egui 描画ヘルパ。
//! app.rs の肥大化解消のため抽出（Phase 3a）。

use egui::text::{LayoutJob, TextFormat};
use egui::{FontFamily, FontId, Ui};

/// 入力欄の内側の余白。egui 0.37 の既定は `button_padding` から取るので、それを 0.36 の値に固定した
/// （`ARCHITECTURE.md` DP-UI-10）ままだと縦が 1 になり、欄が 2pt 低くなる。
const TEXT_EDIT_MARGIN: egui::Margin = egui::Margin::symmetric(4, 2);

/// `\x01キーワード\x02` マーカーを LayoutJob のインラインハイライトに変換する。
/// ダーク/ライトテーマに応じてハイライト色を切り替える。
/// マーカーに制御文字（\x01/\x02）を使うのは、ユーザー文字列に含まれうる「【】」との衝突を避けるため。
pub fn build_highlight_job(text: &str, visuals: &egui::Visuals) -> LayoutJob {
    let mut job = LayoutJob::default();

    let normal_fmt = TextFormat {
        font_id: FontId::new(crate::theme::TABLE_FONT_SIZE, FontFamily::Proportional),
        color: visuals.text_color(),
        ..Default::default()
    };

    let (hl_color, hl_bg) = crate::theme::highlight_colors(visuals.dark_mode);

    let hl_fmt = TextFormat {
        font_id: FontId::new(crate::theme::TABLE_FONT_SIZE, FontFamily::Proportional),
        color: hl_color,
        background: hl_bg,
        underline: egui::Stroke::new(1.5_f32, hl_color), // 改善B: 下線追加（WCAG 1.4.1 対応）
        ..Default::default()
    };

    let mut remaining = text;
    loop {
        match remaining.find('\x01') {
            None => {
                job.append(remaining, 0.0, normal_fmt.clone());
                break;
            }
            Some(start) => {
                if start > 0 {
                    job.append(&remaining[..start], 0.0, normal_fmt.clone());
                }
                remaining = &remaining[start + 1..];

                match remaining.find('\x02') {
                    None => {
                        job.append(remaining, 0.0, normal_fmt.clone());
                        break;
                    }
                    Some(end) => {
                        job.append(&remaining[..end], 0.0, hl_fmt.clone());
                        remaining = &remaining[end + 1..];
                    }
                }
            }
        }
    }

    job
}

/// 一覧の行用。改行（`\r\n`・`\n`・`\r`）を空白 1 つにして 1 行で描く。
/// 行の高さに収まらない 2 行目以降が、行の下端で切れて見えるのを防ぐ（`src/pdf.rs` と同じ置き換え）。
/// 詳細ペインは改行を残すので `build_highlight_job` をそのまま使う。
pub fn build_row_highlight_job(text: &str, visuals: &egui::Visuals) -> LayoutJob {
    let one_line = text.replace("\r\n", " ").replace(['\n', '\r'], " ");
    build_highlight_job(&one_line, visuals)
}

/// IME 対応テキスト入力フィールド。lock_focus + gained_focus リセットを集約。
/// lock_focus(true) は「このウィジェットがフォーカスを手放さない」という egui の機能で、
/// 変換中に Tab を押しても次ウィジェットにフォーカスが移らないことを動作確認済み。
/// handle_input_field_enter は借用制約（value と state の同時 &mut 不可）のため呼び出し側で行う。
pub fn ime_text_field(
    ui: &mut Ui,
    value: &mut String,
    ime_composing: &mut bool,
    ime_committed_this_frame: &mut bool,
    width: f32,
    hint: &str,
) -> egui::Response {
    ime_text_field_inner(
        ui,
        None,
        value,
        ime_composing,
        ime_committed_this_frame,
        width,
        hint,
    )
}

/// `ime_text_field` の id 固定版。同じ親 UI で、欄より前に条件付きで出入りする部品（「×」など）が
/// あるときに使う。自動 id は「その UI に何個の部品を置いたか」で決まるため、前の部品が
/// 増減すると欄の id がずれ、egui が別の部品と見なしてフォーカスが外れる（1 文字打つたびに外れる）。
/// id は UI の階層に依らない絶対 id（`Id::unique("…")`）を渡す。
pub fn ime_text_field_with_id(
    ui: &mut Ui,
    id: egui::Id,
    value: &mut String,
    ime_composing: &mut bool,
    ime_committed_this_frame: &mut bool,
    width: f32,
    hint: &str,
) -> egui::Response {
    ime_text_field_inner(
        ui,
        Some(id),
        value,
        ime_composing,
        ime_committed_this_frame,
        width,
        hint,
    )
}

fn ime_text_field_inner(
    ui: &mut Ui,
    id: Option<egui::Id>,
    value: &mut String,
    ime_composing: &mut bool,
    ime_committed_this_frame: &mut bool,
    width: f32,
    hint: &str,
) -> egui::Response {
    let mut edit = egui::TextEdit::singleline(value)
        .margin(TEXT_EDIT_MARGIN)
        .desired_width(width)
        .hint_text(hint)
        .lock_focus(*ime_composing);
    if let Some(id) = id {
        edit = edit.id(id);
    }
    let resp = ui.add(edit);
    // サードパーティ IME が Disabled を発行しないケースへの防御
    if resp.gained_focus() {
        *ime_composing = false;
        *ime_committed_this_frame = false;
    }
    resp
}

/// IME なしテキスト入力フィールド。handle_input_field_enter は呼び出し側で行う。
/// ファイル名フィルタ・日付・数値など日本語入力頻度が低いフィールド用（lock_focus なし）。
pub fn text_field(ui: &mut Ui, value: &mut String, width: f32, hint: &str) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .margin(TEXT_EDIT_MARGIN)
            .desired_width(width)
            .hint_text(hint),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXCERPT: &str = "\x01住所\x02（例）\r\n　東京都千代田区\n\x01永田町\x02\r1-X-X";

    /// セクションを（文字列, ハイライトか）に直す。ハイライトは背景色の有無で見分ける。
    fn sections(job: &LayoutJob) -> Vec<(String, bool)> {
        job.sections
            .iter()
            .map(|s| {
                (
                    job.text[s.byte_range.start.0..s.byte_range.end.0].to_owned(),
                    s.format.background != egui::Color32::TRANSPARENT,
                )
            })
            .collect()
    }

    #[test]
    fn row_job_replaces_each_line_break_with_one_space_and_keeps_highlights() {
        let job = build_row_highlight_job(EXCERPT, &egui::Visuals::light());
        assert!(!job.text.contains('\n') && !job.text.contains('\r'));
        // \r\n は空白 1 つ、\n・\r もそれぞれ空白 1 つ。前後の文字は残る。
        assert_eq!(job.text, "住所（例） 　東京都千代田区 永田町 1-X-X");
        let hl: Vec<String> = sections(&job)
            .into_iter()
            .filter(|(_, h)| *h)
            .map(|(t, _)| t)
            .collect();
        assert_eq!(hl, ["住所", "永田町"], "改行の後ろのハイライトも残る");
    }

    #[test]
    fn plain_job_keeps_line_breaks() {
        let job = build_highlight_job(EXCERPT, &egui::Visuals::light());
        assert!(job.text.contains('\n'), "詳細ペイン用は改行を残す");
    }
}
