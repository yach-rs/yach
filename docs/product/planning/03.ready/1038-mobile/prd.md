---
title: 1038 Mobile v1
description: Build the first version of the Yach mobile app.
updated: 2026-12-01
---
## Goal

See sessions operated by my Yach desktop and steer or make decisions while away. The paired host remains the source of truth and runs the work; the phone is a remote interface, not another execution host.

## v1 scope — desktop Chat functional parity

Mobile v1 provides the same functionality as the desktop Chat screen, in a phone-appropriate layout. Desktop Chat is the reference for what users can see and do, including its sidebars, live build output, and the file viewer and project overview where Chat opens them. This does not require copying the desktop layout or implementing unrelated workspaces. The Chat view scope is settled; planning should verify parity against the desktop screen rather than choose a subset of features.

## Pairing and machine identity

**The phone is a normal same-user machine.** It keeps its own device key and follows the existing machine lifecycle: Aves invitation and confirmation, normal authentication, an enclave binding, personal-chain enrollment, and normal machine removal. None of these has a phone-specific path. The QR is a mobile pairing interface, not a different kind of enrollment. The phone's role as a remote interface does not change its machine identity.

The phone connects to the host the user selects. Pairing with one host does not by itself authorize a connection to another; existing peer admission rules apply.

The Mobile Backend ticket proves the pipe and includes only the pairing interfaces needed to reach it. The host displays the invitation QR under **Machines → Pair mobile**; the phone scans it. After normal pairing confirmation, the phone first completes an authenticated bus-to-bus request/reply with the selected host, then phone Hermes sends a ping through the pipe and receives host Hermes's pong. Show a visual Bill celebration on both the phone and the desktop only once both checks succeed; it is not an earned award and does not change the user's profile. These checks prove connectivity; they do not replace or change machine enrollment. Mobile Chat data, actions and UI, and live build output are outside this ticket. **Status:** the pairing, proof and receipt flow is implemented in source; there is no real-device, cross-network or relay evidence, and the proof tests run only for mobile targets. Scanning: source has an Android scanner (Google Code Scanner, unverified on a device); iOS scanning is intentionally unavailable, so iOS cannot start pairing from the QR in source. See [machine pairing and removal](../../../../engineering/architecture/machine-pairing-and-removal.md#mobile-pairing-and-connectivity-proof) for the sequence, failure behavior and evidence limits. Mobile Chat and live build output remain unimplemented v1 scope.

```mermaid
flowchart LR
    Phone[Phone with its own device key]
    Phone <-->|Pair and connect directly| Desktop[Desktop]
    Phone <-->|Pair and connect directly| Cloud[Cloud node]
    Phone <-->|Pair and connect directly| Laptop[Laptop]
```

## Mobile Chat — initial architecture

Uranus renders the remote session view and forwards user actions. Phone Hermes is the remote Chat client and talks directly to host Hermes. **One pairing, one authentication path, and one stream connection per selected host.** Reuse existing Aves peer pairing and JWT authentication. Mobile Chat does not depend on PRD 1028's messaging operations.

**Aves scope:** Machine gives phone and host Hermes one inbound and one outbound stream per connected paired machine, on the same existing Iroh P2P gossip connection. Together they form one Hermes pipe. The only other Aves change is replacing the legacy machine-key entry API with one `keyring-core` path for desktop and mobile. Desktop keeps `keyring`'s existing store selector; Android and iOS initialize their native stores. Existing installations must open the same OS credential store, namespace, and entry and recover the same machine key through the new API. No migration, key reset, or machine identity change.

### Ordinary domain data

Phone Hermes builds its own read store from the selected host's exposed domain reads, keyed by host and object ID. Uranus reads the store, not the desktop UI. Ordinary objects use request/reply and refresh; remote reads do not subscribe to the host's in-process cache invalidations.

## Live Chat

On the stream the phone sends a feed identifier and resume cursor. Host Hermes checks that the requested feed is available to the authenticated peer before sending data. The phone can send subscription controls; the host sends a snapshot and ordered updates. Host Hermes uses its existing bounded event buffer, preserves order per session, and fans out without slowing desktop Chat. **Agreed v1 scope:** Stream full transcript and tool activity only for the conversation open on the phone. While connected, also deliver lightweight pending-question and tool-permission signals for all sessions the phone can see, including conversations not open on the phone. Include session and request IDs and signal when a request is resolved so stale prompts clear. Do not stream background transcripts. After reconnect, reconcile signals against the host's current pending requests. The snapshot and stream share a cursor so no update can fall between them.

On disconnect, host Hermes drops that subscription; the agent turn and other subscribers keep going. On app restart the phone uses the existing pairing and resumes from its last saved cursor if that cursor is still valid in the host buffer; otherwise it takes a fresh snapshot. It does not resend the last prompt.

### Live build output — required in v1

Phone Hermes can follow a selected build run's live stdout and stderr. Host Hermes uses its existing build log feed, which tails the host's files; the phone does not read host file paths or expect log text in the build record.

Build output uses the same Hermes connection as Chat. It is a Mobile v1 requirement, not part of the Mobile Backend ticket.

## Settled scope and connectivity verification

- **Session visibility:** The baseline is the selected host's existing session visibility, with feed access checked for the authenticated peer. A separate per-project mobile opt-in is not part of the agreed design; adding one would be a new product choice.
- **Decisions:** v1 includes agent questions and tool permission requests. Ticket gate approval is a separate action and is not in the agreed v1 operation set.
- **Connectivity verification:** With host Yach running, verify the existing Aves/Iroh path across networks, including relay behavior. This is a verification item, not a choice of transport. Keeping host Yach running and delivering notifications while the phone is disconnected are separate concerns, not open decisions for this connection design.
