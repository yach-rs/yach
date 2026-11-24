---
title: App-Owned Checkpoints
description: Yach-owned jj snapshots and durable checkpoint identities that replace Flow's own checkpoint capture when a workspace intent exists.
type: concept
updated: 2026-11-20
references:
  - pkg/hades/src/project/workspace/jj.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/workspace/hook_landing.rs
  - pkg/migrations/0009_workspace_checkpoints.sql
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

The base ignore layer covers Flow's own `/workflow/` and `/artifacts/` directories. Copy-mode cache destinations from the root record are added to that layer. The project's committed `.gitignore` still applies through the tree's committed entries. Symlinks are tracked as entries.

If `tree.tree_ids_and_labels() == parent.tree().tree_ids_and_labels()`, the tree is unchanged and the parent identity is returned without a new commit. Otherwise the working-copy commit is rewritten with the new tree, `rebase_descendants` is awaited, a fresh working-copy commit is created, and the transaction commits.

## Storage

The latest checkpoint per execution lives in `workspace_checkpoints(execution_id PK, change_id, commit_id)`. Each new checkpoint overwrites the row — one row per execution, the most recent identity.

## Landing freezes the identity

Landing does not trust the stored checkpoint row. `decide_landing` in `hook_landing.rs` uses the identity already frozen on the landing row. When none is frozen, it takes a jj snapshot with `checkpoint_jj`, freezes the result on the row, and only then archives. A Discarded decision takes no identity.

The archive's `landing.json` records the identity; commit-back later reads it from there.

## Abort teardown

On abort, no checkpoint is taken and no archive is written. `jj::discard_workspace` removes `.jj` from the execution root as part of cleanup. Cleanup also deregisters the linked worktree and removes the directory; see [takeoff, landing and the linked worktree](takeoff-landing-jj-git-worktrees.md). The job record lands with `work: None`, and commit-back later rejects it with `CommitBackNoWork`.

## Related

- [Workspace lifecycle](../architecture/workspace-lifecycle.md)
- [jj shared Git store](jj-shared-git-store.md)
- [Takeoff, landing and the linked worktree](takeoff-landing-jj-git-worktrees.md)
- [Job records](job-records.md)
- [Project workspace rules](../../../pkg/hades/src/project/workspace/AGENTS.md)
