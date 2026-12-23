mod eject_ui;
mod online;

use crate::demo;
use crate::style::{self, Palette};
use eframe::egui::{self, Align, Align2, Color32, FontId, Frame, Layout, Margin, Pos2, Rect, Sense, TextStyle, Ui, text::LayoutJob, vec2};
use garden_core::compose::{self, Draft};
use garden_core::limits;
use garden_core::paths::{self, ChooseInfo, Drive};
use garden_core::prefs::{self, Prefs};
use garden_core::quotes::{self, Quote};
use garden_core::reader::{self, AccountView};
use garden_core::rusqlite::Connection;
use garden_core::store::{self, Protection};
use garden_core::theme::{BUILTIN, Labels, Theme};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zeroize::Zeroize;

// Everything is laid out on an 8px grid with fixed sizes, so nothing jitters or wraps.
const TOP_H: f32 = 48.0;
const STATUS_H: f32 = 32.0;
const SIDE_W: f32 = 240.0;
const LIST_W: f32 = 376.0;
const ACCOUNT_H: f32 = 56.0;
const FOLDER_H: f32 = 32.0;
const LIST_HEAD_H: f32 = 48.0;
const ROW_H: f32 = 72.0;
const PAD: f32 = 16.0;

struct Compose {
    /// The draft this was opened from or last saved as.
    draft_id: Option<i64>,
    from: usize,
    to: String,
    subject: String,
    body: String,
}

#[allow(dead_code)] // shown/persisted once the outbox is wired to the store
struct LockState {
    path: PathBuf,
    pass: String,
    error: Option<String>,
    focused: bool,
}

/// First screen for a mailbox that has no passphrase (or does not exist yet).
struct Welcome {
    /// A mailbox already exists here (so this is "open", not "create").
    exists: bool,
    name: String,
    pass: String,
    pass2: String,
    error: Option<String>,
}

/// First-run screen: where should the data live? Nothing is chosen for the person.
struct Chooser {
    info: ChooseInfo,
    /// The folder being browsed; `None` shows the list of drives.
    browse: Option<PathBuf>,
    new_folder: String,
    error: Option<String>,
}

/// Settings > Storage. There is no limit unless the person switches one on.
#[derive(Default)]
struct StorageUi {
    cap_on: bool,
    cap_value: String,
    cap_unit: usize, // 0 MB, 1 GB, 2 TB
    keep_on: bool,
    keep_value: String,
    msg: Option<String>,
    /// (when measured, bytes used, bytes free on the drive)
    cache: Option<(std::time::Instant, u64, Option<u64>)>,
}

const UNITS: [&str; 3] = ["MB", "GB", "TB"];

/// Show a stored size in the biggest unit that gives a tidy number.
fn split_mb(mb: u64) -> (String, usize) {
    if mb >= 1024 * 1024 && mb.is_multiple_of(1024 * 1024) {
        ((mb / (1024 * 1024)).to_string(), 2)
    } else if mb >= 1024 && mb.is_multiple_of(1024) {
        ((mb / 1024).to_string(), 1)
    } else {
        (mb.to_string(), 0)
    }
}

enum PwAction {
    Add(String),
    Remove,
}

enum Action {
    Folder(usize, usize),
    Select(usize),
    Archive,
    ToggleOriginal,
    Reply,
    EditDraft,
    DeleteDraft,
    Hide(i64),
}

pub struct GardenApp {
    themes: Vec<(&'static str, Theme)>,
    current: usize,
    applied: Option<usize>,
    accounts: Vec<AccountView>,
    conn: Option<Connection>,
    lock: Option<LockState>,
    welcome: Option<Welcome>,
    db_path: Option<PathBuf>,
    guest: bool,
    storage: StorageUi,
    chooser: Option<Chooser>,
    drives: Vec<Drive>,
    choice_ctx: Option<(Option<PathBuf>, Option<PathBuf>)>,
    forget_msg: Option<String>,
    portable: Option<String>,
    prefs: Prefs,
    prefs_path: Option<PathBuf>,
    quote: Option<Quote>,
    settings_open: bool,
    /// The last time the person touched the window; drives the idle lock.
    last_activity: std::time::Instant,
    q_text: String,
    q_by: String,
    pw_new: String,
    pw_new2: String,
    pw_msg: Option<String>,
    pw_confirm_remove: bool,
    compose_error: Option<String>,
    pending_db: i64,
    /// Messages still waiting for their scam check (None = not looked yet).
    risk_waiting: Option<usize>,
    acct: usize,
    folder: usize,
    msg: Option<usize>,
    query: String,
    compose: Option<Compose>,
    online: online::Online,
}

/// Sub-folders of `dir` (hidden ones skipped), sorted, at most 500.
fn list_dirs(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)).map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).filter(|(n, _)| !n.starts_with('.')).collect())
        .unwrap_or_default();
    v.sort_by_key(|(n, _)| n.to_lowercase());
    v.truncate(500);
    v
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn shown_folder<'a>(name: &'a str, l: &'a Labels) -> &'a str {
    match name {
        "INBOX" => l.inbox_or("Inbox"),
        "Sent" => l.sent_or("Sent"),
        "Archive" => l.archive_or("Archive"),
        other => other,
    }
}

/// One line of text, cut with an ellipsis instead of wrapping.
fn line(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple(text.to_string(), font, color, width.max(1.0));
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    ui.painter().layout_job(job)
}

fn text_at(ui: &Ui, pos: Pos2, text: &str, font: FontId, color: Color32, width: f32) {
    let g = line(ui, text, font, color, width);
    ui.painter().galley(pos, g, color);
}

fn text_right(ui: &Ui, right_top: Pos2, text: &str, font: FontId, color: Color32) {
    let g = ui.painter().layout_no_wrap(text.to_string(), font, color);
    ui.painter().galley(Pos2::new(right_top.x - g.size().x, right_top.y), g, color);
}

fn avatar(ui: &Ui, center: Pos2, r: f32, initial: char, p: &Palette, font: FontId) {
    ui.painter().circle_filled(center, r, p.accent);
    ui.painter().text(center, Align2::CENTER_CENTER, initial.to_ascii_uppercase(), font, p.bg);
}

impl GardenApp {
    pub fn new() -> Self {
        let themes = BUILTIN.iter().map(|(id, src)| (*id, Theme::parse(src).expect("built-in theme is valid"))).collect();
        Self {
            themes,
            current: 0,
            applied: None,
            accounts: demo::accounts(),
            conn: None,
            lock: None,
            welcome: None,
            db_path: None,
            guest: false,
            storage: StorageUi::default(),
            chooser: None,
            drives: Vec::new(),
            choice_ctx: None,
            forget_msg: None,
            portable: None,
            prefs: Prefs::default(),
            prefs_path: None,
            quote: None,
            settings_open: false,
            last_activity: std::time::Instant::now(),
            q_text: String::new(),
            q_by: String::new(),
            pw_new: String::new(),
            pw_new2: String::new(),
            pw_msg: None,
            pw_confirm_remove: false,
            compose_error: None,
            pending_db: 0,
            risk_waiting: None,
            acct: 0,
            folder: 0,
            msg: Some(0),
            query: String::new(),
            compose: None,
            online: online::Online::default(),
        }
        .with_quote()
    }

    /// Pick the quote for this session (kept until the app closes) and remember it so the next
    /// start does not repeat it.
    fn with_quote(mut self) -> Self {
        self.next_quote();
        self
    }

    fn next_quote(&mut self) {
        self.quote = quotes::pick(&self.prefs.quotes, &self.prefs.last_quote, &mut quotes::os_random);
        if let Some(q) = &self.quote {
            self.prefs.last_quote = q.text.clone();
        }
        self.save_prefs();
    }

    fn save_prefs(&self) {
        if let Some(p) = &self.prefs_path {
            let _ = prefs::save(p, &self.prefs);
        }
    }

    /// Start on a mailbox file. With a passphrase, nothing is read until it is given. Without one,
    /// the welcome screen offers to open it (or to create it, or to continue as a guest), unless the
    /// person chose to skip that screen.
    pub fn locked(path: PathBuf) -> Self {
        let mut app = Self::new();
        app.start_at(path);
        app
    }

    fn start_at(&mut self, path: PathBuf) {
        self.accounts = Vec::new();
        self.msg = None;
        let mut pp = path.as_os_str().to_owned();
        pp.push(".prefs.json");
        self.prefs_path = Some(PathBuf::from(pp));
        self.prefs = prefs::load(self.prefs_path.as_ref().unwrap());
        self.db_path = Some(path.clone());
        self.load_storage_fields();
        self.next_quote();
        match store::protection_of(&path) {
            Some(Protection::Passphrase) => self.lock = Some(LockState { path, pass: String::new(), error: None, focused: false }),
            Some(Protection::KeyFile) if self.prefs.skip_welcome => {
                if let Err(e) = self.open_keyfile_mailbox() {
                    self.welcome = Some(Welcome { exists: true, name: String::new(), pass: String::new(), pass2: String::new(), error: Some(e) });
                }
            }
            other => self.welcome = Some(Welcome { exists: other.is_some(), name: String::new(), pass: String::new(), pass2: String::new(), error: None }),
        }
    }

    /// First run: ask where the data should live. Nothing is chosen, created or saved until the
    /// person picks a folder.
    pub fn choosing(info: ChooseInfo) -> Self {
        let mut app = Self::new();
        app.accounts = Vec::new();
        app.msg = None;
        app.drives = info.drives.clone();
        app.choice_ctx = Some((info.exe_dir.clone(), info.user_file.clone()));
        app.chooser = Some(Chooser { info, browse: None, new_folder: String::new(), error: None });
        app
    }

    /// Remember where the program and this computer keep the choice, so Settings can forget it.
    pub fn set_choice_context(&mut self, exe_dir: Option<PathBuf>, user_file: Option<PathBuf>, drives: Vec<Drive>) {
        self.choice_ctx = Some((exe_dir, user_file));
        self.drives = drives;
    }

    /// The person picked `dir` as the data folder. It must already exist and be writable.
    pub fn choose_folder(&mut self, dir: PathBuf) -> Result<(), String> {
        if !dir.is_dir() {
            return Err("That folder does not exist.".into());
        }
        let probe = dir.join(".sidequest-write-test");
        std::fs::write(&probe, b"x").map_err(|_| "Sidequest Mail can't write to that folder.".to_string())?;
        let _ = std::fs::remove_file(&probe);
        let (exe, user) = self.choice_ctx.clone().unwrap_or((None, None));
        let remembered = paths::save_choice(&dir, exe.as_deref(), user.as_deref()).is_ok();
        let on_drive = paths::on_drive(&dir, &self.drives).is_some();
        let shown = dir.to_string_lossy().into_owned();
        self.chooser = None;
        self.start_at(dir.join("mail.db"));
        self.set_portable(on_drive, shown);
        if !remembered {
            self.forget_msg = Some("Couldn't remember this choice; you'll be asked again next time.".into());
        }
        Ok(())
    }

    /// Tell the app it is running from a portable folder (e.g. a USB stick).
    pub fn set_portable(&mut self, on: bool, dir: String) {
        self.portable = on.then_some(dir);
    }

    fn load_storage_fields(&mut self) {
        let st = &mut self.storage;
        st.cap_on = self.prefs.storage_cap_mb.is_some();
        if let Some(mb) = self.prefs.storage_cap_mb {
            (st.cap_value, st.cap_unit) = split_mb(mb);
        }
        st.keep_on = self.prefs.keep_free_mb.is_some();
        if let Some(mb) = self.prefs.keep_free_mb {
            st.keep_value = (mb as f64 / 1024.0).to_string();
        }
    }

    fn finish_open(&mut self, conn: Connection, key: Option<store::Key>) -> Result<(), String> {
        reader::load_accounts(&conn, now()).map_err(|e| e.to_string())?;
        self.accounts = Vec::new();
        self.conn = Some(conn);
        self.online.key = key;
        self.lock = None;
        self.welcome = None;
        self.reload_accounts();
        self.acct = self.accounts.iter().position(|a| !a.folders.is_empty()).unwrap_or(0);
        self.folder = 0;
        self.msg = None;
        Ok(())
    }

