---
title: Sharing Trust Model
description: Which grant or admission lets whom do what in project sharing — membership, validators, grants, transport and attestations kept separate.
type: concept
updated: 2026-12-18
references:
  - pkg/hades/src/project/remote_records.rs
  - pkg/hades/src/project/shared_records.rs
  - pkg/hades/src/publishing/providers/yach_share.rs
  - pkg/migrations/0076_sharing_pairing.sql
  - pkg/hades/src/coordination/abci.rs
  - ../aves/crates/aves/src/coordination/roster.rs
  - ../aves/crates/aves/src/coordination/signing.rs
---

Several separate things decide access in sharing. Keep them apart.

## The separate things

- **Membership** — the owner's committed decision that a user belongs to the collective chain. Membership carries no voting power.
- **Validator participation** — weight in the current height's roster. Set by the owner's total and the member's own machine split (`roster.rs`). Joining never makes a machine a validator.
- **Grants** — read rights to stories. Keyed by chain, grantor, recipient and scope (ticket or project). Membership alone grants nothing (`grant_covers`, `remote_records.rs`).
- **Transport admission** — whether a machine may open a native connection at all. Set by pairing, separate from chain membership.
- **Chain peer admission** — which machines the collective chain accepts as peers. Derived from committed membership and the owner's bound, unrevoked machines (`admits_peer`, `abci.rs`). Admission to the chain grants no read right and no validator power.
- **Attestations** — signed evidence about work. Evidence only; never a gate or publication requirement.

## Pairing intent

- Pairing carries an explicit intent: SameUser or Sharing (`0076_sharing_pairing.sql`).
- SameUser pairing may adopt the peer's root bundle. Sharing pairing never does. A sharing-only peer cannot acquire same-user authority.

## Grant namespace

- A grant belongs to its grantor. The grantor is the ticket owner for ticket grants. The collective owner cannot grant another person's story.
- A project-wide grant covers only stories the grantor explicitly published. It never publishes private tickets.
- Recipient access is checked at read time against the committed grant (`authorize_shared_record_reader`, `remote_records.rs`).

## Authority revisions

- Membership and grant changes are committed records. Their authority revision decides which change wins.
- A rotated user root is recorded as a proof revision. Later checks use the newest proof.
- Old committed history keeps its original proofs.

## Attestations

- A verification report is signed by the machine that produced it. Its signature proves who signed, not that the claim is correct.
- An unattested record stays shareable and is labelled unattested. A publication never waits for an attestation.
- Attestations never change publication, grant or gate outcomes.

## Circle-of-trust metadata

- Chain metadata is public within the admitted circle, not globally.
- Story content is confidential through Parquet encryption. Bootstrap peer lists reduce fan-out; they are not a secrecy boundary.
- Yach does not add a confidentiality layer on top of the chain.

## Related

- [Project sharing](../architecture/project-sharing.md)
- [Coordination chains](../architecture/coordination-chains.md)
