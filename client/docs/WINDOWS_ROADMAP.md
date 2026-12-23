# Windows road map

Linux comes first. Windows is built from the same code and ships as an **installer** and a **portable
build**, but nobody has run those on a real Windows machine yet, so treat 0.1 on Windows as a preview.

## Where it stands (0.1)

- The code compiles for Windows (checked with a cross-compile). The paths code already knows `%APPDATA%`.
- CI (`.github/workflows/release.yml`) builds on `windows-latest`:
  - `SidequestMail-<version>-setup.exe`: Inno Setup installer, per-user by default, no admin needed, optional
    desktop shortcut. Uninstalling never deletes your mailbox.
  - `SidequestMail-<version>-portable.exe` and a `.zip`: a program with "portable" in its file name keeps all its
    data in a `sidequest-data` folder beside it (a USB stick leaves nothing on the PC).
- Not done yet: the exe has no embedded icon, neither file is code-signed (Windows SmartScreen will warn),
  and Proton Mail Bridge for Windows hasn't been tried with it.

## Milestones

1. **First real run.** Someone installs the setup exe and the portable exe on Windows 10 and 11, adds a Gmail
   account and a Proton Bridge account, and reports what breaks. Fix the bugs. Embed the icon in the exe.
2. **Windows details.** Right default folders, drive detection for the data-location screen (NTFS/exFAT), file
   permissions on the key file (Windows has no `chmod`; use per-user ACLs), high-DPI scaling, window icon.
3. **Trust.** Reproducible builds, published checksums (already attached to releases), and code signing if the
   project can afford a certificate (SignPath's free open-source program is the likely route). Until then the
   SmartScreen warning is expected and is explained in the release notes.
4. **Distribution.** A winget manifest and a Scoop manifest (hand-off files, like the AUR and Flatpak ones). No
   Microsoft Store and no auto-updater: the app has no update server by design.
5. **macOS** is after Windows, on the same terms.

## Principles that don't change

No telemetry, no update checks, no account. Portable mode must leave nothing outside its folder.
