//! Read side of the store: turns rows into what the interface shows. List views never load raw
//! messages; a body is parsed only when the user opens that message.
use crate::{dates, text};
use mailparse::MailAddr;
use rusqlite::{params, Connection, OptionalExtension, Result};

pub struct MessageView {
    /// Row id in the store; 0 for demo data.
    pub id: i64,
    pub from_name: String,
    pub from_addr: String,
    pub subject: String,
    pub short_date: String,
    pub long_date: String,
    pub preview: String,
    /// Loaded when the message is opened.
    pub body: Option<String>,
    pub unread: bool,
    pub via_peer: bool,
    /// Which provider this came from ("Gmail", "Proton"), so mixed inboxes stay readable.
    pub source: String,
    /// A local draft (not mail). `id` is then the draft's id.
    pub draft: bool,
    /// The scam check's quick verdict, for the list. The full reasons come with the opened message.
    pub risk: crate::trust::Level,
    /// Filled in when the message is opened.
    pub verdict: Option<crate::trust::Verdict>,
    /// What the ad scrubber took out of the body shown.
    pub removed: crate::adblock::Report,
    /// The reader asked to see the message as it arrived, ads and all.
    pub show_original: bool,
    /// For a draft: its current text is also saved in the provider's Drafts folder.
    pub synced: bool,
}

pub struct FolderView {
    pub name: String,
    pub messages: Vec<MessageView>,
}

pub struct AccountView {
    pub id: i64,
    pub label: String,
    pub address: String,
    pub delivered_by: String,
    /// "gmail", "proton" or "other".
    pub kind: String,
    pub folders: Vec<FolderView>,
}

fn sender(from: &str) -> (String, String) {
    if let Ok(list) = mailparse::addrparse(from) {
        match list.first() {
            Some(MailAddr::Single(s)) => return (s.display_name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| s.addr.clone()), s.addr.clone()),
            Some(MailAddr::Group(g)) => return (g.group_name.clone(), String::new()),
            None => {}
        }
    }
    (from.to_string(), String::new())
}

/// Name of the virtual folder that lists local drafts.
pub const DRAFTS: &str = "Drafts";

fn source_tag(kind: &str) -> String {
    crate::accounts::ProviderKind::from_code(kind).map(|k| k.tag().to_string()).unwrap_or_default()
}

