//! Keeps drafts in step with the provider's own Drafts folder, in both directions, so a draft begun
//! here shows up in Gmail or Proton on another device and the other way round.
//!
//! This is the only place the app writes to a provider's mailbox, and it only ever touches the
//! Drafts folder: it adds copies of your drafts, replaces them when you edit, removes them when you
//! delete or send the draft here. It never changes or deletes any other mail.
//!
//! How the two sides are matched: each local draft remembers the UID of its copy in the Drafts folder.
//! Providers (Gmail especially) give an edited draft a *new* UID, so "my copy vanished" means it was
//! sent, deleted or edited elsewhere (an edited version shows up as a new, unknown UID and is brought
//! in). If a draft changed here and its copy vanished, the local text wins and is uploaded again.
//! Drafts that carry attachments are left alone on the server, because this app can't keep them.
use crate::{compose, text};
use mailparse::{DispositionType, MailHeaderMap, ParsedMail};
use rusqlite::{Connection, OptionalExtension, params};
use std::fmt;

/// The provider side of draft syncing.
pub trait DraftRemote {
    type Error: fmt::Display;
    /// The Drafts folder's name, if the provider has one.
    fn drafts_folder(&mut self) -> Result<Option<String>, Self::Error>;
    /// UIDVALIDITY and every UID in the folder.
    fn state(&mut self, folder: &str) -> Result<(u32, Vec<u32>), Self::Error>;
    fn fetch(&mut self, folder: &str, uids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>, Self::Error>;
    /// Add a message flagged as a draft; the new UID.
    fn append(&mut self, folder: &str, raw: &[u8]) -> Result<u32, Self::Error>;
    /// Remove one message from the folder.
    fn delete(&mut self, folder: &str, uid: u32) -> Result<(), Self::Error>;
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DraftReport {
    pub uploaded: usize,
    pub downloaded: usize,
    pub removed_remote: usize,
    pub removed_local: usize,
}

#[derive(Debug)]
pub enum DraftSyncError<E> {
    Remote(E),
    Db(rusqlite::Error),
}

impl<E: fmt::Display> fmt::Display for DraftSyncError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DraftSyncError::Remote(e) => write!(f, "{e}"),
            DraftSyncError::Db(e) => write!(f, "{e}"),
        }
    }
}

impl<E> From<rusqlite::Error> for DraftSyncError<E> {
    fn from(e: rusqlite::Error) -> Self {
        DraftSyncError::Db(e)
    }
}

/// At most this many drafts are brought in per sync, so a huge Drafts folder can't flood the mailbox.
const MAX_DOWNLOAD: usize = 200;
/// Drafts bigger than this are left on the server.
const MAX_BYTES: usize = 1_000_000;

fn has_attachments(p: &ParsedMail) -> bool {
    if p.subparts.is_empty() {
        let mime = p.ctype.mimetype.to_ascii_lowercase();
        p.get_content_disposition().disposition == DispositionType::Attachment || !(mime == "text/plain" || mime == "text/html" || mime.starts_with("multipart/"))
    } else {
        p.subparts.iter().any(has_attachments)
    }
}

fn address_list(raw: &str) -> String {
    match mailparse::addrparse(raw) {
        Ok(list) => list
            .iter()
            .flat_map(|a| match a {
                mailparse::MailAddr::Single(s) => vec![s.addr.clone()],
                mailparse::MailAddr::Group(g) => g.addrs.iter().map(|s| s.addr.clone()).collect(),
            })
            .collect::<Vec<_>>()
            .join(", "),
        Err(_) => String::new(),
    }
}

