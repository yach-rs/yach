---
title: jj Shared Git Store
description: How execution workspaces share the project's Git object store through jj without copying uncommitted work, fetching, or spawning Git.
type: concept
updated: 2026-11-20
references:
  - pkg/hades/src/project/workspace/jj.rs
  - pkg/hades/src/project/workspace/git_link.rs
  - Cargo.toml
---

Yach's workspace attaches jj to the project's own Git repository. jj reads and writes objects against that store; no copy, no fetch, no subprocess.

## Why external-git

Copying the project folder would risk pulling in the user's uncommitted edits, would duplicate large object stores, and would require a synchronization strategy at landing. Fetching from a temporary remote would require push access, credentials, and network round-trips. Instead, `Workspace::init_external_git(settings, execution_root, source_repo.path())` points jj at the project's `.git` directory. jj treats that directory as its Git backend: commit and tree objects live alongside the project's own objects, and jj's own bookkeeping goes under the execution root's `.jj/`.

## What is written

- Commit, tree, and blob objects imported for the parent commit and every checkpoint — written into the project's `.git/objects/` via jj's external-git backend.
- `refs/jj/keep/*` refs maintained by jj-lib to pin imported commits across garbage collection — written into the project's `.git/refs/`.
- `.jj/` under the execution root holds jj's op log, working-copy state, and sparse-pattern metadata. Nothing jj writes lands in the project's worktree or index.
- The execution root also carries a `.git` gitlink file from the linked-worktree registration (see [takeoff, landing and the linked worktree](takeoff-landing-jj-git-worktrees.md)). Registration adds an admin entry under the project's `.git/worktrees/`, and the execution's index lives in that admin directory. The project's own index, HEAD and config are not written.

## Takeoff never copies

`jj::takeoff` imports only the parent commit id:

```rust
let backend = git::get_git_backend(tx.repo().store()).map_err(jj_error)?;
backend.import_head_commits([&parent_id]).map_err(jj_error)?;
```

The parent is the project's committed HEAD (or a recorded root's commit id). Uncommitted edits in the project worktree and untracked files are invisible to the import and never materialize in the execution root. The execution root's working copy is populated by `workspace.check_out(...)` against the new working-copy commit, which is a fresh commit whose tree is the parent's tree.

## Why no push and no subprocess

Everything Yach needs is local:

- Objects and refs are written directly into the project's `.git` through jj-lib and gix.
- Landing and commit-back both operate against the same on-disk store.
- A push is the user's choice, performed outside Yach; Yach produces a local ref that the user can push at will.

Avoiding a Git subprocess also removes the class of failures caused by shell quoting, PATH resolution, and per-platform `git` behavior. All writes go through typed Rust libraries pinned in the root `Cargo.toml`:

```toml
jj-lib = { version = "=0.47.1" }
gix = { version = "=0.90.0", ... }
```

## Related

- [Workspace lifecycle](../architecture/workspace-lifecycle.md)
- [App-owned checkpoints](app-owned-checkpoints.md)
- [Workspace root and scope](workspace-root-and-scope.md)
- [Takeoff, landing and the linked worktree](takeoff-landing-jj-git-worktrees.md)
- [Project workspace rules](../../../pkg/hades/src/project/workspace/AGENTS.md)
