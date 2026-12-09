#!/usr/bin/env bash
set -euo pipefail

version=${YACH_PACKAGE_VERSION:?Set YACH_PACKAGE_VERSION}
tag=${RELEASE_TAG:-v$version}
[[ "$tag" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+$ && "${tag#v}" == "$version" ]] || {
    echo 'Release tag does not match the package version' >&2
    exit 1
}
: "${LINUX_SIGNING_SECRET_KEY:?Set the LINUX_SIGNING_SECRET_KEY secret}"
package="dist/yach-$version-linux-x86_64"
public_key=pkg/poseidon/packaging/linux/desktop/yach-linux-release.asc

umask 077
GNUPGHOME=$(mktemp -d)
export GNUPGHOME
trap 'gpgconf --kill all; rm -rf -- "$GNUPGHOME"' EXIT

fingerprint=$(gpg --batch --with-colons --show-keys "$public_key" |
    awk -F: '$1 == "fpr" && !printed { print $10; printed = 1 }')
[[ "$fingerprint" =~ ^[[:xdigit:]]{40}$ ]]
printf '%s\n' "$LINUX_SIGNING_SECRET_KEY" | gpg --batch --import
unset LINUX_SIGNING_SECRET_KEY

gpg_args=(--batch --no-tty --pinentry-mode loopback)
if [[ -n ${LINUX_SIGNING_PASSPHRASE:-} ]]; then
    printf '%s\n' "$LINUX_SIGNING_PASSPHRASE" > "$GNUPGHOME/passphrase"
    gpg_args+=(--passphrase-file "$GNUPGHOME/passphrase")
fi
unset LINUX_SIGNING_PASSPHRASE

rpm="$package.rpm"
rpmsign --define "_gpg_name $fingerprint" \
    --define "_gpg_sign_cmd_extra_args ${gpg_args[*]}" --addsign "$rpm"
rpmkeys --dbpath "$GNUPGHOME/rpmdb" --import "$public_key"
verification=$(rpmkeys --dbpath "$GNUPGHOME/rpmdb" --checksig --verbose "$rpm")
printf '%s\n' "$verification"
grep -q 'Signature.*: OK' <<< "$verification"

apt_stage="$GNUPGHOME/apt"
rpm_stage="$GNUPGHOME/rpm"
mkdir -p "$apt_stage/pool/$tag" "$rpm_stage/Packages/$tag"
cp -- "$package.deb" "$apt_stage/pool/$tag/"
cp -- "$rpm" "$rpm_stage/Packages/$tag/"

(
    cd "$apt_stage"
    apt-ftparchive packages pool > Packages
    gzip -n -c Packages > Packages.gz
    apt-ftparchive -o APT::FTPArchive::Release::Origin=Yach \
        -o APT::FTPArchive::Release::Architectures=amd64 release . > "$GNUPGHOME/Release"
)
createrepo_c "$rpm_stage"

gpg "${gpg_args[@]}" --local-user "$fingerprint" --output "$apt_stage/InRelease" \
    --clearsign "$GNUPGHOME/Release"
gpg "${gpg_args[@]}" --local-user "$fingerprint" --armor \
    --output "$rpm_stage/repodata/repomd.xml.asc" --detach-sign "$rpm_stage/repodata/repomd.xml"

keyring="$GNUPGHOME/release-key.gpg"
gpg --batch --output "$keyring" --dearmor "$public_key"
gpgv --keyring "$keyring" "$apt_stage/InRelease"
gpgv --keyring "$keyring" "$rpm_stage/repodata/repomd.xml.asc" "$rpm_stage/repodata/repomd.xml"

metadata=dist/linux-repositories
mkdir -p "$metadata/apt" "$metadata/rpm"
cp -- "$apt_stage/"{InRelease,Packages,Packages.gz} "$metadata/apt/"
cp -R -- "$rpm_stage/repodata" "$metadata/rpm/"
