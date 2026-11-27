use aves::coordination::InvitationRecord;
use aves::machine::MachineStatus;
use corv::SessionLaunchConfig;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, button::ButtonVariants as _};
use std::path::PathBuf;

use crate::components::machine_row;
use crate::components::sonya_bar::SonyaBar;
use hades::enclave::RootStatus;
use hades::project::{
    CanvasTab, EnsureMode, EnsureSonyaScopeSessionInput, ListSharingAcceptancesInput, ProjectFlyoverSection,
    ProjectSharingState, ReadProjectSharingInput, ScriptSurface, SonyaScope, dispatch_ensure_sonya_scope_session,
    dispatch_list_sharing_acceptances, dispatch_read_project_sharing,
};
use hades::ticket::ProjectId;
use hades::user::UserPublicIdentity;
use hermes::{DiscussBridge, Scope, UserUnit};
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::commands::CommandContext,
    crate::components::Button, crate::components::project_store::ProjectStore, crate::labels::project_view,
};
use {
    crate::project::canvas::host::ProjectCanvas, crate::project::canvas::host::ProjectCanvasEvent,
    crate::project::canvas::host::ProjectCanvasSource,
};

async fn read_sharing_network(
    domains: DomainServices,
    project_id: String,
) -> (Option<ProjectSharingState>, Option<Vec<InvitationRecord>>) {
    let store = domains.store;
    let sharing = store
        .query(Scope::Project, &project_id, "", |requests| {
            let project_id = project_id.clone();
            async move { dispatch_read_project_sharing(&requests, ReadProjectSharingInput { project_id }).await }
        })
        .await
        .ok()
        .map(|output| output.state.clone());
    let acceptances = store
        .query(Scope::Project, &project_id, "", |requests| {
            let project_id = project_id.clone();
            async move {
                dispatch_list_sharing_acceptances(&requests, ListSharingAcceptancesInput { project_id }).await
            }
        })
        .await
        .ok()
        .map(|output| output.acceptances.clone());
    (sharing, acceptances)
}

/// Stable identity reserved for the project flyover command.
pub(crate) const OPEN_PROJECT_FLYOVER_ID: &str = "yach.open-project-flyover";

/// Fixed native section order of the project flyover accordion.
const SECTIONS: [FlyoverSection; 6] = [
    FlyoverSection::Readiness,
    FlyoverSection::Changes,
    FlyoverSection::Machines,
    FlyoverSection::Actors,
    FlyoverSection::Network,
    FlyoverSection::Tasks,
];

/// Local selector for the six accordion sections; only four are script-driven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlyoverSection {
    Readiness,
    Changes,
    Machines,
    Actors,
    Network,
    Tasks,
}

impl FlyoverSection {
    fn title(self) -> &'static str {
        match self {
            Self::Readiness => project_view::FLYOVER_READINESS,
            Self::Changes => project_view::FLYOVER_CHANGES,
            Self::Machines => project_view::FLYOVER_MACHINES,
            Self::Actors => project_view::FLYOVER_ACTORS,
            Self::Network => project_view::FLYOVER_NETWORK,
            Self::Tasks => project_view::ROUTINES,
        }
    }
}

pub(crate) enum ProjectFlyoverEvent {
    DismissRequested,
    ExecuteCommand(&'static str, CommandContext),
    OpenManage(ProjectId),
}

/// Fixed project flyover frame around the retained section bodies.
pub(crate) struct ProjectFlyover {
    project_id: ProjectId,
    domains: DomainServices,
    title: Option<String>,
    failed: bool,
    generation: u64,
    open: FlyoverSection,
    machine: Option<MachineStatus>,
    root: Option<RootStatus>,
    certification: machine_row::CertificationFacts,
    public_identity: Option<UserPublicIdentity>,
    sharing: Option<ProjectSharingState>,
    acceptances: Option<Vec<InvitationRecord>>,
    readiness: Entity<ProjectCanvas>,
    changes: Entity<ProjectCanvas>,
    actors: Entity<ProjectCanvas>,
    tasks: Entity<ProjectCanvas>,
    sonya_bar: Entity<SonyaBar>,
    data_dir: Option<PathBuf>,
    /// Rendered inside a page's sidebar instead of as a full-height overlay.
    docked: bool,
    focus: FocusHandle,
    _events: Vec<Subscription>,
    _watch: Option<Subscription>,
    _identity_watch: Option<Subscription>,
}

impl EventEmitter<ProjectFlyoverEvent> for ProjectFlyover {}

impl ProjectFlyover {
    fn summary(&self, _section: FlyoverSection) -> &'static str {
        ""
    }

