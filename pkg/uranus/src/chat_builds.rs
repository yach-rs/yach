//! Presentation of the output availability reported by the build feed.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use hades::ticket::{BuildChoice, BuildFailure, BuildRun, BuildRunState, TicketId};
use hades::workshop::build_questions;
use hermes::{BuildOutput, Call, Store};
use slint::{ComponentHandle, ModelRc, VecModel};
use uuid::Uuid;

use crate::chat::OpenChat;
use crate::common::HostStatus;
use crate::shell::{Interaction, chat, host_store, open_ticket};
use crate::store;
use crate::workshop_machines::MachineResult;
use crate::{MobileApp, MobileLabels};

struct BuildPrompt {
    ticket: TicketId,
    stage: u32,
    build_id: Uuid,
    answers: BTreeMap<String, String>,
    target: Option<BuildChoice>,
}

fn machine_label<'a>(machines: Option<&'a MachineResult>, id: &'a str) -> &'a str {
    machines
        .and_then(|machines| machines.name(id))
        .unwrap_or_else(|| id.get(..12).unwrap_or(id))
}

pub(crate) fn show_targets(
    app: &MobileApp,
    store: &Store,
    ticket: &hades::ticket::TicketId,
    model: &VecModel<crate::UOptionData>,
    machines: Option<&MachineResult>,
) {
    let labels = app.global::<MobileLabels>();
    let Some(targets) = store::build_targets(ticket).held(store) else {
        model.set_vec(Vec::new());
        return;
    };
    let mut options = vec![
        crate::UOptionData {
            text: labels.get_builds_target_default(),
            value: "default".into(),
            enabled: true,
        },
        crate::UOptionData {
            text: labels.get_builds_target_local(),
            value: "local".into(),
            enabled: true,
        },
    ];
    options.extend(targets.into_iter().map(|machine| crate::UOptionData {
        text: if machine.name.is_empty() || machine.name.eq_ignore_ascii_case(&machine.machine_id) {
            machine_label(machines, &machine.machine_id).into()
        } else {
            machine.name.into()
        },
        value: ["machine:", &machine.machine_id].concat().into(),
        enabled: true,
    }));
    if !options
        .iter()
        .any(|option| option.value == app.get_page_build_target())
    {
        app.set_page_build_target("default".into());
    }
    model.set_vec(options);
}

fn selected_target(app: &MobileApp, store: &Store, ticket: &hades::ticket::TicketId) -> Option<BuildChoice> {
    let targets = store::build_targets(ticket).held(store)?;
    let choice = app.get_page_build_target();
    match choice.as_str() {
        "local" => Some(BuildChoice::Local),
        value if value.starts_with("machine:") => {
            let machine_id = &value[8..];
            targets
                .iter()
                .any(|target| target.machine_id.eq_ignore_ascii_case(machine_id))
                .then(|| BuildChoice::Machine {
                    machine_id: machine_id.to_owned(),
                })
                .or(Some(BuildChoice::Default))
        }
        _ => Some(BuildChoice::Default),
    }
}

/// Keep an empty log distinct from a missing or incomplete output stream.
pub(crate) fn show_output_status(
    app: &MobileApp,
    run: Option<&BuildRun>,
    output: Option<&BuildOutput>,
    machines: Option<&MachineResult>,
) {
    let labels = app.global::<MobileLabels>();
    app.set_page_build_executor(
        run.map_or_else(Default::default, |run| machine_label(machines, &run.machine_id).into()),
    );
    app.set_page_build_phase(
        run.and_then(|run| run.remote_phase.as_ref())
            .map_or_else(Default::default, |phase| {
                crate::common::wire(serde_json::to_value(phase)).into()
            }),
    );
    app.set_page_build_omissions(run.map_or_else(Default::default, |run| {
        run.omissions
            .iter()
            .map(|entry| [entry.path.as_str(), entry.reason.as_str()].join(": "))
            .collect::<Vec<_>>()
            .join("\n")
            .into()
    }));
    let status = match (run, output) {
        (Some(_), Some(output)) if output.unavailable => labels.get_builds_output_unavailable(),
        (Some(run), _) if run.output_complete == Some(false) => labels.get_builds_output_incomplete(),
        (Some(_), Some(output)) if output.stdout.is_empty() && output.stderr.is_empty() => {
            labels.get_builds_output_empty()
        }
        _ => Default::default(),
    };
    app.set_page_output_status(status);
}

fn fallback_allowed(run: &BuildRun, ticket: &hades::ticket::TicketId, current_stage: u32) -> bool {
    run.ticket_id.as_ref() == Some(ticket)
        && run.stage_number == Some(current_stage)
        && matches!(run.state, BuildRunState::Failed)
        && matches!(
            run.failure_category,
            Some(BuildFailure::TargetUnavailable | BuildFailure::TransferFailed | BuildFailure::PreparationFailed)
        )
}

