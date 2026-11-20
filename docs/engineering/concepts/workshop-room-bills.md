---
title: Workshop Room Bills
description: How each Workshop room is unlocked by its Bill 03, and what evidence the Workshop verifies before the Bill is awarded.
type: concept
updated: 2026-11-19
references:
  - pkg/src/user/types.rs
  - pkg/src/user/actor.rs
  - pkg/src/user/messages.rs
  - pkg/src/workshop/bill_evidence.rs
  - pkg/src/workshop/bill_verify.rs
  - pkg/src/workshop/forwarder.rs
  - pkg/src/application_ui/shell/view.rs
  - pkg/src/application_ui/shell/frame.rs
---

# Workshop Room Bills

Each Workshop room unlocks with its own Bill 03. The Bill is awarded only after the Workshop verifies durable evidence; the user cannot grant it directly.

## Mapping

| Room | Bill |
|---|---|
| Stages | `Bill03Stages` |
| Tasks | `Bill03Tasks` |
| Publication | `Bill03Publication` |
| Context | `Bill03Context` |
| Terrain | `Bill03Terrain` |

`WorkshopRoom::bill` and `WorkshopRoom::of_bill` (`user/types.rs`) convert between them. Bills 02s, 02r and 02c are not room Bills.

## Award path

1. Sonya submits `submitRoomBillEvidence { room, reason, evidence }`. The forwarder admits only the Sonya session.
2. `bill_verify.rs` checks the evidence for that room against persisted associations and anchors.
3. On success `bill_evidence.rs` awards the Bill through `UserSudoService` (`AwardRoomBill`). `user/actor.rs` maps `AwardRoomBill` to the room's Bill.

Locked rooms never block work; the Bill only controls navigation.

## Evidence per room

- **Stages**: the ticket stage's pinned child definition equals the accepted revision's child; the execution succeeded on a `TicketStage` owner; the execution belongs to this project.
- **Tasks**: a succeeded scheduled execution whose `TaskFiring` anchor names the task flow and its revision.
- **Publication**: the operation is linked to the ticket by its pin (`workshop_pin_matched`), succeeded, has an `Applied` item, and its destination equals the revision's destination. Verification checks destination, not each item.
- **Context**: a Session launch use, not a trial, recorded before the first turn of a Discuss session, and a completed assistant turn after the recorded time.
- **Terrain**: a stage launch placed on the machine, with a complete execution on that machine that this project owns.

Ownership is checked by project registration and executor identity (`is_own_record`), not by where the machine is located.

## Celebrations

The award reuses the once-only celebration overlay. Room Bills use the room as destination; the shell's Workshop navigation is visible only once Bills 02s, 02r and 02c are held (`application_ui/shell`).

## Related

- [Workshop domain](../architecture/workshop-domain.md)
- [Workshop intents and trials](workshop-intents-and-trials.md)
- [User domain](../architecture/user-domain.md)
