---
title: My Profile and My Day
description: Built architecture of the Myself page, root rotation dialog, All Bills album, and My Day overlay, with their user-domain, system-task, and shell support.
type: architecture
updated: 2026-12-10
references:
  - pkg/zeus/src/profile/mod.rs
  - pkg/zeus/src/profile/myself.rs
  - pkg/zeus/src/profile/rotation.rs
  - pkg/zeus/src/profile/all_bills.rs
  - pkg/zeus/src/profile/my_day.rs
  - pkg/zeus/src/profile/my_day/sticky_notes.rs
  - pkg/zeus/src/profile/my_day/sticky_notes/view.rs
  - pkg/zeus/src/profile/my_day/sticky_notes/folding.rs
  - pkg/zeus/src/profile/my_day/sticky_notes/adapters.rs
  - pkg/zeus/src/application/components/rotation.rs
  - pkg/zeus/src/application/components/bill_art.rs
  - pkg/hades/src/labels/profile.rs
  - pkg/hades/src/labels/my_day.rs
  - pkg/zeus/src/application/labels/celebration.rs
  - pkg/zeus/src/application/shell/view.rs
  - pkg/zeus/src/application/shell/interaction.rs
  - pkg/zeus/src/application/shell/launch.rs
  - pkg/zeus/src/application/shell/last_view.rs
  - pkg/zeus/src/application/shell/workspace.rs
  - pkg/zeus/src/application/overlays/manager.rs
  - pkg/zeus/src/application/overlays/coordinator.rs
  - pkg/zeus/src/application/overlays/workspace_selector.rs
  - pkg/zeus/src/config/settings/identity.rs
  - pkg/hades/src/user/types.rs
  - pkg/hades/src/user/actor.rs
  - pkg/hades/src/user/messages.rs
  - pkg/hades/src/project/my_day_routine.rs
  - pkg/hades/src/project/routines.rs
  - pkg/hades/src/project/routine_handoff.rs
  - pkg/hades/src/project/workspace/intent.rs
  - pkg/hades/src/project/queries/list_project_routines.sql
  - pkg/hades/src/project/agent_project.rs
  - pkg/poseidon/src/desktop/application.rs
  - pkg/migrations/0068_system_task_purpose.sql
---

Built architecture for the profile surfaces. Designs and scope: [1009 My profile PRD](../../product/planning/03.ready/1009-my-profile/prd.md). Where the PRD and code differ, this page follows the code. Compilation and unit tests do not establish native appearance; native GPUI behavior has not been live-QA'd.

## Surfaces and owners

| Surface | Source | Reads or owns |
|---|---|---|
| Myself page | `profile/myself.rs` | Five independent source reads (see below) |
| Rotation dialog | `profile/rotation.rs` | Frame and six step descriptions; calls `rotate_root` |
| Shared wrapping decisions | `application/components/rotation.rs` | Row state, masked inputs, decision assembly |
| All Bills | `profile/all_bills.rs` | Right flyover over `GetUserState` |
| My Day | `profile/my_day.rs` | Left overlay over the saved briefing, ticket reads, reply bridge |
| Bill art | `application/components/bill_art.rs` | `BillScene` to `pkg/content/logos/bill/` path |
| Briefing task | `project/my_day_routine.rs`, `project/routines.rs` | Singleton provisioning |

## Myself page

Each source is a separate `Load<T>` (`Loading | Ready | Failed`) under one generation counter:

- **User state:** `dispatch_get_user_state` (name, avatar letter, Bills, selected provider).
- **Root state:** `EnclaveManagementService::read_root_state` (status and mechanisms).
- **Certified machines:** `read_certified_machines`, keyed by the user's `public_id`.
- **Sonya key:** `read_sonya_public_key`.
- **Machine status:** `dispatch_read_machine_status`.

The page does not call `GetUserPublicIdentity`, whose internal Enclave read would fail the whole response. An unavailable source affects only its own region.

**Refresh.** The page holds one `DomainServices::subscribe()` receiver. It refreshes on `User::StateChanged`, `User::UnlockChanged`, `Enclave::RootStateChanged`, any `Machine` broadcast, and `Lagged`. It also refreshes on `select_myself` and on `HostEvent::Dismissed` while the Myself workspace is active, so returning from Settings re-reads without polling.

