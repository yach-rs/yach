---
title: Machine Pairing and Removal
type: architecture
updated: 2026-11-14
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
  - pkg/zeus/src/config/settings/machines.rs
  - pkg/zeus/src/config/settings/identity.rs
  - pkg/hades/src/enclave/certificates.rs
  - pkg/hades/src/user/queries/adoption_reset.sql
  - pkg/migrations/0060_removed_machines.sql
  - pkg/migrations/0061_machine_removal_outbox.sql
  - pkg/migrations/0063_rotation_outbox.sql
---

## Pairing and adoption

Yach registers Aves `MachineDomain` before `CoordinationDomain` (`pkg/hades/src/app.rs:125-126`). On every boot, Aves `Runtime::start` calls registered domains' start callbacks (`../aves/crates/aves/src/runtime/supervisor.rs:235-236`); Coordination's callback dispatches `StartServer` (`../aves/crates/aves/src/coordination/domain.rs:57,65-74`). `StartServer` expects Machine to have published `MachinePeerService` and panics otherwise, requiring that registration order. Without an initialized chain it returns an error; the callback only logs "coordination server start was not acknowledged". Future chain-initialization work will encounter this path (`../aves/crates/aves/src/coordination/actor.rs:426-436`, `../aves/crates/aves/src/coordination/chain.rs:231-233`).

Aves retains invitation, authenticated first contact and explicit peer confirmation. The CLI invitation expires after 15 minutes; the joiner confirms the peer before staging adoption.

Yach adds the public Project `readPairingBundle` operation. Its requester is bound to the authenticated issuer, must already be admitted, and must match the supplied machine key; the encryption key must match that key. The issuer signs a machine binding including the joiner's Sonya key and returns the user ID, anchor, complete signed binding and unbinding history, and profile with Bills. Celebration state is machine-local.

The joiner checks its own binding, certificate signatures and profile before writing the bundle and then the durable adoption marker. On restart, before backend construction, recovery verifies again, clears the old root material and identity-scoped history, imports the certificates and writes the adopted profile. Recovery records phases so an interrupted handoff can resume. Settings, providers, projects and the transport key are retained; ticket, gate and job history is reset.

In Settings, inviting requires an unlocked root with a protection mechanism; accepting refuses a plaintext or locked root. This is a UI guard: the CLI pairing path does not perform the same root-state check. Settings quits after staging; CLI reports that a restart is required.

## Removal

Removal first records the exact unbinding body and a snapshot of other admitted peers in a transaction, before signing. The worker signs and persists that body, applies it locally, and delivers the signed unbinding independently to each pending peer. Applying verifies/imports the certificate, marks the machine removed, revokes its record readers and calls Auth `revoke_peer` when its binding identifies an issuer.

The per-peer outbox retains failures for startup and periodic retry. After local application and all peer acknowledgments, the state becomes removed and Project broadcasts `MachineRemovalCompleted`; the broadcast itself is not durable. Revocation prevents future authorized access; it cannot erase information a peer already read.

## Rotation delivery

Certificate rotation has a separate per-peer outbox. The first durable payload for a rotation link is reused, so later certificate changes cannot rewrite that delivery. Failed deliveries remain pending until acknowledged and are retried. A receiver validates the old-anchor-signed rotation link, successor anchor and certificate history before promotion.

## Remote boundary

The remote operation installer uses generated public operation descriptors, not privileged operations. Its Project catalog additionally excludes local-only `createProject`, root binding/unbinding, cache management, and local execution record list/open operations. `createProject` remains in the local agent MCP publication. Remote calls use the paired transport and Auth service; Project's delegation client resolves generated operation names rather than constructing a separate protocol.

## Related

- [Project domain](project-domain.md)
- [Enclave domain](enclave-domain.md)
- [Flow delegation](flow-delegation.md)
