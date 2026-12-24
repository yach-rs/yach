//! What the ticket page and its sidebar draw. Work is one stack for the shown stage: its heading with the ranked
//! actions, then Tasks, Reviews, on the sidebar the ticket's Workbook, and Where it runs. Context, on the page only,
//! is the workbook's list and the open document.

use crate::application::theme::mono_text;
use crate::components::marks::{MarkState, entry_mark_state};
use crate::labels::{canvas as canvas_labels, project_view as project_labels};
use gpui::{ClipboardItem, relative};
use gpui_kit::component::{Icon, IconName};
use hades::ticket::{EntryStatus, StageLandingState, TicketEntry, TicketStageDetail};
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, button::ButtonVariants as _,
};
use hades::project::canvas::{CanvasSelectionKind, CanvasSurface};
use hades::ticket::{LaunchFailure, MergeBackState, SequenceDefinition, TicketDetail, TicketError};

use super::{Tab, TicketPage, TicketPageEvent};
use crate::chat::ChatPageEvent;
use crate::commands::CommandContext;
use crate::components::file_viewer::{FileSource, HostsFileViewer, ViewerHost};
use crate::components::layout::{loading_line, section_header};
use crate::components::marks::MarkSize;
use crate::components::project_store::ProjectStore;
use crate::components::rail::{RailDetail, rail_section};
use crate::components::reviews_rail::ReviewsRail;
use crate::components::ticket_row::{RowAction, action_buttons, ranked_actions};
use crate::components::{Button, frame, machine_row};
use crate::labels::project_view::ticket_share as share_labels;
use crate::labels::ticket as labels;
use crate::labels::tickets_ui as ui_labels;
use crate::settings::store::{AssistantReadingSettings, Workspace, save_assistant_reading_settings};
use crate::ticket::commands::start_current_stage;
use crate::ticket::{commands as ticket_commands, review, strip};

#[derive(Clone, Copy)]
enum BranchPurpose {
    Takeoff,
    Rerun,
}

/// The command context every ticket action runs in.
fn command_context(detail: &TicketDetail) -> CommandContext {
    CommandContext::Ticket {
        ticket_id: detail.view.ticket.id.clone(),
        project_id: detail.view.ticket.project_id.clone(),
        gate_controls: Some(ticket_commands::gate_controls(detail)),
    }
}

