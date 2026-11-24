---
title: Ticket–Discuss Integration
description: How Yach's interactive chat sessions compose with Corv Discuss, the required execution root, the SessionReady relay, and the SessionFailed stream event.
type: architecture
updated: 2026-11-20
references:
  - pkg/hades/src/ticket/interactive_node.rs
  - pkg/hades/src/project/sonya_session.rs
  - pkg/hades/src/project/local_binding.rs
  - pkg/migrations/0085_sonya_scope_sessions.sql
  - pkg/migrations/0086_ticket_reconciliation_briefs.sql
  - pkg/hades/src/ticket/completion.rs
  - pkg/hades/src/ticket/review.rs
  - pkg/hermes/src/discuss/manager.rs
  - pkg/zeus/src/chat/page/lifecycle.rs
  - pkg/zeus/src/ticket/sonya_bar.rs
  - ../aves/crates/corv/src/messages.rs
  - ../aves/crates/corv/src/actor.rs
  - ../aves/crates/corv/src/session.rs
  - ../aves/crates/corv/src/sessions.rs
  - ../aves/crates/corv/src/worker.rs
  - docs/engineering/architecture/chat-session-lifecycle.md
---

Interactive chat sessions are ordinary Corv Discuss sessions. Ticket does not mint a parallel session type; it drives the same `NewSession` bus operation the rest of Yach uses, passing the execution root through the optional `session_cwd` field. The public `NewSessionInput.session_cwd` is `Option<PathBuf>` with `#[serde(default)]` (`../aves/crates/corv/src/messages.rs:220-221`) — absent retains the provider workspace default. Ticket callers always pass `Some(execution_root)` for ticket-driven sessions.

## Ticket interactive requires execution root

`pkg/hades/src/ticket/interactive_node.rs` shows `start_interactive_session` reads the persisted `execution_root` via `interactive_session_root` and passes `session_cwd: Some(execution_root)` to `NewSessionInput`. It is not optional — the execution root is required for ticket-driven interactive sessions. `INSERT_INTERACTIVE_SESSION` persists the execution root string so it can be retrieved on reconnect.

Other normal chat callers (not ticket-driven) pass `session_cwd: None` and let Discuss fall back to its configured `agents_workspace`.

## Corv persists the session directory

`../aves/crates/corv/src/discuss/sessions.rs` `spawn_session` stores `session_cwd` in the session's launch context (`update_session_launch_context`). On a later spawn it prefers the stored value (`stored_cwd.or(session_cwd)`). The configured agents workspace is only the fallback when neither exists (`discuss/sessions.rs:578`).

## Ticket persists execution root for reconnect

`pkg/hades/src/ticket/interactive_node.rs` shows Ticket persists the execution root in its own database via `INSERT_INTERACTIVE_SESSION` and retrieves it via `INTERACTIVE_SESSION_ROOT`. `pkg/hermes/src/discuss/manager.rs` shows `DiscussBridge::ticket_session_root` queries the ticket service for the execution root. This is the Yach seam — the bridge queries Ticket for the root, not Discuss.

There are two distinct recovery paths with different failure modes:

- **Corv automatic recovery** — re-spawns persisted sessions with their stored `session_cwd` (see above).
- **Yach explicit reconnect** — `chat/page/lifecycle.rs` calls `bridge.ticket_session_root(id)`, which queries Ticket via `pkg/hermes/src/discuss/manager.rs`. A successful query returning `Ok(None)` (no Ticket record for this session) passes `None` through, and the ordinary Corv agents-workspace fallback is allowed. A Ticket service error propagates as `BridgeError`; a missing ticket service returns `BridgeError::ServiceUnavailable`. Reconnect fails closed and surfaces the error in `reconnect_errors` only on those error paths, not on `Ok(None)`.

This is not a promise of always-correct directory restoration — the two paths behave differently.

## Session ID vs ACP anchor

The persistent Discuss ACP anchor (the provider-side `acp_session_id`) is different from the Sluice session ID. The session ID is Yach-owned and persisted by Ticket. The ACP anchor is provider-owned and persisted by Discuss. The execution root (directory) is not part of either anchor — it is a separate piece of state persisted by Ticket.

## SessionReady relay path

`pkg/hades/src/ticket/completion.rs` shows the independent completion listener catches `DiscussBroadcast::SessionReady { discuss_session_id }` and sends `SequenceEvent::SessionReady(discuss_session_id)` into the Ticket actor. The Ticket actor then updates its retained state and broadcasts `TicketBroadcast::SessionChanged { session_id }` and `TicketBroadcast::TicketChanged { ticket_id }`. The relay is one-way: Discuss broadcasts SessionReady, the listener forwards it to Ticket, Ticket updates state and broadcasts its own changed events.

## SessionFailed is a stream event, not a broadcast

`pkg/hermes/src/discuss/manager.rs` shows `DiscussStreamEvent::SessionFailed { discuss_session_id, error, .. }` is caught by the bridge's stream loop and forwarded to Ticket via `relay_session_failure`, which calls `TicketSudoService::record_interactive_failure`. It is not a broadcast — it is a typed stream event forwarded by the bridge router.

## The interactive stage ends on the user's approval

An interactive child Flow's session is ticked by the `YachInteractiveSession` node. The tick reads the stage's durable gate decisions and looks for a **user** approval whose basis matches the current ticket, stage, and execution, or an override. A "no" vote and a historical decline are ignored — a decline never ends a live session.

This is the stage's existing approval button, and it is **independent of the aggregate quorum**: the user's yes releases the interactive work even when a quorum policy's counts are not satisfied. Conversely, an agent's vote can never release user work — agent decisions are recorded as votes, and only a user-signed approval (or an override) ends the interactive session.

## Sonya reconciliation is a brief in Sonya's conversation

