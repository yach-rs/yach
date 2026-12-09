# Sourced by the Linux package scripts: stages the binary, launcher and icon.
set -euo pipefail

version=${YACH_PACKAGE_VERSION:?}
packaging=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
dist=$PWD/dist
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$dist"
output="$dist/yach-$version-linux-x86_64"
payload="$stage/payload"
binary="$payload/usr/bin/yach"
desktop="$payload/usr/share/applications/me.yach.desktop"
icon="$payload/usr/share/icons/hicolor/scalable/apps/me.yach.svg"

install -Ds -m 755 "${CARGO_TARGET_DIR:-target}/x86_64-unknown-linux-gnu/release/yach" "$binary"
install -D -m 644 "$packaging/me.yach.desktop" "$desktop"
install -D -m 644 pkg/content/logos/yach_mark_dark.svg "$icon"
desktop-file-validate "$desktop"
elf=$(readelf -l -d "$binary")
if [[ "$elf" == *'/nix/store/'* ]]; then
    echo 'The Linux binary has a Nix store load path' >&2
    exit 1
fi
