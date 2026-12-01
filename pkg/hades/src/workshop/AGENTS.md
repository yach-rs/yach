# Workshop Domain Rules

This folder holds the Workshop bus domain: trials, revisions, links and Bill evidence. Architecture is in [the Workshop domain page](../../../../docs/engineering/architecture/workshop-domain.md).

## Rules

- User-only actions are `#[privileged]` and reach the actor through `WorkshopSudoService`. `saveStageSet` is a public local operation shared by the Workshop UI and agents. Agent submissions that record author attribution must declare their expected submitter in `forwarder.rs`; the match stays exhaustive.
- The actor never calls itself through the bus. Ticket's actor never calls Workshop; Workshop calls run in the Flow node runtime or the UI.
- Trials never land and never touch live setup. A trial flow is created at revision 1 with `automatic_enabled = false`, and it is persisted before any side effect.
- Work revisions are immutable. A change writes the next revision; it never edits a row.
- Bill evidence is verified from persisted associations and anchors only, and the award goes through `UserSudoService`.
- Backend user-facing text lives in `pkg/hades/src/labels/`; UI text belongs to Zeus. Do not add inline display strings.
- Stage task setup is a `StageTaskSetup` value inside stage definitions. Linking checks eligibility through the Tasks domain's public `checkTaskSetupEligibility` operation; never call its seam helpers from this folder.
- Build payloads (`RoomPayload::Build`) are saved through the public `saveBuild` operation, used by the Builds lens and by agents alike; the Build room takes agent submissions like every other room. A build has no scope: a project gets it by linking it, and a linked build follows its revision. See [build management](../../../../docs/engineering/architecture/build-management.md).
- Permission sets: Hades owns authoritative revisions, pins and privileged assignment operations. The policy port (`policy_port.rs`) resolves them for Corv without calling Discuss. Zeus owns the provider-aware editor and assignment UI. See [permission sets](../../../../docs/engineering/concepts/permission-sets.md) and the [workflow guide](../../../../docs/engineering/guides/workshop-permission-sets.md).
- Do not change sibling repositories (`../aves`, `../sluice`) from this folder.
- Tests for the actor live in `actor/tests.rs`; run them with `direnv exec . make test`, which takes no selector, so run the full target.
