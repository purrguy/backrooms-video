mod app;
mod audio;
mod decode;
mod export;
mod sim;

use std::path::PathBuf;

fn main() -> eframe::Result {
    let initial = std::env::args().nth(1).map(PathBuf::from);

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Backrooms Video")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Backrooms Video",
        options,
        Box::new(move |cc| {
            app::install_style(&cc.egui_ctx);
            Ok(Box::new(app::App::new(initial)))
        }),
    )
}
