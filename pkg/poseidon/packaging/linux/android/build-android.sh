#!/usr/bin/env bash
set -o errexit -o nounset -o pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../../../../.."

android=pkg/poseidon/packaging/linux/android
library="$android/app/src/main/jniLibs/arm64-v8a/libposeidon.so"

if ! command -v cargo-ndk >/dev/null 2>&1; then
    printf 'Error: cargo-ndk is not on PATH.' >&2
    exit 1
fi

# clear old
rm --recursive --force "$android/app/src/main/jniLibs/arm64-v8a"

# build new
CARGO_PROFILE_RELEASE_STRIP=symbols cargo ndk \
  --target arm64-v8a \
  --output-dir "$android/app/src/main/jniLibs" \
  build \
  --package poseidon \
  --lib \
  --release

# Play requires 16 KB page alignment for native libraries.
readelf=("${ANDROID_NDK_HOME:?}"/toolchains/llvm/prebuilt/*/bin/llvm-readelf)
segments=$("${readelf[0]}" --program-headers --wide "$library")
loads=0
while read -r type _offset _virtual _physical _filesize _memsize flags_and_alignment; do
    [[ $type == LOAD ]] || continue
    alignment=${flags_and_alignment##* }
    if [[ ! $alignment =~ ^0x[[:xdigit:]]+$ ]] || ((alignment < 0x4000)); then
        printf 'libposeidon.so has a LOAD segment below 16 KB alignment: %s\n' "$alignment" >&2
        exit 1
    fi
    loads=$((loads + 1))
done <<< "$segments"
if ((loads == 0)); then
    printf 'No LOAD segments found in libposeidon.so.\n' >&2
    exit 1
fi
