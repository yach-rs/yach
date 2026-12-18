---
title: Peer Pipe
type: architecture
updated: 2026-12-18
references:
  - pkg/poseidon/src/mobile/network.rs
  - pkg/poseidon/src/mobile/network/android.rs
  - pkg/poseidon/src/mobile/network/ios.rs
  - pkg/poseidon/packaging/linux/android/app/src/main/java/me/yach/mobile/YachActivity.java
  - pkg/poseidon/packaging/macos/ios/Bridge/Lifecycle.swift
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
| Aves `Machine` | One bidirectional pipe per admitted peer (`register_pipe_consumer`); revocable send and receive halves; the shared substrate endpoint |
| Aves `Auth` | Peer identity, and `read_peer_grants`, which decides the host-side grant |
| Hermes `pipe/transport.rs` | Frame codec, proof protocol, host grant gate, per-peer task, losses |
| Hermes `pipe/client_*`, `pipe/host_*` | Client calls, selection, feeds and reconnect; host calls and feed producers |
| Poseidon | Installs the one consumer, runs the phone's proof and host selection (`mobile/controller.rs`), forwards platform network changes (`mobile/network.rs`); desktop installs the host side |
| Uranus | Renders the views and calls `PipeClient`; never touches transport, pairing or proof |

## Wire

Proof and application frames share the stream and are told apart by their first two bytes.

| Frame | Bytes | Meaning |
|---|---|---|
| Proof | `00 11` (length 17), kind `1` ping, `2` pong, `3` receipt, then a 16-byte nonce | Proves the peer pipe works |
| Application | `00 00` marker, 4-byte length, kind `1` call, `2` reply, `3` feed, then JSON | Bounded to 512 KiB per call body and per feed message |

The host answers a ping with a pong before any grant check. It emits a `PeerProof` only for a receipt matching its outstanding nonce. The client sends a receipt only after the application confirms both checks, and only for the nonce it last saw pong for.

## Host admission

- Each installed pipe carries a `Host` reference; `grant()` reads the peer's grants with a 3-second bound. Only `OperationGrants::All` is allowed; sharing peers with a closed operation list are refused.
- Grant changes arrive on the admission watch. A peer that loses its grant has its feed subscriptions cancelled and aborted; later calls get `NotAuthorized`.
- Caps: 64 concurrent host tasks and 64 feed subscriptions per pipe; exceeding a cap ends the pipe. A closed pipe aborts every task it started, so a dropped phone releases its feeds. Running agent turns are not cancelled by a dropped feed.

## Calls

- `PipeClient::request` takes a typed `Call` and sends it only while the selected host is **proven** for the current selection generation; otherwise it returns `NotReady`. Each call carries a correlation UUID and the generation, and settles only when host and generation still match.
- Hermes does not automatically resend a pipe call.

| Outcome | Cause | Uranus shows |
|---|---|---|
| Success | `CallResult::Success` | Populated |
| `NotAuthorized` | Host refused the peer's grant | Not authorized |
| `Host` | `CallResult::HostError`; the host logged the cause | Host error with retry |
| `OutcomeUnknown` | No reply in 30 s, or the pipe was lost while pending | Outcome unknown (no automatic retry) |
| `StaleGeneration` | The waiter was dropped after reselection | Stale generation |
| `NotReady`, `TransportUnavailable`, `Capacity` | No proven host, or 64 calls in flight | Transport unavailable |

Two paths carry calls. The **pipe `Call`** carries user-path mutations and live-session commands (approve stage, cancel or archive ticket, setup approval, build run and cancel, review creation, turn and queue commands, permission and elicitation answers, and `Blame`). `Blame` is served by the host, validated to a confined relative path, and never issued by Uranus. The **published bus operations** (`RemoteHost::call`, looked up by name from generated descriptors) carry store reads and some ticket mutations such as `launchCurrentStage`. A bus transport or wire failure is `OutcomeUnknown`, rejection is `NotAuthorized`, a domain failure is `HostError`, and disabled connectivity is `TransportUnavailable` (`pkg/uranus/src/shell.rs`, `bus_status`).

## Feeds

A client subscribes with `Subscribe { generation, subscription, selection }`. The host replies with `Update` messages, or `Refused`, which ends only that subscription. `Unsubscribe` ends one subscription; a newer subscription with the same ID replaces the old one. The `Broadcasts` selection is the feed the following store reads from.

| Selection | Host produces | Client holds |
|---|---|---|
| `Transcript { session, cursor }` | Snapshot or suffix of stream events | Transcript in the followed bridge |
| `Signals { sessions }` | Pending decisions, resolutions, queue snapshot and events | Decisions and queue for the open conversation |
| `ChatStates { subjects }` | Chat mark per ticket or session | Marks for rows on screen |
| `BuildOutput { ticket, run }` | Output tail, then live updates | Latest tail of the followed run |
| `Broadcasts` | Work-domain broadcasts; `BroadcastsReset` at start and on lag | Feeds the following store and bridge |

- **Cursors:** `(epoch, offset)`. The host sends a suffix only when the epoch matches and the offset is inside the 256 KiB retained range; otherwise a snapshot. A chat is `Idle` only with a stop reason or host idle revision; otherwise `Unknown`.
- **Build output:** text only, host log paths never cross the pipe. Above 512 KiB the host drops the older half of each stream until it fits.
- **Signals scope:** pending-request and queue signals follow only the open conversation; other visible sessions get chat marks, including `NeedsDecision`.

## Losses, reproof and reconnect

