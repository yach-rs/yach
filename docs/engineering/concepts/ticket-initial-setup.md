---
title: Ticket initial setup (1002 scaffold)
type: concept
updated: 2026-12-06
references:
  - pkg/poseidon/src/desktop/application.rs
  - pkg/hades/src/app.rs
  - pkg/zeus/src/settings.rs
  - pkg/zeus/src/application/overlays/manager.rs
  - pkg/zeus/src/application/shell/view.rs
  - pkg/zeus/src/application/shell/presentation.rs
  - pkg/zeus/src/application/shell/workspace.rs
  - pkg/zeus/src/ticket/just_do_it.rs
  - pkg/zeus/src/ticket/project_view.rs
  - pkg/zeus/src/ticket/frame.rs
  - pkg/hades/src/ticket/actor.rs
  - pkg/hades/src/ticket/approve.rs
  - pkg/hades/src/ticket/compose.rs
  - pkg/hades/src/gate/policy.rs
  - pkg/hades/src/project/actor.rs
  - pkg/hades/src/project/types.rs
  - pkg/zeus/src/dashboard/dashboard.rs
  - pkg/zeus/src/dashboard/navigator.rs
  - pkg/zeus/src/config/settings/discuss.rs
  - pkg/zeus/src/config/settings/discuss_provider.rs
  - pkg/hades/src/utils/database.rs
---

# Ticket initial setup (1002 scaffold)

Yach's first-launch state is a real 1002 scaffold: empty dashboard (real ticket read model, no fixture data), real database, Settings open, Discuss provider configuration through Settings, Just do it dialog. The built-in catalog (`utils/agents.rs::library()`) registers Sonya, the five Workshop researchers and two skills; Sonya's steer and Workshop are rendered disabled where they actually appear.

## Fresh-profile boot

- **Config root** resolved by `setup_config` in `pkg/poseidon/src/desktop/application.rs`: `--config <dir>` > `YACH_CONFIG` > `<OS config dir>/yach/`.
- **Data root** defaults to the same `~/Library/Application Support/yach/` location as configuration on macOS desktop, and to `<OS data dir>/me.yach/` on other desktop platforms. `--data-dir` overrides data only. It holds `yach.db`, logs (with `--log-file`), job records, archives and vault indexes. Each data root admits one running Yach. Cache stays in `<OS cache dir>/me.yach/`.
- **Database** (`yach.db`) created by `apply_all_migrations` (the ordered migration queue in `pkg/hades/src/utils/migrations.rs`, tracked in `__yach_migrations`). Key Ticket tables: `ticket_interactive_sessions`, `ticket_stage_launches`, `ticket_stage_sequence_state`. See [Ticket domain](../architecture/ticket-domain.md) for the persistence summary.
- **Appearance default**: `kit_dark` theme, `readable` typography pairing (Lora / Nunito / Source Code Pro). The legacy `"default"` pairing id maps to Literata/Geist for saved configs.
- **Config sections** registered on startup: `desktop`, `ticket_capabilities`, `continue_in`, `terminal`, `record_retention`, `chat_provider`, `appearance`, `assistant_reading`, `keybinding_overrides`, `shell_state`. The `discuss` section is read and written on demand by Settings → Discuss, not registered at boot.
- **Dashboard** renders from the Ticket domain's `ListTicketViews` and `GetTicketDetail` — real ticket read model via `dispatch_list_ticket_views` / `dispatch_get_ticket_detail`. A fresh profile has no tickets, so the dashboard is empty.

## First-launch overlay

`OverlayManager::new` is constructed with `first_launch: bool`. When true, `coordinator.open_initial(Overlay::ApplicationSettings, …)` runs. Closing Settings marks `first_launch_complete = true` in the persisted `shell_state` section; subsequent boots skip the overlay.

## Discuss provider configuration

Settings → Discuss area (`config/settings/discuss.rs`) lists providers via `dispatch_list_providers`, shows runtime status (Running/Starting/AutoRestarting/Stopped), and provides an **Add Provider** button that opens `ProviderEditor` with a stdio template. The editor calls `dispatch_add_provider` to persist the provider in the `discuss` Config section. New chat sessions read current configured providers on session start; the `chat_provider` section persists `last_used` for reuse.

## Just do it flow

