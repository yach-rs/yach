---
title: Peer Pipe
type: architecture
updated: 2026-12-22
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

Relay and discovery policy unchanged. **baseline** = existing/compliant, **Aves fix** = checked sibling source not yet in Yach, **Yach fix** = this repo. Key points: endpoint lifetime baseline; known-peer dialing Aves fix; first usable path baseline; connection/stream reuse Aves fix; network change Yach fix (`mobile/network.rs`). Hermes doesn't resend pipe calls. Aves retries stream open once before request bytes; audience refresh per-operation. Network change traced: Android `YachActivity.onLinkPropertiesChanged` → `networkChanged()` → controller loop → `dispatch_network_change` (backend lock, connectivity check). iOS `didBecomeActive` complements iroh netwatch. Neither platform stops/restarts backend.

## Host feature advertisement

Each host advertises four independent feature flags in `HostFeatures`:

| Flag | Covers |
|---|---|
| `project` | `OpenTerminal`, `TerminalInput`, `ResizeTerminal`, `CloseTerminal`, `ListRepositoryFolder`, `ReadRepositoryFile`, `ListLinkedPhaseSets` |
| `scope_sessions` | `EnsureScopeSession`, `OpenResearcherSession` |
| `builds` | `ListBuildLinks`, `SaveBuild`, `DeleteBuild`, `LinkBuild`, `UnlinkBuild` |
| `machine_names` | `ReadNamedMachines` |

The client discovers these via `Call::ReadBuildRun { run_id: Uuid::nil() }`. This call is not gated by a required feature; older hosts answer it with `HostError` but populate the `features` field in the reply. The client caches the result per connection identity (not per pipe); a reproof or reselection to the same host may re-probe. Multiple concurrent `discover_features()` calls on the same connection join one probe; if the first fails, later callers may probe again. When a call requires a feature the host doesn't advertise, the client returns `CallError::Unsupported` before sending. When discovery itself fails (transport lost, probe unanswered), the client returns `CallError::SupportUnknown`.

Every mutation or subscription commit requires both the current installed pipe AND current positive admission (`ConnectionGuard::is_current`).

## Terminal boundaries and input

Every remote terminal call carries an `app_run: TerminalAppRun` identity. A caller may control only sessions it owns (`may_control` compares `same_run`). Opening a shell for a new run discards any sessions owned by a different run on the same peer (`plan_open`), then reuses an existing shell for the requested project if one exists, or starts a new one.

The registry caps live sessions plus pending opens per peer at `MAX_TERMINAL_SESSIONS_PER_PEER = 4`. Shell startup runs outside the registry lock; revocation cleanup removes sessions even if disconnected. Grid size is bounded to `MAX_TERMINAL_COLUMNS = 80` and `MAX_TERMINAL_ROWS = 24`. Input is bounded to `MAX_TERMINAL_INPUT_ITEMS = 256` items and `MAX_TERMINAL_INPUT_BYTES = 16 KiB` per batch. Snapshot serialization is bounded to `MAX_TERMINAL_SNAPSHOT_BYTES` (see `payloads.rs`); an oversize snapshot becomes `TerminalFeed::Oversize`.

`PipeClient::send_terminal_input` refuses capacity before enqueue. A failure drains all queued entries with the same error; nothing is replayed. Resizes are coalesced: only the latest grid size is sent, and all waiters receive the same outcome. The Uranus model retains an `OutcomeUnknown` status through a successful later resize for the same session, masking newer definite failures until the next user action or session end. A new grid can still resize; there is no uncertain replay.

## Legacy host fallback

A host that doesn't advertise `machine_names` (feature index 3) is treated as a legacy host. The client falls back to `readMachineStatus` (an Aves Machine operation) only when `ReadNamedMachines` returns `CallError::Unsupported`. A definite `OutcomeUnknown` is not retried and not downgraded to the legacy path. A fresh unknown read may be replaced after the store marks it stale or after reproof.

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

`transport.rs` tests only frame round-trip and build-output bounding. No behavioral tests for ping/pong/receipt, grant denial, losses, feed cursors, or the stale-connection path. Mobile-only modules don't run in `make zedy` or desktop `make test`.
