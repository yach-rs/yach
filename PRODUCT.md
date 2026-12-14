# Yach Product

<!-- impeccable:product-schema 1 -->

> **Never invade the user's disk.** Like an editor, Yach (and Sonya, and every agent it runs) only ever touches its own defined directories, such as its configuration directory, and the project directories the user explicitly gives it. It never searches, scans or wanders the user's hard drive looking for anything. This is non-negotiable and overrides convenience everywhere in the product.

What Yach is, who it's for, its principles, concepts and roadmap live in one place: the [product overview](docs/product/overview/01.system/about.md). This file keeps only what the design tooling needs and the product's current reality.

## Platform

web

The inherited application is native Rust/GPUI with GPUI Kit. `web` above is an Impeccable tooling classification, not a browser product commitment. Linux, macOS, and Windows infrastructure is inherited, not verified platform support. Mobile and web delivery are not established targets.

## Users

Developers directing agent-assisted work, guided by five personas.

## Product Purpose

Yach helps those who craft code guide their team to build the right thing… correctly.

## Product Principles

Kept in the product overview.

## Capabilities and Constraints

- **Approved 1002 direction, landed for the Project, Ticket and Gate bus domains:** the readiness/workspace service arrangement is replaced by those three domains. The Ticket domain owns a durable ordered sequence of stages; each stage is a fixed (regular Aves child flow, gate) pair, with no upper stage limit, optionally ending in one publication entry that dispatches a regular Aves publish flow without a gate. A stage's gate is a policy selection — a configured quorum of reviewer roles, or a gate the user opens — not a node kind: the ticket is not itself an Aves Flow and carries no wrapper node kinds; no live Flow-graph editing or rebase exists. Child flows may themselves contain BTs; the ticket does not. Fixed ticket tabs contain agent-written Rhai canvases using themed blocks, registered commands and project-defined JSON Schema slots. See [DESIGN.md](DESIGN.md) for the agreed frame and canvas boundary. The remaining implementation descriptions below stay current until that work lands.
- Follow native ownership and lifecycle rules in [AGENTS.md](AGENTS.md). The inherited shell and settings are scaffolding for adaptation, not a completed coding workspace.
- **Implemented UI surfaces:** the Delivery dashboard (`pkg/zeus/src/dashboard/`) is project-led: a project selector with per-ticket state dots, a masthead for the selected project, ticket groups (Needs you, In flight, Recently landed), a Machine-only build box, and a 32px application status bar on every page. It reads the real Ticket and Project read models and has no code-defined inventory. Headless native QA captured both designed states and the chrome. Approval, failed and landed rows, and the work-instruction path end to end, are not exercised without a real provider and real runs. The Chat interface (`pkg/zeus/src/chat/`) is a real phase-independent page over Corv's `DiscussSessionInfo`, `DiscussStreamEvent` and `DiscussBridge` (provider/session/history), not fixed transcripts. Source establishes persistent pinned and open tabs with Ctrl+Tab switching, per-session agent restoration before send, a per-session queue with Send now, Edit and Delete, and read-only subagent inspectors (`pkg/zeus/src/chat/`, `pkg/hermes/src/discuss/`). Native QA of the latest restore, admission and background-work changes has not been run, and this does not guarantee a release.
- **Bundled fonts:** 36 font files in `pkg/content/fonts/` (12 base files plus static Regular, Medium and Bold faces) support 5 selectable typography sets (Lora/Nunito/Source Code Pro default, Literata/Geist, Geist, Merriweather/Roboto, Prompt/Source Serif 4/Fira Code). Native font registration and appearance preferences are implemented via `pkg/zeus/src/application/theme/fonts.rs`, subject to native QA verification.
- Yach runs any harness that speaks the Agent Client Protocol (ACP). Corv adds harness-specific integrations where available, but Yach doesn't require one to connect. Continuing a Yach session in the harness with authorized Yach tools available over MCP remains a separate verification question for each harness.
- Aves owns the reusable runtime, typed bus, Auth, Config, Flow, and its Tasks execution domain (distinct from user-facing project routines). Corv owns Discuss, harness/provider integration, and application-neutral content materialization. Kea owns Knowledge; Tyto owns messaging. Yach owns its product composition and methodology content.
- `pkg/hades/src/app.rs` currently injects an empty Corv `AssetLibrary`. Existing provider support does not mean Lexomis is installed, phase gates are enforced, or the current OpenCode configuration can be imported losslessly.
- Injection format, workflow-state enforcement, project/worktree management, release platforms, privacy/offline guarantees, and performance targets remain undecided. Examples from discovery are not approved feature specifications.
- The method's reference inputs live in the author's `~/.config/opencode/skills/lexomis/` and supporting `skills/core/`, `commands/` and `agents/`; they are not a registered Yach catalog.

## Brand Commitments

- [DESIGN.md](DESIGN.md) records the agreed visual and interaction decisions.
- Preserve **Yach — Yet Another Coding Harness** and the **Lexomis** method as a supported reference, without requiring it for every workflow.
- The source application's bird, reader-oriented copy, deep-zen product promises, and screen studies are not Yach branding or features. Yach's selected yak mark replaces the inherited swallow; see [DESIGN.md](DESIGN.md). This does not migrate runtime or storage identities.

## Evidence on Hand

- [README.md](README.md) states Yach's purpose and migration status.
- [Cargo.toml](Cargo.toml) identifies the existing native Rust/GPUI stack.
- [The backend](pkg/hades/src/app.rs) establishes current shared services and the empty injected library; [the shared shell](pkg/zeus/src/application/shell/view.rs) establishes inherited presentation.
- The author's reported experience and supplied screenshots illustrate supervision and status-reporting overhead. These are qualitative evidence, not independently verified execution histories.
- No customer counts, measured savings, comparative benchmarks, or market-proof claims have been established.
