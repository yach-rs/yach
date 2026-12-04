---
title: Chat Conversations Guide
type: guide
updated: 2026-12-04
references:
  - pkg/zeus/src/chat/page/tabs.rs
  - pkg/zeus/src/chat/page/lifecycle.rs
  - pkg/zeus/src/chat/composer.rs
  - pkg/zeus/src/chat/composer/queue.rs
  - pkg/zeus/src/chat/composer/attachments.rs
  - pkg/zeus/src/chat/composer/mention_picker.rs
  - pkg/zeus/src/chat/composer/mention_picker/matching.rs
  - pkg/zeus/src/chat/composer/responses.rs
  - pkg/zeus/src/chat/transcript.rs
  - pkg/zeus/src/chat/builds_rail.rs
  - pkg/zeus/src/components/rail.rs
  - pkg/zeus/src/chat/view_model.rs
  - pkg/hermes/src/discuss/queue.rs
  - pkg/hermes/src/store/recipients.rs
  - pkg/hermes/src/store/queries.rs
  - pkg/hermes/src/store/builds.rs
  - pkg/hermes/src/pipe/host_calls.rs
  - pkg/hades/src/utils/response_template.rs
  - pkg/hades/src/project/instructions.rs
  - docs/engineering/architecture/chat-session-lifecycle.md
---

How to use the chat controls that exist today. Source-backed; the latest restore, admission and background-work changes have not had native QA.

## Open and start a conversation

- Click **+** (Start new session) on the tab row. With several providers, pick one; with none, settings opens.
- The status dot on a tab is yellow when a decision is pending and cyan while the agent works.

## Tabs

| Action | Effect |
|---|---|
| Drag a tab onto another | Moves it before that tab |
| **Ctrl+Tab** / **Ctrl+Shift+Tab** | Next / previous open tab, then focus returns to the input |
| **×** (Close tab) | Hides the tab. Nothing is cancelled or deleted |

Open tabs and their order persist across restarts.

## Close vs remove

| | Close tab | Remove |
|---|---|---|
| Where | The **×** on a tab | Trash icon in All conversations, or Remove in the conversation menu |
| Effect | Hides the tab only | Deletes the local conversation record and its saved transcript |
| Confirmation | None | Yes: "Remove this conversation?" |
| Provider cancel | None | None (the dialog says so) |

A failed removal leaves the conversation in place and shows the error.

## Find a conversation

**Recent** lists conversations by last activity; search matches titles and project names. Ordinary turn activity does not reorder the list until it reloads (accepted limitation F7).

## Agent and model

- The footer's left side holds **Agent** and **Model**. Choosing one applies it to the provider's session.
- Yach remembers the agent per provider and per session, and the effort per provider and model. Memory is saved only after the provider accepts the change.
- Reopening a conversation applies its saved agent before the next send. If that fails, press **Reconnect**; sends wait until the agent is applied.

## Send, queue and cancel

- **Enter** sends, unless the `@` picker is open. **Shift+Enter** adds a line.
- While a turn runs, Enter queues the message. Each queued row offers **Send now**, **Edit** and **Delete**; a row already being sent cannot be changed.
- **Send now** cancels the running turn. The queued message is dispatched only after the old turn reports a real stop. A cancel call that returns is not treated as a stop.
- **Cancel** appears in the footer only while a turn runs. If a send fails and the input is empty, the text returns so you can retry; if a cancel fails, a retry action appears.
- **Up / Down recall is not working in this revision.** Do not rely on it to reuse earlier messages.

## Attach, Command and Respond

- **Attach** adds images. Pasting an image also attaches it.
- **Command** opens the command picker. **Respond** opens saved responses in the Command flyover. Enter on a response inserts it, at the caret or in place of a typed `/query`. A response never sends by itself. Save a message as a response with the star on one of your own messages.

### Numbered images

This applies to the **desktop** composer only. Each desktop image gets a number, never reused in its session. **Paste** writes a marker into the draft, `(image 3)`; **Attach** writes none.

When the claimed batch contains at least one numbered image, Yach appends a manifest that lists every claimed image in order, including unnumbered ones as `unnumbered`. A `Removed before sending` line appears only in that case, and only for removed numbers whose marker is still in the text. Resource links are not listed.

