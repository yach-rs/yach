---
title: 1038 Mobile v1
description: Build the first version of the Yach mobile app.
updated: 2026-12-03
---
## Goal

See sessions operated by my Yach desktop and steer or make decisions while away. The paired host remains the source of truth and runs the work; the phone is a remote interface, not another execution host.

## v1 scope — desktop Chat functional parity

Mobile v1 provides the same functionality as the desktop Chat screen, in a phone-appropriate layout. Desktop Chat is the reference for what users can see and do, including its sidebars, live build output, and the file viewer and project overview where Chat opens them. This does not require copying the desktop layout or implementing unrelated workspaces. The Chat view scope is settled; planning should verify parity against the desktop screen rather than choose a subset of features.

## Pairing and machine identity

**The phone is a normal same-user machine.** It keeps its own device key and follows the existing machine lifecycle: Aves invitation and confirmation, normal authentication, an enclave binding, personal-chain enrollment, and normal machine removal. None of these has a phone-specific path. The QR is a mobile pairing interface, not a different kind of enrollment. The phone's role as a remote interface does not change its machine identity.

The phone connects to the host the user selects. Pairing with one host does not by itself authorize a connection to another; existing peer admission rules apply. Switching between hosts the phone has already admitted is implemented. Adding a host from the phone is disabled in the Me view with the reason that the invitation would re-adopt this phone, so the plan's intentional guard against re-adoption stands. Requirements v13 expect adding a host to open pairing from Me; Plan v8 and the source disable it to avoid re-adoption. The desktop invitation QR and scan is the initial pairing path for a phone, not a way to add another host from Me.

