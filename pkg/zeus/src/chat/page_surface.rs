use crate::application::theme::mono_text;
use crate::chat::{
    builds_rail::BuildsRail,
    fullscreen::{FullscreenContent, FullscreenView},
    page::ChatPage,
    reading::AssistantReadingView,
    requests::{RequestsEvent, RequestsView},
    tasks_rail::TasksRail,
    transcript::TranscriptExpansion,
    workbook_rail::WorkbookRail,
};
use crate::components::fullscreen::FullscreenEvent;
use crate::components::reviews_rail::ReviewsRail;
use crate::settings::store::{AssistantReadingSettings, ReadingScope};
use aves::bus::BusRpcContext;
use corv::{DiscussSessionId, DiscussStreamEvent};
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, IntoElement, ParentElement as _, RenderOnce, SharedUri,
    Subscription, Task, Window, div, prelude::*, px,
};
use gpui_kit::component::{ActiveTheme as _, Selectable};
use hermes::DiscussBridge;
use std::{collections::HashMap, sync::Arc};
use tokio::{runtime::Handle, sync::watch};

use corv::DiscussSessionInfo;

pub(super) fn session_title(session: &DiscussSessionInfo) -> &str {
    if let Some(title) = session
        .display_title
        .as_deref()
        .filter(|title| !title.is_empty())
    {
        return title;
    }
    let title = session.session_name.as_str();
    if matches!(title, "Sonya" | "Sonya | Sonya") && session.team_leader_id.as_deref() == Some("chief-of-staff") {
        return crate::labels::session_names::CHIEF_OF_STAFF;
    }
    for researcher in [
        hades::user::Researcher::Phases,
        hades::user::Researcher::Context,
        hades::user::Researcher::Machines,
    ] {
        let name = researcher.stable_name();
        if title == name || title.split_once(" | ") == Some((name, name)) {
            return crate::labels::workshop::researcher_name(researcher);
        }
    }
    title
}

pub(super) struct SessionSurface {
    pub(super) builds: HashMap<DiscussSessionId, Entity<BuildsRail>>,
    pub(super) tasks: HashMap<DiscussSessionId, Entity<TasksRail>>,
    pub(super) workbooks: HashMap<DiscussSessionId, Entity<WorkbookRail>>,
    pub(super) reviews: HashMap<DiscussSessionId, Entity<ReviewsRail>>,
    /// The phase each open Tasks and Reviews panel shows, with that phase's name when it is not the
    /// conversation's own (picked from another flow on the track).
    pub(super) tasks_stage: HashMap<DiscussSessionId, (u32, Option<String>)>,
    pub(super) reviews_stage: HashMap<DiscussSessionId, (u32, Option<String>)>,
    bridge: DiscussBridge,
    runtime: Handle,
    requests: Option<Entity<RequestsView>>,
    _requests_events: Option<Subscription>,
    requests_snapshot: Option<(DiscussSessionId, Vec<Arc<DiscussStreamEvent>>)>,
    pub(super) fullscreen: Option<Entity<FullscreenView>>,
    _fullscreen_events: Option<Subscription>,
    focus_before_fullscreen: Option<FocusHandle>,
    pub(super) page_focus: FocusHandle,
    restore_fullscreen_focus: bool,
    pub(super) reading_view: Entity<AssistantReadingView>,
    pub(super) alternate_reading_view: Option<(ReadingScope, Entity<AssistantReadingView>)>,
    pub(super) reading_open: bool,
    pub(super) reading_scope: ReadingScope,
    pub(super) assistant_reading: AssistantReadingSettings,
    /// The reading settings' watch, handed to a ticket docked in the sidebar.
    pub(super) reading_receiver: watch::Receiver<AssistantReadingSettings>,
    pub(super) _assistant_reading_watch: Task<()>,
}

impl SessionSurface {
    pub(super) fn new(
        bridge: DiscussBridge,
        runtime: Handle,
        context: BusRpcContext,
        assistant_reading: watch::Receiver<AssistantReadingSettings>,
        scope: ReadingScope,
        cx: &mut Context<ChatPage>,
    ) -> Self {
        let settings = assistant_reading.borrow().clone();
        let reading_receiver = assistant_reading.clone();
        let reading_watch = assistant_reading.clone();
        let reading_runtime = runtime.clone();
        let reading_view = cx.new(|cx| AssistantReadingView::new(reading_runtime, context, reading_watch, scope, cx));
        let assistant_reading_watch = ChatPage::follow_reading(assistant_reading, cx);
        Self {
            builds: HashMap::new(),
            tasks: HashMap::new(),
            workbooks: HashMap::new(),
            reviews: HashMap::new(),
            tasks_stage: HashMap::new(),
            reviews_stage: HashMap::new(),
            bridge,
            runtime,
            requests: None,
            _requests_events: None,
            requests_snapshot: None,
            fullscreen: None,
            _fullscreen_events: None,
            focus_before_fullscreen: None,
            page_focus: cx.focus_handle(),
            restore_fullscreen_focus: false,
            reading_view,
            alternate_reading_view: None,
            reading_open: false,
            assistant_reading: settings,
            reading_receiver,
            reading_scope: scope,
            _assistant_reading_watch: assistant_reading_watch,
        }
    }

