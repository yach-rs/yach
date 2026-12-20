# Uranus — Mobile Views (Slint)

Uranus is the phone's presentation: Slint views under `ui/` and their Rust binding under `src/`. It holds no pairing, transport or proof logic. Lifecycle and pairing live in [Poseidon mobile](../poseidon/src/mobile/); the pipe is described in [peer pipe](../../docs/engineering/architecture/peer-pipe.md).

## Rules

- **Every user-action callback needs a Rust binding.** A callback that carries a user action to the host (declared in `ui/app.slint` or a view and forwarded there) does nothing when tapped if no `on_<name>` handler exists in `src/`. Check with grep when adding or removing one. Slint-local callbacks that only update view state are not covered by this rule.
- **Views receive state through properties and models only.** They do not call the client or the bus. Reach the host through `PipeClient`, its host handle and the store, from the binding code in `src/`.
- **UI state is single-threaded.** `shell.rs` keeps the screen state in a `thread_local`. Touch Slint properties and models only on the UI thread, and cross from backend tasks with `upgrade_in_event_loop`.
- **Retained row models survive snapshots.** Update them with `set_vec` on the existing model, as `common.rs` does, instead of rebuilding a model per snapshot. A rebuilt model loses the view's scroll and focus.
- **Map every outcome to a `HostStatus`.** Use `call_status` or `bus_status` for the result of a host action. An unknown outcome is shown as `OutcomeUnknown`, never retried, and never reported as success.
- **Screen enums are owned by Slint.** `PairingScreen` is exported as `Screen` in `lib.rs`. Poseidon selects it through `set_screen`; do not add a second screen enum in Rust.
- **Chat voice (`chat_voice.rs`, `chat_voice_bind.rs`) owns mobile voice input.** `chat_voice.rs` defines the `VoiceHold` state machine and completion types; `chat_voice_bind.rs` binds voice callbacks to Slint views and routes them to the `PipeClient`. Voice is bound to the current origin (instance, session, host generation); a change invalidates in-flight recordings. Dictation appends recognized text to the draft (no caret insertion). Stop commands may be dropped on exit; native speech registration may retain residual state.

## Validation

Run Uranus checks through the Makefile targets from the repository root. Android packaging is `make build_mobile_android`, as described in the [Poseidon rules](../poseidon/AGENTS.md#mobile-entry-and-packaging). No device QA has been run for these views, so a passing build is not evidence of on-device behavior.
