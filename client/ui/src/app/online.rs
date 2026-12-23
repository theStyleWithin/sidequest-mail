//! Online and offline mode: the switch in the top bar, the provider status chip, signing in to an
//! account, background sync, sending, and the check before going offline.
//!
//! Offline means no connection at all: nothing is opened, nothing is sent. Reading and writing
//! drafts still work on what is already on this computer. Online means every signed-in account
//! syncs in the background and drafts can be sent.
use super::*;
use crate::net;
use garden_core::accounts::{self, COMING_SOON, Credentials, Downloaded, ProviderKind};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// How often an online mailbox checks for new mail.
/// How often to check for mail when the server can't push it to us.
const POLL: Duration = Duration::from_secs(60);
/// A slow backstop while push (IDLE) is working, in case a notification is ever missed.
const SAFETY_POLL: Duration = Duration::from_secs(10 * 60);

pub(super) enum Event {
    Tested { seq: u64, result: Result<(), String> },
    Synced { account_id: i64, result: Result<net::SyncSummary, String> },
    Sent { account_id: i64, result: Result<(), String> },
    Ejected { result: Result<(PathBuf, garden_core::eject::Summary), String> },
    Imported { result: Result<garden_core::eject::Imported, String> },
    /// The server pushed a change in this account's inbox.
    Pushed { account_id: i64 },
    /// This account's server can't push; it is checked on a timer instead.
    NoPush { account_id: i64 },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Health {
    Syncing,
    Fine { at: i64 },
    Failed(String),
}

/// The "Add account" window.
#[derive(Default)]
pub(super) struct AddUi {
    pub kind: Option<ProviderKind>,
    pub address: String,
    pub username: String,
    pub secret: String,
    /// The exact values that last passed "Test connection".
    pub tested: Option<(ProviderKind, String, String, String)>,
    pub testing: bool,
    pub seq: u64,
    pub error: Option<String>,
    /// Signing in again to an account that is already here (for example after an import).
    pub existing: Option<i64>,
    pub import_path: String,
    pub import_pass: String,
    pub importing: bool,
}

impl AddUi {
    fn values(&self) -> Option<(ProviderKind, String, String, String)> {
        Some((self.kind?, self.address.trim().to_string(), self.username.trim().to_string(), self.secret.clone()))
    }
    fn passed(&self) -> bool {
        self.values().is_some() && self.tested == self.values()
    }
}

impl Drop for AddUi {
    fn drop(&mut self) {
        self.secret.zeroize();
        self.import_pass.zeroize();
    }
}

pub(super) struct Online {
    pub on: bool,
    /// Needed by workers to open their own connections. `None` for guests and demo data.
    pub key: Option<store::Key>,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    pub health: HashMap<i64, Health>,
    /// Accounts that have a saved sign-in.
    pub signed_in: HashSet<i64>,
    pub sending: bool,
    last_poll: Option<Instant>,
    pub(super) started: bool,
    /// A draft was saved or deleted here; the provider's Drafts folder needs to catch up.
    pub(super) drafts_changed: bool,
    /// Accounts with a push watcher running (stop flag for each).
    watchers: HashMap<i64, std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Accounts whose server can't push.
    no_push: HashSet<i64>,
    pub add: Option<AddUi>,
    /// Set when going offline would leave mail behind. Lists what is missing.
    pub confirm_offline: Option<Vec<String>>,
    pub remove_confirm: Option<i64>,
    pub eject: Option<super::eject_ui::EjectUi>,
    pub note: Option<String>,
}

impl Default for Online {
    fn default() -> Self {
        let (tx, rx) = channel();
        Online { on: false, key: None, tx, rx, health: HashMap::new(), signed_in: HashSet::new(), sending: false, last_poll: None, started: false, drafts_changed: false, watchers: HashMap::new(), no_push: HashSet::new(), add: None, confirm_offline: None, remove_confirm: None, eject: None, note: None }
    }
}

fn kind_color(tag: &str) -> Color32 {
    match tag {
        "Gmail" => Color32::from_rgb(234, 67, 53),
        "Proton" => Color32::from_rgb(125, 99, 255),
        _ => Color32::GRAY,
    }
}

/// A small pill naming where a message came from, right-aligned at `right_top`.
pub(super) fn badge(ui: &Ui, right_top: Pos2, tag: &str, p: &Palette, font: FontId) {
    if tag.is_empty() {
        return;
    }
    badge_colored(ui, right_top, tag, kind_color(tag), p, font);
}

/// Colour and short word for the scam check's verdict in a list row. Normal mail shows nothing.
pub(super) fn risk_tag(level: garden_core::trust::Level) -> Option<(&'static str, Color32)> {
    use garden_core::trust::Level;
    match level {
        Level::Normal => None,
        Level::Verified => Some(("Verified", Color32::from_rgb(70, 170, 100))),
        Level::Suspicious => Some(("Careful", Color32::from_rgb(220, 150, 40))),
        Level::Scam => Some(("Likely scam", Color32::from_rgb(215, 70, 70))),
    }
}

pub(super) fn badge_colored(ui: &Ui, right_top: Pos2, tag: &str, color: Color32, p: &Palette, font: FontId) {
    let fill = p.bg.lerp_to_gamma(color, 0.22);
    let g = ui.painter().layout_no_wrap(tag.to_string(), font, style::readable(color, fill, p.text));
    let size = vec2(g.size().x + 14.0, 18.0);
    let rect = Rect::from_min_size(Pos2::new(right_top.x - size.x, right_top.y), size);
    ui.painter().rect_filled(rect, 9.0, fill);
    ui.painter().galley(Pos2::new(rect.left() + 7.0, rect.center().y - g.size().y / 2.0), g, p.text);
}

pub(super) fn badge_width(ui: &Ui, tag: &str, font: FontId) -> f32 {
    if tag.is_empty() { 0.0 } else { ui.painter().layout_no_wrap(tag.to_string(), font, Color32::WHITE).size().x + 14.0 }
}

impl Online {
    pub(super) fn tx(&self) -> Sender<Event> {
        self.tx.clone()
    }
}

/// Open a message into its view: the text (ads taken out unless asked otherwise), what was removed,
/// and the scam check's findings.
pub(super) fn open_into(conn: &garden_core::rusqlite::Connection, m: &mut reader::MessageView, scrub: bool) {
    match reader::open_message(conn, m.id, scrub) {
        Ok(o) => {
            m.body = Some(o.body);
            m.removed = o.removed;
            m.risk = o.verdict.level;
            m.verdict = Some(o.verdict);
        }
        Err(_) => m.body = Some("(could not load this message)".into()),
    }
}

impl GardenApp {
    /// Can this session talk to providers at all? Not for guests or demo data.
    pub(super) fn can_connect(&self) -> bool {
        self.conn.is_some() && !self.guest && self.online.key.is_some() && self.db_path.is_some()
    }

