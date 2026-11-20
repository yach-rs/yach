---
title: 1011 Agents and Skills Management
description: Implement ability to manage agents and skills from within the workshop, including adding to built ins like Sluics.
roadmap_row: aha
depends_on: [1010]
type: guide
updated: 2026-11-19
references:
  - DESIGN.md
  - pkg/src/utils/agents.rs
  - pkg/src/workshop_ui/AGENTS.md
---

## Purpose

Within the workshop a user should be able to add agents and skills via markdown or URL import. They should also be able to amend built-in agents and skills. In the same way.

In addition, we should enable "canned responses" which are just saved bits of text that a user can send tto the chat via a button we add in this session. We should also allow existing entries in the chatrail to be saved as canned responses.

## Design

**Status:** sketches drawn 2026-11-19; the user picked the Library + source editor structure. Not implemented.

### The Team room

- **A seventh Workshop tab, Team,** after Terrain. It is not called Agents because the workspace switcher already has an Agents workspace. Team has no researcher, so only the Sonya chip shows in its title row.
- **Yach calls canned responses "Responses"** in the Workshop and in chat, never "Canned responses" (user, 2026-11-20).
- **One layout for every kind:** an **Agents · Skills · Responses** segmented control with counts, **Import from URL** and **New from markdown** on the right, a list on the left and an editor on the right.
- **Built-in agents and skills are amended through customizations, never replaced.** The built-in's system prompt is shown read-only. Below it, **Your customizations** is text added to the end of the installed agent or skill file, so providers sharing that file see it too. This uses Corv's existing `SetInstalledAssetInstructions` / `GetInstalledAssetInstructions`, which are stored per provider, so the editor carries a **For <provider> ▾** selector. Customized items carry the ✎ glyph and no colour (DESIGN.md: records take no hue).
- **Your own agents and skills** are edited as markdown source with line numbers. A skill's bundle files are tabs (`SKILL.md`, `scripts/…`, `reference/…`, **+ Add file**).
- **Importing** from a URL or pasted markdown previews the parsed name, description and length before anything is saved. The content is copied once and never follows the URL. A name already used by a built-in can't be imported; Corv rejects it with `CustomAssetIdCollision`, and the dialog points the user to customizing the built-in instead.
- **Responses** have a name and a message. When one was saved from chat, the editor names its source session.

### Chat

- **Responses ▾** sits beside **Commands** in the composer footer. It opens a searchable popover: Enter inserts the response into the composer, ⌘Enter sends it, and the footer links to **Manage in Workshop → Team**.
- **Save as response** (☆) joins each message's actions, beside copy.

### Comps

| Frame | File |
|---|---|
| Team › Agents, Sonya with customizations | [1-team-agents.png](designs/1-team-agents.png) |
| Team › Skills, a skill's bundle files | [2-team-skills.png](designs/2-team-skills.png) |
| Team › Responses | [3-team-responses.png](designs/3-team-responses.png) |
| Import from URL | [4-import.png](designs/4-import.png) |
| Chat, Responses popover and Save as response | [5-chat-responses.png](designs/5-chat-responses.png) |

The comps are HTML sketches captured at 1440×900 with illustrative data, drawn on the shipped Workshop and chat shells. They use plain glyphs where the build uses Phosphor icons, and generic avatar circles.

### Grounding

- Built-ins are compiled into the app's `AssetLibrary` (`pkg/src/utils/agents.rs`).
- Corv already provides custom agent and skill create, update, delete, import from a URL and install, plus installed-asset instructions. Yach's UI calls none of them yet.
- Canned responses exist nowhere today.
- `workshop_ui/AGENTS.md` says "No editors in this folder", so the Team room needs that rule amended.

### Open

- Where responses are stored: Yach-owned or in Corv.
- Whether Team unlocks with the Workshop or behind a Bill. The sketches assume it unlocks with the Workshop.
