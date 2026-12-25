mod app;
mod editor;
mod format;
mod models_window;
mod multiline;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt::init();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([800.0, 500.0]),
        ..Default::default()
    };
    eframe::run_native(
        "rspice",
        options,
        Box::new(|_cc| Ok(Box::new(app::RspiceApp::default()))),
    )
}
