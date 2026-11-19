# Settings — User-Facing Configuration

This is the single owner for application preferences and configuration screens. The Settings sheet and the Keyboard Shortcuts view are implemented; do not add empty page scaffolding or create a separate config-page hierarchy. See [Settings design](DESIGN.md).

- Keep settings views and supporting dialogs here. Reuse shared components and the appearance owner.
- Own the view content and the preference persistence. The Settings sheet and the Keyboard Shortcuts view are the substantive retained views; `application_ui/overlays/manager.rs` retains and focuses them over the retained workspace, and `application_ui/overlays/coordinator.rs` holds the overlay lifecycle state policy. Do not add parallel wrapper views for these surfaces.
- Read/write through the existing typed Config infrastructure on Tokio; never write a separate preferences file or mutate backend state during render.
- Apply appearance through `application_ui/theme/` on GPUI's foreground executor. Preserve typed failures and distinguish saved values from failed or pending changes.
- Keep feature-specific operational UI with its feature rather than treating every feature operation as a setting.
- Headings, descriptions, control labels, validation messages, and confirmations come from [application_ui/labels](../application_ui/labels/AGENTS.md). Configuration keys/enum storage values remain stable and non-translatable.

## Current inventory

Eight areas are mounted and seven sections are shown. `Area::index()` assigns stable array positions (Desktop=0, Flow=1, Appearance=2, Knowledge=3, Discuss=4, Accounts=5, Identity=6, Terminal=7); `ORDER` in `overlay.rs` defines the visual order: Discuss, Identity & machines, Tickets (the Flow area), Docs (the Knowledge area), App (the Appearance area, which also shows the Desktop area), Terminal, Accounts. Desktop has no section of its own. The render loop walks `ORDER` and pulls `self.areas[area.index()]`. Do not assume `ORDER[i].index() == i`.

Knowledge and Discuss preference writes patch one field at a time via single-key JSON `Map` and `dispatch_save_config_section`. List fields (excluded_paths, allowed_extensions) encode per-row inputs to JSON arrays on blur; embedded delimiters are preserved through the encode/decode round trip.

Account records belong to Tyto. Account saves are explicit user actions (Save button), not implicit preference blurs. Tyto owns the authoritative connection list; Yach UI is a form layer over Tyto's records.

Discuss provider persistence: Settings → Discuss → Add Provider persists the configured provider list in the `discuss` Config section via `dispatch_save_config_section`. A new chat session reads the current configured providers on session start; per-session runtime choices (model, effort, reading preferences) are not part of this Config section and live with the chat-page/session owner. The Settings area does not poll provider runtime state per turn.

## Owner gotchas

- **ORDER vs index**: visual order differs from array index order; do not reshuffle the mounted array.
- **Knowledge list encoding**: per-row inputs encode to JSON on blur; not user-editable.
- **Knowledge root clear**: empty root saves as `Value::Null`, not key removal.
- **Discuss provider save**: full `AcpProvider` serde, then authoritative reread confirms saved value.
- **Discuss stdio detection**: untagged Stdio omits the type tag; current string-match detection fails on load — saved stdio edits do not round-trip.
- **Account credential drafts**: `details.save` always forwards `self.draft`; any secret-input change invalidates the draft. Blank fields do not suppress the draft token.
- **Account probe state**: probe success is point-in-time, not ongoing health.
- **Retention validation**: `checked_retention` allows negative `now_seconds` subject to checked arithmetic; production clock acquisition rejects pre-epoch time.

See [Configuration UI](../../../docs/engineering/architecture/configuration-ui.md) for architecture and data flows.

Follow [UI rules](../application_ui/AGENTS.md) and [root rules](../../../AGENTS.md).
