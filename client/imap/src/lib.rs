//! IMAP transport for `garden_core::mirror`.
//!
//! Read-only by construction: folders are opened with EXAMINE and bodies fetched with BODY.PEEK,
//! so syncing never changes anything on the server (no \Seen flags set, nothing moved or deleted).
#![forbid(unsafe_code)]
use garden_core::mirror::{Fetched, FolderState, MailSource};
use imap::types::Flag;
use native_tls::TlsConnector;
use std::fmt;
use std::io::{Read, Write};
use std::net::TcpStream;

#[derive(Debug)]
pub struct ImapError(pub String);

impl fmt::Display for ImapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ImapError {}

impl From<imap::Error> for ImapError {
    fn from(e: imap::Error) -> Self {
        ImapError(e.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    /// TLS from the first byte (usually port 993).
    ImplicitTls,
    /// Plain connection upgraded with STARTTLS (usually port 143, and Proton Mail Bridge's 1143).
    StartTls,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    /// Normal certificate validation against the system's trusted roots.
    System,
    /// For Proton Mail Bridge, whose certificate is self-signed. Certificate checks are skipped,
    /// but only when the host is this machine (loopback); any other host is refused.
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
        f.debug_struct("Config")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &"<hidden>")
            .field("security", &self.security)
            .field("trust", &self.trust)
            .finish()
    }
}

impl Config {
    /// Proton Mail Bridge on this device. Use the username and password that Bridge shows for
    /// the account, which are not your Proton password.
    pub fn proton_bridge(username: impl Into<String>, password: impl Into<String>) -> Self {
        Config { host: "127.0.0.1".into(), port: 1143, username: username.into(), password: password.into(), security: Security::StartTls, trust: Trust::LoopbackSelfSigned }
    }

    /// Gmail over IMAP with an app password (needs 2-step verification on the Google account).
    pub fn gmail_app_password(address: impl Into<String>, app_password: impl Into<String>) -> Self {
        Config { host: "imap.gmail.com".into(), port: 993, username: address.into(), password: app_password.into(), security: Security::ImplicitTls, trust: Trust::System }
    }
}

pub fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

pub struct ImapSource<T: Read + Write> {
    session: imap::Session<T>,
}

pub fn connect(cfg: &Config) -> Result<ImapSource<native_tls::TlsStream<TcpStream>>, ImapError> {
    let mut builder = TlsConnector::builder();
    // TLS 1.2 or newer only: no fallback to the broken old versions.
    builder.min_protocol_version(Some(native_tls::Protocol::Tlsv12));
    if cfg.trust == Trust::LoopbackSelfSigned {
        if !is_loopback(&cfg.host) {
            return Err(ImapError(format!("refusing to skip certificate checks for non-local host {:?}", cfg.host)));
        }
        builder.danger_accept_invalid_certs(true).danger_accept_invalid_hostnames(true);
    }
    let tls = builder.build().map_err(|e| ImapError(e.to_string()))?;
    let addr = (cfg.host.as_str(), cfg.port);
    let client = match cfg.security {
        Security::ImplicitTls => imap::connect(addr, cfg.host.as_str(), &tls)?,
        Security::StartTls => imap::connect_starttls(addr, cfg.host.as_str(), &tls)?,
    };
    let session = client.login(&cfg.username, &cfg.password).map_err(|(e, _)| ImapError(format!("login failed: {e}")))?;
    Ok(ImapSource { session })
}

/// Connect and sign in, reading nothing. Used by "Test connection" when adding an account.
pub fn check_login(cfg: &Config) -> Result<(), ImapError> {
    let mut source = connect(cfg)?;
    let _ = source.session.logout();
    Ok(())
}

fn uid_set(uids: &[u32]) -> String {
    uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

impl<T: Read + Write> MailSource for ImapSource<T> {
    type Error = ImapError;

    fn folders(&mut self) -> Result<Vec<String>, ImapError> {
        let names = self.session.list(Some(""), Some("*"))?;
        Ok(names
            .iter()
            .filter(|n| !n.attributes().iter().any(|a| matches!(a, imap::types::NameAttribute::NoSelect)))
            .map(|n| n.name().to_string())
            .collect())
    }

    fn state(&mut self, folder: &str) -> Result<FolderState, ImapError> {
        // EXAMINE opens the folder read-only.
        let mbox = self.session.examine(folder)?;
        let uidvalidity = mbox.uid_validity.ok_or_else(|| ImapError(format!("server gave no UIDVALIDITY for {folder:?}")))?;
        if mbox.exists == 0 {
            return Ok(FolderState { uidvalidity, uids: vec![] });
        }
        let fetched = self.session.uid_fetch("1:*", "(UID FLAGS)")?;
        let uids = fetched.iter().filter_map(|f| f.uid.map(|u| (u, f.flags().iter().any(|fl| matches!(fl, Flag::Seen))))).collect();
        Ok(FolderState { uidvalidity, uids })
    }

    fn fetch(&mut self, folder: &str, uids: &[u32]) -> Result<Vec<Fetched>, ImapError> {
        if uids.is_empty() {
            return Ok(vec![]);
        }
        self.session.examine(folder)?;
        // BODY.PEEK[] fetches the whole raw message without marking it read.
        let fetched = self.session.uid_fetch(uid_set(uids), "(UID FLAGS BODY.PEEK[])")?;
        Ok(fetched
            .iter()
            .filter_map(|f| {
                Some(Fetched { uid: f.uid?, raw: f.body()?.to_vec(), seen: f.flags().iter().any(|fl| matches!(fl, Flag::Seen)) })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_config_is_loopback_starttls() {
        let c = Config::proton_bridge("u", "p");
        assert!(is_loopback(&c.host));
        assert_eq!((c.port, c.security, c.trust), (1143, Security::StartTls, Trust::LoopbackSelfSigned));
    }

    #[test]
    fn debug_never_shows_password() {
        let c = Config::proton_bridge("u", "hunter2-secret");
        assert!(!format!("{c:?}").contains("hunter2-secret"));
    }

    #[test]
    fn self_signed_trust_is_refused_for_remote_hosts() {
        let mut c = Config::gmail_app_password("a@gmail.com", "x");
        c.trust = Trust::LoopbackSelfSigned;
        let err = connect(&c).err().expect("must refuse");
        assert!(err.0.contains("non-local"), "{err}");
    }

    #[test]
    fn uid_set_formats() {
        assert_eq!(uid_set(&[1, 5, 9]), "1,5,9");
    }
}
