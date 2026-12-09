---
title: Workspace Lifecycle
description: jj-backed execution workspaces attached to a project's Git store, driven by workspace intents and Aves Flow lifecycle callbacks.
type: architecture
updated: 2026-12-09
references:
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/workspace/hook_landing.rs
  - pkg/hades/src/project/workspace/hook_release.rs
  - pkg/hades/src/project/workspace/preserved/sweep.rs
  - pkg/hades/src/project/workspace/preserved/store.rs
  - pkg/hades/src/project/workspace/git_link.rs
  - pkg/hades/src/project/workspace/jj.rs
  - pkg/hades/src/project/workspace/intent.rs
  - pkg/hades/src/project/workspace/roots.rs
  - pkg/hades/src/project/workspace/setup.rs
  - pkg/hades/src/project/workspace/record.rs
  - pkg/hades/src/project/workspace/mod.rs
  - pkg/hades/src/project/stage_review.rs
  - pkg/hades/src/ticket/compose.rs
  - pkg/hades/src/ticket/review.rs
  - ../aves/crates/aves/src/flow/hook.rs
  - pkg/hades/src/app.rs
---

Yach's workspace machinery attaches a jj workspace to a project's existing Git store for the duration of one Flow execution. Every step is driven by a `FlowAppWorkspaceHook` callback; every step short-circuits when the Flow has no recorded `WorkspaceIntent`.

## Intent as the gate

`WorkspaceIntent::load(config_dir, flow_id)` checks whether the application claims the workspace. Ticket and project task launch paths supply intents. Absence is a clean no-op:

- `takeoff` returns the Flow-supplied execution root without touching it.
- `checkpoint` returns the default checkpoint result without a workspace snapshot.
- `restore`, `landing`, `release_artifacts` return `Ok(())` without writing anything.

No intent row means no takeoff, no checkpoint, no restore, no landing, no release. The workspace subsystem never creates an intent of its own.

## Takeoff

`FlowAppWorkspaceHook::takeoff` is the first real call. It runs `takeoff_inner`:

1. Load the intent. `Project { root }` reads the project's current HEAD; `RecordedRoot` loads a prior root and checks scope narrowing. `RecordedLanding`, `GitCommit`, and `TransferCommit` supply other recorded or explicit commit sources.
2. Build a `RootAssemblyRecord` (uuid root id, flow and execution ids, project root, mount point, commit id, scope, kind).
3. On a fresh takeoff, register the empty directory as a Git linked worktree (`register_worktree`) before any jj work. Its HEAD is the takeoff parent, detached. On the Git-first path it is instead the generated `yach/<ticket>/<stage>` phase branch, created at that parent on the first takeoff (see [takeoff, landing and the linked worktree](../concepts/takeoff-landing-jj-git-worktrees.md#git-first-takeoff-generated-phase-branch)).
4. Run `jj::takeoff` inside `spawn_blocking`. It calls `Workspace::init_external_git(settings, execution_root, source_repo.path())`, imports the parent commit, writes a new working-copy commit on top of the parent tree, then — if the scope is non-empty — sets sparse patterns. The sparse set includes every scope path, the root `.gitignore`, and each scope ancestor's `.gitignore`.
5. On a fresh takeoff, build the Git index once from the parent's tree (`initialize_worktree_index`). Paths outside the keep set are marked skip-worktree.
6. Save the root record.
7. On a fresh takeoff for a project, run the approved `takeoff` setup commands in the workspace ([workspace setup](../concepts/workspace-setup.md)); a failure fails the takeoff.

Takeoff never copies the user's folder. It never pulls in uncommitted changes. The parent commit is the only content that enters. The linked Git worktree is registered and its index built in the same takeoff; see [takeoff, landing and the linked worktree](../concepts/takeoff-landing-jj-git-worktrees.md).

A **gate-review intent** is the exception: a reviewer works in the stage's own borrowed root rather than a new workspace, so takeoff returns that root instead of creating one. The intent records the review parent — project, stage flow, stage execution, and root id — and that record is what makes the borrow verifiable.

## Checkpoint

`FlowAppWorkspaceHook::checkpoint` runs at the start of the Flow and at every transition. `checkpoint_inner`:

1. Intent check — absent intent returns without a workspace snapshot.
2. `jj::checkpoint` runs inside `spawn_blocking` + `Handle::current().block_on(...)`. It opens the workspace, snapshots with base ignores chained from `.yach-flow-ignore` covering `/workflow/` and `/artifacts/`, tracks symlinks (`start_tracking_matcher: EverythingMatcher`).
3. If the new tree's `tree_ids_and_labels()` equals the parent's, no commit is written; the parent identity is returned.
4. Otherwise the working-copy commit is rewritten with the new tree, `rebase_descendants` is awaited, a fresh working-copy commit is created above it, the transaction commits.
5. The `(change_id, commit_id)` pair is stored in `workspace_checkpoints` keyed by execution id.
6. Returns the default checkpoint result; the jj identity is stored by Yach.

## Restore

`FlowAppWorkspaceHook::restore` re-attaches jj in a fresh execution root after a restart:

1. Load intent (absent → no-op).
2. Load the execution's root record and latest checkpoint.
3. Run `jj::takeoff` again with the checkpoint's commit id — or the root commit id if no checkpoint exists — as the parent. The scope is the intent's scope when it has one, otherwise the recorded root's scope; `ensure_narrower` is not re-checked at restore. Restore does not register the linked worktree or rebuild the Git index, so a directory that was deleted comes back without its Git linkage.

Restore is effectively a fresh takeoff against the last known commit.

## Landing

`FlowAppWorkspaceHook::landing` records terminal evidence and begins the durable landing row. Ticket decides gated stage disposition; ungated publication and task outcomes are handed to Project from the hook. Project snapshots and archives Accepted work or discards the workspace, writes and publishes the record, and completes the ceremony. On the Git-first path, Accepted work is instead committed on the phase branch (at most one wrap-up commit) and verified against the branch tip; the record and ceremony are unchanged. Aborted status alone does not determine the decision. See [Landing ceremony](landing-ceremony.md).

A **gate-review intent** never lands: the reviewer is not landing the stage's work, so the hook returns without recording or disposing anything.

## Release

`FlowAppWorkspaceHook::release_artifacts` checks the completed landing and frozen result before deleting local preparation files, checkpoints, roots, and workspace artifacts. When a root record exists, it deregisters the linked worktree first. A delegated result also requires controller acknowledgment. Release is retryable and preserves the completed landing row. The landing worker runs the same release as soon as a landing is done, rather than waiting for Flow's history pruning; see [Landing ceremony](landing-ceremony.md).

## Related

- [Ticket archives](ticket-archives.md)
- [Takeoff, landing and the linked worktree](../concepts/takeoff-landing-jj-git-worktrees.md)
- [Workspace commit-back](workspace-commit-back.md)
- [jj shared Git store](../concepts/jj-shared-git-store.md)
- [App-owned checkpoints](../concepts/app-owned-checkpoints.md)
- [Workspace root and scope](../concepts/workspace-root-and-scope.md)
- [Job records](../concepts/job-records.md)
- [Landing ceremony](landing-ceremony.md)
- [Project workspace rules](../../../pkg/hades/src/project/workspace/AGENTS.md)
