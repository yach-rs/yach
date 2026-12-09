#!/usr/bin/env bash
set -euo pipefail

target=$1
: "${VERSION:?Usage: VERSION=0.3.5 make $target}"
tag="v$VERSION"

if git show-ref --verify --quiet "refs/tags/$tag"; then
    echo "Tag $tag already exists locally" >&2
    exit 1
fi

case "$target" in
    prep_release)
        sed -i -E "/^\[workspace\.package\]/,/^\[/s/^version = .*/version = \"$VERSION\"/" Cargo.toml
        cargo update --workspace
        git commit -m "chore(ci): prepare release $tag" -- Cargo.toml Cargo.lock
        ;;
    release)
        prepared=$(git show HEAD:Cargo.toml |
            sed -n -E '/^\[workspace\.package\]/,/^\[/s/^version = "([^"]+)"$/\1/p')
        if [[ $prepared != "$VERSION" ]]; then
            echo "HEAD has version $prepared, not $VERSION; merge the version bump first" >&2
            exit 1
        fi
        git tag -m 'Yach Release' "$tag"
        git push --tags
        gh release create "$tag" --verify-tag --generate-notes
        ;;
esac
