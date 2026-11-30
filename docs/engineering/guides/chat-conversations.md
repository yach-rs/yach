---
title: Chat Conversations Guide
type: guide
updated: 2026-11-30
references:
  - pkg/zeus/src/chat/page/tabs.rs
  - pkg/zeus/src/chat/page/header.rs
  - pkg/zeus/src/chat/page/lifecycle.rs
  - pkg/zeus/src/chat/composer.rs
  - pkg/zeus/src/chat/composer/queue.rs
  - pkg/zeus/src/chat/composer/queue_view.rs
  - pkg/zeus/src/chat/composer/mention_picker/matching.rs
  - pkg/zeus/src/chat/composer/mention_picker.rs
  - pkg/hades/src/project/session_messaging.rs
  - pkg/hermes/src/projects/recipients.rs
  - pkg/zeus/src/chat/composer/responses.rs
  - pkg/zeus/src/chat/composer/commands.rs
  - pkg/hades/src/utils/response_template.rs
  - pkg/zeus/src/chat/transcript.rs
  - pkg/zeus/src/chat/page/input_area.rs
  - pkg/zeus/src/settings.rs
  - pkg/zeus/src/application/commands/mod.rs
  - pkg/zeus/src/application/shell/navigation.rs
  - pkg/hades/src/labels/chat.rs
  - docs/engineering/architecture/chat-session-lifecycle.md
---

How to use the chat controls that exist today. Source-backed; the latest restore, admission and background-work changes have not had native QA.

## Open and start a conversation

- Click **+** (Start new session) on the tab row. With several providers, pick one; with none, settings opens.
- Open conversations appear as tabs. Click a tab to select it.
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

Use close to clear your tab bar. Use remove only when you want the record gone. A failed removal leaves the conversation in place and shows the error.

## Find a conversation

- **Recent** lists conversations by last activity.
- Search matches titles and project names.
- Recent order uses the activity time loaded with the list. Ordinary turn activity does not refresh it until the list reloads (accepted limitation F7).

## Agent and model

- The footer's left side holds **Agent** and **Model**. Choosing one applies it to the provider's session.
- Yach remembers the agent per provider and per session, and the effort per provider and model. Memory is saved only after the provider accepts the change.
- When you reopen a conversation, Yach applies its saved agent before the next send. The input area shows loading until that finishes. If it fails, press **Reconnect**. Sends wait until the agent is applied.

## Send, queue and cancel

- **Enter** sends, unless the `@` picker is open. **Shift+Enter** adds a line. The input grows to seven lines.
- While a turn runs, Enter queues the message. Each queued row offers **Send now**, **Edit** and **Delete**.
- A row already being sent cannot be edited or deleted.
- **Send now** cancels the running turn. The queued message is dispatched only after the old turn reports a real stop. A cancel call that returns is not treated as a stop.
- **Cancel** appears in the footer only while a turn runs.
- If a send fails and the input is empty, the text returns to the input so you can retry. If the cancel fails, a retry action appears.

## Attach, Command and Respond

- **Attach** adds images. Pasting an image also attaches it.
- **Command** opens the command picker. Enter chooses the highlighted command.
- **Respond** opens saved responses in the Command flyover. Enter on a response inserts it: at the caret, or in place of a typed `/query`. A response never sends by itself; press **Send** or Enter in the composer afterwards.
- To save a message as a response, click the star on one of your own messages. It opens a save dialog.

### Placeholders in responses

A response can contain `{{ ticket.* }}` and `{{ project.* }}` fields. Yach fills them in from the conversation it is inserted into, at insert time. The saved response is never changed.

```text
Follow up on {{ ticket.name }} ({{ ticket.id }}) in {{ project.name }}.
```

| Field | Value |
|---|---|
| `ticket.id`, `ticket.name`, `ticket.projectId` | The ticket's id, stored title and project id |
| `ticket.tags` | Tags, comma and space separated, in the order assigned |
| `ticket.state` | `active`, `closed` or `cancelling` |
| `ticket.currentStage` | Stage number, decimal |
| `ticket.closedAt` | Close time as decimal Unix seconds; stays as written while the ticket is open |
| `project.id`, `project.name` | The project's id and name |
| `project.createdAt` | Creation time as decimal Unix seconds |
| `project.machineKind` | `UserRepository` or `YachAgent` |
| `project.buildLogDir` | Build log directory; stays as written when none is recorded |

- A conversation linked to a ticket can resolve both `ticket.*` and `project.*`; a value the store does not hold stays as written. A project-only conversation resolves `project.*` and leaves `ticket.*` as written. A conversation with neither leaves every field as written.
- Unknown fields, unavailable values and unterminated `{{` spans stay exactly as typed.
- The instruction you type is never expanded, only the saved response.

To set a response for a Workshop stage, open **Workshop → Phases**, open the phase set, and in an interactive step choose a saved response by name or **None**, then **Save**. The stage's first turn uses that response when it launches. There is no response picker at launch. Workshop owns the setting; see [Workshop rules](../../../pkg/zeus/src/workshop/AGENTS.md).

## Mention another session

- Type **@** at the start of the draft or after whitespace, then start typing a name. The picker shows only matching names. Fuzzy matching can skip spaces, so `@PRD1028` finds **PRD 1028**. A ticket session can find eligible Project Sonya and other current ticket sessions in the same project. Project Sonya can find eligible ticket sessions in that project.
- With the picker open, **Enter** inserts the highlighted suggestion, and a click inserts it too. Neither sends. Enter sends only when no picker intercepts it.
- A ticket inserts its exact id. Sonya inserts her address:

```text
Coordinate with @PRD 1028 [ticketId=<ticket-id>] before you merge.
@Sonya [destination=ProjectSonya]
```

- The receiving agent sends with `queueSessionMessage` using that address. Yach resolves the live session at call time; the mention holds no session id.
- Suggestions are not permission. A recipient that stops being eligible before the call is refused.
- **Queued is not delivered.** It means the recipient's queue accepted the message. The queue then delivers it under its existing rules; nothing reconnects or retries for it, and no reply is promised.
- Your own session never appears, and a session without a project offers no recipients.

## Subagents and stage tasks

- **Subagents** appear in the footer only when the agent reports them. The composer has no Tasks control.
- In the stage overview, the **Tasks** action after Approve opens the stage's tasks in the supplemental rail: the plan, each task's progress, and its dependencies.
- **Open inspector** opens a subagent read-only. An inspector accepts no input.

## Reading the status icons

- A warning triangle beside the title means the provider could not apply a launch setting exactly. Its tooltip lists the affected subject and reason.
- This icon describes launch settings only. It is not a sandbox, a permission check, or a guarantee after you change modes.

## Related

- [Chat session lifecycle](../architecture/chat-session-lifecycle.md)
- [Chat UI owner rules](../../../pkg/zeus/src/chat/AGENTS.md)
- [Bridge rules](../../../pkg/poseidon/src/desktop/bridges/AGENTS.md)
- [Assistant reading preferences](../concepts/assistant-reading-preferences.md)
- [Bounded chat images](../concepts/bounded-chat-images.md)
