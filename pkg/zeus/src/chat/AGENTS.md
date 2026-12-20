# Chat UI — Phase-Independent Session Surface

Owns the retained chat page, persistent conversation tabs, per-session composers and their queue projections, transcript projection, assistant reading view, tool rail, and fullscreen expansion. The chat surface works regardless of Lexomis phase; a displayed phase is ticket context, not the provider's mode or the bridge's connection lifecycle.

## Ownership

- `page.rs` composes `ChatPage` and `SessionSurface`. `page/lifecycle.rs` owns session start, restore, reconnect, agent and option memory, rename, and removal flows. `page/tabs.rs` owns open, selected and reordered tabs.
- `composer.rs` owns per-session input, command and response pickers, the footer, and inspector lifecycle. `composer/queue.rs` and `composer/queue_view.rs` present and control the Hermes-owned send queue through an in-memory projection; that projection is never authoritative. `composer/mention_picker.rs` and its submodules own the `@` picker: recipient, file and workbook rows.
- `transcript.rs` owns transcript rendering, history load, expansion, and controls.
- `view_model.rs` owns the projection from Corv stream events into display items.
- `voice_service.rs` defines the desktop voice boundary: `VoiceCapture`, `VoiceDictation`, `VoiceSpeech` traits and `VoiceServices` global. `composer/voice.rs` owns the per-composer voice hold, mode selection (Direct vs Dictation), and the handoff to Hermes. Dictation inserts recognized text into the draft via `input.replace`. Voice is a dedicated queue path, not a draft; each mode's capability is checked independently against the current recipient.
- `reading.rs` owns the assistant reading preferences view; `tool_rail.rs` and `fullscreen.rs` own their surfaces.
- `mod.rs` holds module declarations and crate-local re-exports only. Export an item only for a real consumer outside `chat/`.

## Boundaries

- The page calls Corv dispatch directly for list, load, save, rename and remove. The bridge owns live turn, decision and inspector controls and stream state.
- The inspector is read-only. Never send into a child session; the composer reserves, admits, starts and disposes through the bridge.
- Yach sends no child cancel to inspectors. Disposal is the only child lifecycle operation from the parent.
- Fixed dashboard tickets are fixture values. Chat must not require fixed messages or fake transcripts.
- Mark an allowance occurrence shown only from the host call that actually renders it (`set_workspace_shown`). Retained chat entities that are off screen stay unshown. Rules: [Reports concept](../../../../docs/engineering/concepts/reports.md).
- The build rail (`builds_rail.rs`) runs on the current running stage only. The rail's run list, run and read calls are privileged Ticket operations. The build catalog read is the public Workshop `listProjectBuilds`. Run output and live logs come from the Hermes build feed (`store.build_run`), not from a watcher in this folder. Do not add a local watcher or log reader.
- **Remote builds.** Each run has retained stdout/stderr at `<data_dir>/remote-build-output/<run_id>` read by recorded destination. Target inventory is source-relative through the Hermes Machine query. Logs are unavailable, empty or incomplete; output_complete is about logs, not capture omissions. No Git, checkpoint, harness or artifact integration. See [Build Management](../../../../docs/engineering/architecture/build-management.md).
- Plugin contributions come from `PluginService` projections, never from transcript metadata. Capture runs only on fresh submissions; a captured or failed submission never enters the queue. Palette plugin commands come only from the focused chat; multi-chat ticket canvases get none. See [Chat harness plugins](../../../../docs/engineering/architecture/chat-plugins.md).
- Launch-limitation disclosure is presentation only. Render Corv's persisted facts as one icon; add no permission policy, fallback or enforcement.

## Tabs, close and remove

- Tab state persists through the chat provider settings owner. Do not write tab or session-agent fields directly from a view.
- Switching conversations reuses retained history, composers and option controls. Keep in-flight loads owned by their session when hidden; navigation alone must not reconnect or replay agent restoration. Invalidate restore evidence on a real connection change or explicit retry.
- **Close tab** hides the tab and saves settings. It never cancels or deletes a session.
- **Remove** is destructive. Dispatch the typed Corv removal first. Dismiss local bridge state and clear per-session settings only after that succeeds. Show cleanup failures as visible errors.
- The application Sonya and Workshop researcher conversations are shown in Workshop only. Chat uses persisted session IDs, not names or agent labels, to exclude and protect them. Project conversations remain available in Chat.
- Ctrl+Tab and Ctrl+Shift+Tab act only in the Chat workspace with no overlay open. After switching, restore focus to the selected composer only when it is attached and writable.

