# Workshop Domain Rules

This folder holds the Workshop bus domain: intents, trials, revisions, links and Bill evidence. Architecture is in [the Workshop domain page](../../../docs/engineering/architecture/workshop-domain.md).

## Rules

- Human actions are `#[privileged]` and reach the actor only through `WorkshopSudoService`. Agent submissions are public and must declare their expected submitter in `forwarder.rs`; the match stays exhaustive.
- The actor never calls itself through the bus. Ticket's actor never calls Workshop; Workshop calls run in the Flow node runtime or the UI.
- Trials never land and never touch live setup. A trial flow is created at revision 1 with `automatic_enabled = false`, and it is persisted before any side effect.
- Work revisions are immutable. A change writes the next revision; it never edits a row.
- Bill evidence is verified from persisted associations and anchors only, and the award goes through `UserSudoService`.
- User-facing text lives in `application_ui/labels/workshop.rs`. Do not add inline display strings.
- Do not change sibling repositories (`../aves`, `../sluice`) from this folder.
- Tests for the actor belong in `actor/tests.rs`; run them through the Makefile targets with the selector `workshop::actor::tests`.
