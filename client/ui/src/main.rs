#![forbid(unsafe_code)]
mod app;
mod demo;
mod net;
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
            } else {
                use garden_core::paths::{self, Location, Start};
                match paths::start_here() {
                    // Already settled: an earlier choice, or an explicit portable.txt beside the program.
                    Start::Ready(loc) => match paths::ensure(&loc) {
                        Ok(()) => {
                            let drives = paths::drives();
                            let mut a = app::GardenApp::locked(loc.mailbox());
                            let on_drive = matches!(loc, Location::Portable(_)) || paths::on_drive(loc.dir(), &drives).is_some();
                            let (exe, user) = paths::context_here();
                            a.set_choice_context(exe, user, drives);
                            a.set_portable(on_drive, loc.dir().to_string_lossy().into_owned());
                            a
                        }
                        Err(_) => app::GardenApp::new(),
                    },
                    // First run (or the chosen folder is gone): ask. Nothing is picked for the person.
                    Start::Choose(info) => app::GardenApp::choosing(info),
                }
            };
            // Optional: start in a given theme, e.g. GARDEN_THEME=fantasy-rpg
            if let Ok(id) = std::env::var("GARDEN_THEME") {
                app.set_theme(&id);
            }
            Ok(Box::new(app))
        }))
}
