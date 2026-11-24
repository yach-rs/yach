use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div, prelude::*, px,
};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _};

use crate::commands::CommandContext;
use crate::components::layout;
use hades::user::{UserState, WorkshopRoom};
use {crate::components::Button, crate::labels::project_view as labels, crate::labels::workshop as workshop_labels};
use {
    crate::components::machine_row, crate::project::page::ProjectTab, crate::project::page::ProjectView,
    crate::project::page::ProjectViewEvent,
};

impl ProjectView {
    /// A quiet text action that opens the matching refined Workshop view.
    fn refined_link(
        &self,
        id: &'static str,
        label: &'static str,
        room: WorkshopRoom,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.user.as_ref().is_some_and(UserState::workshop_visible) {
            return div()
                .text_size(px(12.0))
                .text_color(cx.theme().muted_foreground)
                .child(workshop_labels::WORKSHOP_LOCKED)
                .into_any_element();
        }
        div()
            .flex()
            .child(
                Button::new(id)
                    .label(label)
                    .ghost()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectViewEvent::OpenWorkshop {
                            room: Some(room),
                            schemas: false,
                        })
                    })),
            )
            .into_any_element()
    }

    pub(super) fn selected_body(&self, body: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        if self.records.is_some() {
            return self.records_body(cx);
        }
        let scroll = |id: &'static str| {
            div()
                .id(id)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(28.0))
        };
        match self.tab {
            // Tickets and tasks lead; Yach's change map follows beneath them.
            ProjectTab::Changes => scroll("project-changes-scroll")
                .child(body)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(layout::section_header(labels::CHANGE_MAP, cx))
                        .child(self.canvases[1].clone()),
                )
                .into_any_element(),
            // Machines is native, not a canvas: it never reads or renders a canvas body.
            ProjectTab::Machines => scroll("project-refined-terrain")
                .child(self.terrain_body(cx))
                .child(self.sharing.clone())
                .child(self.workshop_section(&[WorkshopRoom::Terrain], cx))
                .child(self.refined_link(
                    "open-refined-terrain",
                    workshop_labels::OPEN_REFINED_TERRAIN,
                    WorkshopRoom::Terrain,
                    cx,
                ))
                .into_any_element(),
            ProjectTab::Context => {
                if self.failed && self.project.is_none() {
                    return div().child(labels::FAILED).into_any_element();
                }
                let mut segments = div().flex().gap_2();
                for section in crate::project::context::Section::ALL {
                    segments = segments.child(
                        Button::new(section.id())
                            .label(section.label())
                            .outline()
                            .small()
                            .selected(self.context_section == section)
                            .on_click(cx.listener(move |view, _, _, cx| view.select_context_section(section, cx))),
                    );
                }
                let content = match self.context_section {
                    crate::project::context::Section::Overview => self.context_overview.clone().into_any_element(),
                    crate::project::context::Section::Docs => self.context_docs.clone().into_any_element(),
                    crate::project::context::Section::Planning => self.context_planning.clone().into_any_element(),
                    crate::project::context::Section::Bundles => self.context_bundles.clone().into_any_element(),
                    crate::project::context::Section::Gaps => self.context_gaps.clone().into_any_element(),
                    crate::project::context::Section::Instructions => {
                        self.context_instructions.clone().into_any_element()
                    }
                };
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .child(segments)
                    .child(content)
                    .into_any_element()
            }
            ProjectTab::Now => {
                let mut panel = scroll("project-canvas-scroll").child(self.canvases[0].clone());
                if let Some(rows) = &self.rows
                    && rows.len() == 1
                    && rows[0].location.is_some()
                    && let Some(control) = self.controls.get(&rows[0].view.ticket.id)
                {
                    panel = panel.child(control.clone());
                }
                panel.into_any_element()
            }
            ProjectTab::Manage => {
                // Manage is also where project values are edited: one quiet strip over Sonya's conversation.
                let project_id = self.project_id.clone();
                let records_id = self.project_id.clone();
                let values = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pb_3()
                    .mb_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::PROJECT_VALUES),
                    )
                    .child(
                        Button::new("manage-workspace-setup")
                            .label(labels::SETUP_COMMAND)
                            .outline()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ProjectViewEvent::ExecuteCommand(
                                    "yach.project.workspace-setup",
                                    CommandContext::Project(project_id.clone()),
                                ))
                            })),
                    )
                    .child(
                        Button::new("manage-execution-records")
                            .label(labels::RECORDS_COMMAND)
                            .outline()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ProjectViewEvent::ExecuteCommand(
                                    "yach.project.open-execution-records",
                                    CommandContext::Project(records_id.clone()),
                                ))
                            })),
                    );
                let panel = div().flex_1().min_h_0().flex().flex_col().child(values);
                let panel = if let Some(chat) = &self.manage_chat {
                    panel.child(div().flex_1().min_h_0().child(chat.clone()))
                } else if self.manage_loading {
                    panel.child(layout::loading_line(labels::MANAGE_LOADING, cx))
                } else if self.user_failed {
                    panel.child(labels::USER_LOAD_FAILED)
                } else if self.user.is_none() {
                    panel.child(layout::loading_line(labels::MANAGE_LOADING, cx))
                } else if self.manage_failed {
                    panel.child(
                        div()
                            .id("project-manage-recovery")
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_3()
                                    .child(labels::MANAGE_FAILED)
                                    .child(
                                        Button::new("retry-project-sonya")
                                            .label(labels::MANAGE_RETRY)
                                            .ghost()
                                            .on_click(cx.listener(|view, _, _, cx| {
                                                if let Some(provider) = view.manage_provider.clone() {
                                                    view.bind_manage_provider(provider, cx);
                                                }
                                            })),
                                    ),
                            )
                            .child(machine_row::repo_summary(self.repo.as_ref(), cx))
                            .child(
                                Button::new("manage-project-details")
                                    .label(if self.manage_details {
                                        labels::MANAGE_HIDE_DETAILS
                                    } else {
                                        labels::MANAGE_SHOW_DETAILS
                                    })
                                    .ghost()
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.manage_details = !view.manage_details;
                                        cx.notify();
                                    })),
                            )
                            .children(
                                self.manage_details
                                    .then(|| machine_row::repo_rows(self.repo.as_ref())),
                            ),
                    )
                } else {
                    panel.child(labels::MANAGE_PROVIDER_REQUIRED)
                };
                panel.into_any_element()
            }
        }
    }
}
