# Application Shell Design

Design exploration, 2026-10-27. This document records shell-local decisions, not implemented native behavior. Global appearance comes from the [Yach design system](../../../DESIGN.md); Settings has its own [local design](../config_ui/DESIGN.md).

## Product vision reviewed

Source: the Hiru Sketches PDF, all five pages. These are product sketches, not evidence of implemented features or approval of every tentative idea.

- **Page 1:** Read, Organize and Write support a progression from incoming channels through purposeful queues to outcomes: documents, replies, knowledge capture and scheduled messages.
- **Page 2:** Content shares some normalized traits while retaining source-specific objects and capabilities. Actions depend on what an item supports. Non-chat content preserves its original input, high-fidelity HTML and a Markdown representation. These are product/domain intentions, not shell implementation requirements.
- **Page 3:** Organize explores flows, steps/editing, filtered search and adding results to queues. My Day is considered as a keyboard-toggleable application-level HUD/overlay rather than necessarily a permanent dashboard. Dashboard and navigation placement are still open.
- **Page 4:** Reading uses system and user-defined queues, with queue-selected Scan, Skim and Consume views. Source-appropriate actions include reply, snooze, tags, archive, highlight and marking read. Queue configuration and card-detail sketches belong to later feature design, not a mandate to place these controls permanently in the shell.
- **Page 5:** Writing distinguishes multi-output queues from single-output projects and explores Todo, Outline, Draft and Review modes. Reading queues can supply evidence or material for writing. Sending, exporting and publishing are contextual outcomes, not settled global navigation items.

## Settled constraints carried forward

- Native desktop GPUI/Kit, with the existing global typography, surface, spacing, control and visual-language decisions; no replacement visual system.
- No global top bar. Protect deep focus and avoid turning the workspace into a permanently busy dashboard.
- Settings remains a full-window overlay: Cmd+, / Ctrl+, opens downward from above; Escape or Close dismisses upward, restoring the retained workspace. This does not determine how other overlays behave.
- Shell design must distinguish global navigation from feature-local queues, views and contextual actions. Source-provider names are not automatically top-level destinations.

## Approved shell behavior

- **First-ever launch opens Settings over Organize.** Closing Settings or pressing Escape reveals Organize. Subsequent launches resume the last workspace rather than imposing a home dashboard. My Day is never a landing page; do not add a workspace-picker step to this first-run sequence.
- **My Day is always an overlay**, never the opening page, a permanent dashboard or a replacement navigation destination. Its entry/exit and interaction details remain open.
- **Overhead arc selected** from the first three shell placements. The navigation contains only **Read / Organize / Write**; no secondary tasks, My Day, Find or Close controls inside it.
- **E — Compact cup is selected** for the arc's shape, without its active-word underline: the user explicitly rejected that indicator.
- **Current-mode indicator selected: Quiet sector, bright chip** (D in the eight-option round). Use the tonal region of the cup to establish location and an accent-filled, dark-lettered label plane to identify the current mode. No underline. Move both sector and chip to the selected mode; preserve semantic `aria-current` in the browser model and equivalent accessible selected state in native UI.
- The arc is hidden at rest and appears when the pointer approaches it. It must not remain permanently visible. Exact proximity threshold, grace timing and keyboard binding remain to be selected/tuned.
- **Reveal/dismiss selected:** proximity reveal near the top center, remaining open while pointer-hovered or keyboard-focused; a short exit grace period avoids flicker. Exact thresholds/timing require tuning, not a new visual-direction decision. Native window-edge interactions still require verification.
- **Navigation only:** clicking Read, Organize or Write selects that mode. Clicking the already-current mode does not open configuration. The PDF's active-click configuration suggestion was considered and rejected; mode-local configuration needs a separate local affordance when designed.
- **Approved keyboard bindings:** Cmd+1/2/3 on macOS and Ctrl+1/2/3 on Linux/Windows select Read/Organize/Write. Cmd+J / Ctrl+J toggles My Day. Settings retains Cmd+, / Ctrl+,. Escape dismisses the active overlay, respecting nested control/overlay precedence. The earlier Alt+Space prototype binding is not the approved application binding.
- **Keyboard Shortcuts:** Cmd+K / Ctrl+K opens a distinct full-window configuration-owned overlay, following Settings' down-to-open/up-to-close transition. It is not inside Settings or a shell tab. See [Keyboard Shortcuts design](../config_ui/DESIGN.md#keyboard-shortcuts--distinct-overlay). The palette keeps read-only shortcut labels; editing belongs only in this separate surface.

