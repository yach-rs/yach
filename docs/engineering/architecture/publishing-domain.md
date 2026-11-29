---
title: Publishing Domain
description: Yach bus domain that supplies the YachShare pusher node to publication flows and records publication outcomes; it holds no credentials.
type: architecture
updated: 2026-11-29
references:
  - pkg/hades/src/publishing/domain.rs
  - pkg/hades/src/publishing/handle.rs
  - pkg/hades/src/publishing/messages.rs
  - pkg/hades/src/publishing/types.rs
  - pkg/hades/src/publishing/actor.rs
  - pkg/hades/src/publishing/operations.rs
  - pkg/hades/src/publishing/providers.rs
  - pkg/hades/src/publishing/flow_nodes.rs
  - pkg/hades/src/publishing/providers/yach_share.rs
  - pkg/migrations/0066_publishing.sql
  - pkg/migrations/0119_remove_publishing_profiles.sql
  - pkg/hades/src/workshop/types.rs
  - pkg/hades/src/ticket/actor.rs
  - pkg/hades/src/project/actor.rs
---

# Publishing Domain

A ticket's publication is an ordinary gateless flow: the optional last entry of its phase set (`StagePayload.publication`), pinned into the ticket like the set's stages. It may use any node kind. Pushing to an external destination is usually a `ShellNode` running `git push` or `gh pr create`; those commands authenticate through the operating system (ssh-agent, git credential helpers, `gh auth`), so Yach never sees or stores a token.

Publishing is the Yach bus domain behind the one built-in pusher node, `YachShare`, which shares a ticket's records with teammates over the project's collective chain. Flow executes the graph and owns ordering, failure and retry; Publishing owns provenance checks, durable outcomes and per-item results.

## Domain skeleton

| File | Role |
|---|---|
| `domain.rs` | `PublishingDomain` marker, `aves::domain!` bus identity, the `PublishingSharedRecordsService` sudo service |
| `handle.rs` | Registers the bus and pushes provider node registrations into `NodeRegistrationSupply` |
| `messages.rs` | `PublishingRequestPayload`, `PublishingResponse`, `PublishingBroadcast` |
| `types.rs` | `PublishingError`, `OperationStatus`, `ItemCategory`, `ItemSummary`, `OperationRecord` |
| `actor.rs` | `Actor`, `ActiveNode`, `run_actor` channel router |
| `operations.rs` | Operation rows, node start/tick/cancel/complete, the worker pipeline |
| `providers.rs` | `PublishingProvider` / `ConfiguredPusher` traits and the `linkme` provider registry |
| `flow_nodes.rs` | Private owner-state lifecycle handle: `Start` / `Tick` / `Cancel` / `Completed` |

The core iterates the `linkme` provider registry and never matches a provider name to choose behaviour. Each provider contributes its own typed Aves node registration.

## Bus surface

`listOutcomes` is the one public operation, published to agents as **`yach publishing`**. Shared-envelope reads are privileged and served to Project through `PublishingSharedRecordsService`. Outbound: `PublishingBroadcast::OutcomeRecorded { ticket_id, operation_id, status }` on the global `YachBroadcast`.

## Node lifecycle

Lifecycle data never travels on the bus. A `PublishingNodeHandle` is stored as Flow owner state and sends `NodeEvent` over a private channel to the actor. No lifecycle type is a bus DTO, and trait-object jobs never enter generated serde messages.

## Worker pipeline

`start_node` inserts the operation row keyed by the Flow-supplied node-execution id, then spawns a worker off the mailbox:

1. Ticket `ReadPublicationContext` — the child flow is the ticket's final publication entry and the previous stage is settled. A failure is **provenance denied**.
2. Project `ReadPublicationContext` — Publication ownership, project identity, the execution mount and the bound project repository. A failure is **provenance denied**.
3. Persist the project/ticket association — **before any network effect**.
4. Provider push.

Neither Ticket nor Project calls Publishing while serving a publication-context read.

## Outcomes and durability

`OperationStatus`: `running`, `succeeded`, `failed`, `cancelled`, `uncertain`. `ItemCategory`: `applied`, `already_current`, `rejected`, `denied`, `unavailable`, `cancelled`, `uncertain`, `failed`.

- **Sweep.** The first use per actor marks leftover `running` rows `uncertain` before admitting new work.
- **No replay.** An interrupted attempt stays `uncertain`; Publishing never re-pushes it.
- **Idempotent start.** A repeated start for the same node-execution id reuses the stored row.
- **Cancellation is not rollback.** If any item was already applied, a cancel records `uncertain`.
- **Failed outcome write.** The node ends `uncertain`, nothing is broadcast, and success is never reported unpersisted.

## Yach Share

`YachShare` publishes a frozen story to the project's collective chain and wraps it only for recipients with a committed grant. Success is reported only on commit. Pending or interrupted publications are reconciled at startup and on `ChainAdvanced`. Details: [Project sharing](project-sharing.md).

## Storage

`publishing_operations` (migration `0066`) holds operation identity, association, status and the typed per-item result. Migration `0119` removed the former profile, profile-assignment and credential-grant tables, the Workshop pin columns and the ticket's `publication_pin_json`. No secret, token or provider error text is stored.

## What Publishing is not

- Not a workflow runner: Flow owns graph execution, ordering and retry.
- Not a credential store: shell-based publication relies on the operating system's authentication.
- Not a gate or stage authority: Ticket owns the publication entry and its settlement.
- Not a landing participant: no publishing operation runs from landing, checkpointing or commit-back.

## Known limitations

- Shell publication steps run with the user's full OS rights. Plain `git push` and `gh pr create` run no repository code; a step that runs a repository script (a Makefile target, a hook) runs it with the user's credentials.
- Adoption resets ticket and gate rows but leaves `publishing_operations` rows in place.

## Related

- [Ticket domain](ticket-domain.md) — the publication entry, its settlement and the publication-context read.
- [Project domain](project-domain.md) — the bound project repository and the workspace owner check.
- [Workshop domain](workshop-domain.md) — phase sets and their publication.