    pub fn unlock(&mut self, pass: &str) -> Result<(), String> {
        let path = self.lock.as_ref().map(|l| l.path.clone()).ok_or("already unlocked")?;
        let (conn, key) = store::open_encrypted_keyed(&path, pass).map_err(|e| e.to_string())?;
        self.finish_open(conn, Some(key))
    }

    fn open_keyfile_mailbox(&mut self) -> Result<(), String> {
        let path = self.db_path.clone().ok_or("no mailbox file")?;
        let (conn, key) = store::open_keyfile_keyed(&path).map_err(|e| e.to_string())?;
        self.finish_open(conn, Some(key))
    }

    /// Create a new mailbox. An empty passphrase is allowed: the person chose no passphrase.
    pub fn create_mailbox(&mut self, name: &str, pass: &str, pass2: &str) -> Result<(), String> {
        let path = self.db_path.clone().ok_or("no mailbox file")?;
        if pass != pass2 {
            return Err("The two passphrases do not match.".into());
        }
        if !pass.is_empty() && pass.chars().count() < 8 {
            return Err("Use at least 8 characters, or leave it empty for no passphrase.".into());
        }
        let (conn, key) = if pass.is_empty() { store::open_keyfile_keyed(&path) } else { store::open_encrypted_keyed(&path, pass) }.map_err(|e| e.to_string())?;
        self.prefs.display_name = Some(name.to_string());
        self.prefs.sanitize();
        self.save_prefs();
        self.finish_open(conn, Some(key))
    }

    /// A guest session: an empty mailbox in memory only. Nothing is written to disk.
    pub fn open_guest(&mut self) -> Result<(), String> {
        let conn = store::open_in_memory().map_err(|e| e.to_string())?;
        self.guest = true;
        self.finish_open(conn, None)
    }

    pub fn set_theme(&mut self, id: &str) {
        if let Some(i) = self.themes.iter().position(|(n, _)| *n == id) {
            self.current = i;
        }
    }

