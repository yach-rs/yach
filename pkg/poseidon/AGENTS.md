# Poseidon — Application Entry and Runtime

Owns the `yach` binary entry, desktop lifecycle, configuration-directory setup, logging and infrastructure in `src/desktop/`, and the mobile entry in `src/mobile/`. Desktop process lifecycle is in [`src/desktop/application.rs`](src/desktop/application.rs); backend composition is in [`../hades/src/app.rs`](../hades/src/app.rs); GPUI event-loop/window ownership is in [`../zeus/src/app.rs`](../zeus/src/app.rs). Do not create a second runtime manager.

## Execution and lifecycle

- Use one multithreaded Tokio runtime for all backend execution. GPUI runs on the main thread and observes typed services/broadcasts; never add a frontend RPC layer or another Tokio runtime.
- Preserve parser/help/version-before-startup behavior and the single lifecycle path for GUI, daemon, and machine commands.
- Claim ownership of the canonical configuration directory before constructing the backend. GUI duplicates activate then exit; daemon duplicates exit; machine commands reject an existing owner. Different profiles remain independent.
- Keep the platform instance mechanisms: Linux D-Bus, macOS owner-locked socket, Windows mutex/native activation. Forward only activation, never credentials or arbitrary bus operations. Release ownership after backend shutdown.
- Retain the Tokio entry guard for the selected operation and drop it before cleanup. Never use `let _ = executor.enter()`.
- Preserve operation-error precedence and panic cleanup: stop the backend and bridges before returning/resuming; a later cleanup error must not replace the original failure/panic. Keep bridge receivers alive through backend shutdown, then stop the bridge tasks.
- `shutdown.rs` owns the one retained shutdown notification: Unix INT/TERM/HUP/QUIT; Windows interrupt/break/close/logoff/shutdown. Do not install additional listeners in CLI/views. KILL/STOP cannot be trapped.
- Never wait indefinitely on uncancellable stdin reads while releasing Tokio.
- `src/desktop/tray.rs` owns the tray icon, embedded `pkg/content/logos/yach_tray.png` art, menu construction, and bounded typed desktop-action callbacks. Zeus retains the tray through `TrayControls` and the `MakeTray` closure in `WindowRunOptions`; native worker callbacks never mutate GPUI directly.

## Configuration and logs

- Configuration uses the OS configuration directory's `yach/` child by default, with `--config`/`YACH_CONFIG` overrides. Durable data (`yach.db`, Discuss, job records, archives, vault indexes, logs) uses the OS data directory's `me.yach/` child by default, with `--data-dir` as the only override. Disposable cache uses the OS cache directory's `me.yach/`. Do not move existing files automatically.
- Startup canonicalizes the data root and claims it through `YachInstance`. A GUI launch on an owned data root activates the existing window; a daemon launch exits; a machine command rejects the owned root. Different data roots run independently.
- `--log-file` writes daily-rotated files `<data_dir>/logs/yach.log.<date>`, keeping seven. `yach qa` defaults to its own per-session data root; an explicit `--data-dir` wins, and pointing it at a real profile gives no isolation.
- Backend boot passes `config_dir`, `data_dir` and `cache_dir` in `BootDirectories` (see [`app.rs`](../hades/src/app.rs)). Each store opens the root its owning domain was given: Config sections under `config_dir`; `yach.db`, Discuss, job records, archives and vault indexes under `data_dir`; disposable built-in agent repositories under `cache_dir/<data-key>/agents`. Check the owning domain before moving a store, because moving one changes its path.
- Register typed Config sections before backend startup. Backend sections live in `hades/src/utils/config.rs` and desktop settings in `zeus/src/settings.rs`. Persist preferences through Config, never parallel files or a frontend RPC context.
- Install stdout tracing once before backend startup for all modes. Preserve INFO/verbose DEBUG and relevant dependency filters; do not add a second logger.
- Use the shared `utils/error.rs::YachError` and typed conversions, not a new infrastructure-wide error enum.
- Each crate owns its display text catalog; Poseidon CLI text lives in `src/desktop/cli_labels.rs`. Keep machine names, socket paths, protocol identifiers, and configuration keys stable and non-translatable.
- Validation gate: `direnv exec . make zedy` (runs fmt, check, lint, test, build). Use Makefile targets only, never bare `cargo` commands; see the [root rules](../../AGENTS.md).

## CLI

- `cli.rs` owns parsing and machine commands; executor/backend lifetime remains in `application.rs`. Parse before startup: help, `--version`, and `version` do not construct the backend.
- Preserve GUI default, daemon, version, and machine invite/accept commands and existing flags/environment keys. `--version` and `version` share the Cargo/vergen formatter; no runtime Git subprocesses or second version source.
- Machine commands authenticate before offering trust. Invitations last 15 minutes; only case-insensitive `y` accepts. Never automatically trust a discovered peer or bypass confirmation on cancellation.
- Observe the shared shutdown notification, never a CLI-local signal listener. Do not log invitation credentials except explicitly requested invitation output.
- Yach-owned help/about text, version wording, confirmations, and command output come from `src/desktop/cli_labels.rs`. Explicit Clap help/about values reference the catalog, not doc comments as the runtime source. Command/flag/environment names and the accepted `y` token are non-translatable contracts.
- `yach qa` exists only with the `qa` feature (`make build`, never `make build_prod`). `main.rs` dispatches it before startup like `version`; only its hidden `session` child starts the runtime, through the shared `application.rs::run_application` with `LaunchKind::Command`. Its arguments and text live in `src/desktop/qa/`.
- Return typed failures through the common `YachError` boundary. CLI help/version smoke checks do not establish pairing or window correctness.

Follow [root rules](../../AGENTS.md) and [security standards](../../docs/engineering/standards/security.md). Ordinary tests must not use real keyrings, user directories, or peers; preserve subprocess isolation for OS signals and instance ownership.
