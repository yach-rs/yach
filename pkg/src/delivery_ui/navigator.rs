//! Dashboard-local, on-demand navigation over the fixed project inventory.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Selectable as _, button::ButtonVariants as _};

use crate::application_ui::{components, labels::dashboard as labels};

use super::fixtures::{FIXTURES, ProjectId, Ticket, TicketId};

const PANEL_WIDTH: f32 = 280.0;

/// Typed requests for the dashboard owner; neither event performs runtime work itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum NavigatorEvent {
    TicketSelected(TicketId),
    StartNewSessionRequested,
}

struct ProjectGroup {
    id: ProjectId,
    name: &'static str,
    tickets: Vec<Ticket>,
}

#[derive(Default)]
struct NavigatorState {
    is_open: bool,
    expanded_projects: Vec<(ProjectId, bool)>,
}

/// Retained project disclosure, presented only over the dashboard.
pub(super) struct ProjectNavigator {
    state: NavigatorState,
    selected_ticket: Rc<Cell<Option<TicketId>>>,
}

impl EventEmitter<NavigatorEvent> for ProjectNavigator {}

impl ProjectNavigator {
    pub(super) fn new(selected_ticket: Rc<Cell<Option<TicketId>>>) -> Self {
        Self {
            state: NavigatorState {
                is_open: false,
                expanded_projects: project_groups()
                    .into_iter()
                    .map(|group| (group.id, true))
                    .collect(),
            },
            selected_ticket,
        }
    }

    fn toggle_open(&mut self, cx: &mut Context<Self>) {
        toggle_open_state(&mut self.state);
        cx.notify();
    }

    fn toggle_project(&mut self, project_id: ProjectId, cx: &mut Context<Self>) {
        if toggle_project_state(&mut self.state, project_id) {
            cx.notify();
        }
    }

    fn choose_ticket(&mut self, ticket_id: TicketId, cx: &mut Context<Self>) {
        self.state.is_open = false;
        cx.notify();
        cx.emit(NavigatorEvent::TicketSelected(ticket_id));
    }

    fn project_is_expanded(&self, project_id: ProjectId) -> bool {
        self.state
            .expanded_projects
            .iter()
            .find(|(candidate, _)| *candidate == project_id)
            .is_some_and(|(_, expanded)| *expanded)
    }
}

impl Render for ProjectNavigator {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let trigger = components::Button::new("delivery-project-navigator-trigger")
            .ghost()
            .compact()
            .rounded(px(2.0))
            .shadow_none()
            .icon(IconName::Menu)
            .accessibility_label(labels::NAVIGATOR)
            .selected(self.state.is_open)
            .debug_selector(|| "delivery-project-navigator-trigger".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_open(cx)));

        let mut root = div()
            .id("delivery-project-navigator")
            .absolute()
            .top_0()
            .left_0()
            .child(div().absolute().top(px(16.0)).left(px(16.0)).child(trigger));

        if self.state.is_open {
            let bounds = window.bounds().size;
            root = root.child(project_panel(self, bounds.width, bounds.height, cx));
        }

        root
    }
}

fn project_panel(
    this: &ProjectNavigator,
    viewport_width: gpui::Pixels,
    viewport_height: gpui::Pixels,
    cx: &mut Context<ProjectNavigator>,
) -> impl IntoElement {
    let theme = cx.theme();
    let sidebar = theme.sidebar;
    let border = theme.border;
    let panel = div()
        .id("delivery-project-navigator-panel")
        .absolute()
        .top_0()
        .left_0()
        .h(viewport_height)
        .w(px(PANEL_WIDTH.min(viewport_width.as_f32() * 0.92)))
        .flex()
        .flex_col()
        .gap_3()
        .overflow_y_scroll()
        .p_4()
        .bg(sidebar)
        .border_r_1()
        .border_color(border)
        .debug_selector(|| "delivery-project-navigator-panel".to_owned())
        .child(project_panel_header(cx))
        .child(start_session_button(cx))
        .child(all_projects_row(cx));

    project_groups()
        .into_iter()
        .fold(panel, |panel, group| panel.child(project_section(this, group, cx)))
}

fn project_panel_header(cx: &mut Context<ProjectNavigator>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(div().text_lg().child(labels::NAVIGATOR))
        .child(
            components::Button::new("delivery-project-navigator-close")
                .ghost()
                .compact()
                .rounded(px(2.0))
                .shadow_none()
                .icon(IconName::ChevronLeft)
                .accessibility_label(labels::CLOSE_NAVIGATOR)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_open(cx))),
        )
}

fn start_session_button(cx: &mut Context<ProjectNavigator>) -> impl IntoElement {
    components::Button::new("delivery-project-navigator-start-session")
        .label(labels::START_SESSION)
        .ghost()
        .rounded(px(2.0))
        .shadow_none()
        .w_full()
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_open(cx);
            cx.emit(NavigatorEvent::StartNewSessionRequested)
        }))
}

