---
title: Workspace Lifecycle
description: jj-backed execution workspaces attached to a project's Git store, driven by workspace intents and Aves Flow lifecycle callbacks.
type: architecture
updated: 2026-11-10
references:
  - pkg/src/project/workspace/hook.rs
  - pkg/src/project/workspace/jj.rs
  - pkg/src/project/workspace/intent.rs
  - pkg/src/project/workspace/roots.rs
  - pkg/src/project/workspace/record.rs
  - pkg/src/project/workspace/mod.rs
  - pkg/src/ticket/compose.rs
  - ../aves/crates/aves/src/flow/hook.rs
  - pkg/src/backend.rs
---

Yach's workspace machinery attaches a jj workspace to a project's existing Git store for the duration of one Flow execution. Every step is driven by a `FlowAppWorkspaceHook` callback; every step short-circuits when the Flow has no recorded `WorkspaceIntent`.

## Intent as the gate

`WorkspaceIntent::load(config_dir, flow_id)` is the first call in every hook step. The readiness service writes the intent (`readiness/workspace_session.rs`) when a Flow is handed a project; `intent.rs` only defines the type. Absence is a clean no-op:

- `takeoff` returns `Ok(())` without touching the execution root.
- `checkpoint` returns `FlowAppCheckpoint::Flow` — Flow keeps its own capture.
- `restore`, `landing`, `release_artifacts` return `Ok(())` without writing anything.

No intent row means no takeoff, no checkpoint, no restore, no landing, no release. The workspace subsystem never creates an intent of its own.

## Takeoff

`FlowAppWorkspaceHook::takeoff` is the first real call. It runs `takeoff_inner`:

1. Load the intent. Two sources: `Project { root }` reads the project's current HEAD via `gix::open(...).head_id()`; `RecordedRoot { reference }` loads the prior `RootAssemblyRecord` and calls `RootStore::ensure_narrower(recorded_scope, requested_scope)` — the new scope must be equal to or a subset of the recorded scope.
2. Build a `RootAssemblyRecord` (uuid root id, flow and execution ids, project root, mount point, commit id, scope, kind).
3. Run `jj::takeoff` inside `spawn_blocking`. It calls `Workspace::init_external_git(settings, execution_root, source_repo.path())`, imports the parent commit, writes a new working-copy commit on top of the parent tree, then — if the scope is non-empty — sets sparse patterns. The sparse set includes every scope path, the root `.gitignore`, and each scope ancestor's `.gitignore`.
4. Save the root record.

Takeoff never copies the user's folder. It never pulls in uncommitted changes. The parent commit is the only content that enters.

## Checkpoint

`FlowAppWorkspaceHook::checkpoint` runs at the start of the Flow and at every transition. `checkpoint_inner`:

1. Intent check — absent intent returns `FlowAppCheckpoint::Flow`.
2. `jj::checkpoint` runs inside `spawn_blocking` + `Handle::current().block_on(...)`. It opens the workspace, snapshots with base ignores chained from `.yach-flow-ignore` covering `/workflow/` and `/artifacts/`, tracks symlinks (`start_tracking_matcher: EverythingMatcher`).
3. If the new tree's `tree_ids_and_labels()` equals the parent's, no commit is written; the parent identity is returned.
4. Otherwise the working-copy commit is rewritten with the new tree, `rebase_descendants` is awaited, a fresh working-copy commit is created above it, the transaction commits.
5. The `(change_id, commit_id)` pair is stored in `workspace_checkpoints` keyed by execution id.
6. Returns `FlowAppCheckpoint::App` — Flow stores no checkpoint of its own.

## Restore

`FlowAppWorkspaceHook::restore` re-attaches jj in a fresh execution root after a restart:

1. Load intent (absent → no-op).
2. Load the execution's root record and latest checkpoint.
3. Run `jj::takeoff` again with the checkpoint's commit id — or the root commit id if no checkpoint exists — as the parent. The scope is the intent's scope when it has one, otherwise the recorded root's scope; `ensure_narrower` is not re-checked at restore.

Restore is effectively a fresh takeoff against the last known commit.

## Landing

`FlowAppWorkspaceHook::landing` runs at the terminal outcome. `landing_inner`:

- **Aborted.** `jj::discard_workspace` removes `.jj` from the execution root. No archive is written. The job record lands with `work: None` (null `work_logical_id`, `work_state_id`, `work_physical_id`).
- **Succeeded or Failed.** The last checkpoint identity is loaded from `workspace_checkpoints`. `jj::archive_landing` writes `landing.json` and moves `.jj` into `<config_dir>/work/<execution_id>/`. No new snapshot or commit is taken — the landed work is the last checkpoint commit. The job record lands with the full `WorkIdentity`.

Aves calls `landing` again at retention cleanup (`checkpoints.rs:408`). That second call finds the existing `landing.json` through `recover_landing`, verifies the identity, and returns without re-archiving (`jj.rs:25-43,143-148`).

The project worktree, index, HEAD, and Git config are never touched.

## Release

`FlowAppWorkspaceHook::release_artifacts` runs at Flow's retention cleanup. `release_inner`:

1. Intent check — absent intent returns `Ok(())` without cleanup.
2. `JobRecordStore::delete` removes the Parquet file (NotFound is success) and its index row.
3. `workspace_checkpoints` deletes the execution's row.
4. `RootStore::release_execution` deletes the execution's root rows.
5. `remove_dir_all` on `<config_dir>/work/<execution_id>/` — NotFound is success.

No marker, no crash guard. Calling release twice is safe. After release, commit-back for that execution is impossible — the archive is gone.

## Related

- [Workspace commit-back](workspace-commit-back.md)
- [jj shared Git store](../concepts/jj-shared-git-store.md)
- [App-owned checkpoints](../concepts/app-owned-checkpoints.md)
- [Workspace root and scope](../concepts/workspace-root-and-scope.md)
- [Job records](../concepts/job-records.md)
- [Project workspace rules](../../../pkg/src/project/workspace/AGENTS.md)
