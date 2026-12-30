#!/usr/bin/env bash
source "$(dirname -- "${BASH_SOURCE[0]}")/payload.sh"

lib_dir=/usr/lib/x86_64-linux-gnu
sed -i 's|^Icon=.*|Icon=${SNAP}/usr/share/icons/hicolor/scalable/apps/me.yach.svg|' "$desktop"

# Bundle the runner's libraries instead of stage-packages: Snapcraft cannot resolve
# stage-packages on amd64v3 Ubuntu 26.04 hosts (canonical/craft-parts#1796).
# Yach loads several of these at runtime, so list them and add their dependencies.
# glibc and the C++ runtime come from the core26 base.
mkdir -p "$payload$lib_dir" "$stage/snap" "$stage/snap-output"
roots=("$binary")
for library in libdbus-1.so.3 libfontconfig.so.1 libfreetype.so.6 libudev.so.1 libvulkan.so.1 \
    libwayland-client.so.0 libX11.so.6 libxcb.so.1 libxcb-render.so.0 libxcb-shape.so.0 \
    libxcb-xfixes.so.0 libxkbcommon.so.0 libxkbcommon-x11.so.0 libasound.so.2; do
    roots+=("$lib_dir/$library")
    install -m 644 "$lib_dir/$library" "$payload$lib_dir/$library"
done
ldd "${roots[@]}" |
    awk '$3 ~ /^\// { print $3 }' |
    grep -Ev '/(ld-linux-x86-64|libc|libm|libdl|librt|libpthread|libresolv|libutil|libgcc_s|libstdc\+\+)\.so' |
    sort -u |
    while read -r library; do
        install -m 644 "$library" "$payload$lib_dir/$(basename -- "$library")"
    done

cat > "$stage/snap/snapcraft.yaml" <<EOF
name: yach
base: core26
version: '$version'
summary: The loop orchestrator for those who craft code
description: Keep the coding agents you already trust—works with any harness that speaks ACP. Run reusable workflows, clean stage context, and reviewable changes on your own machines, with no cloud or accounts.
grade: devel
confinement: classic
platforms:
  amd64:
apps:
  yach:
    command: usr/bin/yach
    desktop: usr/share/applications/me.yach.desktop
parts:
  yach:
    plugin: dump
    source: payload
    # Points the binary at the core26 loader and the bundled libraries.
    build-attributes: [enable-patchelf]
EOF

(cd "$stage" && /snap/bin/snapcraft pack --destructive-mode --output snap-output)
mv -- "$stage"/snap-output/yach_*.snap "$output.snap"
unsquashfs -ll "$output.snap" usr/bin/yach meta/snap.yaml
