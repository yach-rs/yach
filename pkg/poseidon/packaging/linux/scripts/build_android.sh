#!/usr/bin/env bash
set -o errexit -o nounset -o pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../../../../.."

for tool in cargo-ndk gradle; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        printf 'Error: %s is not on PATH.' "$tool" >&2
        exit 1
    fi
done

if [[ -z "${ANDROID_HOME:-}" ]]; then
    printf 'Error: ANDROID_HOME is unset.' >&2
    exit 1
fi

# clear old
rm --recursive --force pkg/poseidon/packaging/linux/android/app/src/main/jniLibs/arm64-v8a

# build new
CARGO_PROFILE_RELEASE_STRIP=symbols cargo ndk \
  --target arm64-v8a \
  --output-dir pkg/poseidon/packaging/linux/android/app/src/main/jniLibs \
  build \
  --package poseidon \
  --lib \
  --release

# package
gradle \
  --project-dir pkg/poseidon/packaging/linux/android \
  --project-prop android.useAndroidX=true \
  :app:assembleDebug
# builds to pkg/poseidon/packaging/linux/android/app/build/outputs/apk/debug/app-debug.apk
