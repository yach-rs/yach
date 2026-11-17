use corv::DiscussSessionId;
use gpui::{AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px};
use tokio::sync::watch;

use crate::application_runtime::AssistantReadingSettings;
use crate::application_ui::labels::first_touch as labels;
use crate::application_ui::shell::services::DomainServices;
use crate::bridges::DiscussBridge;
use crate::chat_ui::ChatPage;

use crate::project::{
    CanvasTab, GetProjectInput, ProjectFlyoverSection, ResolveCanvasScriptInput, ResolvedCanvasScript, ScriptSurface,
    dispatch_get_project, dispatch_resolve_canvas_script, ensure_project_sonya_session,
};
use crate::ticket::{IsJustDoItStageInput, ListTicketsInput, ProjectId, dispatch_list_tickets};
use crate::user::{
    FinishFirstTouchInput, GetUserStateInput, UserError, dispatch_finish_first_touch, dispatch_get_user_state,
};
use crate::utils::error::YachError;
use corv::SessionLaunchConfig;

/// Verify persisted onboarding facts and prepare the independent project session.
///
/// `Ok(None)` means onboarding is not ready or a superseded attempt was found; `Err` is a
/// failed read, preparation or persistence that the shell reports for retry.
pub(super) async fn complete_first_touch(
    domains: &DomainServices,
    inputs: &super::services::EmbeddedChatInputs,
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
    for (surface, tabs) in [
        (
            ScriptSurface::Page,
            &[CanvasTab::Flows, CanvasTab::River, CanvasTab::Context][..],
        ),
        (
            ScriptSurface::ProjectPage,
            &[CanvasTab::Now, CanvasTab::River, CanvasTab::Context][..],
        ),
    ] {
        for &tab in tabs {
            let output = dispatch_resolve_canvas_script(
                &domains.requests,
                ResolveCanvasScriptInput {
                    project_id: None,
                    tab,
                    surface,
                    width: 800.0,
                },
            )
            .await?;
            if !matches!(output.result, ResolvedCanvasScript::Script { ref source, .. } if !source.trim().is_empty()) {
                return Ok(None);
            }
        }
    }
    for section in [
        ProjectFlyoverSection::Readiness,
        ProjectFlyoverSection::Changes,
        ProjectFlyoverSection::Actors,
        ProjectFlyoverSection::Tasks,
    ] {
        let output = dispatch_resolve_canvas_script(
            &domains.requests,
            ResolveCanvasScriptInput {
                project_id: None,
                tab: CanvasTab::Now,
                surface: ScriptSurface::ProjectFlyover { section },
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
    let session = ensure_project_sonya_session(
        &inputs.config_dir,
        &domains.requests,
        &project_id.0,
        provider,
        &SessionLaunchConfig::default(),
    )
    .await?;
    if session == welcome {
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
}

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
            chat
        });
        Self { chat }
    }
}

impl Render for WelcomeScreen {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p(px(48.0)).child(self.chat.clone())
    }
}
