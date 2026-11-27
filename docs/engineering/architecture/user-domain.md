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

User is the per-profile bus domain. One record, cross-project. Holds the user's identity basics, the set of unlocked project views, the durable earned Bills with Sonya's recorded reason and timestamp, the per-Bill celebration-shown flag, and the first-touch progress needed by the shell.

## State model

`UserState` is a single JSON row in the singleton `user_state` table (`id=1`). Fields:

- `display_name`, `avatar_letter`, `identity_collected` — captured during first touch through the public `setIdentity` op. `avatar_letter` must be exactly one non-whitespace character; invalid input returns `UserError::InvalidInput`.
- `unlocked_views: BTreeSet<ViewKey>` — `Now`, `Flows`, `River`, `Context`, `Terrain`. Once unlocked, a view stays unlocked in every project.
- `visited_views: BTreeSet<ViewKey>` — drives the new-dot indicator on newly unlocked tabs.
- `bills: Vec<Bill>` — each `Bill { number, reason, earned_at, scene, celebration_shown }`. `scene: Option<BillScene>` is the retained artwork: `Bill01` is `Welcome`; others are a deterministic blake3 function of `number` and `earned_at` only, assigned on grant. A legacy `None` is normalized to the same value on the next user-state write, and `Bill::scene()` returns the stored value or that deterministic assignment. `BillNumber` has nine variants: `Bill01`, `Bill02s`, `Bill02r`, `Bill02c`, and the five Workshop room Bills `Bill03Stages`, `Bill03Tasks`, `Bill03Publication`, `Bill03Context`, `Bill03Terrain`. `unlock()` maps Bill01→Flows, Bill02s→Context, Bill02r→River, Bill02c→Terrain, and each `Bill03*` to its `WorkshopRoom`. There is no Bill 04 variant. The `grant` function also inserts `ViewKey::Now` when granting any Bill other than Bill01, so the first Bill 02 unlocks both its primary view and Now. Any non-Bill01 grant also recomputes `identity_collected` from whether `display_name` and `avatar_letter` are both set.
- `first_touch: FirstTouch` — independent facts: `provider_connected`, `existing_profile_observed`, `finished`, `welcome_session_id: Option<DiscussSessionId>`, `selected_provider`, `project_id`. **Configuration is not connection.** A provider entry in the `discuss` Config section is "configured"; only a recorded live welcome session is evidence of "connected".

