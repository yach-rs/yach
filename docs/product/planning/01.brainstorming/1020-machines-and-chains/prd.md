---
title: 1020 Machines and chains
description: Brainstorming for the seven pieces 1005 Machine Domain and 1006 Coordination Domain left open — machine liveness and offline facts, Yach's own chain setup and client, execution-signer enforcement, the retired personal regenesis, validator weighting and chain policy, blob garbage collection in Aves Machine, and thin-pack negotiation for repository transfer.
roadmap_row: aha
depends_on: [1005, 1006, 1015, 1018]
type: guide
updated: 2026-11-15
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/zarchives/early-iterations/orchestration.md
  - docs/engineering/architecture/repository-transfer.md
  - pkg/src/backend.rs
  - pkg/src/ticket/read_model.rs
  - pkg/src/ticket_ui/machine_row.rs
  - pkg/src/config_ui/settings/machines.rs
  - pkg/src/application_ui/labels/project_view.rs
  - pkg/src/application_ui/labels/machines.rs
  - pkg/src/project/transfer/serve.rs
  - pkg/src/project/transfer/fetch.rs
  - ../aves/crates/aves/src/machine/peering.rs
  - ../aves/crates/aves/src/machine/content.rs
  - ../aves/crates/aves/src/coordination/chain.rs
  - ../aves/docs/architecture/aves/machine-domain.md
  - ../aves/docs/architecture/aves/coordination-domain.md
---

**Roadmap row:** Aha (scoped — these are the gaps two Aha-row builds left behind. The liveness fact and the chain setup are what 1005 Machine Domain and 1006 Coordination Domain needed and did not get; the chain-policy and attestation tail is the deferred remainder of the same two PRDs, named here so it is not rediscovered in the Oh yeah row). One piece is retired and three need an Aves change that a read-only lock forbids; each is named so it is not reopened by accident.

**Owner:** Aves for the chain runtime, the machine admission registry and the blob store; Yach for the chain client, the record types, the machine facts and the transfer. Three of the seven need Aves to change — the signer rule, the blob garbage collection, and whatever a liveness signal turns out to be — and Aves is read-only, so each is named as a blocker rather than as Yach work. No new bus domain is proposed.

## Purpose

The 2026-11-12 Machine + Coordination session built the machine, the pairing, the certificate, the landing and the native views. Seven pieces were deferred by it, and they are not one kind of thing: a fact the interface cannot state, a client Yach never wrote, a rule the chain does not enforce, a recovery action the user retired, a policy the user has not chosen, a store that never frees anything, and a transfer that sends far more than it needs to.

This PRD gathers those seven so they are named in one place and in the order they depend on each other: the chain must exist before the signer rule can mean anything, and the liveness fact and the transfer are the two pieces that reach the interface. It decides nothing; the open questions below are carried from the sources.

## Requirements

### Machine liveness and offline facts

1. **Current fact: the machine admission registry records trust, not liveness.** Aves projects admitted remote issuers from the single Auth admission registry, and its own architecture record says so plainly: "Admission is not liveness: peer online state is `Unavailable`" ([`../aves/docs/architecture/aves/machine-domain.md`](../../../../../../aves/docs/architecture/aves/machine-domain.md)). 1005 Machine Domain, Design detail.
2. **Current fact: Yach renders liveness honestly, never as online and never as offline.** The shared machine row reads `MachineStatus.peers.online` and prints "Online state unavailable. Not checked, so not shown as online.", and the code says "Liveness is never inferred from trust; the engine reports it as unavailable" ([`pkg/src/ticket_ui/machine_row.rs`](../../../../../pkg/src/ticket_ui/machine_row.rs); [`pkg/src/config_ui/settings/machines.rs`](../../../../../pkg/src/config_ui/settings/machines.rs); [`pkg/src/application_ui/labels/machines.rs`](../../../../../pkg/src/application_ui/labels/machines.rs)). 2026-11-12 Machine + Coordination session, tasks 56 and 59.
3. **Current fact: the gate-controller machine and the other offline facts read "not reported."** The ticket's stage detail carries the placement machine, the delegation and the controller, and Terrain prints "Gate controller machine: not reported." when the fact is absent ([`pkg/src/ticket/read_model.rs`](../../../../../pkg/src/ticket/read_model.rs); [`pkg/src/application_ui/labels/project_view.rs`](../../../../../pkg/src/application_ui/labels/project_view.rs)). 2026-11-12 Machine + Coordination session, task 61.
4. **What is wanted: Yach can say whether a paired machine is reachable.** A machine that is asleep cannot start a stage, so the user needs the fact before sending work, not after (1005 Machine Domain, Running a stage on another machine: "To be paired, online and running Yach. If it's asleep, that stage can't start until it wakes").
5. **Absence must not borrow another state's form.** Unavailable has its own shape — a dashed outline — and Waiting is a hollow point with a reason; neither is a request for the user and neither is an error ([DESIGN.md](../../../../../DESIGN.md), "Color" and the principle "Show the truth").
6. **The signal is an Aves question first.** What the engine can observe about a peer, and how that observation stays out of the admission registry, is decided in Aves; Yach consumes the fact (1005 Machine Domain, Design detail "Auth narrows"; [`../aves/docs/architecture/aves/machine-domain.md`](../../../../../../aves/docs/architecture/aves/machine-domain.md)).
7. **Every machine view shows the same state line.** The project's Terrain, the flyover's Machines section, the ticket's Terrain and 1012 Refined Workshop's cross-project Machines screen read one fact with one wording, rather than four of each.

