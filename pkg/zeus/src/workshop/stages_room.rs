//! The Workshop's Stages room: the library of stage sets and drafts, the set being examined, and the
//! stage workspace. The first visit is a single box that starts the conversation.

use std::{collections::BTreeMap, future::Future};

use crate::application::shell::services::DomainServices;
use crate::components::{layout, library};
use aves::flow::{FlowNodeId, GraphNode};
use corv::DiscussConfigOption;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    popover::Popover,
    scroll::ScrollableElement as _,
    select::{SearchableVec, SelectEvent, SelectState},
    switch::Switch,
};

use super::data::{SessionAgent, WorkshopData};
use super::{WorkshopPage, WorkshopPageEvent};
use crate::components::model_menu::{ModelSelect, OptionChoice, model_menu};
use crate::components::project_picker::ProjectChoice;
use hades::gate::GatePolicySelection;
use hades::tasks::StageTaskSetup;
use hades::ticket::{CapabilitySubject, InteractiveConfig, MergeBackConfig, ProjectId, StageWorkspace};
use hades::user::WorkshopRoom;
use hades::workshop::{
    ArchiveStageSetInput, DismissStageDraftInput, LinkWorkInput, MoveStageSetToDraftsInput, PublicationStep,
    ROOM_PAYLOAD_VERSION, RestoreStageSetInput, RoomPayload, SaveStageSetInput, SetPayload, StageDraftRow,
    StagePayload, StageStep, TrialStatus, UnlinkWorkInput, WorkItemRow, WorkItemState, WorkshopError,
    dispatch_archive_stage_set, dispatch_move_stage_set_to_drafts, dispatch_restore_stage_set, dispatch_save_stage_set,
    trial_supports_acceptance,
};
use uuid::Uuid;
use {
    crate::application::theme, crate::components::Button, crate::components::Icon, crate::labels::workshop as labels,
};
use {
    crate::components::marks::MarkSize, crate::components::marks::MarkState, crate::components::marks::line_gate,
    crate::components::marks::line_join, crate::components::marks::line_mark, crate::components::marks::line_point,
    crate::components::marks::stage_line, crate::components::marks::stage_pill,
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
    Response,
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

/// Set or clear the saved response on an interactive step.
fn set_session_response(node: &mut GraphNode, id: FlowNodeId, response_id: Option<Uuid>) -> bool {
    match node {
        GraphNode::Leaf { node } if node.id() == id => {
            let Ok(mut config) = serde_json::from_value::<InteractiveConfig>(node.configuration.clone()) else {
                return false;
            };
            config.response_id = response_id;
            match serde_json::to_value(config) {
                Ok(value) => {
                    node.configuration = value;
                    true
                }
                Err(_) => false,
            }
        }
        GraphNode::Leaf { .. } => false,
        GraphNode::AlwaysSucceed { child } => set_session_response(child, id, response_id),
        GraphNode::Sequence { children }
        | GraphNode::Selector { children }
        | GraphNode::Fallback { children }
        | GraphNode::Parallel { children, .. } => children
            .iter_mut()
            .any(|child| set_session_response(child, id, response_id)),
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
    /// Each shape's closing publication, carried through unchanged when the set is saved.
    publications: Vec<Option<PublicationStep>>,
    shape: usize,
    stage: usize,
    dirty: bool,
}

struct MergeBackInputs {
    key: (Examined, i64, usize, usize),
    commands: Entity<EditorState>,
    prompt: Entity<EditorState>,
    recovery_selects: Option<PreparationSelects>,
    _commands_events: Subscription,
    _prompt_events: Subscription,
}

struct GateQuestionInput {
    key: (Examined, i64, usize, usize, bool),
    input: Entity<InputState>,
    _events: Subscription,
}

struct PreparationSelects {
    provider: String,
    agent: String,
    options: Vec<DiscussConfigOption>,
    selects: Vec<ModelSelect<Option<String>>>,
    _events: Vec<Subscription>,
}

fn preparation_option_select(
    option: &DiscussConfigOption,
    selected: &Option<String>,
    window: &mut Window,
    cx: &mut Context<WorkshopPage>,
) -> Entity<SelectState<SearchableVec<OptionChoice<Option<String>>>>> {
    let mut choices = vec![OptionChoice {
        value: None,
        label: labels::STAGES_COMMIT_OPTION_DEFAULT.into(),
    }];
    choices.extend(option.options.iter().map(|item| OptionChoice {
        value: Some(item.value.clone()),
        label: item.label.clone().into(),
    }));
    if let Some(value) = selected
        && !choices.iter().any(|choice| &choice.value == selected)
    {
        choices.push(OptionChoice {
            value: selected.clone(),
            label: value.clone().into(),
        });
    }
    cx.new(|cx| {
        let mut state = SelectState::new(SearchableVec::new(choices), None, window, cx).searchable(true);
        state.set_selected_value(selected, window, cx);
        state
    })
}

#[derive(Default)]
pub(super) struct StagesRoom {
    filter: Option<WorkItemState>,
    examined: Option<Examined>,
    edit: Option<Edit>,
    /// The interactive step whose agent menu is open, by position in the selected phase.
    agent_menu_open: Option<usize>,
    response_menu_open: Option<usize>,
    merge_back_inputs: Option<MergeBackInputs>,
    gate_question: Option<GateQuestionInput>,
    preparation_menu: Option<String>,
    merge_back_open: bool,
    recovery_tab: bool,
    /// The open setting row in the phase card; `None` leaves every row closed.
    open_setting: Option<PhaseSetting>,
    input: Option<Entity<InputState>>,
    /// The examined set's name, edited in place in its header; it writes into the working copy.
    name: Option<(Entity<InputState>, Subscription)>,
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
                GatePolicySelection::Quorum { policy_id, .. } => Some(policy_id.clone()),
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

/// A phase card's menu item: open the set and change its state.
fn set_menu_item(
    label: &'static str,
    disabled: bool,
    target: &gpui::WeakEntity<WorkshopPage>,
    examined: &Examined,
    action: SetAction,
) -> library::MenuEntry {
    let (target, examined) = (target.clone(), examined.clone());
    library::MenuEntry::new(label, move |_, cx| {
        let _ = target.update(cx, |page, cx| {
            page.examine(examined.clone(), cx);
            page.change_examined_set(action, cx);
        });
    })
    .disabled(disabled)
}

/// A draft's Remove: dismisses it, unless a write is already running.
fn draft_remove(target: &gpui::WeakEntity<WorkshopPage>, examined: &Examined) -> library::ItemAction {
    let (target, examined) = (target.clone(), examined.clone());
    library::ItemAction::offered(move |_, cx| {
        let _ = target.update(cx, |page, cx| {
            if !page.stages.busy {
                page.examine(examined.clone(), cx);
                page.dismiss_examined_draft(cx);
            }
        });
    })
}

/// A set's or draft's Rename: opens it with the cursor in its name.
fn set_rename(target: &gpui::WeakEntity<WorkshopPage>, examined: &Examined) -> library::ItemAction {
    let (target, examined) = (target.clone(), examined.clone());
    library::ItemAction::offered(move |window, cx| {
        let _ = target.update(cx, |page, cx| page.rename_stage_set(examined.clone(), window, cx));
    })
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

fn workspace_agent_name(choice: &SessionAgent) -> &str {
    match &choice.subject {
        Some(CapabilitySubject::Agent(name) | CapabilitySubject::Team(name)) => name,
        None => "",
    }
}

fn workspace_editor(editor: &Entity<EditorState>, disabled: bool, cx: &App) -> Editor {
    Editor::new(editor)
        .h((cx.theme().mono_font_size * 18.0 + px(16.0)) * 2.0)
        .w_full()
        .disabled(disabled)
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

/// The phase's flow ending in its gate, on the shared stage line: each step a flow pill with its kind under it.
pub(super) fn stage_diagram(node: &GraphNode, gate: &GatePolicySelection, cx: &Context<WorkshopPage>) -> Stateful<Div> {
    let size = MarkSize::Large;
    let caption = gate_label(gate);
    let mark = line_mark(
        "stage-diagram-gate",
        line_gate(MarkState::Waiting, size, cx),
        caption,
        false,
        cx,
    );
    stage_line("stages-diagram-scroll")
        .child(stage_graph(node, cx))
        .child(line_join(false, size, cx))
        .child(line_point(mark, Some((caption.into(), MarkState::Waiting)), cx))
}

pub(super) fn stage_graph(node: &GraphNode, cx: &Context<WorkshopPage>) -> Div {
    let size = MarkSize::Large;
    let muted = cx.theme().muted_foreground;
    match node {
        GraphNode::Leaf { node } => line_point(
            stage_pill(node.label(), MarkState::Waiting, size, cx),
            Some((
                labels::node_kind_name(node.node_kind.as_str()).into(),
                MarkState::Waiting,
            )),
            cx,
        ),
        GraphNode::AlwaysSucceed { child } => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(labels::STAGES_CONTINUES),
            )
            .child(stage_graph(child, cx)),
        GraphNode::Sequence { children } => {
            let mut row = div().flex().items_start();
            for (index, child) in children.iter().enumerate() {
                if index > 0 {
                    row = row.child(line_join(false, size, cx));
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
            let mut branches = div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_xs().text_color(muted).child(caption));
            for child in children {
                branches = branches.child(stage_graph(child, cx));
            }
            branches
        }
    }
}

impl WorkshopPage {
    pub(super) fn render_stages_room(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let data = match self.data.data.clone() {
            None => return div().child(layout::loading_line(labels::FLOOR_LOADING, cx)),
            Some(Err(())) => return self.floor_failure(WorkshopRoom::Stages, cx),
            Some(Ok(data)) => data,
        };
        self.sync_stages_edit(&data);
        self.sync_stages_name(window, cx);
        self.sync_gate_question(window, cx);
        self.sync_merge_back_inputs(window, cx);
        self.sync_preparation_selects(&data, window, cx);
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
        let Some((sidebar, actions)) = self.stages_library(&data, cx) else {
            return div();
        };
        div()
            .h_full()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(library::frame(sidebar, self.stages_examined(&data, actions, cx), cx))
    }

    fn sync_gate_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.stages.edit else {
            self.stages.gate_question = None;
            return;
        };
        let Some(stage) = edit
            .shapes
            .get(edit.shape)
            .and_then(|(_, stages)| stages.get(edit.stage))
        else {
            self.stages.gate_question = None;
            return;
        };
        let question = match &stage.step.gate {
            GatePolicySelection::Quorum { question, .. } => question.clone(),
            GatePolicySelection::UserOpen => None,
        };
        let key = (
            edit.source.clone(),
            edit.stamp,
            edit.shape,
            edit.stage,
            matches!(stage.step.gate, GatePolicySelection::Quorum { .. }),
        );
        if self
            .stages
            .gate_question
            .as_ref()
            .is_some_and(|input| input.key == key)
        {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(labels::STAGES_GATE_QUESTION_HINT));
        input.update(cx, |state, cx| {
            state.set_value(question.unwrap_or_default(), window, cx)
        });
        let index = edit.stage;
        let events = cx.subscribe(&input, move |page: &mut Self, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = state.read(cx).value().to_string();
                page.edit_stage(index, cx, |stage| {
                    if let GatePolicySelection::Quorum { question, .. } = &mut stage.step.gate {
                        *question = Some(value);
                    }
                });
            }
        });
        self.stages.gate_question = Some(GateQuestionInput {
            key,
            input,
            _events: events,
        });
    }

    fn sync_merge_back_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.stages.edit else {
            self.stages.merge_back_inputs = None;
            return;
        };
        let Some(stage) = edit
            .shapes
            .get(edit.shape)
            .and_then(|(_, stages)| stages.get(edit.stage))
        else {
            self.stages.merge_back_inputs = None;
            return;
        };
        let key = (edit.source.clone(), edit.stamp, edit.shape, edit.stage);
        if self
            .stages
            .merge_back_inputs
            .as_ref()
            .is_some_and(|inputs| inputs.key == key)
        {
            return;
        }
        let commands_value = stage
            .step
            .merge_back
            .as_ref()
            .map_or_else(String::new, |config| config.commands.join("\n"));
        let prompt_value = stage
            .step
            .merge_back
            .as_ref()
            .map_or_else(String::new, |config| config.prompt.clone());
        let commands = cx.new(|cx| EditorState::new(window, cx).language("bash"));
        let prompt = cx.new(|cx| EditorState::new(window, cx).language("markdown"));
        commands.update(cx, |state, cx| state.set_value(commands_value, window, cx));
        prompt.update(cx, |state, cx| state.set_value(prompt_value, window, cx));
        let index = edit.stage;
        let commands_events = cx.subscribe(&commands, move |page: &mut Self, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = state.read(cx).value().to_string();
                page.edit_stage(index, cx, |stage| {
                    if let Some(config) = &mut stage.step.merge_back {
                        config.commands = value.lines().map(str::to_owned).collect();
                    }
                });
            }
        });
        let prompt_events = cx.subscribe(&prompt, move |page: &mut Self, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = state.read(cx).value().to_string();
                page.edit_stage(index, cx, |stage| {
                    if let Some(config) = &mut stage.step.merge_back {
                        config.prompt = value;
                    }
                });
            }
        });
        self.stages.merge_back_inputs = Some(MergeBackInputs {
            key,
            commands,
            prompt,
            recovery_selects: None,
            _commands_events: commands_events,
            _prompt_events: prompt_events,
        });
    }

    fn sync_preparation_selects(&mut self, data: &WorkshopData, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inputs) = &mut self.stages.merge_back_inputs else {
            return;
        };
        let (_, _, _, index) = inputs.key;
        let Some(step) = self
            .stages
            .edit
            .as_ref()
            .and_then(|edit| Some(&edit.shapes.get(edit.shape)?.1.get(index)?.step))
        else {
            return;
        };
        Self::sync_workspace_selects(data, step, index, &mut inputs.recovery_selects, window, cx);
    }

    fn sync_workspace_selects(
        data: &WorkshopData,
        step: &StageStep,
        index: usize,
        retained: &mut Option<PreparationSelects>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choice = step
            .merge_back
            .as_ref()
            .filter(|config| config.enabled)
            .map(|config| (&config.provider, &config.agent, &config.config_overrides));
        let Some((provider, agent, overrides, options)) = choice.and_then(|(provider, agent, overrides)| {
            Some((
                provider,
                agent,
                overrides,
                data.preparation_options.get(provider)?.as_ref().ok()?,
            ))
        }) else {
            *retained = None;
            return;
        };
        if retained.as_ref().is_some_and(|current| {
            current.provider == *provider && current.agent == *agent && current.options == *options
        }) {
            return;
        }
        let (selects, events) = options
            .iter()
            .filter(|option| !option.options.is_empty())
            .map(|option| {
                let selected = overrides.get(&option.id).cloned();
                let state = preparation_option_select(option, &selected, window, cx);
                let id = option.id.clone();
                let event = cx.subscribe(
                    &state,
                    move |page, _, event: &SelectEvent<SearchableVec<OptionChoice<Option<String>>>>, cx| {
                        if let SelectEvent::Confirm(Some(value)) = event {
                            page.edit_stage(index, cx, |stage| {
                                let overrides = stage
                                    .step
                                    .merge_back
                                    .as_mut()
                                    .map(|config| &mut config.config_overrides);
                                if let Some(overrides) = overrides {
                                    if let Some(value) = value {
                                        overrides.insert(id.clone(), value.clone());
                                    } else {
                                        overrides.remove(&id);
                                    }
                                }
                            });
                        }
                    },
                );
                ((option.id.clone(), option.name.clone(), state), event)
            })
            .unzip();
        *retained = Some(PreparationSelects {
            provider: provider.clone(),
            agent: agent.clone(),
            options: options.clone(),
            selects,
            _events: events,
        });
    }

    /// The header's name field follows the working copy's name, and typing in it renames the copy.
    fn sync_stages_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = match &self.stages.name {
            Some((name, _)) => name.clone(),
            None => {
                let name = cx.new(|cx| InputState::new(window, cx));
                let events = cx.subscribe(&name, |page: &mut Self, state, event: &InputEvent, cx| {
                    if !matches!(event, InputEvent::Change) {
                        return;
                    }
                    let value = state.read(cx).value().to_string();
                    if let Some(edit) = &mut page.stages.edit
                        && let Some((name, _)) = edit.shapes.get_mut(edit.shape)
                        && *name != value
                    {
                        *name = value;
                        edit.dirty = true;
                        cx.notify();
                    }
                });
                self.stages.name = Some((name.clone(), events));
                name
            }
        };
        let current = self
            .stages
            .edit
            .as_ref()
            .and_then(|edit| edit.shapes.get(edit.shape))
            .map(|(name, _)| name.clone());
        if let Some(current) = current
            && name.read(cx).value().as_ref() != current
        {
            name.update(cx, |name, cx| name.set_value(current, window, cx));
        }
    }

    /// Opens the set and puts the cursor in its name.
    fn rename_stage_set(&mut self, examined: Examined, window: &mut Window, cx: &mut Context<Self>) {
        self.examine(examined, cx);
        if let Some((name, _)) = &self.stages.name {
            library::focus_name(name, window, cx);
        }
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
        let (stamp, payloads): (i64, Vec<&StagePayload>) = match &examined {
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
                            SetPayload::Stages(payload) => payload,
                        })
                        .collect(),
                )
            }
            Examined::Set(id) => {
                let Some((item, payload)) = sets.iter().find(|(item, _)| &item.id == id) else {
                    return;
                };
                (item.current_revision, vec![*payload])
            }
        };
        let keep = self
            .stages
            .edit
            .as_ref()
            .is_some_and(|edit| edit.source == examined && (edit.dirty || edit.stamp == stamp));
        if !keep {
            let shapes: Vec<_> = payloads
                .iter()
                .map(|payload| edit_stages(payload))
                .collect();
            let publications = payloads
                .iter()
                .map(|payload| payload.publication.clone())
                .collect();
            self.stages.merge_back_inputs = None;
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
                publications,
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
            self.stages.open_setting = None;
            self.stages.error = None;
            self.refresh_floor(cx);
        }
        cx.notify();
    }

    /// Every phase set in one list: saved ones, then drafts, then archived ones, each with its state as a pill.
    /// The Phases sidebar, and the examined set's card actions for its header.
    fn stages_library(
        &self,
        data: &WorkshopData,
        cx: &mut Context<Self>,
    ) -> Option<(library::Sidebar, Option<library::ItemActions>)> {
        let search = self.library_search()?;
        let query = search.read(cx).value().trim().to_lowercase();
        let mut matches = 0;
        let mut rows = div().flex().flex_col();
        let mut cards = self.library_cards();
        let filter = self.stages.filter;
        let busy = self.stages.busy;
        let add_set = |cards: &mut library::Cards,
                       item: &WorkItemRow,
                       payload: &StagePayload,
                       pill: library::CardPill,
                       cx: &mut Context<Self>| {
            let examined = Examined::Set(item.id.clone());
            let selected = self.stages.examined.as_ref() == Some(&examined);
            let name = payload.name.clone();
            let meta = labels::stage_shape(payload.stages.len());
            let key = ["set-", &item.id].concat();
            if filter.is_some_and(|state| state != item.state)
                || (!payload.name.to_lowercase().contains(&query) && !meta.to_lowercase().contains(&query))
            {
                cards.hidden(key);
                return false;
            }
            let actions: &'static [(&'static str, SetAction)] = match item.state {
                WorkItemState::Archived => &[
                    (labels::STAGES_RESTORE, SetAction::Restore),
                    (labels::STAGES_MOVE_TO_DRAFTS, SetAction::MoveToDrafts),
                ],
                _ => &[
                    (labels::STAGES_MOVE_TO_DRAFTS, SetAction::MoveToDrafts),
                    (labels::STAGES_ARCHIVE, SetAction::Archive),
                ],
            };
            // A set with unsaved edits keeps its state until they are saved or cancelled.
            let locked = busy || (selected && self.stages.edit.as_ref().is_some_and(|edit| edit.dirty));
            let target = cx.weak_entity();
            let open = examined.clone();
            // A saved set is archived rather than removed, so Archive stands in its menu instead of Remove.
            let menu = library::CardMenu::new(set_rename(&target, &examined), library::ItemAction::NotOffered).more(
                actions
                    .iter()
                    .map(|&(label, action)| set_menu_item(label, locked, &target, &examined, action))
                    .collect(),
            );
            cards.push(
                key.clone(),
                payload.name.clone(),
                library::workshop_card(
                    gpui::ElementId::Name(key.into()),
                    name,
                    meta,
                    selected,
                    pill,
                    // The pill says Live or Archived, so the mark stays uncoloured.
                    (library::CardIcon::yach(), super::rooms::revision_date(item)),
                    cx,
                ),
                cx.listener(move |page, _, _, cx| page.examine(open.clone(), cx)),
                menu,
            );
            true
        };
        for (item, payload) in sets_in(data, WorkItemState::Active) {
            let pill = library::pill(labels::STAGES_STATE_LIVE, library::PillTone::Blue, cx);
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
                    library::pill(labels::STAGES_STATE_DRAFT, library::PillTone::Yellow, cx),
                )
            } else {
                (
                    labels::STAGES_DRAFTING,
                    library::pill(labels::STAGES_STATE_DRAFTING, library::PillTone::Cyan, cx),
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
            let target = cx.weak_entity();
            let open = examined.clone();
            cards.push(
                key.clone(),
                title,
                library::workshop_card(
                    gpui::ElementId::Name(key.into()),
                    name,
                    meta,
                    selected,
                    pill,
                    (library::CardIcon::yach(), draft.updated_at.checked_mul(1000)),
                    cx,
                ),
                cx.listener(move |page, _, _, cx| page.examine(open.clone(), cx)),
                library::CardMenu::new(set_rename(&target, &examined), draft_remove(&target, &examined)),
            );
        }
        for (item, payload) in sets_in(data, WorkItemState::Archived) {
            let pill = library::pill(labels::STAGES_STATE_ARCHIVED, library::PillTone::Orange, cx);
            if add_set(&mut cards, item, payload, pill, cx) {
                matches += 1;
            }
        }
        if phase_set_count(data) == 0 {
            rows = rows.child(div().px_3().py_2().child(labels::STAGES_LIBRARY_EMPTY));
        } else if matches == 0 {
            rows = rows.child(library::list_note(labels::LIBRARY_NO_MATCHES, cx));
        }
        let actions = self.stages.examined.as_ref().and_then(|examined| {
            let key = match examined {
                Examined::Set(id) => ["set-", id].concat(),
                Examined::Draft(id) => ["draft-", id].concat(),
            };
            cards.actions(&key)
        });
        let rows = cards.render(rows, cx);
        let sidebar = library::sidebar_with(
            "stages-library-scroll",
            labels::PHASES,
            // Phase sets are drafted with Vera, so New only points to her chat.
            library::new_button_elsewhere("stages-new", labels::STAGES_NEW_ACTION, labels::STAGES_NEW_WITH_VERA),
            Input::new(search),
            Some(&self.stages_filter(cx)),
            rows,
            cx,
        );
        Some((sidebar, actions))
    }

    fn stages_filter(&self, cx: &mut Context<Self>) -> library::LibrarySwitch {
        let options = [
            (None, labels::PHASES_FILTER_ALL),
            (Some(WorkItemState::Drafted), labels::STAGES_STATE_DRAFT),
            (Some(WorkItemState::Active), labels::STAGES_STATE_LIVE),
            (Some(WorkItemState::Archived), labels::STAGES_STATE_ARCHIVED),
        ];
        let target = cx.weak_entity();
        library::LibrarySwitch {
            id: "stages-state-filter",
            segments: options.iter().map(|(_, label)| *label).collect(),
            current: options
                .iter()
                .position(|(state, _)| *state == self.stages.filter)
                .unwrap_or_default(),
            on_select: std::rc::Rc::new(move |index, _, cx| {
                let Some(&(state, _)) = options.get(index) else { return };
                let _ = target.update(cx, |page, cx| {
                    page.stages.filter = state;
                    cx.notify();
                });
            }),
        }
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

    fn stages_examined(
        &mut self,
        data: &WorkshopData,
        actions: Option<library::ItemActions>,
        cx: &mut Context<Self>,
    ) -> library::Detail {
        let mut pane = library::panel().flex_1().min_w_0().min_h_0();
        let (Some(edit), Some(actions)) = (&self.stages.edit, actions) else {
            return library::empty_detail(labels::STAGES_SELECT, cx);
        };
        let Some((name, stages)) = edit.shapes.get(edit.shape) else {
            return library::empty_detail_with(layout::loading_line(labels::STAGES_DRAFTING, cx));
        };
        let drafting = match &edit.source {
            Examined::Draft(id) => !drafts(data)
                .iter()
                .any(|draft| &draft.id == id && draft.ready),
            Examined::Set(_) => false,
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
        let trial = self.stages_trial_action(data, edit, cx);
        // The header repeats the set's card: its uncoloured mark, name, phase count and state pill.
        let pill = match &edit.source {
            Examined::Draft(_) if drafting => library::pill(labels::STAGES_STATE_DRAFTING, library::PillTone::Cyan, cx),
            Examined::Draft(_) => library::pill(labels::STAGES_STATE_DRAFT, library::PillTone::Yellow, cx),
            Examined::Set(id)
                if data
                    .work
                    .iter()
                    .any(|item| &item.id == id && item.state == WorkItemState::Archived) =>
            {
                library::pill(labels::STAGES_STATE_ARCHIVED, library::PillTone::Orange, cx)
            }
            Examined::Set(_) => library::pill(labels::STAGES_STATE_LIVE, library::PillTone::Blue, cx),
        };
        let header = library::DetailHeader::new(
            library::CardIcon::yach(),
            name.clone(),
            labels::stage_shape(stages.len()),
        )
        .pill(pill)
        .control(shapes)
        .actions(actions);
        let header = match &self.stages.name {
            Some((name, _)) => header.name(name),
            None => header,
        };
        // Flat sections on rules: the phase track, the chosen phase's steps with its order controls, its settings.
        let stages_section = library::section(
            labels::STAGES,
            None::<Div>,
            self.stages_map(
                stages,
                edit.publications.get(edit.shape).and_then(Option::as_ref),
                edit.stage,
                drafting,
                cx,
            ),
            cx,
        );
        let mut card = div()
            .id("stages-phase-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(28.0));
        if let Some(stage) = stages.get(edit.stage) {
            let diagram = stage_diagram(&stage.step.child.graph.root, &stage.step.gate, cx);
            card = card
                .child(library::section(
                    labels::stage_card_title(edit.stage + 1, &step_name(&stage.step)),
                    Some(self.stages_controls(edit.stage, stages.len(), cx)),
                    diagram,
                    cx,
                ))
                .child(self.stages_settings(data, stage, edit.stage, cx));
        } else if let Some(publication) = edit.publications.get(edit.shape).and_then(Option::as_ref) {
            let title = publication
                .name
                .clone()
                .unwrap_or_else(|| labels::PUBLICATION.to_owned());
            card = card.child(library::section(
                title,
                None::<Div>,
                stage_line("stages-publication-scroll").child(stage_graph(&publication.child.graph.root, cx)),
                cx,
            ));
        }
        pane = pane.child(stages_section).child(card);
        let mut footer = self.stages_footer(data, cx);
        if let Some(trial) = trial {
            footer = footer.custom(trial);
        }
        library::detail_fill(header, pane, footer, cx)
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
                .outline()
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

    /// The Projects flyup rows for the examined set: its links, plus every project its tasks can run in.
    fn phase_project_choices(
        &mut self,
        data: &WorkshopData,
        edit: &Edit,
        cx: &mut Context<Self>,
    ) -> Vec<ProjectChoice> {
        let setups = edit
            .shapes
            .get(edit.shape)
            .map(|(_, stages)| stages.iter().map(|stage| stage.step.task.clone()).collect())
            .unwrap_or_default();
        let item = match &edit.source {
            Examined::Draft(id) | Examined::Set(id) => id.clone(),
        };
        let eligible = self.task_eligible_projects((item.clone(), edit.stamp, edit.shape), setups, &data.projects, cx);
        super::link_choices(data, &item, |project| {
            eligible
                .as_ref()
                .is_some_and(|ids| ids.contains(&ProjectId(project.id.clone())))
        })
    }

    /// Applies the examined set to a project, or removes it; a draft is saved and linked in one step.
    pub(super) fn toggle_phase_project(&mut self, project: String, on: bool, cx: &mut Context<Self>) {
        let Some(edit) = self.stages.edit.clone() else {
            return;
        };
        match (&edit.source, on) {
            (Examined::Draft(_), true) => self.save_examined_set(Some(project), cx),
            (Examined::Set(item), true) => self.link_examined_set(item.clone(), project, edit.stamp, cx),
            (Examined::Set(item), false) => {
                let Some(link_id) = self
                    .data
                    .data
                    .as_ref()
                    .and_then(|data| data.as_ref().ok())
                    .and_then(|data| super::active_link(data, item, &project))
                    .and_then(|link| uuid::Uuid::parse_str(&link.id).ok())
                else {
                    return;
                };
                self.run_stages_action(cx, move |service| {
                    Box::pin(async move {
                        service
                            .unlink_work(UnlinkWorkInput { link_id })
                            .await
                            .map(|_| None)
                    })
                });
            }
            (Examined::Draft(_), false) => {}
        }
    }

    /// The set's phases on the shared stage line: each phase's flow joined to its gate, the open phase ringed.
    fn stages_map(
        &self,
        stages: &[EditStage],
        publication: Option<&PublicationStep>,
        selected: usize,
        drafting: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let size = MarkSize::Large;
        let mut strip = stage_line("stages-strip-scroll");
        for (index, stage) in stages.iter().enumerate() {
            if index > 0 {
                strip = strip.child(line_join(false, size, cx));
            }
            let flow = line_mark(
                ("stage-box", index),
                stage_pill(&step_name(&stage.step), MarkState::Waiting, size, cx),
                labels::stage_number(index + 1, gate_label(&stage.step.gate)),
                index == selected,
                cx,
            )
            .on_click(cx.listener(move |page, _, _, cx| {
                if let Some(edit) = &mut page.stages.edit
                    && edit.stage != index
                {
                    edit.stage = index;
                    page.stages.open_setting = None;
                }
                cx.notify();
            }));
            let gate = line_mark(
                ("stage-gate", index),
                line_gate(MarkState::Waiting, size, cx),
                gate_label(&stage.step.gate),
                false,
                cx,
            );
            strip = strip
                .child(line_point(flow, None, cx))
                .child(line_join(false, size, cx))
                .child(line_point(gate, None, cx));
        }
        if let Some(publication) = publication {
            // The set's end mark: the publication flow, with no gate after it; selecting it shows its steps.
            let index = stages.len();
            let name = publication
                .name
                .clone()
                .unwrap_or_else(|| crate::labels::tickets_ui::PUBLISH_MARK.to_owned());
            let mark = line_mark(
                "stage-publication",
                stage_pill(&name, MarkState::Waiting, size, cx),
                labels::PUBLICATION,
                selected == index,
                cx,
            )
            .on_click(cx.listener(move |page, _, _, cx| {
                if let Some(edit) = &mut page.stages.edit {
                    edit.stage = index;
                    page.stages.open_setting = None;
                }
                cx.notify();
            }));
            strip = strip
                .child(line_join(false, size, cx))
                .child(line_point(mark, None, cx));
        }
        if drafting {
            strip = strip
                .child(line_join(false, size, cx))
                .child(layout::loading_line(labels::STAGES_DRAFTING, cx));
        }
        div()
            .min_w_0()
            .child(strip.pb(px(12.0)).overflow_x_scrollbar())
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
                    .small()
                    .disabled(self.stages.busy || index == 0)
                    .on_click(cx.listener(move |page, _, _, cx| page.move_stage(index, index - 1, cx))),
            )
            .child(
                Button::new("stage-right")
                    .label(labels::STAGES_MOVE_RIGHT)
                    .outline()
                    .small()
                    .disabled(self.stages.busy || index + 1 >= count)
                    .on_click(cx.listener(move |page, _, _, cx| page.move_stage(index, index + 1, cx))),
            )
            .child(
                Button::new("stage-remove")
                    .label(labels::STAGES_REMOVE)
                    .outline()
                    .small()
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

    /// One saved-response picker for each interactive step.
    fn stages_response(
        &self,
        steps: &[(FlowNodeId, String, Option<InteractiveConfig>)],
        index: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let responses = self
            .data
            .domains
            .as_ref()
            .and_then(|domains| domains.store.saved_responses());
        let responses = match responses {
            Some(Ok(responses)) => responses,
            state => {
                let text = if state.is_none() {
                    labels::STAGES_RESPONSE_LOADING
                } else {
                    labels::STAGES_RESPONSE_UNAVAILABLE
                };
                return setting_body(labels::STAGES_RESPONSE_NOTE, [div().child(text)], cx);
            }
        };
        let options: Vec<_> = std::iter::once((None, labels::STAGES_RESPONSE_NONE.to_owned()))
            .chain(
                responses
                    .iter()
                    .map(|response| (Some(response.id), response.name.clone())),
            )
            .collect();
        let mut groups = Vec::new();
        for (position, (node_id, name, config)) in steps.iter().enumerate() {
            let selected = config.as_ref().and_then(|config| config.response_id);
            let current = options
                .iter()
                .find(|(id, _)| *id == selected)
                .map_or(labels::STAGES_RESPONSE_MISSING, |(_, name)| name.as_str())
                .to_owned();
            let options = options.clone();
            let node_id = *node_id;
            let target = cx.weak_entity();
            let open_target = target.clone();
            let menu = Popover::new(("stage-response-menu", position))
                .anchor(Anchor::TopLeft)
                .open(self.stages.response_menu_open == Some(position))
                .on_open_change(move |open, _, cx| {
                    let _ = open_target.update(cx, |page, cx| {
                        page.stages.response_menu_open = open.then_some(position);
                        cx.notify();
                    });
                })
                .trigger(
                    Button::new(("stage-response", position))
                        .label(current)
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
                    for (option, (id, name)) in options.iter().enumerate() {
                        let id = *id;
                        let target = target.clone();
                        menu = menu.child(
                            Button::new(("stage-response-option", option))
                                .label(name.clone())
                                .ghost()
                                .small()
                                .selected(id == selected)
                                .on_click(move |_, _, cx| {
                                    let _ = target.update(cx, |page, cx| {
                                        page.stages.response_menu_open = None;
                                        page.edit_stage(index, cx, |stage| {
                                            set_session_response(&mut stage.step.child.graph.root, node_id, id);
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
        setting_body(labels::STAGES_RESPONSE_NOTE, groups, cx)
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
            let responses = self
                .data
                .domains
                .as_ref()
                .and_then(|domains| domains.store.saved_responses());
            let summary = steps
                .iter()
                .map(|(_, _, config)| {
                    let Some(id) = config.as_ref().and_then(|config| config.response_id) else {
                        return labels::STAGES_RESPONSE_NONE.to_owned();
                    };
                    match &responses {
                        None => labels::STAGES_RESPONSE_LOADING.to_owned(),
                        Some(Err(())) => labels::STAGES_RESPONSE_UNAVAILABLE.to_owned(),
                        Some(Ok(responses)) => responses
                            .iter()
                            .find(|response| response.id == id)
                            .map_or_else(
                                || labels::STAGES_RESPONSE_MISSING.to_owned(),
                                |response| response.name.clone(),
                            ),
                    }
                })
                .collect::<Vec<_>>()
                .join(labels::LIST_SEPARATOR);
            rows.push((PhaseSetting::Response, labels::STAGES_RESPONSE, summary));
        }
        rows.push((
            PhaseSetting::Workspace,
            labels::STAGES_WORKSPACE,
            workspace_label(stage.step.workspace).to_owned(),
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
            PhaseSetting::Workbook,
            labels::WORKBOOK_PHASE,
            super::workbooks_room::phase_workbook_summary(
                stage.step.workbook.as_ref(),
                data.workbook_schemas.as_deref().unwrap_or_default(),
            ),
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
            labels::STAGES_REVIEWS,
            review_summary.to_owned(),
        ));
        rows.push((
            PhaseSetting::Gate,
            labels::STAGES_GATE,
            match &stage.step.gate {
                GatePolicySelection::Quorum {
                    question: Some(question),
                    ..
                } if !question.trim().is_empty() => {
                    [gate_label(&stage.step.gate), labels::LIST_SEPARATOR, question].concat()
                }
                gate => gate_label(gate).to_owned(),
            },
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
                    PhaseSetting::Response => self.stages_response(&steps, index, cx),
                    PhaseSetting::Workspace => self.stages_workspace(data, stage, index, cx),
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
        library::section(labels::STAGES_CONFIGURE, None::<Div>, list, cx)
    }

    fn stages_merge_back(&self, data: &WorkshopData, stage: &EditStage, index: usize, cx: &mut Context<Self>) -> Div {
        let enabled = stage
            .step
            .merge_back
            .as_ref()
            .is_some_and(|config| config.enabled);
        let toggle = Switch::new("stage-merge-back-enabled")
            .label(labels::STAGES_MERGE_BACK_ENABLED)
            .checked(enabled)
            .disabled(self.stages.busy)
            .on_change(cx.listener(move |page, checked: &bool, _, cx| {
                page.edit_stage(index, cx, |stage| {
                    let config = stage
                        .step
                        .merge_back
                        .get_or_insert_with(|| MergeBackConfig {
                            enabled: false,
                            interpreter: "sh".to_owned(),
                            commands: Vec::new(),
                            provider: String::new(),
                            agent: String::new(),
                            team_leader: false,
                            config_overrides: Default::default(),
                            prompt: String::new(),
                        });
                    config.enabled = *checked;
                });
                if *checked {
                    page.stages.merge_back_open = true;
                }
                cx.notify();
            }));
        let open = self.stages.merge_back_open;
        let disclosure = Button::new("merge-back-disclosure")
            .ghost()
            .small()
            .icon(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .accessibility_label(labels::STAGES_MERGE_BACK)
            .on_click(cx.listener(|page, _, _, cx| {
                page.stages.merge_back_open = !page.stages.merge_back_open;
                cx.notify();
            }));
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(layout::section_header_with(
                labels::STAGES_MERGE_BACK,
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(toggle)
                        .child(disclosure),
                ),
                cx,
            ));
        if !open || !enabled {
            return body;
        }
        let recovery = self.stages.recovery_tab;
        let target = cx.weak_entity();
        body = body.child(library::segmented(
            "merge-back-tab",
            [
                labels::STAGES_MERGE_BACK_COMMAND.into(),
                labels::STAGES_MERGE_BACK_PROMPT.into(),
            ],
            Some(usize::from(recovery)),
            false,
            move |tab, _, cx| {
                let _ = target.update(cx, |page, cx| {
                    page.stages.recovery_tab = *tab == 1;
                    cx.notify();
                });
            },
        ));
        if let Some(inputs) = &self.stages.merge_back_inputs {
            if recovery {
                body = body
                    .child(workspace_editor(&inputs.prompt, self.stages.busy, cx))
                    .child(self.merge_back_agent(data, stage, index, cx));
            } else {
                body = body
                    .child(setting_note(labels::STAGES_MERGE_BACK_CONTRACT, cx))
                    .child(workspace_editor(&inputs.commands, self.stages.busy, cx));
            }
        }
        body
    }

    fn merge_back_agent(&self, data: &WorkshopData, stage: &EditStage, index: usize, cx: &mut Context<Self>) -> Div {
        let selected = stage
            .step
            .merge_back
            .as_ref()
            .map(|config| (config.provider.as_str(), config.agent.as_str()));
        let picker = self.workspace_agent_picker(data, "merge-back", selected, cx, move |page, choice, cx| {
            page.edit_stage(index, cx, |stage| {
                if let Some(config) = &mut stage.step.merge_back {
                    let team = choice
                        .as_ref()
                        .is_some_and(|choice| matches!(&choice.subject, Some(CapabilitySubject::Team(_))));
                    let agent = choice.as_ref().map_or("", workspace_agent_name).to_owned();
                    let provider = choice.map_or_else(String::new, |choice| choice.provider);
                    if config.provider != provider || config.agent != agent {
                        config.config_overrides.clear();
                    }
                    config.team_leader = team;
                    config.agent = agent;
                    config.provider = provider;
                }
            });
        });
        let mut row = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap_2()
            .child(labels::STAGES_MERGE_BACK_AGENT)
            .child(picker);
        if let Some(config) = stage
            .step
            .merge_back
            .as_ref()
            .filter(|config| !config.provider.is_empty())
        {
            let selects = self
                .stages
                .merge_back_inputs
                .as_ref()
                .and_then(|inputs| inputs.recovery_selects.as_ref());
            row = row.child(self.workspace_provider_options(
                "recovery-model",
                data,
                &config.provider,
                &config.config_overrides,
                selects,
                cx,
            ));
        }
        row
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
            let selected = matches!(&stage.step.gate, GatePolicySelection::Quorum { policy_id: current, .. } if *current == policy_id);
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
                            let question = match &stage.step.gate {
                                GatePolicySelection::Quorum { question, .. } => question.clone(),
                                GatePolicySelection::UserOpen => None,
                            };
                            stage.step.gate = GatePolicySelection::Quorum {
                                policy_id,
                                question,
                                policy: None,
                            };
                        });
                    })),
            );
        }
        let empty = (!matches!(&data.quorum_policies, Ok(list) if !list.is_empty()) && stage.quorum.is_none())
            .then(|| labels::STAGES_NO_POLICIES.to_owned());
        let mut body = setting_body(labels::STAGES_GATE_NOTE, [choice_group(None, options, empty, cx)], cx);
        if matches!(stage.step.gate, GatePolicySelection::Quorum { .. })
            && let Some(question) = &self.stages.gate_question
        {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(labels::STAGES_GATE_QUESTION)
                    .child(Input::new(&question.input).disabled(self.stages.busy)),
            );
        }
        body
    }

    /// Where the selected phase's flow runs: a separate agent workspace, or the user's own project folder.
    fn stages_workspace(&self, data: &WorkshopData, stage: &EditStage, index: usize, cx: &mut Context<Self>) -> Div {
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
                        page.edit_stage(index, cx, |stage| {
                            stage.step.workspace = workspace;
                            if workspace == StageWorkspace::User {
                                stage.step.merge_back = None;
                                stage.step.commit_preparation = None;
                            }
                        });
                        page.stages.merge_back_inputs = None;
                        page.stages.preparation_menu = None;
                    })),
            );
        }
        setting_body(
            labels::STAGES_WORKSPACE_NOTE,
            [choice_group(None, options, None, cx)],
            cx,
        )
        .when(stage.step.workspace == StageWorkspace::Agent, |body| {
            body.child(self.stages_merge_back(data, stage, index, cx))
        })
    }

    fn workspace_agent_picker(
        &self,
        data: &WorkshopData,
        key: &str,
        selected: Option<(&str, &str)>,
        cx: &mut Context<Self>,
        select: impl Fn(&mut Self, Option<SessionAgent>, &mut Context<Self>) + 'static,
    ) -> Div {
        let catalog = data.session_agents.as_deref().unwrap_or_default();
        let current = match selected.filter(|(provider, _)| !provider.is_empty()) {
            Some((provider, agent)) => catalog
                .iter()
                .find(|entry| entry.provider == provider && workspace_agent_name(entry) == agent)
                .map_or_else(
                    || {
                        if agent.is_empty() {
                            labels::session_provider_default(provider)
                        } else {
                            labels::session_agent(agent, provider)
                        }
                    },
                    |entry| entry.label.clone(),
                ),
            None => labels::STAGES_COMMIT_DEFAULT.to_owned(),
        };
        let choices = std::iter::once((labels::STAGES_COMMIT_DEFAULT.to_owned(), None))
            .chain(
                catalog
                    .iter()
                    .cloned()
                    .map(|entry| (entry.label.clone(), Some(entry))),
            )
            .collect();
        div()
            .child(self.preparation_picker(key.to_owned(), current, choices, cx, select))
            .when(data.session_agents.is_err(), |body| {
                body.child(setting_note(labels::STAGES_AGENTS_UNAVAILABLE, cx))
            })
    }

    fn workspace_provider_options(
        &self,
        id: &'static str,
        data: &WorkshopData,
        provider: &str,
        overrides: &BTreeMap<String, String>,
        selects: Option<&PreparationSelects>,
        cx: &App,
    ) -> Div {
        let Some(Ok(options)) = data.preparation_options.get(provider) else {
            return setting_note(labels::STAGES_COMMIT_OPTIONS_UNAVAILABLE, cx);
        };
        let Some(selects) = selects.filter(|state| !state.selects.is_empty()) else {
            return div();
        };
        let current = |category: &str| {
            let option = options
                .iter()
                .find(|option| option.category == category || option.id == category)?;
            let value = overrides.get(&option.id)?;
            Some(
                option
                    .options
                    .iter()
                    .find(|item| &item.value == value)
                    .map_or(value.as_str(), |item| item.label.as_str()),
            )
        };
        let model = current("model");
        let effort = current("thought_level")
            .or_else(|| current("model_config"))
            .or_else(|| current("effort"));
        let trigger = if model.is_none() && effort.is_none() {
            labels::STAGES_COMMIT_OPTION_DEFAULT.to_owned()
        } else {
            crate::labels::chat::model_button(model, effort)
        };
        div().child(model_menu(
            id,
            trigger,
            selects.selects.clone(),
            false,
            self.stages.busy,
            false,
            false,
        ))
    }

    fn preparation_picker<T: Clone + 'static>(
        &self,
        key: String,
        current: String,
        choices: Vec<(String, T)>,
        cx: &mut Context<Self>,
        select: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
    ) -> Popover {
        let id = ["workspace-agent-", &key].concat();
        let target = cx.weak_entity();
        let open_target = target.clone();
        let open_key = key.clone();
        let select = std::rc::Rc::new(select);
        Popover::new(id)
            .anchor(Anchor::TopLeft)
            .open(self.stages.preparation_menu.as_deref() == Some(key.as_str()))
            .on_open_change(move |open, _, cx| {
                let _ = open_target.update(cx, |page, cx| {
                    if *open {
                        page.stages.preparation_menu = Some(open_key.clone());
                    } else if page.stages.preparation_menu.as_ref() == Some(&open_key) {
                        page.stages.preparation_menu = None;
                    }
                    cx.notify();
                });
            })
            .trigger(
                Button::new("preparation-picker")
                    .label(current.clone())
                    .outline()
                    .disabled(self.stages.busy),
            )
            .overlay_closable(true)
            .content(move |_, _, cx| {
                div()
                    .flex()
                    .flex_col()
                    .bg(cx.theme().popover)
                    .children(choices.iter().enumerate().map(|(i, (label, value))| {
                        let (select, target, value) = (select.clone(), target.clone(), value.clone());
                        Button::new(("preparation-choice", i))
                            .label(label.clone())
                            .ghost()
                            .small()
                            .selected(label == &current)
                            .on_click(move |_, _, cx| {
                                let _ = target.update(cx, |page, cx| {
                                    page.stages.preparation_menu = None;
                                    select(page, value.clone(), cx);
                                    cx.notify();
                                });
                            })
                    }))
                    .into_any_element()
            })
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
        self.stages.merge_back_inputs = None;
        self.stages.gate_question = None;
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

    fn stages_footer(&mut self, data: &WorkshopData, cx: &mut Context<Self>) -> library::DetailFooter {
        let Some(edit) = self.stages.edit.clone() else {
            return library::DetailFooter::disabled();
        };
        let Some((name, stages)) = edit.shapes.get(edit.shape) else {
            return library::DetailFooter::disabled();
        };
        let missing_question = stages.iter().any(|stage| {
            matches!(&stage.step.gate, GatePolicySelection::Quorum { question, .. }
                if question.as_deref().is_none_or(|value| value.trim().is_empty()))
        });
        let complete = !name.trim().is_empty() && !stages.is_empty() && !missing_question;
        let can_save = complete && !self.stages.busy && (edit.dirty || matches!(edit.source, Examined::Draft(_)));
        let mut footer = library::DetailFooter::new(
            library::cancel_button("stages-cancel")
                .disabled(self.stages.busy || !edit.dirty)
                .on_click(cx.listener(|page, _, _, cx| {
                    // Dropping the working copy rebuilds it from what is stored on the next render.
                    page.stages.edit = None;
                    page.stages.merge_back_inputs = None;
                    page.stages.gate_question = None;
                    page.stages.error = None;
                    cx.notify();
                })),
            library::save_button("stages-save")
                .disabled(!can_save)
                .on_click(cx.listener(|page, _, _, cx| page.save_examined_set(None, cx))),
        );
        if let Some(error) = self.stages.error.clone().filter(|_| !self.stages.busy) {
            footer = footer.error(error);
        } else if missing_question {
            footer = footer.error(labels::STAGES_GATE_QUESTION_REQUIRED.to_owned());
        }
        let busy = self.stages.busy || !complete || matches!(&edit.source, Examined::Set(_) if edit.dirty);
        let choices = self.phase_project_choices(data, &edit, cx);
        self.projects_footer(footer, choices, busy, cx)
    }

    fn examined_payload(&self) -> Option<StagePayload> {
        let edit = self.stages.edit.as_ref()?;
        let (name, stages) = edit.shapes.get(edit.shape)?;
        Some(StagePayload {
            payload_version: ROOM_PAYLOAD_VERSION,
            name: name.clone(),
            stages: stages.iter().map(|stage| stage.step.clone()).collect(),
            publication: edit.publications.get(edit.shape).cloned().flatten(),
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
                match service
                    .link_work(LinkWorkInput {
                        work_item_id,
                        project_id,
                        revision,
                    })
                    .await
                {
                    Ok(_) | Err(WorkshopError::AlreadyLinked) => Ok(None),
                    Err(error) => Err(error),
                }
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
