---
title: Workshop Domain
description: Yach bus domain for the user's personal Work lab; five rooms, one researcher each, trials, immutable revisions, and linked application into projects.
type: architecture
updated: 2026-12-22
references:
  - pkg/hades/src/workshop/domain.rs
  - pkg/hades/src/workshop/handle.rs
  - pkg/hades/src/workshop/messages.rs
  - pkg/hades/src/workshop/types.rs
  - pkg/hades/src/workshop/actor.rs
  - pkg/hades/src/workshop/forwarder.rs
  - pkg/hades/src/workshop/trials.rs
  - pkg/hades/src/workshop/trials_terrain.rs
  - pkg/hades/src/workshop/apply_stages.rs
  - pkg/hades/src/workshop/observer.rs
  - pkg/hades/src/workshop/researchers.rs
  - pkg/hades/src/workshop/bill_verify.rs
  - pkg/hades/src/workshop/mod.rs
  - pkg/hades/src/workshop/mod.rs
  - pkg/zeus/src/workshop/rooms/team/mod.rs
  - pkg/hades/src/user/types.rs
  - pkg/migrations/0069_workshop.sql
  - pkg/migrations/0070_researcher_sessions.sql
  - pkg/migrations/0071_publication_pins.sql
  - pkg/migrations/0092_workshop_without_intents.sql
---

# Workshop Domain

The Workshop is the user's personal lab for the Work they bring to projects: processes, skills, tools and defaults. It is a Yach bus domain (`pkg/hades/src/workshop/`) with a peer UI module (`pkg/hades/src/workshop/`). Product scope is PRD 1010; this page records what the source does.

## Rooms

The Workshop has five rooms, a closed enum (`WorkshopRoom`: `Stages`, `Tasks`, `Build`, `Context`, `Terrain`). Each room has one researcher agent, backed by its own Yach agent project. Adding a room is a product decision, not a configuration change.

The Team room (`pkg/zeus/src/workshop/rooms/team/`) is a UI destination, not a sixth room: it has no domain operations, no Bill and no researcher. Its agent and skill edits go through Corv's Discuss custom-asset operations, and its Responses through the User domain. See [Agents and skills](../concepts/agents-and-skills.md).

| Room | Work item payload | Trial mode |
|---|---|---|
| Stages | a named, ordered stage set; each stage a flow definition, gate policy and task setup (permission sets are Workshop-owned, not stage payload) | flow trial (one-stage sets only) |
| Tasks | schedule and flow definition | flow trial (no cron firing) |
| Build | a named list of build steps (`BuildPayload`: `name`, `steps` of `interpreter`, `command`, optional `cwd` and `timeout_secs`); saved with `saveBuild`, deleted with `deleteBuild`, each save an immutable revision, linked per project through `listProjectBuilds` | none: a trial run refuses with `trial_room_not_supported` |
| Context | instructions, guidance, knowledge ids | Corv custom leader and team |
| Terrain | machine placement and scope | delegated trial |

Payloads are versioned (`RoomPayload`, `ROOM_PAYLOAD_VERSION = 1`); a missing or other version is `UnknownPayloadVersion`.

## Domain layout

Inspect in the order `domain.rs` → `handle.rs` → `messages.rs` → `types.rs` → `actor.rs` → other files → `mod.rs`.

- Registration (`backend.rs` `domains()`): listed after the Project, Ticket, Gate, User, Enclave and Publishing domains and before the Flow domain, which must be last. Published to agents as `yach workshop`. Excluded from remote operations: `remote_operations()` returns no operations for the `workshop` route.
- `domain.rs`: `aves::domain!` identity (`target = "workshop"`), the public request set, the `WorkshopSudoService` privileged set, and the outbound broadcasts (`TrialsChanged`, `WorkChanged`, `LinksChanged`, `SuggestionsChanged`, `DraftsChanged`). Construction reads the boot directories (`ProfileRoots`: data and cache roots) and the User, Project and Discuss identity services.
- `handle.rs`: starts the observer, actor and forwarder tasks in that order.
- `forwarder.rs`: the identity gate for agent submissions (below).
- `actor.rs`, with `trials*.rs`, `apply*.rs`, `links.rs`, `project_patch.rs`, `bill_*.rs`, `observer.rs`: behaviour, implemented as `impl Actor` methods.
- Tests live in `actor/tests.rs`; the selector is `workshop::actor::tests`.

## Operations and privilege

Public operations (agent-callable) include `submitWorkshopSuggestion`, `proposeWorkshopTrial`, `recordWorkshopTrialComparison`, `checkWorkshopReadiness`, `proposeProjectPatch`, `submitRoomBillEvidence`, `getLinkedContextTeam` and the `list*` queries. Trial proposals and readiness checks take `payload`, `source` and `baseline`; the payload determines the room. Readiness returns a report without persisting it. Project patches do not attach to an intent.

