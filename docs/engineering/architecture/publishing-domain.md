---
title: Publishing Domain
description: Yach bus domain that publishes a ticket's final entry through provider-specific Flow pusher nodes and holds no credential material itself.
type: architecture
updated: 2026-11-19
references:
  - pkg/hades/src/publishing/domain.rs
  - pkg/hades/src/publishing/handle.rs
  - pkg/hades/src/publishing/messages.rs
  - pkg/hades/src/publishing/types.rs
  - pkg/hades/src/publishing/actor.rs
  - pkg/hades/src/publishing/operations.rs
  - pkg/hades/src/publishing/profiles.rs
  - pkg/hades/src/publishing/providers.rs
  - pkg/hades/src/publishing/flow_nodes.rs
  - pkg/hades/src/publishing/providers/git_https.rs
  - pkg/hades/src/publishing/providers/yach_share.rs
  - pkg/migrations/0066_publishing.sql
  - pkg/hades/src/enclave/credentials.rs
  - pkg/hades/src/enclave/cryptography.rs
  - pkg/hades/src/enclave/domain.rs
  - pkg/hades/src/ticket/actor.rs
  - pkg/hades/src/project/actor.rs
  - pkg/hades/src/project/canvas_context.rs
  - pkg/hades/src/ticket/read_model.rs
  - pkg/zeus/src/config/settings/accounts/publishing.rs
---

# Publishing Domain

Publishing is a Yach bus domain that publishes a ticket's final entry to external destinations. It supplies **pusher nodes** to ordinary Aves flow graphs: `GitHttpsPush` and `YachShare`. Flow executes the graph and owns ordering, failure and retry; Publishing owns authorization, credential use, durable outcomes and per-item results.

## Domain skeleton

| File | Role |
|---|---|
| `domain.rs` | `PublishingDomain` marker, `aves::domain!` bus identity, `PublishingSudoService` mapping |
| `handle.rs` | Registers the bus, publishes the sudo service, pushes provider node registrations into `NodeRegistrationSupply` |
| `messages.rs` | `PublishingRequestPayload` (public + privileged), `PublishingResponse`, `PublishingBroadcast` |
| `types.rs` | `PublishingError`, `OperationStatus`, `ItemCategory`, `OperationRecord`, `Profile`, `ConfigurationFacts` |
| `actor.rs` | `Actor`, `ActiveNode`, `run_actor` channel router |
| `operations.rs` | Operation rows, node start/tick/cancel/complete, the worker pipeline |
| `profiles.rs` | Shared profile records, profile/project assignments, credential grants, materialization |
| `providers.rs` | `PublishingProvider` / `ConfiguredPusher` traits and the `linkme` provider registry |
| `flow_nodes.rs` | Private owner-state lifecycle handle: `Start` / `Tick` / `Cancel` / `Completed` |

`providers.rs` holds a `linkme` `distributed_slice` of `&'static dyn PublishingProvider`. The core iterates the slice and resolves a profile's provider by identity; it never matches a provider name to select behaviour. Each provider contributes its own typed Aves node registration.

## Bus surface

Public operations are published to agents as **`yach publishing`**:

`listProviders`, `createProfile`, `updateProfile`, `deleteProfile`, `listProfiles`, `setProfileProjects`, `listProfileProjects`, `materialize`, `listCredentialMetadata`, `listOutcomes`.

`PublishingSudoService` is native-only and holds the user-only authority: `SetCredentialGrant`, `RemoveCredentialGrant`, `ListCredentialGrants`. Each is `#[privileged]` and `#[serde(skip)]`, so it is absent from the agent operation catalog. Outbound: `PublishingBroadcast::OutcomeRecorded { ticket_id, operation_id, status }` on the global `YachBroadcast`.

## Node lifecycle

`flow_nodes.rs` never puts lifecycle data on the bus. A `PublishingNodeHandle` is stored as Flow owner state; it sends `NodeEvent` over a private channel to the actor. `Start` carries the correlation, the execution root and a `ConfiguredPusher`; `Tick` and `Cancel` carry the correlation; `Completed` carries the provider outcome. No lifecycle type is a bus DTO, and trait-object jobs never enter generated serde messages.

## Worker pipeline

`start_node` inserts the operation row keyed by the Flow-supplied node-execution id, then spawns a worker off the mailbox. The worker runs in this order:

1. Ticket `ReadPublicationContext` — verifies the child flow is the ticket's final publication entry and the previous stage is settled. A failure is **provenance denied**.
2. Project `ReadPublicationContext` — verifies Publication ownership, project identity, the execution mount and the bound project repository. A failure is **provenance denied**.
3. Persist the project/ticket association — **before any network call**.
4. Grant check — the credential must be granted to the project.
5. Credential existence — the granted credential must still be in the Enclave inventory.
6. Provider push — the provider resolves the secret through `EnclavePublishingCredentialsService`, which checks the origin binding.

Steps 1–3 run in the worker, outside the actor mailbox; neither Ticket nor Project calls Publishing while serving a publication-context read. The association-before-network step is the invariant that keeps every started operation attributable.

## Outcomes

`OperationStatus`: `running`, `succeeded`, `failed`, `cancelled`, `uncertain`.

`ItemCategory`: `applied`, `already_current`, `rejected`, `denied`, `unavailable`, `cancelled`, `uncertain`, `failed`.

A `succeeded` operation binds `operation_id` and `status` as node outputs. `cancelled` and `failed` terminate the node with their own message; `running` and `uncertain` terminate it as failed with the uncertain label.

## Durability, sweep and fencing