## Decisions still open

- Exact treatment and reveal/dismiss behavior of the selected hidden overhead arc.
- Exact native proximity thresholds and motion timing; command-palette details not settled below.
- How queue/project selection and search appear without overwhelming the active task.
- My Day keyboard entry and contents. Presentation is fixed to the latest left-edge overlay decision, not configurable A/B.
- Future feature-local command inventory; do not invent reader/editor functionality for the initial centered-label views.

## Discoverable application menu — comparison open

The user reopened top-bar/menu access after the core shell design: non-shortcut users need an obvious mouse-accessible menu without permanent clutter. The Zed hamburger-to-menubar screenshots are references, not a request to copy its tabs, Git metadata or exact command inventory. This exploration may reconsider the earlier no-global-top-bar rule; no exception is approved until a candidate is selected.

Ten menu concepts were compared: A plain-language corner; B bird portal; C unfolding menubar; D vertical edge tab; E desk-corner menu; F corner fan; G browsable action index; H corner bookmark; I category spine; J command shelf. Each paired capture shows rest left/open right. None is selected.

All preserve the selected arc, left-only My Day, centered minimal feature view and established visual system. The same illustrative action set is accessible in every candidate; category-based candidates reveal groups on demand. Actual menu inventory is a build concern. Footer selectors/buttons remain review tooling. Alt+M is a prototype access binding, not an approved native shortcut. Browser capture checks verified each open surface fits the 1200×900 viewport; native titlebar/OS-menu integration remains unverified.

### Latest round — fixed bird interaction

The user redirected the comparison to a single assumed interaction: **approach the top-left corner → reveal the existing bird → click the bird → open the menu beneath it**. This replaces varying the entry locations/gestures in the preceding ten concepts. No menu label or permanent top bar is present in this round. The appearance remains unselected.

Ten menu appearances were compared: A Precision list, B Tonal chapters, C Editorial index, D Command ledger, E Banded register, F Split directory, G Landscape menu, H Airy reading room, I Outlined index, and J Folded folio. All expose the same illustrative contents at the same top-left anchor. Detail crops show the menu itself; full-window captures are retained alongside them. Browser checks verified the bird is hidden at rest, proximity reveals only the bird, and clicking it opens the menu.

### Current comparison — menubar capacity

The user clarified that the menu must support many entries: **approach top-left → bird appears → click bird → expand a menubar to its right**, keeping the bird as the application-menu entry. Once expanded, hovering other category labels switches their dropdowns without another click, following the supplied Zed references. The menubar is temporary, not a permanent top bar. Menu category names and commands in studies remain illustrative, not implementation inventory.

The nine-option round kept A/G/H/I and added five capacity-focused alternatives: J Classic cascade (scrolling menu and flyouts), K Two-column folio, L Section directory, M Filterable dropdown, and N Wide category panel. New concepts use 216 example entries across nine categories to test capacity; this does not authorize those features or require 216 commands. None is selected.

Checks verified the bird-click expansion, hover switching between Edit and View, filtering, and open-panel bounds at 1200×900 and 800×600. Native menu capabilities, window-control geometry, real command availability and accessibility semantics remain build verification, not browser-proven claims.

### Current refinement — L + M hybrids

The user requested combinations of L's section directory and M's filtering, keeping the expanding hoverable menubar. The three refinements and live comparison show A Shared search + section counts, B Section-local search, and C All sections + narrowing rail. A searches the current category and selects a matching section; B filters only the chosen section; C initially shows all groups, with optional rail narrowing. These intentionally share one visual family: search placement/scope and result organization vary, not the shell's visual identity. No hybrid is selected.

### Latest steer — B layout, category-wide search, no counts

The user selected B's arrangement as the refinement baseline but explicitly rejected its section-local search: **always search the entire active top-level menu** (for example, all of Selection). Keep the filter within the right pane; remove counts and keep the left section rail relatively thin. This supersedes the filtering/count differences described in the earlier three-way comparison.

The user approved this design's browse and search states. These are not choices to make again. With no query, the rail browses sections. With a query, matching commands from every section appear grouped in the right pane, and rail clicks jump to groups without narrowing or clearing the search. The 116px prototype rail is a local study dimension, not a new global token. Checks confirmed no count elements, matches from all four example subsections, and unchanged global results after a subsection click. Earlier menu rounds are comparison history, not competing handoff instructions.

## Approved shell interaction rules