/// To, subject, body and date of a provider draft, or None if it should be left alone.
fn read_remote_draft(raw: &[u8]) -> Option<(String, String, String, Option<i64>)> {
    if raw.len() > MAX_BYTES {
        return None;
    }
    let mail = mailparse::parse_mail(raw).ok()?;
    if has_attachments(&mail) {
        return None;
    }
    let to = text::display_line(&address_list(&mail.headers.get_first_value("To").unwrap_or_default()), 500);
    let subject = text::display_line(&mail.headers.get_first_value("Subject").unwrap_or_default(), 300);
    let ts = mail.headers.get_first_value("Date").and_then(|d| mailparse::dateparse(&d).ok());
    Some((to, subject, text::body_text(raw), ts))
}

pub fn sync_drafts<R: DraftRemote>(conn: &mut Connection, account_id: i64, address: &str, remote: &mut R, now: i64) -> Result<DraftReport, DraftSyncError<R::Error>> {
    let mut report = DraftReport::default();
    let Some(folder) = remote.drafts_folder().map_err(DraftSyncError::Remote)? else { return Ok(report) };
    let (validity, uids) = remote.state(&folder).map_err(DraftSyncError::Remote)?;

    // If the folder was rebuilt on the server, every remembered UID is meaningless.
    let key = format!("draftval:{account_id}");
    let known: Option<String> = conn.query_row("SELECT value FROM settings WHERE key=?1", [&key], |r| r.get(0)).optional()?;
    if known.as_deref().is_some_and(|v| v != validity.to_string()) {
        report.removed_local += conn.execute("DELETE FROM drafts WHERE account_id=?1 AND remote_uid IS NOT NULL AND dirty=0", [account_id])?;
        conn.execute("UPDATE drafts SET remote_uid=NULL, remote_folder=NULL WHERE account_id=?1", [account_id])?;
        conn.execute("DELETE FROM draft_deletions WHERE account_id=?1", [account_id])?;
    }
    conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES (?1,?2)", params![key, validity.to_string()])?;

    // 1. Remove the provider's copy of drafts that were deleted or sent here.
    let pending: Vec<(String, u32)> = {
        let mut st = conn.prepare("SELECT folder, uid FROM draft_deletions WHERE account_id=?1")?;
        st.query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (f, uid) in pending {
        if f == folder && uids.contains(&uid) {
            remote.delete(&folder, uid).map_err(DraftSyncError::Remote)?;
            report.removed_remote += 1;
        }
        conn.execute("DELETE FROM draft_deletions WHERE account_id=?1 AND folder=?2 AND uid=?3", params![account_id, f, uid])?;
    }
    let uids: Vec<u32> = {
        let gone: Vec<u32> = Vec::new();
        let _ = gone;
        let mut u = uids;
        // (deleted copies are gone from the server now; re-reading the folder costs a round trip, so drop them here)
        let still: std::collections::HashSet<u32> = {
            let mut st = conn.prepare("SELECT uid FROM draft_deletions WHERE account_id=?1")?;
            st.query_map([account_id], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        u.retain(|x| !still.contains(x));
        u
    };

    // 2. A draft whose copy has vanished: it was sent, deleted or edited elsewhere.
    let locals: Vec<(i64, Option<u32>, bool)> = {
        let mut st = conn.prepare("SELECT id, remote_uid, dirty FROM drafts WHERE account_id=?1")?;
        st.query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?
    };
    for (id, ruid, dirty) in &locals {
        let Some(u) = ruid else { continue };
        if uids.contains(u) {
            continue;
        }
        if *dirty {
            conn.execute("UPDATE drafts SET remote_uid=NULL, remote_folder=NULL WHERE id=?1", [id])?; // local text wins
        } else {
            conn.execute("DELETE FROM drafts WHERE id=?1", [id])?;
            report.removed_local += 1;
        }
    }

    // 3. Upload what changed here.
    let dirty: Vec<(i64, String, String, String, i64, Option<u32>)> = {
        let mut st = conn.prepare("SELECT id, to_addr, subject, body, updated_at, remote_uid FROM drafts WHERE account_id=?1 AND dirty=1 ORDER BY id")?;
        st.query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?.collect::<Result<_, _>>()?
    };
    for (id, to, subject, body, updated, old) in dirty {
        if to.trim().is_empty() && subject.trim().is_empty() && body.trim().is_empty() {
            continue; // nothing worth keeping on the server
        }
        let Ok(raw) = compose::build_draft(&compose::Draft { from: address, to: &to, subject: &subject, body: &body, date_ts: updated }) else { continue };
        let new_uid = remote.append(&folder, &raw).map_err(DraftSyncError::Remote)?;
        conn.execute("UPDATE drafts SET remote_uid=?2, remote_folder=?3, dirty=CASE WHEN updated_at=?4 THEN 0 ELSE 1 END WHERE id=?1", params![id, new_uid, folder, updated])?;
        report.uploaded += 1;
        if let Some(old) = old.filter(|o| uids.contains(o)) {
            remote.delete(&folder, old).map_err(DraftSyncError::Remote)?;
        }
    }

    // 4. Bring in drafts written elsewhere.
    let have: std::collections::HashSet<u32> = {
        let mut st = conn.prepare("SELECT remote_uid FROM drafts WHERE account_id=?1 AND remote_uid IS NOT NULL")?;
        st.query_map([account_id], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    let new: Vec<u32> = uids.iter().copied().filter(|u| !have.contains(u)).take(MAX_DOWNLOAD).collect();
    if !new.is_empty() {
        for (uid, raw) in remote.fetch(&folder, &new).map_err(DraftSyncError::Remote)? {
            let Some((to, subject, body, ts)) = read_remote_draft(&raw) else { continue };
            conn.execute(
                "INSERT INTO drafts(account_id,to_addr,subject,body,updated_at,remote_uid,remote_folder,dirty) VALUES (?1,?2,?3,?4,?5,?6,?7,0)",
                params![account_id, to, subject, body, ts.unwrap_or(now), uid, folder],
            )?;
            report.downloaded += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{accounts, store};
    use std::collections::BTreeMap;

    /// A pretend provider: a Drafts folder in memory.
    #[derive(Default)]
    struct Fake {
        validity: u32,
        next: u32,
        msgs: BTreeMap<u32, Vec<u8>>,
        no_folder: bool,
    }

    impl Fake {
        fn put(&mut self, raw: &str) -> u32 {
            self.next += 1;
            self.msgs.insert(self.next, raw.as_bytes().to_vec());
            self.next
        }
    }

    impl DraftRemote for Fake {
        type Error = String;
        fn drafts_folder(&mut self) -> Result<Option<String>, String> {
            Ok((!self.no_folder).then(|| "[Gmail]/Drafts".to_string()))
        }
        fn state(&mut self, _: &str) -> Result<(u32, Vec<u32>), String> {
            Ok((self.validity, self.msgs.keys().copied().collect()))
        }
        fn fetch(&mut self, _: &str, uids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>, String> {
            Ok(uids.iter().filter_map(|u| self.msgs.get(u).map(|m| (*u, m.clone()))).collect())
        }
        fn append(&mut self, _: &str, raw: &[u8]) -> Result<u32, String> {
            self.next += 1;
            self.msgs.insert(self.next, raw.to_vec());
            Ok(self.next)
        }
        fn delete(&mut self, _: &str, uid: u32) -> Result<(), String> {
            self.msgs.remove(&uid);
            Ok(())
        }
    }

    fn setup() -> (Connection, i64) {
        let conn = store::open_in_memory().unwrap();
        conn.execute("INSERT INTO accounts(label,address,provider,imap_host,smtp_host,kind) VALUES ('a','ada@gmail.com','Gmail','h','h','gmail')", []).unwrap();
        (conn, 1)
    }

    fn sync(c: &mut Connection, r: &mut Fake) -> DraftReport {
        sync_drafts(c, 1, "ada@gmail.com", r, 1000).unwrap()
    }

    fn subjects(c: &Connection) -> Vec<String> {
        c.prepare("SELECT subject FROM drafts ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    }

    const REMOTE: &str = "From: ada@gmail.com\r\nTo: Grace <grace@example.org>\r\nSubject: From my phone\r\nDate: Wed, 18 Nov 2026 09:14:00 +0000\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nWritten on the web.\r\n";

    #[test]
    fn a_local_draft_is_uploaded_once_and_edits_replace_the_remote_copy() {
        let (mut c, a) = setup();
        let mut r = Fake { validity: 7, ..Default::default() };
        let id = accounts::save_draft(&c, None, a, "grace@example.org", "Plans", "first words", 500).unwrap();
        assert_eq!(sync(&mut c, &mut r), DraftReport { uploaded: 1, ..Default::default() });
        assert_eq!(r.msgs.len(), 1);
        assert!(accounts::draft_is_synced(&c, id).unwrap());
        let sent = String::from_utf8_lossy(r.msgs.values().next().unwrap()).to_string();
        assert!(sent.contains("Subject: Plans") && sent.contains("To: grace@example.org") && sent.contains("first words"), "{sent}");
        // Nothing changed: nothing happens.
        assert_eq!(sync(&mut c, &mut r), DraftReport::default());
        // An edit replaces the copy rather than adding another.
        accounts::save_draft(&c, Some(id), a, "grace@example.org", "Plans", "second words", 600).unwrap();
        assert!(!accounts::draft_is_synced(&c, id).unwrap());
        sync(&mut c, &mut r);
        assert_eq!(r.msgs.len(), 1);
        assert!(String::from_utf8_lossy(r.msgs.values().next().unwrap()).contains("second words"));
        assert_eq!(subjects(&c), ["Plans"]);
    }

    #[test]
    fn drafts_written_elsewhere_come_in_once() {
        let (mut c, _) = setup();
        let mut r = Fake { validity: 7, ..Default::default() };
        r.put(REMOTE);
        assert_eq!(sync(&mut c, &mut r).downloaded, 1);
        assert_eq!(subjects(&c), ["From my phone"]);
        let (to, body): (String, String) = c.query_row("SELECT to_addr, body FROM drafts", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(to, "grace@example.org");
        assert!(body.contains("Written on the web."));
        assert_eq!(sync(&mut c, &mut r), DraftReport::default(), "not imported again");
        assert_eq!(r.msgs.len(), 1, "and not duplicated on the server");
    }

    #[test]
    fn deleting_or_sending_here_removes_the_remote_copy_and_nothing_else() {
        let (mut c, a) = setup();
        let mut r = Fake { validity: 7, ..Default::default() };
        let other = r.put(REMOTE); // someone else's draft stays
        sync(&mut c, &mut r);
        let id = accounts::save_draft(&c, None, a, "x@example.org", "Mine", "text", 500).unwrap();
        sync(&mut c, &mut r);
        assert_eq!(r.msgs.len(), 2);
        accounts::delete_draft(&c, id).unwrap();
        let rep = sync(&mut c, &mut r);
        assert_eq!(rep.removed_remote, 1);
        assert_eq!(r.msgs.keys().copied().collect::<Vec<_>>(), [other]);
        assert_eq!(subjects(&c), ["From my phone"]);
    }

    #[test]
    fn a_copy_that_vanished_means_sent_or_deleted_elsewhere_unless_edited_here() {
        let (mut c, a) = setup();
        let mut r = Fake { validity: 7, ..Default::default() };
        let clean = accounts::save_draft(&c, None, a, "x@example.org", "Clean", "t", 500).unwrap();
        let edited = accounts::save_draft(&c, None, a, "x@example.org", "Edited", "t", 500).unwrap();
        sync(&mut c, &mut r);
        r.msgs.clear(); // both vanish on the server
        accounts::save_draft(&c, Some(edited), a, "x@example.org", "Edited", "newer text", 700).unwrap();
        let rep = sync(&mut c, &mut r);
        assert_eq!(rep.removed_local, 1);
        assert!(accounts::load_draft(&c, clean).unwrap().is_none(), "unchanged and gone elsewhere: removed here");
        assert!(accounts::load_draft(&c, edited).unwrap().is_some(), "changed here: kept");
        assert_eq!(r.msgs.len(), 1, "and uploaded again");
    }

    #[test]
    fn an_edit_made_elsewhere_arrives_as_a_replacement_not_a_duplicate() {
        let (mut c, a) = setup();
        let mut r = Fake { validity: 7, ..Default::default() };
        accounts::save_draft(&c, None, a, "x@example.org", "Plans", "v1", 500).unwrap();
        sync(&mut c, &mut r);
        // Gmail-style edit elsewhere: old UID replaced by a new one with new text.
        r.msgs.clear();
        r.put("From: ada@gmail.com\r\nTo: x@example.org\r\nSubject: Plans\r\nContent-Type: text/plain\r\n\r\nv2 from the phone\r\n");
        sync(&mut c, &mut r);
        assert_eq!(subjects(&c), ["Plans"]);
        let body: String = c.query_row("SELECT body FROM drafts", [], |r| r.get(0)).unwrap();
        assert!(body.contains("v2 from the phone"));
    }

    #[test]
    fn drafts_with_attachments_are_never_imported_or_touched() {
        let (mut c, _) = setup();
        let mut r = Fake { validity: 7, ..Default::default() };
        r.put("From: a@b.c\r\nSubject: With file\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nsee file\r\n--B\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"a.pdf\"\r\n\r\nPDF\r\n--B--\r\n");
        assert_eq!(sync(&mut c, &mut r), DraftReport::default());
        assert!(subjects(&c).is_empty());
        assert_eq!(r.msgs.len(), 1);
    }

    #[test]
    fn a_rebuilt_folder_does_not_duplicate_or_lose_drafts() {
        let (mut c, a) = setup();
        let mut r = Fake { validity: 7, ..Default::default() };
        accounts::save_draft(&c, None, a, "x@example.org", "Synced", "t", 500).unwrap();
        sync(&mut c, &mut r);
        r.validity = 8;
        let kept = r.msgs.values().next().unwrap().clone();
        r.msgs.clear();
        r.next = 1;
        r.msgs.insert(1, kept); // the server renumbered the same message
        accounts::save_draft(&c, None, a, "x@example.org", "Typed offline", "t", 600).unwrap();
        sync(&mut c, &mut r);
        let mut s = subjects(&c);
        s.sort();
        assert_eq!(s, ["Synced", "Typed offline"], "{s:?}");
        assert_eq!(r.msgs.len(), 2);
    }

    #[test]
    fn no_drafts_folder_or_empty_drafts_do_nothing() {
        let (mut c, a) = setup();
        let mut r = Fake { validity: 7, no_folder: true, ..Default::default() };
        accounts::save_draft(&c, None, a, "x@example.org", "S", "t", 500).unwrap();
        assert_eq!(sync(&mut c, &mut r), DraftReport::default());
        let mut r = Fake { validity: 7, ..Default::default() };
        accounts::save_draft(&c, None, a, "", "", "  ", 500).unwrap();
        c.execute("DELETE FROM drafts WHERE subject='S'", []).unwrap();
        assert_eq!(sync(&mut c, &mut r), DraftReport::default());
        assert!(r.msgs.is_empty());
    }

    #[test]
    fn a_draft_deleted_elsewhere_while_open_here_is_saved_again_not_lost() {
        let (c, a) = setup();
        let id = accounts::save_draft(&c, None, a, "x@example.org", "S", "t", 500).unwrap();
        c.execute("DELETE FROM drafts", []).unwrap();
        let again = accounts::save_draft(&c, Some(id), a, "x@example.org", "S", "more text", 600).unwrap();
        assert_eq!(accounts::load_draft(&c, again).unwrap().unwrap().body, "more text");
    }
}