## Agent memory and admission

- Save agent and effort memory only after the provider accepts the change. Skip saving during restore-defaults.
- Corv can return a conversation to the Team primary after open, so Yach replays its own saved agent before admitting sends. Keep the replay; do not reimplement Corv's precedence rule here (see [Chat session lifecycle](../../../../docs/engineering/architecture/chat-session-lifecycle.md)).
- A restored conversation holds its composer until its saved agent is applied. Sends are not admitted for an earlier connection generation.
- Restore failure shows a reconnect action in the input area. Do not send while restore is pending.

## Queue and cancel

- Hermes owns each session's authoritative queue (`PendingTurnQueue`). Chat keeps an in-memory projection for display and controls; add no second queue, direct send or drain here.
- Enter belongs to the composer: it submits, or chooses the open picker's item. Shift+Enter inserts a newline.
- A busy rejection defers and keeps content. A non-busy failure restores text only into an empty input or one that matches the previous restore.
- Claimed batches are immutable. Edit and delete apply only to unclaimed rows.
- **Send now** cancels the active turn, then dispatches only after the old generation shows a terminal stop reason. A cancel call that returns is not evidence of a stop, and a cancel error or timeout is never terminal evidence.
- **F9 accepted limitation:** inactive composers are not pruned and projection caches are not evicted.
- **Gap at 84690d0.** `composer.rs` routes Up and Down to `recall_history`, whose reader calls `TranscriptProjection::recall_history`, and `composer/queue.rs` calls `AcknowledgedUserTurn::with_raw_text`. `view_model.rs` defines neither at that revision. Desktop recall is not working there; do not document it as working or document manifest stripping from persisted turns.
- **Image identity.** Draft numbers start at one in each composer draft. `composer/attachments.rs` inserts `(image N)` only for pasted images. Hermes remaps draft numbers to the final batch's attachment order and writes the manifest; Zeus must not.

## Mention picker: recipients and references

