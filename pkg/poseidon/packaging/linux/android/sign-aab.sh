#!/usr/bin/env bash
set -euo pipefail

version=${YACH_PACKAGE_VERSION:?Set YACH_PACKAGE_VERSION}
: "${ANDROID_UPLOAD_KEYSTORE:?Set ANDROID_UPLOAD_KEYSTORE (base64 of the upload keystore)}"
: "${ANDROID_UPLOAD_PASSWORD:?Set ANDROID_UPLOAD_PASSWORD}"
bundle=pkg/poseidon/packaging/linux/android/app/build/outputs/bundle/release/app-release.aab
output="dist/yach-$version-android-arm64.aab"

umask 077
keystore=$(mktemp)
trap 'rm -f -- "$keystore"' EXIT
base64 --decode <<< "$ANDROID_UPLOAD_KEYSTORE" > "$keystore"
unset ANDROID_UPLOAD_KEYSTORE

mkdir -p dist
jarsigner -keystore "$keystore" -storepass:env ANDROID_UPLOAD_PASSWORD \
    -keypass:env ANDROID_UPLOAD_PASSWORD -signedjar "$output" "$bundle" upload
jarsigner -verify "$output"
