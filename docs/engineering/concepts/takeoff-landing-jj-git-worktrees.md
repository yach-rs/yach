---
title: Takeoff and Landing across jj, Git and the Linked Worktree
description: How an execution directory gets a jj workspace and a Git linked worktree, and how checkpoints, landing, release and discard treat each.
type: concept
updated: 2026-11-27
references:
  - pkg/hades/src/app.rs
  - pkg/hades/src/utils/config.rs
  - pkg/hades/src/project/workspace/git_link.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/workspace/hook_landing.rs
  - pkg/hades/src/project/workspace/hook_release.rs
  - pkg/hades/src/project/workspace/jj.rs
  - pkg/hades/src/project/workspace/mod.rs
  - pkg/hades/src/ticket/launch.rs
  - Cargo.toml
---

Each execution directory has two layers. jj owns its files and commits. A Git linked worktree makes the directory look like part of the project to Git-aware tools. Nothing synchronises the two after takeoff.

## Takeoff sequence (fresh)

`YachWorkspaceHook::takeoff_inner` runs this for an intent with no saved root record for the execution.

1. **Create the directory.** `<managed parent>/<execution_id>` is created empty (`prepare_execution_directory`). See [Managed execution parent](#managed-execution-parent).
2. **Register the linked worktree.** `register_worktree` adds the empty directory as a linked worktree with a detached HEAD at the takeoff parent. Git writes a `.git` gitlink file into the directory and an admin entry under the project's `.git/worktrees/`. The committer and `worktree.useRelativePaths=false` are open-time config overrides held in memory. The project's Git config is never written.
3. **Populate with jj.** `takeoff_from_source` runs `Workspace::init_external_git` against the project's Git directory, imports only the parent commit, and writes a working-copy commit whose tree is the parent's tree. With a non-empty scope it sets sparse patterns, then checks out. jj accepts the `.git` gitlink already present in the root.
4. **Build the index once.** `initialize_worktree_index` builds the index from the parent's tree. Paths outside the keep set are marked `EXTENDED | SKIP_WORKTREE`. Entries carry no stat data. The index is created with create-new, so an existing index is kept.

The keep set is `sparse_keep_paths(scope)`: the scope paths plus the root and ancestor `.gitignore` files. An empty scope keeps everything. Steps 2 and 4 run only on a fresh takeoff; restore runs jj alone (see [workspace lifecycle](../architecture/workspace-lifecycle.md)).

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
- **Registered or non-empty:** `clear_incomplete_takeoff` requires the canonical path to equal `<managed parent>/<execution_id>` exactly. It rejects project-root overlap, deregisters the worktree, removes the directory and recreates it.

## Why the worktree exists

Harness tools (LSP, memories, categorisation) recognise a directory as part of a known Git project only through Git worktree linkage. A jj workspace is not a Git worktree, so jj takeoff alone is not enough.

## No ongoing sync

No HEAD or index synchronisation happens at checkpoints. Checkpoints write jj commits only. `git diff` in the execution directory therefore shows the cumulative change against the starting commit. No code in these files touches merge or rebase state.

## Checkpoints and landing

- **Checkpoints** are jj-only (`checkpoint_jj`). The identity is stored in `workspace_checkpoints`.
- **Landing** writes only the `yach/<ticket>/<stage>` ref, create-only, through commit-back. It never touches the user's checkout, index or HEAD. The ceremony steps are in [landing ceremony](../architecture/landing-ceremony.md).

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