Human actions are `#[privileged(reason = ...)]` with `#[serde(skip)]`, so they are absent from the agent catalog and reachable only through `WorkshopSudoService`:

- `DismissSuggestion`, `RunTrial`, `AcceptWorkshopTrial`
- `SaveStageSet` (writes a Stages or Context revision with no trial, closes its draft, optionally links a project), `DismissStageDraft`
- `ApproveProjectPatch`, `DismissProjectPatch`
- `LinkWork`, `CopyWork`, `UnlinkWork`, `SwitchWork`, `ApplyLinkedPlacement`

Flow-only operations are also privileged: `RecordContextLaunch`, `RecordContextLaunchSession`, `MaterializeDelegatedContext`.

Suggestions appear in Sonya's sidebar. A `research` suggestion's Start action opens the room researcher's chat with its objective, then dismisses the suggestion; `tweak` is the other suggestion kind.

## Agent submissions and the forwarder

Submission operations are public but pass through `forwarder.rs` first. The forwarder resolves the caller's verified session through `DiscussIdentityService` and checks a Workshop reservation only for operations that require one:

| Operation | Expected submitter |
|---|---|
| `proposeStageDraft`, `submitWorkshopSuggestion`, `proposeWorkshopTrial`, `proposeProjectPatch` | any verified agent session; no reserved session or specific agent name required |
| `submitRoomBillEvidence` | a reserved Sonya session (`chief-of-staff`) |
| `recordWorkshopTrialComparison` | the reserved researcher of the trial's room |

A reservation or required-agent mismatch returns `SubmitterMismatch`. On success the request is re-wrapped as `AttributedSubmission` with the resolved session, provider, and agent and sent to the actor. Non-submission operations skip this identity check. The match in `expected_submitter` is exhaustive on purpose: every new operation must declare its submitter.

## Persistence

| Migration | Adds |
|---|---|
| `0069_workshop.sql` | `workshop_researchers`, `workshop_intents`, `workshop_suggestions`, `workshop_trials`, `workshop_work_items`, `workshop_work_revisions` (unique per item and revision), `workshop_links` (unique active link per item and project), `workshop_launch_uses` (unique `anchor_key`), `workshop_bill_evidence`, `workshop_project_patches` |
| `0070_researcher_sessions.sql` | Rebuilds `project_sonya_sessions` with `purpose` in the primary key, so researcher sessions can share a project |
| `0071_publication_pins.sql` | `tickets.publication_pin_json`; `publishing_operations.workshop_pin_json` and `workshop_pin_matched` |
| `0088_workshop_stage_sets.sql` | `workshop_stage_drafts`; converts stored one-stage Stages payloads to one-stage sets |
| `0092_workshop_without_intents.sql` | Drops `workshop_intents`; removes its associations from trials and project patches, and converts `intent` suggestions to `research` |

## Stage sets and drafts

`listStageBuildingBlocks` returns the executable node kinds captured from Flow's assembled startup registry and the stage gate choices (`userOpen`, `quorum`). It does not list graph controls, configuration schemas, or quorum policies. Use Gate's `listPolicies` for policy IDs. The Phase researcher's bundled `stage-builder` skill calls this Workshop query before recommending or drafting stages.

A work item holds a `SetPayload`, untagged as `Stages(StagePayload { name, stages })` or `Context(ContextPayload)`. Stage and context sets share the draft, active and archive operations (`proposeStageDraft`, `listStageDrafts`, `saveStageSet`, `dismissStageDraft`, `moveStageSetToDrafts`, `archiveStageSet`, `restoreStageSet`); drafts reject shapes from the other room. The fast path skips trials: the Stages and Context researchers call `proposeStageDraft` repeatedly on one draft id while drafting (`ready: false`); the user adjusts the working copy and saves it with `saveStageSet`, which writes the next immutable revision with no trial id. Context Sets edits follow the same path; no context-set save goes through a trial. `listLinkedStageDefinitions` returns the linked sets and a flattened stage list; tickets add a whole set. Draft changes broadcast `DraftsChanged`. Work revisions are immutable rows; a change creates the next revision.

## Trials

Trials are disposable and never touch live setup. The trial modes, acceptance predicate and observer are described in [Workshop trials](../concepts/workshop-trials.md). Key source facts:

- `trial_supports_acceptance` (`trials.rs`): status `Succeeded`, and either a recorded `Supports` comparison or no baseline at all. A baseline with no recorded comparison is not acceptable.
- Terrain trials record the trial flow (revision 1, `automatic_enabled = false`) and the delegation id before launch (`trials_terrain.rs`). A missing baseline or prerequisite fails the trial with `terrain_prerequisite_unavailable`; a rejected launch fails it with `delegated_launch_rejected`.
- Terminal Flow outcomes arrive through `FlowBroadcast::ExecutionStatusChanged`; a lagged receiver triggers a `Reconcile` read (`observer.rs`).

