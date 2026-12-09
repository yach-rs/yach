#!/usr/bin/env bash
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

package_deb() (
    cd "$stage"
    mkdir -p "$payload/DEBIAN"
    cat > "$payload/DEBIAN/control" <<EOF
Package: yach
Version: $version
Architecture: amd64
Maintainer: Yach
Section: devel
Priority: optional
Depends: git, libc6 (>= 2.39), libgcc-s1, libstdc++6, libdbus-1-3, libfontconfig1, libfreetype6, libudev1, libvulkan1, libwayland-client0, libx11-6, libxcb1, libxcb-render0, libxcb-shape0, libxcb-xfixes0, libxkbcommon0, libxkbcommon-x11-0
Description: The loop orchestrator for those who craft code
 Guide people and coding agents through project work using your existing harnesses.
EOF
    dpkg-deb --root-owner-group --build "$payload" "$output.deb"
    dpkg-deb --contents "$output.deb"
    rm -- "$payload/DEBIAN/control"
    rmdir "$payload/DEBIAN"
)

package_rpm() {
    rpmbuild -bb --nodeps --define "_topdir $stage/rpm" --define "yach_version $version" \
        --define "yach_payload $payload" "$packaging/yach.spec"
    mv -- "$stage"/rpm/RPMS/x86_64/yach-*.rpm "$output.rpm"
    rpm -qpl "$output.rpm"
}

package_arch() {
    local recipe="$stage/yach-bin" tag=${RELEASE_TAG:-v$version} checksum
    if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || ( $tag != "$version" && $tag != "v$version" ) ]]; then
        printf 'Cannot generate PKGBUILD for package version %s and release tag %s\n' "$version" "$tag" >&2
        return 1
    fi
    tar -czf "$output.tar.gz" -C "$payload" usr
    checksum=$(sha256sum "$output.tar.gz")
    mkdir "$recipe"
    sed -e "s/@VERSION@/$version/g" -e "s/@TAG@/$tag/g" \
        -e "s/@SHA256@/${checksum%% *}/g" "$packaging/PKGBUILD.in" > "$recipe/PKGBUILD"
    tar -czf "$dist/yach-bin-$version-PKGBUILD.tar.gz" -C "$stage" yach-bin
}

package_appimage() {
    local appdir="$stage/Yach.AppDir" archive="$stage/appimage.squashfs" pixels=256
    local lib_dir=${YACH_APPIMAGE_LIB_DIR:?}
    cp -a "$payload" "$appdir"
    install -m 644 "$desktop" "$appdir/me.yach.desktop"
    magick pkg/content/logos/yach_dark_tile.png -resize "${pixels}x${pixels}" "PNG32:$appdir/me.yach.png"
    ln -s me.yach.png "$appdir/.DirIcon"

    # Use the release sysroot's libraries, not whatever happens to be on the builder.
    # Leave glibc and the graphics driver stack to the host.
    mkdir -p "$appdir/usr/lib"
    local library
    for library in libdbus-1.so.3 libfontconfig.so.1 libfreetype.so.6 libudev.so.1 \
        libwayland-client.so.0 libX11.so.6 libxcb.so.1 libxcb-render.so.0 \
        libxcb-shape.so.0 libxcb-xfixes.so.0 libxkbcommon.so.0 libxkbcommon-x11.so.0; do
        install -m 644 "$lib_dir/$library" "$appdir/usr/lib/$library"
    done

    cat > "$appdir/AppRun" <<'EOF'
#!/bin/sh
set -eu
appdir=$(dirname -- "$0")
export LD_LIBRARY_PATH="$appdir/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec "$appdir/usr/bin/yach" "$@"
EOF
    chmod +x "$appdir/AppRun"
    mksquashfs "$appdir" "$archive" -noappend -all-root -no-progress
    # A Type 2 AppImage is the upstream runtime followed by its SquashFS payload.
    cat "${YACH_APPIMAGE_RUNTIME:?}" "$archive" > "$output.AppImage"
    chmod +x "$output.AppImage"
    local offset
    offset=$("$output.AppImage" --appimage-offset)
    unsquashfs -offset "$offset" -cat "$output.AppImage" usr/bin/yach | cmp "$binary" -
}

package_flatpak() {
    local id=me.yach.Yach branch=25.08 remote=https://dl.flathub.org/repo/flathub.flatpakrepo
    local build="$stage/flatpak" repo="$stage/flatpak-repo"
    local runtime=org.freedesktop.Platform sdk=org.freedesktop.Sdk
    flatpak remote-add --user --if-not-exists flathub "$remote"
    flatpak install --user --noninteractive --no-related flathub "$sdk//$branch" "$runtime//$branch"
    flatpak build-init --arch=x86_64 "$build" "$id" "$sdk" "$runtime" "$branch"
    install -D -m 755 "$binary" "$build/files/bin/yach"
    install -D -m 644 "$desktop" "$build/files/share/applications/$id.desktop"
    local flatpak_icons="$build/files/share/icons/hicolor/256x256/apps"
    mkdir -p "$flatpak_icons"
    magick pkg/content/logos/yach_dark_tile.png -resize 256x256 "PNG32:$flatpak_icons/$id.png"
    sed -i "s/^Icon=.*/Icon=$id/" "$build/files/share/applications/$id.desktop"
    flatpak build-finish --command=yach --share=network --share=ipc \
        --socket=wayland --socket=fallback-x11 --device=dri \
        --own-name='app.yach.Instance.*' --talk-name=org.freedesktop.secrets \
        --talk-name=org.freedesktop.Notifications --talk-name=org.kde.StatusNotifierWatcher \
        "$build"
    local export_args=()
    if [[ ${GITHUB_ACTIONS:-} == true ]]; then
        # Hosted runners block bwrap's loopback setup. Still validate the icon.
        export_args+=(--disable-sandbox)
    fi
    flatpak build-export "${export_args[@]}" "$repo" "$build" stable
    flatpak build-bundle --runtime-repo="$remote" "$repo" "$output.flatpak" "$id" stable
    local inspection="$stage/flatpak-inspection"
    ostree --repo="$inspection" init --mode=archive
    flatpak build-import-bundle "$inspection" "$output.flatpak"
    ostree --repo="$inspection" cat "app/$id/x86_64/stable" /files/bin/yach | cmp "$binary" -
}

package_snap() (
    cd "$stage"
    mkdir -p snap snap-output
    # Use Snapcraft to stage libraries and adapt the shared binary to the core24 loader.
    sed -i 's|^Icon=.*|Icon=${SNAP}/usr/share/icons/hicolor/scalable/apps/me.yach.svg|' "$desktop"
    cat > snap/snapcraft.yaml <<EOF
name: yach
base: core24
version: '$version'
summary: The loop orchestrator for those who craft code
description: Guide people and coding agents through project work using your existing harnesses.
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
    build-attributes: [enable-patchelf]
    stage-packages:
      - libdbus-1-3
      - libfontconfig1
      - libfreetype6
      - libudev1
      - libvulkan1
      - libwayland-client0
      - libx11-6
      - libxcb1
      - libxcb-render0
      - libxcb-shape0
      - libxcb-xfixes0
      - libxkbcommon0
      - libxkbcommon-x11-0
EOF
    /snap/bin/snapcraft pack --destructive-mode --output snap-output
    mv -- snap-output/yach_*.snap "$output.snap"
    unsquashfs -ll "$output.snap" usr/bin/yach meta/snap.yaml
)

package_deb
package_rpm
package_arch
package_appimage
package_flatpak
package_snap
