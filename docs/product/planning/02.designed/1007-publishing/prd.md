---
title: 1007 Publishing
roadmap_row: aha
depends_on: [1001, 1002, 1005, 1006]
type: guide
updated: 2026-11-07
references:
  - PRODUCT.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Designed (user, 2026-11-07); product and design are happy with it, engineering hasn't signed off. Not implemented. Its surfaces are drawn in 1004 Project system's flyover comps (Actors and Readiness show each pusher, connected or "not chosen · Choose") and 1002 Ticket system's comps (the `publish ↗` end mark).

**Roadmap row:** Aha (three of the five Ahas need a pusher: GitHub for the solo builder and the open-source contributor, crates.io for the maintainer, the Yach pusher for the small team).

**Owner:** Yach. The backend is the proposed **Publishing domain**, a domain of its own as gates are.

## Purpose

Publishing is how work leaves the user's circle: pushing, opening a pull request, releasing to a registry, or sharing with a teammate. It happens only in a ticket's optional last node, after its last gate has approved the work, and only through a pusher that holds the destination's credential. Agents never hold that credential. This PRD builds the Publishing domain: the publication node's behaviour and the pushers it runs.

## Requirements

1. **The publication node is its own node type:** last only, at most one per ticket, no gate after it (the gate before it already approved the work), and the only node that may hold a pusher's capability ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md)). Its place in the ticket's shape is drawn by 1002 Ticket system.
2. **It runs as a job with takeoff and landing like a flow,** and its landing appends its piece to the ticket's record like any job. Landing itself never publishes ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md)).
3. **Its actors are pushers, one per destination:** the GitHub pusher, the crates.io pusher and the Yach pusher to start. Each holds its destination's credential; agents never receive it ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md)).
4. **The Yach pusher shares with teammates** by adding their approved machines as recipients of what is shared. Encryption is never a step or an actor: everything is always encrypted for the user ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md)).
5. **A shepherding session may work the result through review on the destination** (for example fixing review comments until the PR lands on main). It acts only through the pusher, via Yach tools scoped to publication, and never holds the credential ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md); [ORCH-10c](../../../zarchives/early-iterations/orchestration.md)).
6. **Publication runs only after the gate before it opens.** A declined gate ends the ticket's work, so nothing is published.
7. **Each destination's outcome is recorded with attributable links,** with safe retry where the destination supports it.
8. **Connecting a pusher starts from the project flyover's Readiness or Actors ("Choose") and runs as a conversation with Sonya in Manage,** so the Ahas can connect one before the Workshop exists. The Workshop's Publication room tunes pushers later.
9. **Publication can send authorized work and prebuilt artifacts** to configured forges, registries or binary caches. Single-machine local work stays useful without any publication.

## Design detail

- **Keep signing keys separate from upload credentials,** scope access to the authorized operation, and don't assume an agent workspace hides secrets.
- **GitHub holds distribution connectivity today;** Actions/OIDC and other provider integrations are not established.
- **Tuning is the Workshop's.** What each pusher does at its destination (open a PR, merge on green, release) is set up and tuned in 1008 Workshop's Publication room; this domain runs it.

## Out of scope

- Sharing with teammates beyond the Yach pusher's recipients: the sharing interface is tabled.
- The Publication room's screens: 1008 Workshop and 1011 Refined Workshop.

## Decided at implementation

- How each pusher stores and scopes its credential, and whether a credential is a user-level connection or per project.
- Publication ordering and atomicity when a ticket publishes to several destinations.
- Key wrapping and recipient policy for the Yach pusher (envelope encryption is 1005 Machine's).

## Open questions

- Which destinations follow the first three.
