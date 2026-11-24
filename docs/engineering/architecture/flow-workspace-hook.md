---
title: Flow Workspace Hook
description: Aves Flow's opt-in application workspace hook and Yach's takeoff, checkpoint, restore, landing, and artifact-release behavior.
type: architecture
updated: 2026-11-20
references:
  - ../aves/crates/aves/src/flow/hook.rs
  - ../aves/crates/aves/src/flow/types.rs
  - ../aves/crates/aves/src/flow/actor.rs
  - ../aves/crates/aves/src/flow/checkpoints.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/workspace/hook_landing.rs
  - pkg/hades/src/project/workspace/hook_release.rs
  - pkg/hades/src/project/workspace/git_link.rs
  - pkg/hades/src/project/workspace/hook/tests.rs
  - pkg/hades/src/app.rs
  - docs/engineering/architecture/workspace-lifecycle.md
---

 Aves Flow exposes an opt-in `FlowAppWorkspaceHook` trait through `FlowBootOptions.app_workspace_hook`. Yach's implementation, `YachWorkspaceHook` in `pkg/hades/src/project/workspace/hook.rs`, answers those calls. With no hook set, Flow's behaviour is unchanged.

## Steps and Yach's answers

| Step | When Flow calls | Yach's answer |
|---|---|---|
| `takeoff` | After workspace preparation, before the execution document and first tick. | Loads the workspace intent, resolves project or recorded root, records the root assembly, runs `takeoff_jj` to seed the jj working copy. A fresh takeoff also registers the linked Git worktree and builds its index. |
| `checkpoint` | At start and at every transition. Returns `FlowAppCheckpoint`. | If there is no intent, returns `Flow`. Otherwise runs `checkpoint_jj`, writes the change and commit ids to `workspace_checkpoints`, returns `App` so Flow captures none of its own. |
| `restore` | At restart, after Flow re-materializes its fresh inputs. | Reloads the root and last checkpoint, re-runs `takeoff_jj` against the saved commit so the working copy matches the app-owned snapshot. |
| `landing` | After the durable terminal snapshot, before terminal history, for every outcome. | On abort, discards the workspace and writes the job record with `work: None`; otherwise archives the landing and writes the record with the full `WorkIdentity`. |
| `release_artifacts` | At retention cleanup. | Deletes the job record, the checkpoint row, releases root records, and removes `<config_dir>/work/<execution_id>`. Deregisters the linked worktree when a root record exists. Idempotent. |

## Context types

- `FlowAppHookContext` carries `execution_id`, `flow_id`, `definition_revision`, `execution_root`, `invocation_kind`. Every step receives it.
- `FlowAppLandingContext` adds `status: FlowExecutionStatus` and `correlations: Vec<LifecycleCorrelation>` for `landing`.

## Failure semantics

- **takeoff** failure discards the unlinked execution and fails Start with `FlowError::AppWorkspaceTakeoff`.
- **checkpoint** failure surfaces as `FlowError::AppWorkspaceCheckpoint` at the caller (start or tick).
- **restore** failure surfaces as `FlowError::AppWorkspaceRestore` and stops recovery for that execution.
- **landing** failure is logged and does not block terminalization; `land_execution_best_effort` runs after the durable terminal snapshot.
- **release_artifacts** failure returns `FlowError::AppWorkspaceCleanup`, keeps the cleanup anchor for retry, and does not suppress the new run's terminal broadcasts. Flow then runs `landing` → `release_artifacts` → directory delete in sequence at retention cleanup.

## Restore and the trigger document

For an app-owned execution (one whose saved snapshot has `workspace_checkpoint.is_none()` because Yach answered `App` at its last checkpoint), Flow rewrites `workflow/trigger.json` from the saved pulse before calling `restore`, so the hook can rebuild the working copy without re-running takeoff.

## Deadlock avoidance

`YachWorkspaceHook` touches only Yach's own database and filesystem areas and never dispatches bus requests. Flow's actor is never re-entered through the hook. See [workspace lifecycle](workspace-lifecycle.md) for the jj-level contract.

## File split

`hook.rs` holds the `FlowAppWorkspaceHook` implementation and the takeoff, checkpoint and restore paths, including the fresh-takeoff destination guard. Landing lives in `hook_landing.rs` (evidence, decision, disposition and the ceremony). Release lives in `hook_release.rs`, which also holds the cleanup that discard shares. Tests for `hook.rs` are in `hook/tests.rs`. The peer files sit directly under `workspace/`.

## Boundary

Workspace and work-tracking machinery — jj landing, Parquet job records, root records, intents — lives in Yach. Aves owns the hook trait, the call sites, and Flow's default behaviour when no hook is set. Corv internals are not changed.
