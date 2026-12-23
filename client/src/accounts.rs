//! Accounts: which providers Sidequest Mail can sign in to, where their servers are, and where
//! the sign-in details live (inside the encrypted mailbox, so they travel with a portable drive).
use rusqlite::{Connection, OptionalExtension, Result, params};
use std::fmt;
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sec {
    /// TLS from the first byte.
    Tls,
    /// Plain connection upgraded with STARTTLS.
    StartTls,
}

impl Sec {
    fn code(self) -> &'static str {
        match self {
            Sec::Tls => "tls",
            Sec::StartTls => "starttls",
        }
    }
    fn from_code(s: &str) -> Sec {
        if s == "starttls" { Sec::StartTls } else { Sec::Tls }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub security: Sec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Gmail,
    Proton,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 2] = [ProviderKind::Gmail, ProviderKind::Proton];

    pub fn code(self) -> &'static str {
        match self {
            ProviderKind::Gmail => "gmail",
            ProviderKind::Proton => "proton",
        }
    }

    pub fn from_code(s: &str) -> Option<ProviderKind> {
        Self::ALL.into_iter().find(|k| k.code() == s)
    }

    /// Short name for tags and badges.
    pub fn tag(self) -> &'static str {
        match self {
            ProviderKind::Gmail => "Gmail",
            ProviderKind::Proton => "Proton",
        }
    }

    /// Shown in the reading pane: who delivers this mail.
    pub fn delivered_by(self) -> &'static str {
        match self {
            ProviderKind::Gmail => "Gmail (Google)",
            ProviderKind::Proton => "Proton Mail, through Proton Mail Bridge on this computer",
        }
    }

    pub fn imap(self) -> Endpoint {
        match self {
            ProviderKind::Gmail => Endpoint { host: "imap.gmail.com".into(), port: 993, security: Sec::Tls },
            ProviderKind::Proton => Endpoint { host: "127.0.0.1".into(), port: 1143, security: Sec::StartTls },
        }
    }

    pub fn smtp(self) -> Endpoint {
        match self {
            ProviderKind::Gmail => Endpoint { host: "smtp.gmail.com".into(), port: 465, security: Sec::Tls },
            ProviderKind::Proton => Endpoint { host: "127.0.0.1".into(), port: 1025, security: Sec::StartTls },
        }
    }

    /// What the secret field is called for this provider.
    pub fn secret_label(self) -> &'static str {
        match self {
            ProviderKind::Gmail => "App password",
            ProviderKind::Proton => "Bridge password",
        }
    }

    /// Honest, short steps for getting the secret.
    pub fn help(self) -> &'static [&'static str] {
        match self {
            ProviderKind::Gmail => &[
                "Turn on 2-Step Verification for your Google account.",
                "Google Account > Security > 2-Step Verification > App passwords.",
                "Create one named Sidequest Mail and paste the 16 letters here.",
                "Your normal Google password is never needed or stored.",
            ],
            ProviderKind::Proton => &[
                "Proton has no public connection for other apps, so this goes through Proton Mail Bridge.",
                "Install Proton Mail Bridge from proton.me, open it and sign in there.",
                "Bridge shows a username and a Bridge password for your account.",
                "Paste that Bridge password here, not your Proton password. It never leaves this computer.",
            ],
        }
    }
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.tag())
    }
}

/// Providers on the road map: (name, why it is not here yet). Shown greyed out in the picker; none
/// of them can be added yet.
pub const COMING_SOON: &[(&str, &str)] = &[
    ("Outlook / Microsoft 365", "needs Microsoft browser sign-in (OAuth); passwords no longer work for IMAP"),
    ("Yahoo Mail", "still around; works with an app password, support is next in line"),
    ("Tuta Mail", "still around, but it has no IMAP/SMTP: it needs its own connector, so it comes later"),
    ("iCloud Mail", "works with an app-specific password"),
    ("Fastmail", "works with an app password"),
    ("Gmail with browser sign-in (OAuth)", "an alternative to app passwords"),
    ("Any other IMAP / SMTP provider", "enter your own server settings"),
];

