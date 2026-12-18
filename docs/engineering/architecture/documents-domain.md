---
title: Documents Domain
description: Yach bus domain that files ticket planning documents into a schema pinned when the ticket was created; schema pins, filing transactions, versions and the Project vault writer.
type: architecture
updated: 2026-11-30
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
  - pkg/hades/build.rs
  - pkg/hades/src/documents/embedded.rs
  - pkg/hades/src/documents/actor.rs
  - pkg/hades/src/app.rs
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
- Other sessions get an `UnresolvedSessionClass` (`ProjectOrApplicationSonya`, `WorkshopResearcher`, or `Unrecorded`). Ad-hoc chats, delegated-harness subagents and flow agents with no recorded session mapping are `Unrecorded`.

## Migrations

- `0098_documents_domain.sql`: `bundle_schemas`, `bundle_schema_revisions`, `bundle_schema_projects`, `ticket_bundle_pins`, `ticket_bundle_slots`, `ticket_documents` with versioning columns.
- `0100_remove_document_filing.sql`: drops `ticket_documents.filing_location` and the project-mirror columns (`vault_backend_id`, `last_project_revision`, `latest_write_*`).
- `0099_project_vault_and_gap_dismissals.sql`: `projects.vault_root` and `project_gap_dismissals`.

## Access

Schema saves use the `DocumentsSudoService` (`SaveBundleSchema`), reached through `DomainServices`. Filing and reads are public Documents operations; the remote peer allowlist excludes the `documents` route (`app.rs`).

## Docs resources

`documents.listDocsResources` and `documents.readDocsResource` publish a read-only view of the engineering docs as MCP resources. Corv serves them only on the designated `documents` route (`MCP_RESOURCES` in `pkg/hades/src/app.rs`); the Corv seam is described in the Aves repository's `docs/concepts/mcp-over-acp-tooling.md`.

- **Corpus.** `pkg/hades/build.rs` embeds every file under `docs/engineering/` at build time, in sorted path order. A leading `---` block is dropped only when it is closed; an unclosed block, and a file without one, is served whole. Links are not rewritten.
- **URI.** `yach-docs://<path under docs/>`, matched exactly, for example `yach-docs://engineering/guides/turso-transactions.md`. On this resource path, served text is a build-time snapshot read from memory; there is no runtime disk access.
- **Content type.** Always `text/markdown`.
- **Absent content.** An unknown or out-of-scheme URI returns no contents; the Corv seam maps that to JSON-RPC `-32002`.
- **Boundary.** Read-only. No writes, gates, or live catalog, and no exposure to remote peers.

```text
resources/list
  -> { "resources": [{ "uri": "yach-docs://engineering/guides/turso-transactions.md", "name": "engineering/guides/turso-transactions.md", "mimeType": "text/markdown" }, ...] }

resources/read { "uri": "yach-docs://engineering/guides/turso-transactions.md" }
  -> { "contents": [{ "uri": "yach-docs://engineering/guides/turso-transactions.md", "mimeType": "text/markdown", "text": "# Turso Transactions\n..." }] }

resources/read { "uri": "yach-docs://engineering/missing.md" }
  -> error -32002 (resource not found)
```

## Related

- [Context bundles guide](../guides/context-bundles.md) — usage and limitations.
- [Project vaults](project-vaults.md) — Kea vault registration, search and lifecycle.
- [Workshop domain](workshop-domain.md) — Context sets and schema editors.
