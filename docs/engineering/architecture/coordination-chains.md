---
title: Coordination Chains
description: Yach's consumer view of Aves Coordination — hosted chains, submission status, roster derivation and signer families.
type: architecture
updated: 2026-11-20
references:
  - ../aves/crates/aves/src/coordination/actor.rs
  - ../aves/crates/aves/src/coordination/messages.rs
  - ../aves/crates/aves/src/coordination/types.rs
  - ../aves/crates/aves/src/coordination/signing.rs
  - ../aves/crates/aves/src/coordination/roster.rs
  - ../aves/crates/aves/src/coordination/domain.rs
  - pkg/hades/src/publishing/providers/yach_share.rs
  - pkg/hades/src/user/actor.rs
  - pkg/hades/src/enclave/certificates.rs
  - pkg/hades/src/project/machine_ops.rs
---

Aves Coordination owns chain state. Yach never runs a chain runtime of its own. It consumes the generated bus operations and the `ChainAdvanced` broadcast.

Related: [Project sharing](project-sharing.md), [Sharing trust model](../concepts/sharing-trust-model.md).

## Hosts keyed by DomainId

- The actor keeps one host per `DomainId`. Host events carry their domain (`HostEvent`, `ChainHost`, `coordination/actor.rs`).
- Every chain-scoped operation names its `DomainId`. A chain that is not hosted returns `ChainNotHosted { domain }`. Missing Machine peer services return `PeerServicesPending` (`coordination/types.rs`).
- `ChainAdvanced { domain, height }` is sent after each commit (`messages.rs`). Consumers re-query status rather than trusting the broadcast alone.

## Submission status

`GetSubmissionStatus { domain, event_id }` returns one of four states (`messages.rs`):

| State | Meaning |
|---|---|
| `Absent` | No admission or commitment is recorded. Resubmitting the same signed bytes is safe. |
| `Pending` | Durably admitted, not decided. Do not resubmit. |
| `Committed { height }` | Applied at this height. |
| `Rejected { reason, height }` | Deterministically rejected. Reasons: `UnauthorizedSigner`, `InvalidPayload`, `ConflictingAction`, `StaleRevision`. |

Yach maps these in `reconcile_submission` (`yach_share.rs`). Admission alone never completes a publication.

## Roster derivation

Validator power comes from committed records, not from local state (`coordination/roster.rs`):

- `derive_roster` computes per-height voting power from member totals and machine splits.
- Splits are normalized with checked integer arithmetic. There are no floats and no rounding.
- `record_next_roster` stores the roster for the following height. `effective_roster` answers for a given height.

## Signer families

Two signer families exist and must not be mixed:

- **Enclave root records** — signed by the user's root key through Enclave's privileged signing service. Examples: personal bootstrap records and owner registrations.
- **Machine records** — signed by the native machine key through `SignMachineRecord`, which is `#[privileged]` (`domain.rs`, `messages.rs`). Only the service reader may call it. `sign_machine_record` in `signing.rs` checks the variant before signing.

## Personal chain: creator and joiner

`PersonalChainWork::initialize_chain` (`pkg/hades/src/user/actor.rs:828`) reads the root state and the `CreatorDescriptorState` (`read_root_and_descriptor`, `:903`). The enum is in `pkg/hades/src/enclave/certificates.rs:41`.

| Descriptor state | Root state | Result |
|---|---|---|
| `Conflict { existing, observed }` | any | Stops the existing domain's server and returns `Conflict`. No reset or merge (`check_descriptor_gate`, `:917`). |
| `CreatorSelectionRequired` | any | `Pending(AwaitingCreatorSelection)`. |
| `None` | `Locked` | `Pending(RootLocked)`. Initialization waits for the next unlock. |
| `None` | `Rootless` | `Pending(ServicesUnavailable)` (`mint_descriptor_if_absent`, `:971`). |
| `None` | other | Mints the descriptor through Enclave, then continues as `Created`. |
| `Created { descriptor }` | any | Creator role. Hosts the genesis. If the root is unlocked, registers the machine, the user and the own binding. |
| `Joined { descriptor }` | any | Joiner role. Hosts and syncs the pinned genesis. Never mints or registers the user. |

- A genesis whose `owner_user` differs from the local user is a `Conflict` (`:856`).
- A stored descriptor is reused on every run. Minting happens only from `None`, so a retry never mints a second genesis (`:968`).
- A locked root hosts the chain and returns `Hosted` before any registration (`:867`).

## Key encoding

- Coordination `PublicKey` displays as uppercase hex. That is not `MachineIssuerId`'s encoding. Compare raw bytes, not display strings.
- Stored event ids are blake3 hex text. Decode them as hex, not JSON.
- `ChainPublicKey` (`signing.rs`) is a raw-byte wrapper. It converts to and from the Coordination `PublicKey` through `try_from`. Comparisons with `MachineIssuerId` use raw bytes, never display strings.

## Encryption key convention

- `read_pairing_bundle` rejects any request where `encryption_key != machine_key` (`pkg/hades/src/project/machine_ops.rs:309`).
- The `MachineBound` record then sets `enc_key: EncKey(encryption_key.0)` and `enc_epoch: 0` (`pkg/hades/src/project/machine_ops.rs:358-359`).
- The machine key is therefore the encryption identity. No separate user-level encryption key exists.