pub(crate) fn clear(app: &MobileApp) {
    app.set_page_can_fallback_run(false);
    app.set_page_output_status(Default::default());
}

pub(crate) fn mutation_pending(open: Option<&OpenChat>) -> bool {
    open.is_some_and(|open| matches!(open.page_outcome, HostStatus::Loading | HostStatus::OutcomeUnknown))
}

pub(crate) fn show_fallback(
    app: &MobileApp,
    run: Option<&BuildRun>,
    ticket: &TicketId,
    store: &Store,
    connected: bool,
    open: Option<&OpenChat>,
) {
    let current_stage = store
        .ticket(ticket)
        .map_or(u32::MAX, |held| held.view.ticket.current_stage);
    app.set_page_can_fallback_run(
        connected && !mutation_pending(open) && run.is_some_and(|run| fallback_allowed(run, ticket, current_stage)),
    );
}

impl Interaction {
    pub(crate) fn bind_build_prompt(&self, app: &MobileApp) {
        let pending = Rc::new(RefCell::new(None::<BuildPrompt>));
        let (this, weak, draft) = (self.clone(), app.as_weak(), pending.clone());
        app.on_page_run_build(move |id| {
            let (Ok(build_id), Some(app), Some(store)) = (id.parse(), weak.upgrade(), host_store()) else {
                return;
            };
            let Some((ticket, stage)) = chat(|open| open.ticket_stage(&store)).flatten() else {
                return;
            };
            let Some(view) = store
                .ticket(&ticket)
                .filter(|view| view.view.ticket.current_stage == stage)
            else {
                return;
            };
            let Some(builds) = store::builds(&view.view.ticket.project_id.0).held(&store) else {
                return;
            };
            let Some(build) = builds
                .builds
                .iter()
                .find(|build| build.work_item_id == id.as_str())
            else {
                return;
            };
            let questions = build_questions(&build.steps);
            let target = selected_target(&app, &store, &ticket);
            if questions.is_empty() {
                this.page_call(&weak, |ticket_id, _| Call::RunBuildAsUser {
                    ticket_id,
                    build_id,
                    answers: BTreeMap::new(),
                    target,
                    fallback_of: None,
                });
            } else {
                let answers = questions
                    .iter()
                    .map(|question| (question.clone(), String::new()))
                    .collect();
                *draft.borrow_mut() = Some(BuildPrompt {
                    ticket,
                    stage,
                    build_id,
                    answers,
                    target,
                });
                app.set_build_prompt_title(build.name.clone().into());
                app.set_build_prompt_questions(ModelRc::new(VecModel::from(
                    questions
                        .into_iter()
                        .map(slint::SharedString::from)
                        .collect::<Vec<_>>(),
                )));
            }
        });
        let draft = pending.clone();
        app.on_build_prompt_edit(move |question, value| {
            if let Some(prompt) = draft.borrow_mut().as_mut()
                && let Some(answer) = prompt.answers.get_mut(question.as_str())
            {
                *answer = value.to_string();
            }
        });
        let draft = pending.clone();
        app.on_build_prompt_cancel(move || {
            draft.borrow_mut().take();
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_build_prompt_submit(move || {
            let Some(prompt) = pending.borrow_mut().take() else {
                return;
            };
            let target = host_store().and_then(|store| {
                let (ticket, stage) = chat(|open| open.ticket_stage(&store)).flatten()?;
                (ticket == prompt.ticket
                    && stage == prompt.stage
                    && store.ticket(&ticket)?.view.ticket.current_stage == stage)
                    .then_some(ticket)
            });
            this.call(&weak, true, |_| {
                target.map(|ticket_id| Call::RunBuildAsUser {
                    ticket_id,
                    build_id: prompt.build_id,
                    answers: prompt.answers,
                    target: prompt.target,
                    fallback_of: None,
                })
            });
        });
    }

    pub(crate) fn bind_build_fallback(&self, app: &MobileApp) {
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_page_fallback_run(move |id| {
            let (Ok(id), Some(store), Some(app)) = (id.parse::<Uuid>(), host_store(), weak.upgrade()) else {
                return;
            };
            if !app.get_page_can_fallback_run() {
                return;
            }
            if app.get_page_run_detail().id.as_str() != id.to_string() {
                return;
            }
            let Some(ticket) = open_ticket(|open| open.ticket.clone()) else {
                return;
            };
            let Some(current_stage) = store
                .ticket(&ticket)
                .map(|held| held.view.ticket.current_stage)
            else {
                return;
            };
            let Some(run) = store::build_run(&ticket, id, None).held(&store) else {
                return;
            };
            if !fallback_allowed(&run, &ticket, current_stage) {
                return;
            }
            let build_id = run.build_work_item_id;
            this.call(&weak, true, |_| {
                Some(Call::RunBuildAsUser {
                    ticket_id: ticket,
                    build_id,
                    answers: BTreeMap::new(),
                    target: Some(BuildChoice::Local),
                    fallback_of: Some(id),
                })
            });
        });
    }
}
