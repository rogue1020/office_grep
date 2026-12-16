#![windows_subsystem = "windows"]

mod app;
mod detail_pane;
mod input_panel;
mod results_toolbar;
mod results_view;
mod startup_error;
#[cfg(test)]
mod test_support;
mod theme;
mod widgets;

use app::{DEFAULT_WINDOW_SIZE, MIN_WINDOW_SIZE, OfficeGrepApp};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OfficeGrep")
            .with_inner_size(DEFAULT_WINDOW_SIZE)
            .with_min_inner_size(MIN_WINDOW_SIZE)
            .with_drag_and_drop(true),
        ..Default::default()
    };

    // アプリを作り始めたか。作る前の描画の失敗だけを「起動できない」と知らせる（DP-UI-13）
    let mut started = false;
    let result = eframe::run_native(
        "OfficeGrep",
        options,
        Box::new(|cc| {
            started = true;
            egui_extras::install_image_loaders(&cc.egui_ctx);
            Ok(Box::new(OfficeGrepApp::new(cc)))
        }),
    );
    if let Err(error) = &result {
        startup_error::show(error, started);
    }
    result
}
