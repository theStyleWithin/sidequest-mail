//! IMAP transport for `garden_core::mirror`.
//!
//! Read-only by construction: folders are opened with EXAMINE and bodies fetched with BODY.PEEK,
//! so syncing never changes anything on the server (no \Seen flags set, nothing moved or deleted).
#![forbid(unsafe_code)]
use garden_core::draftsync::DraftRemote;
use garden_core::mirror::{Fetched, FolderState, MailSource};
use imap::extensions::idle::{SetReadTimeout, WaitOutcome};
use imap::types::Flag;
use imap_proto::NameAttribute;
use native_tls::TlsConnector;
use std::fmt;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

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

/// The TLS stream, wrapped so IDLE can set a read timeout on it.
pub struct Tls(native_tls::TlsStream<TcpStream>);

impl Read for Tls {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}
impl Write for Tls {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}
impl SetReadTimeout for Tls {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> imap::Result<()> {
        self.0.get_ref().set_read_timeout(timeout).map_err(imap::Error::Io)
    }
}

pub struct ImapSource<T: Read + Write> {
    session: imap::Session<T>,
}

/// How long to wait on the network before giving up on a connect or a silent server.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

pub fn connect(cfg: &Config) -> Result<ImapSource<Tls>, ImapError> {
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
    let tcp = {
        use std::net::ToSocketAddrs;
        let addrs: Vec<_> = (cfg.host.as_str(), cfg.port).to_socket_addrs().map_err(|e| ImapError(format!("could not find {}: {e}", cfg.host)))?.collect();
        let mut last = None;
        let mut found = None;
        for a in addrs {
            match TcpStream::connect_timeout(&a, CONNECT_TIMEOUT) {
                Ok(s) => {
                    found = Some(s);
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        found.ok_or_else(|| ImapError(last.map_or_else(|| "no address found".to_string(), |e| e.to_string())))?
    };
    let secure = |tcp: TcpStream| tls.connect(cfg.host.as_str(), tcp).map(Tls).map_err(|e| ImapError(format!("secure connection failed: {e}")));
    let client = match cfg.security {
        Security::ImplicitTls => {
            let mut c = imap::Client::new(secure(tcp)?);
            c.read_greeting()?;
            ImapClient::Tls(c)
        }
        Security::StartTls => {
            let mut c = imap::Client::new(tcp);
            c.read_greeting()?;
            let caps = c.capabilities()?;
            if !caps.has_str("STARTTLS") {
                return Err(ImapError("the server does not offer STARTTLS, so the connection would not be encrypted".into()));
            }
            let mut tcp = c.into_inner()?;
            starttls(&mut tcp)?;
            let mut c = imap::Client::new(secure(tcp)?);
            c.greeting_read = true; // the greeting came before STARTTLS
            ImapClient::Tls(c)
        }
    };
    let ImapClient::Tls(client) = client;
    let session = client.login(&cfg.username, &cfg.password).map_err(|(e, _)| ImapError(format!("login failed: {e}")))?;
    let mut session = session;
    // Say who we are (RFC 2971 ID): name and version only, nothing about this computer or person.
    // Optional: servers that don't know the command just ignore it.
    if session.capabilities().is_ok_and(|c| c.has_str("ID")) {
        let _ = session.run_command_and_check_ok(concat!("ID (\"name\" \"Sidequest Mail\" \"version\" \"", env!("CARGO_PKG_VERSION"), "\")"));
    }
    Ok(ImapSource { session })
}

/// Ask the server to switch this connection to TLS (RFC 3501 STARTTLS), and wait for its OK.
fn starttls(tcp: &mut TcpStream) -> Result<(), ImapError> {
    tcp.set_read_timeout(Some(CONNECT_TIMEOUT)).map_err(|e| ImapError(e.to_string()))?;
    tcp.write_all(b"sq1 STARTTLS\r\n").map_err(|e| ImapError(e.to_string()))?;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    for _ in 0..8192 {
        if tcp.read(&mut byte).map_err(|e| ImapError(format!("no answer to STARTTLS: {e}")))? == 0 {
            return Err(ImapError("the server closed the connection during STARTTLS".into()));
        }
        if byte[0] != b'\n' {
            line.push(byte[0]);
            continue;
        }
        let text = String::from_utf8_lossy(&line).trim().to_string();
        line.clear();
        if let Some(rest) = text.strip_prefix("sq1 ") {
            tcp.set_read_timeout(None).map_err(|e| ImapError(e.to_string()))?;
            return if rest.to_ascii_uppercase().starts_with("OK") { Ok(()) } else { Err(ImapError(format!("the server refused STARTTLS: {rest}"))) };
        }
    }
    Err(ImapError("the server's STARTTLS answer was too long".into()))
}

enum ImapClient {
    Tls(imap::Client<Tls>),
}

impl ImapSource<Tls> {
    /// Wait on the server until something changes in `folder` (IDLE), or `timeout` passes.
    /// True if the server reported a change. Read-only: the folder is opened with EXAMINE.
    pub fn wait_for_change(&mut self, folder: &str, timeout: Duration) -> Result<bool, ImapError> {
        self.session.examine(folder)?;
        let mut idle = self.session.idle();
        idle.timeout(timeout).keepalive(false);
        Ok(idle.wait_while(imap::extensions::idle::stop_on_any)? == WaitOutcome::MailboxChanged)
    }

    /// Does the server support IDLE?
    pub fn supports_idle(&mut self) -> Result<bool, ImapError> {
        Ok(self.session.capabilities()?.has_str("IDLE"))
    }
}

/// Connect and sign in, reading nothing. Used by "Test connection" when adding an account.
pub fn check_login(cfg: &Config) -> Result<(), ImapError> {
    let mut source = connect(cfg)?;
    let _ = source.session.logout();
    Ok(())
}

/// Messages larger than this are skipped (left on the server) instead of downloaded.
pub const MAX_MESSAGE_BYTES: u32 = 100 * 1024 * 1024;

fn uid_set(uids: &[u32]) -> String {
    uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

impl<T: Read + Write> MailSource for ImapSource<T> {
    type Error = ImapError;

    fn folders(&mut self) -> Result<Vec<String>, ImapError> {
        let names = self.session.list(Some(""), Some("*"))?;
        Ok(names
            .iter()
            .filter(|n| !n.attributes().iter().any(|a| matches!(a, NameAttribute::NoSelect)))
            // Drafts are handled by draft syncing, not mirrored as ordinary mail.
            .filter(|n| !n.attributes().iter().any(|a| matches!(a, NameAttribute::Drafts)))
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
        // Ask for sizes first, so a hostile or broken server can't make us pull gigabytes into memory.
        // No real mailbox message is anywhere near this (Gmail's own limit is 50 MB).
        let sizes = self.session.uid_fetch(uid_set(uids), "(UID RFC822.SIZE)")?;
        let too_big: std::collections::HashSet<u32> = sizes.iter().filter(|f| f.size.is_some_and(|n| n > MAX_MESSAGE_BYTES)).filter_map(|f| f.uid).collect();
        let wanted: Vec<u32> = uids.iter().copied().filter(|u| !too_big.contains(u)).collect();
        if wanted.is_empty() {
            return Ok(vec![]);
        }
        // BODY.PEEK[] fetches the whole raw message without marking it read.
        let fetched = self.session.uid_fetch(uid_set(&wanted), "(UID FLAGS BODY.PEEK[])")?;
        Ok(fetched
            .iter()
            .filter_map(|f| {
                Some(Fetched { uid: f.uid?, raw: f.body()?.to_vec(), seen: f.flags().iter().any(|fl| matches!(fl, Flag::Seen)) })
            })
            .collect())
    }
}

impl<T: Read + Write> DraftRemote for ImapSource<T> {
    type Error = ImapError;

    /// The folder the server marks as Drafts (special-use), else a folder that is plainly called Drafts.
    fn drafts_folder(&mut self) -> Result<Option<String>, ImapError> {
        let names = self.session.list(Some(""), Some("*"))?;
        let usable = |n: &&imap::types::Name| !n.attributes().iter().any(|a| matches!(a, NameAttribute::NoSelect));
        if let Some(n) = names.iter().filter(usable).find(|n| n.attributes().iter().any(|a| matches!(a, NameAttribute::Drafts))) {
            return Ok(Some(n.name().to_string()));
        }
        Ok(names.iter().filter(usable).map(|n| n.name().to_string()).find(|n| n.rsplit(['/', '.']).next().is_some_and(|last| last.eq_ignore_ascii_case("drafts"))))
    }

    fn state(&mut self, folder: &str) -> Result<(u32, Vec<u32>), ImapError> {
        let mbox = self.session.select(folder)?;
        let validity = mbox.uid_validity.ok_or_else(|| ImapError(format!("server gave no UIDVALIDITY for {folder:?}")))?;
        let mut uids: Vec<u32> = if mbox.exists == 0 { vec![] } else { self.session.uid_search("ALL")?.into_iter().collect() };
        uids.sort_unstable();
        Ok((validity, uids))
    }

    fn fetch(&mut self, folder: &str, uids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>, ImapError> {
        if uids.is_empty() {
            return Ok(vec![]);
        }
        self.session.select(folder)?;
        let fetched = self.session.uid_fetch(uid_set(uids), "(UID BODY.PEEK[])")?;
        Ok(fetched.iter().filter_map(|f| Some((f.uid?, f.body()?.to_vec()))).collect())
    }

    fn append(&mut self, folder: &str, raw: &[u8]) -> Result<u32, ImapError> {
        let before: std::collections::HashSet<u32> = DraftRemote::state(self, folder)?.1.into_iter().collect();
        let done = self.session.append(folder, raw).flag(Flag::Draft).flag(Flag::Seen).finish()?;
        // UIDPLUS servers say which UID the copy got; otherwise find the one that is new.
        if let Some(uid) = done.uids.as_ref().and_then(|set| set.iter().find_map(|m| match m {
            imap_proto::UidSetMember::Uid(u) => Some(*u),
            imap_proto::UidSetMember::UidRange(r) => Some(*r.start()),
        })) {
            return Ok(uid);
        }
        let after = DraftRemote::state(self, folder)?.1;
        after.into_iter().filter(|u| !before.contains(u)).max().ok_or_else(|| ImapError("the server did not report where the draft was saved".into()))
    }

    fn delete(&mut self, folder: &str, uid: u32) -> Result<(), ImapError> {
        self.session.select(folder)?;
        self.session.uid_store(uid.to_string(), "+FLAGS (\\Deleted)")?;
        // Only this message: UID EXPUNGE leaves anything else flagged in the folder alone.
        if self.session.capabilities()?.has_str("UIDPLUS") {
            self.session.uid_expunge(uid.to_string())?;
        }
        Ok(())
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
