---
title: Machine Pairing and Removal
type: architecture
updated: 2026-12-03
references:
  - pkg/hades/src/app.rs
  - pkg/hades/src/project/domain.rs
  - pkg/hades/src/project/machine_ops.rs
  - pkg/hades/src/project/actor.rs
  - pkg/hades/src/project/removal.rs
  - pkg/hades/src/project/rotation_delivery.rs
  - pkg/hades/src/project/handle.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/delegation/client.rs
  - pkg/poseidon/src/desktop/cli.rs
  - pkg/hades/src/utils/pair.rs
  - pkg/hades/src/enclave/certificates.rs
  - pkg/hades/src/user/queries/adoption_reset.sql
  - pkg/migrations/0060_removed_machines.sql
  - pkg/migrations/0061_machine_removal_outbox.sql
  - pkg/migrations/0063_rotation_outbox.sql
  - pkg/poseidon/src/desktop/application.rs
  - pkg/hades/src/enclave/mod.rs
  - pkg/zeus/src/workshop/machine_management.rs
  - pkg/poseidon/src/mobile/mod.rs
  - pkg/poseidon/src/mobile/controller.rs
  - pkg/poseidon/src/mobile/pairing.rs
  - pkg/poseidon/src/mobile/proof.rs
  - pkg/poseidon/src/mobile/platform.rs
  - pkg/poseidon/src/mobile/labels.rs
  - pkg/poseidon/src/mobile/bridges/android.rs
  - pkg/poseidon/src/mobile/bridges/ios.rs
  - pkg/hermes/src/pipe/transport.rs
---

## Pairing and adoption

Yach registers Aves `MachineDomain` before `CoordinationDomain` (`pkg/hades/src/app.rs`, the domain descriptors). On every boot, Aves `Runtime::start` calls registered domains' start callbacks (`../aves/crates/aves/src/runtime/supervisor.rs`); Coordination's callback dispatches `StartServer` (`../aves/crates/aves/src/coordination/domain.rs`). `StartServer` expects Machine to have published `MachinePeerService` and panics otherwise, requiring that registration order. Without an initialized chain it returns an error; the callback only logs "coordination server start was not acknowledged". Future chain-initialization work will encounter this path (`../aves/crates/aves/src/coordination/actor.rs`, `../aves/crates/aves/src/coordination/chain.rs`).

Aves retains invitation, authenticated first contact and explicit peer confirmation. The CLI invitation expires after 15 minutes; the joiner confirms the peer before staging adoption.

Yach adds the public Project `readPairingBundle` operation. Its requester is bound to the authenticated issuer, must already be admitted, and must match the supplied machine key; the encryption key must match that key. The issuer signs a machine binding including the joiner's Sonya key and returns the user ID, anchor, complete signed binding and unbinding history, and profile with Bills. Celebration state is machine-local.

The joiner checks its own binding, certificate signatures and profile before writing the bundle and then the durable adoption marker. On restart, before backend construction, recovery verifies again, clears the old root material and identity-scoped history, imports the certificates and writes the adopted profile. Recovery records phases so an interrupted handoff can resume. Settings, providers, projects and the transport key are retained; ticket, gate and job history is reset.

In Settings, inviting requires an unlocked root with a protection mechanism; accepting refuses a plaintext or locked root. This is a UI guard: the CLI pairing path does not perform the same root-state check. Settings quits after staging; CLI reports that a restart is required.

## Mobile pairing and connectivity proof

A phone is a normal same-user machine. It follows the desktop steps above (invitation, confirmation, a pinned host record and staged adoption) and uses the same Aves `SameUser` confirmation (`ConnectionIntent::SameUser`, `pkg/poseidon/src/mobile/pairing.rs`). No mobile-only enrollment exists.

The host shows the invitation from the Workshop machine panel. **Pair mobile** calls the same `invite` as **Pair** and renders the QR in the Invitation state (`pkg/zeus/src/workshop/machine_management.rs`). It keeps the desktop root-unlock rule.

Desktop `PeerProof` drives the celebration in that panel, which appears only if the proven peer is the pending pairing peer and the attempt is new. Zeus holds no connectivity logic.

### Sequence

1. The host shows the QR. The phone scans it. Android uses Google Code Scanner; iOS uses VisionKit through the Swift bridge (`bridges/ios.rs`). Only decoded text enters Yach.
2. The phone requires root to be neither plaintext nor locked, enables peer connectivity, and runs first contact. It shows **Confirm host** with the host key. **Cancel** is available on this screen.
3. The user taps **Confirm**. The phone checks root again, confirms the host as `SameUser`, and writes `paired-host.json`, which pins the host.
4. The phone stages adoption. Until the host user confirms the phone on the desktop, the phone shows **Waiting for host confirmation** and retries adoption.
5. Staged adoption shows the restart screen. The backend then restarts in-process on both platforms: the controller stops the session, and boot runs again. Startup recovery completes the handoff before backend construction.
6. Proof runs against the pinned host only (`pkg/poseidon/src/mobile/proof.rs`):
   - Admission: a user identity exists, the host key is bound in certificate history, and the host is admitted. A missing identity or binding requests adoption instead, resuming from the pinned state at step 4 without reconfirming.
   - Bus check: a `readMachineStatus` remote operation over the paired transport, bounded at 10 s. It runs before any ping.
   - Pipe: `PipeBridge::wait_ready` for the pinned host, bounded at 10 s.
   - Ping, pong, then the phone writes the receipt. Success is reported only after the receipt is written.
