---
title: Assistant Reading Preferences
description: Separate assistant-reading settings for chat typography, scales, layout, and colorization without mutating the global application theme.
type: concept
updated: 2026-11-21
references:
  - pkg/zeus/src/settings.rs
  - pkg/zeus/src/application/theme/fonts.rs
  - pkg/zeus/src/chat/reading.rs
  - pkg/zeus/src/chat/transcript.rs
  - pkg/zeus/src/chat/fullscreen.rs
---

Assistant-content rendering preferences live in a separate Config section (`assistant_reading`, `ASSISTANT_READING_SECTION` in `pkg/zeus/src/settings.rs`) from the global Appearance settings. They style **only** assistant turns in the chat transcript and never mutate Kit's global `Theme`.

## Settings shape

```rust
pub(crate) struct AssistantReadingSettings {
    pub(crate) tool_calls: AssistantDisplayPreference, // Default | AlwaysShow | AlwaysHide
    pub(crate) thinking: AssistantDisplayPreference,   // Default | AlwaysShow | AlwaysHide
    pub(crate) colorization: AssistantColorization,    // Color | Mono
    pub(crate) typography: AssistantTypography,        // default|readable|geist|warm|technical
    pub(crate) text_scale: f32,        // default 1.0
    pub(crate) table_scale: f32,       // default 1.0
    pub(crate) header_scale: f32,      // default 1.0
    pub(crate) content_width: f32,     // default 1.0 (relative)
    pub(crate) line_height: f32,       // default 1.5
    pub(crate) alignment: AssistantTextAlignment,   // Left | Justified
    pub(crate) line_breaks: AssistantLineBreaks,    // Standard | Preserve
}
```

The default `typography` is `AssistantTypography::Readable`, which resolves to the `readable` pairing (Lora / Nunito / Source Code Pro). DESIGN.md records Lora + Nunito + Source Code Pro as the user-selected new default; the typed `AssistantTypography::Readable` variant already carries it, so no runtime default migration is required.

## Display preferences

Tool calls and thinking each have a tri-state `AssistantDisplayPreference`: `Default` (a streaming turn shows them; finished turns open per turn), `AlwaysShow`, or `AlwaysHide`. `AlwaysHide` keeps them closed even on the streaming turn, but the turn's wrench or brain button still lets the reader peek (`transcript.rs` `display_visible` and `display_toggle_disabled`). Only `AlwaysShow`, or a streaming turn under `Default`, disables those buttons.

Working feedback is separate from thought text. The turn header's Working chip (`transcript.rs`, `status_chip` with `Tone::Active`) shows while a streaming turn is active and uses Kit's `Spinner`. It does not depend on the thinking setting. `chat/` has no custom reduced-motion or static fallback; do not document one. `reading.rs` (`DisplayField`) renders these as segmented controls.

## Five stable pairings

Defined in `application/theme/fonts.rs::PAIRINGS`:

| id | heading | reading | interface | code |
|---|---|---|---|---|
| `default` | Literata | Geist | Geist | Geist Mono |
| `readable` | Lora | Nunito | Nunito | Source Code Pro |
| `geist` | Geist | Geist | Geist | Geist Mono |
| `warm` | Merriweather | Roboto | Roboto | Source Code Pro |
| `technical` | Prompt | Source Serif 4 | Prompt | Fira Code |

Each pairing is looked up by its stable, non-translated `id`. `AssistantTypography::from_pairing_id` is the inverse mapping.

## Per-view application

Assistant turns wrap the Kit `TextView` in `TypographyPairing::assistant_content(view, settings)` (`theme/fonts.rs::AssistantContentView`). The render applies:

- `font_family = pairing.reading_family`
- `text_size(rems(settings.text_scale))`, `line_height(relative(settings.line_height))`, `max_w(relative(settings.content_width))`
- Heading hierarchy scaled by `text_scale * header_scale * assistant_heading_scale(level)`
- Code blocks use `pairing.code_family`; table heads use `pairing.heading_family`; table cells use `pairing.reading_family`
- Inline code uses Kit 0.8.1's `.with_inline_code_style(StyleRefinement::default().font_family(pairing.code_family))` — inline code family follows the pairing without changing the global `Theme::mono_font_family`
- Mono colorization replaces `muted_foreground`, `link`, `table_head_foreground`, and inline-code color with `theme.foreground`; Color uses the semantic tokens

The watch `ConfigWatches.assistant_reading` is observed by `chat/page.rs` and pushed into `ChatPage.surface.assistant_reading`; transcript rendering in `chat/transcript.rs::style_assistant_view` routes through `TypographyPairing::assistant_content` only for assistant turns.

## Unimplemented controls

Two saved fields have no rendering effect and the user has explicitly deferred implementing them (declined GPUI Kit dependency changes):

- **Justified alignment.** `AssistantTextAlignment::Justified` saves and the UI button selects it, but `fonts.rs`'s render arm is `AssistantTextAlignment::Justified => view` — a no-op, because the pinned GPUI text-layout API exposes no justification alignment. Renders as left-aligned.
- **Preserve line breaks.** `AssistantLineBreaks::Preserve` saves, but nothing in `assistant_text_view_style` or the transcript render path consumes `settings.line_breaks`. Standard and Preserve render identically.

Do not document these controls as working. Do not file new fix requests for them unless the user reopens scope.

## View location

`chat/reading.rs::AssistantReadingView` owns the retained controls: typography select, Color/Mono toggle, five scale inputs, Left/Justified toggle, Standard/Preserve toggle, and the save status. Saves go through `save_assistant_reading_settings` on Tokio; failures restore the persisted snapshot and surface a retry button.

## Related

- [Appearance runtime](../architecture/appearance-runtime.md) — global Appearance (theme + interface/code font family) is the sibling Config watch.
- Typography labels come from `application/labels/settings` (see [Label rules](../../../pkg/zeus/src/application/labels/AGENTS.md)).
