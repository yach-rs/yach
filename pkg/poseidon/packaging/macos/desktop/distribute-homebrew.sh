#!/usr/bin/env bash
set -euo pipefail

tap=${1:?Set the tap checkout path}
version=${YACH_PACKAGE_VERSION:?}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
dmg="yach-$version-macos-arm64.dmg"
checksum=$(gh release download "$RELEASE_TAG" --repo "$GITHUB_REPOSITORY" --pattern "$dmg.sha256" --output -)
read -r hash filename <<< "$checksum"
[[ $hash =~ ^[0-9a-f]{64}$ && $filename == "$dmg" ]]

cask="$tap/Casks/yach.rb"
current=$(sed -nE 's/^  version "([0-9]+\.[0-9]+\.[0-9]+)"$/\1/p' "$cask")
[[ -n $current ]]
if [[ $(printf '%s\n' "$current" "$version" | sort -V | tail -n 1) != "$version" ]]; then
    exit 0
fi
sed -i -E "s/^  version \"[^\"]+\"$/  version \"$version\"/; s/^  sha256 \"[0-9a-f]{64}\"$/  sha256 \"$hash\"/" "$cask"
git -C "$tap" diff --quiet -- Casks/yach.rb && exit 0
git -C "$tap" -c user.name='github-actions[bot]' \
    -c user.email='41898282+github-actions[bot]@users.noreply.github.com' \
    commit -m "Update Yach to $version" -- Casks/yach.rb
git -C "$tap" push origin HEAD:main
