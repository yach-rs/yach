---
name: Yach
description: A composable coding-work product coordinating existing harnesses and tools around the user's workflow.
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

# Yach Design Context

This file records Yach's current, user-approved design. It translates [PRODUCT.md](PRODUCT.md) into interface guidance. Approval of a design is not proof of native implementation; [AGENTS.md](AGENTS.md) remains the implementation authority. Comps use illustrative data, and their counts, names and branch formats are not data contracts.

> **Never invade the user's disk.** Every surface, flow and Sonya conversation works only inside Yach's own directories and the project directories the user explicitly hands over. No interface may search, scan, suggest or reveal anything from elsewhere on the user's drive; when Yach needs a location, it asks the user for it. See [PRODUCT.md](PRODUCT.md).

## Principles

- **Work first.** The ticket, its intent and its current work are always understandable. People shape tickets around their own practice; no named method is required.
- **Control without ceremony.** Steering and real decisions are always reachable, but approval is never forced into every workflow. Observing a result is not approving it.
- **Show the truth.** Distinguish active work, legitimate waits, failures, evidence and genuine requests for attention. A wait on work never looks like a request for a person. A passing check is not acceptance.
- **Collaboration feels native.** Lead with people, machines and work. Peer-to-peer and collective machinery is discoverable when wanted, never forced into routine interaction and never hidden. Local work never needs a second machine or a collaborator.
- **Make boundaries clear.** Show who can act, what will be shared or published, and what may change on disk. Protect existing changes; a directory is not a sandbox.
- **Start simply, deepen naturally.** "Just do it" and a rich multi-flow ticket are the same system, not modes.
- **Respect the user's tools.** Fit their editor, harness, guidance, commands and isolation. Be honest about limits.

## Vocabulary

Interfaces use these words; engineering terms such as "BT", "behavior tree", "lane" and "phase" never appear in the UI. "Job" appears only as a task firing's identifier in detail, never as a standalone noun.

| Term | Meaning |
|---|---|
| **Project** | The user's connection to the outside world: repository and remote, where work ships and who publishes it, authorized machines, known keys, shared context. |
| **Ticket** | The user's home for one piece of work. Belongs to exactly one project. |
| **Flow** | A node that does work. Builds, checks and interactive sessions all happen in flows. Every flow is paired with the gate after it. Users name flows like GitHub Actions jobs (`plan`, `perform`); Yach suggests a name when unset. |
| **Gate** | The second half of a flow's pair; it does no work. It opens when its flow completes (optionally plus an approval) or on a recorded override. |
| **Publication** | The ticket's optional last node, conventionally `publish`: it sends approved work out (pull request, push, release) with the pusher. No gate after it. |
| **Actor** | Who acts inside a flow: an interactive harness session, an agent, a script. Sessions are actors, never peer nodes. |
| **Item** | A unit of a ticket's plan (never "task"). |
| **Task** | A project's scheduled upkeep: a timer (schedule plus retry) bound to one flow, never a gate. Each firing spawns a job that succeeds or fails. Drawn as one pill with a clock icon. |
| **Sonya** | The chief of staff: one supervising agent across all of Yach. Quick steer always addresses her. |
| **Work** | The user's personal lab of processes, skills, tools and defaults, linked or templated per project. |
| **Workshop** | The user's personal Work lab: a space of its own, separate from projects and tickets, where the user's agents research and build flows, skills and processes, each with its own capabilities and access rights. Reached from the toolbar. The user and their research agents lead here; Sonya is reachable but not central (no pinned steer bar leading the space). |
| **Just do it** | The frictionless start on every project page: one flow with one interactive session, then one gate. The smallest valid ticket. |
| **Diff view / Review view** | The two lenses on any change: the commit, and Yach's record of how it was made. |
| **Continue in ▾** | The one link-out control: a split button to the harness (same session), editor or forge, with "Choose where Continue goes…". |

A ticket is a straight line of one or more stages, each a fixed (flow, gate) pair, optionally ending in one publication. There is no upper stage limit. Draw each flow and its gate as one unit, and publication as a distinct end mark. How users manage their tickets is their own business; teammates never act in another user's flows or open their gates.

