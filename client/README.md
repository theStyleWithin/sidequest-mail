# Sidequest Mail: developer README

The Rust workspace behind Sidequest Mail. For what the app is, how to install it and the road map,
see the [main README](../README.md).

> Status: version 0.1. Build and test: `cargo test --workspace`. Release builds and packages:
> see [packaging/README.md](packaging/README.md).

## Layout

- `docs/`  – vision, principles, decisions (see `docs/PRINCIPLES.md`)
- `src/`   – Rust core (`store`, `theme`)
- `imap/`  – IMAP transport and a `mirror` example command
- `smtp/`  – SMTP sending (Gmail, Proton Mail Bridge); sends exactly what the strict composer built
- `ui/`    – desktop UI (egui): accounts, folders, message list, reader, compose, theme switcher
- `themes/` – swappable TOML themes
- `packaging/` – AppImage, Windows installer, AUR and Flatpak files
- `tests/` – tests

## Screenshots

The pictures in the main README live in `docs/screenshots/`. They show a mailbox of invented mail made by
`cargo run -p garden_core --example showcase_mailbox -- <dir>`; start the app with `GARDEN_DB=<dir>/mail.db`
(it has no passphrase) and pick a theme from the top bar to retake them.

## License

[REE Open Source License 2.0](../LICENSE). The dependencies keep their own licenses.

## Where your data lives

The first time you start, Sidequest Mail asks where to keep your data, and **chooses nothing for you**.
It lists the drives it can see (USB sticks, external disks), and if the program itself is running
from one of them it says so and suggests it. You make a folder where you want it (for example
`Sidequest Mail` on your drive), open it in the app and press **Use this folder**. You can also use
the standard folder on this computer. Everything (mailbox, key file, settings) is kept inside that
one folder, and the choice is remembered: on this computer, and in a small note beside the program
(stored relative to it, so it still works when the drive is mounted somewhere else). If the drive is
missing next time, the app tells you and asks again. **Settings > Data folder** can make it ask again;
your mail is never moved or deleted by that.

Prefer to skip the question? Put an empty `portable.txt` beside the program: data then goes in a
`sidequest-data/` folder there, with no question asked.

Works on btrfs, ext4, xfs, f2fs, ZFS, exFAT and NTFS. FAT32 works too, but its 4 GB file limit caps the
mailbox size (the app warns you). Drives without Unix permissions are fine; the app just can't
restrict the files there, so use a passphrase. On btrfs a new `sidequest-data/` folder is marked
no-copy-on-write so the database doesn't fragment (best effort). Pass `GARDEN_DEMO=1` for demo data
or `GARDEN_DB=<file>` to open a specific mailbox.

## Storage

There is **no storage limit** unless you set one: Sidequest Mail will use as much of your drive as
you give it, so it is fine on a 1 TB disk. If you want a cap, **Settings > Storage** has an optional
limit (in MB, GB or TB, 50 MB or more) and an optional "always keep this much free on the drive"
guard, both off by default, and a meter that shows what is used and what the drive has free. It
measures the data folder, so it works on an external drive. When a limit is reached, only new
downloads pause: mail you already have stays, the newest mail is downloaded first, nothing is ever
deleted at your provider, and the rest comes down on a later sync once you raise the limit or free
space.

## Run the UI

```bash
cargo run -p garden_ui
GARDEN_THEME=fantasy-rpg cargo run -p garden_ui   # start in another theme
```

To open a mirrored mailbox instead (you will be asked for the passphrase):

```bash
GARDEN_DB=mail.db cargo run -p garden_ui
```

On Linux you need the usual X11/Wayland and OpenGL libraries. Without `GARDEN_DB` the UI shows
demo messages. Mail is shown as plain text only.

## Online and offline

A switch in the top bar sets **Offline | Online**. Next to it a status chip names the provider of the
account you are looking at (Gmail or Proton) and whether it is connected.

- **Offline (the default):** nothing connects, nothing is sent. You can read everything already on
  this computer and write drafts freely.
- **Online:** each signed-in account syncs in the background (and about every minute), and you can
  write and send as with any mail client. The switch is remembered, so the app starts the way you left it.
- **Going offline** checks that everything is downloaded. If some mail is still at the provider (for
  example your own storage limit stopped it) you are told how much, and can sync first or go offline anyway.
