---
title: Install Yach
type: guide
updated: 2026-12-11
references:
  - .github/workflows/publish.yaml
  - Makefile
  - flake.nix
  - pkg/poseidon/packaging/linux/desktop/payload.sh
  - pkg/poseidon/packaging/linux/desktop/distribute-apt.sh
  - pkg/poseidon/packaging/linux/desktop/distribute-dnf.sh
  - pkg/poseidon/packaging/macos/desktop/package-desktop.sh
  - pkg/poseidon/packaging/linux/android/package-android.sh
---

# Install Yach

Open [GitHub Releases](https://github.com/yach-rs/yach/releases) and choose an asset for your platform. Not every release has every package. If yours is missing, check earlier releases or build from source.

## macOS (Apple Silicon)

Install from the [Yach Homebrew tap](https://github.com/yach-rs/homebrew-tap):

```sh
brew install --cask yach-rs/tap/yach
```

Or open `yach-<version>-macos-arm64.dmg` and drag `Yach.app` into Applications. The app is not currently notarized, so either install method may require manual approval on first launch.

## Linux (x86-64)

The release DEB and RPM require glibc 2.43 or newer. Check your distribution before adding a repository.

### APT: Debian, Ubuntu and derivatives

Add the signed repository once; `apt upgrade` then keeps Yach current.

```sh
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://apt.yach.fun/yach-linux-release.asc | sudo tee /etc/apt/keyrings/yach.asc > /dev/null
sudo tee /etc/apt/sources.list.d/yach.sources > /dev/null <<'EOF'
Types: deb
URIs: https://apt.yach.fun/
Suites: ./
Signed-By: /etc/apt/keyrings/yach.asc
EOF
sudo apt update
sudo apt install yach
```

Alternatively, download the latest release and run `sudo apt install ./yach-<version>-linux-x86_64.deb`.

### DNF and yum: Fedora, RHEL and derivatives

```sh
sudo tee /etc/yum.repos.d/yach.repo > /dev/null <<'EOF'
[yach]
name=Yach
baseurl=https://yum.yach.fun/
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=https://yum.yach.fun/yach-linux-release.asc
EOF
sudo dnf install yach
```

On systems that use yum, run `sudo yum install yach` with the same repository file.

Alternatively, download the latest release and run `sudo dnf install ./yach-<version>-linux-x86_64.rpm`.

### Zypper: openSUSE and derivatives

```sh
sudo rpm --import https://yum.yach.fun/yach-linux-release.asc
sudo zypper addrepo --gpgcheck https://yum.yach.fun/ yach
sudo zypper install yach
```

Both repositories are signed with the same key. Its public half is also in the repository at `pkg/poseidon/packaging/linux/desktop/yach-linux-release.asc`.

### Other Linux release files

Replace `<version>` with the version in the downloaded filename.

| Package | Install or run |
|---|---|
| AppImage | Mark `yach-<version>-linux-x86_64.AppImage` executable and open it. |
| Flatpak | Run `flatpak install --user ./yach-<version>-linux-x86_64.flatpak`. |
| Snap | Run `sudo snap install --dangerous --classic ./yach-<version>-linux-x86_64.snap` only for a file you trust. |

The local Snap file uses classic confinement, and `--dangerous` permits installation without a store signature.

## Windows (x86-64)

Run `yach-<version>-windows-x86_64.exe`. The installer is unsigned, so Windows may show an unknown-publisher warning.

## Android (arm64)

Download `yach-<version>-android-arm64.apk` from the most recent GitHub release that includes one. Open it on your phone to install **Yach Debug**, which can coexist with the Google Play build.

Google Play distribution is limited to testing tracks. Get in touch if you'd like to join.

## Nix

The flake provides Yach for `x86_64-linux` and `aarch64-darwin`.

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

## Build the Android app from source

Build the arm64 debug APK from the repository root on Linux with Nix, direnv, and Make:

```sh
direnv allow pkg/poseidon/packaging/linux/android
make build_android
make package_android
```

Find the APK at `pkg/poseidon/packaging/linux/android/app/build/outputs/apk/debug/app-debug.apk`. Transfer it to the phone and open it there to install.

## Related

- [Packaging coverage](packaging-coverage.md)
