//! One-way IMAP mirror engine: makes the local store match a mail server, never writes to the server.
//!
//! The network is hidden behind [`MailSource`], so the sync logic is tested without a server and
//! any transport (IMAP, Proton Bridge, a test fake) can plug in.
use mailparse::MailHeaderMap;
use rusqlite::{Connection, params};
use std::collections::{HashMap, HashSet};
use std::fmt;

/// How many messages are fetched and committed at a time.
pub const BATCH: usize = 50;

pub struct FolderState {
    pub uidvalidity: u32,
    /// Every UID currently on the server, with its "seen" flag.
    pub uids: Vec<(u32, bool)>,
}

pub struct Fetched {
    pub uid: u32,
    pub raw: Vec<u8>,
    pub seen: bool,
}

pub trait MailSource {
    type Error: fmt::Display;
    fn folders(&mut self) -> Result<Vec<String>, Self::Error>;
    fn state(&mut self, folder: &str) -> Result<FolderState, Self::Error>;
    fn fetch(&mut self, folder: &str, uids: &[u32]) -> Result<Vec<Fetched>, Self::Error>;
}

#[derive(Debug)]
pub enum MirrorError<E> {
    Source(E),
    Db(rusqlite::Error),
}

impl<E: fmt::Display> fmt::Display for MirrorError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MirrorError::Source(e) => write!(f, "mail server: {e}"),
            MirrorError::Db(e) => write!(f, "local store: {e}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for MirrorError<E> {}

impl<E> From<rusqlite::Error> for MirrorError<E> {
    fn from(e: rusqlite::Error) -> Self {
        MirrorError::Db(e)
    }
}

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub struct Report {
    /// Set only when the person chose a storage limit and it stopped new mail.
    pub blocked: Option<crate::limits::Blocked>,
    /// Messages not downloaded because of that. They stay at the provider and come down later.
    pub deferred: usize,
    pub added: usize,
    pub removed: usize,
    pub flags_updated: usize,
    /// Folders whose UIDVALIDITY changed, so every local copy was discarded and re-fetched.
    pub folders_reset: usize,
}

impl Report {
    fn add(&mut self, o: Report) {
        self.added += o.added;
        self.removed += o.removed;
        self.flags_updated += o.flags_updated;
        self.folders_reset += o.folders_reset;
        self.deferred += o.deferred;
        self.blocked = self.blocked.or(o.blocked);
    }
}

pub fn sync_account<S: MailSource>(conn: &mut Connection, account_id: i64, src: &mut S) -> Result<Report, MirrorError<S::Error>> {
    sync_account_limited(conn, account_id, src, None)
}

/// Like `sync_account`, but stops downloading when the person's own storage limit is reached.
/// `None` means no limit, which is the default: nothing is measured or blocked.
pub fn sync_account_limited<S: MailSource>(conn: &mut Connection, account_id: i64, src: &mut S, limits: Option<&crate::limits::Limits>) -> Result<Report, MirrorError<S::Error>> {
    let names = src.folders().map_err(MirrorError::Source)?;
    let mut report = Report::default();
    for name in &names {
        report.add(sync_folder_limited(conn, account_id, name, src, limits)?);
    }
    // Folders deleted on the server disappear locally (their messages cascade).
    let keep: HashSet<&str> = names.iter().map(String::as_str).collect();
    let local: Vec<(i64, String)> = {
        let mut st = conn.prepare("SELECT id, name FROM folders WHERE account_id = ?1")?;
        st.query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (id, name) in local {
        if !keep.contains(name.as_str()) {
            conn.execute("DELETE FROM folders WHERE id = ?1", [id])?;
        }
    }
    Ok(report)
}

pub fn sync_folder<S: MailSource>(conn: &mut Connection, account_id: i64, name: &str, src: &mut S) -> Result<Report, MirrorError<S::Error>> {
    sync_folder_limited(conn, account_id, name, src, None)
}

pub fn sync_folder_limited<S: MailSource>(conn: &mut Connection, account_id: i64, name: &str, src: &mut S, limits: Option<&crate::limits::Limits>) -> Result<Report, MirrorError<S::Error>> {
    let state = src.state(name).map_err(MirrorError::Source)?;
    let mut report = Report::default();

    conn.execute("INSERT OR IGNORE INTO folders(account_id, name) VALUES (?1, ?2)", params![account_id, name])?;
    let (folder_id, old_validity): (i64, Option<u32>) = conn.query_row(
        "SELECT id, uidvalidity FROM folders WHERE account_id = ?1 AND name = ?2",
        params![account_id, name],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;

    // UIDs are only meaningful within one UIDVALIDITY; if it changed, nothing local can be trusted.
    if old_validity.is_some_and(|v| v != state.uidvalidity) {
        conn.execute("DELETE FROM messages WHERE folder_id = ?1", [folder_id])?;
        report.folders_reset = 1;
    }
    conn.execute("UPDATE folders SET uidvalidity = ?1 WHERE id = ?2", params![state.uidvalidity, folder_id])?;

    let local: HashMap<u32, bool> = {
        let mut st = conn.prepare("SELECT uid, seen FROM messages WHERE folder_id = ?1")?;
        st.query_map([folder_id], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, bool>(1)?)))?.collect::<Result<_, _>>()?
    };
    let server: HashMap<u32, bool> = state.uids.iter().copied().collect();

    let tx = conn.transaction()?;
    for uid in local.keys().filter(|u| !server.contains_key(u)) {
        tx.execute("DELETE FROM messages WHERE folder_id = ?1 AND uid = ?2", params![folder_id, uid])?;
        report.removed += 1;
    }
    for (uid, seen) in &server {
        if local.get(uid).is_some_and(|l| l != seen) {
            tx.execute("UPDATE messages SET seen = ?1 WHERE folder_id = ?2 AND uid = ?3", params![seen, folder_id, uid])?;
            report.flags_updated += 1;
        }
    }
    tx.commit()?;

    let mut missing: Vec<u32> = server.keys().copied().filter(|u| !local.contains_key(u)).collect();
    missing.sort_unstable();
    if limits.is_some() {
        missing.reverse(); // with a limit, the newest mail is the most worth keeping: fetch it first
    }
    let total_missing = missing.len();
    let mut fetched_count = 0usize;
    'batches: for chunk in missing.chunks(BATCH) {
        // What is on disk now; each message adds to `pending` until the batch is committed.
        let base = limits.map(|l| l.usage()).unwrap_or(0);
        if let Some(l) = limits {
            if let Err(b) = l.check(base, 0, 4096) {
                report.blocked = Some(b); // stop before downloading a batch that would be thrown away
                break 'batches;
            }
        }
        let mut fetched = src.fetch(name, chunk).map_err(MirrorError::Source)?;
        if limits.is_some() {
            fetched.sort_by(|a, b| b.uid.cmp(&a.uid)); // newest first inside the batch too
        }
        let tx = conn.transaction()?;
        let mut pending = 0u64;
        for m in &fetched {
            let (subject, from, ts) = headers(&m.raw);
            let preview = crate::text::preview(&crate::text::body_text_with(&m.raw, true).0);
            let size = (m.raw.len() + preview.len() + 256) as u64 * 11 / 10; // a little for page overhead
            if let Some(l) = limits {
                if let Err(b) = l.check(base, pending, size) {
                    report.blocked = Some(b);
                    break;
                }
            }
            pending += size;
            tx.execute(
                "INSERT OR REPLACE INTO messages(folder_id, uid, subject, from_addr, date_ts, seen, preview, raw_mime, via)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'provider')",
                params![folder_id, m.uid, subject, from, ts, m.seen, preview, m.raw],
            )?;
            report.added += 1;
            fetched_count += 1;
        }
        tx.commit()?;
        if report.blocked.is_some() {
            break 'batches;
        }
    }
    report.deferred = total_missing - fetched_count;
    Ok(report)
}

