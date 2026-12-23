//! SMTP sending for Sidequest Mail. It sends exactly the bytes the core's strict composer built,
//! and checks sign-in details without sending anything.
#![forbid(unsafe_code)]

use lettre::Address;
use lettre::Transport;
use lettre::address::Envelope;
use lettre::transport::smtp::SmtpTransport;
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{Tls, TlsParametersBuilder};
use std::fmt;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// TLS from the first byte (Gmail, port 465).
    ImplicitTls,
    /// Plain connection upgraded with STARTTLS (port 587, and Proton Mail Bridge's 1025).
    StartTls,
    /// No encryption. Refused unless the server is on this computer; meant for tests.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    System,
    /// For Proton Mail Bridge's self-signed certificate. Accepted only for this computer.
    LoopbackSelfSigned,
}

#[derive(Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub security: Security,
    pub trust: Trust,
}

// The password is wiped from memory when the settings are dropped.
impl Drop for Config {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.password);
    }
}

// Never print the password.
impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config").field("host", &self.host).field("port", &self.port).field("username", &self.username).field("password", &"<hidden>").field("security", &self.security).field("trust", &self.trust).finish()
    }
}

#[derive(Debug)]
pub struct SmtpError(pub String);

impl fmt::Display for SmtpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SmtpError {}

fn err(e: impl fmt::Display) -> SmtpError {
    SmtpError(e.to_string())
}