## Bill evidence

Each room has a Bill 03 variant. Sonya submits evidence; `bill_verify.rs` checks persisted associations and anchors; `bill_evidence.rs` then awards the room Bill through `UserSudoService`. See [Workshop room Bills](../concepts/workshop-room-bills.md).

## Linked application

Stage linking first checks task schema eligibility through the Tasks domain's `checkTaskSetupEligibility` operation. Any issue (unknown or unattached schema or list) fails with `TaskSchemasUnattached`; a failed read fails with `TaskEligibilityReadFailed`. The Tasks segment of the Phases tab (`tasks_room.rs`) edits schemas and lists through the Tasks domain's public operations.

Accepted work reaches projects by link or copy. Each room has its own applier (`apply_*.rs`) that records an `AppliedTarget` and journals progress in `workshop_links`. Context teams are composed at launch from the linked and copied skills. See [Workshop links and adoption](../concepts/workshop-links-and-adoption.md) and [Workshop Context delivery](../concepts/workshop-context-delivery.md).

## Errors

- `WorkshopError` (`types.rs`): the domain error. Its `rpc_code` is the stable RPC classification.
- `TrialRuntimeError` (`trials.rs`): runtime failures during trial start, classified per trial.
- `ContextCompositionError` (`types.rs`): failures composing a Context team; all variants present the same unavailable label.

## Known limitations

These are recorded decisions, not defects being fixed:

- The phase editor's Agent row sits between Tasks and Gate for phases with interactive steps (`stages_room.rs`). Accepted; not fixed.
- Terrain linked placement covers stages only.
- Refined Terrain live work is local only.
- Plain-provider stages (subject `None`, including Just do it) get no Context, and the UI says so.
- Corv has no unsupported-provider signal.
- The delegated Terrain sweep and launch-time Context composition run inline in the Workshop actor.
- An interrupted initial task attach can create a duplicate task.
- Publication pins are caller-supplied on `createTicket`; Bill verification checks the destination only.

## Related

- [Workshop room Bills](../concepts/workshop-room-bills.md)
- [Workshop trials](../concepts/workshop-trials.md)
- [Workshop links and adoption](../concepts/workshop-links-and-adoption.md)
- [Workshop Context delivery](../concepts/workshop-context-delivery.md)
- [Adding a Workshop researcher](../guides/adding-a-workshop-researcher.md)
- [Workshop UI rules](../../../pkg/hades/src/workshop/AGENTS.md)
- [Publishing domain](publishing-domain.md) — the YachShare pusher and publication outcomes.
- [User domain](user-domain.md) — Bill awards.
- [Tasks domain](tasks-domain.md) — stage task schemas, lists and eligibility at linking.
- [Build management](build-management.md) — build payloads, project links and availability.

## Mobile Workshop access and conversation pairs

Workshop on mobile (`pkg/uranus/src/workshop.rs`) is gated by `Workshop::destination`, which checks `UserState::workshop_visible()` and, for protected destinations, `tabs_unlocked()`. A locked user state shows `Unavailable(Locked)`; a host read error shows `Unavailable(HostError)`.

Workshop has four researcher conversation pairs, each backed by its own `DiscussSession`:

| Researcher | Room | Scope |
|---|---|---|
| Sonya | Application | `sonya_scope::application_session` (global, no project root required; falls back to Sonya's local root when the project has no local binding) |
| Vera | Stages | `sonya_scope::researcher_session(WorkshopRoom::Stages)` (project-scoped) |
| Clara | Context | `sonya_scope::researcher_session(WorkshopRoom::Context)` (project-scoped) |
| Mira | Terrain | `sonya_scope::researcher_session(WorkshopRoom::Terrain)` (project-scoped) |

Each researcher pairs with a listing/editor tab on the shared slide:

| Tab index | View | Paired researcher |
|---|---|---|
| 0 | Chat transcript | Sonya / Vera / Clara / Mira (scope selected per conversation) |
| 4 | Commands | Sonya (saved responses, `WorkshopCommandsView`) |
| 5 | Builds | Vera (build steps, `WorkshopBuildsView`) |
| 6 | Vaults | Clara (knowledge documents, `WorkshopVaultsView`) |
| 7 | Machines | Mira (machine status, `WorkshopMachinesView`) |

Each researcher's session is resolved lazily on first open via `workshop_pane_changed`. The session is cached per host binding; a host change (reproof or reselection) invalidates all four cached sessions. A session that fails to open shows `ErrorWithRetry(HostReason::...)`; a definite failure is retried via `retry_workshop`, but an `OutcomeUnknown` result is not retried.

The shared slide is navigated by the Home wrench (dashboard navigation) and the tab bar; tab 0 shows the chat transcript for the currently selected conversation.
