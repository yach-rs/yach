use aves::flow::FlowId;
use gpui::{
    Context, Div, ElementId, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Task, Window,
    div, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, switch::Switch};
use hades::ticket::{
    BuildGrant, ChildSource, ClearBuildGrantInput, ListBuildGrantsInput, ProjectId, SetBuildGrantInput,
    StageDefinition, dispatch_list_build_grants,
};
use hades::utils::events::YachBroadcast;
use hades::workshop::{
    LinkedStageSet, ListLinkedStageDefinitionsInput, ListProjectBuildsInput, ProjectBuild,
    dispatch_list_linked_stage_definitions, dispatch_list_project_builds,
};
use hermes::Scope;
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::application::theme::mono_text;
use crate::components::layout;
use crate::components::library::{BUILDS_LIST, OrderState};
use crate::components::rail::{rail_empty, rail_section};
use crate::labels::project_view as labels;

#[derive(Clone)]
struct Loaded {
    sets: Vec<LinkedStageSet>,
    builds: Vec<ProjectBuild>,
    grants: Vec<BuildGrant>,
}

pub(crate) struct View {
    project_id: ProjectId,
    domains: DomainServices,
    loaded: Option<Loaded>,
    loading: bool,
    refresh_pending: bool,
    failed: bool,
    busy: bool,
    error: Option<String>,
    _watch: Task<()>,
    order: Entity<OrderState>,
    _order_watch: Subscription,
}

