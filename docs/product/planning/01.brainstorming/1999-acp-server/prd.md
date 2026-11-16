---
title: 1999 Zed ACP integration
description: Unapproved research into Zed as a surface for a Yach-supervised ACP session, including missing ingress, fidelity, and security boundaries.
roadmap_row: oh-yeah
depends_on: [1001]
type: architecture
updated: 2026-11-05
status: research · not approved for implementation
references:
  - docs/zarchives/early-iterations/orchestration.md
  - pkg/src/backend.rs
  - pkg/src/application.rs
  - pkg/src/application_runtime/instance.rs
  - pkg/src/bridges/discuss/manager.rs
  - pkg/src/qa/session.rs
  - pkg/src/bridges/AGENTS.md
  - docs/engineering/standards/security.md
  - AGENTS.md
---

**Status:** Independent research, not a design decision or implementation approval. It explores Zed as an interactive surface for one Yach-supervised session, with ticket-overlay nudges waiting until the active turn finishes. This document distinguishes that intent from existing capabilities; it does not commit to Zed or a particular harness.

## Conclusion

A Zed-spawned ACP adapter forwarding to the already-running Yach backend is plausible, but **not currently attachable**: Yach has no standing production cross-process ingress for the adapter. A new authorized boundary and an ACP agent-facing translation would be necessary, and their fidelity and security are unproven. Starting a second Yach backend to avoid that boundary conflicts with the existing single-instance and single-runtime direction. Corv already acts as an ACP **client** to harnesses; that does not make Yach an ACP **agent** to Zed.

The most important distinction is between OpenCode's native shared-service inbox and its ACP interface. The former offers durable admission and steer/queue delivery; the latter starts a private server and rejects a second prompt while one is active. Neither automatically provides a shared Zed/Yach session or the requested nudge policy.

## Verified boundaries

### Yach and Corv today

- [`backend.rs`](../../../../../pkg/src/backend.rs) installs a disabled RPC listener, exposes an in-process bus context and typed Discuss streaming service, and injects an empty `AssetLibrary`. The application claims an instance per configuration directory before constructing the backend ([`application.rs`](../../../../../pkg/src/application.rs), [`instance.rs`](../../../../../pkg/src/application_runtime/instance.rs)). Live ticket orchestration and its chat association are not implemented ([archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md)).
- The runtime-owned [Discuss bridge](../../../../../pkg/src/bridges/discuss/manager.rs) consumes typed events, keeps bounded retained state, and invokes typed send, cancellation and permission/elicitation controls. Its snapshot and the chat view model are presentation projections, not a verified lossless external event or replay API. Bridge rules require preserving pending decisions and reporting lag or overflow ([rules](../../../../../pkg/src/bridges/AGENTS.md)). The chat composer's local pending-text queue is not evidence of a shared durable orchestration queue.
- Yach supplies Corv's MCP factory, but this is not a standing general-purpose adapter ingress: Corv's direct MCP services are tied to worker connections, and HTTP MCP listeners are leased for particular work. The [QA socket](../../../../../pkg/src/qa/session.rs) is feature-gated developer tooling, not a production interface. Neither establishes an external Discuss streaming/session-control API. A transport factory being installed does not mean a listener is permanently available.
- In sibling Aves source, Corv's `crates/corv/src/session.rs` and `worker.rs` connect to ACP providers as a client; `mcp.rs` supplies worker-scoped services, while `mcp_relay.rs` manages HTTP leases. These sources are outside this repository and are not proposed for modification.

### ACP, Zed and OpenCode V2

