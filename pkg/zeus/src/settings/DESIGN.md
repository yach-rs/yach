# Settings Design

Approved direction as of 2026-10-27. This specifies the Settings view, not implemented native behavior. Global typography, colors, surface roles, controls, iconography, and accessibility requirements come from the [Yach design system](../../../../DESIGN.md). Implementation ownership is defined by [AGENTS.md](AGENTS.md).

## Entry, overlay, and return

- Open with ⌘+, on macOS and Ctrl+, on Linux/Windows. Until the shell is designed, do not add a menu entry or navigation button.
- Settings is a full-window overlay inside the current application window, covering the retained workspace. It is not a separate window or operating-system fullscreen.
- Open with the shortcut by sliding **down into view from above the window**. Escape or Close dismisses Settings by sliding **up out of view**, revealing the preserved workspace. This latest approved direction supersedes the earlier slide-up entrance shown in prototypes. Timing remains to be tuned and native support verified; the prototype's 220ms is not a finalized global motion token. Reduced motion removes both slides. This is a Settings-specific exception to the global no-automatic-page-entrance rule.
- Escape dismisses Settings and restores the exact underlying screen, preserving its state and prior focus. Keep the workspace mounted rather than reconstructing it on dismissal.
- Underlying workspace controls must not receive input while Settings is open. Nested menus or dialogs consume Escape first; otherwise Escape returns to the workspace.
- Provide the page-local Close action beside the title as modeled; it dismisses Settings with the same upward exit and workspace/focus restoration as Escape. This is not a global top bar.

## Layout and navigation

- One quiet sheet with vertically stacked sections, not a tiled dashboard, sidebar, context-management view, or multi-column account layout.
- Keep Accounts and Appearance distinct. Within Accounts, group by Email, Feeds, and Chat.
- **Compact overview is selected:** account-type sections start collapsed, with counts and attention summaries visible. Sections expand independently, allowing multiple open at once.
- Compact page-local jump links target Email, Feeds, Chat, and Appearance. Jumping to a collapsed account type opens it before scrolling. Appearance remains outside account disclosures.
- Use expandable connection rows inside each account-type section, with type-appropriate details. Keep add actions local to their type and preserve alignment between rows and expanded details.
- Feeds represent individual RSS subscriptions, not a connected RSS-reader service. Email has reading and sending concerns; do not force every connection type into one universal configuration table.
- Context grouping, shared/exclusive membership, and workspace scoping were explored but not adopted. They are not prerequisites for this design.
- Apply the global Comfortable spacing baseline here as a sheet up to 1000px wide including 48px internal padding, 28px between sections, 66px account rows, 80px preference rows, and 24px between side-by-side fields. These row measurements are Settings-specific baselines, not universal list heights. Allow growth for smaller windows and native text scaling.

## Account states — Overview and recovery

- Email reading and sending can be enabled independently. Default to both; allow reading-only or sending-only setup and show their connection states separately.
- A shared introductory note explains that connections are optional on first use. Once populated, that region surfaces actionable connection problems instead of generic setup guidance.
- Keep account-type sections compact and initially collapsed, with counts and attention summaries visible. Add actions remain inside their type's expanded section.
- An overview recovery action opens the relevant account-type section and connection details. Email can need sending authentication while reading remains connected; describe the affected capability rather than implying the entire account is unavailable.
- Empty types use concise explanatory text and a local add action. Do not add decorative empty-state artwork.

## Add email — combined setup flow

- Use the three explored entry treatments as consecutive steps: **provider selection → address/account identity and capability choices → detailed connection settings**.
- This combined sequence is user-approved.
- Carry prior entries into the detailed form, including account name, address, and independent reading/sending choices. Populate provider settings when known; leave unknown settings editable rather than pretending discovery succeeded.
- Back preserves entries and user-edited server settings. Show only settings relevant to enabled capabilities.
- Named-provider choices and presets in the prototype illustrate the flow, not implemented sign-in, validated provider support, or automatic discovery. Browser/OAuth sign-in presentation remains design work.

## Email sign-in and results

- **Shared sign-in with inline results is selected:** keep sign-in fields and separate reading/sending results together. Correct and retry in place rather than replacing the form with a results screen.
- Show checking, connected, sign-in-required, and server-unavailable states per capability. Preserve a successful reading connection while retrying sending only.
- Allow completion with reading only when reading succeeds and sending needs attention; keep the unresolved sending state explicit in account details.
- The selected generic-provider password study does not establish OAuth behavior or require named providers to accept passwords. Native credential handling is separate engineering work.

## Existing account management

- **Summary, then edit is selected:** show read-only account and connection details by default. An explicit edit action opens fields in place, with Save changes and Cancel edits.
- Keep reading/sending health and reconnect actions separate from configuration editing. Reconnect the affected capability without disrupting a healthy one.
- Removing an account requires explicit confirmation; canceling keeps it unchanged. Do not imply that removing an account deletes its provider mailbox. The treatment of locally retained content on removal remains undecided and must be resolved before final removal copy.