- Two lanes. **Recipient** rows come from `store.messageable_recipients(session)` and are the only rows addressed to sessions. **Reference** rows are workspace files (`list_chat_workspace_files`) and workbooks (`workbook_candidates`); they name content, never a session.
- Recipient rows are advisory. The `queueSessionMessage` call re-verifies each recipient at send time. No check there covers file or workbook rows.
- Recipient rows refresh on the store's session notification; keystrokes make no bus call. File and workbook lists load once per opened `@` anchor on a spawned task. The load fence (`load_is_current`) applies a result only when session, generation and anchor still match.
- The desktop picker searches the entire confined file listing, then limits rendered suggestions to the best matches.
- The picker never sends. The composer consumes the textarea's Enter action before it reaches the submit handler; raw key-down covers Enter when no action handled it. Both captures use one insertion path and stop propagation when they choose a mention.
- Click inserts only. Both paths reach one insertion funnel, `insert_mention`, which replaces the `@` token in place.
- Insert exact text only. Recipients: `@{label} [ticketId={id}]` or `@Sonya [destination=ProjectSonya]`. References: `file_reference_token` (`[path=…]`) and `workbook_reference_token` (`[workbookId=…]`), escaping `\` and `]`. No session id goes into the draft.

## Footer

Left: Agent, Model. Subagents have no footer control; they open from their reply or tool call into the shared side panel. Right: dispatch or retry status, Attach, Command, Respond, Send, and Cancel while busy. Do not place Command on the left.

Stage tasks open from the Tasks action after Approve in the supplemental rail (`tasks_rail.rs`); the composer has no Tasks control.

## Provider and session guards

- Provider inventory refreshes before start. `provider_action_generation` guards stale in-flight launches and is distinct from `providers_generation`.
- Options load only after the session reaches `is_ready()`. Discard replies whose session or generation no longer matches.
- **F22 accepted limitation:** incoming `ConfigOptions` metadata is not reconciled into the session header, and there is no per-turn polling.
- Reconnect advances `connection_generation` only for terminal or failed-start sessions. Active sessions and disposed inspector identities are not revived.
- Reload the session list on an explicit ready broadcast at a new generation, not on `phase == Ready` alone.

## Composer footer

- Below a composer width of 640px (`COMPACT_BELOW` in `composer.rs`), the Agent, Model, Attach and Command controls show only their icons, each with a tooltip; Send and Cancel keep their labels. The composer measures its own width and sends `ComposerEvent::Compact` to the page, which owns the Agent and Model menus.

## Saved responses

- Saved responses share the Command flyover with provider commands: commands first, then responses, one search and one selection. The flyover opens from the Command button or a leading `/`, and responses reload on each open. Enter on a response inserts its message; after a typed `/query` it replaces that text.
- The save star appears only on user turns. Save as response emits `TranscriptUiAction::SaveResponse` and goes to the User domain's public `createSavedResponse` operation. Chat does not write the store directly.
- Keyboard choice goes through `choose_command`, and click calls `apply_response` directly; both reach one insertion funnel, `apply_response` in `composer/responses.rs`. It renders `{{ ticket.* }}` / `{{ project.* }}` through `hades` `response_template` before inserting into the draft. Do not add a second insertion path.
- Each composer's ticket and project context is per session: `page.rs` sets it through `set_response_context` when the composer is created and again in `refresh_composer_contexts` after `sync_ticket_links`. Never substitute another session's ticket. Context is read from the store.
- Expansion is local to the draft. Never write an expanded response back to the saved response; the flyover keeps listing the original.

## Debate rooms (desktop only)

- Start from **+** → Debate, or **Loop in** on a conversation, which preselects that session. Participants come from `store.debate_candidates` (durable sessions across projects, no project filter). A disconnected candidate is reconnected first; a concluded or busy one is refused on its row.
- Setup takes a question, one row per participant with its roles, an agreement rule and a disagreement rule (**Same** reuses the agreement). Defaults: 30-second mic, proposals and turns equal to the participant count.
- A participant already in an active room refuses setup with a message that does not name the participant. Setup returns to the participant step and keeps every selection.
- An origin that is concluded or not eligible appears as an origin row with its reason. It blocks Start until removed with ×. Other rows keep their selection.
- Reconnect reattaches the same discuss session id through Hermes `reconnect_debate_participant` and `reconnect_saved_session`. That path rejects only a known inactive ticket association; a missing ticket association does not exclude a durable Sonya or researcher session, and no standalone eligibility check is added here. Candidate and refusal rules still apply. A failed reconnect leaves the room uncreated.
- Rooms render from Hermes operator snapshots (`store.debate_rooms`, `store.debate_room`, `observe_debate_room`). Hermes resnapshots observed rooms and the list after each drained batch and once more at stream close, without reattaching. Coalesced events make one further pass. `UnknownRoom` stores an absent tombstone; a transient failure keeps the last good snapshot.
- The room view shows only shared ledger entries; participant sessions are never projected (`ledger_rows`). Operator comments post to the shared ledger from the room composer, and the view does not check the mic.
- Results are distinct: **Agreed** shows the answer, its backers (you or participant labels) and View proposal; **No consensus** shows its reason and whether you or the timeout ended it; **Cancelled**, **Failed** and **Unavailable** (ended with no recorded result) each have their own text. Terminal result cards have no timestamp footer; ledger rows do show timestamps.
- Vote, mic, mute and reorder are re-checked at the effect boundary (`dispatch`) and reorder is refused once ended.
- Archive needs an ended room with a result. Delete needs recorded provenance: the room was started here and its id is in the `supervised_debates` marker of chat provider settings, or Gate binding evidence (`evidence_stored`). `remove_debate_room` reads the room and Gate evidence again at confirmation.
- **Close tab** hides the room from tabs and navigation only; it does not end, archive or delete it. Reopen from **All conversations**. The selected room is restored after restart. **All conversations** lists sessions and debate rooms.
- Not implemented: timestamp footers on terminal results, and a Retry action for room reconnect.
## Related

- [Chat conversations guide](../../../../docs/engineering/guides/chat-conversations.md)
- [Chat session lifecycle](../../../../docs/engineering/architecture/chat-session-lifecycle.md)
- [Assistant reading preferences](../../../../docs/engineering/concepts/assistant-reading-preferences.md)
- [Bounded chat images](../../../../docs/engineering/concepts/bounded-chat-images.md)
- The Discuss bridge is in `pkg/hermes/src/discuss/`.

For cross-cutting repository knowledge, see `docs/engineering/`. This file stays the authority for local rules; engineering docs support it and must not override it.
