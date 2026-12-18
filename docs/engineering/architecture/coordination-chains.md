---
title: Coordination Chains
description: Yach's side of Aves Coordination — the mandatory typed coordination application, hosted chains, commit lifecycle, signing policy, submission status, roster inputs and signer families.
type: architecture
updated: 2026-12-18
references:
  - ../aves/crates/aves/src/coordination/application.rs
  - ../aves/crates/aves/src/coordination/actor.rs
  - ../aves/crates/aves/src/coordination/chain.rs
  - ../aves/crates/aves/src/coordination/domain.rs
  - ../aves/crates/aves/src/coordination/messages.rs
  - ../aves/crates/aves/src/coordination/roster.rs
  - ../aves/crates/aves/src/coordination/signing.rs
  - ../aves/crates/aves/src/coordination/types.rs
  - pkg/hades/src/app.rs
  - pkg/hades/src/coordination/abci.rs
  - pkg/hades/src/coordination/actor.rs
  - pkg/hades/src/coordination/actor/tests.rs
  - pkg/hades/src/coordination/domain.rs
  - pkg/hades/src/coordination/machine_policy.rs
  - pkg/hades/src/coordination/messages.rs
  - pkg/hades/src/coordination/projection.rs
  - pkg/hades/src/coordination/registry.rs
  - pkg/hades/src/coordination/transaction.rs
  - pkg/hades/src/publishing/providers/yach_share.rs
  - pkg/hades/src/user/actor.rs
  - pkg/hades/src/enclave/certificates.rs
  - pkg/hades/src/project/machine_ops.rs
---

Aves Coordination owns chain hosting, height, commits, durable recovery, submission status and private machine-key signing. Yach supplies one typed business application per hosted chain: its rules, policy answers and projection. Yach consumes the generated bus operations and the `ChainAdvanced` broadcast. Yach runs no chain runtime of its own.

Aves citations are files under `../aves/crates/aves/src/coordination/`. Related: [Project sharing](project-sharing.md), [Sharing trust model](../concepts/sharing-trust-model.md), [Coordination rules](../../../pkg/hades/src/coordination/AGENTS.md).

## Application at boot

- `pkg/hades/src/app.rs` builds one `CoordinationRegistry`, calls `yach_coordination_factory(registry)`, and supplies the factory as `CoordinationAppInput` and the registry as a construction input.
- Aves fails fast when `CoordinationAppInput` is missing (recorded delivery contract; `domain.rs`). The Yach domain separately panics without its registry input (`coordination/domain.rs`). Neither has a fallback.
- The Yach domain `yach_coordination` is internal. It is absent from `agent_publications()` (`app.rs`), so no agent or MCP server receives it. Yach adds no remote publication. This document does not restate the remote behavior of the Aves macro.

## Ownership and signer families

Aves owns hosting per `DomainId`, height, bookkeeping, durable recovery, submission status, roster arithmetic and the private machine key. Yach owns the transaction variants and checks (`transaction.rs`), signing policy (`machine_policy.rs`), projection and apply rules (`projection.rs`), typed bus operations (`messages.rs`) and live reads (`registry.rs`).

Two signer families must not be mixed:

- **Enclave root records** are signed by the user's root key through Enclave's privileged signing service. Examples: personal bootstrap records and owner registrations.
- **Machine records** are signed by the machine key through the privileged `SignMachineRecord` operation (`messages.rs`, `#[privileged]`, `#[serde(skip)]`). Yach never holds the key.

## Typed submission is admission only

A typed mutation carries a `SignedBody<T>` and answers `TransactionSubmitted { event_id }`. That response is admission only. It is not commitment. It does not cover two other paths:

- `Regenesis` goes through `authorize_successor` and `successor_candidate`. Ordinary `apply` never commits it.
- Signing. A typed caller receives signed bytes only from the privileged `SignMachineRecord` path and never receives key material.

Reads answer from the live projection through `CoordinationRegistry::with_projection`, or return `ChainNotHosted`.

## Submission status

