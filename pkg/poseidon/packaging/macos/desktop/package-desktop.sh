#!/usr/bin/env bash
set -euo pipefail

version=${YACH_PACKAGE_VERSION:?}
binary=target/release/yach
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
payload="$stage/image"

if [[ ${1:-} == --app-only ]]; then
    payload=${2:?Application output directory required}
    binary=${3:?Yach binary required}
else
    load_commands=$(otool -l "$binary")
    if [[ "$load_commands" == *'/nix/store/'* ]]; then
        echo 'The macOS binary has a Nix store load path' >&2
        printf '%s\n' "$load_commands" | awk '/^[[:space:]]*cmd / { command = $2 } /\/nix\/store\// { print command ": " $0 }' >&2
        exit 1
    fi
fi

app="$payload/Yach.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources" "$stage/Yach.iconset"
install -m 755 "$binary" "$app/MacOS/yach"
if [[ ${1:-} == --app-only ]]; then
    icons=()
    for size in 16 32 48 128 256 512; do
        icon="$stage/Yach.iconset/icon-$size.png"
        magick pkg/content/logos/yach_dark_tile.png -resize "${size}x${size}" "PNG32:$icon"
        icons+=("$icon")
    done
    png2icns "$app/Resources/Yach.icns" "${icons[@]}"
else
    for size in 16 32 128 256 512; do
        for scale in 1 2; do
            suffix=
            if ((scale == 2)); then suffix=@2x; fi
            pixels=$((size * scale))
            sips -z "$pixels" "$pixels" pkg/content/logos/yach_dark_tile.png \
                --out "$stage/Yach.iconset/icon_${size}x${size}${suffix}.png" >/dev/null
        done
    done
    iconutil -c icns "$stage/Yach.iconset" -o "$app/Resources/Yach.icns"
fi
cat > "$app/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "https://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>me.yach</string>
    <key>CFBundleName</key><string>Yach</string>
    <key>CFBundleExecutable</key><string>yach</string>
    <key>CFBundleIconFile</key><string>Yach.icns</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>NSMicrophoneUsageDescription</key><string>Yach uses the microphone when you choose to dictate.</string>
    <key>NSSpeechRecognitionUsageDescription</key><string>Yach uses speech recognition to transcribe your dictation.</string>
</dict>
</plist>
EOF
if [[ ${1:-} == --app-only ]]; then exit 0; fi
plutil -lint "$app/Info.plist"
codesign --force --sign - "$payload/Yach.app"
codesign --verify --strict "$payload/Yach.app"
mkdir -p dist
ln -s /Applications "$payload/Applications"
dmg="dist/yach-$version-macos-arm64.dmg"
hdiutil create -volname Yach -fs HFS+ -format UDZO -srcfolder "$payload" "$dmg"
hdiutil verify "$dmg"
