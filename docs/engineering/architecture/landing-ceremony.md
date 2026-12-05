---
title: Landing Ceremony
type: architecture
updated: 2026-12-05
references:
- pkg/hades/src/project/workspace/hook.rs
- pkg/hades/src/project/workspace/git_link.rs
- pkg/hades/src/project/workspace/task_capture.rs
- pkg/hades/src/project/workspace/task_attribution.rs
- pkg/hades/src/tasks/capture_ingress.rs
- pkg/migrations/0128_task_captures.sql
- pkg/hades/src/project/workspace/hook_landing.rs
- pkg/hades/src/project/workspace/hook_release.rs
- pkg/hades/src/project/workspace/landing.rs
- pkg/hades/src/project/workspace/landing_worker.rs
- pkg/hades/src/project/workspace/merge_back.rs
- pkg/hades/src/project/workspace/record.rs
- pkg/hades/src/project/workspace/publish.rs
- pkg/hades/src/project/workspace/recipient.rs
- pkg/hades/src/project/workspace/retention.rs
- pkg/hades/src/project/workspace/setup.rs
- pkg/hades/src/project/records.rs
- pkg/hades/src/project/remote_records.rs
- pkg/hades/src/project/stage_review.rs
- pkg/hades/src/ticket/engine.rs
- pkg/hades/src/ticket/settle.rs
- pkg/hades/src/ticket/review.rs
- pkg/hades/src/ticket/commit_message.rs
- pkg/hades/src/ticket/merge_back_compose.rs
- pkg/hades/src/ticket/merge_back_terminal.rs
- pkg/hades/src/ticket/queries/mod.rs
- pkg/zeus/src/ticket/flows_tab.rs
- pkg/zeus/src/settings/pages/flow.rs
- pkg/hades/src/utils/config.rs
- pkg/migrations/0042_ticket_landing_disposition.sql
- pkg/migrations/0043_execution_landing.sql
- pkg/migrations/0047_landing_record_freeze.sql
- pkg/migrations/0049_landing_record_association.sql
- pkg/migrations/0050_project_schema_history.sql
- pkg/migrations/0053_record_recipients.sql
- pkg/migrations/0122_merge_back.sql
- pkg/migrations/0123_project_commit_instructions.sql
---
Landing turns a terminal Flow execution into a durable Project result. Terminal evidence alone is not landing, and a completed Parquet write is not a completed ceremony.

## Gate, disposition, landing and return

| Step | Owned by | What it does |
|---|---|---|
| Gate | Gate domain (opening and decisions); Ticket reads it | Opens when the user opens it or a quorum votes yes. A "no" vote is a recorded decision, not a disposition, and never discards work. |
| Disposition | Ticket | Derives and freezes Accepted or Discarded from the gate and cancellation state, before asking Project to land. |
| Ordinary landing | Project ceremony | For Accepted local legacy ticket-stage work, creates the create-only `yach/<ticket>/<stage>` ref. A Git-first stage commits its wrap-up on its generated phase branch instead. |
| Optional merge-back | Ticket and Project | After a landed phase configured to return, returns the commit to the chosen branch. An eligible Git-first stage gets one direct Git merge first. Otherwise, or after a confirmed conflict, the user-configured recovery runs. It adds no gate. See the [merge-back guide](../guides/merge-back.md). |

Prepared commit messages affect only the snapshot message of an opted-in landing. They do not open, close or alter the gate. A participant whose message is not ready keeps its Accepted landing handoff pending; it does not fall back to the mechanical message.

## Decision and ownership

The Aves `landing(FlowAppLandingContext)` hook records first terminal status and correlations, checks repeated evidence for consistency, and begins the landing row; it does not itself archive or write a record. It also hands off ungated decisions and delegated terminal results. With no workspace intent it does nothing. A gate-review intent, a reviewer working in a borrowed root, is skipped entirely: it is not a landing of the stage's own work.