    pub(crate) fn new(
        project_id: ProjectId,
        domains: DomainServices,
        bridge: DiscussBridge,
        data_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sonya_bar = cx.new(|cx| SonyaBar::new(bridge, domains.runtime.clone(), window, cx));
        let (readiness, readiness_events) =
            Self::section_canvas(&project_id, &domains, ProjectFlyoverSection::Readiness, cx);
        let (changes, changes_events) = Self::section_canvas(&project_id, &domains, ProjectFlyoverSection::Changes, cx);
        let (actors, actors_events) = Self::section_canvas(&project_id, &domains, ProjectFlyoverSection::Actors, cx);
        let (tasks, tasks_events) = Self::section_canvas(&project_id, &domains, ProjectFlyoverSection::Tasks, cx);
        // The flyover follows its own project's unit of the store.
        let watch = ProjectStore::watch_project(&project_id.0, cx, |view: &mut Self, cx| view.refresh(cx));
        let mut view = Self {
            project_id,
            domains,
            title: None,
            failed: false,
            generation: 0,
            open: FlyoverSection::Readiness,
            machine: None,
            root: None,
            certification: machine_row::CertificationFacts::default(),
            public_identity: None,
            sharing: None,
            acceptances: None,
            readiness,
            changes,
            actors,
            tasks,
            sonya_bar,
            data_dir,
            docked: false,
            focus: cx.focus_handle(),
            _events: vec![readiness_events, changes_events, actors_events, tasks_events],
            _watch: watch,
            _identity_watch: ProjectStore::watch_user(UserUnit::PublicIdentity, cx, |view: &mut Self, cx| {
                view.public_identity = view
                    .domains
                    .store
                    .public_identity()
                    .and_then(Result::ok)
                    .map(|identity| identity.as_ref().clone());
                cx.notify();
            }),
        };
        view.refresh(cx);
        view
    }

    /// Creates one script-driven section canvas and retains its event subscription.
    fn section_canvas(
        project_id: &ProjectId,
        domains: &DomainServices,
        section: ProjectFlyoverSection,
        cx: &mut Context<Self>,
    ) -> (Entity<ProjectCanvas>, Subscription) {
        let canvas = cx.new(|_| {
            ProjectCanvas::new(
                project_id.clone(),
                domains.clone(),
                ProjectCanvasSource::Script {
                    tab: CanvasTab::Now,
                    surface: ScriptSurface::ProjectFlyover { section },
                },
            )
        });
        let subscription = cx.subscribe(&canvas, |view: &mut Self, _, event, cx| match event {
            ProjectCanvasEvent::ExecuteCommand(id, context) => {
                cx.emit(ProjectFlyoverEvent::ExecuteCommand(id, context.clone()))
            }
            ProjectCanvasEvent::AskSonya(text) => view
                .sonya_bar
                .update(cx, |bar, cx| bar.ask(text.clone(), cx)),
        });
        (canvas, subscription)
    }

