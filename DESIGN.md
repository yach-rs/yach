---
name: Yach
description: The loop orchestrator for those who craft code.
typography:
  heading:
    fontFamily: Lora
    fontWeight: 400
  title:
    fontFamily: Lora
    fontSize: 26px
    fontWeight: 400
  section:
    fontFamily: Lora
    fontSize: 20px
    fontWeight: 400
  group:
    fontFamily: Lora
    fontSize: 16px
    fontWeight: 400
  body:
    fontFamily: Nunito
    fontSize: 16px
    lineHeight: 1.65
  interface:
    fontFamily: Nunito
    fontSize: 13px
    lineHeight: 1.5
  metadata:
    fontFamily: Nunito
    fontSize: 12px
  code:
    fontFamily: Source Code Pro
spacing:
  page: 48px
  section: 28px
  fields: 24px
---

# Yach Design System

The rules every Yach interface follows. They translate [PRODUCT.md](PRODUCT.md) into a visual and interaction system; [AGENTS.md](AGENTS.md) is the implementation authority.

This file holds the system: principles, vocabulary, the visual language and the shared patterns surfaces are built from. It is not an inventory of surfaces. What one page shows, its sections, their order and its comps belong to that work's PRD or session requirements and to the comps in [docs/design/](docs/design/README.md); a surface that follows these rules needs no entry here. Add to this file only when a rule applies across surfaces, and change it only when the rule itself changes. Comps use illustrative data; their counts, names and formats are not data contracts.

> **Never invade the user's disk.** Every surface, flow and Sonya conversation works only inside Yach's own directories and the project directories the user explicitly hands over. No interface may search, scan, suggest or reveal anything from elsewhere on the user's drive; when Yach needs a location, it asks the user for it. See [PRODUCT.md](PRODUCT.md).

## Principles

- **Work first.** The ticket, its intent and its current work are always understandable. People shape tickets around their own practice; no named method is required.
- **Control without ceremony.** Steering and real decisions are always reachable, but approval is never forced into every workflow. Observing a result is not approving it.
- **Show the truth.** Distinguish active work, legitimate waits, failures, evidence and genuine requests for attention. A wait on work never looks like a request for a person. A passing check is not acceptance.
- **Collaboration feels native.** Lead with people, machines and work. Peer-to-peer and collective machinery is discoverable when wanted, never forced into routine interaction and never hidden. Local work never needs a second machine or a collaborator.
- **Make boundaries clear.** Show who can act, what will be shared or published, and what may change on disk. Protect existing changes; a directory is not a sandbox.
- **Start simply, deepen naturally.** "Just do it" and a rich multi-flow ticket are the same system, not modes.
- **Respect the user's tools.** Fit their editor, harness, guidance, commands and isolation. Be honest about limits.
- **One pattern per job.** Anything two surfaces show is drawn by one shared part, so the same thing looks and behaves the same everywhere. A new surface is composed from the patterns below, not designed from scratch.

## Vocabulary

Interfaces use these words; engineering terms such as "BT", "behavior tree", "lane" and "phase" never appear in the UI. "Job" appears only as a routine firing's identifier in detail, never as a standalone noun.

| Term | Meaning |
|---|---|
| **Project** | The user's connection to the outside world: repository and remote, where work ships and who publishes it, authorized machines, known keys, shared context. |
| **Ticket** | The user's home for one piece of work. Belongs to exactly one project. |
| **Flow** | A node that does work. Builds, checks and interactive sessions all happen in flows. Every flow is paired with the gate after it. Users name flows like GitHub Actions jobs (`plan`, `perform`); Yach suggests a name when unset. |
| **Gate** | The second half of a flow's pair; it does no work. It opens when the user opens it, or when the reviewers of a configured quorum vote yes once the flow finished; the user may also overrule it at any time. A "no" counts against the quorum and only a policy that can no longer be satisfied holds the stage for the chief of staff to reconcile; it never closes the ticket by itself. |
| **Publication** | The ticket's optional last node, conventionally `publish`: an ordinary flow, defined by the phase set, that sends approved work out (pull request, push, release, sharing with teammates). No gate after it. |
| **Actor** | Who acts inside a flow: an interactive harness session, an agent, a script. Sessions are actors, never peer nodes. |
| **Task** | A unit of tracked work, attached to a ticket, one of its flows or a node in a flow; its fields follow the project's task schema (never "todo" or "item"). |
| **Review** | A review of one stage's work: its findings and their decisions. Reviews inform; only gates control advancement. |
| **Workbook** | A gathered set of docs and exemplars agents work from; the ticket workbook holds what the ticket's agents file. |
| **Vault** | A collection of documents (personal or project). Documents are its contents; never call the collection "docs" or "knowledge". |
| **Routine** | A project's scheduled upkeep: a schedule bound to one flow, never a gate. Each firing spawns a job that succeeds or fails. |
| **Sonya** | The chief of staff: one supervising agent across all of Yach. Quick steer always addresses her. Tickets have no Sonya of their own; they go to their project's. |
| **Workshop** | The user's personal Work lab, separate from projects and tickets, where the user's agents research and build flows, skills and processes. The user and their research agents lead there; Sonya is reachable but not central. |
| **Just do it** | The frictionless start: a ticket of one interactive session in the project folder, then a gate the user opens. The smallest valid ticket. |
| **Continue in ▾** | The one link-out control: to the harness (same session), editor or forge, with "Choose where Continue goes…". |

