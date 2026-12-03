#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod config;
mod icons;
mod theme;
mod tray;
mod win_opt;
mod yandex;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Яндекс Музыка Lite")
            .with_decorations(false)
            .with_resizable(true)
            .with_inner_size([440.0, 680.0])
            .with_min_inner_size([380.0, 520.0])
            .with_icon(tray::egui_app_icon()),
        ..Default::default()
    };

    eframe::run_native(
        "ym-lite",
        options,
        Box::new(|cc| Ok(Box::new(app::YmLiteApp::new(cc)))),
    )
}
