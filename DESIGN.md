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

# Yach Design Rules

The design rules for every Yach interface. They translate [PRODUCT.md](PRODUCT.md) into interface guidance; [AGENTS.md](AGENTS.md) is the implementation authority. Comps use illustrative data, and their counts, names and branch formats are not data contracts.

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
| **Gate** | The second half of a flow's pair; it does no work. It opens when the user opens it, or when the reviewers of a configured quorum vote yes once the flow finished; the user may also overrule it at any time. A "no" counts against the quorum — it withdraws that reviewer's possible approval — and only a policy that can no longer be satisfied holds the stage for the chief of staff to reconcile; it never closes the ticket by itself. |
| **Publication** | The ticket's optional last node, conventionally `publish`: it sends approved work out (pull request, push, release) with the pusher. No gate after it. |
| **Actor** | Who acts inside a flow: an interactive harness session, an agent, a script. Sessions are actors, never peer nodes. |
| **Todo** | A unit of tracked work, attached to a ticket, one of its flows or a node in a flow; its fields follow the project's todo schema (never "task" or "item"). |
| **Task** | A project's scheduled upkeep: a schedule bound to one flow, never a gate. Each firing spawns a job that succeeds or fails. Drawn as one pill with a clock icon. |
| **Sonya** | The chief of staff: one supervising agent across all of Yach. Quick steer always addresses her. |
| **Work** | The user's personal lab of processes, skills, tools and defaults, linked or templated per project. |
| **Workshop** | The user's personal Work lab: a space of its own, separate from projects and tickets, where the user's agents research and build flows, skills and processes, each with its own capabilities and access rights. Reached from the toolbar. The user and their research agents lead here; Sonya is reachable but not central (no pinned steer bar leading the space). |
| **Just do it** | The frictionless start on every project page: one flow with one interactive session, then one gate. The smallest valid ticket. |
| **Diff view / Review view** | The two lenses on any change: the commit, and Yach's record of how it was made. |
| **Continue in ▾** | The one link-out control: a split button to the harness (same session), editor or forge, with "Choose where Continue goes…". |

A ticket is a straight line of one or more stages, each a fixed (flow, gate) pair, optionally ending in one publication. Draw each flow and its gate as one unit, and publication as a distinct end mark. How users manage their tickets is their own business; teammates never act in another user's flows or open their gates.

## Surfaces

### Delivery dashboard

- **Project-led.** A selector row of 32px project buttons leads, each with one solid dot per ticket in flight, coloured by state. The selected project's masthead follows: logo tile (monogram when none is set), name, path and branch, then four figures — **Checks on this machine** (five marks, "N of 5 pass" naming any failing check), **Publishes to**, **Next task** and **Ahead of <base>**. "Readiness" is not used as a word, and the page never says "Ready to ship".
- **Tickets in three groups.** **Needs you** and **In flight** are draggable rows, reorderable within their group and kept across restarts; each row ends with **Open ticket**. **Recently landed** sits beneath them on a seven-day axis with one green mark per real landing.
- **Build box (Machine only).** One inset box docked above the status bar. **Choose a flow** and **Just do it** both keep the full entered text as the work instruction. The Agents workspace has no build box.
- **Unboxed status**: current fact, supporting wait or reason, quiet inspection action; a distinct visible action only when a person's move is due. A click on a row opens the ticket flyover.
- **Application chrome**: 24px on all four edges. The bottom status bar uses 12px text: stage cells with their legend, then **Agents**, **Machines** and **Identity** groups. There is no global orbit, no legend at the top and no hamburger navigator.
- **Agents workspace**: the same page with agents as the selector entries and no build box.
- Not dashboard directions: kanban (including phase bands), tables or accordion indexes, generic tiles, activity timelines.

### Project flyover

The project's own sidebar, openable from the project page or anything below it. Six accordion sections, one open at a time, Sonya pinned at the bottom: **Readiness, Changes, Machines, Actors, Network, Tasks.** Changes opens the River view.

### Project full pages

One shell for every project view: toolbar (← Dashboard · project · Workshop · **Just do it** as the only filled button · Commands ⌘K), the project title, six tabs in order **Now · Flows · River · Context · Terrain · Manage**, and Sonya's bar full width at the bottom. Now leads with what most needs you; Flows holds tickets and, below them, tasks; River is the change map with each change's Diff view and Review view; Context is what agents work from, proposed and learned; Terrain places work on machines and delivery ports; Manage is Sonya's briefing and the home for editing project values. Locked tabs stay visible but disabled, never hidden; each unlock is a once-only full-window moment with a numbered Bill.

### Ticket flyover

A full-height flyover for one ticket, always carrying its project. Tabs **Flows · River · Context · Terrain**; title with **Open chat**; a quiet **↑ project** link; the ticket's horizontal map as the navigator, with "You are here" on the current point and selected-point details below; Sonya's steer bar at the bottom. Flow details and gate details differ.

### Ticket full pages and canvases

The ticket full page uses the page-local toolbar, title, quiet ↑ project link, **Flows · River · Context · Terrain** tabs, Continue in ▾, stage strip and Sonya's bar. These form the fixed frame on the full page and flyover. The body below the strip is an agent-composed Rhai canvas, not a hard-coded rendition of the comps.

Scripts arrange Yach building blocks styled by the appearance owner; they cannot select colours, fonts or pixel sizes. Buttons invoke registered application, project or ticket commands. Scripts read built-in ticket facts and ticket values validated against project-defined JSON Schema slots. Without a script, show a plain no-layout state.

