---
title: Packaging coverage
type: reference
updated: 2026-12-09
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
| DEB | Debian-family, AOSC, WakeMeOps | ✓ | Signed APT feed at `apt.yach.fun`; DEB on GitHub Releases |
| RPM | Fedora-family, ALT, openSUSE, ROSA | ✓ | Signed yum/DNF feed at `yum.yach.fun`; signed RPM on GitHub Releases |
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
| Google Play | Android | ✓ | CI signs the bundle and uploads it to the Internal testing track; promote to production in Play Console |

Release CI runs in three stages: `build-*` jobs (environment `builder`) produce raw binaries; one `package-*` job per format (environment `packager`) uploads its package and `.sha256` to the release; `distribute-*` jobs (environment `distributor`) publish `SHA256SUMS` and deploy the signed APT and yum/DNF feeds with Wrangler. Each feed serves only its signed indexes, redirects and the public key; packages stay on GitHub Releases.

## Google Play handoff

Build the unsigned release bundle locally after allowing the Android packaging shell:

```sh
make build_android
make package_android_bundle YACH_PACKAGE_VERSION=0.3.10
```

The Play version code is derived from the version: `MAJOR*1000000 + MINOR*1000 + PATCH` (0.3.10 is 3010), so minor and patch stay below 1000. The build checks the Rust library's ELF load segments for 16 KB alignment. The unsigned output is `pkg/poseidon/packaging/linux/android/app/build/outputs/bundle/release/app-release.aab`.

`me.yach.mobile` is on Play with Play App Signing, and v0.3.10 (code 2) was uploaded manually. Release CI's `package-aab` job signs the bundle with the upload key (`make sign_aab`) and attaches it to the release; `distribute-play` uploads it to Internal testing. Keep the debug APK for sideloading. Before production, prepare the listing, privacy policy, Data safety answers, and instructions for reviewers to pair with a desktop host. If the account is subject to [Google's personal-account testing requirement](https://support.google.com/googleplay/android-developer/answer/14151465), run the closed test with 12 testers opted in continuously for 14 days.
