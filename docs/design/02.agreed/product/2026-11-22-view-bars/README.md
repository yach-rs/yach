# View bars — agreed 2026-11-22

Status: the user picked card 8 ("One element: tabs, pulled right"); being built.

One design language for every page's own bar under the app row. Chat is unchanged and is the reference.

## Rules the sketch encodes

- **Three elements, one order.** Left: the **trail** (icons that go up a level), then the **subject** (what the view is about). Right: the **tabs**, a divider, then **actions**.
- **One tab element.** Every lens and every switcher is a Chat tab: full bar height, a 1px rule between tabs, the current tab marked by a tonal fill. Each tab's icon keeps its own hue (Now blue, Changes green, Context yellow, Machines cyan, Manage orange).
- **Actions** are outlined buttons; Just do it is the only filled one. Readouts (fetch times, counts) leave the bar for tooltips or the page body.
- **Dashboard:** the projects are Chat-style tabs on the left, ending in a **+** tab that adds a project; Open project on the right. No Workshop button.
- **Project / Ticket:** dashboard icon (and project icon on a ticket), project tile and name (then the ticket title); tabs right, then actions.
- **Workshop:** dashboard icon, then "Workshop"; rooms on the right as tabs. Each room's icon takes the hue of the project tab it configures — Stages, Tasks, Publication → Changes (green); Context → Context (yellow); Terrain, renamed **Machines** → Machines (cyan); Team → Manage (orange); Floor neutral. Sonya and the room's researcher are actions.
- **Reports:** dashboard icon, then "Reports"; Usage · Allowance · Velocity as tabs on the right, then Refresh. The fetch time is Refresh's tooltip; the unavailable-provider count moves into the page.

## Frames

- `view-bars.html` — the chosen sketch: all six bars stacked under the app row.

## Known imperfections

- Icons in the sketch are placeholders for the Phosphor glyphs the app uses.
- The sketch shows the Workshop's "→ Changes" captions hidden; tabs carry the relation through hue only.