    pub(super) fn render_requests(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<ChatPage>,
    ) -> Entity<RequestsView> {
        let pending = self
            .bridge
            .session_snapshot(id)
            .ok()
            .flatten()
            .map(|session| session.pending)
            .unwrap_or_default();
        let changed = self
            .requests_snapshot
            .as_ref()
            .is_none_or(|(session, previous)| {
                *session != id
                    || previous.len() != pending.len()
                    || previous
                        .iter()
                        .zip(&pending)
                        .any(|(old, new)| !Arc::ptr_eq(old, new))
            });
        let view = if let Some(view) = self.requests.clone() {
            if changed {
                view.update(cx, |view, cx| view.update_pending(Some(id), &pending, window, cx));
            }
            view
        } else {
            let bridge = self.bridge.clone();
            let runtime = self.runtime.clone();
            let view = cx.new(|cx| RequestsView::new(bridge, runtime, Some(id), &pending, window, cx));
            self._requests_events = Some(cx.subscribe_in(
                &view,
                window,
                |page, _, RequestsEvent::Acknowledged { session_id, focus }, window, cx| {
                    if page.session_id == Some(*session_id)
                        && !page.panel_full
                        && (focus.contains_focused(window, cx) || window.focused(cx).is_none())
                    {
                        page.focus_selected_composer(window, cx);
                    }
                    cx.notify();
                },
            ));
            view
        };
        self.requests = Some(view.clone());
        self.requests_snapshot = Some((id, pending));
        view
    }

    pub(super) fn content_expansion(
        &mut self,
        session: DiscussSessionId,
        expansion: TranscriptExpansion,
        cx: &mut Context<ChatPage>,
    ) {
        let owner = match &expansion {
            TranscriptExpansion::Table { session, .. }
            | TranscriptExpansion::Image { session, .. }
            | TranscriptExpansion::Diagram { session, .. } => *session,
        };
        if owner != session {
            return;
        }
        let content = match expansion {
            TranscriptExpansion::Table { data, .. } => FullscreenContent::Table(data),
            TranscriptExpansion::Image { source, .. } => FullscreenContent::Image(SharedUri::from(source)),
            TranscriptExpansion::Diagram { image, .. } => FullscreenContent::Diagram(image),
        };
        self.open_fullscreen(content, cx);
    }

    fn open_fullscreen(&mut self, content: FullscreenContent, cx: &mut Context<ChatPage>) {
        let view = cx.new(|cx| FullscreenView::new(content, cx));
        self._fullscreen_events = Some(cx.subscribe(&view, |page, _, event, cx| match event {
            FullscreenEvent::Close => page.surface.close_fullscreen(cx),
        }));
        self.fullscreen = Some(view);
        cx.notify();
    }

    pub(super) fn close_fullscreen(&mut self, cx: &mut Context<ChatPage>) {
        self.fullscreen = None;
        self._fullscreen_events = None;
        self.restore_fullscreen_focus = true;
        cx.notify();
    }

    pub(super) fn fullscreen_for_render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<ChatPage>,
    ) -> Option<Entity<FullscreenView>> {
        if self.restore_fullscreen_focus {
            let focus = self
                .focus_before_fullscreen
                .take()
                .unwrap_or_else(|| self.page_focus.clone());
            window.focus(&focus, cx);
            self.restore_fullscreen_focus = false;
        }
        if self.fullscreen.is_none() {
            self.focus_before_fullscreen = window.focused(cx);
        }
        self.fullscreen.clone()
    }
}

/// The header mark of a Tasks or Reviews panel showing another phase than the conversation's own: that phase's
/// name in the code face, outlined in the selection colour, so the panel is not read as the current phase.
pub(super) fn phase_scope(stage: Option<&(u32, Option<String>)>, cx: &App) -> Option<AnyElement> {
    let name = stage?.1.clone()?;
    let theme = cx.theme();
    Some(
        div()
            .px(px(8.0))
            .py(px(1.0))
            .rounded(px(999.0))
            .border_1()
            .border_color(theme.primary)
            .text_size(px(12.0))
            .text_color(theme.primary)
            .child(mono_text(name))
            .into_any_element(),
    )
}

/// Another phase's flow on the track, as the trigger of its Tasks | Reviews menu.
#[derive(IntoElement)]
pub(super) struct FlowTrigger {
    pub(super) pill: AnyElement,
    pub(super) selected: bool,
}

impl Selectable for FlowTrigger {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl RenderOnce for FlowTrigger {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().cursor_pointer().child(self.pill)
    }
}
