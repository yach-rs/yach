---
title: App-Owned Checkpoints
description: Yach-owned jj snapshots and durable checkpoint identities that replace Flow's own checkpoint capture when a workspace intent exists.
type: concept
updated: 2026-11-10
references:
  - pkg/src/project/workspace/jj.rs
  - pkg/src/project/workspace/hook.rs
  - pkg/src/project/workspace/queries/0009_workspace_checkpoints.sql
---

Each Flow checkpoint produces a jj commit in the project's Git store. Yach owns that sequence; Flow stores no checkpoint of its own when a workspace intent is present.

## Checkpoint hook contract

`FlowAppWorkspaceHook::checkpoint` returns `FlowAppCheckpoint::App` when the hook took the snapshot, or `FlowAppCheckpoint::Flow` when Flow should keep its own capture. `YachWorkspaceHook::checkpoint_inner` returns:

- `FlowAppCheckpoint::Flow` — no `WorkspaceIntent` for the flow. No jj work happens.
- `FlowAppCheckpoint::App` — intent is present; Yach has snapshotted the run folder and stored the resulting `(change_id, commit_id)` in `workspace_checkpoints`.

## What a checkpoint does

`jj::checkpoint` opens the workspace, starts a working-copy mutation, and calls `locked_wc().snapshot(&options)` with:

```rust
base_ignores: GitIgnoreFile::empty()
    .chain(RepoPath::root(), Path::new(".yach-flow-ignore"), b"/workflow/\n/artifacts/\n")
    .map_err(jj_error)?,
start_tracking_matcher: &EverythingMatcher,  // symlinks tracked
force_tracking_matcher: &NothingMatcher,
```

The base ignore layer covers Flow's own `/workflow/` and `/artifacts/` directories. The project's committed `.gitignore` still applies through the tree's committed entries. Symlinks are tracked as entries.

If `tree.tree_ids_and_labels() == parent.tree().tree_ids_and_labels()`, the tree is unchanged and the parent identity is returned without a new commit. Otherwise the working-copy commit is rewritten with the new tree, `rebase_descendants` is awaited, a fresh working-copy commit is created, and the transaction commits.

## Storage

The latest checkpoint per execution lives in `workspace_checkpoints(execution_id PK, change_id, commit_id)`. Each new checkpoint overwrites the row — one row per execution, the most recent identity.

## Landing takes the last checkpoint

On success or failure, `landing_inner` loads the checkpoint identity and uses it as the landed work. No fresh snapshot is taken at landing:

```rust
let identity = load_checkpoint(&self.config_dir, execution.execution_id)
    .await?
    .ok_or(WorkspaceError::WorkingCopyCommitMissing)?;
archive_landing(&execution_root, &config_dir, &execution_id, &identity).await?;
```

The archive's `landing.json` records this identity; commit-back later reads it from there.

## Abort teardown

On abort, no checkpoint is taken and no archive is written. `jj::discard_workspace` removes `.jj` from the execution root. The job record lands with `work: None`, and commit-back later rejects it with `CommitBackNoWork`.

## Related

- [Workspace lifecycle](../architecture/workspace-lifecycle.md)
- [jj shared Git store](jj-shared-git-store.md)
- [Job records](job-records.md)
- [Project workspace rules](../../../pkg/src/project/workspace/AGENTS.md)
