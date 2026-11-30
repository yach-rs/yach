---
title: Chat Session Lifecycle
description: |
  Ownership and lifecycle of real chat sessions: tabs, agent memory and restoration, sends and the Hermes-owned queue, provider inventory, reconnect guards, bridge state, and local agent messaging between sessions.
type: architecture
updated: 2026-11-30
references:
  - pkg/zeus/src/chat/page.rs
  - pkg/zeus/src/chat/page/lifecycle.rs
  - pkg/zeus/src/chat/page/tabs.rs
  - pkg/zeus/src/chat/page/header.rs
  - pkg/zeus/src/chat/page/input_area.rs
  - pkg/zeus/src/chat/composer.rs
  - pkg/zeus/src/chat/composer/queue.rs
  - pkg/zeus/src/chat/composer/queue_view.rs
  - pkg/zeus/src/chat/composer/mention_picker/matching.rs
  - pkg/zeus/src/chat/composer/mention_picker.rs
  - pkg/zeus/src/chat/mod.rs
  - pkg/zeus/src/settings.rs
  - pkg/zeus/src/application/commands/mod.rs
  - pkg/zeus/src/application/shell/navigation.rs
  - pkg/hades/src/labels/chat.rs
  - pkg/hades/src/labels/project.rs
  - pkg/hades/src/project/session_messaging.rs
  - pkg/hades/src/project/handle.rs
  - pkg/hades/src/project/messages.rs
  - pkg/hades/src/project/types.rs
  - pkg/hades/src/utils/session_enqueue.rs
  - pkg/hades/src/utils/session_attribution.rs
  - pkg/hades/src/ticket/types.rs
  - pkg/hades/src/ticket/read_model.rs
  - pkg/hades/src/app.rs
  - pkg/hermes/src/discuss/manager.rs
  - pkg/hermes/src/discuss/state.rs
  - pkg/hermes/src/discuss/queue.rs
  - pkg/hermes/src/projects.rs
  - pkg/hermes/src/projects/recipients.rs
  - pkg/poseidon/src/desktop/bridges/mod.rs
  - ../aves/docs/architecture/corv/discuss-domain.md
  - ../aves/crates/corv/src/discuss/session.rs
  - ../aves/crates/corv/src/discuss/types.rs
  - ../aves/crates/corv/src/discuss/worker.rs
  - ../aves/crates/corv/src/discuss/sessions.rs
  - ../aves/crates/corv/src/discuss/provider.rs
  - ../aves/crates/corv/migrations/0009_session_launch_limitations.sql
---

The chat surface is a phase-independent view over real Corv Discuss sessions. A displayed phase is ticket context, not the provider's mode or the bridge's connection lifecycle. The dashboard's fixed tickets are fixture values, not live sessions.

Verification: established by source reading only. No build, test or native QA was run for this revision. Native QA of the restore, admission, background-work and messaging changes has not been run, and provider-backed native acceptance is not verified.

## Ownership and boundaries

- `chat/` owns the page, tabs, per-session composers, mention picker, transcript projection, reading view, tool rail and fullscreen. Local rules: [chat UI owner](../../../pkg/zeus/src/chat/AGENTS.md).
- Hermes (`pkg/hermes/src/discuss/`) owns each session's authoritative send queue (`PendingTurnQueue`, `discuss/queue.rs`), admission state and the messaging enqueue seam. Zeus holds an in-memory projection of that queue, refreshed from the bridge, plus controls; it is never a second queue.
- `bridges/discuss/` holds the `Mutex<State>` snapshot and exposes typed controls; it is runtime-owned and its stream outlives windows. Local rules: [bridge rules](../../../pkg/poseidon/src/desktop/bridges/AGENTS.md).
- The page calls Corv dispatch directly for list, load, save, rename and remove. The bridge owns live turn, decision and inspector controls.
- Permission and elicitation requests stay in the bridge's `pending` vector and surface through `RequestsView`; the composer never swallows them, and messaging exposes neither.

## Tabs and conversation removal

- Open tabs and the selected tab persist in `ChatProviderSettings` (`hades/src/utils/config.rs`). `save_chat_tabs` writes only the tab working set, keeps only sessions the live Corv list still reports, and runs under the `CHAT_PROVIDER_WRITE` lock.
- There is no tab pinning; a saved `pinned_tabs` value from older settings is read and dropped on the next write.
- Switching tabs rebinds retained per-session controls and reuses history, composer and scroll state. First-load and option callbacks update their owning session even when hidden.
- **Close tab** (`page/tabs.rs`) hides the tab and saves settings. It sends no cancel and deletes nothing.
- **Remove** opens a confirmation. Confirming runs `remove_session`: Corv remove first, then local `bridge.dismiss`, then `remove_chat_session_settings`. A Corv failure changes nothing locally.
- **Accepted limitation (F7):** Recent sorts by the `last_interaction_at` loaded with the session list; turn activity does not refresh it until the list reloads.
- `NextChatTab` and `PreviousChatTab` (`application/commands/mod.rs`) act only in the Chat workspace with no overlay open (`application/shell/navigation.rs`). They cycle `open_tabs` and focus the selected composer only when it is attached and writable.