7. The success screen shows the host name and a visual celebration. It changes no profile state.

After success, the phone confirms the proof with its `PipeClient` and follows the host. The pipe, its calls and feeds, and the host-side grant are in [peer pipe](peer-pipe.md).

### Failure and retry

Messages are from `pkg/poseidon/src/mobile/labels.rs`.

Two independent retry loops exist. The **adoption retry** belongs to the pairing steps (`controller.rs`, `pairing_next`). The **proof retry** belongs to the connectivity proof after the host is pinned (`proof.rs`, `prove_host`). They do not share a counter.

| Condition | Source behavior |
|---|---|
| Scanner unsupported, or camera access denied | "The scanner is unavailable on this device." |
| Invalid invitation | "This invitation is invalid or expired. Please scan another." |
| Root plaintext or locked | "Pairing could not be completed: this phone's identity is locked or unprotected." |
| Adoption error (adoption retry) | Pinned state retries automatically up to 24 times, 5 s apart, then the pairing failure with the step name. Retry starts a new cycle. |
| No identity, or host not bound (proof) | Proof requests adoption and resumes from the pinned state without reconfirming. Rootless users take the same path. |
| Bus down, host not admitted, or check timeout (proof retry) | Waiting for host confirmation. After 8 attempts (2 s backoff): "Could not verify the connection. Please try again." Retry starts a new cycle. |
| Ping or receipt timeout (proof retry) | Retried inside the attempt loop. An invalid frame fails at once with the same message. |
| Missing pinned record at boot | Scan screen, no message. An unreadable record shows "Could not verify the connection. Please try again." |
| Cancel | Stops a pending retry before its next call. A call already in flight runs to completion, its result is discarded, and no later step starts. Completed effects, including the pinned host record and a confirmed connection, are not undone. Cancel after staging skips departure; the staged handoff stays on disk until the next launch. |
| Pipe loss after proof | Silent reconnect: the proof reruns behind open views and shows a screen only on failure. |

### Evidence limits

- No physical device, cross-network or relay verification.
- Mobile modules compile only for Android or iOS (`pkg/poseidon/src/lib.rs`, `main.rs`). Their tests (`controller.rs`, `pairing.rs`, `proof.rs`) do not run in `make zedy` or desktop `make test`.
- `pkg/hermes/src/pipe/transport.rs` tests only the frame round-trip and build-output bounding. Ping, pong, receipt, cancellation and grant denial have no behavioral test.
- No test covers the Aves handoff between two machines.
- Aves `auth/keystore.rs` returns non-`NoEntry` load errors without creating a key, but no test exercises that branch.
- The phone's native store and roots are platform-fixed in `pkg/poseidon/src/mobile/platform.rs`, not the desktop OS directory rules.

## Removal

Removal first records the exact unbinding body and a snapshot of other admitted peers in a transaction, before signing. The worker signs and persists that body, applies it locally, and delivers the signed unbinding independently to each pending peer. Applying verifies/imports the certificate, marks the machine removed, revokes its record readers and calls Auth `revoke_peer` when its binding identifies an issuer.

The per-peer outbox retains failures for startup and periodic retry. After local application and all peer acknowledgments, the state becomes removed and Project broadcasts `MachineRemovalCompleted`; the broadcast itself is not durable. Revocation prevents future authorized access; it cannot erase information a peer already read.

## Rotation delivery

Certificate rotation has a separate per-peer outbox. The first durable payload for a rotation link is reused, so later certificate changes cannot rewrite that delivery. Failed deliveries remain pending until acknowledged and are retried. A receiver validates the old-anchor-signed rotation link, successor anchor and certificate history before promotion.

## Remote boundary

The remote operation installer uses generated public operation descriptors, not privileged operations. Its Project catalog additionally excludes local-only `createProject`, root binding/unbinding, cache management, and local execution record list/open operations. `createProject` remains in the local agent MCP publication. Remote calls use the paired transport and Auth service; Project's delegation client resolves generated operation names rather than constructing a separate protocol.

## Related

- [Peer pipe](peer-pipe.md)
- [Project domain](project-domain.md)
- [Enclave domain](enclave-domain.md)
- [Flow delegation](flow-delegation.md)