Execution ownership: the Ticket domain persists the ordered stage list, a current-stage cursor and the running child's execution id. Each stage starts a regular Aves child flow, awaits its completion, awaits its gate, and advances. The ticket is not itself an Aves Flow and carries no wrapper node kinds; the existing Aves Flow runtime executes each child (child flows may themselves contain BTs). The stage list is replaceable only while stages are unstarted — running and finished stages are frozen — and there is no live Flow-graph rebase or successor orchestration.

## Approved surfaces

### Delivery dashboard — approved, built with fixed data

- **Parallel delivery pathways** across all projects, reorderable, with a ticket flyover. The hamburger reveals the on-demand project navigator; no permanent sidebar and no favored project.
- **Global orbit** at the top: completed stages out of all stages across tickets in flight (agreed 2026-11-10). Each row uses the aligned straight track; a legend names completed, current, upcoming and decision states. No global application top bar.
- **Unboxed status**: current fact, supporting wait or reason, quiet inspection action; a distinct visible action only when a person's move is due.
- **Agent activity**: Working | Idle | Waiting, distinguishing the primary agent, subagents and the overall session. Activity is not completion or a request for intervention.
- Rejected as dashboard directions: kanban (including phase bands), tables or accordion indexes, generic tiles, activity timelines.
- **Built reality:** `delivery_ui/` renders nine fixed tickets across the six Lexomis stages with the earlier stage-specific flyovers. Those stage labels and flyovers are the fixture's Lexomis example; the target is flows and gates with the ticket flyover below.
- **Desired, undesigned:** "waiting on me" / "progressing without me" as shortcut-invoked HUD overlays that fly down.

### Project flyover — agreed 2026-11-05

The project's own sidebar, openable from the project page or anything below it. Six accordion sections, one open at a time, Sonya pinned at the bottom: **Readiness, Changes, Machines, Actors, Network, Tasks.** Changes opens the River view.

### Project full pages — agreed 2026-11-05

One shell for every project view: toolbar (← Dashboard · project · Workshop · **Just do it** as the only filled button · Commands ⌘K), the project title, six tabs in order **Now · Flows · River · Context · Terrain · Manage**, and Sonya's bar full width at the bottom. Now leads with what most needs you; Flows holds tickets and, below them, tasks; River is the change map with each change's Diff view and Review view; Context is what agents work from, proposed and learned; Terrain places work on machines and delivery ports; Manage is Sonya's briefing and the planned home for editing project values.

### Ticket flyover — agreed 2026-11-05

A full-height flyover for one ticket, always carrying its project. Tabs **Flows · River · Context · Terrain**; title with **Open chat**; a quiet **↑ project** link; the ticket's horizontal map as the navigator, with "You are here" on the current point and selected-point details below; Sonya's steer bar at the bottom. Flow details and gate details differ. It supersedes the six Lexomis stage flyovers for flow-and-gate tickets.

### Ticket full pages and canvases — agreed 2026-11-10, not built

The ticket full page uses the page-local toolbar, title, quiet ↑ project link, **Flows · River · Context · Terrain** tabs, Continue in ▾, stage strip and Sonya's bar. These form the fixed frame on the full page and flyover. The body below the strip is an agent-composed Rhai canvas, not a hard-coded rendition of the comps.

Scripts arrange Yach building blocks styled by the appearance owner; they cannot select colours, fonts or pixel sizes. Buttons invoke registered application, project or ticket commands. Scripts read built-in ticket facts and ticket values validated against project-defined JSON Schema slots. Layouts live in the database: user defaults overridden per project, with optional flyover scripts falling back to page scripts. Onboarding supplies defaults; without a script, show a plain no-layout state. Landings retain resolved scripts, schemas and values; the Rhai-to-canvas API is versioned and older scripts upgrade on read.

In 1002, Sonya's bar is visible but disabled. Back to project and ↑ project return to the minimal Project workspace, using the agreed project shell with only the Flows Tickets section active; the remaining tabs are visible but disabled. The real-ticket dashboard replaces the fixtures and `delivery_ui/` becomes `dashboard_ui/`. Ticket surfaces belong in `tickets_ui/`; rendering belongs in `canvas_ui/`. These are approved implementation targets, not claims of shipped code.