### Yach's own chain setup and client

8. **Current fact: Yach registers Aves' Coordination domain and reuses its record types.** The backend's domain list contains `DomainDescriptor::for_domain::<CoordinationDomain>("coordination")` among the Aves core domains, and Yach's machine binding, unbinding and rotation records are Aves' `SignedBody`, `MachineBound`, `MachineUnbound`, `UserId` and `DomainId` types applied locally ([`pkg/src/backend.rs`](../../../../../pkg/src/backend.rs), domains). 1006 Coordination Domain.
9. **Current fact: Yach never calls a Coordination operation.** No chain is created, no server is started, no transaction is submitted and no committed projection is read; Yach holds the record types, not the chain (2026-11-12 Machine + Coordination session, task 24 and the binding record: the chain initialization, the client, the store and the publication are not delivered).
10. **What is wanted: Yach can start a chain, submit a signed record and read a committed projection.** 1006 Coordination Domain requires the personal chain from first use, one execution record per attempt keyed by `execution_id`, and reads across chains with rights; none of that can happen while the domain is registered and idle (1006 Coordination Domain, requirements 1, 2, 7 and 10).
11. **Aves and Corv are read-only.** No Aves or Corv edit is permitted without explicit new user approval, and a gap stays blocked rather than silently reopening Aves (2026-11-12 Machine + Coordination session, binding lock).
12. **Two sources disagree about who owns the chain's application state.** The session's requirements put the transaction types, the records and the screens with Yach and the chain runtime and host application with Aves; the binding record then moved all blockchain records, context and operations into Aves' Coordination domain, dropped Yach's coordination directory and its registry, and left one `coordination.db` with Coordination-owned migrations. The contradiction is listed here, not resolved (2026-11-12 Machine + Coordination session, requirements §1 and §6; binding scope delta).

### Execution-signer enforcement

13. **Current fact: an execution record's signature is verified and nothing more.** Aves' coordination architecture says it plainly: signature verification is not universal authorization — execution and schema records check the signature but do not check signer registration; execution state transitions and schema JSON validity are checked separately ([`../aves/docs/architecture/aves/coordination-domain.md`](../../../../../../aves/docs/architecture/aves/coordination-domain.md); [`../aves/crates/aves/src/coordination/chain.rs`](../../../../../../aves/crates/aves/src/coordination/chain.rs)).
14. **So an execution record can carry a signature from a key that is neither a registered machine nor the user's root.** Nothing in the chain's application rules ties `ExecutionCreated`, `ExecutionLanded` or `ExecutionCancelled` to a signer that exists in the machine or user registry (1006 Coordination Domain, requirement 7 and its on-chain interface block).
15. **What is wanted: only a registered machine or the user root signs an execution record.** The settled rule for the build was that the application checks the signer is the current user key or a certified, unrevoked Sonya or machine key for that user (2026-11-12 Machine + Coordination session, requirements §6, signed transactions).
16. **The rule is per record type.** Identity rotation, revocation and machine binding require the user root; execution events require the recorded executing machine's certified key or the user root; ordinary project, Bill and unlock records keep their existing trusted boundaries (2026-11-12 Machine + Coordination session, requirements §5 and §6; the session plan, record-specific signing authority).
17. **This cannot land before Yach can submit a record.** Enforcement is a rule inside a chain application; with no chain, no client and no submitted record there is nothing to enforce (this PRD, "Yach's own chain setup and client").

