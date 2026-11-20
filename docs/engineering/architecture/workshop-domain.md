---
title: Workshop Domain
description: Yach bus domain for the user's personal Work lab; five rooms, one researcher each, trials, immutable revisions, and linked application into projects.
type: architecture
updated: 2026-11-19
references:
  - pkg/src/workshop/domain.rs
  - pkg/src/workshop/handle.rs
  - pkg/src/workshop/messages.rs
  - pkg/src/workshop/types.rs
  - pkg/src/workshop/actor.rs
  - pkg/src/workshop/forwarder.rs
  - pkg/src/workshop/intents.rs
  - pkg/src/workshop/trials.rs
  - pkg/src/workshop/trials_terrain.rs
  - pkg/src/workshop/observer.rs
  - pkg/src/workshop/researchers.rs
  - pkg/src/workshop/bill_verify.rs
  - pkg/src/workshop/mod.rs
  - pkg/src/workshop_ui/mod.rs
  - pkg/src/user/types.rs
  - pkg/migrations/0069_workshop.sql
  - pkg/migrations/0070_researcher_sessions.sql
  - pkg/migrations/0071_publication_pins.sql
---

# Workshop Domain

The Workshop is the user's personal lab for the Work they bring to projects: processes, skills, tools and defaults. It is a Yach bus domain (`pkg/src/workshop/`) with a peer UI module (`pkg/src/workshop_ui/`). Product scope is PRD 1010; this page records what the source does.

## Rooms

The Workshop has five rooms, a closed enum (`WorkshopRoom`: `Stages`, `Tasks`, `Publication`, `Context`, `Terrain`). Each room has one researcher agent, backed by its own Yach agent project. Adding a room is a product decision, not a configuration change.

| Room | Work item payload | Trial mode |
|---|---|---|
| Stages | flow definition, gate policy, permission sets | flow trial |
| Tasks | schedule and flow definition | flow trial (no cron firing) |
| Publication | provider, destination, settings | read-only replay |
| Context | instructions, guidance, knowledge ids | Corv custom leader and team |
| Terrain | machine placement and scope | delegated trial |

Payloads are versioned (`RoomPayload`, `ROOM_PAYLOAD_VERSION = 1`); a missing or other version is `UnknownPayloadVersion`.

## Domain layout

Inspect in the order `domain.rs` → `handle.rs` → `messages.rs` → `types.rs` → `actor.rs` → other files → `mod.rs`.

- Registration (`backend.rs` `domains()`): listed after the Project, Ticket, Gate, User, Enclave and Publishing domains and before the Flow domain, which must be last. Published to agents as `yach workshop`. Excluded from remote operations: `remote_operations()` returns no operations for the `workshop` route.
- `domain.rs`: `aves::domain!` identity (`target = "workshop"`), the public request set, the `WorkshopSudoService` privileged set, and the outbound broadcasts (`IntentsChanged`, `TrialsChanged`, `WorkChanged`, `LinksChanged`, `SuggestionsChanged`). Construction requires the `ConfigDirectory` input and reads the User, Project and Discuss identity services.
- `handle.rs`: starts the observer, actor and forwarder tasks in that order.
- `forwarder.rs`: the identity gate for agent submissions (below).
- `actor.rs`, with `intents.rs`, `trials*.rs`, `apply*.rs`, `links.rs`, `project_patch.rs`, `bill_*.rs`, `observer.rs`: behaviour, implemented as `impl Actor` methods.
- Tests live in `actor/tests.rs`; the selector is `workshop::actor::tests`.

## Operations and privilege

Public operations (agent-callable) include `listWorkshopIntents`, `submitWorkshopSuggestion`, `proposeWorkshopTrial`, `recordWorkshopTrialComparison`, `checkWorkshopReadiness`, `proposeProjectPatch`, `submitRoomBillEvidence`, `getLinkedContextTeam` and the `list*` queries.

Human actions are `#[privileged(reason = ...)]` with `#[serde(skip)]`, so they are absent from the agent catalog and reachable only through `WorkshopSudoService`:

- `StartIntent`, `StartSuggestedIntent`, `RunTrial`, `AcceptWorkshopTrial`
- `ApproveProjectPatch`, `DismissProjectPatch`
- `LinkWork`, `CopyWork`, `UnlinkWork`, `SwitchWork`, `ApplyLinkedPlacement`

Flow-only operations are also privileged: `RecordContextLaunch`, `RecordContextLaunchSession`, `MaterializeDelegatedContext`.

## Agent submissions and the forwarder

