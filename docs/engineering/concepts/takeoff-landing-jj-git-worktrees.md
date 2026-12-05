---
title: Takeoff and Landing across jj, Git and the Linked Worktree
description: How an execution directory gets a jj workspace and a Git linked worktree, and how checkpoints, landing, release and discard treat each.
type: concept
updated: 2026-12-05
references:
  - pkg/hades/src/app.rs
  - pkg/hades/src/utils/config.rs
  - pkg/hades/src/project/workspace/git_link.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/workspace/hook_landing.rs
  - pkg/hades/src/project/workspace/hook_release.rs
  - pkg/hades/src/project/workspace/jj.rs
  - pkg/hades/src/project/workspace/mod.rs
  - pkg/hades/src/project/workspace/roots.rs
  - pkg/hades/src/project/workspace/task_capture.rs
  - pkg/hades/src/project/workspace/merge_back.rs
  - pkg/hades/src/ticket/launch.rs
  - Cargo.toml
---

Each execution directory has two layers. jj owns its files and commits. A Git linked worktree makes the directory look like part of the project to Git-aware tools. Nothing synchronises the two after takeoff.

## Takeoff sequence (fresh, legacy and detached)

`YachWorkspaceHook::takeoff_inner` runs this for an intent with no saved root record for the execution. Executions on the Git-first path replace steps 2 and 4's branch handling; see [Git-first takeoff](#git-first-takeoff-generated-phase-branch).

