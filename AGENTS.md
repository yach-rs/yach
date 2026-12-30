# Yach – Agent index

Yach is the loop orchestrator for those who craft code: it helps them guide their team, people and agents, to build the right thing… correctly. It orchestrates the user's existing harnesses, loops and tools rather than being a harness itself; organizing the work into projects and tickets is part of that, not the point. The code adapts the native Aves boilerplate. Lexomis is a reference method, not a required workflow. See [README.md](README.md), [Product](PRODUCT.md) and [Design](DESIGN.md).

## Product and adaptation boundary

- Yach is a coding product, not the source application's reading/writing or Outlook/Google Reader-like product. Inherited feature names and design studies do not establish Yach requirements.
- Approved 1002 direction, implemented for the Project, Ticket and Gate bus domains: Project, Ticket and Gate are separate bus domains. The Ticket domain owns a durable ordered sequence of stages; each stage is a fixed (regular Aves child flow, gate) pair, with no upper stage limit, optionally ending in one publication entry that dispatches a regular Aves publish flow without a gate. A stage's gate is a policy selection — a configured quorum of reviewer roles, or a gate the user opens — not a node kind: the ticket is not an Aves Flow and carries no wrapper node kinds; no live Flow-graph editing, rebase or successor orchestration exists. Child flows may themselves contain BTs; the ticket does not. Tasks (the Tasks domain) and metadata use project-defined JSON Schema slots. Ticket tab bodies are Rhai canvases over built-ins and those slot values. A project's routines are Aves Flows bound to one trigger (cron, broadcast or external source) and each firing spawns a job ([Project routines](docs/engineering/architecture/project-routines.md)); full project behavior belongs to 1004. Personal Work is user-owned. The existing `tasks` table and Aves Tasks domain are implementation facts behind routines, not the user-facing Task concept. For product identity, planning and PRDs start at [PRODUCT.md](PRODUCT.md); for design start at [DESIGN.md](DESIGN.md). Agreed designs are not implemented UI. Brand assets used by code are symlinks to their design masters; edit the master, not the link.
- The first-release roadmap matrix ([PRODUCT.md](PRODUCT.md)) targets every cell against its own stated behavior: OK (5 minutes, unified for every persona), then each persona's Aha (15 minutes) and Oh yeah (1 hour), built in that order. The times are product goals for how long a person gives us, not claims of implemented behavior; detailed acceptance and verification belong to planning.
- `../aves` owns reusable runtime and harness integration. The author's `~/.config/opencode/skills/lexomis/`, supporting core skills, commands, and agents define the method reviewed in `PRODUCT.md`. Do not modify these external sources without explicit scope.
- The Cargo workspace contains the `hades`, `zeus`, `poseidon`, and `uranus` crates; the binary is `yach`. On macOS desktop, configuration and durable data default to `~/Library/Application Support/yach/`. For other desktop defaults, see the [runtime rules](pkg/poseidon/AGENTS.md#configuration-and-logs). Configuration and data overrides are independent: use `--data-dir <separate-directory>` for an independent instance; `--config` alone does not isolate data. Existing files are not migrated automatically.
- Lexomis content registration and coding-specific orchestration are not implemented. Keep methodology content application-owned and reusable harness/provider mechanisms in Corv; do not invent a second runtime or claim the empty `AssetLibrary` is populated.

## Local authority

- Infrastructure and CLI: [runtime](pkg/poseidon/AGENTS.md). Typed delivery: [bridges](pkg/poseidon/src/desktop/bridges/AGENTS.md). Native window/event-loop rules are [below](#native-frontend).
- [Shared UI](pkg/zeus/src/application/AGENTS.md) — shell, overlays, theme, shared components, and labels. The peer [settings owner](pkg/zeus/src/config/AGENTS.md) holds every user-facing preference and configuration screen.
- Peer feature UI modules: [dashboard](pkg/zeus/src/dashboard/AGENTS.md) — project-led delivery dashboard over Ticket and Project read views (no project navigator); [chat](pkg/zeus/src/chat/AGENTS.md) — phase-independent Chat interface over real Corv Discuss primitives; [profile](pkg/zeus/src/profile/AGENTS.md) — Myself, root rotation, All Bills and Sticky Notes over the user, enclave, machine and project owners. [Workshop](pkg/zeus/src/workshop/AGENTS.md) — the personal Work lab page over the Workshop read views and privileged operations. [Reports](docs/engineering/concepts/reports.md) — read-only usage, allowance and velocity reports over Corv and Ticket reads (`pkg/zeus/src/reports/`). Integration with the shell remains in `application/shell/`.
- Project workspace execution, root records, job records, and the direct Aves Flow workspace hook are governed by [workspace rules](pkg/hades/src/project/workspace/AGENTS.md). Ticket owns capabilities, session tracking, join outcomes, completion, and composition in `pkg/hades/src/ticket/`. Ticket-wide file evidence: [ticket files](docs/engineering/architecture/ticket-files.md).
- [Workshop](pkg/hades/src/workshop/AGENTS.md) — personal Work lab: trials, immutable revisions, links and room Bill evidence.
- [Tasks](pkg/hades/src/tasks/AGENTS.md) — the domain behind user-facing Tasks: task schemas, predefined lists and stage plans; tasks communicate and never gate.
- [Publishing](pkg/hades/src/publishing/AGENTS.md) — the YachShare pusher node, the provider registry, and durable publication outcomes.
- [Coordination](pkg/hades/src/coordination/AGENTS.md) — Yach's typed application for Aves Coordination: mandatory boot supply, signing policy, commit candidates, and the internal `yach_coordination` domain.
- Harness plugins: [chat plugins](docs/engineering/architecture/chat-plugins.md) — machine-local Config registrations, Hermes supervision, the version 1 wire and native projections.
- Project sharing: [architecture](docs/engineering/architecture/project-sharing.md), [coordination chains](docs/engineering/architecture/coordination-chains.md), [trust model](docs/engineering/concepts/sharing-trust-model.md). Supporting context only; the owning `AGENTS.md` files above govern.
- [Application content](pkg/content/AGENTS.md) — personas, skills, and commands.
- Context bundles: [documents domain](docs/engineering/architecture/documents-domain.md), [project vaults](docs/engineering/architecture/project-vaults.md), [context bundles guide](docs/engineering/guides/context-bundles.md), and [documents rules](pkg/hades/src/documents/AGENTS.md).
- Nearest `AGENTS.md` wins within its scope. Engineering docs support those rules, not override them.
- `AGENTS.md` files state what a folder holds and the rules for working in it. They may name the key files a rule is about, but never carry inventories or generated lists of files, folders or assets: the filesystem is the list. Point to the owning folder or its `AGENTS.md` instead, so adding or moving a file doesn't mean updating a list.
- Repository-local agent-process instructions, including `qa-application` and `product-design`, live in `.agents/skills/`; load them by explicit path when needed. The external Lexomis reference catalog is not yet bundled here.

## Layout and commands

- The root `Cargo.toml` declares the workspace; crate manifests and sources live under `pkg/hades/`, `pkg/zeus/`, `pkg/poseidon/`, and `pkg/uranus/`.
- `pkg/hades/src/app.rs` owns the backend facade and shared services; `pkg/poseidon/src/desktop/application.rs` owns desktop process startup/shutdown and `pkg/zeus/src/app.rs` owns the native GPUI event loop/windows. CLI parsing/commands live in `pkg/poseidon/src/desktop/cli.rs`. Do not recreate removed shell directory trees.
- `application/` owns the shared shell, its overlay surfaces, theme, components, and labels. The peer `config/` owns the single user-facing settings area; do not split settings from configuration. Reuse GPUI Kit rather than building another control or theming framework.
- Each crate owns its runtime display text and formatting: backend/domain errors in `pkg/hades/src/labels/`, UI text in [application/labels](pkg/zeus/src/application/labels/AGENTS.md), and CLI text in `pkg/poseidon/src/desktop/cli_labels.rs`. Only tracing messages stay inline. Preserve non-translatable machine identities/keys, SQL, paths, compiler metadata, and test data; never derive identity from translated text. Exception: `pkg/poseidon/src/desktop/qa/` (`yach qa`, the `qa` feature built only by `make build`) is developer tooling and keeps its text inline.
- `utils/error.rs::YachError` is the common application error boundary. Preserve typed domain errors; do not introduce a separate native/application error enum.
- `pkg/hades/src/app.rs` owns the application facade: options/harness structs, stored data directory and runtime, lifecycle, and specific service getters. Resolve directories in native configuration setup, not convenience constructors on start options. Do not invent alternate facade helpers or saved database fields/accessors.
- `pkg/hades/src/utils/` owns shared application database, error, and broadcast helpers. The main database is `<data_dir>/yach.db`, shared through a path-keyed cache. Backend startup performs maintenance and applies the ordered migration queue in `utils/migrations.rs`, tracked in `__yach_migrations`; shutdown performs maintenance again. All numbered migration SQL lives in `pkg/migrations/`; domains own no schema constants. Version 1 creates `tasks` with `id`, `name`, and `state`; its SQL asset lives in `pkg/migrations/0001_tasks.sql`. Config publishes immutable `BootDirectories` (config, data and cache roots) before dependent domains construct. Domains read the published slot through `reader::<BootDirectories>()` and use the data root through the shared helper, not backend database accessors or database-handle construction inputs. Only Config reads the construction input. Do not recompute these paths.
- Use root `[workspace.dependencies]` as the dependency-version authority. Do not change developer-owned `.cargo/local.toml` configuration incidentally.
- Verify implementation against source; module names and stubs do not establish completed reading or writing behavior.
- Keep documentation links current when moving or removing files.
- Changes outside this repository require explicit scope approval.

Build, check, lint and test only through the Makefile targets, run from the repository root through the development environment. Never run bare `cargo check`, `cargo clippy`, `cargo test` or `cargo build`, not even as a quick probe: the targets carry the right flags and features, and the bare shell toolchain may be incomplete.

`make zedy` is the one validation gate. Prefer it; nothing counts as validated until it passes.

```bash
direnv exec . make zedy  # the gate: fmt + check + lint + test + build
```

Its single stages exist as targets (`make fmt`, `make check`, `make lint`, `make test`, `make build`) for narrowing down a failure. `make build_mobile` builds the mobile interface, which is not a default workspace member. A passing stage is not a substitute for the full gate.

## Backend domains

- **1002 target, implemented for the backend:** Project, Ticket and Gate are Yach bus domains. Readiness and workspace are no longer standalone in-process backend services: readiness's completion, session, composition and capability concerns live in Ticket; workspace roots, checkpoints, intents, job records and commit-back live in Project. Retain Aves's direct Flow workspace hook contract. Full project behavior still belongs to 1004, and existing service getters describe current code.
- Declare public operations as Aves bus messages; RPC and MCP are generated, not separately designed. User-only gate decisions and internal lifecycle operations use `#[privileged(reason = "...")]` and generated sudo-service mappings; the old `rpc_skip` attribute is no longer supported.
- **1002 UI target, partly landed:** `delivery_ui/` is now `dashboard/` and reads real Ticket read views instead of the fixed inventory; ticket full pages and flyover live in `ticket/`, Rhai canvas rendering in `canvas/`, and the shell carries Project and Ticket workspaces. Current-path links above remain valid until implementation moves them.
- Each backend domain's own `AGENTS.md` is the local authority for its structure, bus identity, operations, and test commands.
- Domain implementation files belong to the domain folder. A domain's `actor/` subdirectory holds only its actor test module, never production implementation files.
- Inspect a domain in this order when auditing or refactoring it: `domain.rs` → `handle.rs` → `messages.rs` → `types.rs` → `actor.rs` → other implementation files → `mod.rs` last.
- Prefer associated `impl Actor` methods over free implementation helpers. A domain may name an explicit free-function exception in its own `AGENTS.md` — `run_actor(actor)` is one — and that function stays free, outside the router and the operation methods.
- Keep domain core code trait-based and provider-neutral. Concrete provider types, provider-enum dispatch, and provider-specific logic belong to the plugin implementation; the domain depends on traits only, and domain tests use trait mocks, never concrete provider fixtures.

## Rust conventions

- Use concrete types and typed errors; do not replace known contracts with strings or dynamically typed containers.
- Prefer private items. When access is required, prefer `pub(super)` with explicit parent re-exports, then `pub(crate)` for demonstrated cross-tree consumers, and `pub` only for actual external consumers. Cross-crate consumers require `pub`; otherwise use the narrowest visibility. Audit every non-private item and `mod.rs` re-export; remove unused or test-only exports. Never widen production visibility for tests or add wildcard exports without approval.
- Treat unused code and warnings as errors rather than suppressing unfinished work.
- Keep normal imports at module level, grouped by owner. Import concrete types rather than repeating `crate::...`, `super::...`, or dependency paths in function bodies, signatures, and struct fields. Test-only imports belong inside the test module, never in production import blocks or top-level `#[cfg(test)] use` statements.
- Import a concern-specific text catalog with the local alias `labels`, for example `use crate::application::labels::settings as labels;`, and reference its text through `labels::...`, not `settings::...`.
- Keep comments minimal and durable. Document public APIs and error variants; give non-obvious functions, methods, and enum variants a concise description. Inline comments inside functions are reserved for unusually confusing logic. Function/method documentation has a soft cap of 5 lines and a hard cap of 15; longer explanations belong in durable docs.
- Use exact dependency versions in root `[workspace.dependencies]`; crate manifests inherit dependencies and workspace lints.
- Prefer long CLI flags in scripts and examples.
- Production SQL belongs in owner-local `queries/*.sql` assets, bound to named module-level constants with `include_str!`. Call sites use those constants. Test-only database setup and fixture SQL may be inline.
- Do not add tests for `pkg/hades/src/app.rs` domain composition or construction order. Domain actor tests belong with their owning domain.
- Prefer arrays over `Vec` for fixed-size data and stack allocation where practical. Use dynamic collections when the data actually requires them; do not hand-roll allocation machinery.
- UI appearance restrictions are configured in `clippy.toml` and denied in Cargo. Raw color construction, direct theme mutation, and font selection belong to their designated owners. Use narrow, reasoned lint expectations only at those boundaries; do not disable these lints across a view or crate. Folder/dependency conventions are enforced by privacy and scoped guidance, not AST-policy tests.
- Clippy also denies `format!` outside each crate's labels module, with narrowly documented exceptions for stable machine identities and the three Aves-generated domain response enums. This does not detect every bare display literal: the centralized-label rule is broader than the lint. Do not add AST/source-policy tests or a custom lint framework.

## Testing

- Backend-domain primary files carry no tests: `domain.rs`, `handle.rs`, and `messages.rs` hold none, and `types.rs` tests are rare. Collect a domain's primary-file tests — actor, domain, messages, types, handle, handler — in that domain's `actor/tests.rs`, mounted privately by `#[cfg(test)] mod tests;` at the bottom of `actor.rs`.
- `actor/tests.rs` is the target convention. The file name and the `#[cfg(test)]` mount must agree; a renamed test file whose mount still names the old module does not compile.
- The mounted module name gives the per-domain test path: `<domain>::actor::tests`.
- Non-primary implementation files may keep their own focused unit tests inline, and frontend/UI tests may stay inside the source file they test.
- Construct the domain actor directly, using a temporary configuration directory where the actor takes one. Do not boot a bus or runtime harness, and keep test-only access at `pub(super)` or below.
- Investigate a failing test or a mock obstacle before changing anything, and prefer a production-side seam over a test edit. Unchanged relocation is allowed.

## Native frontend

- For Impeccable browser studies, serve mocks locally for the user to review in their own browser. **Do not install agent-browser, Chrome, Playwright, Puppeteer, or another agent-side browser.** Use Bash for ordinary shell tooling; Node.js is authorized when scripting is needed. **Python is not allowed**, including ad hoc validation scripts. User browser review verifies mocks only, not native GPUI behavior.
- Use Impeccable's visual decision flow for design comparisons: serve/update its decision page and wait for the user's selection or steer through its listener. A standalone specimen or a chat question is not a substitute for that flow. Follow the active playbook; do not auto-select on the user's behalf.
- For Impeccable, `PRODUCT.md` records `web` because its engine has no native-desktop platform value. This is a tooling compatibility classification only: the inherited Yach application is native Rust/GPUI using GPUI Kit, not a web application. Apply web-specific guidance to browser mockups, not native source; native implementation follows the repository's GPUI rules.
- `pkg/zeus/src/app.rs` owns GPUI's main-thread event loop, window opening/activation, and desktop actions. Presentation stays in `application/` and feature UI peers; tray creation/callbacks live in `pkg/poseidon/src/desktop/tray.rs`.
- Terminal workspace: [architecture](docs/engineering/architecture/terminal-workspace.md) and [guide](docs/engineering/guides/terminal-workspace.md).
- Initialize Kit before opening windows and use one Kit Root per window. Retain the existing Tokio entry guard; backend work runs on that Tokio runtime, never GPUI's foreground executor.
- GUI and daemon share the event loop/tray; daemon has no initial window. Open activates an existing window or creates one, never another backend. Closing a non-last window leaves the app running; closing the last quits. No close-to-tray, hidden dummy windows, or restart loops.
- Tray Quit and the shared shutdown notification request GPUI quit, followed by the common backend/bridge cleanup in `application.rs`. Do not install another signal listener.
- Notification preference writes run outside the desktop-action select loop, serialized with one write in flight and a coalesced desired value. Failures restore the persisted checkbox state.
- User-facing text comes from `application/labels/`; appearance comes from `application/theme/`. Explicit pixels are appropriate for native window geometry. Report live desktop checks separately from compilation/tests.

## Size and simplicity

- Production files, excluding tests: soft cap 1,200 lines, hard cap 1,500.
- Functions and methods: soft cap 100 lines, hard cap 250. Below a cap is not proof that code is simple; review every chunk over 30 lines for a clearer, smaller implementation.
- Before implementing or refactoring functionality, explicitly check the APIs of existing imported crates and existing project helpers. Reuse them instead of rebuilding their behavior or adding parallel utilities.
- Organize structs, impl methods, and standalone functions by runtime flow; lifecycle code follows `new` → `start` → `stop`/`shutdown` when those operations exist.

## Behavior-preserving refactors

- Audit the target file by file, including imports, types, methods, functions, and exports. Record file, current line range, symbol/block, and intended change as you inspect each chunk; cover all nonblank source, not only large functions. Write the audit down as you inspect it and keep it continuous rather than reconstructing it at the end.
- Preserve every existing behavior and contract. Keep feature changes, speculative abstractions, and unrelated cleanup outside the refactor.
- Do not change tests or fixtures to make a refactor pass. Unchanged tests may move to their correct owner. Test-only access must never require more than `pub(super)`.
- New production files require explicit approval of their purpose and placement. For large refactors, work in three reviewable passes: structural moves only, with no wiring, compilation, or inspection mixed in; then per-file wiring and simplification; then a final per-file visibility, import, and export audit.
- Recheck functions over 30 lines after structural changes. Prefer crate reuse and genuinely shared project logic over manual infrastructure or redundant helpers.
- Review the complete export surface last and verify that all retained exports have real consumers. Run the agreed validation against the unchanged tests; report behavior gaps instead of weakening assertions.

## Required context

- Code changes: [Code Quality](docs/engineering/standards/code-quality.md).
- Documentation changes: [Documentation](docs/engineering/standards/documentation.md).
- Test changes or review: [Tests](docs/engineering/standards/tests.md).
- Error boundaries: [Error Handling](docs/engineering/standards/error-handling.md).
- Secrets, untrusted input, or external execution: [Security](docs/engineering/standards/security.md).

Use language-server diagnostics for fast feedback. Build for tests, runtime verification, or artifacts. Report unavailable or incomplete diagnostics honestly; they are not successful validation.
