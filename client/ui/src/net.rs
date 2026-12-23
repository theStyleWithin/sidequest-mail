//! Everything that talks to a mail server. The window never does this itself: it starts these on
//! worker threads and listens for the result, so a slow or dead connection can never freeze it.
use garden_core::accounts::{Credentials, ProviderKind, Sec};
use garden_core::limits::Limits;
use garden_core::mirror::{self, MailSource};
use garden_core::{accounts, store};
use garden_imap as imap;
use garden_smtp as smtp;
use std::path::Path;

/// What a finished sync changed, in words the window can show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncSummary {
    pub added: usize,
    pub removed: usize,
    /// Mail left on the server because of the person's own storage limit.
    pub deferred: usize,
    pub blocked: Option<String>,
    /// Set when mail synced fine but the drafts could not be kept in step with the provider.
    pub draft_error: Option<String>,
}

pub fn imap_config(c: &Credentials) -> imap::Config {
    imap::Config {
        host: c.imap.host.clone(),
        port: c.imap.port,
        username: c.username.clone(),
        password: c.secret.to_string(),
        security: if c.imap.security == Sec::Tls { imap::Security::ImplicitTls } else { imap::Security::StartTls },
        // Only Proton Mail Bridge has a self-signed certificate, and only on this computer.
        trust: if c.kind == ProviderKind::Proton { imap::Trust::LoopbackSelfSigned } else { imap::Trust::System },
    }
}

pub fn smtp_config(c: &Credentials) -> smtp::Config {
    smtp::Config {
        host: c.smtp.host.clone(),
        port: c.smtp.port,
        username: c.username.clone(),
        password: c.secret.to_string(),
        security: if c.smtp.security == Sec::Tls { smtp::Security::ImplicitTls } else { smtp::Security::StartTls },
        trust: if c.kind == ProviderKind::Proton { smtp::Trust::LoopbackSelfSigned } else { smtp::Trust::System },
    }
}

/// Words for the most common failures, so "Test connection" says something a person can act on.
fn explain(kind: ProviderKind, what: &str, raw: &str) -> String {
    let lower = raw.to_lowercase();
    let hint = match kind {
        ProviderKind::Proton if lower.contains("refused") || lower.contains("connect") => " Is Proton Mail Bridge running and signed in on this computer?",
        ProviderKind::Proton if lower.contains("login") || lower.contains("auth") || lower.contains("credential") => " Use the Bridge password shown in Bridge, not your Proton password.",
        ProviderKind::Gmail if lower.contains("login") || lower.contains("auth") || lower.contains("credential") || lower.contains("password") => " Use an app password (Google Account > Security > App passwords), not your Google password.",
        _ => "",
    };
    // The text comes from a server we don't control: keep it to one short, plain line.
    let raw = garden_core::text::display_line(raw, 300);
    format!("{what}: {}.{hint}", raw.trim_end_matches('.'))
}

/// Check the sign-in details for both reading (IMAP) and sending (SMTP). Reads and sends nothing.
pub fn test_login(c: &Credentials) -> Result<(), String> {
    imap::check_login(&imap_config(c)).map_err(|e| explain(c.kind, "Could not sign in to read mail", &e.to_string()))?;
    smtp::check_login(&smtp_config(c)).map_err(|e| explain(c.kind, "Could not sign in to send mail", &e.to_string()))?;
    Ok(())
}

/// Gmail shows its labels as folders, and two of them only repeat mail that is already in
/// "All Mail". Skipping those keeps a copy from being stored twice.
pub fn skip_folder(kind: ProviderKind, name: &str) -> bool {
    kind == ProviderKind::Gmail && matches!(name, "[Gmail]/Important" | "[Gmail]/Starred")
}

struct Filtered<'a, S: MailSource> {
    inner: &'a mut S,
    kind: ProviderKind,
}

impl<S: MailSource> MailSource for Filtered<'_, S> {
    type Error = S::Error;
    fn folders(&mut self) -> Result<Vec<String>, S::Error> {
        let kind = self.kind;
        Ok(self.inner.folders()?.into_iter().filter(|n| !skip_folder(kind, n)).collect())
    }
    fn state(&mut self, folder: &str) -> Result<mirror::FolderState, S::Error> {
        self.inner.state(folder)
    }
    fn fetch(&mut self, folder: &str, uids: &[u32]) -> Result<Vec<mirror::Fetched>, S::Error> {
        self.inner.fetch(folder, uids)
    }
}

