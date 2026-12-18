---
title: Ticket Domain
description: Bus domain owning the durable ordered ticket sequence, its per-run child Flow identity, stage launch, gate review dispatch, and the settle/landing chain that hands finished work to Project.
type: architecture
updated: 2026-12-18
references:
  - pkg/hades/src/ticket/domain.rs
  - pkg/hades/src/ticket/tags.rs
  - pkg/hades/src/ticket/merge_back_compose.rs
  - pkg/zeus/src/ticket/new_ticket.rs
  - pkg/zeus/src/ticket/page.rs
  - pkg/uranus/src/ticket.rs
  - pkg/hades/src/ticket/handle.rs
  - pkg/hades/src/ticket/messages.rs
  - pkg/hades/src/ticket/types.rs
  - pkg/hades/src/ticket/actor.rs
  - pkg/hades/src/ticket/launch.rs
  - pkg/hades/src/ticket/reconcile.rs
  - pkg/hades/src/ticket/completion.rs
  - pkg/hades/src/ticket/decisions.rs
  - pkg/hades/src/ticket/review.rs
  - pkg/hades/src/ticket/interactive_node.rs
  - pkg/hades/src/ticket/engine.rs
  - pkg/hades/src/ticket/settle.rs
  - pkg/hades/src/ticket/approve.rs
  - pkg/hades/src/ticket/session.rs
  - pkg/hades/src/ticket/values.rs
  - pkg/hades/src/ticket/capture.rs
  - pkg/hades/src/ticket/compose.rs
  - pkg/hades/src/ticket/shape.rs
  - pkg/hades/src/ticket/record_levels.rs
  - pkg/hades/src/ticket/read_model.rs
  - pkg/hades/src/ticket/placement.rs
  - pkg/hades/src/gate/policy.rs
  - pkg/hades/src/ticket/debate.rs
  - pkg/hades/src/ticket/debate_node.rs
  - pkg/hades/src/ticket/debate_outcome.rs
  - pkg/migrations/0141_gate_debate_bindings.sql
  - pkg/hades/src/project/stage_review.rs
  - pkg/migrations/0067_gate_quorum.sql
  - pkg/hades/src/ticket/arrangement.rs
  - pkg/migrations/0073_ticket_arrangement.sql
  - pkg/migrations/0074_ticket_work_instruction.sql
  - pkg/migrations/0075_interactive_instruction_state.sql
  - pkg/migrations/0120_interactive_initial_prompt.sql
  - pkg/migrations/0121_delegated_instruction_state.sql
  - pkg/hades/src/utils/response_template.rs
  - pkg/hades/src/project/delegation/mod.rs
  - pkg/hades/src/workshop/drafts.rs
  - pkg/hades/src/ticket/queries/claim_stage_launch.sql
  - pkg/hades/src/ticket/queries/set_stage_placement.sql
  - pkg/hades/src/ticket/queries/claim_interactive_instruction.sql
  - pkg/hades/src/ticket/queries/delegated_claim_instruction.sql
  - pkg/migrations/0086_ticket_reconciliation_briefs.sql
  - pkg/hades/src/tasks/seam.rs
  - pkg/hades/src/tasks/messages.rs
  - pkg/migrations/0094_todo_domain.sql
---

Ticket is the Yach bus domain that owns a **durable ordered sequence of stages**. Each stage is a fixed (child Flow, gate) pair with no upper stage limit; the last entry may be an ungated publication. The ticket itself is **not** an Aves Flow and carries no wrapper node kinds. Aves Flow's runtime executes every stage as a regular child Flow.

## Bus surface

`TicketDomain` targets `"ticket"`; requests are `TicketRequestPayload` → `TicketResponse`, errors `TicketError`. Outbound broadcasts: `TicketCreated`, `TicketChanged`, `SessionChanged`, `FlowCapabilitiesChanged`, `GlobalCapabilitiesChanged`.

**Public**: `CreateTicket`, `CreateJustDoIt`, `SetUpcomingStages`, `SetStagePlacement`, `RefreshStageBase`, `SetTicketOrder`, `ListTicketOrder`, `GetTicket`, `CurrentGateTarget`, `GetTicketRecord`, `ListTickets`, `ListTicketViews`, `GetTicketDetail`, `UpsertTicketValue`, `LaunchCurrentStage`, `RetryReview`, `RequestMessagingApproval`, `GetSessionDriver`.

