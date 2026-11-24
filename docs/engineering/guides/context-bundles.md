---
title: Context Bundles
description: How agents file ticket planning documents with fileTicketDocument, how the Ticket, Project and Workshop Context surfaces show them, and what is not built yet.
type: guide
updated: 2026-11-24
references:
  - pkg/hades/src/documents/messages.rs
  - pkg/hades/src/documents/filing.rs
  - pkg/hades/src/documents/estimate.rs
  - pkg/hades/src/project/promotion.rs
  - pkg/hades/src/project/gaps.rs
  - pkg/hades/src/project/instructions.rs
  - pkg/zeus/src/project/context/switch.rs
  - pkg/zeus/src/workshop/context/switch.rs
  - pkg/zeus/src/ticket/context_wall.rs
  - pkg/zeus/src/ticket/context_reader.rs
  - pkg/zeus/src/labels/context.rs
---

# Context Bundles

A ticket's context bundle is a set of planning documents, one slot per kind in the schema pinned when the ticket was created. A repeatable slot holds several documents of its kind. Agents file by document kind; Yach chooses the location. The design is in [documents domain](../architecture/documents-domain.md).

## Filing: create and revise

Agents call the `fileTicketDocument` operation. Fields (Rust names; the bus operation's wire casing applies):

| Field | Meaning |
|---|---|
| `kind` | A slot kind from the ticket's pinned schema |
| `title` | Document title |
| `content_type` | Content type of `content`; use `Markdown` (Kea's content type enum has no MIME mapping, so `text/markdown` is not accepted) |
| `content` | Non-empty; at most 1,048,576 bytes |
| `document_id` | Omit to create; set to revise |
| `expected_version` | Required on revise; must equal the current version |

Create (first filing):

```text
kind: plan
title: Migration plan
content_type: Markdown
content: "# Migration plan\n..."
document_id: (omitted)
```

The result is version 1. The attribution (ticket, stage, session, provider, agent) comes from the verified session, not from the request.

Revise:

```text
kind: plan
title: Migration plan
content_type: Markdown
content: "# Migration plan\n...revised..."
document_id: <id returned by the create>
expected_version: 1
```

The result is version 2. If `expected_version` is not the current version, the call fails with `VersionStale` and nothing changes. Read the current version first, then retry.

### Filing location

The location comes from the stage's `filing` setting, read on **first filing only**:

- `WithTicket` (default, and the fallback when no choice is configured, including Just do it and older phases): the document stays in the ticket.
- `InProjectDocs`: the document is also mirrored into the Project vault at `tickets/<ticket>/<kind>-<id>.md`.

A revision from a phase configured differently keeps the original location. The filer's agent, provider, session and stage are updated on each revision.

### Errors

| Error | Cause |
|---|---|
| `ContentEmpty`, `ContentTooLarge` | Empty content, or over 1 MiB |
| `UnknownSlot`, `SlotDisabled` | Kind not in the pinned schema, or disabled |
| `SlotNotRepeatable` | Second document for a non-repeating slot |
| `VersionStale`, `DocumentNotFound` | Wrong `expected_version`, or unknown id |
| `NoSchemaSlots`, `SchemaUnavailable` | No pinned schema, or pinned schema unavailable |
| `StageUnresolved` | Caller is not a recorded stage session (e.g. a Flow node or reviewer flow agent) |

## Surfaces

Everything below is informational; none of it changes gate or flow behavior.

**Ticket Context** (native, not a canvas): a slot wall on the full page and compact rows in the flyover. Empty slots name what belongs there. Filled slots show version, excerpt, filer, timestamp and estimated size. The reader (`context_reader.rs`) shows location, version navigation and comparison.

**Project Context** (`pkg/zeus/src/project/context/switch.rs`), six sections:

- **Overview**: project figures.
- **Docs**: router and tree, in-place reader, and an inspector showing a document's references. There is no usage tracking.
- **Planning**: real PRDs grouped by stage, with a reader.
- **Bundles**: tickets' slots, versions, filing attribution, size and totals, with a link to Workshop schemas.
- **Gaps**: stale references and unreferenced code, with evidence, dismissal and fix actions.
- **Instructions**: a preview of the instruction files that apply to a selected folder. These files are not verified as inserted into any session and are not delivered to agents. They are distinct from pullable knowledge.

**Workshop Context** (`pkg/zeus/src/workshop/context/switch.rs`), six sections:

- **Overview**, **Sets**, **Schemas**, **Research**, **Docs**, **Gaps**.
- Docs and search use cross-vault search (`SearchMode`).
- Sets and Schemas are editors (see the [Workshop UI rules](../../../pkg/zeus/src/workshop/AGENTS.md)).

## Promotion

Promotion **copies** a vault note between **personal** and **project** scope. `project/promotion.rs` reads the source and creates the target. It never moves or deletes the source. The Workshop Docs view exposes it. The Project Docs view does not expose promotion in this build. No other scope is supported.

## Estimates

Sizes are `ceil(characters / 4)`. They describe the document, not what an agent has read or been given.

## Limitations

What is **not** built in this build:

- Automatic delivery or injection of bundle context into agent sessions. This does not mean no agent can receive or read bundle content: agents read documents through the public Documents operations.
- Usage tracking, pulled-note records, counters and miss gaps.
- Editor actions beyond the surfaces listed above.

Known issues, accepted and not fixed:

- **First project create failure (F3)**: if the first `in_project_docs` create fails, the document's `vault_backend_id` stays `NULL`. Later revisions take the update path and fail with `KnowledgeNotFound`, so the note is never created. The Ticket copy and version history are kept.
- **Project matrix dates (A4)**: the review reported that the project matrix mixes millisecond and second timestamps. Source confirms the mismatch: filing writes millisecond timestamps (`filing.rs:138`), while the Zeus bundle labels format stored timestamps as seconds (`labels/context.rs:72-77`). Not fixed in this build.
- **Remote vault selectors (F1)**: remote peers may pass a `vault` selector on the legacy Knowledge operations. See [project vaults](../architecture/project-vaults.md#remote-boundary).

## Related

- [Documents domain](../architecture/documents-domain.md)
- [Project vaults](../architecture/project-vaults.md)
- [Workshop domain](../architecture/workshop-domain.md)
