---
title: 1001 Application readiness
description: Foundational requirements for application storage, flow execution workspaces, permission sets, and harness session control and continuity.
roadmap_row: ok
depends_on: []
type: guide
updated: 2026-11-09
references:
  - PRODUCT.md
  - DESIGN.md
  - docs/product/zarchives/early-iterations/orchestration.md
---

**Status:** Ready (user, 2026-11-07): engineering can pull it. Not implemented.

**Roadmap row:** OK. It is first in the build order: every flow, including the Just do it session, needs a prepared workspace and a session working in it from first use. It depends on no other PRD.

**Owner:** Aves Flow (takeoff and landing are a change to the flow system), Corv (reusable harness and provider integration) and Yach (application policy, permission buckets, Continue in ▾).

## Purpose

Before a ticket can run any work, the application has to be ready for it: its own database, a workspace the flow runs in, and a session that works there with exactly the tools and permissions the flow grants.

- **The database.** Yach, Hiru and Sluice may eventually share a configuration directory, so Yach's application database must not collide with theirs through a generic filename.
- **The workspace.** Takeoff and landing are workspace actions in Flow. Takeoff completes before the flow's blackboard may begin ticking; landing runs once the last tick has completed or a timeout has fired. This is an app-controllable evolution of Aves Flow's rudimentary workspace setup and teardown; Flow's current behaviour remains the default for applications that don't opt in. Landing archives and records; it never publishes.
- **The session.** A session is an actor inside a flow. Yach owns each ACP session and decides per flow what the agent can do, starting with which Yach MCP tools the session sees. Permissions belong to flows, not agents. Every session has exactly one controller at a time, Yach or the harness app, and Continue in ▾ hands it between them.

Everything here works on a single machine; nothing in OK needs a second machine or a paired peer.

## Requirements

### Application database

1. **Yach's application database is named `yach.db`.** Today it is `<config_dir>/data.db`; the new name is not implemented yet.
2. **User Work preferences and project selections live in Yach's machine-local database.**
3. **There is no migration from `data.db`;** Yach simply opens `yach.db`. A distinct filename alone does not make it safe to share every other resource in the configuration directory.

### Workspace: takeoff and landing

