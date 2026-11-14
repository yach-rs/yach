//! Chooses which paired machine an unstarted stage runs on. The stage is captured when the chooser opens.

use aves::auth::MachineIssuerId;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use gpui::{Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window, div, prelude::*};
use gpui_kit::component::Disableable as _;

use crate::application_ui::components::{Button, WindowExt as _};
use crate::application_ui::labels::machines as labels;
use crate::application_ui::labels::ticket as ticket_labels;
use crate::application_ui::shell::YachUserInterface;
use crate::application_ui::shell::services::DomainServices;
use crate::ticket::{
    RefreshStageBaseInput, SetStagePlacementInput, TicketId, dispatch_refresh_stage_base, dispatch_set_stage_placement,
};

/// `None` is this machine (the local default); `Some` is an admitted peer.
type Choice = Option<MachineIssuerId>;

pub(crate) struct PlacementChooser {
    ticket_id: TicketId,
    /// Captured from the command context before loading machines.
    stage_number: u32,
    choices: Option<Vec<Choice>>,
    error: Option<&'static str>,
    busy: bool,
    saved: bool,
    refreshed: bool,
    domains: DomainServices,
}

impl PlacementChooser {
    fn refresh_base(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.saved {
            return;
        }
        self.busy = true;
        self.error = None;
        self.refreshed = false;
        let domains = self.domains.clone();
        let requests = domains.requests.clone();
        let input = RefreshStageBaseInput {
            ticket_id: self.ticket_id.clone(),
            stage_number: self.stage_number,
        };
        let task = domains.runtime.spawn(async move {
            dispatch_refresh_stage_base(&requests, input)
                .await
                .map(|_| ())
                .map_err(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.refreshed = true,
                    Err(()) => this.error = Some(ticket_labels::REFRESH_BASE_FAILED),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn choose(&mut self, machine: Choice, cx: &mut Context<Self>) {
        let stage_number = self.stage_number;
        if self.busy || self.saved {
            return;
        }
        self.busy = true;
        self.error = None;
        self.refreshed = false;
        let domains = self.domains.clone();
        let requests = domains.requests.clone();
        let ticket_id = self.ticket_id.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_set_stage_placement(
                &requests,
                SetStagePlacementInput {
                    ticket_id,
                    stage_number,
                    machine,
                },
            )
            .await
            .map(|_| ())
            .map_err(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.saved = true,
                    Err(()) => this.error = Some(labels::PLACE_FAILED),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for PlacementChooser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut column = div().flex().flex_col().gap_2();
        match &self.choices {
            None => column = column.child(labels::LOADING),
            Some(choices) => {
                for (index, choice) in choices.iter().cloned().enumerate() {
                    let label = match &choice {
                        None => labels::THIS_MACHINE.to_owned(),
                        Some(machine) => labels::peer_label(&machine.to_string()),
                    };
                    column = column.child(
                        Button::new(("placement-choice", index))
                            .label(label)
                            .disabled(self.busy || self.saved)
                            .on_click(cx.listener(move |this, _, _, cx| this.choose(choice.clone(), cx))),
                    );
                }
            }
        }
        column = column.child(
            Button::new("refresh-stage-base")
                .label(ticket_labels::REFRESH_BASE)
                .disabled(self.busy || self.saved)
                .on_click(cx.listener(|this, _, _, cx| this.refresh_base(cx))),
        );
        if let Some(error) = self.error {
            column = column.child(error);
        }
        if self.saved {
            column = column.child(labels::PLACE_SAVED);
        }
        if self.refreshed {
            column = column.child(ticket_labels::REFRESH_BASE_SAVED);
        }
        column
    }
}

/// Opens the chooser for the stage captured by the command; only machines load asynchronously.
pub(crate) fn begin(
    shell: &mut YachUserInterface,
    ticket_id: TicketId,
    stage_number: u32,
    window: &mut Window,
    cx: &mut Context<YachUserInterface>,
) {
    let Some(domains) = shell.domain_services().cloned() else {
        return;
    };
    let chooser: Entity<PlacementChooser> = cx.new(|_| PlacementChooser {
        ticket_id: ticket_id.clone(),
        stage_number,
        choices: None,
        error: None,
        busy: false,
        saved: false,
        refreshed: false,
        domains: domains.clone(),
    });
    let body = chooser.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(labels::PLACE_TITLE)
            .centered()
            .child(body.clone())
    });
    let weak = chooser.downgrade();
    let requests = domains.requests.clone();
    let task = domains.runtime.spawn(async move {
        let status = dispatch_read_machine_status(&requests, ReadMachineStatusInput {})
            .await
            .map_err(|_| ())?
            .status;
        let mut choices: Vec<Choice> = vec![None];
        choices.extend(
            status
                .peers
                .admitted_remote_machines
                .iter()
                .filter_map(|key| key.parse::<MachineIssuerId>().ok())
                .map(Some),
        );
        Ok::<_, ()>(choices)
    });
    cx.spawn(async move |_, cx| {
        let result = task.await.unwrap_or(Err(()));
        let _ = weak.update(cx, |this, cx| {
            match result {
                Ok(choices) => {
                    this.choices = Some(choices);
                }
                Err(()) => {
                    this.choices = Some(Vec::new());
                    this.error = Some(labels::LOAD_FAILED);
                }
            }
            cx.notify();
        });
    })
    .detach();
}
