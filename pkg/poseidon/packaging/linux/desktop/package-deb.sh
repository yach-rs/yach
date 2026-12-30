#!/usr/bin/env bash
source "$(dirname -- "${BASH_SOURCE[0]}")/payload.sh"

mkdir -p "$payload/DEBIAN"
cat > "$payload/DEBIAN/control" <<EOF
Package: yach
Version: $version
Architecture: amd64
Maintainer: Yach
Section: devel
Priority: optional
Depends: git, libc6 (>= 2.43), libgcc-s1, libstdc++6, libdbus-1-3, libfontconfig1, libfreetype6, libudev1, libvulkan1, libwayland-client0, libx11-6, libxcb1, libxcb-render0, libxcb-shape0, libxcb-xfixes0, libxkbcommon0, libxkbcommon-x11-0, libasound2
Description: The loop orchestrator for those who craft code
 Keep the coding agents you already trust—works with any harness that speaks
 ACP. Run reusable workflows, clean stage context, and reviewable changes on
 your own machines, with no cloud or accounts.
EOF
dpkg-deb --root-owner-group --build "$payload" "$output.deb"
dpkg-deb --contents "$output.deb"
