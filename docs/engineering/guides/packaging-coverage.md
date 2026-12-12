---
title: Packaging coverage
type: reference
updated: 2026-12-12
references:
  - .github/workflows/main.yaml
  - pkg/poseidon/packaging/linux/desktop/release.sh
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
| PKGBUILD | Arch-based Linux, x86-64 | ✓ | ✓ | Submit to the AUR |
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
| iOS | iPhone (arm64) | Unsigned CI archive | No IPA distribution | — |

The macOS app is ad-hoc signed, not notarized. The Windows installer ships unsigned.

## Release sequence

1. Merge the workspace version bump into `main`. Land validates the commit and builds the desktop binaries, Android library and unsigned iOS archive in parallel. Android shares the Linux Rust cache; iOS shares the macOS cache. Windows has its own cache.
2. Wait for Land to succeed. Run `VERSION=x.y.z make release` from that exact commit. Both the release command and Publish require a complete set of artifacts from one successful push to `main` matching the commit and version. Artifacts last 30 days. GitHub allows **Re-run all jobs** only within 30 days of the original run, so rebuild before expiry if needed.
3. Publish packages the stored binaries. It builds the Linux and macOS Nix packages at release time and pushes them to Cachix. The unsigned iOS archive stays in Land. Distribution publishes `SHA256SUMS`, deploys the signed APT and yum/DNF feeds, updates the Homebrew tap and uploads the Play bundle. The Linux feeds serve signed indexes, redirects and the public key; packages stay on GitHub Releases.
