#!/usr/bin/env bash
set -euo pipefail

ios_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd "$ios_dir/../../../../.." && pwd)
cd "$repo_root"

archive_only=${IOS_ARCHIVE_ONLY:-0}
if [[ "$archive_only" != 1 ]]; then
    export_options=${IOS_EXPORT_OPTIONS_PLIST:?Set IOS_EXPORT_OPTIONS_PLIST to your Xcode export options plist}
    if [[ ! -r "$export_options" ]]; then
        printf 'Cannot read iOS export options: %s\n' "$export_options" >&2
        exit 1
    fi
fi

build_dir="$repo_root/target/ios"
archive="$build_dir/Yach.xcarchive"
cargo_bin=$(command -v cargo)
mkdir -p "$build_dir"
# Xcode resolves the catalog beside the generated project; copy the linked icon as a file.
cp -RL "$ios_dir/Assets.xcassets" "$build_dir/"
xcodegen generate --spec "$ios_dir/project.yml" --project "$build_dir"

# Let Xcode select the iOS SDK and toolchain, not the Nix host compiler or linker.
unset CC CXX LD LDPLUSPLUS SDKROOT MACOSX_DEPLOYMENT_TARGET
xcode_clang=$(/usr/bin/xcrun --sdk iphoneos --find clang)
export PATH="${xcode_clang%/*}:$PATH"

archive_args=(
    archive
    -project "$build_dir/Yach.xcodeproj"
    -scheme Yach
    -configuration Release
    -destination 'generic/platform=iOS'
    -derivedDataPath "$build_dir/DerivedData"
    -archivePath "$archive"
    "YACH_REPO_ROOT=$repo_root"
    "YACH_RUST_BIN=${cargo_bin%/*}"
    "YACH_IOS_DIR=$ios_dir"
    "MARKETING_VERSION=${YACH_PACKAGE_VERSION:-1.0}"
)
if [[ "$archive_only" == 1 ]]; then
    archive_args+=(CODE_SIGNING_ALLOWED=NO)
elif [[ -n "${IOS_DEVELOPMENT_TEAM:-}" ]]; then
    archive_args+=("DEVELOPMENT_TEAM=$IOS_DEVELOPMENT_TEAM")
fi
xcodebuild "${archive_args[@]}"

if [[ "$archive_only" == 1 ]]; then
    mkdir -p dist
    tar -czf "dist/yach${YACH_PACKAGE_VERSION:+-$YACH_PACKAGE_VERSION}-ios-arm64.xcarchive.tar.gz" \
        -C "$build_dir" Yach.xcarchive
else
    xcodebuild -exportArchive \
        -archivePath "$archive" \
        -exportOptionsPlist "$export_options" \
        -exportPath "$build_dir/export"
fi