`GetSubmissionStatus { domain, event_id }` returns one of four states (Aves `messages.rs`):

| State | Meaning |
|---|---|
| `Absent` | No admission or commitment is recorded. Resubmitting the same signed bytes is safe. |
| `Pending` | Durably admitted, not decided. Do not resubmit. |
| `Committed { height }` | Applied at this height. |
| `Rejected { reason, height }` | Deterministically rejected. Reasons: `UnauthorizedSigner`, `InvalidPayload`, `ConflictingAction`, `StaleRevision`. |

`reconcile_submission` (`yach_share.rs`) maps these states. Admission alone never completes a publication. Aves keeps one host per `DomainId` (`actor.rs`); an unhosted chain returns `ChainNotHosted`. `ChainAdvanced { domain, height }` follows each commit; consumers re-query status rather than trust the broadcast alone.

## Machine signing path

1. A trusted service calls the privileged `SignMachineRecord { domain, record }`.
2. `Actor::sign` (`actor.rs`) accepts exactly one variant of the closed `SignableMachineRecord` enum (`machine_policy.rs`) and asks Aves to sign.
3. Aves calls `authorize_machine_record` with the signer, hosted status and admitted pending payloads.
4. `machine_policy::authorize` checks the record against committed state plus those pending payloads and returns a `MachineSigningPlan`. An unhosted chain accepts only `Acceptance`.
5. Aves signs the plan with its private key and calls `assemble_signed_record`, which returns the `SignedBody` bytes and the event ID.

`Acceptance` is the unhosted proof. `ensure_acceptance_invitation` checks that the owner-signed invitation supplied alongside the `Acceptance` matches the domain, invitation ID, revision and proof, that the proof certificate's `machine_key` equals the signer, and that the invitation signature verifies.

## Commit lifecycle and live reads

- `begin_commit` applies a batch to an isolated clone and returns a candidate with per-payload outcomes. Live state does not change.
- Aves persists the candidate's recovery JSON (`recovery_json`), then calls `confirm_commit`, which installs it. `discard_commit` drops the candidate and leaves live state untouched. `restore_recovery` also returns an isolated candidate, live only through `confirm_commit`.
- On startup, Aves's `restore_recovery_inner` in startup mode confirms the restored candidate on a fresh, not-yet-installed app, before retained proposals are checked. Ordinary commit and snapshot-adopt paths do not take that route. Do not describe startup as confirming only after all recovery validation.
- `on_install` and `on_remove` add and remove read-only `LiveProjection` handles in `CoordinationRegistry`.

## Payload bytes and event IDs

- `payload_json` is the serde JSON of the typed transaction. Aves stores those bytes as given.
- `payload_body_json` is the serde JSON of the `SignedBody`, including signer and signature.
- The event ID is SHA-256 over the typed transaction's serde JSON (`transaction.rs`, `event_id`). Those are the same bytes as `payload_json`. It is printed as hex.
- The signature preimage is the purpose bytes, the domain bytes, then the serde JSON of the body alone. `verify_body` derives and checks it on each use. It is not stored as a value.
- Exception: `MemberMachineSelfRegistration` has no transaction variant. `assemble` (`machine_policy.rs`) hashes its signed-body bytes directly as the event ID. No other record takes this path.
- A serialized shape is a contract. Changing a field changes event IDs and invalidates existing signatures.

## Policy answers and roster inputs

Yach answers these questions; Aves applies the answers.

- `admits_peer(key)`: true for a certified machine of a current member, or an unrevoked bound machine of the owner. An empty projection denies.
- `participant_keys()`: certified member machine keys, owner machine keys, and whether an initial roster exists.
- `authorize_successor` and `successor_candidate`: a regenesis must be signed by a current, unrevoked user root and carry a valid roster.
- `validate_payload` and `apply` return `InvalidPayload` for every generic payload. Only typed transactions commit.
- Roster: `derive_validator_inputs` (`projection.rs`) computes the inputs from the candidate or committed projection, and `validator_inputs` returns them to Aves. Aves turns them into per-height power with `roster_from_inputs` (`roster.rs`), using checked integer arithmetic with no floats or rounding. Aves records each roster in its bookkeeping (`roster_history`).

