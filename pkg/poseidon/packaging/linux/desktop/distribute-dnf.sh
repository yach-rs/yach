#!/usr/bin/env bash
source "$(dirname -- "${BASH_SOURCE[0]}")/signing.sh"
: "${CLOUDFLARE_API_TOKEN:?Set CLOUDFLARE_API_TOKEN (CI secret CF_API_TOKEN)}"
: "${CLOUDFLARE_ACCOUNT_ID:?Set CLOUDFLARE_ACCOUNT_ID (CI secret CF_ACCOUNT_ID)}"

# A yum/DNF repository whose package paths redirect to the GitHub Release.
repository="$GNUPGHOME/rpm"
mkdir -p "$repository/Packages/$tag"
cp -- "$package.rpm" "$repository/Packages/$tag/"
createrepo_c "$repository"
gpg "${gpg_args[@]}" --local-user "$fingerprint" --armor \
    --output "$repository/repodata/repomd.xml.asc" --detach-sign "$repository/repodata/repomd.xml"
gpgv --keyring "$keyring" "$repository/repodata/repomd.xml.asc" "$repository/repodata/repomd.xml"

site=dist/yum
mkdir -p "$site"
cp -R -- "$repository/repodata" "$site/"
cp -- "$public_key" "$site/"
printf '%s\n' '/Packages/:tag/:asset https://github.com/yach-rs/yach/releases/download/:tag/:asset 302' \
    > "$site/_redirects"
npx --yes wrangler@4.172.1 deploy --config wrangler.yum.jsonc
