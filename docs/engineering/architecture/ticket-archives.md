---
title: Ticket Archives
description: Private ticket archive artifact, index-gated pipeline and purge, preserved-source staging, change registration, collaborator export and archived reads.
type: architecture
updated: 2026-12-09
references:
  - pkg/hades/src/ticket/archive_artifact/pipeline.rs
  - pkg/hades/src/ticket/archive_artifact/artifact.rs
  - pkg/hades/src/ticket/archive_artifact/index.rs
  - pkg/hades/src/ticket/archive_artifact/purge.rs
  - pkg/hades/src/ticket/archive_artifact/collect_chats.rs
  - pkg/hades/src/ticket/archive_artifact/collaborator.rs
  - pkg/hades/src/ticket/archive_artifact/registration.rs
  - pkg/hades/src/ticket/archived.rs
  - pkg/hades/src/ticket/collaborator_share.rs
  - pkg/hades/src/ticket/actor.rs
  - pkg/hades/src/ticket/messages.rs
  - pkg/hades/src/project/records.rs
  - pkg/hades/src/project/workspace/preserved/store.rs
  - pkg/hades/src/project/workspace/queries/change_registration_pending.sql
  - pkg/hades/src/project/workspace/preserved/sweep.rs
  - pkg/hades/src/project/workspace/preserved/purge.rs
  - pkg/hades/src/project/workspace/preserved/patches.rs
  - pkg/hades/src/project/workspace/preserved/tree.rs
  - pkg/hades/src/project/workspace/preserved/logs.rs
  - pkg/hades/src/project/workspace/hook_release.rs
  - pkg/hades/src/project/workspace/change_registration.rs
  - pkg/hades/src/project/workspace/landing_worker.rs
  - pkg/hades/src/project/handle.rs
  - pkg/hades/src/project/change_publish.rs
  - pkg/hades/src/project/remote_changes.rs
  - pkg/hades/src/project/received_changes.rs
  - pkg/migrations/0133_ticket_archive_artifacts.sql
  - pkg/migrations/0134_preserved_source_staging.sql
  - pkg/zeus/src/ticket/commands.rs
  - pkg/zeus/src/labels/ticket.rs
  - pkg/zeus/src/project/page.rs
  - pkg/zeus/src/project/page/shared_stories.rs
---

Archiving a ticket writes one private Parquet artifact, commits a durable index row, and only then removes ticket-owned live data. A collaborator export is a separate, reduced artifact shared on the project chain. Tickets archived before this path keep their legacy read path.

## Private artifact

- File: `<data_dir>/ticket_archives/<ticket_id>.parquet` (`artifact.rs`). Zstd, schema metadata `yach.ticket_archive.schema_version` and a content digest.
- A new file is hard-linked create-only from a temporary file, then the directory is synced. Before an index row is committed, a verified orphan is adopted and a corrupt orphan may be replaced by rename. Once indexed, a missing or corrupt file stops the pipeline; it is never replaced by the pipeline.
- Contents: final state and fields, shape and reopen history, Git provenance and receipts, tasks, reviews, builds with logs, workbook documents and gallery images, chats, and preserved sources. Excluded: gate evidence, execution timelines, delegated machine identity, credentials and live grants.

## Archive pipeline

`ticket/actor.rs` runs `pipeline::run` in a retry loop until the archive is finalized. Each pass:

1. **Index check.** If an index row exists, skip to step 5.
2. **Defer.** `collect_sources` returns nothing while a capturable preserved source is `pending`; the pass ends.
3. **Collect best-effort.** Store reads that fail are listed as unavailable and set `source_unreadable`. Chats that fail are skipped and logged. Neither stops the artifact. A failed artifact write fails the pass.
4. **Write, then index.** The artifact is written and the index row (locator, digest, change UUID) is inserted. The UUID is generated once, before any chain work.
5. **Verify.** `purge::verify_attempt` reads the artifact back. A missing or corrupt artifact stops the pass before any deletion.
6. **Register, without waiting for chain commitment.** The pass awaits Project admission when no change row exists. A failure is logged and the pass continues.
7. **Purge**, each step idempotent and flagged in `ticket_archive_index`: sessions, ticket data, documents, tasks, reviews, builds, staging.
8. **Finalize.** `archive::finalize` runs only when every done flag is set and `destructive_failed = 0`. It is irreversible.

