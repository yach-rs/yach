# Chat transcript — refinement to the shipped comp

**Status:** in design (01.designing). Comps proposed; not reviewed by the user yet. Not implemented.

Brings the live chat transcript (`pkg/src/chat_ui/`) back in line with the shipped chat comps (`03.shipped/product/2026-10-29-dashboard-fixed-values/main-refined.png`, `tools-thinking.png`). It also adds a rule that separates errors that happen **in chat** from errors that happen **on the session**.

Anchors: `main-refined.png`, `tools-thinking.png`; `conversation-menu.png` for the Session details popover. The header follows the chat-header round: no Phase pill.

## Frames

| File | Shows |
|---|---|
| `01-transcript.png` | Ordinary conversation: speaker lines, user bubble, icon actions, wrapping |
| `02-tool-row.png` | A tool call as one tool row inside the assistant turn |
| `03-in-chat-errors.png` | Failed turn, failed tool, stopped turn |
| `04-session-warnings.png` | Provider warnings in the header and Session details |
| `05-disconnected-dividers.png` | Disconnected session, kept draft, continuity dividers |
| `06-reading-settings.png` | Assistant reading preferences as a popover from the book icon |
| `07-colorized-markdown.png` | Assistant Markdown in the Color reading mode |

## Rules the comps encode

### Transcript layout

- **Prose wraps** inside the column. No line runs past the right edge (today's render clips).
- **One speaker line per turn:** name (medium weight), time (muted), then status glyph + word when the turn has one (`✓ Completed`, `✕ Failed`). No standalone "Assistant", "Complete" or status rows.
- Speakers are **"You"** and the agent's display name (e.g. "Sonya"), never "Assistant".
- **User messages** sit in a tinted box (floating tone, 4px corners). Assistant prose sits on the canvas.
- **Message actions** are one quiet right-aligned cluster of small icon buttons on the speaker line: tool calls (wrench), thinking (brain), copy as Markdown (copy). They replace the three text buttons stacked above every message today. Each has an accessible name; the toggle state shows through the icon's slashed/unslashed form, as in the comp.
- Turns are spaced on the 28px section rhythm.

### Tool calls

- A tool call is **one tool row** in the turn (icon, label, code-face argument, status glyph + word, `Details`). Today's loose `websearch | Expand tool details | completed` buttons go away.
- `Details` opens the Tool details rail; inline expansion follows `tools-thinking.png`.

### Errors in chat — belong to a turn

| Source (`view_model.rs`) | Presentation |
|---|---|
| `TurnLifecycle::Failed(reason)` (incl. refusal) | `✕ Failed` in red on the speaker line; inline error block (inset, 1px red left edge) with the reason in plain words and **Retry this message** |
| `DispatchProjection::ResponseError(message)` | Same inline error block, under the turn it answers |
| Tool part failed | Tool row shows `✕ Failed`; detail lives in the rail |
| `TurnLifecycle::Stopped(reason)` | Muted record line under the turn: stop glyph + "Stopped by you · time" (or the stop reason). A record, so no hue |

### Errors on the session — never in the transcript

The provider or connection, not the conversation, owns these. They leave the transcript entirely.

| Source | Presentation |
|---|---|
| `DispatchProjection::Unknown { method }` (e.g. `usage_update`) | Orange triangle beside the activity status; Session details → Problems: "Provider sent updates Yach doesn't read", method in code face, count and last time |
| `DispatchProjection::Malformed { method }` | Same place: "Provider sent a message Yach couldn't parse" |
| `SessionFailed` / connection lost | Status becomes dashed-outline **Disconnected** + **Reconnect**; Model control dims; the composer keeps the draft ("Your draft is kept."); unsent messages show "Not sent — waiting for the connection". No red: a lost connection is unavailable, not failed |

Session details (from the triangle or `⋯`) lists Problems first, then Connection, Yach tools, Harness, Session, Workspace in a key/value list. Problems are grouped by kind and counted, not listed per event. Healthy sessions show no triangle.

### Reading settings

Follows the shipped `reading.png`. Today's render departs from it.

- **Floating popover** anchored under the book icon and right-aligned to it, overlaying the transcript. It never sits in the page flow (today it renders inline at top left and pushes the conversation down). The book icon shows pressed while the popover is open; Escape or an outside click closes it and returns focus to the icon.
- Title **"Reading settings"**, subtitle "Assistant rendering only". This replaces "Assistant reading preferences" plus a second sentence that said the same thing.
- **Typography:** a full-width select ("Default · Lora/Nunito"), with the hint "Five approved sets." The value is never truncated.
- **Colorization, Text alignment, Line breaks:** each is one two-segment control with the selected segment filled with the selection colour. These replace today's pairs of separate outlined buttons, whose selected state is barely visible.
- **Text size, Table text, Header text, Content width, Line height:** sliders with the value at the right in tabular figures. These replace today's number fields with a separate `%`.
- Footnote: "Applies to assistant rendering only."

### Colorized Markdown

With the reading setting **Color** on, assistant Markdown uses the Tokyo Night Markdown palette (the user's terminal example is the reference):

| Element | Treatment |
|---|---|
| Body prose | foreground `#c0caf5` |
| Bold | orange `#ff9e64`, bold |
| List markers | orange `#ff9e64` |
| Inline code, paths | green `#9ece6a`, code face, no box |
| Links | cyan `#7dcfff`, underlined |
| Headings | blue `#7aa2f7`, heading face |
| Blockquote | muted `#565f89` left bar, muted text |
| Code blocks | inset surface, 1px edge, language label, Tokyo Night syntax colours |

**Mono** removes every Markdown hue and keeps only weight, face and underline. These colours style content inside assistant prose only. They never appear on status, chrome or user messages, so the semantic palette (green = passed, orange = warning) keeps its meaning everywhere else. Colours come from the theme's syntax roles, never from hard-coded values in views.

### Continuity dividers

`BoundaryReason` items render as a thin full-width rule with one centred muted line:

| Source | Line |
|---|---|
| `HistoryTruncated` | "Earlier messages not loaded · Load more" |
| `ProjectionLimit` | "Earlier messages not loaded · Load more" |
| `Reconnected` | "Reconnected at {time}" |
| `PersistedLiveOverlapUnknown` | "· some messages may repeat" appended to the reconnect divider; replaces "Saved and live transcript overlap is unknown." |

## Known imperfections

- Generated comps; pixel values come from DESIGN.md, not the images.
- `03`: the stop glyph renders as a checkbox outline rather than a stop square, and the user text has a stray comma ("write me, a long history").
- `04`, `05`: Sonya's answer prose was invented by the image model and is off-product in places (`05` calls Yach a "coding harness" that "plans, runs, and verifies"). It is filler, not approved copy.
- `06`: the transcript column is drawn narrower than usual. The popover overlays the transcript and does not change its width.
- `07`: the Sonya speaker line is drawn as a boxed row with a sparkle icon. It must be the plain speaker line from `01`. Inline code also shows stray backticks, which must not render.
- Copy for failure reasons is illustrative; real text comes from the provider's reason, mapped through `application_ui/labels/chat.rs`.

## Open questions

- Does `Load more` exist for history truncation, or is the divider informational only?
- Does **Retry this message** resend the same text as a new turn, or restore it into the composer?
