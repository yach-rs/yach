#!/usr/bin/env bash
source "$(dirname -- "${BASH_SOURCE[0]}")/signing.sh"

rpm="$package.rpm"
rpmsign --define "_gpg_name $fingerprint" --define "__gpg $(command -v gpg)" \
    --define "_gpg_sign_cmd_extra_args ${gpg_args[*]}" --addsign "$rpm"
rpmkeys --dbpath "$GNUPGHOME/rpmdb" --import "$public_key"
verification=$(rpmkeys --dbpath "$GNUPGHOME/rpmdb" --checksig --verbose "$rpm")
printf '%s\n' "$verification"
grep -qi 'signature.*: OK' <<< "$verification"
