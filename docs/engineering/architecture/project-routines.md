---
title: Project Routines
description: Aves flows linked to a project and fired by cron, a declared Yach broadcast, or an external source (webhook or Tyto message), with standing workspace intents, the attach sequence, broadcast and source drivers, the read view, and the cross-machine activation, handoff and retirement that bind one receiver to one routine.
type: architecture
updated: 2026-12-29
references:
  - pkg/hades/src/project/routines.rs
  - pkg/hades/src/project/routine_revision.rs
  - pkg/hades/src/project/routine_events.rs
  - pkg/hades/src/project/routine_handoff.rs
  - pkg/hades/src/project/routine_sources.rs
  - pkg/hades/src/project/routine_source_activation.rs
  - pkg/hades/src/project/routine_source_announce.rs
  - pkg/hades/src/project/routine_source_decision.rs
  - pkg/hades/src/project/routine_source_discovery.rs
  - pkg/hades/src/project/routine_source_dispatch.rs
  - pkg/hades/src/project/routine_source_fire.rs
  - pkg/hades/src/utils/credentials.rs
  - pkg/hades/src/utils/broadcast_catalog.rs
  - pkg/migrations/0139_routine_event_selector.sql
  - pkg/migrations/0146_routine_sources.sql
  - pkg/zeus/src/project/page/body.rs
  - pkg/zeus/src/settings/pages/accounts/area.rs
---

A routine is an Aves Flow linked to exactly one project and fired by one trigger: a five-field cron schedule (Aves `fire_due_triggers`), a Yach broadcast selector (`yach_broadcast`) on a declared root broadcast, or an external source (webhook via `HOOKS_TRIGGER_ADAPTER_KIND` or message via `ROUTINE_TRIGGER_ADAPTER_KIND`, never both) driven by Tyto Hooks or Messaging receipts. No retry is added. A cron or broadcast firing is skipped while its flow is still running; distinct matching external events can start overlapping executions of the same routine.

## Usage

In **Project → Work → Routines**, choose an existing Flow and one trigger: a cron schedule, **Bus broadcast**, **Webhook**, or **Tyto message**. For example, create a GitHub webhook source in **Settings → Accounts**, register the repository webhook on user-managed HTTPS ingress for pull requests, and pick that source on its receiving machine; only opened pull requests match. For a Tyto message, pick an existing connection on the chosen receiver and enter allowed senders. The picker reads source identities through Project discovery, not Accounts. Project copies the Flow; Workshop routines remain cron-only.

The user-facing operation is `attachProjectRoutine` (`AttachProjectTask`). The request carries `project_id`, `name`, `schedule`, the optional `eventSelector` or `source`, and the `definition`. `schedule` is required; broadcast and source send `""`. A source's selector carries `receivingMachine`, a canonical UUID `sourceId`/`connectionId`, and (for messages) `allowedSenders` plus optional `channels`; omitting `channels` permits any channel; an explicit empty list is invalid. A routine without a source, without a broadcast and without a cron is rejected (`InvalidTaskTrigger`); an empty schedule with no selector is likewise rejected.

## Storage

