---
title: 1011 Refined Workshop
description: Proposed detailed Workshop room screens and Terrain views, including research on hardware root keys for machine pairing.
roadmap_row: oh-yeah
depends_on: [1006, 1008]
type: guide
updated: 2026-11-09
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/product/zarchives/early-iterations/orchestration.md
  - docs/external/hardware-keys/hardware-root-keys.md
---

Refined screens and views that load inside the Workshop's rooms (1008 Workshop), plus the hardware root keys research that informs Terrain's machine pairing.

## Workshop floor

**Status:** Not yet landed, 2026-11-06. Placeholder; only the fully open floor is drawn (Workshop full pages, page 1). Nothing here is implemented.

The Workshop's home. It needs the states the agreed page does not show: the first appearance after all three 02 Bills (every room visible but locked), calling a researcher, Sonya's suggested intents, proposed tweaks and how accepting one reaches linked projects, and the Bill 03 and Bill 04 moments.

Related: 1008 Workshop, its full pages and flyover · [Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md).

### Open

- How proposed tweaks are applied to projects that link or template the user's Work.
- What the floor shows when nothing is suggested.

## Refined Stages screens

**Status:** Not yet landed, 2026-11-06. Placeholder; no screens are designed. Nothing here is implemented.

The detailed screens inside the Workshop's **Stages** room, beyond the agreed overview page: building a stage (a flow and its gate, built, tuned and moved together, run whole on one machine), editing its steps and actors (sessions, scripts, decision nodes), setting its permission buckets, and setting its gate policy (pass or finish, automatic or approval, approvers, overrides). Includes the stage researcher's trials, such as proposing a stage from the files the project lists (CI workflows, Makefile, package.json, Cargo.toml) and replaying it against finished tickets.

