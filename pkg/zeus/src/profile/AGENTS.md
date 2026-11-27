# Profile UI — Myself, Rotation, All Bills, My Day

Peer feature module for the user's own profile surfaces. It holds the Myself page, the root-rotation frame, the All Bills flyover, and the My Day overlay. Architecture: [my-profile](../../../../docs/engineering/architecture/my-profile.md). Concept: [sonya-and-the-profile](../../../../docs/engineering/concepts/sonya-and-the-profile.md).

## Rules

- **Truthful unavailable.** Show a fact only when its owner reports it. Unknown facts render Unavailable; never render them as empty or absent. "No credentials" is reserved for a known-empty inventory and is not shown in this build.
- **No disk scanning.** Never read, detect, or display tool logins or secrets from disk. Credentials stay Unavailable.
- **Independent sources.** Each Myself source keeps its own Loading / Ready / Failed state. Do not add a bundling read that lets one failure blank unrelated data. Do not use `GetUserPublicIdentity` here.
- **Unsupported actions stay disabled.** Per-wrapping Rotate and agent-key Revoke have no operation; keep them visible and disabled with a concise reason. Do not invent operations.
- **Labels.** Text comes only from `application/labels/profile`, `my_day`, and `celebration`. The rotation restart and exit text comes from `labels/identity` through the shared rotation path. No inline or feature-local catalog.
- **Rotation reuse.** The wrapping-decision body is the shared `application/components/rotation.rs`. Rotation calls the existing `rotate_root` only, under the existing unlocked-state guards, and keeps the restart-required treatment. Do not add a second secret-entry flow or new Enclave mechanism.
- **Rotation visibility.** Rotation items stay `pub(super)`. Do not widen them for other modules.
- **Myself is never persisted.** Myself is not written to `LastView`; relaunch lands on the default view.
- **Briefing is read-only here.** My Day displays the saved `DayBriefing`. It does not generate one on open or launch. Replies continue the Sonya project's existing session through the shared bridge, and a harness-driven session is read-only.
- **Local Sonya project.** Resolve it with `ensure_sonya_project`. Never use the adopted `UserState.sonya_project_id`.
- **Bill art.** Scenes come from the stored `Bill` scene through `bill_art_path`. Do not choose scenes in the UI.
- **Notes fold at read time.** Parse Markdown once when notes load and store the excerpt offset. Never parse or fold in `render`. See [my-profile](../../../../docs/engineering/architecture/my-profile.md#my-day-tabs).
- **Notes read independently.** The notes tab keeps its own list state. Do not couple it to briefing loads, and do not let either tab's failure blank the other.
- **Safe Markdown only.** Notes never load images and open only `http`/`https` links on explicit activation. Do not add other schemes or image loading without review.
- **Approve re-checks.** Approve in My Day re-reads the ticket and proceeds only when the saved execution still matches the current stage.

Follow [root rules](../../../../AGENTS.md) and [application UI rules](../application/AGENTS.md).