Submission operations are public but pass through `forwarder.rs` first. The forwarder maps each submission to an `ExpectedSubmitter`, resolves the caller's verified session through `DiscussIdentityService`, and checks the session against reserved sessions in SQL:

| Operation | Expected submitter |
|---|---|
| `submitWorkshopSuggestion`, `submitRoomBillEvidence` | Sonya (`chief-of-staff`) |
| `proposeWorkshopTrial` | researcher of the payload's room |
| `recordWorkshopTrialComparison` | researcher of the trial's room |
| `proposeProjectPatch` | Sonya or the room's researcher |

A mismatch returns `SubmitterMismatch`. On success the request is re-wrapped as `AttributedSubmission` with the resolved `Attribution` and sent to the actor. Non-submission operations bypass the forwarder. The match in `expected_submitter` is exhaustive on purpose: every new operation must declare its submitter.

## Persistence

| Migration | Adds |
|---|---|
| `0069_workshop.sql` | `workshop_researchers`, `workshop_intents`, `workshop_suggestions`, `workshop_trials`, `workshop_work_items`, `workshop_work_revisions` (unique per item and revision), `workshop_links` (unique active link per item and project), `workshop_launch_uses` (unique `anchor_key`), `workshop_bill_evidence`, `workshop_project_patches` |
| `0070_researcher_sessions.sql` | Rebuilds `project_sonya_sessions` with `purpose` in the primary key, so researcher sessions can share a project |
| `0071_publication_pins.sql` | `tickets.publication_pin_json`; `publishing_operations.workshop_pin_json` and `workshop_pin_matched` |

Work revisions are immutable rows; a change creates the next revision.

## Trials

Trials are disposable and never touch live setup. The trial state machine, acceptance predicate and observer are described in [Workshop intents and trials](../concepts/workshop-intents-and-trials.md). Key source facts:

- `trial_supports_acceptance` (`trials.rs`): status `Succeeded`, and either a recorded `Supports` comparison or no baseline at all. A baseline with no recorded comparison is not acceptable.
- Terrain trials record the trial flow (revision 1, `automatic_enabled = false`) and the delegation id before launch (`trials_terrain.rs`). A missing baseline or prerequisite fails the trial with `terrain_prerequisite_unavailable`; a rejected launch fails it with `delegated_launch_rejected`.
- Terminal Flow outcomes arrive through `FlowBroadcast::ExecutionStatusChanged`; a lagged receiver triggers a `Reconcile` read (`observer.rs`).

## Bill evidence

Each room has a Bill 03 variant. Sonya submits evidence; `bill_verify.rs` checks persisted associations and anchors; `bill_evidence.rs` then awards the room Bill through `UserSudoService`. See [Workshop room Bills](../concepts/workshop-room-bills.md).

## Linked application

Accepted work reaches projects by link or copy. Each room has its own applier (`apply_*.rs`) that records an `AppliedTarget` and journals progress in `workshop_links`. Context teams are composed at launch from the linked and copied skills. See [Workshop links and adoption](../concepts/workshop-links-and-adoption.md) and [Workshop Context delivery](../concepts/workshop-context-delivery.md).

## Errors

- `WorkshopError` (`types.rs`): the domain error. Its `rpc_code` is the stable RPC classification.
- `TrialRuntimeError` (`trials.rs`): runtime failures during trial start, classified per trial.
- `ContextCompositionError` (`types.rs`): failures composing a Context team; all variants present the same unavailable label.

## Known limitations

These are recorded decisions, not defects being fixed:

- Terrain linked placement covers stages only.
- Refined Terrain live work is local only.
- Plain-provider stages (subject `None`, including Just do it) get no Context, and the UI says so.
- Corv has no unsupported-provider signal.
- The delegated Terrain sweep and launch-time Context composition run inline in the Workshop actor.
- An interrupted initial task attach can create a duplicate task.
- Publication pins are caller-supplied on `createTicket`; Bill verification checks the destination only.

## Related

- [Workshop room Bills](../concepts/workshop-room-bills.md)
- [Workshop intents and trials](../concepts/workshop-intents-and-trials.md)
- [Workshop links and adoption](../concepts/workshop-links-and-adoption.md)
- [Workshop Context delivery](../concepts/workshop-context-delivery.md)
- [Adding a Workshop researcher](../guides/adding-a-workshop-researcher.md)
- [Workshop UI rules](../../../pkg/src/workshop_ui/AGENTS.md)
- [Publishing domain](publishing-domain.md) — publication pins and operation outcomes.
- [User domain](user-domain.md) — Bill awards.
