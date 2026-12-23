#![forbid(unsafe_code)]
mod app;
mod demo;
mod style;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]).with_min_inner_size([1024.0, 600.0]).with_title("Sidequest Mail"),
        ..Default::default()
    };
    eframe::run_native("Sidequest Mail", options, Box::new(|_cc| {
            // GARDEN_DB=<file> opens an encrypted mailbox behind an unlock screen; otherwise demo data.
            let mut app = match std::env::var_os("GARDEN_DB") {
                Some(path) => app::GardenApp::locked(path.into()),
                None => app::GardenApp::new(),
            };
            // Optional: start in a given theme, e.g. GARDEN_THEME=fantasy-rpg
            if let Ok(id) = std::env::var("GARDEN_THEME") {
                app.set_theme(&id);
            }
            Ok(Box::new(app))
        }))
}
