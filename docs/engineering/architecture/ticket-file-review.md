---
title: Ticket File Review
description: Review basis, draft and submitted feedback, note placement, stale detection, and received review admission.
type: architecture
updated: 2026-12-22
references:
  - pkg/hades/src/ticket/file_review.rs
  - pkg/hades/src/ticket/messages.rs
  - pkg/hades/src/project/workspace/review_basis.rs
  - pkg/hades/src/project/received_reviews.rs
  - pkg/hades/src/project/received_reviews/patch.rs
  - pkg/hades/src/utils/migrations.rs
  - pkg/hermes/src/store/queries.rs
  - pkg/zeus/src/ticket/files_view.rs
  - pkg/zeus/src/ticket/files_review.rs
  - pkg/zeus/src/ticket/files_feedback.rs
  - pkg/zeus/src/ticket/received_page.rs
---

Ticket File Review joins the landed review basis with the user's draft notes, acceptances, and submitted verdicts. It is separate from the task-evidence fold in [Ticket Files](ticket-files.md) — task evidence shows what changed and who declared it; review shows what the reviewer judged.

## Review basis

`read_review_basis` in `project/workspace/review_basis.rs` returns one of three states: `Landed(ReviewBasis)`, `Live(LiveReviewBasis)`, or `Unavailable(ReviewBasisUnavailable)`.

**Landed basis.** Accepted landings are ordered by stored landed_at then execution ID. Missing time leaves a landed basis without a head. Each section carries absence or blob ID plus entry kind on each side. Composition checks adjacent entries in the unit's own changed-landings list, not untouched intervening landings. Failed seams fall back to per-landing sections. A rename into a previously deleted destination can leave duplicate units; the first path match hides the later one.

**Live basis.** When a verified in-progress attempt is bound and its state is `InProgress`, the basis is `Live { base_commit, checkpoint_commit, checkpoint_at_ms }` with no paths. For a Git-first attempt, `checkpoint_commit` is the phase branch's commit when that is newer than the checkpoint (see [ticket files](ticket-files.md)). The feedback pane shows the checkpoint diff without landed review cues.

**Unavailable.** `ReviewBasisUnavailable` variants: `NoAcceptedLanding`, `UnreadableLandingRecord`, `UnresolvedBase`, `MissingObject`, `UnresolvedChronology`, `UnboundAttempt`, `TimeBound`, `AttemptBound`, `UnsupportedRoot`. The basis is returned as-is; the UI shows no review controls.

## `compose_review`

`compose_review` in `ticket/file_review.rs` joins the basis state with the user's persisted feedback into `TicketFileReviewAggregate`. The aggregate includes basis state, head commit, paths, completeness, evidence notes, unidentified changes, live basis, verified attempt, notes projection (submitted + draft), note placements, acceptances (mutable), submitted reviews (immutable), remaining paths, and task titles.

**Notes projection.** `notes_projection` chains submitted reviews' notes with draft notes. `note_placements` is computed in parallel: each note's placement is `OnLine` only when the original side identity (commit + line) is still provable in the current basis; otherwise `AtFileLevel`.

## Draft vs submitted

**`FileReviewDraft`** is mutable: `notes: Vec<FileReviewNote>` and `acceptances: Vec<FileReviewAcceptance>`. Draft notes are written by `add_note`; draft acceptances are upserted by `accept`. Both are keyed by ticket and persist across sessions.

**`SubmittedFileReview`** is immutable: it captures the draft state at submission time, along with a `FileReviewCoverage` snapshot (head commit, changed/accepted/remaining counts, incomplete reasons). Submitted reviews are never modified; they are append-only in the `ticket_file_reviews` table.

**Submission flow.** `start_file_review` in `ticket/file_review.rs` acquires `REVIEW_WRITES`, reads the current basis, verifies the seen head matches `landed.head_commit`. For submit, the basis is re-read after the draft state is read; a mismatch returns `Stale`. A stale basis returns `FileReviewWriteOutcome::Stale { basis }` without writing.

**Durable admission.** Each submitted review records `revision_commit` (the head commit at submission), `coverage` (changed/accepted/remaining with incomplete reasons), and the full notes and acceptances. The submission is atomic within a transaction; partial writes are rolled back.

## Note placement

`note_placement` compares the original and current anchored side identity (section/commit/side/line), not the full range. The renderer uses the actual section, side, and line from the anchor. A note stays `OnLine` only when both identities are proven; otherwise `AtFileLevel`.

## Stale detection

Every write operation (accept, note, submit) re-reads the basis before committing:

1. `start_file_review` reads the basis and verifies `seen_head == landed.head_commit`.
2. For accept and note, `write_batch` re-reads the basis after processing all files and compares it to the original; a mismatch returns `Stale { basis: current }`.
3. For submit, the basis is re-read after the draft state is read; a mismatch returns `Stale`.

**Stale outcome.** `FileReviewWriteOutcome::Stale { basis }` carries the newly read basis.

**Received stale.** `ReceivedReviewWriteOutcome::Stale { current: ReceivedReviewRead }` carries the current artifact state.

## myFileReviews caller binding

`dispatch_my_file_reviews` in `ticket/mod.rs` is invoked by the `myFileReviews` operation with a `MyWorkCaller`:

