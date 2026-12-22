# Uranus — Mobile Views (Slint)

Uranus is the phone's presentation: Slint views under `ui/` and their Rust binding under `src/`. It holds no pairing, transport or proof logic. Lifecycle and pairing live in [Poseidon mobile](../poseidon/src/mobile/); the pipe is described in [peer pipe](../../docs/engineering/architecture/peer-pipe.md).

## Rules

- **Every user-action callback needs a Rust binding.** A callback that carries a user action to the host (declared in `ui/app.slint` or a view and forwarded there) does nothing when tapped if no `on_<name>` handler exists in `src/`. Check with grep when adding or removing one. Slint-local callbacks that only update view state are not covered by this rule.
- **Views receive state through properties and models only.** They do not call the client or the bus. Reach the host through `PipeClient`, its host handle and the store, from the binding code in `src/`.
- **UI state is single-threaded.** `shell.rs` keeps the screen state in a `thread_local`. Touch Slint properties and models only on the UI thread, and cross from backend tasks with `upgrade_in_event_loop`.
- **Retained row models survive snapshots.** Update them with `set_vec` on the existing model, as `common.rs` does, instead of rebuilding a model per snapshot. A rebuilt model loses the view's scroll and focus.
- **Map every outcome to a `HostStatus`.** Use `call_status` or `bus_status` for the result of a host action. An unknown outcome is shown as `OutcomeUnknown`, never retried, and never reported as success.
- **Screen enums are owned by Slint.** `PairingScreen` is exported as `Screen` in `lib.rs`. Poseidon selects it through `set_screen`; do not add a second screen enum in Rust.
- **Chat voice (`chat_voice.rs`, `chat_voice_bind.rs`) owns mobile voice input.** `chat_voice.rs` defines the `VoiceHold` state machine and completion types; `chat_voice_bind.rs` binds voice callbacks to Slint views and routes them to the `PipeClient`. Voice is bound to the current origin (instance, session, host generation); a change invalidates in-flight recordings. Dictation appends recognized text to the draft. `VoiceDevice` trait calls (capture, dictation, speech) run on workers via `spawn_blocking`; Slint view changes happen on the UI thread via `upgrade_in_event_loop`. Known mobile races: Stop can be lost when navigating away immediately after tapping Stop while already playing; a native registration gap can allow an older reply to start despite Stop/switch. See [chat voice architecture](../../docs/engineering/architecture/chat-voice.md#known-limits) for exact race conditions.
- **Mobile remote builds.** `chat_builds.rs` owns mobile build presentation: target selection via retained option models updated with `set_vec`, fallback only for user runs failed with `TargetUnavailable`, `TransferFailed` or `PreparationFailed`. Target list is connection-advertised. The Hermes pipe exposes run row status and the build-output feed separately; a legacy client's remote default refusal surfaces generically through the pipe, with the underlying Ticket error `BuildClientUnsupported`. Logs are unavailable, empty or incomplete; output_complete is about logs, not capture. See [Build Management](../../docs/engineering/architecture/build-management.md).

## Code facts

- **Shared slide navigation.** One Slide component is reused by ticket chat, the Project slide with panes Work/Sonya/Files/Terminal, and the separate Workshop slide with panes Sonya/Vera/Clara/Mira. App-scope Sonya isn't a researcher. Navigation is via title menu, not a tab bar.
- **Project creation host pin.** `project.rs` captures the binding at submit (lines 383–426). Opening another project's sheet can discard the first create's late settlement and suppress its first launch; navigation alone does not.
- **Earliest scheduled routine.** `next_routine()` in `project.rs` selects the routine with the earliest `next_fire_at`, ignoring routines without a scheduled firing.
- **Architecture routes.** Mobile vault requirements: [project-vaults.md](../../docs/engineering/architecture/project-vaults.md#mobile-host-requirements). Mobile build editor: [build-management.md](../../docs/engineering/architecture/build-management.md#mobile-build-editor). Mobile Workshop pairs: [workshop-domain.md](../../docs/engineering/architecture/workshop-domain.md#mobile-workshop-access-and-agent-tab-pairs). Terminal boundaries and input: [peer-pipe.md](../../docs/engineering/architecture/peer-pipe.md#terminal-boundaries-and-input). Zeus headless terminal: [terminal-workspace.md](../../docs/engineering/architecture/terminal-workspace.md#zeus-headless-terminal).

## Validation

Run Uranus checks through the Makefile targets from the repository root. Android packaging is `make build_mobile_android`, as described in the [Poseidon rules](../poseidon/AGENTS.md#mobile-entry-and-packaging). No device QA has been run for these views, so a passing build is not evidence of on-device behavior.
