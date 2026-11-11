---
title: 1006 Machine Domain
description: Designed machine identity, authorized pairing, keys, capacity, and the project and ticket views that show where work runs.
roadmap_row: aha
depends_on: [1004, 1005]
type: guide
updated: 2026-11-10
references:
  - PRODUCT.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Designed (user, 2026-11-07); product and design are happy with it, engineering hasn't signed off. Not implemented. Its project views are drawn in 1004 Project system's comps (Terrain tab; flyover Machines and Network); the ticket's Terrain tab is not drawn yet.

**Roadmap row:** Aha (full build: every Aha's Connect skill needs an authorized machine, and the solo builder's aha is "I brought the work with me" on another of their machines).

**Owner:** Aves (Aves Machine) for the machine concept, pairing, keys and capacity; Yach for the machine-facing project views.

## Purpose

Aves Machine gives a machine identity and lifecycle beyond its iroh endpoint. Machine identity, pairing, capacity at the machine, and user-authorized keys belong at this reusable layer, not in Yach's Ticket domain. This PRD builds the machine concept, the pairing ceremony, capacity at the machine, the link to hardware-held root keys, and the views that show machines: the project's Terrain tab and flyover Machines and Network sections (shell in 1004 Project system), and the ticket's Terrain tab (shell in 1002 Ticket system; its content is a canvas drawn by agent-written scripts, so this PRD supplies the data and commands those scripts use).

## Requirements

### Backend (Aves Machine)

1. **Aves has a first-class machine concept and identity that is not limited to an iroh endpoint:** users and machines use Ed25519 identities for signatures and identification ([ORCH-12](../../../zarchives/early-iterations/orchestration.md)).
2. **A user can authorize a machine to participate on their behalf:** machine identity, user authorization, peer pairing and access to individual encrypted content are distinguishable ([ORCH-13](../../../zarchives/early-iterations/orchestration.md)).
3. **The user's X25519 encryption key is deterministically derivable from the user's private key;** the derivation and key lifecycle require a vetted security design ([ORCH-14](../../../zarchives/early-iterations/orchestration.md)).
4. **The user's long-term private key must not need to remain on an authorized machine;** the preferred ceremony never transfers it there ([ORCH-15](../../../zarchives/early-iterations/orchestration.md)).
5. **A reusable Aves Machine-owned pairing ceremony establishes the relevant machine and trust relationships,** capable of supporting relationships more complex than one-to-one; the protocol remains open ([ORCH-17](../../../zarchives/early-iterations/orchestration.md)).
6. **Capacity is held at the machine level in Aves:** Flow must respect the executing machine's capacity and the capabilities requested by work ([ORCH-18](../../../zarchives/early-iterations/orchestration.md); Design detail below).
7. **The user key lives in Aves Auth, built with the machine identity.** It signs the user's gate overrides and encrypts the ticket record and everything Yach keeps for the user. Until then, overrides are stored unsigned and nothing is encrypted.
8. **The user's override on a gate is signed with the user key,** and the gate verifies it (1002 Ticket system, Gate domain; [ORCH-05](../../../zarchives/early-iterations/orchestration.md)).
9. **The ticket record is always encrypted for the user;** encrypted sharing with Yach users goes through the Yach pusher built by 1007 Coordination, using this PRD's approved-machine identities and envelope encryption ([ORCH-10b](../../../zarchives/early-iterations/orchestration.md); [ORCH-10a](../../../zarchives/early-iterations/orchestration.md); user, 2026-11-10).
10. **The user-authorized key is the hardware-held root,** using envelope encryption: each item gets its own content key, the content is encrypted once, and the content key is wrapped once per approved machine plus once for the user's own hardware-held key, so the user can always recover from backed-up content. The user's own key is always a recipient, and so is the user for anything they share.
11. **Sonya's key derives from the user's key and the authorized machine's key,** without the user's long-term private key on that machine; it is what lets her approve and, unless revoked, override gates on that machine ([ORCH-05a](../../../zarchives/early-iterations/orchestration.md)).
12. **Pairing starts from the project flyover's Machines section ("Pair another machine") and runs as a conversation with Sonya in Manage,** so the Connect Aha can pair a machine before the Workshop exists. Dedicated pairing screens come later with 1011 Refined Workshop.

