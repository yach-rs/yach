---
title: Appearance Runtime
description: How the appearance owner initializes GPUI Kit, registers fonts and themes, restores preferences, and watches for changes.
type: reference
updated: 2026-11-03
references:
  - pkg/src/application_ui/theme/mod.rs
  - pkg/src/application_ui/theme/apply.rs
  - pkg/src/application_ui/theme/fonts.rs
  - pkg/src/application_ui/theme/themes.rs
  - pkg/src/application_ui/shell/view.rs
  - pkg/src/application_runtime/config.rs
---

This documents inherited appearance behavior. See [Design context](../../../DESIGN.md) for the distinction between source-app choices and Yach design approval.

`application_ui/theme/` is the **sole** owner permitted to mutate Kit's global appearance. It initializes Kit, registers fonts and themes, applies the persisted choice at first window creation, and watches for further changes. No other module may call `Theme::update` or `Theme::change`; a `clippy.toml` deny plus narrow `#[expect(..., reason = "...")]` attributes at the theme-owner boundary enforce this.

## One-time init

`YachUserInterface::new` gates initialization on `!cx.has_global::<EffectiveBindingProvider>()`. The first window runs `theme_init(cx, inputs.appearance.clone())`; subsequent windows reuse the already-initialized globals. Daemon mode (`headless`) skips `show_window`, so no init runs unless a window is later opened via `DesktopAction::Open`.

`theme::init` (theme/apply.rs) runs in this exact order:

1. `fonts::register(cx)` — bundles 12 TTF files (Lora, Nunito, Merriweather, Roboto, Prompt Regular, Prompt SemiBold, Source Serif 4, Literata, Geist, Geist Mono, Source Code Pro, Fira Code) into `cx.text_system().add_fonts(...)`. Stores an `ActiveTypography` default global.
2. `gpui_kit::init(cx)` — initializes Kit's theme system.
3. `themes::register(cx)` — loads `pkg/themes/themes.json` into Kit's `ThemeRegistry`.
4. `Theme::change(ThemeMode::Dark, None, cx)` — sets the initial Kit theme mode to dark.
5. `fonts::apply(cx, &AppearanceSettings::default().selected_typography)` — applies the fresh-boot pairing (`"readable"` → Lora / Nunito / Source Code Pro, because `AppearanceSettings::default().selected_typography == "readable"`). The id is **derived** from the default struct, not hard-coded. Failure is a `tracing::warn!`; there is **no application-level fallback selection and no system-font path**, but Kit is already initialized at step 2 with Dark mode applied at step 4, so that initialized Kit state (including third-party Kit defaults) remains.
6. `apply_theme_and_typography(cx, &initial)` — applies whatever the persisted `AppearanceSettings` says. `themes::apply` runs before `fonts::apply` inside this helper, so a typography failure after a successful theme switch leaves the **new theme active with the boot font state**. A saved `selected_typography == "default"` still maps to `PAIRINGS[0]` (Literata / Geist / Geist Mono) — that id was never renamed and no migration runs. Each apply is independent; success of one does not guarantee success of the other.
7. Spawn a watcher over `appearance: watch::Receiver<AppearanceSettings>` that calls `apply_theme_and_typography` on each change.

## Typography — interface and mono Kit roles

`fonts::apply(cx, id) -> Result<&'static TypographyPairing, TypographyApplyError>`:

