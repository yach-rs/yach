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

if ! command -v gradle >/dev/null 2>&1; then
    printf 'Error: gradle is not on PATH.' >&2
    exit 1
fi

if [[ -z "${ANDROID_HOME:-}" ]]; then
    printf 'Error: ANDROID_HOME is unset.' >&2
    exit 1
fi

if [[ ! -f "$android/app/src/main/jniLibs/arm64-v8a/libposeidon.so" ]]; then
    printf 'Error: libposeidon.so is missing; run make build_android first.' >&2
    exit 1
fi

gradle "${gradle_args[@]}" "$task"