**Privileged** (`#[serde(skip)]`, `#[privileged(reason = "...")]`): `CancelTicket` and `ApproveStage` (user-only), `CaptureTicketValues`, `CaptureLanding`, `ReadPublicationContext` (publishing verifies the actual publication execution), `RecoverMissingStage`, `ReconcileSequences` (startup), `IsJustDoItStage`, `HandOverSession` / `TakeBackSession` (user-only), `RecordJoinOutcome` / `GetJoinOutcome`, `ListProjectTicketIds`, the Flow-driven `StartInteractiveSession` / `TickInteractiveSession` / `CancelInteractiveSession` / `RecordInteractiveFailure` / `GetInteractiveSessionRoot`, and `AttachProjectCapabilities`.

`CreateTicket` **does not auto-start the first stage**; agents must dispatch `LaunchCurrentStage` explicitly.

## Sequence shape

`SequenceDefinition` is `Stage { stage: StageDefinition }` or `Publication { child: ChildSource }`. Publications have no gate and must be the final entry. A stage's gate is a **policy selection**, `GatePolicySelection::{UserOpen, Quorum { policy_id }}` — not a node kind and not a two-value rule. `ChildSource` is `Referenced { flow_id }` | `Pinned { definition, provenance }` | `Agent { config }` | `Interactive { config }` (`pkg/hades/src/ticket/types.rs`). `Pinned` is how a Workshop stage link supplies its child: `compose_child` copies the pinned definition to a fresh child FlowId at revision 1 with `automatic_enabled = false` (`pkg/hades/src/ticket/compose.rs`). See [Workshop links and adoption](../concepts/workshop-links-and-adoption.md). A publication's Workshop pin is stored in `tickets.publication_pin_json` (migration `0071_publication_pins.sql`).

`Ticket` is a plain struct with `id`, `project_id`, `title`, `state` (Active | Cancelling { request_id } | Closed), `current_stage` cursor, ordered `Vec<TicketEntry>`, and optional `work_instruction`. Each entry carries `stage_number`, `definition`, `status: EntryStatus` (Upcoming | Running | LaunchFailed | Finished { outcome } | NeverStartedDeclined | NeverStartedCancelled), optional `child_flow_id` and `execution_id`, optional `session_id` and `session_state`, optional `launch_failure`, optional `sequence_state`, optional `reopen_reason`.

The stage list is replaceable only via `SetUpcomingStages` while stages are unstarted — running and finished stages are frozen. Each entry is an `UpcomingStageEntry { origin, definition }`; `origin` keeps a stage's identity across a replacement. Duplicate, unknown and frozen origins are refused (`DuplicateStageOrigin`, `UnknownStageOrigin`, `FrozenStageOrigin`). When origins are used, `expected_revision` is required (`StageOriginRevisionRequired`), and a mismatch with the current `next_shape_revision` returns `StaleStageShape`.

`shape::replace` classifies each new entry as Noop, Preserve, Fresh or Reopen. Preserve moves a stage's task plan and tasks to its new number; Fresh attaches the new stage's task plan; a reopened stage re-pins its plan only when its definition changed. The Tasks domain owns those writes through its seam helpers, run on this transaction. There is no live Flow-graph rebase or successor orchestration. An upcoming stage of an active ticket can be placed on an admitted paired machine; absent placement means local execution. Remote placement records the project's committed base. Placement is frozen once launch is claimed, and changing it is refused during an in-flight launch.

## Who owns what

Gate owns **policy, the debate binding and its frozen roster, the user-open ledger, and the opening** with its evidence. Ticket owns everything that turns a policy into work: the launch of a quorum stage's gate debate (a Ticket-launched `GateDebate` child Flow, `ticket/debate.rs`), on-demand Tyto `PermissionNode` requests, Sonya reconciliation, quiescing, and settlement. Project owns the borrowed roots, the materialization of a returned execution, and the landing ceremony. The three never overlap: Gate never launches a flow, Ticket never writes a workspace, Project never evaluates a gate.

## Gate semantics

