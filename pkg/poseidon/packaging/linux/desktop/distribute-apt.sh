#!/usr/bin/env bash
source "$(dirname -- "${BASH_SOURCE[0]}")/signing.sh"
: "${CLOUDFLARE_API_TOKEN:?Set CLOUDFLARE_API_TOKEN (CI secret CF_API_TOKEN)}"
: "${CLOUDFLARE_ACCOUNT_ID:?Set CLOUDFLARE_ACCOUNT_ID (CI secret CF_ACCOUNT_ID)}"

# A flat APT repository whose package paths redirect to the GitHub Release.
repository="$GNUPGHOME/apt"
mkdir -p "$repository/pool/$tag"
cp -- "$package.deb" "$repository/pool/$tag/"
(
    cd "$repository"
    apt-ftparchive packages pool > Packages
    gzip -n -c Packages > Packages.gz
    apt-ftparchive -o APT::FTPArchive::Release::Origin=Yach \
        -o APT::FTPArchive::Release::Architectures=amd64 release . > "$GNUPGHOME/Release"
)
gpg "${gpg_args[@]}" --local-user "$fingerprint" --output "$repository/InRelease" \
    --clearsign "$GNUPGHOME/Release"
gpgv --keyring "$keyring" "$repository/InRelease"

site=dist/apt
mkdir -p "$site"
cp -- "$repository/"{InRelease,Packages,Packages.gz} "$public_key" "$site/"
printf '%s\n' '/pool/:tag/:asset https://github.com/yach-rs/yach/releases/download/:tag/:asset 302' \
    > "$site/_redirects"
npx --yes wrangler@4.172.1 deploy --config wrangler.apt.jsonc
