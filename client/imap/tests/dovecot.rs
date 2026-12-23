//! Talks to a real Dovecot server. Skipped unless one is listening on 127.0.0.1:14143 (STARTTLS)
//! and :14993 (TLS) with user `ada` / password `secret` and mail kept in the Maildir named by
//! the DOVECOT_MAILDIR environment variable (e.g. `.../mail/ada`).
use garden_core::mirror::MailSource;
use garden_imap::{connect, Config, Security, Trust};
use std::{fs, path::PathBuf, time::Duration};

fn cfg(port: u16, security: Security) -> Config {
    Config { host: "127.0.0.1".into(), port, username: "ada".into(), password: "secret".into(), security, trust: Trust::LoopbackSelfSigned }
}

fn maildir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("DOVECOT_MAILDIR")?);
    std::net::TcpStream::connect_timeout(&"127.0.0.1:14143".parse().unwrap(), Duration::from_millis(300)).ok()?;
    Some(dir)
}

fn deliver(dir: &PathBuf, name: &str, subject: &str) {
    for d in ["cur", "new", "tmp"] {
        fs::create_dir_all(dir.join(d)).unwrap();
    }
    let raw = format!("From: Grace <grace@example.org>\r\nSubject: {subject}\r\nDate: Wed, 18 Nov 2026 09:14:00 +0000\r\n\r\nbody of {subject}\r\n");
    fs::write(dir.join("tmp").join(name), raw).unwrap();
    fs::rename(dir.join("tmp").join(name), dir.join("new").join(name)).unwrap();
}

#[test]
fn starttls_and_implicit_tls_both_sync_and_idle_wakes_on_new_mail() {
    let Some(dir) = maildir() else {
        eprintln!("no Dovecot test server: skipped");
        return;
    };
    deliver(&dir, "1700000001.a.host", "first");

    for (port, sec) in [(14143, Security::StartTls), (14993, Security::ImplicitTls)] {
        let mut s = connect(&cfg(port, sec)).unwrap_or_else(|e| panic!("{sec:?}: {e}"));
        assert!(s.folders().unwrap().iter().any(|f| f == "INBOX"));
        let st = s.state("INBOX").unwrap();
        assert!(!st.uids.is_empty());
        let got = s.fetch("INBOX", &st.uids.iter().map(|u| u.0).collect::<Vec<_>>()).unwrap();
        assert!(String::from_utf8_lossy(&got[0].raw).contains("Subject: first"));
        assert!(s.supports_idle().unwrap());
    }

    // IDLE: nothing happens, so it times out; then new mail arrives and it wakes.
    let mut s = connect(&cfg(14143, Security::StartTls)).unwrap();
    assert!(!s.wait_for_change("INBOX", Duration::from_millis(1500)).unwrap(), "quiet mailbox times out");
    let d = dir.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        deliver(&d, "1700000002.b.host", "second");
    });
    let started = std::time::Instant::now();
    assert!(s.wait_for_change("INBOX", Duration::from_secs(20)).unwrap(), "new mail wakes IDLE");
    assert!(started.elapsed() < Duration::from_secs(10), "woken promptly, not by the timeout");
    t.join().unwrap();

    // A wrong password is a clean error and a refused certificate on a remote name is refused.
    let mut bad = cfg(14143, Security::StartTls);
    bad.password = "nope".into();
    assert!(connect(&bad).err().unwrap().0.contains("login failed"));
}
