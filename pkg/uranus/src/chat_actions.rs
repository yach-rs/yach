//! The Chat screen's taps: opening and closing a conversation, sending, the queue, saved
//! responses, earlier turns and staged images.

use std::future::Future;
use std::sync::Arc;

use corv::DiscussSessionId;
use hades::ticket::TicketId;
use hermes::{Call, ChatMark, PipeClient, Scope};
use slint::{ComponentHandle, Weak};

use crate::MobileApp;
use crate::chat::OpenChat;
use crate::common::{HostReason, HostStatus};
use crate::shell::{
    Interaction, PENDING_STAGE_CHAT, PickFailed, PickedImage, SCREENS, call_status, chat, host_call, host_store,
    outcome, reshow, with_chat,
};
use crate::store;

/// The most images one draft stages.
const MAX_STAGED: usize = 8;

impl Interaction {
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
        SCREENS.with(|screens| {
            let open = &mut screens.borrow_mut().chat.open;
            if open.as_ref().is_none_or(|open| open.session != session) {
                *open = Some(OpenChat::new(session, project.to_owned(), ticket, stage));
            }
        });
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

    /// Saves one finished agent reply under the name the user gave it.
    fn save_response(&self, app: &Weak<MobileApp>, id: &str, name: String) {
        let held = host_store();
        let saved = chat(|open| {
            let turn = open
                .turns(held.as_ref())
                .into_iter()
                .find(|turn| turn.id.key() == id && turn.saveable())?;
            let page = store::session_page(open.session, None).held(held.as_ref()?)?;
            let title = page
                .session
                .display_title
                .clone()
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| page.session.session_name.clone());
            Some((turn.response, title))
        })
        .flatten();
        let Some((message, title)) = saved.filter(|_| !name.trim().is_empty()) else {
            return;
        };
        self.act(app, false, |client, id| async move {
            let input = hades::user::CreateSavedResponseInput {
                response: hades::user::CreateResponse {
                    name,
                    message,
                    description: None,
                    source_session: Some(hades::user::ResponseSourceSession { id, title }),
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
    fn send(&self, app: &Weak<MobileApp>, text: String) {
        let Some(staged) = chat(|open| open.staged.clone()) else {
            return;
        };
        let (ids, images): (Vec<_>, Vec<_>) = staged.into_iter().unzip();
        let weak = app.clone();
        self.act(app, false, |client, session| async move {
            let working = matches!(client.chat_live(session).mark, Some(ChatMark::Working));
            let call = if working {
                Call::Enqueue {
                    session,
                    text,
                    attachments: images
                        .into_iter()
                        .map(hermes::WireAttachment::Image)
                        .collect(),
                    restored_count: None,
                }
            } else {
                Call::SendUserTurn { session, text, images }
            };
            let result = client.request(call).await.map(|_| ());
            if result.is_ok() {
                let _ = weak.upgrade_in_event_loop(move |app| {
                    with_chat(&app, |open| {
                        if open.session == session {
                            open.staged.retain(|(id, _)| !ids.contains(id));
                        }
                    });
                });
            }
            call_status(result)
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
                with_chat(&app, |open| open.staged.retain(|(staged, _)| staged != id.as_str()));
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
                                open.staged
                                    .push((uuid::Uuid::new_v4().to_string(), picked.image));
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
