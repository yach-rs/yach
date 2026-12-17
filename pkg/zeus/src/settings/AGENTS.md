# Settings — User-Facing Configuration

This is the single owner for application preferences and configuration screens. The Settings sheet and the Keyboard Shortcuts view are implemented; do not add empty page scaffolding or create a separate config-page hierarchy. See [Settings design](DESIGN.md).

- Keep settings views and supporting dialogs here. Reuse shared components and the appearance owner.
- Own the view content and the preference persistence. The Settings sheet and the Keyboard Shortcuts view are the substantive retained views; `application/overlays/manager.rs` retains and focuses them over the retained workspace, and `application/overlays/coordinator.rs` holds the overlay lifecycle state policy. Do not add parallel wrapper views for these surfaces.
- Read/write through the existing typed Config infrastructure on Tokio; never write a separate preferences file or mutate backend state during render.
- Apply appearance through `application/theme/` on GPUI's foreground executor. Preserve typed failures and distinguish saved values from failed or pending changes.
- Keep feature-specific operational UI with its feature rather than treating every feature operation as a setting.
- Headings, descriptions, control labels, validation messages, and confirmations come from [application/labels](../application/labels/AGENTS.md). Configuration keys/enum storage values remain stable and non-translatable.

## Area order

`ORDER` in `settings/pages/overlay.rs` defines the visual order; the render loop walks `ORDER` and pulls `self.areas[area.index()]`. `Area::index()` gives stable array positions. Do not assume `ORDER[i].index() == i`, and do not reshuffle the mounted array. Area lists are not maintained here; read `overlay.rs`.

Knowledge and Discuss preference writes patch one field at a time via single-key JSON `Map` and `dispatch_save_config_section`. List fields (excluded_paths, allowed_extensions) encode per-row inputs to JSON arrays on blur; embedded delimiters are preserved through the encode/decode round trip.

Plugin registrations (the Plugins section of the Harnesses page, reached from Workshop's App lens) read and write the `plugins` Config section as a whole-section read-modify-write. The Hermes service reconciles from the Config watch; this UI never starts or stops a process, and only Retry calls the service. See [Chat harness plugins](../../../../docs/engineering/architecture/chat-plugins.md).

Account records belong to Tyto. Account saves are explicit user actions (Save button), not implicit preference blurs. Tyto owns the authoritative connection list; Yach UI is a form layer over Tyto's records.

Harness provider persistence: Workshop → App → Harnesses adds harnesses through the existing provider registration path, either `dispatch_add_provider` (`settings/pages/discuss_provider.rs`) or saving the configured or discovered provider list. Records are stored in the `discuss` Config section. A new chat session reads the current configured providers on session start; per-session runtime choices (model, effort, reading preferences) are not part of this Config section and live with the chat-page/session owner. The Settings area does not poll provider runtime state per turn.

## Owner gotchas

- **ORDER vs index**: visual order differs from array index order; do not reshuffle the mounted array.
- **Knowledge list encoding**: per-row inputs encode to JSON on blur; not user-editable.
- **Knowledge root clear**: empty root saves as `Value::Null`, not key removal.
- **Discuss provider save**: full `AcpProvider` serde, then authoritative reread confirms saved value.
- **Discuss stdio detection**: untagged Stdio omits the type tag; current string-match detection fails on load — saved stdio edits do not round-trip.
- **Account credential drafts**: `details.save` always forwards `self.draft`; any secret-input change invalidates the draft. Blank fields do not suppress the draft token.
- **Account probe state**: probe success is point-in-time, not ongoing health.
- **Retention validation**: `checked_retention` allows negative `now_seconds` subject to checked arithmetic; production clock acquisition rejects pre-epoch time.

See [Configuration UI](../../../../docs/engineering/architecture/configuration-ui.md) for architecture and data flows.

Follow [UI rules](../application/AGENTS.md) and [root rules](../../../../AGENTS.md).