    #[cfg(test)]
    pub fn theme_ids(&self) -> Vec<&'static str> {
        self.themes.iter().map(|(id, _)| *id).collect()
    }

    fn visible(&self) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        self.accounts[self.acct].folders[self.folder]
            .messages
            .iter()
            .enumerate()
            .filter(|(_, m)| q.is_empty() || [m.from_name.as_str(), m.from_addr.as_str(), m.subject.as_str(), m.body.as_deref().unwrap_or(""), m.preview.as_str()].iter().any(|s| s.to_lowercase().contains(&q)))
            .map(|(i, _)| i)
            .collect()
    }

    fn apply(&mut self, a: Action) {
        match a {
            Action::Folder(ai, fi) => {
                self.acct = ai;
                self.folder = fi;
                self.msg = None;
            }
            Action::Select(i) => {
                self.msg = Some(i);
                let m = &mut self.accounts[self.acct].folders[self.folder].messages[i];
                m.unread = false;
                // A draft's id belongs to the drafts table, and its text is already loaded.
                if let (Some(conn), false) = (&self.conn, m.draft) {
                    // Opening a message: remember it as read here (never on the server) and parse its body.
                    let _ = reader::mark_read(conn, m.id);
                    if m.body.is_none() {
                        online::open_into(conn, m, !self.prefs.keep_ads);
                    }
                }
            }
            Action::ToggleOriginal => {
                if let (Some(i), Some(conn)) = (self.msg, &self.conn) {
                    let scrub_pref = !self.prefs.keep_ads;
                    let m = &mut self.accounts[self.acct].folders[self.folder].messages[i];
                    if !m.draft {
                        m.show_original = !m.show_original;
                        let removed = m.removed;
                        online::open_into(conn, m, scrub_pref && !m.show_original);
                        if m.show_original {
                            m.removed = removed; // remembered, so "Hide ads again" can say what it will remove
                        }
                    }
                }
            }
            Action::Archive => {
                if let (Some(i), None) = (self.msg, &self.conn) {
                    // Demo only: with a real mailbox this needs server write support, which does not exist yet.
                    let acct = &mut self.accounts[self.acct];
                    if let Some(arch) = acct.folders.iter().position(|f| f.name == "Archive")
                        && arch != self.folder {
                            let m = acct.folders[self.folder].messages.remove(i);
                            acct.folders[arch].messages.push(m);
                            self.msg = None;
                        }
                }
            }
            Action::Hide(id) => {
                if let Some(conn) = &self.conn
                    && self.accounts.len() >= 2 && garden_core::accounts::set_hidden(conn, id, true).is_ok() {
                        self.online.health.remove(&id);
                        self.reload_accounts();
                    }
            }
            Action::EditDraft => {
                if let Some(m) = self.msg.and_then(|i| self.accounts[self.acct].folders[self.folder].messages.get(i)).filter(|m| m.draft) {
                    self.compose_error = None;
                    self.compose = Some(Compose { draft_id: Some(m.id), from: self.acct, to: m.from_addr.clone(), subject: if m.subject == "(no subject)" { String::new() } else { m.subject.clone() }, body: m.body.clone().unwrap_or_default() });
                }
            }
            Action::DeleteDraft => {
                if let (Some(conn), Some(m)) = (&self.conn, self.msg.and_then(|i| self.accounts[self.acct].folders[self.folder].messages.get(i)).filter(|m| m.draft)) {
                    let _ = garden_core::accounts::delete_draft(conn, m.id);
                    self.online.drafts_changed = true;
                    self.msg = None;
                    self.reload_accounts();
                }
            }
            Action::Reply => {
                if let Some(i) = self.msg {
                    let m = &self.accounts[self.acct].folders[self.folder].messages[i];
                    let quoted: String = m.body.as_deref().unwrap_or_default().lines().map(|l| format!("> {l}\n")).collect();
                    self.compose_error = None;
                    self.compose = Some(Compose {
                        draft_id: None,
                        from: self.acct,
                        to: m.from_addr.clone(),
                        subject: if m.subject.starts_with("Re: ") { m.subject.clone() } else { format!("Re: {}", m.subject) },
                        body: format!("\n\nOn {}, {} wrote:\n{quoted}", m.long_date, m.from_name),
                    });
                }
            }
        }
    }

    fn draw_quote(&self, ui: &mut Ui, p: &Palette, f: &dyn Fn(f32) -> FontId) {
        let (text, by) = match &self.quote {
            Some(q) => (q.text.clone(), q.by.clone()),
            None => (quotes::FALLBACK.to_string(), String::new()),
        };
        ui.scope(|ui| {
            ui.set_max_width(640.0);
            let size = if text.chars().count() > 60 { 16.0 } else { 20.0 };
            ui.add(egui::Label::new(egui::RichText::new(text).font(f(size)).color(p.text)).halign(Align::Center));
            if !by.is_empty() {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(format!("— {by}")).font(f(13.0)).color(p.weak));
            }
        });
    }

    fn chooser_screen(&mut self, ctx: &egui::Context, p: &Palette, f: &dyn Fn(f32) -> FontId) {
        let mut pick: Option<PathBuf> = None;
        let mut go_to: Option<Option<PathBuf>> = None; // Some(None) = back to the drive list
        let mut make: Option<String> = None;
        egui::CentralPanel::default().frame(Frame::none().fill(p.bg)).show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(PAD * 2.0);
                    self.draw_quote(ui, p, f);
                    ui.add_space(PAD * 2.0);
                    ui.label(egui::RichText::new("Where should Sidequest Mail keep your data?").font(f(22.0)).color(p.text));
                    ui.add_space(8.0);
                    ui.scope(|ui| {
                        ui.set_max_width(520.0);
                        ui.add(egui::Label::new(egui::RichText::new("Your mail and settings live in one folder that you choose. Nothing is chosen for you: make a folder (for example \"Sidequest Mail\") where you want it, open it here, then press Use this folder.").font(f(13.0)).color(p.weak)).halign(Align::Center));
                    });
                    ui.add_space(PAD);
                    let Some(ch) = self.chooser.as_mut() else { return };
                    if let Some(m) = &ch.info.missing {
                        let warn = style::readable(Color32::from_rgb(230, 170, 60), p.bg, p.text);
                        ui.scope(|ui| {
                            ui.set_max_width(520.0);
                            ui.add(egui::Label::new(egui::RichText::new(format!("Your data folder ({}) can't be found. If it is on a drive, plug the drive back in and restart, or choose a folder again.", m.display())).font(f(13.0)).color(warn)).halign(Align::Center));
                        });
                        ui.add_space(PAD);
                    }
                    match ch.browse.clone() {
                        None => {
                            if ch.info.drives.is_empty() {
                                ui.label(egui::RichText::new("No external drives found. Plug one in and restart, or browse this computer.").font(f(13.0)).color(p.weak));
                                ui.add_space(8.0);
                            }
                            for (i, d) in ch.info.drives.iter().enumerate() {
                                let from = ch.info.running_from == Some(i);
                                if from {
                                    ui.label(egui::RichText::new("Sidequest Mail is running from this drive: suggested").font(f(12.0)).color(p.accent));
                                } else if d.removable {
                                    ui.label(egui::RichText::new("External drive").font(f(12.0)).color(p.weak));
                                } else {
                                    ui.label(egui::RichText::new("Mounted drive").font(f(12.0)).color(p.weak));
                                }
                                let fs = if d.fs.is_empty() { String::new() } else { format!("  ·  {}", d.fs) };
                                if ui.add_sized([480.0, 40.0], egui::Button::new(format!("{}  ·  {}{fs}", d.name, d.mount.display()))).clicked() {
                                    go_to = Some(Some(d.mount.clone()));
                                }
                                if let Some(w) = paths::fs_warning(&d.fs) {
                                    ui.add(egui::Label::new(egui::RichText::new(w).font(f(12.0)).color(p.weak)).halign(Align::Center));
                                }
                                ui.add_space(8.0);
                            }
                            ui.add_space(8.0);
                            if ui.add_sized([480.0, 32.0], egui::Button::new("Browse this computer…")).clicked() {
                                let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).filter(|h| h.is_dir()).unwrap_or_else(|| PathBuf::from("/"));
                                go_to = Some(Some(home));
                            }
                            if let Some(std_dir) = ch.info.standard.clone() {
                                ui.add_space(8.0);
                                if ui.add_sized([480.0, 32.0], egui::Button::new("Use the standard folder on this computer")).on_hover_text(std_dir.display().to_string()).clicked() {
                                    let _ = std::fs::create_dir_all(&std_dir);
                                    pick = Some(std_dir.clone());
                                }
                                ui.label(egui::RichText::new(std_dir.display().to_string()).font(f(11.0)).color(p.weak));
                            }
                        }
                        Some(cur) => {
                            ui.label(egui::RichText::new(cur.display().to_string()).font(f(13.0)).color(p.text));
                            if let Some(w) = paths::fs_type(&cur).and_then(|t| paths::fs_warning(&t)) {
                                ui.label(egui::RichText::new(w).font(f(12.0)).color(p.weak));
                            }
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.add_space(((ui.available_width() - 480.0) / 2.0).max(0.0));
                                if ui.add_sized([236.0, 32.0], egui::Button::new("Up")).clicked() {
                                    go_to = Some(cur.parent().map(Path::to_path_buf));
                                }
                                if ui.add_sized([236.0, 32.0], egui::Button::new("Back to drives")).clicked() {
                                    go_to = Some(None);
                                }
                            });
                            ui.add_space(8.0);
                            Frame::none().fill(p.surface).inner_margin(Margin::same(8.0)).show(ui, |ui| {
                                ui.set_width(464.0);
                                egui::ScrollArea::vertical().id_salt("dirs").max_height(200.0).show(ui, |ui| {
                                    let dirs = list_dirs(&cur);
                                    if dirs.is_empty() {
                                        ui.label(egui::RichText::new("No folders here.").font(f(13.0)).color(p.weak));
                                    }
                                    for (name, path) in dirs {
                                        if ui.add_sized([448.0, 28.0], egui::Button::new(format!(">  {name}")).frame(false)).clicked() {
                                            go_to = Some(Some(path));
                                        }
                                    }
                                });
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.add_space(((ui.available_width() - 480.0) / 2.0).max(0.0));
                                ui.add_sized([320.0, 32.0], egui::TextEdit::singleline(&mut ch.new_folder).hint_text("New folder name").vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)));
                                if ui.add_sized([152.0, 32.0], egui::Button::new("Create folder")).clicked() {
                                    make = Some(ch.new_folder.clone());
                                }
                            });
                            ui.add_space(PAD);
                            if ui.add_sized([480.0, 36.0], egui::Button::new("Use this folder")).clicked() {
                                pick = Some(cur.clone());
                            }
                        }
                    }
                    if let Some(e) = &ch.error {
                        ui.add_space(8.0);
                        ui.colored_label(style::readable(Color32::from_rgb(230, 80, 80), p.bg, p.text), e);
                    }
                    ui.add_space(PAD * 2.0);
                });
            });
        });
        if let Some(target) = go_to
            && let Some(ch) = self.chooser.as_mut() {
                ch.browse = target;
                ch.error = None;
            }
        if let Some(name) = make
            && let Some(ch) = self.chooser.as_mut() {
                let name = name.trim().to_string();
                let bad = name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']);
                match (&ch.browse, bad) {
                    (Some(cur), false) => match std::fs::create_dir(cur.join(&name)) {
                        Ok(()) => {
                            ch.browse = Some(cur.join(&name));
                            ch.new_folder.clear();
                            ch.error = None;
                        }
                        Err(e) => ch.error = Some(format!("Couldn't create the folder: {e}")),
                    },
                    _ => ch.error = Some("Use a plain folder name, without slashes.".into()),
                }
            }
        if let Some(dir) = pick
            && let Err(e) = self.choose_folder(dir)
                && let Some(ch) = self.chooser.as_mut() {
                    ch.error = Some(e);
                }
    }

    fn welcome_screen(&mut self, ctx: &egui::Context, p: &Palette, f: &dyn Fn(f32) -> FontId) {
        let mut create = false;
        let mut open = false;
        let mut guest = false;
        let mut settings = false;
        egui::CentralPanel::default().frame(Frame::none().fill(p.bg)).show(ctx, |ui| {
          egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() / 2.0 - 260.0).max(PAD));
                self.draw_quote(ui, p, f);
                ui.add_space(PAD * 2.0);
                ui.label(egui::RichText::new("Sidequest Mail").font(f(26.0)).color(p.text));
                ui.add_space(8.0);
                let Some(w) = self.welcome.as_mut() else { return };
                let greeting = match (&self.prefs.display_name, w.exists) {
                    (Some(n), true) => format!("Welcome back, {n}."),
                    (_, true) => "Welcome back.".to_string(),
                    _ => format!("Create your mailbox. It stays on this {}.", if self.portable.is_some() { "drive" } else { "computer" }),
                };
                ui.label(egui::RichText::new(greeting).font(f(14.0)).color(p.weak));
                ui.add_space(PAD);
                let field = |ui: &mut Ui, text: &mut String, hint: &str, secret: bool| {
                    ui.add_sized([320.0, 32.0], egui::TextEdit::singleline(text).password(secret).hint_text(hint).vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)))
                };
                if w.exists {
                    open = ui.add_sized([320.0, 32.0], egui::Button::new("Open my mailbox")).clicked();
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("This mailbox has no passphrase.").font(f(12.0)).color(p.weak));
                } else {
                    field(ui, &mut w.name, "Your name (optional)", false);
                    ui.add_space(8.0);
                    field(ui, &mut w.pass, "Passphrase (optional)", true);
                    ui.add_space(8.0);
                    field(ui, &mut w.pass2, "Repeat passphrase", true);
                    ui.add_space(8.0);
                    create = ui.add_sized([320.0, 32.0], egui::Button::new(if w.pass.is_empty() { "Start without a passphrase" } else { "Create mailbox" })).clicked();
                    ui.add_space(8.0);
                    ui.scope(|ui| {
                        ui.set_max_width(420.0);
                        ui.add(egui::Label::new(egui::RichText::new("A passphrase keeps the mailbox private from anyone who uses this computer. You can add or remove one later in Settings.").font(f(12.0)).color(p.weak)).halign(Align::Center));
                    });
                }
                if let Some(e) = &w.error {
                    ui.add_space(8.0);
                    ui.colored_label(style::readable(Color32::from_rgb(230, 80, 80), p.bg, p.text), e);
                }
                if let Some(dir) = &self.portable {
                    ui.add_space(PAD);
                    ui.scope(|ui| {
                        ui.set_max_width(420.0);
                        let warn = garden_core::paths::fs_type(std::path::Path::new(dir)).and_then(|t| garden_core::paths::fs_warning(&t)).map(|w| format!(" {w}")).unwrap_or_default();
                        let tip = if self.welcome.as_ref().is_some_and(|w| !w.exists) { " If you lose the drive you lose the mail, and with no passphrase anyone who finds it can read it: a passphrase is a good idea here." } else { "" };
                        ui.add(egui::Label::new(egui::RichText::new(format!("Portable mode: your data lives on this drive, in {dir}.{tip}{warn}")).font(f(12.0)).color(p.weak)).halign(Align::Center));
                    });
                }
                ui.add_space(PAD);
                guest = ui.add_sized([320.0, 32.0], egui::Button::new("Continue as guest")).clicked();
                ui.add_space(4.0);
                ui.label(egui::RichText::new("Guest: nothing is saved.").font(f(12.0)).color(p.weak));
                ui.add_space(PAD);
                settings = ui.link("⚙ Quotes").clicked();
                ui.add_space(PAD);
            });
          });
        });
        if settings {
            self.settings_open = true;
        }
        if guest {
            if let Err(e) = self.open_guest()
                && let Some(w) = self.welcome.as_mut() {
                    w.error = Some(e);
                }
        } else if open || create {
            let (name, mut pass, mut pass2) = match self.welcome.as_mut() {
                Some(w) => (w.name.clone(), std::mem::take(&mut w.pass), std::mem::take(&mut w.pass2)),
                None => return,
            };
            let result = if open { self.open_keyfile_mailbox() } else { self.create_mailbox(&name, &pass, &pass2) };
            pass.zeroize();
            pass2.zeroize();
            if let (Err(e), Some(w)) = (result, self.welcome.as_mut()) {
                w.error = Some(e);
            }
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.settings_open {
            return;
        }
        let mut open = true;
        let mut pw_action: Option<PwAction> = None;
        let mut quotes_changed = false;
        let mut forget = false;
        let mut storage_changed = false;
        let mut show_another = false;
        let real_mailbox = self.conn.is_some() && !self.guest;
        if real_mailbox
            && let Some(d) = self.db_path.as_deref().and_then(Path::parent).map(Path::to_path_buf) {
                if self.storage.cache.as_ref().is_none_or(|c| c.0.elapsed().as_secs() >= 3) {
                    self.storage.cache = Some((std::time::Instant::now(), limits::usage(&d), limits::free_space(&d)));
                }
                ctx.request_repaint_after(std::time::Duration::from_secs(3));
            }
        let protection = if self.conn.is_some() && !self.guest { self.db_path.as_deref().and_then(store::protection_of) } else { None };
        egui::Window::new("Settings").anchor(Align2::CENTER_CENTER, [0.0, 0.0]).open(&mut open).collapsible(false).resizable(false).default_width(480.0).show(ctx, |ui| {
          egui::ScrollArea::vertical().max_height((ctx.screen_rect().height() - 120.0).max(240.0)).show(ui, |ui| {
            self.accounts_section(ui, ctx, p);
            ui.label(egui::RichText::new("Reading").strong().color(p.text));
            ui.add_space(4.0);
            let mut scrub = !self.prefs.keep_ads;
            if ui.checkbox(&mut scrub, "Take ads and tracking out of messages I read").on_hover_text("Heuristic: it removes blocks labelled as ads or sponsored, ad-network links and tracking parameters. Remote images never load. The stored message is never changed; \"Show original\" is one click away.").changed() {
                self.prefs.keep_ads = !scrub;
                for a in &mut self.accounts {
                    for f in &mut a.folders {
                        for m in &mut f.messages {
                            m.body = None;
                            m.show_original = false;
                        }
                    }
                }
                if let (Some(i), Some(conn)) = (self.msg, &self.conn) {
                    let m = &mut self.accounts[self.acct].folders[self.folder].messages[i];
                    if !m.draft {
                        online::open_into(conn, m, scrub);
                    }
                }
                quotes_changed = true;
            }
            ui.add_space(8.0);
            if protection == Some(Protection::Passphrase) {
                ui.horizontal(|ui| {
                    let mut mins = self.prefs.idle_lock_minutes();
                    ui.label("Lock the mailbox after");
                    if ui.add(egui::DragValue::new(&mut mins).range(0..=240).suffix(" min")).on_hover_text("Minutes without using the window. 0 = never lock.").changed() {
                        self.prefs.idle_lock_min = Some(mins);
                        quotes_changed = true;
                    }
                    ui.label("without use");
                });
                ui.label(egui::RichText::new("0 means never. Locking wipes the mailbox from memory; the passphrase opens it again and any message you were writing is kept as a draft.").size(12.0).color(p.weak));
            } else if real_mailbox {
                ui.label(egui::RichText::new("Auto-lock needs a passphrase (Settings > Passphrase). This mailbox has none, so there is nothing to lock.").size(12.0).color(p.weak));
            }
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Home quotes").strong().color(p.text));
            ui.add_space(4.0);
            let q = &mut self.prefs.quotes;
            let mut on = q.on;
            if ui.checkbox(&mut on, "Show a random quote on the welcome screen").changed() {
                q.on = on;
                quotes_changed = true;
            }
            ui.label(egui::RichText::new(format!("Off: it always says “{}”.", quotes::FALLBACK)).size(12.0).color(p.weak));
            ui.add_enabled_ui(q.on, |ui| {
                for (cat, key, label) in quotes::CATS {
                    let mut v = q.enabled(key);
                    let n = quotes::count(q, cat);
                    let sub = if key == "custom" { format!("{n} saved") } else if key == "mine" { format!("{n} {}", if n == 1 { "saying" } else { "sayings" }) } else { format!("{n} {}", if n == 1 { "quote" } else { "quotes" }) };
                    if ui.checkbox(&mut v, format!("{label}  ({sub})")).changed() {
                        q.set_enabled(key, v);
                        quotes_changed = true;
                    }
                }
            });
            if !quotes::any_available(q) {
                ui.label(egui::RichText::new(format!("Nothing to show, so the welcome screen says “{}”.", quotes::FALLBACK)).size(12.0).color(p.weak));
            }
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Add your own").strong().color(p.text));
            ui.add(egui::TextEdit::multiline(&mut self.q_text).desired_rows(2).desired_width(f32::INFINITY).hint_text("Type a quote of your own"));
            ui.add(egui::TextEdit::singleline(&mut self.q_by).desired_width(f32::INFINITY).hint_text("Who said it (optional)"));
            ui.horizontal(|ui| {
                if ui.button("Add quote").clicked()
                    && self.prefs.quotes.add_custom(&self.q_text, &self.q_by) {
                        self.q_text.clear();
                        self.q_by.clear();
                        quotes_changed = true;
                    }
                show_another = ui.button("Show another now").clicked();
            });
            let mut remove = None;
            for (i, c) in self.prefs.quotes.custom.iter().enumerate() {
                ui.horizontal(|ui| {
                    let by = if c.by.is_empty() { String::new() } else { format!(" — {}", c.by) };
                    ui.add(egui::Label::new(egui::RichText::new(format!("“{}”{by}", c.t)).size(12.0).color(p.weak)).truncate());
                    if ui.small_button("✕").on_hover_text("Remove this quote").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                self.prefs.quotes.custom.remove(i);
                quotes_changed = true;
            }
            if real_mailbox {
                ui.add_space(12.0);
                ui.separator();
                ui.label(egui::RichText::new("Storage").strong().color(p.text));
                let (used, free) = self.storage.cache.as_ref().map_or((0, None), |c| (c.1, c.2));
                let cap = self.prefs.storage_cap_mb.map(|m| m * limits::MB);
                let mut line = format!("Sidequest Mail is using {}", limits::fmt_bytes(used));
                match cap {
                    Some(c) => line += &format!(" of your {} limit.", limits::fmt_bytes(c)),
                    None => line += ". No limit is set, so it uses as much space as your drive has.",
                }
                if let Some(f) = free {
                    line += &format!(" This drive has about {} free.", limits::fmt_bytes(f));
                }
                ui.add(egui::Label::new(egui::RichText::new(line).size(12.0).color(p.weak)));
                if let Some(c) = cap {
                    let frac = (used as f32 / c as f32).clamp(0.0, 1.0);
                    ui.add(egui::ProgressBar::new(frac).desired_width(420.0).fill(if frac >= 0.8 { Color32::from_rgb(230, 170, 60) } else { p.accent }));
                    if used >= c {
                        ui.label(egui::RichText::new("You have hit your limit, so new mail is paused. It stays at your provider and downloads when you raise the limit or free some space.").size(12.0).color(p.weak));
                    } else if frac >= 0.8 {
                        ui.label(egui::RichText::new("You are close to your limit.").size(12.0).color(p.weak));
                    }
                }
                ui.add_space(4.0);
                let mut on = self.storage.cap_on;
                if ui.checkbox(&mut on, "Limit how much space Sidequest Mail can use").changed() {
                    self.storage.cap_on = on;
                    if !on {
                        self.prefs.storage_cap_mb = None;
                        storage_changed = true;
                    }
                }
                if self.storage.cap_on {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.storage.cap_value).desired_width(80.0).hint_text("e.g. 30"));
                        egui::ComboBox::from_id_salt("cap-unit").width(64.0).selected_text(UNITS[self.storage.cap_unit]).show_ui(ui, |ui| {
                            for (i, u) in UNITS.iter().enumerate() {
                                ui.selectable_value(&mut self.storage.cap_unit, i, *u);
                            }
                        });
                        if ui.button("Set limit").clicked() {
                            match self.storage.cap_value.trim().parse::<f64>().map_err(|_| "Enter a number.").and_then(|v| limits::parse_mb(v, UNITS[self.storage.cap_unit])) {
                                Ok(mb) => {
                                    self.prefs.storage_cap_mb = Some(mb);
                                    self.storage.msg = Some(format!("Limit set to {}.", limits::fmt_bytes(mb * limits::MB)));
                                    storage_changed = true;
                                }
                                Err(e) => self.storage.msg = Some(e.to_string()),
                            }
                        }
                    });
                }
                let mut keep = self.storage.keep_on;
                if ui.checkbox(&mut keep, "Always keep some space free on this drive").changed() {
                    self.storage.keep_on = keep;
                    if !keep {
                        self.prefs.keep_free_mb = None;
                        storage_changed = true;
                    }
                }
                if self.storage.keep_on {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.storage.keep_value).desired_width(80.0).hint_text("e.g. 20"));
                        ui.label("GB");
                        if ui.button("Set").clicked() {
                            match self.storage.keep_value.trim().parse::<f64>() {
                                Ok(g) if g.is_finite() && g > 0.0 => {
                                    self.prefs.keep_free_mb = Some((g * 1024.0).round() as u64);
                                    self.storage.msg = Some(format!("Mail will pause when the drive is down to {g} GB free."));
                                    storage_changed = true;
                                }
                                _ => self.storage.msg = Some("Enter a number above zero.".into()),
                            }
                        }
                    });
                }
                if let Some(m) = &self.storage.msg {
                    ui.label(egui::RichText::new(m).size(12.0).color(p.weak));
                }
                ui.label(egui::RichText::new("Optional, and off unless you turn it on. At a limit, only new downloads stop: mail you already have stays, nothing is deleted at your provider, and the rest downloads once there is room. The meter is approximate.").size(11.0).color(p.weak));
            }
            if let (Some(dir), false) = (self.db_path.as_deref().and_then(Path::parent), self.guest) {
                ui.add_space(12.0);
                ui.separator();
                ui.label(egui::RichText::new("Data folder").strong().color(p.text));
                ui.label(egui::RichText::new(dir.display().to_string()).size(12.0).color(p.weak));
                if self.choice_ctx.is_some() && ui.button("Ask me where to keep it next start").on_hover_text("Your mail is not moved or deleted").clicked() {
                    forget = true;
                }
                if let Some(m) = &self.forget_msg {
                    ui.label(egui::RichText::new(m).size(12.0).color(p.weak));
                }
            }
            if let Some(prot) = protection {
                ui.add_space(12.0);
                ui.separator();
                ui.label(egui::RichText::new("Passphrase").strong().color(p.text));
                match prot {
                    Protection::KeyFile => {
                        ui.label(egui::RichText::new("This mailbox has no passphrase: it opens without asking. Anyone who can use this computer account can read it.").size(12.0).color(p.weak));
                        let mut skip = self.prefs.skip_welcome;
                        if ui.checkbox(&mut skip, "Skip the welcome screen and open straight away").changed() {
                            self.prefs.skip_welcome = skip;
                            quotes_changed = true;
                        }
                        ui.add(egui::TextEdit::singleline(&mut self.pw_new).password(true).hint_text("New passphrase (8+ characters)"));
                        ui.add(egui::TextEdit::singleline(&mut self.pw_new2).password(true).hint_text("Repeat passphrase"));
                        if ui.button("Add a passphrase").clicked() {
                            if self.pw_new != self.pw_new2 {
                                self.pw_msg = Some("The two passphrases do not match.".into());
                            } else if self.pw_new.chars().count() < 8 {
                                self.pw_msg = Some("Use at least 8 characters.".into());
                            } else {
                                pw_action = Some(PwAction::Add(std::mem::take(&mut self.pw_new)));
                            }
                        }
                    }
                    Protection::Passphrase => {
                        ui.label(egui::RichText::new("This mailbox asks for a passphrase when the app starts.").size(12.0).color(p.weak));
                        if self.pw_confirm_remove {
                            if ui.button("Yes, remove it: open without asking").clicked() {
                                pw_action = Some(PwAction::Remove);
                            }
                        } else if ui.button("Remove the passphrase…").clicked() {
                            self.pw_confirm_remove = true;
                        }
                    }
                }
                if let Some(m) = &self.pw_msg {
                    ui.label(egui::RichText::new(m).size(12.0).color(style::readable(Color32::from_rgb(230, 80, 80), p.surface, p.text)));
                }
            }
          });
        });
        if !open {
            self.settings_open = false;
        }
        if forget
            && let Some((exe, user)) = self.choice_ctx.clone() {
                paths::forget_choice(exe.as_deref(), user.as_deref());
                self.forget_msg = Some("Done. You'll be asked next time you start. Your mail was not touched.".into());
            }
        if storage_changed {
            self.storage.cache = None;
            quotes_changed = true;
        }
        if quotes_changed {
            self.prefs.sanitize();
            self.save_prefs();
        }
        if show_another {
            self.next_quote();
        }
        if let Some(a) = pw_action {
            self.pw_confirm_remove = false;
            let path = self.db_path.clone();
            let r = match (&self.conn, path.as_deref(), a) {
                (Some(c), Some(path), PwAction::Add(mut pw)) => {
                    let r = store::add_passphrase(c, path, &pw);
                    pw.zeroize();
                    r.map(Some)
                }
                (Some(c), Some(path), PwAction::Remove) => store::remove_passphrase(c, path).map(Some),
                _ => Ok(None),
            };
            // The mailbox key changed; background workers need the new one.
            if let Ok(Some(k)) = &r {
                self.online.key = Some(k.clone());
            }
            self.pw_new2.zeroize();
            self.pw_new2.clear();
            self.pw_msg = Some(match r {
                Ok(_) => "Done.".into(),
                Err(e) => e.to_string(),
            });
            egui::text_edit::TextEditState::default().store(ctx, egui::Id::new("pw-new"));
        }
    }

    fn lock_screen(&mut self, ctx: &egui::Context, p: &Palette, f: &dyn Fn(f32) -> FontId) {
        let id = egui::Id::new("garden-passphrase");
        let mut go = false;
        egui::CentralPanel::default().frame(Frame::none().fill(p.bg)).show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() / 2.0 - 190.0).max(PAD));
                self.draw_quote(ui, p, f);
                ui.add_space(PAD * 2.0);
                ui.label(egui::RichText::new("Sidequest Mail").font(f(26.0)).color(p.text));
                ui.add_space(8.0);
                ui.label(egui::RichText::new("Your mailbox is encrypted. Enter your passphrase to open it.").font(f(14.0)).color(p.weak));
                ui.add_space(PAD);
                let Some(lock) = self.lock.as_mut() else { return };
                let resp = ui.add_sized(
                    [320.0, 32.0],
                    egui::TextEdit::singleline(&mut lock.pass).id(id).password(true).hint_text("Passphrase").vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)),
                );
                if !lock.focused {
                    resp.request_focus();
                    lock.focused = true;
                }
                ui.add_space(8.0);
                let clicked = ui.add_sized([320.0, 32.0], egui::Button::new("Unlock")).clicked();
                go = clicked || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                if let Some(e) = &lock.error {
                    ui.add_space(8.0);
                    ui.colored_label(style::readable(Color32::from_rgb(230, 80, 80), p.bg, p.text), e);
                }
                ui.add_space(PAD);
                if ui.link("⚙ Quotes").clicked() {
                    self.settings_open = true;
                }
            });
        });
        if go {
            let mut pass = self.lock.as_mut().map(|l| std::mem::take(&mut l.pass)).unwrap_or_default();
            let result = self.unlock(&pass);
            pass.zeroize();
            // The text box keeps its own copy (for undo); drop it too.
            egui::text_edit::TextEditState::default().store(ctx, id);
            if let (Err(e), Some(lock)) = (result, self.lock.as_mut()) {
                lock.error = Some(e);
                lock.focused = false;
            }
        }
    }

    /// Draw one frame. Kept separate from `eframe::App` so tests can run it headless.
    /// Lock a passphrase mailbox that has sat unused: save any half-written message as a draft, close
    /// the connection and wipe the key and everything read from the mailbox, and show the passphrase
    /// screen. Does nothing for guests, demo data or mailboxes without a passphrase.
    pub(crate) fn lock_now(&mut self) {
        let Some(path) = self.db_path.clone() else { return };
        if self.conn.is_none() || self.guest || store::protection_of(&path) != Some(Protection::Passphrase) {
            return;
        }
        if self.compose.as_ref().is_some_and(|c| !(c.to.trim().is_empty() && c.subject.trim().is_empty() && c.body.trim().is_empty())) {
            let _ = self.save_compose_draft();
        }
        self.stop_watchers();
        self.online.on = false;
        self.online.started = false; // after unlocking, reconnect if it was left online
        self.online.health.clear();
        self.online.key = None; // the key is wiped when dropped
        self.online.add = None;
        self.online.eject = None;
        self.online.confirm_offline = None;
        self.online.remove_confirm = None;
        self.conn = None;
        self.accounts = Vec::new();
        self.msg = None;
        self.compose = None;
        self.compose_error = None;
        self.settings_open = false;
        self.pw_new.clear();
        self.pw_new2.clear();
        self.lock = Some(LockState { path, pass: String::new(), error: None, focused: false });
    }

    /// Track use, and lock after the idle time set in Settings.
    fn idle_lock(&mut self, ctx: &egui::Context) {
        if self.conn.is_none() || self.guest {
            return;
        }
        if ctx.input(|i| !i.events.is_empty() || i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down()) {
            self.last_activity = std::time::Instant::now();
        }
        let minutes = self.prefs.idle_lock_minutes();
        if minutes == 0 || self.db_path.as_deref().and_then(store::protection_of) != Some(Protection::Passphrase) {
            return;
        }
        let limit = std::time::Duration::from_secs(minutes as u64 * 60);
        if self.last_activity.elapsed() >= limit {
            self.lock_now();
        } else {
            ctx.request_repaint_after((limit - self.last_activity.elapsed()).min(std::time::Duration::from_secs(30)));
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context) {
        self.idle_lock(ctx);
        if self.applied != Some(self.current) {
            style::apply(ctx, &self.themes[self.current].1);
            self.applied = Some(self.current);
        }
        let theme_labels = Labels {
            inbox: self.themes[self.current].1.labels.inbox.clone(),
            sent: self.themes[self.current].1.labels.sent.clone(),
            compose: self.themes[self.current].1.labels.compose.clone(),
            archive: self.themes[self.current].1.labels.archive.clone(),
        };
        let p = style::palette(&self.themes[self.current].1);
        let fam = match self.themes[self.current].1.font.as_str() {
            "monospace" => egui::FontFamily::Monospace,
            _ => egui::FontFamily::Proportional,
        };
        let f = |size: f32| FontId::new(size, fam.clone());
        self.poll_online(ctx);
        if self.chooser.is_some() {
            self.chooser_screen(ctx, &p, &f);
            return;
        }
        if self.lock.is_some() {
            self.lock_screen(ctx, &p, &f);
            self.settings_window(ctx, &p);
            return;
        }
        if self.welcome.is_some() {
            self.welcome_screen(ctx, &p, &f);
            self.settings_window(ctx, &p);
            return;
        }
        if self.accounts.is_empty() {
            let mut add = false;
            egui::CentralPanel::default().frame(Frame::none().fill(p.bg)).show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() / 2.0 - 80.0).max(PAD));
                    ui.label(egui::RichText::new(if self.guest { "Guest session: nothing is saved" } else { "No accounts yet" }).font(f(20.0)).color(p.text));
                    ui.add_space(8.0);
                    let hint = if self.guest { "A guest session keeps nothing, so it can't sign in to an account." } else { "Add Gmail or Proton Mail. Your mail is copied to this computer, so it also works offline." };
                    ui.label(egui::RichText::new(hint).font(f(13.0)).color(p.weak));
                    ui.add_space(PAD);
                    ui.horizontal(|ui| {
                        ui.add_space((ui.available_width() / 2.0 - 168.0).max(0.0));
                        if ui.add_enabled_ui(self.can_connect(), |ui| ui.add_sized([160.0, 32.0], egui::Button::new("Add an account"))).inner.clicked() {
                            add = true;
                        }
                        if ui.add_sized([160.0, 32.0], egui::Button::new("Settings")).clicked() {
                            self.settings_open = true;
                        }
                    });
                });
            });
            if add {
                self.open_add_account();
            }
            self.settings_window(ctx, &p);
            self.add_account_window(ctx, &p);
            self.eject_window(ctx, &p);
            return;
        }
        let real = self.conn.is_some();
        let mut action: Option<Action> = None;

        let bar = |fill: Color32| Frame::none().fill(fill).inner_margin(Margin::symmetric(PAD, 0.0));

        // ---- top bar ----
        egui::TopBottomPanel::top("top").exact_height(TOP_H).frame(bar(p.surface)).show_separator_line(false).show(ctx, |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(egui::RichText::new("Sidequest Mail").size(16.0).color(p.text));
                ui.add_space(PAD);
                if ui.add_sized([128.0, 32.0], egui::Button::new(theme_labels.compose_or("Compose"))).clicked() {
                    self.compose_error = None;
                    self.compose = Some(Compose { draft_id: None, from: self.acct, to: String::new(), subject: String::new(), body: String::new() });
                }
                ui.add_space(PAD);
                ui.add_sized([240.0, 32.0], egui::TextEdit::singleline(&mut self.query).hint_text("Search this folder").vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_sized([96.0, 32.0], egui::Button::new("Settings")).clicked() {
                        self.settings_open = true;
                    }
                    ui.add_space(PAD / 2.0);
                    let mut chosen = self.current;
                    egui::ComboBox::from_id_salt("theme").width(128.0).selected_text(self.themes[self.current].1.name.clone()).show_ui(ui, |ui| {
                        for (i, (_, t)) in self.themes.iter().enumerate() {
                            ui.selectable_value(&mut chosen, i, &t.name);
                        }
                    });
                    self.current = chosen;
                    ui.add_space(PAD / 2.0);
                    self.mode_controls(ui, ctx, &p, &f);
                });
            });
        });

        // ---- status bar ----
        egui::TopBottomPanel::bottom("status").exact_height(STATUS_H).frame(bar(p.surface)).show_separator_line(false).show(ctx, |ui| {
            let delivered = format!("Delivered by: {}", self.accounts[self.acct].delivered_by);
            let right = format!("Drafts: {}   ·   {}", self.pending_db, if self.guest { "Guest (nothing saved)" } else if real { "Encrypted mailbox" } else { "Demo data" });
            let delivered = match &self.online.note {
                Some(n) => format!("{delivered}   ·   {n}"),
                None => delivered,
            };
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(delivered).size(12.0).color(p.weak)).truncate());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(egui::RichText::new(right).size(12.0).color(p.weak));
                });
            });
        });

        // ---- accounts and folders ----
        egui::SidePanel::left("side").exact_width(SIDE_W).resizable(false).frame(Frame::none().fill(p.bg)).show_separator_line(false).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(PAD / 2.0);
            for ai in 0..self.accounts.len() {
                let (rect, head_resp) = ui.allocate_exact_size(vec2(SIDE_W, ACCOUNT_H), Sense::click());
                if self.conn.is_some() && !self.guest && self.accounts.len() >= 2 {
                    let id = self.accounts[ai].id;
                    head_resp.context_menu(|ui| {
                        if ui.button("Hide this account").clicked() {
                            action = Some(Action::Hide(id));
                            ui.close_menu();
                        }
                    });
                }
                let a = &self.accounts[ai];
                avatar(ui, Pos2::new(rect.left() + PAD + 16.0, rect.center().y), 16.0, a.label.chars().next().unwrap_or('?'), &p, f(15.0));
                let tx = rect.left() + PAD + 32.0 + 12.0;
                let tw = rect.right() - tx - PAD;
                let tag = online::kind_tag(a);
                let bw = online::badge_width(ui, &tag, f(11.0));
                text_at(ui, Pos2::new(tx, rect.top() + 10.0), &a.label, f(15.0), p.text, tw - bw - 8.0);
                online::badge(ui, Pos2::new(rect.right() - PAD, rect.top() + 10.0), &tag, &p, f(11.0));
                text_at(ui, Pos2::new(tx, rect.top() + 31.0), &a.address, f(12.0), p.weak, tw);
                for fi in 0..a.folders.len() {
                    let fo = &a.folders[fi];
                    let (rect, resp) = ui.allocate_exact_size(vec2(SIDE_W, FOLDER_H), Sense::click());
                    let sel = self.acct == ai && self.folder == fi;
                    let inner = rect.shrink2(vec2(8.0, 0.0));
                    if sel {
                        ui.painter().rect_filled(inner, 6.0, p.selected);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(inner, 6.0, p.hover);
                    }
                    let name = shown_folder(&fo.name, &theme_labels);
                    text_at(ui, Pos2::new(rect.left() + PAD + 44.0, rect.center().y - 8.0), name, f(14.0), p.text, SIDE_W - 120.0);
                    let unread = fo.messages.iter().filter(|m| m.unread).count();
                    if unread > 0 {
                        text_right(ui, Pos2::new(rect.right() - PAD - 8.0, rect.center().y - 8.0), &unread.to_string(), f(13.0), style::readable(p.unread, if sel { p.selected } else { p.bg }, p.text));
                    }
                    if resp.clicked() {
                        action = Some(Action::Folder(ai, fi));
                    }
                }
                ui.add_space(PAD);
            }
            let r = ui.max_rect();
            ui.painter().vline(r.right() - 0.5, r.y_range(), egui::Stroke::new(1.0_f32, p.line));
        });

        // ---- message list ----
        let vis = self.visible();
        egui::SidePanel::left("list").exact_width(LIST_W).resizable(false).frame(Frame::none().fill(p.bg)).show_separator_line(false).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let folder = &self.accounts[self.acct].folders[self.folder];
            let unread = folder.messages.iter().filter(|m| m.unread).count();
            let (head, _) = ui.allocate_exact_size(vec2(LIST_W, LIST_HEAD_H), Sense::hover());
            text_at(ui, Pos2::new(head.left() + PAD + 16.0, head.center().y - 11.0), shown_folder(&folder.name, &theme_labels), f(18.0), p.text, 220.0);
            let count = if unread > 0 { format!("{unread} unread") } else { format!("{} messages", folder.messages.len()) };
            text_right(ui, Pos2::new(head.right() - PAD, head.center().y - 8.0), &count, f(13.0), p.weak);
            ui.painter().hline(head.x_range(), head.bottom(), egui::Stroke::new(1.0_f32, p.line));
            if vis.is_empty() {
                ui.add_space(PAD);
                let (r, _) = ui.allocate_exact_size(vec2(LIST_W, 24.0), Sense::hover());
                let acct_id = self.accounts[self.acct].id;
                let msg = if !self.query.trim().is_empty() {
                    "No messages match your search."
                } else if self.online.signed_in.contains(&acct_id) && folder.messages.is_empty() && self.accounts[self.acct].folders.len() == 1 {
                    if self.online.on { "Downloading your mail…" } else { "Nothing downloaded yet. Switch to Online to download it." }
                } else {
                    "Nothing here."
                };
                text_at(ui, Pos2::new(r.left() + PAD + 16.0, r.top()), msg, f(14.0), p.weak, LIST_W - 2.0 * PAD);
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                for &i in &vis {
                    let m = &folder.messages[i];
                    let (rect, resp) = ui.allocate_exact_size(vec2(LIST_W, ROW_H), Sense::click());
                    let sel = self.msg == Some(i);
                    if sel {
                        ui.painter().rect_filled(rect, 0.0, p.selected);
                        ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(3.0, ROW_H)), 0.0, p.accent);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 0.0, p.hover);
                    }
                    let x = rect.left() + PAD + 16.0;
                    let w = rect.right() - PAD - x;
                    if m.unread {
                        ui.painter().circle_filled(Pos2::new(rect.left() + PAD + 3.0, rect.top() + 20.0), 4.0, p.unread);
                    }
                    let name_font = f(14.0);
                    let row_bg = if sel { p.selected } else { p.bg };
                    let name_color = if m.unread { style::readable(p.unread, row_bg, p.text) } else { p.text };
                    text_right(ui, Pos2::new(rect.right() - PAD, rect.top() + 12.0), &m.short_date, f(12.0), p.weak);
                    text_at(ui, Pos2::new(x, rect.top() + 12.0), &m.from_name, name_font, name_color, w - 64.0);
                    text_at(ui, Pos2::new(x, rect.top() + 30.0), &m.subject, f(14.0), p.text, w);
                    let bw = online::badge_width(ui, &m.source, f(11.0));
                    let risk = online::risk_tag(m.risk);
                    let rw = risk.map_or(0.0, |(t, _)| online::badge_width(ui, t, f(11.0)) + 6.0);
                    let taken = bw + rw;
                    text_at(ui, Pos2::new(x, rect.top() + 49.0), &m.preview, f(12.0), p.weak, w - if taken > 0.0 { taken + 8.0 } else { 0.0 });
                    online::badge(ui, Pos2::new(rect.right() - PAD, rect.top() + 48.0), &m.source, &p, f(11.0));
                    if let Some((t, c)) = risk {
                        online::badge_colored(ui, Pos2::new(rect.right() - PAD - bw - if bw > 0.0 { 6.0 } else { 0.0 }, rect.top() + 48.0), t, c, &p, f(11.0));
                    }
                    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0_f32, p.line));
                    if resp.clicked() {
                        action = Some(Action::Select(i));
                    }
                }
            });
            let r = ui.max_rect();
            ui.painter().vline(r.right() - 0.5, r.y_range(), egui::Stroke::new(1.0_f32, p.line));
        });

        // ---- reading pane ----
        let acct = &self.accounts[self.acct];
        let can_archive = acct.folders[self.folder].name != "Archive";
        egui::CentralPanel::default().frame(Frame::none().fill(p.bg).inner_margin(Margin::same(PAD * 2.0))).show(ctx, |ui| {
            match self.msg.and_then(|i| acct.folders[self.folder].messages.get(i)) {
                Some(m) => {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    ui.horizontal(|ui| {
                        if m.draft {
                            if ui.button("Edit").clicked() {
                                action = Some(Action::EditDraft);
                            }
                            if ui.button("Delete draft").clicked() {
                                action = Some(Action::DeleteDraft);
                            }
                        } else {
                            if ui.button("Reply").clicked() {
                                action = Some(Action::Reply);
                            }
                            if ui.add_enabled(can_archive && !real, egui::Button::new(theme_labels.archive_or("Archive"))).on_disabled_hover_text("Moving mail on the server is not built yet").clicked() {
                                action = Some(Action::Archive);
                            }
                        }
                    });
                    ui.add_space(PAD);
                    ui.label(egui::RichText::new(&m.subject).size(22.0).color(p.text));
                    ui.add_space(PAD / 2.0);
                    let (hdr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
                    avatar(ui, Pos2::new(hdr.left() + 20.0, hdr.center().y), 20.0, m.from_name.chars().next().unwrap_or('?'), &p, f(18.0));
                    let tx = hdr.left() + 52.0;
                    text_at(ui, Pos2::new(tx, hdr.top() + 6.0), &m.from_name, f(15.0), p.text, hdr.right() - tx - 220.0);
                    text_at(ui, Pos2::new(tx, hdr.top() + 27.0), &format!("<{}>  to me", m.from_addr), f(12.0), p.weak, hdr.right() - tx - 220.0);
                    text_right(ui, Pos2::new(hdr.right(), hdr.top() + 6.0), &m.long_date, f(12.0), p.weak);
                    online::badge(ui, Pos2::new(hdr.right(), hdr.top() + 26.0), &m.source, &p, f(11.0));
                    let how = if m.draft {
                        if m.synced { "Draft, saved on this computer and in your provider's Drafts folder".to_string() } else { "Draft, saved on this computer (copied to your provider's Drafts folder at the next sync)".to_string() }
                    } else if !m.via_peer { format!("Travelled via your provider ({})", acct.label) } else { "Travelled directly from a peer, no provider".to_string() };
                    ui.add(egui::Label::new(egui::RichText::new(how).size(12.0).color(p.accent)).truncate());
                    ui.add_space(PAD / 2.0);
                    if let (Some(v), false) = (&m.verdict, m.draft)
                        && let Some((_, color)) = online::risk_tag(v.level) {
                            let fill = p.bg.lerp_to_gamma(color, 0.16);
                            Frame::none().fill(fill).stroke(egui::Stroke::new(1.0_f32, color)).rounding(6.0).inner_margin(Margin::same(10.0)).show(ui, |ui| {
                                ui.set_width(ui.available_width().min(680.0) - 22.0);
                                ui.label(egui::RichText::new(v.headline()).strong().size(14.0).color(style::readable(color, fill, p.text)));
                                for r in v.reasons.iter().take(6) {
                                    ui.label(egui::RichText::new(format!("•  {r}")).size(13.0).color(p.text));
                                }
                                if !v.reasons.is_empty() {
                                    ui.label(egui::RichText::new("Don't click links or open attachments. To reach the company, type its website address yourself.").size(12.0).color(p.weak));
                                }
                            });
                            ui.add_space(PAD / 2.0);
                        }
                    if !m.draft && !self.prefs.keep_ads && (!m.removed.is_empty() || m.show_original) {
                        ui.horizontal(|ui| {
                            let text = if m.show_original { "Showing the message as it arrived".to_string() } else { format!("{} from this message", m.removed.summary()) };
                            ui.label(egui::RichText::new(text).size(12.0).color(p.weak));
                            if ui.small_button(if m.show_original { "Hide ads again" } else { "Show original" }).clicked() {
                                action = Some(Action::ToggleOriginal);
                            }
                        });
                        ui.add_space(PAD / 2.0);
                    }
                    let (line_r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                    ui.painter().rect_filled(line_r, 0.0, p.line);
                    ui.add_space(PAD);
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(680.0));
                        ui.label(egui::RichText::new(m.body.as_deref().unwrap_or_default()).size(15.0));
                    });
                }
                None => {
                    let r = ui.available_rect_before_wrap();
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, "Select a message to read it", f(15.0), p.weak);
                }
            }
        });

        // ---- compose window ----
        let (mut close, mut discard, mut save_draft, mut send_now) = (false, false, false, false);
        let (online_now, sending) = (self.online.on, self.online.sending);
        if let Some(c) = self.compose.as_mut() {
            let mut open = true;
            let names: Vec<String> = self.accounts.iter().map(|a| match online::kind_tag(a).as_str() {
                "" => a.address.clone(),
                tag => format!("{}  ({tag})", a.address),
            }).collect();
            let can_send = online_now && !sending && self.online.signed_in.contains(&self.accounts[c.from].id);
            egui::Window::new(theme_labels.compose_or("Compose")).open(&mut open).collapsible(false).resizable([true, false]).min_width(420.0).default_width(560.0).show(ctx, |ui| {
                // The fields follow the window width, so dragging its left or right edge stretches them.
                let field_w = (ui.available_width() - 96.0).max(200.0);
                egui::Grid::new("compose").num_columns(2).spacing([PAD, 8.0]).show(ui, |ui| {
                    ui.label("From");
                    egui::ComboBox::from_id_salt("from").width(field_w).selected_text(names[c.from].clone()).show_ui(ui, |ui| {
                        for (i, n) in names.iter().enumerate() {
                            ui.selectable_value(&mut c.from, i, n);
                        }
                    });
                    ui.end_row();
                    ui.label("To");
                    ui.add_sized([field_w, 32.0], egui::TextEdit::singleline(&mut c.to).vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)));
                    ui.end_row();
                    ui.label("Subject");
                    ui.add_sized([field_w, 32.0], egui::TextEdit::singleline(&mut c.subject).vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)));
                    ui.end_row();
                });
                ui.add_space(8.0);
                ui.add_sized([ui.available_width(), 200.0], egui::TextEdit::multiline(&mut c.body));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let tip = if sending { "Sending…" } else if !online_now { "Switch to Online to send" } else { "This account has no saved sign-in" };
                    if ui.add_enabled(can_send, egui::Button::new(if sending { "Sending…" } else { "Send" })).on_disabled_hover_text(tip).clicked() {
                        send_now = true;
                    }
                    if ui.add_enabled(real && !sending, egui::Button::new("Save draft")).on_disabled_hover_text("Demo data keeps nothing").clicked() {
                        save_draft = true;
                    }
                    if ui.add_enabled(!sending, egui::Button::new("Discard")).clicked() {
                        discard = true;
                    }
                });
                let note = if online_now { "Sends right away through the account you chose." } else { "Offline: write freely, it is saved as a draft. Switch to Online to send." };
                ui.label(egui::RichText::new(note).color(p.weak).size(12.0));
                if let Some(e) = &self.compose_error {
                    ui.add_space(8.0);
                    ui.colored_label(style::readable(Color32::from_rgb(230, 80, 80), p.surface, p.text), e);
                }
            });
            if !open && !sending {
                close = true;
            }
        }
        if send_now {
            self.send_compose(ctx);
        }
        if save_draft {
            self.compose_error = None;
            match self.save_compose_draft() {
                Ok(_) => {
                    self.online.note = Some("Draft saved on this computer.".into());
                    close = true;
                }
                Err(e) => self.compose_error = Some(e),
            }
            if self.compose_error.is_some() {
                close = false;
            }
        }
        if discard {
            self.delete_compose_draft();
            self.compose = None;
            self.compose_error = None;
            close = false;
        }
        if close {
            self.close_compose_keeping_draft();
        }
        if let Some(a) = action {
            self.apply(a);
        }
        self.settings_window(ctx, &p);
        self.offline_confirm_window(ctx, &p);
        self.add_account_window(ctx, &p);
        self.eject_window(ctx, &p);
        let _ = (TextStyle::Body, Rect::NOTHING);
    }
}

