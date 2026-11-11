---
title: Yach Architecture
description: Product architecture and proposed domain ownership across Yach, Aves, and Corv, with application integration and build-PRD boundaries.
weight: 2
---

What we build technically, and who owns it. Each build PRD carries its release row, dependencies and detailed requirements.

## Domains by owner

| Owner | Domain | Proposed work |
|---|---|---|
| Yach | **Ticket** (new) | 1–5 stages (a flow and its gate, run whole on one machine), then an optional publication; items; tasks as timers that spawn jobs; each job is Created, then Landed or Cancelled |
| Yach | **Gate** (new) | Opens on the preceding flow's completion, an approval, or a signed override: the user's (irrevocable) or the chief of staff's (revocable); no technical work |
| Yach | **Workshop** (new) | Backend of the Workshop (the personal Work lab): five rooms, one researcher per room, proposed tweaks. Some parts sit with the Config domain and Machine domain pairing; boundary open |
| Yach | **Publishing** (new) | Publication flows and credential-holding pushers for external destinations; builds before Machine and Coordination |
| Aves | **Machine** (new) | Machine identity, user authorization, pairing ceremony, capacity, user-record envelope encryption |
| Aves | **Coordination** (new) | Personal chain from first use (reconcile or retire on pairing) and project collectives, over iroh; registers each job's state on the chain, pointing at its content in iroh |
| Yach | **Encrypted sharing** (Coordination delivery) | Yach pusher shares selected work and ticket records with approved recipient machines, using Machine's envelope encryption and Publishing's publication flow |
| Aves | **Flow** (changed) | App-controllable takeoff (prepare the workspace before the first tick) and landing (settle and record after the last tick or a timeout; only work survives; never publishes). Defaults unchanged; checks machine capacity at node start |
| Aves | **Auth** (changed) | Narrows to tokens, admission and capability checks |
| Corv | **Discuss** (changed) | Harness sessions with one controller, Yach tools via MCP, permissions per flow, continuity |
| Corv | **Decide** (new) | Decision nodes: typed questions answered by decision models from several providers with their own API keys, every decision recorded; always separate from Discuss |

**Shipped and unchanged:** Aves Config, Aves Scripts (the Aves Tasks domain, not user-facing project tasks), Kea Knowledge and Tyto Messaging. Flow, Auth and Discuss are shipped too, and change as above.

## Application integration

- Everything runs in one process on one Tokio runtime and one typed bus; no parallel runtime and no duplicate consensus implementation.
- Register the Ticket domain's node types (flow, gate, publication) and user-defined ticket metadata, and a separate Gate domain, in the existing runtime and bus.
- Extend typed broadcasts and runtime-owned bridges for live ticket and execution snapshots, lifecycle observations and pending decisions, with bounded retention and explicit lag handling; exact types are open.
- Connect the project and ticket screens to live state and their Discuss sessions; add configuration for approved machines, capabilities, workspaces and gate choices as the contracts become clear.
- Extend Aves Flow and Auth, and Corv Discuss, only after verifying their current APIs and keeping their ownership boundaries.
- Today Lexomis content is not registered (Yach injects an empty `AssetLibrary`) and the delivery dashboard is fixture-backed; nothing here implements or authorizes live integration. Yach's application database is `<config_dir>/yach.db` (1001 Application readiness); owner-local migrations from `readiness` and `workspace` share the queue in `utils/database.rs`.
