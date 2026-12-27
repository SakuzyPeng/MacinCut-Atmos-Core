#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod editor;
mod jobs;
mod model;
mod sidebar;
mod theme;
mod timeline;
mod wave;

use eframe::egui;
use std::path::PathBuf;

fn main() -> eframe::Result {
    let files = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("com.sakuzypeng.macincut")
            .with_title("MacinCut")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
                    .expect("bundled MacinCut icon"),
            )
            .with_inner_size([1080., 710.])
            .with_min_inner_size([936., 600.])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "MacinCut",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(app::App::new(files)))
        }),
    )
}
