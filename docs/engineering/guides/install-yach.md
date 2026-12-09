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

The flake provides Yach for `x86_64-linux` and `aarch64-darwin`. No token is needed to download from the public [Yach Cachix cache](https://app.cachix.org/cache/yach).

### Install from a NixOS or nix-darwin flake

Add Yach to your existing `flake.nix` inputs:

```nix
inputs.yach.url = "github:yach-rs/yach";
```

Pass `inputs` to your system modules with `specialArgs = { inherit inputs; };` if you don't already. In a system module that receives `{ inputs, pkgs, ... }`, add the package and configure the cache URL and public signing key:

```nix
nix.settings = {
  extra-substituters = [ "https://yach.cachix.org" ];
  extra-trusted-public-keys = [ "yach.cachix.org-1:6tg0OCOsSqHff/DTv1DcJVCtyEZtNtr1y1LWlRPyPCw=" ];
};
environment.systemPackages = [ inputs.yach.packages.${pkgs.stdenv.hostPlatform.system}.yach ];
```

Apply your system configuration. If the cache is not yet trusted by your Nix daemon, the first rebuild may compile from source. Subsequent builds use the cache when it has a matching package.

### Install into a Nix profile

If you don't manage your packages declaratively, add the cache and install into your profile:

```sh
cachix use yach
nix profile install github:yach-rs/yach#yach
```

Pin a release by using `github:yach-rs/yach/<release-tag>#yach` instead.

### Build a local Nix checkout

From a checkout containing the package definition, run:

```sh
nix build .#yach
```

Launch with `./result/bin/yach`. On macOS the build also places the bundle at `result/Applications/Yach.app`.

If the cache has no build for that revision and platform, Nix builds it from source.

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

## Related

- [Packaging coverage](packaging-coverage.md)
