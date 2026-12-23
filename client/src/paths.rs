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
    /// A folder the person picked on the first-run screen.
    Chosen(PathBuf),
}

impl Location {
    pub fn dir(&self) -> &Path {
        match self {
            Location::Portable(p) | Location::Installed(p) | Location::Chosen(p) => p,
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

/// The program's own file. For an AppImage that is the `.AppImage` file itself (the `APPIMAGE`
/// variable), not the temporary folder it unpacks into, so portable mode works from a USB stick.
fn program_file() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok()).and_then(|e| e.canonicalize().ok())
}

/// A program file named like `SidequestMail-portable.exe` runs in portable mode by itself: its data
/// lives in a `sidequest-data` folder beside it, with nothing written anywhere else on the computer.
pub fn portable_by_name(exe: &Path) -> bool {
    exe.file_stem().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().contains("portable"))
}

/// For a portable-named program, make sure its data folder exists so portable mode is recognised.
fn prepare_portable(exe: Option<&Path>) {
    if let Some(exe) = exe.filter(|e| portable_by_name(e)) {
        if let Some(dir) = exe.parent() {
            let _ = fs::create_dir_all(dir.join(PORTABLE_DIR));
        }
    }
}

/// The real thing: the folder of the running program and the real environment.
pub fn locate_here() -> Option<Location> {
    let exe = program_file();
    prepare_portable(exe.as_deref());
    locate(exe.as_deref().and_then(Path::parent), &|k| std::env::var_os(k))
}

fn unescape(s: &str) -> String {
    s.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\")
}

/// A disk mounted on this computer that could hold the data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    pub mount: PathBuf,
    pub fs: String,
    pub name: String,
    /// USB or marked removable by the system (not just "mounted under /media").
    pub removable: bool,
}

/// Drives from `/proc/self/mountinfo` text: real block devices mounted where desktops mount
/// removable media (`/media`, `/run/media`, `/mnt`), or that `is_removable` says are USB/removable.
pub fn parse_drives(mountinfo: &str, is_removable: &dyn Fn(&str) -> bool) -> Vec<Drive> {
    let mut out: Vec<Drive> = Vec::new();
    for line in mountinfo.lines() {
        let Some((left, right)) = line.split_once(" - ") else { continue };
        let mp = unescape(left.split(' ').nth(4).unwrap_or(""));
        let mut r = right.split(' ');
        let fs = r.next().unwrap_or("").to_string();
        let src = r.next().unwrap_or("");
        // read-only images (snaps, ISOs) can never hold mail
        if !src.starts_with("/dev/") || src.starts_with("/dev/loop") || mp.is_empty() || mp == "/" || matches!(fs.as_str(), "squashfs" | "iso9660" | "udf" | "erofs") {
            continue;
        }
        let mount = PathBuf::from(&mp);
        let removable = is_removable(src);
        let desktop_mount = ["/media", "/run/media", "/mnt"].iter().any(|b| mount.starts_with(b));
        if !(removable || desktop_mount) || out.iter().any(|d| d.mount == mount) {
            continue;
        }
        let name = mount.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| mp.clone());
        out.push(Drive { mount, fs, name, removable });
    }
    out
}

/// Is this block device (`/dev/sdb1`) on USB or flagged removable by the kernel?
#[cfg(target_os = "linux")]
fn linux_removable(dev: &str) -> bool {
    let Some(name) = Path::new(dev).file_name() else { return false };
    let Ok(real) = fs::canonicalize(Path::new("/sys/class/block").join(name)) else { return false };
    if real.to_string_lossy().contains("/usb") {
        return true;
    }
    let flag = |p: &Path| fs::read_to_string(p.join("removable")).map(|v| v.trim() == "1").unwrap_or(false);
    flag(&real) || real.parent().is_some_and(flag)
}

