//! Eject an account to a file, import one back, and sign in again after an import.
use super::online::{AddUi, Event};
use super::*;
use garden_core::eject::{self, Summary};
use garden_core::{accounts, dates};

#[derive(Default)]
pub(super) struct EjectUi {
    pub account_id: i64,
    pub address: String,
    pub dir: String,
    pub pass: String,
    pub pass2: String,
    pub busy: bool,
    pub error: Option<String>,
    /// Set once the file is saved and verified.
    pub saved: Option<(PathBuf, Summary)>,
    pub confirmed: bool,
}

impl Drop for EjectUi {
    fn drop(&mut self) {
        self.pass.zeroize();
        self.pass2.zeroize();
    }
}

impl GardenApp {
    pub(super) fn open_eject(&mut self, account_id: i64) {
        if !self.can_connect() {
            return;
        }
        let Some(a) = self.accounts.iter().find(|a| a.id == account_id) else { return };
        let dir = self.db_path.as_deref().and_then(Path::parent).map(|d| d.join("ejected").display().to_string()).unwrap_or_default();
        self.settings_open = false;
        let mut e = EjectUi::default();
        (e.account_id, e.address, e.dir) = (account_id, a.address.clone(), dir);
        self.online.eject = Some(e);
    }

    pub(super) fn start_export(&mut self, ctx: &egui::Context) {
        let (Some(key), Some(db)) = (self.online.key.clone(), self.db_path.clone()) else { return };
        let Some(e) = self.online.eject.as_mut() else { return };
        if e.pass != e.pass2 {
            e.error = Some("The two passphrases do not match.".into());
            return;
        }
        if !e.pass.is_empty() && e.pass.chars().count() < 8 {
            e.error = Some("Use at least 8 characters, or leave it empty for no passphrase.".into());
            return;
        }
        let dir = PathBuf::from(e.dir.trim());
        if dir.as_os_str().is_empty() {
            e.error = Some("Choose a folder to save it in.".into());
            return;
        }
        e.error = None;
        e.busy = true;
        let (id, pass) = (e.account_id, if e.pass.is_empty() { None } else { Some(zeroize::Zeroizing::new(e.pass.clone())) });
        let name = eject::file_name(&e.address, &dates::iso_day(now()));
        let (tx, ctx) = (self.online.tx(), ctx.clone());
        std::thread::spawn(move || {
            let result = (|| {
                std::fs::create_dir_all(&dir).map_err(|e| format!("could not make that folder: {e}"))?;
                let conn = store::open_with(&db, &key).map_err(|e| e.to_string())?;
                let path = dir.join(name);
                let s = eject::export_account(&conn, id, &path, pass.as_deref().map(String::as_str), now()).map_err(|e| e.to_string())?;
                Ok((path, s))
            })();
            let _ = tx.send(Event::Ejected { result });
            ctx.request_repaint();
        });
    }

