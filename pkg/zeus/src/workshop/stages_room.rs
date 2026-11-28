//! The Workshop's Stages room: the library of stage sets and drafts, the set being examined, and the
//! stage workspace. The first visit is a single box that starts the conversation.

use std::future::Future;

use crate::application::shell::services::DomainServices;
use crate::components::{layout, library};
use aves::flow::{FlowNodeId, GraphNode};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
    popover::Popover,
};

use super::data::{SessionAgent, WorkshopData};
use super::{WorkshopPage, WorkshopPageEvent};
use hades::gate::GatePolicySelection;
use hades::project::ProjectMachineKind;
use hades::tasks::StageTaskSetup;
use hades::ticket::{CapabilitySubject, InteractiveConfig, ProjectId, StageWorkspace};
use hades::user::WorkshopRoom;
use hades::workshop::{
    ArchiveStageSetInput, DismissStageDraftInput, LinkWorkInput, MoveStageSetToDraftsInput, ROOM_PAYLOAD_VERSION,
    RestoreStageSetInput, RoomPayload, SaveStageSetInput, SetPayload, StageDraftRow, StagePayload, StageStep,
    TrialStatus, WorkItemRow, WorkItemState, WorkshopError, dispatch_archive_stage_set,
    dispatch_move_stage_set_to_drafts, dispatch_restore_stage_set, dispatch_save_stage_set, trial_supports_acceptance,
};
use uuid::Uuid;
use {
    crate::application::theme, crate::components::Button, crate::components::Icon, crate::labels::workshop as labels,
};
use {
    crate::components::marks::MarkSize, crate::components::marks::MarkState, crate::components::marks::gate_mark,
    crate::components::marks::stage_pill,
};

/// Which library entry is open below the library.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Examined {
    Draft(String),
    Set(String),
}

/// A library-management action on the examined saved set.
#[derive(Clone, Copy)]
enum SetAction {
    MoveToDrafts,
    Archive,
    Restore,
}

/// A phase setting row in the selected phase's card; new settings add variants.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PhaseSetting {
    Agent,
    Workspace,
    Tasks,
    ReviewSchema,
    Workbook,
    GlobalWorkbooks,
    Gate,
}

/// A setting body's opening line: what the setting decides.
pub(super) fn setting_note(text: &'static str, cx: &App) -> Div {
    div().text_color(cx.theme().muted_foreground).child(text)
}

/// One group of choices in a setting body: an optional caption, the choice buttons, then an optional
/// muted line beneath (an empty state or a fact about the current choice).
pub(super) fn choice_group(caption: Option<SharedString>, choices: Div, footnote: Option<String>, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .when_some(caption, |group, caption| {
            group.child(
                div()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(caption),
            )
        })
        .child(choices.flex().flex_wrap().items_center().gap_2())
        .when_some(footnote, |group, footnote| {
            group.child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(footnote),
            )
        })
}

/// A setting body: the note, then its choice groups, spaced the same in every setting.
pub(super) fn setting_body(note: &'static str, groups: impl IntoIterator<Item = Div>, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(setting_note(note, cx))
        .children(groups)
}

const INTERACTIVE_KIND: &str = "YachInteractiveSession";

/// The flow's interactive-session steps in graph order: id, label and decoded configuration.
fn interactive_steps(node: &GraphNode, steps: &mut Vec<(FlowNodeId, String, Option<InteractiveConfig>)>) {
    match node {
        GraphNode::Leaf { node } if node.node_kind.as_str() == INTERACTIVE_KIND => steps.push((
            node.id(),
            node.label().to_owned(),
            serde_json::from_value(node.configuration.clone()).ok(),
        )),
        GraphNode::Leaf { .. } => {}
        GraphNode::AlwaysSucceed { child } => interactive_steps(child, steps),
        GraphNode::Sequence { children }
        | GraphNode::Selector { children }
        | GraphNode::Fallback { children }
        | GraphNode::Parallel { children, .. } => {
            for child in children {
                interactive_steps(child, steps);
            }
        }
    }
}

/// Point an interactive step at a provider and the agent it launches; false when the step is not found.
fn set_session_agent(node: &mut GraphNode, id: FlowNodeId, choice: &SessionAgent) -> bool {
    match node {
        GraphNode::Leaf { node } if node.id() == id => {
            let Ok(mut config) = serde_json::from_value::<InteractiveConfig>(node.configuration.clone()) else {
                return false;
            };
            config.provider = choice.provider.clone();
            config.subject = choice.subject.clone();
            match serde_json::to_value(config) {
                Ok(value) => {
                    node.configuration = value;
                    true
                }
                Err(_) => false,
            }
        }
        GraphNode::Leaf { .. } => false,
        GraphNode::AlwaysSucceed { child } => set_session_agent(child, id, choice),
        GraphNode::Sequence { children }
        | GraphNode::Selector { children }
        | GraphNode::Fallback { children }
        | GraphNode::Parallel { children, .. } => children
            .iter_mut()
            .any(|child| set_session_agent(child, id, choice)),
    }
}

/// The choice a step currently makes, named as the picker names it.
fn session_agent_label(config: Option<&InteractiveConfig>, choices: &[SessionAgent]) -> String {
    let Some(config) = config else {
        return labels::ROOM_STAGE_UNNAMED.to_owned();
    };
    choices
        .iter()
        .find(|choice| choice.provider == config.provider && choice.subject == config.subject)
        .map(|choice| choice.label.clone())
        .unwrap_or_else(|| match &config.subject {
            None => labels::session_provider_default(&config.provider),
            Some(CapabilitySubject::Agent(id) | CapabilitySubject::Team(id)) => {
                labels::session_agent(id, &config.provider)
            }
        })
}

/// An upward notch tying the phase card to the selected phase.
const NOTCH_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 12" fill="none" stroke="currentColor" stroke-width="1.5"><path d="M0 12 L12 1 L24 12"/></svg>"##;

/// One stage being edited, including its task setup in `step` and a remembered quorum policy.
#[derive(Clone)]
pub(super) struct EditStage {
    pub(super) step: StageStep,
    quorum: Option<String>,
}

/// The examined set's local working copy; saving sends it whole.
#[derive(Clone)]
struct Edit {
    source: Examined,
    /// Draft `updated_at` or set revision the copy was taken from.
    stamp: i64,
    shapes: Vec<(String, Vec<EditStage>)>,
    shape: usize,
    stage: usize,
    dirty: bool,
}

