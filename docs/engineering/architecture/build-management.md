---
title: Build Management
type: architecture
updated: 2026-12-22
references:
  - pkg/hades/src/ticket/build_runs.rs
  - pkg/hades/src/ticket/build_grants.rs
  - pkg/hades/src/ticket/build_remote.rs
  - pkg/hades/src/ticket/build_store.rs
  - pkg/hades/src/ticket/build_attribution.rs
  - pkg/hades/src/ticket/build_targeting.rs
  - pkg/hades/src/ticket/placement.rs
  - pkg/hades/src/ticket/types.rs
  - pkg/hades/src/project/build_remote.rs
  - pkg/hades/src/project/remote_build/owner.rs
  - pkg/hades/src/project/remote_build/executor.rs
  - pkg/hades/src/project/remote_build/journal.rs
  - pkg/hades/src/project/remote_build/capture.rs
  - pkg/hades/src/project/remote_build/receiver.rs
  - pkg/hades/src/project/remote_build/admission.rs
  - pkg/hades/src/project/remote_build/recovery.rs
  - pkg/hermes/src/store/builds.rs
  - pkg/zeus/src/chat/builds_rail.rs
  - pkg/zeus/src/components/build_target_chooser.rs
  - pkg/zeus/src/settings/pages/flow.rs
  - pkg/uranus/src/chat_builds.rs
  - pkg/migrations/0142_remote_builds.sql
  - pkg/content/skills/build-import/SKILL.md
---

# Build Management

A **build** is a named, ordered list of shell steps stored as a Workshop work item. A run executes those steps in a workspace. A build is not a Flow, node, ticket phase or gate. `ShellNode`s copy steps and never reference a build.

## Model

| Piece | Where | Notes |
|---|---|---|
| Payload | `RoomPayload::Build(BuildPayload)` | `{ payloadVersion, name, steps }` |
| Step | `BuildStep` | `interpreter` (default `sh`), `command`, optional `cwd` (relative confined, explicit absolute allowed; `..` rejected), optional `timeout_secs` (default 600). No sandbox. |
| Grant | `ticket_build_grants` | `(project, set work item, phase flow id, build work item)`. |
| Run row | `ticket_build_runs` | Machine, workspace identity, build, state, exit code, failure category, timestamps, dispatch role, remote phase, log destination, output completeness, omissions. No output. |
| Defaults | `ticket_build_defaults` | Build-wide (project_id NULL) and per-project target defaults, separate from revisions. |
| Allowlist | `ticket_build_allowed_machines` | Per-project agent allowlist for remote targets. |

Migrations `0108_build_runs.sql` (grant and run tables, `projects.build_log_dir`), `0109_builds_without_scope.sql` (builds are linked, not scoped), and `0142_remote_builds.sql` (source_machine_id, dispatch_role, remote_phase, log_destination, output_complete, omissions, answers, claim_machine_id; `ticket_build_source_claim` index includes running OR `outcome_unknown`; `remote_build_journal` and `remote_build_ledger`) established the schema.

## Who may run a build

| Path | Entry | Gate |
|---|---|---|
| Manual, desktop or mobile Builds | `RunBuildAsUser` (`#[privileged]`) | User only. No grant. |
| Agent, in a phase | `runBuild { buildId, answers?, target? }` (public mutation) | Stored grant for the caller's exact phase and build, checked live. Agent targets also require the project's allowlist. |
| Executor agent, delegated stage | `AuthorizeRemoteBuild` (`#[privileged]`, internal) | Grant check on the delegated stage's current child. |

The agent path takes no ticket or workspace; the ticket is resolved from the caller's verified identity.

### Placement and target resolution

`prepare_build_run` checks `placement::read_placement` before the claim. A placed stage enters the delegated path; an unplaced stage runs on the controller. A user-workspace stage (regardless of placement) with an explicit remote target: `gate_workspace` refuses with `BuildRemoteUserWorkspace` and forces Local for other choices (Default, Legacy).

Precedence for explicit Local/Machine: explicit `BuildChoice` wins. Default/Legacy read saved configuration: project default → build-wide default → Local. A target naming the SOURCE normalizes to Local. Legacy resolution still remote fails `BuildClientUnsupported`.

UI: Project → Manage → Build access for per-project defaults and agent allowlist. Workshop Builds detail header for Build-wide default. The desktop chooser removes the stage's source machine from the remote list and appends the local machine; the Hermes machine cache is `query_global(GlobalUnit::Machine, "build-targets", …)`.

