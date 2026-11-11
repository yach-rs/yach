---
title: 1007 Coordination Domain
description: Designed personal chains, reconcile-or-retire machine pairing, project collectives, and encrypted sharing with Yach users.
roadmap_row: aha
depends_on: [1002, 1005, 1006]
type: guide
updated: 2026-11-10
references:
  - PRODUCT.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Designed (user, 2026-11-07; encrypted sharing moved here, 2026-11-10); product and design are happy with it, engineering hasn't signed off. Not implemented. The personal chain stays invisible unless the user asks to see it. Yach pusher setup uses the existing project surfaces; a dedicated sharing interface remains tabled.

**Roadmap row:** Aha (full build — the Aha row's Connect skill pairs a second machine, which runs the personal-chain reconcile-or-retire; encrypted Yach sharing delivers the small team's Aha; project collectives carry the Aha and Oh yeah work that follows).

**Owner:** Aves for personal chains and project collectives; Yach for the Yach pusher and its product integration.

## Purpose

Every user always has their own personal chain, from first use and on a single machine, separate from any project's collective. It is where the user's own state is registered and kept in step across their machines: Sonya and her project, the user's authorized machines, unlocks and Bills, and the entropy for playful choices. Pairing two of the user's machines ends in one chain in one of two ways: reconcile or retire. Project collectives sit alongside, for the work a project does. This PRD builds the personal chain, the reconcile-or-retire on pairing, project collectives, and encrypted sharing with other Yach users through the Yach pusher. It builds after 1005 Publishing and 1006 Machine (user, 2026-11-10).

## Requirements