1. **Create the directory.** `<managed parent>/<execution_id>` is created empty (`prepare_execution_directory`). See [Managed execution parent](#managed-execution-parent).
2. **Register the linked worktree.** `register_worktree` adds the empty directory as a linked worktree with a detached HEAD at the takeoff parent. Git writes a `.git` gitlink file into the directory and an admin entry under the project's `.git/worktrees/`. The committer and `worktree.useRelativePaths=false` are open-time config overrides held in memory. The project's Git config is never written.
3. **Populate with jj.** `takeoff_from_source` runs `Workspace::init_external_git` against the project's Git directory, imports only the parent commit, and writes a working-copy commit whose tree is the parent's tree. With a non-empty scope it sets sparse patterns, then checks out. jj accepts the `.git` gitlink already present in the root.
4. **Build the index once.** `initialize_worktree_index` builds the index from the parent's tree. Paths outside the keep set are marked `EXTENDED | SKIP_WORKTREE`. Entries carry no stat data. The index is created with create-new, so an existing index is kept.

The keep set is `sparse_keep_paths(scope)`: the scope paths plus the root and ancestor `.gitignore` files. An empty scope keeps everything. Steps 2 and 4 run only on a fresh takeoff; restore runs jj alone (see [workspace lifecycle](../architecture/workspace-lifecycle.md)).

## Git-first takeoff (generated phase branch)

A new local agent-workspace execution of a ticket stage or publication takes off onto a real Git branch, `yach/<ticket-uuid>/<stage-number>`. Ticket composes the name in `ticket/launch.rs` and carries it on the durable `WorkspaceIntent` (`phase_branch`, serde default None). The SQL column is wired through migration 0132 `workspace_intent_phase_branch` in `utils/migrations.rs`. **Caveat:** `pkg/migrations/0132_workspace_intent_phase_branch.sql` is absent from the working tree, so that `include_str!` does not resolve and the crate does not build as checked out. Intents without it keep the sequence above. Remote placement, delegated stages, user-folder stages and transfer commits never carry it.

The Git-first path is chosen only by a strict first-takeoff predicate in `hook.rs`: no saved root record exists for the execution, the intent names a phase branch, and it has no controller. The legacy `fresh` flag (no root, or no `.jj`) keeps its legacy and repair role and never authorises this path.

On that first takeoff Yach:

1. **Creates or replaces the generated ref** `refs/heads/yach/<ticket>/<stage>` at the takeoff parent (`git_link.rs::create_phase_ref`, `PreviousValue::Any`). This replacement is allowed only on first Git-first takeoff. It is refused when the branch is the HEAD of the primary checkout or any linked worktree, and the name passes the commit-back ref-name contract.
2. **Registers the linked worktree attached to that branch** (`register_branch_worktree`) instead of a detached HEAD.
3. Runs the jj takeoff and index build as in the steps above.
4. Records `phase_branch` on the root record (`RootAssemblyRecord`, serde default None). The root record is the authority while the execution lives.

A retry that finds the root record never resets anything. `verify_phase_worktree` requires the branch to resolve, the worktree to be registered, and its HEAD to name the branch at the same commit, then returns without rerunning jj. A marked root with a missing `.jj` or a missing branch fails closed with `CommitBackIdentityMismatch`. Captures never change files on disk or move the branch.

**Source evidence.** Ticket records a `StageTakeoffRecord` (branch and exact commit) for each takeoff. For stage 1, or a stage after a user-workspace stage, the source is the checked-out branch and its commit. A detached checkout records `branch: None` with the commit for an eligible stage; otherwise it is still refused with `TakeoffBranchMissing`. A later stage takes off from the previous landed commit on `yach/<ticket>/<previous stage>`.

**Landing.** Accepted Git-first landing creates one wrap-up commit on the branch in the agent worktree only when the worktree has changes inside the recorded scope. Intermediate agent commits are kept, and a clean worktree keeps the existing tip. The message is the explicit override, then the workbook-marked message, then the mechanical message (see [landing ceremony](../architecture/landing-ceremony.md)). The landed identity is the Git-only `JjLanding::Git { commit_id }`. Git-first roots skip `commit_back`; Project verifies the branch still names the landed tip instead.

**Release.** Release verifies the branch names the frozen landed tip while the root exists, removes the worktree and execution directory, then releases the root record last. Re-runs after release read the durable landing row and never require the branch again. Ticket's merge-back waits for this release before touching the branch.

**Task capture.** Exact-file captures still chain jj commits from the previous capture head. On a Git-first root, a capture whose tree equals its parent records no capture and advances nothing. The task-history ref described in the PRD has no source in `pkg/hades/src`, so this doc does not claim it.

## Managed execution parent

The parent comes from the Config section `execution_workspace`, value `{ "parent": "/absolute/path" }`.

- **Default:** unset means `<data>/flows/executions`.
- **Override:** must be absolute. It is created if missing and canonicalized once before the runtime starts (`app.rs`, `start`). A relative value fails startup with `JobRecordPathInvalid`.
- **Timing:** a changed setting applies at the next startup.
- **Recording:** a created root stores its `managed_parent` at takeoff. Later decisions use that recorded parent, not the current setting.
- **Managed root:** only the exact direct child `<parent>/<execution_id>` is managed. Its canonical child path must not overlap the project root in either direction (`managed_root`, `hook.rs`).

Full rules: [workspace AGENTS](../../../pkg/hades/src/project/workspace/AGENTS.md#managed-execution-parent).

## Destination guard

`prepare_fresh_takeoff` decides how an existing directory is treated before step 2.

- **Empty and unregistered:** the canonical child path must not overlap the project root in either direction. Overlap fails with `JobRecordPathInvalid`.
- **Registered or non-empty:** `clear_incomplete_takeoff` requires the canonical path to equal `<managed parent>/<execution_id>` exactly. It rejects project-root overlap, deregisters the worktree, removes the directory and recreates it. This recovery is for legacy roots only. A Git-first root with a missing `.jj` or missing branch fails closed instead.

## Why the worktree exists

Harness tools (LSP, memories, categorisation) recognise a directory as part of a known Git project only through Git worktree linkage. A jj workspace is not a Git worktree, so jj takeoff alone is not enough.

## No ongoing sync

No HEAD or index synchronisation happens at checkpoints. Checkpoints write jj commits only. On the legacy path, `git diff` in the execution directory shows the cumulative change against the starting commit. On the Git-first path, agent commits move the branch, so `git diff` is against the branch tip and is not always cumulative from takeoff. No code in these files touches merge or rebase state.

## Checkpoints and landing

- **Checkpoints** are jj-only (`checkpoint_jj`). The identity is stored in `workspace_checkpoints`.
- **Landing** on the legacy path writes only the `yach/<ticket>/<stage>` ref, create-only, through commit-back. Git-first landing instead commits on the generated phase branch in the agent worktree. Neither touches the user's checkout, index or HEAD. Merge-back is the only path that changes the user's checkout. Legacy merge-back also checks out the phase branch there; eligible merge-back uses the checkout only when clean, else a managed worktree. See [merge-back](../guides/merge-back.md). The ceremony steps are in [landing ceremony](../architecture/landing-ceremony.md).

## Release and discard

Discard at landing, discard and release call `cleanup_execution_workspace` (`hook_release.rs`) for a recorded root. It runs three steps and always attempts all of them:

1. Deregister the linked worktree (`remove_worktree`).
2. Remove `.jj` from the directory.
3. Remove the directory.

The returned error is the first failure, so a deregistration error takes precedence.

- A recorded managed root is validated against its recorded parent first. A missing parent refuses destruction with an I/O error, so nothing is removed.
- A root without a recorded parent (legacy) is refused with `JobRecordPathInvalid`.
- Explicit, borrowed and Flow-owned roots keep their existing paths; the managed parent does not affect them.
- An absent registration is success. An absent repository is success only when the project has neither `.git` nor `HEAD`.
- Steps 2 and 3 still run when step 1 fails.

Release calls the cleanup only when a root record exists. Without one, it only checks that the directory is absent.

Archived `.jj` backends target the project's main `.git` (`source_repo.path()`), not the linked worktree. Deregistration therefore never breaks archived reads.

## Recovery

- **Interrupted takeoff:** the next takeoff finds the directory registered or non-empty and clears it under the destination guard. Imported commits stay in the shared store.
- **Interrupted landing:** resumes from its durable row phase rather than restarting from the directory.

## Conversation stages

`launch_current` in `ticket/launch.rs` starts a `ChildSource::Conversation` stage without a Flow. No takeoff, checkpoint or landing runs for it. Its gate is checked by `ensure_conversation_gate`.

## Shared gix instance and open-time overrides

`Cargo.toml` pins `gix` at `=0.90.0` and `jj-lib` at `=0.47.1`. `Cargo.lock` has one `gix` package, and jj-lib uses it too, so Yach and jj-lib share a single gix crate instance.

Registration passes committer and relative-path settings as open-time config overrides. Commit-back's ref creation sets the committer on the in-memory snapshot instead, as described in [workspace commit-back](../architecture/workspace-commit-back.md).

**Gotcha:** gix re-opens a registered worktree with its own options. Mutating the config snapshot of a repository opened this way loses the committer, so the overrides must be passed at open time.
