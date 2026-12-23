//! Eject and import an account.
//!
//! Eject saves one account (its folders, every message byte-for-byte, and its drafts) to a single
//! file, checks that the file reads back, and only then can the account be removed from this
//! computer. It is not a delete: import brings it back, here or on another computer.
//!
//! The file never contains the sign-in (app password / Bridge password): that stays behind on
//! purpose, so a copied file can't send mail as you. After an import you sign in again. The file is
//! a plain database unless you give it a passphrase, in which case it is encrypted.
use crate::accounts::{self, ProviderKind};
use crate::{compose, store, text};
use rusqlite::{Connection, OptionalExtension, params};
use std::fmt;
use std::fs;
use std::path::Path;

pub const FORMAT: i64 = 1;
/// Largest file import will open: a guard against a hostile or runaway file.
pub const MAX_IMPORT_BYTES: u64 = 256 * 1024 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum EjectError {
    Db(String),
    /// Wrong passphrase, or not one of our files.
    WrongKeyOrNotOurs,
    TooBig,
    BadFile(&'static str),
    /// An account with this address is already here. Import never overwrites.
    AlreadyHere(String),
    /// The file was written but did not read back the same, so nothing should be removed.
    DidNotVerify(String),
    Io(String),
}

impl fmt::Display for EjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EjectError::Db(e) => write!(f, "storage error: {e}"),
            EjectError::WrongKeyOrNotOurs => f.write_str("wrong passphrase, or this is not a Sidequest Mail account file"),
            EjectError::TooBig => f.write_str("that file is too big"),
            EjectError::BadFile(why) => write!(f, "this account file can't be used: {why}"),
            EjectError::AlreadyHere(a) => write!(f, "{a} is already on this computer. To restore from this file, eject or remove that account first"),
            EjectError::DidNotVerify(why) => write!(f, "the saved file did not check out ({why}), so nothing was changed"),
            EjectError::Io(e) => write!(f, "could not write the file: {e}"),
        }
    }
}

impl From<rusqlite::Error> for EjectError {
    fn from(e: rusqlite::Error) -> Self {
        EjectError::Db(e.to_string())
    }
}

