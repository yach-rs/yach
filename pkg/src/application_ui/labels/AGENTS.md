# Labels — Application Text Catalog

Owns all Yach-authored runtime display text, regardless of the consuming module: shared UI, feature pages, CLI/help, confirmations, error messages, and panic/expect diagnostics.

- Put static text in named constants and complete formatted messages in functions grouped by concern (`tray.rs`, `cli.rs`, `discuss.rs`, `errors.rs`, `diagnostics.rs`, etc.). Do not create separate text catalogs in features or infrastructure.
- Keep complete phrases, punctuation, and parameterized templates here. Do not assemble sentences or bake English grammar into callers. Use typed inputs and return plain Rust text; no backend operations, GPUI entities, configuration access, or I/O in this catalog.
- Yach-owned enum/status display names belong here too; do not use `Debug` as a substitute for labels. Provider-supplied text and third-party error content are external data, not literals to copy into this catalog.
- Never derive widget IDs, route names, comparison keys, or persistence keys from translated labels. Protocol IDs, serialization/configuration keys, SQL, paths, test fixtures, compiler metadata, and format-only syntax are not translatable text. Preserve their values and contracts.
- Strings inside `tracing::trace/debug/info/warn/error!` remain with the diagnostic call site. Do not move logs into the display catalog.
- `clippy::disallowed_macros` denies `format!` outside this catalog. Only narrowly documented machine-identity construction and the three Aves-generated domain response-enum expansions may use local expectations. Generated protocol diagnostics are Aves-owned text, not a Yach catalog to duplicate. Do not suppress the lint across an entire view or infrastructure module.
- That lint does not detect every bare string literal. The no-inline-display-text rule remains binding even when Clippy cannot infer text's purpose. No AST/source-policy tests or custom lint framework.
- The developer QA harness in `pkg/src/qa/` (`qa` feature) is not application display text; it keeps its text inline under one module-level `disallowed_macros` expectation. Do not add a QA catalog here.
- This is a single-source English catalog preparing for localization, not a second UI framework or a new translation engine. Add a locale/resource mechanism only with explicit scope.

Follow [UI rules](../AGENTS.md) and [root rules](../../../../AGENTS.md).