/// Drives that look like USB sticks, external disks or other mounted media.
pub fn drives() -> Vec<Drive> {
    #[cfg(target_os = "linux")]
    {
        return fs::read_to_string("/proc/self/mountinfo").map(|t| parse_drives(&t, &linux_removable)).unwrap_or_default();
    }
    #[cfg(target_os = "macos")]
    {
        // Volumes other than the boot disk (which is a symlink) are listed under /Volumes.
        let mut v = Vec::new();
        if let Ok(rd) = fs::read_dir("/Volumes") {
            for e in rd.flatten() {
                if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    v.push(Drive { mount: e.path(), fs: String::new(), name: e.file_name().to_string_lossy().into_owned(), removable: true });
                }
            }
        }
        return v;
    }
    #[cfg(windows)]
    {
        return ('D'..='Z')
            .filter_map(|l| {
                let root = PathBuf::from(format!("{l}:\\"));
                root.exists().then(|| Drive { name: format!("{l}:"), mount: root, fs: String::new(), removable: false })
            })
            .collect();
    }
    #[allow(unreachable_code)]
    Vec::new()
}

/// The drive the program itself is running from, if it is one of `drives` (longest mount wins).
pub fn running_from(exe_dir: &Path, drives: &[Drive]) -> Option<usize> {
    let real = exe_dir.canonicalize().unwrap_or_else(|_| exe_dir.to_path_buf());
    drives.iter().enumerate().filter(|(_, d)| real.starts_with(&d.mount)).max_by_key(|(_, d)| d.mount.as_os_str().len()).map(|(i, _)| i)
}

/// Does this folder sit on one of `drives`?
pub fn on_drive<'a>(dir: &Path, drives: &'a [Drive]) -> Option<&'a Drive> {
    let real = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    drives.iter().filter(|d| real.starts_with(&d.mount)).max_by_key(|d| d.mount.as_os_str().len())
}

/// `target` written relative to `base` (`../Sidequest Mail`), so a choice made on a drive still
/// works when the drive is mounted somewhere else on another computer. `None` if they share nothing.
pub fn relative_to(base: &Path, target: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let b: Vec<_> = base.components().collect();
    let t: Vec<_> = target.components().collect();
    let common = b.iter().zip(&t).take_while(|(x, y)| x == y).count();
    if common < 2 {
        return None; // only the root in common
    }
    let mut out = PathBuf::new();
    for _ in common..b.len() {
        out.push(Component::ParentDir);
    }
    for c in &t[common..] {
        out.push(c);
    }
    Some(if out.as_os_str().is_empty() { PathBuf::from(".") } else { out })
}

const CHOICE_BESIDE: &str = "sidequest-location.txt";

