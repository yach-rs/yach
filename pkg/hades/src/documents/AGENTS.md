# Documents — Local Rules

This folder holds the ticket workbook domain: the workbook schema catalog, each ticket's pinned entries and workbook id, ticket documents, filing and reads. Global and project workbooks (docs and exemplars) belong to the Project domain, not here. Design: [documents domain](../../../../docs/engineering/architecture/documents-domain.md). Usage and limits: [context bundles guide](../../../../docs/engineering/guides/context-bundles.md).

## Rules

- Documents never gate. No function here may open, hold, satisfy or advance a gate, or block a flow, landing or publication.
- Ticket documents live with the ticket only. Callers never supply filesystem paths, and this domain never writes into a project vault; agents use the knowledge tools for that.
- Attribution is built only by `forwarder.rs` from the verified session. Do not accept attribution from request payloads.
- `seam.rs::pin_ticket_bundle` copies, inside the ticket insert transaction, the current entries of every workbook schema the ticket's phases use, merged by kind (first schema wins), and gives an attached ticket workbook its own UUID. Do not re-read the live schema for an existing ticket.
- `resolveTicketWorkbook` returns the current text of a ticket's filed documents only when the given ids include that ticket's workbook id; Tasks calls it for dynamic tasks.
- Filing runs in one `IMMEDIATE` transaction. Check the pin, slot and expected version inside it.
- Every operation is public; there is no sudo service. Schema saves are public like task schemas.
- Production SQL lives in `queries/*.sql`, bound to constants with `include_str!`.
- Display text comes from `labels/documents.rs` and `labels/project.rs`.
