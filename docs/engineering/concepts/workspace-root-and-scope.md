---
title: Workspace Root and Scope
description: Durable workspace root records identify the parent commit and sparse checkout scope, including constraints on narrowing recorded roots.
type: concept
updated: 2026-11-20
references:
  - pkg/hades/src/project/workspace/roots.rs
  - pkg/hades/src/project/workspace/intent.rs
  - pkg/hades/src/project/workspace/jj.rs
  - pkg/hades/src/project/workspace/git_link.rs
  - pkg/migrations/0006_workspace_roots.sql
---

A root record is the durable record of one execution's attachment to a project: the commit id the workspace was built against and the scope paths the sparse checkout covers. There is no blob store — the record lives in `workspace_roots`.

## Root record shape

`RootAssemblyRecord` in `roots.rs`:

```rust
pub(crate) struct RootAssemblyRecord {
    pub(crate) root_id: String,         // uuid, PK in workspace_roots
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) flow_id: FlowId,
    pub(crate) kind: RootKind,          // FreshCheckout | RecordedRoot
    pub(crate) project_root: PathBuf,
    pub(crate) mount_point: PathBuf,    // execution root
    pub(crate) commit_id: String,       // hex Git commit
    pub(crate) scope: Vec<PathBuf>,
}
```

The table is keyed by `root_id`, indexed by `(execution_id, root_id)`. The JSON `record_json` column stores the full record.

## Fresh checkout vs recorded root

Takeoff chooses the kind based on the intent source:

- `WorkspaceIntentSource::Project { root }` — fresh checkout. The parent commit is the project's current HEAD read via `gix::open(&project_root).head_id()`. `kind = FreshCheckout`.
- `WorkspaceIntentSource::RecordedRoot { reference }` — recorded root. The prior `RootAssemblyRecord` is loaded by `root_id` and its `commit_id` reused. `kind = RecordedRoot`. The requested scope must be equal to or narrower than the recorded scope; when the recorded scope is empty (a `FreshCheckout` root), any requested scope is accepted — `ensure_narrower` only constrains a `RecordedRoot`.

## Scope narrowing

`RootStore::ensure_narrower(recorded, requested)` enforces:

- An empty request against a non-empty recorded scope is rejected (`RootScopeWider`). When the recorded scope is empty (a `FreshCheckout` root), any requested scope is accepted — the narrowing check only constrains a `RecordedRoot`.
- Each requested path must equal a recorded path or start with a recorded path.
- Each scope path must pass `WorkspaceIntent::validate_scope` — non-empty, every component `Component::Normal`. A path escaping the project (containing `..` or absolute components) is rejected with `ScopeEscapesProject`.

## Sparse checkout and .gitignore

`jj::takeoff_async` translates the scope into sparse patterns. With a non-empty scope:

```rust
let mut paths = scope.iter().map(|p| RepoPathBuf::from_relative_path(p)).collect();
// Always include the root .gitignore
let root_ignore = RepoPathBuf::from_relative_path(".gitignore")?;
if !paths.contains(&root_ignore) { paths.push(root_ignore); }
// Plus each scope ancestor's .gitignore
for path in scope {
    for component in ancestors(path) {
        let ignore = component.join(".gitignore");
        if !paths.contains(&ignore) { paths.push(ignore); }
    }
}
locked_wc().set_sparse_patterns(paths).await?;
```

This guarantees that ignore rules governing the scoped-in paths are always present — without them, jj's snapshot would track files the project's own ignores say to drop. A fresh takeoff builds the Git index from the same keep set: paths outside it are marked skip-worktree, not removed. See [takeoff, landing and the linked worktree](takeoff-landing-jj-git-worktrees.md).

## Uncommitted changes never enter

Takeoff imports only the parent commit id via `backend.import_head_commits([&parent_id])` and constructs a new working-copy commit whose tree is `base.tree()` — the parent's tree. The project's uncommitted edits and untracked files are not read and not materialized in the execution root. The test `takeoff_and_checkpoint_keep_only_agent_changes` verifies this by leaving dirty edits in the project and confirming the execution root holds only committed content.

## Related

- [Workspace lifecycle](../architecture/workspace-lifecycle.md)
- [jj shared Git store](jj-shared-git-store.md)
- [Takeoff, landing and the linked worktree](takeoff-landing-jj-git-worktrees.md)
- [Project workspace rules](../../../pkg/hades/src/project/workspace/AGENTS.md)