A failed destructive step sets `destructive_failed` and stops before finalize; the next pass retries it.

## Chats

- Per owned session, the collector uses the Discuss history export (provider replay) when it returns one. `loadSession` (saved window and metadata) is the fallback.
- With replay, the export keeps only saved elicitation, permission and system turns, and the collector appends them after the replay events. Without replay, the saved window is used alone. The saved window is the last ten positions per session.
- Before the export, `session_reads.rs` calls `revive_saved_session` when a provider session id exists. It reattaches a saved non-task session with no live worker. Task sessions are never revived, so without a live worker they carry only the saved window. If revival is unavailable, the same fallback applies.
- A session whose load and export both fail is logged (`Archived chat could not be loaded`) and left out of the artifact. The purge still removes its live row, so that history is not recoverable from Yach.

## Purge scope

Removed after the index row is committed:

- Owned Discuss sessions through `dispatch_remove_session`. Sessions recorded on legacy `gate_votes` rows are only marked cancelled; no current path records an attributed agent vote.
- Ticket values, shape history and `ticket_shapes/` files, reopen sources, landing dispositions, interactive sessions, stage launches, merge-back and interrupted-run links, join outcomes, reconciliation briefs, delegated session links (`queries/archive_purge_*.sql`).
- Task rows and stage plans, workbook documents, reviews, finished build rows and their logs, and preserved staging for the ticket's executions.

Retained: `tickets`, `ticket_stages` and `ticket_stage_sequence_state` (the frozen read authority for `get_ticket`), `ticket_archives`, `ticket_archive_index`, and all gate tables. Shared chats, linked workbooks, reusable schemas and task lists, and usage storage are untouched.

## Preserved sources

Captured while the workspace exists (`project/workspace/preserved/`, migration `0134`):

- **Patch series.** One patch per task commit, rendered in process (`patches.rs`, not `git format-patch`), author and message kept. Delegated work recovers its order from the transfer store.
- **Build logs.** Staged with the finish transition, keyed per run. A failed copy stays `pending` for the sweep.
- **Accepted tree.** One snapshot per ticket, the latest accepted landing. Committed entries only, gitlinks included (mode `0o160000` with the submodule commit id).

States are `pending`, `complete` and `absent`. Absent reasons in source: `superseded`, `source_unavailable`, `missing`, `capture_unavailable` and `capture_chain_unavailable`.

Release gate (`hook_release.rs`): `execution_settled` checks only the releasing execution's items. Release defers with `LandingIncomplete` while an item is pending against a present source. A source verified unavailable becomes `absent`, so release proceeds. A pending item whose availability is ambiguous stays pending.

Fences: `settle` returns settled at once for an indexed ticket (`is_indexed`), and `purge` refuses before the index exists. After the `preserved_source_purged` tombstone is written, staging upserts for that ticket insert nothing (`WHERE NOT EXISTS` guard).

## Change registration

Each archive and each collaborator export is one change with its own UUID and iroh blob (`ticket_archive_changes`, `UNIQUE(ticket_id, kind, content_digest)`).

- The private change carries one envelope, addressed to the owner's machine.
- States: `none` → `pending-signing` → `pending-submission` → `pending-commit` → `committed`. `committed` is recorded only when a recovery pass observes it.
- Admission (`register_private_change`) needs the certificate anchor, and it inserts the change row only after the index row exists (`reserve_change`). Retries reuse the same UUID and signed bytes.
- Recovery runs at landing-worker startup and on its retry tick (`reconcile_change_registrations`), and wakes on `UserBroadcast::StateChanged`. It reads only existing rows (`change_registration_pending.sql`).
- Gap: if admission fails before a change row exists (for example, no anchor), the pass still finalizes. Nothing scans for that missing row afterwards, so that registration has no automatic recovery.