fn is_loopback(host: &str) -> bool {
    host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

impl Config {
    /// Proton Mail Bridge on this computer (use the username and password Bridge shows).
    pub fn proton_bridge(username: impl Into<String>, password: impl Into<String>) -> Self {
        Config { host: "127.0.0.1".into(), port: 1025, username: username.into(), password: password.into(), security: Security::StartTls, trust: Trust::LoopbackSelfSigned }
    }

    /// Gmail with an app password.
    pub fn gmail_app_password(address: impl Into<String>, app_password: impl Into<String>) -> Self {
        Config { host: "smtp.gmail.com".into(), port: 465, username: address.into(), password: app_password.into(), security: Security::ImplicitTls, trust: Trust::System }
    }
}

fn transport(cfg: &Config) -> Result<SmtpTransport, SmtpError> {
    if cfg.trust == Trust::LoopbackSelfSigned && !is_loopback(&cfg.host) {
        return Err(err(format!("refusing to skip certificate checks for non-local host {:?}", cfg.host)));
    }
    if cfg.security == Security::None && !is_loopback(&cfg.host) {
        return Err(err(format!("refusing to send unencrypted to non-local host {:?}", cfg.host)));
    }
    let tls = match cfg.security {
        Security::None => Tls::None,
        sec => {
            // TLS 1.2 or newer only: no fallback to the broken old versions.
            let mut b = TlsParametersBuilder::new(cfg.host.clone()).set_min_tls_version(lettre::transport::smtp::client::TlsVersion::Tlsv12);
            if cfg.trust == Trust::LoopbackSelfSigned {
                b = b.dangerous_accept_invalid_certs(true).dangerous_accept_invalid_hostnames(true);
            }
            let params = b.build_native().map_err(err)?;
            if sec == Security::ImplicitTls { Tls::Wrapper(params) } else { Tls::Required(params) }
        }
    };
    Ok(SmtpTransport::builder_dangerous(cfg.host.as_str())
        .port(cfg.port)
        .tls(tls)
        .credentials(Credentials::new(cfg.username.clone(), cfg.password.clone()))
        .authentication(vec![Mechanism::Plain, Mechanism::Login])
        .timeout(Some(Duration::from_secs(30)))
        .build())
}

/// Connect and sign in, sending nothing. Used by "Test connection" when adding an account.
pub fn check_login(cfg: &Config) -> Result<(), SmtpError> {
    match transport(cfg)?.test_connection() {
        Ok(true) => Ok(()),
        Ok(false) => Err(err("the server did not answer")),
        Err(e) => Err(err(format!("sign-in failed: {e}"))),
    }
}

/// Send one finished message. `raw` is what `garden_core::compose::build` produced; `to` are the
/// recipient addresses. Nothing is changed or added to the message.
pub fn send_raw(cfg: &Config, from: &str, to: &[String], raw: &[u8]) -> Result<(), SmtpError> {
    let from: Address = from.parse().map_err(|_| err(format!("{from:?} is not a valid sender address")))?;
    let rcpts = to.iter().map(|a| a.parse::<Address>().map_err(|_| err(format!("{a:?} is not a valid address")))).collect::<Result<Vec<_>, _>>()?;
    let envelope = Envelope::new(Some(from), rcpts).map_err(err)?;
    transport(cfg)?.send_raw(&envelope, raw).map_err(|e| err(format!("send failed: {e}")))?;
    Ok(())
}

/// The recipients of a comma-separated To line.
pub fn recipients(to: &str) -> Vec<String> {
    to.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;

    /// A tiny SMTP server for one connection. Accepts AUTH PLAIN/LOGIN with `pass`, records the
    /// envelope and the message, and sends them back over the channel.
    struct Got {
        mail_from: String,
        rcpt: Vec<String>,
        data: String,
        authed: bool,
    }

    fn fake_server(pass: &'static str) -> (u16, mpsc::Receiver<Got>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            serve(s, pass, tx);
        });
        (port, rx)
    }

    fn b64_decode(s: &str) -> Vec<u8> {
        let mut out = Vec::new();
        let (mut acc, mut bits) = (0u32, 0);
        for c in s.bytes().filter(|c| *c != b'=') {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                _ => 63,
            };
            acc = (acc << 6) | u32::from(v);
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
            }
        }
        out
    }

    fn serve(s: TcpStream, pass: &str, tx: mpsc::Sender<Got>) {
        let mut w = s.try_clone().unwrap();
        let mut r = BufReader::new(s);
        let mut got = Got { mail_from: String::new(), rcpt: vec![], data: String::new(), authed: false };
        let say = |w: &mut TcpStream, t: &str| w.write_all(format!("{t}\r\n").as_bytes()).unwrap();
        say(&mut w, "220 fake ESMTP");
        let mut line = String::new();
        loop {
            line.clear();
            if r.read_line(&mut line).unwrap() == 0 {
                break;
            }
            let cmd = line.trim_end().to_string();
            let up = cmd.to_ascii_uppercase();
            if up.starts_with("EHLO") {
                say(&mut w, "250-fake");
                say(&mut w, "250 AUTH PLAIN LOGIN");
            } else if up.starts_with("AUTH PLAIN") {
                let blob = b64_decode(cmd.split_whitespace().nth(2).unwrap_or(""));
                let ok = blob.ends_with(pass.as_bytes());
                got.authed = ok;
                say(&mut w, if ok { "235 ok" } else { "535 5.7.8 bad credentials" });
            } else if up.starts_with("MAIL FROM:") {
                got.mail_from = cmd[10..].trim().to_string();
                say(&mut w, "250 ok");
            } else if up.starts_with("RCPT TO:") {
                got.rcpt.push(cmd[8..].trim().to_string());
                say(&mut w, "250 ok");
            } else if up == "DATA" {
                say(&mut w, "354 go");
                loop {
                    line.clear();
                    r.read_line(&mut line).unwrap();
                    if line == ".\r\n" {
                        break;
                    }
                    got.data.push_str(&line);
                }
                say(&mut w, "250 queued");
            } else if up == "NOOP" || up.starts_with("RSET") {
                say(&mut w, "250 ok");
            } else if up == "QUIT" {
                say(&mut w, "221 bye");
                break;
            } else {
                say(&mut w, "502 no");
            }
        }
        let _ = tx.send(got);
    }

    fn cfg(port: u16, pass: &str) -> Config {
        Config { host: "127.0.0.1".into(), port, username: "ada@example.org".into(), password: pass.into(), security: Security::None, trust: Trust::System }
    }

    #[test]
    fn sends_the_exact_message_with_the_right_envelope() {
        let (port, rx) = fake_server("app-pass");
        let raw = b"From: ada@example.org\r\nTo: bob@example.org\r\nSubject: hi\r\n\r\nhello\r\n";
        send_raw(&cfg(port, "app-pass"), "ada@example.org", &["bob@example.org".into(), "cy@example.org".into()], raw).unwrap();
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(got.authed);
        assert!(got.mail_from.contains("ada@example.org"));
        assert_eq!(got.rcpt.len(), 2);
        assert!(got.data.contains("Subject: hi") && got.data.contains("hello"), "{:?}", got.data);
    }

    #[test]
    fn a_wrong_password_is_reported_and_nothing_is_sent() {
        let (port, rx) = fake_server("right");
        let e = send_raw(&cfg(port, "wrong"), "ada@example.org", &["bob@example.org".into()], b"x").unwrap_err();
        assert!(e.0.contains("send failed"), "{e}");
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(got.data.is_empty() && got.rcpt.is_empty());
    }

    #[test]
    fn check_login_signs_in_without_sending() {
        let (port, rx) = fake_server("ok-pass");
        check_login(&cfg(port, "ok-pass")).unwrap();
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(got.authed && got.data.is_empty() && got.rcpt.is_empty());
        let (port, _rx) = fake_server("ok-pass");
        assert!(check_login(&cfg(port, "nope")).is_err());
    }

    #[test]
    fn unsafe_settings_are_refused_for_remote_hosts() {
        let mut c = Config::gmail_app_password("a@example.org", "x");
        c.trust = Trust::LoopbackSelfSigned;
        assert!(check_login(&c).unwrap_err().0.contains("non-local"));
        let mut c = Config::gmail_app_password("a@example.org", "x");
        c.security = Security::None;
        assert!(check_login(&c).unwrap_err().0.contains("unencrypted"));
    }

    #[test]
    fn bad_addresses_never_reach_the_network() {
        let c = cfg(1, "x");
        assert!(send_raw(&c, "not an address", &["b@example.org".into()], b"x").is_err());
        assert!(send_raw(&c, "a@example.org", &["b@example.org\r\nRCPT TO:<evil@example.org>".into()], b"x").is_err());
        assert!(send_raw(&c, "a@example.org", &[], b"x").is_err());
    }

    #[test]
    fn debug_never_shows_the_password() {
        assert!(!format!("{:?}", Config::proton_bridge("u", "hunter2-secret")).contains("hunter2-secret"));
    }

    #[test]
    fn defaults_match_the_providers() {
        let p = Config::proton_bridge("u", "p");
        assert_eq!((p.host.as_str(), p.port, p.security, p.trust), ("127.0.0.1", 1025, Security::StartTls, Trust::LoopbackSelfSigned));
        let g = Config::gmail_app_password("a@gmail.com", "p");
        assert_eq!((g.host.as_str(), g.port, g.security), ("smtp.gmail.com", 465, Security::ImplicitTls));
    }

    #[test]
    fn recipients_split_on_commas() {
        assert_eq!(recipients(" a@x.org, b@x.org ,,"), vec!["a@x.org", "b@x.org"]);
    }
}
