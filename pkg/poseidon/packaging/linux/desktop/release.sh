#!/usr/bin/env bash
set -euo pipefail

target=$1
: "${VERSION:?Usage: VERSION=0.3.5 make $target}"
tag="v$VERSION"

if [[ $target != resolve_build ]] && git show-ref --verify --quiet "refs/tags/$tag"; then
    echo "Tag $tag already exists locally" >&2
    exit 1
fi

resolve_build() {
    local sha repo api run candidates names prefix complete
    sha=$(git rev-parse HEAD)
    repo=${GITHUB_REPOSITORY:-$(gh repo view --json nameWithOwner --jq .nameWithOwner)}
    api="repos/$repo/actions"
    candidates=$(gh api "$api/workflows/main.yaml/runs?branch=main&event=push&status=success&head_sha=$sha" \
        --jq '.workflow_runs[].id')
    for run in $candidates; do
        names=$(gh api "$api/runs/$run/artifacts?per_page=100" --jq '.artifacts[] | select(.expired == false) | .name')
        complete=true
        for prefix in binary-linux-x86_64 binary-macos-arm64 binary-windows-x86_64 binary-android-arm64 binary-ios-arm64; do
            if ! grep -Fxq "$prefix-$sha-$VERSION" <<< "$names"; then
                complete=false
                break
            fi
        done
        if [[ $complete == true ]]; then
            echo "run=$run"
            echo "suffix=$sha-$VERSION"
            return
        fi
    done
    echo "No complete successful Land build for $tag at $sha. Wait for CI or re-run the original Land jobs if eligible." >&2
    return 1
}

case "$target" in
    prep_release)
        sed -i -E "/^\[workspace\.package\]/,/^\[/s/^version = .*/version = \"$VERSION\"/" Cargo.toml
        cargo update --workspace
        git commit -m "chore(ci): prepare release $tag" -- Cargo.toml Cargo.lock
        ;;
    release|resolve_build)
        prepared=$(git show HEAD:Cargo.toml |
            sed -n -E '/^\[workspace\.package\]/,/^\[/s/^version = "([^"]+)"$/\1/p')
        if [[ $prepared != "$VERSION" ]]; then
            echo "HEAD has version $prepared, not $VERSION; merge the version bump first" >&2
            exit 1
        fi
        resolve_build
        if [[ $target == resolve_build ]]; then exit 0; fi
        git tag -m 'Yach Release' "$tag"
        git push --tags
        gh release create "$tag" --verify-tag --generate-notes
        ;;
esac
