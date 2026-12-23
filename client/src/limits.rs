//! An optional storage limit, modelled on Anti-Social's: the person can choose how much space
//! Sidequest Mail may use, and incoming mail stops at that limit. **There is no limit unless the
//! person sets one**: the default is unlimited, so a 1 TB drive is simply used.
//!
//! The limit measures the whole data folder (so it works on an external drive too). When it is
//! reached, mail that has not been downloaded yet stays at the provider, which is never touched,
//! and is fetched on a later sync once there is room.
use std::fmt;
use std::path::{Path, PathBuf};

pub const MB: u64 = 1024 * 1024;
/// The smallest limit that can be set.
pub const MIN_CAP_MB: u64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// The limit the person set has been reached.
    LimitReached { cap: u64, used: u64 },
    /// The person asked to always keep some space free on the drive, and that is about to be used.
    KeepFree { free: u64, keep: u64 },
}

impl fmt::Display for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Blocked::LimitReached { cap, .. } => write!(f, "You reached your storage limit of {}, so new mail is paused. It stays at your provider and downloads when you raise the limit or free some space.", fmt_bytes(*cap)),
            Blocked::KeepFree { keep, .. } => write!(f, "The drive is down to the {} you asked to keep free, so new mail is paused. It stays at your provider and downloads when there is room.", fmt_bytes(*keep)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// The data folder (what is measured, and which drive is checked for free space).
    pub dir: PathBuf,
    /// Stop when the data folder reaches this many bytes. `None` = no limit.
    pub cap: Option<u64>,
    /// Stop when the drive would have less than this many bytes free. `None` = don't care.
    pub keep_free: Option<u64>,
}

impl Limits {
    /// `None` when the person has set no limit at all: nothing is measured, nothing is blocked.
    pub fn new(dir: &Path, cap_mb: Option<u64>, keep_free_mb: Option<u64>) -> Option<Limits> {
        if cap_mb.is_none() && keep_free_mb.is_none() {
            return None;
        }
        Some(Limits { dir: dir.to_path_buf(), cap: cap_mb.map(|m| m.max(MIN_CAP_MB) * MB), keep_free: keep_free_mb.map(|m| m * MB) })
    }

    /// Bytes used by the files in the data folder (mailbox, key, settings).
    pub fn usage(&self) -> u64 {
        usage(&self.dir)
    }

    /// May `incoming` more bytes be stored? `used` is what is on disk now, `pending` what this sync has
    /// written but not yet flushed.
    pub fn check(&self, used: u64, pending: u64, incoming: u64) -> Result<(), Blocked> {
        if let Some(cap) = self.cap {
            if used + pending + incoming > cap {
                return Err(Blocked::LimitReached { cap, used: used + pending });
            }
        }
        if let Some(keep) = self.keep_free {
            if let Some(free) = free_space(&self.dir) {
                if free < pending + incoming + keep {
                    return Err(Blocked::KeepFree { free, keep });
                }
            }
        }
        Ok(())
    }
}

/// Total size of the files directly inside `dir`.
pub fn usage(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map(|rd| rd.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()).unwrap_or(0)
}

/// Free space on the drive that holds `dir`, if it can be told.
pub fn free_space(dir: &Path) -> Option<u64> {
    fs4::available_space(dir).ok()
}

/// "Number + unit" from a settings box to megabytes. Fractions of a GB are fine.
pub fn parse_mb(value: f64, unit: &str) -> Result<u64, &'static str> {
    if !value.is_finite() || value <= 0.0 {
        return Err("Enter a number above zero.");
    }
    let mb = (value * if unit.eq_ignore_ascii_case("GB") { 1024.0 } else if unit.eq_ignore_ascii_case("TB") { 1024.0 * 1024.0 } else { 1.0 }).round();
    if mb < MIN_CAP_MB as f64 {
        return Err("The smallest limit is 50 MB.");
    }
    Ok(mb as u64)
}

pub fn fmt_bytes(n: u64) -> String {
    let n = n as f64;
    if n >= 1024.0 * 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} TB", n / (1024.0 * 1024.0 * 1024.0 * 1024.0))
    } else if n >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB", n / (1024.0 * 1024.0 * 1024.0))
    } else if n >= 1024.0 * 1024.0 {
        format!("{:.0} MB", n / (1024.0 * 1024.0))
    } else {
        format!("{:.1} MB", (n / (1024.0 * 1024.0)).max(0.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garden-limits-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn no_limit_means_no_limit() {
        let d = dir("none");
        assert_eq!(Limits::new(&d, None, None), None, "unlimited is the default: nothing to enforce");
    }

    #[test]
    fn cap_blocks_only_what_would_pass_it() {
        let d = dir("cap");
        let l = Limits::new(&d, Some(50), None).unwrap();
        assert!(l.check(10 * MB, 0, 1 * MB).is_ok());
        assert!(l.check(49 * MB, 0, 1 * MB).is_ok(), "exactly at the limit is allowed");
        assert!(matches!(l.check(49 * MB, 0, 2 * MB), Err(Blocked::LimitReached { .. })));
        assert!(matches!(l.check(40 * MB, 8 * MB, 3 * MB), Err(Blocked::LimitReached { .. })), "pending writes count too");
    }

    #[test]
    fn the_smallest_limit_is_50_mb_even_if_a_file_says_less() {
        let l = Limits::new(&dir("min"), Some(1), None).unwrap();
        assert_eq!(l.cap, Some(50 * MB));
    }

    #[test]
    fn keep_free_only_applies_when_asked_and_a_huge_reserve_blocks() {
        let d = dir("free");
        assert!(Limits::new(&d, Some(50), None).unwrap().check(0, 0, 1).is_ok());
        let l = Limits::new(&d, None, Some(u64::MAX / (2 * MB))).unwrap();
        assert!(matches!(l.check(0, 0, 1), Err(Blocked::KeepFree { .. })));
        assert!(free_space(&d).is_some());
    }

    #[test]
    fn usage_counts_the_files_in_the_folder() {
        let d = dir("usage");
        fs::write(d.join("a"), vec![0u8; 1000]).unwrap();
        fs::write(d.join("b"), vec![0u8; 500]).unwrap();
        fs::create_dir(d.join("sub")).unwrap();
        assert_eq!(usage(&d), 1500);
    }

    #[test]
    fn limit_entry_parsing() {
        assert_eq!(parse_mb(30.0, "GB"), Ok(30 * 1024));
        assert_eq!(parse_mb(1.0, "TB"), Ok(1024 * 1024));
        assert_eq!(parse_mb(500.0, "MB"), Ok(500));
        assert!(parse_mb(10.0, "MB").is_err() && parse_mb(0.0, "GB").is_err() && parse_mb(f64::NAN, "GB").is_err());
        assert_eq!(fmt_bytes(1536 * MB), "1.50 GB");
    }
}
