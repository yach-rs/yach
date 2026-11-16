---
title: 1015 Gates
description: Brainstorming for the four pieces a gate is still missing — policy beyond the two rules, attributing an agent's decision to the exact session, messaging approvals on demand, and how a declined gate shows.
roadmap_row: oh-yeah
depends_on: [1002, 1010]
type: guide
updated: 2026-11-15
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/product/overview/01.system/architecture.md
  - docs/product/overview/03.stories/0000-onboarding/oh-yeah.md
  - docs/engineering/architecture/gate-domain.md
  - docs/engineering/architecture/ticket-discuss-integration.md
  - docs/zarchives/early-iterations/orchestration.md
  - pkg/src/gate/messages.rs
  - pkg/src/gate/actor.rs
  - pkg/src/gate/types.rs
  - pkg/src/ticket_ui/strip.rs
  - pkg/src/project/canvas/builtins.rs
  - pkg/src/application_ui/labels/tickets_ui.rs
  - pkg/migrations/0065_gate_decision_signers.sql
  - ../aves/crates/corv/src/discuss/sessions.rs
  - ../aves/crates/corv/src/discuss/session.rs
  - ../aves/crates/tyto/src/permission_node.rs
---

**Roadmap row:** Oh yeah (scoped — the Oh yeah stories need gates that can name who may open them, show the requester what is being decided, and carry a decision back from the session that made it; the Workshop's Stages room is where gate policy is set). The declined gate's display is the one piece carried from 1002 Ticket system's OK row: the strip exists there, and its declined state is still undesigned, so the open questions travel with this PRD rather than being decided twice.

**Owner:** Yach. The backend is the existing Gate bus domain (`pkg/src/gate/`) and the Ticket domain's stage composition; the interface is the ticket strip and gate details in `tickets_ui/` and the canvas built-ins in `project/canvas/`; messaging approvals ride on Tyto's `PermissionNode` in Aves, and session attribution reaches Corv Discuss's worker tokens. No new bus domain is proposed.

## Purpose

A gate is the second half of every stage, and four things about it are still unfinished. Its rule is one of two switches, while the policy that should say who may open it, in what role and with how many signers is only a note in an archived draft. An agent's decision is recorded as "an agent did," because the session that acted cannot be named — every ordinary Corv Discuss session already holds a token of its own, but nothing carries that identity to the gate. Tyto's messaging approval could serve a gate on demand, and nothing says how. And a declined gate is a word in a strip, not a designed state.

This PRD gathers those four deferred pieces so they are named in one place, in the order they depend on each other: policy first, then attribution, then the messaging path, then the declined gate's face. It decides nothing; the open questions below are carried from the source PRDs.

## Requirements

### Gate policy beyond the two rules

1. **A gate's rule is a policy, not a switch.** Today `GateRule` has exactly two values — `FlowCompletes` and `FlowCompletesWithApproval` — and evaluation walks them in a fixed order, with a recorded override always winning ([gate domain architecture](../../../../engineering/architecture/gate-domain.md); 1002 Ticket system, Gate domain).
2. **The policy names who may open the gate, in what role,** including any author-exclusion rule (1002 Ticket system, design detail "Gates: policy"; [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), approval section).
3. **A policy can require a human,** and a delegated opener acts only inside its authority and only when it was intentionally given (1002 Ticket system, same design detail; [Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md), small team: "a delegated opener only when intentionally authorized").
4. **A policy can require several signers — a quorum.** One review or several independent ones is the user's choice, not a pipeline Yach imposes (1002 Ticket system, same design detail; [Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md), small team; [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), approval section).
5. **The requester is given the request:** the reviewer receives the request, the relevant changes and what verification did or didn't run ([Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md), small team).
6. **What the requester sees, and how an offline or delayed approval behaves, is an open product decision** carried from the archived draft and still open ([archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), approval section; 1002 Ticket system, Open questions).
7. **An approval waits for its declared opener, and a result never manufactures a gate** ([Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md), maintainer).
8. **The policy says who may open; the signature that proves it is a separate concern** and stays with 1005 Machine (1002 Ticket system, design detail "Gates: signed opening"; 1005 Machine).

### Attributing an agent's decision to the exact session

9. **Current fact: a decision records only its origin.** `DecisionSigner` is `User` or `Agent`, an origin label rather than a cryptographic signature, and migration 0065 mapped the legacy `unsigned` rows to `agent` ([gate domain architecture](../../../../engineering/architecture/gate-domain.md); [`pkg/src/gate/types.rs`](../../../../../pkg/src/gate/types.rs); `pkg/migrations/0065_gate_decision_signers.sql`).
10. **Current fact: every ordinary Corv Discuss session already has an identity of its own.** Each session is issued a delegated worker JWT with a unique `jti`; a flow-node session reuses its node's token instead, and Sonya runs on the same primitives as everyone else, so her sessions are ordinary Discuss sessions too ([`../aves/crates/corv/src/discuss/sessions.rs`](../../../../../../aves/crates/corv/src/discuss/sessions.rs); [`session.rs`](../../../../../../aves/crates/corv/src/discuss/session.rs); [ticket–Discuss integration](../../../../engineering/architecture/ticket-discuss-integration.md); ORCH-05b).
11. **Current fact: Gate never sees that token.** Bus admission verifies the JWT and forwards a projection of issuer, subject and capabilities — the `jti` is not part of it — and the raw token is consumed before a request reaches a domain adapter; the generated router hands the actor the payload alone ([`../aves/crates/aves/src/auth/types.rs`](../../../../../../aves/crates/aves/src/auth/types.rs); [`event_bus.rs`](../../../../../../aves/crates/aves/src/bus/event_bus.rs); [`pkg/src/gate/messages.rs`](../../../../../pkg/src/gate/messages.rs); [`pkg/src/gate/actor.rs`](../../../../../pkg/src/gate/actor.rs)).
12. **Current fact: Corv does not publish the token-to-session mapping.** Discuss keeps the worker's `jti` internally and revokes it on terminal paths; no public lookup maps a token to the session that holds it ([`../aves/crates/corv/src/discuss/sessions.rs`](../../../../../../aves/crates/corv/src/discuss/sessions.rs)).
13. **What is wanted: an agent's decision says which session made it,** so the record answers "who opened this gate?" at the level of the session that acted and not only "an agent did" (1002 Ticket system, Gate domain: overrides and approvals are recorded with their signer; [Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md), small team: "never imply an approval that didn't happen").
14. **Attribution is not authority.** Naming the session says who acted; whether that session was allowed to act still comes from the gate's policy (1002 Ticket system, design detail "Gates: policy").
15. **The delivery is a change in Aves and Corv, not only in Yach.** How the verified token identity reaches Gate, and how the mapping is exposed, is decided at implementation below.

### Messaging approvals on demand

16. **Tyto's `PermissionNode` already carries an approval over a messaging channel.** It is a Flow node that sends one permission request to a messaging destination with a decision deadline, and settles it when the matching callback arrives: approved, denied or expired ([`../aves/crates/tyto/src/permission_node.rs`](../../../../../../aves/crates/tyto/src/permission_node.rs)).
17. **A gate may serve a messaging approval on demand; it does not become one.** Tyto does not define gates (1002 Ticket system, design detail "Gates: messaging approvals on demand").
18. **Yach reuses Tyto's Slack and Telegram approval where it fits, without claiming a native Yach approval surface exists** ([Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md), maintainer, product obligations).
19. **The decision that arrives over messaging enters the same gate policy and the same evidence as any other decision.** A pending request waits without blocking unrelated work and stays distinguishable from a wait on work (1002 Ticket system, design detail "Gates: asynchronous"; [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), APPROVAL-03; [DESIGN.md](../../../../../DESIGN.md), principle "Show the truth").
20. **The messaging request carries what the requester would get in Yach,** and who that requester is stays an open question below.

### Declined gates and declined approvals

21. **A decline ends the ticket's work there.** Nothing after the gate runs, publication included, and the workspace is tidied; the job that just ran has already landed, so the decline and everything before it stay on the record (ORCH-05; 1002 Ticket system, Gate domain).
22. **Current fact: the strip already says "Declined."** The gate point and the stage row carry "× Declined", a stage that never started reads "○ Not started · declined", and canvas scripts receive a `declined` gate state ([`pkg/src/ticket_ui/strip.rs`](../../../../../pkg/src/ticket_ui/strip.rs); [`pkg/src/project/canvas/builtins.rs`](../../../../../pkg/src/project/canvas/builtins.rs); [`pkg/src/application_ui/labels/tickets_ui.rs`](../../../../../pkg/src/application_ui/labels/tickets_ui.rs)).
23. **What is not decided is the form.** Every state in the visual system has a form as well as a colour — a ringed point for an approval, a dot for a decision — and a decline has none: today's "×" is the same cross the strip already uses for a failed stage ([DESIGN.md](../../../../../DESIGN.md), "Color").
24. **A decline is a decision, never a wait.** It ends work; it is not a request for the user and never reads as one ([DESIGN.md](../../../../../DESIGN.md), principle "Show the truth"; 1002 Ticket system, Gate domain).
25. **Declined-approval behaviour is not covered by the comps,** and how a declined gate renders on the strip, how the message is composed and where it lands in River are left to implementation (1002 Ticket system, screen designs and "Decided at implementation").

## Out of scope

- **Cryptographic signing of gate decisions:** approval payloads, node types, signing keys, policy storage and synchronization (1002 Ticket system, Out of scope; [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), APPROVAL-01…06; 1005 Machine).
- The chief of staff's key derivation and her authority to reshape a ticket's flows: 1005 Machine and 1002 Ticket system.
- Machines, Terrain and the Workshop's own screens: 1010 Workshop and 1012 Refined Workshop.
- The Diff and Review lenses, the record's shape and the canvas host API: 1014 Diff and Review views.
- Writing the user's default canvas scripts: 1003 Onboarding sequences.
- What flows do inside themselves: 1001 Application readiness and 1002 Ticket system.
- Publish flows, external-destination pushers and the Yach pusher: 1007 Publishing.
- Corv's own session recovery and Aves' token lifecycle: the Aves and Corv domains.

## Decided at implementation

- Whether the Gate domain owns the policy contract or sits behind a separate policy service (1002 Ticket system, "Decided at implementation").
- The policy's fields, its storage and how a stage's policy is chosen.
- How the verified token identity reaches Gate, and how Corv exposes the token-to-session mapping (this PRD, "Attributing an agent's decision to the exact session").
- How the messaging request is composed, and how the decision that arrives is bound to the stage's execution (this PRD, "Messaging approvals on demand").
- How a declined gate renders on the strip, how the decline message is composed and where it lands in River (1002 Ticket system, "Decided at implementation").
- The shape of a gate's history entry once a decision carries more than an origin label.

## Open questions

- Whether policies can require multiple signers or roles, and whether some decisions require a human (1002 Ticket system, Open questions; [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), approval section).
- What a requester sees, and how offline or delayed approvals behave (1002 Ticket system, Open questions; [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), approval section).
- Whether approval attaches to a whole graph or to each flow node, and how Sonya acts on flow approval for the user and how unapproved flows are handled (ORCH-04; 1002 Ticket system, Open questions).
- Which decisions a messaging approval may carry, and whether it may ever decline rather than only approve.
