---
title: Documentation Standards
description: Rules for documentation ownership, source verification, frontmatter, references, concise writing, and durable maintenance.
type: standard
updated: 2026-11-07
references:
  - AGENTS.md
---

## Ownership

| Surface | Owns |
|---|---|
| Nearest `AGENTS.md` | Binding local conventions, commands, structure, and gotchas |
| `docs/engineering/` | Cross-cutting Yach knowledge, with inherited behavior labeled explicitly |
| `docs/external/` | Cached third-party documentation, one folder per library; no index |
| Root README | Human orientation |
| Code documentation | Public API contracts |
| `.agents/skills/` | Repository-local agent processes, including native QA; load by explicit path |

Link to binding rules instead of duplicating them. Reusable Aves docs belong in `../aves`; trading-specific docs belong in `../sluice`.

## Writing and maintenance

- Verify code claims against source, not other documents. Distinguish intended from implemented behavior.
- Search existing docs and `AGENTS.md` files before creating a page. Update the existing owner where possible.
- Engineering docs require minimal frontmatter: `title`, `type`, `updated`, and repository-root-relative `references` supporting their claims.
- Types are `concept`, `architecture`, `guide`, `example`, `error`, `standard`, or `reference`. External notes may instead use source URL, library/package, topic, and fetched-date metadata.
- Use kebab-case names and one topic per file. Concepts stay at most 100 lines; examples 80; architecture, guides, errors, and standards 150.
- Use `concepts/`, `architecture/`, `guides/`, `examples/`, and `standards/` under `docs/engineering/` as needed. Do not create empty planned documentation trees.
- Correct inbound links and references when moving or removing documents. Don't add a navigation index; the folder layout is the index.
- Resolve Markdown links from the containing file; resolve frontmatter `references` from the repository root.
- Update `updated` after verifying revised claims. Remove obsolete guidance rather than inventing behavior for absent code.
- Prefer removing duplicated, historical, or inferable content over splitting one topic across files.
- Error docs quote the actual error and provide a verified cause and fix.
- Never include secrets or personal runtime data in examples.

## Code documentation

Follow [root rules](../../../AGENTS.md) for public API comments. Document contracts and reasons, not review history or obvious implementation details.