    pub(crate) fn project_id(&self) -> &ProjectId {
        &self.project_id
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// Renders the panel inside a page's sidebar: no backdrop, no fixed width and no Sonya bar.
    pub(crate) fn dock(&mut self, cx: &mut Context<Self>) {
        self.docked = true;
        cx.notify();
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        for canvas in [&self.readiness, &self.changes, &self.actors, &self.tasks] {
            canvas.update(cx, |canvas, cx| canvas.refresh(cx));
        }
        self.sonya_bar.update(cx, |bar, cx| bar.bind(None, cx));
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.0.clone();
        let data_dir = self.data_dir.clone();
        let domains = self.domains.clone();
        let first_touch_provider = self
            .domains
            .store
            .user_state()
            .and_then(Result::ok)
            .and_then(|state| state.first_touch.selected_provider.clone());
        let public_identity = self
            .domains
            .store
            .public_identity()
            .and_then(Result::ok)
            .map(|identity| identity.as_ref().clone());
        let task = self.domains.runtime.spawn(async move {
            let project = domains.store.project(&project_id).await;
            let (sharing, acceptances) = read_sharing_network(domains.clone(), project_id.clone()).await;
            // A failed read clears the previous facts; absence is shown as unavailable, never as offline.
            let (machine, root) = machine_row::read_machine_facts(&domains).await;
            let certification = machine_row::read_certification(&domains).await;
            let session = if data_dir.is_some() {
                if let Some(provider) = first_touch_provider {
                    dispatch_ensure_sonya_scope_session(
                        &requests,
                        EnsureSonyaScopeSessionInput {
                            scope: SonyaScope::Project {
                                project_id: ProjectId(project_id),
                            },
                            mode: EnsureMode::Launch,
                            provider,
                            tooling: SessionLaunchConfig::default(),
                        },
                    )
                    .await
                    .ok()
                    .map(|output| output.session_id)
                } else {
                    None
                }
            } else {
                None
            };
            (
                project,
                session,
                machine,
                root,
                certification,
                public_identity,
                sharing,
                acceptances,
            )
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok((project, session, machine, root, certification, public_identity, sharing, acceptances)) => {
                        view.machine = machine;
                        view.root = root;
                        view.certification = certification;
                        view.public_identity = public_identity;
                        view.sharing = sharing;
                        view.acceptances = acceptances;
                        match project {
                            Ok(project) => {
                                view.title = Some(project.name);
                                view.failed = false;
                                view.sonya_bar.update(cx, |bar, cx| bar.bind(session, cx));
                            }
                            Err(_) => view.failed = true,
                        }
                    }
                    Err(_) => {
                        view.machine = None;
                        view.root = None;
                        view.certification = machine_row::CertificationFacts::default();
                        view.public_identity = None;
                        view.sharing = None;
                        view.acceptances = None;
                        view.failed = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Native body for a section; script-driven sections use their retained canvas.
    fn body(&self, section: FlyoverSection, cx: &mut Context<Self>) -> AnyElement {
        match section {
            FlyoverSection::Readiness => self.readiness.clone().into_any_element(),
            FlyoverSection::Changes => self.changes.clone().into_any_element(),
            FlyoverSection::Actors => self.actors.clone().into_any_element(),
            FlyoverSection::Tasks => self.tasks.clone().into_any_element(),
            FlyoverSection::Machines => self.machines_body(cx),
            FlyoverSection::Network => self.network_body(cx),
        }
    }

    /// Local machine identity and admitted peers from the last successful status read.
    fn machines_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let project_id = self.project_id.clone();
        let identity = match &self.public_identity {
            Some(identity) => div()
                .flex()
                .flex_col()
                .gap_1()
                .child(identity.display_name.as_deref().map_or_else(
                    || project_view::PUBLIC_NAME_UNAVAILABLE.to_owned(),
                    project_view::public_name,
                ))
                .child(identity.user_id.as_ref().map_or_else(
                    || project_view::PUBLIC_ID_UNAVAILABLE.to_owned(),
                    |id| project_view::public_id(&project_view::key_hex(&id.0)),
                )),
            None => div().child(project_view::PUBLIC_IDENTITY_UNAVAILABLE),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(machine_row::machine_rows(
                self.machine.as_ref(),
                self.root.as_ref(),
                &self.certification,
                None,
                None,
                cx,
            ))
            .child(identity)
            .child(
                Button::new("flyover-pair-machine")
                    .label(project_view::PAIR_ANOTHER_MACHINE)
                    .ghost()
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(ProjectFlyoverEvent::OpenManage(project_id.clone()))),
                    ),
            )
            .into_any_element()
    }

    /// This machine's key and admitted peers; trust is never presented as liveness.
    fn network_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let context = CommandContext::Project(self.project_id.clone());
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(machine_row::network_rows(
                self.machine.as_ref(),
                self.root.as_ref(),
                &self.certification,
            ))
            .child(project_view::ticket_share::NETWORK_SHARING_ACTIVITY)
            .child(
                Button::new("flyover-manage-sharing")
                    .label(project_view::OPEN_TERRAIN_COMMAND)
                    .text()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectFlyoverEvent::ExecuteCommand(
                            "yach.project.open-terrain",
                            context.clone(),
                        ));
                    })),
            );
        match &self.sharing {
            None => body = body.child(project_view::ticket_share::NETWORK_SHARING_UNAVAILABLE),
            Some(ProjectSharingState::Disabled) => {
                body = body.child(project_view::ticket_share::NETWORK_SHARING_DISABLED)
            }
            Some(ProjectSharingState::Enabling) => {
                body = body.child(project_view::ticket_share::NETWORK_SHARING_ENABLING)
            }
            Some(ProjectSharingState::Enabled { .. }) => {
                let Some(acceptances) = &self.acceptances else {
                    return body
                        .child(project_view::ticket_share::NETWORK_SHARING_NOT_CHECKED)
                        .into_any_element();
                };
                let mut rows = div().flex().flex_col().gap_2();
                for record in acceptances {
                    let status = match (&record.acceptance, &record.decision) {
                        (_, Some(decision)) if decision.approved => project_view::ticket_share::NETWORK_MEMBER_APPROVED,
                        (_, Some(_)) => project_view::ticket_share::NETWORK_MEMBER_DECLINED,
                        (None, None) => project_view::ticket_share::NETWORK_INVITATION_PENDING,
                        (Some(_), None) => project_view::ticket_share::NETWORK_DECISION_PENDING,
                    };
                    rows = rows.child(
                        div()
                            .flex()
                            .flex_col()
                            .child(project_view::key_hex(&record.invitation.target_user.0))
                            .child(status),
                    );
                }
                if acceptances.is_empty() {
                    rows = rows.child(project_view::ticket_share::NETWORK_SHARING_EMPTY);
                }
                body = body.child(rows);
            }
        }
        body.into_any_element()
    }
}

