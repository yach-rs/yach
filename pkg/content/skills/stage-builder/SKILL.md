---
name: stage-builder
description: Use when designing or revising Yach ticket stages, choosing Flow nodes or gates, or turning an existing workflow into a Workshop stage set.
---

# Stage Builder

**Call Workshop `listStageBuildingBlocks` before recommending or drafting stages.** Use the returned node kinds and gate kinds. Existing flows are examples, not the catalog. If the tool is unavailable, say so; do not guess which kinds are registered.

## Design the stage set

- A stage pairs one Flow with one gate after it. Put work inside the Flow; put the decision to advance the ticket in the gate. A `PermissionNode`, if listed, requests a decision inside a Flow through messaging; it does not replace the stage gate. Publication, if needed, is the set's optional `publication`: one gateless flow after the last gate.
- Use `userOpen` for a manually opened gate. For `quorum`, use Gate `listPolicies` in the relevant global or project scope and use a real `policyId`. Never invent a policy or assume flow success opens the gate.
- Keep simple flows as a single leaf. Use `Sequence` for ordered work, `Selector` or `Fallback` for alternatives, `AlwaysSucceed` when a child's failure intentionally must not stop the sequence, and `Parallel` only for independent work. The catalog lists executable leaves, not graph controls.
- Use explicit blackboard bindings to pass JSON values between nodes (`name` is the node's field; `key` is the blackboard key). Keep files in the execution workspace, not in the blackboard. Verify node configuration against an existing valid example or tool contract before using it; the catalog gives kind names, not configurations.

## Draft and revise

1. Start from the user's actual workflow. Read only the paths they name. Group work by where they want a decision, not by how many commands it takes.
2. Call `proposeStageDraft` with the request in the user's words and `ready: false` as soon as there is a draft to show. Pass the returned draft's `id` as `draftId` on revisions. Pass `workItemId` only when revising an existing saved set.
3. Mark the draft `ready: true` when each shape has a name and at least one complete stage. Offer alternatives only when the grouping meaningfully changes where the user reviews work.
4. Let the user save the draft or use `saveStageSet` when asked to save directly. Pass the existing `workItemId` to revise a saved set. Project links are user-only. Do not run a trial merely to draft it.