- **Sweep.** Initialization is lazy and once per actor. The first use marks every `running` row `uncertain` and only then admits new work. A sweep failure leaves the actor uninitialized, is reported as a storage error and is retried on the next use.
- **No replay.** An interrupted attempt stays `uncertain`. Publishing never re-pushes it.
- **Idempotent start.** A repeated start for the same node-execution id reuses the stored row instead of pushing twice.
- **Cancellation fencing.** Cancel requests the provider token. If any item was already applied, the outcome is `uncertain`, never `cancelled` — a cancelled publication may still have landed remotely.
- **Failed outcome write.** If the outcome cannot be persisted, the node ends in an explicit `uncertain` terminal state. Nothing is broadcast, the push is not repeated, and success is never reported unpersisted.

## Git HTTPS push

`GitHttpsPush` validates an HTTPS URL without embedded credentials, a non-empty ref list, and source/target refs that are valid full ref names. The push uses grit's `push_to` with `TransferEndpoint::Http` and an explicit credential provider; that path bypasses credential helpers, the default HTTP-client factory and pre-push hooks, so no installed Git binary is involved. The repository is opened with `Environment::empty()` and `git_config_nosystem = 1`. `PushOptions.no_verify` is set to `true`; the push client keeps transport TLS verification on. Authentication or credential-provider failures are recorded as **denied**; other transport errors as **failed**; a missing local source ref as **rejected**.

## Yach Share

`YachShare` publishes a frozen story to the project's collective chain and wraps it only for recipients with a committed grant. Success is reported only on commit. Pending or interrupted publications are reconciled at startup and on `ChainAdvanced`. Details: [Project sharing](project-sharing.md).

## Storage

Migration `0066_publishing.sql` adds four tables to `yach.db`:

| Table | Content |
|---|---|
| `publishing_profiles` | Named provider configuration (`id`, `name`, `provider`, `settings`) |
| `publishing_profile_projects` | Profile/project assignments |
| `publishing_credential_projects` | Credential/project grants |
| `publishing_operations` | Operation identity, association, status and typed per-item result |

No secret, token or provider error text is stored. Credential metadata and payloads live in the Enclave keyring, not in SQL.

Migration `0071_publication_pins.sql` adds `workshop_pin_json` and `workshop_pin_matched` to `publishing_operations`. When the Workshop pin matches, Workshop Bill verification reads these columns; see [Workshop domain](workshop-domain.md).

## Enclave credential custody

Enclave owns credentials; Publishing only borrows them.

- The inventory holds safe metadata; each credential's secret is a separate keyring entry under `yach.enclave`, encrypted with ChaCha20-Poly1305 under a blake3-derived key from the held root seed, with the credential id and root generation bound as associated data.
- The credential's HTTPS origin is bound inside the payload and checked again on resolution. A resolved secret is only returned when the requested origin equals the stored origin exactly.
- Every mutation — create, replace, rename, delete — and every secret resolution requires a stable **Unlocked** root. `list_credentials` works while locked because it never decrypts.
- Root rotation rides the existing rotation journal: every indexed payload is re-encrypted under the new generation before the root metadata commits, the generation matching the committed root is retained afterwards, and a rollback keeps the old generation. Adoption clears the credential payloads and inventory with the old identity.
- Enclave publishes two sudo services: `EnclaveCredentialService` for Settings (create, rename, replace, delete, list) and `EnclavePublishingCredentialsService` for Publishing (list, origin-checked resolve only).

## Readiness facts and receipts

`listProfiles` for a project returns configuration facts per profile: credential `not_required`, `missing`, or `present` with `granted` and `origin_matches`, plus an optional `unavailable` reason. These are configuration facts, never proof of network authentication. The project canvas context exposes them under readiness and actors; a failed or inconsistent read is `unavailable`, distinct from an empty inventory.

Publication outcomes are read per ticket through `listOutcomes` and projected as `TicketStageDetail.receipts` and the canvas stage `receipts` builtin.

## What Publishing is not

- Not a workflow runner: Flow owns graph execution, ordering and retry.
- Not a credential owner: Enclave holds the secrets; Publishing holds grants and results.
- Not a gate or stage authority: Ticket owns the publication entry and its settlement.
- Not a commit source: pushers publish refs that already exist in the bound project repository.
- Not a landing participant: no publishing operation runs from landing, checkpointing or commit-back.

## Known limitations

- grit's `PushPack::for_plan` loads configuration from the local Git directory with includes enabled, and no public option disables that load. Publishing sets `Environment::empty()` and `git_config_nosystem`, but repository-local config can still influence a push.
- A failure **after** the pack was sent is recorded `failed`, not `uncertain` (review A1, unfixed). A post-send report failure therefore claims more certainty than exists.
- Readiness and Actors "Choose" has no route into Manage (review A2, unfixed); a project-scoped `OpenManage` command is not registered.
- An unreadable credential payload can strand root rotation: the journal is written before the payloads are staged, and reconciliation fails on the same payload (F1, declined).
- `create_credential` writes the payload before the inventory entry, so a crash in between leaves an unindexed ciphertext.
- Adoption resets ticket and gate rows but leaves `publishing_operations` rows in place.

## Related

- [Publishing setup](../guides/publishing-setup.md) — the end-to-end path from a credential to a published ref.
- [Ticket domain](ticket-domain.md) — the publication entry, its settlement and the publication-context read.
- [Project domain](project-domain.md) — the bound project repository and the workspace owner check.
- [Enclave domain](enclave-domain.md) — root custody, rotation journal and the credential keyring.
