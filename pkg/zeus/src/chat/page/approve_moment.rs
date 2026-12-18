//! The moment after the about bar's Approve: only the band between the info bar and the status bar
//! moves. The chat slides up; the filling yak slides down while the next phase starts, then the next
//! phase's chat or a Bill celebration takes its place. The yak fills only from store and bridge facts.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aves::flow::GraphNode;
use corv::DiscussSessionId;
use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, ElementId, IntoElement, ParentElement as _, SharedString,
    Styled as _, Task, Window, div, px, relative,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _};

use hades::ticket::{
    ChildSource, EntryStatus, InteractiveSessionState, MergeBackState, SequenceDefinition, TicketDetail, TicketId,
    TicketReadView, TicketStageDetail, TicketState,
};
use hades::user::BillScene;

use super::ChatPage;
use {
    crate::application::overlays::coordinator::overlay_transition_easing, crate::components::BILL_SCENES,
    crate::components::Button, crate::components::bill_art_path, crate::components::moment::StepFailure,
    crate::components::moment::StepSpinner, crate::components::moment::StepState,
    crate::components::moment::bill_moment, crate::components::moment::step_screen, crate::labels::chat as labels,
};

/// Whatever leaves slides up quickly; whatever arrives slides down a little slower.
const EXIT: Duration = Duration::from_millis(220);
const ENTER: Duration = Duration::from_millis(360);

/// What fills the band.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    Chat(DiscussSessionId),
    Wait,
    Celebrate,
}

/// Why Bill is celebrating.
#[derive(Clone)]
enum Celebration {
    Done { ticket: String, phases: usize },
    Working { phase: String },
}

/// One Approve's moment, held until the band shows a chat again.
pub(super) struct ApproveMoment {
    ticket: TicketId,
    /// The chat whose band slid away; Dismiss returns to it.
    previous: DiscussSessionId,
    /// The ticket entry after the approved gate.
    next: usize,
    layer: Layer,
    leaving: Option<Layer>,
    generation: u64,
    scene: BillScene,
    celebration: Option<Celebration>,
    failure: Option<String>,
    progress: Option<Progress>,
    returning: bool,
    /// The next phase's chat, once its session is known.
    next_session: Option<DiscussSessionId>,
    /// The conversations list was asked for again so the next phase's chat can be shown.
    sessions_requested: bool,
    /// The next phase waits on workspace setup approval.
    setup_due: bool,
    /// The setup approval dialog was opened once for this wait; reopening is left to the button.
    setup_opened: bool,
    _settle: Option<Task<()>>,
}

/// The node kind of a flow step that runs a chat session.
const INTERACTIVE_KIND: &str = "YachInteractiveSession";

/// Whether a pinned flow runs a chat session somewhere in its graph.
fn has_interactive_node(node: &GraphNode) -> bool {
    match node {
        GraphNode::Leaf { node } => node.node_kind.as_str() == INTERACTIVE_KIND,
        GraphNode::AlwaysSucceed { child } => has_interactive_node(child),
        GraphNode::Sequence { children }
        | GraphNode::Selector { children }
        | GraphNode::Fallback { children }
        | GraphNode::Parallel { children, .. } => children.iter().any(has_interactive_node),
    }
}

/// How far the next phase has come, read from the store and the bridge.
#[derive(Clone, PartialEq, Eq)]
struct Progress {
    name: String,
    chat: bool,
    started: bool,
    ready: Option<DiscussSessionId>,
    failed: bool,
    setup_due: bool,
}

