---
title: 1018 Project sharing
description: Brainstorming for sharing a project's work with teammates, the project chain that would make it possible, and editing project values in Manage.
roadmap_row: aha
depends_on: [1004, 1006, 1007]
type: guide
updated: 2026-11-15
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/product/overview/01.system/about.md
  - docs/product/overview/03.stories/0000-onboarding/aha.md
  - docs/product/overview/03.stories/0000-onboarding/oh-yeah.md
  - docs/engineering/architecture/project-domain.md
  - docs/engineering/architecture/publishing-domain.md
  - docs/engineering/architecture/machine-pairing-and-removal.md
  - docs/engineering/guides/publishing-setup.md
  - docs/zarchives/early-iterations/orchestration.md
  - pkg/src/publishing/providers/yach_share.rs
  - pkg/src/project/canvas_context.rs
  - pkg/src/project/workspace/recipient.rs
  - pkg/src/ticket_ui/project_view.rs
  - pkg/content/agents/chief-of-staff.md
  - ../aves/crates/aves/src/coordination/chain.rs
  - ../aves/docs/architecture/aves/coordination-domain.md
---

**Roadmap row:** Aha (scoped — the Aha story "Review and return fixes" for the small team needs one teammate connected and the work selected for sharing, and the Aha row's Connect skill is where a machine, a pusher or a person is brought in. The Manage half of this PRD carries editing project values, which 1004 Project system parked in the same row.)

**Owner:** Yach. The interface is the project page's Manage tab and the project flyover's sections (`pkg/src/ticket_ui/`), and the project values themselves are the Project domain's record, slot catalogue, permission sets and canvas scripts (`pkg/src/project/`); the sharing pusher is the Publishing domain's `YachShare` node (`pkg/src/publishing/`); the chain is Aves' Coordination domain, and the content encryption and recipients are Aves' Machine operations. No new bus domain is proposed.

## Purpose

Three project things are unfinished, and they are the same piece of work seen from three sides. **Sharing with teammates** is tabled twice over and has no interface; the pusher that would carry it exists and refuses. **Project chains** do not exist: Yach registers Aves' Coordination domain but binds no project to a chain, the one chain that instance can host is not initialized, and the scope that once included project chains was cut. **Editing project values in Manage** was promised by the design, named by the project PRD and parked there with no design. The chain is the membership source the pusher refuses without; the sharing interface is where the user would use it; Manage is the conversation in which the project's own values are edited. This PRD names the three together so they are not decided apart. It decides nothing.

## Requirements

### Sharing with teammates

1. **Sharing with teammates is tabled, in two places.** 1004 Project system lists "Sharing with teammates: tabled" under Out of scope; 1003 Onboarding sequences lists "The sharing interface behind the small team's Aha (a first design only; sharing is tabled)".
2. **The Aha story that needs it is the small team's "Review and return fixes"** (Connect, Bill 02c): "connects one teammate (known by their key, outside the user's circle) and selects the work to share. A Yach pusher shares the ticket's story, encrypted for the teammate's approved machines". Its trust to earn: "make the recipient's access and authority visible; distinguish an unverified fix from a completed one. The sharing interface is a first design" ([Aha stories](../../../overview/03.stories/0000-onboarding/aha.md)).
3. **The Oh yeah continuation is "Bring someone into the creative loop"** — the colleague "gets read rights to the ticket's record and loads it from its Parquet files and decoding schemas, even though none of it ran on their machine. Feedback returns to the ticket; the colleague never runs anything on the builder's machines or opens their gates, and isn't automatically a mandatory reviewer" ([Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md)).
4. **Current fact: the pusher exists and always refuses.** `YachShare` reports `UnavailableReason::ProjectChainUnavailable` from `facts`, and its `push` returns `OperationStatus::Failed` with an `ItemCategory::Unavailable` item whose summary is the project-chain-unavailable label; it never fabricates recipients ([`pkg/src/publishing/providers/yach_share.rs`](../../../../../pkg/src/publishing/providers/yach_share.rs); [publishing domain architecture](../../../../engineering/architecture/publishing-domain.md)).
5. **Current fact: the refusal reaches the project surface.** The project canvas context projects the YachShare profile with `"credential": "not_required"` and `"unavailable": "project_chain_unavailable"` ([`pkg/src/project/canvas_context.rs`](../../../../../pkg/src/project/canvas_context.rs)).
6. **Current fact: read rights exist only between the user's own paired machines.** The record-recipient path issues a wrap only to the controller of an existing delegation, bound to the requester and the authorized executor; there is no path to a person outside the user's circle ([`pkg/src/project/workspace/recipient.rs`](../../../../../pkg/src/project/workspace/recipient.rs)).
7. **Current fact: Sonya is told to say so.** The chief of staff's content states that YachShare "currently always fails because project-chain membership is not available yet; say so and never pretend it shares" ([`pkg/content/agents/chief-of-staff.md`](../../../../../pkg/content/agents/chief-of-staff.md)).
8. **Recipients come only from the project's chain,** and nothing substitutes for it. 1007 Publishing requires it and forbids the alternatives: "Do not invent manual recipients, user discovery, membership, or a replacement chain".
9. **What is shared is the ticket's story — intent, change and evidence — and not the workspace.** The Aha story says the teammate "gets intent, change and evidence together"; 1003 Onboarding sequences gives the small team "intent, change and evidence without workspace, machine or wider repo access".
10. **The teammate is outside the user's circle in every sense.** "Teammates never approve your gates or act inside your flows" (1004 Project system, screen designs); "Don't show teammates inside the user's circle: they never run on the user's machines, open their gates or appear in Actors" ([DESIGN.md](../../../../../DESIGN.md)).
11. **The interface has no home, and the two candidates disagree.** 1004 Project system: "Network shows your peer world: your machines and known, enabled public keys, including teammates. Sharing with a teammate still needs its own interface." 1012 Refined Workshop puts it in the Terrain room: "Sharing with teammates (what you share with someone known by their key, encrypted for their approved machines) loads alongside these screens. Tabled." Where it lives is left open.
12. **The user must see what the recipient can see and do, in people and actions.** "Show what the other person can see and do, without requiring the user to understand keys" ([Aha stories](../../../overview/03.stories/0000-onboarding/aha.md), "Review together"); "sharing is explained in terms of people and actions, including when shared work or a collaborator is unavailable" ([Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md)).
13. **Encryption for the recipient's approved machines is agreed in direction only.** The envelope-encryption direction and the hardware root key research in 1012 Refined Workshop are recorded there as "Research in progress — not an approved design" with "Do not implement against this page". They are a dependency of this half, not an approved spec.
14. **Sharing never invades the disk.** Everything it reaches is Yach's own directories and the project directory the user handed over ([PRODUCT.md](../../../../../PRODUCT.md)).