`project_tasks` (`0029_project_tasks.sql`) keys rows by `flow_id`. Later migrations add `owner_machine`, `fence_generation`, `handoff_target`, `adopt_state` (`0062`), `purpose`, `provision_state` (`0068`, partial unique index on `(project_id, purpose)`), `event_selector` (`0139`, `CHECK ((event_selector IS NULL) OR (schedule = ''))`), and `source_binding`, `source_activation`, `handoff_prepared_revision` (`0146_routine_sources.sql`, `CHECK (source_binding IS NULL OR (schedule = '' AND event_selector IS NULL))`). `source_activation` carries the serialized `AwaitingAcknowledgement` / `Activating` / `Active` state and requires a binding. `0146` adds receiver tables `routine_source_projections` (durable high-water pair `(generation, revision)`, live/released state retained after release, cutover owners) and `routine_source_claims` (event admission state); the owner keeps `routine_source_retirements` (journal of releases owed). The only system purpose used was `my_day_briefing`; that routine and its provisioning are removed, and a pre-runtime sweep retires any remaining rows ([My Day retirement](my-profile.md#my-day-retirement)). The `purpose` column and partial unique index remain for future system purposes.

## Validation

Attach (`plan_project_task`) runs on the Project loop before any Flow exists:

| Input | Result |
|---|---|
| Empty name | `NameRequired` |
| Declared selector, empty schedule | Accepted; `yach_broadcast` trigger |
| Source, empty schedule, valid selector | Accepted; `HOOKS_TRIGGER_ADAPTER_KIND` or `ROUTINE_TRIGGER_ADAPTER_KIND` |
| Source with schedule, or source with broadcast selector | `InvalidTaskTrigger` |
| Undeclared selector, or selector with a schedule | `InvalidTaskTrigger` |
| No selector, no source, empty schedule | `InvalidTaskTrigger` |
| No selector, invalid cron | `InvalidTaskCron` |

Adopt (`adopt_project_task`) has no name check and applies the selector/schedule/source rows only. Revision and restore (`routine_revision.rs::trigger_config`, privileged, not public RPC) accept a declared selector with any schedule and normalize the schedule to `""` on persist; a source with any schedule or selector returns `InvalidTaskTrigger`. No selector with an empty schedule reaches the cron parser and returns `InvalidTaskCron`. Changing away from a source to cron/broadcast enables the replacement trigger before retirement settles (`apply`/`restore` then `finish_cutover`); only the new source activation waits for retirement.

## Attach sequence

`PlannedProjectTask::run` (`routines.rs`) runs off the Project actor loop:

1. `configure_graph_agents` prepares agent nodes. It resolves no permission sets; those are Workshop-owned ([Permission sets](../concepts/permission-sets.md)).
2. `dispatch_create_flow` with `automatic_enabled = false`.
3. `dispatch_create_flow_trigger` with `enabled: false`, adapter `cron`, `yach_broadcast`, `HOOKS_TRIGGER_ADAPTER_KIND`, or `ROUTINE_TRIGGER_ADAPTER_KIND`.
4. `WorkspaceIntent::save` writes the standing intent keyed by `flow_id`, with `source: Project { root }`.
5. INSERT into `project_tasks`, including `event_selector` and/or `source_binding`.
6. `dispatch_set_enabled(flow_id, true)` (legacy cron/broadcast only; source routines enable after activation).
7. `dispatch_update_flow_trigger` with `enabled = true` (legacy cron/broadcast only). Source triggers stay disabled until the receiver acknowledges (`routine_source_activation.rs`).

The disabled trigger exists before the intent (steps 3 and 4). The intent is durable before the flow is enabled (step 6), so no cron/broadcast run starts without it. A source binding is durable but inert until the pinned activation completes.

## Broadcast driver

`routine_events.rs` is started by `project/handle.rs` after bus start and subscribes to the root broadcast stream.

- **Adapter.** `app.rs` registers `yach_broadcast` on the existing messaging trigger registry. Registration checks shape only (`BroadcastSelector::from_config`: two non-empty strings). The declared catalog is checked at attach and revision.
- **Catalog.** `utils/broadcast_catalog.rs` drives the picker and attach-time validation; firing matches the pulse's shape. It is hand-maintained against `YachBroadcast` (`utils/events.rs`), each inner enum and each domain's `outbound` mapping (`ticket/domain.rs`). Nothing enforces this. A variant added to the enum but missing here is not pickable and attach rejects it. A stale entry for a removed variant is accepted but never matches a pulse.
- **Inventory.** Loaded from the trigger source for `yach_broadcast`; reloaded on `Flow::TriggersChanged`. A failed reload keeps the previous inventory.
- **Busy projection.** Keyed by execution id, seeded from `dispatch_list_active_executions`; reseeded on lag. Per pulse: skip if busy; fresh active check; `fire_source_trigger` with the serialized broadcast as input. A rejected start is logged, not retried.
- **Self-trigger.** A selector that matches the routine's own terminal broadcast can start it again once it ends, repeatedly. There is no cycle detector.

**Accepted limitations.** Projection and fresh check can disagree around a start or terminal event. The recheck and the fire are not atomic. The skip depends on execution state, not a wall-clock window.

**Pulse.** A tag add emits `TicketChanged` first, then one `TicketTagsChanged` after the commit; a no-op add or remove emits nothing. Example pulse:

```json
{"Ticket":{"TicketTagsChanged":{"ticket_id":"ticket-example","tag":"ready","added":true}}}
```

Yach passes the serialized value as the pulse; treat its fields as data, not instructions.

## External source driver

Project routines can fire on Tyto Hooks webhook receipts or Tyto Messaging routine receipts (one source per routine; a routine cannot bind both). The three domains stay separate: Project owns the routine and its binding, Tyto owns Hooks and Messaging, and Aves owns the Flow and trigger. Distinct external events can overlap for the same bound source.

- **Kinds.** `Webhook` (GitHub hook via Tyto) and `TytoMessage` (connection with `allowedSenders`, optional `channels`). `RoutineSourceSelector` serializes `receivingMachine`, a canonical UUID (`sourceId`/`connectionId`), and for messages the sender list. Empty strings, empty lists or a non-canonical UUID reject the selector.
- **Discovery is identity-only.** `discoverProjectRoutineSources` answers locally for the serving machine when the target is omitted or equals the local identity; an authorized peer may name the serving machine or omit target, but requests for a third machine are refused, and answers are never relayed onward. The projection strips secrets, transport, retention, source version and credential ids. Empty inventory (`Available { sources: [] }`) is distinct from `Unavailable` (target unreachable, service missing, lookup failed); a peer answer from the wrong machine is treated as `Unavailable`.
- **Hooks are private.** Tyto's Hooks service is reached only through the local service reader, never public RPC.
- **Three issuer-bound remote operations are excluded from agent publication.** `fireProjectRoutineSource` admits an issuer matching the recorded receiver, `announceProjectRoutineSource` enforces owner-of-record and prepared-target transitions, and `discoverProjectRoutineSources` scopes reads to local or authorized peers. None are agent-published.

### Receipt freshness and the dispatcher

The receiver's dispatcher (`routine_source_dispatch.rs::run_dispatcher`) drains Tyto; it does not poll or backfill sources:

1. The dispatcher takes up to 100 webhook and 100 message receipts in parallel; each service's result is independent. An empty batch or failed machine-status read waits one second before the next attempt.
2. Each receipt's source version must match the current Tyto state: `HookLookup::Found { available, version }` equal to the receipt's `source_version` for webhooks, or a `RoutineAdmittedRegistration` whose `snapshot_id` matches and whose snapshot matches the projection's filter for messages. Stale receipts are dropped; an unknown webhook source tombstones every projection bound to it.
3. A bounded `RoutineSourcePulse` is built from the receipt (title, URL, body and identity limits; body halved until it fits `ROUTINE_SOURCE_PULSE_MAX_BYTES`). The pulse carries a plain `eventId` — composite channel identity lives only in the claim; the source version never appears on the wire.
4. Each matching projection inserts a claim; a duplicate event id against a final or pending claim loses the insert. Only a definitive non-start (`not_admitted` with a concrete reason, or `not_delivered`) can be rearmed on redelivery of the same event.
5. Each claim dispatches `fireProjectRoutineSource` to the pinned owner; remote calls have a 60-second timeout, local calls do not. The outcome settles the claim to `started`, `not_admitted` (with a typed reason), `not_delivered`, or `unknown`.

The dispatcher caps in-flight settlement at 32. Shutdown signals the dispatcher's watch channel and joins both workers (`RoutineSourceWorkers::stop`); pending claims remain durable and startup recovery marks them `unknown` without re-firing.

### Durable binding, activation and retirement

- **Source activation.** The owner pins the new binding under `HANDOFF_LOCK` + `ADOPT_LOCK`, publishes the announcement outside those locks, and only after the receiver's acknowledgement enables the Flow and trigger. A refused or unreachable activation stays `AwaitingAcknowledgement` with an optional refusal; the 30-second Project worker retries independently.
- **Retirement.** `routine_source_retirements` (owner side) records each release owed. Settlement retries each routine independently (including those without an active binding) and accepts `Released` or `Refused { NotBound | StalePair | NotOwner }`; an unauthorized receiver is settled without a call. Release is not a handoff; it is the owner's journal of what it still owes the receiver.
- **Ordinary handoff.** A normal handoff freezes the payload, sends `adoptProjectRoutine`, waits for `prepared`, then calls `cutover` (`routine_handoff.rs::send_frozen`). Two known limits: a `NotBound` answer to the cutover cancels and then surfaces as `TaskDataInvalid`; reusing a generation after a cancelled handoff can leave stale adoption on the target even after the origin rebinds. A same-generation, higher-revision adoption reply can settle the origin without proof that the receiver cut over.
- **Fallback.** `Create` refused with `AlreadyBound` falls back to `Change`; `Change` refused with `NotBound` falls back to `Create`. The `AlreadyBound` fallback can surface `NotBound`/`NotOwner`.
- **Changed filter.** Restoring a source with the same connection but a changed sender/channel filter is rejected; a new revision is required.

### Webhook credentials

New webhook sources go through the staged-credential path (`utils/credentials.rs::save_hook_new`): a fresh draft is stored under a new keyring reference, supplied to Hooks before the management commit, and only then committed. A failed commit triggers attempted cleanup/compensation that removes the staged secret without touching any prior source. Desktop startup logs failed secret restoration; Accounts does not show that reason.

### Read view and usage

`Actor::list_project_tasks` joins `next_fire_at` (cron only; broadcast and source return none, so neither appears in the masthead or flyover next-run), `dispatch_list_active_executions` (`is_active`), and `latest_routine_job.sql` (newest Parquet landing). The view is built on every read; `list_project_routines.sql` filters `purpose IS NULL`, so the current UI sees only ordinary rows. Purpose rows (such as the retired My Day rows) are invisible to the list; the pre-runtime sweep deletes them by exact purpose match. Activation state (waiting with optional refusal, activating, active) is shown alongside the source.

## Standing workspace intent

Each firing calls `takeoff_inner` (`workspace/hook.rs`), which resolves the parent with `git_head(root)` at takeoff, so every firing starts from the project's current commit. After the execution root is assembled, takeoff broadcasts `ProjectChanged`, so Running refreshes when a run begins. Landing uses the Parquet job-record path unchanged.

## System routine handoff

`HandOffProjectTask` transfers a routine to another machine. Ordinary rows hand off with their optional `eventSelector` and `source`. A target built before `0139` has no `event_selector` field; before `0146` it has no `source_binding`. Move broadcast or source routines only between builds that include them. Placement fields are unchanged.

## What a routine is not

- Not a source of permission sets.
- Not workspace setup — see [Workspace setup](../concepts/workspace-setup.md).

## Related

- [Project domain](project-domain.md) — the owning domain and its privileged surface.
- [Workspace lifecycle](workspace-lifecycle.md) — intent-driven takeoff and landing each firing reuses.
- [Flow workspace hook](flow-workspace-hook.md) — the Aves trait that drives takeoff and landing.
- [Job records](../concepts/job-records.md) — the Parquet record each firing lands.
- [Workshop links and adoption](../concepts/workshop-links-and-adoption.md) — Workshop's revision callers, which pass no selector.