impl From<store::StoreError> for EjectError {
    fn from(e: store::StoreError) -> Self {
        match e {
            store::StoreError::WrongKeyOrCorrupt => EjectError::WrongKeyOrNotOurs,
            other => EjectError::Io(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub messages: usize,
    pub drafts: usize,
    /// Size of the saved file.
    pub bytes: u64,
    /// Sum of all message sizes, used to compare the file with the mailbox.
    pub mail_bytes: u64,
}

/// A file name for an export, safe on every filesystem (including FAT).
pub fn file_name(address: &str, date: &str) -> String {
    let safe: String = address.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@') { c } else { '_' }).collect();
    format!("{safe}-{date}.sidequest-account")
}

fn counts(conn: &Connection, account_id: i64) -> Result<Summary, rusqlite::Error> {
    let (messages, mail_bytes): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(length(m.raw_mime)), 0) FROM messages m JOIN folders f ON f.id = m.folder_id WHERE f.account_id = ?1",
        [account_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let drafts: i64 = conn.query_row("SELECT COUNT(*) FROM drafts WHERE account_id = ?1", [account_id], |r| r.get(0))?;
    Ok(Summary { messages: messages as usize, drafts: drafts as usize, bytes: 0, mail_bytes: mail_bytes as u64 })
}

/// Save one account to `dest` (which must not exist yet) and check it reads back the same.
/// On any failure the partial file is removed and the mailbox is untouched.
pub fn export_account(conn: &Connection, account_id: i64, dest: &Path, passphrase: Option<&str>, now: i64) -> Result<Summary, EjectError> {
    // Never touch a file that was already there: not to write it, and not to clean it up.
    if dest.exists() {
        return Err(EjectError::Io("a file with that name already exists".into()));
    }
    let result = write_export(conn, account_id, dest, passphrase, now);
    if result.is_err() && dest.exists() {
        let _ = fs::remove_file(dest);
    }
    result
}

fn write_export(conn: &Connection, account_id: i64, dest: &Path, passphrase: Option<&str>, now: i64) -> Result<Summary, EjectError> {
    let expect = counts(conn, account_id)?;
    {
        let mut out = store::create_export(dest, passphrase).map_err(|e| match e {
            store::StoreError::Io(io) => EjectError::Io(io.to_string()),
            other => other.into(),
        })?;
        let tx = out.transaction()?;
        tx.execute(
            "INSERT INTO accounts(id,label,address,provider,imap_host,smtp_host,kind,imap_port,imap_security,smtp_port,smtp_security)
             SELECT id,label,address,provider,imap_host,smtp_host,kind,imap_port,imap_security,smtp_port,smtp_security FROM accounts WHERE id = ?1 AND 0",
            [account_id],
        )?;
        let acct = conn.query_row(
            "SELECT id,label,address,provider,imap_host,smtp_host,kind,imap_port,imap_security,smtp_port,smtp_security FROM accounts WHERE id = ?1",
            [account_id],
            |r| (0..11).map(|i| r.get::<_, rusqlite::types::Value>(i)).collect::<Result<Vec<_>, _>>(),
        )?;
        tx.execute("INSERT INTO accounts(id,label,address,provider,imap_host,smtp_host,kind,imap_port,imap_security,smtp_port,smtp_security) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)", rusqlite::params_from_iter(acct))?;
        let mut folders = conn.prepare("SELECT id, name, uidvalidity FROM folders WHERE account_id = ?1 ORDER BY id")?;
        let rows = folders.query_map([account_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?)))?;
        for row in rows {
            let (id, name, uv) = row?;
            tx.execute("INSERT INTO folders(id,account_id,name,uidvalidity) VALUES (?1,?2,?3,?4)", params![id, account_id, name, uv])?;
        }
        // One message at a time, so a huge mailbox never has to fit in memory.
        let mut msgs = conn.prepare(
            "SELECT m.folder_id, m.uid, m.subject, m.from_addr, m.date_ts, m.seen, m.read_local, m.preview, m.raw_mime, m.via
             FROM messages m JOIN folders f ON f.id = m.folder_id WHERE f.account_id = ?1 ORDER BY m.id",
        )?;
        let mut rows = msgs.query([account_id])?;
        while let Some(r) = rows.next()? {
            tx.execute(
                "INSERT INTO messages(folder_id,uid,subject,from_addr,date_ts,seen,read_local,preview,raw_mime,via) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, Option<i64>>(4)?, r.get::<_, i64>(5)?, r.get::<_, i64>(6)?, r.get::<_, Option<String>>(7)?, r.get::<_, Vec<u8>>(8)?, r.get::<_, String>(9)?],
            )?;
        }
        let mut drafts = conn.prepare("SELECT to_addr, subject, body, updated_at FROM drafts WHERE account_id = ?1 ORDER BY id")?;
        let mut rows = drafts.query([account_id])?;
        while let Some(r) = rows.next()? {
            tx.execute("INSERT INTO drafts(account_id,to_addr,subject,body,updated_at) VALUES (?1,?2,?3,?4,?5)", params![account_id, r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?])?;
        }
        tx.execute("INSERT INTO settings(key,value) VALUES ('export_format', ?1), ('exported_at', ?2)", params![FORMAT.to_string(), now.to_string()])?;
        tx.commit()?;
        out.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").ok();
    }
    // Read it back from disk, as a stranger would, and compare with the mailbox.
    let back = store::open_export(dest, passphrase).map_err(|e| EjectError::DidNotVerify(e.to_string()))?;
    let integrity: String = back.query_row("PRAGMA integrity_check", [], |r| r.get(0)).map_err(|e| EjectError::DidNotVerify(e.to_string()))?;
    if integrity != "ok" {
        return Err(EjectError::DidNotVerify("integrity check failed".into()));
    }
    let got = counts(&back, account_id).map_err(|e| EjectError::DidNotVerify(e.to_string()))?;
    if got != expect {
        return Err(EjectError::DidNotVerify(format!("{} of {} messages read back", got.messages, expect.messages)));
    }
    Ok(Summary { bytes: fs::metadata(dest).map_err(|e| EjectError::Io(e.to_string()))?.len(), ..expect })
}

#[derive(Debug, PartialEq, Eq)]
pub struct Imported {
    pub account_id: i64,
    pub address: String,
    pub messages: usize,
    pub drafts: usize,
    /// True when the account needs its sign-in entered again (always, for now).
    pub needs_sign_in: bool,
}

/// What an export file holds, without importing it.
pub fn peek(src: &Path, passphrase: Option<&str>) -> Result<(String, Summary), EjectError> {
    let f = open_checked(src, passphrase)?;
    let (id, address): (i64, String) = f.query_row("SELECT id, address FROM accounts", [], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|_| EjectError::BadFile("no account inside"))?;
    let mut s = counts(&f, id)?;
    s.bytes = fs::metadata(src).map(|m| m.len()).unwrap_or(0);
    Ok((text::display_line(&address, 254), s))
}

fn open_checked(src: &Path, passphrase: Option<&str>) -> Result<Connection, EjectError> {
    let meta = fs::metadata(src).map_err(|e| EjectError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(EjectError::BadFile("not a file"));
    }
    if meta.len() > MAX_IMPORT_BYTES {
        return Err(EjectError::TooBig);
    }
    let f = store::open_export(src, passphrase)?;
    let version: Option<String> = f.query_row("SELECT value FROM settings WHERE key = 'export_format'", [], |r| r.get(0)).optional().map_err(|_| EjectError::WrongKeyOrNotOurs)?;
    match version.and_then(|v| v.parse::<i64>().ok()) {
        Some(FORMAT) => {}
        Some(_) => return Err(EjectError::BadFile("made by a newer version of Sidequest Mail")),
        None => return Err(EjectError::WrongKeyOrNotOurs),
    }
    let n: i64 = f.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))?;
    if n != 1 {
        return Err(EjectError::BadFile("it should hold exactly one account"));
    }
    Ok(f)
}

