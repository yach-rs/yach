# Documents — Local Rules

This folder holds the context-bundle domain: schema pins, ticket documents, filing and reads. Design: [documents domain](../../../../docs/engineering/architecture/documents-domain.md). Usage and limits: [context bundles guide](../../../../docs/engineering/guides/context-bundles.md).

## Rules

- Documents never gate. No function here may open, hold, satisfy or advance a gate, or block a flow, landing or publication.
- Ticket documents live with the ticket only. Callers never supply filesystem paths, and this domain never writes into a project vault; agents use the knowledge tools for that.
- Attribution is built only by `forwarder.rs` from the verified session. Do not accept attribution from request payloads.
- The schema pin is copied inside the ticket insert transaction through `seam.rs`. Do not re-read the live project schema for an existing ticket.
- Filing runs in one `IMMEDIATE` transaction. Check the pin, slot and expected version inside it.
- Schema saves go through the `DocumentsSudoService`. Filing and reads are public operations.
- Production SQL lives in `queries/*.sql`, bound to constants with `include_str!`.
- Display text comes from `labels/documents.rs` and `labels/project.rs`.
