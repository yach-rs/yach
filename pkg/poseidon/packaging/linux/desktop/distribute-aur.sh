#!/usr/bin/env bash
set -euo pipefail

version=${YACH_PACKAGE_VERSION:?}
: "${AUR_SSH_PRIVATE_KEY:?Missing AUR SSH private key}"
: "${AUR_SSH_KNOWN_HOSTS:?Missing verified AUR SSH host key}"

umask 077
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
printf '%s\n' "$AUR_SSH_PRIVATE_KEY" > "$stage/identity"
printf '%s\n' "$AUR_SSH_KNOWN_HOSTS" > "$stage/known_hosts"
unset AUR_SSH_PRIVATE_KEY
export GIT_SSH_COMMAND="ssh -i '$stage/identity' -o IdentitiesOnly=yes -o BatchMode=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile='$stage/known_hosts'"

checkout="$stage/yach-bin"
git -c init.defaultBranch=master clone ssh://aur@aur.archlinux.org/yach-bin.git "$checkout"
cp aur-recipe/yach-bin/PKGBUILD aur-recipe/yach-bin/.SRCINFO "$checkout/"
git -C "$checkout" add PKGBUILD .SRCINFO
git -C "$checkout" diff --cached --quiet && exit 0
git -C "$checkout" -c user.name='Yach Release' \
    -c user.email='41898282+github-actions[bot]@users.noreply.github.com' \
    commit -m "Update yach-bin to $version"
git -C "$checkout" push origin HEAD:master
