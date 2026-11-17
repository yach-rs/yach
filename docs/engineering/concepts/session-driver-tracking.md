---
title: Session Driver Tracking
description: Best-effort Yach or harness driver marks and the Discuss bridge's user-turn send gate, without claiming exclusive session control.
type: concept
updated: 2026-11-17
references:
  - pkg/src/ticket/session.rs
  - pkg/src/ticket/queries/session_tracker_mark.sql
  - pkg/src/ticket/queries/session_tracker_get.sql
  - pkg/src/bridges/discuss/manager.rs
  - pkg/src/bridges/errors.rs
  - pkg/src/application_ui/labels/ticket.rs
---

A best-effort record of whether a provider-owned session is driven by Yach or by the harness app. It is a routing hint, not exclusive control.

## What it is

`SessionDriver` is a two-variant enum: `Yach` or `Harness`. The `session_tracker` table stores one row per known session with a `driver` column constrained to `'yach'` or `'harness'`. `mark_handed_over` writes `Harness`; `mark_taken_back` writes `Yach`. Both use `ON CONFLICT DO UPDATE` so the latest mark wins.

A session with no row is treated as Yach-driven. This default is deliberate: new sessions start under Yach's control unless explicitly handed over.

## The send gate

The Discuss bridge's `send_user_turn` is the only operation gated by the driver. Before dispatching to Corv, it queries `session_driver` and returns `BridgeError::HarnessDrivenSession` when the driver is `Harness`. The error message is explicit: this is best-effort routing, not exclusive control.

All other operations remain available regardless of driver:

- `answer_permission`, `answer_elicitation`, `cancel_elicitation` — pending decisions
- `cancel_turn`, `cancel_session` — lifecycle controls
- `open_inspector`, `dispose_inspector` — subagent inspection
- `snapshot` — state reads

Flow `StartAgent`/`TickAgent` dispatches are never gated by the session driver. The chat composer's user turn goes through `DiscussBridge::send_user_turn` (`chat_ui/composer.rs`), so it IS gated, and a harness-driven session surfaces `BridgeError::HarnessDrivenSession`.

A separate, narrower gate applies to the same write path: the bridge refuses a send into a **closed reconciliation session**. The bridge asks Ticket for the session's root; a closed reconciliation session is reported as not found and the write is refused. Ordinary chats are unaffected — only sessions Ticket records as a closed reconciliation are refused.

## What it does not do

- **No exclusivity.** ACP sessions are provider-owned. Yach cannot prohibit another client from sending into the same session. The tracker records intent, not enforcement.
- **No locking or proof.** There is no mutex, lease, or capability. A harness app can ignore the marker and send anyway; the provider session will accept it.
- **No harness notification.** The marker is Yach-local. The harness app does not receive an event when Yach marks a session as handed over.
- **No release of user work.** A driver mark never ends or hands off a ticket stage; only the user may approve, and only `CancelTicket` terminates a ticket.

## Why best-effort

Provider sessions can have multiple clients. Yach cannot claim exclusive ownership of a Corv session. The tracker gives the UI a signal to avoid sending into a session the user has explicitly opened in their harness, reducing confusing double-input. It is not a security boundary.

## Related

- [Readiness service](../architecture/readiness-service.md)
- [Honest session continuity](honest-session-continuity.md)