    /// Re-read accounts and folders from the mailbox, keeping the selection where it was.
    pub(super) fn reload_accounts(&mut self) {
        let Some(conn) = &self.conn else { return };
        // Scam checks for mail that has none yet, a few hundred at a time; more follow on later reloads.
        if self.risk_waiting.is_none_or(|n| n > 0) {
            self.risk_waiting = garden_core::trust::backfill(conn, 300).ok();
        }
        let Ok(fresh) = reader::load_accounts(conn, now()) else { return };
        let keep = self.accounts.get(self.acct).map(|a| (a.id, a.folders.get(self.folder).map(|f| f.name.clone()), self.msg.and_then(|i| a.folders.get(self.folder).and_then(|f| f.messages.get(i)).map(|m| (m.id, m.draft)))));
        self.online.signed_in = conn
            .prepare("SELECT account_id FROM account_secrets")
            .and_then(|mut st| st.query_map([], |r| r.get::<_, i64>(0))?.collect::<Result<HashSet<_>, _>>())
            .unwrap_or_default();
        self.pending_db = reader::draft_count(conn).unwrap_or(0);
        self.accounts = fresh;
        // Accounts can disappear while a compose window is open; never leave it pointing past the end.
        match self.compose.as_mut() {
            Some(c) if !self.accounts.is_empty() => c.from = c.from.min(self.accounts.len() - 1),
            _ => self.compose = None,
        }
        if let Some((id, folder, msg)) = keep
            && let Some(ai) = self.accounts.iter().position(|a| a.id == id) {
                self.acct = ai;
                let fi = folder.and_then(|n| self.accounts[ai].folders.iter().position(|f| f.name == n));
                self.folder = fi.unwrap_or(0);
                self.msg = match (fi, msg) {
                    (Some(_), Some((mid, draft))) => self.accounts[ai].folders[self.folder].messages.iter().position(|m| m.id == mid && m.draft == draft),
                    _ => None,
                };
                // The reading pane needs a body; the list view does not carry one.
                if let (Some(i), Some(conn)) = (self.msg, &self.conn) {
                    let m = &mut self.accounts[ai].folders[self.folder].messages[i];
                    if m.body.is_none() && !m.draft {
                        open_into(conn, m, !self.prefs.keep_ads);
                    }
                }
                return;
            }
        self.acct = self.accounts.iter().position(|a| !a.folders.is_empty()).unwrap_or(0);
        self.folder = 0;
        self.msg = None;
    }

    // ---- the switch --------------------------------------------------------------------------

    pub(super) fn go_online(&mut self, ctx: &egui::Context) {
        if !self.can_connect() {
            return;
        }
        self.online.on = true;
        self.online.confirm_offline = None;
        self.prefs.online = true;
        self.save_prefs();
        self.sync_all(ctx);
    }

