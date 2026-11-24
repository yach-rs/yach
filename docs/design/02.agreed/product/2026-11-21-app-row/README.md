# App row — agreed 2026-11-21

Status: the user is happy with it; being built.

Replaces the hidden corner menu, the hidden top-edge workspace pendant and the 24px application frame.

## Rules the comps encode

- **One slim app row** on every page, flush to the window's top edge, inset tone with a 1px rule under it.
  - **Left:** hamburger, a divider, then the workspace switcher: six icon buttons (Machine, Chat, Terminal, Agents, Workshop, Reports). The current workspace takes a tonal highlight; every icon has a tooltip.
  - **Centre:** empty. Nothing in the row marks where you are.
  - **Right:** a ⌘ icon that opens the command palette, then the user's small round avatar, which opens Myself.
- **Hamburger pressed:** the hamburger turns into a menubar in place (Yach · File · View · Tools); the switcher shifts right after the last category. A dropdown hangs under the active category; hovering another category switches dropdowns. Items are the registered menu commands, label left and shortcut right, grouped by section.
- **No application frame.** Each workspace sets its own edges; the bottom status bar is unchanged.
- **Page bars** lose the dashboard icon (Machine in the switcher replaces it) and the Commands button (the ⌘ icon replaces it).
- Chat's own top row with the yak goes; its conversation tabs sit directly under the app row.
- OS window controls stay as they are.

## Frames

1. `1-app-row.png` — project page, Changes tab, menu closed.
2. `2-menu-open.png` — the same page with the hamburger pressed and File open.

## Known imperfections

- Menu items in frame 2 are illustrative, not the real inventory.
- The page body in both frames shows the project page as it was on 2026-11-20, including its old "From your Workshop" layout.
