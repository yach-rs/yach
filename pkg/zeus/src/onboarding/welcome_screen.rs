use corv::DiscussSessionId;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div, px,
};
use gpui_kit::component::{Disableable as _, button::ButtonVariants as _};
use std::path::{Path, PathBuf};
use tokio::sync::watch;

use crate::application::shell::services::DomainServices;
use crate::chat::{ChatPage, ChatPageEvent};
use crate::components::{Button, project_store::ProjectStore};
use crate::labels::first_touch as labels;
use crate::settings::store::AssistantReadingSettings;
use hades::project::{CreateProjectInput, dispatch_create_project};
use hades::user::{
    ClearFirstTouchProjectFailureInput, RecordFirstTouchProjectFailureInput, RecordFirstTouchProjectInput,
    dispatch_record_first_touch_project,
};
use hermes::DiscussBridge;
use hermes::UserUnit;

use corv::SessionLaunchConfig;
use hades::project::{EnsureMode, EnsureSonyaScopeSessionInput, SonyaScope, dispatch_ensure_sonya_scope_session};
use hades::ticket::ProjectId;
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
    domains.store.project(&project_id.0).await?;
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
    _user_watch: Option<Subscription>,
    domains: DomainServices,
    retrying: bool,
    created_project: Option<(String, ProjectId)>,
}

impl EventEmitter<ChatPageEvent> for WelcomeScreen {}

impl WelcomeScreen {
    pub(crate) fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.chat
            .update(cx, |chat, cx| chat.set_workspace_shown(shown, cx));
    }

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
            let mut chat =
                ChatPage::new_embedded(bridge, domains, (reading, Default::default()), id, false, window, cx);
            chat.open_with(labels::WELCOME_OPENING);
            chat
        });
        let chat_events = cx.subscribe(&chat, |_, _, event: &ChatPageEvent, cx| cx.emit(event.clone()));
        Self {
            chat,
            _chat_events: chat_events,
            _user_watch: ProjectStore::watch_user(UserUnit::State, cx, |_: &mut Self, cx| cx.notify()),
            domains: domains.clone(),
            retrying: false,
            created_project: None,
        }
    }

    fn retry_project(&mut self, cx: &mut Context<Self>) {
        if self.retrying {
            return;
        }
        let Some(Ok(state)) = self.domains.store.user_state() else {
            return;
        };
        let Some(attempt) = state.first_touch.failed_project_attempt.clone() else {
            return;
        };
        let projects = self.domains.store.projects();
        let created = self.created_project.clone();
        self.retrying = true;
        let domains = self.domains.clone();
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            let result: Result<ProjectId, String> = async {
                if let Some((path, id)) = created.filter(|(path, _)| path == &attempt.path) {
                    let _ = path;
                    return Ok(id);
                }
                let projects = projects
                    .and_then(Result::ok)
                    .ok_or_else(|| labels::PROJECT_LIST_UNAVAILABLE.to_owned())?;
                let path = std::fs::canonicalize(&attempt.path).map_err(|error| error.to_string())?;
                let bindings: Vec<_> = projects
                    .iter()
                    .filter_map(|project| {
                        project
                            .local_binding
                            .as_ref()
                            .and_then(|binding| binding.root.as_ref())
                            .map(|root| {
                                (
                                    std::fs::canonicalize(root).unwrap_or_else(|_| root.clone()),
                                    ProjectId(project.id.clone()),
                                )
                            })
                    })
                    .collect();
                if let Some(id) = existing_project(&path, &bindings) {
                    return Ok(id);
                }
                dispatch_create_project(
                    &domains.requests,
                    CreateProjectInput {
                        root_path: attempt.path.clone(),
                    },
                )
                .await
                .map(|output| ProjectId(output.project.id))
                .map_err(|error| error.to_string())
            }
            .await;
            let created = result.as_ref().ok().cloned();
            let result = match result {
                Ok(project_id) => {
                    dispatch_record_first_touch_project(&domains.requests, RecordFirstTouchProjectInput { project_id })
                        .await
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                }
                Err(error) => Err(error),
            };
            match result {
                Ok(()) => {
                    let _ = domains
                        .user
                        .clear_first_touch_project_failure(ClearFirstTouchProjectFailureInput {})
                        .await;
                }
                Err(error) => {
                    let _ = domains
                        .user
                        .record_first_touch_project_failure(retry_failure(attempt.path.clone(), error))
                        .await;
                }
            }
            created.map(|id| (attempt.path, id))
        });
        cx.spawn(async move |screen, cx| {
            let created = task.await.ok().flatten();
            let _ = screen.update(cx, |screen, cx| {
                screen.created_project = created;
                screen.retrying = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn existing_project(path: &Path, bindings: &[(PathBuf, ProjectId)]) -> Option<ProjectId> {
    bindings
        .iter()
        .find(|(root, _)| root == path)
        .map(|(_, id)| id.clone())
}

fn retry_failure(path: String, error: String) -> RecordFirstTouchProjectFailureInput {
    RecordFirstTouchProjectFailureInput { path, error }
}

#[cfg(test)]
mod tests {
    use super::{existing_project, retry_failure};
    use hades::ticket::ProjectId;
    use std::path::{Path, PathBuf};

    #[test]
    fn retry_reuses_matching_root_and_creates_only_when_missing() {
        let bindings = vec![(PathBuf::from("/chosen"), ProjectId("existing".into()))];
        assert_eq!(
            existing_project(Path::new("/chosen"), &bindings),
            Some(ProjectId("existing".into()))
        );
        assert_eq!(existing_project(Path::new("/other"), &bindings), None);
    }

    #[test]
    fn retry_failure_keeps_path_and_replaces_error() {
        let update = retry_failure("/chosen".into(), "new failure".into());
        assert_eq!(update.path, "/chosen");
        assert_eq!(update.error, "new failure");
    }
}

impl Render for WelcomeScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failure = self
            .domains
            .store
            .user_state()
            .and_then(Result::ok)
            .and_then(|state| state.first_touch.failed_project_attempt.clone());
        div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(crate::components::layout::PAGE_GUTTER))
            .when_some(failure, |view, failure| {
                view.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(failure.error)
                        .child(
                            Button::new("first-touch-project-retry")
                                .text()
                                .label(crate::labels::shortcuts::RETRY)
                                .disabled(self.retrying)
                                .on_click(cx.listener(|this, _, _, cx| this.retry_project(cx))),
                        ),
                )
            })
            .child(self.chat.clone())
    }
}