1. Every installed pipe has a `PipeConnection` identity distinct from the peer. Installing a newer pipe emits a `PipeLoss` for the old one; ending a pipe emits one for itself.
2. The client settles its proven pipe on a matching loss: pending calls end `OutcomeUnknown`, the active pipe clears, the phase becomes `TransportUnavailable`. A lagged loss listener is reconciled against the installed pipe.
3. Poseidon's loss listener sends `Reconnect`; the controller re-proves quietly and shows a screen only on failure. After a successful proof, `confirm_proof` re-subscribes broadcasts and the open conversation's feeds; the transcript resumes from the bridge's cursor, and visible build output and marks are re-sent. A new selected host gets a new store and bridge; reselecting the same host keeps them, and its store re-reads once broadcasts are live.

## Store and presentation

`RemoteHost` and the store's `Reads` select local dispatch or the paired host by domain (project, ticket, user, workshop). A broadcast or lag makes the store re-read the affected unit (`Store::follow`, `resync`). Desktop in-process cache invalidations are not forwarded.

Uranus redraws from the followed store and client state; views reach the host only through `PipeClient`, its `RemoteHost` handle and the store. Calls run on the backend runtime and return to the UI thread.

## Connectivity conformance (iroh 1.7.0)

Relay and discovery policy is unchanged. Each row is labelled **baseline** (existing and compliant), **Aves fix** (per the Code+Review delivery; checked sibling source, not confirmed in an integrated Yach build) or **Yach fix** (this repository). Aves paths are relative to the sibling checkout root.

| Area | Label | Evidence |
|---|---|---|
| Endpoint lifetime | baseline | `crates/aves/src/machine/peering.rs` `prepare`, `transition`: one substrate endpoint, replaced only on a real connectivity transition |
| Known-peer dialing | Aves fix | `crates/aves/src/machine/peering.rs` `redial` dials with the saved hinted address. `crates/aves/src/auth/pairing.rs` `remember_endpoint` saves the address a confirmed peer reports, only when it carries hints that match that peer (set in `receive_first_contact` and `refresh_audience`; persisted only if configured). `local_endpoint` sends live `Endpoint::addr()`. `connect_known` falls back to dialing by peer key if the hinted dial fails |
| First usable path | baseline | `crates/aves/src/machine/peering.rs` `redial` and `crates/aves/src/bus/remote.rs` `call` establish the connection and use it at once; nothing waits for `online()` or a direct path |
| Connection and stream reuse | Aves fix | `crates/aves/src/auth/pairing.rs` `shared_connection`, `refresh_audience`; `crates/aves/src/bus/remote.rs` `call`, `connection`, `accept`. One Auth refresh and one Bus connection per peer; operations use separate streams; a failed stream does not cancel its siblings; ALPNs stay separate |
| Network change and resume | Yach fix | `pkg/poseidon/src/mobile/network.rs` and the platform entry points, traced below |

**Retries and outcomes.** Hermes does not resend a pipe call. In Aves, `bus/remote.rs` `call` retries the stream open once, and only when it fails before any request bytes are written. `auth/pairing.rs` `refresh_audience` retries once on a reused connection. `crates/aves/src/machine/peering.rs` `call_remote_operation_with` keeps per-operation audience refresh and issues a fresh peer JWT for every call, so reuse never widens admission. Once request bytes are written, an operation is never sent again. Hermes is unchanged by these fixes.

**Network change trace** (iOS calls the same notifier from its foreground hook):

```text
YachActivity.onLinkPropertiesChanged    API 24+ default-network callback
  → networkChanged() → network::notify()   try_send on capacity 1; a pending signal absorbs later ones
  → controller loop: network.recv()
  → dispatch_network_change(&session.backend)   takes the backend lock; connectivity checked here
      connectivity off → skip dispatch
      connectivity on  → Endpoint::network_change() on the current endpoint
```

The lock is the one `MobileSession::stop` takes, so stop waits for an in-flight dispatch. There is no backend clone or detached worker. The connectivity check and `network_change` are not atomic; connectivity can change between them. Android also signals on `onAvailable`, `onLost` and `onResume` (API 21–23: `onResume` only). iOS signals from `didBecomeActive`, which complements iroh's route monitor (netwatch); Yach adds no monitor. Neither platform stops or restarts the backend.

## Where to find code

| Need | Location |
|---|---|
| Frame codec, proof, grant gate, wire enums | `pkg/hermes/src/pipe/transport.rs`, `types.rs` |
| Host calls and feed producers | `pkg/hermes/src/pipe/host_calls.rs`, `host_feeds.rs` |
| Client calls, selection, feeds, losses | `pkg/hermes/src/pipe/client_calls.rs`, `client_feeds.rs` |
| Phone proof, reconnect and network notifier | `pkg/poseidon/src/mobile/proof.rs`, `controller.rs`, `network.rs`, `network/android.rs`, `network/ios.rs` |
| Desktop host installation | `pkg/poseidon/src/desktop/application.rs` |
| Views and action outcomes | `pkg/uranus/src/shell.rs`, `chat_pages.rs`, `ticket.rs` |

## Evidence limits

- `transport.rs` tests only the frame round-trip and build-output bounding. Ping, pong, receipt, grant denial, losses and feed cursors have no behavioral test in this crate.
- Mobile-only modules compile only for Android and iOS, so their tests run in neither `make zedy` nor desktop `make test`. No mobile-target compile, device, cross-network, relay or speed evidence exists for the connectivity changes.
- `ready_control_action_precedes_network_signal` repeats the select arm order and does not drive the controller loop. No test forces a real Bus `open_bi` failure on a connection that still looks live; only the stale-connection path is covered.
- The last recorded Yach validation failed: `hades` does not compile against the Aves 0.47.0 Coordination API, so no Yach gate pass covers these changes.
- The Aves fixes are not confirmed in an integrated Yach build. When checked, `.cargo/local.toml` had its `[patch]` declarations commented out; this page does not state the effective Cargo resolution, and no compile pass was run.