    pub(super) fn eject_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(e) = self.online.eject.as_mut() else { return };
        let (mut open, mut save, mut remove, mut again) = (true, false, false, false);
        egui::Window::new("Eject account").anchor(Align2::CENTER_CENTER, [0.0, 0.0]).open(&mut open).collapsible(false).resizable(false).default_width(500.0).show(ctx, |ui| {
            ui.label(format!("Eject takes {} off this computer. First it saves the account (all its mail and its drafts) to a file.", e.address));
            ui.add_space(4.0);
            ui.label(egui::RichText::new("This is not a delete. Import the file from Add an account, here or on another computer, and it comes back. Without the file it can't. Your mail stays with your provider either way. Your password is never put in the file.").size(12.0).color(p.weak));
            ui.add_space(8.0);
            match &e.saved {
                None => {
                    egui::Grid::new("eject-form").num_columns(2).spacing([PAD, 8.0]).show(ui, |ui| {
                        ui.label("Save in folder");
                        ui.add_sized([340.0, 32.0], egui::TextEdit::singleline(&mut e.dir).vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)));
                        ui.end_row();
                        ui.label("Passphrase");
                        ui.add_sized([340.0, 32.0], egui::TextEdit::singleline(&mut e.pass).id(egui::Id::new("eject-pass")).password(true).hint_text("Optional").vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)));
                        ui.end_row();
                        ui.label("Again");
                        ui.add_sized([340.0, 32.0], egui::TextEdit::singleline(&mut e.pass2).id(egui::Id::new("eject-pass2")).password(true).vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)));
                        ui.end_row();
                    });
                    let note = if e.pass.is_empty() { "No passphrase: the file holds your mail readable by anyone who gets it. Keep it somewhere safe." } else { "The file is encrypted. There is no way to recover it if you forget the passphrase." };
                    ui.label(egui::RichText::new(note).size(12.0).color(p.weak));
                    ui.add_space(8.0);
                    if ui.add_enabled(!e.busy, egui::Button::new(if e.busy { "Saving…" } else { "Save my data" })).clicked() {
                        save = true;
                    }
                }
                Some((path, s)) => {
                    ui.label(format!("Saved and checked: {} messages and {} drafts, {}.", s.messages, s.drafts, limits::fmt_bytes(s.bytes)));
                    ui.label(egui::RichText::new(path.display().to_string()).size(12.0).color(p.accent));
                    ui.add_space(8.0);
                    ui.checkbox(&mut e.confirmed, "I have the file and I know where it is.");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(e.confirmed, egui::Button::new("Remove account from this computer")).clicked() {
                            remove = true;
                        }
                        if ui.button("Keep the account").clicked() {
                            again = true;
                        }
                    });
                }
            }
            if let Some(err) = &e.error {
                ui.add_space(8.0);
                ui.colored_label(style::readable(Color32::from_rgb(230, 80, 80), p.surface, p.text), err);
            }
        });
        let mut close = !open && !self.online.eject.as_ref().is_some_and(|e| e.busy);
        if save {
            self.start_export(ctx);
        }
        if remove {
            if let (Some(conn), Some(e)) = (&self.conn, &self.online.eject) {
                match accounts::remove_account(conn, e.account_id) {
                    Ok(()) => {
                        self.online.health.remove(&e.account_id);
                        self.online.note = Some(format!("{} was ejected. Import the file to bring it back.", e.address));
                        // Give the disk space back when there is room to do it safely.
                        if let (Some(key), Some(db)) = (self.online.key.clone(), self.db_path.clone()) {
                            std::thread::spawn(move || {
                                if let Ok(c) = store::open_with(&db, &key) {
                                    let _ = eject::reclaim_space(&c, &db);
                                }
                            });
                        }
                        close = true;
                    }
                    Err(err) => {
                        if let Some(e) = self.online.eject.as_mut() {
                            e.error = Some(err.to_string());
                        }
                    }
                }
                self.reload_accounts();
            }
        }
        if again {
            close = true;
        }
        if close {
            self.online.eject = None;
            for id in ["eject-pass", "eject-pass2"] {
                egui::text_edit::TextEditState::default().store(ctx, egui::Id::new(id));
            }
        }
    }

    /// Import an ejected account from a file. Works offline: it only reads a file.
    pub(super) fn start_import(&mut self, ctx: &egui::Context) {
        let (Some(key), Some(db)) = (self.online.key.clone(), self.db_path.clone()) else { return };
        let Some(add) = self.online.add.as_mut() else { return };
        let path = PathBuf::from(add.import_path.trim());
        if path.as_os_str().is_empty() {
            add.error = Some("Type the path of the account file.".into());
            return;
        }
        add.error = None;
        add.importing = true;
        let pass = if add.import_pass.is_empty() { None } else { Some(zeroize::Zeroizing::new(add.import_pass.clone())) };
        let (tx, ctx) = (self.online.tx(), ctx.clone());
        std::thread::spawn(move || {
            let result = (|| {
                let mut conn = store::open_with(&db, &key).map_err(|e| e.to_string())?;
                eject::import_account(&mut conn, &path, pass.as_deref().map(String::as_str)).map_err(|e| e.to_string())
            })();
            let _ = tx.send(Event::Imported { result });
            ctx.request_repaint();
        });
    }

    /// After an import (or any time an account has no sign-in): ask for the password again.
    pub(super) fn open_sign_in(&mut self, account_id: i64) {
        let Some(a) = self.accounts.iter().find(|a| a.id == account_id) else { return };
        let Some(kind) = garden_core::accounts::ProviderKind::from_code(&a.kind) else { return };
        self.settings_open = false;
        let mut add = AddUi::default();
        (add.kind, add.address, add.existing) = (Some(kind), a.address.clone(), Some(account_id));
        self.online.add = Some(add);
    }
}
