# Packaging

Everything needed to build and hand off Sidequest Mail packages. **Nothing here is uploaded anywhere by the
project.** The AUR and Flathub files are ready for anyone in the community who wants to publish them.

| Folder | What | Status |
|---|---|---|
| `linux/` | Old-glibc build container, AppImage + tarball builder, `.desktop` file, AppStream metainfo | Built and run here; AppImage launches, binary loads on Debian 10/12, Fedora, Arch, AlmaLinux 8 |
| `windows/` | Inno Setup script (setup exe); portable build is made by CI | Compiles (cross-check); **never run on Windows** |
| `aur/` | `sidequest-mail` (from source) and `sidequest-mail-bin` PKGBUILDs | Bash-syntax checked only; **never run through makepkg** |
| `flatpak/` | Flathub manifest, `cargo-sources.json` (generated from Cargo.lock) | **Never built with flatpak-builder** |
| `assets/` | Icon (SVG, PNGs, ICO) drawn by `make-icon.py` | Done |

## Build the Linux files

```bash
cd client
packaging/linux/build-binary.sh     # needs Docker; builds against glibc 2.27
packaging/linux/build-appimage.sh   # writes dist/*.AppImage, dist/*.tar.gz, dist/SHA256SUMS-linux
```

All release files are built by the `release` workflow when a release is **published** on GitHub. It attaches
the AppImage, tarball, Windows files and checksums to that same release. To release: make sure the commit you
tag contains `.github/workflows/release.yml` (merge to `main` first), then Releases > Draft a new release,
create the tag `v<version>` on that branch, and Publish. Watch the Actions tab; the files appear on the release
when the jobs finish. If the Windows job fails, the Linux files are still not attached (the publish step waits
for both), so fix and re-run the workflow from the Actions tab.

## Handing off to the AUR

1. Publish a GitHub release `v<version>` (the AppImage workflow also produces the tarball the `-bin` package uses).
2. In `aur/sidequest-mail` and `aur/sidequest-mail-bin`: run `updpkgsums`, test with `makepkg -si`, then
   `makepkg --printsrcinfo > .SRCINFO`, and push both files to the AUR git repo for that package name.
3. The licence is the project's own (REE 2.0), so it is declared `custom:REE-2.0` and installed to
   `/usr/share/licenses`.

## Handing off to Flathub

1. Make sure the tag in `flatpak/io.github.theStyleWithin.SidequestMail.yml` exists; regenerate `cargo-sources.json`
   with `python3 flatpak-cargo-generator.py ../../Cargo.lock -o cargo-sources.json` if `Cargo.lock` changed.
2. Test: `flatpak-builder --user --install --force-clean build-dir io.github.theStyleWithin.SidequestMail.yml`.
3. Submit to <https://github.com/flathub/flathub> following their app-submission guide.
4. **Heads up:** the REE licence is not on the SPDX/OSI list. Flathub reviewers may ask about it, and the
   metainfo declares it as `LicenseRef-REE-2.0`. The sandbox gives the app network access only, no file access.

## Linux notes

- AppImages need FUSE 2 (`libfuse2` / `fuse2`). Without it: `./SidequestMail-*.AppImage --appimage-extract-and-run`.
- The program loads X11/Wayland/OpenGL from your system at run time (so it matches your graphics driver).
- Portable mode: put an empty `portable.txt` beside the program (or beside the `.AppImage`).