impl ChatPage {
    /// Starts the moment once Approve returned: a finished ticket celebrates at once; otherwise the yak
    /// fills while the next phase starts.
    pub(in crate::chat) fn begin_moment(
        &mut self,
        view: &TicketReadView,
        stage: u32,
        previous: DiscussSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(approved) = view
            .ticket
            .entries
            .iter()
            .position(|entry| entry.stage_number == stage)
        else {
            return;
        };
        let next = approved + 1;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.subsec_nanos() as usize);
        let mut moment = ApproveMoment {
            ticket: view.ticket.id.clone(),
            previous,
            next,
            layer: Layer::Chat(previous),
            leaving: None,
            generation: 0,
            scene: BILL_SCENES[nanos % BILL_SCENES.len()],
            celebration: None,
            failure: None,
            progress: None,
            returning: true,
            next_session: None,
            sessions_requested: false,
            setup_due: false,
            setup_opened: false,
            _settle: None,
        };
        let approved = &view.ticket.entries[approved];
        let returns_to_branch = matches!(&approved.definition, SequenceDefinition::Stage { stage }
            if stage.merge_back.as_ref().is_some_and(|config| config.enabled) && !approved.definition.user_workspace());
        let target = if next >= view.ticket.entries.len() && !returns_to_branch {
            moment.celebration = Some(Celebration::Done {
                ticket: view.ticket.title.clone(),
                phases: view.ticket.entries.len(),
            });
            Layer::Celebrate
        } else {
            Layer::Wait
        };
        self.approve_moment = Some(moment);
        self.slide_to(target, cx);
        self.advance_moment(cx);
    }

    /// Reads the next phase's progress and moves the band on when a step completes.
    pub(super) fn advance_moment(&mut self, cx: &mut Context<Self>) {
        let Some(moment) = self.approve_moment.as_ref() else {
            return;
        };
        if moment.layer != Layer::Wait || moment.failure.is_some() {
            return;
        }
        let Some(domains) = self.workshop_domains.as_ref() else {
            return;
        };
        let detail = domains.store.held_ticket_detail(&moment.ticket);
        let summary = detail
            .is_none()
            .then(|| domains.store.ticket(&moment.ticket))
            .flatten();
        let Some(view) = detail
            .as_ref()
            .map(|detail| &detail.view)
            .or_else(|| summary.as_ref().map(|stored| &stored.view))
        else {
            return;
        };
        let merge_back = detail
            .as_deref()
            .and_then(|detail| Self::moment_merge_back(detail, moment.next));
        let progress = self.moment_progress(view);
        let returning = merge_back.is_some() || progress.is_none();
        let wait_changed = moment.returning != returning || moment.progress != progress;
        if let Some(moment) = self.approve_moment.as_mut() {
            moment.returning = returning;
            moment.progress = progress;
        }
        if let Some(facts) = merge_back {
            if facts.merge_back_state == Some(MergeBackState::FailedPreserved) {
                let why = facts
                    .merge_back_refusal_reason
                    .as_deref()
                    .unwrap_or(crate::labels::ticket::MB_FAILED);
                if let Some(moment) = self.approve_moment.as_mut() {
                    moment.failure = Some(why.to_owned());
                }
                cx.notify();
                return;
            }
            if facts.merge_back_state == Some(MergeBackState::Running)
                && let Some(session) = facts.merge_back_session_id
            {
                if let Some(info) = self.session_info(session).cloned() {
                    if let Some(moment) = self.approve_moment.as_mut() {
                        moment.next_session = Some(session);
                    }
                    self.open_tab(session, cx);
                    self.select_session(info, cx);
                    self.slide_to(Layer::Chat(session), cx);
                } else if let Some(moment) = self.approve_moment.as_mut()
                    && !std::mem::replace(&mut moment.sessions_requested, true)
                {
                    self.load_sessions(cx);
                }
                if wait_changed {
                    cx.notify();
                }
                return;
            }
        }
        let Some(moment) = self.approve_moment.as_ref() else {
            return;
        };
        if moment.next >= view.ticket.entries.len() && matches!(view.ticket.state, TicketState::Closed { .. }) {
            if let Some(moment) = self.approve_moment.as_mut() {
                moment.celebration = Some(Celebration::Done {
                    ticket: view.ticket.title.clone(),
                    phases: view.ticket.entries.len(),
                });
            }
            self.slide_to(Layer::Celebrate, cx);
            return;
        }
        let Some(progress) = moment.progress.clone() else {
            if wait_changed {
                cx.notify();
            }
            return;
        };
        let failure = progress.failed.then(|| {
            crate::labels::ticket::current_fact(view.current_fact.text, view.current_fact.instruction_uncertain)
        });
        if let Some(moment) = self.approve_moment.as_mut() {
            moment.failure = failure;
            moment.next_session = progress.ready;
            moment.setup_due = progress.setup_due;
            if !progress.setup_due {
                moment.setup_opened = false;
            }
        }
        if progress.failed || !progress.started {
            if wait_changed {
                cx.notify();
            }
            return;
        }
        if !progress.chat {
            if let Some(moment) = self.approve_moment.as_mut() {
                moment.celebration = Some(Celebration::Working { phase: progress.name });
            }
            self.slide_to(Layer::Celebrate, cx);
            return;
        }
        if let Some(session) = progress
            .ready
            .filter(|session| self.session_info(*session).is_some())
        {
            let previous = self.approve_moment.as_ref().map(|moment| moment.previous);
            if let Some(previous) = previous {
                self.replace_tab(previous, session, cx);
            }
            self.slide_to(Layer::Chat(session), cx);
        } else {
            // A new phase's chat joins the conversations list once the store re-reads it.
            let ask = progress.ready.is_some()
                && self
                    .approve_moment
                    .as_mut()
                    .is_some_and(|moment| !std::mem::replace(&mut moment.sessions_requested, true));
            if ask {
                self.load_sessions(cx);
            }
            if wait_changed {
                cx.notify();
            }
        }
    }

    fn moment_merge_back(detail: &TicketDetail, next: usize) -> Option<&TicketStageDetail> {
        let approved = detail.view.ticket.entries.get(next.checked_sub(1)?)?;
        detail
            .stages
            .as_ref()?
            .iter()
            .find(|facts| facts.stage_number == approved.stage_number && facts.merge_back_fenced)
    }

    fn moment_progress(&self, view: &TicketReadView) -> Option<Progress> {
        let moment = self.approve_moment.as_ref()?;
        let entry = view.ticket.entries.get(moment.next)?;
        let child = match &entry.definition {
            SequenceDefinition::Stage { stage } => &stage.child,
            SequenceDefinition::Publication { child, .. } => child.as_ref(),
        };
        let chat = entry.session_id.is_some()
            || match child {
                ChildSource::Interactive { .. } => true,
                ChildSource::Pinned { definition, .. } => has_interactive_node(&definition.graph.root),
                ChildSource::Referenced { .. } | ChildSource::Agent { .. } => false,
            };
        let started = !matches!(entry.status, EntryStatus::Upcoming | EntryStatus::LaunchFailed);
        let ready = entry.session_id.filter(|session| {
            matches!(entry.session_state, Some(InteractiveSessionState::Ready))
                || self
                    .session_facts
                    .get(session)
                    .is_some_and(|facts| facts.usable)
        });
        Some(Progress {
            name: entry.definition.step_name(entry.stage_number),
            chat,
            started,
            ready,
            failed: entry.status == EntryStatus::LaunchFailed,
            setup_due: view.ticket.setup_approval_due() && entry.stage_number == view.ticket.current_stage,
        })
    }

    /// Opens the workspace setup approval for the next phase; approving it launches that phase.
    fn open_moment_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(moment) = self.approve_moment.as_mut() else {
            return;
        };
        moment.setup_opened = true;
        let ticket = moment.ticket.clone();
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        let Some(stored) = domains.store.ticket(&ticket) else {
            return;
        };
        crate::project::workspace_setup::open(window, cx, domains, stored.view.ticket.project_id, Some(ticket));
    }

    /// Slides the shown layer up and `target` down from above; a chat layer ends the moment once it lands.
    fn slide_to(&mut self, target: Layer, cx: &mut Context<Self>) {
        let reduced = cx.reduce_motion();
        let Some(moment) = self.approve_moment.as_mut() else {
            return;
        };
        if moment.layer == target {
            return;
        }
        moment.leaving = Some(moment.layer);
        moment.layer = target;
        moment.generation = moment.generation.wrapping_add(1);
        let generation = moment.generation;
        let settle = if reduced { Duration::ZERO } else { ENTER };
        moment._settle = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(settle).await;
            let _ = page.update(cx, |page, cx| {
                let Some(moment) = page.approve_moment.as_mut() else {
                    return;
                };
                if moment.generation != generation {
                    return;
                }
                moment.leaving = None;
                if matches!(moment.layer, Layer::Chat(_)) {
                    page.approve_moment = None;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The band for the shown chat while a moment runs, or `None` when the chat draws as usual.
    pub(super) fn moment_band(
        &mut self,
        shown: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // A next phase waiting on setup approval asks for it once, as Start does elsewhere.
        if self
            .approve_moment
            .as_mut()
            .is_some_and(|moment| moment.setup_due && !std::mem::replace(&mut moment.setup_opened, true))
        {
            cx.defer_in(window, |this, window, cx| this.open_moment_setup(window, cx));
        }
        let moment = self.approve_moment.as_ref()?;
        let owned = moment.previous == shown || moment.next_session == Some(shown);
        if !owned {
            return None;
        }
        let (layer, leaving, generation) = (moment.layer, moment.leaving, moment.generation);
        let reduced = cx.reduce_motion();
        let arriving = self.moment_layer(layer, window, cx);
        let arriving = div()
            .absolute()
            .left_0()
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .child(arriving);
        let arriving = if leaving.is_none() {
            arriving.into_any_element()
        } else if reduced {
            arriving
                .with_animation(
                    ElementId::Integer(generation * 2),
                    Animation::new(ENTER),
                    |layer, progress| layer.opacity(progress),
                )
                .into_any_element()
        } else {
            arriving
                .with_animation(
                    ElementId::Integer(generation * 2),
                    Animation::new(ENTER).with_easing(overlay_transition_easing),
                    |layer, progress| layer.top(relative(progress - 1.0)),
                )
                .into_any_element()
        };
        let leaving = leaving.map(|layer| {
            let element = div()
                .absolute()
                .left_0()
                .w_full()
                .h_full()
                .flex()
                .flex_col()
                .child(self.moment_layer(layer, window, cx));
            let animation = Animation::new(EXIT).with_easing(|progress: f32| progress * progress * progress);
            if reduced {
                element
                    .with_animation(
                        ElementId::Integer(generation * 2 + 1),
                        Animation::new(EXIT),
                        |layer, progress| layer.opacity(1.0 - progress),
                    )
                    .into_any_element()
            } else {
                element
                    .with_animation(ElementId::Integer(generation * 2 + 1), animation, |layer, progress| {
                        layer.top(relative(-progress))
                    })
                    .into_any_element()
            }
        });
        Some(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .children(leaving)
                .child(arriving)
                .into_any_element(),
        )
    }

    fn moment_layer(&mut self, layer: Layer, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match layer {
            Layer::Chat(session) => self.render_session(session, window, cx).0,
            Layer::Wait => self.render_moment_wait(cx),
            Layer::Celebrate => self.render_moment_celebration(cx),
        }
    }

    fn render_moment_wait(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(moment) = self.approve_moment.as_ref() else {
            return div().into_any_element();
        };
        let failure = moment.failure.clone();
        let setup_due = moment.setup_due;
        let progress = moment.progress.as_ref();
        let name = progress.map_or("", |progress| progress.name.as_str());
        let chat = progress.is_some_and(|progress| progress.chat);
        let reached = [
            true,
            progress.is_some_and(|progress| progress.started),
            progress.is_some_and(|progress| progress.ready.is_some()),
        ];
        let returning = moment.returning;
        let labels_in_order = [
            labels::MOMENT_STEP_GATE,
            if returning {
                labels::MOMENT_STEP_RETURN
            } else {
                labels::MOMENT_STEP_PHASE
            },
            labels::MOMENT_STEP_SESSION,
        ];
        let count = if chat { 3 } else { 2 };
        let current = reached[..count]
            .iter()
            .position(|done| !done)
            .unwrap_or(count);
        let steps: Vec<(SharedString, StepState)> = labels_in_order[..count]
            .iter()
            .enumerate()
            .map(|(index, label)| {
                let state = if index < current {
                    StepState::Done
                } else if index == current && failure.is_some() {
                    StepState::Failed
                } else if index == current {
                    StepState::Current
                } else {
                    StepState::Upcoming
                };
                (SharedString::from(*label), state)
            })
            .collect();
        let line = div()
            .text_color(cx.theme().muted_foreground)
            .child(labels::moment_step_line(labels_in_order[current.min(count - 1)]))
            .into_any_element();
        let setup = setup_due.then(|| StepFailure {
            what: crate::labels::project_view::SETUP_APPROVAL_TITLE.into(),
            why: SharedString::default(),
            action: Button::new("chat-moment-approve-setup")
                .primary()
                .label(crate::labels::project_view::SETUP_APPROVE_SETUP)
                .on_click(cx.listener(|this, _, window, cx| this.open_moment_setup(window, cx)))
                .into_any_element(),
        });
        let failure = failure.map(|why| StepFailure {
            what: if returning {
                crate::labels::ticket::MB_FAILED
            } else {
                labels::MOMENT_LAUNCH_FAILED
            }
            .into(),
            why: why.into(),
            action: Button::new("chat-moment-failed-dismiss")
                .outline()
                .label(labels::MOMENT_DISMISS)
                .on_click(cx.listener(|this, _, _, cx| this.dismiss_moment(cx)))
                .into_any_element(),
        });
        let spinner = if failure.is_some() || setup.is_some() {
            StepSpinner::Progress(px(160.0))
        } else {
            StepSpinner::Waiting {
                size: px(160.0),
                reduce_motion: cx.reduce_motion(),
            }
        };
        step_screen(
            spinner,
            if returning {
                labels::MOMENT_STEP_RETURN.into()
            } else {
                labels::moment_getting_ready(name).into()
            },
            line,
            failure.or(setup),
            &steps,
            cx,
        )
        .size_full()
        .into_any_element()
    }

    fn render_moment_celebration(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(moment) = self.approve_moment.as_ref() else {
            return div().into_any_element();
        };
        let (title, line) = match &moment.celebration {
            Some(Celebration::Done { ticket, phases }) => {
                (labels::moment_done(ticket), Some(labels::moment_phases(*phases).into()))
            }
            Some(Celebration::Working { phase }) => (labels::moment_working(phase), None),
            None => (String::new(), None),
        };
        let previous = moment.previous;
        let actions = [
            Button::new("chat-moment-dismiss")
                .primary()
                .label(labels::MOMENT_DISMISS)
                .on_click(cx.listener(|this, _, _, cx| this.dismiss_moment(cx)))
                .into_any_element(),
            Button::new("chat-moment-close-tab")
                .outline()
                .label(labels::MOMENT_CLOSE_TAB)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.approve_moment = None;
                    this.close_tab(previous, cx);
                }))
                .into_any_element(),
        ];
        bill_moment(bill_art_path(moment.scene), title.into(), line, actions, cx).into_any_element()
    }

    /// Slides the previous chat back down; its session stays open with the provider.
    fn dismiss_moment(&mut self, cx: &mut Context<Self>) {
        let Some(previous) = self.approve_moment.as_ref().map(|moment| moment.previous) else {
            return;
        };
        self.slide_to(Layer::Chat(previous), cx);
    }
}