1. **Takeoff is workspace setup that completes before the flow's blackboard may begin ticking,** and landing is workspace settling that runs once the last tick has completed or a timeout has fired ([ORCH-07a](../../../zarchives/early-iterations/orchestration.md)).
2. **Aves Flow's rudimentary workspace setup and teardown evolves into takeoff and landing the application can control:** seeding, materializing the execution root, checkpoint 0, discard on restart; Flow's current behaviour stays the default ([ORCH-07a](../../../zarchives/early-iterations/orchestration.md); Design detail below).
3. **Every job has a takeoff that obtains and decrypts the authorized inputs required for its work and prepares the resulting state and execution posture.** Mechanical invariants are distinguished from user/agent-configurable preparation, containment and capability choices; takeoff must not proceed with encrypted inputs it cannot access or decrypt ([ORCH-08](../../../zarchives/early-iterations/orchestration.md)). Until 1006 Machine nothing is encrypted, so in OK takeoff has no encrypted inputs; that risk is accepted.
4. **A job can use a defined workspace root and scope;** in the planning/perform example, planning can designate an equal or narrower root for subsequent work ([ORCH-09](../../../zarchives/early-iterations/orchestration.md)).
5. **Every job has a landing that settles the workspace and records the work:** it reads the final state (never a dirty working directory), archives it, produces the job's piece of the ticket's record (its Parquet file and decoding schema, stamped for the participating agents), and records the job's state; landing runs whatever the outcome (succeeded, failed, timed out or otherwise) ([ORCH-10](../../../zarchives/early-iterations/orchestration.md)).
6. **Landing archives and records; it never publishes.** Publishing is the ticket's optional last node, built by 1005 Publishing; agents never receive a pusher's credential ([ORCH-10a](../../../zarchives/early-iterations/orchestration.md); [ORCH-11](../../../zarchives/early-iterations/orchestration.md)).
7. **Everything in a session is one of three kinds: root, work or scratch, and only work survives landing.** The root is added at takeoff (loaded into the workspace, and referenced from the job's Parquet so takeoff can rebuild it); the work (the jj changes) is the one thing landing keeps, as the commit and the job's Parquet; everything else is scratch (build outputs, caches added during the session, anything the session changed outside its work), mutable, never surviving, cleared by landing's archiving ([ORCH-10g](../../../zarchives/early-iterations/orchestration.md)).
8. **Landing records how the root was assembled, typed so takeoff can always map it again:** for each seed, what kind it is, where it was mounted in the workspace, its `iroh-blob://` reference, and what it was keyed on (for example the commit). If a seed's content is gone, takeoff still knows exactly what was loaded and rebuilds it from Git, saying so ([ORCH-10h](../../../zarchives/early-iterations/orchestration.md)).
9. **Builds, verification and publishing run in flows, not as part of landing;** the exact lifecycle of landing and its capabilities remains to be specified ([ORCH-11](../../../zarchives/early-iterations/orchestration.md)).

### Sessions: tooling, permissions and control

1. **Permissions belong to flows, not agents.** Yach decides per flow what the agent can do, including whether the session's MCP servers include the relevant Yach tools ([ORCH-10c](../../../zarchives/early-iterations/orchestration.md); 1003 Onboarding sequences "One thing safer in each Aha"). Yach does not manage a session's environment or forge CLI credentials.
2. **Permissions are grouped into named buckets,** for example read-only, build, forge write, registry publish, destructive git; a flow grants or withholds a bucket as a unit ([ORCH-10d](../../../zarchives/early-iterations/orchestration.md)). Buckets are harness-neutral, like skills; applying them to a harness is 1004 Project system.
3. **Session handoff is best-effort tracking:** Yach records whether the session is being used through Yach or the harness app, joins the provider-owned session and caches results. It cannot prohibit another app from driving that session.
4. **Sessions can be handed to the harness app and brought back.** These actions track where to use the session, not exclusive control. The controls (Open in Yach, Continue in ▾, Bring back to Yach) are drawn by 1002 Ticket system.
5. **Quick steer to Sonya stays available either way.**
6. **Work uses existing ACP harnesses rather than a replacement harness;** where the chosen composition relies on a harness's own sandbox, that boundary must be represented honestly ([ORCH-06](../../../zarchives/early-iterations/orchestration.md)).
7. **The user and the agent each have their own directory:** the user works in their own project folder, which Yach never edits during a flow; the agent works in the flow's ephemeral directory, prepared by takeoff with responsive local development tooling, and its work returns to the user's repository through jj ([ORCH-07](../../../zarchives/early-iterations/orchestration.md)).
8. **Handing a session to a harness app depends on the open session-continuity proof point:** Yach states the intent; actual cross-app continuity is to be proved, not claimed ([ORCH-10e](../../../zarchives/early-iterations/orchestration.md); [PRODUCT.md](../../../../../PRODUCT.md) principle 6).
9. **Yach can tell when a flow's work has completed,** so the gate after it knows its flow is done ([ORCH-05](../../../zarchives/early-iterations/orchestration.md)).

## Design detail (carried from the retired proposed architecture)

These add to the requirements above. Anything marked candidate or open is not settled.

### Workspace

- **Flow's current defaults** are graph seeds and node content roots, execution-root materialization, checkpoint 0 with rollback, discard of dirty roots on restart, and retention. They stay the behaviour for applications that don't take control.
- **Mechanical invariants, configurable recipes.** Takeoff's safety and lifecycle invariants are mechanical; users and agents configure recipes such as workspace scope, preparation, containment and capabilities. Planning can select preparation profiles, runtime and capability needs, reusable content layers and cache warming; mechanical takeoff executes the authorized recipe so agents don't prepare their own environments. Missing required authorization or content stops takeoff.
- **Root lineage.** In the plan → perform → publish example, the project root goes to planning, which designates an equal or narrower root for perform; landing can use both the state before perform and the state after it. In other compositions the job defines its inputs and boundaries.
- **Landing for the cluster.** Landing organizes and stamps the work record on behalf of the participating agents and extracts typed details from the repository and work record; it applies equally to a single interactive session. Content-addressed references can bind inputs, output and separately stored layers. The order and atomicity of object publication, collective transitions and external side effects, including failed or repeated attempts, need design.
- **Three identities.** Keep **logical work identity**, **versioned work state** and **physical workspace** separate. The plan or work order and each attempt must stay traceable through rewrites, review and landing. Iteration 1's mapping (a plan or work order to a jj change ID, execution and review attempts to commit IDs) is a design candidate, not a claim that every edit becomes an append-only commit; a separate event or evidence record may be needed. Don't assume each file write creates a recoverable commit, a jj change ID is an append-only execution log, a workspace confines anything, or sccache keeps target directories small. Collaborators must stay able to use ordinary Git and their own harnesses.
- **Stable views.** Concurrent workers and reviewers need stable views: distinct workspaces are one option; switching a shared workspace needs coordination for as long as any reader, build, test or user relies on its state. A user can inspect or load mid-flight or completed work into a chosen directory, with context and evidence, without silently overwriting dirty or untracked work; conflicts and unavailable inputs are visible. An execution directory or copy-on-write clone is not a security sandbox.
- **Retention.** Active state, retained evidence and disposable artifacts have different lifetimes. Apply bounded, user-governed retention and reference-aware cleanup only after required recovery and evidence are durably available; never destroy another active job, the user's work or shared repository or cache data. Don't adopt the early iterations' aggressive Git/jj garbage collection as a default.
- **Record format.** Each job's file is a Zstd-compressed Parquet object with its decoding schema, produced at landing and available through iroh. A stable core plus optional, versioned extensions is an explored shape, not a final schema; landing detects typed details from the repository and work record, including mixed-language data.
- **Checkpoints are a separate concern.** In-flight Flow checkpoints recover execution; they are distinct from the ticket's record and the collective job record.

### Sessions

- **Start from what the user has.** The user's harness, editor, commands, project guidance and isolation remain the starting point where supported. A user-provided harness sandbox can stay authoritative where the flow chooses it; an interactive local workspace should support fast editing and tooling.
- **Quick steer goes to Sonya**, the chief of staff spanning all of the user's Yach, never to a builder session.

## Out of scope

- The takeoff schema's exact fields and scope: open.
- The lifecycle of landing's capabilities: open.
- Publication flows and external-destination pushers (GitHub, crates.io): 1005 Publishing. Encrypted sharing through the Yach pusher: 1007 Coordination.
- The ticket's record as a whole (reopening, display levels, provenance): owned by 1002 Ticket system.
- More than one machine: capacity across machines and moving work between them come with 1006 Machine; how Work preferences and project selections reach the user's other authorized machines is to be designed.
- The bucket set's final composition and who defines it (platform defaults, Workshop, project): open.
- How a session shows which buckets it holds: open.
- Detailed harness coverage beyond OpenCode: open.

## Decided at implementation

- How `yach.db` stays compatible with a shared configuration directory.
- The exact takeoff schema fields.
- How root/work/scratch rules are enforced (the workspace is not a sandbox; enforcement depends on the isolation the user sets up, [ORCH-10g](../../../zarchives/early-iterations/orchestration.md)).
- The Parquet schema's exact fields per job (additive, per [ORCH-10b](../../../zarchives/early-iterations/orchestration.md)).
- How `iroh-blob://` references travel with the record and how their lifecycle is managed.
- Continue in ▾ mechanics.

## Open questions

- The takeoff schema's exact fields and scope, and its relationship to ticket work management and project schema ([ORCH-08a](../../../zarchives/early-iterations/orchestration.md)).
- The exact universal takeoff and landing steps and enforcement boundaries.
- The exact lifecycle of landing and its capabilities ([ORCH-11](../../../zarchives/early-iterations/orchestration.md)).
- The bucket set and who defines it (platform defaults, Workshop, project) ([ORCH-10d](../../../zarchives/early-iterations/orchestration.md)).
- How a session shows which buckets it holds ([ORCH-10d](../../../zarchives/early-iterations/orchestration.md)).
- Session continuity into the harness app (an unproven proof point).
