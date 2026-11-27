---
name: qa-application
description: Use when testing Yach's native interface, navigating screens, or collecting screenshot evidence in the headless QA environment.
---

# Native QA

Use the Make targets from the repository root. They drive `yach qa`, which runs Yach's real backend and UI inside GPUI's headless app context: no compositor, no Wayland, no external input or capture tools. Do not recreate that plumbing with Cage, `grim`, `wtype`, `wlrctl` or desktop Hyprland commands.

**Mandatory cleanup: always run `make qa-stop` before ending QA or handing control back to the user.** This applies after success, failures, failed startup, blocked work, and user-requested cancellation. Never leave a session running for convenience or a possible next step. Inspect the stop result; if cleanup fails, resolve it before reporting completion.

## API

Every target needs `SESSION_DIR`. Pass it each time, or `export SESSION_DIR=…` once in the shell.

```sh
export SESSION_DIR=2026-10-29-dashboard-fixed-values
make qa-start
make qa-key KEYS=secondary-,
make qa-capture LABEL=settings
# Read the image at the path printed by capture.
make qa-key KEYS=escape
make qa-click X=562 Y=328
make qa-type TEXT='Family and mom'
make qa-capture LABEL=dashboard
make qa-stop
```

| Target | Options and defaults |
|---|---|
| `qa-start` | Optional `WIDTH`, `HEIGHT` (window pixels). Default 1920×1080. Optional `PROFILE` (see [Profiles](#profiles)). Returns once the first frame is drawn; fails after 60 seconds and kills the session. |
| `qa-move` | Required `X`, `Y`: window pixels from the top-left. Hover only. |
| `qa-click` | Required `X`, `Y`. Optional `BUTTON`: `left` (default), `right`, `middle`. The pointer stays there afterward. |
| `qa-key` | Required `KEYS`: space-separated GPUI keystrokes, for example `secondary-, escape`. |
| `qa-type` | Required `TEXT`: typed into the focused input. |
| `qa-capture` | Optional `LABEL` (default `capture`) and `DELAY` in simulated milliseconds before capturing. |
| `qa-stop` | Stops the session and waits for its backend cleanup. |

Captures go to `.tmp/sessions/<SESSION_DIR>/screenshots/qa_<LABEL>_<unix-ms>.png`. The session log is `.tmp/sessions/<SESSION_DIR>/yach-qa.log`, overwritten by each `qa-start`.

### Coordinates and image size

- `X`/`Y` are window (logical) pixels. Layout matches a 1920×1080 native window at scale 1.
- GPUI's headless window renders at scale 2, so PNGs are twice the window size (3840×2160 for 1920×1080).
- The image viewer shows captures downscaled to 1024 wide. Window pixels = viewer pixels × window width / 1024 (×1.875 at 1920 wide).

### Useful keys

`secondary-` is Ctrl on Linux/Windows and Cmd on macOS. Punctuation keys use their character: comma is `,`.

| Action | `KEYS` |
|---|---|
| Settings | `secondary-,` |
| Application menu | `secondary-m` |
| Command palette | `secondary-shift-p` |
| Keyboard shortcuts | `secondary-k` |
| Next control / activate | `tab enter` |
| Dismiss | `escape` |

## Working loop

1. Start, using an existing session directory when collecting evidence for that work.
2. Send one targeted action, capture, and personally read the resulting image. A successful command does not prove the UI changed.
3. Compare against the requested behavior or the approved reference named by `DESIGN.md` or the feature's design document. Check built UI against `docs/design/03.shipped/`, and work being built against its PRD's comps and spec (rules in `docs/design/AGENTS.md`). Never treat `docs/design/01.designing/` as a reference.
4. Always run `make qa-stop` and inspect its result before replying, including when any earlier step failed. Do not put cleanup only at the end of an `&&` chain: a failure would skip it. Report observed results, screenshot paths, and shutdown status, not assumptions.

When an agreed set is built, QA captures of the running screens can replace its generated comps in `docs/design/03.shipped/`, but only when the user approves them; until then they stay in the session's `screenshots/`.

`make build` (part of `make zedy`) builds `target/debug/yach` with the `qa` feature; the targets do not build. `make build_prod` leaves QA out of release builds.

With `SESSION_DIR`, the session uses `.tmp/sessions/<SESSION_DIR>/config/` as its configuration root and `.tmp/sessions/<SESSION_DIR>/data/` as its data root, both separate from the default profile. An explicit `--data-dir` replaces only the data root; pointing it at a real profile gives no isolation. `--config` alone does not isolate data. The Makefile does not define `SESSION_DIR` and its targets pass no data directory, so a custom `--data-dir` needs a direct call: `direnv exec . target/debug/yach --data-dir <dir> qa --session "$SESSION_DIR" start`. Its control socket is `/tmp/yach-qa-<digest>.sock`, keyed on that profile, so different sessions can run at the same time. A session never takes over a profile already owned by a running Yach.

### Profiles

A new session starts at onboarding. For anything past onboarding, start with `PROFILE=onboarded`: before the window opens it marks onboarding finished, adds this repository as a project, and creates two Just do it tickets that are not launched (`pkg/poseidon/src/desktop/qa/profiles.rs`). A session that already finished onboarding is left as it is. Profiles are Rust functions; add one there when QA needs another starting state.

## What headless QA covers

Input enters Yach through GPUI's own event dispatch, so hit-testing, hover, focus, keybindings, actions and text input behave as on screen. It does not exercise the compositor or GPUI's Linux platform layer: Wayland input delivery, keyboard layouts and input methods, the system clipboard, native window activation, the tray, or multiple native windows. Verify those on a real desktop.

## Lessons learned

- **Keep appearance deliberate.** Tokyo Night is the design comparison baseline, not the only valid application theme. If you are seeing a different theme, you may select it through Settings → Appearance when comparing those references.
- **Keep the system simple.** The seven targets and printed capture paths are everything QA needs. No extra framework, preflight, environment sourcing, or focus ceremony.
- **No manual sleeps.** Each input advances 500 ms of simulated time (`INPUT_SETTLE` in `pkg/poseidon/src/desktop/qa/session.rs`), which exceeds the longest UI transition (450 ms). Use `DELAY` only to capture a later moment, such as a timed state.
- **A new profile starts with first-launch Settings open.** Press `escape` to reach the workspace.
- **Settings accordion starts collapsed.** After `qa-start`, every Settings section is collapsed. Within one session a section stays expanded when Settings is reopened, so check the accordion state before clicking a row inside it. Observed in QA; not yet traced to source.
- **`dashboard-states` profile.** `PROFILE=dashboard-states` is the named profile for dashboard captures (`pkg/poseidon/src/desktop/qa/profiles.rs`).
- **`debug_bounds` queries `debug_selector`.** GPUI's `debug_bounds("name")` matches the string passed to `.debug_selector(|| ...)`, not any element `id`. Use one selector per hit-tested element; duplicates resolve to the LAST painted element, which silently masks the earlier one. Dashboard ticket rows therefore set a unique `debug_selector` to the ticket id (`.debug_selector(move || selector)` on the row element in `pkg/zeus/src/dashboard/ticket_rows.rs`). The grip has no selector of its own, so target the row. The flyover panel uses `ticket-flyover-panel` (`pkg/zeus/src/ticket/flyover.rs`).
- **`on_next_frame` callbacks need `simulate_next_frame`.** Test executors do not fire `on_next_frame` during `run_until_parked`. A view that defers focus to `on_next_frame` must see `window.simulate_next_frame(cx)` (or the QA `draw()` loop that calls it per step) before the focus assertion. Sources: the test pattern is `simulate_next_frame` in `pkg/zeus/src/application/shell/view/tests.rs`. Deferred-focus callbacks use `cx.on_next_frame` in `pkg/zeus/src/chat/fullscreen.rs` and `pkg/zeus/src/application/overlays/manager.rs`. `shell/view.rs` no longer defers focus this way.
- **Test contexts accept `gpui::ScrollEvent` even though the QA CLI has no scroll-wheel input.** `visual.simulate_event(gpui::ScrollEvent { ... })` is a supported native test API for in-unit scroll regression; the QA CLI only exposes `qa-move`/`qa-click`/`qa-key`/`qa-type`. Do not claim scroll events are unsupported because the CLI omits a scroll target. The terminal's scroll handler is `fn scroll` in `pkg/zeus/src/terminal/view.rs`. The former retained-flyover scroll test in `delivery_ui/flyover.rs` no longer exists, and no in-repo `simulate_event(ScrollEvent)` example is currently present, so cite the GPUI test API rather than a repo test.
- **Kit `IconName` enum variant ≠ default bundled asset.** The enum exposes many Lucide variants, but the default bundled set ships only 101 icons. A variant compiling does not prove the asset is embedded; `Activity`, `Clock`, `ClockCircle`, grip variants and similar are absent from the default set. Verify against the asset source or register the asset explicitly before using it in a surface the QA host renders. Source: `docs/external/gpui-kit/0.8.1-assets-icon-catalog.md` (the default set is 101 icons; extra icons go through `icon_assets!`). The per-icon notes this lesson used to cite do not exist, and the specific absent names (`Activity`, `Clock`, `ClockCircle`, grip variants) were not re-verified in this pass.
- **Headless teardown abort (fixed 2026-11-17).** At process teardown the headless renderer's EGL driver reported `eglDestroyContext` through the `log` crate after the tracing bridge's thread-local buffer was destroyed; the resulting `AccessError` panic aborted the host, and `systemd-coredump` held the PID alive for many seconds while it wrote the dump. `qa::session::serve` now switches `log` output off once the session ends (`pkg/poseidon/src/desktop/qa/session.rs`), and the host exits within seconds of `make qa-stop`. If a PID lingers again, check the log for a panic and `coredumpctl list` before killing anything.
