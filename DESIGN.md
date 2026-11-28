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

Interfaces use these words; engineering terms such as "BT", "behavior tree", "lane" and "phase" never appear in the UI. "Job" appears only as a routine firing's identifier in detail, never as a standalone noun.

| Term | Meaning |
|---|---|
| **Project** | The user's connection to the outside world: repository and remote, where work ships and who publishes it, authorized machines, known keys, shared context. |
| **Ticket** | The user's home for one piece of work. Belongs to exactly one project. |
| **Flow** | A node that does work. Builds, checks and interactive sessions all happen in flows. Every flow is paired with the gate after it. Users name flows like GitHub Actions jobs (`plan`, `perform`); Yach suggests a name when unset. |
| **Gate** | The second half of a flow's pair; it does no work. It opens when the user opens it, or when the reviewers of a configured quorum vote yes once the flow finished; the user may also overrule it at any time. A "no" counts against the quorum — it withdraws that reviewer's possible approval — and only a policy that can no longer be satisfied holds the stage for the chief of staff to reconcile; it never closes the ticket by itself. |
| **Publication** | The ticket's optional last node, conventionally `publish`: it sends approved work out (pull request, push, release) with the pusher. No gate after it. |
| **Actor** | Who acts inside a flow: an interactive harness session, an agent, a script. Sessions are actors, never peer nodes. |
| **Task** | A unit of tracked work, attached to a ticket, one of its flows or a node in a flow; its fields follow the project's task schema (never "todo" or "item"). |
| **Routine** | A project's scheduled upkeep: a schedule bound to one flow, never a gate. Each firing spawns a job that succeeds or fails. Drawn as one pill with a clock icon. |
| **Sonya** | The chief of staff: one supervising agent across all of Yach. Quick steer always addresses her. |
| **Work** | The user's personal lab of processes, skills, tools and defaults, linked or templated per project. |
| **Workshop** | The user's personal Work lab: a space of its own, separate from projects and tickets, where the user's agents research and build flows, skills and processes, each with its own capabilities and access rights. Reached from the toolbar. The user and their research agents lead here; Sonya is reachable but not central (no pinned steer bar leading the space). |
| **Just do it** | The frictionless start on every project page: a ticket from the built-in Just do it phase set — one interactive session on the chosen harness in the project folder, then a gate the user opens. The set is editable in Workshop → Phases but never removed. The smallest valid ticket. |
| **Continue in ▾** | The one link-out control: a split button to the harness (same session), editor or forge, with "Choose where Continue goes…". |

A ticket is a straight line of one or more stages, each a fixed (flow, gate) pair, optionally ending in one publication. Draw each flow and its gate as one unit, and publication as a distinct end mark. How users manage their tickets is their own business; teammates never act in another user's flows or open their gates.

## Surfaces

### Delivery dashboard

