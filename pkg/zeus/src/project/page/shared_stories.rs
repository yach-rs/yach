use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, Context, Div, IntoElement, ParentElement as _, Styled as _, div};
use gpui_kit::component::button::ButtonVariants as _;

use hades::project::{
    ListReceivedStoriesInput, OpenReceivedStoryInput, ProjectSharingState, ReadProjectSharingInput,
    ReceivedAttestation, ReceivedCacheState, ReceivedStory, dispatch_list_received_stories,
    dispatch_open_received_story, dispatch_read_project_sharing,
};
use hermes::Scope;
use {crate::application::theme, crate::components::Button, crate::labels::project_view as project_labels};

use {crate::project::page::ProjectView, crate::project::page::RecordsView};

#[derive(Default)]
pub(super) struct State {
    generation: u64,
    view: SharedStoriesView,
}

#[derive(Default)]
enum SharedStoriesView {
    #[default]
    Hidden,
    Loading,
    Failed,
    List(Vec<ReceivedStory>),
    Opening(Vec<ReceivedStory>),
    Unavailable(Vec<ReceivedStory>),
    Open {
        rows: Vec<ReceivedStory>,
        story: ReceivedStory,
    },
}

impl ProjectView {
    pub(crate) fn refresh_shared_stories_if_visible(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.shared_stories.view,
            SharedStoriesView::Loading | SharedStoriesView::List(_) | SharedStoriesView::Unavailable(_)
        ) {
            self.load_shared_stories(cx);
        }
    }

    pub(super) fn load_shared_stories(&mut self, cx: &mut Context<Self>) {
        self.shared_stories.generation = self.shared_stories.generation.wrapping_add(1);
        let generation = self.shared_stories.generation;
        self.shared_stories.view = SharedStoriesView::Loading;
        let store = self.domains.store.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            let sharing = store
                .query(Scope::Project, &project_id, "", |requests| {
                    let project_id = project_id.clone();
                    async move {
                        dispatch_read_project_sharing(&requests, ReadProjectSharingInput { project_id }).await
                    }
                })
                .await
                .map_err(|_| ())?;
            let ProjectSharingState::Enabled { .. } = sharing.state else {
                return Ok(None);
            };
            store
                .query(Scope::Project, &project_id, "", |requests| {
                    let project_id = project_id.clone();
                    async move {
                        dispatch_list_received_stories(&requests, ListReceivedStoriesInput { project_id }).await
                    }
                })
                .await
                .map(|output| Some(output.stories.clone()))
                .map_err(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.shared_stories.generation != generation {
                    return;
                }
                view.shared_stories.view = match result {
                    Ok(Ok(Some(stories))) => SharedStoriesView::List(stories),
                    Ok(Ok(None)) => SharedStoriesView::Hidden,
                    _ => SharedStoriesView::Failed,
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_shared_story(&mut self, story: ReceivedStory, cx: &mut Context<Self>) {
        let rows = match std::mem::take(&mut self.shared_stories.view) {
            SharedStoriesView::List(rows) | SharedStoriesView::Unavailable(rows) => rows,
            SharedStoriesView::Opening(rows) => rows,
            SharedStoriesView::Open { rows, .. } => rows,
            _ => Vec::new(),
        };
        self.shared_stories.generation = self.shared_stories.generation.wrapping_add(1);
        let generation = self.shared_stories.generation;
        self.shared_stories.view = SharedStoriesView::Opening(rows.clone());
        let requests = self.domains.requests.clone();
        let key = story.key;
        let execution_id = story.execution_id;
        let task = self.domains.runtime.spawn(async move {
            dispatch_open_received_story(&requests, OpenReceivedStoryInput { key, execution_id }).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.shared_stories.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(output)) => {
                        let mut rows = rows;
                        for row in &mut rows {
                            if row.key == story.key && row.execution_id == story.execution_id {
                                row.unseen = false;
                            }
                        }
                        let records = match &view.records {
                            Some(RecordsView::List(records)) => records.clone(),
                            _ => Vec::new(),
                        };
                        view.records = Some(RecordsView::Open(records, output.record.columns, None));
                        view.shared_stories.view = SharedStoriesView::Open { rows, story };
                    }
                    _ => view.shared_stories.view = SharedStoriesView::Unavailable(rows),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn back_to_shared_stories(&mut self) {
        if let SharedStoriesView::Open { rows, .. } = std::mem::take(&mut self.shared_stories.view) {
            self.shared_stories.view = SharedStoriesView::List(rows);
        }
    }

    pub(super) fn shared_stories_body(&self, cx: &mut Context<Self>) -> AnyElement {
        if matches!(&self.shared_stories.view, SharedStoriesView::Hidden) {
            return div().into_any_element();
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(theme::ticket_heading(project_labels::shared_stories::TITLE));
        match &self.shared_stories.view {
            SharedStoriesView::Hidden => {}
            SharedStoriesView::Loading => body = body.child(project_labels::shared_stories::LOADING),
            SharedStoriesView::Failed => body = body.child(project_labels::shared_stories::FAILED),
            SharedStoriesView::Opening(rows) => {
                body = body.child(project_labels::shared_stories::PENDING);
                body = Self::shared_story_rows(body, rows, cx);
            }
            SharedStoriesView::Unavailable(rows) => {
                body = body.child(project_labels::shared_stories::UNAVAILABLE);
                body = body.child(project_labels::shared_stories::REVOKED);
                body = Self::shared_story_rows(body, rows, cx);
            }
            SharedStoriesView::List(rows) => {
                if rows.is_empty() {
                    body = body.child(project_labels::shared_stories::EMPTY);
                }
                body = body.child(project_labels::shared_stories::REVOKED);
                body = Self::shared_story_rows(body, rows, cx);
            }
            SharedStoriesView::Open { story, .. } => {
                body = body
                    .child(project_labels::shared_stories::source(
                        &story.key.origin_owner_user.0,
                        &uuid::Uuid::from_bytes(story.key.source_project_id).to_string(),
                        &uuid::Uuid::from_bytes(story.key.source_ticket_id).to_string(),
                    ))
                    .child(project_labels::shared_stories::height(story.last_committed_height))
                    .child(Self::attestation_label(story.attestation));
            }
        }
        body.into_any_element()
    }

    fn shared_story_rows(mut body: Div, rows: &[ReceivedStory], cx: &mut Context<Self>) -> Div {
        for (index, story) in rows.iter().cloned().enumerate() {
            let cache = match story.cache_state {
                ReceivedCacheState::Pending => project_labels::shared_stories::PENDING,
                ReceivedCacheState::Ready => project_labels::shared_stories::READY,
                ReceivedCacheState::Unavailable => project_labels::shared_stories::UNAVAILABLE,
            };
            let attestation = Self::attestation_label(story.attestation);
            let source = project_labels::shared_stories::source(
                &story.key.origin_owner_user.0,
                &uuid::Uuid::from_bytes(story.key.source_project_id).to_string(),
                &uuid::Uuid::from_bytes(story.key.source_ticket_id).to_string(),
            );
            let height = project_labels::shared_stories::height(story.last_committed_height);
            let selected_story = story.clone();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(story.unseen, |row| row.child(project_labels::shared_stories::NEW_STORY))
                    .child(
                        Button::new(("open-shared-story", index))
                            .label(project_labels::shared_stories::OPEN)
                            .ghost()
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.open_shared_story(selected_story.clone(), cx)),
                            ),
                    )
                    .child(source)
                    .child(project_labels::shared_stories::publication(
                        &uuid::Uuid::from_bytes(story.key.operation_id).to_string(),
                    ))
                    .child(project_labels::shared_stories::execution(
                        &story.execution_id.to_string(),
                        &story.flow_id.to_string(),
                    ))
                    .child(height)
                    .child(cache)
                    .child(attestation),
            );
        }
        body
    }

    fn attestation_label(attestation: ReceivedAttestation) -> &'static str {
        match attestation {
            ReceivedAttestation::Unattested => project_labels::shared_stories::UNATTESTED,
            ReceivedAttestation::Reported { signature_valid: true } => project_labels::shared_stories::SIGNATURE_VALID,
            ReceivedAttestation::Reported { signature_valid: false } => {
                project_labels::shared_stories::SIGNATURE_INVALID
            }
        }
    }
}
