---
title: Packaging coverage
type: reference
updated: 2026-12-10
references:
  - .github/workflows/publish.yaml
  - wrangler.apt.jsonc
  - wrangler.yum.jsonc
  - flake.nix
  - pkg/poseidon/packaging/linux/desktop/payload.sh
  - pkg/poseidon/packaging/linux/desktop/PKGBUILD.in
  - pkg/poseidon/packaging/macos/desktop/package-desktop.sh
  - pkg/poseidon/packaging/linux/android/build-android.sh
  - pkg/poseidon/packaging/linux/android/package-android.sh
  - pkg/poseidon/packaging/windows/winget/Yach.Yach.installer.yaml
  - pkg/poseidon/packaging/windows/chocolatey/yach.nuspec
---

# Packaging coverage

One row per packaging mechanism, not per repository or distro release. A build check does not mean the package is published.

| Mechanism | Targets | Build | Distribution |
|---|---|---|---|
| DEB | Debian-family, AOSC, WakeMeOps | ✓ | ✓ |
| RPM | Fedora-family, ALT, openSUSE, ROSA | ✓ | ✓ |
| PKGBUILD | Arch, AUR, Artix, Manjaro | ✓ | GitHub Release assets; generate `.SRCINFO` for AUR submission |
| Flatpak | Linux | ✓ | Submit to Flathub |
| Snap | Linux | ✓ | Submit to Snap Store |
| AppImage | Linux | ✓ | ✓ |
| DMG | macOS (Apple Silicon) | ✓ | ✓ |
| Homebrew | macOS (Apple Silicon) | ✓ | Sign and notarize the DMG; add `Casks/yach.rb` to the main repo |
| NSIS installer | Windows (x86-64) | ✓ | ✓ |
| WinGet | Windows | ✓ | Submit to `winget-pkgs` |
| Chocolatey | Windows | ✓ | Submit to Chocolatey Community Repository |
| Android APK | Android (arm64) | ✓ | ✓ |
| Google Play | Android (arm64) | ✓ | ✓ (Play Console rollout in progress) |
| Nix | Linux, macOS | ✓ | Submit to `llm-agents.nix` and Nixpkgs |

Release CI runs in three stages: `build-*` jobs (environment `builder`) produce raw binaries; one `package-*` job per format (environment `packager`) uploads its package and `.sha256` to the release; `distribute-*` jobs (environment `distributor`) publish `SHA256SUMS`, deploy the signed APT and yum/DNF feeds with Wrangler, and upload the Play bundle. Each feed serves only its signed indexes, redirects and the public key; packages stay on GitHub Releases.

## Google Play handoff

`me.yach.mobile` is on Play with Play App Signing, and v0.3.10 (code 2) was uploaded manually. Release CI's `package-aab` job signs the bundle with the upload key (`make sign_aab`) and attaches it to the release; `distribute-play` uploads it as draft releases to Internal and Closed testing (Play only accepts drafts until the app's first release passes review). Keep the debug APK for sideloading. Before production, prepare the listing, privacy policy, Data safety answers, and instructions for reviewers to pair with a desktop host. If the account is subject to [Google's personal-account testing requirement](https://support.google.com/googleplay/android-developer/answer/14151465), run the closed test with 12 testers opted in continuously for 14 days.
