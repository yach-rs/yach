---
title: Project Sharing
description: End-to-end architecture of opt-in project sharing between Yach users over personal and per-project Coordination chains.
type: architecture
updated: 2026-12-09
references:
  - pkg/hades/src/publishing/providers/yach_share.rs
  - pkg/hades/src/publishing/providers.rs
  - pkg/hades/src/publishing/operations.rs
  - pkg/hades/src/publishing/actor.rs
  - pkg/hades/src/project/remote_records.rs
  - pkg/hades/src/project/shared_records.rs
  - pkg/hades/src/user/actor.rs
  - pkg/hades/src/enclave/actor.rs
  - pkg/migrations/0076_sharing_pairing.sql
  - pkg/migrations/0077_project_collective_bindings.sql
  - pkg/migrations/0078_sharing_invitations.sql
  - pkg/migrations/0079_received_stories.sql
  - pkg/migrations/0080_execution_chain_effects.sql
  - pkg/migrations/0081_publishing_shared_intents.sql
  - pkg/migrations/0082_authority_submissions.sql
  - pkg/migrations/0083_received_story_notices.sql
  - ../aves/crates/aves/src/coordination/actor.rs
  - ../aves/crates/aves/src/coordination/messages.rs
  - ../aves/crates/aves/src/coordination/signing.rs
  - ../aves/crates/aves/src/coordination/roster.rs
---

Project sharing lets a project owner publish deliberately chosen ticket stories to teammates who are Yach users. Stories travel as encrypted Parquet over the users' own Iroh machine network. Their blob identities and envelope references are committed on a chain. Aves Coordination is the chain authority. Yach consumes it.

Related: [Coordination chains](coordination-chains.md), [Sharing trust model](../concepts/sharing-trust-model.md), [Publishing domain](publishing-domain.md), [Project domain](project-domain.md), [User domain](user-domain.md).

## Chains

- **Personal chain**, one per user, on the enclave's anchor domain. User initialization creates or joins it (`PersonalChainWork::initialize_chain`, `pkg/hades/src/user/actor.rs`).
- **Collective chain**, one per shared project, created when the owner enables sharing. Its `DomainId` is persisted with the owner's binding (`pkg/migrations/0077_project_collective_bindings.sql`).
- Both chains are hosted concurrently by one Coordination actor, keyed by `DomainId` (`ChainHost` and `HostEvent`, `coordination/actor.rs`).

## Ownership

| Owner | Responsibility |
|---|---|
| Aves Coordination | Authoritative chain state, admission, commits, submission status (`GetSubmissionStatus`, `ChainAdvanced`) |
| Enclave | Root-authorized record signing (`pkg/hades/src/enclave/actor.rs`) |
| User | Personal-chain initialization across custody states |
| Project | Collective binding, projected membership and grants, received-story store (`shared_records.rs`) |
| Publishing / YachShare | Freeze, wrap, submit and reconcile a story publication (`yach_share.rs`) |

Project's projection is never a second authorization source; committed Coordination state decides.

## Join: three steps

1. **Invite.** The owner invites one of the recipient's machines, only to establish the connection. Pairing intent is SameUser or Sharing (`0076_sharing_pairing.sql`, `0078_sharing_invitations.sql`).
2. **Accept.** The recipient's machine signs an `Acceptance` against the owner-signed invitation. Coordination signs it without hosting the collective chain. `sign_machine_record_with_signer` (`coordination/signing.rs`) performs the signing, and `ensure_acceptance_invitation` is its pre-check against the stored invitation.
3. **Decide.** The owner commits a membership decision. Joining the chain follows the committed approval. Membership carries no validator power.

## Publication lifecycle

1. **Freeze.** The producer freezes an ordered list of retained completed Parquet descriptors (`freeze_story`, `yach_share.rs`).
2. **Stage wraps.** Recipient wraps are produced and stored durably (`stage_wraps`).
3. **SubmissionStarted.** The signed `StoryPublished` bytes are durable before this transition. The intent moves to `SubmissionStarted` only after that (`yach_share.rs` around the `WrapsStaged → SubmissionStarted` transition).
4. **Submit.** The stored signed record is submitted (`submit_story`).
5. **Commit-gated success.** Success is reported only when the chain reports `Committed`. Admission alone is not publication.
6. **Reconcile.** After interruption, reconciliation reads the chain status and acts on it (see below).

Reconciliation (`reconcile_submission`, `yach_share.rs`):

- `Committed` → the intent advances to `Committed`; the operation succeeds.
- `Rejected` → the intent advances to `Rejected`; the operation fails.
- `Absent` → the stored signed bytes are resubmitted. The record is never re-signed.
- `Pending` or missing data → `Uncertain`.

Recovery runs at startup and on `ChainAdvanced` (`pkg/hades/src/publishing/actor.rs`, `reconcile_shared` in `operations.rs`). The default provider reconcile is `Uncertain` (`providers.rs`), so only YachShare overrides it.

## Receiver

- **Open downloads.** Opening a shared story checks the reader's committed grant, then fetches the ciphertext (`open_shared_story`, `remote_records.rs`; `open_received`, `shared_records.rs`).
- **Pins.** Each received record gets a deterministic persistent Machine tag (`pin_name`, `shared_records.rs`). Retained bytes stay protected from GC.
- **Offline read.** Stories decode through the same Parquet decoder as local records (`decode`, `shared_records.rs`). No separate reader exists.
- **Notices.** Discovery records new publications as listed or seen. Recipients can list and dismiss them (`list_notices`, `dismiss_notice`; migration `0083_received_story_notices.sql`).

## Revocation

- Revocation stops new wraps and fetches once the revocation is committed and observed (`grant_covers`, `authorize_shared_record_reader`).
- Bytes already downloaded or decrypted are not recalled. The UI must say so.
- Revocation never blocks local history. Chain history stays readable even when no validator is online.

## Related

- [Ticket archives](ticket-archives.md) — collaborator exports of archived tickets use this path.
- [Sharing trust model](../concepts/sharing-trust-model.md)
- [Coordination chains](coordination-chains.md)
