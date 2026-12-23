//! Local SQLite store: accounts, folders, messages (raw MIME kept verbatim), outbox.
use argon2::{Algorithm, Argon2, Params, Version};
use rusqlite::{Connection, Result};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS accounts (
  id INTEGER PRIMARY KEY,
  label TEXT NOT NULL,
  address TEXT NOT NULL UNIQUE,
  provider TEXT NOT NULL,       -- shown to the user: who delivers this mail
  imap_host TEXT NOT NULL,
  smtp_host TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS folders (
  id INTEGER PRIMARY KEY,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  uidvalidity INTEGER,
  UNIQUE(account_id, name)
);
CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY,
  folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
  uid INTEGER NOT NULL,
  subject TEXT,
  from_addr TEXT,
  date_ts INTEGER,              -- unix seconds from the Date header, NULL if unparsable
  seen INTEGER NOT NULL DEFAULT 0,       -- the server's Seen flag (the mirror owns this)
  read_local INTEGER NOT NULL DEFAULT 0, -- read in this app; the mirror never overwrites it
  preview TEXT,
  raw_mime BLOB NOT NULL,       -- original message, never modified
  via TEXT NOT NULL DEFAULT 'provider',  -- 'provider' or 'peer'
  UNIQUE(folder_id, uid)
);
CREATE TABLE IF NOT EXISTS settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS account_secrets (
  account_id INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
  username TEXT NOT NULL,
  secret TEXT NOT NULL          -- app password / Bridge password; the whole file is encrypted
);
CREATE TABLE IF NOT EXISTS drafts (
  id INTEGER PRIMARY KEY,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  to_addr TEXT NOT NULL DEFAULT '',
  subject TEXT NOT NULL DEFAULT '',
  body TEXT NOT NULL DEFAULT '',
  updated_at INTEGER NOT NULL
);
-- Drafts deleted here whose copy in the provider's Drafts folder still has to be removed.
CREATE TABLE IF NOT EXISTS draft_deletions (
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  folder TEXT NOT NULL,
  uid INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS outbox (
  id INTEGER PRIMARY KEY,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  raw_mime BLOB NOT NULL,
  queued_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
  sent_at TEXT
);
";

/// Unencrypted store. Development and tests only: real mail belongs in [`open_encrypted`].
pub fn open(path: impl AsRef<Path>) -> Result<Connection> {
    let conn = Connection::open(path)?;
    migrate(&conn)?;
    Ok(conn)
}

pub fn open_in_memory() -> Result<Connection> {
    let conn = Connection::open_in_memory()?;
    migrate(&conn)?;
    Ok(conn)
}

#[derive(Debug)]
pub enum StoreError {
    /// Wrong passphrase, or the file is not an encrypted store of ours.
    WrongKeyOrCorrupt,
    Io(std::io::Error),
    Crypto(String),
    Db(rusqlite::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::WrongKeyOrCorrupt => f.write_str("wrong passphrase, or the file is damaged"),
            StoreError::Io(e) => write!(f, "file error: {e}"),
            StoreError::Crypto(e) => write!(f, "crypto error: {e}"),
            StoreError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Db(e)
    }
}

const SALT_LEN: usize = 16;

/// Argon2id cost. Memory-hard, so guessing a passphrase offline is expensive even on GPUs.
/// Tests use a tiny setting so they run fast; real builds always use the strong one.
fn kdf_params() -> Params {
    #[cfg(test)]
    let (m_kib, t) = (64, 1);
    #[cfg(not(test))]
    let (m_kib, t) = (64 * 1024, 3);
    Params::new(m_kib, t, 1, Some(32)).expect("valid argon2 params")
}

/// Owner-only access (0600) on Unix; other users on the machine cannot even read the ciphertext.
fn restrict(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // USB sticks and external drives are often FAT/exFAT, which have no file permissions:
        // there the request is refused, and that is not an error. Anywhere else it must succeed.
        match fs::set_permissions(path, fs::Permissions::from_mode(0o600)) {
            Err(e) if matches!(e.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Unsupported) => {}
            r => r?,
        }
    }
    let _ = path;
    Ok(())
}

