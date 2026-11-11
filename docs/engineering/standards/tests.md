---
title: Testing Standards
description: Behavioral test ownership, isolated fixtures, private access, typed failure coverage, and runtime verification across application boundaries.
type: standard
updated: 2026-11-03
references:
  - AGENTS.md
  - pkg/src/delivery_ui/flyover.rs
  - pkg/src/application_ui/shell/view.rs
  - pkg/src/chat_ui/fullscreen.rs
---

## Scope and coverage

- Test application-owned behavior, not third-party internals or generated framework implementation. Distinguish inherited coverage from implemented Yach coding behavior.
- Prefer direct tests of state and pure logic with small isolated dependencies. Do not import sibling-application catalogs or runtimes as fixtures.
- Keep Rust unit tests in private `#[cfg(test)]` modules near the owning source. Never widen production visibility for tests.
- Backend-domain primary files carry no tests: `domain.rs`, `handle.rs`, and `messages.rs` hold none, and `types.rs` tests are rare. A domain's primary-file tests — actor, domain, messages, types, handle, handler — are collected in that domain's `actor/tests.rs`, mounted privately by `#[cfg(test)] mod tests;` at the bottom of `actor.rs`. Non-primary implementation files may keep focused unit tests inline; frontend/UI tests may stay inside the source file they test.
- `actor/tests.rs` is the target convention. The file name and the `#[cfg(test)]` mount in `actor.rs` must agree; a renamed test file whose mount still names the old module does not compile. A per-domain selector follows the mounted module name, so a domain mounting `mod tests;` is selected by `cargo test <domain>::actor::tests`. Moving a test to its correct owner without changing its content, fixtures, or assertions is allowed.
- Exercise private actor methods directly, following the owning domain's rules. Do not boot a bus or runtime harness.
- Do not assume a TypeScript runner, bus integration harness, or working workspace exists. Establish tooling before documenting it as available.
- Cover happy paths, reachable typed failures, important lifecycle transitions, and parser edge cases.
- Assert observable behavior through the owning contract. Do not reimplement production logic inside an assertion.
- Test serialization round trips for wire-crossing contracts.
- Add regression tests with bug fixes; report any inability to execute them.
- Boundary-spanning changes need actual integration/runtime evidence, not only compilation or unit tests.

## Fixtures

- Use descriptive snake_case Rust test names, arrange/act/assert structure, and one behavior per test.
- Keep tests deterministic and order-independent. Use temporary directories, not user data or sibling-application storage.
- Keep temporary-directory owners alive for the full lifetime of resources using their paths.
- Use the owning application's migrations for its production database schema; do not copy production schemas into fixtures.
- Test-only database setup and fixture SQL may be inline under the [root SQL rules](../../../AGENTS.md).
- Avoid process-global environment mutation; where unavoidable, serialize access and restore prior values.
- Keep network, OS credential stores, and real provider access out of ordinary unit tests.

## Test construction

- **Assert independent literal expected cases, do not echo the production predicate.** A regression test that restates the function under test in the assertion verifies nothing new. Pin the expected value as a literal or a separately-constructed fixture so a bug in production cannot silently pass by being reproduced in the test. Source: `pkg/src/delivery_ui/flyover.rs:1117-1122` (review fixture asserts literal `(20, 8, 11, 1)` counts, not `counts == production_function(...)`).
- **Concrete test-only types stay in the private `#[cfg(test)]` module.** Import helper structs, fixtures, or test harness types inside the test module, not at the production module level. Do not widen production visibility (`pub(crate)` or beyond) merely to serve a test; prefer direct construction of the actor under test through its documented seam.
- **No AST / source-policy tests or custom lint framework.** Do not add tests that parse Rust source to enforce stylistic or architectural rules — those belong in Clippy configuration and narrow, documented `#[expect]` boundaries at their owning module. A custom lint framework is explicitly rejected. Source: root `AGENTS.md` Clippy rules, `application_ui/AGENTS.md`.

## Native test APIs worth knowing

- **`visual.simulate_event(gpui::ScrollEvent { ... })` is supported in unit tests** even though the QA CLI has no scroll-wheel target. Use it to regression-test scroll containers (middle viewport content moves, pinned sections stay) on `TestAppContext` visual handles. Source: `pkg/src/delivery_ui/flyover.rs:945-977`.
- **`window.simulate_next_frame(cx)` is required for `on_next_frame` callbacks.** Test executors do not deliver `on_next_frame` during `run_until_parked`. Any view that defers focus or deferred work to `on_next_frame` must see an explicit `simulate_next_frame` before asserting its effect. Source: `pkg/src/application_ui/shell/view.rs:624-630`, `pkg/src/chat_ui/fullscreen.rs:534, 691-698`.
- **`debug_bounds("name")` queries the `.debug_selector(|| ...)` string, not any element `id`.** Duplicate selectors resolve to the LAST painted element; give each hit-tested instance a unique selector (for example, per-ticket grip `delivery-reorder-grip-<slug>` in `pkg/src/delivery_ui/dashboard.rs:33-43`) before asserting its bounds.

## Execution status

Use the commands in [layout and commands](../../../AGENTS.md#layout-and-commands). Database unit tests use temporary directories and single-process database coordination without booting the runtime or accessing an OS keyring. Record exact checks performed and blocked coverage; these tests do not prove full runtime startup.
