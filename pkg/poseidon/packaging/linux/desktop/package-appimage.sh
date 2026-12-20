#!/usr/bin/env bash
source "$(dirname -- "${BASH_SOURCE[0]}")/payload.sh"

appdir="$stage/Yach.AppDir"
archive="$stage/appimage.squashfs"
pixels=256
lib_dir=/usr/lib/x86_64-linux-gnu
cp -a "$payload" "$appdir"
install -m 644 "$desktop" "$appdir/me.yach.desktop"
magick pkg/content/logos/yach_dark_tile.png -resize "${pixels}x${pixels}" "PNG32:$appdir/me.yach.png"
ln -s me.yach.png "$appdir/.DirIcon"

# Bundle the build host's libraries; leave glibc and the graphics driver stack to the host.
mkdir -p "$appdir/usr/lib"
for library in libdbus-1.so.3 libfontconfig.so.1 libfreetype.so.6 libudev.so.1 \
    libwayland-client.so.0 libX11.so.6 libxcb.so.1 libxcb-render.so.0 \
    libxcb-shape.so.0 libxcb-xfixes.so.0 libxkbcommon.so.0 libxkbcommon-x11.so.0 libasound.so.2; do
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
offset=$("$output.AppImage" --appimage-offset)
unsquashfs -offset "$offset" -cat "$output.AppImage" usr/bin/yach | cmp "$binary" -