- A **quorum** opens only when its gate debate reaches consensus that satisfies the policy (`ticket/debate_outcome.rs` routes the terminal; Gate verifies it). The opening freezes the policy revision and the debate evidence: roster, participants, room, answer and backers. No vote ledger is consulted.
- A debate that ends without consensus, or a binding that is blocked, is `Blocked`. It does not discard work and does not close the ticket; the stage waits for reconciliation.
- A quorum's roster is frozen at debate reservation: the user's human-role seat and the role-matched debate participants. Direct user, review or agent votes on a quorum stage are refused with `QuorumVoteRefused`.
- **`UserOpen` never auto-opens** when the flow finishes: it opens only on a user approval decision matching the current execution, or a user "yes" vote for it.
- An **override** opens the gate at any time and settles the stage as overridden.
- There is **no live writer of a decline decision**. The user-facing decline command records a user "no" **vote**; a decline *decision* has no producer. Historical decline rows stay readable in the decision history and in the stage strip, but they never open, discard, or advance a stage.
- **Intentional termination is `CancelTicket` only.** A gate outcome never ends a ticket by itself; a cancelled ticket closes its current stage and marks the rest cancelled.

## Current fact and failure detection

`read_model::fact` turns the ticket and its gates into one current fact. A **blocked gate is a decision, not a failure**: the fact becomes `DecisionDue` ("approval" or "review blocked") so the user's attention is requested. It becomes a failure only with real failure evidence — a launch failure, a failed flow without a decline or override, a pending landing handoff, or a landing that is `NotLanded` **while the stored gate state is already `Open`**. Before the gate opens, a `NotLanded` landing is the expected state of unsettled work, so it must not be reported as a landing failure or mask the decision-due fact.

## Review attempts (historical per-agent path)

`dispatch_agents` returns for non-quorum stages and hands quorum stages to the gate debate adapter, and `RetryReview` refuses quorum stages (`ReviewRetryNotAllowed`). No current producer creates a per-agent reviewer for a quorum stage. The rules below are the attempt-table contract only; this document does not describe a live per-agent retry or re-add.

`ticket_review_attempts` holds one row per attempt, keyed by (ticket, stage, execution, purpose, member key) with an incrementing attempt number; at most one attempt is live per key, so attempts append history instead of replacing it.

- Identities are **unioned per member across roles**: a member present in two roles of the same policy yields one review, keyed by `GateIdentity::member_key` — `"user"`, or `"agent:"` followed by the JSON-encoded provider/name pair, decoded only by `GateIdentity::from_member_key`.
- **Removal closes an attempt only after its writer stopped**: the reviewer flow is aborted and marked quiescing first, and the row is closed only once the flow is terminal or absent.
- An **unknown start** is reconciled against the durable flow record (active, terminal, or absent) and the attempt is marked accordingly; it is never blindly started again.

## Launch and reconcile

`start_launch` in `actor.rs` inserts the ticket id into `work.launching: HashSet<TicketId>` before spawning. If the id is already present, the request replies `TicketError::LaunchBusy`. A parallel `work.reconcile_inflight` flag gates `ReconcileSequences`. Launch work runs in a `JoinSet<LaunchCompletion>`; completion drains per ticket id.

`prepare_child` (in `launch.rs`) persists the stage's unique `FlowId` in `ticket_stage_launches` via `CLAIM_STAGE_LAUNCH` + `INSERT_STAGE_LAUNCH` inside a transaction **before** composing or creating the child Flow. `dispatch_create_flow` then creates the immutable Flow definition; `attach_project_capabilities` and `save_workspace_intent` follow. If a prior `flow_id` exists (recovery path), the claim is skipped.

`ChildSource::Referenced { flow_id: source_id }` does **not** launch the source flow. `compose_child` copies the source `FlowDefinition` and re-stamps it with a **fresh** child `FlowId`, `revision = 1`, `automatic_enabled = false`. The source graph — nodes, edges, configuration — is pinned unchanged into the new child; the source flow itself is untouched.

`recover_child` lists active **and** terminal executions, dedups by `execution_id`, and returns `Active` | `Terminal` | `Absent`; more than one distinct match is `TicketError::LaunchAmbiguous`. It runs before start, again after a start reply error, and per active ticket at startup and on demand. `adopt_child` records the execution id only when `entry.execution_id` is still `None`.

## Completion, decisions, and launch failures