The dialog (`ticket/just_do_it.rs`) steps through:
1. **Project picker** — existing projects listed via `dispatch_list_projects`, plus `CHOOSE_FOLDER` (native `PathPromptOptions` directory picker). Folder selection creates a Project via `dispatch_create_project` against the user-picked path. `HandedOverProjectRoot::validate` canonicalizes the path, checks it's a directory, and opens it with `gix::open` to verify it's a Git repository (returns `NotGitRepository` otherwise).
2. **Provider picker** — `dispatch_list_providers`. Empty list shows `NO_PROVIDERS`. If a preferred provider exists (from `load_last_chat_provider`), start proceeds without showing the picker.
3. **Start** — `create_just_do_it(project_id, title, provider)` builds one interactive child flow using the selected provider, paired with the `UserOpen` gate selection (`GatePolicySelection::UserOpen`). That gate opens only when the user opens it: the flow finishing never opens it by itself. The `LaunchCurrentStage` call is best-effort; `dispatch_launch_current_stage` failing sets `LAUNCH_FAILED` but does not abort.
4. **Provider save** — `save_last_chat_provider` persists the choice only after successful launch (`let saved = !launched || save_last_chat_provider(...).await.is_ok()` in `just_do_it.rs:270`); failure reports `PROVIDER_SAVE_FAILED` but the ticket is retained.

## Approve vs Override for Just do it

The ticket created by `CreateJustDoIt` carries a durable per-stage `just_do_it = 1` marker in `ticket_stages.just_do_it`. This marker is also set on reopened interactive stages (`mark_reopened_interactive.sql`). `approve::approval_behavior` reads `IS_JUST_DO_IT` SQL (`pkg/hades/src/ticket/approve.rs:10`) and returns `ApprovalBehavior::Override` when marked. The `ApproveStage` privileged operation then calls `gate.override_gate` instead of `gate.approve` — the user's approval is an override, not a normal completion approval. This bypasses the flow completion check.

The override is the user's own unconditional opening of the gate. `GateRequestPayload::OverrideGate` records a durable `override` decision with the user as signer and no execution basis, and the gate then reads as open whatever the stage's policy selection is and whatever votes were cast.

## Minimal Project workspace

`ProjectView` renders the agreed shell: toolbar (← Dashboard · project name · Workshop **disabled** · Just do it primary · Commands ⌘K), title, six tabs — **Flows active, Now/River/Context/Terrain/Manage visible but `disabled(true)`**. A disabled Sonya row appears at the bottom with a disabled STEER button (`project-sonya`, `labels::STEER`, `disabled(true)`). `TicketPage` renders a richer Sonya bar via `frame::sonya()`.

## Ticket canvas default

No shipped default script. `CanvasView::render` with `script: None` returns the `NO_LAYOUT` label with a disabled "Ask Sonya" button (`labels::ASK_SONYA`, `disabled(true)`). Scripts are agent-uploaded via `UploadProjectCanvasScripts` / `UploadTicketCanvasScripts` / `UploadGlobalCanvasScripts`; `ReadCurrentScripts` returns `None` until something is uploaded.

## What is not installed

- Built-in `AssetLibrary` — Sonya, five Workshop researchers and two skills; no Lexomis personas or commands.
- No routines (the Aves Tasks domain is a runtime fact, not a user-facing scheduler).
- No harness-driven session starts — Just do it is user-initiated.
- `first_launch_complete` is a persisted boolean, not an onboarding milestone.

## Walkthrough

A fresh user launches Yach. Settings opens for provider configuration; after saving, they close it and see the empty dashboard. They click **Just do it** in the header — a dialog appears to choose an existing project or a folder (native picker), then a provider if none is preferred. On success the dialog closes, `shell.just_do_it_open = Some(ticket)` (`just_do_it.rs:284`), and the retained ticket flyover opens over the dashboard. If launch failed, the ticket is preserved and `LAUNCH_FAILED` is shown; if provider save failed, `PROVIDER_SAVE_FAILED` is shown. **Back to project** from the flyover navigates to the Project Flows tab.

## Related

- [Ticket canvases](ticket-canvases.md)
- [Project domain](../architecture/project-domain.md)
- [Ticket domain](../architecture/ticket-domain.md)
- [Gate domain](../architecture/gate-domain.md)
- [Gate quorum policies](../guides/gate-quorum-policies.md)
