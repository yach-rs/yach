---
title: Packaging coverage
type: reference
updated: 2026-12-11
references:
  - .github/workflows/publish.yaml
  - wrangler.apt.jsonc
  - wrangler.yum.jsonc
  - flake.nix
  - pkg/poseidon/packaging/linux/desktop/payload.sh
  - pkg/poseidon/packaging/linux/desktop/PKGBUILD.in
  - pkg/poseidon/packaging/macos/desktop/package-desktop.sh
  - pkg/poseidon/packaging/macos/desktop/distribute-homebrew.sh
  - pkg/poseidon/packaging/linux/android/build-android.sh
  - pkg/poseidon/packaging/linux/android/package-android.sh
  - pkg/poseidon/packaging/windows/winget/Yach.Yach.installer.yaml
  - pkg/poseidon/packaging/windows/chocolatey/yach.nuspec
---

# Packaging coverage

One row per packaging mechanism. A Build check means packaging is in place. A Distribution check means no internal distribution work remains. External submissions are tracked separately.

| Mechanism | Targets | Build | Distribution | Distribution submissions and Todos |
|---|---|---|---|---|
| DEB | Debian-family, x86-64 | ✓ | ✓ | — |
| RPM | RPM-based Linux, x86-64 | ✓ | ✓ | — |
| PKGBUILD | Arch-based Linux, x86-64 | ✓ | ✓ | CI prepares `PKGBUILD` and `.SRCINFO`; register the SSH key and enable AUR pushes when registration reopens |
| Flatpak | Linux (x86-64) | ✓ | ✓ | Submit to Flathub |
| Snap | Linux (x86-64) | ✓ | ✓ | Submit to the Snap Store |
| AppImage | Linux (x86-64) | ✓ | ✓ | — |
| DMG | macOS (Apple Silicon) | ✓ | ✓ | — |
| Homebrew | macOS (Apple Silicon) | ✓ | ✓ | — |
| NSIS installer | Windows (x86-64) | ✓ | ✓ | — |
| WinGet | Windows (x86-64) | ✓ | ✓ | Submit to `winget-pkgs` |
| Chocolatey | Windows (x86-64) | ✓ | ✓ | Submit to the Chocolatey Community Repository |
| Android APK | Android (arm64) | ✓ | ✓ | — |
| Google Play | Android (arm64) | ✓ | ✓ | Continue rollout |
| Nix | Linux (x86-64), macOS (Apple Silicon) | ✓ | ✓ | Submit to `llm-agents.nix` and Nixpkgs |
| iOS | iPhone (arm64) | CI disabled | No IPA distribution | — |

The macOS app is ad-hoc signed, not notarized. The Windows installer ships unsigned.

Release CI runs in three stages: `build-*` jobs (environment `builder`) produce binaries and push Nix builds to Cachix; `package-*` jobs (environment `packager`) upload packages and `.sha256` files to the release; `distribute-*` jobs (environment `distributor`) publish `SHA256SUMS`, deploy the signed APT and yum/DNF feeds, update the Homebrew tap with a GitHub App token, and upload the Play bundle. The Linux feeds serve signed indexes, redirects and the public key; packages stay on GitHub Releases.
