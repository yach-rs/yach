//! Project build defaults and the agent machine allowlist.

use std::collections::VecDeque;

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, switch::Switch};
use hades::project::{ListBuildTargetsInput, dispatch_list_build_targets};
use hades::ticket::{
    BuildChoice, BuildTarget, BuildTargeting, ClearBuildAllowedMachineInput, ClearBuildDefaultInput,
    ListBuildTargetingInput, ProjectId, SetBuildAllowedMachineInput, SetBuildDefaultInput,
    dispatch_list_build_targeting,
};
use hades::workshop::{ListProjectBuildsInput, ProjectBuild, dispatch_list_project_builds};
use hermes::Scope;
use uuid::Uuid;

use super::builds;
use crate::application::shell::services::DomainServices;
use crate::components::Button;
use crate::components::build_target_chooser::{BuildTargetChooser, BuildTargetChosen};
use crate::labels::project_view as labels;

#[derive(Clone)]
struct Loaded {
    builds: Vec<ProjectBuild>,
    machines: Vec<String>,
    targeting: BuildTargeting,
}

#[derive(Clone)]
enum Change {
    Default(Uuid, BuildChoice),
    Allowed(String, bool),
}

pub(crate) struct View {
    builds: Entity<builds::View>,
    project_id: ProjectId,
    domains: DomainServices,
    loaded: Option<Loaded>,
    choices: Vec<(String, Entity<BuildTargetChooser>, Subscription)>,
    loading: bool,
    busy: bool,
    queued: VecDeque<Change>,
    error: Option<String>,
    retry: Option<Change>,
}