**Trust tree.** A local card and one branch per admitted remote machine hang from a rail. A branch reads "certified" when a certified binding matches the machine key. Otherwise it reads Loading or the unavailable label. Below three branches (local plus remote), they share one row with the pair branch. At three, the machines take one row and the pair branch a second. Beyond three, branches wrap into rows of three and the pair branch takes its own row. "Pair another machine" sits on a dashed branch that opens Settings.

**Keys box.** Local rows come from the real root mechanisms, with the lock icon open only when the root is `Unlocked`. The machine-local Sonya key row reads "certified by you". Remote cards show the user's wrapping as Unavailable. Every Rotate and Revoke control is disabled with an explanation, because no per-wrapping or agent-key operation exists in the Enclave request set. "Add key wrapping" appears only on the local card and opens Settings, which owns both add flows.

**Credentials.** Every card shows the Unavailable treatment. Yach holds no tool-login facts and does not scan for them. "No credentials" is never shown, because no known-empty inventory exists.

**Identity line.** Shows the display name, avatar letter, and `first_touch.selected_provider`, or Unavailable. The root fingerprint is the first 8 bytes of the root public key, or the rootless label.

**Bills share.** The three most recent earned Bills, ordered by `(earned_at, index)` with index as a tiebreak only. The count is the number of distinct earned Bill numbers. Zero earned shows "No Bills earned yet". "All Bills" emits an event the shell turns into `Overlay::AllBills`.

**Footer.** "Rotate my root key" is enabled only when `rotation_availability` passes. Otherwise it is disabled with the reason. The personal-chain link is not built.

## Root rotation

`profile/rotation.rs` owns the frame: the six design steps as description text, the unlock, restart, and confirm notes, the shared decisions body, and Cancel / Rotate root key. The step labels are text only. No step is marked complete.

- **Guards:** `rotation_availability` rejects busy, non-`Unlocked`, and empty-mechanism states. `open_rotation_dialog` also refuses when a dialog is already active.
- **Submit:** `RotationDecisions::take_decisions` assembles the decisions. The dialog sends `rotate_root` through the Tokio runtime. Success shows the restart-required text and a quit action, and emits `RotationCompleted` so the page refreshes. A typed failure shows the error and keeps the dialog actionable.
- **Shared body:** `components/rotation.rs` owns row state and decision assembly only. Dialog lifecycle, the `rotate_root` call, and secret dropping remain with each parent. Settings `identity.rs` uses the same body.

`rotate_root` performs mechanism decisions, successor wrapping, certificate staging and promotion, and retirement. It does not record personal or project chains and does not rewrap historical records. The dialog does not claim otherwise.

## All Bills

`Overlay::AllBills` is a right flyover, 40% of the window width clamped to 540–800 px, over a dimmed backdrop. It reads `GetUserState` and refreshes on `StateChanged`, `UnlockChanged`, and `Lagged`.

- **Album:** ten fixed slots: 01; 02s, 02r, 02c; five Workshop 03s; 04. Earned slots show the retained scene through `bill_art_path(bill.scene())`. Unearned slots are dashed outlines with the number only.
- **Selection:** opening selects the latest earned Bill by `(earned_at, index)`. Clicking a stamp selects it.
- **Bill 04 is always unearned.** The domain `BillNumber` enum has no 04 variant, so the 04 slot can never show an earned stamp.
- Small album stamps show no earned date (accepted gap below).

## My Day

`Overlay::MyDay` is a left overlay, 46% of the window width clamped to 540–760 px, over a dimmed backdrop. It opens by the `ToggleMyDay` command (`secondary-j`) or by pointer reach into the left-edge reveal zone, through `OverlayManager::update_pointer`.

**Content.** `GetUserState.day_briefing` is the only briefing source. Project names come from `ListProjects`. With no saved briefing the body shows "No briefing yet". The overlay never generates a briefing on open.

- **Waiting rows.** Each row carries the exact `ticket_id`, `stage_number`, and `execution_id` saved by Sonya.
  - *Approve* re-reads the ticket with `get_ticket_detail` at click time. It proceeds only if the ticket's project and ID match, the current stage's `stage_number` and `execution_id` match the saved row, and `gate_controls` allows approval. It then calls `approve_stage` with the saved execution ID. Otherwise the row becomes Stale or Failed.
  - *Look into it* re-reads the ticket. On a match it opens the ticket flyover and dismisses My Day; otherwise the row becomes Unavailable.
