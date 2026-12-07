---
title: Merge backs
description: How a merge back operates after a phase run in an agent workspace.
type: guide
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
updated: 2026-12-05
---

Return an accepted, landed phase to the user's chosen branch. Two paths exist:

- **Direct merge (eligible executions).** An execution that landed on a Git-first generated phase branch first gets one direct merge by the user's own `git` CLI, run by Project. Only a confirmed conflict falls through to recovery. An unsafe direct merge refuses instead.
- **Legacy.** Every other execution keeps the shell-command return. Project makes its in-process checkout and ref changes. The return and any recovery are the user's configured shell commands, recovery agent and session.

No path pushes, fetches or publishes.

Read [Landing ceremony](../architecture/landing-ceremony.md) first for the gate, ordinary landing and prepared commit messages.

## Direct merge first (eligible executions)

Eligibility is read from the stage's frozen landing identity. A Git-first identity makes the execution eligible. Released root records are not consulted. Ineligible attempts run today's path unchanged.

1. **Release first.** Ticket asks Project to release the landed execution (`release_landed_execution`). `NotYetReleased` makes the attempt wait. A refusal moves the attempt to `failed-preserved` with its release refusal key. The phase branch is never touched before release completes.
2. **Location.** Destination order is unchanged: pinned or override, then the previous context, then the recorded takeoff branch, then the checked-out branch.
   - The destination is checked out in the user's checkout and that checkout is clean (no in-progress Git operation, no modified or staged files). Untracked files do not block by themselves; Git itself refuses a merge whose result would overwrite an untracked file. The **primary checkout** is used.
   - The destination is checked out there but the checkout is unsafe: refused as `checkout_dirty`.
   - Another branch, or a detached HEAD, is checked out there: Project creates a **managed linked worktree** at `<managed parent>/<worktree id>` (the id the ticket's merge-back reserved and kept across reruns) with `git worktree add`, and uses it for the direct merge and for any fallback. The primary checkout stays on its own branch. If creation fails before the location is pinned, only that owned, unpinned worktree is removed.
   - The worktree id, managed parent, path, destination, destination tip and phase tip are persisted on the attempt before the merge runs. A pinned location is never rolled back. Retries reuse it.
3. **Direct merge.** Project reruns the checks: destination HEAD equals the pinned destination tip, the phase branch tip equals the pinned phase tip, the checkout is clean, and no Git operation is in progress. It then runs `git merge --no-overwrite-ignore -- <phase>` with `GIT_MERGE_AUTOEDIT=no`.
   - **Up to date:** when the destination already contains the phase tip, the merge is a no-op and counts as success.
   - **Fast-forward:** when the destination is an ancestor of the phase tip, Git may fast-forward. The command passes no fast-forward flag, so the user's Git configuration (for example `merge.ff`) applies. Yach does not force a merge commit.
   - **Diverged histories** get a merge commit with Git's default message. It goes through the same postconditions. If Git cannot complete the merge commit, the attempt refuses. Yach never pushes.
4. **Postconditions.** Exit status alone is not success. After a zero exit, Project reopens the repository and requires: no Git operation in progress, a clean checkout, HEAD at the destination tip, the phase tip unchanged, and the phase tip an ancestor of the destination tip. A failed check is a refusal, not a success.
5. **Conflict.** Unmerged paths make Project run `git merge --abort`. It then requires HEAD to be the original destination commit. The location is then handed to the recovery flow below, in that same location. The execution branch is never discarded.
6. **Success.** The verified tip is recorded and the attempt finishes through the normal verified path. Recovery does not run.

**Limits of this path**

- Each `git` call has a 120-second per-command deadline. On Unix the child's process group is killed on timeout. On other platforms only the child process is killed. A timeout surfaces as an error, not as a recorded merge. Yach does not cancel the bus request at that point; the caller waits for the call to return. Apply-step errors that are not mapped refusals are returned to the caller and leave the attempt pending; they are never recorded as merged.
- Cleanup removes the managed worktree only when the recorded phase tip is present and verified. A failed or unverified attempt keeps its worktree. The phase branch is deleted only when it has not moved and no worktree holds it.

**Retry after a refused direct merge.** Rerun reserves a new attempt id and keeps the worktree id and path. Unpinned destination and tips are cleared, so the direct step needs them again and may stop with an ambiguous-launch error. If the retained worktree's HEAD is still on the phase branch, the apply refuses even when the destination and tips are pinned, because it requires HEAD on the destination. Source reading shows no automatic resume. This path has not been exercised.

## Security boundary

The merge-back worktree is a Yach-managed linked directory, not an operating-system sandbox. The configured shell commands run with the user's permissions and can touch anything they can reach. The recovery agent and interactive session act through the provider the user chose. Configure only trusted commands, agents and prompts.

## Status

The direct merge for eligible executions is implemented in source (`pkg/hades/src/project/workspace/merge_back.rs`, `pkg/hades/src/ticket/merge_back_compose.rs`). No release validation has been run. By rule no test spawns the system `git`, so the direct path is not exercised by tests. This checkout does not build: `pkg/migrations/0132_workspace_intent_phase_branch.sql` is missing (see the [takeoff concept](../concepts/takeoff-landing-jj-git-worktrees.md#git-first-takeoff-generated-phase-branch)). The legacy shell-command return is not verified here either. Release verification is required before relying on it.

## Configure (Workshop)

In the phase-set room, for an **agent** stage, enable merge-back and set:

| Field | Meaning |
|---|---|
| Shell command | One or more commands, run with `interpreter` (default `sh`) in the attempt's worktree. |
| Provider and agent | The non-interactive recovery agent. |
| Prompt | Given to that agent after a failed first shell attempt. |

Saving is refused for user-folder stages (including Just do it), empty commands, or an empty provider, agent or prompt.

## Context and result files

Both files live in the worktree's Git admin directory. Get its path with `git rev-parse --git-dir`. Yach writes the context on the legacy path and on the eligible recovery fallback. The direct merge itself writes no context file.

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

`result_missing`, `result_invalid`, `stale_attempt`, `object_missing`, `destination_moved`, `destination_missing`, `override_missing`, `session_failed`, `cancelled`, `flow_failed`, `flow_aborted`, `unknown`. Direct-merge path: `checkout_dirty`, `direct_merge_unsafe`, `direct_merge_ref_moved`, `direct_merge_state_unknown`. Release refusals: `release_identity_mismatch`, `release_intent_missing`, `release_phase_tip_moved`.

## Recovery and cancel

- **Preserved state.** A refused or failed attempt never deletes anything. Yach has no janitor, and archiving a ticket does not remove the worktree. This guide defines no manual removal path.
- **Cancel.** Cancelling a ticket while an attempt is running marks it failed-preserved with `cancelled`. The session is cancelled. The worktree is kept. Cancelling a pending attempt is not described here.
- **Cleanup.** Only a verified success deletes the phase ref, and only when its OID still matches the one recorded at attempt launch. If the OID has moved, Yach leaves the ref alone and logs a warning. When worktree release succeeds, Ticket marks cleanup done. A moved ref alone does not fail the return, block advancement, or require manual cleanup. Cleanup is a separate step after the verified commit is recorded; if release fails, cleanup stays incomplete and is retried.

## Accepted limitations

- The context file is writable by your command, and Yach uses its `destination_branch` for verification and for rerun. A command that rewrites it can change what is verified.
- A direct-merge attempt refused and left `failed-preserved` does not resume automatically on rerun (see above). Recovery through a new attempt is not verified.
- Some incomplete launches need a backend restart before they resume.
- If the recorded takeoff branch is gone and no branch is checked out, the attempt can stay pending instead of failing. Rerun applies only to failed attempts. Source-inferred; not exercised.
- Cancelling an accepted, opted-in phase whose message is not ready can leave its landing pending, by design.
- Approval choices are saved before the gate opens and rolled back if it refuses. A quorum opening in between can consume them first; the race is narrow.

## Related

- [Landing ceremony](../architecture/landing-ceremony.md)
- [Ticket domain](../architecture/ticket-domain.md)
