#!/usr/bin/env bash
source "$(dirname -- "${BASH_SOURCE[0]}")/payload.sh"

id=me.yach.Yach
branch=25.08
remote=https://dl.flathub.org/repo/flathub.flatpakrepo
build="$stage/flatpak"
repo="$stage/flatpak-repo"
runtime=org.freedesktop.Platform
sdk=org.freedesktop.Sdk
flatpak remote-add --user --if-not-exists flathub "$remote"
flatpak install --user --noninteractive --no-related flathub "$sdk//$branch" "$runtime//$branch"
flatpak build-init --arch=x86_64 "$build" "$id" "$sdk" "$runtime" "$branch"
install -D -m 755 "$binary" "$build/files/bin/yach"
install -D -m 644 "$desktop" "$build/files/share/applications/$id.desktop"
flatpak_icons="$build/files/share/icons/hicolor/256x256/apps"
mkdir -p "$flatpak_icons"
magick pkg/content/logos/yach_dark_tile.png -resize 256x256 "PNG32:$flatpak_icons/$id.png"
sed -i "s/^Icon=.*/Icon=$id/" "$build/files/share/applications/$id.desktop"
flatpak build-finish --command=yach --share=network --share=ipc \
    --socket=wayland --socket=fallback-x11 --device=dri \
    --own-name='app.yach.Instance.*' --talk-name=org.freedesktop.secrets \
    --talk-name=org.freedesktop.Notifications --talk-name=org.kde.StatusNotifierWatcher \
    "$build"
export_args=()
if [[ ${GITHUB_ACTIONS:-} == true ]]; then
    # Hosted runners block bwrap's loopback setup. Still validate the icon.
    export_args+=(--disable-sandbox)
fi
flatpak build-export "${export_args[@]}" "$repo" "$build" stable
flatpak build-bundle --runtime-repo="$remote" "$repo" "$output.flatpak" "$id" stable
inspection="$stage/flatpak-inspection"
ostree --repo="$inspection" init --mode=archive
flatpak build-import-bundle "$inspection" "$output.flatpak"
ostree --repo="$inspection" cat "app/$id/x86_64/stable" /files/bin/yach | cmp "$binary" -