    /// Ask to go offline. If something is not downloaded yet, ask first.
    pub(super) fn request_offline(&mut self) {
        let mut missing = Vec::new();
        if let Some(conn) = &self.conn {
            for a in &self.accounts {
                if !self.online.signed_in.contains(&a.id) {
                    continue;
                }
                match accounts::downloaded(conn, a.id) {
                    Ok(Downloaded::Complete { .. }) => {}
                    Ok(Downloaded::Partial { remaining }) => missing.push(format!("{} ({}): {remaining} message{} not downloaded", a.label, kind_tag(a), if remaining == 1 { "" } else { "s" })),
                    _ => missing.push(format!("{} ({}): nothing is downloaded yet", a.label, kind_tag(a))),
                }
            }
        }
        if missing.is_empty() {
            self.go_offline();
        } else {
            self.online.confirm_offline = Some(missing);
        }
    }

    pub(super) fn go_offline(&mut self) {
        self.online.on = false;
        self.online.confirm_offline = None;
        self.online.health.clear();
        self.stop_watchers();
        self.prefs.online = false;
        self.save_prefs();
    }

    // ---- background work -----------------------------------------------------------------------

    pub(super) fn stop_watchers(&mut self) {
        for (_, stop) in self.online.watchers.drain() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Start a push watcher (IMAP IDLE) for every signed-in account that has none yet.
    fn start_watchers(&mut self, ctx: &egui::Context) {
        if cfg!(test) || !self.online.on {
            return;
        }
        let (Some(key), Some(db)) = (self.online.key.clone(), self.db_path.clone()) else { return };
        // An account that was removed or lost its sign-in no longer needs a watcher.
        let gone: Vec<i64> = self.online.watchers.keys().copied().filter(|id| !self.online.signed_in.contains(id)).collect();
        for id in gone {
            if let Some(stop) = self.online.watchers.remove(&id) {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let ids: Vec<i64> = self.online.signed_in.iter().copied().filter(|id| !self.online.watchers.contains_key(id) && !self.online.no_push.contains(id)).collect();
        for id in ids {
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            self.online.watchers.insert(id, stop.clone());
            let (tx, ctx, key, db) = (self.online.tx.clone(), ctx.clone(), key.clone(), db.clone());
            std::thread::spawn(move || {
                let Some(creds) = store::open_with(&db, &key).ok().and_then(|c| accounts::credentials_for(&c, id).ok().flatten()) else { return };
                net::watch(&creds, &stop, |w| {
                    let _ = tx.send(match w {
                        net::Watch::Changed => Event::Pushed { account_id: id },
                        net::Watch::Unsupported => Event::NoPush { account_id: id },
                    });
                    ctx.request_repaint();
                });
            });
        }
    }

    pub(super) fn sync_all(&mut self, ctx: &egui::Context) {
        let ids: Vec<i64> = self.accounts.iter().map(|a| a.id).filter(|id| self.online.signed_in.contains(id)).collect();
        for id in ids {
            self.sync_account(ctx, id);
        }
        self.online.last_poll = Some(Instant::now());
    }

    pub(super) fn sync_account(&mut self, ctx: &egui::Context, account_id: i64) {
        if !self.online.on || !self.can_connect() || matches!(self.online.health.get(&account_id), Some(Health::Syncing)) {
            return;
        }
        let (Some(key), Some(db)) = (self.online.key.clone(), self.db_path.clone()) else { return };
        self.online.health.insert(account_id, Health::Syncing);
        // Tests exercise the screens, never the network.
        if cfg!(test) {
            return;
        }
        let (tx, ctx, cap, keep) = (self.online.tx.clone(), ctx.clone(), self.prefs.storage_cap_mb, self.prefs.keep_free_mb);
        std::thread::spawn(move || {
            let result = net::sync(&db, &key, account_id, cap, keep, now());
            let _ = tx.send(Event::Synced { account_id, result });
            ctx.request_repaint();
        });
    }

    /// Send what is in the compose window. Validates first, keeps a draft so nothing is lost, then
    /// sends from a worker.
    pub(super) fn send_compose(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.compose else { return };
        if !self.online.on || !self.can_connect() {
            self.compose_error = Some("Switch to Online to send. Until then this is saved as a draft.".into());
            return;
        }
        let account = &self.accounts[c.from];
        if !self.online.signed_in.contains(&account.id) {
            self.compose_error = Some("This account has no saved sign-in, so it can't send. Add it again from Settings.".into());
            return;
        }
        let draft = Draft { from: &account.address, to: &c.to, subject: &c.subject, body: &c.body, date_ts: now() };
        let raw = match compose::build(&draft) {
            Ok(r) => r,
            Err(e) => {
                self.compose_error = Some(e.to_string());
                return;
            }
        };
        let (account_id, to) = (account.id, c.to.clone());
        let draft_id = match self.save_compose_draft() {
            Ok(id) => id,
            Err(e) => {
                self.compose_error = Some(e);
                return;
            }
        };
        let (Some(key), Some(db)) = (self.online.key.clone(), self.db_path.clone()) else { return };
        self.compose_error = None;
        self.online.sending = true;
        let (tx, ctx) = (self.online.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = net::send(&db, &key, account_id, draft_id, &to, &raw);
            let _ = tx.send(Event::Sent { account_id, result });
            ctx.request_repaint();
        });
    }

    /// Save the compose window as a draft (new, or an update of the one it was opened from).
    pub(super) fn save_compose_draft(&mut self) -> Result<Option<i64>, String> {
        let (Some(conn), Some(c)) = (&self.conn, &self.compose) else { return Ok(None) };
        let account_id = self.accounts[c.from].id;
        let id = accounts::save_draft(conn, c.draft_id, account_id, &c.to, &c.subject, &c.body, now()).map_err(|e| format!("could not save the draft: {e}"))?;
        if let Some(c) = self.compose.as_mut() {
            c.draft_id = Some(id);
        }
        self.online.drafts_changed = true;
        self.reload_accounts();
        Ok(Some(id))
    }

    pub(super) fn delete_compose_draft(&mut self) {
        if let (Some(conn), Some(id)) = (&self.conn, self.compose.as_ref().and_then(|c| c.draft_id)) {
            let _ = accounts::delete_draft(conn, id);
        }
        self.reload_accounts();
    }

    /// Closing the compose window keeps whatever was written as a draft.
    pub(super) fn close_compose_keeping_draft(&mut self) {
        let empty = self.compose.as_ref().is_none_or(|c| c.to.trim().is_empty() && c.subject.trim().is_empty() && c.body.trim().is_empty());
        if empty {
            self.delete_compose_draft();
        } else {
            let _ = self.save_compose_draft();
        }
        self.compose = None;
        self.compose_error = None;
    }

    /// Handle finished background work, start the first sync, and poll for new mail.
    pub(super) fn poll_online(&mut self, ctx: &egui::Context) {
        if !self.online.started {
            self.online.started = true;
            if self.prefs.online && self.can_connect() {
                self.online.on = true;
                self.sync_all(ctx);
            }
        }
        let mut changed = false;
        while let Ok(ev) = self.online.rx.try_recv() {
            match ev {
                Event::Pushed { account_id } => self.sync_account(ctx, account_id),
                Event::NoPush { account_id } => {
                    self.online.no_push.insert(account_id);
                    self.online.watchers.remove(&account_id);
                }
                Event::Synced { account_id, result } => {
                    changed = true;
                    self.risk_waiting = None; // new mail may have arrived: check it
                    
                    match result {
                        Ok(s) => {
                            self.online.health.insert(account_id, Health::Fine { at: now() });
                            if s.blocked.is_some() {
                                self.online.note = s.blocked.clone();
                            } else if s.draft_error.is_some() {
                                self.online.note = s.draft_error.clone();
                            }
                        }
                        Err(e) => {
                            self.online.health.insert(account_id, Health::Failed(e));
                        }
                    }
                }
                Event::Sent { account_id, result } => {
                    self.online.sending = false;
                    match result {
                        Ok(()) => {
                            self.compose = None;
                            self.compose_error = None;
                            self.online.note = Some("Sent. The copy in your Sent folder arrives with the next sync.".into());
                            changed = true;
                            // Pull the provider's Sent copy right away.
                            self.online.health.remove(&account_id);
                            self.sync_account(ctx, account_id);
                        }
                        Err(e) => {
                            // The draft is still saved; the window stays open so nothing is lost.
                            self.compose_error = Some(e);
                            changed = true;
                        }
                    }
                }
                Event::Ejected { result } => {
                    if let Some(e) = self.online.eject.as_mut() {
                        e.busy = false;
                        match result {
                            Ok(saved) => e.saved = Some(saved),
                            Err(err) => e.error = Some(err),
                        }
                    }
                }
                Event::Imported { result } => {
                    self.risk_waiting = None;
                    let mut sign_in: Option<i64> = None;
                    if let Some(add) = self.online.add.as_mut() {
                        add.importing = false;
                        match result {
                            Ok(i) => {
                                self.online.note = Some(format!("Imported {}: {} messages and {} drafts. Sign in again to go online.", i.address, i.messages, i.drafts));
                                sign_in = Some(i.account_id);
                            }
                            Err(e) => add.error = Some(e),
                        }
                    }
                    if let Some(id) = sign_in {
                        self.online.add = None;
                        changed = true;
                        self.reload_accounts();
                        self.open_sign_in(id);
                    }
                }
                Event::Tested { seq, result } => {
                    if let Some(add) = self.online.add.as_mut().filter(|a| a.seq == seq) {
                        add.testing = false;
                        match result {
                            Ok(()) => {
                                add.tested = add.values();
                                add.error = None;
                            }
                            Err(e) => {
                                add.tested = None;
                                add.error = Some(e);
                            }
                        }
                    }
                }
            }
        }
        if changed {
            self.reload_accounts();
        }
        if self.online.on {
            self.start_watchers(ctx);
            if self.online.drafts_changed && !self.online.health.values().any(|h| *h == Health::Syncing) {
                self.online.drafts_changed = false;
                self.sync_all(ctx);
            }
            // With push working for every account, a slow check is only a safety net.
            let all_push = !self.online.signed_in.is_empty() && self.online.signed_in.iter().all(|id| self.online.watchers.contains_key(id) && !self.online.no_push.contains(id));
            let every = if all_push { SAFETY_POLL } else { POLL };
            let busy = self.online.health.values().any(|h| *h == Health::Syncing);
            if !busy && self.online.last_poll.is_none_or(|t| t.elapsed() >= every) {
                self.sync_all(ctx);
            }
            ctx.request_repaint_after(Duration::from_secs(5));
        }
    }

    // ---- top bar: the switch and the provider chip ---------------------------------------------

    /// Draws, right to left: the segmented Offline | Online switch, then the status chip for the
    /// account being managed. The chip only appears for accounts that have a sign-in.
    pub(super) fn mode_controls(&mut self, ui: &mut Ui, ctx: &egui::Context, p: &Palette, f: &dyn Fn(f32) -> FontId) {
        let enabled = self.can_connect();
        let (rect, _) = ui.allocate_exact_size(vec2(152.0, 32.0), Sense::hover());
        ui.painter().rect_filled(rect, 8.0, p.surface.lerp_to_gamma(p.text, 0.06));
        ui.painter().rect_stroke(rect, 8.0, egui::Stroke::new(1.0_f32, p.line));
        let halves = [Rect::from_min_size(rect.min, vec2(76.0, 32.0)), Rect::from_min_size(Pos2::new(rect.min.x + 76.0, rect.min.y), vec2(76.0, 32.0))];
        let mut want: Option<bool> = None;
        for (i, half) in halves.iter().enumerate() {
            let online_half = i == 1;
            let selected = self.online.on == online_half;
            let resp = ui.interact(*half, ui.id().with(("mode", i)), if enabled { Sense::click() } else { Sense::hover() });
            let fill = if selected { if online_half { p.accent } else { p.selected } } else if resp.hovered() && enabled { p.hover } else { Color32::TRANSPARENT };
            ui.painter().rect_filled(half.shrink(3.0), 6.0, fill);
            let on_fill = if selected { fill } else { p.surface };
            let base = if selected && online_half { style::readable(Color32::WHITE, on_fill, Color32::BLACK) } else { p.text };
            let color = if enabled { base } else { p.weak };
            ui.painter().text(half.center(), Align2::CENTER_CENTER, if online_half { "Online" } else { "Offline" }, f(13.0), color);
            let resp = if enabled {
                resp
            } else {
                resp.on_hover_text(if self.guest { "A guest session keeps nothing, so it can't sign in to an account." } else { "Demo data. Open a real mailbox to go online." })
            };
            if resp.clicked() && enabled && !selected {
                want = Some(online_half);
            }
        }
        match want {
            Some(true) => self.go_online(ctx),
            Some(false) => self.request_offline(),
            None => {}
        }

        ui.add_space(8.0);
        let Some(a) = self.accounts.get(self.acct) else { return };
        let width = ui.available_width() - 8.0;
        if width < 90.0 {
            return;
        }
        let signed_in = self.online.signed_in.contains(&a.id);
        let (dot, state) = if !signed_in {
            (p.weak, "no sign-in saved".to_string())
        } else if !self.online.on {
            (p.weak, "offline".to_string())
        } else {
            match self.online.health.get(&a.id) {
                Some(Health::Fine { .. }) => (Color32::from_rgb(64, 190, 110), "connected".to_string()),
                Some(Health::Failed(_)) => (Color32::from_rgb(230, 80, 80), "can't connect".to_string()),
                _ => (Color32::from_rgb(230, 170, 50), "connecting".to_string()),
            }
        };
        let tag = kind_tag(a);
        let full = if tag.is_empty() { format!("{} · {state}", a.address) } else { format!("{tag} · {} · {state}", a.address) };
        let short = if tag.is_empty() { state.clone() } else { format!("{tag} · {state}") };
        let text = if ui.painter().layout_no_wrap(full.clone(), f(12.0), p.text).size().x + 36.0 <= width { full } else { short };
        let g = ui.painter().layout_no_wrap(text.clone(), f(12.0), p.text);
        let w = (g.size().x + 36.0).min(width);
        let (chip, resp) = ui.allocate_exact_size(vec2(w, 28.0), Sense::hover());
        ui.painter().rect_filled(chip, 14.0, p.surface.lerp_to_gamma(p.text, 0.06));
        ui.painter().circle_filled(Pos2::new(chip.left() + 14.0, chip.center().y), 4.0, dot);
        text_at(ui, Pos2::new(chip.left() + 26.0, chip.center().y - g.size().y / 2.0), &text, f(12.0), p.text, w - 34.0);
        let tip = match self.online.health.get(&a.id) {
            Some(Health::Failed(e)) if self.online.on => e.clone(),
            Some(Health::Fine { at }) if self.online.on => format!("Last checked {}", garden_core::dates::long(*at)),
            _ if !signed_in => "This account was added without a sign-in, so it only shows mail already on this computer.".into(),
            _ if self.online.on => "Connecting".into(),
            _ => "Offline: nothing is connected. You can read, and write drafts.".into(),
        };
        resp.on_hover_text(tip);
    }

    // ---- going offline with mail missing -------------------------------------------------------

    pub(super) fn offline_confirm_window(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(missing) = self.online.confirm_offline.clone() else { return };
        let (mut stay, mut anyway, mut cancel) = (false, false, false);
        egui::Window::new("Not everything is downloaded").anchor(Align2::CENTER_CENTER, [0.0, 0.0]).collapsible(false).resizable(false).default_width(460.0).show(ctx, |ui| {
            ui.label("Offline mode shows only the mail that is already on this computer.");
            ui.add_space(8.0);
            for line in &missing {
                ui.label(egui::RichText::new(format!("•  {line}")).color(p.weak));
            }
            ui.add_space(8.0);
            ui.label(egui::RichText::new("You can still read and write drafts offline. Mail that is not downloaded just won't be there until you go online again.").size(12.0).color(p.weak));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("Sync first").clicked() {
                    stay = true;
                }
                if ui.button("Go offline anyway").clicked() {
                    anyway = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if stay {
            self.online.confirm_offline = None;
            self.sync_all(ctx);
        } else if anyway {
            self.go_offline();
        } else if cancel {
            self.online.confirm_offline = None;
        }
    }

    // ---- adding an account ---------------------------------------------------------------------

    pub(super) fn open_add_account(&mut self) {
        if self.can_connect() {
            self.settings_open = false;
            self.online.add = Some(AddUi::default());
        }
    }

    pub(super) fn add_account_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if self.online.add.is_none() {
            return;
        }
        let online = self.online.on;
        let (mut open, mut go_online, mut test, mut save) = (true, false, false, false);
        let mut add = self.online.add.take().unwrap();
        let existing = add.existing.is_some();
        let mut import = false;
        egui::Window::new(if existing { "Sign in again" } else { "Add an account" }).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).open(&mut open).collapsible(false).resizable(false).default_width(500.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().max_height((ctx.screen_rect().height() - 300.0).max(200.0)).show(ui, |ui| {
                if !online {
                    ui.label("Signing in needs a connection, and Offline mode keeps everything disconnected.");
                    ui.add_space(8.0);
                    if ui.button("Go online").clicked() {
                        go_online = true;
                    }
                    ui.add_space(8.0);
                }
                if !existing {
                ui.label(egui::RichText::new("Choose a provider").strong().color(p.text));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    for k in ProviderKind::ALL {
                        if ui.add_sized([112.0, 32.0], egui::Button::new(k.tag()).selected(add.kind == Some(k))).clicked() {
                            add.kind = Some(k);
                            add.tested = None;
                            add.error = None;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Coming soon").strong().color(p.text));
                ui.add_space(2.0);
                egui::Grid::new("coming-soon").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                    for (name, why) in COMING_SOON {
                        ui.add_enabled(false, egui::Button::new(*name).min_size(vec2(200.0, 24.0)));
                        ui.add(egui::Label::new(egui::RichText::new(*why).size(12.0).color(p.weak)).wrap());
                        ui.end_row();
                    }
                });
                } else {
                    ui.label(format!("{} was imported without its password. Enter it again to go online.", add.address));
                }
                let Some(kind) = add.kind else {
                    ui.add_space(12.0);
                    ui.separator();
                    import_section(ui, &mut add, p, &mut import);
                    return;
                };
                ui.add_space(12.0);
                for (i, step) in kind.help().iter().enumerate() {
                    ui.label(egui::RichText::new(format!("{}.  {step}", i + 1)).size(12.0).color(p.weak));
                }
                ui.add_space(12.0);
                egui::Grid::new("add-account").num_columns(2).spacing([PAD, 8.0]).show(ui, |ui| {
                    ui.label("Email address");
                    ui.add_enabled_ui(!existing, |ui| ui.add_sized([320.0, 32.0], egui::TextEdit::singleline(&mut add.address).vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0))));
                    ui.end_row();
                    if kind == ProviderKind::Proton {
                        ui.label("Bridge username");
                        ui.add_sized([320.0, 32.0], egui::TextEdit::singleline(&mut add.username).hint_text("Usually the same address").vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)));
                        ui.end_row();
                    }
                    ui.label(kind.secret_label());
                    ui.add_sized([320.0, 32.0], egui::TextEdit::singleline(&mut add.secret).id(egui::Id::new("add-secret")).password(true).vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)));
                    ui.end_row();
                });
            });
            if let Some(kind) = add.kind {
                let _ = kind;
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(online && !add.testing && !add.secret.is_empty(), egui::Button::new(if add.testing { "Testing…" } else { "Test connection" })).clicked() {
                        test = true;
                    }
                    if ui.add_enabled(online && add.passed(), egui::Button::new(if existing { "Save sign-in" } else { "Add account" })).on_disabled_hover_text("Test the connection first").clicked() {
                        save = true;
                    }
                    if add.passed() {
                        ui.colored_label(Color32::from_rgb(64, 190, 110), "Signed in OK");
                    }
                });
                if let Some(e) = &add.error {
                    ui.add_space(8.0);
                    ui.colored_label(style::readable(Color32::from_rgb(230, 80, 80), p.surface, p.text), e);
                }
                ui.add_space(8.0);
                let where_kept = if self.protection_is_passphrase() { "It is saved inside your encrypted mailbox, locked by your passphrase." } else { "It is saved inside your mailbox, which has no passphrase, so anyone who can read your files can read it. Add a passphrase in Settings to change that." };
                ui.label(egui::RichText::new(where_kept).size(12.0).color(p.weak));
            }
        });
        if go_online {
            self.go_online(ctx);
        }
        if test
            && let Some((kind, address, username, secret)) = add.values() {
                if !compose::valid_address(&address) {
                    add.error = Some("That does not look like an email address.".into());
                } else {
                    add.seq += 1;
                    add.testing = true;
                    add.error = None;
                    add.tested = None;
                    let creds = Credentials { account_id: 0, kind, username: if username.is_empty() { address.clone() } else { username }, address, secret: Zeroizing::new(secret), imap: kind.imap(), smtp: kind.smtp() };
                    let (tx, ctx, seq) = (self.online.tx.clone(), ctx.clone(), add.seq);
                    std::thread::spawn(move || {
                        let result = net::test_login(&creds);
                        let _ = tx.send(Event::Tested { seq, result });
                        ctx.request_repaint();
                    });
                }
            }
        let mut keep = open;
        if import {
            self.online.add = Some(add);
            self.start_import(ctx);
            return;
        }
        if save {
            if let (Some(conn), Some((kind, address, username, secret)), Some(id)) = (&self.conn, add.values(), add.existing) {
                match accounts::attach_sign_in(conn, id, &username, &secret) {
                    Ok(()) => {
                        self.reload_accounts();
                        self.online.note = Some(format!("Signed in to {address}. Downloading your mail…"));
                        let _ = kind;
                        self.sync_account(ctx, id);
                        keep = false;
                    }
                    Err(e) => add.error = Some(e.to_string()),
                }
            } else if let (Some(conn), Some((kind, address, username, secret))) = (&self.conn, add.values()) {
                match accounts::add_account(conn, kind, &address, &username, &secret) {
                    Ok(id) => {
                        self.reload_accounts();
                        if let Some(i) = self.accounts.iter().position(|a| a.id == id) {
                            self.acct = i;
                            self.folder = 0;
                            self.msg = None;
                        }
                        self.online.note = Some(format!("{} account added. Downloading your mail…", kind.tag()));
                        self.sync_account(ctx, id);
                        keep = false;
                    }
                    Err(e) => add.error = Some(e.to_string()),
                }
            }
        }
        if keep {
            self.online.add = Some(add);
        } else {
            // The typed password must not linger in the text box's undo history.
            egui::text_edit::TextEditState::default().store(ctx, egui::Id::new("add-secret"));
        }
    }

    fn protection_is_passphrase(&self) -> bool {
        self.db_path.as_deref().and_then(store::protection_of) == Some(Protection::Passphrase)
    }

    /// Settings > Accounts.
    pub(super) fn accounts_section(&mut self, ui: &mut Ui, ctx_for_sync: &egui::Context, p: &Palette) {
        ui.label(egui::RichText::new("Accounts").strong().color(p.text));
        ui.add_space(4.0);
        let mut add = false;
        let mut remove: Option<i64> = None;
        let mut confirm: Option<Option<i64>> = None;
        if self.accounts.is_empty() {
            ui.label(egui::RichText::new("No accounts yet.").size(12.0).color(p.weak));
        }
        let can_hide = self.accounts.len() >= 2;
        let mut hide: Option<i64> = None;
        let mut eject: Option<i64> = None;
        let mut sign_in: Option<i64> = None;
        egui::Grid::new("account-rows").num_columns(4).spacing([8.0, 8.0]).show(ui, |ui| {
            for a in &self.accounts {
                let real = self.conn.is_some() && !self.guest;
                ui.label(format!("{}  {}", kind_tag(a), a.address).trim().to_string());
                if real && self.online.remove_confirm == Some(a.id) {
                    ui.label("");
                    ui.label("");
                    ui.horizontal(|ui| {
                        if ui.button("Delete it and its mail from this computer").clicked() {
                            remove = Some(a.id);
                        }
                        if ui.button("Keep").clicked() {
                            confirm = Some(None);
                        }
                    });
                } else if real {
                    if can_hide {
                        if ui.button("Hide").on_hover_text("Leave it out of the list. Nothing is deleted.").clicked() {
                            hide = Some(a.id);
                        }
                    } else {
                        ui.label("");
                    }
                    if ui.button("Eject…").on_hover_text("Save it to a file, then take it off this computer").clicked() {
                        eject = Some(a.id);
                    }
                    ui.horizontal(|ui| {
                        if !self.online.signed_in.contains(&a.id) && ProviderKind::from_code(&a.kind).is_some() && ui.button("Sign in again").clicked() {
                            sign_in = Some(a.id);
                        }
                        if ui.button("Remove").clicked() {
                            confirm = Some(Some(a.id));
                        }
                    });
                }
                ui.end_row();
            }
        });
        ui.add_space(4.0);
        let can = self.can_connect();
        if ui.add_enabled(can, egui::Button::new("Add an account…")).on_disabled_hover_text("Open a real mailbox first. A guest session keeps nothing.").clicked() {
            add = true;
        }
        ui.label(egui::RichText::new("Removing an account only deletes the copy on this computer. Your mail stays with your provider.").size(12.0).color(p.weak));
        if let Some(c) = confirm {
            self.online.remove_confirm = c;
        }
        if let Some(id) = eject {
            self.open_eject(id);
        }
        if let Some(id) = sign_in {
            self.open_sign_in(id);
        }
        if let (Some(id), Some(conn)) = (hide, &self.conn)
            && accounts::set_hidden(conn, id, true).is_ok() {
                self.online.health.remove(&id);
                self.reload_accounts();
            }
        if let (Some(id), Some(conn)) = (remove, &self.conn) {
            let _ = accounts::remove_account(conn, id);
            self.online.remove_confirm = None;
            self.online.health.remove(&id);
            self.reload_accounts();
        }
        if add {
            self.open_add_account();
        }
        ui.add_space(PAD);
        self.hidden_section(ui, ctx_for_sync, p);
    }

    /// Settings > Hidden accounts.
    fn hidden_section(&mut self, ui: &mut Ui, ctx: &egui::Context, p: &Palette) {
        let Some(conn) = &self.conn else { return };
        let hidden = accounts::hidden_accounts(conn).unwrap_or_default();
        if hidden.is_empty() {
            return;
        }
        ui.label(egui::RichText::new("Hidden accounts").strong().color(p.text));
        ui.add_space(4.0);
        let mut show: Option<i64> = None;
        for (id, address, tag) in &hidden {
            ui.horizontal(|ui| {
                ui.label(format!("{tag}  {address}").trim().to_string());
                if ui.button("Unhide").clicked() {
                    show = Some(*id);
                }
            });
        }
        ui.label(egui::RichText::new("Hidden accounts are out of the list, search and compose, and they don't sync. If every account is hidden they are all shown, so you can't lock yourself out.").size(12.0).color(p.weak));
        ui.add_space(PAD);
        if let Some(id) = show
            && accounts::set_hidden(self.conn.as_ref().unwrap(), id, false).is_ok() {
                self.reload_accounts();
                self.sync_account(ctx, id);
            }
    }
}

