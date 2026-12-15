---
title: Build Management
type: architecture
updated: 2027-01-06
references:
  - pkg/hades/src/workshop/types.rs
  - pkg/hades/src/workshop/builds.rs
  - pkg/hades/src/ticket/messages.rs
  - pkg/hades/src/ticket/build_grants.rs
  - pkg/hades/src/ticket/build_runs.rs
  - pkg/hades/src/ticket/build_store.rs
  - pkg/hades/src/ticket/build_remote.rs
  - pkg/hades/src/ticket/build_attribution.rs
  - pkg/hades/src/ticket/types.rs
  - pkg/hades/src/project/build_remote.rs
  - pkg/migrations/0108_build_runs.sql
  - pkg/hermes/src/store/builds.rs
  - pkg/zeus/src/chat/builds_rail.rs
  - pkg/zeus/src/workshop/mod.rs
  - pkg/zeus/src/workshop/builds_room.rs
  - pkg/content/skills/build-import/SKILL.md
  - pkg/hades/src/utils/agents.rs
---

# Build Management

A **build** is a named, ordered list of shell steps stored as a Workshop work item. A run executes those steps directly in a workspace. A build is not a Flow, node, ticket phase or gate. Authored `ShellNode`s stay plain: they copy steps and never reference a build.

## Model

