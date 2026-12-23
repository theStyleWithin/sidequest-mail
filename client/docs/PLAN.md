# Plan

## Phases
**Phase 1: email client manager (now).** A local-first client that signs into
existing accounts (Gmail and any provider that allows third-party clients) over
IMAP/SMTP, mirrors them to your device, and manages them in one place.
Providers deliver the mail; the app is transparent about that.

**Phase 2: peer-to-peer sending (later).** An optional direct path between
people who both run the app, so mail needs no provider at all. Planned, not
started; see the sidequest-mail roadmap.

## Build order (Phase 1)
1. **Local store.** SQLite schema: accounts, folders, messages (raw MIME + parsed
   fields), threads, outbox. Encrypted at rest.
2. **IMAP mirror (read-only).** One account, one-way sync into the store.
   Handle UIDVALIDITY changes, moves and deletions. Test against a local
   IMAP server (Dovecot or GreenMail) and a messy-MIME corpus.
3. **Offline outbox + SMTP send.** Compose and queue offline; send on reconnect.
4. **Account sign-in.** App passwords / Proton Bridge first; OAuth for Gmail
   and Microsoft once the open question below is settled.
5. **Minimal UI.** Inbox list, reading view, composer. Sandboxed HTML rendering,
   remote images blocked by default. Shows who delivers each account and how
   each message travelled (see `VISION.md`).
6. **Privacy features.** Tracker report, alias awareness, Proton Bridge testing.
7. **Theme system, then optional game-style layer** (themes as plain files).
8. **Release readiness.** License, signed/reproducible builds, docs.

## Risk: providers blocking third-party clients
Gmail and Microsoft require OAuth for third-party clients, and Google treats
full mailbox access as a restricted scope. For personal use, an unverified app
in testing mode works but with limits (such as short-lived tokens and a small
user cap); a public release would need verification and possibly a security
assessment. The app has no server, so it would use a desktop OAuth flow with
PKCE and an embedded client ID. Plan the first version around providers that
allow plain IMAP/SMTP with app passwords, and treat Gmail OAuth as a separate
milestone. Verify current provider rules before building.

## Decisions still open
- **Stack:** DECIDED: Rust core (lightweight, fast). UI toolkit still open.
- **First provider:** DECIDED: Proton Mail via Bridge first (plain IMAP/SMTP on
  localhost, no OAuth), then Gmail with an app password, then Gmail OAuth.
  Proton needs a paid plan and Bridge running.
- **Current provider, OS, mailbox size** (drives sync edge cases).
- **Key storage:** DECIDED for now: passphrase (Argon2id) in the encrypted store. An optional
  no-password mode using the OS keyring is planned; see `SECURITY.md`.
- **Gmail/Microsoft OAuth:** which milestone, and whether a public release will go through provider verification.
- **License and name** (sidequest-mail uses the REE Open Source License 2.0, see LICENSE).

## Done so far
- `src/store.rs`: SQLite schema with tests.
- `src/theme.rs` + `themes/*.toml`: 7 swappable TOML themes (synthwave, fantasy
  RPG, retro console, terminal hacker, cyberpunk, kawaii boba, minimalist),
  validated by tests.

- `src/mirror.rs`: one-way mirror engine (UIDVALIDITY resets, incremental add/remove/flag
  sync, batched fetch, raw MIME kept byte-for-byte), tested with a fake server.
- `imap/`: IMAP transport. Read-only by construction (EXAMINE + BODY.PEEK). Proton Bridge profile
  (127.0.0.1:1143, STARTTLS; self-signed certificate accepted for loopback hosts only) and Gmail app
  password profile. Checked against a real Dovecot server over STARTTLS with a self-signed
  certificate: first sync, no-op re-sync, server-side add/delete, wrong password.
  Not yet tried against real Proton Mail Bridge or Gmail.

- `src/store.rs`: encrypted store (SQLCipher + Argon2id), owner-only files. See `docs/SECURITY.md`.

- UI reads the encrypted mailbox (`GARDEN_DB=<file>`): unlock screen, real folders and messages,
  plain-text bodies, local read state, outbox persisted in the store. Checked end to end: IMAP server
  to encrypted file to UI, including a hostile HTML newsletter and an attachment.
  Without `GARDEN_DB` it shows demo data.

- Welcome screen: a quote, create-or-open, optional passphrase, "Continue as guest" (in memory, nothing saved), and Settings with quote management (categories, your own quotes, show another) plus add/remove passphrase. The quote engine is copied from the author's Sudo Make Art; the author's own sayings are credited to Sidequest Mail.
- Portable mode: `portable.txt` beside the program keeps all data in `sidequest-data/` on the drive. Filesystem-aware (btrfs no-CoW on a new folder, FAT32 size warning, no-permission drives tolerated).
- First-run "where should your data live?" screen: lists drives, flags the one the program runs from, in-app folder browser; nothing is chosen for the person. Choice remembered (relative note beside the program travels with a drive); Settings can forget it.
- Optional storage limit (modelled on Anti-Social's, but **off by default**): cap in MB/GB/TB and/or keep-free-space guard, meter in Settings; the sync engine stops new downloads at the limit (newest first, nothing lost, provider untouched).

- Online / offline mode: a top-bar switch (offline by default, remembered), a provider status chip, sign-in for Gmail (app password) and Proton Mail (through Bridge) with a "Test connection" step, background sync on worker threads, SMTP send (`smtp/`), local drafts, an "everything downloaded?" check before going offline, and a Gmail/Proton tag on every message. Sign-in details are stored inside the encrypted mailbox. Tested with a fake SMTP server and a fake mail source; **not yet tried against a real Gmail or Proton Bridge account**.

## Provider road map
Now: Gmail (app password), Proton Mail (Bridge). Next candidates, in no fixed order: Gmail with browser sign-in (OAuth), any IMAP/SMTP provider (this unlocks Fastmail, iCloud, Yahoo, Outlook with an app password), Outlook / Microsoft 365 with OAuth. Each provider is a `ProviderKind` with its server settings, help text and tag.

## Next step
Adversarial security review of the whole path (storage, sync, parsing, compose, and now sign-in storage and sending), then real Gmail and Proton Bridge testing, provider-side drafts, and IMAP IDLE instead of polling.

## Original first step
Define the SQLite schema and write a tiny IMAP-mirror prototype against a
local test server. No UI yet.