- [ACP](https://agentclientprotocol.com/protocol/overview) is bidirectional JSON-RPC: requests receive responses, while notifications do not. The standard [stdio transport](https://agentclientprotocol.com/protocol/transports) launches a child, uses newline-delimited UTF-8 messages and reserves stdout for protocol messages; diagnostics belong on stderr. Zed supports [custom external agents](https://zed.dev/docs/ai/external-agents#custom-agents) launched by command and arguments. No direct attachment to an already-running Yach process is established by those docs.
- ACP negotiates protocol version and capabilities. `session/new` supplies an absolute `cwd` and MCP servers; the agent returns a unique session ID. `session/load` is optional and requires full history replay, whereas optional `session/resume` does not replay. Prompt updates, permissions and cancellation are bidirectional, not a purely synchronous text exchange. See [session setup](https://agentclientprotocol.com/protocol/session-setup) and [prompt turns](https://agentclientprotocol.com/protocol/prompt-turn). Do not advertise features or content types that cannot be honored.
- [OpenCode V2 ACP](https://opencode.ai/v2/docs/cli/acp/) explicitly documents load, list, resume, close, delete, fork, additional directories, configuration options, permissions and capability-dependent elicitation. These are OpenCode's advertised features, not automatic guarantees for Yach or for every Zed version. Its private ACP server exits on stdin close; a process can serve multiple sessions, but only one prompt is active per session and a second prompt errors. Close interrupts active work; load replays saved messages, resume does not.
- The [OpenCode V2 CLI](https://opencode.ai/v2/docs/cli/) describes a separate, shared background service. Its [V2 API](https://opencode.ai/v2/docs/api/) lists session inbox operations, delivery modes and durable inbox events. The [cached research note](../../../../external/opencode/v2-multi-client-session-management.md) reports durable prompt admission with `steer` at safe step boundaries and `queue` at an idle boundary, but its cited session specification was not accessible during this review. Treat those detailed timing and durability semantics as needing independent verification against the deployed service. They are not an ACP promise, and queue is not simply the reported default steer mode. The note mixes source versions and is not authority for ACP behavior.

## Candidate compositions

| Candidate | Feasibility and trade-off |
|---|---|
| **Zed → ACP adapter → existing Yach/Corv** | Closest to the requested single supervising session. Requires a new authenticated, scoped local ingress, a server-side session/event contract and an agent-side ACP mapping. The child may keep connection and request-correlation state, but execution, authoritative session state and any durable queue remain with their designated owner. No existing seam proves this works. |
| **Zed → OpenCode ACP directly; Yach separately coordinates** | Works as a standard editor/harness composition in principle, but OpenCode ACP uses its own private server. It does not establish shared live session identity, Yach ownership, or overlay nudges. Coordinating two surfaces requires an explicit integration and proof; separate conversations must not be presented as one. |
| **Yach and another client → OpenCode shared service** | Native V2 service admission and queue semantics are attractive for OpenCode-specific continuity. A custom ACP-facing adapter and Yach/Corv access to the same service/session would still need validation; stock `opencode acp` is not that adapter. This is provider-specific and must not become a replacement harness or a claim about other providers. |
| **Zed child boots another Yach backend** | Not acceptable as a shortcut for the same configuration: it duplicates authority and conflicts with the instance/runtime direction. A separate configuration is an independent launch, not continuity with the existing backend. An in-process ACP endpoint would also need a real way to connect Zed's spawned stdio child. |

## Design decisions and validation gates

1. **Identity and workspace:** Decide whether Zed `session/new` creates a Discuss session or explicitly adopts a selected existing one. Define durable mappings among ACP IDs, Discuss IDs, provider session IDs and prospective ticket/job identities; do not assume 1:1. Verify `session/load` replay and `resume`, authorization and reconnect behavior before advertising them. Reconcile Zed's absolute `cwd` and any additional roots with the authorized takeoff workspace; reject mismatches rather than silently switching a checkout. ORCH-07/08/09 require interactive workspace preparation, authorized inputs and defined scope; a directory is not a sandbox.
2. **Turn and queue ownership:** Specify whether a Zed prompt waits behind another surface's active turn, errors, or triggers a separate queue. Define ordering, visibility, cancellation of queued items, durability, restart/retry and idempotency. Ticket-overlay nudges must wait for the intended turn boundary; do not map them to default steer or send a second active OpenCode ACP prompt. Determine whether Corv exposes the required admission and completion signals; otherwise this remains unimplemented.
3. **Streams and replay:** Establish a typed, ordered source with session and turn correlation for text, tool calls, status, errors and completion. Map supported ACP content without leaking internal context. Detect lag, overflow and reconnect gaps; provide authoritative replay or report incomplete history rather than silently using bounded UI snapshots. Test concurrent sessions and distinguish active execution from queued input.
4. **Permissions and cancellation:** Map each provider request to the correct ACP client and one authorized responder; prevent duplicate or stale answers across Yach and Zed. Negotiate elicitation support and define safe behavior when absent or disconnected. ACP `session/cancel` is a notification: stop the applicable active work, resolve pending permissions and return the original prompt with `cancelled` after cleanup, per the [protocol](https://agentclientprotocol.com/protocol/prompt-turn#cancellation). Decide whether disconnect detaches or cancels shared work and how pending decisions recover; do not conflate turn cancellation with session deletion.
5. **Security and process boundary:** Authenticate the local peer and authorize each session, path and operation at execution; define endpoint discovery, permissions, credential custody, lifecycle, revocation and resource limits. Validate resolved paths and untrusted MCP commands, arguments and data; never treat editor context or agent output as authority. Preserve provider sandbox/permission boundaries, keep secrets and prompt contents out of logs, and protect stdio framing. Follow [security standards](../../../../engineering/standards/security.md) and [root rules](../../../../../AGENTS.md).
6. **Prove before selecting:** Prototype against the intended Zed, ACP, Corv and OpenCode versions using isolated test data. Exercise initialization, capability negotiation, new/load/resume, streaming and replay, concurrent surfaces, active-turn nudges, cancellation, permission races, process death, reconnect, multiple sessions and workspace mismatch. Run the [ACP compatibility kit](https://agentclientprotocol.com/libraries/testing) and separately verify actual Zed UI behavior and any harness-specific queue guarantees. Record unsupported behavior and failures; a protocol test is not proof of shared-session continuity.

## Related

- [Archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md) — earlier prospective requirements, now carried into the ready build PRDs.
- [Chat session lifecycle](../../../../engineering/architecture/chat-session-lifecycle.md) and [transcript projection](../../../../engineering/architecture/chat-transcript-projection.md) — existing native presentation, not an ACP agent contract.
- [Product](../../../../../PRODUCT.md) — build on existing Aves/Corv and harnesses rather than invent a second runtime.
- 1016 Harness configuration — permission sets, per-session launch configuration and Team materialization for harnesses other than OpenCode. A separate concern from this research: the runtime permission requests and elicitation above are not the static permission sets and launch overlays that PRD owns.