## Agent and model memory

- Memory is written only after the provider accepts the change. `set_config_option` saves `provider_agents`, `provider_model_efforts` and `session_agents` when the Corv set succeeds and the change is not a restore-defaults step.
- **Why replay exists:** when a Team's primary Agent is selected through a provider option, Corv applies that value after open, then drops the same stored preference (`open_configured_session`, `session.rs`; see [Corv Discuss domain](../../../../aves/docs/architecture/corv/discuss-domain.md)). Yach replays its own saved agent after open and holds sends until that replay is admitted. Yach does not implement Corv's precedence rule.
- Restoring a conversation holds its composer until the saved agent is applied. `pending_session_agent` names the session; `finish_session_agent` records the connection generation in `restored_session_agents` (`page/lifecycle.rs`). Restore failure shows a Reconnect action (`page/input_area.rs`).
- New sessions restore a remembered agent, then an effort value keyed by provider and model. Each applies only when the option exists and differs from the current value.

## Admission, sends and reconnect

- `DiscussBridge::send_user_turn_inner` takes a per-session `send_lock`. Reconnect takes the same lock (`reconnect_saved_session`).
- Under that lock a send checks generation admission (`turn_admitted`), then the session driver (`BridgeError::HarnessDrivenSession`), then the Sonya association, which runs only when the session is not live. A pending directory move returns `BridgeError::SonyaMovePending`.
- Admission is `State::admits_turn(id, connection_generation)` at the session's current generation. The messaging seam uses the same rule.
- A generation mismatch returns `Ok(None)`: the content is kept in the queue, not sent or dropped.
- **Ensure acknowledgement:** `acknowledge_sonya_reconnect` moves a `Starting` Sonya session to `Ready` at the same generation without inventing a `SessionReady` broadcast.

## Queue and cancel

- **Hermes owns the authoritative queue.** Each session has one `PendingTurnQueue`, reached through `DiscussBridge::with_turn_queue`. `composer/queue.rs` builds an in-memory projection (`read_turn_queue`) for `queue_view.rs`; it is a display snapshot, never a second queue.
- Busy turns defer; the batch stays claimed and its content is kept.
- Claimed rows are immutable: `edit` and `delete` refuse them. Unclaimed rows offer **Send now**, **Edit** and **Delete**.
- **Send now** claims one row and starts a cancel boundary. Dispatch resumes only after the old generation shows a terminal `StopReason`. A cancel call that returns is not evidence of a stop. A cancel error, including the 15-second call timeout (`DiscussBridge::call`), sets `cancel_failed` and the queue keeps waiting.
- A non-busy send failure restores text only when the input is empty or matches the previously restored text.
- **F9 accepted limitation:** inactive composers are not pruned; projection caches are not evicted.

## Agent session messaging

Agents message other live sessions through one generated Project operation, `queueSessionMessage`. It is local agent MCP only: it is absent from `REMOTE_PROJECT_NAMES`, so no remote path exposes it. The payload is `text` and one destination: `ProjectSonya`, `Ticket { ticketId }` or `ProjectTicketSessions`. It takes no caller identity, project id, target session id, attachments or steering.

- **Off-actor path.** `forward_project_requests` (`project/handle.rs`) rewrites the request to `AttributedQueueSessionMessage` with the projection's issuer and subject, then spawns one task for it. That task replies on the request's reply channel. The Project actor and forwarder never await the bridge or a cross-domain read. An unbound seam returns `EnqueueUnavailable` before any read.
- **Identity once.** `resolve_verified_identity` then `resolve_stage_outcome` (`utils/session_attribution.rs`) resolve the caller once. A flow node is rejected before any stage call. An absent stage keeps the verified identity; it is not recovered from an error.
- **Ticket sender.** `Ticket::current_interactive_session` (`ticket/types.rs`) is the shared predicate: the current stage's entry is Running and interactive. The sender must match that session, with an Active ticket, local placement and an Active session read. Otherwise `SenderNotCurrentStage`.
- **Project Sonya sender.** Accepted only through the durable scope lookup, and only `SonyaScope::Project`. Application Sonya is `SenderUnresolved`. The Sonya class is never inferred from a name.
- **Eligibility.** Both senders need `eligible()` (ready and admitted); busy is accepted. A target needs the same check, and a failed check is `TargetUnavailable`.

| Sender \ destination | `ProjectSonya` | `Ticket { ticketId }` | `ProjectTicketSessions` |
|---|---|---|---|
| Ticket | Project Sonya | Same-project current stage of another ticket (own ticket: `SelfTarget`) | `DestinationNotAllowed` |
| Project Sonya | `DestinationNotAllowed` | Same-project current stage | Every eligible current stage in the project |

