---
title: Assistant Reading Preferences
description: Separate assistant-reading settings for chat typography, scales, layout, and colorization without mutating the global application theme.
type: concept
updated: 2026-12-04
references:
  - pkg/zeus/src/settings.rs
  - pkg/uranus/src/chat.rs
  - pkg/uranus/src/chat_transcript.rs
  - pkg/zeus/src/application/theme/fonts.rs
  - pkg/zeus/src/chat/reading.rs
  - pkg/zeus/src/chat/transcript.rs
  - pkg/zeus/src/chat/transcript_turn.rs
  - pkg/zeus/src/components/markdown.rs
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

## Activity groups and visibility

Desktop (`transcript.rs`): tool calls and thoughts in one turn form activity groups, broken by prose. `display_visible` gives `Default` → streaming or toggled, `AlwaysShow` → always, `AlwaysHide` → only when toggled. A group is open when any member is visible (`group_expanded`). Its peek shows every member, including hidden ones. Subagent rows follow the subagent setting.

Mobile (`pkg/uranus/src/chat.rs`): thinking, tool calls and subagents each have a choice. `activity_default_open` opens a group when a member's choice is `AlwaysShow`, or `Default` while the turn streams. Saved turns stay closed under `Default`.

Mobile standalone subagents (`chat_transcript.rs`): a subagent utility event arriving during a streaming turn becomes a standalone tool row (`delegation: true, standalone: true`). It renders as its own segment, with no tool count and outside activity groups. A later tool report with the same capture id promotes it (`standalone` cleared), and it then joins the group as an ordinary member.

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

Assistant turns reach `TypographyPairing::assistant_content(view, settings)` (`application/theme/fonts.rs`) through the shared Markdown path: `chat/transcript_turn.rs::markdown` passes settings only for assistant turns, `chat/transcript.rs::markdown_view` calls `components/markdown.rs::styled_with_diagram_expansion`, and its `styled_source` applies the wrap to the Kit `TextView`. The render applies:

- `font_family = pairing.reading_family`
- `text_size(rems(settings.text_scale))`, `line_height(relative(settings.line_height))`, `max_w(relative(settings.content_width))`
- Heading hierarchy scaled by `text_scale * header_scale * assistant_heading_scale(level)`
- Code blocks use `pairing.code_family`; table heads use `pairing.heading_family`; table cells use `pairing.reading_family`
- Inline code uses Kit 0.8.1's `.with_inline_code_style(StyleRefinement::default().font_family(pairing.code_family))` — inline code family follows the pairing without changing the global `Theme::mono_font_family`
- Mono colorization replaces `muted_foreground`, `link`, `table_head_foreground`, and inline-code color with `theme.foreground`; Color uses the semantic tokens

The watch `ConfigWatches.assistant_reading` is observed by `chat/page.rs` and pushed into `ChatPage.surface.assistant_reading`. `styled_source` is the single wrap point; user turns receive no settings. (`style_assistant_view` no longer exists at 84690d0.)

## Line breaks and the unimplemented alignment

- **Line breaks.** `AssistantLineBreaks::Preserve` is applied to display copy only: `transcript_turn.rs::render_line_breaks` calls `preserve_line_breaks`, making soft breaks visible and leaving Markdown syntax intact. `Standard` renders the source unchanged.
- **Justified alignment is a no-op.** It saves and the button selects it, but `fonts.rs`'s arm is `AssistantTextAlignment::Justified => view`, and the pinned GPUI text layout has no justification. It renders left-aligned. Do not document it as working; file no fix request unless scope reopens.

## View location

`chat/reading.rs::AssistantReadingView` owns the retained controls: typography select, Color/Mono toggle, five scale inputs, Left/Justified toggle, Standard/Preserve toggle, and the save status. Saves go through `save_assistant_reading_settings` on Tokio; failures restore the persisted snapshot and surface a retry button.

## Related

- [Appearance runtime](../architecture/appearance-runtime.md) — global Appearance (theme + interface/code font family) is the sibling Config watch.
- Typography labels come from `application/labels/settings` (see [Label rules](../../../pkg/zeus/src/application/labels/AGENTS.md)).
