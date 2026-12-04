---
title: Chat Session Lifecycle
description: |
  Ownership and lifecycle of real chat sessions: tabs, agent memory and restoration, sends and the Hermes-owned queue, the dispatch manifest, recorded session roots, mention references, provider inventory, reconnect guards, bridge state, and local agent messaging between sessions.
type: architecture
updated: 2026-12-04
references:
  - pkg/zeus/src/chat/page/input_area.rs
  - pkg/zeus/src/chat/composer/queue_view.rs
  - pkg/zeus/src/chat/page/lifecycle.rs
  - pkg/zeus/src/chat/page/tabs.rs
  - pkg/zeus/src/chat/composer.rs
  - pkg/zeus/src/chat/composer/queue.rs
  - pkg/zeus/src/chat/composer/attachments.rs
  - pkg/zeus/src/chat/composer/mention_picker.rs
  - pkg/zeus/src/chat/composer/mention_picker/matching.rs
  - pkg/zeus/src/chat/page_session_state.rs
  - pkg/zeus/src/chat/view_model.rs
  - pkg/zeus/src/application/shell/navigation.rs
  - pkg/hades/src/project/session_messaging.rs
  - pkg/hades/src/project/instructions.rs
  - pkg/hades/src/ticket/interactive_node.rs
  - pkg/hades/src/ticket/messages.rs
  - pkg/hades/src/ticket/types.rs
  - pkg/hades/src/utils/config.rs
  - pkg/hades/src/project/handle.rs
  - pkg/hades/src/utils/session_attribution.rs
  - pkg/hermes/src/discuss/manager.rs
  - pkg/hermes/src/discuss/queue.rs
  - pkg/hermes/src/discuss/state.rs
  - pkg/hermes/src/store/queries.rs
  - pkg/hermes/src/store/recipients.rs
  - pkg/hermes/src/pipe/host_calls.rs
  - pkg/poseidon/src/desktop/bridges/mod.rs
  - ../aves/docs/architecture/corv/discuss-domain.md
  - ../aves/crates/corv/src/discuss/session.rs
  - ../aves/crates/corv/src/discuss/types.rs
  - ../aves/crates/corv/migrations/0009_session_launch_limitations.sql
---

The chat surface is a phase-independent view over real Corv Discuss sessions. A displayed phase is ticket context, not the provider's mode or the bridge's connection lifecycle. The dashboard's fixed tickets are fixture values, not live sessions.

Verification: source reading at landed commit 84690d0 only. No build, test or native QA was run, and provider-backed native acceptance is not verified.

## Ownership and boundaries

- `chat/` owns the page, tabs, composers, mention picker, transcript projection, reading view, tool rail and fullscreen. Local rules: [chat UI owner](../../../pkg/zeus/src/chat/AGENTS.md).
- Hermes (`pkg/hermes/src/discuss/`) owns each session's `PendingTurnQueue` (`discuss/queue.rs`), admission state and the messaging enqueue seam. Zeus holds an in-memory projection and controls, never a second queue.
- `bridges/discuss/` holds the `Mutex<State>` snapshot and typed controls; its stream outlives windows. Rules: [bridge rules](../../../pkg/poseidon/src/desktop/bridges/AGENTS.md).
- The page calls Corv dispatch directly for list, load, save, rename and remove. The bridge owns live turn, decision and inspector controls.
- Permission and elicitation requests stay in the bridge's `pending` vector and surface through `RequestsView`; messaging exposes neither.

## Tabs and conversation removal

- Open tabs and the selected tab persist in `ChatProviderSettings` (`hades/src/utils/config.rs`). `save_chat_tabs` writes only the tab working set, keeps sessions the live Corv list still reports, and runs under `CHAT_PROVIDER_WRITE`. A saved `pinned_tabs` value is dropped on the next write.
- **Close tab** (`page/tabs.rs`) hides the tab and saves settings; it sends no cancel and deletes nothing. Switching rebinds retained controls; callbacks update their owning session even when hidden.
- **Remove** confirms, then `remove_session`: Corv remove first, then local `bridge.dismiss`, then `remove_chat_session_settings`. A Corv failure changes nothing locally.
- **Accepted limitation (F7):** Recent sorts by the `last_interaction_at` loaded with the list; turn activity does not refresh it until reload.
- `NextChatTab` and `PreviousChatTab` (`application/commands/mod.rs`) act only in the Chat workspace with no overlay open (`application/shell/navigation.rs`).