A ticket is a straight line of one or more stages, each a fixed (flow, gate) pair, optionally ending in one publication. How users manage their tickets is their own business; teammates never act in another user's flows or open their gates.

## Visual system

**Every comp and brand asset is mastered in [docs/design/](docs/design/README.md) ([rules](docs/design/AGENTS.md)); the build reads brand assets through symlinks.** `03.shipped/` holds the current interface as screenshots; anchor every comp on it and state the visual law below. Never use an edited comp as a reference.

### Color

- **Tokyo Night (dark)** for all mocks and studies. Themes remain user-selectable; production colours go through GPUI Kit semantic roles via the appearance owner, never hard-coded in views. Charts and categories use the theme's own hues, never invented ones.
- Surfaces: canvas `#1a1b26`, inset `#16161e`, floating/selection `#24283b`, edges `#414868` (reference values).
- **Semantic palette — one meaning per role.** Colour never carries meaning alone; every role also has a form.

| Role | Meaning | Tokyo Night | Form |
|---|---|---|---|
| Approval | Work finished; sign it | blue `#7aa2f7` | ringed point on the gate + **Approve** |
| Decision | Something needs your judgment | yellow `#e0af68` | dot + **Give direction** |
| Active | An agent or flow is working now | cyan `#7dcfff` | pulse or spinner |
| Delegated | Only a chat's subagents are working; its own agent is done | magenta `#bb9af7` | solid dot + "N subagents working" |
| Passed | Check or flow finished green | green `#9ece6a` | check |
| Failed | Check or flow finished red | red `#f7768e` | cross |
| Warning | Finished with a non-blocking issue | orange `#ff9e64` | small triangle |
| Waiting | On work, capacity or a queue; not on you | muted `#565f89` | hollow point + reason |
| Unavailable | Machine offline, peer unreachable | muted | dashed or hollow outline |
| Upcoming | Not started | purple `#bb9af7` | solid dot |

Blue also marks selection and primary actions. Records (overrides, passed-with-failures) take no hue of their own: an override reads as passed, with a signature glyph plus the signer in normal text. Green only ever means passed; yellow never means warning or running. Information that needs no action is muted text with an info icon, never a warning.

**Avatars** mark identities only (you, Sonya, the builder, known keys) and network peers. No decorative emoji.

### Typography

Five complete typography sets; default is **Lora / Nunito / Source Code Pro**.

| Set | Headings | Interface / metadata | Prose | Code / output |
|---|---|---|---|---|
| Default | Lora | Nunito | Nunito | Source Code Pro |
| Literata | Literata | Geist | Geist | Geist Mono |
| Geist | Geist | Geist | Geist | Geist Mono |
| Warm | Merriweather | Roboto | Roboto | Source Code Pro |
| Technical | Prompt | Prompt | Source Serif 4 | Fira Code |

- Quiet hierarchy: regular-weight titles, sections and groups stepping down in size; compact interface and metadata text; generous line height for reading. Native scaling may grow them.
- Flow and gate names, branches, commits, paths and identifiers use the code face.

### Surfaces and shapes

Linear — edges define roles; **no shadows**.

| Role | Treatment | Use |
|---|---|---|
| Canvas | Continuous background | Primary work and reading |
| Grouped | Unfilled, fine 1px rules | Lists, settings, sidebar rows |
| Inset | Darker, thin edge, small corners | Expanded details, code and documents |
| Floating | Brighter, clear border, small corners | Menus, popovers, dialogs |

Selection uses a tonal background, not elevation.

### Components

- **Crisp instruments:** compact controls, small corners, darker inputs, outlined secondary buttons, filled accent primary buttons, quiet text actions. Binary settings are toggles, never checkboxes; a checkbox marks a choice in a multiple-choice list only.
- Visible keyboard focus, explicit disabled styling, inline errors tied to their fields. Text scaling grows controls rather than clipping.
- Use GPUI Kit for all native controls and overlays; no second component framework.