- Looks up the pairing in `PAIRINGS` (5 pairings: `default`, `readable`, `geist`, `warm`, `technical`).
- Computes `missing_families(pairing, &available_families(cx))`; returns `UnavailableFamilies` if any required family is missing.
- Short-circuits if the pairing is already active.
- Stores the pairing in the `ActiveTypography` global.
- Calls `Theme::update(cx, |theme| { theme.font_family = pairing.interface_family.into(); theme.mono_font_family = pairing.code_family.into(); })` — both the **interface** and **mono** roles are written into Kit. The mono role powers Kit-owned controls (for example, Kit's `with_inline_code_style` still falls back to it if a caller does not supply an explicit family), but assistant-content inline code sets its own family via `with_inline_code_style` and does not depend on the global mono role for correctness.

Heading and reading fonts are applied via the owner's render helper `theme::fonts::pairing_preview`, which calls `div().font_family(pairing.heading_family)` / `.font_family(pairing.reading_family)` directly. There is no Kit role for them; the settings area surfaces call this owner helper rather than choosing fonts themselves.

### Bundled font assets

`fonts::register(cx)` bundles **12** TTF files into `cx.text_system().add_fonts(...)` before Kit initialization: Lora, Nunito, Merriweather, Roboto, Prompt Regular, Prompt SemiBold, Source Serif 4, Literata, Geist, Geist Mono, Source Code Pro, Fira Code. The Source Code Pro and Geist Mono assets are variable-font files (`SourceCodePro-Variable.ttf`, `GeistMono-Variable.ttf`); the family name GPUI registers and that pairings reference is the metadata name — `"Source Code Pro"`, `"Geist Mono"` — not the file name. Pairings must use those exact strings; `available_families(cx)` is the authority for what GPUI actually sees. Redistribution notices live alongside the assets in `pkg/fonts/`.

## Theme application — not `Theme::change`

`themes::apply(cx, id) -> bool`:

- Looks up the `ThemeChoice` by stable id in `CATALOG`. The catalog has **10 themes**: `kit_dark` (default), `kit_light`, `tokyo_night`, `catppuccin_mocha`, `nord`, `dracula`, `gruvbox_dark`, `one_dark`, `github_light`, `solarized_light`.
- Resolves the corresponding Kit registry config by `registry_name`.
- Validates that `config.mode.is_dark()` matches the catalog entry's `is_dark` (rejects mismatches).
- Short-circuits if the requested theme is already the active one.
- Captures the current `theme.font_family`, then calls `Theme::update(cx, |theme| { theme.apply_config(&config); theme.font_family = interface_family; })`. The current font family is **preserved across theme switches** so a font change is not reverted by a theme change.

This uses `Theme::update`, not `Theme::change`. `Theme::change` is reserved for the one-time mode set inside `init`.

## Watch updates

When the user picks a new theme or typography in the Appearance area, `config_ui` writes to the `appearance` config section via the backend. The section's `on_change` callback pushes the new `AppearanceSettings` into the watch sender (registered in `config.rs::register_appearance_section`). The watcher spawned by `theme::init` wakes on the main thread via `cx.update` and re-applies.

## Assistant reading — a separate Config watch

Assistant-content preferences (`typography`, `colorization`, `alignment`, `line_breaks`, five scales) are **not** part of `AppearanceSettings`. They live in a separate `assistant_reading` Config section (`ASSISTANT_READING_SECTION` in `application_runtime/config.rs`) with its own watch `ConfigWatches.assistant_reading`, consumed by `chat_ui/page.rs` and applied per-view via `TypographyPairing::assistant_content`. That path never calls `Theme::update` and never changes Kit's global appearance. See [Assistant reading preferences](../concepts/assistant-reading-preferences.md).

## Failure handling

| Failure | Effect |
|---|---|
| `add_fonts` fails at startup | `tracing::error!`; fonts unavailable; pairings that need them will fail `apply` |
| Default pairing unavailable at boot | `tracing::warn!`; Kit state from step 4 (initialized Dark mode) remains. Saved-settings apply in step 6 is then attempted but success is conditional — the saved id may also fail to resolve or its families may be unavailable. No application fallback selection |
| Saved theme id unknown | `themes::apply` returns false, `tracing::warn!`; previous theme retained |
| Saved typography id unknown | `fonts::apply` returns `Err(UnknownPairing)`, `tracing::warn!`; previous pairing retained |
| Required family missing | `fonts::apply` returns `Err(UnavailableFamilies(...))`, `tracing::warn!` |
| Watch closed | async watcher exits; appearance frozen at last value |

None of these failures panic or crash the window. Because `themes::apply` and `fonts::apply` are independent, a failure on one side can leave the theme and typography out of sync (for example, a new theme active with the boot font pairing, or vice versa).

See [Native UI Lifecycle](native-ui-lifecycle.md) for when the first `theme_init` runs, [Configuration UI](configuration-ui.md) for the Appearance area that writes to the watch, [Assistant reading preferences](../concepts/assistant-reading-preferences.md) for the chat-only Config watch, and [Overlay Lifecycle](overlay-lifecycle.md) for the Settings overlay that hosts it.