## Waiting for a result

`awaitBuildResult { run_id }` is the agents' only read of a run; `ListBuildRuns` and `ReadBuildRun` stay user-only. The wait runs off `RUN_FINISHED`: it answers as soon as the run is terminal, or after 150 s with state `running` (under the shortest provider tool-call limit). The answer carries state, exit code, failure category and the two log paths, never log content. Supports own delegated remote Owner row by claiming session (via `SESSION_OWNS_REMOTE_RUN` query), not ordinary executor-local rows.

## Grant rules (`build_grants.rs`)

`grant_for` allows a run only when all hold:

1. Phase's `ChildSource` is `Pinned` with provenance (`NotPinned` otherwise).
2. Phase's set is currently linked to the project (`SetNotLinked`).
3. Exactly one phase with that flow id (`AmbiguousPhase`, `PhaseNotInSet`).
4. Build is in the project's availability list (`BuildUnavailable`).
5. `ticket_build_grants` row exists for the exact combination (`NoGrant`).

Grants are per phase; one phase's grant never covers another. They do not pin a revision.

## Controller, source and executor

Four journal roles in `RemoteRole`:

- **Authority** (C) — the controller where the ticket's actor runs. Holds the admission record. If C=S, the Owner Ticket row; otherwise creates a Mirror holding ticket/stage.
- **Owner** (S) — the machine owning the delegated workspace. When distinct from C, dispatches and owns an Owner journal row.
- **Executor** (X) — the machine running the steps. Its journal row uses the admitted run_id; a separate Ticket execution row uses a derived ID from `execution_id(run_id)` (blake3 hash). No Discuss session. X has no delegation to verify on a third machine.
- **Mirror** (M) — held by C when C≠S, tracking the ticket/stage.

Source from running delegation, synthetic `delegated:<execution_id>` at C. Independent live same-user authority check: C hands immutable admission to X and live confirms before staging/start. If C=X, local authority journal and confirmation.

### Delegation journal and reconciliation

Journal records are keyed by (run_id, role); not every machine holds every role. At startup, ordinary local interruption fails running Ticket rows via `build_store::reconcile_orphans`; Project-side recovery reads the journal and reconciles mirrors and owners. Start is single-use per journal row. Durable eligible pre-start proofs: owner `ClosedBeforeStart` without `start_sent_at`, executor frozen pre-start terminals (Refused, Unconfirmed, FailedBeforeStart, Abandoned). A lost reply to the authority's confirmation call is not proof of withdrawal; the authority's durable state remains the source of truth.

## Archive, spool and output

The source captures the workspace locally into `<data_dir>/remote-builds/<run_id>/spool`, then bounded offset-addressed Project peer calls upload that spool to the executor's private staging under its own remote-builds. Retained stdout/stderr at `<data_dir>/remote-build-output/<run_id>` are separate, read by recorded destination, deduped by offsets with no appends after terminal. Archive settlement records the log paths; purge consumes them.

The Hermes feed retains at most 256 KiB per stream (`LOG_LIMIT`); the files hold the full output. A finished run's logs are a held answer read once; a running run's logs are a `watch::Receiver` that ends when the run changes. Output written before the watcher starts appears on the next write or at finish. The watcher exits when the last receiver drops; a detached watcher leaves late output for the finish read. Watcher construction failure sets `watch_failed` and ends the stream; retries use a one-second interval.

`output_complete` is about logs, unrelated to capture omissions. Empty, unavailable and incomplete are distinct log states. Only the owner's terminal pull bound counts stalled reads against the expected lengths; there is no aggregate output cap.

### Capture

Capture is read-only. Linux mount capability fail-closed (`libc::RESOLVE_NO_XDEV` via `openat2`). Metadata excluded at any depth. Ignored and generated content included. Safe relative links preserved; executable bits set on files, not links. First-read retries only (3 attempts in `read_first`). No Git or checkout transfer, no artifact copyback.

## Agent attribution (`build_attribution.rs`)

The caller's identity is resolved through the identity service before the generated handler runs. Interactive callers must match the ticket's running stage. AgentNode callers are matched by scanning at most 32 running stages for a running `AgentNode` execution; zero or several matches deny.

## Desktop and mobile surfaces

