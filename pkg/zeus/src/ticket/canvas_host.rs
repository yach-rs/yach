use gpui::{Context, Entity};

use crate::commands::CommandContext;
use crate::labels::tickets_ui as labels;
use crate::project::canvas::CanvasView;
use crate::settings::store::Workspace;
use hades::project::canvas::{
    CanvasBlock, CanvasBuiltins, CanvasCommit, CanvasGateState, CanvasLanding, CanvasSelection, CanvasSelectionKind,
    CanvasStage, CanvasStageStatus, CanvasSurface, CommitItem, StatusKind,
};
use hades::ticket::{SequenceDefinition, TicketDetail, TicketState};

use super::page::Tab;

/// Fills the native Changes body; the other tabs have their own presentation.
/// Native Changes never depends on a captured script.
pub(crate) fn show<T>(
    canvas: &Entity<CanvasView>,
    detail: &TicketDetail,
    selected: Option<CanvasSelection>,
    tab: Tab,
    (surface, width): (CanvasSurface, f64),
    context: CommandContext,
    cx: &mut Context<T>,
) -> bool {
    canvas.update(cx, |canvas, _| {
        canvas.set_read_only(detail.view.ticket.state != TicketState::Active);
    });
    let builtins = detail.canvas_builtins(surface, width, selected.clone());
    if tab == Tab::Flows {
        let mut blocks = changes_blocks(detail, &builtins);
        if matches!(context, CommandContext::Ticket { .. })
            && editable_stage_heading(detail, selected.as_ref(), surface).is_some()
            && matches!(blocks.first(), Some(CanvasBlock::SectionHeading { .. }))
        {
            blocks.remove(0);
        }
        canvas.update(cx, |canvas, cx| {
            canvas.set_native(blocks, builtins, Workspace::Ticket, context, cx)
        });
        return false;
    }
    canvas.update(cx, |canvas, cx| {
        canvas.update(None, builtins, Workspace::Ticket, context, cx)
    });
    false
}

/// The full live page owns the editable heading; other surfaces keep the canvas heading.
pub(crate) fn editable_stage_heading(
    detail: &TicketDetail,
    selected: Option<&CanvasSelection>,
    surface: CanvasSurface,
) -> Option<(u32, String)> {
    let selected = selected?;
    if surface != CanvasSurface::Page
        || detail.view.ticket.state != TicketState::Active
        || selected.kind != CanvasSelectionKind::Flow
    {
        return None;
    }
    let entry = detail.view.ticket.entries.iter().find(|entry| {
        entry.stage_number as usize == selected.stage_number
            && matches!(entry.definition, SequenceDefinition::Stage { .. })
    })?;
    Some((entry.stage_number, entry.definition.step_name(entry.stage_number)))
}

/// The native Changes body: the selected stage's flow, gate, actor and landing, then the ticket's commits.
/// Stage details may be unavailable at a reduced record level; the live sequence outline still shows.
fn changes_blocks(detail: &TicketDetail, builtins: &CanvasBuiltins) -> Vec<CanvasBlock> {
    let ticket = &builtins.ticket;
    let selected = ticket
        .selected
        .as_ref()
        .map(|selected| selected.stage_number);
    let detailed = ticket.stages.as_deref().unwrap_or_default();
    let outline = detail.stage_outline();
    let mut blocks = if let Some(stage) = selected.and_then(|number| {
        detailed
            .iter()
            .find(|stage| stage.stage_number as usize == number)
    }) {
        stage_blocks(stage)
    } else if let Some((_, name, status)) =
        selected.and_then(|number| outline.iter().find(|(stage, ..)| *stage as usize == number))
    {
        let (status, text) = stage_status(status);
        vec![
            CanvasBlock::SectionHeading { text: name.clone() },
            CanvasBlock::StatusLine {
                status,
                reason: text.to_owned(),
            },
        ]
    } else if outline.is_empty() {
        vec![CanvasBlock::Text {
            text: labels::CHANGES_NO_STAGES.to_owned(),
        }]
    } else {
        outline
            .iter()
            .map(|(_, name, status)| {
                let (status, text) = stage_status(status);
                CanvasBlock::StatusLine {
                    status,
                    reason: labels::changes_stage_line(name, text),
                }
            })
            .collect()
    };
    let commits = ticket.commits.as_deref().unwrap_or_default();
    if !commits.is_empty() {
        blocks.push(CanvasBlock::SectionHeading {
            text: labels::CHANGES_COMMITS.to_owned(),
        });
        blocks.push(CanvasBlock::CommitList {
            commits: commits.iter().map(commit_item).collect(),
        });
    }
    blocks
}

