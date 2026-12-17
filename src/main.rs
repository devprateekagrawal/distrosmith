#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app;
mod backend;
mod model;

use app::DistroSmithApp;
use eframe::egui;

fn main() -> eframe::Result<()> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("assets/icon.png is a valid PNG");

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("DistroSmith")
            .with_icon(icon)
            .with_inner_size([900.0, 660.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };

    eframe::run_native(
        "DistroSmith",
        options,
        Box::new(|cc| Ok(Box::new(DistroSmithApp::new(&cc.egui_ctx)))),
    )
}