pub fn load_accounts(conn: &Connection, now: i64) -> Result<Vec<AccountView>> {
    let mut accounts = Vec::new();
    let mut st = conn.prepare("SELECT id, label, address, provider, kind FROM accounts ORDER BY id")?;
    let rows: Vec<(i64, String, String, String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<Result<_>>()?;
    // Hidden accounts are left out, unless that would leave nothing to show.
    let hidden = crate::accounts::hidden_ids(conn)?;
    let rows: Vec<_> = if hidden.len() < rows.len() { rows.into_iter().filter(|r| !hidden.contains(&r.0)).collect() } else { rows };
    for (id, label, address, provider, kind) in rows {
        let source = source_tag(&kind);
        let mut folders = Vec::new();
        let mut fst = conn.prepare("SELECT id, name FROM folders WHERE account_id = ?1 ORDER BY (name = 'INBOX') DESC, name")?;
        let frows: Vec<(i64, String)> = fst.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_>>()?;
        for (folder_id, name) in frows {
            let name = text::display_line(&name, 120);
            let mut mst = conn.prepare(
                "SELECT id, subject, from_addr, date_ts, preview, (seen = 0 AND read_local = 0), via, risk
                 FROM messages WHERE folder_id = ?1 ORDER BY date_ts IS NULL, date_ts DESC, uid DESC",
            )?;
            let messages = mst
                .query_map([folder_id], |r| {
                    let from: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
                    let (from_name, from_addr) = sender(&from);
                    let ts: Option<i64> = r.get(3)?;
                    Ok(MessageView {
                        id: r.get(0)?,
                        from_name,
                        from_addr,
                        subject: r.get::<_, Option<String>>(1)?.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "(no subject)".into()),
                        short_date: ts.map(|t| dates::short(t, now)).unwrap_or_default(),
                        long_date: ts.map(dates::long).unwrap_or_default(),
                        preview: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                        body: None,
                        unread: r.get(5)?,
                        via_peer: r.get::<_, String>(6)? == "peer",
                        source: source.clone(),
                        draft: false,
                        risk: crate::trust::Level::from_code(r.get(7)?),
                        verdict: None,
                        removed: Default::default(),
                        show_original: false,
                        synced: false,
                    })
                })?
                .collect::<Result<_>>()?;
            folders.push(FolderView { name, messages });
        }
        // A new account has no folders until its first sync; show an empty inbox meanwhile.
        if folders.is_empty() {
            folders.push(FolderView { name: "INBOX".into(), messages: Vec::new() });
        }
        // Drafts live here (and are mirrored to the provider's Drafts folder by draftsync), listed once there are any.
        let mut dst = conn.prepare("SELECT id, to_addr, subject, body, updated_at, (remote_uid IS NOT NULL AND dirty = 0) FROM drafts WHERE account_id = ?1 ORDER BY updated_at DESC, id DESC")?;
        let drafts = dst
            .query_map([id], |r| {
                let (to, subject, body, ts): (String, String, String, i64) = (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
                Ok(MessageView {
                    id: r.get(0)?,
                    from_name: if to.trim().is_empty() { "(no recipient yet)".into() } else { format!("To: {to}") },
                    from_addr: to,
                    subject: if subject.trim().is_empty() { "(no subject)".into() } else { subject },
                    short_date: dates::short(ts, now),
                    long_date: dates::long(ts),
                    preview: text::preview(&body),
                    body: Some(body),
                    unread: false,
                    via_peer: false,
                    source: source.clone(),
                    draft: true,
                    risk: crate::trust::Level::Normal,
                    verdict: None,
                    removed: Default::default(),
                    show_original: false,
                    synced: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>>>()?;
        if !drafts.is_empty() {
            folders.push(FolderView { name: DRAFTS.to_string(), messages: drafts });
        }
        accounts.push(AccountView { id, label, address, delivered_by: provider, kind, folders });
    }
    Ok(accounts)
}

/// Parse one message into display text.
pub fn load_body(conn: &Connection, message_id: i64) -> Result<String> {
    let raw: Option<Vec<u8>> = conn.query_row("SELECT raw_mime FROM messages WHERE id = ?1", [message_id], |r| r.get(0)).optional()?;
    Ok(raw.map(|r| text::body_text(&r)).unwrap_or_default())
}

/// Remember locally that a message was read. Never touches the server's flag.
/// A message opened for reading: its text (ads taken out when `scrub` is on), what was removed, and
/// the scam check's full findings.
pub struct Opened {
    pub body: String,
    pub removed: crate::adblock::Report,
    pub verdict: crate::trust::Verdict,
}

pub fn open_message(conn: &Connection, message_id: i64, scrub: bool) -> Result<Opened> {
    let raw: Option<Vec<u8>> = conn.query_row("SELECT raw_mime FROM messages WHERE id = ?1", [message_id], |r| r.get(0)).optional()?;
    let Some(raw) = raw else {
        return Ok(Opened { body: String::new(), removed: Default::default(), verdict: crate::trust::check(b"") });
    };
    let (body, removed) = text::body_text_with(&raw, scrub);
    let verdict = crate::trust::check(&raw);
    conn.execute("UPDATE messages SET risk = ?1 WHERE id = ?2", params![verdict.level.code(), message_id])?;
    Ok(Opened { body, removed, verdict })
}

pub fn mark_read(conn: &Connection, message_id: i64) -> Result<()> {
    conn.execute("UPDATE messages SET read_local = 1 WHERE id = ?1", [message_id])?;
    Ok(())
}

pub fn queue_outgoing(conn: &Connection, account_id: i64, raw: &[u8]) -> Result<i64> {
    conn.execute("INSERT INTO outbox(account_id, raw_mime) VALUES (?1, ?2)", rusqlite::params![account_id, raw])?;
    Ok(conn.last_insert_rowid())
}

pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [key, value])?;
    Ok(())
}

pub fn draft_count(conn: &Connection) -> Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM drafts", [], |r| r.get(0))
}

pub fn pending_outgoing(conn: &Connection) -> Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM outbox WHERE sent_at IS NULL", [], |r| r.get(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store;

    fn seeded() -> Connection {
        let c = store::open_in_memory().unwrap();
        c.execute("INSERT INTO accounts(label,address,provider,imap_host,smtp_host) VALUES('Proton','me@proton.me','Proton Mail, through Bridge','h','h')", []).unwrap();
        c.execute("INSERT INTO folders(account_id,name) VALUES(1,'Archive'),(1,'INBOX')", []).unwrap();
        let ins = "INSERT INTO messages(folder_id,uid,subject,from_addr,date_ts,seen,preview,raw_mime) VALUES(2,?1,?2,?3,?4,?5,'pv',?6)";
        c.execute(ins, rusqlite::params![1, "Older", "Ada Lovelace <ada@example.org>", 1_794_000_000, 1, &b"Subject: Older\r\n\r\nolder body"[..]]).unwrap();
        c.execute(ins, rusqlite::params![2, "Newer", "bare@example.org", 1_794_993_240, 0, &b"Subject: Newer\r\n\r\nnewer body"[..]]).unwrap();
        c
    }

    #[test]
    fn loads_accounts_newest_first_with_parsed_senders() {
        let a = load_accounts(&seeded(), 1_795_000_000).unwrap();
        assert_eq!(a[0].delivered_by, "Proton Mail, through Bridge");
        assert_eq!(a[0].folders[0].name, "INBOX"); // INBOX sorts first
        let m = &a[0].folders[0].messages;
        assert_eq!((m[0].subject.as_str(), m[0].from_name.as_str(), m[0].from_addr.as_str()), ("Newer", "bare@example.org", "bare@example.org"));
        assert_eq!((m[1].from_name.as_str(), m[1].from_addr.as_str()), ("Ada Lovelace", "ada@example.org"));
        assert_eq!(m[0].long_date, "Wed, 18 Nov 2026, 09:14 UTC");
        assert!(m[0].unread && !m[1].unread);
        assert!(m[0].body.is_none());
    }

    #[test]
    fn body_is_loaded_on_demand_and_read_state_is_local() {
        let c = seeded();
        let id = load_accounts(&c, 0).unwrap()[0].folders[0].messages[0].id;
        assert_eq!(load_body(&c, id).unwrap(), "newer body");
        mark_read(&c, id).unwrap();
        assert!(!load_accounts(&c, 0).unwrap()[0].folders[0].messages[0].unread);
        let seen: bool = c.query_row("SELECT seen FROM messages WHERE id = ?1", [id], |r| r.get(0)).unwrap();
        assert!(!seen, "the server's flag must stay as the server reported it");
    }

    #[test]
    fn outgoing_messages_persist() {
        let c = seeded();
        assert_eq!(pending_outgoing(&c).unwrap(), 0);
        queue_outgoing(&c, 1, b"raw").unwrap();
        assert_eq!(pending_outgoing(&c).unwrap(), 1);
    }

    #[test]
    fn opening_a_message_scrubs_ads_checks_the_sender_and_remembers_the_verdict() {
        let conn = crate::store::open_in_memory().unwrap();
        conn.execute("INSERT INTO accounts(label,address,provider,imap_host,smtp_host) VALUES('p','a@b.c','Test','h','h')", []).unwrap();
        let a: i64 = conn.query_row("SELECT id FROM accounts", [], |r| r.get(0)).unwrap();
        conn.execute("INSERT INTO folders(account_id,name) VALUES (?1,'INBOX')", [a]).unwrap();
        let f: i64 = conn.query_row("SELECT id FROM folders", [], |r| r.get(0)).unwrap();
        let scam = "From: \"PayPal Security\" <help7781@gmail.com>\r\nSubject: Action needed\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Your account has been suspended. Verify your account within 24 hours.</p><div class=\"sponsored-box\">Buy pills</div><p><a href=\"https://paypal-secure-login.example.net/x?utm_source=a\">https://www.paypal.com/signin</a></p>";
        let plain = "From: Grace <grace@example.org>\r\nSubject: Hi\r\n\r\nLunch on Friday?";
        for (uid, raw) in [(1, scam), (2, plain)] {
            conn.execute("INSERT INTO messages(folder_id,uid,subject,from_addr,seen,preview,raw_mime) VALUES (?1,?2,'s','f',0,'p',?3)", params![f, uid, raw.as_bytes()]).unwrap();
        }
        // Not checked yet: the list shows nothing, and the backfill checks them.
        assert_eq!(crate::trust::backfill(&conn, 1).unwrap(), 1, "a batch limit leaves the rest waiting");
        assert_eq!(crate::trust::backfill(&conn, 10).unwrap(), 0);
        let view = &load_accounts(&conn, 0).unwrap()[0].folders[0].messages;
        let risk = |uid_subject_has: &str| view.iter().find(|m| m.subject.contains(uid_subject_has)).map(|m| m.risk);
        let _ = risk;
        let levels: Vec<_> = view.iter().map(|m| m.risk).collect();
        assert!(levels.contains(&crate::trust::Level::Scam) || levels.contains(&crate::trust::Level::Suspicious), "{levels:?}");
        assert!(levels.contains(&crate::trust::Level::Normal));
        let id: i64 = conn.query_row("SELECT id FROM messages WHERE uid=1", [], |r| r.get(0)).unwrap();
        let o = open_message(&conn, id, true).unwrap();
        assert!(!o.body.contains("Buy pills") && o.body.contains("suspended"), "{}", o.body);
        assert_eq!(o.removed.ads, 1);
        assert_ne!(o.verdict.level, crate::trust::Level::Normal);
        assert!(open_message(&conn, id, false).unwrap().body.contains("Buy pills"), "show original brings it back");
        let raw: Vec<u8> = conn.query_row("SELECT raw_mime FROM messages WHERE id=?1", [id], |r| r.get(0)).unwrap();
        assert!(String::from_utf8_lossy(&raw).contains("Buy pills"), "the stored message is never changed");
    }
}
