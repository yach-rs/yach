---
title: 1018 Project sharing
description: Brainstorming for sharing a project's work with teammates, the chains that would make it possible — Yach's own chain setup and client, execution-signer enforcement, the retired personal regenesis, validator weighting and chain policy — the machine plumbing underneath (liveness and offline facts, blob garbage collection in Aves Machine, thin-pack negotiation for repository transfer), and editing project values in Manage.
roadmap_row: aha
depends_on: [1015]
type: guide
updated: 2026-11-17
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/product/overview/01.system/about.md
  - docs/product/overview/03.stories/0000-onboarding/aha.md
  - docs/product/overview/03.stories/0000-onboarding/oh-yeah.md
  - docs/engineering/architecture/project-domain.md
  - docs/engineering/architecture/publishing-domain.md
  - docs/engineering/architecture/machine-pairing-and-removal.md
  - docs/engineering/architecture/repository-transfer.md
  - docs/engineering/guides/publishing-setup.md
  - docs/zarchives/early-iterations/orchestration.md
  - pkg/src/backend.rs
  - pkg/src/publishing/providers/yach_share.rs
  - pkg/src/project/canvas_context.rs
  - pkg/src/project/workspace/recipient.rs
  - pkg/src/project/transfer/serve.rs
  - pkg/src/project/transfer/fetch.rs
  - pkg/src/ticket/read_model.rs
  - pkg/src/ticket_ui/project_view.rs
  - pkg/src/ticket_ui/machine_row.rs
  - pkg/src/config_ui/settings/machines.rs
  - pkg/src/application_ui/labels/project_view.rs
  - pkg/src/application_ui/labels/machines.rs
  - pkg/content/agents/chief-of-staff.md
  - ../aves/crates/aves/src/coordination/chain.rs
  - ../aves/crates/aves/src/machine/peering.rs
  - ../aves/crates/aves/src/machine/content.rs
  - ../aves/docs/architecture/aves/coordination-domain.md
  - ../aves/docs/architecture/aves/machine-domain.md
---

