# Profile UI — Myself, Rotation, All Bills, Sticky Notes

Peer feature module for the user's own profile surfaces. It holds the Myself page, the root-rotation frame, the All Bills flyover, and the Sticky Notes flyover. Architecture: [my-profile](../../../../docs/engineering/architecture/my-profile.md). Concept: [sonya-and-the-profile](../../../../docs/engineering/concepts/sonya-and-the-profile.md).

## Rules

- **Truthful unavailable.** Show a fact only when its owner reports it. Unknown facts render Unavailable; never render them as empty or absent. "No credentials" is reserved for a known-empty inventory and is not shown in this build.
- **No disk scanning.** Never read, detect, or display tool logins or secrets from disk. Credentials stay Unavailable.
- **Independent sources.** Each Myself source keeps its own Loading / Ready / Failed state. Do not add a bundling read that lets one failure blank unrelated data. Do not use `GetUserPublicIdentity` here.
- **Unsupported actions stay disabled.** Per-wrapping Rotate and agent-key Revoke have no operation; keep them visible and disabled with a concise reason. Do not invent operations.
- **Labels.** Text comes only from `application/labels/profile`, `labels/sticky_notes`, and `celebration`. The rotation restart and exit text comes from `labels/identity` through the shared rotation path. No inline or feature-local catalog.
- **Rotation reuse.** The wrapping-decision body is the shared `application/components/rotation.rs`. Rotation calls the existing `rotate_root` only, under the existing unlocked-state guards, and keeps the restart-required treatment. Do not add a second secret-entry flow or new Enclave mechanism.
- **Rotation visibility.** Rotation items stay `pub(super)`. Do not widen them for other modules.
- **Myself is never persisted.** Myself is not written to `LastView`; relaunch lands on the default view.
- **Local Sonya project.** Resolve it with `ensure_sonya_project`. Never use the adopted `UserState.sonya_project_id`.
- **Bill art.** Scenes come from the stored `Bill` scene through `bill_art_path`. Do not choose scenes in the UI.
- **Notes fold at read time.** Parse Markdown once when notes load and store the excerpt offset. Never parse or fold in `render`. See [my-profile](../../../../docs/engineering/architecture/my-profile.md#sticky-notes).
- **Notes read independently.** The notes flyover keeps its own list state. A read failure while loaded does not blank previously loaded notes.
- **Safe Markdown only.** Notes never load images and open only `http`/`https` links on explicit activation. Do not add other schemes or image loading without review.

Follow [root rules](../../../../AGENTS.md) and [application UI rules](../application/AGENTS.md).
