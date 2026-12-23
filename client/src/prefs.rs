//! Small preferences that are shown before the mailbox opens (the welcome screen), so they live in
//! a plain file beside it, not inside the encrypted store. Nothing secret goes in here.
use crate::quotes::QuoteConfig;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prefs {
    #[serde(default)]
    pub display_name: Option<String>,
    /// Open a mailbox that has no passphrase without showing the welcome screen.
    #[serde(default)]
    pub skip_welcome: bool,
    #[serde(default)]
    pub quotes: QuoteConfig,
    /// Stop downloading mail when the data folder reaches this many MB. `None` (the default) = no limit.
    #[serde(default)]
    pub storage_cap_mb: Option<u64>,
    /// Stop downloading mail when the drive would have less than this many MB free. `None` = don't care.
    #[serde(default)]
    pub keep_free_mb: Option<u64>,
    /// Start in online mode. Off by default: nothing connects until the person switches online,
    /// and the app remembers how they left the switch.
    #[serde(default)]
    pub online: bool,
    /// Leave ads and tracking in the text shown. Off by default, so they are taken out; the stored
    /// message is never changed either way.
    #[serde(default)]
    pub keep_ads: bool,
    /// Lock a passphrase-protected mailbox after this many idle minutes. `None` = the default (15),
    /// `Some(0)` = never.
    #[serde(default)]
    pub idle_lock_min: Option<u32>,
    /// The quote shown last time, so it is not repeated.
    #[serde(default)]
    pub last_quote: String,
}

/// Minutes of no use before a passphrase mailbox locks itself, unless the person changed it.
pub const DEFAULT_IDLE_LOCK_MIN: u32 = 15;

impl Prefs {
    /// The idle-lock delay in minutes, 0 meaning never.
    pub fn idle_lock_minutes(&self) -> u32 {
        self.idle_lock_min.unwrap_or(DEFAULT_IDLE_LOCK_MIN).min(24 * 60)
    }

    pub fn sanitize(&mut self) {
        self.quotes.sanitize();
        if let Some(n) = &mut self.display_name {
            *n = n.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(64).collect();
            if n.is_empty() {
                self.display_name = None;
            }
        }
        self.last_quote = self.last_quote.chars().take(300).collect();
    }
}

/// Never fails: a missing or damaged file gives the defaults.
pub fn load(path: &Path) -> Prefs {
    let mut p: Prefs = fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    p.sanitize();
    p
}

/// Write atomically (temp file, then rename), readable only by the owner.
pub fn save(path: &Path, prefs: &Prefs) -> io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(prefs).map_err(io::Error::other)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("garden-prefs-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d.join("prefs.json")
    }

    #[test]
    fn round_trips() {
        let p = tmp("rt");
        let mut prefs = Prefs { display_name: Some("Ada".into()), skip_welcome: true, ..Default::default() };
        prefs.quotes.add_custom("hello", "me");
        prefs.quotes.set_enabled("edgy", false);
        save(&p, &prefs).unwrap();
        assert_eq!(load(&p), prefs);
    }

    #[test]
    fn storage_limits_default_to_none_and_round_trip() {
        let p = tmp("lim");
        assert_eq!(load(&p).storage_cap_mb, None);
        assert_eq!(load(&p).keep_free_mb, None);
        let prefs = Prefs { storage_cap_mb: Some(30 * 1024), keep_free_mb: Some(2048), ..Default::default() };
        save(&p, &prefs).unwrap();
        assert_eq!(load(&p), prefs);
        // an old settings file without these keys stays unlimited
        fs::write(&p, br#"{"display_name":"Ada"}"#).unwrap();
        assert_eq!(load(&p).storage_cap_mb, None);
    }

    #[test]
    fn missing_or_damaged_file_gives_defaults() {
        let p = tmp("bad");
        assert_eq!(load(&p), Prefs::default());
        fs::write(&p, b"{ not json").unwrap();
        assert_eq!(load(&p), Prefs::default());
        assert!(load(&p).quotes.on);
    }

    #[test]
    fn name_is_cleaned_and_limited() {
        let p = tmp("name");
        fs::write(&p, serde_json::to_vec(&Prefs { display_name: Some(format!(" A\u{1}da{} ", "x".repeat(100))), ..Default::default() }).unwrap()).unwrap();
        let n = load(&p).display_name.unwrap();
        assert!(n.starts_with("Ada") && n.chars().count() == 64);
        fs::write(&p, br#"{"display_name":"   "}"#).unwrap();
        assert_eq!(load(&p).display_name, None);
    }

    #[cfg(unix)]
    #[test]
    fn file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let p = tmp("perm");
        save(&p, &Prefs::default()).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