## Reading archived tickets

- `ReadArchivedTicket` (user-only, `messages.rs`) checks the index first (`archived.rs`, `actor.rs`). An indexed ticket is read from its artifact. A missing or corrupt artifact returns `archive_artifact_unavailable`, with no legacy fallback.
- An unindexed ticket returns `ArchivedTicketRead::Legacy` and is read as before.
- `ListArchivedTickets` (user-only) lists tickets that have an index row, including those without execution records.
- Public `openExecutionRecord` (`project/records.rs`) returns no archive detail for an indexed archive. For an unindexed one it returns the legacy detail as before.

## Collaborator export

`ShareArchivedTicket` (user-only, `collaborator_share.rs`) requires a finalized archive (`archive::status == Some(true)`) and an index row. It builds the reduced artifact from the private artifact only:

- Included: ordered patch series per phase with replay base, the accepted tree snapshot, task list, and the latest version of each workbook document.
- Excluded: earlier workbook revisions, gallery images, chats, permission activity, reviews, builds and logs, receipts, and linked or shared workbooks.

The project side validates the format and allowlist before encryption. Bytes are encrypted to recipients covered by current share grants, and the change is submitted on the project chain. Serving (`remote_changes.rs`) rechecks membership, authority and grant on each request, and serves only the envelope committed for the current proof revision. Recipients (`received_changes.rs`) cache changes as `Pending` or `Ready`, then decrypt and decode format 1041 on open.

## Usage

- **Archive (owner).** On a ticket page, *Archive ticket* opens *Archive this ticket?*. The body says the record is private, that nothing is shared with collaborators, and that the step cannot be undone. Confirm with **Archive**.
- **Browse (owner).** The project's *Ticket archives* dialog (`open_archives_dialog`) lists archived tickets. **Open** calls `ReadArchivedTicket`.
- **Export (owner).** On an archived ticket, *Export to collaborators* opens *Export this archived ticket?*. It states that the private archive is never sent.
- **Open (recipient).** The shared page shows *Collaborator changes*, one row per change, *Pending download* or *Downloaded*. *Open change* shows the patch series with replay base, the accepted snapshot (or "No accepted source snapshot is available."), tasks and documents.

## Troubleshooting

| Symptom (verbatim) | Cause, from source | Action |
|---|---|---|
| "The private archive is missing or could not be read." | Index row exists, but the artifact is missing, its digest differs or its schema is invalid. | No legacy fallback, and an indexed artifact is not rebuilt; the pipeline stops before purge. Check the file under `ticket_archives/`. |
| "The collaborator export could not be shared." | Archive not finalized, or no index row. | Wait until the archive finalizes; share needs both. |
| Log: `Archive pipeline left pending` | A pass failed at artifact write, verify or a destructive step. | Read `ticket_archive_index` flags for the first incomplete step. |
| Log: `Archived chat could not be loaded` | Provider export and session load both failed. | The chat is not in the artifact and its live row is purged. |
| "Pending download" | Listed but not yet cached. | Open the change again later. |
| "The collaborator change could not be opened: {error}" | Decrypt, decode or serving rejected the change. | Use the error text; the change is not shown as ready. |

## Evidence limits

- No UI QA was run for the Archives dialog, the export action or the recipient view. Labels come from source.
- No integration test covers the gitlink producer through the production path, or the build-log purge failure-and-retry path.
- The archive depends on Aves change-record and Discuss history-export operations from the sibling Aves checkout. Containment in the published Aves release is not verified here.

## Related

- [Ticket domain](ticket-domain.md)
- [Workspace lifecycle](workspace-lifecycle.md)
- [Project sharing](project-sharing.md)
- [Project workspace rules](../../../pkg/hades/src/project/workspace/AGENTS.md)