**Flyover rules that carry over:** full viewport height, flush top and bottom; deep work (plan review, findings adjudication) belongs on full pages, not in the flyover; **Open chat** beside the title goes to the session; **Quick steer** is a one-off message to Sonya, distinct from chat Steer.

### Chat — shipped

One real chat for every ticket and flow, over Corv's existing contracts only (no new backend features).

- Tool-detail rail; page-local toolbar with ticket context; small, restrained titles.
- Compact session header (identity, activity, provider-advertised model/effort, rename/remove menu).
- Message actions: copy as Markdown, tool-call and thinking visibility. Tool rows expand; tables and images open full screen and return.
- Composer: input first; a footer **under** it with Commands, Subagents and Todos on the left and **Cancel / Send / Steer** on the right.
- Reading preferences: Color/Mono rendering, text/table/header scale, content width, line height, alignment, line-break handling, within the five agreed typography sets.
- Subagent inspection is read-only.

### Settings and Keyboard Shortcuts

Inherited and retained; page design lives in [config_ui/DESIGN.md](pkg/src/config_ui/DESIGN.md). The application menu and command palette are retained.

### Identity

- **Logo:** the Moderate-taper yak mark (masters in [03.shipped/](docs/design/03.shipped/)). Wordmark and wider identity are open.
- **Bill, the "build is fine" yak:** still in design, not agreed and not a logo.

## In design next