fn salt_path(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(".salt");
    PathBuf::from(name)
}

/// The salt is not secret; it only makes every store's key unique. Created once, next to the file.
fn load_or_create_salt(db: &Path) -> Result<[u8; SALT_LEN], StoreError> {
    let p = salt_path(db);
    match fs::read(&p) {
        Ok(b) if b.len() == SALT_LEN => Ok(b.try_into().expect("length checked")),
        Ok(_) => Err(StoreError::Crypto("salt file has the wrong size".into())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if db.exists() {
                return Err(StoreError::Crypto("database exists but its salt file is missing".into()));
            }
            let mut salt = [0u8; SALT_LEN];
            getrandom::getrandom(&mut salt).map_err(|e| StoreError::Crypto(e.to_string()))?;
            fs::write(&p, salt)?;
            restrict(&p)?;
            Ok(salt)
        }
        Err(e) => Err(e.into()),
    }
}

fn derive_key(passphrase: &str, salt: &[u8; SALT_LEN]) -> Result<Zeroizing<[u8; 32]>, StoreError> {
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, kdf_params())
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut())
        .map_err(|e| StoreError::Crypto(e.to_string()))?;
    Ok(key)
}

/// How a mailbox's key is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protection {
    /// The key is derived from a passphrase only the user knows.
    Passphrase,
    /// No passphrase: a random key in a protected file next to the database. The mailbox opens
    /// without a prompt, and is as safe as the user's own computer account is.
    KeyFile,
}

fn keyfile_path(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(".key");
    PathBuf::from(name)
}

/// What protects the mailbox at `db`, or `None` if there is no mailbox there yet.
pub fn protection_of(db: impl AsRef<Path>) -> Option<Protection> {
    let db = db.as_ref();
    if !db.exists() {
        return None;
    }
    Some(if keyfile_path(db).exists() { Protection::KeyFile } else { Protection::Passphrase })
}

fn hex_pragma(key: &[u8; 32]) -> Zeroizing<String> {
    let mut hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let pragma = Zeroizing::new(format!("x'{hex}'"));
    hex.zeroize();
    pragma
}

/// The mailbox key, kept in memory while the mailbox is unlocked so background workers (sync,
/// send) can open their own connections. Wiped when dropped. Never printed or written anywhere.
pub struct Key(Zeroizing<[u8; 32]>);

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(<hidden>)")
    }
}

impl Clone for Key {
    fn clone(&self) -> Self {
        Key(Zeroizing::new(*self.0))
    }
}

/// Open another connection to an already-unlocked mailbox, for a worker thread.
pub fn open_with(path: impl AsRef<Path>, key: &Key) -> Result<Connection, StoreError> {
    open_with_key(path.as_ref(), &key.0)
}

/// Open (or create) the database with a raw 256-bit key.
fn open_with_key(path: &Path, key: &[u8; 32]) -> Result<Connection, StoreError> {
    let conn = Connection::open(path)?;
    // Wait (up to 5 s) instead of failing when a worker and the window touch the file together.
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.pragma_update(None, "key", &*hex_pragma(key))?;
    // Zero freed memory inside SQLCipher, and overwrite deleted content on disk.
    conn.pragma_update(None, "cipher_memory_security", "ON")?;
    conn.pragma_update(None, "secure_delete", "ON")?;
    // A wrong key only shows up on the first read.
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).map_err(|_| StoreError::WrongKeyOrCorrupt)?;
    migrate(&conn)?;
    restrict(path)?;
    Ok(conn)
}

/// Create a new stand-alone file for an account export. With a passphrase it is encrypted (SQLCipher);
/// without one it is a plain database. Never overwrites an existing file.
pub fn create_export(path: impl AsRef<Path>, passphrase: Option<&str>) -> Result<Connection, StoreError> {
    let path = path.as_ref();
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?;
    let conn = Connection::open(path)?;
    if let Some(p) = passphrase {
        conn.pragma_update(None, "key", p)?;
    }
    conn.pragma_update(None, "secure_delete", "ON")?;
    migrate(&conn)?;
    Ok(conn)
}