impl Render for ProjectFlyover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = (window.bounds().size.width.as_f32() * 0.4)
            .clamp(540.0, 800.0)
            .min(window.bounds().size.width.as_f32() * 0.92);
        let title = if self.failed {
            project_view::FAILED.to_owned()
        } else {
            self.title
                .clone()
                .unwrap_or_else(|| project_view::LOADING.to_owned())
        };
        let open = self.open;
        let sections = SECTIONS
            .into_iter()
            .enumerate()
            .map(|(index, section)| {
                let body = self.body(section, cx);
                let is_open = section == open;
                let summary = self.summary(section);
                div()
                    .w_full()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .id(("project-flyover-section", index))
                            .w_full()
                            .min_h(px(44.0))
                            .flex()
                            .items_center()
                            .gap_3()
                            .cursor_pointer()
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.open = section;
                                cx.notify();
                            }))
                            .child(
                                Icon::new(if is_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .with_size(px(16.0))
                                .text_color(cx.theme().muted_foreground),
                            )
                            .child(theme::section_heading(section.title()))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(summary),
                            ),
                    )
                    .children(is_open.then_some(div().pb_3().pt_1().child(body)))
            })
            .collect::<Vec<_>>();
        if self.docked {
            return div()
                .id("project-flyover-docked")
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(theme::section_heading(title))
                        .child(div().flex_1())
                        .child(
                            Button::new("project-flyover-close")
                                .icon(IconName::Close)
                                .accessibility_label(project_view::CLOSE_PROJECT_FLYOVER)
                                .ghost()
                                .small()
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectFlyoverEvent::DismissRequested))),
                        ),
                )
                .child(
                    div()
                        .id("project-flyover-canvas")
                        .mt_3()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(sections),
                );
        }
        div()
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .id("project-flyover-backdrop")
            .bg(cx.theme().background.opacity(0.38))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectFlyoverEvent::DismissRequested)))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(width))
                    .flex()
                    .flex_col()
                    .bg(cx.theme().background)
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .p_6()
                    .track_focus(&self.focus)
                    .id("project-flyover-panel")
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(theme::page_heading(title))
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(project_view::PROJECT_KIND),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .text_size(px(12.0))
                                    .text_color(cx.theme().muted_foreground)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .child(project_view::PROJECT_SHORTCUT),
                            )
                            .child(
                                Button::new("project-flyover-close")
                                    .icon(IconName::Close)
                                    .accessibility_label(project_view::CLOSE_PROJECT_FLYOVER)
                                    .ghost()
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(ProjectFlyoverEvent::DismissRequested)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("project-flyover-canvas")
                            .mt_4()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(sections),
                    )
                    .child(crate::components::frame::sonya_bar(self.sonya_bar.clone(), cx)),
            )
    }
}
