//! Sample data so the UI can be seen with no mailbox. Clearly marked as demo in the UI.
use garden_core::reader::{AccountView, FolderView, MessageView};

#[allow(clippy::too_many_arguments)]
fn m(from_name: &str, from_addr: &str, subject: &str, short_date: &str, long_date: &str, body: &str, unread: bool) -> MessageView {
    MessageView {
        id: 0,
        from_name: from_name.into(),
        from_addr: from_addr.into(),
        subject: subject.into(),
        short_date: short_date.into(),
        long_date: long_date.into(),
        preview: garden_core::text::preview(body),
        body: Some(body.into()),
        unread,
        via_peer: false,
        source: String::new(),
        draft: false,
        risk: garden_core::trust::Level::Normal,
        verdict: None,
        removed: Default::default(),
        show_original: false,
        synced: false,
    }
}

fn folder(name: &str, messages: Vec<MessageView>) -> FolderView {
    FolderView { name: name.into(), messages }
}

pub fn accounts() -> Vec<AccountView> {
    vec![
        AccountView {
            id: 0,
            label: "Proton".into(),
            address: "you@proton.me".into(),
            delivered_by: "Proton Mail, through Proton Mail Bridge on this device".into(),
            kind: "proton".into(),
            folders: vec![
                folder("INBOX", vec![
                    m("Ada Lovelace", "ada@example.org", "Welcome to your side quest", "Nov 18", "Wed, 18 Nov 2026, 09:14 UTC",
                      "This is demo data. Real mail appears here once you open a mirrored mailbox.\n\nUntil then, try the themes, the search box, and Compose.", true),
                    m("Grace Hopper", "grace@example.org", "Notes from Tuesday", "Nov 18", "Wed, 18 Nov 2026, 08:02 UTC",
                      "Thanks for joining. Here are the notes we agreed on:\n\n1. Keep the core small.\n2. Keep the data local.\n3. Keep the themes optional.", true),
                    m("Bridge Status", "status@example.org", "Your inbox, on your device", "Nov 17", "Tue, 17 Nov 2026, 17:40 UTC",
                      "A full copy of your mail lives locally, so a provider's decision cannot erase it.", false),
                    m("Linus T.", "linus@example.org", "Re: build times", "Nov 16", "Mon, 16 Nov 2026, 11:25 UTC",
                      "Release builds with link-time optimization take longer, but the binary is smaller and faster. Worth it.", false),
                    m("Margaret H.", "margaret@example.org", "Weekend plans", "Nov 14", "Sat, 14 Nov 2026, 19:03 UTC",
                      "Are we still on for Saturday? Let me know and I will bring the maps.", false),
                ]),
                folder("Sent", vec![m("You", "you@proton.me", "Re: build times", "Nov 16", "Mon, 16 Nov 2026, 11:31 UTC", "Agreed. Shipping it that way.", false)]),
                folder("Archive", vec![]),
            ],
        },
        AccountView {
            id: 0,
            label: "Gmail".into(),
            address: "you@gmail.com".into(),
            delivered_by: "Google (Gmail IMAP/SMTP)".into(),
            kind: "gmail".into(),
            folders: vec![
                folder("INBOX", vec![
                    m("Weekly Digest", "news@example.com", "Five things worth reading", "Nov 18", "Wed, 18 Nov 2026, 06:00 UTC",
                      "Remote images are blocked by default, so tracking pixels in newsletters like this one never load.", true),
                    m("Ticket Desk", "tickets@example.com", "Your ticket was updated", "Nov 15", "Sun, 15 Nov 2026, 14:12 UTC",
                      "Your request has been marked as resolved. Reply to this message to reopen it.", false),
                ]),
                folder("Sent", vec![]),
                folder("Archive", vec![]),
            ],
        },
    ]
}
