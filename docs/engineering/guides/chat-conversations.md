---
title: Chat Conversations Guide
type: guide
updated: 2026-11-23
references:
  - pkg/zeus/src/chat/page/tabs.rs
  - pkg/zeus/src/chat/page/header.rs
  - pkg/zeus/src/chat/page/lifecycle.rs
  - pkg/zeus/src/chat/composer.rs
  - pkg/zeus/src/chat/composer/queue.rs
  - pkg/zeus/src/chat/composer/queue_view.rs
  - pkg/zeus/src/chat/composer/responses.rs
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
| Pin icon | Moves the tab into the pinned group, left of the divider |
| Drag a tab onto another in the same group | Reorders it |
| **Ctrl+Tab** / **Ctrl+Shift+Tab** | Next / previous open tab, then focus returns to the input |
| **×** (Close tab) | Hides the tab. Nothing is cancelled or deleted |

Tabs and pins persist across restarts.

## Close vs remove

| | Close tab | Remove |
|---|---|---|
| Where | The **×** on a tab | Trash icon in All conversations, or Remove in the conversation menu |
| Effect | Hides the tab only | Deletes the local conversation record and its saved transcript |
| Confirmation | None | Yes: "Remove this conversation?" |
| Provider cancel | None | None (the dialog says so) |

Use close to clear your tab bar. Use remove only when you want the record gone. A failed removal leaves the conversation in place and shows the error.

## Find a conversation

- **Recent** lists conversations by last activity; **Pinned** lists pinned ones first.
- Search matches titles and project names.
- Recent order uses the activity time loaded with the list. Ordinary turn activity does not refresh it until the list reloads (accepted limitation F7).

## Agent and model

- The footer's left side holds **Agent** and **Model**. Choosing one applies it to the provider's session.
- Yach remembers the agent per provider and per session, and the effort per provider and model. Memory is saved only after the provider accepts the change.
- When you reopen a conversation, Yach applies its saved agent before the next send. The input area shows loading until that finishes. If it fails, press **Reconnect**. Sends wait until the agent is applied.

## Send, queue and cancel

- **Enter** sends. **Shift+Enter** adds a line. The input grows to seven lines.
- While a turn runs, Enter queues the message. Each queued row offers **Send now**, **Edit** and **Delete**.
- A row already being sent cannot be edited or deleted.
- **Send now** cancels the running turn. The queued message is dispatched only after the old turn reports a real stop. A cancel call that returns is not treated as a stop.
- **Cancel** appears in the footer only while a turn runs.
- If a send fails and the input is empty, the text returns to the input so you can retry. If the cancel fails, a retry action appears.

## Attach, Command and Respond

- **Attach** adds images. Pasting an image also attaches it.
- **Command** opens the command picker. Enter chooses the highlighted command.
- **Respond** opens saved responses. Enter inserts one at the caret. The platform primary modifier with Enter sends it immediately without touching your draft.
- To save a message as a response, click the star on one of your own messages. It opens a save dialog.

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
