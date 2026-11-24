use corv::DiscussSessionId;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div, px,
};
use tokio::sync::watch;

use crate::application::shell::services::DomainServices;
use crate::chat::{ChatPage, ChatPageEvent};
use crate::labels::{first_touch as labels, session_names};
use crate::settings::store::AssistantReadingSettings;
use hermes::DiscussBridge;

use corv::SessionLaunchConfig;
use hades::project::{
    CanvasTab, EnsureMode, EnsureSonyaScopeSessionInput, GetProjectInput, ResolveCanvasScriptInput,
    ResolvedCanvasScript, ScriptSurface, SonyaScope, dispatch_ensure_sonya_scope_session, dispatch_get_project,
    dispatch_resolve_canvas_script,
};
use hades::ticket::{IsJustDoItStageInput, ListTicketsInput, ProjectId, dispatch_list_tickets};
use hades::user::{
    FinishFirstTouchInput, GetUserStateInput, UserError, dispatch_finish_first_touch, dispatch_get_user_state,
};
use hades::utils::error::YachError;

/// Verify persisted onboarding facts and the application conversation.
///
/// `Ok(None)` means onboarding is not ready or a superseded attempt was found; `Err` is a
/// failed read, preparation or persistence that the shell reports for retry.
pub(crate) async fn complete_first_touch(
    domains: &DomainServices,
    _inputs: &crate::chat::EmbeddedChatInputs,
) -> Result<Option<ProjectId>, YachError> {
    let state = dispatch_get_user_state(&domains.requests, GetUserStateInput {})
        .await?
        .state;
    let progress = &state.first_touch;
    if progress.finished
        || !progress.provider_connected
        || !state.identity_collected
        || state
            .display_name
            .as_ref()
            .is_none_or(|value| value.trim().is_empty())
        || state
            .avatar_letter
            .as_ref()
            .is_none_or(|value| value.trim().is_empty() || value.chars().count() != 1)
    {
        return Ok(None);
    }
    let (Some(project_id), Some(provider), Some(welcome)) = (
        progress.project_id.clone(),
        progress.selected_provider.as_deref(),
        progress.welcome_session_id,
    ) else {
        return Ok(None);
    };
    dispatch_get_project(
        &domains.requests,
        GetProjectInput {
            project_id: project_id.0.clone(),
        },
    )
    .await?;
    // Only the ticket tabs are required; project tabs and flyover bodies are optional in the
    // canvas-builder skill and show the no-layout state until written.
    for tab in [CanvasTab::Context] {
        let output = dispatch_resolve_canvas_script(
            &domains.requests,
            ResolveCanvasScriptInput {
                project_id: None,
                tab,
                surface: ScriptSurface::Page,
                width: 800.0,
            },
        )
        .await?;
        if !matches!(output.result, ResolvedCanvasScript::Script { ref source, .. } if !source.trim().is_empty()) {
            return Ok(None);
        }
    }
    let tickets = dispatch_list_tickets(
        &domains.requests,
        ListTicketsInput {
            project_id: Some(project_id.0.clone()),
        },
    )
    .await?
    .tickets;
    let mut marked = false;
    for ticket in tickets {
        if ticket.project_id == project_id
            && domains
                .ticket
                .is_just_do_it_stage(IsJustDoItStageInput {
                    ticket_id: ticket.id,
                    stage_number: 1,
                })
                .await?
                .marked
        {
            marked = true;
            break;
        }
    }
    if !marked {
        return Ok(None);
    }
    let session = dispatch_ensure_sonya_scope_session(
        &domains.requests,
        EnsureSonyaScopeSessionInput {
            scope: SonyaScope::Application,
            mode: EnsureMode::Launch,
            provider: provider.to_owned(),
            tooling: SessionLaunchConfig::default(),
        },
    )
    .await?
    .session_id;
    if session != welcome {
        return Ok(None);
    }
    match dispatch_finish_first_touch(
        &domains.requests,
        FinishFirstTouchInput {
            provider: provider.to_owned(),
            welcome_session_id: welcome,
            project_id: project_id.clone(),
        },
    )
    .await
    {
        Ok(_) => Ok(Some(project_id)),
        // A superseded provider or welcome attempt is not a failure; the next check reads current state.
        Err(UserError::FirstTouchStale) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Retains the ordinary chat for the recorded first-touch session.
pub(crate) struct WelcomeScreen {
    chat: Entity<ChatPage>,
    _chat_events: Subscription,
}

impl EventEmitter<ChatPageEvent> for WelcomeScreen {}

impl WelcomeScreen {
    /// Bind a prepared session; the host remains responsible for durable recording.
    pub(crate) fn new(
        id: DiscussSessionId,
        bridge: DiscussBridge,
        domains: &DomainServices,
        reading: watch::Receiver<AssistantReadingSettings>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let chat = cx.new(|cx| {
            let mut chat = ChatPage::new_embedded(bridge, domains, reading, id, false, window, cx);
            chat.open_with(labels::WELCOME_OPENING);
            chat.fix_title(session_names::agent(session_names::SONYA, &[session_names::WELCOME]));
            chat
        });
        let chat_events = cx.subscribe(&chat, |_, _, event: &ChatPageEvent, cx| cx.emit(event.clone()));
        Self {
            chat,
            _chat_events: chat_events,
        }
    }
}

impl Render for WelcomeScreen {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .p(px(crate::components::layout::PAGE_GUTTER))
            .child(self.chat.clone())
    }
}
