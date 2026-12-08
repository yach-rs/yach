---
title: Packaging coverage
type: reference
updated: 2026-12-08
references:
  - .github/workflows/publish.yaml
  - flake.nix
  - pkg/poseidon/packaging/linux/desktop/package-desktop.sh
  - pkg/poseidon/packaging/macos/desktop/package-desktop.sh
---

# Packaging coverage

One row per packaging mechanism, not per repository or distro release. A check marks a completed build, not upstream availability.

| Mechanism | Targets | Build |
|---|---|---|
| DEB | Debian-family, AOSC, WakeMeOps | ✓ |
| RPM | Fedora-family, ALT, openSUSE, ROSA | ✓ |
| Flatpak | Linux | ✓ |
| Snap | Linux | ✓ |
| AppImage | Linux | Recipe wired into Linux packaging |
| Boulder / Stone | aerynOS | `stone.yaml` |
| Alpine APK | Alpine | `APKBUILD` and musl support |
| Chimera cports | Chimera Linux | `template.py` and musl support |
| PKGBUILD | Arch, AUR, Artix, Manjaro | `PKGBUILD` and `.SRCINFO` |
| Chromebrew | ChromeOS | Ruby recipe |
| CRUX ports | CRUX | `Pkgfile` |
| Exherbo exheres | Exherbo | `.exheres-0` recipe |
| FreeBSD Ports | FreeBSD | Desktop port and Ports recipe |
| Portage | Gentoo, GURU, LiGurOS | Ebuild and `Manifest` |
| Homebrew | macOS | Cask for the existing DMG |
| MacPorts | macOS | `Portfile` and app bundling |
| Nix | Linux, macOS | Linux and Apple Silicon derivations; Cachix setup pending |
| pkgsrc | pkgsrc hosts | Package recipe |
| Ravenports | Ravenports hosts | Port recipe |
| Solus eopkg | Solus | `package.yml` |
| IX | stal/IX | IX recipe |
| T2 SDE | T2 | `.desc` recipe |
| Termux | Android / Termux | Native port and `build.sh` |
| XBPS | Void Linux | `xbps-src` template |
| WinGet | Windows | YAML manifests |
| Chocolatey | Windows | `.nuspec` and installer scripts |
| Scoop | Windows | JSON manifest |