`completion::listen` subscribes to `YachBroadcast` independently of the actor. Only terminal snapshots (`Succeeded` / `Failed` / `Aborted`) persist via `record_snapshot`, which writes to `flow_completions` before emitting `SequenceEvent::Terminal`. A lagged broadcast triggers `reconcile_terminals` to recover missed events. `decisions::listen` turns Gate's `DecisionRecorded`, `VoteRecorded`, and `EvaluationChanged` broadcasts into `SequenceEvent::Decision`; lag becomes `SequenceEvent::Reconcile`. A terminal snapshot of a gate debate child is routed to Gate by `debate_outcome::handle`.

When Flow rejects start and reconciliation confirms no execution, the entry persists `EntryStatus::LaunchFailed` and `launch_failure: Option<LaunchFailure>`. Categories: `StartRejected`, `FlowOperation`, `Workspace`, `LandingUnavailable`, `Storage`, `InvalidStage`, `SettleExecutionMissing`. This is a ticket-local preservation of the cause — the typed `TicketError` boundary is the real shared failure surface.

## Settlement

The sequence evaluator reads the stage's durable completion, evaluates the gate, launches the gate debate for a quorum stage, and freezes a disposition:

| Disposition | Basis | Landing outcome |
|---|---|---|
| Gate open | `gate_open` | Accepted |
| Gate open by override | `override` | Accepted (stage outcome `OverrideSettled`) |
| Publication succeeded | `publication` | Accepted |
| Publication failed | `publication` | Discarded |
| Cancellation | `cancellation` | Discarded |

A **non-consensus or blocked debate produces no disposition**: the stage stays open for reconciliation. Before an Accepted or Discarded landing, Ticket **quiesces the writers** — reviewer flows are aborted and their attempts closed, pending Sonya reconciliation briefs are removed — so nothing writes into the workspace while it is disposed.

The disposition is recorded in `ticket_landing_dispositions` (`accepted` or `discarded`, with `landing_effect` `pending` or `landed`) and handed to Project's `landExecution` (or `landDelegatedStage` for a remote stage). Ticket advances or closes only after the handoff is durably `landed`; a failed or unavailable handoff stays `pending` and is retried through `SequenceEvent::LandingRetry`.

`CancelTicket` durably moves Active to Cancelling with a stable request ID; repeat requests retain it, and an in-flight launch returns `LaunchBusy`. Cancellation never advances the gate. A running child requires terminal evidence and a landed disposition before close; an existing disposition is preserved, otherwise the work is discarded. A recorded but unstarted child must be verified absent or adopted first.

Terminal is not landed. The completion listener observes **Flow execution** terminals; landing is a **Project**-owned concept (`ProjectLandingState`), mirrored by Ticket as `StageLandingState`. A stage can be terminal with no landing, landed with no work, or landed with work — opening effects wait for both terminal evidence and a usable landing.

## Delegated stages

A remote stage records the controller's original workspace intent **before** the remote dispatch, through Project's `SaveWorkspaceIntent` with `if_absent: true`; the atomic insert never replaces an existing intent, and a mismatch in project, owner, controller, or review parent is refused. A stage whose intent is missing is repaired by the same helper during reconciliation.

The returned execution is reconciled through Project's `prepare_stage_review_workspace`: ids and correlations are validated, the result commit is imported as objects (no ref) into the bound project or kept in the transfer store, and the existing delegation columns carry the `prepared`/`ready` materialization phase. A `ready` root is reused as it is, so reviewer edits are never reset. Ticket then records the scalar completion evidence, wakes the sequence worker, evaluates the gate, launches the gate debate for a quorum stage, quiesces the writers, and lands the corrected work **on the controller** under the original stage execution. No local Flow snapshot or success is ever fabricated, and the executor's own result is never landed as if it were the stage's.

## Capabilities, sessions, and values

Migration `0002` defined legacy permission tables without seeding any defaults, and migration `0130_drop_legacy_permissions.sql` dropped them; permission sets are now Workshop-owned, see [Workshop permission sets](../concepts/permission-sets.md).

`SessionDriver` in `session.rs` is `Yach` | `Harness` — a best-effort routing preference, not exclusive control. Missing rows default to `Yach`. `HandOverSession` and `TakeBackSession` mark transitions. `join_results.rs` persists `JoinOutcome` records as internal session continuity evidence, distinct from the attempt vs observed outcome the UI sees.

