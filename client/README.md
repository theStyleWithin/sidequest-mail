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

## Run it from a USB stick or external drive

Copy the program to the drive and put an empty file called `portable.txt` beside it. Everything
(mailbox, key file, settings) is then kept in a `sidequest-data/` folder on that drive, and nothing
is written to the computer it is plugged into. Without that file, data goes in the usual per-user
folder (`~/.local/share/sidequest-mail` on Linux).

Works on btrfs, ext4, xfs, f2fs, ZFS, exFAT and NTFS. FAT32 works too, but its 4 GB file limit caps the
mailbox size (the app warns you). Drives without Unix permissions are fine; the app just can't
restrict the files there, so use a passphrase. On btrfs a new data folder is marked no-copy-on-write
so the database doesn't fragment (best effort). Pass `GARDEN_DEMO=1` for demo data.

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
