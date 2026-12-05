# Documents — Local Rules

This folder holds the ticket workbook domain: the workbook schema catalog, each ticket's pinned entries and workbook id, ticket documents, filing and reads. Global and project workbooks (docs and exemplars) belong to the Project domain, not here. Design: [documents domain](../../../../docs/engineering/architecture/documents-domain.md). Usage and limits: [context bundles guide](../../../../docs/engineering/guides/context-bundles.md).

## Rules

- Docs resource serving (`embedded.rs`) reads only the build-time `docs/engineering/` snapshot under exact `yach-docs://` URIs. This path never reads the disk at runtime and has no write path; other Documents operations are unaffected. Owner: [documents domain](../../../../docs/engineering/architecture/documents-domain.md#docs-resources).
- Documents never gate. No function here may open, hold, satisfy or advance a gate, or block a flow, landing or publication.
- Text documents live with the ticket and take text, not paths. Gallery filing reads regular files and gallery export creates new files, both inside the verified stage session's workspace, without following symlinks below the root. This domain never writes into a project vault.
- Attribution is built only by `forwarder.rs` from the verified session. Do not accept attribution from request payloads.
- `seam.rs::pin_ticket_bundle` copies, inside the ticket insert transaction, the current entries of every workbook schema the ticket's phases use, merged by kind (first schema wins), and gives an attached ticket workbook its own UUID. Do not re-read the live schema for an existing ticket. The `marked` flag follows the same rule: it is copied into `ticket_bundle_slots.marked` (migration 0131), a combined pin keeps only the earliest marked slot (`seam.rs`), and the schema catalog rejects more than one marked kind (`catalog.rs`).
- `resolveTicketWorkbook` returns the current text of a ticket's filed documents only when the given ids include that ticket's workbook id; Tasks calls it for dynamic tasks.
- Filing runs in one `IMMEDIATE` transaction. Check the pin, slot and expected version inside it.
- Schema saves are public like task schemas. The native viewer's image read is privileged; the agent image read verifies ticket and phase gallery access.
- Production SQL lives in `queries/*.sql`, bound to constants with `include_str!`.
- Display text comes from `labels/documents.rs` and `labels/project.rs`.
