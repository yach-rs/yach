---
title: Documents Domain
description: Yach bus domain that files ticket planning documents into a schema pinned when the ticket was created; schema pins, filing transactions, versions and the Project vault writer.
type: architecture
updated: 2026-11-24
references:
  - pkg/hades/src/documents/domain.rs
  - pkg/hades/src/documents/filing.rs
  - pkg/hades/src/documents/seam.rs
  - pkg/hades/src/documents/project_docs.rs
  - pkg/hades/src/documents/forwarder.rs
  - pkg/hades/src/documents/estimate.rs
  - pkg/hades/src/documents/types.rs
  - pkg/hades/src/ticket/session.rs
  - pkg/migrations/0098_documents_domain.sql
  - pkg/migrations/0099_project_vault_and_gap_dismissals.sql
---

# Documents Domain

The Documents domain holds a ticket's planning documents (the "context bundle", PRD 1020). It is informational only: no document, missing slot, schema result or write failure may block a flow, open or satisfy a gate, advance a stage, or block landing or publication.

## Schema pin

When a ticket is inserted, `pin_ticket_bundle` (`seam.rs`) runs inside the caller's ticket insert transaction. It copies the project's attached bundle schema into the ticket:

- `ticket_bundle_pins` records one row per ticket with `pin_state` `pinned`, `unattached` or `unavailable`, plus the schema id and revision when pinned.
- `ticket_bundle_slots` copies each slot (`kind`, `enabled`, `description`, `repeats`, `position`).

The copy is immutable for the ticket. Later edits to the project's schema apply to new tickets only; existing tickets keep their slots and history.

Filing maps pin states to errors:

| Pin state | Filing result |
|---|---|
| `pinned` | Filing proceeds to slot checks |
| `unavailable` | `SchemaUnavailable` |
| no pin, or `unattached` | `NoSchemaSlots` |

## Filing transaction

`write_document` (`filing.rs`) runs in one `IMMEDIATE` transaction:

1. Reject empty content (`ContentEmpty`) and content over 1,048,576 bytes (`ContentTooLarge`).
2. Read the pin, then the slot for `kind`. Unknown kind: `UnknownSlot`. Disabled: `SlotDisabled`.
3. New document: if the slot does not repeat and a document of that kind exists, `SlotNotRepeatable`. A repeatable slot accepts several documents of its kind.
4. Revision: `expected_version` must equal the stored `current_version`, otherwise `VersionStale`. Missing or unknown document: `DocumentNotFound`.
5. Write the row, excerpt (first 280 characters), `size_estimate` and attribution, then commit.

A new document starts at version 1. Each successful revision adds 1. A revision updates the title, content type, excerpt, size, version, and the filer's agent, provider, session and stage number.

Sizes are estimates: `estimate_tokens` counts Unicode characters and rounds up at four per token (`estimate.rs`). The UI labels them as estimates; they are not model-window consumption.

## Location

Ticket documents live only in the ticket's own store. Callers never supply a path, and this domain never writes into a project vault; an agent that wants a note in project docs writes it with the knowledge tools. Migration `0100_remove_document_filing.sql` dropped the former per-phase filing choice and its project-vault mirror.

## Attribution

`FilingAttribution` (ticket, stage number, session, provider, agent) is built only by `forwarder.rs` from the verified session. `ticket/session.rs` `resolve_stage` maps sessions as follows:

- An **interactive-stage** session or a **delegation-root** session resolves to its stage.
- A **Flow node** caller is rejected: the forwarder returns `StageUnresolved` with `ReviewerFlowAgent`.
- **Ticket Sonya cannot file.** Its session is not a stage session, and the Conversation stage was removed in the Just do it rebase. Ticket Manage no longer exists.
- Other sessions get an `UnresolvedSessionClass` (`ProjectOrApplicationSonya`, `WorkshopResearcher`, or `Unrecorded`). Unvoted gate reviewers, ad-hoc chats and delegated-harness subagents are `Unrecorded`.

## Migrations

- `0098_documents_domain.sql`: `bundle_schemas`, `bundle_schema_revisions`, `bundle_schema_projects`, `ticket_bundle_pins`, `ticket_bundle_slots`, `ticket_documents` with versioning columns.
- `0100_remove_document_filing.sql`: drops `ticket_documents.filing_location` and the project-mirror columns (`vault_backend_id`, `last_project_revision`, `latest_write_*`).
- `0099_project_vault_and_gap_dismissals.sql`: `projects.vault_root` and `project_gap_dismissals`.

## Access

Schema saves use the `DocumentsSudoService` (`SaveBundleSchema`), reached through `DomainServices`. Filing and reads are public Documents operations; the remote peer allowlist excludes the `documents` route (`app.rs`).

## Related

- [Context bundles guide](../guides/context-bundles.md) — usage and limitations.
- [Project vaults](project-vaults.md) — Kea vault registration, search and lifecycle.
- [Workshop domain](workshop-domain.md) — Context sets and schema editors.