/// "Gmail", "Proton", or empty for a mailbox that was mirrored some other way.
pub(super) fn kind_tag(a: &AccountView) -> String {
    ProviderKind::from_code(&a.kind).map(|k| k.tag().to_string()).unwrap_or_default()
}

/// "Import an ejected account": works offline, it only reads a file.
fn import_section(ui: &mut Ui, add: &mut AddUi, p: &Palette, import: &mut bool) {
    ui.label(egui::RichText::new("Have an account file from Eject?").strong().color(p.text));
    ui.add_space(4.0);
    egui::Grid::new("import-account").num_columns(2).spacing([PAD, 8.0]).show(ui, |ui| {
        ui.label("File");
        ui.add_sized([320.0, 32.0], egui::TextEdit::singleline(&mut add.import_path).hint_text("/path/to/name.sidequest-account").vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)));
        ui.end_row();
        ui.label("Passphrase");
        ui.add_sized([320.0, 32.0], egui::TextEdit::singleline(&mut add.import_pass).password(true).hint_text("Only if you set one").vertical_align(Align::Center).margin(Margin::symmetric(12.0, 0.0)));
        ui.end_row();
    });
    ui.add_space(4.0);
    if ui.add_enabled(!add.importing, egui::Button::new(if add.importing { "Importing…" } else { "Import" })).clicked() {
        *import = true;
    }
    ui.label(egui::RichText::new("Your mail and drafts come back as they were. You sign in again, because the file never holds your password.").size(12.0).color(p.weak));
}
