//! The Chat screen's taps: opening and closing a conversation, sending, the queue, saved
//! responses, earlier turns and staged images.

use std::future::Future;
use std::sync::Arc;

use corv::DiscussSessionId;
use hades::ticket::TicketId;
use hermes::{Call, CallSuccess, PipeClient, Scope};
use slint::{ComponentHandle, Weak};

use crate::MobileApp;
use crate::chat::{OpenChat, StagedImage};
use crate::common::{HostReason, HostStatus};
use crate::file::{File, FileContent, FileViewerRequest, SourceLine};
use crate::shell::{
    Interaction, PENDING_STAGE_CHAT, PickFailed, PickedImage, SCREENS, call_status, chat, host_call, host_store,
    outcome, reshow, with_chat,
};
use crate::store;

/// The most images one draft stages.
const MAX_STAGED: usize = 8;

fn show_chat_file(app: &MobileApp, file: &FileViewerRequest, line: i32) {
    let mut model = SCREENS.with(|screens| File::default().model(file, &screens.borrow().me.preferences.reading));
    model.target_line = line;
    app.set_chat_file_model(model);
}

impl Interaction {
    fn open_chat_link(&self, app: &MobileApp, link: String) {
        let (path, line) = link.split_once("#L").map_or((link.as_str(), 0), |(path, range)| {
            (path, range.split('-').next().and_then(|line| line.parse::<i32>().ok()).unwrap_or_default())
        });
        if path.is_empty() || path.contains([':', '\\', '?', '#']) || path.starts_with('/') {
            return;
        }
        let Some((session, project_id, ticket_id, stage)) =
            chat(|open| (open.session, open.project.clone(), open.ticket.clone(), open.stage))
        else {
            return;
        };
        let title = path.rsplit('/').next().unwrap_or(path).to_owned();
        let mut file = FileViewerRequest {
            document_id: link.clone(),
            title,
            subtitle: Some(path.to_owned()),
            git_provenance: false,
            status: HostStatus::Loading,
            content: None,
        };
        app.set_chat_file_link(link.clone().into());
        show_chat_file(app, &file, line);
        let Some(client) = self.client() else {
            file.status = HostStatus::Unavailable(HostReason::HostError);
            show_chat_file(app, &file, line);
            return;
        };
        let weak = app.as_weak();
        let path = path.to_owned();
        self.runtime.spawn(async move {
            let result = client.request(Call::ReadChatFile { project_id, ticket_id, stage, session, path }).await;
            file.status = match result {
                Ok(CallSuccess::ChatFile { content }) => {
                    file.content = Some(if file.title.ends_with(".md") {
                        FileContent::Markdown(content)
                    } else {
                        FileContent::Source {
                            lines: content.lines().zip(1..).map(|(text, number)| SourceLine {
                                text: text.to_owned(),
                                number,
                            }).collect(),
                        }
                    });
                    HostStatus::Populated
                }
                Ok(_) => HostStatus::ErrorWithRetry(HostReason::HostError),
                Err(error) => call_status(Err(error)),
            };
            let _ = weak.upgrade_in_event_loop(move |app| {
                if app.get_chat_file_link().as_str() == link && chat(|open| open.session) == Some(session) {
                    show_chat_file(&app, &file, line);
                }
            });
        });
    }

    /// Opens a conversation, or returns to the one already open, and follows it on the host.
    pub(crate) fn open_chat(&self, app: &MobileApp, project: &str, ticket: &str, chat: &str) {
        let Ok(session) = chat.parse::<DiscussSessionId>() else {
            return;
        };
        let ticket = (!ticket.is_empty()).then(|| TicketId(ticket.to_owned()));
        let stage = PENDING_STAGE_CHAT
            .with(|pending| pending.borrow_mut().take())
            .filter(|(pending_ticket, pending_session, _)| {
                Some(pending_ticket) == ticket.as_ref() && *pending_session == session
            })
            .map(|(.., stage)| stage);
        let changed = SCREENS.with(|screens| {
            let open = &mut screens.borrow_mut().chat.open;
            if open.as_ref().is_none_or(|open| open.session != session) {
                *open = Some(OpenChat::new(session, project.to_owned(), ticket, stage));
                return true;
            }
            false
        });
        if changed {
            app.set_chat_draft(Default::default());
        }
        self.run(|client| async move { client.follow_chat(session).await });
        self.refresh_chat(app.get_current_chat_tab());
        reshow(app);
    }

