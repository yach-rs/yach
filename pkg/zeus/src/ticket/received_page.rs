//! Read-only received work and its recipient-owned review.

use aves::coordination::DomainId;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div,
};
use hades::ticket::{CollaboratorArtifact, ProjectId};
use uuid::Uuid;

use super::files_view::FilesView;
use crate::application::shell::services::DomainServices;
use crate::components::{Destination, frame, nav_button, project_store::ProjectStore};
use crate::labels::files_review as labels;

pub(crate) enum ReceivedPageEvent {
    Back(ProjectId),
}

pub(crate) struct ReceivedPage {
    project_id: ProjectId,
    artifact: CollaboratorArtifact,
    files: Entity<FilesView>,
    _project_watch: Option<Subscription>,
}

impl EventEmitter<ReceivedPageEvent> for ReceivedPage {}

impl ReceivedPage {
    pub(crate) fn new(
        project_id: ProjectId,
        domain: DomainId,
        change_id: Uuid,
        artifact: CollaboratorArtifact,
        domains: DomainServices,
        cx: &mut Context<Self>,
    ) -> Self {
        let watch = ProjectStore::watch_project(&project_id.0, cx, |page: &mut Self, cx| {
            page.files.update(cx, |files, cx| files.changed(cx));
        });
        let files = cx.new(|cx| FilesView::received(project_id.0.clone(), domain, change_id, domains, cx));
        files.update(cx, |view, cx| view.set_shown(true, cx));
        Self {
            project_id,
            artifact,
            files,
            _project_watch: watch,
        }
    }
}

impl Render for ReceivedPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let project = self.project_id.clone();
        let navigation = frame::nav_group([nav_button(
            "received-back",
            Destination::Project,
            crate::labels::tickets_commands::BACK_TO_PROJECT,
        )
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(ReceivedPageEvent::Back(project.clone()))))]);
        let tabs = frame::tab_group(cx).child(frame::tab_segment(
            "received-files-tab",
            crate::labels::files_reading::FILES,
            frame::TabIcon::Files,
            true,
            true,
            true,
            cx,
        ));
        let actions = div()
            .flex()
            .items_center()
            .children(FilesView::submission_action(&self.files, cx));
        let toolbar = frame::toolbar_with_nav(
            cx,
            navigation,
            None,
            Some(div().child(self.artifact.title.clone()).into_any_element()),
            Some(tabs.into_any_element()),
            Some(actions.into_any_element()),
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(frame::toolbar_row(toolbar, cx))
            .child(crate::components::layout::hint(labels::RECEIVED_READ_ONLY, cx))
            .child(crate::components::layout::hint(labels::RECEIVED_LOCAL_ACCESS, cx))
            .child(crate::components::layout::hint(labels::RECEIVED_NOT_RETURNED, cx))
            .child(div().flex_1().min_h_0().child(self.files.clone()))
    }
}