- **One overlay at a time.** Settings, My Day and the command palette must not stack as simultaneous visible overlays. Suppress proximity-triggered overlays while another overlay is active. Explicit commands may transition between overlays, with the outgoing overlay dismissed first.
- **My Day editing:** deliberate note editing keeps it open when the pointer leaves. Clicking outside saves the note and slides the sheet away. Do not treat pointer departure alone as an outside click. Save-failure recovery must remain visible rather than silently losing the note; do not report an unsaved note as saved.
- **No resting edge cues.** Hide the tiny top/left markers; proximity targets remain invisible. Keep approved keyboard access so navigation does not depend solely on discovering hidden pointer regions.
- **Per-mode retention:** switching modes preserves each mode's state, not only the last active mode at application restart. Do not reconstruct a feature view on each switch.

## Command palette — approved design

- Include from the initial shell build, not a deferred enhancement. Entry: Cmd+Shift+P on macOS / Ctrl+Shift+P on Linux/Windows, matching [Zed's documented entry](https://zed.dev/docs/command-palette).
- Follow the user's supplied Zed screenshot for composition: compact top-centered floating command surface, search input first, vertically ordered commands, highlighted current row, right-aligned keyboard shortcuts and a restrained keyboard-hint footer. Retain Yach's approved fonts, semantic colors, Linear surfaces and Crisp controls; do not copy Zed's shadow into the shadowless design system.
- Keyboard shortcuts are visible but **read-only**. No Add Keybinding action, shortcut editor, edit icon or misleading interactive shortcut target. Omit Zed's Add Keybinding footer affordance and its Ctrl+Enter hint.
- Type to filter; Up/Down moves the current result; Enter executes; Escape dismisses and returns focus. Present command names and shortcuts together; commands without bindings should not show fabricated ones.
- Command inventory, registration, availability and execution implementation are build concerns, not a design-selected catalog. Prototype rows are illustrative interaction material, not a limit on the commands builders expose. Do not copy Zed's example command names into Yach requirements merely because they appear in the reference screenshot.
- Palette entry and execution obey single-overlay ownership and preserve the underlying workspace. Command execution dismisses the palette before opening another overlay or changing workspace.
- Current design work models presentation/interaction only; native Kit support, command registration and execution must use the existing native action infrastructure rather than a parallel framework.
- **User-approved palette:** open, filtered and no-matches states. Example commands demonstrate row density and shortcut alignment, not the real action catalog. Some sample selections only report the selected command; they do not claim native feature execution.
- Browser checks verified shortcut entry, input focus, filtering, Enter dispatch for a modeled mode switch, safe empty-result navigation, read-only shortcut display, hidden resting edge markers, and a My Day-to-palette transition with one visible overlay. This is prototype evidence, not native execution or persistence verification.

## Initial feature views and composition boundary

**Latest explicit user direction:** the initial Read, Write and Organize subviews contain only viewport-centered text in the same style as the existing greeting: **Reading**, **Writing**, and **Organizing**, respectively. They are intentional, explicitly requested minimal views, not implementations of the PDF's reader/editor/organization features. This direction replaces the invented article, draft and queue content used in earlier shell studies.

- Read view rendering belongs to `read_ui/`; Write to `rite_ui/`; Organize to `organize_ui/`. Each module supplies its own view through a narrow export consumed by the shell.
- The shell composes and selects feature views; it no longer owns greeting copy or renders those mode labels itself. Yach-authored native text still comes from `application_ui/labels`, following the existing centralized-label rule; feature ownership is rendering ownership, not a new feature-local string catalog.
- Do not create real reader/editor/queue functionality, sidebar content, feature controls or explanatory empty-state copy in this slice. Do not concatenate the three labels into one pipe-separated screen: each subview shows only its own word.
- Preserve centered placement and existing greeting styling rather than applying the earlier invented article layout. Current shell observation/lifecycle tasks must not disappear as a side effect of moving rendering ownership.
- This explicit user request authorizes these three minimal views despite older guidance discouraging unsolicited placeholder pages. It does not authorize unrelated placeholder features or a new page framework.

The overhead arc placement is selected; its exact treatment is still being compared. Add approved decisions here as the exploration proceeds; do not promote illustrative feature content into build scope.

## Initial placement comparison

Three navigation placements shared identical illustrative reading content and the established design system. **B was selected for placement only**, with the correction to remove all secondary controls from the arc. Each is hidden at rest and supports pointer proximity plus keyboard reveal. The study footer is review tooling, not application chrome. My Day's sample daily-note contents and size are not approved feature design.

- A — Left-edge reveal: a compact mode selector at mid-height on the left.
- B — Overhead arc: the sketch's curved selector, hidden until approached at the top center; not a persistent bar.
- C — Bottom shelf: a horizontal mode selector revealed near the lower center.
- Alt+Space is a study-only keyboard reveal candidate, not an approved application binding.

The seven grounded structures considered were overhead arc, slim left-edge strip, corner fan, floating mode lozenge, left-edge revealed panel, command-centered switcher, and bottom shelf. Surface deal `seed:91a9389bffdfdaa3` selected candidates 5, 1 and 7; visual identity was not rerolled.

Browser checks verified draft retention across mode switches, My Day opening/closing as an overlay, focus return, keyboard reveal/dismiss and absence of horizontal overflow at 1200px. These checks are prototype evidence, not native GPUI proof. Application code is unchanged.

## Five arc treatments — E selected

All show only the three mode labels and are hidden at rest. Same content, typography, colors and active-state underline; only enclosure and curve proportions vary. The original arc's secondary actions are removed, not relocated into mode content as new requirements.


E is approved for shape, with its underline explicitly rejected. Captures show revealed navigation; the live prototype demonstrates rest/reveal and mode switching.

## Current-mode indicators — awaiting selection

Fixed compact-cup geometry, three mode labels only, no underline. Each prototype preserves `aria-current` independently of the visual indicator. Color is supplemented by a non-color shape/placement cue.

- A — Tonal marker: small background plane behind the active word.
- B — Quiet brackets: open brackets around the active word.
- C — Companion bead: small adjacent dot.
- D — Active sector: corresponding tonal region of the cup.
- E — Living rim: accent segment on the corresponding outer curve.

No indicator is approved yet. The study selector and reveal button are review tooling, not additions to the application shell.

### Bolder follow-up

The user found the tonal marker and living rim acceptable comparison candidates, not final selections, and requested those two plus three bolder options. The follow-up uses detail crops for comparison and preserves full-window captures alongside them.


These are alternative navigation-state signals within the fixed compact cup, not changes to global control styling. No one of the five is selected yet.

### Eight-option follow-up

User requested previous A, C and D retained, plus five new combinations of the tonal marker and solid sector. This is a comparison request, not a final indicator selection. Labels in this round are:


**D — Quiet sector, bright chip is selected.** The other seven remain comparison evidence, not implementation alternatives for builders to choose. Shape, proximity reveal and the three labels remain fixed. All eight omit underlines. The latest approved indicator image supersedes the underline in the earlier shape-only reference.

## My Day footprint exploration — superseded

My Day is always an overlay; this comparison changes only its footprint, not daily-note feature requirements or its entry shortcut. All retain the underlying workspace and restore it on Escape/Close, without resizing it.

An interim decision offered A (full-window) and B (side sheet) as a preference. **The later left-sidebar-only decision below supersedes that configurability**; do not implement an A/B preference or the centered sheet. These original captures remain exploration evidence only.


The daily note is illustrative. The footer's Open My Day button is review tooling, not a proposed permanent shell affordance. Prototype checks verified Escape dismissal, restored workspace input and focus return in all three versions. Native implementation and precise entry/exit behavior are not established by those checks.

## My Day — left-middle proximity overlay

**Latest user direction:** My Day is a left-side overlay only. Approach the middle portion of the left edge to reveal it, using the same proximity/grace interaction family as the overhead arc. Slide in from outside the left boundary; slide back left on dismissal. It covers rather than resizes/reconstructs the retained workspace. There is no presentation-choice setting and no permanent My Day page.

- The user approved the left-overlay direction. The bottom study strip, its stale selector and its Open My Day / Reveal arc buttons are review tooling only, not native shell UI. Do not implement or reinterpret them as application navigation.
- Prototype uses a short exit grace and keeps the overlay open during deliberate note editing, avoiding dismissal merely because the pointer moves away from focused work. Exact editing/focus rules, width and timings still need confirmation/native tuning; 540px, 180ms slide and 450ms grace are study values, not global tokens.
- Escape/Close return to the retained workspace; reduced motion removes the slide. Keep keyboard entry available without adding another word to the arc. Binding remains open.
- Prototype checks verified pointer proximity opening at left-middle, left-edge placement, grace dismissal after fast pointer departure, Escape dismissal, restored workspace input and focus return. Daily-note text remains illustrative; no native feature was implemented.