/// Open an export file for reading only. The file is untrusted: no schema tricks, strict checks.
pub fn open_export(path: impl AsRef<Path>, passphrase: Option<&str>) -> Result<Connection, StoreError> {
    let conn = Connection::open_with_flags(path.as_ref(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    if let Some(p) = passphrase {
        conn.pragma_update(None, "key", p)?;
    }
    conn.pragma_update(None, "trusted_schema", "OFF")?;
    conn.pragma_update(None, "cell_size_check", "ON")?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).map_err(|_| StoreError::WrongKeyOrCorrupt)?;
    Ok(conn)
}

/// Open (or create) the encrypted store: SQLCipher (AES-256) with a key derived from the
/// passphrase by Argon2id. The key material is wiped from memory after use.
pub fn open_encrypted(path: impl AsRef<Path>, passphrase: &str) -> Result<Connection, StoreError> {
    open_encrypted_keyed(path, passphrase).map(|(c, _)| c)
}

/// Like [`open_encrypted`], and also hands back the key for worker connections.
pub fn open_encrypted_keyed(path: impl AsRef<Path>, passphrase: &str) -> Result<(Connection, Key), StoreError> {
    let path = path.as_ref();
    let salt = load_or_create_salt(path)?;
    let key = derive_key(passphrase, &salt)?;
    let conn = open_with_key(path, &key)?;
    Ok((conn, Key(key)))
}

fn random_key() -> Result<Zeroizing<[u8; 32]>, StoreError> {
    let mut key = Zeroizing::new([0u8; 32]);
    getrandom::getrandom(key.as_mut()).map_err(|e| StoreError::Crypto(e.to_string()))?;
    Ok(key)
}

/// Write a new key file readable only by its owner, never overwriting an existing one.
fn write_keyfile(db: &Path, key: &[u8; 32]) -> Result<(), StoreError> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(keyfile_path(db))?.write_all(key)?;
    Ok(())
}

/// Open (or create) a mailbox that has no passphrase. Still encrypted on disk, but the key sits
/// in a protected file beside it, so anyone who can read your files can open it.
pub fn open_keyfile(path: impl AsRef<Path>) -> Result<Connection, StoreError> {
    open_keyfile_keyed(path).map(|(c, _)| c)
}

/// Like [`open_keyfile`], and also hands back the key for worker connections.
pub fn open_keyfile_keyed(path: impl AsRef<Path>) -> Result<(Connection, Key), StoreError> {
    let path = path.as_ref();
    let kp = keyfile_path(path);
    let key = match fs::read(&kp) {
        Ok(b) => Zeroizing::new(<[u8; 32]>::try_from(b.as_slice()).map_err(|_| StoreError::Crypto("key file has the wrong size".into()))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if path.exists() {
                return Err(StoreError::Crypto("database exists but its key file is missing".into()));
            }
            let key = random_key()?;
            write_keyfile(path, &key)?;
            key
        }
        Err(e) => return Err(e.into()),
    };
    let conn = open_with_key(path, &key)?;
    Ok((conn, Key(key)))
}

/// Give a no-passphrase mailbox a passphrase. The old key file is deleted.
pub fn add_passphrase(conn: &Connection, db: impl AsRef<Path>, passphrase: &str) -> Result<Key, StoreError> {
    let db = db.as_ref();
    if protection_of(db) != Some(Protection::KeyFile) {
        return Err(StoreError::Crypto("this mailbox already has a passphrase".into()));
    }
    let mut salt = [0u8; SALT_LEN];
    getrandom::getrandom(&mut salt).map_err(|e| StoreError::Crypto(e.to_string()))?;
    let key = derive_key(passphrase, &salt)?;
    fs::write(salt_path(db), salt)?;
    restrict(&salt_path(db))?;
    conn.pragma_update(None, "rekey", &*hex_pragma(&key))?;
    fs::remove_file(keyfile_path(db))?;
    Ok(Key(key))
}

