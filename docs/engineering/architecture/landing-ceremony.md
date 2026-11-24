---
title: Landing Ceremony
type: architecture
updated: 2026-11-23
references:
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/workspace/hook_landing.rs
  - pkg/hades/src/project/workspace/hook_release.rs
  - pkg/hades/src/project/workspace/landing.rs
  - pkg/hades/src/project/workspace/record.rs
  - pkg/hades/src/project/workspace/publish.rs
  - pkg/hades/src/project/workspace/recipient.rs
  - pkg/hades/src/project/workspace/retention.rs
  - pkg/hades/src/project/workspace/setup.rs
  - pkg/hades/src/project/workspace/landing_worker.rs
  - pkg/hades/src/project/workspace/queries/retention_clear.sql
  - pkg/hades/src/project/records.rs
  - pkg/hades/src/project/remote_records.rs
  - pkg/hades/src/project/stage_review.rs
  - pkg/hades/src/ticket/engine.rs
  - pkg/hades/src/ticket/settle.rs
  - pkg/hades/src/ticket/review.rs
  - pkg/zeus/src/ticket/project_view.rs
  - pkg/zeus/src/settings.rs
  - pkg/zeus/src/config/settings/flow.rs
  - pkg/migrations/0042_ticket_landing_disposition.sql
  - pkg/migrations/0043_execution_landing.sql
  - pkg/migrations/0047_landing_record_freeze.sql
  - pkg/migrations/0049_landing_record_association.sql
  - pkg/migrations/0050_project_schema_history.sql
  - pkg/migrations/0053_record_recipients.sql
---

Landing turns a terminal Flow execution into a durable Project result. Terminal evidence alone is not landing, and a completed Parquet write is not a completed ceremony.

## Decision and ownership

The Aves `landing(FlowAppLandingContext)` hook records first terminal status and correlations, checks repeated evidence for consistency, and begins the landing row; it does not itself archive or write a record. It also hands off ungated decisions and delegated terminal results. With no workspace intent it does nothing. A gate-review intent — a reviewer working in a borrowed root — is skipped entirely: it is not a landing of the stage's own work.

For a ticket stage, Ticket evaluates the gate and freezes its disposition before asking Project to land. An **open gate** means Accepted even when the Flow was Aborted; a **canceled** stage means Discarded. A "no" vote is not a disposition and never discards work — the stage stays open for reconciliation. A ticket publication and a project task are ungated: Succeeded means Accepted, other terminal outcomes Discarded. Ticket waits for its landing handoff to succeed before advancing. Project serializes landing requests in an off-actor worker; failed handoffs remain retryable.

Before the ceremony disposes the workspace, Ticket **quiesces the writers** of the stage: reviewer flows are stopped, pending Sonya reconciliation briefs are removed, and reviewer attempt rows are closed. Only then does the workspace change hands.

## Durable ordering

`job_records`, keyed by execution, holds the phase, first-wins decision, frozen identity and inputs, publication descriptor, and result. A conflicting decision is refused. The current local path runs in this order:

1. Freeze capture: ticket association, ticket shape, resolved scripts, schema revision and schemas, and values. A missing capture has an explicit reason; a ticket stage cannot proceed without it.
2. For Accepted, snapshot and freeze the jj work identity and archive the workspace. If the snapshot finds the backing repository has lost the workspace's commits, the workspace folder and its worktree registration are removed at once, and later attempts report the same permanent loss. Then the project's `landing` setup commands run in the workspace ([workspace setup](../concepts/workspace-setup.md)); their failures are only logged, and they run after the capture, so they cannot change what lands. Freeze the job record and atomically write Parquet version 6, including the captured facts. Discarded records have `work: None`.
3. Machine encrypts the record for the producer's own identity. A verified create-only prepared sidecar preserves ciphertext and envelopes across retries; ciphertext is imported under stable tag `yach-record-<execution-id>`, and its descriptor is frozen. Authorized delegated controllers can receive additional wraps without changing the ciphertext.
4. Accepted local ticket-stage work creates the `yach/<ticket>/<stage>` ref create-only. An occupied ref is not overwritten. Other accepted owners use the applicable commit-back path; transfer-store sessions skip the local ref. Discard instead deregisters the linked worktree, removes the execution workspace and deletes the checkpoint.
5. Freeze `ProjectLanding`, mark the ceremony `done`, then broadcast `ProjectChanged` when a project is associated. Only `done` reads as Landed. The project worktree, index, HEAD and Git config are not modified by ref creation.

For a stage that ran on another machine, the ceremony runs on the **controller**: the returned execution's terminal evidence was validated and its result imported as objects before the landing began, so the archive and the record describe the controller's copy of the work under the original stage execution — never a fabricated local snapshot and never the executor's older result.

There is no chain submission on this path; the migration's `chain_submitted` phase name is not evidence of one.

## Retention and release

The first Discarded decision freezes its discard time and deadline using the Flow settings editor's independent discarded-record retention setting, default seven days. Later settings changes and retries do not extend it. The worker runs expiry maintenance at startup and hourly: eligible completed discards are unpinned and local payloads and descriptor fields cleared. `landing_result_json` remains as a tombstone containing `record_ref`. Unpin makes content eligible for Machine garbage collection; it is not physical deletion.

Artifact release refuses an incomplete ceremony and validates the frozen result rather than reading a deleted Parquet file. It removes local preparation files and workspace artifacts idempotently, deregistering the linked worktree when a root exists; a delegated result must first be acknowledged by its controller. The completed landing row survives release.

Release does not wait for Flow's terminal-history pruning, which keeps the last runs per flow and so never reaches a ticket phase's one-run flow. The landing worker releases every execution whose landing is `done` while its root record remains: right after each landing, before acknowledging it, and at startup and hourly. Flow's later release of the same execution is a no-op. A later phase that starts from this landing reads the frozen landing record, so the released root is not needed.

## Reading records

Project can list and open local and authorized remote encrypted records; Machine fetches and decrypts published ciphertext, with identity, format and expiry checks. A complete version 6 capture can render an archived ticket frame read-only. Version 5 remains Raw in the project record UI; incomplete captures also fall back to Raw.

## Related

- [Workspace lifecycle](workspace-lifecycle.md)
- [Takeoff, landing and the linked worktree](../concepts/takeoff-landing-jj-git-worktrees.md)
- [Job records](../concepts/job-records.md)
- [Ticket domain](ticket-domain.md)
