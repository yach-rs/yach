---
title: 1034 Mobile v1
description: Build the first version of the Yach mobile app.
depends_on:
- 1028
updated: 2026-11-29
---
## Goal

See sessions operated by my Yach desktop and steer or make decisions while away. The paired host remains the source of truth and runs the work; the phone is a remote interface, not another execution host.

## v1 scope — desktop Chat functional parity

Mobile v1 provides the same functionality as the desktop Chat screen, in a phone-appropriate layout. Desktop Chat is the reference for what users can see and do, including its sidebars, live build output, and the file viewer and project overview where Chat opens them. This does not require copying the desktop layout or implementing unrelated workspaces. The Chat view scope is settled; planning should verify parity against the desktop screen rather than choose a subset of features.

## Pairing topology — initial scope

Pair the phone directly with each host the user wants to reach, using the existing Aves invitation and confirmation. Each host admits and can revoke the phone locally. Pairing with one host grants no access to another. The phone connects to the selected host for Chat; neither pairing nor Chat depends on the personal chain. Approve-once enrollment across hosts is deferred.

```mermaid
flowchart LR
    Phone[Phone with its own device key]
    Phone <-->|Pair and connect directly| Desktop[Desktop]
    Phone <-->|Pair and connect directly| Cloud[Cloud node]
    Phone <-->|Pair and connect directly| Laptop[Laptop]
```

## Mobile Chat — initial architecture

Uranus renders the remote session view and forwards user actions. Phone Hermes is the remote Chat client; there is no separate client component. It uses Aves' existing remote-call API. Aves handles the Iroh connection, target audience, peer JWT, and authenticated dispatch onto the selected host's existing bus. Pair per host with the existing full peer grant; no changes to the existing bus transport or admission, no phone-specific grant policy, and no personal-chain enrollment. Full peer access covers registered operations; it does not make privileged Corv operations remotely callable by itself.

On the host the path is **Aves Bus → Corv**. [PRD 1028 Session Messaging](../../02.designed/1028-session-messaging/prd.md) owns the host message contract and native-bus-only entries. **Planning assumption for 1034:** PRD 1028's host messaging work is complete and available. Mobile consumes that contract; it does not implement or redefine it. Corv already owns session listing and saved history; 1028 supplies the missing pending-request read and native-bus-only send and answer entries. Direct sends do not join the host Hermes queue and may return busy. The new streaming path does not change that behavior.

### Ordinary domain data

Phone Hermes builds its own read store from the selected host's exposed domain reads, keyed by host and object ID. Uranus reads the store, not the desktop UI. Ordinary objects use request/reply and refresh; remote reads do not subscribe to the host's in-process cache invalidations. A full peer grant reaches the operations the host registers remotely, not every local operation.

## Live Chat — Machine owns the connection, Hermes owns the stream

Use the streaming connection's authenticated Iroh peer identity and Aves Machine admission. This connection uses the same Machine-owned endpoints and pairing as the bus, but is not the bus connection. Add the Hermes streaming protocol to Aves' existing native protocol grants and include it in full peer grants. Machine admits only peers granted that protocol and closes their streaming connections if that grant is revoked. No second JWT, stream token, or bus operation to mint one. Session reads, sends, and answers still use PRD 1028; the streaming protocol does not carry those actions.

Reuse Aves' existing privileged in-process `MachinePeerService` as the sudo service boundary. Add only **one typed request/response to that service**, `open_stream(peer_id, protocol)`: the request names the peer and protocol, and the response returns the open stream or a typed error. Do not register a separate service. Phone Hermes calls it with a paired peer ID. Machine resolves the peer, connects on its existing Iroh endpoint, and returns the already-open read and write halves. The live handle stays in process: no new bus operation or MCP exposure.

On the host, Yach supplies a Hermes-backed handler at startup, not a second callable operation. Machine registers the handler on its existing Iroh router, checks the peer's streaming protocol grant on acceptance, and passes the handler the open read/write stream and authenticated peer identity.

Neither Hermes dials, accepts connections, or handles addresses. On the stream the phone sends a feed identifier and resume cursor. Host Hermes checks that the requested feed is available to the authenticated peer before sending data. The phone can send subscription controls; the host sends a snapshot and ordered updates. Host Hermes uses its existing bounded event buffer, preserves order per session, and fans out without slowing desktop Chat. **Agreed v1 scope:** Stream full transcript and tool activity only for the conversation open on the phone. While connected, also deliver lightweight pending-question and tool-permission signals for all sessions the phone can see, including conversations not open on the phone. Include session and request IDs and signal when a request is resolved so stale prompts clear. Use the same Hermes stream; do not stream background transcripts. After reconnect, reconcile signals against the host's current pending requests. The snapshot and stream share a cursor so no update can fall between them.

When Machine detects disconnect, host Hermes drops that subscription; the agent turn and other subscribers keep going. On app restart the phone uses the existing pairing, passes the same admission checks, and resumes from its last saved cursor if that cursor is still valid in the host buffer; otherwise it takes a fresh snapshot. It does not resend the last prompt. Corv and Zeus stay unchanged; streaming does not join the desktop send queue.

```mermaid
flowchart TD
    UI[New: Uranus Chat] <--> Phone(Change: Phone Hermes)
    Phone <-->|1028 reads and actions| Bus[Existing Aves Bus over Iroh]
    Bus <-->|1028 session operations| Corv[Host Corv]
    Phone <-->|Open stream handoff| PM(Change: Phone Aves Machine)
    PM <-->|Bidirectional Iroh stream| HM(Change: Host Aves Machine)
    HM <-->|Accepted stream and peer identity| Host(Change: Host Hermes)
    Corv -->|Existing ordered session events| Host
    Host --> Zeus[Zeus unchanged]
```

### Live build output — required in v1

Phone Hermes can follow a selected build run's live stdout and stderr. Host Hermes uses its existing build log feed, which tails the host's files; the phone does not read host file paths or expect log text in the build record.

Use the same admitted bidirectional Hermes connection as Chat. Identify the build by host ticket and run IDs and check access against the authenticated peer before attaching the feed. Send build output as a distinct message type on the existing stream. No separate token scheme, connection type, or log watcher.

### Changes for 1034

| Area | New or changed |
| --- | --- |
| Uranus | **New:** Mobile Chat UI. Wire the mobile entry to the existing Aves runtime and pairing flow. |
| Phone Hermes | **Change:** Use PRD 1028 for reads and actions; consume Chat updates and live build output, and resume Chat after reconnect. |
| Aves Machine | **Change:** Add one local `open_stream` method and register the host handler at startup. Enforce the streaming protocol grant and hand accepted streams to the handler with authenticated peer identity. |
| Host | **Change:** Host Hermes checks feed access and serves ordered Chat updates and live build output from its existing feeds. |

## Settled scope and connectivity verification

- **Session visibility:** The baseline is the selected host's existing session visibility, with feed access checked for the authenticated peer. A separate per-project mobile opt-in is not part of the agreed design; adding one would be a new product choice.
- **Decisions:** v1 includes agent questions and tool permission requests. Ticket gate approval is a separate action and is not in the agreed v1 operation set.
- **Connectivity verification:** With host Yach running, verify the existing Aves/Iroh path across networks, including relay behavior. This is a verification item, not a choice of transport. Keeping host Yach running and delivering notifications while the phone is disconnected are separate concerns, not open decisions for this connection design.