/// One-way mirror of one account into the mailbox, using the person's storage limits (if any).
/// Opens its own connection to the (already unlocked) mailbox.
pub fn sync_with<S: MailSource>(db: &Path, key: &store::Key, account_id: i64, src: &mut S, cap_mb: Option<u64>, keep_free_mb: Option<u64>, now: i64) -> Result<SyncSummary, String> {
    let mut conn = store::open_with(db, key).map_err(|e| e.to_string())?;
    let kind = accounts::credentials_for(&conn, account_id).map_err(|e| e.to_string())?.map(|c| c.kind).ok_or("this account has no saved sign-in")?;
    let limits = Limits::new(db.parent().unwrap_or(Path::new(".")), cap_mb, keep_free_mb);
    let mut filtered = Filtered { inner: src, kind };
    let report = mirror::sync_account_limited(&mut conn, account_id, &mut filtered, limits.as_ref()).map_err(|e| e.to_string())?;
    accounts::record_sync(&conn, account_id, &report, now).map_err(|e| e.to_string())?;
    Ok(SyncSummary { added: report.added, removed: report.removed, deferred: report.deferred, blocked: report.blocked.map(|b| b.to_string()), draft_error: None })
}

/// Connect to the provider and sync one account.
pub fn sync(db: &Path, key: &store::Key, account_id: i64, cap_mb: Option<u64>, keep_free_mb: Option<u64>, now: i64) -> Result<SyncSummary, String> {
    let creds = {
        let conn = store::open_with(db, key).map_err(|e| e.to_string())?;
        accounts::credentials_for(&conn, account_id).map_err(|e| e.to_string())?.ok_or("this account has no saved sign-in")?
    };
    let mut src = imap::connect(&imap_config(&creds)).map_err(|e| explain(creds.kind, "Could not connect", &e.to_string()))?;
    let mut summary = sync_with(db, key, account_id, &mut src, cap_mb, keep_free_mb, now)?;
    // Drafts are kept in step afterwards. A problem here never makes the mail sync look failed.
    summary.draft_error = sync_drafts_with(db, key, account_id, &mut src, now).err().map(|e| explain(creds.kind, "Could not sync drafts", &e));
    Ok(summary)
}

/// Keep this account's drafts and the provider's Drafts folder in step (see `garden_core::draftsync`).
pub fn sync_drafts_with<R: garden_core::draftsync::DraftRemote>(db: &Path, key: &store::Key, account_id: i64, remote: &mut R, now: i64) -> Result<garden_core::draftsync::DraftReport, String> {
    let mut conn = store::open_with(db, key).map_err(|e| e.to_string())?;
    let address = accounts::credentials_for(&conn, account_id).map_err(|e| e.to_string())?.map(|c| c.address).ok_or("this account has no saved sign-in")?;
    garden_core::draftsync::sync_drafts(&mut conn, account_id, &address, remote, now).map_err(|e| e.to_string())
}

/// What the push watcher found.
#[derive(Debug, PartialEq, Eq)]
pub enum Watch {
    /// The server says something changed in the inbox.
    Changed,
    /// The server can't push (no IDLE); the caller falls back to checking on a timer.
    Unsupported,
}

/// How long one IDLE wait lasts before it looks at the stop flag. Servers allow up to 29 minutes;
/// a short wait means going offline or switching account takes effect within about a minute.
const IDLE_SLICE: std::time::Duration = std::time::Duration::from_secs(55);