impl TicketPage {
    fn choose_branch(&mut self, stage: u32, purpose: BranchPurpose, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let Some(ticket) = self.ticket() else { return };
        let task = ticket_commands::local_branches(self.domains.clone(), ticket.project_id);
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |page, window, cx| {
                let (branches, failed) = match result {
                    Ok(Ok(branches)) => (branches, false),
                    _ => (Vec::new(), true),
                };
                if failed {
                    page.setup_retry_error = Some((stage, labels::MB_BRANCH_FAILED.to_owned()));
                    cx.notify();
                }
                if failed && matches!(purpose, BranchPurpose::Takeoff) {
                    return;
                }
                if window.has_active_dialog(cx) {
                    return;
                }
                let weak = cx.weak_entity();
                window.open_dialog(cx, move |dialog, _, _| {
                    let mut list = div().flex().flex_col().gap_2();
                    if failed {
                        list = list.child(labels::MB_BRANCH_FAILED);
                    }
                    if !matches!(purpose, BranchPurpose::Takeoff) {
                        let weak = weak.clone();
                        list = list.child(
                            Button::new("branch-default")
                                .outline()
                                .label(labels::MB_DEFAULT)
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let _ = weak.update(cx, |page, cx| page.branch_chosen(stage, purpose, None, cx));
                                }),
                        );
                    }
                    for (index, branch) in branches.iter().enumerate() {
                        let weak = weak.clone();
                        let branch = branch.clone();
                        list = list.child(
                            Button::new(("branch-choice", index))
                                .outline()
                                .label(branch.clone())
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let _ = weak.update(cx, |page, cx| {
                                        page.branch_chosen(stage, purpose, Some(branch.clone()), cx)
                                    });
                                }),
                        );
                    }
                    dialog.title(labels::MB_CHOOSE_BRANCH).child(list)
                });
            });
        })
        .detach();
    }

    fn branch_chosen(&mut self, stage: u32, purpose: BranchPurpose, branch: Option<String>, cx: &mut Context<Self>) {
        let task = match purpose {
            BranchPurpose::Takeoff => {
                let Some(branch) = branch else { return };
                ticket_commands::set_takeoff_override(self.domains.clone(), self.ticket_id.clone(), stage, branch)
            }
            BranchPurpose::Rerun => {
                ticket_commands::rerun_merge_back(self.domains.clone(), self.ticket_id.clone(), stage, branch)
            }
        };
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                page.setup_retry_error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some((stage, error.to_string())),
                    Err(_) => Some((stage, labels::MB_ACTION_FAILED.to_owned())),
                };
                page.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn approve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.approving || window.has_active_dialog(cx) {
            return;
        }
        let Some(detail) = self.detail.clone() else { return };
        if !ticket_commands::approval_needs_destination(&detail.view, detail.view.ticket.current_stage) {
            self.submit_approval(&detail, None, cx);
            return;
        }
        self.approving = true;
        cx.notify();
        let task = ticket_commands::local_branches(self.domains.clone(), detail.view.ticket.project_id.clone());
        cx.spawn_in(window, async move |weak, cx| {
            let branches = task.await.unwrap_or(Err(()));
            let _ = weak.update_in(cx, |page, window, cx| {
                page.approving = false;
                cx.notify();
                let weak = cx.weak_entity();
                ticket_commands::choose_approval_destination(
                    branches,
                    move |destination, _, cx| {
                        let _ = weak.update(cx, |page, cx| page.submit_approval(&detail, destination, cx));
                    },
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    fn submit_approval(&mut self, detail: &TicketDetail, destination: Option<String>, cx: &mut Context<Self>) {
        if self.approving {
            return;
        }
        let stage = detail.view.ticket.current_stage;
        self.approving = true;
        self.setup_retry_error = None;
        cx.notify();
        let task = ticket_commands::approve_current_stage(self.domains.clone(), &detail.view, destination, None);
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                page.approving = false;
                page.setup_retry_error =
                    (!matches!(result, Ok(Ok(())))).then(|| (stage, labels::MB_ACTION_FAILED.to_owned()));
                page.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn resolve_return(&mut self, stage: u32, attempt: uuid::Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let page = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let page = page.clone();
            dialog.title(labels::MB_CONFIRM_MANUAL).child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(labels::merge_back_attempt(&attempt.to_string()))
                    .child(labels::MB_CONFIRM_MANUAL_DETAIL)
                    .child(
                        Button::new("merge-back-resolve-submit")
                            .outline()
                            .label(labels::MB_CONFIRM_MANUAL)
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                let _ = page.update(cx, |page, cx| {
                                    tracing::debug!(ticket_id = %page.ticket_id.0, stage_number = stage, attempt_id = %attempt, "Manual merge-back confirmation submitted");
                                    let task = ticket_commands::resolve_merge_back(
                                        page.domains.clone(),
                                        page.ticket_id.clone(),
                                        stage,
                                        attempt,
                                        String::new(),
                                    );
                                    cx.spawn(async move |weak, cx| {
                                        let result = task.await;
                                        tracing::debug!(attempt_id = %attempt, succeeded = matches!(&result, Ok(Ok(()))), "Manual merge-back confirmation replied to desktop");
                                        let _ = weak.update(cx, |page, cx| {
                                            page.setup_retry_error = match result {
                                                Ok(Ok(())) => None,
                                                Ok(Err(error)) => Some((stage, error.to_string())),
                                                Err(_) => Some((stage, labels::MB_ACTION_FAILED.to_owned())),
                                            };
                                            page.refresh(cx);
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                });
                            }),
                    ),
            )
        });
    }

    fn on_page(&self) -> bool {
        self.surface == CanvasSurface::Page
    }

    /// A section heading: the page's heading on its rule, or the sidebar's small label.
    fn section(&self, text: impl Into<SharedString>, cx: &mut Context<Self>) -> Div {
        if self.on_page() {
            section_header(text, cx)
        } else {
            rail_section(text, cx)
        }
    }

    fn tags_section(&self, detail: &TicketDetail, cx: &mut Context<Self>) -> Div {
        let tags = &detail.view.ticket.tags;
        let mut section = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.section(ui_labels::TAGS, cx));
        let page = self.on_page();
        let mut rows = div().flex().items_center().flex_wrap().gap_2();
        if tags.is_empty() {
            rows = rows.child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(ui_labels::TAGS_EMPTY),
            );
        }
        for (index, tag) in tags.iter().enumerate() {
            let value = tag.clone();
            let mut row = div()
                .flex()
                .items_center()
                .gap_2()
                .border_1()
                .border_color(cx.theme().border)
                .rounded(px(4.0))
                .px_2()
                .child(tag.clone());
            if !detail.archived {
                let remove = Button::new(("ticket-tag-remove", index)).ghost().small();
                let remove = if page {
                    remove
                        .icon(IconName::Close)
                        .tooltip(ui_labels::TAG_REMOVE)
                        .accessibility_label(ui_labels::TAG_REMOVE)
                } else {
                    remove.label(ui_labels::TAG_REMOVE)
                };
                row = row.child(
                    remove
                        .disabled(self.tag_pending)
                        .on_click(cx.listener(move |page, _, _, cx| page.change_tag(value.clone(), false, cx))),
                );
            }
            rows = rows.child(row);
        }
        if !detail.archived {
            if let Some((input, _)) = &self.tag_input {
                let input = input.clone();
                rows = rows.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .max_w(px(240.0))
                                .w_full()
                                .child(super::Input::new(&input).aria_label(ui_labels::TAG_ADD)),
                        )
                        .child(
                            Button::new("ticket-tag-submit")
                                .outline()
                                .small()
                                .label(ui_labels::TAG_ADD)
                                .disabled(self.tag_pending)
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    let tag = input.read(cx).value().to_string();
                                    page.change_tag(tag, true, cx);
                                })),
                        ),
                );
            } else if page {
                rows = rows.child(
                    Button::new("ticket-tag-open")
                        .ghost()
                        .small()
                        .label(ui_labels::TAG_INLINE)
                        .disabled(self.tag_pending)
                        .on_click(cx.listener(|page, _, window, cx| page.open_tag_input(window, cx))),
                );
            } else {
                section = section.child(rows);
                rows = div().child(
                    Button::new("ticket-tag-open")
                        .outline()
                        .small()
                        .label(ui_labels::TAG_ADD)
                        .disabled(self.tag_pending)
                        .on_click(cx.listener(|page, _, window, cx| page.open_tag_input(window, cx))),
                );
            }
        }
        section.child(rows).when(self.tag_error, |section| {
            section.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(ui_labels::TAG_FAILED),
            )
        })
    }

    /// The page's one bar: identity and title; Work and Context; Continue in and Share.
    fn page_bar(
        &mut self,
        detail: &TicketDetail,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let identity =
            ProjectStore::global(cx).and_then(|store| store.read(cx).identity(&detail.view.ticket.project_id.0));
        let title = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_3()
            .child(self.title_heading(window, cx));
        let mut tabs = frame::tab_group(cx);
        for (index, (tab, id, label, icon)) in [
            (
                Tab::About,
                "ticket-tab-about",
                project_labels::ABOUT,
                frame::TabIcon::Now,
            ),
            (
                Tab::Flows,
                "ticket-tab-changes",
                ui_labels::CHANGES,
                frame::TabIcon::Changes,
            ),
            (
                Tab::Files,
                "ticket-tab-files",
                ui_labels::FILES_TAB,
                frame::TabIcon::Files,
            ),
            (
                Tab::Context,
                "ticket-tab-context",
                ui_labels::CONTEXT,
                frame::TabIcon::Context,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let focused = self.tab_focus[index].is_focused(window);
            tabs = tabs.child(
                frame::tab_segment(id, label, icon, true, self.tab == tab, index == 0, cx)
                    .track_focus(&self.tab_focus[index])
                    .when(focused, |item| item.border_1().border_color(cx.theme().primary))
                    .on_key_down(cx.listener(move |page, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            page.open_tab(tab, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.open_tab(tab, cx);
                        cx.notify();
                    })),
            );
        }
        let context = command_context(detail);
        let available = crate::commands::registered_command(ticket_commands::SHARE_ID)
            .is_some_and(|command| command.available(Workspace::Ticket, &context));
        let share = Button::new("ticket-share-open")
            .label(share_labels::OPEN)
            .outline()
            .small()
            .disabled(!available)
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(TicketPageEvent::ExecuteCommand(
                    ticket_commands::SHARE_ID,
                    context.clone(),
                ));
            }));
        let actions = div()
            .flex()
            .items_center()
            .gap_2()
            .when(self.interactive(), |actions| actions.child(self.continuation.clone()))
            .child(share);
        let toolbar = frame::toolbar(
            cx,
            identity,
            Some(title.into_any_element()),
            Some(tabs.into_any_element()),
            Some(actions.into_any_element()),
        );
        frame::toolbar_row(toolbar, cx)
    }

    /// The sidebar's line under its header: the project as a chip that opens it, and where the ticket stands.
    fn sidebar_line(&self, detail: &TicketDetail, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let project_id = detail.view.ticket.project_id.clone();
        let avatar = ProjectStore::global(cx)
            .and_then(|store| store.read(cx).identity(&project_id.0))
            .map(|identity| identity.read(cx).avatar(16.0, cx));
        let chip = div()
            .id("ticket-project")
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py(px(2.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .text_size(px(13.0))
            .children(avatar)
            .child(detail.view.project_name.clone())
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(TicketPageEvent::OpenProject(project_id.clone()))));
        let place = self.shown_stage().map(|number| {
            let status = strip::stage_status(detail, number).unwrap_or_default();
            ui_labels::stage_of(number, detail.view.ticket.entries.len(), status)
        });
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(chip)
            .children(place.map(|place| div().text_size(px(13.0)).text_color(muted).child(place)))
    }

    /// The stage line, its edges faded where more stages scroll out of sight.
    fn stage_map(&mut self, detail: &TicketDetail, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.stage_scroll_initial {
            self.stage_scroll_initial = false;
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let offset = self.stage_scroll.offset().x;
        let max = self.stage_scroll.max_offset().x;
        let (can_left, can_right) = (offset < px(0.0), -offset < max);
        let scroll = self.stage_scroll.clone();
        let fade = cx.theme().background.opacity(0.65);
        let edge = || div().absolute().top_0().bottom_0().w(px(8.0)).bg(fade);
        div()
            .relative()
            .w_full()
            .min_w_0()
            .on_scroll(cx.listener(|_, _, window, cx| cx.on_next_frame(window, |_, _, cx| cx.notify())))
            .child(strip::render(
                detail,
                self.selected.as_ref(),
                &scroll,
                // The stage line leads the Work tab, so the page draws it large; the sidebar keeps the row size.
                if self.on_page() {
                    MarkSize::Large
                } else {
                    MarkSize::Compact
                },
                cx,
            ))
            .children(can_left.then(|| edge().left_0()))
            .children(can_right.then(|| edge().right_0()))
    }

    /// Ranks the shown stage's actions as ticket rows do. The docked sidebar keeps Open ticket;
    /// the overlay opens the full ticket from its header instead.
    fn stage_actions(&self, detail: &TicketDetail, cx: &mut Context<Self>) -> Div {
        let flyover = !self.on_page();
        let ticket = &detail.view.ticket;
        let mut actions = ranked_actions(&detail.view);
        actions.retain(|action| *action != RowAction::Inspect && (self.docked || *action != RowAction::OpenTicket));
        if !detail.archived
            && self.setup_retry.is_none()
            && ticket
                .entries
                .iter()
                .any(|entry| Self::setup_retry_available(ticket, entry))
        {
            let at = actions
                .iter()
                .take_while(|action| **action == RowAction::ApproveSetup)
                .count();
            actions.insert(at, RowAction::RetrySetup);
        }
        let controls = ticket_commands::gate_controls(detail);
        // The shown stage's gate decisions join the same ranking: Approve where it applies, the rest in ⋯.
        let gate_here = self.shown_stage() == Some(controls.stage_number);
        if gate_here && controls.approve_enabled && !actions.contains(&RowAction::Approve) {
            let at = actions
                .iter()
                .take_while(|action| **action == RowAction::ApproveSetup)
                .count();
            actions.insert(at, RowAction::Approve);
        }
        let mut tail = Vec::new();
        if gate_here && controls.decline_enabled {
            tail.push(RowAction::VoteNo);
        }
        if gate_here && controls.override_enabled {
            tail.extend([RowAction::Override, RowAction::RequestByMessage]);
        }
        if controls.move_enabled {
            tail.push(RowAction::MoveTo);
        }
        let at = actions
            .iter()
            .position(|action| matches!(action, RowAction::Archive | RowAction::Cancel))
            .unwrap_or(actions.len());
        actions.splice(at..at, tail);
        if !flyover
            && self.interactive()
            && !detail.archived
            && let Some(facts) = detail.stages.as_ref().and_then(|stages| {
                stages
                    .iter()
                    .find(|facts| Some(facts.stage_number) == self.shown_stage())
            })
        {
            let failed = facts.merge_back_state == Some(MergeBackState::FailedPreserved);
            if failed {
                actions.insert(
                    0,
                    RowAction::RerunMergeBack {
                        stage: facts.stage_number,
                        destination_replaceable: facts.merge_back_destination_replaceable,
                    },
                );
            }
            if facts.stage_number == ticket.current_stage
                && facts.merge_back_fenced
                && let Some(attempt) = facts.merge_back_attempt_id
            {
                actions.insert(
                    0,
                    RowAction::ConfirmManualMergeBack {
                        stage: facts.stage_number,
                        attempt,
                    },
                );
            }
        }
        let continue_in = (flyover && self.interactive()).then(|| self.continuation.clone());
        let handler = cx.listener(|page, action: &RowAction, window, cx| page.run_action(action, window, cx));
        action_buttons(
            ElementId::from("ticket-stage-actions"),
            actions,
            continue_in,
            Rc::new(handler),
            self.approving,
        )
        .children(
            self.setup_retry
                .map(|_| loading_line(ui_labels::RETRYING_START, cx)),
        )
    }

    fn run_action(&mut self, action: &RowAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.clone() else {
            return;
        };
        let ticket = &detail.view.ticket;
        let context = command_context(&detail);
        let command = |id| TicketPageEvent::ExecuteCommand(id, context.clone());
        match action {
            RowAction::ConfirmManualMergeBack { stage, attempt } => self.resolve_return(*stage, *attempt, window, cx),
            RowAction::RerunMergeBack {
                stage,
                destination_replaceable,
            } => {
                if *destination_replaceable {
                    self.choose_branch(*stage, BranchPurpose::Rerun, window, cx);
                } else {
                    let number = *stage;
                    let task =
                        ticket_commands::rerun_merge_back(self.domains.clone(), self.ticket_id.clone(), number, None);
                    cx.spawn(async move |weak, cx| {
                        let result = task.await;
                        let _ = weak.update(cx, |page, cx| {
                            page.setup_retry_error = match result {
                                Ok(Ok(())) => None,
                                Ok(Err(error)) => Some((number, error.to_string())),
                                Err(_) => Some((number, labels::MB_ACTION_FAILED.to_owned())),
                            };
                            page.refresh(cx);
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
            RowAction::ApproveSetup => crate::project::workspace_setup::open(
                window,
                cx,
                self.domains.clone(),
                ticket.project_id.clone(),
                Some(ticket.id.clone()),
            ),
            RowAction::Approve => self.approve(window, cx),
            RowAction::GiveDirection => self.focus_review(cx),
            RowAction::Start => self.start(window, cx),
            RowAction::OpenTicket => cx.emit(TicketPageEvent::Chat(ChatPageEvent::OpenTicket(Box::new(
                ticket.clone(),
            )))),
            RowAction::OpenChat(session) => cx.emit(TicketPageEvent::OpenSession(*session)),
            RowAction::Reopen => cx.emit(command(ticket_commands::REOPEN_ID)),
            RowAction::Refresh => ticket_commands::refresh_ticket(&self.domains, ticket.id.clone()),
            RowAction::Archive => cx.emit(command(ticket_commands::ARCHIVE_ID)),
            RowAction::Cancel => cx.emit(command(ticket_commands::CANCEL_ID)),
            RowAction::RetrySetup => self.retry_setup(ticket.current_stage, window, cx),
            RowAction::MoveTo => cx.emit(command(ticket_commands::MOVE_TO_ID)),
            RowAction::VoteNo => cx.emit(command(ticket_commands::DECLINE_ID)),
            RowAction::Override => cx.emit(command(ticket_commands::OVERRIDE_ID)),
            RowAction::RequestByMessage => cx.emit(command("ticket.review.request_messaging")),
            RowAction::Inspect => {}
        }
    }

    /// Launches the current phase; a phase whose setup is still unapproved opens the approval instead.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ticket) = self.ticket() else { return };
        let task = start_current_stage(self.domains.clone(), ticket.id.clone());
        let domains = self.domains.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |page, window, cx| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(TicketError::SetupNotApproved)) => crate::project::workspace_setup::open(
                        window,
                        cx,
                        domains,
                        ticket.project_id.clone(),
                        Some(ticket.id.clone()),
                    ),
                    _ => {
                        page.setup_retry_error =
                            Some((ticket.current_stage, crate::labels::dashboard::START_FAILED.to_owned()));
                    }
                }
                page.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The shown stage's reviews: the same list Chat's Reviews rail draws, a review opening in place with a way
    /// back. Selecting another stage makes the list again for that stage.
    fn reviews_section(&mut self, stage: u32, cx: &mut Context<Self>) -> Div {
        let rail = match &self.reviews {
            Some((shown, rail, _)) if *shown == stage => rail.clone(),
            _ => {
                let (ticket, domains) = (self.ticket_id.clone(), self.domains.clone());
                let file_ticket = ticket.clone();
                let weak = cx.weak_entity();
                let task_host = weak.clone();
                let bridge = self.bridge.clone();
                let rail: Entity<ReviewsRail> = cx.new(|cx| {
                    review::reviews_rail(ticket, stage, domains, bridge, cx)
                        .without_heading()
                        .without_create()
                        .with_open_task(move |stage, task, cx| {
                            let _ = task_host.update(cx, |page, cx| page.open_linked_task(stage, task, cx));
                        })
                        .with_open_location(move |path, cx| {
                            let source = FileSource::phase(file_ticket.clone(), stage, &path);
                            let _ = weak.update(cx, |page, cx| page.open_file(source, cx));
                        })
                });
                let observed = cx.observe(&rail, |_, _, cx| cx.notify());
                self.reviews = Some((stage, rail.clone(), observed));
                rail
            }
        };
        let open = rail.read(cx).detail_title().is_some();
        let back = open.then(|| {
            let rail = rail.clone();
            Button::new("ticket-reviews-back")
                .ghost()
                .small()
                .label(ui_labels::BACK_TO_REVIEWS)
                .on_click(cx.listener(move |_, _, _, cx| rail.update(cx, |rail, cx| rail.back(cx))))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.section(crate::labels::reviews::REVIEWS, cx))
            .children(back.map(|back| div().flex().child(back)))
            .child(rail)
    }

    /// A selected gate's review under its own section: quorum rules, votes and review sessions as shared rows. Its
    /// decisions are the stage heading's actions.
    fn gate_decisions(&self, detail: &TicketDetail, cx: &mut Context<Self>) -> Option<Div> {
        let selection = self
            .selected
            .as_ref()
            .filter(|selection| selection.kind == CanvasSelectionKind::Gate)?;
        let entries = &detail.view.ticket.entries;
        let index = entries
            .iter()
            .position(|entry| entry.stage_number as usize == selection.stage_number)?;
        let gate = detail.view.gates.get(index).and_then(Option::as_ref)?;
        let review = review::render(gate, entries[index].stage_number, command_context(detail), cx)?;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.section(ui_labels::CHANGES_GATE, cx))
                .child(review),
        )
    }

    /// The measuring strip that tells the canvas how wide it may draw.
    fn measure(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.weak_entity();
        let measured = self.width;
        gpui::canvas(
            move |bounds, _, cx| {
                let width = f64::from(f32::from(bounds.size.width));
                if width == measured || width <= 0.0 {
                    return;
                }
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |page, cx| {
                        if page.width != width && width > 0.0 {
                            page.width = width;
                            page.sync_canvas(cx);
                        }
                    });
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h_0()
    }

    /// The Work stack for the shown stage.
    fn work_stack(&mut self, detail: &TicketDetail, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = self.on_page();
        let muted = cx.theme().muted_foreground;
        let actions = self.stage_actions(detail, cx);
        let heading = self.stage_heading(actions, cx);
        let ticket = &detail.view.ticket;
        let shown = self.shown_stage().and_then(|number| {
            ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number == number)
        });
        let stage = shown
            .filter(|entry| matches!(entry.definition, SequenceDefinition::Stage { .. }))
            .map(|entry| entry.stage_number);
        let setup_error = shown.and_then(|entry| {
            if !page || self.setup_retry == Some(entry.stage_number) {
                return None;
            }
            self.setup_retry_error
                .as_ref()
                .filter(|(stage, _)| *stage == entry.stage_number)
                .map(|(_, error)| error.clone())
                .or_else(|| {
                    Self::setup_retry_available(ticket, entry).then(|| {
                        if entry.launch_failure == Some(LaunchFailure::SetupFailed) {
                            ui_labels::SETUP_FAILED.to_owned()
                        } else {
                            ui_labels::START_FAILED.to_owned()
                        }
                    })
                })
        });
        let plain_session = shown.is_some_and(|entry| {
            matches!(&entry.definition, SequenceDefinition::Stage { stage } if matches!(&stage.child,
                hades::ticket::ChildSource::Interactive { config } if config.subject.is_none()))
        });
        let note = |text: &'static str| div().text_color(muted).child(text);
        let context_note = match (plain_session, self.linked_context) {
            (true, Some(true)) => Some(note(labels::CONTEXT_PLAIN_SESSION_LIMITATION)),
            (true, None) => Some(note(crate::labels::workshop::CONTEXT_DELIVERY_UNAVAILABLE)),
            _ => None,
        };
        let canvas = (page && !self.canvas_empty).then(|| {
            if self.capture_unavailable {
                div().child(ui_labels::CAPTURE_UNAVAILABLE)
            } else if self.width <= 0.0 {
                div().child(ui_labels::MEASURING)
            } else {
                div().child(self.canvas.clone())
            }
        });
        let decisions = (!page).then(|| self.gate_decisions(detail, cx)).flatten();
        let tags = (!page).then(|| self.tags_section(detail, cx));
        let merge_back = stage.filter(|_| !page).and_then(|number| {
            let facts = detail
                .stages
                .as_ref()?
                .iter()
                .find(|facts| facts.stage_number == number)?;
            self.merge_record(facts, cx)
        });
        let tasks = self.render_tasks(cx);
        let reviews = stage.map(|stage| self.reviews_section(stage, cx));
        let workbook = (!page).then(|| self.context_wall.clone());
        let placement = stage
            .filter(|_| !page)
            .map(|stage| self.sidebar_placement(detail, stage, cx));
        div()
            .id("ticket-canvas-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .when(!self.docked, |body| body.overflow_y_scroll())
            .relative()
            .flex()
            .flex_col()
            .gap(px(if page { 28.0 } else { 12.0 }))
            .child(self.measure(cx))
            .children(heading)
            .children(tags)
            .children(setup_error.map(|error| div().text_color(cx.theme().danger).child(error)))
            .children(decisions)
            .children(merge_back)
            .children(context_note)
            .children(tasks)
            .children(reviews)
            .children(canvas)
            .children(workbook)
            .children(placement)
    }

    fn merge_record(&self, facts: &TicketStageDetail, cx: &mut Context<Self>) -> Option<Div> {
        if facts.merge_back_state.is_none() && !facts.merge_back_fenced {
            return None;
        }
        let mut section = div()
            .flex()
            .flex_col()
            .gap_2()
            .when(!self.on_page(), |row| row.child(self.section(labels::MERGE_BACK, cx)));
        if self.on_page() {
            section = section.children(facts.merge_back_destination.clone().map(mono_text));
        }
        if let Some(state) = facts.merge_back_state {
            let text = match state {
                MergeBackState::Pending => labels::MB_PENDING,
                MergeBackState::Running => labels::MB_RUNNING,
                MergeBackState::FailedPreserved => labels::MB_FAILED,
                MergeBackState::Verified => labels::MB_VERIFIED,
                MergeBackState::Returned => labels::MB_RETURNED,
            };
            section = section.child(
                div()
                    .when(state == MergeBackState::Verified, |line| {
                        line.text_color(cx.theme().colors.success)
                    })
                    .child(text),
            );
        }
        if facts.merge_back_fenced {
            section = section.child(labels::MERGE_BACK_FENCED);
        }
        if let Some(attempt) = facts.merge_back_attempt_id {
            section = section.child(labels::merge_back_attempt(&attempt.to_string()));
        }
        if !self.on_page()
            && let Some(destination) = &facts.merge_back_destination
        {
            section = section.child(labels::merge_back_destination(destination));
        }
        if let Some(commit) = &facts.merge_back_returned_commit {
            section = section.child(labels::merge_back_returned(commit));
        }
        if let Some(reason) = &facts.merge_back_refusal_reason {
            section = section.child(div().text_color(cx.theme().danger).child(reason.clone()));
        }
        Some(if self.on_page() {
            fact(ui_labels::MERGED_BACK, section, cx)
        } else {
            section
        })
    }

    fn sidebar_placement(&self, detail: &TicketDetail, stage: u32, cx: &mut Context<Self>) -> Div {
        let takeoff = detail
            .view
            .placements
            .iter()
            .find(|placement| placement.stage_number == stage)
            .and_then(|placement| placement.takeoff.as_ref());
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.section(crate::labels::project_view::STAGE_PLACEMENT, cx))
            .child(machine_row::stage_placement(
                self.machine.as_ref(),
                &self.certification,
                detail,
                stage,
                cx,
            ))
            .children(takeoff.map(|takeoff| {
                div()
                    .flex()
                    .flex_col()
                    .children(takeoff.branch.as_deref().map(labels::mb_source))
                    .children(takeoff.commit.as_deref().map(labels::mb_commit))
            }))
    }
}

fn fact(label: &'static str, value: impl IntoElement, cx: &Context<TicketPage>) -> Div {
    div()
        .flex()
        .gap_2()
        .min_w_0()
        .child(
            div()
                .w(px(128.))
                .flex_shrink_0()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(value))
}

fn commit_row(id: &str, record: Option<bool>, cx: &Context<TicketPage>) -> Div {
    let copy = id.to_owned();
    let line = div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap_2()
        .child(mono_text(id.chars().take(8).collect::<String>()))
        .children(record.map(|available| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(if available {
                    canvas_labels::RECORD_AVAILABLE
                } else {
                    canvas_labels::RECORD_UNAVAILABLE
                })
        }))
        .child(
            Button::new(SharedString::from(id.to_owned()))
                .ghost()
                .small()
                .icon(IconName::Copy)
                .tooltip(ui_labels::COPY_COMMIT)
                .accessibility_label(ui_labels::COPY_COMMIT)
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
        );
    fact(ui_labels::COMMIT, line, cx)
}

impl TicketPage {
    /// Ticket-wide facts stay independent of the flow selected on Work.
    fn about(&self, detail: &TicketDetail, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let narrow = self.width < 850.;
        let ticket = &detail.view.ticket;
        let left = div()
            .flex()
            .flex_col()
            .gap(px(28.))
            .min_w_0()
            .when(!narrow, |column| column.w(relative(0.38)).flex_shrink_0())
            .children(
                ticket
                    .work_instruction
                    .as_ref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|text| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(self.section(ui_labels::INSTRUCTION, cx))
                            .child(text.clone())
                    }),
            )
            .child(self.tags_section(detail, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.section(ui_labels::DETAILS, cx))
                    .child(fact(ui_labels::PROJECT_PAGE, detail.view.project_name.clone(), cx)),
            );
        let mut record = div()
            .min_w_0()
            .flex()
            .flex_col()
            .when(!narrow, |column| column.flex_1())
            .child(self.section(ui_labels::RECORD, cx));
        let mut attributed = HashSet::new();
        for (index, entry) in ticket.entries.iter().enumerate() {
            let number = entry.stage_number;
            let stage = detail
                .stages
                .iter()
                .flatten()
                .find(|s| s.stage_number == number);
            let gate = detail.view.gates.get(index).and_then(Option::as_ref);
            let state = entry_mark_state(&entry.status, gate);
            let mut block = div()
                .id(("ticket-record", index))
                .flex()
                .flex_col()
                .gap_2()
                .py_3()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(self.record_heading(entry, state, cx))
                .child(self.placement_record(detail, entry, stage, cx));
            let landed = entry
                .landed_commit()
                .or_else(|| match stage?.landing.as_ref()? {
                    StageLandingState::Landed { work_commit, .. } => work_commit.as_deref(),
                    _ => None,
                });
            if let Some(id) = landed
                && let Some(commit) = detail.commits.iter().find(|c| c.id == id)
            {
                attributed.insert(id);
                block = block.child(commit_row(id, commit.has_record, cx));
            }
            if let Some(stage) = stage {
                block = block.children(self.merge_record(stage, cx));
            }
            if let Some(gate) = gate
                && let Some(review) = review::render(gate, number, command_context(detail), cx)
            {
                block = block.child(fact(ui_labels::CHANGES_GATE, review, cx));
            }
            record = record.child(block);
        }
        // Reduced records can retain commits without the stage that produced them.
        for commit in &detail.commits {
            if !attributed.contains(commit.id.as_str()) {
                record = record.child(commit_row(&commit.id, commit.has_record, cx));
            }
        }
        div()
            .id("ticket-about-scroll")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(self.measure(cx))
            .child(
                div()
                    .flex()
                    .when(narrow, |body| body.flex_col())
                    .gap(px(28.))
                    .child(left)
                    .child(record),
            )
    }

    fn record_heading(&self, entry: &TicketEntry, state: MarkState, cx: &Context<Self>) -> Div {
        let mark = match state {
            MarkState::Landed => div()
                .text_color(state.color(cx))
                .child(Icon::new(IconName::CircleCheck)),
            MarkState::Failed => div()
                .text_color(state.color(cx))
                .child(Icon::new(IconName::Close)),
            _ => state.mark(cx).size(px(8.)).rounded_full(),
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(mark)
            .child(mono_text(entry.definition.step_name(entry.stage_number)))
    }

    fn placement_record(
        &self,
        detail: &TicketDetail,
        entry: &TicketEntry,
        stage: Option<&TicketStageDetail>,
        cx: &mut Context<Self>,
    ) -> Div {
        let number = entry.stage_number;
        let mut rows = div().flex().flex_col().gap_1();
        if let Some(stage) = stage {
            let (machine, meta) = machine_row::placement_lines(
                self.machine.as_ref(),
                &self.certification,
                stage,
                ui_labels::local_machine,
                |key| self.domains.machine_name(key),
            );
            let line = div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(machine)
                .child(div().text_color(cx.theme().muted_foreground).child(meta));
            rows = rows.child(fact(ui_labels::RUNS_ON, line, cx));
        }
        if entry.definition.user_workspace() {
            return rows.child(fact(ui_labels::WORKSPACE, ui_labels::YOUR_FOLDER, cx));
        }
        if let Some(source) = detail
            .view
            .placements
            .iter()
            .find(|p| p.stage_number == number)
            .and_then(|p| p.takeoff.as_ref())
        {
            if let Some(branch) = &source.branch {
                rows = rows.child(fact(ui_labels::TOOK_OFF, mono_text(branch.clone()), cx));
            }
            if let Some(id) = &source.commit {
                rows = rows.child(fact(ui_labels::SOURCE_COMMIT, mono_text(id.clone()), cx));
            }
        }
        if self.interactive()
            && !detail.archived
            && detail.view.ticket.current_stage == number
            && entry.status == EntryStatus::Upcoming
            && matches!(entry.definition, SequenceDefinition::Stage { .. })
        {
            rows = rows.child(
                div().flex().child(
                    Button::new("takeoff-choose")
                        .outline()
                        .small()
                        .label(labels::MB_TAKEOFF)
                        .on_click(cx.listener(move |page, _, window, cx| {
                            page.choose_branch(number, BranchPurpose::Takeoff, window, cx)
                        })),
                ),
            );
            if let Some((_, error)) = self
                .setup_retry_error
                .as_ref()
                .filter(|(stage, _)| *stage == number)
            {
                rows = rows.child(div().text_color(cx.theme().danger).child(error.clone()));
            }
        }
        rows
    }
}

impl Render for TicketPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.on_page();
        let mut root = div()
            .w_full()
            .when(!self.docked, |root| root.h_full())
            .flex()
            .flex_col()
            .gap(px(if page { 28.0 } else { 16.0 }));
        let Some(detail) = self.detail.clone().filter(|_| !self.failed) else {
            if page {
                let toolbar = frame::toolbar(cx, None, None, None, None);
                root = root.child(frame::toolbar_row(toolbar, cx));
            }
            let state = if self.failed {
                ui_labels::LOAD_FAILED
            } else {
                ui_labels::LOADING
            };
            return root.child(state).into_any_element();
        };
        root = if page {
            root.child(self.page_bar(&detail, window, cx))
        } else {
            root.child(self.sidebar_line(&detail, cx))
        };
        root = root
            .children(self.share_panel.clone())
            .child(self.stage_map(&detail, window, cx));
        if page && self.tab == Tab::About {
            return root.child(self.about(&detail, cx)).into_any_element();
        }
        if page && self.tab == Tab::Files {
            return root
                .child(
                    div()
                        .id("ticket-files-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(self.files.clone()),
                )
                .into_any_element();
        }
        if page && self.tab == Tab::Context {
            let body = div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.context_wall.clone());
            return ViewerHost::overlay(self, root.child(body), window, cx).into_any_element();
        }
        let root = root.child(self.work_stack(&detail, cx));
        if page {
            ViewerHost::overlay(self, root, window, cx).into_any_element()
        } else {
            root.into_any_element()
        }
    }
}

impl HostsFileViewer for TicketPage {
    fn viewer_host(&mut self) -> &mut ViewerHost {
        &mut self.viewer
    }

    fn viewer_host_ref(&self) -> &ViewerHost {
        &self.viewer
    }

    fn saved_viewer_width(&self) -> f32 {
        self.reading.borrow().file_viewer_width
    }

    /// Persists the width into the same reading settings Chat keeps it in.
    fn save_viewer_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let settings = AssistantReadingSettings {
            file_viewer_width: width,
            ..self.reading.borrow().clone()
        };
        let requests = self.domains.requests.clone();
        self.domains
            .runtime
            .spawn(async move { save_assistant_reading_settings(&requests, &settings).await });
        cx.notify();
    }
}
