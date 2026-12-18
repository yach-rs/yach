---
title: User Domain
description: Per-profile bus domain owning identity, unlocks with Sonya's recorded reasons, first-touch progress, and the durable Bill 01 reader that auto-grants Flows on the first qualifying gate decision.
type: architecture
updated: 2026-11-27
references:
  - pkg/hades/src/user/domain.rs
  - pkg/hades/src/user/handle.rs
  - pkg/hades/src/user/messages.rs
  - pkg/hades/src/user/types.rs
  - pkg/hades/src/user/actor.rs
  - pkg/hades/src/user/actor/tests.rs
  - pkg/migrations/0024_user.sql
  - pkg/hades/src/utils/migrations.rs
  - pkg/hades/src/gate/actor.rs
  - pkg/hades/src/gate/actor/tests.rs
  - pkg/hades/src/gate/queries/unlock_candidates.sql
  - pkg/hades/src/gate/types.rs
  - pkg/migrations/0067_gate_quorum.sql
  - pkg/hades/src/ticket/compose.rs
  - pkg/migrations/0090_responses.sql
  - pkg/hades/src/user/queries/list_responses.sql
  - pkg/hades/src/user/queries/list_sticky_notes.sql
  - pkg/hades/src/user/queries/insert_sticky_note.sql
  - pkg/hades/src/user/queries/update_sticky_note.sql
  - pkg/hades/src/user/queries/delete_sticky_note.sql
  - pkg/migrations/0109_sticky_notes.sql
---

User is the per-profile bus domain. One record, cross-project. It holds identity basics, unlocked project views, earned Bills with Sonya's recorded reason and timestamp, per-Bill celebration state, and first-touch progress.

## State model

`UserState` is one JSON row in the singleton `user_state` table (`id=1`).

