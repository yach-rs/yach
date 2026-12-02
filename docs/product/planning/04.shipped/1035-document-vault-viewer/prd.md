---
title: 1035 Document and Vault Viewer
description: "Reading documents, vaults and repository files in Yach: the Files tab, Project Context as agent load, the Workshop Vault page, and one Reading settings control for every file reader."
updated: 2026-12-01
---

## Status

Implemented in the working tree under Build stage 3 of ticket 2e55d81f. This document does not claim a release. The final `make zedy` gate has not been run on this build. The QA captures in [designs/](designs/) are review evidence, not proof of final behaviour.

## Problem

Documents and vaults were read through surfaces that did not match. Vault documents and repository files were reached differently. The file reader's display controls were ad-hoc text buttons. Project › Context hid what an agent actually loads behind a three-way switch.

## Goal

Reading should be coherent across every tab and reader:

- Each project has a **Files** tab for its vault and its repository.
- **Project › Context** shows what agents load: the instruction files plus the workbooks the user turns on.
- **Workshop › Vault** is the user's personal vault, in the same layout as Files.
- Every file reader has one **Reading settings** control, with settings kept per reader.

Design comps are in [designs/](designs/). Requirements and design decisions were settled in the ticket; this PRD describes the implemented workflow.

## User workflow

### Project tabs

The project tabs are **Work · Files · Context · Machines · Now · Manage**. Files is purple and sits before Context. The old in-page Workbooks / Docs / Instructions switch is gone.

### Project › Files

- **Sidebar, top to bottom:** the title "Files"; the section label "Vault · `<root>/`" with the search field directly under it and the vault tree; the section label "Repository" with the repository tree. The repository tree hides the vault folder, so the vault appears once.
- Trees start collapsed. Folders are not selectable; a caret opens and closes them. Only files are selectable. There are no folder icons.
- The main pane shows the chosen file. When a file is available and nothing is chosen, the first available file opens. When no file is available, the main pane shows a quiet line instead.
- The repository is browse-only. Only the vault is searched.

### Searching the vault

- One field, "Search the vault". There is no mode menu.
- **Plain text** searches full text and similarity together and shows one list, deduplicated by path.
- **`key:value`** (two or more letters, a colon, two or more letters) is a front-matter search. The key appears as a chip in the field. × clears it.
- While a search is active, its results replace the whole sidebar tree. A text result shows the file name, folder and one matching line with the query words marked. A front-matter result shows the matched field and folder. Choosing a result opens the file in the main pane, with matches marked in the body or the matching front-matter row marked.
- No matches: one quiet line, "No vault documents match.". The tree stays hidden until the search is cleared, and the open file stays open.

### Reading files

- **Markdown** renders as before, with no line numbers and no blame. Leading front matter renders as a plain two-column table under the header. Long lists show three values and "N more". The table belongs to the shared Markdown renderer, so chat, sticky notes and canvas Markdown show it too.
- **Other files** open as highlighted source with line numbers in the standard inset box.
- **Reading settings** is one book button at the header's right. It opens a popover:
  - Source files: Display → Line numbers (Show/Hide), Blame (Show/Hide); Layout → Content width.
  - Markdown: Layout → Content width only.
  - Content width is a slider with a 5% minimum and a default of 100%. Lower values narrow the content column.
  - Blame shows once per run of consecutive lines from one commit.

### Reader settings per surface

Three readers keep separate settings: Project › Files, Workshop › Vault, and the sidebar file viewer (for example, in Chat). Changing one never changes another. The sidebar viewer's body and its document inspector column are unchanged.

The sidebar viewer's existing **Blame** is still its task and stage attribution, and it is offered only for those sources. A Phase-attributed Markdown file keeps the Display controls, because that attribution works on Markdown too. Other Markdown shows Layout only.

### Project › Context ("Agent load")

- The page shows what an agent in this project would load, with no sidebar. It has three parts:
  - a row of workbook chips, one per workbook, several may be on, then `+ New`;
  - one full-width bar with a total token **estimate**: instruction files first, then the docs and exemplars of each workbook that is on;
  - three panels: Always read, Docs and Exemplars, each with a total. A file several workbooks bring counts once and is tagged "in N".