### Interface (project views)

1. **Terrain places tickets and tasks on the machine they run on,** with the repository hub and delivery ports; known keys sit beyond a dashed boundary; zooms Project · Machine · Flow (1004 Project system comps: Terrain).
2. **The flyover's Machines section starts from "here":** the machine you're on, then your other machines (1004 Project system flyover comps: Machines).
3. **The flyover's Network section is your peer world:** your machines and known public keys (1004 Project system flyover comps: Network).
4. **The ticket's Terrain tab** shows each stage (a (flow, gate) tuple) on its machine with Move to … beside it, and the publication entry's delivery ports; part of a ticket can run on a build machine and part on a machine where the user can watch it. The tab's content is a canvas (1002 Ticket system): this PRD adds the machine built-ins canvas scripts read (each stage's machine, delivery ports) and Move to … as a registered ticket command scripts can call. Not drawn yet: the tab row exists in the 1002 Ticket system comps, its content does not.

## Design detail (carried from the retired proposed architecture)

These add to the requirements above. Anything marked candidate or open is not settled.

- **Distinct facts.** Machine identity, user authorization, peer pairing and access to a particular encrypted blob are separate facts. Derivability of the user's X25519 key alone gives a machine no decryption access; the ceremony must establish authorized access to content without disclosing the user's long-term secret.
- **X25519 is key agreement, not blob encryption.** Iroh's content addressing does not establish confidentiality or recipient authorization.
- **Auth narrows.** Auth keeps authentication, token issuance and verification, and admission enforcement; the pairing ceremony supplies the machine and trust information they need. Today Aves Auth owns the machine keyring, pairing and peer admission, so moving these affects startup and existing contracts.
- **Capacity holds work honestly.** The ticket initiates a job; Flow runs it on a machine subject to that machine's capacity and the work's capability needs. Avoid small blanket limits per job or flow type; a large registration safety ceiling was suggested, not fixed. When capacity is exhausted the work waits, named after its limiter, and never looks like it is progressing.
- **Shared control, not messages.** Flow is proposed to receive a readable shared capacity control at start rather than sending capacity requests back to the ticket.
- **Derived keys need certificates.** Senders can't verify that a bare public key was derived from the user's root, so the user signs each derived X25519 key with their identity key and senders accept only certified, unrevoked keys. Use hardened derivation (a leaked child key plus public derivation data must not reveal the parent), done on the hardware token or at a one-time enrollment; the root never leaves the token. Removing a machine stops future wraps but can't undo access it already had, and the product says so plainly.
- **Hardware support is real but uneven.** YubiKey PIV (firmware 5.7+) and the OpenPGP applet (5.2.3+) support X25519 on the token; FIDO2 `hmac-secret` gives deterministic per-purpose derivation. The research behind this is kept in 1011 Refined Workshop (hardware root keys).
- **Provider limits are different.** Provider-account and external-service rate limits can span machines and are distinct from machine-local concurrency; harness interception and enforcement need investigation.

## Out of scope

- User encryption identity's exact derivation construction: open (vetted security design required, [ORCH-14](../../../zarchives/early-iterations/orchestration.md)).
- Dissemination: how authorized machines obtain access to decrypt disseminated work without possession of the user's long-term private key (ORCH-16).
- The pairing protocol's exact shape: open.
- Dedicated pairing and key screens, the cross-project Machines screen and moving a ticket's work to another machine: 1011 Refined Workshop (brainstorming).

## Decided at implementation

- The pairing protocol's exact messages and state machine.
- Where machine identity and authorization state live on disk.
- How capacity is measured and reserved at the machine.
- How the user key is created, stored and protected in Aves Auth.

## Open questions

- The pairing protocol.
- What happens to overrides stored unsigned and records stored unencrypted before this PRD lands.
- Machine-recipient key wrapping is a candidate, not a chosen protocol.
- Revocation and rotation on the machine itself, recipient scope and the security properties of prior and future ciphertext.
- How machine-owned shared control, atomic reservation/release, wakeup, cancellation and cross-machine coordination work.