    /// Closes the open conversation and lets go of its feeds.
    pub(crate) fn close_chat(&self) {
        let open = SCREENS.with(|screens| screens.borrow_mut().chat.open.take());
        if open.is_some() {
            self.run(|client| async move { client.unfollow_chat().await });
        }
    }

    /// Runs one action on the open conversation and shows how it went: on the conversation,
    /// or on its tabs when `page`. What the action changed is asked for again afterwards.
    fn act<Fut>(&self, app: &Weak<MobileApp>, page: bool, action: impl FnOnce(PipeClient, DiscussSessionId) -> Fut)
    where
        Fut: Future<Output = HostStatus> + Send + 'static,
    {
        let (Some(app), Some(client)) = (app.upgrade(), self.client()) else {
            return;
        };
        let Some(session) = with_chat(&app, |open| {
            *outcome(open, page) = HostStatus::Loading;
            open.session
        }) else {
            return;
        };
        let (weak, this, action) = (app.as_weak(), self.clone(), action(client.clone(), session));
        self.runtime.spawn(async move {
            let status = action.await;
            if let Some(store) = client.store() {
                store.invalidate(Scope::Sessions, &session.to_string());
            }
            let _ = weak.upgrade_in_event_loop(move |app| {
                let ticket = with_chat(&app, |open| {
                    if open.session == session {
                        *outcome(open, page) = status;
                    }
                    open.ticket.clone().filter(|_| page)
                });
                if let (Some(Some(ticket)), Some(store)) = (ticket, host_store()) {
                    store.invalidate(Scope::Ticket, &ticket.0);
                }
                this.refresh_chat(app.get_current_chat_tab());
            });
        });
    }

    /// Sends one pipe call for the open conversation.
    pub(crate) fn call(&self, app: &Weak<MobileApp>, page: bool, call: impl FnOnce(DiscussSessionId) -> Option<Call>) {
        self.act(app, page, |client, session| {
            let call = call(session);
            async move {
                match call {
                    Some(call) => call_status(client.request(call).await.map(|_| ())),
                    None => HostStatus::Unavailable(HostReason::HostError),
                }
            }
        });
    }

