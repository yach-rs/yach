---
title: 1007 Publishing
description: Designed publication flows and credential-holding pushers for sending approved work to forges and registries, and for encrypted sharing with Yach users.
roadmap_row: aha
depends_on: [1001, 1002, 1004, 1005, 1006]
type: guide
updated: 2026-11-12
references:
  - PRODUCT.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Designed (user, 2026-11-07; encrypted sharing returned from Coordination, 2026-11-12); product and design are happy with it, engineering hasn't signed off. Not implemented. Its surfaces are drawn in 1004 Project system's flyover comps (Actors and Readiness show each pusher, connected or "not chosen · Choose") and 1002 Ticket system's comps (the `publish ↗` end mark). A dedicated sharing interface remains tabled.

**Roadmap row:** Aha (GitHub for the solo builder and the open-source contributor; crates.io for the maintainer; encrypted Yach sharing for the small team).

**Owner:** Yach. The backend is the proposed **Publishing domain**, a domain of its own as gates are.

## Purpose

Publishing sends work to external destinations and to other Yach users: pushing, opening a pull request, releasing to a registry, or sharing encrypted work with a teammate. It happens only in a ticket's optional last node, after its last gate has approved the work, and only through a pusher that holds the destination's credential. Agents never hold that credential. This PRD builds the Publishing domain: the publication flow's behaviour, its external-destination pushers, and the Yach pusher for encrypted sharing.

Publishing builds last, after 1005 Machine and 1006 Coordination (user, 2026-11-12). Pusher credential storage is designed against Machine's user and machine keys in Aves Auth, and the publication's landing writes into the ticket record Machine already encrypts. External-destination publishing still works on one machine without pairing or a collective. Pusher setup uses 1004 Project system's Readiness, Actors and Manage surfaces.

## Requirements

1. **The publication entry is a regular Aves publish flow** dispatched as the ticket's optional last sequence entry: last only, at most one per ticket, no gate after it (the gate before it already approved the work), and the only entry that may hold a pusher's capability ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md)). 1002 Ticket system builds the placement and dispatch of that publish flow; this PRD builds the publish flows it calls and the pushers they run (user, 2026-11-10). The publication is not a wrapper Flow node kind — it is a distinct final Ticket sequence entry whose Aves publish flow is executed by the existing Flow runtime.
2. **It runs as a job with takeoff and landing like a flow,** and its landing appends its piece to the ticket's record like any job. Landing itself never publishes ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md)).
3. **Its actors are pushers, one per destination:** the GitHub pusher, the crates.io pusher and the Yach pusher to start. Each holds its destination's credential; agents never receive it, nor the Yach pusher's recipient secrets ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md)).
4. **A shepherding session may work the result through review on the destination** (for example fixing review comments until the PR lands on main). It acts only through the pusher, via Yach tools scoped to publication, and never holds the credential ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md); [ORCH-10c](../../../zarchives/early-iterations/orchestration.md)).
5. **Publication runs only after the gate before it opens.** A declined gate ends the ticket's work, so nothing is published.
6. **Each destination's outcome is recorded with attributable links,** with safe retry where the destination supports it.
7. **Connecting a pusher, the Yach pusher included, starts from the project flyover's Readiness or Actors ("Choose") and runs as a conversation with Sonya in Manage,** so the Ahas can connect one before the Workshop exists. The Workshop's Publication room tunes pushers later.
8. **Publication can send authorized work and prebuilt artifacts** to configured forges, registries or binary caches. Single-machine local work stays useful without any publication.
9. **The Yach pusher shares selected work and its ticket record with other Yach users** by adding their approved machines as recipients. It uses 1005 Machine's envelope encryption: content stays encrypted for the user, whose own key remains a recipient; sharing adds authorized recipients rather than making encryption a step or an actor ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md); [ORCH-10b](../../../zarchives/early-iterations/orchestration.md)).
10. **The Yach pusher follows the same publication boundary as every pusher:** it runs only after the preceding gate opens, never on landing; its outcome is recorded with attributable references and safe retry where supported ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md)).

## Design detail

- **Keep signing keys separate from upload credentials,** scope access to the authorized operation, and don't assume an agent workspace hides secrets.
- **GitHub holds distribution connectivity today;** Actions/OIDC and other provider integrations are not established.
- **Tuning is the Workshop's.** What each pusher does at its destination (open a PR, merge on green, release, share) is set up and tuned in 1010 Workshop's Publication room; this domain runs it.

## Out of scope

- The dedicated sharing interface remains tabled; encrypted sharing through the Yach pusher is in scope.
- The Publication room's screens: 1010 Workshop and 1012 Refined Workshop.

## Decided at implementation

- How each pusher stores and scopes its credential, and whether a credential is a user-level connection or per project.
- Publication ordering and atomicity when a ticket publishes to several destinations.
- Key wrapping and recipient policy for the Yach pusher, using 1005 Machine's envelope encryption.

## Open questions

- Which external destinations follow GitHub and crates.io.