The host displays the invitation QR under **Machines → Pair mobile**; the phone scans it. After normal pairing confirmation, the phone first completes an authenticated bus-to-bus request/reply with the selected host, then phone Hermes sends a ping through the pipe and receives host Hermes's pong. Show a visual Bill celebration on both the phone and the desktop only once both checks succeed; it is not an earned award and does not change the user's profile. These checks prove connectivity; they do not replace or change machine enrollment. The sequence, failure behavior and evidence limits are in [machine pairing and removal](../../../../engineering/architecture/machine-pairing-and-removal.md#mobile-pairing-and-connectivity-proof).

Source: the phone's scanner is Google Code Scanner on Android. iOS scanning is deferred, so iOS cannot start pairing from the QR.

```mermaid
flowchart LR
    Phone[Phone with its own device key]
    Phone <-->|Pair and connect directly| Desktop[Desktop]
    Phone <-->|Pair and connect directly| Cloud[Cloud node]
    Phone <-->|Pair and connect directly| Laptop[Laptop]
```

## Mobile Chat — initial architecture

Uranus renders the remote session view and forwards user actions. Phone Hermes is the remote Chat client and talks directly to host Hermes. **One pairing, one authentication path, and one stream connection per selected host.** Reuse existing Aves peer pairing and JWT authentication. Mobile Chat does not depend on PRD 1028's messaging operations.

**Inherited Aves scope:** Machine gives phone and host Hermes one inbound and one outbound stream per connected paired machine, on the same existing Iroh P2P gossip connection. Together they form one Hermes pipe. The other Aves change replaces the legacy machine-key entry API with one `keyring-core` path for desktop and mobile. Existing installations keep the same credential store, namespace and entry, with no migration, key reset or machine identity change. The mobile side initializes the native store and sets the `keyring-core` default (`pkg/poseidon/src/mobile/platform.rs`).

The pipe, its frames, calls, feeds and losses are described in [peer pipe](../../../../engineering/architecture/peer-pipe.md).

### Ordinary domain data

Phone Hermes builds its own read store from the selected host's exposed domain reads, keyed by host and object ID. Uranus reads the store, not the desktop UI.

The initial plan said remote reads would not subscribe to host invalidations. The implementation changed this. The phone follows the host's work-domain broadcasts over the pipe (`FeedSelection::Broadcasts`) and re-reads the affected unit with published host operations. Desktop in-process cache invalidations are not forwarded; the broadcasts are the domain events that feed the store.

## Live Chat

On the stream the phone sends a feed identifier and resume cursor. Host Hermes checks that the requested feed is available to the authenticated peer before sending data. The phone can send subscription controls; the host sends a snapshot and ordered updates. Host Hermes uses its existing bounded event buffer, preserves order per session, and fans out without slowing desktop Chat. **Agreed v1 scope:** Stream full transcript and tool activity only for the conversation open on the phone. While connected, also deliver lightweight pending-question and tool-permission signals for all sessions the phone can see, including conversations not open on the phone. Include session and request IDs and signal when a request is resolved so stale prompts clear. Do not stream background transcripts. After reconnect, reconcile signals against the host's current pending requests. The snapshot and stream share a cursor so no update can fall between them.

On disconnect, host Hermes drops that subscription; the agent turn and other subscribers keep going. On reconnect within a session, the phone resumes from a cursor the host buffer still retains, or takes a fresh snapshot. It does not resend the last prompt. Source does not show a saved cursor persisting across an app restart, so the design's cold-restart resume is not shown by source.

Source: the transcript stream, resume cursor, snapshot-or-suffix, disconnect and reconnect behave as described. Pending-question and permission signals and their resolutions follow only the open conversation. Other visible rows receive a chat mark (`NeedsDecision`) and no request IDs or resolution signals. This is narrower than the agreed scope.

### Live build output — required in v1

Phone Hermes can follow a selected build run's live stdout and stderr. Host Hermes uses its existing build log feed, which tails the host's files; the phone does not read host file paths or expect log text in the build record.

Build output uses the same Hermes connection as Chat.

Source: the phone's Chat builds page follows `BuildOutput` feeds (`pkg/uranus/src/chat_pages.rs`).

## Actual state

This records what the source wires as of 2026-12-03. It does not mark anything shipped.

### Wired in source

- **Pairing and proof:** the sequence in [machine pairing](../../../../engineering/architecture/machine-pairing-and-removal.md#mobile-pairing-and-connectivity-proof).
- **Dashboard** (`pkg/uranus/src/dashboard.rs`): ticket groups from the store. Visible rows report their visibility, which drives the chat marks followed over the pipe.
- **Project** (`pkg/uranus/src/project.rs`): needs-you, in-flight, folder and routine sections, and create-ticket. The folder section shows the project root path and checked-out branch. The working-tree dirty count only decides whether the folder section is available; the count itself is not displayed.
- **Ticket** (`pkg/uranus/src/ticket.rs`): stages, tasks, reviews, workbooks and locations. Actions come from `hermes::ticket_actions` (`pkg/hermes/src/store/tickets.rs`): setup approval, approve, give direction, start, open chat, reopen, archive and cancel. Give direction opens the stage's conversation. Approve sends `ApproveStage` through the pipe. Open ticket and Inspect are not offered on the open ticket.
- **Chat** (`pkg/uranus/src/chat*.rs`): transcript, composer with attachments, queue with send-now, edit and delete, pickers for agent, model, command, mode and config, permission and elicitation answers, session menu, turn cancel, and chat-level approve.
- **Chat pages:** workbooks, tasks, reviews (with review creation), and builds with run start, run cancel and live output.
- **File viewer** (`pkg/uranus/src/file.rs`): document rendering and highlighting.
- **Me** (`pkg/uranus/src/me.rs`): the selected host's user identity and Bills, read from the store; a **My machines** list of admitted hosts with switching between them; display, typography, text size, line height and notification preferences.

### Not wired, or wired differently from the agreed design

- **Continue in** (design §6, carried into the requirements) is missing on the phone. Its label and action kind exist, but ranking never produces it, so no control appears.
- **Phone notifications:** Android uses a live, connected-host feed for chat requests and ticket updates, with device-local notification preferences. Preview text contains only the event type. No disconnected delivery or iOS delivery; Android device verification is pending.
- **Chat transcript Copy and Message details** and **file viewer blame** controls do nothing when tapped. Blame is served by the host but the phone never requests it.
- **Live signals** are narrower than the agreed scope (see Live Chat).
- The **Machines** accordion in the profile comp is superseded by **My machines** in the Me view. The comp's other profile content is not superseded.

## Non-goals for v1

- Per-project mobile opt-in for session visibility.
- Phone-hosted execution, or running any host's work on the phone.
- Streaming background transcripts.
- iOS QR scanning, deferred.
- Any change to Aves machine identity, or migration of existing installations.

## Designs

The comps for this ticket are in [designs/](designs/). They are matched to the views by filename, and their layout is intent, not a capture of the built app. The Machines accordion in the profile comp is superseded by My machines; the comp's other content is not.

No Android QA captures exist for this ticket.

## Evidence

- Source: the files named above, read on 2026-12-03.
- A scoped review turn ran Validation and an Android build, and both passed. That is build evidence only. It is not runtime, device or parity evidence.
- No iOS, real-device, cross-network, relay or visual QA has been run.
- Limits: the proof tests run only for mobile targets, and the pipe has no behavioral test for ping, pong, receipt or grant denial.

## Settled scope and connectivity verification

- **Session visibility:** The baseline is the selected host's existing session visibility, with feed access checked for the authenticated peer. A separate per-project mobile opt-in is not part of the agreed design; adding one would be a new product choice.
- **Decisions:** v1 includes agent questions, tool permission requests, and ticket gate approval.
- **Connectivity verification:** With host Yach running, verify the existing Aves/Iroh path across networks, including relay behavior. This is a verification item, not a choice of transport. Keeping host Yach running and delivering notifications while the phone is disconnected are separate concerns, not open decisions for this connection design.