### Project chains

15. **Current fact: Yach registers Aves' Coordination domain but binds no project to a chain.** `pkg/src/backend.rs` registers `CoordinationDomain`; Yach uses Aves' coordination types (`MachineBound`, `MachineId`, `EncKey`, `PublicKey`, `SignedBody`, `DomainId`) for machine identity and bindings, and nothing ties a project to a chain.
16. **Current fact: one domain instance owns at most one active chain.** "Each domain instance owns at most one active chain, with retained predecessors" ([Aves Coordination architecture](../../../../../../aves/docs/architecture/aves/coordination-domain.md)); `create_genesis` refuses with `CoordinationError::NotImplemented` when the host already holds a domain, genesis validators, committed height, a regenesis or pending work, and `submit` refuses when there is no domain ([`../aves/crates/aves/src/coordination/chain.rs`](../../../../../../aves/crates/aves/src/coordination/chain.rs)).
17. **Current fact: the chain is not initialized at boot.** Coordination's start callback dispatches `StartServer`; without an initialized chain it returns an error and the callback only logs "coordination server start was not acknowledged" ([machine pairing and removal](../../../../engineering/architecture/machine-pairing-and-removal.md)).
18. **Current fact: project chains were cut from the 1005 and 1006 scope.** The 2026-11-12 machine-coordination reconciliation record states that the user removed the requirements for "simultaneous personal/project-chain hosting" and that "No replacement Yach chain runtime, store or topology is authorized"; the project-chain execution admission was retired with "No replacement chain or local transaction subsystem".
19. **What 1006 Coordination still asks for:** project collectives, one project able to have several connected chains — the collective and the personal chains of the people working on it — and the open questions "Collective membership policy: which paired machines join which chains, and how" and "How read rights to another party's record are granted (per ticket record, per project)" ([ORCH-10f](../../../../zarchives/early-iterations/orchestration.md)).
20. **1007 Publishing keeps both the dependency and the refusal:** "Yach recipients come only from the project's chain. Until that membership source is available, the node returns an explicit unavailable result." Its Out of scope lists project-chain infrastructure.
21. **The chain is where membership lives, so it goes with sharing.** The membership source the pusher refuses without is the same thing sharing needs; they are one piece of work, not two.
22. **Collective machinery stays invisible unless the user asks.** "Like all collective machinery, it stays invisible unless the user asks to see it" ([ORCH-05c](../../../../zarchives/early-iterations/orchestration.md)); "Peer-to-peer and collective machinery is discoverable when wanted, never forced into routine interaction and never hidden" ([DESIGN.md](../../../../../DESIGN.md)).
23. **Contradiction to resolve, not to paper over:** the durable overview still says "Projects can connect collective chains to bring teammates in" ([about](../../../overview/01.system/about.md)), while the reconciliation removed simultaneous personal/project-chain hosting, 1007 lists project-chain infrastructure as out of scope, and the Aves instance can hold only one active chain.