impl View {
    pub(crate) fn new(project_id: ProjectId, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let order = OrderState::workshop(Some(&domains), cx);
        let order_watch = cx.observe(&order, |_, _, cx| cx.notify());
        let mut events = domains.subscribe();
        let watch = cx.spawn(async move |weak, cx| {
            loop {
                match events.recv().await {
                    Ok(YachBroadcast::Workshop(_)) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if weak
                            .update(cx, |view, cx| {
                                view.loaded = None;
                                view.refresh_pending |= view.loading;
                                view.domains
                                    .store
                                    .invalidate(Scope::Project, &view.project_id.0);
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    _ => {}
                }
            }
        });
        Self {
            project_id,
            domains,
            loaded: None,
            loading: false,
            refresh_pending: false,
            failed: false,
            busy: false,
            error: None,
            _watch: watch,
            order,
            _order_watch: order_watch,
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            self.refresh_pending = true;
            return;
        }
        self.loading = true;
        let project_id = self.project_id.0.clone();
        let store = self.domains.store.clone();
        let task = self.domains.runtime.spawn(async move {
            store
                .query(Scope::Project, &project_id, "build-grants", |requests| {
                    let project_id = project_id.clone();
                    async move {
                        let (sets, builds, grants) = tokio::join!(
                            dispatch_list_linked_stage_definitions(
                                &requests,
                                ListLinkedStageDefinitionsInput {
                                    project_id: project_id.clone()
                                }
                            ),
                            dispatch_list_project_builds(
                                &requests,
                                ListProjectBuildsInput {
                                    project_id: project_id.clone()
                                }
                            ),
                            dispatch_list_build_grants(&requests, ListBuildGrantsInput { project_id }),
                        );
                        let loaded = match (sets, builds, grants) {
                            (Ok(sets), Ok(builds), Ok(grants)) => Some(Loaded {
                                sets: sets.sets,
                                builds: builds.builds,
                                grants: grants.grants,
                            }),
                            _ => None,
                        };
                        Ok::<_, ()>(loaded)
                    }
                })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.loading = false;
                if view.refresh_pending {
                    view.refresh_pending = false;
                    view.refresh(cx);
                    return;
                }
                match result {
                    Ok(Ok(loaded)) => {
                        view.loaded = (*loaded).clone();
                        view.failed = view.loaded.is_none();
                    }
                    _ => {
                        view.loaded = None;
                        view.failed = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_grant(&mut self, set_id: Uuid, flow_id: FlowId, build_id: Uuid, enabled: bool, cx: &mut Context<Self>) {
        if self.busy || self.loading {
            return;
        }
        self.busy = true;
        self.error = None;
        let service = self.domains.ticket.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            if enabled {
                service
                    .set_build_grant(SetBuildGrantInput {
                        project_id,
                        set_work_item_id: set_id,
                        phase_flow_id: flow_id,
                        build_id,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            } else {
                service
                    .clear_build_grant(ClearBuildGrantInput {
                        project_id,
                        set_work_item_id: set_id,
                        phase_flow_id: flow_id,
                        build_id,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(Ok(())) => {
                        view.domains
                            .store
                            .invalidate(Scope::Project, &view.project_id.0);
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some(labels::BUILD_SAVE_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        let mut body = div().flex().flex_col().gap_3();
        if let Some(error) = &self.error {
            body = body.child(div().text_color(danger).child(error.clone()));
        }
        if self.failed {
            body = body.child(rail_empty(labels::BUILDS_FAILED, cx));
        } else if let Some(loaded) = &self.loaded {
            body = body.child(self.matrix(loaded, cx));
        } else {
            body = body.child(layout::loading_line(labels::BUILDS_LOADING, cx));
        }
        body
    }
}

impl View {
    /// One grid per linked phase set: builds as rows, the set's phases as columns, a switch in each cell.
    fn matrix(&self, loaded: &Loaded, cx: &mut Context<Self>) -> Div {
        let border = cx.theme().border;
        let radius = cx.theme().semantic_tokens().radius.md;
        let mut grids = div().flex().flex_col().gap_3();
        if loaded.builds.is_empty() {
            grids = grids.child(rail_empty(labels::BUILDS_EMPTY, cx));
        }
        if loaded.sets.is_empty() {
            grids = grids.child(rail_empty(labels::BUILD_SETS_EMPTY, cx));
        }
        if loaded.builds.is_empty() {
            return grids;
        }
        let order = self.order.read(cx);
        let mut builds = loaded.builds.iter().collect::<Vec<_>>();
        order.sort(BUILDS_LIST, &mut builds, |build| &build.work_item_id);
        for set in &loaded.sets {
            let set_id = Uuid::parse_str(&set.work_item_id).ok();
            let mut header = div()
                .flex()
                .items_center()
                .h(px(36.0))
                .border_b_1()
                .border_color(border)
                .child(div().flex_1().min_w_0());
            for stage in &set.stages {
                header = header.child(
                    div()
                        .w(px(PHASE_COLUMN))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .truncate()
                        .child(mono_text(phase_name(stage))),
                );
            }
            let mut grid = div()
                .flex()
                .flex_col()
                .border_1()
                .border_color(border)
                .rounded(radius)
                .child(header);
            for build in &builds {
                let build_id = Uuid::parse_str(&build.work_item_id).ok();
                let mut row = div()
                    .flex()
                    .items_center()
                    .h(px(40.0))
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .child(order.build_icon(&build.work_item_id, cx).small())
                            .child(div().min_w_0().truncate().child(build.name.clone())),
                    );
                for (index, stage) in set.stages.iter().enumerate() {
                    let mut cell = div()
                        .w(px(PHASE_COLUMN))
                        .flex_none()
                        .flex()
                        .justify_center();
                    if let ChildSource::Pinned {
                        definition,
                        provenance: Some(provenance),
                    } = &stage.child
                        && let (Some(set_id), Some(build_id)) = (set_id, build_id)
                        && provenance.work_item_id == set_id
                    {
                        let flow_id = definition.flow_id;
                        let checked = loaded.grants.iter().any(|grant| {
                            grant.project_id == self.project_id
                                && grant.set_work_item_id == set_id
                                && grant.phase_flow_id == flow_id
                                && grant.build_work_item_id == build_id
                        });
                        let id = ElementId::Name(
                            [
                                "build-grant-",
                                &set.work_item_id,
                                "-",
                                &flow_id.to_string(),
                                "-",
                                &build.work_item_id,
                                "-",
                                &index.to_string(),
                            ]
                            .concat()
                            .into(),
                        );
                        cell = cell.child(
                            Switch::new(id)
                                .checked(checked)
                                .disabled(self.busy || self.loading)
                                .on_change(cx.listener(move |view, value: &bool, _, cx| {
                                    view.set_grant(set_id, flow_id, build_id, *value, cx)
                                })),
                        );
                    }
                    row = row.child(cell);
                }
                grid = grid.child(row);
            }
            grids = grids.child(rail_section(set.name.clone(), cx)).child(grid);
        }
        grids
    }
}

/// Each phase column's width in the build access grid.
const PHASE_COLUMN: f32 = 140.0;

/// A phase's shown name: its own, else its flow's, else the unnamed label.
fn phase_name(stage: &StageDefinition) -> String {
    stage
        .name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| match &stage.child {
            ChildSource::Pinned { definition, .. } if !definition.name.is_empty() => definition.name.clone(),
            _ => labels::UNNAMED_FLOW.to_owned(),
        })
}