- **Project-led.** A row of project tabs leads, each with one solid dot per ticket in flight, coloured by state, ending in a **+** tab that adds a project; the tabs drag into the user's own order, kept on this machine. **Open project** sits on the right. The selected project's masthead follows: logo tile (monogram when none is set), name, path and branch, then four figures — **Checks on this machine** (five marks, "N of 5 pass" naming any failing check), **Publishes to**, **Next routine** and **Ahead of <base>**. "Readiness" is not used as a word, and the page never says "Ready to ship".
- **Tickets in three groups.** **Needs you** and **In flight** segment the project's one ticket order, which is set by dragging on the project page's Work list and kept across restarts; dashboard rows are not draggable, and each ends with **Open ticket**. **Recently landed** sits beneath them on a seven-day axis, each ticket marked at the time it closed.
- **Build box (Machine only).** One inset box docked above the status bar. The entered text becomes the ticket's title. **Choose a phase set** creates a ticket from one of the project's linked phase sets; **Just do it** also keeps the text as its session's work instruction. The Agents workspace has no build box.
- **Unboxed status**: current fact, supporting wait or reason, quiet inspection action; a distinct visible action only when a person's move is due. A click on a row opens the ticket flyover.
- **Application chrome**: the app row on top (see [Layout and spacing](#layout-and-spacing)), no frame around the page, and the bottom status bar. The bottom status bar is slim, in metadata-size text: stage cells with their legend, then a **Project** group (the current page's project path in the code face and its branch with a git-branch icon; hidden on pages with no project), then **Agents**, **Machines** and **Identity** groups. There is no global orbit, no legend at the top and no hamburger navigator.
- **Agents workspace**: the same page with agents as the selector entries and no build box.
- Not dashboard directions: kanban (including phase bands), tables or accordion indexes, generic tiles, activity timelines.

### Project flyover

What needs you in one project, at a glance: openable from the project page or anything below it, and docked in Chat's sidebar from a chat's project chip with the shared rail header (project tile and name, full screen, close). One short page of shared rail rows, no tabs and no accordions: **Needs you**, **In flight** (each ticket's state mark, title and current fact; a click opens it), **This folder** (the checked-out branch with any uncommitted changes, and this machine), then **Next routine**. **Open project** and **New ticket** sit at the foot; everything else is one click away on the project page.

### Project full pages

One shell for every project view: one bar under the app row (dashboard icon | project identity — logo tile and name only; path and branch live in the status bar — on the left; tabs | **New ticket** · **Just do it** as the only filled button on the right), five tabs in order **Work · Context · Machines · Now · Manage**. Sonya lives in Manage, the project's own conversation; no tab carries a Sonya bar. Work holds tickets, then the change map (the workspace's branches, each named at its tip with the checked-out one marked), then routines last: tickets stay at the top, routines dock at the bottom above the status bar and fold away, and only the change map between them scrolls, painting its commits in chunks as the user scrolls; Work's ticket rows are the dashboard's shared ticket row; Context is what agents work from, proposed and learned; Machines places work on machines and delivery ports; Now is the user's own canvas: a Rhai canvas (`project.now`) that the user and their agents fill in, so Yach supplies only the frame and the themed blocks and never decides or critiques what it shows; Manage is Sonya's briefing and the home for editing project values, including **Workspace setup**: the commands from `.config/yach.toml` and `.config/yach.local.toml`, each approved by the user before it runs. Work and Manage are always open. A project always opens on Work; Now and Manage open only when asked for (first touch, a Sonya request). **New ticket** opens a dialog: title, then one of the project's linked phase sets by name (Just do it has its own button and is not offered; with only one set it is chosen without asking), and an optional publication at the end when one is linked; when the project folder has uncommitted changes, a quiet warning line says they won't be in the ticket. Create makes the ticket, launches its first phase and opens it. With no linked phase sets it points to the Workshop's Phases tab. Locked tabs stay visible but disabled, never hidden; each unlock is a once-only full-window moment with a numbered Bill.

**View bars.** Every page's own bar under the app row speaks one language: the trail (icons up a level) and the subject on the left; tabs, a divider, then actions on the right. Every tab — project and ticket views, Workshop rooms, Reports, the dashboard's projects and Chat's conversations — is the same Chat-style tab: full bar height, a 1px rule between tabs, the current tab marked by a tonal fill. Each view tab's icon carries its own hue — Now blue, Work green, Context yellow, Machines cyan, Manage orange — and Workshop tabs take the hue of the project tab they configure. Workshop tabs are one flat row, **Teams · Agents · Skills · Responses · Phases · Task lists · Task schemas · Global workbooks · Ticket workbooks · Publication · Context · Machines · Manage**, with no second row of segments; each tab's actions sit on the right just above its list. The Team tabs (green) assign agents to flows and hold reviewer roles, permission sets and saved responses; the Phases tabs (green) hold phases, each a flow and its gate with an optional publication at the end, the predefined task lists and task schemas, global and ticket workbooks, and Publication; Context (yellow) holds context sources; Machines (cyan) holds placement and delivery ports; Manage (orange) is the researchers' conversations, one at a time, switched by a row of researcher tabs, with that researcher's suggestions in the strip above the chat. It opens on the last viewed room, or Team if none; Manage opens on the researcher for the last room. The Workshop has no Sonya panel; Sonya manages the team, and Unlock all asks her from the app-level conversation. Tab hues mark place, not state. The dashboard's project tabs and Chat's conversation tabs sit on the left, since they pick the subject; readouts never sit in a bar. Comps: [2026-11-22-view-bars](docs/design/02.agreed/product/2026-11-22-view-bars/).

**Routines.** In Project → Work, **New routine** creates a scheduled copy of an existing flow. The schedule belongs to that project, not to the Workshop.

Built-in agent projects reuse the agent's durable conversation in Manage: **Sonya** opens the app-wide conversation, and each researcher opens the same conversation as Workshop Manage. These conversations cannot be removed from the Chat menu.

### Ticket flyover

A full-height flyover for one ticket, always carrying its project. Tabs **Work · Context**; title with **Share**; a quiet **↑ project** link; the ticket's horizontal map as the navigator, with "You are here" on the current point and selected-point details below. A ticket has no Sonya conversation of its own; its reconciliation briefs and Ask Sonya go to the project's Sonya. Flow details and gate details differ: a selected flow also shows where it runs (machine, certification, **Move to**). River and Terrain stay project views; a ticket has no tabs for them. The flyover's Work tab shows the selected stage's task graph vertically.

### Ticket full pages and canvases

The ticket full page uses one bar under the app row — dashboard and project icons, project identity (tile and name) | renameable title on the left; **Work · Context** tabs | Continue in ▾ · Share on the right, with no Workshop link — then the phase strip. A selected flow's details open its own session (**Open chat**). On the full page, Work shows the selected stage's task dependency graph (horizontal) after the canvas, then ends with **Upcoming phases**: the phases that have not started, which can be added from linked flows, reordered or removed, then saved together. A closed ticket's Work ends instead with **Reopen ticket**, which adds the built-in Just do it phase after the last gate and starts it, then **Archive ticket** when the ticket completed, published or was cancelled. An active ticket's Work ends with **Cancel ticket**, which stops any running work and closes it as cancelled after a confirmation. Archiving hides the ticket from all lists and permanently removes its own chats from Yach. The rest of the ticket history is retained read-only. Ticket rows on the dashboard and the project's Work list are one shared row: the flow track right-justified so every row's final gate or publication mark lines up in one column, then exactly two buttons — the top two that apply, ranked Approve setup, Approve, Give direction, Start, Open ticket, Open chat, Reopen, then Inspect last (it only repeats the row click) — then **⋯** holding everything else; Continue in is always an accordion row in ⋯, and Archive and Cancel ticket appear only there. Rows carry no status sentence; the current fact is the hover on the current flow. These form the fixed frame on the full page and flyover. The body below the strip is an agent-composed Rhai canvas, not a hard-coded rendition of the comps.

Scripts arrange Yach building blocks styled by the appearance owner; they cannot select colours, fonts or pixel sizes. Buttons invoke registered application, project or ticket commands. Scripts read built-in ticket facts and ticket values validated against project-defined JSON Schema slots. Without a script, show a plain no-layout state.

**Stage tasks.** The flyover's Work tab and the full page's Work tab show the selected stage's task graph; Workshop Phases → Tasks holds the schema and list editors and the phase Tasks disclosure. Comps: [2026-11-23-stage-todos](docs/design/03.shipped/product/2026-11-23-stage-todos/).

**Flyover rules:** full viewport height, flush top and bottom; deep work (plan review, findings adjudication) belongs on full pages, not in the flyover; the ticket's supervisor is the project's Sonya, not a separate chat button.

### Chat

One chat for every ticket and flow.

- Tool-detail rail; page-local toolbar with ticket context; small, restrained titles.
- Compact session header (identity, activity, provider-advertised model/effort, rename/remove menu).
- Message actions: copy as Markdown, tool-call and thinking visibility. Tool rows expand; tables and images open full screen and return.
- Composer: input first; a footer **under** it with Commands and Subagents on the left and **Cancel / Send / Steer** on the right. The composer has no Tasks control.
- Stage overview: a **Tasks** action after Approve opens the stage's tasks in the supplemental rail: plan, progress and dependencies.
- Reading preferences: Color/Mono rendering, text/table/header scale, content width, line height, alignment, line-break handling, within the five typography sets.
- Subagent inspection is read-only.
- **After Approve.** Only the band between the info bar and the status bar moves; the app row, tab bar, info bar and status bar stay put. What leaves slides up, what arrives slides down from above, exits faster than entrances; reduced motion cross-fades. When the approved gate was the ticket's last, Bill (a random scene) sits centred with "<ticket> is done.", the phase count, then **Dismiss** and **Close tab**. Otherwise the filling yak shows the real steps (gate opened, phase started, and for a chat phase its session ready) along a ruled strip. A chat phase then slides in, in the same tab, titled as if opened from the ticket; an automated phase or the publication brings "Bill is working on <phase>." with the same two buttons. A failed launch stops the yak on that step with the ticket's reason and **Dismiss**. Dismiss slides the previous chat back; the session stays open. Comp: [2026-11-26-approve-moment](docs/design/02.agreed/product/2026-11-26-approve-moment/).

### Settings and Keyboard Shortcuts

Page design lives in [config/DESIGN.md](pkg/zeus/src/config/DESIGN.md). The application menu and command palette stay.

### Launch splash

Shown while Yach starts and during first-touch checks; never a blank or flush-left screen. A page-local toolbar with the small yak mark and "Yach"; centred, the application spinner, then the title **Getting your workspace ready** and one plain line naming the current step (e.g. "Reconnecting Sonya to `opencode`…"), with no second spinner; along the bottom, a ruled strip of the startup steps marked done, current or upcoming. Every first-touch screen keeps the full-page gutter. Mock: `.impeccable/mocks/decision/splash/c2-fill.html`.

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
| Delegated | Only a chat's subagents are working; its own agent is done | magenta `#bb9af7` | solid dot + "N subagents working" |
| Passed | Check or flow finished green | green `#9ece6a` | check |
| Failed | Check or flow finished red | red `#f7768e` | cross |
| Warning | Finished with a non-blocking issue | orange `#ff9e64` | small triangle |
| Waiting | On work, capacity or a queue; not on you | muted `#565f89` | hollow point + reason |
| Unavailable | Machine offline, peer unreachable | muted | dashed outline |
| Upcoming | Not started | purple `#bb9af7` on the dashboard | solid dot |

Blue also marks selection and primary actions. Records (overrides, passed-with-failures) take no hue of their own: an override reads as passed, with a signature glyph plus the signer in normal text. Every stage surface — dashboard and project rows, the chat overview, the status bar and the ticket strip — takes its state and colour from one shared classifier, so a flow or gate reads the same everywhere. Flows are segments (pills), gates are points (diamonds). Green only ever means passed; yellow never means warning or running.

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

- Quiet hierarchy: regular-weight titles, sections and groups stepping down in size; compact interface and metadata text; generous line height for reading. Native scaling may grow them.
- Flow and gate names, commits and identifiers use the code face.

### Layout and spacing

- **The app row.** One slim row on every page, flush to the window's top edge, inset tone with a 1px rule under it. Left: a hamburger, a divider, then the workspace switcher — six icon buttons (Machine, Chat, Terminal, Workshop, Agent Projects, Reports), the current one tonally highlighted, each with a tooltip. The default shortcuts are Ctrl+1 through Ctrl+6 in that order. Centre: empty; nothing marks where you are. Right, in order: a search icon that opens the command palette, a keyboard icon for Keyboard Shortcuts, a gear for Settings, then the user's small round avatar, which opens Myself. Pressing the hamburger turns it into a menubar in place (File · View · Tools, the registered menu sections), the switcher shifting right after it; a dropdown hangs under the active category and hovering switches categories. On Terminal the row follows the Terminal setting. Comps: [2026-11-21-app-row](docs/design/02.agreed/product/2026-11-21-app-row/).
- **No application frame.** Each workspace sets its own edges under the app row; pages keep a page-local bar for their own identity, tabs and actions, but no Commands button. Project and ticket bars lead with a dashboard icon that navigates back to the dashboard.
- Workspaces run full width: a side inset matching where Terminal's text starts, flush against the app row above and the status bar below, with no maximum width. Sections and side-by-side fields keep consistent spacing. Terminal geometry is independent.
- Flyovers are full viewport height; accordion sections have one open at a time with one-line summaries when collapsed.

### Surfaces and shapes

Linear — edges define roles; **no shadows**.

| Role | Treatment | Use |
|---|---|---|
| Canvas | Continuous background | Primary work and reading |
| Grouped | Unfilled, fine 1px rules | Lists, settings, sidebar rows |
| Inset | Darker, square, thin edge | Expanded details |
| Floating | Brighter, clear border, small corners | Menus, popovers, dialogs |

Selection uses a tonal background, not elevation.

### Components

- **Crisp instruments:** compact controls, small corners, darker inputs, outlined secondary buttons, filled accent primary buttons, quiet text actions.
- Visible keyboard focus, explicit disabled styling, inline errors tied to their fields. Text scaling grows controls rather than clipping.
- Use GPUI Kit for all native controls and overlays; no second component framework.

### Icons and motion — Gentle companion

- **Phosphor regular**, monochrome, slightly larger for section identity than in controls. Visible labels for unfamiliar actions; accessible names for icon-only controls.
- Feedback fades and settles briefly; menus fade quickly with a fast ease-out. Disclosures change layout immediately. No entrance animation, bounce, sound or shadows. Reduced motion removes decorative movement and keeps immediate state changes.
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
