# Security model

This holds people's private mail, so the rules are strict. None of them depend on who is attacking
(a person, a script, or an AI): strength comes from vetted cryptography, fewer bugs, and fewer
places for secrets to leak.

## What protects the data today

| Measure | Where |
|---|---|
| Mail is stored encrypted at rest: SQLCipher (AES-256) | `store::open_encrypted` |
| Key comes from a passphrase via Argon2id (64 MiB, 3 passes), with a per-store random salt | `store.rs` |
| Wrong passphrase, or a missing salt, is an error, never a silent new key | tests |
| Key and its hex form are wiped from memory after use; SQLCipher zeroes freed memory; deleted data is overwritten | `store.rs` |
| Database and salt files are owner-only (0600) on Unix | `store.rs`, tested |
| `#![forbid(unsafe_code)]` in every crate we write: no memory-corruption bugs from our own code | all crates |
| Sync is read-only: folders opened with EXAMINE, bodies fetched with BODY.PEEK, nothing changed on the server | `imap/` |
| Self-signed certificates are accepted only for this machine (Proton Bridge); any other host is refused | `imap/`, tested |
| Passwords never appear in debug output | `imap/`, tested |
| The mailbox opens behind an unlock screen; nothing is read before the passphrase is accepted. The typed passphrase is wiped from our memory and from the text box's undo history after use | `ui/` |
| The passphrase is **optional**. Without one, the mailbox is still encrypted on disk, but its random key sits in a protected file (`<mailbox>.key`, owner-only) next to it, so it opens without a prompt. That protects against a lost disk image or a stray copy of the database, **not** against someone using your logged-in computer account. Add or remove a passphrase any time in Settings. A guest session lives in memory only and writes nothing | `store.rs`, tested |
| Mail is shown as plain text only. HTML mail is reduced to text: scripts, styles and images are dropped, so nothing remote can load (no tracking pixels) and no script can run. Attachments are never opened or shown | `text.rs`, tested |
| Outgoing messages are built strictly: a line break or control character in To/From/Subject is refused (no smuggled Bcc), addresses are validated, non-ASCII text is encoded properly | `compose.rs`, tested |
| Reading a message is remembered locally only (`read_local`); the server's flags are never written | `reader.rs`, tested |
| Account passwords (Gmail app password, Proton Bridge password) are stored only inside the encrypted mailbox, wiped from the form's memory after use, never printed, and only ever sent to that provider. Nothing connects at all in Offline mode. Self-signed certificates are accepted only for Bridge on this computer, for sending as well as reading | `accounts.rs`, `net.rs`, `smtp/`, tested |
| Sending: the message is checked by the strict composer first, and the recipient list is rebuilt from validated addresses, so nothing smuggled into a header reaches the mail server | `compose.rs`, `smtp/`, tested |
| No account, no telemetry, no update server: there is no Sidequest server to breach | design |

## Honest limits

- **Nothing helps against malware already running as you while the app is unlocked.** It can read
  what you can read. Encryption at rest protects a stolen laptop, a copied disk, a backup, or
  another user on the machine.
- **A weak passphrase is still weak.** Argon2id makes each guess expensive, but a short or common
  passphrase falls to guessing no matter how strong the cipher is. Use a long passphrase (for
  example five or more random words).
- **Your mail provider still sees your mail** (see `VISION.md`). Encryption here protects the local
  copy, not what the provider holds.
- **Sign-in details are as safe as the mailbox.** With a passphrase they are locked by it. Without
  one (key-file mode) anyone who can read your files can read them, as they can read your mail. A
  Gmail app password can be revoked at any time in your Google account. The OS keyring was left out on
  purpose: it does not travel with a portable drive.
- **Not yet built:** locking on idle, HTML mail sandboxing, and remote-image blocking.
- The `imap` crate we use is old and has a future-compatibility warning. Plan to replace it.

## Using it without a password (planned)

Some people will not want to type a passphrase. The safe version is to generate a random 256-bit
key and keep it in the operating system's keyring (macOS Keychain, Windows Credential Manager,
Linux Secret Service), ideally backed by hardware (Secure Enclave, TPM). Then:

- The key never touches disk in the clear, and the database is still encrypted.
- Protection equals your OS login. Anyone who can log in as you, or run code as you, can open it.
- It is weaker than a passphrase and the app will say so. Offering it is a choice for the user,
  never the default.

## Before any release

- Run `cargo audit` and `cargo deny` in CI, and review every new dependency.
- Reproducible builds and signed releases.
- Independent review of the storage and sync code.

## Scam, spoof and ad checks

- `trust.rs` scores each message from the sender (name vs domain, look-alike and mixed-script domains,
  Authentication-Results from the *topmost* header only, Reply-To), links (text vs destination, `@` tricks,
  IPs, shorteners, brand names used as bait), wording, and attachments. Verdicts are stored as a small
  number per message and re-worked out whenever the rules version changes.
- `adblock.rs` removes ad-labelled blocks and tracking parameters from the displayed text only.
- Neither fetches anything. Limits: they are heuristics, not a guarantee; a Verified tag depends on the
  receiving provider's own SPF/DKIM/DMARC result.
