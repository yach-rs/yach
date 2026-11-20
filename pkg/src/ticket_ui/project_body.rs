use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div, prelude::*,
};
use gpui_kit::component::button::ButtonVariants as _;

use super::{ProjectTab, ProjectView, ProjectViewEvent, machine_row};
use crate::application_ui::{components::Button, labels::project_view as labels, labels::workshop as workshop_labels};
use crate::user::{UserState, WorkshopRoom};

impl ProjectView {
    pub(super) fn selected_body(&self, body: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        if self.records.is_some() {
            return self.records_body(cx);
        }
        match self.tab {
            ProjectTab::Flows => body,
            // Terrain is native, not a canvas: it never reads or renders a canvas body.
            ProjectTab::Terrain => {
                let room = WorkshopRoom::Terrain;
                let visible = self.user.as_ref().is_some_and(UserState::workshop_visible);
                let mut panel = div()
                    .id("project-refined-terrain")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.terrain_body(cx))
                    .child(self.sharing.clone());
                if visible {
                    panel = panel.child(
                        Button::new("open-refined-terrain")
                            .label(workshop_labels::OPEN_REFINED_TERRAIN)
                            .link()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ProjectViewEvent::OpenWorkshop { room: Some(room) })
                            })),
                    );
                } else {
                    panel = panel.child(workshop_labels::WORKSHOP_LOCKED);
                }
                panel.child(self.workshop_entry.clone()).into_any_element()
            }
            ProjectTab::Now | ProjectTab::River | ProjectTab::Context => {
                let index = match self.tab {
                    ProjectTab::Now => 0,
                    ProjectTab::River => 1,
                    _ => 2,
                };
                let mut panel = div()
                    .id("project-canvas-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.canvases[index].clone());
                if self.tab == ProjectTab::Context {
                    let room = WorkshopRoom::Context;
                    if self.user.as_ref().is_some_and(UserState::workshop_visible) {
                        panel = panel.child(
                            Button::new("open-refined-context")
                                .label(workshop_labels::OPEN_REFINED_CONTEXT)
                                .link()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(ProjectViewEvent::OpenWorkshop { room: Some(room) })
                                })),
                        );
                    } else {
                        panel = panel
                            .child(workshop_labels::WORKSHOP_LOCKED)
                            .child(self.refined_context.clone());
                    }
                    panel = panel.child(self.workshop_entry.clone());
                }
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
                let panel = div().flex_1().min_h_0();
                let panel = if let Some(chat) = &self.manage_chat {
                    panel.child(chat.clone())
                } else if self.manage_loading {
                    panel.child(labels::MANAGE_LOADING)
                } else if self.user_failed {
                    panel.child(labels::USER_LOAD_FAILED)
                } else if self.user.is_none() {
                    panel.child(labels::MANAGE_LOADING)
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