## Agent and model memory

- Memory is written only after the provider accepts. `set_config_option` saves `provider_agents`, `provider_model_efforts` and `session_agents` when the Corv set succeeds and the change is not a restore-defaults step.
- **Why replay exists:** when a Team's primary Agent is selected through a provider option, Corv applies it after open, then drops the stored preference (`open_configured_session`, `session.rs`; [Corv Discuss domain](../../../../aves/docs/architecture/corv/discuss-domain.md)). Yach replays its own saved agent after open and holds sends until that is admitted. Yach does not implement Corv's precedence rule.
- Restoring holds the composer: `pending_session_agent` names the session, and `finish_session_agent` records the generation in `restored_session_agents` (`page/lifecycle.rs`). Failure shows Reconnect (`page/input_area.rs`).
- New sessions restore a remembered agent, then an effort keyed by provider and model. Each applies only when the option exists and differs from the current value.

## Admission, sends and reconnect

- `DiscussBridge::send_user_turn_inner` takes a per-session `send_lock`. Reconnect takes the same lock (`reconnect_saved_session`).
- Under that lock: generation admission (`turn_admitted`), then the session driver (`BridgeError::HarnessDrivenSession`), then the Sonya association when the session is not live. A pending directory move returns `BridgeError::SonyaMovePending`.
- Admission is `State::admits_turn(id, connection_generation)`. A generation mismatch returns `Ok(None)`: the content stays queued, not sent or dropped.
- `acknowledge_sonya_reconnect` moves a `Starting` Sonya session to `Ready` at the same generation without a `SessionReady` broadcast.

## Queue, dispatch manifest and cancel

- Each session has one `PendingTurnQueue`, reached through `DiscussBridge::with_turn_queue`. `composer/queue.rs` builds the display projection (`read_turn_queue`) for `queue_view.rs`.
- Busy turns defer with the batch kept. Claimed rows are immutable: `edit` and `delete` refuse them.
- **Send now** claims one row and starts a cancel boundary. Dispatch resumes only after the old generation shows a terminal `StopReason`. A cancel call that returns is not evidence of a stop. A cancel error, including the 15-second `DiscussBridge::call` timeout, sets `cancel_failed` and the queue keeps waiting.
- **Raw and dispatch text.** `Send::deliver` composes the dispatch text from the claimed batch only (`dispatch_text`). `QueueOutcome::Accepted` carries the dispatched `text` and `raw_text`; the session records the dispatched text, manifest included. `QueueOutcome::Failed` carries the raw draft in its `text` field (not the manifest), plus `count` and the claimed `entry_ids`, so the manifest never returns to the input.
- **Manifest rule.** It is composed only when a claimed image has a number. Images are listed in order as `image N` or `unnumbered`; resource links are neither. `Removed before sending` lists removed numbers whose `(image N)` marker is still in the submitted text (`referenced_removals`, applied at enqueue).
- **Numbers.** `next_image_number` is per session and never reused. `enqueue_numbered_draft` takes `attachments` and `image_numbers` as parallel vectors; `enqueue_numbered` asserts equal length, and its sole caller pairs them.
- **Failed-batch replacement.** `resubmit` runs only when the queue is failed, not dispatching, and the restored `failed_ids` equal the claimed ids. Restored text matching the batch appends attachments to its last failed entry. Otherwise the failed entries and the new draft merge into one entry at the first failed position, which becomes the only claimed id.
- **Gap at 84690d0.** `composer.rs` routes Up/Down to `recall_history`, whose reader (`page_session_state.rs`) calls `TranscriptProjection::recall_history`. `composer/queue.rs` calls `AcknowledgedUserTurn::with_raw_text`. Neither method exists in `view_model.rs` at that revision, and `AcknowledgedUserTurn` has no raw-text field. Desktop recall is therefore not working, and persisted manifest stripping is not implemented.
- **F9 accepted limitation:** inactive composers are not pruned; projection caches are not evicted.