`values::upsert` validates a candidate value against the project's `ProjectSlotDefinition` schema via `validate_slot_value` before writing to `ticket_values`. `capture::landing_capture` returns the ticket's project id and current values keyed by a specific `(flow_id, execution_id)`; multiple rows for the same run produce `LaunchAmbiguous`.

## Ticket arrangement

`ticket_arrangements (project_id, group_key, ticket_id, position)` stores the user's drag order for the `needs_you` and `in_flight` groups. `SetTicketOrder` replaces one group transactionally and returns the stored order. `ListTicketOrder` returns both groups for a project. Both are public user operations, not privileged.

Readers merge on read: stored ids first in stored position, then group members absent from the store in view order. Stored ids no longer in the group are ignored, and the next write for that group prunes them. The order is per machine, in the local `yach.db`.

## Work instruction

- `tickets.work_instruction` (nullable, migration `0074`) is the durable fact. `Ticket.work_instruction` is `#[serde(default)]`, so older shape snapshots decode unchanged. The shape file is never the storage.
- `CreateTicket` and `CreateJustDoIt` carry the instruction. `CreateTicket` also honours `creation_key` dedupe. An empty instruction never launches.
- **Eligibility** (`instruction_eligibility` in `compose.rs`) applies to configured-flow children only. Eligible shapes: a root `AgentNode`, or a root `Sequence` whose first entered child, descending through nested `Sequence`s, is an `AgentNode`. Every other shape is `Ineligible`. `Interactive` children are excluded by construction and receive their first turn through the delivery paths below.
- Refusals are typed: `InstructionIneligible` at create and launch, and `InstructionIneligibleAtComposition` when a mutable `Referenced` child fails the re-check.
- **Compose injection**: `compose_child` writes the instruction into the composed child's blackboard and its `AgentNode` input binding. The authored source flow is never mutated.
- **New Ticket dialog**: the optional multiline **Work to do** saves its original bytes through `work_instruction`. A blank field saves none. The instruction never gates Create, which keeps its title and set validation. Enter in the title submits through the same `create()` path as the Create button. The passive uncommitted-changes notice is removed; real creation errors remain.
- **Default Response**: the phase set's saved Response is unchanged. The dialog adds no command setting. Interactive first turns still compose it with the instruction through `compose_first_turn` (see below).

## Git-first stages

