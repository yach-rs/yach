---
title: 1023 Improve Chat Rail
description: The current chat rail is a good start but needs a lot of work before it shines.
roadmap_row: aha
depends_on: []
updated: 2026-11-21
references: []
---

## To be done

* The question tool doesn't display the header and question text when it asks a single question; batches of several questions display correctly. For a single question, `render_step` (`pkg/src/chat/requests.rs:1008-1015`) drops the field's description whenever the request message is non-empty and shows the message instead, and it shows the header (title) only as a fallback. A single question should render the same way as one question in a batch: its header, then its text.
* We need to separate out the agent (rename it to "agent", not "session mode") from the model and display both in two separate buttons -- these should be two buttons
* We should have "always show" or "always hide" or "default" options for tools and thinking in the display options overlay
* Commands don't seem to send properly from the chat rail
* Shift+Enter should give us a new line and the box should extend up at least to like 7 lines or something. 
* Currently we cannot paste in multiple line copy as the new lines are "eaten" by the input field.
* the plus button should be a button.
* when we have queued messages we need to display them and offer "options" such as "send now" "edit" or "delete".
* top left we need to harmonize the dashboard icon with what we use on other views. if the session relates to a ticket the icons should be there for the ticket with links to the actual project and ticket respectively
* need a faster way to switch between chats (ctrl+tab?)
* we need to be able to pin conversations to the top of the convo list; the others need to be sorted by recent activity
* subagents aren't being captured
* long images "escape" their container and run behind the reply
* when we reboot we don't save the agent that was last used. we're always getting back to sonya
* we should remember the last reasoning level you used for a model so when you switch to it again it is there by default
* we aren't showing tps and ttft in the chat intterface but we should be (we can time these from the ui no problem)

## Decided

**Status:** comps generated 2026-11-21 with `openai/gpt-image-2`. The user picked the tab row above the header (C2) on the Impeccable decision page. Not implemented.

- **Chats switch through a tab row above the header (user, 2026-11-21, Impeccable decision C2).** The page's top row holds conversation tabs, like browser tabs. Pinned tabs come first, narrow with a pin glyph, then a divider, then open chats by most recent activity. A cyan dot marks a chat that is working and a yellow dot marks one that needs you. **+** and **All conversations ▾** sit at the right end. The current tab opens into the chat's own header bar beneath it. Ctrl+Tab moves through the tabs.
- **All conversations ▾** lists every chat: search, then Pinned, then Recent by last activity. Each row shows its title, project and relative time with the same dots. Hovering a row shows a pin toggle.
- **Header bar:** dashboard icon, project icon and, when the chat belongs to a ticket, a ticket icon, each linking to its page. Then the project tile and name, then the title. This matches the ticket full-page bar.
- **Composer:**
  - **Separate controls.** The agent and the model are two separate buttons on the left, labelled only with their values: "chief-of-staff ▾" and "GPT-6.2 Sol · Medium ▾", with no "Agent:" or "Model:" prefix. Their menus are titled Agent and Model, and the words "Session mode" go. **+** is an outlined button and the last button on the row, after Send (user, 2026-11-21).
  - **Input.** Shift+Enter inserts a new line. The input grows to seven lines, then scrolls. Pasted text keeps its line breaks.
  - **Queue.** Queued messages show above the input as "Queued · N", each with **Send now**, **Edit** and **Delete**.
- **Model menu:** today's flyover stays as it is: a searchable **Model** select, then an **Effort** select. Only its **Session Mode** field goes, because the agent now has its own button (user, 2026-11-21). A model reopens at the effort you last used with it. The last agent you used is restored after a restart instead of falling back to Sonya.
- **Speed:** each reply's metadata line shows the time to first token and tokens per second, measured by the UI. A working reply shows its live tokens per second.
- **Display options:** Reading settings gains a **Display** section with **Tool calls** and **Thinking**, each set to Default, Always show or Always hide.
- **Questions:** a single question renders like one question in a batch, with its header and then its text.
- **Images:** a tall image stays inside the reply column at a capped height with **Open full size**, and never runs behind the next message.
- **No visual design:**
  - Commands sent from the chat must reach the session.
  - Subagents must be captured.

| Frame | File |
|---|---|
| Tabs above the header (approved) | [1-chat-tabs.png](../../../../design/03.shipped/product/1023-chat-rail/1-chat-tabs.png) |
| Header, composer, queue, speed | [2-composer-and-header.png](../../../../design/03.shipped/product/1023-chat-rail/2-composer-and-header.png) |
| Model and agent menus, display options | [3-menus-and-display.png](../../../../design/03.shipped/product/1023-chat-rail/3-menus-and-display.png) |
| Single question, all conversations, bounded image | [4-question-pins-images.png](../../../../design/03.shipped/product/1023-chat-rail/4-question-pins-images.png) |

The comps show illustrative data. Baseline captures of the current page are in `.tmp/sessions/2026-11-21-chat-rail/screenshots/`.
