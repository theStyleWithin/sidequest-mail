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
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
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

/// Open (or create) the encrypted store: SQLCipher (AES-256) with a key derived from the
/// passphrase by Argon2id. The key and its hex form are wiped from memory after use.
pub fn open_encrypted(path: impl AsRef<Path>, passphrase: &str) -> Result<Connection, StoreError> {
    let path = path.as_ref();
    let salt = load_or_create_salt(path)?;
    let key = derive_key(passphrase, &salt)?;
    let mut hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let mut pragma = format!("x'{hex}'");
    hex.zeroize();

    let conn = Connection::open(path)?;
    let keyed = conn.pragma_update(None, "key", &pragma);
    pragma.zeroize();
    keyed?;
    // Zero freed memory inside SQLCipher, and overwrite deleted content on disk.
    conn.pragma_update(None, "cipher_memory_security", "ON")?;
    conn.pragma_update(None, "secure_delete", "ON")?;
    // A wrong key only shows up on the first read.
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).map_err(|_| StoreError::WrongKeyOrCorrupt)?;
    migrate(&conn)?;
    restrict(path)?;
    Ok(conn)
}

fn migrate(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.execute_batch(SCHEMA)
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
}
