# Yach

Yet Another Coding Harness.

Organize coding work and coordinate existing harnesses and tools around the way you work. A ticket brings together the work, workspace, sessions and execution, from an interactive agent to builds, reviews and richer flows. Personal Work is the user's evolving lab for how they work; **Lexomis** is a reference method, not a required workflow.

## Status

This repository starts from the source application's boilerplate on Aves. The native shell and runtime are inherited. **Implemented surfaces:** the 9-fixture Delivery dashboard (fixed-data across all 6 Lexomis phases) and the phase-independent Chat interface are built and integrated into the shell. **Not implemented:** live Lexomis orchestration, session association with real agent sessions, and provider CLI. The backend injects an empty `AssetLibrary`; Lexomis content registration is not wired. Copied reading, writing, and messaging features are not Yach product requirements.

## Development

Run from the repository root:

```sh
direnv exec . make zedy  # fmt + check + lint + test + build
```

Use `--config <separate-directory>` for an independent launch (or set `YACH_CONFIG=<dir>`). Existing source-application installations in their original configuration directory are not migrated automatically.

To configure a Discuss provider: open Settings (Cmd+, or menu) → Discuss → Add Provider. See [Product](PRODUCT.md) for scope and Lexomis and [Design](DESIGN.md) for visual references. Follow [AGENTS.md](AGENTS.md) before making changes.
