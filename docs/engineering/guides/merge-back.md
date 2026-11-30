---
references:
- pkg/hades/src/ticket/merge_back_compose.rs
- pkg/hades/src/ticket/merge_back_node.rs
- pkg/hades/src/ticket/merge_back_terminal.rs
- pkg/hades/src/ticket/engine.rs
- pkg/hades/src/ticket/launch.rs
- pkg/hades/src/ticket/approve.rs
- pkg/hades/src/ticket/types.rs
- pkg/hades/src/ticket/messages.rs
- pkg/hades/src/ticket/queries/mod.rs
- pkg/hades/src/project/workspace/merge_back.rs
- pkg/hades/src/workshop/drafts.rs
- pkg/hades/src/project/messages.rs
- pkg/zeus/src/labels/workshop.rs
- pkg/zeus/src/ticket/page/view.rs
- pkg/migrations/0122_merge_back.sql
- pkg/migrations/0123_project_commit_instructions.sql
updated: 2026-11-30
type: guide
title: Merge-back
---
Return an accepted, landed phase to the user's chosen branch by running the user's own Git commands. Yach runs no Git itself. The return, and any recovery, is the user's configured shell commands, recovery agent and session.

Read [Landing ceremony](../architecture/landing-ceremony.md) first for the gate, ordinary landing and prepared commit messages.

## Security boundary

The merge-back worktree is a Yach-managed linked directory, not an operating-system sandbox. The configured shell commands run with the user's permissions and can touch anything they can reach. The recovery agent and interactive session act through the provider the user chose. Configure only trusted commands, agents and prompts.

## Status

Not built or tested in this revision. Release verification is required before relying on it.

## Configure (Workshop)

In the phase-set room, for an **agent** stage, enable merge-back and set:

| Field | Meaning |
|---|---|
| Shell command | One or more commands, run with `interpreter` (default `sh`) in the attempt's worktree. |
| Provider and agent | The non-interactive recovery agent. |
| Prompt | Given to that agent after a failed first shell attempt. |

Saving is refused for user-folder stages (including Just do it), empty commands, or an empty provider, agent or prompt.

## Context and result files

Both files live in the worktree's Git admin directory. Get its path with `git rev-parse --git-dir`.

Context, written by Yach before every attempt (`yach-merge-back.json`):

```json
{
  "attempt_id": "3f0c8f2e-0d4b-4a7e-9d64-1d2f8a7c9b10",
  "phase_ref": "yach/<ticket-id>/<stage-number>",
  "destination_branch": "main",
  "destination_tip": "<40-hex commit>",
  "worktree_path": "/path/to/worktree"
}
```

Result, written by your command (`yach-merge-back-result.json`):

```json
{
  "attempt_id": "3f0c8f2e-0d4b-4a7e-9d64-1d2f8a7c9b10",
  "commit": "<full 40-hex commit>"
}
```

Yach accepts the result only when `attempt_id` matches the live attempt, the commit exists, and it equals the destination branch's current tip. A missing or invalid file, a stale attempt, a missing object, or a moved destination is refused.

### Minimal hand-off example

Your command does its own Git work first. Only the hand-off is shown; `commit` is set by those steps.

```sh
ctx="$(git rev-parse --git-dir)/yach-merge-back.json"
attempt_id=$(jq -r .attempt_id "$ctx")
printf '{"attempt_id":"%s","commit":"%s"}\n' "$attempt_id" "$commit" \
  > "$(git rev-parse --git-dir)/yach-merge-back-result.json"
```

Write the result only after your Git steps succeed. A zero exit from a shell node ends that branch of the Flow; it is not verified success until Yach checks the result above.

## Attempt flow

1. Shell attempt 1 exits zero: its branch ends. Yach then verifies the result.
2. It fails: the recovery agent runs against the same worktree.
3. Shell attempt 2 runs. Exit zero: verification as above.
4. Shell attempt 2 fails: an interactive session opens in the same worktree. Resolve it from the ticket. Resolution names the live `attempt_id` and the `returned_commit`, then Yach verifies as above.

No third automatic attempt runs. Flow recovery may re-dispatch an interrupted shell node, so keep commands safe to repeat. That is different from a user rerun, which starts a new attempt id.

## Ticket actions

| Action | When | Notes |
|---|---|---|
| Takeoff override | Before an isolated phase starts | User only. Must name an existing local branch. Shows the source and commit. |
| Destination override | At approval | Must name an existing local branch; the branch is checked when saved. Quorum approvals do not ask. |
| Edit prepared message | At approval | Overrides the ready message. Quorum approvals do not ask. |
| Resolve session | Shell attempt 2 failed; session open | Names `attempt_id` and `returned_commit`. |
| Rerun | Attempt is failed-preserved | Starts a new attempt in the same worktree. |

Rerun is the only retry path. A rerun can replace the destination only while the attempt's destination is unpinned. Once the worktree exists the destination is pinned, and a replacement is refused.

An explicit override that is missing at launch is not replaced with a default. The attempt moves to failed-preserved with `override_missing`.

## Refusal keys

`result_missing`, `result_invalid`, `stale_attempt`, `object_missing`, `destination_moved`, `destination_missing`, `override_missing`, `session_failed`, `cancelled`, `flow_failed`, `flow_aborted`, `unknown`.

## Recovery and cancel

- **Preserved state.** A refused or failed attempt never deletes anything. Yach has no janitor, and archiving a ticket does not remove the worktree. This guide defines no manual removal path.
- **Cancel.** Cancelling a ticket while an attempt is running marks it failed-preserved with `cancelled`. The session is cancelled. The worktree is kept. Cancelling a pending attempt is not described here.
- **Cleanup.** Only a verified success deletes the phase ref, and only when its OID still matches the one recorded at attempt launch. If the OID has moved, Yach leaves the ref alone and logs a warning. When worktree release succeeds, Ticket marks cleanup done. A moved ref alone does not fail the return, block advancement, or require manual cleanup. Cleanup is a separate step after the verified commit is recorded; if release fails, cleanup stays incomplete and is retried.

## Accepted limitations

- The context file is writable by your command, and Yach uses its `destination_branch` for verification and for rerun. A command that rewrites it can change what is verified.
- Some incomplete launches need a backend restart before they resume.
- If the recorded takeoff branch is gone and no branch is checked out, the attempt can stay pending instead of failing. Rerun applies only to failed attempts. Source-inferred; not exercised.
- Cancelling an accepted, opted-in phase whose message is not ready can leave its landing pending, by design.
- Approval choices are saved before the gate opens and rolled back if it refuses. A quorum opening in between can consume them first; the race is narrow.

## Related

- [Landing ceremony](../architecture/landing-ceremony.md)
- [Ticket domain](../architecture/ticket-domain.md)