#[derive(Default)]
pub(super) struct StagesRoom {
    filter: Option<WorkItemState>,
    filter_open: bool,
    examined: Option<Examined>,
    edit: Option<Edit>,
    link_menu_open: bool,
    /// The interactive step whose agent menu is open, by position in the selected phase.
    agent_menu_open: Option<usize>,
    /// The open setting row in the phase card; `None` leaves every row closed.
    open_setting: Option<PhaseSetting>,
    input: Option<Entity<InputState>>,
    clear_input: bool,
    sending: bool,
    send_error: Option<String>,
    /// The user has started a conversation, so the room keeps its full layout.
    started: bool,
    busy: bool,
    error: Option<String>,
    /// A just-saved set not yet reloaded; the working copy stays until it arrives.
    awaiting: Option<Examined>,
}

fn edit_stages(payload: &StagePayload) -> (String, Vec<EditStage>) {
    let stages = payload
        .stages
        .iter()
        .map(|step| EditStage {
            quorum: match &step.gate {
                GatePolicySelection::Quorum { policy_id } => Some(policy_id.clone()),
                GatePolicySelection::UserOpen => None,
            },
            step: step.clone(),
        })
        .collect();
    (payload.name.clone(), stages)
}

fn current_payload(item: &WorkItemRow) -> Option<&StagePayload> {
    item.revisions
        .iter()
        .find(|revision| revision.revision == item.current_revision)
        .and_then(|revision| match &revision.payload {
            RoomPayload::Stages(payload) => Some(payload),
            _ => None,
        })
}

/// Saved sets that can be examined: active and archived; a set moved to drafts shows only as its draft.
fn stage_sets(data: &WorkshopData) -> Vec<(&WorkItemRow, &StagePayload)> {
    data.work
        .iter()
        .filter(|item| item.room == WorkshopRoom::Stages && item.state != WorkItemState::Drafted)
        .filter_map(|item| current_payload(item).map(|payload| (item, payload)))
        .collect()
}

fn sets_in(data: &WorkshopData, state: WorkItemState) -> Vec<(&WorkItemRow, &StagePayload)> {
    stage_sets(data)
        .into_iter()
        .filter(|(item, _)| item.state == state)
        .collect()
}

/// Every phase set the lens lists: saved, drafted and archived.
pub(super) fn phase_set_count(data: &WorkshopData) -> usize {
    stage_sets(data).len() + drafts(data).len()
}

fn drafts(data: &WorkshopData) -> Vec<&StageDraftRow> {
    data.drafts
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|draft| matches!(draft.shapes.first(), Some(SetPayload::Stages(_))))
        .collect()
}

fn step_name(step: &StageStep) -> String {
    [step.name.as_deref(), Some(step.child.name.as_str())]
        .into_iter()
        .flatten()
        .find(|name| !name.trim().is_empty())
        .unwrap_or(labels::ROOM_STAGE_UNNAMED)
        .to_owned()
}

fn gate_label(gate: &GatePolicySelection) -> &'static str {
    match gate {
        GatePolicySelection::UserOpen => labels::STAGES_GATE_USER,
        GatePolicySelection::Quorum { .. } => labels::STAGES_GATE_QUORUM,
    }
}

fn workspace_label(workspace: StageWorkspace) -> &'static str {
    match workspace {
        StageWorkspace::Agent => labels::STAGES_WORKSPACE_AGENT,
        StageWorkspace::User => labels::STAGES_WORKSPACE_USER,
    }
}

fn stage_track(width: f32, cx: &Context<WorkshopPage>) -> Div {
    div()
        .flex_shrink_0()
        .mt(px(14.0))
        .w(px(width))
        .h(px(1.0))
        .bg(cx.theme().border)
}

/// The ticket's gate pill closing a flow diagram, how it opens beneath it.
fn diagram_gate(gate: &GatePolicySelection, cx: &Context<WorkshopPage>) -> Div {
    let pill = gate_mark(MarkState::Waiting, MarkSize::Full, cx);
    div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .child(pill)
        .child(
            div()
                .text_size(px(12.0))
                .text_color(cx.theme().muted_foreground)
                .child(gate_label(gate)),
        )
}

fn graph_connector(cx: &Context<WorkshopPage>) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .child(div().w(px(28.0)).h(px(1.0)).bg(cx.theme().border))
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(labels::STAGES_ARROW),
        )
}

fn stage_graph(node: &GraphNode, cx: &Context<WorkshopPage>) -> Div {
    match node {
        GraphNode::Leaf { node } => div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .px_3()
            .py_2()
            .rounded(px(2.0))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(theme::mono_text(node.label().to_owned()))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::node_kind_name(node.node_kind.as_str())),
            ),
        GraphNode::AlwaysSucceed { child } => div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::STAGES_CONTINUES),
            )
            .child(stage_graph(child, cx)),
        GraphNode::Sequence { children } => {
            let mut row = div().flex().items_center();
            for (index, child) in children.iter().enumerate() {
                if index > 0 {
                    row = row.child(graph_connector(cx));
                }
                row = row.child(stage_graph(child, cx));
            }
            row
        }
        GraphNode::Selector { children } | GraphNode::Fallback { children } | GraphNode::Parallel { children, .. } => {
            let caption = match node {
                GraphNode::Selector { .. } => labels::ROOM_FLOW_SELECTOR,
                GraphNode::Fallback { .. } => labels::ROOM_FLOW_FALLBACK,
                _ => labels::ROOM_FLOW_PARALLEL,
            };
            let mut branches = div().flex().flex_col().gap_2().child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(caption),
            );
            for child in children {
                branches = branches.child(stage_graph(child, cx));
            }
            branches
        }
    }
}

/// Names of the user projects a set is linked to.
fn linked_projects(data: &WorkshopData, item: &str) -> Vec<String> {
    data.links
        .iter()
        .filter(|link| !link.detached && link.work_item_id == item)
        .filter_map(|link| {
            data.projects
                .iter()
                .find(|project| project.id == link.project_id)
        })
        .map(|project| project.name.clone())
        .collect()
}

