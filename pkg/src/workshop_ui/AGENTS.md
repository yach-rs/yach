# Workshop UI Rules

This folder holds the Workshop page: the floor, room bodies, flyovers, the project entry, and the refined Context and Terrain views. The domain it reads is in [pkg/src/workshop](../workshop/AGENTS.md); the design is in [DESIGN.md](../../../DESIGN.md).

## Rules

- Room visibility and unlock state come from the user state helpers (`workshop_visible`, `room_unlocked`). Every navigation seam uses those helpers, so a locked room cannot be reached through another path.
- No pinned Sonya steer bar in the Workshop; the user and their researchers lead here.
- No editors in this folder. Changes go through Workshop operations, and the UI only shows the result.
- Human actions call the privileged Workshop operations through the `DomainServices` Workshop sudo service. Do not call the Workshop actor or bus directly.
- Researcher calls emit `CallResearcher { room }` to the shell, which opens the reserved session. Do not start a session from this folder.
- All text comes from `application_ui/labels/workshop.rs`; appearance comes from the theme owner.