When a stage's gate becomes blocked, Ticket reserves **one** reconciliation brief for that ticket, stage, and execution in `ticket_reconciliation_briefs` (migration `0086`; `reserve_reconciliation.sql` inserts with `INSERT OR IGNORE` on that key). The brief moves `ready` → `claimed` → `sent`, recording a claim baseline and the claimed text. It is delivered into the ticket's Sonya conversation (`sonya_scope_sessions`, scope `ticket`). If that association is missing, it is reserved and launched first. The brief table replaced `ticket_reconciliation_sessions`, which migration `0086` drops.

Sonya's conversation is the one shared with the rest of Yach (see [Sonya and the profile](../concepts/sonya-and-the-profile.md)). Briefs are not separate sessions.

Before the stage's workspace is disposed — accepted or discarded — the writers are quiesced: reviewer flows are aborted and their attempts closed. Pending reconciliation briefs for the stage are removed (`delete_reconciliation.sql`). Sends to Sonya's conversation go through `ensure_sonya_session` in the bridge, which refuses while a directory move is pending (`SonyaMovePending`).

## Bridge is a relay, not an owner

`pkg/hermes/src/discuss/manager.rs` shows `DiscussBridge` holds `Arc<Mutex<State>>` for retained state and optional service references. It does not own the Discuss controller. `send_user_turn` (`pkg/hermes/src/discuss/manager.rs`) queries `dispatch_get_session_driver` to check if the session is harness-driven; if so, it rejects the send with `BridgeError::HarnessDrivenSession`. The bridge is a relay that queries the Ticket driver and gates the send path — it does not claim ownership of the session or the worker.

There are no generic user guarantees about harness join takeover or worker stop. The bridge relays failures and queries drivers; it does not promise to observe a harness join when no producer is present.

## Sonya scope conversations

- Each application, project and ticket scope has one Sonya conversation, recorded in `sonya_scope_sessions` (migration `0085`, unique per scope). The project bus operations are `EnsureSonyaScopeSession` (`Reserve` records the association; `Launch` also starts or moves the conversation), `ListSonyaScopeSessions` and `GetSonyaScopeForSession` (`pkg/hades/src/project/messages.rs`).
- Working directory: the application scope runs in Sonya's own local root. Project and ticket scopes run in the bound project root. A rootless project uses Sonya's folder.
- A binding change moves the same conversation. `drive_sonya_binding_change` (`pkg/hades/src/project/local_binding.rs`) re-ensures the project scope and each ticket scope of that project, outside the Project mailbox. The move is Corv's privileged `ChangeSessionWorkingDir`, reached through `DiscussStreamingService` (`pkg/hades/src/project/sonya_session.rs`).
- A busy session defers the move (Corv `SessionBusy`, `discuss/sessions.rs`). A deferred scope refuses sends with `BridgeError::SonyaMovePending` until a launch completes, so a send never reaches the old directory.
- Launch self-heals: a missing live session, or one without a provider anchor, is started again under the same association id, reusing the persisted anchor and launch context.
- Provider order (`ticket/interactive_node.rs` `resolve_sonya_provider`): the stage's preferred provider, then the project scope's session, then the application scope's, then the user's selected provider.
- Every created ticket reserves its ticket association before launch (`ticket/actor.rs`, `EnsureMode::Reserve`).
- `DiscussBridge::send_user_turn` and `reconnect_saved_session` ensure the association before dispatch (`bridges/discuss/manager.rs`).

## Corv provider connections

- `ConnectionStrategy::Shared` (OpenCode, Claude, Codex) keeps one ACP connection per provider. A launch with isolated configuration gets no shared connection (`discuss/sessions.rs`, `isolated_configured`).
- `ConnectionStrategy::Isolated` (Grok, Antigravity) gives each session its own process.
- OpenCode writes session config into the session's root: `permissions` and `policies`, plus `mcp.servers`, go into `<root>/opencode.json`. What it wrote is recorded in `<root>/.opencode/corv-session.json`. Each launch removes the previous owner's entries before writing, so the last launch in a root wins.
- Scope launches always pass the scope's root as `session_cwd`.
- Reconnect restores the persisted directory and launch config, so a session's stored launch context decides how it reconnects.
- `ConnectProviderSession` is a public Corv operation that connects a Discuss session to an existing provider conversation by provider session id. Yach's `pkg/src` does not call it.
- Not verified in this pass: whether sessions created before this change isolate on reconnect.

## Native MCP selection

`select_mcp_transport` is defined in `../aves/crates/corv/src/session.rs:555-564`. The logic is:

- If `!enabled` → `McpTransportSelection::None`
- Else if `native_acp` → `McpTransportSelection::NativeAcp`
- Else if `http` → `McpTransportSelection::Http`
- Else → `McpTransportSelection::None`

Native ACP is checked first. HTTP is only selected if enabled AND the provider advertises HTTP capability AND native ACP was not selected. `flow_mcp_endpoints` (`../aves/crates/corv/src/worker.rs:708-721`) only add descriptors inside the already-selected HTTP branch — they are not an alternative HTTP enabler. They extend the HTTP transport's MCP server list when HTTP is already the selected transport.

AllBus JWT and native pub tools are available for sessions that get native ACP MCP. HTTP lease is a separate path for sessions that get HTTP MCP.

## Related

- [Chat session lifecycle](chat-session-lifecycle.md)
- [Chat transcript projection](chat-transcript-projection.md)
- [Ticket–Flow integration](ticket-flow-integration.md)
- [Ticket domain](ticket-domain.md)
- [Project domain](project-domain.md)
- [Gate domain](gate-domain.md)
- [Ticket initial setup](../concepts/ticket-initial-setup.md)
- [Ticket canvases](../concepts/ticket-canvases.md)
