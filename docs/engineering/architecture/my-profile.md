---
title: My Profile
description: Built architecture of the Myself page, root rotation dialog, All Bills album, and the Sticky Notes flyover, with their user-domain and shell support.
type: architecture
updated: 2026-12-29
references:
  - pkg/zeus/src/profile/mod.rs
  - pkg/zeus/src/profile/myself.rs
  - pkg/zeus/src/profile/rotation.rs
  - pkg/zeus/src/profile/all_bills.rs
  - pkg/zeus/src/profile/commands.rs
  - pkg/zeus/src/profile/sticky_notes.rs
  - pkg/zeus/src/profile/sticky_notes/notes.rs
  - pkg/zeus/src/profile/sticky_notes/notes/view.rs
  - pkg/zeus/src/profile/sticky_notes/notes/folding.rs
  - pkg/zeus/src/profile/sticky_notes/notes/adapters.rs
  - pkg/zeus/src/application/components/rotation.rs
  - pkg/zeus/src/application/components/bill_art.rs
  - pkg/hades/src/labels/profile.rs
  - pkg/zeus/src/labels/sticky_notes.rs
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
  - pkg/hades/src/user/mod.rs
  - pkg/hades/src/project/my_day_routine.rs
  - pkg/hades/src/project/workspace/hook_release.rs
  - pkg/zeus/src/components/rail.rs
  - pkg/hermes/src/store/user.rs
  - pkg/poseidon/src/desktop/application.rs
---

Built architecture for the profile surfaces. Designs and scope: [1009 My profile PRD](../../product/planning/03.ready/1009-my-profile/prd.md), [1060 My profile follow-up PRD](../../product/planning/03.ready/1060-my-profile-follow-up/prd.md). Where the PRD and code differ, this page follows the code.

## Surfaces and owners

| Surface | Source | Reads or owns |
|---|---|---|
| Myself page | `profile/myself.rs` | Five independent source reads (see below) |
| Rotation dialog | `profile/rotation.rs` | Frame and six step descriptions; calls `rotate_root` |
| Shared wrapping decisions | `application/components/rotation.rs` | Row state, masked inputs, decision assembly |
| All Bills | `profile/all_bills.rs` | Inline in MyselfPage over `GetUserState` |
| Sticky Notes | `profile/sticky_notes.rs`, `sticky_notes/notes.rs` | Right flyover over the Hermes sticky-notes store |
| Bill art | `application/components/bill_art.rs` | `BillScene` to `pkg/content/logos/bill/` path |

## Myself page

Each source is a separate `Load<T>` (`Loading | Ready | Failed`) under one generation counter: user state, root state, certified machines, Sonya key, machine status. The page does not call `GetUserPublicIdentity`. An unavailable source affects only its own region. Refreshes on `User::StateChanged`, `User::UnlockChanged`, `Enclave::RootStateChanged`, any `Machine` broadcast, `Lagged`, `select_myself`, and `HostEvent::Dismissed` while Myself is active.

**Trust tree.** Local card and one branch per admitted remote machine. A branch reads "certified" when a certified binding matches the machine key. Below three branches, they share one row with the pair branch. At three, machines take one row, pair branch a second. Beyond three, branches wrap into rows of three. "Pair another machine" opens Settings.

**Keys box.** Local rows from root mechanisms, lock icon open only when `Unlocked`. Machine-local Sonya key reads "certified by you". Remote cards show Unavailable. Every Rotate and Revoke control is disabled (no per-wrapping or agent-key operation exists). "Add key wrapping" appears only on the local card and opens Settings. Credentials cards show Unavailable; no tool-login detection or disk scan runs.

**Identity line.** Display name, avatar letter, `first_touch.selected_provider`, or Unavailable. Root fingerprint is first 8 bytes of root public key, or rootless label.

**Bills share.** Three most recent earned Bills by `(earned_at, index)`. Zero earned shows "No Bills earned yet". "All Bills" opens the album inline inside the Myself page (see below). Footer: "Rotate my root key" enabled only when `rotation_availability` passes. Personal-chain link not built.

## Root rotation

`profile/rotation.rs` owns the frame: six design steps as description text, unlock/restart/confirm notes, shared decisions body, Cancel / Rotate root key. Step labels are text only. Guards: `rotation_availability` rejects busy, non-`Unlocked`, empty-mechanism states; `open_rotation_dialog` refuses when a dialog is active. Submit: `RotationDecisions::take_decisions` assembles decisions; success shows restart-required text and quit action, emits `RotationCompleted`; typed failure shows error. Shared body: `components/rotation.rs` owns row state and decision assembly; Settings `identity.rs` uses the same body.

`rotate_root` performs mechanism decisions, successor wrapping, certificate staging and promotion, and retirement. It does not record personal or project chains.

## All Bills

All Bills is displayed inline inside the Myself page (not as a separate overlay). `MyselfPage::open_bills` creates the `AllBills` entity the first time it is requested and sets `bills_open`; closing replaces the album with the profile view. The album reads `GetUserState`, refreshes on `StateChanged`, `UnlockChanged`, `Lagged`. Album: ten fixed slots (01; 02s, 02r, 02c; five Workshop 03s; 04). Earned slots show `bill_art_path(bill.scene())`; unearned slots are dashed outlines. Opening selects latest earned Bill by `(earned_at, index)`; clicking a stamp selects it. Bill 04 always unearned (`BillNumber` enum has no 04 variant). Small album stamps show no earned date.

## Sticky Notes

`Overlay::StickyNotes` is a right flyover using shared rail components (`flyover_backdrop`, `flyover_anchor`, `flyover_panel`, `rail_header` from `components/rail.rs`), the same backdrop and panel the three other undocked flyovers use. Slides in from the right through the coordinator's shared transition.