A locally launched, non-delegated stage or publication with a ticket-owned workspace takes off onto the generated phase branch `yach/<ticket>/<stage>`. Its `StageTakeoffRecord` keeps the source branch and exact commit. For an eligible stage on a detached checkout the branch is `None` and the commit is still recorded. Merge-back eligibility is read from the stage's frozen landing identity, and an eligible stage's release completes before any merge-back touches the branch. See the [takeoff, landing and linked-worktree concept](../concepts/takeoff-landing-jj-git-worktrees.md#git-first-takeoff-generated-phase-branch), the [landing ceremony](landing-ceremony.md#git-first-landing) and the [merge-back guide](../guides/merge-back.md#direct-merge-first-eligible-executions).

## Tags

Tags are a list on the ticket (`tags.rs`), changed through `AddTicketTag` and `RemoveTicketTag` (`messages.rs`). Both run under one `IMMEDIATE` transaction that checks the ticket is not archived and reads it, then validate and write:

- A tag is trimmed. It must be non-empty, at most 64 characters, and free of control characters (`InvalidTag`). A ticket holds at most 32 tags (`TooManyTags`).
- Adding a tag already present, or removing one absent, returns `false` with no write and no broadcast. Any change broadcasts `TicketChanged`.
Usage. Each call replies `TicketTagAdded` or `TicketTagRemoved`. The internal result tells whether a write (and broadcast) happened:

```text
AddTicketTag    { ticket_id, tag: "release-blocker" }   -> written   (added)
AddTicketTag    { ticket_id, tag: "release-blocker" }   -> no write   (already present)
RemoveTicketTag { ticket_id, tag: "release-blocker" }   -> written   (removed)
```

- The desktop ticket page (`pkg/zeus/src/ticket/page.rs`) shows the saved tags and adds or removes them. Mobile (`pkg/uranus/src/ticket.rs`) shows them read-only, joined with ` · `. There is no tag catalogue, rename, filter or tag display on ticket rows.

**Known gap (review-01 F1, declined by the user):** `SetUpcomingStages` replacements are not re-validated for instruction eligibility. `shape::replace` checks policies only, so an ineligible replacement can run on an instructed ticket. No fix is scheduled.

## Response first turn and instruction delivery

For interactive stages, the first user turn is composed from an optional saved Response and the ticket's `work_instruction`. Only the Response **ID** is persisted on the stage. Local delivery stores the composed text with the session claim; delegated delivery stores it in the manifest before the executor can claim it.

- `compose_first_turn` (`pkg/hades/src/utils/response_template.rs`, `pub(crate)`) joins the rendered Response, exactly two newlines and the verbatim instruction. A blank input does not participate; with neither, no turn is delivered. The instruction is never template-expanded.
- `interactive_prompt` and `response_message` in `ticket/launch.rs` are the single composition and the single Response lookup, shared by local and delegated launch. The lookup reads the User domain's `listSavedResponses` and filters by ID. A missing, deleted or failed read yields no Response, so the instruction stands alone and launch is never blocked.
- `InteractiveConfig.response_id: Option<Uuid>` is skipped when `None`, so a stage without a Response serializes exactly as legacy JSON. The stage claim (`claim_stage_launch.sql`), the remote claim (`claim_remote_stage_launch.sql`) and placement (`set_stage_placement.sql`) compare the exact serialized definition string, so existing rows keep matching.

**Local interactive stages** (`start_interactive_session`, local branch):

- **Interactive child** (`ChildSource::Interactive`, `deliver_interactive_instruction` in `interactive_node.rs`): the state lives in `ticket_interactive_sessions.instruction_state` (migration `0075`). The claim moves the state to `claimed`, and only the claim winner sends, once, then records `sent`. It is never resent. An uncertain send leaves the state `claimed`. `reconcile_interactive_instruction` reads the session: a complete transcript whose first user turn matches the instruction records `sent`; otherwise it records `unknown`, which needs manual recovery.
- **Conversation child** (`ChildSource::Conversation`, the Just do it path; conversation delivery in `interactive_node.rs` around line 885): the state lives in `sonya_scope_sessions` (migration `0085`: `instruction_state`, `instruction_claim_baseline`, `instruction_claimed_text`). The claim records the last user turn position as a baseline, plus the text. While `claimed`, the text is sent again if no user turn after the baseline matches it and the transcript is complete. The conversation is therefore resent until a matching turn is seen, unlike an Interactive child. A failed send is logged and leaves the state `claimed`.
- Just do it creates a ticket from the built-in stage set (`start_validation` in `pkg/hades/src/ticket/actor.rs`). It does not reserve a ticket-scoped Sonya conversation.
- **Locality**: a user-workspace stage refuses remote placement or launch with `UserWorkspaceLocalOnly`. A conversation stage refuses remote placement with `ConversationPlacementLocalOnly`. For delegated interactive stages, `DelegationManifest.interactive_initial_prompt` carries the composed first turn: the rendered Response and instruction when present.
- Each start attempt composes the turn from the current Response and instruction. `claim_interactive_instruction.sql` then stores that text in `ticket_interactive_sessions.initial_prompt` and moves `instruction_state` to `claimed`. Once the claim wins, the stored text is the frozen first turn. With no composed turn there is no claim.
- Only the claim winner sends, after `send_new_session`. A repeated start claims nothing. An uncertain send leaves `claimed`; nothing resends.
- `reconcile_interactive_instruction` runs on the tick. If the transcript read fails, it leaves `claimed` for a later check. Otherwise it records `sent` only when the transcript starts at position 0 and its earliest user turn equals the expected text exactly; any other result records `unknown`. The expected text is the stored `initial_prompt`, or `work_instruction` when the stored value is NULL (rows claimed before migration `0120`). Reconcile never sends.

**Delegated interactive stages**:

- The composed prompt is frozen into `DelegationManifest.interactive_initial_prompt` (`Option<String>`, `#[serde(default)]`) when `launch_remote` first creates the delegation record. A retry that finds the record reuses the frozen value (`select_prompt`), including a frozen absence. Before a record exists nothing is frozen, so a later Response edit or deletion cannot change a frozen payload. The field takes part in `PartialEq`, and `validate_manifest` refuses a prompt on a `WorkshopTrial` manifest.
- The executor composes and renders nothing. It claims `delegated_sessions.instruction_state` with `delegated_claim_instruction.sql` (state only, from NULL or `ready`), then sends the frozen text. A restart that re-runs the branch claims nothing.
- `reconcile_delegated_instruction` runs from the delegated branch of `tick_interactive_session`. It applies the same rule against the frozen text: a failed transcript read leaves `claimed`; otherwise `sent` requires a transcript whose first recorded position is 0 and whose earliest user turn exactly matches the frozen text. The first user turn need not itself be at position 0. Anything else records `unknown`. It never resends.
- Delivery is at most once from the claim winner, but a crash or an uncertain send can leave a stage `claimed` or `unknown`. This section does not promise a complete transcript or exactly-once delivery under failures.
- Migrations: `0120` adds nullable `ticket_interactive_sessions.initial_prompt`; `0121` adds nullable `delegated_sessions.instruction_state` (`ready`, `claimed`, `sent`, `unknown`).

**Locality**: a user-workspace stage refuses remote placement and remote launch with `UserWorkspaceLocalOnly`. Instruction text causes no refusal.

**Just do it** is a built-in Workshop stage set (`just_do_it_payload` in `pkg/hades/src/workshop/drafts.rs`): one interactive step on the default agent with `response_id: None` and a `UserOpen` gate. It is an ordinary stage, not a conversation child.

Workshop steps set the Response; see the [Workshop rules](../../../pkg/zeus/src/workshop/AGENTS.md).

## Persistence summary

Durable state lives in the shared Yach database and per-ticket Parquet shape files under `<data_dir>/ticket_shapes/<id>.parquet`. Key tables: `tickets` (including `work_instruction`), `todo_stage_plans`, `todo_todos`, `todo_dependencies` (the Tasks domain's tables, written only through its seam), `ticket_arrangements`, `ticket_stages`, `ticket_stage_launches`, `ticket_stage_sequence_state`, `ticket_landing_dispositions`, `ticket_stage_settle`, `ticket_values`, `ticket_interactive_sessions`, `ticket_reopen_sources`, `ticket_shape_history`, `session_tracker`, `session_join_outcomes`, `session_handoff_attempts`, `ticket_interrupted_runs`, `ticket_decision_delivery`, `flow_completions`, plus the gate tables `gate_roles`, `gate_role_assignments`, `gate_quorum_policies`, `gate_quorum_policy_rules`, `gate_votes`, `gate_openings`, `gate_instances` and the ticket-side `ticket_review_attempts`, `ticket_reconciliation_briefs`. `read_model.rs` joins these into `TicketReadView`, `TicketDetail`, and `TicketCanvasScripts`; `record_levels.rs` exposes `TicketRecordView`; `shape.rs` owns the Parquet writer and the unstarted-suffix replacement rules.

## Failure boundary

`TicketError` is the typed, RPC-code-bearing shared boundary. `TicketStorageError` is the narrower typed session persistence error, wrapped as `TicketError::Session`. `TicketShapeError` covers Parquet/IO/Arrow failures during shape writes. All other typed causes (`GateError`, `ProjectError`, `FlowError`, `DiscussError`, `DatabaseError`, `AvesAuthError`) convert into `TicketError` variants at the boundary. `YachError` uses `TicketError::rpc_code()` for the ticket error code.

## Related

- [Ticket archives](ticket-archives.md)
- [Project domain](project-domain.md)
- [Gate domain](gate-domain.md)
- [Tasks domain rules](../../../pkg/hades/src/tasks/AGENTS.md)
- [Gate quorum policies](../guides/gate-quorum-policies.md)
- [Ticket–Flow integration](ticket-flow-integration.md)
- [Ticket–Discuss integration](ticket-discuss-integration.md)
- [Build management](build-management.md) — direct runs, phase grants and the build run table.
- [Ticket canvases](../concepts/ticket-canvases.md)
- [Ticket initial setup](../concepts/ticket-initial-setup.md)
- [Workspace lifecycle](workspace-lifecycle.md)
- [Workspace commit-back](workspace-commit-back.md)