- Mail carries a small **Gmail** / **Proton** tag in the list, the sidebar and the reading pane.
- **Drafts** are kept on this computer (encrypted with the rest of the mailbox) and, while you are
  online, **in step with your provider's Drafts folder in both directions**: a draft you start here
  appears in Gmail or Proton on your other devices, one written there appears here, edits replace the
  copy rather than piling up, and deleting or sending a draft here removes its copy there. This is the
  only thing the app ever writes to your provider's mailbox, and it only touches the Drafts folder;
  your other mail is never changed or deleted. Limits: drafts with attachments are left alone on the
  server (this app can't keep them), formatting from the web editor comes in as plain text, and a draft
  you edit here and elsewhere at the same time keeps the version from this computer.
  Offline, changes wait and sync when you go online.
- **Coming soon** (greyed out in "Add an account"): Outlook / Microsoft 365, Yahoo Mail, Tuta Mail
  (it has no IMAP, so it needs its own connector), iCloud Mail, Fastmail, Gmail browser sign-in, and any
  other IMAP/SMTP provider.

Add an account in Settings > Accounts (or on the empty screen). It needs Online, because it tests the sign-in first.

- **Gmail:** an app password (needs 2-Step Verification). Your Google password is never used.
- **Proton Mail:** Proton has no public connection for other apps, so this goes through the official
  **Proton Mail Bridge** on your computer. Paste the Bridge password, not your Proton password.

On the road map: Gmail browser sign-in (OAuth), Outlook / Microsoft 365, iCloud, Fastmail, Yahoo,
any IMAP/SMTP provider. Sign-in details live inside the encrypted mailbox, so they travel with a portable drive.

## Push mail, auto-lock and how the app introduces itself

- **Instant mail.** While online, each account keeps a read-only IMAP IDLE connection open on its
  inbox and syncs the moment the server reports new mail. Servers without IDLE fall back to a check
  every minute; a slow 10-minute check stays as a backstop.
- **Auto-lock** (Settings > Reading, passphrase mailboxes only, default 15 minutes, 0 = never).
  After that long unused the app saves any half-written message as a draft, closes the mailbox, wipes
  the key and everything read from it, and shows the passphrase screen. A mailbox with no passphrase
  has nothing to lock.
- **Honest identity.** Sent mail is complete and standards-compliant (From, Date, Message-ID on the
  sender's domain, MIME headers) and carries `User-Agent: Sidequest Mail/<version>`; after sign-in
  the app tells the server its name and version (IMAP ID) and nothing else. It does not pretend to
  be another mail program. Signing in with Bridge credentials or a Gmail app password, and sending
  only what you wrote, is what keeps providers from treating it as abuse.

## Scam and ad protection

Every message is checked on your computer. Nothing is sent anywhere.

- **Spoof and scam checker.** A warning banner (and a tag in the list: *Careful* or *Likely scam*) appears
  when a message looks like one of the usual tricks: a sender name that claims PayPal, Amazon, your bank,
  the IRS, a courier, a crypto wallet and about 80 other names scammers pose as, but isn't sent from that
  company's real domain; look-alike domains (`paypa1.com`, `pаypal.com` with a foreign letter,
  `paypal-security.com`); a link whose text says one site while it goes to another; `user@host` link
  tricks; raw-IP and shortened links; Reply-To pointing elsewhere; requests for recovery phrases,
  gift cards or "verify your account within 24 hours"; fake support phone numbers; and dangerous
  attachments (`invoice.pdf.exe`, scripts, HTML files). It also reads the sender checks (SPF, DKIM, DMARC)
  your own provider already wrote into the message: if a message says it is from a company but those checks
  failed, that is flagged as a forgery, and one that passed is tagged **Verified**.
- **Ad and tracker scrubber** (Settings > Reading, on by default). Blocks labelled as advertisements or
  sponsored content, ad-network links, tracking pixels and tracking parameters (`utm_*`, `fbclid`,
  `gclid`...) are taken out of what you read, and the message says what was removed with a *Show original*
  button. The stored message is never changed. Remote images, scripts and iframes never load at all.
- **Honest limits.** Both are heuristics. They catch the common cases, and they will sometimes miss a
  new trick or flag a harmless message. A *Verified* tag means the sender's domain and its checks line up,
  not that the content is safe. If a message pushes you to act, go to the company's website by typing it yourself.

## Eject, import and hide

Modelled on Anti-Social's account tools.

- **Eject account** (Settings > Accounts) saves one account to a single file: every message
  byte-for-byte, its folders and drafts. It then reads the file back and compares it with the mailbox.
  Only when that checks out, and you tick "I have the file and I know where it is", can the account be
  removed from this computer. It is not a delete: **Import** (Add an account > "Have an account file?")
  puts it all back, here or on another computer, and never overwrites an account that is already here.
- The file **never contains your password**. After an import you sign in again. Give the file a
  passphrase and it is encrypted (SQLCipher); without one it is a plain database, so keep it safe.
  An imported file is treated as untrusted: servers are the provider's built-in ones, and list text is
  re-derived from each message.
- **Hide** (Settings, or right-click an account in the sidebar; needs two or more accounts) leaves an
  account out of the sidebar, search and compose. Nothing is deleted and it does not sync while
  hidden. **Hidden accounts** in Settings brings it back. If every account is hidden they are all
  shown, so you can't lock yourself out.

## Mirror an account (command line)

```bash
GARDEN_USER=... GARDEN_PASS=... GARDEN_DB_PASSPHRASE=... cargo run -p garden_imap --example mirror -- mail.db
```

Defaults to Proton Mail Bridge on 127.0.0.1:1143; use `GARDEN_PROVIDER=gmail` with a Gmail
app password. It only reads: nothing on the server is changed or marked read.

Mail is always stored encrypted; see [docs/SECURITY.md](docs/SECURITY.md) for the security model
and its honest limits.