### Personal regenesis (retired)

18. **Retired: the personal-chain Regenesis action is not wanted.** The build carried a user-only personal-chain Regenesis — export the committed state, import it into a successor chain with a reconfigured validator set, keeping the predecessor's history read-only — and the user retired it during that build (2026-11-12 Machine + Coordination session, requirements §6; the binding record, task 32).
19. **Retirement is a decision, not an unfinished task.** The task displays as Retired, counts as accepted in statistics only, and claims neither implementation nor build success (2026-11-12 Machine + Coordination session, binding record).
20. **What retirement does not touch.** Identity rotation and machine removal stay in scope, and neither is a regenesis (2026-11-12 Machine + Coordination session, requirements §4 and §5).
21. **The sketch is kept, not revived.** The recovery and regenesis record type stays in the preferred chain-type sketch as design detail; it is not an approved implementation and not a requirement ([archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), preferred chain-type sketch and MESH-07).

### Validator weighting, chain policy and attestations

22. **Current fact: every paired machine validates at equal power, and no ordinary selection or weighting control exists.** The build fixed equal power and deferred ordinary validator selection and weighting; the Aves domain takes its validator set with caller-supplied voting power at genesis (2026-11-12 Machine + Coordination session, requirements §6 and §14; [`../aves/docs/architecture/aves/coordination-domain.md`](../../../../../../aves/docs/architecture/aves/coordination-domain.md)).
23. **Weighting is the user's choice, never a pipeline Yach imposes.** How much power a validator carries is the user's decision; the archive is explicit that fixed validator counts and voting weights are not requirements ([archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), MESH-02; 1006 Coordination Domain, Design detail).
24. **Chain lag is never a defect.** Pending transactions may wait indefinitely until enough validators are online together; that is intended, it is never raised as a concern, and a waiting chain is not an error state in any view (2026-11-12 Machine + Coordination session, requirements §6; [DESIGN.md](../../../../../DESIGN.md), principle "Show the truth").
25. **Chain policies, thresholds, sandbox profiles, authorship and attestations are deferred, not designed.** The build deferred them; the archive holds them as candidate requirements and design questions, not approved implementations (2026-11-12 Machine + Coordination session, §14; [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), MESH-04 and the preferred chain-type sketch).
26. **Two sources disagree about where weighting lands.** The session deferred ordinary validator selection and weighting to "My profile", while 1009 My profile as designed holds the user's keys, credentials and Bills, carries no chain controls, and leaves its own "Show my personal chain" link out of the build until a chain viewer exists. The contradiction is listed, not resolved (2026-11-12 Machine + Coordination session, §14; 1009 My profile).
27. **Git refs, releases, pushers and sharing with other people are not here.** They belong to 1007 Publishing (2026-11-12 Machine + Coordination session, §14; 1006 Coordination Domain, Out of scope).

### Blob garbage collection in Aves Machine

28. **Current fact: unpinning a blob removes a tag, not the blob.** Aves' `UnpinContent` operation removes the pin tag, and its architecture record says "Unpin removes only the tag, not the blob" ([`../aves/crates/aves/src/machine/content.rs`](../../../../../../aves/crates/aves/src/machine/content.rs); [`../aves/docs/architecture/aves/machine-domain.md`](../../../../../../aves/docs/architecture/aves/machine-domain.md)).
29. **Current fact: the blob store is opened without a garbage collector.** Aves opens the store with `FsStore::load`, whose options come from `Options::new`; that constructor leaves `gc` as `None` ([`../aves/crates/aves/src/machine/peering.rs`](../../../../../../aves/crates/aves/src/machine/peering.rs); iroh-blobs 0.103.1, `store/fs.rs` `FsStore::load` and `store/fs/options.rs` `Options::new`).
30. **So an unprotected blob is never deleted.** With no garbage-collection configuration the store has no policy that reclaims unpinned data, and the machine's blob disk grows for as long as it exists (2026-11-12 Machine + Coordination session, task 39: "Machine unpin is not physical deletion (Aves SDK limit; Aves locked)").
31. **What is wanted: a released record's blob can be reclaimed.** The discarded-attempt retention ends by removing the retained file and its blob, while the chain's cancellation stays (2026-11-12 Machine + Coordination session, requirements §8, discarded-attempt retention).
32. **The fix is an Aves change: open the store with a garbage-collection configuration.** That is an edit to Aves' substrate preparation, which the binding lock forbids without explicit new user approval (2026-11-12 Machine + Coordination session, binding lock and binding scope delta).
33. **Yach's side of the same fact is already honest.** The retention sweep clears the payload and the release path reports that unpin is not physical deletion; nothing in Yach claims the blob is gone (2026-11-12 Machine + Coordination session, tasks 39 and 40).