- **Moved rows.** A known project name opens that project's flyover and dismisses. An unknown project shows its ID with "project unavailable".
- **Row state** is held in memory per `(index, execution_id)` and is not persisted.

**Reply bar.** Replies continue Sonya's existing project conversation:

1. `ensure_sonya_project(roots: &ProfileRoots)` resolves the local Sonya project. It does not use `UserState.sonya_project_id`, which may hold an imported id.
2. Provider: `project_sonya_provider` (a read of the legacy `project_sonya_sessions` table), else `first_touch.selected_provider`, else a `NoProvider` notice.
3. `dispatch_ensure_sonya_scope_session` for the application scope, then `dispatch_load_session` (metadata only).
4. `bridge.is_harness_driven(id)`. If true, the reply is **read-only** and no reconnect happens.
5. Otherwise `DiscussBridge::reconnect_saved_session`, shared with ChatPage.
6. The session is live only when its snapshot `is_ready`.

Attach failures are typed `ReplyIssue` values and offer Retry. Sends go through `bridge.send_user_turn`.

## My Day tabs

My Day has **Briefing** (default, with the reply bar) and **Sticky notes** tabs. The notes tab reads its own list through `ListStickyNotes`, so a missing or failed briefing never blocks notes, and a notes failure never blanks the briefing. Source: `sticky_notes.rs` (state, IO, editor), `sticky_notes/view.rs`, `folding.rs`, `adapters.rs`.

- **Reads.** One list read is in flight. A request during a read sets one dirty flag, and one re-read runs after completion. Deselecting the tab clears the dirty flag; reselecting reads again.
- **Epoch.** A successful write or a not-found result advances the read epoch before refresh. A read publishes only while its epoch is current, so a stale list never overwrites a newer one.
- **Triggers.** `StickyNotesChanged` refreshes notes only. `Lagged` refreshes both. `MyDay::reopen`, called by the overlay manager when My Day is shown again, refreshes the briefing and, when the notes tab is selected, the notes. Reopen and the bus watch are separate paths.
- **Editing.** One editor (add or edit) and one delete confirmation at a time, with one write in flight. Save is disabled for blank text. Save, delete and not-found failures show inline and keep the draft. A failed list read shows a retry action.
- **Folding.** Computed once per note when notes are read, never in `render`:

```rust
let fold_end = match fold_note(&note.markdown) {
    NoteFold::Folded(excerpt) => Some(excerpt.len()),
    NoteFold::Full => None,
};
// render, when not expanded: note.markdown.get(..fold_end)
```

  Parsing uses GFM plus math constructs. A note folds at the start of its third top-level block. It shows in full for two or fewer blocks, when any reference definition exists, on parse failure, or when a block has no position.
- **Safe rendering.** Markdown images never resolve (`safe_image_source`). Links open only `http` and `https`, and only on explicit activation: left or middle click, keyboard, or a touch that is not a long press.

## Sonya briefing task

`project/my_day_routine.rs::ensure_my_day_task` provisions the task. It runs at startup (`pkg/poseidon/src/desktop/application.rs`, spawned after the backend starts) and when first touch completes (`pkg/zeus/src/onboarding/launch.rs`). Both callers log errors; neither calls a shell invalidation.

**Inputs.**

- Project: the local Sonya project from `ensure_sonya_project`.
- Provider: as above. If neither source exists, the call returns `false` and retries on the next run.
- Schedule: `daily_schedule()` converts today's 08:00 local time to a UTC five-field cron (`M H * * *`) at provisioning time. If 08:00 does not exist today (a DST spring-forward gap), it uses 09:00 local instead.
- Definition: one `AgentNode` (`chief-of-staff`, `application_mcp_enabled: true`, `max_turns 40`, `max_tool_calls 80`, `max_duration_secs 900`), runtime `max_ticks 20`, `max_duration_ms 900000`. The seed prompt lives in `labels/my_day.rs`.