/// Where the choice is remembered on this computer (a tiny pointer, not mail).
pub fn user_config_file(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let home = || env("HOME").map(PathBuf::from);
    let base = if cfg!(windows) {
        env("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home().map(|h| h.join("Library").join("Application Support"))
    } else {
        env("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| home().map(|h| h.join(".config")))
    }?;
    Some(base.join("sidequest-mail").join("location.txt"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    Found(PathBuf),
    /// A choice was made once, but the folder isn't there now (drive unplugged?).
    Missing(PathBuf),
}

/// The folder the person chose earlier. A note beside the program (relative, so it travels with a
/// drive) wins over the one in this computer's config folder.
pub fn saved_choice(exe_dir: Option<&Path>, user_file: Option<&Path>) -> Option<Saved> {
    let mut missing = None;
    let candidates = [(exe_dir.map(|d| d.join(CHOICE_BESIDE)), exe_dir), (user_file.map(Path::to_path_buf), None)];
    for (file, base) in candidates {
        let Some(file) = file else { continue };
        let Ok(txt) = fs::read_to_string(&file) else { continue };
        let t = txt.trim();
        if t.is_empty() {
            continue;
        }
        let mut p = PathBuf::from(t);
        if p.is_relative() {
            match base {
                Some(b) => p = b.join(p),
                None => continue,
            }
        }
        if p.is_dir() {
            return Some(Saved::Found(p.canonicalize().unwrap_or(p)));
        }
        missing.get_or_insert(p);
    }
    missing.map(Saved::Missing)
}

/// Remember `dir` as the data folder: on this computer, and beside the program when possible.
pub fn save_choice(dir: &Path, exe_dir: Option<&Path>, user_file: Option<&Path>) -> io::Result<()> {
    let real = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let mut ok = false;
    if let Some(f) = user_file {
        if let Some(parent) = f.parent() {
            let _ = fs::create_dir_all(parent);
        }
        ok |= fs::write(f, real.to_string_lossy().as_bytes()).is_ok();
    }
    if let Some(e) = exe_dir {
        let e_real = e.canonicalize().unwrap_or_else(|_| e.to_path_buf());
        let text = relative_to(&e_real, &real).unwrap_or_else(|| real.clone());
        ok |= fs::write(e.join(CHOICE_BESIDE), text.to_string_lossy().as_bytes()).is_ok();
    }
    if ok { Ok(()) } else { Err(io::Error::other("could not remember the choice")) }
}

/// Forget the choice (the data itself is not touched), so the first-run screen asks again.
pub fn forget_choice(exe_dir: Option<&Path>, user_file: Option<&Path>) {
    if let Some(e) = exe_dir {
        let _ = fs::remove_file(e.join(CHOICE_BESIDE));
    }
    if let Some(f) = user_file {
        let _ = fs::remove_file(f);
    }
}

/// Everything the first-run screen needs. Nothing in here is chosen for the person.
#[derive(Debug, Clone, Default)]
pub struct ChooseInfo {
    pub drives: Vec<Drive>,
    /// Index into `drives` of the drive the program is running from.
    pub running_from: Option<usize>,
    /// The usual per-user folder, offered as one option among others.
    pub standard: Option<PathBuf>,
    /// A folder chosen earlier that can't be found now.
    pub missing: Option<PathBuf>,
    pub exe_dir: Option<PathBuf>,
    pub user_file: Option<PathBuf>,
}

pub enum Start {
    Ready(Location),
    Choose(ChooseInfo),
}

/// Decide whether the data location is already settled. An explicit `portable.txt` or
/// `sidequest-data` folder, or an earlier choice, settles it; otherwise the person is asked.
pub fn start(exe_dir: Option<&Path>, env: &dyn Fn(&str) -> Option<OsString>, drives: Vec<Drive>) -> Start {
    if let Some(dir) = exe_dir {
        let data = dir.join(PORTABLE_DIR);
        if dir.join(PORTABLE_MARKER).exists() || data.is_dir() {
            return Start::Ready(Location::Portable(data));
        }
    }
    let user_file = user_config_file(env);
    let mut info = ChooseInfo {
        running_from: exe_dir.and_then(|d| running_from(d, &drives)),
        drives,
        standard: user_data_dir(env),
        missing: None,
        exe_dir: exe_dir.map(Path::to_path_buf),
        user_file: user_file.clone(),
    };
    match saved_choice(exe_dir, user_file.as_deref()) {
        Some(Saved::Found(d)) => Start::Ready(Location::Chosen(d)),
        Some(Saved::Missing(m)) => {
            info.missing = Some(m);
            Start::Choose(info)
        }
        None => Start::Choose(info),
    }
}

/// The program's folder and this computer's choice file (for forgetting a choice later).
pub fn context_here() -> (Option<PathBuf>, Option<PathBuf>) {
    let exe = program_file();
    (exe.as_deref().and_then(Path::parent).map(Path::to_path_buf), user_config_file(&|k| std::env::var_os(k)))
}

/// The real thing, with the real program folder, environment and drives.
pub fn start_here() -> Start {
    let exe = program_file();
    prepare_portable(exe.as_deref());
    start(exe.as_deref().and_then(Path::parent), &|k| std::env::var_os(k), drives())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_named_portable_runs_in_portable_mode() {
        assert!(portable_by_name(Path::new("C:/Games/SidequestMail-portable.exe")));
        assert!(portable_by_name(Path::new("/media/usb/sidequest-mail-Portable")));
        assert!(!portable_by_name(Path::new("/usr/bin/sidequest-mail")));
        let dir = std::env::temp_dir().join(format!("sq-portable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        prepare_portable(Some(&dir.join("SidequestMail-portable.exe")));
        assert!(matches!(locate(Some(&dir), &|_| None), Some(Location::Portable(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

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

    const MI2: &str = "22 1 8:2 / / rw - ext4 /dev/sda2 rw
40 22 0:35 / /home rw - btrfs /dev/sda3 rw
77 22 8:17 / /run/media/ada/SIDEQUEST rw - exfat /dev/sdb1 rw
78 22 8:33 / /mnt/archive rw - btrfs /dev/sdc1 rw
79 22 8:49 / /srv/usbthing rw - vfat /dev/sdd1 rw
80 22 7:1 / /snap/core rw - squashfs /dev/loop1 ro
82 22 8:65 / /mnt/skills/public ro - squashfs /dev/sde1 ro
81 22 0:50 / /run/user/1000 rw - tmpfs tmpfs rw";

    #[test]
    fn finds_external_and_mounted_drives_only() {
        let d = parse_drives(MI2, &|dev| dev == "/dev/sdd1");
        let names: Vec<_> = d.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["SIDEQUEST", "archive", "usbthing"]);
        assert!(!d[0].removable && !d[1].removable && d[2].removable);
        assert_eq!(d[0].fs, "exfat");
    }

    #[test]
    fn knows_which_drive_the_program_runs_from() {
        let d = parse_drives(MI2, &|_| false);
        assert_eq!(running_from(Path::new("/run/media/ada/SIDEQUEST/apps"), &d), Some(0));
        assert_eq!(running_from(Path::new("/home/ada/bin"), &d), None);
        assert!(on_drive(Path::new("/mnt/archive/Sidequest Mail"), &d).is_some());
    }

    #[test]
    fn relative_paths_survive_a_different_mount_point() {
        let r = relative_to(Path::new("/run/media/ada/STICK/app"), Path::new("/run/media/ada/STICK/Sidequest Mail")).unwrap();
        assert_eq!(r, Path::new("../Sidequest Mail"));
        assert_eq!(Path::new("/media/bob/STICK/app").join(&r), Path::new("/media/bob/STICK/app/../Sidequest Mail"));
        assert_eq!(relative_to(Path::new("/a/b"), Path::new("/a/b/data")).unwrap(), Path::new("data"));
        assert!(relative_to(Path::new("/x/app"), Path::new("/y/data")).is_none());
    }

    #[test]
    fn nothing_is_chosen_until_the_person_chooses() {
        let d = dir("choose");
        let exe = d.join("app");
        fs::create_dir_all(&exe).unwrap();
        let cfg = d.join("cfg").join("location.txt");
        // first run: asks, and offers the standard folder only as an option
        let Start::Choose(info) = start(Some(&exe), &env, vec![]) else { panic!("should ask") };
        assert!(info.standard.is_some() && info.missing.is_none());
        // the person makes a folder on their drive and picks it
        let mine = d.join("Sidequest Mail");
        fs::create_dir_all(&mine).unwrap();
        save_choice(&mine, Some(&exe), Some(&cfg)).unwrap();
        let Start::Ready(Location::Chosen(got)) = start(Some(&exe), &env, vec![]) else { panic!("should remember") };
        assert_eq!(got, mine.canonicalize().unwrap());
        // it travels with the program: the note beside it is relative
        assert_eq!(fs::read_to_string(exe.join(CHOICE_BESIDE)).unwrap(), "../Sidequest Mail");
        // drive unplugged: asks again and says what was missing
        fs::remove_dir_all(&mine).unwrap();
        let Start::Choose(info) = start(Some(&exe), &env, vec![]) else { panic!("should ask again") };
        assert!(info.missing.is_some());
        // forgetting makes it ask like the first time
        forget_choice(Some(&exe), Some(&cfg));
        assert!(matches!(start(Some(&exe), &env, vec![]), Start::Choose(i) if i.missing.is_none()));
    }

    #[test]
    fn an_explicit_portable_marker_still_counts_as_a_choice() {
        let d = dir("explicit");
        fs::write(d.join(PORTABLE_MARKER), "").unwrap();
        assert!(matches!(start(Some(&d), &env, vec![]), Start::Ready(Location::Portable(_))));
    }
}