impl WorkshopPage {
    pub(super) fn render_stages_room(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let data = match self.data.data.clone() {
            None => return div().child(layout::loading_line(labels::FLOOR_LOADING, cx)),
            Some(Err(())) => return div().child(labels::FLOOR_FAILED),
            Some(Ok(data)) => data,
        };
        self.sync_stages_edit(&data);
        let input = self
            .stages
            .input
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder(labels::STAGES_BRING_HINT)))
            .clone();
        if std::mem::take(&mut self.stages.clear_input) {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        if drafts(&data).is_empty() && stage_sets(&data).is_empty() && !self.stages.started {
            return div().flex_1().min_h_0().w_full().child(
                div()
                    .id("workshop-stages-intro-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(self.stages_bring_box(&input, cx)),
                    ),
            );
        }
        div()
            .h_full()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(library::frame(
                self.stages_library(&data, cx),
                self.stages_examined(&data, cx),
                cx,
            ))
    }

    /// Pick something to examine and keep the working copy in step with what is stored.
    fn sync_stages_edit(&mut self, data: &WorkshopData) {
        let sets = stage_sets(data);
        let exists = |examined: &Examined| match examined {
            Examined::Draft(id) => drafts(data).iter().any(|draft| &draft.id == id),
            Examined::Set(id) => sets.iter().any(|(item, _)| &item.id == id),
        };
        if let Some(awaiting) = &self.stages.awaiting {
            if !exists(awaiting) {
                return;
            }
            self.stages.awaiting = None;
        }
        if !self.stages.examined.as_ref().is_some_and(exists) {
            self.stages.examined = None;
        }
        let Some(examined) = self.stages.examined.clone() else {
            self.stages.edit = None;
            return;
        };
        let (stamp, shapes) = match &examined {
            Examined::Draft(id) => {
                let Some(draft) = drafts(data).into_iter().find(|draft| &draft.id == id) else {
                    return;
                };
                (
                    draft.updated_at,
                    draft
                        .shapes
                        .iter()
                        .map(|shape| match shape {
                            SetPayload::Stages(payload) => edit_stages(payload),
                        })
                        .collect::<Vec<_>>(),
                )
            }
            Examined::Set(id) => {
                let Some((item, payload)) = sets.iter().find(|(item, _)| &item.id == id) else {
                    return;
                };
                (item.current_revision, vec![edit_stages(payload)])
            }
        };
        let keep = self
            .stages
            .edit
            .as_ref()
            .is_some_and(|edit| edit.source == examined && (edit.dirty || edit.stamp == stamp));
        if !keep {
            let shape = self
                .stages
                .edit
                .as_ref()
                .filter(|edit| edit.source == examined)
                .map_or(0, |edit| edit.shape.min(shapes.len().saturating_sub(1)));
            self.stages.edit = Some(Edit {
                source: examined,
                stamp,
                shapes,
                shape,
                stage: 0,
                dirty: false,
            });
        }
    }

    fn examine(&mut self, examined: Examined, cx: &mut Context<Self>) {
        if self.stages.examined.as_ref() != Some(&examined) {
            self.stages.examined = Some(examined);
            self.stages.edit = None;
            self.stages.open_setting = Some(PhaseSetting::Tasks);
            self.stages.error = None;
            self.refresh_floor(cx);
        }
        cx.notify();
    }

    /// Every phase set in one list: saved ones, then drafts, then archived ones, each with its state as a pill.
    fn stages_library(&self, data: &WorkshopData, cx: &mut Context<Self>) -> Div {
        let Some(search) = self.library_search() else {
            return div();
        };
        let query = search.read(cx).value().trim().to_lowercase();
        let mut matches = 0;
        let mut rows = div().flex().flex_col();
        let mut cards = library::Cards::default();
        let (live, drafted, drafting, archived) = {
            let colors = cx.theme();
            (colors.primary, colors.yellow, colors.cyan, colors.muted_foreground)
        };
        let filter = self.stages.filter;
        let add_set = |cards: &mut library::Cards,
                       item: &WorkItemRow,
                       payload: &StagePayload,
                       pill: Div,
                       cx: &mut Context<Self>| {
            let examined = Examined::Set(item.id.clone());
            let selected = self.stages.examined.as_ref() == Some(&examined);
            let name = div()
                .child(theme::mono_text(payload.name.clone()))
                .into_any_element();
            let meta = labels::stage_set_summary(payload.stages.len(), &linked_projects(data, &item.id));
            let key = ["set-", &item.id].concat();
            if filter.is_some_and(|state| state != item.state)
                || (!payload.name.to_lowercase().contains(&query) && !meta.to_lowercase().contains(&query))
            {
                cards.hidden(key);
                return false;
            }
            cards.push(
                key.clone(),
                payload.name.clone(),
                library::marked_card(
                    gpui::ElementId::Name(key.into()),
                    name,
                    meta,
                    selected,
                    Some(pill),
                    (
                        library::yach_mark(if item.state == WorkItemState::Archived {
                            archived
                        } else {
                            live
                        }),
                        item.created_at.checked_mul(1000),
                    ),
                    cx,
                )
                .on_click(cx.listener(move |page, _, _, cx| page.examine(examined.clone(), cx))),
            );
            true
        };
        for (item, payload) in sets_in(data, WorkItemState::Active) {
            let pill = library::pill(labels::STAGES_STATE_LIVE, live, cx);
            if add_set(&mut cards, item, payload, pill, cx) {
                matches += 1;
            }
        }
        for draft in drafts(data) {
            let examined = Examined::Draft(draft.id.clone());
            let selected = self.stages.examined.as_ref() == Some(&examined);
            let name = draft
                .shapes
                .first()
                .map(|SetPayload::Stages(payload)| payload.name.clone())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| labels::STAGES_DRAFTING.to_owned());
            let (meta, pill) = if draft.ready {
                (
                    labels::STAGES_DRAFT_READY,
                    library::pill(labels::STAGES_STATE_DRAFT, drafted, cx),
                )
            } else {
                (
                    labels::STAGES_DRAFTING,
                    library::pill(labels::STAGES_STATE_DRAFTING, drafting, cx),
                )
            };
            let key = ["draft-", &draft.id].concat();
            if filter.is_some_and(|state| state != WorkItemState::Drafted)
                || (!name.to_lowercase().contains(&query) && !meta.to_lowercase().contains(&query))
            {
                cards.hidden(key);
                continue;
            }
            matches += 1;
            let title = name.clone();
            let name = div()
                .flex()
                .items_center()
                .gap_1()
                .child(theme::mono_text(name))
                .when(!draft.ready, |row| row.child(layout::loading_line("", cx)))
                .into_any_element();
            cards.push(
                key.clone(),
                title,
                library::marked_card(
                    gpui::ElementId::Name(key.into()),
                    name,
                    meta,
                    selected,
                    Some(pill),
                    (
                        library::yach_mark(if draft.ready { drafted } else { drafting }),
                        draft.updated_at.checked_mul(1000),
                    ),
                    cx,
                )
                .on_click(cx.listener(move |page, _, _, cx| page.examine(examined.clone(), cx))),
            );
        }
        for (item, payload) in sets_in(data, WorkItemState::Archived) {
            let pill = library::pill(labels::STAGES_STATE_ARCHIVED, archived, cx);
            if add_set(&mut cards, item, payload, pill, cx) {
                matches += 1;
            }
        }
        if phase_set_count(data) == 0 {
            rows = rows.child(div().px_3().py_2().child(labels::STAGES_LIBRARY_EMPTY));
        } else if matches == 0 {
            rows = rows.child(library::list_note(labels::LIBRARY_NO_MATCHES, cx));
        }
        library::sidebar(
            "stages-library-scroll",
            labels::PHASES,
            self.stages_filter(cx),
            search,
            self.render_library_cards(cards, rows, cx),
            cx,
        )
    }

    fn stages_filter(&self, cx: &mut Context<Self>) -> Popover {
        let options = [
            (None, labels::PHASES_FILTER_ALL),
            (Some(WorkItemState::Drafted), labels::STAGES_STATE_DRAFT),
            (Some(WorkItemState::Active), labels::STAGES_STATE_LIVE),
            (Some(WorkItemState::Archived), labels::STAGES_STATE_ARCHIVED),
        ];
        let selected = self.stages.filter;
        let label = options
            .iter()
            .find(|(state, _)| *state == selected)
            .map_or(labels::PHASES_FILTER_ALL, |(_, label)| *label);
        let target = cx.weak_entity();
        let toggle = target.clone();
        Popover::new("stages-state-filter")
            .anchor(Anchor::TopRight)
            .open(self.stages.filter_open)
            .on_open_change(move |open, _, cx| {
                let _ = toggle.update(cx, |page, cx| {
                    page.stages.filter_open = *open;
                    cx.notify();
                });
            })
            .trigger(
                Button::new("stages-filter")
                    .outline()
                    .small()
                    .label(label)
                    .accessibility_label(labels::PHASES_FILTER),
            )
            .content(move |_, _, _| {
                div().flex().flex_col().children(
                    options
                        .into_iter()
                        .enumerate()
                        .map(|(index, (state, label))| {
                            let target = target.clone();
                            Button::new(("stages-state", index))
                                .ghost()
                                .label(label)
                                .selected(selected == state)
                                .on_click(move |_, _, cx| {
                                    let _ = target.update(cx, |page, cx| {
                                        page.stages.filter = state;
                                        page.stages.filter_open = false;
                                        cx.notify();
                                    });
                                })
                        }),
                )
            })
    }

    fn stages_bring_box(&self, input: &Entity<InputState>, cx: &mut Context<Self>) -> Div {
        div()
            .mt(px(36.0))
            .px(px(48.0))
            .pt(px(48.0))
            .pb(px(32.0))
            .bg(cx.theme().secondary)
            .border_1()
            .border_color(cx.theme().border)
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .child(theme::section_heading(labels::STAGES_BRING_TITLE))
            .child(
                div()
                    .max_w(px(560.0))
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::STAGES_BRING_BODY),
            )
            .child(
                div()
                    .mt(px(32.0))
                    .w_full()
                    .max_w(px(760.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(input).disabled(self.stages.sending)),
                    )
                    .child(
                        Button::new("stages-bring-send")
                            .label(labels::STAGES_SEND)
                            .primary()
                            .disabled(self.stages.sending)
                            .on_click(cx.listener(|page, _, _, cx| page.stages_send(cx))),
                    ),
            )
            .children(
                self.stages
                    .sending
                    .then(|| layout::loading_line(labels::STAGES_CHAT_OPENING, cx)),
            )
            .children(
                self.stages
                    .send_error
                    .clone()
                    .map(|error| div().text_color(cx.theme().danger).child(error)),
            )
    }

    fn stages_send(&mut self, cx: &mut Context<Self>) {
        let Some(input) = &self.stages.input else { return };
        let text = input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            self.stages.send_error = Some(labels::STAGES_SEND_EMPTY.to_owned());
            cx.notify();
            return;
        }
        self.stages.sending = true;
        self.stages.send_error = None;
        cx.emit(WorkshopPageEvent::SendResearcherMessage {
            room: WorkshopRoom::Stages,
            text,
        });
        cx.notify();
    }

    /// The shell's send result for the Stages researcher; success opens the room's full layout.
    pub(super) fn stages_send_finished(&mut self, room: Option<WorkshopRoom>, result: &Result<(), String>) {
        if room != Some(WorkshopRoom::Stages) || !self.stages.sending {
            return;
        }
        self.stages.sending = false;
        match result {
            Ok(()) => {
                self.stages.started = true;
                self.stages.clear_input = true;
            }
            Err(error) => self.stages.send_error = Some(error.clone()),
        }
    }

    fn stages_examined(&mut self, data: &WorkshopData, cx: &mut Context<Self>) -> Div {
        let mut pane = library::panel().flex_1().min_w_0().min_h_0();
        let Some(edit) = &self.stages.edit else {
            return pane.child(library::muted(labels::STAGES_SELECT, cx));
        };
        let Some((name, stages)) = edit.shapes.get(edit.shape) else {
            return pane.child(layout::loading_line(labels::STAGES_DRAFTING, cx));
        };
        let (meta, drafting) = match &edit.source {
            Examined::Draft(id) => {
                let ready = drafts(data)
                    .iter()
                    .any(|draft| &draft.id == id && draft.ready);
                (
                    if ready {
                        labels::STAGES_DRAFT_READY.to_owned()
                    } else {
                        labels::STAGES_DRAFTING_NOTE.to_owned()
                    },
                    !ready,
                )
            }
            Examined::Set(id) => (
                labels::stage_set_revision(edit.stamp, &linked_projects(data, id)),
                false,
            ),
        };
        let mut shapes = div().flex().items_center().gap_2();
        if edit.shapes.len() > 1 {
            shapes = shapes.child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::STAGES_SHAPE),
            );
            for (index, (_, shape)) in edit.shapes.iter().enumerate() {
                shapes = shapes.child(
                    Button::new(("stages-shape", index))
                        .label(labels::stage_shape(shape.len()))
                        .outline()
                        .selected(index == edit.shape)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            if let Some(edit) = &mut page.stages.edit {
                                edit.shape = index;
                                edit.stage = 0;
                            }
                            cx.notify();
                        })),
                );
            }
        }
        let header = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(library::heading(
                name.clone(),
                Some(
                    div()
                        .child(shapes)
                        .children(self.stages_trial_action(data, edit, cx)),
                ),
            ))
            .child(library::muted(meta, cx));
        let stages_section = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(theme::ticket_heading(labels::STAGES))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::STAGES_EXPLAIN),
            )
            .child(self.stages_map(stages, edit.stage, drafting, cx));
        // The selected phase's card: its title and order controls, its flow ending in its gate, then its settings.
        let mut card = div()
            .id("stages-phase-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if let Some(stage) = stages.get(edit.stage) {
            let title = div()
                .flex()
                .items_center()
                .gap_3()
                .pb_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(theme::ticket_heading(labels::stage_card_title(
                    edit.stage + 1,
                    &step_name(&stage.step),
                )))
                .child(div().flex_1())
                .child(self.stages_controls(edit.stage, stages.len(), cx));
            let diagram = div()
                .id("stages-diagram-scroll")
                .min_w_0()
                .overflow_x_scroll()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(stage_graph(&stage.step.child.graph.root, cx))
                        .child(graph_connector(cx))
                        .child(diagram_gate(&stage.step.gate, cx)),
                );
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_3()
                    .rounded(px(2.0))
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(title)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .pb_3()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(labels::STAGES_FLOW_NOTE),
                            )
                            .child(diagram),
                    )
                    .child(self.stages_settings(data, stage, edit.stage, cx)),
            );
        }
        pane = pane
            .child(header)
            .child(stages_section)
            .child(card)
            .child(self.stages_footer(data, cx));
        pane
    }

    fn stages_trial_action(&self, data: &WorkshopData, edit: &Edit, cx: &mut Context<Self>) -> Option<Button> {
        let Examined::Set(item_id) = &edit.source else {
            return None;
        };
        let item = data.work.iter().find(|item| &item.id == item_id)?;
        let name = &current_payload(item)?.name;
        let trial = data
            .trials
            .iter()
            .filter(|trial| {
                trial.room == WorkshopRoom::Stages
                    && matches!(&trial.payload, RoomPayload::Stages(payload) if &payload.name == name)
                    && (trial.status == TrialStatus::Pending || trial_supports_acceptance(trial))
                    && !data.work.iter().any(|item| {
                        item.revisions
                            .iter()
                            .any(|revision| revision.trial_id.as_deref() == Some(trial.id.as_str()))
                    })
            })
            .max_by_key(|trial| trial.updated_at)?;
        let accept = trial_supports_acceptance(trial);
        let trial_id = trial.id.clone();
        let item_id = item_id.clone();
        Some(
            Button::new("stages-trial-action")
                .label(if accept {
                    labels::STAGES_ACCEPT
                } else {
                    labels::STAGES_RUN
                })
                .primary()
                .disabled(self.data.busy)
                .on_click(cx.listener(move |page, _, _, cx| {
                    if accept {
                        page.accept_room_trial(trial_id.clone(), Some(item_id.clone()), cx);
                    } else {
                        page.run_room_trial(trial_id.clone(), cx);
                    }
                })),
        )
    }

    fn stages_link_menu(
        &mut self,
        data: &WorkshopData,
        edit: &Edit,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let complete = edit
            .shapes
            .get(edit.shape)
            .is_some_and(|(name, stages)| !name.trim().is_empty() && !stages.is_empty());
        let linked = match &edit.source {
            Examined::Set(id) => linked_projects(data, id),
            _ => Vec::new(),
        };
        let setups = edit
            .shapes
            .get(edit.shape)
            .map(|(_, stages)| stages.iter().map(|stage| stage.step.task.clone()).collect())
            .unwrap_or_default();
        let key = (
            match &edit.source {
                Examined::Draft(id) | Examined::Set(id) => id.clone(),
            },
            edit.stamp,
            edit.shape,
        );
        let eligible = self.task_eligible_projects(key, setups, &data.projects, cx);
        let projects: Vec<_> = data
            .projects
            .iter()
            .filter(|project| {
                project.machine_kind == ProjectMachineKind::UserRepository
                    && !linked.contains(&project.name)
                    && eligible
                        .as_ref()
                        .is_some_and(|ids| ids.contains(&ProjectId(project.id.clone())))
            })
            .map(|project| (project.id.clone(), project.name.clone()))
            .collect();
        let disabled = self.stages.busy
            || !complete
            || projects.is_empty()
            || matches!(&edit.source, Examined::Set(_) if edit.dirty);
        let source = edit.source.clone();
        let revision = edit.stamp;
        let target = cx.weak_entity();
        let open_target = target.clone();
        Popover::new("stages-link-menu")
            .anchor(Anchor::TopRight)
            .open(self.stages.link_menu_open)
            .on_open_change(move |open, _, cx| {
                let _ = open_target.update(cx, |page, cx| {
                    page.stages.link_menu_open = *open;
                    if !open {
                        page.clear_task_eligibility();
                    }
                    cx.notify();
                });
            })
            .trigger(
                Button::new("stages-link-project")
                    .label(labels::ROOM_LINK)
                    .outline()
                    .disabled(disabled),
            )
            .overlay_closable(true)
            .content(move |_, _, cx| {
                let mut menu = div()
                    .flex()
                    .flex_col()
                    .bg(cx.theme().popover)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(px(4.0));
                for (index, (project_id, name)) in projects.iter().enumerate() {
                    let project_id = project_id.clone();
                    let source = source.clone();
                    let target = target.clone();
                    menu = menu.child(
                        Button::new(("stages-project", index))
                            .label(name.clone())
                            .ghost()
                            .small()
                            .on_click(move |_, _, cx| {
                                let _ = target.update(cx, |page, cx| {
                                    page.stages.link_menu_open = false;
                                    match &source {
                                        Examined::Draft(_) => page.save_examined_set(Some(project_id.clone()), cx),
                                        Examined::Set(item) => {
                                            page.link_examined_set(item.clone(), project_id.clone(), revision, cx)
                                        }
                                    }
                                });
                            }),
                    );
                }
                menu.into_any_element()
            })
    }

    fn stages_map(&self, stages: &[EditStage], selected: usize, drafting: bool, cx: &mut Context<Self>) -> Div {
        let mut strip = div().flex().items_start();
        for (index, stage) in stages.iter().enumerate() {
            if index > 0 {
                strip = strip.child(stage_track(48.0, cx));
            }
            let primary = cx.theme().primary;
            let pill = stage_pill(&step_name(&stage.step), MarkState::Waiting, MarkSize::Full, cx)
                .id(("stage-box", index))
                .cursor_pointer()
                .when(index == selected, |pill| pill.border_2().border_color(primary))
                .on_click(cx.listener(move |page, _, _, cx| {
                    if let Some(edit) = &mut page.stages.edit {
                        edit.stage = index;
                    }
                    cx.notify();
                }));
            // The selected phase's notch points down at the card below, which holds its details.
            let notch = div()
                .h(px(10.0))
                .flex()
                .items_end()
                .when(index == selected, |notch| {
                    notch.child(
                        Icon::default()
                            .data(NOTCH_SVG)
                            .size(px(14.0))
                            .text_color(cx.theme().border),
                    )
                });
            strip = strip.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(pill)
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::stage_number(index + 1, gate_label(&stage.step.gate))),
                    )
                    .child(notch),
            );
        }
        if drafting {
            strip = strip
                .child(stage_track(48.0, cx))
                .child(layout::loading_line(labels::STAGES_DRAFTING, cx));
        }
        div().flex().flex_col().child(
            div()
                .id("stages-strip-scroll")
                .min_w_0()
                .overflow_x_scroll()
                .child(strip),
        )
    }

    /// Move left, Move right and Remove for the selected phase, at the right of its card's title.
    fn stages_controls(&self, index: usize, count: usize, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                Button::new("stage-left")
                    .label(labels::STAGES_MOVE_LEFT)
                    .outline()
                    .disabled(self.stages.busy || index == 0)
                    .on_click(cx.listener(move |page, _, _, cx| page.move_stage(index, index - 1, cx))),
            )
            .child(
                Button::new("stage-right")
                    .label(labels::STAGES_MOVE_RIGHT)
                    .outline()
                    .disabled(self.stages.busy || index + 1 >= count)
                    .on_click(cx.listener(move |page, _, _, cx| page.move_stage(index, index + 1, cx))),
            )
            .child(
                Button::new("stage-remove")
                    .label(labels::STAGES_REMOVE)
                    .outline()
                    .disabled(self.stages.busy)
                    .on_click(cx.listener(move |page, _, _, cx| page.move_stage(index, usize::MAX, cx))),
            )
    }

    /// One agent picker per interactive step, each named after its step when the phase has several.
    fn stages_agent(
        &self,
        data: &WorkshopData,
        steps: &[(FlowNodeId, String, Option<InteractiveConfig>)],
        index: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let Ok(choices) = &data.session_agents else {
            return setting_body(
                labels::STAGES_AGENT_NOTE,
                [div()
                    .text_color(cx.theme().danger)
                    .child(labels::STAGES_AGENTS_UNAVAILABLE)],
                cx,
            );
        };
        let mut groups = Vec::new();
        for (position, (node_id, name, config)) in steps.iter().enumerate() {
            let current = session_agent_label(config.as_ref(), choices);
            let options = choices.clone();
            let node_id = *node_id;
            let target = cx.weak_entity();
            let open_target = target.clone();
            let menu = Popover::new(("stage-agent-menu", position))
                .anchor(Anchor::TopLeft)
                .open(self.stages.agent_menu_open == Some(position))
                .on_open_change(move |open, _, cx| {
                    let _ = open_target.update(cx, |page, cx| {
                        page.stages.agent_menu_open = open.then_some(position);
                        cx.notify();
                    });
                })
                .trigger(
                    Button::new(("stage-agent", position))
                        .label(current.clone())
                        .outline()
                        .disabled(self.stages.busy || config.is_none()),
                )
                .overlay_closable(true)
                .content(move |_, _, cx| {
                    let mut menu = div()
                        .flex()
                        .flex_col()
                        .bg(cx.theme().popover)
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded(px(4.0));
                    for (option, choice) in options.iter().enumerate() {
                        let choice = choice.clone();
                        let target = target.clone();
                        menu = menu.child(
                            Button::new(("stage-agent-option", option))
                                .label(choice.label.clone())
                                .ghost()
                                .small()
                                .selected(choice.label == current)
                                .on_click(move |_, _, cx| {
                                    let _ = target.update(cx, |page, cx| {
                                        page.stages.agent_menu_open = None;
                                        page.edit_stage(index, cx, |stage| {
                                            set_session_agent(&mut stage.step.child.graph.root, node_id, &choice);
                                        });
                                    });
                                }),
                        );
                    }
                    menu.into_any_element()
                });
            let caption = (steps.len() > 1).then(|| SharedString::from(name.clone()));
            groups.push(choice_group(caption, div().child(menu), None, cx));
        }
        setting_body(labels::STAGES_AGENT_NOTE, groups, cx)
    }

    /// The selected phase's settings, one row open at a time; each closed row keeps a one-line summary.
    fn stages_settings(&self, data: &WorkshopData, stage: &EditStage, index: usize, cx: &mut Context<Self>) -> Div {
        let mut steps = Vec::new();
        interactive_steps(&stage.step.child.graph.root, &mut steps);
        let choices = data.session_agents.as_deref().unwrap_or_default();
        let mut rows = Vec::new();
        if !steps.is_empty() {
            let summary = steps
                .iter()
                .map(|(_, _, config)| session_agent_label(config.as_ref(), choices))
                .collect::<Vec<_>>()
                .join(labels::LIST_SEPARATOR);
            rows.push((PhaseSetting::Agent, labels::STAGES_AGENT, summary));
        }
        rows.push((
            PhaseSetting::Workspace,
            labels::STAGES_WORKSPACE,
            workspace_label(stage.step.workspace).to_owned(),
        ));
        rows.push((
            PhaseSetting::Tasks,
            labels::TASKS,
            super::tasks_room::phase_tasks_mode_label(&stage.step.task).to_owned(),
        ));
        let review_schemas = data.review_schemas.as_deref().unwrap_or_default();
        let review_schema = stage.step.review_schema_id;
        let review_summary = match review_schema {
            None => labels::STAGES_NO_REVIEW_SCHEMA,
            Some(id) => review_schemas
                .iter()
                .find(|schema| schema.id == id)
                .map_or(labels::REVIEW_SCHEMAS_FAILED, |schema| schema.name.as_str()),
        };
        rows.push((
            PhaseSetting::ReviewSchema,
            labels::REVIEW_SCHEMA_NAME,
            review_summary.to_owned(),
        ));
        rows.push((
            PhaseSetting::Workbook,
            labels::WORKBOOK_PHASE,
            super::workbooks_room::phase_workbook_summary(
                stage.step.workbook.as_ref(),
                data.workbook_schemas.as_deref().unwrap_or_default(),
            ),
        ));
        rows.push((
            PhaseSetting::GlobalWorkbooks,
            labels::WORKBOOK_PHASE_GLOBALS,
            super::workbooks_room::phase_globals_summary(
                &stage.step.global_workbooks,
                data.global_workbooks.as_deref().unwrap_or_default(),
            ),
        ));
        rows.push((
            PhaseSetting::Gate,
            labels::STAGES_GATE,
            gate_label(&stage.step.gate).to_owned(),
        ));
        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(2.0))
            .border_1()
            .border_color(cx.theme().border);
        for (position, (setting, label, summary)) in rows.into_iter().enumerate() {
            let open = self.stages.open_setting == Some(setting);
            let row = div()
                .id(("stage-setting", position))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .h(px(40.0))
                .when(position > 0, |row| row.border_t_1().border_color(cx.theme().border))
                .when(open, |row| row.bg(cx.theme().secondary))
                .child(label)
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::META_DOT),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(summary),
                )
                .child(div().flex_1())
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .small()
                    .text_color(cx.theme().muted_foreground),
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.stages.open_setting = if open { None } else { Some(setting) };
                    cx.notify();
                }));
            list = list.child(row);
            if open {
                let body = match setting {
                    PhaseSetting::Agent => self.stages_agent(data, &steps, index, cx),
                    PhaseSetting::Workspace => self.stages_workspace(stage, index, cx),
                    PhaseSetting::Tasks => self.render_phase_tasks(index, &stage.step.task, cx),
                    PhaseSetting::ReviewSchema => self.stages_review_schema(data, stage, index, cx),
                    PhaseSetting::Workbook => self.render_phase_workbook(index, stage.step.workbook.as_ref(), cx),
                    PhaseSetting::GlobalWorkbooks => self.render_phase_globals(
                        index,
                        &stage.step.global_workbooks,
                        matches!(stage.step.task, StageTaskSetup::Unconfigured),
                        cx,
                    ),
                    PhaseSetting::Gate => self.stages_gate(data, stage, index, cx),
                };
                list = list.child(
                    div()
                        .px_3()
                        .py_3()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(body),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_3()
            .child(theme::ticket_heading(labels::STAGES_CONFIGURE))
            .child(list)
    }

    fn stages_review_schema(
        &self,
        data: &WorkshopData,
        stage: &EditStage,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut choices = div();
        let choices_by_id = std::iter::once((None, labels::STAGES_NO_REVIEW_SCHEMA)).chain(
            data.review_schemas
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|schema| (Some(schema.id), schema.name.as_str())),
        );
        for (position, (id, name)) in choices_by_id.enumerate() {
            choices = choices.child(
                Button::new(("stage-review-schema", position))
                    .outline()
                    .label(name.to_owned())
                    .selected(stage.step.review_schema_id == id)
                    .disabled(self.stages.busy)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.edit_stage(index, cx, |stage| stage.step.review_schema_id = id);
                    })),
            );
        }
        setting_body(
            labels::STAGES_REVIEW_SCHEMA_NOTE,
            [choice_group(None, choices, None, cx)],
            cx,
        )
    }

    /// The selected phase's gate: opened by you, or by one of the global reviewer quorum policies.
    fn stages_gate(&self, data: &WorkshopData, stage: &EditStage, index: usize, cx: &mut Context<Self>) -> Div {
        let mut policies = data.quorum_policies.clone().unwrap_or_default();
        if let Some(kept) = &stage.quorum
            && !policies.contains(kept)
        {
            policies.push(kept.clone());
        }
        let mut options = div().child(
            Button::new("stage-gate-user")
                .label(labels::STAGES_GATE_USER)
                .outline()
                .selected(matches!(stage.step.gate, GatePolicySelection::UserOpen))
                .disabled(self.stages.busy)
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.edit_stage(index, cx, |stage| stage.step.gate = GatePolicySelection::UserOpen);
                })),
        );
        for (option, policy_id) in policies.into_iter().enumerate() {
            let selected =
                matches!(&stage.step.gate, GatePolicySelection::Quorum { policy_id: current } if *current == policy_id);
            options = options.child(
                Button::new(("stage-gate-quorum", option))
                    .label(labels::stage_quorum_policy(&policy_id))
                    .outline()
                    .selected(selected)
                    .disabled(self.stages.busy)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        let policy_id = policy_id.clone();
                        page.edit_stage(index, cx, |stage| {
                            stage.quorum = Some(policy_id.clone());
                            stage.step.gate = GatePolicySelection::Quorum { policy_id };
                        });
                    })),
            );
        }
        let empty = (!matches!(&data.quorum_policies, Ok(list) if !list.is_empty()) && stage.quorum.is_none())
            .then(|| labels::STAGES_NO_POLICIES.to_owned());
        setting_body(labels::STAGES_GATE_NOTE, [choice_group(None, options, empty, cx)], cx)
    }

    /// Where the selected phase's flow runs: a separate agent workspace, or the user's own project folder.
    fn stages_workspace(&self, stage: &EditStage, index: usize, cx: &mut Context<Self>) -> Div {
        let mut options = div();
        for (id, workspace) in [
            ("stage-workspace-agent", StageWorkspace::Agent),
            ("stage-workspace-user", StageWorkspace::User),
        ] {
            options = options.child(
                Button::new(id)
                    .label(workspace_label(workspace))
                    .outline()
                    .selected(stage.step.workspace == workspace)
                    .disabled(self.stages.busy)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.edit_stage(index, cx, |stage| stage.step.workspace = workspace);
                    })),
            );
        }
        setting_body(
            labels::STAGES_WORKSPACE_NOTE,
            [choice_group(None, options, None, cx)],
            cx,
        )
    }

    pub(super) fn edit_stage(&mut self, index: usize, cx: &mut Context<Self>, change: impl FnOnce(&mut EditStage)) {
        if let Some(edit) = &mut self.stages.edit
            && let Some((_, stages)) = edit.shapes.get_mut(edit.shape)
            && let Some(stage) = stages.get_mut(index)
        {
            change(stage);
            edit.dirty = true;
        }
        cx.notify();
    }

    /// Move a stage to `to`, or remove it when `to == usize::MAX`.
    fn move_stage(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if let Some(edit) = &mut self.stages.edit
            && let Some((_, stages)) = edit.shapes.get_mut(edit.shape)
            && from < stages.len()
        {
            let stage = stages.remove(from);
            if to != usize::MAX {
                let to = to.min(stages.len());
                stages.insert(to, stage);
                edit.stage = to;
            } else {
                edit.stage = edit.stage.min(stages.len().saturating_sub(1));
            }
            edit.dirty = true;
        }
        cx.notify();
    }

    fn stages_footer(&mut self, data: &WorkshopData, cx: &mut Context<Self>) -> Div {
        let Some(edit) = self.stages.edit.clone() else {
            return div();
        };
        let Some((name, stages)) = edit.shapes.get(edit.shape) else {
            return div();
        };
        let complete = !name.trim().is_empty() && !stages.is_empty();
        let can_save = complete && !self.stages.busy && (edit.dirty || matches!(edit.source, Examined::Draft(_)));
        let mut footer = div()
            .flex()
            .items_center()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border);
        if matches!(edit.source, Examined::Draft(_)) {
            footer = footer.child(
                Button::new("stages-dismiss")
                    .label(labels::STAGES_DISMISS)
                    .outline()
                    .disabled(self.stages.busy)
                    .on_click(cx.listener(|page, _, _, cx| page.dismiss_examined_draft(cx))),
            );
        }
        if let Examined::Set(id) = &edit.source
            && let Some(state) = data
                .work
                .iter()
                .find(|item| &item.id == id)
                .map(|item| item.state)
        {
            let actions: &[(&'static str, &'static str, SetAction)] = match state {
                WorkItemState::Archived => &[
                    ("stages-restore", labels::STAGES_RESTORE, SetAction::Restore),
                    (
                        "stages-move-to-drafts",
                        labels::STAGES_MOVE_TO_DRAFTS,
                        SetAction::MoveToDrafts,
                    ),
                ],
                _ => &[
                    (
                        "stages-move-to-drafts",
                        labels::STAGES_MOVE_TO_DRAFTS,
                        SetAction::MoveToDrafts,
                    ),
                    ("stages-archive", labels::STAGES_ARCHIVE, SetAction::Archive),
                ],
            };
            for &(id, label, action) in actions {
                footer = footer.child(
                    Button::new(id)
                        .label(label)
                        .outline()
                        .disabled(self.stages.busy || edit.dirty)
                        .on_click(cx.listener(move |page, _, _, cx| page.change_examined_set(action, cx))),
                );
            }
        }
        footer = footer.child(div().flex_1());
        if self.stages.busy {
            footer = footer.child(layout::loading_line(labels::STAGES_SAVING, cx));
        } else if let Some(error) = &self.stages.error {
            footer = footer.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        footer
            .child(self.stages_link_menu(data, &edit, cx))
            .child(
                Button::new("stages-cancel")
                    .label(labels::STAGES_CANCEL)
                    .outline()
                    .disabled(self.stages.busy || !edit.dirty)
                    .on_click(cx.listener(|page, _, _, cx| {
                        // Dropping the working copy rebuilds it from what is stored on the next render.
                        page.stages.edit = None;
                        page.stages.error = None;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("stages-save")
                    .label(labels::STAGES_SAVE)
                    .primary()
                    .disabled(!can_save)
                    .on_click(cx.listener(|page, _, _, cx| page.save_examined_set(None, cx))),
            )
    }

    fn examined_payload(&self) -> Option<StagePayload> {
        let edit = self.stages.edit.as_ref()?;
        let (name, stages) = edit.shapes.get(edit.shape)?;
        Some(StagePayload {
            payload_version: ROOM_PAYLOAD_VERSION,
            name: name.clone(),
            stages: stages.iter().map(|stage| stage.step.clone()).collect(),
        })
    }

    fn save_examined_set(&mut self, project_id: Option<String>, cx: &mut Context<Self>) {
        let (Some(edit), Some(payload)) = (&self.stages.edit, self.examined_payload()) else {
            return;
        };
        let (draft_id, work_item_id) = match &edit.source {
            // A draft that revises a saved set (one moved to drafts, or a researcher's revision) saves into it.
            Examined::Draft(id) => (
                uuid::Uuid::parse_str(id).ok(),
                self.data
                    .data
                    .as_ref()
                    .and_then(|data| data.as_ref().ok())
                    .and_then(|data| drafts(data).into_iter().find(|draft| &draft.id == id))
                    .and_then(|draft| draft.work_item_id.as_deref())
                    .and_then(|item| uuid::Uuid::parse_str(item).ok()),
            ),
            Examined::Set(id) => (None, uuid::Uuid::parse_str(id).ok()),
        };
        let input = SaveStageSetInput {
            draft_id,
            work_item_id,
            payload: SetPayload::Stages(payload),
            project_id,
        };
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        let requests = domains.requests.clone();
        self.run_set_write(&domains, cx, async move {
            dispatch_save_stage_set(&requests, input)
                .await
                .map(|output| Some(output.work_item_id))
        });
    }

    fn dismiss_examined_draft(&mut self, cx: &mut Context<Self>) {
        let Some(Examined::Draft(id)) = self.stages.examined.clone() else {
            return;
        };
        let Ok(draft_id) = uuid::Uuid::parse_str(&id) else {
            return;
        };
        self.run_stages_action(cx, move |service| {
            Box::pin(async move {
                service
                    .dismiss_stage_draft(DismissStageDraftInput { draft_id })
                    .await
                    .map(|_| None)
            })
        });
    }

    /// Move the examined set to drafts, archive it or restore it; moving opens its new draft.
    fn change_examined_set(&mut self, action: SetAction, cx: &mut Context<Self>) {
        let Some(Examined::Set(id)) = self.stages.examined.clone() else {
            return;
        };
        let (Ok(work_item_id), Some(domains)) = (uuid::Uuid::parse_str(&id), self.data.domains.clone()) else {
            return;
        };
        let requests = domains.requests.clone();
        self.stages.busy = true;
        self.stages.error = None;
        let spawned = domains.runtime.spawn(async move {
            match action {
                SetAction::MoveToDrafts => {
                    dispatch_move_stage_set_to_drafts(&requests, MoveStageSetToDraftsInput { work_item_id })
                        .await
                        .map(|output| Some(Examined::Draft(output.draft.id)))
                }
                SetAction::Archive => dispatch_archive_stage_set(&requests, ArchiveStageSetInput { work_item_id })
                    .await
                    .map(|_| Some(Examined::Set(id))),
                SetAction::Restore => dispatch_restore_stage_set(&requests, RestoreStageSetInput { work_item_id })
                    .await
                    .map(|_| Some(Examined::Set(id))),
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = spawned.await;
            let _ = weak.update(cx, |page, cx| {
                page.stages.busy = false;
                match result {
                    Ok(Ok(examined)) => {
                        page.stages.edit = None;
                        page.stages.awaiting = examined.clone();
                        page.stages.examined = examined;
                    }
                    Ok(Err(error)) => page.stages.error = Some(error.to_string()),
                    Err(_) => page.stages.error = Some(labels::STAGES_SAVE_FAILED.to_owned()),
                }
                page.refresh_floor_after_write(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn link_examined_set(&mut self, item: String, project_id: String, revision: i64, cx: &mut Context<Self>) {
        let Ok(work_item_id) = uuid::Uuid::parse_str(&item) else {
            return;
        };
        self.run_stages_action(cx, move |service| {
            Box::pin(async move {
                service
                    .link_work(LinkWorkInput {
                        work_item_id,
                        project_id,
                        revision,
                    })
                    .await
                    .map(|_| None)
            })
        });
    }

    /// Run one privileged Workshop action; a returned set id becomes the examined set.
    fn run_stages_action(
        &mut self,
        cx: &mut Context<Self>,
        action: impl FnOnce(
            std::sync::Arc<dyn hades::workshop::WorkshopSudoService>,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<Option<uuid::Uuid>, hades::workshop::WorkshopError>> + Send>,
        > + Send
        + 'static,
    ) {
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.stages.error = Some(labels::STAGES_SAVE_FAILED.to_owned());
            cx.notify();
            return;
        };
        self.run_set_write(&domains, cx, async move { action(service).await });
    }

    fn run_set_write(
        &mut self,
        domains: &DomainServices,
        cx: &mut Context<Self>,
        write: impl Future<Output = Result<Option<Uuid>, WorkshopError>> + Send + 'static,
    ) {
        self.stages.busy = true;
        self.stages.error = None;
        let spawned = domains.runtime.spawn(write);
        cx.spawn(async move |weak, cx| {
            let result = spawned.await;
            let _ = weak.update(cx, |page, cx| {
                page.stages.busy = false;
                match result {
                    Ok(Ok(Some(item))) => {
                        let saved = Examined::Set(item.to_string());
                        page.stages.examined = Some(saved.clone());
                        page.stages.awaiting = Some(saved);
                        if let Some(edit) = &mut page.stages.edit {
                            edit.dirty = false;
                        }
                    }
                    Ok(Ok(None)) => page.stages.edit = None,
                    Ok(Err(error)) => page.stages.error = Some(error.to_string()),
                    Err(_) => page.stages.error = Some(labels::STAGES_SAVE_FAILED.to_owned()),
                }
                page.refresh_floor_after_write(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