/// Keep a connection open and call `notify(Watch)` whenever the inbox changes, until `stop` is set.
/// Reconnects after trouble, waiting longer each time (up to five minutes). Reads nothing itself:
/// a change just tells the app to run its normal sync.
pub fn watch(creds: &Credentials, stop: &std::sync::atomic::AtomicBool, mut notify: impl FnMut(Watch)) {
    use std::sync::atomic::Ordering::Relaxed;
    let cfg = imap_config(creds);
    let mut wait = 5u64;
    let sleep = |secs: u64, stop: &std::sync::atomic::AtomicBool| {
        for _ in 0..secs {
            if stop.load(Relaxed) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    };
    while !stop.load(Relaxed) {
        let mut src = match imap::connect(&cfg) {
            Ok(s) => s,
            Err(_) => {
                sleep(wait, stop);
                wait = (wait * 2).min(300);
                continue;
            }
        };
        match src.supports_idle() {
            Ok(true) => {}
            Ok(false) => return notify(Watch::Unsupported),
            Err(_) => {
                sleep(wait, stop);
                wait = (wait * 2).min(300);
                continue;
            }
        }
        wait = 5;
        while !stop.load(Relaxed) {
            match src.wait_for_change("INBOX", IDLE_SLICE) {
                Ok(true) => notify(Watch::Changed),
                Ok(false) => {}
                Err(_) => break, // reconnect
            }
        }
    }
}

/// Send one built message, then keep a local record and remove the draft it came from.
pub fn send(db: &Path, key: &store::Key, account_id: i64, draft_id: Option<i64>, to: &str, raw: &[u8]) -> Result<(), String> {
    let (creds, from) = {
        let conn = store::open_with(db, key).map_err(|e| e.to_string())?;
        let c = accounts::credentials_for(&conn, account_id).map_err(|e| e.to_string())?.ok_or("this account has no saved sign-in")?;
        let from = c.address.clone();
        (c, from)
    };
    smtp::send_raw(&smtp_config(&creds), &from, &smtp::recipients(to), raw).map_err(|e| explain(creds.kind, "Could not send", &e.to_string()))?;
    // The message is out. Failing to tidy up locally must not look like a failed send.
    if let Ok(conn) = store::open_with(db, key) {
        let _ = accounts::record_sent(&conn, account_id, raw);
        if let Some(id) = draft_id {
            let _ = accounts::delete_draft(&conn, id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use garden_core::mirror::{Fetched, FolderState};
    use std::convert::Infallible;

    struct Fake;
    impl MailSource for Fake {
        type Error = Infallible;
        fn folders(&mut self) -> Result<Vec<String>, Infallible> {
            Ok(vec!["INBOX".into(), "[Gmail]/All Mail".into(), "[Gmail]/Important".into(), "[Gmail]/Starred".into()])
        }
        fn state(&mut self, _: &str) -> Result<FolderState, Infallible> {
            Ok(FolderState { uidvalidity: 1, uids: vec![(1, false)] })
        }
        fn fetch(&mut self, _: &str, uids: &[u32]) -> Result<Vec<Fetched>, Infallible> {
            Ok(uids.iter().map(|u| Fetched { uid: *u, raw: b"Subject: hi\r\nFrom: a@example.org\r\n\r\nbody".to_vec(), seen: false }).collect())
        }
    }

    fn mailbox(name: &str, kind: ProviderKind) -> (std::path::PathBuf, store::Key, i64) {
        let dir = std::env::temp_dir().join(format!("garden-net-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mail.db");
        let (conn, key) = store::open_keyfile_keyed(&path).unwrap();
        let id = accounts::add_account(&conn, kind, "ada@example.org", "", "app-pass").unwrap();
        (path, key, id)
    }

    #[test]
    fn a_worker_syncs_through_its_own_connection_and_marks_the_account_fully_downloaded() {
        let (path, key, id) = mailbox("sync", ProviderKind::Gmail);
        let s = sync_with(&path, &key, id, &mut Fake, None, None, 1000).unwrap();
        assert_eq!(s, SyncSummary { added: 2, removed: 0, deferred: 0, blocked: None, draft_error: None });
        // The window's own connection sees what the worker wrote.
        let conn = store::open_with(&path, &key).unwrap();
        assert_eq!(accounts::downloaded(&conn, id).unwrap(), accounts::Downloaded::Complete { at: 1000 });
        let views = garden_core::reader::load_accounts(&conn, 2000).unwrap();
        assert!(views[0].folders.iter().all(|f| f.messages.iter().all(|m| m.source == "Gmail")));
        let names: Vec<_> = views[0].folders.iter().map(|f| f.name.as_str()).collect();
        assert!(names.contains(&"INBOX") && names.contains(&"[Gmail]/All Mail"), "{names:?}");
        assert!(!names.iter().any(|n| n.contains("Important") || n.contains("Starred")), "duplicates of All Mail are skipped: {names:?}");
    }

    #[test]
    fn proton_mail_keeps_every_folder_and_is_tagged_proton() {
        let (path, key, id) = mailbox("proton", ProviderKind::Proton);
        sync_with(&path, &key, id, &mut Fake, None, None, 1).unwrap();
        let conn = store::open_with(&path, &key).unwrap();
        let views = garden_core::reader::load_accounts(&conn, 2).unwrap();
        assert_eq!(views[0].folders.len(), 4);
        assert!(views[0].folders[0].messages.iter().all(|m| m.source == "Proton"));
    }

    #[test]
    fn a_storage_limit_leaves_the_account_marked_partial_so_offline_mode_can_warn() {
        let (path, key, id) = mailbox("limit", ProviderKind::Gmail);
        // A 50 MB minimum cap is far above this tiny mailbox, so use keep-free larger than any disk.
        let s = sync_with(&path, &key, id, &mut Fake, None, Some(u64::MAX / (1 << 21)), 1).unwrap();
        assert!(s.blocked.is_some() && s.deferred > 0, "{s:?}");
        let conn = store::open_with(&path, &key).unwrap();
        assert!(matches!(accounts::downloaded(&conn, id).unwrap(), accounts::Downloaded::Partial { .. }));
    }

    #[test]
    fn configs_trust_self_signed_certificates_only_for_proton_bridge() {
        for (kind, self_signed) in [(ProviderKind::Gmail, false), (ProviderKind::Proton, true)] {
            let dir = std::env::temp_dir().join(format!("garden-net-cfg-{}-{}", std::process::id(), kind.code()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let (conn, _) = store::open_keyfile_keyed(dir.join("m.db")).unwrap();
            let id = accounts::add_account(&conn, kind, "ada@example.org", "", "p").unwrap();
            let c = accounts::credentials_for(&conn, id).unwrap().unwrap();
            assert_eq!(imap_config(&c).trust == imap::Trust::LoopbackSelfSigned, self_signed);
            assert_eq!(smtp_config(&c).trust == smtp::Trust::LoopbackSelfSigned, self_signed);
        }
    }

    #[test]
    fn failures_come_with_the_next_step() {
        assert!(explain(ProviderKind::Proton, "x", "Connection refused").contains("Bridge running"));
        assert!(explain(ProviderKind::Gmail, "x", "login failed").contains("app password"));
    }
}