- **Refusals.** `WrongProject` for a ticket outside the caller's project. `TargetUnavailable` for no session or no eligible target. `ResolverFailed` for stage, ticket or scope read failures. `SenderUnresolved` for an unattributed request, identity failure, a flow node or application Sonya.
- **Seam** (`utils/session_enqueue.rs`). The eligibility, refusal and trait types and a late-bound handle live in Hades, which never imports Hermes. `Bridges::new` binds the single `DiscussBridge` right after construction; startup and shutdown order is unchanged.
- **Hermes enqueue.** Awaited prechecks run on the caller's task: ticket active (else `TicketInactive`), not harness-driven (else `HarnessDriven`). Then one bridge-state lock with no await: ready and admitted at the current `connection_generation` (else `NotReady` or `NotAdmitted`), then a text-only entry joins that session's queue. After release, `QueueEvent::Changed` wakes the existing drain. Only an accepted entry publishes. The seam never dispatches to Project, ensures Sonya, reconnects or starts a session.
- **Session pin.** The entry stays on the resolved session. A later ticket advance or disconnect does not reroute it; the existing queue rules govern. There is no fallback session.
- **Label.** The host prefixes `[Message from {agent} · ticket "{title}"]` or `[Message from {agent} · project Sonya]` (`labels/project.rs`). The agent cannot set it. The Corv turn shape and rendering are unchanged.
- **Response.** One `SessionMessageResult { result }`, where `result` is `Direct { outcome }` (`Queued` or `Refused { reason }`) or `Broadcast { outcomes }`. A direct send folds any seam refusal into `TargetUnavailable`; the four `EnqueueRefusal` variants stay internal. No outcome carries a session id. `Queued` means the queue accepted the entry. It does not promise delivery or a reply.
- **Frozen broadcast.** `ProjectTicketSessions` first resolves every project ticket and keeps eligible, non-self targets. Only then does it enqueue, once each, to the original session. A refusal at insertion reports `queued: false`. Tickets with no eligible target at resolution are omitted. No targets return an empty `Broadcast`.
- **Recipient list** (`projects/recipients.rs`). `SharedProjects::messageable_recipients(session)` reads an in-memory, advisory cache for the `@` picker. A requester qualifies only as the exact current-stage session, or as a Sonya session with a durable association, and only while eligible; its own entry is excluded. Each recompute dispatches `ListSonyaScopeSessions`; a failed read yields empty suggestions, not stale ones. Recomputes run on store refresh and on `DiscussBridge::subscribe_recipient_eligibility()`, whose counter moves only when a (ready, admitted, busy) tuple changes. A changed cache emits `StoreChange::Sessions`. Driver and ticket prechecks run at enqueue, not in the picker.
- **Placement.** `ticket/placement.rs::set` stores `None` when the selected machine is this machine's transport identity, so a stored explicit placement names an admitted remote machine. Project's local check and the recipient list's placement check both exclude such stages.

## Inspectors, providers and session start

- Inspectors are read-only and run `reserve → admit → start → dispose`; disposal is the only child lifecycle operation. Persisted subagent captures merge without replacing live records (`merge_retained_subagents`). The parent's active turn comes from Corv's `turn_active` record; background-work utility items do not set it.
- Provider list loads through `dispatch_list_providers` with `providers_generation`. A later refresh invalidates earlier replies.
- Starting a session refreshes inventory first (`refresh_providers_for_start`). Zero providers opens settings; one auto-starts; many opens the picker.
- `provider_action_generation` is distinct from `providers_generation`. A stale in-flight refresh whose action generation no longer matches is dropped.
- New-session launch reserves a bridge slot (`prepare_reconnect`) before dispatching `send_new_session`.
- **F22 accepted limitation:** no per-turn polling. Controls load once when the session is ready and reread after a local set.

## Session restore and generation

- First opening a saved session loads it, then calls `reconnect_saved_session`; ordinary tab switches reuse retained state. A changed connection generation or explicit retry requires fresh restoration. If no live stream exists, `prepare_reconnect` advances `connection_generation` and resets `epoch_start_offset`. Active sessions and disposed inspector identities are never revived.
- Options load only after `is_ready()`. A reply whose session or generation no longer matches is discarded.
- The session list reloads on an explicit `ready_broadcast` at a new `connection_generation`, not on `phase == Ready` alone.

## Launch limitation disclosure

When a harness cannot apply a launch setting exactly, Corv records typed `LaunchLimitation { subject, reason }` facts (`../aves/crates/corv/src/discuss/types.rs`). The worker persists them to `discuss_sessions.launch_limitations_json` before reporting ready (`worker.rs`; migration `0009_session_launch_limitations.sql`). List and load return them as `DiscussSessionInfo.launch_limitations` (`sessions.rs`).

Yach renders these facts only (`ChatPage::render_launch_limitations`). The disclosure is not an OS sandbox, permission gateway or enforcement surface.

`<data>/discuss.db` holds session metadata and launch-limitation facts; `<data>/discuss` holds workspace launch settings. `<data>/discuss_cache` holds imported definitions that are durable inputs, so cache purge must not target them.

## Related

- [Chat conversations guide](../guides/chat-conversations.md)
- [Chat transcript projection](chat-transcript-projection.md)
- [Bounded chat images](../concepts/bounded-chat-images.md)
- [Session driver tracking](../concepts/session-driver-tracking.md)
- [Ticket–Discuss integration](ticket-discuss-integration.md)