### Editing project values in Manage

24. **The design says Manage is the home.** "Manage is Sonya's briefing and the home for editing project values" ([DESIGN.md](../../../../../DESIGN.md)).
25. **1004 Project system names the same place and the same limits:** "Manage is a conversation with Sonya about the project, the planned home for editing project values (machines, actors, delivery), never the Workshop."
26. **And parks it:** "Editing project values: parked as a Manage conversation; no design" (1004 Project system, Out of scope). The archived orchestration draft agrees on the place: "Project values (machines, actors, delivery, per-project overrides) are edited on the project's screens, through Manage" ([ORCH-04](../../../../zarchives/early-iterations/orchestration.md)).
27. **Current fact: Manage is Sonya's chat and nothing else.** The project view's Manage tab renders the chat, a loading state, a retry and a "provider required" state; there is no project-value editing surface ([`pkg/src/ticket_ui/project_view.rs`](../../../../../pkg/src/ticket_ui/project_view.rs)).
28. **Current fact: the project values that exist are project-scoped and typed.** The Project domain owns the project record (`id`, `name`, `root_path`, `created_at`), the slot catalogue (`ProjectSlotDefinition { name, schema }`, validated offline), the permission-set catalogue (`ProjectPermissionSet { id, name, created_at }`) and the two-layer canvas script store, whose project row wins over the global default ([project domain architecture](../../../../engineering/architecture/project-domain.md)).
29. **Current fact: the route into Manage from setup is missing.** "Readiness and Actors 'Choose' has no route into Manage (review A2, unfixed); a project-scoped `OpenManage` command is not registered" ([publishing domain architecture](../../../../engineering/architecture/publishing-domain.md)); 1007 Publishing requires that "Setup starts at Readiness or Actors (Choose), through Sonya in Manage".
30. **Editing is a conversation, not a form.** 1004 Project system parks it "as a Manage conversation"; the Workshop is never the home of project values (1004 Project system; 1010 Workshop: "Project screens manage the project … project values edited through Manage").
31. **A project value stays the project's.** Work is personal and never becomes project policy or another user's configuration (1010 Workshop); items and metadata use project-defined JSON Schema slots ([PRODUCT.md](../../../../../PRODUCT.md)).
32. **Editing a value never touches the disk.** It changes what Yach knows about the project; it never searches, scans or reveals anything outside the project directory the user handed over ([PRODUCT.md](../../../../../PRODUCT.md)).
33. **Which values come first is open.** 1004 Project system names machines, actors and delivery, plus per-project overrides; the flyover's Machines, Actors and Network sections show the same things, and the Terrain tab and the flyover's machine sections belong to 1005 Machine.

## Out of scope

- The Yach pusher's node kinds, credential custody, provider registry and durable outcomes: 1007 Publishing.
- Gate policy, agent-decision attribution and messaging approvals: 1015 Gates.
- The Diff and Review lenses, and reading a teammate's records across chains: 1014 Diff and Review views.
- The Workshop's rooms, researchers and refined screens, including where sharing defaults are tuned: 1010 Workshop and 1012 Refined Workshop.
- The personal chain's reconcile-or-retire, machine pairing and removal: 1005 Machine and 1006 Coordination.
- Envelope encryption's construction, the hardware root key design and its security review: 1012 Refined Workshop's hardware root keys research.
- The first touch of Manage and the unlock machinery around it: 1003 Onboarding sequences.
- The project's ticket and task views: 1004 Project system.

## Decided at implementation

- Where a project's chain binding lives, how it is created, and how the Aves instance's single active chain is used for it.
- Whether the membership read is a Project-domain fact or a Publishing-domain one, and how the pusher consumes it.
- How the sharing interface is reached from a project, and what it shows about a recipient.
- Which project values Manage can edit, and how a conversation changes one.
- The Manage conversation's commands, and how an edited value is confirmed and shown afterwards.
- How an unavailable recipient, an offline teammate and a revoked key are worded.

## Open questions

- How read rights are granted — per ticket record, per project — and how the agreed record schema relates to the validator-governed project spec (1006 Coordination; ORCH-10f).
- Collective membership policy: which paired machines join which chains, and how (1006 Coordination).
- How a shared record appears in River, and who sees what about a teammate's work (ORCH-10f; 1014 Diff and Review views).
- How a recipient is identified and reached without inventing user discovery or a manual recipient list (1007 Publishing).
- Whether sharing stays a pusher destination or becomes a first-class project surface (1004 Project system; 1012 Refined Workshop).
- Which project values Manage edits first, and whether the flyover's own sections keep an edit path (1004 Project system; 1005 Machine).
- Whether a teammate who does not use Yach is served by the shared record or by a conventional diff and summary ([Aha stories](../../../overview/03.stories/0000-onboarding/aha.md); [Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md)).