## Recorded session roots (host-only)

- `GetRecordedSessionRoot` is privileged (`ticket/messages.rs`). The Hermes host reads it for the picker's file listing (`list_chat_workspace_files`, `hermes/pipe/host_calls.rs`); the view never reads a root.
- Sources: `recorded_root` (`ticket/interactive_node.rs`) tries three root queries in order: interactive, delegated, Sonya. The first match wins. Ticket and stage come from a separate association lookup, which may be absent. Reconnect's `interactive_session_root` also ensures the local Sonya project when the Sonya row has no root; `recorded_root` does not.
- Confinement (`project/instructions.rs`): directories are opened without following links; only regular files are listed; dot entries are skipped. Desktop searches the entire index. The mobile peer reply remains limited to eight levels, 4,000 inspected entries and 1,000 files, and reports truncation. An unreadable root yields an empty list.
- Scope hints (project, ticket, stage) must match the verified association or the result is empty. A hint never grants access.
- Accepted gap: the host authority branches are covered by helper tests only. No integrated host-level test exists.

## Mention references and recipients

- **Workbook candidates** (`workbook_candidates`, `hermes/store/queries.rs`): none without a ticket and a regular Stage entry for the conversation's stage; a publication entry or a missing stage yields none, and nothing is guessed for later stages. The ticket's own workbook appears first, only when its bundle pins one; its absence does not hide other eligible books. Global workbooks are those the stage definition lists. Project workbooks need the same project and a dynamic task's Workbooks field naming them; list tasks contribute none. Tasks count only when their ticket and stage match.
- **Partial results.** A truncated file listing shows a notice. Its entries are sorted only within the siblings inspected before the stop; once `truncated` is set, uninspected entries are unknown. An association-read failure empties the recipient list rather than keeping stale rows. A failed ticket read drops ticket rows and keeps Sonya's. A failed stage-task read drops project workbook rows; a failed workbook read drops catalog rows; a failed bundle read drops only the ticket's own workbook.
- Recipient cache, eligibility and sender rules follow under agent messaging. Picker rules: [chat UI owner](../../../pkg/zeus/src/chat/AGENTS.md).

## Provider inventory and session start

- Provider list loads through `dispatch_list_providers` with `providers_generation`; a later refresh invalidates earlier replies. `provider_action_generation` is distinct and drops stale in-flight refreshes.
- Starting a session refreshes inventory first (`refresh_providers_for_start`). Zero providers opens settings; one auto-starts; many opens the picker. New-session launch reserves a bridge slot (`prepare_reconnect`) before `send_new_session`.
- Inspectors are read-only and run `reserve → admit → start → dispose`; disposal is the only child lifecycle operation. Persisted captures merge without replacing live records (`merge_retained_subagents`). Background-work utility items do not set the parent's active turn.
- **F22 accepted limitation:** no per-turn polling. Controls load once when ready and reread after a local set.

## Session restore and generation

- First opening a saved session loads it, then calls `reconnect_saved_session`; tab switches reuse retained state. A changed connection generation or explicit retry requires fresh restoration. Without a live stream, `prepare_reconnect` advances `connection_generation` and resets `epoch_start_offset`. Active sessions and disposed inspectors are never revived.
- Options load only after `is_ready()`. A reply whose session or generation no longer matches is discarded.
- The session list reloads on an explicit `ready_broadcast` at a new `connection_generation`, not on `phase == Ready` alone.

## Agent session messaging

Agents message live sessions through one generated Project operation, `queueSessionMessage`. It is local agent MCP only, absent from `REMOTE_PROJECT_NAMES`. The payload is `text` and one destination: `ProjectSonya`, `Ticket { ticketId }` or `ProjectTicketSessions`. It takes no caller identity, project id, session id, attachments or steering.