/// Subject, From and Date for the list view. The raw message is always stored untouched as well.
pub(crate) fn headers(raw: &[u8]) -> (Option<String>, Option<String>, Option<i64>) {
    match mailparse::parse_headers(raw) {
        Ok((h, _)) => (
            h.get_first_value("Subject").map(|s| crate::text::display_line(&s, 300)),
            h.get_first_value("From").map(|s| crate::text::display_line(&s, 300)),
            h.get_first_value("Date").and_then(|d| mailparse::dateparse(&d).ok()),
        ),
        Err(_) => (None, None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store;

    #[derive(Default)]
    struct Fake {
        /// folder -> (uidvalidity, [(uid, seen, raw)])
        folders: Vec<(String, u32, Vec<(u32, bool, Vec<u8>)>)>,
        fetch_calls: usize,
    }

    impl MailSource for Fake {
        type Error = String;
        fn folders(&mut self) -> Result<Vec<String>, String> {
            Ok(self.folders.iter().map(|f| f.0.clone()).collect())
        }
        fn state(&mut self, folder: &str) -> Result<FolderState, String> {
            let f = self.folders.iter().find(|f| f.0 == folder).ok_or("no such folder")?;
            Ok(FolderState { uidvalidity: f.1, uids: f.2.iter().map(|m| (m.0, m.1)).collect() })
        }
        fn fetch(&mut self, folder: &str, uids: &[u32]) -> Result<Vec<Fetched>, String> {
            self.fetch_calls += 1;
            assert!(uids.len() <= BATCH);
            let f = self.folders.iter().find(|f| f.0 == folder).ok_or("no such folder")?;
            Ok(f.2.iter().filter(|m| uids.contains(&m.0)).map(|m| Fetched { uid: m.0, seen: m.1, raw: m.2.clone() }).collect())
        }
    }

    fn msg(subject: &str) -> Vec<u8> {
        format!("From: Ada <ada@example.org>\r\nSubject: {subject}\r\nDate: Wed, 18 Nov 2026 09:14:00 +0000\r\n\r\nbody\r\n").into_bytes()
    }

    fn setup() -> (Connection, i64) {
        let c = store::open_in_memory().unwrap();
        c.execute("INSERT INTO accounts(label,address,provider,imap_host,smtp_host) VALUES('p','a@b.c','Test','h','h')", []).unwrap();
        (c, 1)
    }

    fn count(c: &Connection) -> i64 {
        c.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn first_sync_stores_messages_with_parsed_headers() {
        let (mut c, a) = setup();
        let mut s = Fake { folders: vec![("INBOX".into(), 7, vec![(1, false, msg("=?UTF-8?Q?Caf=C3=A9?=")), (2, true, msg("Hello"))])], ..Default::default() };
        let r = sync_account(&mut c, a, &mut s).unwrap();
        assert_eq!(r, Report { added: 2, ..Default::default() });
        let (subj, from, ts, seen): (String, String, i64, bool) = c
            .query_row("SELECT subject, from_addr, date_ts, seen FROM messages WHERE uid = 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        assert_eq!(subj, "Café");
        assert_eq!(from, "Ada <ada@example.org>");
        assert_eq!(ts, 1_794_993_240);
        assert!(!seen);
    }

    #[test]
    fn raw_bytes_are_preserved_exactly() {
        let (mut c, a) = setup();
        let mut raw = msg("x");
        raw.extend_from_slice(&[0xff, 0xfe, 0x00, 0x80]);
        let mut s = Fake { folders: vec![("INBOX".into(), 1, vec![(1, false, raw.clone())])], ..Default::default() };
        sync_account(&mut c, a, &mut s).unwrap();
        let got: Vec<u8> = c.query_row("SELECT raw_mime FROM messages", [], |r| r.get(0)).unwrap();
        assert_eq!(got, raw);
    }

    #[test]
    fn second_sync_is_incremental() {
        let (mut c, a) = setup();
        let mut s = Fake { folders: vec![("INBOX".into(), 1, vec![(1, false, msg("a")), (2, false, msg("b"))])], ..Default::default() };
        sync_account(&mut c, a, &mut s).unwrap();
        // nothing changed: nothing fetched
        let calls = s.fetch_calls;
        assert_eq!(sync_account(&mut c, a, &mut s).unwrap(), Report::default());
        assert_eq!(s.fetch_calls, calls);
        // server: 1 deleted, 2 now read, 3 new
        s.folders[0].2 = vec![(2, true, msg("b")), (3, false, msg("c"))];
        let r = sync_account(&mut c, a, &mut s).unwrap();
        assert_eq!(r, Report { added: 1, removed: 1, flags_updated: 1, ..Default::default() });
        assert_eq!(count(&c), 2);
    }

    #[test]
    fn uidvalidity_change_discards_and_refetches() {
        let (mut c, a) = setup();
        let mut s = Fake { folders: vec![("INBOX".into(), 1, vec![(1, false, msg("old"))])], ..Default::default() };
        sync_account(&mut c, a, &mut s).unwrap();
        // same UID, different message, new validity: must not keep the stale copy
        s.folders[0].1 = 2;
        s.folders[0].2 = vec![(1, false, msg("new"))];
        let r = sync_account(&mut c, a, &mut s).unwrap();
        assert_eq!(r.folders_reset, 1);
        assert_eq!(r.added, 1);
        let subj: String = c.query_row("SELECT subject FROM messages", [], |r| r.get(0)).unwrap();
        assert_eq!(subj, "new");
    }

    #[test]
    fn large_folder_is_fetched_in_batches() {
        let (mut c, a) = setup();
        let msgs = (1..=120).map(|i| (i, false, msg(&format!("m{i}")))).collect();
        let mut s = Fake { folders: vec![("INBOX".into(), 1, msgs)], ..Default::default() };
        let r = sync_account(&mut c, a, &mut s).unwrap();
        assert_eq!(r.added, 120);
        assert_eq!(s.fetch_calls, 3);
        assert_eq!(count(&c), 120);
    }

    #[test]
    fn folder_deleted_on_server_disappears_locally() {
        let (mut c, a) = setup();
        let mut s = Fake { folders: vec![("INBOX".into(), 1, vec![(1, false, msg("a"))]), ("Old".into(), 1, vec![(1, false, msg("b"))])], ..Default::default() };
        sync_account(&mut c, a, &mut s).unwrap();
        assert_eq!(count(&c), 2);
        s.folders.pop();
        sync_account(&mut c, a, &mut s).unwrap();
        assert_eq!(count(&c), 1);
        let n: i64 = c.query_row("SELECT COUNT(*) FROM folders", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    // ---- optional storage limit (default: none)
    use crate::limits::{Blocked, Limits, MB};

    fn big_msg(n: usize) -> Vec<u8> {
        let mut m = format!("Subject: big {n}\r\nFrom: a@example.org\r\nDate: Tue, 17 Nov 2026 06:00:00 +0000\r\n\r\n").into_bytes();
        m.extend(std::iter::repeat(b'x').take(100_000));
        m
    }

    fn big_source(n: u32) -> Fake {
        Fake { folders: vec![("INBOX".into(), 1, (1..=n).map(|uid| (uid, false, big_msg(uid as usize))).collect())], ..Default::default() }
    }

    #[test]
    fn no_limit_downloads_everything() {
        let (mut c, a) = setup();
        let mut src = big_source(120);
        let r = sync_account_limited(&mut c, a, &mut src, None).unwrap();
        assert_eq!((r.added, r.deferred, r.blocked), (120, 0, None));
    }

    #[test]
    fn a_cap_stops_new_mail_keeps_the_newest_and_loses_nothing() {
        let (mut c, a) = setup();
        let d = std::env::temp_dir().join(format!("garden-mirror-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut src = big_source(120); // ~12 MB of mail
        let tight = Limits::new(&d, Some(50), None).unwrap();
        let mut tight = Limits { cap: Some(4 * MB), ..tight }; // 4 MB: room for about 38 of them
        let r = sync_account_limited(&mut c, a, &mut src, Some(&tight)).unwrap();
        assert!(matches!(r.blocked, Some(Blocked::LimitReached { .. })));
        assert!(r.added > 20 && r.added < 60, "stored {}", r.added);
        assert_eq!(r.added + r.deferred, 120, "everything not stored is accounted for, still at the provider");
        // the newest mail came first
        let newest: i64 = c.query_row("SELECT MAX(uid) FROM messages", [], |x| x.get(0)).unwrap();
        assert_eq!(newest, 120);
        // raising the limit later fetches the rest, nothing lost
        tight.cap = Some(100 * MB);
        let r2 = sync_account_limited(&mut c, a, &mut src, Some(&tight)).unwrap();
        assert_eq!((r2.blocked, r2.deferred), (None, 0));
        assert_eq!(count(&c), 120);
    }

    #[test]
    fn removals_and_flags_still_sync_when_blocked() {
        let (mut c, a) = setup();
        let d = std::env::temp_dir().join(format!("garden-mirror-cap2-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut src = big_source(5);
        sync_account_limited(&mut c, a, &mut src, None).unwrap();
        src.folders[0].2.remove(0); // deleted at the provider
        let full = Limits { cap: Some(1), ..Limits::new(&d, Some(50), None).unwrap() };
        let r = sync_account_limited(&mut c, a, &mut src, Some(&full)).unwrap();
        assert_eq!(r.removed, 1, "the limit never stops cleanup, it only stops growth");
    }
}
