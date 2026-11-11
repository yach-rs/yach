---
title: Ticket–Discuss Integration
description: How Yach's interactive chat sessions compose with Corv Discuss, the required execution root, the SessionReady relay, and the SessionFailed stream event.
type: architecture
updated: 2026-11-11
references:
  - pkg/src/ticket/interactive_node.rs
  - pkg/src/ticket/completion.rs
  - pkg/src/bridges/discuss/manager.rs
  - pkg/src/chat_ui/page/lifecycle.rs
  - ../aves/crates/corv/src/messages.rs
  - ../aves/crates/corv/src/actor.rs
  - ../aves/crates/corv/src/session.rs
  - ../aves/crates/corv/src/sessions.rs
  - ../aves/crates/corv/src/worker.rs
  - docs/engineering/architecture/chat-session-lifecycle.md
---

Interactive chat sessions are ordinary Corv Discuss sessions. Ticket does not mint a parallel session type; it drives the same `NewSession` bus operation the rest of Yach uses, passing the execution root through the optional `session_cwd` field. The public `NewSessionInput.session_cwd` is `Option<PathBuf>` with `#[serde(default)]` (`../aves/crates/corv/src/messages.rs:220-221`) — absent retains the provider workspace default. Ticket callers always pass `Some(execution_root)` for ticket-driven sessions.

## Ticket interactive requires execution root

`pkg/src/ticket/interactive_node.rs:210-226` shows `start_interactive_session` reads the persisted `execution_root` via `interactive_session_root` and passes `session_cwd: Some(execution_root)` to `NewSessionInput`. It is not optional — the execution root is required for ticket-driven interactive sessions. `INSERT_INTERACTIVE_SESSION` (`pkg/src/ticket/interactive_node.rs:187-201`) persists the execution root string so it can be retrieved on reconnect.

Other normal chat callers (not ticket-driven) pass `session_cwd: None` and let Discuss fall back to its configured `agents_workspace`.

## Corv auto-recovery doesn't save execution root

`../aves/crates/corv/src/sessions.rs:324` — inside `spawn_session` — uses `session_cwd.unwrap_or_else(|| self.agents_workspace.clone())` but does not persist the execution root durably. On process restart, Corv's recovery path re-spawns persisted sessions with `session_cwd: None`, so recovered sessions land on the configured agents workspace, not the original execution root.

## Ticket persists execution root for reconnect

`pkg/src/ticket/interactive_node.rs:24-27,148-162` shows Ticket persists the execution root in its own database via `INSERT_INTERACTIVE_SESSION` and retrieves it via `INTERACTIVE_SESSION_ROOT`. `pkg/src/bridges/discuss/manager.rs:53-64` shows `DiscussBridge::ticket_session_root` queries the ticket service for the execution root. This is the Yach seam — the bridge queries Ticket for the root, not Discuss.

There are two distinct recovery paths with different failure modes:

- **Corv automatic recovery** — re-spawns persisted sessions with `session_cwd: None`. The `spawn_session` fallback uses the configured `agents_workspace`. This is the gap: Corv has no durable record of the original execution root.
- **Yach explicit reconnect** — `chat_ui/page/lifecycle.rs:786` calls `bridge.ticket_session_root(id)`, which queries Ticket via `pkg/src/bridges/discuss/manager.rs:53-64`. A successful query returning `Ok(None)` (no Ticket record for this session) passes `None` through, and the ordinary Corv agents-workspace fallback is allowed. A Ticket service error propagates as `BridgeError`; a missing ticket service returns `BridgeError::ServiceUnavailable`. Reconnect fails closed and surfaces the error in `reconnect_errors` only on those error paths, not on `Ok(None)`.

This is not a promise of always-correct directory restoration — the two paths behave differently.

## Session ID vs ACP anchor

The persistent Discuss ACP anchor (the provider-side `acp_session_id`) is different from the Sluice session ID. The session ID is Yach-owned and persisted by Ticket. The ACP anchor is provider-owned and persisted by Discuss. The execution root (directory) is not part of either anchor — it is a separate piece of state persisted by Ticket.

## SessionReady relay path

`pkg/src/ticket/completion.rs:145-152` shows the independent completion listener catches `DiscussBroadcast::SessionReady { sluice_session_id }` and sends `SequenceEvent::SessionReady(sluice_session_id)` into the Ticket actor. The Ticket actor then updates its retained state and broadcasts `TicketBroadcast::SessionChanged { session_id }` and `TicketBroadcast::TicketChanged { ticket_id }`. The relay is one-way: Discuss broadcasts SessionReady, the listener forwards it to Ticket, Ticket updates state and broadcasts its own changed events.

## SessionFailed is a stream event, not a broadcast

`pkg/src/bridges/discuss/manager.rs:93,127-135` shows `DiscussStreamEvent::SessionFailed { sluice_session_id, error, .. }` is caught by the bridge's stream loop and forwarded to Ticket via `relay_session_failure` (`pkg/src/bridges/discuss/manager.rs:153-164`), which calls `TicketSudoService::record_interactive_failure`. It is not a broadcast — it is a typed stream event forwarded by the bridge router.

## Bridge is a relay, not an owner

`pkg/src/bridges/discuss/manager.rs:28-46` shows `DiscussBridge` holds `Arc<Mutex<State>>` for retained state and optional service references. It does not own the Discuss controller. `send_user_turn` (`pkg/src/bridges/discuss/manager.rs:205-224`) queries `dispatch_get_session_driver` to check if the session is harness-driven; if so, it rejects the send with `BridgeError::HarnessDrivenSession`. The bridge is a relay that queries the Ticket driver and gates the send path — it does not claim ownership of the session or the worker.

There are no generic user guarantees about harness join takeover or worker stop. The bridge relays failures and queries drivers; it does not promise to observe a harness join when no producer is present.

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