```text
Compare (image 3) with the other screenshot.

Attached images, in order: 1) image 4; 2) unnumbered.
Removed before sending: image 3.
```

The session records the message with the manifest included; Yach does not strip it from the transcript. Numbering and the manifest are verified by source reading only. There is no native QA of desktop image sending in this revision, so do not rely on it for a live run.

### Placeholders in responses

A response can contain `{{ ticket.* }}` and `{{ project.* }}` fields, filled in from the conversation it is inserted into at insert time. The saved response is never changed.

```text
Follow up on {{ ticket.name }} ({{ ticket.id }}) in {{ project.name }}.
```

| Field | Value |
|---|---|
| `ticket.id`, `ticket.name`, `ticket.projectId` | The ticket's id, stored title and project id |
| `ticket.tags`, `ticket.state`, `ticket.currentStage` | Tags in assigned order; `active`, `closed` or `cancelling`; stage number |
| `ticket.closedAt` | Close time as decimal Unix seconds; stays as written while open |
| `project.id`, `project.name`, `project.createdAt` | The project's id, name, and creation time as decimal Unix seconds |
| `project.machineKind` | `UserRepository` or `YachAgent` |
| `project.buildLogDir` | Build log directory; stays as written when none is recorded |

A ticket-linked conversation resolves both `ticket.*` and `project.*`; a project-only one resolves `project.*`. Unknown fields, unavailable values and unterminated `{{` spans stay as typed. Only the saved response is expanded; your typed instruction never is.

To set a response for a Workshop stage, open **Workshop → Phases**, choose the step's saved response or **None**, then **Save**. See [Workshop rules](../../../pkg/zeus/src/workshop/AGENTS.md).

## Mention a session or a reference

Type **@** at the start of the draft or after whitespace, then type a name. Fuzzy matching can skip spaces, so `@PRD1028` finds **PRD 1028**.

```text
Coordinate with @PRD 1028 [ticketId=<ticket-id>] before you merge.
@Sonya [destination=ProjectSonya]
Compare with @README.md [path=docs/README.md] and @Plan [workbookId=<workbook-id>].
```

- **Recipients** are ticket sessions and Project Sonya in the same project. Your own session never appears.
- **References** are files from this conversation's recorded workspace and workbooks its stage can use. A file listing stops at 1,000 files or 4,000 entries and shows a notice.
- With the picker open, **Enter** or a click inserts the highlighted row. Neither sends.
- **Queued is not delivered.** It means the recipient's queue accepted the message. A recipient that stops being eligible before sending is refused.

## Inline activity and the build rail

- Thoughts and tool calls in one assistant turn group into an activity row; prose ends a group. Collapsed, it summarises its members; open it to see each one.
- A group opens when any of its members is visible. Under the default setting a streaming turn's members are visible and a finished turn's are not, unless you toggle them. Always show keeps members visible; always hide keeps them hidden, and the turn's button still lets you peek. Opening a group manually shows all its members.
- The build rail shows the running stage's builds. Logs are **Stdout** then **Stderr**. A failed run defaults to **Stderr**; other runs default to **Stdout**. Choosing a log tab keeps that tab, and choosing a run clears it.
- A running build follows its output until you scroll away from the bottom. New output does not move a detached view. **Stick to bottom** resumes following; picking a tab or a run also resumes it.
- The store holds only the last 256 KB of each stream; earlier output is not shown here, though the build's log files keep the full output.

## Subagents and stage tasks

- **Subagents** appear in the footer only when the agent reports them. **Open inspector** shows one read-only; an inspector accepts no input. The composer has no Tasks control.
- In the stage overview, **Tasks** after Approve opens the stage's plan, task progress and dependencies in the supplemental rail.
- A warning triangle beside the title means the provider could not apply a launch setting exactly; its tooltip gives the subject and reason. It is not a sandbox, a permission check, or a guarantee after you change modes.

## Related

- [Chat session lifecycle](../architecture/chat-session-lifecycle.md)
- [Chat UI owner rules](../../../pkg/zeus/src/chat/AGENTS.md)
- [Bridge rules](../../../pkg/poseidon/src/desktop/bridges/AGENTS.md)
- [Assistant reading preferences](../concepts/assistant-reading-preferences.md)
- [Bounded chat images](../concepts/bounded-chat-images.md)
