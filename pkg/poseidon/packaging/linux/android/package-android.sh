#!/usr/bin/env bash
set -o errexit -o nounset -o pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../../../../.."

android=pkg/poseidon/packaging/linux/android
gradle_args=(--project-dir "$android" --project-prop android.useAndroidX=true)
case ${1:-apk} in
    apk) task=:app:assembleDebug ;;
    bundle)
        task=:app:bundleRelease
        version=${YACH_PACKAGE_VERSION:?Set the release version name}
        if [[ ! $version =~ ^([0-9]+)\.([0-9]{1,3})\.([0-9]{1,3})$ ]]; then
            printf 'Cannot derive a Play version code from %s\n' "$version" >&2
            exit 1
        fi
        # MAJOR.MINOR.PATCH -> MAJOR*1000000 + MINOR*1000 + PATCH, so every release tag increases it.
        code=$((10#${BASH_REMATCH[1]} * 1000000 + 10#${BASH_REMATCH[2]} * 1000 + 10#${BASH_REMATCH[3]}))
        gradle_args+=(
            --project-prop "yachVersionCode=$code"
            --project-prop "yachVersionName=$version"
        )
        ;;
    *) printf 'Usage: %s [apk|bundle]\n' "$0" >&2; exit 1 ;;
esac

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
rm --recursive --force "$android/app/src/main/jniLibs/arm64-v8a"

# build new
CARGO_PROFILE_RELEASE_STRIP=symbols cargo ndk \
  --target arm64-v8a \
  --output-dir "$android/app/src/main/jniLibs" \
  build \
  --package poseidon \
  --lib \
  --release

if [[ $task == :app:bundleRelease ]]; then
    readelf=("${ANDROID_NDK_HOME:?}"/toolchains/llvm/prebuilt/*/bin/llvm-readelf)
    segments=$("${readelf[0]}" --program-headers --wide "$android/app/src/main/jniLibs/arm64-v8a/libposeidon.so")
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
fi

gradle "${gradle_args[@]}" "$task"
