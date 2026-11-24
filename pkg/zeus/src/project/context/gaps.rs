use gpui::{
    Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
    prelude::*,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _};
use hades::project::{
    DismissGapInput, GapEvidence, ListProjectGapsInput, ProjectGap, ProjectGaps, dispatch_list_project_gaps,
};

use crate::application::shell::services::DomainServices;
use crate::components::Button;
use crate::labels::context as labels;

pub(crate) enum GapsEvent {
    AskSonya(String),
}

enum GapsState {
    Ready(ProjectGaps),
    Unavailable,
}

pub(crate) struct Gaps {
    id: String,
    domains: DomainServices,
    gaps: Option<GapsState>,
    generation: u64,
    dismiss_failed: bool,
}

impl EventEmitter<GapsEvent> for Gaps {}

impl Gaps {
    pub(crate) fn new(id: String, domains: DomainServices) -> Self {
        Self {
            id,
            domains,
            gaps: None,
            generation: 0,
            dismiss_failed: false,
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.gaps = None;
        let id = self.id.clone();
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_list_project_gaps(&requests, ListProjectGapsInput { project_id: id }).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.gaps = Some(match result {
                    Ok(Ok(output)) => GapsState::Ready(output.gaps),
                    _ => GapsState::Unavailable,
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn dismiss(&mut self, gap: ProjectGap, cx: &mut Context<Self>) {
        let service = self.domains.project.clone();
        let input = DismissGapInput {
            project_id: self.id.clone(),
            kind: gap.kind,
            target: gap.target,
            fingerprint: gap.fingerprint,
        };
        let task = self
            .domains
            .runtime
            .spawn(async move { service.dismiss_gap(input).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.dismiss_failed = !matches!(result, Ok(Ok(_)));
                if !view.dismiss_failed {
                    view.refresh(cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn row(&self, gap: &ProjectGap, cx: &mut Context<Self>) -> impl IntoElement {
        let evidence = match &gap.evidence {
            GapEvidence::StaleReference {
                document,
                reference,
                document_change,
                reference_change,
            } => labels::stale_evidence(
                &document.to_string_lossy(),
                &reference.to_string_lossy(),
                document_change.timestamp,
                &document_change.commit_id,
                reference_change.timestamp,
                &reference_change.commit_id,
            ),
            GapEvidence::UnreferencedCode { path, .. } => path.to_string_lossy().into_owned(),
        };
        let ask = labels::ask_gap(&evidence);
        let item = gap.clone();
        let ask_id = gpui::ElementId::Name(["gap-ask-", &gap.fingerprint].concat().into());
        let dismiss_id = gpui::ElementId::Name(["gap-dismiss-", &gap.fingerprint].concat().into());
        div()
            .flex()
            .flex_col()
            .gap_1()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(evidence)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new(ask_id)
                            .label(labels::ASK_FIX)
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(GapsEvent::AskSonya(ask.clone())))),
                    )
                    .child(
                        Button::new(dismiss_id)
                            .label(labels::DISMISS)
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |view, _, _, cx| view.dismiss(item.clone(), cx))),
                    ),
            )
    }
}

impl Render for Gaps {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div().flex().flex_col().gap_2().child(
            Button::new("gaps-refresh")
                .label(labels::REFRESH)
                .outline()
                .small()
                .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
        );
        if self.dismiss_failed {
            content = content.child(labels::CONTEXT_FAILED);
        }
        match &self.gaps {
            None => content = content.child(labels::CONTEXT_LOADING),
            Some(GapsState::Unavailable) => content = content.child(labels::CONTEXT_FAILED),
            Some(GapsState::Ready(gaps)) => {
                content = content.child(labels::gap_counts(gaps.dismissed_count, gaps.missing_references));
                if gaps.files_truncated {
                    content = content.child(labels::GAP_FILES_TRUNCATED);
                }
                if gaps.history_truncated {
                    content = content.child(labels::GAP_HISTORY_TRUNCATED);
                }
                if gaps.docs_truncated {
                    content = content.child(labels::GAP_DOCS_TRUNCATED);
                }
                content = content.child(labels::STALE_REFERENCES);
                for gap in &gaps.stale_references {
                    content = content.child(self.row(gap, cx));
                }
                content = content.child(labels::UNREFERENCED_CODE);
                for gap in &gaps.unreferenced_code {
                    content = content.child(self.row(gap, cx));
                }
            }
        }
        div()
            .id("project-gaps")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(content)
    }
}