For a ticket stage, Ticket evaluates the gate and freezes the disposition before asking Project to land. An **open gate** means Accepted even when the Flow was Aborted; a **canceled** stage means Discarded. A "no" vote never discards work; the stage stays open for reconciliation. A ticket publication and a project task are ungated: Succeeded means Accepted, other terminal outcomes Discarded. Ticket waits for its landing handoff to succeed before advancing. Project serializes landing requests in an off-actor worker; failed handoffs remain retryable.

Before the ceremony disposes the workspace, Ticket quiesces the stage's writers: reviewer flows are stopped, pending Sonya reconciliation briefs are removed, reviewer attempt rows are closed, and commit-message preparation is fenced so later readiness writes are refused. A preparation that starts after the fence receives an abort request. That request is not proof that every process has stopped before the snapshot.

## Durable ordering

`job_records`, keyed by execution, holds the phase, first-wins decision, frozen identity and inputs, publication descriptor, and result. A conflicting decision is refused. The current local path runs in this order:

1. Freeze capture: ticket association, ticket shape, resolved scripts, schema revision and schemas, and values. A missing capture has an explicit reason; a ticket stage cannot proceed without it.
2. For Accepted, freeze the work identity and archive the workspace. On the Git-first path (below), the identity is the branch tip after at most one wrap-up commit. On the legacy path, with captures, a new ordinary phase commit takes its tree from the closed capture head; without them, a whole-workspace snapshot is taken (see [Task capture landing](#task-capture-landing)). Its message is chosen as described in [Prepared commit messages](#prepared-commit-messages). If the backing repository has lost the workspace's commits, the workspace folder and its worktree registration are removed at once, and later attempts report the same permanent loss. Then the project's `landing` setup commands run ([workspace setup](../concepts/workspace-setup.md)); their failures are only logged, and they run after the capture, so they cannot change what lands. Freeze the job record and atomically write Parquet version 6, including the captured facts. Discarded records have `work: None`.
3. Machine encrypts the record for the producer's own identity. A verified create-only prepared sidecar preserves ciphertext and envelopes across retries; ciphertext is imported under stable tag `yach-record-<execution-id>`, and its descriptor is frozen. Authorized delegated controllers can receive additional wraps without changing the ciphertext.
4. Accepted local ticket-stage work on the legacy path creates the `yach/<ticket>/<stage>` ref create-only, then retains the closed head when one exists and always upserts the stage's task-capture association. A Git-first root has no `commit_back` step: Project verifies that its generated phase branch names the landed commit, and the wrap-up commit is that commit. An occupied ref is not overwritten. Other accepted owners use the applicable commit-back path; transfer-store sessions skip the local ref. Discard instead deregisters the linked worktree, removes the execution workspace and deletes the checkpoint.
5. Freeze `ProjectLanding`, mark the ceremony `done`, then broadcast `ProjectChanged` when a project is associated. Only `done` reads as Landed.

For a stage that ran on another machine, the ceremony runs on the **controller**: the returned execution's terminal evidence was validated and its result imported as objects before the landing began, so the archive and the record describe the controller's copy of the work under the original stage execution, never a fabricated local snapshot and never the executor's older result. Prepared commit messages and merge-back follow the same controller-side path.

There is no chain submission on this path; the migration's `chain_submitted` phase name is not evidence of one.

## Git-first landing

For a root that carries a phase branch (see [takeoff, landing and the linked worktree](../concepts/takeoff-landing-jj-git-worktrees.md#git-first-takeoff-generated-phase-branch)):

- **Wrap-up commit.** Project reads the branch in the agent worktree and checks that it is the HEAD. A dirty worktree gets one commit on top of the branch tip, containing changes inside the recorded scope and excluding paths marked skip-worktree. Earlier agent commits stay. A clean worktree keeps the tip, and no empty commit is made.
- **Message precedence.** The landing override, then the message from the workbook-marked entry, then `<ticket title> | <phase name>`. A marked entry is rendered mechanically through the Saved Response resolver and used only when its text is non-blank. Otherwise the mechanical message applies.
- **Identity.** The result is `JjLanding::Git { commit_id }`, stored in the landing row with a Git-only encoding. Legacy rows decode as the jj variant. Checkpoints, commit-back provenance and capture association keep their existing change-id logic.
- **Accepted landing** verifies the branch names the frozen tip before the ceremony completes.

## Task capture landing

Captures are internal jj commits. They never enter normal Git history. The landing reads only the execution's close and association rows, not task progress.

- **Close first.** Before any commit is built, the execution's close row is written first-wins (`task_capture_closes`). Its head is the last successful capture, or NULL for a closed execution with no captures. A restart reuses the recorded row. Captures queued after the close are discarded.
- **One phase commit.** Git-first roots do not build this commit; their branch tip is the landed commit. On the legacy path, with a head, the landed commit's tree is the head's tree and its parent is the takeoff base. Its message is today's selection. Edits outside the captured files are not landed. With a NULL head, today's whole-workspace checkpoint runs unchanged.
- **Delegated.** The executor closes its own execution and freezes the result with `task_capture` (ticket, stage, head). The controller checks that the head equals the result commit, closes its copy the same way, and builds from the imported head with the delegation's base. A capture still in flight at publication is excluded.
- **Attribution.** The recorded capture head identifies existing jj capture commits. Missing capture history leaves lines unattributed. See [Workspace commit-back](workspace-commit-back.md#task-attribution).
- **Association.** Every accepted local ticket-stage landing that freezes a stage ref upserts `task_capture_associations` for its (ticket, stage), captures or not: execution, landed commit, optional head, base. Released landed-file reads and blame require a head. A zero-capture association cannot serve either.

## Prepared commit messages

- **Participation.** A managed landing participates when its project has commit instructions (`projects.commit_instructions`, migration 0123, set from the project's Manage tab). Otherwise the snapshot keeps the mechanical message `<ticket title> | <phase name>` from `hook.rs::commit_message`.
- **Preparation.** From terminal evidence, Ticket admits one borrowed-root agent flow (`commit_message.rs::admit_preparation`). It borrows the stage's own execution root through the review-borrow path, so the agent diffs the takeoff parent against the working copy with its own tools and follows the project instructions. The agent records the message through a session-attributed guarded write.
- **Readiness.** `ticket_commit_messages` holds one row per (ticket, stage, execution) in state `preparing`, `ready` or `failed`. A failed preparation is re-dispatched; it never selects the mechanical message for a participant.
- **Catch-up.** The accepted path admits a preparation only when none is in flight. It is not the trigger.
- **Precedence.** At the snapshot the approved edit (`ticket_approval_records.edited_commit_message`) wins over the ready message. With no ready message the landing handoff stays pending and retries.
- **Fence.** Quiesce fences the stage's preparation. Later readiness writes are refused, and cancelling closes admission.

## Optional merge-back

- **Start.** Only after an Accepted landing has succeeded, for a stage whose merge-back is enabled and whose workspace is an agent workspace. User-folder phases never have one.
- **Eligible executions (Git-first).** After the execution's release has completed, Ticket first tries a direct Git merge of the generated branch into the destination. The merge may fast-forward. Only a confirmed conflict (merge aborted, HEAD restored) falls through to recovery. An unsafe direct merge refuses instead. Full behaviour is in the [merge-back guide](../guides/merge-back.md#direct-merge-first-eligible-executions).
- **Legacy attempts.** Legacy attempts keep their checkout and recovery details unchanged. Attempt, terminal, refusal and fence handling below apply to both paths. After a confirmed conflict, recovery runs the same flow in the same location on both paths.
- **Attempt.** Ticket reserves an attempt in `ticket_merge_back` (migration 0122). Project then prepares the merge location and records it on the attempt before the Flow runs. Legacy attempts use the user's checkout on the phase branch, with no new worktree. Eligible attempts use the primary checkout when it holds the destination and is safe. If it holds the destination and is unsafe, the attempt refuses. A Yach-managed linked worktree is used only when another branch or a detached HEAD is checked out there (see the [merge-back guide](../guides/merge-back.md)). Ticket then composes an ordinary Flow: `Selector[Shell, Sequence[AlwaysSucceed[Agent], Selector[Shell, session]]]`. The shell nodes run the user's command.
- **Terminal.** Terminal evidence routes by the exact recorded flow and execution, independent of the current stage. A zero-exit shell ends its branch of the Flow; it is not verified success. Success is verified before anything is written: the result file must name the live attempt, the commit must exist, and it must equal the destination's current tip. Only then does Ticket record the verified commit. Project then deletes the phase ref if its OID still matches the one recorded at attempt launch, and releases the worktree. If the OID moved, the phase ref stays and the worktree is still released.
- **Refusal.** Any verification miss keeps the worktree, context, result file and phase ref, and records `failed-preserved` with a refusal key. Nothing retries automatically.
- **Fences.** Later phases, publication and closure wait for any unresolved merge-back, on either path. Merge-back never reopens a gate.

## Git boundary

- Project reads and writes Git in process with jj-lib and gix, with one bounded exception: the eligible merge-back path runs the user's `git` CLI (see the merge-back guide). Yach never pushes, fetches or adds remotes.
- **Ordinary landing** writes objects into the project's `.git` through jj-lib. The legacy path creates the create-only `yach/<ticket>/<stage>` ref through gix. The Git-first path creates the generated phase ref at takeoff and commits the wrap-up on it. Neither writes the project's HEAD, index, Git config or primary working tree.
- **Task attribution** creates no branches. The embedded jj view can add its own `refs/jj/keep/*` refs without touching the checkout, index or config.
- **Legacy merge-back** prepares the user's checkout on the landed phase branch through gix and creates no worktree. Its writes also include the in-process checkout itself, which can change HEAD, index and working tree. Other writes: the context JSON and result JSON in the checkout's Git admin directory; compare-and-deleting the exact phase ref during cleanup; and releasing any managed worktree left by an earlier attempt.
- Rebase, merge, the return itself and conflict handling for legacy attempts belong to the user's configured shell commands, and to the recovery agent or interactive session the user works in. Yach does not implement them.

## Retention and release

The first Discarded decision freezes its discard time and deadline using the discarded-record retention setting (`pkg/zeus/src/settings/pages/flow.rs`, default seven days in `pkg/hades/src/utils/config.rs`). Later settings changes and retries do not extend it. The worker runs expiry maintenance at startup and hourly: eligible completed discards are unpinned and local payloads and descriptor fields cleared. `landing_result_json` remains as a tombstone containing `record_ref`. Unpin makes content eligible for Machine garbage collection; it is not physical deletion.

Artifact release refuses an incomplete ceremony and validates the frozen result rather than reading a deleted Parquet file. It removes local preparation files and workspace artifacts idempotently, deregistering the linked worktree when a root exists; a delegated result must first be acknowledged by its controller. The completed landing row survives release.

Release does not wait for Flow's terminal-history pruning, which keeps the last runs per flow and so never reaches a ticket phase's one-run flow. The landing worker releases every execution whose landing is `done` while its root record remains: right after each landing, before acknowledging it, and at startup and hourly. Flow's later release of the same execution is a no-op. A later phase that starts from this landing reads the frozen landing record, so the released root is not needed.

## Reading records

Project can list and open local and authorized remote encrypted records; Machine fetches and decrypts published ciphertext, with identity, format and expiry checks. A complete version 6 capture can render an archived ticket frame read-only. Version 5 remains Raw in the project record UI; incomplete captures also fall back to Raw.

## Related

- [Merge-back guide](../guides/merge-back.md)
- [Workspace lifecycle](workspace-lifecycle.md)
- [Takeoff, landing and the linked worktree](../concepts/takeoff-landing-jj-git-worktrees.md)
- [Job records](../concepts/job-records.md)
- [Ticket domain](ticket-domain.md)
