# Components — Shared Presentation

- Reuse GPUI Kit's buttons, dialogs, inputs, menus, and other existing controls. Expose only currently consumed types through explicit re-exports; do not add speculative exports.
- Add Yach compositions only for demonstrated shared presentation/behavior. Do not create pass-through wrapper types around every Kit control or remake buttons from clickable layout elements.
- Components receive values and callbacks. They must not access backend services, databases, runtime ownership, or feature-private state.
- Use semantic appearance supplied by the theme. Do not select literal colors or font families here, and do not introduce a second theming API.
- Preserve Kit's keyboard, focus, accessibility, and overlay behavior. Stateful widgets retain their entities rather than recreating them during render.
- Feature-specific dialogs remain with their feature UI; only reusable presentation belongs here.
- Shared file browsing: `caret_tree.rs` (collapsed caret tree, file-only selection, optional checkboxes), `vault_search.rs` (one search field, `key:value` chip, emits a `VaultMatch`), `file_reader.rs` (header, Markdown or numbered source body, blame gutter, Reading settings button), `reading_settings.rs` (the popover), `front_matter.rs` (split and two-column table). The `DocsBrowser` is retired.
- Callback ownership: a component never calls dispatchers, the runtime, or Config. The host builds `Rc<dyn Fn>` inputs in `application/shell/services.rs` (`reader_inputs`, `vault_search`, `repository_tree`) and passes them in: `DocumentLoad`, `BlameLoad`, `SearchVault`, `SaveReaderSettings`, with the settings watch in `ReadingSettingsInputs`. Components emit events (`CaretTreeEvent`, `VaultSearchEvent`); the host decides what opening a file does.
- Markdown: `markdown.rs` is the one Markdown renderer. Its text entry points split leading front matter with `front_matter::split` and place the shared table above the body. Surfaces that build their own `TextView` for handlers (the chat transcript, sticky notes, canvas blocks) call the same split and table and keep their own handlers.
- Reader settings: the popover's scope is set by the host (`ReaderScope` in `settings/store.rs`). Each reader has its own persisted settings; the sidebar file viewer's Phase attribution is a separate mechanism.
- Yach-authored defaults, tooltips, accessibility labels, and formatted text come from [application/labels](../labels/AGENTS.md). Accept externally supplied content separately; never derive component IDs from visible labels.

Follow [UI rules](../AGENTS.md) and [root rules](../../../../../AGENTS.md).