**Timezone limit.** The Aves cron checkout has no timezone field: a search for `timezone` in `aves/crates/aves/src/flow` finds none. The schedule is fixed UTC. A DST change therefore shifts the local firing hour. A provisioned task keeps its schedule (only its standing root is repaired), so the shift persists until the row is changed by hand. This is the accepted limitation; a timezone-aware cron is not built.

**Singleton ensure** (`project/routines.rs::ensure_system_task`, serialized by `SYSTEM_TASK_LOCK`):

1. Read by `(project_id, purpose)`.
2. If absent, reserve with `INSERT OR IGNORE`, pinning `flow_id` and `trigger_id`, then re-read. An existing row's identity wins.
3. If `provision_state = 'provisioned'`, repair the standing root and return `Existing`. A deliberately disabled completed task is left alone. The current binding is canonicalized first (`HandedOverProjectRoot::new` in `ensure_my_day_task`); an invalid binding returns an error and no repair runs. `WorkspaceIntent::repair_project_root` then compares the stored raw `project_root` string with that canonical root. It updates only the `project_root` of an existing Project-sourced intent that differs, creates the intent if absent, and leaves a recorded-root intent, an equal root, and the enablement, identifiers and schedule unchanged. It does not load the old path, so a missing old folder is replaced.
4. Ensure the flow (get, or create with the pinned id).
5. Ensure the row's own trigger, created disabled if absent. Other triggers on the flow are never touched.
6. `WorkspaceIntent::ensure`, which creates only if absent and verifies the retained identity.
7. `dispatch_set_enabled(true)` on the flow.
8. Enable the owned trigger last.
9. Mark `provision_state = 'provisioned'`.

Migration `0068_system_task_purpose.sql` adds nullable `purpose` and `provision_state` columns and a partial unique index on `(project_id, purpose) WHERE purpose IS NOT NULL`. Ordinary rows keep NULL purpose and are unaffected.

**Visibility and handoff.**

- `queries/list_project_routines.sql` shows a row only when `purpose IS NULL OR provision_state = 'provisioned'`. Ordinary broken rows still reach the existing error path.
- `HandOffProjectTask` refuses the My Day purpose with `ProjectError::SystemTaskHandoffUnavailable` (`project/routine_handoff.rs`). The task is machine-local, so its semantics cannot be carried across machines. The receiving machine provisions its own.

## Shell wiring

- `Workspace::Myself` is a switcher choice. Order: Machine · Agents · Myself · Terminal · Workshop (`WorkspaceChoice::ALL`).
- Shortcuts: Myself `ctrl-5`; Terminal `ctrl-3` unchanged; `ctrl-4` is unassigned; the product reserves it for the future Workshop command (no code reserves it).
- `last_view.rs` maps Myself to `None`, so Myself is never restored on relaunch.
- `Overlay::AllBills` and `Overlay::MyDay` are retained surfaces with transition arms in `overlays/coordinator.rs`. One overlay at a time is unchanged.
- Myself emits `AllBills`, `Settings`, and `CommandPalette` events. The shell maps them to the corresponding overlays.

## Known gaps (user-accepted, no fix)

- **F2:** an approval row can remain Pending if My Day refreshes while Approve is in flight. Row state is in memory and refresh does not reconcile it.
- **R1:** a bound reply session that fails after attach shows no Retry, and is not reconnected when the overlay reopens.
- **A1:** small album stamps show no earned date. Only the selected Bill shows one.
- **Rotation steps 2 and 5** are described in the dialog but not performed by `rotate_root`. Their text is explanatory, not evidence.
- **Timezone:** a DST change shifts the briefing hour until the task is changed by hand (see above).
- **Tests:** root repair has in-process tests in `workspace/intent.rs`. No tests cover the user state scenes, the system-task ensure that calls the repair, or the list predicate.
- **Native QA:** no live native GPUI check has been run. Browser mocks are not native verification. My Day launch-to-save could not be exercised, so the root repair has no live evidence.

## Related

- [Sonya and the profile](../concepts/sonya-and-the-profile.md) — how the pieces fit together.
- [User domain](user-domain.md) — Bills, scenes, and `saveDayBriefing`.
- [Project routines](project-routines.md) — the substrate behind the routines the briefing uses.
- [Enclave domain](enclave-domain.md) — root state, mechanisms, and rotation.
- [Overlay lifecycle](overlay-lifecycle.md) — retained overlays and transitions.