**Roadmap row:** Aha (scoped — the Aha story "Review and return fixes" for the small team needs one teammate connected and the work selected for sharing, and the Aha row's Connect skill is where a machine, a pusher or a person is brought in. The chain setup and the liveness fact are what 1005 Machine Domain and 1006 Coordination Domain needed and did not get; the chain-policy and attestation tail is the deferred remainder of the same two PRDs, named here so it is not rediscovered in the Oh yeah row. The Manage half of this PRD carries editing project values, which 1004 Project system parked in the same row.) One piece is retired and three need an Aves change that a read-only lock forbids; each is named so it is not reopened by accident.

**Owner:** Yach. The interface is the project page's Manage tab and the project flyover's sections (`pkg/src/ticket_ui/`), and the project values themselves are the Project domain's record, slot catalogue, permission sets and canvas scripts (`pkg/src/project/`); the sharing pusher is the Publishing domain's `YachShare` node (`pkg/src/publishing/`); Yach owns the chain client, the record types, the machine facts and the transfer. Aves owns the chain runtime (its Coordination domain), the machine admission registry, the blob store, and the content encryption and recipients (its Machine operations). Three pieces need Aves to change — the signer rule, the blob garbage collection, and whatever a liveness signal turns out to be — and Aves is read-only, so each is named as a blocker rather than as Yach work. No new bus domain is proposed.

## Purpose

Sharing with teammates, the chains it depends on, the machine plumbing those chains run on, and editing project values in Manage are one unit of work. **Sharing with teammates** is tabled twice over and has no interface; the pusher that would carry it exists and refuses. **Chains** do not exist in Yach: Yach registers Aves' Coordination domain but never calls it, binds no project to a chain, and the one chain that instance can host is not initialized; the signer rule, validator weighting and chain policy all wait on that chain, and the personal regenesis that once came with it was retired. **The machine plumbing** underneath has three gaps the 2026-11-12 Machine + Coordination session left behind: a liveness fact the interface cannot state, a blob store that never frees anything, and a transfer that sends far more than it needs to. **Editing project values in Manage** was promised by the design, named by the project PRD and parked there with no design.

The chain is the membership source the pusher refuses without; the sharing interface is where the user would use it; Manage is the conversation in which the project's own values are edited. The pieces are named in the order they depend on each other: the chain must exist before the signer rule can mean anything, and the liveness fact and the transfer are the two machine pieces that reach the interface. This PRD names them together so they are not decided apart. It decides nothing; the open questions below are carried from the sources.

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

### Yach's own chain setup and client

24. **Current fact: Yach registers Aves' Coordination domain and reuses its record types.** The backend's domain list contains `DomainDescriptor::for_domain::<CoordinationDomain>("coordination")` among the Aves core domains, and Yach's machine binding, unbinding and rotation records are Aves' `SignedBody`, `MachineBound`, `MachineUnbound`, `UserId` and `DomainId` types applied locally ([`pkg/src/backend.rs`](../../../../../pkg/src/backend.rs), domains). 1006 Coordination Domain.
25. **Current fact: Yach never calls a Coordination operation.** No chain is created, no server is started, no transaction is submitted and no committed projection is read; Yach holds the record types, not the chain (2026-11-12 Machine + Coordination session, task 24 and the binding record: the chain initialization, the client, the store and the publication are not delivered).
26. **What is wanted: Yach can start a chain, submit a signed record and read a committed projection.** 1006 Coordination Domain requires the personal chain from first use, one execution record per attempt keyed by `execution_id`, and reads across chains with rights; none of that can happen while the domain is registered and idle (1006 Coordination Domain, requirements 1, 2, 7 and 10).
27. **Aves and Corv are read-only.** No Aves or Corv edit is permitted without explicit new user approval, and a gap stays blocked rather than silently reopening Aves (2026-11-12 Machine + Coordination session, binding lock).
28. **Two sources disagree about who owns the chain's application state.** The session's requirements put the transaction types, the records and the screens with Yach and the chain runtime and host application with Aves; the binding record then moved all blockchain records, context and operations into Aves' Coordination domain, dropped Yach's coordination directory and its registry, and left one `coordination.db` with Coordination-owned migrations. The contradiction is listed here, not resolved (2026-11-12 Machine + Coordination session, requirements §1 and §6; binding scope delta).

### Execution-signer enforcement

29. **Current fact: an execution record's signature is verified and nothing more.** Aves' coordination architecture says it plainly: signature verification is not universal authorization — execution and schema records check the signature but do not check signer registration; execution state transitions and schema JSON validity are checked separately ([`../aves/docs/architecture/aves/coordination-domain.md`](../../../../../../aves/docs/architecture/aves/coordination-domain.md); [`../aves/crates/aves/src/coordination/chain.rs`](../../../../../../aves/crates/aves/src/coordination/chain.rs)).
30. **So an execution record can carry a signature from a key that is neither a registered machine nor the user's root.** Nothing in the chain's application rules ties `ExecutionCreated`, `ExecutionLanded` or `ExecutionCancelled` to a signer that exists in the machine or user registry (1006 Coordination Domain, requirement 7 and its on-chain interface block).
31. **What is wanted: only a registered machine or the user root signs an execution record.** The settled rule for the build was that the application checks the signer is the current user key or a certified, unrevoked Sonya or machine key for that user (2026-11-12 Machine + Coordination session, requirements §6, signed transactions).
32. **The rule is per record type.** Identity rotation, revocation and machine binding require the user root; execution events require the recorded executing machine's certified key or the user root; ordinary project, Bill and unlock records keep their existing trusted boundaries (2026-11-12 Machine + Coordination session, requirements §5 and §6; the session plan, record-specific signing authority).
33. **This cannot land before Yach can submit a record.** Enforcement is a rule inside a chain application; with no chain, no client and no submitted record there is nothing to enforce (this PRD, "Yach's own chain setup and client").

### Personal regenesis (retired)

34. **Retired: the personal-chain Regenesis action is not wanted.** The build carried a user-only personal-chain Regenesis — export the committed state, import it into a successor chain with a reconfigured validator set, keeping the predecessor's history read-only — and the user retired it during that build (2026-11-12 Machine + Coordination session, requirements §6; the binding record, task 32).
35. **Retirement is a decision, not an unfinished task.** The task displays as Retired, counts as accepted in statistics only, and claims neither implementation nor build success (2026-11-12 Machine + Coordination session, binding record).
36. **What retirement does not touch.** Identity rotation and machine removal stay in scope, and neither is a regenesis (2026-11-12 Machine + Coordination session, requirements §4 and §5).
37. **The sketch is kept, not revived.** The recovery and regenesis record type stays in the preferred chain-type sketch as design detail; it is not an approved implementation and not a requirement ([archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), preferred chain-type sketch and MESH-07).

### Validator weighting, chain policy and attestations

38. **Current fact: every paired machine validates at equal power, and no ordinary selection or weighting control exists.** The build fixed equal power and deferred ordinary validator selection and weighting; the Aves domain takes its validator set with caller-supplied voting power at genesis (2026-11-12 Machine + Coordination session, requirements §6 and §14; [`../aves/docs/architecture/aves/coordination-domain.md`](../../../../../../aves/docs/architecture/aves/coordination-domain.md)).
39. **Weighting is the user's choice, never a pipeline Yach imposes.** How much power a validator carries is the user's decision; the archive is explicit that fixed validator counts and voting weights are not requirements ([archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), MESH-02; 1006 Coordination Domain, Design detail).
40. **Chain lag is never a defect.** Pending transactions may wait indefinitely until enough validators are online together; that is intended, it is never raised as a concern, and a waiting chain is not an error state in any view (2026-11-12 Machine + Coordination session, requirements §6; [DESIGN.md](../../../../../DESIGN.md), principle "Show the truth").
41. **Chain policies, thresholds, sandbox profiles, authorship and attestations are deferred, not designed.** The build deferred them; the archive holds them as candidate requirements and design questions, not approved implementations (2026-11-12 Machine + Coordination session, §14; [archived orchestration draft](../../../../zarchives/early-iterations/orchestration.md), MESH-04 and the preferred chain-type sketch).
42. **Two sources disagree about where weighting lands.** The session deferred ordinary validator selection and weighting to "My profile", while 1009 My profile as designed holds the user's keys, credentials and Bills, carries no chain controls, and leaves its own "Show my personal chain" link out of the build until a chain viewer exists. The contradiction is listed, not resolved (2026-11-12 Machine + Coordination session, §14; 1009 My profile).
43. **Git refs, releases and pushers are not here.** They belong to 1007 Publishing (2026-11-12 Machine + Coordination session, §14; 1006 Coordination Domain, Out of scope).

### Machine liveness and offline facts

44. **Current fact: the machine admission registry records trust, not liveness.** Aves projects admitted remote issuers from the single Auth admission registry, and its own architecture record says so plainly: "Admission is not liveness: peer online state is `Unavailable`" ([`../aves/docs/architecture/aves/machine-domain.md`](../../../../../../aves/docs/architecture/aves/machine-domain.md)). 1005 Machine Domain, Design detail.
45. **Current fact: Yach renders liveness honestly, never as online and never as offline.** The shared machine row reads `MachineStatus.peers.online` and prints "Online state unavailable. Not checked, so not shown as online.", and the code says "Liveness is never inferred from trust; the engine reports it as unavailable" ([`pkg/src/ticket_ui/machine_row.rs`](../../../../../pkg/src/ticket_ui/machine_row.rs); [`pkg/src/config_ui/settings/machines.rs`](../../../../../pkg/src/config_ui/settings/machines.rs); [`pkg/src/application_ui/labels/machines.rs`](../../../../../pkg/src/application_ui/labels/machines.rs)). 2026-11-12 Machine + Coordination session, tasks 56 and 59.
46. **Current fact: the gate-controller machine and the other offline facts read "not reported."** The ticket's stage detail carries the placement machine, the delegation and the controller, and Terrain prints "Gate controller machine: not reported." when the fact is absent ([`pkg/src/ticket/read_model.rs`](../../../../../pkg/src/ticket/read_model.rs); [`pkg/src/application_ui/labels/project_view.rs`](../../../../../pkg/src/application_ui/labels/project_view.rs)). 2026-11-12 Machine + Coordination session, task 61.
47. **What is wanted: Yach can say whether a paired machine is reachable.** A machine that is asleep cannot start a stage, so the user needs the fact before sending work, not after (1005 Machine Domain, Running a stage on another machine: "To be paired, online and running Yach. If it's asleep, that stage can't start until it wakes").
48. **Absence must not borrow another state's form.** Unavailable has its own shape — a dashed outline — and Waiting is a hollow point with a reason; neither is a request for the user and neither is an error ([DESIGN.md](../../../../../DESIGN.md), "Color" and the principle "Show the truth").
49. **The signal is an Aves question first.** What the engine can observe about a peer, and how that observation stays out of the admission registry, is decided in Aves; Yach consumes the fact (1005 Machine Domain, Design detail "Auth narrows"; [`../aves/docs/architecture/aves/machine-domain.md`](../../../../../../aves/docs/architecture/aves/machine-domain.md)).
50. **Every machine view shows the same state line.** The project's Terrain, the flyover's Machines section, the ticket's Terrain and 1012 Refined Workshop's cross-project Machines screen read one fact with one wording, rather than four of each.

### Blob garbage collection in Aves Machine

51. **Current fact: unpinning a blob removes a tag, not the blob.** Aves' `UnpinContent` operation removes the pin tag, and its architecture record says "Unpin removes only the tag, not the blob" ([`../aves/crates/aves/src/machine/content.rs`](../../../../../../aves/crates/aves/src/machine/content.rs); [`../aves/docs/architecture/aves/machine-domain.md`](../../../../../../aves/docs/architecture/aves/machine-domain.md)).
52. **Current fact: the blob store is opened without a garbage collector.** Aves opens the store with `FsStore::load`, whose options come from `Options::new`; that constructor leaves `gc` as `None` ([`../aves/crates/aves/src/machine/peering.rs`](../../../../../../aves/crates/aves/src/machine/peering.rs); iroh-blobs 0.103.1, `store/fs.rs` `FsStore::load` and `store/fs/options.rs` `Options::new`).
53. **So an unprotected blob is never deleted.** With no garbage-collection configuration the store has no policy that reclaims unpinned data, and the machine's blob disk grows for as long as it exists (2026-11-12 Machine + Coordination session, task 39: "Machine unpin is not physical deletion (Aves SDK limit; Aves locked)").
54. **What is wanted: a released record's blob can be reclaimed.** The discarded-attempt retention ends by removing the retained file and its blob, while the chain's cancellation stays (2026-11-12 Machine + Coordination session, requirements §8, discarded-attempt retention).
55. **The fix is an Aves change: open the store with a garbage-collection configuration.** That is an edit to Aves' substrate preparation, which the binding lock forbids without explicit new user approval (2026-11-12 Machine + Coordination session, binding lock and binding scope delta).
56. **Yach's side of the same fact is already honest.** The retention sweep clears the payload and the release path reports that unpin is not physical deletion; nothing in Yach claims the blob is gone (2026-11-12 Machine + Coordination session, tasks 39 and 40).

### Thin-pack negotiation for repository transfer

57. **Current fact: every transfer sends the complete history.** The pack generator supports have boundaries, but the delegation launch and result paths send no haves, so the pack carries the whole history reachable from the wanted commits, written non-thin ([`pkg/src/project/transfer/serve.rs`](../../../../../pkg/src/project/transfer/serve.rs); [repository transfer architecture](../../../../engineering/architecture/repository-transfer.md)).
58. **Current fact: the receiver's 256 MiB limits are checked after the bytes are already in memory.** The ciphertext and the plaintext are each materialized whole and only then compared against the ceiling; the ingest adds a 256 MiB allocation limit, and a closure walk afterwards checks every wanted commit, parent, tree and blob ([`pkg/src/project/transfer/fetch.rs`](../../../../../pkg/src/project/transfer/fetch.rs); [repository transfer architecture](../../../../engineering/architecture/repository-transfer.md)).
59. **What is wanted: the receiver's have-boundary reaches the paths that do not use it.** The receiver already carries a want/have request; the negotiation is what is missing, not the mechanism (2026-11-12 Machine + Coordination session, requirements §9: "want/have walk (`Repository::revision_graph`)"; [repository transfer architecture](../../../../engineering/architecture/repository-transfer.md)).
60. **A thin pack needs a base the receiver can reach.** The ingest supplies no external thin-pack base lookup, so a thin pack is only safe when its base objects are already in the receiver's store; establishing that is part of the negotiation ([repository transfer architecture](../../../../engineering/architecture/repository-transfer.md)).
61. **The transfer is what carries work to another machine.** A stage on a build box fetches its starting commit and whatever history it lacks, and the result comes back the same way, so the size of a transfer is a fact the user feels on every move (2026-11-12 Machine + Coordination session, requirements §9; 1005 Machine Domain, Running a stage on another machine).

### Editing project values in Manage

62. **The design says Manage is the home.** "Manage is Sonya's briefing and the home for editing project values" ([DESIGN.md](../../../../../DESIGN.md)).
63. **1004 Project system names the same place and the same limits:** "Manage is a conversation with Sonya about the project, the planned home for editing project values (machines, actors, delivery), never the Workshop."
64. **And parks it:** "Editing project values: parked as a Manage conversation; no design" (1004 Project system, Out of scope). The archived orchestration draft agrees on the place: "Project values (machines, actors, delivery, per-project overrides) are edited on the project's screens, through Manage" ([ORCH-04](../../../../zarchives/early-iterations/orchestration.md)).
65. **Current fact: Manage is Sonya's chat and nothing else.** The project view's Manage tab renders the chat, a loading state, a retry and a "provider required" state; there is no project-value editing surface ([`pkg/src/ticket_ui/project_view.rs`](../../../../../pkg/src/ticket_ui/project_view.rs)).
66. **Current fact: the project values that exist are project-scoped and typed.** The Project domain owns the project record (`id`, `name`, `root_path`, `created_at`), the slot catalogue (`ProjectSlotDefinition { name, schema }`, validated offline), the permission-set catalogue (`ProjectPermissionSet { id, name, created_at }`) and the two-layer canvas script store, whose project row wins over the global default ([project domain architecture](../../../../engineering/architecture/project-domain.md)).
67. **Current fact: the route into Manage from setup is missing.** "Readiness and Actors 'Choose' has no route into Manage (review A2, unfixed); a project-scoped `OpenManage` command is not registered" ([publishing domain architecture](../../../../engineering/architecture/publishing-domain.md)); 1007 Publishing requires that "Setup starts at Readiness or Actors (Choose), through Sonya in Manage".
68. **Editing is a conversation, not a form.** 1004 Project system parks it "as a Manage conversation"; the Workshop is never the home of project values (1004 Project system; 1010 Workshop: "Project screens manage the project … project values edited through Manage").
69. **A project value stays the project's.** Work is personal and never becomes project policy or another user's configuration (1010 Workshop); items and metadata use project-defined JSON Schema slots ([PRODUCT.md](../../../../../PRODUCT.md)).
70. **Editing a value never touches the disk.** It changes what Yach knows about the project; it never searches, scans or reveals anything outside the project directory the user handed over ([PRODUCT.md](../../../../../PRODUCT.md)).
71. **Which values come first is open.** 1004 Project system names machines, actors and delivery, plus per-project overrides; the flyover's Machines, Actors and Network sections show the same things, and the Terrain tab and the flyover's machine sections belong to 1005 Machine.

## Out of scope

- The Yach pusher's node kinds, credential custody, provider registry and durable outcomes; Git refs, releases and other pushers: 1007 Publishing.
- Gate policy, agent-decision attribution, session attribution, messaging approvals and the declined gate's face: 1015 Gates.
- The Diff and Review lenses, and reading a teammate's records across chains: 1014 Diff and Review views.
- The Workshop's rooms, researchers and refined screens, including where sharing defaults are tuned and the cross-project Machines screen: 1010 Workshop and 1012 Refined Workshop.
- The user's keys, credentials and Bills, and the chain viewer on the Myself page: 1009 My profile.
- The pairing ceremony, machine removal and the hardware root keys: 1005 Machine, 1006 Coordination and 1012 Refined Workshop.
- Envelope encryption's construction, the hardware root key design and its security review: 1012 Refined Workshop's hardware root keys research.
- Capacity at the machine, dropped from the 1005 Machine Domain build.
- The first touch of Manage and the unlock machinery around it: 1003 Onboarding sequences.
- The project's ticket and task views: 1004 Project system.
- Aves' and Corv's internals beyond the changes named above; Aves stays read-only until the user says otherwise.
- The user's own repository practice, the working directory and Move here's checkout rules.

## Decided at implementation

- How Yach reaches the Coordination domain: a client, a host application, or generated operations.
- Which chain Yach creates first, when it is created, and what its genesis carries.
- Where a project's chain binding lives, how it is created, and how the Aves instance's single active chain is used for it.
- Where the chain's application state and pending transactions live, given that the two sources differ.
- Whether the membership read is a Project-domain fact or a Publishing-domain one, and how the pusher consumes it.
- Which record types enforce which signer rule, and what happens to a record already on a chain that was signed by an unregistered key.
- How the sharing interface is reached from a project, and what it shows about a recipient.
- How an unavailable recipient, an offline teammate and a revoked key are worded.
- Where a liveness signal comes from and how often it is read.
- The garbage-collection configuration Aves opens the blob store with, and when it runs.
- How the receiver computes a have-boundary, and what it sends when the two machines disagree about the history.
- Which project values Manage can edit, and how a conversation changes one.
- The Manage conversation's commands, and how an edited value is confirmed and shown afterwards.

## Open questions

- How read rights are granted — per ticket record, per project — and how the agreed record schema relates to the validator-governed project spec (1006 Coordination; ORCH-10f).
- Collective membership policy: which paired machines join which chains, and how (1006 Coordination).
- How a shared record appears in River, and who sees what about a teammate's work (ORCH-10f; 1014 Diff and Review views).
- How a recipient is identified and reached without inventing user discovery or a manual recipient list (1007 Publishing).
- Whether sharing stays a pusher destination or becomes a first-class project surface (1004 Project system; 1012 Refined Workshop).
- Whether a teammate who does not use Yach is served by the shared record or by a conventional diff and summary ([Aha stories](../../../overview/03.stories/0000-onboarding/aha.md); [Oh yeah stories](../../../overview/03.stories/0000-onboarding/oh-yeah.md)).
- Where validator selection and weighting land in the interface, given that "My profile" and 1009 My profile do not agree.
- What a chain policy says that a gate policy does not, and whether the two are one thing under two names (1015 Gates).
- What an attestation proves, who may write one, and whether it belongs on a chain at all.
- Whether liveness comes from the peer connection itself, from a lease or an expiry, or from an explicit probe — and what a machine that has not answered for a while shows.
- Whether "unavailable" is one state or two: a machine known to be asleep, and a machine Yach has not asked.
- Whether the blob garbage collector runs on a schedule, on demand, or only when the store closes — and what it must never reclaim.
- Whether the 256 MiB ceiling stays a ceiling or becomes a streaming budget, and how a thin pack's base is established safely.
- Which project values Manage edits first, and whether the flyover's own sections keep an edit path (1004 Project system; 1005 Machine).
