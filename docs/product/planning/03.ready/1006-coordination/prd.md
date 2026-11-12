---
title: 1006 Coordination Domain
description: Designed personal chains, reconcile-or-retire machine pairing, and project collectives.
roadmap_row: aha
depends_on: [1002, 1005]
type: guide
updated: 2026-11-12
references:
  - PRODUCT.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Designed (user, 2026-11-07; encrypted sharing moved to 1007 Publishing, 2026-11-12); product and design are happy with it, engineering hasn't signed off. Not implemented. The personal chain stays invisible unless the user asks to see it.

**Roadmap row:** Aha (full build — the Aha row's Connect skill pairs a second machine, which runs the personal-chain reconcile-or-retire; project collectives carry the Aha and Oh yeah work that follows).

**Owner:** Aves for personal chains and project collectives.

## Purpose

Every user always has their own personal chain, from first use and on a single machine, separate from any project's collective. It is where the user's own state is registered and kept in step across their machines: Sonya and her project, the user's authorized machines, unlocks and Bills, and the entropy for playful choices. Pairing two of the user's machines ends in one chain in one of two ways: reconcile or retire. Project collectives sit alongside, for the work a project does. This PRD builds the personal chain, the reconcile-or-retire on pairing, and project collectives. It builds after 1005 Machine and before 1007 Publishing, which owns encrypted sharing with other Yach users through the Yach pusher (user, 2026-11-12).

## Requirements

1. **Every user always has their own personal chain, from first use and on a single machine** — separate from any project's collective; it holds Sonya and her project, authorized machines, unlocks and Bills, and the entropy for playful choices ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
2. **The personal chain runs locally with no other participant until the user adds a machine** ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)). Users who started before this PRD lands get their chain then: their OK-era key, unlocks and Bills are registered on it.
3. **Pairing two of the user's machines, each with its own personal chain, ends in one chain in one of two ways** — the two are reconciled into a new chain with reconfigured validators, or one chain is retired and the other continues with the joining machine as a validator ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
4. **The mechanics of reconcile-or-retire belong to the chain's ABCI app** — adding a validator is an ordinary validator-set update returned by the application; reconciling is application logic that merges both chains' state deterministically and seeds a new chain's genesis from the result (CometBFT itself does not merge chains) ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
5. **Reconciliation should almost always succeed automatically** — because both the chain history and Git record what happened on each machine; when it cannot, the user is in an unusual state: their agents (Sonya first) work it out with them and report what happened so Yach can learn from it, rather than Yach guessing ([ORCH-05c](../../../zarchives/early-iterations/orchestration.md)).
6. **The Sonya project is always registered on the user's own chain** — a single-machine user's chain runs locally, so this never requires a second machine ([ORCH-05b](../../../zarchives/early-iterations/orchestration.md)).
7. **The collective maintains one state machine and record per flow execution (keyed by `execution_id`, one per attempt), tracking the multi-BT execution and its relevant state references** — typed events update a fixed disposition enum: Created, Cancelled or Landed; Landed and Cancelled are sent by the landing ceremony after the gate ([ORCH-21](../../../zarchives/early-iterations/orchestration.md)).
8. **Iroh references are URL strings using `iroh-blob://` or `iroh-doc://` followed by the corresponding native stringified identifier** — no separate document-state hash is added ([ORCH-21](../../../zarchives/early-iterations/orchestration.md)).
9. **The chain preserves the schema timeline** — registrations and completions use the version active when their event is recorded, without retroactively reinterpreting earlier records; each flow execution's Parquet file is produced only at that execution's landing, with its decoding schema, under the schema version active then ([ORCH-21a](../../../zarchives/early-iterations/orchestration.md)).
10. **Reading records across chains, with rights** — one project can have several connected chains (the project collective plus collaborators' personal chains); wherever the user has read rights, they can see the details of any flow's work, including flows that never ran on their machine and flows composed differently from theirs: Yach loads a workspace with that record's Parquet files and their decoding schemas and lets the user (and their agents) work through it. It needs the other party to have archived under the project's agreed schema ([ORCH-10f](../../../zarchives/early-iterations/orchestration.md)).

## Design detail (carried from the retired proposed architecture)

These add to the requirements above. Anything marked candidate or open is not settled.

- **Reusable Aves infrastructure.** Collective policy coordination is Aves infrastructure, not a second Yach runtime. CometBFT over paired iroh transport is a candidate, not a verified integration or settled protocol.
- **What the collective decides.** The collective negotiates read and mutation authority and execution policy; iroh carries content and transport, not automatic confidentiality or consensus. Pairing, peer admission, payload authorization and decryption are separate boundaries. Delegation must not require a machine to keep the user's secret, and a namespace capability alone must not be assumed to decrypt content.
- **Iroh references.** The part after `iroh-blob://` or `iroh-doc://` is iroh's native stringified identifier, never a capability-bearing ticket; verify the exact serialization against Aves' pinned iroh versions. A namespace alone must not be assumed to identify a historical document state. Whether an execution record keeps input and output refs or changes a single ref is open, as are tuple fields and point-in-time document semantics.
- **Project schema on chain.** The chain keeps the project's JSON Schema, platform minimums and validator-authorized schema-version history. Project JSON can be referenced by either iroh form and must conform to the schema active for it, whether its content is immutable or mutable. A separate takeoff schema should cover what a machine needs to prepare and start a flow execution; its fields are open.
- **[Iteration 9](../../../zarchives/early-iterations/iteration-9.md) chain types are the preferred starting point** (the earlier claim, heartbeat and expiry job events are superseded by the per-execution Created / Cancelled / Landed record):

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

- The machines themselves, their keys and pairing: 1005 Machine.
- Pushers, the publication flow and encrypted sharing with Yach users through the Yach pusher: 1007 Publishing.

## Decided at implementation

- The ABCI application's state model and encoding.
- The project collectives' topology.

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

```rust
//! On-chain ABCI types for the harness (sketch, 2026-11-04).
//! Everything on chain is hashes, IDs and public keys. Each record is signed with a //! purpose label; one domain = one chain. CI never writes to the chain: it reads a //! Release, fetches the blob, checks blake3, and publishes.

use uuid::Uuid;

// ---- primitives ----
pub type Hash = [u8; 32];        // blake3
pub type UserId = [u8; 32];      // ed25519 pubkey
pub type MachineId = [u8; 32];   // iroh node id (ed25519)
pub type EncKey = [u8; 32];      // x25519 pubkey (HKDF-derived, epoch'd)
pub type DocId = [u8; 32];       // iroh doc (manifest)
pub type DomainId = Hash;
pub type Sig = [u8; 64];
pub type CommitId = [u8; 20];

/// sig over: purpose_label || domain_id || borsh(body). Portable records omit domain_id.
pub struct Signed<T> { pub body: T, pub signer: [u8; 32], pub sig: Sig }

// ---- policy types ----
pub enum Visibility {
    Full,                                   // real user and machine IDs in records
    Pseudonymous { blind_key_epoch: u32 },  // IDs replaced by HMAC(domain_secret[epoch], id)
    ProofOnly,                              // only hashes and verdicts; signers proven, not named
}

pub enum Threshold {
    AnyOf { k: u16, of: Vec<UserId> },              // k of a fixed maintainer set
    Weighted { min: u32, weights: Vec<(UserId, u32)> },
    Role { k: u16, role: RoleId },                  // k holders of a capability-defined role
    All(Vec<Threshold>),                            // e.g. 2 maintainers AND 1 security reviewer
    Any(Vec<Threshold>),
}

/// Ordered so policy can say "at least X". Wasm isolates hardest but can do least;
/// split into (strength, breadth) if that ordering becomes a problem.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub enum IsolationClass {
    None,        // bare host process (trusted dev only)
    Process,     // bwrap/seccomp, Landlock, Seatbelt
    Container,   // runc / OCI namespaces
    UserKernel,  // gVisor
    MicroVm,     // Firecracker, Cloud Hypervisor, Kata
    Wasm,        // WASI
}

// ---- registry ----
pub struct UserRegistered { pub user: UserId, pub enc: EncKey, pub enc_epoch: u32 } pub struct UserEncRotated { pub user: UserId, pub enc: EncKey, pub enc_epoch: u32 } pub struct UserRevoked    { pub user: UserId }

pub struct MachineRegistered { pub machine: MachineId, pub validator_key: [u8; 32], pub profiles: Vec<Hash> } // signed by machine
pub struct MachineBound   { pub user: UserId, pub machine: MachineId, pub rights: Rights, pub expires_at: u64 } // signed by user
pub struct MachineUnbound { pub user: UserId, pub machine: MachineId, pub compromised_from: Option<u64> }

pub struct CapabilityGranted { pub cap: Hash, pub issuer: UserId, pub subject: Subject, pub scope: Scope, pub parent: Option<Hash>, pub expires_at: u64 }
pub struct CapabilityRevoked { pub cap: Hash }
pub enum Scope { Regions(Vec<RegionId>), Refs(Vec<RefPattern>), Jobs(JobFilter), Read(Vec<DomainId>) }

/// Immutable; id = blake3(canonical body). Any change is a new profile.
pub struct SandboxProfile {
    pub id: Hash,
    pub runtime_class: RuntimeClass,
    pub runtime_version: String,
    pub isolation: IsolationClass,
    pub caps: RuntimeCaps,
    pub policy_hash: Hash,
    pub materializer: RootKind,   // HostTree | Overlay | BlockImage | Preopens
    pub platform: Platform,
}

pub struct DomainPolicy {
    pub visibility: Visibility,
    pub schema_versions: Vec<u16>,
    pub regions: Vec<(RegionId, Threshold)>,   // e.g. src/auth => 3 of 5
    pub release_threshold: Threshold,
    pub author_excluded: bool,                  // author can't count toward a threshold
    pub min_isolation: Option<IsolationClass>,
}

// ---- flow executions (a job on chain is one flow execution; manifest = iroh doc, blake3-hashed) ----
// One record per execution, keyed by execution_id (one per attempt; retries get new records), with a fixed
// disposition: Created, then Cancelled or Landed (1006 req 7). No claims, leases, heartbeats or expiry on chain.
pub type ExecutionId = Uuid;     // Aves FlowExecutionId
pub type FlowId = Uuid;          // Aves FlowId
pub enum ExecutionDisposition { Created, Cancelled, Landed }
pub struct ExecutionCreated   { pub execution_id: ExecutionId, pub flow_id: FlowId, pub input_manifest: DocId, pub input_hash: Hash, pub parent_execution_id: Option<ExecutionId>, pub required_cap: Hash, pub required_profile: ProfileReq }
pub struct ExecutionCancelled { pub execution_id: ExecutionId }
pub struct ExecutionLanded    { pub execution_id: ExecutionId, pub output_manifest: DocId, pub output_hash: Hash, pub schema: u16, pub status: ExecutionStatus }

// ---- authorship + verification ----
pub struct Authored { pub manifest_hash: Hash, pub author: UserId }  // portable: no domain, still purpose-labelled
pub struct Attested { pub manifest_hash: Hash, pub verifier: UserId, pub machine: MachineId, pub profile: Hash, pub flake_lock: Hash, pub suite: Hash, pub result: Verdict }

// ---- git refs (pushed to git first, then confirmed here) ----
pub struct RefUpdated { pub name: String, pub old: Option<CommitId>, pub new: CommitId, pub manifest_hash: Hash }
pub struct Release    { pub tag: String, pub commit: CommitId, pub artifact_blake3: Hash, pub blob: Hash } // validators link tag -> commit -> artifact

// ---- recovery ----
pub struct Regenesis { pub prev_chain: DomainId, pub last_trusted_height: u64, pub state_hash: Hash, pub registry_snapshot: Hash }

// ---- the tx ----
pub enum Tx {
    UserRegistered(Signed<UserRegistered>), UserEncRotated(Signed<UserEncRotated>), UserRevoked(Signed<UserRevoked>),
    MachineRegistered(Signed<MachineRegistered>), MachineBound(Signed<MachineBound>), MachineUnbound(Signed<MachineUnbound>),
    CapabilityGranted(Signed<CapabilityGranted>), CapabilityRevoked(Signed<CapabilityRevoked>),
    SandboxProfile(Signed<SandboxProfile>), DomainPolicy(Vec<Signed<DomainPolicy>>),
    ExecutionCreated(Signed<ExecutionCreated>), ExecutionCancelled(Signed<ExecutionCancelled>), ExecutionLanded(Signed<ExecutionLanded>),
    Authored(Signed<Authored>), Attested(Signed<Attested>),
    RefUpdated(Vec<Signed<RefUpdated>>), Release(Vec<Signed<Release>>),   // Vec = quorum signatures
    Regenesis(Vec<Signed<Regenesis>>),
}

// check_tx / finalize_block enforce: strict sig verification under each purpose label; // machine bound to user and capability covering scope; forward-only execution disposition // (Created -> Cancelled | Landed, each exactly once, keyed by execution_id); Threshold evaluation for refs and releases // (author_excluded); min_isolation at execution creation; exact schema versions, unknown fields rejected.
```
