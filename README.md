# Sidequest Mail

> Your inbox is not a raid boss. Treat it like a side quest.

A private, offline-first email client for people who care about privacy, and for gamers who'd like
their inbox to look less like a spreadsheet. It keeps your mail in an **encrypted mailbox on your own
computer**, works with **Proton Mail** (through Proton Mail Bridge) and **Gmail** (with an app password),
and talks to nothing except your mail provider.

**No account. No telemetry. No update server. No Discord or social media hooks.**
Licensed under the [REE Open Source License 2.0](LICENSE).

> **Status: version 0.1, early.** Linux first. It has been tested against local test servers and fake
> providers, but **not yet against real Gmail or Proton Mail accounts**. Expect rough edges, keep your
> real mail at your provider (the app never deletes it), and please report what you find.

## See it

*Screenshots of the real app (Synthwave theme) with invented mail: nobody real, nothing sent anywhere.*

![The scam checker warning about a fake PayPal message, with a Verified tag on a real receipt](client/docs/screenshots/scam-warning.png)

<table>
<tr>
<td width="50%"><img src="client/docs/screenshots/ad-scrubber.png" alt="A newsletter with its ad and tracker removed, and a Show original button"><br><sub><b>Ad and tracker scrubber.</b> It says what it removed, and one click shows the original.</sub></td>
<td width="50%"><img src="client/docs/screenshots/compose.png" alt="The compose window, saved as a draft while offline"><br><sub><b>Offline compose.</b> Write freely; it's kept as a draft until you go online.</sub></td>
</tr>
<tr>
<td colspan="2"><img src="client/docs/screenshots/settings.png" alt="Settings: accounts with Hide, Eject, Sign in again and Remove; reading options"><br><sub><b>Settings.</b> Hide, eject or remove an account; turn the scrubber on or off.</sub></td>
</tr>
</table>

### Seven themes

Same app, seven looks. Pick one from the top bar. Full-size shots: [Synthwave](client/docs/screenshots/themes/synthwave.png),
[Fantasy RPG](client/docs/screenshots/themes/fantasy-rpg.png), [Retro Console](client/docs/screenshots/themes/retro-console.png),
[Terminal Hacker](client/docs/screenshots/themes/terminal-hacker.png), [Cyberpunk](client/docs/screenshots/themes/cyberpunk.png),
[Kawaii Boba Tea](client/docs/screenshots/themes/kawaii-boba-tea.png), [Minimalist](client/docs/screenshots/themes/minimalist.png).

![Synthwave, Fantasy RPG, Retro Console, Terminal Hacker, Cyberpunk, Kawaii Boba Tea and Minimalist themes](client/docs/screenshots/themes-gallery.png)

Even the folder names change with the theme (Fantasy RPG calls the inbox the *Quest Log*).

## What it does today

- **Your mail, on your machine.** Mail is mirrored into one encrypted file (SQLCipher). Add a
  passphrase (Argon2id) or use a key file. It locks itself after 15 idle minutes (you choose).
- **Offline first.** A top-bar switch sets Offline or Online. Offline, nothing connects. Online, each
  account syncs in the background, and new mail appears the moment the server says so (IMAP IDLE).
- **Gmail and Proton Mail.** Gmail with an app password; Proton through the official Bridge app.
  Read, write, reply, send. Drafts stay in step with your provider's Drafts folder, both ways.
- **Scam and spoof checker.** Flags look-alike domains, fake "PayPal/Amazon/bank/IRS/courier" senders,
  links that lie about where they go, forged sender checks (SPF/DKIM/DMARC), fake support numbers and
  dangerous attachments. Genuine mail from the real company gets a *Verified* tag. About 85 brands.
- **Ad and tracker scrubber.** Strips ads, tracking pixels and tracking parameters out of what you read,
  tells you what it removed, and can show you the original. Remote images, scripts and iframes never load.
- **Honest to your provider.** It signs in the normal way, says plainly who it is (`Sidequest Mail/<version>`)
  and sends only what you wrote. It does not pretend to be another mail program.
- **Account tools.** Eject an account to a single file (and import it back anywhere), or hide accounts
  you don't want in the way. Eject files never contain your password.