- The bar and panels are a what-if view. They estimate what turning the chips on would add. They do not show what any task or session was actually given.
- With no workbook on, the bar holds the instruction files and the page reads "Turn on a workbook to add its docs and exemplars.".
- Hovering a segment highlights it and its row, and a tooltip gives the path, size and workbook colours. Clicking a segment or row opens the file in the sidebar file viewer over the page.
- **Chip menu** (⋮): Edit, Rename, a ten-colour strip, and Delete behind a confirmation "Delete `<name>`?".
- **`+ New` and Edit** open the workbook editor in place of the bar. Its Add panel uses the vault and repository trees with checkboxes on files. Save and Cancel sit in a footer. Chips cannot be toggled while the editor has unsaved changes.
- Chips and keyboard use are supported: Space toggles a chip, Shift+F10 or the Menu key opens its menu, and arrows move within it.
- The chip on/off state is page state. It is not saved and does not change what any task receives. Task delivery is covered in the [context bundles guide](../../../../engineering/guides/context-bundles.md).

### Project › Manage › Project vault

- The Manage view bar has a **Project vault** action beside Workspace setup and Open execution records. It is hidden for agent projects and for projects without a local root.
- The modal holds only the vault folder. The field shows the default `docs/`. Save stores the folder; an empty field restores the default.
- **Examples:** type `notes/` into the field and press Save; or press **Choose folder** and use the native picker. The picker does not open at the project root, and a folder outside the project is rejected with "Choose a folder inside the project.".
- Changing the folder moves no documents. It changes which folder the vault reads from, and re-registers that root with Kea.

### Workshop › Vault

- The Workshop tab "Vaults" is now **Vault** and shows only the personal vault. Project vaults are reached through each project's Files tab.
- It uses the Files layout: the title, the search field directly under it, the caret tree, and a main pane that shows the chosen file when one is available. Documents are read-only.
- When the vault is empty, the search field is disabled, the sidebar reads "No documents yet.", and the main pane explains that agents add notes with their knowledge tools or that a folder can be chosen in Settings.
- Vault management stays in Workshop → Context → Settings.

## Practical examples

- **Find architecture notes.** On Project › Files, type `type:architecture` into Search the vault. The results replace the tree; choose `overview.md` to open it. The matching front-matter row is marked.
- **Find words in the vault.** Type `documents domain`. Plain-text results combine similarity and full-text matches. Choosing one opens the file with the words marked in the body.
- **Show line numbers off in a source file.** Open `pkg/hades/src/documents/filing.rs` from Repository, press the book button, and choose Display → Line numbers → Hide. Workshop › Vault and the sidebar viewer keep their own settings.
- **See what agents would load.** On Project › Context, turn on a workbook chip. Its docs and exemplars join the estimate bar after the instruction files. Click a segment to read the file in the sidebar viewer.

## Data and disk contract

- Reads stay inside the project root and the vault root. The personal vault reads only its configured root.
- The repository tree and blame are UI-only reads. They run on the Tokio runtime through `application/shell/services.rs`, not through the Project actor. They are local Hades helpers, not bus operations, generated MCP tools, or remote operations.
- **Blame** (`pkg/hades/src/project/blame.rs`) reuses the embedded jj `FileAnnotator` that task attribution uses. It does not use `gix-blame`, and the `gix` dependency features are unchanged. The annotation runs against the HEAD commit for the displayed content. Lines not yet committed show "not committed yet". Blame is unavailable when the root is not a supported local Git repository, when the file is untracked or binary, or when the file is too large. Each case shows its reason.
- **File reads and blame** share a 1 MiB limit. Instruction previews truncate instead.
- **Repository tree:** up to 500 entries. Symlinks, `.git`, `.jj` and the vault folder are skipped. When the cap is reached the tree says so; which entries appear is not guaranteed.
- No indexing, caching or persistence of the repository. Repository files are never searched.
- Documents are never edited in place. The folder setting moves no documents and creates none.

## Limitations

- Search covers the project vault or the personal vault, one at a time. It never covers the repository or another vault.
- Documents are read-only in every reader. Note promotion is not available in the UI in this build.
- The Context chips do not persist, and the estimate does not record what a task received.
- The sidebar viewer's body and document inspector are not redesigned.
- Blame is line-run attribution from Git history only. Outside Git, or for untracked files, it is unavailable. The 500-entry cap means a large repository may show a partial tree.
- The Context page does not show per-folder instruction previews.

## Verification status