/// Remove the passphrase: the mailbox moves to a random key kept in a protected file.
pub fn remove_passphrase(conn: &Connection, db: impl AsRef<Path>) -> Result<Key, StoreError> {
    let db = db.as_ref();
    if protection_of(db) != Some(Protection::Passphrase) {
        return Err(StoreError::Crypto("this mailbox has no passphrase".into()));
    }
    let key = random_key()?;
    write_keyfile(db, &key)?;
    conn.pragma_update(None, "rekey", &*hex_pragma(&key))?;
    fs::remove_file(salt_path(db))?;
    Ok(Key(key))
}

#[cfg(test)]
pub(crate) fn migrate_for_tests(conn: &Connection) -> Result<()> {
    migrate(conn)
}

fn migrate(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.execute_batch(SCHEMA)?;
    // Columns added after the first release. Each is added only if it is not there yet.
    for (table, column, decl) in [
        ("accounts", "kind", "TEXT NOT NULL DEFAULT 'other'"),
        ("accounts", "imap_port", "INTEGER NOT NULL DEFAULT 0"),
        ("accounts", "imap_security", "TEXT NOT NULL DEFAULT 'tls'"),
        ("accounts", "smtp_port", "INTEGER NOT NULL DEFAULT 0"),
        ("accounts", "smtp_security", "TEXT NOT NULL DEFAULT 'tls'"),
        // The scam check's verdict (see trust.rs). -1 = not checked yet; filled in by trust::backfill.
        ("messages", "risk", "INTEGER NOT NULL DEFAULT -1"),
        // Provider-side drafts (see draftsync.rs): where this draft's copy is, and whether it changed since.
        ("drafts", "remote_uid", "INTEGER"),
        ("drafts", "remote_folder", "TEXT"),
        ("drafts", "dirty", "INTEGER NOT NULL DEFAULT 1"),
    ] {
        add_column(conn, table, column, decl)?;
    }
    Ok(())
}

