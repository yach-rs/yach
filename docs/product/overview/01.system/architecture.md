---
title: Yach Architecture
description: Product architecture and proposed domain ownership across Yach, Aves, and Corv, with application integration and build-PRD boundaries.
weight: 2
---

What we build technically, and who owns it. Each build PRD carries its release row, dependencies and detailed requirements.

```text
+----------------------------------------------------+    ORCHESTRATOR: Yach
|                    ORCHESTRATOR                    |    one ticket -> many sessions
|                                                    |
| agents, instructions, skills, automations          |
+----------------------------------------------------+
            |                           |                 Corv Discuss over ACP
            |                           |
+------------------------+  +------------------------+    HARNESS: yours (OpenCode first)
|        HARNESS         |  |        HARNESS         |    one session -> many calls
|                        |  |                        |
| code, environment,     |  | code, environment,     |
| memory, tools          |  | memory, tools          |
+------------------------+  +------------------------+
            |                           |
       +----+-------------+-------------+----+            any harness can call any model
       |                  |                  |
+--------------+   +--------------+   +--------------+    MODEL: your providers
|    MODEL     |   |    MODEL     |   |    MODEL     |    one call -> one answer
|              |   |              |   |              |
| intelligence |   | intelligence |   | intelligence |
| logic        |   | logic        |   | logic        |
| ability      |   | ability      |   | ability      |
| talent       |   | talent       |   | talent       |
+--------------+   +--------------+   +--------------+
```

## Domains by owner

| Owner | Domain | Proposed work |
|---|---|---|
| Yach | **Ticket** (new) | One or more stages (a flow and its gate, run whole on one machine), then an optional publication; items; one session and one session directory per flow in Yach's own directories; tasks as timers that spawn jobs; each job is Created, then Landed or Cancelled |
| Yach | **Project** (changed) | jj workspaces: each flow in its own worktree, each item in its own commit naming the item and its decisions; the user's checkout is never touched. Project and ticket tabs are agent-written canvases over Yach building blocks and registered commands |
| Yach | **Docs** (new) | Runs Kea over the project's docs for tagging, cross-checks and semantic search, and seite to serve them; gathers docs into agent context through their frontmatter |
| Yach | **Gate** (new) | Decides whether a stage's gate is open: a configured quorum of reviewer roles voting yes once the work finished, or the user opening it; the user may also overrule it at any time. No technical work |
| Yach | **Workshop** (new) | Backend of the Workshop (the personal Work lab): five rooms, one researcher per room. Researchers read finished tickets and propose evidence-linked process changes (caching, dropping unused steps, fixing flaky setup, model routing) that the user approves, changes or dismisses. Some parts sit with the Config domain and Machine domain pairing; boundary open |
| Aves | **Machine** (new) | Machine identity, user authorization, pairing ceremony, capacity, user-record envelope encryption; builds first |
| Aves | **Coordination** (new) | Personal chain from first use (reconcile or retire on pairing) and project collectives, over iroh; registers each job's state on the chain, pointing at its content in iroh; finished sessions move to a content-addressed archive off the hot path, kept in full and searchable from the ticket that produced them; lost-machine recovery from the retained machines |
| Yach | **Publishing** (new) | Publication flows and credential-holding pushers for external destinations, plus the Yach pusher sharing selected work, ticket records and archived sessions with approved recipient machines using Machine's envelope encryption; builds after Machine and Coordination |
| Aves | **Flow** (changed) | App-controllable takeoff (prepare the workspace before the first tick) and landing (settle and record after the last tick or a timeout; only work survives; never publishes). Defaults unchanged; checks machine capacity at node start |
| Aves | **Auth** (changed) | Narrows to tokens, admission and capability checks |
| Corv | **Discuss** (changed) | Harness sessions with one controller, Yach tools via MCP, permissions per flow, continuity |
| Corv | **Decide** (new) | Decision nodes: typed questions answered by decision models from several providers with their own API keys, every decision recorded; always separate from Discuss |

**Shipped and unchanged:** Aves Config, Aves Scripts (the Aves Tasks domain, not user-facing project routines), Kea Knowledge and Tyto Messaging. Flow, Auth and Discuss are shipped too, and change as above.

## Application integration

- Everything runs in one process on one Tokio runtime and one typed bus; no parallel runtime and no duplicate consensus implementation.
- Register the Ticket domain's stage and publication entries and user-defined ticket metadata, and a separate Gate domain, in the existing runtime and bus. A ticket carries no wrapper node kinds: each stage pairs an ordinary Aves child flow with a gate policy selection.
- Extend typed broadcasts and runtime-owned bridges for live ticket and execution snapshots, lifecycle observations and pending decisions, with bounded retention and explicit lag handling; exact types are open.
- Connect the project and ticket screens to live state and their Discuss sessions; add configuration for approved machines, capabilities, workspaces and gate choices as the contracts become clear.
- Extend Aves Flow and Auth, and Corv Discuss, only after verifying their current APIs and keeping their ownership boundaries.
- Yach's application database is `<config_dir>/yach.db` (1001 Application readiness); every numbered migration lives in `pkg/migrations/` and runs from the single queue in `utils/migrations.rs`.