### Icons and motion — Gentle companion

- **Phosphor regular**, monochrome, slightly larger for section identity than in controls. Visible labels for unfamiliar actions; accessible names for icon-only controls.
- Feedback fades and settles briefly; menus fade quickly with a fast ease-out. Disclosures change layout immediately. No entrance animation, bounce, sound or shadows. Reduced motion removes decorative movement and keeps immediate state changes.
- A transition moves only the part of the window that changes; chrome stays put. What leaves goes faster than what arrives; reduced motion cross-fades.
- **Application spinner — the filling yak.** Application-level waits show the yak mark in the floating tone, filling bottom-to-top with the Active role. The fill follows real step completion, never a timer, and the steps show along a ruled strip. It is the only application-level spinner; small waits inside controls keep Kit's spinner.

### Identity

- **Logo:** the Moderate-taper yak mark (masters in [03.shipped/](docs/design/03.shipped/)).
- **Bill, the "build is fine" yak,** is a character, never a logo.

## Layout and spacing

- **The app row.** One slim row flush to the window's top edge on every page: the menu and the workspace switcher on the left, nothing in the centre, the command palette, Keyboard Shortcuts, Settings and the user's avatar on the right. The menu opens as a menubar in place. Comps: [2026-11-21-app-row](docs/design/02.agreed/product/2026-11-21-app-row/).
- **The status bar.** One slim bar at the bottom of every page in metadata-size text, carrying durable facts only (stage counts with their marks, the current project's path and branch, agents, machines, identity). A group whose read fails says so; the bar never disappears.
- **No application frame.** Each workspace runs full width under the app row with no maximum width, its side inset matching where Terminal's text starts. Pages never add a second outer inset. Sections and side-by-side fields keep consistent spacing.
- **View bars.** Every page's own bar under the app row speaks one language: the trail (icons up a level) and the subject on the left; tabs, a divider, then actions on the right. Readouts never sit in a bar; the bar names no page, since the switcher shows where you are. Comps: [2026-11-22-view-bars](docs/design/02.agreed/product/2026-11-22-view-bars/).
- **Tabs.** Every tab is the same tab: full bar height, a 1px rule between tabs, the current one marked by a tonal fill. A tab's icon hue marks place, never state: Now blue, Work green, Files purple, Context yellow, Machines cyan, Manage orange; anything configuring one of these takes its hue. Tabs that pick the subject (projects, conversations) sit on the left. A locked tab stays visible but disabled, never hidden. A tab shows only what changes with it; anything that belongs to the whole subject is not repeated per tab.
- **Scrolling.** Headers and docked footers stay put while only the content between them scrolls; long lists load and paint in chunks.
- **Flyovers and sidebars.** Full viewport height, flush top and bottom, under one shared header: the subject's identity, full screen and close. A sidebar is one short page of sections with no tabs, switchers or accordions; everything else is one click away on the full page. Deep work (adjudicating findings, editing) belongs on full pages.

## Shared patterns

Each of these is one shared part in `pkg/zeus/src/components/`; surfaces use it rather than drawing their own.

### Stages

- Every stage surface takes its state and colour from one shared classifier, so a flow or gate reads the same everywhere. Flows are pills, gates are diamonds, publication is a distinct end mark; a flow and its gate are drawn as one unit.
- A ticket's stages are one line. In lists the line is right-justified so every row's final gate or publication mark lines up in one column. The current point says "You are here" when the line is a navigator.
- Rows carry no status sentence: the current fact is the hover on the current flow.

### Actions

- Wherever a ticket's actions appear (rows, the stage heading, a sidebar), they are ranked and only the top two that apply are buttons, in fixed-width slots, followed by **⋯** holding the rest. The ranking: Approve setup, Approve, Give direction, Start, Open ticket, Open chat, Reopen, then Inspect last. Continue in is always an accordion row inside ⋯; destructive actions (Archive, Cancel ticket, Delete) appear only in ⋯, in the Failed role, behind a confirmation.
- Primary actions are filled; there is at most one filled action per view.
- Never offer an action that cannot run: hide it, or show it disabled with its reason.

### Lists, rows and sections

- **Rows.** One row part for every list: a fixed mark column (marks only on things with a state), the title, one muted detail line, an optional small action, and › when the row opens something. A row that opens something opens it in place with a ← back header.
- **Section labels.** On a page, a section heading on a 1px rule with any count or control on its right; in a sidebar, a small muted label with a rule running right. One style per kind of surface.
- **Library layout.** Collections use one shared two-column frame: the library sidebar on the left, its detail on the right. The sidebar header has the collection title and **New** on the same row when creation is supported. Below it are the standard search field and, when useful, the standard filter switcher. When search supports multiple modes, put the mode control inside the search field.
- **Library selection.** Arriving at a library with entries and nothing chosen opens the first entry; the detail is never left blank behind a "choose an entry" line. ↑ and ↓, or j and k, move the choice through the list. A new, unsaved item in the detail is never replaced. An editable item opens straight into its editor; there is no separate read view with an Edit step.
- **Library cards.** Use one shared card: a prominent icon in a fixed leading column, a strong title above a muted subtitle, a timestamp above a meaningful pill on the right, and a vertical ⋮ at the far edge. Keep those positions consistent across collections. The menu contains actions on the item, not just ordering. A name is edited in place in the detail header, reached by **Rename** in the ⋮; the detail never repeats it as a Name field. Use real timestamps; if none is recorded, say so rather than substituting the current time.
- **Library icons.** An icon says what the item is, never its state; state belongs to the pill. Use an external logo when it identifies the item; otherwise use a semantic glyph, with the Yach mark as the fallback. Every icon is the theme's blue until the user recolours it: right-clicking a saved item's icon, on its card or its detail header, opens one horizontal strip of ten theme colours, and the choice colours both. Persist the named theme role, never a hex value.
- **Library footer.** Every library detail pane ends in the same docked bottom bar under a 1px rule; it is left out only when Cancel and Save are both disabled and it has nothing else to show. Only an error sits on its left, never state or notes; only Cancel, Save and **Projects · N** sit on its right, all the same size. Whenever the bar shows, Cancel and Save are both in it, disabled where they cannot act, and edits in the pane wait for Save rather than applying on pick; only the Projects flyup applies at once. Settings of the item itself, such as its provider or an on/off option, are controls in the detail header; every other item action lives in the card's ⋮ menu, and a load failure's Retry stays inline with its error in the pane. At most one action is filled: **Projects · N** when the item can be assigned to projects, otherwise Save.
- **Project assignment.** Assigning an item to projects always uses the one project flyup opened from **Projects · N**: search, one row per project repository with its name, a muted state line and a toggle, and the key legend. Agent projects never appear. A toggle applies at once; an unsaved item is saved and applied in one step. Applying links the item, it never copies it.
- **Settings layout.** Views without a library sidebar use one bordered column of sections divided by 1px rules: the section title and an optional one-line description in a fixed left column, the controls on the right.
- **Empty, loading and error.** An empty list is one quiet line, with an action when there is something to do; explainer text appears only as an empty state. Errors stay inline as a red line naming what failed, with Retry beside it. Confirmations never vanish on a timer.

### Content

- **One file viewer.** Every file or document opens in the same viewer: Markdown rendered as in a conversation, other files as highlighted source, inside the standard inset box; resizable from its left edge, its width remembered, Escape closes it.
- **Code and logs** sit in the standard inset box with no height cap; the panel scrolls. Coloured output keeps its colours.
- **Time** is relative ("3 days ago", "in 2 days"); never a raw timestamp. Compact library timestamps use the local time for today and a short date for older items. **Size** is the agent's view ("~11k tokens"); never bytes, never "(estimate)" on every line.
- **Canvases.** Where a surface is a canvas (a project's Now, ticket bodies), Yach supplies only the frame and the themed blocks; the user and their agents decide what it shows. Scripts arrange Yach building blocks and cannot choose colours, fonts or pixel sizes; buttons invoke registered commands; without a script, a plain no-layout state.

## Do's and Don'ts

- **Do** compose new surfaces from the shared patterns; when a surface needs something new, make it a shared part and a rule here, not a one-off.
- **Do** compare genuinely different alternatives through the Impeccable decision flow, reviewed in the user's own browser; never auto-select.
- **Do** design every surface for flows and gates, with Lexomis as one example composition.
- **Do** follow the product-and-design process reached from [PRODUCT.md](PRODUCT.md), and anchor generated comps on [03.shipped/](docs/design/03.shipped/); **don't** chain edited comps as references.
- **Don't** describe individual surfaces here; record them in their PRD or requirements and their comps.
- **Don't** reopen agreed or shipped surfaces without an explicit decision.
- **Don't** show teammates inside the user's circle: they never run on the user's machines, open their gates or appear in Actors.
- **Don't** treat inherited source-application studies (reader, library, My Day, swallow brand) as Yach requirements.
- **Don't** use kanban boards, phase bands, generic tiles or activity timelines for tickets.

Settings and Keyboard Shortcuts follow these rules with their own page rules in [settings/DESIGN.md](pkg/zeus/src/settings/DESIGN.md).