fn all_projects_row(cx: &mut Context<ProjectNavigator>) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            components::Button::new("delivery-project-navigator-all-projects")
                .label(labels::ALL_PROJECTS)
                .ghost()
                .rounded(px(2.0))
                .shadow_none()
                .selected(true)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_open(cx))),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::delivery_count(FIXTURES.len())),
        )
}

fn project_section(
    this: &ProjectNavigator,
    group: ProjectGroup,
    cx: &mut Context<ProjectNavigator>,
) -> impl IntoElement {
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;
    let project_id = group.id;
    let project_name = group.name;
    let ticket_count = group.tickets.len();
    let expanded = this.project_is_expanded(project_id);
    let project_header = components::Button::new(project_id.stable_key())
        .ghost()
        .label(project_name)
        .dropdown_caret(true)
        .selected(expanded)
        .toggled(expanded)
        .rounded(px(2.0))
        .shadow_none()
        .w_full()
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_project(project_id, cx)));
    let mut project = div()
        .id(project_id.stable_key())
        .flex()
        .flex_col()
        .gap_1()
        .border_b_1()
        .border_color(border)
        .pb_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(project_header.flex_1())
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(labels::delivery_count(ticket_count)),
                ),
        );

    if expanded {
        project = project.children(group.tickets.iter().map(|ticket| {
            let ticket_id = ticket.id;
            let ticket_title = ticket.title;
            let selected = this.selected_ticket.get() == Some(ticket_id);
            components::Button::new(ticket_id.stable_key())
                .ghost()
                .label(ticket_title)
                .selected(selected)
                .rounded(px(2.0))
                .shadow_none()
                .w_full()
                .on_click(cx.listener(move |this, _, _, cx| this.choose_ticket(ticket_id, cx)))
        }));
    }
    project
}

fn project_groups() -> Vec<ProjectGroup> {
    let mut groups: Vec<ProjectGroup> = Vec::new();
    for ticket in &FIXTURES {
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group.id == ticket.project_id)
        {
            group.tickets.push(*ticket);
        } else {
            groups.push(ProjectGroup {
                id: ticket.project_id,
                name: ticket.project_name,
                tickets: vec![*ticket],
            });
        }
    }
    groups
}

fn toggle_project_state(state: &mut NavigatorState, project_id: ProjectId) -> bool {
    if let Some((_, expanded)) = state
        .expanded_projects
        .iter_mut()
        .find(|(candidate, _)| *candidate == project_id)
    {
        *expanded = !*expanded;
        true
    } else {
        false
    }
}

fn toggle_open_state(state: &mut NavigatorState) {
    state.is_open = !state.is_open;
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use super::{NavigatorState, ProjectNavigator, project_groups, toggle_open_state, toggle_project_state};
    use crate::delivery_ui::fixtures::FIXTURES;

    #[test]
    fn collapsed_navigator_retains_project_group_state() {
        let mut state = NavigatorState {
            is_open: true,
            expanded_projects: project_groups()
                .into_iter()
                .map(|group| (group.id, true))
                .collect(),
        };
        assert!(state.is_open);
        toggle_open_state(&mut state);
        assert!(!state.is_open);
        assert_eq!(state.expanded_projects.len(), project_groups().len());
        let project = state.expanded_projects[0].0;
        assert!(toggle_project_state(&mut state, project));
        assert!(!state.expanded_projects[0].1);
        assert!(toggle_project_state(&mut state, project));
        assert!(state.expanded_projects[0].1);
    }

    #[test]
    fn navigator_groups_the_shared_fixture_inventory_without_duplication() {
        let groups = project_groups();
        let grouped = groups
            .iter()
            .map(|group| group.tickets.len())
            .sum::<usize>();

        assert_eq!(groups.len(), 3);
        assert_eq!(grouped, FIXTURES.len());
        assert_eq!(
            groups
                .iter()
                .map(|group| group.tickets.len())
                .sum::<usize>(),
            9
        );
        for ticket in &FIXTURES {
            let matches = groups
                .iter()
                .flat_map(|group| group.tickets.iter())
                .filter(|candidate| candidate.id == ticket.id)
                .count();
            assert_eq!(matches, 1);
        }
    }

    #[test]
    fn navigator_reads_the_dashboard_selection_source() {
        let selection = Rc::new(Cell::new(None));
        let navigator = ProjectNavigator::new(Rc::clone(&selection));
        let ticket_id = FIXTURES[4].id;

        selection.set(Some(ticket_id));

        assert_eq!(navigator.selected_ticket.get(), Some(ticket_id));
    }
}
