---
title: Project Vaults
description: How Yach registers per-project Kea vaults, the Kea operations that accept a vault selector, search modes, lazy lifecycle, and the remote boundary for Knowledge operations.
type: architecture
updated: 2026-11-24
references:
  - pkg/hades/src/project/vaults.rs
  - pkg/hades/src/project/promotion.rs
  - pkg/hades/src/app.rs
  - pkg/zeus/src/workshop/context/search.rs
  - pkg/migrations/0099_project_vault_and_gap_dismissals.sql
  - Cargo.toml
---

# Project Vaults

Personal (global) Knowledge stays the default. Each project can also have its own Kea vault. Kea itself lives in the sibling `aves` repository; this page describes only Yach's integration.

## Version

Yach pins `aves-kea` at `=0.25.0` in `Cargo.toml`. PRD 1020 added no Kea version bump; the changes ship against the pinned version.

## Compatibility

Existing global operations keep their names and default behaviour. Their payloads are expanded, not replaced: each accepts an optional `vault` field, and omitting it addresses the global vault exactly as before. Clients that never send `vault` or `mode` see no change.

## Kea operations

- create, get, list, tree, update, delete: optional `vault`.
- `searchKnowledge`: optional `vault`, plus a `mode` field.
- `registerVault` and `unregisterVault`: public mutations.
- `getVaultStats { vault }`: a query that works for every vault, including global.

Yach does not call a separate per-vault API. The earlier parallel per-vault operations were removed in review.

## Search modes

- **Similarity**: term-similarity ranking (TF-IDF style, through TurboVault's similarity engine). It is not embedding- or meaning-based search, so overlapping terms match and differently worded text may not.
- **FrontMatter**: exact match on front-matter fields.
- **FullText**: word matching through the full-text index (TurboVault/Tantivy).

Project browsing searches the selected Project or Personal vault. Workshop search can query across vaults. Each vault is searched separately; one vault's results never include another vault's documents.

## Lifecycle

- **Bind, startup and root change**: Yach records registration metadata only (the configured root in `projects.vault_root`). No index is built.
- **First access**: a registered named vault's runtime opens lazily on its first named operation. The full-text engine opens separately, only on the first full-text query (`full_text.rs`). Full-text change reports that arrive before that engine opens are dropped; the reconcile at open covers them.
- **Browsing never creates directories**: a missing docs root is reported as missing, not created. `resolve_root` (`project/vaults.rs`) does not call `create_dir`.
- **Unregister**: `unregister_project_vault` unregisters the vault and removes its cached search index under `<data_dir>/vault-search/<hash16>` (the Kea index stays under the data root; it is not a cache). It does not edit or delete note files in the project's docs root.

## Registration

`project/vaults.rs` owns registration through a `VaultRegistry` seam, implemented with the generated Kea dispatchers.

- The root defaults to `<project>/docs`. A configured root is resolved against the project; `..` components and symlink escapes outside the project are rejected (`ProjectError::InvalidVaultRoot`).
- Yach validates the root before calling `registerVault`. Kea does not validate roots.
- The configured root is stored in `projects.vault_root` (migration `0099`).

## Remote boundary

The Knowledge allowlist for remote peers is the 16 legacy names: create, list tree, list, get, update, delete, search, upsert/list/get/delete data, and the canvas dashboard operations. `app.rs` filters the Knowledge descriptors to those names. Documents, Workshop and Todo routes are excluded entirely.

Important: that allowlist matches operation names only. Those operations accept the optional `vault` selector and the search `mode`, so a remote peer may address a registered project vault through them. This was raised in review (F1). The user chose not to change it. Do not describe project vaults as local-only. `registerVault`, `unregisterVault` and `getVaultStats` are not in the remote set.

## Related

- [Documents domain](documents-domain.md) — filing into the project vault.
- [Context bundles guide](../guides/context-bundles.md) — Project and Workshop Context surfaces.