    /// Calls one published Discuss operation for the open conversation.
    pub(crate) fn discuss<I: serde::Serialize + Send + 'static>(
        &self,
        app: &Weak<MobileApp>,
        operation: &'static str,
        input: impl FnOnce(DiscussSessionId) -> I,
    ) {
        self.act(app, false, |client, session| {
            let input = input(session);
            async move {
                let operations = corv::discuss_operation_descriptors_with_root_error();
                host_call(&client, operations, operation, input).await
            }
        });
    }

    pub(crate) fn bind_chat(&self, app: &MobileApp) {
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_open_link(move |link| {
            if let Some(app) = weak.upgrade() {
                this.open_chat_link(&app, link.to_string());
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_send(move |text| this.send(&weak, text.to_string()));
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_approve(move || {
            let target = host_store().and_then(|store| chat(|open| open.approval(&store)).flatten());
            this.call(&weak, false, |_| {
                target.map(|target| Call::ApproveStage {
                    ticket_id: target.ticket_id,
                    stage_number: target.stage_number,
                    run: target.run,
                    destination_override: None,
                    prepared_message_edit: None,
                })
            });
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_cancel_turn(move || this.call(&weak, false, |session| Some(Call::CancelTurn { session })));
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_queue_edit(move |id, text| {
            let (Ok(id), text) = (id.parse(), text.to_string()) else {
                return;
            };
            this.call(&weak, false, |session| Some(Call::EditQueuedTurn { session, id, text }));
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_queue_delete(move |id| {
            let Ok(id) = id.parse() else { return };
            this.call(&weak, false, |session| Some(Call::DeleteQueuedTurn { session, id }));
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_queue_send_now(move |id| {
            let Ok(id) = id.parse() else { return };
            this.call(&weak, false, |session| {
                Some(Call::SteerQueue {
                    session,
                    entry: Some(id),
                })
            });
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_queue_retry(move || this.call(&weak, false, |session| Some(Call::RetryQueue { session })));
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_reset(move || this.call(&weak, false, |session| Some(Call::ResetSession { session })));
        let weak = app.as_weak();
        app.on_chat_retry_action(move || {
            // A failed action is not replayed: its outcome is cleared and the user acts again.
            if let Some(app) = weak.upgrade() {
                with_chat(&app, |open| open.outcome = HostStatus::Idle);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_rename(move |title| {
            let display_title = title.to_string();
            this.discuss(&weak, "renameSession", |discuss_session_id| corv::RenameSessionInput {
                discuss_session_id,
                display_title,
            });
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_remove(move || {
            this.discuss(&weak, "removeSession", |discuss_session_id| corv::RemoveSessionInput {
                discuss_session_id,
            });
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_permission_answer(move |id, option| {
            let Ok(permission_request_id) = id.parse().map(corv::PermissionRequestId) else {
                return;
            };
            let option_id = option.to_string();
            this.call(&weak, false, |discuss_session_id| {
                let input = corv::AnswerPermissionInput {
                    discuss_session_id,
                    permission_request_id,
                    option: corv::DiscussPermissionOption::Select { option_id },
                };
                Some(Call::AnswerPermission(input.into()))
            });
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_save_response(move |id, name| this.save_response(&weak, id.as_str(), name.to_string()));
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_load_earlier(move |_| this.load_earlier(&weak));
    }

    /// Saves one user prompt under the name the user gave it.
    fn save_response(&self, app: &Weak<MobileApp>, id: &str, name: String) {
        let held = host_store();
        let saved = chat(|open| {
            let turn = open
                .turns(held.as_ref())
                .into_iter()
                .find(|turn| turn.id.key() == id)?;
            let source = held.as_ref().and_then(|store| {
                let sessions = store::sessions().held(store)?;
                let session = sessions
                    .sessions
                    .iter()
                    .find(|session| session.discuss_session_id == open.session)?;
                let title = session
                    .display_title
                    .as_ref()
                    .filter(|title| !title.is_empty())
                    .unwrap_or(&session.session_name);
                Some(hades::user::ResponseSourceSession {
                    id: open.session,
                    title: title.clone(),
                })
            });
            Some((turn.prompt_text()?, source))
        })
        .flatten();
        let Some((message, source_session)) = saved.filter(|_| !name.trim().is_empty()) else {
            return;
        };
        self.act(app, false, |client, _| async move {
            let input = hades::user::CreateSavedResponseInput {
                response: hades::user::CreateResponse {
                    name,
                    message,
                    description: None,
                    source_session,
                },
            };
            let operations = hades::user::user_operation_descriptors_with_root_error();
            host_call(&client, operations, "createSavedResponse", input).await
        });
    }

    /// Reads the saved page before the oldest turn shown and puts it in front.
    fn load_earlier(&self, app: &Weak<MobileApp>) {
        let held = host_store();
        let tapped = chat(|open| Some((open.session, open.earlier_cursor, open.before(held.as_ref()?)?))).flatten();
        let (Some((session, expected, cursor)), Some(store)) = (tapped, held) else {
            return;
        };
        let weak = app.clone();
        self.runtime.spawn(async move {
            let Ok(page) = store::session_page(session, Some(cursor)).ask(&store).await else {
                return;
            };
            let _ = weak.upgrade_in_event_loop(move |app| {
                with_chat(&app, |open| {
                    if open.session != session || open.earlier_cursor != expected {
                        return;
                    }
                    let shown: Vec<_> = open.earlier.iter().map(|turn| turn.position).collect();
                    let earlier = page
                        .turns
                        .iter()
                        .filter(|turn| !shown.contains(&turn.position))
                        .cloned();
                    open.earlier.splice(0..0, earlier);
                    open.earlier_cursor = Some(page.earlier);
                });
            });
        });
    }

    /// Sends the draft with its staged images, or queues it while the agent is working.
    /// Images stay staged unless the host accepted them.
    fn send(&self, app: &Weak<MobileApp>, draft: String) {
        let text = draft.trim_end_matches('\n').to_owned();
        let Some((ids, images)) = chat(|open| {
            (!open.sending).then(|| {
                open.staged
                    .iter()
                    .map(|item| (item.id.clone(), item.image.clone()))
                    .unzip::<_, _, Vec<_>, Vec<_>>()
            })
        })
        .flatten() else {
            return;
        };
        if text.trim().is_empty() && images.is_empty() {
            return;
        }
        let weak = app.clone();
        self.act(app, false, |client, session| {
            // The same draft resent after an unknown outcome keeps its identity, so the host queues it once.
            let submission = weak.upgrade().and_then(|app| {
                with_chat(&app, |open| {
                    open.sending = true;
                    match &open.submission {
                        Some((held_text, held_ids, id)) if *held_text == text && *held_ids == ids => *id,
                        _ => {
                            let id = uuid::Uuid::new_v4();
                            open.submission = Some((text.clone(), ids.clone(), id));
                            id
                        }
                    }
                })
            });
            async move {
                let call = Call::Enqueue {
                    session,
                    text,
                    attachments: images.into_iter().map(hermes::WireAttachment::Image).collect(),
                    restored_count: None,
                    submission,
                };
                let (accepted, status) = match client.request(call).await {
                    Ok(CallSuccess::Enqueued { enqueued: true }) => (true, call_status(Ok(()))),
                    Ok(_) => (false, HostStatus::Unavailable(HostReason::HostError)),
                    Err(error) => (false, call_status(Err(error))),
                };
                let _ = weak.upgrade_in_event_loop(move |app| {
                    with_chat(&app, |open| {
                        if open.session == session {
                            open.sending = false;
                            if accepted {
                                open.submission = None;
                                open.staged.retain(|item| !ids.contains(&item.id));
                                if app.get_chat_draft().as_str() == draft.as_str() {
                                    app.set_chat_draft(Default::default());
                                }
                            }
                        }
                    });
                });
                status
            }
        });
    }

    pub(crate) fn bind_attachments(
        &self,
        app: &MobileApp,
        pick_image: Arc<dyn Fn() -> Result<Option<PickedImage>, PickFailed> + Send + Sync>,
    ) {
        let weak = app.as_weak();
        app.on_chat_remove_attachment(move |id| {
            if let Some(app) = weak.upgrade() {
                with_chat(&app, |open| open.staged.retain(|item| item.id != id.as_str()));
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_attach(move || {
            let Some(session) = chat(|open| open.session) else {
                return;
            };
            let (weak, pick_image) = (weak.clone(), Arc::clone(&pick_image));
            this.runtime.spawn(async move {
                let picked = tokio::task::spawn_blocking(move || pick_image()).await;
                let _ = weak.upgrade_in_event_loop(move |app| {
                    with_chat(&app, |open| {
                        if open.session != session {
                            return;
                        }
                        match picked {
                            Ok(Ok(Some(picked))) if open.staged.len() < MAX_STAGED => {
                                open.staged.push(StagedImage {
                                    id: uuid::Uuid::new_v4().to_string(),
                                    name: picked.name,
                                    image: picked.image,
                                    thumbnail: picked.thumbnail.map(slint::Image::from_rgba8),
                                });
                            }
                            Ok(Ok(None)) => {}
                            _ => open.outcome = HostStatus::Unavailable(HostReason::HostError),
                        }
                    });
                });
            });
        });
    }
}