- **Chat builds rail** (`builds_rail.rs`): project builds with Run; ticket runs newest first. Output from Hermes feed (`store.build_run`), not a local watcher.
- **Target chooser** (`build_target_chooser.rs`): Default, Local, then machines. The source machine filter is consumer behavior applied by each caller.
- **Settings → Flow** (`settings/pages/flow.rs`): per-project build log directory. Source-relative path or empty for default.
- **Mobile builds** (`chat_builds.rs`): retained option model updated with `set_vec`. Fallback only for `TargetUnavailable`, `TransferFailed`, `PreparationFailed`. The Hermes pipe exposes run row status and the build-output feed separately; a legacy client's remote default refusal surfaces generically through the pipe, with the underlying Ticket error `BuildClientUnsupported`.

## Usage

Save a build in Workshop → Builds and link it to the project. Run it from a running phase. To give that phase's agents access, grant the build in Project → Manage → Build access.

```sh
VERSION={{ What version to prep for release? }} make prep_release
```

Run asks once for each distinct question, in command order. Agents read `myWork.builds[].questions` and pass an `answers` map keyed by those exact labels.

### Local run from a delegated stage

A stage placed on another machine can still run locally on the source. User selects Local → `BuildChoice::Local` → `BuildTarget::Local`. `prepare_delegated_build` sets `target_machine` to the source, `workspace_identity` to `delegated:<execution_id>`. C claims a Mirror Ticket row with `machine_id` = S, `source_machine_id` = S. On S, the Owner journal advances through pre-start to `prepare_remote_execution` with the admitted run_id; S claims an ordinary ticketless execution row with `machine_id` = S and `source_machine_id` = None.

Choosing C as target when S≠C stages the workspace from S to C. C holds the Mirror Ticket row (`machine_id` = C, `source_machine_id` = S) and, as executor, records its own executor journal and calls `prepare_remote_execution` with the derived execution id. If C=S there is no delegation; the choice normalizes to ordinary Local.

## Fallback

Fallback is distinct and origin-bound, based on the recorded failed category (`TargetUnavailable`, `TransferFailed`, `PreparationFailed`). Missing acceptance is not proof; an uncertain claim blocks. Handoff errors remain Pending, not `TargetUnavailable`.

## Limits and known gaps

- A run uses only the current running phase's workspace, with no gate effect. Relative `cwd` is confined; an explicit absolute path can escape the workspace. There is no child-process sandbox.
- Interrupted runs are not resumed, retried or rerun. There is no step streaming into the database, no GitHub Actions parity, no runtime YAML parsing, no new Flow node or gate or phase or Bill, no Git or checkpoint or harness or artifact integration.
- Source pre-start spools can remain indefinitely; there is no supported purge for orphan source spools. Terminal reporting and owner retry both require the running delegation to still be reachable.
- Stale mirror Staging and owner Executing states can persist until the owner observes the executor's terminal result. Late pre-start failure categories can disagree between the executor's journal and the owner's recorded cause.
- An AlreadyFinished cancel reply waits for the owner's second read to reconcile; a missing reply leaves the claim potentially unresolved. Recovery can relaunch terminal reporters after their finite per-launch retry budgets; a detached outcome watcher can survive backend stop and deliver late output.
- An inconclusive StartAttempted journal row may wait for the hourly executor sweep. A concurrent duplicate claim can deny a same-session caller until the owner row exists. Only a case-insensitive receiver can merge case-colliding directory entries.
- The Hermes Machine cache can be stale between broadcasts; the chooser refreshes on machine notifications.

## Related

Related: [Ticket domain](ticket-domain.md), [Workshop domain](workshop-domain.md), [Ticket–Flow integration](ticket-flow-integration.md).

## Mobile build editor

`pkg/uranus/src/workshop_builds.rs` holds the mobile build editor as a retained draft (`WorkshopBuilds` struct). The editor retains unsaved changes until an explicit Save; Save sends the whole `BuildPayload` (name + steps), not just the revision. A `dirty` flag tracks local edits but does not gate Save — the host always receives the full current payload.

**Projects · N** (the project assignment flyup) requires a saved, clean draft: `can_assign()` returns true only when `id.is_some() && revision.is_some() && !dirty`. Link carries the revision (`LinkBuild { revision }`); unlink does not (`UnlinkBuild`). Rename is draft-only until Save commits the new name to the host.

The editor requires `HostFeatures.builds` before sending any build operation; a host that doesn't advertise builds returns `CallError::Unsupported`.
