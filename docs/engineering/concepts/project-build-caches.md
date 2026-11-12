---
title: Project Build Caches
description: User-defined source-to-destination cache mappings with Link or Copy mode, authorized-source re-confinement on every use, and cold-start behavior when a source is missing.
type: concept
updated: 2026-11-12
references:
  - pkg/src/project/caches.rs
  - pkg/src/project/workspace/hook.rs
  - pkg/src/project/workspace/jj.rs
  - pkg/migrations/0030_project_caches.sql
---

Build caches in Yach are a user-defined source-to-destination mapping per project. Yach never discovers them; sources are paths the user explicitly hands over, and authorization is re-checked on every use.

## Mapping

`CacheMapping { id, label, source, destination, mode, authorized_source }`:

- `source` — the path the user supplied at creation.
- `authorized_source` — the canonical form recorded at creation.
- `destination` — relative path inside the execution workspace.
- `mode` — `CacheMode::Link` or `CacheMode::Copy`.

Storage is `project_caches` (`pkg/migrations/0030_project_caches.sql`, centralized queue). Destination validation rejects absolute paths, escape components (`..`), `.git`/`.jj`, control characters, and empty input. `validate_destination` opens the execution root with a `cap_std::fs::Dir` and refuses any existing component whose canonical form escapes the workspace — a planted symlink cannot smuggle writes out.

## Authorized-source re-confinement

`authorized_source(&mapping)` is called on every takeoff and every copy-back:

- `NotFound` → returns `Ok(None)`. The caller records `applied = false` and continues cold.
- Any other canonicalize failure, OR `canonical != authorized_source`, OR `!canonical.is_dir()` → returns `Err(ProjectError::CacheSourceChanged)`. At takeoff the error propagates and the takeoff fails; at copy-back it is caught, logged, and that cache is recorded `Failed` while landing continues. The moved source is never silently followed.

This is the confinement contract: a source that has moved, been repointed, or been replaced with a file is refused. The missing-source branch is distinct and non-fatal.

## Takeoff and landing

`materialize_caches` in `pkg/src/project/workspace/hook.rs:488-586`:

- `Link` (non-Windows): `parent_dir.symlink_contents(&source, name)` creates a symlink from the workspace destination to the authorized source. Windows fails with `WorkspaceError::WorkspaceIo` rather than degrading silently.
- `Copy`: the source directory is copied into the destination with `open_authorized_cache` and `copy_cache`, both confined to the authorized path.
- Missing source (`authorized_source` returns `Ok(None)`): push `ExecutionCache { mapping, applied: false, landing_status: None }` and continue.

At landing (`landing_inner`, hook.rs:273-280): initial status is assigned as a placeholder — `!cache.applied` becomes `SourceGone`, `Link` becomes `Mapped`, and `Copy` becomes `Failed`. Then `archive_caches` (hook.rs:597-619) archives applied Copy-mode caches to disk and sets status to `Archived` (or leaves it `Failed` if archiving fails). Finally `copy_back_caches` (hook.rs:671-688) processes caches with `Archived` status, copying them back to the authorized source and setting status to `Mapped` (or `Failed` or `SourceGone`).

The durable landing record captures the final outcome, but **no user-facing notice is surfaced at takeoff** — this was reviewer F25 and the user declined it (NO FIX).

## Snapshot exclusion

Cache destinations live inside the execution root but must not enter the jj checkpoint or landing trees. At checkpoint (`checkpoint()` in `pkg/src/project/workspace/jj.rs:94-192`), `SnapshotOptions.base_ignores` chains three sources: `GitIgnoreFile::empty()`, a `.yach-flow-ignore` file, and a patterns string. The patterns string starts with `/workflow/\n/artifacts/\n` hardcoded, then appends each cache destination path with proper escaping for gitignore special characters (`\\`, `*`, `?`, `[`, `]`, space). The `start_tracking_matcher` is `EverythingMatcher`, so everything is tracked except what the ignore patterns exclude. Cache contents and links are never tracked from the first snapshot after setup; nothing needs to be untracked.

## Copy-back

Copy-mode caches are first archived to `<config>/work/<execution_id>/caches/<id>/` (status becomes `Archived`), then the archive contents are copied back to the authorized source (status becomes `Mapped`). If the archive step fails, the status is `Failed` and copy-back is skipped. If copy-back fails, the status is `Failed`. If the source is missing at copy-back time, the status is `SourceGone`.

**Copy-back overwrites in place.** There is no content-conflict detection — archived files replace same-named files in the source directory (`copy_cache` over the authorized source). This was the F3 correction: the previous conflict-resolution machinery (hash comparison, copy-in baselines, locking) was removed per user adjudication. The landing record stores each mapping's outcome (`Mapped`, `Failed`, `SourceGone`, `Archived`) where the code writes it; this doc does not claim those outcomes drive any later remapping.

## What caches are not

- Not automatic. No discovery, no measurement, no typed-cache/iroh-blob model.
- Not a retry mechanism. See [Project tasks](../architecture/project-tasks.md).
- Not a source of permissions. See [Permission sets](permission-sets.md).

## Related

- [Workspace lifecycle](../architecture/workspace-lifecycle.md) — takeoff and landing paths that materialize caches.
- [Workspace root and scope](workspace-root-and-scope.md) — how execution roots confine writes.
- [App-owned checkpoints](app-owned-checkpoints.md) — why Flow stores no checkpoint when an intent exists.
