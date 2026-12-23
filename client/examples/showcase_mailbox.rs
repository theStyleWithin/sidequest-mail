//! Builds a mailbox full of invented mail (nobody real, nothing sent anywhere) for taking
//! screenshots: `cargo run -p garden_core --example showcase_mailbox -- <dir>`, then start the app with
//! `GARDEN_DB=<dir>/mail.db`. Uses a key file, so there is no passphrase to type.
use garden_core::store;

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("usage: showcase_mailbox <dir>"));
    std::fs::create_dir_all(&dir).unwrap();
    let c = store::open_keyfile(dir.join("mail.db")).unwrap();
    let acct = "INSERT INTO accounts(label,address,provider,imap_host,smtp_host,kind) VALUES(?1,?2,?3,'h','h',?4)";
    c.execute(acct, ["Proton", "player1@proton.me", "Proton Mail, through Proton Mail Bridge on this computer", "proton"]).unwrap();
    c.execute(acct, ["Gmail", "player1@gmail.com", "Gmail", "gmail"]).unwrap();
    for a in [1, 2] {
        c.execute("INSERT INTO folders(account_id,name) VALUES(?1,'INBOX'),(?1,'Sent'),(?1,'Archive')", [a]).unwrap();
    }
    let ins = "INSERT INTO messages(folder_id,uid,subject,from_addr,date_ts,seen,preview,raw_mime) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)";
    let day = 86_400i64;
    let t0 = 1_794_993_240i64; // Wed, 18 Nov 2026, 09:14 UTC
    let msgs: Vec<(i64, i64, &str, &str, i64, i64, &str, String)> = vec![
        (1, 1, "Your account has been suspended", "PayPal Security <help7781@gmail.com>", t0, 0,
         "Verify your account within 24 hours or it will be closed.",
         "From: PayPal Security <help7781@gmail.com>\r\nTo: player1@proton.me\r\nSubject: Your account has been suspended\r\nDate: Wed, 18 Nov 2026 09:14:00 +0000\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Dear customer,</p><p>Unusual activity was detected. Your account has been suspended. Verify your account within 24 hours or it will be permanently closed.</p><p><a href=\"https://paypal-secure-login.example.net/verify?id=7781\">https://www.paypal.com/signin</a></p><p>Call support: 1-888-555-0143</p>".into()),
        (1, 2, "Raid night is Friday, you in?", "Ada Lovelace <ada@example.org>", t0 - 3_600, 0,
         "We have a full roster if you can make 8pm. Bring snacks.",
         "From: Ada Lovelace <ada@example.org>\r\nTo: player1@proton.me\r\nSubject: Raid night is Friday, you in?\r\nDate: Wed, 18 Nov 2026 08:14:00 +0000\r\n\r\nHey!\r\n\r\nWe have a full roster if you can make 8pm. Bring snacks.\r\nThe healer says she is finally done with exams, so no excuses.\r\n\r\n- Ada\r\n".into()),
        (1, 3, "Your morning read", "Daily Brief <news@dailybrief.example>", t0 - 5 * 3_600, 1,
         "Good morning! Three stories today. Sponsored: get 70% off...",
         "From: Daily Brief <news@dailybrief.example>\r\nTo: player1@proton.me\r\nSubject: Your morning read\r\nDate: Wed, 18 Nov 2026 04:14:00 +0000\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<h2>Good morning!</h2><p>Three stories today.</p><ul><li>A new indie hit tops the charts</li><li>Why backups matter</li><li>Ten keyboard shortcuts you forgot</li></ul><div class=\"sponsored-content\"><p>Sponsored: get 70% off a thing you do not need.</p><a href=\"https://ads.doubleclick.net/click?x=1\">Buy now</a></div><p><a href=\"https://dailybrief.example/read?utm_source=email&utm_campaign=morning&fbclid=abc123\">Read the full issue</a></p><img src=\"https://track.dailybrief.example/open.gif?u=42\" width=\"1\" height=\"1\">".into()),
        (1, 4, "Receipt for your payment", "PayPal <service@paypal.com>", t0 - day, 0,
         "You sent $12.00 to Grace Hopper.",
         "Authentication-Results: mx.proton.me; spf=pass smtp.mailfrom=paypal.com; dkim=pass header.d=paypal.com; dmarc=pass header.from=paypal.com\r\nFrom: PayPal <service@paypal.com>\r\nTo: player1@proton.me\r\nSubject: Receipt for your payment\r\nDate: Tue, 17 Nov 2026 09:14:00 +0000\r\n\r\nYou sent $12.00 to Grace Hopper.\r\nThanks for using PayPal.\r\n".into()),
        (1, 5, "Notes from Tuesday", "Grace Hopper <grace@example.org>", t0 - 2 * day, 1,
         "Thanks for joining. Here are the notes we agreed on.",
         "From: Grace Hopper <grace@example.org>\r\nTo: player1@proton.me\r\nSubject: Notes from Tuesday\r\nDate: Mon, 16 Nov 2026 09:14:00 +0000\r\n\r\nThanks for joining. Here are the notes we agreed on:\r\n\r\n1. Ship the small thing first.\r\n2. Keep the backups boring.\r\n".into()),
        (4, 1, "Your weekly summary", "Steam <noreply@steampowered.com>", t0 - 6 * 3_600, 0,
         "Three games on your wishlist are on sale.",
         "Authentication-Results: mx.google.com; spf=pass smtp.mailfrom=steampowered.com; dkim=pass header.d=steampowered.com; dmarc=pass header.from=steampowered.com\r\nFrom: Steam <noreply@steampowered.com>\r\nTo: player1@gmail.com\r\nSubject: Your weekly summary\r\nDate: Wed, 18 Nov 2026 03:14:00 +0000\r\n\r\nThree games on your wishlist are on sale.\r\n".into()),
        (4, 2, "Weekend plans", "Margaret H. <margaret@example.org>", t0 - 4 * day, 1,
         "Are we still on for Saturday? Let me know.",
         "From: Margaret H. <margaret@example.org>\r\nTo: player1@gmail.com\r\nSubject: Weekend plans\r\nDate: Sat, 14 Nov 2026 09:14:00 +0000\r\n\r\nAre we still on for Saturday? Let me know and I will book the table.\r\n".into()),
    ];
    for (f, uid, subject, from, ts, seen, preview, raw) in msgs {
        c.execute(ins, garden_core::rusqlite::params![f, uid, subject, from, ts, seen, preview, raw.as_bytes()]).unwrap();
    }
    println!("wrote {}", dir.join("mail.db").display());
}
