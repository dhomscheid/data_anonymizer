mod anonymize;
mod app;
mod document;
mod document_ui;
mod export;
mod import;
mod pdf;
mod settings;
mod word;
mod xml;

use std::path::PathBuf;

use app::DataViewerApp;

fn main() -> eframe::Result {
    let initial_path = std::env::args_os().nth(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Data Anonymizer")
            .with_app_id("data_anonymizer")
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([760.0, 480.0]),
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        "Data Anonymizer",
        options,
        Box::new(move |creation_context| {
            let mut app = DataViewerApp::new(creation_context);
            if let Some(path) = initial_path {
                app.open_path(path, &creation_context.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    )
}
