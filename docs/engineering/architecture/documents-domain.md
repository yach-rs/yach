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

Only after that commit does the Project mirror run for `in_project_docs` documents (below). The database version is therefore committed before any Kea call. If the mirror fails, the committed version stays and the failure is recorded in `latest_write_outcome` and `latest_write_error`.

A new document starts at version 1. Each successful revision adds 1. A revision updates the title, content type, excerpt, size, version, and the filer's agent, provider, session and stage number. It never changes `filing_location`.

Sizes are estimates: `estimate_tokens` counts Unicode characters and rounds up at four per token (`estimate.rs`). The UI labels them as estimates; they are not model-window consumption.

## Filing location

`filing_location` is `with_ticket` or `in_project_docs`, taken from the stage's `filing` setting on **first filing only**. Revisions from a later phase keep the original location. Callers never supply a path.

- `with_ticket`: the document lives in the ticket's own store.
- `in_project_docs`: the document is also mirrored into the Project vault (below).

## Attribution

`FilingAttribution` (ticket, stage number, filing, session, provider, agent) is built only by `forwarder.rs` from the verified session. `ticket/session.rs` `resolve_stage` maps sessions as follows:

- An **interactive-stage** session or a **delegation-root** session resolves to its stage and that stage's `filing`.
- A **Flow node** caller is rejected: the forwarder returns `StageUnresolved` with `ReviewerFlowAgent`.
- **Ticket Sonya cannot file.** Its session is not a stage session, and the Conversation stage was removed in the Just do it rebase. Ticket Manage no longer exists.
- Other sessions get an `UnresolvedSessionClass` (`ProjectOrApplicationSonya`, `WorkshopResearcher`, or `Unrecorded`). Unvoted gate reviewers, ad-hoc chats and delegated-harness subagents are `Unrecorded`.

## Project vault mirror

`ProjectDocsWriter` mirrors `in_project_docs` documents into the project's vault. The first create (a first filing of that document) writes the note at `tickets/<ticket>/<kind>-<document id>.md`. Later revisions update that note. `project_docs_success.sql` stores `vault_backend_id` with `COALESCE`, so the first backend id is kept.

Writer errors are typed: `ProjectDocsError { Project, Knowledge }` keeps the source. The RPC projection for Knowledge errors is unchanged; the Project case uses `project_vault_lookup_failed`.

Known limitation (accepted, not fixed): if the first create fails, `vault_backend_id` stays `NULL`, and later revisions take the update path, which fails with `KnowledgeNotFound`. No retry creates the note. See [context bundles guide](../guides/context-bundles.md#limitations).

## Migrations

- `0098_documents_domain.sql`: `bundle_schemas`, `bundle_schema_revisions`, `bundle_schema_projects`, `ticket_bundle_pins`, `ticket_bundle_slots`, `ticket_documents` (with `filing_location`, versioning and write-outcome columns).
- `0099_project_vault_and_gap_dismissals.sql`: `projects.vault_root` and `project_gap_dismissals`.

## Access

Schema saves use the `DocumentsSudoService` (`SaveBundleSchema`), reached through `DomainServices`. Filing and reads are public Documents operations; the remote peer allowlist excludes the `documents` route (`app.rs`).

## Related

- [Context bundles guide](../guides/context-bundles.md) — usage and limitations.
- [Project vaults](project-vaults.md) — Kea vault registration, search and lifecycle.
- [Workshop domain](workshop-domain.md) — Context sets and schema editors.