- `display_name`, `avatar_letter`, `identity_collected` — set through public `setIdentity`. `avatar_letter` must be exactly one non-whitespace character; otherwise `UserError::InvalidInput`.
- `unlocked_views: BTreeSet<ViewKey>` — `Now`, `Flows`, `River`, `Context`, `Terrain`. Once unlocked, a view stays unlocked in every project.
- `visited_views: BTreeSet<ViewKey>` — drives the new-dot indicator.
- `bills: Vec<Bill>` — `Bill { number, reason, earned_at, scene, celebration_shown }`. `scene` is a deterministic blake3 function of `number` and `earned_at`, normalized on the next write for legacy `None`. `BillNumber` (serde camelCase) has eleven variants: `bill01` (Bill 1); legacy `bill02s`, `bill02r`, `bill02c` (kept, no longer earned); `bill02Orientation`, `bill02Approval`; and room Bills `bill03Stages`, `bill03Routines` (Tasks room, alias `bill03Tasks`), `bill03Build`, `bill03Context`, `bill03Terrain`. There is no Bill 04. Only `Bill02Approval` maps to `BillUnlock::View`, unlocking all five `ViewKey`s. Every other Bill unlocks no view. See [Onboarding journey](onboarding-journey.md#bills-and-access-current).
- `first_touch: FirstTouch` — `provider_connected`, `existing_profile_observed`, `finished`, `welcome_session_id`, `selected_provider`, `project_id`. **Configuration is not connection**: a provider in the `discuss` Config section is configured; only a recorded live welcome session counts as connected.
- `day_briefing: Option<DayBriefing>` (`#[serde(default)]`) — see [Day briefing](#day-briefing).

`DiscussSessionId` is typed (from `corv`). Malformed persisted identity fails deserialization as a typed error rather than counting as incomplete progress.

## Public vs privileged operations

`UserSudoService` is generated from `UserRequestPayload`.

- **Public (agent MCP, Sonya's tools):** `getUserState`, `setIdentity`, `grantEverything { reason }`, `recordProviderConnected`, `recordWelcomeSession`, `selectFirstTouchProvider`, `recordFirstTouchProject`, `recordExistingProfile`, `finishFirstTouch`, `saveDayBriefing`. `grantUnlock` is retired. `grantEverything` is a public variant with no `#[privileged]`; only its dispatch re-export is `qa`-gated, and it grants the legacy `02s/02r/02c` that keep tabs open. This is an open risk: [Onboarding journey](onboarding-journey.md#evidence-limits-and-accepted-no-fix-items). `grantOrientation` and `setFirstTouchTaskContext` reach the actor only as `VerifiedSonya`, from the chief-of-staff Application session.
- **Privileged (`#[privileged]`, `#[serde(skip)]`):** `MarkCelebrationShown`, `MarkViewVisited` (application bookkeeping), and `AwardRoomBill`.

`saveDayBriefing` has no principal check: any application-MCP agent session and any authenticated admitted peer can call it. It writes only the briefing record, with no unlock, gate, or custody authority.

## Automatic approval Bill

The approval Bill (`bill02Approval`) is the one unlock granted automatically. It opens every project view and Workshop tab. Bill 1 is granted by `FinishFirstTouch` on OK and unlocks nothing.

The predicate: the earliest durable gate decision whose kind is `Approval`, or `Override` on a just-do-it stage. `Decline` never qualifies. On a just-do-it ticket, Approve takes the override path, so the row is `Override` with the durable just-do-it marker; on an ordinary ticket it is `Approval`.

- `Actor::qualifying_decision` pages `GateSudoService::list_unlock_candidates` (`gate_decisions WHERE signer = 'user' AND kind IN ('approval','override')`, cursor-advancing).
- `Override` narrows through `TicketSudoService::is_just_do_it_stage`.
- Votes are not decisions. `gate_votes` holds direct user votes on `UserOpen` stages; quorum stages refuse votes, and their evidence is the gate debate. Only the legacy decision ledger supplies unlock candidates, so a vote never qualifies the first-touch check.

On `GetUserState`, the actor runs `qualifying_decision` before opening the database, then loads state in a transaction. A qualifying decision calls `grant_first_approval`, which is idempotent and sets `celebration_shown` when views were already unlocked. It writes only on change, commits, then sends `UnlockChanged { views, bills: [bill02Approval] }` only if the approval Bill was newly granted; other changes send `StateChanged`.

The live wake is `GateBroadcast::DecisionRecorded`, which triggers reconcile. The broadcast is not durable, so each `GetUserState` replays qualifying decisions and grants idempotently. The read-only query `ListUnlockCandidates` (`gate/queries/unlock_candidates.sql`, rowid-paged, limit 128) backs this.

Room Bills (`bill03*`) are awarded by `AwardRoomBill`, reached from Workshop. They never gate access. See [Workshop room Bills](../concepts/workshop-room-bills.md).

## Day briefing

`saveDayBriefing` stores `DayBriefing { saved_at, greeting, waiting, waiting_note, moved, handled }` as latest-only state. The actor stamps `saved_at`; a clock failure returns `UserError::Clock`. Validation (`validate_day_briefing`) rejects, with `InvalidInput`: `greeting` outside 1–2,000 or `handled` outside 1–4,000 characters; `waiting_note` over 400 or non-empty exactly when `waiting` is empty; more than 20 waiting or 40 moved rows; and any row with an empty or oversize summary (1–400), id (≤128) or `stage_number` 0. Each waiting row binds `ticket_id`, `stage_number` and `execution_id`, so the overlay refuses to act on another stage. A successful save emits `StateChanged`.

## Saved responses and sticky notes

- **Saved responses** (`saved_responses`, `0090_responses.sql`): machine-local; `listSavedResponses`, `createSavedResponse`, `updateSavedResponse`, `deleteSavedResponse` are public. Blank name or message is rejected (`ResponseNameBlank`, `ResponseMessageBlank`). The source session (typed id plus title snapshot) is fixed at creation; updates write only `name`, `message`, `updated_at`. Unparseable or half-present source returns `ResponseDataInvalid`. `readLocalAvatar` is public; `setLocalAvatar` (takes a path) is privileged.
- **Sticky notes** (`sticky_notes`, `0109_sticky_notes.sql`, registered as queue version 110; version 109 is a different migration with the same file number): public `list/create/update/deleteStickyNote`. Blank bodies are rejected (`StickyNoteBlank`); bodies are stored verbatim. Ids are `AUTOINCREMENT`, so never reused. List is newest first; create returns the `last_insert_rowid()` id with no read-back. `Debug` redacts note text. `StickyNotesChanged` follows each successful write only.

## Broadcasts

- `StateChanged` — profile or first-touch progress changed.
- `UnlockChanged { views, bills }` — an unlock was committed; the shell uses it to enable tabs and trigger celebrations.
- `StickyNotesChanged` — a note changed.

Sends are best-effort; persistence is authoritative.

## Storage

`user_state` is a singleton table (`id INTEGER PRIMARY KEY CHECK (id = 1)`, `state TEXT NOT NULL`), created by `0024_user.sql` through the ordered migration queue in `utils/migrations.rs` (`__yach_migrations`).

## First touch

Generation guards on `FirstTouch` transitions:

- `SelectFirstTouchProvider` — a changed provider clears `provider_connected` and `welcome_session_id`, then records the selection.
- `RecordWelcomeSession` — requires matching `selected_provider`; a changed session clears `provider_connected`.
- `RecordProviderConnected` — requires matching `selected_provider` and `welcome_session_id`.
- `FinishFirstTouch` — requires matching provider, session and `project_id`, connected provider, and identity; sets `finished` and grants Bill 1.
- `RecordFirstTouchProject` — requires a non-empty `project_id` and `finished` false.

Any mismatch returns `FirstTouchStale`, a retry boundary rather than a data failure.

Boot (`shell/view.rs`, around lines 694–730) reads `GetUserState` and decides in order: `first_touch.finished` → proceed; a recorded `selected_provider` → `start_welcome(provider)`; otherwise the provider screen. A failed read is a separate failed state. `provider_connected` is not consulted.

## Accepted unresolved

- The automatic approval reader path has no end-to-end actor test. Unit tests cover the `qualifies` predicate, manual grants, persistence and stale-provider handling; the paged walk, the `is_just_do_it_stage` call and the commit-then-broadcast sequence are source-verified only. Gate-side SQL is covered by `unlock_candidates_are_bounded_ordered_and_exclude_declines`.
- The live path through the welcome screen, a real `DecisionRecorded` broadcast and the celebration overlay has not been exercised in native QA.

## Related

- [Gate domain](gate-domain.md) · [Ticket domain](ticket-domain.md) · [Ticket canvases](../concepts/ticket-canvases.md) · [Overlay lifecycle](overlay-lifecycle.md) · [Project sharing](project-sharing.md)