`day_briefing: Option<DayBriefing>` (`#[serde(default)]`) is the latest-only saved My Day briefing; see [Day briefing](#day-briefing).

`DiscussSessionId` is typed (from `corv`); the persisted form is validated at deserialization, so malformed stored identity surfaces as a typed failure rather than silently counting as incomplete progress.

## Public vs privileged operations

`UserSudoService` is generated from `UserRequestPayload`. Two tiers:

- **Public (agent MCP, Sonya's tools):** `getUserState`, `setIdentity`, `grantUnlock { bill, reason }`, `grantEverything { reason }`, `recordProviderConnected`, `recordWelcomeSession`, `selectFirstTouchProvider`, `recordFirstTouchProject`, `recordExistingProfile`, `finishFirstTouch`, `saveDayBriefing`. `saveDayBriefing` has no principal check in this domain: any agent session with application MCP enabled, and any authenticated admitted peer, can call it. It writes only the briefing record, with no unlock, gate, or custody authority. The unlock authority is Sonya's — she grants Bills with her reason, and the reason is durably recorded alongside the Bill.
- **Privileged (`#[privileged]`, `#[serde(skip)]`):** `MarkCelebrationShown`, `MarkViewVisited`. These are application-owned bookkeeping — not an agent action — so they are sudo-only. The shell's celebration overlay and new-dot tracking call these after display.

The F10 reviewer proposal to move the onboarding bookkeeping ops (`recordProviderConnected`, `recordWelcomeSession`, `recordExistingProfile`, `finishFirstTouch`) to privileged was **declined by the user**: these are progress records, not authentication or security boundaries.

## Automatic Bill 01: the durable reader

Bill 01 / Flows is the one unlock Yach grants automatically, on the user's first qualifying gate decision. The predicate: **the earliest durable gate decision whose kind is `Approval`, or whose kind is `Override` on a just-do-it stage.** `Decline` never qualifies. On a just-do-it ticket the user's Approve takes the override path, so the gate decisions row has kind `Override` with the durable just-do-it marker; on an ordinary ticket it records `Approval`.

`Actor::qualifying_decision` reads via `GateSudoService::list_unlock_candidates(ListUnlockCandidatesInput { after })`, which queries `gate_decisions WHERE signer = 'user' AND kind IN ('approval', 'override')` (the SQL excludes Decline at the query level), paging through candidates with cursor advancement. For each:

- `Approval` → qualifies immediately.
- `Override` → narrow via `TicketSudoService::is_just_do_it_stage`; qualifies only when the stage is the durable just-do-it marker.
- `Decline` is excluded by the SQL, so the reader never advances over one; the `Decline` match arm is a defensive no-op.

Votes are not decisions. The Gate keeps the user's and the agents' YES/NO **votes** in `gate_votes` — the ledger a quorum policy counts — while `gate_decisions` holds the user's `approval`, `decline` and `override` decisions. This reader walks decisions, so a vote cast for a quorum policy is not by itself a qualifying approval.

A `no` vote never closes a ticket. It withdraws that reviewer's possible approval, so a rule is only blocked once the remaining possible approvals can no longer reach its threshold — one `no` in a one-of-three rule still leaves two. When the policy as a whole can no longer be satisfied the gate reads as blocked, the ticket holds the stage and the chief of staff is asked to reconcile it. Ending a ticket's remaining work is the user's `CancelTicket` action, not a vote.

When `GetUserState` runs, the actor first runs `qualifying_decision` (before opening the database), then loads state in a transaction; if a qualifying decision exists, it calls the shared `grant` function (a no-op when Flows is already unlocked), writes only if state changed, commits, then sends `UserBroadcast::UnlockChanged { views: [Flows], bills: [Bill01] }` only when Bill 01 was newly granted in that call. A state change without a new Bill 01, such as scene normalization, sends `StateChanged` instead. The `UnlockChanged` broadcast is the shell's single source for enabling tabs and triggering the Bill 01 celebration.

**Live + durable.** The broadcast is not durable — a crash between decision and grant could lose the live notification — so the reader runs again on every `GetUserState`. Per source, a missed broadcast or restart does not by itself drop the unlock: each `GetUserState` replays qualifying decisions and grants idempotently (this path has no direct test, see Accepted unresolved). This is Yach-side reconciliation through a new read-only Gate query `ListUnlockCandidates` (added in this work, `pkg/hades/src/gate/queries/unlock_candidates.sql`, paginated by rowid with a fixed limit of 128) and the existing `TicketSudoService::is_just_do_it_stage` reader.

Active room Bills (`Bill03*`) are earned by `AwardRoomBill` after Workshop verifies durable evidence. Sonya may also grant them on the user's request through `grantUnlock` or `grantEverything`. The former Routines Bill is retained only in saved history and is no longer awarded. See [Workshop room Bills](../concepts/workshop-room-bills.md).

## Day briefing

`saveDayBriefing` (public mutation) stores `DayBriefing { saved_at, greeting, waiting, waiting_note, moved, handled }` as latest-only state. The input carries no timestamp; the actor stamps `saved_at` in seconds and returns `UserError::Clock` if the clock fails.

Validation (`validate_day_briefing`) returns `UserError::InvalidInput` when:

- `greeting` is outside 1–2,000 characters, or `handled` outside 1–4,000.
- `waiting_note` exceeds 400 characters, or is non-empty exactly when `waiting` is empty.
- A waiting row has an empty or oversize summary (1–400), an empty or oversize `project_id` or `ticket_id` (≤128), or `stage_number` 0.
- A moved row has an empty or oversize summary (1–400) or an empty or oversize `project_id`.
- There are more than 20 waiting rows or more than 40 moved rows.

Each waiting row binds `ticket_id`, `stage_number`, and `execution_id`, so the overlay can refuse to act on a different stage. A successful save emits `StateChanged`.

## Saved responses

A machine-local personal library of reusable messages, stored in `saved_responses` (`pkg/migrations/0090_responses.sql`). Operations `listSavedResponses`, `createSavedResponse`, `updateSavedResponse` and `deleteSavedResponse` are public, so agents reach them through RPC and MCP like any other User operation. `readLocalAvatar` is public too; only `setLocalAvatar`, which takes a filesystem path, stays privileged.

- Blank name or message is rejected owner-side (`ResponseNameBlank`, `ResponseMessageBlank`).
- The source session is a typed `DiscussSessionId` plus a title snapshot, set at creation. Updates write only `name`, `message` and `updated_at`, so the source stays fixed.
- Listing parses stored ids and source fields; an unparseable id, or a source with only one of id and title, returns `ResponseDataInvalid`.

## Sticky notes

Machine-local personal Markdown notes, kept outside `user_state`. Storage is the `sticky_notes` table (`id INTEGER PRIMARY KEY AUTOINCREMENT`, `markdown TEXT NOT NULL`) created by `pkg/migrations/0109_sticky_notes.sql`. That file is registered as queue version 110 in `utils/migrations.rs`; version 109 is a different migration with the same file number.

- **Operations:** `listStickyNotes`, `createStickyNote`, `updateStickyNote`, `deleteStickyNote`. All are public User operations under normal bus authorization. Machine-local storage is not an access control.
- **Validation:** create and update reject a body that is blank after trimming (`StickyNoteBlank`); otherwise the body is stored verbatim. Update and delete of a missing id return `StickyNoteNotFound`.
- **Identity:** `AUTOINCREMENT` means a deleted id is never reused.
- **Order:** list returns newest first (`ORDER BY id DESC`).
- **Create return:** the id comes from `last_insert_rowid()` on the connection that inserted the row, and the note is built from the request body. There is no `RETURNING` and no read-back.
- **Update:** writes only `markdown`.
- **Redaction:** `StickyNote`, `CreateStickyNote` and `UpdateStickyNote` print `<redacted>` in `Debug`, so note text stays out of logs.
- **Broadcast:** `UserBroadcast::StickyNotesChanged` follows each successful create, update or delete. A failed write sends nothing.

## Broadcasts

Three events:

- `StateChanged` — the profile or first-touch progress changed.
- `UnlockChanged { views, bills }` — an unlock was committed; carries the exact views and Bills that changed, so the shell can enable specific tabs and trigger specific celebrations without re-reading the whole state.
- `StickyNotesChanged` — a sticky note was created, updated or deleted. Sent only after a successful write.

Broadcast sends are best-effort (return ignored); persistence is authoritative.

## Storage

`user_state` is a singleton table (`id INTEGER PRIMARY KEY CHECK (id = 1)`, `state TEXT NOT NULL`). Created by `pkg/migrations/0024_user.sql`, applied through the centralized ordered migration queue in `pkg/hades/src/utils/migrations.rs` (`__yach_migrations`).

## First touch

The shell's first-touch state machine consults `FirstTouch` at boot. The state transitions enforce generation guards:

- `SelectFirstTouchProvider` — if the provider differs from the recorded `selected_provider`, clears `provider_connected` and `welcome_session_id`, then records the new selection.
- `RecordWelcomeSession` — requires matching `selected_provider`. If the session differs from the recorded `welcome_session_id`, clears `provider_connected`. Records the new session.
- `RecordProviderConnected` — requires matching `selected_provider` AND `welcome_session_id`. Sets `provider_connected = true`.
- `FinishFirstTouch` — requires matching `selected_provider`, `welcome_session_id`, AND `project_id`. Sets `finished = true`. Any mismatch returns `FirstTouchStale`.
- `RecordFirstTouchProject` — requires `project_id` is non-empty and `finished` is false. Records the project.

The shell's boot state machine:

The shell reads `GetUserState` at boot (`shell/view.rs`, around lines 694-730) and decides in this order:

- `first_touch.finished` → finished; the app proceeds as shipped.
- Otherwise, a recorded `selected_provider` → `start_welcome(provider)`, regardless of `provider_connected`.
- Otherwise (no selected provider) → provider screen.
- A failed read or failed task is a separate failed state, not treated as pending progress.

`provider_connected` is not consulted by this boot decision.

`FirstTouchStale` is returned when the recorded provider, session, or project no longer match the operation's inputs; callers treat it as a retry boundary, not a data failure.

## Accepted unresolved

- **The automatic Bill 01 reader path is untested end-to-end.** The actor tests in `actor/tests.rs` cover the pure `qualifies` predicate (`approval_is_unconditional_and_only_marked_override_qualifies`), manual grants, persistence, first-touch state-machine transitions and stale-provider handling. None of them runs `qualifying_decision` against an actual `GateSudoService` reader, so the paged-cursor walk, the `is_just_do_it_stage` narrowing call, the commit-then-broadcast sequence, and the idempotent auto-grant have no direct actor-level test. The Gate-side SQL contract — bounded, ordered, declines excluded — is covered by the Gate actor test `unlock_candidates_are_bounded_ordered_and_exclude_declines`. The reader path is source-verified but not runtime-exercised.
- The live end-to-end path through the shell's welcome screen, the actual Gate `DecisionRecorded` broadcast, and the celebration overlay has **not been exercised in native QA**. The provider screen was reached; later onboarding was blocked by the installed-harness discovery gap (review-01 F1 NO FIX).

## Related

- [Gate domain](gate-domain.md) — the `DecisionRecorded` broadcast source and `ListUnlockCandidates` reader.
- [Ticket domain](ticket-domain.md) — `IsJustDoItStage` and the durable just-do-it marker.
- [Ticket canvases](../concepts/ticket-canvases.md) — the unlocked canvas surfaces that appear once views unlock.
- [Overlay lifecycle](overlay-lifecycle.md) — the celebration overlay coordinated by the existing manager.
- [Project sharing](project-sharing.md) — personal-chain initialization feeds sharing; see its chains section.
