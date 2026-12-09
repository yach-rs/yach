#!/usr/bin/env bash
set -euo pipefail

: "${CLOUDFLARE_API_TOKEN:?Set CLOUDFLARE_API_TOKEN (CI secret CF_API_TOKEN)}"
: "${CLOUDFLARE_ACCOUNT_ID:?Set CLOUDFLARE_ACCOUNT_ID (CI secret CF_ACCOUNT_ID)}"

packaging=pkg/poseidon/packaging/linux/desktop
cp -- "$packaging/"{_redirects,yach-linux-release.asc} dist/linux-repositories/
npx --yes wrangler@4.172.1 deploy --config wrangler.install.jsonc