1. **Manage: Sonya's chat as first touch and editing home.** After provider setup, a new user sees only Sonya's chat; it is the Manage view and stays the app's safe space. She sets up the user's first journey, explains each view as it unlocks (locked tabs stay visible but disabled, never hidden; every unlock is a full-window moment with a numbered Bill), and is where project values are changed by conversation. Project values (machines, actors, delivery) are edited on project screens; the **Workshop** is a separate space, parked in its own PRD (the earlier project-scoped wizard baselines are superseded). Which view a project opens on once unlocked is open.
2. **Refined Ticket screens:** full Diff view and Review view; ticket full pages are agreed above.
3. **Sharing with teammates:** tabled.
4. **App-level screens:** **Machines** (every project and approved flow per machine, including moving a ticket's work to another machine) and **My Day** curated by Sonya, modelled on Hiru's dated, dismissible overlay.

## Visual system

**Every comp and brand asset is mastered in [docs/design/](docs/design/README.md) ([rules](docs/design/AGENTS.md)); the build reads brand assets through symlinks. It holds design work of every kind by phase; product comps that belong to a PRD live in that PRD.** Anchor every comp prompt on `03.shipped/`, the app dashboard and the chat first, and state the visual law below; never use an edited comp as a reference.

### Color

- **Tokyo Night (dark)** for all mocks and studies. Themes remain user-selectable; production colors go through GPUI Kit semantic roles via the appearance owner, never hard-coded in views.
- Surfaces: canvas `#1a1b26`, inset `#16161e`, floating/selection `#24283b`, edges `#414868` (reference values).
- **Semantic palette — one meaning per role.** Color never carries meaning alone; every role also has a form.

| Role | Meaning | Tokyo Night | Form |
|---|---|---|---|
| Approval | Work finished; sign it | blue `#7aa2f7` | ringed point on the gate + **Approve** |
| Decision | Something needs your judgment | yellow `#e0af68` | dot + **Look into it** / **Give direction** |
| Active | An agent or flow is working now | cyan `#7dcfff` | pulse or spinner |
| Passed | Check or flow finished green | green `#9ece6a` | check |
| Failed | Check or flow finished red | red `#f7768e` | cross |
| Warning | Finished with a non-blocking issue | orange `#ff9e64` (new token) | small triangle |
| Waiting | On work, capacity or a queue; not on you | muted `#565f89` | hollow point + reason |
| Unavailable | Machine offline, peer unreachable | muted | dashed outline |
| Upcoming | Not started | outline | hollow point |

Blue also marks selection and primary actions. Records (overrides, passed-with-failures) take no hue: a signature glyph plus the signer in normal text. Flows are segments (pills), gates are points (diamonds). Green only ever means passed; yellow never means warning or running. The `approval`, `decision`, `active` and `warning` tokens are not yet in `pkg/themes/themes.json`.

**Avatars** mark identities only (you, Sonya, pushers, the builder, known keys) and network peers. Checklists and machine rows stay plain; no decorative emoji.

### Typography

Five complete, user-approved sets; default is **Lora / Nunito / Source Code Pro**.

| Set | Headings | Interface / metadata | Prose | Code / output |
|---|---|---|---|---|
| Default | Lora | Nunito | Nunito | Source Code Pro |
| Literata | Literata | Geist | Geist | Geist Mono |
| Geist | Geist | Geist | Geist | Geist Mono |
| Warm | Merriweather | Roboto | Roboto | Source Code Pro |
| Technical | Prompt | Prompt | Source Serif 4 | Fira Code |

- Quiet hierarchy: regular-weight titles 26px, sections 20px, groups 16px; interface 13px (line height 1.5), metadata 12px, reading 16px (line height 1.65). Desktop baselines; native scaling may grow them.
- Flow and gate names, commits and identifiers use the code face.
- **Built:** all twelve font files are bundled in `pkg/fonts/` with OFL licenses and registered in `pkg/src/application_ui/theme/fonts.rs` (`PAIRINGS`); preference persistence works through the appearance owner. The legacy persisted id `"default"` still maps to the Literata/Geist pairing.

### Layout and spacing

- **No global top bar.** Pages use a page-local toolbar (back to Dashboard, title, breadcrumb, then right-aligned actions such as Workshop, Just do it, Commands ⌘K).
- Comfortable spacing: 48px page padding, 28px between sections, 24px between side-by-side fields.
- Flyovers are full viewport height; accordion sections have one open at a time with one-line summaries when collapsed.

### Surfaces and shapes

Linear — edges define roles; **no shadows**.

| Role | Treatment | Use |
|---|---|---|
| Canvas | Continuous background | Primary work and reading |
| Grouped | Unfilled, fine 1px rules | Lists, settings, sidebar rows |
| Inset | Darker, square, thin edge | Expanded details |
| Floating | Brighter, clear border, 4px corners | Menus, popovers, dialogs |

Selection uses a tonal background, not elevation.

### Components

- **Crisp instruments:** 32px minimum control height, 2px corners, darker inputs, outlined secondary buttons, filled accent primary buttons, quiet text actions.
- Visible keyboard focus, explicit disabled styling, inline errors tied to their fields. Text scaling grows controls rather than clipping.
- Use GPUI Kit for all native controls and overlays; no second component framework.

### Icons and motion — Gentle companion

- **Phosphor regular**, monochrome: 16px in 32px controls, 20px for section identity. Visible labels for unfamiliar actions; accessible names for icon-only controls. Kit's internal Lucide glyphs need a consistency review before implementation.
- Feedback fades and settles 2px over 160ms; menus fade over 120ms with a fast ease-out. Disclosures change layout immediately. No entrance animation, bounce, sound or shadows. Reduced motion removes decorative movement and keeps immediate state changes.
- Errors and recovery stay inline; confirmations don't vanish on a timer; empty states are concise text plus an action.

## Native constraints to resolve

- Kit applies popover and dialog shadows unconditionally; the no-shadow rule needs supported customization or a scoped upstream change, not rebuilt overlays.
- Controls and popovers share one theme radius; the 2px control / 4px floating split needs per-control overrides.
- Kit has no dedicated heading-family role; headings are applied through the appearance owner.

## Do's and Don'ts

- **Do** compare genuinely different alternatives through the Impeccable decision flow, reviewed in the user's own browser; never auto-select.
- **Do** keep approved, in-design and built states explicit.
- **Do** design every surface for flows and gates, with Lexomis as one example composition.
- **Don't** reopen agreed or shipped surfaces without an explicit decision.
- **Don't** show teammates inside the user's circle: they never run on the user's machines, open their gates or appear in Actors.
- **Don't** treat inherited source-application studies (reader, library, My Day, swallow brand) as Yach requirements.
- **Do** follow the product-and-design process reached from [PRODUCT.md](PRODUCT.md).
- **Do** anchor generated comps on the originals in [design anchors](docs/design/03.shipped/); **don't** chain edited comps as references.
