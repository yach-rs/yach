//! Explicit project mappings and the result of a paired profile import.

use std::path::PathBuf;

use aves::auth::MachineIssuerId;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, button::ButtonVariants as _};
use hades::project::{
    ImportPairedProfileInput, KnownTransferProject, ListPairedProjectsInput, ProfileImportOutcome,
    ProfileImportSummary, ProjectDecision, ProjectImportOutcome, ProjectMapping,
};
use hades::user::ClearPendingProfileImportInput;

use crate::application::shell::services::DomainServices;
use crate::application::theme::page_heading;
use crate::components::{Button, Input, InputState};
use crate::labels::returning_user as labels;

pub(crate) struct ImportComplete;

struct Row {
    project: KnownTransferProject,
    folder: Entity<InputState>,
    declined: bool,
}

enum Step {
    Loading,
    ReadFailed(String),
    Mapping,
    Importing,
    Summary(ProfileImportSummary),
    ImportFailed(String),
}

pub(crate) struct ImportScreen {
    domains: DomainServices,
    peer: MachineIssuerId,
    rows: Vec<Row>,
    step: Step,
    error: Option<String>,
    clearing: bool,
}

impl EventEmitter<ImportComplete> for ImportScreen {}

impl ImportScreen {
    pub(crate) fn new(
        domains: DomainServices,
        peer: MachineIssuerId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut screen = Self {
            domains,
            peer,
            rows: Vec::new(),
            step: Step::Loading,
            error: None,
            clearing: false,
        };
        screen.load(window, cx);
        screen
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step = Step::Loading;
        let service = self.domains.project.clone();
        let peer = self.peer.clone();
        let task = self.domains.runtime.spawn(async move {
            service
                .list_paired_projects(ListPairedProjectsInput { peer })
                .await
                .map_err(|e| e.to_string())
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |screen, window, cx| {
                screen.step = match result {
                    Ok(Ok(output)) => {
                        screen.rows = output
                            .projects
                            .into_iter()
                            .map(|project| Row {
                                project,
                                folder: cx.new(|cx| InputState::new(window, cx).placeholder(labels::FOLDER)),
                                declined: false,
                            })
                            .collect();
                        Step::Mapping
                    }
                    Ok(Err(error)) => Step::ReadFailed(error),
                    Err(error) => Step::ReadFailed(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let mut mappings = Vec::with_capacity(self.rows.len());
        for row in &self.rows {
            let folder = row.folder.read(cx).value().trim().to_owned();
            let decision = if row.declined {
                ProjectDecision::Decline
            } else if folder.is_empty() {
                self.error = Some(labels::NEED_FOLDERS.to_owned());
                cx.notify();
                return;
            } else {
                ProjectDecision::Map {
                    folder: PathBuf::from(folder),
                }
            };
            mappings.push(ProjectMapping {
                project_id: row.project.id.clone(),
                decision,
            });
        }
        self.error = None;
        self.step = Step::Importing;
        let service = self.domains.project.clone();
        let peer = self.peer.clone();
        let task = self.domains.runtime.spawn(async move {
            service
                .import_paired_profile(ImportPairedProfileInput { peer, mappings })
                .await
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |screen, cx| {
                screen.step = match result {
                    Ok(Ok(output)) => Step::Summary(output.summary),
                    Ok(Err(error)) => Step::ImportFailed(error),
                    Err(error) => Step::ImportFailed(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn continue_to_app(&mut self, cx: &mut Context<Self>) {
        if self.clearing {
            return;
        }
        self.clearing = true;
        self.error = None;
        let service = self.domains.user.clone();
        let task = self.domains.runtime.spawn(async move {
            service
                .clear_pending_profile_import(ClearPendingProfileImportInput {})
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |screen, cx| {
                screen.clearing = false;
                if matches!(result, Ok(Ok(_))) {
                    cx.emit(ImportComplete);
                } else {
                    screen.error = Some(labels::CLEAR_FAILED.to_owned());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for ImportScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div()
            .id("profile-import")
            .size_full()
            .p(px(crate::components::layout::PAGE_GUTTER))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .overflow_y_scroll()
            .child(page_heading(labels::IMPORT_TITLE));
        match &self.step {
            Step::Loading => content = content.child(labels::LOADING),
            Step::Importing => content = content.child(labels::IMPORTING),
            Step::ReadFailed(error) => {
                content = content
                    .child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(labels::PROJECTS_FAILED)
                            .child(error.clone()),
                    )
                    .child(
                        Button::new("import-read-retry")
                            .outline()
                            .label(labels::RETRY)
                            .on_click(cx.listener(|screen, _, window, cx| screen.load(window, cx))),
                    );
            }
            Step::Mapping => {
                content = content.child(labels::IMPORT_INSTRUCTIONS);
                if self.rows.is_empty() {
                    content = content.child(labels::NO_PROJECTS);
                }
                for (index, row) in self.rows.iter().enumerate() {
                    let declined = row.declined;
                    content = content.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(row.project.name.clone())
                            .child(Input::new(&row.folder).aria_label(labels::FOLDER))
                            .child(
                                Button::new(("import-decline", index))
                                    .outline()
                                    .label(if declined { labels::MAP } else { labels::DECLINE })
                                    .on_click(cx.listener(move |screen, _, _, cx| {
                                        screen.rows[index].declined = !screen.rows[index].declined;
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                content = content.child(
                    Button::new("import-run")
                        .primary()
                        .label(labels::IMPORT)
                        .on_click(cx.listener(|screen, _, _, cx| screen.import(cx))),
                );
            }
            Step::Summary(summary) => {
                content = content.child(page_heading(labels::SUMMARY));
                for entry in &summary.entries {
                    let kind = labels::kind(entry.kind);
                    let name = entry
                        .source_id
                        .as_ref()
                        .map_or_else(|| kind.to_owned(), |id| labels::item_name(kind, id));
                    let text = match &entry.outcome {
                        ProfileImportOutcome::Imported => labels::result(&name, labels::IMPORTED),
                        ProfileImportOutcome::ImportedWithNotes { notes } => {
                            for note in notes {
                                content = content.child(labels::item_name(&note.kind, &note.source_id));
                            }
                            labels::result(&name, labels::IMPORTED)
                        }
                        ProfileImportOutcome::AlreadyPresent => labels::result(&name, labels::ALREADY_PRESENT),
                        ProfileImportOutcome::Declined => labels::result(&name, labels::DECLINED),
                        ProfileImportOutcome::Failed { reason } => {
                            labels::result_reason(&name, labels::failure(*reason))
                        }
                    };
                    content = content.child(text);
                    if matches!(&entry.outcome, ProfileImportOutcome::ImportedWithNotes { .. }) {
                        content = content.child(labels::UNTOUCHED);
                    }
                }
                for project in &summary.projects {
                    let name = self
                        .rows
                        .iter()
                        .find(|row| row.project.id == project.project_id)
                        .map_or(project.project_id.as_str(), |row| row.project.name.as_str());
                    let text = match &project.outcome {
                        ProjectImportOutcome::Imported => labels::result(name, labels::IMPORTED),
                        ProjectImportOutcome::AlreadyPresent => labels::result(name, labels::ALREADY_PRESENT),
                        ProjectImportOutcome::Declined => labels::result(name, labels::DECLINED),
                        ProjectImportOutcome::Failed { reason } => labels::result_reason(name, reason),
                    };
                    content = content.child(text);
                    content = content.child(labels::ticket_results(
                        project.tickets.imported,
                        project.tickets.already_present,
                        project.tickets.rejected,
                    ));
                }
                if let Some(reason) = summary.projects_error {
                    content = content.child(labels::failure(reason));
                }
            }
            Step::ImportFailed(error) => {
                content = content
                    .child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(labels::IMPORT_FAILED)
                            .child(error.clone()),
                    )
                    .child(
                        Button::new("import-retry")
                            .outline()
                            .label(labels::RETRY)
                            .on_click(cx.listener(|screen, _, _, cx| screen.import(cx))),
                    );
            }
        }
        if let Some(error) = &self.error {
            content = content.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        if matches!(
            self.step,
            Step::Mapping | Step::ReadFailed(_) | Step::Summary(_) | Step::ImportFailed(_)
        ) {
            content = content.child(
                Button::new("import-continue")
                    .outline()
                    .label(labels::CONTINUE)
                    .disabled(self.clearing)
                    .on_click(cx.listener(|screen, _, _, cx| screen.continue_to_app(cx))),
            );
        }
        content
    }
}