Related: 1008 Workshop and its full pages · [Oh yeah story](../../../overview/03.stories/0000-onboarding/oh-yeah.md#lower-ci-costs) (maintainer, Bill 03 for Stages).

### Open

- How a stage is edited (graph, list, or both) and how changes are trialled before accepting.
- How permission buckets map onto each harness's settings (ORCH-10d).

## Refined Tasks screens

**Status:** Not yet landed, 2026-11-06. Placeholder; no screens are designed. Nothing here is implemented.

The detailed screens inside the Workshop's **Tasks** room: building a task (one flow on a timer, no gate), setting its schedule and retry ("weekly, when providers allow"), the areas it owns through CODEOWNERS, trialling it against past weeks with the task researcher, and adopting it into one or more projects. Each firing spawns a job; a task's history is its jobs.

Related: 1008 Workshop and its full pages · [Oh yeah story](../../../overview/03.stories/0000-onboarding/oh-yeah.md#keep-docs-current) (small team, Bill 03 for Tasks).

### Open

- Where a task's job records go, since it has no ticket.
- How adoption and un-adoption appear on the project side.

## Refined Publication screens

**Status:** Not yet landed, 2026-11-06. Placeholder; no screens are designed. Nothing here is implemented.

The detailed screens inside the Workshop's **Publication** room: choosing and connecting pushers (one per destination: GitHub, crates.io, a Yach pusher for sharing with teammates), what each does at its destination (open a PR, merge on green, cut a release), and whether a shepherd session works the result through review using pusher-backed tools. Agents never hold a pusher's credential. Includes the publication researcher's replays of past publications.

Related: 1008 Workshop and its full pages · 1005 Publishing (external-destination pushers) · 1007 Coordination (encrypted sharing through the Yach pusher) · [Oh yeah story](../../../overview/03.stories/0000-onboarding/oh-yeah.md#merge-without-babysitting) (open-source contributor, Bill 03 for Publication) · [archived orchestration draft](../../../zarchives/early-iterations/orchestration.md) (ORCH-10a, ORCH-10c).

### Open

- Pusher setup and credential custody (user-level connection or per project).
- How the project flyover's Actors section links here.

## Refined Context views

**Status:** Not yet landed, 2026-11-06. Named so nothing is forgotten; no screens are designed. Nothing here is implemented.

A project's knowledge base (its Turbovault notes: standards, architecture, decisions), refined and scoped to that project. A loadable view inside the Workshop's **Context** room, opened from the project's Context tab ("Open Refined Context view →").

Related: 1008 Workshop · the project full pages in 1004 Project system · [archived orchestration draft](../../../zarchives/early-iterations/orchestration.md) (established project context).

### Open

- What "refined" means in practice: filtered to one project, curated by the context researcher, or both.
- How warm marks on knowledge-base items are set and honoured at takeoff.

## Refined Terrain screens

**Status:** Not yet landed. No screens are designed or implemented.

Loadable views inside the Workshop's **Terrain** room (1008 Workshop), bringing together machine placement and hardware-root-key pairing.

### Machines screen

A cross-project view per machine: every project it serves and every stage approved to run on it, with its capabilities, current work, capacity and provider limits. It covers moving or opening a ticket's work on another machine ("open this ticket on my laptop"; the solo builder's "I brought the work with me"), including what happens to uncommitted local changes. A stage always moves whole, with its gate.

Starting points: the [Where the work runs concept](terrain-backlogs/project-ui-places.png) and the [machine-columns concept](terrain-backlogs/project-page-machines.png): a column per machine with running now, capacity, allowed stages, keys held, Pair another machine, known keys and provider limits. Related: [archived orchestration draft](../../../zarchives/early-iterations/orchestration.md).

### Machine pairing and keys

Authorizing a machine with the user's hardware-held root key: the pairing ceremony, keys derived for the machine and for Sonya, envelope encryption for recipients, revocation and recovery after losing a machine. The research and agreed direction are in [Hardware Root Keys for Content Encryption](#hardware-root-keys-for-content-encryption); this screen is where a person does it.

Sharing with teammates (what you share with someone known by their key, encrypted for their approved machines) loads alongside these screens. Tabled.

### Open

- Whether pairing starts from the Machines screen, from Sonya, or both.
- How the project flyover's Machines and Network sections link into these screens.

## Hardware Root Keys for Content Encryption

**Status:** Research in progress — not an approved design  
**Updated:** 2026-11-05  
**Related:** [Archived orchestration draft](../../../zarchives/early-iterations/orchestration.md) · 1006 Machine · [Refined Terrain screens](#refined-terrain-screens) (where machine pairing and keys are done, inside the Workshop's Terrain room)

This page records agreed product direction for envelope encryption and hardware-held root keys, with evidence gathered in the [hardware-root-keys external notes](../../../../external/hardware-keys/hardware-root-keys.md). Evidence below is summarized from that page; one scout finding was corrected after verification against Yubico's documentation. Nothing here is a verified cryptographic design.

### Problem

The orchestration PRD (ORCH-14, ORCH-15, ORCH-16, COLLECTIVE-04, COLLECTIVE-05) establishes that the user's long-term private key must not sit on an authorized machine, that the X25519 encryption identity is deterministically derived from that key, and that content must be encrypted for authorized recipients without disclosing the long-term secret. This page proposes how envelope encryption and hardware-held root keys satisfy those requirements, and what remains open.

### Agreed product direction

These points were agreed in design discussion with the user on 2026-11-05. They are product requirements, not an implemented or verified cryptographic design.

**Envelope encryption for shared content**
- One content key per piece of content; the chunks are encrypted once with that content key.
- The content key is wrapped (encrypted) separately for each recipient and stored alongside the encrypted chunks.

**Wrapping targets**
- Each of the recipient's approved machines, as recorded on the collective (chain) with the recipient's cryptographic approval of each machine.
- Any X25519 key the recipient has derived from their own root key AND certified with their Ed25519 identity and not revoked.
- Senders cannot verify derivation; they can only verify certification.

**Recipient's own key is always a recipient**
- The recipient's own root-held key is always a recipient (not optional), so no sender can create content the recipient cannot recover.
- Senders are always recipients of what they share.

**Recovery goal**
- If a user loses every machine but has cloud backups of the encrypted chunks, they decrypt with their hardware-held root and approve new machines; nothing needs re-encryption by the sharer.

**Revocation limits**
- Removing a machine stops future wraps; past access cannot be revoked by encryption.
- The product must say so plainly.

**Key custody**
- The user's long-term private key should never sit on a machine.

**Product framing**
- Users think in people, machines and keys (YubiKey, passkey); P2P and chain mechanics are discoverable, not required knowledge.

### Open questions

These questions require evidence, security review or design decisions before implementation. Do not assume answers.

**Which hardware can hold the root without export?**
- YubiKey OpenPGP or PIV applet?
- FIDO2 hmac-secret extension?
- Passkey PRF (WebAuthn PRF)?
- Evidence pending: which of these support non-exportable private keys and on-device derivation, and what are the export and backup trade-offs?

**Where does derivation happen?**
- Does the X25519 key derive on-token from the root, or does it derive once at enrollment with a certificate?
- Evidence pending: what constructions allow on-token derivation, and what are the security and usability trade-offs?

**Hardened vs public derivation risk**
- Hardened derivation prevents child-key compromise from revealing the parent; public derivation allows non-owners to derive child public keys.
- Evidence pending: which derivation mode fits the wrapping and certification model, and what are the key-compromise implications?

**Vetted construction vs custom**
- Should Yach use an existing vetted construction (e.g., age recipients and plugins, libsodium sealed boxes, HPKE) or build a custom scheme?
- Evidence pending: what constructions fit the envelope encryption and multi-recipient wrapping model, and what are their Rust crate fits?

**Multiple roots and backup tokens**
- Can a user have multiple root keys (e.g., primary YubiKey + backup token)?
- How are they reconciled on the collective, and what is the revocation model?
- Evidence pending: what hardware and ceremony designs support multiple roots without weakening key custody?

**Machine moves**
- Deferred. How does a machine transfer authorization, and what happens to past wraps?
- This is a separate design question, not part of the current root-key work.

**Fit with Rust crates**
- What existing Rust crates support the required hardware interfaces (e.g., `yubikey`, `fido-authenticator`, `webauthn-rs`) and cryptographic operations (e.g., `age`, `x25519-dalek`, `ed25519-dalek`)?
- Evidence pending: which crates are maintained, vetted and compatible with the proposed construction?

### Evidence: hardware capabilities

Source: [external notes](../../../../external/hardware-keys/hardware-root-keys.md). Checked 2026-11-05.

**Keeps the private key on the token (on-device X25519 key agreement)**
- **YubiKey OpenPGP applet, firmware 5.2.3+:** curve25519 x25519 decipher key, generated on-device and non-exportable. Verified against [Yubico's OpenPGP 3.4 page](https://developers.yubico.com/PGP/YubiKey_5.2.3_Enhancements_to_OpenPGP_3.4.html); the scout originally reported this as unsupported, which was wrong.
- **YubiKey PIV applet, firmware 5.7+:** X25519 (algorithm E1) and Ed25519 (E0) in PIV slots, non-exportable. Older PIV firmware is P-256/P-384 only.

**Derives a secret the host then sees**
- **FIDO2 hmac-secret (CTAP 2.1):** deterministic 32-byte output per (credential, salt); the credential secret stays on the token, but the output returns to the host. Supports per-purpose derivation by salt; native apps must supply their own domain separation.
- **Passkey PRF (WebAuthn L3):** the browser-facing form of hmac-secret. A native desktop app would use CTAP2 hmac-secret directly. Apple-platform support is unverified.

**What this means for the agreed direction**
- Only on-device key agreement (OpenPGP cv25519 or PIV X25519) satisfies "the long-term private key never sits on a machine" end to end. hmac-secret and PRF put derived material in host memory, even briefly.
- No token offers BIP32-style or general HKDF derivation of X25519 keys. Per-purpose keys would be separate on-token keys certified at enrollment, or hmac-secret-derived keys that touch the host.

### Evidence: constructions

- **age** (Rust `age` 0.12.1, Apache-2.0/MIT) is a vetted multi-recipient envelope: one file key, one stanza per recipient. It matches the agreed envelope shape.
- **age-plugin-yubikey** uses PIV **P-256**, not X25519, so its recipients are a different type (`age1yubikey…`). Usable as the hardware root recipient, but not as an X25519 recipient.
- **age-plugin-fido2-hmac** (experimental) wraps a software X25519 identity with hmac-secret, so the identity is decrypted on the host.
- No established format was found for certifying a derived X25519 key with an Ed25519 identity on a shared ledger; Keybase's device sigchain is the nearest precedent. This remains Yach design work.

### Evidence: Rust ecosystem

- `age` 0.12.1: X25519 recipients and the plugin protocol.
- `yubikey` 0.8.0 (BSD-2-Clause): PIV, P-256/P-384 only; X25519 not yet supported (0.9.0-rc.0 exists, unchecked).
- `openpgp-card` 0.7.0: OpenPGP card client; whether it exposes cv25519 decipher is unverified.
- `ctap-hid-fido2` 3.6.1: CTAP2 hmac-secret; license not confirmed.
- `authenticator` (Mozilla): recent release reports a failed docs.rs build.

### Evidence: recovery practice

- age and SOPS rely on multiple recipients: any one recipient can decrypt. That matches "the user's own key is always a recipient" and supports **several roots**, for example a primary and a backup token, each wrapped separately.
- Keybase used per-device keys plus a paper key, with a signed device chain. Common backups are a second hardware token or a paper key; a paper key conflicts with "never on a machine" only when it is typed back in.

### Emerging shape (for discussion, not decided)

- Root recipient: an on-token X25519 key (OpenPGP cv25519 on 5.2.3+, or PIV X25519 on 5.7+), with a second token enrolled as a backup root.
- Machine recipients: each approved machine's own X25519 key, approved on the collective.
- Certified extra keys: separate keys certified with the Ed25519 identity, not derived from the root on-token.
- hmac-secret and passkey PRF as a convenience tier only, since their output reaches the host.

### Next steps

1. Decide whether firmware 5.2.3+ (OpenPGP) or 5.7+ (PIV) is the minimum supported YubiKey, and whether passkeys are a convenience tier.
2. Verify Rust support for on-device X25519 (`openpgp-card` cv25519, `yubikey` 0.9) and Apple-platform PRF.
3. Security review of the envelope, certification and backup-root model.
4. Implementation follows only after security review and design approval.

Do not implement against this page. It is a record of product direction and evidence, not a specification.