- **Off-actor path.** `forward_project_requests` (`project/handle.rs`) attributes the request and spawns one task that replies on its channel. The Project actor never awaits the bridge. An unbound seam returns `EnqueueUnavailable` before any read.
- **Identity once.** `resolve_verified_identity` and `resolve_stage_outcome` (`utils/session_attribution.rs`) resolve the caller once. A flow node is rejected before any stage call.
- **Ticket sender.** `Ticket::current_interactive_session` (`ticket/types.rs`): the current stage's entry is Running and interactive. The sender must match it, with an Active ticket, local placement and an Active session read. Otherwise `SenderNotCurrentStage`. **Project Sonya sender:** accepted only through the durable scope lookup with `SonyaScope::Project`. Application Sonya is `SenderUnresolved`.
- **Eligibility.** Senders and targets need `eligible()` (ready and admitted); busy is accepted. A failed target check is `TargetUnavailable`.

| Sender \ destination | `ProjectSonya` | `Ticket { ticketId }` | `ProjectTicketSessions` |
|---|---|---|---|
| Ticket | Project Sonya | Same-project current stage of another ticket (own ticket: `SelfTarget`) | `DestinationNotAllowed` |
| Project Sonya | `DestinationNotAllowed` | Same-project current stage | Every eligible current stage in the project |

- **Refusals.** `WrongProject`, `TargetUnavailable`, `ResolverFailed` and `SenderUnresolved` are returned for their cases; enqueue refusals fold into `TargetUnavailable` for direct sends.
- **Hermes enqueue.** Prechecks run on the caller's task: ticket active (else `TicketInactive`), not harness-driven (else `HarnessDriven`). One bridge-state lock with no await then requires ready and admitted at the current generation, and a text-only entry joins that session's queue. Only an accepted entry publishes, and the seam never dispatches, reconnects or starts a session.
- **Session pin.** The entry stays on the resolved session; a later advance or disconnect does not reroute it.
- **Label.** The host prefixes `[Message from {agent} · ticket "{title}"]` or `[Message from {agent} · project Sonya]`; the agent cannot set it.
- **Response.** `Direct { outcome }` (`Queued` or `Refused`) or `Broadcast { outcomes }`. No outcome carries a session id. `Queued` means the queue accepted the entry, not delivery or a reply.
- **Frozen broadcast.** `ProjectTicketSessions` resolves every project ticket first, keeps eligible non-self targets, then enqueues once each. Insertion refusals report `queued: false`.
- **Recipient list** (`store/recipients.rs`). `Store::messageable_recipients(session)` reads an advisory cache. A requester qualifies as the exact current-stage session, or as a Sonya session with a durable association, and only while eligible. Recomputes run on store refresh and on `subscribe_recipient_eligibility()`, and dispatch `ListSonyaScopeSessions`; a failed read yields empty suggestions. A changed cache emits `StoreChange::Sessions`. Driver and ticket prechecks run at enqueue, not in the picker.
- **Placement.** `ticket/placement.rs::set` stores `None` for this machine's transport identity, so an explicit placement names an admitted remote machine.

## Launch limitation disclosure

When a harness cannot apply a launch setting exactly, Corv records typed `LaunchLimitation { subject, reason }` facts (`../aves/crates/corv/src/discuss/types.rs`). The worker persists them to `discuss_sessions.launch_limitations_json` before reporting ready (migration `0009_session_launch_limitations.sql`). Yach renders these facts only (`ChatPage::render_launch_limitations`); the disclosure is not an OS sandbox, permission gateway or enforcement surface.

`<data>/discuss.db` holds session metadata and these facts; `<data>/discuss` holds workspace launch settings; `<data>/discuss_cache` holds durable imported definitions, so cache purge must not target them.

## Related

- [Chat conversations guide](../guides/chat-conversations.md)
- [Chat transcript projection](chat-transcript-projection.md)
- [Bounded chat images](../concepts/bounded-chat-images.md)
- [Session driver tracking](../concepts/session-driver-tracking.md)
- [Ticket–Discuss integration](ticket-discuss-integration.md)