## Add RSS feed

- **Compact URL entry is selected:** show Feed URL and Subscribe; keep an optional custom display name behind a disclosure. Use the feed's title when no custom name is provided.
- Show invalid-feed, unavailable-feed, and already-subscribed feedback inline, retaining the user's entry for correction or retry. These modeled states are not claims about an implemented RSS provider.
- Feed management follows the selected summary-then-edit approach.

## Add chat connection

- **One adaptive form is selected:** keep a provider selector and provider-specific connection fields together. Switching provider changes the relevant fields rather than navigating to a separate selection screen.
- Preserve the connection name when switching provider; do not carry provider-specific tokens into another provider's fields.
- Current reference integrations are Slack Socket Mode (app token and bot token) and Telegram Bot (bot token). Do not present these as personal-account chat login.
- Show connection feedback inline and retain non-secret entries for retry. Exact provider preparation instructions and supported authentication methods must be verified before implementation.

## Appearance

- Place Typography directly below Color theme, in adjacent aligned preference rows using the globally approved select treatment.
- Offer the approved global pairings: Literata + Geist (default), Lora + Nunito, Merriweather + Roboto, and Prompt + Source Serif 4. Show complete font-pair names.
- A nearby heading-and-body sample previews the choice. Its modeled 21px heading is local to that sample, not a new global heading role.
- Apply and save appearance changes immediately on selection; no Apply/Cancel step. Escape returns to the workspace without undoing saved changes.
- Saving failures must be visible and must not imply that an unsaved preference was persisted. Native persistence remains implementation work.
- **Feedback beneath the affected preference is selected:** show pending, saved, failed, and unavailable-font messages adjacent to that preference, with persistent recovery actions. On saving failure, restore the previous saved pairing; Retry reapplies the attempted choice. An unavailable font retains the previous active pairing and offers choosing another. These are intended native behaviors; the prototype only simulates them.

## Brand placement

- Place the existing Yach yak mark small at the end of Settings, following the selected Gentle companion direction. No header wordmark or global brand bar.

## References and implementation boundary

- Settings uses the Compact overview: collapsed sections with jump links.
- Sample accounts, statuses, and connection details are illustrative, not real connected accounts or approved authentication flows. The typography model changes only its preview and does not establish native persistence.
- Native Settings entry/layout and working Appearance are the initial implementation scope. Account setup and secret handling remain separate work; do not ship fake working account controls. RSS provider support is not established by this design.
- Follow the global system's documented GPUI Kit feasibility limits; browser rendering and interaction checks do not establish native visual or behavioral correctness.
- Approval of composition does not settle the explicitly open OAuth, retained-content removal, theme-inventory, or native-verification questions.

## Keyboard Shortcuts — distinct overlay

This configuration-owned surface is separate from the Settings overlay, not a Settings section, shell tab or separate native window. The user requested a Zed-like table and focused binding editor; [Zed's keymap-editor documentation](https://zed.dev/docs/key-bindings#keymap-editor) is supporting precedent, not Yach behavior.

### Approved structure and behavior

- Open independently through the command palette or **Cmd+K on macOS / Ctrl+K on Linux/Windows**. This is one modified keystroke, not Cmd+K Cmd+S / Ctrl+K Ctrl+S and not unmodified K.
- Use the same full-window overlay transition as Settings: slide down from above to open, slide up to dismiss with Escape/Close, preserve the underlying workspace/focus, and respect reduced motion. Only one application-level overlay is visible at a time.
- Keep the Zed-like columns **Action, Arguments, Keystrokes, Workspace, Source**, with searchable/filterable rows, visible selection and a create/edit affordance. Show real metadata when implemented; sample action names/arguments do not define a command inventory or new feature scope.
- **Workspace is an enum:** Global, Read, Organize or Write. Do not call it Context, accept arbitrary context expressions, or import Zed's expression language into this editor.
- GUI-only editor for now: no Edit in JSON control or raw-file editor.
- Editing opens a focused local binding editor for the selected row. Record a keystroke/sequence deliberately, choose Workspace, then **Save or Cancel**. This is an explicitly approved localized exception to the live-on-blur Settings pattern. Do not activate newly recorded bindings before Save.
- Show other bindings using the same keystrokes with a View action. Reuse is not automatically a conflict: actual availability, precedence, conflict policy and persistence are build concerns. Do not invent a conflict-resolution engine from the visual warning example.
- Double-click/Edit/Enter can open the local editor. Escape stops recording before dismissing the local editor, and dismisses the local editor before the full-window page. A local binding editor is subordinate to its page, not a second concurrently visible application-level page.
- The command palette still displays shortcuts read-only. This separate editor does not authorize adding inline shortcut editing or Add Keybinding to the palette.

Native persistence, action registration, GPUI rendering and keymap semantics remain build work.
