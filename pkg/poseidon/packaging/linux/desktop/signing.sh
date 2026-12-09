# Sourced by the Linux signing scripts: imports the CI signing subkey into a temporary keyring.
set -euo pipefail

version=${YACH_PACKAGE_VERSION:?Set YACH_PACKAGE_VERSION}
tag=${RELEASE_TAG:-v$version}
[[ "$tag" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+$ && "${tag#v}" == "$version" ]] || {
    echo 'Release tag does not match the package version' >&2
    exit 1
}
: "${LINUX_SIGNING_SECRET_KEY:?Set the LINUX_SIGNING_SECRET_KEY secret}"
packaging=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
package="dist/yach-$version-linux-x86_64"
public_key="$packaging/yach-linux-release.asc"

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

keyring="$GNUPGHOME/release-key.gpg"
gpg --batch --output "$keyring" --dearmor "$public_key"