impl eframe::App for GardenApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ui(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_renders_a_frame_headless() {
        let mut app = GardenApp::new();
        for id in app.theme_ids() {
            app.set_theme(id);
            let ctx = egui::Context::default();
            let out = ctx.run(egui::RawInput::default(), |ctx| app.ui(ctx));
            assert!(!out.shapes.is_empty(), "{id} drew nothing");
        }
    }

    #[test]
    fn archive_moves_message_and_reply_prefills() {
        let mut app = GardenApp::new();
        let before = app.accounts[0].folders[0].messages.len();
        app.apply(Action::Reply);
        let c = app.compose.as_ref().unwrap();
        assert_eq!(c.to, "ada@example.org");
        assert!(c.subject.starts_with("Re: "));
        app.apply(Action::Archive);
        assert_eq!(app.accounts[0].folders[0].messages.len(), before - 1);
        assert_eq!(app.accounts[0].folders[2].messages.len(), 1);
        assert!(app.msg.is_none());
    }

    #[test]
    fn search_filters_and_selecting_marks_read() {
        let mut app = GardenApp::new();
        app.query = "build".into();
        assert_eq!(app.visible().len(), 1);
        app.query = "zzz".into();
        assert_eq!(app.visible().len(), 0);
        app.query.clear();
        let unread = app.accounts[0].folders[0].messages.iter().filter(|m| m.unread).count();
        app.apply(Action::Select(1));
        let now = app.accounts[0].folders[0].messages.iter().filter(|m| m.unread).count();
        assert_eq!(now, unread - 1);
    }

    fn seeded_mailbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("garden-ui-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mail.db");
        let c = store::open_encrypted(&path, "open sesame").unwrap();
        c.execute("INSERT INTO accounts(label,address,provider,imap_host,smtp_host) VALUES('Proton','me@proton.me','Proton Mail, through Bridge','h','h')", []).unwrap();
        c.execute("INSERT INTO folders(account_id,name) VALUES(1,'INBOX')", []).unwrap();
        c.execute(
            "INSERT INTO messages(folder_id,uid,subject,from_addr,date_ts,seen,preview,raw_mime) VALUES(1,1,'Real subject','Ada <ada@example.org>',1794993240,0,'hello there',?1)",
            [&b"Subject: Real subject\r\n\r\nhello there, this is the real body"[..]],
        )
        .unwrap();
        path
    }

    fn frame(app: &mut GardenApp) -> usize {
        let ctx = egui::Context::default();
        ctx.run(egui::RawInput::default(), |ctx| app.ui(ctx)).shapes.len()
    }

    #[test]
    fn locked_mailbox_needs_the_right_passphrase_and_shows_real_mail() {
        let path = seeded_mailbox("unlock");
        let mut app = GardenApp::locked(path);
        assert!(frame(&mut app) > 0, "lock screen draws");
        assert!(app.accounts.is_empty(), "nothing is read before unlocking");
        assert!(app.unlock("wrong").is_err());
        assert!(app.lock.is_some() && app.conn.is_none());
        app.unlock("open sesame").unwrap();
        assert!(app.lock.is_none());
        let m = &app.accounts[0].folders[0].messages[0];
        assert_eq!((m.subject.as_str(), m.from_name.as_str(), m.long_date.as_str()), ("Real subject", "Ada", "Wed, 18 Nov 2026, 09:14 UTC"));
        assert!(m.unread && m.body.is_none());
        assert!(frame(&mut app) > 0, "mailbox draws");
    }

    #[test]
    fn opening_marks_read_locally_and_loads_body() {
        let mut app = GardenApp::locked(seeded_mailbox("read"));
        app.unlock("open sesame").unwrap();
        app.apply(Action::Select(0));
        let m = &app.accounts[0].folders[0].messages[0];
        assert!(!m.unread);
        assert_eq!(m.body.as_deref(), Some("hello there, this is the real body"));
        let conn = app.conn.as_ref().unwrap();
        let (seen, local): (bool, bool) = conn.query_row("SELECT seen, read_local FROM messages", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert!(!seen && local, "server flag untouched, local flag set");
        app.apply(Action::Archive);
        assert_eq!(app.accounts[0].folders[0].messages.len(), 1, "archive is disabled with a real mailbox");
    }

    use garden_core::accounts::{self as acc, Downloaded, ProviderKind};

    /// A mailbox that has one Gmail account with a sign-in and one stored message.
    fn signed_in_mailbox(name: &str) -> GardenApp {
        let dir = std::env::temp_dir().join(format!("garden-ui-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mail.db");
        let c = store::open_keyfile(&path).unwrap();
        let id = acc::add_account(&c, ProviderKind::Gmail, "ada@example.org", "", "abcd efgh ijkl mnop").unwrap();
        c.execute("INSERT INTO folders(account_id,name) VALUES(?1,'INBOX')", [id]).unwrap();
        c.execute(
            "INSERT INTO messages(folder_id,uid,subject,from_addr,date_ts,seen,preview,raw_mime) VALUES(1,1,'Hello','Bob <bob@example.org>',1794993240,0,'hi',?1)",
            [&b"Subject: Hello\r\n\r\nbody"[..]],
        )
        .unwrap();
        drop(c);
        let mut app = GardenApp::locked(path);
        app.open_keyfile_mailbox().unwrap();
        app
    }

    fn compose_with(app: &mut GardenApp, to: &str, subject: &str, body: &str) {
        app.compose = Some(Compose { draft_id: None, from: 0, to: to.into(), subject: subject.into(), body: body.into() });
    }

    #[test]
    fn it_starts_offline_and_connects_to_nothing() {
        let mut app = signed_in_mailbox("offline-start");
        assert!(!app.online.on);
        assert!(app.can_connect() && app.online.signed_in.contains(&app.accounts[0].id));
        frame(&mut app);
        assert!(app.online.health.is_empty(), "no sync was started");
        assert!(!app.prefs.online);
    }

    #[test]
    fn mail_is_tagged_with_the_provider_it_came_from() {
        let app = signed_in_mailbox("tags");
        assert_eq!(app.accounts[0].kind, "gmail");
        assert_eq!(app.accounts[0].folders[0].messages[0].source, "Gmail");
        assert_eq!(online::kind_tag(&app.accounts[0]), "Gmail");
    }

    #[test]
    fn drafts_are_written_saved_edited_and_deleted_while_offline() {
        let mut app = signed_in_mailbox("drafts");
        compose_with(&mut app, "friend@example.org", "Plan", "first thoughts");
        app.save_compose_draft().unwrap();
        let drafts = app.accounts[0].folders.iter().find(|f| f.name == reader::DRAFTS).expect("a Drafts folder appears");
        assert_eq!((drafts.messages.len(), drafts.messages[0].subject.as_str(), drafts.messages[0].source.as_str()), (1, "Plan", "Gmail"));
        assert_eq!(app.pending_db, 1);
        // Closing the window keeps the work.
        compose_with(&mut app, "", "", "half a sentence");
        app.close_compose_keeping_draft();
        assert_eq!(app.accounts[0].folders.iter().find(|f| f.name == reader::DRAFTS).unwrap().messages.len(), 2);
        // Edit the first one.
        app.acct = 0;
        app.folder = app.accounts[0].folders.iter().position(|f| f.name == reader::DRAFTS).unwrap();
        let idx = app.accounts[0].folders[app.folder].messages.iter().position(|m| m.subject == "Plan").unwrap();
        app.apply(Action::Select(idx));
        app.apply(Action::EditDraft);
        let c = app.compose.as_mut().unwrap();
        assert_eq!((c.to.as_str(), c.body.as_str()), ("friend@example.org", "first thoughts"));
        c.body = "final words".into();
        app.save_compose_draft().unwrap();
        assert_eq!(app.accounts[0].folders[app.folder].messages.len(), 2, "updated in place, not duplicated");
        // Delete it.
        app.compose = None;
        let idx = app.accounts[0].folders[app.folder].messages.iter().position(|m| m.subject == "Plan").unwrap();
        app.apply(Action::Select(idx));
        app.apply(Action::DeleteDraft);
        assert_eq!(app.pending_db, 1);
        // An empty window leaves nothing behind.
        compose_with(&mut app, "", "", "");
        app.close_compose_keeping_draft();
        assert_eq!(app.pending_db, 1);
        frame(&mut app);
    }

    #[test]
    fn sending_needs_online_and_never_lets_a_header_through() {
        let mut app = signed_in_mailbox("send");
        let ctx = egui::Context::default();
        compose_with(&mut app, "friend@example.org", "Hello", "hi");
        app.send_compose(&ctx);
        assert!(app.compose_error.as_deref().unwrap().contains("Online"), "{:?}", app.compose_error);
        assert!(!app.online.sending);
        // Pretend the switch is on without starting any network work.
        app.online.on = true;
        for (to, subject) in [("friend@example.org\r\nBcc: spy@example.org", "Hello"), ("friend@example.org", "Hi\nBcc: spy@example.org"), ("", "Hello"), ("not-an-address", "Hello")] {
            compose_with(&mut app, to, subject, "hi");
            app.compose_error = None;
            app.send_compose(&ctx);
            assert!(app.compose_error.is_some() && !app.online.sending, "{to:?} / {subject:?} must be refused before anything is sent");
        }
        assert_eq!(app.pending_db, 0, "a refused message is not even saved as a draft");
        app.online.on = false;
    }

    #[test]
    fn going_offline_asks_first_when_mail_is_missing() {
        let mut app = signed_in_mailbox("confirm");
        app.online.on = true;
        app.request_offline();
        let lines = app.online.confirm_offline.clone().expect("never synced, so it asks");
        assert!(lines[0].contains("Gmail") && lines[0].contains("nothing is downloaded"), "{lines:?}");
        assert!(app.online.on, "still online until the person decides");
        app.online.confirm_offline = None;
        // Partial download (for example a storage limit): tells how many are left.
        let id = app.accounts[0].id;
        let partial = garden_core::mirror::Report { deferred: 3, ..Default::default() };
        acc::record_sync(app.conn.as_ref().unwrap(), id, &partial, 1).unwrap();
        app.request_offline();
        assert!(app.online.confirm_offline.as_ref().unwrap()[0].contains("3 messages not downloaded"));
        app.go_offline();
        assert!(!app.online.on && app.online.confirm_offline.is_none() && !app.prefs.online, "going offline anyway always works");
        // Fully downloaded: no question.
        acc::record_sync(app.conn.as_ref().unwrap(), id, &Default::default(), 2).unwrap();
        assert_eq!(acc::downloaded(app.conn.as_ref().unwrap(), id).unwrap(), Downloaded::Complete { at: 2 });
        app.online.on = true;
        app.request_offline();
        assert!(!app.online.on && app.online.confirm_offline.is_none());
    }

    #[test]
    fn the_switch_chip_and_windows_draw_in_every_theme() {
        let mut app = signed_in_mailbox("draw");
        let ctx = egui::Context::default();
        app.open_add_account();
        for id in app.theme_ids() {
            app.set_theme(id);
            for on in [false, true] {
                app.online.on = on;
                app.online.health.insert(app.accounts[0].id, online::Health::Fine { at: 1 });
                if let Some(a) = app.online.add.as_mut() {
                    a.kind = Some(ProviderKind::Proton);
                }
                app.online.confirm_offline = if on { Some(vec!["x".into()]) } else { None };
                let out = ctx.run(egui::RawInput::default(), |ctx| app.ui(ctx));
                assert!(!out.shapes.is_empty(), "{id}");
                app.online.health.clear();
            }
        }
    }

    #[test]
    fn guests_and_demo_data_cannot_go_online() {
        let mut app = GardenApp::new();
        assert!(!app.can_connect());
        app.go_online(&egui::Context::default());
        assert!(!app.online.on);
        let mut guest = GardenApp::new();
        guest.open_guest().unwrap();
        assert!(!guest.can_connect());
        guest.open_add_account();
        assert!(guest.online.add.is_none());
    }

    #[test]
    fn an_account_can_be_hidden_and_brought_back() {
        let mut app = signed_in_mailbox("hide");
        let conn = app.conn.as_ref().unwrap();
        let second = acc::add_account(conn, ProviderKind::Proton, "ada@proton.example", "", "p").unwrap();
        app.reload_accounts();
        assert_eq!(app.accounts.len(), 2);
        let first = app.accounts[0].id;
        app.apply(Action::Hide(first));
        assert_eq!(app.accounts.iter().map(|a| a.id).collect::<Vec<_>>(), vec![second]);
        frame(&mut app);
        // The last visible account can't be hidden: you'd have nothing left.
        app.apply(Action::Hide(second));
        assert_eq!(app.accounts.len(), 1);
        assert_eq!(acc::hidden_accounts(app.conn.as_ref().unwrap()).unwrap().len(), 1);
        acc::set_hidden(app.conn.as_ref().unwrap(), first, false).unwrap();
        app.reload_accounts();
        assert_eq!(app.accounts.len(), 2);
    }

    fn wait_for(app: &mut GardenApp, ctx: &egui::Context, done: impl Fn(&GardenApp) -> bool) {
        for _ in 0..200 {
            app.poll_online(ctx);
            if done(app) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("background work did not finish");
    }

    #[test]
    fn eject_saves_a_checked_file_then_removes_the_account_and_import_brings_it_back() {
        let mut app = signed_in_mailbox("eject");
        let ctx = egui::Context::default();
        let id = app.accounts[0].id;
        app.open_eject(id);
        let dir = std::env::temp_dir().join(format!("garden-ui-eject-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        app.online.eject.as_mut().unwrap().dir = dir.display().to_string();
        // Mismatched passphrases are refused before anything is written.
        {
            let e = app.online.eject.as_mut().unwrap();
            (e.pass, e.pass2) = ("longenough1".into(), "different".into());
        }
        app.start_export(&ctx);
        assert!(app.online.eject.as_ref().unwrap().error.is_some() && !dir.exists());
        {
            let e = app.online.eject.as_mut().unwrap();
            (e.pass, e.pass2) = (String::new(), String::new());
        }
        frame(&mut app);
        app.start_export(&ctx);
        wait_for(&mut app, &ctx, |a| a.online.eject.as_ref().is_some_and(|e| e.saved.is_some() || e.error.is_some()));
        let (path, summary) = app.online.eject.as_ref().unwrap().saved.clone().expect("saved and checked");
        assert!(path.exists() && summary.messages == 1);
        assert_eq!(app.accounts.len(), 1, "nothing is removed until the person confirms");
        // Confirm and remove (what the button does).
        garden_core::accounts::remove_account(app.conn.as_ref().unwrap(), id).unwrap();
        app.online.eject = None;
        app.reload_accounts();
        assert!(app.accounts.is_empty());
        frame(&mut app);
        // Import it back from the Add account window.
        app.open_add_account();
        app.online.add.as_mut().unwrap().import_path = path.display().to_string();
        app.start_import(&ctx);
        wait_for(&mut app, &ctx, |a| a.online.add.as_ref().is_some_and(|x| x.existing.is_some()) || a.online.add.as_ref().is_some_and(|x| x.error.is_some()));
        assert_eq!(app.accounts.len(), 1);
        assert_eq!(app.accounts[0].folders[0].messages.len(), 1);
        assert!(!app.online.signed_in.contains(&app.accounts[0].id), "the password did not travel");
        assert!(app.online.add.as_ref().unwrap().existing.is_some(), "it asks you to sign in again");
        frame(&mut app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_an_account_deletes_its_copy_and_sign_in() {
        let mut app = signed_in_mailbox("remove");
        let id = app.accounts[0].id;
        acc::remove_account(app.conn.as_ref().unwrap(), id).unwrap();
        app.reload_accounts();
        assert!(app.accounts.is_empty() && app.online.signed_in.is_empty());
        frame(&mut app);
    }

    #[test]
    fn empty_mailbox_shows_a_helpful_screen() {
        let dir = std::env::temp_dir().join(format!("garden-ui-test-{}-empty", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mail.db");
        drop(store::open_encrypted(&path, "pw").unwrap());
        let mut app = GardenApp::locked(path);
        app.unlock("pw").unwrap();
        assert!(frame(&mut app) > 0);
    }

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("garden-ui-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("mail.db")
    }

    #[test]
    fn new_mailbox_can_be_created_without_a_passphrase() {
        let path = temp_path("nopass");
        let mut app = GardenApp::locked(path.clone());
        assert!(app.welcome.is_some() && app.lock.is_none());
        assert!(frame(&mut app) > 0, "welcome screen draws");
        app.create_mailbox("Ada", "", "").unwrap();
        assert!(app.welcome.is_none() && app.conn.is_some());
        assert_eq!(store::protection_of(&path), Some(Protection::KeyFile));
        drop(app);
        // next start: welcome again (open), no password asked
        let mut app = GardenApp::locked(path.clone());
        assert!(app.welcome.as_ref().unwrap().exists);
        assert_eq!(app.prefs.display_name.as_deref(), Some("Ada"));
        app.open_keyfile_mailbox().unwrap();
        // skip-welcome opens straight to the mailbox
        app.prefs.skip_welcome = true;
        app.save_prefs();
        drop(app);
        let app = GardenApp::locked(path);
        assert!(app.welcome.is_none() && app.lock.is_none() && app.conn.is_some());
    }

    #[test]
    fn creating_with_a_passphrase_checks_it_and_locks_next_time() {
        let path = temp_path("withpass");
        let mut app = GardenApp::locked(path.clone());
        assert!(app.create_mailbox("", "short", "short").is_err());
        assert!(app.create_mailbox("", "long enough pw", "different").is_err());
        assert!(app.welcome.is_some());
        app.create_mailbox("", "long enough pw", "long enough pw").unwrap();
        drop(app);
        let app = GardenApp::locked(path);
        assert!(app.lock.is_some() && app.welcome.is_none());
    }

    #[test]
    fn an_idle_passphrase_mailbox_locks_itself_and_keeps_the_message_being_written() {
        let path = temp_path("idlelock");
        let mut app = GardenApp::locked(path.clone());
        app.create_mailbox("", "long enough pw", "long enough pw").unwrap();
        app.conn.as_ref().unwrap().execute("INSERT INTO accounts(label,address,provider,imap_host,smtp_host,kind) VALUES('ada','ada@proton.me','Proton','h','h','proton')", []).unwrap();
        app.reload_accounts();
        assert!(frame(&mut app) > 0 && app.conn.is_some());
        app.compose = Some(Compose { draft_id: None, from: 0, to: "friend@example.org".into(), subject: "hi".into(), body: "half written".into() });
        // Recent use: stays open.
        app.last_activity = std::time::Instant::now();
        frame(&mut app);
        assert!(app.conn.is_some() && app.lock.is_none());
        // Idle for longer than the limit: locks.
        app.last_activity = std::time::Instant::now() - std::time::Duration::from_secs(16 * 60);
        frame(&mut app);
        assert!(app.conn.is_none() && app.lock.is_some() && app.online.key.is_none() && app.accounts.is_empty() && app.compose.is_none());
        // The right passphrase opens it again, and the draft is there.
        assert!(app.unlock("wrong wrong").is_err());
        app.unlock("long enough pw").unwrap();
        assert!(reader::draft_count(app.conn.as_ref().unwrap()).unwrap() == 1, "the half-written message was saved as a draft");
        // "Never" is honoured, and a mailbox with no passphrase has nothing to lock.
        app.prefs.idle_lock_min = Some(0);
        app.last_activity = std::time::Instant::now() - std::time::Duration::from_secs(5 * 3600);
        frame(&mut app);
        assert!(app.conn.is_some());
    }

    /// Hammer the window with random user actions and outside changes (accounts removed or hidden
    /// underneath it, mail arriving, drafts deleted) and draw a frame after every step. Nothing may panic.
    #[test]
    fn random_actions_and_outside_changes_never_panic() {
        let path = temp_path("chaos");
        let mut app = GardenApp::locked(path);
        app.create_mailbox("", "", "").unwrap();
        for i in 1..=3 {
            let conn = app.conn.as_ref().unwrap();
            conn.execute("INSERT INTO accounts(label,address,provider,imap_host,smtp_host,kind) VALUES (?1,?2,'Proton','h','h','proton')", [format!("acct{i}"), format!("a{i}@proton.me")]).unwrap();
            conn.execute("INSERT INTO folders(account_id,name) VALUES (?1,'INBOX'),(?1,'Sent')", [i]).unwrap();
            for f in 0..2 {
                for m in 0..4 {
                    let raw = format!("From: Grace <g@example.org>\r\nSubject: m{i}{f}{m}\r\n\r\nbody {m}\r\n");
                    conn.execute("INSERT INTO messages(folder_id,uid,subject,from_addr,seen,preview,raw_mime) VALUES ((SELECT id FROM folders WHERE account_id=?1 AND name=?2),?3,'s','g@example.org',0,'p',?4)", garden_core::rusqlite::params![i, if f == 0 { "INBOX" } else { "Sent" }, m, raw.as_bytes()]).unwrap();
                }
            }
            garden_core::accounts::save_draft(conn, None, i, "x@example.org", "draft", "text", 1).unwrap();
        }
        app.reload_accounts();
        let mut seed = 0x2545F4914F6CDD1Du64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        for step in 0..400 {
            let n_acc = app.accounts.len().max(1);
            match next(10) {
                0 | 1 => {
                    app.acct = next(n_acc).min(app.accounts.len().saturating_sub(1));
                    app.folder = 0;
                    app.msg = None;
                }
                2 => {
                    if let Some(a) = app.accounts.get(app.acct) {
                        app.folder = next(a.folders.len());
                        app.msg = None;
                    }
                }
                3 | 4 => {
                    if let Some(f) = app.accounts.get(app.acct).and_then(|a| a.folders.get(app.folder)) {
                        if !f.messages.is_empty() {
                            let i = next(f.messages.len());
                            app.apply(Action::Select(i));
                        }
                    }
                }
                5 => app.apply(Action::ToggleOriginal),
                6 => app.apply(Action::DeleteDraft),
                7 => {
                    // Outside change: an account is removed or hidden while the window is open.
                    let id = next(3) as i64 + 1;
                    let conn = app.conn.as_ref().unwrap();
                    if next(2) == 0 {
                        let _ = garden_core::accounts::set_hidden(conn, id, next(2) == 0);
                    } else {
                        let _ = garden_core::accounts::remove_account(conn, id);
                    }
                    app.reload_accounts();
                }
                8 => {
                    // Outside change: mail arrives or disappears.
                    let conn = app.conn.as_ref().unwrap();
                    let _ = conn.execute("DELETE FROM messages WHERE id IN (SELECT id FROM messages ORDER BY RANDOM() LIMIT 2)", []);
                    app.reload_accounts();
                }
                _ => app.reload_accounts(),
            }
            let drew = frame(&mut app);
            assert!(drew > 0, "step {step} drew nothing");
            assert!(app.acct < app.accounts.len().max(1), "step {step}: account index out of range");
        }
    }

    #[test]
    fn guest_session_writes_nothing() {
        let path = temp_path("guest");
        let mut app = GardenApp::locked(path.clone());
        app.open_guest().unwrap();
        assert!(app.guest && app.conn.is_some());
        assert!(frame(&mut app) > 0);
        assert!(!path.exists(), "no mailbox file was created");
    }

    #[test]
    fn settings_window_and_quotes_render_and_persist() {
        let path = temp_path("settings");
        let mut app = GardenApp::locked(path.clone());
        app.settings_open = true;
        assert!(frame(&mut app) > 0);
        assert!(app.prefs.quotes.add_custom("my own words", "me"));
        app.save_prefs();
        let again = GardenApp::locked(path);
        assert_eq!(again.prefs.quotes.custom.len(), 1);
        assert!(again.quote.is_some());
    }

    fn chooser_env(name: &str) -> (PathBuf, ChooseInfo) {
        let base = temp_path(name).parent().unwrap().to_path_buf();
        let exe = base.join("app");
        std::fs::create_dir_all(&exe).unwrap();
        let info = ChooseInfo {
            drives: vec![Drive { mount: base.clone(), fs: "exfat".into(), name: "STICK".into(), removable: true }],
            running_from: Some(0),
            standard: Some(base.join("standard")),
            missing: None,
            exe_dir: Some(exe),
            user_file: Some(base.join("cfg").join("location.txt")),
        };
        (base, info)
    }

    #[test]
    fn first_run_asks_and_chooses_nothing_by_itself() {
        let (base, info) = chooser_env("ask");
        let mut app = GardenApp::choosing(info);
        assert!(frame(&mut app) > 0, "chooser draws");
        assert!(app.chooser.is_some() && app.conn.is_none() && app.welcome.is_none());
        assert!(!base.join("standard").exists() && !base.join("cfg").exists(), "nothing created or saved before the person picks");
        assert!(!base.join("app").join("sidequest-location.txt").exists());
    }

    #[test]
    fn picking_a_folder_remembers_it_and_goes_on_to_the_welcome_screen() {
        let (base, info) = chooser_env("pick");
        let mut app = GardenApp::choosing(info);
        let mine = base.join("Sidequest Mail"); // the person makes this folder themselves
        std::fs::create_dir_all(&mine).unwrap();
        app.choose_folder(mine.clone()).unwrap();
        assert!(app.chooser.is_none() && app.welcome.is_some());
        assert_eq!(app.db_path.as_deref(), Some(mine.join("mail.db").as_path()));
        assert!(app.portable.is_some(), "the folder is on a listed drive, so the drive note shows");
        assert!(frame(&mut app) > 0);
        assert!(base.join("cfg").join("location.txt").exists());
        // next start: no question, straight to the welcome screen in that folder
        assert!(matches!(garden_core::paths::saved_choice(Some(&base.join("app")), Some(&base.join("cfg").join("location.txt"))), Some(garden_core::paths::Saved::Found(_))));
    }

    #[test]
    fn a_missing_or_unwritable_folder_is_refused() {
        let (base, info) = chooser_env("refuse");
        let mut app = GardenApp::choosing(info);
        assert!(app.choose_folder(base.join("does-not-exist")).is_err());
        assert!(app.chooser.is_some());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro = base.join("readonly");
            std::fs::create_dir_all(&ro).unwrap();
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o500)).unwrap();
            // running as root can write anywhere, so only check when the folder really is read-only
            if std::fs::write(ro.join("t"), b"x").is_err() {
                assert!(app.choose_folder(ro).is_err());
            }
        }
    }

    #[test]
    fn missing_earlier_choice_is_explained() {
        let (_b, mut info) = chooser_env("gone");
        info.missing = Some(PathBuf::from("/run/media/ada/STICK/Sidequest Mail"));
        let mut app = GardenApp::choosing(info);
        assert!(frame(&mut app) > 0);
    }

    #[test]
    fn storage_is_unlimited_by_default_and_a_limit_is_remembered_only_if_set() {
        let path = temp_path("storage");
        let mut app = GardenApp::locked(path.clone());
        app.create_mailbox("", "", "").unwrap();
        assert_eq!(app.prefs.storage_cap_mb, None, "no limit unless the person sets one");
        assert_eq!(app.prefs.keep_free_mb, None);
        app.settings_open = true;
        assert!(frame(&mut app) > 0, "Settings with the Storage section draws");
        assert!(!app.storage.cap_on);
        // the person sets 30 GB
        app.prefs.storage_cap_mb = Some(30 * 1024);
        app.save_prefs();
        drop(app);
        let mut app = GardenApp::locked(path);
        app.open_keyfile_mailbox().unwrap();
        assert_eq!(app.prefs.storage_cap_mb, Some(30 * 1024));
        assert!(app.storage.cap_on && app.storage.cap_value == "30" && app.storage.cap_unit == 1, "shown as 30 GB");
        app.settings_open = true;
        assert!(frame(&mut app) > 0);
    }

    #[test]
    fn sizes_show_in_a_tidy_unit() {
        assert_eq!(split_mb(500), ("500".into(), 0));
        assert_eq!(split_mb(30 * 1024), ("30".into(), 1));
        assert_eq!(split_mb(1024 * 1024), ("1".into(), 2));
        assert_eq!(split_mb(1536), ("1536".into(), 0));
    }
}