**Flyover rules:** full viewport height, flush top and bottom; deep work (plan review, findings adjudication) belongs on full pages, not in the flyover; **Open chat** beside the title goes to the session; **Quick steer** is a one-off message to Sonya, distinct from chat Steer.

### Chat

One chat for every ticket and flow.

- Tool-detail rail; page-local toolbar with ticket context; small, restrained titles.
- Compact session header (identity, activity, provider-advertised model/effort, rename/remove menu).
- Message actions: copy as Markdown, tool-call and thinking visibility. Tool rows expand; tables and images open full screen and return.
- Composer: input first; a footer **under** it with Commands, Subagents and Todos on the left and **Cancel / Send / Steer** on the right.
- Reading preferences: Color/Mono rendering, text/table/header scale, content width, line height, alignment, line-break handling, within the five typography sets.
- Subagent inspection is read-only.

### Settings and Keyboard Shortcuts

Page design lives in [config_ui/DESIGN.md](pkg/src/config_ui/DESIGN.md). The application menu and command palette stay.

### Launch splash

Shown while Yach starts and during first-touch checks; never a blank or flush-left screen. A page-local toolbar with the small yak mark and "Yach"; centred, the application spinner, then the title **Getting your workspace ready** and one plain line naming the current step (e.g. "Reconnecting Sonya to `opencode`…"), with no second spinner; along the bottom, a ruled strip of the startup steps marked done, current or upcoming. Every first-touch screen keeps the 48px page padding. Mock: `.impeccable/mocks/decision/splash/c2-fill.html`.

### Identity

- **Logo:** the Moderate-taper yak mark (masters in [03.shipped/](docs/design/03.shipped/)).
- **Bill, the "build is fine" yak,** is a character, never a logo.

## Visual system

**Every comp and brand asset is mastered in [docs/design/](docs/design/README.md) ([rules](docs/design/AGENTS.md)); the build reads brand assets through symlinks. Product comps that belong to a PRD live in that PRD.** Anchor every comp prompt on `03.shipped/`, the app dashboard and the chat first, and state the visual law below; never use an edited comp as a reference.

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
| Warning | Finished with a non-blocking issue | orange `#ff9e64` | small triangle |
| Waiting | On work, capacity or a queue; not on you | muted `#565f89` | hollow point + reason |
| Unavailable | Machine offline, peer unreachable | muted | dashed outline |
| Upcoming | Not started | purple `#bb9af7` on the dashboard | solid dot |

Blue also marks selection and primary actions. Records (overrides, passed-with-failures) take no hue: a signature glyph plus the signer in normal text. Flows are segments (pills), gates are points (diamonds). Green only ever means passed; yellow never means warning or running.

**Avatars** mark identities only (you, Sonya, pushers, the builder, known keys) and network peers. Checklists and machine rows stay plain; no decorative emoji.

### Typography

Five complete typography sets; default is **Lora / Nunito / Source Code Pro**.

| Set | Headings | Interface / metadata | Prose | Code / output |
|---|---|---|---|---|
| Default | Lora | Nunito | Nunito | Source Code Pro |
| Literata | Literata | Geist | Geist | Geist Mono |
| Geist | Geist | Geist | Geist | Geist Mono |
| Warm | Merriweather | Roboto | Roboto | Source Code Pro |
| Technical | Prompt | Prompt | Source Serif 4 | Fira Code |

- Quiet hierarchy: regular-weight titles 26px, sections 20px, groups 16px; interface 13px (line height 1.5), metadata 12px, reading 16px (line height 1.65). Desktop baselines; native scaling may grow them.
- Flow and gate names, commits and identifiers use the code face.

### Layout and spacing

- **No global top bar.** Pages use a page-local toolbar (back to Dashboard, title, breadcrumb, then right-aligned actions such as Workshop, Just do it, Commands ⌘K).
- Comfortable spacing: 48px total page gutter from the inner window edge, including the 24px chrome and status bar where present; 28px between sections, 24px between side-by-side fields. Terminal geometry is independent.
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

- **Phosphor regular**, monochrome: 16px in 32px controls, 20px for section identity. Visible labels for unfamiliar actions; accessible names for icon-only controls.
- Feedback fades and settles 2px over 160ms; menus fade over 120ms with a fast ease-out. Disclosures change layout immediately. No entrance animation, bounce, sound or shadows. Reduced motion removes decorative movement and keeps immediate state changes.
- **Application spinner — the filling yak.** Application-level waits (launch, reconnecting Sonya, first-touch checks) show the yak mark in the floating tone, filling bottom-to-top with the Active role. The fill level follows real step completion, never a timer. It is the only application-level spinner; small inline waits inside controls keep Kit's spinner.
- Errors and recovery stay inline; confirmations don't vanish on a timer; empty states are concise text plus an action.

## Do's and Don'ts

- **Do** compare genuinely different alternatives through the Impeccable decision flow, reviewed in the user's own browser; never auto-select.
- **Do** design every surface for flows and gates, with Lexomis as one example composition.
- **Don't** reopen agreed or shipped surfaces without an explicit decision.
- **Don't** show teammates inside the user's circle: they never run on the user's machines, open their gates or appear in Actors.
- **Don't** treat inherited source-application studies (reader, library, My Day, swallow brand) as Yach requirements.
- **Do** follow the product-and-design process reached from [PRODUCT.md](PRODUCT.md).
- **Do** anchor generated comps on the originals in [design anchors](docs/design/03.shipped/); **don't** chain edited comps as references.
