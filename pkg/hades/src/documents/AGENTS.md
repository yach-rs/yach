# Documents — Local Rules

This folder holds the context-bundle domain: schema pins, ticket documents, filing, reads, and the Project vault writer. Design: [documents domain](../../../../docs/engineering/architecture/documents-domain.md). Usage and limits: [context bundles guide](../../../../docs/engineering/guides/context-bundles.md).

## Rules

- Documents never gate. No function here may open, hold, satisfy or advance a gate, or block a flow, landing or publication.
- Callers never supply filesystem paths. Filing location comes from the stage's `filing` setting, read on first filing only.
- Attribution is built only by `forwarder.rs` from the verified session. Do not accept attribution from request payloads.
- The schema pin is copied inside the ticket insert transaction through `seam.rs`. Do not re-read the live project schema for an existing ticket.
- Filing runs in one `IMMEDIATE` transaction. Check the pin, slot and expected version inside it.
- Schema saves go through the `DocumentsSudoService`. Filing and reads are public operations.
- Production SQL lives in `queries/*.sql`, bound to constants with `include_str!`.
- `ProjectDocsError` keeps typed sources. Do not flatten Project or Knowledge failures into strings.
- Display text comes from `labels/documents.rs` and `labels/project.rs`.