fn add_column(conn: &Connection, table: &str, column: &str, decl: &str) -> Result<()> {
    let mut st = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let have = st.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<Vec<_>>>()?;
    if !have.iter().any(|c| c == column) {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_message_and_cascades_on_account_delete() {
        let c = open_in_memory().unwrap();
        c.execute("INSERT INTO accounts(label,address,provider,imap_host,smtp_host) VALUES('p','a@b.c','Proton Bridge','127.0.0.1','127.0.0.1')", []).unwrap();
        c.execute("INSERT INTO folders(account_id,name) VALUES(1,'INBOX')", []).unwrap();
        c.execute("INSERT INTO messages(folder_id,uid,subject,raw_mime) VALUES(1,1,'hi',x'00')", []).unwrap();
        c.execute("DELETE FROM accounts WHERE id=1", []).unwrap();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garden-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d.join("mail.db")
    }

    #[test]
    fn encrypted_store_round_trips_and_hides_content() {
        let p = tmp("roundtrip");
        {
            let c = open_encrypted(&p, "correct horse battery staple").unwrap();
            c.execute("INSERT INTO accounts(label,address,provider,imap_host,smtp_host) VALUES('p','secret-person@example.org','T','h','h')", []).unwrap();
        }
        let raw = fs::read(&p).unwrap();
        assert!(!raw.starts_with(b"SQLite format 3"), "header must be encrypted");
        assert!(!raw.windows(13).any(|w| w == b"secret-person"), "content must not appear in the file");
        let c = open_encrypted(&p, "correct horse battery staple").unwrap();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[cfg(unix)]
    #[test]
    fn files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let p = tmp("perms");
        drop(open_encrypted(&p, "x").unwrap());
        for f in [p.clone(), salt_path(&p)] {
            assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600, "{f:?}");
        }
    }

    #[test]
    fn wrong_passphrase_is_rejected() {
        let p = tmp("wrong");
        drop(open_encrypted(&p, "right").unwrap());
        assert!(matches!(open_encrypted(&p, "wrong"), Err(StoreError::WrongKeyOrCorrupt)));
        assert!(matches!(open_encrypted(&p, ""), Err(StoreError::WrongKeyOrCorrupt)));
    }

    #[test]
    fn each_store_gets_its_own_salt() {
        let (a, b) = (tmp("salt-a"), tmp("salt-b"));
        drop(open_encrypted(&a, "same").unwrap());
        drop(open_encrypted(&b, "same").unwrap());
        assert_ne!(fs::read(salt_path(&a)).unwrap(), fs::read(salt_path(&b)).unwrap());
        assert_ne!(fs::read(&a).unwrap()[..64], fs::read(&b).unwrap()[..64]);
    }

    #[test]
    fn missing_salt_for_existing_database_is_an_error_not_a_silent_new_key() {
        let p = tmp("nosalt");
        drop(open_encrypted(&p, "x").unwrap());
        fs::remove_file(salt_path(&p)).unwrap();
        assert!(matches!(open_encrypted(&p, "x"), Err(StoreError::Crypto(_))));
    }

    #[test]
    fn mailbox_without_a_passphrase_opens_directly_and_is_still_encrypted() {
        let p = tmp("keyfile");
        assert_eq!(protection_of(&p), None);
        {
            let c = open_keyfile(&p).unwrap();
            c.execute("INSERT INTO accounts(label,address,provider,imap_host,smtp_host) VALUES('p','keyfile-person@example.org','T','h','h')", []).unwrap();
        }
        assert_eq!(protection_of(&p), Some(Protection::KeyFile));
        let raw = fs::read(&p).unwrap();
        assert!(!raw.starts_with(b"SQLite format 3"));
        assert!(!raw.windows(13).any(|w| w == b"keyfile-perso"));
        let c = open_keyfile(&p).unwrap();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        // the passphrase path must not open it
        assert!(open_encrypted(&p, "anything").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn keyfile_and_database_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let p = tmp("keyfile-perms");
        drop(open_keyfile(&p).unwrap());
        for f in [p.clone(), keyfile_path(&p)] {
            assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600, "{f:?}");
        }
    }

    #[test]
    fn missing_keyfile_is_an_error_not_a_silent_new_key() {
        let p = tmp("keyfile-missing");
        drop(open_keyfile(&p).unwrap());
        fs::remove_file(keyfile_path(&p)).unwrap();
        assert!(matches!(open_keyfile(&p), Err(StoreError::Crypto(_))));
    }

    #[test]
    fn passphrase_can_be_added_later_and_removed_again_without_losing_data() {
        let p = tmp("convert");
        let c = open_keyfile(&p).unwrap();
        c.execute("INSERT INTO settings(key,value) VALUES('display_name','Ada')", []).unwrap();
        add_passphrase(&c, &p, "a new long passphrase").unwrap();
        drop(c);
        assert_eq!(protection_of(&p), Some(Protection::Passphrase));
        assert!(!keyfile_path(&p).exists());
        assert!(matches!(open_encrypted(&p, "wrong"), Err(StoreError::WrongKeyOrCorrupt)));
        let c = open_encrypted(&p, "a new long passphrase").unwrap();
        let v: String = c.query_row("SELECT value FROM settings WHERE key='display_name'", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "Ada");
        assert!(add_passphrase(&c, &p, "again").is_err(), "already has one");
        remove_passphrase(&c, &p).unwrap();
        drop(c);
        assert_eq!(protection_of(&p), Some(Protection::KeyFile));
        assert!(!salt_path(&p).exists());
        let c = open_keyfile(&p).unwrap();
        let v: String = c.query_row("SELECT value FROM settings WHERE key='display_name'", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "Ada");
    }

    #[test]
    fn changing_the_passphrase_hands_back_a_key_that_still_opens_the_mailbox() {
        let path = tmp("rekey");
        let (conn, key) = open_keyfile_keyed(&path).unwrap();
        assert!(open_with(&path, &key).is_ok(), "workers can open it with the key");
        let new_key = add_passphrase(&conn, &path, "a long passphrase").unwrap();
        assert!(open_with(&path, &new_key).is_ok());
        assert!(open_with(&path, &key).is_err(), "the old key no longer works");
        let back = remove_passphrase(&conn, &path).unwrap();
        assert!(open_with(&path, &back).is_ok() && open_with(&path, &new_key).is_err());
        assert_eq!(format!("{key:?}"), "Key(<hidden>)");
    }
}
