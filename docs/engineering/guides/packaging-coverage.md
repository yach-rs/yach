---
title: Packaging coverage
type: reference
updated: 2026-12-08
references:
  - .github/workflows/publish.yaml
  - wrangler.install.jsonc
  - flake.nix
  - pkg/poseidon/packaging/linux/desktop/package-desktop.sh
  - pkg/poseidon/packaging/linux/desktop/PKGBUILD.in
  - pkg/poseidon/packaging/macos/desktop/package-desktop.sh
  - pkg/poseidon/packaging/linux/android/package-android.sh
  - pkg/poseidon/packaging/windows/winget/Yach.Yach.installer.yaml
  - pkg/poseidon/packaging/windows/chocolatey/yach.nuspec
---

# Packaging coverage

One row per packaging mechanism, not per repository or distro release. A build check does not mean the package is published.

| Mechanism | Targets | Build | Distribution |
|---|---|---|---|
| DEB | Debian-family, AOSC, WakeMeOps | ✓ | Signed APT feed at `install.yach.fun/apt/`; DEB on GitHub Releases |
| RPM | Fedora-family, ALT, openSUSE, ROSA | ✓ | Signed DNF feed at `install.yach.fun/rpm/`; signed RPM on GitHub Releases |
| Flatpak | Linux | ✓ | Flathub submission |
| Snap | Linux | ✓ | Snap Store submission |
| AppImage | Linux | ✓ | GitHub Release asset |
| DMG | macOS (Apple Silicon) | ✓ | GitHub Release asset; signing and notarization pending |
| NSIS installer | Windows (x86-64) | ✓ | GitHub Release asset |
| Android APK | Android (arm64) | ✓ | GitHub Release asset for sideloading |
| PKGBUILD | Arch, AUR, Artix, Manjaro | ✓ | GitHub Release assets; generate `.SRCINFO` for AUR submission |
| Nix | Linux, macOS | ✓ | [Yach Cachix cache](https://app.cachix.org/cache/yach); `llm-agents.nix` and Nixpkgs submissions pending |
| Homebrew | macOS | ✓ | Sign and notarize the DMG; add `Casks/yach.rb` to the main repo |
| WinGet | Windows | ✓ | Submit to `winget-pkgs` |
| Chocolatey | Windows | ✓ | Submit to Chocolatey Community Repository |
| Google Play | Android | ✓ | Sign with upload key and upload to Play Console after identity verification |

The next tagged release will use the corrected upload workflow, which takes package versions from the release tag and attaches the files with `SHA256SUMS`. No backfill is planned for `v0.3.2`.

After release upload, CI uses Wrangler to deploy only the signed Linux indexes, package redirects, and public key (`https://install.yach.fun/yach-linux-release.asc`). Give the `packager` job access to the `CF_API_TOKEN` and `CF_ACCOUNT_ID` GitHub Actions secrets. Release packages remain on GitHub.

## Google Play handoff

Build the unsigned release bundle locally after allowing the Android packaging shell:

```sh
make package_android_bundle YACH_PACKAGE_VERSION=0.3.0 YACH_ANDROID_VERSION_CODE=1
```

Use the intended release version and increase the version code for each Play upload. The build checks the Rust library's ELF load segments for 16 KB alignment. The unsigned output is `pkg/poseidon/packaging/linux/android/app/build/outputs/bundle/release/app-release.aab`.

Play Console work is paused until Google completes developer identity verification. Then confirm `me.yach.mobile`, sign the bundle with the upload key, set up Play App Signing, and manually upload to Internal testing. Keep the debug APK for sideloading. Before production, prepare the listing, privacy policy, Data safety answers, and instructions for reviewers to pair with a desktop host. If the account is subject to [Google's personal-account testing requirement](https://support.google.com/googleplay/android-developer/answer/14151465), run the closed test with 12 testers opted in continuously for 14 days.
