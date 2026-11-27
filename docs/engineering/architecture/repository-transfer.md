---
title: Repository Transfer
description: Authorized encrypted Git pack exchange, verification, and local project binding.
type: architecture
updated: 2026-11-27
references:
  - Cargo.toml
  - pkg/hades/src/project/domain.rs
  - pkg/hades/src/project/messages.rs
  - pkg/hades/src/project/actor.rs
  - pkg/hades/src/project/delegation_ops.rs
  - pkg/hades/src/project/delegation/results.rs
  - pkg/hades/src/project/stage_review.rs
  - pkg/hades/src/project/transfer/mod.rs
  - pkg/hades/src/project/transfer/store.rs
  - pkg/hades/src/project/transfer/serve.rs
  - pkg/hades/src/project/transfer/fetch.rs
  - pkg/hades/src/project/move_here.rs
  - pkg/hades/src/labels/transfer.rs
---

Repository content moves through encrypted Machine content, fetched by the receiver, not through a Git subprocess. Git operations use gix 0.90.0 and gix-pack 0.77.0 with generation and streaming-input enabled. A sender can prepare a descriptor before the receiver fetches it: delegated launch publishes the initial pack before calling the executor.

## Sender and authorization

The public `FetchRepositoryPack` operation returns a descriptor, not pack bytes. Project's authorization hook requires the requester to equal `AuthProjection.issuer`. The actor reads the frozen delegation grant before accessing the project binding or repository; the requester must match the grant, and every nonempty wanted commit must be authorized by it. For a delegation result, wants must exactly match the grant, the requester must be the controller, and haves must be empty.

The source is selected locally: `PackSource::HandedOver` serves the validated project root; `PackSource::TransferStore` serves a delegation result from Yach's store. No peer supplies a filesystem path. Serving a handed-over root rejects linked worktrees, alternates and git-file layouts; configured filter drivers are rejected. Generation runs in `spawn_blocking`, expands the wanted commits and their objects, and writes a non-thin pack.

The generator supports have boundaries, but current delegation launch and result paths use no haves, so they send the complete history reachable from the wanted commits. Incremental size optimization is not wired into those paths; the public operation does accept haves.

Machine `EncryptContent` encrypts the pack for the requester with execution identity `yach-pack/<delegation>/<transfer>`. A create-only prepared sidecar stores the encrypted content and frozen identity; retries validate and reuse it rather than generating new ciphertext. Machine `ImportContent` pins the ciphertext under the distinct stable tag `yach-pack-<delegation>-<transfer>`. The returned descriptor carries its content root, format version and recipient envelopes.

## Receiver and transfer store

The receiver validates the descriptor and independently requested target and ref, then uses `FetchContentFromPeer` and `ReadContent`. It checks the ciphertext's BLAKE3 hash against the root before `DecryptContent`; the plaintext is zeroized after use. Both materialized ciphertext and plaintext are limited to 256 MiB, but are held whole in memory before their size checks. Fetches are serialized by a process-local mutex, not a cross-process lock.

The plaintext scratch pack is ingested with `gix::odb::pack::Bundle::write_to_directory`. Its default input mode is `Mode::Verify`, and the ingest allocation limit is 256 MiB. No external thin-pack base lookup is supplied. After ingest, a closure walk checks every wanted commit, parent, tree and blob in the store; submodule gitlinks are not traversed. A failed closure check discards pack files created by that ingest, not pre-existing ones.

Only after verification does the receiver create a `refs/heads/yach/...` ref. The target must be among the wanted commits; a pre-existing ref to the same commit is idempotent, while a different target is refused. The receiver attempts to unpin its per-transfer Machine tag after either success or failure and reports unpin failure. Scratch files are removed on normal completion and best-effort on failure; a stale scratch file is removed before retry.

The store is a Yach-owned bare repository at `<data>/transfer/git`, created when absent. The transfer code still names its root parameter `config_dir`, but `project/handle.rs` passes `boot.data_dir` into that parameter, so the path is under the data directory, not the configuration directory. Transfer accepts SHA-1 object hashes only. Object database handles used for pack generation and checkout call `prevent_pack_unload()` before object enumeration.

## Importing a fetched result into a project

Fetching a delegation result and importing it into a project are separate steps. The fetch ends with a verified pack in the transfer store; the import then moves the frozen commit into the target project **as objects only** — `import_commit` ingests the pack into the project's object database and publishes no ref. The project's own branches are untouched by the import.

This is the path a controller takes for a stage that ran elsewhere: the result commit is imported into the bound project when it has a local root, and stays in the transfer store when it does not. The imported commit becomes the parent of the stage's borrowed review root, and the stage's landing later commits back the corrected work under the ticket's own ref.

## Move here

Binding a project root uses only the user-handed-over folder. For an empty directory, move here checks out the latest stage ref from the transfer store; if a known base exists it must be an ancestor of that stage. A failed checkout attempts to clear the directory through a retained no-follow directory handle, without removing the selected directory or following links.

An existing clone is adopted without changing its worktree, index or HEAD. Its HEAD must descend from the known base when one exists; divergent candidates are refused. Both paths validate the resulting repository and reject unsupported layouts and configured filters before saving the binding.

## Related

- [Flow delegation](flow-delegation.md)
- [Project domain](project-domain.md)
- [Workspace commit-back](workspace-commit-back.md)