**Opening.** `ToggleStickyNotes` command (`yach.toggle-sticky-notes`, `secondary-j`, `MenuSection::View` → Commands). Reachable from the command palette and the View menu in every workspace, including Terminal when `allow_menu_flyover` is on. The shell's `toggle_overlay` checks `first_touch == Finished` and `overlay_allowed` (Terminal passes everything except `TopbarMenu`; the old `allow_my_day_flyover` override is inert, deserialization-only). The manager's `inputs_available` also requires `ticket_inputs.is_some()` — the domain-services tuple (`DomainServices`, `DiscussBridge`, reading settings) installed by the shell — so the flyover cannot open before those services are wired.

**Focus and dismissal.** The flyover owns a `FocusHandle`; `StickyNotesFlyover::focus` is called when the overlay opens. Escape dismisses through the shared manager path. Backdrop click and close button emit `StickyNotesFlyoverEvent::DismissRequested`. Reopening calls `StickyNotesFlyover::reopen`, which syncs from the store.

**Data flow.** Notes read through the Hermes store (`ProjectStore::watch_user(UserUnit::StickyNotes, ...)`). The store dispatches `listStickyNotes` on refresh. `StickyNotesChanged` broadcasts refresh the slot.

**Notes state.** One `StickyNotes` instance holds `State` (`Loading | Failed | Empty | Ready(Vec<ListedNote>)`), one optional editor, one optional delete confirmation, one write-in-flight flag, one expanded set, one optional `Issue`. The store holds the list; `sync` takes the current store value and publishes. A read failure while loaded sets `load_failed` without blanking; initial load failure sets `State::Failed`.

**Editing.** One editor (add or edit) and one delete confirmation at a time, one write in flight. Save disabled for blank text. `finish_write` on success clears editor and confirmation; on `StickyNoteNotFound` sets `Issue::NotFound` and refreshes; on other errors sets matching `Issue`. Folding computed once per note when published, never in `render`:

```rust
let fold_end = match fold_note(&note.markdown) {
    NoteFold::Folded(excerpt) => Some(excerpt.len()),
    NoteFold::Full => None,
};
// render, when not expanded: note.markdown.get(..fold_end)
```

Parsing uses GFM plus math constructs. Folds at third top-level block. Shows in full for two or fewer blocks, when any reference definition exists, on parse failure, or when a block has no position. Images never resolve (`safe_image_source` returns `ImageSource::Custom` with no-op closure). Links open only `http`/`https` through `open_web_link`, only on explicit activation (`link_activates`: left/middle click, keyboard, or touch that is not long press).

**Draft retention.** The flyover entity is retained across dismiss and reopen; `reopen` calls `sync` but does not clear the editor. A write failure keeps the editor's text intact. A not-found result sets `Issue::NotFound` and refreshes the store, but the editor stays open with its text above the list. An external deletion (another client or a direct store write that removes the note being edited) preserves the orphan editor and clears the stale delete confirmation. The editor is cleared only by explicit Cancel, successful save, or a conflicting operation (open another editor, start a delete).

## Shell wiring

`Workspace::Myself` is a switcher choice (Machine · Agents · Myself · Terminal · Workshop). Shortcuts: Myself `ctrl-5`, Terminal `ctrl-3`, `ctrl-4` unassigned. `last_view.rs` maps Myself to `None`, so Myself is never restored on relaunch. `Overlay::StickyNotes` and `Overlay::Celebration` are retained surfaces; `StickyNotes` is one of four right-sliding flyovers. One overlay at a time. All Bills is displayed inline inside MyselfPage, not as a separate overlay.

## My Day retirement

The built-in My Day routine and overlay are removed. `retire_my_day_routines` (`project/my_day_routine.rs`) runs at startup (`pkg/hades/src/app.rs`, before the runtime starts) and cleans up any provisioned My Day routine: (1) lists rows in `project_tasks` with `purpose = 'my_day_briefing'`; (2) for each row, in one transaction: captures job-record project ids, deletes workspace intent (commit before any Flow call); (3) aborts only `Active` executions of that flow; (4) deletes flow definition (accepts `DefinitionNotFound` and own `InactiveReplica`); (5) cleans up workspace artifacts (`cleanup_my_day_workspaces` in `hook_release.rs`): removes root records, checkpoints, execution directories (filesystem removals run in `spawn_blocking` and are awaited before Flow starts; a database failure aborts the sweep; a non-database failure is logged and deferred; the first error is reported, so a fatal database error can be masked if a non-database error occurred first); (6) deletes routine row last, after all other cleanup succeeds.

Job records, payloads and the saved briefing field are retained. The `purpose` column and partial unique index remain. `list_project_routines.sql` predicate is `purpose IS NULL`, so the UI sees only ordinary rows; purpose rows are invisible regardless of `provision_state`. The retirement sweep matches on exact purpose. A failed sweep leaves the row retryable.

The `DayBriefing` type, `saveDayBriefing` API, and My Day overlay/reply bar/briefing/waiting-row actions are removed. The `day_briefing` field in the stored user record is now opaque JSON (`Option<Value>`), preserved through ordinary writes (see [User domain](user-domain.md)).

## Known gaps

- **A1:** small album stamps show no earned date. Only the selected Bill shows one.
- **Rotation steps 2 and 5** are described in the dialog but not performed by `rotate_root`. Their text is explanatory.

## Related

- [Sonya and the profile](../concepts/sonya-and-the-profile.md)
- [User domain](user-domain.md)
- [Project routines](project-routines.md)
- [Enclave domain](enclave-domain.md)
- [Overlay lifecycle](overlay-lifecycle.md)