/// Bring an ejected account back. Never overwrites an existing account. The file is untrusted:
/// the address is checked, shown names are cleaned, servers are the provider's built-in ones, and
/// every message's list fields are re-derived from the message itself.
pub fn import_account(conn: &mut Connection, src: &Path, passphrase: Option<&str>) -> Result<Imported, EjectError> {
    let f = open_checked(src, passphrase)?;
    let (old_id, label, address, kind): (i64, String, String, String) = f.query_row("SELECT id, label, address, kind FROM accounts", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    let address = address.trim().to_string();
    if !compose::valid_address(&address) {
        return Err(EjectError::BadFile("its address is not valid"));
    }
    let exists: Option<i64> = conn.query_row("SELECT id FROM accounts WHERE address = ?1", [&address], |r| r.get(0)).optional()?;
    if exists.is_some() {
        return Err(EjectError::AlreadyHere(address));
    }
    let kind = ProviderKind::from_code(&kind);
    let label = match text::display_line(&label, 60) {
        l if l.is_empty() => address.split('@').next().unwrap_or("account").to_string(),
        l => l,
    };
    let tx = conn.transaction()?;
    let (provider, ih, ip, is, sh, sp, ss) = match kind {
        Some(k) => (k.delivered_by().to_string(), k.imap().host, k.imap().port, "x", k.smtp().host, k.smtp().port, "x"),
        None => (String::from("Imported account"), String::new(), 0, "x", String::new(), 0, "x"),
    };
    let _ = (is, ss);
    let sec = |e: Option<crate::accounts::Endpoint>| match e.map(|e| e.security) {
        Some(crate::accounts::Sec::StartTls) => "starttls",
        _ => "tls",
    };
    tx.execute(
        "INSERT INTO accounts(label,address,provider,imap_host,smtp_host,kind,imap_port,imap_security,smtp_port,smtp_security) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![label, address, provider, ih, sh, kind.map_or("other", |k| k.code()), ip, sec(kind.map(|k| k.imap())), sp, sec(kind.map(|k| k.smtp()))],
    )?;
    let new_id = tx.last_insert_rowid();

    let mut folder_map = std::collections::HashMap::new();
    let mut st = f.prepare("SELECT id, name, uidvalidity FROM folders WHERE account_id = ?1")?;
    for row in st.query_map([old_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?)))? {
        let (id, name, uv) = row?;
        let name = text::display_line(&name, 120);
        if name.is_empty() {
            continue;
        }
        tx.execute("INSERT OR IGNORE INTO folders(account_id,name,uidvalidity) VALUES (?1,?2,?3)", params![new_id, name, uv])?;
        let nid: i64 = tx.query_row("SELECT id FROM folders WHERE account_id = ?1 AND name = ?2", params![new_id, name], |r| r.get(0))?;
        folder_map.insert(id, nid);
    }
    let mut messages = 0;
    let mut st = f.prepare("SELECT folder_id, uid, seen, read_local, raw_mime, via FROM messages ORDER BY id")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let Some(&folder) = folder_map.get(&r.get::<_, i64>(0)?) else { continue };
        let raw: Vec<u8> = r.get(4)?;
        let via = if r.get::<_, String>(5)? == "peer" { "peer" } else { "provider" };
        let (subject, from, ts) = crate::mirror::headers(&raw);
        let preview = text::preview(&text::body_text(&raw));
        let n = tx.execute(
            "INSERT OR IGNORE INTO messages(folder_id,uid,subject,from_addr,date_ts,seen,read_local,preview,raw_mime,via) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![folder, r.get::<_, i64>(1)?, subject, from, ts, r.get::<_, i64>(2)? != 0, r.get::<_, i64>(3)? != 0, preview, raw, via],
        )?;
        messages += n;
    }
    let mut drafts = 0;
    let mut st = f.prepare("SELECT to_addr, subject, body, updated_at FROM drafts WHERE account_id = ?1")?;
    for row in st.query_map([old_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)))? {
        let (to, subject, body, ts) = row?;
        accounts::save_draft(&tx, None, new_id, &to, &subject, &body, ts)?;
        drafts += 1;
    }
    tx.commit()?;
    Ok(Imported { account_id: new_id, address, messages, drafts, needs_sign_in: true })
}

