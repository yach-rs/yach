---
title: Context Bundles
description: How agents file ticket planning documents with fileTicketDocument, how the Ticket Context, Project Context (Agent load) and Workshop Vault surfaces show them, how task injection differs from what the pages show, and what is not built yet.
type: guide
updated: 2026-12-05
references:
  - pkg/hades/src/documents/messages.rs
  - pkg/hades/src/documents/catalog.rs
  - pkg/hades/src/documents/reads.rs
  - pkg/hades/src/ticket/actor.rs
  - pkg/migrations/0131_ticket_bundle_slot_marked.sql
  - pkg/zeus/src/workshop/workbooks_room.rs
  - pkg/zeus/src/ticket/context_reader.rs
  - pkg/hades/src/documents/filing.rs
  - pkg/hades/src/documents/gallery.rs
  - pkg/hades/src/documents/seam.rs
  - pkg/hades/src/documents/estimate.rs
  - pkg/hades/src/project/promotion.rs
  - pkg/hades/src/project/workbooks.rs
  - pkg/hades/src/project/instructions.rs
  - pkg/hades/src/project/actor.rs
  - pkg/hades/src/tasks/actor.rs
  - pkg/zeus/src/project/context/agent_load.rs
  - pkg/zeus/src/project/context/mod.rs
  - pkg/zeus/src/workshop/context/mod.rs
  - pkg/zeus/src/components/file_reader.rs
  - pkg/zeus/src/components/workbook_editor.rs
  - pkg/zeus/src/ticket/context_wall.rs
  - pkg/zeus/src/ticket/context_reader.rs
  - pkg/zeus/src/labels/context.rs
  - pkg/zeus/src/labels/agent_load.rs
---

# Context Bundles

A ticket's workbook is a set of planning documents, one slot per entry kind, pinned when the ticket is created from the workbooks its phases use (`documents/seam.rs`, entries merged by kind). A ticket whose phases use no workbook stays unattached. A repeatable slot holds several documents of its kind. Agents file by document kind; Yach chooses the location. The design is in [documents domain](../architecture/documents-domain.md).

