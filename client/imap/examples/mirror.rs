//! Mirror one account into a local SQLite file and print what changed.
//!
//!   GARDEN_USER=... GARDEN_PASS=... GARDEN_DB_PASSPHRASE=... cargo run -p garden_imap --example mirror -- mail.db
//!
//! A mailbox created without a passphrase needs no GARDEN_DB_PASSPHRASE. If you set a storage limit in
//! the app's Settings, it is respected here; with no limit (the default) everything is downloaded.
//!
//! GARDEN_PROVIDER=gmail uses imap.gmail.com with an app password; the default is Proton Mail
//! Bridge on 127.0.0.1:1143. GARDEN_HOST / GARDEN_PORT override the server (development only:
//! the real app will keep credentials in the OS keyring, not in environment variables).
use garden_core::{limits, mirror, prefs, rusqlite, store};
use garden_imap::{Config, connect};

fn need(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| {
        eprintln!("set {k}");
        std::process::exit(2)
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (user, pass) = (need("GARDEN_USER"), need("GARDEN_PASS"));
    let gmail = std::env::var("GARDEN_PROVIDER").as_deref() == Ok("gmail");
    let mut cfg = if gmail { Config::gmail_app_password(&user, pass) } else { Config::proton_bridge(&user, pass) };
    if let Ok(h) = std::env::var("GARDEN_HOST") {
        cfg.host = h;
    }
    if let Ok(p) = std::env::var("GARDEN_PORT") {
        cfg.port = p.parse()?;
    }
    let path = std::env::args().nth(1).unwrap_or_else(|| "mirror.db".into());
    // Mail is always stored encrypted. The passphrase protects the file at rest.
    let mut conn = match store::protection_of(&path) {
        Some(store::Protection::KeyFile) => store::open_keyfile(&path)?,
        None if std::env::var_os("GARDEN_DB_PASSPHRASE").is_none() => store::open_keyfile(&path)?,
        _ => store::open_encrypted(&path, &need("GARDEN_DB_PASSPHRASE"))?,
    };
    let provider = if gmail { "Google (Gmail IMAP)" } else { "Proton Mail, through Proton Mail Bridge" };
    conn.execute(
        "INSERT OR IGNORE INTO accounts(label, address, provider, imap_host, smtp_host) VALUES (?1, ?2, ?3, ?4, ?4)",
        rusqlite::params![if gmail { "Gmail" } else { "Proton" }, user, provider, cfg.host],
    )?;
    let account_id: i64 = conn.query_row("SELECT id FROM accounts WHERE address = ?1", [&user], |r| r.get(0))?;
    let mut src = connect(&cfg)?;
    // The person's own storage limit, if they set one (settings sit beside the mailbox). None = unlimited.
    let mut prefs_file = std::ffi::OsString::from(&path);
    prefs_file.push(".prefs.json");
    let p = prefs::load(std::path::Path::new(&prefs_file));
    let dir = std::path::Path::new(&path).parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let lim = limits::Limits::new(dir, p.storage_cap_mb, p.keep_free_mb);
    let report = mirror::sync_account_limited(&mut conn, account_id, &mut src, lim.as_ref())?;
    println!("{report:?}");
    if let Some(b) = report.blocked {
        println!("{b} ({} messages are waiting at your provider.)", report.deferred);
    }
    Ok(())
}