/// After an account is removed, give the disk space back if that can be done safely. Needs about
/// as much free space as the mailbox; otherwise it is skipped and the space is reused later.
pub fn reclaim_space(conn: &Connection, db: &Path) -> bool {
    let size = fs::metadata(db).map(|m| m.len()).unwrap_or(u64::MAX);
    let free = db.parent().and_then(crate::limits::free_space).unwrap_or(0);
    free > size.saturating_add(size / 4) && conn.execute_batch("VACUUM").is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{add_account, save_draft};

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("garden-eject-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A mailbox with one Gmail account: 2 folders, 3 messages, 1 draft, and a sign-in.
    fn seeded(c: &Connection) -> i64 {
        let id = add_account(c, ProviderKind::Gmail, "ada@example.org", "", "very-secret-app-pass").unwrap();
        c.execute("INSERT INTO folders(account_id,name,uidvalidity) VALUES (?1,'INBOX',7),(?1,'Sent',9)", [id]).unwrap();
        for (f, uid, subj) in [(1, 1, "One"), (1, 2, "Two"), (2, 1, "Three")] {
            let raw = format!("From: Bob <bob@example.org>\r\nSubject: {subj}\r\nDate: Wed, 18 Nov 2026 09:14:00 +0000\r\n\r\nbody {subj}\r\n");
            c.execute("INSERT INTO messages(folder_id,uid,subject,from_addr,date_ts,seen,read_local,preview,raw_mime) VALUES (?1,?2,?3,'Bob',1,1,1,'p',?4)", params![f, uid, subj, raw.as_bytes()]).unwrap();
        }
        save_draft(c, None, id, "x@example.org", "Draft", "half", 5).unwrap();
        id
    }

    #[test]
    fn eject_then_import_brings_everything_back_without_the_sign_in() {
        let dir = tmp("roundtrip");
        let mut a = store::open_in_memory().unwrap();
        let id = seeded(&a);
        let file = dir.join(file_name("ada@example.org", "2026-12-23"));
        let s = export_account(&a, id, &file, None, 100).unwrap();
        assert_eq!((s.messages, s.drafts), (3, 1));
        assert!(s.bytes > 0);
        let bytes = fs::read(&file).unwrap();
        assert!(!bytes.windows(20).any(|w| w == b"very-secret-app-pass"), "the sign-in is never in the file");
        // Remove it from this "computer", then import into a fresh one.
        accounts::remove_account(&a, id).unwrap();
        let mut b = store::open_in_memory().unwrap();
        let (addr, peeked) = peek(&file, None).unwrap();
        assert_eq!((addr.as_str(), peeked.messages), ("ada@example.org", 3));
        let imp = import_account(&mut b, &file, None).unwrap();
        assert_eq!((imp.messages, imp.drafts, imp.needs_sign_in), (3, 1, true));
        let views = crate::reader::load_accounts(&b, 200).unwrap();
        assert_eq!(views[0].kind, "gmail");
        let inbox = views[0].folders.iter().find(|f| f.name == "INBOX").unwrap();
        assert_eq!(inbox.messages.len(), 2);
        assert!(inbox.messages.iter().all(|m| !m.unread && m.source == "Gmail"), "read state travels");
        assert_eq!(views[0].folders.iter().find(|f| f.name == reader_drafts()).unwrap().messages.len(), 1);
        assert!(accounts::credentials_for(&b, imp.account_id).unwrap().is_none(), "needs signing in again");
        let uv: i64 = b.query_row("SELECT uidvalidity FROM folders WHERE name='INBOX'", [], |r| r.get(0)).unwrap();
        assert_eq!(uv, 7, "so the next sync only fetches what is new");
        a.execute_batch("SELECT 1").unwrap();
    }

    fn reader_drafts() -> &'static str {
        crate::reader::DRAFTS
    }

    #[test]
    fn a_passphrase_encrypts_the_file_and_the_wrong_one_is_refused() {
        let dir = tmp("pass");
        let a = store::open_in_memory().unwrap();
        let id = seeded(&a);
        let file = dir.join("x.sidequest-account");
        export_account(&a, id, &file, Some("correct horse battery"), 1).unwrap();
        let raw = fs::read(&file).unwrap();
        assert!(!raw.windows(7).any(|w| w == b"SQLite " ) && !raw.windows(8).any(|w| w == b"Subject:"), "nothing readable on disk");
        let mut b = store::open_in_memory().unwrap();
        assert_eq!(import_account(&mut b, &file, Some("wrong")).unwrap_err(), EjectError::WrongKeyOrNotOurs);
        assert_eq!(import_account(&mut b, &file, None).unwrap_err(), EjectError::WrongKeyOrNotOurs);
        assert!(import_account(&mut b, &file, Some("correct horse battery")).is_ok());
    }

    #[test]
    fn import_never_overwrites_and_never_replaces_an_existing_file() {
        let dir = tmp("nooverwrite");
        let mut a = store::open_in_memory().unwrap();
        let id = seeded(&a);
        let file = dir.join("x.sidequest-account");
        export_account(&a, id, &file, None, 1).unwrap();
        assert_eq!(import_account(&mut a, &file, None).unwrap_err(), EjectError::AlreadyHere("ada@example.org".into()));
        assert!(export_account(&a, id, &file, None, 1).is_err(), "an existing file is never overwritten");
        assert!(fs::metadata(&file).unwrap().len() > 0);
        let n: i64 = a.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 3);
    }

    #[test]
    fn a_failed_export_leaves_no_partial_file() {
        let dir = tmp("partial");
        let a = store::open_in_memory().unwrap();
        let file = dir.join("x.sidequest-account");
        assert!(export_account(&a, 999, &file, None, 1).is_err());
        assert!(!file.exists());
    }

    #[test]
    fn a_hostile_file_cannot_smuggle_in_a_server_a_fake_address_or_spoofed_text() {
        let dir = tmp("hostile");
        let a = store::open_in_memory().unwrap();
        let id = seeded(&a);
        let file = dir.join("x.sidequest-account");
        export_account(&a, id, &file, None, 1).unwrap();
        {
            let w = Connection::open(&file).unwrap();
            w.execute("UPDATE accounts SET imap_host='evil.example', smtp_host='evil.example', label='Bank\u{202E}fdp', provider='Totally your bank'", []).unwrap();
            w.execute("UPDATE folders SET name='Inbox\u{202E}x' WHERE name='INBOX'", []).unwrap();
            w.execute("UPDATE messages SET subject='FAKE SUBJECT', from_addr='ceo@bank.example', preview='FAKE PREVIEW'", []).unwrap();
        }
        let mut b = store::open_in_memory().unwrap();
        let imp = import_account(&mut b, &file, None).unwrap();
        let (ih, sh, label, provider): (String, String, String, String) = b.query_row("SELECT imap_host, smtp_host, label, provider FROM accounts", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!((ih.as_str(), sh.as_str()), ("imap.gmail.com", "smtp.gmail.com"));
        assert!(!label.contains('\u{202E}') && provider.contains("Gmail"));
        let (subj, from, prev): (String, String, String) = b.query_row("SELECT subject, from_addr, preview FROM messages WHERE uid=1 AND folder_id=1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!((subj.as_str(), from.as_str(), prev.as_str()), ("One", "Bob <bob@example.org>", "body One"), "list text is re-derived from the message");
        assert!(b.query_row("SELECT name FROM folders WHERE id=1", [], |r| r.get::<_, String>(0)).unwrap().find('\u{202E}').is_none());
        assert_eq!(imp.messages, 3);
    }

    #[test]
    fn wrong_kinds_of_files_are_refused() {
        let dir = tmp("badfiles");
        let mut b = store::open_in_memory().unwrap();
        let junk = dir.join("junk");
        fs::write(&junk, b"hello, I am not a database at all").unwrap();
        assert!(import_account(&mut b, &junk, None).is_err());
        assert!(import_account(&mut b, &dir.join("missing"), None).is_err());
        assert!(import_account(&mut b, &dir, None).is_err(), "a folder is not a file");
        // A real database that is not ours.
        let other = dir.join("other.db");
        Connection::open(&other).unwrap().execute_batch("CREATE TABLE t(x)").unwrap();
        assert_eq!(import_account(&mut b, &other, None).unwrap_err(), EjectError::WrongKeyOrNotOurs);
    }

    #[test]
    fn file_names_are_safe_everywhere() {
        assert_eq!(file_name("a b/c:d@example.org", "2026-12-23"), "a_b_c_d@example.org-2026-12-23.sidequest-account");
    }
}