| Caller | Result |
|---|---|
| `Phase { ticket_id, .. }` | Reads the ticket's `file_review` state and returns `submitted` reviews |
| `Unassigned(_)` | Returns an empty vec |

The operation is a query, not a write; it does not acquire `REVIEW_WRITES`. The response is `TicketResponse::FileReviewsFound { reviews }`.

## Feedback pane

`FeedbackPane` in `zeus/ticket/files_feedback.rs` owns the selected file, asynchronous evidence reads, and the draft note input. It has three draft targets:

| Target | Condition | Behavior |
|---|---|---|
| `Planning` | All entries are `Upcoming` with no session | No landed basis; draft is discarded when `planning` becomes false |
| `Live` | Basis is `Live`, not planning | Draft persists across basis changes until user clears it |
| `Landed` | Basis is `Landed`, not planning | Draft includes batch with section and evidence; persists until cleared |

**All files.** When Feedback was opened on a selection (a Tree file click, an Overview bucket file), its file list holds only those files and shows **All files** beside the Remaining / Accepted filter. It clears the selection and lists every file, keeping the open file.

**Draft discard.** `discard_planning_draft` is called on every `update_scope`; it discards the draft only when `!planning` AND the target is `Planning`. Other drafts persist until the user explicitly clears the input or a successful send completes. Planning drafts auto-discard when leaving planning state.

**Note sending.** Live steering queues text to the running stage's eligible session; it does not recheck checkpoint freshness or save a review note. Landed notes retain the captured anchor and go through backend validation.

**Accept.** `accept_file` calls `write_batch` with `accept = true`. It requires a landed basis; live and planning bases return without writing. The acceptance is upserted by path and after_commit.

## Follow live projection

`follow_live` is a selectable toggle in the Files view header. When on, `basis()` returns `FilesBasis::Live` even if a landed basis exists, and `live_projection` is true. The landed basis is retained for review cues but the view hides landed actions (acceptance, verdict) in live projection. When off, the view projects Landed if available, else Live.

## Overview mode

`render_overview` in `files_overview.rs` shows a summary line (files per state, totals, and landed review progress) over one list of buckets. A bucket is one file kind (Rust, SQL, Markdown, another language, Other), titled with the kind alone in title case; attribute groups follow. The list shares one tree, selection, and landed review basis with the other views. Each group row has **Accept all** (opens inline optional note and confirmation) when landed; Space selects files, Enter expands the group. A notes section appears below on a landed basis.

## Received review

`ReceivedFilesBackend` in `files_review.rs` handles reviews of collaborator artifacts. It is bound to the exact revision displayed via `ReceivedReviewSeen { committed_height: u64, artifact_digest: String }`. The revision key is `[committed_height, artifact_digest].join(":")`, used as `seen_head` for writes and `revision_commit` in submitted reviews. It is not a repository commit.

**Tree model.** `received_tree_model` populates the shared `TicketFilesAggregate` with patch-named paths from `ReceivedPathEntry::File` and accepted-tree files from `artifact.accepted_tree`. Unidentified changes are counted but not shown as files. The tree has no task associations.

**Held read.** The held question is keyed by project + domain + change_id. The read returns `ReceivedReviewRead` with draft, coverage, submitted, registrations, committed_height, and artifact_digest.

**Named unparsed.** Patch-named paths define progress. Named unparsed sections are raw evidence and supply no line anchors. Recognized binary sections support acceptance and file notes, not line notes. Accepted-tree-only files are outside coverage. Received hunks have no task links.

**Durable admission.** Content preparation precedes the atomic frozen review and registration commit. Immediate failure is acknowledged; failures after durable reservation do not turn into new submit errors. Chain confirmation alone means Added.

**Retry boundary.** `retry_registration` advances the same registration on `SigningRefused` or creates a new identity after `Rejected` with the same frozen review, rechecking authority. It does NOT send to the collaborator, nor can the collaborator read or retrieve the text from the chain. There is no notice or pullback.

**Reopen local draft.** A local draft reopens only with a locally openable bound artifact.

## Code facts

Review records do not change gates, landing, or publication and trigger no automatic follow-up. Findings is the display name of the preexisting agent-review records, not human Files reviews.

## Components

| Layer | File | Role |
|---|---|---|
| Review aggregate | `ticket/file_review.rs` | `compose_review`, draft vs submitted, note placement, stale detection |
| Messages | `ticket/messages.rs` | `myFileReviews` operation, write payloads |
| Review basis | `project/workspace/review_basis.rs` | Landed and live basis, `compose_unit` |
| Received reviews | `project/received_reviews.rs`, `project/received_reviews/patch.rs` | Received draft, submission, registration retry |
| Held question | `hermes/store/queries.rs` | `ticket_file_review` keyed by ticket + `"file-review"` |
| View | `zeus/ticket/files_view.rs` | Four modes, Follow live, submission action |
| Feedback | `zeus/ticket/files_feedback.rs` | Draft note input, accept/submit |
| Overview | `zeus/ticket/files_overview.rs` | Summary line, one bucket per file kind in an area, plus attribute groups |
| Review rules | `zeus/ticket/files_review.rs` | Backend contract, basis projection, selection, received adapter |
| Received page | `zeus/ticket/received_page.rs` | Received review presentation |

## Related

- [Ticket Files](ticket-files.md)
- [Ticket domain](ticket-domain.md)
- [Project sharing](project-sharing.md)