/// What a worker needs to talk to one account.
pub struct Credentials {
    pub account_id: i64,
    pub kind: ProviderKind,
    pub address: String,
    pub username: String,
    pub secret: Zeroizing<String>,
    pub imap: Endpoint,
    pub smtp: Endpoint,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials").field("address", &self.address).field("kind", &self.kind).field("secret", &"<hidden>").finish()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum AccountError {
    BadAddress,
    EmptySecret,
    Duplicate,
    Db(String),
}

impl fmt::Display for AccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AccountError::BadAddress => f.write_str("that does not look like an email address"),
            AccountError::EmptySecret => f.write_str("the password is empty"),
            AccountError::Duplicate => f.write_str("that account is already added"),
            AccountError::Db(e) => write!(f, "could not save: {e}"),
        }
    }
}

impl From<rusqlite::Error> for AccountError {
    fn from(e: rusqlite::Error) -> Self {
        AccountError::Db(e.to_string())
    }
}

/// Save an account and its sign-in details. `username` is what the server expects as the login
/// (Gmail: the address; Proton Bridge: the address Bridge shows).
pub fn add_account(conn: &Connection, kind: ProviderKind, address: &str, username: &str, secret: &str) -> Result<i64, AccountError> {
    let address = address.trim();
    if !crate::compose::valid_address(address) {
        return Err(AccountError::BadAddress);
    }
    // Google shows app passwords in groups with spaces; the server wants them without.
    let secret: String = if kind == ProviderKind::Gmail { secret.chars().filter(|c| !c.is_whitespace()).collect() } else { secret.trim().to_string() };
    if secret.is_empty() {
        return Err(AccountError::EmptySecret);
    }
    let username = if username.trim().is_empty() { address } else { username.trim() };
    let exists: Option<i64> = conn.query_row("SELECT id FROM accounts WHERE address = ?1", [address], |r| r.get(0)).optional()?;
    if exists.is_some() {
        return Err(AccountError::Duplicate);
    }
    let (imap, smtp) = (kind.imap(), kind.smtp());
    // A short name for the sidebar: the part before the @. The provider tag sits beside it.
    let label = address.split('@').next().unwrap_or(address);
    conn.execute(
        "INSERT INTO accounts(label, address, provider, imap_host, smtp_host, kind, imap_port, imap_security, smtp_port, smtp_security)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![label, address, kind.delivered_by(), imap.host, smtp.host, kind.code(), imap.port, imap.security.code(), smtp.port, smtp.security.code()],
    )?;
    let id = conn.last_insert_rowid();
    conn.execute("INSERT INTO account_secrets(account_id, username, secret) VALUES (?1, ?2, ?3)", params![id, username, secret])?;
    Ok(id)
}

// ---- Hiding -------------------------------------------------------------------------------

fn hidden_key(account_id: i64) -> String {
    format!("hidden:{account_id}")
}

/// Hide an account from the sidebar, search and compose. Nothing is deleted; it keeps its mail and
/// its place, and it does not sync while hidden. The flag lives inside the encrypted mailbox.
pub fn set_hidden(conn: &Connection, account_id: i64, hidden: bool) -> Result<()> {
    if hidden {
        crate::reader::set_setting(conn, &hidden_key(account_id), "1")
    } else {
        conn.execute("DELETE FROM settings WHERE key = ?1", [hidden_key(account_id)])?;
        Ok(())
    }
}

/// Ids of hidden accounts that still exist.
pub fn hidden_ids(conn: &Connection) -> Result<Vec<i64>> {
    let mut st = conn.prepare("SELECT a.id FROM accounts a JOIN settings s ON s.key = 'hidden:' || a.id ORDER BY a.id")?;
    st.query_map([], |r| r.get(0))?.collect()
}