| Piece | Where | Notes |
|---|---|---|
| Payload | `RoomPayload::Build(BuildPayload)` | `{ payloadVersion, name, steps }` |
| Step | `BuildStep` | `interpreter` (default `sh`), `command`, optional `cwd` (absolute or workspace-relative), optional `timeout_secs`. |
| Availability | `list_project_builds` | The builds linked to the project, at the revision last applied to it. |
| Grant | `ticket_build_grants` | `(project, set work item, phase flow id, build work item)`. |
| Run row | `ticket_build_runs` | Machine, workspace identity, build, state, exit code, failure category, timestamps. No output. |
| Logs | files | `<log dir>/<run id>.stdout` and `.stderr`. See [Logs](#logs-and-the-live-feed). |

A build has no scope: it is linked to any number of projects like other Workshop work. Migration `0109_builds_without_scope.sql` turned each formerly project-scoped build into a link to that project. Migration `0108_build_runs.sql` adds the grant and run tables and `projects.build_log_dir`. The partial unique index `ticket_build_running_claim` on `(machine_id, workspace_identity, build_work_item_id) WHERE state = 'running'` is the dedup claim.

## Who may run a build

| Path | Entry | Gate |
|---|---|---|
| Manual, desktop or mobile Builds | `RunBuildAsUser` (`#[privileged]`) | User only. No grant. |
| Agent, in a phase | `runBuild { buildId, answers? }` (public mutation) | Stored grant for the caller's exact phase and build, checked live. |
| Executor agent, delegated stage | `AuthorizeRemoteBuild` (`#[privileged]`, internal) | Grant check on the delegated stage's current child. |

The agent path takes no ticket or workspace. The ticket is resolved from the caller's verified identity.

### Waiting for a result

`awaitBuildResult { run_id }` is the agents' only read of a run; `ListBuildRuns` and `ReadBuildRun` stay user-only. Ticket's forwarder resolves the caller to its local phase, as `runBuild` does, and a run belonging to another ticket or phase answers `NotFound`. The wait runs off the mailbox: it answers as soon as the run is terminal, or after 150 seconds with state `running` so the call stays under the shortest provider tool-call limit, and the agent calls again. `build_store::finish` and orphan reconciliation wake waiters through `RUN_FINISHED`; nothing polls. The answer carries state, exit code, failure category and the two log paths from `build_log_paths`, never log content. Runs on a delegated stage's executor record no ticket, so their agents cannot await them yet.

### Grant rules (`build_grants.rs`)

`grant_for` allows a run only when all hold:

1. The phase's `ChildSource` is `Pinned` with provenance. Just do it and bare ad hoc phases are denied (`NotPinned`).
2. The phase's set is currently linked to the project (`SetNotLinked`). Unlinking a set suspends its grants.
3. The set has exactly one phase with that flow id (`AmbiguousPhase`, `PhaseNotInSet`).
4. The build is in the project's availability list (`BuildUnavailable`).
5. A `ticket_build_grants` row exists for the exact combination (`NoGrant`).

Grants are per phase; one phase's grant never covers another phase of the same set. Grants do not pin a revision: runs use the build's current linked revision, so editing steps needs no new approval. `SetBuildGrant` runs the same availability check; `ClearBuildGrant` and `ListBuildGrants` are the other grant operations.

## Direct run (`build_runs.rs`)

Before the claim, `prepare_build_run` checks:

1. The ticket is active and its current stage is `Running` and a `Stage` (`BuildNoRunContext` otherwise).
2. The stage is not placed remotely (`BuildPhaseRemote`).
3. For an agent caller, the grant and phase identity (flow id, execution id, child source) match (`BuildPhaseChanged`).
4. The workspace resolves: a user-workspace stage uses the project's local root; any other stage uses the stage execution's workspace via `ReadWorkLocation`. Failure is `BuildWorkspaceUnreachable`.

The run row is then claimed. An active run already holding the same `(machine, workspace, build)` is returned instead.

After the claim, and before any step spawns, the phase identity, workspace, grant and availability are checked again. A failed re-check records a terminal failure on the run: `UnreachableWorkspace` when the error is `BuildWorkspaceUnreachable`, otherwise `PhaseChanged` (`build_runs.rs:371–375`).

Steps run in order through `run_shell`. An unset `cwd` uses the workspace root; relative paths stay inside that workspace, and absolute paths must exist on the executing machine. An unset `timeout_secs` means 600 seconds. The first failing step stops the run. Stdout and stderr stay in the configured build log location, regardless of step `cwd`.

## Logs and the live feed

The log folder is resolved from the project's `build_log_dir` at each read by `build_log_paths` (`ticket/types.rs:203`):

| Setting | Folder | Lifetime |
|---|---|---|
| empty or unset | `<workspace>/.tmp/build` (`DEFAULT_BUILD_LOG_DIR`) | Removed with an ephemeral workspace. |
| relative path | `<workspace>/<path>` | Removed only if inside an ephemeral workspace being removed; otherwise no build-log cleanup. `..` is not rejected. |
| absolute path | used as given (`Path::join` replaces the base) | Removed only if inside an ephemeral workspace being removed; otherwise no build-log cleanup. May lie inside the workspace. |

Changing the setting changes where later reads look, so older logs can detach from their runs.

**Not the execution parent.** The default `.tmp/build` folder sits under the run's workspace. For an execution stage that workspace is `<parent>/<execution_id>`, so its logs are removed with that directory during cleanup. The managed parent (`execution_workspace.parent`, default `<data>/flows/executions`) only chooses where new execution directories are created. It takes effect at the next startup and does not move existing logs. Rules: [takeoff, landing and worktrees](../concepts/takeoff-landing-jj-git-worktrees.md#managed-execution-parent).

Hermes (`pkg/hermes/src/store/builds.rs`) owns the feed. `build_run` returns `Finished { run, logs }`, with logs read once and held, or `Running { run, logs }`, a `watch::Receiver` that ends when the run changes. Each stream keeps the last 256 KiB (`LOG_LIMIT`).

A watcher per run watches the log folder and reacts only to Create, Modify and Remove events on its two files. It exits when the last receiver drops. After a watcher failure, retries use a one-second interval (`WATCH_RETRY`). If construction fails, the stream ends and the rail may restart it at once.

## Remote executor

Controller-side, `AuthorizeRemoteBuild` (`ticket/build_remote.rs`) resolves the current ticket from the delegation and execution ids, then checks the grant for that stage's child.

The Project remote path (`project/build_remote.rs:87–178`) runs in two steps:

- **Executor side** (`RequestBuildAuthorization`): checks that the delegation's executor is this machine, that the execution id matches, and that the phase is `Running`. It asks the controller's `authorizeBuildRun` for the build name and steps only, validates them, then adds the workspace and the project's `build_log_dir` locally.
- **Controller side** (`AuthorizeBuildRun`): checks that the requester is the delegation's assigned executor, the execution id, and that the phase is `Running`. It then calls `authorizeRemoteBuild` in the ticket domain.

The executor claims `(machine, workspace, build)` in `ExecutorRunBuild`; a duplicate returns the existing run. The controller has no UI, result row or log read for executor runs, and there is no remote manual run and no remote rail.

## Agent attribution (`ticket/build_attribution.rs`)

The caller's identity is resolved through the identity service before the generated handler runs; correlation work runs off the Ticket actor.

- Interactive callers must match the ticket's running stage.
- AgentNode callers are matched by scanning at most `AGENT_CORRELATION_CAP` (32) running stages for a running `AgentNode` execution. Zero or several matches deny.

The grant and phase checks in the run path run after attribution.

## Workshop and skill

- `saveBuild` is a public operation: the Builds lens and agents (Sonya and the Machines researcher set builds up for the user) save through the same call. The Build room also takes agent suggestions, trials, patches and Bill evidence like every other room. Agents never set build grants.
- The Builds lens (`pkg/zeus/src/workshop/builds_room.rs`) sits immediately before Machines in the tab list (`mod.rs`). It is not behind a room Bill.
- `build-import` (`pkg/hades/src/utils/agents.rs`) translates a user-named GitHub workflow into an editable step list. It executes nothing and reports Actions-only semantics (`uses:`, runners, matrices, secrets, `if:`, `needs`) as dropped.
- Copying steps into a `ShellNode` goes through `proposeStageDraft` (ready: false) and `saveStageSet`. The node holds no build reference.

## Usage

Save a build in Workshop → Builds and link it to the project. Run it from a running phase. To give that phase's agents access, grant the build in Project → Manage → Build access.

Use an unquoted placeholder in a Bourne-shell command where a value belongs:

```sh
VERSION={{ What version to prep for release? }} make prep_release
```

Run asks once for each distinct question, in command order. Agents read `myWork.builds[].questions` and pass an `answers` map keyed by those exact labels. Missing answers reject the run. Yach passes answers to the shell as values; the called command controls how it interprets them.

## Limits and known gaps

- A run uses only the current running phase's workspace. No fallback, no other phase, no gate effect.
- Relative working directories are confined; an explicit absolute working directory can be outside the workspace. Child processes are not sandboxed and inherit the host environment.
- Interrupted runs are not resumed, retried or rerun. No step streaming into the database, GitHub Actions parity, runtime YAML parsing, or new Flow node, gate, phase or Bill.
- Output written before the watcher starts appears on the next write or at finish. Watcher construction failure is not throttled; cross-ticket live display is not promised.

Related: [Ticket domain](ticket-domain.md), [Workshop domain](workshop-domain.md), [Ticket–Flow integration](ticket-flow-integration.md).
