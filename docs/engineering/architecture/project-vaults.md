---
title: Project Vaults
description: How Yach registers per-project Kea vaults, the Kea operations that accept a vault selector, how Yach's Files and Workshop Vault surfaces search and browse them, the repository browse boundary, the lazy lifecycle, and the remote boundary for Knowledge operations.
type: architecture
updated: 2026-12-22
references:
  - pkg/hades/src/project/vaults.rs
  - pkg/hades/src/project/promotion.rs
  - pkg/hades/src/project/repository_tree.rs
  - pkg/hades/src/app.rs
  - pkg/zeus/src/utils/vault_docs.rs
  - pkg/zeus/src/components/vault_search.rs
  - pkg/zeus/src/components/caret_tree.rs
  - pkg/zeus/src/project/files.rs
  - pkg/zeus/src/project/vault_modal.rs
  - pkg/zeus/src/workshop/context/mod.rs
  - pkg/zeus/src/application/shell/services.rs
  - pkg/migrations/0099_project_vault_and_gap_dismissals.sql
  - Cargo.toml
---

# Project Vaults

Personal (global) Knowledge stays the default. Each project can also have its own Kea vault. Kea itself lives in the sibling `aves` repository; this page describes only Yach's integration.

## Version

Yach pins `aves-kea` (imported as `kea`) in the root `Cargo.toml` under `[workspace.dependencies]`. The manifest is the authority for the version. PRD 1020 added no Kea version bump; the changes ship against the pinned version.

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
- **FrontMatter**: exact match on one front-matter field.
- **FullText**: word matching through the full-text index (TurboVault/Tantivy).

Kea has no merged mode. Zeus merges two of them, as described below.

## Search surfaces

Each surface searches one vault. Nothing searches across vaults, and the repository is never searched.

- **Project › Files** searches the project's vault (`vault: Some(project_id)`).
- **Workshop › Vault** searches the personal vault (`vault: None`). Project vaults are not reachable from that page.

The search helper is `merged_vault_search` in `pkg/zeus/src/utils/vault_docs.rs`, called through `vault_search` in `application/shell/services.rs`. Its behaviour:

- **Plain text** runs Similarity and FullText together and returns one list, deduplicated by path: similarity hits in their rank order, then full-text-only hits. Each run returns at most 100 records.
- **`key:value`** (a query matching `^[letters]{2,}:[letters]{2,}`) runs a single FrontMatter search with an empty query and the one field. The key shows as a chip in the search field.

`components/vault_search.rs` owns the field, the chip and the results list. It emits the chosen match; the host opens the file. Results replace the whole sidebar tree while a search is active; clearing the search restores the tree.

## Repository browsing

Project › Files and the Context Add panel show the project's repository as a tree. The walker is `tree` in `pkg/hades/src/project/repository_tree.rs` (exported as `repository_tree`). Zeus calls it through `repository_tree` in `application/shell/services.rs`, which runs it on the runtime's blocking pool. These are local Hades helpers, not public Project operations: they are not bus or MCP operations and are not in the remote allowlist.

- Walks only under the project root. Symlinked entries are skipped, so the walk never leaves the root through a link.
- Skips `.git` and `.jj` entries.
- Excludes the resolved vault subtree, so a vault inside the project appears once, under its own section.
- Caps the result at 500 entries and reports `truncated`. The walk is stack-based over `read_dir` order, so the entries returned when the cap is hit are not a guaranteed ordered subset.
- Is recomputed on each request. Nothing is indexed, cached or persisted.

Repository files are read on demand through the reader's confined read. The 1 MiB text limit applies (`TEXT_LIMIT` in `instructions.rs`).

## Blame

`blame()` in `pkg/hades/src/project/blame.rs` is a local Hades helper, launched the same way as the repository walk. It reuses the embedded jj `FileAnnotator` from shared task attribution (`workspace/task_attribution.rs`). It is not a second blame engine: the `gix` features are unchanged and `gix-blame` is not enabled. The file is read under the same 1 MiB cap (`read_repository_text`). Blame is not a public or remote operation.

## Folder setting

The project vault folder is set through the privileged `SetProjectVaultRoot` operation, reached from Project › Manage › Project vault.

- Default: `<project>/docs`. An empty field stores no root.
- Validation: `resolve_root` rejects `..` components and symlink escapes outside the project with `InvalidVaultRoot`. It does not create directories.
- Effect: the operation writes `projects.vault_root`, then re-registers the vault with Kea at the resolved root (best-effort; registration metadata only, no index built). Changing the folder changes which folder the vault reads from and what Kea has registered for it. It moves, deletes and creates no documents or directories.
- Agent projects have no vault and return `AgentProjectHasNoVault`. The Manage action is hidden for them and for a project without a local root.

Folder selection in the modal has two routes. The field accepts a typed relative path, validated on Save. **Choose folder** opens the native directory picker. The picker does not start at the project root, because the pinned `PathPromptOptions` has no initial directory. A selection outside the project is rejected inline.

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

Important: that allowlist matches operation names only. Those operations accept the optional `vault` selector and the search `mode`, so a remote peer may address a registered project vault through them. This was raised in review (F1). The user chose not to change it. Do not describe project vaults as local-only. `registerVault`, `unregisterVault` and `getVaultStats` are not in the remote set. The repository tree and blame helpers are local Hades functions, not remote operations.

## Related

- [Documents domain](documents-domain.md) — filing into the project vault.
- [Context bundles guide](../guides/context-bundles.md) — Project Context and Workshop Vault surfaces.

## Mobile host requirements

Mobile vault access requires a host that advertises the `project` feature flag (`HostFeatures.project`). Both Project Files (`pkg/uranus/src/project_files.rs::open`) and Workshop Vault (`pkg/uranus/src/workshop_vaults.rs::open`) call `client.discover_features()` before loading any vault content. A host that returns `features.project == false` shows `Unavailable(Unsupported)`; an unanswered probe shows `Unavailable(SupportUnknown)`. Neither retries silently.

Opening a vault pane reads once; there is no live refresh on subsequent vault changes. A retry re-reads from the host. Search is vault-only (project vault or personal vault, never both). Repository browsing is lazy and bounded (500 immediate eligible directory entries per folder). Path eligibility is checked independently for each file. The shared viewer handles both vault documents and repository files. Missing root and other host I/O errors take generic host failure; missing file and oversized file have separate typed replies.