/// (id, address, provider tag) of each hidden account, for the "Hidden accounts" list.
pub fn hidden_accounts(conn: &Connection) -> Result<Vec<(i64, String, String)>> {
    let mut out = Vec::new();
    for id in hidden_ids(conn)? {
        let (address, kind): (String, String) = conn.query_row("SELECT address, kind FROM accounts WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        out.push((id, address, ProviderKind::from_code(&kind).map(|k| k.tag().to_string()).unwrap_or_default()));
    }
    Ok(out)
}

/// Save (or replace) the sign-in of an account that already exists, for example one that was just
/// imported from an eject file, which never carries its password.
pub fn attach_sign_in(conn: &Connection, account_id: i64, username: &str, secret: &str) -> Result<(), AccountError> {
    let (address, kind): (String, String) = conn.query_row("SELECT address, kind FROM accounts WHERE id = ?1", [account_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let secret: String = if kind == "gmail" { secret.chars().filter(|c| !c.is_whitespace()).collect() } else { secret.trim().to_string() };
    if secret.is_empty() {
        return Err(AccountError::EmptySecret);
    }
    let username = if username.trim().is_empty() { address.as_str() } else { username.trim() };
    conn.execute("INSERT OR REPLACE INTO account_secrets(account_id, username, secret) VALUES (?1, ?2, ?3)", params![account_id, username, secret])?;
    Ok(())
}

pub fn remove_account(conn: &Connection, account_id: i64) -> Result<()> {
    // Folders, messages, drafts and the secret go with it (ON DELETE CASCADE).
    conn.execute("DELETE FROM accounts WHERE id = ?1", [account_id])?;
    conn.execute("DELETE FROM settings WHERE key IN (?1, ?2, ?3)", params![format!("full_sync:{account_id}"), format!("deferred:{account_id}"), hidden_key(account_id)])?;
    Ok(())
}

/// Accounts that have sign-in details (the only ones that can go online).
pub fn load_credentials(conn: &Connection) -> Result<Vec<Credentials>> {
    let mut st = conn.prepare(
        "SELECT a.id, a.kind, a.address, s.username, s.secret, a.imap_host, a.imap_port, a.imap_security, a.smtp_host, a.smtp_port, a.smtp_security
         FROM accounts a JOIN account_secrets s ON s.account_id = a.id ORDER BY a.id",
    )?;
    let rows = st.query_map([], |r| {
        let kind: String = r.get(1)?;
        Ok((r.get::<_, i64>(0)?, kind, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?, r.get::<_, u16>(6)?, r.get::<_, String>(7)?, r.get::<_, String>(8)?, r.get::<_, u16>(9)?, r.get::<_, String>(10)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (account_id, kind, address, username, secret, ih, ip, is, sh, sp, ss) = row?;
        let Some(kind) = ProviderKind::from_code(&kind) else { continue };
        out.push(Credentials {
            account_id,
            kind,
            address,
            username,
            secret: Zeroizing::new(secret),
            // Known providers always use their own built-in servers. Hosts stored in the file are
            // ignored, so a tampered or copied mailbox can't redirect a password to another server.
            imap: kind.imap(),
            smtp: kind.smtp(),
        });
        let _ = (ih, ip, is, sh, sp, ss);
    }
    Ok(out)
}

pub fn credentials_for(conn: &Connection, account_id: i64) -> Result<Option<Credentials>> {
    Ok(load_credentials(conn)?.into_iter().find(|c| c.account_id == account_id))
}

// ---- Offline readiness -------------------------------------------------------------------

/// Is the whole account downloaded? Offline mode only shows what is on this computer, so the
/// app asks before going offline with mail still missing.
#[derive(Debug, PartialEq, Eq)]
pub enum Downloaded {
    /// Never synced.
    Never,
    /// Everything on the server is here, as of this time (unix seconds).
    Complete { at: i64 },
    /// Some mail has not been downloaded yet (a storage limit, or an interrupted sync).
    Partial { remaining: usize },
}

/// Record the outcome of a sync so offline mode knows what is local.
pub fn record_sync(conn: &Connection, account_id: i64, report: &crate::mirror::Report, now: i64) -> Result<()> {
    let (full, deferred) = (format!("full_sync:{account_id}"), format!("deferred:{account_id}"));
    if report.blocked.is_none() && report.deferred == 0 {
        crate::reader::set_setting(conn, &full, &now.to_string())?;
        conn.execute("DELETE FROM settings WHERE key = ?1", [&deferred])?;
    } else {
        conn.execute("DELETE FROM settings WHERE key = ?1", [&full])?;
        crate::reader::set_setting(conn, &deferred, &report.deferred.to_string())?;
    }
    Ok(())
}

pub fn downloaded(conn: &Connection, account_id: i64) -> Result<Downloaded> {
    if let Some(t) = crate::reader::get_setting(conn, &format!("full_sync:{account_id}"))? {
        return Ok(Downloaded::Complete { at: t.parse().unwrap_or(0) });
    }
    Ok(match crate::reader::get_setting(conn, &format!("deferred:{account_id}"))? {
        Some(n) => Downloaded::Partial { remaining: n.parse().unwrap_or(0) },
        None => Downloaded::Never,
    })
}

// ---- Drafts ------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftRow {
    pub id: i64,
    pub account_id: i64,
    pub to: String,
    pub subject: String,
    pub body: String,
    pub updated_at: i64,
}

/// Save a draft (new when `id` is None). Drafts live in the encrypted mailbox on this computer and
/// are copied to the provider's Drafts folder at the next sync (see `draftsync`).
pub fn save_draft(conn: &Connection, id: Option<i64>, account_id: i64, to: &str, subject: &str, body: &str, now: i64) -> Result<i64> {
    if let Some(id) = id {
        // A different account means a different provider: forget the old provider's copy.
        let moved: Option<i64> = conn.query_row("SELECT account_id FROM drafts WHERE id = ?1", [id], |r| r.get(0)).optional()?.filter(|a| *a != account_id);
        if moved.is_some() {
            queue_remote_deletion(conn, id)?;
            conn.execute("UPDATE drafts SET remote_uid=NULL, remote_folder=NULL WHERE id=?1", [id])?;
        }
        let n = conn.execute("UPDATE drafts SET account_id=?2, to_addr=?3, subject=?4, body=?5, updated_at=?6, dirty=1 WHERE id=?1", params![id, account_id, to, subject, body, now])?;
        if n > 0 {
            return Ok(id);
        }
        // The draft vanished (for example it was deleted from another device): keep the text as a new one.
    }
    conn.execute("INSERT INTO drafts(account_id,to_addr,subject,body,updated_at,dirty) VALUES (?1,?2,?3,?4,?5,1)", params![account_id, to, subject, body, now])?;
    Ok(conn.last_insert_rowid())
}

pub fn load_draft(conn: &Connection, id: i64) -> Result<Option<DraftRow>> {
    conn.query_row("SELECT id, account_id, to_addr, subject, body, updated_at FROM drafts WHERE id = ?1", [id], |r| {
        Ok(DraftRow { id: r.get(0)?, account_id: r.get(1)?, to: r.get(2)?, subject: r.get(3)?, body: r.get(4)?, updated_at: r.get(5)? })
    })
    .optional()
}

/// Remember that this draft's copy at the provider must be removed at the next sync.
fn queue_remote_deletion(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO draft_deletions(account_id, folder, uid)
         SELECT account_id, remote_folder, remote_uid FROM drafts WHERE id = ?1 AND remote_uid IS NOT NULL AND remote_folder IS NOT NULL",
        [id],
    )?;
    Ok(())
}

pub fn delete_draft(conn: &Connection, id: i64) -> Result<()> {
    queue_remote_deletion(conn, id)?;
    conn.execute("DELETE FROM drafts WHERE id = ?1", [id])?;
    Ok(())
}

/// Is this draft's current text also saved at the provider?
pub fn draft_is_synced(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.query_row("SELECT remote_uid IS NOT NULL AND dirty = 0 FROM drafts WHERE id = ?1", [id], |r| r.get(0)).optional()?.unwrap_or(false))
}

/// A sent message is kept locally until the provider's own Sent copy arrives in the next sync.
pub fn record_sent(conn: &Connection, account_id: i64, raw: &[u8]) -> Result<()> {
    conn.execute("INSERT INTO outbox(account_id, raw_mime, sent_at) VALUES (?1, ?2, CURRENT_TIMESTAMP)", params![account_id, raw])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::Blocked;
    use crate::mirror::Report;
    use crate::store;

    fn db() -> Connection {
        store::open_in_memory().unwrap()
    }

    #[test]
    fn gmail_account_gets_server_defaults_and_a_clean_app_password() {
        let c = db();
        let id = add_account(&c, ProviderKind::Gmail, "ada@example.org", "", "abcd efgh ijkl mnop").unwrap();
        let cr = credentials_for(&c, id).unwrap().unwrap();
        assert_eq!(cr.kind, ProviderKind::Gmail);
        assert_eq!(cr.username, "ada@example.org");
        assert_eq!(&*cr.secret, "abcdefghijklmnop");
        assert_eq!(cr.imap, Endpoint { host: "imap.gmail.com".into(), port: 993, security: Sec::Tls });
        assert_eq!(cr.smtp, Endpoint { host: "smtp.gmail.com".into(), port: 465, security: Sec::Tls });
    }

    #[test]
    fn proton_account_points_at_bridge_on_this_computer() {
        let c = db();
        let id = add_account(&c, ProviderKind::Proton, "ada@proton.example", "ada@proton.example", "bridge-pass").unwrap();
        let cr = credentials_for(&c, id).unwrap().unwrap();
        assert_eq!((cr.imap.host.as_str(), cr.imap.port, cr.imap.security), ("127.0.0.1", 1143, Sec::StartTls));
        assert_eq!((cr.smtp.host.as_str(), cr.smtp.port, cr.smtp.security), ("127.0.0.1", 1025, Sec::StartTls));
        assert!(!format!("{cr:?}").contains("bridge-pass"));
    }

    #[test]
    fn bad_input_is_refused() {
        let c = db();
        assert_eq!(add_account(&c, ProviderKind::Gmail, "not-an-address", "", "x").unwrap_err(), AccountError::BadAddress);
        assert_eq!(add_account(&c, ProviderKind::Gmail, "a@example.org", "", "   ").unwrap_err(), AccountError::EmptySecret);
        add_account(&c, ProviderKind::Gmail, "a@example.org", "", "x").unwrap();
        assert_eq!(add_account(&c, ProviderKind::Gmail, "a@example.org", "", "y").unwrap_err(), AccountError::Duplicate);
    }

    #[test]
    fn removing_an_account_removes_secret_drafts_and_sync_marks() {
        let c = db();
        let id = add_account(&c, ProviderKind::Gmail, "a@example.org", "", "x").unwrap();
        save_draft(&c, None, id, "b@example.org", "s", "b", 1).unwrap();
        record_sync(&c, id, &Report::default(), 5).unwrap();
        remove_account(&c, id).unwrap();
        for t in ["accounts", "account_secrets", "drafts"] {
            let n: i64 = c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)).unwrap();
            assert_eq!(n, 0, "{t}");
        }
        assert_eq!(downloaded(&c, id).unwrap(), Downloaded::Never);
    }

    #[test]
    fn offline_readiness_tracks_complete_and_partial_syncs() {
        let c = db();
        let id = add_account(&c, ProviderKind::Gmail, "a@example.org", "", "x").unwrap();
        assert_eq!(downloaded(&c, id).unwrap(), Downloaded::Never);
        record_sync(&c, id, &Report::default(), 100).unwrap();
        assert_eq!(downloaded(&c, id).unwrap(), Downloaded::Complete { at: 100 });
        let partial = Report { deferred: 7, ..Report::default() };
        record_sync(&c, id, &partial, 200).unwrap();
        assert_eq!(downloaded(&c, id).unwrap(), Downloaded::Partial { remaining: 7 });
        let blocked = Report { blocked: Some(Blocked::LimitReached { cap: 100, used: 100 }), deferred: 0, ..Report::default() };
        record_sync(&c, id, &blocked, 300).unwrap();
        assert!(matches!(downloaded(&c, id).unwrap(), Downloaded::Partial { .. }));
        record_sync(&c, id, &Report::default(), 400).unwrap();
        assert_eq!(downloaded(&c, id).unwrap(), Downloaded::Complete { at: 400 });
    }

    #[test]
    fn hidden_accounts_leave_the_views_but_keep_everything_and_can_come_back() {
        let c = db();
        let a = add_account(&c, ProviderKind::Gmail, "a@example.org", "", "x").unwrap();
        let b = add_account(&c, ProviderKind::Proton, "b@example.org", "", "y").unwrap();
        set_hidden(&c, a, true).unwrap();
        assert_eq!(hidden_ids(&c).unwrap(), vec![a]);
        let shown: Vec<i64> = crate::reader::load_accounts(&c, 0).unwrap().iter().map(|x| x.id).collect();
        assert_eq!(shown, vec![b]);
        assert!(credentials_for(&c, a).unwrap().is_some(), "its sign-in is kept");
        // Never locked out: if everything is hidden, everything is shown.
        set_hidden(&c, b, true).unwrap();
        assert_eq!(crate::reader::load_accounts(&c, 0).unwrap().len(), 2);
        set_hidden(&c, a, false).unwrap();
        set_hidden(&c, b, false).unwrap();
        assert!(hidden_ids(&c).unwrap().is_empty());
        // Removing a hidden account leaves no flag behind.
        set_hidden(&c, a, true).unwrap();
        remove_account(&c, a).unwrap();
        assert!(hidden_ids(&c).unwrap().is_empty());
        let left: i64 = c.query_row("SELECT COUNT(*) FROM settings WHERE key LIKE 'hidden:%'", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn an_imported_account_can_be_signed_in_again() {
        let c = db();
        c.execute("INSERT INTO accounts(label,address,provider,imap_host,smtp_host,kind) VALUES('a','a@example.org','p','h','h','gmail')", []).unwrap();
        assert!(credentials_for(&c, 1).unwrap().is_none());
        attach_sign_in(&c, 1, "", "abcd efgh").unwrap();
        assert_eq!(&*credentials_for(&c, 1).unwrap().unwrap().secret, "abcdefgh");
        assert_eq!(attach_sign_in(&c, 1, "", " ").unwrap_err(), AccountError::EmptySecret);
    }

    #[test]
    fn drafts_save_update_load_delete() {
        let c = db();
        let id = add_account(&c, ProviderKind::Gmail, "a@example.org", "", "x").unwrap();
        let d = save_draft(&c, None, id, "", "half a thought", "", 1).unwrap();
        save_draft(&c, Some(d), id, "b@example.org", "now finished", "hello", 2).unwrap();
        let row = load_draft(&c, d).unwrap().unwrap();
        assert_eq!((row.to.as_str(), row.subject.as_str(), row.body.as_str(), row.updated_at), ("b@example.org", "now finished", "hello", 2));
        delete_draft(&c, d).unwrap();
        assert!(load_draft(&c, d).unwrap().is_none());
    }

    #[test]
    fn old_mailboxes_gain_the_new_columns() {
        // A database made before provider kinds existed.
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE accounts (id INTEGER PRIMARY KEY, label TEXT NOT NULL, address TEXT NOT NULL UNIQUE, provider TEXT NOT NULL, imap_host TEXT NOT NULL, smtp_host TEXT NOT NULL);
                         INSERT INTO accounts(label,address,provider,imap_host,smtp_host) VALUES('x','x@example.org','p','h','h');").unwrap();
        super::super::store::migrate_for_tests(&c).unwrap();
        let kind: String = c.query_row("SELECT kind FROM accounts", [], |r| r.get(0)).unwrap();
        assert_eq!(kind, "other");
    }
}