## Personal chain: creator and joiner

`PersonalChainWork::initialize_chain` (`pkg/hades/src/user/actor.rs`) reads root state and the descriptor through `read_root_and_descriptor`, then applies `check_descriptor_gate`. The `CreatorDescriptorState` enum is in `pkg/hades/src/enclave/certificates.rs`.

| Descriptor state | Root state | Result |
|---|---|---|
| `Conflict { existing, observed }` | any | Stops the existing domain's server and returns `Conflict`. No reset or merge (`check_descriptor_gate`). |
| `CreatorSelectionRequired` | any | `Pending(AwaitingCreatorSelection)`. |
| `None` | `Locked` | `Pending(RootLocked)`. Initialization waits for the next unlock. |
| `None` | `Rootless` | `Pending(ServicesUnavailable)` (`mint_descriptor_if_absent`). |
| `None` | other | Mints the descriptor through Enclave, then continues as `Created`. |
| `Created { descriptor }` | any | Creator role. Hosts the genesis. If the root is unlocked, registers the machine, the user and the own binding. |
| `Joined { descriptor }` | any | Joiner role. Hosts and syncs the pinned genesis. Never mints or registers the user. |

- A genesis whose `owner_user` differs from the local user is a `Conflict` (`initialize_chain`).
- A stored descriptor is reused on every run. Minting happens only from `None`, so a retry never mints a second genesis (`mint_descriptor_if_absent`).
- A locked root hosts the chain and returns `Hosted` before any registration (`initialize_chain`).

## Pairing requester and encryption key

`read_pairing_bundle` (`pkg/hades/src/project/machine_ops.rs`) runs two comparisons before reading state:

- the `machine_key` bytes must equal the requester's public key bytes (`requester.public_key().as_bytes()`), and
- `encryption_key` must equal `machine_key` (`machine_ops.rs:311`).

Either mismatch returns `PeerIdentityMismatch`. The `MachineBound` record then sets `enc_key: EncKey(encryption_key.0)` and `enc_epoch: 0`. The machine key is therefore the encryption identity, and no separate user-level encryption key exists.

## Legacy recovery and defaults

- `CommittedRecovery` (`projection.rs`) reads fields marked `#[serde(default)]` as empty when an older document lacks them. `users`, `machines`, `executions`, `schemas`, `height` and `applied_events` have no default and must be present.
- `from_json` also checks that schema strings parse as JSON and that the regenesis roster is valid, and it rejects duplicate keys and applied/rejected overlap. It does not validate schema semantics or the full roster history.
- Aves's neutral defaults changed: the default `Application` payload path no longer enforces the baseline member-machine signer check, and `admits_peer` defaults to deny. A step-one application that relied on those defaults needs its own policy. Sluice is not verified against this.

## Example: typed submission and status

1. A trusted service calls privileged `SignMachineRecord` with `SignableMachineRecord::ChangeRegistered(...)` and receives `signed_bytes` and `event_id`.
2. It deserializes `signed_bytes` as `SignedBody<ChangeRegistered>` and submits `submitChangeRegistered`. The response is admission only.
3. It re-queries `GetSubmissionStatus` when `ChainAdvanced` arrives and during startup reconciliation, as `yach_share.rs` does. `Absent` means resubmit the same bytes. `Pending` means wait. `Committed` and `Rejected` are final.

## Evidence limits

- `coordination/actor/tests.rs` covers candidate isolation, rejection reasons, machine signing, unhosted acceptance and recovery round trips. No tests cover `admits_peer`, `participant_keys` or `successor_candidate`. Their tests were not written by decision, so those three policies are unverified.
- No replay of chains created before the extraction. That fixture work was cancelled, so reopening pre-extraction personal or collective chains is unproven. Recorded validation runs prove neither that nor compatibility with existing applications.
