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
            // Where the mailbox lives: GARDEN_DB=<file> if given; otherwise next to the program in
            // portable mode (a `portable.txt` file or `sidequest-data` folder beside it, e.g. on a
            // USB stick); otherwise the usual per-user folder. GARDEN_DEMO=1 shows demo data.
            let explicit = std::env::var_os("GARDEN_DB").map(std::path::PathBuf::from);
            let mut app = if std::env::var_os("GARDEN_DEMO").is_some() {
                app::GardenApp::new()
            } else if let Some(path) = explicit {
                app::GardenApp::locked(path)
            } else if let Some(loc) = garden_core::paths::locate_here() {
                match garden_core::paths::ensure(&loc) {
                    Ok(()) => {
                        let mut a = app::GardenApp::locked(loc.mailbox());
                        a.set_portable(loc.is_portable(), loc.dir().to_string_lossy().into_owned());
                        a
                    }
                    Err(_) => app::GardenApp::new(),
                }
            } else {
                app::GardenApp::new()
            };
            // Optional: start in a given theme, e.g. GARDEN_THEME=fantasy-rpg
            if let Ok(id) = std::env::var("GARDEN_THEME") {
                app.set_theme(&id);
            }
            Ok(Box::new(app))
        }))
}
