# Open Garden (sandbox)

An empty starting point for a new open-garden software project.
Open garden = the opposite of a walled garden: open formats, no lock-in,
user-owned data, interoperable by default.

> Status: early. Rust core with a SQLite store and swappable themes; no IMAP yet.
> Build and test: `cargo test`.

## Layout

- `docs/`  – vision, principles, decisions (see `docs/PRINCIPLES.md`)
- `src/`   – Rust core (`store`, `theme`)
- `imap/`  – IMAP transport and a `mirror` example command
- `ui/`    – desktop UI (egui): accounts, folders, message list, reader, compose, theme switcher
- `themes/` – swappable TOML themes
- `tests/` – tests

## Next steps

1. Decide what the project actually is and fill in `docs/VISION.md`.
2. Pick a stack and add build/test commands here.
3. Choose a license (none added yet on purpose).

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

## Mirror an account (command line)

```bash
GARDEN_USER=... GARDEN_PASS=... GARDEN_DB_PASSPHRASE=... cargo run -p garden_imap --example mirror -- mail.db
```

Defaults to Proton Mail Bridge on 127.0.0.1:1143; use `GARDEN_PROVIDER=gmail` with a Gmail
app password. It only reads: nothing on the server is changed or marked read.

Mail is always stored encrypted; see [docs/SECURITY.md](docs/SECURITY.md) for the security model
and its honest limits.
