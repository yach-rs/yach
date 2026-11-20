# UI — Shared Presentation

Owns the shared shell, its overlay surfaces, appearance, reusable components, and the application text catalog. Peer feature modules: `dashboard_ui/` owns the dashboard; `chat_ui/` owns the Chat page. The peer `config_ui/` owns user-facing settings and configuration screens. Do not create placeholder pages to populate the layout.

## Ownership

**1002 approved target, not yet implemented:** the shell gains Project and Ticket workspaces. `delivery_ui/` becomes `dashboard_ui/` over real tickets; ticket full pages and the flyover move to `tickets_ui/`, while `canvas_ui/` renders agent-written Rhai layouts using themed Yach blocks. The overlay manager still retains and coordinates the flyover. Commands gain project/ticket context; retain workspace scopes for Back to project, available from Ticket and navigating to its Project workspace. Scripts invoke registered commands only, never a separate script-action registry. Existing owner descriptions below describe current code until implementation moves it.

- `shell/`, `overlays/`, `theme/`, `components/`, `labels/`, and `adapters/` are peer directories that each own one concern. Keep the native event loop in `frontend.rs`, tray infrastructure in `application_runtime/`, and backend communication in `bridges/`.
- `shell/view.rs` holds `YachUserInterface`, which composes the retained workspace view with one retained overlay owner, `overlays/manager.rs`. The view creates `workspace_focus_handle` before constructing the manager so the manager's first-launch `open_initial` can capture its weak return handle through the existing focus-return machinery — there is no second focus system. `shell/presentation.rs` composes the workspace view, `shell/workspace.rs` holds the workspace enum (Delivery and Chat variants), and `shell/services.rs` owns cloneable prepared UI inputs (including live configuration watches and the shared serialized shell-state writer) plus the settings-surface factory. `shell/mod.rs` holds module declarations and explicit re-exports only. `frontend.rs` uses only `YachUserInterface` and `UserInterfaceInputs` for the UI boundary; initialization remains before window creation and native lifecycle/tray ownership stays in the frontend.
- `overlays/manager.rs` owns the retained overlay entities, their event subscriptions, transition timing, focus handling, and the overlay lifecycle events the shell consumes. `overlays/mod.rs` holds declarations and explicit re-exports only. Five overlays are retained: ApplicationSettings, CommandPalette, KeyboardShortcuts, TopbarMenu, and TicketFlyover.
- `overlays/coordinator.rs` holds the pure five-overlay lifecycle state policy — selection, transition phase, generation, and focus-return state. It stores no surface entity and owns no serialized shell-state writing; that writer still lives in the file as legacy organization.
- Overlay modules implement `Render` for their own presentation. Shared behavior behind an overlay belongs in `adapters/` — palette results, menu projection, effective keybindings — not in the overlay view.
- `overlays/application_settings.rs` and `overlays/keyboard_shortcuts.rs` retain the Settings and Keyboard Shortcuts surfaces, own their focus, and register the commands that open them. The substantive views live in `config_ui`.
- `commands/mod.rs` owns the command contract — stable identity, label, scope, default shortcut, and menu placement — together with the action and execution entry points; each feature owner registers its own command. `adapters/keyboard.rs` derives the effective bindings from those registrations. Do not move command or binding contracts into `overlays/`.
- `theme/` owns appearance defaults and changes; load [theme rules](theme/AGENTS.md).
- `components/` owns the shared Kit import surface and genuinely repeated presentation; load [component rules](components/AGENTS.md).
- The peer `config_ui/` owns every user-facing preference/configuration screen; load [settings rules](../config_ui/AGENTS.md). There is no separate config page hierarchy.
- Peer feature UI modules: `dashboard_ui/` (project-led dashboard over Ticket and Project reads) `chat_ui/` (phase-independent Chat interface), and `reports_ui/` (read-only Reports; [concept](../../../docs/engineering/concepts/reports.md)). Their `AGENTS.md` files are local authority; integration remains in the shell.
- `labels/` owns all application-authored display text and formatting, including text consumed by CLI, errors, and feature pages; load [label rules](labels/AGENTS.md). Do not create inline or feature-local label catalogs.
- Keep feature-specific dialogs and supporting views beside their feature page. Shared UI must not import a feature's private implementation.

## Application chrome

- `framed_workspace_view` in `shell/presentation.rs` wraps finished workspace pages in 24px chrome: a top strip, left and right strips, and the status bar at the bottom. Non-Terminal pages receive a further 24px inset inside that chrome, for 48px total from the inner window edge. Unframed full-page surfaces use the same total gutter; page bodies must not add another outer inset. The launch splash and first-touch screens are unframed.
- The Settings and Keyboard Shortcuts overlays hide the workspace view, so the frame is not drawn while they are open.
- The top and side strips carry no controls and no drag handling. Native window decorations are not changed.
- Terminal chrome: `show_status_bar`, `allow_menu_flyover` and `allow_my_day_flyover` gate the frame only while the Terminal workspace is shown. See the Terminal architecture doc.
- The status bar (`shell/status_bar.rs`, labels in `labels/status_bar.rs`) reads durable facts only: ticket views, machine status, enclave root state, sessions and subagents, and Sonya sessions. The shared Discuss bridge is a change signal, never a fact source. It counts Machine-project tickets only. A failed read shows that group's unavailable label; the bar never disappears.
- Status refresh is coalesced: one read in flight. A change arriving during a read sets one dirty flag, and one re-read runs after the completed read is published.
- Shell test mocks must answer every startup domain read the shell issues, including the status bar's reads. An unanswered read stalls or fails the test for the wrong reason.

## GPUI conventions

- Initialize GPUI Kit once before opening windows. Each native window has one Kit Root; pages do not create additional roots. Use Kit's overlay/focus infrastructure for dialogs and menus.
- Show one application-level overlay at a time. `overlays/manager.rs` owns the retained surfaces and drives their lifecycle; `overlays/coordinator.rs` holds the policy state it applies. The shell renders the retained workspace with the manager over it.
- Use `Render`/`Entity` for retained view state and keep entities, subscriptions, and recurring tasks on their owner. Never create them unconditionally during render.
- UI mutation and appearance application stay on GPUI's foreground executor. Backend/service work runs on the existing Tokio runtime; no additional runtime or frontend RPC layer.
- Use semantic theme colors and current theme values, not cached resolved appearance or literal color/font selections.
- Use relative sizing where UI should follow typography. Window bounds, raster data, and measured geometry may use explicit pixels; not every dimension needs a theme token.
- Retain UI labels as `SharedString` where appropriate. Do not change backend wire/domain types to GPUI types merely for display.
- When substantive navigation exists, use typed page selection and narrow feature exports, not string routes or a custom page framework.

## Enforcement

`clippy.toml` restricts concrete appearance APIs. Exceptions belong only at the owning theme/content-renderer boundary, with a local reason. Do not add AST/source-policy tests or a custom lint framework. Ordinary behavioral tests remain appropriate; they do not establish visual correctness by compilation alone.

Follow [root rules](../../../AGENTS.md) and [test standards](../../../docs/engineering/standards/tests.md).
