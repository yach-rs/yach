# Components — Shared Presentation

- Reuse GPUI Kit's buttons, dialogs, inputs, menus, and other existing controls. Expose only currently consumed types through explicit re-exports; do not add speculative exports.
- Add Yach compositions only for demonstrated shared presentation/behavior. Do not create pass-through wrapper types around every Kit control or remake buttons from clickable layout elements.
- Components receive values and callbacks. They must not access backend services, databases, runtime ownership, or feature-private state.
- Use semantic appearance supplied by the theme. Do not select literal colors or font families here, and do not introduce a second theming API.
- Preserve Kit's keyboard, focus, accessibility, and overlay behavior. Stateful widgets retain their entities rather than recreating them during render.
- Feature-specific dialogs remain with their feature UI; only reusable presentation belongs here.
- `docs_browser.rs` is the shared Docs-browser presentation: it takes values and emits events, and calls no services. Vault orchestration stays in `utils/vault_docs.rs`.
- Yach-authored defaults, tooltips, accessibility labels, and formatted text come from [application/labels](../labels/AGENTS.md). Accept externally supplied content separately; never derive component IDs from visible labels.

Follow [UI rules](../AGENTS.md) and [root rules](../../../../../AGENTS.md).