### Thin-pack negotiation for repository transfer

34. **Current fact: every transfer sends the complete history.** The pack generator supports have boundaries, but the delegation launch and result paths send no haves, so the pack carries the whole history reachable from the wanted commits, written non-thin ([`pkg/src/project/transfer/serve.rs`](../../../../../pkg/src/project/transfer/serve.rs); [repository transfer architecture](../../../../engineering/architecture/repository-transfer.md)).
35. **Current fact: the receiver's 256 MiB limits are checked after the bytes are already in memory.** The ciphertext and the plaintext are each materialized whole and only then compared against the ceiling; the ingest adds a 256 MiB allocation limit, and a closure walk afterwards checks every wanted commit, parent, tree and blob ([`pkg/src/project/transfer/fetch.rs`](../../../../../pkg/src/project/transfer/fetch.rs); [repository transfer architecture](../../../../engineering/architecture/repository-transfer.md)).
36. **What is wanted: the receiver's have-boundary reaches the paths that do not use it.** The receiver already carries a want/have request; the negotiation is what is missing, not the mechanism (2026-11-12 Machine + Coordination session, requirements §9: "want/have walk (`Repository::revision_graph`)"; [repository transfer architecture](../../../../engineering/architecture/repository-transfer.md)).
37. **A thin pack needs a base the receiver can reach.** The ingest supplies no external thin-pack base lookup, so a thin pack is only safe when its base objects are already in the receiver's store; establishing that is part of the negotiation ([repository transfer architecture](../../../../engineering/architecture/repository-transfer.md)).
38. **The transfer is what carries work to another machine.** A stage on a build box fetches its starting commit and whatever history it lacks, and the result comes back the same way, so the size of a transfer is a fact the user feels on every move (2026-11-12 Machine + Coordination session, requirements §9; 1005 Machine Domain, Running a stage on another machine).

## Out of scope

- The Workshop's own screens and rooms, including the cross-project Machines screen: 1012 Refined Workshop.
- Gate policy, session attribution and the declined gate's face: 1015 Gates.
- The Diff and Review lenses: 1014 Diff and Review views.
- The user's keys, credentials and Bills, and the chain viewer on the Myself page: 1009 My profile.
- Git refs, releases, pushers and sharing with other people: 1007 Publishing.
- Capacity at the machine, dropped from the 1005 Machine Domain build.
- The pairing ceremony and the hardware root keys: 1005 Machine Domain and 1012 Refined Workshop.
- Aves' and Corv's internals beyond the changes named above; Aves stays read-only until the user says otherwise.
- The user's own repository practice, the working directory and Move here's checkout rules.

## Decided at implementation

- How Yach reaches the Coordination domain: a client, a host application, or generated operations.
- Which chain Yach creates first, when it is created, and what its genesis carries.
- Where the chain's application state and pending transactions live, given that the two sources differ.
- Where a liveness signal comes from and how often it is read.
- Which record types enforce which signer rule, and what happens to a record already on a chain that was signed by an unregistered key.
- The garbage-collection configuration Aves opens the blob store with, and when it runs.
- How the receiver computes a have-boundary, and what it sends when the two machines disagree about the history.

## Open questions

- Whether liveness comes from the peer connection itself, from a lease or an expiry, or from an explicit probe — and what a machine that has not answered for a while shows.
- Whether "unavailable" is one state or two: a machine known to be asleep, and a machine Yach has not asked.
- Where validator selection and weighting land in the interface, given that "My profile" and 1009 My profile do not agree.
- What a chain policy says that a gate policy does not, and whether the two are one thing under two names (1015 Gates).
- What an attestation proves, who may write one, and whether it belongs on a chain at all.
- Whether the blob garbage collector runs on a schedule, on demand, or only when the store closes — and what it must never reclaim.
- Whether the 256 MiB ceiling stays a ceiling or becomes a streaming budget, and how a thin pack's base is established safely.
