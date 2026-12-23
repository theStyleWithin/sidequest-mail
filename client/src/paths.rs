//! Where the app keeps its data. Portable mode keeps everything in a folder beside the program,
//! so the whole app can live on a USB stick or an external drive and leave nothing on the computer
//! it is plugged into.
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Put this file (any content) or a folder with this name beside the program to switch portable mode on.
pub const PORTABLE_MARKER: &str = "portable.txt";
pub const PORTABLE_DIR: &str = "sidequest-data";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// Everything is beside the program, e.g. on a USB stick.
    Portable(PathBuf),
    /// The usual per-user folder on this computer.
    Installed(PathBuf),
}

impl Location {
    pub fn dir(&self) -> &Path {
        match self {
            Location::Portable(p) | Location::Installed(p) => p,
        }
    }
    pub fn is_portable(&self) -> bool {
        matches!(self, Location::Portable(_))
    }
    pub fn mailbox(&self) -> PathBuf {
        self.dir().join("mail.db")
    }
}

fn user_data_dir(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let home = || env("HOME").map(PathBuf::from);
    let base = if cfg!(windows) {
        env("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home().map(|h| h.join("Library").join("Application Support"))
    } else {
        env("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| home().map(|h| h.join(".local").join("share")))
    }?;
    Some(base.join("sidequest-mail"))
}

/// Decide where data lives. `exe_dir` is the folder the program is in; `env` reads environment
/// variables. Portable mode wins when its marker file or data folder is beside the program.
pub fn locate(exe_dir: Option<&Path>, env: &dyn Fn(&str) -> Option<OsString>) -> Option<Location> {
    if let Some(dir) = exe_dir {
        let data = dir.join(PORTABLE_DIR);
        if dir.join(PORTABLE_MARKER).exists() || data.is_dir() {
            return Some(Location::Portable(data));
        }
    }
    user_data_dir(env).map(Location::Installed)
}

/// The filesystem type (`btrfs`, `ext4`, `exfat`, `vfat`, ...) that holds `path`, on Linux.
/// `None` elsewhere or when it can't be told.
pub fn fs_type(path: &Path) -> Option<String> {
    let real = path.canonicalize().ok()?;
    let info = fs::read_to_string("/proc/self/mountinfo").ok()?;
    parse_fs_type(&info, &real)
}

/// Pick the mount that holds `path` (the longest matching mount point) from `/proc/self/mountinfo` text.
pub fn parse_fs_type(mountinfo: &str, path: &Path) -> Option<String> {
    let unescape = |s: &str| s.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\");
    let mut best: Option<(usize, String)> = None;
    for line in mountinfo.lines() {
        let (left, right) = line.split_once(" - ")?;
        let mount_point = unescape(left.split(' ').nth(4)?);
        let fstype = right.split(' ').next()?.to_string();
        let mp = Path::new(&mount_point);
        if path.starts_with(mp) && best.as_ref().is_none_or(|(n, _)| mp.as_os_str().len() >= *n) {
            best = Some((mp.as_os_str().len(), fstype));
        }
    }
    best.map(|b| b.1)
}

/// A short plain-words warning for filesystems with a known catch, or `None` if it is fine.
pub fn fs_warning(fs: &str) -> Option<&'static str> {
    match fs {
        "vfat" | "msdos" | "fat" | "fat32" => Some("This drive is FAT32: a single file can't pass 4 GB, so the mailbox will stop growing there. exFAT, ext4 or btrfs avoid that."),
        _ => None,
    }
}

/// Create the data folder (owner-only where the drive supports it). On btrfs, a brand-new folder
/// is marked no-copy-on-write so the database doesn't fragment badly; this is best effort and only
/// ever touches a folder this call created.
pub fn ensure(loc: &Location) -> io::Result<()> {
    let existed = loc.dir().exists();
    fs::create_dir_all(loc.dir())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match fs::set_permissions(loc.dir(), fs::Permissions::from_mode(0o700)) {
            Err(e) if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported) => {}
            r => r?,
        }
    }
    if !existed && fs_type(loc.dir()).as_deref() == Some("btrfs") {
        let _ = std::process::Command::new("chattr").arg("+C").arg(loc.dir()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    }
    Ok(())
}

/// The real thing: the folder of the running program and the real environment.
pub fn locate_here() -> Option<Location> {
    let exe = std::env::current_exe().ok().and_then(|e| e.canonicalize().ok());
    locate(exe.as_deref().and_then(Path::parent), &|k| std::env::var_os(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garden-paths-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn env(k: &str) -> Option<OsString> {
        match k {
            "HOME" => Some("/home/ada".into()),
            "XDG_DATA_HOME" => None,
            "APPDATA" => Some("C:/Users/ada/AppData/Roaming".into()),
            _ => None,
        }
    }

    #[test]
    fn marker_file_or_folder_beside_the_program_means_portable() {
        let d = dir("marker");
        assert!(!locate(Some(&d), &env).unwrap().is_portable());
        fs::write(d.join(PORTABLE_MARKER), "").unwrap();
        assert_eq!(locate(Some(&d), &env), Some(Location::Portable(d.join(PORTABLE_DIR))));
        let d2 = dir("folder");
        fs::create_dir(d2.join(PORTABLE_DIR)).unwrap();
        assert!(locate(Some(&d2), &env).unwrap().is_portable());
    }

    #[test]
    fn otherwise_uses_the_per_user_folder() {
        let d = dir("plain");
        let loc = locate(Some(&d), &env).unwrap();
        assert!(!loc.is_portable());
        assert!(loc.dir().ends_with("sidequest-mail"));
        assert_eq!(loc.mailbox().file_name().unwrap(), "mail.db");
    }

    const MI: &str = "22 1 8:2 / / rw,relatime shared:1 - ext4 /dev/sda2 rw
40 22 0:35 / /home rw,relatime shared:5 - btrfs /dev/sda3 rw,subvol=/@home
77 40 8:17 / /home/ada/My\\040Stick rw,relatime shared:9 - vfat /dev/sdb1 rw
80 22 8:33 / /run/media/ada/backup rw shared:11 - exfat /dev/sdc1 rw";

    #[test]
    fn finds_the_filesystem_that_holds_a_path() {
        assert_eq!(parse_fs_type(MI, Path::new("/home/ada/mail")).as_deref(), Some("btrfs"));
        assert_eq!(parse_fs_type(MI, Path::new("/etc/x")).as_deref(), Some("ext4"));
        assert_eq!(parse_fs_type(MI, Path::new("/home/ada/My Stick/sidequest-data")).as_deref(), Some("vfat"));
        assert_eq!(parse_fs_type(MI, Path::new("/run/media/ada/backup/data")).as_deref(), Some("exfat"));
        // a folder that merely starts with the same letters is not on that mount
        assert_eq!(parse_fs_type(MI, Path::new("/home/ada/My Stick2")).as_deref(), Some("btrfs"));
    }

    #[test]
    fn only_fat32_gets_a_warning() {
        assert!(fs_warning("vfat").is_some());
        for ok in ["btrfs", "ext4", "xfs", "exfat", "ntfs3", "f2fs", "zfs"] {
            assert!(fs_warning(ok).is_none(), "{ok}");
        }
    }

    #[test]
    fn portable_data_stays_inside_the_program_folder() {
        let d = dir("inside");
        fs::write(d.join(PORTABLE_MARKER), "").unwrap();
        let loc = locate(Some(&d), &env).unwrap();
        ensure(&loc).unwrap();
        assert!(loc.dir().starts_with(&d) && loc.dir().is_dir());
        assert!(loc.mailbox().starts_with(&d));
    }
}