- **Portable.** Run it from a USB stick or external drive and all data stays on that drive.
- **Seven game-style themes** (Synthwave, Fantasy RPG, Retro Console, Terminal Hacker, Cyberpunk,
  Kawaii Boba, Minimalist) and a quote engine for the welcome screen.
- **Small and self-contained.** One Rust program. No `unsafe` code. A CI job audits dependencies for
  known vulnerabilities every week.

### What it doesn't do yet

Gmail browser sign-in (OAuth), Outlook / Microsoft 365, Yahoo, iCloud, Fastmail, Tuta (no IMAP, needs its
own connector), and generic IMAP/SMTP accounts are shown as "Coming soon". Mail is shown as plain text
(no rich HTML view). No attachments in drafts. No calendar or contacts.

## Install

Linux is the first-class target. Packages are built on an old glibc (2.27), so one file runs on Debian 10+,
Ubuntu 18.04+, RHEL/Alma/Rocky 8+, Fedora, openSUSE, and Arch-based systems including CachyOS.

| | |
|---|---|
| **AppImage** (any Linux, x86_64) | Download `SidequestMail-<version>-x86_64.AppImage`, `chmod +x` it and run it. If it won't start you need FUSE 2 (`libfuse2` on Debian/Ubuntu, `fuse2` on Arch/CachyOS) or run it with `--appimage-extract-and-run`. |
| **Tarball** | `sidequest-mail-<version>-linux-x86_64.tar.gz`: the program, icon and `.desktop` file. |
| **Windows** (new, untested on real machines) | `SidequestMail-<version>-setup.exe`, or the portable `SidequestMail-<version>-portable.exe` / `.zip`. See the [Windows roadmap](client/docs/WINDOWS_ROADMAP.md). |
| **Arch / Flathub** | Hand-off packages (AUR `PKGBUILD`s and a Flatpak manifest) are ready in [`client/packaging`](client/packaging/README.md) for anyone who wants to publish them. The project itself doesn't upload to any store. |

Releases are attached to the GitHub releases page with checksums. The app never checks for updates on its own.

### Using it

1. Start the app. The first time, it asks where to keep your data. It chooses nothing for you.
2. Set a passphrase if you want one, then **Settings > Accounts > Add an account**.
3. **Gmail:** make an app password (needs 2-Step Verification). **Proton:** install and sign in to Proton
   Mail Bridge, and paste the *Bridge* password, not your Proton one.
4. Flip the switch to **Online**.

### Build from source

```bash
cd client
cargo build --release -p garden_ui     # binary: client/target/release/sidequest-mail
cargo test --workspace
```

On Linux you need a C compiler and Perl (for the bundled SQLCipher/OpenSSL), plus the usual X11/Wayland and
OpenGL libraries at run time. To build the distributable Linux files: `client/packaging/linux/build-binary.sh`
then `client/packaging/linux/build-appimage.sh` (needs Docker).

## Road map

Roughly in order, no dates:

1. **Real-account hardening** *(next)*: test and fix against real Gmail and Proton Bridge accounts.
2. **Gmail browser sign-in** (OAuth, no app password).
3. **More providers**: generic IMAP/SMTP (unlocks Fastmail, iCloud, Yahoo, Outlook with app passwords),
   then Outlook / Microsoft 365 with OAuth. Tuta needs its own connector.
4. **Better reading and writing**: rich HTML view in a sandbox, attachments in drafts, signatures, search across folders.
5. **Windows polish**: tested installer and portable build, code signing if the project can afford it.
   See the [Windows roadmap](client/docs/WINDOWS_ROADMAP.md). macOS comes after.
6. **Packaging**: AUR and Flathub listings if someone from the community takes them on, aarch64 builds.
7. **Sidequest messaging** *(experimental, much later)*: a direct peer-to-peer path between two people who
   both run the app, with no mail provider. See the [messaging roadmap](client/docs/MESSAGING_ROADMAP.md).

## More

- [Security model and its honest limits](client/docs/SECURITY.md)
- [Vision](client/docs/VISION.md), [principles](client/docs/PRINCIPLES.md), [plan](client/docs/PLAN.md)
- [Developer README](client/README.md) (data location, storage limits, command-line mirror)