- Automated tests cover the repository walk (vault exclusion, symlinks, entry limit), blame runs, the front-matter split, and the reader settings defaults and parsing.
- The Files tree, the search merge, the Context chips and editor, and the Workshop Vault page have no automated UI tests. They are verified by reading the source and the QA captures below.
- The final build gate has not been run on this build.

## Evidence

The [designs/](designs/) folder holds 38 images: 19 design comps and 19 QA captures. The comps are the design intent. The QA captures are review evidence, not proof of final behaviour. Two caveats apply:

- [qa-files-search-text-t2.png](designs/qa-files-search-text-t2.png) predates the row-height and keyboard fix. It does not show the current search row behaviour.
- [qa-chat-viewer-settings.png](designs/qa-chat-viewer-settings.png) is Context's shared sidebar viewer capture, not a Chat capture. Chat's source state was not seeded.

| Surface | Design comp | QA capture |
|---|---|---|
| Files, Markdown with front matter | [comp-files-markdown.png](designs/comp-files-markdown.png) | [qa-files-markdown-t2.png](designs/qa-files-markdown-t2.png) |
| Files, Markdown Reading settings | [comp-files-markdown-settings.png](designs/comp-files-markdown-settings.png) | [qa-files-markdown-settings.png](designs/qa-files-markdown-settings.png) |
| Files, source with blame | [comp-files-source.png](designs/comp-files-source.png), [comp-files-source-settings.png](designs/comp-files-source-settings.png) | [qa-files-source.png](designs/qa-files-source.png), [qa-files-source-settings.png](designs/qa-files-source-settings.png) |
| Files, text search | [comp-files-search-text.png](designs/comp-files-search-text.png) | [qa-files-search-text-t2.png](designs/qa-files-search-text-t2.png) (predates the row-height and keyboard fix) |
| Files, front-matter search | [comp-files-search-frontmatter.png](designs/comp-files-search-frontmatter.png) | [qa-files-search-frontmatter.png](designs/qa-files-search-frontmatter.png) |
| Files, no matches | [comp-files-search-empty.png](designs/comp-files-search-empty.png) | [qa-files-search-empty.png](designs/qa-files-search-empty.png) |
| Sidebar viewer settings (shared, Context capture) | [comp-chat-viewer-settings.png](designs/comp-chat-viewer-settings.png) | [qa-chat-viewer-settings.png](designs/qa-chat-viewer-settings.png) |
| Context, no workbook | [comp-context-none.png](designs/comp-context-none.png) | [qa-context-none.png](designs/qa-context-none.png) |
| Context, one workbook | [comp-context-one.png](designs/comp-context-one.png) | [qa-context-one.png](designs/qa-context-one.png) |
| Context, three workbooks | [comp-context-three.png](designs/comp-context-three.png) | [qa-context-three.png](designs/qa-context-three.png) |
| Context, hover | [comp-context-hover.png](designs/comp-context-hover.png) | [qa-context-hover.png](designs/qa-context-hover.png) |
| Context, new workbook | [comp-context-new.png](designs/comp-context-new.png) | [qa-context-new.png](designs/qa-context-new.png) |
| Context, chip menu | [comp-context-chip-menu.png](designs/comp-context-chip-menu.png) | [qa-context-chip-menu.png](designs/qa-context-chip-menu.png) |
| Context, edit workbook | [comp-context-edit.png](designs/comp-context-edit.png) | [qa-context-edit.png](designs/qa-context-edit.png) |
| Manage, Project vault modal | [comp-manage-vault-modal.png](designs/comp-manage-vault-modal.png) | [qa-manage-vault-modal.png](designs/qa-manage-vault-modal.png) |
| Workshop Vault, note open | [comp-workshop-vault.png](designs/comp-workshop-vault.png) | [qa-workshop-vault.png](designs/qa-workshop-vault.png) |
| Workshop Vault, search | [comp-workshop-vault-search.png](designs/comp-workshop-vault-search.png) | [qa-workshop-vault-search.png](designs/qa-workshop-vault-search.png) |
| Workshop Vault, empty | [comp-workshop-vault-empty.png](designs/comp-workshop-vault-empty.png) | [qa-workshop-vault-empty.png](designs/qa-workshop-vault-empty.png) |

The design entry and its decisions are on ticket 2e55d81f. Where a comp disagrees with the decisions, the decisions win.