fn stage_blocks(stage: &CanvasStage) -> Vec<CanvasBlock> {
    let (status, text) = stage_status(&stage.status);
    let mut blocks = vec![
        CanvasBlock::SectionHeading {
            text: stage_name(stage),
        },
        CanvasBlock::StatusLine {
            status,
            reason: text.to_owned(),
        },
    ];
    let mut facts = Vec::new();
    if let Some(actor) = stage
        .actor
        .as_ref()
        .filter(|actor| !actor.trim().is_empty())
    {
        facts.push((labels::CHANGES_ACTING, actor.clone()));
    }
    if let Some(state) = stage.gate.as_ref().and_then(|gate| gate.state.as_ref()) {
        facts.push((labels::CHANGES_GATE, gate_state(state).to_owned()));
    }
    if let Some(landing) = &stage.landing {
        facts.push((labels::CHANGES_LANDING, landing_state(landing).to_owned()));
    }
    blocks.extend(
        facts
            .into_iter()
            .map(|(label, value)| CanvasBlock::LabelValue {
                label: label.to_owned(),
                value,
            }),
    );
    if let Some(reason) = &stage.blocked_reason {
        blocks.push(CanvasBlock::Text {
            text: crate::labels::ticket::landing_note(reason),
        });
    }
    blocks
}

fn stage_name(stage: &CanvasStage) -> String {
    stage
        .flow_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| labels::changes_stage(stage.stage_number))
}

fn stage_status(status: &CanvasStageStatus) -> (StatusKind, &'static str) {
    match status {
        CanvasStageStatus::Upcoming => (StatusKind::Waiting, labels::CHANGES_UPCOMING),
        CanvasStageStatus::Running => (StatusKind::Running, labels::CHANGES_RUNNING),
        CanvasStageStatus::Finished => (StatusKind::Passed, labels::CHANGES_FINISHED),
        CanvasStageStatus::Waiting => (StatusKind::Waiting, labels::CHANGES_WAITING),
        CanvasStageStatus::Failed => (StatusKind::Failed, labels::CHANGES_FAILED),
    }
}

fn gate_state(state: &CanvasGateState) -> &'static str {
    match state {
        CanvasGateState::WaitingForWork => labels::GATE_WAITING_FOR_WORK,
        CanvasGateState::WaitingForApproval => labels::GATE_WAITING_FOR_APPROVAL,
        CanvasGateState::Blocked => labels::GATE_BLOCKED,
        CanvasGateState::Open => labels::GATE_OPEN,
        CanvasGateState::Overridden => labels::GATE_OVERRIDDEN,
        CanvasGateState::Declined => labels::GATE_DECLINED,
    }
}

fn landing_state(landing: &CanvasLanding) -> &'static str {
    match landing {
        CanvasLanding::Landed => labels::LANDING_LANDED,
        CanvasLanding::LandedWithoutWork => labels::LANDING_NO_WORK,
        CanvasLanding::NotLanded => labels::LANDING_NOT_LANDED,
        CanvasLanding::Unavailable => labels::LANDING_UNAVAILABLE,
    }
}

fn commit_item(commit: &CanvasCommit) -> CommitItem {
    CommitItem {
        id: commit.id.clone(),
        summary: commit.summary.clone(),
        has_record: commit.has_record,
    }
}
