//! 起動に失敗したときの知らせ方（`ARCHITECTURE.md` DP-UI-13）。

/// ダイアログに出す文章。`started` はアプリを作り始めたか。OpenGL 系のエラーは起動後の
/// 描画でも返るので、要件を添えるのは作り始める前の失敗だけにする。
fn message(error: &eframe::Error, started: bool) -> String {
    let explanation = match error {
        eframe::Error::OpenGL(_)
        | eframe::Error::Glutin(_)
        | eframe::Error::NoGlutinConfigs(..)
            if !started =>
        {
            "OfficeGrep を起動できませんでした。\n\n\
             画面の描画には OpenGL 2.0 以上が必要です。仮想マシンなど、GPU が使えない環境では\
             起動できないことがあります。グラフィックス ドライバーの更新で直る場合もあります。"
        }
        _ => "OfficeGrep でエラーが起きたため終了します。",
    };
    format!("{explanation}\n\n詳細: {error}")
}

/// 失敗をダイアログで知らせる。コンソールを持たないので、出さないと画面には何も出ない。
pub fn show(error: &eframe::Error, started: bool) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("OfficeGrep")
        .set_description(message(error, started))
        .show();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opengl_failure_states_the_requirement_and_the_cause() {
        let cause = eframe::egui_glow::PainterError::from("no gl".to_string());

        let text = message(&eframe::Error::OpenGL(cause), false);

        assert!(text.contains("起動できませんでした"), "{text}");
        assert!(text.contains("OpenGL 2.0"), "{text}");
        assert!(text.contains("no gl"), "{text}");
    }

    #[test]
    fn other_failure_does_not_blame_graphics() {
        let text = message(&eframe::Error::AppCreation("boom".into()), false);

        assert!(text.contains("終了します"), "{text}");
        assert!(text.contains("boom"), "{text}");
        assert!(!text.contains("OpenGL"), "{text}");
    }

    #[test]
    fn gl_error_after_start_does_not_state_the_requirement() {
        let cause = eframe::egui_glow::PainterError::from("swap failed".to_string());

        let text = message(&eframe::Error::OpenGL(cause), true);

        assert!(text.contains("終了します"), "{text}");
        assert!(text.contains("swap failed"), "{text}");
        assert!(!text.contains("OpenGL 2.0"), "{text}");
    }
}