impl View {
    pub(crate) fn new(project_id: ProjectId, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let builds = cx.new(|cx| builds::View::new(project_id.clone(), domains.clone(), cx));
        Self {
            builds,
            project_id,
            domains,
            loaded: None,
            choices: Vec::new(),
            loading: false,
            busy: false,
            queued: Default::default(),
            error: None,
            retry: None,
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.builds.update(cx, |builds, cx| builds.refresh(cx));
        if self.loading {
            return;
        }
        self.loading = true;
        if self.retry.is_none() {
            self.error = None;
        }
        let project_id = self.project_id.0.clone();
        let store = self.domains.store.clone();
        let task = self.domains.runtime.spawn(async move {
            store
                .query(Scope::Project, &project_id, "build-targeting", |requests| {
                    let project_id = project_id.clone();
                    async move {
                        let (builds, machines, targeting) = tokio::join!(
                            dispatch_list_project_builds(
                                &requests,
                                ListProjectBuildsInput {
                                    project_id: project_id.clone()
                                }
                            ),
                            dispatch_list_build_targets(&requests, ListBuildTargetsInput {}),
                            dispatch_list_build_targeting(&requests, ListBuildTargetingInput { project_id }),
                        );
                        Ok::<_, ()>(match (builds, machines, targeting) {
                            (Ok(builds), Ok(machines), Ok(targeting)) => Some(Loaded {
                                builds: builds.builds,
                                machines: machines
                                    .machines
                                    .into_iter()
                                    .map(|m| m.machine_id)
                                    .collect(),
                                targeting: targeting.targeting,
                            }),
                            _ => None,
                        })
                    }
                })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.loading = false;
                view.loaded = result
                    .ok()
                    .and_then(Result::ok)
                    .and_then(|loaded| (*loaded).clone());
                view.choices.clear();
                if let Some(loaded) = &view.loaded {
                    for build in &loaded.builds {
                        let Ok(id) = Uuid::parse_str(&build.work_item_id) else {
                            continue;
                        };
                        let selected = loaded
                            .targeting
                            .project_defaults
                            .iter()
                            .find(|d| d.build_id == id)
                            .map_or(BuildChoice::Default, |d| match &d.target {
                                BuildTarget::Local => BuildChoice::Local,
                                BuildTarget::Machine { machine_id } => BuildChoice::Machine {
                                    machine_id: machine_id.clone(),
                                },
                            });
                        let machines = loaded
                            .machines
                            .iter()
                            .map(|key| (key.clone(), view.domains.machine_name(key)))
                            .collect();
                        let chooser = cx.new(|cx| BuildTargetChooser::new(machines, selected, true, cx));
                        let subscription = cx.subscribe(&chooser, move |view, _, event: &BuildTargetChosen, cx| {
                            view.change(Change::Default(id, event.0.clone()), cx);
                        });
                        view.choices
                            .push((build.name.clone(), chooser, subscription));
                    }
                } else {
                    view.error = Some(labels::BUILD_TARGETS_LOAD_FAILED.to_owned());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.busy {
            self.queued.push_back(change);
            return;
        }
        if self.loading {
            return;
        }
        self.busy = true;
        self.error = None;
        self.retry = Some(change.clone());
        let service = self.domains.ticket.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            match change {
                Change::Default(build_id, BuildChoice::Default | BuildChoice::Legacy) => service
                    .clear_build_default(ClearBuildDefaultInput {
                        project_id: Some(project_id),
                        build_id,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                Change::Default(build_id, choice) => {
                    let target = match choice {
                        BuildChoice::Local => BuildTarget::Local,
                        BuildChoice::Machine { machine_id } => BuildTarget::Machine { machine_id },
                        _ => unreachable!(),
                    };
                    service
                        .set_build_default(SetBuildDefaultInput {
                            project_id: Some(project_id),
                            build_id,
                            target,
                        })
                        .await
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                }
                Change::Allowed(machine_id, true) => service
                    .set_build_allowed_machine(SetBuildAllowedMachineInput { project_id, machine_id })
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                Change::Allowed(machine_id, false) => service
                    .clear_build_allowed_machine(ClearBuildAllowedMachineInput { project_id, machine_id })
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(Ok(())) => {
                        view.retry = None;
                        view.domains
                            .store
                            .invalidate(Scope::Project, &view.project_id.0);
                    }
                    Ok(Err(error)) => view.error = Some(error),
                    Err(_) => view.error = Some(labels::BUILD_SAVE_FAILED.to_owned()),
                }
                if let Some(change) = view.queued.pop_front() {
                    view.change(change, cx);
                } else if view.error.is_none() {
                    view.refresh(cx);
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
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.builds.clone())
            .child(labels::BUILD_TARGETS)
            .child(labels::BUILD_TARGETS_NOTE);
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .text_color(cx.theme().danger)
                    .child(error.clone())
                    .child(
                        Button::new("build-target-retry")
                            .label(labels::MANAGE_RETRY)
                            .on_click(cx.listener(|view, _, _, cx| {
                                if let Some(change) = view.retry.clone() {
                                    view.change(change, cx);
                                } else {
                                    view.domains
                                        .store
                                        .invalidate(Scope::Project, &view.project_id.0);
                                    view.refresh(cx);
                                }
                            })),
                    ),
            );
        }
        if self.loading {
            body = body.child(labels::BUILDS_LOADING);
        } else if let Some(loaded) = &self.loaded {
            for (name, chooser, _) in &self.choices {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(name.clone())
                        .child(chooser.clone()),
                );
            }
            body = body.child(labels::BUILD_ALLOWED_MACHINES);
            for (index, id) in loaded.machines.iter().enumerate() {
                let id = id.clone();
                let name = self.domains.machine_name(&id);
                let checked = loaded.targeting.allowed_machines.contains(&id);
                body = body.child(
                    div().flex().items_center().gap_2().child(name).child(
                        Switch::new(("build-allowed-machine", index))
                            .checked(checked)
                            .disabled(self.busy || self.loading)
                            .on_change(cx.listener(move |view, value: &bool, _, cx| {
                                view.change(Change::Allowed(id.clone(), *value), cx)
                            })),
                    ),
                );
            }
        }
        body
    }
}
