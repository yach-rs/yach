---
title: Configuration UI
description: Ownership of the retained Settings and Keyboard Shortcuts views, their configuration areas, and typed preference persistence.
type: architecture
updated: 2026-10-31
references:
  - pkg/zeus/src/config/settings/overlay.rs
  - pkg/zeus/src/config/settings/types.rs
  - pkg/zeus/src/config/settings/desktop.rs
  - pkg/zeus/src/config/settings/flow.rs
  - pkg/zeus/src/config/settings/knowledge.rs
  - pkg/zeus/src/config/settings/discuss.rs
  - pkg/zeus/src/config/settings/accounts/area.rs
  - pkg/zeus/src/config/settings/appearance.rs
  - pkg/zeus/src/config/edit.rs
  - pkg/zeus/src/config/shortcuts/overlay.rs
  - pkg/zeus/src/config/shortcuts/editor.rs
  - pkg/zeus/src/application/shell/services.rs
  - pkg/zeus/src/application/overlays/manager.rs
  - pkg/zeus/src/settings.rs
---

This describes the inherited settings implementation. `config/` owns the `ApplicationSettings` sheet and the `KeyboardShortcuts` editor as retained views. The shell's `OverlayManager` retains **wrapper structs** (`ApplicationSettingsOverlay`, `KeyboardShortcutsOverlay`) holding `Option<Entity<_>>`; these are plain Rust structs, not GPUI entities.

## Settings areas — six, not three

`ApplicationSettings` mounts **six areas** in a fixed render order that differs from their stable array-index positions:

| Area | `Area::index()` | `ORDER` position |
|---|---|---|
| Flow | 1 | 0 |
| Desktop | 0 | 1 |
| Knowledge | 3 | 2 |
| Discuss | 4 | 3 |
| Accounts | 5 | 4 |
| Appearance | 2 | 5 |

The render loop walks `ORDER` and pulls `self.areas[area.index()]`. **Do not assume `ORDER[i].index() == i`** — the array-index mapping and the visual-order mapping are independent. Each area is a `AreaView` (alias for `AnyView`); the sheet stores them in a `[AnyView; 6]` keyed by `Area::index()`.

## Surface factory

`UserInterfaceSurfaces` (shell/services.rs) is how the shell asks `config` to build surfaces:

```rust
pub(crate) trait UserInterfaceSurfaces {
    fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks;
    fn settings(&self, cx: &mut App, close: SettingsSurfaceClose) -> Entity<ApplicationSettings>;
    fn shortcuts(&self, close: SettingsSurfaceClose, window: &mut Window, cx: &mut App) -> Entity<KeyboardShortcuts>;
}
```

`LiveSettingsSurfaceFactory` holds `Arc<YachBackend>`, `DiscussBridge`, `Handle`, and the `appearance` watch receiver. It constructs all six area views via `build_application_settings(cx, inputs: SettingsInputs)`.

## Build signature

```rust
pub(crate) struct SettingsInputs {
    pub(crate) runtime: Handle,
    pub(crate) application: Arc<YachBackend>,
    pub(crate) notifications: watch::Receiver<bool>,
    pub(crate) appearance: watch::Receiver<AppearanceSettings>,
    pub(crate) config_dir: PathBuf,
    pub(crate) broadcasts: broadcast::Receiver<BroadcastMessage>,
    pub(crate) credential_owner: Arc<CredentialOwner>,
    pub(crate) credential_service: MessagingRuntimeService,
    pub(crate) credential_supply: CredentialSupplyState,
    pub(crate) close: impl Fn(&mut Window, &mut App) + 'static,
}

pub(crate) fn build_application_settings(
    cx: &mut App,
    inputs: SettingsInputs,
) -> Entity<ApplicationSettings>
```

The builder derives the Config request context and notification writer from the inputs. The Discuss, Knowledge, and Accounts areas receive their respective runtime services; Appearance receives the `appearance` watch; Desktop receives the notification watch and writer.

## Knowledge and Discuss persistence

Knowledge and Discuss preference writes patch one field at a time via single-key JSON `Map` and `dispatch_save_config_section`. List fields (`excluded_paths`, `allowed_extensions`) encode per-row inputs to JSON arrays on blur; embedded delimiters are preserved through the encode/decode round trip. The root clear saves as `Value::Null`, not key removal.

## Accounts and credential drafts

Account records belong to Tyto. Account saves are explicit user actions (Save button), not implicit preference blurs. `details.save` always forwards `self.draft`; any secret-input change invalidates the draft. Blank fields do not suppress the draft token. Probe success is point-in-time, not ongoing health.

## Shortcuts editor

```rust
pub(crate) fn new(
    runtime: Handle,
    bus: BusRpcContext,
    close: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut Context<Self>,
) -> Self
```

The editor stores the close handler as `Rc<...>`, kicks off `load_overrides` on construction, and owns search/editor focus handles, recording state, and save state. Recording-escape is narrower: while a binding is being recorded, Escape cancels the recording only, it does **not** dismiss the page.

## Notification save path

The Desktop area's notification toggle invokes a writer closure built by `build_application_settings`. The closure calls `set_notifications(&app, enabled)`, which writes the `desktop` config section via `aves::config::dispatch_save_config_section`. On resolution, the view re-syncs its checkbox against the persisted value. The tray's notification watch is a **separate** `watch::Receiver<bool>` constructed in `application.rs`; it does **not** flow through `UserInterfaceInputs`.

## Inline failure presentation

Save failures are presented inline on the preference row: the persisted checkbox value is restored, a failure message is shown next to the control, and the user can retry. The surface does not silently swallow errors, and it does not escalate to a dialog.

## Overlay retention

`ApplicationSettingsOverlay` and `KeyboardShortcutsOverlay` are `#[derive(Default)]` wrapper structs holding `Option<Entity<_>>`. `surface(|| factory.build(...))` materializes the real view on first open and retains it across toggles. The close closure is a weak-entity callback to `OverlayManager::request_dismiss`. If the manager has been dropped, the weak upgrade fails silently and the close closure becomes a no-op.

## Failure handling

- Surface build panic: propagates through `cx.new`; no catch or rollback.
- Config write failure: inline on the control; tray checkbox reset to persisted value.
- Watch closed: surface frozen at last value; no further updates.
- Knowledge list encoding: per-row inputs encode to JSON on blur; not user-editable.
- Discuss provider save: full `AcpProvider` serde, then authoritative reread confirms saved value.
- Discuss stdio detection: untagged Stdio omits the type tag; current string-match detection fails on load — saved stdio edits do not round-trip.

For overlay transitions, see [Overlay Lifecycle](overlay-lifecycle.md). For the watch receivers feeding these surfaces, see [Native UI Lifecycle](native-ui-lifecycle.md).
