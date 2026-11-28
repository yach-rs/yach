---
title: 1031 Engineering Documentation as MCP Resources
description: Ship Yach engineering documentation as discoverable MCP resources for agents helping users
roadmap_row: oh-yeah
depends_on: []
updated: 2026-11-24
references: []
---

## Status

Not landed. Low priority.

## Purpose

Give agents helping Yach users access to the engineering documentation that ships with their installed version, without searching the user's disk or maintaining a parallel agent manual.

## Direction

- Embed `docs/engineering/` in the Yach binary and expose its existing organization and documents as discoverable MCP resources.
- Keep `docs/engineering/` as the source of the documentation; do not create a second manual.
- Keep live project facts and runtime capabilities with the existing tools and runtime registry. Documentation explains the system; it does not replace live reads.
- Preserve the user's project and filesystem boundaries. Bundled documentation does not grant access to other files or privileged operations.

## Out of scope

- Replacing existing getter tools with resources.
- Automatically injecting the entire documentation set into every session.

## Decided at implementation

- Resource identifiers, discovery details, embedding and packaging, and how documentation links resolve.
- How to keep references to runtime capabilities current without duplicating the registry.

## Open

- Which engineering documents are appropriate to expose to agents as shipped, including documents that describe internal implementation rather than user-facing behavior?
