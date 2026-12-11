#!/usr/bin/env bash
source "$(dirname -- "${BASH_SOURCE[0]}")/payload.sh"

recipe="$stage/yach-bin"
tag=${RELEASE_TAG:-v$version}
if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || ( $tag != "$version" && $tag != "v$version" ) ]]; then
    printf 'Cannot generate PKGBUILD for package version %s and release tag %s\n' "$version" "$tag" >&2
    exit 1
fi
tar -czf "$output.tar.gz" -C "$payload" usr
checksum=$(sha256sum "$output.tar.gz")
mkdir "$recipe"
sed -e "s/@VERSION@/$version/g" -e "s/@TAG@/$tag/g" \
    -e "s/@SHA256@/${checksum%% *}/g" "$packaging/PKGBUILD.in" > "$recipe/PKGBUILD"
docker run --rm --user 65534:65534 \
    --volume "$recipe:/recipe:ro" --workdir /tmp \
    archlinux:base bash -ec 'cp /recipe/PKGBUILD .; makepkg --printsrcinfo' > "$recipe/.SRCINFO"
test -s "$recipe/.SRCINFO"
tar -czf "$dist/yach-bin-$version-PKGBUILD.tar.gz" -C "$stage" yach-bin
