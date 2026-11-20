# Bridges — Typed Backend/UI Delivery

- **1002 approved transition:** session-driver tracking moves from the readiness service to the Ticket bus domain; `send_user_turn` keeps its existing harness-driver rejection through that domain boundary. Do not retain a parallel readiness service. Other bridge operations remain available as before. Project owns workspace operations; the native bridge uses existing bus and privileged service contracts.
- Bridges are runtime-owned, independent of any window. Keep stream receivers alive through backend shutdown; stop owned tasks afterward.
- Route Discuss streams and lifecycle/status broadcasts by typed application session ID. Retain unanswered permission/elicitation requests for late views; do not discard them with bounded display history.
- Keep bounded retention and explicit overflow/lag reporting. Do not silently present incomplete history/status as authoritative or lose a user decision.
- Use Corv's typed service controls, including inspector reserve-before-start and explicit inspector disposal. Do not rebuild ACP execution or a JSON/webview transport.
- GPUI observers retain their tasks, use weak entities, and update through foreground contexts. View disposal detaches its observer; it must not accidentally cancel another view's shared parent session.
- Native command execution belongs to the existing Tokio runtime. Do not perform backend work on GPUI's foreground executor or create another runtime.
- Notifications use terminal Flow success/failure broadcasts and generic content only. No invented email/RSS events, message previews, or startup notifications. Do not log notification contents.
- Bridges forward typed Discuss stream events from the backend to chat_ui; they do not own chat-page presentation, stream-header rendering, or per-turn provider-option polling. Stream-header refresh on provider option changes is the chat page owner's concern.
- `DiscussBridge::send_user_turn` checks the Ticket domain's session driver; a harness-driven session returns `BridgeError::HarnessDrivenSession` before dispatch. All other bridge operations remain available regardless of driver.
- Discuss sends and reconnects ensure the session's Sonya association first (`ensure_sonya_session`). A pending directory move returns `BridgeError::SonyaMovePending`; never dispatch into a session whose move is pending.
- Keep reusable components free of bus/service dependencies. Presentation belongs in the UI owner, not the bridge manager.
- Preserve typed local failures and the common `YachError` boundary. Tests remain peers of their manager, mounted from the owning `mod.rs`; do not widen implementation visibility for tests.
- Yach-authored status/warning/error text displayed by views comes from [application_ui/labels](../application_ui/labels/AGENTS.md), including lag, eviction, capacity, and stream-closure messages. Do not add a bridge-local text catalog. Preserve provider-supplied messages as external data; tracing messages remain at their call sites.

Follow [root rules](../../../AGENTS.md) and [test standards](../../../docs/engineering/standards/tests.md). Tests must not invoke real providers, notifications, keyrings, or user data.