Global and project workbooks are a separate thing: see [Global and project workbooks](#global-and-project-workbooks).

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

### Location

A filed document stays with the ticket. To put a note in the project's docs, write it with the knowledge tools (`createKnowledge` with the project as the vault). The filer's agent, provider, session and stage are updated on each revision.

### Gallery

Enable **Has gallery** on the workbook schema, then choose **Writes** or **Reads** for Gallery on each phase. The ticket pins gallery availability at creation; changing the schema does not change an existing ticket.

Use `addTicketGalleryImage` with `path`, `label`, and `caption`. The file must be a PNG, JPEG, or WebP inside the verified phase workspace. Labels are unique within the ticket. Yach stores the image with the ticket, independent of the source workspace. The gallery holds 40 images; an additional filing changes nothing.

A phase with Gallery Reads or Writes can use `exportTicketGalleryImage` with `imageId` and `path`, or `exportTicketGallery` with `directory` to write each stored PNG as `<label>.png`. The destination directory must already exist inside the phase workspace. Export never follows symlinks or overwrites files. Batch export requires labels that are valid filenames; if a write fails, earlier exports remain.

`getTicketBundle`, `resolveTicketWorkbook`, and `getStageTask` return gallery metadata when they include the ticket workbook. Call `readTicketGalleryImage` with an `imageId` to view the pixels; the calling phase needs Gallery Reads or Writes on that ticket. Review fields of kind **Gallery images** take a non-empty list of image IDs from the same ticket. Chat → Workbooks and Ticket → Context open filed images, and review finding details show referenced images inline.

### Errors

| Error | Cause |
|---|---|
| `ContentEmpty`, `ContentTooLarge` | Empty content, or over 1 MiB |
| `UnknownSlot`, `SlotDisabled` | Kind not in the pinned workbook, or disabled |
| `SlotNotRepeatable` | Second document for a non-repeating slot |
| `VersionStale`, `DocumentNotFound` | Wrong `expected_version`, or unknown id |
| `NoWorkbookEntries`, `WorkbookUnavailable` | No pinned workbook, or pinned workbook unavailable |
| `StageUnresolved` | Caller is not a recorded stage session (e.g. a Flow node or reviewer flow agent) |

## Marked wrap-up entry

One entry kind per schema can be **marked** in Workshop → Phases → Workbooks, on the schema editor's entry form. Its text becomes the wrap-up commit message of a Git-first stage. A schema may mark at most one kind (`MultipleMarkedEntries`). The built-in templates mark none.

- **Pin.** The mark is copied when a ticket is pinned (`ticket_bundle_slots.marked`, migration 0131, default unmarked). Existing tickets are not re-read against the live schema, so they never gain a mark. When phases combine several schemas, only the earliest marked slot keeps its mark.
- **Selection.** At landing, the marked slot's document with the greatest `updated_at` is chosen, ties broken by document id. Its current version is used, even when the kind repeats.
- **Rendering.** The text is rendered mechanically with the Saved Response resolver (`expand`) using the ticket and project. Unknown spans stay verbatim. The agent never rewrites it.
- **Precedence.** An explicit landing override wins. Then a non-blank rendered marked text. Then the mechanical `<title> | <phase>` message. A blank or absent marked text creates no commit for itself. The message is the wrap-up commit only, never the merge-back merge commit.

Example. Mark a `commit` kind in the schema, then file one document of that kind:

```text
kind: commit
title: Wrap-up message
content_type: Markdown
content: "Implement {{ticket.name}}"
```

If the ticket is named `Improve tickets`, the landed commit's message is `Implement Improve tickets`. The span resolver is the one Saved Response uses.

## Surfaces

Everything below is informational; none of it changes gate or flow behavior.

**Ticket Context** (native, not a canvas): a slot wall on the full page and compact rows in the flyover. Empty slots name what belongs there. Filled slots show version, excerpt, filer, timestamp and estimated size.

The page's reader is **read-only**. It renders the open version as Markdown; its card menu offers **Compare** with the previous version. Flyover rows open the document in the shared file viewer as a generic `FileSource::Document` at its current version. Neither surface has Saved Response affordances, and the marked wrap-up entry gets no special preview. Edits go through filing, not the reader.

**Project Context, "Agent load"** (`pkg/zeus/src/project/context/agent_load.rs`) shows what an agent in the project loads. It has no sidebar and no switch:

- **Always read**: the project's instruction files at the project root (`listProjectInstructions` with no folder), with their token estimates.
- **Workbook chips**: one toggle per project workbook; several may be on. Turning a chip on adds that workbook's docs and exemplars to the budget bar and panels. A file several on workbooks bring counts once.
- **Editor**: `+ New` and **Edit** replace the bar with the workbook editor (name, description, Docs, Exemplars, a Vault and Repository Add panel). Save uses `saveWorkbook`; the chip menu's Delete uses `deleteWorkbook`. Rename edits the title in place. The ten-colour strip stores the hue in the icon-tone store, not in the workbook.
- Clicking a bar segment or row opens the file in the sidebar file viewer over the page.

Chip state is page state. It is off by default, not persisted, and changes only this page's view. The bar and panels are an estimate of what turning the chips on would add. They are not a record of what any task or session was given. Task delivery is covered in [Global and project workbooks](#global-and-project-workbooks). No task path reads instruction files: the instruction inventory is consumed only by its list operation and this page.

**Workshop Vault** (`pkg/zeus/src/workshop/context/mod.rs`) is the user's one personal vault in the Files layout: caret tree, search, front-matter table and read-only documents. It lists no project vaults and runs no cross-vault search. Vault management stays in Workshop → Context → Settings.

Workshop → Phases → Workbooks holds **Schemas** (the entries ticket workbooks hold) and the global **Workbooks**; the phase editor picks a schema with Writes/Reads and attaches global workbooks.

## Global and project workbooks

A workbook (`pkg/hades/src/project/workbooks.rs`) has a Yach-assigned UUID, a level (`global` or `project`, the latter with its project), a name, a description, **docs** (vault location — vault id, none for personal — plus vault-relative path) and **exemplars** (project location plus a path relative to that project's folder; a project workbook's own project only, any project for a global one). Files only; one file can sit in many workbooks. Operations are public Project operations: `listWorkbooks`, `saveWorkbook`, `deleteWorkbook`, `setDocumentWorkbooks`, `resolveWorkbooks`, `locateWorkbookFile`. A ticket's own workbook also has a UUID, kept on its pin in Documents.

A task schema field of kind **Workbooks** holds a list of ids as strings. `getStageTask` returns the task plus the full text of every doc and exemplar behind its phase's global workbooks and the ids it names, each file once, and — when a dynamic task names the ticket workbook — the documents filed so far. List tasks resolve global workbooks only. Unknown ids and unreadable files add nothing. Each workbook lists its size with `estimate_tokens`; unreadable files are marked missing.

## Promotion

Promotion **copies** a vault note between **personal** and **project** scope. `project/promotion.rs` reads the source and creates the target. It never moves or deletes the source. `PromoteVaultNote` is a privileged Project operation (`ProjectPrivilegedPromoteVaultNote` in `domain.rs`). `actor.rs` handles it before the `actor_dispatch` fallback. It is a sudo-path operation, not an agent RPC or MCP tool. No Zeus control calls it in this build: the Workshop Docs view that exposed it was replaced by the Workshop Vault page, and Project Context has no promotion control. No other scope is supported.

## Estimates

Sizes are `ceil(characters / 4)`. They describe the document, not what an agent has read or been given.

## Limitations

What is **not** built in this build:

- Automatic delivery or injection of the ticket workbook into agent sessions. This does not mean no agent can receive or read bundle content: agents read documents through the public Documents operations.
- Usage tracking, pulled-note records, counters and miss gaps.
- Editor actions beyond the surfaces listed above.

Known issues, accepted and not fixed:

- **Remote vault selectors (F1)**: remote peers may pass a `vault` selector on the legacy Knowledge operations. See [project vaults](../architecture/project-vaults.md#remote-boundary).

## Related

- [Documents domain](../architecture/documents-domain.md)
- [Project vaults](../architecture/project-vaults.md)
- [Workshop domain](../architecture/workshop-domain.md)