1. **Every user always has their own personal chain, from first use and on a single machine** — separate from any project's collective; it holds Sonya and her project, authorized machines, unlocks and Bills, and the entropy for playful choices ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
2. **The personal chain runs locally with no other participant until the user adds a machine** ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)). Users who started before this PRD lands get their chain then: their OK-era key, unlocks and Bills are registered on it.
3. **Pairing two of the user's machines, each with its own personal chain, ends in one chain in one of two ways** — the two are reconciled into a new chain with reconfigured validators, or one chain is retired and the other continues with the joining machine as a validator ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
4. **The mechanics of reconcile-or-retire belong to the chain's ABCI app** — adding a validator is an ordinary validator-set update returned by the application; reconciling is application logic that merges both chains' state deterministically and seeds a new chain's genesis from the result (CometBFT itself does not merge chains) ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
5. **Reconciliation should almost always succeed automatically** — because both the chain history and Git record what happened on each machine; when it cannot, the user is in an unusual state: their agents (Sonya first) work it out with them and report what happened so Yach can learn from it, rather than Yach guessing ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
6. **The Sonya project is always registered on the user's own chain** — a single-machine user's chain runs locally, so this never requires a second machine ([ORCH-05b](../../../zarchives/early-iterations/orchestration.md)).
7. **The collective maintains one state machine and record per job, tracking the multi-BT job and its relevant state references** — typed events update a fixed disposition enum: Created, Cancelled or Landed; execution failure and retry do not automatically cancel the job on chain ([ORCH-21](../../../zarchives/early-iterations/orchestration.md)).
8. **Iroh references are URL strings using `iroh-blob://` or `iroh-doc://` followed by the corresponding native stringified identifier** — no separate document-state hash is added ([ORCH-21](../../../zarchives/early-iterations/orchestration.md)).
9. **The chain preserves the schema timeline** — registrations and completions use the version active when their event is recorded, without retroactively reinterpreting earlier records; each job's Parquet file is produced only at that job's landing, with its decoding schema, under the schema version active then ([ORCH-21a](../../../zarchives/early-iterations/orchestration.md)).
10. **Reading records across chains, with rights** — one project can have several connected chains (the project collective plus collaborators' personal chains); wherever the user has read rights, they can see the details of any flow's work, including flows that never ran on their machine and flows composed differently from theirs: Yach loads a workspace with that record's Parquet files and their decoding schemas and lets the user (and their agents) work through it. It needs the other party to have archived under the project's agreed schema ([ORCH-10f](../../../zarchives/early-iterations/orchestration.md)).

11. **The Yach pusher shares selected work and its ticket record with other Yach users** by adding their approved machines as recipients. It uses 1006 Machine's envelope encryption: content stays encrypted for the user, whose own key remains a recipient; sharing adds authorized recipients rather than making encryption a step or an actor ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md); [ORCH-10b](../../../zarchives/early-iterations/orchestration.md); moved from 1005 Publishing by the user, 2026-11-10).
12. **The Yach pusher uses the publication flow built by 1005 Publishing:** it runs only after the preceding gate opens, never on landing; its outcome is recorded with attributable references and safe retry where supported. Agents never receive its credentials or recipient secrets. This moves ownership of encrypted sharing, not the ticket's publication boundary (user, 2026-11-10; [ORCH-10a](../../../zarchives/early-iterations/orchestration.md)).
13. **Connecting the Yach pusher starts from the project flyover's Readiness or Actors ("Choose") and runs as a conversation with Sonya in Manage,** before the Workshop exists. The Workshop's Publication room tunes it later, as for other pushers (moved from 1005 Publishing by the user, 2026-11-10).

## Design detail (carried from the retired proposed architecture)

These add to the requirements above. Anything marked candidate or open is not settled.

- **Reusable Aves infrastructure.** Collective policy coordination is Aves infrastructure, not a second Yach runtime. CometBFT over paired iroh transport is a candidate, not a verified integration or settled protocol.
- **What the collective decides.** The collective negotiates read and mutation authority and job policy; iroh carries content and transport, not automatic confidentiality or consensus. Pairing, peer admission, payload authorization and decryption are separate boundaries. Delegation must not require a machine to keep the user's secret, and a namespace capability alone must not be assumed to decrypt content.
- **Iroh references.** The part after `iroh-blob://` or `iroh-doc://` is iroh's native stringified identifier, never a capability-bearing ticket; verify the exact serialization against Aves' pinned iroh versions. A namespace alone must not be assumed to identify a historical document state. Whether a job record keeps input and output refs or changes a single ref is open, as are tuple fields and point-in-time document semantics.
- **Project schema on chain.** The chain keeps the project's JSON Schema, platform minimums and validator-authorized schema-version history. Project JSON can be referenced by either iroh form and must conform to the schema active for it, whether its content is immutable or mutable. A separate takeoff schema should cover what a machine needs to prepare and start a job; its fields are open.
- **[Iteration 9](../../../zarchives/early-iterations/iteration-9.md) chain types are the preferred starting point** (the earlier claim, heartbeat and expiry job events are superseded by the Created / Cancelled / Landed record):

| Concern | Proposed signed records and policy shapes |
|---|---|
| Identity and delegation | User registration, encryption-key rotation and revocation; machine registration and user binding/unbinding; scoped capability grants and revocations with delegation and expiry |
| Policy and runtime | Visibility choices, scoped, weighted or role thresholds and author exclusion; runtime profiles recording class, platform, capabilities, materialization and policy identity |
| Evidence and publication | Authorship, verification attestations, Git ref updates and releases tying work and artifacts to evidence; CI reading a release rather than writing to the chain was sketched, not agreed |
| Recovery | Membership and compromised-key handling, with a proposed regenesis record keeping a prior trusted checkpoint and registry state |

- **Sharing change state between machines.** Iroh replication does not by itself synchronize jj state or establish authorization; concurrent updates, partial availability, recovery and conflicts need a defined approach.
- **Records need security review.** The sketch proposes canonical, purpose-labelled signed records, domain binding and portable attestations; their encoding, signature and privacy protocols need review. Full, pseudonymous and proof-only visibility are alternatives, not an established zero-knowledge scheme. No single ordering of sandbox strength represents every platform and capability.
- **Topologies to evaluate:** a single machine; a personal desktop, laptop and remote box; a small private team with distribution; an occasional contributor to a project that may not use Yach. Sparse validator sets, sleeping machines, partitions, loss of quorum, recovery and voting-power concentration carry explicit availability and trust trade-offs; no signed record establishes automatic security or absolute BFT safety.

## Out of scope

- The machines themselves, their keys and pairing: 1006 Machine.
- External-destination pushers (GitHub and crates.io) and the common publication-flow behaviour: 1005 Publishing.
- The dedicated sharing interface remains tabled; encrypted sharing through the Yach pusher is in scope.

## Decided at implementation

- The ABCI application's state model and encoding.
- The project collectives' topology.
- Key wrapping and recipient policy for the Yach pusher, using 1006 Machine's envelope encryption.

## Open questions

- When the personal chain is created during first use ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
- How pairing chooses between reconciling and retiring, and how reconciliation merges state ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
- Its relationship to project collectives ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
- Its recovery when a machine is lost ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
- Collective membership policy: which paired machines join which chains, and how.
- How a machine's revocation reaches the user's other machines and the chains it sits on.
- What protected actions do when the applicable identities, policies or revocations are stale, unavailable, conflicting or partitioned.
- How read rights to another party's record are granted (per ticket record, per project) ([ORCH-10f](../../../zarchives/early-iterations/orchestration.md)).
- How the agreed record schema relates to the validator-governed project spec ([ORCH-10f](../../../zarchives/early-iterations/orchestration.md)).
- Exact serialization of iroh references and the input/output reference lifecycle ([ORCH-21](../../../zarchives/early-iterations/orchestration.md)).
