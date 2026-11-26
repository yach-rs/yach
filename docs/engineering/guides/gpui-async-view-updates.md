---
title: GPUI Async View Updates
description: How a Zeus view runs backend work on Tokio, applies the result on GPUI's foreground executor through a weak handle, and guards stale completions.
type: guide
updated: 2026-11-26
references:
- Cargo.toml
- pkg/zeus/AGENTS.md
- pkg/zeus/src/project/context/instructions.rs
- pkg/zeus/src/application/shell/services.rs
- pkg/zeus/src/application/overlays/manager.rs
---
# GPUI Async View Updates

How a Zeus view loads data from the backend and applies the result. The API facts below were checked against the pinned `gpui-pre` 0.3.14 source (`gpui` in `Cargo.toml`); the usage rules are the ones Zeus code already follows.

## The shape

Backend work runs on the Tokio runtime. The view applies the result on GPUI's foreground executor. `pkg/zeus/src/project/context/instructions.rs` is the model:

```rust
self.generation = self.generation.wrapping_add(1);
let generation = self.generation;
self.inventory = Load::Loading;
let requests = self.domains.requests.clone();
let id = self.id.clone();
let task = self.domains.runtime.spawn(async move {
    dispatch_list_project_instructions(&requests, ListProjectInstructionsInput { project_id: id, folder }).await
});
cx.spawn(async move |weak, cx| {
    let result = task.await;
    let _ = weak.update(cx, |view, cx| {
        if view.generation != generation {
            return;
        }
        view.inventory = match result {
            Ok(Ok(output)) => Load::Ready(output.inventory),
            _ => Load::Failed,
        };
        cx.notify();
    });
})
.detach();
cx.notify();
```

1. Clone owned inputs (`requests`, ids) before spawning. Nothing borrowed from the view or `cx` crosses an `.await`.
2. `self.domains.runtime.spawn` runs the bus dispatch on Tokio (`DomainServices::runtime` is a `tokio::runtime::Handle`, `application/shell/services.rs`).
3. `cx.spawn` awaits the Tokio join handle on the foreground executor and updates the view through the weak handle it is given.
4. `cx.notify()` follows every state change, including the switch to `Loading` before the result arrives.

## API facts (gpui-pre 0.3.14)

| Call | Signature | Note |
|---|---|---|
| `Context<T>::spawn` | `AsyncFnOnce(WeakEntity<T>, &mut AsyncApp) -> R`, returns `Task<R>` | Source doc: "The returned task must be held or detached." |
| `Context<T>::spawn_in` | `AsyncFnOnce(WeakEntity<T>, &mut AsyncWindowContext) -> R`, takes `&Window` | Polled on the main thread; use when the completion needs `&mut Window` |
| `WeakEntity<T>::update` | `FnOnce(&mut T, &mut Context<T>) -> R`, returns `Result<R>` | Fallible: the entity may be gone |
| `WeakEntity<T>::update_in` | adds `&mut Window` to the closure, returns `Result<R>` | |
| `Entity<T>::update` | same closure, returns `R` | Infallible; needs a strong handle |
| `Context<T>::notify` | `&mut self` | Tells GPUI the entity changed |

## Rules

- **Hold or detach every task.** A one-shot load ends in `.detach()`. A task that must stop with its owner, or be replaced, is stored on the view as `Option<Task<()>>` (for example `transition_task` in `application/overlays/manager.rs`).
- **Update through the weak handle.** Ignore the `Err` from `weak.update`: it means the view was released, not that the load failed.
- **Guard stale completions.** Bump a generation counter before spawning, capture it, and return early in the update when the view's counter has moved on. Use one counter per independent load (`instructions.rs` keeps three).
- **Model the load as state.** A private enum such as `Load::{Loading, Unavailable, Failed, Ready(T)}` makes loading and failure renderable. A failed read is `Failed`, never an empty `Ready`; see [Code Quality](../standards/code-quality.md).
- **Never spawn in `render`.** Entities, subscriptions and recurring tasks belong to their owner and are created in constructors or event handlers; see the [UI rules](../../../pkg/zeus/AGENTS.md).
- **No backend work on the foreground executor.** Bus dispatches, file reads and anything blocking go through `domains.runtime`. Zeus does not use `background_spawn` for this.
- **Read shared units from the store.** Projects, tickets and chat sessions come from the Hermes store, not a view's own dispatch; a view dispatches only for data the store has no unit for. The [UI rules](../../../pkg/zeus/AGENTS.md) own that boundary.

## Testing

`run_until_parked` does not deliver `on_next_frame` callbacks; call `window.simulate_next_frame(cx)` first. See [Tests](../standards/tests.md).

## Related

- [Native UI lifecycle](../architecture/native-ui-lifecycle.md)
