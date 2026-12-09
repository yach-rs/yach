---
title: Install Yach
type: guide
updated: 2026-12-08
references:
  - .github/workflows/publish.yaml
  - Makefile
  - flake.nix
  - pkg/poseidon/packaging/linux/desktop/package-desktop.sh
  - pkg/poseidon/packaging/macos/desktop/package-desktop.sh
  - pkg/poseidon/packaging/linux/android/package-android.sh
---

# Install Yach

Open [GitHub Releases](https://github.com/yach-rs/yach/releases/latest) and choose an asset for your platform. File availability varies by release. If an asset is missing, check the matching [Publish run](https://github.com/yach-rs/yach/actions/workflows/publish.yaml) for a workflow artifact ZIP, or build from source. Extract the ZIP before installing.

## Linux (x86-64)

Replace `<version>` with the version in the downloaded filename. The Linux binary uses an Ubuntu 24.04 build baseline; the AppImage does not lower its glibc requirement.

| Package | Install or run |
|---|---|
| AppImage | Mark `yach-<version>-linux-x86_64.AppImage` executable and open it. |
| DEB | Run `sudo apt install ./yach-<version>-linux-x86_64.deb`. |
| RPM | Run `sudo dnf install ./yach-<version>-linux-x86_64.rpm`. |
| Flatpak bundle | Run `flatpak install --user ./yach-<version>-linux-x86_64.flatpak`. |
| Snap bundle | Run `sudo snap install --dangerous --classic ./yach-<version>-linux-x86_64.snap` only for a file you trust. |

The local Snap file uses classic confinement, and `--dangerous` permits installation without a store signature. APT and DNF repository feeds are not available yet.

## macOS (Apple Silicon)

Open `yach-<version>-macos-arm64.dmg` and drag `Yach.app` into Applications. The current packaging workflow does not sign or notarize the app. A Homebrew cask is not available yet.

## Windows (x86-64)

Run `yach-<version>-windows-x86_64.exe`. If it isn't attached to the release, check the Windows workflow artifact ZIP.

## Nix

The flake defines a source package for `x86_64-linux` and `aarch64-darwin`. Cachix is not configured. From a checkout containing the package definition, run:

```sh
nix build .#yach
```

Launch with `./result/bin/yach`. On macOS the build also places the bundle at `result/Applications/Yach.app`. For nix-darwin, add the Yach flake as an input and select its `packages.aarch64-darwin.yach` in `environment.systemPackages`.

## Build the desktop app from source

Install Nix with flakes enabled, direnv, and Make. From the repository root:

```sh
direnv allow
make build_desktop
```

Launch `./target/release/yach` on Linux or macOS, or `target\release\yach.exe` on Windows. On Windows, use native Rust/MSVC and run `make build_desktop DESKTOP_ENV=` instead of the direnv commands above.

## Android companion

Download `yach-<version>-android-arm64.apk` from GitHub Releases, or build the arm64 debug APK from the repository root on Linux with Nix, direnv, and Make:

```sh
direnv allow pkg/poseidon/packaging/linux/android
make package_android
```

Find the APK at `pkg/poseidon/packaging/linux/android/app/build/outputs/apk/debug/app-debug.apk`. Transfer it to the phone and open it there to install. The project does not currently publish an iOS IPA.

## Other distribution channels

These channels do not currently offer an official Yach install. Use the downloads or source instructions above in the meantime.

| Channel | Package or distribution mechanism |
|---|---|
| APT and YUM/DNF feeds | Signed indexes for DEB and RPM downloads; local package files are separate from the feeds. |
| Flathub and Snap Store | Store listings for Flatpak and Snap; local bundles do not require a Yach store listing. |
| Homebrew, MacPorts | macOS cask and Portfile, respectively. |
| WinGet, Chocolatey, Scoop | WinGet and Scoop manifests, plus a Chocolatey package for the Windows installer. |
| Cachix, Nixpkgs, `llm-agents.nix` | Binary cache and downstream Nix package sets; separate from building our flake. |
| Arch, AUR, Artix, Manjaro | `PKGBUILD` / `makepkg`. |
| Alpine, Chimera Linux | Alpine `APKBUILD` and Chimera cports recipes. |
| aerynOS, Chromebrew | Boulder/Stone and Chromebrew recipes. |
| CRUX, Exherbo, Gentoo/GURU, LiGurOS | CRUX ports, exheres, and Portage ebuilds. |
| FreeBSD Ports, pkgsrc, Ravenports | Native ports and package recipes. |
| Solus, stal/IX, T2 SDE, Void Linux | eopkg, IX, T2, and XBPS recipes. |
| ALT, openSUSE, ROSA | Downstream RPM packages. |
| AOSC, WakeMeOps | Downstream DEB packages. |
| Termux | Native Termux DEB; the Android APK is not a substitute. |

## Related

- [Packaging coverage](packaging-coverage.md)
