---
title: Peer Pipe
type: architecture
updated: 2026-12-03
references:
  - pkg/hermes/src/pipe/mod.rs
  - pkg/hermes/src/pipe/transport.rs
  - pkg/hermes/src/pipe/types.rs
  - pkg/hermes/src/pipe/client_calls.rs
  - pkg/hermes/src/pipe/client_feeds.rs
  - pkg/hermes/src/pipe/host_calls.rs
  - pkg/hermes/src/pipe/host_feeds.rs
  - pkg/hermes/src/store/host.rs
  - pkg/hermes/src/store/tickets.rs
  - pkg/hermes/src/errors.rs
  - pkg/poseidon/src/desktop/application.rs
  - pkg/poseidon/src/mobile/controller.rs
  - pkg/poseidon/src/mobile/proof.rs
  - pkg/uranus/src/shell.rs
  - pkg/uranus/src/chat_pages.rs
  - pkg/uranus/src/ticket.rs
  - pkg/hades/src/app.rs
---

## Purpose

One authenticated connection per admitted, paired machine carries Hermes calls and feeds from a **client** (the phone) to its selected **host** (the desktop that runs the work). The host decides what a peer may do. The client never executes work locally. Pairing and the connectivity proof are in [machine pairing](machine-pairing-and-removal.md#mobile-pairing-and-connectivity-proof).

## Ownership

| Layer | Owns |
|---|---|
| Aves `Machine` | One bidirectional pipe per admitted peer (`register_pipe_consumer`); revocable send and receive halves |
| Aves `Auth` | Peer identity, and `read_peer_grants`, which decides the host-side grant |
| Hermes `pipe/transport.rs` | Frame codec, proof protocol, host grant gate, per-peer task, losses |
| Hermes `pipe/client_*` | The client's calls, selected host, followed feeds and reconnect bookkeeping |
| Hermes `pipe/host_*` | Runs authorized calls on the host's services; produces feed updates |
| Poseidon | Installs the one consumer; the phone's proof and host selection (`mobile/controller.rs`); desktop installs the host side (`desktop/application.rs`) |
| Uranus | Renders the views and calls `PipeClient`; never touches the transport, pairing or proof |

## Wire

Proof frames and application frames share the stream and are told apart by their first two bytes.

| Frame | Bytes | Meaning |
|---|---|---|
| Proof | `00 11` (length 17), kind `1` ping, `2` pong, `3` receipt, then a 16-byte nonce | Proves the peer pipe works |
| Application | `00 00` marker, 4-byte length, kind `1` call, `2` reply, `3` feed, then the JSON body | Bounded to 512 KiB per call body and per feed message |

The host answers a ping with a pong before any grant check. It emits a `PeerProof` only for a receipt that matches its outstanding nonce. The client sends a receipt only after the application confirms both checks, and only for the nonce it last saw pong for.

## Host admission

- Each installed pipe carries a `Host` reference, `grant()` reads the peer's grants with a 3-second bound. A peer is allowed only with `OperationGrants::All`; sharing peers with a closed operation list are refused.
- Grant changes arrive on the admission watch. When a peer loses its grant, its open feed subscriptions are cancelled and aborted; later calls are answered `NotAuthorized`.
- Caps: 64 concurrent host tasks per pipe, and 64 feed subscriptions. Exceeding a cap ends the pipe.
- A closed pipe aborts every task it started, so a dropped phone releases its feeds. Running agent turns are not cancelled by a dropped feed.

## Calls

- `PipeClient::request` takes a typed `Call` and sends it only while the selected host is **proven** for the current selection generation. Otherwise it returns `NotReady`.
- Each call carries a correlation UUID and the generation. A reply settles the call only when host and generation still match.
- A call is never retried automatically. The result is one of the outcomes below.

| Outcome | Cause | Uranus shows |
|---|---|---|
| Success | `CallResult::Success` | Populated |
| `NotAuthorized` | Host refused the peer's grant | Not authorized |
| `Host` | `CallResult::HostError`; the host logged the cause | Host error with retry |
| `OutcomeUnknown` | No reply in 30 s, or the pipe was lost while the call was pending | Outcome unknown (no automatic retry) |
| `StaleGeneration` | The waiter was dropped after reselection | Stale generation |
| `NotReady`, `TransportUnavailable`, `Capacity` | No proven host, or 64 calls already in flight | Transport unavailable |

Calls use two paths. The **pipe `Call`** carries user-path mutations and live-session commands: approve stage, cancel or archive ticket, setup approval, build run and cancel, review creation, turn and queue commands, permission and elicitation answers, and `Blame`. The **published bus operations** (`RemoteHost::call`, looked up by name from generated descriptors) carry store reads and some ticket mutations such as `launchCurrentStage`. A bus failure maps as follows: transport or wire failure is `OutcomeUnknown`, rejection is `NotAuthorized`, a domain failure is `HostError`, and disabled connectivity is `TransportUnavailable` (`pkg/uranus/src/shell.rs`, `bus_status`).

`Blame` is served by the host and validated to a confined relative path. The phone's Uranus views do not issue it.

## Feeds

A client subscribes with `Subscribe { generation, subscription, selection }`. The host replies with `Update` messages, or `Refused` when it will not feed the selection. A refusal ends only that subscription, never the pipe. `Unsubscribe` ends one subscription. A newer subscription with the same ID replaces the old one.

| Selection | Host produces | Client holds |
|---|---|---|
| `Transcript { session, cursor }` | Snapshot or suffix of stream events | Transcript in the followed bridge |
| `Signals { sessions }` | Pending decisions snapshot, resolutions, queue snapshot and queue events | Decisions and queue for the open conversation |
| `ChatStates { subjects }` | Chat mark per ticket or session | Marks for rows on screen |
| `BuildOutput { ticket, run }` | Output tail, then live updates | Latest tail of the followed run |
| `Broadcasts` | Work-domain broadcasts; `BroadcastsReset` at start and on lag | Feeds the following store and bridge |

**Cursors.** A transcript cursor is `(epoch, offset)`. The host resumes from a cursor only if its epoch matches and its offset is inside the retained range, and then sends a suffix. Otherwise it sends a snapshot. Retention is 256 KiB of events per epoch.

**Idle.** A chat is `Idle` only with positive evidence: a stop reason or a host idle revision. Otherwise it is `Unknown`.

**Build output.** Text only; host log paths never cross the pipe. When an encoded update exceeds 512 KiB, the host drops the older half of each stream until it fits. Output is trimmed at the front, so the newest text survives.

**Signals scope.** Pending-request and queue signals follow only the open conversation. Other visible sessions get chat marks, including `NeedsDecision`.

## Losses, reproof and reconnect

1. Every installed pipe has a `PipeConnection` identity, distinct from the peer. Installing a newer pipe for a peer emits a `PipeLoss` for the old one. Ending a pipe emits one for itself.
2. The client settles its proven pipe on a matching loss. Pending calls end `OutcomeUnknown`, the active pipe clears, and the phase becomes `TransportUnavailable`. A lagged loss listener is reconciled against the installed pipe.
3. Poseidon's loss listener sends `Reconnect`. The controller re-runs the proof quietly. It shows a screen only on failure.
4. After a successful proof, `confirm_proof` re-subscribes broadcasts and the open conversation's feeds. The transcript resumes from the bridge's cursor. Build output and marks are re-sent for what is on screen.

A new selected host gets a new store and bridge. Reselecting the same host keeps them, and the store reads again once broadcasts are live.

## Store and presentation

- `RemoteHost` and the store's `Reads` select local dispatch or the paired host by domain (project, ticket, user, workshop). The store is built over work-domain broadcasts from the `Broadcasts` selection, and a broadcast or lag makes it re-read the affected unit (`Store::follow`, `resync`).
- The host's desktop in-process cache invalidations are not forwarded. The client sees only the work-domain broadcast events, so a following store re-reads on those events rather than subscribing to host cache state.
- Uranus reads the followed store and the client's state, and redraws on store change. Views reach the host only through `PipeClient`, its `RemoteHost` handle and the store. Calls run on the backend runtime, and their outcome is written back on the UI thread.

## Where to find code

| Need | Location |
|---|---|
| Frame, proof and grant gate | `pkg/hermes/src/pipe/transport.rs` |
| Wire enums and bounded codec | `pkg/hermes/src/pipe/types.rs` |
| Host call dispatch | `pkg/hermes/src/pipe/host_calls.rs` |
| Host feed producers | `pkg/hermes/src/pipe/host_feeds.rs` |
| Client calls and outcomes | `pkg/hermes/src/pipe/client_calls.rs` |
| Client selection, feeds, losses | `pkg/hermes/src/pipe/client_feeds.rs` |
| Phone proof and reconnect | `pkg/poseidon/src/mobile/proof.rs`, `controller.rs` |
| Desktop host installation | `pkg/poseidon/src/desktop/application.rs` |
| Views and action outcomes | `pkg/uranus/src/shell.rs`, `chat_pages.rs`, `ticket.rs` |

## Evidence limits

- `transport.rs` tests only the frame round-trip and build-output bounding. Ping, pong, receipt, grant denial, losses and feed cursors have no behavioral test in this crate.
- Mobile-only modules compile only for Android and iOS, so their tests do not run in `make zedy` or desktop `make test`.
- No device, cross-network or relay run has exercised the pipe.
